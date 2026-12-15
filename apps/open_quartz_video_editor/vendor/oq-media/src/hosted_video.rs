//! Software decoding used only by debug builds of the hosted Studio UI suite.

use crate::{RationalTimeBase, SourceInfo, TransferFunction};
use ffmpeg_next::{Error, Packet, codec, format, frame::Video, media, software::scaling};
use std::path::{Path, PathBuf};

pub struct Picture {
    pub pts_ns: i64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub transfer: TransferFunction,
    pub duration_ns: Option<i64>,
}

pub struct Reader {
    path: PathBuf,
    input: format::context::Input,
    decoder: codec::decoder::Video,
    scaler: Option<scaling::Context>,
    pub info: SourceInfo,
    origin: Option<i64>,
    draining: bool,
    current: Option<Picture>,
    last_target: Option<i64>,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self, String> {
        ffmpeg_next::init().map_err(|error| error.to_string())?;
        let input = format::input(path).map_err(|error| error.to_string())?;
        let stream = input
            .streams()
            .best(media::Type::Video)
            .ok_or("No video track")?;
        let index = stream.index();
        let time_base = RationalTimeBase {
            numerator: stream.time_base().numerator(),
            denominator: stream.time_base().denominator(),
        };
        let origin = (stream.start_time() != i64::MIN).then(|| stream.start_time());
        let rate = stream.avg_frame_rate();
        let info = SourceInfo {
            stream_index: index,
            time_base,
            start_pts: origin,
            duration_pts: (stream.duration() > 0).then(|| stream.duration()),
            average_frame_rate: (rate.numerator() > 0 && rate.denominator() > 0).then(|| {
                RationalTimeBase {
                    numerator: rate.numerator(),
                    denominator: rate.denominator(),
                }
            }),
            seekable: path.is_file(),
            codec: stream.parameters().id().name().into(),
            has_audio: input
                .streams()
                .any(|stream| stream.parameters().medium() == media::Type::Audio),
        };
        let decoder = codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().video())
            .map_err(|error| error.to_string())?;
        Ok(Self {
            path: path.into(),
            input,
            decoder,
            scaler: None,
            info,
            origin,
            draining: false,
            current: None,
            last_target: None,
        })
    }

    pub fn at(&mut self, target: u64) -> Result<&Picture, String> {
        let target = i64::try_from(target).map_err(|_| "Video target exceeds the time range")?;
        if self.last_target.is_some_and(|previous| target < previous) {
            *self = Self::open(&self.path)?;
        }
        self.last_target = Some(target);
        if self.current.is_none() {
            self.current = self.decode()?;
        }
        // Match the desktop decoder's first-picture-at-or-after rule. Allow
        // one nanosecond for different rounding at the same sample boundary.
        while self
            .current
            .as_ref()
            .is_some_and(|frame| frame.pts_ns + 1 < target)
        {
            let Some(next) = self.decode()? else { break };
            self.current = Some(next);
        }
        self.current
            .as_ref()
            .ok_or_else(|| "Video contains no decodable pictures".into())
    }

    pub fn decode(&mut self) -> Result<Option<Picture>, String> {
        let mut frame = Video::empty();
        loop {
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => break,
                Err(Error::Eof) => return Ok(None),
                Err(Error::Other {
                    errno: ffmpeg_next::error::EAGAIN,
                }) if !self.draining => {}
                Err(error) => return Err(format!("Cannot receive hosted video frame: {error}")),
            }
            let mut packet = Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() != self.info.stream_index => continue,
                Ok(()) => self
                    .decoder
                    .send_packet(&packet)
                    .map_err(|error| error.to_string())?,
                Err(Error::Eof) => {
                    self.decoder.send_eof().map_err(|error| error.to_string())?;
                    self.draining = true;
                }
                Err(error) => return Err(format!("Cannot read hosted video packet: {error}")),
            }
        }
        let pts = frame
            .timestamp()
            .or_else(|| frame.pts())
            .ok_or("Video picture has no timestamp")?;
        let origin = *self.origin.get_or_insert(pts);
        let pts_ns = self
            .info
            .time_base
            .ticks_to_ns(i128::from(pts) - i128::from(origin))?;
        let ticks = unsafe { (*frame.as_ptr()).duration };
        let duration_ns = (ticks > 0)
            .then(|| self.info.time_base.ticks_to_ns(i128::from(ticks)))
            .transpose()?;
        let transfer = match frame.color_transfer_characteristic() {
            ffmpeg_next::color::TransferCharacteristic::SMPTE2084 => TransferFunction::Pq,
            ffmpeg_next::color::TransferCharacteristic::ARIB_STD_B67 => TransferFunction::Hlg,
            _ => TransferFunction::Bt709,
        };
        let (width, height) = (frame.width(), frame.height());
        let format = frame.format();
        let hdr = matches!(transfer, TransferFunction::Pq | TransferFunction::Hlg);
        let output = if hdr {
            format::Pixel::YUV444P10LE
        } else {
            format::Pixel::RGBA
        };
        if self.scaler.as_ref().is_none_or(|scaler| {
            let input = scaler.input();
            (input.width, input.height, input.format) != (width, height, format)
                || scaler.output().format != output
        }) {
            self.scaler = Some(
                scaling::Context::get(
                    format,
                    width,
                    height,
                    output,
                    width,
                    height,
                    scaling::Flags::BILINEAR,
                )
                .map_err(|error| error.to_string())?,
            );
        }
        let mut converted = Video::empty();
        let scaler = self.scaler.as_mut().unwrap();
        use ffmpeg_next::{color, ffi};
        let matrix = match frame.color_space() {
            color::Space::BT709 => ffi::SWS_CS_ITU709,
            color::Space::BT2020NCL | color::Space::BT2020CL => ffi::SWS_CS_BT2020,
            _ => ffi::SWS_CS_DEFAULT,
        };
        let full = frame.color_range() == color::Range::JPEG;
        if unsafe {
            let coeff = ffi::sws_getCoefficients(matrix);
            ffi::sws_setColorspaceDetails(
                scaler.as_mut_ptr(),
                coeff,
                i32::from(full),
                coeff,
                i32::from(!hdr || full),
                0,
                1 << 16,
                1 << 16,
            )
        } < 0
        {
            return Err("Cannot configure hosted video color conversion".into());
        }
        scaler
            .run(&frame, &mut converted)
            .map_err(|error| error.to_string())?;
        let rgba = if hdr {
            pack_hdr(&converted, full)
        } else {
            let row_bytes = width as usize * 4;
            converted
                .data(0)
                .chunks_exact(converted.stride(0))
                .take(height as usize)
                .flat_map(|row| row[..row_bytes].iter().copied())
                .collect()
        };
        Ok(Some(Picture {
            pts_ns,
            width,
            height,
            rgba,
            transfer,
            duration_ns,
        }))
    }
}

// Keep all ten signal bits for the same GPU input shader used by Android.
fn pack_hdr(frame: &Video, full: bool) -> Vec<u8> {
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    let mut bytes = Vec::with_capacity(width * height * 4);
    let planes = [0, 1, 2].map(|plane| (frame.data(plane), frame.stride(plane)));
    for row in 0..height {
        for column in 0..width {
            let mut word = u32::from(full) << 30;
            for ((data, stride), shift) in planes.into_iter().zip([0, 10, 20]) {
                let offset = row * stride + column * 2;
                let value = u16::from_le_bytes([data[offset], data[offset + 1]]);
                word |= u32::from(value & 1023) << shift;
            }
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes
}
