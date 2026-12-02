use super::*;
use crate::mobile_video::{load_class, with_jni};
use jni::objects::{GlobalRef, JValue};
use std::time::{Duration, Instant};

struct Track(GlobalRef);

impl Track {
    fn open() -> Result<Self, String> {
        with_jni(|env, activity| {
            let class = load_class(env, activity, "org.openquartz.studio.StudioAudioOutput")?;
            let object = env.new_object(class, "()V", &[])?;
            Ok(Self(env.new_global_ref(object)?))
        })
    }

    fn start(&self) -> Result<(), String> {
        with_jni(|env, _| {
            env.call_method(self.0.as_obj(), "start", "()V", &[])?;
            Ok(())
        })
    }

    fn write(&self, pcm: &mut [i16]) -> Result<u64, String> {
        with_jni(|env, _| {
            let bytes = std::mem::size_of_val(pcm);
            // AudioTrack consumes this view during the synchronous call.
            let buffer = unsafe { env.new_direct_byte_buffer(pcm.as_mut_ptr().cast(), bytes)? };
            let frames = env
                .call_method(
                    self.0.as_obj(),
                    "write",
                    "(Ljava/nio/ByteBuffer;I)I",
                    &[JValue::Object(&buffer), JValue::Int(bytes as i32)],
                )?
                .i()?;
            Ok(frames as u64)
        })
    }

    fn played(&self) -> Result<u64, String> {
        with_jni(|env, _| {
            Ok(env
                .call_method(self.0.as_obj(), "played", "()J", &[])?
                .j()? as u64)
        })
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        let _ = with_jni(|env, _| {
            env.call_method(self.0.as_obj(), "close", "()V", &[])?;
            Ok(())
        });
    }
}

pub(super) fn play(
    mut mix: AudioMix,
    start: u64,
    end: u64,
    clock: &AudioClock,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let track = Track::open()?;
    let mut samples = vec![[0.0; 2]; BLOCK];
    let mut pcm = vec![0i16; BLOCK * 2];
    let duration = end.saturating_sub(start);
    let mut submitted = 0;
    let mut played = 0;
    let mut pending_frames = 0;
    let mut pending_at = 0;
    let mut started = false;
    let mut last_progress = Instant::now();
    while !cancel.load(Ordering::Acquire) {
        if !started && clock.video_ready.load(Ordering::Acquire) {
            track.start()?;
            started = true;
            last_progress = Instant::now();
        }
        if submitted < duration && pending_frames == 0 {
            let frames = (duration - submitted).min(BLOCK as u64) as usize;
            mix.render(start + submitted, &mut samples[..frames])?;
            clock.update_meters(&mix);
            crate::mobile_audio::to_pcm16(&samples[..frames], &mut pcm[..frames * 2]);
            pending_at = 0;
            pending_frames = frames;
        }
        if pending_frames > 0 {
            let written =
                track.write(&mut pcm[pending_at * 2..(pending_at + pending_frames) * 2])? as usize;
            pending_at += written;
            pending_frames -= written;
            submitted += written as u64;
        }
        if started {
            let position = track.played()?.min(submitted);
            if position > played {
                last_progress = Instant::now();
                played = position;
                clock.played.store(played, Ordering::Release);
            }
            if played >= duration {
                clock.finished.store(true, Ordering::Release);
                return Ok(());
            }
            if last_progress.elapsed() > Duration::from_secs(3) {
                return Err("Android audio output stopped advancing".into());
            }
        }
        thread::park_timeout(Duration::from_millis(2));
    }
    Ok(())
}
