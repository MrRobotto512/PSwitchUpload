/* The console side of the tests: ps5upload's real file runners, plus canned answers for what needs
 * a PS5 (drives, sensors), and the server settings a real helper uses. */
#define _GNU_SOURCE /* memmem, whose answer is used as a pointer below */
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "ava1_app_gen.h"
#include "ava1_server.h"
#include "mgmt_fs.h"
#include "mgmt_rpc.h"
#include "path_policy.h"
#include "vpad.h"
#include "vpad_insert_abi.h"
#include <errno.h>

static char g_volumes[2048];
static char g_code_path[512];
static ava1_server_cfg_t g_launch; /* has_launch, launch_key, launch_token */
static unsigned g_pairing_s;

static int text(mgmt_ctx_t *cx, const char *s) { return mgmt_reply_text(cx, s, strlen(s), -1); }
static int run_volumes(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { (void)q; (void)n; return text(cx, g_volumes); }
static int run_temps(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    (void)q; (void)n;
    return text(cx, "cpu_temp=58\nsoc_temp=63\ncpu_freq_mhz=3500\nsoc_clock_mhz=0\nsoc_power_mw=0\ncpu_usage_pct=12\nfan_duty_pct=31\n");
}
static int run_info(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    (void)q; (void)n;
    return text(cx, "model=PlayStation 5\nserial=\nhw_model=CFI-1200\nos=FreeBSD 11.0\nncpu=16\nphysmem=17179869184\n");
}
static int run_storage(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    (void)q; (void)n;
    return text(cx, "total_bytes=900000000000\nfree_bytes=310000000000\nused_bytes=590000000000\nuser_total_bytes=848000000000\nuser_free_bytes=301000000000\n");
}
/* Remote Play's side of pairing: off at first, a fixed PIN (core/src/standin.rs takes it). */
static int g_rp_on, g_rp_user = 1;
/* The tests change the switches from outside: a file with two digits, taken once. */
static void rp_from_file(void) {
    const char *p = getenv("FAKEPS5_RP");
    FILE *f = p ? fopen(p, "r") : NULL;
    int a, b;
    if (!f) return;
    if (fscanf(f, "%d %d", &a, &b) == 2) { g_rp_on = a; g_rp_user = b; }
    fclose(f);
    remove(p);
}
static int run_rp_ready(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    char s[600];
    (void)q; (void)n;
    rp_from_file();
    snprintf(s, sizeof s, "{\"fw_magic\":325058567,\"has_per_user\":1,\"foreground_uid\":268435456,\"account_uid\":268435456,"
             "\"account_via\":\"foreground\",\"account_id_b64\":\"iHdmVUQzIhE=\",\"account_id_raw\":1234605616436508552,"
             "\"account_type\":\"np\",\"service_enabled\":%d,\"user_enabled\":%d,\"symbols_ok\":1,\"registry_err\":0}", g_rp_on, g_rp_user);
    return text(cx, s);
}
static int run_rp_enable(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    rp_from_file();
    /* The request names the scope: "service" or "user". */
    if (memmem(q, n, "user", 4)) g_rp_user = 1; else g_rp_on = 1;
    return run_rp_ready(q, n, cx);
}
static int run_rp_request(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    (void)q; (void)n;
    return text(cx, "{\"ok\":true,\"snapshot\":{\"pin\":\"12345678\",\"account_id\":\"iHdmVUQzIhE=\"}}");
}
static int run_rp_cancel(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { (void)q; (void)n; return text(cx, "{\"ok\":true}"); }
static void *leave(void *a) { (void)a; usleep(300 * 1000); _exit(0); }
static int run_shutdown(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    pthread_t t;
    (void)q; (void)n;
    pthread_create(&t, NULL, leave, NULL);
    return text(cx, "{}");
}

/* The console's own Tailscale device (method 198), as far as the app looks: off at first; after
 * "enable" it waits for a sign-in for two questions, then runs at the address in FAKEPS5_TAIL. */
static int g_tn_on, g_tn_asked;
static char g_tn_allow[256];
static int run_tailnet(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    char s[900];
    const char *ip = getenv("FAKEPS5_TAIL");
    const uint8_t *add;
    if (!ip) ip = "100.64.0.5";
    if (memmem(q, n, "\"enable\"", 8)) {
        /* The console cannot look names up: the app has to say where the server is. */
        if (!memmem(q, n, "control_addr", 12)) return text(cx, "{\"ok\":false,\"err\":\"control_addr_missing\"}");
        if (!g_tn_on) g_tn_asked = 0;
        g_tn_on = 1;
    } else if (memmem(q, n, "\"disable\"", 9)) {
        g_tn_on = 0;
    } else if (memmem(q, n, "\"allow_add\"", 11) && (add = memmem(q, n, "\"ip\":\"", 6)) != NULL) {
        size_t have = strlen(g_tn_allow), i = 0;
        add += 6;
        if (have && have + 1 < sizeof g_tn_allow) g_tn_allow[have++] = ',';
        while (add + i < q + n && add[i] != '"' && have + 1 < sizeof g_tn_allow) g_tn_allow[have++] = (char)add[i++];
        g_tn_allow[have] = 0;
    } else if (g_tn_on && g_tn_asked < 3) {
        g_tn_asked++;
    }
    {
        int running = g_tn_on && g_tn_asked >= 2;
        snprintf(s, sizeof s, "{\"ok\":true,\"enabled\":%s,\"state\":\"%s\",\"login_url\":\"%s\",\"ip\":\"%s\",\"name\":\"ps5-test-ps5u\","
                 "\"allow_mode\":\"listed\",\"allow\":\"%s\",\"warning\":\"\",\"error\":\"\"}",
                 g_tn_on ? "true" : "false", !g_tn_on ? "off" : running ? "running" : "needs-login",
                 g_tn_on && !running ? "https://login.tailscale.com/a/9f8e7d6c5b4a" : "", running ? ip : "", g_tn_allow);
    }
    return text(cx, s);
}

/* ---- Players 2 to 4: ps5upload's own controller code (payload/src/vpad.c) over a /dev/hid that
 * writes down what each controller was sent, one line a time, into the file FAKEPS5_PAD names:
 *   add H            a controller was made (H: its handle)
 *   pad H BUTTONS LX LY RX RY L2 R2 TOUCHES   a state it took (the buttons in hex)
 *   delete H
 * FAKEPS5_PAD_REFUSE: the console takes no state (a system software with another layout).
 * FAKEPS5_PAD_TAKEN=2: someone else is that player already. The game asks each controller to
 * shake as hard as its triggers are pressed. */
#define PADS 16
static pthread_mutex_t g_pad_mtx = PTHREAD_MUTEX_INITIALIZER;
static struct { int live; uint8_t l2, r2; } g_pads[PADS];
static int g_pad_next = 1;
static void pad_note(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
#include <stdarg.h>
static void pad_note(const char *fmt, ...) {
    const char *p = getenv("FAKEPS5_PAD");
    FILE *f = p ? fopen(p, "a") : NULL;
    va_list ap;
    if (!f) return;
    va_start(ap, fmt);
    vfprintf(f, fmt, ap);
    va_end(ap);
    fclose(f);
}
static uint64_t rd64(const uint8_t *p) { uint64_t v; memcpy(&v, p, 8); return v; }
static uint32_t rd32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static int pad_open(void) { return 100; }
static void pad_close(int fd) { (void)fd; }
static int pad_ioctl(int fd, unsigned long req, void *arg) {
    const uint8_t *a = arg;
    int rc = 0;
    (void)fd;
    pthread_mutex_lock(&g_pad_mtx);
    if (req == VPAD_IOCTL_ADD) {
        /* {u32 op = 3; pad; u64 desc*; u64 int* handle} */
        if (rd32(a) != 3) rc = -EINVAL;
        else if (g_pad_next >= PADS) rc = -ENOSPC;
        else {
            g_pads[g_pad_next].live = 1;
            g_pads[g_pad_next].l2 = g_pads[g_pad_next].r2 = 0;
            *(int *)(uintptr_t)rd64(a + 16) = g_pad_next;
            pad_note("add %d\n", g_pad_next++);
        }
    } else if (req == VPAD_IOCTL_INSERT || req == VPAD_INSERT_IOCTL_403) {
        /* {u32 handle; pad; u64 state*; u8 0}: the state block's buttons at 0x0C, sticks at 0x10,
         * triggers at 0x14, how many fingers at 0x1C */
        uint32_t h = rd32(a);
        const uint8_t *b = (const uint8_t *)(uintptr_t)rd64(a + 8);
        if (req != VPAD_IOCTL_INSERT || getenv("FAKEPS5_PAD_REFUSE")) rc = -EINVAL;
        else if (h >= PADS || !g_pads[h].live) rc = -ENOENT;
        else {
            g_pads[h].l2 = b[0x14];
            g_pads[h].r2 = b[0x15];
            pad_note("pad %u %x %u %u %u %u %u %u %u\n", h, rd32(b + 0x0C), b[0x10], b[0x11], b[0x12], b[0x13], b[0x14], b[0x15], b[0x1C]);
        }
    } else if (req == VPAD_IOCTL_DELETE) {
        /* {u8 op = 5; pad7; u32 handle} */
        uint32_t h = rd32(a + 8);
        if (a[0] != 5 || h >= PADS || !g_pads[h].live) rc = -EINVAL;
        else {
            g_pads[h].live = 0;
            pad_note("delete %u\n", h);
        }
    } else if (req == VPAD_IOCTL_OUTPUT) {
        /* {u32 handle; pad; u64 fields[12]}: motors is field 2, color field 3 */
        uint32_t h = rd32(a);
        if (h >= PADS || !g_pads[h].live) rc = -ENOENT;
        else {
            uint8_t motors[2] = {g_pads[h].l2, g_pads[h].r2}, color[3] = {0, 0, 255};
            memcpy((uint8_t *)(uintptr_t)rd64(a + 8 + 2 * 8), motors, 2);
            memcpy((uint8_t *)(uintptr_t)rd64(a + 8 + 3 * 8), color, 3);
            *(uint32_t *)(uintptr_t)rd64(a + 8) = 1;
            *(uint32_t *)(uintptr_t)rd64(a + 8 + 11 * 8) = 1;
        }
    } else {
        rc = -ENOTTY;
    }
    pthread_mutex_unlock(&g_pad_mtx);
    return rc;
}
static const vpad_hid_t k_pad_hid = {pad_open, pad_ioctl, pad_close};
static uint32_t pad_user(void) { return 0x10000001u; }

typedef int (*vpad_fn)(const char *body, size_t n, long long now_ms, char *out, size_t cap);
/* As the helper's own table does (mgmt_call_text_keep): a refusal, {"ok":false,"err":..}, is an
 * error status whose cause is that whole body. */
static int vpad_answer(mgmt_ctx_t *cx, const char *out, int len) {
    char token[64];
    if (len < 0) return mgmt_reply_error(cx, AVA1_ERR_INTERNAL, "internal");
    if (mgmt_legacy_failure(out, (size_t)len, token, sizeof token)) {
        int st = mgmt_status_for_token(token);
        if ((size_t)len > cx->cap) return mgmt_reply_error(cx, st, token);
        memcpy(cx->out, out, (size_t)len);
        cx->out_len = (size_t)len;
        return st;
    }
    return mgmt_reply_text(cx, out, (size_t)len, -1);
}
static int vpad_run(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx, vpad_fn fn) {
    static __thread char body[VPAD_REQ_MAX + 1];
    char out[VPAD_OUT_MAX];
    ava1_mgmt_text_t m;
    if (ava1_mgmt_text_decode(q, n, &m) != 0 || m.body_len > VPAD_REQ_MAX) return mgmt_reply_error(cx, AVA1_ERR_PROTOCOL, "bad_request");
    memcpy(body, m.body, m.body_len);
    body[m.body_len] = 0;
    return vpad_answer(cx, out, fn(body, m.body_len, vpad_now_ms(), out, sizeof out));
}
static int run_vpad_open(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    static __thread char body[VPAD_REQ_MAX + 1];
    char out[VPAD_OUT_MAX];
    ava1_mgmt_text_t m;
    if (ava1_mgmt_text_decode(q, n, &m) != 0 || m.body_len > VPAD_REQ_MAX) return mgmt_reply_error(cx, AVA1_ERR_PROTOCOL, "bad_request");
    memcpy(body, m.body, m.body_len);
    body[m.body_len] = 0;
    return vpad_answer(cx, out, vpad_open_json(body, m.body_len, vpad_now_ms(), pad_user, out, sizeof out));
}
static int run_vpad_state(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return vpad_run(q, n, cx, vpad_state_json); }
static int run_vpad_states(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return vpad_run(q, n, cx, vpad_states_json); }
static int run_vpad_hb(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return vpad_run(q, n, cx, vpad_hb_json); }
static int run_vpad_close(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return vpad_run(q, n, cx, vpad_close_json); }
static int run_vpad_output(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return vpad_run(q, n, cx, vpad_output_json); }
static int run_vpad_status(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    char out[VPAD_OUT_MAX];
    (void)q; (void)n;
    return vpad_answer(cx, out, vpad_status_json(vpad_now_ms(), out, sizeof out));
}

/* ---- saves, captures and cheats: answered in Rust (src/more.rs) ---- */
int fake_more(unsigned method, const uint8_t *body, size_t n, char *out, size_t cap, int *more);
static int more_run(unsigned method, const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) {
    ava1_mgmt_text_t m;
    char token[64];
    char *out;
    int more = -1, len, rc;
    if (ava1_mgmt_text_decode(q, n, &m) != 0) return mgmt_reply_error(cx, AVA1_ERR_PROTOCOL, "bad_request");
    out = malloc(AVA1_RPC_TEXT_MAX);
    if (!out) return mgmt_reply_error(cx, AVA1_ERR_INTERNAL, "oom");
    len = fake_more(method, m.body, m.body_len, out, AVA1_RPC_TEXT_MAX, &more);
    if (len < 0) {
        rc = mgmt_reply_error(cx, AVA1_ERR_INTERNAL, "internal");
    } else if (mgmt_legacy_failure(out, (size_t)len, token, sizeof token)) {
        /* As the helper's own table does (mgmt_call_text_keep): the body is the cause. */
        rc = mgmt_status_for_token(token);
        if ((size_t)len > cx->cap) rc = mgmt_reply_error(cx, rc, token);
        else { memcpy(cx->out, out, (size_t)len); cx->out_len = (size_t)len; }
    } else {
        rc = mgmt_reply_text(cx, out, (size_t)len, more);
    }
    free(out);
    return rc;
}
#define MORE(name, method) static int name(const uint8_t *q, uint32_t n, mgmt_ctx_t *cx) { return more_run(method, q, n, cx); }
MORE(run_apps, AVA1_METHOD_APP_LIST)
MORE(run_appdb, AVA1_METHOD_APP_DB_QUERY)
MORE(run_saves, AVA1_METHOD_SAVES_LIST)
MORE(run_shots, AVA1_METHOD_SHOTS_LIST)
MORE(run_videos, AVA1_METHOD_VIDEOS_LIST)
MORE(run_users, AVA1_METHOD_USER_LIST)
MORE(run_cheats_list, AVA1_METHOD_CHEATS_LIST)
MORE(run_cheats_get, AVA1_METHOD_CHEATS_GET)
MORE(run_cheats_toggle, AVA1_METHOD_CHEATS_TOGGLE)
MORE(run_cheats_delete, AVA1_METHOD_CHEATS_DELETE)
MORE(run_cheats_reload, AVA1_METHOD_CHEATS_RELOAD)
MORE(run_cheats_status, AVA1_METHOD_CHEATS_STATUS)
MORE(run_cheats_engine, AVA1_METHOD_CHEATS_ENGINE_SET)

static const mgmt_entry_t k_table[] = {
    {AVA1_METHOD_APP_LIST, 34, 35, 0, run_apps},
    {AVA1_METHOD_APP_DB_QUERY, 34, 35, 0, run_appdb},
    {AVA1_METHOD_SAVES_LIST, 34, 35, 0, run_saves},
    {AVA1_METHOD_SHOTS_LIST, 34, 35, 0, run_shots},
    {AVA1_METHOD_VIDEOS_LIST, 34, 35, 0, run_videos},
    {AVA1_METHOD_USER_LIST, 34, 35, 0, run_users},
    {AVA1_METHOD_CHEATS_LIST, 34, 35, 0, run_cheats_list},
    {AVA1_METHOD_CHEATS_GET, 34, 35, 0, run_cheats_get},
    {AVA1_METHOD_CHEATS_TOGGLE, 34, 35, 0, run_cheats_toggle},
    {AVA1_METHOD_CHEATS_DELETE, 34, 35, 0, run_cheats_delete},
    {AVA1_METHOD_CHEATS_RELOAD, 34, 35, 0, run_cheats_reload},
    {AVA1_METHOD_CHEATS_STATUS, 34, 35, 0, run_cheats_status},
    {AVA1_METHOD_CHEATS_ENGINE_SET, 34, 35, 0, run_cheats_engine},
    {AVA1_METHOD_VPAD_OPEN, 346, 347, 0, run_vpad_open},
    {AVA1_METHOD_VPAD_STATE, 348, 349, 0, run_vpad_state},
    {AVA1_METHOD_VPAD_STATES, 350, 351, 0, run_vpad_states},
    {AVA1_METHOD_VPAD_HB, 352, 353, 0, run_vpad_hb},
    {AVA1_METHOD_VPAD_CLOSE, 354, 355, 0, run_vpad_close},
    {AVA1_METHOD_VPAD_OUTPUT, 356, 357, 0, run_vpad_output},
    {AVA1_METHOD_VPAD_STATUS, 358, 359, 0, run_vpad_status},
    {AVA1_METHOD_TAILNET, 366, 367, 0, run_tailnet},
    {AVA1_METHOD_NODE_SHUTDOWN, 22, 23, 0, run_shutdown},
    {AVA1_METHOD_FS_VOLUMES, 34, 35, 0, run_volumes},
    {AVA1_METHOD_HW_TEMPS, 34, 35, 0, run_temps},
    {AVA1_METHOD_HW_INFO, 34, 35, 0, run_info},
    {AVA1_METHOD_HW_STORAGE, 34, 35, 0, run_storage},
    {AVA1_METHOD_FS_LIST, 36, 37, 0, mgmt_run_fs_list},
    {AVA1_METHOD_FS_STAT, 36, 37, 0, mgmt_run_fs_stat},
    {AVA1_METHOD_FS_FREESPACE, 34, 35, 0, mgmt_run_fs_freespace},
    {AVA1_METHOD_FS_MKDIR, 46, 47, 0, mgmt_run_fs_mkdir},
    {AVA1_METHOD_FS_RENAME, 42, 43, 0, mgmt_run_fs_rename},
    {AVA1_METHOD_FS_CHMOD, 44, 45, 0, mgmt_run_fs_chmod},
    {AVA1_METHOD_FS_READ, 48, 49, 0, mgmt_run_fs_read},
    {AVA1_METHOD_FS_WRITE, 130, 131, 0, mgmt_run_fs_write},
    {AVA1_METHOD_RP_REQUEST, 188, 189, 0, run_rp_request},
    {AVA1_METHOD_RP_CANCEL, 190, 191, 0, run_rp_cancel},
    {AVA1_METHOD_RP_READINESS, 248, 248, 0, run_rp_ready},
    {AVA1_METHOD_RP_ENABLE, 249, 249, 0, run_rp_enable},
};

void ava1_test_app_install(void); /* the method table and the file jobs, hooked into the server */

/* A stand-in whose root is "/" itself (test/gallery.sh, so that its paths read as a PS5's): the
 * test rules of ps5upload take a root folder and refuse everything under "/". These are the real
 * helper's writable roots instead. */
static int slash_lexical(const char *p) {
    static const char *const roots[] = {"/data", "/user", "/mnt"};
    if (p[0] != '/' || strstr(p, "/../") || strstr(p, "/./")) return 0;
    for (size_t i = 0; i < sizeof roots / sizeof *roots; i++) {
        size_t n = strlen(roots[i]);
        if (strncmp(p, roots[i], n) == 0 && (p[n] == '/' || p[n] == '\0')) return 1;
    }
    return 0;
}
static int slash_write(const char *p) { return path_resolve_allowed(p, slash_lexical); }
static int slash_read(const char *p, int unsafe_read) { (void)unsafe_read; return path_resolve_allowed(p, slash_lexical); }
void fake_root_is_slash(void) {
    mgmt_fs_policy_t p;
    memset(&p, 0, sizeof p);
    p.write_allowed = slash_write;
    p.read_allowed = slash_read;
    mgmt_fs_set_policy(&p);
}

int fake_setup(const char *volumes, const char *code_path, unsigned pairing_s, const uint8_t *key, const uint8_t *token) {
    snprintf(g_volumes, sizeof g_volumes, "%s", volumes);
    snprintf(g_code_path, sizeof g_code_path, "%s", code_path);
    g_pairing_s = pairing_s;
    if (key && token) {
        g_launch.has_launch = 1;
        memcpy(g_launch.launch_key, key, 32);
        memcpy(g_launch.launch_token, token, 16);
    }
    ava1_test_app_install();
    vpad_set_hid(&k_pad_hid);
    if (getenv("FAKEPS5_PAD_TAKEN")) {
        char q[160], out[VPAD_OUT_MAX];
        int n = snprintf(q, sizeof q, "{\"slot\":%d,\"token\":\"0123456789abcdef0123456789abcdef\"}", atoi(getenv("FAKEPS5_PAD_TAKEN")));
        vpad_open_json(q, (size_t)n, vpad_now_ms(), pad_user, out, sizeof out);
    }
    return mgmt_rpc_install(k_table, sizeof k_table / sizeof k_table[0], NULL, NULL, NULL);
}

/* The console shows the code on its screen; here, in a file. */
static void on_pair(const char *name, uint32_t code) {
    FILE *f = fopen(g_code_path, "w");
    if (f) { fprintf(f, "%06u\n", code); fclose(f); }
    fprintf(stderr, "fakeps5: %s wants to pair, code %06u\n", name, code);
}
static void on_log(const char *line) { fprintf(stderr, "fakeps5: %s\n", line); }

int __real_ava1_server_start(const ava1_server_cfg_t *cfg);
int __wrap_ava1_server_start(const ava1_server_cfg_t *cfg);
int __wrap_ava1_server_start(const ava1_server_cfg_t *cfg) {
    ava1_server_cfg_t c = *cfg;
    const char *name = getenv("FAKEPS5_NAME");
    snprintf(c.name, sizeof c.name, "%s", name ? name : "PS5-Test");
    c.caps |= AVA1_CAP_MGMT;
    c.on_pair_request = on_pair;
    c.log = on_log;
    c.pairing_window_s = g_pairing_s;
    if (g_launch.has_launch) {
        c.has_launch = 1;
        memcpy(c.launch_key, g_launch.launch_key, 32);
        memcpy(c.launch_token, g_launch.launch_token, 16);
    }
    return __real_ava1_server_start(&c);
}
