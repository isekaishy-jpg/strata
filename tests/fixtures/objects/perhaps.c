// Names that may be defined nowhere, and are 0 then: a function, a variable, and one in a table.
__attribute__((weak)) extern int hook(int n);
__attribute__((weak)) extern int nowhere(int n);
__attribute__((weak)) extern int number;

static int (*const table[2])(int) = { hook, nowhere };

int perhaps(int n) {
    int found = n;
    if (hook) found += hook(n);
    if (&number) found += number;
    for (int i = 0; i < 2; i++) found = found * 10 + (table[i] != 0);
    return found;
}
