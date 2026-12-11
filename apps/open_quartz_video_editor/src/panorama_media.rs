use crate::document::{HdrTransfer, Rational};
use std::path::Path;

pub(crate) type ImportError = Box<dyn std::error::Error>;

#[derive(Clone)]
pub(crate) struct TrackInfo {
    pub codec: String,
    pub start_pts: Option<i64>,
    pub duration_pts: Option<i64>,
    pub time_base: Rational,
    pub average_frame_rate: Option<Rational>,
}

impl TrackInfo {
    pub fn duration_ns(&self) -> Result<Option<i64>, ImportError> {
        self.duration_pts.map(|duration| {
            let denominator = i128::from(self.time_base.denominator);
            let value = i128::from(duration) * i128::from(self.time_base.numerator) * 1_000_000_000;
            Ok(i64::try_from((value + denominator / 2) / denominator)?)
        }).transpose()
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) struct CameraFrame(crate::mobile_video::VideoInfo, crate::mobile_video::VideoFrame);

#[cfg(any(target_os = "macos", windows))]
pub(crate) struct CameraFrame(pub oq_media::FrameLease);

impl CameraFrame {
    pub fn pts_ns(&self) -> Option<i64> {
        #[cfg(any(target_os = "macos", windows))]
        return self.0.frame.pts_ns();
        #[cfg(any(target_os = "ios", target_os = "android"))]
        return Some(self.1.pts_ns);
    }

    pub fn hdr_transfer(&self) -> Option<HdrTransfer> {
        #[cfg(any(target_os = "macos", windows))]
        return match self.0.frame.color().transfer {
            oq_media::TransferFunction::Pq => Some(HdrTransfer::Pq),
            oq_media::TransferFunction::Hlg => Some(HdrTransfer::Hlg),
            _ => None,
        };
        #[cfg(any(target_os = "ios", target_os = "android"))]
        return self.0.hdr_transfer;
    }

    pub fn luma_thumbnail(&self, size: usize) -> Result<Vec<u8>, String> {
        #[cfg(any(target_os = "macos", windows))]
        return self.0.frame.luma_thumbnail(size);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            let (w, h) = (self.0.width as usize, self.0.height as usize);
            if size == 0 || size > w.min(h) || self.1.rgba.len() != w * h * 4 {
                return Err("Invalid camera thumbnail dimensions".into());
            }
            let mut luma = Vec::with_capacity(size * size);
            for y in 0..size {
                let row = ((2 * y + 1) * h / (2 * size)) * w;
                for x in 0..size {
                    let index = (row + (2 * x + 1) * w / (2 * size)) * 4;
                    let [r, g, b] = std::array::from_fn(|c| u32::from(self.1.rgba[index + c]));
                    luma.push(((54 * r + 183 * g + 19 * b) / 256) as u8);
                }
            }
            Ok(luma)
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn hardware_probe(path: &Path, track: u32) -> Result<(TrackInfo, CameraFrame), ImportError> {
    use std::sync::{atomic::AtomicBool, Arc};
    let cancel = Arc::new(AtomicBool::new(false));
    let mut session = oq_media::Session::open_track(path, track, cancel.clone())?;
    let info = session.source_info().clone();
    if !info.seekable || info.start_pts.is_none() || info.duration_pts.is_none_or(|duration| duration <= 0) {
        return Err("Camera video requires seekable tracks with known timestamps and duration".into());
    }
    let frame = session.frame_at_ns_for_editing(0, 1, cancel)?
        .ok_or("Camera track has no first hardware frame")?.frame;
    let rate = |rate: oq_media::RationalTimeBase| Rational::new(rate.numerator, rate.denominator);
    Ok((TrackInfo {
        codec: info.codec,
        start_pts: info.start_pts,
        duration_pts: info.duration_pts,
        time_base: rate(info.time_base)?,
        average_frame_rate: info.average_frame_rate.map(rate).transpose()?,
    }, CameraFrame(frame)))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn hardware_probe(path: &Path, id: u32) -> Result<(TrackInfo, CameraFrame), ImportError> {
    let (track, track_info) = mobile_track_info(path, id)?;
    let (info, frame) = crate::mobile_video::probe_track(path, id)?;
    if (track.width, track.height) != (info.width, info.height) {
        return Err("Camera track dimensions differ from the decoded picture".into());
    }
    Ok((track_info, CameraFrame(info, frame)))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn mobile_track_info(path: &Path, id: u32) -> Result<(crate::panorama_container::VideoTrack, TrackInfo), ImportError> {
    let (track, codec, samples) = crate::panorama_container::camera_track_format(path, id)?;
    let mut count = u64::from(samples) * u64::from(track.timescale);
    let mut duration = track.duration;
    while duration != 0 {
        (count, duration) = (duration, count % duration);
    }
    if count == 0 || samples == 0 || track.duration == 0 {
        return Err("Camera track has invalid presentation timing".into());
    }
    let fps = Rational::new(
        i32::try_from(u64::from(samples) * u64::from(track.timescale) / count)?,
        i32::try_from(track.duration / count)?,
    )?;
    let info = TrackInfo {
        codec: codec.into(),
        start_pts: Some(0),
        duration_pts: Some(i64::try_from(track.duration)?),
        time_base: Rational::new(1, i32::try_from(track.timescale)?)?,
        average_frame_rate: Some(fps),
    };
    Ok((track, info))
}
