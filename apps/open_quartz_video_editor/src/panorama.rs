//! Shared GPU inputs for the dual-fisheye projection pass.

pub(crate) const STITCH_SHADER: &str = include_str!("panorama_stitch.wgsl");

type Direction = [f32; 3];
type Rotation = [Direction; 3];

/// Angles are relative to the gravity-aligned panorama. Matrices are column-major.
pub(crate) fn leveled_view(yaw: f32, pitch: f32) -> Rotation {
    let (yaw_sin, yaw_cos) = yaw.sin_cos();
    let (pitch_sin, pitch_cos) = pitch.sin_cos();
    [
        [yaw_cos, 0.0, -yaw_sin],
        [-yaw_sin * pitch_sin, pitch_cos, -yaw_cos * pitch_sin],
        [yaw_sin * pitch_cos, pitch_sin, yaw_cos * pitch_cos],
    ]
}

fn dot(a: Direction, b: Direction) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}

fn normalized(vector: Direction) -> Option<Direction> {
    let length = dot(vector, vector).sqrt();
    (length.is_finite() && length > 1e-6).then(|| vector.map(|value| value / length))
}

fn cross(a: Direction, b: Direction) -> Direction {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Construct an output-to-camera rotation from measured up and a heading
/// reference already expressed in camera coordinates.
pub(crate) fn horizon_frame(up: Direction, heading: Direction) -> Option<Rotation> {
    let vertical = normalized(up)?;
    let right = normalized(cross(vertical, normalized(heading)?))?;
    Some([right, vertical, cross(right, vertical)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn almost_eq(actual: Direction, expected: Direction) {
        for (a, b) in actual.into_iter().zip(expected) {
            assert!((a - b).abs() < 1e-5, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn stitch_shader_validates() {
        let shader = naga::front::wgsl::parse_str(STITCH_SHADER).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&shader)
        .unwrap();
    }

    #[test]
    fn horizon_frame_removes_roll_and_preserves_heading_in_the_horizontal_plane() {
        let vertical = [0.6, 0.8, 0.0];
        let frame = horizon_frame(vertical, [0.3, 0.4, 1.0]).unwrap();
        almost_eq(frame[1], vertical);
        almost_eq(frame[2], [0.0, 0.0, 1.0]);
        almost_eq(frame[0], [0.8, -0.6, 0.0]);
        assert!(horizon_frame(vertical, vertical).is_none());
        assert!(horizon_frame([f32::NAN, 0.0, 0.0], frame[2]).is_none());
    }

    #[test]
    fn leveled_view_keeps_roll_zero_while_pointing_up() {
        let frame = leveled_view(std::f32::consts::FRAC_PI_2, 0.5);
        almost_eq(frame[0], [0.0, 0.0, -1.0]);
        almost_eq(frame[2], [0.5_f32.cos(), 0.5_f32.sin(), 0.0]);
        almost_eq(cross(frame[0], frame[1]), frame[2]);
    }

    #[test]
    fn horizon_frame_is_scale_invariant_and_rejects_degenerate_vectors() {
        let frame = horizon_frame([0.0, 8.0, 0.0], [5.0, 4.0, 0.0]).unwrap();
        almost_eq(frame[0], [0.0, 0.0, -1.0]);
        almost_eq(frame[1], [0.0, 1.0, 0.0]);
        almost_eq(frame[2], [1.0, 0.0, 0.0]);
        assert!(horizon_frame([0.0; 3], [0.0, 0.0, 1.0]).is_none());
        assert!(horizon_frame([0.0, 1.0, 0.0], [0.0; 3]).is_none());
        assert!(horizon_frame([0.0, 1.0, 0.0], [0.0, -1.0, 0.0]).is_none());
    }

    #[test]
    fn leveled_view_keeps_a_right_handed_frame_at_wrap_and_poles() {
        use std::f32::consts::{FRAC_PI_2, PI};
        for pitch in [-FRAC_PI_2, 0.0, FRAC_PI_2] {
            let left = leveled_view(-PI, pitch);
            let right = leveled_view(PI, pitch);
            for (a, b) in left.into_iter().zip(right) {
                almost_eq(a, b);
                assert!((dot(a, a) - 1.0).abs() < 1e-5);
            }
            almost_eq(cross(left[0], left[1]), left[2]);
        }
    }
}

#[cfg(test)]
#[path = "panorama_gpu_tests.rs"]
mod gpu_tests;
