use crate::document::{Rational, SAMPLE_RATE};
use std::{
    ffi::{c_char, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::NonNull,
};

type Open = unsafe extern "C" fn(
    *const c_char,
    u32,
    u32,
    u32,
    u32,
    bool,
    *mut c_char,
    usize,
) -> *mut c_void;
type Video = unsafe extern "C" fn(*mut c_void, *const u8, i64, *mut c_char, usize) -> bool;
type Audio = unsafe extern "C" fn(*mut c_void, *const i32, i64, u32, *mut c_char, usize) -> bool;
type Finish = unsafe extern "C" fn(*mut c_void, i64, *mut c_char, usize) -> bool;
type Close = unsafe extern "C" fn(*mut c_void);

struct Functions {
    open: Open,
    video: Video,
    audio: Audio,
    finish: Finish,
    close: Close,
    #[cfg(target_os = "android")]
    _library: libloading::Library,
}

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn oq_master_open(
        path: *const c_char,
        width: u32,
        height: u32,
        numerator: u32,
        denominator: u32,
        has_audio: bool,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    fn oq_master_video(
        state: *mut c_void,
        pixels: *const u8,
        frame: i64,
        error: *mut c_char,
        capacity: usize,
    ) -> bool;
    fn oq_master_audio(
        state: *mut c_void,
        samples: *const i32,
        position: i64,
        count: u32,
        error: *mut c_char,
        capacity: usize,
    ) -> bool;
    fn oq_master_finish(
        state: *mut c_void,
        frames: i64,
        error: *mut c_char,
        capacity: usize,
    ) -> bool;
    fn oq_master_close(state: *mut c_void);
}

impl Functions {
    fn load() -> Result<Self, String> {
        #[cfg(target_os = "ios")]
        return Ok(Self {
            open: oq_master_open,
            video: oq_master_video,
            audio: oq_master_audio,
            finish: oq_master_finish,
            close: oq_master_close,
        });
        #[cfg(target_os = "android")]
        unsafe {
            let library = libloading::Library::new("liboq_mobile_master.so")
                .map_err(|error| format!("ProRes encoder is unavailable: {error}"))?;
            let symbol_error = |error: libloading::Error| error.to_string();
            Ok(Self {
                open: *library
                    .get::<Open>(b"oq_master_open")
                    .map_err(symbol_error)?,
                video: *library
                    .get::<Video>(b"oq_master_video")
                    .map_err(symbol_error)?,
                audio: *library
                    .get::<Audio>(b"oq_master_audio")
                    .map_err(symbol_error)?,
                finish: *library
                    .get::<Finish>(b"oq_master_finish")
                    .map_err(symbol_error)?,
                close: *library
                    .get::<Close>(b"oq_master_close")
                    .map_err(symbol_error)?,
                _library: library,
            })
        }
    }
}

pub(super) struct Writer {
    handle: NonNull<c_void>,
    functions: Functions,
    audio_written: i64,
}

impl Writer {
    pub(super) fn open(
        path: &Path,
        width: u32,
        height: u32,
        fps: Rational,
        audio: bool,
    ) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let functions = Functions::load()?;
        let numerator = u32::try_from(fps.numerator).map_err(|_| "Invalid ProRes frame rate")?;
        let denominator =
            u32::try_from(fps.denominator).map_err(|_| "Invalid ProRes frame rate")?;
        let mut error = [0; 512];
        let handle = unsafe {
            (functions.open)(
                path.as_ptr(),
                width,
                height,
                numerator,
                denominator,
                audio,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let handle = NonNull::new(handle).ok_or_else(|| writer_error(&error))?;
        Ok(Self {
            functions,
            handle,
            audio_written: 0,
        })
    }

    pub(super) fn video(&mut self, rgba: &[u8], frame: u64) -> Result<(), String> {
        let frame =
            i64::try_from(frame).map_err(|_| "ProRes frame position exceeds the native range")?;
        self.call(|this, error, size| unsafe {
            (this.functions.video)(this.handle.as_ptr(), rgba.as_ptr(), frame, error, size)
        })
    }

    pub(super) fn audio(&mut self, stereo: &[[f32; 2]]) -> Result<(), String> {
        debug_assert_eq!(SAMPLE_RATE, 48_000);
        let mut samples = [[0i32; 2]; 1024];
        let current = samples
            .get_mut(..stereo.len())
            .ok_or("Invalid ProRes audio block size")?;
        for (sample, source) in current.iter_mut().zip(stereo) {
            *sample = source.map(|channel| (channel.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32);
        }
        self.call(|this, error, size| unsafe {
            (this.functions.audio)(
                this.handle.as_ptr(),
                current.as_ptr().cast(),
                this.audio_written,
                current.len() as u32,
                error,
                size,
            )
        })?;
        self.audio_written += current.len() as i64;
        Ok(())
    }

    pub(super) fn finish(&mut self, frames: u64) -> Result<(), String> {
        let frames =
            i64::try_from(frames).map_err(|_| "ProRes duration exceeds the native range")?;
        self.call(|this, error, size| unsafe {
            (this.functions.finish)(this.handle.as_ptr(), frames, error, size)
        })
    }

    fn call(&self, invoke: impl FnOnce(&Self, *mut c_char, usize) -> bool) -> Result<(), String> {
        let mut error = [0; 512];
        invoke(self, error.as_mut_ptr(), error.len())
            .then_some(())
            .ok_or_else(|| writer_error(&error))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            (self.functions.close)(self.handle.as_ptr());
        }
    }
}

fn writer_error(error: &[c_char]) -> String {
    let text = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    if text.is_empty() {
        "ProRes encoder failed".into()
    } else {
        text.into_owned()
    }
}
