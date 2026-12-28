#include <emmintrin.h>

// Written with an instruction that stops the program where its place is no multiple of 16.
typedef struct { __m128i pair; long long next; } Aligned;

Aligned aligned(long long n) {
    Aligned made;
    made.pair = _mm_set1_epi64x(n);
    made.next = n + 1;
    return made;
}

int lies_right(const Aligned *at) { return ((unsigned long long)at & 15) == 0; }
