//! What a program or a DLL is written from, whichever linker laid it out: the tables Windows reads
//! (`import_tables`, `export_table`, `debug_directory`) and the file itself (`write`).

use crate::types::align_up;

pub(super) const IMAGE_BASE: u64 = 0x0000_0001_4000_0000;
pub(super) const SECTION_ALIGN: u32 = 0x1000;
const FILE_ALIGN: u32 = 0x0200;
const HEADERS_SIZE: u32 = 0x0400;
/// Where the code starts, in every image.
pub(super) const TEXT_RVA: u32 = 0x1000;
/// Where the headers of the sections are in the file: after the DOS header, the signature, the COFF
/// header and the optional one.
const SECTION_HEADERS: usize = 0x80 + 4 + 20 + 240;

/// Where the next section starts after `size` bytes at `rva`.
pub(super) fn after(rva: u32, size: usize) -> u32 {
    rva + align_up(size, SECTION_ALIGN as usize) as u32
}

/// The functions imported from each DLL, in the order the program first names them. Windows does not
/// tell two DLLs' names apart by their case.
#[derive(Debug, Default)]
pub(super) struct Imports(pub Vec<(String, Vec<String>)>);

impl Imports {
    /// The number of `dll` and of `name` among its functions, added where they are not there yet.
    pub fn add(&mut self, dll: &str, name: &str) -> (usize, usize) {
        let d = self.0.iter().position(|(d, _)| d.eq_ignore_ascii_case(dll)).unwrap_or_else(|| {
            self.0.push((dll.to_string(), Vec::new()));
            self.0.len() - 1
        });
        let names = &mut self.0[d].1;
        let f = names.iter().position(|f| f == name).unwrap_or_else(|| {
            names.push(name.to_string());
            names.len() - 1
        });
        (d, f)
    }

    /// Windows sets up a module's thread-locals while it processes the module's imports: one with
    /// thread-locals and no imports never gets its TLS slot. Such a module imports one function it
    /// does not call.
    pub fn for_thread_locals(&mut self) {
        if self.0.is_empty() {
            self.add("kernel32.dll", "GetCurrentThreadId");
        }
    }
}

/// Where the tables of what is imported are.
pub(super) struct ImportTables {
    /// The import directory and the address table, each as its place and size.
    directory: (u32, u32),
    addresses: (u32, u32),
    /// Where each function's address will be, by its DLL's number and its own.
    pub slots: Vec<Vec<u32>>,
}

/// Lay out at the start of `rdata`, which is at `rva`, the address table, the import directory, the
/// lookup table, the functions' names and the DLLs'.
pub(super) fn import_tables(rdata: &mut Vec<u8>, rva: u32, imports: &Imports) -> ImportTables {
    let mut slots = Vec::with_capacity(imports.0.len());
    let mut iat_offsets = Vec::with_capacity(imports.0.len());
    for (_, names) in &imports.0 {
        iat_offsets.push(rdata.len());
        slots.push((0..names.len()).map(|f| rva + (rdata.len() + 8 * f) as u32).collect());
        rdata.resize(rdata.len() + 8 * (names.len() + 1), 0); // a 0 ends it
    }
    let addresses = (rva, rdata.len() as u32);
    pad(rdata, 4);
    let directory_at = rdata.len();
    let directory = (rva + directory_at as u32, 20 * (imports.0.len() as u32 + 1));
    rdata.resize(directory_at + directory.1 as usize, 0);
    pad(rdata, 8);
    let mut ilt_offsets = Vec::with_capacity(imports.0.len());
    for (_, names) in &imports.0 {
        ilt_offsets.push(rdata.len());
        rdata.resize(rdata.len() + 8 * (names.len() + 1), 0);
    }
    for (d, (_, names)) in imports.0.iter().enumerate() {
        for (f, name) in names.iter().enumerate() {
            pad(rdata, 2);
            let at = (rva + rdata.len() as u32) as u64;
            rdata.extend_from_slice(&0u16.to_le_bytes()); // the hint
            rdata.extend_from_slice(name.as_bytes());
            rdata.push(0);
            write_u64(rdata, iat_offsets[d] + f * 8, at);
            write_u64(rdata, ilt_offsets[d] + f * 8, at);
        }
    }
    for (d, (dll, _)) in imports.0.iter().enumerate() {
        let name_rva = rva + rdata.len() as u32;
        rdata.extend_from_slice(dll.as_bytes());
        rdata.push(0);
        let entry = directory_at + d * 20;
        write_u32(rdata, entry, rva + ilt_offsets[d] as u32);
        write_u32(rdata, entry + 12, name_rva);
        write_u32(rdata, entry + 16, rva + iat_offsets[d] as u32);
    }
    ImportTables { directory, addresses, slots }
}

/// Add to `rdata`, which is at `rva`, the table of what the DLL `dll_name` exports: each function's
/// name and where it is. The table's place and size.
pub(super) fn export_table(rdata: &mut Vec<u8>, rva: u32, dll_name: &str, exports: &[(String, u32)]) -> (u32, u32) {
    pad(rdata, 4);
    let mut sorted: Vec<&(String, u32)> = exports.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let count = sorted.len() as u32;
    let start = rdata.len();
    rdata.resize(start + 40, 0); // IMAGE_EXPORT_DIRECTORY
    let functions = rva + rdata.len() as u32;
    for (_, at) in &sorted {
        rdata.extend_from_slice(&at.to_le_bytes());
    }
    let names_at = rdata.len();
    rdata.resize(names_at + count as usize * 4, 0);
    let ordinals = rva + rdata.len() as u32;
    for i in 0..count {
        rdata.extend_from_slice(&(i as u16).to_le_bytes());
    }
    let dll_name_rva = rva + rdata.len() as u32;
    rdata.extend_from_slice(if dll_name.is_empty() { "strata.dll" } else { dll_name }.as_bytes());
    rdata.push(0);
    for (i, (name, _)) in sorted.iter().enumerate() {
        let at = rva + rdata.len() as u32;
        rdata.extend_from_slice(name.as_bytes());
        rdata.push(0);
        write_u32(rdata, names_at + i * 4, at);
    }
    write_u32(rdata, start + 12, dll_name_rva);
    write_u32(rdata, start + 16, 1); // OrdinalBase
    write_u32(rdata, start + 20, count); // NumberOfFunctions
    write_u32(rdata, start + 24, count); // NumberOfNames
    write_u32(rdata, start + 28, functions);
    write_u32(rdata, start + 32, rva + names_at as u32);
    write_u32(rdata, start + 36, ordinals);
    (rva + start as u32, (rdata.len() - start) as u32)
}

/// The directory that names a program's `.pdb`.
pub(super) struct DebugDirectory {
    place: (u32, u32),
    /// Where in `.rdata` the name is, and where the directory says where in the file that is.
    name_at: u32,
    pointer_at: usize,
}

/// Add to `rdata`, which is at `rva`, what tells a debugger that `pdb` is this program's, by `guid`.
pub(super) fn debug_directory(rdata: &mut Vec<u8>, rva: u32, pdb: &str, guid: &[u8; 16]) -> DebugDirectory {
    pad(rdata, 4);
    let name_at = rdata.len();
    rdata.extend_from_slice(b"RSDS");
    rdata.extend_from_slice(guid);
    rdata.extend_from_slice(&1u32.to_le_bytes()); // Age
    rdata.extend_from_slice(pdb.as_bytes());
    rdata.push(0);
    let size = (rdata.len() - name_at) as u32;
    pad(rdata, 4);
    let at = rdata.len();
    rdata.resize(at + 28, 0); // IMAGE_DEBUG_DIRECTORY
    write_u32(rdata, at + 12, 2); // IMAGE_DEBUG_TYPE_CODEVIEW
    write_u32(rdata, at + 16, size);
    write_u32(rdata, at + 20, rva + name_at as u32);
    DebugDirectory { place: (rva + at as u32, 28), name_at: name_at as u32, pointer_at: at + 24 }
}

/// Fill in the TLS directory at `at` in `rdata`, which is at `rva`, with room for the empty list of
/// callbacks after it: `template` is from where to where the thread-locals' template is, and `index`
/// where Windows writes the module's number. Its four addresses go among `absolute`.
pub(super) fn tls_directory(rdata: &mut [u8], rva: u32, at: usize, template: (u32, u32), index: u32, align: usize, absolute: &mut Vec<u32>) {
    let dir = rva + at as u32;
    for (k, to) in [template.0, template.1, index, dir + 40].into_iter().enumerate() {
        write_u64(rdata, at + 8 * k, IMAGE_BASE + to as u64);
        absolute.push(dir + 8 * k as u32);
    }
    // `IMAGE_SCN_ALIGN_*` for the template, as Characteristics records it.
    let log2 = align.max(1).trailing_zeros().min(13);
    write_u32(rdata, at + 36, (log2 + 1) << 20);
}

/// The base relocations: where each absolute address is, a page at a time, for Windows to add to it how
/// far it moved the image. `page` is one named where there are none.
pub(super) fn base_relocations(absolute: &[u32], page: u32) -> Vec<u8> {
    if absolute.is_empty() {
        let mut out = vec![0u8; 12];
        write_u32(&mut out, 0, page);
        write_u32(&mut out, 4, 12);
        return out;
    }
    let mut sorted = absolute.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = Vec::new();
    for page in sorted.chunk_by(|a, b| a & !0xFFF == b & !0xFFF) {
        let mut entries: Vec<u16> = page.iter().map(|rva| 0xA000 | (rva & 0xFFF) as u16).collect(); // IMAGE_REL_BASED_DIR64
        if !entries.len().is_multiple_of(2) {
            entries.push(0); // IMAGE_REL_BASED_ABSOLUTE, for alignment
        }
        out.extend_from_slice(&(page[0] & !0xFFF).to_le_bytes());
        out.extend_from_slice(&(8 + entries.len() as u32 * 2).to_le_bytes());
        for e in entries {
            out.extend_from_slice(&e.to_le_bytes());
        }
    }
    out
}

/// An image laid out, to be written to a file.
pub(super) struct Image<'a> {
    pub is_dll: bool,
    pub subsystem: super::Subsystem,
    pub stack_reserve: u64,
    pub entry_rva: u32,
    pub text: &'a [u8],
    pub rdata: &'a mut [u8],
    pub rdata_rva: u32,
    /// What the file holds of `.data`: the zeros it ends with Windows fills in.
    pub data: &'a [u8],
    pub data_rva: u32,
    pub data_size: u32,
    pub shown: Option<&'a super::shown::Shown>,
    pub absolute: &'a [u32],
    pub imports: Option<&'a ImportTables>,
    pub exports: Option<(u32, u32)>,
    pub unwind: Option<(u32, u32)>,
    pub debug: Option<&'a DebugDirectory>,
    /// The TLS directory's place.
    pub tls: Option<u32>,
    pub load_config: Option<(u32, u32)>,
}

/// The file, and the headers of its sections, which a `.pdb` maps addresses by.
pub(super) fn write(image: Image) -> (Vec<u8>, Vec<u8>) {
    let rsrc_rva = after(image.data_rva, image.data_size as usize);
    let rsrc = super::shown::section(image.shown, image.is_dll, rsrc_rva).unwrap_or_default();
    let reloc_rva = after(rsrc_rva, rsrc.len());
    let reloc = base_relocations(image.absolute, image.data_rva);

    let in_file = |size: usize| align_up(size, FILE_ALIGN as usize) as u32;
    let (text_raw, rdata_raw, data_raw, rsrc_raw, reloc_raw) =
        (in_file(image.text.len()), in_file(image.rdata.len()), in_file(image.data.len()), in_file(rsrc.len()), in_file(reloc.len()));
    let text_at = HEADERS_SIZE;
    let rdata_at = text_at + text_raw;
    let data_at = rdata_at + rdata_raw;
    let rsrc_at = data_at + data_raw;
    let reloc_at = rsrc_at + rsrc_raw;
    if let Some(debug) = image.debug {
        write_u32(image.rdata, debug.pointer_at, rdata_at + debug.name_at);
    }

    let mut exe = vec![0u8; (reloc_at + reloc_raw) as usize];
    exe[0..2].copy_from_slice(b"MZ");
    write_u32(&mut exe, 0x3C, 0x80); // e_lfanew
    exe[0x80..0x84].copy_from_slice(b"PE\0\0");
    let coff = 0x84;
    let sections: u16 = if rsrc.is_empty() { 4 } else { 5 };
    write_u16(&mut exe, coff, 0x8664); // Machine: AMD64
    write_u16(&mut exe, coff + 2, sections);
    write_u16(&mut exe, coff + 16, 240); // SizeOfOptionalHeader
    write_u16(&mut exe, coff + 18, if image.is_dll { 0x2022 } else { 0x0022 }); // EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE [| DLL]

    let opt = coff + 20;
    write_u16(&mut exe, opt, 0x020B); // PE32+
    exe[opt + 2] = 1; // MajorLinkerVersion
    write_u32(&mut exe, opt + 4, text_raw); // SizeOfCode
    write_u32(&mut exe, opt + 8, rdata_raw + data_raw + rsrc_raw + reloc_raw); // SizeOfInitializedData
    write_u32(&mut exe, opt + 16, image.entry_rva); // AddressOfEntryPoint
    write_u32(&mut exe, opt + 20, TEXT_RVA); // BaseOfCode
    write_u64(&mut exe, opt + 24, IMAGE_BASE);
    write_u32(&mut exe, opt + 32, SECTION_ALIGN);
    write_u32(&mut exe, opt + 36, FILE_ALIGN);
    write_u16(&mut exe, opt + 40, 6); // MajorOperatingSystemVersion
    write_u16(&mut exe, opt + 48, 6); // MajorSubsystemVersion
    write_u32(&mut exe, opt + 56, after(reloc_rva, reloc.len())); // SizeOfImage
    write_u32(&mut exe, opt + 60, HEADERS_SIZE);
    write_u16(&mut exe, opt + 68, image.subsystem as u16);
    // HIGH_ENTROPY_VA (0x0020) | DYNAMIC_BASE (0x0040) | NX_COMPAT (0x0100) | TERMINAL_SERVER_AWARE (0x8000)
    write_u16(&mut exe, opt + 70, 0x8160);
    write_u64(&mut exe, opt + 72, image.stack_reserve);
    write_u64(&mut exe, opt + 80, 0x1_0000); // SizeOfStackCommit
    write_u64(&mut exe, opt + 88, 0x10_0000); // SizeOfHeapReserve
    write_u64(&mut exe, opt + 96, 0x1000); // SizeOfHeapCommit
    write_u32(&mut exe, opt + 108, 16); // NumberOfRvaAndSizes

    let imports = image.imports.filter(|i| !i.slots.is_empty());
    let directories = [
        (0, image.exports),
        (1, imports.map(|i| i.directory)),
        (2, (!rsrc.is_empty()).then_some((rsrc_rva, rsrc.len() as u32))),
        (3, image.unwind),
        (5, Some((reloc_rva, reloc.len() as u32))),
        (6, image.debug.map(|d| d.place)),
        (9, image.tls.map(|at| (at, 40))),
        (10, image.load_config),
        (12, imports.map(|i| i.addresses)),
    ];
    for (n, place) in directories {
        if let Some((rva, size)) = place {
            write_u32(&mut exe, opt + 112 + n * 8, rva);
            write_u32(&mut exe, opt + 112 + n * 8 + 4, size);
        }
    }

    // Each section: its name, size and place in memory, size and place in the file, and what it is.
    let mut headers = vec![
        (b".text\0\0\0", image.text.len() as u32, TEXT_RVA, text_raw, text_at, 0x6000_0020u32), // CNT_CODE | MEM_EXECUTE | MEM_READ
        (b".rdata\0\0", image.rdata.len() as u32, image.rdata_rva, rdata_raw, rdata_at, 0x4000_0040), // CNT_INITIALIZED_DATA | MEM_READ
        (b".data\0\0\0", image.data_size, image.data_rva, data_raw, data_at, 0xC000_0040), // and MEM_WRITE
    ];
    if !rsrc.is_empty() {
        headers.push((b".rsrc\0\0\0", rsrc.len() as u32, rsrc_rva, rsrc_raw, rsrc_at, 0x4000_0040));
    }
    // Given back once Windows has applied it (MEM_DISCARDABLE).
    headers.push((b".reloc\0\0", reloc.len() as u32, reloc_rva, reloc_raw, reloc_at, 0x4200_0040));
    for (i, (name, size, rva, raw, at, flags)) in headers.into_iter().enumerate() {
        let off = SECTION_HEADERS + i * 40;
        exe[off..off + 8].copy_from_slice(name);
        for (k, v) in [size, rva, raw, at].into_iter().enumerate() {
            write_u32(&mut exe, off + 8 + 4 * k, v);
        }
        write_u32(&mut exe, off + 36, flags);
    }
    for (at, bytes) in [(text_at, image.text), (rdata_at, &*image.rdata), (data_at, image.data), (rsrc_at, &rsrc), (reloc_at, &reloc)] {
        exe[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
    }
    let headers = exe[SECTION_HEADERS..SECTION_HEADERS + sections as usize * 40].to_vec();
    (exe, headers)
}

/// Zeros up to a multiple of `to`.
pub(super) fn pad(bytes: &mut Vec<u8>, to: usize) {
    bytes.resize(bytes.len().next_multiple_of(to.max(1)), 0);
}

pub(super) fn write_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
}

pub(super) fn write_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

pub(super) fn write_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
}
