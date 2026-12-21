// The twin of `kernels.str` and `kernels.rs`, for `tools/measure.py`: the same work in C, built by
// `clang -O3`. Not part of the Cargo project.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>

#define NOINLINE __attribute__((noinline))
// What `black_box` does: the compiler may not assume what the pointer's memory holds.
#define KEEP(p) __asm__ volatile("" : : "r"(p) : "memory")

typedef struct { float x, y, z, vx, vy, vz; } P;
typedef struct { float x, y, z; } V3;

static int64_t now_ns(void) {
    LARGE_INTEGER c, f;
    QueryPerformanceCounter(&c);
    QueryPerformanceFrequency(&f);
    return c.QuadPart / f.QuadPart * 1000000000 + c.QuadPart % f.QuadPart * 1000000000 / f.QuadPart;
}
static void row(const char *name, int64_t t, double unit, double result) {
    printf("%s|%.4f|%.6f\n", name, (double)(now_ns() - t) / unit, result);
}

NOINLINE static int64_t fib(int64_t n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
NOINLINE static int64_t sum_i64(const int64_t *a, size_t n) { uint64_t t = 0; for (size_t i = 0; i < n; i++) t += (uint64_t)a[i]; return (int64_t)t; }
NOINLINE static double dot(const double *a, const double *b, size_t n) { double t = 0.0; for (size_t i = 0; i < n; i++) t += a[i] * b[i]; return t; }
NOINLINE static int64_t sieve(uint8_t *flags, size_t n) {
    for (size_t i = 0; i < n; i++) flags[i] = 1;
    int64_t count = 0;
    for (size_t i = 2; i < n; i++) if (flags[i]) { count++; for (size_t j = i * i; j < n; j += i) flags[j] = 0; }
    return count;
}
NOINLINE static void matmul(const double *a, const double *b, double *c, size_t n) {
    for (size_t i = 0; i < n; i++) for (size_t j = 0; j < n; j++) { double t = 0.0; for (size_t k = 0; k < n; k++) t += a[i * n + k] * b[k * n + j]; c[i * n + j] = t; }
}
NOINLINE static int64_t count_byte(const uint8_t *p, size_t n, uint8_t want) { int64_t c = 0; for (size_t i = 0; i < n; i++) if (p[i] == want) c++; return c; }
NOINLINE static void step(P *ps, size_t n, float dt) { for (size_t i = 0; i < n; i++) { ps[i].x += ps[i].vx * dt; ps[i].y += ps[i].vy * dt; ps[i].z += ps[i].vz * dt; } }
NOINLINE static int64_t collatz(int64_t limit) {
    int64_t total = 0;
    for (int64_t s = 1; s < limit; s++) { int64_t x = s; while (x != 1) { if ((x & 1) == 0) x >>= 1; else x = x * 3 + 1; total++; } }
    return total;
}
NOINLINE static void bubble(int64_t *a, size_t n) {
    for (size_t i = 0; i < n; i++) for (size_t j = 0; j < n - 1 - i; j++) if (a[j] > a[j + 1]) { int64_t t = a[j]; a[j] = a[j + 1]; a[j + 1] = t; }
}
NOINLINE static double want_two(double a) { double t = a * a; t = t + a; t = t * a; t = t + a; return t * a; }
NOINLINE static double want_three(double a) { double t1 = a * a, t2 = a + a, t3 = t1 * t2, t4 = t1 + t2; return t3 * t4; }
// C has no `==` for records: both compare the fields.
NOINLINE static int64_t same_records(const V3 *a, size_t n) { int64_t c = 0; for (size_t i = 0; i + 1 < n; i++) if (a[i].x == a[i + 1].x && a[i].y == a[i + 1].y && a[i].z == a[i + 1].z) c++; return c; }
NOINLINE static int64_t same_fields(const V3 *a, size_t n) { int64_t c = 0; for (size_t i = 0; i + 1 < n; i++) if (a[i].x == a[i + 1].x && a[i].y == a[i + 1].y && a[i].z == a[i + 1].z) c++; return c; }
NOINLINE static int64_t find(const int64_t *a, size_t n, int64_t key) {
    size_t lo = 0, len = n;
    while (len > 1) { size_t half = len >> 1; if (a[lo + half] <= key) lo += half; len -= half; }
    return (int64_t)lo;
}
static void next(uint64_t *x) { *x ^= *x << 13; *x ^= *x >> 7; *x ^= *x << 17; }
// A word at a time (TEXT.md): eight bytes read as one number, at any address.
static inline uint64_t word(const uint8_t *p) { uint64_t w; memcpy(&w, p, 8); return w; }
NOINLINE static int64_t find_word(const uint8_t *p, size_t n, uint8_t want) {
    uint64_t pat = (uint64_t)want * 0x0101010101010101ull;
    size_t i = 0;
    for (; i + 8 <= n; i += 8) {
        uint64_t x = word(p + i) ^ pat;
        uint64_t z = (x - 0x0101010101010101ull) & ~x & 0x8080808080808080ull;
        if (z) return (int64_t)(i + __builtin_ctzll(z) / 8);
    }
    for (; i < n; i++) if (p[i] == want) return (int64_t)i;
    return -1;
}
NOINLINE static int64_t count_word(const uint8_t *p, size_t n, uint8_t want) {
    uint64_t pat = (uint64_t)want * 0x0101010101010101ull;
    int64_t c = 0;
    size_t i = 0;
    for (; i + 8 <= n; i += 8) {
        uint64_t y = word(p + i) ^ pat;
        uint64_t t = ((y & 0x7F7F7F7F7F7F7F7Full) + 0x7F7F7F7F7F7F7F7Full) | y;
        c += __builtin_popcountll(~t & 0x8080808080808080ull);
    }
    for (; i < n; i++) if (p[i] == want) c++;
    return c;
}
NOINLINE static int same_word(const uint8_t *a, const uint8_t *b, size_t n) {
    size_t i = 0;
    for (; i + 8 <= n; i += 8) if (word(a + i) != word(b + i)) return 0;
    return word(a + n - 8) == word(b + n - 8);
}
NOINLINE static uint64_t hash_word(const uint8_t *p, size_t n) {
    uint64_t h = 0x9E3779B97F4A7C15ull;
    for (size_t i = 0; i + 8 <= n; i += 8) { h ^= word(p + i); h = (h << 23 | h >> 41) * 0x517CC1B727220A95ull; }
    return h;
}

int main(void) {
    const double MS = 1e6;
    const size_t n = 1000000;
    int64_t *a = malloc(n * sizeof *a);
    double *fa = malloc(n * sizeof *fa), *fb = malloc(n * sizeof *fb);
    for (size_t i = 0; i < n; i++) { a[i] = (int64_t)i * 7 + 3; fa[i] = (double)i * 0.5; fb[i] = 1.0 / (double)(i + 1); }
    int64_t t = now_ns(); uint64_t s = 0; for (int r = 0; r < 500; r++) { KEEP(a); s += (uint64_t)sum_i64(a, n); } row("sum_i64", t, MS, (double)(int64_t)s);
    t = now_ns(); double d = 0.0; for (int r = 0; r < 300; r++) { KEEP(fa); KEEP(fb); d += dot(fa, fb, n); } row("dot_f64", t, MS, d);
    volatile int64_t fn = 38;
    t = now_ns(); int64_t f = fib(fn); row("fib", t, MS, (double)f);
    uint8_t *flags = calloc(10000000, 1);
    t = now_ns(); int64_t primes = 0; for (int r = 0; r < 5; r++) { KEEP(flags); primes = sieve(flags, 10000000); } row("sieve", t, MS, (double)primes);
    const size_t m = 256;
    double *ma = malloc(m * m * sizeof *ma), *mb = malloc(m * m * sizeof *mb), *mc = calloc(m * m, sizeof *mc);
    for (size_t i = 0; i < m * m; i++) { ma[i] = (double)(i % 17); mb[i] = (double)(i % 13); }
    t = now_ns(); for (int r = 0; r < 5; r++) { KEEP(ma); KEEP(mb); matmul(ma, mb, mc, m); } row("matmul", t, MS, mc[m * m - 1]);
    const size_t nb = 16000000;
    uint8_t *buf = malloc(nb);
    for (size_t i = 0; i < nb; i++) buf[i] = (uint8_t)((i * 31) & 0xFF);
    t = now_ns(); int64_t cnt = 0; for (int r = 0; r < 20; r++) { KEEP(buf); cnt += count_byte(buf, nb, 77); } row("count", t, MS, (double)cnt);
    uint64_t x = 88172645463325252ull;
    for (size_t i = 0; i < nb; i++) { next(&x); buf[i] = (uint8_t)((x & 1) * 77); }
    t = now_ns(); cnt = 0; for (int r = 0; r < 20; r++) { KEEP(buf); cnt += count_byte(buf, nb, 77); } row("count_random", t, MS, (double)cnt);
    const size_t np = 100000;
    P *ps = malloc(np * sizeof *ps);
    for (size_t i = 0; i < np; i++) ps[i] = (P){0.0f, 1.0f, 2.0f, 0.5f, 0.25f, 0.125f};
    t = now_ns(); for (int r = 0; r < 500; r++) { KEEP(ps); step(ps, np, 0.016f); } row("particles", t, MS, (double)ps[99999].x);
    volatile int64_t limit = 2000000;
    t = now_ns(); int64_t c = collatz(limit); row("collatz", t, MS, (double)c);
    int64_t *bs = calloc(6000, sizeof *bs);
    t = now_ns(); int64_t chk = 0;
    for (int r = 0; r < 3; r++) { for (int64_t i = 0; i < 6000; i++) bs[i] = (i * 7919) % 6007; KEEP(bs); bubble(bs, 6000); chk += bs[3000]; }
    row("bubble", t, MS, (double)chk);

    const size_t turns = 100000000;
    double *xs = malloc(4096 * sizeof *xs);
    for (size_t i = 0; i < 4096; i++) xs[i] = (double)(i & 255) * 0.001;
    double (*volatile two)(double) = want_two;
    double (*volatile three)(double) = want_three;
    double (*two_f)(double) = two, (*three_f)(double) = three;
    t = now_ns(); double g = 0.0; for (size_t i = 0; i < turns; i++) g += two_f(xs[i & 4095]); row("call_two_floats", t, (double)turns, g);
    t = now_ns(); g = 0.0; for (size_t i = 0; i < turns; i++) g += three_f(xs[i & 4095]); row("call_three_floats", t, (double)turns, g);
    V3 *vs = malloc(4097 * sizeof *vs);
    for (size_t i = 0; i < 4097; i++) vs[i] = (V3){1.0f, 2.0f, (float)((i / 3) & 1)};
    t = now_ns(); int64_t eq = 0; for (int r = 0; r < 4000; r++) { KEEP(vs); eq += same_records(vs, 4097); } row("record_equal", t, 4000.0 * 4096.0, (double)eq);
    t = now_ns(); eq = 0; for (int r = 0; r < 4000; r++) { KEEP(vs); eq += same_fields(vs, 4097); } row("fields_equal", t, 4000.0 * 4096.0, (double)eq);
    t = now_ns(); int64_t at = 0; for (int r = 0; r < 4000000; r++) { next(&x); at += find(a, 1024, (int64_t)(x % 7168)); } row("find_1024", t, 4e6, (double)at);
    t = now_ns(); cnt = 0; for (int r = 0; r < 20; r++) { KEEP(buf); cnt += count_word(buf, nb, 77); } row("count_word", t, MS, (double)cnt);
    t = now_ns(); uint64_t hs = 0; for (int r = 0; r < 20; r++) { KEEP(buf); hs += hash_word(buf, nb); } row("hash_word", t, MS, (double)(hs >> 11));
    uint8_t *ta = malloc(4104), *tb = malloc(4104);
    memset(ta, 97, 4104); memset(tb, 97, 4104); ta[4096] = 59; tb[4096] = 59;
    t = now_ns(); at = 0; for (int r = 0; r < 100000; r++) { KEEP(ta); at += find_word(ta + 1, 4096, 59); } row("find_word", t, MS, (double)at);
    t = now_ns(); int64_t alike = 0; for (int r = 0; r < 300000; r++) { KEEP(ta); KEEP(tb); if (same_word(ta + 1, tb + 1, 4093)) alike++; } row("same_word", t, MS, (double)alike);
    return 0;
}
