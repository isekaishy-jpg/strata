/* What a C compiler asks of a linker, in as few lines as show it. Built into one.*.obj and two.*.obj, which
   the tests join with Strata programs: how is in README.md. */
#include "text.h"
#include <stdlib.h>
#include <windows.h>

#ifdef _MSC_VER
#define THREAD __declspec(thread)
#define APART __declspec(noinline)
#else
#define THREAD _Thread_local
#define APART __attribute__((noinline))
#endif

int shared;                       /* `common` in a compiler that makes such: two.c has it too */
extern int two_counter;
int two_adds(int n);

static THREAD int mine = 5;
static int big_zeros[100000];

typedef int (*callback)(int);

/* Pointers in read-only data. */
static const char *const names[] = {"zero", "one", "two", "three"};
const char *c_name(int n) { return names[n & 3]; }

/* An array on the stack is checked by a cookie; `snprintf` is code in a header, which two.c has as well. */
int c_text(char *out, int size, double x, int n) {
    char part[64];
    snprintf(part, sizeof part, "%.3f and %d", x, n);
    strncpy(out, part, size);
    return (int)strlen(out);
}

/* A frame larger than a page, which is probed. */
int c_deep(int n) {
    volatile char room[40000];
    for (int i = 0; i < (int)sizeof room; i += 1000) room[i] = (char)n;
    return room[39000] + room[1000];
}

int c_calls(callback f, int n) { return f(n) + f(n + 1); }

static int by_size(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }
void c_sorts(int *at, int n) { qsort(at, n, sizeof *at, by_size); }

/* A loop the compiler uses wide registers for, and floating point. */
float c_sum(const float *at, int n) {
    float sum = 0;
    for (int i = 0; i < n; i++) sum += at[i] * 0.5f;
    return sum;
}

int c_thread(int add) { return mine += add; }
int c_zeros(void) { int sum = 0; for (int i = 0; i < 100000; i++) sum += big_zeros[i]; big_zeros[7]++; return sum; }
int c_shared(void) { shared = 40; two_counter += 2; return two_adds(2); }

/* Where the program begins, by the name Microsoft's linker gives it. */
extern IMAGE_DOS_HEADER __ImageBase;
int c_magic(void) { return __ImageBase.e_magic; }

/* Windows' own exceptions, which MSVC's C catches. */
#ifdef _MSC_VER
int c_catches(int *at) {
    __try { return *at; } __except (EXCEPTION_EXECUTE_HANDLER) { return -7; }
}
#else
int c_catches(int *at) { return at ? *at : -7; }
#endif

/* A crash, two calls down. */
APART int c_breaks(int *at) { return *at + 1; }
APART int c_leads(int *at) { return c_breaks(at) * 2; }

/* Writes past an array on its stack, where the check of the cookie stops it. */
APART void c_overruns(int n) { char few[16]; memset(few, 1, n); OutputDebugStringA(few); }

/* The cookie itself, which Windows sets anew each time a program starts. */
extern uintptr_t __security_cookie;
unsigned long long c_cookie(void) { return __security_cookie; }
