//! Built-in PE32+ binary inspector (`strata inspect <file.exe|dll>`).
//! Parses DOS/COFF/PE32+ headers, security flags, sections, imports, exports,
//! SEH `.pdata` unwind entries, and `.reloc` ASLR base relocations with zero dependencies.

use std::fmt::Write;

#[derive(Debug, Clone)]
pub struct PeSectionInfo {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

#[derive(Debug, Clone)]
pub struct PeInspectReport {
    pub file_size: usize,
    pub is_dll: bool,
    pub machine: u16,
    pub entry_rva: u32,
    pub image_base: u64,
    pub size_of_image: u32,
    pub subsystem: u16,
    pub dll_characteristics: u16,
    pub sections: Vec<PeSectionInfo>,
    pub imports: Vec<(String, Vec<String>)>,
    pub exports: Vec<(String, u32)>,
    pub pdata_functions: usize,
    pub reloc_entries: usize,
    pub debug_pdb_path: Option<String>,
    pub debug_codeview_age: Option<u32>,
}

fn read_u16(b: &[u8], off: usize) -> Result<u16, String> {
    if off + 2 > b.len() {
        return Err("unexpected EOF reading u16".to_string());
    }
    Ok(u16::from_le_bytes([b[off], b[off + 1]]))
}

fn read_u32(b: &[u8], off: usize) -> Result<u32, String> {
    if off + 4 > b.len() {
        return Err("unexpected EOF reading u32".to_string());
    }
    Ok(u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
}

fn read_u64(b: &[u8], off: usize) -> Result<u64, String> {
    if off + 8 > b.len() {
        return Err("unexpected EOF reading u64".to_string());
    }
    Ok(u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ]))
}

fn read_cstr(b: &[u8], off: usize) -> String {
    if off >= b.len() {
        return String::new();
    }
    let mut end = off;
    while end < b.len() && b[end] != 0 {
        end += 1;
    }
    String::from_utf8_lossy(&b[off..end]).to_string()
}

fn rva_to_offset(sections: &[PeSectionInfo], rva: u32) -> Option<usize> {
    for s in sections {
        let span = s.virtual_size.max(s.raw_size);
        if rva >= s.virtual_address && rva < s.virtual_address.saturating_add(span) {
            return Some(s.raw_offset as usize + (rva - s.virtual_address) as usize);
        }
    }
    None
}

pub fn inspect_pe64(bytes: &[u8]) -> Result<PeInspectReport, String> {
    if bytes.len() < 0x40 || read_u16(bytes, 0)? != 0x5A4D {
        return Err("not a valid DOS/PE file (missing MZ signature)".to_string());
    }
    let pe_off = read_u32(bytes, 0x3C)? as usize;
    if pe_off + 24 > bytes.len() || read_u32(bytes, pe_off)? != 0x0000_4550 {
        return Err("missing PE\\0\\0 signature".to_string());
    }

    let coff = pe_off + 4;
    let machine = read_u16(bytes, coff)?;
    let num_sections = read_u16(bytes, coff + 2)? as usize;
    let opt_size = read_u16(bytes, coff + 16)? as usize;
    let coff_chars = read_u16(bytes, coff + 18)?;
    let is_dll = (coff_chars & 0x2000) != 0;

    let opt = coff + 20;
    if opt + opt_size > bytes.len() || opt_size < 112 {
        return Err("truncated PE Optional Header".to_string());
    }
    let magic = read_u16(bytes, opt)?;
    if magic != 0x020B {
        return Err(format!("not a PE32+ (64-bit) image (magic=0x{magic:04x})"));
    }

    let entry_rva = read_u32(bytes, opt + 16)?;
    let image_base = read_u64(bytes, opt + 24)?;
    let size_of_image = read_u32(bytes, opt + 56)?;
    let subsystem = read_u16(bytes, opt + 68)?;
    let dll_characteristics = read_u16(bytes, opt + 70)?;
    let num_rva_and_sizes = read_u32(bytes, opt + 108)? as usize;
    let dd_off = opt + 112;

    let read_dd = |idx: usize| -> (u32, u32) {
        if idx < num_rva_and_sizes && dd_off + idx * 8 + 8 <= bytes.len() {
            (
                read_u32(bytes, dd_off + idx * 8).unwrap_or(0),
                read_u32(bytes, dd_off + idx * 8 + 4).unwrap_or(0),
            )
        } else {
            (0, 0)
        }
    };

    // Sections
    let sec_table = opt + opt_size;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let s = sec_table + i * 40;
        if s + 40 > bytes.len() {
            break;
        }
        let name_bytes = &bytes[s..s + 8];
        let name_len = name_bytes.iter().position(|&c| c == 0).unwrap_or(8);
        let name = String::from_utf8_lossy(&name_bytes[..name_len]).to_string();
        sections.push(PeSectionInfo {
            name,
            virtual_size: read_u32(bytes, s + 8)?,
            virtual_address: read_u32(bytes, s + 12)?,
            raw_size: read_u32(bytes, s + 16)?,
            raw_offset: read_u32(bytes, s + 20)?,
            characteristics: read_u32(bytes, s + 36)?,
        });
    }

    // The tables below give their own sizes, and a damaged file can claim billions of entries.
    // Each loop is held to what a file of this size has room for: entries that lie inside it,
    // and in all no more name bytes and no more import slots than the file has bytes for.
    let mut name_bytes_left = bytes.len();
    let mut import_slots_left = bytes.len() / 8;
    let mut read_name = |at: usize| -> Option<String> {
        let name = read_cstr(bytes, at);
        name_bytes_left = name_bytes_left.checked_sub(name.len() + 1)?;
        Some(name)
    };

    // [0] Exports
    let mut exports = Vec::new();
    let (exp_rva, exp_size) = read_dd(0);
    if exp_rva != 0 && exp_size >= 40
        && let Some(off) = rva_to_offset(&sections, exp_rva)
            && off + 40 <= bytes.len() {
                let num_names = read_u32(bytes, off + 24).unwrap_or(0) as usize;
                let funcs_rva = read_u32(bytes, off + 28).unwrap_or(0);
                let names_rva = read_u32(bytes, off + 32).unwrap_or(0);
                let ords_rva = read_u32(bytes, off + 36).unwrap_or(0);
                if let (Some(foff), Some(noff), Some(ooff)) = (
                    rva_to_offset(&sections, funcs_rva),
                    rva_to_offset(&sections, names_rva),
                    rva_to_offset(&sections, ords_rva),
                ) {
                    for i in 0..num_names {
                        // The first name or ordinal that is not in the file ends the table.
                        let (Ok(nrva), Ok(ord)) = (read_u32(bytes, noff + i * 4), read_u16(bytes, ooff + i * 2)) else {
                            break;
                        };
                        let ename = match rva_to_offset(&sections, nrva) {
                            Some(p) => match read_name(p) {
                                Some(name) => name,
                                None => break,
                            },
                            None => String::new(),
                        };
                        let frva = read_u32(bytes, foff + (ord as usize) * 4).unwrap_or(0);
                        exports.push((ename, frva));
                    }
                }
            }

    // [1] Imports
    let mut imports = Vec::new();
    let (imp_rva, imp_size) = read_dd(1);
    if imp_rva != 0 && imp_size >= 20
        && let Some(mut off) = rva_to_offset(&sections, imp_rva) {
            while off + 20 <= bytes.len() {
                let orig_first = read_u32(bytes, off).unwrap_or(0);
                let name_rva = read_u32(bytes, off + 12).unwrap_or(0);
                let first_thunk = read_u32(bytes, off + 16).unwrap_or(0);
                if orig_first == 0 && name_rva == 0 && first_thunk == 0 {
                    break;
                }
                let dll_name = match rva_to_offset(&sections, name_rva) {
                    Some(p) => match read_name(p) {
                        Some(name) => name,
                        None => break,
                    },
                    None => "<unknown>".to_string(),
                };
                let thunk_rva = if orig_first != 0 { orig_first } else { first_thunk };
                let mut syms = Vec::new();
                if let Some(mut toff) = rva_to_offset(&sections, thunk_rva) {
                    while let Ok(entry) = read_u64(bytes, toff) {
                        if entry == 0 || import_slots_left == 0 {
                            break;
                        }
                        import_slots_left -= 1;
                        if (entry & (1u64 << 63)) != 0 {
                            syms.push(format!("ordinal#{}", entry & 0xffff));
                        } else if let Some(hoff) = rva_to_offset(&sections, entry as u32) {
                            match read_name(hoff + 2) {
                                Some(name) => syms.push(name),
                                None => break,
                            }
                        }
                        toff += 8;
                    }
                }
                imports.push((dll_name, syms));
                off += 20;
            }
        }

    // [3] Exception Table (.pdata)
    let (_, pdata_size) = read_dd(3);
    let pdata_functions = (pdata_size as usize) / 12;

    // [5] Base Relocations (.reloc)
    let mut reloc_entries = 0usize;
    let (reloc_rva, reloc_size) = read_dd(5);
    if reloc_rva != 0 && reloc_size >= 8
        && let Some(start) = rva_to_offset(&sections, reloc_rva) {
            let mut pos = 0usize;
            while pos + 8 <= reloc_size as usize && start + pos + 8 <= bytes.len() {
                let bsize = read_u32(bytes, start + pos + 4).unwrap_or(0) as usize;
                // A block is counted only if all of it is in the file.
                if bsize < 8 || pos + bsize > reloc_size as usize || start + pos + bsize > bytes.len() {
                    break;
                }
                let count = (bsize - 8) / 2;
                for i in 0..count {
                    let entry = read_u16(bytes, start + pos + 8 + i * 2).unwrap_or(0);
                    if (entry >> 12) != 0 {
                        reloc_entries += 1;
                    }
                }
                pos += bsize;
            }
        }

    // [6] Debug Directory (CodeView RSDS)
    let mut debug_pdb_path: Option<String> = None;
    let mut debug_codeview_age: Option<u32> = None;
    let (dbg_rva, dbg_size_u32) = read_dd(6);
    let dbg_size = dbg_size_u32 as usize;
    if dbg_rva != 0 && dbg_size >= 28
        && let Some(off) = rva_to_offset(&sections, dbg_rva) {
            let mut pos = 0usize;
            while pos + 28 <= dbg_size && off + pos + 28 <= bytes.len() {
                let dbg_type = read_u32(bytes, off + pos + 12)?;
                let raw_size = read_u32(bytes, off + pos + 16)? as usize;
                let raw_rva = read_u32(bytes, off + pos + 20)?;
                let raw_ptr = read_u32(bytes, off + pos + 24)? as usize;
                if dbg_type == 2 && raw_size >= 25 {
                    let cv_off = if raw_ptr != 0 && raw_ptr + raw_size <= bytes.len() {
                        Some(raw_ptr)
                    } else {
                        rva_to_offset(&sections, raw_rva)
                    };
                    if let Some(cv) = cv_off
                        && cv + 24 <= bytes.len() && &bytes[cv..cv + 4] == b"RSDS" {
                            debug_codeview_age = Some(read_u32(bytes, cv + 20)?);
                            debug_pdb_path = Some(read_cstr(bytes, cv + 24));
                            break;
                        }
                }
                pos += 28;
            }
        }

    Ok(PeInspectReport {
        file_size: bytes.len(),
        is_dll,
        machine,
        entry_rva,
        image_base,
        size_of_image,
        subsystem,
        dll_characteristics,
        sections,
        imports,
        exports,
        pdata_functions,
        reloc_entries,
        debug_pdb_path,
        debug_codeview_age,
    })
}

pub fn format_report(r: &PeInspectReport, label: &str) -> String {
    let mut out = String::new();
    let kind = if r.is_dll { "PE32+ DLL" } else { "PE32+ EXE" };
    let sub = match r.subsystem {
        2 => "Windows GUI (2)",
        3 => "Windows Console (3)",
        other => {
            let _ = writeln!(out, "=== {label} ({kind}, {} bytes) ===", r.file_size);
            let _ = writeln!(out, "  Machine:      0x{:04x}", r.machine);
            let _ = writeln!(out, "  Subsystem:    {other}");
            ""
        }
    };
    if !sub.is_empty() {
        let _ = writeln!(out, "=== {label} ({kind}, {} bytes) ===", r.file_size);
        let _ = writeln!(
            out,
            "  Machine:      0x{:04x}{}",
            r.machine,
            if r.machine == 0x8664 { " (AMD64)" } else { "" }
        );
        let _ = writeln!(out, "  Subsystem:    {sub}");
    }
    let _ = writeln!(out, "  ImageBase:    0x{:016x}", r.image_base);
    let _ = writeln!(out, "  EntryPoint:   0x{:08x}", r.entry_rva);
    let _ = writeln!(out, "  SizeOfImage:  0x{:x} ({} bytes)", r.size_of_image, r.size_of_image);

    let mut flags = Vec::new();
    if (r.dll_characteristics & 0x0020) != 0 {
        flags.push("HIGH_ENTROPY_VA");
    }
    if (r.dll_characteristics & 0x0040) != 0 {
        flags.push("DYNAMIC_BASE (ASLR)");
    }
    if (r.dll_characteristics & 0x0100) != 0 {
        flags.push("NX_COMPAT (DEP)");
    }
    if (r.dll_characteristics & 0x8000) != 0 {
        flags.push("TERMINAL_SERVER_AWARE");
    }
    let _ = writeln!(
        out,
        "  Security:     0x{:04x} [{}]",
        r.dll_characteristics,
        flags.join(" | ")
    );
    let _ = writeln!(
        out,
        "  SEH Unwind:   {} RUNTIME_FUNCTION entries (.pdata)",
        r.pdata_functions
    );
    let _ = writeln!(
        out,
        "  Relocations:  {} base relocation entries (.reloc)",
        r.reloc_entries
    );
    if let Some(pdb) = &r.debug_pdb_path {
        let _ = writeln!(
            out,
            "  CodeView PDB: {} (RSDS, age={})",
            pdb,
            r.debug_codeview_age.unwrap_or(0)
        );
    }

    let _ = writeln!(out, "\nSections ({}):", r.sections.len());
    for s in &r.sections {
        let mut perms = String::new();
        perms.push(if (s.characteristics & 0x4000_0000) != 0 { 'R' } else { '-' });
        perms.push(if (s.characteristics & 0x8000_0000) != 0 { 'W' } else { '-' });
        perms.push(if (s.characteristics & 0x2000_0000) != 0 { 'X' } else { '-' });
        let _ = writeln!(
            out,
            "  {:<8}  rva=0x{:06x}  vsize=0x{:06x}  raw=0x{:06x}  rsize=0x{:06x}  [{}]",
            s.name, s.virtual_address, s.virtual_size, s.raw_offset, s.raw_size, perms
        );
    }

    if !r.imports.is_empty() {
        let _ = writeln!(out, "\nImports ({} DLLs):", r.imports.len());
        for (dll, syms) in &r.imports {
            let _ = writeln!(out, "  {dll} ({}): {}", syms.len(), syms.join(", "));
        }
    }

    if !r.exports.is_empty() {
        let _ = writeln!(out, "\nExports ({}):", r.exports.len());
        for (name, rva) in &r.exports {
            let _ = writeln!(out, "  {name} @ 0x{rva:06x}");
        }
    }

    out
}
