#version 460
// A decoded picture that is smaller than the screen, enlarged along its edges instead of
// stretched: the brightness goes through the edge-adaptive upsampling of AMD's FidelityFX Super
// Resolution 1.0 (EASU, after ffx_fsr1.h; its licence is in LICENSES/FSR1-MIT.txt). The colour,
// which is stored at half size and which the eye places less exactly, is stretched as before.
// Reading the brightness four texels at a time and leaving flat ground to plain stretching are
// as in akira's shader (chiaki-ng/akira, AGPL-3.0), which showed that this runs well on a Switch.
layout (location = 0) in vec2 uv;
layout (location = 0) out vec4 rgba;
layout (binding = 0) uniform sampler2D luma;
layout (binding = 1) uniform sampler2D chroma;
layout (std140, binding = 0) uniform Colours {
    vec4 r, g, b;   // factors of y, u, v and what is added
    vec4 part;      // the visible part of the stored picture (xy), and its last texel's middle (zw)
    vec4 cpart;     // where colour samples sit (x), and their last texel's middle (zw)
    vec4 size;      // the visible picture in texels (xy), and one texel of the stored one (zw)
    vec4 opt;       // how much the edges are sharpened beyond that, 0 to 1 (x)
};

// Texels that differ by less than this are flat ground.
const float FLAT = 8.0 / 255.0;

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
    float bL, cL, eL, fL, gL, hL, iL, jL, kL, lL, nL, oL;
#ifndef NO_GATHER
    if (fp.x >= 1.0 && fp.y >= 1.0 && fp.x <= size.x - 3.0 && fp.y <= size.y - 3.0) {
        // Four texels at a time, around the corners between them: of each four, x is the one
        // down and left, y down and right, z up and right, w up and left.
        vec4 ga = textureGather(luma, fp * size.zw);
        vec4 gb = textureGather(luma, (fp + vec2(2.0, 0.0)) * size.zw);
        vec4 gc = textureGather(luma, (fp + vec2(0.0, 2.0)) * size.zw);
        vec4 gd = textureGather(luma, (fp + vec2(2.0, 2.0)) * size.zw);
        bL = ga.z, cL = gb.w;
        eL = ga.x, fL = ga.y, gL = gb.x, hL = gb.y;
        iL = gc.w, jL = gc.z, kL = gd.w, lL = gd.z;
        nL = gc.y, oL = gd.x;
    } else
#endif
    {
        // At the picture's rim: one by one, none from beyond it.
        bL = at(fp + vec2(0.0, -1.0)), cL = at(fp + vec2(1.0, -1.0));
        eL = at(fp + vec2(-1.0, 0.0)), fL = at(fp), gL = at(fp + vec2(1.0, 0.0)), hL = at(fp + vec2(2.0, 0.0));
        iL = at(fp + vec2(-1.0, 1.0)), jL = at(fp + vec2(0.0, 1.0)), kL = at(fp + vec2(1.0, 1.0)), lL = at(fp + vec2(2.0, 1.0));
        nL = at(fp + vec2(0.0, 2.0)), oL = at(fp + vec2(1.0, 2.0));
    }

    float lo = min(min(fL, gL), min(jL, kL)), hi = max(max(fL, gL), max(jL, kL));
    // What plain stretching gives: all there is to do on flat ground.
    float y = mix(mix(fL, gL, pp.x), mix(jL, kL, pp.x), pp.y);
    if (hi - lo >= FLAT) {
        vec2 dir = vec2(0.0);
        float len = 0.0;
        edge(dir, len, (1.0 - pp.x) * (1.0 - pp.y), bL, eL, fL, gL, jL);
        edge(dir, len, pp.x * (1.0 - pp.y), cL, fL, gL, hL, kL);
        edge(dir, len, (1.0 - pp.x) * pp.y, fL, iL, jL, kL, nL);
        edge(dir, len, pp.x * pp.y, gL, jL, kL, lL, oL);
        float dir2 = dot(dir, dir);
        bool none = dir2 < 1.0 / 32768.0;
        dir = none ? vec2(1.0, 0.0) : dir * inversesqrt(dir2);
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
        float edged = sum / weights;
        // Sharpened on request: further from the average around it. Like the upsampling itself
        // never brighter or darker than the four texels around the pixel: no halo beside an edge.
        float around = (bL + cL + eL + fL + gL + hL + iL + jL + kL + lL + nL + oL) / 12.0;
        y = clamp(edged + opt.x * (edged - around), lo, hi);
    }

    vec2 c = texture(chroma, min(uv * part.xy + vec2(cpart.x, 0.0), cpart.zw)).rg;
    vec4 v = vec4(y, c, 1.0);
    vec3 rgb = vec3(dot(r, v), dot(g, v), dot(b, v));
    // A grain of half a step: between two levels of brightness, bands turn into a smooth slope.
    float grain = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715)))) - 0.5;
    rgba = vec4(rgb + grain / 255.0, 1.0);
}
