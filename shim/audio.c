// Sound to the Switch's speakers: Remote Play's Opus, and a clip's Opus or AAC. All from one thread.
#include <libavcodec/avcodec.h>
#include <libavutil/channel_layout.h>
#include <libavutil/opt.h>
#include <libswresample/swresample.h>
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
// AAC, for a clip saved as MP4: FFmpeg's decoder, then made 48 kHz stereo.
static AVCodecContext *g_aac;
static SwrContext *g_swr;
static AVPacket *g_pkt;
static AVFrame *g_out;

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
    avcodec_free_context(&g_aac);
    swr_free(&g_swr);
    av_packet_free(&g_pkt);
    av_frame_free(&g_out);
    free(g_mem);
    g_mem = NULL;
}

// The speakers, and the buffers that are played from.
static int out_open(uint32_t rate, uint32_t channels) {
    char s[120];
    g_mem = memalign(0x1000, BUFS * BUF);
    if (!g_mem) return -1;
    memset(g_used, 0, sizeof g_used);
    memset(g_mem, 0, BUFS * BUF);
    Result rc = audoutInitialize();
    if (R_SUCCEEDED(rc)) {
        g_up = true;
        rc = audoutStartAudioOut();
    }
    if (R_FAILED(rc)) {
        snprintf(s, sizeof s, "the sound does not open: %#x (%u Hz, %u channels)", rc, rate, channels);
        ps5nx_log(s);
        return -1;
    }
    return 0;
}

int ps5nx_audio_open(uint32_t rate, uint32_t channels, uint32_t frame) {
    int err = 0;
    // The Switch plays 48 kHz stereo; Opus makes that of whatever comes.
    if (!frame || frame > 48000 || !rate) return -1;
    g_frame = (uint32_t)((uint64_t)frame * 48000 / rate);
    if (g_frame * 4 > BUF) return -1;
    g_opus = opus_decoder_create(48000, 2, &err);
    if (!g_opus || out_open(rate, channels)) {
        ps5nx_audio_close();
        return -1;
    }
    return 0;
}

// A clip's AAC sound. `config`: its AudioSpecificConfig, as the MP4 file holds it.
int ps5nx_audio_open_aac(uint32_t rate, uint32_t channels, const uint8_t *config, size_t len) {
    char s[120];
    const AVCodec *c = avcodec_find_decoder(AV_CODEC_ID_AAC);
    int rc = -1;
    if (!c || !rate || !channels || channels > 8 || len > 256 || !(g_aac = avcodec_alloc_context3(c))) return -1;
    g_aac->sample_rate = (int)rate;
    av_channel_layout_default(&g_aac->ch_layout, (int)channels);
    if (len) {
        g_aac->extradata = av_mallocz(len + AV_INPUT_BUFFER_PADDING_SIZE);
        if (g_aac->extradata) {
            memcpy(g_aac->extradata, config, len);
            g_aac->extradata_size = (int)len;
        }
    }
    g_frame = 1024;
    g_pkt = av_packet_alloc();
    g_out = av_frame_alloc();
    if (g_pkt && g_out) rc = avcodec_open2(g_aac, c, NULL);
    if (rc < 0 || out_open(rate, channels)) {
        snprintf(s, sizeof s, "the AAC sound does not open: %d", rc);
        ps5nx_log(s);
        ps5nx_audio_close();
        return -1;
    }
    return 0;
}

static int16_t *next(int *slot) {
    int i = 0;
    reclaim();
    while (i < BUFS && g_used[i]) i++;
    *slot = i;
    return i == BUFS ? NULL : (int16_t *)(g_mem + i * BUF);
}

static void play(int i, int16_t *to, int n) {
    armDCacheFlush(to, (size_t)n * 4);
    g_buf[i] = (AudioOutBuffer){.buffer = to, .buffer_size = BUF, .data_size = (u64)n * 4};
    if (R_SUCCEEDED(audoutAppendAudioOutBuffer(&g_buf[i]))) g_used[i] = true;
}

// One AAC frame: decoded, and brought to what the speakers take.
static void aac(const uint8_t *packet, size_t len) {
    int i;
    if (!packet || !len || av_new_packet(g_pkt, (int)len) < 0) return;
    memcpy(g_pkt->data, packet, len);
    int rc = avcodec_send_packet(g_aac, g_pkt);
    av_packet_unref(g_pkt);
    while (rc >= 0 && avcodec_receive_frame(g_aac, g_out) == 0) {
        if (!g_swr) {
            // Made on the first frame: only the decoder knows what the stream really holds.
            AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
            if (swr_alloc_set_opts2(&g_swr, &stereo, AV_SAMPLE_FMT_S16, 48000, &g_out->ch_layout, g_out->format, g_out->sample_rate, 0, NULL) < 0 || swr_init(g_swr) < 0) {
                ps5nx_log("the AAC sound cannot be made 48 kHz stereo");
                swr_free(&g_swr);
            }
        }
        int16_t *to = g_swr ? next(&i) : NULL;
        if (to) {
            uint8_t *out[1] = {(uint8_t *)to};
            int n = swr_convert(g_swr, out, BUF / 4, (const uint8_t **)g_out->extended_data, g_out->nb_samples);
            if (n > 0) play(i, to, n);
        }
        av_frame_unref(g_out);
    }
}

// NULL: a frame was lost; Opus fills in.
void ps5nx_audio(const uint8_t *packet, size_t len) {
    int i;
    if (g_aac) {
        aac(packet, len);
        return;
    }
    int16_t *to = next(&i);
    if (!to || !g_opus) return;
    int n = opus_decode(g_opus, packet, (opus_int32)len, to, packet ? BUF / 4 : (int)g_frame, 0);
    if (n <= 0) n = opus_decode(g_opus, NULL, 0, to, (int)g_frame, 0);
    if (n <= 0) {
        n = (int)g_frame;
        memset(to, 0, (size_t)n * 4);
    }
    play(i, to, n);
}

uint32_t ps5nx_audio_queued(void) {
    uint32_t n = 0;
    reclaim();
    for (int i = 0; i < BUFS; i++) n += g_used[i];
    return n;
}
