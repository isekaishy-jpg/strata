// The twin of `layouts.str` for `tools/measure.py`: the same loops in C, built by `clang -O3`; the
// `_arr` and `_mask` rows with clang's vector types. Not part of the Cargo project.
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <windows.h>

#define NOINLINE __attribute__((noinline))
#define KEEP(p) __asm__ volatile("" : : "r"(p) : "memory")

typedef float F8 __attribute__((ext_vector_type(8), aligned(4)));
typedef float F4 __attribute__((ext_vector_type(4), aligned(4)));
typedef struct { float p[3], v[3]; } P3;
typedef struct { float p[4], v[4]; } P4;
typedef struct { float px[8], py[8], pz[8], vx[8], vy[8], vz[8]; } Block;
typedef struct { float c[3], r; } Sphere;
typedef struct { float n[3], d; } Plane;
typedef struct { float x[8], y[8], z[8], r[8]; } Spheres;

static int64_t now_ns(void) {
    LARGE_INTEGER c, f;
    QueryPerformanceCounter(&c);
    QueryPerformanceFrequency(&f);
    return c.QuadPart / f.QuadPart * 1000000000 + c.QuadPart % f.QuadPart * 1000000000 / f.QuadPart;
}
static void row(const char *name, const char *size, int64_t t, double turns, double result) {
    printf("%s_%s|%.4f|%.4f\n", name, size, (double)(now_ns() - t) / turns, result);
}

NOINLINE static void step3(P3 *ps, size_t n, float dt) { for (size_t i = 0; i < n; i++) { P3 *q = &ps[i]; q->p[0] += q->v[0] * dt; q->p[1] += q->v[1] * dt; q->p[2] += q->v[2] * dt; } }
NOINLINE static void step4(P4 *ps, size_t n, float dt) { for (size_t i = 0; i < n; i++) { P4 *q = &ps[i]; q->p[0] += q->v[0] * dt; q->p[1] += q->v[1] * dt; q->p[2] += q->v[2] * dt; q->p[3] += q->v[3] * dt; } }
NOINLINE static void step_blocks(Block *bs, size_t n, float dt) {
    for (size_t i = 0; i < n; i++) { Block *b = &bs[i]; for (int k = 0; k < 8; k++) { b->px[k] += b->vx[k] * dt; b->py[k] += b->vy[k] * dt; b->pz[k] += b->vz[k] * dt; } }
}
NOINLINE static void step_slice(float *p, const float *v, size_t n, float dt) { for (size_t i = 0; i < n; i++) p[i] += v[i] * dt; }
NOINLINE static void step4_arrays(P4 *ps, size_t n, float dt) { for (size_t i = 0; i < n; i++) *(F4 *)ps[i].p += *(F4 *)ps[i].v * dt; }
NOINLINE static void step_blocks_arrays(Block *bs, size_t n, float dt) {
    for (size_t i = 0; i < n; i++) { Block *b = &bs[i]; *(F8 *)b->px += *(F8 *)b->vx * dt; *(F8 *)b->py += *(F8 *)b->vy * dt; *(F8 *)b->pz += *(F8 *)b->vz * dt; }
}
NOINLINE static int64_t cull_leaving(const Sphere *ss, size_t n, const Plane *ps) {
    int64_t seen = 0;
    for (size_t i = 0; i < n; i++) {
        const Sphere *s = &ss[i];
        int inside = 1;
        for (int k = 0; k < 6; k++) {
            const Plane *p = &ps[k];
            if (p->n[0] * s->c[0] + p->n[1] * s->c[1] + p->n[2] * s->c[2] + p->d < -s->r) { inside = 0; break; }
        }
        if (inside) seen++;
    }
    return seen;
}
NOINLINE static int64_t cull_blocks(const Spheres *bs, size_t n, const Plane *ps) {
    int64_t seen = 0;
    for (size_t i = 0; i < n; i++) {
        const Spheres *b = &bs[i];
        float least[8];
        for (int j = 0; j < 8; j++) least[j] = INFINITY;
        for (int k = 0; k < 6; k++) {
            const Plane *p = &ps[k];
            for (int j = 0; j < 8; j++) {
                float d = b->x[j] * p->n[0] + b->y[j] * p->n[1] + b->z[j] * p->n[2] + p->d + b->r[j];
                if (d < least[j]) least[j] = d;
            }
        }
        for (int j = 0; j < 8; j++) if (least[j] >= 0.0f) seen++;
    }
    return seen;
}
static inline F8 reach(const Spheres *b, const Plane *p) { return *(F8 *)b->x * p->n[0] + *(F8 *)b->y * p->n[1] + *(F8 *)b->z * p->n[2] + p->d + *(F8 *)b->r; }
NOINLINE static int64_t cull_blocks_arrays(const Spheres *bs, size_t n, const Plane *ps) {
    int64_t seen = 0;
    for (size_t i = 0; i < n; i++) {
        F8 least = INFINITY;
        for (int k = 0; k < 6; k++) least = __builtin_elementwise_min(least, reach(&bs[i], &ps[k]));
        for (int j = 0; j < 8; j++) if (least[j] >= 0.0f) seen++;
    }
    return seen;
}
NOINLINE static int64_t cull_blocks_mask(const Spheres *bs, size_t n, const Plane *ps) {
    typedef _Bool B8 __attribute__((ext_vector_type(8)));
    int64_t seen = 0;
    for (size_t i = 0; i < n; i++) {
        unsigned char inside = 0xFF;
        for (int k = 0; k < 6; k++) {
            B8 in = __builtin_convertvector(reach(&bs[i], &ps[k]) >= 0.0f, B8);
            unsigned char bits;
            __builtin_memcpy(&bits, &in, 1);
            inside &= bits;
        }
        seen += __builtin_popcount(inside);
    }
    return seen;
}

static void particles(const char *size, size_t n, int reps) {
    const float dt = 0.016f;
    const double turns = (double)n * reps;
    P3 *a = malloc(n * sizeof *a);
    P4 *c = malloc(n * sizeof *c);
    Block *b = malloc(n / 8 * sizeof *b);
    for (size_t i = 0; i < n; i++) { a[i] = (P3){{0, 1, 2}, {0.5f, 0.25f, 0.125f}}; c[i] = (P4){{0, 1, 2, 0}, {0.5f, 0.25f, 0.125f, 0}}; }
    for (size_t i = 0; i < n / 8; i++) for (int k = 0; k < 8; k++) { b[i].px[k] = 0; b[i].py[k] = 1; b[i].pz[k] = 2; b[i].vx[k] = 0.5f; b[i].vy[k] = 0.25f; b[i].vz[k] = 0.125f; }
    int64_t t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(a); step3(a, n, dt); } row("particle_3", size, t, turns, a[n - 1].p[2]);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(c); step4(c, n, dt); } row("particle_4", size, t, turns, c[n - 1].p[2]);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(b); step_blocks(b, n / 8, dt); } row("particle_block8", size, t, turns, b[n / 8 - 1].pz[7]);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(c); step4_arrays(c, n, dt); } row("particle_4_arr", size, t, turns, c[n - 1].p[2]);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(b); step_blocks_arrays(b, n / 8, dt); } row("particle_block8_arr", size, t, turns, b[n / 8 - 1].pz[7]);
    free(a); free(c); free(b);
    float *p = malloc(n * 3 * sizeof *p), *v = malloc(n * 3 * sizeof *v);
    for (size_t i = 0; i < n; i++) { p[i] = 0; p[n + i] = 1; p[2 * n + i] = 2; v[i] = 0.5f; v[n + i] = 0.25f; v[2 * n + i] = 0.125f; }
    t = now_ns(); for (int r = 0; r < reps; r++) for (int k = 0; k < 3; k++) { KEEP(p); step_slice(p + k * n, v + k * n, n, dt); } row("particle_slices", size, t, turns, p[3 * n - 1]);
    free(p); free(v);
}

static uint64_t seed;
static float rnd(void) { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; return (float)(seed >> 40) / 16777216.0f; }

static void culling(const char *size, size_t n, int reps) {
    const float k = 0.70710677f;
    const double turns = (double)n * reps;
    Plane ps[6] = {{{k, 0, -k}, 0}, {{-k, 0, -k}, 0}, {{0, k, -k}, 0}, {{0, -k, -k}, 0}, {{0, 0, -1}, -1}, {{0, 0, 1}, 150}};
    seed = 0x2545F4914F6CDD1D;
    Sphere *ss = malloc(n * sizeof *ss);
    Spheres *bs = malloc(n / 8 * sizeof *bs);
    for (size_t i = 0; i < n; i++) {
        float x = rnd() * 200.0f - 100.0f, y = rnd() * 200.0f - 100.0f, z = rnd() * 200.0f - 100.0f, r = rnd() * 4.0f + 1.0f;
        ss[i] = (Sphere){{x, y, z}, r};
        Spheres *b = &bs[i / 8];
        b->x[i & 7] = x; b->y[i & 7] = y; b->z[i & 7] = z; b->r[i & 7] = r;
    }
    KEEP(ps);
    int64_t seen = 0, t = now_ns();
    for (int r = 0; r < reps; r++) { KEEP(ss); seen = cull_leaving(ss, n, ps); } row("cull_one", size, t, turns, (double)seen);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(bs); seen = cull_blocks(bs, n / 8, ps); } row("cull_block8", size, t, turns, (double)seen);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(bs); seen = cull_blocks_arrays(bs, n / 8, ps); } row("cull_block8_arr", size, t, turns, (double)seen);
    t = now_ns(); for (int r = 0; r < reps; r++) { KEEP(bs); seen = cull_blocks_mask(bs, n / 8, ps); } row("cull_block8_mask", size, t, turns, (double)seen);
    free(ss); free(bs);
}

int main(void) {
    particles("in", 4096, 20000);
    particles("out", 4000000, 20);
    culling("in", 8192, 2000);
    culling("out", 4000000, 4);
    return 0;
}
