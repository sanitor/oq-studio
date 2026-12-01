use super::{VideoFrame, VideoInfo};
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

#[repr(C)]
struct Info {
    width: u32,
    height: u32,
    duration_ns: i64,
}

#[link(name = "oq_ios_hardware_video", kind = "static")]
#[link(name = "Foundation", kind = "framework")]
#[link(name = "AVFoundation", kind = "framework")]
#[link(name = "CoreMedia", kind = "framework")]
#[link(name = "CoreVideo", kind = "framework")]
#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn oq_ios_video_open(
        path: *const c_char,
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
    fn oq_ios_video_close(handle: *mut c_void);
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
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut error = [0; 512];
        let mut info = Info {
            width: 0,
            height: 0,
            duration_ns: 0,
        };
        // The bridge returns an owned handle and fills the metadata on success.
        let handle =
            unsafe { oq_ios_video_open(path.as_ptr(), &mut info, error.as_mut_ptr(), error.len()) };
        let handle = NonNull::new(handle).ok_or_else(|| error_message(&error))?;
        Ok(Self {
            handle,
            info: VideoInfo {
                width: info.width,
                height: info.height,
                duration_ns: info.duration_ns,
            },
        })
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
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // The decoder exclusively owns this retained Objective-C object.
        unsafe { oq_ios_video_close(self.handle.as_ptr()) };
    }
}
