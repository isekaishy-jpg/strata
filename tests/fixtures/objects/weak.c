// One to use where no other object file has its own.
__attribute__((weak)) int hook(int n) { return n + 1; }
__attribute__((weak)) int level = 5;

int weak_calls(int n) { return hook(n) * 2 + level; }
