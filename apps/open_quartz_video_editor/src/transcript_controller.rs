use super::*;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use serde::Deserialize;
use std::path::Path;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
#[cfg_attr(
    not(any(target_os = "ios", target_os = "android")),
    derive(Deserialize)
)]
struct Segment {
    offsets: Offsets,
    text: String,
}

#[derive(Clone)]
#[cfg_attr(
    not(any(target_os = "ios", target_os = "android")),
    derive(Deserialize)
)]
struct Offsets {
    from: i64,
    to: i64,
}

#[derive(Deserialize)]
#[cfg(not(any(target_os = "ios", target_os = "android")))]
struct Transcript {
    transcription: Vec<Segment>,
}

#[derive(Default)]
pub(super) struct TranscriptPanel {
    result: Option<(MediaAsset, Vec<Segment>)>,
    read: Option<mpsc::Receiver<Result<Vec<Segment>, String>>>,
    source: Option<MediaAsset>,
    cancel: Option<Arc<AtomicBool>>,
    worker: Option<std::thread::JoinHandle<()>>,
    search: String,
    selected: BTreeSet<usize>,
}

impl Drop for TranscriptPanel {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn run(mut cmd: Command, path: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let log = std::fs::File::create(path).map_err(|error| error.to_string())?;
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let mut child = cmd.spawn().map_err(|error| {
        format!(
            "Cannot start {}: {error}",
            cmd.get_program().to_string_lossy()
        )
    })?;
    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Transcription cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(format!(
                    "{} exited with {status}",
                    cmd.get_program().to_string_lossy()
                ))
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn transcribe(asset: &MediaAsset, cancel: &Arc<AtomicBool>) -> Result<Vec<Segment>, String> {
    let model = std::env::var_os("OPEN_QUARTZ_WHISPER_MODEL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .ok_or("Set OPEN_QUARTZ_WHISPER_MODEL to a local Whisper model")?;
    let whisper =
        std::env::var_os("OPEN_QUARTZ_WHISPER_CLI").unwrap_or_else(|| "whisper-cli".into());
    let language = std::env::var("OPEN_QUARTZ_WHISPER_LANGUAGE").unwrap_or_else(|_| "auto".into());
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let audio = temp.path().join("audio.wav");
    let output = temp.path().join("transcript");
    let log = temp.path().join("task.log");
    let mut ffmpeg = Command::new(open_quartz::media::native::find_ffmpeg()?);
    ffmpeg
        .args(["-v", "error", "-i"])
        .arg(&asset.path)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(&audio);
    run(ffmpeg, &log, cancel)?;
    let mut recognizer = Command::new(whisper);
    recognizer
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(audio)
        .args(["-l", &language, "-ml", "58", "-sow", "-oj", "-np", "-of"])
        .arg(&output);
    run(recognizer, &log, cancel)?;
    let bytes = std::fs::read(output.with_extension("json"))
        .map_err(|error| format!("Cannot read Whisper result: {error}"))?;
    let mut transcript: Transcript = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid Whisper result: {error}"))?;
    for segment in &mut transcript.transcription {
        segment.text = segment.text.trim().to_owned();
    }
    transcript
        .transcription
        .retain(|segment| segment.offsets.to > segment.offsets.from && !segment.text.is_empty());
    transcript
        .transcription
        .sort_by_key(|segment| segment.offsets.from);
    Ok(transcript.transcription)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile {
    use super::*;
    use crate::mobile_audio::{audio_sample, AudioReader, MAX_AUDIO_BLOCK};
    use std::io::{Read, Write};

    fn model_setting() -> Result<PathBuf, String> {
        Ok(crate::mobile_dialog::storage_dir()?.join("whisper-model.json"))
    }

    pub(super) fn model() -> Option<PathBuf> {
        let from_env = std::env::var_os("OPEN_QUARTZ_WHISPER_MODEL").map(PathBuf::from);
        let configured = || {
            let json = std::fs::read(model_setting().ok()?).ok()?;
            serde_json::from_slice::<PathBuf>(&json).ok()
        };
        from_env.or_else(configured).filter(|path| path.is_file())
    }

    pub(super) fn save_model(path: &Path) -> Result<(), String> {
        let error = |err: std::io::Error| err.to_string();
        let path = path.canonicalize().map_err(error)?;
        let mut header = [0; 4];
        std::fs::File::open(&path)
            .and_then(|mut file| file.read_exact(&mut header))
            .map_err(error)?;
        if &header != b"lmgg" {
            return Err("Select a Whisper GGML .bin model".into());
        }
        let setting = model_setting()?;
        let directory = setting.parent().ok_or("Missing app model directory")?;
        std::fs::create_dir_all(directory).map_err(error)?;
        let mut pending = tempfile::NamedTempFile::new_in(directory).map_err(error)?;
        serde_json::to_writer(&mut pending, &path).map_err(|error| error.to_string())?;
        pending.flush().map_err(error)?;
        pending
            .persist(setting)
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn speech_samples(
        asset: &MediaAsset,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Vec<f32>, i64), String> {
        let source = asset
            .audio
            .as_ref()
            .ok_or("This media has no audio stream")?;
        let mut reader = AudioReader::open(Path::new(&asset.path), source.stream, cancel.clone())?;
        let range = reader.timeline_range()?;
        let video_start = audio_sample(asset.start_pts.unwrap_or(0), asset.time_base)?;
        let count = range
            .end
            .checked_sub(range.start)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or("Media is outside the supported speech duration")?;
        let capacity = count.div_ceil(3);
        if capacity == 0 || capacity > i32::MAX as usize {
            return Err("Media is outside the supported speech duration".into());
        }
        let mut mono = Vec::new();
        mono.try_reserve_exact(capacity)
            .map_err(|_| "Not enough memory to transcribe this clip")?;
        // The native audio reader produces stereo at 48 kHz. Average each
        // group of three stereo frames into one 16 kHz mono sample.
        const BLOCK: usize = MAX_AUDIO_BLOCK / 3 * 3;
        let mut stereo = vec![[0.0; 2]; BLOCK];
        let mut position = range.start;
        while position < range.end {
            let end = range.end.min(position + BLOCK as i64);
            let block = &mut stereo[..(end - position) as usize];
            reader.read(position..end, block)?;
            mono.extend(block.chunks(3).map(|samples| {
                samples
                    .iter()
                    .map(|[left, right]| left + right)
                    .sum::<f32>()
                    / (samples.len() * 2) as f32
            }));
            position = end;
        }
        Ok((
            mono,
            range.start.saturating_sub(video_start).saturating_mul(1000)
                / crate::document::SAMPLE_RATE as i64,
        ))
    }

    fn add_segment(transcript: &mut Vec<Segment>, offset: i64, from: i64, to: i64, text: &str) {
        let from = (from * 10 + offset).max(0);
        let to = to * 10 + offset;
        if to > from && !text.trim().is_empty() {
            transcript.push(Segment {
                offsets: Offsets { from, to },
                text: text.trim().into(),
            });
        }
    }

    pub(super) fn transcribe(
        asset: &MediaAsset,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Segment>, String> {
        let model = model().ok_or("Choose a local Whisper model")?;
        let (mono, offset) = speech_samples(asset, cancel)?;
        let locale =
            std::env::var("OPEN_QUARTZ_WHISPER_LANGUAGE").unwrap_or_else(|_| "auto".into());
        infer(&model, &mono, offset, &locale, cancel)
    }

    #[cfg(target_os = "ios")]
    fn infer(
        model: &Path,
        mono: &[f32],
        offset: i64,
        locale: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Segment>, String> {
        use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
        unsafe extern "C" fn should_abort(data: *mut std::ffi::c_void) -> bool {
            // The worker's Arc keeps the atomic alive for the entire call to full.
            unsafe { &*data.cast::<AtomicBool>() }.load(Ordering::Acquire)
        }
        let mut config = WhisperContextParameters::default();
        config.use_gpu(false);
        let context =
            WhisperContext::new_with_params(model, config).map_err(|error| error.to_string())?;
        let mut inference = context.create_state().map_err(|error| error.to_string())?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(
            std::thread::available_parallelism().map_or(1, |count| count.get().min(4)) as i32,
        );
        params.set_language(Some(locale));
        params.set_print_realtime(false);
        params.set_print_progress(false);
        params.set_print_timestamps(false);
        unsafe {
            params.set_abort_callback(Some(should_abort));
            params.set_abort_callback_user_data(Arc::as_ptr(cancel).cast_mut().cast());
        }
        let result = inference.full(params, mono);
        if cancel.load(Ordering::Acquire) {
            return Err("Transcription cancelled".into());
        }
        result.map_err(|error| error.to_string())?;
        let mut transcript = Vec::new();
        for segment in inference.as_iter() {
            let text = segment.to_str_lossy().map_err(|error| error.to_string())?;
            add_segment(
                &mut transcript,
                offset,
                segment.start_timestamp(),
                segment.end_timestamp(),
                &text,
            );
        }
        Ok(transcript)
    }

    #[cfg(target_os = "android")]
    fn infer(
        model: &Path,
        mono: &[f32],
        offset: i64,
        locale: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Segment>, String> {
        use std::ffi::{c_char, c_int, c_void, CStr, CString};
        use std::os::unix::ffi::OsStrExt;
        struct ResultState<'a> {
            offset: i64,
            cancel: &'a AtomicBool,
            segments: Vec<Segment>,
        }
        unsafe extern "C" fn abort(data: *mut c_void) -> bool {
            // The native call invokes both callbacks synchronously before returning.
            unsafe { &*data.cast::<ResultState<'_>>() }
                .cancel
                .load(Ordering::Acquire)
        }
        unsafe extern "C" fn segment(data: *mut c_void, from: i64, to: i64, text: *const c_char) {
            if !text.is_null() {
                let state = unsafe { &mut *data.cast::<ResultState<'_>>() };
                let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
                add_segment(&mut state.segments, state.offset, from, to, &text);
            }
        }
        type Recognize = unsafe extern "C" fn(
            *const c_char,
            *const f32,
            c_int,
            *const c_char,
            c_int,
            *mut c_void,
            unsafe extern "C" fn(*mut c_void) -> bool,
            unsafe extern "C" fn(*mut c_void, i64, i64, *const c_char),
        ) -> c_int;
        let model =
            CString::new(model.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let locale = CString::new(locale).map_err(|error| error.to_string())?;
        let workers =
            std::thread::available_parallelism().map_or(1, |count| count.get().min(4)) as c_int;
        let mut state = ResultState {
            offset,
            cancel,
            segments: Vec::new(),
        };
        let result = unsafe {
            let library = libloading::Library::new("liboq_mobile_speech.so")
                .map_err(|error| error.to_string())?;
            let recognize: libloading::Symbol<Recognize> = library
                .get(b"oq_whisper_transcribe")
                .map_err(|error| error.to_string())?;
            recognize(
                model.as_ptr(),
                mono.as_ptr(),
                mono.len() as c_int,
                locale.as_ptr(),
                workers,
                (&mut state as *mut ResultState<'_>).cast(),
                abort,
                segment,
            )
        };
        if cancel.load(Ordering::Acquire) {
            Err("Transcription cancelled".into())
        } else if result == 0 {
            Ok(state.segments)
        } else {
            Err(format!("On-device Whisper failed ({result})"))
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
use mobile::transcribe;

impl Controller {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(super) fn select_transcript_model(&mut self, path: &Path) {
        match mobile::save_model(path) {
            Ok(()) => self.open_transcript(),
            Err(error) => self.status(error),
        }
    }

    pub(super) fn open_transcript(&mut self) {
        let Some(asset) = self
            .selected_asset
            .as_deref()
            .and_then(|id| self.document.asset(id))
            .cloned()
        else {
            self.status("Select a video with audio in the media library");
            return;
        };
        if !asset.has_video() || !asset.online || asset.audio.is_none() {
            self.status("Select an online video with audio");
            return;
        }
        if self.transcript.source.as_ref() != Some(&asset)
            && self.transcript.result.as_ref().map(|(source, _)| source) != Some(&asset)
        {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            if mobile::model().is_none() {
                self.path_dialog("whisper-model");
                return;
            }
            let worker_asset = asset.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let (send, read) = mpsc::channel();
            let worker = std::thread::Builder::new()
                .name("studio-transcription".into())
                .spawn(move || {
                    let _ = send.send(transcribe(&worker_asset, &worker_cancel));
                });
            let worker = match worker {
                Ok(worker) => worker,
                Err(error) => {
                    self.status(error.to_string());
                    return;
                }
            };
            self.transcript = TranscriptPanel {
                result: None,
                source: Some(asset),
                read: Some(read),
                cancel: Some(cancel),
                worker: Some(worker),
                search: String::new(),
                selected: BTreeSet::new(),
            };
        }
        if let Some(window) = self.window.upgrade() {
            window.set_transcript_open(true);
        }
        self.publish_transcript();
    }

    pub(super) fn poll_transcript(&mut self) {
        let Some(read) = &self.transcript.read else {
            return;
        };
        let result = match read.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Transcription worker stopped".into()),
        };
        self.transcript.read = None;
        self.transcript.cancel = None;
        if let Some(worker) = self.transcript.worker.take() {
            let _ = worker.join();
        }
        let source = self.transcript.source.take();
        match result {
            Ok(segments) => self.transcript.result = source.map(|asset| (asset, segments)),
            Err(error) => self.status(error),
        }
        self.publish_transcript();
    }

    pub(super) fn publish_transcript(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window.set_transcript_busy(self.transcript.read.is_some());
        window.set_transcript_query(self.transcript.search.clone().into());
        let query = self.transcript.search.to_lowercase();
        let rows = self
            .transcript
            .result
            .iter()
            .flat_map(|(_, segments)| segments.iter().enumerate())
            .filter(|(_, segment)| segment.text.to_lowercase().contains(&query))
            .map(|(index, segment)| crate::TranscriptRow {
                index: index as i32,
                label: format!(
                    "{:.2}s · {}",
                    segment.offsets.from as f64 / 1_000.0,
                    segment.text
                )
                .into(),
                checked: self.transcript.selected.contains(&index),
            })
            .collect::<Vec<_>>();
        window.set_transcript_rows(ModelRc::new(VecModel::from(rows)));
        window.set_transcript_can_build(!self.transcript.selected.is_empty());
    }

    pub(super) fn transcript_action(&mut self, action: &str, index: i32, query: &str) {
        match action {
            "search" => self.transcript.search = query.to_owned(),
            "toggle" => {
                let Ok(index) = usize::try_from(index) else {
                    return;
                };
                if !self.transcript.selected.remove(&index) {
                    self.transcript.selected.insert(index);
                }
            }
            "close" => {
                if self.transcript.read.is_some() {
                    self.transcript = Default::default();
                }
                if let Some(window) = self.window.upgrade() {
                    window.set_transcript_open(false);
                }
            }
            "seek" | "build" => {
                let Some((asset, segments)) = &self.transcript.result else {
                    return;
                };
                if self.document.asset(&asset.id) != Some(asset) {
                    self.status(
                        "The transcript source has changed. Transcribe the current media again.",
                    );
                    return;
                }
                let fps = self.document.data.fps;
                let ranges = |segment: &Segment| -> Option<(Range<u64>, String)> {
                    let from = document::subtitle::boundary_frame(
                        fps,
                        source_ns(asset, segment.offsets.from)?,
                    )
                    .ok()?;
                    let to = document::subtitle::boundary_frame(
                        fps,
                        source_ns(asset, segment.offsets.to)?,
                    )
                    .ok()?
                    .min(asset.source_duration_frames(fps).ok()?);
                    (from < to).then(|| (from..to, segment.text.clone()))
                };
                if action == "seek" {
                    let Some((range, _)) = segments.get(index as usize).and_then(ranges) else {
                        return;
                    };
                    let id = asset.id.clone();
                    self.pause();
                    self.selected_asset = Some(id);
                    self.asset_preview = true;
                    self.source_action("seek", &range.start.to_string());
                    if let Some(window) = self.window.upgrade() {
                        window.set_transcript_open(false);
                    }
                } else {
                    let selected: Vec<_> = self
                        .transcript
                        .selected
                        .iter()
                        .filter_map(|&i| segments.get(i).and_then(ranges))
                        .collect();
                    let asset = asset.id.clone();
                    let previous = self.document.data.sequence_id.clone();
                    let result = self.document.append_transcript_cut(&asset, selected);
                    if result.is_ok() {
                        self.refresh_sequence_view(&previous);
                        if let Some(window) = self.window.upgrade() {
                            window.set_transcript_open(false);
                        }
                    }
                    self.finish_edit(result);
                }
            }
            _ => return,
        }
        self.publish_transcript();
    }
}

fn source_ns(asset: &MediaAsset, timestamp_ms: i64) -> Option<u64> {
    let audio = asset.audio.as_ref()?;
    let to_ns = |pts: i64, base: Rational| {
        i128::from(pts) * i128::from(base.numerator) * 1_000_000_000 / i128::from(base.denominator)
    };
    let value = i128::from(timestamp_ms) * 1_000_000 + to_ns(audio.start_pts, audio.time_base)
        - to_ns(asset.start_pts?, asset.time_base);
    u64::try_from(value.max(0)).ok()
}
