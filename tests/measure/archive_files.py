"""Whether `kit.compress` extracts what other programs put into archives, and they what it puts there. From the repository's folder:

    python tests/measure/archive_files.py [strata.exe] [kind]

It makes a folder of files, has whatever is on this machine (7-Zip, Windows' own tar and PowerShell, GNU tar, Python) make archives of it in
all their variants, and has `archive_files.str` extract them; and what that makes the others extract. A program that is not there is passed
over, and named. It ends with 1 if a file or a folder differs."""
import concurrent.futures, os, random, shutil, subprocess, sys, tarfile, tempfile, zipfile
import old_archives, windows_images

SEVEN = shutil.which("7z") or r"C:\Program Files\7-Zip\7z.exe"
BSD = r"C:\Windows\System32\tar.exe"
MAKECAB, EXPAND = r"C:\Windows\System32\makecab.exe", r"C:\Windows\System32\expand.exe"
GNU = r"C:\Program Files\Git\usr\bin\tar.exe"
PASSWORD = "pass word"
# Windows' own maker of discs. `$env:KINDS`: 1 is ISO 9660, 2 Joliet, 4 UDF; `$env:UDF`: which of its versions.
DISC = r"""$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition 'using System; using System.IO; using System.Runtime.InteropServices.ComTypes; public static class Save { public static void To(object o, string p) {
 var s = (IStream)o; var b = new byte[1 << 20]; var n = System.Runtime.InteropServices.Marshal.AllocHGlobal(4); using (var f = File.Create(p)) while (true) { s.Read(b, b.Length, n);
 int k = System.Runtime.InteropServices.Marshal.ReadInt32(n); if (k == 0) break; f.Write(b, 0, k); } } }'
$i = New-Object -ComObject IMAPI2FS.MsftFileSystemImage; $i.FileSystemsToCreate = [int]$env:KINDS; $i.FreeMediaBlocks = 1000000
if ($env:UDF) { $i.UDFRevision = [int]$env:UDF }; $i.VolumeName = 'TEST'; $i.Root.AddTree($env:SRC, $false); [Save]::To($i.CreateResultImage().ImageStream, $env:TO)"""
ENV = dict(os.environ, MSYS2_ARG_CONV_EXCL="*", LC_ALL="C.UTF-8")

def run(*a, cwd=None):
    r = subprocess.run(a, cwd=cwd, capture_output=True, env=ENV)
    if r.returncode: raise RuntimeError(f"{os.path.basename(a[0])}: {(r.stderr or r.stdout)[-300:]!r}")

def tree(d):
    "Something of everything: empty, small, large, noise, names of all sorts and lengths, folders with nothing in them."
    R = random.Random(5)
    words = [bytes(R.choices(b"abcdefghijklmnopqrstuvwxyz", k=R.randint(1, 9))) for _ in range(2000)]
    text = lambda n: b" ".join(R.choices(words, k=n // 6 + 1))[:n]
    files = {"empty": b"", "one": b"x", "text.txt": text(70000), "large.bin": text(1500000) + R.randbytes(200000) + bytes(900000),
             "noise.bin": R.randbytes(300000), "a folder/with a space.txt": text(500), "deep/er/and/deeper/still.txt": text(3000),
             "grüße/häuser €.txt": text(100), "名前/テスト.txt": text(77), "x" * 120: text(10), ("long/" * 30) + "y" * 60 + ".txt": text(513), "zeros": bytes(512 * 9)}
    for i in range(300): files[f"many/{i % 7}/{i}.dat"] = text(R.randint(0, 2000))
    for n, b in files.items():
        p = os.path.join(d, n); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, "wb").write(b)
    os.makedirs(os.path.join(d, "nothing/in it"))

def seen(d):
    out = {}
    for at, dirs, names in os.walk(d):
        rel = os.path.relpath(at, d).replace("\\", "/")
        if not dirs and not names: out[rel + "/"] = None
        for n in names: out[f"{rel}/{n}"] = open(os.path.join(at, n), "rb").read()
    return out

def python_zip(src, to, how, large=False, stream=False):
    class Out:
        "What cannot go back."
        def __init__(s): s.f = open(to, "wb")
        def write(s, b): return s.f.write(b)
        def flush(s): s.f.flush()
        def close(s): s.f.close()
    out = Out() if stream else open(to, "wb")
    with zipfile.ZipFile(out, "w", how) as z:
        for at, dirs, names in os.walk(src):
            rel = os.path.relpath(at, src)
            if rel != ".": z.write(at, rel)
            for n in names:
                i = zipfile.ZipInfo.from_file(os.path.join(at, n), os.path.normpath(os.path.join(rel, n))); i.compress_type = how
                with z.open(i, "w", force_zip64=large) as f: f.write(open(os.path.join(at, n), "rb").read())
    out.close()

def others(src, d):
    "Archives by other programs: kind, by whom, a function that makes it."
    seven = lambda kind, *how: lambda to: run(SEVEN, "a", f"-t{kind}", *how, to, ".", cwd=src)
    bsd = lambda *how: lambda to: run(BSD, *how, "--options", "hdrcharset=UTF-8", "-cf", to, ".", cwd=src)
    if os.path.exists(SEVEN):
        for m in ("Copy", "Deflate", "Deflate64", "LZMA", "xz", "BZip2", "PPMd", "PPMd:o=16:mem=20"): yield "zip", "7-Zip, " + m, seven("zip", "-mm=" + m)
        yield "zip", "7-Zip, UTF-8", seven("zip", "-mcu=on")
        for m in ("AES256", "AES192", "AES128", "ZipCrypto"): yield "zip", "7-Zip, " + m, seven("zip", "-mem=" + m, "-p" + PASSWORD)
    if os.path.exists(BSD): yield "zip", "bsdtar", bsd("--format=zip")
    if os.path.exists(SEVEN):
        for how in ("-m0=LZMA2", "-m0=LZMA", "-m0=LZMA:lc=0:lp=2:pb=0:d=64k", "-m0=PPMd", "-m0=PPMd:o=32:mem=100m", "-m0=BZip2", "-m0=Deflate", "-m0=Deflate64", "-m0=Copy", "-mx=9",
                    "-mf=BCJ2", "-mf=BCJ", "-mf=ARM64", "-mf=ARM", "-mf=PPC", "-mf=SPARC", "-mf=RISCV", "-mf=Delta:4", "-mf=Swap4", "-ms=off", "-ms=50k", "-mhc=off", "-mhe=on -p" + PASSWORD,
                    "-p" + PASSWORD, "-mf=BCJ2 -mhe=on -p" + PASSWORD, "-mtc=on -mta=on", "-mx=1", "-mmt=6 -m0=LZMA2:c=1m"):
            how = [how] if how == "-p" + PASSWORD else how.split(" -p") if " -p" in how else how.split()
            if len(how) == 2 and how[1] == PASSWORD: how = [*how[0].split(), "-p" + PASSWORD]
            yield "7z", "7-Zip " + " ".join(how), seven("7z", *how)
    if os.path.exists(BSD):
        for how in ("store", "deflate", "bzip2", "lzma1", "lzma2", "ppmd"):
            # It has only names of plain letters there, as the files that lie at the top are; which others it can make goes by how it was built.
            yield "7z", "bsdtar, top only, " + how, lambda to, how=how: run(BSD, "--format=7zip", "--options", f"7zip:compression={how}", "-cf", to, ".", cwd=os.path.join(d, "flat"))
    yield "zip", "Python", lambda to: python_zip(src, to, zipfile.ZIP_DEFLATED)
    yield "zip", "Python, LZMA", lambda to: python_zip(src, to, zipfile.ZIP_LZMA)
    yield "zip", "Python, bzip2", lambda to: python_zip(src, to, zipfile.ZIP_BZIP2)
    yield "zip", "Python, stored", lambda to: python_zip(src, to, zipfile.ZIP_STORED)
    yield "zip", "Python, large", lambda to: python_zip(src, to, zipfile.ZIP_DEFLATED, large=True)
    yield "zip", "Python, as it comes", lambda to: python_zip(src, to, zipfile.ZIP_DEFLATED, stream=True)
    # .NET's own, which PowerShell uses, leaves out folders with nothing in them only in the oldest versions.
    yield "zip", ".NET", lambda to: run("powershell", "-NoProfile", "-Command", "Add-Type -A System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::CreateFromDirectory($env:SRC, $env:TO)") if not os.environ.update(SRC=src, TO=to) and not ENV.update(SRC=src, TO=to) else None

    def cabinet(*how):
        def make(to):
            # It knows no names but such as the machine's old code page has, and no long lines.
            names = [n for n, b in seen(src).items() if b is not None and n.isascii() and len(n) < 100]
            lines = [".Set " + x for x in ("Cabinet=on", "MaxDiskSize=0", "RptFileName=nul", "InfFileName=nul", "DiskDirectoryTemplate=" + d, "CabinetNameTemplate=" + os.path.basename(to), *how)]
            f = to + ".ddf"; open(f, "w").write("\n".join(lines + ['"{0}" "{0}"'.format(os.path.normpath(n)) for n in names]) + "\n")
            run(MAKECAB, "/F", f, cwd=src)
        return make
    if os.path.exists(MAKECAB):
        yield "cab", "makecab, MSZIP", cabinet("Compress=on", "CompressionType=MSZIP")
        yield "cab", "makecab, stored", cabinet("Compress=off")
        yield "cab", "makecab, packs", cabinet("Compress=on", "CompressionType=MSZIP", "FolderSizeThreshold=100000")
        yield "cab", "makecab, room for others", cabinet("Compress=on", "CompressionType=LZX", "ReservePerCabinetSize=100", "ReservePerFolderSize=8", "ReservePerDataBlockSize=12")
        for m in range(15, 22): yield "cab", f"makecab, LZX {m}", cabinet("Compress=on", "CompressionType=LZX", f"CompressionMemory={m}")

    def disc(kinds, version=""):
        def make(to):
            ENV.update(SRC=src, TO=to, KINDS=str(kinds), UDF=str(version)); run("powershell", "-NoProfile", "-Command", DISC)
        return make
    if os.path.exists(BSD):
        # Windows' one falls over folders that lie deeper than eight, and has no names but those of its own language.
        yield "iso", "bsdtar, Rock Ridge", lambda to: run(BSD, "--format=iso9660", "-cf", to, *(n for n in os.listdir(src) if n.isascii() and n != "long"), cwd=src)
        yield "iso", "bsdtar, Joliet", lambda to: run(BSD, "--format=iso9660", "--options", "!rockridge,joliet=long", "--exclude=./x*", "--exclude=./long", "-cf", to, ".", cwd=src)
    yield "iso", "Windows, Joliet", disc(3)
    for v in (0x102, 0x150, 0x200, 0x201, 0x250): yield "iso", f"Windows, UDF {v:x}", disc(4, v)
    yield "iso", "Windows, all", disc(7)
    if os.path.exists(SEVEN):
        yield "wim", "7-Zip", seven("wim")
        def image(*how):
            def make(to):
                seven("wim")(to + ".src.wim"); windows_images.made_anew(to + ".src.wim", to, *how); run(SEVEN, "t", to)
            return make
        for k in windows_images.KINDS: yield "wim", f"7-Zip, with {k}", image(k)
        yield "wim", "7-Zip, with LZMS in large pieces", image("LZMS", 1 << 17)
        for k, n in (("LZMS", 1 << 26), ("LZMS", 1 << 17), ("LZX", 1 << 15), ("Xpress", 1 << 15)): yield "wim", f"7-Zip, with {k}, all as one, {n}", image(k, n, True)

    def old(make, *how):
        def make_one(to):
            make(src, to, *how)
            # Nobody here knows `lh1`, and 7-Zip not the last of LHA's headers, which bsdtar does.
            if how == ("lh5", 3) and os.path.exists(BSD): os.makedirs(to + ".x"); run(BSD, "-xf", to, "-C", to + ".x", "large.bin", "deep")
            elif os.path.exists(SEVEN) and how[0] != "lh1": run(SEVEN, "t", to)
        return make_one
    for level, method in ((0, "lh5"), (1, "lh5"), (2, "lh5"), (3, "lh5"), (2, "lh0"), (2, "lh1"), (2, "lh4"), (2, "lh6"), (2, "lh7")):
        yield "lzh", f"a packer of ours, {method}, header {level}", old(old_archives.lha, method, level)
    for method in (0, 1, 4): yield "arj", f"a packer of ours, method {method}", old(old_archives.arj, method)

    gnu = lambda *how: lambda to: run(GNU, "--force-local", *how, "-cf", to.replace("\\", "/"), ".", cwd=src)
    def python_tar(form, how="w"):
        def make(to):
            with tarfile.open(to, how, format=form) as t:
                for n in sorted(os.listdir(src)): t.add(os.path.join(src, n), n)
        return make
    for form in ("ustar", "pax", "gnutar"):
        if os.path.exists(BSD): yield "tar", f"bsdtar, {form}", bsd("--format=" + form, *(["--exclude=./x*"] if form == "ustar" else []))
    for form in ("v7", "oldgnu", "gnu", "posix"):
        if os.path.exists(GNU): yield "tar", f"GNU tar, {form}", gnu("--format=" + form, *(["--exclude=./x*", "--exclude=./long"] if form == "v7" else []))
    if os.path.exists(GNU):
        for v in ("0.0", "0.1", "1.0"): yield "tar", f"GNU tar, holes {v}", gnu("--format=posix", "--sparse", "--hole-detection=raw", "--sparse-version=" + v)
        yield "tar", "GNU tar, holes", gnu("--format=gnu", "--sparse", "--hole-detection=raw")
    yield "tar", "Python, pax", python_tar(tarfile.PAX_FORMAT)
    yield "tar", "Python, GNU", python_tar(tarfile.GNU_FORMAT)
    yield "tar", "Python, xz", python_tar(tarfile.PAX_FORMAT, "w:xz")
    if os.path.exists(SEVEN): yield "tar", "7-Zip", seven("tar")
    if os.path.exists(BSD):
        yield "tar", "bsdtar, gzip", bsd("--format=pax", "--gzip")
        yield "cpio", "bsdtar, gzip", bsd("--format=newc", "--gzip")
        for form in ("newc", "odc", "bin"): yield "cpio", f"bsdtar, {form}", bsd("--format=" + form)
        for form in ("argnu", "arbsd"): yield "ar", f"bsdtar, {form}", lambda to, form=form: run(BSD, "--format=" + form, "-cf", to, *os.listdir(src), cwd=src)

def readers(kind, way):
    "Programs that extract what ours made."
    if kind == "tar":
        yield "Python", lambda f, to: tarfile.open(f).extractall(to)
        yield "bsdtar", lambda f, to: run(BSD, "-xf", f, cwd=to)
        yield "GNU tar", lambda f, to: run(GNU, "--force-local", "-xf", f.replace("\\", "/"), cwd=to)
        yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", f"-o{to}", f)
    if kind == "zip":
        if way.startswith("locked"):
            yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", "-p" + PASSWORD, f"-o{to}", f)
            return
        if way not in ("zstd", "xz", "ppmd", "mixed"): yield "Python", lambda f, to: zipfile.ZipFile(f).extractall(to)
        if way not in ("zstd", "xz", "ppmd", "mixed", "lzma", "bzip2"):
            yield "bsdtar", lambda f, to: run(BSD, "-xf", f, cwd=to)
            yield ".NET", lambda f, to: run("powershell", "-NoProfile", "-Command", f"Add-Type -A System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory('{f}', '{to}')")
        yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", f"-o{to}", f)
    if kind == "7z":
        # Zstandard is not in 7z for it, and Windows' bsdtar has no LZMA, which the list is packed with.
        if way != "zstd": yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", "-p" + PASSWORD, f"-o{to}", f)
    if kind == "cab":
        yield "expand", lambda f, to: run(EXPAND, f, "-F:*", to)
        yield "bsdtar", lambda f, to: run(BSD, "-xf", f, cwd=to)
        yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", f"-o{to}", f)
    if kind in ("cpio", "ar"):
        yield "bsdtar", lambda f, to: run(BSD, *(["--options", "hdrcharset=UTF-8"] if kind == "cpio" else []), "-xf", f, cwd=to)
        yield "7-Zip", lambda f, to: run(SEVEN, "x", "-y", "-t" + kind.capitalize(), f"-o{to}", f)

OURS = {"zip": ("usual", "stored", "large", "stream", "zstd", "lzma", "xz", "bzip2", "ppmd", "mixed", "locked", "locked, mixed"), "tar": ("usual", "stream"), "cpio": ("usual",), "7z": ("usual", "ppmd", "bzip2", "deflate", "stored", "zstd", "each apart", "small packs", "locked", "names seen"), "ar": ("usual",), "cab": ("usual", "stored", "small packs")}

def main():
    sys.stdout.reconfigure(encoding="utf8")
    strata = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else "strata"
    only = sys.argv[2] if len(sys.argv) > 2 else ""
    for p in (SEVEN, BSD, GNU):
        if not os.path.exists(p): print(p, "is not here")
    bad, count = [], {}
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        d = os.path.realpath(d); exe, src = os.path.join(d, "files.exe"), os.path.join(d, "src")
        r = subprocess.run([strata, "build", "tests/measure/archive_files.str", "-o", exe], capture_output=True, text=True)
        if not os.path.exists(exe): sys.exit(r.stdout + r.stderr)
        os.mkdir(src); tree(src); whole = seen(src)
        # `ar` has no folders.
        flat = os.path.join(d, "flat"); os.mkdir(flat)
        for n in os.listdir(src):
            if os.path.isfile(os.path.join(src, n)): shutil.copy(os.path.join(src, n), flat)
        level = seen(flat)
        at = lambda kind: flat if kind == "ar" else src
        def job(line):
            p = os.path.join(d, f"jobs{abs(hash(line))}.txt"); open(p, "w", newline="", encoding="utf8").write(line + "\n")
            r = subprocess.run([exe, p], capture_output=True, text=True, encoding="utf8"); return (r.stdout + r.stderr).strip() or f"ended with {r.returncode}"
        def compare(what, to):
            got = seen(to); want = level if what.startswith(("ar ", "ar,")) or "top only" in what else whole
            if what.startswith("cab"): want = {n: b for n, b in want.items() if b is not None and ("makecab" not in what or n.isascii() and len(n) < 100)}
            # The oldest kinds have no room for long names.
            no = ("./x", "long/") if "v7" in what else ("./x", "long/") if "Joliet" in what else ("long/", "gr", "\u540d") if "Rock" in what else ("./x",) if "ustar" in what or "argnu" in what else ()
            less, more = sorted(n for n in set(want) - set(got) if not n.startswith(no or "\0")), sorted(n for n in set(got) - set(want) if not n.startswith(no or "\0")); other = [n for n in want if n in got and want[n] != got[n]]
            if less or more or other: bad.append(f"{what}: missing {less[:3]}, too many {more[:3]}, other {other[:3]}")
        def theirs(k, kind, who, make):
            f, to = os.path.join(d, f"t{k}.{kind}"), os.path.join(d, f"t{k}")
            try: make(f)
            except Exception as e: print(f"{kind} by {who}: not made, {e}"); return
            count[kind + " read"] = count.get(kind + " read", 0) + 1
            said = job(f"extract\t{kind}\t{f}\t{to}")
            if not said.startswith("ok"): bad.append(f"{kind} by {who}: {said}")
            else: compare(f"{kind} by {who}", to)
        def ours(kind, way):
            f = os.path.join(d, f"o-{way}.{kind}"); said = job(f"pack\t{kind}\t{way}\t{at(kind)}\t{f}")
            if not said.startswith("ok"): bad.append(f"{kind}, {way}: {said}"); return
            for i, (who, get) in enumerate([("itself", None), *readers(kind, way)]):
                to = os.path.join(d, f"o-{kind}-{way}-{i}"); os.mkdir(to)
                count[kind + " written"] = count.get(kind + " written", 0) + 1
                try:
                    if get: get(f, to)
                    else:
                        said = job(f"extract\t{kind}\t{f}\t{to}")
                        if not said.startswith("ok"): raise RuntimeError(said)
                except Exception as e: bad.append(f"{kind}, {way}, read by {who}: {e}")
                else: compare(f"{kind}, {way}, read by {who}", to)
        # PowerShell takes its folders from the environment, so the others' are made one after another.
        for k, (kind, who, make) in enumerate([*(o for o in others(src, d) if o[0] != "ar"), *(o for o in others(flat, d) if o[0] == "ar")]):
            if kind.startswith(only): theirs(k, kind, who, make)
        with concurrent.futures.ThreadPoolExecutor(3) as x: list(x.map(lambda a: ours(*a), [(k, w) for k in OURS if k.startswith(only) for w in OURS[k]]))
    print("\n".join(bad[:40]))
    print(", ".join(f"{n} {f}" for f, n in sorted(count.items())), "-", len(bad), "wrong")
    sys.exit(1 if bad else 0)

main()
