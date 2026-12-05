// A lens rotation maps camera-space directions into lens space, where +Z is
// the optical axis and +Y points up. UV geometry is relative to each lens view.
struct Lens {
    camera_to_lens: mat3x3<f32>,
    center_uv: vec2<f32>,
    radius_uv: vec2<f32>,
    view_origin: vec2<f32>,
    view_extent: vec2<f32>,
    half_fov: f32,
    feather: f32,
    // MEI fields use coordinates in the decoded lens view, prior to proxy packing.
    mei_focal_and_center: vec4<f32>,
    mei_xi_and_radial: vec4<f32>,
    mei_model_and_tangential: vec4<f32>,
}

struct StitchParams {
    output_to_camera: mat3x3<f32>,
    front: Lens,
    rear: Lens,
    // x selects rectilinear output, y is tan(horizontal FOV / 2),
    // and z is sequence width / sequence height.
    projection: vec4<f32>,
}

@group(0) @binding(0) var front_image: texture_2d<f32>;
@group(0) @binding(1) var rear_image: texture_2d<f32>;
@group(0) @binding(2) var lens_sampler: sampler;
@group(0) @binding(3) var<uniform> params: StitchParams;

fn sphere_direction(uv: vec2<f32>) -> vec3<f32> {
    let longitude = (uv.x - 0.5) * 6.283185307;
    let latitude = (0.5 - uv.y) * 3.141592654;
    return vec3(sin(longitude) * cos(latitude), sin(latitude), cos(longitude) * cos(latitude));
}

fn output_direction(uv: vec2<f32>) -> vec3<f32> {
    if params.projection.x < 0.5 {
        return sphere_direction(uv);
    }
    let centered = (uv - vec2(0.5)) * 2.0;
    let scale = params.projection.y;
    return normalize(vec3(centered.x * scale, -centered.y * scale / params.projection.z, 1.0));
}

// Each calibrated view may cover a full texture or a crop of a packed proxy.
fn lens_coordinate(lens: Lens, camera_direction: vec3<f32>) -> vec3<f32> {
    let direction = lens.camera_to_lens * camera_direction;
    let axis_distance = length(direction.xy);
    let angle = atan2(axis_distance, direction.z);
    let radial = vec2(direction.x, -direction.y) / max(axis_distance, 0.000001);
    var local = lens.center_uv + radial * lens.radius_uv * (angle / lens.half_fov);
    if lens.mei_model_and_tangential.x > 0.5 {
        let divisor = direction.z + lens.mei_xi_and_radial.x * length(direction);
        if divisor <= 0.000001 {
            return vec3(0.0);
        }
        let point = vec2(direction.x, -direction.y) / divisor;
        let squared = point * point;
        let radius_squared = squared.x + squared.y;
        let k = lens.mei_xi_and_radial.yzw;
        let radial_scale = 1.0 + radius_squared * (k.x + radius_squared * (k.y + radius_squared * k.z));
        let p = lens.mei_model_and_tangential.yz;
        let cross_term = 2.0 * point.x * point.y;
        let tangent = vec2(
            p.x * cross_term + p.y * (radius_squared + 2.0 * squared.x),
            p.x * (radius_squared + 2.0 * squared.y) + p.y * cross_term,
        );
        local = lens.mei_focal_and_center.zw + lens.mei_focal_and_center.xy * (point * radial_scale + tangent);
    }
    if angle >= lens.half_fov || any(local < vec2(0.0)) || any(local > vec2(1.0)) {
        return vec3(0.0);
    }
    let weight = smoothstep(0.0, max(lens.feather, 0.000001), lens.half_fov - angle);
    return vec3(lens.view_origin + lens.view_extent * local, weight);
}

@fragment
fn main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let direction = params.output_to_camera * output_direction(uv);
    let front = lens_coordinate(params.front, direction);
    let rear = lens_coordinate(params.rear, direction);
    let front_color = textureSampleLevel(front_image, lens_sampler, front.xy, 0.0);
    let rear_color = textureSampleLevel(rear_image, lens_sampler, rear.xy, 0.0);
    let total = front.z + rear.z;
    if total <= 0.0 {
        return vec4(0.0);
    }
    return (front_color * front.z + rear_color * rear.z) / total;
}
