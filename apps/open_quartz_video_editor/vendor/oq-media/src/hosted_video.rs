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
    next: Option<Picture>,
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
            next: None,
        })
    }

    pub fn at(&mut self, target: u64) -> Result<&Picture, String> {
        let target = i64::try_from(target).map_err(|_| "Video target exceeds the time range")?;
        if self
            .current
            .as_ref()
            .is_some_and(|frame| frame.pts_ns > target)
        {
            *self = Self::open(&self.path)?;
        }
        if self.current.is_none() {
            self.current = self.decode()?;
        }
        loop {
            if self.next.is_none() {
                self.next = self.decode()?;
            }
            // Timeline frame conversion floors to nanoseconds while media PTS
            // round to nearest. Both can describe the same sample boundary.
            if !self
                .next
                .as_ref()
                .is_some_and(|frame| frame.pts_ns <= target.saturating_add(1))
            {
                break;
            }
            self.current = self.next.take();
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
        if self.scaler.as_ref().is_none_or(|scaler| {
            let input = scaler.input();
            (input.width, input.height, input.format) != (width, height, format)
        }) {
            self.scaler = Some(
                scaling::Context::get(
                    format,
                    width,
                    height,
                    format::Pixel::RGBA,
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
        if unsafe {
            let coeff = ffi::sws_getCoefficients(matrix);
            ffi::sws_setColorspaceDetails(
                scaler.as_mut_ptr(),
                coeff,
                i32::from(frame.color_range() == color::Range::JPEG),
                coeff,
                1,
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
        let row_bytes = width as usize * 4;
        let rgba = converted
            .data(0)
            .chunks_exact(converted.stride(0))
            .take(height as usize)
            .flat_map(|row| row[..row_bytes].iter().copied())
            .collect();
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
