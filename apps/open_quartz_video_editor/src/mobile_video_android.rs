use super::{VideoFrame, VideoInfo};
use crate::document::Rational;
use jni::{
    errors::{Error, Result},
    objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue},
    JNIEnv,
};
use std::{
    path::Path,
    sync::Mutex,
};

static ACTIVITY: Mutex<Option<GlobalRef>> = Mutex::new(None);

#[cfg(feature = "android-app")]
pub(crate) struct ActivityRegistration;

#[cfg(feature = "android-app")]
pub(crate) fn initialize_android(app: &slint::android::AndroidApp) -> std::result::Result<ActivityRegistration, String> {
    let reference = robius_android_env::with_activity(|env, _application| {
        // android-activity 0.6 publishes an Application to ndk-context.
        // Hold our own reference to the actual Activity for window operations.
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        env.new_global_ref(&activity)
    }).map_err(|error| error.to_string())?.map_err(|error| error.to_string())?;
    *ACTIVITY.lock().unwrap() = Some(reference);
    Ok(ActivityRegistration)
}

#[cfg(feature = "android-app")]
impl Drop for ActivityRegistration {
    fn drop(&mut self) {
        ACTIVITY.lock().unwrap().take();
    }
}

pub(crate) fn with_jni<T>(
    run: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> Result<T>,
) -> std::result::Result<T, String> {
    let activity = ACTIVITY.lock().unwrap().clone()
        .ok_or("This operation requires the Studio Android Activity")?;
    let result = robius_android_env::with_activity(|env, _application| {
        let result = env.with_local_frame(24, |env| {
            let activity = env.new_local_ref(activity.as_obj())?;
            run(env, &activity)
        });
        match result {
            Err(Error::JavaException) => {
                let message = (|| -> Result<String> {
                    let exception = env.exception_occurred()?;
                    env.exception_clear()?;
                    let text = env
                        .call_method(exception, "toString", "()Ljava/lang/String;", &[])?
                        .l()?;
                    Ok(env.get_string(&JString::from(text))?.into())
                })();
                let _ = env.exception_clear();
                Err(message.unwrap_or_else(|_| "Hardware MediaCodec failed".into()))
            }
            other => other.map_err(|error| error.to_string()),
        }
    });
    result.map_err(|error| error.to_string())?
}

#[cfg(all(feature = "android-app", feature = "ui-automation"))]
fn automation_flag(env: &mut JNIEnv<'_>, activity: &JObject<'_>, name: &str) -> Result<bool> {
    let intent = env.call_method(activity, "getIntent", "()Landroid/content/Intent;", &[])?.l()?;
    let extra = env.new_string(name)?;
    env.call_method(intent, "getBooleanExtra", "(Ljava/lang/String;Z)Z",
        &[JValue::Object(extra.as_ref()), JValue::Bool(0)])?.z()
}

#[cfg(all(feature = "android-app", feature = "ui-automation"))]
pub(crate) fn apply_android_test_orientation() -> std::result::Result<(), String> {
    with_jni(|env, activity| {
        if automation_flag(env, activity, "studio_test_portrait")? {
            env.call_method(activity, "setRequestedOrientation", "(I)V", &[JValue::Int(1)])?;
        }
        Ok(())
    })
}

#[cfg(all(feature = "android-app", feature = "ui-automation"))]
pub(crate) fn force_test_compact_workspace() -> std::result::Result<bool, String> {
    with_jni(|env, activity| automation_flag(env, activity, "studio_test_compact_workspace"))
}

pub(crate) fn review_orientation(
    active: bool, landscape: bool, previous: &std::cell::Cell<Option<i32>>,
) -> std::result::Result<(), String> {
    with_jni(|env, activity| {
        if active {
            if previous.get().is_some() {
                return Ok(());
            }
            let resolver = env.call_method(activity, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()?;
            let setting = env.new_string("accelerometer_rotation")?;
            let auto_rotate = env.call_static_method("android/provider/Settings$System", "getInt",
                "(Landroid/content/ContentResolver;Ljava/lang/String;I)I",
                &[JValue::Object(&resolver), JValue::Object(setting.as_ref()), JValue::Int(0)])?.i()? != 0;
            #[cfg(all(feature = "android-app", feature = "ui-automation"))]
            let auto_rotate = auto_rotate || automation_flag(env, activity, "studio_test_portrait")?;
            if auto_rotate {
                let original = env.call_method(activity, "getRequestedOrientation", "()I", &[])?.i()?;
                let sensor_orientation = if landscape { 6 } else { 7 };
                env.call_method(activity, "setRequestedOrientation", "(I)V", &[JValue::Int(sensor_orientation)])?;
                previous.set(Some(original));
            }
        } else if let Some(original) = previous.get() {
            env.call_method(activity, "setRequestedOrientation", "(I)V", &[JValue::Int(original)])?;
            previous.set(None);
        }
        Ok(())
    })
}

pub(crate) fn load_class<'local>(
    env: &mut JNIEnv<'local>,
    activity: &JObject<'local>,
    name: &str,
) -> Result<JClass<'local>> {
    let loader = env
        .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
        .l()?;
    let name = env.new_string(name)?;
    let class = env
        .call_method(
            loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )?
        .l()?;
    Ok(JClass::from(class))
}

pub(crate) fn supports_x4_native_decode(path: &Path, fingerprint: &str) -> bool {
    static SUPPORTED: std::sync::LazyLock<Mutex<std::collections::BTreeMap<String, bool>>> =
        std::sync::LazyLock::new(Default::default);
    if let Some(supported) = SUPPORTED.lock().unwrap().get(fingerprint).copied() {
        return supported;
    }
    // Some codecs report the dimensions as supported but reject the actual
    // track format or cannot start both hardware sessions simultaneously.
    let probe = Decoder::open_track(path, Some(1))
        .and_then(|front| Decoder::open_track(path, Some(2)).map(|rear| (front, rear)));
    let supported = match probe {
        Ok(_) => true,
        Err(error) if error.contains("No hardware MediaCodec accepted this video") => false,
        // A temporary Activity or storage error should not permanently disable decoding.
        Err(_) => return true,
    };
    SUPPORTED.lock().unwrap().insert(fingerprint.to_owned(), supported);
    supported
}

pub(super) struct Decoder {
    pub(super) info: VideoInfo,
    instance: GlobalRef,
    surface: Option<crate::android_video_surface::SurfaceReader>,
}

impl Decoder {
    pub(super) fn open(path: &Path) -> std::result::Result<Self, String> {
        Self::open_track(path, None)
    }

    pub(super) fn open_track(path: &Path, track_id: Option<u32>) -> std::result::Result<Self, String> {
        Self::open_output(path, track_id, false)
    }

    pub(super) fn open_output(path: &Path, track_id: Option<u32>, gpu: bool) -> std::result::Result<Self, String> {
        let ordinal = match track_id {
            Some(track_id) => crate::panorama_container::video_tracks(path).map_err(|error| error.to_string())?
                .iter().position(|track| track.id == track_id)
                .and_then(|index| i32::try_from(index).ok()).ok_or("Missing Android camera video track")?,
            None => -1,
        };
        let path = path.to_str().ok_or("Invalid Android video path")?;
        with_jni(|env, activity| {
            let class = load_class(env, activity, "org.openquartz.studio.HardwareVideoDecoder")?;
            let path = env.new_string(path)?;
            let surface = if gpu {
                let size = env.call_static_method(&class, "videoSize", "(Ljava/lang/String;I)[I",
                    &[JValue::Object(&path), JValue::Int(ordinal)])?.l()?;
                let mut extent = [0; 2];
                env.get_int_array_region(&jni::objects::JIntArray::from(size), 0, &mut extent)?;
                match crate::android_video_surface::SurfaceReader::new(extent[0], extent[1]) {
                    Ok(surface) => Some(surface),
                    Err(error) => return Ok(Err(error)),
                }
            } else { None };
            let java_surface = match &surface {
                Some(reader) => match reader.surface(env) {
                    Ok(surface) => surface,
                    Err(error) => return Ok(Err(error)),
                },
                None => JObject::null(),
            };
            let object = env.new_object(class, "(Ljava/lang/String;ILandroid/view/Surface;)V",
                &[JValue::Object(&path), JValue::Int(ordinal), JValue::Object(&java_surface)])?;
            let instance = env.new_global_ref(&object)?;
            let width = env.get_field(&object, "width", "I")?.i()? as u32;
            let height = env.get_field(&object, "height", "I")?.i()? as u32;
            let duration = env.get_field(&object, "durationUs", "J")?.j()?;
            let hdr_transfer = VideoInfo::hdr_from_code(env.get_field(&object, "hdrTransfer", "I")?.i()?);
            let duration_ns = duration
                .checked_mul(1000)
                .ok_or(Error::NullPtr("video duration exceeds nanosecond range"))?;
            Ok(Ok(Self {
                instance,
                surface,
                info: VideoInfo {
                    width,
                    height,
                    duration_ns,
                    hdr_transfer,
                },
            }))
        })?
    }

    pub(super) fn frame_at(&mut self, target_ns: u64) -> std::result::Result<VideoFrame, String> {
        let target_us = i64::try_from(target_ns / 1000)
            .map_err(|_| "Video timestamp exceeds supported range")?;
        self.decode(
            "frameAt",
            "(J)Lorg/openquartz/studio/HardwareVideoDecoder$Frame;",
            &[JValue::Long(target_us)],
        )?.ok_or_else(|| "Hardware codec produced no presentation frame".into())
    }

    pub(super) fn surface_at(&mut self, target_ns: u64, converter: &mut crate::android_video_surface::SurfaceConverter,
        last: Option<i64>,
    ) -> std::result::Result<(i64, Option<open_quartz::rendering::GpuOutputHandle>), String> {
        let target_us = i64::try_from(target_ns / 1000).map_err(|_| "Video timestamp exceeds supported range")?;
        let (pts, sequence, standard, full) = with_jni(|env, _| {
            let frame = env.call_method(self.instance.as_obj(), "frameAt",
                "(J)Lorg/openquartz/studio/HardwareVideoDecoder$Frame;", &[JValue::Long(target_us)])?.l()?;
            let pts = env.get_field(&frame, "ptsUs", "J")?.j()?.checked_mul(1000)
                .ok_or(Error::NullPtr("video timestamp exceeds nanosecond range"))?;
            let sequence = env.get_field(&frame, "surfaceSequence", "J")?.j()?;
            let standard = env.get_field(&frame, "standard", "I")?.i()?;
            let full = env.get_field(&frame, "full", "Z")?.z()?;
            Ok((pts, sequence, standard, full))
        })?;
        let image = self.surface.as_mut().ok_or("Missing MediaCodec image reader")?.image(sequence)?;
        if last == Some(pts) { return Ok((pts, None)); }
        converter.convert(image, standard, full).map(|output| (pts, Some(output)))
    }

    pub(super) fn next_frame(&mut self, pixels: bool) -> std::result::Result<Option<VideoFrame>, String> {
        self.decode(
            "nextFrame", "(Z)Lorg/openquartz/studio/HardwareVideoDecoder$Frame;", &[JValue::Bool(u8::from(pixels))]
        )
    }

    fn decode(&self, method: &str, signature: &str, args: &[JValue]) -> std::result::Result<Option<VideoFrame>, String> {
        with_jni(|env, _| {
            let frame = env.call_method(self.instance.as_obj(), method, signature, args)?.l()?;
            if frame.is_null() { return Ok(None); }
            let pts_us = env.get_field(&frame, "ptsUs", "J")?.j()?;
            let pts_ns = pts_us
                .checked_mul(1000)
                .ok_or(Error::NullPtr("video timestamp exceeds nanosecond range"))?;
            let pixels = env.get_field(&frame, "rgba", "[B")?.l()?;
            let rgba = if pixels.is_null() { Vec::new() } else { env.convert_byte_array(JByteArray::from(pixels))? };
            Ok(Some(VideoFrame { pts_ns, rgba }))
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = with_jni(|env, _| {
            env.call_method(self.instance.as_obj(), "close", "()V", &[])?;
            Ok(())
        });
    }
}

pub(crate) struct Encoder {
    instance: GlobalRef,
    fps: Rational,
}

impl Encoder {
    pub(crate) fn open(
        path: &Path,
        width: u32,
        height: u32,
        fps: Rational,
        bitrate: u64,
    ) -> std::result::Result<Self, String> {
        Self::open_with_color(path, width, height, fps, bitrate, crate::delivery::ExportColor::Sdr)
    }

    pub(crate) fn open_with_color(
        path: &Path,
        width: u32,
        height: u32,
        fps: Rational,
        bitrate: u64,
        color: crate::delivery::ExportColor,
    ) -> std::result::Result<Self, String> {
        let path = path.to_str().ok_or("Invalid Android output path")?;
        let rate = (f64::from(fps.numerator) / f64::from(fps.denominator)).ceil() as i32;
        let profile = match color {
            crate::delivery::ExportColor::Sdr => 0,
            crate::delivery::ExportColor::Hdr10 => 1,
            crate::delivery::ExportColor::Hlg => 2,
        };
        with_jni(|env, activity| {
            let class = load_class(env, activity, "org.openquartz.studio.HardwareVideoEncoder")?;
            let path = env.new_string(path)?;
            let object = env.new_object(
                class,
                "(Ljava/lang/String;IIIII)V",
                &[
                    JValue::Object(&path),
                    JValue::Int(width as i32),
                    JValue::Int(height as i32),
                    JValue::Int(rate),
                    JValue::Int(bitrate as i32),
                    JValue::Int(profile),
                ],
            )?;
            Ok(Self {
                instance: env.new_global_ref(&object)?,
                fps,
            })
        })
    }

    pub(crate) fn frame(&mut self, rgba: &mut [u8], frame: u64) -> std::result::Result<(), String> {
        self.frame_time(rgba, self.fps.frames_to_ns(frame)?)
    }

    pub(super) fn frame_time(&mut self, rgba: &mut [u8], time: u64) -> std::result::Result<(), String> {
        let time = i64::try_from(time / 1000)
            .map_err(|error| error.to_string())?;
        with_jni(|env, _| {
            // Java copies the pixels into codec-owned input synchronously and retains no reference.
            let pixels = unsafe { env.new_direct_byte_buffer(rgba.as_mut_ptr(), rgba.len())? };
            env.call_method(
                self.instance.as_obj(),
                "frame",
                "(Ljava/nio/ByteBuffer;J)V",
                &[JValue::Object(&pixels), JValue::Long(time)],
            )?;
            Ok(())
        })
    }

    pub(crate) fn finish(&mut self, frames: u64) -> std::result::Result<(), String> {
        self.finish_time(self.fps.frames_to_ns(frames)?)
    }

    pub(super) fn finish_time(&mut self, duration: u64) -> std::result::Result<(), String> {
        let end = i64::try_from(duration / 1000)
            .map_err(|error| error.to_string())?;
        with_jni(|env, _| {
            env.call_method(
                self.instance.as_obj(),
                "finish",
                "(J)V",
                &[JValue::Long(end)],
            )?;
            Ok(())
        })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = with_jni(|env, _| {
            env.call_method(self.instance.as_obj(), "close", "()V", &[])?;
            Ok(())
        });
    }
}
