// The C and C++ side of Strata's foreign-call tests: every way a struct crosses a call by
// value (direct, through a pointer, as a callback, as a COM method), variadic arguments, and
// narrow integers with undefined upper bits. Built without a C runtime; see build.sh.
#include <stdarg.h>

#define API extern "C" __declspec(dllexport)

struct Pt { int x, y; };                  // 8 bytes: passed and returned in a register
struct S8 { int a, b; };                  // 8 bytes
struct F2 { float x, y; };                // 8 bytes of floats: still an integer register
struct B16 { long long a, b; };           // 16 bytes: passed by address, returned via hidden pointer
struct B24 { long long a, b, c; };        // 24 bytes
struct Sm { unsigned char a, b, c; };     // 3 bytes: not a power of two, so by address

// ---- direct calls
API long long take_pt(Pt p) { return p.x * 1000LL + p.y; }
API long long take_b16(B16 b) { return b.a * 10 + b.b; }
API long long take_b24(B24 b) { return b.a * 100 + b.b * 10 + b.c; }
API long long take_sm(Sm s) { return s.a * 10000 + s.b * 100 + s.c; }
API long long take_mixed(int a, double b, int c, float d, long long e, double f) {
    return a * 100000 + (long long)(b * 1000) + c * 100 + (long long)(d * 10) + e + (long long)f;
}
API S8 ret_s8(int a, int b) { S8 s = {a, b}; return s; }
API F2 ret_f2(float x, float y) { F2 f = {x, y}; return f; }
API B16 ret_b16(long long a, long long b) { B16 r = {a, b}; return r; }
API B24 ret_b24(long long a) { B24 r = {a, a + 1, a + 2}; return r; }

// ---- variadic: doubles must be readable from integer registers too
API long long sum_var(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double t = 0;
    for (int i = 0; i < n; i++) t += va_arg(ap, double);
    va_end(ap);
    return (long long)(t * 10);
}

// ---- callbacks: C calls a function pointer it was given
API long long call_scalar(long long (*cb)(long long, double)) { return cb(3, 0.5); }
API long long call_pt(long long (*cb)(Pt)) { Pt p = {5, 6}; return cb(p); }
API long long call_b16(long long (*cb)(B16)) { B16 b = {7, 8}; return cb(b); }
API long long call_ret_s8(S8 (*cb)(int, int)) { S8 s = cb(1, 2); return s.a * 10 + s.b; }
API long long call_ret_b16(B16 (*cb)(long long)) { B16 b = cb(4); return b.a * 10 + b.b; }

// ---- a COM-style object: C++ virtual methods, the MSVC member-function convention
struct IThing {
    virtual long long __stdcall add_pt(Pt p) = 0;
    virtual S8 __stdcall get_s8() = 0;          // member functions return every struct via a pointer after `this`
    virtual B16 __stdcall get_b16() = 0;
    virtual double __stdcall scale(double x) = 0;
    virtual long long __stdcall take_b16(B16 b) = 0;
};
struct Thing : IThing {
    long long k = 3;
    long long __stdcall add_pt(Pt p) override { return k * 1000000 + p.x * 1000 + p.y; }
    S8 __stdcall get_s8() override { S8 s = {(int)k, 9}; return s; }
    B16 __stdcall get_b16() override { B16 b = {k, 11}; return b; }
    double __stdcall scale(double x) override { return x * k; }
    long long __stdcall take_b16(B16 b) override { return b.a * 100 + b.b + k; }
};
static Thing the_thing;
API IThing* make_thing() { return &the_thing; }


// C++ calling a COM-style object it did not make: the vtable may come from Strata.
API long long use_thing(IThing* t) {
    Pt p = {1, 2};
    S8 s = t->get_s8();
    B16 b = t->get_b16();
    B16 q = {4, 5};
    return t->add_pt(p) + s.a * 10 + s.b + b.a * 100 + b.b + (long long)(t->scale(2.0)) + t->take_b16(q);
}

// ---- narrow integers: the caller or callee may leave a register's upper bits undefined
typedef long long i64;
// Results whose upper bits are garbage: the value is in the low bits only.
API int ret_i32_dirty() { int r; __asm__ volatile("movabsq $0x77777777FFFFFFFB, %%rax" : "=a"(r)); return r; }   // -5
API unsigned char ret_bool_dirty() { unsigned char r; __asm__ volatile("movabsq $0x7777777777777701, %%rax" : "=a"(r)); return r; } // 1
API short ret_i16_dirty() { short r; __asm__ volatile("movabsq $0x777777777777FFF0, %%rax" : "=a"(r)); return r; } // -16

// Arguments read as the narrow type: echo back what the callee saw.
API i64 echo_i32(int v) { return (i64)v; }
API i64 echo_u8(unsigned char v) { return (i64)v; }

// Callbacks given arguments with garbage upper bits.
typedef i64 (*cb_i32)(int);
typedef i64 (*cb_u8)(unsigned char);
API i64 call_i32_dirty(cb_i32 cb) {
    i64 r;
    __asm__ volatile("movabsq $0x77777777FFFFFFFB, %%rcx\n\tsubq $40, %%rsp\n\tcallq *%1\n\taddq $40, %%rsp"
                     : "=a"(r) : "r"(cb) : "rcx", "rdx", "r8", "r9", "r10", "r11", "memory");
    return r;
}
API i64 call_u8_dirty(cb_u8 cb) {
    i64 r;
    __asm__ volatile("movabsq $0x7777777777777703, %%rcx\n\tsubq $40, %%rsp\n\tcallq *%1\n\taddq $40, %%rsp"
                     : "=a"(r) : "r"(cb) : "rcx", "rdx", "r8", "r9", "r10", "r11", "memory");
    return r;
}

// ---- exported data, imported by Strata with `extern "cabi.dll" var`
API int counter = 41;
API Pt origin = {3, 4};
API double scale = 2.5;
API long long table[4] = {10, 20, 30, 40};
API const char* greeting = "hello";
static i64 twice(i64 v) { return v * 2; }
API i64 (*hook)(i64) = twice;
API int bump(void) { return ++counter; }
API long long origin_sum(void) { return origin.x * 100 + origin.y; }
API void* counter_addr(void) { return &counter; }
API i64 call_hook(i64 v) { return hook(v); }
API double scaled(double v) { return v * scale; }
API long long table_sum(void) { return table[0] + table[1] + table[2] + table[3]; }

// Floating point without a C runtime needs this marker.
extern "C" int _fltused = 0;
