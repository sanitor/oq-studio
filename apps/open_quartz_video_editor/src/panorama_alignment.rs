use crate::panorama_calibration::LensCalibration;

pub(crate) const LENS_PREVIEW_SIZE: usize = 832;
const ROW_STRIDE: usize = LENS_PREVIEW_SIZE * 2;
const DEGREES_PER_PIXEL: f64 = 0.125;
const STRIP_WIDTH: usize = 65;
const STRIP_HEIGHT: usize = 801;
const PATCH_RADIUS: usize = 4;
const HORIZONTAL_SEARCH: i32 = 12;
const VERTICAL_SEARCH: i32 = 10;

pub(crate) fn estimate_roll(lenses: &[LensCalibration; 2], frames: &[u8]) -> Option<f64> {
    let left = strip_maps(lenses, -90.0);
    let right = strip_maps(lenses, 90.0);
    let mut estimates: Vec<f64> = frames
        .chunks_exact(ROW_STRIDE * LENS_PREVIEW_SIZE)
        .filter_map(|frame| {
            let left_shift = vertical_shift(&left, frame)?;
            let right_shift = vertical_shift(&right, frame)?;
            // Around the two seam meridians, roll displaces latitude in opposite
            // directions. Common vertical shift cancels in the difference.
            Some(((left_shift - right_shift) * 0.5 * DEGREES_PER_PIXEL).to_radians())
        })
        .collect();
    if estimates.is_empty()
        || estimates
            .iter()
            .any(|estimate| estimate.abs() > 1.0_f64.to_radians())
    {
        return None;
    }
    let roll = median(&mut estimates);
    estimates
        .iter()
        .all(|estimate| (estimate - roll).abs() <= 0.25_f64.to_radians())
        .then_some(roll)
}

type Sample = Option<(usize, f32, f32)>;

fn strip_maps(lenses: &[LensCalibration; 2], longitude: f64) -> [Vec<Sample>; 2] {
    std::array::from_fn(|eye| {
        let lens = &lenses[eye];
        let ([fx, fy], [cx, cy]) = lens.square_tile_projection(eye);
        let [yaw, pitch, roll] = lens.yaw_pitch_roll_degrees.map(f64::to_radians);
        let (sx, cos_x) = yaw.sin_cos();
        let (sy, cos_y) = (pitch + std::f64::consts::FRAC_PI_2).sin_cos();
        let (sz, cos_z) = roll.sin_cos();
        let mut map = Vec::with_capacity(STRIP_WIDTH * STRIP_HEIGHT);
        for row in 0..STRIP_HEIGHT {
            let latitude = (STRIP_HEIGHT / 2) as f64 - row as f64;
            let (sin_lat, cos_lat) = (latitude * DEGREES_PER_PIXEL).to_radians().sin_cos();
            for col in 0..STRIP_WIDTH {
                let dx = col as f64 - (STRIP_WIDTH / 2) as f64;
                let (sin_lon, cos_lon) =
                    (longitude + dx * DEGREES_PER_PIXEL).to_radians().sin_cos();
                // Use the same INSV basis, Euler order, and rear-axis flip as the shader.
                let [x, y, z] = [-cos_lon * cos_lat, -sin_lon * cos_lat, -sin_lat];
                let (y, z) = (cos_x * y - sx * z, sx * y + cos_x * z);
                let (x, z) = (cos_y * x + sy * z, -sy * x + cos_y * z);
                let (x, y) = (cos_z * x - sz * y, sz * x + cos_z * y);
                let (x, z) = if eye == 0 { (x, z) } else { (-x, -z) };
                if z < 100.0_f64.to_radians().cos() {
                    map.push(None);
                    continue;
                }
                let x = x / (z + lens.xi);
                let y = y / (z + lens.xi);
                let (x2, y2) = (x * x, y * y);
                let r2 = x2 + y2;
                let [k1, k2, k3] = lens.radial;
                let [p1, p2] = lens.tangential;
                let radial = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
                let u = cx + fx * (x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x2));
                let v = cy + fy * (y * radial + 2.0 * p2 * x * y + p1 * (r2 + 2.0 * y2));
                let (u, v) = (
                    u * LENS_PREVIEW_SIZE as f64 - 0.5,
                    v * LENS_PREVIEW_SIZE as f64 - 0.5,
                );
                let bounds = 0.0..(LENS_PREVIEW_SIZE - 1) as f64;
                map.push((bounds.contains(&u) && bounds.contains(&v)).then(|| {
                    let index = v as usize * ROW_STRIDE + u as usize + eye * LENS_PREVIEW_SIZE;
                    (index, u.fract() as f32, v.fract() as f32)
                }));
            }
        }
        map
    })
}

fn resample(map: &[Sample], frame: &[u8]) -> Vec<f32> {
    map.iter()
        .map(|sample| {
            let Some((index, fx, fy)) = *sample else {
                return f32::NAN;
            };
            let row = |i| (1.0 - fx) * f32::from(frame[i]) + fx * f32::from(frame[i + 1]);
            (1.0 - fy) * row(index) + fy * row(index + ROW_STRIDE)
        })
        .collect()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let mid = values.len() / 2;
    (values[(values.len() - 1) / 2] + values[mid]) * 0.5
}

fn vertical_shift(maps: &[Vec<Sample>; 2], frame: &[u8]) -> Option<f64> {
    let [front, rear] = maps.each_ref().map(|map| resample(map, frame));
    let mut shifts = Vec::new();
    for row in (24..STRIP_HEIGHT - 24).step_by(13) {
        for col in [21, STRIP_WIDTH / 2, 43] {
            if let Some(dy) = match_patch(&front, &rear, col, row) {
                shifts.push((row, dy));
            }
        }
    }
    let mut values: Vec<_> = shifts.iter().map(|&(_, dy)| dy).collect();
    if values.len() < 12 {
        return None;
    }
    let center = median(&mut values);
    // Require agreement across the strip so a single foreground object
    // cannot supply the reported correction on its own.
    shifts.retain(|&(_, dy)| (dy - center).abs() <= 1.6);
    let spread = shifts.first()?.0.abs_diff(shifts.last()?.0);
    if shifts.len() < 12 || shifts.len() * 2 < values.len() || spread < STRIP_HEIGHT / 5 {
        return None;
    }
    values.clear();
    values.extend(shifts.into_iter().map(|(_, dy)| dy));
    Some(median(&mut values))
}

fn match_patch(front: &[f32], rear: &[f32], col: usize, row: usize) -> Option<f64> {
    const PATCH_WIDTH: usize = PATCH_RADIUS * 2 + 1;
    const PIXELS: usize = PATCH_WIDTH * PATCH_WIDTH;
    const SEARCH_WIDTH: usize = (HORIZONTAL_SEARCH * 2 + 1) as usize;
    const SEARCH_HEIGHT: usize = (VERTICAL_SEARCH * 2 + 1) as usize;
    let first = (row - PATCH_RADIUS) * STRIP_WIDTH + col - PATCH_RADIUS;
    let mut patch = [0.0; PIXELS];
    for (y, output) in patch.chunks_exact_mut(PATCH_WIDTH).enumerate() {
        let start = first + y * STRIP_WIDTH;
        output.copy_from_slice(&front[start..start + PATCH_WIDTH]);
    }
    let mean = patch.iter().sum::<f32>() / PIXELS as f32;
    patch.iter_mut().for_each(|value| *value -= mean);
    let energy = patch.iter().map(|value| value * value).sum::<f32>();
    if !energy.is_finite() || energy < PIXELS as f32 * 16.0 {
        return None;
    }
    let mut scores = [[-1.0_f32; SEARCH_WIDTH]; SEARCH_HEIGHT];
    let mut best = (0, 0, 0.0);
    for (y, scores_row) in scores.iter_mut().enumerate() {
        let dy = y as i32 - VERTICAL_SEARCH;
        for (x, score) in scores_row.iter_mut().enumerate() {
            let dx = x as i32 - HORIZONTAL_SEARCH;
            let offset = (first as i32 + dy * STRIP_WIDTH as i32 + dx) as usize;
            let (mut sum, mut sum_square, mut product) = (0.0, 0.0, 0.0);
            for (j, expected) in patch.chunks_exact(PATCH_WIDTH).enumerate() {
                let start = offset + j * STRIP_WIDTH;
                for (&a, &b) in expected.iter().zip(&rear[start..start + PATCH_WIDTH]) {
                    sum += b;
                    sum_square += b * b;
                    product += a * b;
                }
            }
            let variance = sum_square - sum * sum / PIXELS as f32;
            if variance >= PIXELS as f32 * 9.0 {
                *score = product / (energy * variance).sqrt();
                if *score > best.2 {
                    best = (x, y, *score);
                }
            }
        }
    }
    let (x, y, peak) = best;
    if peak < 0.82 || x == 0 || x + 1 == SEARCH_WIDTH || y == 0 || y + 1 == SEARCH_HEIGHT {
        return None;
    }
    for (j, row) in scores.iter().enumerate() {
        if row
            .iter()
            .enumerate()
            .any(|(i, &score)| (i.abs_diff(x) > 2 || j.abs_diff(y) > 2) && score > peak - 0.04)
        {
            return None;
        }
    }
    let above = scores[y - 1][x];
    let below = scores[y + 1][x];
    let curvature = 2.0 * peak - above - below;
    let subpixel = if above > -1.0 && below > -1.0 && curvature > 0.0001 {
        (0.5 * (below - above) / curvature).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    Some(y as f64 - f64::from(VERTICAL_SEARCH) + f64::from(subpixel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_vertical_motion_despite_horizontal_parallax_and_exposure_difference() {
        let mut random = 142855u32;
        let front: Vec<_> = (0..STRIP_WIDTH * STRIP_HEIGHT)
            .map(|_| {
                random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                (random >> 24) as f32 * 0.5
            })
            .collect();
        let mut rear = vec![0.0; front.len()];
        for row in 0..STRIP_HEIGHT - 4 {
            for col in 6..STRIP_WIDTH {
                rear[(row + 4) * STRIP_WIDTH + col - 6] =
                    front[row * STRIP_WIDTH + col] * 1.4 + 13.0;
            }
        }
        let result = match_patch(&front, &rear, STRIP_WIDTH / 2, STRIP_HEIGHT / 2).unwrap();
        assert!((result - 4.0).abs() < 0.2);
        assert!(match_patch(
            &rear,
            &vec![100.0; rear.len()],
            STRIP_WIDTH / 2,
            STRIP_HEIGHT / 2
        )
        .is_none());
    }
}
