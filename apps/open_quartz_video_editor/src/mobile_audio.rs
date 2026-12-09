use crate::document::{AudioAsset, Rational, SAMPLE_RATE};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub type MediaError = String;
pub type StereoSample = [f32; 2];
pub const MAX_AUDIO_BLOCK: usize = 8192;

#[cfg(target_os = "android")]
#[path = "mobile_audio_android.rs"]
mod platform;
#[cfg(target_os = "ios")]
#[path = "mobile_audio_ios.rs"]
mod platform;

pub(crate) use platform::{mux, Encoder};

pub(crate) fn to_pcm16(samples: &[StereoSample], output: &mut [i16]) {
    for (dest, sample) in output.iter_mut().zip(samples.iter().flatten()) {
        *dest = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    }
}

pub struct AudioProbe {
    pub video: bool,
    pub audio: Option<AudioAsset>,
}

fn audio_probe(
    video: bool,
    stream: i32,
    rate: u32,
    channels: u16,
    start: i64,
    duration: i64,
) -> Result<AudioProbe, String> {
    let time_base = Rational::new(1, 1_000_000)?;
    Ok(AudioProbe {
        video,
        audio: usize::try_from(stream).ok().map(|stream| AudioAsset {
            stream,
            time_base,
            start_pts: start,
            duration_pts: (duration > 0).then_some(duration),
            rate,
            channels,
            codec: "aac".into(),
        }),
    })
}

pub fn probe(path: &Path) -> Result<AudioProbe, String> {
    if is_wav(path) {
        return Ok(AudioProbe {
            video: false,
            audio: Some(probe_wav(path)?),
        });
    }
    platform::probe(path)
}

fn is_wav(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

pub struct AudioReader {
    file: File,
    format: Wav,
    start: i64,
    cancel: Arc<AtomicBool>,
    scratch: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Wav {
    data_at: u64,
    frames: u64,
    rate: u32,
    channels: u16,
    bits: u16,
    floating: bool,
}

impl Wav {
    fn parse(file: &mut File) -> Result<Self, String> {
        let mut header = [0u8; 12];
        file.read_exact(&mut header).map_err(io_error)?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err("Expected a RIFF WAVE audio file".into());
        }
        let end = (u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap())) + 8)
            .min(file.metadata().map_err(io_error)?.len());
        let mut format = None;
        let mut data = None;
        let mut offset = 12;
        while offset + 8 <= end && (format.is_none() || data.is_none()) {
            file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            let mut chunk = [0u8; 8];
            file.read_exact(&mut chunk).map_err(io_error)?;
            let length = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
            let start = offset + 8;
            if start + length > end {
                return Err("Truncated WAVE audio chunk".into());
            }
            match &chunk[..4] {
                b"fmt " if length >= 16 => {
                    let mut settings = [0u8; 40];
                    file.read_exact(&mut settings[..length.min(40) as usize])
                        .map_err(io_error)?;
                    let u16_at = |at| u16::from_le_bytes(settings[at..at + 2].try_into().unwrap());
                    let mut kind = u16_at(0);
                    if kind == 0xfffe && length >= 40 && u16_at(16) >= 22 {
                        let subtype = &settings[24..40];
                        if subtype[2..] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] {
                            return Err("Unsupported WAVE subtype".into());
                        }
                        kind = u16_at(24);
                    }
                    let channels = u16_at(2);
                    let rate = u32::from_le_bytes(settings[4..8].try_into().unwrap());
                    let bits = u16_at(14);
                    let floating = kind == 3;
                    if !matches!(channels, 1 | 2)
                        || !(8_000..=192_000).contains(&rate)
                        || !matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32))
                        || u16_at(12) != channels * (bits / 8)
                    {
                        return Err("Unsupported WAVE encoding, rate, or channel layout".into());
                    }
                    format = Some((rate, channels, bits, floating));
                }
                b"data" => data = Some((start, length)),
                _ => {}
            }
            offset = start + length + length % 2;
        }
        let (rate, channels, bits, floating) = format.ok_or("WAVE format chunk is missing")?;
        let (data_at, bytes) = data.ok_or("WAVE sample data is missing")?;
        let stride = u64::from(channels * (bits / 8));
        if bytes == 0 || bytes % stride != 0 {
            return Err("Incomplete WAVE audio samples".into());
        }
        Ok(Self {
            data_at,
            frames: bytes / stride,
            rate,
            channels,
            bits,
            floating,
        })
    }

    fn bytes_per_frame(self) -> usize {
        usize::from(self.channels * (self.bits / 8))
    }

    fn sample(self, bytes: &[u8], frame: usize, channel: usize) -> f32 {
        let width = usize::from(self.bits / 8);
        let start =
            frame * self.bytes_per_frame() + channel.min(usize::from(self.channels - 1)) * width;
        let data = &bytes[start..start + width];
        let value = match (self.floating, self.bits) {
            (true, 32) => f32::from_le_bytes(data.try_into().unwrap()),
            (false, 8) => (f32::from(data[0]) - 128.0) / 128.0,
            (false, 16) => f32::from(i16::from_le_bytes(data.try_into().unwrap())) / 32768.0,
            (false, 24) => {
                let extended = i32::from_le_bytes([0, data[0], data[1], data[2]]);
                extended as f32 / 2147483648.0
            }
            (false, 32) => i32::from_le_bytes(data.try_into().unwrap()) as f32 / 2147483648.0,
            _ => unreachable!("WAVE format was validated"),
        };
        if value.is_finite() {
            value
        } else {
            0.0
        }
    }
}

fn probe_wav(path: &Path) -> Result<AudioAsset, String> {
    let wav = Wav::parse(&mut File::open(path).map_err(io_error)?)?;
    let codec = match (wav.floating, wav.bits) {
        (true, _) => "pcm_f32le".into(),
        (false, 8) => "pcm_u8".into(),
        (false, bits) => format!("pcm_s{bits}le"),
    };
    Ok(AudioAsset {
        stream: 0,
        time_base: Rational::new(1, wav.rate as i32)?,
        start_pts: 0,
        duration_pts: Some(i64::try_from(wav.frames).map_err(|_| "WAVE duration overflow")?),
        rate: wav.rate,
        channels: wav.channels,
        codec,
    })
}

impl AudioReader {
    pub(crate) fn timeline_range(&self) -> Result<Range<i64>, String> {
        let samples = u128::from(self.format.frames) * u128::from(SAMPLE_RATE)
            / u128::from(self.format.rate);
        let end = i64::try_from(samples).ok().and_then(|samples| self.start.checked_add(samples))
            .ok_or("Audio end overflow")?;
        Ok(self.start..end)
    }

    pub fn open(path: &Path, stream: usize, cancel: Arc<AtomicBool>) -> Result<Self, String> {
        if !is_wav(path) {
            return Self::open_aac(path, stream, cancel, None);
        }
        if stream != 0 {
            return Err("The selected WAVE audio stream is unavailable".into());
        }
        let mut file = File::open(path).map_err(io_error)?;
        let format = Wav::parse(&mut file)?;
        Ok(Self {
            file,
            format,
            start: 0,
            cancel,
            scratch: Vec::new(),
        })
    }

    pub(crate) fn open_prefix(path: &Path, stream: usize, cancel: Arc<AtomicBool>, seconds: u32) -> Result<Self, String> {
        Self::open_aac(path, stream, cancel, Some(seconds))
    }

    fn open_aac(path: &Path, stream: usize, cancel: Arc<AtomicBool>, seconds: Option<u32>) -> Result<Self, String> {
        let audio = platform::probe(path)?
            .audio
            .filter(|audio| audio.stream == stream)
            .ok_or("The selected AAC stream is unavailable")?;
        let origin = audio_sample(audio.start_pts, audio.time_base)?;
        let mut decoder = platform::Decoder::open(path, stream)?;
        let mut file = tempfile::tempfile().map_err(io_error)?;
        let stride = usize::from(audio.channels) * 2;
        let mut bytes = vec![0; 128 * 1024];
        let mut frames = 0i64;
        let limit = seconds.map(|seconds| i64::from(seconds) * i64::from(audio.rate));
        while !cancel.load(Ordering::Acquire) && limit.is_none_or(|limit| frames < limit) {
            let (length, pts) = decoder.read(&mut bytes)?;
            if length == 0 {
                break;
            }
            if length > bytes.len() || length % stride != 0 {
                return Err("AAC decoder returned a partial PCM frame".into());
            }
            let relative_us = i128::from(pts) - i128::from(audio.start_pts);
            let position = relative_us * i128::from(audio.rate);
            let offset = i64::try_from(position.signum() * (position.abs() + 500_000) / 1_000_000)
                .map_err(|_| "AAC sample position overflow")?;
            let skipped = frames
                .saturating_sub(offset)
                .max(0)
                .min((length / stride) as i64);
            if skipped as usize * stride == length {
                continue;
            }
            if offset > frames {
                let seek = (offset as u64)
                    .checked_mul(stride as u64)
                    .ok_or("AAC file offset overflow")?;
                file.seek(SeekFrom::Start(seek)).map_err(io_error)?;
                frames = offset;
            }
            file.write_all(&bytes[skipped as usize * stride..length])
                .map_err(io_error)?;
            frames = frames
                .checked_add((length / stride) as i64 - skipped)
                .ok_or("AAC sample count overflow")?;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Audio read cancelled".into());
        }
        if frames == 0 {
            return Err("AAC stream has no decoded samples".into());
        }
        let format = Wav {
            data_at: 0,
            frames: frames as u64,
            rate: audio.rate,
            channels: audio.channels,
            bits: 16,
            floating: false,
        };
        Ok(Self {
            file,
            format,
            start: origin,
            cancel,
            scratch: Vec::new(),
        })
    }

    pub fn read(&mut self, range: Range<i64>, output: &mut [StereoSample]) -> Result<(), String> {
        if range.end.checked_sub(range.start) != Some(output.len() as i64)
            || output.len() > MAX_AUDIO_BLOCK
        {
            return Err("Invalid audio read range".into());
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err("Audio read cancelled".into());
        }
        let range = range
            .start
            .checked_sub(self.start)
            .ok_or("Audio start overflow")?
            ..range
                .end
                .checked_sub(self.start)
                .ok_or("Audio end overflow")?;
        output.fill([0.0; 2]);
        let from = range.start.max(0);
        let source_position =
            |position: i64| u128::from(position as u64) * u128::from(self.format.rate);
        let end = range.end.min(
            (u128::from(self.format.frames) * u128::from(SAMPLE_RATE)
                / u128::from(self.format.rate)) as i64,
        );
        if from >= end {
            return Ok(());
        }
        let source_first = (source_position(from) / u128::from(SAMPLE_RATE)) as u64;
        let source_last = ((source_position(end - 1) / u128::from(SAMPLE_RATE)) as u64 + 1)
            .min(self.format.frames - 1);
        let stride = self.format.bytes_per_frame();
        self.scratch
            .resize((source_last - source_first + 1) as usize * stride, 0);
        self.file
            .seek(SeekFrom::Start(
                self.format.data_at + source_first * stride as u64,
            ))
            .map_err(io_error)?;
        self.file.read_exact(&mut self.scratch).map_err(io_error)?;
        let offset = (from - range.start) as usize;
        for (index, output) in output[offset..offset + (end - from) as usize]
            .iter_mut()
            .enumerate()
        {
            let position = source_position(from + index as i64);
            let source = (position / u128::from(SAMPLE_RATE)) as u64;
            let next = (source + 1).min(source_last);
            let fraction = (position % u128::from(SAMPLE_RATE)) as f32 / SAMPLE_RATE as f32;
            for (channel, sample) in output.iter_mut().enumerate() {
                let a =
                    self.format
                        .sample(&self.scratch, (source - source_first) as usize, channel);
                let b = self
                    .format
                    .sample(&self.scratch, (next - source_first) as usize, channel);
                *sample = a + fraction * (b - a);
            }
        }
        Ok(())
    }
}

pub fn audio_sample(pts: i64, time_base: Rational) -> Result<i64, String> {
    let scaled = i128::from(pts) * i128::from(time_base.numerator) * i128::from(SAMPLE_RATE);
    let divisor = i128::from(time_base.denominator);
    let rounded = scaled.signum() * (scaled.abs() + divisor / 2) / divisor;
    i64::try_from(rounded).map_err(|_| "Audio timestamp exceeds sample range".into())
}

fn io_error(error: std::io::Error) -> String {
    format!("WAVE audio: {error}")
}
