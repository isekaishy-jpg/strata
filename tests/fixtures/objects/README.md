# What a C compiler asks of a linker

`one.c` and `two.c`, built by two compilers, for the tests that join them with Strata programs
(`test_object_files_*` in `tests/integration.rs`). The built files are kept so that the tests run where
there is no C compiler. Built again, after a change, in this folder:

```
cl /nologo /c /O2 /Foone.msvc.obj one.c
cl /nologo /c /O2 /Fotwo.msvc.obj two.c
zig cc -c -O2 -g0 -fcommon -fno-sanitize=undefined one.c -o one.zig.obj
zig cc -c -O2 -g0 -fcommon -fno-sanitize=undefined two.c -o two.zig.obj
```

and `weak.c`, `uses_weak.c`, `strong.c`, `perhaps.c` and `aligned.c` as the last two are. MSVC has no weak functions.

They were made by MSVC 19.44 and zig 0.17.1.
