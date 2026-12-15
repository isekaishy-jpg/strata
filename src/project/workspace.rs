//! Workspaces: several packages worked on together.
//!
//! A workspace is a manifest with a `[workspace]` section listing member folders. A member that
//! is a kit can be used by the other members exactly as it is on disk, with no install step:
//! this is how a kit is used while it is still being written. All members build into one
//! `build` folder at the workspace's root, each in a folder of its own.

use std::path::{Path, PathBuf};

use super::MANIFEST_NAME;
use super::manifest::{Manifest, Package, TargetKind};
use crate::locate;

#[derive(Debug, Clone)]
pub struct Member {
    /// The member's folder, as a full path in its plain form.
    pub root: PathBuf,
    pub package: Package,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    /// The folder holding the workspace's manifest.
    pub root: PathBuf,
    /// Every member, in the order listed. If the root manifest also has a `[package]`, that
    /// package is the first member.
    pub members: Vec<Member>,
}

/// A folder as the one full path it is known by, however it was written (`Kits/Shapes` for
/// `kits\shapes`). A folder that is not there is left as written.
fn folder_of(path: &Path) -> PathBuf {
    locate::identity(path).map(|path| locate::plain(&path)).unwrap_or_else(|_| path.to_path_buf())
}

impl Workspace {
    /// The workspace whose manifest is `manifest`, read from `root`.
    pub fn load(root: &Path, manifest: &Manifest) -> Result<Self, String> {
        let listed = manifest.members.as_ref().expect("a workspace manifest");
        let mut members: Vec<Member> = Vec::new();
        if let Some(package) = &manifest.package {
            members.push(Member {
                root: root.to_path_buf(),
                package: package.clone(),
            });
        }
        for folder in listed {
            let member_root = folder_of(&root.join(folder));
            let manifest_path = member_root.join(MANIFEST_NAME);
            if !manifest_path.is_file() {
                return Err(format!(
                    "{}: member \"{}\" has no {MANIFEST_NAME}",
                    locate::display(&root.join(MANIFEST_NAME)),
                    folder.display()
                ));
            }
            let Some(package) = Manifest::load(&manifest_path)?.package else {
                return Err(format!("{}: a workspace member needs a [package]", locate::display(&manifest_path)));
            };
            // A member's name is also the name of its folder under `build`, and Windows takes
            // `Tool` and `tool` for one folder: names that differ only in case are the same name.
            if let Some(other) = members.iter().find(|m| m.package.name.eq_ignore_ascii_case(&package.name)) {
                let (first, second) = (locate::display(&other.root), locate::display(&member_root));
                if other.package.name == package.name {
                    return Err(format!(
                        "{first} and {second} are both named \"{}\"; members of a workspace have different names",
                        package.name
                    ));
                }
                return Err(format!(
                    "{first} is named \"{}\" and {second} is named \"{}\"; members of a workspace have names that differ by more than upper and lower case, since each builds into a folder of its name",
                    other.package.name, package.name
                ));
            }
            members.push(Member {
                root: member_root,
                package,
            });
        }
        Ok(Self {
            root: root.to_path_buf(),
            members,
        })
    }

    /// The workspace the package in `package_root` belongs to. A workspace above it counts only
    /// if it lists that folder as a member, so a stray manifest higher up changes nothing.
    pub fn containing(package_root: &Path) -> Result<Option<Self>, String> {
        for dir in package_root.ancestors() {
            let manifest_path = dir.join(MANIFEST_NAME);
            if !manifest_path.is_file() {
                continue;
            }
            // A manifest above that cannot be read is not this package's concern.
            let manifest = match Manifest::load(&manifest_path) {
                Ok(manifest) => manifest,
                Err(e) if dir == package_root => return Err(e),
                Err(_) => continue,
            };
            let Some(listed) = &manifest.members else {
                continue;
            };
            if dir == package_root || listed.iter().any(|folder| folder_of(&dir.join(folder)) == package_root) {
                return Self::load(dir, &manifest).map(Some);
            }
        }
        Ok(None)
    }

    /// The member kits: each one's name and the folder its modules are in.
    pub fn kits(&self) -> Vec<(String, PathBuf)> {
        self.members
            .iter()
            .filter(|m| m.package.kind == TargetKind::Kit)
            .map(|m| (m.package.name.clone(), m.root.join("src")))
            .collect()
    }
}
