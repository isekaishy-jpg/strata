"""Extract the A-law and mu-law tables from miniaudio.h (dr_wav) and rewrite the marked
block in kit/audio/wav.str.  Usage: python gen_wav_tables.py path/to/miniaudio.h"""
import re, sys, pathlib

src = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
out = []
for cname, sname in (("ma_dr_wav_gAlawTable", "ALAW_TABLE"), ("ma_dr_wav_gMulawTable", "MULAW_TABLE")):
    m = re.search(r"static const unsigned short " + cname + r"\[256\] = \{(.*?)\};", src, re.S)
    vals = re.findall(r"0x[0-9A-Fa-f]{4}", m.group(1))
    assert len(vals) == 256
    out.append(f"let {sname}: [256]u16 = [")
    for i in range(0, 256, 16):
        out.append("    " + ", ".join(vals[i:i + 16]) + ",")
    out.append("]")
block = "// BEGIN GENERATED TABLES (gen_wav_tables.py)\n" + "\n".join(out) + "\n// END GENERATED TABLES"
dst = pathlib.Path(__file__).resolve().parents[3] / "kit" / "audio" / "wav.str"
text = dst.read_text(encoding="utf-8")
text = re.sub(r"// BEGIN GENERATED TABLES.*?// END GENERATED TABLES", lambda _: block, text, flags=re.S)
dst.write_text(text, encoding="utf-8", newline="\n")
print("ok")
