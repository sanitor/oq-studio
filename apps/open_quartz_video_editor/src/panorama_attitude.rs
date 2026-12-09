//! Attitude geometry in the right-handed panorama coordinate system.

pub(crate) type Vector = [f64; 3];
pub(crate) const UP: Vector = [0.0, 1.0, 0.0];
const RIGHT: Vector = [1.0, 0.0, 0.0];
const FORWARD: Vector = [0.0, 0.0, 1.0];

pub(crate) fn dot(a: Vector, b: Vector) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}

pub(crate) fn cross([x, y, z]: Vector, [a, b, c]: Vector) -> Vector {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

fn unit(v: Vector) -> Vector {
    let norm = dot(v, v).sqrt();
    v.map(|component| component / norm)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Rotation {
    axis: Vector,
    w: f64,
}

impl Rotation {
    pub(crate) const IDENTITY: Self = Self {
        axis: [0.0; 3],
        w: 1.0,
    };

    pub(crate) fn from_rotation_vector(v: Vector) -> Self {
        let angle = dot(v, v).sqrt();
        if angle <= 1e-12 {
            return Self::IDENTITY;
        }
        let (sin, w) = (0.5 * angle).sin_cos();
        Self {
            axis: v.map(|component| component * sin / angle),
            w,
        }
    }

    // With unit inputs, this moves "from" onto "to" without adding twist.
    pub(crate) fn shortest_arc(from: Vector, to: Vector) -> Option<Self> {
        let w = 1.0 + dot(from, to);
        // An antipodal pair has no unique least-rotation axis.
        (w > 1e-10).then(|| {
            Self {
                axis: cross(from, to),
                w,
            }
            .normalized()
        })
    }

    pub(crate) fn normalized(self) -> Self {
        let norm = (dot(self.axis, self.axis) + self.w * self.w).sqrt();
        Self {
            axis: self.axis.map(|v| v / norm),
            w: self.w / norm,
        }
    }

    pub(crate) fn inverse(self) -> Self {
        Self {
            axis: self.axis.map(|v| -v),
            w: self.w,
        }
    }

    pub(crate) fn vertical_twist(self) -> f64 {
        let sign = if self.w < 0.0 { -1.0 } else { 1.0 };
        2.0 * (sign * self.axis[1]).atan2(sign * self.w)
    }

        pub(crate) fn aligned_to_up(self, up: Vector) -> Self {
        let correction = Self::shortest_arc(self.rotate(UP), up).unwrap_or_else(|| {
            Self::from_rotation_vector(self.rotate(FORWARD).map(|v| v * std::f64::consts::PI))
        });
        correction.compose(self).normalized()
    }

    pub(crate) fn rotate(self, v: Vector) -> Vector {
        let t = cross(self.axis, v).map(|value| 2.0 * value);
        let d = cross(self.axis, t);
        std::array::from_fn(|i| v[i] + self.w * t[i] + d[i])
    }

    pub(crate) fn compose(self, rhs: Self) -> Self {
        let v = cross(self.axis, rhs.axis);
        Self {
            axis: std::array::from_fn(|i| v[i] + self.w * rhs.axis[i] + self.axis[i] * rhs.w),
            w: self.w * rhs.w - dot(self.axis, rhs.axis),
        }
    }

    pub(crate) fn packed(self, previous: Option<[f32; 4]>) -> [f32; 4] {
        let [x, y, z] = self.axis;
        let mut components = [x, y, z, self.w].map(|v| v as f32);
        if previous.is_some_and(|p| {
            p.into_iter()
                .zip(components)
                .map(|(a, b)| a * b)
                .sum::<f32>()
                < 0.0
        }) {
            components = components.map(|v| -v);
        }
        components
    }

    pub(crate) fn from_packed([x, y, z, w]: [f32; 4]) -> Option<Self> {
        let norm = x * x + y * y + z * z + w * w;
        (norm.is_finite() && norm > 0.25).then(|| {
            Self {
                axis: [x, y, z].map(f64::from),
                w: f64::from(w),
            }
            .normalized()
        })
    }
}

/// Horizon-only uses the camera's current heading, as in existing projects.
fn level_to_camera(up: Vector) -> Rotation {
    let up = unit(up);
    let level = Rotation::shortest_arc(UP, up)
        .unwrap_or_else(|| Rotation::from_rotation_vector(RIGHT.map(|v| v * std::f64::consts::PI)));
    let heading = if up[2].abs() > 0.999 { RIGHT } else { FORWARD };
    let right = unit(cross(up, heading));
    let target = cross(right, up);
    let forward = level.rotate(FORWARD);
    let yaw = dot(up, cross(forward, target)).atan2(dot(forward, target));
    Rotation::from_rotation_vector(up.map(|v| v * yaw)).compose(level)
}

/// The heading anchor is relative to the first usable IMU reading.
/// Gyro transports that reference; the gravity correction only tilts it.
pub(crate) fn track_heading(
    previous: Option<Rotation>,
    camera_delta: Rotation,
    up: Vector,
) -> Rotation {
    previous.map_or_else(
        || level_to_camera(up),
        |previous| camera_delta.compose(previous).aligned_to_up(up),
    )
}

pub(crate) fn stabilized_view(shake: Vector, up: Vector, strength: f64, horizon: bool) -> Rotation {
    let [x, y, z] = shake.map(|value| -value * strength);
    if horizon && dot(up, up) > 0.25 {
        let up = unit(up);
        // In the leveled view, yaw is the component of the camera-space
        // correction along gravity, even when the camera is tilted.
        let yaw = -dot(shake, up) * strength;
        level_to_camera(up).compose(Rotation::from_rotation_vector([0.0, yaw, 0.0]))
    } else {
        Rotation::from_rotation_vector([0.0, 0.0, z])
            .compose(Rotation::from_rotation_vector([0.0, y, 0.0]))
            .compose(Rotation::from_rotation_vector([x, 0.0, 0.0]))
    }
}

pub(crate) fn stabilized_level(current: Rotation, yaw: f64) -> Rotation {
    current.compose(Rotation::from_rotation_vector([0.0, yaw, 0.0]))
}

/// Remove heading while retaining the camera's tilt relative to the reference
/// sample. At the antipodal singularity reuse the last defined twist.
pub(crate) fn heading_only(
    heading: Rotation,
    reference: Rotation,
    shake: Vector,
    strength: f64,
    last_twist: &mut f64,
) -> Rotation {
    let up = heading.rotate(UP);
    let reference_up = reference.rotate(UP);
    if let Some(swing) = Rotation::shortest_arc(reference_up, up) {
        let tilt = swing.compose(reference);
        let relative = heading.compose(tilt.inverse());
        *last_twist = 2.0 * dot(relative.axis, up).atan2(relative.w);
    }
    let yaw = Rotation::from_rotation_vector(up.map(|v| v * *last_twist));
    let vertical_shake = dot(shake, up);
    let tilt_shake = std::array::from_fn(|i| -(shake[i] - up[i] * vertical_shake) * strength);
    yaw.compose(Rotation::from_rotation_vector(tilt_shake))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(actual: Vector, expected: Vector) {
        for (a, b) in actual.into_iter().zip(expected) {
            assert!((a - b).abs() < 1e-7, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn horizon_lock_stabilizes_yaw_about_gravity_on_a_tilted_camera() {
        let up = [0.6, 0.0, 0.8];
        let level = stabilized_view([0.0; 3], up, 1.0, true);
        let angle = 0.12;
        let shake = up.map(|component| component * angle);
        let corrected = stabilized_view(shake, up, 0.5, true);
        let expected = Rotation::from_rotation_vector([0.0, -0.5 * angle, 0.0]);
        near(corrected.rotate(UP), up);
        near(
            corrected.rotate(FORWARD),
            level.rotate(expected.rotate(FORWARD)),
        );

        let tilt_shake = [0.0, angle, 0.0];
        let corrected = stabilized_view(tilt_shake, up, 1.0, true);
        near(corrected.rotate(FORWARD), level.rotate(FORWARD));
    }

    #[test]
    fn heading_is_relative_and_ignores_yaw_in_the_tilt_correction() {
        let yawed = track_heading(
            Some(Rotation::IDENTITY),
            Rotation::from_rotation_vector([0.0, -0.8, 0.0]),
            UP,
        );
        near(yawed.rotate(FORWARD), [-0.8_f64.sin(), 0.0, 0.8_f64.cos()]);
        let pitched = Rotation::from_rotation_vector([0.7, 0.0, 0.0]).compose(yawed);
        let mut twist = 0.0;
        let yaw_only = heading_only(pitched, Rotation::IDENTITY, [0.0; 3], 0.0, &mut twist);
        near(yaw_only.rotate(pitched.rotate(UP)), pitched.rotate(UP));
        let tilt_only = Rotation::from_rotation_vector([0.7, 0.0, 0.0]);
        near(
            yaw_only.rotate(tilt_only.rotate(FORWARD)),
            pitched.rotate(FORWARD),
        );
    }

    #[test]
    fn locked_heading_survives_the_zenith_and_an_inverted_start() {
        for up in [UP, [0.0, -1.0, 0.0]] {
            let anchor = track_heading(None, Rotation::IDENTITY, up);
            let mut attitude = anchor;
            let mut twist = 0.0;
            for i in 1..=91 {
                let rotation = Rotation::from_rotation_vector([-1_f64.to_radians(), 0.0, 0.0]);
                attitude = track_heading(
                    Some(attitude),
                    rotation,
                    rotation.rotate(attitude.rotate(UP)),
                );
                let expected = Rotation::from_rotation_vector([-(i as f64).to_radians(), 0.0, 0.0])
                    .compose(anchor);
                near(attitude.rotate(UP), expected.rotate(UP));
                near(attitude.rotate(FORWARD), expected.rotate(FORWARD));
                let yaw_only = heading_only(attitude, anchor, [0.0; 3], 0.0, &mut twist);
                near(yaw_only.rotate(FORWARD), FORWARD);
            }
        }
    }
}
