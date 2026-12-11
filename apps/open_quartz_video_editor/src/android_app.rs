#![cfg(all(target_os = "android", feature = "android-app"))]

// Compile the same editor as a NativeActivity library on Android.
include!("main.rs");

#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    #[cfg(feature = "ui-automation")]
    {
        use slint::android::android_activity::WindowManagerFlags;
        app.set_window_flags(WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());
        std::env::set_var("SLINT_MCP_PORT", "49182");
    }
    let _activity = mobile_video::initialize_android(&app).expect("Studio could not register the Android Activity");
    #[cfg(feature = "ui-automation")]
    {
        mobile_video::apply_android_test_orientation().expect("Studio could not request the test orientation");
        let path = mobile_video::with_jni(|env, activity| {
            use jni::objects::{JString, JValue};
            let intent = env.call_method(activity, "getIntent", "()Landroid/content/Intent;", &[])?.l()?;
            let key = env.new_string("studio_test_parameter_presentation")?;
            let value = env.call_method(intent, "getStringExtra", "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(key.as_ref())])?.l()?;
            if value.is_null() {
                return Ok(None);
            }
            Ok(Some(String::from(env.get_string(&JString::from(value))?)))
        }).expect("Studio could not read the test presentation path");
        if let Some(path) = path {
            parameter_presentation::load_client_overrides(std::path::Path::new(&path))
                .expect("Studio could not load the test parameter presentation");
        }
    }
    slint::android::init(app).expect("Studio could not initialize the Android window");
    main().expect("Studio Android session failed");
}
