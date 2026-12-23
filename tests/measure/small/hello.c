// `examples/hello.str` in C, for the sizes and build times of `tools/measure.py`.
#include <stdint.h>
#include <stdio.h>

typedef struct { int64_t x, y; } Vec2;

static Vec2 add(Vec2 a, Vec2 b) { return (Vec2){a.x + b.x, a.y + b.y}; }
static int64_t dot(Vec2 a, Vec2 b) { return a.x * b.x + a.y * b.y; }

int main(void) {
    puts("Hello from Strata on native Windows x86_64!");
    Vec2 a = {3, 4}, b = {10, 20}, c = add(a, b);
    printf("a.add(b) = (%lld, %lld)\n", c.x, c.y);
    printf("a.dot(b) = %lld\n", dot(a, b));
    puts("Goodbye from defer!");
    return 0;
}
