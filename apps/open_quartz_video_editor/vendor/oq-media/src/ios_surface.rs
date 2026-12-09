use crate::{ColorInfo, PixelFormat};
use std::{ffi::c_void, ptr::NonNull};

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
    fn CVPixelBufferGetDataSize(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetIOSurface(buffer: *mut c_void) -> *mut c_void;
}
#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceGetAllocSize(surface: *mut c_void) -> usize;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(value: *const c_void) -> *const c_void;
    fn CFRelease(value: *const c_void);
}

/// Owns an immutable VideoToolbox decoder surface without locking its pixels.
pub struct VideoToolboxFrame {
    buffer: NonNull<c_void>,
    format: PixelFormat,
    color: ColorInfo,
}

// CoreVideo references can be retained across threads. The decoded pixels
// cannot be mutated through this wrapper.
unsafe impl Send for VideoToolboxFrame {}

impl VideoToolboxFrame {
    /// # Safety
    /// `buffer` must be a valid decoded CVPixelBuffer with one owned retain.
    /// This method consumes that retain even if the surface is unsupported.
    pub unsafe fn from_retained(
        buffer: NonNull<c_void>,
        mut color: ColorInfo,
    ) -> Result<Self, String> {
        let pixel_format = unsafe { CVPixelBufferGetPixelFormatType(buffer.as_ptr()) };
        let (format, full_range) = match &pixel_format.to_be_bytes() {
            b"420v" => (PixelFormat::Nv12, false),
            b"420f" => (PixelFormat::Nv12, true),
            b"x420" => (PixelFormat::P010, false),
            b"xf20" => (PixelFormat::P010, true),
            b"BGRA" => (PixelFormat::Bgra8, true),
            _ => {
                unsafe { CFRelease(buffer.as_ptr()) };
                return Err(format!("Unsupported VideoToolbox surface {pixel_format:#x}"));
            }
        };
        color.full_range = full_range;
        Ok(Self { buffer, format, color })
    }

    pub fn try_clone(&self) -> Result<Self, String> {
        unsafe { CFRetain(self.buffer.as_ptr()) };
        Ok(Self { buffer: self.buffer, format: self.format, color: self.color })
    }

    pub fn width(&self) -> u32 {
        unsafe { CVPixelBufferGetWidth(self.buffer.as_ptr()) as u32 }
    }

    pub fn height(&self) -> u32 {
        unsafe { CVPixelBufferGetHeight(self.buffer.as_ptr()) as u32 }
    }

    pub fn format(&self) -> PixelFormat { self.format }

    pub fn color(&self) -> ColorInfo { self.color }

    pub fn pixel_buffer(&self) -> *mut c_void { self.buffer.as_ptr() }

    pub fn allocation_size(&self) -> u64 {
        unsafe {
            let surface = CVPixelBufferGetIOSurface(self.buffer.as_ptr());
            if surface.is_null() {
                CVPixelBufferGetDataSize(self.buffer.as_ptr()) as u64
            } else {
                IOSurfaceGetAllocSize(surface) as u64
            }
        }
    }
}

impl Drop for VideoToolboxFrame {
    fn drop(&mut self) {
        unsafe { CFRelease(self.buffer.as_ptr()) };
    }
}
