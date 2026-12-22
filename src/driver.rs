//! The driver: one description of a compile, and the one function that carries it out.
//!
//! Every way of building a program is a [`BuildRequest`]. The command line fills one in from its
//! arguments and a project fills one in from its manifest; both then call [`build`]. The
//! `compile_*` and `check_*` functions at the top of the crate are fixed settings of a request.

use std::path::{Path, PathBuf};

use crate::ast::ItemKind;
use crate::codegen::{CompiledObject, codegen_dll, codegen_program};
use crate::diag::{Diagnostic, Span};
use crate::ir::{IrLowerer, IrProgram};
use crate::linker::{LinkOptions, LinkReport, Subsystem, emit_coff_obj, link_pe64_with_options};
use crate::locate::Libraries;
use crate::module::{Inputs, ModuleLoader, ProgramModules, content_hash};
use crate::opt;
use crate::sema::Sema;
use crate::typed_ast::TypedProgram;

/// What a build produces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Product {
    /// A console program.
    Program,
    /// A windowed program: no console is opened for it.
    Windowed,
    /// A dynamic library. `file_name` is the name it is loaded by, such as `shapes.dll`.
    Library { file_name: String },
    /// A COFF object file, for another linker.
    Object,
    /// A console program that runs the entry file's tests.
    Tests,
    /// Nothing: the program is only checked. With `needs_main` false the entry may be a kit
    /// module, which has no `main`.
    Check { needs_main: bool },
}

/// A pass over a program's IR that a tool built on the compiler gives a build: it runs once the
/// program is lowered, before it is optimized and before code is made for it, and may change the
/// IR as it likes. `name` stands for it in the build's key, so a build with a pass is never taken
/// for one without.
#[derive(Clone)]
pub struct ExtraPass {
    pub name: String,
    pub run: std::sync::Arc<dyn Fn(&mut IrProgram) + Send + Sync>,
}

impl std::fmt::Debug for ExtraPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExtraPass({})", self.name)
    }
}

impl PartialEq for ExtraPass {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && std::sync::Arc::ptr_eq(&self.run, &other.run)
    }
}

impl Eq for ExtraPass {}

/// One description of a compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    /// The source file the program starts from.
    pub entry: PathBuf,
    /// The entry file's text, held in memory: when given, `entry` is not read (it need not
    /// exist) and only names the source, in diagnostics and as the folder an import with no
    /// `std.` or `kit.` prefix is looked for in. Generated programs are built this way without
    /// writing them to disk.
    pub source: Option<String>,
    pub product: Product,
    /// Run-time checks: a null pointer, an index out of bounds, an integer overflow.
    pub checks: bool,
    /// Keep which source line each piece of code came from without the checks, to show beside an
    /// optimized build's code. The code is the same either way; `checks` keeps them too.
    pub lines: bool,
    /// The name of the debug information file to record in the output, if any is wanted.
    pub debug_info: Option<String>,
    /// Where library code comes from. `None` is this toolchain's own libraries.
    pub libraries: Option<Libraries>,
    /// The folder an import with no `std.` or `kit.` prefix is looked for in, after the
    /// importing file's own. `None` is the entry file's folder. A project names its program's
    /// folder here, so that a build starting from any of its files resolves an import as the
    /// program does.
    pub root: Option<PathBuf>,
    /// The stack, in bytes, a program's threads get. `None` is the default,
    /// `crate::linker::DEFAULT_STACK_BYTES`. Only a program has one: a library or an object
    /// file runs on the threads of the program that uses it.
    pub stack: Option<u64>,
    /// A pass over the IR before code generation ([`ExtraPass`]), for a tool built on the compiler.
    pub extra_pass: Option<ExtraPass>,
    /// More source files to load and check with the entry file, each read once whatever
    /// imports it: a kit's modules, which have no one file they all start from.
    pub also: Vec<PathBuf>,
}

impl BuildRequest {
    /// A request with no checks and no debug information, using this toolchain's libraries.
    pub fn new(entry: impl Into<PathBuf>, product: Product) -> Self {
        Self {
            entry: entry.into(),
            source: None,
            product,
            checks: false,
            lines: false,
            debug_info: None,
            libraries: None,
            root: None,
            stack: None,
            extra_pass: None,
            also: Vec::new(),
        }
    }

    /// The folder imports are looked for in after the importing file's own; see `root`.
    fn import_root(&self) -> PathBuf {
        match &self.root {
            Some(root) => root.clone(),
            None => self.entry.parent().map(|dir| dir.to_path_buf()).unwrap_or_else(|| PathBuf::from(".")),
        }
    }
}

impl BuildRequest {
    /// One value standing for this request as this compiler would carry it out. Two builds with
    /// the same key that read the same inputs make the same output; an up-to-date check starts
    /// from it, and so would a cache.
    pub fn key(&self) -> u64 {
        let libraries = self.libraries.clone().or_else(Libraries::find);
        let identity = |path: &std::path::Path| {
            crate::locate::identity(path).unwrap_or_else(|_| path.to_path_buf()).display().to_string()
        };
        let (std_dir, kit_dir, kits) = match &libraries {
            Some(libs) => {
                let kits: Vec<String> = libs.kits.iter().map(|(name, dir)| format!("{name}={}", identity(dir))).collect();
                (identity(&libs.std), identity(&libs.kit), kits.join(";"))
            }
            None => (String::new(), String::new(), String::new()),
        };
        let also: Vec<String> = self.also.iter().map(|path| identity(path)).collect();
        let text = format!(
            "{}\n{}\n{:?}\n{} {}\n{:?}\n{std_dir}\n{kit_dir}\n{kits}\n{}\n{:?}\n{:?}\n{}",
            compiler_identity(),
            identity(&self.entry),
            self.product,
            self.checks,
            self.lines,
            self.debug_info,
            identity(&self.import_root()),
            self.stack,
            self.extra_pass.as_ref().map(|p| &p.name),
            also.join(";")
        );
        content_hash(text.as_bytes())
    }
}

/// What tells this compiler from another build of it: its version, and the size and time of
/// its program file. The version alone is not enough, since it does not change from one day's
/// work on the compiler to the next.
pub fn compiler_identity() -> String {
    let file = std::env::current_exe().ok().and_then(|exe| std::fs::metadata(exe).ok());
    let (size, time) = match file {
        Some(file) => {
            let time = file.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            (file.len(), time.map(|t| t.as_nanos()).unwrap_or(0))
        }
        None => (0, 0),
    };
    format!("strata {} {size} {time}", env!("CARGO_PKG_VERSION"))
}

/// What a build made.
// One per build: boxing the linked output would save nothing worth having.
#[allow(clippy::large_enum_variant)]
pub enum Output {
    /// Nothing was asked for ([`Product::Check`]).
    Nothing,
    /// A program or a library, linked and ready to write to a file.
    Linked { obj: CompiledObject, link: LinkReport },
    /// The bytes of an object file.
    Object(Vec<u8>),
}

/// The result of a build that succeeded.
pub struct BuildResult {
    pub ir: IrProgram,
    pub output: Output,
    pub warnings: Vec<Diagnostic>,
    /// A test program's tests, numbered as the program runs them; empty for anything else.
    pub tests: Vec<TestInfo>,
    /// Everything the program was loaded from. Together with the request and the compiler, this
    /// decides the output: if none of the three has changed, building again gives the same bytes.
    pub inputs: Inputs,
}

/// One test of a test program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestInfo {
    pub name: String,
    /// It must run in a process of its own: it expects the program to stop, or it reaches a
    /// module-level `var` of the program, which a test before it in a shared process could have
    /// changed.
    pub isolated: bool,
    /// The text it expects the program to stop with (`expects panic("text")`).
    pub expects: Option<String>,
}

/// Which of a test program's tests must run alone: those that reach, through any chain of direct
/// calls, the address of a module-level `var` the program declares. State `std` keeps for itself
/// (each thread's scratch, the heap's) does not count, unless it is the file tested (`tested`, the
/// module of the rest of the test entry's file). A call through a pointer or an interface is not
/// followed: what it reaches is not known here.
fn test_list(ir: &IrProgram, typed: &TypedProgram, std_dir: Option<&Path>, tested: Option<usize>) -> Vec<TestInfo> {
    use crate::ir::Instr;
    let in_std = |module: usize| -> bool {
        let (Some(std_dir), Some(file)) = (std_dir, typed.module_files.get(module)) else { return false };
        Path::new(file).starts_with(std_dir)
    };
    // The program's own mutable globals, named `m{module}_{name}`.
    let shared: crate::quick::HashSet<usize> = ir
        .globals
        .iter()
        .filter(|g| !g.read_only)
        .filter(|g| {
            let module = g.name.strip_prefix('m').and_then(|rest| rest.split('_').next()).and_then(|n| n.parse::<usize>().ok());
            module.is_some_and(|m| !in_std(m) || Some(m) == tested)
        })
        .map(|g| g.id)
        .collect();
    // The call graph, read backwards: who calls each function. A call through a function value
    // or an interface's method table may reach any function whose address the program takes,
    // so those are called by a node of their own, `indirect`, which every such call reaches.
    // What runs only on the way to `ExitProcess`, or to `std.trace.stop` that ends with it (a
    // failed assert explaining itself), cannot leave anything behind for the next test, so it is
    // not counted.
    let exit_process: crate::quick::HashSet<usize> = ir.externs.iter().filter(|e| e.name == "ExitProcess").map(|e| e.id).collect();
    let stops = Stops { externs: exit_process, functions: ir.trace_stop.iter().chain(&ir.stops).copied().collect() };
    let count = ir.functions.len();
    let indirect = count;
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); count + 1];
    let mut reaches = vec![false; count + 1];
    let mut address_taken = vec![false; count];
    for global in &ir.globals {
        for &(_, f) in &global.init_fns {
            if f < count {
                address_taken[f] = true;
            }
        }
    }
    for f in &ir.functions {
        if f.id >= count {
            continue;
        }
        // The test program's `main` hands the functions that call each test to the runner, which
        // no test calls: those addresses do not count.
        let entry = f.name == "__strata_test_main";
        let ends = ends_the_program(f, &stops);
        for (block, _) in f.blocks.iter().zip(&ends).filter(|(_, ends)| !**ends) {
            for instr in &block.instrs {
                match instr {
                    Instr::Call { fn_id, .. } if *fn_id < count => callers[*fn_id].push(f.id),
                    Instr::CallIndirect { .. } => callers[indirect].push(f.id),
                    Instr::FnAddr { fn_id, .. } if *fn_id < count && !entry => address_taken[*fn_id] = true,
                    Instr::GlobalAddr { global_id, .. } if shared.contains(global_id) => reaches[f.id] = true,
                    _ => {}
                }
            }
        }
    }
    for (f, taken) in address_taken.iter().enumerate() {
        if *taken {
            callers[f].push(indirect);
        }
    }
    // Every function that reaches one touching such a global, found in one pass back from them.
    let mut stack: Vec<usize> = (0..=count).filter(|&f| reaches[f]).collect();
    while let Some(f) = stack.pop() {
        for &caller in &callers[f] {
            if !reaches[caller] {
                reaches[caller] = true;
                stack.push(caller);
            }
        }
    }
    typed
        .tests
        .iter()
        .map(|t| TestInfo {
            name: source_text(&t.name),
            isolated: t.expects.is_some() || reaches.get(t.fn_id).copied().unwrap_or(false),
            expects: t.expects.as_deref().map(source_text),
        })
        .collect()
}

/// A string from the source as text: the lexer keeps one `char` a byte, which as UTF-8 is the
/// text written.
fn source_text(s: &str) -> String {
    let bytes: Vec<u8> = s.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The calls that end the process: `ExitProcess` (any of `externs`), `std.trace.stop`, and the
/// functions the compiler makes for a `panic`.
struct Stops {
    externs: crate::quick::HashSet<usize>,
    functions: crate::quick::HashSet<crate::types::FnId>,
}

/// For each block of `f`, whether every way on from its start makes one of `stops`' calls before
/// the function returns. Found as the least fixed point, so a loop that never reaches the call
/// is not counted.
fn ends_the_program(f: &crate::ir::IrFn, stops: &Stops) -> Vec<bool> {
    use crate::ir::{Instr, Terminator};
    let place: crate::quick::HashMap<usize, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut ends: Vec<bool> = f
        .blocks
        .iter()
        .map(|b| {
            b.instrs.iter().any(|i| match i {
                Instr::CallExtern { extern_id, .. } => stops.externs.contains(extern_id),
                Instr::Call { fn_id, .. } => stops.functions.contains(fn_id),
                _ => false,
            })
        })
        .collect();
    if !ends.contains(&true) {
        return ends;
    }
    loop {
        let mut changed = false;
        for (i, block) in f.blocks.iter().enumerate() {
            if ends[i] {
                continue;
            }
            let next: Vec<usize> = match &block.term {
                Terminator::Jump(to) => vec![*to],
                Terminator::Branch { then_bb, else_bb, .. } => vec![*then_bb, *else_bb],
                Terminator::Switch { targets, default, .. } => targets.iter().copied().chain([*default]).collect(),
                Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => Vec::new(),
            };
            if !next.is_empty() && next.iter().all(|to| place.get(to).is_some_and(|&j| ends[j])) {
                ends[i] = true;
                changed = true;
            }
        }
        if !changed {
            return ends;
        }
    }
}

/// Fill `std.trace`'s table of lines, in a `--debug` program, from where each statement's code
/// starts: its header is `stop`'s address (filled in when linking) and its place in the code,
/// the number of entries and of files; then each entry, a place in the code, the file and line
/// from there on (line 0 where a function's code ends) and, for inlined code, the file and line
/// of the call it was inlined at (else 0); then each file's name, as where it is in the table
/// and its length, and the names' bytes. All words are 8 bytes; a file and line is one word,
/// the file above the line.
fn fill_line_table(obj: &mut CompiledObject, ir: &IrProgram) {
    let Some(stop) = ir.trace_stop else { return };
    // Functions no call reaches are gone by now, so the list is searched by number.
    let Some(stop_fn) = ir.functions.iter().find(|f| f.id == stop) else { return };
    let Some(stop_sym) = obj.fn_symbols.iter().find(|s| s.name == stop_fn.name) else { return };
    let stop_offset = stop_sym.offset;
    let Some(table) = ir.globals.iter().find(|g| g.name.ends_with("_strata_line_table")) else { return };
    let place = |file: u32, line: u32| ((file as u64) << 32) | line as u64;
    let mut entries: Vec<(u64, u64, u64)> = Vec::new();
    for sym in &obj.fn_symbols {
        if sym.lines.is_empty() {
            continue;
        }
        for mark in &sym.lines {
            let called = mark.called_from.map_or(0, |(file, line)| place(file, line));
            entries.push(((sym.offset + mark.offset as usize) as u64, place(mark.file, mark.line), called));
        }
        entries.push(((sym.offset + sym.size) as u64, 0, 0));
    }
    // Where one function ends and the next begins, its end comes first, so that the address
    // maps to the next one's first statement.
    entries.sort_by_key(|e| (e.0, e.1 != 0));
    // A file is named as the program's messages name it: its last part.
    let names: Vec<&str> = obj.files.iter().map(|f| f.rsplit(['/', '\\']).next().unwrap_or("")).collect();
    let mut words: Vec<u64> = vec![0, stop_offset as u64, entries.len() as u64, names.len() as u64];
    for (at, here, called) in &entries {
        words.push(*at);
        words.push(*here);
        words.push(*called);
    }
    let mut text = Vec::new();
    let names_at = (words.len() + names.len() * 2) * 8;
    let mut placed = Vec::new();
    for name in &names {
        placed.push(((names_at + text.len()) as u64, name.len() as u64));
        text.extend_from_slice(name.as_bytes());
    }
    for (at, len) in placed {
        words.push(at);
        words.push(len);
    }
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend_from_slice(&text);
    while !bytes.len().is_multiple_of(8) {
        bytes.push(0);
    }
    let id = table.id;
    if let Some(g) = obj.globals.iter_mut().find(|g| g.id == id) {
        g.size = bytes.len();
        g.init_bytes = bytes;
    }
    obj.fn_words.push((id, 0, stop_offset));
}

impl BuildResult {
    /// The bytes to write to the output file, if the build made any.
    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.output {
            Output::Nothing => None,
            Output::Linked { link, .. } => Some(&link.exe_bytes),
            Output::Object(bytes) => Some(bytes),
        }
    }
}

/// Carry out a build.
pub fn build(request: &BuildRequest) -> Result<BuildResult, Diagnostic> {
    let _processor = crate::share::one_build();
    // Whoever calls, the compiler gets the stack its recursion needs (see `stack`).
    crate::stack::with_room(|| build_here(request))
}

/// The program `request` describes as the type checker leaves it, before anything is lowered:
/// for a tool built on the compiler that works from the checked program rather than from its IR.
/// Loaded and checked exactly as [`build`] does it.
pub fn check_program(request: &BuildRequest) -> Result<TypedProgram, Diagnostic> {
    crate::stack::with_room(|| front(request, false).map(|f| f.typed))
}

/// What [`build`] has once the program is loaded and checked.
struct Front {
    typed: TypedProgram,
    inputs: Inputs,
    /// In a test build, the module of the rest of the tested file (REFERENCE.md §11).
    tested: Option<crate::module::ModuleId>,
    std_dir: Option<PathBuf>,
    object_externs: Vec<(String, String, Span, &'static str)>,
    groups: Vec<Vec<String>>,
}

/// `used_only` leaves the fixed values to be worked out as the program's code asks for them; a check
/// and a test build have them all in any case.
fn front(request: &BuildRequest, used_only: bool) -> Result<Front, Diagnostic> {
    let libraries = request.libraries.clone().or_else(Libraries::find);
    let std_dir = libraries.as_ref().and_then(|libs| crate::locate::identity(&libs.std).ok());
    let mut loader = ModuleLoader::with_libraries(&request.entry, libraries).with_root(request.import_root()).with_more(request.also.clone());
    if matches!(request.product, Product::Tests) {
        loader = loader.with_test_runner();
    }
    // A `--debug` program stops through `std.trace`, which writes the stack.
    if request.checks && matches!(request.product, Product::Program | Product::Windowed | Product::Tests) {
        loader = loader.with_trace();
    }
    let mut modules = match &request.source {
        // The text stands in for the file: the loader takes a buffer for a path in place of
        // reading it, as it does for an editor's unsaved file.
        Some(text) => {
            let buffers = crate::quick::HashMap::from_iter([(request.entry.clone(), text.as_str())]);
            loader.with_buffers(buffers).load_entry(&request.entry, None)?
        }
        None => loader.load_program(&request.entry)?,
    };
    let inputs = std::mem::take(&mut modules.inputs);
    // In a test build, the module of the rest of the tested file (REFERENCE.md §11).
    let tested = modules.modules[modules.entry_id].tests_of;
    // Only a build that is linked here needs them; an object file leaves them to its linker.
    let object_externs = match request.product {
        Product::Object | Product::Check { .. } => Vec::new(),
        _ => object_externs(&modules),
    };
    let groups = snode_groups(&modules);

    modules.debug_build = request.checks;
    modules.used_only = used_only && !matches!(request.product, Product::Tests | Product::Check { .. });
    let typed = match &request.product {
        Product::Tests => Sema::analyze_tests(modules)?,
        Product::Program | Product::Windowed => Sema::analyze_with_options(modules, true)?,
        Product::Library { .. } | Product::Object => Sema::analyze_with_options(modules, false)?,
        Product::Check { needs_main } => Sema::analyze_with_options(modules, *needs_main)?,
    };
    Ok(Front { typed, inputs, tested, std_dir, object_externs, groups })
}

fn build_here(request: &BuildRequest) -> Result<BuildResult, Diagnostic> {
    let Front { typed, inputs, tested, std_dir, object_externs, groups } = front(request, true)?;
    let mut warnings = typed.warnings.clone();
    let mut ir = IrLowerer::lower_with_positions(&typed, request.checks, request.checks || request.lines);
    // Another linker decides what an object file's program reaches.
    crate::comptime::fixed::work_out(&typed, &mut ir, matches!(request.product, Product::Object))?;
    // Before optimizing, while every test is still a function of its own reached by direct calls
    // (tail calls are formed only by the optimizer's last pass).
    let tests = if matches!(request.product, Product::Tests) { test_list(&ir, &typed, std_dir.as_deref(), tested) } else { Vec::new() };
    // A tool's own pass, on the program as lowered: before the optimizer and code generation.
    if let Some(pass) = &request.extra_pass {
        (pass.run)(&mut ir);
    }

    if request.stack.is_some() && matches!(request.product, Product::Library { .. } | Product::Object) {
        let what = if matches!(request.product, Product::Object) { "an object file" } else { "a library" };
        return Err(Diagnostic::new(
            Span::default(),
            request.entry.display().to_string(),
            format!("a stack size is for programs: {what} runs on the threads of the program that uses it, which sets their stack"),
        ));
    }
    let output = match &request.product {
        Product::Check { .. } => Output::Nothing,
        Product::Object => {
            crate::ir::add_export_wrappers(&mut ir, &typed);
            // Another linker decides what is reachable, so every function is kept.
            opt::optimize_program(&mut ir, true);
            refuse_oversized_storage(&ir, &typed, &request.entry)?;
            let obj = if ir.entry_fn.is_some() {
                codegen_program(&ir, false)
            } else {
                codegen_dll(&ir)
            };
            warnings.extend(check_frames(&obj, &ir, &typed, HOST_STACK)?);
            Output::Object(emit_coff_obj(&obj))
        }
        Product::Library { file_name } => {
            crate::ir::add_export_wrappers(&mut ir, &typed);
            opt::optimize_program(&mut ir, false);
            refuse_oversized_storage(&ir, &typed, &request.entry)?;
            let obj = codegen_dll(&ir);
            warnings.extend(check_frames(&obj, &ir, &typed, HOST_STACK)?);
            refuse_object_externs(&obj, &object_externs, "a library")?;
            let options = LinkOptions {
                subsystem: Subsystem::Console,
                is_dll: true,
                dll_name: file_name.clone(),
                exports: obj.dll_exports.clone(),
                debug_pdb_path: request.debug_info.clone(),
                // Windows takes a thread's stack from the program, never from a library.
                stack_reserve: crate::linker::HOST_STACK_BYTES,
            };
            let link = link_pe64_with_options(&obj, &options);
            Output::Linked { obj, link }
        }
        Product::Program | Product::Windowed | Product::Tests => {
            opt::optimize_program(&mut ir, false);
            refuse_oversized_storage(&ir, &typed, &request.entry)?;
            let mut obj = codegen_program(&ir, request.product == Product::Windowed);
            if request.checks {
                fill_line_table(&mut obj, &ir);
            }
            let stack = request.stack.unwrap_or(crate::linker::DEFAULT_STACK_BYTES);
            let room = Room { bytes: stack, set: request.stack.is_some(), program: true };
            warnings.extend(check_frames(&obj, &ir, &typed, room)?);
            warnings.extend(check_depth(&obj, &ir, &typed, room, &groups));
            refuse_object_externs(&obj, &object_externs, "a program")?;
            let options = LinkOptions {
                subsystem: if request.product == Product::Windowed {
                    Subsystem::Gui
                } else {
                    Subsystem::Console
                },
                debug_pdb_path: request.debug_info.clone(),
                stack_reserve: stack,
                ..LinkOptions::default()
            };
            let link = link_pe64_with_options(&obj, &options);
            Output::Linked { obj, link }
        }
    };

    Ok(BuildResult {
        ir,
        output,
        warnings,
        tests,
        inputs,
    })
}

/// The most stack one function may keep, and the most memory all globals together may take.
/// The machine code reaches a frame's contents with 32-bit offsets from its base and the globals
/// with 32-bit offsets from the code, so past 2 GiB either would wrap; this leaves room for the
/// code and the rest of the frame.
const MAX_STORAGE: usize = 1 << 30;

/// Refuse a function whose locals need more than `MAX_STORAGE` bytes of stack, or globals that
/// together need more than that, which the machine code could not address.
fn refuse_oversized_storage(ir: &IrProgram, typed: &crate::typed_ast::TypedProgram, entry: &std::path::Path) -> Result<(), Diagnostic> {
    for f in &ir.functions {
        let bytes: usize = f.slots.iter().map(|s| crate::types::align_up(s.size, s.align.max(8))).sum();
        if bytes > MAX_STORAGE {
            let file = typed.functions.iter().find(|t| t.name == f.name).map(|t| t.file.clone()).unwrap_or_default();
            return Err(Diagnostic::new(
                Span::default(),
                file,
                format!("`{}` keeps {bytes} bytes on the stack; a function can keep at most 1 GiB (put large data in a global or on the heap)", f.name),
            ));
        }
    }
    let globals: usize = ir.globals.iter().map(|g| crate::types::align_up(g.size, g.align)).sum();
    if globals > MAX_STORAGE {
        return Err(Diagnostic::new(
            Span::default(),
            entry.display().to_string(),
            format!("the program's globals take {globals} bytes; together they can take at most 1 GiB (put large data on the heap)"),
        ));
    }
    Ok(())
}

/// The stack a function's frame is measured against: the threads it will run on.
#[derive(Clone, Copy)]
struct Room {
    bytes: u64,
    /// Whether the build asked for this size, rather than taking the default.
    set: bool,
    /// A program, which sets its threads' stacks; otherwise a library or an object file,
    /// which runs on the threads of the program that uses it.
    program: bool,
}

/// What a library or an object file is measured against: the 1 MiB Windows linkers give a
/// program's threads unless told otherwise.
const HOST_STACK: Room = Room { bytes: crate::linker::HOST_STACK_BYTES, set: false, program: false };

/// Refuse a function whose frame is larger than the stack it will run on: it would end the
/// program each time it is called. Warn for one that takes a quarter of that stack or more,
/// since recursion or a thread with a smaller stack can then run out.
fn check_frames(
    obj: &CompiledObject,
    ir: &IrProgram,
    typed: &crate::typed_ast::TypedProgram,
    room: Room,
) -> Result<Vec<Diagnostic>, Diagnostic> {
    let mut warnings = Vec::new();
    let threads = threads_have(room);
    // The first symbol is the entry stub; the rest follow the functions in order.
    for (sym, f) in obj.fn_symbols.iter().skip(1).zip(&ir.functions) {
        let Some((_, bytes)) = sym.unwind.stack_alloc else { continue };
        let bytes = bytes as u64;
        if bytes < room.bytes / 4 {
            continue;
        }
        // Pruning renumbers functions, so the name is what still matches.
        let Some(tf) = typed.functions.iter().find(|t| t.name == f.name && !t.file.is_empty()) else {
            continue;
        };
        let shown = shown_name(&tf.name);
        if bytes > room.bytes {
            let fix = if room.program {
                "allocate large data yourself and keep a slice or pointer to it, with `mem.alloc_pages(n)` and `defer mem.free_pages(p)` or an `Arena`; or give the program a larger stack with `stack = \"8MiB\"` in strata.toml, or `--stack 8MiB` for one file"
            } else {
                "allocate large data yourself and keep a slice or pointer to it, with `mem.alloc_pages(n)` and `defer mem.free_pages(p)` or an `Arena`"
            };
            return Err(Diagnostic::new(
                Span::default(),
                tf.file.clone(),
                format!(
                    "`{shown}` needs {} of stack each time it runs, but {threads}, so every call would end the program{}; {fix}",
                    approx_bytes(bytes),
                    largest_slots(f)
                ),
            ));
        }
        warnings.push(Diagnostic::new(
            Span::default(),
            tf.file.clone(),
            format!(
                "`{shown}` takes {} of stack each time it runs, a quarter or more of the stack: {threads}, so recursion or a thread with a smaller stack can run out{}",
                approx_bytes(bytes),
                largest_slots(f)
            ),
        ));
    }
    Ok(warnings)
}

/// The functions of each `snode`, by the names the compiler gives them. The worst-case stack
/// check counts a group as a cycle: its members may call one another in any order.
fn snode_groups(modules: &ProgramModules) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    for (mod_id, module) in modules.modules.iter().enumerate() {
        for decl in &module.ast.snodes {
            let names = module.ast.items[decl.members.clone()]
                .iter()
                .filter_map(|item| match &item.kind {
                    ItemKind::FnDef { name, .. } => Some(format!("m{mod_id}_{}", name.replace('.', "__"))),
                    _ => None,
                })
                .collect();
            groups.push(names);
        }
    }
    groups
}

/// How a program's threads are described in a message about their stack.
fn threads_have(room: Room) -> String {
    use crate::linker::show_bytes;
    if room.program {
        let whose = if room.set { "this program's" } else { "a program's" };
        format!("{whose} threads have {}", show_bytes(room.bytes))
    } else {
        format!("the program that uses it usually gives its threads {}", show_bytes(room.bytes))
    }
}

/// Warn where a chain of calls that does not recurse needs more stack, all at once, than the
/// program's threads have (M287), naming the chain. Each function's share is its frame, the
/// registers it saves and the return address; a call adds the callee's chain to it, and a
/// tail call replaces it. A call through a pointer or into another library adds nothing,
/// since what it reaches is not known here, and a chain through a function that recurses,
/// or through an `snode`, is not counted, since how deep it goes is decided while the
/// program runs. Chains start at functions nothing calls directly: `main`, thread entries,
/// callbacks and tests.
fn check_depth(
    obj: &CompiledObject,
    ir: &IrProgram,
    typed: &crate::typed_ast::TypedProgram,
    room: Room,
    groups: &[Vec<String>],
) -> Vec<Diagnostic> {
    use crate::ir::{Instr, Terminator, TailTarget};
    const MAX_REPORTED: usize = 3;
    let n = ir.functions.len();
    if obj.fn_symbols.len() < n + 1 {
        return Vec::new();
    }
    // The first symbol is the entry stub; the rest follow the functions in order.
    let frame: Vec<u64> = (0..n)
        .map(|i| {
            let u = &obj.fn_symbols[i + 1].unwind;
            8 + if u.uses_rbp { 8 } else { 0 } + 8 * u.pushed_regs.len() as u64 + u.stack_alloc.map_or(0, |(_, b)| b as u64)
        })
        .collect();
    let mut calls: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut tails: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, f) in ir.functions.iter().enumerate() {
        for bb in &f.blocks {
            for ins in &bb.instrs {
                if let Instr::Call { fn_id, .. } = ins
                    && *fn_id < n
                {
                    calls[i].push(*fn_id);
                }
            }
            if let Terminator::TailCall { target: TailTarget::Direct(t), .. } = bb.term
                && t < n
            {
                tails[i].push(t);
            }
        }
    }
    // Each `snode` is one cycle: its members in a ring.
    let mut ring: Vec<Vec<usize>> = vec![Vec::new(); n];
    for group in groups {
        let members: Vec<usize> = ir
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                group.iter().any(|g| f.name == *g || f.name.strip_prefix(g.as_str()).is_some_and(|rest| rest.starts_with('[')))
            })
            .map(|(i, _)| i)
            .collect();
        for (k, &m) in members.iter().enumerate() {
            ring[m].push(members[(k + 1) % members.len()]);
        }
    }
    let edges = |i: usize| calls[i].iter().chain(&tails[i]).chain(&ring[i]).copied();
    // Strongly connected components (Tarjan's, without recursion), each emitted after every
    // component it reaches: callees before their callers.
    let mut order = Vec::with_capacity(n);
    let mut comp = vec![usize::MAX; n];
    let mut comp_size: Vec<usize> = Vec::new();
    {
        let mut num = vec![usize::MAX; n];
        let mut low = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut stack: Vec<usize> = Vec::new();
        let mut next_num = 0;
        for start in 0..n {
            if num[start] != usize::MAX {
                continue;
            }
            let mut work: Vec<(usize, Vec<usize>, usize)> = vec![(start, edges(start).collect(), 0)];
            num[start] = next_num;
            low[start] = next_num;
            next_num += 1;
            stack.push(start);
            on_stack[start] = true;
            while let Some((v, succ, at)) = work.last_mut() {
                let v = *v;
                if *at < succ.len() {
                    let w = succ[*at];
                    *at += 1;
                    if num[w] == usize::MAX {
                        num[w] = next_num;
                        low[w] = next_num;
                        next_num += 1;
                        stack.push(w);
                        on_stack[w] = true;
                        work.push((w, edges(w).collect(), 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(num[w]);
                    }
                    continue;
                }
                work.pop();
                if let Some((parent, _, _)) = work.last() {
                    let p = *parent;
                    low[p] = low[p].min(low[v]);
                }
                if low[v] == num[v] {
                    let id = comp_size.len();
                    let mut size = 0;
                    loop {
                        let w = stack.pop().expect("a component's members are on the stack");
                        on_stack[w] = false;
                        comp[w] = id;
                        order.push(w);
                        size += 1;
                        if w == v {
                            break;
                        }
                    }
                    comp_size.push(size);
                }
            }
        }
    }
    let recursive: Vec<bool> = (0..n).map(|i| comp_size[comp[i]] > 1 || edges(i).any(|c| c == i)).collect();
    // The deepest chain from each function that does not recurse, callees first.
    let mut depth = vec![0u64; n];
    let mut next: Vec<Option<usize>> = vec![None; n];
    for &f in &order {
        if recursive[f] {
            continue;
        }
        depth[f] = frame[f];
        for &c in &calls[f] {
            if !recursive[c] && frame[f] + depth[c] > depth[f] {
                depth[f] = frame[f] + depth[c];
                next[f] = Some(c);
            }
        }
        for &t in &tails[f] {
            if !recursive[t] && depth[t] > depth[f] {
                depth[f] = depth[t];
                next[f] = Some(t);
            }
        }
    }
    let mut called = vec![false; n];
    for i in 0..n {
        for c in calls[i].iter().chain(&tails[i]) {
            if *c != i {
                called[*c] = true;
            }
        }
    }
    let mut roots: Vec<usize> = (0..n).filter(|&i| !called[i] && !recursive[i] && depth[i] > room.bytes).collect();
    roots.sort_by_key(|&i| std::cmp::Reverse(depth[i]));
    let mut warnings = Vec::new();
    for &root in roots.iter().take(MAX_REPORTED) {
        let mut chain = vec![format!("`{}`", shown_name(&ir.functions[root].name))];
        let mut at = root;
        while let Some(c) = next[at] {
            chain.push(format!("`{}`", shown_name(&ir.functions[c].name)));
            at = c;
        }
        let file = typed
            .functions
            .iter()
            .find(|t| t.name == ir.functions[root].name && !t.file.is_empty())
            .map(|t| t.file.clone())
            .unwrap_or_default();
        let fix = if room.program {
            "give the program a larger stack with `stack = \"8MiB\"` in strata.toml or `--stack 8MiB` for one file, or allocate the large data yourself (`mem.alloc_pages(n)` or an `Arena`) so the frames are smaller"
        } else {
            "allocate the large data yourself (`mem.alloc_pages(n)` or an `Arena`) so the frames are smaller"
        };
        warnings.push(Diagnostic::new(
            Span::default(),
            file,
            format!(
                "the calls {} need {} of stack at once, but {}, so the program runs out of stack when it makes them (a function inlined into its caller is part of the caller's frame); {fix}",
                chain.join(" -> "),
                approx_bytes(depth[root]),
                threads_have(room)
            ),
        ));
    }
    warnings
}

/// A function's name as it was written: module functions carry a `m<module>_` prefix inside
/// the compiler.
fn shown_name(name: &str) -> &str {
    match name.split_once('_') {
        Some((m, rest)) if m.len() > 1 && m.starts_with('m') && m[1..].bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => name,
    }
}

/// `bytes` rounded for reading: `1.2 MiB`, `300 KiB`.
fn approx_bytes(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KiB", bytes.div_ceil(1 << 10))
    }
}

/// What takes the room in `f`'s frame: its largest values, by name where they have one, as
/// `; most of it is `c` (1.2 MiB)`. Empty when nothing stands out.
fn largest_slots(f: &crate::ir::IrFn) -> String {
    let mut used = vec![false; f.slots.len()];
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let crate::ir::Instr::SlotAddr { slot, .. } = ins {
                used[*slot] = true;
            }
        }
    }
    let mut big: Vec<&crate::ir::StackSlot> =
        f.slots.iter().filter(|s| used[s.id] && s.size >= 16 << 10).collect();
    big.sort_by(|a, b| b.size.cmp(&a.size).then(a.id.cmp(&b.id)));
    // The same kind of value of the same size, such as two argument copies, is named once.
    let mut groups: Vec<(String, usize, usize)> = Vec::new();
    for s in big {
        let what = s.name.clone().unwrap_or_else(|| "a value the compiler holds for the moment".to_string());
        match groups.iter_mut().find(|(w, size, _)| *w == what && *size == s.size) {
            Some(g) => g.2 += 1,
            None => groups.push((what, s.size, 1)),
        }
    }
    let parts: Vec<String> = groups
        .iter()
        .take(3)
        .map(|(what, size, n)| match n {
            1 => format!("{what} ({})", approx_bytes(*size as u64)),
            n => format!("{what} ({} each, {n} of them)", approx_bytes(*size as u64)),
        })
        .collect();
    if parts.is_empty() { String::new() } else { format!("; most of it is {}", parts.join(", ")) }
}

/// The library name that marks a function as defined in another object file, not in a DLL.
const OBJECT_EXTERN: &str = "obj";

/// Every `extern "obj"` function or variable declared in the program: its name, where it is
/// declared, and `fn` or `var`.
fn object_externs(modules: &ProgramModules) -> Vec<(String, String, Span, &'static str)> {
    let mut declared = Vec::new();
    for module in &modules.modules {
        for item in &module.ast.items {
            if let ItemKind::ExternFn { dll, name, .. } | ItemKind::ExternVar { dll, name, .. } = &item.kind
                && dll == OBJECT_EXTERN {
                    let what = if matches!(item.kind, ItemKind::ExternVar { .. }) { "var" } else { "fn" };
                    declared.push((name.clone(), module.path.display().to_string(), item.span, what));
                }
        }
    }
    declared
}

/// A program or library linked here is complete: everything it calls is in it or in a DLL. A
/// call to an `extern "obj"` function has nothing to bind to, and left alone it would be
/// written as an import from a DLL named `obj`, which stops the program from starting. Only a
/// function still called once unused code is removed counts.
fn refuse_object_externs(obj: &CompiledObject, declared: &[(String, String, Span, &str)], what: &str) -> Result<(), Diagnostic> {
    let Some(called) = obj.externs.iter().find(|e| e.dll == OBJECT_EXTERN) else {
        return Ok(());
    };
    let (file, span, kind) = match declared.iter().find(|(name, ..)| *name == called.name) {
        Some((_, file, span, kind)) => (file.clone(), *span, *kind),
        None => (String::new(), Span::default(), "fn"),
    };
    Err(Diagnostic::new(
        span,
        file,
        format!(
            "`extern \"obj\" {} {}` is defined in another object file, so this cannot be built straight into {what}: build it with --obj and join the object files with `strata link`",
            kind,
            called.name
        ),
    ))
}
