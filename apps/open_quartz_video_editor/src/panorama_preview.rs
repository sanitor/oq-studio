use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
#[cfg(any(windows, target_os = "macos"))]
use crate::document::EditorDocument;
use crate::document::{MediaAsset, PanoramaAsset, PanoramaProxy, Rational};
use crate::panorama_media::{hardware_probe, CameraFrame, ImportError, TrackInfo};
use crate::panorama_container::{video_tracks, VideoTrack};
use crate::panorama_alignment::{estimate_roll, LENS_PREVIEW_SIZE};
use crate::panorama_calibration::{read_x4_calibration, read_x4_record, LensCalibration};
use std::path::{Path, PathBuf};

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn prepare(source: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let original = source.canonicalize()?;
    let tracks = crate::panorama_container::video_tracks(&original)?;
    let model = CameraModel::for_tracks(&tracks)
        .ok_or("Calibrated preview requires supported Insta360 dual-lens tracks")?;
    let asset = import(&original, &tracks, None)?;
    let workspace = tempfile::Builder::new().prefix("oq-panorama-preview-").tempdir()?;
    let asset_id = asset.id.clone();
    let fps = asset.fps.ok_or("INSV frame rate is unavailable")?;
    let mut document = EditorDocument::default();
    document.set_sequence(1920, 960, fps)?;
    document.add_asset(asset)?;
    let track = document.data.tracks[0].id.clone();
    document.place_clip(&asset_id, &track, None)?;
    let path = workspace.path().join(match model {
        CameraModel::X4 => "Insta360 X4 Calibration Preview.oqvideo.json",
        CameraModel::X5 => "Insta360 X5 Calibration Preview.oqvideo.json",
    });
    document.save_as(path.clone())?;
    let _ = workspace.keep();
    Ok(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraModel {
    X4,
    X5,
}

impl CameraModel {
    fn for_tracks(tracks: &[VideoTrack]) -> Option<Self> {
        match tracks {
            [front, rear] if [front.id, rear.id] == [1, 2]
                && front.width == front.height
                && (front.width, front.height) == (rear.width, rear.height) =>
            {
                match front.width {
                    3840 => Some(Self::X4),
                    1920 => Some(Self::X5),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

pub(crate) fn supports_tracks(tracks: &[VideoTrack]) -> bool {
    CameraModel::for_tracks(tracks).is_some()
}

pub(crate) fn import_proxy(proxy: &Path) -> Result<MediaAsset, ImportError> {
    let proxy = proxy.canonicalize()?;
    let original = matching_file(&proxy, true)
        .ok_or("An LRV is a camera proxy. Keep its matching INSV in the same folder.")?;
    let tracks = video_tracks(&original)?;
    import(&original, &tracks, Some(&proxy))
}

pub(crate) fn import(
    original: &Path, tracks: &[VideoTrack], requested_proxy: Option<&Path>,
) -> Result<MediaAsset, ImportError> {
    let expected_model = CameraModel::for_tracks(tracks)
        .ok_or("Unsupported Insta360 dual-lens track layout")?;
    let identity = recording_identity(original)?;
    if identity.model != expected_model {
        return Err("Unsupported INSV lens dimensions for this camera model".into());
    }
    if identity.model == CameraModel::X5 && requested_proxy.is_some() {
        return Err("X5 camera proxies are unsupported. Import the matching INSV original.".into());
    }
    let lenses = read_x4_calibration(&mut std::fs::File::open(original)?)?;
    let fingerprint = crate::document::fingerprint(original)?;
    let original_tracks = [tracks[0].id, tracks[1].id];
    #[cfg(target_os = "android")]
    let proxy_only = !crate::mobile_video::supports_x4_native_decode(original, &fingerprint);
    #[cfg(not(target_os = "android"))]
    let proxy_only = false;
    let matched = if identity.model == CameraModel::X4 {
        requested_proxy.map(Path::to_path_buf).or_else(|| matching_file(original, false))
    } else {
        None
    };
    if proxy_only && matched.is_none() {
        return Err(match identity.model {
            CameraModel::X4 => "This device cannot hardware-decode the 3840 × 3840 X4 lens tracks. Keep the matching LRV beside the INSV to edit using its camera proxy.",
            CameraModel::X5 => "This device cannot hardware-decode both X5 lens tracks.",
        }.into());
    }
    let (front, rear, decoded) = inspect_original_pair(original, original_tracks, proxy_only)?;
    if front.codec != "hevc" || rear.codec != "hevc"
        || front.time_base != rear.time_base || front.start_pts != rear.start_pts
        || front.average_frame_rate != rear.average_frame_rate
        || decoded.as_ref().is_some_and(|(front, rear)| front.pts_ns() != rear.pts_ns())
    {
        return Err("INSV lens tracks must share a HEVC picture clock and first timestamp".into());
    }
    let duration = front.duration_pts.zip(rear.duration_pts)
        .map(|(front, rear)| front.min(rear)).ok_or("Unknown INSV lens duration")?;
    let fps = front.average_frame_rate.ok_or("INSV frame rate is unavailable")?;
    let fps = Rational::new(fps.numerator, fps.denominator)?;
    let time_base = Rational::new(front.time_base.numerator, front.time_base.denominator)?;
    let audio = crate::media::audio_metadata(original)?;
    let camera_proxy = match matched {
        Some(path) => match validate_proxy(&path, &identity, &front, duration, audio.as_ref()) {
            Ok(proxy) => Some(proxy),
            Err(error) if requested_proxy.is_none() && !proxy_only => {
                eprintln!("Skipping X4 camera proxy {}: {error}", path.display());
                None
            }
            Err(error) => return Err(error),
        },
        None => None,
    };
    let rear_roll = decoded.as_ref().and_then(|(front, rear)| estimate_first_pair_roll(&lenses, front, rear))
        .unwrap_or(0.0);
    let pipeline = stitch_pipeline(original, identity.model, &lenses, rear_roll)?;
    Ok(MediaAsset {
        id: crate::document::new_id("asset", 0),
        name: original.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        path: original.to_string_lossy().into_owned(),
        fingerprint: fingerprint.clone(),
        size_bytes: original.metadata()?.len(),
        still: false,
        width: 3840,
        height: 1920,
        duration_pts: Some(duration),
        start_pts: front.start_pts,
        time_base,
        fps: Some(fps),
        hdr_transfer: None,
        camera_log: None,
        has_audio: audio.is_some(),
        audio,
        online: true,
        panorama: Some(PanoramaAsset {
            original_fingerprint: fingerprint,
            original_tracks: Some(original_tracks),
            camera_proxy,
            preview_proxy: requested_proxy.is_some() || proxy_only,
            pipeline,
        }),
    })
}

fn inspect_original_pair(
    original: &Path, [front_id, rear_id]: [u32; 2], proxy_only: bool,
) -> Result<(TrackInfo, TrackInfo, Option<(CameraFrame, CameraFrame)>), ImportError> {
    #[cfg(target_os = "android")]
    if proxy_only {
        let (_, front) = crate::panorama_media::mobile_track_info(original, front_id)?;
        let (_, rear) = crate::panorama_media::mobile_track_info(original, rear_id)?;
        return Ok((front, rear, None));
    }
    #[cfg(not(target_os = "android"))]
    let _ = proxy_only;
    let (front, front_frame) = hardware_probe(original, front_id)?;
    let (rear, rear_frame) = hardware_probe(original, rear_id)?;
    Ok((front, rear, Some((front_frame, rear_frame))))
}

fn estimate_first_pair_roll(
    lenses: &[LensCalibration; 2], front: &CameraFrame, rear: &CameraFrame,
) -> Option<f64> {
    if !lenses.iter().all(|lens| lens.lens_type == 71) {
        return None;
    }
    let size = LENS_PREVIEW_SIZE;
    let front = front.luma_thumbnail(size).ok()?;
    let rear = rear.luma_thumbnail(size).ok()?;
    let mut pair = Vec::with_capacity(size * size * 2);
    for (front, rear) in front.chunks_exact(size).zip(rear.chunks_exact(size)) {
        pair.extend_from_slice(front);
        pair.extend_from_slice(rear);
    }
    estimate_roll(lenses, &pair)
}

fn matching_file(path: &Path, find_original: bool) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_str()?;
    let parts: Vec<_> = stem.split('_').collect();
    let [prefix, date, time, lens, recording] = parts.as_slice() else { return None };
    let expected = if find_original {
        if !prefix.eq_ignore_ascii_case("LRV") || *lens != "01" { return None; }
        format!("VID_{date}_{time}_00_{recording}.insv")
    } else {
        if !prefix.eq_ignore_ascii_case("VID") || *lens != "00" { return None; }
        format!("LRV_{date}_{time}_01_{recording}.lrv")
    };
    let parent = path.parent()?;
    let mut matches = std::fs::read_dir(parent).ok()?.filter_map(Result::ok).filter(|entry| {
        entry.file_name().eq_ignore_ascii_case(&expected)
    });
    let first = matches.next()?.path().canonicalize().ok()?;
    matches.next().is_none().then_some(first)
}

#[derive(PartialEq, Eq)]
struct RecordingIdentity {
    model: CameraModel,
    serial: Vec<u8>,
    created: u64,
    first_exposure: u64,
}

fn recording_identity(path: &Path) -> Result<RecordingIdentity, ImportError> {
    let bytes = read_x4_record(&mut std::fs::File::open(path)?, 1, 1024 * 1024)?;
    let mut serial = Vec::new();
    let mut created = 0;
    let mut first_exposure = 0;
    let mut model = None;
    crate::panorama_motion::fields(&bytes, |field, number, value| match field {
        1 => serial = value.to_vec(),
        2 => model = match value {
            b"Insta360 X4" => Some(CameraModel::X4),
            b"Insta360 X5" => Some(CameraModel::X5),
            _ => None,
        },
        7 => created = number,
        24 => first_exposure = number,
        _ => {}
    })?;
    let model = model.ok_or("Unsupported INSV camera model")?;
    if serial.is_empty() || created == 0 || first_exposure == 0 {
        return Err("Missing INSV recording identity".into());
    }
    Ok(RecordingIdentity { model, serial, created, first_exposure })
}

fn validate_proxy(
    path: &Path, identity: &RecordingIdentity, original: &TrackInfo, duration: i64,
    original_audio: Option<&crate::document::AudioAsset>,
) -> Result<PanoramaProxy, ImportError> {
    if recording_identity(path)? != *identity {
        return Err("LRV camera and exposure identity do not match the X4 original".into());
    }
    let tracks = video_tracks(path)?;
    let [track] = tracks.as_slice() else { return Err("X4 LRV must contain one video track".into()); };
    if (track.width, track.height) != (1664, 832) {
        return Err("X4 LRV must contain a 1664 × 832 side-by-side image".into());
    }
    let (info, frame) = hardware_probe(path, track.id)?;
    if info.codec != "h264" || info.time_base != original.time_base
        || info.start_pts != original.start_pts || info.average_frame_rate != original.average_frame_rate
        || info.duration_pts != Some(duration) || frame.pts_ns() != Some(0)
    {
        return Err("LRV origin, frame rate or coverage differs from its X4 original".into());
    }
    let audio_stream = original_audio.and_then(|original| {
        let proxy = crate::media::audio_metadata(path).ok().flatten()?;
        (original.time_base == proxy.time_base && original.start_pts == proxy.start_pts
            && original.rate == proxy.rate && original.channels == proxy.channels).then_some(proxy.stream)
    });
    Ok(PanoramaProxy {
        path: path.to_string_lossy().into_owned(),
        fingerprint: crate::document::fingerprint(path)?,
        track: track.id,
        left_is_first: false,
        size: None,
        hdr_transfer: frame.hdr_transfer(),
        timing: None,
        audio_offset_samples: None,
        audio_stream,
        online: true,
    })
}

fn stitch_pipeline(original: &Path, model: CameraModel, lenses: &[LensCalibration; 2], rear_roll: f64) -> Result<ClipPipeline, ImportError> {
    let mut pipeline = ClipPipeline::default();
    let node_id = pipeline.add_serial(SOURCE_ID, &shader(lenses, 2.0, rear_roll), "360 Stitch")?;
    let mut node = pipeline
        .graph()
        .nodes
        .iter()
        .find(|node| node.id == node_id)
        .ok_or("Panorama preview node missing")?
        .clone();
    node.data
        .uniforms
        .insert("Horizontal_FOV".into(), serde_json::json!(90.0));
    node.data.uniforms.insert("Stabilization".into(), serde_json::json!(0.0));
    node.data.uniforms.insert("Horizon_Lock".into(), serde_json::json!(false));
    node.data.uniforms.insert("Heading_Lock".into(), serde_json::json!(false));
    node.data.uniforms.insert("Perspective".into(), serde_json::json!(0));
    for name in ["Yaw", "Pitch"] {
        node.data.uniforms.insert(name.into(), serde_json::json!(0.0));
    }
    if model == CameraModel::X4 {
        match crate::panorama_motion::read_poses(
            &mut std::fs::File::open(original)?,
            &original.to_string_lossy(),
        ) {
            Ok(poses) => {
                node.data.extra.insert(
                    crate::panorama_motion::POSE_KEY.into(),
                    serde_json::to_value(poses)?,
                );
            }
            Err(error) => eprintln!("X4 motion unavailable: {error}"),
        }
    }
    pipeline.apply_command(open_quartz::project::GraphCommand::UpdateNode { node })?;
    Ok(pipeline)
}

fn shader(lenses: &[LensCalibration; 2], aspect: f64, rear_roll: f64) -> String {
    fn args(lens: &LensCalibration, index: usize) -> String {
        let ([fx, fy], [cx, cy]) = lens.square_tile_projection(index);
        format!("vec4f({:.9},{:.9},{:.9},{:.9}), vec4f({:.9},{:.9},{:.9},{:.9}), vec2f({:.9},{:.9}), {}.0",
            fx, fy, cx, cy,
            lens.xi, lens.radial[0], lens.radial[1], lens.radial[2],
            lens.tangential[0], lens.tangential[1], index)
    }
    let angles = |index: usize| {
        let [yaw, pitch, roll] = lenses[index].yaw_pitch_roll_degrees.map(f64::to_radians);
        format!("vec3f({yaw:.9},{pitch:.9},{roll:.9})")
    };
    let x4_bare = lenses.iter().all(|lens| lens.lens_type == 71);
    let half_fov = if x4_bare {
        100.0_f64.to_radians()
    } else {
        1.75
    };
    let blend_belt = if x4_bare {
        f64::from(lenses[0].blend_angle_degrees.unwrap_or(190) - 180).to_radians()
    } else {
        -1.0
    };
    include_str!("panorama_preview.wgsl")
        .replace("FRONT_CALIBRATION", &args(&lenses[0], 0))
        .replace("REAR_CALIBRATION", &args(&lenses[1], 1))
        .replace("FRONT_ANGLES", &angles(0))
        .replace("REAR_ANGLES", &angles(1))
        .replace("STITCH_HALF_FOV", &format!("{half_fov:.9}"))
        .replace("STITCH_BLEND_BELT", &format!("{blend_belt:.9}"))
        .replace("REAR_ROLL", &format!("{rear_roll:.9}"))
        .replace("SEQUENCE_ASPECT", &format!("{aspect:.9}"))
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "requires native VideoToolbox decoding for both HEVC tracks"]
    fn x5_4k_original_imports_as_a_calibrated_two_track_clip() {
        crate::media::configure_runtime().unwrap();
        let path = crate::media::test_fixture("x5-4k-dual-fisheye.insv");
        let asset = crate::media::import(&path).unwrap();
        let source = asset.panorama.as_ref().expect("both lenses belong to one panoramic asset");
        assert_eq!(source.original_tracks, Some([1, 2]));
        assert_eq!((asset.width, asset.height), (3840, 1920));
        let stitch = source.pipeline.graph().nodes.iter()
            .find(|node| super::ClipPipeline::is_panorama_preview(node))
            .expect("the X5 calibration supplies a stitch node");
        assert!(!stitch.data.extra.contains_key(crate::panorama_motion::POSE_KEY));
        assert!(source.camera_proxy.is_none());
    }

    #[test]
    fn x4_preview_shader_accepts_default_and_recorded_blend_angles() {
        for recorded in [None, Some(180), Some(186)] {
            let lenses = std::array::from_fn(|eye| super::LensCalibration {
                xi: 1.94817,
                focal: [4618.37, 4617.04],
                principal_point: [2813.0 + eye as f64 * 5632.0, 2819.0],
                yaw_pitch_roll_degrees: [0.0, 0.0, 90.0],
                translation: [0.0; 3],
                radial: [0.376, 1.411, -4.225],
                tangential: [-0.00144, 0.00059],
                calibration_size: [11264.0, 5632.0],
                lens_type: 71,
                blend_angle_degrees: recorded,
            });
            let source = super::shader(&lenses, 2.0, 0.01);
            let belt = f64::from(recorded.unwrap_or(190) - 180).to_radians();
            assert!(source.contains(&format!("const blendBelt: f32 = {belt:.9};")));
            let module = naga::front::wgsl::parse_str(&source).unwrap();
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap();
        }
    }
}
