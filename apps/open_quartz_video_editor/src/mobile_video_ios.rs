use super::{VideoFrame, VideoInfo};
use open_quartz::rendering::videotoolbox::{
    ColorInfo, ColorMatrix, ColorPrimaries, TransferFunction, VideoToolboxFrame,
};
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

#[repr(C)]
struct Info {
    width: u32,
    height: u32,
    duration_ns: i64,
    hdr_transfer: i32,
}

#[repr(C)]
#[derive(Default)]
struct SurfaceColor {
    matrix: i32,
    transfer: i32,
    primaries: i32,
}

impl SurfaceColor {
    fn into_color(self, hdr: Option<crate::document::HdrTransfer>) -> ColorInfo {
        use crate::document::HdrTransfer;
        let matrix = match self.matrix {
            5 | 6 => ColorMatrix::Bt601,
            9 => ColorMatrix::Bt2020,
            _ => ColorMatrix::Bt709,
        };
        let transfer = match (self.transfer, hdr) {
            (_, Some(HdrTransfer::Pq)) | (16, _) => TransferFunction::Pq,
            (_, Some(HdrTransfer::Hlg)) | (18, _) => TransferFunction::Hlg,
            (13, _) => TransferFunction::Srgb,
            _ => TransferFunction::Bt709,
        };
        let primaries = match self.primaries {
            5 | 6 => ColorPrimaries::Bt470Bg,
            9 => ColorPrimaries::Bt2020,
            _ => ColorPrimaries::Bt709,
        };
        ColorInfo {
            matrix,
            matrix_assumed: !matches!(self.matrix, 1 | 5 | 6 | 9),
            full_range: false,
            transfer,
            transfer_assumed: hdr.is_none() && !matches!(self.transfer, 1 | 13 | 16 | 18),
            primaries,
            primaries_assumed: !matches!(self.primaries, 1 | 5 | 6 | 9),
        }
    }
}

#[link(name = "oq_ios_hardware_video", kind = "static")]
#[link(name = "Foundation", kind = "framework")]
#[link(name = "AVFoundation", kind = "framework")]
#[link(name = "CoreMedia", kind = "framework")]
#[link(name = "CoreVideo", kind = "framework")]
#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn oq_ios_simulator_video_decode_enabled() -> bool;
    fn oq_ios_video_open(
        path: *const c_char,
        track_id: u32,
        native_surface: bool,
        info: *mut Info,
        error: *mut c_char,
        size: usize,
    ) -> *mut c_void;
    fn oq_ios_video_frame(
        handle: *mut c_void,
        target_ns: i64,
        rgba: *mut u8,
        capacity: usize,
        pts_ns: *mut i64,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn oq_ios_video_surface(
        handle: *mut c_void,
        target_ns: i64,
        surface: *mut *mut c_void,
        color: *mut SurfaceColor,
        pts_ns: *mut i64,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn oq_ios_video_close(handle: *mut c_void);
    #[cfg(all(test, feature = "ui-automation"))]
    fn oq_ios_video_decoded_samples(handle: *mut c_void) -> u64;
    fn oq_ios_video_next_frame(
        handle: *mut c_void,
        rgba: *mut u8,
        capacity: usize,
        pts_ns: *mut i64,
        error: *mut c_char,
        size: usize,
    ) -> i32;
}

pub(crate) fn simulator_video_decode_enabled() -> bool {
    // The bridge enables this mode only in an explicitly opted-in automation build for Simulator.
    unsafe { oq_ios_simulator_video_decode_enabled() }
}

pub(super) struct Decoder {
    handle: NonNull<c_void>,
    pub(super) info: VideoInfo,
}

fn error_message(error: &[c_char; 512]) -> String {
    // The buffer is initialized with NUL bytes and snprintf terminates writes.
    let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    if message.is_empty() {
        "Hardware VideoToolbox failed".into()
    } else {
        message.into_owned()
    }
}

impl Decoder {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        Self::open_track(path, None)
    }

    pub(super) fn open_track(path: &Path, track_id: Option<u32>) -> Result<Self, String> {
        Self::open_with_output(path, track_id, false)
    }

    pub(super) fn open_surface(path: &Path, track_id: Option<u32>) -> Result<Self, String> {
        Self::open_with_output(path, track_id, true)
    }

    fn open_with_output(path: &Path, track_id: Option<u32>, native_surface: bool) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut error = [0; 512];
        let mut info = Info {
            width: 0,
            height: 0,
            duration_ns: 0,
            hdr_transfer: 0,
        };
        // The bridge returns an owned handle and fills the metadata on success.
        let handle =
            unsafe { oq_ios_video_open(path.as_ptr(), track_id.unwrap_or(0), native_surface, &mut info, error.as_mut_ptr(), error.len()) };
        let handle = NonNull::new(handle).ok_or_else(|| error_message(&error))?;
        Ok(Self {
            handle,
            info: VideoInfo {
                width: info.width,
                height: info.height,
                duration_ns: info.duration_ns,
                hdr_transfer: VideoInfo::hdr_from_code(info.hdr_transfer),
            },
        })
    }

    pub(super) fn surface_at(&mut self, target_ns: u64) -> Result<(i64, VideoToolboxFrame), String> {
        let target = i64::try_from(target_ns).map_err(|_| "Video timestamp exceeds supported range")?;
        let mut surface = std::ptr::null_mut();
        let mut color = SurfaceColor::default();
        let mut pts = 0;
        let mut error = [0; 512];
        let ok = unsafe {
            oq_ios_video_surface(self.handle.as_ptr(), target, &mut surface, &mut color,
                &mut pts, error.as_mut_ptr(), error.len())
        };
        if !ok {
            return Err(error_message(&error));
        }
        let surface = NonNull::new(surface).ok_or("VideoToolbox did not return a decoder surface")?;
        // A successful call transfers one retained reference to this owner.
        let frame = unsafe { VideoToolboxFrame::from_retained(surface, color.into_color(self.info.hdr_transfer))? };
        Ok((pts, frame))
    }

    pub(super) fn frame_at(&mut self, target_ns: u64) -> Result<VideoFrame, String> {
        let target =
            i64::try_from(target_ns).map_err(|_| "Video timestamp exceeds supported range")?;
        let mut rgba = vec![0; self.info.width as usize * self.info.height as usize * 4];
        let mut pts = 0;
        let mut error = [0; 512];
        // The frame buffer is caller-owned and sized from the decoder's validated metadata.
        let ok = unsafe {
            oq_ios_video_frame(
                self.handle.as_ptr(),
                target,
                rgba.as_mut_ptr(),
                rgba.len(),
                &mut pts,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if ok {
            Ok(VideoFrame { pts_ns: pts, rgba })
        } else {
            Err(error_message(&error))
        }
    }
    pub(super) fn next_frame(&mut self, pixels: bool) -> Result<Option<VideoFrame>, String> {
        let size = if pixels { self.info.width as usize * self.info.height as usize * 4 } else { 0 };
        let mut rgba = vec![0; size];
        let output = if pixels { rgba.as_mut_ptr() } else { std::ptr::null_mut() };
        let mut pts_ns = 0;
        let mut error = [0; 512];
        let result = unsafe {
            oq_ios_video_next_frame(
                self.handle.as_ptr(), output, rgba.len(), &mut pts_ns,
                error.as_mut_ptr(), error.len(),
            )
        };
        match result {
            0 => Ok(None),
            1 => Ok(Some(VideoFrame { pts_ns, rgba })),
            _ => Err(error_message(&error)),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // The decoder exclusively owns this retained Objective-C object.
        unsafe { oq_ios_video_close(self.handle.as_ptr()) };
    }
}

unsafe extern "C" {
    fn oq_ios_writer_open(
        path: *const c_char,
        width: u32,
        height: u32,
        numerator: i32,
        denominator: i32,
        bitrate: u32,
        profile: i32,
        error: *mut c_char,
        size: usize,
    ) -> *mut c_void;
    fn oq_ios_writer_frame(
        handle: *mut c_void,
        rgba: *const u8,
        frame: i64,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn oq_ios_writer_finish(
        handle: *mut c_void,
        frames: i64,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn oq_ios_writer_close(handle: *mut c_void);
}

pub(crate) struct Encoder {
    handle: NonNull<c_void>,
    bytes: usize,
    fps: crate::document::Rational,
}

impl Encoder {
    pub(crate) fn open(
        path: &Path,
        width: u32,
        height: u32,
        fps: crate::document::Rational,
        bitrate: u64,
    ) -> Result<Self, String> {
        Self::open_with_color(path, width, height, fps, bitrate, crate::delivery::ExportColor::Sdr)
    }

    pub(crate) fn open_with_color(
        path: &Path,
        width: u32,
        height: u32,
        fps: crate::document::Rational,
        bitrate: u64,
        color: crate::delivery::ExportColor,
    ) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or("Invalid export size")?;
        let mut error = [0; 512];
        let profile = match color {
            crate::delivery::ExportColor::Sdr => 0,
            crate::delivery::ExportColor::Hdr10 => 1,
            crate::delivery::ExportColor::Hlg => 2,
        };
        let handle = unsafe {
            oq_ios_writer_open(
                path.as_ptr(),
                width,
                height,
                fps.numerator,
                fps.denominator,
                bitrate as u32,
                profile,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let handle = NonNull::new(handle).ok_or_else(|| error_message(&error))?;
        Ok(Self { handle, bytes, fps })
    }

    pub(crate) fn frame(&mut self, rgba: &mut [u8], frame: u64) -> Result<(), String> {
        self.frame_time(rgba, self.fps.frames_to_ns(frame)?)
    }

    pub(super) fn frame_time(&mut self, rgba: &mut [u8], time: u64) -> Result<(), String> {
        if rgba.len() != self.bytes {
            return Err("Unexpected export pixel buffer length".into());
        }
        let time = i64::try_from(time).map_err(|_| "Video timestamp overflow")?;
        let mut error = [0; 512];
        let success = unsafe {
            oq_ios_writer_frame(
                self.handle.as_ptr(),
                rgba.as_ptr(),
                time,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if success {
            Ok(())
        } else {
            Err(error_message(&error))
        }
    }

    pub(crate) fn finish(&mut self, frames: u64) -> Result<(), String> {
        self.finish_time(self.fps.frames_to_ns(frames)?)
    }

    pub(super) fn finish_time(&mut self, duration: u64) -> Result<(), String> {
        let duration = i64::try_from(duration).map_err(|_| "Video duration overflow")?;
        let mut error = [0; 512];
        let success = unsafe {
            oq_ios_writer_finish(
                self.handle.as_ptr(),
                duration,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if success {
            Ok(())
        } else {
            Err(error_message(&error))
        }
    }

}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            oq_ios_writer_close(self.handle.as_ptr());
        }
    }
}


#[cfg(all(test, feature = "ui-automation"))]
mod tests {
    use super::*;

    #[test]
    fn cold_seek_decodes_leading_pictures_of_an_open_hevc_gop() {
        let fixture = crate::media::test_fixture("hevc-open-gop.mp4");
        // The CRA at frame 12 precedes frames 9–11 in decode order, but
        // those leading pictures can reference the previous GOP.
        for frame in 9..12 {
            let pts = frame * 1_000_000_000 / 30;
            let mut decoder = Decoder::open_surface(&fixture, None).unwrap();
            assert_eq!(decoder.surface_at(pts).unwrap().0, pts as i64, "frame {frame}");
            assert!(unsafe { oq_ios_video_decoded_samples(decoder.handle.as_ptr()) } > 4);
        }
    }

    #[test]
    fn reordered_frames_are_presented_without_redecoding_the_gop() {
        let fixture = crate::media::test_fixture("source-time.mp4");
        let mut decoder = Decoder::open_surface(&fixture, None).unwrap();
        for pts in [0, 100_000_000, 200_000_000, 400_000_000, 500_000_000] {
            let (actual, _) = decoder.surface_at(pts).unwrap();
            assert_eq!(actual, pts as i64);
        }
        let submitted = unsafe { oq_ios_video_decoded_samples(decoder.handle.as_ptr()) };
        assert_eq!(submitted, 5, "the first five packets only need one decode each");

        // Reverse seeks and subsequent forward playback still select by PTS.
        for pts in [100_000_000, 400_000_000, 600_000_000] {
            assert_eq!(decoder.surface_at(pts).unwrap().0, pts as i64);
        }
    }
}
