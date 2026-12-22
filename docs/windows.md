# Windows and Vulkan bindings

[Strata](../README.md) · [Language reference](../REFERENCE.md)

Run the commands on this page from the repository root. The generated bindings ship with Strata. Only maintainers regenerating them need Python and the upstream sources.

## Raw Windows bindings

Import [`std.windows`](../std/windows.str) for Win64 DLL functions, SDK constants, handles, callbacks, and C-layout records. This module covers desktop windows and messages, GDI drawing, common controls, the clipboard, files, console I/O, UTF-16 conversion, timing, and events. The [Color Mixer](../examples/color_mixer/src/main.str) uses the same public bindings.

```strata
use std.windows as win

up fn main() -> i64 {
    var utc = win.SYSTEMTIME {}
    win.GetSystemTime(&utc)
    return 0
}
```

The signatures follow the Win64 ABI. `BOOL` is a 32-bit integer. `W` text APIs take UTF-16 pointers, and callers supply the documented buffer lengths or terminators. Strata represents both mutable and const pointers as `?*T`, or as `?^T` where the pointer is to an array, since C may hand over or accept null, so a result is checked before it is used; the object a COM method is called on stays `*T`. Raw handles follow each API's ownership and failure conventions. For example, compare a `CreateFileW` result cast to `i64` against `-1` and close a successful handle with `CloseHandle`. The 8-byte `OVERLAPPED.Anonymous` field holds the two file-offset words or a pointer value.

The generated source is included in the repo. To regenerate, use Python 3.11+ and Microsoft's [windows-sys 0.61.2](https://docs.rs/crate/windows-sys/0.61.2). The [generator](../tools/gen_windows.py) lists the selected APIs by namespace. Which pointers are to an array it reads from the metadata of the same release, in the [windows-bindgen 0.65.0](https://docs.rs/crate/windows-bindgen/0.65.0) source ([tools/winmd.py](../tools/winmd.py)): a parameter or field marked as an array, and a buffer whose size in bytes another parameter gives. One it does not mark is `?*T`; give it a row as `&p[0]`.

```powershell
cargo info windows-sys@0.61.2
cargo info windows-bindgen@0.65.0
python tools/gen_windows.py
python tools/gen_windows.py --check
```

You can also supply an extracted crate with `--crate PATH`, and the metadata's with `--metadata PATH`. Building or running Strata programs uses the checked-in declarations directly.

## Win64 namespace inventory

The batch generator scans every Win32 and WDK namespace in the pinned release and emits declarations for the Windows x64 user-mode target. Import individual namespaces using their upstream spelling. Shared records such as `RECT` work across namespaces and with the curated `std.windows` module.

```strata
use std.windows.Win32.Foundation as base
use std.windows.Win32.Graphics.Gdi as gdi

up fn main() -> i64 {
    var bounds = base.RECT {}
    if gdi.SetRect(&bounds, 0, 0, 640, 480) == 0 { return 1 }
    return 0
}
```

The batch includes `f32` APIs, mutually recursive types, by-value aggregate extern calls, and C variadic imports. The remaining exclusions are kernel-mode imports and declarations for other architectures. Each imported function requires the named module and export on the deployed Windows installation. See the [coverage table](../std/windows/coverage.md) and [per-declaration exclusions](../std/windows/unsupported.tsv).

Direct calls such as `gdi.PtInRect(&bounds, point)` accept the named record. For function-pointer callbacks, Win64 passes 1-, 2-, 4-, and 8-byte by-value records in integer slots. The generated callback type exposes the corresponding unsigned integer and its source comment identifies the Windows record. For variadic arguments, use the C default promotions explicitly, including `f32` to `f64` and 8- or 16-bit integers to `i32`.

C unions expose overlapping members. GUIDs and property keys are typed global values. ANSI and UTF-16 string constants are NUL-terminated arrays with static storage. Pass `^controls.WC_BUTTONW[0]`, for example, where Win32 expects a `PCWSTR`. Constants that share a name with a type carry the suffix `_VALUE`.

Flags and enums have types of their own. A flags type such as `HEAP_FLAGS` is a distinct integer whose constants carry it: they combine with `|`, and a `PAGE_PROTECTION_FLAGS` is refused where a `HEAP_FLAGS` is expected. An enum is a distinct integer too, since a later Windows may hand back a value the binding does not list. The exception is an enum only ever passed to Windows by value, whose values count on from 0 or 1: it is a choice with its integer type written, such as `COMPUTER_NAME_FORMAT`, so `ComputerNameNetBIOS.name()` and `loop f in COMPUTER_NAME_FORMAT { }` work. Convert with `as` where an API takes a plain integer, as `DuplicateHandle` takes an access mask. The flag types are those the `windows` crate of the same release (0.62.2) gives `|`; the generator reads it beside windows-sys.

```powershell
cargo info windows@0.62.2
python tools/gen_windows.py --batch
python tools/gen_windows.py --batch --check
```

## Vulkan bindings

[The Win64 Vulkan kit](../kit/vk/README.md) includes generated Vulkan 1.0–1.4 bindings, typed command lookup and a system loader. Run `strata run examples/vulkan_probe.str` to create a device and retrieve a graphics queue. The [generator](../tools/gen_vk.py) reads a pinned Khronos registry using Python's standard library. Applications use the included Strata source directly.
