use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
use crate::document::{
    fingerprint, new_id, AudioAsset, MediaAsset, PanoramaAsset, PanoramaProxy,
    PanoramaProxyTiming, Rational,
};
use crate::panorama_container::{video_tracks, VideoTrack};
use crate::panorama_media::{hardware_probe, ImportError, TrackInfo};
#[cfg(any(target_os = "macos", windows))]
use oq_media::{AudioReader, StereoSample, MAX_AUDIO_BLOCK};
#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::mobile_audio::{AudioReader, StereoSample, MAX_AUDIO_BLOCK};
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};
use telemetry_parser::rig::{
    geometry::{Lens, LensModel, PictureDims, ProjectionKind},
    CameraRig, RigPicture,
};
use telemetry_parser::tags_impl::{GetWithType, GroupId, TagId};

pub(crate) fn import(path: &Path) -> Result<MediaAsset, ImportError> {
    let selected = path.canonicalize()?;
    let from_proxy = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lrf"));
    let original = if from_proxy {
        companion(&selected, "osv")?.ok_or("Keep the matching DJI OSV beside its LRF proxy")?
    } else {
        selected.clone()
    };
    let tracks = video_tracks(&original)?;
    let [first_track, second_track] = tracks.as_slice() else {
        return Err("DJI OSV must contain two separate lens tracks".into());
    };
    let edge = first_track.width;
    if edge == 0
        || edge != first_track.height
        || edge != second_track.width
        || edge != second_track.height
    {
        return Err("DJI OSV must contain two equally sized square lens pictures".into());
    }
    let (rig, identity) = camera_metadata(&original)?;
    let pipeline = stitch_pipeline(&rig, [first_track, second_track])?;
    let (first, frame) = hardware_probe(&original, first_track.id)?;
    let (second, other_frame) = hardware_probe(&original, second_track.id)?;
    if first.codec != "hevc"
        || second.codec != "hevc"
        || first.time_base != second.time_base
        || first.start_pts != second.start_pts
        || first.average_frame_rate != second.average_frame_rate
        || frame.pts_ns() != Some(0)
        || other_frame.pts_ns() != Some(0)
    {
        return Err("DJI OSV lens tracks must share a seekable HEVC picture clock".into());
    }
    let duration = first
        .duration_pts
        .zip(second.duration_pts)
        .map(|(a, b)| a.min(b))
        .ok_or("Missing DJI lens duration")?;
    let frame_rate = first
        .average_frame_rate
        .ok_or("Missing DJI original frame rate")?;
    let fps = Rational::new(frame_rate.numerator, frame_rate.denominator)?;
    let audio = crate::media::audio_metadata(&original)?;
    let candidate = if from_proxy {
        Some(selected)
    } else {
        companion(&original, "lrf").unwrap_or(None)
    };
    let camera_proxy = match candidate {
        Some(path) => match verify_proxy(
            &path,
            &original,
            &identity,
            &first,
            duration,
            audio.as_ref(),
        ) {
            Ok(proxy) => Some(proxy),
            Err(error) if !from_proxy => {
                eprintln!("Skipping DJI camera proxy {}: {error}", path.display());
                None
            }
            Err(error) => return Err(error),
        },
        None => None,
    };
    let checksum = fingerprint(&original)?;
    Ok(MediaAsset {
        id: new_id("asset", 0),
        name: original
            .file_name()
            .ok_or("Missing DJI original filename")?
            .to_string_lossy()
            .into_owned(),
        path: original.to_string_lossy().into_owned(),
        fingerprint: checksum.clone(),
        size_bytes: original.metadata()?.len(),
        still: false,
        width: edge
            .checked_mul(2)
            .ok_or("DJI panorama dimensions overflow")?,
        height: edge,
        duration_pts: Some(duration),
        start_pts: first.start_pts,
        time_base: Rational::new(first.time_base.numerator, first.time_base.denominator)?,
        fps: Some(fps),
        camera_log: None,
        hdr_transfer: frame.hdr_transfer(),
        has_audio: audio.is_some(),
        audio,
        online: true,
        panorama: Some(PanoramaAsset {
            original_fingerprint: checksum,
            original_tracks: Some([first_track.id, second_track.id]),
            camera_proxy,
            preview_proxy: from_proxy,
            pipeline,
        }),
    })
}

fn companion(path: &Path, extension: &str) -> Result<Option<PathBuf>, ImportError> {
    let expected = path.with_extension(extension);
    let filename = expected.file_name().ok_or("Missing DJI filename")?;
    let parent = path.parent().ok_or("Missing DJI media directory")?;
    let mut candidates = std::fs::read_dir(parent)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().eq_ignore_ascii_case(filename));
    let first = candidates.next();
    if candidates.next().is_some() {
        return Err("Multiple matching DJI files differ only by filename case".into());
    }
    Ok(first.map(|entry| entry.path().canonicalize()).transpose()?)
}

struct RecordingIdentity {
    serial: String,
    first_capture_us: u64,
}

fn camera_metadata(path: &Path) -> Result<(CameraRig, RecordingIdentity), ImportError> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    // The metadata is the same DJI MP4 extension in both containers. The
    // telemetry reader recognizes its OSV extension, including in probe mode.
    let input = telemetry_parser::Input::from_stream_with_options(
        &mut file,
        size,
        path.with_extension("osv"),
        |_| {},
        Arc::new(AtomicBool::new(false)),
        telemetry_parser::InputOptions {
            probe_only: true,
            dont_look_for_sidecar_files: true,
            ..Default::default()
        },
    )?;
    let rig =
        telemetry_parser::util::camera_rig(&input).ok_or("Missing DJI camera lens calibration")?;
    if rig.brand != "DJI" || rig.model != "Osmo 360" {
        return Err("This DJI panorama path supports Osmo 360 recordings".into());
    }
    let header: &serde_json::Value = input
        .samples
        .as_ref()
        .into_iter()
        .flatten()
        .filter_map(|sample| sample.tag_map.as_ref()?.get(&GroupId::Default))
        .find_map(|tags| tags.get_t(TagId::Metadata))
        .ok_or("Missing DJI recording metadata")?;
    let header = &header["clip_meta_header"];
    let serial = header["product_sn"]
        .as_str()
        .filter(|serial| !serial.is_empty())
        .ok_or("Missing DJI camera identity")?
        .to_owned();
    let first_capture_us = header["clip_timestamp"]
        .as_u64()
        .ok_or("Missing DJI recording clock")?;
    Ok((
        rig,
        RecordingIdentity {
            serial,
            first_capture_us,
        },
    ))
}

fn verify_proxy(
    path: &Path,
    original_path: &Path,
    original_id: &RecordingIdentity,
    original: &TrackInfo,
    common_duration: i64,
    original_audio: Option<&AudioAsset>,
) -> Result<PanoramaProxy, ImportError> {
    let (_, identity) = camera_metadata(path)?;
    if identity.serial != original_id.serial {
        return Err("DJI OSV and LRF were recorded by different cameras".into());
    }
    let tracks = video_tracks(path)?;
    let [track] = tracks.as_slice() else {
        return Err("DJI LRF must contain one video track".into());
    };
    if track.height.checked_mul(2) != Some(track.width) || track.height == 0 {
        return Err("DJI LRF must contain two side-by-side square lens pictures".into());
    }
    let (info, frame) = hardware_probe(path, track.id)?;
    let rate = info
        .average_frame_rate
        .ok_or("Unknown DJI proxy frame rate")?;
    let fps = Rational::new(rate.numerator, rate.denominator)?;
    let period = i64::try_from(fps.frames_to_ns(1)?)?;
    let primary_duration = TrackInfo {
        duration_pts: Some(common_duration),
        ..original.clone()
    }
    .duration_ns()?
    .ok_or("Unknown DJI original duration")?;
    let proxy_duration = info.duration_ns()?.ok_or("Unknown DJI proxy duration")?;
    let offset_ns = i64::try_from(
        (i128::from(original_id.first_capture_us) - i128::from(identity.first_capture_us)) * 1_000,
    )?;
    if !matches!(info.codec.as_str(), "h264" | "hevc")
        || frame.pts_ns() != Some(0)
        || offset_ns.unsigned_abs() > (2 * period) as u64
        || proxy_duration
            .saturating_sub(offset_ns)
            .abs_diff(primary_duration)
            > (2 * period) as u64
    {
        return Err(
            "DJI proxy presentation times or coverage do not match its OSV original".into(),
        );
    }
    let aligned_audio = original_audio.and_then(|original| {
        let proxy = crate::media::audio_metadata(path).ok().flatten()?;
        if original.channels != proxy.channels {
            return None;
        }
        let offset = audio_alignment(original_path, original.stream, path, proxy.stream)?;
        Some((proxy.stream, offset))
    });
    Ok(PanoramaProxy {
        path: path.to_string_lossy().into_owned(),
        fingerprint: fingerprint(path)?,
        track: track.id,
        left_is_first: true,
        size: Some([track.width, track.height]),
        hdr_transfer: frame.hdr_transfer(),
        timing: Some(PanoramaProxyTiming {
            fps,
            source_offset_ns: offset_ns,
            last_frame: fps.ns_to_frames_floor(u64::try_from(proxy_duration - 1)?)?,
        }),
        audio_stream: aligned_audio.map(|(stream, _)| stream),
        audio_offset_samples: aligned_audio.map(|(_, offset)| offset),
        online: true,
    })
}

fn audio_alignment(
    original: &Path,
    original_stream: usize,
    proxy: &Path,
    proxy_stream: usize,
) -> Option<i64> {
    // The AAC clock can have its own encoder lead. Match the first block of
    // decoded audio independently of the video capture timestamp.
    const SEARCH: usize = 4_800;
    const STEP: usize = 16;
    let read = |path: &Path, stream| {
        let cancel = Arc::new(AtomicBool::new(false));
        #[cfg(any(target_os = "macos", windows))]
        let mut reader = AudioReader::open(path, stream, cancel).ok()?;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let mut reader = AudioReader::open_prefix(path, stream, cancel, 1).ok()?;
        let mut samples = vec![[0.0; 2]; MAX_AUDIO_BLOCK * 3];
        for (i, block) in samples.chunks_mut(MAX_AUDIO_BLOCK).enumerate() {
            let start = (i * MAX_AUDIO_BLOCK) as i64;
            reader.read(start..start + block.len() as i64, block).ok()?;
        }
        Some(samples)
    };
    let a = read(original, original_stream)?;
    let b = read(proxy, proxy_stream)?;
    let mono = |sample: StereoSample| f64::from(sample[0] + sample[1]);
    let score = |lag: isize, stride: usize| {
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for i in (SEARCH..a.len() - SEARCH).step_by(stride) {
            let j = i.checked_add_signed(lag).unwrap();
            let x = mono(a[i]) - mono(a[i - 2]);
            let y = mono(b[j]) - mono(b[j.saturating_sub(2)]);
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        if aa > 1e-7 && bb > 1e-7 {
            ab / (aa * bb).sqrt()
        } else {
            0.0
        }
    };
    let bound = SEARCH as isize;
    let coarse = (-bound..=bound)
        .step_by(STEP)
        .map(|lag| (lag, score(lag, STEP)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let fine = ((coarse.0 - STEP as isize).max(-bound)..=(coarse.0 + STEP as isize).min(bound))
        .map(|lag| (lag, score(lag, 4)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    (fine.1 >= 0.60).then_some(fine.0 as i64)
}

fn stitch_pipeline(rig: &CameraRig, tracks: [&VideoTrack; 2]) -> Result<ClipPipeline, ImportError> {
    let ProjectionKind::Rig { cameras, .. } = &rig.projection.kind else {
        return Err("DJI panoramic calibration must describe a dual-lens rig".into());
    };
    if rig.pictures != [RigPicture::VideoTrack(0), RigPicture::VideoTrack(1)] || cameras.len() != 2
    {
        return Err("DJI panoramic calibration must bind two video tracks".into());
    }
    let dims = tracks.map(|track| PictureDims::new(track.width, track.height));
    rig.projection.validate(&dims)?;
    let lens_for = |track: usize| {
        cameras
            .iter()
            .find(|lens| lens.picture.input as usize == track)
            .ok_or("Missing DJI lens calibration for a video track")
    };
    let shader = include_str!("panorama_dji.wgsl")
        .replace("FIRST_LENS", &shader_lens(lens_for(0)?, dims[0])?)
        .replace("SECOND_LENS", &shader_lens(lens_for(1)?, dims[1])?);
    let mut pipeline = ClipPipeline::default();
    let id = pipeline.add_serial(SOURCE_ID, &shader, "360 Stitch")?;
    let mut node = pipeline
        .graph()
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or("Missing DJI stitch node")?
        .clone();
    node.data
        .uniforms
        .insert("Horizontal_FOV".into(), serde_json::json!(90.0));
    node.data
        .uniforms
        .insert("Perspective".into(), serde_json::json!(0));
    for name in ["Yaw", "Pitch"] {
        node.data
            .uniforms
            .insert(name.into(), serde_json::json!(0.0));
    }
    pipeline.apply_command(open_quartz::project::GraphCommand::UpdateNode { node })?;
    Ok(pipeline)
}

fn shader_lens(lens: &Lens, dims: PictureDims) -> Result<String, ImportError> {
    let LensModel::ThetaPoly { k, p } = lens.intrinsics.model else {
        return Err("Unsupported DJI fisheye calibration model".into());
    };
    if lens.mirror || lens.picture.rect.is_some() || lens.intrinsics.skew != 0.0 {
        return Err("Unsupported DJI lens picture transform".into());
    }
    let q = lens.rotation.inverse();
    let limit = lens.effective_fov_limit();
    let row = |i: usize, size: u32| {
        let [a, b] = lens.calib_to_picture.a[i];
        vector([a, b, lens.calib_to_picture.t[i]].map(|part| part / f64::from(size)))
    };
    Ok(format!(
        "Lens({}, {}, {}, {}, {:.12}, {}, {}, {}, {limit:.12})",
        vector([q.x, q.y, q.z, q.w]),
        vector(lens.intrinsics.focal),
        vector(lens.intrinsics.centre),
        vector([k[0], k[1], k[2], k[3]]),
        k[4],
        vector(p),
        row(0, dims.width),
        row(1, dims.height)
    ))
}

fn vector<const N: usize>(values: [f64; N]) -> String {
    let values = values.map(|value| format!("{value:.12}")).join(", ");
    format!("vec{N}f({values})")
}
