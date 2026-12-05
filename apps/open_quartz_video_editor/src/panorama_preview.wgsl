// OpenQuartz X4 calibrated preview
const outputAspect: f32 = SEQUENCE_ASPECT;
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> Perspective: f32;
@group(0) @binding(3) var<uniform> Horizontal_FOV: f32;
@group(0) @binding(4) var<uniform> Yaw: f32;
@group(0) @binding(5) var<uniform> Pitch: f32;

fn rotate_x(direction: vec3f, a: f32) -> vec3f {
    return vec3f(direction.x, cos(a)*direction.y - sin(a)*direction.z, sin(a)*direction.y + cos(a)*direction.z);
}
fn rotate_y(direction: vec3f, a: f32) -> vec3f {
    return vec3f(cos(a)*direction.x + sin(a)*direction.z, direction.y, -sin(a)*direction.x + cos(a)*direction.z);
}
fn rotate_z(direction: vec3f, a: f32) -> vec3f {
    return vec3f(cos(a)*direction.x - sin(a)*direction.y, sin(a)*direction.x + cos(a)*direction.y, direction.z);
}

fn lens_color(direction: vec3f, optical: vec4f, mei: vec4f, p: vec2f, side: f32) -> vec4f {
    let angle = atan2(length(direction.xy), direction.z);
    if angle >= 1.75 {
        return vec4f(0.0);
    }
    let point = vec2f(direction.x, -direction.y) / (direction.z + mei.x);
    let squared = point * point;
    let r2 = squared.x + squared.y;
    let radial = 1.0 + r2 * (mei.y + r2 * (mei.z + r2 * mei.w));
    let cross_term = 2.0 * point.x * point.y;
    let tangent = vec2f(p.x * cross_term + p.y * (r2 + 2.0 * squared.x),
                        p.x * (r2 + 2.0 * squared.y) + p.y * cross_term);
    let local = optical.zw + optical.xy * (point * radial + tangent);
    if any(local <= vec2f(0.0)) || any(local >= vec2f(1.0)) {
        return vec4f(0.0);
    }
    let weight = smoothstep(0.0, 0.20, 1.75 - angle);
    let color = textureSampleLevel(image, imageSampler, vec2f((local.x + side) * 0.5, local.y), 0.0);
    return vec4f(color.rgb * weight, weight);
}

@fragment
fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
    let lon = (uv.x - 0.5) * 6.283185307;
    let lat = (0.5 - uv.y) * 3.141592654;
    var direction = vec3f(sin(lon) * cos(lat), sin(lat), cos(lon) * cos(lat));
    if Perspective >= 0.5 {
        let scale = tan(radians(clamp(Horizontal_FOV, 10.0, 160.0)) * 0.5);
        let centered = (uv - vec2f(0.5)) * 2.0;
        direction = normalize(vec3f(centered.x * scale, -centered.y * scale / outputAspect, 1.0));
    }
    direction = rotate_y(rotate_x(direction, -radians(Pitch)), radians(Yaw));
    let rear = REAR_RESIDUAL;
    let aligned = rotate_z(rotate_y(rotate_x(direction, rear.x), rear.y), rear.z);
    let front_color = lens_color(direction, FRONT_CALIBRATION);
    let rear_color = lens_color(vec3f(-aligned.x, aligned.y, -aligned.z), REAR_CALIBRATION);
    let combined = front_color + rear_color;
    return vec4f(combined.rgb / max(combined.a, 0.000001), 1.0);
}
