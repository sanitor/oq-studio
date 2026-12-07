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
    while !bytes.is_empty() {
        let field = varint(&mut bytes).ok_or_else(parse_error)?;
        let length = match field & 7 {
            0 => {
                varint(&mut bytes).ok_or_else(parse_error)?;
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
        Ok(LensCalibration {
            xi: v[0],
            focal: [v[1], v[2]],
            principal_point: [v[3], v[4]],
            yaw_pitch_roll_degrees: [v[5], v[6], v[7]],
            translation: [v[8], v[9], v[10]],
            radial: [v[11], v[12], v[13]],
            tangential: [v[14], v[15]],
            calibration_size: [v[16], v[17]],
        })
    };
    Ok([lens(1)?, lens(20)?])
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
        assert_eq!(rear.principal_point, [12000.0, 3010.0]);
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
}
