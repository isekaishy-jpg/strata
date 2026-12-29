//! The files that go with a program (SPEC.md, *Files beside the program*): those its package lists
//! in `files`, and those of each kit it imports a module of.
//!
//! `strata build` puts them beside the program: a package's own under the paths it lists, a kit's
//! under `kit\<name>\`. What was put there is kept in the output's record (`fresh`), so that a file
//! no longer listed is taken away and one that `strata build` did not put there is never touched.
//! `strata run` and `strata test` copy nothing: the program is told, through an environment
//! variable `std.env.file` reads, where each package's own folder is.

use crate::quick::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{MANIFEST_NAME, Manifest, fresh, nearest_manifest};
use crate::driver::BuildRequest;
use crate::locate::{self, Entry, Libraries, Way};

/// The environment variable that tells a program started by `strata run` or `strata test` where
/// its files are: the program's own path, the folder of its package, and `kit/<name>=<folder>` for
/// each kit with files, between `|`, which no path holds. A program started by that one is given the
/// variable too, and leaves it alone: it is not the program named.
pub const TOLD: &str = "STRATA_FILES";

/// A package with files, as a program finds them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pack {
    /// The folder its files go in beside the program: none for the program's own package,
    /// `kit/<name>` for a kit.
    under: PathBuf,
    /// The package's own folder.
    root: PathBuf,
    files: Vec<PathBuf>,
}

/// What putting a program's files beside it did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub copied: usize,
    pub removed: usize,
}

/// Which kit a module is of.
#[derive(Debug, Default)]
pub(super) struct Kits {
    /// The folder of the kits Strata comes with, each in a folder of its name.
    shipped: Option<PathBuf>,
    /// The others: the folder of its modules, and its name as folders.
    others: Vec<(PathBuf, PathBuf)>,
}

impl Kits {
    pub fn new(libraries: Option<&Libraries>) -> Self {
        let Some(libraries) = libraries else { return Self::default() };
        let real = |path: &Path| locate::plain(&locate::identity(path).unwrap_or_else(|_| path.to_path_buf()));
        // A megakit's member is `<megakit>.<member>`.
        let folders = |name: &str| name.split('.').fold(PathBuf::from("kit"), |at, part| at.join(part));
        Self { shipped: Some(real(&libraries.kit)), others: libraries.kits.iter().map(|(name, modules)| (real(modules), folders(name))).collect() }
    }

    /// The kit the file `path` is a module of: the folder its files go in beside the program, and its
    /// own.
    pub fn of(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let path = locate::plain(path);
        if let Some((modules, under)) = self.others.iter().find(|(modules, _)| path.starts_with(modules)) {
            return Some((under.clone(), modules.parent()?.to_path_buf()));
        }
        let shipped = self.shipped.as_ref()?;
        let name = path.strip_prefix(shipped).ok()?.components().next()?;
        Some((Path::new("kit").join(name), shipped.join(name)))
    }
}

/// The kits with files among those the modules `read` belong to, in the order of their names.
fn kits(read: &[PathBuf], libraries: Option<&Libraries>) -> Result<Vec<Pack>, String> {
    let kits = Kits::new(libraries);
    let used: BTreeMap<PathBuf, PathBuf> = read.iter().filter_map(|path| kits.of(path)).collect();
    let mut packs = Vec::new();
    for (under, root) in used {
        let manifest = root.join(MANIFEST_NAME);
        if !manifest.is_file() {
            continue;
        }
        let files = Manifest::load(&manifest)?.package.map(|p| p.files).unwrap_or_default();
        if !files.is_empty() {
            packs.push(Pack { under, root, files });
        }
    }
    Ok(packs)
}

/// Every file `listed` names in the package at `root`, as paths within it, sorted: a folder is taken
/// whole. One that is not there is an error, and so are two DLLs of one name: an `extern` could mean
/// either.
pub fn listed_files(root: &Path, listed: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    fn collect(root: &Path, within: &Path, way: &Way, out: &mut Vec<PathBuf>) -> Result<(), String> {
        let dir = root.join(within);
        let entries = fs::read_dir(&dir).map_err(|e| format!("failed to read {}: {e}", locate::display(&dir)))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("failed to read {}: {e}", locate::display(&dir)))?;
            let within = within.join(entry.file_name());
            match way.on(&entry) {
                Entry::Folder(way) => collect(root, &within, &way, out)?,
                Entry::File => out.push(within),
                Entry::Back => {}
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for within in listed {
        let at = root.join(within);
        if at.is_dir() {
            collect(root, within, &Way::from(&at), &mut out)?;
        } else if at.is_file() {
            out.push(within.clone());
        } else {
            return Err(format!("{}: `files` lists \"{}\", and there is no {}", locate::display(&root.join(MANIFEST_NAME)), shown(within), locate::plain(&at).display()));
        }
    }
    out.sort();
    out.dedup();
    let mut dlls: BTreeMap<String, &PathBuf> = BTreeMap::new();
    for within in out.iter().filter(|within| within.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll"))) {
        let name = within.file_name().unwrap_or_default().to_string_lossy();
        if let Some(other) = dlls.insert(name.to_lowercase(), within) {
            return Err(format!("{}: `files` lists two DLLs named {name}, {} and {}: a package has one of a name", locate::display(&root.join(MANIFEST_NAME)), shown(other), shown(within)));
        }
    }
    Ok(out)
}

/// Whether one of the DLLs `names`, in small letters, lies in `folder` or in a folder there. One that
/// cannot be gone through may have it.
pub fn holds_dll(folder: &Path, names: &[String]) -> bool {
    listed_files(folder, &[PathBuf::new()]).map_or(true, |files| files.iter().filter_map(|file| file.file_name()).any(|name| names.contains(&name.to_string_lossy().to_lowercase())))
}

/// That each file of `objects` is there, in the package at `root`.
pub fn objects_there(root: &Path, objects: &[PathBuf]) -> Result<(), String> {
    for within in objects {
        let at = root.join(within);
        if !at.is_file() {
            let what = if at.is_dir() { "that is a folder: list each object file".to_string() } else { format!("there is no {}", locate::plain(&at).display()) };
            return Err(format!("{}: `objects` lists \"{}\", and {what}", locate::display(&root.join(MANIFEST_NAME)), shown(within)));
        }
    }
    Ok(())
}

/// A path within a package, as a manifest writes it.
pub(super) fn shown(within: &Path) -> String {
    within.to_string_lossy().replace('\\', "/")
}

/// Whether two files hold the same bytes; one that cannot be read is the same as nothing.
fn same(a: &Path, b: &Path) -> bool {
    use io::Read;
    let (Ok(mut a), Ok(mut b)) = (fs::File::open(a), fs::File::open(b)) else { return false };
    let size = |f: &fs::File| f.metadata().ok().map(|m| m.len());
    if size(&a).is_none() || size(&a) != size(&b) {
        return false;
    }
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let Ok(n) = a.read(&mut x) else { return false };
        if n == 0 {
            return true;
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
    }
}

/// Put beside `output`, just built or found up to date, the files of the package at `root`, which
/// lists `own`, and of the kits its program uses; take away what an earlier build put there and is
/// no longer listed. A file that is not one `strata build` put there is left alone, and is an error
/// where one is to go.
pub(super) fn place(output: &Path, root: &Path, own: &[PathBuf], libraries: Option<&Libraries>) -> Result<Placed, String> {
    let mut packs = vec![Pack { under: PathBuf::new(), root: root.to_path_buf(), files: own.to_vec() }];
    packs.extend(kits(&fresh::files_read(output), libraries)?);
    let beside = output.parent().expect("an output is inside the build folder");
    let before = fresh::placed(output);
    if before.is_empty() && packs.iter().all(|p| p.files.is_empty()) {
        return Ok(Placed::default());
    }
    // Windows takes two names that differ in their case for one.
    let folded = |path: &Path| path.to_string_lossy().to_lowercase();
    let mut wanted: BTreeMap<String, (PathBuf, PathBuf)> = BTreeMap::new();
    for pack in &packs {
        for listed in &pack.files {
            if locate::holds(&pack.root.join(listed), beside) {
                return Err(format!("{}: `files` lists \"{}\", which holds the build folder", locate::display(&pack.root.join(MANIFEST_NAME)), shown(listed)));
            }
        }
        for within in listed_files(&pack.root, &pack.files)? {
            let (to, from) = (pack.under.join(&within), pack.root.join(&within));
            if let Some((_, other)) = wanted.insert(folded(&to), (to.clone(), from.clone())) {
                return Err(format!("{} and {} would both go beside the program as {}", locate::display(&other), locate::display(&from), shown(&to)));
            }
        }
    }
    let ours: Vec<String> = before.iter().map(|path| folded(path)).collect();
    let made = [output.to_path_buf(), output.with_extension("pdb"), output.with_extension("lib"), fresh::record_path(output)].map(|path| folded(&path));
    let mut copies = Vec::new();
    for (key, (to, from)) in &wanted {
        let at = beside.join(to);
        if made.contains(&folded(&at)) {
            return Err(format!("{} would go beside the program as {}, which the build itself makes", locate::display(from), shown(to)));
        }
        if same(from, &at) {
            continue;
        }
        // A folder an earlier build made goes with the last file of it, here to one of its name.
        let in_the_way = if at.is_dir() { listed_files(beside, std::slice::from_ref(to))?.iter().any(|file| !ours.contains(&folded(file))) } else { at.exists() && !ours.contains(key) };
        if in_the_way {
            return Err(format!("{} is in the way of {}: `strata build` did not put it there, and leaves it alone", locate::display(&at), locate::display(from)));
        }
        copies.push((from, at));
    }
    let gone: Vec<&PathBuf> = before.iter().filter(|path| !wanted.contains_key(&folded(path))).collect();
    let now: Vec<PathBuf> = wanted.values().map(|(to, _)| to.clone()).collect();
    if now == before && copies.is_empty() {
        return Ok(Placed::default());
    }
    // Written first with everything old and new, so that a build cut short is known for what it
    // had put there.
    let keep = |paths: &[PathBuf]| fresh::set_placed(output, paths).map_err(|e| format!("failed to write {}: {e}", locate::display(&fresh::record_path(output))));
    let all: Vec<PathBuf> = now.iter().cloned().chain(gone.iter().map(|path| (*path).clone())).collect();
    if all != before {
        keep(&all)?;
    }
    for path in &gone {
        let at = beside.join(path);
        if let Err(e) = fs::remove_file(&at)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(format!("failed to remove {}: {e}", locate::display(&at)));
        }
        // The folders left with nothing in them.
        let mut folder = at.parent();
        while let Some(dir) = folder.filter(|dir| *dir != beside) {
            if fs::remove_dir(dir).is_err() {
                break;
            }
            folder = dir.parent();
        }
    }
    for (from, at) in &copies {
        let folder = at.parent().expect("it is inside the build folder");
        fs::create_dir_all(folder).map_err(|e| format!("failed to create {}: {e}", locate::display(folder)))?;
        fs::copy(from, at).map_err(|e| format!("failed to copy {} to {}: {e}", locate::display(from), locate::display(at)))?;
        // A read-only original would make a copy that the next change to it could not replace.
        if let Ok(meta) = fs::metadata(at)
            && meta.permissions().readonly()
        {
            let mut open = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            open.set_readonly(false);
            let _ = fs::set_permissions(at, open);
        }
    }
    if !gone.is_empty() {
        keep(&now)?;
    }
    Ok(Placed { copied: copies.len(), removed: gone.len() })
}

/// The files a build of `output` read, by its record.
pub fn read_for(output: &Path) -> Vec<PathBuf> {
    fresh::files_read(output)
}

/// What `TOLD` says to the program `exe`, built by `request` from the files `read`: where the files of
/// its package and of the kits it uses are. The program must be started by the very path `exe`.
pub fn told(exe: &Path, request: &BuildRequest, read: &[PathBuf]) -> Result<String, String> {
    let found = Libraries::find();
    let packs = kits(read, request.libraries.as_ref().or(found.as_ref()))?;
    let entry = std::path::absolute(&request.entry).unwrap_or_else(|_| request.entry.clone());
    let folder = entry.parent().unwrap_or(Path::new("."));
    // The package's folder, or with no manifest the source file's own.
    let root = match nearest_manifest(folder) {
        Ok(Some(manifest)) => manifest.parent().unwrap_or(folder).to_path_buf(),
        _ => locate::plain(folder),
    };
    let mut text = format!("{}|{}", exe.display(), root.display());
    for pack in packs {
        text.push_str(&format!("|{}={}", shown(&pack.under), pack.root.display()));
    }
    Ok(text)
}
