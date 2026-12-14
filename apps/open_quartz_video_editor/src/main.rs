mod animation_key;
mod batch_media;
mod controller;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod audio_mix;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod audio_delivery;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod audio_rate;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod audio_waveform;
#[cfg(any(test, target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod audio_output;
mod delivery;
mod document;
mod document_recovery;
mod file_lock;
mod media;
mod panorama_container;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile_dialog;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile_video;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile_audio;
mod preview;
#[cfg(target_os = "android")]
mod android_video_surface;
#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod proxy;
#[cfg(any(test, target_os = "macos", windows, target_os = "ios", target_os = "android"))]
mod proxy_cache;
mod title_raster;
mod clip_pipeline;
#[cfg(test)]
mod panorama;
mod panorama_calibration;
mod panorama_preview;
mod panorama_dji;
mod panorama_alignment;
mod panorama_attitude;
mod panorama_input;
mod panorama_media;
mod panorama_motion;
mod output_queue;
mod timeline_viewport;
mod color_scope;
mod color_lut;
mod person_matte;
mod hdr_monitor;
#[cfg(windows)]
mod windows_platform;
#[cfg(all(windows, feature = "ui-automation"))]
#[path = "../../open_quartz_slint/src/automation_input.rs"]
mod automation_input;
#[path = "../../open_quartz_slint/src/graph_view_model.rs"]
mod graph_view_model;
#[path = "../../open_quartz_slint/src/graph_clipboard.rs"]
mod graph_clipboard;
#[path = "../../open_quartz_slint/src/inspector_forms.rs"]
mod inspector_forms;
#[path = "../../open_quartz_slint/src/shader_catalog.rs"]
mod shader_catalog;
#[path = "../../open_quartz_slint/src/uniform_literals.rs"]
mod uniform_literals;
#[path = "../../open_quartz_slint/src/parameter_presentation.rs"]
mod parameter_presentation;
mod node_parameters;
#[path = "../../open_quartz_slint/src/corrector_editor.rs"]
mod corrector_editor;

use slint::ComponentHandle;
slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    media::configure_runtime()?;
    let mut args = std::env::args_os().skip(1);
    let mut project = None;
    let mut mobile_ui = false;
    while let Some(arg) = args.next() {
        if arg == "--project" {
            project = Some(std::path::PathBuf::from(
                args.next().ok_or("--project requires a file path")?,
            ));
        } else if arg == "--preview-insv" {
            let source = args.next().ok_or("--preview-insv requires an X4 INSV path")?;
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            {
                project = Some(panorama_preview::prepare(std::path::Path::new(&source))?);
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            return Err(format!("INSV preview is unavailable for {:?}", source).into());
        } else if arg == "--parameter-presentation" {
            let path = args.next().ok_or("--parameter-presentation requires a JSON file path")?;
            parameter_presentation::load_client_overrides(std::path::Path::new(&path))?;
        } else if arg == "--mobile-ui" {
            mobile_ui = true;
        } else if arg == "--help" {
            println!(
                "OpenQuartz Studio\nUsage: open_quartz_video_editor [--project FILE.oqvideo.json] [--mobile-ui] [--parameter-presentation FILE.json]"
            );
            return Ok(());
        } else {
            return Err(format!("Unknown option: {}", arg.to_string_lossy()).into());
        }
    }
    let controls_on_left = match std::env::var("OPEN_QUARTZ_WINDOW_CONTROLS") {
        Ok(position) if position == "left" => true,
        Ok(position) if position == "right" => false,
        Ok(position) if position == "platform" => cfg!(target_os = "macos"),
        Ok(position) => return Err(format!(
            "OPEN_QUARTZ_WINDOW_CONTROLS must be left, right, or platform (got {position:?})"
        ).into()),
        Err(std::env::VarError::NotPresent) => cfg!(target_os = "macos"),
        Err(error) => return Err(error.into()),
    };
    let (bridge, configuration, description) = preview::PreviewBridge::new()?;
    let backend = bridge.backend.clone();
    let hdr_monitor = hdr_monitor::Monitor::new(&configuration);
    #[cfg(windows)]
    let platform = windows_platform::WindowsPlatform::install(configuration, hdr_monitor.clone())?;
    #[cfg(not(any(windows, target_os = "android")))]
    slint::BackendSelector::new()
        .with_winit_custom_application_handler(hdr_monitor.clone())
        .require_wgpu_30(configuration)
        .select()?;
    #[cfg(target_os = "android")]
    slint::BackendSelector::new()
        .require_wgpu_30(configuration)
        .select()?;
    let window = EditorWindow::new()?;
    let mobile_platform = cfg!(any(target_os = "ios", target_os = "android"));
    #[cfg(all(target_os = "android", feature = "android-app", feature = "ui-automation"))]
    let mobile_ui = mobile_ui || mobile_video::force_test_compact_workspace()?;
    window.set_force_compact_workspace(mobile_ui);
    window.set_mobile_file_dialogs(mobile_platform);
    if mobile_ui && !mobile_platform {
        window.window().set_size(slint::LogicalSize::new(390.0, 760.0));
        let weak = window.as_weak();
        let edit_size = std::cell::Cell::new(None);
        window.on_review_fullscreen(move |active| {
            if let Some(window) = weak.upgrade() {
                if active {
                    let size = window.window().size();
                    edit_size.set(Some(size));
                    let landscape = window.get_project_data_width() > window.get_project_data_height();
                    if landscape != (size.width > size.height) {
                        window.window().set_size(slint::PhysicalSize::new(size.height, size.width));
                    }
                } else if let Some(size) = edit_size.take() {
                    window.window().set_size(size);
                }
            }
        });
    }
    #[cfg(target_os = "android")]
    {
        let weak = window.as_weak();
        let previous = std::cell::Cell::new(None);
        window.on_review_fullscreen(move |active| {
            if let Some(window) = weak.upgrade() {
                let landscape = window.get_project_data_width() > window.get_project_data_height();
                if let Err(error) = mobile_video::review_orientation(active, landscape, &previous) {
                    eprintln!("Changing Studio review orientation failed: {error}");
                }
            }
        });
    }
    #[cfg(target_os = "ios")]
    {
        let weak = window.as_weak();
        window.on_review_fullscreen(move |active| {
            let Some(window) = weak.upgrade() else { return; };
            let landscape = active && window.get_project_data_width() > window.get_project_data_height();
            apply_ios_orientation(window.window(), landscape);
        });
    }
    #[cfg(all(target_os = "ios", feature = "ui-automation"))]
    if std::env::var_os("OPEN_QUARTZ_UI_DEVICE_RUN").is_some() {
        window.set_expose_mobile_playback_metrics(true);
    }
    #[cfg(all(target_os = "android", feature = "ui-automation"))]
    window.set_expose_mobile_playback_metrics(true);
    window.set_window_controls_on_left(controls_on_left);
    window.set_mac_style_controls(cfg!(target_os = "macos"));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    slint_code_editor::install_editor!(window, CodeEditorBridge);
    let controller = controller::Controller::new(&window, bridge, backend.clone(), description, hdr_monitor);
    if let Some(path) = project {
        controller.borrow_mut().open_path(path);
    }
    let weak = std::rc::Rc::downgrade(&controller);
    window.window().on_close_requested(move || {
        if let Some(controller) = weak.upgrade() {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            let may_close = controller.borrow_mut().may_close();
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            let may_close = controller.borrow().may_close();
            if !may_close {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
        }
        slint::CloseRequestResponse::HideWindow
    });
    #[cfg(feature = "ui-automation")]
    if std::env::var_os("OPEN_QUARTZ_UI_CLOSE_STDIN").is_some() {
        #[cfg(windows)]
        automation_input::isolate_pointer(window.window());
        let weak = window.as_weak();
        std::thread::spawn(move || {
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "close" {
                let _ = weak.upgrade_in_event_loop(|window| {
                    window
                        .window()
                        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
                });
            }
        });
    }
    #[cfg(all(target_os = "ios", feature = "ui-automation"))]
    ios_ui_automation::start()?;
    let result = window.run();
    controller.borrow_mut().shutdown();
    drop(controller);
    drop(window);
    #[cfg(windows)]
    {
        // Slint and its custom window handler hold clones of the shared queue.
        // Destroy the Windows backend while we are outside TLS teardown.
        if let Err(error) = backend.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(5)),
        }) {
            eprintln!("Studio could not drain the GPU queue on exit: {error}");
        }
        drop(platform);
    }
    result.map_err(Into::into)
}

#[cfg(target_os = "ios")]
fn apply_ios_orientation(window: &slint::Window, landscape: bool) {
    use slint::winit_030::{
        winit::{
            platform::ios::{ValidOrientations, WindowExtIOS},
            raw_window_handle::{HasWindowHandle, RawWindowHandle},
        },
        WinitWindowAccessor,
    };
    extern "C" {
        fn oq_ios_supports_review_orientation(view: *mut std::ffi::c_void, landscape: bool) -> bool;
        fn oq_ios_request_review_orientation(view: *mut std::ffi::c_void, landscape: bool);
    }
    let _ = window.with_winit_window(|native| {
        if let Ok(handle) = native.window_handle() {
            if let RawWindowHandle::UiKit(handle) = handle.as_raw() {
                // The borrowed winit window keeps its UIKit view alive through the native request.
                let view = handle.ui_view.as_ptr();
                if unsafe { oq_ios_supports_review_orientation(view, landscape) } {
                    let valid = if landscape { ValidOrientations::Landscape } else { ValidOrientations::Portrait };
                    native.set_valid_orientations(valid);
                    unsafe { oq_ios_request_review_orientation(view, landscape) };
                }
            }
        }
    });
}

#[cfg(all(target_os = "ios", feature = "ui-automation"))]
mod ios_ui_automation;
