use crate::hdr_monitor::DisplayFrame;
use open_quartz::outputs::FrameSnapshotIdentity;
use open_quartz::rendering::{GpuBackend, GpuOutputHandle};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const WIDTH: u32 = 384;
const LEVELS: u32 = 256;
const PLOT_PADDING: u32 = 8;
const PLOT_HEIGHT: u32 = LEVELS + 2 * PLOT_PADDING;
const SHARDS: u32 = 4;
const SAMPLE_ROWS: u32 = 216;
const SUMMARY_SIZE: u64 = 6 * 4;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    RgbHistogram,
    LumaWaveform,
    RgbParade,
    Vectorscope,
}

impl Mode {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::RgbHistogram,
            2 => Self::LumaWaveform,
            3 => Self::RgbParade,
            4 => Self::Vectorscope,
            _ => Self::Off,
        }
    }
}

#[derive(Default)]
pub struct ColorScope {
    mode: Mode,
    generation: u64,
    last_frame: Option<FrameSnapshotIdentity>,
    last_sample: Option<Instant>,
    worker: Option<Worker>,
    busy: bool,
}

struct Worker {
    send: mpsc::SyncSender<(u64, Mode, DisplayFrame)>,
    receive: mpsc::Receiver<(u64, Result<Plot, String>)>,
}

impl Worker {
    fn start(backend: Arc<GpuBackend>) -> Self {
        let (send, jobs) = mpsc::sync_channel::<(u64, Mode, DisplayFrame)>(1);
        let (results, receive) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let gpu = ScopeGpu::new(&backend.device);
            while let Ok((generation, mode, frame)) = jobs.recv() {
                let plot = gpu.render(&backend, mode, frame.output());
                if results.send((generation, plot)).is_err() {
                    break;
                }
            }
        });
        Self { send, receive }
    }
}

pub struct Plot {
    pub texture: wgpu::Texture,
    pub summary: String,
}

impl ColorScope {
    pub fn select(&mut self, mode: Mode) {
        self.mode = mode;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.last_frame = None;
        self.last_sample = None;
    }

    pub fn update(
        &mut self,
        backend: &Arc<GpuBackend>,
        frame: Option<&DisplayFrame>,
    ) -> Option<Result<Plot, String>> {
        let mut result = None;
        if let Some(worker) = &self.worker {
            match worker.receive.try_recv() {
                Ok((generation, plot)) => {
                    self.busy = false;
                    if generation == self.generation {
                        result = Some(plot);
                    }
                }
                Err(mpsc::TryRecvError::Empty) if self.busy => return None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.busy = false;
                    result = Some(Err("Color scope worker stopped".into()));
                }
            }
        }
        if let Some(frame) = frame {
            let now = Instant::now();
            if self.mode != Mode::Off
                && self.last_frame.as_ref() != Some(&frame.identity)
                && self
                    .last_sample
                    .is_none_or(|then| now.duration_since(then) >= Duration::from_millis(125))
            {
                self.last_sample = Some(now);
                self.last_frame = Some(frame.identity.clone());
                let worker = self
                    .worker
                    .get_or_insert_with(|| Worker::start(backend.clone()));
                self.busy = worker
                    .send
                    .try_send((self.generation, self.mode, frame.clone()))
                    .is_ok();
            }
        }
        result
    }
}

struct ScopeGpu {
    layout: wgpu::BindGroupLayout,
    accumulate: wgpu::ComputePipeline,
    summarize: wgpu::ComputePipeline,
    draw: wgpu::ComputePipeline,
    parameters: wgpu::Buffer,
    bins: wgpu::Buffer,
    stats: wgpu::Buffer,
}

impl ScopeGpu {
    fn new(device: &wgpu::Device) -> Self {
        let storage = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let binding_types = [
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            storage,
            storage,
            wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba8Unorm,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
        ];
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Color scope bindings"),
            entries: &std::array::from_fn::<_, 5, _>(|index| wgpu::BindGroupLayoutEntry {
                binding: index as u32,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: binding_types[index],
                count: None,
            }),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Color scope pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Color scope shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("color_scope.wgsl").into()),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        Self {
            layout,
            accumulate: pipeline("accumulate"),
            summarize: pipeline("summarize"),
            draw: pipeline("draw"),
            parameters: buffer(
                "Color scope parameters",
                16,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            bins: buffer(
                "Color scope bins",
                u64::from(WIDTH * LEVELS * SHARDS * 4),
                storage,
            ),
            stats: buffer(
                "Color scope statistics",
                SUMMARY_SIZE,
                storage | wgpu::BufferUsages::COPY_SRC,
            ),
        }
    }

    fn render(
        &self,
        backend: &GpuBackend,
        mode: Mode,
        source: &GpuOutputHandle,
    ) -> Result<Plot, String> {
        let device = &backend.device;
        // Waveform and parade need horizontal coverage in both orientations.
        // Each sample represents one equally sized cell on the frame.
        let sample_width = source.width.min(WIDTH);
        let sample_height = source.height.min(SAMPLE_ROWS);
        let parameters = [mode as u32, sample_width, sample_height, 0];
        let bytes: [u8; 16] = std::array::from_fn(|i| parameters[i / 4].to_le_bytes()[i % 4]);
        backend.queue.write_buffer(&self.parameters, 0, &bytes);

        // Slint may still be drawing the previous plot. Publish an independent
        // texture for each job so mode switches never mutate a visible image.
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Color scope plot"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: PLOT_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            // Slint requires RENDER_ATTACHMENT when importing wgpu textures.
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let plot_view = texture.create_view(&Default::default());
        let resources = [
            wgpu::BindingResource::TextureView(&source.view),
            self.parameters.as_entire_binding(),
            self.bins.as_entire_binding(),
            self.stats.as_entire_binding(),
            wgpu::BindingResource::TextureView(&plot_view),
        ];
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Color scope input and output"),
            layout: &self.layout,
            entries: &std::array::from_fn::<_, 5, _>(|binding| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: resources[binding].clone(),
            }),
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Color scope summary readback"),
            size: SUMMARY_SIZE,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Color scope"),
        });
        encoder.clear_buffer(&self.bins, 0, None);
        encoder.clear_buffer(&self.stats, 0, None);
        for (pipeline, x, y) in [
            (
                &self.accumulate,
                sample_width.div_ceil(8),
                sample_height.div_ceil(8),
            ),
            (&self.summarize, LEVELS / 64, 1),
            (&self.draw, WIDTH / 8, PLOT_HEIGHT / 8),
        ] {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
        encoder.copy_buffer_to_buffer(&self.stats, 0, &readback, 0, SUMMARY_SIZE);
        let submitted = backend.queue.submit([encoder.finish()]);
        if let Some(lease) = source.lease.clone() {
            backend.queue.on_submitted_work_done(move || drop(lease));
        }
        let stats = read_buffer(device, &readback, submitted, |bytes| {
            std::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
        })?;
        Ok(Plot {
            texture,
            summary: summary(mode, stats),
        })
    }
}

fn read_buffer<T>(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    submitted: wgpu::SubmissionIndex,
    read: impl FnOnce(&[u8]) -> T,
) -> Result<T, String> {
    let slice = buffer.slice(..);
    let (done, result) = mpsc::sync_channel(1);
    slice.map_async(wgpu::MapMode::Read, move |mapped| {
        let _ = done.send(mapped);
    });
    let timeout = Duration::from_secs(5);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(timeout),
        })
        .map_err(|error| error.to_string())?;
    result
        .recv_timeout(timeout)
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let mapped = slice
        .get_mapped_range()
        .map_err(|error| error.to_string())?;
    let value = read(&mapped);
    drop(mapped);
    buffer.unmap();
    Ok(value)
}

fn summary(mode: Mode, stats: [u32; 6]) -> String {
    let [r, g, b] = [stats[0] % LEVELS, stats[1] % LEVELS, stats[2] % LEVELS];
    let levels = |axis: usize| (LEVELS - stats[axis * 2], stats[axis * 2 + 1]);
    match mode {
        Mode::RgbHistogram => format!("RGB peak levels · R {r} · G {g} · B {b}"),
        Mode::LumaWaveform => {
            let (min, max) = levels(0);
            format!("Luma levels · {min}–{max}")
        }
        Mode::RgbParade => {
            let (r_min, r_max) = levels(0);
            let (g_min, g_max) = levels(1);
            let (b_min, b_max) = levels(2);
            format!("RGB parade levels · R {r_min}–{r_max} · G {g_min}–{g_max} · B {b_min}–{b_max}")
        }
        Mode::Vectorscope => {
            let (cb_min, cb_max) = levels(0);
            let (cr_min, cr_max) = levels(1);
            let signed = |level: u32| level as i32 - 128;
            format!(
                "Vectorscope · Cb {}–{} · Cr {}–{}",
                signed(cb_min),
                signed(cb_max),
                signed(cr_min),
                signed(cr_max)
            )
        }
        Mode::Off => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_shader_is_valid_wgsl() {
        let source = include_str!("color_scope.wgsl");
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
    }

    #[test]
    #[ignore = "requires the native Studio GPU"]
    fn scopes_preserve_8bit_levels_and_draw_density_and_channel_colors() {
        let (mut bridge, _, _) = crate::preview::PreviewBridge::new().unwrap();
        let backend = &bridge.backend;
        let gpu = ScopeGpu::new(&backend.device);
        let input_width = WIDTH * 2;
        let input_height = 16;
        let format = open_quartz::rendering::TextureFormat::Rgba8Unorm;
        let input = backend.create_texture(input_width, input_height, format);
        let source = GpuOutputHandle {
            texture: input.texture,
            view: input.view,
            sampler: input.sampler,
            lease: None,
            width: input_width,
            height: input_height,
            format,
        };
        // Each sample cell has two pixels. Only the center choice should
        // vote, so the neighboring green pixels must not tint the plot.
        let mut data = [0, 255, 0, 255, 0, 0, 255, 255].repeat((WIDTH * 2) as usize);
        data.extend([0, 255, 0, 255, 255, 0, 0, 255].repeat((WIDTH * (input_height - 2)) as usize));
        backend.queue.write_texture(
            source.texture.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(input_width * 4),
                ..Default::default()
            },
            source.texture.size(),
        );

        let plot = |mode| gpu.render(backend, mode, &source).unwrap();
        let histogram = plot(Mode::RgbHistogram);
        let waveform = plot(Mode::LumaWaveform);
        let parade = plot(Mode::RgbParade);
        let vector = plot(Mode::Vectorscope);
        assert_eq!(histogram.summary, "RGB peak levels · R 255 · G 0 · B 0");
        assert_eq!(waveform.summary, "Luma levels · 18–54");
        assert_eq!(
            parade.summary,
            "RGB parade levels · R 0–255 · G 0–0 · B 0–255"
        );
        assert_eq!(vector.summary, "Vectorscope · Cb -29–127 · Cr -12–127");

        // Read the images back only in this test. Read after all four jobs so
        // accidental reuse of a previously published plot also fails the test.
        let read_pixels = |plot: Plot| {
            assert!(
                slint::Image::try_from(plot.texture.clone()).is_ok(),
                "Slint must import the GPU plot directly"
            );
            let buffer = backend.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Scope test image"),
                size: u64::from(WIDTH * PLOT_HEIGHT * 4),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = backend.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                plot.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        bytes_per_row: Some(WIDTH * 4),
                        ..Default::default()
                    },
                },
                plot.texture.size(),
            );
            let submitted = backend.queue.submit([encoder.finish()]);
            read_buffer(&backend.device, &buffer, submitted, |bytes| bytes.to_vec()).unwrap()
        };
        let pixel = |pixels: &[u8], x, y| -> [u8; 4] {
            let offset = (((y + PLOT_PADDING) * WIDTH + x) * 4) as usize;
            pixels[offset..offset + 4].try_into().unwrap()
        };
        let assert_channel = |scope: &str, pixel: [u8; 4], channel: usize| {
            assert!(pixel[channel] > 80, "{scope}: {pixel:?}");
            assert!(
                pixel[channel] > pixel[(channel + 1) % 3] + 20,
                "{scope}: {pixel:?}"
            );
            assert!(
                pixel[channel] > pixel[(channel + 2) % 3] + 20,
                "{scope}: {pixel:?}"
            );
        };

        let pixels = read_pixels(histogram);
        assert_channel("Histogram red", pixel(&pixels, 383, 24), 0);
        let pixels = read_pixels(waveform);
        let dense = pixel(&pixels, WIDTH / 2, 255 - 54);
        let sparse = pixel(&pixels, WIDTH / 2, 255 - 18);
        let empty = pixel(&pixels, WIDTH / 2, 255 - 40);
        assert!(
            dense[2] > sparse[2] + 15 && sparse[2] > empty[2] + 15,
            "{dense:?} {sparse:?} {empty:?}"
        );
        let pixels = read_pixels(parade);
        assert_channel("Parade red", pixel(&pixels, 64, 0), 0);
        assert_channel("Parade green", pixel(&pixels, 192, 255), 1);
        assert_channel("Parade blue", pixel(&pixels, 320, 0), 2);
        let pixels = read_pixels(vector);
        assert_channel("Vectorscope red", pixel(&pixels, WIDTH / 2 - 29, 0), 0);
        assert_channel("Vectorscope blue", pixel(&pixels, WIDTH / 2 + 127, 139), 2);

        bridge.shutdown();
    }
}
