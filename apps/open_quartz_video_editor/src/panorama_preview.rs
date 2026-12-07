use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
use crate::document::{EditorDocument, Rational};
use crate::panorama_alignment::{estimate_roll, LENS_PREVIEW_SIZE};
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
    let size = LENS_PREVIEW_SIZE;
    let pack_filter = format!(
        "[0:v:0]scale={size}:{size}[front];[0:v:1]scale={size}:{size}[rear];[front][rear]hstack=shortest=1[image]"
    );
    let mut command = std::process::Command::new(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(&original)
        .args([
            "-filter_complex",
            &pack_filter,
            "-map",
            "[image]",
            "-map",
            "0:a:0?",
            "-pix_fmt",
            "yuv420p",
        ]);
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
    let rear_roll = if lenses.iter().all(|lens| lens.lens_type == 71) {
        let frames = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(&packed)
            .args([
                "-vf",
                "select=eq(n\\,0)+eq(n\\,30)+eq(n\\,90)",
                "-frames:v",
                "3",
                "-vsync",
                "0",
                "-an",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output();
        frames
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| estimate_roll(&lenses, &output.stdout))
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let node_id = pipeline.add_serial(SOURCE_ID, &shader(&lenses, 2.0, rear_roll), "360 Stitch")?;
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
    node.data.uniforms.insert("Perspective".into(), serde_json::json!(0));
    for name in ["Yaw", "Pitch"] {
        node.data.uniforms.insert(name.into(), serde_json::json!(0.0));
    }
    match crate::panorama_motion::read_poses(
        &mut std::fs::File::open(&original)?,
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
    pipeline.apply_command(open_quartz::project::GraphCommand::UpdateNode { node })?;
    document.set_clip_pipeline(&clip, pipeline, document.revision)?;
    let path = workspace
        .path()
        .join("Insta360 X4 Calibration Preview.oqvideo.json");
    document.save_as(path.clone())?;
    let _ = workspace.keep();
    Ok(path)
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
