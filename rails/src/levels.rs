//! The levels (REFERENCE.md §12, "Levels"; M333): what each runs beyond the checks, the checks each runs as
//! a project's manifest places them, and the seeds it gives `threads`.
//!
//! - `light`: `static`; the tests in `--debug`; no compiler warnings; every file as `strata fmt`
//!   writes it.
//! - `moderate`: the tests in release too; `native` over the tests; a reproducible build.
//! - `heavy`: `memory` over the tests, `threads` with a few seeds (`seeds`, 8 when not given), and
//!   the `audit`.
//! - `full`: `threads` in every order for a small test and many seeds for the rest (`full-seeds`,
//!   100 when not given); `mutate`.
//!
//! A project's `[rails]` moves a check to another level (`memory = "moderate"`) and sets the seeds;
//! `licenses` is the audit's.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::command::{Check, Level};
use strata::driver::{BuildRequest, Product};
use strata::project::{Manifest, Mode, Project};

/// The first argument that makes rails the compiler, for the tests a level runs: they run as
/// `strata test` runs them, whether or not a `strata.exe` is beside rails.
pub const AS_COMPILER: &str = "--as-strata-compiler";

/// What a project's `[rails]` says.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Checks moved to another level.
    pub placed: Vec<(Check, Level)>,
    /// The thread orders `heavy` tries, and those `full` tries beyond every order of a small test.
    pub seeds: Option<u32>,
    pub full_seeds: Option<u32>,
}

/// The `[rails]` settings of the manifest at `path`, checked.
pub fn settings(path: &Path) -> Result<Settings, String> {
    let m = Manifest::load(path)?;
    let shown = strata::locate::display(path);
    let mut s = Settings::default();
    for (name, value, line) in &m.rails {
        let at = format!("{shown}:{line}");
        match name.as_str() {
            "licenses" => {}
            "seeds" | "full-seeds" => {
                let n = value.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or(format!("{at}: `{name}` in [rails] is a number of thread orders, 1 or more, not \"{value}\""))?;
                if name == "seeds" { s.seeds = Some(n) } else { s.full_seeds = Some(n) }
            }
            _ => {
                let Some(check) = Check::ALL.into_iter().find(|c| c.name() == name) else {
                    let checks: Vec<&str> = Check::ALL.iter().map(|c| c.name()).collect();
                    return Err(format!("{at}: unknown setting `{name}` in [rails]; there are `licenses`, `seeds`, `full-seeds` and each check's level ({})", checks.join(", ")));
                };
                let level = Level::named(value).ok_or(format!("{at}: `{name}` in [rails] is the level it runs at: light, moderate, heavy or full, not \"{value}\""))?;
                s.placed.push((check, level));
            }
        }
    }
    Ok(s)
}

/// The level a check runs at, unless the project moves it.
fn home(check: Check) -> Level {
    match check {
        Check::Static => Level::Light,
        Check::Native => Level::Moderate,
        Check::Memory | Check::Threads | Check::Audit => Level::Heavy,
        Check::Mutate => Level::Full,
    }
}

/// The checks a level runs: those placed at it or below.
pub fn checks_of(level: Level, s: &Settings) -> Vec<Check> {
    Check::ALL.into_iter().filter(|c| s.placed.iter().rev().find(|(p, _)| p == c).map_or(home(*c), |(_, l)| *l) <= level).collect()
}

/// What a level runs beyond the checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    DebugTests,
    NoWarnings,
    Formatted,
    ReleaseTests,
    Reproducible,
}

pub fn steps_of(level: Level) -> Vec<Step> {
    let mut steps = vec![Step::DebugTests, Step::NoWarnings, Step::Formatted];
    if level >= Level::Moderate {
        steps.extend([Step::ReleaseTests, Step::Reproducible]);
    }
    steps
}

/// Whether `file` has `test` blocks.
pub fn has_tests(file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else { return false };
    let name = file.display().to_string();
    let parsed = strata::lexer::Lexer::new(&text, 0, &name).tokenize().and_then(|tokens| strata::parser::Parser::new(tokens, &name).parse_module());
    match parsed {
        Ok(module) => module.items.iter().any(|item| matches!(item.kind, strata::ast::ItemKind::TestDef { .. })),
        Err(_) => true,
    }
}

/// One line of what a step found or saw.
pub struct Said {
    pub finding: bool,
    pub text: String,
}

/// `file`'s tests as `strata test` runs them, in `--debug` or release, from `root`: a line for each
/// failure, and one counting them.
fn tests(file: &Path, root: &Path, debug: bool, said: &mut Vec<Said>) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(me);
    // Named whole: `file` is from the folder rails is in, and the tests run in `root`.
    let whole = std::path::absolute(file).map_err(|e| e.to_string())?;
    cmd.arg(AS_COMPILER).arg("test").arg(whole).arg("--json").current_dir(root);
    if debug {
        cmd.arg("--debug");
    }
    let out = strata::job::output(&mut cmd).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mode = if debug { "--debug" } else { "release" };
    let shown = strata::locate::display(file);
    let field = |line: &str, key: &str| -> Option<String> {
        let at = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
        let (mut value, mut letters) = (String::new(), line[at..].chars());
        while let Some(c) = letters.next().filter(|c| *c != '"') {
            value.push(if c == '\\' { letters.next()? } else { c });
        }
        Some(value)
    };
    let (mut passed, mut failed, mut skipped) = (0, 0, 0);
    for line in text.lines().filter(|l| l.starts_with('{')) {
        match field(line, "result").as_deref() {
            Some("passed") => passed += 1,
            Some("skipped") => skipped += 1,
            Some("did not build") => {
                said.push(Said { finding: true, text: format!("{shown} does not build its tests in {mode}") });
                return Ok(());
            }
            Some(other) => {
                failed += 1;
                let name = field(line, "name").unwrap_or_default();
                said.push(Said { finding: true, text: format!("the test \"{name}\" of {shown} {other} in {mode}") });
            }
            None => {}
        }
    }
    if passed + failed + skipped == 0 && !out.status.success() {
        return Err(format!("running the tests of {shown} in {mode}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let skipped = if skipped > 0 { format!(", {skipped} skipped") } else { String::new() };
    said.push(Said { finding: false, text: format!("{shown}: the tests in {mode}: {passed} passed, {failed} failed{skipped}") });
    Ok(())
}

/// Run `step` over `files` (each test file, or the one file asked for), in `project` if there is one.
pub fn run_step(step: Step, files: &[PathBuf], project: Option<&Project>, root: &Path) -> Result<Vec<Said>, String> {
    let mut said = Vec::new();
    match step {
        Step::DebugTests | Step::ReleaseTests => {
            for f in files.iter().filter(|f| has_tests(f)) {
                tests(f, root, step == Step::DebugTests, &mut said)?;
            }
        }
        Step::NoWarnings => {
            let mut seen: Vec<String> = Vec::new();
            for f in files {
                let product = if has_tests(f) { Product::Tests } else { Product::Program };
                let base = match project {
                    Some(p) => p.request(f, product, Mode::Debug, None)?,
                    None => BuildRequest { checks: true, ..BuildRequest::new(f, product) },
                };
                let typed = strata::driver::check_program(&base).map_err(|d| d.to_string())?;
                for w in &typed.warnings {
                    let text = w.to_string();
                    if !seen.contains(&text) {
                        said.push(Said { finding: true, text: format!("a compiler warning: {}", text.lines().next().unwrap_or(&text)) });
                        seen.push(text);
                    }
                }
            }
            if seen.is_empty() {
                said.push(Said { finding: false, text: "no compiler warnings".to_string() });
            }
        }
        Step::Formatted => {
            let mut sources: Vec<PathBuf> = match project {
                Some(p) => p.modules()?,
                None => Vec::new(),
            };
            for f in files {
                if !sources.contains(f) {
                    sources.push(f.clone());
                }
            }
            let mut unformatted = 0;
            for f in &sources {
                let text = strata::locate::read_text(f).map_err(|e| format!("reading {}: {e}", f.display()))?;
                let formatted = strata::fmt::format_source(&text, &f.display().to_string()).map_err(|d| d.to_string())?;
                if formatted.replace("\r\n", "\n") != text.replace("\r\n", "\n") {
                    unformatted += 1;
                    said.push(Said { finding: true, text: format!("{} is not as `strata fmt` writes it: run `strata fmt --write` on it", strata::locate::display(f)) });
                }
            }
            if unformatted == 0 {
                said.push(Said { finding: false, text: format!("every file as `strata fmt` writes it ({})", sources.len()) });
            }
        }
        Step::Reproducible => {
            let request = match project {
                Some(p) => match (p.entry(), p.package.kind) {
                    (Some(entry), strata::project::TargetKind::Exe) => Some(p.request(&entry, Product::Program, Mode::Release, None)?),
                    (Some(entry), strata::project::TargetKind::Gui) => Some(p.request(&entry, Product::Windowed, Mode::Release, None)?),
                    _ => files.iter().find(|f| has_tests(f)).map(|f| p.request(f, Product::Tests, Mode::Release, None)).transpose()?,
                },
                None => files.first().map(|f| BuildRequest::new(f, if has_tests(f) { Product::Tests } else { Product::Program })),
            };
            if let Some(request) = request {
                let a = strata::driver::build(&request).map_err(|d| d.to_string())?;
                let b = strata::driver::build(&request).map_err(|d| d.to_string())?;
                let (a, b) = (a.bytes().unwrap_or_default(), b.bytes().unwrap_or_default());
                if a == b {
                    said.push(Said { finding: false, text: format!("a reproducible build: the same {} bytes, built twice", a.len()) });
                } else {
                    let at = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
                    said.push(Said { finding: true, text: format!("two builds differ, first at byte {at} ({} and {} bytes)", a.len(), b.len()) });
                }
            }
        }
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_level_runs_the_one_below_and_a_manifest_moves_a_check() {
        let none = Settings::default();
        assert_eq!(checks_of(Level::Light, &none), vec![Check::Static]);
        assert_eq!(checks_of(Level::Moderate, &none), vec![Check::Native, Check::Static]);
        assert_eq!(checks_of(Level::Heavy, &none), vec![Check::Memory, Check::Threads, Check::Native, Check::Static, Check::Audit]);
        assert_eq!(checks_of(Level::Full, &none), Check::ALL.to_vec());
        let moved = Settings { placed: vec![(Check::Memory, Level::Moderate), (Check::Static, Level::Heavy)], ..Settings::default() };
        assert_eq!(checks_of(Level::Light, &moved), Vec::<Check>::new());
        assert_eq!(checks_of(Level::Moderate, &moved), vec![Check::Memory, Check::Native]);
        assert_eq!(steps_of(Level::Light), vec![Step::DebugTests, Step::NoWarnings, Step::Formatted]);
        assert_eq!(steps_of(Level::Full).len(), 5);
    }

    #[test]
    fn a_manifests_rails_settings_are_checked() {
        let dir = std::env::temp_dir().join(format!("strata_rails_levels_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("strata.toml");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            settings(&path)
        };
        let s = read("[package]\nname = \"game\"\n[rails]\nmemory = \"moderate\"\nseeds = \"20\"\nfull-seeds = \"500\"\nlicenses = \"MIT\"\n").unwrap();
        assert_eq!(s, Settings { placed: vec![(Check::Memory, Level::Moderate)], seeds: Some(20), full_seeds: Some(500) });
        assert!(read("[package]\nname = \"game\"\n[rails]\nmemory = \"often\"\n").unwrap_err().contains(":4: `memory` in [rails] is the level it runs at"));
        assert!(read("[package]\nname = \"game\"\n[rails]\nseeds = \"0\"\n").unwrap_err().contains(":4: `seeds` in [rails] is a number of thread orders, 1 or more"));
        assert!(read("[package]\nname = \"game\"\n[rails]\nfast = \"yes\"\n").unwrap_err().contains(":4: unknown setting `fast` in [rails]"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
