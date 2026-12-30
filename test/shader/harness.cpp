// The shaders' text run on the CPU against a drawn test picture.
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>
#include <algorithm>
struct vec2 { float x, y; vec2() : x(0), y(0) {} explicit vec2(float a) : x(a), y(a) {} vec2(float a, float b) : x(a), y(b) {} };
static vec2 operator+(vec2 a, vec2 b) { return {a.x + b.x, a.y + b.y}; }
static vec2 operator-(vec2 a, vec2 b) { return {a.x - b.x, a.y - b.y}; }
static vec2 operator*(vec2 a, vec2 b) { return {a.x * b.x, a.y * b.y}; }
static vec2 operator+(vec2 a, float b) { return {a.x + b, a.y + b}; }
static vec2 operator-(vec2 a, float b) { return {a.x - b, a.y - b}; }
static vec2 operator*(vec2 a, float b) { return {a.x * b, a.y * b}; }
static vec2 &operator-=(vec2 &a, vec2 b) { a = a - b; return a; }
struct vec3 { float x, y, z; vec3() : x(0), y(0), z(0) {} vec3(float a, float b, float c) : x(a), y(b), z(c) {} };
static vec3 operator+(vec3 a, float b) { return {a.x + b, a.y + b, a.z + b}; }
struct vec4 { float x, y, z, w; vec4() : x(0), y(0), z(0), w(0) {} vec4(float a, float b, float c, float d) : x(a), y(b), z(c), w(d) {} vec4(float a, vec2 b, float d) : x(a), y(b.x), z(b.y), w(d) {} vec4(vec3 a, float d) : x(a.x), y(a.y), z(a.z), w(d) {} };
static vec2 xy(vec4 v) { return {v.x, v.y}; }
static vec2 zw(vec4 v) { return {v.z, v.w}; }
static float min(float a, float b) { return a < b ? a : b; }
static float max(float a, float b) { return a > b ? a : b; }
static float clamp(float v, float lo, float hi) { return min(max(v, lo), hi); }
static vec2 min(vec2 a, vec2 b) { return {min(a.x, b.x), min(a.y, b.y)}; }
static vec2 clamp(vec2 v, vec2 lo, vec2 hi) { return {clamp(v.x, lo.x, hi.x), clamp(v.y, lo.y, hi.y)}; }
static vec2 floor(vec2 v) { return {std::floor(v.x), std::floor(v.y)}; }
static float abs(float v) { return std::fabs(v); }
static float dot(vec2 a, vec2 b) { return a.x * b.x + a.y * b.y; }
static float dot(vec4 a, vec4 b) { return a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w; }
static float inversesqrt(float v) { return 1.0f / std::sqrt(v); }
static float fract(float v) { return v - std::floor(v); }
static float mix(float a, float b, float t) { return a * (1 - t) + b * t; }
// Where on the screen the pixel being drawn is.
static vec2 frag_xy;
// A stored image with linear filtering and clamped edges, as the Switch's sampler is set up.
struct Texel { float r, g; vec2 rg; };
struct sampler2D { int w = 0, h = 0, ch = 1; std::vector<float> d; long outside = 0; int vw = 0, vh = 0; };
static Texel fetch(sampler2D &s, int x, int y) {
    x = std::clamp(x, 0, s.w - 1), y = std::clamp(y, 0, s.h - 1);
    if (x >= s.vw || y >= s.vh) s.outside++;
    float a = s.d[(y * s.w + x) * s.ch], b = s.ch > 1 ? s.d[(y * s.w + x) * s.ch + 1] : 0;
    return {a, b, {a, b}};
}
static Texel texture(sampler2D &s, vec2 p) {
    float fx = p.x * s.w - 0.5f, fy = p.y * s.h - 0.5f;
    int x = (int)std::floor(fx), y = (int)std::floor(fy);
    float ax = fx - x, ay = fy - y;
    // Weights below 1/512 do not exist on the GPU either (8 bits of position inside a texel).
    ax = std::round(ax * 256) / 256, ay = std::round(ay * 256) / 256;
    Texel o{0, 0, {0, 0}};
    for (int j = 0; j < 2; j++) for (int i = 0; i < 2; i++) {
        float w = (i ? ax : 1 - ax) * (j ? ay : 1 - ay);
        if (w == 0) continue;
        Texel t = fetch(s, x + i, y + j);
        o.r += t.r * w, o.g += t.g * w;
    }
    o.rg = {o.r, o.g};
    return o;
}
static Texel textureLod(sampler2D &s, vec2 p, float) { return texture(s, p); }
// The four texels around a point: down-left, down-right, up-right, up-left.
static vec4 textureGather(sampler2D &s, vec2 p) {
    float fx = p.x * s.w - 0.5f, fy = p.y * s.h - 0.5f;
    int x = (int)std::floor(fx), y = (int)std::floor(fy);
    return {fetch(s, x, y + 1).r, fetch(s, x + 1, y + 1).r, fetch(s, x + 1, y).r, fetch(s, x, y).r};
}
#include "video.inc"
#include "sharp.inc"
// The same without reading four texels at a time: both must draw the same picture.
#define NO_GATHER
#include "single.inc"
#undef NO_GATHER

// The scene, anywhere at any sharpness: thin slanted lines, a ring, a checker, a ramp, letters' kind of strokes.
static float scene(float u, float v) {
    float x = u * 16, y = v * 9;
    float o = 0.15f + 0.25f * u;
    auto line = [&](float a, float b, float c, float w) { float d = std::fabs(a * x + b * y + c) / std::sqrt(a * a + b * b); return d < w ? 1.f : 0.f; };
    if (line(1, 3, -14, 0.03f) > 0 || line(3, 1, -20, 0.03f) > 0 || line(1, -1, -2, 0.02f) > 0) o = 0.95f;
    float r = std::hypot(x - 11.5f, y - 4.5f);
    if (r > 2.0f && r < 2.08f) o = 0.9f;
    if (r < 1.2f) o = 0.75f;
    if (x > 1 && x < 4 && y > 5.5f && y < 8) o = (((int)(x * 12) + (int)(y * 12)) & 1) ? 0.85f : 0.1f;
    if (x > 5 && x < 9 && y > 6 && y < 6.06f + 0.4f * (x - 5) / 4) o = 0.02f;
    if (y > 8.3f) o = u;
    return o;
}
static std::vector<float> render(int w, int h) {
    std::vector<float> d(w * h);
    const int S = 4;
    for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) {
        float a = 0;
        for (int j = 0; j < S; j++) for (int i = 0; i < S; i++) a += scene((x + (i + .5f) / S) / w, (y + (j + .5f) / S) / h);
        d[y * w + x] = a / (S * S);
    }
    return d;
}
static void pgm(const char *name, const std::vector<float> &d, int w, int h) {
    FILE *f = fopen(name, "wb");
    fprintf(f, "P5\n%d %d\n255\n", w, h);
    for (float v : d) fputc((int)std::lround(std::clamp(v, 0.f, 1.f) * 255), f);
    fclose(f);
}
struct K { vec4 r, g, b, part, cpart, size, opt; };
template <class Set, class Main> static std::vector<float> draw(int ow, int oh, Set set, Main run, vec2 *uvp, vec4 *out, long *bad) {
    std::vector<float> o(ow * oh);
    set();
    for (int y = 0; y < oh; y++) for (int x = 0; x < ow; x++) {
        *uvp = {(x + .5f) / ow, (y + .5f) / oh};
        frag_xy = {x + .5f, y + .5f};
        run();
        // Half a step of grain may reach past the ends, where the screen cuts it off.
        if (!(out->x >= -0.003f && out->x <= 1.003f) || std::isnan(out->x)) ++*bad;
        o[y * ow + x] = out->x;
    }
    return o;
}
static double psnr(const std::vector<float> &a, const std::vector<float> &b) {
    double e = 0;
    for (size_t i = 0; i < a.size(); i++) e += (a[i] - b[i]) * (double)(a[i] - b[i]);
    return 10 * std::log10(1.0 / (e / a.size()));
}
int main(int argc, char **argv) {
    int rc = 0;
    struct { int sw, sh, ow, oh; } cases[] = {{960, 540, 1280, 720}, {640, 360, 1280, 720}, {960, 540, 1920, 1080}, {1280, 720, 1920, 1080}, {640, 360, 1920, 1080}};
    for (auto c : cases) {
        // Stored as the decoder stores it: wider and taller than the picture, with rubbish around.
        int stw = (c.sw + 63) / 64 * 64 + 64, sth = (c.sh + 15) / 16 * 16 + 16;
        auto src = render(c.sw, c.sh), truth = render(c.ow, c.oh);
        sampler2D luma, chroma;
        luma.w = stw, luma.h = sth, luma.vw = c.sw, luma.vh = c.sh, luma.d.assign(stw * sth, 0);
        for (int y = 0; y < sth; y++) for (int x = 0; x < stw; x++) luma.d[y * stw + x] = (x < c.sw && y < c.sh) ? src[y * c.sw + x] : ((x + y) & 1 ? 1.f : 0.f);
        chroma.w = stw / 2, chroma.h = sth / 2, chroma.ch = 2, chroma.vw = c.sw / 2, chroma.vh = c.sh / 2, chroma.d.assign(stw / 2 * (sth / 2) * 2, 0.5f);
        // Brightness alone on the screen: y to all three.
        K k{{1, 0, 0, 0}, {1, 0, 0, 0}, {1, 0, 0, 0},
            {(float)c.sw / stw, (float)c.sh / sth, (c.sw - .5f) / stw, (c.sh - .5f) / sth},
            {.5f / stw, 0, (c.sw - 1.f) / stw, (c.sh - 1.f) / sth},
            {(float)c.sw, (float)c.sh, 1.f / stw, 1.f / sth}, {0, 0, 0, 0}};
        long bad1 = 0, bad2 = 0, bad3 = 0;
        auto plain = draw(c.ow, c.oh, [&] { video::luma = luma, video::chroma = chroma, video::r = k.r, video::g = k.g, video::b = k.b, video::part = k.part, video::cpart = k.cpart; }, video::shader_main, &video::uv, &video::rgba, &bad1);
        auto with = [&](float sharpen) {
            return draw(c.ow, c.oh, [&] { sharp::luma = luma, sharp::chroma = chroma, sharp::r = k.r, sharp::g = k.g, sharp::b = k.b, sharp::part = k.part, sharp::cpart = k.cpart, sharp::size = k.size, sharp::opt = {sharpen, 0, 0, 0}; }, sharp::shader_main, &sharp::uv, &sharp::rgba, &bad2);
        };
        auto edges = with(0);
        long out1 = video::luma.outside + video::chroma.outside, out2 = sharp::luma.outside + sharp::chroma.outside;
        auto more = with(1);
        out2 += sharp::luma.outside + sharp::chroma.outside;
        auto single = draw(c.ow, c.oh, [&] { single::luma = luma, single::chroma = chroma, single::r = k.r, single::g = k.g, single::b = k.b, single::part = k.part, single::cpart = k.cpart, single::size = k.size, single::opt = {1, 0, 0, 0}; }, single::shader_main, &single::uv, &single::rgba, &bad3);
        out2 += single::luma.outside;
        long differ = 0;
        for (size_t i = 0; i < more.size(); i++) differ += std::fabs(more[i] - single[i]) > 1e-6f;
        double p1 = psnr(plain, truth), p2 = psnr(edges, truth);
        // Sharper means more change from one pixel to the next where the picture has edges.
        auto change = [&](const std::vector<float> &v) { double e = 0; for (size_t i = 1; i < v.size(); i++) e += (v[i] - v[i - 1]) * (double)(v[i] - v[i - 1]); return e / v.size(); };
        double e1 = change(plain), e2 = change(edges), e3 = change(more);
        printf("%dx%d -> %dx%d: stretched %.2f dB, along edges %.2f dB, sharpened %.2f dB of the true picture; edges %.0f%% and %.0f%% as strong; out of range %ld / %ld; read outside the picture %ld / %ld; four at a time differs in %ld\n", c.sw, c.sh, c.ow, c.oh, p1, p2, psnr(more, truth), 100 * e2 / e1, 100 * e3 / e1, bad1, bad2 + bad3, out1, out2, differ);
        if (bad1 || bad2 || bad3 || out1 || out2 || differ || e2 <= e1 || e3 <= e2 || p2 < p1 - 2) rc = 1;
        if (argc > 1 && c.sw == 960 && c.ow == 1280) {
            char n[200];
            snprintf(n, sizeof n, "%s/plain.pgm", argv[1]), pgm(n, plain, c.ow, c.oh);
            snprintf(n, sizeof n, "%s/edges.pgm", argv[1]), pgm(n, edges, c.ow, c.oh);
            snprintf(n, sizeof n, "%s/more.pgm", argv[1]), pgm(n, more, c.ow, c.oh);
            snprintf(n, sizeof n, "%s/truth.pgm", argv[1]), pgm(n, truth, c.ow, c.oh);
        }
    }
    return rc;
}
