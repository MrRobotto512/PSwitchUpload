// The border between the C side and the Rust core (core/src/ffi.rs, app.rs, sys.rs).
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifndef PS5NX_VERSION
#define PS5NX_VERSION "dev"
#endif

enum { PS5NX_W = 1280, PS5NX_H = 720 };
enum {
    PS5NX_A = 1, PS5NX_B = 2, PS5NX_X = 4, PS5NX_Y = 8, PS5NX_L = 0x10, PS5NX_R = 0x20, PS5NX_ZL = 0x40, PS5NX_ZR = 0x80,
    PS5NX_UP = 0x100, PS5NX_DOWN = 0x200, PS5NX_LEFT = 0x400, PS5NX_RIGHT = 0x800, PS5NX_PLUS = 0x1000, PS5NX_MINUS = 0x2000,
    PS5NX_LSTICK = 0x4000, PS5NX_RSTICK = 0x8000,
};
enum { PS5NX_DRAW = 1, PS5NX_QUIT = 2, PS5NX_KEYBOARD = 4, PS5NX_BUSY = 8, PS5NX_PLAY = 16, PS5NX_OVERLAY = 32, PS5NX_HARD = 64 };
enum { PS5NX_KB_TEXT = 0, PS5NX_KB_CODE = 1, PS5NX_KB_ADDRESS = 2 };

typedef struct { const void *data; size_t len; } ps5nx_font_t;
// Right and up positive; `touches` fingers, the first at tx, ty of 1280 x 720; turns per second and g.
typedef struct {
    uint32_t buttons;
    int32_t lx, ly, rx, ry;
    uint32_t touches;
    int32_t tx, ty;
    uint32_t motion;
    float gyro[3], accel[3];
} ps5nx_pad_t;
// A file inside an NSP: its content id, and where it is.
typedef struct { uint8_t id[16]; uint64_t at, size; uint32_t meta; } ps5nx_part_t;
typedef struct { char title[128]; char initial[512]; uint32_t kind; uint32_t max; } ps5nx_keyboard_t;

// Rust.
int ps5nx_start(const char *dir, const char *elf, const ps5nx_font_t *fonts, size_t n, int light);
uint32_t ps5nx_update(uint32_t down, int x, int y, int docked, uint64_t ms);
void ps5nx_draw(void *to, uint32_t stride);
int ps5nx_keyboard(ps5nx_keyboard_t *out);
void ps5nx_typed(const char *text);
void ps5nx_no_screen(void);
int ps5nx_stop(void); // not 0: threads are left, end the process as a whole

// C, for Rust.
void ps5nx_random(void *buf, size_t len);
int ps5nx_new_file(const char *path, uint64_t size);
int ps5nx_space(uint64_t *free, uint64_t *total);
uint32_t ps5nx_ip(void);
uint32_t ps5nx_link(void);
void ps5nx_log(const char *line);
// `codec`: 0 H.264, 1 H.265, 2 VP9.
int ps5nx_video_open(int codec, uint32_t w, uint32_t h, int compatible);
// A clip in VP9 of 10 bits a colour, decoded on the processor: how many threads decode it, or
// below 0. `pq`: its pictures are made for an HDR screen and are brought down to this one.
int ps5nx_video_open_soft(uint32_t w, uint32_t h, int pq);
// A picture smaller than the screen: 0 stretched, 1 enlarged along its edges, 2 sharpened too, 3 more.
void ps5nx_video_sharp(int level);
// Columns at the right and lines at the bottom of the next pictures that are not shown.
void ps5nx_video_crop(uint32_t right, uint32_t bottom);
int ps5nx_video(const uint8_t *au, size_t len);
void ps5nx_video_close(void);
int ps5nx_audio_open(uint32_t rate, uint32_t channels, uint32_t frame);
// A clip's AAC sound instead of Opus; the packets go through ps5nx_audio all the same.
int ps5nx_audio_open_aac(uint32_t rate, uint32_t channels, const uint8_t *config, size_t len);
void ps5nx_audio(const uint8_t *packet, size_t len);
uint32_t ps5nx_audio_queued(void);
void ps5nx_audio_close(void);
void ps5nx_pad(ps5nx_pad_t *out);
void ps5nx_rumble(uint8_t strong, uint8_t weak);
void ps5nx_urgent(void);
bool ps5nx_is_nsp(void);
int ps5nx_install_nsp(const char *path, const ps5nx_part_t *parts, size_t n, char *why, size_t cap);
int ps5nx_replace_nro(const char *path);

// C, for main.c.
void ps5nx_self(const char *path);
void ps5nx_install_tidy(void);
void ps5nx_replace_now(void);
int ps5nx_screen_open(void);
void ps5nx_screen(const void *overlay, int changed, int docked);
void ps5nx_screen_close(void);
uint32_t ps5nx_buttons(uint64_t held, bool sticks);
void ps5nx_pad_open(void);
void ps5nx_pad_motion(bool on);

void ps5nx_log_open(const char *dir);
void ps5nx_log_close(void);
