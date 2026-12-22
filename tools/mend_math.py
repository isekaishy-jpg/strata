"""Mends programs for std.math's one name for each operation (docs/math.md).

    python -I tools/mend_math.py FILE_OR_FOLDER...   # .str files, and Strata inside .rs and .md

Each `math.sin_f32(x)` becomes `math.sin(x)`, `math.abs_f64` and `math.abs_i64` `math.abs`,
`math.pow_f64` `math.pow`, `math.pow_i64` `math.ipow`, the `fast_` forms that went their default,
`INF_F32` and `NAN_F32` `INF` and `NAN`, `EPSILON_F32`, `MAX_F32` and `MIN_POSITIVE_F32` the
functions of the type, and `math.popcnt`, `ctz` and `clz` the same in `std.bits`, which is
imported where it was not. `math` is whatever name the file gives `std.math`. A program's own
function of one of these names is left alone: only names after `math.` change. What it changed is
printed; what it could not decide (a NaN through `min`, `max` and `clamp` where they gave their
second argument) is for the reader.
"""
import os
import re
import sys

FLOAT = """sqrt trunc floor ceil round round_even is_nan is_inf is_finite sign_bit copysign frexp ldexp fmod fma
sin cos tan exp exp2 expm1 ln log2 log10 log1p atan atan2 asin acos sinh cosh tanh asinh acosh atanh cbrt hypot
lerp abs min max clamp""".split()
RENAME = {}
for n in FLOAT:
    RENAME[n + "_f32"] = n
for n in ("abs", "min", "max", "clamp"):
    RENAME[n + "_f64"] = n
    RENAME[n + "_i64"] = n
RENAME.update({"pow_f64": "pow", "pow_f32": "pow", "pow_i64": "ipow",
               "fast_exp": "exp", "fast_ln": "ln", "fast_pow": "pow", "fast_atan2": "atan2",
               "fast_sin": "sin", "fast_cos": "cos", "fast_tan": "tan",
               "fast_sin_f32": "sin", "fast_cos_f32": "cos", "fast_tan_f32": "tan", "fast_exp_f32": "exp",
               "fast_ln_f32": "ln", "fast_pow_f32": "pow", "fast_atan_f32": "atan", "fast_atan2_f32": "atan2",
               "INF_F32": "INF", "NAN_F32": "NAN", "EPSILON_F32": "epsilon[f32]()", "MAX_F32": "max_of[f32]()",
               "MIN_POSITIVE_F32": "min_positive[f32]()"})
COUNTS = ("popcnt", "ctz", "clz")


def mend(text, std_file=False):
    aliases = set(re.findall(r"\buse std\.math as (\w+)", text))
    if re.search(r"\buse std\.math\b(?! as)", text):
        aliases.add("math")
    if not aliases:
        return text, 0
    n = 0
    names = sorted(RENAME, key=len, reverse=True)
    for a in sorted(aliases):
        num = r"\s*-?\d+(?:\.\d+)?(?:e-?\d+)?\s*"
        pat = re.compile(r"\b%s\.(%s)\b(\((?:%s,)*%s\))?" % (re.escape(a), "|".join(names), num, num))

        def one(m):
            new = a + "." + RENAME[m.group(1)]
            args = m.group(2) or ""
            # `math.ln_f32(10.0)` was an f32; `math.ln(10.0)` alone would be an f64.
            if m.group(1).endswith("_f32") and args:
                args = re.sub(r"\((\s*)(-?[\d.e-]+)", lambda k: "(" + k.group(1) + k.group(2) + " as f32", args, count=1)
            return new + args
        text, k = pat.subn(one, text)
        n += k
        counts = re.compile(r"\b%s\.(%s)\b" % (re.escape(a), "|".join(COUNTS)))
        if counts.search(text):
            b = re.findall(r"\buse std\.bits as (\w+)", text)
            if b:
                bname = b[0]
            elif re.search(r"\buse std\.bits\b(?! as)", text):
                bname = "bits"
            else:
                # A name the file does not use for anything else.
                bname = next(c for c in ("bits", "bitops", "std_bits") if not re.search(r"\b%s\b" % c, text))
                line = "use std.bits" + ("" if bname == "bits" else " as " + bname)
                text = re.sub(r"(\buse std\.math\b[^\n]*\n)", r"\1" + line + "\n", text, count=1)
            text, k = counts.subn(lambda m: bname + "." + m.group(1), text)
            n += k
    return text, n


def main():
    for root in sys.argv[1:]:
        paths = [root] if os.path.isfile(root) else [os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs]
        for p in paths:
            if not p.endswith((".str", ".rs", ".md")):
                continue
            raw = open(p, "rb").read().decode("utf-8")
            text, n = mend(raw)
            if n:
                open(p, "wb").write(text.encode("utf-8"))
                print(f"{p}: {n}")


if __name__ == "__main__":
    main()
