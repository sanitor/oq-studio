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
    pub fn start(project: &ProjectData, start_frame: u64) -> Result<Option<Self>, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let Some(mix) = AudioMix::new(project, cancel.clone(), None)? else {
            return Ok(None);
        };
        if mix.sources().next().is_none() {
            return Ok(None);
        }
        let start = project.fps.frame_to_sample(start_frame)?;
        let end = project.fps.frame_to_sample(project.duration_frames())?;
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
                if let Err(error) = platform::play(mix, start, end, &worker_clock, &worker_cancel) {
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
