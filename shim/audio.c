// Remote Play's sound: Opus to the Switch's speakers. All from one thread.
#include <malloc.h>
#include <opus/opus.h>
#include <stdio.h>
#include <string.h>
#include <switch.h>

#include "ps5nx.h"

enum { BUFS = 8, BUF = 0x4000 }; // up to 85 ms of stereo at 48 kHz each

static OpusDecoder *g_opus;
static AudioOutBuffer g_buf[BUFS];
static uint8_t *g_mem;
static bool g_used[BUFS], g_up;
static uint32_t g_frame;

static void reclaim(void) {
    AudioOutBuffer *b = NULL;
    u32 n = 0;
    while (g_up && R_SUCCEEDED(audoutGetReleasedAudioOutBuffer(&b, &n)) && n && b) g_used[b - g_buf] = false;
}

void ps5nx_audio_close(void) {
    if (g_up) {
        audoutStopAudioOut();
        audoutExit();
    }
    g_up = false;
    if (g_opus) opus_decoder_destroy(g_opus);
    g_opus = NULL;
    free(g_mem);
    g_mem = NULL;
}

int ps5nx_audio_open(uint32_t rate, uint32_t channels, uint32_t frame) {
    char s[120];
    int err = 0;
    Result rc = 0;
    // The Switch plays 48 kHz stereo; Opus makes that of whatever comes.
    if (!frame || frame > 48000 || !rate) return -1;
    g_frame = (uint32_t)((uint64_t)frame * 48000 / rate);
    if (g_frame * 4 > BUF) return -1;
    memset(g_used, 0, sizeof g_used);
    g_opus = opus_decoder_create(48000, 2, &err);
    g_mem = memalign(0x1000, BUFS * BUF);
    if (!g_opus || !g_mem) {
        ps5nx_audio_close();
        return -1;
    }
    memset(g_mem, 0, BUFS * BUF);
    rc = audoutInitialize();
    if (R_SUCCEEDED(rc)) {
        g_up = true;
        rc = audoutStartAudioOut();
    }
    if (R_FAILED(rc)) {
        snprintf(s, sizeof s, "the sound does not open: %#x (%u Hz, %u channels)", rc, rate, channels);
        ps5nx_log(s);
        ps5nx_audio_close();
        return -1;
    }
    return 0;
}

// NULL: a frame was lost; Opus fills in.
void ps5nx_audio(const uint8_t *packet, size_t len) {
    int i = 0;
    reclaim();
    while (i < BUFS && g_used[i]) i++;
    if (i == BUFS || !g_opus) return;
    int16_t *to = (int16_t *)(g_mem + i * BUF);
    int n = opus_decode(g_opus, packet, (opus_int32)len, to, packet ? BUF / 4 : (int)g_frame, 0);
    if (n <= 0) n = opus_decode(g_opus, NULL, 0, to, (int)g_frame, 0);
    if (n <= 0) {
        n = (int)g_frame;
        memset(to, 0, (size_t)n * 4);
    }
    armDCacheFlush(to, (size_t)n * 4);
    g_buf[i] = (AudioOutBuffer){.buffer = to, .buffer_size = BUF, .data_size = (u64)n * 4};
    if (R_SUCCEEDED(audoutAppendAudioOutBuffer(&g_buf[i]))) g_used[i] = true;
}

uint32_t ps5nx_audio_queued(void) {
    uint32_t n = 0;
    reclaim();
    for (int i = 0; i < BUFS; i++) n += g_used[i];
    return n;
}
