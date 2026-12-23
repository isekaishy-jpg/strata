"""Ask LLVM's assembler, through `rustc`, whether it writes the bytes `src/codegen/vex.rs` does.

    python tools/check/vex.py

The unit test of `vex.rs` writes the text and bytes of every instruction of the newer family in
every form it has; the same text is assembled here and the bytes compared. A few pairs may
differ and mean the same (a register copy named from the other end, `vmovq` between memory and
a vector register, and `vpextrw` to a register, which have two encodings each): those are named in SAME. At the end it prints the
number of forms and the digest the test pins.
"""

import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# What LLVM writes another way, meaning the same.
SAME = [r"vmov(aps|ups|upd) ymm4, ymm14$", r"vmovaps ymm14, ymm4$", r"vmovaps [xy]mm\d+, [xy]mm\d+$", r"vmovq xmm\d+, \[", r"vmovq \[", r"vpextrw r?\w+, xmm"]


def main():
    with tempfile.TemporaryDirectory(prefix="strata_vex_") as work:
        return compare(work)


def compare(work):
    listing = os.path.join(work, "forms.txt")
    tested = subprocess.run(["cargo", "test", "--release", "--lib", "codegen::vex"], cwd=ROOT, env=dict(os.environ, STRATA_VEX_FORMS=listing), capture_output=True, encoding="utf-8", errors="replace")
    if not os.path.exists(listing):
        sys.exit("the unit test of vex.rs wrote no forms:\n" + (tested.stdout + tested.stderr)[-2000:])
    text = open(listing, encoding="utf-8").read()
    forms = [line.rsplit(" | ", 1) for line in text.splitlines()]
    # LLVM wants the width of a general operand in memory.
    asm = [f"vx{i}: " + (t.replace("[", "qword ptr [") if t.startswith("vcvtsi2") else t) for i, (t, _) in enumerate(forms)]
    table = "".join(f"  .quad vx{i}\n" for i in range(len(forms))) + "  .quad vx_end\n"
    source = os.path.join(work, "forms.rs")
    with open(source, "w", encoding="utf-8") as f:
        f.write('use std::arch::global_asm;\nglobal_asm!(r#"\n.globl vx_table\nvx_table:\n' + table + "\n".join(asm) + '\nvx_end: ret\n"#);\n'
                'unsafe extern "C" { static vx_table: u64; }\nfn main() { unsafe { let t = &raw const vx_table; for i in 0..' + str(len(forms)) +
                ' { let (a, b) = (*t.add(i) as *const u8, *t.add(i + 1) as *const u8);\n'
                'let s: Vec<String> = (0..b.offset_from(a)).map(|k| format!("{:02X}", *a.offset(k))).collect(); println!("{}", s.join(" ")); } } }\n')
    exe = os.path.join(work, "forms.exe")
    built = subprocess.run(["rustc", source, "-o", exe], capture_output=True, encoding="utf-8", errors="replace")
    if built.returncode:
        sys.exit(built.stderr[:4000])
    theirs = subprocess.run([exe], capture_output=True, encoding="utf-8", errors="replace").stdout.splitlines()
    if len(theirs) != len(forms):
        sys.exit(f"LLVM's bytes of {len(theirs)} forms, of {len(forms)}: the program that lists them stopped before its end")
    wrong = [(t, ours, llvm) for (t, ours), llvm in zip(forms, theirs) if ours != llvm and not any(re.match(p, t) for p in SAME)]
    for t, ours, llvm in wrong:
        print(f"{t}\n    here {ours}\n    LLVM {llvm}")
    digest = 0xCBF29CE484222325
    for b in text.encode():
        digest = (digest ^ b) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    print(f"{len(forms)} forms, {len(wrong)} wrong; pin ({len(forms)}, 0x{digest:016X})")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
