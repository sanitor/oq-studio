#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
use crate::document::{HdrTransfer, MediaAsset};
use crate::delivery::ExportColor;
#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
use open_quartz::operators::CameraLog;
use open_quartz::project::{Edge, Graph, NodeFactoryRequest};

#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
pub(super) fn convert_sources<'a>(
    graph: &mut Graph,
    sources: impl Iterator<Item = (String, &'a MediaAsset, u64)>,
    managed: bool,
) -> Result<(), String> {
    for (source, asset) in sources.flat_map(|(source, asset, _)| {
        let rear = crate::panorama_input::original_tracks(asset)
            .map(|_| (crate::panorama_input::rear_source(&source), asset));
        std::iter::once((source, asset)).chain(rear)
    }) {
        let transfer = crate::panorama_input::preview_proxy(asset)
            .map_or(asset.hdr_transfer, |proxy| proxy.hdr_transfer);
        let code = match transfer {
            Some(transfer) => conversion(transfer, managed),
            None if asset.camera_log.is_some() => camera_source(asset.camera_log.unwrap(), managed),
            None if managed => managed_sdr_source(),
            None => continue,
        };
        let input = graph.nodes.iter_mut().find(|node| node.id == source)
            .ok_or("Missing mobile video color input")?;
        input.data.managed_color = false;
        let source_port = input.data.outputs.first().ok_or("Missing video output port")?.id.clone();
        let (mut shader, _) = crate::clip_pipeline::project(Graph::default())
            .create_graph_node(NodeFactoryRequest::Shader {
                position: None, label: String::new(), code,
                template_name: None, shader_template_id: None,
            }, 0).map_err(|error| error.to_string())?;
        shader.id = format!("{source}:color-input");
        shader.data.managed_color = managed;
        shader.data.auto_size = Some(true);
        let shader_in = shader.data.inputs.first().ok_or("Missing HDR conversion input")?.id.clone();
        let shader_out = shader.data.outputs.first().ok_or("Missing HDR conversion output")?.id.clone();
        for edge in graph.edges.iter_mut().filter(|edge| edge.source == source) {
            edge.source = shader.id.clone();
            edge.source_handle = shader_out.clone();
        }
        graph.edges.push(Edge {
            id: format!("{source}:color-video"), source, source_handle: source_port,
            target: shader.id.clone(), target_handle: shader_in,
        });
        graph.nodes.push(shader);
    }
    Ok(())
}

#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
fn camera_source(profile: CameraLog, managed: bool) -> String {
    // The platform video decoder supplies range-expanded RGB. Reconstitute the
    // 10-bit legal-range code used by the Sony S-Log3 inverse transfer.
    let transfer = match profile {
        CameraLog::SonySLog2 => r#"
            let linear = select((encoded - 0.03000122285) / (3.5388127854 / 0.9),
                (pow(vec3f(10.0), (encoded - 0.646596) / 0.432699) - 0.037584) * (0.9 * 219.0 / 155.0),
                encoded >= vec3f(26.0 / 876.0));
        "#,
        _ => r#"
            let code = encoded * 876.0 + 64.0;
            let linear = select((code - 95.0) * (0.01125 / (171.2102946929 - 95.0)),
                0.19 * pow(vec3f(10.0), (code - 420.0) / 261.5) - 0.01, code >= vec3f(171.2102946929));
        "#,
    };
    let gamut = match profile {
        CameraLog::SonySLog3Cine => r#"
            let ap1 = vec3f(dot(linear, vec3f(0.934517052, 0.143641683, -0.078158735)),
                dot(linear, vec3f(-0.050526660, 1.261609212, -0.211082552)),
                dot(linear, vec3f(-0.024503019, -0.030671048, 1.055174067)));
        "#,
        _ => r#"
            let ap1 = vec3f(dot(linear, vec3f(1.089798218, -0.032765047, -0.057033172)),
                dot(linear, vec3f(-0.031171867, 1.182936689, -0.151764822)),
                dot(linear, vec3f(-0.003263585, -0.001569851, 1.004833436)));
        "#,
    };
    let output = if managed {
        "let color = ap1;"
    } else {
        r#"
            let rgb = cc_srgb_decode(cc_ap1_to_srgb(ap1));
            let luma = max(dot(rgb, vec3f(0.2126, 0.7152, 0.0722)), 0.0);
            let color = clamp(cc_srgb_encode(rgb / (1.0 + luma)), vec3f(0.0), vec3f(1.0));
        "#
    };
    format!(r#"
        {}
        @group(0) @binding(0) var pixels: texture_2d<f32>;
        @group(0) @binding(1) var pixelsSampler: sampler;
        @fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {{
            let pixel = textureSample(pixels, pixelsSampler, uv);
            let encoded = pixel.rgb;
            {transfer}
            {gamut}
            {output}
            return vec4f(color, pixel.a);
        }}
    "#, open_quartz::operators::WGSL_COLOR_TRANSFORMS)
}

#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
fn managed_sdr_source() -> String {
    format!("{}{}", open_quartz::operators::WGSL_COLOR_TRANSFORMS, r#"
        @group(0) @binding(0) var pixels: texture_2d<f32>;
        @group(0) @binding(1) var pixelsSampler: sampler;
        @fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
            let c = textureSample(pixels, pixelsSampler, uv);
            return vec4f(cc_srgb_to_ap1(c.rgb), c.a);
        }
    "#)
}

pub(super) fn pack_delivery(graph: &mut Graph, color: ExportColor, width: u32, height: u32) -> Result<(), String> {
    let program = graph.nodes.iter_mut().find(|node| node.id == super::OUTPUT_ID)
        .ok_or("Missing HDR program output")?;
    let program_port = program.data.outputs.first().ok_or("Missing HDR program output port")?.id.clone();
    program.id = "mobile-hdr-linear-program".into();
    for edge in graph.edges.iter_mut().filter(|edge| edge.target == super::OUTPUT_ID) {
        edge.target = program.id.clone();
    }
    let (mut pack, _) = crate::clip_pipeline::project(Graph::default())
        .create_graph_node(NodeFactoryRequest::Shader {
            position: None, label: String::new(), code: delivery_shader(color),
            template_name: None, shader_template_id: None,
        }, 0).map_err(|error| error.to_string())?;
    pack.id = super::OUTPUT_ID.into();
    pack.data.managed_display = true;
    pack.data.width = Some(width);
    pack.data.height = Some(height);
    pack.data.auto_size = Some(false);
    graph.edges.push(Edge {
        id: "mobile-hdr-delivery".into(), source: program.id.clone(), source_handle: program_port,
        target: pack.id.clone(), target_handle: pack.data.inputs.first().ok_or("Missing HDR delivery input")?.id.clone(),
    });
    graph.nodes.push(pack);
    Ok(())
}

fn delivery_shader(color: ExportColor) -> String {
    let encoded = match color {
        ExportColor::Hdr10 => r#"
            let shape = pow(clamp(rgb2020 * (203.0 / 10000.0), vec3f(0.0), vec3f(0.1)), vec3f(2610.0 / 16384.0));
            let rgb = pow((0.8359375 + 18.8515625 * shape) / (1.0 + 18.6875 * shape), vec3f(2523.0 / 32.0));
        "#,
        ExportColor::Hlg => r#"
            let display = clamp(rgb2020 * (203.0 / 1000.0), vec3f(0.0), vec3f(1.0));
            let display_luma = dot(display, vec3f(0.2627, 0.6780, 0.0593));
            let scene = clamp(display * pow(max(display_luma, 0.00000001), -1.0 / 6.0), vec3f(0.0), vec3f(1.0));
            let rgb = select(sqrt(3.0 * scene),
                0.17883277 * log(max(12.0 * scene - 0.28466892, vec3f(0.00000001))) + 0.55991073,
                scene > vec3f(1.0 / 12.0));
        "#,
        ExportColor::Sdr => unreachable!("only HDR uses this output transform"),
    };
    format!(r#"
        @group(0) @binding(0) var program: texture_2d<f32>;
        @group(0) @binding(1) var programSampler: sampler;
        @fragment fn main(@builtin(position) position: vec4f) -> @location(0) vec4f {{
            let sample = textureLoad(program, vec2i(position.xy), 0);
            let ap1 = sample.rgb * sample.a;
            let rgb2020 = vec3f(dot(ap1, vec3f(1.0258247, -0.0200532, -0.0057715)),
                dot(ap1, vec3f(-0.0022344, 1.0045865, -0.0023521)),
                dot(ap1, vec3f(-0.0050134, -0.0252901, 1.0303035)));
            {encoded}
            let y = dot(rgb, vec3f(0.2627, 0.6780, 0.0593));
            let cb = (rgb.b - y) / 1.8814;
            let cr = (rgb.r - y) / 1.4746;
            let luma = u32(round(clamp(64.0 + 876.0 * y, 64.0, 940.0)));
            let u = u32(round(clamp(512.0 + 896.0 * cb, 64.0, 960.0)));
            let v = u32(round(clamp(512.0 + 896.0 * cr, 64.0, 960.0)));
            let word = luma | (u << 10u) | (v << 20u);
            return vec4f(vec4u(word & 255u, (word >> 8u) & 255u, (word >> 16u) & 255u, word >> 24u)) / 255.0;
        }}
    "#)
}

#[cfg(any(target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
fn conversion(transfer: HdrTransfer, managed: bool) -> String {
    #[cfg(target_os = "android")]
    let sample = if crate::android_video_surface::enabled() {
        "let code = clamp(textureLoad(p010, position, 0).rgb, vec3f(0.0), vec3f(1.0));"
    } else {
        r#"
            let bytes = vec4u(round(textureLoad(p010, position, 0) * 255.0));
            let packed = bytes.r | (bytes.g << 8u) | (bytes.b << 16u) | (bytes.a << 24u);
            let full = (packed & (1u << 30u)) != 0u;
            let y = (f32(packed & 1023u) - select(64.0, 0.0, full)) / select(876.0, 1023.0, full);
            let cb = (f32((packed >> 10u) & 1023u) - 512.0) / select(896.0, 1023.0, full);
            let cr = (f32((packed >> 20u) & 1023u) - 512.0) / select(896.0, 1023.0, full);
            let code = clamp(vec3f(y + 1.4746 * cr, y - 0.164553 * cb - 0.571353 * cr,
                y + 1.8814 * cb), vec3f(0.0), vec3f(1.0));
        "#
    };
    #[cfg(not(target_os = "android"))]
    let sample = "let code = clamp(textureLoad(p010, position, 0).rgb, vec3f(0.0), vec3f(1.0));";
    let decode = match transfer {
        HdrTransfer::Pq => r#"
            let u = pow(code, vec3f(32.0 / 2523.0));
            let linear = (10000.0 / 203.0) * pow(max(u - 0.8359375, vec3f(0.0)) /
                (18.8515625 - 18.6875 * u), vec3f(16384.0 / 2610.0));
        "#,
        HdrTransfer::Hlg => r#"
            let scene = select((exp((code - 0.55991073) / 0.17883277) + 0.28466892) / 12.0,
                code * code / 3.0, code <= vec3f(0.5));
            let linear = (1000.0 / 203.0) * scene * pow(dot(scene, vec3f(0.2627, 0.6780, 0.0593)), 0.2);
        "#,
    };
    let output = if managed {
        r#"
            let color = vec3f(dot(rgb709, vec3f(0.613128899, 0.339517308, 0.047353793)),
                dot(rgb709, vec3f(0.070106762, 0.916365764, 0.013527474)),
                dot(rgb709, vec3f(0.020586613, 0.109567717, 0.869845670)));
        "#
    } else {
        r#"
            let luminance = max(dot(rgb709, vec3f(0.2126, 0.7152, 0.0722)), 0.0);
            let color = clamp(cc_srgb_encode(rgb709 / (1.0 + luminance)), vec3f(0.0), vec3f(1.0));
        "#
    };
    format!(r#"
        {}
        @group(0) @binding(0) var p010: texture_2d<f32>;
        @group(0) @binding(1) var p010Sampler: sampler;
        @fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {{
            let size = textureDimensions(p010);
            let position = vec2i(clamp(uv * vec2f(size), vec2f(0.0), vec2f(size - 1u)));
            {sample}
            {decode}
            let rgb709 = vec3f(dot(linear, vec3f(1.660491, -0.587641, -0.072850)),
                dot(linear, vec3f(-0.124550, 1.132900, -0.008349)),
                dot(linear, vec3f(-0.018151, -0.100579, 1.118730)));
            {output}
            return vec4f(color, 1.0);
        }}
    "#, open_quartz::operators::WGSL_COLOR_TRANSFORMS)
}
