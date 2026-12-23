//! What `strata new` writes.

use std::fs;
use std::path::{Path, PathBuf};

use super::manifest::{check_kit_name, check_name};

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// Refuse to write `file` in `dir` where there is one.
fn not_taken(dir: &Path, file: &Path) -> Result<(), String> {
    if dir.join(file).exists() { Err(format!("{} already holds a {}", dir.display(), file.display())) } else { Ok(()) }
}

/// Make the `src` folder of a new package in `dir`. Nothing that is already there is written
/// over: a folder holding a manifest, or the source file `starter` would be written to, is
/// refused before anything is made.
fn source_folder(dir: &Path, starter: &str) -> Result<PathBuf, String> {
    not_taken(dir, Path::new("strata.toml"))?;
    not_taken(dir, &Path::new("src").join(starter))?;
    let src = dir.join("src");
    fs::create_dir_all(&src).map_err(|e| format!("failed to create {}: {e}", src.display()))?;
    Ok(src)
}

/// Scaffold a program: a manifest and a `main` that prints a greeting. Returns the manifest's path.
pub fn scaffold_project(dir: &Path, name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    let src = source_folder(dir, "main.str")?;
    let manifest_path = dir.join("strata.toml");
    write(
        &manifest_path,
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"exe\"\nentry = \"src/main.str\"\n"),
    )?;
    write(
        &src.join("main.str"),
        &format!("use std.io\n\nup fn main() -> i64 {{\n    io.println(\"Hello from {name}!\")\n    return 0\n}}\n"),
    )?;
    Ok(manifest_path)
}

/// Scaffold a megakit (SPEC.md): its manifest, with `kind = "megakit"` and one member, `core`,
/// a kit with a starter module and a test, imported as `kit.<name>.core.core`. Returns the
/// megakit's manifest's path.
pub fn scaffold_megakit(dir: &Path, name: &str) -> Result<PathBuf, String> {
    check_kit_name(name)?;
    not_taken(dir, Path::new("strata.toml"))?;
    let core = dir.join("core");
    let src = source_folder(&core, "core.str")?;
    let manifest_path = dir.join("strata.toml");
    write(&manifest_path, &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"megakit\"\n\n[workspace]\nmembers = [\"core\"]\n"))?;
    write(&core.join("strata.toml"), "[package]\nname = \"core\"\nkind = \"kit\"\n")?;
    write(
        &src.join("core.str"),
        &format!(
            "/// Add two numbers. Code that uses this megakit writes `use kit.{name}.core.core` and calls `core.add(a, b)`.\nup fn add(a: i64, b: i64) -> i64 {{\n    return a + b\n}}\n\ntest \"add\" {{\n    assert(add(2, 3) == 5)\n}}\n"
        ),
    )?;
    Ok(manifest_path)
}

/// Scaffold a kit: a manifest with `kind = "kit"` and a starter module with a test. Returns the
/// manifest's path. The starter module is `src/core.str`, imported as `kit.<name>.core`.
pub fn scaffold_kit(dir: &Path, name: &str) -> Result<PathBuf, String> {
    check_kit_name(name)?;
    let src = source_folder(dir, "core.str")?;
    let manifest_path = dir.join("strata.toml");
    write(&manifest_path, &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"kit\"\n"))?;
    write(
        &src.join("core.str"),
        &format!(
            "/// Add two numbers. Code that uses this kit writes `use kit.{name}.core` and calls `core.add(a, b)`.\nup fn add(a: i64, b: i64) -> i64 {{\n    return a + b\n}}\n\ntest \"add\" {{\n    assert(add(2, 3) == 5)\n}}\n"
        ),
    )?;
    Ok(manifest_path)
}
