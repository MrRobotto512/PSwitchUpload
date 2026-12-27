#version 460
// The menu and the statistics over the picture; its colours are already multiplied by alpha.
layout (location = 0) in vec2 uv;
layout (location = 0) out vec4 rgba;
layout (binding = 0) uniform sampler2D picture;
void main() { rgba = texture(picture, uv); }
