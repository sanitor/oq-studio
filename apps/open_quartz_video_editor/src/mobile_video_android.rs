use super::{VideoFrame, VideoInfo};
use jni::{
    errors::{Error, Result},
    objects::{GlobalRef, JByteArray, JObject, JString, JValue},
    JNIEnv,
};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

static ACTIVITY: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "android-app")]
pub(crate) fn initialize_android() {
    ACTIVITY.store(true, Ordering::Release);
}

fn with_jni<T>(
    run: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> Result<T>,
) -> std::result::Result<T, String> {
    if !ACTIVITY.load(Ordering::Acquire) {
        return Err("Hardware MediaCodec requires an Android application Activity".into());
    }
    let result = robius_android_env::with_activity(|env, activity| {
        let result = env.with_local_frame(24, |env| {
            let activity = env.new_local_ref(activity)?;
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

pub(super) struct Decoder {
    pub(super) info: VideoInfo,
    instance: GlobalRef,
}

impl Decoder {
    pub(super) fn open(path: &Path) -> std::result::Result<Self, String> {
        let path = path.to_str().ok_or("Invalid Android video path")?;
        with_jni(|env, activity| {
            let loader = env
                .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                .l()?;
            let name = env.new_string("org.openquartz.studio.HardwareVideoDecoder")?;
            let class = env
                .call_method(
                    loader,
                    "loadClass",
                    "(Ljava/lang/String;)Ljava/lang/Class;",
                    &[JValue::Object(&name)],
                )?
                .l()?;
            let path = env.new_string(path)?;
            let object = env.new_object(
                jni::objects::JClass::from(class),
                "(Ljava/lang/String;)V",
                &[JValue::Object(&path)],
            )?;
            let instance = env.new_global_ref(&object)?;
            let width = env.get_field(&object, "width", "I")?.i()? as u32;
            let height = env.get_field(&object, "height", "I")?.i()? as u32;
            let duration = env.get_field(&object, "durationUs", "J")?.j()?;
            let duration_ns = duration
                .checked_mul(1000)
                .ok_or(Error::NullPtr("video duration exceeds nanosecond range"))?;
            Ok(Self {
                instance,
                info: VideoInfo {
                    width,
                    height,
                    duration_ns,
                },
            })
        })
    }

    pub(super) fn frame_at(&mut self, target_ns: u64) -> std::result::Result<VideoFrame, String> {
        let target_us = i64::try_from(target_ns / 1000)
            .map_err(|_| "Video timestamp exceeds supported range")?;
        with_jni(|env, _| {
            let frame = env
                .call_method(
                    self.instance.as_obj(),
                    "frameAt",
                    "(J)Lorg/openquartz/studio/HardwareVideoDecoder$Frame;",
                    &[JValue::Long(target_us)],
                )?
                .l()?;
            let pts_us = env.get_field(&frame, "ptsUs", "J")?.j()?;
            let pts_ns = pts_us
                .checked_mul(1000)
                .ok_or(Error::NullPtr("video timestamp exceeds nanosecond range"))?;
            let pixels = env.get_field(&frame, "rgba", "[B")?.l()?;
            let rgba = env.convert_byte_array(JByteArray::from(pixels))?;
            Ok(VideoFrame { pts_ns, rgba })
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
