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

use std::fs;
use std::path::{Path, PathBuf};

use super::MANIFEST_NAME;
use super::manifest::{Manifest, TargetKind};
use crate::locate::{self, Libraries};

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

    /// Everything `wanted` needs from the store, itself included: each kit's name, version and
    /// the folder its modules are in. `by` names who wants them, for messages. A program has
    /// one version of a kit, so two different versions of one kit are an error naming both.
    pub fn resolve(&self, wanted: &[(String, String)], by: &str) -> Result<Vec<(String, String, PathBuf)>, String> {
        let mut found: Vec<(String, String, PathBuf, String)> = Vec::new();
        let mut queue: Vec<(String, String, String)> =
            wanted.iter().map(|(name, version)| (name.clone(), version.clone(), by.to_string())).collect();
        while !queue.is_empty() {
            let (name, version, by) = queue.remove(0);
            if let Some((_, other, _, other_by)) = found.iter().find(|(n, ..)| *n == name) {
                if *other != version {
                    return Err(format!(
                        "{by} uses kit {name} {version}, but {other_by} uses {name} {other}; a program has one version of a kit"
                    ));
                }
                continue;
            }
            let dir = self.kit_dir(&name, &version);
            if !self.has(&name, &version) {
                return Err(format!(
                    "kit {name} {version}, used by {by}, is not installed (looked in {})",
                    locate::display(&dir)
                ));
            }
            let manifest = Manifest::load(&dir.join(MANIFEST_NAME))?;
            let is_that_kit = manifest
                .package
                .as_ref()
                .is_some_and(|p| p.kind == TargetKind::Kit && p.name == name && p.version == version);
            if !is_that_kit {
                return Err(format!("{} does not hold kit {name} {version}", locate::display(&dir)));
            }
            let user = format!("kit {name} {version}");
            for (dep, dep_version) in manifest.dependencies {
                queue.push((dep, dep_version, user.clone()));
            }
            found.push((name, version, dir.join("src"), by));
        }
        Ok(found.into_iter().map(|(name, version, src, _)| (name, version, src)).collect())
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
                    .is_some_and(|p| p.kind == TargetKind::Kit && p.name == name && p.version == version);
                if !is_that_kit {
                    return Err(format!("{} does not hold kit {name} {version}", locate::display(&dir)));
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
        if package.kind == TargetKind::Kit {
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

        for kit in &incoming {
            if libraries.is_some_and(|libs| libs.kit.join(&kit.name).is_dir()) {
                return Err(format!(
                    "{} is a kit that ships with the toolchain; an installed kit cannot take its name",
                    kit.name
                ));
            }
        }

        // Everything arriving, and the package itself, must find what it needs.
        let available = |name: &str, version: &str| {
            incoming.iter().any(|k| k.name == name && k.version == version) || self.has(name, version)
        };
        let mut users: Vec<(String, &[(String, String)])> =
            incoming.iter().map(|k| (format!("kit {} {}", k.name, k.version), k.dependencies.as_slice())).collect();
        if package.kind != TargetKind::Kit {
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
            copy_kit(&kit.dir, &staging)?;
            fs::rename(&staging, &target).map_err(|e| format!("failed to install {}: {e}", locate::display(&target)))?;
            done.push(Step::Installed { name, version });
        }
        Ok(done)
    }

    /// Copy the closure of `dependencies` from the store into `out\deps`. Returns what was
    /// copied, as name and version.
    pub fn pack_dependencies(&self, dependencies: &[(String, String)], by: &str, out: &Path) -> Result<Vec<(String, String)>, String> {
        let mut packed = Vec::new();
        for (name, version, _) in self.resolve(dependencies, by)? {
            copy_kit(&self.kit_dir(&name, &version), &out.join("deps").join(&name).join(&version))?;
            packed.push((name, version));
        }
        Ok(packed)
    }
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

/// A kit's files: its manifest and everything under `src`, as paths within the kit with their
/// contents, sorted. This is what is installed, packed and compared.
pub fn kit_files(dir: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    fn collect(dir: &Path, within: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), String> {
        let entries = fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", locate::display(dir)))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let within = within.join(entry.file_name());
            if path.is_dir() {
                collect(&path, &within, out)?;
            } else {
                let bytes = fs::read(&path).map_err(|e| format!("failed to read {}: {e}", locate::display(&path)))?;
                out.push((within, bytes));
            }
        }
        Ok(())
    }
    let manifest_path = dir.join(MANIFEST_NAME);
    let manifest = fs::read(&manifest_path).map_err(|e| format!("failed to read {}: {e}", locate::display(&manifest_path)))?;
    let mut files = vec![(PathBuf::from(MANIFEST_NAME), manifest)];
    if dir.join("src").is_dir() {
        collect(&dir.join("src"), Path::new("src"), &mut files)?;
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
