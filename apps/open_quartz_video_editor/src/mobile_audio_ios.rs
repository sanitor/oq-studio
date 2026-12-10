use super::{audio_probe, AudioProbe};
use std::{
    ffi::{c_char, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::NonNull,
};

#[repr(C)]
#[derive(Default)]
struct Info {
    video: bool,
    stream: i32,
    rate: u32,
    channels: u32,
    start_us: i64,
    duration_us: i64,
}

unsafe extern "C" {
    fn oq_ios_audio_probe(path: *const c_char, info: *mut Info);
    fn oq_ios_audio_open(
        path: *const c_char,
        stream: i32,
        start_us: i64,
        error: *mut c_char,
        size: usize,
    ) -> *mut c_void;
    fn oq_ios_audio_read(
        handle: *mut c_void,
        bytes: *mut u8,
        capacity: usize,
        pts_us: *mut i64,
        error: *mut c_char,
        size: usize,
    ) -> isize;
    fn oq_ios_audio_close(handle: *mut c_void);
}

pub(super) fn probe(path: &Path) -> Result<AudioProbe, String> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
    let mut info = Info::default();
    unsafe { oq_ios_audio_probe(path.as_ptr(), &mut info) };
    audio_probe(
        info.video,
        info.stream,
        info.rate,
        info.channels as u16,
        info.start_us,
        info.duration_us,
    )
}

pub(super) struct Decoder(NonNull<c_void>);

// This owner only calls AVAssetReader synchronously with exclusive access.
// Audio playback may move the owner to its worker thread.
unsafe impl Send for Decoder {}

impl Decoder {
    pub(super) fn open(path: &Path, stream: usize) -> Result<Self, String> {
        Self::open_from(path, stream, -1)
    }

    pub(super) fn open_from(path: &Path, stream: usize, start_us: i64) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let stream = i32::try_from(stream).map_err(|_| "Invalid iOS audio track")?;
        let mut error = [0; 512];
        let handle =
            unsafe { oq_ios_audio_open(path.as_ptr(), stream, start_us, error.as_mut_ptr(), error.len()) };
        NonNull::new(handle)
            .map(Self)
            .ok_or_else(|| error_text(&error))
    }

    pub(super) fn read(&mut self, pcm: &mut [u8]) -> Result<(usize, i64), String> {
        let mut error = [0; 512];
        let mut pts = 0;
        let length = unsafe {
            oq_ios_audio_read(
                self.0.as_ptr(),
                pcm.as_mut_ptr(),
                pcm.len(),
                &mut pts,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        usize::try_from(length)
            .map(|bytes| (bytes, pts))
            .map_err(|_| error_text(&error))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { oq_ios_audio_close(self.0.as_ptr()) };
    }
}

fn error_text(error: &[c_char; 512]) -> String {
    unsafe { CStr::from_ptr(error.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

unsafe extern "C" {
    fn oq_ios_encode_audio_open(
        path: *const c_char,
        error: *mut c_char,
        size: usize,
    ) -> *mut c_void;
    fn oq_ios_encode_audio_write(handle: *mut c_void, pcm: *const i16, frames: u32) -> i32;
    fn oq_ios_encode_audio_close(handle: *mut c_void) -> i32;
    fn oq_ios_mux_audio(
        video: *const c_char,
        audio: *const c_char,
        destination: *const c_char,
        end_us: i64,
        priming: *mut i32,
        error: *mut c_char,
        size: usize,
    ) -> bool;
}

pub(crate) struct Encoder(Option<NonNull<c_void>>);

impl Encoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let mut error = [0; 512];
        let handle =
            unsafe { oq_ios_encode_audio_open(path.as_ptr(), error.as_mut_ptr(), error.len()) };
        NonNull::new(handle)
            .map(|handle| Self(Some(handle)))
            .ok_or_else(|| error_text(&error))
    }

    pub(crate) fn write(&mut self, pcm: &mut [i16]) -> Result<(), String> {
        let frames = u32::try_from(pcm.len() / 2).map_err(|_| "AAC input block is too large")?;
        let handle = self.0.ok_or("AAC encoder is closed")?;
        let status = unsafe { oq_ios_encode_audio_write(handle.as_ptr(), pcm.as_ptr(), frames) };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("AAC encoding failed ({status})"))
        }
    }

    pub(crate) fn finish(mut self) -> Result<(), String> {
        let handle = self.0.take().ok_or("AAC encoder is closed")?;
        let status = unsafe { oq_ios_encode_audio_close(handle.as_ptr()) };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("Cannot finalize AAC ({status})"))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            unsafe { oq_ios_encode_audio_close(handle.as_ptr()) };
        }
    }
}

pub(crate) fn mux(
    video: &Path,
    audio: &Path,
    destination: &Path,
    end_us: i64,
) -> Result<i32, String> {
    let video = CString::new(video.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
    let audio = CString::new(audio.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
    let destination_c =
        CString::new(destination.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
    let mut error = [0; 512];
    let mut priming = 0;
    let success = unsafe {
        oq_ios_mux_audio(
            video.as_ptr(),
            audio.as_ptr(),
            destination_c.as_ptr(),
            end_us,
            &mut priming,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if success {
        Ok(priming)
    } else {
        Err(error_text(&error))
    }
}
