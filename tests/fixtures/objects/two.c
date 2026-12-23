#include "text.h"

int shared;
int two_counter = 1;
int two_adds(int n) { return shared + two_counter - 1 + n - 2; }
int two_text(char *out, int size, int n) { char part[32]; snprintf(part, sizeof part, "<%d>", n); strncpy(out, part, size); return (int)strlen(out); }
