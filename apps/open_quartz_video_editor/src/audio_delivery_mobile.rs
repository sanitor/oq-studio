use super::{Level, SAMPLE_RATE};
use ebur128::{EbuR128, Mode};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

const CHANNELS: usize = 2;
const WAV_RATE: u32 = SAMPLE_RATE as u32;

pub(super) fn measure(path: &Path, raw: bool) -> Result<Level, String> {
    let mut file = File::open(path).map_err(io_error)?;
    let (offset, sample_bytes) = if raw {
        (0, 4)
    } else {
        let mut kind = [0; 4];
        file.read_exact(&mut kind).map_err(io_error)?;
        let length = match &kind {
            b"RIFF" => 44,
            b"RF64" => 80,
            _ => return Err("Invalid 24-bit WAVE header".into()),
        };
        (length, 3)
    };
    let mut meter = EbuR128::new(
        CHANNELS as u32,
        WAV_RATE,
        Mode::I | Mode::TRUE_PEAK | Mode::HISTOGRAM,
    )
    .map_err(|error| error.to_string())?;
    read_samples(file, offset, sample_bytes, |samples| {
        meter
            .add_frames_f32(samples)
            .map_err(|error| error.to_string())
    })?;
    let lufs = meter.loudness_global().map_err(|error| error.to_string())?;
    let peak = (0..CHANNELS as u32)
        .map(|channel| meter.true_peak(channel))
        .try_fold(0.0_f64, |peak, channel| {
            channel.map(|level| peak.max(level))
        })
        .map_err(|error| error.to_string())?;
    Ok(Level {
        integrated_lufs: lufs.is_finite().then_some(lufs),
        true_peak_dbtp: (peak > 0.0).then(|| 20.0 * peak.log10()),
    })
}

pub(super) fn write_wav(raw: &Path, path: &Path, gain: f64) -> Result<(), String> {
    let input = File::open(raw).map_err(io_error)?;
    let frames = input.metadata().map_err(io_error)?.len() / 8;
    let size = frames.checked_mul(6).ok_or("WAVE size overflow")?;
    let mut output = BufWriter::new(File::create(path).map_err(io_error)?);
    write_header(&mut output, frames, size).map_err(io_error)?;
    let gain = 10.0_f64.powf(gain / 20.0);
    read_samples(input, 0, 4, |samples| {
        for sample in samples {
            let scaled = (f64::from(*sample) * gain * 8_388_608.0)
                .round()
                .clamp(-8_388_608.0, 8_388_607.0) as i32;
            output
                .write_all(&scaled.to_le_bytes()[..3])
                .map_err(io_error)?;
        }
        Ok(())
    })?;
    output.flush().map_err(io_error)
}

fn write_header(out: &mut impl Write, frames: u64, size: u64) -> std::io::Result<()> {
    let extended = size > u64::from(u32::MAX - 36);
    if extended {
        out.write_all(b"RF64")?;
        out.write_all(&u32::MAX.to_le_bytes())?;
        out.write_all(b"WAVEds64")?;
        out.write_all(&28_u32.to_le_bytes())?;
        out.write_all(&(size + 72).to_le_bytes())?;
        out.write_all(&size.to_le_bytes())?;
        out.write_all(&frames.to_le_bytes())?;
        out.write_all(&0_u32.to_le_bytes())?;
    } else {
        out.write_all(b"RIFF")?;
        out.write_all(&(size as u32 + 36).to_le_bytes())?;
        out.write_all(b"WAVE")?;
    }
    out.write_all(b"fmt ")?;
    out.write_all(&16_u32.to_le_bytes())?;
    out.write_all(&1_u16.to_le_bytes())?;
    out.write_all(&(CHANNELS as u16).to_le_bytes())?;
    out.write_all(&WAV_RATE.to_le_bytes())?;
    out.write_all(&(WAV_RATE * 6).to_le_bytes())?;
    out.write_all(&6_u16.to_le_bytes())?;
    out.write_all(&24_u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&(if extended { u32::MAX } else { size as u32 }).to_le_bytes())
}

fn read_samples(
    mut file: File,
    offset: u64,
    bits: usize,
    mut consume: impl FnMut(&[f32]) -> Result<(), String>,
) -> Result<(), String> {
    let mut remaining = file
        .metadata()
        .map_err(io_error)?
        .len()
        .checked_sub(offset)
        .ok_or("Truncated audio delivery header")?;
    let stride = bits * CHANNELS;
    if remaining % stride as u64 != 0 {
        return Err("Audio delivery has a partial stereo sample".into());
    }
    file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
    let mut file = BufReader::new(file);
    let mut bytes = vec![0; 1024 * stride];
    let mut samples = Vec::with_capacity(2048);
    while remaining > 0 {
        let count = remaining.min(bytes.len() as u64) as usize;
        file.read_exact(&mut bytes[..count]).map_err(io_error)?;
        remaining -= count as u64;
        samples.clear();
        samples.extend(bytes[..count].chunks_exact(bits).map(|sample| {
            if bits == 4 {
                f32::from_le_bytes(sample.try_into().unwrap())
            } else {
                i32::from_le_bytes([0, sample[0], sample[1], sample[2]]) as f32 / 2147483648.0
            }
        }));
        consume(&samples)?;
    }
    Ok(())
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}
