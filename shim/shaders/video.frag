#version 460
// A decoded picture: brightness at full size, colour at half, to RGB.
layout (location = 0) in vec2 uv;
layout (location = 0) out vec4 rgba;
layout (binding = 0) uniform sampler2D luma;
layout (binding = 1) uniform sampler2D chroma;
layout (std140, binding = 0) uniform Colours {
    vec4 r, g, b;   // factors of y, u, v and what is added
    vec4 part;      // the visible part of the stored picture (xy), and its last texel's middle (zw)
    vec4 cpart;     // where colour samples sit (x), and their last texel's middle (zw)
};
void main() {
    vec2 at = uv * part.xy;
    float y = texture(luma, min(at, part.zw)).r;
    vec2 c = texture(chroma, min(at + vec2(cpart.x, 0.0), cpart.zw)).rg;
    vec4 v = vec4(y, c, 1.0);
    rgba = vec4(dot(r, v), dot(g, v), dot(b, v), 1.0);
}
