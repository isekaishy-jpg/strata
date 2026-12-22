//! Multi-object AMD64 COFF `.obj` parser and PE32+ linker.
//! Links multiple COFF `.obj` files directly into a standalone Windows PE32+ `.exe`.

use crate::quick::{HashMap, HashSet};

use crate::types::align_up;

const ARCHIVE_MAGIC: &[u8; 8] = b"!<arch>\n";

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_REL_AMD64_ADDR64: u16 = 0x0001;
const IMAGE_REL_AMD64_ADDR32NB: u16 = 0x0003;
const IMAGE_REL_AMD64_REL32: u16 = 0x0004;
const IMAGE_REL_AMD64_SECREL: u16 = 0x000B;
/// Section flag: one of several copies of the same thing, of which a linker keeps one.
const IMAGE_SCN_LNK_COMDAT: u32 = 0x0000_1000;
const IMAGE_SCN_CNT_UNINITIALIZED_DATA: u32 = 0x0000_0080;
/// Section flag: the section has more relocations than its header's 16-bit count can say.
const IMAGE_SCN_LNK_NRELOC_OVFL: u32 = 0x0100_0000;
const IMAGE_BASE: u64 = 0x0000_0001_4000_0000;
const SECTION_ALIGN: u32 = 0x1000;
const FILE_ALIGN: u32 = 0x0200;
const HEADERS_SIZE: u32 = 0x0400;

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
    /// Whether the section is a COMDAT: a symbol it defines may be defined by other objects too.
    pub comdat: bool,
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
    pub section_num: i16, // 1-based section index; 0 = undefined
    pub storage_class: u8,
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
            let name = String::from_utf8_lossy(raw_name)
                .trim_end_matches('\0')
                .to_string();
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
                comdat: characteristics & IMAGE_SCN_LNK_COMDAT != 0,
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
            symbols[idx] = Some(CoffSymbol {
                name,
                value,
                section_num,
                storage_class,
            });
            idx += 1 + num_aux;
        }

        Ok(CoffObject { sections, symbols })
    }

    /// Return all external defined symbol names (`storage_class == 2`, `section_num > 0`).
    pub fn defined_external_symbols(&self) -> Vec<String> {
        self.symbols
            .iter()
            .flatten()
            .filter(|s| s.storage_class == 2 && s.section_num > 0)
            .map(|s| s.name.clone())
            .collect()
    }

    /// Return all referenced undefined symbol names (`section_num == 0`, excluding `dll!Fn` imports).
    pub fn referenced_undefined_symbols(&self) -> Vec<String> {
        let mut out = Vec::new();
        for sec in &self.sections {
            for rel in &sec.relocs {
                if let Some(Some(sym)) = self.symbols.get(rel.sym_idx as usize)
                    && sym.section_num == 0 && !sym.name.contains('!') {
                        out.push(sym.name.clone());
                    }
            }
        }
        out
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

            // Parse standard AMD64 COFF object members (skip short import headers where sig1=0, sig2=0xFFFF)
            if payload.len() >= 20 && read_u16(payload, 0) == IMAGE_FILE_MACHINE_AMD64 {
                let object = CoffObject::parse(payload)
                    .map_err(|e| format!("archive member '{name}': {e}"))?;
                members.push(CoffArchiveMember { name, object });
            }
        }

        Ok(CoffArchive { members })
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
    let mut parsed_syms: Vec<Vec<String>> = Vec::with_capacity(members.len());
    let mut total_syms = 0usize;
    let mut sym_names_len = 0usize;
    for (name, raw) in members {
        let obj = CoffObject::parse(raw).map_err(|e| format!("archive member '{name}': {e}"))?;
        let syms = obj.defined_external_symbols();
        for s in &syms {
            sym_names_len += s.len() + 1;
        }
        total_syms += syms.len();
        parsed_syms.push(syms);
    }

    // A member's header has 16 bytes for its name. A longer name goes in the longnames member
    // (`//`), each ended by `/` and a line feed, and the header holds `/` and the name's offset
    // there. An archive with one symbol directory, as this is, is read that way by other tools.
    let mut longnames: Vec<u8> = Vec::new();
    let mut header_names: Vec<String> = Vec::with_capacity(members.len());
    for (name, _) in members {
        let name = name.strip_suffix('/').unwrap_or(name);
        if name.len() <= ARCHIVE_SHORT_NAME {
            header_names.push(format!("{name}/"));
        } else {
            header_names.push(format!("/{}", longnames.len()));
            longnames.extend_from_slice(name.as_bytes());
            longnames.extend_from_slice(b"/\n");
        }
    }
    let longnames_len = if longnames.is_empty() { 0 } else { 60 + longnames.len() + (longnames.len() % 2) };

    // 1st linker member payload size: 4-byte count + 4*total_syms offsets + NUL-terminated names
    let dir_payload_len = 4 + 4 * total_syms + sym_names_len;
    let dir_padded_len = dir_payload_len + (dir_payload_len % 2);
    let first_member_off = 8 + 60 + dir_padded_len + longnames_len;

    // Precompute exact byte offset of each member header in the archive
    let mut member_offsets = Vec::with_capacity(members.len());
    let mut cur_off = first_member_off;
    for (_, raw) in members {
        member_offsets.push(cur_off as u32);
        let padded = raw.len() + (raw.len() % 2);
        cur_off += 60 + padded;
    }

    let mut dir_payload = Vec::with_capacity(dir_payload_len);
    dir_payload.extend_from_slice(&(total_syms as u32).to_be_bytes());
    for (mi, syms) in parsed_syms.iter().enumerate() {
        for _ in syms {
            dir_payload.extend_from_slice(&member_offsets[mi].to_be_bytes());
        }
    }
    for syms in &parsed_syms {
        for s in syms {
            dir_payload.extend_from_slice(s.as_bytes());
            dir_payload.push(0);
        }
    }

    let mut out = Vec::with_capacity(cur_off);
    out.extend_from_slice(ARCHIVE_MAGIC);
    push_archive_member(&mut out, "/", &dir_payload);
    if !longnames.is_empty() {
        push_archive_member(&mut out, "//", &longnames);
    }
    for (header_name, (_, raw)) in header_names.iter().zip(members) {
        push_archive_member(&mut out, header_name, raw);
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecKind {
    Text,
    Rdata,
    Data,
    /// `.pdata`: the `RUNTIME_FUNCTION` entries that tell Windows how to unwind each function.
    Pdata,
}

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
    link_named_coff_objects_as(objects, &ObjectLink::default())
}

/// What a program linked from object files is, beyond its code: what a direct build takes
/// from its request.
#[derive(Debug, Clone, Copy)]
pub struct ObjectLink {
    /// A windowed program, which gets no console, and not a console program.
    pub windowed: bool,
    /// The stack the main thread gets, and every thread started without a size of its own.
    pub stack_reserve: u64,
}

impl Default for ObjectLink {
    fn default() -> Self {
        Self { windowed: false, stack_reserve: super::DEFAULT_STACK_BYTES }
    }
}

/// [`link_named_coff_objects`], as `options` say.
pub fn link_named_coff_objects_as(objects: &[(&str, &[u8])], options: &ObjectLink) -> Result<Vec<u8>, String> {
    let mut parsed: Vec<CoffObject> = Vec::new();
    // What each object in `parsed` is called in an error; an archive's member is `lib(member)`.
    let mut names: Vec<String> = Vec::new();
    let mut archive_pool: Vec<(String, CoffObject)> = Vec::new();
    for (name, raw) in objects {
        if CoffArchive::is_archive(raw) {
            let arch = CoffArchive::parse(raw).map_err(|e| format!("{name}: {e}"))?;
            archive_pool.extend(arch.members.into_iter().map(|member| (format!("{name}({})", member.name), member.object)));
        } else {
            let obj = CoffObject::parse(raw).map_err(|e| format!("{name}: {e}"))?;
            parsed.push(obj);
            names.push(name.to_string());
        }
    }

    // Demand-driven archive extraction: iteratively pull archive members defining any unresolved symbol
    if !archive_pool.is_empty() {
        let mut defined: HashSet<String> = HashSet::default();
        let mut referenced: HashSet<String> = HashSet::default();
        for obj in &parsed {
            for s in obj.defined_external_symbols() {
                defined.insert(s);
            }
            for s in obj.referenced_undefined_symbols() {
                referenced.insert(s);
            }
        }
        let mut pulled = vec![false; archive_pool.len()];
        loop {
            let mut added = false;
            for (mi, (member_name, member)) in archive_pool.iter().enumerate() {
                if pulled[mi] {
                    continue;
                }
                let defines_needed = member
                    .defined_external_symbols()
                    .iter()
                    .any(|s| !defined.contains(s) && referenced.contains(s));
                if defines_needed {
                    pulled[mi] = true;
                    for s in member.defined_external_symbols() {
                        defined.insert(s);
                    }
                    for s in member.referenced_undefined_symbols() {
                        referenced.insert(s);
                    }
                    parsed.push(member.clone());
                    names.push(member_name.clone());
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }

    let mut merged_text: Vec<u8> = Vec::new();
    let mut merged_rdata_user: Vec<u8> = Vec::new();
    let mut merged_data: Vec<u8> = Vec::new();
    let mut merged_pdata: Vec<u8> = Vec::new();
    // The strictest alignment among the read-only sections: where their merged bytes start.
    let mut rdata_align = 16usize;

    // Per-object section placement: (obj_idx, sec_num_1based) -> (SecKind, base_offset)
    let mut sec_map: HashMap<(usize, i16), (SecKind, usize)> = HashMap::default();
    // Global defined symbols: name -> (SecKind, offset_in_section, index of the defining object)
    let mut global_syms: HashMap<String, (SecKind, usize, usize)> = HashMap::default();
    // Names defined by two objects, with the two: (name, first object, second object)
    let mut duplicates: Vec<(String, usize, usize)> = Vec::new();

    // Thread-locals (`.tls`, and `.tls$...` in the order of their names, as grouped sections
    // are) form the TLS template: placed first in `.data`, where their symbols and pointers
    // resolve as any data's do. The loader copies the template for each thread.
    let is_tls = |name: &str| name == ".tls" || name.starts_with(".tls$");
    let mut tls_parts: Vec<(&str, usize, i16)> = Vec::new();
    for (obj_idx, obj) in parsed.iter().enumerate() {
        for (sidx, sec) in obj.sections.iter().enumerate() {
            if is_tls(&sec.name) {
                tls_parts.push((&sec.name, obj_idx, (sidx + 1) as i16));
            }
        }
    }
    tls_parts.sort_by(|a, b| a.0.cmp(b.0));
    let mut tls_align = 8usize;
    for &(_, obj_idx, sec_num) in &tls_parts {
        let sec = &parsed[obj_idx].sections[(sec_num - 1) as usize];
        let align = sec.align.max(1);
        tls_align = tls_align.max(align);
        while !merged_data.len().is_multiple_of(align) {
            merged_data.push(0);
        }
        sec_map.insert((obj_idx, sec_num), (SecKind::Data, merged_data.len()));
        merged_data.extend_from_slice(&sec.data);
        merged_data.resize(merged_data.len() + sec.zero_size, 0);
    }
    let has_tls = !tls_parts.is_empty();
    while !merged_data.len().is_multiple_of(16) {
        merged_data.push(0);
    }
    let tls_end_off = merged_data.len();

    for (obj_idx, obj) in parsed.iter().enumerate() {
        for (sidx, sec) in obj.sections.iter().enumerate() {
            let sec_num = (sidx + 1) as i16;
            if is_tls(&sec.name) {
                continue;
            }
            // Each section is placed at the alignment it asks for: an `align(16)` global, or
            // a C compiler's vector constants, must stay aligned in the program.
            let align = sec.align.max(1);
            if sec.name.starts_with(".text") {
                while !merged_text.len().is_multiple_of(align.max(16)) {
                    merged_text.push(0x90);
                }
                let base = merged_text.len();
                merged_text.extend_from_slice(&sec.data);
                sec_map.insert((obj_idx, sec_num), (SecKind::Text, base));
            } else if sec.name.starts_with(".pdata") {
                // 12-byte entries, gathered from every object into one table.
                while !merged_pdata.len().is_multiple_of(4) {
                    merged_pdata.push(0);
                }
                let base = merged_pdata.len();
                merged_pdata.extend_from_slice(&sec.data);
                sec_map.insert((obj_idx, sec_num), (SecKind::Pdata, base));
            } else if sec.name.starts_with(".rdata") || sec.name.starts_with(".xdata") {
                // `.xdata` holds the unwind records `.pdata` points at: read-only data.
                while !merged_rdata_user.len().is_multiple_of(align) {
                    merged_rdata_user.push(0);
                }
                rdata_align = rdata_align.max(align);
                let base = merged_rdata_user.len();
                merged_rdata_user.extend_from_slice(&sec.data);
                sec_map.insert((obj_idx, sec_num), (SecKind::Rdata, base));
            } else if sec.name.starts_with(".data") || sec.name.starts_with(".bss") {
                // Uninitialized data (`.bss`, a C global with no initializer) is zeroes here.
                while !merged_data.len().is_multiple_of(align) {
                    merged_data.push(0);
                }
                let base = merged_data.len();
                merged_data.extend_from_slice(&sec.data);
                merged_data.resize(merged_data.len() + sec.zero_size, 0);
                sec_map.insert((obj_idx, sec_num), (SecKind::Data, base));
            }
        }

        // Register external defined symbols (`storage_class == 2`, `section_num > 0`)
        for sym in obj.symbols.iter().flatten() {
            if sym.storage_class == 2 && sym.section_num > 0
                && let Some(&(kind, base)) = sec_map.get(&(obj_idx, sym.section_num)) {
                    let sec = &obj.sections[(sym.section_num - 1) as usize];
                    check_symbol_in_section(sym, sec, &names[obj_idx])?;
                    match global_syms.get(&sym.name) {
                        None => {
                            global_syms.insert(sym.name.clone(), (kind, base + sym.value as usize, obj_idx));
                        }
                        // A COMDAT section is one of several copies of the same thing: the
                        // first is kept, and the others are not a second definition.
                        Some(&(_, _, first)) if first != obj_idx && !sec.comdat => {
                            duplicates.push((sym.name.clone(), first, obj_idx));
                        }
                        Some(_) => {}
                    }
                }
        }
    }

    // A name defined twice is an error when it is used: when some object refers to it, or when
    // it is the program's entry. Which definition was meant cannot be known. Every object made
    // by `--obj` also defines names nothing outside it refers to (`DllMain`, and each function
    // and global under its `m0_` name); two objects sharing such a name is no mistake.
    let mut used: HashSet<String> = HashSet::default();
    used.insert("_start".to_string());
    for obj in &parsed {
        used.extend(obj.referenced_undefined_symbols());
    }
    if let Some((name, first, second)) = duplicates.iter().find(|(name, ..)| used.contains(name)) {
        let what = if name == "_start" { " (the program's entry: each of these objects has a `main`)" } else { "" };
        return Err(format!(
            "duplicate symbol '{name}'{what}: defined in {} and in {}",
            names[*first], names[*second]
        ));
    }

    // The module's TLS index, unless an input (such as a C runtime's `tlssup`) defines it.
    if has_tls && !global_syms.contains_key("_tls_index") {
        while !merged_data.len().is_multiple_of(8) {
            merged_data.push(0);
        }
        global_syms.insert("_tls_index".to_string(), (SecKind::Data, merged_data.len(), usize::MAX));
        merged_data.extend_from_slice(&[0u8; 8]);
    }

    let entry_offset = match global_syms.get("_start") {
        Some(&(SecKind::Text, off, _)) => off,
        _ => return Err("linker error: entry symbol '_start' not found in any input .obj".to_string()),
    };

    // Collect all DLL imports (`dll!Fn`) referenced by relocations
    let mut dll_order: Vec<String> = Vec::new();
    let mut dll_funcs: HashMap<String, Vec<String>> = HashMap::default();
    for obj in &parsed {
        for sec in &obj.sections {
            for rel in &sec.relocs {
                if let Some(Some(sym)) = obj.symbols.get(rel.sym_idx as usize)
                    && sym.section_num == 0
                        && let Some((dll, fname)) = sym.name.split_once('!') {
                            if dll.is_empty() || fname.is_empty() {
                                return Err(format!("malformed import symbol '{}' (an import is written dll!function)", sym.name));
                            }
                            let dll_idx = if let Some(p) =
                                dll_order.iter().position(|d| d.eq_ignore_ascii_case(dll))
                            {
                                p
                            } else {
                                let p = dll_order.len();
                                dll_order.push(dll.to_string());
                                dll_funcs.insert(dll.to_string(), Vec::new());
                                p
                            };
                            let funcs = dll_funcs.get_mut(&dll_order[dll_idx]).unwrap();
                            if !funcs.iter().any(|f| f == fname) {
                                funcs.push(fname.to_string());
                            }
                        }
            }
        }
    }

    // Windows sets up a module's thread-locals while it processes its imports: an image with
    // thread-locals and no imports would never get its TLS slot, so it imports one function.
    if has_tls && dll_order.is_empty() {
        dll_order.push("kernel32.dll".to_string());
        dll_funcs.insert("kernel32.dll".to_string(), vec!["GetCurrentThreadId".to_string()]);
    }

    // Section RVAs
    let text_rva: u32 = 0x1000;
    if merged_text.is_empty() {
        merged_text.push(0xC3);
    }
    let text_vsize = merged_text.len() as u32;
    let rdata_rva = text_rva + align_up(text_vsize as usize, SECTION_ALIGN as usize) as u32;

    // Build `.rdata` = [IAT][IDT][ILT][Hint/Name][DLL names][merged_rdata_user]
    let mut rdata: Vec<u8> = Vec::new();
    let iat_rva = rdata_rva;
    let mut dll_iat_offsets = Vec::new();
    let mut import_iat_rva: HashMap<(String, String), u32> = HashMap::default();

    for dll_name in &dll_order {
        dll_iat_offsets.push(rdata.len());
        let funcs = &dll_funcs[dll_name];
        for fname in funcs {
            let entry_rva = rdata_rva + rdata.len() as u32;
            import_iat_rva.insert((dll_name.to_ascii_lowercase(), fname.clone()), entry_rva);
            rdata.extend_from_slice(&0u64.to_le_bytes());
        }
        rdata.extend_from_slice(&0u64.to_le_bytes());
    }
    let iat_size = rdata.len() as u32;

    while !rdata.len().is_multiple_of(4) {
        rdata.push(0);
    }
    let idt_offset = rdata.len();
    let idt_rva = rdata_rva + idt_offset as u32;
    let idt_size = ((dll_order.len() + 1) * 20) as u32;
    rdata.resize(idt_offset + idt_size as usize, 0);

    while !rdata.len().is_multiple_of(8) {
        rdata.push(0);
    }
    let mut dll_ilt_offsets = Vec::new();
    for dll_name in &dll_order {
        dll_ilt_offsets.push(rdata.len());
        let funcs = &dll_funcs[dll_name];
        for _ in 0..=funcs.len() {
            rdata.extend_from_slice(&0u64.to_le_bytes());
        }
    }

    for (dll_idx, dll_name) in dll_order.iter().enumerate() {
        let funcs = &dll_funcs[dll_name];
        for (fn_idx, fn_name) in funcs.iter().enumerate() {
            while !rdata.len().is_multiple_of(2) {
                rdata.push(0);
            }
            let hn_rva = (rdata_rva + rdata.len() as u32) as u64;
            rdata.extend_from_slice(&0u16.to_le_bytes());
            rdata.extend_from_slice(fn_name.as_bytes());
            rdata.push(0);
            let iat_off = dll_iat_offsets[dll_idx] + fn_idx * 8;
            let ilt_off = dll_ilt_offsets[dll_idx] + fn_idx * 8;
            rdata[iat_off..iat_off + 8].copy_from_slice(&hn_rva.to_le_bytes());
            rdata[ilt_off..ilt_off + 8].copy_from_slice(&hn_rva.to_le_bytes());
        }
    }

    for (dll_idx, dll_name) in dll_order.iter().enumerate() {
        let name_rva = rdata_rva + rdata.len() as u32;
        rdata.extend_from_slice(dll_name.as_bytes());
        rdata.push(0);
        let entry_off = idt_offset + dll_idx * 20;
        let ilt_rva = rdata_rva + dll_ilt_offsets[dll_idx] as u32;
        let this_iat_rva = rdata_rva + dll_iat_offsets[dll_idx] as u32;
        rdata[entry_off..entry_off + 4].copy_from_slice(&ilt_rva.to_le_bytes());
        rdata[entry_off + 12..entry_off + 16].copy_from_slice(&name_rva.to_le_bytes());
        rdata[entry_off + 16..entry_off + 20].copy_from_slice(&this_iat_rva.to_le_bytes());
    }

    // The section starts on a page, so an offset aligned to the strictest section is enough.
    while !rdata.len().is_multiple_of(rdata_align) {
        rdata.push(0);
    }
    let user_rdata_rva = rdata_rva + rdata.len() as u32;
    rdata.extend_from_slice(&merged_rdata_user);
    while !rdata.len().is_multiple_of(4) {
        rdata.push(0);
    }
    let pdata_off = rdata.len();
    let pdata_rva = rdata_rva + pdata_off as u32;
    rdata.extend_from_slice(&merged_pdata);
    // The TLS directory and its empty list of callbacks, unless an input brings its own
    // (`_tls_used`, the C runtime's); filled in once `.data` has its place.
    let own_tls_dir = has_tls && !global_syms.contains_key("_tls_used");
    let mut tls_dir_off = 0usize;
    if own_tls_dir {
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

    let data_rva = rdata_rva + align_up(rdata_vsize as usize, SECTION_ALIGN as usize) as u32;
    if merged_data.is_empty() {
        merged_data.resize(8, 0);
    }
    let data_vsize = merged_data.len() as u32;

    let section_rva = |kind: SecKind, off: usize| -> u32 {
        match kind {
            SecKind::Text => text_rva + off as u32,
            SecKind::Rdata => user_rdata_rva + off as u32,
            SecKind::Data => data_rva + off as u32,
            SecKind::Pdata => pdata_rva + off as u32,
        }
    };

    // Patch relocations across all input COFF objects: RIP-relative REL32 in `.text`, and
    // absolute ADDR64 in `.rdata`/`.data` (pointers stored in globals, such as a `str`'s data).
    // Each absolute address is written for the preferred base and noted: Windows adds to it
    // how far it moved the image (`.reloc`), as it does in a program built directly.
    let mut absolute: Vec<u32> = Vec::new();
    let user_rdata_off = (user_rdata_rva - rdata_rva) as usize;
    for (obj_idx, obj) in parsed.iter().enumerate() {
        let obj_name = &names[obj_idx];
        for (sidx, sec) in obj.sections.iter().enumerate() {
            let sec_num = (sidx + 1) as i16;
            let Some(&(sec_kind, sec_base)) = sec_map.get(&(obj_idx, sec_num)) else {
                continue;
            };
            for rel in &sec.relocs {
                // Code refers to things by RIP-relative REL32; data by absolute ADDR64, or by
                // image-relative ADDR32NB as unwind data does.
                let width = match (sec_kind, rel.reloc_type) {
                    (SecKind::Text, IMAGE_REL_AMD64_REL32) => Some(4),
                    (SecKind::Text, IMAGE_REL_AMD64_SECREL) => Some(4),
                    (SecKind::Rdata | SecKind::Data, IMAGE_REL_AMD64_ADDR64) => Some(8),
                    (SecKind::Rdata | SecKind::Data | SecKind::Pdata, IMAGE_REL_AMD64_ADDR32NB) => Some(4),
                    _ => None,
                };
                let Some(width) = width else {
                    return Err(format!(
                        "unsupported COFF relocation type {} in {}",
                        rel.reloc_type, sec.name
                    ));
                };
                // The field a relocation patches lies inside the section it belongs to. One
                // outside it would patch another object's bytes, or none at all.
                if rel.offset as usize + width > sec.data.len() {
                    return Err(format!(
                        "{obj_name}: relocation at offset {} is outside section {} ({} bytes)",
                        rel.offset,
                        sec.name,
                        sec.data.len()
                    ));
                }
                let sym = obj
                    .symbols
                    .get(rel.sym_idx as usize)
                    .and_then(|s| s.as_ref())
                    .ok_or_else(|| format!("invalid symbol index {}", rel.sym_idx))?;

                let target_rva = if sym.section_num > 0 {
                    // Local or defined symbol within this object
                    let &(kind, base) = sec_map
                        .get(&(obj_idx, sym.section_num))
                        .ok_or_else(|| format!("unknown section {}", sym.section_num))?;
                    check_symbol_in_section(sym, &obj.sections[(sym.section_num - 1) as usize], obj_name)?;
                    section_rva(kind, base + sym.value as usize)
                } else if let Some((dll, fname)) = sym.name.split_once('!') {
                    // Every import of an undefined symbol was given a slot above.
                    *import_iat_rva
                        .get(&(dll.to_ascii_lowercase(), fname.to_string()))
                        .ok_or_else(|| format!("{obj_name}: import symbol '{}' is not an undefined symbol", sym.name))?
                } else if let Some(&(kind, off, _)) = global_syms.get(&sym.name) {
                    section_rva(kind, off)
                } else {
                    return Err(format!("unresolved external symbol '{}'", sym.name));
                };

                match sec_kind {
                    // A thread-local's offset within the TLS template.
                    SecKind::Text if rel.reloc_type == IMAGE_REL_AMD64_SECREL => {
                        let tls_start = data_rva;
                        let tls_end = data_rva + tls_end_off as u32;
                        if !(tls_start..tls_end).contains(&target_rva) {
                            return Err(format!(
                                "{obj_name}: SECREL relocation to '{}', which is not thread-local",
                                sym.name
                            ));
                        }
                        let patch_off = sec_base + rel.offset as usize;
                        let existing = u32::from_le_bytes(merged_text[patch_off..patch_off + 4].try_into().unwrap());
                        let off = (target_rva - tls_start).wrapping_add(existing);
                        merged_text[patch_off..patch_off + 4].copy_from_slice(&off.to_le_bytes());
                    }
                    SecKind::Text => {
                        let patch_off = sec_base + rel.offset as usize;
                        let next_ip_rva = text_rva + (patch_off as u32) + 4;
                        let existing = i32::from_le_bytes(
                            merged_text[patch_off..patch_off + 4].try_into().unwrap(),
                        );
                        let disp = ((target_rva as i64 - next_ip_rva as i64) as i32).wrapping_add(existing);
                        merged_text[patch_off..patch_off + 4].copy_from_slice(&disp.to_le_bytes());
                    }
                    SecKind::Rdata | SecKind::Data | SecKind::Pdata => {
                        let buf: &mut [u8] = match sec_kind {
                            SecKind::Rdata => &mut rdata[user_rdata_off..],
                            SecKind::Pdata => &mut rdata[pdata_off..],
                            _ => &mut merged_data,
                        };
                        let patch_off = sec_base + rel.offset as usize;
                        if rel.reloc_type == IMAGE_REL_AMD64_ADDR32NB {
                            let field = buf
                                .get_mut(patch_off..patch_off + 4)
                                .ok_or_else(|| format!("ADDR32NB relocation out of range in {}", sec.name))?;
                            let addend = u32::from_le_bytes(field[..].try_into().unwrap());
                            field.copy_from_slice(&target_rva.wrapping_add(addend).to_le_bytes());
                            continue;
                        }
                        let field = buf
                            .get_mut(patch_off..patch_off + 8)
                            .ok_or_else(|| format!("ADDR64 relocation out of range in {}", sec.name))?;
                        let addend = u64::from_le_bytes(field[..].try_into().unwrap());
                        let va = (IMAGE_BASE + target_rva as u64).wrapping_add(addend);
                        field.copy_from_slice(&va.to_le_bytes());
                        absolute.push(section_rva(sec_kind, patch_off));
                    }
                }
            }
        }
    }

    // The TLS directory's four addresses move with the image too.
    if own_tls_dir {
        let va = |rva: u32| IMAGE_BASE + rva as u64;
        let index_rva = match global_syms.get("_tls_index") {
            Some(&(kind, off, _)) => section_rva(kind, off),
            None => 0,
        };
        let dir_rva = rdata_rva + tls_dir_off as u32;
        write_u64(&mut rdata, tls_dir_off, va(data_rva)); // StartAddressOfRawData
        write_u64(&mut rdata, tls_dir_off + 8, va(data_rva + tls_end_off as u32)); // EndAddressOfRawData
        write_u64(&mut rdata, tls_dir_off + 16, va(index_rva)); // AddressOfIndex
        write_u64(&mut rdata, tls_dir_off + 24, va(dir_rva + 40)); // AddressOfCallBacks (empty)
        absolute.extend((0..4).map(|k| dir_rva + 8 * k));
        write_u32(&mut rdata, tls_dir_off + 36, super::pe::tls_alignment_flag(tls_align));
    }

    // Windows finds a function's unwind entry by binary search, so the table is sorted by start.
    let pdata_size = merged_pdata.len() as u32 / 12 * 12;
    {
        let table = &mut rdata[pdata_off..pdata_off + pdata_size as usize];
        let mut entries: Vec<[u8; 12]> = table.chunks_exact(12).map(|c| c.try_into().unwrap()).collect();
        entries.sort_by_key(|e| u32::from_le_bytes(e[0..4].try_into().unwrap()));
        for (dst, e) in table.chunks_exact_mut(12).zip(&entries) {
            dst.copy_from_slice(e);
        }
    }

    // Emit PE32+ executable
    let text_raw_size = align_up(merged_text.len(), FILE_ALIGN as usize) as u32;
    let rdata_raw_size = align_up(rdata.len(), FILE_ALIGN as usize) as u32;
    let data_raw_size = align_up(merged_data.len(), FILE_ALIGN as usize) as u32;

    let text_raw_ptr = HEADERS_SIZE;
    let rdata_raw_ptr = text_raw_ptr + text_raw_size;
    let data_raw_ptr = rdata_raw_ptr + rdata_raw_size;
    // `.reloc`: where each absolute address is, a page at a time.
    absolute.sort_unstable();
    let reloc = super::pe::build_base_reloc_section(&absolute, data_rva);
    let reloc_rva = data_rva + align_up(data_vsize as usize, SECTION_ALIGN as usize) as u32;
    let reloc_vsize = reloc.len() as u32;
    let reloc_raw_size = align_up(reloc.len(), FILE_ALIGN as usize) as u32;
    let reloc_raw_ptr = data_raw_ptr + data_raw_size;
    let size_of_image = reloc_rva + align_up(reloc_vsize as usize, SECTION_ALIGN as usize) as u32;
    let entry_rva = text_rva + entry_offset as u32;

    let mut exe = vec![0u8; (reloc_raw_ptr + reloc_raw_size) as usize];
    exe[0..2].copy_from_slice(b"MZ");
    write_u32(&mut exe, 0x3C, 0x80);
    exe[0x80..0x84].copy_from_slice(b"PE\0\0");

    let coff_off = 0x84;
    write_u16(&mut exe, coff_off, IMAGE_FILE_MACHINE_AMD64);
    write_u16(&mut exe, coff_off + 2, 4);
    write_u16(&mut exe, coff_off + 16, 240);
    write_u16(&mut exe, coff_off + 18, 0x0022);

    let opt = coff_off + 20;
    write_u16(&mut exe, opt, 0x020B);
    exe[opt + 2] = 1;
    write_u32(&mut exe, opt + 4, text_raw_size);
    write_u32(&mut exe, opt + 8, rdata_raw_size + data_raw_size + reloc_raw_size);
    write_u32(&mut exe, opt + 16, entry_rva);
    write_u32(&mut exe, opt + 20, text_rva);
    write_u64(&mut exe, opt + 24, IMAGE_BASE);
    write_u32(&mut exe, opt + 32, SECTION_ALIGN);
    write_u32(&mut exe, opt + 36, FILE_ALIGN);
    write_u16(&mut exe, opt + 40, 6);
    write_u16(&mut exe, opt + 48, 6);
    write_u32(&mut exe, opt + 56, size_of_image);
    write_u32(&mut exe, opt + 60, HEADERS_SIZE);
    write_u16(&mut exe, opt + 68, if options.windowed { 2 } else { 3 }); // Subsystem: GUI or console
    // NX_COMPAT, TERMINAL_SERVER_AWARE, and DYNAMIC_BASE with HIGH_ENTROPY_VA: the image moves.
    write_u16(&mut exe, opt + 70, 0x8160);
    write_u64(&mut exe, opt + 72, options.stack_reserve);
    write_u64(&mut exe, opt + 80, 0x1_0000);
    write_u64(&mut exe, opt + 88, 0x10_0000);
    write_u64(&mut exe, opt + 96, 0x1000);
    write_u32(&mut exe, opt + 108, 16);

    let dd = opt + 112;
    if !dll_order.is_empty() {
        write_u32(&mut exe, dd + 8, idt_rva);
        write_u32(&mut exe, dd + 12, idt_size);
        write_u32(&mut exe, dd + 12 * 8, iat_rva);
        write_u32(&mut exe, dd + 12 * 8 + 4, iat_size);
    }
    // IMAGE_DIRECTORY_ENTRY_TLS: ours, or the one an input defines as `_tls_used`.
    if own_tls_dir {
        write_u32(&mut exe, dd + 9 * 8, rdata_rva + tls_dir_off as u32);
        write_u32(&mut exe, dd + 9 * 8 + 4, 40);
    } else if has_tls && let Some(&(kind, off, _)) = global_syms.get("_tls_used") {
        write_u32(&mut exe, dd + 9 * 8, section_rva(kind, off));
        write_u32(&mut exe, dd + 9 * 8 + 4, 40);
    }
    if pdata_size > 0 {
        // IMAGE_DIRECTORY_ENTRY_EXCEPTION
        write_u32(&mut exe, dd + 3 * 8, pdata_rva);
        write_u32(&mut exe, dd + 3 * 8 + 4, pdata_size);
    }
    // IMAGE_DIRECTORY_ENTRY_BASERELOC
    write_u32(&mut exe, dd + 5 * 8, reloc_rva);
    write_u32(&mut exe, dd + 5 * 8 + 4, reloc_vsize);

    let sec_off = opt + 240;
    write_sec(&mut exe, sec_off, b".text\0\0\0", text_vsize, text_rva, text_raw_size, text_raw_ptr, 0x6000_0020);
    write_sec(&mut exe, sec_off + 40, b".rdata\0\0", rdata_vsize, rdata_rva, rdata_raw_size, rdata_raw_ptr, 0x4000_0040);
    write_sec(&mut exe, sec_off + 80, b".data\0\0\0", data_vsize, data_rva, data_raw_size, data_raw_ptr, 0xC000_0040);

    exe[text_raw_ptr as usize..text_raw_ptr as usize + merged_text.len()].copy_from_slice(&merged_text);
    exe[rdata_raw_ptr as usize..rdata_raw_ptr as usize + rdata.len()].copy_from_slice(&rdata);
    // Read-only, and given back once Windows has applied it (DISCARDABLE).
    write_sec(&mut exe, sec_off + 120, b".reloc\0\0", reloc_vsize, reloc_rva, reloc_raw_size, reloc_raw_ptr, 0x4200_0040);
    exe[data_raw_ptr as usize..data_raw_ptr as usize + merged_data.len()].copy_from_slice(&merged_data);
    exe[reloc_raw_ptr as usize..reloc_raw_ptr as usize + reloc.len()].copy_from_slice(&reloc);

    Ok(exe)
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
fn write_sec(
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
    write_u32(buf, off + 36, chars);
}
