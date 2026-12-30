/* JPEG XR for pic.rs: jxrlib (third_party/jxrlib) behind two plain functions.
 *
 * The picture comes out in the file's own pixel format (pic.rs knows the layouts), whole or at
 * 1/2, 1/4, 1/8 or 1/16 of its size, which jxrlib decodes without the detail it would throw away.
 * pic.rs checks the file's header before it calls either: jxrlib trusts what it reads. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "JXRGlue.h"

typedef struct {
    uint32_t w, h;
    /* Bits in one pixel, and its pixel format's id as it stands in the file. */
    uint32_t bits;
    uint8_t format[16];
} ps5nx_jxr_info_t;

enum {
    JXR_BAD = -1,     /* not a picture jxrlib reads */
    JXR_ROOM = -2,    /* the buffer is too small, or the sizes do not fit */
    JXR_DECODE = -3,  /* the picture's data is damaged */
    JXR_MEMORY = -4,
};

static int open_jxr(const uint8_t *data, size_t len, struct WMPStream **stream, PKImageDecode **dec, ps5nx_jxr_info_t *info) {
    PKPixelFormatGUID fmt;
    PKPixelInfo pi;
    I32 w = 0, h = 0;
    *stream = NULL;
    *dec = NULL;
    /* The stream is read only; jxrlib's type for it is not const. */
    if (Failed(CreateWS_Memory(stream, (void *)(uintptr_t)data, len))) return JXR_MEMORY;
    if (Failed(PKImageDecode_Create_WMP(dec))) return JXR_MEMORY;
    {
        ERR err = (*dec)->Initialize(*dec, *stream);
        /* The stream is closed here, not by the decoder, whatever became of it. */
        (*dec)->fStreamOwner = FALSE;
        if (Failed(err)) return JXR_BAD;
    }
    /* The PS5 turns nothing; a turned picture would not fit the buffer worked out for it. */
    (*dec)->WMP.wmiI.oOrientation = O_NONE;
    if (Failed((*dec)->GetPixelFormat(*dec, &fmt)) || Failed((*dec)->GetSize(*dec, &w, &h))) return JXR_BAD;
    pi.pGUIDPixFmt = &fmt;
    if (Failed(PixelFormatLookup(&pi, LOOKUP_FORWARD))) return JXR_BAD;
    if (w <= 0 || h <= 0 || pi.cbitUnit == 0 || pi.cbitUnit % 8 != 0) return JXR_BAD;
    info->w = (uint32_t)w;
    info->h = (uint32_t)h;
    info->bits = pi.cbitUnit;
    memcpy(info->format, &fmt, 16);
    return 0;
}

static void close_jxr(struct WMPStream **stream, PKImageDecode **dec) {
    if (*dec) (*dec)->Release(dec);
    if (*stream) (*stream)->Close(stream);
}

/* What the picture is. 0, or one of the errors above. */
int ps5nx_jxr_info(const uint8_t *data, size_t len, ps5nx_jxr_info_t *info) {
    struct WMPStream *stream;
    PKImageDecode *dec;
    int rc = open_jxr(data, len, &stream, &dec, info);
    close_jxr(&stream, &dec);
    return rc;
}

/* Decodes at 1 / 2^shift of the size (shift 0 to 4) into `out`: rows of `stride` bytes, the
 * file's own pixel format. `rows` is how many rows `out` holds. The size that came out goes to
 * `w` and `h`: the whole one divided by 2^shift, rounded up. */
int ps5nx_jxr_decode(const uint8_t *data, size_t len, uint32_t shift, uint8_t *out, uint32_t stride, uint32_t rows, uint32_t *w, uint32_t *h) {
    struct WMPStream *stream;
    PKImageDecode *dec;
    ps5nx_jxr_info_t info;
    PKRect rect = {0, 0, 0, 0};
    int rc;
    if (shift > 4) return JXR_ROOM;
    rc = open_jxr(data, len, &stream, &dec, &info);
    if (rc == 0) {
        uint32_t step = 1u << shift;
        uint32_t tw = (info.w + step - 1) / step, th = (info.h + step - 1) / step;
        CWMImageInfo *ii = &dec->WMP.wmiI;
        if ((uint64_t)tw * (info.bits / 8) > stride || th > rows) rc = JXR_ROOM;
        else {
            /* The picture only: what is seen through it is of no use on a screen. */
            dec->WMP.wmiSCP.uAlphaMode = 0;
            ii->cThumbnailWidth = tw;
            ii->cThumbnailHeight = th;
            ii->cROILeftX = 0;
            ii->cROITopY = 0;
            ii->cROIWidth = tw;
            ii->cROIHeight = th;
            ii->cPostProcStrength = 0;
            rect.Width = (I32)tw;
            rect.Height = (I32)th;
            if (Failed(dec->Copy(dec, &rect, out, stride))) rc = JXR_DECODE;
            *w = tw;
            *h = th;
        }
    }
    close_jxr(&stream, &dec);
    return rc;
}
