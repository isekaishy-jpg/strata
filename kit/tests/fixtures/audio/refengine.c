/* refengine <script.txt> <outprefix>
   Runs one engine scenario with the real miniaudio 0.11.26 (MSVC build, see gen_engine.py) and writes
   <outprefix>.f32 (every sample the engine rendered, little-endian float32) and <outprefix>.i64 (the
   integers the scenario recorded: frames read, engine time, query results; floats as their 32-bit
   pattern). tests/audio_engine.str reads the same script with a small interpreter that drives the Strata
   port, and compares both files bit for bit.

   The script is line oriented: `#` starts a comment; the first word is the command. Words after it are
   either `key=value` (integers, decimal) or positional. A floating point value is written as the hex
   pattern of its 32 bits (`0x3f000000` is 0.5), so no text conversion can differ between the two
   programs. Commands (ID is a small number naming a sound or a group, shared namespace):

     engine ch= rate= period= listeners= gainfr= gainms= vsmooth= mono=
     group ID parent= flags= smooth=
     sound ID file=<path> flags= group= seek= rb= re= lb= le= loop= smooth= chout=
     buf ID ch= frames= salt= rate= flags= group= rb= re= lb= le= loop= smooth= chout=
     wave ID type= ch= rate= amp_m= freq_m= flags= group= smooth=
     copy ID from= flags= group=
     play <path> group=
     waitload ID | waitplay
     <op> ID args...        sound operations (see run_op)
     e<op> args...          engine operations
     q <what> ID...         record a query
     render N N N ...       render blocks (15 ms pause before each, so job threads settle)

   Built with:  cl /nologo /O1 /fp:precise /DMA_NO_SSE2 /I<dir of miniaudio.h> /Fe:refengine.exe refengine.c
   /DMA_NO_SSE2 makes ma_vec3f_normalize use 1/sqrt, as the Strata port does (the default build uses the
   rsqrtss estimate, about 4e-4 off). MA_ASSERT is silenced, as in refgraph.c, and every render buffer has
   a lot of slack after it, so a harness mistake cannot hide behind a crash. */
#define MA_ASSERT(c) ((void)0)
#define MA_RESOURCE_MANAGER_PAGE_SIZE_IN_MILLISECONDS 100
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#include <stdint.h>
#include "miniaudio.h"
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAXTOK 16
#define MAXOBJ 64

static float*   g_f; static size_t g_nf, g_capf;
static int64_t* g_i; static size_t g_ni, g_capi;
static void rec_i(int64_t v) {
    if (g_ni + 1 > g_capi) { g_capi = (g_ni + 1) * 2 + 1024; g_i = (int64_t*)realloc(g_i, g_capi * sizeof(int64_t)); }
    g_i[g_ni++] = v;
}
static void rec_f(const float* p, size_t n) {
    if (g_nf + n > g_capf) { g_capf = (g_nf + n) * 2 + 1024; g_f = (float*)realloc(g_f, g_capf * sizeof(float)); }
    memcpy(g_f + g_nf, p, n * sizeof(float)); g_nf += n;
}
static void rec_fb(float f) { uint32_t u; memcpy(&u, &f, 4); rec_i((int64_t)u); }
static void rec_r(ma_result r) { rec_i(r == MA_SUCCESS ? 0 : -1); }

typedef struct {
    int used, isgroup, hasds, endcount;
    ma_sound s;
    ma_waveform wave;
    ma_audio_buffer buf;
    float* bufdata;
} Obj;

static Obj g_obj[MAXOBJ];
static ma_engine g_eng;
static int g_engine_ready;

static float fbits(const char* t) { uint32_t u = (uint32_t)strtoul(t, 0, 16); float f; memcpy(&f, &u, 4); return f; }

static int ntok; static char* tok[MAXTOK];

static long long kv(const char* key, long long def) {
    int i; size_t n = strlen(key);
    for (i = 1; i < ntok; i++) if (!strncmp(tok[i], key, n) && tok[i][n] == '=') return _strtoi64(tok[i] + n + 1, 0, 10);
    return def;
}
static const char* kvs(const char* key) {
    int i; size_t n = strlen(key);
    for (i = 1; i < ntok; i++) if (!strncmp(tok[i], key, n) && tok[i][n] == '=') return tok[i] + n + 1;
    return 0;
}
static ma_uint64 u64(long long v) { return (ma_uint64)v; }

static void endcb(void* user, ma_sound* s) { (void)s; ((Obj*)user)->endcount++; }

static ma_sound_group* grp(long long id) { return id < 0 ? NULL : &g_obj[id].s; }

#define OK(x) do { ma_result _r = (x); if (_r != MA_SUCCESS) { fprintf(stderr, "FAIL %s -> %d\n", #x, (int)_r); exit(3); } } while (0)

static void finish_sound(Obj* o, ma_sound* s)
{
    (void)s;
    o->used = 1;
}

static void make_buf(Obj* o, long long frames, long long ch, long long salt, long long rate)
{
    long long n, c; ma_audio_buffer_config bc;
    o->bufdata = (float*)malloc((size_t)(frames * ch * sizeof(float)));
    for (n = 0; n < frames; n++) for (c = 0; c < ch; c++) {
        long long v = (n * 7 + c * 131 + salt * 29) % 211 - 105;
        o->bufdata[n * ch + c] = (float)v / 128.0f;
    }
    bc = ma_audio_buffer_config_init(ma_format_f32, (ma_uint32)ch, (ma_uint64)frames, o->bufdata, NULL);
    bc.sampleRate = (ma_uint32)rate;
    OK(ma_audio_buffer_init(&bc, &o->buf));
}

/* Config fields shared by every kind of sound. */
static void common_cfg(ma_sound_config* c, Obj* o)
{
    c->flags = (ma_uint32)kv("flags", 0);
    c->pInitialAttachment = grp(kv("group", -1));
    c->volumeSmoothTimeInPCMFrames = (ma_uint32)kv("smooth", 0);
    c->initialSeekPointInPCMFrames = u64(kv("seek", 0));
    c->rangeBegInPCMFrames = u64(kv("rb", 0));
    c->rangeEndInPCMFrames = u64(kv("re", -1));
    c->loopPointBegInPCMFrames = u64(kv("lb", 0));
    c->loopPointEndInPCMFrames = u64(kv("le", -1));
    c->isLooping = kv("loop", 0) != 0;
    c->channelsOut = (ma_uint32)kv("chout", 0);
    c->endCallback = endcb;
    c->pEndCallbackUserData = o;
}

static float fl(int i) { return fbits(tok[i]); }

static void run_op(const char* op)
{
    long long id = ntok > 1 ? atoll(tok[1]) : 0;
    ma_sound* s = &g_obj[id < 0 ? 0 : id].s;
    if (!strcmp(op, "start"))             { rec_r(ma_sound_start(s)); }
    else if (!strcmp(op, "stop"))         { rec_r(ma_sound_stop(s)); }
    else if (!strcmp(op, "stopfade"))     { rec_r(ma_sound_stop_with_fade_in_pcm_frames(s, u64(atoll(tok[2])))); }
    else if (!strcmp(op, "stopfade_ms"))  { rec_r(ma_sound_stop_with_fade_in_milliseconds(s, u64(atoll(tok[2])))); }
    else if (!strcmp(op, "reset_start"))  ma_sound_reset_start_time(s);
    else if (!strcmp(op, "reset_stop"))   ma_sound_reset_stop_time(s);
    else if (!strcmp(op, "reset_fade"))   ma_sound_reset_fade(s);
    else if (!strcmp(op, "reset_stopfade")) ma_sound_reset_stop_time_and_fade(s);
    else if (!strcmp(op, "vol"))          ma_sound_set_volume(s, fl(2));
    else if (!strcmp(op, "pan"))          ma_sound_set_pan(s, fl(2));
    else if (!strcmp(op, "panmode"))      ma_sound_set_pan_mode(s, (ma_pan_mode)atoi(tok[2]));
    else if (!strcmp(op, "pitch"))        ma_sound_set_pitch(s, fl(2));
    else if (!strcmp(op, "spat"))         ma_sound_set_spatialization_enabled(s, (ma_bool32)atoi(tok[2]));
    else if (!strcmp(op, "pin"))          ma_sound_set_pinned_listener_index(s, (ma_uint32)atoi(tok[2]));
    else if (!strcmp(op, "pos"))          ma_sound_set_position(s, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "dir"))          ma_sound_set_direction(s, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "vel"))          ma_sound_set_velocity(s, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "atten"))        ma_sound_set_attenuation_model(s, (ma_attenuation_model)atoi(tok[2]));
    else if (!strcmp(op, "positioning"))  ma_sound_set_positioning(s, (ma_positioning)atoi(tok[2]));
    else if (!strcmp(op, "rolloff"))      ma_sound_set_rolloff(s, fl(2));
    else if (!strcmp(op, "mingain"))      ma_sound_set_min_gain(s, fl(2));
    else if (!strcmp(op, "maxgain"))      ma_sound_set_max_gain(s, fl(2));
    else if (!strcmp(op, "mindist"))      ma_sound_set_min_distance(s, fl(2));
    else if (!strcmp(op, "maxdist"))      ma_sound_set_max_distance(s, fl(2));
    else if (!strcmp(op, "cone"))         ma_sound_set_cone(s, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "doppler"))      ma_sound_set_doppler_factor(s, fl(2));
    else if (!strcmp(op, "dirfac"))       ma_sound_set_directional_attenuation_factor(s, fl(2));
    else if (!strcmp(op, "fade"))         ma_sound_set_fade_in_pcm_frames(s, fl(2), fl(3), u64(atoll(tok[4])));
    else if (!strcmp(op, "fade_ms"))      ma_sound_set_fade_in_milliseconds(s, fl(2), fl(3), u64(atoll(tok[4])));
    else if (!strcmp(op, "fadestart"))    ma_sound_set_fade_start_in_pcm_frames(s, fl(2), fl(3), u64(atoll(tok[4])), u64(atoll(tok[5])));
    else if (!strcmp(op, "fadestart_ms")) ma_sound_set_fade_start_in_milliseconds(s, fl(2), fl(3), u64(atoll(tok[4])), u64(atoll(tok[5])));
    else if (!strcmp(op, "starttime"))    ma_sound_set_start_time_in_pcm_frames(s, u64(atoll(tok[2])));
    else if (!strcmp(op, "starttime_ms")) ma_sound_set_start_time_in_milliseconds(s, u64(atoll(tok[2])));
    else if (!strcmp(op, "stoptime"))     ma_sound_set_stop_time_in_pcm_frames(s, u64(atoll(tok[2])));
    else if (!strcmp(op, "stoptime_ms"))  ma_sound_set_stop_time_in_milliseconds(s, u64(atoll(tok[2])));
    else if (!strcmp(op, "stopfadetime")) ma_sound_set_stop_time_with_fade_in_pcm_frames(s, u64(atoll(tok[2])), u64(atoll(tok[3])));
    else if (!strcmp(op, "stopfadetime_ms")) ma_sound_set_stop_time_with_fade_in_milliseconds(s, u64(atoll(tok[2])), u64(atoll(tok[3])));
    else if (!strcmp(op, "loop"))         ma_sound_set_looping(s, (ma_bool32)atoi(tok[2]));
    else if (!strcmp(op, "seek"))         { rec_r(ma_sound_seek_to_pcm_frame(s, u64(atoll(tok[2])))); }
    else if (!strcmp(op, "seeksec"))      { rec_r(ma_sound_seek_to_second(s, fl(2))); }
    else if (!strcmp(op, "uninit"))       { ma_sound_uninit(s); g_obj[id].used = 0; }
    else { fprintf(stderr, "unknown op %s\n", op); exit(4); }
}

static void run_eop(const char* op)
{
    int li = ntok > 1 ? atoi(tok[1]) : 0;
    if (!strcmp(op, "evol"))              { rec_r(ma_engine_set_volume(&g_eng, fl(1))); }
    else if (!strcmp(op, "egain"))        { rec_r(ma_engine_set_gain_db(&g_eng, fl(1))); }
    else if (!strcmp(op, "etime"))        { rec_r(ma_engine_set_time_in_pcm_frames(&g_eng, u64(atoll(tok[1])))); }
    else if (!strcmp(op, "etime_ms"))     { rec_r(ma_engine_set_time_in_milliseconds(&g_eng, u64(atoll(tok[1])))); }
    else if (!strcmp(op, "lpos"))         ma_engine_listener_set_position(&g_eng, li, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "ldir"))         ma_engine_listener_set_direction(&g_eng, li, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "lvel"))         ma_engine_listener_set_velocity(&g_eng, li, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "lcone"))        ma_engine_listener_set_cone(&g_eng, li, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "lup"))          ma_engine_listener_set_world_up(&g_eng, li, fl(2), fl(3), fl(4));
    else if (!strcmp(op, "lenable"))      ma_engine_listener_set_enabled(&g_eng, li, (ma_bool32)atoi(tok[2]));
    else { fprintf(stderr, "unknown engine op %s\n", op); exit(4); }
}

static void rec_v(ma_vec3f v) { rec_fb(v.x); rec_fb(v.y); rec_fb(v.z); }

static void run_query(void)
{
    const char* w = tok[1];
    long long id = ntok > 2 ? atoll(tok[2]) : 0;
    ma_sound* s = &g_obj[id < 0 ? 0 : id].s;
    ma_uint64 u; float f; ma_result r; ma_format fmt; ma_uint32 ch, rate;
    float a, b, c;
    if (!strcmp(w, "playing"))            rec_i(ma_sound_is_playing(s));
    else if (!strcmp(w, "atend"))         rec_i(ma_sound_at_end(s));
    else if (!strcmp(w, "stime"))         rec_i((int64_t)ma_sound_get_time_in_pcm_frames(s));
    else if (!strcmp(w, "stime_ms"))      rec_i((int64_t)ma_sound_get_time_in_milliseconds(s));
    else if (!strcmp(w, "cursor"))        { u = 0; r = ma_sound_get_cursor_in_pcm_frames(s, &u); rec_r(r); rec_i((int64_t)u); }
    else if (!strcmp(w, "length"))        { u = 0; r = ma_sound_get_length_in_pcm_frames(s, &u); rec_r(r); rec_i((int64_t)u); }
    else if (!strcmp(w, "cursor_s"))      { f = 0; r = ma_sound_get_cursor_in_seconds(s, &f); rec_r(r); rec_fb(f); }
    else if (!strcmp(w, "length_s"))      { f = 0; r = ma_sound_get_length_in_seconds(s, &f); rec_r(r); rec_fb(f); }
    else if (!strcmp(w, "format"))        { fmt = ma_format_unknown; ch = 0; rate = 0; r = ma_sound_get_data_format(s, &fmt, &ch, &rate, NULL, 0); rec_r(r); rec_i(fmt); rec_i(ch); rec_i(rate); }
    else if (!strcmp(w, "loop"))          rec_i(ma_sound_is_looping(s));
    else if (!strcmp(w, "vol"))           rec_fb(ma_sound_get_volume(s));
    else if (!strcmp(w, "pan"))           rec_fb(ma_sound_get_pan(s));
    else if (!strcmp(w, "panmode"))       rec_i(ma_sound_get_pan_mode(s));
    else if (!strcmp(w, "pitch"))         rec_fb(ma_sound_get_pitch(s));
    else if (!strcmp(w, "fadevol"))       rec_fb(ma_sound_get_current_fade_volume(s));
    else if (!strcmp(w, "spat"))          rec_i(ma_sound_is_spatialization_enabled(s));
    else if (!strcmp(w, "pinned"))        rec_i(ma_sound_get_pinned_listener_index(s));
    else if (!strcmp(w, "listener"))      rec_i(ma_sound_get_listener_index(s));
    else if (!strcmp(w, "dirlis"))        rec_v(ma_sound_get_direction_to_listener(s));
    else if (!strcmp(w, "pos"))           rec_v(ma_sound_get_position(s));
    else if (!strcmp(w, "dir"))           rec_v(ma_sound_get_direction(s));
    else if (!strcmp(w, "vel"))           rec_v(ma_sound_get_velocity(s));
    else if (!strcmp(w, "atten"))         rec_i(ma_sound_get_attenuation_model(s));
    else if (!strcmp(w, "positioning"))   rec_i(ma_sound_get_positioning(s));
    else if (!strcmp(w, "rolloff"))       rec_fb(ma_sound_get_rolloff(s));
    else if (!strcmp(w, "mingain"))       rec_fb(ma_sound_get_min_gain(s));
    else if (!strcmp(w, "maxgain"))       rec_fb(ma_sound_get_max_gain(s));
    else if (!strcmp(w, "mindist"))       rec_fb(ma_sound_get_min_distance(s));
    else if (!strcmp(w, "maxdist"))       rec_fb(ma_sound_get_max_distance(s));
    else if (!strcmp(w, "cone"))          { ma_sound_get_cone(s, &a, &b, &c); rec_fb(a); rec_fb(b); rec_fb(c); }
    else if (!strcmp(w, "doppler"))       rec_fb(ma_sound_get_doppler_factor(s));
    else if (!strcmp(w, "dirfac"))        rec_fb(ma_sound_get_directional_attenuation_factor(s));
    else if (!strcmp(w, "endcount"))      rec_i(g_obj[id].endcount);
    else if (!strcmp(w, "etime"))         rec_i((int64_t)ma_engine_get_time_in_pcm_frames(&g_eng));
    else if (!strcmp(w, "etime_ms"))      rec_i((int64_t)ma_engine_get_time_in_milliseconds(&g_eng));
    else if (!strcmp(w, "evol"))          rec_fb(ma_engine_get_volume(&g_eng));
    else if (!strcmp(w, "egain"))         rec_fb(ma_engine_get_gain_db(&g_eng));
    else if (!strcmp(w, "echannels"))     rec_i(ma_engine_get_channels(&g_eng));
    else if (!strcmp(w, "erate"))         rec_i(ma_engine_get_sample_rate(&g_eng));
    else if (!strcmp(w, "lcount"))        rec_i(ma_engine_get_listener_count(&g_eng));
    else if (!strcmp(w, "lpos"))          rec_v(ma_engine_listener_get_position(&g_eng, (ma_uint32)id));
    else if (!strcmp(w, "ldir"))          rec_v(ma_engine_listener_get_direction(&g_eng, (ma_uint32)id));
    else if (!strcmp(w, "lvel"))          rec_v(ma_engine_listener_get_velocity(&g_eng, (ma_uint32)id));
    else if (!strcmp(w, "lup"))           rec_v(ma_engine_listener_get_world_up(&g_eng, (ma_uint32)id));
    else if (!strcmp(w, "lcone"))         { ma_engine_listener_get_cone(&g_eng, (ma_uint32)id, &a, &b, &c); rec_fb(a); rec_fb(b); rec_fb(c); }
    else if (!strcmp(w, "lenabled"))      rec_i(ma_engine_listener_is_enabled(&g_eng, (ma_uint32)id));
    else if (!strcmp(w, "closest"))       rec_i(ma_engine_find_closest_listener(&g_eng, fbits(tok[2]), fbits(tok[3]), fbits(tok[4])));
    else if (!strcmp(w, "inlined"))       rec_i(g_eng.inlinedSoundCount);
    else { fprintf(stderr, "unknown query %s\n", w); exit(4); }
}

static void render_blocks(void)
{
    int i; ma_uint32 ch = ma_engine_get_channels(&g_eng);
    for (i = 1; i < ntok; i++) {
        size_t sz = (size_t)atoll(tok[i]), k, cap = sz * ch + 65536;
        float* buf = (float*)malloc(cap * sizeof(float));
        ma_uint64 rd = 0;
        Sleep(15);
        for (k = 0; k < cap; k++) buf[k] = 7.0f;   /* sentinel: shows any frame the engine forgot to write */
        OK(ma_engine_read_pcm_frames(&g_eng, buf, sz, &rd));
        rec_f(buf, sz * ch);
        rec_i((int64_t)rd);
        rec_i((int64_t)ma_engine_get_time_in_pcm_frames(&g_eng));
        free(buf);
    }
}

static void wait_result(ma_resource_manager_data_source* src)
{
    int spins = 0;
    while (ma_resource_manager_data_source_result(src) == MA_BUSY && spins++ < 5000) Sleep(1);
}

/* Engine operations: evol, egain, etime, etime_ms and the listener operations. */
static int is_eop(const char* c)
{
    if (c[0] == 'e' && strcmp(c, "engine") != 0) return 1;
    return !strcmp(c, "lpos") || !strcmp(c, "ldir") || !strcmp(c, "lvel") || !strcmp(c, "lcone") || !strcmp(c, "lup") || !strcmp(c, "lenable");
}

static void run_line(void)
{
    const char* cmd = tok[0];
    long long id = ntok > 1 ? atoll(tok[1]) : 0;
    if (!strcmp(cmd, "engine")) {
        ma_engine_config ec = ma_engine_config_init();
        ec.channels = (ma_uint32)kv("ch", 2);
        ec.sampleRate = (ma_uint32)kv("rate", 48000);
        ec.periodSizeInFrames = (ma_uint32)kv("period", 0);
        ec.listenerCount = (ma_uint32)kv("listeners", 1);
        ec.gainSmoothTimeInFrames = (ma_uint32)kv("gainfr", 0);
        ec.gainSmoothTimeInMilliseconds = (ma_uint32)kv("gainms", 0);
        ec.defaultVolumeSmoothTimeInPCMFrames = (ma_uint32)kv("vsmooth", 0);
        ec.monoExpansionMode = (ma_mono_expansion_mode)kv("mono", 0);
        OK(ma_engine_init(&ec, &g_eng));
        g_engine_ready = 1;
    }
    else if (!strcmp(cmd, "group")) {
        ma_sound_group_config gc = ma_sound_group_config_init_2(&g_eng);
        Obj* o = &g_obj[id];
        gc.flags = (ma_uint32)kv("flags", 0);
        gc.pInitialAttachment = grp(kv("parent", -1));
        gc.volumeSmoothTimeInPCMFrames = (ma_uint32)kv("smooth", 0);
        OK(ma_sound_group_init_ex(&g_eng, &gc, &o->s));
        o->isgroup = 1; o->used = 1;
    }
    else if (!strcmp(cmd, "sound")) {
        ma_sound_config c = ma_sound_config_init_2(&g_eng);
        Obj* o = &g_obj[id];
        c.pFilePath = kvs("file");
        common_cfg(&c, o);
        OK(ma_sound_init_ex(&g_eng, &c, &o->s));
        o->hasds = 1; finish_sound(o, &o->s);
    }
    else if (!strcmp(cmd, "buf")) {
        ma_sound_config c = ma_sound_config_init_2(&g_eng);
        Obj* o = &g_obj[id];
        make_buf(o, kv("frames", 1000), kv("ch", 2), kv("salt", 0), kv("rate", 48000));
        c.pDataSource = &o->buf;
        common_cfg(&c, o);
        OK(ma_sound_init_ex(&g_eng, &c, &o->s));
        o->hasds = 1; finish_sound(o, &o->s);
    }
    else if (!strcmp(cmd, "wave")) {
        ma_sound_config c = ma_sound_config_init_2(&g_eng);
        Obj* o = &g_obj[id];
        ma_waveform_config wc = ma_waveform_config_init(ma_format_f32, (ma_uint32)kv("ch", 2), (ma_uint32)kv("rate", 48000), (ma_waveform_type)kv("type", 1), (double)kv("amp_m", 500) / 1000.0, (double)kv("freq_m", 440000) / 1000.0);
        OK(ma_waveform_init(&wc, &o->wave));
        c.pDataSource = &o->wave;
        common_cfg(&c, o);
        OK(ma_sound_init_ex(&g_eng, &c, &o->s));
        o->hasds = 1; finish_sound(o, &o->s);
    }
    else if (!strcmp(cmd, "copy")) {
        Obj* o = &g_obj[id];
        OK(ma_sound_init_copy(&g_eng, &g_obj[kv("from", 0)].s, (ma_uint32)kv("flags", 0), grp(kv("group", -1)), &o->s));
        o->hasds = 1; o->used = 1;
    }
    else if (!strcmp(cmd, "play")) {
        rec_r(ma_engine_play_sound(&g_eng, tok[1], grp(kv("group", -1))));
    }
    else if (!strcmp(cmd, "waitload")) {
        wait_result(g_obj[id].s.pResourceManagerDataSource);
    }
    else if (!strcmp(cmd, "waitplay")) {
        if (g_eng.pInlinedSoundHead != NULL) wait_result(g_eng.pInlinedSoundHead->sound.pResourceManagerDataSource);
    }
    else if (!strcmp(cmd, "q")) run_query();
    else if (!strcmp(cmd, "render")) render_blocks();
    else if (is_eop(cmd)) run_eop(cmd);
    else run_op(cmd);
}

int main(int argc, char** argv)
{
    FILE* f; char* text; long n; char* p; char* line; char* ctx;
    FILE* o; char path[1024];
    if (argc < 3) return 2;
    f = fopen(argv[1], "rb");
    if (!f) { fprintf(stderr, "no script %s\n", argv[1]); return 2; }
    fseek(f, 0, SEEK_END); n = ftell(f); fseek(f, 0, SEEK_SET);
    text = (char*)malloc((size_t)n + 1); fread(text, 1, (size_t)n, f); text[n] = 0; fclose(f);
    for (line = strtok_s(text, "\n", &ctx); line; line = strtok_s(NULL, "\n", &ctx)) {
        char* t; char* c2; char* hash = strchr(line, '#');
        if (hash) *hash = 0;
        ntok = 0;
        for (t = strtok_s(line, " \t\r", &c2); t && ntok < MAXTOK; t = strtok_s(NULL, " \t\r", &c2)) tok[ntok++] = t;
        if (ntok == 0) continue;
        run_line();
    }
    /* Tear down: sounds first, then the engine. */
    {
        int i;
        for (i = 0; i < MAXOBJ; i++) if (g_obj[i].used) ma_sound_uninit(&g_obj[i].s);
        if (g_engine_ready) ma_engine_uninit(&g_eng);
    }
    sprintf(path, "%s.f32", argv[2]); o = fopen(path, "wb"); fwrite(g_f, sizeof(float), g_nf, o); fclose(o);
    sprintf(path, "%s.i64", argv[2]); o = fopen(path, "wb"); fwrite(g_i, sizeof(int64_t), g_ni, o); fclose(o);
    printf("%s: %llu floats, %llu ints\n", argv[2], (unsigned long long)g_nf, (unsigned long long)g_ni);
    (void)p;
    return 0;
}
