//! Object files joined into a program or a DLL (SPEC.md, *Object files*): Strata's own, as `coff.rs`
//! writes them, and a C compiler's. What one of them wants is looked for in the others, among the few
//! helpers a C compiler counts on (`helpers`), in the DLLs the program names, and in Windows' C runtime
//! and kernel, whose own lists of functions are read (`names`): no import library is needed.

use std::sync::Arc;

use super::image::{self, IMAGE_BASE, Image, Imports, TEXT_RVA, pad, write_u32, write_u64};
use super::{LinkOptions, LinkReport, helpers};
use crate::codegen::CompiledObject;
use crate::quick::{HashMap, HashSet};

const ARCHIVE_MAGIC: &[u8; 8] = b"!<arch>\n";

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_REL_AMD64_ABSOLUTE: u16 = 0x0000;
const IMAGE_REL_AMD64_ADDR64: u16 = 0x0001;
const IMAGE_REL_AMD64_ADDR32NB: u16 = 0x0003;
/// Relative to the byte after the field; the five that follow it, to one to five bytes further on.
const IMAGE_REL_AMD64_REL32: u16 = 0x0004;
const IMAGE_REL_AMD64_REL32_5: u16 = 0x0009;
const IMAGE_REL_AMD64_SECREL: u16 = 0x000B;
const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
const IMAGE_SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
const IMAGE_SCN_CNT_UNINITIALIZED_DATA: u32 = 0x0000_0080;
/// Section flags: for the linker to read (its options), and no part of the program.
const IMAGE_SCN_LNK_INFO: u32 = 0x0000_0200;
const IMAGE_SCN_LNK_REMOVE: u32 = 0x0000_0800;
/// Section flag: one of several copies of the same thing, of which a linker keeps one.
const IMAGE_SCN_LNK_COMDAT: u32 = 0x0000_1000;
/// Section flag: the section has more relocations than its header's 16-bit count can say.
const IMAGE_SCN_LNK_NRELOC_OVFL: u32 = 0x0100_0000;
/// Section flag: a compiler's debug information, which stays in the object file.
const IMAGE_SCN_MEM_DISCARDABLE: u32 = 0x0200_0000;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;
const IMAGE_SYM_CLASS_EXTERNAL: u8 = 2;
const IMAGE_SYM_CLASS_STATIC: u8 = 3;
/// How a section with copies is chosen: as the section it names is.
const IMAGE_COMDAT_SELECT_ASSOCIATIVE: u8 = 5;
/// A name with another to fall back on, where no object file defines it.
const IMAGE_SYM_CLASS_WEAK_EXTERNAL: u8 = 105;
const IMAGE_SYM_DTYPE_FUNCTION: u16 = 0x20;

#[derive(Debug, Clone)]
pub struct CoffReloc {
    pub offset: u32,
    pub sym_idx: u32,
    pub reloc_type: u16,
}

#[derive(Debug, Clone)]
pub struct CoffSection {
    pub name: String,
    pub data: Vec<u8>,
    pub relocs: Vec<CoffReloc>,
    /// What the section is (`IMAGE_SCN_*`).
    pub flags: u32,
    /// Where it is one of several copies: what they are copies of, or the number of the section it goes
    /// with, kept or left out as that one is.
    pub copy_of: Option<String>,
    pub goes_with: Option<usize>,
    /// The alignment its contents need where the linker places it (`IMAGE_SCN_ALIGN_*`; 16
    /// when the object does not say).
    pub align: usize,
    /// The size of uninitialized data (`.bss`), which has no bytes in the file.
    pub zero_size: usize,
}

#[derive(Debug, Clone)]
pub struct CoffSymbol {
    pub name: String,
    pub value: u32,
    /// The section it is in, counted from 1. 0 where it is in none: another object file's, or with a
    /// `value`, a variable of that size that any of them may hold (C's `int shared;`). -1 where `value`
    /// is a number and no place.
    pub section_num: i16,
    pub storage_class: u8,
    pub function: bool,
    /// The symbol a weak one falls back on.
    pub weak: Option<u32>,
}

impl CoffSymbol {
    fn defined(&self) -> bool {
        self.storage_class == IMAGE_SYM_CLASS_EXTERNAL && self.section_num > 0
    }

    /// The number it is, where it is no place.
    fn number(&self) -> Option<u32> {
        (self.section_num == -1).then_some(self.value)
    }

    /// The size of a variable any of the object files may hold.
    fn common(&self) -> Option<usize> {
        (self.storage_class == IMAGE_SYM_CLASS_EXTERNAL && self.section_num == 0 && self.value > 0).then_some(self.value as usize)
    }
}

#[derive(Debug, Clone)]
pub struct CoffObject {
    pub sections: Vec<CoffSection>,
    pub symbols: Vec<Option<CoffSymbol>>,
}

impl CoffObject {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 20 {
            return Err("COFF object too small".to_string());
        }
        let machine = read_u16(bytes, 0);
        if machine == 0 && read_u16(bytes, 2) == 0xFFFF {
            return Err("not an object file with machine code in the ordinary form: MSVC's /GL and /bigobj make others".to_string());
        }
        if machine != IMAGE_FILE_MACHINE_AMD64 {
            return Err(format!("unsupported COFF machine 0x{machine:04X} (expected AMD64)"));
        }
        let num_sections = read_u16(bytes, 2) as usize;
        let symtab_ptr = read_u32(bytes, 8) as usize;
        let num_symbols = read_u32(bytes, 12) as usize;
        let opt_hdr_size = read_u16(bytes, 16) as usize;

        // Every offset and count below comes from the file. Each is checked against what the
        // file holds before anything is read or set aside for it, so a damaged file is an
        // error and never a crash or a request for memory the file could not fill.
        let symtab = if num_symbols == 0 { Some(&[][..]) } else { file_range(bytes, symtab_ptr, num_symbols * 18) };
        let Some(symtab) = symtab else {
            return Err(format!(
                "truncated COFF symbol table: {num_symbols} symbols at offset {symtab_ptr} do not fit in a file of {} bytes",
                bytes.len()
            ));
        };
        // The string table follows the symbols: its size in 4 bytes, counting those 4, then
        // the names too long for a symbol's 8 bytes. A file that ends before it has none.
        let strtab_ptr = symtab_ptr + symtab.len();
        let strtab: &[u8] = match file_range(bytes, strtab_ptr, 4) {
            Some(size) if num_symbols > 0 => {
                let size = (read_u32(size, 0) as usize).max(4);
                file_range(bytes, strtab_ptr, size).ok_or_else(|| {
                    format!("truncated COFF string table: {size} bytes at offset {strtab_ptr} do not fit in a file of {} bytes", bytes.len())
                })?
            }
            _ => &[],
        };

        // Parse sections
        let sec_table = 20 + opt_hdr_size;
        if file_range(bytes, sec_table, num_sections * 40).is_none() {
            return Err("truncated COFF section header".to_string());
        }
        let mut sections = Vec::with_capacity(num_sections);
        // Sections do not share their bytes, so together they hold no more than the file does.
        // Without this, many headers naming the same bytes would be copied once for each.
        let mut claimed = 0usize;
        for i in 0..num_sections {
            let off = sec_table + i * 40;
            let raw_name = &bytes[off..off + 8];
            let name = String::from_utf8_lossy(raw_name).trim_end_matches('\0').to_string();
            // A name of more than 8 bytes is in the string table, `/` and where.
            let long = name.strip_prefix('/').and_then(|at| at.parse().ok()).and_then(|at| read_strtab_name(strtab, at));
            let name = long.unwrap_or(name);
            let raw_size = read_u32(bytes, off + 16) as usize;
            let raw_ptr = read_u32(bytes, off + 20) as usize;
            let reloc_ptr = read_u32(bytes, off + 24) as usize;
            let num_relocs = read_u16(bytes, off + 32) as usize;
            let characteristics = read_u32(bytes, off + 36);

            // A section with no place in the file (uninitialized data) has no bytes here.
            let data = if raw_size == 0 || raw_ptr == 0 {
                Vec::new()
            } else {
                let Some(data) = file_range(bytes, raw_ptr, raw_size) else {
                    return Err(format!(
                        "truncated COFF section {name}: {raw_size} bytes at offset {raw_ptr} do not fit in a file of {} bytes",
                        bytes.len()
                    ));
                };
                data.to_vec()
            };

            // A section with more relocations than the 16-bit count can say is flagged, its
            // count is 0xFFFF, and its table starts with one extra entry whose first field
            // holds the real count, that entry included.
            let truncated = || format!("truncated COFF relocation table of section {name}");
            let (first_reloc, num_relocs) = if characteristics & IMAGE_SCN_LNK_NRELOC_OVFL != 0 && num_relocs == 0xFFFF {
                let counted = read_u32(file_range(bytes, reloc_ptr, 10).ok_or_else(truncated)?, 0) as usize;
                if counted == 0 {
                    return Err(format!("section {name} is marked as having more than 65,535 relocations, but counts none"));
                }
                (reloc_ptr + 10, counted - 1)
            } else {
                (reloc_ptr, num_relocs)
            };
            let table = if num_relocs == 0 { &[][..] } else { file_range(bytes, first_reloc, num_relocs * 10).ok_or_else(truncated)? };
            claimed += data.len() + table.len();
            if claimed > bytes.len() {
                return Err(format!(
                    "malformed COFF object: its sections claim more bytes than the file's {}, so some overlap",
                    bytes.len()
                ));
            }
            let relocs = table
                .chunks_exact(10)
                .map(|entry| CoffReloc {
                    offset: read_u32(entry, 0),
                    sym_idx: read_u32(entry, 4),
                    reloc_type: read_u16(entry, 8),
                })
                .collect();
            sections.push(CoffSection {
                name,
                data,
                relocs,
                flags: characteristics,
                copy_of: None,
                goes_with: None,
                align: match (characteristics >> 20) & 0xF {
                    0 => 16,
                    n => 1usize << (n - 1),
                },
                zero_size: if characteristics & IMAGE_SCN_CNT_UNINITIALIZED_DATA != 0 && raw_ptr == 0 {
                    raw_size
                } else {
                    0
                },
            });
        }

        // Parse symbol table
        let mut symbols = vec![None; num_symbols];
        let mut seen_sections: HashSet<i16> = HashSet::default();
        let mut idx = 0usize;
        while idx < num_symbols {
            let off = symtab_ptr + idx * 18;
            let name = if read_u32(bytes, off) == 0 {
                let str_off = read_u32(bytes, off + 4) as usize;
                read_strtab_name(strtab, str_off).ok_or_else(|| {
                    format!(
                        "COFF symbol #{idx} has its name at offset {str_off} of the string table, which holds no name there ({} bytes)",
                        strtab.len()
                    )
                })?
            } else {
                String::from_utf8_lossy(&bytes[off..off + 8])
                    .trim_end_matches('\0')
                    .to_string()
            };
            let value = read_u32(bytes, off + 8);
            let section_num = i16::from_le_bytes([bytes[off + 12], bytes[off + 13]]);
            let storage_class = bytes[off + 16];
            let num_aux = bytes[off + 17] as usize;
            let function = read_u16(bytes, off + 14) == IMAGE_SYM_DTYPE_FUNCTION;
            let weak = (storage_class == IMAGE_SYM_CLASS_WEAK_EXTERNAL && num_aux > 0 && idx + 1 < num_symbols).then(|| read_u32(bytes, off + 18));
            // The first symbol of a section with copies is the section's own, and says how one is chosen; the
            // next is what they are copies of, if other files can name it. Where there is no other, the
            // section's own name says it.
            if let Some(sec) = usize::try_from(section_num).ok().and_then(|n| sections.get_mut(n.checked_sub(1)?))
                && sec.flags & IMAGE_SCN_LNK_COMDAT != 0
            {
                let said = seen_sections.contains(&section_num);
                if !said && storage_class == IMAGE_SYM_CLASS_STATIC && num_aux > 0 && idx + 1 < num_symbols {
                    seen_sections.insert(section_num);
                    if bytes[off + 18 + 14] == IMAGE_COMDAT_SELECT_ASSOCIATIVE {
                        sec.goes_with = (read_u16(bytes, off + 18 + 12) as usize).checked_sub(1);
                    } else {
                        sec.copy_of = Some(sec.name.clone());
                    }
                } else if said && sec.copy_of.as_ref() == Some(&sec.name) {
                    sec.copy_of = (storage_class == IMAGE_SYM_CLASS_EXTERNAL).then(|| name.clone());
                }
            }
            symbols[idx] = Some(CoffSymbol { name, value, section_num, storage_class, function, weak });
            idx += 1 + num_aux;
        }

        Ok(CoffObject { sections, symbols })
    }

    /// Return all external defined symbol names (`storage_class == 2`, `section_num > 0`).
    pub fn defined_external_symbols(&self) -> Vec<String> {
        self.symbols
            .iter()
            .flatten()
            .filter(|s| s.defined())
            .map(|s| s.name.clone())
            .collect()
    }

    /// The names its program needs and it does not define, but for `dll!Fn`, which says where it is.
    pub fn referenced_undefined_symbols(&self) -> Vec<String> {
        let mut seen = vec![false; self.symbols.len()];
        let mut out = Vec::new();
        for rel in self.sections.iter().filter(|sec| kind_of(sec).is_some()).flat_map(|sec| &sec.relocs) {
            let at = rel.sym_idx as usize;
            if let Some(Some(sym)) = self.symbols.get(at)
                && sym.section_num == 0 && sym.value == 0 && sym.weak.is_none() && !seen[at] && !sym.name.contains('!')
            {
                seen[at] = true;
                out.push(sym.name.clone());
            }
        }
        out
    }

    /// The symbol that stands for the weak `sym` where no object file has one of its own by that name, if
    /// it is a place in this one: C's `__attribute__((weak)) int f(...) { ... }`.
    fn fallback(&self, sym: &CoffSymbol) -> Option<&CoffSymbol> {
        self.symbols.get(sym.weak? as usize)?.as_ref().filter(|other| other.section_num > 0)
    }

    /// The name of each function Windows' table is given for this file, in the order it will have them:
    /// a part of one that a compiler set apart goes by the name before it. `kept` is which of its sections
    /// are in the program.
    fn functions(&self, kept: &[bool]) -> Vec<String> {
        // Where the functions with a name are, by section.
        let mut named: HashMap<i16, Vec<(u32, &str)>> = HashMap::default();
        for sym in self.symbols.iter().flatten().filter(|sym| sym.function && sym.section_num > 0) {
            named.entry(sym.section_num).or_default().push((sym.value, &sym.name));
        }
        named.values_mut().for_each(|at| at.sort());
        let mut found: Vec<(i16, u32)> = Vec::new();
        for sec in self.sections.iter().zip(kept).filter(|(sec, kept)| **kept && kind_of(sec) == Some(SecKind::Pdata)).map(|(sec, _)| sec) {
            for rel in sec.relocs.iter().filter(|rel| rel.offset % 12 == 0) {
                if let (Some(Some(sym)), Some(held)) = (self.symbols.get(rel.sym_idx as usize), file_range(&sec.data, rel.offset as usize, 4)) {
                    found.push((sym.section_num, sym.value.wrapping_add(read_u32(held, 0))));
                }
            }
        }
        found.sort_unstable();
        let name = |&(section, at): &(i16, u32)| {
            let names = named.get(&section)?;
            names[..names.partition_point(|n| n.0 <= at)].last().map(|n| n.1.to_string())
        };
        found.iter().map(|f| name(f).unwrap_or_default()).collect()
    }
}

#[derive(Debug, Clone)]
pub struct CoffArchiveMember {
    pub name: String,
    pub object: CoffObject,
}

#[derive(Debug, Clone)]
pub struct CoffArchive {
    pub members: Vec<CoffArchiveMember>,
    /// The DLL whose functions it names, where it does no more for one than that.
    pub names_dll: Option<String>,
}

impl CoffArchive {
    /// Returns true if `bytes` begins with the standard COFF/Unix `!<arch>\n` magic.
    pub fn is_archive(bytes: &[u8]) -> bool {
        bytes.len() >= ARCHIVE_MAGIC.len() && &bytes[..8] == ARCHIVE_MAGIC
    }

    /// Parse a standard `!<arch>\n` COFF `.lib` static archive into its AMD64 `.obj` members.
    /// Skips special linker directory members (`/`), longnames (`//`), and non-AMD64 import headers.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if !Self::is_archive(bytes) {
            return Err("not a COFF archive (missing !<arch>\\n magic)".to_string());
        }
        let mut pos = 8usize;
        let mut longnames: &[u8] = &[];
        let mut members = Vec::new();
        let mut names_dll = None;

        while pos + 60 <= bytes.len() {
            // Archive member headers are 2-byte aligned
            if !pos.is_multiple_of(2) {
                pos += 1;
                if pos + 60 > bytes.len() {
                    break;
                }
            }
            let hdr = &bytes[pos..pos + 60];
            if &hdr[58..60] != b"`\n" {
                return Err(format!("invalid COFF archive member header at offset {pos}"));
            }
            let raw_name = std::str::from_utf8(&hdr[0..16])
                .map_err(|_| format!("non-UTF8 archive member name at offset {pos}"))?
                .trim_end();
            let size_str = std::str::from_utf8(&hdr[48..58])
                .map_err(|_| format!("non-UTF8 archive member size at offset {pos}"))?
                .trim();
            let size: usize = size_str
                .parse()
                .map_err(|_| format!("invalid archive member size '{size_str}' at offset {pos}"))?;

            let data_start = pos + 60;
            let data_end = data_start + size;
            if data_end > bytes.len() {
                return Err(format!("truncated COFF archive member '{raw_name}'"));
            }
            let payload = &bytes[data_start..data_end];
            pos = data_end;
            if !pos.is_multiple_of(2) && pos < bytes.len() {
                pos += 1;
            }

            // Skip linker directory members `/` and record longnames table `//`
            if raw_name == "/" || raw_name == "/SYM64/" {
                continue;
            }
            if raw_name == "//" {
                longnames = payload;
                continue;
            }

            let name = if let Some(rest) = raw_name.strip_prefix('/') {
                if let Ok(off) = rest.trim().parse::<usize>() {
                    read_archive_longname(longnames, off)
                } else {
                    raw_name.to_string()
                }
            } else {
                raw_name.trim_end_matches('/').to_string()
            };

            // One function of a DLL: no code, but its name and then the DLL's after a header of 20 bytes.
            if payload.len() >= 20 && read_u16(payload, 0) == 0 && read_u16(payload, 2) == 0xFFFF && read_u16(payload, 4) == 0 {
                let dll = payload[20..].split(|&b| b == 0).nth(1).filter(|dll| !dll.is_empty());
                names_dll = names_dll.or(dll.map(|dll| String::from_utf8_lossy(dll).into_owned()));
                continue;
            }
            if payload.len() >= 20 && read_u16(payload, 0) == IMAGE_FILE_MACHINE_AMD64 {
                let object = CoffObject::parse(payload)
                    .map_err(|e| format!("archive member '{name}': {e}"))?;
                // The same in the older form: the member for the DLL itself has its name in `.idata$7`, or
                // `.idata$6`.
                if object.sections.iter().any(|sec| sec.name.starts_with(".idata$")) {
                    for sec in object.sections.iter().filter(|sec| matches!(sec.name.as_str(), ".idata$6" | ".idata$7")) {
                        let text = String::from_utf8_lossy(sec.data.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
                        names_dll = names_dll.or(Some(text).filter(|text| text.to_lowercase().ends_with(".dll")));
                    }
                    continue;
                }
                members.push(CoffArchiveMember { name, object });
            }
        }

        Ok(CoffArchive { members, names_dll })
    }
}

/// The member name at `off` in an archive's longnames member. A name ends with `/` and a line
/// feed, or as some tools write it, with a zero byte.
fn read_archive_longname(table: &[u8], off: usize) -> String {
    if off >= table.len() {
        return String::new();
    }
    let mut end = off;
    while end < table.len() && table[end] != 0 && table[end] != b'\n' {
        end += 1;
    }
    let name = String::from_utf8_lossy(&table[off..end]);
    name.strip_suffix('/').unwrap_or(&name).to_string()
}

/// The longest member name an archive header holds itself: its 16 bytes, less the `/` that
/// ends a name. A longer name is kept in the longnames member.
const ARCHIVE_SHORT_NAME: usize = 15;

fn push_archive_member(out: &mut Vec<u8>, name: &str, payload: &[u8]) {
    if !out.len().is_multiple_of(2) {
        out.push(b'\n');
    }
    let mut hdr = [b' '; 60];
    let nbytes = name.as_bytes();
    let nlen = nbytes.len().min(16);
    hdr[..nlen].copy_from_slice(&nbytes[..nlen]);
    hdr[16..17].copy_from_slice(b"0"); // date
    hdr[28..29].copy_from_slice(b"0"); // uid
    hdr[34..35].copy_from_slice(b"0"); // gid
    hdr[40..46].copy_from_slice(b"100644"); // mode
    let sz = payload.len().to_string();
    let sb = sz.as_bytes();
    hdr[48..48 + sb.len().min(10)].copy_from_slice(&sb[..sb.len().min(10)]);
    hdr[58] = b'`';
    hdr[59] = b'\n';
    out.extend_from_slice(&hdr);
    out.extend_from_slice(payload);
    if !out.len().is_multiple_of(2) {
        out.push(b'\n');
    }
}

/// Create a standard `!<arch>\n` COFF `.lib` static archive with a 1st linker symbol directory (`/`).
pub fn create_coff_archive(members: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let defining = members.iter().map(|&(name, raw)| {
        let object = CoffObject::parse(raw).map_err(|e| format!("archive member '{name}': {e}"))?;
        Ok((name, raw, object.defined_external_symbols()))
    });
    Ok(write_archive(&defining.collect::<Result<Vec<_>, String>>()?))
}

/// An archive of `members`: each one's name, its bytes, and the names it is found by.
pub(super) fn write_archive<B: AsRef<[u8]>>(members: &[(&str, B, Vec<String>)]) -> Vec<u8> {
    // A member's header has 16 bytes for its name. A longer name goes in the longnames member
    // (`//`), each ended by `/` and a line feed, and the header holds `/` and the name's offset
    // there. An archive with one symbol directory, as this is, is read that way by other tools.
    let mut longnames: Vec<u8> = Vec::new();
    let mut long_at: HashMap<&str, usize> = HashMap::default();
    let mut header_names: Vec<String> = Vec::with_capacity(members.len());
    for (name, ..) in members {
        let name = name.strip_suffix('/').unwrap_or(name);
        if name.len() <= ARCHIVE_SHORT_NAME {
            header_names.push(format!("{name}/"));
            continue;
        }
        let at = *long_at.entry(name).or_insert(longnames.len());
        if at == longnames.len() {
            longnames.extend_from_slice(name.as_bytes());
            longnames.extend_from_slice(b"/\n");
        }
        header_names.push(format!("/{at}"));
    }
    let longnames_len = if longnames.is_empty() { 0 } else { 60 + longnames.len().next_multiple_of(2) };

    // 1st linker member: how many names, where each one's member is, and the names, each ended by a 0.
    let count: usize = members.iter().map(|m| m.2.len()).sum();
    let names_len: usize = members.iter().flat_map(|m| &m.2).map(|name| name.len() + 1).sum();
    let mut at = 8 + 60 + (4 + 4 * count + names_len).next_multiple_of(2) + longnames_len;
    let mut directory = (count as u32).to_be_bytes().to_vec();
    for (_, raw, names) in members {
        for _ in names {
            directory.extend_from_slice(&(at as u32).to_be_bytes());
        }
        at += 60 + raw.as_ref().len().next_multiple_of(2);
    }
    for name in members.iter().flat_map(|m| &m.2) {
        directory.extend(name.bytes().chain([0]));
    }

    let mut out = Vec::with_capacity(at);
    out.extend_from_slice(ARCHIVE_MAGIC);
    push_archive_member(&mut out, "/", &directory);
    if !longnames.is_empty() {
        push_archive_member(&mut out, "//", &longnames);
    }
    for (header_name, (_, raw, _)) in header_names.iter().zip(members) {
        push_archive_member(&mut out, header_name, raw.as_ref());
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecKind {
    Text,
    Rdata,
    Data,
    /// `.pdata`: the `RUNTIME_FUNCTION` entries that tell Windows how to unwind each function.
    Pdata,
    /// What starts as zeros, after `.data`, of which the file holds nothing.
    Zeros,
}

/// Thread-locals: `.tls`, and `.tls$...` in the order of their names, as grouped sections are.
fn is_tls(sec: &CoffSection) -> bool {
    sec.name == ".tls" || sec.name.starts_with(".tls$")
}

/// Where a section goes, by what it is; nowhere where it is for a linker or a debugger to read, or one of
/// the lists of a protection this linker does not set up (Control Flow Guard's).
fn kind_of(sec: &CoffSection) -> Option<SecKind> {
    const LISTS: [&str; 6] = [".gfids", ".giats", ".gljmp", ".gehcont", ".gxfg", ".voltbl"];
    if sec.flags & (IMAGE_SCN_LNK_INFO | IMAGE_SCN_LNK_REMOVE | IMAGE_SCN_MEM_DISCARDABLE) != 0 || LISTS.iter().any(|list| sec.name.starts_with(list)) {
        return None;
    }
    if is_tls(sec) {
        return Some(SecKind::Data);
    }
    if sec.name.starts_with(".pdata") {
        return Some(SecKind::Pdata);
    }
    if sec.flags & (IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE) != 0 {
        return Some(SecKind::Text);
    }
    if sec.flags & IMAGE_SCN_CNT_UNINITIALIZED_DATA != 0 {
        return Some(SecKind::Zeros);
    }
    if sec.flags & IMAGE_SCN_CNT_INITIALIZED_DATA == 0 {
        return None;
    }
    Some(if sec.flags & IMAGE_SCN_MEM_WRITE != 0 { SecKind::Data } else { SecKind::Rdata })
}

/// The section's list of functions C's start-up code would call before `main`, as it does to make a C++
/// file's global objects, if it is one.
fn runs_before_main(sec: &CoffSection) -> bool {
    let listed = sec.name.starts_with(".CRT$XC") || sec.name.starts_with(".CRT$XI") || sec.name.starts_with(".ctors") || sec.name.starts_with(".init_array");
    listed && sec.data.iter().any(|&b| b != 0) | !sec.relocs.is_empty()
}

/// Which sections of each of `files` go in the program: of several copies of one thing, the first.
fn kept(files: &[(String, Arc<CoffObject>)]) -> Vec<Vec<bool>> {
    let mut have: HashSet<&str> = HashSet::default();
    let each = files.iter().map(|(_, object)| {
        let first: Vec<bool> = object.sections.iter().map(|sec| sec.copy_of.as_ref().is_none_or(|of| have.insert(of))).collect();
        let kept = |at: usize| {
            // A section may go with one that itself goes with another; no chain is as long as the list.
            let end = (0..object.sections.len()).try_fold(at, |at, _| object.sections.get(at).and_then(|sec| sec.goes_with).ok_or(at));
            let (Ok(end) | Err(end)) = end;
            first.get(end).copied().unwrap_or(true)
        };
        (0..object.sections.len()).map(kept).collect()
    });
    each.collect()
}

/// The object files a program may be joined with, each called by the name its file was given. One goes in
/// where something in the program wants it.
#[derive(Debug, Default, Clone)]
pub struct Pool {
    files: Vec<(String, Arc<CoffObject>)>,
    /// Which of them has each name, and how: the first of those that have it best.
    has: HashMap<String, (Has, usize)>,
}

/// How an object file has a name, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Has {
    /// It defines it.
    Own,
    /// It has a variable that any of them may hold.
    Shared,
    /// It has one to use where no other does.
    Weak,
}

impl Pool {
    /// Add the object file, or the `.lib` of them, `name`, which holds `bytes`.
    pub fn add(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if !CoffArchive::is_archive(bytes) {
            self.push(name.to_string(), CoffObject::parse(bytes).map_err(|e| format!("{name}: {e}"))?);
            return Ok(());
        }
        let archive = CoffArchive::parse(bytes).map_err(|e| format!("{name}: {e}"))?;
        if let (true, Some(dll)) = (archive.members.is_empty(), &archive.names_dll) {
            return Err(format!(
                "{name} has no code in it, only the names of what {dll} has: call that by `extern \"{dll}\"`, and list {dll} in `files` in strata.toml if the program brings it"
            ));
        }
        for member in archive.members {
            self.push(format!("{name}({})", member.name), member.object);
        }
        Ok(())
    }

    fn push(&mut self, name: String, object: CoffObject) {
        for sym in object.symbols.iter().flatten() {
            let how = if sym.defined() {
                Has::Own
            } else if sym.common().is_some() {
                Has::Shared
            } else if object.fallback(sym).is_some() {
                Has::Weak
            } else {
                continue;
            };
            let new = (how, self.files.len());
            let has = self.has.entry(sym.name.clone()).or_insert(new);
            if new.0 < has.0 {
                *has = new;
            }
        }
        self.files.push((name, Arc::new(object)));
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether one of them has `name`.
    pub fn defines(&self, name: &str) -> bool {
        self.has.contains_key(name)
    }

    /// The object files that have the names `wanted`, and what those want in turn, in the order they were
    /// added, but for the names in `have`; then the helpers they want.
    pub fn pull(&self, wanted: Vec<String>, have: &HashSet<String>) -> Pulled {
        let mut left = wanted;
        let mut seen: HashSet<String> = HashSet::default();
        let mut taken = vec![false; self.files.len()];
        let mut helpers: Vec<(String, Arc<CoffObject>)> = Vec::new();
        let mut missing = Vec::new();
        while let Some(name) = left.pop() {
            if have.contains(&name) || !seen.insert(name.clone()) {
                continue;
            }
            if let Some(&(_, at)) = self.has.get(&name) {
                if !taken[at] {
                    taken[at] = true;
                    let object = &self.files[at].1;
                    left.extend(object.referenced_undefined_symbols());
                    // Another's own goes before a weak one of this file, which goes by it too.
                    let weak = object.symbols.iter().flatten().filter(|sym| sym.weak.is_some());
                    left.extend(weak.filter(|sym| self.has.get(&sym.name).is_some_and(|has| has.0 != Has::Weak)).map(|sym| sym.name.clone()));
                }
            } else if let Some(helper) = helpers::object(&name) {
                left.extend(helper.referenced_undefined_symbols());
                helpers.push((name, Arc::new(helper)));
            } else {
                missing.push(name);
            }
        }
        helpers.sort_by(|a, b| a.0.cmp(&b.0));
        missing.sort();
        let files = self.files.iter().zip(&taken).filter(|(_, taken)| **taken).map(|(file, _)| file.clone()).chain(helpers).collect();
        Pulled { files, missing }
    }
}

/// The object files a program is joined with.
#[derive(Debug, Default, Clone)]
pub struct Pulled {
    files: Vec<(String, Arc<CoffObject>)>,
    /// What they want that none of them has.
    pub missing: Vec<String>,
}

impl Pulled {
    /// The names of their functions in the order Windows' table of them will have, after the program's.
    pub fn functions(&self) -> Vec<String> {
        self.files.iter().zip(kept(&self.files)).flat_map(|((_, object), kept)| object.functions(&kept)).collect()
    }
}

/// The DLLs a program brings with it and loads itself: a function of one is called through the program's
/// own table of them.
#[derive(Debug, Default, Clone)]
pub struct OwnCalls {
    /// The table's name.
    pub table: String,
    /// Where in it the address of each function that an object file wants is, by its name.
    pub places: HashMap<String, u32>,
}

/// A DLL a program names, and what it exports, where that is known: Windows' own is read where it is.
pub type NamedDll = (String, Option<HashSet<String>>);

/// Link multiple AMD64 COFF `.obj` binaries and/or `.lib` static archives into a standalone native Windows PE32+ `.exe`.
/// Archive members are pulled in on demand to satisfy undefined symbols; unused archive members are omitted.
pub fn link_coff_objects(objects: &[&[u8]]) -> Result<Vec<u8>, String> {
    let names: Vec<String> = objects
        .iter()
        .enumerate()
        .map(|(i, raw)| if CoffArchive::is_archive(raw) { format!("archive #{i}") } else { format!("object #{i}") })
        .collect();
    let named: Vec<(&str, &[u8])> = names.iter().map(String::as_str).zip(objects.iter().copied()).collect();
    link_named_coff_objects(&named)
}

/// [`link_coff_objects`], with a name for each input: the one an error calls it by.
pub fn link_named_coff_objects(objects: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    link_named_coff_objects_as(objects, &LinkOptions::default())
}

/// [`link_named_coff_objects`], as `options` say.
pub fn link_named_coff_objects_as(objects: &[(&str, &[u8])], options: &LinkOptions) -> Result<Vec<u8>, String> {
    let mut files: Vec<(String, Arc<CoffObject>)> = Vec::new();
    let mut pool = Pool::default();
    for (name, raw) in objects {
        if CoffArchive::is_archive(raw) {
            pool.add(name, raw)?;
        } else {
            files.push((name.to_string(), Arc::new(CoffObject::parse(raw).map_err(|e| format!("{name}: {e}"))?)));
        }
    }
    let have: HashSet<String> = files.iter().flat_map(|(_, object)| object.defined_external_symbols()).collect();
    let wanted = files.iter().flat_map(|(_, object)| object.referenced_undefined_symbols()).collect();
    files.extend(pool.pull(wanted, &have).files);
    // The DLLs they name themselves, as Strata's do.
    let mut dlls: Vec<NamedDll> = Vec::new();
    for sym in files.iter().flat_map(|(_, object)| object.symbols.iter().flatten()).filter(|sym| sym.section_num == 0) {
        if let Some((dll, _)) = sym.name.split_once('!')
            && !dlls.iter().any(|d| d.0.eq_ignore_ascii_case(dll))
        {
            dlls.push((dll.to_string(), None));
        }
    }
    join(&files, options, &OwnCalls::default(), dlls, None).map(|joined| joined.report.exe_bytes)
}

/// A program or DLL of `obj`, Strata's part of it, joined with `pulled`: what they call is looked for in
/// `own` and in the DLLs `dlls` as well.
pub fn link_joined(obj: &CompiledObject, pulled: &Pulled, options: &LinkOptions, own: &OwnCalls, dlls: Vec<NamedDll>) -> Result<LinkReport, String> {
    let part = CoffObject::parse(&super::emit_coff_obj(obj)).expect("what this compiler writes it can read");
    let mut files = vec![("the program".to_string(), Arc::new(part))];
    files.extend(pulled.files.iter().cloned());
    // A debugger tells the `.pdb` of one build from another's by what went into it.
    let guid = options.debug_pdb_path.as_ref().map(|path| {
        let mut guid = super::pe::pdb_guid(path, obj);
        for (_, object) in &pulled.files {
            for sec in &object.sections {
                let mixed = u64::from_le_bytes(guid[..8].try_into().expect("8 bytes")).rotate_left(7) ^ crate::module::content_hash(&sec.data);
                guid[..8].copy_from_slice(&mixed.to_le_bytes());
            }
        }
        guid
    });
    let Joined { mut report, section_headers, functions } = join(&files, options, own, dlls, guid)?;
    if let (Some(path), Some(guid)) = (&options.debug_pdb_path, guid) {
        let module_name = path.strip_suffix(".pdb").map_or(path.clone(), |stem| format!("{stem}.exe"));
        report.pdb_bytes = Some(super::pdb::write_pdb(&super::pdb::PdbInput {
            obj,
            guid,
            age: 1,
            section_headers: &section_headers,
            module_name: &module_name,
            types: &obj.debug_types,
            joined: &functions,
        }));
    }
    Ok(report)
}

/// The object files' sections, put together by what they are.
#[derive(Default)]
struct Merged {
    text: Vec<u8>,
    rdata: Vec<u8>,
    data: Vec<u8>,
    pdata: Vec<u8>,
    /// How much starts as zeros, after `data`.
    zeros: usize,
    /// The strictest alignment among the read-only sections and among the zeros: where they start.
    rdata_align: usize,
    zeros_align: usize,
}

impl Merged {
    /// Room for `sec` where it is aligned as it asks, and what it holds put there. An `align(16)` global, or
    /// a C compiler's vector constants, stay aligned in the program.
    fn add(&mut self, kind: SecKind, sec: &CoffSection) -> usize {
        let align = sec.align.max(1);
        let (bytes, align) = match kind {
            SecKind::Zeros => {
                self.zeros_align = self.zeros_align.max(align);
                let at = self.zeros.next_multiple_of(align);
                self.zeros = at + sec.zero_size.max(sec.data.len());
                return at;
            }
            SecKind::Text => (&mut self.text, align.max(16)),
            SecKind::Rdata => {
                self.rdata_align = self.rdata_align.max(align);
                (&mut self.rdata, align)
            }
            SecKind::Data => (&mut self.data, align),
            // Its entries are of 12 bytes and gathered into one table.
            SecKind::Pdata => (&mut self.pdata, 4),
        };
        let at = bytes.len().next_multiple_of(align);
        bytes.resize(at, if kind == SecKind::Text { 0x90 } else { 0 });
        bytes.extend_from_slice(&sec.data);
        bytes.resize(bytes.len() + sec.zero_size, 0);
        at
    }
}

/// Where a name that no object file defines is found.
#[derive(Clone, Copy)]
enum Found {
    /// The word its address is in: Windows fills it in (by the DLL's number and the function's),
    Slot(usize, usize),
    /// the program does as it loads its own DLLs,
    Own(u32),
    /// or it is written when linking (by its place among `cells`).
    Cell(usize),
    /// A jump through one of the first two, in the code.
    Jump(usize),
    /// Where the program starts in memory (`__ImageBase`).
    Start,
}

/// What `dll` exports, where it is one of Windows' own.
fn exported(dll: &str) -> Option<HashSet<String>> {
    let file = if std::path::Path::new(dll).extension().is_some() { dll.to_string() } else { format!("{dll}.dll") };
    // No more than a name: one with a folder in it is not Windows'.
    if file.contains(['/', '\\', ':']) {
        return None;
    }
    let bytes = std::fs::read(std::path::Path::new(&std::env::var_os("SystemRoot")?).join("System32").join(file)).ok()?;
    let report = crate::inspect::inspect_pe64(&bytes).ok()?;
    Some(report.exports.into_iter().map(|(name, _)| name).collect())
}

/// Looks for a function in the DLLs `named`, then in Windows' C runtime and kernel, each read once it is
/// needed.
struct Dlls(Vec<NamedDll>);

impl Dlls {
    fn new(mut named: Vec<NamedDll>) -> Self {
        named.extend(["ucrtbase.dll", "kernel32.dll"].map(|dll| (dll.to_string(), None)));
        Self(named)
    }

    /// The first of them that has `name`.
    fn with(&mut self, name: &str) -> Option<&str> {
        let has = |(dll, names): &mut NamedDll| names.get_or_insert_with(|| exported(dll).unwrap_or_default()).contains(name);
        let at = self.0.iter_mut().position(has)?;
        Some(&self.0[at].0)
    }
}

/// What [`join`] makes.
struct Joined {
    report: LinkReport,
    section_headers: Vec<u8>,
    /// Each function of a file but the first, and where it is in the code.
    functions: Vec<(String, u32)>,
}

/// Join `files` as `options` say. `guid` is the `.pdb`'s.
fn join(files: &[(String, Arc<CoffObject>)], options: &LinkOptions, own: &OwnCalls, dlls: Vec<NamedDll>, guid: Option<[u8; 16]>) -> Result<Joined, String> {
    for (name, object) in files {
        if object.sections.iter().any(runs_before_main) {
            return Err(format!(
                "{name} has code that runs before `main`, as C++'s global objects do, and only C's own start-up code runs it: build it as a DLL and call that"
            ));
        }
    }
    let kept = kept(files);
    for (f, (file, object)) in files.iter().enumerate() {
        let too_far = |(s, sec): &(usize, &CoffSection)| kept[f][*s] && kind_of(sec).is_some() && sec.align > super::image::SECTION_ALIGN as usize;
        if let Some((_, sec)) = object.sections.iter().enumerate().find(too_far) {
            return Err(format!("{file}: section {} asks to be aligned to {} bytes: nothing in a program can be aligned to more than {}", sec.name, sec.align, super::image::SECTION_ALIGN));
        }
    }
    let mut merged = Merged { rdata_align: 16, zeros_align: 16, ..Merged::default() };
    // Where each file's sections are.
    let mut places: Vec<Vec<Option<(SecKind, usize)>>> = files.iter().map(|(_, object)| vec![None; object.sections.len()]).collect();

    // Thread-locals form the TLS template: first in `.data`, where their symbols and pointers resolve as
    // any data's do. The loader copies the template for each thread.
    let mut tls_parts: Vec<(&str, usize, usize)> = Vec::new();
    for (f, (_, object)) in files.iter().enumerate() {
        tls_parts.extend(object.sections.iter().enumerate().filter(|(s, sec)| kept[f][*s] && is_tls(sec)).map(|(s, sec)| (sec.name.as_str(), f, s)));
    }
    tls_parts.sort_by(|a, b| a.0.cmp(b.0));
    let mut tls_align = 8usize;
    for &(_, f, s) in &tls_parts {
        let sec = &files[f].1.sections[s];
        tls_align = tls_align.max(sec.align);
        places[f][s] = Some((SecKind::Data, merged.add(SecKind::Data, sec)));
    }
    let has_tls = !tls_parts.is_empty();
    pad(&mut merged.data, 16);
    let tls_end = merged.data.len();

    // Each name defined: where, and by which file.
    let mut names: HashMap<&str, (SecKind, usize, usize)> = HashMap::default();
    // Those defined by two files, with the two.
    let mut duplicates: Vec<(&str, usize, usize)> = Vec::new();
    let mut commons: Vec<(&str, usize, usize)> = Vec::new();
    for (f, (file, object)) in files.iter().enumerate() {
        for (s, sec) in object.sections.iter().enumerate() {
            if let (None, Some(kind), true) = (places[f][s], kind_of(sec), kept[f][s]) {
                places[f][s] = Some((kind, merged.add(kind, sec)));
            }
        }
        for sym in object.symbols.iter().flatten() {
            if let Some(size) = sym.common() {
                commons.push((&sym.name, size, f));
            }
            if !sym.defined() {
                continue;
            }
            let Some(sec) = object.sections.get(sym.section_num as usize - 1) else { continue };
            let Some((kind, base)) = places[f][sym.section_num as usize - 1] else { continue };
            check_symbol_in_section(sym, sec, file)?;
            match names.get(sym.name.as_str()) {
                None => {
                    names.insert(&sym.name, (kind, base + sym.value as usize, f));
                }
                // A COMDAT section is one of several copies of the same thing: the first is kept, and the
                // others are not a second definition.
                Some(&(_, _, first)) if first != f && sec.flags & IMAGE_SCN_LNK_COMDAT == 0 => duplicates.push((&sym.name, first, f)),
                Some(_) => {}
            }
        }
    }

    // A name defined twice is an error when it is used: when some object refers to it, or when
    // it is the program's entry. Which definition was meant cannot be known. A name nothing refers
    // to is no mistake: two objects may each have an `up fn` of one name that only they call.
    if !duplicates.is_empty() {
        // Also one that asks for it weakly, holds a variable that any may, or reaches it as a DLL's.
        let mut used: HashSet<&str> = HashSet::from_iter(["_start"]);
        for (_, object) in files {
            let named = object.sections.iter().flat_map(|sec| &sec.relocs).filter_map(|rel| object.symbols.get(rel.sym_idx as usize)?.as_ref());
            used.extend(named.filter(|sym| sym.section_num == 0).map(|sym| sym.name.strip_prefix("__imp_").unwrap_or(&sym.name)));
        }
        if let Some((name, first, second)) = duplicates.iter().find(|(name, ..)| used.contains(*name)) {
            let what = if *name == "_start" { " (the program's entry: each of these objects has a `main`)" } else { "" };
            return Err(format!("duplicate symbol '{name}'{what}: defined in {} and in {}", files[*first].0, files[*second].0));
        }
    }

    // A variable any of the files may hold, where none has one of its own: as large as the largest asks.
    commons.sort_by(|a, b| a.0.cmp(b.0).then(b.1.cmp(&a.1)));
    commons.dedup_by(|a, b| a.0 == b.0);
    for (name, size, f) in commons {
        if !names.contains_key(name) {
            let at = merged.zeros.next_multiple_of(size.next_power_of_two().min(16));
            merged.zeros = at + size;
            names.insert(name, (SecKind::Zeros, at, f));
        }
    }

    // One to use where no file has another: the first.
    for (f, (file, object)) in files.iter().enumerate() {
        for sym in object.symbols.iter().flatten() {
            if let Some(other) = object.fallback(sym)
                && let Some(&Some((kind, base))) = places[f].get(other.section_num as usize - 1)
            {
                check_symbol_in_section(other, &object.sections[other.section_num as usize - 1], file)?;
                names.entry(&sym.name).or_insert((kind, base + other.value as usize, f));
            }
        }
    }

    // The module's TLS index, unless an input (such as a C runtime's `tlssup`) defines it.
    if has_tls && !names.contains_key("_tls_index") {
        pad(&mut merged.data, 8);
        names.insert("_tls_index", (SecKind::Data, merged.data.len(), usize::MAX));
        merged.data.extend_from_slice(&[0u8; 8]);
    }

    // What is the program's own, the first file's, goes by a name no other file sees.
    let own_place = |name: &str| {
        let (_, object) = files.first()?;
        let sym = object.symbols.iter().flatten().find(|sym| sym.section_num > 0 && sym.name == name)?;
        places[0].get(sym.section_num as usize - 1)?.map(|(kind, base)| (kind, base + sym.value as usize))
    };
    let entry = if options.is_dll { own_place("DllMain") } else { names.get("_start").map(|&(kind, off, _)| (kind, off)) };
    let Some((SecKind::Text, entry)) = entry else {
        return Err(format!("linker error: entry symbol '{}' not found in any input .obj", if options.is_dll { "DllMain" } else { "_start" }));
    };

    // Where each other name the files refer to is.
    let mut imports = Imports::default();
    let mut found: HashMap<&str, Found> = HashMap::default();
    let mut cells: Vec<(SecKind, usize)> = Vec::new();
    let mut jumps: Vec<(usize, Found)> = Vec::new();
    let mut missing: Vec<(&str, usize)> = Vec::new();
    let mut dlls = Dlls::new(dlls);
    for (f, (_, object)) in files.iter().enumerate() {
        let mut seen = vec![false; object.symbols.len()];
        for rel in object.sections.iter().zip(&places[f]).filter(|(_, place)| place.is_some()).flat_map(|(sec, _)| &sec.relocs) {
            let at = rel.sym_idx as usize;
            let Some(Some(sym)) = object.symbols.get(at) else { continue };
            let name = sym.name.as_str();
            // The weak `dll!Fn` of an object of Strata's says where it is; what it falls back on is for others.
            let elsewhere = sym.weak.is_some() && !name.contains('!');
            if std::mem::replace(&mut seen[at], true) || sym.section_num != 0 || names.contains_key(name) || elsewhere || found.contains_key(name) {
                continue;
            }
            if name == "__ImageBase" {
                found.insert(name, Found::Start);
                continue;
            }
            if let Some((dll, function)) = name.split_once('!') {
                if dll.is_empty() || function.is_empty() {
                    return Err(format!("malformed import symbol '{name}' (an import is written dll!function)"));
                }
                let (dll, function) = imports.add(dll, function);
                found.insert(name, Found::Slot(dll, function));
                continue;
            }
            // `__imp_x` is the word `x`'s address is in.
            let (function, itself) = name.strip_prefix("__imp_").map_or((name, true), |function| (function, false));
            if !itself && let Some(&(kind, off, _)) = names.get(function) {
                found.insert(name, Found::Cell(cells.len()));
                cells.push((kind, off));
                continue;
            }
            let word = match own.places.get(function) {
                Some(&place) => Found::Own(place),
                None => match dlls.with(function) {
                    Some(dll) => {
                        let (dll, function) = imports.add(dll, function);
                        Found::Slot(dll, function)
                    }
                    None => {
                        missing.push((name, f));
                        continue;
                    }
                },
            };
            found.insert(name, if itself { Found::Jump(jumps.len()) } else { word });
            if itself {
                // `jmp [word]`, the word's place filled in below.
                pad(&mut merged.text, 2);
                jumps.push((merged.text.len(), word));
                merged.text.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
            }
        }
    }
    if !missing.is_empty() {
        return Err(not_found(&missing, files));
    }
    if has_tls {
        imports.for_thread_locals();
    }

    // The sections' places
    if merged.text.is_empty() {
        merged.text.push(0xC3);
    }
    let rdata_rva = image::after(TEXT_RVA, merged.text.len());
    let mut rdata: Vec<u8> = Vec::new();
    let tables = image::import_tables(&mut rdata, rdata_rva, &imports);
    let mut exports: Vec<(String, u32)> = Vec::new();
    let mut export_table = None;
    if options.is_dll && !options.exports.is_empty() {
        // Each is in the first file, which begins the code.
        exports.extend(options.exports.iter().map(|(name, off)| (name.clone(), TEXT_RVA + *off as u32)));
        exports.sort();
        export_table = Some(image::export_table(&mut rdata, rdata_rva, &options.dll_name, &exports));
    }
    // The section starts on a page, so an offset aligned to the strictest section is enough.
    pad(&mut rdata, merged.rdata_align);
    let user_rdata = rdata.len();
    rdata.append(&mut merged.rdata);
    pad(&mut rdata, 4);
    let pdata = rdata.len();
    rdata.append(&mut merged.pdata);
    let pdata_size = (rdata.len() - pdata) / 12 * 12;
    let debug = options.debug_pdb_path.as_ref().zip(guid).map(|(path, guid)| image::debug_directory(&mut rdata, rdata_rva, path, &guid));
    pad(&mut rdata, 8);
    let cells_at = rdata.len();
    rdata.resize(cells_at + 8 * cells.len(), 0);
    // The TLS directory, unless an input brings its own (`_tls_used`, the C runtime's).
    let own_tls = has_tls && !names.contains_key("_tls_used");
    let tls_at = rdata.len();
    if own_tls {
        rdata.resize(tls_at + 40 + 8, 0);
    }
    // What gives the cookie by which a C function checks its stack a value of its own at each start.
    let cookie = names.get(helpers::COOKIE_NAME).copied();
    let load_config_at = rdata.len();
    if cookie.is_some() {
        rdata.resize(load_config_at + LOAD_CONFIG_BYTES as usize, 0);
        write_u32(&mut rdata, load_config_at, LOAD_CONFIG_BYTES);
    }
    let data_rva = image::after(rdata_rva, rdata.len());
    let zeros_at = merged.data.len().next_multiple_of(merged.zeros_align);
    // The code reaches everything by an offset of 32 bits, one of them the sign.
    let total = data_rva as usize + zeros_at + merged.zeros;
    if total > i32::MAX as usize {
        return Err(format!("the program would take {total} bytes of memory; it can take at most 2 GiB (variables of an object file count, though they start as zeros)"));
    }
    let data_size = (zeros_at + merged.zeros).max(8);
    let place = |kind: SecKind, off: usize| -> u32 {
        off as u32
            + match kind {
                SecKind::Text => TEXT_RVA,
                SecKind::Rdata => rdata_rva + user_rdata as u32,
                SecKind::Pdata => rdata_rva + pdata as u32,
                SecKind::Data => data_rva,
                SecKind::Zeros => data_rva + zeros_at as u32,
            }
    };
    let own_table = own_place(&own.table).map_or(0, |(kind, off)| place(kind, off));
    assert!(own_table != 0 || own.places.is_empty(), "the table of the program's own DLLs is in the program");
    let place_of = |found: Found| -> u32 {
        match found {
            Found::Slot(dll, function) => tables.slots[dll][function],
            Found::Own(at) => own_table + at,
            Found::Cell(n) => rdata_rva + (cells_at + 8 * n) as u32,
            Found::Jump(n) => TEXT_RVA + jumps[n].0 as u32,
            Found::Start => 0,
        }
    };

    // Each absolute address is written for the base the image asks for and noted: Windows adds to it how
    // far it moved the image.
    let mut absolute: Vec<u32> = Vec::new();
    for (n, &(kind, off)) in cells.iter().enumerate() {
        write_u64(&mut rdata, cells_at + 8 * n, IMAGE_BASE + place(kind, off) as u64);
        absolute.push(rdata_rva + (cells_at + 8 * n) as u32);
    }
    for &(at, word) in &jumps {
        let from = TEXT_RVA + at as u32 + 6;
        write_u32(&mut merged.text, at + 2, place_of(word).wrapping_sub(from));
    }
    if own_tls {
        let index = names.get("_tls_index").map_or(0, |&(kind, off, _)| place(kind, off));
        image::tls_directory(&mut rdata, rdata_rva, tls_at, (data_rva, data_rva + tls_end as u32), index, tls_align, &mut absolute);
    }
    if let Some((kind, off, _)) = cookie {
        write_u64(&mut rdata, load_config_at + LOAD_CONFIG_COOKIE, IMAGE_BASE + place(kind, off) as u64);
        absolute.push(rdata_rva + (load_config_at + LOAD_CONFIG_COOKIE) as u32);
    }

    for (f, (file, object)) in files.iter().enumerate() {
        // Where the symbol numbered `at` is.
        let target = |at: u32| -> Result<u32, String> {
            let mut at = at;
            loop {
                let sym = object.symbols.get(at as usize).and_then(|s| s.as_ref()).ok_or_else(|| format!("{file}: there is no symbol #{at}"))?;
                let first_copy = || names.get(sym.name.as_str()).map(|&(kind, off, _)| place(kind, off));
                if sym.section_num > 0 {
                    let sec = object.sections.get(sym.section_num as usize - 1).ok_or_else(|| format!("{file}: unknown section {}", sym.section_num))?;
                    // Every file goes by the one copy kept of what several have.
                    if sym.defined() && sec.flags & IMAGE_SCN_LNK_COMDAT != 0 && let Some(kept) = first_copy() {
                        return Ok(kept);
                    }
                    let (kind, base) = places[f][sym.section_num as usize - 1].ok_or_else(|| format!("{file}: '{}' is in section {}, which is no part of a program", sym.name, sec.name))?;
                    check_symbol_in_section(sym, sec, file)?;
                    return Ok(place(kind, base + sym.value as usize));
                }
                if let Some(at) = first_copy().or_else(|| found.get(sym.name.as_str()).map(|&found| place_of(found))) {
                    return Ok(at);
                }
                match sym.weak {
                    // It falls back on a symbol that does not itself fall back on another.
                    Some(other) if object.symbols.get(other as usize).is_some_and(|s| s.as_ref().is_some_and(|s| s.weak.is_none())) => at = other,
                    _ => return Err(not_found(&[(&sym.name, f)], files)),
                }
            }
        };
        // The number that stands for the symbol numbered `at`: 0 for C's `__attribute__((weak)) extern int f(void);`
        // where no file has an `f`, which the program asks by `if (f)`.
        let number = |at: u32| -> Option<u32> {
            let sym = object.symbols.get(at as usize)?.as_ref()?;
            let falls_back = sym.section_num == 0 && !names.contains_key(sym.name.as_str()) && !found.contains_key(sym.name.as_str());
            sym.number().or_else(|| object.symbols.get(sym.weak.filter(|_| falls_back)? as usize)?.as_ref()?.number())
        };
        for (sec, at) in object.sections.iter().zip(&places[f]) {
            let Some((kind, base)) = *at else { continue };
            for rel in &sec.relocs {
                let width = match rel.reloc_type {
                    IMAGE_REL_AMD64_ABSOLUTE => continue,
                    IMAGE_REL_AMD64_ADDR64 => 8,
                    IMAGE_REL_AMD64_ADDR32NB | IMAGE_REL_AMD64_SECREL | IMAGE_REL_AMD64_REL32..=IMAGE_REL_AMD64_REL32_5 => 4,
                    other => return Err(format!("{file}: unsupported COFF relocation type {other} in {}", sec.name)),
                };
                // The field a relocation patches lies inside the section it belongs to. One
                // outside it would patch another object's bytes, or none at all.
                let offset = rel.offset as usize;
                if offset + width > sec.data.len() {
                    return Err(format!("{file}: relocation at offset {offset} is outside section {} ({} bytes)", sec.name, sec.data.len()));
                }
                let number = number(rel.sym_idx);
                let target = match number {
                    // How far it is from where the image asks to be: no call of it is made, as it is 0.
                    Some(n) => (n as u64).wrapping_sub(IMAGE_BASE) as u32,
                    None => target(rel.sym_idx)?,
                };
                let here = place(kind, base + offset);
                let bytes: &mut [u8] = match kind {
                    SecKind::Text => &mut merged.text,
                    SecKind::Rdata => &mut rdata[user_rdata..],
                    SecKind::Pdata => &mut rdata[pdata..],
                    SecKind::Data => &mut merged.data,
                    SecKind::Zeros => return Err(format!("{file}: an address in section {}, which starts as zeros", sec.name)),
                };
                // What the field holds already is added to what it is given.
                let field = &mut bytes[base + offset..base + offset + width];
                if width == 8 {
                    let held = u64::from_le_bytes(field[..].try_into().expect("8 bytes"));
                    if let Some(n) = number {
                        field.copy_from_slice(&held.wrapping_add(n as u64).to_le_bytes());
                        continue;
                    }
                    field.copy_from_slice(&(IMAGE_BASE + target as u64).wrapping_add(held).to_le_bytes());
                    absolute.push(here);
                    continue;
                }
                let value = match rel.reloc_type {
                    IMAGE_REL_AMD64_ADDR32NB => target,
                    IMAGE_REL_AMD64_SECREL => {
                        // A thread-local's offset within the TLS template.
                        if !(data_rva..data_rva + tls_end as u32).contains(&target) {
                            return Err(format!("{file}: SECREL relocation in {}, to what is not thread-local", sec.name));
                        }
                        target - data_rva
                    }
                    further => target.wrapping_sub(here + 4 + (further - IMAGE_REL_AMD64_REL32) as u32),
                };
                let held = u32::from_le_bytes(field[..].try_into().expect("4 bytes"));
                field.copy_from_slice(&value.wrapping_add(held).to_le_bytes());
            }
        }
    }

    // Windows finds a function's unwind entry by binary search, so the table is sorted by start.
    {
        let table = &mut rdata[pdata..pdata + pdata_size];
        let mut entries: Vec<[u8; 12]> = table.chunks_exact(12).map(|c| c.try_into().unwrap()).collect();
        entries.sort_by_key(|e| u32::from_le_bytes(e[0..4].try_into().unwrap()));
        for (dst, e) in table.chunks_exact_mut(12).zip(&entries) {
            dst.copy_from_slice(e);
        }
    }

    let in_file = merged.data.iter().rposition(|&b| b != 0).map_or(0, |last| last + 1).max(1);
    merged.data.resize(in_file, 0);
    let entry_rva = TEXT_RVA + entry as u32;
    let rdata_size = rdata.len() as u32;
    let (exe_bytes, section_headers) = image::write(Image {
        is_dll: options.is_dll,
        subsystem: options.subsystem,
        stack_reserve: options.stack_reserve,
        entry_rva,
        text: &merged.text,
        rdata: &mut rdata,
        rdata_rva,
        data: &merged.data,
        data_rva,
        data_size: data_size as u32,
        shown: options.shown.as_ref(),
        absolute: &absolute,
        imports: Some(&tables),
        exports: export_table,
        unwind: (pdata_size > 0).then_some((rdata_rva + pdata as u32, pdata_size as u32)),
        debug: debug.as_ref(),
        tls: match names.get("_tls_used") {
            _ if own_tls => Some(rdata_rva + tls_at as u32),
            Some(&(kind, off, _)) if has_tls => Some(place(kind, off)),
            _ => None,
        },
        load_config: cookie.map(|_| (rdata_rva + load_config_at as u32, LOAD_CONFIG_BYTES)),
    });
    let mut functions = Vec::new();
    for ((_, object), places) in files.iter().zip(&places).skip(1) {
        for sym in object.symbols.iter().flatten().filter(|sym| sym.function && sym.section_num > 0) {
            if let Some(&Some((SecKind::Text, base))) = places.get(sym.section_num as usize - 1) {
                functions.push((sym.name.clone(), (base as u32).wrapping_add(sym.value)));
            }
        }
    }
    let report = LinkReport {
        exe_bytes,
        text_rva: TEXT_RVA,
        text_size: merged.text.len() as u32,
        rdata_rva,
        rdata_size,
        data_rva,
        data_size: data_size as u32,
        entry_rva,
        imports: imports.0,
        exports: exports.into_iter().map(|(name, _)| name).collect(),
        pdb_bytes: None,
    };
    Ok(Joined { report, section_headers, functions })
}

/// An `IMAGE_LOAD_CONFIG_DIRECTORY64` as far as it is used here: its size, and where in it the address of
/// the cookie is.
const LOAD_CONFIG_BYTES: u32 = 0x70;
const LOAD_CONFIG_COOKIE: usize = 0x58;

/// What is said of names found nowhere, each with the file, by its number, that wants it.
fn not_found(missing: &[(&str, usize)], files: &[(String, Arc<CoffObject>)]) -> String {
    const MOST: usize = 5;
    let mut said: Vec<String> = Vec::new();
    for wants in missing[..missing.len().min(MOST)].chunk_by(|a, b| a.1 == b.1) {
        let names: Vec<String> = wants.iter().map(|(name, _)| format!("`{name}`")).collect();
        said.push(format!("{}, which {} wants", names.join(", "), files[wants[0].1].0));
    }
    if missing.len() > MOST {
        said.push(format!("and {} more", missing.len() - MOST));
    }
    let cpp = missing.iter().any(|(name, _)| name.starts_with('?') || name.starts_with("_Z") || name.starts_with("__CxxFrameHandler"));
    let more = if cpp { ". C++ needs a library that is no part of Windows: build it as a DLL and call that" } else { "" };
    format!(
        "not found: {}; it is in no object file of the program, in no DLL an `extern` names, and not in ucrtbase.dll or kernel32.dll{more}",
        said.join(", ")
    )
}

/// A symbol's place is inside the section it is defined in, or just past its end.
fn check_symbol_in_section(sym: &CoffSymbol, sec: &CoffSection, obj_name: &str) -> Result<(), String> {
    let size = sec.data.len() + sec.zero_size;
    if sym.value as usize > size {
        return Err(format!(
            "{obj_name}: symbol '{}' is at offset {} of section {}, which has {} bytes",
            sym.name, sym.value, sec.name, size
        ));
    }
    Ok(())
}

fn read_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// The `len` bytes of a file at `offset`, if the file holds them all.
fn file_range(bytes: &[u8], offset: usize, len: usize) -> Option<&[u8]> {
    bytes.get(offset..offset.checked_add(len)?)
}

/// The name at `off` in a COFF string table: text ended by a zero byte. Names start after the
/// table's 4-byte size. `None` if `off` is not inside the table or the name never ends.
fn read_strtab_name(strtab: &[u8], off: usize) -> Option<String> {
    let rest = strtab.get(off..).filter(|_| off >= 4)?;
    let end = rest.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).to_string())
}
