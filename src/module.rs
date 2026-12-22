use crate::quick::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{Item, ItemKind, ModuleAst, Visibility};
use crate::diag::{Diagnostic, Span};
use crate::lexer::Lexer;
use crate::locate::{self, Libraries};
use crate::parser::Parser;

/// The name a test program's entry module gives `std.testrun`: not one a source file can write.
pub const TEST_RUNNER_ALIAS: &str = "$testrun";
/// The name under which a `--debug` program's entry module imports `std.trace`, which writes
/// the stack when the program stops.
pub const TRACE_ALIAS: &str = "$trace";

/// The name a module outside `std` gives `std.assertion`, which a failed `assert` there calls to
/// say what it compared.
pub const ASSERT_ALIAS: &str = "$assert";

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
    /// [`content_hash`] of the text it was read from, when it was read here.
    pub contents: Option<u64>,
    pub ast: ModuleAst,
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
    /// Whether the build is a `--debug` one: the value of `debug_build()`, in constants too.
    pub debug_build: bool,
    /// Leave a value nothing in the program uses unworked: for a program to be built.
    pub used_only: bool,
    /// `std.reflect`, when it is loaded: known by its place in `std`, not by its file's name.
    pub reflect: Option<ModuleId>,
}

/// What a program was loaded from: enough to tell later whether loading it again would give the
/// same program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inputs {
    /// Every source file read, with [`content_hash`] of its contents, in the order first read.
    pub files: Vec<(PathBuf, u64)>,
    /// Every place an import was looked for and not found, sorted. A file appearing at one of
    /// these would change what an import means without changing any file in `files`.
    pub missed: Vec<PathBuf>,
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

pub struct ModuleLoader<'a> {
    buffers: HashMap<PathBuf, &'a str>,
    root_dir: PathBuf,
    /// Where `std.*` and `kit.*` resolve. `None` when this toolchain's libraries were not found.
    libs: Option<Libraries>,
    path_to_id: HashMap<PathBuf, ModuleId>,
    loaded: HashMap<ModuleId, LoadedModule>,
    topo_order: Vec<ModuleId>,
    visiting: Vec<(PathBuf, String)>,
    visited: HashSet<PathBuf>,
    next_id: ModuleId,
    read: Vec<(PathBuf, u64)>,
    missed: Vec<PathBuf>,
    /// A test program: the entry module imports `std.testrun`, which runs its tests.
    test_runner: bool,
    trace: bool,
    /// `std.reflect`'s module, once loaded.
    reflect: Option<ModuleId>,
    /// The test entry's tests, set aside while the rest of its file loads: its module's id, the
    /// test items, and whether the file has an `assert`.
    set_aside: Option<(ModuleId, ModuleAst, bool)>,
    /// Files to load with the entry file, and those of them loaded.
    more: Vec<PathBuf>,
    beside: Vec<PathBuf>,
    /// The test entry's file: its tests are set aside when it loads.
    test_entry: Option<PathBuf>,
}

impl<'a> ModuleLoader<'a> {
    /// Load a `--debug` program: its entry module imports `std.trace` (under a name no source
    /// can write), through which the program stops.
    pub fn with_trace(mut self) -> Self {
        self.trace = true;
        self
    }

    /// Load the program as a test program: its entry module imports `std.testrun` (under a
    /// name no source can write), whose `run` the compiler's test `main` calls.
    pub fn with_test_runner(mut self) -> Self {
        self.test_runner = true;
        self
    }

    pub(crate) fn with_buffers(mut self, buffers: HashMap<PathBuf, &'a str>) -> Self {
        self.buffers = buffers;
        self
    }

    fn available_path(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(canon) = locate::identity(path) {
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
            loaded: HashMap::default(),
            topo_order: Vec::new(),
            visiting: Vec::new(),
            visited: HashSet::default(),
            next_id: 0,
            read: Vec::new(),
            missed: Vec::new(),
            test_runner: false,
            trace: false,
            reflect: None,
            set_aside: None,
            test_entry: None,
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
        let canon = locate::identity(entry_file).map_err(|e| {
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
        let entry_id = if self.test_runner {
            // The rest of the file is named as an import would name it, so that a library
            // module's tests reach what the compiler knows by that name (`fmt.write`).
            self.test_entry = Some(path.to_path_buf());
            let name = self.library_name(path).unwrap_or_else(|| "main".to_string());
            let file_id = self.load_file(path, &name, Span::default(), "", ast)?;
            self.load_reflect()?;
            self.load_tests(path, file_id)?
        } else {
            let id = self.load_file(path, "main", Span::default(), "", ast)?;
            for file in std::mem::take(&mut self.more) {
                let canon = locate::identity(&file).map_err(|e| {
                    Diagnostic::new(Span::default(), file.display().to_string(), format!("failed to open source file: {e}"))
                })?;
                let name = canon.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "main".to_string());
                self.load_file(&canon, &name, Span::default(), "", None)?;
                self.beside.push(canon);
            }
            self.load_reflect()?;
            id
        };
        // The program's own modules: the entry, the files loaded beside it, and those in the
        // program's folder that no library names.
        let root = locate::identity(&self.root_dir).unwrap_or_else(|_| self.root_dir.clone());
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
            },
            debug_build: false,
            used_only: false,
            reflect: self.reflect.map(|id| old_to_new[&id]),
        })
    }

    /// `std.reflect`, read after the program's own modules when none imports it, so that their
    /// numbers, which their functions' names carry, are what they would be without it. The
    /// checker checks it only when the program needs it (`type_info`, `==` on a record), from
    /// wherever it is needed; it imports nothing, so nothing in the program comes after it.
    fn load_reflect(&mut self) -> Result<(), Diagnostic> {
        if let Some(libs) = &self.libs
            && let Ok(reflect) = locate::identity(&libs.std.join("reflect.str"))
            && !self.path_to_id.contains_key(&reflect)
        {
            self.load_file(&reflect, "reflect", Span::default(), "", None)?;
        }
        Ok(())
    }

    /// The name an import gives a file of `std` or a kit (`std.fmt`, `kit.crypto.jwt`), if it is one.
    fn library_name(&self, path: &Path) -> Option<String> {
        let libs = self.libs.as_ref()?;
        let named = |root: &Path, prefix: &str| -> Option<String> {
            let root = locate::identity(root).ok()?;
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
        if segments.len() < 2 {
            return None;
        }
        let libs = self.libs.as_ref();
        match segments[0].as_str() {
            "std" => Some(libs.map(|l| (l.std.as_path(), 1))),
            // A kit of the workspace or the store is a folder of its own; a shipped kit is a
            // folder inside the toolchain's.
            // A megakit's member is a kit named `<megakit>.<member>` (SPEC.md), its modules
            // `kit.<megakit>.<member>.<module>`.
            "kit" => Some(libs.map(|l| {
                let member = (segments.len() >= 4).then(|| format!("{}.{}", segments[1], segments[2]));
                match member.and_then(|m| l.kits.iter().find(|(name, _)| *name == m)) {
                    Some((_, modules)) => (modules.as_path(), 3),
                    None => match l.kits.iter().find(|(name, _)| *name == segments[1]) {
                        Some((_, modules)) if segments.len() >= 3 => (modules.as_path(), 2),
                        _ => (l.kit.as_path(), 1),
                    },
                }
            })),
            _ => None,
        }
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
        let mut contents = None;
        let mut ast = match input {
            Some(ast) => ast,
            None => {
                let disk;
                let src = if let Some(buffer) = self.buffers.get(canon_path) {
                    *buffer
                } else {
                    disk = fs::read_to_string(canon_path).map_err(|e|
                        Diagnostic::new(import_span, &file_name, format!("failed to read file: {e}")))?;
                    &disk
                };
                let hash = content_hash(src.as_bytes());
                self.read.push((canon_path.to_path_buf(), hash));
                contents = Some(hash);
                let tokens = Lexer::new(src, id, &file_name).tokenize()?;
                asserts = tokens.windows(2).any(|pair| {
                    matches!(&pair[0].kind, crate::lexer::TokenKind::Ident(name) if name == "assert")
                        && matches!(pair[1].kind, crate::lexer::TokenKind::LParen)
                });
                Parser::new(tokens, &file_name).with_source(src).parse_module()?
            }
        };
        // A file's tests are built only in its own test build (REFERENCE.md §11), in a module of
        // their own that comes after everything else: set aside here, made by `load_tests`.
        let test_entry = self.test_entry.as_deref() == Some(canon_path);
        if ast.items.iter().any(ModuleAst::is_test_item) {
            if test_entry {
                let tests = ast.clone().keep_items(ModuleAst::is_test_item);
                self.set_aside = Some((id, ModuleAst { snodes: Vec::new(), extern_blocks: Vec::new(), ..tests }, asserts));
            }
            ast = ast.keep_items(|item| !ModuleAst::is_test_item(item));
        } else if test_entry {
            self.set_aside = Some((id, ModuleAst { items: Vec::new(), snodes: Vec::new(), extern_blocks: Vec::new() }, asserts));
        }
        // A module of the program's own, not `std`'s, that has an `assert` imports what its asserts
        // call when they fail; `std` keeps to the plain message, so that nothing in it depends on
        // the helper.
        let needs_helper = asserts
            && self
                .libs
                .as_ref()
                .and_then(|libs| locate::identity(&libs.std).ok())
                .is_some_and(|std_dir| !canon_path.starts_with(&std_dir));
        // `std.reflect` itself, known by its place in `std`.
        let std_reflect = self
            .libs
            .as_ref()
            .and_then(|libs| locate::identity(&libs.std.join("reflect.str")).ok())
            .is_some_and(|reflect| reflect == canon_path);
        if std_reflect {
            self.reflect = Some(id);
        }
        // Added at the end: an `snode` names its members by their place among the items.
        if needs_helper {
            ast.items.push(hidden_use("assertion", ASSERT_ALIAS));
        }
        if self.trace && mod_name == "main" && !test_entry {
            ast.items.push(hidden_use("trace", TRACE_ALIAS));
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
                ast,
                imports: resolved.imports,
                imported_symbols: resolved.imported_symbols,
                replaced_symbol_imports: resolved.replaced_symbol_imports,
                relifts: resolved.relifts,
                tests_of: None,
                own: false,
            },
        );

        Ok(id)
    }

    /// The module of the test entry's tests (REFERENCE.md §11): the items `load_file` set aside,
    /// after every other module, so that they may import modules that import their file. It
    /// carries the file's imports, and sema gives it the file's items, private ones too.
    fn load_tests(&mut self, canon_path: &Path, file_module: ModuleId) -> Result<ModuleId, Diagnostic> {
        let (file_id, mut ast, asserts) = self.set_aside.take().expect("the test entry's tests were set aside");
        let file_name = canon_path.display().to_string();
        // Its asserts explain themselves even in a file of `std`: nothing imports this module, so
        // the helper's own imports make no cycle.
        if asserts {
            ast.items.push(hidden_use("assertion", ASSERT_ALIAS));
        }
        if self.trace {
            ast.items.push(hidden_use("trace", TRACE_ALIAS));
        }
        ast.items.push(hidden_use("testrun", TEST_RUNNER_ALIAS));
        let mut resolved = self.resolve_uses(canon_path, &file_name, &ast)?;
        let file = &self.loaded[&file_module];
        for (name, &target) in &file.imports {
            match resolved.imports.get(name) {
                Some(&own) if own != target => {
                    return Err(Diagnostic::new(
                        Span::default(),
                        &file_name,
                        format!("'{name}' names one module in the file and another in its tests; rename one with 'as'"),
                    ));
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
                ast,
                imports: resolved.imports,
                imported_symbols: resolved.imported_symbols,
                replaced_symbol_imports: resolved.replaced_symbol_imports,
                relifts: resolved.relifts,
                tests_of: Some(file_module),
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
                    let why = match self.library_root(path) {
                        Some(None) => format!(
                            ": this toolchain's libraries were not found (set {} to the folder holding `std` and `kit`)",
                            locate::HOME_VAR
                        ),
                        Some(Some((root, _))) if !root.is_dir() => {
                            format!(": the library folder {} does not exist", locate::display(root))
                        }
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
