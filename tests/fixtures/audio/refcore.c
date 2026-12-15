/* refcore: drive the real miniaudio 0.11.26 (MSVC build) over deterministic inputs and dump
   what it does, for tests/audio_oracle.str. Written for gen_oracle.py, which documents the build
   commands and the file formats. Not a library: one file, a few modes.

   refcore <mode> <infile> <outfile>        modes: conv misc lcg ring src buf
   refcore fresh <infile> <in> <out> <dither> <count>   one dithered conversion as the FIRST call
                                            in the process (prints an FNV-1a hash of the output)

   Every file is a stream of records: int32 kind, a, b, c, d, nbytes, then nbytes of data padded
   to a multiple of 4. All integers are little endian. */
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_DEVICE_IO
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MA_NO_DECODING
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_NO_ENGINE
#include "miniaudio.h"  /* miniaudio 0.11.26, found through /I */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <malloc.h>
#include <stdint.h>

/* ------------------------------------------------------------------------- container I/O */

typedef struct { int32_t kind, a, b, c, d, n; uint8_t* p; } Rec;
typedef struct { Rec* r; int n; } Recs;

static FILE* g_out;

static void die(const char* m) { fprintf(stderr, "refcore: %s\n", m); exit(1); }

static Recs read_all(const char* path)
{
    Recs rs; FILE* f = fopen(path, "rb"); int cap = 64;
    if (!f) die("cannot open input");
    rs.r = (Rec*)malloc(sizeof(Rec) * cap); rs.n = 0;
    for (;;) {
        int32_t h[6]; Rec* r;
        if (fread(h, 4, 6, f) != 6) break;
        if (rs.n == cap) { cap *= 2; rs.r = (Rec*)realloc(rs.r, sizeof(Rec) * cap); }
        r = &rs.r[rs.n++];
        r->kind = h[0]; r->a = h[1]; r->b = h[2]; r->c = h[3]; r->d = h[4]; r->n = h[5];
        r->p = (uint8_t*)malloc((size_t)((h[5] + 3) & ~3) + 8);
        if (h[5] > 0 && fread(r->p, 1, (size_t)((h[5] + 3) & ~3), f) != (size_t)((h[5] + 3) & ~3)) die("short record");
    }
    fclose(f);
    return rs;
}

static void w32(int32_t v) { fwrite(&v, 4, 1, g_out); }

static void rec(int kind, int a, int b, int c, int d, const void* p, size_t n)
{
    static const uint8_t zero[4] = {0, 0, 0, 0};
    w32(kind); w32(a); w32(b); w32(c); w32(d); w32((int32_t)n);
    if (n) fwrite(p, 1, n, g_out);
    if (n & 3) fwrite(zero, 1, 4 - (n & 3), g_out);
}

static Rec* find(Recs* rs, int kind, int a)
{
    int i;
    for (i = 0; i < rs->n; i++) if (rs->r[i].kind == kind && rs->r[i].a == a) return &rs->r[i];
    die("input record missing");
    return NULL;
}

static uint32_t fnv(const void* p, size_t n)
{
    const uint8_t* b = (const uint8_t*)p; uint32_t h = 2166136261u; size_t i;
    for (i = 0; i < n; i++) { h ^= b[i]; h *= 16777619u; }
    return h;
}

static void* amalloc(size_t n) { void* p = _aligned_malloc(n + 64, 64); if (!p) die("oom"); memset(p, 0xA5, n + 64); return p; }

static void reseed(void) { ma_lcg_seed(&g_maLCG, 4321); }

/* ------------------------------------------------------------------------- lcg / util */

/* kind 40: LCG sequences. a = seed, b = which function, c = count. data = outputs (4 bytes each,
   or 8 for f64). Each sequence is taken from a fresh generator seeded with `a`. */
static void run_lcg(Recs* in)
{
    int i, w;
    for (i = 0; i < in->n; i++) {
        Rec* r = &in->r[i]; int n = r->c, k;
        if (r->kind != 40) continue;
        for (w = 0; w < 9; w++) {
            ma_lcg l; int32_t* o = (int32_t*)malloc(8 * (size_t)n + 8); size_t bytes = 4 * (size_t)n;
            ma_lcg_seed(&l, r->a);
            for (k = 0; k < n; k++) {
                switch (w) {
                    case 0: o[k] = ma_lcg_rand_s32(&l); break;
                    case 1: o[k] = (int32_t)ma_lcg_rand_u32(&l); break;
                    case 2: o[k] = (int32_t)ma_lcg_rand_s16(&l); break;
                    case 3: { float f = ma_lcg_rand_f32(&l); memcpy(&o[k], &f, 4); } break;
                    case 4: { double d = ma_lcg_rand_f64(&l); memcpy((uint8_t*)o + 8 * k, &d, 8); bytes = 8 * (size_t)n; } break;
                    case 5: { float f = ma_lcg_rand_range_f32(&l, -1.5f, 2.5f); memcpy(&o[k], &f, 4); } break;
                    case 6: o[k] = ma_lcg_rand_range_s32(&l, -128, 127); break;
                    case 7: o[k] = ma_lcg_rand_range_s32(&l, 0, 1); break;
                    case 8: o[k] = ma_lcg_rand_range_s32(&l, -0x800000, 0x7FFFFF); break;
                }
            }
            rec(41, r->a, w, n, 0, o, bytes);
            free(o);
        }
        /* a couple of odd ranges, one record each */
        {
            ma_lcg l; int32_t o[64];
            ma_lcg_seed(&l, r->a);
            for (k = 0; k < 64; k++) o[k] = ma_lcg_rand_range_s32(&l, -100000, 3);
            rec(41, r->a, 9, 64, 0, o, sizeof(o));
            ma_lcg_seed(&l, r->a);
            for (k = 0; k < 64; k++) o[k] = ma_lcg_rand_range_s32(&l, 5, 5);
            rec(41, r->a, 10, 64, 0, o, sizeof(o));
        }
    }
}


/* kind 45: a = a seed small enough that the first step never overflows. Output kind 46: 11 values of 8
   bytes, one step each from a fresh generator: s32, u32, s16, f32 bits, f64, range_f32(-1.5,2.5) bits,
   range_s32(-128,127), (0,1), (-8388608,8388607), (-100000,3), (5,5). */
static void run_lcg_steps(Recs* in)
{
    int i;
    for (i = 0; i < in->n; i++) {
        Rec* r = &in->r[i]; ma_lcg l; int64_t o[11]; float f; double d;
        if (r->kind != 45) continue;
        memset(o, 0, sizeof(o));
        ma_lcg_seed(&l, r->a); o[0] = ma_lcg_rand_s32(&l);
        ma_lcg_seed(&l, r->a); o[1] = ma_lcg_rand_u32(&l);
        ma_lcg_seed(&l, r->a); o[2] = ma_lcg_rand_s16(&l);
        ma_lcg_seed(&l, r->a); f = ma_lcg_rand_f32(&l); memcpy(&o[3], &f, 4);
        ma_lcg_seed(&l, r->a); d = ma_lcg_rand_f64(&l); memcpy(&o[4], &d, 8);
        ma_lcg_seed(&l, r->a); f = ma_lcg_rand_range_f32(&l, -1.5f, 2.5f); memcpy(&o[5], &f, 4);
        ma_lcg_seed(&l, r->a); o[6] = ma_lcg_rand_range_s32(&l, -128, 127);
        ma_lcg_seed(&l, r->a); o[7] = ma_lcg_rand_range_s32(&l, 0, 1);
        ma_lcg_seed(&l, r->a); o[8] = ma_lcg_rand_range_s32(&l, -8388608, 8388607);
        ma_lcg_seed(&l, r->a); o[9] = ma_lcg_rand_range_s32(&l, -100000, 3);
        ma_lcg_seed(&l, r->a); o[10] = ma_lcg_rand_range_s32(&l, 5, 5);
        rec(46, r->a, 0, 11, 0, o, sizeof(o));
    }
}

/* kind 42 (util): a = table entry. Output kind 43. */
static void run_util(void)
{
    int fmt, ch, x, al;
    int32_t v;
    /* ma_align */
    for (x = 0; x < 140; x += 7) for (al = 1; al <= 64; al *= 2) {
        int64_t r = (int64_t)ma_align((size_t)x, (size_t)al);
        rec(43, 0, x, al, 0, &r, 8);
    }
    /* bytes per sample / frame */
    for (fmt = 1; fmt <= 5; fmt++) for (ch = 1; ch <= 4; ch++) {
        int32_t o[2];
        o[0] = (int32_t)ma_get_bytes_per_sample((ma_format)fmt);
        o[1] = (int32_t)ma_get_bytes_per_frame((ma_format)fmt, (ma_uint32)ch);
        rec(43, 1, fmt, ch, 0, o, 8);
    }
    /* silence and copy and offset */
    for (fmt = 1; fmt <= 5; fmt++) for (ch = 1; ch <= 3; ch++) {
        int frames = 5; size_t bytes = (size_t)ma_get_bytes_per_frame((ma_format)fmt, (ma_uint32)ch) * frames;
        uint8_t* a = (uint8_t*)amalloc(bytes + 16);
        uint8_t* b = (uint8_t*)amalloc(bytes + 16);
        size_t i;
        for (i = 0; i < bytes; i++) a[i] = (uint8_t)(i * 37 + 11);
        ma_silence_pcm_frames(b, frames, (ma_format)fmt, (ma_uint32)ch);
        rec(43, 2, fmt, ch, frames, b, bytes);
        memset(b, 0xEE, bytes);
        ma_copy_pcm_frames(b, a, frames, (ma_format)fmt, (ma_uint32)ch);
        rec(43, 3, fmt, ch, frames, b, bytes);
        v = (int32_t)((uint8_t*)ma_offset_pcm_frames_ptr(a, 3, (ma_format)fmt, (ma_uint32)ch) - a);
        rec(43, 4, fmt, ch, 3, &v, 4);
        _aligned_free(a); _aligned_free(b);
    }
    /* aligned malloc: the alignment of what comes back, for a spread of sizes, and the stored header
       distance from the pointer (always >= 8, < alignment + 8) */
    for (al = 1; al <= 128; al *= 2) for (x = 0; x < 200; x += 13) {
        void* p = ma_aligned_malloc((size_t)x, (size_t)al, NULL);
        int32_t o[2];
        o[0] = (int32_t)(((uintptr_t)p) % (uintptr_t)al);
        { uintptr_t dist = (uintptr_t)p - (uintptr_t)((void**)p)[-1]; o[1] = (dist >= sizeof(void*) && dist <= (uintptr_t)al - 1 + sizeof(void*)); }
        rec(43, 5, x, al, 0, o, 8);
        ma_aligned_free(p, NULL);
    }
    {
        void* p = ma_aligned_malloc(8, 0, NULL);
        v = (p == NULL);
        rec(43, 6, 0, 0, 0, &v, 4);
    }
}

/* ------------------------------------------------------------------------- conversion */

enum { IN_U8, IN_S16, IN_S24, IN_S32, IN_F32, IN_F32X, IN_S32V, IN_I64F, IN_I64S, IN_I32S, IN_U8H, IN_S16H, IN_S24H, IN_S32H, IN_S16S, IN_COUNT };

static int in_fmt_of(int id)
{
    switch (id) {
        case IN_U8: case IN_U8H: return ma_format_u8;
        case IN_S16: case IN_S16H: return ma_format_s16;
        case IN_S24: case IN_S24H: return ma_format_s24;
        case IN_S32: case IN_S32V: case IN_S32H: return ma_format_s32;
        case IN_F32: case IN_F32X: return ma_format_f32;
    }
    return 0;
}

static const int g_counts[] = { 611, 1, 7, 8, 9, 33 };

/* kind 1: input arrays (a = id, c = sample count). Output kind 2: a = in id | out fmt << 8,
   b = dither, c = count, d = flags (bit 0: destination misaligned by 2 bytes), data = output. */
static void run_conv(Recs* in)
{
    int id, of, dm, ci;
    for (id = IN_U8; id <= IN_F32X; id++) {
        Rec* r = find(in, 1, id);
        int ifmt = in_fmt_of(id);
        for (of = 1; of <= 5; of++) for (dm = 0; dm < 3; dm++) for (ci = 0; ci < 6; ci++) {
            int count = g_counts[ci];
            int mis;
            if (count > r->c) continue;
            for (mis = 0; mis < 2; mis++) {
                size_t ob = (size_t)ma_get_bytes_per_sample((ma_format)of) * (size_t)count;
                uint8_t* src = (uint8_t*)amalloc(r->n);
                uint8_t* dst = (uint8_t*)amalloc(ob + 16);
                if (mis && !(ifmt == ma_format_f32 && of == ma_format_s16)) { _aligned_free(src); _aligned_free(dst); continue; }
                memcpy(src, r->p, r->n);
                memset(dst, 0x5A, ob + 16);
                reseed();
                ma_pcm_convert(dst + (mis ? 2 : 0), (ma_format)of, src, (ma_format)ifmt, (ma_uint64)count, (ma_dither_mode)dm);
                rec(2, id | (of << 8), dm, count, mis, dst + (mis ? 2 : 0), ob);
                _aligned_free(src); _aligned_free(dst);
            }
        }
    }
}

/* The conversion functions the port has no separate entry points for are reached through
   ma_pcm_convert only. One conversion, first call in the process, no reseed. */
static int run_fresh(Recs* in, int id, int of, int dm, int count)
{
    Rec* r = find(in, 1, id);
    int ifmt = in_fmt_of(id);
    size_t ob = (size_t)ma_get_bytes_per_sample((ma_format)of) * (size_t)count;
    uint8_t* src = (uint8_t*)amalloc(r->n);
    uint8_t* dst = (uint8_t*)amalloc(ob + 16);
    memcpy(src, r->p, r->n);
    ma_pcm_convert(dst, (ma_format)of, src, (ma_format)ifmt, (ma_uint64)count, (ma_dither_mode)dm);
    printf("%08x\n", fnv(dst, ob));
    return 0;
}

/* ------------------------------------------------------------------------- everything else in convert */

/* input 40: every float gain the tests use, so neither side parses a decimal literal:
   0-8 volume factors, 9-12 big/negative factors, 13-23 volume+clip, 24-30 mix, 31-33 per channel gains */
#define VOL_FACTOR 0
#define VOL_BIG 9
#define VOL_CLIP 13
#define VOL_MIX 24
#define VOL_CHAN 31

static void run_misc(Recs* in)
{
    int i, k, fmt, ch, v;
    const float* vtab = (const float*)find(in, 1, 40)->p;
    /* interleave / deinterleave: kind 50. a = fmt, b = channels, c = frames, d = 0 interleave 1 deinterleave */
    {
        static const int chs[] = { 1, 2, 3, 5, 8 };
        int ci;
        for (fmt = 1; fmt <= 5; fmt++) for (ci = 0; ci < 5; ci++) {
            Rec* r = find(in, 1, fmt == 1 ? IN_U8 : fmt == 2 ? IN_S16 : fmt == 3 ? IN_S24 : fmt == 4 ? IN_S32 : IN_F32);
            int frames = 37; int bps = (int)ma_get_bytes_per_sample((ma_format)fmt);
            size_t total = (size_t)frames * chs[ci] * bps;
            uint8_t* inter = (uint8_t*)amalloc(total);
            uint8_t* planes[8]; const void* pp[8]; void* pw[8];
            uint8_t* out = (uint8_t*)amalloc(total);
            for (k = 0; k < chs[ci]; k++) { planes[k] = (uint8_t*)amalloc((size_t)frames * bps); pp[k] = planes[k]; pw[k] = planes[k]; }
            /* planar input = successive slices of the input array */
            for (k = 0; k < chs[ci]; k++) memcpy(planes[k], r->p + (size_t)k * frames * bps, (size_t)frames * bps);
            ma_interleave_pcm_frames((ma_format)fmt, chs[ci], frames, pp, out);
            rec(50, fmt, chs[ci], frames, 0, out, total);
            /* deinterleave the interleaved result back; also deinterleave raw input slice */
            memcpy(inter, r->p, total);
            for (k = 0; k < chs[ci]; k++) memset(planes[k], 0, (size_t)frames * bps);
            ma_deinterleave_pcm_frames((ma_format)fmt, chs[ci], frames, inter, pw);
            for (k = 0; k < chs[ci]; k++) rec(50, fmt, chs[ci], frames, 1 + k, planes[k], (size_t)frames * bps);
        }
    }
    /* clip: kind 51. a = type 0 u8 (i16 src), 1 s16 (i32), 2 s24 (i64), 3 s32 (i64), 4 f32 */
    {
        Rec* s16 = find(in, 1, IN_S16); Rec* s32 = find(in, 1, IN_S32);
        Rec* i64f = find(in, 1, IN_I64F); Rec* f32x = find(in, 1, IN_F32X);
        int n;
        { n = s16->c; uint8_t* d = (uint8_t*)amalloc(n); ma_clip_samples_u8(d, (ma_int16*)s16->p, n); rec(51, 0, 0, n, 0, d, n); }
        { n = s32->c; int16_t* d = (int16_t*)amalloc(n * 2); ma_clip_samples_s16(d, (ma_int32*)s32->p, n); rec(51, 1, 0, n, 0, d, n * 2); }
        { n = i64f->c; uint8_t* d = (uint8_t*)amalloc(n * 3); ma_clip_samples_s24(d, (ma_int64*)i64f->p, n); rec(51, 2, 0, n, 0, d, n * 3); }
        { n = i64f->c; int32_t* d = (int32_t*)amalloc(n * 4); ma_clip_samples_s32(d, (ma_int64*)i64f->p, n); rec(51, 3, 0, n, 0, d, n * 4); }
        { n = f32x->c; float* d = (float*)amalloc(n * 4); ma_clip_samples_f32(d, (float*)f32x->p, n); rec(51, 4, 0, n, 0, d, n * 4); }
        /* the same through ma_clip_pcm_frames with channels */
        { n = s16->c / 2; uint8_t* d = (uint8_t*)amalloc(n * 2); ma_clip_pcm_frames(d, s16->p, n, ma_format_u8, 2); rec(51, 5, 0, n, 2, d, n * 2); }
        { n = s32->c / 2; int16_t* d = (int16_t*)amalloc(n * 4); ma_clip_pcm_frames(d, s32->p, n, ma_format_s16, 2); rec(51, 6, 0, n, 2, d, n * 4); }
        { n = i64f->c / 2; uint8_t* d = (uint8_t*)amalloc(n * 6); ma_clip_pcm_frames(d, i64f->p, n, ma_format_s24, 2); rec(51, 7, 0, n, 2, d, n * 6); }
        { n = i64f->c / 2; int32_t* d = (int32_t*)amalloc(n * 8); ma_clip_pcm_frames(d, i64f->p, n, ma_format_s32, 2); rec(51, 8, 0, n, 2, d, n * 8); }
        { n = f32x->c / 2; float* d = (float*)amalloc(n * 8); ma_clip_pcm_frames(d, f32x->p, n, ma_format_f32, 2); rec(51, 9, 0, n, 2, d, n * 8); }
    }
    /* volume factor, copy and in place: kind 52. a = fmt, b = volume index (big list offset by 100),
       c = sample count, d = 0 copy 1 in place */
    {
        static const int ids_full[5] = { IN_U8, IN_S16, IN_S24, IN_S32V, IN_F32 };
        static const int ids_half[5] = { IN_U8H, IN_S16H, IN_S24H, IN_S32H, IN_F32 };
        for (fmt = 1; fmt <= 5; fmt++) for (v = 0; v < 13; v++) {
            int big = v >= 9; float vol = vtab[big ? VOL_BIG + (v - 9) : VOL_FACTOR + v];
            Rec* r = find(in, 1, big ? ids_half[fmt - 1] : ids_full[fmt - 1]);
            int bps = (int)ma_get_bytes_per_sample((ma_format)fmt);
            int n = r->c, mode;
            if (fmt == 1 && vol < 0) continue;             /* (ma_uint8)negative float: undefined in C */
            for (mode = 0; mode < 2; mode++) {
                uint8_t* src = (uint8_t*)amalloc((size_t)n * bps); uint8_t* dst = (uint8_t*)amalloc((size_t)n * bps);
                memcpy(src, r->p, (size_t)n * bps);
                if (mode == 0) { ma_copy_and_apply_volume_factor_pcm_frames(dst, src, n, (ma_format)fmt, 1, vol); rec(52, fmt, v, n, mode, dst, (size_t)n * bps); }
                else { ma_apply_volume_factor_pcm_frames(src, n, (ma_format)fmt, 1, vol); rec(52, fmt, v, n, mode, src, (size_t)n * bps); }
                _aligned_free(src); _aligned_free(dst);
            }
        }
        /* f32 with 2 channels, per channel gains: kind 53 */
        {
            Rec* r = find(in, 1, IN_F32); const float* gains = vtab + VOL_CHAN;
            int frames = 100, ch2;
            for (ch2 = 1; ch2 <= 3; ch2++) {
                float* d = (float*)amalloc((size_t)frames * ch2 * 4);
                ma_copy_and_apply_volume_factor_per_channel_f32(d, (float*)r->p, frames, ch2, gains);
                rec(53, ch2, 0, frames, 0, d, (size_t)frames * ch2 * 4);
            }
        }
    }
    /* volume and clip: kind 54. a = fmt, b = volume index (list: 0, 1, 0.5, 0.3, 1.5, 2, -0.5, -1, 0.0039, 0.99, 1/3), c = count */
    {
        const float* vols = vtab + VOL_CLIP;
        for (fmt = 1; fmt <= 5; fmt++) for (v = 0; v < 11; v++) {
            Rec* r; int n; int srcsz; uint8_t* d;
            int unity = (vols[v] == 0.0f || vols[v] == 1.0f);
            switch (fmt) {
                case 1: r = find(in, 1, IN_S16); srcsz = 2; break;
                case 2: r = find(in, 1, unity ? IN_S32 : IN_I32S); srcsz = 4; break;
                case 3: r = find(in, 1, unity ? IN_I64F : IN_I64S); srcsz = 8; break;
                case 4: r = find(in, 1, unity ? IN_I64F : IN_I64S); srcsz = 8; break;
                default: r = find(in, 1, IN_F32X); srcsz = 4; break;
            }
            (void)srcsz;
            n = r->c;
            d = (uint8_t*)amalloc((size_t)n * 4 + 16);
            ma_copy_and_apply_volume_and_clip_pcm_frames(d, r->p, n, (ma_format)fmt, 1, vols[v]);
            rec(54, fmt, v, n, 0, d, (size_t)n * ma_get_bytes_per_sample((ma_format)fmt));
        }
        /* u8 with a source small enough that the int16 intermediate of the u8 path cannot wrap: a = 6 */
        for (v = 0; v < 11; v++) {
            Rec* r = find(in, 1, IN_S16S); int n = r->c;
            uint8_t* d = (uint8_t*)amalloc((size_t)n + 16);
            ma_copy_and_apply_volume_and_clip_pcm_frames(d, r->p, n, ma_format_u8, 1, vols[v]);
            rec(54, 6, v, n, 0, d, (size_t)n);
        }
    }
    /* db: kind 55. data = pairs of (float in, float out). a = 0 linear->db, 1 db->linear */
    {
        Rec* r = find(in, 1, 30);   /* f32 list of linear gains */
        Rec* q = find(in, 1, 31);   /* f32 list of dB */
        float* o = (float*)amalloc((size_t)r->c * 4);
        for (i = 0; i < r->c; i++) o[i] = ma_volume_linear_to_db(((float*)r->p)[i]);
        rec(55, 0, 0, r->c, 0, o, (size_t)r->c * 4);
        o = (float*)amalloc((size_t)q->c * 4);
        for (i = 0; i < q->c; i++) o[i] = ma_volume_db_to_linear(((float*)q->p)[i]);
        rec(55, 1, 0, q->c, 0, o, (size_t)q->c * 4);
    }
    /* mix: kind 56. a = volume index, c = frames; channels 2. dst starts as the second half of the f32 array */
    {
        const float* vols = vtab + VOL_MIX;
        Rec* r = find(in, 1, IN_F32);
        int frames = 150;
        for (v = 0; v < 7; v++) {
            float* dst = (float*)amalloc((size_t)frames * 8);
            memcpy(dst, (float*)r->p + 300, (size_t)frames * 8);
            ma_mix_pcm_frames_f32(dst, (float*)r->p, frames, 2, vols[v]);
            rec(56, v, 0, frames, 0, dst, (size_t)frames * 8);
        }
        {   /* invalid arguments */
            int32_t res[3]; float a[4] = {0}, b[4] = {0};
            res[0] = ma_mix_pcm_frames_f32(a, b, 2, 0, 1.0f);
            res[1] = ma_mix_pcm_frames_f32(NULL, b, 2, 2, 1.0f);
            res[2] = ma_mix_pcm_frames_f32(a, b, 2, 2, 1.0f);
            rec(56, 100, 0, 3, 0, res, sizeof(res));
        }
    }
    (void)ch;
}


/* ------------------------------------------------------------------------- ring buffers */
/* Trace input, kind 60: a = trace id, b = mode (0 ma_rb in bytes, 1 ma_pcm_rb in frames), c = ops,
   data = ops of 5 int32 (op, a, b, c, d). Output kind 61: a = trace id, 8 int32 words per op:
   result, size, pointer offset, available read, available write, pointer distance, FNV of the
   ring's first sub-buffer, extra (FNV of the data read, or the last sub-buffer offset for init).
   ops: 0 init(sub size, sub count, stride, flags: 1 caller buffer, 2 clear on write acquire, fmt<<8, ch<<16)
        1 acquire_write(n) + fill   2 commit_write(frac of the last acquired / 256, extra)
        3 acquire_read(n)           4 commit_read(frac, extra)   5 seek_read(n, clamp to available)  6 seek_write(n, clamp to available)
        7 reset                      8 data source read (pcm only)   9 nothing (queries only) */

static int32_t ring_code(ma_result r) { return (int32_t)r; }

static void run_ring(Recs* in)
{
    int t;
    for (t = 0; t < in->n; t++) {
        Rec* tr = &in->r[t];
        int32_t* ops = (int32_t*)tr->p;
        int nops = tr->c, k, i;
        int pcm = tr->b == 1;
        ma_rb rbb; ma_pcm_rb prb; ma_rb* rb = pcm ? &prb.rb : &rbb;
        int alive = 0;
        uint8_t* user = NULL;
        size_t lastw = 0, lastr = 0;
        int gen = 0, bpf = 1;
        int32_t* log;
        if (tr->kind != 60) continue;
        log = (int32_t*)malloc((size_t)nops * 32);
        for (k = 0; k < nops; k++) {
            int op = ops[k * 5], a = ops[k * 5 + 1], b = ops[k * 5 + 2], c = ops[k * 5 + 3], d = ops[k * 5 + 4];
            int32_t* w = &log[k * 8];
            ma_result res = MA_SUCCESS; size_t size = 0; void* p = NULL; long long poff = -1; uint32_t extra = 0;
            if (op == 0) {
                int fmt = (d >> 8) & 255, ch = (d >> 16) & 255;
                if (alive) { if (pcm) ma_pcm_rb_uninit(&prb); else ma_rb_uninit(&rbb); alive = 0; }
                free(user); user = NULL;
                if (pcm) {
                    bpf = (int)ma_get_bytes_per_frame((ma_format)fmt, (ma_uint32)ch);
                    if (d & 1) { size_t sz = (size_t)(c > a ? c : a) * (size_t)b * (size_t)(bpf ? bpf : 1) + 64; user = (uint8_t*)malloc(sz); memset(user, 0, sz); }
                    res = ma_pcm_rb_init_ex((ma_format)fmt, (ma_uint32)ch, (ma_uint32)a, (ma_uint32)b, (ma_uint32)c, (d & 1) ? user : NULL, NULL, &prb);
                } else {
                    bpf = 1;
                    if (d & 1) { size_t sz = (size_t)(c > a ? c : a) * (size_t)b + 64; user = (uint8_t*)malloc(sz); memset(user, 0, sz); }
                    res = ma_rb_init_ex((size_t)a, (size_t)b, (size_t)c, (d & 1) ? user : NULL, NULL, &rbb);
                }
                if (res == MA_SUCCESS) {
                    alive = 1;
                    if (d & 2) rb->clearOnWriteAcquire = 1;
                    if (pcm) {
                        size = ma_pcm_rb_get_subbuffer_size(&prb); poff = ma_pcm_rb_get_subbuffer_stride(&prb);
                        extra = ma_pcm_rb_get_subbuffer_offset(&prb, (ma_uint32)(b - 1));
                    } else {
                        size = ma_rb_get_subbuffer_size(&rbb); poff = (long long)ma_rb_get_subbuffer_stride(&rbb);
                        extra = (uint32_t)ma_rb_get_subbuffer_offset(&rbb, (size_t)(b - 1));
                    }
                }
                lastw = lastr = 0;
            } else if (alive) {
                switch (op) {
                    case 1: {
                        ma_uint32 nf = (ma_uint32)a; size_t nb = (size_t)a;
                        if (pcm) { res = ma_pcm_rb_acquire_write(&prb, &nf, &p); size = nf; nb = (size_t)nf * bpf; }
                        else { res = ma_rb_acquire_write(&rbb, &nb, &p); size = nb; }
                        poff = (uint8_t*)p - (uint8_t*)rb->pBuffer;
                        lastw = size;
                        { size_t room = rb->subbufferSizeInBytes - (size_t)poff; if (nb > room) nb = room;
                          for (i = 0; i < (int)nb; i++) ((uint8_t*)p)[i] = (uint8_t)(gen * 131 + i * 7 + 13);
                          gen++; }
                    } break;
                    case 2: {
                        size_t n = lastw * (size_t)a / 256 + (size_t)b;
                        res = pcm ? ma_pcm_rb_commit_write(&prb, (ma_uint32)n) : ma_rb_commit_write(&rbb, n);
                        size = n;
                    } break;
                    case 3: {
                        ma_uint32 nf = (ma_uint32)a; size_t nb = (size_t)a;
                        if (pcm) { res = ma_pcm_rb_acquire_read(&prb, &nf, &p); size = nf; nb = (size_t)nf * bpf; }
                        else { res = ma_rb_acquire_read(&rbb, &nb, &p); size = nb; }
                        poff = (uint8_t*)p - (uint8_t*)rb->pBuffer;
                        lastr = size;
                        { size_t room = rb->subbufferSizeInBytes - (size_t)poff; if (nb > room) nb = room; extra = fnv(p, nb); }
                    } break;
                    case 4: {
                        size_t n = lastr * (size_t)a / 256 + (size_t)b;
                        res = pcm ? ma_pcm_rb_commit_read(&prb, (ma_uint32)n) : ma_rb_commit_read(&rbb, n);
                        size = n;
                    } break;
                    case 5: {
                        if (b) { int av = pcm ? (int)ma_pcm_rb_available_read(&prb) : (int)ma_rb_available_read(&rbb); if (a > av) a = av; }
                        res = pcm ? ma_pcm_rb_seek_read(&prb, (ma_uint32)a) : ma_rb_seek_read(&rbb, (size_t)a); size = (size_t)a;
                    } break;
                    case 6: {
                        if (b) { int av = pcm ? (int)ma_pcm_rb_available_write(&prb) : (int)ma_rb_available_write(&rbb); if (a > av) a = av; }
                        res = pcm ? ma_pcm_rb_seek_write(&prb, (ma_uint32)a) : ma_rb_seek_write(&rbb, (size_t)a); size = (size_t)a;
                    } break;
                    case 7: if (pcm) ma_pcm_rb_reset(&prb); else ma_rb_reset(&rbb); break;
                    case 8: {
                        ma_uint64 got = 0; uint8_t* out = (uint8_t*)malloc((size_t)a * bpf + 16);
                        memset(out, 0x77, (size_t)a * bpf + 16);
                        res = ma_data_source_read_pcm_frames(&prb, out, (ma_uint64)a, &got);
                        size = (size_t)got; extra = fnv(out, (size_t)a * bpf);
                        free(out);
                    } break;
                    default: break;
                }
            } else {
                res = (ma_result)-99;
            }
            w[0] = ring_code(res); w[1] = (int32_t)size; w[2] = (int32_t)poff;
            if (alive) {
                w[3] = pcm ? (int32_t)ma_pcm_rb_available_read(&prb) : (int32_t)ma_rb_available_read(&rbb);
                w[4] = pcm ? (int32_t)ma_pcm_rb_available_write(&prb) : (int32_t)ma_rb_available_write(&rbb);
                w[5] = pcm ? (int32_t)ma_pcm_rb_pointer_distance(&prb) : (int32_t)ma_rb_pointer_distance(&rbb);
                w[6] = (int32_t)fnv(rb->pBuffer, rb->subbufferSizeInBytes);
            } else { w[3] = w[4] = w[5] = w[6] = 0; }
            w[7] = (int32_t)extra;
        }
        rec(61, tr->a, 0, nops, 0, log, (size_t)nops * 32);
        free(log);
        if (alive) { if (pcm) ma_pcm_rb_uninit(&prb); else ma_rb_uninit(&rbb); }
        free(user);
    }
}


/* ------------------------------------------------------------------------- data sources */
/* Scenario input, kind 70: a = id, b = sources (<= 4), c = ops, data = b pairs of int32 (length, base) then
   c ops of 5 int32 (op, a, b, c, d). Output kind 71: a = id, int32 words, per op: 0x100 | op, then
   the results. A source is a mono f32 ramp, sample i = base + i, 1000 Hz (the `Ramp` of audio_core.str);
   its onRead returns MA_AT_END when it returned fewer frames than asked, like miniaudio's own sources.
   ops: 0 set_looping(src, v)  1 set_range(src, beg, end)  2 set_loop_point(src, beg, end)  3 set_next(src, target)
        4 set_current(src, target or -1)  5 set_next_callback(src, target or -1)  6 read(src, n)
        7 seek_to_pcm_frame(src, frame)  8 seek_pcm_frames(src, n)  9 queries(src)
        10 seek_to_second(src, ms)  11 seek_seconds(src, ms)
   (end / target -1 mean "none": ~0 for ranges and loop points.) */

typedef struct { ma_data_source_base ds; int64_t n, pos; float base; int id; int mode; } Ramp;
static Ramp g_ramp[4];
static int g_cb[4];

static ma_result ramp_read(ma_data_source* p, void* out, ma_uint64 frames, ma_uint64* got)
{
    Ramp* r = (Ramp*)p; ma_uint64 k = frames; ma_uint64 i;
    if ((ma_uint64)r->pos + k > (ma_uint64)r->n) k = (ma_uint64)(r->n - r->pos);
    if (out != NULL) for (i = 0; i < k; i++) ((float*)out)[i] = r->base + (float)((ma_uint64)r->pos + i);
    r->pos += (int64_t)k;
    *got = k;
    if (r->mode == 1) return k == 0 ? MA_AT_END : MA_SUCCESS;   /* mode 1: never signals the end with data */
    return k < frames ? MA_AT_END : MA_SUCCESS;
}
static ma_result ramp_seek(ma_data_source* p, ma_uint64 f)
{
    Ramp* r = (Ramp*)p;
    if (f > (ma_uint64)r->n) return MA_INVALID_OPERATION;
    r->pos = (int64_t)f;
    return MA_SUCCESS;
}
static ma_result ramp_fmt(ma_data_source* p, ma_format* f, ma_uint32* c, ma_uint32* sr, ma_channel* map, size_t cap)
{
    (void)p; *f = ma_format_f32; *c = 1; *sr = 1000;
    if (map != NULL && cap > 0) map[0] = MA_CHANNEL_MONO;
    return MA_SUCCESS;
}
static ma_result ramp_cursor(ma_data_source* p, ma_uint64* c) { *c = (ma_uint64)((Ramp*)p)->pos; return MA_SUCCESS; }
static ma_result ramp_length(ma_data_source* p, ma_uint64* l) { *l = (ma_uint64)((Ramp*)p)->n; return MA_SUCCESS; }
static ma_data_source_vtable g_ramp_vt = { ramp_read, ramp_seek, ramp_fmt, ramp_cursor, ramp_length, NULL, 0 };

static ma_data_source* ramp_next_cb(ma_data_source* p)
{
    int id = (int)((Ramp*)p - g_ramp);
    return g_cb[id] < 0 ? NULL : (ma_data_source*)&g_ramp[g_cb[id]];
}

typedef struct { int32_t* w; int n; } Log;
static void lg(Log* l, int32_t v) { l->w[l->n++] = v; }
/* the port reports the first error only when nothing was read: map the C result the same way */
static int32_t eff(ma_result r, ma_uint64 frames) { return frames > 0 ? 0 : (int32_t)r; }

static void run_src(Recs* in)
{
    int t;
    for (t = 0; t < in->n; t++) {
        Rec* sc = &in->r[t];
        int32_t* d = (int32_t*)sc->p;
        int ns = sc->b, nops = sc->c, i, k;
        int32_t* ops = d + ns * 2;
        Log lgb; ma_data_source_config cfg;
        if (sc->kind != 70) continue;
        lgb.w = (int32_t*)malloc(sizeof(int32_t) * 2000000); lgb.n = 0;
        for (i = 0; i < 4; i++) g_cb[i] = -1;
        cfg = ma_data_source_config_init(); cfg.vtable = &g_ramp_vt;
        for (i = 0; i < ns; i++) {
            memset(&g_ramp[i], 0, sizeof(Ramp));
            ma_data_source_init(&cfg, &g_ramp[i]);
            g_ramp[i].n = d[i * 2]; g_ramp[i].base = (float)d[i * 2 + 1]; g_ramp[i].id = i; g_ramp[i].mode = sc->d;
        }
        for (k = 0; k < nops; k++) {
            int op = ops[k * 5], a = ops[k * 5 + 1], b = ops[k * 5 + 2], c = ops[k * 5 + 3];
            ma_data_source* ds = &g_ramp[a < 0 ? 0 : a];
            ma_result r; ma_uint64 got = 0, v64 = 0;
            lg(&lgb, 0x100 | op);
            switch (op) {
                case 0: r = ma_data_source_set_looping(ds, (ma_bool32)b); lg(&lgb, (int32_t)r); break;
                case 1: r = ma_data_source_set_range_in_pcm_frames(ds, (ma_uint64)b, c < 0 ? ~(ma_uint64)0 : (ma_uint64)c); lg(&lgb, (int32_t)r); break;
                case 2: r = ma_data_source_set_loop_point_in_pcm_frames(ds, (ma_uint64)b, c < 0 ? ~(ma_uint64)0 : (ma_uint64)c); lg(&lgb, (int32_t)r); break;
                case 3: r = ma_data_source_set_next(ds, &g_ramp[b]); lg(&lgb, (int32_t)r); break;
                case 4: r = ma_data_source_set_current(ds, b < 0 ? NULL : (ma_data_source*)&g_ramp[b]); lg(&lgb, (int32_t)r); break;
                case 5: g_cb[a] = b; r = ma_data_source_set_next_callback(ds, ramp_next_cb); lg(&lgb, (int32_t)r); break;
                case 6: {
                    float* buf = (float*)malloc(sizeof(float) * (size_t)(b + 4));
                    for (i = 0; i < b + 4; i++) buf[i] = -7.0f;
                    r = ma_data_source_read_pcm_frames(ds, buf, (ma_uint64)b, &got);
                    lg(&lgb, eff(r, got)); lg(&lgb, (int32_t)got);
                    for (i = 0; i < (int)got; i++) lg(&lgb, (int32_t)buf[i]);
                    free(buf);
                } break;
                case 7: r = ma_data_source_seek_to_pcm_frame(ds, (ma_uint64)b); lg(&lgb, (int32_t)r); break;
                case 8: r = ma_data_source_seek_pcm_frames(ds, (ma_uint64)b, &got); lg(&lgb, eff(r, got)); lg(&lgb, (int32_t)got); break;
                case 9: {
                    float fs; int32_t fb;
                    r = ma_data_source_get_cursor_in_pcm_frames(ds, &v64); lg(&lgb, (int32_t)r); lg(&lgb, (int32_t)v64);
                    r = ma_data_source_get_length_in_pcm_frames(ds, &v64); lg(&lgb, (int32_t)r); lg(&lgb, (int32_t)v64);
                    lg(&lgb, (int32_t)ma_data_source_is_looping(ds));
                    r = ma_data_source_get_cursor_in_seconds(ds, &fs); memcpy(&fb, &fs, 4); lg(&lgb, (int32_t)r); lg(&lgb, fb);
                    r = ma_data_source_get_length_in_seconds(ds, &fs); memcpy(&fb, &fs, 4); lg(&lgb, (int32_t)r); lg(&lgb, fb);
                } break;
                case 10: r = ma_data_source_seek_to_second(ds, (float)b / 1000.0f); lg(&lgb, (int32_t)r); break;
                case 11: {
                    float fs = 0; int32_t fb;
                    r = ma_data_source_seek_seconds(ds, (float)b / 1000.0f, &fs); memcpy(&fb, &fs, 4);
                    lg(&lgb, (int32_t)r); lg(&lgb, fb);
                } break;
            }
            (void)c;
        }
        rec(71, sc->a, 0, lgb.n, 0, lgb.w, (size_t)lgb.n * 4);
        free(lgb.w);
    }
}


/* ------------------------------------------------------------------------- audio buffers */
/* Scenario input, kind 80: a = id, b = type (0 ma_audio_buffer_ref, 1 ma_audio_buffer_init over caller data,
   2 ma_audio_buffer_init_copy, 3 ma_audio_buffer_init_copy with NULL data = silence), c = ops,
   d = format | channels << 8 | frames << 16; data = ops of 4 int32 (op, a, b, c). Byte i of the source data is
   (i * 37 + 11), for max(frames, 16) frames. Output kind 81: a = id, int32 words (op marker 0x100 | op, then results).
   ops: 0 read(n, loop)   1 seek(frame)   2 map(n)   3 unmap(n; -1 = what the last map returned)   4 queries
        5 ma_data_source_read_pcm_frames(n)   6 ma_data_source_seek_to_pcm_frame(frame)
        7 ma_data_source_set_looping(v)       8 ma_data_source queries   9 set_data(frames) (type 0 only) */

static void run_buf(Recs* in)
{
    int t;
    for (t = 0; t < in->n; t++) {
        Rec* sc = &in->r[t];
        int32_t* ops = (int32_t*)sc->p;
        int type = sc->b, nops = sc->c, k, i;
        ma_format fmt = (ma_format)(sc->d & 255); ma_uint32 ch = (ma_uint32)((sc->d >> 8) & 255); ma_uint64 frames = (ma_uint64)((sc->d >> 16) & 0xFFFF);
        size_t bpf = ma_get_bytes_per_frame(fmt, ch);
        size_t dbytes = (size_t)(frames > 16 ? frames : 16) * bpf + 16;
        uint8_t* data = (uint8_t*)malloc(dbytes);
        ma_audio_buffer_ref ref; ma_audio_buffer buf;
        ma_data_source* ds; ma_audio_buffer_ref* r;
        Log lgb; ma_result res; ma_uint64 lastmap = 0;
        if (sc->kind != 80) continue;
        for (i = 0; i < (int)dbytes; i++) data[i] = (uint8_t)(i * 37 + 11);
        lgb.w = (int32_t*)malloc(sizeof(int32_t) * 200000); lgb.n = 0;
        if (type == 0) {
            res = ma_audio_buffer_ref_init(fmt, ch, data, frames, &ref);
            ds = &ref; r = &ref;
        } else {
            ma_audio_buffer_config cfg = ma_audio_buffer_config_init(fmt, ch, frames, type == 3 ? NULL : data, NULL);
            cfg.sampleRate = 8000;
            res = type == 1 ? ma_audio_buffer_init(&cfg, &buf) : ma_audio_buffer_init_copy(&cfg, &buf);
            ds = &buf; r = &buf.ref;
        }
        lg(&lgb, (int32_t)res);
        if (res == MA_SUCCESS) {
            for (k = 0; k < nops; k++) {
                int op = ops[k * 4], a = ops[k * 4 + 1], b = ops[k * 4 + 2];
                ma_uint64 got = 0, v = 0; void* p = NULL; uint8_t* out;
                lg(&lgb, 0x100 | op);
                switch (op) {
                    case 0:
                        out = (uint8_t*)malloc((size_t)a * bpf + 16); memset(out, 0x77, (size_t)a * bpf + 16);
                        got = type == 0 ? ma_audio_buffer_ref_read_pcm_frames(&ref, out, (ma_uint64)a, (ma_bool32)b)
                                        : ma_audio_buffer_read_pcm_frames(&buf, out, (ma_uint64)a, (ma_bool32)b);
                        lg(&lgb, (int32_t)got); lg(&lgb, (int32_t)fnv(out, (size_t)a * bpf + 8));
                        free(out);
                        break;
                    case 1:
                        res = type == 0 ? ma_audio_buffer_ref_seek_to_pcm_frame(&ref, (ma_uint64)a) : ma_audio_buffer_seek_to_pcm_frame(&buf, (ma_uint64)a);
                        lg(&lgb, (int32_t)res);
                        break;
                    case 2:
                        got = (ma_uint64)a;
                        res = type == 0 ? ma_audio_buffer_ref_map(&ref, &p, &got) : ma_audio_buffer_map(&buf, &p, &got);
                        lastmap = got;
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)got);
                        lg(&lgb, (int32_t)(((const uint8_t*)p - (const uint8_t*)r->pData) / (ptrdiff_t)bpf));
                        lg(&lgb, (int32_t)fnv(p, (size_t)got * bpf));
                        break;
                    case 3:
                        got = a < 0 ? lastmap : (ma_uint64)a;
                        res = type == 0 ? ma_audio_buffer_ref_unmap(&ref, got) : ma_audio_buffer_unmap(&buf, got);
                        lg(&lgb, (int32_t)res);
                        break;
                    case 4:
                        lg(&lgb, (int32_t)(type == 0 ? ma_audio_buffer_ref_at_end(&ref) : ma_audio_buffer_at_end(&buf)));
                        res = type == 0 ? ma_audio_buffer_ref_get_available_frames(&ref, &v) : ma_audio_buffer_get_available_frames(&buf, &v);
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)v);
                        res = type == 0 ? ma_audio_buffer_ref_get_cursor_in_pcm_frames(&ref, &v) : ma_audio_buffer_get_cursor_in_pcm_frames(&buf, &v);
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)v);
                        res = type == 0 ? ma_audio_buffer_ref_get_length_in_pcm_frames(&ref, &v) : ma_audio_buffer_get_length_in_pcm_frames(&buf, &v);
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)v);
                        break;
                    case 5:
                        out = (uint8_t*)malloc((size_t)a * bpf + 16); memset(out, 0x77, (size_t)a * bpf + 16);
                        res = ma_data_source_read_pcm_frames(ds, out, (ma_uint64)a, &got);
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)got); lg(&lgb, (int32_t)fnv(out, (size_t)a * bpf + 8));
                        free(out);
                        break;
                    case 6: res = ma_data_source_seek_to_pcm_frame(ds, (ma_uint64)a); lg(&lgb, (int32_t)res); break;
                    case 7: res = ma_data_source_set_looping(ds, (ma_bool32)a); lg(&lgb, (int32_t)res); break;
                    case 8: {
                        ma_format f2; ma_uint32 c2, sr2;
                        res = ma_data_source_get_data_format(ds, &f2, &c2, &sr2, NULL, 0);
                        lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)f2); lg(&lgb, (int32_t)c2); lg(&lgb, (int32_t)sr2);
                        res = ma_data_source_get_cursor_in_pcm_frames(ds, &v); lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)v);
                        res = ma_data_source_get_length_in_pcm_frames(ds, &v); lg(&lgb, (int32_t)res); lg(&lgb, (int32_t)v);
                        lg(&lgb, (int32_t)ma_data_source_is_looping(ds));
                    } break;
                    case 9: res = ma_audio_buffer_ref_set_data(&ref, data, (ma_uint64)a); lg(&lgb, (int32_t)res); break;
                }
                (void)b;
            }
            if (type == 0) ma_audio_buffer_ref_uninit(&ref); else ma_audio_buffer_uninit(&buf);
        }
        rec(81, sc->a, 0, lgb.n, 0, lgb.w, (size_t)lgb.n * 4);
        free(lgb.w); free(data);
    }
}

/* ------------------------------------------------------------------------- main */

int main(int argc, char** argv)
{
    Recs in; const char* mode;
    if (argc < 3) return 2;
    mode = argv[1];
    in = read_all(argv[2]);
    if (!strcmp(mode, "fresh")) {
        if (argc < 7) return 2;
        return run_fresh(&in, atoi(argv[3]), atoi(argv[4]), atoi(argv[5]), atoi(argv[6]));
    }
    if (argc < 4) return 2;
    g_out = fopen(argv[3], "wb");
    if (!g_out) die("cannot open output");
    if (!strcmp(mode, "conv")) run_conv(&in);
    else if (!strcmp(mode, "misc")) run_misc(&in);
    else if (!strcmp(mode, "ring")) run_ring(&in);
    else if (!strcmp(mode, "src")) run_src(&in);
    else if (!strcmp(mode, "buf")) run_buf(&in);
    else if (!strcmp(mode, "lcg")) { run_lcg(&in); run_lcg_steps(&in); run_util(); }
    else die("unknown mode");
    fclose(g_out);
    return 0;
}
