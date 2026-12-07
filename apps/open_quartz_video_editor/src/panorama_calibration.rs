use std::io::{self, Read, Seek, SeekFrom};

const MAGIC: &[u8; 32] = b"8db42d694ccc418790edff439fe026bf";
const FOOTER_BYTES: u64 = 72;
const MAX_METADATA_BYTES: u32 = 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) struct LensCalibration {
    pub xi: f64,
    pub focal: [f64; 2],
    pub principal_point: [f64; 2],
    pub yaw_pitch_roll_degrees: [f64; 3],
    pub translation: [f64; 3],
    pub radial: [f64; 3],
    pub tangential: [f64; 2],
    pub calibration_size: [f64; 2],
    pub lens_type: u32,
    pub blend_angle_degrees: Option<u32>,
}

impl LensCalibration {
    pub(crate) fn square_tile_projection(&self, index: usize) -> ([f64; 2], [f64; 2]) {
        let [width, height] = self.calibration_size;
        let tile_width = width * 0.5;
        let crop_x = (tile_width - height) * 0.5;
        let [cx, cy] = self.principal_point;
        (
            self.focal.map(|value| value / height),
            [
                (cx + 0.5 - tile_width * index as f64 - crop_x) / height,
                (cy + 0.5) / height,
            ],
        )
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn le_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap())
}

fn read_at(reader: &mut (impl Read + Seek), offset: u64, data: &mut [u8]) -> io::Result<()> {
    reader.seek(SeekFrom::Start(offset))?;
    reader.read_exact(data)
}

pub(crate) fn read_x4_calibration(
    reader: &mut (impl Read + Seek),
) -> io::Result<[LensCalibration; 2]> {
    parse_metadata(&read_x4_record(reader, 1, MAX_METADATA_BYTES)?)
}

pub(crate) fn read_x4_record(
    reader: &mut (impl Read + Seek),
    id: u8,
    max_record_size: u32,
) -> io::Result<Vec<u8>> {
    let length = reader.seek(SeekFrom::End(0))?;
    let footer_offset = length
        .checked_sub(FOOTER_BYTES)
        .ok_or_else(|| invalid("Missing INSV footer"))?;
    let mut footer = [0; FOOTER_BYTES as usize];
    read_at(reader, footer_offset, &mut footer)?;
    if &footer[40..] != MAGIC || le_u32(&footer[36..40]) != 3 {
        return Err(invalid("Unsupported INSV metadata footer"));
    }
    let trailer_size = u64::from(le_u32(&footer[32..36]));
    let trailer_start = length
        .checked_sub(trailer_size)
        .ok_or_else(|| invalid("Invalid INSV trailer extent"))?;

    // X4 v3 writes a two-byte index marker followed by its little-endian length.
    let descriptor_offset = footer_offset
        .checked_sub(6)
        .ok_or_else(|| invalid("Missing INSV index descriptor"))?;
    let mut descriptor = [0; 6];
    read_at(reader, descriptor_offset, &mut descriptor)?;
    let size = le_u32(&descriptor[2..6]);
    if size == 0 || size > MAX_METADATA_BYTES || size % 10 != 0 {
        return Err(invalid("Invalid INSV index length"));
    }
    let index_offset = descriptor_offset
        .checked_sub(u64::from(size))
        .filter(|offset| *offset >= trailer_start)
        .ok_or_else(|| invalid("Invalid INSV index extent"))?;
    let mut index = vec![0; size as usize];
    read_at(reader, index_offset, &mut index)?;
    let record = index
        .chunks_exact(10)
        .find(|entry| entry[0] == id)
        .ok_or_else(|| invalid("Missing INSV trailer record"))?;
    let size = le_u32(&record[2..6]);
    let record_offset = trailer_start + u64::from(le_u32(&record[6..10]));
    if size == 0 || size > max_record_size || record_offset + u64::from(size) > index_offset {
        return Err(invalid("Invalid INSV camera metadata extent"));
    }
    let mut metadata = vec![0; size as usize];
    read_at(reader, record_offset, &mut metadata)?;
    Ok(metadata)
}

pub(crate) fn varint(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = input.split_first()?;
        *input = rest;
        if shift == 63 && *byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Some(value);
        }
    }
    None
}

fn parse_metadata(mut bytes: &[u8]) -> io::Result<[LensCalibration; 2]> {
    let parse_error = || invalid("Malformed INSV camera metadata");
    let mut calibration = None;
    let mut factory_calibration = None;
    let mut sensor_crop = None;
    let mut blend_angle = None;
    while !bytes.is_empty() {
        let field = varint(&mut bytes).ok_or_else(parse_error)?;
        let length = match field & 7 {
            0 => {
                let value = varint(&mut bytes).ok_or_else(parse_error)?;
                if field >> 3 == 128 && value != 0 {
                    blend_angle = Some(u32::try_from(value).map_err(|_| parse_error())?);
                }
                continue;
            }
            1 => 8,
            2 => usize::try_from(varint(&mut bytes).ok_or_else(parse_error)?)
                .map_err(|_| parse_error())?,
            5 => 4,
            _ => return Err(parse_error()),
        };
        let (value, rest) = bytes.split_at_checked(length).ok_or_else(parse_error)?;
        bytes = rest;
        match (field >> 3, field & 7) {
            (54, 2) => calibration = Some(value),
            (56, 2) => factory_calibration = Some(value),
            (27, 2) => sensor_crop = Some(parse_sensor_crop(value)?),
            _ => {}
        }
    }
    let record = calibration
        .or(factory_calibration)
        .ok_or_else(|| invalid("Missing INSV lens calibration"))?;
    let text = std::str::from_utf8(record).map_err(|_| parse_error())?;
    let values = text
        .split('_')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| parse_error())?;
    if values.len() != 40 || values[0] != 2.0 || values.iter().any(|value| !value.is_finite()) {
        return Err(invalid("Unsupported INSV dual-lens calibration format"));
    }
    let lens = |base: usize| {
        let v = &values[base..base + 19];
        if v[0] <= 0.0 || v[1] <= 0.0 || v[2] <= 0.0 || v[16] <= 0.0 || v[17] <= 0.0 {
            return Err(invalid("Invalid INSV optical calibration"));
        }
        if v[18].fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&v[18]) {
            return Err(invalid("Invalid INSV lens type"));
        }
        let lens_type = v[18] as u32;
        if lens_type == 71 && blend_angle.is_some_and(|angle| !(180..=200).contains(&angle)) {
            return Err(invalid("Invalid X4 bare-lens blend angle"));
        }
        Ok(LensCalibration {
            xi: v[0],
            focal: [v[1], v[2]],
            principal_point: [v[3], v[4]],
            yaw_pitch_roll_degrees: [v[5], v[6], v[7]],
            translation: [v[8], v[9], v[10]],
            radial: [v[11], v[12], v[13]],
            tangential: [v[14], v[15]],
            calibration_size: [v[16], v[17]],
            lens_type,
            blend_angle_degrees: blend_angle,
        })
    };
    let mut lenses = [lens(1)?, lens(20)?];
    let crop = sensor_crop.ok_or_else(|| invalid("Missing INSV sensor crop calibration"))?;
    crop.apply(&mut lenses)?;
    Ok(lenses)
}

struct SensorCrop {
    source: [f64; 2],
    window: [f64; 2],
    offset: [f64; 2],
}

fn parse_sensor_crop(mut bytes: &[u8]) -> io::Result<SensorCrop> {
    let malformed = || invalid("Malformed INSV sensor crop calibration");
    let mut dimensions = [0.0; 4];
    let mut offset = [0.0; 2];
    while !bytes.is_empty() {
        let field = varint(&mut bytes).ok_or_else(malformed)?;
        match (field >> 3, field & 7) {
            (index @ 1..=4, 0) => {
                let value = varint(&mut bytes).ok_or_else(malformed)?;
                dimensions[index as usize - 1] =
                    f64::from(u32::try_from(value).map_err(|_| malformed())?);
            }
            (index @ 5..=6, 0) => {
                offset[index as usize - 5] =
                    f64::from(varint(&mut bytes).ok_or_else(malformed)? as i32);
            }
            (_, 0) => {
                varint(&mut bytes).ok_or_else(malformed)?;
            }
            (_, wire @ (1 | 2 | 5)) => {
                let length = match wire {
                    1 => 8,
                    5 => 4,
                    _ => usize::try_from(varint(&mut bytes).ok_or_else(malformed)?)
                        .map_err(|_| malformed())?,
                };
                bytes = bytes.get(length..).ok_or_else(malformed)?;
            }
            _ => return Err(malformed()),
        }
    }
    let [source_width, source_height, width, height] = dimensions;
    if width <= 0.0 || width != height || width > source_width || height > source_height {
        return Err(invalid("Unsupported INSV sensor crop window"));
    }
    Ok(SensorCrop {
        source: [source_width, source_height],
        window: [width, height],
        offset,
    })
}

impl SensorCrop {
    fn apply(&self, lenses: &mut [LensCalibration; 2]) -> io::Result<()> {
        let [width, height] = self.window;
        let [source_width, source_height] = self.source;
        let left = (source_width - width) * 0.5 + self.offset[0];
        let top = (source_height - height) * 0.5 + self.offset[1];
        if left < 0.0 || top < 0.0 || left + width > source_width || top + height > source_height {
            return Err(invalid("INSV sensor crop lies outside its source"));
        }
        for (index, lens) in lenses.iter_mut().enumerate() {
            let [canvas_width, canvas_height] = lens.calibration_size;
            let tile_width = canvas_width * 0.5;
            if [tile_width, canvas_height] == self.window && self.source != self.window {
                continue;
            }
            if tile_width * source_height != canvas_height * source_width {
                return Err(invalid(
                    "INSV sensor crop disagrees with the lens calibration canvas",
                ));
            }
            let scale = source_width / tile_width;
            let tile = index as f64;
            let [cx, cy] = lens.principal_point;
            lens.principal_point = [
                (cx - tile * tile_width + 0.5) * scale - 0.5 - left + tile * width,
                (cy + 0.5) * scale - 0.5 - top,
            ];
            lens.focal = lens.focal.map(|focal| focal * scale);
            lens.calibration_size = [2.0 * width, height];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x4_reads_refined_intrinsics_and_extrinsics_for_both_lenses() {
        let value = b"2_1.9_4600_4610_4000_3000_-0.6_0.3_89.5_0_0_0_0.37_1.4_-4.2_-0.001_0.0005_16000_6000_71_1.95_4590_4605_12000_3010_0.6_0.2_90_0.001_0.002_-0.032_0.38_1.3_-4.1_-0.0004_0.001_16000_6000_71_197632";
        let mut metadata = vec![
            0xb2,
            0x03,
            (value.len() as u8 & 127) | 128,
            (value.len() >> 7) as u8,
        ];
        metadata.extend(value);
        metadata.extend([0x80, 0x08, 0xbe, 0x01]); // Blend angle, 190 degrees.
                                                   // 8000 × 6000 lens tile, 5632 × 5632 recorded window, centered.
        metadata.extend([
            0xda, 0x01, 12, 8, 0xc0, 0x3e, 16, 0xf0, 0x2e, 24, 0x80, 0x2c, 32, 0x80, 0x2c,
        ]);
        let mut trailer = metadata.clone();
        trailer.extend([1, 1]);
        trailer.extend((metadata.len() as u32).to_le_bytes());
        trailer.extend(0u32.to_le_bytes());
        trailer.extend([0; 2]);
        trailer.extend(10u32.to_le_bytes());
        trailer.extend([0; 32]);
        trailer.extend(((trailer.len() + 40) as u32).to_le_bytes());
        trailer.extend(3u32.to_le_bytes());
        trailer.extend(MAGIC);
        let [front, rear] = read_x4_calibration(&mut io::Cursor::new(trailer)).unwrap();
        assert_eq!(front.focal, [4600.0, 4610.0]);
        assert_eq!(front.calibration_size, [11264.0, 5632.0]);
        assert_eq!(front.principal_point, [2816.0, 2816.0]);
        assert_eq!(rear.principal_point, [8448.0, 2826.0]);
        assert_eq!(rear.lens_type, 71);
        assert_eq!(rear.blend_angle_degrees, Some(190));
        assert_eq!(rear.yaw_pitch_roll_degrees, [0.6, 0.2, 90.0]);
        assert_eq!(rear.translation, [0.001, 0.002, -0.032]);
        assert_eq!(front.radial, [0.37, 1.4, -4.2]);
        assert_eq!(rear.tangential, [-0.0004, 0.001]);
    }

    #[test]
    fn malformed_metadata_fails_without_returning_a_partial_calibration() {
        assert!(parse_metadata(&[0xb2, 0x03, 0x7f, b'2']).is_err());
        assert!(parse_metadata(&[0xb2, 0x03, 0x01, b'2']).is_err());
        assert!(read_x4_calibration(&mut io::Cursor::new([0; 72])).is_err());
    }

    #[test]
    fn already_cropped_intrinsics_are_not_shifted_again() {
        let crop = SensorCrop {
            source: [8000.0, 6000.0],
            window: [5632.0, 5632.0],
            offset: [16.0, -8.0],
        };
        let mut lenses = std::array::from_fn(|side| LensCalibration {
            xi: 1.9,
            focal: [4618.0, 4617.0],
            principal_point: [2816.0 + side as f64 * 5632.0, 2816.0],
            yaw_pitch_roll_degrees: [0.0, 0.0, 90.0],
            translation: [0.0; 3],
            radial: [0.0; 3],
            tangential: [0.0; 2],
            calibration_size: [11264.0, 5632.0],
            lens_type: 71,
            blend_angle_degrees: None,
        });
        crop.apply(&mut lenses).unwrap();
        assert_eq!(lenses[1].principal_point, [8448.0, 2816.0]);
        assert_eq!(lenses[0].focal, [4618.0, 4617.0]);
    }
}
