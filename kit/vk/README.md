# Vulkan for Strata on Windows x64

Use the included Strata modules directly. The loader opens the system Vulkan runtime on demand. Building a consumer requires only a working Strata toolchain with its standard library and this kit. Running Vulkan commands requires a Vulkan driver. There is no generated Rust, Cargo package, Tessera dependency, import library or SDK requirement for applications.

## Modules

| Module | Role |
| --- | --- |
| `kit.vk.api` | C names, handles, structures, unions, bit fields, constants, callback types and command signatures |
| `kit.vk.loader` | Windows loader lifetime, instance and device lookup contexts, API version helpers |
| `kit.vk.dispatch` | Typed optional function lookup for each command spelling |

The registry selection covers Vulkan 1.0–1.4 and 431 platform-independent or Win32 extensions from SDK 1.4.363.0. It excludes provisional extensions, Vulkan SC, Vulkan Video extensions and other platforms. There are 669 canonical commands and 105 additional spellings.

## First call

```strata
use kit.vk.api as vk
use kit.vk.dispatch as load
use kit.vk.loader

up fn main() -> i64 {
    var entry = loader.Entry.open() catch { return 1 }
    defer entry.close()
    var version = vk.VK_API_VERSION_1_0
    let query = load.vkEnumerateInstanceVersion(&entry)
    if query != null && query(&version) != vk.VK_SUCCESS { return 2 }
    return 0
}
```

See [vulkan_probe.str](../../examples/vulkan_probe.str) for instance creation, physical device enumeration, a graphics queue and teardown. Run it with `strata run examples/vulkan_probe.str`.

### Calling rules

- Resolve global commands on the entry, instance commands on `entry.instance(handle)` and device commands on `instance.device(handle)`. A lookup returns an optional function pointer. Cache the resolved pointer outside hot loops. A missing command returns null.
- Each lookup requests the exact C name. Check the API version, extensions and features you enabled before calling. A non-null address alone does not establish support.
- The entry owns the loaded library. Pass it by pointer and close it once. Instance and device contexts borrow live handles. Finish work and destroy Vulkan objects in dependency order before closing the entry. Never call a cached pointer after its owner is gone.
- This is a raw ABI. Handles use nullable pointers on Win64. Integer aliases preserve the SDK widths. Pointer fields permit null at the ABI level. The caller owns memory, checks required arguments and counts, and keeps callbacks, arrays, strings and `pNext` chains alive.
- Record literals populate fixed `sType` tags and zero other fields. Set required values yourself. An extension name such as `vk.VK_KHR_SWAPCHAIN_EXTENSION_NAME` is a `str`, and `vk.VK_KHR_SWAPCHAIN_EXTENSION_NAME.ptr` its C form: a literal is followed by a zero.
- A C field whose name is a Strata keyword gains a trailing underscore.

## Reproduce the bindings

Run from the Strata root with Python 3.10 or newer. The generator uses only the standard library, reads the XML locally and verifies its SHA-256 before writing output. Set `VULKAN_SDK` to the SDK root, pass `--sdk PATH`, or pass `--registry PATH` with a standalone copy of that SDK's `share/vulkan/registry/vk.xml`.

```powershell
python tools/gen_vk.py
python tools/gen_vk.py --check
strata test kit/tests/vk.str
strata test kit/tests/vk.str --debug
```

Only `api.str` and `dispatch.str` are generated. The check compares bytes without rewriting either file. The Strata tests use mock resolvers and require no GPU.

For an independent ABI comparison run `python -B tools/check_vk.py` in an x64 MSVC developer prompt with the matching SDK. By default it uses `target/release/strata.exe` or pass `--compiler PATH`. It verifies the XML and header hashes, compiles the Windows Vulkan headers as C++, and compares type sizes, alignments, addressable field offsets and integer constants against Strata. Bit field packing has a separate Strata test. This check does not execute every command or validate driver support.

When changing the SDK pin, review the registry selection, command scopes, platform mappings and header hashes, then regenerate and rerun all checks and the live probe.

Generated declarations derive from the Khronos Vulkan registry, copyright 2015–2026 The Khronos Group Inc. See [LICENSE.txt](LICENSE.txt) for the MIT terms.
