#!/usr/bin/env python
"""Extract the dr_mp3 constant tables from miniaudio.h (0.11.26) and emit Strata source.

usage: python gen_mp3_tables.py <miniaudio.h> [<kit/audio/mp3.str>]

With one argument the generated block is printed. With two, the block between the
`// BEGIN GENERATED TABLES` and `// END GENERATED TABLES` markers of mp3.str is replaced.
Floats are emitted as the shortest decimal that round-trips through binary32 (numpy), and
`g_deq_L12` is recomputed in float32 exactly as the C `9.53674316e-07f/x` does.
"""
import re
import sys
import numpy as np

src = open(sys.argv[1], encoding="utf-8", errors="replace").read()
# Restrict to the dr_mp3 implementation.
beg = src.index("static unsigned ma_dr_mp3_hdr_bitrate_kbps")
end = src.index("MA_API void ma_dr_mp3dec_init", beg)
body = src[beg:end]


def grab(name):
    m = re.search(r"static const [a-z_0-9]+ +(?:\*)?" + re.escape(name) + r"\s*(\[[^=]*\])\s*=\s*\{", body)
    if not m:
        raise SystemExit("table not found: " + name)
    i = m.end()
    depth = 1
    j = i
    while depth:
        c = body[j]
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
        j += 1
    text = body[i : j - 1]
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return text


def nums(text, is_float):
    toks = re.findall(r"-?\d+\.\d*(?:e[-+]?\d+)?f?|-?\d*\.\d+(?:e[-+]?\d+)?f?|-?\d+(?:e[-+]?\d+)?f?", text)
    out = []
    for t in toks:
        t = t.rstrip("f")
        if is_float:
            out.append(np.float32(float(t)) if False else np.float32(t))
        else:
            out.append(int(t))
    return out


def fmt_f32(v):
    s = repr(np.float32(v))
    # numpy >= 2 prints np.float32(...)? use str()
    s = str(np.float32(v))
    if "e" not in s and "." not in s:
        s += ".0"
    if "." not in s.split("e")[0]:
        s = s.replace("e", ".0e")
    return s


def emit(sname, stype, vals, doc, per_line=16):
    n = len(vals)
    lines = []
    for k in range(0, n, per_line):
        chunk = vals[k : k + per_line]
        if stype == "f32":
            lines.append("    " + ", ".join(fmt_f32(v) for v in chunk) + ",")
        else:
            lines.append("    " + ", ".join(str(int(v)) for v in chunk) + ",")
    return "/// %s\nlet %s: [%d]%s = [\n%s\n]\n" % (doc, sname, n, stype, "\n".join(lines))


out = []
def tab_int(cname, sname, stype, doc, expect=None, pad=None):
    if pad:
        rows = re.findall(r"\{([^{}]*)\}", grab(cname))
        v = []
        for r in rows:
            rv = nums(r, False)
            v += rv + [0] * (pad - len(rv))
    else:
        v = nums(grab(cname), False)
    if expect is not None and len(v) != expect:
        raise SystemExit("%s: got %d values, expected %d" % (cname, len(v), expect))
    out.append(emit(sname, stype, v, doc))

def tab_flt(cname, sname, doc, expect=None):
    v = nums(grab(cname), True)
    if expect is not None and len(v) != expect:
        raise SystemExit("%s: got %d values, expected %d" % (cname, len(v), expect))
    out.append(emit(sname, "f32", v, doc))

tab_int("halfrate", "HALFRATE", "u8", "`halfrate[mpeg1][layer - 1][bitrate]`, flattened (2 x 3 x 15).", 90)
# The three band-width tables are emitted as one `SFB` table so that a "pointer into a table"
# (`gr_info->sfbtab`) becomes a plain integer offset: long rows are 23 wide at 0, short rows are
# 40 wide at SFB_SHORT, mixed rows are 40 wide at SFB_MIXED.
def rows(cname, pad):
    v = []
    for r in re.findall(r"\{([^{}]*)\}", grab(cname)):
        rv = nums(r, False)
        v += rv + [0] * (pad - len(rv))
    return v
sl, ss, sm = rows("g_scf_long", 23), rows("g_scf_short", 40), rows("g_scf_mixed", 40)
assert len(sl) == 8 * 23 and len(ss) == 8 * 40 and len(sm) == 8 * 40
out.append(emit("SFB", "u8", sl + ss + sm, "Scale factor band widths: long 8 x 23, short 8 x 40 at SFB_SHORT, mixed 8 x 40 at SFB_MIXED (rows zero padded as in C)."))
out.append("let SFB_SHORT: i64 = %d\nlet SFB_MIXED: i64 = %d\n" % (len(sl), len(sl) + len(ss)))
tab_int("g_scf_partitions", "SCF_PARTITIONS", "u8", "Scale factor partitions, 3 x 28.", 3 * 28)
tab_int("g_scfc_decode", "SCFC_DECODE", "u8", "MPEG-1 scalefac_compress decode.", 16)
tab_int("g_mod", "MOD6", "u8", "MPEG-2 scalefac_compress moduli, 6 x 4.", 24)
tab_int("g_preamp", "PREAMP", "u8", "Preflag amplification.", 10)
tab_flt("g_expfrac", "EXPFRAC", "2^(-n/4) factors for `L3_ldexp_q2`.", 4)
tab_flt("ma_dr_mp3_g_pow43", "POW43", "x^(4/3) for small x, with 16 negative entries in front.", 145)
tab_int("tabs", "HUFF_TABS", "i16", "Huffman codebooks (all tables concatenated).")
tab_int("tab32", "HUFF_TAB32", "u8", "Count1 table A.", 28)
tab_int("tab33", "HUFF_TAB33", "u8", "Count1 table B.", 16)
tab_int("tabindex", "HUFF_INDEX", "i16", "Start of each big-value table inside `HUFF_TABS`.", 32)
tab_int("g_linbits", "LINBITS", "u8", "Linbits per big-value table.", 32)
tab_flt("g_pan", "PAN", "MPEG-1 intensity stereo pan ratios.", 14)
tab_flt("g_aa", "AA", "Alias reduction coefficients: 8 cs then 8 ca.", 16)
tab_flt("g_twid9", "TWID9", "IMDCT-36 twiddles.", 18)
tab_flt("g_twid3", "TWID3", "IMDCT-12 twiddles.", 6)
tab_flt("g_mdct_window", "MDCT_WINDOW", "IMDCT windows: normal (0) and stop (1), 2 x 18.", 36)
tab_flt("g_sec", "SEC", "DCT-II secant factors.", 24)
tab_flt("g_win", "SYNTH_WIN", "Polyphase synthesis window (integral values, stored as float as in C).", 240)
tab_int("g_bitalloc_code_tab", "BITALLOC_CODE", "u8", "Layer 1/2 bit allocation code tables.", 7 * 16 - 8 - 12 + 0 if False else None)

# g_deq_L12: DQ(x) = 9.53674316e-07f/x, 7.56931807e-07f/x, 6.00777173e-07f/x for x in this list.
xs = [3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535, 3, 5, 9]
deq = []
for x in xs:
    for c in ("9.53674316e-07", "7.56931807e-07", "6.00777173e-07"):
        deq.append(np.float32(c) / np.float32(x))
out.append(emit("DEQ_L12", "f32", deq, "Layer 1/2 dequantizer scales, 18 x 3 (computed in binary32 as the C does)."))

text = "// BEGIN GENERATED TABLES (kit/tests/fixtures/audio/gen_mp3_tables.py)\n" + "\n".join(out) + "// END GENERATED TABLES\n"

if len(sys.argv) > 2:
    path = sys.argv[2]
    cur = open(path, encoding="utf-8").read()
    a = cur.index("// BEGIN GENERATED TABLES")
    b = cur.index("// END GENERATED TABLES") + len("// END GENERATED TABLES\n")
    open(path, "w", encoding="utf-8", newline="\n").write(cur[:a] + text + cur[b:])
    print("updated", path)
else:
    sys.stdout.write(text)
