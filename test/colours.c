// Checks the colour maths of shim/video.c (its lines are put in by test/colours.sh).
#include <libavutil/frame.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
static uint32_t g_crop_r, g_crop_b; // what video.c cuts off a clip's pictures
#include "constants.inc"
static int bad;
static void is(const Constants *k, float y, float u, float v, float r, float g, float b) {
    float in[4] = {y / 255, u / 255, v / 255, 1}, out[3] = {0}, want[3] = {r, g, b};
    for (int i = 0; i < 4; i++) out[0] += k->r[i] * in[i], out[1] += k->g[i] * in[i], out[2] += k->b[i] * in[i];
    for (int i = 0; i < 3; i++)
        if (fabsf(out[i] - want[i]) > 0.012f) bad = 1, printf("yuv %g %g %g: %g %g %g, not %g %g %g\n", y, u, v, out[0], out[1], out[2], r, g, b);
}
int main(void) {
    AVFrame f = {.width = 1920, .height = 1080, .colorspace = AVCOL_SPC_BT709, .color_range = AVCOL_RANGE_MPEG};
    Constants k;
    constants(&k, &f, 1920, 1088, 1);
    // The usual colour bars in BT.709, 16 to 235.
    is(&k, 16, 128, 128, 0, 0, 0); is(&k, 235, 128, 128, 1, 1, 1); is(&k, 63, 102, 240, 1, 0, 0);
    is(&k, 173, 42, 26, 0, 1, 0); is(&k, 32, 240, 118, 0, 0, 1);
    if (fabsf(k.part[1] - 1080.f / 1088) > 1e-6f || k.part[3] >= k.part[1]) bad = 1, puts("the visible part is wrong");
    f.color_range = AVCOL_RANGE_JPEG;
    constants(&k, &f, 1920, 1088, 1);
    is(&k, 0, 128, 128, 0, 0, 0); is(&k, 255, 128, 128, 1, 1, 1); is(&k, 54, 99, 255, 1, 0, 0);
    // A clip of 1920 x 1088 whose file says the last 8 lines are not picture: 1080 are shown.
    f.height = 1088;
    g_crop_b = 8;
    constants(&k, &f, 1920, 1088, 1);
    if (fabsf(k.part[1] - 1080.f / 1088) > 1e-6f || fabsf(k.size[1] - 1080) > 1e-6f || fabsf(k.part[0] - 1) > 1e-6f) bad = 1, puts("the cut is wrong");
    // A cut that would leave less than half is not believed.
    g_crop_b = 900;
    constants(&k, &f, 1920, 1088, 1);
    if (fabsf(k.size[1] - 1088) > 1e-6f) bad = 1, puts("a cut too large was taken");
    puts(bad ? "colours: FAILED" : "colours: ok");
    return bad;
}
