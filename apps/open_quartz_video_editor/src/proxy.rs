use crate::document::{fingerprint_until, new_id, MediaAsset, ProjectData};
use crate::file_lock::{try_lock, try_lock_shared, unlock};
use crate::proxy_cache::{lock, make_room, CACHE_BYTES};
#[cfg(all(any(target_os = "macos", windows), not(all(debug_assertions, feature = "hosted-e2e"))))]
use oq_media::Session;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", windows))]
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
#[cfg(any(target_os = "macos", windows))]
use std::time::Duration;
use std::time::SystemTime;

#[derive(Default)]
pub struct Proxies {
    pub enabled: bool,
    entries: HashMap<String, CacheEntry>,
    pending: Option<Pending>,
    batch: Option<Batch>,
}

struct Batch {
    remaining: VecDeque<MediaAsset>,
    total: usize,
    inspected: usize,
    succeeded: usize,
    first_error: Option<String>,
}

impl Batch {
    fn failed(&mut self, error: String) {
        if self.first_error.is_none() {
            self.first_error = Some(error);
        }
    }

    fn progress(&self) -> String {
        format!("Preparing proxy {} of {}", self.inspected + 1, self.total)
    }
}

struct CacheEntry {
    path: PathBuf,
    original: String,
    _lease: File,
}

struct Pending {
    id: String,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<CacheEntry, String>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Proxies {
    pub fn building(&self) -> bool {
        self.pending.is_some()
    }

    pub fn start(&mut self, asset: &MediaAsset) -> Result<(), String> {
        if self.building() {
            return Err("A proxy is already being prepared".into());
        }
        if !asset.proxy_eligible() {
            return Err("Select an online video asset".into());
        }
        let directory = proxy_directory().ok_or("Proxy cache directory is unavailable")?;
        let asset = asset.clone();
        let id = asset.id.clone();
        let (sender, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let worker = std::thread::Builder::new()
            .name("oq-proxy".into())
            .spawn(move || {
                let _ = sender.send(build(&directory, &asset, &cancelled));
            })
            .map_err(|error| error.to_string())?;
        self.pending = Some(Pending {
            id,
            cancel,
            result,
            worker: Some(worker),
        });
        Ok(())
    }

    pub fn start_batch(&mut self, assets: &[MediaAsset]) -> Result<String, String> {
        if self.building() {
            return Err("A proxy is already being prepared".into());
        }
        let mut remaining: VecDeque<_> = assets
            .iter()
            .filter(|asset| asset.proxy_eligible())
            .cloned()
            .collect();
        let total = remaining.len();
        let first = remaining
            .pop_front()
            .ok_or("There are no online video assets")?;
        self.start(&first)?;
        let batch = Batch {
            remaining,
            total,
            inspected: 0,
            succeeded: 0,
            first_error: None,
        };
        let status = batch.progress();
        self.batch = Some(batch);
        Ok(status)
    }

    pub fn cancel(&self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Release);
        }
    }

    pub fn poll(&mut self) -> Option<String> {
        let job = self.pending.as_ref()?;
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Proxy worker stopped".into()),
        };
        let id = job.id.clone();
        let cancelled = job.cancel.load(Ordering::Acquire);
        self.pending = None;
        let result = if cancelled {
            Err("Proxy cancelled".into())
        } else {
            result.map(|entry| {
                self.entries.insert(id, entry);
            })
        };
        let Some(mut batch) = self.batch.take() else {
            return Some(match result {
                Ok(()) => "Proxy ready".into(),
                Err(error) if cancelled => error,
                Err(error) => format!("Proxy unavailable · {error}"),
            });
        };
        if cancelled {
            return Some(format!(
                "Proxy batch cancelled · {} of {} ready",
                batch.succeeded, batch.total
            ));
        }
        batch.inspected += 1;
        match result {
            Ok(()) => batch.succeeded += 1,
            Err(error) => batch.failed(error),
        }
        while let Some(asset) = batch.remaining.pop_front() {
            match self.start(&asset) {
                Ok(()) => {
                    let status = batch.progress();
                    self.batch = Some(batch);
                    return Some(status);
                }
                Err(error) => {
                    batch.inspected += 1;
                    batch.failed(error);
                }
            }
        }
        let detail = batch
            .first_error
            .map_or(String::new(), |error| format!(" · {error}"));
        Some(format!(
            "Proxy batch complete · {} of {} ready{detail}",
            batch.succeeded, batch.total
        ))
    }

    fn entry(&self, asset: &MediaAsset) -> Option<&CacheEntry> {
        let entry = self.entries.get(&asset.id)?;
        (self.enabled && asset.online && entry.original == asset.fingerprint).then_some(entry)
    }

    pub fn apply(&self, asset: &mut MediaAsset) {
        #[cfg(target_os = "android")]
        let requires_x4_proxy = !self.enabled && requires_x4_proxy(asset);
        if let Some(panorama) = &mut asset.panorama {
            panorama.preview_proxy = self.enabled || !asset.online;
            #[cfg(target_os = "android")]
            { panorama.preview_proxy |= requires_x4_proxy; }
            return;
        }
        if !asset.proxy_eligible() { return; }
        if let Some(entry) = self.entry(asset) {
            asset.path = entry.path.to_string_lossy().into_owned();
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                (asset.width, asset.height) = proxy_extent(asset);
            }
        }
    }

    pub fn project(&self, project: &ProjectData) -> ProjectData {
        let mut project = project.clone();
        project.assets.iter_mut().for_each(|asset| self.apply(asset));
        project
    }
}

#[cfg(target_os = "android")]
pub(crate) fn requires_x4_proxy(asset: &MediaAsset) -> bool {
    asset.online && asset.camera_proxy().is_some()
        && asset.panorama.as_ref().is_some_and(|panorama| {
            panorama.pipeline.graph().nodes.iter().any(|node|
                node.data.shader_code.starts_with("// OpenQuartz X4 calibrated preview\n"))
        })
        && !crate::mobile_video::supports_x4_native_decode(std::path::Path::new(&asset.path), &asset.fingerprint)
}

fn proxy_directory() -> Option<PathBuf> {
    std::env::var_os("OPEN_QUARTZ_PROXY_CACHE_DIR")
        .map(PathBuf::from)
        .or_else(default_proxy_directory)
}

#[cfg(target_os = "macos")]
fn default_proxy_directory() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches/OpenQuartz Studio/Proxies"))
}

#[cfg(windows)]
fn default_proxy_directory() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("OpenQuartz Studio/Proxies"))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn default_proxy_directory() -> Option<PathBuf> {
    crate::mobile_dialog::storage_dir().ok().map(|root| root.join("Proxies"))
}

fn build(
    directory: &Path,
    asset: &MediaAsset,
    cancel: &Arc<AtomicBool>,
) -> Result<CacheEntry, String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let journal = lock(&directory.join(".proxy-cache.lock"))?;
    try_lock(&journal).map_err(|_| "The proxy cache is busy")?;
    // Only this worker holds the journal. Remove staging files left behind if
    // the operating system terminated an earlier app process.
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())?.filter_map(Result::ok) {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with(".building-") && name.ends_with(".mp4")) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let original = Path::new(&asset.path);
    let fingerprint = |path: &Path| fingerprint_until(path, || cancel.load(Ordering::Acquire));
    if fingerprint(original)? != asset.fingerprint {
        return Err("Original media changed since import".into());
    }
    let cache_profile = if cfg!(any(target_os = "ios", target_os = "android")) {
        "oq-mobile-preview-360p-v1"
    } else {
        "oq-preview-360p-v2"
    };
    let key = format!(
        "{:x}",
        Sha256::digest(format!("{cache_profile}:{}", asset.fingerprint).as_bytes())
    );
    let path = directory.join(format!("{key}.mp4"));
    let meta = path.with_extension("sha256");
    let lease = lock(&path.with_extension("lock"))?;
    if let Ok(hash) = fs::read_to_string(&meta) {
        if fingerprint(&path).is_ok_and(|current| current == hash) {
            try_lock_shared(&lease).map_err(|_| "The cached proxy is busy")?;
            if let Ok(file) = File::open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
            return Ok(CacheEntry {
                path,
                original: asset.fingerprint.clone(),
                _lease: lease,
            });
        }
    }
    try_lock(&lease).map_err(|_| "The cached proxy is in use")?;
    let temp = directory.join(format!(".{}.mp4", new_id("building", 0)));
    let result: Result<(), String> = (|| {
        transcode(asset, &temp, cancel)?;
        match_frames(original, &temp, cancel)?;
        if fingerprint(original)? != asset.fingerprint {
            return Err("Original media changed during proxy preparation".into());
        }
        let bytes = fs::metadata(&temp)
            .map_err(|error| error.to_string())?
            .len();
        make_room(directory, &path, bytes)?;
        let hash = fingerprint(&temp)?;
        if cancel.load(Ordering::Acquire) {
            return Err("Proxy cancelled".into());
        }
        fs::rename(&temp, &path).map_err(|error| error.to_string())?;
        fs::write(&meta, hash).map_err(|error| error.to_string())?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    result?;
    unlock(&lease).map_err(|error| error.to_string())?;
    try_lock_shared(&lease).map_err(|_| "The new proxy is busy")?;
    Ok(CacheEntry {
        path,
        original: asset.fingerprint.clone(),
        _lease: lease,
    })
}

fn proxy_extent(asset: &MediaAsset) -> (u32, u32) {
    let scale = (640.0 / f64::from(asset.width))
        .min(360.0 / f64::from(asset.height))
        .min(1.0);
    #[cfg(windows)]
    // Preserve aspect ratio when a Media Foundation encoder needs a larger
    // minimum input extent than the source provides.
    let scale = scale.max(128.0 / f64::from(asset.width.min(asset.height)));
    let even = |value: u32| (f64::from(value) * scale / 2.0).round().max(1.0) as u32 * 2;
    (even(asset.width), even(asset.height))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn transcode(asset: &MediaAsset, destination: &Path, cancel: &AtomicBool) -> Result<(), String> {
    crate::mobile_video::transcode_proxy(asset, destination, proxy_extent(asset), CACHE_BYTES, cancel)
}

#[cfg(any(target_os = "macos", windows))]
fn transcode(asset: &MediaAsset, destination: &Path, cancel: &AtomicBool) -> Result<(), String> {
    #[cfg(all(debug_assertions, feature = "hosted-e2e"))]
    let (encoder, modern_proxy_encoder) = match std::env::var_os("OPEN_QUARTZ_HOSTED_PROXY_FFMPEG") {
        Some(path) => (path, true),
        None => (std::env::var_os("OPEN_QUARTZ_HOSTED_FFMPEG")
            .ok_or("Hosted FFmpeg executable was not configured")?, false),
    };
    #[cfg(not(all(debug_assertions, feature = "hosted-e2e")))]
    let encoder = crate::media::hardware_encoder_path()?;
    let (width, height) = proxy_extent(asset);
    #[cfg(windows)]
    if width > 640 || height > 360 {
        return Err("Source aspect ratio cannot fit the hardware proxy dimensions".into());
    }
    let filter = format!(
        "scale={}:{}:out_color_matrix=bt709:out_range=tv",
        width,
        height
    );
    let mut command = Command::new(encoder);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(all(debug_assertions, feature = "hosted-e2e"))]
    let options = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
        if modern_proxy_encoder { "-fps_mode" } else { "-vsync" },
        if modern_proxy_encoder { "passthrough" } else { "0" }];
    #[cfg(all(target_os = "macos", not(all(debug_assertions, feature = "hosted-e2e"))))]
    let options = ["-c:v", "h264_videotoolbox", "-allow_sw", "0", "-pix_fmt", "yuv420p", "-fps_mode", "passthrough"];
    #[cfg(all(windows, not(all(debug_assertions, feature = "hosted-e2e"))))]
    let options = ["-c:v", "h264_mf", "-hw_encoding", "1", "-pix_fmt", "nv12", "-fps_mode", "passthrough"];
    let mut child = command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-copyts",
            "-start_at_zero",
            "-i",
        ])
        .arg(&asset.path)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            &filter,
            "-enc_time_base",
        ])
        .arg(format!(
            "{}/{}",
            asset.time_base.numerator, asset.time_base.denominator
        ))
        .args(options)
        .args([
            "-b:v",
            "1400k",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-video_track_timescale",
        ])
        .arg(asset.time_base.denominator.to_string())
        .args(["-fs", &CACHE_BYTES.to_string(), "-n"])
        .arg(destination)
        .env_remove("DYLD_LIBRARY_PATH")
        .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Proxy cancelled".into());
        }
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("Proxy encoder exited with {status}")),
            None => std::thread::park_timeout(Duration::from_millis(20)),
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn match_frames(original: &Path, proxy: &Path, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    crate::mobile_video::verify_proxy(original, proxy, cancel)
}

#[cfg(all(any(target_os = "macos", windows), not(all(debug_assertions, feature = "hosted-e2e"))))]
fn match_frames(original: &Path, proxy: &Path, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let mut original =
        Session::open_with_cancel(original, cancel.clone()).map_err(|error| error.to_string())?;
    let mut proxy =
        Session::open_with_cancel(proxy, cancel.clone()).map_err(|error| error.to_string())?;
    let duration = |session: &Session| {
        session
            .source_info()
            .duration_ns()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "Video duration is unknown".to_owned())
    };
    let original_duration = duration(&original)?;
    let proxy_duration = duration(&proxy)?;
    let mut last = None;
    loop {
        let source = original.next_frame().map_err(|error| error.to_string())?;
        let derived = proxy.next_frame().map_err(|error| error.to_string())?;
        match (source, derived) {
            (None, None) => break,
            (Some(source), Some(derived)) => {
                let pts = source
                    .frame
                    .pts_ns()
                    .ok_or("Unknown source frame timestamp")?;
                if derived.frame.pts_ns() != Some(pts) {
                    return Err("Proxy presentation timestamps differ from the original".into());
                }
                last = Some((pts, source, derived));
            }
            _ => return Err("Proxy frame count differs from the original".into()),
        }
    }
    let (last_pts, source, derived) = last.ok_or("Video has no presentation frames")?;
    // The project keeps the original edit bounds. A new MP4 may report a
    // different container duration after reordering the same presentation frames.
    let tail_end = |frame: oq_media::FrameLease, duration| {
        frame
            .frame
            .presentation_end_ns()
            .map(|end| {
                end.unwrap_or(last_pts)
                    .min(duration)
                    .min(original_duration)
                    .max(last_pts)
            })
            .map_err(|error| error.to_string())
    };
    if tail_end(source, original_duration)? != tail_end(derived, proxy_duration)? {
        return Err("Proxy does not preserve the original tail frame coverage".into());
    }
    Ok(())
}

#[cfg(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))]
fn match_frames(original: &Path, proxy: &Path, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    use oq_media::hosted_video::Reader;
    let mut original = Reader::open(original)?;
    let mut proxy = Reader::open(proxy)?;
    let duration = |reader: &Reader| reader.info.duration_ns()?.ok_or_else(|| "Unknown video duration".to_owned());
    let original_duration = duration(&original)?;
    let proxy_duration = duration(&proxy)?;
    let mut tail = None;
    loop {
        if cancel.load(Ordering::Acquire) { return Err("Proxy cancelled".into()); }
        match (original.decode()?, proxy.decode()?) {
            (None, None) => break,
            (Some(source), Some(derived)) if source.pts_ns == derived.pts_ns => {
                let end = |pts, declared: Option<i64>, duration| pts + declared.unwrap_or(0).min(duration - pts).max(0);
                tail = Some((end(source.pts_ns, source.duration_ns, original_duration),
                    end(derived.pts_ns, derived.duration_ns, proxy_duration.min(original_duration))));
            }
            (Some(_), Some(_)) => return Err("Proxy presentation timestamps differ from the original".into()),
            _ => return Err("Proxy frame count differs from the original".into()),
        }
    }
    let (original, proxy) = tail.ok_or("Video has no presentation frames")?;
    if original != proxy {
        return Err(format!("Proxy does not preserve the original tail frame coverage ({original} ns vs {proxy} ns)"));
    }
    Ok(())
}
