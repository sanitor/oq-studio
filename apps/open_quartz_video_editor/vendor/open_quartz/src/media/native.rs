#[cfg(any(test, all(windows, feature = "native-video-d3d12")))]
use std::cell::Cell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};

#[cfg(all(windows, feature = "native-video-d3d12"))]
use crate::rendering::D3d12VideoFrame;
#[cfg(test)]
thread_local! {
    static FORCE_FFMPEG_ERROR: Cell<bool> = const { Cell::new(false) };
}

fn resolve_ffmpeg() -> Result<PathBuf, String> {
    #[cfg(test)]
    if FORCE_FFMPEG_ERROR.with(Cell::get) {
        return Err("Injected FFmpeg resolution failure".to_owned());
    }
    find_ffmpeg()
}

pub enum NativeVideoFrame<'a> {
    Rgba(&'a [u8]),
    #[cfg(all(windows, feature = "native-video-d3d12"))]
    D3d12(&'a D3d12VideoFrame),
    #[cfg(target_os = "macos")]
    VideoToolbox(&'a oq_media::VideoToolboxFrame),
}

#[cfg(target_os = "macos")]
pub(super) fn with_precise_frame<T>(
    frame: &oq_media::HardwareFrame,
    upload: impl FnOnce(NativeVideoFrame<'_>) -> Result<T, String>,
) -> Result<T, String> {
    upload(NativeVideoFrame::VideoToolbox(frame))
}

#[cfg(all(windows, feature = "native-video-precise-d3d12"))]
pub(super) fn with_precise_frame<T>(
    frame: &oq_media::HardwareFrame,
    upload: impl FnOnce(NativeVideoFrame<'_>) -> Result<T, String>,
) -> Result<T, String> {
    // The retained AVFrame keeps its descriptor, texture and fence alive
    // through synchronous import. The detached texture contains both planes.
    let mut native = unsafe {
        let descriptor = &*frame.d3d12_descriptor().cast::<FfmpegD3d12Frame>();
        D3d12VideoFrame::from_raw(
            descriptor.texture,
            descriptor.sync.fence,
            descriptor.sync.event,
            descriptor.sync.fence_value,
            frame.width(),
            frame.height(),
            u32::try_from(descriptor.subresource_index)
                .map_err(|_| "FFmpeg returned a negative D3D12 subresource")?,
            true,
        )?
    };
    native.exact_color = Some(frame.color());
    upload(NativeVideoFrame::D3d12(&native))
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NativeVideoSourceKind {
    File,
    Camera,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeVideoConfig {
    pub kind: NativeVideoSourceKind,
    pub source: String,
    pub looping: bool,
    pub playback_rate: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeVideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub decoder: String,
    #[cfg(all(windows, feature = "native-video-d3d12"))]
    #[serde(skip)]
    d3d12_eligible: bool,
    #[cfg(all(windows, feature = "native-video-d3d12"))]
    #[serde(skip)]
    d3d12_detach_required: bool,
    pub fallback_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeVideoMetrics {
    pub decoded_frames: u64,
    pub uploaded_frames: u64,
    pub cpu_copy_bytes: u64,
    pub hardware_decode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NativeVideoDevice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DecodePolicy {
    AllowSoftware,
    HardwareRequired,
}

impl DecodePolicy {
    fn validate_source(self, kind: NativeVideoSourceKind) -> Result<(), String> {
        if self == Self::AllowSoftware {
            return Ok(());
        }
        if kind == NativeVideoSourceKind::Camera {
            return Err(self.error("camera capture has no hardware-resident decoder/import path"));
        }
        if !cfg!(any(
            target_os = "macos",
            all(windows, feature = "native-video-d3d12")
        )) {
            return Err(self.error(format!(
                "no hardware-resident video decoder is available on {} in this build",
                std::env::consts::OS
            )));
        }
        Ok(())
    }

    fn error(self, reason: impl std::fmt::Display) -> String {
        if self == Self::HardwareRequired {
            format!("Hardware-resident video is required; CPU decode/upload fallback is disabled: {reason}")
        } else {
            reason.to_string()
        }
    }
}

struct FrameSlot {
    generation: u64,
    rgba: Vec<u8>,
    #[cfg(all(windows, feature = "native-video-d3d12"))]
    d3d12: Option<D3d12VideoFrame>,
    #[cfg(target_os = "macos")]
    videotoolbox: Option<oq_media::VideoToolboxFrame>,
}

pub struct NativeVideoSource {
    ffmpeg: PathBuf,
    config: NativeVideoConfig,
    info: NativeVideoInfo,
    slot: Arc<Mutex<FrameSlot>>,
    alive: Arc<AtomicBool>,
    decoded_frames: Arc<AtomicU64>,
    uploaded_frames: u64,
    cpu_copy_bytes: Arc<AtomicU64>,
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<Vec<u8>>>,
    position_seconds: f64,
    uploaded_generation: u64,
    preview_only: bool,
    decode_policy: DecodePolicy,
    decoder_error: Arc<Mutex<Option<String>>>,
    #[cfg(target_os = "macos")]
    hardware_position_ns: Arc<AtomicU64>,
    #[cfg(target_os = "macos")]
    decoder_cancelled: Arc<AtomicBool>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_session: Option<oq_media::Session>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_cancelled: Option<Arc<AtomicBool>>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_last_pts_ns: Option<i64>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_last_target_ns: Option<u64>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_composition_epoch: Option<u64>,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_loop_cycle: u64,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_epoch: u64,
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    exact_invalidated: bool,
}

impl NativeVideoSource {
    pub fn open(config: NativeVideoConfig) -> Result<Self, String> {
        Self::open_with_preview(config, false, DecodePolicy::AllowSoftware, false, None)
    }
    pub fn open_preview(config: NativeVideoConfig) -> Result<Self, String> {
        Self::open_with_preview(config, true, DecodePolicy::AllowSoftware, false, None)
    }

    /// Opens a production source without permitting software decode or CPU frame uploads.
    /// The same policy applies to a stopped preview and all subsequent resumes.
    pub fn open_hardware_required(
        config: NativeVideoConfig,
        preview_only: bool,
    ) -> Result<Self, String> {
        Self::open_with_preview(config, preview_only, DecodePolicy::HardwareRequired, false, None)
    }

    pub fn open_hardware_precise(
        config: NativeVideoConfig,
        preview_only: bool,
    ) -> Result<Self, String> {
        Self::open_with_preview(config, preview_only, DecodePolicy::HardwareRequired, true, None)
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(crate) fn open_hardware_track(
        config: NativeVideoConfig, track_id: u32, preview_only: bool,
    ) -> Result<Self, String> {
        Self::open_with_preview(config, preview_only, DecodePolicy::HardwareRequired, true, Some(track_id))
    }

    fn open_with_preview(
        config: NativeVideoConfig,
        preview_only: bool,
        decode_policy: DecodePolicy,
        precise: bool,
        track_id: Option<u32>,
    ) -> Result<Self, String> {
        decode_policy.validate_source(config.kind)?;
        if !config.playback_rate.is_finite() || !(0.1..=4.0).contains(&config.playback_rate) {
            return Err("Video playback rate must be between 0.1 and 4.0".to_owned());
        }
        if config.kind == NativeVideoSourceKind::File && !Path::new(&config.source).is_file() {
            return Err(format!("Video file does not exist: {}", config.source));
        }
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        let selected = if let Some(id) = track_id {
            if config.kind != NativeVideoSourceKind::File {
                return Err("An explicit video track requires a local file".into());
            }
            let cancelled = Arc::new(AtomicBool::new(false));
            let session = oq_media::Session::open_track(&config.source, id, cancelled.clone())
                .map_err(|error| decode_policy.error(error))?;
            Some((session, cancelled))
        } else { None };
        let ffmpeg = if track_id.is_some() { PathBuf::new() } else { resolve_ffmpeg()? };
        let probe = || -> Result<NativeVideoInfo, String> {
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            if let Some((session, _)) = &selected {
                let (width, height) = session.dimensions();
                let fps = session.source_info().average_frame_rate
                    .map_or(30.0, |rate| f64::from(rate.numerator) / f64::from(rate.denominator));
                return Ok(NativeVideoInfo {
                    width, height, fps, decoder: session.actual_pipeline().decoder,
                    fallback_reason: None,
                    #[cfg(all(windows, feature = "native-video-d3d12"))]
                    d3d12_eligible: true,
                    #[cfg(all(windows, feature = "native-video-d3d12"))]
                    d3d12_detach_required: false,
                });
            }
            probe_video_for_playback(&ffmpeg, &config, precise).map_err(|error| decode_policy.error(error))
        };
        #[cfg(test)]
        let info = if config.source == "__fail_reader_spawn__" {
            NativeVideoInfo {
                width: 1,
                height: 1,
                fps: 30.0,
                decoder: "test".to_owned(),
                #[cfg(all(windows, feature = "native-video-d3d12"))]
                d3d12_eligible: false,
                #[cfg(all(windows, feature = "native-video-d3d12"))]
                d3d12_detach_required: false,
                fallback_reason: None,
            }
        } else {
            probe()?
        };
        #[cfg(not(test))]
        let info = probe()?;
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        let (exact_session, exact_cancelled) = if let Some((session, cancelled)) = selected {
            (Some(session), Some(cancelled))
        } else if precise
            && decode_policy == DecodePolicy::HardwareRequired
            && config.kind == NativeVideoSourceKind::File
        {
            let cancelled = Arc::new(AtomicBool::new(false));
            let session = oq_media::Session::open_with_cancel(&config.source, cancelled.clone())
                .map_err(|error| decode_policy.error(error))?;
            (Some(session), Some(cancelled))
        } else {
            (None, None)
        };
        #[cfg(target_os = "macos")]
        let info = if let Some(session) = &exact_session {
            let (width, height) = session.dimensions();
            NativeVideoInfo { width, height, ..info }
        } else {
            info
        };
        let mut source = Self {
            ffmpeg,
            config,
            slot: Arc::new(Mutex::new(FrameSlot {
                generation: 0,
                rgba: Vec::new(),
                #[cfg(all(windows, feature = "native-video-d3d12"))]
                d3d12: None,
                #[cfg(target_os = "macos")]
                videotoolbox: None,
            })),
            alive: Arc::new(AtomicBool::new(false)),
            decoded_frames: Arc::new(AtomicU64::new(0)),
            uploaded_frames: 0,
            cpu_copy_bytes: Arc::new(AtomicU64::new(0)),
            child: None,
            reader: None,
            stderr_reader: None,
            position_seconds: 0.0,
            uploaded_generation: 0,
            preview_only,
            decode_policy,
            decoder_error: Arc::new(Mutex::new(None)),
            #[cfg(target_os = "macos")]
            hardware_position_ns: Arc::new(AtomicU64::new(0)),
            #[cfg(target_os = "macos")]
            decoder_cancelled: Arc::new(AtomicBool::new(false)),
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_session,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_cancelled,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_last_pts_ns: None,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_last_target_ns: None,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_composition_epoch: None,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_loop_cycle: 0,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_epoch: 0,
            #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
            exact_invalidated: false,
            info,
        };
        source.start_decoder()?;
        Ok(source)
    }

    pub fn info(&self) -> &NativeVideoInfo {
        &self.info
    }

    pub fn upload_latest(
        &mut self,
        upload: &mut dyn for<'frame> FnMut(
            NativeVideoFrame<'frame>,
            u32,
            u32,
        ) -> Result<(), String>,
    ) -> Result<bool, String> {
        if !self.alive.load(Ordering::Acquire) {
            if let Some(child) = self.child.as_mut() {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|e| format!("Cannot check FFmpeg decoder: {e}"))?
                {
                    let stderr = self
                        .stderr_reader
                        .take()
                        .and_then(|reader| reader.join().ok())
                        .unwrap_or_default();
                    self.child = None;
                    if !status.success() {
                        let detail = String::from_utf8_lossy(&stderr);
                        let message = format!(
                            "FFmpeg video decoder exited with {status}: {}",
                            detail.trim()
                        );
                        let mut error = self
                            .decoder_error
                            .lock()
                            .map_err(|_| "Native video error lock is poisoned")?;
                        if let Some(previous) = error.take() {
                            *error = Some(format!("{previous}; {message}"));
                        } else {
                            *error = Some(message);
                        }
                    }
                }
            }
        }
        if self.child.is_none() {
            if let Some(error) = self
                .decoder_error
                .lock()
                .map_err(|_| "Native video error lock is poisoned")?
                .take()
            {
                return Err(self.decode_policy.error(error));
            }
        }
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        if self.exact_session.is_some() {
            let previous = self.exact_last_pts_ns;
            let timeline_target = self.exact_last_target_ns.unwrap_or(0);
            self.upload_at(
                timeline_target,
                self.exact_composition_epoch.unwrap_or(0),
                upload,
            )?;
            return Ok(self.exact_last_pts_ns != previous);
        }
        let slot = match self.slot.lock() {
            Ok(slot) => slot,
            Err(_) => return Err("Native video frame lock is poisoned".to_owned()),
        };
        if slot.generation == 0 || slot.generation == self.uploaded_generation {
            return Ok(false);
        }
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        let used_d3d12 = slot.d3d12.is_some();
        {
            #[cfg(all(windows, feature = "native-video-d3d12"))]
            let frame = slot
                .d3d12
                .as_ref()
                .map(NativeVideoFrame::D3d12)
                .unwrap_or_else(|| NativeVideoFrame::Rgba(&slot.rgba));
            #[cfg(target_os = "macos")]
            let frame = slot
                .videotoolbox
                .as_ref()
                .map(NativeVideoFrame::VideoToolbox)
                .unwrap_or_else(|| NativeVideoFrame::Rgba(&slot.rgba));
            #[cfg(not(any(target_os = "macos", all(windows, feature = "native-video-d3d12"))))]
            let frame = NativeVideoFrame::Rgba(&slot.rgba);
            if self.decode_policy == DecodePolicy::HardwareRequired
                && matches!(&frame, NativeVideoFrame::Rgba(_))
            {
                return Err(self
                    .decode_policy
                    .error("decoder delivered a CPU RGBA frame instead of a hardware surface"));
            }
            upload(frame, self.info.width, self.info.height)?;
        }
        self.uploaded_generation = slot.generation;
        self.uploaded_frames = self.uploaded_frames.saturating_add(1);
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        let mut slot = slot;
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        if used_d3d12 {
            slot.d3d12 = None;
        }
        Ok(true)
    }

    /// Explicit blocking boundary for direct source consumers. Production rendering
    /// selects on the source worker and uploads the retained result separately.
    pub fn upload_at(
        &mut self,
        timeline_ns: u64,
        epoch: u64,
        upload: &mut dyn for<'frame> FnMut(
            NativeVideoFrame<'frame>,
            u32,
            u32,
        ) -> Result<(), String>,
    ) -> Result<Option<i64>, String> {
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        if self.exact_session.is_some() {
            let selected = self.prepare_exact_at(timeline_ns, epoch)?;
            let actual_ns = selected.actual_ns;
            if self.exact_last_pts_ns != Some(actual_ns) {
                with_precise_frame(&selected.frame.frame, |frame| {
                    upload(frame, self.info.width, self.info.height)
                })?;
                self.uploaded_frames = self.uploaded_frames.saturating_add(1);
                self.exact_last_pts_ns = Some(actual_ns);
            }
            return Ok(Some(actual_ns));
        }
        let _ = (timeline_ns, epoch);
        self.upload_latest(upload).map(|_| None)
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(super) fn is_precise(&self) -> bool {
        self.exact_session.is_some()
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(super) fn invalidate_exact_cursor(&mut self) {
        self.exact_invalidated = true;
    }

    /// Runs only at an explicit blocking boundary or on the dedicated source worker.
    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(super) fn prepare_exact_at(
        &mut self,
        timeline_ns: u64,
        epoch: u64,
    ) -> Result<oq_media::SelectedFrame, String> {
        self.prepare_exact_at_cancellable(timeline_ns, epoch, Arc::new(AtomicBool::new(false)))
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(super) fn prepare_exact_at_cancellable(
        &mut self,
        timeline_ns: u64,
        epoch: u64,
        cancelled: Arc<AtomicBool>,
    ) -> Result<oq_media::SelectedFrame, String> {
        self.prepare_exact(timeline_ns, epoch, cancelled, false)
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
    pub(super) fn prepare_exact(
        &mut self, timeline_ns: u64, epoch: u64, cancelled: Arc<AtomicBool>, editing: bool,
    ) -> Result<oq_media::SelectedFrame, String> {
        let session = self.exact_session.as_mut().ok_or("Source has no precise cursor")?;
            const RATE_SCALE: u128 = 1_000_000_000;
            let rate_units = (self.config.playback_rate * RATE_SCALE as f64).round() as u128;
            let scaled = u128::from(timeline_ns)
                .checked_mul(rate_units)
                .and_then(|value| value.checked_add(RATE_SCALE / 2))
                .ok_or("Video source target time multiplication overflow")?
                / RATE_SCALE;
            let duration = if self.config.looping {
                session
                    .source_info()
                    .duration_ns()
                    .map_err(|e| e.to_string())?
                    .filter(|duration| *duration > 0)
            } else {
                None
            };
            let cycle = duration.map_or(0, |duration| scaled / duration as u128);
            let target_ns =
                i64::try_from(duration.map_or(scaled, |duration| scaled % duration as u128))
                    .map_err(|_| "Video source target exceeds i64 nanoseconds")?;
            if self.exact_invalidated {
                self.exact_epoch = self.exact_epoch.checked_add(1).ok_or("Video source epoch overflow")?.max(epoch);
                self.exact_loop_cycle = u64::try_from(cycle).map_err(|_| "Video source loop count overflow")?;
                self.exact_composition_epoch = Some(epoch);
                self.exact_invalidated = false;
            } else if let Some(previous_composition_epoch) = self.exact_composition_epoch {
                if epoch > previous_composition_epoch {
                    self.exact_epoch = self
                        .exact_epoch
                        .checked_add(1)
                        .ok_or("Video source epoch overflow")?
                        .max(epoch);
                    self.exact_loop_cycle =
                        u64::try_from(cycle).map_err(|_| "Video source loop count overflow")?;
                } else if cycle > u128::from(self.exact_loop_cycle) {
                    let cycles = u64::try_from(cycle - u128::from(self.exact_loop_cycle))
                        .map_err(|_| "Video source loop epoch overflow")?;
                    self.exact_epoch = self
                        .exact_epoch
                        .checked_add(cycles)
                        .ok_or("Video source epoch overflow")?;
                    self.exact_loop_cycle =
                        u64::try_from(cycle).map_err(|_| "Video source loop count overflow")?;
                }
            } else {
                self.exact_epoch = epoch;
                self.exact_loop_cycle =
                    u64::try_from(cycle).map_err(|_| "Video source loop count overflow")?;
            }
            let selected = if editing {
                session.frame_at_ns_for_editing(target_ns, self.exact_epoch, cancelled.clone())
            } else {
                session.frame_at_ns_cancellable(target_ns, self.exact_epoch, cancelled.clone())
            }.map_err(|e| e.to_string())?;
            let selected = match selected {
                Some(selected) => selected,
                None if self.config.looping => {
                    self.exact_epoch = self
                        .exact_epoch
                        .checked_add(1)
                        .ok_or("Video source epoch overflow at loop EOF")?;
                    self.exact_loop_cycle = self
                        .exact_loop_cycle
                        .saturating_add(1)
                        .max(u64::try_from(cycle).map_err(|_| "Video source loop count overflow")?);
                    session
                        .frame_at_ns_cancellable(0, self.exact_epoch, cancelled.clone())
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| "Looping video contains no frame".to_owned())?
                }
                None => return Err(format!("Video source reached EOF at {target_ns}ns")),
            };
            let sequence = selected.frame.sequence;
            self.exact_last_target_ns = Some(timeline_ns);
            self.exact_composition_epoch = Some(epoch);
            self.decoded_frames.fetch_max(sequence, Ordering::AcqRel);
            Ok(selected)
    }
    pub fn metrics(&self) -> NativeVideoMetrics {
        NativeVideoMetrics {
            decoded_frames: self.decoded_frames.load(Ordering::Acquire),
            uploaded_frames: self.uploaded_frames,
            cpu_copy_bytes: self.cpu_copy_bytes.load(Ordering::Acquire),
            hardware_decode: self.info.decoder == "ffmpeg-videotoolbox"
                || self.info.decoder == "ffmpeg-d3d12va",
        }
    }

    pub fn is_active(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn pause(&mut self) {
        self.stop_decoder();
    }

    pub fn resume(&mut self) -> Result<(), String> {
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        if self.exact_session.is_some() {
            self.preview_only = false;
            self.alive.store(true, Ordering::Release);
            return Ok(());
        }
        if self.alive.load(Ordering::Acquire) && !self.preview_only {
            return Ok(());
        }
        if self.preview_only {
            self.stop_decoder();
            self.preview_only = false;
        }
        self.start_decoder()
    }

    fn start_decoder(&mut self) -> Result<(), String> {
        self.decode_policy.validate_source(self.config.kind)?;
        *self
            .decoder_error
            .lock()
            .map_err(|_| "Native video error lock is poisoned")? = None;
        self.alive.store(true, Ordering::Release);
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        if self.exact_session.is_some() {
            self.alive.store(!self.preview_only, Ordering::Release);
            self.info.decoder = self.exact_session.as_ref().unwrap().actual_pipeline().decoder;
            self.info.fallback_reason = None;
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if self.config.kind == NativeVideoSourceKind::File {
            match self.start_videotoolbox_decoder() {
                Ok(()) => {
                    self.info.decoder = "ffmpeg-videotoolbox".to_owned();
                    self.info.fallback_reason = None;
                    return Ok(());
                }
                Err(error)
                    if self.decode_policy == DecodePolicy::HardwareRequired
                        || error.kind == oq_media::ErrorKind::UnsupportedContent =>
                {
                    self.alive.store(false, Ordering::Release);
                    return Err(self.decode_policy.error(error));
                }
                Err(error) => {
                    log::warn!("VideoToolbox unavailable; falling back to FFmpeg process: {error}");
                    self.info.decoder = "ffmpeg-native".to_owned();
                    self.info.fallback_reason = Some(error.to_string());
                    self.alive.store(true, Ordering::Release);
                }
            }
        }
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        if self.config.kind == NativeVideoSourceKind::File && self.info.d3d12_eligible {
            match self.start_d3d12_decoder() {
                Ok(()) => {
                    self.info.decoder = "ffmpeg-d3d12va".to_owned();
                    self.info.fallback_reason = None;
                    return Ok(());
                }
                Err(error) => {
                    if self.decode_policy == DecodePolicy::HardwareRequired {
                        self.alive.store(false, Ordering::Release);
                        return Err(self.decode_policy.error(error));
                    }
                    log::warn!("D3D12VA unavailable for this file; falling back to CPU RGBA decode: {error}");
                    self.info.decoder = "ffmpeg-native".to_owned();
                    self.alive.store(true, Ordering::Release);
                    self.info.fallback_reason = Some(error);
                }
            }
        }
        if self.decode_policy == DecodePolicy::HardwareRequired {
            self.alive.store(false, Ordering::Release);
            return Err(self
                .decode_policy
                .error("source codec or pixel format has no supported hardware decoder"));
        }
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-xerror"]);
        append_input_args(&mut command, &self.config, self.position_seconds);
        if self.preview_only {
            command.args(["-frames:v", "1"]);
        }
        command.args([
            "-an", "-sn", "-dn", "-f", "rawvideo", "-pix_fmt", "rgba", "-",
        ]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Cannot start FFmpeg video decoder: {error}"))?;
        let stdout = child
            .stdout
            .take()
            .expect("piped FFmpeg stdout is always available");
        let stderr = child
            .stderr
            .take()
            .expect("piped FFmpeg stderr is always available");
        let stderr_reader = std::thread::Builder::new()
            .name("open-quartz-video-stderr".into())
            .spawn(move || bounded_stderr(stderr))
            .map_err(|error| {
                let _ = child.kill();
                let _ = child.wait();
                format!("Cannot start FFmpeg stderr reader: {error}")
            })?;
        let slot = self.slot.clone();
        let alive = self.alive.clone();
        let decoded_frames = self.decoded_frames.clone();
        let cpu_copy_bytes = self.cpu_copy_bytes.clone();
        let decoder_error = self.decoder_error.clone();
        let frame_size = self.info.width as usize * self.info.height as usize * 4;
        let frame_interval =
            Duration::from_secs_f64(1.0 / (self.info.fps * self.config.playback_rate));
        let reader_builder =
            std::thread::Builder::new().name("open-quartz-video-decoder".to_owned());
        #[cfg(test)]
        let reader_result = if self.config.source == "__fail_reader_spawn__" {
            Err(std::io::Error::other("injected video reader spawn failure"))
        } else {
            reader_builder.spawn(move || {
                read_rgba_frames(
                    stdout,
                    slot,
                    alive,
                    decoded_frames,
                    cpu_copy_bytes,
                    decoder_error,
                    frame_size,
                    frame_interval,
                )
            })
        };
        #[cfg(not(test))]
        let reader_result = reader_builder.spawn(move || {
            read_rgba_frames(
                stdout,
                slot,
                alive,
                decoded_frames,
                cpu_copy_bytes,
                decoder_error,
                frame_size,
                frame_interval,
            )
        });
        let reader = match reader_result {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                self.alive.store(false, Ordering::Release);
                return Err(reader_spawn_error(error));
            }
        };
        self.stderr_reader = Some(stderr_reader);
        self.child = Some(child);
        self.reader = Some(reader);
        Ok(())
    }

    #[cfg(all(windows, feature = "native-video-d3d12"))]
    fn start_d3d12_decoder(&mut self) -> Result<(), String> {
        let config = self.config.clone();
        let position = self.position_seconds;
        let info = self.info.clone();
        let preview_only = self.preview_only;
        let slot = self.slot.clone();
        let alive = self.alive.clone();
        let decoded_frames = self.decoded_frames.clone();
        let decoder_error = self.decoder_error.clone();
        let (ready_sender, ready_receiver) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::Builder::new()
            .name("open-quartz-d3d12va-decoder".to_owned())
            .spawn(move || {
                let result = decode_d3d12_frames(
                    &config,
                    position,
                    preview_only,
                    &info,
                    &slot,
                    &alive,
                    &decoded_frames,
                    ready_sender,
                );
                if let Err(error) = result {
                    log::error!("D3D12VA video decoder stopped: {error}");
                    if alive.load(Ordering::Acquire) {
                        if let Ok(mut failure) = decoder_error.lock() {
                            *failure = Some(error);
                        }
                    }
                }
                alive.store(false, Ordering::Release);
            })
            .map_err(|error| format!("Cannot start D3D12VA decoder thread: {error}"))?;
        match ready_receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => {
                self.reader = Some(reader);
                Ok(())
            }
            Ok(Err(error)) => {
                self.alive.store(false, Ordering::Release);
                let _ = reader.join();
                Err(error)
            }
            Err(error) => {
                self.alive.store(false, Ordering::Release);
                let _ = reader.join();
                Err(format!("D3D12VA decoder initialization timed out: {error}"))
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn start_videotoolbox_decoder(&mut self) -> Result<(), oq_media::MediaError> {
        let config = self.config.clone();
        let position = self.position_seconds;
        let preview = self.preview_only;
        let fps = self.info.fps;
        let slot = self.slot.clone();
        let alive = self.alive.clone();
        let decoded = self.decoded_frames.clone();
        let failure = self.decoder_error.clone();
        let position_ns = self.hardware_position_ns.clone();
        self.decoder_cancelled.store(false, Ordering::Release);
        let cancelled = self.decoder_cancelled.clone();
        *failure
            .lock()
            .map_err(|_| "Native video error lock is poisoned")? = None;
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::Builder::new()
            .name("open-quartz-videotoolbox".into())
            .spawn(move || {
                let setup = (|| {
                    let mut session =
                        oq_media::Session::open_with_cancel(&config.source, cancelled)?;
                    let first = loop {
                        let frame = session
                            .next_frame()?
                            .ok_or("Video contains no frame at playback position")?;
                        if frame
                            .frame
                            .pts_ns()
                            .map_or(true, |pts| pts as f64 / 1e9 >= position)
                        {
                            break frame;
                        }
                        if !alive.load(Ordering::Acquire) {
                            return Err("Video decoding cancelled".into());
                        }
                    };
                    Ok::<_, oq_media::MediaError>((session, first))
                })();
                let (mut session, first) = match setup {
                    Ok(value) => {
                        if ready_tx.send(Ok(())).is_err() {
                            return;
                        }
                        value
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        alive.store(false, Ordering::Release);
                        return;
                    }
                };
                let result = (|| {
                    let mut next = Some(first);
                    let mut base_pts = None;
                    let mut base_time = Instant::now();
                    let mut last_pts = None;
                    let interval = Duration::from_secs_f64(1.0 / (config.playback_rate * fps));
                    while alive.load(Ordering::Acquire) {
                        let lease = match next.take() {
                            Some(frame) => frame,
                            None => match session.next_frame()? {
                                Some(frame) => frame,
                                None if config.looping && !preview => {
                                    session.reset()?;
                                    base_pts = None;
                                    last_pts = None;
                                    base_time = Instant::now();
                                    continue;
                                }
                                None => break,
                            },
                        };
                        let pts = lease.frame.pts_ns();
                        if let (Some(previous), Some(current)) = (last_pts, pts) {
                            if current < previous {
                                return Err("VideoToolbox produced non-monotonic PTS".to_owned());
                            }
                        }
                        if let Some(pts) = pts {
                            let origin = *base_pts.get_or_insert(pts);
                            let seconds = (pts.saturating_sub(origin).max(0) as f64 / 1e9)
                                / config.playback_rate;
                            let target = base_time + Duration::from_secs_f64(seconds);
                            while alive.load(Ordering::Acquire) && Instant::now() < target {
                                std::thread::sleep(
                                    target
                                        .saturating_duration_since(Instant::now())
                                        .min(Duration::from_millis(10)),
                                );
                            }
                            last_pts = Some(pts);
                        } else if decoded.load(Ordering::Acquire) > 0 {
                            std::thread::sleep(interval.min(Duration::from_millis(50)));
                        }
                        if !alive.load(Ordering::Acquire) {
                            break;
                        }
                        let mut current = slot
                            .lock()
                            .map_err(|_| "Native video frame lock is poisoned")?;
                        current.rgba.clear();
                        current.videotoolbox = Some(lease.frame);
                        current.generation = current.generation.saturating_add(1);
                        drop(current);
                        decoded.fetch_add(1, Ordering::AcqRel);
                        if !preview {
                            if let Some(pts) = pts {
                                position_ns.store(pts.max(0) as u64, Ordering::Release);
                            }
                        }
                        if preview {
                            break;
                        }
                    }
                    Ok::<(), String>(())
                })();
                if let Err(error) = result {
                    if let Ok(mut value) = failure.lock() {
                        if alive.load(Ordering::Acquire) {
                            *value = Some(error);
                        }
                    }
                }
                alive.store(false, Ordering::Release);
            })
            .map_err(|error| format!("Cannot start VideoToolbox decoder thread: {error}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => {
                self.reader = Some(reader);
                Ok(())
            }
            Ok(Err(error)) => {
                let _ = reader.join();
                Err(error)
            }
            Err(error) => {
                self.alive.store(false, Ordering::Release);
                self.decoder_cancelled.store(true, Ordering::Release);
                let _ = reader.join();
                Err(format!("VideoToolbox startup failed: {error}").into())
            }
        }
    }

    fn stop_decoder(&mut self) {
        self.alive.store(false, Ordering::Release);
        #[cfg(target_os = "macos")]
        self.decoder_cancelled.store(true, Ordering::Release);
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.child = None;
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        #[cfg(target_os = "macos")]
        if self.info.decoder == "ffmpeg-videotoolbox" {
            if !self.preview_only {
                self.position_seconds =
                    self.hardware_position_ns.load(Ordering::Acquire) as f64 / 1e9;
            }
            return;
        }
        if self.config.kind == NativeVideoSourceKind::File && !self.preview_only {
            self.position_seconds +=
                self.decoded_frames.swap(0, Ordering::AcqRel) as f64 / self.info.fps;
        }
    }
}

fn reader_spawn_error(error: std::io::Error) -> String {
    format!("Cannot start video frame reader: {error}")
}

fn bounded_stderr(mut stderr: std::process::ChildStderr) -> Vec<u8> {
    const LIMIT: usize = 8192;
    let mut last = std::collections::VecDeque::with_capacity(LIMIT);
    let mut chunk = [0; 1024];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let excess = (last.len() + n).saturating_sub(LIMIT);
                last.drain(..excess);
                last.extend(&chunk[..n]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    last.into_iter().collect()
}

fn read_rgba_frames(
    mut stdout: std::process::ChildStdout,
    slot: Arc<Mutex<FrameSlot>>,
    alive: Arc<AtomicBool>,
    decoded_frames: Arc<AtomicU64>,
    cpu_copy_bytes: Arc<AtomicU64>,
    decoder_error: Arc<Mutex<Option<String>>>,
    frame_size: usize,
    frame_interval: Duration,
) {
    let mut frame = vec![0; frame_size];
    while alive.load(Ordering::Acquire) {
        let started = Instant::now();
        let mut filled = 0;
        while filled < frame_size && alive.load(Ordering::Acquire) {
            match stdout.read(&mut frame[filled..]) {
                Ok(0) => break,
                Ok(n) => {
                    filled += n;
                    cpu_copy_bytes.fetch_add(n as u64, Ordering::AcqRel);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    if alive.load(Ordering::Acquire) {
                        if let Ok(mut slot) = decoder_error.lock() {
                            *slot = Some(format!("FFmpeg video frame read failed: {error}"));
                        }
                    }
                    break;
                }
            }
        }
        if filled != frame_size {
            if filled > 0 && alive.load(Ordering::Acquire) {
                if let Ok(mut slot) = decoder_error.lock() {
                    *slot = Some(format!(
                        "FFmpeg returned a truncated video frame ({filled}/{frame_size} bytes)"
                    ));
                }
            }
            break;
        }
        let Ok(mut current) = slot.lock() else {
            break;
        };
        std::mem::swap(&mut current.rgba, &mut frame);
        #[cfg(target_os = "macos")]
        {
            current.videotoolbox = None;
        }
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        {
            current.d3d12 = None;
        }
        frame.resize(frame_size, 0);
        current.generation = current.generation.saturating_add(1);
        drop(current);
        decoded_frames.fetch_add(1, Ordering::AcqRel);
        let elapsed = started.elapsed();
        if elapsed < frame_interval {
            std::thread::sleep(frame_interval - elapsed);
        }
    }
    alive.store(false, Ordering::Release);
}

impl Drop for NativeVideoSource {
    fn drop(&mut self) {
        self.stop_decoder();
        #[cfg(any(target_os = "macos", all(windows, feature = "native-video-precise-d3d12")))]
        if let Some(cancelled) = &self.exact_cancelled {
            cancelled.store(true, Ordering::Release);
        }
    }
}

#[cfg(all(windows, feature = "native-video-d3d12"))]
#[repr(C)]
struct FfmpegD3d12Sync {
    fence: *mut std::ffi::c_void,
    event: *mut std::ffi::c_void,
    fence_value: u64,
}

#[cfg(all(windows, feature = "native-video-d3d12"))]
#[repr(C)]
struct FfmpegD3d12Frame {
    texture: *mut std::ffi::c_void,
    subresource_index: i32,
    sync: FfmpegD3d12Sync,
    flags: i32,
}

#[cfg(all(windows, feature = "native-video-d3d12"))]
unsafe extern "C" fn select_d3d12_format(
    _context: *mut ffmpeg_next::ffi::AVCodecContext,
    formats: *const ffmpeg_next::ffi::AVPixelFormat,
) -> ffmpeg_next::ffi::AVPixelFormat {
    let mut current = formats;
    while !current.is_null()
        && unsafe { *current } != ffmpeg_next::ffi::AVPixelFormat::AV_PIX_FMT_NONE
    {
        if unsafe { *current } == ffmpeg_next::ffi::AVPixelFormat::AV_PIX_FMT_D3D12 {
            return unsafe { *current };
        }
        current = unsafe { current.add(1) };
    }
    ffmpeg_next::ffi::AVPixelFormat::AV_PIX_FMT_NONE
}

#[cfg(any(test, all(windows, feature = "native-video-d3d12")))]
fn frame_pacing_delay(
    next_frame_at: &mut Instant,
    now: Instant,
    frame_interval: Duration,
) -> Duration {
    *next_frame_at += frame_interval;
    if now < *next_frame_at {
        *next_frame_at - now
    } else {
        *next_frame_at = now;
        Duration::ZERO
    }
}
#[cfg(any(test, all(windows, feature = "native-video-d3d12")))]
fn validate_monotonic_pts(last_pts: &Cell<Option<i64>>, pts: Option<i64>) -> Result<(), String> {
    let Some(pts) = pts else {
        return Ok(());
    };
    if last_pts.get().is_some_and(|previous| pts < previous) {
        return Err(format!(
            "D3D12VA decoder produced out-of-order timestamp {pts} after {}",
            last_pts.get().unwrap_or_default(),
        ));
    }
    last_pts.set(Some(pts));
    Ok(())
}

#[cfg(all(windows, feature = "native-video-d3d12"))]
fn decode_d3d12_frames(
    config: &NativeVideoConfig,
    initial_position: f64,
    preview_only: bool,
    info: &NativeVideoInfo,
    slot: &Arc<Mutex<FrameSlot>>,
    alive: &AtomicBool,
    decoded_frames: &AtomicU64,
    ready: std::sync::mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    use ffmpeg_next::{codec, format, media::Type, util::frame::video::Video};
    use std::ffi::CString;

    ffmpeg_next::init().map_err(|error| format!("Cannot initialize libav: {error}"))?;
    let frame_interval = Duration::from_secs_f64(1.0 / (info.fps * config.playback_rate));
    let mut next_frame_at = Instant::now();
    let setup = (|| {
        let mut input = format::input(&config.source)
            .map_err(|error| format!("Cannot open video with libav: {error}"))?;
        let stream = input
            .streams()
            .best(Type::Video)
            .ok_or_else(|| "libav found no video stream".to_owned())?;
        let stream_index = stream.index();
        let mut context = codec::context::Context::from_parameters(stream.parameters())
            .map_err(|error| format!("Cannot create HEVC decoder: {error}"))?;
        let device_name = CString::new("d3d12va").expect("static device name");
        let mut device = std::ptr::null_mut();
        unsafe {
            let device_type = ffmpeg_next::ffi::av_hwdevice_find_type_by_name(device_name.as_ptr());
            if device_type == ffmpeg_next::ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_NONE {
                return Err("This libav build does not expose D3D12VA".to_owned());
            }
            let result = ffmpeg_next::ffi::av_hwdevice_ctx_create(
                &mut device,
                device_type,
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
            );
            if result < 0 || device.is_null() {
                return Err(format!("Cannot create FFmpeg D3D12VA device: {result}"));
            }
            let raw = context.as_mut_ptr();
            (*raw).get_format = Some(select_d3d12_format);
            (*raw).hw_device_ctx = ffmpeg_next::ffi::av_buffer_ref(device);
        }
        let decoder = context
            .decoder()
            .video()
            .map_err(|error| format!("Cannot open D3D12VA video decoder: {error}"));
        unsafe { ffmpeg_next::ffi::av_buffer_unref(&mut device) };
        let decoder = decoder?;
        if initial_position > 0.0 {
            let timestamp = (initial_position * f64::from(ffmpeg_next::ffi::AV_TIME_BASE)) as i64;
            input
                .seek(timestamp, ..timestamp)
                .map_err(|error| format!("Cannot seek video decoder: {error}"))?;
        }
        ready
            .send(Ok(()))
            .map_err(|_| "Native runtime dropped D3D12VA startup channel".to_owned())?;
        Ok((input, stream_index, decoder))
    })();
    let (mut input, stream_index, mut decoder) = match setup {
        Ok(value) => value,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            return Err(error);
        }
    };
    let last_pts = Cell::new(None);

    let mut publish_frame = |decoded: &mut Video| -> Result<(), String> {
        validate_monotonic_pts(&last_pts, decoded.timestamp())?;
        if decoded.format() != ffmpeg_next::format::Pixel::D3D12 {
            return Err(format!(
                "FFmpeg returned {:?}, not a D3D12 frame",
                decoded.format()
            ));
        }
        let raw = unsafe { &*decoded.as_ptr() };
        let descriptor = unsafe { &*(raw.data[0] as *const FfmpegD3d12Frame) };
        let mut frame = unsafe {
            D3d12VideoFrame::from_raw(
                descriptor.texture,
                descriptor.sync.fence,
                descriptor.sync.event,
                descriptor.sync.fence_value,
                decoded.width(),
                decoded.height(),
                u32::try_from(descriptor.subresource_index)
                    .map_err(|_| "FFmpeg returned a negative D3D12 subresource".to_owned())?,
                info.d3d12_detach_required,
            )?
        };
        use ffmpeg_next::color::{Range, Space};
        let coefficients = match decoded.color_space() {
            Space::BT709 => Some([0.2126, 0.0722]),
            Space::BT470BG | Space::SMPTE170M => Some([0.299, 0.114]),
            Space::SMPTE240M => Some([0.212, 0.087]),
            Space::BT2020NCL => Some([0.2627, 0.0593]),
            Space::FCC => Some([0.30, 0.11]),
            _ => None,
        };
        frame.set_color(coefficients, decoded.color_range() == Range::JPEG);
        unsafe { ffmpeg_next::ffi::av_frame_unref(decoded.as_mut_ptr()) };
        let mut current = slot
            .lock()
            .map_err(|_| "Native video frame lock is poisoned".to_owned())?;
        current.rgba.clear();
        current.d3d12 = Some(frame);
        current.generation = current.generation.saturating_add(1);
        drop(current);
        decoded_frames.fetch_add(1, Ordering::AcqRel);
        if preview_only {
            alive.store(false, Ordering::Release);
            return Ok(());
        }
        while alive.load(Ordering::Acquire) {
            let consumed = slot
                .lock()
                .map_err(|_| "Native video frame lock is poisoned".to_owned())?
                .d3d12
                .is_none();
            if consumed {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let delay = frame_pacing_delay(&mut next_frame_at, Instant::now(), frame_interval);
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        Ok(())
    };

    loop {
        if !alive.load(Ordering::Acquire) {
            break;
        }
        let mut decoded = Video::empty();
        for (packet_stream, packet) in input.packets() {
            if !alive.load(Ordering::Acquire) {
                break;
            }
            if packet_stream.index() != stream_index {
                continue;
            }
            decoder
                .send_packet(&packet)
                .map_err(|error| format!("D3D12VA packet decode failed: {error}"))?;
            while decoder.receive_frame(&mut decoded).is_ok() {
                publish_frame(&mut decoded)?;
                if preview_only {
                    return Ok(());
                }
            }
        }
        if !alive.load(Ordering::Acquire) {
            break;
        }
        decoder
            .send_eof()
            .map_err(|error| format!("D3D12VA decoder drain failed: {error}"))?;
        while decoder.receive_frame(&mut decoded).is_ok() {
            publish_frame(&mut decoded)?;
            if preview_only {
                return Ok(());
            }
        }
        if !config.looping {
            break;
        }
        input
            .seek(0, ..)
            .map_err(|error| format!("Cannot seek video loop: {error}"))?;
        decoder.flush();
        last_pts.set(None);
    }
    Ok(())
}

pub fn find_ffmpeg() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(configured) = std::env::var_os("OPEN_QUARTZ_FFMPEG_PATH") {
        candidates.push(PathBuf::from(configured));
    }
    add_executable_candidate(&mut candidates, std::env::current_exe().ok());
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("runtime")
            .join(ffmpeg_binary_name()),
    );
    candidates.push(installer_binary_path());
    candidates.push(PathBuf::from(ffmpeg_binary_name()));

    select_ffmpeg(&candidates)
}

fn add_executable_candidate(candidates: &mut Vec<PathBuf>, executable: Option<PathBuf>) {
    let Some(executable) = executable else {
        return;
    };
    let directory = executable
        .parent()
        .expect("current executable always has a parent directory");
    candidates.push(directory.join("runtime").join(ffmpeg_binary_name()));
}

fn select_ffmpeg(candidates: &[PathBuf]) -> Result<PathBuf, String> {
    for candidate in candidates {
        let mut command = Command::new(&candidate);
        command
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console_window(&mut command);
        if command.status().is_ok_and(|status| status.success()) {
            return Ok(candidate.clone());
        }
    }
    Err(
        "FFmpeg runtime is unavailable; run npm run prepare:runtime or set OPEN_QUARTZ_FFMPEG_PATH"
            .to_owned(),
    )
}

pub fn read_video_thumbnail(path: &str) -> Result<Vec<u8>, String> {
    if !Path::new(path).is_file() {
        return Err(format!("Video file does not exist: {path}"));
    }
    let ffmpeg = resolve_ffmpeg()?;
    read_video_thumbnail_with(&ffmpeg, path)
}

fn read_video_thumbnail_with(ffmpeg: &Path, path: &str) -> Result<Vec<u8>, String> {
    let mut command = Command::new(ffmpeg);
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        "0.1",
        "-i",
        path,
        "-frames:v",
        "1",
        "-vf",
        "scale=480:-2",
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "-q:v",
        "4",
        "-",
    ]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_console_window(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("Cannot create video thumbnail: {error}"))?;
    if !output.status.success() || output.stdout.is_empty() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!("FFmpeg thumbnail extraction failed: {detail}"));
    }
    Ok(output.stdout)
}

#[cfg(any(test, all(windows, feature = "native-video-d3d12")))]
fn d3d12_decode_policy(video_line: &str) -> (bool, bool) {
    let detach_required = video_line.contains("h264");
    let codec_supported = detach_required || video_line.contains("hevc");
    let format_supported = video_line.contains("yuv420p")
        || video_line.contains("nv12")
        || video_line.contains("p010");
    (codec_supported && format_supported, detach_required)
}

#[cfg(test)]
fn probe_video(ffmpeg: &Path, config: &NativeVideoConfig) -> Result<NativeVideoInfo, String> {
    probe_video_for_playback(ffmpeg, config, false)
}

fn probe_video_for_playback(
    ffmpeg: &Path, config: &NativeVideoConfig, precise: bool,
) -> Result<NativeVideoInfo, String> {
    #[cfg(not(target_os = "macos"))]
    let _ = precise;
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner"]);
    append_input_args(&mut command, config, 0.0);
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    hide_console_window(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("Cannot probe video source: {error}"))?;
    let metadata = String::from_utf8_lossy(&output.stderr);
    let video_line = metadata
        .lines()
        .find(|line| line.contains("Video:"))
        .ok_or_else(|| format!("FFmpeg found no video stream in {}", config.source))?;
    #[cfg(target_os = "macos")]
    if !precise && (video_line.contains("smpte2084") || video_line.contains("arib-std-b67")) {
        return Err("HDR transfer is unsupported without tone mapping".to_owned());
    }
    let size = Regex::new(r"(?:^|\s)(\d{2,5})x(\d{2,5})(?:[\s,]|$)")
        .expect("valid video size regex")
        .captures(video_line)
        .ok_or_else(|| format!("Cannot determine video dimensions from: {video_line}"))?;
    let width = size[1]
        .parse::<u32>()
        .expect("video dimension regex only captures u32 digits");
    let height = size[2]
        .parse::<u32>()
        .expect("video dimension regex only captures u32 digits");
    let fps = Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s+fps")
        .expect("valid video fps regex")
        .captures(video_line)
        .and_then(|capture| capture[1].parse::<f64>().ok())
        .filter(|fps| *fps > 0.0)
        .unwrap_or(30.0);
    #[cfg(all(windows, feature = "native-video-d3d12"))]
    let (d3d12_eligible, d3d12_detach_required) = d3d12_decode_policy(video_line);
    Ok(NativeVideoInfo {
        width,
        height,
        fps,
        decoder: "ffmpeg-native".to_owned(),
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        d3d12_eligible,
        fallback_reason: None,
        #[cfg(all(windows, feature = "native-video-d3d12"))]
        d3d12_detach_required,
    })
}

pub fn list_video_devices() -> Result<Vec<NativeVideoDevice>, String> {
    #[cfg(target_os = "linux")]
    {
        let mut devices = std::fs::read_dir("/dev")
            .map_err(|error| format!("Cannot enumerate /dev video devices: {error}"))?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.starts_with("video").then(|| NativeVideoDevice {
                    id: entry.path().to_string_lossy().into_owned(),
                    label: name,
                })
            })
            .collect::<Vec<_>>();
        devices.sort_by(|left, right| left.id.cmp(&right.id));
        return Ok(devices);
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        let ffmpeg = resolve_ffmpeg()?;
        list_video_devices_with(&ffmpeg)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err(format!(
            "Native video device enumeration is not implemented on {}",
            std::env::consts::OS
        ))
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn list_video_devices_with(ffmpeg: &Path) -> Result<Vec<NativeVideoDevice>, String> {
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-list_devices", "true"]);
    #[cfg(target_os = "windows")]
    command.args(["-f", "dshow", "-i", "dummy"]);
    #[cfg(target_os = "macos")]
    command.args(["-f", "avfoundation", "-i", ""]);
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    hide_console_window(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("Cannot enumerate native video devices: {error}"))?;
    Ok(parse_video_devices(&String::from_utf8_lossy(
        &output.stderr,
    )))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn parse_video_devices(output: &str) -> Vec<NativeVideoDevice> {
    #[cfg(target_os = "windows")]
    let pattern = Regex::new(r#"\"([^\"]+)\" \(video\)"#).expect("valid DirectShow device regex");
    #[cfg(target_os = "macos")]
    let pattern = Regex::new(r"\[(\d+)\]\s+(.+)$").expect("valid AVFoundation device regex");
    let mut devices = Vec::new();
    for line in output.lines() {
        let Some(capture) = pattern.captures(line) else {
            continue;
        };
        #[cfg(target_os = "windows")]
        devices.push(NativeVideoDevice {
            id: capture[1].to_owned(),
            label: capture[1].to_owned(),
        });
        #[cfg(target_os = "macos")]
        devices.push(NativeVideoDevice {
            id: capture[1].to_owned(),
            label: capture[2].trim().to_owned(),
        });
    }
    devices
}

fn append_input_args(command: &mut Command, config: &NativeVideoConfig, position: f64) {
    if config.kind == NativeVideoSourceKind::File {
        if config.looping {
            command.args(["-stream_loop", "-1"]);
        }
        if position > 0.0 {
            command.arg("-ss").arg(format!("{position:.6}"));
        }
        command.arg("-i").arg(&config.source);
        return;
    }
    #[cfg(target_os = "windows")]
    command.args(["-f", "dshow", "-i", &format!("video={}", config.source)]);
    #[cfg(target_os = "macos")]
    command.args([
        "-f",
        "avfoundation",
        "-i",
        &format!("{}:none", config.source),
    ]);
    #[cfg(target_os = "linux")]
    command.args(["-f", "v4l2", "-i", &config.source]);
}

fn installer_binary_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    let platform = "win32";
    #[cfg(target_os = "macos")]
    let platform = "darwin";
    #[cfg(target_os = "linux")]
    let platform = "linux";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let platform = std::env::consts::OS;
    #[cfg(target_arch = "x86_64")]
    let architecture = "x64";
    #[cfg(target_arch = "aarch64")]
    let architecture = "arm64";
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let architecture = "ia32";
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../node_modules/@ffmpeg-installer")
        .join(format!("{platform}-{architecture}"))
        .join(ffmpeg_binary_name())
}

fn ffmpeg_binary_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "ffmpeg.exe"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "ffmpeg"
    }
}

fn hide_console_window(_command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        _command.creation_flags(0x0800_0000);
    }
}
#[cfg(test)]
#[path = "native_coverage_tests.rs"]
mod coverage_tests;
