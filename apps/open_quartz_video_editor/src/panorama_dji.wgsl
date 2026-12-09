// OpenQuartz DJI calibrated preview
const outputAspect: f32 = 2.000000000;
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> Perspective: u32;
@group(0) @binding(3) var<uniform> Horizontal_FOV: f32;
@group(0) @binding(4) var<uniform> Yaw: f32;
@group(0) @binding(5) var<uniform> Pitch: f32;

struct Lens {
    cameraFromRig: vec4f,
    focal: vec2f,
    center: vec2f,
    radial: vec4f,
    radial5: f32,
    tangent: vec2f,
    pictureX: vec3f,
    pictureY: vec3f,
    limit: f32,
}

fn rotate(direction: vec3f, q: vec4f) -> vec3f {
    let t = 2.0 * cross(q.xyz, direction);
    return direction + q.w * t + cross(q.xyz, t);
}

fn lens_color(rig: vec3f, lens: Lens, side: f32) -> vec4f {
    let ray = rotate(rig, lens.cameraFromRig);
    let radius = length(ray.xy);
    let theta = atan2(radius, ray.z);
    if theta >= lens.limit {
        return vec4f(0.0);
    }
    let theta2 = theta * theta;
    let k = lens.radial;
    let distance = theta * (1.0 + theta2 * (k.x + theta2 *
        (k.y + theta2 * (k.z + theta2 * (k.w + theta2 * lens.radial5)))));
    let p = ray.xy * (distance / max(radius, 0.000001));
    let p2 = p * p;
    let r2 = p2.x + p2.y;
    let xy2 = 2.0 * p.x * p.y;
    let distortion = vec2f(lens.tangent.x * xy2 + lens.tangent.y * (r2 + 2.0 * p2.x),
        lens.tangent.x * (r2 + 2.0 * p2.y) + lens.tangent.y * xy2);
    let calibrated = vec3f(lens.center + lens.focal * (p + distortion), 1.0);
    let local = vec2f(dot(lens.pictureX, calibrated), dot(lens.pictureY, calibrated));
    if any(local <= vec2f(0.0)) || any(local >= vec2f(1.0)) {
        return vec4f(0.0);
    }
    let color = textureSampleLevel(image, imageSampler, vec2f((local.x + side) * 0.5, local.y), 0.0);
    return vec4f(color.rgb, smoothstep(0.0, 0.14, lens.limit - theta));
}

@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
    let lon = (uv.x - 0.5) * 6.283185307;
    let lat = (0.5 - uv.y) * 3.141592654;
    var view = vec3f(sin(lon) * cos(lat), sin(lat), cos(lon) * cos(lat));
    if Perspective == 1u {
        let scale = tan(radians(clamp(Horizontal_FOV, 10.0, 160.0)) * 0.5);
        let centered = (uv - vec2f(0.5)) * 2.0;
        view = normalize(vec3f(centered.x * scale, -centered.y * scale / outputAspect, 1.0));
    }
    let pitch = radians(-Pitch) * 0.5;
    let yaw = radians(Yaw) * 0.5;
    view = rotate(rotate(view, vec4f(sin(pitch), 0.0, 0.0, cos(pitch))),
        vec4f(0.0, sin(yaw), 0.0, cos(yaw)));
    let rig = vec3f(view.x, -view.y, view.z);
    let first = lens_color(rig, FIRST_LENS, 0.0);
    let second = lens_color(rig, SECOND_LENS, 1.0);
    let weight = first.a + second.a;
    if weight <= 0.0 {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    return vec4f((first.rgb * first.a + second.rgb * second.a) / weight, 1.0);
}
