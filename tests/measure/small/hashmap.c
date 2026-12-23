// `examples/hashmap.str` in C, for the sizes and build times of `tools/measure.py`. C has no map of its
// own: this one is what the program needs, open addressing over FNV-1a, growing at three quarters.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { const char *key; int64_t value; } Slot;
typedef struct { Slot *slots; size_t room, len; } Map;

static Slot *place(const Map *m, const char *key) {
    uint64_t h = 0xcbf29ce484222325;
    for (const char *c = key; *c; c++) h = (h ^ (uint8_t)*c) * 0x100000001b3;
    size_t i = h & (m->room - 1);
    while (m->slots[i].key && strcmp(m->slots[i].key, key) != 0) i = (i + 1) & (m->room - 1);
    return &m->slots[i];
}
static void insert(Map *m, const char *key, int64_t value) {
    if (m->len * 4 >= m->room * 3) {
        Map bigger = {calloc(m->room ? m->room * 2 : 8, sizeof(Slot)), m->room ? m->room * 2 : 8, m->len};
        if (!bigger.slots) abort();
        for (size_t i = 0; i < m->room; i++) if (m->slots[i].key) *place(&bigger, m->slots[i].key) = m->slots[i];
        free(m->slots);
        *m = bigger;
    }
    Slot *s = place(m, key);
    if (!s->key) { s->key = key; m->len++; }
    s->value = value;
}
static int64_t get(const Map *m, const char *key, int64_t otherwise) {
    const Slot *s = place(m, key);
    return s->key ? s->value : otherwise;
}

int main(void) {
    Map scores = {0};
    insert(&scores, "alice", 95);
    insert(&scores, "bob", 82);
    insert(&scores, "charlie", 77);
    insert(&scores, "bob", 91);
    int64_t alice = get(&scores, "alice", -1), bob = get(&scores, "bob", -1), missing = get(&scores, "nobody", -1);
    printf("alice=%lld bob=%lld missing=%lld rank=%s\n", alice, bob, missing, bob > 90 ? "high" : "low");
    printf("len=%zu\n", scores.len);
    free(scores.slots);
    return 0;
}
