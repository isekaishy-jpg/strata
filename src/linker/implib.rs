//! A DLL's import library: what a C compiler's linker, or Rust's, is given to call the DLL. It holds no
//! code, only the DLL's name and those of what it exports (SPEC.md, *A DLL for other languages*).

use super::coff_link::write_archive;
use super::image::{write_u16, write_u32};

const AMD64: u16 = 0x8664;
const EXTERNAL: u8 = 2;
const STATIC: u8 = 3;
/// A section named for the linker to find, which another member of the library may be the one to have.
const SECTION: u8 = 104;
const DATA: u32 = 0xC000_0040; // CNT_INITIALIZED_DATA | MEM_READ | MEM_WRITE
const ALIGN_2: u32 = 0x0020_0000;
const ALIGN_4: u32 = 0x0030_0000;
const ALIGN_8: u32 = 0x0040_0000;
/// A relocation to an address counted from where the program starts.
const ADDR32NB: u16 = 3;

/// The import library of the DLL `dll`, which exports `names`.
pub fn import_library(dll: &str, names: &[String]) -> Vec<u8> {
    let stem = dll.rsplit_once('.').map_or(dll, |(stem, _)| stem);
    let descriptor = format!("__IMPORT_DESCRIPTOR_{stem}");
    let last_descriptor = "__NULL_IMPORT_DESCRIPTOR";
    let last_thunk = format!("\x7f{stem}_NULL_THUNK_DATA");
    let mut dll_name: Vec<u8> = dll.bytes().chain([0]).collect();
    dll_name.resize(dll_name.len().next_multiple_of(2), 0);

    // The DLL's entry in the program's table of imports. It names the two members below, which end that
    // table and the DLL's list of functions, so that they are in the program with it.
    let entry = object(
        &[(".idata$2", ALIGN_4, &[0; 20], &[(12, 2), (0, 3), (16, 4)]), (".idata$6", ALIGN_2, &dll_name, &[])],
        &[
            (&descriptor, 1, EXTERNAL),
            (".idata$2", 1, SECTION),
            (".idata$6", 2, STATIC),
            (".idata$4", 0, SECTION),
            (".idata$5", 0, SECTION),
            (last_descriptor, 0, EXTERNAL),
            (&last_thunk, 0, EXTERNAL),
        ],
    );
    let table_end = object(&[(".idata$3", ALIGN_4, &[0; 20], &[])], &[(last_descriptor, 1, EXTERNAL)]);
    let list_end = object(&[(".idata$5", ALIGN_8, &[0; 8], &[]), (".idata$4", ALIGN_8, &[0; 8], &[])], &[(&last_thunk, 1, EXTERNAL)]);
    let mut members = vec![
        (dll, entry, vec![descriptor.clone()]),
        (dll, table_end, vec![last_descriptor.to_string()]),
        (dll, list_end, vec![last_thunk.clone()]),
    ];
    // Then a member for each function, in the short form: the linker makes the call's code itself.
    for name in names {
        let text: Vec<u8> = name.bytes().chain([0]).chain(dll.bytes()).chain([0]).collect();
        let mut bytes = vec![0; 20];
        write_u16(&mut bytes, 2, 0xFFFF);
        write_u16(&mut bytes, 6, AMD64);
        write_u32(&mut bytes, 12, text.len() as u32);
        write_u16(&mut bytes, 18, 1 << 2); // code, found by its name as it is here
        bytes.extend(text);
        members.push((dll, bytes, vec![format!("__imp_{name}"), name.clone()]));
    }
    write_archive(&members)
}

/// A section: its name, alignment, contents, and the places in them that are filled with an address, each
/// with the symbol's number.
type Section<'a> = (&'a str, u32, &'a [u8], &'a [(u32, u32)]);

/// An object file of `sections` and `symbols` (name, section counted from 1 or 0 for none, class).
fn object(sections: &[Section], symbols: &[(&str, u16, u8)]) -> Vec<u8> {
    let mut out = vec![0; 20 + 40 * sections.len()];
    write_u16(&mut out, 0, AMD64);
    write_u16(&mut out, 2, sections.len() as u16);
    write_u32(&mut out, 12, symbols.len() as u32);
    for (i, (name, align, bytes, places)) in sections.iter().enumerate() {
        let head = 20 + 40 * i;
        out[head..head + name.len()].copy_from_slice(name.as_bytes());
        write_u32(&mut out, head + 16, bytes.len() as u32);
        let at = out.len() as u32;
        write_u32(&mut out, head + 20, at);
        out.extend_from_slice(bytes);
        if !places.is_empty() {
            let at = out.len() as u32;
            write_u32(&mut out, head + 24, at);
            write_u16(&mut out, head + 32, places.len() as u16);
        }
        for (at, symbol) in *places {
            out.extend(at.to_le_bytes().into_iter().chain(symbol.to_le_bytes()).chain(ADDR32NB.to_le_bytes()));
        }
        write_u32(&mut out, head + 36, DATA | align);
    }
    let table = out.len() as u32;
    write_u32(&mut out, 8, table);
    let mut long = Vec::new();
    for (name, section, class) in symbols {
        let mut entry = [0; 18];
        if name.len() <= 8 {
            entry[..name.len()].copy_from_slice(name.as_bytes());
        } else {
            entry[4..8].copy_from_slice(&(4 + long.len() as u32).to_le_bytes());
            long.extend(name.bytes().chain([0]));
        }
        entry[12..14].copy_from_slice(&section.to_le_bytes());
        entry[16] = *class;
        out.extend(entry);
    }
    out.extend((4 + long.len() as u32).to_le_bytes());
    out.extend(long);
    out
}
