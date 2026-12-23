//! Native Windows x86_64 PE32+ executable linker.
//! Links Strata CompiledObject directly into a standalone `.exe` with zero external tools.

use super::image::{self, IMAGE_BASE, Image, Imports, TEXT_RVA, pad};
use crate::codegen::{CompiledObject, RelocKind};
use crate::quick::HashMap;
use crate::types::ExternId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subsystem {
    Console = 3,
    Gui = 2,
}

#[derive(Debug, Clone)]
pub struct LinkOptions {
    pub subsystem: Subsystem,
    pub is_dll: bool,
    pub dll_name: String,
    /// Exported functions for DLLs: (export_name, text_offset)
    pub exports: Vec<(String, usize)>,
    /// Optional CodeView RSDS `.pdb` path emitted into `IMAGE_DIRECTORY_ENTRY_DEBUG`
    pub debug_pdb_path: Option<String>,
    /// The stack the main thread gets, and every thread started without a size of its own.
    /// Windows reads it only from a program; a library runs on its host's threads.
    pub stack_reserve: u64,
    /// What Windows shows of the program: what its project's manifest says of it, if it has one.
    pub shown: Option<super::shown::Shown>,
}

impl Default for LinkOptions {
    fn default() -> Self {
        Self {
            subsystem: Subsystem::Console,
            is_dll: false,
            dll_name: String::new(),
            exports: Vec::new(),
            debug_pdb_path: None,
            stack_reserve: super::DEFAULT_STACK_BYTES,
            shown: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LinkReport {
    pub exe_bytes: Vec<u8>,
    pub text_rva: u32,
    pub text_size: u32,
    pub rdata_rva: u32,
    pub rdata_size: u32,
    pub data_rva: u32,
    pub data_size: u32,
    pub entry_rva: u32,
    pub imports: Vec<(String, Vec<String>)>,
    pub exports: Vec<String>,
    /// The `.pdb` the debug directory names, written beside the program by whoever writes it.
    pub pdb_bytes: Option<Vec<u8>>,
}

/// The GUID a program's debug directory and its `.pdb` share: made from the `.pdb`'s name and
/// everything the program and its debug information are made from (the code, the constants
/// and text, and each function's name, lines and locals), so building the same program again
/// gives the same one, and a program that differs at all gives another. Made from the name and
/// the code's length alone, a changed constant or a renamed local kept the GUID, and a
/// debugger took the `.pdb` of one build for the other's (BUG 339).
pub(super) fn pdb_guid(pdb_path: &str, obj: &CompiledObject) -> [u8; 16] {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut take = |bytes: &[u8]| {
        for &b in bytes {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= (b as u64).rotate_left(3);
            h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // Where one part ends, so that two parts never read as one longer part.
        h1 ^= bytes.len() as u64;
        h2 ^= (bytes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    };
    take(pdb_path.as_bytes());
    take(&obj.text);
    for text in &obj.strings {
        take(text);
    }
    for global in &obj.globals {
        take(&global.init_bytes);
    }
    take(format!("{:?}", obj.fn_symbols).as_bytes());
    let mut g = [0u8; 16];
    g[..8].copy_from_slice(&h1.to_le_bytes());
    g[8..].copy_from_slice(&h2.to_le_bytes());
    g
}

pub fn link_pe64(obj: &CompiledObject) -> LinkReport {
    link_pe64_with_options(obj, &LinkOptions::default())
}

pub fn link_pe64_with_options(obj: &CompiledObject, opts: &LinkOptions) -> LinkReport {
    // 1. What is imported from each DLL.
    let mut imports = Imports::default();
    let mut extern_to_slot: HashMap<ExternId, (usize, usize)> = HashMap::default();
    for ext in obj.externs.iter().filter(|e| !obj.own_calls.contains_key(&e.id)) {
        extern_to_slot.insert(ext.id, imports.add(&ext.dll, &ext.name));
    }
    let has_tls = obj.globals.iter().any(|g| g.thread_local);
    if has_tls {
        imports.for_thread_locals();
    }

    // 2. Where the sections go
    let text_rva = TEXT_RVA;
    let mut text = obj.text.clone();
    if text.is_empty() {
        text.push(0xC3);
    }
    let rdata_rva = image::after(text_rva, text.len());

    // 3. `.rdata`: the tables of what is imported and exported, then the program's own.
    let mut rdata: Vec<u8> = Vec::new();
    let import_tables = image::import_tables(&mut rdata, rdata_rva, &imports);
    let mut exports: Vec<(String, u32)> = Vec::new();
    let mut export_table = None;
    if opts.is_dll && !opts.exports.is_empty() {
        exports.extend(opts.exports.iter().map(|(name, off)| (name.clone(), text_rva + *off as u32)));
        exports.sort();
        export_table = Some(image::export_table(&mut rdata, rdata_rva, &opts.dll_name, &exports));
    }

    // 3b. Emit program string literals (null-terminated): those the code or a global still names.
    // A string only removed code used (a `--debug` check's message, in a release build) is left out.
    let named = obj.named_strings();
    let mut string_rvas: Vec<u32> = Vec::with_capacity(obj.strings.len());
    for (sid, s) in obj.strings.iter().enumerate() {
        if !named[sid] {
            string_rvas.push(0);
            continue;
        }
        if obj.embedded.contains(&sid) {
            rdata.resize(rdata.len().next_multiple_of(16), 0);
        }
        let rva = rdata_rva + rdata.len() as u32;
        string_rvas.push(rva);
        rdata.extend_from_slice(s);
        rdata.push(0);
    }

    // The constants the code reads from memory, each once.
    let constants_at = obj.constants.place(&mut rdata);

    // 3c. Emit Win64 SEH UNWIND_INFO (.xdata) and sorted RUNTIME_FUNCTION (.pdata) tables
    let mut unwind = None;
    if !obj.fn_symbols.is_empty() {
        let mut sorted_fns: Vec<&crate::codegen::emit::FnSymbol> = obj
            .fn_symbols
            .iter()
            .filter(|s| s.size > 0)
            .collect();
        sorted_fns.sort_by_key(|s| s.offset);

        let mut pdata_entries: Vec<(u32, u32, u32)> = Vec::with_capacity(sorted_fns.len());
        for sym in sorted_fns {
            pad(&mut rdata, 4);
            let xdata_rva = rdata_rva + rdata.len() as u32;

            rdata.extend_from_slice(&unwind_info_bytes(&sym.unwind));

            let begin_rva = text_rva + sym.offset as u32;
            let end_rva = text_rva + (sym.offset + sym.size) as u32;
            pdata_entries.push((begin_rva, end_rva, xdata_rva));
        }

        if !pdata_entries.is_empty() {
            pad(&mut rdata, 4);
            unwind = Some((rdata_rva + rdata.len() as u32, (pdata_entries.len() * 12) as u32));
            for (begin_rva, end_rva, xdata_rva) in &pdata_entries {
                rdata.extend_from_slice(&begin_rva.to_le_bytes());
                rdata.extend_from_slice(&end_rva.to_le_bytes());
                rdata.extend_from_slice(&xdata_rva.to_le_bytes());
            }
        }
    }

    // 3d. What tells a debugger which `.pdb` is this program's.
    let debug = opts.debug_pdb_path.as_ref().map(|path| image::debug_directory(&mut rdata, rdata_rva, path, &pdb_guid(path, obj)));

    // 3e. Module-level `let` globals live in read-only memory: a write through a pointer
    // faults instead of silently changing a value the compiler may have folded.
    let mut global_rvas: Vec<u32> = vec![0; obj.globals.len()];
    let mut dir64_reloc_rvas: Vec<u32> = Vec::new();
    for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.read_only) {
        // Sections start on a page, so an offset aligned to the type is an aligned address.
        pad(&mut rdata, g.align);
        let rva = rdata_rva + rdata.len() as u32;
        global_rvas[gi] = rva;
        rdata.extend_from_slice(&global_image_bytes(g, &string_rvas, &obj.fn_words, text_rva, rva, &mut dir64_reloc_rvas));
    }

    // 3f. Thread-locals: an `IMAGE_TLS_DIRECTORY64` and its empty list of callbacks, filled in
    // once `.data` is laid out. The loader gives each thread a copy of the template (in
    // `.data`) and writes the module's index into `_tls_index`.
    let mut tls_dir_off = 0usize;
    if has_tls {
        pad(&mut rdata, 8);
        tls_dir_off = rdata.len();
        rdata.resize(tls_dir_off + 40 + 8, 0);
    }

    if rdata.is_empty() {
        rdata.push(0);
    }
    let rdata_vsize = rdata.len() as u32;

    // 4. Build `.data` section for globals and collect DIR64 base-relocation RVAs for ASLR
    let data_rva = image::after(rdata_rva, rdata.len());
    let mut data: Vec<u8> = Vec::new();
    // The thread-local template comes first, then `_tls_index`.
    let mut tls_start_rva = 0u32;
    let mut tls_index_rva = 0u32;
    if has_tls {
        tls_start_rva = data_rva;
        for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.thread_local) {
            pad(&mut data, g.align);
            let rva = data_rva + data.len() as u32;
            global_rvas[gi] = rva;
            data.extend_from_slice(&global_image_bytes(g, &string_rvas, &obj.fn_words, text_rva, rva, &mut dir64_reloc_rvas));
        }
        pad(&mut data, 16);
        let tls_end_rva = data_rva + data.len() as u32;
        tls_index_rva = tls_end_rva;
        data.extend_from_slice(&[0u8; 16]);
        let align = obj.globals.iter().filter(|g| g.thread_local).map(|g| g.align).max().unwrap_or(8);
        image::tls_directory(&mut rdata, rdata_rva, tls_dir_off, (tls_start_rva, tls_end_rva), tls_index_rva, align, &mut dir64_reloc_rvas);
    }
    // Globals that start as all zeros go last: the file holds `.data` only up to its last
    // byte that is not zero, and the loader fills the rest of the section with zeros. A
    // large zeroed buffer then costs nothing in the file.
    let writable = obj.globals.iter().enumerate().filter(|(_, g)| !g.read_only && !g.thread_local);
    let order: Vec<(usize, &crate::ir::IrGlobal)> =
        writable.clone().filter(|(_, g)| !g.starts_zero()).chain(writable.filter(|(_, g)| g.starts_zero())).collect();
    for (gi, g) in order {
        pad(&mut data, g.align);
        let rva = data_rva + data.len() as u32;
        global_rvas[gi] = rva;
        data.extend_from_slice(&global_image_bytes(g, &string_rvas, &obj.fn_words, text_rva, rva, &mut dir64_reloc_rvas));
    }
    if data.is_empty() {
        data.resize(8, 0);
    }
    let data_vsize = data.len() as u32;
    let data_in_file = (data.iter().rposition(|&b| b != 0).map_or(0, |last| last + 1)).max(1);
    data.truncate(data_in_file);

    // 5. Patch all relocations in `.text`
    for reloc in &obj.relocs {
        let target_rva = match reloc.kind {
            RelocKind::CallExtern(ext_id) if let Some(&table) = obj.own_calls.get(&ext_id) => global_rvas[table],
            RelocKind::CallExtern(ext_id) => {
                let (dll, name) = extern_to_slot[&ext_id];
                import_tables.slots[dll][name]
            }
            RelocKind::StringAddr(sid) => string_rvas[sid],
            RelocKind::GlobalAddr(gid) => global_rvas[gid],
            RelocKind::Constant(id) => rdata_rva + constants_at[id] as u32,
            RelocKind::TlsIndex => tls_index_rva,
            // Not RIP-relative: the offset within the template.
            RelocKind::TlsOffset(gid) => {
                let off = global_rvas[gid] - tls_start_rva;
                text[reloc.offset..reloc.offset + 4].copy_from_slice(&off.to_le_bytes());
                continue;
            }
        };
        let next_ip_rva = text_rva + (reloc.offset as u32) + 4;
        // An instruction with a byte after its displacement says so in it.
        let after = i32::from_le_bytes(text[reloc.offset..reloc.offset + 4].try_into().unwrap());
        let disp = (target_rva as i64 - next_ip_rva as i64) as i32 + after;
        text[reloc.offset..reloc.offset + 4].copy_from_slice(&disp.to_le_bytes());
    }

    // 6. The file
    let entry_rva = text_rva + obj.entry_offset as u32;
    let (exe, section_headers) = image::write(Image {
        is_dll: opts.is_dll,
        subsystem: opts.subsystem,
        stack_reserve: opts.stack_reserve,
        entry_rva,
        text: &text,
        rdata: &mut rdata,
        rdata_rva,
        data: &data,
        data_rva,
        data_size: data_vsize,
        shown: opts.shown.as_ref(),
        absolute: &dir64_reloc_rvas,
        imports: Some(&import_tables),
        exports: export_table,
        unwind,
        debug: debug.as_ref(),
        tls: has_tls.then_some(rdata_rva + tls_dir_off as u32),
        load_config: None,
    });

    // The `.pdb`, with the section headers just written, which it maps addresses by.
    let pdb_bytes = opts.debug_pdb_path.as_ref().map(|path| {
        let module_name = path.strip_suffix(".pdb").map_or(path.clone(), |stem| format!("{stem}.exe"));
        crate::linker::pdb::write_pdb(&crate::linker::pdb::PdbInput {
            obj,
            guid: pdb_guid(path, obj),
            age: 1,
            section_headers: &section_headers,
            module_name: &module_name,
            types: &obj.debug_types,
            joined: &[],
        })
    });
    LinkReport {
        pdb_bytes,
        exe_bytes: exe,
        text_rva,
        text_size: text.len() as u32,
        rdata_rva,
        rdata_size: rdata_vsize,
        data_rva,
        data_size: data_vsize,
        entry_rva,
        imports: imports.0,
        exports: exports.into_iter().map(|(name, _)| name).collect(),
    }
}

/// A global's initial bytes as loaded at `rva`. A `str` initializer's pointer is filled with
/// the string's address and recorded as a DIR64 base relocation for ASLR.
fn global_image_bytes(
    g: &crate::ir::IrGlobal,
    string_rvas: &[u32],
    fn_words: &[(crate::types::GlobalId, usize, usize)],
    text_rva: u32,
    rva: u32,
    dir64_reloc_rvas: &mut Vec<u32>,
) -> Vec<u8> {
    let mut bytes = g.init_bytes.clone();
    if let Some(sid) = g.init_str {
        let str_va = IMAGE_BASE + string_rvas[sid] as u64;
        if bytes.len() >= 8 {
            bytes[..8].copy_from_slice(&str_va.to_le_bytes());
            dir64_reloc_rvas.push(rva);
        }
    }
    // A string held further in, in an array or a record.
    for &(at, sid) in &g.init_strs {
        let str_va = IMAGE_BASE + string_rvas[sid] as u64;
        bytes[at..at + 8].copy_from_slice(&str_va.to_le_bytes());
        dir64_reloc_rvas.push(rva + at as u32);
    }
    // A function's address, such as a method in an interface's table, likewise.
    for &(_, at, code_off) in fn_words.iter().filter(|w| w.0 == g.id) {
        let fn_va = IMAGE_BASE + text_rva as u64 + code_off as u64;
        bytes[at..at + 8].copy_from_slice(&fn_va.to_le_bytes());
        dir64_reloc_rvas.push(rva + at as u32);
    }
    // And an address inside the global itself, such as one type description's pointer to
    // another.
    for &(at, target) in &g.init_self {
        let va = IMAGE_BASE + rva as u64 + target as u64;
        bytes[at..at + 8].copy_from_slice(&va.to_le_bytes());
        dir64_reloc_rvas.push(rva + at as u32);
    }
    bytes
}

/// A function's `UNWIND_INFO` record, as Windows reads it from `.xdata`: the header and the
/// unwind codes, padded to a whole number of 4-byte units. The PE writer and the object writer
/// both use it, so an object another linker builds into a program unwinds as a Strata image does.
pub(crate) fn unwind_info_bytes(u: &crate::codegen::emit::FnUnwindInfo) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    // Build UNWIND_CODE array in reverse prologue execution order (descending CodeOffset)
    let mut codes: Vec<u16> = Vec::new();
    for &(off, xmm, from_rsp) in u.saved_xmms.iter().rev() {
        if from_rsp % 16 == 0 && from_rsp / 16 <= 0xffff {
            // UWOP_SAVE_XMM128 (8): op_info = register; next slot: offset / 16
            codes.push((off as u16) | ((8u16 | ((xmm as u16) << 4)) << 8));
            codes.push((from_rsp / 16) as u16);
        } else {
            // UWOP_SAVE_XMM128_FAR (9): op_info = register; next two slots: offset
            codes.push((off as u16) | ((9u16 | ((xmm as u16) << 4)) << 8));
            codes.push((from_rsp & 0xffff) as u16);
            codes.push((from_rsp >> 16) as u16);
        }
    }
    if let Some((off, bytes)) = u.stack_alloc {
        if (8..=128).contains(&bytes) && bytes % 8 == 0 {
            // UWOP_ALLOC_SMALL (2): op_info = (bytes - 8) / 8
            let info = ((bytes - 8) / 8) as u16;
            codes.push((off as u16) | ((2u16 | (info << 4)) << 8));
        } else if bytes <= 512 * 1024 - 8 && bytes % 8 == 0 {
            // UWOP_ALLOC_LARGE (1), op_info = 0: 16-bit scaled size (bytes / 8)
            codes.push((off as u16) | (1u16 << 8));
            codes.push((bytes / 8) as u16);
        } else {
            // UWOP_ALLOC_LARGE (1), op_info = 1: 32-bit unscaled size
            codes.push((off as u16) | ((1u16 | (1u16 << 4)) << 8));
            codes.push((bytes & 0xffff) as u16);
            codes.push((bytes >> 16) as u16);
        }
    }
    for &(off, reg_code) in u.pushed_regs.iter().rev() {
        // UWOP_PUSH_NONVOL (0): op_info = x64 register number
        codes.push((off as u16) | (((reg_code as u16) << 4) << 8));
    }
    if u.uses_rbp {
        // UWOP_SET_FPREG (3) after `mov rbp, rsp` (offset 4)
        codes.push(4u16 | (3u16 << 8));
        // UWOP_PUSH_NONVOL (0) for RBP (5) after `push rbp` (offset 1)
        codes.push(1u16 | ((5u16 << 4) << 8));
    }

    // UNWIND_INFO header (4 bytes)
    let frame_reg: u8 = if u.uses_rbp { 5 } else { 0 };
    out.push(0x01); // Version = 1, Flags = 0
    out.push(u.prolog_size);
    out.push(codes.len() as u8);
    out.push(frame_reg); // FrameRegister | (FrameOffset = 0 << 4)
    for c in &codes {
        out.extend_from_slice(&c.to_le_bytes());
    }
    if codes.len() % 2 == 1 {
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}
