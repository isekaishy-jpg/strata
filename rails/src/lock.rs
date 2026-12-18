//! Rails runs exactly the IR its compiler makes and checks exactly the `std` that compiler uses, so
//! it refuses a compiler from another build (REFERENCE.md §12, "A tool of its own"). Both programs carry
//! the build of the compiler's library they were made from (`strata::BUILD`, a hash of its source).
//!
//! Started by `strata rails`, rails is told that compiler's build. Started on its own, it asks the
//! `strata.exe` beside it, if there is one: that is the compiler a person runs beside rails.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What `strata rails` gives rails: the compiler's build, and the compiler's own path.
pub const BUILD_VAR: &str = "STRATA_RAILS_COMPILER_BUILD";
pub const COMPILER_VAR: &str = "STRATA_RAILS_COMPILER";

/// The compiler rails is to work beside, and why it may not.
pub fn check() -> Result<(), String> {
    let mine = strata::BUILD;
    if let Ok(theirs) = std::env::var(BUILD_VAR) {
        let compiler = std::env::var(COMPILER_VAR).unwrap_or_else(|_| "strata.exe".to_string());
        return agree(mine, theirs.trim(), Path::new(&compiler));
    }
    let Some(beside) = compiler_beside() else { return Ok(()) };
    let asked = Command::new(&beside).args(["version", "--build"]).output();
    let theirs = match asked {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => String::new(),
    };
    agree(mine, &theirs, &beside)
}

/// The `strata.exe` in rails' own folder.
fn compiler_beside() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let compiler = exe.with_file_name("strata.exe");
    compiler.is_file().then_some(compiler)
}

fn agree(mine: &str, theirs: &str, compiler: &Path) -> Result<(), String> {
    if theirs == mine {
        return Ok(());
    }
    let what = if theirs.is_empty() { "a build that does not say which it is".to_string() } else { format!("build {theirs}") };
    Err(format!(
        "strata-rails is from compiler build {mine}, but {} is {what}: rails must run exactly the IR and check exactly the std that its compiler makes, so install the two from one build",
        strata::locate::display(compiler)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_build_agrees() {
        assert!(agree("00ab", "00ab", Path::new("strata.exe")).is_ok());
        let refused = agree("00ab", "00cd", Path::new("strata.exe")).unwrap_err();
        assert!(refused.contains("compiler build 00ab, but strata.exe is build 00cd"), "{refused}");
        let silent = agree("00ab", "", Path::new("strata.exe")).unwrap_err();
        assert!(silent.contains("a build that does not say which it is"), "{silent}");
    }
}
