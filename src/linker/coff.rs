//! Windows x86_64 COFF `.obj` emitter.
//! Produces standard AMD64 COFF object files with `.text`, `.rdata`, `.data`, `.bss`, the unwind
//! data `.xdata` and `.pdata`, a symbol table and string table, `IMAGE_REL_AMD64_REL32` code
//! relocations, `IMAGE_REL_AMD64_ADDR64` data relocations for pointers stored in globals, and
//! `IMAGE_REL_AMD64_ADDR32NB` relocations for the unwind tables.

use crate::codegen::{CompiledObject, RelocKind};

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_REL_AMD64_ADDR64: u16 = 0x0001;
const IMAGE_REL_AMD64_ADDR32NB: u16 = 0x0003;
const IMAGE_REL_AMD64_REL32: u16 = 0x0004;
const IMAGE_REL_AMD64_SECREL: u16 = 0x000B;
/// The type of a symbol that is a function.
const FUNCTION: u16 = 0x20;
const IMAGE_SYM_CLASS_EXTERNAL: u8 = 2;
const IMAGE_SYM_CLASS_STATIC: u8 = 3;
const IMAGE_SYM_CLASS_WEAK_EXTERNAL: u8 = 105;
const IMAGE_WEAK_EXTERN_SEARCH_ALIAS: u32 = 3;
/// Section flag: the section has more relocations than its header's 16-bit count can say.
const IMAGE_SCN_LNK_NRELOC_OVFL: u32 = 0x0100_0000;

/// A section's relocations as they are written to the file.
struct RelocTable {
    bytes: Vec<u8>,
    /// What the section header's 16-bit count field holds.
    count: u16,
    /// Flags to add to the section's characteristics.
    flags: u32,
}

/// Lay out a section's relocation table. The header counts relocations in 16 bits. A table too
/// long for that is written the way COFF provides for: the header's count is 0xFFFF, the
/// section is flagged `IMAGE_SCN_LNK_NRELOC_OVFL`, and the table starts with one extra entry
/// whose first field holds the real count, that entry included.
fn reloc_table(relocs: &[[u8; 10]]) -> RelocTable {
    let mut bytes = Vec::with_capacity((relocs.len() + 1) * 10);
    let overflows = relocs.len() >= u16::MAX as usize;
    if overflows {
        let mut first = [0u8; 10];
        first[0..4].copy_from_slice(&(relocs.len() as u32 + 1).to_le_bytes());
        bytes.extend_from_slice(&first);
    }
    for r in relocs {
        bytes.extend_from_slice(r);
    }
    RelocTable {
        bytes,
        count: if overflows { u16::MAX } else { relocs.len() as u16 },
        flags: if overflows { IMAGE_SCN_LNK_NRELOC_OVFL } else { 0 },
    }
}

pub fn emit_coff_obj(obj: &CompiledObject) -> Vec<u8> {
    let text = &obj.text;

    // Build .rdata from string literals
    let mut rdata = Vec::new();
    let mut str_offsets = Vec::with_capacity(obj.strings.len());
    let named = obj.named_strings();
    for (sid, s) in obj.strings.iter().enumerate() {
        // Only removed code used it.
        if !named[sid] {
            str_offsets.push(0);
            continue;
        }
        if obj.embedded.contains(&sid) {
            rdata.resize(rdata.len().next_multiple_of(16), 0);
        }
        str_offsets.push(rdata.len() as u32);
        rdata.extend_from_slice(s);
        rdata.push(0);
    }
    let constants_at = obj.constants.place(&mut rdata);
    // Module-level `let` globals go in read-only .rdata after those; others in .data.
    // global_sections[i] = (section number, offset in that section)
    let mut global_sections: Vec<(i16, u32)> = vec![(0, 0); obj.globals.len()];
    for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.read_only) {
        while rdata.len() % g.align != 0 {
            rdata.push(0);
        }
        global_sections[gi] = (2, rdata.len() as u32);
        rdata.extend_from_slice(&fn_words_in(g, &obj.fn_words, rdata.len() as u32));
    }
    if rdata.is_empty() {
        rdata.push(0);
    }

    // Thread-locals go in `.tls$` (section 6), which the final linker gathers into the image's
    // TLS template; it is only there when the program has some.
    let mut tls = Vec::new();
    for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.thread_local) {
        while tls.len() % g.align != 0 {
            tls.push(0);
        }
        global_sections[gi] = (6, tls.len() as u32);
        tls.extend_from_slice(&fn_words_in(g, &obj.fn_words, tls.len() as u32));
    }
    let has_tls = !tls.is_empty();

    // Those that start as zeros go in `.bss`, of which the file holds only the size.
    let bss_section = if has_tls { 7 } else { 6 };
    let mut bss = 0usize;
    // Build .data from the remaining globals
    let mut data = Vec::new();
    for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| !g.read_only && !g.thread_local) {
        if g.starts_zero() && !obj.fn_words.iter().any(|w| w.0 == g.id) {
            bss = bss.next_multiple_of(g.align);
            global_sections[gi] = (bss_section, bss as u32);
            bss += g.size.max(g.init_bytes.len());
            continue;
        }
        while data.len() % g.align != 0 {
            data.push(0);
        }
        global_sections[gi] = (3, data.len() as u32);
        data.extend_from_slice(&fn_words_in(g, &obj.fn_words, data.len() as u32));
    }
    if data.is_empty() {
        data.resize(8, 0);
    }

    // Build COFF symbol table + string table
    let mut strtab: Vec<u8> = vec![0, 0, 0, 0]; // 4-byte total size header
    let mut symbols: Vec<[u8; 18]> = Vec::new();

    // Section symbols (indices 0, 1, 2)
    symbols.push(make_sym(".text", 0, 1, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));
    symbols.push(make_sym(".rdata", 0, 2, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));
    symbols.push(make_sym(".data", 0, 3, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));
    const TEXT_SYM: u32 = 0;
    const XDATA_SYM: u32 = 3;
    symbols.push(make_sym(".xdata", 0, 4, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));
    symbols.push(make_sym(".pdata", 0, 5, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));

    // Function symbols. Another object can name a program's entry and what is exported, by the name it was
    // written with; the rest are this one's own, for two objects have many of one name.
    let is_program = obj.fn_symbols.iter().any(|f| f.name == "_start");
    let named_by_others = |name: &str| is_program && matches!(name, "_start" | "main");
    for f in &obj.fn_symbols {
        let class = if named_by_others(&f.name) { IMAGE_SYM_CLASS_EXTERNAL } else { IMAGE_SYM_CLASS_STATIC };
        symbols.push(make_sym(&f.name, f.offset as u32, 1, FUNCTION, class, &mut strtab));
    }
    for (name, off) in &obj.dll_exports {
        if !named_by_others(name) {
            symbols.push(make_sym(name, *off as u32, 1, FUNCTION, IMAGE_SYM_CLASS_EXTERNAL, &mut strtab));
        }
    }

    // What is not here (section 0). A function of another object goes by its name. One of a DLL is
    // `dll!Name`, which says where it is to `strata link`; any other linker, which knows no such name, takes
    // what it falls back on, `__imp_Name`: the word an import library gives the address in.
    let mut ext_sym_idx = Vec::with_capacity(obj.externs.len());
    let mut had: crate::quick::HashMap<String, u32> = crate::quick::HashMap::default();
    for e in &obj.externs {
        let mut wanted = |name: String, falls_back_on: Option<u32>| {
            *had.entry(name).or_insert_with_key(|name| {
                let at = symbols.len() as u32;
                let class = if falls_back_on.is_some() { IMAGE_SYM_CLASS_WEAK_EXTERNAL } else { IMAGE_SYM_CLASS_EXTERNAL };
                symbols.push(make_sym(name, 0, 0, FUNCTION, class, &mut strtab));
                if let Some(other) = falls_back_on {
                    symbols.last_mut().expect("just pushed")[17] = 1;
                    let mut more = [0u8; 18];
                    more[0..4].copy_from_slice(&other.to_le_bytes());
                    more[4..8].copy_from_slice(&IMAGE_WEAK_EXTERN_SEARCH_ALIAS.to_le_bytes());
                    symbols.push(more);
                }
                at
            })
        };
        ext_sym_idx.push(if e.dll == "obj" {
            wanted(e.name.clone(), None)
        } else {
            let word = wanted(format!("__imp_{}", e.name), None);
            wanted(format!("{}!{}", e.dll, e.name), Some(word))
        });
    }

    // String & global symbols for relocations
    let mut str_sym_idx = Vec::with_capacity(obj.strings.len());
    for (i, &off) in str_offsets.iter().enumerate() {
        let idx = symbols.len() as u32;
        str_sym_idx.push(idx);
        if !named[i] {
            continue;
        }
        symbols.push(make_sym(
            &format!(".Lstr{i}"),
            off,
            2,
            0,
            IMAGE_SYM_CLASS_STATIC,
            &mut strtab,
        ));
    }

    let mut constant_sym_idx = Vec::with_capacity(constants_at.len());
    for (i, &off) in constants_at.iter().enumerate() {
        constant_sym_idx.push(symbols.len() as u32);
        symbols.push(make_sym(&format!(".Lconst{i}"), off as u32, 2, 0, IMAGE_SYM_CLASS_STATIC, &mut strtab));
    }

    let mut glob_sym_idx = Vec::with_capacity(obj.globals.len());
    for (i, &(section, off)) in global_sections.iter().enumerate() {
        let idx = symbols.len() as u32;
        glob_sym_idx.push(idx);
        symbols.push(make_sym(
            &obj.globals[i].name,
            off,
            section,
            0,
            IMAGE_SYM_CLASS_STATIC,
            &mut strtab,
        ));
    }

    // The module's TLS index, which the final linker (or the C runtime's `tlssup`) defines.
    let tls_index_sym = symbols.len() as u32;
    if has_tls {
        symbols.push(make_sym("_tls_index", 0, 0, 0, IMAGE_SYM_CLASS_EXTERNAL, &mut strtab));
    }

    // COFF relocations for .text (10 bytes each)
    let mut text_relocs: Vec<[u8; 10]> = Vec::with_capacity(obj.relocs.len());
    for r in &obj.relocs {
        let (sym_idx, kind) = match r.kind {
            RelocKind::CallExtern(eid) if let Some(&gid) = obj.own_calls.get(&eid) => (glob_sym_idx[gid], IMAGE_REL_AMD64_REL32),
            RelocKind::CallExtern(eid) => (ext_sym_idx[eid], IMAGE_REL_AMD64_REL32),
            RelocKind::StringAddr(sid) => (str_sym_idx[sid], IMAGE_REL_AMD64_REL32),
            RelocKind::GlobalAddr(gid) => (glob_sym_idx[gid], IMAGE_REL_AMD64_REL32),
            // What is in the displacement already, for a byte after it, the linker adds to.
            RelocKind::Constant(id) => (constant_sym_idx[id], IMAGE_REL_AMD64_REL32),
            RelocKind::TlsIndex => (tls_index_sym, IMAGE_REL_AMD64_REL32),
            RelocKind::TlsOffset(gid) => (glob_sym_idx[gid], IMAGE_REL_AMD64_SECREL),
        };
        let mut entry = [0u8; 10];
        entry[0..4].copy_from_slice(&(r.offset as u32).to_le_bytes());
        entry[4..8].copy_from_slice(&sym_idx.to_le_bytes());
        entry[8..10].copy_from_slice(&kind.to_le_bytes());
        text_relocs.push(entry);
    }

    // ADDR64 relocations for `str` globals: the pointer at offset 0 refers to the string.
    let mut rdata_relocs: Vec<[u8; 10]> = Vec::new();
    let mut data_relocs: Vec<[u8; 10]> = Vec::new();
    let mut tls_relocs: Vec<[u8; 10]> = Vec::new();
    for (gi, g) in obj.globals.iter().enumerate() {
        // The one at its start, and those held further in (an array's, a record's).
        for (at, sid) in g.init_str.map(|sid| (0, sid)).into_iter().chain(g.init_strs.iter().copied()) {
            let (section, off) = global_sections[gi];
            let mut entry = [0u8; 10];
            entry[0..4].copy_from_slice(&(off + at as u32).to_le_bytes());
            entry[4..8].copy_from_slice(&str_sym_idx[sid].to_le_bytes());
            entry[8..10].copy_from_slice(&IMAGE_REL_AMD64_ADDR64.to_le_bytes());
            match section {
                2 => rdata_relocs.push(entry),
                6 => tls_relocs.push(entry),
                _ => data_relocs.push(entry),
            }
        }
    }
    // ADDR64 relocations for words holding a function's address, such as an interface's
    // method table: the word holds the function's offset in `.text`, which the relocation
    // against the section symbol turns into its address.
    for &(gid, at, _) in &obj.fn_words {
        let (section, off) = global_sections[gid];
        let mut entry = [0u8; 10];
        entry[0..4].copy_from_slice(&(off + at as u32).to_le_bytes());
        entry[4..8].copy_from_slice(&TEXT_SYM.to_le_bytes());
        entry[8..10].copy_from_slice(&IMAGE_REL_AMD64_ADDR64.to_le_bytes());
        match section {
            2 => rdata_relocs.push(entry),
            6 => tls_relocs.push(entry),
            _ => data_relocs.push(entry),
        }
    }

    // ADDR64 relocations for words holding an address inside their own global, such as type
    // descriptions: against the symbol of the global's section, the word holding the offset.
    for (gi, g) in obj.globals.iter().enumerate() {
        let (section, off) = global_sections[gi];
        let sym: u32 = match section {
            2 => 1,
            3 => 2,
            _ => {
                assert!(g.init_self.is_empty(), "neither a thread-local nor what starts as zeros holds an address into itself");
                continue;
            }
        };
        for &(at, _) in &g.init_self {
            let mut entry = [0u8; 10];
            entry[0..4].copy_from_slice(&(off + at as u32).to_le_bytes());
            entry[4..8].copy_from_slice(&sym.to_le_bytes());
            entry[8..10].copy_from_slice(&IMAGE_REL_AMD64_ADDR64.to_le_bytes());
            if section == 2 { rdata_relocs.push(entry) } else { data_relocs.push(entry) }
        }
    }

    // Unwind data: an `UNWIND_INFO` record per function in `.xdata`, and a `RUNTIME_FUNCTION`
    // entry per function in `.pdata` (start, end, record), sorted by start. The three fields are
    // image-relative addresses, which only the final linker knows: each is an `ADDR32NB`
    // relocation against the section symbol, the field holding the offset within the section.
    // Windows needs them for every function that moves RSP or saves a register, to unwind an
    // exception or a `longjmp` through it, and debuggers and profilers to walk the stack.
    let mut xdata: Vec<u8> = Vec::new();
    let mut pdata: Vec<u8> = Vec::new();
    let mut pdata_relocs: Vec<[u8; 10]> = Vec::new();
    let mut fns: Vec<&crate::codegen::emit::FnSymbol> = obj.fn_symbols.iter().filter(|f| f.size > 0).collect();
    fns.sort_by_key(|f| f.offset);
    for f in fns {
        while !xdata.len().is_multiple_of(4) {
            xdata.push(0);
        }
        let record = xdata.len() as u32;
        xdata.extend_from_slice(&super::pe::unwind_info_bytes(&f.unwind));
        for (field, sym, value) in [
            (0u32, TEXT_SYM, f.offset as u32),
            (4, TEXT_SYM, (f.offset + f.size) as u32),
            (8, XDATA_SYM, record),
        ] {
            let at = pdata.len() as u32;
            debug_assert_eq!(at % 12, field);
            pdata.extend_from_slice(&value.to_le_bytes());
            let mut entry = [0u8; 10];
            entry[0..4].copy_from_slice(&at.to_le_bytes());
            entry[4..8].copy_from_slice(&sym.to_le_bytes());
            entry[8..10].copy_from_slice(&IMAGE_REL_AMD64_ADDR32NB.to_le_bytes());
            pdata_relocs.push(entry);
        }
    }

    // Patch string table total size
    let strtab_len = strtab.len() as u32;
    strtab[0..4].copy_from_slice(&strtab_len.to_le_bytes());

    let text_relocs = reloc_table(&text_relocs);
    let rdata_relocs = reloc_table(&rdata_relocs);
    let data_relocs = reloc_table(&data_relocs);
    let pdata_relocs = reloc_table(&pdata_relocs);
    let tls_relocs = reloc_table(&tls_relocs);
    let sections: u16 = 5 + has_tls as u16 + (bss > 0) as u16;

    // Layout: COFF Header (20) + 5 Section Headers (200) + .text + .text relocs
    //         + .rdata + .rdata relocs + .data + .data relocs + .xdata + .pdata + .pdata relocs
    //         + symtab + strtab
    let hdr_size = 20u32 + sections as u32 * 40u32;
    let text_ptr = hdr_size;
    let text_reloc_ptr = text_ptr + text.len() as u32;
    let rdata_ptr = text_reloc_ptr + text_relocs.bytes.len() as u32;
    let rdata_reloc_ptr = rdata_ptr + rdata.len() as u32;
    let data_ptr = rdata_reloc_ptr + rdata_relocs.bytes.len() as u32;
    let data_reloc_ptr = data_ptr + data.len() as u32;
    let xdata_ptr = data_reloc_ptr + data_relocs.bytes.len() as u32;
    let pdata_ptr = xdata_ptr + xdata.len() as u32;
    let pdata_reloc_ptr = pdata_ptr + pdata.len() as u32;
    let tls_ptr = pdata_reloc_ptr + pdata_relocs.bytes.len() as u32;
    let tls_reloc_ptr = tls_ptr + tls.len() as u32;
    let symtab_ptr = tls_reloc_ptr + tls_relocs.bytes.len() as u32;

    let mut out = Vec::new();
    // COFF Header
    out.extend_from_slice(&IMAGE_FILE_MACHINE_AMD64.to_le_bytes());
    out.extend_from_slice(&sections.to_le_bytes()); // NumberOfSections
    out.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    out.extend_from_slice(&symtab_ptr.to_le_bytes());
    out.extend_from_slice(&(symbols.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    out.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section headers
    push_coff_sec(
        &mut out,
        b".text\0\0\0",
        text.len() as u32,
        text_ptr,
        if text_relocs.bytes.is_empty() { 0 } else { text_reloc_ptr },
        text_relocs.count,
        0x6050_0020 | text_relocs.flags, // CNT_CODE | ALIGN_16 | MEM_EXECUTE | MEM_READ
    );
    push_coff_sec(
        &mut out,
        b".rdata\0\0",
        rdata.len() as u32,
        rdata_ptr,
        if rdata_relocs.bytes.is_empty() { 0 } else { rdata_reloc_ptr },
        rdata_relocs.count,
        // ALIGN_16: another linker must place the section where `align(16)` data stays aligned.
        0x4050_0040 | rdata_relocs.flags, // CNT_INITIALIZED_DATA | ALIGN_16 | MEM_READ
    );
    push_coff_sec(
        &mut out,
        b".data\0\0\0",
        data.len() as u32,
        data_ptr,
        if data_relocs.bytes.is_empty() { 0 } else { data_reloc_ptr },
        data_relocs.count,
        0xC050_0040 | data_relocs.flags, // CNT_INITIALIZED_DATA | ALIGN_16 | MEM_READ | MEM_WRITE
    );
    push_coff_sec(&mut out, b".xdata\0\0", xdata.len() as u32, xdata_ptr, 0, 0, 0x4030_0040); // INITIALIZED_DATA | ALIGN_4 | READ
    push_coff_sec(
        &mut out,
        b".pdata\0\0",
        pdata.len() as u32,
        pdata_ptr,
        if pdata_relocs.bytes.is_empty() { 0 } else { pdata_reloc_ptr },
        pdata_relocs.count,
        0x4030_0040 | pdata_relocs.flags, // CNT_INITIALIZED_DATA | ALIGN_4 | MEM_READ
    );
    if has_tls {
        push_coff_sec(
            &mut out,
            b".tls$\0\0\0",
            tls.len() as u32,
            tls_ptr,
            if tls_relocs.bytes.is_empty() { 0 } else { tls_reloc_ptr },
            tls_relocs.count,
            0xC050_0040 | tls_relocs.flags, // CNT_INITIALIZED_DATA | ALIGN_16 | MEM_READ | MEM_WRITE
        );
    }
    if bss > 0 {
        push_coff_sec(&mut out, b".bss\0\0\0\0", bss as u32, 0, 0, 0, 0xC050_0080); // CNT_UNINITIALIZED_DATA | ALIGN_16 | MEM_READ | MEM_WRITE
    }

    // Payloads
    out.extend_from_slice(text);
    out.extend_from_slice(&text_relocs.bytes);
    out.extend_from_slice(&rdata);
    out.extend_from_slice(&rdata_relocs.bytes);
    out.extend_from_slice(&data);
    out.extend_from_slice(&data_relocs.bytes);
    out.extend_from_slice(&xdata);
    out.extend_from_slice(&pdata);
    out.extend_from_slice(&pdata_relocs.bytes);
    out.extend_from_slice(&tls);
    out.extend_from_slice(&tls_relocs.bytes);
    for s in &symbols {
        out.extend_from_slice(s);
    }
    out.extend_from_slice(&strtab);

    out
}

fn make_sym(
    name: &str,
    value: u32,
    section_num: i16,
    ty: u16,
    storage_class: u8,
    strtab: &mut Vec<u8>,
) -> [u8; 18] {
    let mut s = [0u8; 18];
    let bytes = name.as_bytes();
    if bytes.len() <= 8 {
        s[..bytes.len()].copy_from_slice(bytes);
    } else {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(bytes);
        strtab.push(0);
        s[0..4].copy_from_slice(&0u32.to_le_bytes());
        s[4..8].copy_from_slice(&off.to_le_bytes());
    }
    s[8..12].copy_from_slice(&value.to_le_bytes());
    s[12..14].copy_from_slice(&section_num.to_le_bytes());
    s[14..16].copy_from_slice(&ty.to_le_bytes());
    s[16] = storage_class;
    s[17] = 0; // NumberOfAuxSymbols
    s
}

fn push_coff_sec(
    out: &mut Vec<u8>,
    name: &[u8; 8],
    size: u32,
    raw_ptr: u32,
    reloc_ptr: u32,
    num_relocs: u16,
    chars: u32,
) {
    out.extend_from_slice(name);
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize = 0 in COFF obj
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress = 0 in COFF obj
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&raw_ptr.to_le_bytes());
    out.extend_from_slice(&reloc_ptr.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    out.extend_from_slice(&num_relocs.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    out.extend_from_slice(&chars.to_le_bytes());
}

/// A global's initial bytes with each word that holds a function's address set to the
/// function's offset in `.text`, the addend its ADDR64 relocation adds the section's address to.
/// A global's bytes as an object file holds them: each word holding a function's address
/// holds its offset in `.text`, and each word holding an address inside the global holds that
/// address's offset in the global's own section (the global starts at `section_off`); the
/// relocations against the sections' symbols make them addresses.
fn fn_words_in(g: &crate::ir::IrGlobal, fn_words: &[(crate::types::GlobalId, usize, usize)], section_off: u32) -> Vec<u8> {
    let mut bytes = g.init_bytes.clone();
    for &(_, at, code_off) in fn_words.iter().filter(|w| w.0 == g.id) {
        bytes[at..at + 8].copy_from_slice(&(code_off as u64).to_le_bytes());
    }
    for &(at, target) in &g.init_self {
        bytes[at..at + 8].copy_from_slice(&(section_off as u64 + target as u64).to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relocation_count_too_large_for_16_bits_is_carried_by_the_first_entry() {
        // Up to 65,534 the header's count says it all and the table is the entries alone.
        for len in [0usize, 1, 65_534] {
            let table = reloc_table(&vec![[7u8; 10]; len]);
            assert_eq!((table.count as usize, table.flags, table.bytes.len()), (len, 0, len * 10), "{len}");
        }
        // From 65,535 on, a count of 0xFFFF with the flag set means: read the first entry.
        for len in [65_535usize, 65_536, 70_000] {
            let table = reloc_table(&vec![[7u8; 10]; len]);
            assert_eq!((table.count, table.flags), (u16::MAX, IMAGE_SCN_LNK_NRELOC_OVFL), "{len}");
            assert_eq!(table.bytes.len(), (len + 1) * 10, "{len}");
            assert_eq!(u32::from_le_bytes(table.bytes[0..4].try_into().unwrap()) as usize, len + 1, "{len}");
            assert_eq!(&table.bytes[4..10], &[0u8; 6], "{len}");
            assert!(table.bytes[10..].iter().all(|b| *b == 7), "{len}");
        }
    }
}

