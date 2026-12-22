//! Native Windows x86_64 PE32+ executable linker.
//! Links Strata CompiledObject directly into a standalone `.exe` with zero external tools.

use crate::quick::HashMap;

use crate::codegen::{CompiledObject, RelocKind};
use crate::types::{ExternId, align_up};

const IMAGE_BASE: u64 = 0x0000_0001_4000_0000;
const SECTION_ALIGN: u32 = 0x1000;
const FILE_ALIGN: u32 = 0x0200;
const HEADERS_SIZE: u32 = 0x0400;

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
fn pdb_guid(pdb_path: &str, obj: &CompiledObject) -> [u8; 16] {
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
    // 1. Group and deduplicate DLL imports
    let mut dll_order: Vec<String> = Vec::new();
    let mut dll_funcs: HashMap<String, Vec<String>> = HashMap::default();
    let mut extern_to_slot: HashMap<ExternId, (usize, usize)> = HashMap::default();

    for ext in &obj.externs {
        let dll_key = ext.dll.clone();
        let dll_idx = if let Some(pos) = dll_order.iter().position(|d| d.eq_ignore_ascii_case(&dll_key)) {
            pos
        } else {
            let pos = dll_order.len();
            dll_order.push(dll_key.clone());
            dll_funcs.insert(dll_key.clone(), Vec::new());
            pos
        };
        let canonical_dll = &dll_order[dll_idx];
        let funcs = dll_funcs.get_mut(canonical_dll).unwrap();
        let fn_idx = if let Some(pos) = funcs.iter().position(|f| f == &ext.name) {
            pos
        } else {
            let pos = funcs.len();
            funcs.push(ext.name.clone());
            pos
        };
        extern_to_slot.insert(ext.id, (dll_idx, fn_idx));
    }

    // Windows sets up a module's thread-locals while it processes the module's imports: a
    // DLL with thread-locals and no imports never gets its TLS slot. Such a module imports
    // one function it does not call.
    if obj.globals.iter().any(|g| g.thread_local) && dll_order.is_empty() {
        dll_order.push("kernel32.dll".to_string());
        dll_funcs.insert("kernel32.dll".to_string(), vec!["GetCurrentThreadId".to_string()]);
    }

    // 2. Section RVAs
    let text_rva: u32 = 0x1000;
    let mut text = obj.text.clone();
    if text.is_empty() {
        text.push(0xC3);
    }
    let text_vsize = text.len() as u32;
    let rdata_rva = text_rva + align_up(text_vsize as usize, SECTION_ALIGN as usize) as u32;

    // 3. Build `.rdata` layout:
    //    [IAT][IDT][ILT][Hint/Name table][DLL names][Program strings]
    let mut rdata: Vec<u8> = Vec::new();

    // 3a. Reserve IAT slots
    let iat_rva = rdata_rva;
    let mut dll_iat_offsets: Vec<usize> = Vec::new();
    let mut slot_iat_rvas: HashMap<(usize, usize), u32> = HashMap::default();
    for (dll_idx, dll_name) in dll_order.iter().enumerate() {
        dll_iat_offsets.push(rdata.len());
        let funcs = &dll_funcs[dll_name];
        for fn_idx in 0..funcs.len() {
            let entry_rva = rdata_rva + rdata.len() as u32;
            slot_iat_rvas.insert((dll_idx, fn_idx), entry_rva);
            rdata.extend_from_slice(&0u64.to_le_bytes());
        }
        // Null terminator for this DLL's IAT
        rdata.extend_from_slice(&0u64.to_le_bytes());
    }
    let iat_size = rdata.len() as u32;

    // 3b. Reserve Import Directory Table (IDT)
    while !rdata.len().is_multiple_of(4) {
        rdata.push(0);
    }
    let idt_offset = rdata.len();
    let idt_rva = rdata_rva + idt_offset as u32;
    let idt_count = dll_order.len() + 1; // +1 null terminator entry
    let idt_size = (idt_count * 20) as u32;
    rdata.resize(idt_offset + idt_size as usize, 0);

    // 3c. Reserve Import Lookup Table (ILT)
    while !rdata.len().is_multiple_of(8) {
        rdata.push(0);
    }
    let mut dll_ilt_offsets: Vec<usize> = Vec::new();
    for dll_name in &dll_order {
        dll_ilt_offsets.push(rdata.len());
        let funcs = &dll_funcs[dll_name];
        for _ in 0..=funcs.len() {
            rdata.extend_from_slice(&0u64.to_le_bytes());
        }
    }

    // 3d. Emit Hint/Name entries and fill IAT & ILT
    for (dll_idx, dll_name) in dll_order.iter().enumerate() {
        let funcs = &dll_funcs[dll_name];
        for (fn_idx, fn_name) in funcs.iter().enumerate() {
            while !rdata.len().is_multiple_of(2) {
                rdata.push(0);
            }
            let hn_rva = (rdata_rva + rdata.len() as u32) as u64;
            rdata.extend_from_slice(&0u16.to_le_bytes()); // Hint = 0
            rdata.extend_from_slice(fn_name.as_bytes());
            rdata.push(0);

            // Write hn_rva to both IAT and ILT
            let iat_off = dll_iat_offsets[dll_idx] + fn_idx * 8;
            let ilt_off = dll_ilt_offsets[dll_idx] + fn_idx * 8;
            rdata[iat_off..iat_off + 8].copy_from_slice(&hn_rva.to_le_bytes());
            rdata[ilt_off..ilt_off + 8].copy_from_slice(&hn_rva.to_le_bytes());
        }
    }

    // 3e. Emit DLL name strings and fill IDT entries
    for (dll_idx, dll_name) in dll_order.iter().enumerate() {
        let name_rva = rdata_rva + rdata.len() as u32;
        rdata.extend_from_slice(dll_name.as_bytes());
        rdata.push(0);

        let entry_off = idt_offset + dll_idx * 20;
        let ilt_rva = rdata_rva + dll_ilt_offsets[dll_idx] as u32;
        let this_iat_rva = rdata_rva + dll_iat_offsets[dll_idx] as u32;
        rdata[entry_off..entry_off + 4].copy_from_slice(&ilt_rva.to_le_bytes());
        // TimeDateStamp (4..8) = 0, ForwarderChain (8..12) = 0
        rdata[entry_off + 12..entry_off + 16].copy_from_slice(&name_rva.to_le_bytes());
        rdata[entry_off + 16..entry_off + 20].copy_from_slice(&this_iat_rva.to_le_bytes());
    }

    // 3f. Emit Export Directory Table (if DLL with exports)
    let mut export_dir_rva: u32 = 0;
    let mut export_dir_size: u32 = 0;
    let mut export_names_out: Vec<String> = Vec::new();
    if opts.is_dll && !opts.exports.is_empty() {
        while !rdata.len().is_multiple_of(4) {
            rdata.push(0);
        }
        let mut sorted_exports = opts.exports.clone();
        sorted_exports.sort_by(|a, b| a.0.cmp(&b.0));
        let count = sorted_exports.len() as u32;

        let dir_start = rdata.len();
        export_dir_rva = rdata_rva + dir_start as u32;
        rdata.resize(dir_start + 40, 0); // IMAGE_EXPORT_DIRECTORY

        let eat_off = rdata.len();
        let eat_rva = rdata_rva + eat_off as u32;
        for &(_, text_off) in &sorted_exports {
            let fn_rva = text_rva + text_off as u32;
            rdata.extend_from_slice(&fn_rva.to_le_bytes());
        }

        let name_ptrs_off = rdata.len();
        let name_ptrs_rva = rdata_rva + name_ptrs_off as u32;
        rdata.resize(name_ptrs_off + (count as usize) * 4, 0);

        let ordinals_off = rdata.len();
        let ordinals_rva = rdata_rva + ordinals_off as u32;
        for idx in 0..count {
            rdata.extend_from_slice(&(idx as u16).to_le_bytes());
        }

        let dll_name_rva = rdata_rva + rdata.len() as u32;
        let dname = if opts.dll_name.is_empty() {
            "strata.dll"
        } else {
            opts.dll_name.as_str()
        };
        rdata.extend_from_slice(dname.as_bytes());
        rdata.push(0);

        for (idx, (ename, _)) in sorted_exports.iter().enumerate() {
            export_names_out.push(ename.clone());
            let ename_rva = rdata_rva + rdata.len() as u32;
            rdata.extend_from_slice(ename.as_bytes());
            rdata.push(0);
            let ptr_pos = name_ptrs_off + idx * 4;
            rdata[ptr_pos..ptr_pos + 4].copy_from_slice(&ename_rva.to_le_bytes());
        }

        export_dir_size = (rdata.len() - dir_start) as u32;

        // Fill IMAGE_EXPORT_DIRECTORY (40 bytes)
        write_u32(&mut rdata, dir_start + 12, dll_name_rva); // Name RVA
        write_u32(&mut rdata, dir_start + 16, 1); // OrdinalBase = 1
        write_u32(&mut rdata, dir_start + 20, count); // NumberOfFunctions
        write_u32(&mut rdata, dir_start + 24, count); // NumberOfNames
        write_u32(&mut rdata, dir_start + 28, eat_rva); // AddressOfFunctions
        write_u32(&mut rdata, dir_start + 32, name_ptrs_rva); // AddressOfNames
        write_u32(&mut rdata, dir_start + 36, ordinals_rva); // AddressOfNameOrdinals
    }

    // 3g. Emit program string literals (null-terminated): those the code or a global still names.
    // A string only removed code used (a `--debug` check's message, in a release build) is left out.
    let mut named = vec![false; obj.strings.len()];
    for r in &obj.relocs {
        if let RelocKind::StringAddr(sid) = r.kind {
            named[sid] = true;
        }
    }
    for g in &obj.globals {
        if let Some(sid) = g.init_str {
            named[sid] = true;
        }
        for &(_, sid) in &g.init_strs {
            named[sid] = true;
        }
    }
    let mut string_rvas: Vec<u32> = Vec::with_capacity(obj.strings.len());
    for (sid, s) in obj.strings.iter().enumerate() {
        if !named[sid] {
            string_rvas.push(0);
            continue;
        }
        let rva = rdata_rva + rdata.len() as u32;
        string_rvas.push(rva);
        rdata.extend_from_slice(s);
        rdata.push(0);
    }

    // The constants the code reads from memory, each once.
    let constants_at = obj.constants.place(&mut rdata);

    // 3h. Emit Win64 SEH UNWIND_INFO (.xdata) and sorted RUNTIME_FUNCTION (.pdata) tables
    let mut pdata_rva: u32 = 0;
    let mut pdata_size: u32 = 0;
    if !obj.fn_symbols.is_empty() {
        let mut sorted_fns: Vec<&crate::codegen::emit::FnSymbol> = obj
            .fn_symbols
            .iter()
            .filter(|s| s.size > 0)
            .collect();
        sorted_fns.sort_by_key(|s| s.offset);

        let mut pdata_entries: Vec<(u32, u32, u32)> = Vec::with_capacity(sorted_fns.len());
        for sym in sorted_fns {
            while !rdata.len().is_multiple_of(4) {
                rdata.push(0);
            }
            let xdata_rva = rdata_rva + rdata.len() as u32;

            rdata.extend_from_slice(&unwind_info_bytes(&sym.unwind));

            let begin_rva = text_rva + sym.offset as u32;
            let end_rva = text_rva + (sym.offset + sym.size) as u32;
            pdata_entries.push((begin_rva, end_rva, xdata_rva));
        }

        if !pdata_entries.is_empty() {
            while !rdata.len().is_multiple_of(4) {
                rdata.push(0);
            }
            pdata_rva = rdata_rva + rdata.len() as u32;
            for (begin_rva, end_rva, xdata_rva) in &pdata_entries {
                rdata.extend_from_slice(&begin_rva.to_le_bytes());
                rdata.extend_from_slice(&end_rva.to_le_bytes());
                rdata.extend_from_slice(&xdata_rva.to_le_bytes());
            }
            pdata_size = (pdata_entries.len() * 12) as u32;
        }
    }

    // 3i. Optional CodeView 7.0 RSDS Debug Directory (`IMAGE_DIRECTORY_ENTRY_DEBUG`)
    let mut debug_dir_rva: u32 = 0;
    let mut debug_dir_size: u32 = 0;
    let mut debug_dir_ptr_patch: Option<(usize, u32)> = None;
    if let Some(pdb_path) = &opts.debug_pdb_path {
        while !rdata.len().is_multiple_of(4) {
            rdata.push(0);
        }
        let rsds_off_in_rdata = rdata.len() as u32;
        let rsds_rva = rdata_rva + rsds_off_in_rdata;
        let rsds_start = rdata.len();
        rdata.extend_from_slice(b"RSDS");
        rdata.extend_from_slice(&pdb_guid(pdb_path, obj));
        rdata.extend_from_slice(&1u32.to_le_bytes()); // Age = 1
        rdata.extend_from_slice(pdb_path.as_bytes());
        rdata.push(0); // NUL terminator
        let rsds_size = (rdata.len() - rsds_start) as u32;

        while !rdata.len().is_multiple_of(4) {
            rdata.push(0);
        }
        debug_dir_rva = rdata_rva + rdata.len() as u32;
        debug_dir_size = 28;
        // 28-byte IMAGE_DEBUG_DIRECTORY
        rdata.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
        rdata.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
        rdata.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
        rdata.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
        rdata.extend_from_slice(&2u32.to_le_bytes()); // Type = IMAGE_DEBUG_TYPE_CODEVIEW
        rdata.extend_from_slice(&rsds_size.to_le_bytes()); // SizeOfData
        rdata.extend_from_slice(&rsds_rva.to_le_bytes()); // AddressOfRawData
        let ptr_field_off = rdata.len();
        rdata.extend_from_slice(&0u32.to_le_bytes()); // PointerToRawData (patched once rdata_raw_ptr known)
        debug_dir_ptr_patch = Some((ptr_field_off, rsds_off_in_rdata));
    }

    // 3i. Module-level `let` globals live in read-only memory: a write through a pointer
    // faults instead of silently changing a value the compiler may have folded.
    let mut global_rvas: Vec<u32> = vec![0; obj.globals.len()];
    let mut dir64_reloc_rvas: Vec<u32> = Vec::new();
    for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.read_only) {
        // Sections start on a page, so an offset aligned to the type is an aligned address.
        while !rdata.len().is_multiple_of(g.align) {
            rdata.push(0);
        }
        let rva = rdata_rva + rdata.len() as u32;
        global_rvas[gi] = rva;
        rdata.extend_from_slice(&global_image_bytes(g, &string_rvas, &obj.fn_words, text_rva, rva, &mut dir64_reloc_rvas));
    }

    // 3j. Thread-locals: an `IMAGE_TLS_DIRECTORY64` and its empty list of callbacks, filled in
    // once `.data` is laid out. The loader gives each thread a copy of the template (in
    // `.data`) and writes the module's index into `_tls_index`.
    let has_tls = obj.globals.iter().any(|g| g.thread_local);
    let mut tls_dir_off = 0usize;
    if has_tls {
        while !rdata.len().is_multiple_of(8) {
            rdata.push(0);
        }
        tls_dir_off = rdata.len();
        rdata.resize(tls_dir_off + 40 + 8, 0);
    }

    if rdata.is_empty() {
        rdata.push(0);
    }
    let rdata_vsize = rdata.len() as u32;

    // 4. Build `.data` section for globals and collect DIR64 base-relocation RVAs for ASLR
    let data_rva = rdata_rva + align_up(rdata_vsize as usize, SECTION_ALIGN as usize) as u32;
    let mut data: Vec<u8> = Vec::new();
    // Globals that start as all zeros go last: the file holds `.data` only up to its last
    // byte that is not zero, and the loader fills the rest of the section with zeros. A
    // large zeroed buffer then costs nothing in the file.
    let starts_zero =
        |g: &crate::ir::IrGlobal| g.init_str.is_none() && g.init_strs.is_empty() && g.init_fns.is_empty() && g.init_self.is_empty() && g.init_bytes.iter().all(|&b| b == 0);
    // The thread-local template comes first, then `_tls_index`.
    let mut tls_start_rva = 0u32;
    let mut tls_index_rva = 0u32;
    if has_tls {
        tls_start_rva = data_rva;
        for (gi, g) in obj.globals.iter().enumerate().filter(|(_, g)| g.thread_local) {
            while !data.len().is_multiple_of(g.align) {
                data.push(0);
            }
            let rva = data_rva + data.len() as u32;
            global_rvas[gi] = rva;
            data.extend_from_slice(&global_image_bytes(g, &string_rvas, &obj.fn_words, text_rva, rva, &mut dir64_reloc_rvas));
        }
        while !data.len().is_multiple_of(16) {
            data.push(0);
        }
        let tls_end_rva = data_rva + data.len() as u32;
        tls_index_rva = tls_end_rva;
        data.extend_from_slice(&[0u8; 16]);
        // The directory's four addresses are absolute: relocated with the image.
        let dir_rva = rdata_rva + tls_dir_off as u32;
        let va = |rva: u32| IMAGE_BASE + rva as u64;
        write_u64(&mut rdata, tls_dir_off, va(tls_start_rva)); // StartAddressOfRawData
        write_u64(&mut rdata, tls_dir_off + 8, va(tls_end_rva)); // EndAddressOfRawData
        write_u64(&mut rdata, tls_dir_off + 16, va(tls_index_rva)); // AddressOfIndex
        write_u64(&mut rdata, tls_dir_off + 24, va(dir_rva + 40)); // AddressOfCallBacks (empty)
        // SizeOfZeroFill 0; Characteristics: the template's alignment.
        let align = obj.globals.iter().filter(|g| g.thread_local).map(|g| g.align).max().unwrap_or(8);
        write_u32(&mut rdata, tls_dir_off + 36, tls_alignment_flag(align));
        for k in 0..4 {
            dir64_reloc_rvas.push(dir_rva + 8 * k);
        }
    }
    let writable = obj.globals.iter().enumerate().filter(|(_, g)| !g.read_only && !g.thread_local);
    let order: Vec<(usize, &crate::ir::IrGlobal)> =
        writable.clone().filter(|(_, g)| !starts_zero(g)).chain(writable.filter(|(_, g)| starts_zero(g))).collect();
    for (gi, g) in order {
        while !data.len().is_multiple_of(g.align) {
            data.push(0);
        }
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

    // 4b. Build `.reloc` section (IMAGE_DIRECTORY_ENTRY_BASERELOC) for full 64-bit Windows ASLR
    let reloc_rva = data_rva + align_up(data_vsize as usize, SECTION_ALIGN as usize) as u32;
    let reloc_bytes = build_base_reloc_section(&dir64_reloc_rvas, data_rva);
    let reloc_vsize = reloc_bytes.len() as u32;

    // 5. Patch all relocations in `.text`
    for reloc in &obj.relocs {
        let target_rva = match reloc.kind {
            RelocKind::CallExtern(ext_id) => {
                let slot = extern_to_slot[&ext_id];
                slot_iat_rvas[&slot]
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

    // 6. Compute raw file offsets and aligned sizes
    let text_raw_size = align_up(text.len(), FILE_ALIGN as usize) as u32;
    let rdata_raw_size = align_up(rdata.len(), FILE_ALIGN as usize) as u32;
    let data_raw_size = align_up(data.len(), FILE_ALIGN as usize) as u32;
    let reloc_raw_size = align_up(reloc_bytes.len(), FILE_ALIGN as usize) as u32;

    let text_raw_ptr = HEADERS_SIZE;
    let rdata_raw_ptr = text_raw_ptr + text_raw_size;
    if let Some((ptr_field_off, rsds_off_in_rdata)) = debug_dir_ptr_patch {
        let raw_ptr = rdata_raw_ptr + rsds_off_in_rdata;
        rdata[ptr_field_off..ptr_field_off + 4].copy_from_slice(&raw_ptr.to_le_bytes());
    }
    let data_raw_ptr = rdata_raw_ptr + rdata_raw_size;
    let reloc_raw_ptr = data_raw_ptr + data_raw_size;

    let size_of_image =
        reloc_rva + align_up(reloc_vsize as usize, SECTION_ALIGN as usize) as u32;
    let entry_rva = text_rva + obj.entry_offset as u32;

    // 7. Assemble PE32+ binary
    let total_file_size = (reloc_raw_ptr + reloc_raw_size) as usize;
    let mut exe = vec![0u8; total_file_size];

    // 7a. DOS Header
    exe[0..2].copy_from_slice(b"MZ");
    exe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes()); // e_lfanew = 0x80

    // 7b. PE Signature + COFF File Header at 0x80
    let pe_off = 0x80usize;
    exe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");

    let coff_off = pe_off + 4;
    write_u16(&mut exe, coff_off, 0x8664); // Machine = AMD64
    write_u16(&mut exe, coff_off + 2, 4); // NumberOfSections = 4 (.text, .rdata, .data, .reloc)
    write_u32(&mut exe, coff_off + 4, 0); // TimeDateStamp
    write_u32(&mut exe, coff_off + 8, 0); // PointerToSymbolTable
    write_u32(&mut exe, coff_off + 12, 0); // NumberOfSymbols
    write_u16(&mut exe, coff_off + 16, 240); // SizeOfOptionalHeader
    let coff_chars: u16 = if opts.is_dll { 0x2022 } else { 0x0022 };
    write_u16(&mut exe, coff_off + 18, coff_chars); // EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE [| DLL]

    // 7c. Optional Header (PE32+) at 0x98 (240 bytes)
    let opt = coff_off + 20;
    write_u16(&mut exe, opt, 0x020B); // Magic = PE32+
    exe[opt + 2] = 1; // MajorLinkerVersion
    exe[opt + 3] = 0; // MinorLinkerVersion
    write_u32(&mut exe, opt + 4, text_raw_size); // SizeOfCode
    write_u32(
        &mut exe,
        opt + 8,
        rdata_raw_size + data_raw_size + reloc_raw_size,
    ); // SizeOfInitializedData
    write_u32(&mut exe, opt + 12, 0); // SizeOfUninitializedData
    write_u32(&mut exe, opt + 16, entry_rva); // AddressOfEntryPoint
    write_u32(&mut exe, opt + 20, text_rva); // BaseOfCode
    write_u64(&mut exe, opt + 24, IMAGE_BASE); // ImageBase
    write_u32(&mut exe, opt + 32, SECTION_ALIGN); // SectionAlignment
    write_u32(&mut exe, opt + 36, FILE_ALIGN); // FileAlignment
    write_u16(&mut exe, opt + 40, 6); // MajorOperatingSystemVersion
    write_u16(&mut exe, opt + 42, 0); // MinorOperatingSystemVersion
    write_u16(&mut exe, opt + 44, 0); // MajorImageVersion
    write_u16(&mut exe, opt + 46, 0); // MinorImageVersion
    write_u16(&mut exe, opt + 48, 6); // MajorSubsystemVersion
    write_u16(&mut exe, opt + 50, 0); // MinorSubsystemVersion
    write_u32(&mut exe, opt + 52, 0); // Win32VersionValue
    write_u32(&mut exe, opt + 56, size_of_image); // SizeOfImage
    write_u32(&mut exe, opt + 60, HEADERS_SIZE); // SizeOfHeaders
    write_u32(&mut exe, opt + 64, 0); // CheckSum
    write_u16(&mut exe, opt + 68, opts.subsystem as u16); // Subsystem (Console=3, GUI=2)
    // HIGH_ENTROPY_VA (0x0020) | DYNAMIC_BASE (0x0040) | NX_COMPAT (0x0100) | TERMINAL_SERVER_AWARE (0x8000)
    write_u16(&mut exe, opt + 70, 0x8160);
    write_u64(&mut exe, opt + 72, opts.stack_reserve); // SizeOfStackReserve
    write_u64(&mut exe, opt + 80, 0x1_0000); // SizeOfStackCommit (64 KB)
    write_u64(&mut exe, opt + 88, 0x10_0000); // SizeOfHeapReserve
    write_u64(&mut exe, opt + 96, 0x1000); // SizeOfHeapCommit
    write_u32(&mut exe, opt + 104, 0); // LoaderFlags
    write_u32(&mut exe, opt + 108, 16); // NumberOfRvaAndSizes

    // Data Directories at opt + 112
    let dd = opt + 112;
    // [0] Export Table (DLLs)
    if export_dir_rva != 0 {
        write_u32(&mut exe, dd, export_dir_rva);
        write_u32(&mut exe, dd + 4, export_dir_size);
    }
    // [1] Import Table
    if !dll_order.is_empty() {
        write_u32(&mut exe, dd + 8, idt_rva);
        write_u32(&mut exe, dd + 8 + 4, idt_size);
        // [12] IAT
        write_u32(&mut exe, dd + 12 * 8, iat_rva);
        write_u32(&mut exe, dd + 12 * 8 + 4, iat_size);
    }
    // [3] Exception Table (.pdata RUNTIME_FUNCTION array)
    if pdata_rva != 0 {
        write_u32(&mut exe, dd + 3 * 8, pdata_rva);
        write_u32(&mut exe, dd + 3 * 8 + 4, pdata_size);
    }
    // [5] Base Relocation Table (.reloc)
    write_u32(&mut exe, dd + 5 * 8, reloc_rva);
    write_u32(&mut exe, dd + 5 * 8 + 4, reloc_vsize);
    // [9] TLS Directory
    if has_tls {
        write_u32(&mut exe, dd + 9 * 8, rdata_rva + tls_dir_off as u32);
        write_u32(&mut exe, dd + 9 * 8 + 4, 40);
    }
    // [6] Debug Directory (CodeView RSDS)
    if debug_dir_rva != 0 {
        write_u32(&mut exe, dd + 6 * 8, debug_dir_rva);
        write_u32(&mut exe, dd + 6 * 8 + 4, debug_dir_size);
    }

    // 7d. Section Headers at opt + 240
    let sec_off = opt + 240;
    write_section_hdr(
        &mut exe,
        sec_off,
        b".text\0\0\0",
        text_vsize,
        text_rva,
        text_raw_size,
        text_raw_ptr,
        0x6000_0020, // CNT_CODE | MEM_EXECUTE | MEM_READ
    );
    write_section_hdr(
        &mut exe,
        sec_off + 40,
        b".rdata\0\0",
        rdata_vsize,
        rdata_rva,
        rdata_raw_size,
        rdata_raw_ptr,
        0x4000_0040, // CNT_INITIALIZED_DATA | MEM_READ
    );
    write_section_hdr(
        &mut exe,
        sec_off + 80,
        b".data\0\0\0",
        data_vsize,
        data_rva,
        data_raw_size,
        data_raw_ptr,
        0xC000_0040, // CNT_INITIALIZED_DATA | MEM_READ | MEM_WRITE
    );
    write_section_hdr(
        &mut exe,
        sec_off + 120,
        b".reloc\0\0",
        reloc_vsize,
        reloc_rva,
        reloc_raw_size,
        reloc_raw_ptr,
        0x4200_0040, // CNT_INITIALIZED_DATA | MEM_DISCARDABLE | MEM_READ
    );

    // 7e. Copy section payloads
    exe[text_raw_ptr as usize..text_raw_ptr as usize + text.len()].copy_from_slice(&text);
    exe[rdata_raw_ptr as usize..rdata_raw_ptr as usize + rdata.len()].copy_from_slice(&rdata);
    exe[data_raw_ptr as usize..data_raw_ptr as usize + data.len()].copy_from_slice(&data);
    exe[reloc_raw_ptr as usize..reloc_raw_ptr as usize + reloc_bytes.len()]
        .copy_from_slice(&reloc_bytes);

    let imports = dll_order
        .into_iter()
        .map(|d| {
            let fns = dll_funcs.remove(&d).unwrap();
            (d, fns)
        })
        .collect();

    // The `.pdb`, with the section headers just written, which it maps addresses by.
    let pdb_bytes = opts.debug_pdb_path.as_ref().map(|path| {
        let module_name = path.strip_suffix(".pdb").map_or(path.clone(), |stem| format!("{stem}.exe"));
        crate::linker::pdb::write_pdb(&crate::linker::pdb::PdbInput {
            obj,
            guid: pdb_guid(path, obj),
            age: 1,
            section_headers: &exe[sec_off..sec_off + 4 * 40],
            module_name: &module_name,
            types: &obj.debug_types,
        })
    });
    LinkReport {
        pdb_bytes,
        exe_bytes: exe,
        text_rva,
        text_size: text_vsize,
        rdata_rva,
        rdata_size: rdata_vsize,
        data_rva,
        data_size: data_vsize,
        entry_rva,
        imports,
        exports: export_names_out,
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

/// `IMAGE_SCN_ALIGN_*` for a TLS template aligned to `align` bytes, as the TLS directory's
/// Characteristics records it.
pub(crate) fn tls_alignment_flag(align: usize) -> u32 {
    let log2 = align.max(1).trailing_zeros().min(13);
    (log2 + 1) << 20
}

pub(crate) fn build_base_reloc_section(dir64_rvas: &[u32], fallback_page_rva: u32) -> Vec<u8> {
    let mut out = Vec::new();
    if dir64_rvas.is_empty() {
        // Minimal valid 12-byte no-op relocation block (IMAGE_REL_BASED_ABSOLUTE = 0)
        out.extend_from_slice(&fallback_page_rva.to_le_bytes());
        out.extend_from_slice(&12u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        return out;
    }

    let mut pages: Vec<(u32, Vec<u16>)> = Vec::new();
    for &rva in dir64_rvas {
        let page = rva & !0xFFF;
        let entry: u16 = (10u16 << 12) | ((rva & 0xFFF) as u16); // IMAGE_REL_BASED_DIR64 = 10
        if let Some((_, list)) = pages.iter_mut().find(|(p, _)| *p == page) {
            list.push(entry);
        } else {
            pages.push((page, vec![entry]));
        }
    }

    for (page, mut entries) in pages {
        if entries.len() % 2 != 0 {
            entries.push(0); // Pad to 4-byte boundary with IMAGE_REL_BASED_ABSOLUTE
        }
        let block_size = (8 + entries.len() * 2) as u32;
        out.extend_from_slice(&page.to_le_bytes());
        out.extend_from_slice(&block_size.to_le_bytes());
        for e in entries {
            out.extend_from_slice(&e.to_le_bytes());
        }
    }
    out
}

fn write_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
}

fn write_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn write_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn write_section_hdr(
    buf: &mut [u8],
    off: usize,
    name: &[u8; 8],
    vsize: u32,
    vaddr: u32,
    raw_size: u32,
    raw_ptr: u32,
    chars: u32,
) {
    buf[off..off + 8].copy_from_slice(name);
    write_u32(buf, off + 8, vsize);
    write_u32(buf, off + 12, vaddr);
    write_u32(buf, off + 16, raw_size);
    write_u32(buf, off + 20, raw_ptr);
    write_u32(buf, off + 24, 0); // PointerToRelocations
    write_u32(buf, off + 28, 0); // PointerToLinenumbers
    write_u16(buf, off + 32, 0); // NumberOfRelocations
    write_u16(buf, off + 34, 0); // NumberOfLinenumbers
    write_u32(buf, off + 36, chars);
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
