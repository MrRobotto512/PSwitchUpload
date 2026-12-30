#version 460
// A picture decoded on the processor, 10 bits a colour: brightness at full size and two colour
// planes at half, to RGB. One made for an HDR screen is brought down to what this screen shows,
// the way the app does it for the PS5's HDR screenshots.
layout (location = 0) in vec2 uv;
layout (location = 0) out vec4 rgba;
layout (binding = 0) uniform sampler2D luma;
layout (binding = 1) uniform sampler2D blue;
layout (binding = 2) uniform sampler2D red;
layout (std140, binding = 0) uniform Colours {
    vec4 r, g, b;   // factors of y, u, v and what is added
    vec4 part;      // the visible part of the stored picture (xy), and its last texel's middle (zw)
    vec4 cpart;     // where colour samples sit (x), and their last texel's middle (zw)
    vec4 size;
    vec4 opt;       // y: made for an HDR screen (PQ, Rec.2020); z: the light that becomes white, 1 being 100 nits
};
// SMPTE ST 2084: a code to light, 1 being 100 nits.
vec3 light(vec3 code) {
    vec3 p = pow(clamp(code, 0.0, 1.0), vec3(1.0 / 78.84375));
    return 100.0 * pow(max(p - 0.8359375, 0.0) / (18.8515625 - 18.6875 * p), vec3(1.0 / 0.1593017578125));
}
void main() {
    vec2 at = uv * part.xy;
    vec2 c = min(at + vec2(cpart.x, 0.0), cpart.zw);
    vec4 v = vec4(texture(luma, min(at, part.zw)).r, texture(blue, c).r, texture(red, c).r, 1.0);
    vec3 rgb = vec3(dot(r, v), dot(g, v), dot(b, v));
    if (opt.y > 0.5) {
        vec3 l = light(rgb);
        // Rec.2020's colours to this screen's.
        l = max(vec3(dot(vec3(1.6605, -0.5876, -0.0728), l), dot(vec3(-0.1246, 1.1329, -0.0083), l), dot(vec3(-0.0182, -0.1006, 1.1187), l)), 0.0);
        // Bright parts are pressed together instead of cut off, then the screen's own curve (sRGB).
        l = min(l * (1.0 + l / (opt.z * opt.z)) / (1.0 + l), 1.0);
        rgb = mix(12.92 * l, 1.055 * pow(l, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), l));
    }
    rgba = vec4(rgb, 1.0);
}
