//! Whether an output is still what a build would make.
//!
//! Beside each output sits a small record of what it was made from: the key of the build
//! request and compiler, the contents of every source file read, every place an import was
//! looked for and not found, and the contents of the output itself. The output is up to date
//! when all of that still holds. Files are compared by content, never by time, so copying a
//! project or restoring a file does not cause a rebuild and an edit is never missed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::module::{Inputs, content_hash};

const HEADER: &str = "strata-built 1";

/// Where the record for an output is kept: beside it, as `name.exe.built`.
pub fn record_path(output: &Path) -> PathBuf {
    let mut name = output.file_name().unwrap_or_default().to_os_string();
    name.push(".built");
    output.with_file_name(name)
}

/// Write the record for an output just built.
pub fn write(output: &Path, key: u64, bytes: &[u8], inputs: &Inputs) -> io::Result<()> {
    let mut text = format!("{HEADER}\nkey {key:016x}\noutput {:016x}\n", content_hash(bytes));
    for (path, hash) in &inputs.files {
        text.push_str(&format!("file {hash:016x} {}\n", path.display()));
    }
    for path in &inputs.missed {
        text.push_str(&format!("missed {}\n", path.display()));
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
            _ => false,
        };
        if !holds {
            return false;
        }
    }
    key_matches && output_matches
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
        let inputs = Inputs {
            files: vec![(source.clone(), content_hash(b"one")), (other.clone(), content_hash(b"two"))],
            missed: vec![absent.clone()],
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
