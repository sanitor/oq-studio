use super::{display_parameters, Blit, Gpu, StableFrame, NATIVE_HDR, SDR_FALLBACK, WAITING};
use crate::mobile_video::{load_class, with_jni};
use jni::objects::JValue;
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use std::{
    ffi::c_void,
    ptr::NonNull,
    time::{Duration, Instant},
};
use wgpu::{SurfaceColorSpace, TextureFormat};

const CLASS: &str = "org.openquartz.studio.StudioHdrWindow";

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(
        env: *mut jni::sys::JNIEnv,
        surface: jni::sys::jobject,
    ) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
    fn ANativeWindow_getWidth(window: *mut c_void) -> i32;
    fn ANativeWindow_getHeight(window: *mut c_void) -> i32;
}

struct WindowHandle(NonNull<c_void>);

impl WindowHandle {
    fn query() -> Result<Option<Self>, String> {
        with_jni(|env, activity| {
            let class = load_class(env, activity, CLASS)?;
            let surface = env
                .call_static_method(class, "surface", "()Landroid/view/Surface;", &[])?
                .l()?;
            if surface.is_null() {
                return Ok(None);
            }
            // The Android API takes a reference that outlives the JNI local frame.
            let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
            Ok(NonNull::new(window).map(Self))
        })
    }

    fn extent(&self) -> (u32, u32) {
        let width = unsafe { ANativeWindow_getWidth(self.0.as_ptr()) };
        let height = unsafe { ANativeWindow_getHeight(self.0.as_ptr()) };
        (width.max(0) as u32, height.max(0) as u32)
    }
}

impl Drop for WindowHandle {
    fn drop(&mut self) {
        unsafe {
            ANativeWindow_release(self.0.as_ptr());
        }
    }
}

pub(super) fn set_visible(visible: bool) -> Result<(), String> {
    with_jni(|env, activity| {
        let class = load_class(env, activity, CLASS)?;
        env.call_static_method(
            class,
            "setVisible",
            "(Landroid/app/Activity;Z)V",
            &[JValue::Object(activity), JValue::Bool(u8::from(visible))],
        )?;
        Ok(())
    })
}

fn panel_headroom() -> Option<f32> {
    with_jni(|env, activity| {
        let class = load_class(env, activity, CLASS)?;
        env.call_static_method(class, "headroom", "()F", &[])?.f()
    })
    .ok()
    .filter(|room| *room > 1.01)
}

pub(super) struct Review {
    display: Option<NativeDisplay>,
    frame: Option<StableFrame>,
    next_surface_check: Instant,
    opened: Instant,
    dirty: bool,
}

struct NativeDisplay {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    blit: Blit,
    window: WindowHandle,
    needs_configure: bool,
}

impl Review {
    pub(super) fn new() -> Self {
        Self {
            display: None,
            frame: None,
            next_surface_check: Instant::now(),
            opened: Instant::now(),
            dirty: true,
        }
    }

    pub(super) fn set_frame(&mut self, frame: Option<StableFrame>) {
        self.frame = frame;
        self.dirty = true;
    }

    pub(super) fn tick(&mut self, gpu: &Gpu) -> Result<&'static str, String> {
        let now = Instant::now();
        if now >= self.next_surface_check {
            let handle = WindowHandle::query()?;
            self.next_surface_check = now
                + if handle.is_some() {
                    Duration::from_millis(500)
                } else {
                    Duration::from_millis(30)
                };
            let previous = self.display.as_ref().map(|display| display.window.0);
            if previous != handle.as_ref().map(|window| window.0) {
                self.display = handle
                    .map(|window| NativeDisplay::new(gpu, window))
                    .transpose()?;
                self.dirty = true;
            }
        }
        let Some(display) = &mut self.display else {
            return if now.duration_since(self.opened) < Duration::from_secs(5) {
                Ok(WAITING)
            } else {
                Err("Android did not publish a monitor surface".into())
            };
        };
        let params = display_parameters(
            display.config.color_space == SurfaceColorSpace::ExtendedSrgbLinear,
            panel_headroom(),
            1.0,
            display.config.format.is_srgb(),
        );
        if self.dirty {
            self.dirty = !display.draw(gpu, self.frame.as_ref(), params)?;
        }
        Ok(if self.frame.is_none() || self.dirty {
            WAITING
        } else if params[2] > 0.0 {
            NATIVE_HDR
        } else {
            SDR_FALLBACK
        })
    }
}

impl NativeDisplay {
    fn new(gpu: &Gpu, window: WindowHandle) -> Result<Self, String> {
        // The native window reference remains alive until after Surface drops.
        let surface = unsafe {
            gpu.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(
                        RawDisplayHandle::Android(AndroidDisplayHandle::new()),
                    ),
                    raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(
                        window.0,
                    )),
                })
        }
        .map_err(|error| error.to_string())?;
        let (width, height) = window.extent();
        let mut config = surface
            .get_default_config(&gpu.adapter, width.max(1), height.max(1))
            .ok_or("Android monitor surface cannot use the editor's GPU")?;
        let spaces = surface.get_capabilities(&gpu.adapter).format_capabilities;
        if panel_headroom().is_some()
            && spaces.iter().any(|entry| {
                entry.format == TextureFormat::Rgba16Float
                    && entry
                        .color_spaces
                        .contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
            })
        {
            config.format = TextureFormat::Rgba16Float;
            config.color_space = SurfaceColorSpace::ExtendedSrgbLinear;
        }
        let blit = Blit::new(gpu, config.format);
        Ok(Self {
            surface,
            config,
            blit,
            window,
            needs_configure: true,
        })
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        frame: Option<&StableFrame>,
        params: [f32; 4],
    ) -> Result<bool, String> {
        let (width, height) = self.window.extent();
        if width == 0 || height == 0 {
            return Ok(false);
        }
        if self.needs_configure || (width, height) != (self.config.width, self.config.height) {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&gpu.device, &self.config);
            self.needs_configure = false;
        }
        use wgpu::CurrentSurfaceTexture as Frame;
        let output = match self.surface.get_current_texture() {
            Frame::Success(output) => output,
            Frame::Suboptimal(output) => {
                self.needs_configure = true;
                output
            }
            Frame::Outdated | Frame::Lost => {
                self.needs_configure = true;
                return Ok(false);
            }
            Frame::Timeout | Frame::Occluded => return Ok(false),
            Frame::Validation => return Err("Android monitor surface rejected the frame".into()),
        };
        self.blit.draw(
            gpu,
            frame.map(|frame| frame.output().texture.as_ref()),
            &output.texture,
            params,
        );
        gpu.queue.present(output);
        Ok(true)
    }
}
