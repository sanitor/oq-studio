// Keep the plot extent and shard count in sync with color_scope.rs.
const WIDTH = 384u;
const LEVELS = 256u;
const PLOT_PADDING = 8u;
const PANEL = WIDTH / 3u;
const SHARDS = 4u;
const HISTOGRAM = 1u;
const WAVEFORM = 2u;
const PARADE = 3u;

struct Parameters {
    mode: u32,
    sample_width: u32,
    sample_height: u32,
    padding: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Parameters;
@group(0) @binding(2) var<storage, read_write> bins: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> stats: array<atomic<u32>, 6>;
@group(0) @binding(4) var plot: texture_storage_2d<rgba8unorm, write>;

const PALETTE = array(
    vec3f(1.0, 0.28, 0.23), vec3f(0.32, 1.0, 0.43), vec3f(0.32, 0.59, 1.0)
);
const BACKGROUND = vec3f(0.037, 0.047, 0.063);
const GRID = vec3f(0.13, 0.16, 0.21);
const LUMA = vec3f(0.79, 0.93, 1.0);
const KR = 0.2126;
const KB = 0.0722;
const KG = 1.0 - KR - KB;

fn luma(rgb: vec3u) -> u32 {
    return (dot(rgb, vec3u(2126, 7152, 722)) + 5000u) / 10000u;
}

fn chroma(rgb: vec3u) -> vec2i {
    let y = dot(vec3f(rgb), vec3f(KR, KG, KB));
    let uv = (vec2f(f32(rgb.b), f32(rgb.r)) - y) / vec2f(2.0 * (1.0 - KB), 2.0 * (1.0 - KR));
    return clamp(vec2i(sign(uv) * floor(abs(uv) + 0.5)), vec2i(-128), vec2i(127));
}

fn bin_index(x: u32, y: u32) -> u32 {
    return (y * WIDTH + x) * SHARDS;
}

fn votes(x: u32, y: u32) -> u32 {
    let base = bin_index(x, y);
    var count = 0u;
    for (var shard = 0u; shard < SHARDS; shard++) {
        count += atomicLoad(&bins[base + shard]);
    }
    return count;
}

@compute @workgroup_size(8, 8)
fn accumulate(@builtin(global_invocation_id) id: vec3u) {
    let samples = vec2u(params.sample_width, params.sample_height);
    if any(id.xy >= samples) { return; }
    // Pick source pixels at the centers of the sample cells. Interpolating
    // during a downscale would introduce colors that were absent from the frame.
    let center = id.xy * 2u + 1u;
    let position = (center * textureDimensions(source)) / (samples * 2u);
    let channels = vec3u(round(clamp(textureLoad(source, vec2i(position), 0).rgb, vec3f(0.0), vec3f(1.0)) * 255.0));
    // Distribute flat areas across several counters before the reduction.
    let shard = (id.x + id.y * 3u) % SHARDS;

    switch params.mode {
        case HISTOGRAM: {
            for (var channel = 0u; channel < 3u; channel++) {
                atomicAdd(&bins[bin_index(channels[channel], channel) + shard], 1u);
            }
        }
        case WAVEFORM: {
            let x = center.x * WIDTH / (samples.x * 2u);
            atomicAdd(&bins[bin_index(x, luma(channels)) + shard], 1u);
        }
        case PARADE: {
            let x = center.x * PANEL / (samples.x * 2u);
            for (var channel = 0u; channel < 3u; channel++) {
                atomicAdd(&bins[bin_index(x + channel * PANEL, channels[channel]) + shard], 1u);
            }
        }
        default: {
            let uv = vec2u(chroma(channels) + vec2i(128));
            atomicAdd(&bins[bin_index(uv.x, uv.y) + shard], 1u);
        }
    }
}

fn record_level(axis: u32, level: u32) {
    atomicMax(&stats[2u * axis], LEVELS - level);
    atomicMax(&stats[2u * axis + 1u], level);
}

fn row_has_votes(level: u32, start: u32, length: u32) -> bool {
    for (var x = start; x < start + length; x++) {
        if votes(x, level) != 0u { return true; }
    }
    return false;
}

@compute @workgroup_size(64)
fn summarize(@builtin(global_invocation_id) id: vec3u) {
    let level = id.x;
    switch params.mode {
        case HISTOGRAM: {
            for (var channel = 0u; channel < 3u; channel++) {
                let count = votes(level, channel);
                // Count in the high bits, code in the low bits for stable ties.
                atomicMax(&stats[channel], count * LEVELS + level);
                atomicMax(&stats[3], count);
            }
        }
        case WAVEFORM: {
            if row_has_votes(level, 0u, WIDTH) { record_level(0u, level); }
        }
        case PARADE: {
            for (var channel = 0u; channel < 3u; channel++) {
                if row_has_votes(level, channel * PANEL, PANEL) { record_level(channel, level); }
            }
        }
        default: {
            if row_has_votes(level, 0u, LEVELS) { record_level(1u, level); }
            for (var y = 0u; y < LEVELS; y++) {
                if votes(level, y) != 0u {
                    record_level(0u, level);
                    break;
                }
            }
        }
    }
}

fn density(count: u32, reference: f32) -> f32 {
    if count == 0u { return 0.0; }
    let compressed = log2(1.0 + f32(count));
    return 0.16 + 0.84 * compressed / (compressed + log2(1.0 + max(reference, 1.0)));
}

// A faint one-texel footprint keeps thin traces visible when Slint fits the
// plot into a compact panel. Only the center bin contributes to the statistics.
fn trace_opacity(bin: vec2u, reference: f32, include_horizontal: bool) -> f32 {
    let center = votes(bin.x, bin.y);
    if center != 0u { return density(center, reference); }

    let below = max(1u, bin.y) - 1u;
    let above = min(LEVELS - 1u, bin.y + 1u);
    var adjacent = max(votes(bin.x, below), votes(bin.x, above));
    if include_horizontal {
        let left = max(1u, bin.x) - 1u;
        let right = min(LEVELS - 1u, bin.x + 1u);
        adjacent = max(adjacent, max(votes(left, bin.y), votes(right, bin.y)));
    }
    return 0.30 * density(adjacent, reference);
}

fn vector_color(uv: vec2f) -> vec3f {
    let r = 2.0 * (1.0 - KR) * uv.y;
    let b = 2.0 * (1.0 - KB) * uv.x;
    let relative = vec3f(r, -(KR * r + KB * b) / KG, b);
    let low = min(relative.r, min(relative.g, relative.b));
    let high = max(relative.r, max(relative.g, relative.b));
    let hue = (relative - low) / max(high - low, 1.0);
    return mix(vec3f(0.91, 0.94, 1.0), vec3f(0.24) + 0.76 * hue, smoothstep(0.0, 12.0, length(uv)));
}

fn draw_vector(id: vec2u) -> vec3f {
    let signed = vec2i(i32(id.x) - i32(WIDTH / 2u), 127 - i32(id.y));
    if signed.x < -128 || signed.x > 127 { return BACKGROUND; }
    let uv = vec2f(signed);
    let radius = length(uv);
    var background = BACKGROUND;
    if signed.x == 0 || signed.y == 0 || abs(radius - 63.0) <= 0.75 || abs(radius - 126.0) <= 0.75 {
        background = GRID;
    }

    // 75% Rec.709 color bars in the same Cb/Cr coordinates as the votes.
    let targets = array(vec2i(-22, 95), vec2i(-95, 9), vec2i(-74, -87),
                        vec2i(22, -95), vec2i(96, -9), vec2i(74, 87));
    for (var index = 0u; index < 6u; index++) {
        let delta = abs(signed - targets[index]);
        if max(delta.x, delta.y) == 3 {
            background = mix(BACKGROUND, vector_color(vec2f(targets[index])), 0.48);
        }
    }
    let bin = vec2u(signed + vec2i(128));
    let reference = f32(params.sample_width * params.sample_height) / 128.0;
    return mix(background, vector_color(uv), trace_opacity(bin, reference, true));
}

fn draw_histogram(id: vec2u, background: vec3f) -> vec3f {
    let code = id.x * LEVELS / WIDTH;
    let peak = f32(max(1u, atomicLoad(&stats[3])));
    let level = f32(LEVELS - 1u - id.y);
    var ink = vec3f(0.0);
    for (var channel = 0u; channel < 3u; channel++) {
        let count = votes(code, channel);
        let height = sqrt(f32(count) / peak) * f32(LEVELS - 1u);
        if count != 0u && level <= height {
            let opacity = select(0.36, 0.92, height - level < 1.5);
            ink = 1.0 - (1.0 - ink) * (1.0 - opacity * PALETTE[channel]);
        }
    }
    return background + (1.0 - background) * ink;
}

@compute @workgroup_size(8, 8)
fn draw(@builtin(global_invocation_id) id: vec3u) {
    if id.y < PLOT_PADDING || id.y >= LEVELS + PLOT_PADDING {
        textureStore(plot, vec2i(id.xy), vec4f(BACKGROUND, 1.0));
        return;
    }
    let point = vec2u(id.x, id.y - PLOT_PADDING);
    if params.mode > PARADE {
        textureStore(plot, vec2i(id.xy), vec4f(draw_vector(point), 1.0));
        return;
    }

    let level = LEVELS - 1u - point.y;
    let guide = level == 255u || level % 64u == 0u;
    var background = select(BACKGROUND, GRID, guide);
    var color = LUMA;
    if params.mode == HISTOGRAM {
        textureStore(plot, vec2i(id.xy), vec4f(draw_histogram(point, background), 1.0));
        return;
    }
    if params.mode == PARADE {
        color = PALETTE[id.x / PANEL];
        if id.x % PANEL == 0u { background = GRID; }
    }
    let reference = f32(params.sample_height) / 8.0;
    let ink = mix(background, color, trace_opacity(vec2u(id.x, level), reference, false));
    textureStore(plot, vec2i(id.xy), vec4f(ink, 1.0));
}
