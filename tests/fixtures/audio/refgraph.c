/* refgraph <scenario> <outprefix>
   Runs one node graph scenario with the real miniaudio 0.11.26 (MSVC build, see gen_graph.py) and
   writes <outprefix>.f32 (every sample the graph produced, as little-endian float32) and
   <outprefix>.i64 (the integers the scenario recorded: frames read, graph time, result codes, as
   little-endian int64). tests/audio_graph.str builds the same graphs, in the same order, with the
   Strata port and compares both files bit for bit.

   Build (x64 Native Tools prompt, miniaudio.h in the include path):
       cl /nologo /O1 /fp:precise /I<dir of miniaudio.h> /Fe:refgraph.exe refgraph.c

   MA_ASSERT is silenced: the harness deliberately feeds invalid configurations to read back the
   result codes, and miniaudio asserts on some of them in debug-style builds. */
#define MA_ASSERT(c) ((void)0)
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_DECODING
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_ENGINE
#include <stdint.h>
#include "miniaudio.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define NEL(a) ((int)(sizeof(a) / sizeof((a)[0])))
#define SR 48000

/* ---------------------------------------------------------------- recording */
static float*   g_f; static size_t g_nf, g_capf;
static int64_t  g_i[65536]; static int g_ni;

static void rec_i(int64_t v) { g_i[g_ni++] = v; }
static void rec_f(const float* p, size_t n) {
    if (g_nf + n > g_capf) { g_capf = (g_nf + n) * 2 + 1024; g_f = (float*)realloc(g_f, g_capf * sizeof(float)); }
    memcpy(g_f + g_nf, p, n * sizeof(float)); g_nf += n;
}
#define OK(x) do { ma_result _r = (x); if (_r != MA_SUCCESS) { fprintf(stderr, "FAIL %s -> %d (line %d)\n", #x, (int)_r, __LINE__); exit(3); } } while (0)

/* Read the blocks `sizes` from the graph; after each record frames read and the graph time. */
static void render(ma_node_graph* g, const int* sizes, int n) {
    ma_uint32 ch = ma_node_graph_get_channels(g);
    int i; size_t k;
    for (i = 0; i < n; i++) {
        size_t sz = (size_t)sizes[i];
        float* buf = (float*)malloc(sz * ch * sizeof(float));
        ma_uint64 rd = 0;
        for (k = 0; k < sz * ch; k++) buf[k] = 7.0f;    /* sentinel: shows any frame the graph forgot to write */
        OK(ma_node_graph_read_pcm_frames(g, buf, sz, &rd));
        rec_f(buf, sz * ch);
        rec_i((int64_t)rd);
        rec_i((int64_t)ma_node_graph_get_time(g));
        free(buf);
    }
}

static void graph_init(ma_node_graph* g, int ch, int ps) {
    ma_node_graph_config c = ma_node_graph_config_init((ma_uint32)ch);
    c.processingSizeInFrames = (ma_uint32)ps;
    OK(ma_node_graph_init(&c, NULL, g));
}
static ma_node* endpoint(ma_node_graph* g) { return ma_node_graph_get_endpoint(g); }

static const int B1[] = { 1, 7, 100, 333, 480, 481, 1000, 17, 2048, 5 };
static const int B2[] = { 300, 700, 1, 1500, 2000, 500 };
static const int B3[] = { 500, 333, 1, 1000, 77, 513, 2000 };
static const int B4[] = { 400, 400, 333, 400, 1, 500 };

/* ---------------------------------------------------------------- ramp data source */
/* Exact floats, deterministic: value(frame n, channel c) = ((n*7 + c*131 + salt*29) % 211 - 105) / 128. */
typedef struct { ma_data_source_base base; ma_uint32 ch, salt; ma_uint64 cur, len; } ramp;
#define INF_LEN ((ma_uint64)-1)
static float ramp_val(ma_uint64 n, ma_uint32 c, ma_uint32 salt) {
    return (float)((int)((n * 7 + c * 131 + salt * 29) % 211) - 105) / 128.0f;
}
static ma_result ramp_read(ma_data_source* ds, void* out, ma_uint64 frames, ma_uint64* got) {
    ramp* r = (ramp*)ds; float* o = (float*)out; ma_uint64 i; ma_uint32 c; ma_uint64 n = 0;
    for (i = 0; i < frames; i++) {
        if (r->len != INF_LEN && r->cur >= r->len) break;
        if (o) for (c = 0; c < r->ch; c++) o[i * r->ch + c] = ramp_val(r->cur, c, r->salt);
        r->cur++; n++;
    }
    *got = n;
    return n < frames ? MA_AT_END : MA_SUCCESS;
}
static ma_result ramp_seek(ma_data_source* ds, ma_uint64 f) { ((ramp*)ds)->cur = f; return MA_SUCCESS; }
static ma_result ramp_fmt(ma_data_source* ds, ma_format* f, ma_uint32* ch, ma_uint32* sr, ma_channel* map, size_t cap) {
    (void)map; (void)cap;
    *f = ma_format_f32; *ch = ((ramp*)ds)->ch; *sr = SR; return MA_SUCCESS;
}
static ma_result ramp_cursor(ma_data_source* ds, ma_uint64* c) { *c = ((ramp*)ds)->cur; return MA_SUCCESS; }
static ma_result ramp_len(ma_data_source* ds, ma_uint64* l) {
    ramp* r = (ramp*)ds; if (r->len == INF_LEN) return MA_NOT_IMPLEMENTED; *l = r->len; return MA_SUCCESS;
}
static ma_data_source_vtable ramp_vt = { ramp_read, ramp_seek, ramp_fmt, ramp_cursor, ramp_len, NULL, 0 };
static void ramp_init(ramp* r, int ch, int salt, ma_uint64 len) {
    ma_data_source_config c = ma_data_source_config_init();
    memset(r, 0, sizeof(*r));
    c.vtable = &ramp_vt;
    OK(ma_data_source_init(&c, &r->base));
    r->ch = (ma_uint32)ch; r->salt = (ma_uint32)salt; r->len = len;
}
static void ds_node(ma_node_graph* g, ma_data_source_node* n, ma_data_source* src) {
    ma_data_source_node_config c = ma_data_source_node_config_init(src);
    OK(ma_data_source_node_init(g, &c, NULL, n));
}
static void wave(ma_waveform* w, int ch, ma_waveform_type t, double amp, double freq) {
    ma_waveform_config c = ma_waveform_config_init(ma_format_f32, (ma_uint32)ch, SR, t, amp, freq);
    OK(ma_waveform_init(&c, w));
}
static void attach(void* from, int bus, void* to, int tobus) { OK(ma_node_attach_output_bus(from, (ma_uint32)bus, to, (ma_uint32)tobus)); }

/* ---------------------------------------------------------------- custom nodes */
/* up: 1 channel in, 2 out: L = x, R = x * -0.5 + 0.125 */
static void up_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    ma_uint32 f; (void)n; (void)cin;
    for (f = 0; f < *cout; f++) { out[0][f * 2] = in[0][f]; out[0][f * 2 + 1] = in[0][f] * -0.5f + 0.125f; }
}
static ma_node_vtable up_vt = { up_process, NULL, 1, 1, 0 };
/* down: 2 channels in, 1 out: (L + R) * 0.5 */
static void down_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    ma_uint32 f; (void)n; (void)cin;
    for (f = 0; f < *cout; f++) out[0][f] = (in[0][f * 2] + in[0][f * 2 + 1]) * 0.5f;
}
static ma_node_vtable down_vt = { down_process, NULL, 1, 1, 0 };
static void custom_init(ma_node_graph* g, void* node, ma_node_vtable* vt, const ma_uint32* inch, const ma_uint32* outch) {
    ma_node_config c = ma_node_config_init();
    c.vtable = vt; c.pInputChannels = inch; c.pOutputChannels = outch;
    OK(ma_node_init(g, &c, NULL, node));
}
static void up_init(ma_node_graph* g, ma_node_base* n) { ma_uint32 i = 1, o = 2; custom_init(g, n, &up_vt, &i, &o); }
static void down_init(ma_node_graph* g, ma_node_base* n) { ma_uint32 i = 2, o = 1; custom_init(g, n, &down_vt, &i, &o); }

/* x: inputs {1ch, 2ch}, outputs {2ch, 1ch}. out0 = in1 * in0 (in0 broadcast), out1 = in1.L * 0.5 + in1.R * 0.25 */
static void x_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    ma_uint32 f; (void)n; (void)cin;
    for (f = 0; f < *cout; f++) {
        out[0][f * 2]     = in[1][f * 2]     * in[0][f];
        out[0][f * 2 + 1] = in[1][f * 2 + 1] * in[0][f];
        out[1][f]         = in[1][f * 2] * 0.5f + in[1][f * 2 + 1] * 0.25f;
    }
}
static ma_node_vtable x_vt = { x_process, NULL, 2, 2, 0 };

/* rate: 2ch, averages pairs of input frames, with a frame carried across calls. Asks for more input than it uses. */
typedef struct { ma_node_base base; int have; float st[2]; } rate_node;
static void rate_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    rate_node* r = (rate_node*)n; ma_uint32 consumed = 0, produced = 0;
    while (consumed < *cin && produced < *cout) {
        const float* f = in[0] + consumed * 2;
        if (!r->have) { r->st[0] = f[0]; r->st[1] = f[1]; r->have = 1; }
        else { out[0][produced * 2] = (r->st[0] + f[0]) * 0.5f; out[0][produced * 2 + 1] = (r->st[1] + f[1]) * 0.5f; produced++; r->have = 0; }
        consumed++;
    }
    *cin = consumed; *cout = produced;
}
static ma_result rate_required(ma_node* n, ma_uint32 outFrames, ma_uint32* inFrames) { (void)n; *inFrames = outFrames * 2 + 10; return MA_SUCCESS; }
static ma_node_vtable rate_vt = { rate_process, rate_required, 1, 1, MA_NODE_FLAG_DIFFERENT_PROCESSING_RATES };

/* nullin: continuous processing, allows a null input. Null input: a counter ramp. Otherwise in * 0.5 + 0.25. */
typedef struct { ma_node_base base; ma_uint64 ctr; } nullin_node;
static void nullin_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    nullin_node* r = (nullin_node*)n; ma_uint32 f, s; (void)cin;
    for (f = 0; f < *cout; f++) {
        if (in == NULL) {
            float v = (float)(r->ctr % 64) / 64.0f; out[0][f * 2] = v; out[0][f * 2 + 1] = -v; r->ctr++;
        } else {
            for (s = 0; s < 2; s++) out[0][f * 2 + s] = in[0][f * 2 + s] * 0.5f + 0.25f;
        }
    }
}
static ma_node_vtable nullin_vt = { nullin_process, NULL, 1, 1, MA_NODE_FLAG_CONTINUOUS_PROCESSING | MA_NODE_FLAG_ALLOW_NULL_INPUT };

/* silent source: writes a ramp but is flagged silent, so a graph must not mix it. */
typedef struct { ma_node_base base; ma_uint64 ctr; ma_uint32 salt; } silent_node;
static void silent_process(ma_node* n, const float** in, ma_uint32* cin, float** out, ma_uint32* cout) {
    silent_node* r = (silent_node*)n; ma_uint32 f; (void)in; (void)cin;
    for (f = 0; f < *cout; f++) { out[0][f * 2] = ramp_val(r->ctr, 0, r->salt); out[0][f * 2 + 1] = ramp_val(r->ctr, 1, r->salt); r->ctr++; }
}
static ma_node_vtable silent_vt = { silent_process, NULL, 0, 1, MA_NODE_FLAG_SILENT_OUTPUT };

/* ---------------------------------------------------------------- scenarios */
static void sc_basic(int ps) {
    ma_node_graph g; ma_waveform w; ma_data_source_node dn;
    graph_init(&g, 2, ps); wave(&w, 2, ma_waveform_type_sine, 0.5, 441.0); ds_node(&g, &dn, &w);
    attach(&dn, 0, endpoint(&g), 0);
    render(&g, B1, NEL(B1));
    ma_data_source_node_uninit(&dn, NULL); ma_node_graph_uninit(&g, NULL);
}

static void sc_fan(int ps) {
    ma_node_graph g; ramp r; ma_data_source_node dn; ma_splitter_node sp; ma_hpf_node hp; ma_lpf_node lp;
    ma_waveform sq; ma_data_source_node sqn;
    graph_init(&g, 2, ps);
    ramp_init(&r, 2, 1, INF_LEN); ds_node(&g, &dn, &r);
    { ma_splitter_node_config c = ma_splitter_node_config_init(2); c.outputBusCount = 3; OK(ma_splitter_node_init(&g, &c, NULL, &sp)); }
    { ma_hpf_node_config c = ma_hpf_node_config_init(2, SR, 1000.0, 2); OK(ma_hpf_node_init(&g, &c, NULL, &hp)); }
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 800.0, 3); OK(ma_lpf_node_init(&g, &c, NULL, &lp)); }
    wave(&sq, 2, ma_waveform_type_square, 0.25, 220.0); ds_node(&g, &sqn, &sq);
    attach(&dn, 0, &sp, 0);
    attach(&sp, 0, endpoint(&g), 0);
    attach(&sp, 1, &hp, 0); attach(&hp, 0, endpoint(&g), 0);
    attach(&sp, 2, &lp, 0); attach(&lp, 0, endpoint(&g), 0);
    attach(&sqn, 0, endpoint(&g), 0);
    render(&g, B1, NEL(B1));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_chain(int ps) {
    ma_node_graph g; ramp r; ma_data_source_node dn;
    ma_lpf_node lp; ma_hpf_node hp; ma_biquad_node bq; ma_peak_node pk; ma_notch_node nt;
    ma_loshelf_node ls; ma_hishelf_node hs; ma_bpf_node bp; ma_delay_node dl;
    graph_init(&g, 2, ps);
    ramp_init(&r, 2, 2, INF_LEN); ds_node(&g, &dn, &r);
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 5000.0, 4); OK(ma_lpf_node_init(&g, &c, NULL, &lp)); }
    { ma_hpf_node_config c = ma_hpf_node_config_init(2, SR, 200.0, 2); OK(ma_hpf_node_init(&g, &c, NULL, &hp)); }
    { ma_biquad_node_config c = ma_biquad_node_config_init(2, 0.2f, 0.4f, 0.2f, 1.0f, -0.3f, 0.1f); OK(ma_biquad_node_init(&g, &c, NULL, &bq)); }
    { ma_peak_node_config c = ma_peak_node_config_init(2, SR, 6.0, 1.0, 1000.0); OK(ma_peak_node_init(&g, &c, NULL, &pk)); }
    { ma_notch_node_config c = ma_notch_node_config_init(2, SR, 2.0, 3000.0); OK(ma_notch_node_init(&g, &c, NULL, &nt)); }
    { ma_loshelf_node_config c = ma_loshelf_node_config_init(2, SR, 3.0, 0.7, 500.0); OK(ma_loshelf_node_init(&g, &c, NULL, &ls)); }
    { ma_hishelf_node_config c = ma_hishelf_node_config_init(2, SR, -4.0, 0.7, 6000.0); OK(ma_hishelf_node_init(&g, &c, NULL, &hs)); }
    { ma_bpf_node_config c = ma_bpf_node_config_init(2, SR, 2000.0, 2); OK(ma_bpf_node_init(&g, &c, NULL, &bp)); }
    { ma_delay_node_config c = ma_delay_node_config_init(2, SR, 1234, 0.5f); OK(ma_delay_node_init(&g, &c, NULL, &dl)); }
    ma_delay_node_set_wet(&dl, 0.7f); ma_delay_node_set_dry(&dl, 0.9f);
    attach(&dn, 0, &lp, 0); attach(&lp, 0, &hp, 0); attach(&hp, 0, &bq, 0); attach(&bq, 0, &pk, 0);
    attach(&pk, 0, &nt, 0); attach(&nt, 0, &ls, 0); attach(&ls, 0, &hs, 0); attach(&hs, 0, &bp, 0);
    attach(&bp, 0, &dl, 0); attach(&dl, 0, endpoint(&g), 0);
    render(&g, B1, NEL(B1));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_delay_tail(void) {
    static const int sz[] = { 999, 1, 1500, 2500 };
    ma_node_graph g; ramp r; ma_data_source_node dn; ma_delay_node dl;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 3, INF_LEN); ds_node(&g, &dn, &r);
    { ma_delay_node_config c = ma_delay_node_config_init(2, SR, 700, 0.6f); OK(ma_delay_node_init(&g, &c, NULL, &dl)); }
    OK(ma_node_set_state_time(&dn, ma_node_state_stopped, 2000));
    attach(&dn, 0, &dl, 0); attach(&dl, 0, endpoint(&g), 0);
    render(&g, sz, NEL(sz));
    rec_i((int64_t)ma_node_get_time(&dn)); rec_i((int64_t)ma_node_get_time(&dl));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_start_stop(int ps) {
    ma_node_graph g; ma_waveform w; ma_data_source_node dn;
    graph_init(&g, 2, ps); wave(&w, 2, ma_waveform_type_sine, 0.5, 441.0); ds_node(&g, &dn, &w);
    OK(ma_node_set_state_time(&dn, ma_node_state_started, 1000));
    OK(ma_node_set_state_time(&dn, ma_node_state_stopped, 3500));
    attach(&dn, 0, endpoint(&g), 0);
    render(&g, B2, NEL(B2));
    rec_i((int64_t)ma_node_get_time(&dn));
    rec_i((int64_t)ma_node_get_state_by_time(&dn, 999)); rec_i((int64_t)ma_node_get_state_by_time(&dn, 1000));
    rec_i((int64_t)ma_node_get_state_by_time(&dn, 3500)); rec_i((int64_t)ma_node_get_state_by_time(&dn, 3501));
    rec_i((int64_t)ma_node_get_state_by_time_range(&dn, 0, 999)); rec_i((int64_t)ma_node_get_state_by_time_range(&dn, 0, 1000));
    rec_i((int64_t)ma_node_get_state_by_time_range(&dn, 3500, 9000)); rec_i((int64_t)ma_node_get_state_by_time_range(&dn, 3501, 9000));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_start_stop2(void) {
    static const int sz[] = { 1200, 1300, 777, 1, 1000, 999, 1500 };
    ma_node_graph g; ramp r; ma_data_source_node dn; ma_hpf_node hp;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 4, INF_LEN); ds_node(&g, &dn, &r);
    { ma_hpf_node_config c = ma_hpf_node_config_init(2, SR, 300.0, 2); OK(ma_hpf_node_init(&g, &c, NULL, &hp)); }
    OK(ma_node_set_state_time(&dn, ma_node_state_stopped, 6000));
    OK(ma_node_set_state_time(&hp, ma_node_state_started, 2500));
    OK(ma_node_set_state_time(&hp, ma_node_state_stopped, 4100));
    attach(&dn, 0, &hp, 0); attach(&hp, 0, endpoint(&g), 0);
    render(&g, sz, NEL(sz));
    rec_i((int64_t)ma_node_get_time(&dn)); rec_i((int64_t)ma_node_get_time(&hp));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_time_jump(void) {
    static const int s1[] = { 1000 }, s2[] = { 1000, 1000 };
    ma_node_graph g; ma_waveform w; ma_data_source_node dn;
    graph_init(&g, 2, 0); wave(&w, 2, ma_waveform_type_sine, 0.5, 441.0); ds_node(&g, &dn, &w);
    OK(ma_node_set_state_time(&dn, ma_node_state_stopped, 5600));
    attach(&dn, 0, endpoint(&g), 0);
    render(&g, s1, 1);
    OK(ma_node_graph_set_time(&g, 5000));
    rec_i((int64_t)ma_node_graph_get_time(&g));
    render(&g, s2, 2);
    rec_i((int64_t)ma_node_get_time(&dn));
    OK(ma_node_set_time(&dn, 77)); rec_i((int64_t)ma_node_get_time(&dn));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_state(void) {
    ma_node_graph g; ramp r; ma_data_source_node dn; ma_hpf_node hp; int b = 500; int i;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 5, INF_LEN); ds_node(&g, &dn, &r);
    { ma_hpf_node_config c = ma_hpf_node_config_init(2, SR, 400.0, 2); OK(ma_hpf_node_init(&g, &c, NULL, &hp)); }
    attach(&dn, 0, &hp, 0); attach(&hp, 0, endpoint(&g), 0);
    for (i = 0; i < 6; i++) {
        if (i == 1) OK(ma_node_set_state(&hp, ma_node_state_stopped));
        if (i == 2) OK(ma_node_set_state(&hp, ma_node_state_started));
        if (i == 3) OK(ma_node_set_state(&dn, ma_node_state_stopped));
        if (i == 4) OK(ma_node_set_state(&dn, ma_node_state_started));
        rec_i((int64_t)ma_node_get_state(&hp)); rec_i((int64_t)ma_node_get_state(&dn));
        render(&g, &b, 1);
    }
    rec_i((int64_t)ma_node_get_time(&dn)); rec_i((int64_t)ma_node_get_time(&hp));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_volume(void) {
    static const float vd[] = { 1.0f, 0.5f, 0.25f, 0.0f, 2.0f, 0.7f, 1.0f };
    static const float vl[] = { 1.0f, 1.0f, 0.5f, 1.0f, -1.0f, 1.0f, 0.9f };
    ma_node_graph g; ma_waveform w; ma_data_source_node dn; ma_lpf_node lp; int i;
    graph_init(&g, 2, 0); wave(&w, 2, ma_waveform_type_sine, 0.5, 441.0); ds_node(&g, &dn, &w);
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 3000.0, 2); OK(ma_lpf_node_init(&g, &c, NULL, &lp)); }
    attach(&dn, 0, &lp, 0); attach(&lp, 0, endpoint(&g), 0);
    for (i = 0; i < NEL(B3); i++) {
        float a, b2;
        OK(ma_node_set_output_bus_volume(&dn, 0, vd[i])); OK(ma_node_set_output_bus_volume(&lp, 0, vl[i]));
        a = ma_node_get_output_bus_volume(&dn, 0); b2 = ma_node_get_output_bus_volume(&lp, 0);
        rec_f(&a, 1); rec_f(&b2, 1);
        render(&g, &B3[i], 1);
    }
    ma_node_graph_uninit(&g, NULL);
}

static void sc_upmix(void) {
    ma_node_graph g; ramp r2, r1; ma_data_source_node d2, d1; ma_node_base dn, up1, up2; ma_lpf_node lp;
    graph_init(&g, 2, 0);
    ramp_init(&r2, 2, 7, INF_LEN); ds_node(&g, &d2, &r2);
    ramp_init(&r1, 1, 6, INF_LEN); ds_node(&g, &d1, &r1);
    down_init(&g, &dn); up_init(&g, &up1); up_init(&g, &up2);
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 2000.0, 2); OK(ma_lpf_node_init(&g, &c, NULL, &lp)); }
    /* A mono source cannot feed the stereo endpoint: miniaudio has no channel conversion between buses. */
    rec_i((int64_t)ma_node_attach_output_bus(&d1, 0, endpoint(&g), 0));
    rec_i((int64_t)ma_node_attach_output_bus(&d2, 0, &up1, 0));
    attach(&d2, 0, &dn, 0); attach(&dn, 0, &up1, 0); attach(&up1, 0, endpoint(&g), 0);
    attach(&d1, 0, &up2, 0); attach(&up2, 0, &lp, 0); attach(&lp, 0, endpoint(&g), 0);
    rec_i((int64_t)ma_node_get_input_channels(&dn, 0)); rec_i((int64_t)ma_node_get_output_channels(&dn, 0));
    rec_i((int64_t)ma_node_get_input_channels(&up1, 0)); rec_i((int64_t)ma_node_get_output_channels(&up1, 0));
    rec_i((int64_t)ma_node_get_input_channels(&up1, 1)); rec_i((int64_t)ma_node_get_output_channels(&up1, 1));
    render(&g, B1, NEL(B1));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_detach(void) {
    ma_node_graph g; ramp ra; ma_waveform wb; ma_data_source_node A, B; ma_lpf_node lp; int k = 0;
    graph_init(&g, 2, 0);
    ramp_init(&ra, 2, 8, INF_LEN); ds_node(&g, &A, &ra);
    wave(&wb, 2, ma_waveform_type_square, 0.3, 330.0); ds_node(&g, &B, &wb);
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 1500.0, 2); OK(ma_lpf_node_init(&g, &c, NULL, &lp)); }
    attach(&A, 0, endpoint(&g), 0); attach(&B, 0, endpoint(&g), 0); attach(&lp, 0, endpoint(&g), 0);
    render(&g, &B4[k++], 1);
    OK(ma_node_detach_output_bus(&B, 0));
    render(&g, &B4[k++], 1);
    attach(&B, 0, &lp, 0);
    render(&g, &B4[k++], 1);
    attach(&B, 0, endpoint(&g), 0);
    render(&g, &B4[k++], 1);
    OK(ma_node_detach_all_output_buses(&A));
    render(&g, &B4[k++], 1);
    OK(ma_node_detach_output_bus(&lp, 0));
    render(&g, &B4[k++], 1);
    rec_i((int64_t)ma_node_get_time(&A)); rec_i((int64_t)ma_node_get_time(&B)); rec_i((int64_t)ma_node_get_time(&lp));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_multibus(int ps) {
    ma_node_graph g; ramp rm, rs; ma_data_source_node dm, ds; ma_splitter_node sp; ma_node_base X, up;
    ma_uint32 inch[2] = { 1, 2 }, outch[2] = { 2, 1 };
    graph_init(&g, 2, ps);
    ramp_init(&rm, 1, 9, INF_LEN); ds_node(&g, &dm, &rm);
    ramp_init(&rs, 2, 10, INF_LEN); ds_node(&g, &ds, &rs);
    { ma_splitter_node_config c = ma_splitter_node_config_init(2); c.outputBusCount = 3; OK(ma_splitter_node_init(&g, &c, NULL, &sp)); }
    custom_init(&g, &X, &x_vt, inch, outch); up_init(&g, &up);
    attach(&dm, 0, &X, 0);
    attach(&ds, 0, &sp, 0);
    attach(&sp, 0, &X, 1);
    attach(&sp, 1, endpoint(&g), 0);
    attach(&X, 0, endpoint(&g), 0);
    attach(&X, 1, &up, 0); attach(&up, 0, endpoint(&g), 0);
    rec_i((int64_t)ma_node_get_input_bus_count(&X)); rec_i((int64_t)ma_node_get_output_bus_count(&X));
    rec_i((int64_t)ma_node_get_output_bus_count(&sp));
    render(&g, B1, NEL(B1));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_rates(int ps) {
    ma_node_graph g; ramp r; ma_data_source_node dn; rate_node rn; ma_uint32 ch = 2;
    graph_init(&g, 2, ps);
    ramp_init(&r, 2, 11, INF_LEN); ds_node(&g, &dn, &r);
    memset(&rn, 0, sizeof(rn)); custom_init(&g, &rn, &rate_vt, &ch, &ch);
    attach(&dn, 0, &rn, 0); attach(&rn, 0, endpoint(&g), 0);
    render(&g, B1, NEL(B1));
    rec_i((int64_t)ma_node_get_time(&dn)); rec_i((int64_t)ma_node_get_time(&rn));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_nullinput(void) {
    static const int sz[] = { 500, 500, 600, 1, 800, 1000 };
    ma_node_graph g; ramp r; ma_data_source_node dn; nullin_node nn; ma_uint32 ch = 2; int i;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 12, INF_LEN); ds_node(&g, &dn, &r);
    memset(&nn, 0, sizeof(nn)); custom_init(&g, &nn, &nullin_vt, &ch, &ch);
    attach(&nn, 0, endpoint(&g), 0);
    for (i = 0; i < NEL(sz); i++) {
        if (i == 3) attach(&dn, 0, &nn, 0);
        render(&g, &sz[i], 1);
    }
    rec_i((int64_t)nn.ctr);
    ma_node_graph_uninit(&g, NULL);
}

static void sc_silent(int ba) {
    ma_node_graph g; ramp ra; ma_data_source_node A; silent_node S; ma_uint32 ch = 2;
    graph_init(&g, 2, 0);
    ramp_init(&ra, 2, 13, INF_LEN); ds_node(&g, &A, &ra);
    memset(&S, 0, sizeof(S)); S.salt = 14; custom_init(&g, &S, &silent_vt, NULL, &ch);
    if (!ba) { attach(&A, 0, endpoint(&g), 0); attach(&S, 0, endpoint(&g), 0); }
    else     { attach(&S, 0, endpoint(&g), 0); attach(&A, 0, endpoint(&g), 0); }
    render(&g, B4, NEL(B4));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_eos(int looping) {
    ma_node_graph g; ramp r; ma_data_source_node dn;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 15, looping ? 1000 : 1234); ds_node(&g, &dn, &r);
    if (looping) { OK(ma_data_source_node_set_looping(&dn, MA_TRUE)); rec_i((int64_t)ma_data_source_node_is_looping(&dn)); }
    attach(&dn, 0, endpoint(&g), 0);
    render(&g, B1, NEL(B1));
    ma_node_graph_uninit(&g, NULL);
}

/* A pre-mix stack too small for one buffer: the second attachment cannot be mixed and is dropped. */
static void sc_stack_full(void) {
    ma_node_graph g; ramp ra, rb; ma_data_source_node A, B;
    ma_node_graph_config c = ma_node_graph_config_init(2);
    c.preMixStackSizeInBytes = 64;
    OK(ma_node_graph_init(&c, NULL, &g));
    ramp_init(&ra, 2, 20, INF_LEN); ds_node(&g, &A, &ra);
    ramp_init(&rb, 2, 21, INF_LEN); ds_node(&g, &B, &rb);
    attach(&A, 0, endpoint(&g), 0); attach(&B, 0, endpoint(&g), 0);
    render(&g, B4, NEL(B4));
    rec_i((int64_t)ma_node_get_time(&A)); rec_i((int64_t)ma_node_get_time(&B));
    ma_node_graph_uninit(&g, NULL);
}

/* The delay's input is detached for the middle of the run: with continuous processing the echo tail keeps playing. */
static void sc_delay_detach(void) {
    static const int s1[] = { 600 }, s2[] = { 1500 }, s3[] = { 600 };
    ma_node_graph g; ramp r; ma_data_source_node dn; ma_delay_node dl;
    graph_init(&g, 2, 0);
    ramp_init(&r, 2, 22, INF_LEN); ds_node(&g, &dn, &r);
    { ma_delay_node_config c = ma_delay_node_config_init(2, SR, 500, 0.7f); OK(ma_delay_node_init(&g, &c, NULL, &dl)); }
    attach(&dn, 0, &dl, 0); attach(&dl, 0, endpoint(&g), 0);
    render(&g, s1, 1);
    OK(ma_node_detach_output_bus(&dn, 0));
    render(&g, s2, 1);
    attach(&dn, 0, &dl, 0);
    render(&g, s3, 1);
    rec_i((int64_t)ma_node_get_time(&dn)); rec_i((int64_t)ma_node_get_time(&dl));
    ma_node_graph_uninit(&g, NULL);
}

static void sc_nested(void) {
    ma_node_graph outer, inner; ramp r; ma_data_source_node dn; ma_lpf_node lp; ma_waveform sq; ma_data_source_node sqn;
    graph_init(&inner, 2, 0); graph_init(&outer, 2, 0);
    ramp_init(&r, 2, 16, INF_LEN); ds_node(&inner, &dn, &r);
    { ma_lpf_node_config c = ma_lpf_node_config_init(2, SR, 1500.0, 2); OK(ma_lpf_node_init(&inner, &c, NULL, &lp)); }
    attach(&dn, 0, &lp, 0); attach(&lp, 0, endpoint(&inner), 0);
    wave(&sq, 2, ma_waveform_type_square, 0.25, 220.0); ds_node(&outer, &sqn, &sq);
    attach(&inner.base, 0, endpoint(&outer), 0);
    attach(&sqn, 0, endpoint(&outer), 0);
    render(&outer, B1, NEL(B1));
    rec_i((int64_t)ma_node_graph_get_time(&inner));
    ma_node_graph_uninit(&outer, NULL); ma_node_graph_uninit(&inner, NULL);
}

static void sc_errors(void) {
    ma_node_graph g, g0; ma_lpf_node lp; ma_hpf_node hp; ma_data_source_node d1, d16; ramp r1; ma_waveform ws; ma_node_base n;
    ma_node_vtable vt; ma_node_config c; ma_uint32 one = 1, two = 2, three[3] = { 1, 1, 1 };
    graph_init(&g, 2, 0);
    { ma_lpf_node_config cc = ma_lpf_node_config_init(2, SR, 800.0, 2); OK(ma_lpf_node_init(&g, &cc, NULL, &lp)); }
    { ma_hpf_node_config cc = ma_hpf_node_config_init(2, SR, 800.0, 2); OK(ma_hpf_node_init(&g, &cc, NULL, &hp)); }
    ramp_init(&r1, 1, 1, INF_LEN); ds_node(&g, &d1, &r1);
    rec_i((int64_t)ma_node_attach_output_bus(&lp, 0, &lp, 0));          /*  0: self */
    rec_i((int64_t)ma_node_attach_output_bus(&lp, 5, &hp, 0));          /*  1: bad output bus */
    rec_i((int64_t)ma_node_attach_output_bus(&lp, 0, &hp, 5));          /*  2: bad input bus */
    rec_i((int64_t)ma_node_attach_output_bus(&d1, 0, endpoint(&g), 0)); /*  3: channel mismatch */
    rec_i((int64_t)ma_node_detach_output_bus(&lp, 3));                  /*  4: detach bad bus */
    rec_i((int64_t)ma_node_set_output_bus_volume(&lp, 3, 1.0f));        /*  5: volume bad bus */
    rec_i((int64_t)ma_node_attach_output_bus(&lp, 0, &hp, 0));          /*  6: fine */
    rec_i((int64_t)ma_node_detach_output_bus(&lp, 0));                  /*  7: fine */
    rec_i((int64_t)ma_node_detach_output_bus(&lp, 0));                  /*  8: detach when not attached is fine */
    vt = up_vt; vt.outputBusCount = 1;
    c = ma_node_config_init(); c.vtable = &vt; c.pInputChannels = &one; c.pOutputChannels = &two; c.outputBusCount = 2;
    rec_i((int64_t)ma_node_init(&g, &c, NULL, &n));                     /*  9: conflicting bus count */
    c = ma_node_config_init(); c.vtable = &vt; c.pInputChannels = &one; c.pOutputChannels = NULL;
    rec_i((int64_t)ma_node_init(&g, &c, NULL, &n));                     /* 10: missing output channels */
    vt = up_vt; vt.flags = MA_NODE_FLAG_PASSTHROUGH;
    c = ma_node_config_init(); c.vtable = &vt; c.pInputChannels = &one; c.pOutputChannels = &two;
    rec_i((int64_t)ma_node_init(&g, &c, NULL, &n));                     /* 11: passthrough with different channels */
    vt = up_vt; vt.flags = MA_NODE_FLAG_PASSTHROUGH; vt.inputBusCount = 2;
    c = ma_node_config_init(); c.vtable = &vt; c.pInputChannels = three; c.pOutputChannels = &one;
    rec_i((int64_t)ma_node_init(&g, &c, NULL, &n));                     /* 12: passthrough with two inputs */
    wave(&ws, 1, ma_waveform_type_sine, 0.5, 100.0); ws.config.format = ma_format_s16;
    { ma_data_source_node_config cc = ma_data_source_node_config_init(&ws); rec_i((int64_t)ma_data_source_node_init(&g, &cc, NULL, &d16)); } /* 13: not f32 */
    { ma_splitter_node_config cc = ma_splitter_node_config_init(2); ma_splitter_node sp; cc.outputBusCount = 255; rec_i((int64_t)ma_splitter_node_init(&g, &cc, NULL, &sp)); } /* 14 */
    { ma_node_graph_config gc = ma_node_graph_config_init(0); rec_i((int64_t)ma_node_graph_init(&gc, NULL, &g0)); } /* 15: zero channels */
    { ma_lpf_node_config cc = ma_lpf_node_config_init(2, SR, 800.0, 2); ma_lpf_node l2; cc.lpf.format = ma_format_s16; rec_i((int64_t)ma_lpf_node_init(&g, &cc, NULL, &l2)); } /* 16: not f32 */
    rec_i((int64_t)ma_node_get_output_channels(&lp, 9)); rec_i((int64_t)ma_node_get_input_channels(&lp, 1)); /* 17, 18: 0 */
    ma_node_graph_uninit(&g, NULL);
}

int main(int argc, char** argv) {
    const char* s; char path[512]; FILE* f;
    if (argc < 3) return 2;
    s = argv[1];
    if      (!strcmp(s, "basic_ps0"))      sc_basic(0);
    else if (!strcmp(s, "basic_ps128"))    sc_basic(128);
    else if (!strcmp(s, "basic_ps480"))    sc_basic(480);
    else if (!strcmp(s, "basic_ps512"))    sc_basic(512);
    else if (!strcmp(s, "fan_ps0"))        sc_fan(0);
    else if (!strcmp(s, "fan_ps256"))      sc_fan(256);
    else if (!strcmp(s, "chain_ps0"))      sc_chain(0);
    else if (!strcmp(s, "chain_ps100"))    sc_chain(100);
    else if (!strcmp(s, "delay_tail"))     sc_delay_tail();
    else if (!strcmp(s, "start_stop_ps0")) sc_start_stop(0);
    else if (!strcmp(s, "start_stop_ps64")) sc_start_stop(64);
    else if (!strcmp(s, "start_stop2"))    sc_start_stop2();
    else if (!strcmp(s, "time_jump"))      sc_time_jump();
    else if (!strcmp(s, "state"))          sc_state();
    else if (!strcmp(s, "volume"))         sc_volume();
    else if (!strcmp(s, "upmix"))          sc_upmix();
    else if (!strcmp(s, "detach"))         sc_detach();
    else if (!strcmp(s, "multibus_ps0"))   sc_multibus(0);
    else if (!strcmp(s, "multibus_ps100")) sc_multibus(100);
    else if (!strcmp(s, "rates_ps0"))      sc_rates(0);
    else if (!strcmp(s, "rates_ps300"))    sc_rates(300);
    else if (!strcmp(s, "nullinput"))      sc_nullinput();
    else if (!strcmp(s, "silent_ab"))      sc_silent(0);
    else if (!strcmp(s, "silent_ba"))      sc_silent(1);
    else if (!strcmp(s, "eos"))            sc_eos(0);
    else if (!strcmp(s, "loop"))           sc_eos(1);
    else if (!strcmp(s, "nested"))         sc_nested();
    else if (!strcmp(s, "delay_detach"))   sc_delay_detach();
    else if (!strcmp(s, "stack_full"))     sc_stack_full();
    else if (!strcmp(s, "errors"))         sc_errors();
    else { fprintf(stderr, "unknown scenario %s\n", s); return 2; }
    sprintf(path, "%s.f32", argv[2]); f = fopen(path, "wb"); fwrite(g_f, sizeof(float), g_nf, f); fclose(f);
    sprintf(path, "%s.i64", argv[2]); f = fopen(path, "wb"); fwrite(g_i, sizeof(int64_t), (size_t)g_ni, f); fclose(f);
    printf("%s: %u floats, %d ints\n", s, (unsigned)g_nf, g_ni);
    return 0;
}
