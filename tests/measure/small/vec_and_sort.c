// `examples/vec_and_sort.str` in C, for the sizes and build times of `tools/measure.py`: a list that
// grows, and the C library's `qsort`.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { int64_t *items; size_t len, room; } Vec;

static void push(Vec *v, int64_t x) {
    if (v->len == v->room) {
        v->room = v->room ? v->room * 2 : 8;
        v->items = realloc(v->items, v->room * sizeof *v->items);
        if (!v->items) abort();
    }
    v->items[v->len++] = x;
}
static int cmp_asc(const void *a, const void *b) { int64_t x = *(const int64_t *)a, y = *(const int64_t *)b; return (x > y) - (x < y); }
static int cmp_desc(const void *a, const void *b) { return cmp_asc(b, a); }
static void print_slice(const char *label, const int64_t *s, size_t n) {
    fputs(label, stdout);
    for (size_t i = 0; i < n; i++) printf("%s%lld", i ? ", " : "", s[i]);
    puts("");
}

int main(void) {
    Vec nums = {0};
    static const int64_t first[] = {42, 7, 99, -5, 18, 7, 3};
    for (size_t i = 0; i < 7; i++) push(&nums, first[i]);
    qsort(nums.items, nums.len, sizeof *nums.items, cmp_asc);
    print_slice("asc : ", nums.items, nums.len);
    qsort(nums.items, nums.len, sizeof *nums.items, cmp_desc);
    print_slice("desc: ", nums.items, nums.len);
    if (nums.len == 0) return 1;
    printf("popped last: %lld\n", nums.items[--nums.len]);
    free(nums.items);
    return 0;
}
