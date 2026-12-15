use ash::vk;
use jni::objects::JObject;
use open_quartz::rendering::{GpuBackend, GpuOutputHandle, TextureFormat};
use std::{
    ffi::{c_void, CStr},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
};
use wgpu::hal::api::Vulkan;

static ENABLED: AtomicBool = AtomicBool::new(false);

extern "system" {
    fn oq_video_get_instance_proc(
        instance: vk::Instance,
        name: *const std::ffi::c_char,
    ) -> vk::PFN_vkVoidFunction;
}

#[link(name = "oq_android_video_surface", kind = "static")]
#[link(name = "android")]
#[link(name = "mediandk")]
#[link(name = "vulkan")]
extern "C" {
    fn oq_video_android_api_level() -> i32;
    fn oq_video_create_reader(width: i32, height: i32, reader: *mut *mut c_void) -> i32;
    fn oq_video_reader_surface(
        env: *mut jni::sys::JNIEnv,
        reader: *mut c_void,
    ) -> jni::sys::jobject;
    fn oq_video_acquire_image(reader: *mut c_void, image: *mut *mut c_void) -> i32;
    fn AImage_delete(image: *mut c_void);
    fn AImageReader_delete(reader: *mut c_void);
    fn oq_video_record(
        image: *mut c_void,
        device: vk::Device,
        commands: vk::CommandBuffer,
        family: u32,
        target_image: vk::Image,
        view: vk::ImageView,
        width: u32,
        height: u32,
        target: vk::Format,
        standard: i32,
        full: i32,
        converter: *mut *mut c_void,
        frame: *mut *mut c_void,
    ) -> vk::Result;
    fn oq_video_release_converter(converter: *mut c_void);
    fn oq_video_release_frame(frame: *mut c_void);
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(crate) fn create_instance(
    descriptor: &wgpu::InstanceDescriptor,
) -> Result<wgpu::Instance, String> {
    // Both Skia's raw queue and wgpu resolve their dispatch from this loader.
    let entry = unsafe {
        ash::Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: oq_video_get_instance_proc,
        })
    };
    let api = unsafe { entry.try_enumerate_instance_version() }
        .map_err(|error| format!("Query Android Vulkan instance: {error}"))?
        .unwrap_or(vk::API_VERSION_1_0);
    let extensions = wgpu::hal::vulkan::Instance::desired_extensions(&entry, api, descriptor.flags)
        .map_err(|error| error.to_string())?;
    let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
    let application = vk::ApplicationInfo::default()
        .application_name(c"OpenQuartz Studio")
        .api_version(api);
    let info = vk::InstanceCreateInfo::default()
        .application_info(&application)
        .enabled_extension_names(&names);
    let instance = unsafe { entry.create_instance(&info, None) }
        .map_err(|error| format!("Create Android Vulkan instance: {error}"))?;
    let hal = unsafe {
        wgpu::hal::vulkan::Instance::from_raw(
            entry,
            instance.clone(),
            api,
            oq_video_android_api_level() as u32,
            None,
            extensions,
            descriptor.flags,
            descriptor.memory_budget_thresholds,
            false,
            None,
        )
    };
    match hal {
        Ok(hal) => Ok(unsafe { wgpu::Instance::from_hal::<Vulkan>(hal) }),
        Err(error) => {
            unsafe {
                instance.destroy_instance(None);
            }
            Err(error.to_string())
        }
    }
}

pub(crate) fn create_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue), String> {
    ENABLED.store(false, Ordering::Relaxed);
    let emulator = cfg!(all(debug_assertions, feature = "ui-automation"))
        && option_env!("OPEN_QUARTZ_CI_SOFTWARE_RENDERING") == Some("1");
    if !emulator && unsafe { oq_video_android_api_level() } >= 29 {
        if let Some(device) = try_surface_device(adapter, descriptor)? {
            ENABLED.store(true, Ordering::Relaxed);
            return Ok(device);
        }
    }
    pollster::block_on(adapter.request_device(descriptor)).map_err(|error| error.to_string())
}

pub(crate) struct DecodedSurface {
    image: *mut c_void,
    _reader: Arc<ReaderOwner>,
}

// An image remains acquired until both the decoder and its Vulkan submission
// release it. No thread mutates the image while either reference exists.
unsafe impl Send for DecodedSurface {}
unsafe impl Sync for DecodedSurface {}

impl Drop for DecodedSurface {
    fn drop(&mut self) {
        unsafe {
            AImage_delete(self.image);
        }
    }
}

struct ReaderOwner(*mut c_void);

// The NDK reader may be deleted on either thread after its last image dies.
unsafe impl Send for ReaderOwner {}
unsafe impl Sync for ReaderOwner {}

impl Drop for ReaderOwner {
    fn drop(&mut self) {
        unsafe {
            AImageReader_delete(self.0);
        }
    }
}

pub(crate) struct SurfaceReader {
    reader: Arc<ReaderOwner>,
    latest: Option<(i64, Arc<DecodedSurface>)>,
}

impl SurfaceReader {
    pub(crate) fn new(width: i32, height: i32) -> Result<Self, String> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return Err("Invalid hardware video surface dimensions".into());
        }
        let mut reader = ptr::null_mut();
        let result = unsafe { oq_video_create_reader(width, height, &mut reader) };
        if result != 0 || reader.is_null() {
            return Err(format!("Create Android video surface: {result}"));
        }
        Ok(Self {
            reader: Arc::new(ReaderOwner(reader)),
            latest: None,
        })
    }

    pub(crate) fn surface<'j>(&self, env: &jni::JNIEnv<'j>) -> Result<JObject<'j>, String> {
        let surface = unsafe { oq_video_reader_surface(env.get_raw(), self.reader.0) };
        if surface.is_null() {
            return Err("Create Android Surface for MediaCodec".into());
        }
        Ok(unsafe { JObject::from_raw(surface) })
    }

    pub(crate) fn image(&mut self, sequence: i64) -> Result<Arc<DecodedSurface>, String> {
        if !self
            .latest
            .as_ref()
            .is_some_and(|(last, _)| *last == sequence)
        {
            let mut image = ptr::null_mut();
            let result = unsafe { oq_video_acquire_image(self.reader.0, &mut image) };
            if result != 0 || image.is_null() {
                return Err(format!("Acquire MediaCodec image and fence: {result}"));
            }
            self.latest = Some((
                sequence,
                Arc::new(DecodedSurface {
                    image,
                    _reader: self.reader.clone(),
                }),
            ));
        }
        Ok(self.latest.as_ref().unwrap().1.clone())
    }
}

fn try_surface_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Result<Option<(wgpu::Device, wgpu::Queue)>, String> {
    let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
        return Ok(None);
    };
    let instance = hal.shared_instance().raw_instance();
    let physical = hal.raw_physical_device();
    let properties = unsafe { instance.get_physical_device_properties(physical) };
    if properties.api_version < vk::API_VERSION_1_1 {
        return Ok(None);
    }
    let available = unsafe { instance.enumerate_device_extension_properties(physical) }
        .map_err(|error| format!("Query Android Vulkan extensions: {error}"))?;
    let required = [
        ash::android::external_memory_android_hardware_buffer::NAME,
        ash::ext::queue_family_foreign::NAME,
    ];
    if !required.iter().all(|&name| {
        available
            .iter()
            .any(|entry| unsafe { CStr::from_ptr(entry.extension_name.as_ptr()) } == name)
    }) {
        return Ok(None);
    }
    let mut ycbcr = vk::PhysicalDeviceSamplerYcbcrConversionFeatures::default();
    let mut supported = vk::PhysicalDeviceFeatures2::default().push_next(&mut ycbcr);
    unsafe {
        instance.get_physical_device_features2(physical, &mut supported);
    }
    if ycbcr.sampler_ycbcr_conversion == vk::FALSE {
        return Ok(None);
    }

    // Retain the default wgpu Vulkan queue and all its extensions and features.
    let mut extensions = hal.required_device_extensions(descriptor.required_features);
    for name in required {
        if !extensions.contains(&name) {
            extensions.push(name);
        }
    }
    let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
    let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
    let Some(family) = families.iter().position(|entry| {
        entry
            .queue_flags
            .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
    }) else {
        return Ok(None);
    };
    let family = family as u32;
    let queues = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&[1.0])];
    let mut features = hal.physical_device_features(&extensions, descriptor.required_features);
    let mut info = features.add_to_device_create(
        vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&names),
    );
    // wgpu lists this Vulkan feature but does not enable it. Extend its existing
    // feature struct so the device creation chain contains each sType only once.
    let mut feature = info.p_next.cast::<vk::BaseInStructure<'_>>();
    while !feature.is_null()
        && unsafe { (*feature).s_type }
            != vk::StructureType::PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES
    {
        feature = unsafe { (*feature).p_next };
    }
    if feature.is_null() {
        info = info.push_next(&mut ycbcr);
    } else {
        unsafe {
            (*feature
                .cast_mut()
                .cast::<vk::PhysicalDeviceSamplerYcbcrConversionFeatures<'_>>())
            .sampler_ycbcr_conversion = vk::TRUE;
        }
    }
    let raw = match unsafe { instance.create_device(physical, &info, None) } {
        Ok(device) => device,
        Err(vk::Result::ERROR_FEATURE_NOT_PRESENT | vk::Result::ERROR_EXTENSION_NOT_PRESENT) => {
            return Ok(None);
        }
        Err(error) => return Err(format!("Create Android video Vulkan device: {error}")),
    };
    let open = unsafe {
        hal.device_from_raw(
            raw.clone(),
            None,
            &extensions,
            descriptor.required_features,
            &descriptor.required_limits,
            &descriptor.memory_hints,
            family,
            0,
        )
    };
    let open = match open {
        Ok(open) => open,
        Err(error) => {
            unsafe {
                raw.destroy_device(None);
            }
            return Err(format!("Open Android video Vulkan device: {error}"));
        }
    };
    drop(hal);
    unsafe { adapter.create_device_from_hal::<Vulkan>(open, descriptor) }
        .map(Some)
        .map_err(|error| error.to_string())
}

struct ImportedFrame(*mut c_void);

// Owned native resources are released by the queue completion callback.
unsafe impl Send for ImportedFrame {}

impl Drop for ImportedFrame {
    fn drop(&mut self) {
        unsafe {
            oq_video_release_frame(self.0);
        }
    }
}

pub(crate) struct SurfaceConverter {
    backend: std::sync::Arc<GpuBackend>,
    target: GpuOutputHandle,
    converter: *mut c_void,
    initialized: bool,
}

// The frame worker owns the converter's reference. Submitted frames hold
// additional native references until GPU completion.
unsafe impl Send for SurfaceConverter {}

impl SurfaceConverter {
    pub(crate) fn new(
        backend: Arc<GpuBackend>,
        width: u32,
        height: u32,
        hdr: bool,
    ) -> Result<Self, String> {
        static NEXT_SURFACE: AtomicUsize = AtomicUsize::new(0);
        let format = if hdr {
            TextureFormat::Rgba16Float
        } else {
            TextureFormat::Rgba8Unorm
        };
        let bytes = u64::from(width)
            * u64::from(height)
            * (format.bytes_per_pixel() + if hdr { 9 } else { 5 });
        let credit = backend
            .frame_budget()
            .try_acquire((6, NEXT_SURFACE.fetch_add(1, Ordering::Relaxed)), 4, bytes)?
            .ok_or("Android video surfaces exceed the shared frame budget")?;
        let target = backend.create_texture(width, height, format);
        Ok(Self {
            backend,
            converter: ptr::null_mut(),
            initialized: false,
            target: GpuOutputHandle {
                texture: target.texture,
                view: target.view,
                sampler: target.sampler,
                lease: Some(Arc::new(credit)),
                width,
                height,
                format,
            },
        })
    }

    pub(crate) fn convert(
        &mut self,
        image: Arc<DecodedSurface>,
        standard: i32,
        full: bool,
    ) -> Result<GpuOutputHandle, String> {
        if !self.initialized {
            let mut initialize =
                self.backend
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("Initialize Android video source"),
                    });
            drop(initialize.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Initialize Android video texture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            }));
            initialize.transition_resources(
                std::iter::empty(),
                std::iter::once(wgpu::TextureTransition {
                    texture: &*self.target.texture,
                    selector: None,
                    state: wgpu::TextureUses::RESOURCE,
                }),
            );
            self.backend.queue.submit([initialize.finish()]);
            self.initialized = true;
        }
        let mut commands =
            self.backend
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Android decoder surface"),
                });
        let target_format = if self.target.format == TextureFormat::Rgba16Float {
            vk::Format::R16G16B16A16_SFLOAT
        } else {
            vk::Format::R8G8B8A8_UNORM
        };
        let mut frame = ImportedFrame(ptr::null_mut());
        {
            let device = unsafe { self.backend.device.as_hal::<Vulkan>() }
                .ok_or("Android video requires Vulkan")?;
            let view = {
                let view = unsafe { self.target.view.as_hal::<Vulkan>() }
                    .ok_or("Missing Android video texture view")?;
                unsafe { view.raw_handle() }
            };
            let target_image = {
                let texture = unsafe { self.target.texture.as_hal::<Vulkan>() }
                    .ok_or("Missing Android video texture")?;
                unsafe { texture.raw_handle() }
            };
            let result = unsafe {
                commands.as_hal_mut::<Vulkan, _, _>(|encoder| {
                    let Some(encoder) = encoder else {
                        return vk::Result::ERROR_INITIALIZATION_FAILED;
                    };
                    oq_video_record(
                        image.image,
                        device.raw_device().handle(),
                        encoder.raw_handle(),
                        device.queue_family_index(),
                        target_image,
                        view,
                        self.target.width,
                        self.target.height,
                        target_format,
                        standard,
                        i32::from(full),
                        &mut self.converter,
                        &mut frame.0,
                    )
                })
            };
            if result != vk::Result::SUCCESS {
                return Err(format!("Cannot import MediaCodec Vulkan surface: {result}"));
            }
        }
        self.backend.queue.submit([commands.finish()]);
        let target = self.target.clone();
        self.backend.queue.on_submitted_work_done(move || {
            drop(frame);
            drop(image);
            drop(target);
        });
        Ok(self.target.clone())
    }
}

impl Drop for SurfaceConverter {
    fn drop(&mut self) {
        let _ = self.backend.device.poll(wgpu::PollType::Poll);
        unsafe {
            oq_video_release_converter(self.converter);
        }
    }
}
