//! The kit store: where installed kits live.
//!
//! The store is a folder of the user's own, `kitstore\<name>\<version>\`, each holding one kit:
//! its manifest and its `src` folder. A package uses an installed kit by naming it and its exact
//! version in `[dependencies]`.
//!
//! A kit is handed to someone as a folder carrying everything it needs in `deps`, laid out like
//! the store: `deps\<name>\<version>\`. Installing copies what the store does not have yet;
//! packing produces such a folder. Neither runs any code.
//!
//! Two rules keep a version meaning one thing: an installed version is never replaced, and an
//! install that would leave anything in the store without something it needs is refused whole.

use crate::quick::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use super::MANIFEST_NAME;
use super::manifest::{Manifest, TargetKind};
use super::turn::Turn;
use crate::locate::{self, Entry, Libraries, Way};

pub struct Store {
    pub root: PathBuf,
}

/// What an install did with one kit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Installed { name: String, version: String },
    /// The store already holds this version with the same contents.
    AlreadyInstalled { name: String, version: String },
}

/// A kit waiting to be installed.
struct Incoming {
    name: String,
    version: String,
    dir: PathBuf,
    dependencies: Vec<(String, String)>,
}

impl Store {
    /// The user's store.
    pub fn open() -> Result<Self, String> {
        match locate::kit_store() {
            Some(root) => Ok(Self { root }),
            None => Err(format!(
                "there is nowhere to keep installed kits: set {} to a folder for them",
                locate::STORE_VAR
            )),
        }
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Where a version of a kit is, or would be.
    pub fn kit_dir(&self, name: &str, version: &str) -> PathBuf {
        self.root.join(name).join(version)
    }

    fn has(&self, name: &str, version: &str) -> bool {
        self.kit_dir(name, version).join(MANIFEST_NAME).is_file()
    }

    /// Where a version of a kit that `by` uses is, which is an error where it is not installed.
    fn installed_dir(&self, name: &str, version: &str, by: &str) -> Result<PathBuf, String> {
        let dir = self.kit_dir(name, version);
        if self.has(name, version) {
            Ok(dir)
        } else {
            Err(format!("kit {name} {version}, used by {by}, is not installed (looked in {})", locate::display(&dir)))
        }
    }

    /// Every installed kit, as name and version, sorted.
    pub fn installed(&self) -> Vec<(String, String)> {
        let mut kits = Vec::new();
        for name in subfolders(&self.root) {
            for version in subfolders(&self.root.join(&name)) {
                if self.has(&name, &version) {
                    kits.push((name.clone(), version));
                }
            }
        }
        kits
    }

    /// Take an installed kit away: `version` of it, or the only one there is. Gives the version.
    pub fn remove(&self, name: &str, version: Option<&str>) -> Result<String, String> {
        let _turn = Turn::at(&self.root, &mut || {});
        let there: Vec<String> = self.installed().into_iter().filter(|(n, _)| n == name).map(|(_, v)| v).collect();
        let version = match (version, there.as_slice()) {
            (_, []) => return Err(format!("no kit named {name} is installed (looked in {})", locate::display(&self.root))),
            (Some(wanted), versions) if versions.iter().any(|v| v == wanted) => wanted.to_string(),
            (Some(wanted), versions) => return Err(format!("kit {name} {wanted} is not installed; there is: {}", versions.join(", "))),
            (None, [only]) => only.clone(),
            (None, versions) => return Err(format!("several versions of kit {name} are installed: {}; name the one to remove", versions.join(", "))),
        };
        let dir = self.kit_dir(name, &version);
        fs::remove_dir_all(&dir).map_err(|e| format!("failed to remove {}: {e}", locate::display(&dir)))?;
        // The kit's own folder goes with its last version.
        let _ = fs::remove_dir(self.root.join(name));
        Ok(version)
    }

    /// Everything `wanted` needs from the store, itself included: each kit's name, version and
    /// the folder its modules are in. `by` names who wants them, for messages. A program has
    /// one version of a kit, so two different versions of one kit are an error naming both.
    ///
    /// A megakit (M336) gives its members as kits named `<megakit>.<member>`: all of them for
    /// `strata3d = "2.0"`, and for `"strata3d.math" = "2.0"` the member and the siblings it
    /// imports, as its packed manifest records, with only the outside kits those import. A
    /// member has no version but its megakit's, so the one-version rule is the megakit's.
    pub fn resolve(&self, wanted: &[(String, String)], by: &str) -> Result<Vec<(String, String, PathBuf)>, String> {
        let mut versions: Vec<(String, String, String)> = Vec::new();
        let mut found: Vec<(String, String, PathBuf)> = Vec::new();
        let mut queue: VecDeque<(String, String, String)> =
            wanted.iter().map(|(name, version)| (name.clone(), version.clone(), by.to_string())).collect();
        // Looked at once each: kits may need each other in a ring.
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        while let Some((name, version, by)) = queue.pop_front() {
            if !seen.insert((name.clone(), version.clone())) {
                continue;
            }
            let (base, member) = match name.split_once('.') {
                Some((b, m)) => (b.to_string(), Some(m.to_string())),
                None => (name.clone(), None),
            };
            match versions.iter().find(|(n, ..)| *n == base) {
                Some((_, other, other_by)) if *other != version => {
                    return Err(format!(
                        "{by} uses kit {name} {version}, but {other_by} uses {base} {other}; a program has one version of a kit"
                    ));
                }
                Some(_) => {}
                None => versions.push((base.clone(), version.clone(), by.clone())),
            }
            let dir = self.installed_dir(&base, &version, &by)?;
            let manifest = Manifest::load(&dir.join(MANIFEST_NAME))?;
            let Some(package) = manifest.package.as_ref().filter(|p| p.name == base && p.version == version) else {
                return Err(format!("{} does not hold kit {base} {version}", locate::display(&dir)));
            };
            let user = format!("kit {name} {version}");
            match package.kind {
                TargetKind::Kit => {
                    if member.is_some() {
                        return Err(format!("{by} uses {name}, but {base} {version} is a kit, not a megakit with members"));
                    }
                    if found.iter().any(|(n, ..)| *n == base) {
                        continue;
                    }
                    for (dep, dep_version) in &manifest.dependencies {
                        queue.push_back((dep.clone(), dep_version.clone(), user.clone()));
                    }
                    found.push((base, version, dir.join("src")));
                }
                TargetKind::Megakit => {
                    let members: Vec<String> =
                        manifest.members.iter().flatten().map(|m| m.to_string_lossy().replace('\\', "/")).collect();
                    let take: Vec<String> = match &member {
                        None => members.clone(),
                        Some(m) => {
                            if !members.contains(m) {
                                return Err(format!("{by} uses {name}, but megakit {base} {version} has no member {m}"));
                            }
                            siblings_of(&manifest, m)
                        }
                    };
                    let mut outside: BTreeSet<String> = BTreeSet::new();
                    for m in &take {
                        match (&member, manifest.member_kits.iter().find(|(n, _)| n == m)) {
                            (Some(_), Some((_, kits))) => outside.extend(kits.iter().cloned()),
                            _ => outside.extend(manifest.dependencies.iter().map(|(k, _)| base_of(k).to_string())),
                        }
                        let full = format!("{base}.{m}");
                        if !found.iter().any(|(n, ..)| *n == full) {
                            found.push((full, version.clone(), dir.join(m).join("src")));
                        }
                    }
                    for kit in outside {
                        // What is recorded is the kit; `[dependencies]` may name members of it, one or more (BUG 700).
                        let named = manifest.dependencies.iter().filter(|(k, _)| base_of(k) == kit);
                        let before = queue.len();
                        queue.extend(named.map(|(k, v)| (k.clone(), v.clone(), user.clone())));
                        if queue.len() == before {
                            return Err(format!("{} records that a member uses kit {kit}, which its [dependencies] do not name", locate::display(&dir)));
                        }
                    }
                }
                _ => return Err(format!("{} does not hold kit {base} {version}", locate::display(&dir))),
            }
        }
        Ok(found)
    }

    /// Install the kit in `folder`, and every kit in its `deps` folder, that the store does not
    /// hold yet. For a program, only what is in its `deps` folder. Nothing is copied unless
    /// everything can be: see the module's rules.
    pub fn install(&self, folder: &Path, libraries: Option<&Libraries>) -> Result<Vec<Step>, String> {
        let manifest_path = folder.join(MANIFEST_NAME);
        if !manifest_path.is_file() {
            return Err(format!("{} holds no {MANIFEST_NAME}", locate::display(folder)));
        }
        let manifest = Manifest::load(&manifest_path)?;
        let Some(package) = manifest.package.clone() else {
            return Err(format!("{} has no [package] to install", locate::display(&manifest_path)));
        };
        let dev: Vec<(String, PathBuf)> = manifest.dev_dependencies.clone();
        if let Some(listed) = super::dev_listed(&dev) {
            return Err(format!(
                "{} has dev dependencies ({listed}), folders on this machine and no release: it is installed once each is a version in [dependencies]",
                package.name
            ));
        }

        // What arrives: the kits in `deps`, then the kit itself.
        let mut incoming: Vec<Incoming> = Vec::new();
        let deps = folder.join("deps");
        for name in subfolders(&deps) {
            for version in subfolders(&deps.join(&name)) {
                let dir = deps.join(&name).join(&version);
                let inner = Manifest::load(&dir.join(MANIFEST_NAME))?;
                let is_that_kit = inner
                    .package
                    .as_ref()
                    .is_some_and(|p| matches!(p.kind, TargetKind::Kit | TargetKind::Megakit) && p.name == name && p.version == version);
                if !is_that_kit {
                    return Err(format!("{} does not hold kit {name} {version}", locate::display(&dir)));
                }
                if inner.package.as_ref().is_some_and(|p| p.kind == TargetKind::Megakit) && !packed_megakit(&inner) {
                    return Err(refuse_unpacked(&name, &dir));
                }
                if dir.join("deps").exists() {
                    return Err(format!(
                        "{} carries a deps folder of its own; everything a kit needs sits side by side in one deps folder",
                        locate::display(&dir)
                    ));
                }
                incoming.push(Incoming {
                    name: name.clone(),
                    version,
                    dir,
                    dependencies: inner.dependencies,
                });
            }
        }
        if package.kind == TargetKind::Megakit && !packed_megakit(&manifest) {
            return Err(refuse_unpacked(&package.name, folder));
        }
        if matches!(package.kind, TargetKind::Kit | TargetKind::Megakit) {
            incoming.push(Incoming {
                name: package.name.clone(),
                version: package.version.clone(),
                dir: folder.to_path_buf(),
                dependencies: manifest.dependencies.clone(),
            });
        }
        if incoming.is_empty() {
            return Err(format!(
                "nothing to install: {} is a program and has no deps folder",
                locate::display(folder)
            ));
        }

        // From here on what the store holds is looked at, and then added to.
        let _turn = Turn::at(&self.root, &mut || {});

        // One folder holds one kit, and the names of folders do not tell capitals from small letters.
        let installed = self.installed();
        for (at, kit) in incoming.iter().enumerate() {
            let before = incoming[..at].iter().map(|k| (&k.name, &k.version));
            if before.clone().any(|(name, version)| *name == kit.name && *version == kit.version) {
                return Err(format!(
                    "the deps folder of {} holds {} {}, the kit it belongs to; nothing was installed",
                    locate::display(folder),
                    kit.name,
                    kit.version
                ));
            }
            let mut others = before.chain(installed.iter().map(|(name, version)| (name, version)));
            if let Some((other, _)) = others.find(|(name, _)| **name != kit.name && name.eq_ignore_ascii_case(&kit.name)) {
                return Err(format!(
                    "kits {} and {other} differ only in capitals, and Windows would keep them in one folder: one of them needs another name. Nothing was installed",
                    kit.name
                ));
            }
        }
        for kit in &incoming {
            if libraries.is_some_and(|libs| libs.kit.join(&kit.name).is_dir()) {
                return Err(format!(
                    "{} is a kit that ships with the toolchain; an installed kit cannot take its name",
                    kit.name
                ));
            }
        }

        // Everything arriving, and the package itself, must find what it needs; a member of a
        // megakit is found with its megakit.
        let available = |name: &str, version: &str| {
            let name = base_of(name);
            incoming.iter().any(|k| k.name == name && k.version == version) || self.has(name, version)
        };
        let mut users: Vec<(String, &[(String, String)])> =
            incoming.iter().map(|k| (format!("kit {} {}", k.name, k.version), k.dependencies.as_slice())).collect();
        if !matches!(package.kind, TargetKind::Kit | TargetKind::Megakit) {
            users.push((package.name.clone(), manifest.dependencies.as_slice()));
        }
        for (user, needs) in &users {
            for (name, version) in needs.iter() {
                if !available(name, version) {
                    return Err(format!(
                        "{user} needs kit {name} {version}, which is neither in the deps folder nor installed; nothing was installed"
                    ));
                }
            }
        }

        // An installed version is never replaced.
        let mut steps = Vec::new();
        for kit in &incoming {
            let installed = self.kit_dir(&kit.name, &kit.version);
            if !self.has(&kit.name, &kit.version) {
                steps.push((kit, true));
            } else if kit_files(&kit.dir)? == kit_files(&installed)? {
                steps.push((kit, false));
            } else {
                return Err(format!(
                    "kit {} {} is already installed with different contents; an installed version is never replaced, so give the changed kit a new version. Nothing was installed",
                    kit.name, kit.version
                ));
            }
        }

        let mut done = Vec::new();
        for (kit, copy) in steps {
            let (name, version) = (kit.name.clone(), kit.version.clone());
            if !copy {
                done.push(Step::AlreadyInstalled { name, version });
                continue;
            }
            // Copied under another name first, so a kit is never seen half installed.
            let target = self.kit_dir(&name, &version);
            let staging = self.root.join(&name).join(format!(".installing-{}", std::process::id()));
            let _ = fs::remove_dir_all(&staging);
            let moved = copy_kit(&kit.dir, &staging)
                .and_then(|()| fs::rename(&staging, &target).map_err(|e| format!("failed to install {}: {e}", locate::display(&target))));
            if let Err(e) = moved {
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
            done.push(Step::Installed { name, version });
        }
        Ok(done)
    }

    /// Copy the kits that `dependencies` need from the store into `out\deps`. A megakit travels
    /// whole, whichever of its members are used, and so with all that any member needs: what is
    /// installed needs everything it names (BUG 701). Returns what was copied, as name and version.
    pub fn pack_dependencies(&self, dependencies: &[(String, String)], by: &str, out: &Path) -> Result<Vec<(String, String)>, String> {
        self.resolve(dependencies, by)?;
        let mut packed: Vec<(String, String)> = Vec::new();
        let mut queue: VecDeque<(String, String, String)> =
            dependencies.iter().map(|(name, version)| (base_of(name).to_string(), version.clone(), by.to_string())).collect();
        while let Some((name, version, by)) = queue.pop_front() {
            if packed.iter().any(|(n, v)| *n == name && *v == version) {
                continue;
            }
            let dir = self.installed_dir(&name, &version, &by)?;
            copy_kit(&dir, &out.join("deps").join(&name).join(&version))?;
            let user = format!("kit {name} {version}");
            for (dep, dep_version) in Manifest::load(&dir.join(MANIFEST_NAME))?.dependencies {
                queue.push_back((base_of(&dep).to_string(), dep_version, user.clone()));
            }
            packed.push((name, version));
        }
        Ok(packed)
    }
}

/// The kit or megakit that a name in `[dependencies]` is of: `demo` for `demo.render`.
pub(super) fn base_of(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// The names of the folders directly inside `dir`, sorted. None if `dir` is not there.
fn subfolders(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// Whether a megakit's manifest is a pack's: every member's imports recorded (BUG 266). A megakit's
/// own folder is not installed: its programs would go with it, and nothing would say what each
/// member needs.
fn packed_megakit(manifest: &Manifest) -> bool {
    let members = manifest.members.iter().flatten().count();
    manifest.member_siblings.len() == members && manifest.member_kits.len() == members
}

fn refuse_unpacked(name: &str, dir: &Path) -> String {
    format!(
        "megakit {name} in {} is its workspace, not a pack: run `strata kit pack` in its folder and install the folder that makes. Nothing was installed",
        locate::display(dir)
    )
}

/// A megakit member and the siblings it imports, closed over, as the packed manifest records them.
fn siblings_of(manifest: &Manifest, member: &str) -> Vec<String> {
    let mut take: Vec<String> = vec![member.to_string()];
    let mut i = 0;
    while i < take.len() {
        if let Some((_, uses)) = manifest.member_siblings.iter().find(|(n, _)| *n == take[i]) {
            for u in uses {
                if !take.contains(u) {
                    take.push(u.clone());
                }
            }
        }
        i += 1;
    }
    take
}

/// The files outside `src` that the modules among `files` embed, as paths within the kit at `dir`.
fn embedded_files(dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> Result<Vec<PathBuf>, String> {
    let dir = locate::identity(dir).map_err(|e| format!("failed to open {}: {e}", locate::display(dir)))?;
    let mut found = Vec::new();
    for (within, bytes) in files {
        // Nearly every module embeds nothing, and none of those is read as code.
        if within.extension().is_none_or(|e| e != "str") || !bytes.windows(5).any(|w| w == b"embed") {
            continue;
        }
        let source = dir.join(within);
        let name = locate::display(&source);
        let text = String::from_utf8_lossy(bytes);
        let module = crate::lexer::Lexer::new(&text, 0, &name)
            .tokenize()
            .and_then(|tokens| crate::parser::Parser::new(tokens, &name).parse_module())
            .map_err(|d| d.to_string())?;
        for (written, span) in &module.embeds {
            let path = crate::module::embed_path(&source, &dir, written).map_err(|m| format!("{name}:{}: {m}", span.line()))?;
            let path = path.strip_prefix(&dir).map_err(|_| format!("{name}:{}: the file is outside the kit", span.line()))?.to_path_buf();
            if !files.iter().any(|f| f.0 == path) && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    Ok(found)
}

/// Add to `files` those the package at `dir` lists (`super::files`), and its object files, that are not
/// among them.
fn add_listed(dir: &Path, package: Option<&super::Package>, files: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), String> {
    let Some(package) = package else { return Ok(()) };
    super::files::objects_there(dir, &package.objects)?;
    let mut listed = super::files::listed_files(dir, &package.files)?;
    listed.extend(package.objects.iter().filter(|path| !listed.contains(path)).cloned().collect::<Vec<_>>());
    let have: crate::quick::HashSet<PathBuf> = files.iter().map(|f| f.0.clone()).collect();
    for path in listed {
        if !have.contains(&path) {
            let at = dir.join(&path);
            let bytes = fs::read(&at).map_err(|e| format!("failed to read {}: {e}", locate::display(&at)))?;
            files.push((path, bytes));
        }
    }
    Ok(())
}

/// A kit's files: its manifest, everything under `src`, the files it lists, and what its modules embed
/// from elsewhere in it, as paths within the kit with their contents, sorted; a megakit's, its manifest and each member's. This is what is installed,
/// packed and compared.
pub fn kit_files(dir: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    fn collect(dir: &Path, within: &Path, way: &Way, out: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), String> {
        let entries = fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", locate::display(dir)))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let within = within.join(entry.file_name());
            match way.on(&entry) {
                Entry::Folder(way) => collect(&path, &within, &way, out)?,
                Entry::File => {
                    let bytes = fs::read(&path).map_err(|e| format!("failed to read {}: {e}", locate::display(&path)))?;
                    out.push((within, bytes));
                }
                Entry::Back => {}
            }
        }
        Ok(())
    }
    let manifest_path = dir.join(MANIFEST_NAME);
    let manifest = fs::read(&manifest_path).map_err(|e| format!("failed to read {}: {e}", locate::display(&manifest_path)))?;
    let mut files = vec![(PathBuf::from(MANIFEST_NAME), manifest)];
    if dir.join("src").is_dir() {
        collect(&dir.join("src"), Path::new("src"), &Way::from(&dir.join("src")), &mut files)?;
    }
    for path in embedded_files(dir, &files)? {
        let bytes = fs::read(dir.join(&path)).map_err(|e| format!("failed to read {}: {e}", locate::display(&dir.join(&path))))?;
        files.push((path, bytes));
    }
    let read = Manifest::load(&manifest_path)?;
    add_listed(dir, read.package.as_ref(), &mut files)?;
    if read.package.as_ref().is_some_and(|p| p.kind == TargetKind::Megakit) {
        for member in read.members.iter().flatten() {
            let at = dir.join(member);
            let mpath = at.join(MANIFEST_NAME);
            let bytes = fs::read(&mpath).map_err(|e| format!("failed to read {}: {e}", locate::display(&mpath)))?;
            files.push((member.join(MANIFEST_NAME), bytes));
            let mut own = Vec::new();
            if at.join("src").is_dir() {
                collect(&at.join("src"), Path::new("src"), &Way::from(&at.join("src")), &mut own)?;
            }
            for path in embedded_files(&at, &own)? {
                let bytes = fs::read(at.join(&path)).map_err(|e| format!("failed to read {}: {e}", locate::display(&at.join(&path))))?;
                own.push((path, bytes));
            }
            add_listed(&at, Manifest::load(&mpath)?.package.as_ref(), &mut own)?;
            files.extend(own.into_iter().map(|(path, bytes)| (member.join(path), bytes)));
        }
    }
    files.sort();
    Ok(files)
}

/// Copy a kit's files (see [`kit_files`]) from `from` into a new folder `to`.
pub fn copy_kit(from: &Path, to: &Path) -> Result<(), String> {
    for (within, bytes) in kit_files(from)? {
        let target = to.join(&within);
        let folder = target.parent().expect("a file is in a folder");
        fs::create_dir_all(folder).map_err(|e| format!("failed to create {}: {e}", locate::display(folder)))?;
        fs::write(&target, bytes).map_err(|e| format!("failed to write {}: {e}", locate::display(&target)))?;
    }
    Ok(())
}
