fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        build_android_video_surface();
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        let source = "platform/ios/hardware_video.m";
        println!("cargo:rerun-if-changed={source}");
        println!("cargo:rerun-if-changed=platform/ios/media_asset.h");
        let titles = "platform/ios/title_raster.m";
        println!("cargo:rerun-if-changed={titles}");
        println!("cargo:rustc-link-lib=framework=CoreText");
        let encoder = "platform/ios/video_encoder.m";
        println!("cargo:rerun-if-changed={encoder}");
        let audio = "platform/ios/audio_decoder.m";
        println!("cargo:rerun-if-changed={audio}");
        let audio_encoder = "platform/ios/audio_encoder.m";
        println!("cargo:rerun-if-changed={audio_encoder}");
        let review = "platform/ios/review_orientation.m";
        println!("cargo:rerun-if-changed={review}");
        let mut bridge = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_UI_AUTOMATION").is_some() {
            bridge.define("OQ_UI_AUTOMATION", None);
        }
        bridge
            .file(source)
            .file(audio_encoder)
            .file(audio)
            .file(encoder)
            .file(titles)
            .file(review)
            .flag("-fobjc-arc")
            .flag("-Wno-deprecated-declarations")
            .compile("oq_ios_hardware_video");
    }
    let code_editor_ui = if matches!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("android" | "ios")) {
        "ui/mobile".into()
    } else {
        std::env::var_os("DEP_SLINT_CODE_EDITOR_UI_DIR").expect("Slint source directory")
    };
    let config = slint_build::CompilerConfiguration::new()
        .with_include_paths(vec![code_editor_ui.into()])
        .with_debug_info(std::env::var_os("CARGO_FEATURE_UI_AUTOMATION").is_some());
    slint_build::compile_with_config("ui/editor.slint", config)
        .expect("cannot compile OpenQuartz video editor UI");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        embed_windows_icon();
    }
}

fn build_android_video_surface() {
    use std::{env, fs, path::PathBuf, process::Command};
    const DIRECTORY: &str = "platform/android";
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_HOME");
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_ROOT");
    let ndk = env::var_os("ANDROID_NDK_HOME").or_else(|| env::var_os("ANDROID_NDK_ROOT"))
        .map(PathBuf::from).expect("Android NDK is required to compile video shaders");
    let tools = ndk.join("shader-tools");
    let executable = if cfg!(windows) { "glslc.exe" } else { "glslc" };
    let compiler = fs::read_dir(&tools).expect("Android NDK shader tools")
        .filter_map(Result::ok).map(|entry| entry.path().join(executable))
        .find(|path| path.is_file()).expect("glslc is missing from the Android NDK");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut header = String::new();
    for (stage, name) in [("vert", "video_vertex"), ("frag", "video_fragment")] {
        let source = format!("{DIRECTORY}/video_surface.{stage}");
        println!("cargo:rerun-if-changed={source}");
        let output = out.join(format!("{name}.spv"));
        let status = Command::new(&compiler).args(["--target-env=vulkan1.1", "-O", &source, "-o"])
            .arg(&output).status().expect("Run Android shader compiler");
        assert!(status.success(), "Cannot compile {source}");
        let bytes = fs::read(output).expect("Read compiled Android shader");
        header.push_str(&format!("static const uint32_t {name}[] = {{\n"));
        for word in bytes.chunks_exact(4) {
            header.push_str(&format!("0x{:08x},\n", u32::from_le_bytes(word.try_into().unwrap())));
        }
        header.push_str("};\n");
    }
    fs::write(out.join("video_surface_shaders.h"), header).expect("Write Android shader header");
    let source = format!("{DIRECTORY}/video_surface.c");
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rustc-link-search=native={}", out.display());
    cc::Build::new().cargo_metadata(false).include(out).define("VK_USE_PLATFORM_ANDROID_KHR", None)
        .file(source).compile("oq_android_video_surface");
}

#[cfg(windows)]
fn embed_windows_icon() {
    use std::{path::PathBuf, process::Command};

    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let sdk = find_msvc_tools::find_windows_sdk(std::env::consts::ARCH)
        .expect("cannot find the Windows SDK for the Studio icon");
    let compiler = sdk.path().map(|dir| dir.join("rc.exe")).find(|path| path.is_file())
        .expect("cannot find rc.exe in the Windows SDK");
    let resource = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"))
        .join("studio-icon.res");
    let status = Command::new(compiler)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("assets/icon.rc")
        .status()
        .expect("cannot start the Windows resource compiler");
    assert!(status.success(), "cannot compile the Studio icon resource");
    println!("cargo:rustc-link-arg-bin=open_quartz_video_editor={}", resource.display());
}
