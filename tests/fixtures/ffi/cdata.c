// Data and a function defined in a C object file, for `extern "obj" var` joined by `strata link`.
// Built with clang -c (see build.sh); the object is checked in. Its `.data` is 24 bytes, so an
// object placed after it lands 16-byte aligned only if the linker honours section alignment;
// `obj_zero` has no initializer and so lives in `.bss`, which has no bytes in the file.
struct Pt { int x, y; };
int obj_counter = 7;
struct Pt obj_pt = {5, 6};
long long obj_wide = 11;
long long obj_zero[2];
long long obj_get(void) { return obj_counter * 100 + obj_pt.x * 10 + obj_pt.y + obj_zero[1] * 1000; }
