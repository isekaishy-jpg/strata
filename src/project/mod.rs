//! Projects: a folder with a `strata.toml`, holding one program or one kit.
//!
//! A program (`kind = "exe"`, `"gui"` or `"dll"`) builds to a file under a `build` folder, in
//! `release` or `debug`. A kit (`kind = "kit"`) is a library of modules for other code to
//! import: every module under its `src` folder, imported as `kit.<name>.<module>`. It has no
//! `main` and builds to no file, so building a kit checks it.
//!
//! Code from outside a package comes from three places, and a kit's name may be in only one:
//!
//! - the toolchain: the standard library and the shipped kits, always available;
//! - the workspace: a member kit is usable by the other members as it is on disk;
//! - the store: an installed kit, named with its exact version in `[dependencies]`.
//!
//! This layer turns a manifest into build requests and decides whether an output is still up to
//! date. It does not compile anything itself; see `driver`.

pub mod dlls;
pub mod files;
pub mod profile;
pub(crate) mod fresh;
mod manifest;
mod scaffold;
mod store;
mod turn;
mod workspace;

use crate::quick::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::diag::{Diagnostic, Errors};
use crate::driver::{self, BuildRequest, Product};
use crate::lexer::Lexer;
use crate::linker::shown::{Icon, Shown};
use crate::locate::{self, Entry, Libraries, Way};
use crate::parser::Parser;

pub use manifest::{Manifest, Package, TargetKind, check_kit_name, check_name};
pub use scaffold::{scaffold_kit, scaffold_megakit, scaffold_project};
pub use store::{Step, Store};
pub use turn::Turn;
pub use workspace::{Member, Workspace};

/// The name of a project's manifest file.
pub const MANIFEST_NAME: &str = "strata.toml";

/// How a project is built. `Debug` adds run-time checks and debug information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Release,
    Debug,
}

impl Mode {
    /// The name of the mode, which is also the name of its folder under `build`.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Release => "release",
            Mode::Debug => "debug",
        }
    }
}

/// Why a project could not be built or checked.
#[derive(Debug)]
pub enum ProjectError {
    /// Errors in the source, each with its place.
    Source(Errors),
    /// Anything else: a manifest that could not be read, a kit that is not installed, a file
    /// that could not be written.
    Other(String),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Source(errors) => errors.fmt(f),
            ProjectError::Other(message) => f.write_str(message),
        }
    }
}

impl From<Errors> for ProjectError {
    fn from(errors: Errors) -> Self {
        ProjectError::Source(errors)
    }
}

impl From<String> for ProjectError {
    fn from(message: String) -> Self {
        ProjectError::Other(message)
    }
}

/// What building a project did.
#[derive(Debug)]
pub enum Built {
    /// The output was already what a build would make; nothing was compiled.
    UpToDate { output: PathBuf },
    Rebuilt {
        output: PathBuf,
        bytes: usize,
        warnings: Vec<Diagnostic>,
    },
    /// A kit: its modules were checked and no file was made.
    Checked(Checked),
}

/// The result of checking a project.
#[derive(Debug)]
pub struct Checked {
    /// How many source files were checked as starting points.
    pub modules: usize,
    pub warnings: Vec<Diagnostic>,
    /// Whether nothing was checked now: a build found the kit as it was when last checked.
    pub up_to_date: bool,
}

#[derive(Debug, Clone)]
pub struct Project {
    /// The folder holding the manifest, as a full path in its plain form.
    pub root: PathBuf,
    pub package: Package,
    /// Installed kits this package uses: name and exact version.
    pub dependencies: Vec<(String, String)>,
    /// Kits it uses from the folder they are in (M326): name and folder.
    pub dev_dependencies: Vec<(String, PathBuf)>,
    /// Where this project's outputs go.
    pub build_dir: PathBuf,
    /// The kits of the workspace this project is a member of: each one's name and the folder
    /// its modules are in. Empty outside a workspace.
    pub workspace_kits: Vec<(String, PathBuf)>,
    /// The megakit this project is a member of (SPEC.md), if it is one's.
    pub megakit: Option<String>,
    /// Whether it is a kit that ships with the toolchain, or the folder of them all: its modules
    /// are in its own folder.
    pub shipped: bool,
}

/// The projects a command applies to, found from a folder.
pub struct Found {
    pub projects: Vec<Project>,
    /// Whether these are the members of a workspace, found from its root.
    pub workspace: bool,
}

/// Write the import library of the DLL `output` beside it, by which a C compiler's linker finds what the
/// DLL exports: nothing where that is nothing, as of a program.
pub(crate) fn write_import_library(output: &Path, exports: &[String]) -> Result<(), String> {
    let Some(name) = output.file_name().filter(|_| !exports.is_empty()) else { return Ok(()) };
    let library = output.with_extension("lib");
    let bytes = crate::linker::import_library(&name.to_string_lossy(), exports);
    fs::write(&library, bytes).map_err(|e| format!("failed to write {}: {e}", locate::display(&library)))
}

impl Project {
    /// The package's name as imports and messages give it: `<megakit>.<member>` for a megakit's
    /// member, its own name otherwise.
    pub fn shown_name(&self) -> String {
        match &self.megakit {
            Some(mega) if self.package.kind == TargetKind::Kit => format!("{mega}.{}", self.package.name),
            _ => self.package.name.clone(),
        }
    }

    /// The project whose manifest is at `manifest_path`.
    pub fn load(manifest_path: &Path) -> Result<Self, String> {
        let root = root_of(manifest_path)?;
        let manifest = Manifest::load(manifest_path)?;
        let Some(package) = manifest.package else {
            return Err(format!("{} has no [package] to build", locate::display(manifest_path)));
        };
        let dev = manifest.dev_dependencies.iter().map(|(name, folder)| (name.clone(), plain_folder(&root.join(folder)))).collect();
        Self::in_workspace(root, package, manifest.dependencies, dev)
    }

    fn in_workspace(root: PathBuf, package: Package, dependencies: Vec<(String, String)>, dev_dependencies: Vec<(String, PathBuf)>) -> Result<Self, String> {
        let mut dependencies = dependencies;
        let (build_dir, workspace_kits, megakit) = match Workspace::containing(&root)? {
            // Every member builds into the workspace's one build folder, in a folder of its own.
            Some(workspace) => {
                // A megakit's members use the outside kits it names, as one release does.
                for (n, v) in &workspace.dependencies {
                    match dependencies.iter().find(|(d, _)| d == n) {
                        Some((_, had)) if had != v => {
                            return Err(format!("kit {n} is wanted at {had} by {} and at {v} by megakit {}; a program has one version of a kit", package.name, workspace.megakit.clone().unwrap_or_default()));
                        }
                        Some(_) => {}
                        None => dependencies.push((n.clone(), v.clone())),
                    }
                }
                // The megakit's own manifest is the megakit, a member of nothing.
                let megakit = workspace.megakit.clone().filter(|_| package.kind != TargetKind::Megakit);
                (workspace.root.join("build").join(&package.name), workspace.kits(), megakit)
            }
            None => (root.join("build"), Vec::new(), None),
        };
        let shipped = package.kind == TargetKind::Kit
            && Libraries::find().is_some_and(|libs| {
                let kits = plain_folder(&libs.kit);
                plain_folder(&root) == kits || root.parent().is_some_and(|folder| plain_folder(folder) == kits)
            });
        Ok(Self {
            shipped,
            root,
            package,
            dependencies,
            dev_dependencies,
            build_dir,
            workspace_kits,
            megakit,
        })
    }

    /// The project that `start` is in: the nearest folder at or above it holding a manifest.
    pub fn find(start: &Path) -> Result<Option<Self>, String> {
        match nearest_manifest(start)? {
            Some(manifest_path) => Self::load(&manifest_path).map(Some),
            None => Ok(None),
        }
    }

    /// The project a file in `folder` is in. A workspace's own manifest, with no `[package]`, makes no
    /// project of the file.
    pub fn of_file_in(folder: &Path) -> Result<Option<Self>, String> {
        match nearest_manifest(folder)? {
            Some(manifest_path) if Manifest::load(&manifest_path)?.package.is_some() => Self::load(&manifest_path).map(Some),
            _ => Ok(None),
        }
    }

    /// The projects a command run in `start` applies to. In a workspace's root folder that is
    /// every member; anywhere else it is the one project `start` is in.
    pub fn find_all(start: &Path) -> Result<Option<Found>, String> {
        let Some(manifest_path) = nearest_manifest(start)? else {
            return Ok(None);
        };
        Self::load_all(&manifest_path).map(Some)
    }

    /// The folder builds go in for the project or workspace `start` is in, and the projects that
    /// build there.
    pub fn build_folder(start: &Path) -> Result<Option<(PathBuf, Vec<Project>)>, String> {
        let Some(manifest_path) = nearest_manifest(start)? else { return Ok(None) };
        let Found { projects, workspace } = Self::load_all(&manifest_path)?;
        let build = match projects.as_slice() {
            // A member of a workspace has a folder of its own in the workspace's.
            [only] if !workspace => only.build_dir.clone(),
            _ => root_of(&manifest_path)?.join("build"),
        };
        Ok(Some((build, projects)))
    }

    /// A file in `build`, the folder these projects build in, that is not a build's to remove: one of
    /// theirs, one that a program there was made from, or a source that no build put there.
    pub fn kept_in(build: &Path, projects: &[Self]) -> Option<PathBuf> {
        let named = projects.iter().flat_map(|p| {
            let files = p.package.files.iter().chain(&p.package.objects).map(|f| p.root.join(f));
            p.entry().into_iter().chain([p.src_dir(), p.root.join(MANIFEST_NAME)]).chain(files).collect::<Vec<_>>()
        });
        let theirs = |path: &PathBuf| path.exists() && locate::holds(build, path);
        if let Some(path) = named.into_iter().find(theirs) {
            return Some(path);
        }
        // Packs are copies, whole kits among them.
        let packs: Vec<PathBuf> = projects.iter().map(|p| p.build_dir.join("pack")).collect();
        let (mut folders, mut sources) = (vec![build.to_path_buf()], Vec::new());
        let mut placed: HashSet<PathBuf> = HashSet::default();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                // A link is removed, and not what it leads to.
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_dir() {
                    if !packs.contains(&path) {
                        folders.push(path);
                    }
                } else if let Some(output) = fresh::output_of(&path) {
                    if let Some(path) = fresh::files_read(&output).into_iter().find(theirs) {
                        return Some(path);
                    }
                    placed.extend(fresh::placed(&output).iter().map(|file| folder.join(file)));
                } else if kind.is_file() && (path.extension().is_some_and(|e| e.eq_ignore_ascii_case("str")) || entry.file_name() == MANIFEST_NAME) {
                    sources.push(path);
                }
            }
        }
        sources.into_iter().find(|path| !placed.contains(path))
    }

    /// The projects named by a manifest: the members if it is a workspace's, else its package.
    pub fn load_all(manifest_path: &Path) -> Result<Found, String> {
        let manifest = Manifest::load(manifest_path)?;
        if manifest.members.is_none() {
            return Ok(Found {
                projects: vec![Self::load(manifest_path)?],
                workspace: false,
            });
        }
        let root = root_of(manifest_path)?;
        let workspace = Workspace::load(&root, &manifest)?;
        let mut projects = Vec::new();
        for member in &workspace.members {
            projects.push(Self::load(&member.root.join(MANIFEST_NAME))?);
        }
        Ok(Found {
            projects,
            workspace: true,
        })
    }

    /// The file a program starts from. A kit has none.
    pub fn entry(&self) -> Option<PathBuf> {
        self.package.entry.as_ref().map(|entry| self.root.join(entry))
    }

    pub fn src_dir(&self) -> PathBuf {
        if self.shipped { self.root.clone() } else { self.root.join("src") }
    }

    /// The folder an import with no `std.` or `kit.` prefix is looked for in, after the
    /// importing file's own: the folder of the program's entry file. It is the same whichever
    /// file of the project a build starts from, so a file's tests see what the program sees.
    /// A kit has none: its modules are loaded by programs elsewhere, so each can count only on
    /// what is beside it.
    pub fn import_root(&self) -> Option<PathBuf> {
        self.entry()?.parent().map(Path::to_path_buf)
    }

    /// What this project builds to, if it builds to a file.
    fn product(&self) -> Option<Product> {
        match self.package.kind {
            TargetKind::Exe => Some(Product::Program),
            TargetKind::Gui => Some(Product::Windowed),
            TargetKind::Dll => Some(Product::Library {
                file_name: format!("{}.dll", self.package.name),
            }),
            TargetKind::Kit | TargetKind::Megakit => None,
        }
    }

    /// Where the output of a build in `mode` goes. A kit has no output.
    pub fn output(&self, mode: Mode) -> Option<PathBuf> {
        let extension = match self.package.kind {
            TargetKind::Exe | TargetKind::Gui => "exe",
            TargetKind::Dll => "dll",
            TargetKind::Kit | TargetKind::Megakit => return None,
        };
        Some(self.build_dir.join(mode.name()).join(format!("{}.{extension}", self.package.name)))
    }

    /// Where this project's code comes from: the toolchain's libraries (or `base`, if given),
    /// the kits of its workspace, and the installed kits it names with everything they need in
    /// turn. A kit's name may come from only one of the three. `None` when the toolchain's
    /// libraries were not found; the build then says so at the first import that needs them.
    pub fn libraries(&self, base: Option<Libraries>) -> Result<Option<Libraries>, String> {
        let Some(mut libraries) = base.or_else(Libraries::find) else {
            return Ok(None);
        };
        let who = &self.package.name;
        libraries.kits = self.workspace_kits.clone();
        // A kit's own modules import one another as `kit.<name>.<module>`, the way code that
        // uses the kit does, so the kit is one of its own kits: the one on disk here.
        let is_kit = self.package.kind == TargetKind::Kit;
        // A megakit's member is among the workspace's kits by its full name, `<megakit>.<member>`,
        // and by no other.
        if is_kit && !self.shipped && self.megakit.is_none() && !libraries.kits.iter().any(|(name, _)| name == who) {
            libraries.kits.push((who.clone(), self.src_dir()));
        }
        // Dev dependencies (M326): kits used from their folders, with the dev dependencies they
        // name in turn; the installed kits any of them needs join this package's own.
        let mut wanted = self.dependencies.clone();
        let mut todo: Vec<(String, PathBuf, String)> = self.dev_dependencies.iter().rev().map(|(n, f)| (n.clone(), f.clone(), who.clone())).collect();
        let mut dev_kits: Vec<String> = Vec::new();
        while let Some((name, folder, by)) = todo.pop() {
            let manifest_path = folder.join(MANIFEST_NAME);
            if !manifest_path.is_file() {
                return Err(format!("dev dependency {name} of {by}: {} holds no {MANIFEST_NAME}", locate::display(&folder)));
            }
            let manifest = Manifest::load(&manifest_path)?;
            let is_that_kit = manifest.package.as_ref().is_some_and(|p| p.kind == TargetKind::Kit && p.name == name);
            if !is_that_kit {
                return Err(format!("dev dependency {name} of {by}: {} does not hold kit {name}", locate::display(&manifest_path)));
            }
            let src = folder.join("src");
            let there = libraries.kits.iter().find(|(n, _)| *n == name).map(|(_, there)| there);
            let known = there.is_some_and(|there| same_file(there, &src));
            if known && (name == *who || dev_kits.contains(&name)) {
                continue;
            }
            // One known and not gone through is a member of this workspace: what it needs comes along.
            if let Some(there) = there.filter(|_| !known) {
                let what = if self.workspace_kits.iter().any(|(m, _)| *m == name) { "a member of this workspace".to_string() } else { format!("the kit in {}", locate::display(there)) };
                return Err(format!("kit {name} is a dev dependency of {by} ({}) and also {what}; it can be only one", locate::display(&folder)));
            }
            if !known {
                libraries.kits.push((name.clone(), src));
            }
            dev_kits.push(name.clone());
            for (n, v) in manifest.dependencies {
                match wanted.iter().find(|(w, _)| *w == n) {
                    Some((_, had)) if *had != v => {
                        return Err(format!("kit {n} is wanted at {had} and, by dev dependency {name}, at {v}; a program has one version of a kit"));
                    }
                    Some(_) => {}
                    None => wanted.push((n, v)),
                }
            }
            for (n, rel) in manifest.dev_dependencies.iter().rev() {
                todo.push((n.clone(), plain_folder(&folder.join(rel)), name.clone()));
            }
        }
        if !wanted.is_empty() {
            for (name, version, src) in Store::open()?.resolve(&wanted, who)? {
                if dev_kits.contains(&name) {
                    return Err(format!(
                        "kit {name} is a dev dependency, used from its folder, and also an installed kit ({name} {version}) that {who} depends on; it can be only one"
                    ));
                }
                if self.workspace_kits.iter().any(|(member, _)| *member == name) {
                    return Err(format!(
                        "kit {name} is a member of this workspace and also an installed kit ({name} {version}) that {who} depends on; it can be only one"
                    ));
                }
                if is_kit && name == *who {
                    return Err(format!(
                        "kit {who} is this kit and also an installed kit ({name} {version}) that it depends on; it can be only one"
                    ));
                }
                if self.megakit.as_ref() == Some(&name) {
                    return Err(format!("megakit {name} is the one {who} is a member of, and also an installed kit ({name} {version}); it can be only one"));
                }
                libraries.kits.push((name, src));
            }
        }
        if let Some(mega) = &self.megakit
            && libraries.kit.join(mega).is_dir()
        {
            return Err(format!("kit {mega} ships with the toolchain, so a megakit cannot have that name"));
        }
        for (name, _) in &libraries.kits {
            if libraries.kit.join(name).is_dir() {
                if is_kit && name == who {
                    return Err(format!("kit {name} ships with the toolchain, so this kit cannot have that name"));
                }
                return Err(format!(
                    "kit {name} ships with the toolchain, so another kit used by {who} cannot have that name"
                ));
            }
        }
        Ok(Some(libraries))
    }

    /// The request for building `entry` as `product` in `mode`.
    pub fn request(
        &self,
        entry: &Path,
        product: Product,
        mode: Mode,
        base: Option<Libraries>,
    ) -> Result<BuildRequest, String> {
        let debug = mode == Mode::Debug;
        Ok(BuildRequest {
            checks: debug,
            // What a project builds has its `.pdb` in either mode; a test program, which nobody is
            // handed, only with the checks.
            lines: product != Product::Tests,
            debug_info: (debug || product != Product::Tests).then(|| format!("{}.pdb", self.package.name)),
            libraries: self.libraries(base)?,
            root: self.import_root(),
            stack: self.package.stack,
            shown: if product == Product::Tests { None } else { Some(self.shown()?) },
            ..BuildRequest::new(entry, product)
        })
    }

    /// What Windows shows of what this project builds, its icon read.
    fn shown(&self) -> Result<Shown, String> {
        let icon = match &self.package.icon {
            Some(icon) => {
                let at = self.root.join(icon);
                let read = fs::read(&at).map_err(|e| e.to_string()).and_then(|bytes| Icon::read(&bytes));
                Some(read.map_err(|e| format!("{}: `icon`: {}: {e}", locate::display(&self.root.join(MANIFEST_NAME)), locate::plain(&at).display()))?)
            }
            None => None,
        };
        Ok(Shown {
            name: self.package.name.clone(),
            version: self.package.version_given.then(|| self.package.version.clone()),
            description: self.package.description.clone(),
            icon,
        })
    }

    /// The turn to build the project in `mode` and put its files beside it, held until it is dropped;
    /// `waiting` is called where another process is at it. A kit makes nothing, and needs none.
    pub fn turn(&self, mode: Mode, waiting: &mut dyn FnMut()) -> Option<Turn> {
        Turn::at(&self.output(mode)?, waiting)
    }

    /// Put the files that go with the program just built in `mode` beside it, and take away those an
    /// earlier build put there and that are no longer listed (`files`).
    pub fn place_files(&self, mode: Mode, base: Option<Libraries>) -> Result<files::Placed, String> {
        let Some(output) = self.output(mode) else { return Ok(files::Placed::default()) };
        files::place(&output, &self.root, &self.package.files, self.libraries(base)?.as_ref())
    }

    /// Build the project. `on_compile` is called if, and just before, anything is compiled, so
    /// that a caller can say so; an up-to-date project compiles nothing.
    pub fn build(
        &self,
        mode: Mode,
        base: Option<Libraries>,
        on_compile: &mut dyn FnMut(),
    ) -> Result<Built, ProjectError> {
        // One listed and not there stops the build before anything is made.
        files::listed_files(&self.root, &self.package.files)?;
        let (Some(product), Some(output), Some(entry)) = (self.product(), self.output(mode), self.entry()) else {
            // A kit builds to no file. That it was checked is recorded as a program's build is,
            // so that a build with nothing changed does not check it again (BUG 349).
            let libraries = self.libraries(base)?;
            let (request, modules) = self.check_request(libraries, false)?;
            let key = request.key();
            // Kept outside the project: a kit's build leaves no file in it.
            let home = locate::identity(&self.root).unwrap_or_else(|_| self.root.clone());
            let named = crate::module::content_hash(format!("{}\n{}", home.display(), mode.name()).as_bytes());
            let marker = std::env::temp_dir().join("strata-check-cache").join(format!("{}-{named:016x}.checked", self.package.name));
            if fresh::is_fresh(&marker, key) {
                fresh::mark_used(&marker);
                return Ok(Built::Checked(Checked { modules, warnings: Vec::new(), up_to_date: true }));
            }
            on_compile();
            let (checked, inputs) = self.run_check(&request, modules)?;
            let record = b"checked\n";
            let folder = marker.parent().expect("the marker is inside the cache folder");
            // Where the record cannot be written the kit is checked every time, and is no error.
            if fs::create_dir_all(folder).is_ok() && fs::write(&marker, record).is_ok() {
                fresh::prune(folder, fresh::KEPT_FOR, fresh::DAY);
                let _ = fresh::write(&marker, key, record, &inputs);
            }
            return Ok(Built::Checked(checked));
        };
        let request = self.request(&entry, product, mode, base)?;
        let key = request.key();
        // The debug information a build names goes beside the output (BUG 345); an
        // output whose `.pdb` is gone is built again, since nothing else would make it.
        let pdb_path = request.debug_info.as_ref().map(|name| output.with_file_name(name));
        if fresh::is_fresh(&output, key) && pdb_path.as_ref().is_none_or(|pdb| pdb.is_file()) {
            // Its import library is made from the DLL alone.
            if self.package.kind == TargetKind::Dll && !output.with_extension("lib").is_file() {
                let bytes = fs::read(&output).map_err(|e| format!("failed to read {}: {e}", locate::display(&output)))?;
                let exports: Vec<String> = crate::inspect::inspect_pe64(&bytes)?.exports.into_iter().map(|(name, _)| name).collect();
                write_import_library(&output, &exports)?;
            }
            return Ok(Built::UpToDate { output });
        }
        on_compile();
        let result = driver::build(&request)?;
        let bytes = result.bytes().expect("a program or library is always made");
        let folder = output.parent().expect("an output is inside the build folder");
        fs::create_dir_all(folder).map_err(|e| format!("failed to create {}: {e}", locate::display(folder)))?;
        fs::write(&output, bytes).map_err(|e| format!("failed to write {}: {e}", locate::display(&output)))?;
        if let (Some(pdb_path), driver::Output::Linked { link, .. }) = (&pdb_path, &result.output)
            && let Some(pdb) = &link.pdb_bytes
        {
            fs::write(pdb_path, pdb).map_err(|e| format!("failed to write {}: {e}", locate::display(pdb_path)))?;
        }
        if let driver::Output::Linked { link, .. } = &result.output {
            write_import_library(&output, &link.exports)?;
        }
        fresh::write(&output, key, bytes, &result.inputs)
            .map_err(|e| format!("failed to write {}: {e}", locate::display(&fresh::record_path(&output))))?;
        Ok(Built::Rebuilt {
            output,
            bytes: bytes.len(),
            warnings: result.warnings,
        })
    }

    /// Every source file under `src`, sorted. None when there is no `src` folder.
    pub fn modules(&self) -> Result<Vec<PathBuf>, String> {
        Self::files_under(&self.src_dir())
    }

    /// Every source file under `folder`, sorted. None when it is not there.
    fn files_under(folder: &Path) -> Result<Vec<PathBuf>, String> {
        fn collect(dir: &Path, way: &Way, out: &mut Vec<PathBuf>) -> Result<(), String> {
            let entries = fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", locate::display(dir)))?;
            for entry in entries.flatten() {
                let path = entry.path();
                match way.on(&entry) {
                    Entry::Folder(way) => collect(&path, &way, out)?,
                    Entry::File if path.extension().is_some_and(|e| e == "str") => out.push(path),
                    _ => {}
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        if folder.is_dir() {
            collect(folder, &Way::from(folder), &mut files)?;
        }
        files.sort();
        Ok(files)
    }

    /// Check the project and its tests without making anything. A program is checked from its entry
    /// file, with every other file that has tests. A kit has no single starting point, so every module
    /// under `src` is checked as one, and with them the files of `tests`.
    pub fn check(&self, base: Option<Libraries>) -> Result<Checked, ProjectError> {
        let (request, modules) = self.check_request(self.libraries(base)?, true)?;
        Ok(self.run_check(&request, modules)?.0)
    }

    fn check_with(&self, libraries: Option<Libraries>) -> Result<Checked, ProjectError> {
        let (request, modules) = self.check_request(libraries, false)?;
        Ok(self.run_check(&request, modules)?.0)
    }

    /// The request that checks the project, with its `tests` or without, and how many files it starts
    /// from.
    fn check_request(&self, libraries: Option<Libraries>, tests: bool) -> Result<(BuildRequest, usize), ProjectError> {
        let mut starts = match self.entry() {
            Some(entry) if tests => {
                let others = self.test_files()?.into_iter().filter(|file| !same_file(file, &entry));
                std::iter::once(entry.clone()).chain(others).collect()
            }
            Some(entry) => vec![entry],
            None => {
                let modules = self.modules()?;
                if modules.is_empty() {
                    return Err(format!("kit {} has no modules under {}", self.package.name, locate::display(&self.src_dir())).into());
                }
                modules
            }
        };
        let count = starts.len();
        if tests && self.entry().is_none() {
            starts.extend(self.test_files()?.into_iter().filter(|file| !starts.contains(file)).collect::<Vec<_>>());
        }
        let needs_main = self.package.kind.needs_main();
        // A kit's modules are loaded and checked together, each read and checked once however
        // many of the others import it: one check for each module, each loading what it
        // imports again, was the kit's modules squared (BUG 349).
        let request = BuildRequest {
            libraries,
            root: self.import_root(),
            also: starts[1..].to_vec(),
            ..BuildRequest::new(&starts[0], Product::Check { needs_main, tests })
        };
        Ok((request, count))
    }

    /// Check with `request`: what was found, and what was read to find it.
    fn run_check(&self, request: &BuildRequest, modules: usize) -> Result<(Checked, crate::module::Inputs), ProjectError> {
        let result = driver::build(request)?;
        let mut warnings: Vec<Diagnostic> = Vec::new();
        for warning in result.warnings {
            let seen = warnings.iter().any(|w| {
                (w.file_name.as_str(), w.span.line(), w.span.col(), w.message.as_str())
                    == (warning.file_name.as_str(), warning.span.line(), warning.span.col(), warning.message.as_str())
            });
            if !seen {
                warnings.push(warning);
            }
        }
        Ok((Checked { modules, warnings, up_to_date: false }, result.inputs))
    }

    /// The source files that hold tests: those under `src` and in `tests`, and the program's entry
    /// file wherever it is. Each is built and run as its own test program. A file that does not
    /// parse is included, so that running the tests reports it.
    pub fn test_files(&self) -> Result<Vec<PathBuf>, String> {
        Ok(self.counted_files(false)?.into_iter().map(|(file, _)| file).collect())
    }

    /// The files with tests, or with `benches` those that hold a `bench`, and how many each has
    /// (`tests_in`).
    pub fn counted_files(&self, benches: bool) -> Result<Vec<(PathBuf, Option<usize>)>, String> {
        let counted = self.sources()?.into_iter().map(|file| {
            let count = tests_in(&file, benches);
            (file, count)
        });
        Ok(counted.filter(|(_, count)| *count != Some(0)).collect())
    }

    /// Every source file: the modules, the suites in `tests`, and the program's entry file wherever it is.
    pub fn sources(&self) -> Result<Vec<PathBuf>, String> {
        let mut sources = self.modules()?;
        // The shipped kits' `tests` is among their modules.
        if !self.shipped {
            sources.extend(Self::files_under(&self.root.join("tests"))?);
        }
        // A manifest may put the entry file outside `src`; it is a source file all the same.
        if let Some(entry) = self.entry().filter(|entry| entry.is_file())
            && !sources.iter().any(|source| same_file(source, &entry))
        {
            sources.push(entry);
            sources.sort();
        }
        Ok(sources)
    }

    /// Write this package, with every installed kit it needs, into the new folder `out`, ready
    /// to hand to someone: they install it with `strata kit install`. The package must check
    /// using installed kits alone, since a kit of this workspace would not travel with it.
    /// Returns the kits packed into `out\deps`, as name and version.
    pub fn pack(&self, out: &Path, base: Option<Libraries>) -> Result<Vec<(String, String)>, ProjectError> {
        if let Some(mega) = &self.megakit {
            return Err(format!("{} is a member of megakit {mega} and is released with it, as {mega}.{}, not alone", self.package.name, self.package.name).into());
        }
        if self.package.kind == TargetKind::Megakit {
            return self.pack_megakit(out, base);
        }
        if let Some(listed) = dev_listed(&self.dev_dependencies) {
            return Err(format!(
                "{} has dev dependencies ({listed}), folders on this machine and no release: it is packed once each is a version in [dependencies]",
                self.package.name
            )
            .into());
        }
        if out.exists() && fs::read_dir(out).map(|mut entries| entries.next().is_some()).unwrap_or(true) {
            return Err(format!("{} already exists and is not empty", locate::display(out)).into());
        }
        let alone = Self {
            workspace_kits: Vec::new(),
            ..self.clone()
        };
        let (request, modules) = alone.check_request(alone.libraries(base)?, false)?;
        let (_, read) = alone.run_check(&request, modules).map_err(|e| {
            format!("{} does not check using installed kits alone, so it cannot be packed:\n{e}", self.package.name)
        })?;
        store::copy_kit(&self.root, out)?;
        // A program may start from a file outside `src`, with what that imports beside it, and has an icon.
        let own = read.files.iter().map(|(path, _)| locate::plain(path)).chain(self.package.icon.iter().map(|icon| self.root.join(icon)));
        for (from, within) in own.filter_map(|path| path.strip_prefix(&self.root).ok().map(Path::to_path_buf).map(|within| (path, within))) {
            let to = out.join(&within);
            if !to.exists() {
                let folder = to.parent().expect("a file is in a folder");
                fs::create_dir_all(folder).map_err(|e| format!("failed to create {}: {e}", locate::display(folder)))?;
                fs::copy(&from, &to).map_err(|e| format!("failed to copy {}: {e}", locate::display(&from)))?;
            }
        }
        if self.dependencies.is_empty() {
            return Ok(Vec::new());
        }
        Ok(Store::open()?.pack_dependencies(&self.dependencies, &self.package.name, out)?)
    }
}

impl Project {
    /// Pack a megakit (M336): each kit member's siblings and outside kits worked out from its
    /// imports, each member checked with only those, and the megakit written with them recorded,
    /// its kit members and, in `deps`, the outside kits it needs. Its programs stay behind.
    fn pack_megakit(&self, out: &Path, base: Option<Libraries>) -> Result<Vec<(String, String)>, ProjectError> {
        use crate::quick::BTreeSet;
        let mega = self.package.name.clone();
        if out.exists() && fs::read_dir(out).map(|mut entries| entries.next().is_some()).unwrap_or(true) {
            return Err(format!("{} already exists and is not empty", locate::display(out)).into());
        }
        let manifest_path = self.root.join(MANIFEST_NAME);
        let manifest = Manifest::load(&manifest_path)?;
        let workspace = Workspace::load(&self.root, &manifest)?;
        let kits: Vec<&workspace::Member> = workspace.members.iter().filter(|m| m.package.kind == TargetKind::Kit).collect();
        if kits.is_empty() {
            return Err(format!("megakit {mega} has no kit members to release").into());
        }
        // What the whole workspace sees: every member, and the outside kits.
        let all = self.libraries(base.clone())?.ok_or_else(|| "the toolchain's std was not found".to_string())?;
        let outside: Vec<(String, String, PathBuf)> = if self.dependencies.is_empty() { Vec::new() } else { Store::open()?.resolve(&self.dependencies, &mega)? };
        let plain = |p: &Path| locate::identity(p).map(|p| locate::plain(&p)).unwrap_or_else(|_| p.to_path_buf()).display().to_string().to_ascii_lowercase();
        let inside = |file: &str, dir: &Path| {
            let f = plain(Path::new(file));
            let d = plain(dir);
            f.starts_with(&format!("{}\\", d.trim_end_matches('\\')))
        };
        // Each member's direct siblings and outside kits, from what its modules load.
        let mut uses: Vec<(String, BTreeSet<String>, BTreeSet<String>)> = Vec::new();
        for m in &kits {
            let member = Project::load(&m.root.join(MANIFEST_NAME))?;
            let (mut siblings, mut kits_used) = (BTreeSet::new(), BTreeSet::new());
            for module in member.modules()? {
                let request = BuildRequest {
                    libraries: Some(all.clone()),
                    root: member.import_root(),
                    ..BuildRequest::new(&module, Product::Check { needs_main: false, tests: false })
                };
                let typed = driver::check_program(&request)?;
                for file in &typed.files {
                    for other in &kits {
                        if other.package.name != m.package.name && inside(file, &other.root.join("src")) {
                            siblings.insert(other.package.name.clone());
                        }
                    }
                    // One that a kit of these brings is that kit's to name (BUG 702).
                    for (name, _, src) in &outside {
                        let base = store::base_of(name);
                        if inside(file, src) && self.dependencies.iter().any(|(k, _)| store::base_of(k) == base) {
                            kits_used.insert(base.to_string());
                        }
                    }
                }
            }
            uses.push((m.package.name.clone(), siblings, kits_used));
        }
        // Each member alone, with only the siblings it reaches and the outside kits they import:
        // what a program taking that member gets.
        for (name, ..) in &uses {
            let mut closure: Vec<String> = vec![name.clone()];
            let mut i = 0;
            while i < closure.len() {
                if let Some((_, sib, _)) = uses.iter().find(|(n, ..)| *n == closure[i]) {
                    for s in sib {
                        if !closure.contains(s) {
                            closure.push(s.clone());
                        }
                    }
                }
                i += 1;
            }
            let needed: BTreeSet<String> = uses.iter().filter(|(n, ..)| closure.contains(n)).flat_map(|(_, _, k)| k.iter().cloned()).collect();
            let member_root = kits.iter().find(|m| m.package.name == *name).map(|m| m.root.clone()).expect("a member");
            let member = Project::load(&member_root.join(MANIFEST_NAME))?;
            let alone = Project {
                workspace_kits: member.workspace_kits.iter().filter(|(n, _)| closure.iter().any(|c| *n == format!("{mega}.{c}"))).cloned().collect(),
                dependencies: self.dependencies.iter().filter(|(k, _)| needed.contains(store::base_of(k))).cloned().collect(),
                ..member
            };
            if let Err(e) = alone.check_with(alone.libraries(base.clone())?) {
                return Err(format!("{mega}.{name} does not check with only the members and kits it imports, so the megakit cannot be packed:\n{e}").into());
            }
        }
        // The megakit as it travels.
        let list = |v: &BTreeSet<String>| v.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"));
        let mut text = format!("[package]\nname = \"{mega}\"\nversion = {}\nkind = \"megakit\"\n", quoted(&self.package.version));
        if let Some(l) = &self.package.license {
            text.push_str(&format!("license = {}\n", quoted(l)));
        }
        if let Some(d) = &self.package.description {
            text.push_str(&format!("description = {}\n", quoted(d)));
        }
        let names: Vec<String> = uses.iter().map(|(n, ..)| format!("\"{n}\"")).collect();
        text.push_str(&format!("\n[workspace]\nmembers = [{}]\n", names.join(", ")));
        if !self.dependencies.is_empty() {
            text.push_str("\n[dependencies]\n");
            for (k, v) in &self.dependencies {
                text.push_str(&format!("\"{k}\" = {}\n", quoted(v)));
            }
        }
        text.push_str("\n# Written by `strata kit pack`: the members and kits each member imports.\n[member-siblings]\n");
        for (n, sib, _) in &uses {
            text.push_str(&format!("{n} = [{}]\n", list(sib)));
        }
        text.push_str("\n[member-kits]\n");
        for (n, _, k) in &uses {
            text.push_str(&format!("{n} = [{}]\n", list(k)));
        }
        fs::create_dir_all(out).map_err(|e| format!("failed to create {}: {e}", locate::display(out)))?;
        fs::write(out.join(MANIFEST_NAME), text).map_err(|e| format!("failed to write {}: {e}", locate::display(out)))?;
        for m in &kits {
            store::copy_kit(&m.root, &out.join(&m.package.name))?;
        }
        if self.dependencies.is_empty() {
            return Ok(Vec::new());
        }
        Ok(Store::open()?.pack_dependencies(&self.dependencies, &mega, out)?)
    }
}

/// A folder in its plain form, resolved when it exists: `..` taken away, so two paths to one kit
/// compare equal.
fn plain_folder(folder: &Path) -> PathBuf {
    locate::identity(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// The names of `dev`, joined for a message; `None` when there are none.
pub fn dev_listed(dev: &[(String, PathBuf)]) -> Option<String> {
    (!dev.is_empty()).then(|| dev.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "))
}

/// Where code comes from for one source file, wherever it is: the libraries of the project it
/// is in, or the toolchain's alone if it is in none. Building, checking and linting a single
/// file all ask here, so each resolves an import exactly as a build of the project does.
///
/// A manifest that cannot be read, or a project whose kits cannot be found, is this file's error
/// as it is the project's (BUG 262): a file of the project sees what the project sees, or nothing
/// is built.
pub fn libraries_for(file: &Path) -> Result<Option<Libraries>, String> {
    let Some(folder) = locate::identity(file).ok().and_then(|file| file.parent().map(Path::to_path_buf)) else {
        return Ok(Libraries::find());
    };
    match Project::of_file_in(&folder)? {
        Some(project) => project.libraries(None),
        None => Ok(Libraries::find()),
    }
}

/// The import root (see [`Project::import_root`]) for one source file, wherever it is: that of
/// the project it is in. `None` outside a project and inside a kit, where the file's own folder
/// is the only place. A single file built, checked or linted on its own asks here, as it asks
/// [`libraries_for`], so that it resolves an import exactly as a build of the project does.
pub fn import_root_for(file: &Path) -> Option<PathBuf> {
    let folder = locate::identity(file).ok().and_then(|file| file.parent().map(Path::to_path_buf));
    let project = folder.and_then(|folder| Project::find(&folder).ok().flatten());
    project.and_then(|project| project.import_root())
}

/// Whether two paths are one file's.
fn same_file(a: &Path, b: &Path) -> bool {
    match (locate::identity(a), locate::identity(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The folder a manifest is in, as a full path in its plain form.
fn root_of(manifest_path: &Path) -> Result<PathBuf, String> {
    let dir = match manifest_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    locate::identity(dir)
        .map(|dir| locate::plain(&dir))
        .map_err(|e| format!("failed to open {}: {e}", dir.display()))
}

/// How many tests the source file `path` holds, the `bench` blocks among them, or of those alone:
/// `None` for one that does not parse.
pub fn tests_in(path: &Path, benches: bool) -> Option<usize> {
    let text = fs::read_to_string(path).ok()?;
    let name = path.display().to_string();
    let module = Lexer::new(&text, 0, &name).tokenize().and_then(|tokens| Parser::new(tokens, &name).parse_module()).ok()?;
    let wanted = |item: &&crate::ast::Item| matches!(item.kind, crate::ast::ItemKind::TestDef { bench, .. } if bench || !benches);
    Some(module.items.iter().filter(wanted).count())
}

/// The manifest of the nearest folder at or above `start` that has one.
pub(crate) fn nearest_manifest(start: &Path) -> Result<Option<PathBuf>, String> {
    let start = locate::identity(start)
        .map(|dir| locate::plain(&dir))
        .map_err(|e| format!("failed to open {}: {e}", start.display()))?;
    Ok(start.ancestors().map(|dir| dir.join(MANIFEST_NAME)).find(|path| path.is_file()))
}

/// What kind of project `file` belongs to as a starting point: the kind of the program it is
/// the entry of, or `Kit` for a module of a kit. `None` for any other file. Only a program's
/// entry needs a `main`.
pub fn entry_project_kind(file: &Path) -> Option<TargetKind> {
    let file = locate::identity(file).ok()?;
    let project = Project::find(file.parent()?).ok()??;
    match project.entry() {
        Some(entry) => (locate::identity(&entry).ok()? == file).then_some(project.package.kind),
        None => {
            let src = locate::identity(&project.src_dir()).ok()?;
            file.starts_with(&src).then_some(TargetKind::Kit)
        }
    }
}
