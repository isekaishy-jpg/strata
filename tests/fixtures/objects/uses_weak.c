int hook(int n);
extern int level;

int other_calls(int n) { return hook(n) * 3 + level; }
