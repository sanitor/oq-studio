#version 450
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 color;
layout(set = 0, binding = 0) uniform sampler2D surface;
layout(push_constant) uniform Crop { vec2 scale; vec2 offset; } crop;
void main() {
    color = vec4(texture(surface, uv * crop.scale + crop.offset).rgb, 1.0);
}
