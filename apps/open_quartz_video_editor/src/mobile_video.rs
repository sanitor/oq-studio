use crate::document::{HdrTransfer, MediaAsset, Rational};
use open_quartz::execution::FramePipeline;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub(crate) struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ns: i64,
    pub hdr_transfer: Option<HdrTransfer>,
}

impl VideoInfo {
    fn hdr_from_code(code: i32) -> Option<HdrTransfer> {
        match code {
            1 => Some(HdrTransfer::Pq),
            2 => Some(HdrTransfer::Hlg),
            _ => None,
        }
    }
}

pub(crate) struct VideoFrame {
    pub(crate) pts_ns: i64,
    pub(crate) rgba: Vec<u8>,
}

#[cfg(target_os = "ios")]
#[path = "mobile_video_ios.rs"]
mod platform;
#[cfg(target_os = "android")]
#[path = "mobile_video_android.rs"]
mod platform;

#[cfg(all(target_os = "android", feature = "android-app"))]
pub(crate) use platform::initialize_android;
pub(crate) use platform::Encoder;
#[cfg(target_os = "ios")]
pub(crate) use platform::simulator_video_decode_enabled;
#[cfg(target_os = "android")]
pub(crate) use platform::{load_class, review_orientation, supports_x4_native_decode, with_jni};
#[cfg(all(target_os = "android", feature = "android-app", feature = "ui-automation"))]
pub(crate) use platform::{apply_android_test_orientation, force_test_compact_workspace};

pub(crate) fn probe(path: &Path) -> Result<VideoInfo, String> {
    let mut session = platform::Decoder::open(path)?;
    session.frame_at(0)?;
    Ok(session.info)
}

pub(crate) fn probe_track(path: &Path, track: u32) -> Result<(VideoInfo, VideoFrame), String> {
    let mut session = platform::Decoder::open_track(path, Some(track))?;
    let frame = session.frame_at(0)?;
    Ok((session.info, frame))
}

pub(crate) fn transcode_proxy(
    asset: &MediaAsset,
    path: &Path,
    (width, height): (u32, u32),
    byte_limit: u64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut decoder = platform::Decoder::open(Path::new(&asset.path))?;
    let info = decoder.info;
    let rate = asset.fps.unwrap_or(Rational::new(30, 1)?);
    let mut writer = Encoder::open(path, width, height, rate, 1_400_000)?;
    let mut last = None;
    let mut count = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("Proxy cancelled".into());
        }
        let Some(frame) = decoder.next_frame(true)? else { break; };
        let timestamp = u64::try_from(frame.pts_ns).map_err(|_| "Negative proxy frame timestamp")?;
        if last.is_some_and(|previous| timestamp <= previous) || last.is_none() && timestamp != 0 {
            return Err("Original media has unordered presentation timestamps".into());
        }
        let mut rgba = if (width, height) == (info.width, info.height) {
            frame.rgba
        } else {
            resize_rgba(&frame.rgba, (info.width, info.height), (width, height))?
        };
        writer.frame_time(&mut rgba, timestamp)?;
        last = Some(timestamp);
        count += 1;
        if count % 32 == 0 && path.metadata().is_ok_and(|file| file.len() > byte_limit) {
            return Err("Proxy exceeds the maximum cache size".into());
        }
    }
    let last = last.ok_or("Video has no presentation frames")?;
    let duration = u64::try_from(info.duration_ns).map_err(|_| "Invalid proxy source duration")?;
    if duration <= last {
        return Err("Original media has no final frame duration".into());
    }
    writer.finish_time(duration)
}

fn resize_rgba(input: &[u8], (in_w, in_h): (u32, u32), (out_w, out_h): (u32, u32)) -> Result<Vec<u8>, String> {
    if input.len() != in_w as usize * in_h as usize * 4 {
        return Err("Invalid decoded proxy frame extent".into());
    }
    let coordinate = |index: u32, input: u32, output: u32| {
        let center = ((2 * index + 1) * input * 128 / output).saturating_sub(128).min((input - 1) * 256);
        let first = center / 256;
        (first as usize, (first + 1).min(input - 1) as usize, center % 256)
    };
    let mix = |left: u32, right: u32, fraction: u32| (left * (256 - fraction) + right * fraction + 128) / 256;
    let xs: Vec<_> = (0..out_w).map(|x| coordinate(x, in_w, out_w)).collect();
    let stride = in_w as usize * 4;
    let mut output = vec![0; out_w as usize * out_h as usize * 4];
    for (y, row) in output.chunks_exact_mut(out_w as usize * 4).enumerate() {
        let (y0, y1, fy) = coordinate(y as u32, in_h, out_h);
        let top = &input[y0 * stride..][..stride];
        let bottom = &input[y1 * stride..][..stride];
        for (&(x0, x1, fx), pixel) in xs.iter().zip(row.chunks_exact_mut(4)) {
            for channel in 0..4 {
                let (from, to) = (x0 * 4 + channel, x1 * 4 + channel);
                let a = mix(u32::from(top[from]), u32::from(top[to]), fx);
                let b = mix(u32::from(bottom[from]), u32::from(bottom[to]), fx);
                pixel[channel] = mix(a, b, fy) as u8;
            }
        }
    }
    Ok(output)
}

pub(crate) fn verify_proxy(path: &Path, proxy: &Path, cancel: &AtomicBool) -> Result<(), String> {
    // Android's MP4 video timescale may round a microsecond timestamp to the
    // nearest 90 kHz tick. Verify every timestamp within that quantization.
    const TIMESTAMP_TOLERANCE_NS: u64 = 20_000;
    let mut source = platform::Decoder::open(path)?;
    let mut derived = platform::Decoder::open(proxy)?;
    if source.info.duration_ns.abs_diff(derived.info.duration_ns) > TIMESTAMP_TOLERANCE_NS {
        return Err(format!(
            "Proxy has different end coverage · original {} ns · proxy {} ns",
            source.info.duration_ns, derived.info.duration_ns
        ));
    }
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("Proxy cancelled".into());
        }
        match (source.next_frame(false)?, derived.next_frame(false)?) {
            (None, None) => return Ok(()),
            (Some(a), Some(b)) if a.pts_ns.abs_diff(b.pts_ns) <= TIMESTAMP_TOLERANCE_NS => {}
            (Some(a), Some(b)) => return Err(format!(
                "Proxy presentation timestamps differ · original {} ns · proxy {} ns", a.pts_ns, b.pts_ns
            )),
            _ => return Err("Proxy frame count differs from the original".into()),
        }
    }
}

struct Source {
    path: String,
    fingerprint: String,
    track: Option<u32>,
    decoder: platform::Decoder,
    #[cfg(target_os = "android")]
    converter: Option<crate::android_video_surface::SurfaceConverter>,
    uploaded_target: Option<(u64, i64)>,
}

#[derive(Default)]
pub(crate) struct PreviewSources {
    sources: BTreeMap<String, Source>,
}

impl PreviewSources {
    pub(crate) fn upload<'a>(
        &mut self,
        pipeline: &mut FramePipeline,
        inputs: impl Iterator<Item = (String, &'a MediaAsset, u64)>,
    ) -> Result<(Vec<(String, Option<i64>)>, u64), String> {
        let inputs: Vec<_> = inputs.flat_map(|(node, asset, target)| {
            let mut rear = None;
            let (path, fingerprint, track) = if let Some(proxy) = crate::panorama_input::preview_proxy(asset) {
                (&proxy.path, &proxy.fingerprint, Some(proxy.track))
            } else if let Some([front, second]) = crate::panorama_input::original_tracks(asset) {
                rear = Some((crate::panorama_input::rear_source(&node), asset, &asset.path, &asset.fingerprint, Some(second), target));
                (&asset.path, &asset.fingerprint, Some(front))
            } else {
                (&asset.path, &asset.fingerprint, None)
            };
            std::iter::once((node, asset, path, fingerprint, track, target)).chain(rear)
        }).collect();
        self.sources
            .retain(|node, _| inputs.iter().any(|(id, ..)| id == node));
        let mut timestamps = Vec::with_capacity(inputs.len());
        #[cfg(target_os = "android")]
        let mut uploaded = 0;
        #[cfg(target_os = "ios")]
        let uploaded = 0;
        for (node, asset, path, fingerprint, track, target) in inputs {
            if !self.sources.get(&node).is_some_and(|source| {
                &source.path == path && &source.fingerprint == fingerprint && source.track == track
            }) {
                #[cfg(target_os = "android")]
                let decoder = platform::Decoder::open_output(Path::new(path), track, crate::android_video_surface::enabled())?;
                #[cfg(target_os = "ios")]
                let decoder = platform::Decoder::open_surface(Path::new(path), track)?;
                let transfer = crate::panorama_input::preview_proxy(asset)
                    .map_or(asset.hdr_transfer, |proxy| proxy.hdr_transfer);
                if decoder.info.hdr_transfer != transfer {
                    return Err(format!("{} color transfer changed since import", asset.name));
                }
                if track.is_none() && (decoder.info.width, decoder.info.height) != (asset.width, asset.height) {
                    return Err(format!(
                        "{} video dimensions changed since import",
                        asset.name
                    ));
                }
                self.sources.insert(
                    node.clone(),
                    Source {
                        path: path.clone(),
                        fingerprint: fingerprint.clone(),
                        track,
                        #[cfg(target_os = "android")]
                        converter: crate::android_video_surface::enabled().then(|| {
                            crate::android_video_surface::SurfaceConverter::new(pipeline.backend(),
                                decoder.info.width, decoder.info.height, transfer.is_some())
                        }).transpose()?,
                        decoder,
                        uploaded_target: None,
                    },
                );
            }
            let source = self.sources.get_mut(&node).unwrap();
            #[cfg(target_os = "android")]
            let (width, height) = (source.decoder.info.width, source.decoder.info.height);
            let pts = match source.uploaded_target {
                Some((last, pts)) if last == target && pipeline.has_output_texture(&node) => pts,
                _ => {
                    #[cfg(target_os = "android")]
                    let pts = if let Some(converter) = &mut source.converter {
                        pipeline.backend().device.poll(wgpu::PollType::Poll).map_err(|error| error.to_string())?;
                        let last = source.uploaded_target.map(|(_, pts)| pts)
                            .filter(|_| pipeline.has_output_texture(&node));
                        let (pts, frame) = source.decoder.surface_at(target, converter, last)?;
                        if let Some(frame) = frame { pipeline.upload_gpu_input(&node, frame)?; }
                        pts
                    } else {
                        let frame = source.decoder.frame_at(target)?;
                        pipeline.upload_image(&node, &frame.rgba, width, height)?;
                        uploaded += u64::from(width) * u64::from(height) * 4;
                        frame.pts_ns
                    };
                    #[cfg(target_os = "ios")]
                    let pts = {
                        let (pts, surface) = source.decoder.surface_at(target)?;
                        pipeline.upload_videotoolbox_input(&node, &surface, pts)?;
                        pts
                    };
                    source.uploaded_target = Some((target, pts));
                    pts
                }
            };
            if let Some(front) = crate::panorama_input::primary_source(&node) {
                let first = self.sources.get(front).and_then(|source| source.uploaded_target)
                    .ok_or("Missing the matching front lens frame")?;
                if first.1.abs_diff(pts) > crate::panorama_input::LENS_SYNC_TOLERANCE_NS {
                    return Err(format!("Camera lens timestamps differ · {} ns and {pts} ns", first.1));
                }
            }
            timestamps.push((node, Some(pts)));
        }
        Ok((timestamps, uploaded))
    }

    pub(crate) fn committed_region(&mut self) {
        for source in self.sources.values_mut() {
            source.uploaded_target = None;
        }
    }
}
