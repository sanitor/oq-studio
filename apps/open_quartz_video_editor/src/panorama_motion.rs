use crate::panorama_attitude::{cross, track_heading};
use crate::panorama_attitude::{heading_only, stabilized_level, stabilized_view, Rotation};
use crate::panorama_calibration::{read_x4_record, varint};
use open_quartz::project::{Curve, ProjectNode, UniformAnimationKey};
use std::io::{self, Read, Seek};

pub(crate) const POSE_KEY: &str = "x4PreviewAttitude";
const LEGACY_INTERNAL: [&str; 6] = [
    "MotionX", "MotionY", "MotionZ", "GravityX", "GravityY", "GravityZ",
];
const ATTITUDE: [&str; 4] = ["AttitudeX", "AttitudeY", "AttitudeZ", "AttitudeW"];
const CONTROLS: [&str; 3] = ["Stabilization", "Horizon_Lock", "Heading_Lock"];
const HEADING_SMOOTHING_SECONDS: f64 = 0.45;
const MAX_ATTITUDE_GAP_SECONDS: f64 = 0.10;

pub(crate) fn is_internal(name: &str) -> bool {
    LEGACY_INTERNAL.contains(&name) || ATTITUDE.contains(&name)
}

pub(crate) fn is_motion_control(name: &str) -> bool {
    CONTROLS.contains(&name)
}

pub(crate) fn uses_attitude(node: &ProjectNode) -> bool {
    node.data
        .inputs
        .iter()
        .any(|port| port.label == "AttitudeW")
        && node
            .data
            .shader_code
            .starts_with("// OpenQuartz X4 calibrated preview\n")
}

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct Pose {
    pub time: f64,
    pub shake: [f32; 3],
    pub up: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<[f32; 4]>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid X4 motion metadata")
}

pub(crate) fn fields(mut data: &[u8], mut visit: impl FnMut(u64, u64, &[u8])) -> io::Result<()> {
    while !data.is_empty() {
        let tag = varint(&mut data).ok_or_else(invalid)?;
        let (number, length) = match tag & 7 {
            0 => (varint(&mut data).ok_or_else(invalid)?, 0),
            1 => (0, 8),
            2 => (
                0,
                usize::try_from(varint(&mut data).ok_or_else(invalid)?).map_err(|_| invalid())?,
            ),
            5 => (0, 4),
            _ => return Err(invalid()),
        };
        let (value, rest) = data.split_at_checked(length).ok_or_else(invalid)?;
        visit(tag >> 3, number, value);
        data = rest;
    }
    Ok(())
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    (length > 1e-6 && length.is_finite()).then(|| v.map(|x| x / length))
}

fn x4_imu_to_view([x, y, z]: [f64; 3]) -> [f64; 3] {
    // telemetry-parser's normalized X4 axes need a quarter-turn around the
    // optical axis to match the front INSV lens used by the stitch shader.
    [y, -x, z]
}

fn refine_gravity(poses: &mut [Pose], inertial: &[Rotation], evidence: &mut [[f64; 3]]) {
    // Two forward/backward passes approximate a broad Gaussian in the
    // nonrotating gyro frame. The gyro still accounts for fast camera tilts.
    const GRAVITY_PASS_SECONDS: f64 = 5.0;
    let retain = |dt: f64| (-dt / GRAVITY_PASS_SECONDS).exp();
    let present = |dt: f64| dt <= MAX_ATTITUDE_GAP_SECONDS;
    for _ in 0..2 {
        for i in 1..poses.len() {
            let dt = poses[i].time - poses[i - 1].time;
            if present(dt) {
                let weight = retain(dt);
                for axis in 0..3 {
                    evidence[i][axis] += weight * (evidence[i - 1][axis] - evidence[i][axis]);
                }
            }
        }
        for i in (1..poses.len()).rev() {
            let dt = poses[i].time - poses[i - 1].time;
            if present(dt) {
                let weight = retain(dt);
                for axis in 0..3 {
                    evidence[i - 1][axis] += weight * (evidence[i][axis] - evidence[i - 1][axis]);
                }
            }
        }
    }
    let mut previous_packed = None;
    let mut previous_attitude = None;
    let mut previous_inertial = Rotation::IDENTITY;
    for ((pose, rotation), measured) in poses.iter_mut().zip(inertial).zip(evidence) {
        let up = unit(rotation.rotate(*measured)).unwrap_or_else(|| pose.up.map(f64::from));
        let delta = rotation.compose(previous_inertial.inverse());
        let attitude = track_heading(previous_attitude, delta, up);
        pose.up = up.map(|value| value as f32);
        pose.heading = Some(attitude.packed(previous_packed));
        previous_inertial = *rotation;
        previous_attitude = Some(attitude);
        previous_packed = pose.heading;
    }
}

/// Produce camera-space gravity and high-pass angular correction at exposure times.
/// The filter follows deliberate motion and only smooths the local angular residual.
pub(crate) fn read_poses(reader: &mut (impl Read + Seek), path: &str) -> io::Result<Vec<Pose>> {
    let metadata = read_x4_record(reader, 1, 1024 * 1024)?;
    let exposures = read_x4_record(reader, 4, 16 * 1024 * 1024)?;
    let mut origin = 0;
    fields(&metadata, |field, number, _| {
        if field == 24 {
            origin = number;
        }
    })?;
    if origin == 0 || exposures.len() % 16 != 0 {
        return Err(invalid());
    }
    let length = reader.seek(io::SeekFrom::End(0))?;
    reader.seek(io::SeekFrom::Start(0))?;
    let parsed = telemetry_parser::Input::from_stream(
        reader,
        length,
        path,
        |_| {},
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )?;
    if parsed.camera_model().map(String::as_str) != Some("Insta360 X4") {
        return Err(invalid());
    }
    let readings = telemetry_parser::util::normalized_imu_interpolated(&parsed, None)?;
    let origin = origin as f64;

    let mut exposure_times = exposures
        .chunks_exact(16)
        .filter_map(|record| {
            let timestamp = u64::from_le_bytes(record[..8].try_into().unwrap()) as f64;
            let shutter = f64::from_le_bytes(record[8..].try_into().unwrap());
            let time = (timestamp - origin) / 1e6 - shutter * 0.5;
            (time.is_finite() && (0.0..=1.0).contains(&shutter) && time >= -0.002)
                .then_some(time.max(0.0))
        })
        .peekable();
    let mut poses = Vec::new();
    let mut last = None;
    let mut up = None;
    let mut shake = [0.0; 3];
    let mut inertial = Rotation::IDENTITY;
    let mut inertial_at_exposure = Vec::new();
    let mut gravity_at_exposure = Vec::new();
    let mut gravity_sum = [0.0; 3];
    let mut gravity_duration = 0.0;
    for reading in readings {
        let (Some(accel), Some(gyro)) = (reading.accl, reading.gyro) else {
            continue;
        };
        let time = reading.timestamp_ms / 1000.0;
        let velocity = x4_imu_to_view(gyro).map(f64::to_radians);
        let accel = x4_imu_to_view(accel).map(|v| v / 9.80665);
        if !time.is_finite() || velocity.iter().chain(&accel).any(|v| !v.is_finite()) {
            return Err(invalid());
        }
        let dt = last.map_or(0.0, |previous: f64| time - previous);
        if last.is_some() && dt <= 0.0 {
            return Err(invalid());
        }
        last = Some(time);
        let magnitude = accel.iter().map(|v| v * v).sum::<f64>().sqrt();
        let measured_up = unit(accel.map(|value| -value));
        if dt > 0.050 {
            up = None;
            shake = [0.0; 3];
            gravity_sum = [0.0; 3];
            gravity_duration = 0.0;
            while exposure_times.peek().is_some_and(|value| *value < time) {
                exposure_times.next();
            }
        } else {
            inertial = Rotation::from_rotation_vector(velocity.map(|v| -v * dt))
                .compose(inertial)
                .normalized();
            let confidence = (-0.5 * ((magnitude - 1.0) / 0.25).powi(2)).exp();
            let measured = inertial.inverse().rotate(accel.map(|value| -value));
            for (sum, value) in gravity_sum.iter_mut().zip(measured) {
                *sum += value * confidence * dt;
            }
            gravity_duration += dt;
        }
        if let Some(reference) = up.or(measured_up) {
            let drift = cross(reference, velocity);
            let weight = if (0.7..=1.3).contains(&magnitude) {
                1.0 - (-dt / 0.6).exp()
            } else {
                0.0
            };
            up = unit(std::array::from_fn(|i| {
                let prediction = reference[i] + drift[i] * dt;
                prediction + weight * (measured_up.unwrap_or(reference)[i] - prediction)
            }));
        }
        shake = std::array::from_fn(|i| (shake[i] + velocity[i] * dt) * (-dt / 0.22).exp());
        while let Some(exposure) = exposure_times.next_if(|value| *value <= time) {
            if let Some(up) = up {
                if poses
                    .last()
                    .is_some_and(|pose: &Pose| exposure <= pose.time)
                {
                    continue;
                }
                inertial_at_exposure.push(inertial);
                gravity_at_exposure.push(if gravity_duration > 0.0 {
                    let mean = gravity_sum.map(|value| value / gravity_duration);
                    gravity_sum = [0.0; 3];
                    gravity_duration = 0.0;
                    mean
                } else {
                    [0.0; 3]
                });
                poses.push(Pose {
                    time: exposure,
                    shake: shake.map(|x| x as f32),
                    up: up.map(|x| x as f32),
                    heading: None,
                });
            }
        }
    }
    if poses.len() < 2 {
        return Err(invalid());
    }
    refine_gravity(&mut poses, &inertial_at_exposure, &mut gravity_at_exposure);
    Ok(poses)
}

pub(crate) fn apply_clock(
    node: &mut open_quartz::project::ProjectNode,
    timeline_start: f64,
    source_start: f64,
    speed: f64,
) {
    let Some(data) = node.data.extra.get(POSE_KEY) else {
        return;
    };
    let Ok(poses) = serde_json::from_value::<Vec<Pose>>(data.clone()) else {
        return;
    };
    let to_timeline = |time| timeline_start + (time - source_start) / speed;
    if uses_attitude(node) {
        bake_attitude(node, &poses, to_timeline);
        return;
    }
    for (index, name) in LEGACY_INTERNAL.into_iter().enumerate() {
        let keys = poses
            .iter()
            .map(|pose| UniformAnimationKey {
                time: to_timeline(pose.time),
                value: if index < 3 {
                    pose.shake[index]
                } else {
                    pose.up[index - 3]
                },
                curve: Curve::Linear,
            })
            .collect();
        node.data.uniform_animations.insert(name.to_owned(), keys);
    }
}

fn scalar_at(keys: &[UniformAnimationKey], fallback: f32, time: f64) -> f64 {
    let next = keys.partition_point(|key| key.time <= time);
    match (
        next.checked_sub(1).and_then(|left| keys.get(left)),
        keys.get(next),
    ) {
        (Some(left), Some(right)) => {
            let t = left
                .curve
                .apply((time - left.time) / (right.time - left.time));
            f64::from(left.value) * (1.0 - t) + f64::from(right.value) * t
        }
        (Some(key), None) | (None, Some(key)) => f64::from(key.value),
        (None, None) => f64::from(fallback),
    }
}

fn sample_pose(poses: &[Pose], time: f64) -> Pose {
    let right = poses.partition_point(|pose| pose.time <= time);
    match (
        right.checked_sub(1).and_then(|left| poses.get(left)),
        poses.get(right),
    ) {
        (Some(a), Some(b)) => {
            let t = ((time - a.time) / (b.time - a.time)) as f32;
            let lerp = |a, b| a + (b - a) * t;
            Pose {
                time,
                shake: std::array::from_fn(|i| lerp(a.shake[i], b.shake[i])),
                up: std::array::from_fn(|i| lerp(a.up[i], b.up[i])),
                heading: a
                    .heading
                    .zip(b.heading)
                    .map(|(a, b)| std::array::from_fn(|i| lerp(a[i], b[i]))),
            }
        }
        (Some(pose), None) | (None, Some(pose)) => pose.clone(),
        (None, None) => Pose::default(),
    }
}

fn leveled_heading_track(poses: &[Pose]) -> Option<Vec<[f64; 2]>> {
    let mut samples = vec![[0.0; 2]; poses.len()];
    let mut previous = Rotation::from_packed(poses.first()?.heading?)?;
    let mut raw = 0.0;
    let mut start = 0;
    for (i, pair) in poses.windows(2).enumerate() {
        let current = Rotation::from_packed(pair[1].heading?)?;
        let dt = pair[1].time - pair[0].time;
        let next = i + 1;
        if dt > MAX_ATTITUDE_GAP_SECONDS {
            smooth_heading(&poses[start..next], &mut samples[start..next]);
            start = next;
        } else {
            // Isolate the incremental yaw in the gravity-aligned reference.
            // This remains defined when the front optical axis points up or down.
            raw -= previous.inverse().compose(current).vertical_twist();
        }
        samples[next] = [raw; 2];
        previous = current;
    }
    smooth_heading(&poses[start..], &mut samples[start..]);
    Some(samples)
}

fn smooth_heading(poses: &[Pose], samples: &mut [[f64; 2]]) {
    let weight = |dt: f64| (-dt / HEADING_SMOOTHING_SECONDS).exp();
    for i in 1..samples.len() {
        let retain = weight(poses[i].time - poses[i - 1].time);
        samples[i][1] += retain * (samples[i - 1][1] - samples[i][1]);
    }
    for i in (1..samples.len()).rev() {
        let retain = weight(poses[i].time - poses[i - 1].time);
        samples[i - 1][1] += retain * (samples[i][1] - samples[i - 1][1]);
    }
}

fn heading_at(poses: &[Pose], samples: &[[f64; 2]], time: f64, strength: f64) -> f64 {
    let yaw = |i: usize| samples[i][0] + strength * (samples[i][1] - samples[i][0]);
    let next = poses.partition_point(|pose| pose.time <= time);
    match next {
        0 => yaw(0),
        n if n == poses.len() => yaw(n - 1),
        n => {
            let dt = poses[n].time - poses[n - 1].time;
            let t = (time - poses[n - 1].time) / dt;
            yaw(n - 1) * (1.0 - t) + yaw(n) * t
        }
    }
}

fn bake_attitude(node: &mut ProjectNode, poses: &[Pose], to_timeline: impl Fn(f64) -> f64) {
    let (Some(first), Some(last)) = (poses.first(), poses.last()) else {
        return;
    };
    let reference = poses
        .iter()
        .find_map(|pose| pose.heading.and_then(Rotation::from_packed));
    let [strength, horizon, heading] = CONTROLS.map(|name| {
        let default = node
            .data
            .uniforms
            .get(name)
            .and_then(|value| {
                value
                    .as_f64()
                    .or_else(|| value.as_bool().map(|v| f64::from(v)))
            })
            .unwrap_or_default() as f32;
        let keys = node
            .data
            .uniform_animations
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default();
        (default, keys)
    });
    if [strength, horizon, heading]
        .iter()
        .all(|(value, keys)| *value == 0.0 && keys.is_empty())
    {
        for name in ATTITUDE {
            node.data.uniform_animations.remove(name);
        }
        return;
    }
    let heading_used = heading.0 >= 0.5 || heading.1.iter().any(|key| key.value >= 0.5);
    let level_used = horizon.0 >= 0.5 || horizon.1.iter().any(|key| key.value >= 0.5);
    let level_heading = level_used.then(|| leveled_heading_track(poses)).flatten();
    let start = to_timeline(first.time);
    let end = to_timeline(last.time);
    let source_span = last.time - first.time;
    let mut extra_times = Vec::new();
    // Preserve Hold transitions exactly, even between two camera exposures.
    for (default, keys) in [strength, horizon, heading] {
        for key in keys.iter().skip(1) {
            let before = key.time.next_down();
            if before.is_finite()
                && (scalar_at(keys, default, before) - f64::from(key.value)).abs() > 1e-6
            {
                extra_times.push((before, true));
            }
            extra_times.push((key.time, false));
        }
    }
    let mut sample_times: Vec<_> = poses
        .iter()
        .map(|pose| (to_timeline(pose.time), false))
        .collect();
    sample_times.extend(extra_times);
    sample_times.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    sample_times.dedup_by(|a, b| a.0 == b.0);

    let mut previous = None;
    let mut last_twist = 0.0;
    let mut channels: [Vec<UniformAnimationKey>; 4] =
        std::array::from_fn(|_| Vec::with_capacity(sample_times.len()));
    for (time, cut_after) in sample_times {
        // Use the clip's source clock, including retimes and trim offsets.
        let source_time = if end > start {
            first.time + (time - start) / (end - start) * source_span
        } else {
            first.time
        };
        let pose = sample_pose(poses, source_time);
        let amount = scalar_at(strength.1, strength.0, time).clamp(0.0, 1.0);
        let level = scalar_at(horizon.1, horizon.0, time) >= 0.5;
        let lock_heading = scalar_at(heading.1, heading.0, time) >= 0.5;
        let shake = pose.shake.map(f64::from);
        // Track the twist even when the user animates the heading switch off,
        // keeping the inversion fallback continuous across the split.
        let fixed = pose
            .heading
            .filter(|_| heading_used)
            .and_then(Rotation::from_packed)
            .zip(reference)
            .map(|(current, reference)| {
                let correction = heading_only(current, reference, shake, amount, &mut last_twist);
                if level {
                    current
                } else {
                    correction
                }
            });
        let tracked_level = level_heading
            .as_ref()
            .filter(|_| level && !lock_heading)
            .zip(pose.heading.and_then(Rotation::from_packed))
            .map(|(samples, current)| {
                stabilized_level(current, heading_at(poses, samples, source_time, amount))
            });
        let rotation = if lock_heading { fixed } else { tracked_level }
            .unwrap_or_else(|| stabilized_view(shake, pose.up.map(f64::from), amount, level));
        let packed = rotation.normalized().packed(previous);
        previous = Some(packed);
        let curve = if cut_after {
            Curve::Hold
        } else {
            Curve::Linear
        };
        for (channel, value) in channels.iter_mut().zip(packed) {
            channel.push(UniformAnimationKey { time, value, curve });
        }
    }
    for (name, keys) in ATTITUDE.into_iter().zip(channels) {
        node.data.uniform_animations.insert(name.to_owned(), keys);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gravity_refinement_rejects_a_short_acceleration_during_a_camera_tilt() {
        use super::*;
        use crate::panorama_attitude::UP;

        let mut poses = Vec::new();
        let mut inertial = Vec::new();
        let mut evidence = Vec::new();
        for i in 0..=600 {
            let time = f64::from(i) / 30.0;
            poses.push(Pose {
                time,
                ..Pose::default()
            });
            inertial.push(Rotation::from_rotation_vector([time * 0.2, 0.0, 0.0]));
            evidence.push(if (300..310).contains(&i) {
                [0.6, 1.0, 0.0]
            } else {
                UP
            });
        }
        refine_gravity(&mut poses, &inertial, &mut evidence);
        for (pose, rotation) in poses.iter().zip(inertial) {
            let gravity = pose.up.map(f64::from);
            let modeled = Rotation::from_packed(pose.heading.unwrap())
                .unwrap()
                .rotate(UP);
            for ((g, actual), expected) in gravity.into_iter().zip(modeled).zip(rotation.rotate(UP))
            {
                assert!((g - actual).abs() < 1e-6);
                assert!((g - expected).abs() < 0.02);
            }
        }
    }

    #[test]
    fn leveled_heading_smooths_jitter_without_turning_at_the_pole() {
        use super::*;

        let poses: Vec<_> = (0..301)
            .map(|i| {
                let time = f64::from(i) / 30.0;
                let yaw = time * 0.2 + (time * 12.0).sin() * 0.08;
                let tilt = Rotation::from_rotation_vector([time * 0.32, 0.0, 0.0]);
                let current = tilt.compose(Rotation::from_rotation_vector([0.0, -yaw, 0.0]));
                Pose {
                    time,
                    heading: Some(current.packed(None)),
                    ..Pose::default()
                }
            })
            .collect();
        let samples = leveled_heading_track(&poses).unwrap();
        for (pose, sample) in poses.iter().zip(&samples).skip(60).take(181) {
            assert!((sample[1] - pose.time * 0.2).abs() < 0.007);
            let current = Rotation::from_packed(pose.heading.unwrap()).unwrap();
            let level = stabilized_level(current, sample[1]);
            let up = crate::panorama_attitude::UP;
            assert!(level
                .rotate(up)
                .into_iter()
                .zip(current.rotate(up))
                .all(|(a, b)| (a - b).abs() < 1e-8));
        }
        assert!((heading_at(&poses, &samples, 5.0, 0.0) - samples[150][0]).abs() < 1e-10);
    }

    #[test]
    fn x4_imu_uses_the_front_insv_view_axes() {
        assert_eq!(super::x4_imu_to_view([1.0, 0.0, 0.0]), [0.0, -1.0, 0.0]);
        assert_eq!(super::x4_imu_to_view([0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
        assert_eq!(super::x4_imu_to_view([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]);
    }

    #[test]
    fn the_attitude_track_holds_an_animated_heading_switch_at_the_clip_clock() {
        use super::*;
        use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};

        let mut pipeline = ClipPipeline::default();
        let node_id = pipeline
            .add_serial(
                SOURCE_ID,
                r#"// OpenQuartz X4 calibrated preview
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> Heading_Lock: u32;
@group(0) @binding(3) var<uniform> AttitudeW: f32;
@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
    return textureSample(image, imageSampler, uv);
}"#,
                "test",
            )
            .unwrap();
        let mut node = pipeline
            .graph()
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .unwrap()
            .clone();
        let up = [0.0, 1.0, 0.0];
        let first = Rotation::IDENTITY;
        let last = Rotation::from_rotation_vector([0.0, -1.0, 0.0]);
        let poses = [(0.0, first), (1.0, last)].map(|(time, value)| Pose {
            time,
            up,
            shake: [0.0; 3],
            heading: Some(value.packed(None)),
        });
        node.data
            .extra
            .insert(POSE_KEY.into(), serde_json::to_value(poses).unwrap());
        node.data.uniform_animations.insert(
            "Heading_Lock".into(),
            vec![
                UniformAnimationKey {
                    time: 10.0,
                    value: 0.0,
                    curve: Curve::Hold,
                },
                UniformAnimationKey {
                    time: 10.2,
                    value: 1.0,
                    curve: Curve::Hold,
                },
                UniformAnimationKey {
                    time: 10.45,
                    value: 0.0,
                    curve: Curve::Hold,
                },
            ],
        );
        // Source frame zero maps to 9.9 on a clip trimmed by 0.2s at 200%.
        apply_clock(&mut node, 10.0, 0.2, 2.0);
        let y = &node.data.uniform_animations["AttitudeY"];
        assert!((y[0].time - 9.9).abs() < 1e-10);
        assert_eq!(scalar_at(y, 0.0, 10.199), 0.0);
        assert!(scalar_at(y, 0.0, 10.2) < -0.29);
        assert!(scalar_at(y, 0.0, 10.44) < -0.47);
        assert_eq!(scalar_at(y, 0.0, 10.45), 0.0);
        assert!(!node.data.uniform_animations.contains_key("MotionY"));
    }

    #[test]
    #[ignore = "requires an X4 INSV sample with its original metadata records"]
    #[cfg(any(windows, target_os = "macos"))]
    fn real_x4_motion_and_exposure_align() {
        let path = std::env::var("OPEN_QUARTZ_X4_MOTION_FIXTURE").unwrap();
        let poses = super::read_poses(&mut std::fs::File::open(&path).unwrap(), &path).unwrap();
        assert!(poses.len() > 20);
        assert!(poses[0].time < 0.050);
        assert!(poses.windows(2).all(|pair| pair[0].time < pair[1].time));
        assert!(poses
            .iter()
            .any(|pose| pose.shake.iter().any(|value| value.abs() > 0.001)));
        assert!(poses.iter().all(|pose| {
            (pose.up.iter().map(|value| value * value).sum::<f32>() - 1.0).abs() < 0.001
        }));
        println!(
            "{} X4 poses at {:.6}–{:.6} s",
            poses.len(),
            poses[0].time,
            poses.last().unwrap().time
        );
    }
}
