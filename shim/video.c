// Remote Play's picture: the Switch's video decoder through FFmpeg (nvtegra), shown with deko3d
// straight from the decoder's memory. The decoder's thread calls ps5nx_video*, the main thread
// ps5nx_screen_*.
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_nvtegra.h>
#include <libavutil/pixdesc.h>
#include <deko3d.h>
#include <stdio.h>
#include <string.h>
#include <switch.h>

#include "ps5nx.h"

enum { SLOTS = 2, MAPS = 32, FB_W = 1920, FB_H = 1080, CMD = 0x8000, MAX_W = 1920, MAX_H = 1088 };
enum { TEX_LUMA, TEX_CHROMA, TEX_OVERLAY, TEX_CHROMA2, TEX_PER_SLOT };
// A picture decoded on the processor: 16 bits a value, brightness and two colour planes at half size.
enum { DEEP_SIZE = MAX_W * MAX_H * 3, DEEP_SLOT = (DEEP_SIZE + 0xfff) & ~0xfff };

#define LOG(...) do { char s_[400]; snprintf(s_, sizeof s_, __VA_ARGS__); ps5nx_log(s_); } while (0)
#define UP(v, a) (((v) + (a) - 1) & ~((a) - 1))

// ---- shared: g_pic guards the newest picture, g_gpu everything of deko3d. Take g_gpu first.
static Mutex g_gpu, g_pic;
static CondVar g_came;
static AVFrame *g_newest;    // decoded, not shown yet
static bool g_copy;          // pictures are copied instead of mapped
static int g_sharp = 1;      // smaller pictures: 0 stretched, 1 enlarged along their edges, 2 and 3 sharpened too

// ---- the decoder

static AVCodecContext *g_dec;
static AVBufferRef *g_hw;
static AVPacket *g_pkt;
static AVFrame *g_out;
static bool g_told;
static bool g_pq;                   // the pictures are made for an HDR screen
static uint32_t g_crop_r, g_crop_b; // columns and lines of each picture that are not shown (a clip's)

static void av_line(void *p, int level, const char *fmt, va_list ap) {
    static unsigned n;
    char s[300];
    (void)p;
    if (level > AV_LOG_ERROR || n++ > 60) return;
    int k = snprintf(s, sizeof s, "decoder: ");
    vsnprintf(s + k, sizeof s - k, fmt, ap);
    s[strcspn(s, "\n")] = 0;
    ps5nx_log(s);
}

static enum AVPixelFormat pick(AVCodecContext *c, const enum AVPixelFormat *f) {
    (void)c;
    for (; *f != AV_PIX_FMT_NONE; f++)
        if (*f == AV_PIX_FMT_NVTEGRA) return *f;
    ps5nx_log("the video decoder cannot take this format");
    return AV_PIX_FMT_NONE;
}

// Decoding on the processor: the format that is not a hardware decoder's.
static enum AVPixelFormat pick_soft(AVCodecContext *c, const enum AVPixelFormat *f) {
    (void)c;
    for (; *f != AV_PIX_FMT_NONE; f++) {
        const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(*f);
        if (d && !(d->flags & AV_PIX_FMT_FLAG_HWACCEL)) return *f;
    }
    return AV_PIX_FMT_NONE;
}

static void renderer_forget(void);

void ps5nx_video_close(void) {
    mutexLock(&g_gpu);
    mutexLock(&g_pic);
    av_frame_free(&g_newest);
    mutexUnlock(&g_pic);
    renderer_forget();
    mutexUnlock(&g_gpu);
    av_frame_free(&g_out);
    av_packet_free(&g_pkt);
    avcodec_free_context(&g_dec);
    av_buffer_unref(&g_hw);
}

// `codec`: 0 H.264, 1 H.265, 2 VP9 (a clip the PS5 recorded).
int ps5nx_video_open(int codec, uint32_t w, uint32_t h, int compatible) {
    static const char *const names[] = {"H.264", "H.265", "VP9"};
    static const enum AVCodecID ids[] = {AV_CODEC_ID_H264, AV_CODEC_ID_HEVC, AV_CODEC_ID_VP9};
    if (codec < 0 || codec > 2) return -1;
    av_log_set_callback(av_line);
    const AVCodec *c = avcodec_find_decoder(ids[codec]);
    if (!c || !(g_dec = avcodec_alloc_context3(c))) return -1;
    int rc = av_hwdevice_ctx_create(&g_hw, AV_HWDEVICE_TYPE_NVTEGRA, NULL, NULL, 0);
    if (rc < 0) {
        LOG("the hardware decoder does not open: %d", rc);
        ps5nx_video_close();
        return rc;
    }
    g_dec->hw_device_ctx = av_buffer_ref(g_hw);
    g_dec->get_format = pick;
    g_dec->width = (int)w;
    g_dec->height = (int)h;
    g_dec->thread_count = 1; // threads would hold pictures back
    g_dec->flags |= AV_CODEC_FLAG_LOW_DELAY;
    g_dec->flags2 |= AV_CODEC_FLAG2_FAST;
    g_dec->extra_hw_frames = SLOTS + 3;
    rc = avcodec_open2(g_dec, c, NULL);
    g_pkt = av_packet_alloc();
    g_out = av_frame_alloc();
    if (rc < 0 || !g_pkt || !g_out) {
        LOG("the %s decoder does not open: %d", names[codec], rc);
        ps5nx_video_close();
        return rc < 0 ? rc : -1;
    }
    __atomic_store_n(&g_copy, compatible != 0, __ATOMIC_RELAXED);
    ps5nx_video_crop(0, 0);
    g_told = false;
    g_pq = false;
    LOG("decoder open: %s %ux%u%s", names[codec], w, h, compatible ? ", copying" : "");
    return 0;
}

// A clip in VP9 that the hardware decoder does not take (10 bits a colour): decoded on the
// processor, with a thread for every core the app may use. FFmpeg's threads are free to run on
// any of them (the C library sees to that). `pq`: the pictures are made for an HDR screen.
int ps5nx_video_open_soft(uint32_t w, uint32_t h, int pq) {
    av_log_set_callback(av_line);
    const AVCodec *c = avcodec_find_decoder(AV_CODEC_ID_VP9);
    if (!c || !(g_dec = avcodec_alloc_context3(c))) return -1;
    u64 cores = 0;
    if (R_FAILED(svcGetInfo(&cores, InfoType_CoreMask, CUR_PROCESS_HANDLE, 0))) cores = 1;
    int n = __builtin_popcountll(cores & 0xf);
    g_dec->get_format = pick_soft;
    g_dec->width = (int)w;
    g_dec->height = (int)h;
    g_dec->thread_count = n < 1 ? 1 : n;
    g_dec->thread_type = FF_THREAD_FRAME;
    g_dec->flags2 |= AV_CODEC_FLAG2_FAST;
    int rc = avcodec_open2(g_dec, c, NULL);
    g_pkt = av_packet_alloc();
    g_out = av_frame_alloc();
    if (rc < 0 || !g_pkt || !g_out) {
        LOG("the VP9 decoder on the processor does not open: %d", rc);
        ps5nx_video_close();
        return rc < 0 ? rc : -1;
    }
    __atomic_store_n(&g_copy, false, __ATOMIC_RELAXED);
    ps5nx_video_crop(0, 0);
    g_told = false;
    g_pq = pq != 0;
    LOG("decoder open: VP9 on the processor, %ux%u, %d threads (cores %#x)%s", w, h, g_dec->thread_count, (unsigned)cores, pq ? ", HDR" : "");
    return g_dec->thread_count;
}

void ps5nx_video_crop(uint32_t right, uint32_t bottom) {
    __atomic_store_n(&g_crop_r, right, __ATOMIC_RELAXED);
    __atomic_store_n(&g_crop_b, bottom, __ATOMIC_RELAXED);
}

void ps5nx_video_sharp(int level) { __atomic_store_n(&g_sharp, level < 0 ? 0 : level > 3 ? 3 : level, __ATOMIC_RELAXED); }

// Hands the picture in g_out to the drawing thread.
static int hand_over(void) {
    AVFrame *f = av_frame_alloc();
    if (!f) return AVERROR(ENOMEM);
    if (g_out->format == AV_PIX_FMT_NVTEGRA && __atomic_load_n(&g_copy, __ATOMIC_RELAXED)) {
        f->format = AV_PIX_FMT_NV12;
        int rc = av_hwframe_transfer_data(f, g_out, 0);
        if (rc < 0) {
            av_frame_free(&f);
            return rc;
        }
        av_frame_copy_props(f, g_out);
        av_frame_unref(g_out);
    } else {
        av_frame_move_ref(f, g_out);
        // The file says so, not the pictures.
        if (f->format == AV_PIX_FMT_YUV420P10LE && g_pq) f->color_trc = AVCOL_TRC_SMPTE2084;
    }
    if (!g_told) {
        g_told = true;
        LOG("first picture: %dx%d, format %d, lines of %d, colours %d range %d", f->width, f->height, f->format, f->linesize[0], f->colorspace, f->color_range);
    }
    mutexLock(&g_pic);
    AVFrame *old = g_newest;
    g_newest = f;
    condvarWakeAll(&g_came);
    mutexUnlock(&g_pic);
    av_frame_free(&old);
    return 0;
}

// The number of pictures that came out, or an FFmpeg error.
int ps5nx_video(const uint8_t *au, size_t len) {
    int n = 0;
    if (!g_dec) return -1;
    int rc = av_new_packet(g_pkt, (int)len); // with the zeros behind it that decoders read into
    if (rc < 0) return rc;
    memcpy(g_pkt->data, au, len);
    rc = avcodec_send_packet(g_dec, g_pkt);
    av_packet_unref(g_pkt);
    if (rc < 0) return rc;
    while ((rc = avcodec_receive_frame(g_dec, g_out)) == 0) {
        if ((rc = hand_over()) < 0) return rc;
        n++;
    }
    return rc == AVERROR(EAGAIN) ? n : rc;
}

// ---- the screen

typedef struct { void *mem; DkMemBlock block; DkImage luma, chroma; } Map;

static bool g_open;
static DkDevice g_dev;
static DkMemBlock g_fb_mem, g_code, g_cmd_mem, g_data, g_tex_mem;
static DkMemBlock g_deep_mem, g_stage;  // pictures decoded on the processor: their images, and where they are copied first
static DkImage g_fb[SLOTS], g_overlay, g_tex[SLOTS][2], g_deep[SLOTS][3];
static DkSwapchain g_chain;
static DkQueue g_queue;
static DkCmdBuf g_cmd;
static DkShader g_vert, g_video, g_over, g_edges, g_deep_sh;
static bool g_has_edges;                // the shader that enlarges along edges is there
static bool g_has_deep, g_deep_failed;  // the shader for pictures decoded on the processor; their memory could not be had
static int g_said_edges = -1;           // what the log last said of it
static uint32_t g_code_at;
static DkFence g_fence[SLOTS];
static bool g_fenced[SLOTS];
static AVFrame *g_now, *g_shown[SLOTS]; // the picture on the screen; what each slot still reads
static Map g_maps[MAPS];
static int g_nmaps;
static AVBufferRef *g_pool;             // keeps the mapped pictures' memory
static uint32_t g_now_w, g_now_h;

// g_data: descriptors, constants, the overlay on its way, a copied picture for each slot.
enum {
    D_IMAGES = 0, D_SAMPLERS = 0x1000, D_CONST = 0x2000, D_OVERLAY = 0x3000,
    D_PICTURE = D_OVERLAY + PS5NX_W * PS5NX_H * 4, D_PICTURE_SIZE = MAX_W * MAX_H * 3 / 2,
    D_SIZE = D_PICTURE + SLOTS * D_PICTURE_SIZE,
};

static void dk_line(void *u, const char *context, DkResult rc, const char *msg) {
    static unsigned n;
    (void)u;
    if (n++ < 40) LOG("deko3d: %s: %d %s", context, (int)rc, msg ? msg : "");
}

static DkMemBlock block(uint32_t size, uint32_t flags, void *storage) {
    DkMemBlockMaker m;
    dkMemBlockMakerDefaults(&m, g_dev, UP(size, DK_MEMBLOCK_ALIGNMENT));
    m.flags = flags;
    m.storage = storage;
    return dkMemBlockCreate(&m);
}

static uint32_t layout(DkImageLayout *l, DkImageFormat f, uint32_t w, uint32_t h, uint32_t flags) {
    DkImageLayoutMaker m;
    dkImageLayoutMakerDefaults(&m, g_dev);
    m.flags = flags;
    m.format = f;
    m.dimensions[0] = w;
    m.dimensions[1] = h;
    dkImageLayoutInitialize(l, &m);
    return UP((uint32_t)dkImageLayoutGetSize(l), dkImageLayoutGetAlignment(l));
}

static bool shader(DkShader *s, const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) {
        LOG("missing: %s", path);
        return false;
    }
    size_t n = fread((uint8_t *)dkMemBlockGetCpuAddr(g_code) + g_code_at, 1, 0x8000, f);
    fclose(f);
    DkShaderMaker m;
    dkShaderMakerDefaults(&m, g_code, g_code_at);
    dkShaderInitialize(s, &m);
    g_code_at = UP(g_code_at + (uint32_t)n, DK_SHADER_CODE_ALIGNMENT);
    return dkShaderIsValid(s);
}

static uint8_t *data_at(uint32_t off) { return (uint8_t *)dkMemBlockGetCpuAddr(g_data) + off; }
static DkGpuAddr gpu_at(uint32_t off) { return dkMemBlockGetGpuAddr(g_data) + off; }

static void wait_gpu(void) {
    if (g_queue) dkQueueWaitIdle(g_queue);
    memset(g_fenced, 0, sizeof g_fenced);
}

// With g_gpu held: nothing of the decoder's memory is used any more.
static void renderer_forget(void) {
    wait_gpu();
    av_frame_free(&g_now);
    for (int i = 0; i < SLOTS; i++) av_frame_free(&g_shown[i]);
    for (int i = 0; i < g_nmaps; i++) dkMemBlockDestroy(g_maps[i].block);
    g_nmaps = 0;
    av_buffer_unref(&g_pool);
}

static void close_all(void) {
    renderer_forget();
    if (g_queue) dkQueueDestroy(g_queue);
    if (g_cmd) dkCmdBufDestroy(g_cmd);
    if (g_chain) dkSwapchainDestroy(g_chain);
    DkMemBlock all[] = {g_fb_mem, g_code, g_cmd_mem, g_data, g_tex_mem, g_deep_mem, g_stage};
    for (size_t i = 0; i < sizeof all / sizeof *all; i++)
        if (all[i]) dkMemBlockDestroy(all[i]);
    if (g_dev) dkDeviceDestroy(g_dev);
    g_queue = NULL; g_cmd = NULL; g_chain = NULL; g_dev = NULL;
    g_fb_mem = g_code = g_cmd_mem = g_data = g_tex_mem = g_deep_mem = g_stage = NULL;
    g_deep_failed = false;
    g_open = false;
}

static bool open_all(void) {
    DkDeviceMaker dm;
    dkDeviceMakerDefaults(&dm);
    dm.cbDebug = dk_line;
    if (!(g_dev = dkDeviceCreate(&dm))) return false;

    DkImageLayout fb, luma, chroma, over;
    uint32_t fbs = layout(&fb, DkImageFormat_RGBA8_Unorm, FB_W, FB_H, DkImageFlags_UsageRender | DkImageFlags_UsagePresent | DkImageFlags_HwCompression);
    if (!(g_fb_mem = block(SLOTS * fbs, DkMemBlockFlags_GpuCached | DkMemBlockFlags_Image, NULL))) return false;
    DkImage const *imgs[SLOTS];
    for (int i = 0; i < SLOTS; i++) {
        dkImageInitialize(&g_fb[i], &fb, g_fb_mem, i * fbs);
        imgs[i] = &g_fb[i];
    }
    DkSwapchainMaker sm;
    dkSwapchainMakerDefaults(&sm, g_dev, nwindowGetDefault(), imgs, SLOTS);
    if (!(g_chain = dkSwapchainCreate(&sm))) return false;

    uint32_t ls = layout(&luma, DkImageFormat_R8_Unorm, MAX_W, MAX_H, 0), cs = layout(&chroma, DkImageFormat_RG8_Unorm, MAX_W / 2, MAX_H / 2, 0);
    uint32_t os = layout(&over, DkImageFormat_RGBA8_Unorm, PS5NX_W, PS5NX_H, 0);
    // Every image starts where any of them may start.
    ls = UP(ls, 0x20000), cs = UP(cs, 0x20000);
    if (!(g_tex_mem = block(SLOTS * (ls + cs) + os, DkMemBlockFlags_GpuCached | DkMemBlockFlags_Image, NULL))) return false;
    for (int i = 0; i < SLOTS; i++) {
        dkImageInitialize(&g_tex[i][0], &luma, g_tex_mem, i * (ls + cs));
        dkImageInitialize(&g_tex[i][1], &chroma, g_tex_mem, i * (ls + cs) + ls);
    }
    dkImageInitialize(&g_overlay, &over, g_tex_mem, SLOTS * (ls + cs));

    if (!(g_code = block(0x20000, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached | DkMemBlockFlags_Code, NULL))) return false;
    g_code_at = 0;
    if (!shader(&g_vert, "romfs:/full.dksh") || !shader(&g_video, "romfs:/video.dksh") || !shader(&g_over, "romfs:/overlay.dksh")) return false;
    // Without it pictures are stretched, as they always were.
    g_has_edges = shader(&g_edges, "romfs:/sharp.dksh");
    g_said_edges = -1;
    // Without it a clip in HDR shows no picture.
    g_has_deep = shader(&g_deep_sh, "romfs:/deep.dksh");
    if (!(g_cmd_mem = block(SLOTS * CMD, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached, NULL))) return false;
    if (!(g_data = block(D_SIZE, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached, NULL))) return false;
    DkSampler s;
    dkSamplerDefaults(&s);
    s.minFilter = s.magFilter = DkFilter_Linear;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_ClampToEdge;
    dkSamplerDescriptorInitialize((DkSamplerDescriptor *)data_at(D_SAMPLERS), &s);

    DkCmdBufMaker cm;
    dkCmdBufMakerDefaults(&cm, g_dev);
    DkQueueMaker qm;
    dkQueueMakerDefaults(&qm, g_dev);
    qm.flags = DkQueueFlags_Graphics;
    return (g_cmd = dkCmdBufCreate(&cm)) && (g_queue = dkQueueCreate(&qm));
}

int ps5nx_screen_open(void) {
    mutexLock(&g_gpu);
    g_now_w = g_now_h = 0;
    g_open = open_all();
    if (!g_open) close_all();
    int rc = g_open ? 0 : -1;
    mutexUnlock(&g_gpu);
    ps5nx_log(rc ? "the screen could not be opened for video" : "screen open for video");
    return rc;
}

void ps5nx_screen_close(void) {
    mutexLock(&g_gpu);
    close_all();
    mutexUnlock(&g_gpu);
    // What the menus' own screen expects.
    nwindowSetCrop(nwindowGetDefault(), 0, 0, 0, 0);
}

// The decoder's memory as two images; NULL when it cannot be used like that.
static Map *map(const AVFrame *f) {
    if (!g_pool || g_pool->data != f->hw_frames_ctx->data) {
        // Another size: the pictures before it go.
        wait_gpu();
        for (int i = 0; i < SLOTS; i++) av_frame_free(&g_shown[i]);
        for (int i = 0; i < g_nmaps; i++) dkMemBlockDestroy(g_maps[i].block);
        g_nmaps = 0;
        av_buffer_unref(&g_pool);
        g_pool = av_buffer_ref(f->hw_frames_ctx);
    }
    AVNVTegraMap *m = av_nvtegra_frame_get_fbuf_map(f);
    void *mem = av_nvtegra_map_get_addr(m);
    for (int i = 0; i < g_nmaps; i++)
        if (g_maps[i].mem == mem) return &g_maps[i];
    uint32_t stride = (uint32_t)f->linesize[0], size = av_nvtegra_map_get_size(m), at = (uint32_t)(f->data[1] - f->data[0]);
    const AVHWFramesContext *hc = (const AVHWFramesContext *)f->hw_frames_ctx->data;
    if (g_nmaps == MAPS || !stride || at % stride || f->data[0] != (uint8_t *)mem || hc->sw_format != AV_PIX_FMT_NV12) {
        LOG("a picture that cannot be mapped: %d maps, lines of %u, colour at %u, format %d", g_nmaps, stride, at, hc->sw_format);
        return NULL;
    }
    Map *n = &g_maps[g_nmaps];
    n->mem = mem;
    n->block = block(size, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached | DkMemBlockFlags_Image, mem);
    if (!n->block) return NULL;
    DkImageLayout l, c;
    uint32_t flags = DkImageFlags_UsageLoadStore | DkImageFlags_Usage2DEngine | DkImageFlags_UsageVideo, high = at / stride;
    layout(&l, DkImageFormat_R8_Unorm, stride, high, flags);
    layout(&c, DkImageFormat_RG8_Unorm, stride / 2, high / 2, flags);
    dkImageInitialize(&n->luma, &l, n->block, 0);
    dkImageInitialize(&n->chroma, &c, n->block, at);
    g_nmaps++;
    return n;
}

static void describe(int slot, int which, const DkImage *img) {
    DkImageView v;
    dkImageViewDefaults(&v, img);
    dkImageDescriptorInitialize((DkImageDescriptor *)data_at(D_IMAGES) + slot * TEX_PER_SLOT + which, &v, false, false);
}

static void copy_from(DkGpuAddr from, const DkImage *img, uint32_t w, uint32_t h) {
    DkImageView v;
    dkImageViewDefaults(&v, img);
    DkCopyBuf src = {from, 0, 0};
    DkImageRect r = {0, 0, 0, w, h, 1};
    dkCmdBufCopyBufferToImage(g_cmd, &src, &v, &r, 0);
}

static void copy_to(uint32_t from, const DkImage *img, uint32_t w, uint32_t h) { copy_from(gpu_at(from), img, w, h); }

// With g_gpu held: the images for pictures decoded on the processor, made when the first one comes.
static bool deep_open(void) {
    if (g_deep_mem && g_stage) return true;
    if (g_deep_failed || !g_has_deep) return false;
    DkImageLayout y, c;
    uint32_t ys = UP(layout(&y, DkImageFormat_R16_Unorm, MAX_W, MAX_H, 0), 0x20000), cs = UP(layout(&c, DkImageFormat_R16_Unorm, MAX_W / 2, MAX_H / 2, 0), 0x20000);
    g_deep_mem = block(SLOTS * (ys + 2 * cs), DkMemBlockFlags_GpuCached | DkMemBlockFlags_Image, NULL);
    // Written by the processor at full speed, then handed to the graphics side.
    g_stage = block(SLOTS * DEEP_SLOT, DkMemBlockFlags_CpuCached | DkMemBlockFlags_GpuCached, NULL);
    if (!g_deep_mem || !g_stage) {
        if (g_deep_mem) dkMemBlockDestroy(g_deep_mem);
        if (g_stage) dkMemBlockDestroy(g_stage);
        g_deep_mem = g_stage = NULL;
        g_deep_failed = true;
        ps5nx_log("no memory for pictures decoded on the processor");
        return false;
    }
    for (int i = 0; i < SLOTS; i++) {
        dkImageInitialize(&g_deep[i][0], &y, g_deep_mem, i * (ys + 2 * cs));
        dkImageInitialize(&g_deep[i][1], &c, g_deep_mem, i * (ys + 2 * cs) + ys);
        dkImageInitialize(&g_deep[i][2], &c, g_deep_mem, i * (ys + 2 * cs) + ys + cs);
    }
    return true;
}

static void rows(uint8_t *to, const uint8_t *from, int stride, uint32_t w, uint32_t h) {
    for (uint32_t y = 0; y < h; y++) memcpy(to + y * w, from + (ptrdiff_t)y * stride, w);
}

typedef struct { float r[4], g[4], b[4], part[4], cpart[4], size[4], opt[4]; } Constants;

static void constants(Constants *k, const AVFrame *f, float stored_w, float stored_h, int sharp) {
    float kr = 0.2126f, kb = 0.0722f;
    if (f->colorspace == AVCOL_SPC_SMPTE170M || f->colorspace == AVCOL_SPC_BT470BG) kr = 0.299f, kb = 0.114f;
    if (f->colorspace == AVCOL_SPC_BT2020_NCL) kr = 0.2627f, kb = 0.0593f;
    bool full = f->color_range == AVCOL_RANGE_JPEG;
    float kg = 1 - kr - kb, ys = full ? 1 : 255.f / 219, cs = full ? 1 : 255.f / 224, y0 = full ? 0 : 16.f / 255, c0 = 128.f / 255;
    if (f->format == AV_PIX_FMT_YUV420P10LE) {
        // 10 bits in a texel of 16: what is read is 1023/65535 of the whole at most.
        float top = 65535.f / 1023;
        ys = (full ? 1 : 1023.f / 876) * top, cs = (full ? 1 : 1023.f / 896) * top, y0 = (full ? 0 : 64.f / 1023) / top, c0 = 512.f / 1023 / top;
    }
    bool pq = f->color_trc == AVCOL_TRC_SMPTE2084;
    float rv = 2 * (1 - kr) * cs, bu = 2 * (1 - kb) * cs, gu = -bu * kb / kg, gv = -rv * kr / kg;
    // What is shown of it: a clip's file may say that its last lines are not picture.
    uint32_t cr = __atomic_load_n(&g_crop_r, __ATOMIC_RELAXED), cb = __atomic_load_n(&g_crop_b, __ATOMIC_RELAXED);
    float w = (float)(cr < (uint32_t)f->width / 2 ? (uint32_t)f->width - cr : (uint32_t)f->width), h = (float)(cb < (uint32_t)f->height / 2 ? (uint32_t)f->height - cb : (uint32_t)f->height);
    *k = (Constants){
        {ys, 0, rv, -ys * y0 - rv * c0}, {ys, gu, gv, -ys * y0 - (gu + gv) * c0}, {ys, bu, 0, -ys * y0 - bu * c0},
        {w / stored_w, h / stored_h, (w - 0.5f) / stored_w, (h - 0.5f) / stored_h},
        // Colour sits on every second column's own place, not between two.
        {0.5f / stored_w, 0, (w - 1) / stored_w, (h - 1) / stored_h},
        {w, h, 1 / stored_w, 1 / stored_h},
        // For an HDR screen: brought down to this one, 1000 nits becoming white.
        {sharp >= 3 ? 1.0f : sharp == 2 ? 0.5f : 0, pq ? 1 : 0, 10, 0},
    };
}

// Draws the newest picture with the overlay (RGBA, multiplied by alpha; NULL: none) on top.
// `changed`: the overlay is another one than last time. Waits a moment for a new picture.
void ps5nx_screen(const void *overlay, int changed, int docked) {
    mutexLock(&g_pic);
    if (!g_newest && !changed) condvarWaitTimeout(&g_came, &g_pic, 12000000);
    bool fresh = g_newest != NULL;
    mutexUnlock(&g_pic);
    uint32_t w = docked ? FB_W : PS5NX_W, h = docked ? FB_H : PS5NX_H;
    mutexLock(&g_gpu);
    if (!g_open || (!fresh && !changed && w == g_now_w)) {
        mutexUnlock(&g_gpu);
        return;
    }
    if (w != g_now_w) {
        dkSwapchainSetCrop(g_chain, 0, 0, (int)w, (int)h);
        g_now_w = w, g_now_h = h;
    }
    int slot = dkQueueAcquireImage(g_queue, g_chain);
    if (slot < 0 || slot >= SLOTS) {
        mutexUnlock(&g_gpu);
        svcSleepThread(5000000);
        return;
    }
    if (g_fenced[slot]) dkFenceWait(&g_fence[slot], 100000000);
    // Only now: a newer picture may have come while the screen was busy.
    mutexLock(&g_pic);
    if (g_newest) {
        av_frame_free(&g_now);
        g_now = g_newest;
        g_newest = NULL;
    }
    mutexUnlock(&g_pic);

    dkCmdBufClear(g_cmd);
    dkCmdBufAddMemory(g_cmd, g_cmd_mem, slot * CMD, CMD);
    bool picture = false, deep = false;
    Constants k;
    int sharp = __atomic_load_n(&g_sharp, __ATOMIC_RELAXED);
    av_frame_free(&g_shown[slot]);
    if (g_now && g_now->format == AV_PIX_FMT_NVTEGRA) {
        Map *m = map(g_now);
        if (m) {
            g_shown[slot] = av_frame_clone(g_now);
            describe(slot, TEX_LUMA, &m->luma);
            describe(slot, TEX_CHROMA, &m->chroma);
            constants(&k, g_now, (float)g_now->linesize[0], (float)((g_now->data[1] - g_now->data[0]) / g_now->linesize[0]), sharp);
            picture = true;
        } else if (!__atomic_exchange_n(&g_copy, true, __ATOMIC_RELAXED)) {
            ps5nx_log("showing copies of the pictures instead");
        }
    } else if (g_now && g_now->format == AV_PIX_FMT_YUV420P10LE) {
        uint32_t pw = UP((uint32_t)g_now->width, 2), ph = UP((uint32_t)g_now->height, 2), at = slot * DEEP_SLOT;
        if (pw <= MAX_W && ph <= MAX_H && deep_open()) {
            uint8_t *to = (uint8_t *)dkMemBlockGetCpuAddr(g_stage) + at;
            DkGpuAddr from = dkMemBlockGetGpuAddr(g_stage) + at;
            uint32_t ys = pw * 2 * ph, cs = pw * (ph / 2);
            rows(to, g_now->data[0], g_now->linesize[0], pw * 2, ph);
            rows(to + ys, g_now->data[1], g_now->linesize[1], pw, ph / 2);
            rows(to + ys + cs, g_now->data[2], g_now->linesize[2], pw, ph / 2);
            dkMemBlockFlushCpuCache(g_stage, at, ys + 2 * cs);
            copy_from(from, &g_deep[slot][0], pw, ph);
            copy_from(from + ys, &g_deep[slot][1], pw / 2, ph / 2);
            copy_from(from + ys + cs, &g_deep[slot][2], pw / 2, ph / 2);
            describe(slot, TEX_LUMA, &g_deep[slot][0]);
            describe(slot, TEX_CHROMA, &g_deep[slot][1]);
            describe(slot, TEX_CHROMA2, &g_deep[slot][2]);
            constants(&k, g_now, MAX_W, MAX_H, 0);
            picture = deep = true;
        }
    } else if (g_now && g_now->format == AV_PIX_FMT_NV12 && g_now->width <= MAX_W && g_now->height <= MAX_H) {
        uint32_t pw = UP((uint32_t)g_now->width, 2), ph = UP((uint32_t)g_now->height, 2), at = D_PICTURE + slot * D_PICTURE_SIZE;
        rows(data_at(at), g_now->data[0], g_now->linesize[0], pw, ph);
        rows(data_at(at + pw * ph), g_now->data[1], g_now->linesize[1], pw, ph / 2);
        copy_to(at, &g_tex[slot][0], pw, ph);
        copy_to(at + pw * ph, &g_tex[slot][1], pw / 2, ph / 2);
        describe(slot, TEX_LUMA, &g_tex[slot][0]);
        describe(slot, TEX_CHROMA, &g_tex[slot][1]);
        constants(&k, g_now, MAX_W, MAX_H, sharp);
        picture = true;
    }
    if (overlay && changed) {
        wait_gpu();
        memcpy(data_at(D_OVERLAY), overlay, PS5NX_W * PS5NX_H * 4);
        copy_to(D_OVERLAY, &g_overlay, PS5NX_W, PS5NX_H);
    }
    if (overlay) describe(slot, TEX_OVERLAY, &g_overlay);
    // The decoder and the copies wrote behind the drawing side's back.
    dkCmdBufBarrier(g_cmd, DkBarrier_Full, DkInvalidateFlags_Image | DkInvalidateFlags_Descriptors | DkInvalidateFlags_L2Cache);

    DkImageView target;
    dkImageViewDefaults(&target, &g_fb[slot]);
    DkViewport vp = {0, 0, (float)w, (float)h, 0, 1};
    DkScissor sc = {0, 0, w, h};
    DkRasterizerState rs;
    DkColorState co;
    DkColorWriteState cw;
    DkDepthStencilState ds;
    DkBlendState bl;
    dkRasterizerStateDefaults(&rs);
    dkColorStateDefaults(&co);
    dkColorWriteStateDefaults(&cw);
    dkDepthStencilStateDefaults(&ds);
    dkBlendStateDefaults(&bl);
    rs.cullMode = DkFace_None;
    ds.depthTestEnable = ds.depthWriteEnable = 0;
    dkBlendStateSetFactors(&bl, DkBlendFactor_One, DkBlendFactor_InvSrcAlpha, DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
    dkCmdBufBindRenderTarget(g_cmd, &target, NULL);
    dkCmdBufSetViewports(g_cmd, 0, &vp, 1);
    dkCmdBufSetScissors(g_cmd, 0, &sc, 1);
    dkCmdBufClearColorFloat(g_cmd, 0, DkColorMask_RGBA, 0, 0, 0, 1);
    dkCmdBufBindRasterizerState(g_cmd, &rs);
    dkCmdBufBindColorState(g_cmd, &co);
    dkCmdBufBindColorWriteState(g_cmd, &cw);
    dkCmdBufBindDepthStencilState(g_cmd, &ds);
    dkCmdBufBindImageDescriptorSet(g_cmd, gpu_at(D_IMAGES), SLOTS * TEX_PER_SLOT);
    dkCmdBufBindSamplerDescriptorSet(g_cmd, gpu_at(D_SAMPLERS), 1);
    if (picture) {
        // A picture with fewer lines than the screen: enlarged along its edges when asked.
        bool edges = g_has_edges && sharp && !deep && (uint32_t)g_now->height < h;
        if (g_said_edges != (edges ? sharp : 0)) {
            g_said_edges = edges ? sharp : 0;
            LOG("picture %dx%d on %ux%u: %s%s", g_now->width, g_now->height, w, h, edges ? "enlarged along its edges" : (uint32_t)g_now->height < h ? "stretched" : "as it is",
                !edges || sharp < 2 ? "" : sharp == 2 ? ", sharpened" : ", sharpened more");
        }
        DkShader const *sh[] = {&g_vert, deep ? &g_deep_sh : edges ? &g_edges : &g_video};
        DkResHandle t[] = {dkMakeTextureHandle(slot * TEX_PER_SLOT + TEX_LUMA, 0), dkMakeTextureHandle(slot * TEX_PER_SLOT + TEX_CHROMA, 0), dkMakeTextureHandle(slot * TEX_PER_SLOT + TEX_CHROMA2, 0)};
        dkCmdBufBindShaders(g_cmd, DkStageFlag_GraphicsMask, sh, 2);
        dkCmdBufBindUniformBuffer(g_cmd, DkStage_Fragment, 0, gpu_at(D_CONST), UP(sizeof k, DK_UNIFORM_BUF_ALIGNMENT));
        dkCmdBufPushConstants(g_cmd, gpu_at(D_CONST), UP(sizeof k, DK_UNIFORM_BUF_ALIGNMENT), 0, sizeof k, &k);
        dkCmdBufBindTextures(g_cmd, DkStage_Fragment, 0, t, deep ? 3 : 2);
        dkCmdBufDraw(g_cmd, DkPrimitive_Triangles, 3, 1, 0, 0);
    }
    if (overlay) {
        DkShader const *sh[] = {&g_vert, &g_over};
        dkColorStateSetBlendEnable(&co, 0, true);
        dkCmdBufBindColorState(g_cmd, &co);
        dkCmdBufBindBlendState(g_cmd, 0, &bl);
        dkCmdBufBindShaders(g_cmd, DkStageFlag_GraphicsMask, sh, 2);
        dkCmdBufBindTexture(g_cmd, DkStage_Fragment, 0, dkMakeTextureHandle(slot * TEX_PER_SLOT + TEX_OVERLAY, 0));
        dkCmdBufDraw(g_cmd, DkPrimitive_Triangles, 3, 1, 0, 0);
    }
    dkQueueSubmitCommands(g_queue, dkCmdBufFinishList(g_cmd));
    dkQueueSignalFence(g_queue, &g_fence[slot], true);
    g_fenced[slot] = true;
    dkQueuePresentImage(g_queue, g_chain, slot);
    if (dkQueueIsInErrorState(g_queue)) {
        static bool said;
        if (!said) ps5nx_log("the graphics queue stopped with an error");
        said = true;
    }
    mutexUnlock(&g_gpu);
}
