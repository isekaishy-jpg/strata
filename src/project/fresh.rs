//! Whether an output is still what a build would make.
//!
//! Beside each output sits a small record of what it was made from: the key of the build
//! request and compiler, the contents of every source file read, every place an import was
//! looked for and not found, each DLL that a package's `files` do not have, and the contents of the output itself. The output is up to date
//! when all of that still holds. Files are compared by content, never by time, so copying a
//! project or restoring a file does not cause a rebuild and an edit is never missed.

use crate::quick::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::files::holds_dll;
use crate::module::{Inputs, content_hash};

const HEADER: &str = "strata-built 1";

/// Where the record for an output is kept: beside it, as `name.exe.built`.
pub fn record_path(output: &Path) -> PathBuf {
    let mut name = output.file_name().unwrap_or_default().to_os_string();
    name.push(".built");
    output.with_file_name(name)
}

/// The output that the file at `path` is the record of, if it is one.
pub fn output_of(path: &Path) -> Option<PathBuf> {
    path.extension().is_some_and(|e| e == "built").then(|| path.with_extension(""))
}

/// How long what nothing asks for stays in a cache, and how often one is looked through for such.
pub const KEPT_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);
pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Say that `path`, a file of a cache, is used now: [`prune`] goes by the newest of those that go together.
pub fn mark_used(path: &Path) {
    let _ = fs::File::options().append(true).open(path).and_then(|f| f.set_modified(SystemTime::now()));
}

/// The file in a cache's folder that says when it was last looked through.
const STAMP: &str = "pruned";

fn age(path: &Path) -> Option<Duration> {
    let at = fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(SystemTime::now().duration_since(at).unwrap_or_default())
}

/// Whether `dir` was not looked through for `every`; it is now.
fn is_time(dir: &Path, every: Duration) -> bool {
    let stamp = dir.join(STAMP);
    age(&stamp).is_none_or(|since| since >= every) && fs::write(&stamp, b"\n").is_ok()
}

/// Remove from `dir` each file whose second line names a file that is no more, and what names none
/// after `kept_for` (BUG 571). Looked through once in `every`, as [`prune`] does.
pub fn prune_what_is_of_no_file(dir: &Path, kept_for: Duration, every: Duration) {
    if !is_time(dir, every) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()).filter(|p| !p.ends_with(STAMP) && p.is_file()) {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let of = text.lines().nth(1).map(Path::new).filter(|of| of.is_absolute());
        let gone = match of {
            Some(of) => !of.exists(),
            None => age(&path).is_some_and(|since| since > kept_for),
        };
        if gone {
            let _ = fs::remove_file(path);
        }
    }
}

/// Remove from `dir` the programs, and what is kept beside them, that no run has used for
/// `kept_for`: a file moved, renamed or deleted left its program there for good, and so did
/// every `strata test -` (BUG 343). A program's files share the name up to its first dot, and
/// the newest of them says when it was last used: what takes one from the
/// folder marks it. Looked through once in `every`, which a file in the folder keeps the time of: a
/// byte is written to it, for Windows leaves the date of an empty file as it was (BUG 410).
pub fn prune(dir: &Path, kept_for: Duration, every: Duration) {
    if !is_time(dir, every) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut youngest: HashMap<String, Duration> = HashMap::default();
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Some(since) = age(&path).filter(|_| name != STAMP && path.is_file()) else { continue };
        let program = name.split('.').next().unwrap_or_default().to_string();
        youngest.entry(program.clone()).and_modify(|least| *least = (*least).min(since)).or_insert(since);
        files.push((program, path));
    }
    for (program, path) in files {
        if youngest[&program] > kept_for {
            let _ = fs::remove_file(path);
        }
    }
}

/// Write the record for an output just built. What was put beside the one it replaces stays known.
pub fn write(output: &Path, key: u64, bytes: &[u8], inputs: &Inputs) -> io::Result<()> {
    let mut text = format!("{HEADER}\nkey {key:016x}\noutput {:016x}\n", content_hash(bytes));
    for (path, hash) in &inputs.files {
        text.push_str(&format!("file {hash:016x} {}\n", path.display()));
    }
    for path in &inputs.missed {
        text.push_str(&format!("missed {}\n", path.display()));
    }
    // Names with `|` between them, which no file's name holds.
    for (folder, names) in &inputs.absent {
        let names: Vec<&str> = names.iter().map(String::as_str).filter(|name| !name.contains(['|', '\n', '\r'])).collect();
        text.push_str(&format!("absent {}||{}\n", names.join("|"), folder.display()));
    }
    for path in placed(output) {
        text.push_str(&format!("placed {}\n", path.display()));
    }
    fs::write(record_path(output), text)
}

/// Whether `output` is what a build with this key would make now. Anything unexpected (no
/// record, a record that cannot be read, a file that is gone) means no.
pub fn is_fresh(output: &Path, key: u64) -> bool {
    let Ok(record) = fs::read_to_string(record_path(output)) else {
        return false;
    };
    let mut lines = record.lines();
    if lines.next() != Some(HEADER) {
        return false;
    }
    let (mut key_matches, mut output_matches) = (false, false);
    for line in lines {
        let Some((what, rest)) = line.split_once(' ') else {
            return false;
        };
        let holds = match what {
            "key" => {
                key_matches = parse_hash(rest) == Some(key);
                key_matches
            }
            "output" => {
                // Read and hashed once.
                output_matches = hash_of(output).is_some_and(|now| Some(now) == parse_hash(rest));
                output_matches
            }
            "file" => match rest.split_once(' ') {
                Some((hash, path)) => hash_of(Path::new(path)).is_some_and(|now| Some(now) == parse_hash(hash)),
                None => false,
            },
            "missed" => !Path::new(rest).exists(),
            "absent" => rest.split_once("||").is_some_and(|(names, folder)| !holds_dll(Path::new(folder), &names.split('|').map(str::to_string).collect::<Vec<_>>())),
            // A file put beside the output (`files`), which is looked at on its own.
            "placed" => true,
            _ => false,
        };
        if !holds {
            return false;
        }
    }
    key_matches && output_matches
}

/// What the record of `output` says after each `what`, in order: nothing where there is no record.
fn recorded<'t>(record: &'t str, what: &'static str) -> impl Iterator<Item = &'t str> {
    let known = record.lines().next() == Some(HEADER);
    record.lines().filter(move |_| known).filter_map(move |line| line.strip_prefix(what)?.strip_prefix(' '))
}

/// Every file `output` was made from, by its record.
pub fn files_read(output: &Path) -> Vec<PathBuf> {
    let record = fs::read_to_string(record_path(output)).unwrap_or_default();
    recorded(&record, "file").filter_map(|rest| rest.split_once(' ')).map(|(_, path)| PathBuf::from(path)).collect()
}

/// The files `strata build` put beside `output`, as paths from its folder.
pub fn placed(output: &Path) -> Vec<PathBuf> {
    let record = fs::read_to_string(record_path(output)).unwrap_or_default();
    recorded(&record, "placed").map(PathBuf::from).collect()
}

/// Make `files` the ones put beside `output`, in its record.
pub fn set_placed(output: &Path, files: &[PathBuf]) -> io::Result<()> {
    let record = fs::read_to_string(record_path(output))?;
    let mut text: String = record.lines().filter(|line| !line.starts_with("placed ")).map(|line| format!("{line}\n")).collect();
    for path in files {
        text.push_str(&format!("placed {}\n", path.display()));
    }
    fs::write(record_path(output), text)
}

fn parse_hash(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

fn hash_of(path: &Path) -> Option<u64> {
    fs::read(path).ok().map(|bytes| content_hash(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_holds_until_anything_it_names_changes() {
        let dir = std::env::temp_dir().join(format!("strata_fresh_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (source, other, absent, output) = (dir.join("a.str"), dir.join("b.str"), dir.join("c.str"), dir.join("a.exe"));
        fs::write(&source, "one").unwrap();
        fs::write(&other, "two").unwrap();
        fs::write(&output, b"program").unwrap();
        fs::create_dir_all(dir.join("libs/one")).unwrap();
        let inputs = Inputs {
            files: vec![(source.clone(), content_hash(b"one")), (other.clone(), content_hash(b"two"))],
            missed: vec![absent.clone()],
            absent: vec![(dir.join("libs"), vec!["a.dll".to_string(), "b.dll".to_string()])],
        };
        assert!(!is_fresh(&output, 7), "no record yet");
        write(&output, 7, b"program", &inputs).unwrap();
        assert!(is_fresh(&output, 7));
        assert_eq!(record_path(&output), dir.join("a.exe.built"));

        // A different request or compiler.
        assert!(!is_fresh(&output, 8));
        // A source file edited, then put back exactly as it was.
        fs::write(&other, "two!").unwrap();
        assert!(!is_fresh(&output, 7));
        fs::write(&other, "two").unwrap();
        assert!(is_fresh(&output, 7));
        // A file appearing where an import was looked for.
        fs::write(&absent, "").unwrap();
        assert!(!is_fresh(&output, 7));
        fs::remove_file(&absent).unwrap();
        assert!(is_fresh(&output, 7));
        // A DLL put where one was looked for, in a folder that was not there (BUG 907).
        let dll = dir.join("libs/two/x64/B.dll");
        fs::create_dir_all(dll.parent().unwrap()).unwrap();
        assert!(is_fresh(&output, 7));
        fs::write(&dll, "").unwrap();
        assert!(!is_fresh(&output, 7));
        fs::remove_file(&dll).unwrap();
        assert!(is_fresh(&output, 7));
        // The output replaced by something else, or gone.
        fs::write(&output, b"not the program").unwrap();
        assert!(!is_fresh(&output, 7));
        fs::remove_file(&output).unwrap();
        assert!(!is_fresh(&output, 7));
        fs::write(&output, b"program").unwrap();
        assert!(is_fresh(&output, 7));
        // A source file gone.
        fs::remove_file(&source).unwrap();
        assert!(!is_fresh(&output, 7));
        // A record that is not one.
        fs::write(&source, "one").unwrap();
        assert!(is_fresh(&output, 7));
        fs::write(record_path(&output), "something else\n").unwrap();
        assert!(!is_fresh(&output, 7));
        let _ = fs::remove_dir_all(&dir);
    }
}
