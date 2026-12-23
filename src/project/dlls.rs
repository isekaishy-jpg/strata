//! What a program brings of code in other languages. Its own DLLs (SPEC.md, *A program's own DLLs*):
//! each is named in an `extern` and lies among the `files` of the package that names it. `std.dlls`
//! loads them before `main`, by where `std.env.file` finds them, and any other DLL is left for Windows
//! to find. And the object files its packages list in `objects`, for an `extern "obj"` (*Object files*).

use crate::quick::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::files::{Kits, listed_files, objects_there, shown};
use super::{MANIFEST_NAME, Manifest, nearest_manifest};
use crate::linker::Pool;
use crate::locate::{self, Libraries};
use crate::module::content_hash;

/// One of a program's own DLLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnDll {
    /// What `std.env.file` finds it by: its path in its package, after `kit/<name>/` for a kit's.
    pub file: String,
    /// Where it was when building.
    pub path: PathBuf,
    /// What it exports, by name, in the order its table has them.
    pub names: Vec<String>,
}

/// A package whose modules name DLLs.
struct Package {
    /// What `std.env.file` wants before the paths of its files.
    under: PathBuf,
    root: PathBuf,
    /// Its files, and the folders they lie in.
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    /// Its object files, and whether they are in the pool.
    objects: Vec<PathBuf>,
    pooled: bool,
}

/// Looks for the DLLs and the object files that a program's modules name.
pub(crate) struct Finder {
    kits: Kits,
    /// The program's own package, if it has a manifest.
    own: Option<PathBuf>,
    packages: Vec<Package>,
    pub dlls: Vec<OwnDll>,
    pub objects: Pool,
    /// What was read to find them, and where a file would change what was found.
    pub read: Vec<(PathBuf, u64)>,
    pub missed: Vec<PathBuf>,
}

impl Finder {
    /// For the program that starts from the file `entry`.
    pub fn new(entry: &Path, libraries: Option<&Libraries>) -> Self {
        let own = entry.parent().and_then(|folder| nearest_manifest(folder).ok().flatten()).and_then(|m| Some(m.parent()?.to_path_buf()));
        Self { kits: Kits::new(libraries), own, packages: Vec::new(), dlls: Vec::new(), objects: Pool::default(), read: Vec::new(), missed: Vec::new() }
    }

    /// The DLL `name`, as an `extern` of the file `module` has it, by its number in `dlls`: none
    /// where the module's package does not list it.
    pub fn find(&mut self, module: &Path, name: &str) -> Result<Option<usize>, String> {
        let Some(package) = self.package_of(module)? else { return Ok(None) };
        let package = &self.packages[package];
        // Windows looks for `name.dll` where an import names no more than `name`.
        let wanted = if Path::new(name).extension().is_some() { name.to_lowercase() } else { format!("{}.dll", name.to_lowercase()) };
        let Some(within) = package.files.iter().find(|file| file.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == wanted)) else {
            self.missed.extend(package.folders.iter().map(|folder| folder.join(&wanted)));
            return Ok(None);
        };
        let path = package.root.join(within);
        if let Some(at) = self.dlls.iter().position(|d| d.path == path) {
            return Ok(Some(at));
        }
        let shown = locate::display(&path);
        let bytes = fs::read(&path).map_err(|e| format!("failed to read {shown}: {e}"))?;
        let report = crate::inspect::inspect_pe64(&bytes).ok().filter(|r| r.is_dll && r.machine == 0x8664);
        let Some(report) = report else {
            return Err(format!("{shown} is not a DLL for 64-bit Windows on x86, so a program cannot call it"));
        };
        self.read.push((path.clone(), content_hash(&bytes)));
        self.dlls.push(OwnDll {
            file: package.under.join(within).to_string_lossy().replace('\\', "/"),
            path,
            names: report.exports.into_iter().map(|(name, _)| name).collect(),
        });
        Ok(Some(self.dlls.len() - 1))
    }

    /// Add the object files of the package that the file `module` is of to `objects`, and say whether it
    /// lists any.
    pub fn find_objects(&mut self, module: &Path) -> Result<bool, String> {
        let Some(at) = self.package_of(module)? else { return Ok(false) };
        let package = &mut self.packages[at];
        if !std::mem::replace(&mut package.pooled, true) {
            objects_there(&package.root, &package.objects)?;
            for within in &package.objects {
                let path = package.root.join(within);
                let bytes = fs::read(&path).map_err(|e| format!("failed to read {}: {e}", locate::display(&path)))?;
                self.objects.add(&shown(&package.under.join(within)), &bytes)?;
                self.read.push((path, content_hash(&bytes)));
            }
        }
        Ok(!package.objects.is_empty())
    }

    /// The package the file `module` is of, by its number: none where no manifest says.
    fn package_of(&mut self, module: &Path) -> Result<Option<usize>, String> {
        let Some((under, root)) = self.kits.of(module).or_else(|| Some((PathBuf::new(), self.own.clone()?))) else { return Ok(None) };
        if let Some(at) = self.packages.iter().position(|p| p.root == root) {
            return Ok(Some(at));
        }
        let package = self.package(under, root)?;
        self.packages.push(package);
        Ok(Some(self.packages.len() - 1))
    }

    /// The package at `root`. Its manifest is read for `files`, and so is part of what the program is
    /// made from.
    fn package(&mut self, under: PathBuf, root: PathBuf) -> Result<Package, String> {
        let manifest = root.join(MANIFEST_NAME);
        let mut files = Vec::new();
        let mut folders = Vec::new();
        let mut objects = Vec::new();
        match fs::read(&manifest) {
            Ok(text) => {
                self.read.push((manifest.clone(), content_hash(&text)));
                let (listed, joined) = Manifest::load(&manifest)?.package.map(|p| (p.files, p.objects)).unwrap_or_default();
                objects = joined;
                files = listed_files(&root, &listed)?;
                folders.extend(listed.iter().map(|within| root.join(within)).filter(|at| at.is_dir()));
                folders.extend(files.iter().filter_map(|within| Some(root.join(within.parent()?))));
                folders.retain(|at| *at != root);
                folders.sort();
                folders.dedup();
            }
            Err(_) => self.missed.push(manifest),
        }
        Ok(Package { under, root, files, folders, objects, pooled: false })
    }
}

/// The table `std.dlls` reads, of the functions a program calls in its own DLLs: `used` has the
/// number of a DLL and the function's name for each, sorted by the DLL. How many DLLs there are; for
/// each, where in the table its `file` is and how long, and how many of the functions are its; for
/// each function, its place among the names the DLL exports and where in the table its name is, ended
/// by a 0. All but the text are words of 8 bytes.
pub(crate) fn table(dlls: &[OwnDll], used: &[(usize, String)]) -> Vec<u8> {
    let mut each: Vec<(usize, usize)> = Vec::new();
    for (dll, _) in used {
        match each.last_mut() {
            Some((last, n)) if last == dll => *n += 1,
            _ => each.push((*dll, 1)),
        }
    }
    let text_at = 8 * (1 + 3 * each.len() + 2 * used.len());
    let (mut words, mut text) = (vec![each.len()], Vec::new());
    for (dll, n) in each {
        words.extend([text_at + text.len(), dlls[dll].file.len(), n]);
        text.extend(dlls[dll].file.bytes());
    }
    let places: Vec<HashMap<&str, usize>> = dlls.iter().map(|d| d.names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect()).collect();
    for (dll, name) in used {
        words.extend([places[*dll][name.as_str()], text_at + text.len()]);
        text.extend(name.bytes());
        text.push(0);
    }
    let mut bytes: Vec<u8> = words.iter().flat_map(|&w| (w as u64).to_le_bytes()).collect();
    bytes.extend(text);
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    bytes
}
