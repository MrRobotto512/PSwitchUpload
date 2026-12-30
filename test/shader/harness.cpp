// The shaders' text run on the CPU against a drawn test picture.
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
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
struct vec3 { float x, y, z; vec3() : x(0), y(0), z(0) {} explicit vec3(float a) : x(a), y(a), z(a) {} vec3(float a, float b, float c) : x(a), y(b), z(c) {} };
static vec3 operator+(vec3 a, float b) { return {a.x + b, a.y + b, a.z + b}; }
static vec3 operator+(float a, vec3 b) { return b + a; }
static vec3 operator-(vec3 a, float b) { return {a.x - b, a.y - b, a.z - b}; }
static vec3 operator-(float a, vec3 b) { return {a - b.x, a - b.y, a - b.z}; }
static vec3 operator*(vec3 a, float b) { return {a.x * b, a.y * b, a.z * b}; }
static vec3 operator*(float a, vec3 b) { return b * a; }
static vec3 operator*(vec3 a, vec3 b) { return {a.x * b.x, a.y * b.y, a.z * b.z}; }
static vec3 operator/(vec3 a, float b) { return {a.x / b, a.y / b, a.z / b}; }
static vec3 operator/(vec3 a, vec3 b) { return {a.x / b.x, a.y / b.y, a.z / b.z}; }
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
static float dot(vec3 a, vec3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
static vec3 pow(vec3 a, vec3 b) { return {std::pow(a.x, b.x), std::pow(a.y, b.y), std::pow(a.z, b.z)}; }
static vec3 clamp(vec3 v, float lo, float hi) { return {clamp(v.x, lo, hi), clamp(v.y, lo, hi), clamp(v.z, lo, hi)}; }
static vec3 max(vec3 a, float b) { return {max(a.x, b), max(a.y, b), max(a.z, b)}; }
static vec3 min(vec3 a, float b) { return {min(a.x, b), min(a.y, b), min(a.z, b)}; }
static vec3 mix(vec3 a, vec3 b, vec3 t) { return {mix(a.x, b.x, t.x), mix(a.y, b.y, t.y), mix(a.z, b.z, t.z)}; }
static vec3 step(vec3 edge, vec3 v) { return {v.x < edge.x ? 0.f : 1.f, v.y < edge.y ? 0.f : 1.f, v.z < edge.z ? 0.f : 1.f}; }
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
#include "deep.inc"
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
// ---- pictures of 10 bits a colour decoded on the processor (deep.frag)

// What video.c works out for such a picture: BT.2020, 64 to 940, 10 bits in a texel of 16.
static K deep_k(int w, int h, int stw, int sth, bool hdr, float white) {
    float kr = 0.2627f, kb = 0.0593f, kg = 1 - kr - kb, top = 65535.f / 1023;
    float ys = 1023.f / 876 * top, cs = 1023.f / 896 * top, y0 = 64.f / 1023 / top, c0 = 512.f / 1023 / top;
    float rv = 2 * (1 - kr) * cs, bu = 2 * (1 - kb) * cs, gu = -bu * kb / kg, gv = -rv * kr / kg;
    return K{{ys, 0, rv, -ys * y0 - rv * c0}, {ys, gu, gv, -ys * y0 - (gu + gv) * c0}, {ys, bu, 0, -ys * y0 - bu * c0},
             {(float)w / stw, (float)h / sth, (w - .5f) / stw, (h - .5f) / sth}, {.5f / stw, 0, (w - 1.f) / stw, (h - 1.f) / sth},
             {(float)w, (float)h, 1.f / stw, 1.f / sth}, {0, hdr ? 1.f : 0.f, white, 0}};
}
static void deep_set(const sampler2D &y, const sampler2D &u, const sampler2D &v, const K &k) {
    deep::luma = y, deep::blue = u, deep::red = v;
    deep::r = k.r, deep::g = k.g, deep::b = k.b, deep::part = k.part, deep::cpart = k.cpart, deep::size = k.size, deep::opt = k.opt;
}
static vec4 deep_at(float u, float v) {
    deep::uv = {u, v};
    deep::shader_main();
    return deep::rgba;
}
// The curve for HDR's codes (SMPTE ST 2084), the other way: light, 1 being 100 nits, to a code.
static double pq_code(double light) {
    double y = std::pow(light / 100, 0.1593017578125);
    return std::pow((0.8359375 + 18.8515625 * y) / (1 + 18.6875 * y), 78.84375);
}
static double srgb(double l) { return l <= 0.0031308 ? 12.92 * l : 1.055 * std::pow(l, 1 / 2.4) - 0.055; }
static int deep_checks() {
    int bad = 0;
    // A grey ramp over the width, rubbish around the picture as a decoder leaves it.
    const int w = 512, h = 32, stw = 640, sth = 64;
    sampler2D y, u, v;
    y.w = stw, y.h = sth, y.vw = w, y.vh = h, y.d.assign(stw * sth, 1.f);
    for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) y.d[j * stw + i] = (64 + 876.f * i / (w - 1)) / 65535;
    u.w = stw / 2, u.h = sth / 2, u.vw = w / 2, u.vh = h / 2, u.d.assign(stw / 2 * (sth / 2), 0.f);
    for (int j = 0; j < h / 2; j++) for (int i = 0; i < w / 2; i++) u.d[j * (stw / 2) + i] = 512.f / 65535;
    v = u;
    for (int hdr = 0; hdr < 2; hdr++) {
        deep_set(y, u, v, deep_k(w, h, stw, sth, hdr, 10));
        float before = -1;
        for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) {
            vec4 o = deep_at((i + .5f) / w, (j + .5f) / h);
            bool grey = std::fabs(o.x - o.y) < 0.004f && std::fabs(o.z - o.y) < 0.004f, in = o.x >= -0.003f && o.x <= 1.003f;
            if (!grey || !in || std::isnan(o.x) || (j == 0 && o.y < before - 1e-4f)) {
                if (!bad) printf("10 bits%s: at %d,%d the ramp gives %g %g %g after %g\n", hdr ? ", HDR" : "", i, j, o.x, o.y, o.z, before);
                bad = 1;
            }
            if (j == 0) before = o.y;
        }
        long outside = deep::luma.outside + deep::blue.outside + deep::red.outside;
        if (outside) bad = 1;
        // Black, white as a normal screen has it (100 nits), and the brightest this screen is given (1000 nits).
        auto code = [&](double c) { return deep_at((float)(c * (w - 1) + .5) / w, 0.5f).y; };
        float black = code(0), ends = code(1);
        if (hdr) {
            double want = srgb(1.0 * (1 + 1.0 / 100) / 2);
            float white = code(pq_code(1)), top = code(pq_code(10));
            printf("10 bits, HDR: black %.3f, 100 nits %.3f (%.3f by the sums), 1000 nits %.3f, 10000 nits %.3f; read outside the picture %ld\n", black, white, want, top, ends, outside);
            if (black > 0.004f || std::fabs(white - want) > 0.01 || top < 0.985f || ends < 0.999f) bad = 1;
        } else {
            printf("10 bits: black %.3f, white %.3f; read outside the picture %ld\n", black, ends, outside);
            if (black > 0.004f || std::fabs(ends - 1) > 0.004f) bad = 1;
        }
    }
    // Rec.2020's pure colours stay the colour they are.
    y.d.assign(stw * sth, 0), u.d.assign(u.d.size(), 0), v.d.assign(v.d.size(), 0);
    const float prim[3][3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
    for (int p = 0; p < 3; p++) {
        // 200 nits of one colour, through BT.2020's own sums to y, u, v.
        double c = pq_code(2), R = prim[p][0] * c, G = prim[p][1] * c, B = prim[p][2] * c, Y = 0.2627 * R + 0.6780 * G + 0.0593 * B;
        double U = (B - Y) / 1.8814, V = (R - Y) / 1.4746;
        std::fill(y.d.begin(), y.d.end(), (float)((64 + 876 * Y) / 65535));
        std::fill(u.d.begin(), u.d.end(), (float)((512 + 896 * U) / 65535));
        std::fill(v.d.begin(), v.d.end(), (float)((512 + 896 * V) / 65535));
        deep_set(y, u, v, deep_k(w, h, stw, sth, true, 10));
        vec4 o = deep_at(0.5f, 0.5f);
        float got[3] = {o.x, o.y, o.z};
        for (int q = 0; q < 3; q++)
            if ((q == p) != (got[q] > 0.5f) || got[q] < -0.003f || got[q] > 1.003f) {
                printf("10 bits, HDR: colour %d comes out as %g %g %g\n", p, o.x, o.y, o.z);
                bad = 1;
            }
    }
    return bad;
}
// A real picture from a file of yuv420p10le, to look at: harness deep in.yuv width height out.ppm [white]
static int deep_file(char **a, int n) {
    int w = atoi(a[1]), h = atoi(a[2]);
    std::vector<unsigned short> raw((size_t)w * h * 3 / 2);
    FILE *f = fopen(a[0], "rb");
    if (!f || fread(raw.data(), 2, raw.size(), f) != raw.size()) return puts("cannot read the picture"), 1;
    fclose(f);
    sampler2D y, u, v;
    y.w = y.vw = w, y.h = y.vh = h, y.d.resize((size_t)w * h);
    u.w = u.vw = w / 2, u.h = u.vh = h / 2, u.d.resize((size_t)w * h / 4), v = u;
    for (size_t i = 0; i < y.d.size(); i++) y.d[i] = raw[i] / 65535.f;
    for (size_t i = 0; i < u.d.size(); i++) u.d[i] = raw[y.d.size() + i] / 65535.f, v.d[i] = raw[y.d.size() + u.d.size() + i] / 65535.f;
    deep_set(y, u, v, deep_k(w, h, w, h, true, n > 4 ? (float)atof(a[4]) : 10));
    FILE *o = fopen(a[3], "wb");
    fprintf(o, "P6\n%d %d\n255\n", w, h);
    for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) {
        vec4 c = deep_at((i + .5f) / w, (j + .5f) / h);
        for (float q : {c.x, c.y, c.z}) fputc((int)std::lround(std::clamp(q, 0.f, 1.f) * 255), o);
    }
    fclose(o);
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 5 && !strcmp(argv[1], "deep")) return deep_file(argv + 2, argc - 2);
    int rc = deep_checks();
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
