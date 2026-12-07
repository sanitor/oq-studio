use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
use crate::document::{EditorDocument, Rational};
use crate::panorama_calibration::{read_x4_calibration, LensCalibration};
use std::path::{Path, PathBuf};

pub(crate) fn prepare(source: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let original = source.canonicalize()?;
    let tracks = crate::panorama_container::video_tracks(&original)?;
    if tracks.len() != 2
        || tracks
            .iter()
            .any(|track| track.width != 3840 || track.height != 3840)
    {
        return Err("Calibrated preview requires two 3840 × 3840 X4 lens tracks".into());
    }
    let lenses = read_x4_calibration(&mut std::fs::File::open(&original)?)?;
    let workspace = tempfile::Builder::new()
        .prefix("oq-panorama-preview-")
        .tempdir()?;
    let packed = workspace.path().join("X4 lens preview.mp4");
    let ffmpeg = open_quartz::media::native::find_ffmpeg()?;
    let mut command = std::process::Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(&original)
        .args(["-filter_complex", "[0:v:0]scale=832:832[front];[0:v:1]scale=832:832[rear];[front][rear]hstack=shortest=1[image]",
            "-map", "[image]", "-map", "0:a:0?", "-pix_fmt", "yuv420p"]);
    #[cfg(target_os = "windows")]
    command.args(["-c:v", "h264_mf"]);
    #[cfg(target_os = "macos")]
    command.args(["-c:v", "h264_videotoolbox"]);
    command.args(["-b:v", "15M", "-c:a", "aac"]).arg(&packed);
    let encoded = command.output()?;
    if !encoded.status.success() {
        return Err(format!(
            "Could not prepare lens preview: {}",
            String::from_utf8_lossy(&encoded.stderr)
        )
        .into());
    }
    let asset = crate::media::probe(&packed)?;
    let asset_id = asset.id.clone();
    let mut document = EditorDocument::default();
    document.set_sequence(1920, 960, Rational::new(30, 1)?)?;
    document.add_asset(asset)?;
    let track = document.data.tracks[0].id.clone();
    let clip = document.place_clip(&asset_id, &track, None)?;
    let mut pipeline = ClipPipeline::default();
    let node_id = pipeline.add_serial(SOURCE_ID, &shader(&lenses, 2.0), "360 Stitch")?;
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
    match crate::panorama_motion::read_poses(
        &mut std::fs::File::open(&original)?,
        &original.to_string_lossy(),
    ) {
        Ok(poses) => {
            node.data.extra.insert(
                crate::panorama_motion::POSE_KEY.into(),
                serde_json::to_value(poses)?,
            );
            node.data
                .uniforms
                .insert("Stabilization".into(), serde_json::json!(1.0));
            node.data
                .uniforms
                .insert("Horizon_Lock".into(), serde_json::json!(1.0));
        }
        Err(error) => {
            node.data
                .uniforms
                .insert("Stabilization".into(), serde_json::json!(0.0));
            node.data
                .uniforms
                .insert("Horizon_Lock".into(), serde_json::json!(0.0));
            eprintln!("X4 motion unavailable: {error}");
        }
    }
    pipeline.apply_command(open_quartz::project::GraphCommand::UpdateNode { node })?;
    document.set_clip_pipeline(&clip, pipeline, document.revision)?;
    let path = workspace
        .path()
        .join("Insta360 X4 Calibration Preview.oqvideo.json");
    document.save_as(path.clone())?;
    let _ = workspace.keep();
    Ok(path)
}

fn shader(lenses: &[LensCalibration; 2], aspect: f64) -> String {
    fn args(lens: &LensCalibration, index: usize) -> String {
        let plane = lens.calibration_size[1];
        let tile_width = lens.calibration_size[0] * 0.5;
        let crop_x = (tile_width - plane) * 0.5;
        let center_x = (lens.principal_point[0] - tile_width * index as f64 - crop_x) / plane;
        format!("vec4f({:.9},{:.9},{:.9},{:.9}), vec4f({:.9},{:.9},{:.9},{:.9}), vec2f({:.9},{:.9}), {}.0",
            lens.focal[0] / plane, lens.focal[1] / plane, center_x, lens.principal_point[1] / plane,
            lens.xi, lens.radial[0], lens.radial[1], lens.radial[2],
            lens.tangential[0], lens.tangential[1], index)
    }
    let delta = std::array::from_fn::<_, 3, _>(|index| {
        (lenses[1].yaw_pitch_roll_degrees[index] - lenses[0].yaw_pitch_roll_degrees[index])
            .to_radians()
    });
    include_str!("panorama_preview.wgsl")
        .replace("FRONT_CALIBRATION", &args(&lenses[0], 0))
        .replace("REAR_CALIBRATION", &args(&lenses[1], 1))
        .replace(
            "REAR_RESIDUAL",
            &format!("vec3f({:.9},{:.9},{:.9})", delta[0], delta[1], delta[2]),
        )
        .replace("SEQUENCE_ASPECT", &format!("{aspect:.9}"))
}
