//! Stamps the compiler's library with its build: a hash of its version and of every file of its
//! source, given to the code as `STRATA_BUILD` (see `strata::BUILD`). Two programs built on the
//! library, `strata.exe` and `strata-rails.exe`, have the same one exactly when they were built from
//! the same source, which is how rails refuses a compiler from another build.

use std::fs;
use std::path::{Path, PathBuf};

// FNV-1a, as the compiler's own `content_hash`.
fn mix(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

// Every file under `dir`, in a fixed order.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = root.join("src");
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    mix(&mut hash, std::env::var("CARGO_PKG_VERSION").unwrap_or_default().as_bytes());
    let mut all = Vec::new();
    files(&src, &mut all);
    for path in &all {
        let name = path.strip_prefix(&root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        mix(&mut hash, name.as_bytes());
        mix(&mut hash, &[0]);
        mix(&mut hash, &fs::read(path).unwrap_or_default());
        mix(&mut hash, &[0]);
    }
    println!("cargo:rustc-env=STRATA_BUILD={hash:016x}");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
}
