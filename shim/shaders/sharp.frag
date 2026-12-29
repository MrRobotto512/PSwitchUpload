#version 460
// A decoded picture that is smaller than the screen, enlarged along its edges instead of
// stretched: the brightness goes through the edge-adaptive upsampling of AMD's FidelityFX Super
// Resolution 1.0 (EASU, after ffx_fsr1.h; its licence is in LICENSES/FSR1-MIT.txt). The colour,
// which is stored at half size and which the eye places less exactly, is stretched as before.
layout (location = 0) in vec2 uv;
layout (location = 0) out vec4 rgba;
layout (binding = 0) uniform sampler2D luma;
layout (binding = 1) uniform sampler2D chroma;
layout (std140, binding = 0) uniform Colours {
    vec4 r, g, b;   // factors of y, u, v and what is added
    vec4 part;      // the visible part of the stored picture (xy), and its last texel's middle (zw)
    vec4 cpart;     // where colour samples sit (x), and their last texel's middle (zw)
    vec4 size;      // the visible picture in texels (xy), and one texel of the stored one (zw)
};

// The brightness of texel p (whole numbers), the edge's own beyond the picture.
float at(vec2 p) {
    vec2 q = clamp(p, vec2(0.0), size.xy - 1.0);
    return textureLod(luma, (q + 0.5) * size.zw, 0.0).r;
}

// One of the four texels around the pixel adds its share w to the edge's direction and strength.
//    a
//  b c d
//    e
void edge(inout vec2 dir, inout float len, float w, float a, float b, float c, float d, float e) {
    float dirX = d - b;
    float lenX = clamp(abs(dirX) / max(max(abs(d - c), abs(c - b)), 1.0 / 4096.0), 0.0, 1.0);
    dir.x += dirX * w;
    len += lenX * lenX * w;
    float dirY = e - a;
    float lenY = clamp(abs(dirY) / max(max(abs(e - c), abs(c - a)), 1.0 / 4096.0), 0.0, 1.0);
    dir.y += dirY * w;
    len += lenY * lenY * w;
}

// One texel's weight: a window turned along the edge and narrowed across it.
void tap(inout float sum, inout float weights, vec2 off, vec2 dir, vec2 len, float lob, float clp, float l) {
    vec2 v = vec2(off.x * dir.x + off.y * dir.y, off.y * dir.x - off.x * dir.y) * len;
    float d2 = min(dot(v, v), clp);
    float wb = 0.4 * d2 - 1.0;
    float wa = lob * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = 1.5625 * wb - 0.5625;
    float w = wb * wa;
    sum += l * w;
    weights += w;
}

void main() {
    // Where this pixel's middle lies among the picture's texels: f is the one up and left.
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    vec2 pp = uv * size.xy - 0.5;
    vec2 fp = floor(pp);
    pp -= fp;
    float bL = at(fp + vec2(0.0, -1.0)), cL = at(fp + vec2(1.0, -1.0));
    float eL = at(fp + vec2(-1.0, 0.0)), fL = at(fp), gL = at(fp + vec2(1.0, 0.0)), hL = at(fp + vec2(2.0, 0.0));
    float iL = at(fp + vec2(-1.0, 1.0)), jL = at(fp + vec2(0.0, 1.0)), kL = at(fp + vec2(1.0, 1.0)), lL = at(fp + vec2(2.0, 1.0));
    float nL = at(fp + vec2(0.0, 2.0)), oL = at(fp + vec2(1.0, 2.0));

    vec2 dir = vec2(0.0);
    float len = 0.0;
    edge(dir, len, (1.0 - pp.x) * (1.0 - pp.y), bL, eL, fL, gL, jL);
    edge(dir, len, pp.x * (1.0 - pp.y), cL, fL, gL, hL, kL);
    edge(dir, len, (1.0 - pp.x) * pp.y, fL, iL, jL, kL, nL);
    edge(dir, len, pp.x * pp.y, gL, jL, kL, lL, oL);
    float dir2 = dot(dir, dir);
    bool flat_ = dir2 < 1.0 / 32768.0;
    dir = flat_ ? vec2(1.0, 0.0) : dir * inversesqrt(dir2);
    len = len * 0.5;
    len *= len;
    // From a round window on flat ground to a long, narrow one on an edge.
    float stretch = 1.0 / max(abs(dir.x), abs(dir.y));
    vec2 len2 = vec2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    float lob = 0.5 - 0.29 * len;
    float clp = 1.0 / lob;

    float sum = 0.0, weights = 0.0;
    tap(sum, weights, vec2(0.0, -1.0) - pp, dir, len2, lob, clp, bL);
    tap(sum, weights, vec2(1.0, -1.0) - pp, dir, len2, lob, clp, cL);
    tap(sum, weights, vec2(-1.0, 1.0) - pp, dir, len2, lob, clp, iL);
    tap(sum, weights, vec2(0.0, 1.0) - pp, dir, len2, lob, clp, jL);
    tap(sum, weights, vec2(0.0, 0.0) - pp, dir, len2, lob, clp, fL);
    tap(sum, weights, vec2(-1.0, 0.0) - pp, dir, len2, lob, clp, eL);
    tap(sum, weights, vec2(1.0, 1.0) - pp, dir, len2, lob, clp, kL);
    tap(sum, weights, vec2(2.0, 1.0) - pp, dir, len2, lob, clp, lL);
    tap(sum, weights, vec2(2.0, 0.0) - pp, dir, len2, lob, clp, hL);
    tap(sum, weights, vec2(1.0, 0.0) - pp, dir, len2, lob, clp, gL);
    tap(sum, weights, vec2(1.0, 2.0) - pp, dir, len2, lob, clp, oL);
    tap(sum, weights, vec2(0.0, 2.0) - pp, dir, len2, lob, clp, nL);
    // Never brighter or darker than the four texels around the pixel: no halo beside an edge.
    float y = clamp(sum / weights, min(min(fL, gL), min(jL, kL)), max(max(fL, gL), max(jL, kL)));

    vec2 c = texture(chroma, min(uv * part.xy + vec2(cpart.x, 0.0), cpart.zw)).rg;
    vec4 v = vec4(y, c, 1.0);
    rgba = vec4(dot(r, v), dot(g, v), dot(b, v), 1.0);
}
