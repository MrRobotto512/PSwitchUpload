// The controllers for Remote Play, read by its own thread: buttons, sticks, touch, motion, vibration.
#include <string.h>
#include <switch.h>

#include "ps5nx.h"

static PadState g_pad;
static HidSixAxisSensorHandle g_six[4];      // Pro Controller, handheld, left and right Joy-Con
static HidVibrationDeviceHandle g_vib[3][2]; // the same, without telling left from right
static bool g_has_vib[3];

uint32_t ps5nx_buttons(uint64_t b, bool sticks) {
    static const struct { u64 from; u32 to; } map[] = {
        {HidNpadButton_A, PS5NX_A}, {HidNpadButton_B, PS5NX_B}, {HidNpadButton_X, PS5NX_X}, {HidNpadButton_Y, PS5NX_Y},
        {HidNpadButton_L, PS5NX_L}, {HidNpadButton_R, PS5NX_R}, {HidNpadButton_ZL, PS5NX_ZL}, {HidNpadButton_ZR, PS5NX_ZR},
        {HidNpadButton_Up, PS5NX_UP}, {HidNpadButton_Down, PS5NX_DOWN}, {HidNpadButton_Left, PS5NX_LEFT}, {HidNpadButton_Right, PS5NX_RIGHT},
        {HidNpadButton_Plus, PS5NX_PLUS}, {HidNpadButton_Minus, PS5NX_MINUS},
        {HidNpadButton_StickL, PS5NX_LSTICK}, {HidNpadButton_StickR, PS5NX_RSTICK},
    };
    static const struct { u64 from; u32 to; } dirs[] = {
        {HidNpadButton_AnyUp, PS5NX_UP}, {HidNpadButton_AnyDown, PS5NX_DOWN}, {HidNpadButton_AnyLeft, PS5NX_LEFT}, {HidNpadButton_AnyRight, PS5NX_RIGHT},
    };
    u32 out = 0;
    for (size_t i = 0; i < sizeof map / sizeof *map; i++)
        if (b & map[i].from) out |= map[i].to;
    for (size_t i = 0; sticks && i < sizeof dirs / sizeof *dirs; i++)
        if (b & dirs[i].from) out |= dirs[i].to;
    return out;
}

void ps5nx_pad_open(void) {
    padInitializeDefault(&g_pad);
    hidGetSixAxisSensorHandles(&g_six[0], 1, HidNpadIdType_No1, HidNpadStyleTag_NpadFullKey);
    hidGetSixAxisSensorHandles(&g_six[1], 1, HidNpadIdType_Handheld, HidNpadStyleTag_NpadHandheld);
    hidGetSixAxisSensorHandles(&g_six[2], 2, HidNpadIdType_No1, HidNpadStyleTag_NpadJoyDual);
    g_has_vib[0] = R_SUCCEEDED(hidInitializeVibrationDevices(g_vib[0], 2, HidNpadIdType_No1, HidNpadStyleTag_NpadFullKey));
    g_has_vib[1] = R_SUCCEEDED(hidInitializeVibrationDevices(g_vib[1], 2, HidNpadIdType_Handheld, HidNpadStyleTag_NpadHandheld));
    g_has_vib[2] = R_SUCCEEDED(hidInitializeVibrationDevices(g_vib[2], 2, HidNpadIdType_No1, HidNpadStyleTag_NpadJoyDual));
}

// The sensors use power: only while playing.
void ps5nx_pad_motion(bool on) {
    for (int i = 0; i < 4; i++) {
        if (on) hidStartSixAxisSensor(g_six[i]);
        else hidStopSixAxisSensor(g_six[i]);
    }
}

// Which of the three kinds of controller is in use.
static int kind(void) {
    if (padIsHandheld(&g_pad)) return 1;
    return hidGetNpadStyleSet(HidNpadIdType_No1) & HidNpadStyleTag_NpadFullKey ? 0 : 2;
}

void ps5nx_pad(ps5nx_pad_t *out) {
    HidTouchScreenState t = {0};
    HidSixAxisSensorState s = {0};
    memset(out, 0, sizeof *out);
    padUpdate(&g_pad);
    out->buttons = ps5nx_buttons(padGetButtons(&g_pad), false);
    HidAnalogStickState l = padGetStickPos(&g_pad, 0), r = padGetStickPos(&g_pad, 1);
    out->lx = l.x, out->ly = l.y, out->rx = r.x, out->ry = r.y;
    if (hidGetTouchScreenStates(&t, 1) && t.count > 0) {
        out->touches = (u32)t.count;
        out->tx = (int32_t)t.touches[0].x;
        out->ty = (int32_t)t.touches[0].y;
    }
    int k = kind();
    size_t n = 0;
    if (k == 2) {
        // Aiming goes with the right hand; a left Joy-Con alone will do.
        n = hidGetSixAxisSensorStates(g_six[3], &s, 1);
        if (!n || !(s.attributes & HidSixAxisSensorAttribute_IsConnected)) n = hidGetSixAxisSensorStates(g_six[2], &s, 1);
    } else {
        n = hidGetSixAxisSensorStates(g_six[k], &s, 1);
    }
    if (n && (s.attributes & HidSixAxisSensorAttribute_IsConnected)) {
        out->motion = 1;
        out->gyro[0] = s.angular_velocity.x, out->gyro[1] = s.angular_velocity.y, out->gyro[2] = s.angular_velocity.z;
        out->accel[0] = s.acceleration.x, out->accel[1] = s.acceleration.y, out->accel[2] = s.acceleration.z;
    }
}

void ps5nx_rumble(uint8_t strong, uint8_t weak) {
    HidVibrationValue v = {strong / 255.f, 160.f, weak / 255.f, 320.f}, off = {0, 160.f, 0, 320.f}, two[2];
    static int last = -1;
    int k = kind();
    if (last >= 0 && last != k && g_has_vib[last]) {
        two[0] = two[1] = off;
        hidSendVibrationValues(g_vib[last], two, 2);
    }
    last = k;
    two[0] = two[1] = v;
    if (g_has_vib[k]) hidSendVibrationValues(g_vib[k], two, 2);
}

// Ahead of the drawing and of file work, behind the system's own threads.
void ps5nx_urgent(void) { svcSetThreadPriority(CUR_THREAD_HANDLE, 0x2A); }
