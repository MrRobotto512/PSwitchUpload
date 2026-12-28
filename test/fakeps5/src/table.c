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

static const mgmt_entry_t k_table[] = {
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
