"""Compare the checked-in Vulkan ABI with an independent x64 SDK header compilation.
Run from an x64 MSVC developer prompt with VULKAN_SDK set.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from gen_vk import ROOT, SDK, XML, PIN, Registry, decl, ident, members, name, sha256

HEADERS = {
    "vulkan_core.h": "944cd8f81d98e94999c7353dd632f73be471f2da95afecbc7d9ffe0ad5295deb",
    "vulkan_win32.h": "9dc4d69efa98e5d2b94458c60861b963ab5fe18b7af6be20ec7e6c020086c1d5",
    "vk_platform.h": "1fc08c530b46e587295aafb19493eb9d434e963f7e48d3a323adbee06f59976c",
}


def expressions(reg):
    for n in sorted(reg.used):
        e = reg.types[n]
        if e.get("category") in ("include", "define"):
            continue
        yield f"sizeof({n})", f"sizeof(vk.{n})"
        yield f"__alignof({n})", f"alignof(vk.{n})"
        if e.get("category") in ("struct", "union"):
            for m in members(e):
                if not decl(m)[3]:
                    yield f"offsetof({n}, {name(m)})", f"offsetof(vk.{n}, {ident(name(m))})"
    for n, (t, _) in sorted(reg.constants.items()):
        if t not in ("str", "f32"):
            yield n, f"vk.{n} as i64"


def check(reg, work, sdk, compiler):
    pairs = list(expressions(reg))
    c = ['#define VK_USE_PLATFORM_WIN32_KHR', '#include <vulkan/vulkan.h>',
         '#include <stddef.h>', '#include <stdio.h>', 'static const uint64_t values[] = {']
    c.extend(f"    (uint64_t)({expr})," for expr, _ in pairs)
    c.extend(["};", "int main(void) {",
              '    for (size_t i=0; i<sizeof(values)/sizeof(*values); ++i) printf("%llu\\n", values[i]);',
              "    return 0;", "}"])
    (work / "layout.cpp").write_text("\n".join(c), encoding="utf-8")
    subprocess.run(["cl", "/nologo", "/W3", "/WX", "/I" + str(sdk / "Include"),
                    "layout.cpp", "/Fe:layout.exe"], cwd=work, check=True)
    expected = subprocess.check_output([work / "layout.exe"], encoding="utf-8", errors="replace").splitlines()
    if len(expected) != len(pairs):
        raise RuntimeError("incomplete output from C")
    lines = ["use kit.vk.api as vk", "use std.io", f"let values: [{len(pairs)}]u64 = ["]
    lines.extend(f"    ({expr}) as u64," for _, expr in pairs)
    lines.extend(["]", "up fn main() -> i64 {", "    loop i in 0..values.len {",
                  "        io.println_i64(values[i] as i64)", "    }", "    return 0", "}"])
    (work / "layout.str").write_text("\n".join(lines), encoding="utf-8")
    subprocess.run([compiler, "build", work / "layout.str", "-o", work / "compare.exe"], check=True)
    actual = subprocess.check_output([work / "compare.exe"], encoding="utf-8", errors="replace").splitlines()
    errors = [f"{expr}: C {a}, Strata {b}" for (expr, _), a, b in zip(pairs, expected, actual, strict=True)
              if int(a) != int(b) % (1 << 64)]
    if errors:
        raise SystemExit("\n".join(errors[:24]) + f"\n{len(errors)} differences")
    print(f"Verified {len(pairs)} sizes, alignments, field offsets and integer constants.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, default=os.environ.get("VULKAN_SDK"))
    parser.add_argument("--compiler", type=Path, default=ROOT / "target/release/strata.exe")
    args = parser.parse_args()
    if not args.sdk:
        parser.error(f"set VULKAN_SDK or pass --sdk for {SDK}")
    for path, digest in [(XML, PIN), *(("Include/vulkan/" + k, v) for k, v in HEADERS.items())]:
        if sha256((args.sdk / path).read_bytes()).hexdigest() != digest:
            parser.error(f"{path} differs from SDK {SDK}")
    with tempfile.TemporaryDirectory() as folder:
        check(Registry((args.sdk / XML).read_bytes()), Path(folder), args.sdk.resolve(), args.compiler.resolve())
