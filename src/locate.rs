//! Where things are, and how a path is shown to a person.
//!
//! This is the only module that knows where the standard library and the shipped kits live.
//! Library code comes from the toolchain's folder and nowhere else: the current directory and
//! the folders above a source file are never searched, so what a program is built from does not
//! depend on where the command was run.

use std::env;
use std::io;
use std::path::{Path, PathBuf};

/// Environment variable naming the toolchain's folder: the one holding `std` and `kit`.
/// When set it is used as given, with no search.
pub const HOME_VAR: &str = "STRATA_HOME";

/// Environment variable naming the folder installed kits are kept in. Without it they are kept
/// in the user's own application data folder.
pub const STORE_VAR: &str = "STRATA_KITSTORE";

/// The folder installed kits are kept in: `STRATA_KITSTORE` if set, otherwise
/// `%LOCALAPPDATA%\Strata\kitstore`. It need not exist yet.
pub fn kit_store() -> Option<PathBuf> {
    let set = |var: &str| env::var_os(var).filter(|value| !value.is_empty()).map(PathBuf::from);
    set(STORE_VAR).or_else(|| set("LOCALAPPDATA").map(|data| data.join("Strata").join("kitstore")))
}

/// The folders library code is loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Libraries {
    /// `std.name` is `<std>/name.str`.
    pub std: PathBuf,
    /// The shipped kits: `kit.name.module` is `<kit>/name/module.str`.
    pub kit: PathBuf,
    /// Kits that do not ship with the toolchain: members of a workspace and installed kits.
    /// Each is a name and the folder its modules are in, so `kit.name.module` is
    /// `<folder>/module.str`. A name here is never also a shipped kit's.
    pub kits: Vec<(String, PathBuf)>,
}

impl Libraries {
    /// The libraries of the toolchain this compiler belongs to.
    pub fn find() -> Option<Self> {
        toolchain_root().map(|root| Self::in_root(&root))
    }

    pub fn in_root(root: &Path) -> Self {
        Self {
            std: root.join("std"),
            kit: root.join("kit"),
            kits: Vec::new(),
        }
    }

    /// The libraries for a standard library folder named outright. Shipped kits sit beside it.
    pub fn beside(std_dir: &Path) -> Self {
        let kit = match std_dir.parent() {
            Some(parent) => parent.join("kit"),
            None => PathBuf::from("kit"),
        };
        Self {
            std: std_dir.to_path_buf(),
            kit,
            kits: Vec::new(),
        }
    }

    /// Where the import `segments` is looked for, if it names library code (`std.name`,
    /// `kit.name.module`): a folder, and how many leading segments it stands for. A lone `std` or
    /// `kit` is an ordinary module name.
    pub fn root_of<S: AsRef<str>>(&self, segments: &[S]) -> Option<(&Path, usize)> {
        if segments.len() < 2 {
            return None;
        }
        match segments[0].as_ref() {
            "std" => Some((&self.std, 1)),
            // A kit of the workspace or the store is a folder of its own; a shipped kit is a
            // folder inside the toolchain's.
            // A megakit's member is a kit named `<megakit>.<member>` (SPEC.md), its modules
            // `kit.<megakit>.<member>.<module>`.
            "kit" => {
                let named = |wanted: &str| self.kits.iter().find(|(name, _)| name == wanted).map(|(_, modules)| modules.as_path());
                let member = (segments.len() >= 4).then(|| format!("{}.{}", segments[1].as_ref(), segments[2].as_ref()));
                if let Some(modules) = member.and_then(|member| named(&member)) {
                    return Some((modules, 3));
                }
                match named(segments[1].as_ref()) {
                    Some(modules) if segments.len() >= 3 => Some((modules, 2)),
                    _ => Some((&self.kit, 1)),
                }
            }
            _ => None,
        }
    }

    /// The file of the module the import `segments` names, if it names library code.
    pub fn file_of<S: AsRef<str>>(&self, segments: &[S]) -> Option<PathBuf> {
        let (root, named) = self.root_of(segments)?;
        let mut path = root.to_path_buf();
        path.extend(segments[named..].iter().map(|segment| segment.as_ref()));
        path.set_extension("str");
        Some(path)
    }
}

/// How far above the compiler program's own folder the toolchain's folder may be. Three covers
/// a program in `bin`, in `target/release`, and a test program in `target/release/deps`. The
/// search stops there so that a `std` folder near the top of a drive is never taken for it.
const LEVELS_ABOVE_PROGRAM: usize = 3;

/// The toolchain's folder: `STRATA_HOME` if set, otherwise the nearest folder holding a `std`
/// folder, looking in the compiler program's folder and a few above it.
pub fn toolchain_root() -> Option<PathBuf> {
    if let Some(home) = env::var_os(HOME_VAR)
        && !home.is_empty() {
            return Some(PathBuf::from(home));
        }
    root_above(&env::current_exe().ok()?)
}

fn root_above(program: &Path) -> Option<PathBuf> {
    program
        .ancestors()
        .skip(1)
        .take(LEVELS_ABOVE_PROGRAM + 1)
        .find(|dir| dir.join("std").is_dir())
        .map(Path::to_path_buf)
}

/// The text of a file someone wrote. Of one that is not UTF-8, or a folder, the error says what it is instead.
pub fn read_text(path: &Path) -> io::Result<String> {
    // (Windows says of a folder that access is denied.)
    utf8(std::fs::read(path).map_err(|e| if path.is_dir() { io::Error::new(e.kind(), "it is a folder") } else { e })?)
}

/// `bytes` as text, or what is wrong with them and what to do.
pub fn utf8(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        let bytes = e.as_bytes();
        let message = if matches!(bytes, [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..]) {
            "it is written in UTF-16, as `>` in PowerShell writes: save it as UTF-8".to_string()
        } else {
            let line = 1 + bytes[..at].iter().filter(|&&b| b == b'\n').count();
            format!("line {line} holds the byte 0x{:02X}, which is not UTF-8: save it as UTF-8", bytes[at])
        };
        io::Error::new(io::ErrorKind::InvalidData, message)
    })
}

/// The form of a path used to tell whether two names mean the same file. Not for showing to
/// a person: on Windows it carries a `\\?\` prefix.
pub fn identity(path: &Path) -> io::Result<PathBuf> {
    path.canonicalize()
}

/// The folders gone into to reach one, the one itself last, each by its `identity`: what tells a link
/// that leads back into one of them, which would be gone round without end.
#[derive(Clone)]
pub struct Way(Vec<PathBuf>);

/// What an entry of a folder is to one who goes through all there is under it.
pub enum Entry {
    Folder(Way),
    File,
    /// A link to a folder this one is in, or to this one.
    Back,
}

impl Way {
    pub fn from(folder: &Path) -> Way {
        Way(vec![identity(folder).unwrap_or_else(|_| folder.to_path_buf())])
    }

    /// The folder's own listing says what each entry is, but for a link: Windows is not asked again.
    pub fn on(&self, entry: &std::fs::DirEntry) -> Entry {
        let link = entry.file_type().is_ok_and(|t| t.is_symlink());
        if !(if link { entry.path().is_dir() } else { entry.file_type().is_ok_and(|t| t.is_dir()) }) {
            return Entry::File;
        }
        let real = if link { identity(&entry.path()).unwrap_or_else(|_| entry.path()) } else { self.0.last().expect("where it began").join(entry.file_name()) };
        if link && self.0.contains(&real) {
            return Entry::Back;
        }
        let mut way = self.clone();
        way.0.push(real);
        Entry::Folder(way)
    }
}

/// Whether `path` is `folder` or in it, whichever way the two are written: Windows takes `Build` and
/// `build` for one.
pub fn holds(folder: &Path, path: &Path) -> bool {
    match (identity(folder), identity(path)) {
        (Ok(folder), Ok(path)) => path.starts_with(folder),
        // One of them is not there yet.
        _ => {
            let folded = |path: &Path| PathBuf::from(plain(path).to_string_lossy().to_lowercase());
            folded(path).starts_with(folded(folder))
        }
    }
}

/// A path as a person should see it: relative to the current directory when it lies inside,
/// otherwise in full, and never with the `\\?\` prefix.
pub fn display(path: &Path) -> String {
    match env::current_dir() {
        Ok(cwd) => display_from(path, &cwd),
        Err(_) => plain(path).display().to_string(),
    }
}

/// [`display`] with the current directory given.
pub fn display_from(path: &Path, cwd: &Path) -> String {
    let path = plain(path);
    let cwd = plain(&cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()));
    match path.strip_prefix(&cwd) {
        Ok(rest) if rest.as_os_str().is_empty() => ".".to_string(),
        Ok(rest) => rest.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// A path without the Windows `\\?\` prefix: `\\?\C:\a` is `C:\a`, and `\\?\UNC\host\share` is
/// `\\host\share`. Any other path is returned unchanged.
pub fn plain(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_removes_only_the_long_path_prefix() {
        assert_eq!(plain(Path::new(r"\\?\C:\work\a.str")), PathBuf::from(r"C:\work\a.str"));
        assert_eq!(plain(Path::new(r"\\?\UNC\host\share\a.str")), PathBuf::from(r"\\host\share\a.str"));
        assert_eq!(plain(Path::new(r"C:\work\a.str")), PathBuf::from(r"C:\work\a.str"));
        assert_eq!(plain(Path::new(r"src\a.str")), PathBuf::from(r"src\a.str"));
        assert_eq!(plain(Path::new(r"\\?\Volume{1234}\a.str")), PathBuf::from(r"\\?\Volume{1234}\a.str"));
    }

    #[test]
    fn display_is_relative_inside_the_current_directory_and_full_outside() {
        let cwd = Path::new(r"C:\no_such_folder_for_strata_tests\work");
        assert_eq!(display_from(Path::new(r"\\?\C:\no_such_folder_for_strata_tests\work\src\a.str"), cwd), r"src\a.str");
        assert_eq!(display_from(Path::new(r"C:\no_such_folder_for_strata_tests\work"), cwd), ".");
        assert_eq!(
            display_from(Path::new(r"\\?\C:\no_such_folder_for_strata_tests\other\a.str"), cwd),
            r"C:\no_such_folder_for_strata_tests\other\a.str"
        );
        // A folder whose name merely starts the same way is not inside.
        assert_eq!(
            display_from(Path::new(r"C:\no_such_folder_for_strata_tests\workshop\a.str"), cwd),
            r"C:\no_such_folder_for_strata_tests\workshop\a.str"
        );
        // A path given relative is shown as given.
        assert_eq!(display_from(Path::new(r"src\a.str"), cwd), r"src\a.str");
    }

    #[test]
    fn display_matches_a_real_directory_whatever_form_it_is_given_in() {
        let dir = env::temp_dir().join(format!("strata_locate_display_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src").join("a.str");
        std::fs::write(&file, "").unwrap();
        let canonical = identity(&file).unwrap();
        assert_eq!(display_from(&canonical, &dir), r"src\a.str");
        assert_eq!(display_from(&canonical, &identity(&dir).unwrap()), r"src\a.str");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_toolchain_folder_is_the_nearest_one_above_the_program_holding_std() {
        let base = env::temp_dir().join(format!("strata_locate_root_{}", std::process::id()));
        let program = base.join("outer").join("inner").join("bin").join("strata.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        assert_eq!(root_above(&program).filter(|r| r.starts_with(&base)), None);
        std::fs::create_dir_all(base.join("outer").join("std")).unwrap();
        assert_eq!(root_above(&program), Some(base.join("outer")));
        std::fs::create_dir_all(base.join("outer").join("inner").join("std")).unwrap();
        assert_eq!(root_above(&program), Some(base.join("outer").join("inner")));

        // The search is short: a `std` folder far above the program is not the toolchain's.
        let deep = base.join("far").join("a").join("b").join("c").join("d").join("strata.exe");
        std::fs::create_dir_all(deep.parent().unwrap()).unwrap();
        std::fs::create_dir_all(base.join("far").join("std")).unwrap();
        assert_eq!(root_above(&deep), None);
        assert_eq!(root_above(&base.join("far").join("a").join("b").join("c").join("strata.exe")), Some(base.join("far")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn shipped_kits_sit_beside_the_standard_library() {
        let libs = Libraries::beside(Path::new(r"C:\strata\std"));
        assert_eq!(libs.kit, PathBuf::from(r"C:\strata\kit"));
        assert_eq!(Libraries::beside(Path::new("std")).kit, PathBuf::from("kit"));
        assert_eq!(Libraries::in_root(Path::new(r"C:\strata")), libs);
    }
}
