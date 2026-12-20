"""Generate std/windows.str from a local copy of Microsoft's windows-sys 0.61.2."""
import argparse
import os
import re
import sys
import tomllib
from pathlib import Path

VERSION = "0.61.2"
WINDOWS_VERSION = "0.62.2"
# The same release's metadata, which says which pointers are to an array (tools/winmd.py).
METADATA_VERSION = "0.65.0"
OUTPUT = Path(__file__).resolve().parents[1] / "std/windows.str"

# Each entry names functions from one upstream Win32 namespace. Types are
# pulled in transitively. Keep the public API explicit as the SDK evolves.
FUNCTIONS = {
    "Foundation": "CloseHandle GetLastError SetLastError GlobalFree",
    "Globalization": "MultiByteToWideChar WideCharToMultiByte",
    "System/Console": "GetStdHandle GetConsoleMode WriteConsoleW ReadConsoleW",
    "System/DataExchange": """OpenClipboard EmptyClipboard CloseClipboard SetClipboardData
        GetClipboardData IsClipboardFormatAvailable GetClipboardSequenceNumber""",
    "System/Environment": """GetCurrentDirectoryA GetCurrentDirectoryW
        GetEnvironmentVariableA GetEnvironmentVariableW GetCommandLineW""",
    "System/LibraryLoader": "GetModuleHandleA GetModuleHandleW GetModuleFileNameW",
    "System/Memory": "GlobalAlloc GlobalLock GlobalUnlock GlobalSize",
    "System/Performance": "QueryPerformanceCounter QueryPerformanceFrequency",
    "System/SystemInformation": "GetSystemTime GetLocalTime GetSystemTimeAsFileTime GetTickCount64",
    "System/Threading": """GetCurrentThreadId GetCurrentProcessId Sleep CreateEventW
        SetEvent ResetEvent WaitForSingleObject""",
    "System/Time": "FileTimeToSystemTime SystemTimeToFileTime",
    "Storage/FileSystem": """CreateFileA CreateFileW ReadFile WriteFile FlushFileBuffers
        GetFileSizeEx GetFileAttributesA GetFileAttributesW GetFileTime GetTempPathW
        CreateDirectoryW RemoveDirectoryW DeleteFileW MoveFileW""",
    "UI/Controls": "InitCommonControlsEx",
    "UI/Input/KeyboardAndMouse": "SetFocus",
    "UI/WindowsAndMessaging": """AdjustWindowRect CreateWindowExA CreateWindowExW
        RegisterClassA RegisterClassW UnregisterClassA UnregisterClassW DefWindowProcA
        DefWindowProcW DestroyWindow DispatchMessageA DispatchMessageW GetClientRect
        GetWindowRect GetDlgItem GetMessageA GetMessageW IsDialogMessageA IsDialogMessageW
        LoadCursorA LoadCursorW MessageBoxA MessageBoxW PostQuitMessage SendMessageA
        SendMessageW SetWindowTextA SetWindowTextW GetWindowTextW ShowWindow
        TranslateMessage GetSystemMetrics GetCursorPos MoveWindow""",
    "Graphics/Gdi": """BeginPaint EndPaint FillRect InvalidateRect UpdateWindow
        GetDC ReleaseDC CreateSolidBrush CreateFontA CreateFontW DeleteObject SelectObject
        GetStockObject GetSysColorBrush SetTextColor SetBkMode TextOutA TextOutW
        CreateCompatibleDC DeleteDC CreateCompatibleBitmap BitBlt SetRect OffsetRect""",
}

CONSTANTS = """
    WM_CREATE WM_DESTROY WM_CLOSE WM_PAINT WM_COMMAND WM_HSCROLL WM_SETFONT WM_USER
    WM_KEYDOWN WM_SIZE WM_QUIT WS_VISIBLE WS_CHILD WS_TABSTOP WS_CAPTION WS_SYSMENU
    WS_MINIMIZEBOX WS_CLIPCHILDREN WS_OVERLAPPEDWINDOW CW_USEDEFAULT SW_SHOW SW_SHOWNORMAL
    ICC_BAR_CLASSES TBM_SETPOS TBM_SETRANGE TBS_NOTICKS COLOR_BTNFACE DEFAULT_GUI_FONT
    TRANSPARENT CF_TEXT CF_UNICODETEXT GMEM_MOVEABLE MB_OK MB_ICONINFORMATION
    WAIT_OBJECT_0 WAIT_TIMEOUT INFINITE CP_UTF8 GENERIC_READ GENERIC_WRITE FILE_SHARE_READ
    FILE_SHARE_WRITE CREATE_ALWAYS OPEN_EXISTING FILE_ATTRIBUTE_NORMAL
    STD_INPUT_HANDLE STD_OUTPUT_HANDLE STD_ERROR_HANDLE ERROR_SUCCESS
""".split()

PRIMITIVES = {"u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64"}
NUMBERS = {"u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "f32", "f64"}
STRINGS = {"PSTR", "PWSTR", "PCSTR", "PCWSTR", "BSTR"}
X64 = {"usize": "u64", "isize": "i64", "c_void": "u8"}
LINK = re.compile(r'^windows_link::link!\("([^"]+)" "system" fn (\w+)\(([^()]*)\)(?: -> ([^;]+?))?\);$', re.M)
ALIAS = re.compile(r"^pub type (\w+) = (.+);$", re.M)
RECORD = re.compile(r"^pub struct (\w+) \{\n((?:    pub \w+: .+,\n)+)\}", re.M)
CONST = re.compile(r"^pub const (\w+): (.+?) = (.+);$", re.M)

def short(value):
    return re.sub(r"(?:\w+::)+\s*", "", value.strip())

def row(pointer):
    """`?*T` as `?^T`: a pointer into a row, which is what C's pointer to an array is."""
    return pointer.replace("?*", "?^", 1)

def is_row(pointer, marked):
    """Whether a pointer the metadata marks (True: to an array; False: to something with its size in
    bytes given) is into a row: not one with the size of a record beside it."""
    return pointer.startswith("?*") and (marked or marked is False and pointer[2:] in NUMBERS)

def generate(crate, arrays):
    manifest = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf8"))["package"]
    if (manifest["name"], manifest["version"]) != ("windows-sys", VERSION):
        raise ValueError(f"expected windows-sys {VERSION}")
    base = crate / "src/Windows/Win32"
    modules = {name: (base / name / "mod.rs").read_text(encoding="utf8")
               for name in [*FUNCTIONS, "Security", "System/IO", "System/Ole"]}
    source = (crate / "src/core/mod.rs").read_text(encoding="utf8") + "\n" + "\n".join(modules.values())
    aliases = dict(ALIAS.findall(source))
    records = dict(RECORD.findall(source))
    constants = {name: (typ, val) for name, typ, val in CONST.findall(source)}
    types = {}
    defaults = {}

    def project(raw):
        typ = short(raw)
        if typ in PRIMITIVES:
            return typ, "0"
        if typ in X64:
            return X64[typ], "0"
        # C pointers may be null: each one is `?*T`.
        if pointer := re.fullmatch(r"\*(?:mut|const) (.+)", typ):
            return "?*" + project(pointer[1])[0], "null"
        if array := re.fullmatch(r"\[(\w+); (\d+)\]", typ):
            elem, zero = project(array[1])
            count = int(array[2])
            return f"[{count}]{elem}", "[" + ", ".join([zero] * count) + "]"
        if typ in types:
            return typ, defaults[typ]

        if typ == "OVERLAPPED_0":
            # The native Win64 union overlays one pointer and two 32-bit offsets.
            decl, default = "up type OVERLAPPED_0 = u64", "0"
        elif typ in aliases:
            rhs = aliases[typ]
            if callback := re.fullmatch(r'Option<unsafe extern "system" fn\((.*?)\) -> (.+)>', rhs):
                args = [project(arg.split(": ", 1)[1])[0] for arg in callback[1].split(", ")]
                result = project(callback[2])[0]
                decl, default = f"up type {typ} = ?fn({', '.join(args)}) -> {result}", "null"
            else:
                target, default = project(rhs)
                if typ in STRINGS:
                    target = row(target)
                decl = f"up type {typ} = {target}"
        elif typ in records:
            fields = []
            for line in records[typ].splitlines():
                name, raw_field = line.strip().removeprefix("pub ").removesuffix(",").split(": ", 1)
                field, zero = project(raw_field)
                initializer = "" if zero is None else f" = {zero}"
                fields.append(f"    {name}: {field}{initializer},")
            decl = f"up type {typ} = {{\n" + "\n".join(fields) + "\n}"
            default = typ + " {}"
        else:
            raise ValueError(f"unsupported Windows type: {raw}")
        types[typ], defaults[typ] = decl, default
        return typ, default

    function_lines = []
    for module, names in FUNCTIONS.items():
        links = {n: (dll, params, ret) for dll, n, params, ret in LINK.findall(modules[module])}
        function_lines.append(f"// Win32.{module.replace('/', '.')}")
        for name in names.split():
            dll, params, ret = links[name]
            args = []
            for i, arg in enumerate(params.split(", ") if params else []):
                label, raw = arg.split(" : ", 1)
                typ = project(raw)[0]
                if is_row(typ, arrays.get((("Win32", *module.split("/")), name, i))):
                    typ = row(typ)
                args.append(f"{label}: {typ}")
            result = f" -> {project(ret)[0]}" if ret else ""
            function_lines.append(f'up extern "{dll}" fn {name}({", ".join(args)}){result}')
        function_lines.append("")

    const_lines = []
    for name in CONSTANTS:
        typ, literal = constants[name]
        match = re.fullmatch(r"(-?(?:0x[0-9a-fA-F]+|\d+))_?[iu](?:8|16|32|64)", literal)
        if not match:
            raise ValueError(f"unsupported constant {name} = {literal}")
        const_lines.append(f"up let {name}: {project(typ)[0]} = {match[1]}")
    # CommCtrl.h defines TBM_GETPOS as WM_USER. windows-sys omits this alias.
    wm_user = next(line for line in const_lines if line.startswith("up let WM_USER:"))
    const_lines.append(wm_user.replace("WM_USER", "TBM_GETPOS"))
    return "\n".join([
        "//! Win64 raw bindings, generated by tools/gen_windows.py from Microsoft windows-sys " + VERSION + ".",
        "//! See tools/windows-sys-LICENSE.txt for the upstream MIT license.",
        "", *types.values(), "", *const_lines, "", *function_lines,
    ])

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--crate", type=Path, help="extracted windows-sys source directory")
    parser.add_argument("--check", action="store_true", help="verify the checked-in output")
    parser.add_argument("--batch", action="store_true", help="project the full Win64 namespace inventory")
    parser.add_argument("--windows", type=Path, help="extracted windows crate source directory (flag types)")
    parser.add_argument("--metadata", type=Path, help="extracted windows-bindgen source directory (array pointers)")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    metadata = args.metadata
    if metadata is None:
        cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
        metadata = next(iter(sorted(cache.glob(f"*/windows-bindgen-{METADATA_VERSION}"))), None)
        if metadata is None:
            parser.error(f"run 'cargo info windows-bindgen@{METADATA_VERSION}' or pass --metadata PATH")
    from winmd import array_pointers
    params, fields = {}, {}
    for name in ("Windows.Win32.winmd", "Windows.Wdk.winmd"):
        p, f = array_pointers(metadata / "default" / name)
        params |= p
        fields |= f
    crate = args.crate
    if crate is None:
        cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
        crate = next(iter(sorted(cache.glob(f"*/windows-sys-{VERSION}"))), None)
        if crate is None:
            parser.error(f"run 'cargo info windows-sys@{VERSION}' or pass --crate PATH")
    if args.batch:
        from windows_batch import write_batch
        curated = set(re.findall(r"^up type (\w+)", generate(crate, params), re.M))
        namespaces = {("core",)}
        namespaces.update(("Win32", *name.split("/")) for name in
                          [*FUNCTIONS, "Security", "System/IO", "System/Ole"])
        # The `windows` crate of the same release marks the flag types (M295).
        cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
        windows = args.windows or next(iter(sorted(cache.glob(f"*/windows-{WINDOWS_VERSION}"))), None)
        if windows is None:
            parser.error(f"run 'cargo info windows@{WINDOWS_VERSION}' or pass --windows PATH")
        write_batch(crate, OUTPUT.with_suffix(""), args.check, curated, namespaces, windows, (params, fields))
        return
    generated = generate(crate, params)
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf8") != generated:
            parser.exit(1, "std/windows.str needs regeneration\n")
    else:
        OUTPUT.write_bytes(generated.encode("utf8"))

if __name__ == "__main__":
    main()
