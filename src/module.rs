use crate::quick::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::ast::{Item, ItemKind, ModuleAst, Visibility};
use crate::diag::{Diagnostic, Span};
use crate::lexer::Lexer;
use crate::linker::Pool;
use crate::locate::{self, Libraries};
use crate::parser::Parser;
use crate::project::dlls::{Finder, OwnDll};

/// The name a test program's entry module gives `std.testrun`: not one a source file can write.
pub const TEST_RUNNER_ALIAS: &str = "$testrun";

/// The name a module outside `std` gives `std.assertion`, which a failed `assert` there calls to
/// say what it compared.
pub const ASSERT_ALIAS: &str = "$assert";

/// The name under which a module of a test program, and that program's tests, see `std.testreport`,
/// which says what a failed `assert` compared, or the error that reached the test.
pub const TEST_REPORT_ALIAS: &str = "$testreport";

/// The name under which a module that needs `std.reflect` without importing it sees it: for
/// `type_info`'s descriptions, and for the `eq` a `==` on records, tuples, arrays and choices
/// calls. The checker gives a module the name the first time it needs it.
pub const REFLECT_ALIAS: &str = "$reflect";

pub type ModuleId = usize;

#[derive(Debug, Clone)]
pub struct Relift {
    pub from_module: ModuleId,
    /// None = re-lift all `up` symbols from `from_module`, Some(name) = re-lift one specific symbol
    pub symbol: Option<String>,
    pub exported_as: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LoadedModule {
    pub id: ModuleId,
    /// The number the module's spans carry (`Span::file_id`): the one it was read with,
    /// which `id` is not once modules are put in topological order.
    pub file_id: usize,
    pub name: String,
    pub path: PathBuf,
    /// [`content_hash`] of the text it was read from and of the files it embeds, when it was read
    /// here.
    pub contents: Option<u64>,
    pub ast: ModuleAst,
    /// The files it embeds, by the paths it writes: the text whose characters are their bytes.
    pub embeds: HashMap<String, Arc<String>>,
    /// Direct imports available in this module: local_alias -> ModuleId
    pub imports: HashMap<String, ModuleId>,
    /// Direct symbol imports (from `use mod.Sym` or `up use mod.Sym`): local_name -> (ModuleId, orig_name)
    pub imported_symbols: HashMap<String, (ModuleId, String, Span)>,
    /// Earlier symbol imports replaced in `imported_symbols` by a later import of the same local
    /// name from a different place. Sema rejects them unless both resolve to the same symbol.
    pub replaced_symbol_imports: Vec<(String, (ModuleId, String, Span))>,
    /// Symbols re-lifted upward by `up use ...`
    pub relifts: Vec<Relift>,
    /// In a file's own test build, the module of its tests (REFERENCE.md §11) names the module of
    /// the rest of the file, whose items it sees, private ones too.
    pub tests_of: Option<ModuleId>,
    /// The file's text, kept for a test program's tests: a `try` whose error reaches a test is
    /// told as it was written.
    pub source: Option<String>,
    /// The DLLs it names that its package brings, as it names them: their places in
    /// `ProgramModules::dlls`.
    pub dlls: HashMap<String, usize>,
    /// Whether the module is the program's own code and not a library's: the entry file, a
    /// file checked beside it, or a file in the program's folder that is no library's module.
    /// A variable never read is reported in these (BUG 330).
    pub own: bool,
}

#[derive(Debug, Clone)]
pub struct ProgramModules {
    /// Topologically sorted: lowest strata (dependencies) first, entry module last
    pub modules: Vec<LoadedModule>,
    pub entry_id: ModuleId,
    pub inputs: Inputs,
    /// The value of `debug_build()`, in constants too: whether the build is a `--debug` one, but for
    /// rails (`BuildRequest::denies_debug`).
    pub debug_build: bool,
    /// Leave a value nothing in the program uses unworked: for a program to be built.
    pub used_only: bool,
    /// Work out every value, those of shipped modules too: for whoever is given the checked program to run or
    /// to look at (`driver::check_with_inputs`), where a build works out the ones it uses once they are known.
    pub every_value: bool,
    /// `std.reflect`, when it is loaded: known by its place in `std`, not by its file's name.
    pub reflect: Option<ModuleId>,
    /// `std.trace`, in a program: what says why it ends.
    pub trace: Option<ModuleId>,
    /// The DLLs the program's packages bring, of those its modules name; and in a program with any
    /// `std.dlls`, which loads them.
    pub dlls: Vec<OwnDll>,
    pub loads: Option<ModuleId>,
    /// The object files that the packages of modules with an `extern "obj"` list; and where there are
    /// any, the DLLs that the program's modules name and none of its packages brings.
    pub objects: Pool,
    pub named_dlls: Vec<String>,
}

/// What a program was loaded from: enough to tell later whether loading it again would give the
/// same program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inputs {
    /// Every file read, source or embedded, with [`content_hash`] of its contents, in the order
    /// first read.
    pub files: Vec<(PathBuf, u64)>,
    /// Every place an import was looked for and not found, sorted. A file appearing at one of
    /// these would change what an import means without changing any file in `files`.
    pub missed: Vec<PathBuf>,
    /// Each folder a package lists in `files`, and the DLLs, in small letters, that are named in an
    /// `extern` and lie nowhere in it. One put there, in a new folder too, would be the program's own.
    pub absent: Vec<(PathBuf, Vec<String>)>,
}

/// A hash of a file's contents (64-bit FNV-1a). It tells an unchanged file from a changed one;
/// it is not a defence against a file made to collide on purpose.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The tests of a test program's file, while the rest of it loads: its module's id, the test
/// items, whether the file has an `assert` or a `try`, and its text.
struct SetAside {
    file_id: ModuleId,
    ast: ModuleAst,
    asserts: bool,
    tries: bool,
    source: Option<String>,
}

pub struct ModuleLoader<'a> {
    buffers: HashMap<PathBuf, &'a str>,
    root_dir: PathBuf,
    /// Where `std.*` and `kit.*` resolve. `None` when this toolchain's libraries were not found.
    libs: Option<Libraries>,
    path_to_id: HashMap<PathBuf, ModuleId>,
    /// The true name of each path asked for: Windows is asked once for each in a load.
    names: std::cell::RefCell<HashMap<PathBuf, PathBuf>>,
    loaded: HashMap<ModuleId, LoadedModule>,
    topo_order: Vec<ModuleId>,
    visiting: Vec<(PathBuf, String)>,
    visited: HashSet<PathBuf>,
    next_id: ModuleId,
    read: Vec<(PathBuf, u64)>,
    /// Each embedded file read: its contents, and their hash.
    embedded: HashMap<PathBuf, (Arc<String>, u64)>,
    missed: Vec<PathBuf>,
    absent: Vec<(PathBuf, Vec<String>)>,
    /// The entry file's tests are loaded too, in a module of their own, which is the entry.
    tests: bool,
    /// The tests of the entry file and of those loaded with it are loaded too, each file's in a module
    /// of their own, and the entry is the file's.
    all_tests: bool,
    /// A test program: that module imports `std.testrun`, which runs them.
    test_runner: bool,
    trace: bool,
    /// What is made is an object file: which others it is joined with is another linker's to know.
    apart: bool,
    /// `std.reflect`'s module, once loaded.
    reflect: Option<ModuleId>,
    /// The tests of the files in `tested`, set aside while the rest of each file loads.
    set_aside: HashMap<PathBuf, SetAside>,
    /// Files to load with the entry file, and those of them loaded.
    more: Vec<PathBuf>,
    beside: Vec<PathBuf>,
    /// The files whose tests are loaded.
    tested: HashSet<PathBuf>,
}

impl<'a> ModuleLoader<'a> {
    /// Load a program with `std.trace`, by which it says why it ends.
    pub fn with_trace(mut self) -> Self {
        self.trace = true;
        self
    }

    /// Load what an object file is made of: the object files it calls are left alone.
    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }

    /// Load the program as a test program: its entry module imports `std.testrun` (under a
    /// name no source can write), whose `run` the compiler's test `main` calls.
    pub fn with_test_runner(mut self) -> Self {
        self.test_runner = true;
        self.with_tests()
    }

    /// Load the entry file's tests to be checked and not run.
    pub(crate) fn with_tests(mut self) -> Self {
        self.tests = true;
        self
    }

    /// Load the tests of the entry file, and of the files loaded with it, to be checked and not run.
    pub fn with_all_tests(mut self) -> Self {
        self.all_tests = true;
        self
    }

    pub(crate) fn with_buffers(mut self, buffers: HashMap<PathBuf, &'a str>) -> Self {
        self.buffers = buffers;
        self
    }

    /// `locate::identity`, kept for this load.
    fn identity(&self, path: &Path) -> std::io::Result<PathBuf> {
        if let Some(name) = self.names.borrow().get(path) {
            return Ok(name.clone());
        }
        let name = locate::identity(path)?;
        self.names.borrow_mut().insert(path.to_path_buf(), name.clone());
        Ok(name)
    }

    fn available_path(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(canon) = self.identity(path) {
            return Some(canon);
        }
        self.buffers.get_key_value(path).map(|(key, _)| key.clone())
    }
    /// A loader that takes library code from `std_dir` and the kits beside it.
    pub fn new(entry_file: &Path, std_dir: Option<PathBuf>) -> Self {
        Self::with_libraries(entry_file, std_dir.map(|dir| Libraries::beside(&dir)))
    }

    pub fn with_libraries(entry_file: &Path, libs: Option<Libraries>) -> Self {
        let root_dir = entry_file
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            buffers: HashMap::default(),
            root_dir,
            libs,
            path_to_id: HashMap::default(),
            names: Default::default(),
            loaded: HashMap::default(),
            topo_order: Vec::new(),
            visiting: Vec::new(),
            visited: HashSet::default(),
            next_id: 0,
            read: Vec::new(),
            embedded: HashMap::default(),
            missed: Vec::new(),
            absent: Vec::new(),
            tests: false,
            all_tests: false,
            test_runner: false,
            trace: false,
            apart: false,
            reflect: None,
            set_aside: HashMap::default(),
            tested: HashSet::default(),
            more: Vec::new(),
            beside: Vec::new(),
        }
    }

    /// Look for an import with no `std.` or `kit.` prefix in `root`, after the importing file's
    /// own folder, in place of the entry file's folder. A project gives its program's folder,
    /// so that an import means the same whichever of its files a build starts from.
    pub fn with_root(mut self, root: PathBuf) -> Self {
        self.root_dir = root;
        self
    }

    /// Load these files with the entry file, each read once whatever imports it: the modules
    /// of a kit, checked together (BUG 349).
    pub fn with_more(mut self, more: Vec<PathBuf>) -> Self {
        self.more = more;
        self
    }

    pub fn load_program(self, entry_file: &Path) -> Result<ProgramModules, Diagnostic> {
        let canon = self.identity(entry_file).map_err(|e| {
            Diagnostic::new(
                Span::default(),
                entry_file.display().to_string(),
                format!("failed to open source file: {e}"),
            )
        })?;
        self.load_entry(&canon, None)
    }

    /// Check a parsed editor buffer using the same import resolver as a disk build.
    pub(crate) fn load_entry(mut self, path: &Path, ast: Option<ModuleAst>) -> Result<ProgramModules, Diagnostic> {
        let entry_id = if self.tests {
            // The rest of the file is named as an import would name it, so that a library
            // module's tests reach what the compiler knows by that name (`fmt.write`).
            self.tested.insert(path.to_path_buf());
            let name = self.library_name(path).unwrap_or_else(|| "main".to_string());
            let file_id = self.load_file(path, &name, Span::default(), "", ast)?;
            self.load_std("reflect")?;
            self.load_tests(path, file_id)?
        } else {
            for file in std::mem::take(&mut self.more) {
                let real = self.identity(&file);
                self.beside.push(real.map_err(|e| {
                    Diagnostic::new(Span::default(), file.display().to_string(), format!("failed to open source file: {e}"))
                })?);
            }
            let beside = self.beside.clone();
            // Named as an import would name it, for its tests, as above.
            let known_as = |loader: &Self, file: &Path| if loader.all_tests { loader.library_name(file) } else { None };
            if self.all_tests {
                self.tested.extend(beside.iter().cloned().chain([path.to_path_buf()]));
            }
            let name = known_as(&self, path).unwrap_or_else(|| "main".to_string());
            let id = self.load_file(path, &name, Span::default(), "", ast)?;
            let mut files = vec![(path, id)];
            for file in &beside {
                let stem = || file.file_stem().map(|s| s.to_string_lossy().into_owned());
                let name = known_as(&self, file).or_else(stem).unwrap_or_else(|| "main".to_string());
                files.push((file, self.load_file(file, &name, Span::default(), "", None)?));
            }
            self.load_std("reflect")?;
            for (file, id) in files {
                if self.set_aside.contains_key(file) {
                    self.load_tests(file, id)?;
                }
            }
            id
        };
        let trace = if self.trace { self.load_std("trace")? } else { None };
        let (dlls, objects, named_dlls) = self.brought(path)?;
        let loads = if self.trace && !dlls.is_empty() { self.load_std("dlls")? } else { None };
        // The program's own modules: the entry, the files loaded beside it, and those in the
        // program's folder that no library names.
        let root = self.identity(&self.root_dir).unwrap_or_else(|_| self.root_dir.clone());
        let own: Vec<ModuleId> = self
            .loaded
            .values()
            .filter(|m| m.id == entry_id || self.beside.contains(&m.path) || (m.path.starts_with(&root) && self.library_name(&m.path).is_none()))
            .map(|m| m.id)
            .collect();
        for id in own {
            if let Some(m) = self.loaded.get_mut(&id) {
                m.own = true;
            }
        }

        // Re-index modules in topological order so dependencies always have smaller IDs
        let mut old_to_new = HashMap::default();
        for (new_idx, &old_id) in self.topo_order.iter().enumerate() {
            old_to_new.insert(old_id, new_idx);
        }

        let mut modules = Vec::with_capacity(self.topo_order.len());
        for &old_id in &self.topo_order {
            let mut m = self.loaded.remove(&old_id).unwrap();
            m.id = old_to_new[&old_id];
            for v in m.imports.values_mut() {
                *v = old_to_new[v];
            }
            for v in m.imported_symbols.values_mut() {
                v.0 = old_to_new[&v.0];
            }
            for (_, v) in &mut m.replaced_symbol_imports {
                v.0 = old_to_new[&v.0];
            }
            for r in &mut m.relifts {
                r.from_module = old_to_new[&r.from_module];
            }
            if let Some(of) = &mut m.tests_of {
                *of = old_to_new[of];
            }
            modules.push(m);
        }

        let mut missed = std::mem::take(&mut self.missed);
        missed.sort();
        missed.dedup();
        Ok(ProgramModules {
            modules,
            entry_id: old_to_new[&entry_id],
            inputs: Inputs {
                files: std::mem::take(&mut self.read),
                missed,
                absent: std::mem::take(&mut self.absent),
            },
            debug_build: false,
            used_only: false,
            every_value: false,
            reflect: self.reflect.map(|id| old_to_new[&id]),
            trace: trace.map(|id| old_to_new[&id]),
            dlls,
            loads: loads.map(|id| old_to_new[&id]),
            objects,
            named_dlls,
        })
    }

    /// What the packages of the modules loaded bring of what the modules' `extern`s name: the DLLs, and
    /// the object files, each function and variable declared looked for there; and with any object files,
    /// the DLLs named that no package brings. `entry` is the file the program starts from.
    fn brought(&mut self, entry: &Path) -> Result<(Vec<OwnDll>, Pool, Vec<String>), Diagnostic> {
        let std_dir = self.libs.as_ref().and_then(|libs| self.identity(&libs.std).ok());
        let mut ids: Vec<ModuleId> = self.loaded.values().filter(|m| !std_dir.as_ref().is_some_and(|dir| m.path.starts_with(dir))).map(|m| m.id).collect();
        ids.sort();
        let mut finder = Finder::new(entry, self.libs.as_ref());
        // What is declared to be in the object files of a package that lists some.
        let mut in_objects: Vec<(ModuleId, String, &str, Span)> = Vec::new();
        for id in ids {
            let module = self.loaded.get_mut(&id).expect("its number was just read");
            for item in &module.ast.items {
                let (dll, name, what) = match &item.kind {
                    ItemKind::ExternFn { dll, name, .. } => (dll, name, "function"),
                    ItemKind::ExternVar { dll, name, .. } => (dll, name, "variable"),
                    _ => continue,
                };
                let refuse = |message: String| Diagnostic::new(item.span, module.path.display().to_string(), message);
                if dll == "obj" {
                    if !self.apart && finder.find_objects(&module.path).map_err(refuse)? {
                        in_objects.push((id, name.clone(), what, item.span));
                    }
                    continue;
                }
                let found = match module.dlls.get(dll) {
                    Some(&found) => Some(found),
                    None => finder.find(&module.path, dll).map_err(refuse)?,
                };
                let Some(found) = found else { continue };
                module.dlls.insert(dll.clone(), found);
                if !finder.dlls[found].names.contains(name) {
                    let at = locate::display(&finder.dlls[found].path);
                    return Err(refuse(format!("there is no {what} `{name}` in {at}, which this package brings")));
                }
            }
        }
        if let Some((id, name, what, span)) = in_objects.into_iter().find(|(_, name, ..)| !finder.objects.defines(name)) {
            return Err(Diagnostic::new(span, self.loaded[&id].path.display().to_string(), format!("there is no {what} `{name}` in the object files this package lists in `objects`")));
        }
        let mut named: Vec<String> = Vec::new();
        if !finder.objects.is_empty() {
            let mut modules: Vec<&LoadedModule> = self.loaded.values().collect();
            modules.sort_by_key(|m| m.id);
            for module in modules {
                for item in &module.ast.items {
                    if let ItemKind::ExternFn { dll, .. } | ItemKind::ExternVar { dll, .. } = &item.kind
                        && dll != "obj" && !module.dlls.contains_key(dll) && !named.iter().any(|n| n.eq_ignore_ascii_case(dll))
                    {
                        named.push(dll.clone());
                    }
                }
            }
        }
        self.read.append(&mut finder.read);
        self.missed.append(&mut finder.missed);
        self.absent.append(&mut finder.absent());
        Ok((finder.dlls, finder.objects, named))
    }

    /// A module of `std` that no source has to import, read after the program's own modules when none
    /// does, so that their numbers, which their functions' names carry, are what they would be without
    /// it; none where the library has no such module. The checker checks `std.reflect` only when the
    /// program needs it (`type_info`, `==` on a record), from wherever it is needed; it imports
    /// nothing, so nothing in the program comes after it. Nor does anything name `std.trace`.
    fn load_std(&mut self, name: &str) -> Result<Option<ModuleId>, Diagnostic> {
        let Some(path) = self.libs.as_ref().and_then(|libs| self.identity(&libs.std.join(name).with_extension("str")).ok()) else { return Ok(None) };
        match self.path_to_id.get(&path) {
            Some(&id) => Ok(Some(id)),
            None => self.load_file(&path, name, Span::default(), "", None).map(Some),
        }
    }

    /// The name an import gives a file of `std` or a kit (`std.fmt`, `kit.crypto.jwt`), if it is one.
    fn library_name(&self, path: &Path) -> Option<String> {
        let libs = self.libs.as_ref()?;
        let named = |root: &Path, prefix: &str| -> Option<String> {
            let root = self.identity(root).ok()?;
            let rel = path.strip_prefix(&root).ok()?.with_extension("");
            let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            Some(format!("{prefix}.{}", parts.join(".")))
        };
        if let Some(name) = named(&libs.std, "std") {
            return Some(name);
        }
        for (kit, folder) in &libs.kits {
            if let Some(name) = named(folder, &format!("kit.{kit}")) {
                return Some(name);
            }
        }
        named(&libs.kit, "kit")
    }

    fn resolve_use_path(
        &mut self,
        importing_file: &Path,
        segments: &[String],
    ) -> Option<(PathBuf, Option<String>)> {
        // First try full path as a module file (e.g. `std.io` -> `<std_dir>/io.str`)
        if let Some(p) = self.find_module_file(importing_file, segments) {
            return Some((p, None));
        }
        // Otherwise, if len >= 2, try prefix as module file and last segment as symbol name
        if segments.len() >= 2 {
            let mod_segs = &segments[..segments.len() - 1];
            // `std.helper` is library code and nothing else: it is never `helper` from a file
            // of the project's own named `std.str`. (`kit.helper` is no kit's module, which
            // is `kit.name.module`; there `kit` is an ordinary name, as it is on its own.)
            if mod_segs.len() == 1 && mod_segs[0] == "std" {
                return None;
            }
            let sym = segments.last().unwrap().clone();
            if let Some(p) = self.find_module_file(importing_file, mod_segs) {
                return Some((p, Some(sym)));
            }
        }
        None
    }

    /// Where a library import resolves, if `segments` names library code: `std.name` or
    /// `kit.name.module`. The answer is a folder and how many leading segments it stands for.
    /// `Some(None)` means the name is library code, but this toolchain's libraries were not
    /// found. A lone `std` or `kit` is an ordinary module name.
    fn library_root(&self, segments: &[String]) -> Option<Option<(&Path, usize)>> {
        if segments.len() < 2 || !matches!(segments[0].as_str(), "std" | "kit") {
            return None;
        }
        Some(self.libs.as_ref().and_then(|libs| libs.root_of(segments)))
    }

    /// [`Self::available_path`], remembering the place when nothing is there.
    fn probe(&mut self, path: &Path) -> Option<PathBuf> {
        let found = self.available_path(path);
        if found.is_none() {
            self.missed.push(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
        }
        found
    }

    fn find_module_file(&mut self, importing_file: &Path, segments: &[String]) -> Option<PathBuf> {
        if segments.is_empty() {
            return None;
        }
        // Library names mean library code and nothing else: they resolve in the toolchain's
        // folders and never fall back to a file of the project's own.
        if let Some(root) = self.library_root(segments) {
            let (root, named) = root?;
            let mut p = root.to_path_buf();
            for seg in &segments[named..] {
                p.push(seg);
            }
            p.set_extension("str");
            return self.probe(&p);
        }
        // Try relative to importing file's directory
        if let Some(dir) = importing_file.parent() {
            let mut p = dir.to_path_buf();
            for seg in segments {
                p.push(seg);
            }
            p.set_extension("str");
            if let Some(found) = self.probe(&p) {
                return Some(found);
            }
        }
        // Try relative to root directory
        let mut p = self.root_dir.clone();
        for seg in segments {
            p.push(seg);
        }
        p.set_extension("str");
        self.probe(&p)
    }

    fn load_file(
        &mut self,
        canon_path: &Path,
        mod_name: &str,
        import_span: Span,
        importer_name: &str,
        input: Option<ModuleAst>,
    ) -> Result<ModuleId, Diagnostic> {
        if let Some(&id) = self.path_to_id.get(canon_path) {
            if !self.visited.contains(canon_path) {
                let chain: Vec<String> = self
                    .visiting
                    .iter()
                    .map(|(_, n)| n.clone())
                    .chain(std::iter::once(mod_name.to_string()))
                    .collect();
                return Err(Diagnostic::new(
                    import_span,
                    importer_name,
                    format!(
                        "cyclic module dependency detected (Strata enforces strictly bottom-up acyclic strata): {}",
                        chain.join(" -> ")
                    ),
                ));
            }
            return Ok(id);
        }

        let id = self.next_id;
        self.next_id += 1;
        self.path_to_id.insert(canon_path.to_path_buf(), id);
        self.visiting
            .push((canon_path.to_path_buf(), mod_name.to_string()));

        let file_name = canon_path.display().to_string();
        // Whether the module has an `assert(...)` statement, which may need `std.assertion`.
        let mut asserts = false;
        let mut tries = false;
        let mut contents = None;
        let mut source = None;
        let tested = self.tested.contains(canon_path);
        // The file a test program is of: what fails in its tests is told as it is written.
        let test_entry = tested && self.tests;
        let mut ast = match input {
            Some(ast) => ast,
            None => {
                let disk;
                let src = if let Some(buffer) = self.buffers.get(canon_path) {
                    *buffer
                } else {
                    disk = crate::locate::read_text(canon_path).map_err(|e|
                        Diagnostic::new(import_span, &file_name, format!("failed to read file: {e}")))?;
                    &disk
                };
                let hash = content_hash(src.as_bytes());
                self.read.push((canon_path.to_path_buf(), hash));
                contents = Some(hash);
                let mut tokens = Lexer::new(src, id, &file_name).tokenize()?;
                if !tested {
                    crate::parser::leave_tests_out(&mut tokens);
                }
                asserts = tokens.windows(2).any(|pair| {
                    matches!(&pair[0].kind, crate::lexer::TokenKind::Ident(name) if name == "assert")
                        && matches!(pair[1].kind, crate::lexer::TokenKind::LParen)
                });
                if test_entry {
                    tries = tokens.iter().any(|t| matches!(t.kind, crate::lexer::TokenKind::Try));
                    source = Some(src.to_string());
                }
                Parser::new(tokens, &file_name).with_source(src).parse_module()?
            }
        };
        let mut embeds = HashMap::default();
        for (written, span) in std::mem::take(&mut ast.embeds) {
            let (text, hash) = self.embed(canon_path, &written).map_err(|m| Diagnostic::new(span, &file_name, m))?;
            // What compile time makes of the module depends on the file too.
            contents = contents.map(|c| content_hash(format!("{c:016x} {hash:016x}").as_bytes()));
            embeds.insert(written, text);
        }
        // A file's tests are built only in its own test build (REFERENCE.md §11), in a module of
        // their own that comes after everything else: set aside here, made by `load_tests`.
        if ast.items.iter().any(ModuleAst::is_test_item) {
            if tested {
                let tests = ast.clone().keep_items(ModuleAst::is_test_item);
                let ast = ModuleAst { snodes: Vec::new(), extern_blocks: Vec::new(), ..tests };
                self.set_aside.insert(canon_path.to_path_buf(), SetAside { file_id: id, ast, asserts, tries, source });
            }
            ast = ast.keep_items(|item| !ModuleAst::is_test_item(item));
        } else if test_entry {
            let ast = ModuleAst { items: Vec::new(), snodes: Vec::new(), extern_blocks: Vec::new(), embeds: Vec::new() };
            self.set_aside.insert(canon_path.to_path_buf(), SetAside { file_id: id, ast, asserts, tries, source });
        }
        // A module of the program's own, not `std`'s, that has an `assert` imports what its asserts
        // call when they fail; `std` keeps to the plain message, so that nothing in it depends on
        // the helper.
        let needs_helper = asserts
            && self
                .libs
                .as_ref()
                .and_then(|libs| self.identity(&libs.std).ok())
                .is_some_and(|std_dir| !canon_path.starts_with(&std_dir));
        // `std.reflect` itself, known by its place in `std`.
        let std_reflect = self
            .libs
            .as_ref()
            .and_then(|libs| self.identity(&libs.std.join("reflect.str")).ok())
            .is_some_and(|reflect| reflect == canon_path);
        if std_reflect {
            self.reflect = Some(id);
        }
        // Added at the end: an `snode` names its members by their place among the items.
        if needs_helper {
            ast.items.push(hidden_use("assertion", ASSERT_ALIAS));
            if self.tests {
                ast.items.push(hidden_use("testreport", TEST_REPORT_ALIAS));
            }
        }

        let resolved = self.resolve_uses(canon_path, &file_name, &ast)?;

        self.visiting.pop();
        self.visited.insert(canon_path.to_path_buf());
        self.topo_order.push(id);

        self.loaded.insert(
            id,
            LoadedModule {
                id,
                file_id: id,
                name: mod_name.to_string(),
                path: canon_path.to_path_buf(),
                contents,
                embeds,
                ast,
                imports: resolved.imports,
                imported_symbols: resolved.imported_symbols,
                replaced_symbol_imports: resolved.replaced_symbol_imports,
                relifts: resolved.relifts,
                source: None,
                tests_of: None,
                dlls: HashMap::default(),
                own: false,
            },
        );

        Ok(id)
    }

    /// The contents of the file `embed(written)` names in `source`, and their hash.
    fn embed(&mut self, source: &Path, written: &str) -> Result<(Arc<String>, u64), String> {
        let path = embed_path(source, &self.package_of(source), written)?;
        if let Some((text, hash)) = self.embedded.get(&path) {
            return Ok((text.clone(), *hash));
        }
        let bytes = fs::read(&path).map_err(|e| format!("failed to read {}: {e}", locate::plain(&path).display()))?;
        let hash = content_hash(&bytes);
        self.read.push((path.clone(), hash));
        let text = Arc::new(bytes.iter().map(|&b| b as char).collect::<String>());
        self.embedded.insert(path, (text.clone(), hash));
        Ok((text, hash))
    }

    /// The folder of the package `source` belongs to: a shipped kit's or `std`'s own, else that of
    /// the nearest `strata.toml`, else the program's folder where `source` is in it, else its own.
    fn package_of(&self, source: &Path) -> PathBuf {
        if let Some(libs) = &self.libs {
            if let Ok(std_dir) = self.identity(&libs.std)
                && source.starts_with(&std_dir)
            {
                return std_dir;
            }
            if let Ok(kits) = self.identity(&libs.kit)
                && let Ok(within) = source.strip_prefix(&kits)
                && let Some(kit) = within.components().next()
                && kits.join(kit).is_dir()
            {
                return kits.join(kit);
            }
        }
        let own = source.parent().unwrap_or(Path::new("."));
        if let Ok(Some(manifest)) = crate::project::nearest_manifest(own)
            && let Some(root) = manifest.parent()
        {
            return root.to_path_buf();
        }
        match self.identity(&self.root_dir) {
            Ok(root) if source.starts_with(&root) => root,
            _ => own.to_path_buf(),
        }
    }

    /// The module of a file's tests (REFERENCE.md §11): the items `load_file` set aside,
    /// after every other module, so that they may import modules that import their file. It
    /// carries the file's imports, and sema gives it the file's items, private ones too.
    fn load_tests(&mut self, canon_path: &Path, file_module: ModuleId) -> Result<ModuleId, Diagnostic> {
        let SetAside { file_id, mut ast, asserts, tries, source } = self.set_aside.remove(canon_path).expect("the file's tests were set aside");
        let file_name = canon_path.display().to_string();
        // Its asserts explain themselves even in a file of `std`: nothing imports this module, so
        // the helper's own imports make no cycle.
        if asserts {
            ast.items.push(hidden_use("assertion", ASSERT_ALIAS));
        }
        if self.test_runner {
            if asserts || tries {
                ast.items.push(hidden_use("testreport", TEST_REPORT_ALIAS));
            }
            ast.items.push(hidden_use("testrun", TEST_RUNNER_ALIAS));
        }
        let mut resolved = self.resolve_uses(canon_path, &file_name, &ast)?;
        let file = &self.loaded[&file_module];
        for (name, &target) in &file.imports {
            match resolved.imports.get(name) {
                Some(&own) if own != target => {
                    let uses = |i: &&Item| matches!(&i.kind, ItemKind::Use { path, alias } if alias.as_ref().or(path.last()) == Some(name));
                    let at = ast.items.iter().find(uses).map_or(Span::default(), |i| i.span);
                    return Err(Diagnostic::new(at, &file_name, two_in_tests(name)));
                }
                _ => {
                    resolved.imports.insert(name.clone(), target);
                }
            }
        }
        for (name, sym) in &file.imported_symbols {
            resolved.imported_symbols.entry(name.clone()).or_insert_with(|| sym.clone());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.topo_order.push(id);
        self.loaded.insert(
            id,
            LoadedModule {
                id,
                file_id,
                name: "main".to_string(),
                path: canon_path.to_path_buf(),
                contents: self.loaded[&file_module].contents,
                embeds: self.loaded[&file_module].embeds.clone(),
                ast,
                imports: resolved.imports,
                imported_symbols: resolved.imported_symbols,
                replaced_symbol_imports: resolved.replaced_symbol_imports,
                relifts: resolved.relifts,
                source,
                tests_of: Some(file_module),
                dlls: HashMap::default(),
                own: true,
            },
        );
        Ok(id)
    }

    /// Load what the module's `use` items name, and say what each makes available.
    fn resolve_uses(&mut self, canon_path: &Path, file_name: &str, ast: &ModuleAst) -> Result<Resolved, Diagnostic> {
        let mut imports = HashMap::default();
        let mut imported_symbols = HashMap::default();
        let mut replaced_symbol_imports = Vec::new();
        let mut relifts = Vec::new();

        for item in &ast.items {
            if let ItemKind::Use { path, alias } = &item.kind {
                let Some((target_path, sym_opt)) = self.resolve_use_path(canon_path, path) else {
                    // The modules a folder has, by name.
                    let near = |dir: &Path, name: &str| {
                        let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
                        let names: Vec<String> = files.filter_map(|f| f.strip_suffix(".str").map(str::to_string)).collect();
                        crate::sema::did_you_mean(name, names.iter().map(String::as_str))
                    };
                    let why = match self.library_root(path) {
                        Some(None) => format!(
                            ": this toolchain's libraries were not found (set {} to the folder holding `std` and `kit`)",
                            locate::HOME_VAR
                        ),
                        Some(Some((root, _))) if !root.is_dir() => {
                            format!(": the library folder {} does not exist", locate::display(root))
                        }
                        Some(Some((root, _))) if path.len() == 2 => {
                            near(root, &path[1])
                        }
                        None if path.len() == 1 => canon_path.parent().map_or(String::new(), |dir| near(dir, &path[0])),
                        _ => String::new(),
                    };
                    return Err(Diagnostic::new(
                        item.span,
                        file_name,
                        format!("cannot resolve module '{}'{why}", path.join(".")),
                    ));
                };
                let target_mod_name = if sym_opt.is_some() {
                    path[..path.len() - 1].join(".")
                } else {
                    path.join(".")
                };
                let target_id =
                    self.load_file(&target_path, &target_mod_name, item.span, file_name, None)?;

                match sym_opt {
                    None => {
                        let local_name = alias
                            .clone()
                            .unwrap_or_else(|| path.last().unwrap().clone());
                        if imports.get(&local_name).is_some_and(|&prev| prev != target_id) {
                            return Err(Diagnostic::new(
                                item.span,
                                file_name,
                                format!(
                                    "'{}' already names another imported module; rename one with 'as'",
                                    local_name
                                ),
                            ));
                        }
                        imports.insert(local_name, target_id);
                        if item.vis == Visibility::Up {
                            relifts.push(Relift {
                                from_module: target_id,
                                symbol: None,
                                exported_as: None,
                                span: item.span,
                            });
                        }
                    }
                    Some(sym_name) => {
                        let local_name = alias.clone().unwrap_or_else(|| sym_name.clone());
                        if let Some(prev) = imported_symbols
                            .insert(local_name.clone(), (target_id, sym_name.clone(), item.span))
                            && (prev.0, prev.1.as_str()) != (target_id, sym_name.as_str()) {
                                replaced_symbol_imports.push((local_name.clone(), prev));
                            }
                        if item.vis == Visibility::Up {
                            relifts.push(Relift {
                                from_module: target_id,
                                symbol: Some(sym_name),
                                exported_as: Some(local_name),
                                span: item.span,
                            });
                        }
                    }
                }
            }
        }

        Ok(Resolved { imports, imported_symbols, replaced_symbol_imports, relifts })
    }
}

/// The file `embed(written)` in `source` names, which must be inside the folder `package`.
pub(crate) fn embed_path(source: &Path, package: &Path, written: &str) -> Result<PathBuf, String> {
    let package = locate::plain(&locate::identity(package).unwrap_or_else(|_| package.to_path_buf()));
    let written = crate::ast::text_said(written);
    let written = Path::new(&written);
    if written.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return Err(format!("the path of an embedded file is from the source file's folder, and {} is a full path", written.display()));
    }
    let joined = locate::plain(source.parent().unwrap_or(Path::new("."))).join(written);
    // `..` taken out by the names alone, so that a file that is not there can be named in full.
    let full = std::path::absolute(&joined).unwrap_or(joined);
    let outside = |at: &Path| format!("{} is outside the package, which is {}: a file is embedded from inside it", at.display(), package.display());
    if !full.starts_with(&package) {
        return Err(outside(&full));
    }
    let Ok(found) = locate::identity(&full) else {
        return Err(format!("there is no file {} to embed", full.display()));
    };
    if found.is_dir() {
        return Err(format!("{} is a folder: `embed` takes one file", full.display()));
    }
    // A link inside the package may lead out of it.
    let there = locate::plain(&found);
    if !there.starts_with(&package) {
        return Err(outside(&there));
    }
    Ok(found)
}

/// What is said of a name that the tests of a file import, and that is something else in the file.
pub(crate) fn two_in_tests(name: &str) -> String {
    format!("'{name}' is one thing in this file and another in its tests; rename one with 'as'")
}

/// What a module's `use` items make available.
struct Resolved {
    imports: HashMap<String, ModuleId>,
    imported_symbols: HashMap<String, (ModuleId, String, Span)>,
    replaced_symbol_imports: Vec<(String, (ModuleId, String, Span))>,
    relifts: Vec<Relift>,
}

/// `use std.<module> as <alias>`, under a name no source can write, added by the compiler.
fn hidden_use(module: &str, alias: &str) -> Item {
    Item {
        vis: Visibility::Local,
        kind: ItemKind::Use { path: vec!["std".to_string(), module.to_string()], alias: Some(alias.to_string()) },
        span: Span::default(),
        snode: None,
        test_only: false,
    }
}
