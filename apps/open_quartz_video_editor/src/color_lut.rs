use base64::{engine::general_purpose::STANDARD, Engine as _};
use open_quartz::execution::PreparedNativeGraph;
use open_quartz::project::{DataType, Edge, InputMode, NodeFactoryRequest, Port, PortDirection, ProjectNode};
use open_quartz::Graph;
use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

pub const LEGACY_TEMPLATE: &str = "oq-clip-cube-v1";
pub const TEMPLATE: &str = "oq-clip-cube-v2";
pub const DATA_PORT: &str = "cubeData";
pub const DATA_KEY: &str = "clipCubeSamples";
const DATA_WIDTH: usize = 256;
const MAX_FILE_BYTES: u64 = 6 * 1024 * 1024;

pub struct Cube {
    size: usize,
    minimum: [f32; 3],
    maximum: [f32; 3],
    samples: Vec<[f32; 3]>,
}

impl Cube {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut text = String::new();
        let file = std::fs::File::open(path).map_err(|error| format!("Cannot open LUT: {error}"))?;
        if file.metadata().map_err(|error| error.to_string())?.len() > MAX_FILE_BYTES {
            return Err("CUBE file exceeds 6 MiB".into());
        }
        file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)
            .map_err(|error| format!("Cannot read LUT: {error}"))?;
        if text.len() as u64 > MAX_FILE_BYTES { return Err("CUBE file exceeds 6 MiB".into()); }
        Self::parse(&text)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut size: Option<usize> = None;
        let mut minimum = None;
        let mut maximum = None;
        let mut samples = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let mut words = line.split('#').next().unwrap_or_default().split_ascii_whitespace();
            let Some(first) = words.next() else { continue; };
            match first {
                "TITLE" if samples.is_empty() => {}
                "LUT_3D_SIZE" if size.is_none() && samples.is_empty() => {
                    let value = words.next().and_then(|word| word.parse::<usize>().ok())
                        .filter(|size| (2..=33).contains(size))
                        .ok_or("CUBE requires LUT_3D_SIZE from 2 through 33")?;
                    if words.next().is_some() { return Err("Unexpected value on LUT_3D_SIZE line".into()); }
                    size = Some(value);
                    samples.reserve(value.pow(3));
                }
                "DOMAIN_MIN" if minimum.is_none() && samples.is_empty() => minimum = Some(triplet(words)?),
                "DOMAIN_MAX" if maximum.is_none() && samples.is_empty() => maximum = Some(triplet(words)?),
                _ => {
                    let size = size.ok_or("Declare LUT_3D_SIZE before the CUBE samples")?;
                    if samples.len() >= size.pow(3) { return Err("CUBE contains too many samples".into()); }
                    samples.push(triplet(std::iter::once(first).chain(words))?);
                }
            }
        }
        let size = size.ok_or("CUBE has no LUT_3D_SIZE")?;
        let minimum = minimum.unwrap_or([0.0; 3]);
        let maximum = maximum.unwrap_or([1.0; 3]);
        if (0..3).any(|index| maximum[index] - minimum[index] < 0.000001) {
            return Err("CUBE domain bounds must be ordered and separated".into());
        }
        if samples.len() != size.pow(3) { return Err("CUBE sample count does not match LUT_3D_SIZE".into()); }
        Ok(Self { size, minimum, maximum, samples })
    }

    fn from_legacy_shader(code: &str) -> Option<Self> {
        if !code.starts_with("\n// OpenQuartz embedded ACEScg CUBE\n") {
            return None;
        }
        let (_, table) = code.split_once("const cube: array<vec3f, ")?;
        let (count, table) = table.split_once("> = array(\n")?;
        let count = count.parse::<usize>().ok()?;
        let size = (2_usize..=33).find(|size| size.pow(3) == count)?;
        let (rows, program) = table.split_once(");\nfn lookup(")?;
        let vector = |text: &str| {
            let text = text.strip_prefix("vec3f(")?.strip_suffix(')')?;
            triplet(text.split(',').map(str::trim)).ok()
        };
        let mut samples = Vec::with_capacity(count);
        for row in rows.lines() {
            if samples.len() == count { return None; }
            samples.push(vector(row.strip_suffix(',')?)?);
        }
        if samples.len() != count { return None; }
        let domain = |prefix| program.lines().find_map(|line| {
            vector(line.trim().strip_prefix(prefix)?.strip_suffix(';')?)
        });
        let minimum = domain("let low = ")?;
        let maximum = domain("let high = ")?;
        if (0..3).any(|index| maximum[index] - minimum[index] < 0.000001) {
            return None;
        }
        Some(Self { size, minimum, maximum, samples })
    }

    pub fn embedded(&self) -> (String, String) {
        let samples: Vec<u8> = self.samples.iter().flatten().flat_map(|value| value.to_le_bytes()).collect();
        let size = self.size;
        let last = size - 1;
        let [r0, g0, b0] = self.minimum;
        let [r1, g1, b1] = self.maximum;
        let shader = format!(r#"
// OpenQuartz embedded ACEScg CUBE
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var cubeData: texture_2d<f32>;
@group(0) @binding(3) var cubeDataSampler: sampler;
fn read_component(index: u32) -> f32 {{
    let position = vec2i(i32(index % {DATA_WIDTH}u), i32(index / {DATA_WIDTH}u));
    let bytes = vec4u(round(textureLoad(cubeData, position, 0) * 255.0));
    return bitcast<f32>(bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | (bytes.w << 24u));
}}
fn lookup(p: vec3u) -> vec3f {{
    let index = 3u * (p.x + {size}u * (p.y + {size}u * p.z));
    return vec3f(read_component(index), read_component(index + 1u), read_component(index + 2u));
}}
@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {{
    let source = textureSample(image, imageSampler, uv);
    let low = vec3f({r0:.9e}, {g0:.9e}, {b0:.9e});
    let high = vec3f({r1:.9e}, {g1:.9e}, {b1:.9e});
    let index = clamp((source.rgb - low) / (high - low), vec3f(0.0), vec3f(1.0)) * {last}.0;
    let a = vec3u(index);
    let b = min(a + vec3u(1u), vec3u({last}u));
    let t = fract(index);
    let near0 = mix(lookup(a), lookup(vec3u(b.x, a.y, a.z)), t.x);
    let near1 = mix(lookup(vec3u(a.x, b.y, a.z)), lookup(vec3u(b.x, b.y, a.z)), t.x);
    let far0 = mix(lookup(vec3u(a.x, a.y, b.z)), lookup(vec3u(b.x, a.y, b.z)), t.x);
    let far1 = mix(lookup(vec3u(a.x, b.y, b.z)), lookup(b), t.x);
    return vec4f(mix(mix(near0, near1, t.y), mix(far0, far1, t.y), t.z), source.a);
}}
"#);
        (shader, format!("{size}:{}", STANDARD.encode(samples)))
    }
}

pub fn is_embedded(node: &ProjectNode) -> bool {
    node.data.shader_template_id.as_deref() == Some(TEMPLATE)
}

fn sample_bytes(value: &str) -> Result<Vec<u8>, String> {
    let (dimension, encoded) = value.split_once(':').ok_or("Missing embedded LUT dimensions")?;
    let size: usize = dimension.parse().ok().filter(|size| (2..=33).contains(size))
        .ok_or("Invalid embedded LUT dimensions")?;
    let count = size.pow(3) * 3 * 4;
    if encoded.len() != count.div_ceil(3) * 4 {
        return Err("Invalid embedded LUT sample count".into());
    }
    let bytes = STANDARD.decode(encoded).map_err(|error| format!("Invalid embedded LUT samples: {error}"))?;
    if bytes.len() != count {
        return Err("Invalid embedded LUT sample count".into());
    }
    Ok(bytes)
}

pub fn add_texture_inputs(graph: &mut Graph) -> Result<(), String> {
    if !graph.nodes.iter().any(|node| matches!(node.data.shader_template_id.as_deref(),
        Some(TEMPLATE | LEGACY_TEMPLATE))) {
        return Ok(());
    }
    // LUT data is a private image binding, kept out of the editable graph.
    let mut inputs = Vec::new();
    let mut edges = Vec::new();
    let identifiers = graph.nodes.iter().map(|node| node.id.clone()).collect::<HashSet<_>>();
    for effect in &mut graph.nodes {
        if effect.data.shader_template_id.as_deref() == Some(LEGACY_TEMPLATE) {
            if let Some(cube) = Cube::from_legacy_shader(&effect.data.shader_code) {
                let (shader, samples) = cube.embedded();
                effect.data.shader_template_id = Some(TEMPLATE.into());
                effect.data.shader_code = shader;
                effect.data.extra.insert(DATA_KEY.into(), samples.into());
                effect.data.inputs.push(Port {
                    id: format!("{}:embedded-lut-data", effect.id),
                    label: DATA_PORT.into(),
                    data_type: DataType::Sampler2d,
                    direction: PortDirection::Input,
                    default_value: None,
                    description: None,
                });
            }
        }
        if !is_embedded(effect) { continue; }
        let encoded = effect.data.extra.get(DATA_KEY).and_then(serde_json::Value::as_str)
            .ok_or("Embedded LUT is missing its samples")?;
        let port = effect.data.inputs.iter().find(|port| port.label == DATA_PORT)
            .ok_or("Embedded LUT is missing its data input")?;
        let id = format!("embedded-lut:{}", effect.id);
        if identifiers.contains(&id) {
            return Err(format!("Embedded LUT texture ID {id} already exists"));
        }
        let (mut input, _) = crate::clip_pipeline::project(Graph::default()).create_graph_node(
            NodeFactoryRequest::Input {
                position: None, data_type: DataType::Sampler2d, input_mode: Some(InputMode::Image),
            }, 0,
        ).map_err(|error| error.to_string())?;
        input.id = id.clone();
        input.data.outputs[0].id = format!("{id}:texture");
        input.data.managed_color = true;
        input.data.extra.insert(DATA_KEY.into(), encoded.into());
        edges.push(Edge {
            id: format!("{id}:binding"), source: id, source_handle: input.data.outputs[0].id.clone(),
            target: effect.id.clone(), target_handle: port.id.clone(),
        });
        inputs.push(input);
    }
    graph.nodes.extend(inputs);
    graph.edges.extend(edges);
    Ok(())
}

pub fn stage(
    prepared: &mut PreparedNativeGraph,
    previous: Option<&Graph>,
) -> Result<(), String> {
    let mut uploads = Vec::new();
    for input in prepared.graph().nodes.iter().filter(|node| node.node_type == open_quartz::project::NodeType::Input) {
        if let Some(data) = input.data.extra.get(DATA_KEY).and_then(serde_json::Value::as_str) {
            if previous.is_some_and(|graph| graph.nodes.iter().any(|node| node.id == input.id
                && node.data.extra.get(DATA_KEY).and_then(serde_json::Value::as_str) == Some(data))) {
                continue;
            }
            let mut rgba = sample_bytes(data)?;
            // RGBA8Unorm stores each FP32 component's four original bytes. The
            // shader uses textureLoad and reconstructs the bits before interpolation.
            let height = rgba.len().div_ceil(DATA_WIDTH * 4);
            rgba.resize(height * DATA_WIDTH * 4, 0);
            let id = input.id.clone();
            uploads.push((id, rgba, height));
        }
    }
    for (id, rgba, height) in uploads {
        prepared.stage_image(&id, &rgba, DATA_WIDTH as u32, height as u32)?;
    }
    Ok(())
}

fn triplet<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<[f32; 3], String> {
    let mut values = [0.0; 3];
    for value in &mut values {
        *value = words.next().and_then(|word| word.parse::<f32>().ok())
            .filter(|value| value.is_finite() && value.abs() <= 65504.0)
            .ok_or("Invalid CUBE numeric triple")?;
    }
    if words.next().is_some() { return Err("CUBE samples and domains must have exactly three values".into()); }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cube_checks_domain_count_and_numbers_and_generates_valid_wgsl() {
        let row = "0 0 0\n";
        let fixture = format!("TITLE \"Test\"\nLUT_3D_SIZE 2\nDOMAIN_MAX 2 2 2\n{}", row.repeat(8));
        let cube = Cube::parse(&fixture).unwrap();
        let (code, data) = cube.embedded();
        assert_eq!(sample_bytes(&data).unwrap(), vec![0; 8 * 3 * 4]);
        assert!(sample_bytes(&data.replace("2:", "33:")).is_err());
        let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|error| panic!("{}", error.emit_to_string(&code)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module).unwrap();
        assert!(Cube::parse(&format!("{fixture}{row}")).is_err());
        assert!(Cube::parse(&fixture.replace("2 2 2", "0 2 2")).is_err());
        assert!(Cube::parse(&fixture.replace("0 0 0", "NaN 0 0")).is_err());
        assert!(Cube::parse(&fixture.replace("LUT_3D_SIZE 2", "LUT_3D_SIZE 64")).is_err());
    }

    #[test]
    fn legacy_embedded_cube_retains_its_samples_and_domain() {
        let rows = "vec3f(-1.0, 0.125, 3.0),\n".repeat(8);
        let shader = format!("\n// OpenQuartz embedded ACEScg CUBE\nconst cube: array<vec3f, 8> = array(\n{rows});\nfn lookup(p: vec3u) -> vec3f {{\n    let low = vec3f(-1.0, 0.0, 0.0);\n    let high = vec3f(2.0, 2.0, 3.0);\n}}");
        let legacy = Cube::from_legacy_shader(&shader).unwrap();
        assert_eq!(legacy.minimum, [-1.0, 0.0, 0.0]);
        assert_eq!(legacy.maximum, [2.0, 2.0, 3.0]);
        let (_, samples) = legacy.embedded();
        let original: Vec<_> = [-1.0f32, 0.125, 3.0].into_iter().flat_map(f32::to_le_bytes).collect();
        assert_eq!(sample_bytes(&samples).unwrap(), original.repeat(8));
        assert!(Cube::from_legacy_shader(&shader.replace("8>", "27>")).is_none());
    }
}
