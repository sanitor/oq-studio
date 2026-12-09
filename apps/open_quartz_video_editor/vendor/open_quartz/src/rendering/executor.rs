use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use crate::evaluation::{ExecutionCommand, FrameResult};
use crate::compiler::{ExecutionPlan, NodeExecutionPlan};
use crate::compiler::shader::compiler::BindingDescriptor;
use crate::project::model::{Graph, SdkError, SdkErrorCode, TextureFilter, TextureWrap};

use super::{GpuBackend, RenderTarget, TextureFormat, TextureHandle};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuExecutionError {
    pub node_id: Option<String>,
    pub message: String,
}

impl GpuExecutionError {
    fn for_node(node_id: &str, message: impl Into<String>) -> Self {
        Self {
            node_id: Some(node_id.to_owned()),
            message: message.into(),
        }
    }
}

impl fmt::Display for GpuExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.node_id {
            Some(node_id) => write!(formatter, "GPU node {node_id}: {}", self.message),
            None => formatter.write_str(&self.message),
        }
    }
}

impl std::error::Error for GpuExecutionError {}

pub struct GpuOutput<'a> {
    pub texture: &'a wgpu::Texture,
    pub view: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
}

#[derive(Clone)]
pub struct GpuOutputHandle {
    pub texture: Arc<wgpu::Texture>,
    pub view: Arc<wgpu::TextureView>,
    pub sampler: Arc<wgpu::Sampler>,
    /// Retains the external resource owner; cloning the texture alone is insufficient.
    pub lease: Option<Arc<dyn std::any::Any + Send + Sync>>,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
}

#[derive(Clone)]
struct NodeGpuResources {
    fragment_code: Arc<str>,
    width: u32,
    height: u32,
    format: TextureFormat,
    bindings: Arc<Vec<BindingDescriptor>>,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    static_buffer: Option<(u32, wgpu::Buffer)>,
    uniform_buffers: HashMap<String, wgpu::Buffer>,
    uniform_values: HashMap<String, Arc<[f32]>>,
    builtin_resolution: bool,
    targets: Vec<RenderTarget>,
    sampler: Arc<wgpu::Sampler>,
    output_index: usize,
}

impl NodeGpuResources {
    fn matches(&self, plan: &NodeExecutionPlan) -> bool {
        let Some(shader) = plan.gpu_program() else {
            return false;
        };
        let Some(target) = &plan.target else {
            return false;
        };
        self.fragment_code.as_ref() == shader.full_fragment_code
            && self.format == target_format(target.format)
    }

    fn output(&self) -> &RenderTarget {
        &self.targets[self.output_index]
    }
}

/// Native `wgpu` executor for the shared Rust execution plan.
///
/// It owns only GPU resources and command encoding. Graph scheduling, dirty
/// propagation, uniforms, and feedback indices remain in `GraphEvaluator`.
pub struct GpuExecutor {
    backend: Arc<GpuBackend>,
    nodes: HashMap<String, NodeGpuResources>,
    renderer_sources: HashMap<String, String>,
    textures: HashMap<String, TextureHandle>,
    sampling: HashMap<String, (TextureFilter, TextureWrap, Arc<wgpu::Sampler>)>,
    output_domains: HashMap<String, crate::operators::ColorDomain>,
    #[cfg(any(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"), all(windows, feature = "native-video-precise-d3d12")))]
    camera_logs: HashMap<String, crate::operators::CameraLog>,
}

impl GpuExecutor {
    pub fn new(backend: Arc<GpuBackend>) -> Self {
        Self {
            backend,
            nodes: HashMap::new(),
            renderer_sources: HashMap::new(),
            textures: HashMap::new(),
            sampling: HashMap::new(),
            output_domains: HashMap::new(),
            #[cfg(any(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"), all(windows, feature = "native-video-precise-d3d12")))]
            camera_logs: HashMap::new(),
        }
    }
    fn resolve_source<'a>(&'a self, mut node_id: &'a str) -> Option<&'a str> {
        for _ in 0..=self.renderer_sources.len() {
            let Some(source) = self.renderer_sources.get(node_id) else { return Some(node_id); };
            node_id = source;
        }
        None
    }


    pub fn backend(&self) -> &Arc<GpuBackend> {
        &self.backend
    }

    pub fn output_domain(&self, node_id: &str) -> crate::operators::ColorDomain {
        self.output_domains.get(node_id).copied().unwrap_or(crate::operators::ColorDomain::LegacySrgb)
    }

    /// Apply output sampling policy from source nodes, including externally uploaded textures.
    pub fn sync_sampling(&mut self, graph: &Graph) {
        self.sampling.retain(|id, _| {
            graph.nodes.iter().any(|node| {
                node.id == *id && (node.data.tex_filter.is_some() || node.data.tex_wrap.is_some())
            })
        });
        for node in &graph.nodes {
            if node.data.tex_filter.is_none() && node.data.tex_wrap.is_none() {
                continue;
            }
            let filter = node.data.tex_filter.unwrap_or(TextureFilter::Linear);
            let wrap = node.data.tex_wrap.unwrap_or(TextureWrap::Clamp);
            if self
                .sampling
                .get(&node.id)
                .is_some_and(|(old_filter, old_wrap, _)| *old_filter == filter && *old_wrap == wrap)
            {
                continue;
            }
            let sampler = self
                .sampling
                .values()
                .find(|(f, w, _)| *f == filter && *w == wrap)
                .map(|(_, _, sampler)| sampler.clone())
                .unwrap_or_else(|| {
                    let address_mode = match wrap {
                        TextureWrap::Clamp => wgpu::AddressMode::ClampToEdge,
                        TextureWrap::Repeat => wgpu::AddressMode::Repeat,
                        TextureWrap::Mirror => wgpu::AddressMode::MirrorRepeat,
                    };
                    let filter_mode = match filter {
                        TextureFilter::Linear => wgpu::FilterMode::Linear,
                        TextureFilter::Nearest => wgpu::FilterMode::Nearest,
                    };
                    Arc::new(
                        self.backend
                            .device
                            .create_sampler(&wgpu::SamplerDescriptor {
                                label: Some("open-quartz-source-sampling"),
                                address_mode_u: address_mode,
                                address_mode_v: address_mode,
                                address_mode_w: address_mode,
                                mag_filter: filter_mode,
                                min_filter: filter_mode,
                                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                                ..Default::default()
                            }),
                    )
                });
            self.sampling
                .insert(node.id.clone(), (filter, wrap, sampler));
        }
    }

    pub fn upload_rgba(
        &mut self,
        node_id: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), GpuExecutionError> {
        let recreate = self.textures.get(node_id).map_or(true, |texture| {
            texture.width != width
                || texture.height != height
                || texture.format != TextureFormat::Rgba8Unorm
        });
        if recreate {
            self.textures.insert(
                node_id.to_owned(),
                self.backend
                    .create_texture(width, height, TextureFormat::Rgba8Unorm),
            );
        }
        let texture = self
            .textures
            .get(node_id)
            .expect("texture was inserted above");
        self.backend
            .upload_rgba(texture, rgba)
            .map_err(|message| GpuExecutionError::for_node(node_id, message))
    }

    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"))]
    pub fn upload_videotoolbox(
        &mut self,
        node_id: &str,
        frame: &oq_media::VideoToolboxFrame,
    ) -> Result<(), GpuExecutionError> {
        if self.try_upload_videotoolbox(node_id, frame)? { Ok(()) }
        else { Err(GpuExecutionError::for_node(node_id, "VideoToolbox import credits exhausted")) }
    }

    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"))]
    pub(crate) fn prepare_video_texture(&mut self, node_id: &str, width: u32, height: u32) -> Result<bool, GpuExecutionError> {
        if self.video_texture_matches(node_id, width, height) { return Ok(true); }
        let Some(texture) = self.backend.try_create_video_texture(width, height, self.video_texture_format(node_id))
            .map_err(|message| GpuExecutionError::for_node(node_id, message))? else { return Ok(false); };
        self.textures.insert(node_id.to_owned(), texture);
        Ok(true)
    }

    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"))]
    fn video_texture_matches(&self, node_id: &str, width: u32, height: u32) -> bool {
        self.textures.get(node_id).is_some_and(|texture| {
            texture.width == width && texture.height == height && texture.format == self.video_texture_format(node_id)
                && texture.lease.as_ref().is_some_and(|lease| lease.is::<crate::resources::FrameCredit>())
        })
    }

    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"))]
    pub(crate) fn try_upload_videotoolbox(
        &mut self,
        node_id: &str,
        frame: &oq_media::VideoToolboxFrame,
    ) -> Result<bool, GpuExecutionError> {
        let (width, height) = (frame.width(), frame.height());
        let limit = self.backend.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(GpuExecutionError::for_node(node_id, "invalid video dimensions"));
        }
        let camera = self.camera_logs.get(node_id).copied();
        let recreate = !self.video_texture_matches(node_id, width, height);
        if recreate {
            // Keep the previous graph input intact if another session consumes
            // the shared credit between preflight and the atomic reservation.
            let Some(texture) = self.backend.try_create_video_texture(width, height, self.video_texture_format(node_id))
                .map_err(|message| GpuExecutionError::for_node(node_id, message))? else { return Ok(false); };
            let uploaded = self.backend.try_upload_camera_frame(frame, &texture, camera)
                .map_err(|message| GpuExecutionError::for_node(node_id, message))?;
            if uploaded { self.textures.insert(node_id.to_owned(), texture); }
            Ok(uploaded)
        } else {
            let texture = self.textures.get(node_id).expect("texture exists when not recreated");
            self.backend.try_upload_camera_frame(frame, texture, camera)
                .map_err(|message| GpuExecutionError::for_node(node_id, message))
        }
    }

    #[cfg(any(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"), all(windows, feature = "native-video-precise-d3d12")))]
    fn video_texture_format(&self, node_id: &str) -> TextureFormat {
        match self.output_domains.get(node_id) {
            Some(crate::operators::ColorDomain::AcesCgLinear) => TextureFormat::Rgba16Float,
            _ => TextureFormat::Rgba8Unorm,
        }
    }

    #[cfg(windows)]
    pub fn upload_d3d12_yuv(
        &mut self,
        node_id: &str,
        frame: &super::D3d12VideoFrame,
    ) -> Result<(), GpuExecutionError> {
        #[cfg(feature = "native-video-precise-d3d12")]
        let format = if frame.exact_color.is_some() {
            self.video_texture_format(node_id)
        } else {
            TextureFormat::Rgba8Unorm
        };
        #[cfg(not(feature = "native-video-precise-d3d12"))]
        let format = TextureFormat::Rgba8Unorm;
        let recreate = self.textures.get(node_id).is_none_or(|texture| {
            texture.width != frame.width
                || texture.height != frame.height
                || texture.format != format
        });
        if recreate {
            self.textures.insert(
                node_id.to_owned(),
                self.backend
                    .create_texture(frame.width, frame.height, format),
            );
        }
        let texture = self.textures.get(node_id).ok_or_else(|| {
            GpuExecutionError::for_node(node_id, "video texture allocation failed")
        })?;
        #[cfg(feature = "native-video-precise-d3d12")]
        let camera = self.camera_logs.get(node_id).copied();
        #[cfg(not(feature = "native-video-precise-d3d12"))]
        let camera = None;
        self.backend
            .upload_d3d12_video(frame, texture, camera)
            .map_err(|message| GpuExecutionError::for_node(node_id, message))
    }

    pub fn register_external_texture(
        &mut self,
        node_id: &str,
        texture: GpuOutputHandle,
    ) -> Result<(), GpuExecutionError> {
        if node_id.is_empty() || texture.width == 0 || texture.height == 0 {
            return Err(GpuExecutionError::for_node(
                node_id,
                "external texture requires a node ID and non-zero dimensions",
            ));
        }
        self.textures.insert(
            node_id.to_owned(),
            TextureHandle {
                texture: texture.texture,
                view: texture.view,
                sampler: texture.sampler,
                lease: texture.lease,
                width: texture.width,
                height: texture.height,
                format: texture.format,
            },
        );
        Ok(())
    }

    pub fn remove_texture(&mut self, node_id: &str) {
        self.textures.remove(node_id);
        self.renderer_sources.retain(|_, source| source != node_id);
    }

    pub fn output_texture(&self, node_id: &str) -> Option<GpuOutput<'_>> {
        let resolved = self.resolve_source(node_id)?;
        if let Some(resources) = self.nodes.get(resolved) {
            let target = resources.output();
            return Some(GpuOutput {
                texture: target.texture.as_ref(),
                view: target.view.as_ref(),
                sampler: self
                    .sampling
                    .get(resolved)
                    .map(|(_, _, sampler)| sampler.as_ref())
                    .unwrap_or(resources.sampler.as_ref()),
                width: target.width,
                height: target.height,
                format: target.format,
            });
        }
        self.textures.get(resolved).map(|texture| GpuOutput {
            texture: texture.texture.as_ref(),
            view: texture.view.as_ref(),
            sampler: self
                .sampling
                .get(resolved)
                .map(|(_, _, sampler)| sampler.as_ref())
                .unwrap_or(texture.sampler.as_ref()),
            width: texture.width,
            height: texture.height,
            format: texture.format,
        })
    }

    pub fn output_handle(&self, node_id: &str) -> Option<GpuOutputHandle> {
        let resolved = self.resolve_source(node_id)?;
        if let Some(resources) = self.nodes.get(resolved) {
            let target = resources.output();
            return Some(GpuOutputHandle {
                texture: target.texture.clone(),
                view: target.view.clone(),
                sampler: self
                    .sampling
                    .get(resolved)
                    .map(|(_, _, sampler)| sampler)
                    .unwrap_or(&resources.sampler)
                    .clone(),
                width: target.width,
                height: target.height,
                format: target.format,
                lease: target.lease.clone(),
            });
        }
        self.textures.get(resolved).map(|texture| GpuOutputHandle {
            texture: texture.texture.clone(),
            view: texture.view.clone(),
            sampler: self
                .sampling
                .get(resolved)
                .map(|(_, _, sampler)| sampler)
                .unwrap_or(&texture.sampler)
                .clone(),
            width: texture.width,
            height: texture.height,
            format: texture.format,
            lease: texture.lease.clone(),
        })
    }

    pub async fn read_output_rgba(&self, node_id: &str) -> Result<Vec<u8>, GpuExecutionError> {
        let output = self.output_texture(node_id).ok_or_else(|| {
            GpuExecutionError::for_node(node_id, "output has no native GPU texture")
        })?;
        Self::map_readback_result(
            node_id,
            self.backend
                .read_texture_rgba(output.texture, output.width, output.height)
                .await,
        )
    }

    fn map_readback_result(
        node_id: &str,
        result: Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, GpuExecutionError> {
        match result {
            Ok(rgba) => Ok(rgba),
            Err(message) => Err(GpuExecutionError::for_node(node_id, message)),
        }
    }

    /// Synchronize pipelines and targets with a new plan while preserving
    /// resources whose shader and target descriptor did not change.
    pub fn sync_plan(&mut self, plan: &ExecutionPlan) -> Result<(), GpuExecutionError> {
        *self = self.prepare_plan(plan)?;
        Ok(())
    }

    pub(crate) fn prepare_plan(&self, plan: &ExecutionPlan) -> Result<Self, GpuExecutionError> {
        self.try_prepare_plan(plan, &HashMap::new())?.ok_or_else(|| GpuExecutionError {
            node_id: None,
            message: "graph render targets temporarily exceed available shared frame credits".into(),
        })
    }

    /// Reserve the actual graph surfaces before decoding sources. Metadata sizes
    /// override resident inputs and propagate through every auto-sized target.
    /// False is temporary fullness; an impossible graph minimum is an error.
    /// On false/error the active graph and all of its resources remain intact.
    pub fn try_prepare_targets(
        &mut self,
        plan: &ExecutionPlan,
        source_sizes: &HashMap<String, (u32, u32)>,
    ) -> Result<bool, GpuExecutionError> {
        let Some(staged) = self.try_prepare_frame_target_plan(plan, source_sizes)? else { return Ok(false); };
        self.commit_frame_targets(staged)?;
        Ok(true)
    }

    /// Install only graph surfaces/pipelines, preserving source registrations
    /// uploaded since reservation and feedback advanced by intervening frames.
    pub(crate) fn commit_frame_targets(&mut self, mut staged: Self) -> Result<(), GpuExecutionError> {
        if !Arc::ptr_eq(&self.backend, &staged.backend) {
            return Err(GpuExecutionError {
                node_id: None,
                message: "Prepared frame targets belong to another render device".into(),
            });
        }
        for (id, resources) in &mut staged.nodes {
            if let Some(active) = self.nodes.get(id) {
                if resources.fragment_code == active.fragment_code
                    && resources.targets.len() == active.targets.len()
                    && resources.targets.iter().zip(&active.targets)
                        .all(|(target, active)| Arc::ptr_eq(&target.texture, &active.texture))
                {
                    resources.output_index = active.output_index;
                }
            }
        }
        self.nodes = staged.nodes;
        Ok(())
    }

    pub(crate) fn try_prepare_frame_target_plan(
        &self,
        plan: &ExecutionPlan,
        source_sizes: &HashMap<String, (u32, u32)>,
    ) -> Result<Option<Self>, GpuExecutionError> {
        let Some(mut staged) = self.try_prepare_plan(plan, source_sizes)? else { return Ok(None); };
        // Target reservations must not pin obsolete inputs while the decoder
        // replaces them, or overwrite newly registered sources at activation.
        staged.textures.clear();
        staged.renderer_sources.clear();
        staged.sampling.clear();
        Ok(Some(staged))
    }

    pub(crate) fn try_prepare_plan(
        &self,
        plan: &ExecutionPlan,
        source_sizes: &HashMap<String, (u32, u32)>,
    ) -> Result<Option<Self>, GpuExecutionError> {
        let mut staged = Self {
            backend: self.backend.clone(),
            nodes: self.nodes.clone(),
            renderer_sources: self.renderer_sources.clone(),
            textures: self.textures.clone(),
            sampling: self.sampling.clone(),
            output_domains: self.output_domains.clone(),
            #[cfg(any(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"), all(windows, feature = "native-video-precise-d3d12")))]
            camera_logs: self.camera_logs.clone(),
        };
        if !staged.sync_plan_in_place(plan, source_sizes)? { return Ok(None); }
        Ok(Some(staged))
    }

    fn sync_plan_in_place(
        &mut self,
        plan: &ExecutionPlan,
        source_sizes: &HashMap<String, (u32, u32)>,
    ) -> Result<bool, GpuExecutionError> {
        self.output_domains = plan.nodes.iter().map(|node| (node.id.clone(), node.output_domain)).collect();
        #[cfg(any(all(any(target_os = "macos", target_os = "ios"), feature = "native-video"), all(windows, feature = "native-video-precise-d3d12")))]
        { self.camera_logs = plan.nodes.iter().filter_map(|node| node.camera_log.map(|profile| (node.id.clone(), profile))).collect(); }
        let mut sizes = source_sizes.clone();
        let mut descriptors = HashMap::new();
        let (mut total_surfaces, mut total_bytes) = (0usize, 0u64);
        for node in &plan.nodes {
            if let Some(error) = node.validation_errors.first() {
                return Err(GpuExecutionError::for_node(&node.id, error.message.clone()));
            }
        }
        for node in &plan.nodes {
            if node.gpu_program().is_none() {
                if !sizes.contains_key(&node.id) {
                    let size = node.upstream.values().find_map(|source| sizes.get(source).copied())
                        .or_else(|| self.output_texture(&node.id).map(|output| (output.width, output.height)));
                    if let Some(size) = size { sizes.insert(node.id.clone(), size); }
                }
                continue;
            }
            if let Some(error) = node.validation_errors.first() {
                return Err(GpuExecutionError::for_node(&node.id, error.message.clone()));
            }
            let target = node.target.as_ref().ok_or_else(|| {
                GpuExecutionError::for_node(&node.id, "shader execution plan has no target")
            })?;
            let (width, height) = target.size_source.as_ref()
                .and_then(|source| sizes.get(source).copied()
                    .or_else(|| self.textures.get(source).map(|texture| (texture.width, texture.height))))
                .unwrap_or((target.width, target.height));
            let limit = self.backend.device.limits().max_texture_dimension_2d;
            if width == 0 || height == 0 || width > limit || height > limit {
                return Err(GpuExecutionError::for_node(&node.id,
                    format!("invalid render target dimensions {width}x{height}; maximum dimension is {limit}")));
            }
            let format = target_format(target.format);
            let count = if node.feedback { 2 } else { 1 };
            let bytes = u64::from(width) * u64::from(height) * format.bytes_per_pixel();
            total_surfaces = total_surfaces.checked_add(count).ok_or_else(||
                GpuExecutionError::for_node(&node.id, "graph surface count overflow"))?;
            total_bytes = bytes.checked_mul(count as u64).and_then(|bytes| total_bytes.checked_add(bytes))
                .ok_or_else(|| GpuExecutionError::for_node(&node.id, "graph surface byte count overflow"))?;
            sizes.insert(node.id.clone(), (width, height));
            descriptors.insert(node.id.as_str(), (width, height, format, count, bytes));
        }
        let budget = self.backend.frame_budget();
        budget.validate_working_set(total_surfaces, total_bytes)
            .map_err(|message| GpuExecutionError { node_id: None, message })?;

        // Reserve every missing allocation before creating even the first GPU
        // target. Failed reservations drop together without changing the graph.
        let mut reserved = HashMap::new();
        for node in plan.nodes.iter().filter(|node| node.gpu_program().is_some()) {
            let &(width, height, format, count, bytes) = &descriptors[node.id.as_str()];
            let reusable = self.nodes.get(&node.id).is_some_and(|resources| {
                resources.width == width && resources.height == height
                    && resources.format == format && resources.targets.len() == count
            });
            if reusable { continue; }
            let mut credits = Vec::with_capacity(count);
            for _ in 0..count {
                let Some(credit) = self.backend.acquire_texture_credit(&budget, bytes)
                    .map_err(|message| GpuExecutionError::for_node(&node.id, message))?
                    else { return Ok(false); };
                credits.push(credit);
            }
            reserved.insert(node.id.as_str(), credits);
        }
        let shader_ids = plan
            .nodes
            .iter()
            .filter(|node| node.gpu_program().is_some())
            .map(|node| node.id.as_str())
            .collect::<HashSet<_>>();
        self.nodes
            .retain(|node_id, _| shader_ids.contains(node_id.as_str()));
        self.renderer_sources.clear();
        for node in &plan.nodes {
            let source = node.alias_source().or_else(|| {
                (node.node_type == crate::project::NodeType::Renderer && node.gpu_program().is_none())
                    .then(|| node.upstream.values().next().map(String::as_str)).flatten()
            });
            if let Some(source) = source { self.renderer_sources.insert(node.id.clone(), source.into()); }
        }
        if self.renderer_sources.keys().any(|id| self.resolve_source(id).is_none()) {
            return Err(GpuExecutionError { node_id: None, message: "GPU output alias cycle".into() });
        }

        for node in plan.nodes.iter().filter(|node| node.gpu_program().is_some()) {
            let &(width, height, format, _, _) = &descriptors[node.id.as_str()];
            if !reserved.contains_key(node.id.as_str()) {
                if let Some(resources) = self.nodes.get_mut(&node.id).filter(|resources| resources.matches(node)) {
                    resources.builtin_resolution = node.builtin_ports.iter().any(|name| name == "iResolution");
                    continue;
                }
            }
            let targets = if let Some(credits) = reserved.remove(node.id.as_str()) {
                credits.into_iter().map(|credit| self.backend.create_frame_target(width, height, format, credit)
                    .map_err(|message| GpuExecutionError::for_node(&node.id, message)))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                self.nodes[&node.id].targets.clone()
            };
            if let Some(resources) = self.nodes.get_mut(&node.id)
                .filter(|resources| resources.matches(node))
            {
                resources.builtin_resolution = node.builtin_ports.iter().any(|name| name == "iResolution");
                let changed = resources.width != width || resources.height != height
                    || resources.targets.len() != targets.len();
                resources.targets = targets;
                resources.width = width;
                resources.height = height;
                if changed { resources.output_index = 0; }
            } else {
                let resources = self.create_node_resources_with_targets(node, width, height, targets)?;
                self.nodes.insert(node.id.clone(), resources);
            }
        }
        Ok(true)
    }

    pub fn execute(
        &mut self,
        plan: &ExecutionPlan,
        frame: &FrameResult,
    ) -> Result<(), GpuExecutionError> {
        self.execute_commands(plan, &frame.commands)
    }

    pub fn execute_commands(
        &mut self,
        plan: &ExecutionPlan,
        commands: &[ExecutionCommand],
    ) -> Result<(), GpuExecutionError> {
        self.sync_plan(plan)?;
        let mut encoder =
            self.backend
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("open-quartz-frame"),
                });
        let mut encoded_gpu_work = false;

        for command in commands {
            match command.kind.as_str() {
                "shader" | "constant" | "operator" | "display" => {
                    let parameters = if command.kind == "operator" {
                        Some(&plan.nodes.iter().find(|node| node.id == command.node_id)
                            .and_then(|node| node.structured.as_ref()).ok_or_else(|| GpuExecutionError::for_node(&command.node_id,"operator parameter snapshot is missing"))?.parameters)
                    } else { None };
                    self.encode_shader(&mut encoder, command, parameters)?;
                    encoded_gpu_work = true;
                }
                "renderer" => {
                    let source = command.texture_inputs.values().next().ok_or_else(|| {
                        GpuExecutionError::for_node(
                            &command.node_id,
                            "renderer has no connected texture input",
                        )
                    })?;
                    self.output_texture(source).ok_or_else(|| {
                        GpuExecutionError::for_node(
                            &command.node_id,
                            format!("renderer source {source} has no GPU output"),
                        )
                    })?;
                    self.renderer_sources
                        .insert(command.node_id.clone(), source.clone());
                }
                "math" | "alias" => {}
                "inference" => {
                    return Err(GpuExecutionError::for_node(
                        &command.node_id,
                        "Inference GPU execution belongs to the inference adapter and is not connected yet",
                    ));
                }
                other => {
                    return Err(GpuExecutionError::for_node(
                        &command.node_id,
                        format!("unsupported execution command {other}"),
                    ));
                }
            }
        }

        if encoded_gpu_work {
            self.backend.queue.submit([encoder.finish()]);
            // On non-Metal backends native aliases cannot carry Rust owners.
            // Retain frame leases through the last submitted graph use as well.
            #[cfg(not(target_os = "macos"))]
            {
                let leases = self.nodes.values().flat_map(|node| node.targets.iter())
                    .filter_map(|target| target.lease.clone())
                    .chain(self.textures.values().filter_map(|texture| texture.lease.clone()))
                    .collect::<Vec<_>>();
                self.backend.queue.on_submitted_work_done(move || drop(leases));
            }
        }
        Ok(())
    }

    pub fn output_target(&self, node_id: &str) -> Option<&RenderTarget> {
        let resolved = self.resolve_source(node_id)?;
        self.nodes.get(resolved).map(NodeGpuResources::output)
    }

    fn sampled_texture(
        &self,
        node_id: &str,
    ) -> Option<(Arc<wgpu::TextureView>, Arc<wgpu::Sampler>)> {
        let resolved = self.resolve_source(node_id)?;
        if let Some(resources) = self.nodes.get(resolved) {
            return Some((
                resources.output().view.clone(),
                self.sampling
                    .get(resolved)
                    .map(|(_, _, sampler)| sampler)
                    .unwrap_or(&resources.sampler)
                    .clone(),
            ));
        }
        self.textures.get(resolved).map(|texture| {
            (
                texture.view.clone(),
                self.sampling
                    .get(resolved)
                    .map(|(_, _, sampler)| sampler)
                    .unwrap_or(&texture.sampler)
                    .clone(),
            )
        })
    }

    fn create_node_resources_with_targets(
        &self,
        plan: &NodeExecutionPlan,
        width: u32,
        height: u32,
        targets: Vec<RenderTarget>,
    ) -> Result<NodeGpuResources, GpuExecutionError> {
        let shader = plan.gpu_program().expect("filtered GPU program plan");
        let target = plan.target.as_ref().ok_or_else(|| {
            GpuExecutionError::for_node(&plan.id, "shader execution plan has no target")
        })?;
        if !shader.external_texture_bindings.is_empty() {
            return Err(GpuExecutionError::for_node(
                &plan.id,
                "native external video textures are not available before the media adapter stage",
            ));
        }
        let format = target_format(target.format);
        if format == TextureFormat::Rgba32Float
            && !self
                .backend
                .supported_features()
                .contains(wgpu::Features::FLOAT32_FILTERABLE)
        {
            return Err(GpuExecutionError::for_node(
                &plan.id,
                "rgba32float sampling requires FLOAT32_FILTERABLE on this adapter",
            ));
        }

        let shared = super::pipeline_cache::prepare_pipeline(&self.backend, shader, format, plan.output_domain)?;

        let uniform_buffers = shader
            .bindings
            .iter()
            .filter(|binding| binding.kind == "uniform")
            .map(|binding| {
                let size = uniform_size(binding.wgsl_type.as_deref().unwrap_or("f32"));
                let buffer = self.backend.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("open-quartz-uniform"),
                    size,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                (binding.name.clone(), buffer)
            })
            .collect();
        let sampler = Arc::new(
            self.backend
                .device
                .create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("open-quartz-node-sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    address_mode_w: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                    ..Default::default()
                }),
        );

        Ok(NodeGpuResources {
            fragment_code: Arc::from(shader.full_fragment_code.as_str()),
            width,
            height,
            format,
            bindings: Arc::new(shader.bindings.clone()),
            bind_group_layout: shared.layout,
            pipeline: shared.pipeline,
            static_buffer: shared.static_buffer,
            uniform_buffers,
            uniform_values: HashMap::new(),
            builtin_resolution: plan.builtin_ports.iter().any(|name| name == "iResolution"),
            targets,
            sampler,
            output_index: 0,
        })
    }

    fn encode_shader(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        command: &ExecutionCommand,
        parameters: Option<&BTreeMap<String, Vec<f32>>>,
    ) -> Result<(), GpuExecutionError> {
        let mut sampled = BTreeMap::<String, (Arc<wgpu::TextureView>, Arc<wgpu::Sampler>)>::new();
        for (name, source_id) in &command.texture_inputs {
            let (view, sampler) = self.sampled_texture(source_id).ok_or_else(|| {
                GpuExecutionError::for_node(
                    &command.node_id,
                    format!("texture input {name} references unavailable source {source_id}"),
                )
            })?;
            sampled.insert(name.clone(), (view, sampler));
        }

        let resources = self.nodes.get_mut(&command.node_id).ok_or_else(|| {
            GpuExecutionError::for_node(&command.node_id, "shader GPU resources are missing")
        })?;
        let read_index = command.feedback_read_index.map(usize::from);
        let write_index = command.feedback_write_index.map(usize::from).unwrap_or(0);
        if let Some(index) = read_index {
            let target = resources.targets.get(index).ok_or_else(|| {
                GpuExecutionError::for_node(&command.node_id, "invalid feedback read index")
            })?;
            sampled.insert(
                "previousFrame".to_owned(),
                (target.view.clone(), resources.sampler.clone()),
            );
            if command.clear_feedback {
                clear_target(encoder, target);
            }
        }

        for (name, values) in parameters.unwrap_or(&command.uniforms) {
            let Some(buffer) = resources.uniform_buffers.get(name) else {
                continue;
            };
            let wgsl_type = resources
                .bindings
                .iter()
                .find(|binding| binding.name == *name)
                .and_then(|binding| binding.wgsl_type.as_deref())
                .unwrap_or("f32");
            let resolution = [resources.width as f32, resources.height as f32, 1.0];
            let values = if resources.builtin_resolution && name == "iResolution" {
                resolution.as_slice()
            } else {
                values.as_slice()
            };
            if command.kind == "operator" && resources.uniform_values.get(name).is_some_and(|previous| previous.as_ref() == values) { continue; }
            let bytes = pack_uniform(wgsl_type, values);
            self.backend.queue.write_buffer(buffer, 0, &bytes);
            if command.kind == "operator" { resources.uniform_values.insert(name.clone(), Arc::from(values)); }
            self.backend.runtime_counters.uniform_writes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        let mut entries = resources
            .bindings
            .iter()
            .map(|binding| bind_group_entry(binding, resources, &sampled))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some((binding, buffer)) = &resources.static_buffer {
            entries.push(wgpu::BindGroupEntry { binding: *binding, resource: buffer.as_entire_binding() });
        }
        let bind_group = self
            .backend
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("open-quartz-node-bind-group"),
                layout: &resources.bind_group_layout,
                entries: &entries,
            });
        let target = resources.targets.get(write_index).ok_or_else(|| {
            GpuExecutionError::for_node(&command.node_id, "invalid feedback write index")
        })?;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("open-quartz-node-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&resources.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        resources.output_index = write_index;
        self.backend.runtime_counters.draws.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if command.kind == "operator" {
            self.backend.runtime_counters.operator_draws.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }
}

impl crate::evaluation::GpuFacade for GpuExecutor {
    fn execute(
        &mut self,
        plan: &ExecutionPlan,
        commands: &[ExecutionCommand],
    ) -> Result<(), SdkError> {
        self.execute_commands(plan, commands).map_err(|error| {
            let sdk_error = SdkError::new(SdkErrorCode::InvalidResource, error.message);
            match error.node_id {
                Some(node_id) => sdk_error.for_node(node_id),
                None => sdk_error,
            }
        })
    }
}

pub(crate) fn target_format(format: crate::compiler::TargetFormat) -> TextureFormat {
    match format {
        crate::compiler::TargetFormat::Rgba8Unorm => TextureFormat::Rgba8Unorm,
        crate::compiler::TargetFormat::Rgba16Float => TextureFormat::Rgba16Float,
        crate::compiler::TargetFormat::Rgba32Float => TextureFormat::Rgba32Float,
    }
}

pub(crate) fn binding_layout_entry(
    binding: &BindingDescriptor,
) -> Result<wgpu::BindGroupLayoutEntry, GpuExecutionError> {
    let ty = match binding.kind.as_str() {
        "uniform" => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        "texture" => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        "sampler" => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        "externalTexture" => {
            return Err(GpuExecutionError {
                node_id: None,
                message: "native external textures require the media adapter".to_owned(),
            });
        }
        other => {
            return Err(GpuExecutionError {
                node_id: None,
                message: format!("unsupported shader binding kind {other}"),
            });
        }
    };
    Ok(wgpu::BindGroupLayoutEntry {
        binding: binding.binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    })
}

fn bind_group_entry<'a>(
    binding: &BindingDescriptor,
    resources: &'a NodeGpuResources,
    sampled: &'a BTreeMap<String, (Arc<wgpu::TextureView>, Arc<wgpu::Sampler>)>,
) -> Result<wgpu::BindGroupEntry<'a>, GpuExecutionError> {
    let resource = match binding.kind.as_str() {
        "uniform" => resources
            .uniform_buffers
            .get(&binding.name)
            .map(wgpu::Buffer::as_entire_binding)
            .ok_or_else(|| GpuExecutionError {
                node_id: None,
                message: format!("uniform buffer {} is missing", binding.name),
            })?,
        "texture" => sampled
            .get(&binding.name)
            .map(|(view, _)| wgpu::BindingResource::TextureView(view))
            .ok_or_else(|| GpuExecutionError {
                node_id: None,
                message: format!("texture binding {} is missing", binding.name),
            })?,
        "sampler" => {
            let texture_name = binding
                .name
                .strip_suffix("Sampler")
                .unwrap_or(&binding.name);
            sampled
                .get(texture_name)
                .map(|(_, sampler)| wgpu::BindingResource::Sampler(sampler))
                .ok_or_else(|| GpuExecutionError {
                    node_id: None,
                    message: format!("sampler binding {} is missing", binding.name),
                })?
        }
        other => {
            return Err(GpuExecutionError {
                node_id: None,
                message: format!("unsupported bind group resource {other}"),
            });
        }
    };
    Ok(wgpu::BindGroupEntry {
        binding: binding.binding,
        resource,
    })
}

fn clear_target(encoder: &mut wgpu::CommandEncoder, target: &RenderTarget) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("open-quartz-feedback-clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn uniform_size(wgsl_type: &str) -> u64 {
    match wgsl_type {
        "vec2f" | "vec2i" | "vec2u" => 8,
        "vec3f" | "vec3i" | "vec3u" | "vec4f" | "vec4i" | "vec4u" => 16,
        "mat2x2f" => 16,
        "mat3x3f" => 48,
        "mat4x4f" => 64,
        _ => 4,
    }
}

fn pack_uniform(wgsl_type: &str, values: &[f32]) -> Vec<u8> {
    let size = uniform_size(wgsl_type) as usize;
    let mut bytes = vec![0; size];
    let integer = wgsl_type == "i32" || wgsl_type.ends_with('i');
    let unsigned = wgsl_type.ends_with('u') || wgsl_type == "u32";
    if wgsl_type == "mat3x3f" {
        for column in 0..3 {
            for row in 0..3 {
                let value = values.get(column * 3 + row).copied().unwrap_or_default();
                bytes[column * 16 + row * 4..column * 16 + row * 4 + 4]
                    .copy_from_slice(&value.to_le_bytes());
            }
        }
        return bytes;
    }
    for (index, value) in values.iter().copied().take(size / 4).enumerate() {
        let encoded = if integer {
            (value as i32).to_le_bytes()
        } else if unsigned {
            (value as u32).to_le_bytes()
        } else {
            value.to_le_bytes()
        };
        bytes[index * 4..index * 4 + 4].copy_from_slice(&encoded);
    }
    bytes
}

#[cfg(test)]
#[path = "executor_coverage_tests.rs"]
mod coverage_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "structured_operator_tests.rs"]
mod structured_operator_tests;
