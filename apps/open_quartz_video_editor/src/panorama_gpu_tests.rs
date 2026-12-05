use super::{leveled_view, Rotation, STITCH_SHADER};
use std::f32::consts::PI;
use std::time::Duration;

#[test]
#[ignore = "requires the native Studio GPU"]
fn packed_and_separate_lenses_match_on_gpu_with_seam_and_rotation() {
    let (mut bridge, _, _) = crate::preview::PreviewBridge::new().unwrap();
    let device = &bridge.backend.device;
    let queue = &bridge.backend.queue;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let vertex = r#"
struct TestVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@vertex fn vertex(@builtin(vertex_index) i: u32) -> TestVertex {
    let points = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return TestVertex(vec4f(points[i], 0.0, 1.0), vec2f(points[i].x * 0.5 + 0.5, 0.5));
}
"#;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Panorama test shader"),
        source: wgpu::ShaderSource::Wgsl(format!("{vertex}{STITCH_SHADER}").into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Panorama test pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("main"),
            targets: &[Some(format.into())],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let texture = |width, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let input = |data: &[u8]| {
        let image = texture(
            data.len() as u32 / 4,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        queue.write_texture(
            image.as_image_copy(),
            data,
            Default::default(),
            image.size(),
        );
        image.create_view(&Default::default())
    };
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    let front = input(&red);
    let rear = input(&blue);
    let packed = input(&[red, blue].concat());
    let target = texture(
        64,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let target_view = target.create_view(&Default::default());
    let sampler = device.create_sampler(&Default::default());
    let render = |use_packed: bool, yaw: f32, perspective: bool| {
        let data = parameters(use_packed, yaw, perspective);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: data.len() as u64,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        queue.write_buffer(&uniform, 0, &data);
        let image_binding = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                image_binding(0, if use_packed { &packed } else { &front }),
                image_binding(1, if use_packed { &packed } else { &rear }),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        });
        let mut commands = device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        commands.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: Default::default(),
            },
            target.size(),
        );
        let submitted = queue.submit([commands.finish()]);
        let (done, result) = std::sync::mpsc::sync_channel(1);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, move |value| {
            let _ = done.send(value);
        });
        let timeout = Duration::from_secs(10);
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(timeout),
            })
            .unwrap();
        result.recv_timeout(timeout).unwrap().unwrap();
        let pixels = slice.get_mapped_range().unwrap().to_vec();
        pixels
    };
    let original = render(false, 0.0, false);
    assert_eq!(original, render(true, 0.0, false));
    let pixel =
        |pixels: &[u8], x: usize| -> [u8; 4] { pixels[x * 4..x * 4 + 4].try_into().unwrap() };
    assert_eq!(pixel(&original, 32), red);
    assert_eq!(pixel(&original, 0), blue);
    assert_eq!(pixel(&original, 63), blue);
    let seam = pixel(&original, 16);
    assert!(seam[0] > 0 && seam[2] > 0 && seam[3] == 255, "{seam:?}");
    assert_eq!(pixel(&render(true, PI, false), 32), blue);
    assert!(render(true, 0.0, true)
        .chunks_exact(4)
        .all(|pixel| pixel == red));
    bridge.shutdown();
}

fn parameters(packed: bool, yaw: f32, perspective: bool) -> Vec<u8> {
    fn append_rotation(values: &mut Vec<f32>, rotation: Rotation) {
        for [x, y, z] in rotation {
            values.extend([x, y, z, 0.0]);
        }
    }
    let mut values = Vec::new();
    append_rotation(&mut values, leveled_view(yaw, 0.0));
    for (index, angle) in [0.0, PI].into_iter().enumerate() {
        append_rotation(&mut values, leveled_view(angle, 0.0));
        let width = if packed { 0.5 } else { 1.0 };
        let x = if packed { index as f32 * width } else { 0.0 };
        values.extend([0.5, 0.5, 0.5, 0.5, x, 0.0, width, 1.0, 1.75, 0.3, 0.0, 0.0]);
        values.extend([0.75, 0.75, 0.5, 0.5]);
        values.extend([1.95, 0.38, 1.4, -4.2]);
        values.extend([if perspective { 1.0 } else { 0.0 }, -0.001, 0.0005, 0.0]);
    }
    values.extend([if perspective { 1.0 } else { 0.0 }, 1.0, 16.0 / 9.0, 0.0]);
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}
