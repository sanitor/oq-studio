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
    slint::android::init(app).expect("Studio could not initialize the Android window");
    mobile_video::initialize_android();
    main().expect("Studio Android session failed");
}
