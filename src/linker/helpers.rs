//! The few things a C compiler's code calls on without being asked, which no DLL of Windows' has: the
//! check of a function's stack and the cookie it is by, the probe for a large stack frame, what the
//! processor can do, and the mark for floating point. Each is an object file of its own, joined where another wants it.

use super::coff_link::{CoffObject, CoffReloc, CoffSection, CoffSymbol};

const CODE: u32 = 0x6000_0020;
const READ_ONLY: u32 = 0x4000_0040;
const DATA: u32 = 0xC000_0040;
const REL32: u16 = 4;
const ADDR32NB: u16 = 3;

/// The value the cookie has in the file. Windows gives a program one of its own where the program's
/// load configuration says where the cookie is and it has this value.
const COOKIE: u64 = 0x0000_2B99_2DDF_A232;
pub(super) const COOKIE_NAME: &str = "__security_cookie";

/// The probe: it touches each page of the `rax` bytes below the caller's stack that has not been, so that
/// Windows adds them one by one, and keeps every register.
const PROBE: [u8; 78] = [
    0x48, 0x83, 0xEC, 0x10, // sub rsp, 16
    0x4C, 0x89, 0x14, 0x24, // mov [rsp], r10
    0x4C, 0x89, 0x5C, 0x24, 0x08, // mov [rsp+8], r11
    0x45, 0x31, 0xDB, // xor r11d, r11d
    0x4C, 0x8D, 0x54, 0x24, 0x18, // lea r10, [rsp+24]
    0x49, 0x29, 0xC2, // sub r10, rax
    0x4D, 0x0F, 0x42, 0xD3, // cmovb r10, r11
    0x65, 0x4C, 0x8B, 0x1C, 0x25, 0x10, 0x00, 0x00, 0x00, // mov r11, gs:[16], the lowest page there
    0x4D, 0x39, 0xDA, // cmp r10, r11
    0x73, 0x16, // jae done
    0x66, 0x41, 0x81, 0xE2, 0x00, 0xF0, // and r10w, 0xF000
    0x4D, 0x8D, 0x9B, 0x00, 0xF0, 0xFF, 0xFF, // next: lea r11, [r11-4096]
    0x41, 0xC6, 0x03, 0x00, // mov byte [r11], 0
    0x4D, 0x39, 0xDA, // cmp r10, r11
    0x75, 0xF0, // jne next
    0x4C, 0x8B, 0x14, 0x24, // done: mov r10, [rsp]
    0x4C, 0x8B, 0x5C, 0x24, 0x08, // mov r11, [rsp+8]
    0x48, 0x83, 0xC4, 0x10, // add rsp, 16
    0xC3, // ret
];

/// The object file that defines `name`, if it is one of these.
pub(super) fn object(name: &str) -> Option<CoffObject> {
    match name {
        // Microsoft's name for the probe, and MinGW's.
        "__chkstk" | "___chkstk_ms" => {
            let mut probe = one(name, ".text", CODE, &PROBE, None);
            // It moves the stack, which may run out in it: `sub rsp, 16` ends at 4.
            probe.sections.push(section(".xdata", READ_ONLY, &[0x01, 0x04, 0x01, 0x00, 0x04, 0x12, 0x00, 0x00]));
            let mut entry = section(".pdata", READ_ONLY, &[0; 12]);
            entry.data[4..8].copy_from_slice(&(PROBE.len() as u32).to_le_bytes());
            entry.relocs = [(0, 0), (4, 0), (8, 1)].map(|(offset, sym_idx)| CoffReloc { offset, sym_idx, reloc_type: ADDR32NB }).to_vec();
            probe.sections.push(entry);
            probe.symbols.push(Some(CoffSymbol { name: ".xdata".to_string(), value: 0, section_num: 2, storage_class: 3, function: false, weak: None }));
            Some(probe)
        }
        COOKIE_NAME => Some(one(name, ".data", DATA, &COOKIE.to_le_bytes(), None)),
        // `cmp rcx, [cookie]`, `jne`, `ret`; and where they differ `mov ecx, 2` (a function's stack was
        // written over) and `int 0x29`, which ends the program at once.
        "__security_check_cookie" => {
            Some(one(name, ".text", CODE, &[0x48, 0x3B, 0x0D, 0, 0, 0, 0, 0x75, 0x01, 0xC3, 0xB9, 2, 0, 0, 0, 0xCD, 0x29], Some((3, COOKIE_NAME))))
        }
        // What an index checked by the C compiler ends the program with: `mov ecx, 8`, `int 0x29`.
        "__report_rangecheckfailure" => Some(one(name, ".text", CODE, &[0xB9, 8, 0, 0, 0, 0xCD, 0x29], None)),
        // Called for a function with a cookie where an exception passes through it. It would check the
        // cookie too; that is left to the function's own end. `mov eax, 1` (go on looking), `ret`.
        "__GSHandlerCheck" => Some(one(name, ".text", CODE, &[0xB8, 1, 0, 0, 0, 0xC3], None)),
        // The same for a function with `__try`, whose handler it goes on to: `jmp [__C_specific_handler]`.
        "__GSHandlerCheck_SEH" => Some(one(name, ".text", CODE, &[0xFF, 0x25, 0, 0, 0, 0], Some((2, "__imp___C_specific_handler")))),
        // Which of the processor's instructions MSVC's loops may use: 5, those with AVX2, which every
        // program asks for before `main`.
        "__isa_available" => Some(one(name, ".data", DATA, &5u32.to_le_bytes(), None)),
        "_fltused" => Some(one(name, ".data", DATA, &0x9875u32.to_le_bytes(), None)),
        _ => None,
    }
}

fn section(name: &str, flags: u32, data: &[u8]) -> CoffSection {
    CoffSection { name: name.to_string(), data: data.to_vec(), relocs: Vec::new(), flags, align: 16, zero_size: 0, copy_of: None, goes_with: None }
}

/// An object file with one section, which `name` is at the start of; `wants` is a name it reaches from the
/// instruction with its displacement at the given place.
fn one(name: &str, kind: &str, flags: u32, data: &[u8], wants: Option<(u32, &str)>) -> CoffObject {
    let mut only = section(kind, flags, data);
    let symbol = |name: &str, section_num| Some(CoffSymbol { name: name.to_string(), value: 0, section_num, storage_class: 2, function: section_num > 0 && flags == CODE, weak: None });
    let mut symbols = vec![symbol(name, 1)];
    if let Some((offset, wanted)) = wants {
        only.relocs.push(CoffReloc { offset, sym_idx: 1, reloc_type: REL32 });
        symbols.push(symbol(wanted, 0));
    }
    CoffObject { sections: vec![only], symbols }
}
