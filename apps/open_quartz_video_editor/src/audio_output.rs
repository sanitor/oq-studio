#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
use crate::audio_mix::AudioMix;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
use crate::document::ProjectData;
use crate::document::SAMPLE_RATE;
#[cfg(any(target_os = "macos", windows))]
use oq_media::StereoSample;
#[cfg(target_os = "ios")]
use crate::mobile_audio::StereoSample;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
use std::sync::{Arc, Mutex};
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
use std::thread::{self, JoinHandle};

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "audio_output_macos.rs"]
mod platform;
#[cfg(target_os = "android")]
#[path = "audio_output_android.rs"]
mod platform;
#[cfg(windows)]
#[path = "audio_output_windows.rs"]
mod platform;

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
const BLOCK: usize = 1024;
#[cfg(any(target_os = "macos", windows, target_os = "ios"))]
const BYTES: usize = std::mem::size_of::<StereoSample>();

#[derive(Debug, Default)]
pub struct AudioClock {
    video_ready: AtomicBool,
    finished: AtomicBool,
    played: AtomicU64,
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    peak: AtomicU32,
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    clipping: AtomicBool,
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    track_peaks: Vec<AtomicU32>,
}
impl AudioClock {
    #[cfg(test)]
    pub(crate) fn set_played_samples(&self, samples: u64) {
        self.played.store(samples, Ordering::Release);
    }

    pub fn start(&self) {
        self.video_ready.store(true, Ordering::Release);
    }
    pub fn elapsed_ns(&self) -> u64 {
        let samples = self.played.load(Ordering::Acquire);
        u64::try_from(u128::from(samples) * 1_000_000_000 / u128::from(SAMPLE_RATE))
            .unwrap_or(u64::MAX)
    }
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    pub fn clipping(&self) -> bool {
        self.clipping.load(Ordering::Relaxed)
    }
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    pub fn track_peaks(&self) -> impl Iterator<Item = f32> + '_ {
        self.track_peaks
            .iter()
            .map(|level| f32::from_bits(level.load(Ordering::Relaxed)))
    }
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
    #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    fn update_meters(&self, mix: &AudioMix) {
        self.peak
            .store(mix.output_peak.min(1.0).to_bits(), Ordering::Relaxed);
        if mix.output_peak > 1.0 {
            self.clipping.store(true, Ordering::Relaxed);
        }
        for (meter, peak) in self.track_peaks.iter().zip(&mix.track_peaks) {
            meter.store(peak.to_bits(), Ordering::Relaxed);
        }
    }
}

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
pub struct AudioPlayback {
    pub clock: Arc<AudioClock>,
    cancel: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    worker: Option<JoinHandle<()>>,
}

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
impl AudioPlayback {
    pub fn start(project: &ProjectData, start_frame: u64, end_frame: u64) -> Result<Option<Self>, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let Some(mix) = AudioMix::preview(project, cancel.clone())? else {
            return Ok(None);
        };
        if mix.sources().next().is_none() {
            return Ok(None);
        }
        let start = project.fps.frame_to_sample(start_frame)?;
        let end = project.fps.frame_to_sample(end_frame)?;
        let clock = Arc::new(AudioClock {
            track_peaks: (0..project.audio_tracks.len())
                .map(|_| AtomicU32::default())
                .collect(),
            ..AudioClock::default()
        });
        let error = Arc::new(Mutex::new(None));
        let worker_clock = clock.clone();
        let worker_cancel = cancel.clone();
        let worker_error = error.clone();
        let worker = thread::Builder::new()
            .name("oq-editor-audio".into())
            .spawn(move || {
                #[cfg(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))]
                let result = play_on_hosted_clock(mix, start, end, &worker_clock, &worker_cancel);
                #[cfg(not(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
                let result = platform::play(mix, start, end, &worker_clock, &worker_cancel);
                if let Err(error) = result {
                    if !worker_cancel.load(Ordering::Acquire) {
                        *worker_error.lock().unwrap() = Some(error);
                    }
                }
            })
            .map_err(|error| format!("Cannot start audio playback: {error}"))?;
        Ok(Some(Self {
            clock,
            cancel,
            error,
            worker: Some(worker),
        }))
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().take()
    }
}

#[cfg(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))]
fn play_on_hosted_clock(mut mix: AudioMix, start: u64, end: u64, clock: &AudioClock, cancel: &AtomicBool) -> Result<(), String> {
    use std::time::{Duration, Instant};
    while !clock.video_ready.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
        thread::park_timeout(Duration::from_millis(2));
    }
    let anchor = Instant::now();
    let mut samples = [[0.0; 2]; BLOCK];
    let mut position = start;
    while position < end && !cancel.load(Ordering::Acquire) {
        let count = (end - position).min(BLOCK as u64) as usize;
        mix.render(position, &mut samples[..count])?;
        clock.update_meters(&mix);
        position += count as u64;
        let elapsed = Duration::from_secs_f64((position - start) as f64 / SAMPLE_RATE as f64);
        while let Some(remaining) = elapsed.checked_sub(anchor.elapsed()).filter(|_| !cancel.load(Ordering::Acquire)) {
            thread::park_timeout(remaining);
        }
        clock.played.store(position - start, Ordering::Release);
    }
    clock.finished.store(true, Ordering::Release);
    Ok(())
}

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
impl Drop for AudioPlayback {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
