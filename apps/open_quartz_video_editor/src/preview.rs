use crate::clip_pipeline::{ClipPipeline, OUTPUT_ID, SOURCE_ID};
use crate::document::{self, ClipTransform, Crop, DissolveSide, MediaAsset, ProjectData, Rational, Title};
use open_quartz::execution::{
    FrameAdmission, FrameDemand, FrameEvaluationInput, FrameOutcome, FramePipeline, FrameWindowConfig,
    PreparedNativeGraph,
};
#[cfg(not(any(target_os = "ios", target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))))]
use open_quartz::media::native::{NativeVideoConfig, NativeVideoSourceKind};
use open_quartz::project::ClockStep;
use open_quartz::outputs::{FrameStamp, PlaybackCapabilities};
use open_quartz::rendering::{RenderDevice, StableFrame, StableFrameBudget};
use slint::wgpu_30::WGPUConfiguration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct PreviewRequest {
    pub managed_output: bool,
    pub managed_view: bool,
    pub sequence_grade: document::SharedGrade,
    pub ticket: u64,
    pub revision: u64,
    pub frame: u64,
    // The graph clock uses media time for single-source preview and an
    // animation-relative sequence time when the composite evaluates keys.
    pub source_ns: u64,
    pub width: u32,
    pub height: u32,
    pub asset: Option<MediaAsset>,
    pub transform: ClipTransform,
    pub pipeline: ClipPipeline,
    pub layers: Vec<PreviewLayer>,
}
/// Visible layers are stored from the top timeline row to the bottom.
#[derive(Clone)]
pub struct PreviewLayer {
    pub clip_id: String,
    pub track_name: String,
    track_id: String,
    blend: document::BlendMode,
    grade: document::SharedGrade,
    source: LayerSource,
    pub transform: ClipTransform,
    pub pipeline: ClipPipeline,
    speed_percent: u16,
    panorama_clock: Option<(u64, u64)>,
    opacity: Option<OpacityAnimation>,
    mask: Option<document::Mask>,
    tracked_mask: Option<TrackedMask>,
    crop: Crop,
    crop_animation: Option<ClipAnimation<Crop>>,
    effects: Option<EffectAnimation>,
    spatial: Option<ClipAnimation<document::Pose>>,
    dissolve: Option<DissolveLayer>,
}
#[derive(Clone)]
struct TrackedMask {
    points: Vec<document::MaskPosition>,
    timeline_start_ns: u64,
    source_start_ns: u64,
}
#[derive(Clone)]
enum LayerSource {
    Video { asset: MediaAsset, source_ns: u64 },
    Title(Title),
    Still(MediaAsset),
    Nested { request: Box<PreviewRequest>, project: Arc<ProjectData>, clock: ClockStep },
}

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
impl PreviewRequest {
    pub fn map_video_assets(&mut self, mut update: impl FnMut(&mut MediaAsset)) {
        if let Some(asset) = &mut self.asset {
            update(asset);
        }
        self.update_video_assets(&mut update);
    }

    fn update_video_assets(&mut self, update: &mut impl FnMut(&mut MediaAsset)) {
        for layer in &mut self.layers {
            match &mut layer.source {
                LayerSource::Video { asset, .. } => update(asset),
                LayerSource::Nested { request, .. } => request.update_video_assets(update),
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
struct DissolveLayer {
    side: DissolveSide,
    start_ns: u64,
    end_ns: u64,
}

#[derive(Clone)]
struct OpacityAnimation {
    keys: Vec<document::OpacityKey>,
    timeline_start_ns: u64,
    source_in_ns: u64,
}

#[derive(Clone)]
struct ClipAnimation<Value> {
    keys: Vec<crate::animation_key::Keyframe<i64, Value>>,
    timeline_start_ns: u64,
    seconds_per_frame: f64,
}

#[derive(Clone)]
struct EffectAnimation {
    keys: Vec<document::EffectKeys>,
    timeline_start_ns: u64,
    seconds_per_frame: f64,
}

pub fn asset_request(asset: MediaAsset, ticket: u64, revision: u64, frame: u64, width: u32, height: u32) -> PreviewRequest {
    let mut request = PreviewRequest {
        managed_output: false,
        managed_view: false,
        sequence_grade: document::SharedGrade::default(),
        ticket, revision, frame, width, height, source_ns: 0, asset: None,
        transform: ClipTransform::default(), pipeline: asset.initial_pipeline(), layers: Vec::new(),
    };
    if asset.still {
        request.layers.push(PreviewLayer {
            clip_id: asset.id.clone(), track_name: String::new(), track_id: asset.id.clone(),
            blend: document::BlendMode::Normal, grade: document::SharedGrade::default(),
            source: LayerSource::Still(asset), transform: request.transform,
            pipeline: request.pipeline.clone(), speed_percent: document::normal_speed(),
            panorama_clock: None,
            opacity: None, dissolve: None, mask: None, tracked_mask: None, crop: Crop::default(), crop_animation: None, effects: None, spatial: None,
        });
    } else if asset.has_video() {
        request.asset = Some(asset);
    }
    request
}

pub fn sequence_request(
    project: &ProjectData, ticket: u64, revision: u64, frame: u64,
    mut pipeline_override: impl FnMut(&str) -> Option<ClipPipeline>,
    transform_override: Option<(&str, ClipTransform)>,
) -> Result<PreviewRequest, String> {
    let mut request = build_sequence_request(project, ticket, revision, frame, &mut pipeline_override,
        transform_override, false, project.managed_color)?;
    request.managed_view = project.managed_color;
    Ok(request)
}

fn nested_frame(clip: &document::Clip, asset: &MediaAsset, frame: u64, fps: Rational) -> Result<u64, String> {
    let offset = i128::from(frame) - i128::from(clip.timeline_start);
    let (ticks, _, _) = document::shifted_source(clip, offset, fps, asset.time_base)?;
    u64::try_from(ticks).map_err(|_| "Nested frame precedes the source sequence".into())
}

fn build_sequence_request(
    project: &ProjectData, ticket: u64, revision: u64, frame: u64,
    pipeline_override: &mut dyn FnMut(&str) -> Option<ClipPipeline>,
    transform_override: Option<(&str, ClipTransform)>, nested: bool, managed_output: bool,
) -> Result<PreviewRequest, String> {
    let mut layers = Vec::new();
    for input in project.video_inputs(frame) {
        let (track, clip) = (input.track, input.clip);
        let source = if let Some(title) = &clip.title {
            LayerSource::Title(title.clone())
        } else {
            let asset = project.assets.iter().find(|asset| asset.id == clip.asset_id)
                .ok_or_else(|| format!("{}: missing clip media", track.name))?;
            if let Some(id) = asset.sequence_source() {
                let child = project.sequence_project(id)?;
                let frame = nested_frame(clip, asset, frame, project.fps)?;
                let child_request = build_sequence_request(&child, ticket, revision, frame, &mut |_| None, None, true, managed_output)?;
                let child_fps = f64::from(child.fps.numerator) / f64::from(child.fps.denominator);
                let recorded_fps = f64::from(asset.time_base.denominator) / f64::from(asset.time_base.numerator);
                let source_start = (clip.source_in_pts as f64
                    + clip.source_subtick_numerator as f64 / clip.source_subtick_denominator as f64) / child_fps;
                let parent_start = clip.timeline_start as f64 * f64::from(project.fps.denominator)
                    / f64::from(project.fps.numerator);
                LayerSource::Nested {
                    request: Box::new(child_request), project: Arc::new(child), clock: ClockStep {
                        parent_start, source_start, child_fps,
                        speed: (f64::from(clip.speed_percent) / 100.0) * (recorded_fps / child_fps),
                    },
                }
            } else if asset.still {
                LayerSource::Still(asset.clone())
            } else {
                LayerSource::Video { asset: asset.clone(), source_ns: document::extended_source_time_ns(asset, clip, frame, project.fps)? }
            }
        };
        let opacity = if clip.opacity_keys.is_empty() { None } else {
            Some(OpacityAnimation {
                keys: clip.opacity_keys.clone(),
                timeline_start_ns: project.fps.frames_to_ns(clip.timeline_start)?,
                source_in_ns: project.clip_source_time(clip, clip.timeline_start)?,
            })
        };
        let dissolve = input.dissolve.map(|(side, range)| -> Result<_, String> {
            let start_ns = project.fps.frames_to_ns(range.start)?;
            let end_ns = project.fps.frames_to_ns(range.end)?;
            if start_ns == end_ns { return Err("Dissolve time range is too short".into()); }
            Ok(DissolveLayer { side, start_ns, end_ns })
        }).transpose()?;
        let draft = transform_override.filter(|(id, _)| *id == clip.id).map(|(_, value)| value);
        let spatial = if !clip.spatial_keys.is_empty() && draft.is_none() {
            Some(ClipAnimation {
                keys: clip.spatial_keys.clone(),
                timeline_start_ns: project.fps.frames_to_ns(clip.timeline_start)?,
                seconds_per_frame: f64::from(project.fps.denominator) / f64::from(project.fps.numerator),
            })
        } else {
            None
        };
        let crop_animation = if clip.crop_keys.is_empty() {
            None
        } else {
            Some(ClipAnimation {
                keys: clip.crop_keys.clone(),
                timeline_start_ns: project.fps.frames_to_ns(clip.timeline_start)?,
                seconds_per_frame: f64::from(project.fps.denominator) / f64::from(project.fps.numerator),
            })
        };
        let effects = if clip.effect_keys.is_empty() { None } else {
            Some(EffectAnimation {
                keys: clip.effect_keys.clone(),
                timeline_start_ns: project.fps.frames_to_ns(clip.timeline_start)?,
                seconds_per_frame: f64::from(project.fps.denominator) / f64::from(project.fps.numerator),
            })
        };
        let tracked_mask = if clip.mask_tracking.is_empty() { None } else {
            Some(TrackedMask {
                points: clip.mask_tracking.clone(),
                timeline_start_ns: project.fps.frames_to_ns(clip.timeline_start)?,
                source_start_ns: project.clip_source_time(clip, clip.timeline_start)?,
            })
        };
        let pipeline = pipeline_override(&clip.id).unwrap_or_else(|| clip.pipeline.clone()).effective()?;
        let panorama_clock = if pipeline.graph().nodes.iter().any(|node| node.data.extra.contains_key(crate::panorama_motion::POSE_KEY)) {
            Some((project.fps.frames_to_ns(clip.timeline_start)?, project.clip_source_time(clip, clip.timeline_start)?))
        } else { None };
        layers.push(PreviewLayer {
            clip_id: clip.id.clone(), track_name: track.name.clone(), track_id: track.id.clone(), source,
            blend: track.blend, grade: track.grade,
            transform: draft.unwrap_or(clip.transform),
            pipeline,
            speed_percent: clip.speed_percent,
            panorama_clock,
            opacity, mask: clip.mask, tracked_mask, crop: clip.crop, crop_animation, effects, spatial,
            dissolve,
        });
    }
    let mut request = PreviewRequest {
        managed_output,
        managed_view: false,
        sequence_grade: document::SharedGrade::default(),
        ticket, revision, frame, width: project.width, height: project.height,
        asset: None, source_ns: project.fps.frames_to_ns(frame)?, transform: ClipTransform::default(),
        pipeline: ClipPipeline::default(), layers: Vec::new(),
    };
    request.sequence_grade = project.sequence_grade;
    // Retimed clips use the sequence clock for window admission and a
    // separate media time for each decode request.
    if let [layer] = layers.as_slice() {
        if !managed_output && !nested && request.sequence_grade.is_identity() && layer.grade.is_identity() && project.tracks.len() == 1 && layer.mask.is_none() && layer.opacity.is_none() && layer.spatial.is_none() && layer.crop.is_empty() && layer.crop_animation.is_none() && layer.effects.is_none()
            && matches!(&layer.source, LayerSource::Video { .. })
            && !layer.pipeline.graph().nodes.iter().any(|node| crate::clip_pipeline::BranchComposite::from_node(node).is_some() || ClipPipeline::is_lut(node) || crate::person_matte::is_effect(node))
            && layer.speed_percent == document::normal_speed()
            && layer.transform.rotation == 0.0 && layer.transform.opacity == 1.0 {
            let layer = layers.pop().expect("one preview layer");
            let LayerSource::Video { asset, source_ns } = layer.source else { unreachable!("video selected") };
            request.asset = Some(asset);
            request.source_ns = source_ns;
            request.transform = layer.transform;
            request.pipeline = layer.pipeline;
            return Ok(request);
        }
    }
    request.layers = layers;
    request.source_ns -= request.animation_origin_ns();
    Ok(request)
}

fn sequence_region_end(project: &ProjectData, frame: u64, end: u64) -> u64 {
    let mut boundary = project.tracks.iter().filter(|track| track.visible)
        .filter_map(|track| track.next_video_boundary(frame)).min().unwrap_or(end).min(end);
    for input in project.video_inputs(frame) {
        let clip = input.clip;
        let Some(asset) = project.assets.iter().find(|asset| asset.id == clip.asset_id) else { continue; };
        let Some(id) = asset.sequence_source() else { continue; };
        let result = (|| -> Result<u64, String> {
            let child = project.sequence_project(id)?;
            let start = nested_frame(clip, asset, frame, project.fps)?;
            if start >= child.duration_frames() { return Ok(boundary); }
            let end = sequence_region_end(&child, start, child.duration_frames());
            let (mut low, mut high) = (frame + 1, boundary);
            while low < high {
                let middle = low + (high - low) / 2;
                if nested_frame(clip, asset, middle, project.fps)? < end { low = middle + 1; }
                else { high = middle; }
            }
            Ok(low)
        })();
        if let Ok(end) = result { boundary = end; }
    }
    boundary
}
fn sequence_region(project: &ProjectData, ticket: u64, revision: u64, frame: u64, end: u64) -> Result<(PreviewRequest, u64), String> {
    Ok((sequence_request(project, ticket, revision, frame, |_| None, None)?,
        sequence_region_end(project, frame, end)))
}
fn sequence_source_times(project: &ProjectData, request: &PreviewRequest, frame: u64) -> Result<(u64, BTreeMap<String, u64>), String> {
    // Fast-path isolated video keeps its own source clock.
    if request.asset.is_some() {
        for input in project.video_inputs(frame) {
            let clip = input.clip;
            let asset = project.assets.iter().find(|asset| asset.id == clip.asset_id).ok_or("Clip media is missing")?;
            let source = document::extended_source_time_ns(asset, clip, frame, project.fps)?;
            let mut times = BTreeMap::new();
            insert_source_time(&mut times, SOURCE_ID.into(), asset, source);
            return Ok((source, times));
        }
    }
    let mut times = BTreeMap::new();
    collect_source_times(project, request, frame, "", &mut times)?;

    let timeline_ns = if request.layers.is_empty() { 0 } else {
        project.fps.frames_to_ns(frame)?.checked_sub(request.animation_origin_ns())
            .ok_or("Frame precedes its animation origin")?
    };
    Ok((timeline_ns, times))
}

fn collect_source_times(
    project: &ProjectData, request: &PreviewRequest, frame: u64,
    prefix: &str, times: &mut BTreeMap<String, u64>,
) -> Result<(), String> {
    for input in project.video_inputs(frame) {
        let clip = input.clip;
        if clip.title.is_some() { continue; }
        let asset = project.assets.iter().find(|asset| asset.id == clip.asset_id).ok_or("Clip media is missing")?;
        if asset.sequence_source().is_some() {
            let layer = request.layers.iter().find(|layer| layer.clip_id == clip.id)
                .ok_or("Nested clip changed outside its prepared region")?;
            let LayerSource::Nested { request, project: child, .. } = &layer.source else {
                return Err("Prepared layer does not contain its nested clip".into());
            };
            let frame = nested_frame(clip, asset, frame, project.fps)?;
            let prefix = format!("{prefix}{}", composition::namespace(&clip.id, ""));
            collect_source_times(child, request, frame, &prefix, times)?;
        } else if !asset.still {
            let source = document::extended_source_time_ns(asset, clip, frame, project.fps)?;
            insert_source_time(times, format!("{prefix}{}", composition::source_id(&clip.id)), asset, source);
        }
    }
    Ok(())
}

fn insert_source_time(times: &mut BTreeMap<String, u64>, node: String, asset: &MediaAsset, time: u64) {
    let time = if asset.panorama.as_ref().is_some_and(|source| source.original_tracks.is_some()) {
        // The longer eye may have a final image beyond the common coverage.
        // Both hardware sessions must hold the last common picture in its display interval.
        let last = asset.fps.and_then(|fps| {
            let frames = asset.source_duration_frames(fps).ok()?;
            fps.frames_to_ns(frames.saturating_sub(1)).ok()
        });
        last.map_or(time, |last| last.min(time))
    } else { time };
    let time = crate::panorama_input::preview_proxy(asset)
        .and_then(|proxy| proxy.timing.as_ref()?.map_source_time(time).ok())
        .unwrap_or(time);
    if crate::panorama_input::original_tracks(asset).is_some() {
        times.insert(crate::panorama_input::rear_source(&node), time);
    }
    times.insert(node, time);
}

impl PreviewRequest {
    fn media_times(&self) -> BTreeMap<String, u64> {
        let mut times = BTreeMap::new();
        for (node, asset, time) in self.sources() {
            insert_source_time(&mut times, node, asset, time);
        }
        times
    }

    fn animation_origin_ns(&self) -> u64 {
        if let Some(origin) = self.layers.iter().filter_map(|layer| layer.dissolve.map(|item| item.start_ns)).min() {
            return origin;
        }
        self.layers.iter().flat_map(|layer| {
            [layer.opacity.as_ref().map(|animation| animation.timeline_start_ns),
             layer.spatial.as_ref().map(|animation| animation.timeline_start_ns),
             layer.crop_animation.as_ref().map(|animation| animation.timeline_start_ns),
             layer.effects.as_ref().map(|animation| animation.timeline_start_ns),
             layer.tracked_mask.as_ref().map(|tracked| tracked.timeline_start_ns)].into_iter().flatten()
        }).max().unwrap_or(0)
    }

    fn sources(&self) -> impl Iterator<Item = (String, &MediaAsset, u64)> {
        let mut sources = Vec::new();
        self.collect_sources("", &mut sources);
        sources.into_iter()
    }

    fn collect_sources<'a>(&'a self, prefix: &str, sources: &mut Vec<(String, &'a MediaAsset, u64)>) {
        if let Some(asset) = &self.asset {
            sources.push((format!("{prefix}{SOURCE_ID}"), asset, self.source_ns));
        }
        for layer in &self.layers {
            match &layer.source {
                LayerSource::Video { asset, source_ns } =>
                    sources.push((format!("{prefix}{}", composition::source_id(&layer.clip_id)), asset, *source_ns)),
                LayerSource::Nested { request, .. } =>
                    request.collect_sources(&format!("{prefix}{}", composition::namespace(&layer.clip_id, "")), sources),
                _ => {}
            }
        }
    }

}

pub struct PreviewUpdate {
    pub ticket: u64,
    pub revision: u64,
    pub epoch: u64,
    pub frame: u64,
    pub image: Result<StableFrame, String>,
    pub actual_pts_ns: Option<i64>,
    pub layer_pts_ns: Vec<(String, Option<i64>)>,
    pub cpu_copy_bytes: u64,
}

pub struct PlaybackRequest {
    pub ticket: u64,
    pub revision: u64,
    pub start_frame: u64,
    pub end_frame: Option<u64>,
    pub project: ProjectData,
    pub scene_linear_monitor: bool,
    #[cfg(any(test, target_os = "macos", windows, target_os = "ios", target_os = "android"))]
    pub audio_clock: Option<Arc<crate::audio_output::AudioClock>>,
}
enum PreviewCommand {
    Exact(PreviewRequest),
    Play(PlaybackRequest),
}
#[derive(Clone, Default, serde::Serialize)]
pub struct PreviewProgress {
    pub ticket: u64,
    pub revision: u64,
    pub epoch: u64,
    pub frame: u64,
    pub preparing: bool,
    pub playing: bool,
    pub width: u32,
    pub height: u32,
    pub displayed: u64,
    pub displayed_frame: Option<u64>,
    pub actual_pts_ns: Option<i64>,
    pub displayed_width: u32,
    pub displayed_height: u32,
    pub byte_limit: u64,
    pub stable_byte_limit: u64,
    pub window_high_water: usize,
    pub ready: usize,
    pub ready_peak: usize,
    pub source_opens: u64,
    pub submitted: u64,
    pub presented: u64,
    pub coalesced: u64,
    pub late: u64,
    pub dropped: u64,
    pub queue: usize,
    pub queue_peak: usize,
    pub surfaces: usize,
    pub bytes: u64,
    pub surfaces_peak: usize,
    pub bytes_peak: u64,
    pub lifetime_peaks: bool,
    pub window_current_capacity: usize,
    pub prefetch_target: usize,
    pub stable_surfaces: usize,
    pub stable_bytes: u64,
    pub pipeline_creations: u64,
    pub target_allocations: u64,
    pub decoded: u64,
    pub uploaded: u64,
    pub cpu_copy_bytes: u64,
}
struct PipelineValidation {
    pipeline: ClipPipeline,
    width: u32,
    height: u32,
    result: mpsc::Sender<Result<(), String>>,
}
type FrameWake = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

pub struct PreviewBridge {
    validation_sender: mpsc::SyncSender<PipelineValidation>,
    latest: Arc<Mutex<Option<PreviewCommand>>>,
    closed: Arc<AtomicBool>,
    updates: Arc<Mutex<Option<PreviewUpdate>>>,
    frame_wake: FrameWake,
    progress: Arc<Mutex<PreviewProgress>>,
    delivered: Arc<AtomicU64>,
    coalesced: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
    #[cfg(any(target_os = "macos", windows))]
    render_info: open_quartz::rendering::RenderDeviceInfo,
    #[cfg(any(target_os = "ios", target_os = "android"))]
    adapter: wgpu::Adapter,
    pub backend: Arc<open_quartz::rendering::GpuBackend>,
}
fn create_render_device() -> Result<(RenderDevice, WGPUConfiguration, open_quartz::rendering::RenderDeviceInfo), String> {
    let mut flags = wgpu::InstanceFlags::default();
    if cfg!(all(target_os = "android", debug_assertions))
        && option_env!("OPEN_QUARTZ_CI_SOFTWARE_RENDERING") == Some("1")
    {
        // The emulator's host Vulkan translator rejects the WGSL source
        // language marker that wgpu emits in optional SPIR-V debug metadata.
        flags.remove(wgpu::InstanceFlags::DEBUG);
    }
    let descriptor = wgpu::InstanceDescriptor {
        flags,
        backends: if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else if cfg!(windows) {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    #[cfg(target_os = "android")]
    let instance = crate::android_video_surface::create_instance(&descriptor)?;
    #[cfg(not(target_os = "android"))]
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .map_err(|e| e.to_string())?;
    let supported = adapter.features();
    let mut features = supported & (wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    if cfg!(windows) {
        features |= supported & wgpu::Features::TEXTURE_FORMAT_NV12;
        let p010 = wgpu::Features::TEXTURE_FORMAT_P010 | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM;
        if supported.contains(p010) {
            features |= p010;
        }
    }
    let mut descriptor = wgpu::DeviceDescriptor {
        label: Some("OpenQuartz Studio shared GPU"),
        required_features: features,
        ..Default::default()
    };
    if cfg!(target_os = "ios") {
        // The iOS simulator's Metal adapter can expose 15 varying slots.
        descriptor.required_limits.max_inter_stage_shader_variables = descriptor
            .required_limits
            .max_inter_stage_shader_variables
            .min(adapter.limits().max_inter_stage_shader_variables);
    }
    #[cfg(target_os = "android")]
    let (device, queue) = crate::android_video_surface::create_device(&adapter, &descriptor)?;
    #[cfg(not(target_os = "android"))]
    let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
        .map_err(|e| e.to_string())?;
    let (render, info) =
        RenderDevice::from_shared_wgpu(device.clone(), queue.clone(), &adapter)?;
    let config = WGPUConfiguration::Manual {
        instance,
        adapter,
        device,
        queue,
    };
    Ok((render, config, info))
}

impl PreviewBridge {
    pub fn new() -> Result<(Self, WGPUConfiguration, String), String> {
        let (render, config, info) = create_render_device()?;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let WGPUConfiguration::Manual { adapter, .. } = &config else {
            return Err("Missing Studio GPU adapter".into());
        };
        let backend = render.backend();
        // One shared coordinator also charges native imports, stable outputs and
        // thumbnails. Extent-specific sublimits below never enlarge this cap.
        backend.set_frame_budget(open_quartz::resources::FrameBudget::new(64, 2 * 1024 * 1024 * 1024)?)?;
        let (validation_sender, validation_receiver) = mpsc::sync_channel(8);
        let latest = Arc::new(Mutex::new(None));
        let worker_latest = latest.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let worker_closed = closed.clone();
        let updates = Arc::new(Mutex::new(None));
        let publish = updates.clone();
        let frame_wake: FrameWake = Default::default();
        let worker_wake = frame_wake.clone();
        let progress = Arc::new(Mutex::new(PreviewProgress::default()));
        let worker_progress = progress.clone();
        let delivered = Arc::new(AtomicU64::new(0));
        let worker_delivered = delivered.clone();
        let coalesced = Arc::new(AtomicU64::new(0));
        let worker_coalesced = coalesced.clone();
        let worker = thread::Builder::new()
            .name("oq-editor-preview".into())
            .spawn(move || run(render, validation_receiver, publish, worker_wake, worker_latest, worker_closed,
                worker_progress, worker_delivered, worker_coalesced))
            .map_err(|e| e.to_string())?;
        let decode_mode = if cfg!(all(debug_assertions, feature = "hosted-e2e", not(any(target_os = "ios", target_os = "android")))) {
            "hosted software video decode"
        } else if cfg!(any(target_os = "ios", target_os = "android")) {
            "platform hardware decode"
        } else {
            "resident video only"
        };
        #[cfg(target_os = "android")]
        let decode_mode = if crate::android_video_surface::enabled() {
            "platform hardware decode (GPU surfaces)"
        } else if cfg!(all(debug_assertions, feature = "ui-automation"))
            && option_env!("OPEN_QUARTZ_CI_SOFTWARE_RENDERING") == Some("1")
        {
            "emulator MediaCodec decode"
        } else {
            decode_mode
        };
        #[cfg(target_os = "ios")]
        let decode_mode = if crate::mobile_video::simulator_video_decode_enabled() {
            "simulator VideoToolbox decode"
        } else {
            decode_mode
        };
        Ok((
            Self {
                validation_sender,
                latest,
                closed,
                updates,
                frame_wake,
                progress,
                delivered,
                coalesced,
                worker: Some(worker),
                #[cfg(any(target_os = "macos", windows))]
                render_info: info.clone(),
                #[cfg(any(target_os = "ios", target_os = "android"))]
                adapter: adapter.clone(),
                backend,
            },
            config,
            format!(
                "{} · {} · {}",
                info.adapter_name, info.backend, decode_mode
            ),
        ))
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn offscreen_device(&self) -> Result<RenderDevice, String> {
        RenderDevice::offscreen_session(&self.backend, self.render_info.clone())
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub fn offscreen_device(&self) -> Result<RenderDevice, String> {
        let (render, _) = RenderDevice::from_shared_wgpu(
            self.backend.device.as_ref().clone(), self.backend.queue.as_ref().clone(), &self.adapter,
        )?;
        render.backend().set_frame_budget(self.backend.frame_budget())?;
        Ok(render)
    }
    pub fn request(&self, request: PreviewRequest) -> Result<(), String> {
        self.command(PreviewCommand::Exact(request))
    }
    pub fn play(&self, request: PlaybackRequest) -> Result<(), String> {
        self.command(PreviewCommand::Play(request))
    }
    fn command(&self, command: PreviewCommand) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Preview worker is closed".into());
        }
        let mut latest = self.latest.lock().map_err(|_| "Preview intent lock is poisoned")?;
        if latest.replace(command).is_some() {
            self.coalesced.fetch_add(1, Ordering::Relaxed);
        }
        drop(latest);
        if let Some(worker) = &self.worker { worker.thread().unpark(); }
        Ok(())
    }
    /// Preflight on the shared GPU owner without replacing the active graph or source.
    pub fn validate_pipeline(
        &self,
        pipeline: ClipPipeline,
        width: u32,
        height: u32,
    ) -> Result<mpsc::Receiver<Result<(), String>>, String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Preview worker is closed".into());
        }
        let (result, receiver) = mpsc::channel();
        self.validation_sender
            .try_send(PipelineValidation { pipeline, width, height, result })
            .map_err(|error| format!("Preview validation unavailable: {error}"))?;
        if let Some(worker) = &self.worker { worker.thread().unpark(); }
        Ok(receiver)
    }
    pub fn take_update(&self) -> Option<PreviewUpdate> {
        let update = self.updates.lock().ok()?.take();
        if update.is_some() {
            if let Some(worker) = &self.worker { worker.thread().unpark(); }
        }
        update
    }
    pub(crate) fn set_frame_wake(&self, wake: impl Fn() + Send + 'static) {
        if let Ok(mut slot) = self.frame_wake.lock() {
            *slot = Some(Box::new(wake));
        }
    }
    pub fn progress(&self) -> PreviewProgress {
        let mut progress = self.progress.lock().map(|value| value.clone()).unwrap_or_default();
        progress.displayed = self.delivered.load(Ordering::Relaxed);
        progress
    }
    pub fn acknowledge_presented(&self) {
        self.delivered.fetch_add(1, Ordering::Relaxed);
    }
    pub fn shutdown(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(worker) = &self.worker { worker.thread().unpark(); }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for PreviewBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn pipeline_graph(
    pipeline: &ClipPipeline,
    width: u32,
    height: u32,
) -> Result<open_quartz::Graph, String> {
    let mut graph = pipeline.graph().clone();
    for node in &mut graph.nodes {
        ClipPipeline::set_panorama_output(node, width, height);
        // The isolated video path evaluates its graph on source time.
        crate::panorama_motion::apply_clock(node, 0.0, 0.0, 1.0);
    }
    let output = graph.nodes.iter_mut().find(|node| node.id == OUTPUT_ID)
        .ok_or("Clip pipeline has no output node")?;
    output.data.auto_size = Some(false);
    output.data.width = Some(width);
    output.data.height = Some(height);
    Ok(graph)
}

#[cfg(any(target_os = "ios", target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
#[path = "mobile_color.rs"]
mod mobile_color;

fn graph(request: &PreviewRequest) -> Result<open_quartz::Graph, String> {
    let mut graph = build_graph(request)?;
    #[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
    mobile_color::convert_sources(&mut graph, request.sources(), request.managed_output)?;
    crate::color_lut::add_texture_inputs(&mut graph)?;
    Ok(graph)
}

fn build_graph(request: &PreviewRequest) -> Result<open_quartz::Graph, String> {
    if request.managed_output || !request.layers.is_empty() { return composition::graph(request); }
    let mut graph = pipeline_graph(&request.pipeline, request.width, request.height)?;
    if let Some(asset) = &request.asset {
        crate::panorama_input::configure(asset, &mut graph)?;
        if let Some(source) = graph.nodes.iter_mut().find(|node| node.id == SOURCE_ID) {
            source.data.camera_log = asset.camera_log;
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                source.data.input_mode = Some(open_quartz::project::InputMode::Image);
            }
        }
    }
    let code = if let Some(asset) = &request.asset {
        let t = request.transform;
        if graph.edges.iter().any(|edge| edge.target == OUTPUT_ID && edge.source == SOURCE_ID) {
            // Keep the original transform's f64 constants and WGSL byte-for-byte for
            // the default source -> output graph, including contain and exposure.
            let fit = ((request.width as f64 / asset.width as f64)
                .min(request.height as f64 / asset.height as f64))
                * f64::from(t.scale);
            let fit_x = asset.width as f64 * fit / request.width as f64;
            let fit_y = asset.height as f64 * fit / request.height as f64;
            format!("@fragment fn main(@location(0) uv:vec2f)->@location(0) vec4f {{ let p=(uv-vec2f(0.5)-vec2f({:.8},{:.8}))/vec2f({:.8},{:.8})+vec2f(0.5); if(any(p<vec2f(0.0))||any(p>vec2f(1.0))){{return vec4f(0.0,0.0,0.0,1.0);}} let c=textureSample(image,imageSampler,p);return vec4f(clamp(c.rgb*{:.8},vec3f(0.0),vec3f(1.0)),1.0);}}",t.x,t.y,fit_x,fit_y,2.0f64.powf(f64::from(t.exposure)))
        } else {
            // Auto-size propagates actual source dimensions through the core's
            // size_source targets; explicitly sized effects may change the aspect.
            format!("@fragment fn main(@location(0) uv:vec2f)->@location(0) vec4f {{ let size=vec2f(textureDimensions(image)); let canvas=vec2f({}.0,{}.0); let fit=min(canvas.x/size.x,canvas.y/size.y)*{:.8}; let p=(uv-vec2f(0.5)-vec2f({:.8},{:.8}))/(size*fit/canvas)+vec2f(0.5); if(any(p<vec2f(0.0))||any(p>vec2f(1.0))){{return vec4f(0.0,0.0,0.0,1.0);}} let c=textureSample(image,imageSampler,p);return vec4f(clamp(c.rgb*{:.8},vec3f(0.0),vec3f(1.0)),1.0);}}",request.width,request.height,t.scale,t.x,t.y,2.0f64.powf(f64::from(t.exposure)))
        }
    } else {
        graph.nodes.retain(|node| node.id == OUTPUT_ID);
        graph.edges.clear();
        graph.nodes[0].data.inputs.clear();
        "@fragment fn main()->@location(0) vec4f{return vec4f(0.0,0.0,0.0,1.0);}".into()
    };
    graph.nodes.iter_mut().find(|node| node.id == OUTPUT_ID).unwrap().data.shader_code = code;
    // Presentation metadata is not executable state and must not recompile a
    // running graph or reopen its source when the user moves or renames a node.
    for node in &mut graph.nodes {
        node.position.x = 0.0;
        node.position.y = 0.0;
        node.data.label.clear();
    }
    Ok(graph)
}

#[derive(PartialEq)]
enum StaticImage {
    Title { title: Title, width: u32, height: u32 },
    File(MediaAsset),
}

#[derive(PartialEq)]
struct PreviewConfiguration {
    sources: BTreeMap<String, (String, String, Option<u32>)>,
    images: BTreeMap<String, StaticImage>,
    graph: open_quartz::Graph,
}

fn validate_dimensions(pipeline: &FramePipeline, width: u32, height: u32) -> Result<(), String> {
    let limit = pipeline.backend().device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err("Sequence dimensions exceed this GPU's texture limits".into());
    }
    Ok(())
}

fn configure(
    pipeline: &mut FramePipeline,
    configured: &mut Option<PreviewConfiguration>,
    request: &PreviewRequest,
) -> Result<(bool, u64), String> {
    let key = playback::configuration(request)?;
    configure_key(pipeline, configured, request, key)
}

fn configure_key(
    pipeline: &mut FramePipeline,
    configured: &mut Option<PreviewConfiguration>,
    request: &PreviewRequest,
    key: PreviewConfiguration,
) -> Result<(bool, u64), String> {
    if configured.as_ref() == Some(&key) {
        return Ok((false, 0));
    }
    let (prepared, opened) = playback::prepare_region(pipeline, configured, request, &key, false)?;
    pipeline.commit_graph(prepared)?;
    *configured = Some(key);
    Ok((true, opened))
}
#[path = "sequence_composition.rs"]
mod composition;

#[path = "preview_playback.rs"]
mod playback;
use playback::run;

#[cfg(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))]
#[path = "hosted_video.rs"]
pub(crate) mod hosted_video;

#[cfg(any(target_os = "macos", windows))]
#[path = "sequence_export.rs"]
mod sequence_export;

#[cfg(any(target_os = "ios", target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
#[path = "preview_export_frame.rs"]
mod export_frame;

#[cfg(any(target_os = "ios", target_os = "android"))]
#[path = "mobile_sequence_export.rs"]
mod mobile_sequence_export;

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
#[path = "export_task.rs"]
pub(crate) mod export;

#[cfg(any(test, target_os = "macos", windows, target_os = "ios", target_os = "android"))]
#[path = "mask_tracking.rs"]
pub(crate) mod mask_tracking;

#[cfg(test)]
#[path = "preview_tests.rs"]
mod preview_tests;
