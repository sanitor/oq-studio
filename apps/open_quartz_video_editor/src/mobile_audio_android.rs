use super::{audio_probe, AudioProbe};
use crate::mobile_video::{load_class, with_jni};
use jni::objects::{GlobalRef, JValue};
use std::path::Path;

const CLASS: &str = "org.openquartz.studio.StudioAudioDecoder";

pub(super) fn probe(path: &Path) -> Result<AudioProbe, String> {
    let path = path.to_str().ok_or("Invalid Android audio path")?;
    let (video, stream, rate, channels, start, duration) = with_jni(|env, activity| {
        let class = load_class(env, activity, CLASS)?;
        let path = env.new_string(path)?;
        let info = env
            .call_static_method(
                class,
                "probe",
                "(Ljava/lang/String;)Lorg/openquartz/studio/StudioAudioDecoder$Info;",
                &[JValue::Object(&path)],
            )?
            .l()?;
        Ok((
            env.get_field(&info, "video", "Z")?.z()?,
            env.get_field(&info, "stream", "I")?.i()?,
            env.get_field(&info, "rate", "I")?.i()? as u32,
            env.get_field(&info, "channels", "I")?.i()? as u16,
            env.get_field(&info, "startUs", "J")?.j()?,
            env.get_field(&info, "durationUs", "J")?.j()?,
        ))
    })?;
    audio_probe(video, stream, rate, channels, start, duration)
}

pub(super) struct Decoder(GlobalRef);

impl Decoder {
    pub(super) fn open(path: &Path, stream: usize) -> Result<Self, String> {
        let path = path.to_str().ok_or("Invalid Android audio path")?;
        let stream = i32::try_from(stream).map_err(|_| "Invalid Android audio stream")?;
        with_jni(|env, activity| {
            let class = load_class(env, activity, CLASS)?;
            let path = env.new_string(path)?;
            let decoder = env.new_object(
                class,
                "(Ljava/lang/String;I)V",
                &[JValue::Object(&path), JValue::Int(stream)],
            )?;
            Ok(Self(env.new_global_ref(decoder)?))
        })
    }

    pub(super) fn read(&mut self, pcm: &mut [u8]) -> Result<(usize, i64), String> {
        with_jni(|env, _| {
            // The backing slice is only used inside the synchronous call.
            let buffer = unsafe { env.new_direct_byte_buffer(pcm.as_mut_ptr(), pcm.len())? };
            let length = env
                .call_method(
                    self.0.as_obj(),
                    "read",
                    "(Ljava/nio/ByteBuffer;)I",
                    &[JValue::Object(&buffer)],
                )?
                .i()?;
            let pts = env.get_field(self.0.as_obj(), "ptsUs", "J")?.j()?;
            Ok((length as usize, pts))
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = with_jni(|env, _| {
            env.call_method(self.0.as_obj(), "close", "()V", &[])?;
            Ok(())
        });
    }
}

const ENCODER: &str = "org.openquartz.studio.StudioAudioEncoder";

pub(crate) struct Encoder(GlobalRef);

impl Encoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let path = path.to_str().ok_or("Invalid Android AAC output path")?;
        with_jni(|env, activity| {
            let class = load_class(env, activity, ENCODER)?;
            let path = env.new_string(path)?;
            let file = env.new_object(class, "(Ljava/lang/String;)V", &[JValue::Object(&path)])?;
            Ok(Self(env.new_global_ref(file)?))
        })
    }

    pub(crate) fn write(&mut self, pcm: &mut [i16]) -> Result<(), String> {
        with_jni(|env, _| {
            let length = std::mem::size_of_val(pcm);
            let bytes = unsafe { env.new_direct_byte_buffer(pcm.as_mut_ptr().cast(), length)? };
            env.call_method(
                self.0.as_obj(),
                "write",
                "(Ljava/nio/ByteBuffer;)V",
                &[JValue::Object(&bytes)],
            )?;
            Ok(())
        })
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        with_jni(|env, _| {
            env.call_method(self.0.as_obj(), "finish", "()V", &[])?;
            Ok(())
        })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = with_jni(|env, _| {
            env.call_method(self.0.as_obj(), "close", "()V", &[])?;
            Ok(())
        });
    }
}

pub(crate) fn mux(
    video: &Path,
    audio: &Path,
    destination: &Path,
    end_us: i64,
) -> Result<(), String> {
    let video = video.to_str().ok_or("Invalid Android encoded video path")?;
    let audio = audio.to_str().ok_or("Invalid Android encoded audio path")?;
    let destination = destination.to_str().ok_or("Invalid Android output path")?;
    with_jni(|env, activity| {
        let class = load_class(env, activity, ENCODER)?;
        let video = env.new_string(video)?;
        let audio = env.new_string(audio)?;
        let destination = env.new_string(destination)?;
        env.call_static_method(
            class,
            "mux",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V",
            &[
                JValue::Object(&video),
                JValue::Object(&audio),
                JValue::Object(&destination),
                JValue::Long(end_us),
            ],
        )?;
        Ok(())
    })
}
