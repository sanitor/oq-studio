#[cfg(any(windows, target_os = "macos"))]
use crate::panorama_calibration::{read_x4_record, varint};
#[cfg(any(windows, target_os = "macos"))]
use std::io::{self, Read, Seek};

pub(crate) const POSE_KEY: &str = "x4PreviewAttitude";
pub(crate) const INTERNAL: [&str; 6] = [
    "MotionX", "MotionY", "MotionZ", "GravityX", "GravityY", "GravityZ",
];

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct Pose {
    pub time: f64,
    pub shake: [f32; 3],
    pub up: [f32; 3],
}

#[cfg(any(windows, target_os = "macos"))]
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid X4 motion metadata")
}

#[cfg(any(windows, target_os = "macos"))]
fn fields(mut data: &[u8], mut visit: impl FnMut(u64, u64, &[u8])) -> io::Result<()> {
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

#[cfg(any(windows, target_os = "macos"))]
fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    (length > 1e-6 && length.is_finite()).then(|| v.map(|x| x / length))
}

#[cfg(any(windows, target_os = "macos"))]
fn cross([x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) -> [f64; 3] {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

#[cfg(any(windows, target_os = "macos"))]
fn x4_imu_to_view([x, y, z]: [f64; 3]) -> [f64; 3] {
    // telemetry-parser's normalized X4 axes need a quarter-turn around the
    // optical axis to match the front INSV lens used by the stitch shader.
    [y, -x, z]
}

/// Produce camera-space gravity and high-pass angular correction at exposure times.
/// The filter follows deliberate motion and only smooths the local angular residual.
#[cfg(any(windows, target_os = "macos"))]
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
            while exposure_times.peek().is_some_and(|value| *value < time) {
                exposure_times.next();
            }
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
                poses.push(Pose {
                    time: exposure,
                    shake: shake.map(|x| x as f32),
                    up: up.map(|x| x as f32),
                });
            }
        }
    }
    if poses.len() < 2 {
        return Err(invalid());
    }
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
    for (index, name) in INTERNAL.into_iter().enumerate() {
        let keys = poses
            .iter()
            .map(|pose| open_quartz::project::UniformAnimationKey {
                time: timeline_start + (pose.time - source_start) / speed,
                value: if index < 3 {
                    pose.shake[index]
                } else {
                    pose.up[index - 3]
                },
                curve: open_quartz::project::Curve::Linear,
            })
            .collect();
        node.data.uniform_animations.insert(name.to_owned(), keys);
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    #[test]
    fn x4_imu_uses_the_front_insv_view_axes() {
        assert_eq!(super::x4_imu_to_view([1.0, 0.0, 0.0]), [0.0, -1.0, 0.0]);
        assert_eq!(super::x4_imu_to_view([0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
        assert_eq!(super::x4_imu_to_view([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]);
    }

    #[test]
    #[ignore = "requires an X4 INSV sample with its original metadata records"]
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
