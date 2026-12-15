#!/bin/sh
# Rebuild the test DLLs from their sources with clang (LLVM 17 or later, x86_64 Windows).
# cabi.dll needs no C runtime; eh.dll links the static C++ runtime for exceptions; cdata.obj
# is a plain C object for `strata link`.
# The built DLLs are checked in, so the tests run without clang.
set -e
cd "$(dirname "$0")"
MSYS_NO_PATHCONV=1 clang++ --target=x86_64-pc-windows-msvc -O1 -shared -nostdlib -fno-exceptions -fno-rtti \
    -fuse-ld=lld -Wl,/noentry -o cabi.dll cabi.cpp
clang++ --target=x86_64-pc-windows-msvc -O2 -shared -o eh.dll eh.cpp
clang --target=x86_64-pc-windows-msvc -O1 -c -fno-asynchronous-unwind-tables -o cdata.obj cdata.c
rm -f cabi.lib cabi.exp eh.lib eh.exp
