// OpenQuartz X4 calibrated preview
const outputAspect: f32 = SEQUENCE_ASPECT;
const halfFov: f32 = STITCH_HALF_FOV;
const blendBelt: f32 = STITCH_BLEND_BELT;
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> Perspective: f32;
@group(0) @binding(3) var<uniform> Horizontal_FOV: f32;
@group(0) @binding(4) var<uniform> Yaw: f32;
@group(0) @binding(5) var<uniform> Pitch: f32;
@group(0) @binding(6) var<uniform> Stabilization: f32;
@group(0) @binding(7) var<uniform> Horizon_Lock: f32;
@group(0) @binding(8) var<uniform> MotionX: f32;
@group(0) @binding(9) var<uniform> MotionY: f32;
@group(0) @binding(10) var<uniform> MotionZ: f32;
@group(0) @binding(11) var<uniform> GravityX: f32;
@group(0) @binding(12) var<uniform> GravityY: f32;
@group(0) @binding(13) var<uniform> GravityZ: f32;

fn rotate_x(direction: vec3f, a: f32) -> vec3f {
    return vec3f(direction.x, cos(a)*direction.y - sin(a)*direction.z, sin(a)*direction.y + cos(a)*direction.z);
}
fn rotate_y(direction: vec3f, a: f32) -> vec3f {
    return vec3f(cos(a)*direction.x + sin(a)*direction.z, direction.y, -sin(a)*direction.x + cos(a)*direction.z);
}
fn rotate_z(direction: vec3f, a: f32) -> vec3f {
    return vec3f(cos(a)*direction.x - sin(a)*direction.y, sin(a)*direction.x + cos(a)*direction.y, direction.z);
}

fn calibrated_ray(body: vec3f, angles: vec3f) -> vec3f {
    // INSV angles encode a body-to-lens rotation in image axes (Y down).
    return rotate_z(rotate_y(rotate_x(body, angles.x), angles.y + 1.570796327), angles.z);
}

fn lens_color(direction: vec3f, optical: vec4f, mei: vec4f, p: vec2f, side: f32) -> vec4f {
    let angle = atan2(length(direction.xy), direction.z);
    if angle >= halfFov {
        return vec4f(0.0, 0.0, 0.0, -1.0);
    }
    let point = direction.xy / (direction.z + mei.x);
    let squared = point * point;
    let r2 = squared.x + squared.y;
    let radial = 1.0 + r2 * (mei.y + r2 * (mei.z + r2 * mei.w));
    let cross_term = 2.0 * point.x * point.y;
    let tangent = vec2f(p.x * cross_term + p.y * (r2 + 2.0 * squared.x),
                        p.x * (r2 + 2.0 * squared.y) + p.y * cross_term);
    let local = optical.zw + optical.xy * (point * radial + tangent);
    if any(local <= vec2f(0.0)) || any(local >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, -1.0);
    }
    let color = textureSampleLevel(image, imageSampler, vec2f((local.x + side) * 0.5, local.y), 0.0);
    return vec4f(color.rgb, angle);
}

fn seam_weight(angle: f32) -> f32 {
    if blendBelt < 0.0 {
        return smoothstep(0.0, 0.20, halfFov - angle);
    }
    let hemisphere = 1.570796327;
    let alpha = clamp(0.5 + (hemisphere - angle) / max(blendBelt, 0.000001), 0.0, 1.0);
    if alpha <= 0.5 {
        return 0.5 * pow(2.0 * alpha, 5.2);
    }
    return 1.0 - 0.5 * pow(2.0 * (1.0 - alpha), 5.2);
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
    let stabilization = clamp(Stabilization, 0.0, 1.0);
    let up = vec3f(GravityX, GravityY, GravityZ);
    if Horizon_Lock >= 0.5 && length(up) > 0.5 {
        let vertical = normalize(up);
        let heading = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(vertical.z) > 0.999);
        let right = normalize(cross(vertical, heading));
        direction = mat3x3f(right, vertical, cross(right, vertical))
            * rotate_y(direction, -MotionY * stabilization);
    } else {
        direction = rotate_z(rotate_y(rotate_x(direction, -MotionX * stabilization),
            -MotionY * stabilization), -MotionZ * stabilization);
    }
    // Keep zero yaw facing the front lens, then express the ray in the rig basis.
    let body = vec3f(-direction.z, -direction.x, -direction.y);
    let front = calibrated_ray(body, FRONT_ANGLES);
    let rear_direction = rotate_z(direction, REAR_ROLL);
    let rear_body = vec3f(-rear_direction.z, -rear_direction.x, -rear_direction.y);
    let rear = calibrated_ray(rear_body, REAR_ANGLES);
    let front_color = lens_color(front, FRONT_CALIBRATION);
    let rear_color = lens_color(vec3f(-rear.x, rear.y, -rear.z), REAR_CALIBRATION);
    // Lens coverage and feathering are independent. A valid single eye still
    // covers the ray if the other falls outside its circle or decoded tile.
    if front_color.a < 0.0 {
        return vec4f(rear_color.rgb, 1.0);
    }
    if rear_color.a < 0.0 {
        return vec4f(front_color.rgb, 1.0);
    }
    let front_weight = seam_weight(front_color.a);
    let rear_weight = seam_weight(rear_color.a);
    let total = front_weight + rear_weight;
    if total <= 0.000001 {
        return vec4f(select(rear_color.rgb, front_color.rgb, front_color.a <= rear_color.a), 1.0);
    }
    return vec4f((front_color.rgb * front_weight + rear_color.rgb * rear_weight) / total, 1.0);
}
