// PS5Upload for the Nintendo Switch: the console's side. Screen, buttons, touch, keyboard,
// network and power; everything else is in ../core (Rust).
#include <stdio.h>
#include <string.h>
#include <switch.h>
#include <unistd.h>

#include "ps5nx.h"

#define APP_DIR "/switch/ps5upload"

static u64 now_ms(void) { return armTicksToNs(armGetSystemTick()) / 1000000; }

static bool sockets_up(void) {
    // Room for several lanes at full speed; the plain set when there is no memory for it.
    SocketInitConfig c = *socketGetDefaultInitConfig();
    c.tcp_tx_buf_size = 0x10000;
    c.tcp_rx_buf_size = 0x20000;
    c.tcp_tx_buf_max_size = 0x80000;
    c.tcp_rx_buf_max_size = 0x80000;
    c.udp_rx_buf_size = 0x40000; // a whole keyframe of Remote Play arrives at once
    c.sb_efficiency = 8;
    c.num_bsd_sessions = 10; // calls that wait keep one each
    if (R_SUCCEEDED(socketInitialize(&c))) return ps5nx_log("network: 10 calls at a time"), true;
    c.num_bsd_sessions = 6;
    if (R_SUCCEEDED(socketInitialize(&c))) return ps5nx_log("network: 6 calls at a time"), true;
    ps5nx_log("network: the large socket buffers were refused, 3 calls at a time");
    return R_SUCCEEDED(socketInitializeDefault());
}

static size_t fonts(ps5nx_font_t *out) {
    static const PlSharedFontType order[] = {
        PlSharedFontType_Standard, PlSharedFontType_NintendoExt, PlSharedFontType_ChineseSimplified,
        PlSharedFontType_ExtChineseSimplified, PlSharedFontType_ChineseTraditional, PlSharedFontType_KO,
    };
    size_t n = 0;
    for (size_t i = 0; i < sizeof order / sizeof *order; i++) {
        PlFontData f;
        if (R_SUCCEEDED(plGetSharedFontByType(&f, order[i])) && f.address)
            out[n++] = (ps5nx_font_t){f.address, f.size};
    }
    return n;
}

static void keyboard(void) {
    static ps5nx_keyboard_t ask;
    static char text[1024];
    SwkbdConfig k;
    bool ok = false;
    if (!ps5nx_keyboard(&ask)) return;
    Result rc = swkbdCreate(&k, 0);
    if (R_SUCCEEDED(rc)) {
        swkbdConfigMakePresetDefault(&k);
        if (ask.kind != PS5NX_KB_TEXT) swkbdConfigSetType(&k, SwkbdType_NumPad);
        if (ask.kind == PS5NX_KB_ADDRESS) swkbdConfigSetLeftOptionalSymbolKey(&k, ".");
        swkbdConfigSetReturnButtonFlag(&k, 0);
        swkbdConfigSetHeaderText(&k, ask.title);
        swkbdConfigSetInitialText(&k, ask.initial);
        swkbdConfigSetStringLenMax(&k, ask.max);
        text[0] = 0;
        rc = swkbdShow(&k, text, sizeof text);
        ok = R_SUCCEEDED(rc);
        swkbdClose(&k);
    }
    ps5nx_typed(ok ? text : NULL);
}

// While something is being copied: stay awake, go on behind the HOME Menu, and run faster. A game
// needs its graphics speed instead, which that boost lowers, and the wireless to itself. `hard`:
// pictures are being decoded on the processor, which needs all the speed there is.
static void power(bool busy, bool game, bool hard) {
    appletSetAutoSleepDisabled(busy);
    appletSetMediaPlaybackState(game);
    appletSetFocusHandlingMode(busy ? AppletFocusHandlingMode_NoSuspend : AppletFocusHandlingMode_SuspendHomeSleep);
    appletSetCpuBoostMode((busy && !game) || hard ? ApmCpuBoostMode_FastLoad : ApmCpuBoostMode_Normal);
    if (hosversionAtLeast(4, 0, 0)) appletSetWirelessPriorityMode(game ? AppletWirelessPriorityMode_OptimizedForWlan : AppletWirelessPriorityMode_Default);
}

// The connection is the system's. It keeps one up for an app that asks for it, as every game
// that plays online does; an app that never asks only has a connection for as long as the system
// wants one for itself, and that one was taken away every three minutes on one Wi-Fi network
// (with full signal, and back 13 s later). What the system answers goes to the log.
static NifmRequest g_hold;
static bool g_hold_made;
static int g_hold_state = -1;
static u64 g_hold_asked, g_hold_looked;

static void hold_ask(void) {
    Result rc = nifmRequestSubmit(&g_hold);
    g_hold_asked = now_ms();
    if (R_FAILED(rc)) {
        char s[96];
        snprintf(s, sizeof s, "network: asking the system to hold the connection failed (%#x)", rc);
        ps5nx_log(s);
    }
}

static void hold_start(void) {
    Result rc = nifmCreateRequest(&g_hold, true);
    if (R_FAILED(rc)) {
        char s[96];
        snprintf(s, sizeof s, "network: the system gave no way to hold the connection (%#x)", rc);
        ps5nx_log(s);
        return;
    }
    g_hold_made = true;
    hold_ask();
}

// Once a second: what became of the request, and asked again when the system let go of it.
static void hold_look(void) {
    u64 now = now_ms();
    if (!g_hold_made || now - g_hold_looked < 1000) return;
    g_hold_looked = now;
    NifmRequestState st = NifmRequestState_Invalid;
    if (R_FAILED(nifmGetRequestState(&g_hold, &st))) return;
    if ((int)st != g_hold_state) {
        char s[128];
        g_hold_state = (int)st;
        if (st == NifmRequestState_Available) snprintf(s, sizeof s, "network: the system holds the connection for this app");
        else if (st == NifmRequestState_OnHold) snprintf(s, sizeof s, "network: waiting for the system to give this app the connection");
        else snprintf(s, sizeof s, "network: the system does not hold the connection for this app (state %d, reason %#x)", (int)st, nifmGetResult(&g_hold));
        ps5nx_log(s);
    }
    if (st != NifmRequestState_Available && st != NifmRequestState_OnHold && now - g_hold_asked >= 5000) hold_ask();
}

static void hold_end(void) {
    if (g_hold_made) nifmRequestClose(&g_hold);
    g_hold_made = false;
}

static Framebuffer g_fb;
static void menus_open(void) {
    framebufferCreate(&g_fb, nwindowGetDefault(), PS5NX_W, PS5NX_H, PIXEL_FORMAT_RGBA_8888, 2);
    framebufferMakeLinear(&g_fb);
}

// Something the app cannot draw itself, because it did not start.
static int fail(const char *why, int code) {
    PadState pad;
    ps5nx_log(why);
    consoleInit(NULL);
    padConfigureInput(1, HidNpadStyleSet_NpadStandard);
    padInitializeDefault(&pad);
    printf("\n  PS5Upload could not start.\n\n  %s (%d)\n\n  Details are in %s/log.txt on the SD card.\n\n  Press + to close.\n", why, code, APP_DIR);
    while (appletMainLoop()) {
        padUpdate(&pad);
        if (padGetButtonsDown(&pad) & HidNpadButton_Plus) break;
        consoleUpdate(NULL);
    }
    consoleExit(NULL);
    return 0;
}

int main(int argc, char **argv) {
    static ps5nx_font_t font[PlSharedFontType_Total];
    static u32 overlay[PS5NX_W * PS5NX_H];
    PadState pad;
    PadRepeater rep;
    ColorSetId color = ColorSetId_Dark;
    bool was_busy = false, was_game = false, was_hard = false, game = false, redraw = true;
    int rc;

    chdir("sdmc:/");
    ps5nx_log_open(APP_DIR);
    ps5nx_log("PS5Upload " PS5NX_VERSION " started");
    ps5nx_self(argc > 0 ? argv[0] : NULL);
    ps5nx_install_tidy();
    if (R_FAILED(romfsInit())) return fail("The app file is damaged", 1);
    if (!sockets_up()) return fail("The network could not be opened", (int)socketGetLastResult());
    if (R_SUCCEEDED(nifmInitialize(NifmServiceType_User))) hold_start();
    if (R_FAILED(plInitialize(PlServiceType_User))) return fail("The system fonts could not be read", 3);
    if (R_SUCCEEDED(setsysInitialize())) {
        setsysGetColorSetId(&color);
        setsysExit();
    }
    size_t nfonts = fonts(font);
    rc = ps5nx_start(APP_DIR, "romfs:/ps5upload.elf", font, nfonts, color == ColorSetId_Light);
    if (rc) return fail("The app's folder on the SD card cannot be used", rc);
    appletLockExit(); // so a transfer can write down where it stopped

    padConfigureInput(1, HidNpadStyleSet_NpadStandard);
    padInitializeDefault(&pad);
    padRepeaterInitialize(&rep, 22, 5);
    hidInitializeTouchScreen();
    ps5nx_pad_open();
    menus_open();

    while (appletMainLoop()) {
        HidTouchScreenState touch = {0};
        int x = -1, y = -1;
        padUpdate(&pad);
        hold_look();
        u64 held = HidNpadButton_AnyUp | HidNpadButton_AnyDown | HidNpadButton_ZL | HidNpadButton_ZR;
        padRepeaterUpdate(&rep, padGetButtons(&pad) & held);
        if (hidGetTouchScreenStates(&touch, 1) && touch.count > 0) {
            x = (int)touch.touches[0].x;
            y = (int)touch.touches[0].y;
        }
        bool docked = appletGetOperationMode() == AppletOperationMode_Console;
        u32 flags = ps5nx_update(ps5nx_buttons(padGetButtonsDown(&pad) | padRepeaterGetButtons(&rep), true), x, y, docked, now_ms());
        if (flags & PS5NX_QUIT) break;
        bool is_busy = flags & PS5NX_BUSY, is_game = flags & PS5NX_PLAY, is_hard = flags & PS5NX_HARD;
        if (is_busy != was_busy || is_game != was_game || is_hard != was_hard) power(was_busy = is_busy, was_game = is_game, was_hard = is_hard);
        if (is_game != game) {
            // One screen for the menus, another for the game: never both.
            if (is_game) {
                framebufferClose(&g_fb);
                if (ps5nx_screen_open()) {
                    menus_open();
                    ps5nx_no_screen();
                    redraw = true;
                    continue;
                }
            } else {
                ps5nx_screen_close();
                menus_open();
            }
            ps5nx_pad_motion(is_game);
            game = is_game;
            redraw = true;
        }
        if (game) {
            bool over = flags & PS5NX_OVERLAY, changed = redraw || (flags & PS5NX_DRAW);
            if (over && changed) ps5nx_draw(overlay, PS5NX_W * 4);
            ps5nx_screen(over ? overlay : NULL, changed, docked);
            redraw = false;
            continue;
        }
        if (flags & PS5NX_KEYBOARD) {
            keyboard();
            redraw = true;
            continue;
        }
        if ((flags & PS5NX_DRAW) || redraw) {
            u32 stride;
            void *to = framebufferBegin(&g_fb, &stride);
            ps5nx_draw(to, stride);
            framebufferEnd(&g_fb);
            redraw = false;
        } else {
            svcSleepThread(16000000);
        }
    }

    bool left = ps5nx_stop() != 0;
    power(false, false, false);
    if (game) {
        ps5nx_pad_motion(false);
        ps5nx_screen_close();
    } else {
        framebufferClose(&g_fb);
    }
    if (left) {
        // Threads that wait for a network that does not answer are still there. Taking the
        // network away under them, or giving the memory back to the homebrew loader, would crash;
        // waiting for them is a Switch that does not close the app. The system ends them all.
        ps5nx_replace_now();
        ps5nx_log("closed, with the network side still busy");
        ps5nx_log_close();
        appletUnlockExit();
        svcExitProcess();
    }
    plExit();
    hold_end();
    nifmExit();
    socketExit();
    romfsExit();
    ps5nx_replace_now();
    ps5nx_log("closed");
    ps5nx_log_close();
    appletUnlockExit();
    return 0;
}
