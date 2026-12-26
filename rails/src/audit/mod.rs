//! `audit` (REFERENCE.md §12; M332): what a release needs beyond correct code.
//!
//! - **Coverage**: each test file's tests run once with a mark at every line of code of the project's
//!   own modules, through the test runner's room for it (as `mutate` marks its points); each
//!   module's lines no test reached are listed, an arm of a `match` on a line of its own too.
//! - **A reproducible build**: the program (a kit's tests, for a kit) built twice, the bytes
//!   compared.
//! - **The interface**: a kit's `up` declarations against an installed version of it, `--against`
//!   or the only other one installed; one removed or changed is a breaking change.
//! - **Dependencies**: each kit used, with the version it is pinned to; one used from its folder is
//!   no release.
//! - **Licences**: the project's `license` and each kit's, SPDX expressions read with
//!   `kit.data.spdx`, against the licences the project accepts (`[rails] licenses`), or with none
//!   given only listed, a kit with none or one that cannot be read reported.
//! - **The stack**: the compiler's warnings that a function takes a quarter or more of it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use strata::driver::{BuildRequest, ExtraPass, Product};
use strata::ir::{Instr, IrGlobal, IrProgram, MemSize, is_stds};
use strata::locate::{Entry, Way};
use strata::project::{Manifest, Mode, Project, Store, TargetKind};

use crate::mutate::{functions, norm, report_before_the_end, run_tests, unused};

/// One line of the audit: a finding a release should not ship with, or what was seen.
#[derive(Debug, Clone)]
pub struct Said {
    pub finding: bool,
    pub text: String,
}

fn seen(text: String) -> Said {
    Said { finding: false, text }
}

fn finding(text: String) -> Said {
    Said { finding: true, text }
}

// ------------------------------------------------------------------ coverage

/// Mark every statement of `ours` (the project's own source files, in plain form): a byte of a
/// table `std.testrun` is pointed at, which the runner reports for each test. `points` gets each
/// mark's file and line.
fn coverage_pass(ir: &mut IrProgram, ours: &BTreeSet<String>, points: &Mutex<Vec<(String, u32)>>) {
    let Some(count) = ir.globals.iter().position(|g| is_stds(&ir.module_files, &g.name, "testrun", "reached_count")) else { return };
    let prefix = ir.globals[count].name.trim_end_matches("reached_count").to_string();
    let Some(reached) = ir.globals.iter().position(|g| g.name == format!("{prefix}reached")) else { return };
    let mine: Vec<Option<String>> = ir.files.iter().map(|f| ours.contains(&norm(f)).then(|| f.clone())).collect();
    let table = ir.globals.len();
    let mut found: Vec<(String, u32)> = Vec::new();
    let mut keys: HashMap<(usize, u32), i64> = HashMap::new();
    for f in &mut ir.functions {
        if f.name.starts_with("__strata_test") {
            continue;
        }
        for b in &mut f.blocks {
            let mut out = Vec::with_capacity(b.instrs.len() + 8);
            for ins in std::mem::take(&mut b.instrs) {
                let at = match &ins {
                    Instr::Pos { file, line, .. } => mine.get(*file as usize).cloned().flatten().map(|name| (*file as usize, *line, name)),
                    _ => None,
                };
                out.push(ins);
                let Some((file, line, name)) = at else { continue };
                let p = *keys.entry((file, line)).or_insert_with(|| {
                    found.push((name, line));
                    found.len() as i64 - 1
                });
                let mut reg = || {
                    f.vreg_types.push(strata::ir::IrTy::I64);
                    f.vreg_types.len() - 1
                };
                let (ta, at, one) = (reg(), reg(), reg());
                out.push(Instr::GlobalAddr { dst: ta, global_id: table });
                out.push(Instr::AddImm { dst: at, src: ta, imm: p });
                out.push(Instr::ConstInt { dst: one, val: 1 });
                out.push(Instr::Store { addr: at, val: one, size: MemSize::B1 });
            }
            b.instrs = out;
        }
    }
    if found.is_empty() {
        return;
    }
    let n = found.len();
    ir.globals.push(IrGlobal {
        id: table,
        name: "__rails_covered".to_string(),
        size: n.max(8),
        init_bytes: vec![0; n.max(8)],
        init_str: None,
        init_strs: Vec::new(),
        init_fns: Vec::new(),
        init_self: Vec::new(),
        read_only: false,
        align: 8,
        thread_local: false,
    });
    // The program points `testrun` at the table, and says how long it is, before anything else.
    if let Some(entry) = ir.entry_fn
        && let Some(f) = ir.functions.iter_mut().find(|f| f.id == entry)
    {
        let mut reg = || {
            f.vreg_types.push(strata::ir::IrTy::I64);
            f.vreg_types.len() - 1
        };
        let (t, r, c, ca) = (reg(), reg(), reg(), reg());
        let start = vec![
            Instr::GlobalAddr { dst: t, global_id: table },
            Instr::GlobalAddr { dst: r, global_id: reached },
            Instr::Store { addr: r, val: t, size: MemSize::B8 },
            Instr::ConstInt { dst: c, val: n as i64 },
            Instr::GlobalAddr { dst: ca, global_id: count },
            Instr::Store { addr: ca, val: c, size: MemSize::B8 },
        ];
        f.blocks[0].instrs.splice(0..0, start);
    }
    report_before_the_end(ir, &prefix);
    *points.lock().unwrap() = found;
}

/// A program built twice, and the first build's warnings.
type Twice = (Vec<u8>, Vec<u8>, Vec<String>);

/// Each source file's statements, and those some test reached.
type Lines = BTreeMap<String, (BTreeSet<u32>, BTreeSet<u32>)>;

/// Run each test file's tests with the project's statements marked: what they reached, by file,
/// and how many tests there were; the builds' warnings go to `warnings`.
fn coverage(test_files: &[PathBuf], ours: &BTreeSet<String>, project: Option<&Project>, root: &Path, warnings: &mut Vec<String>) -> Result<(Lines, usize), String> {
    let mut lines: Lines = BTreeMap::new();
    let mut tests = 0;
    let temp = crate::started::Folder::new("audit")?;
    for tf in test_files {
        let points = Arc::new(Mutex::new(Vec::new()));
        let (p2, o2) = (Arc::clone(&points), ours.clone());
        // A `--debug` build: its IR keeps where each statement is.
        let base = match project {
            Some(p) => p.request(tf, Product::Tests, Mode::Debug, None)?,
            None => BuildRequest { checks: true, ..BuildRequest::new(tf, Product::Tests) },
        };
        let request = BuildRequest {
            debug_info: None,
            extra_pass: Some(ExtraPass { name: "rails audit".to_string(), run: Arc::new(move |ir: &mut IrProgram| coverage_pass(ir, &o2, &p2)) }),
            ..base
        };
        let built = strata::driver::build(&request).map_err(|d| d.to_string())?;
        warnings.extend(built.warnings.iter().map(|w| w.to_string()));
        let points = points.lock().unwrap().clone();
        for (file, line) in &points {
            lines.entry(file.clone()).or_default().0.insert(*line);
        }
        tests += built.tests.len();
        let Some(bytes) = built.bytes() else { continue };
        if built.tests.is_empty() {
            continue;
        }
        let exe = temp.write("covered.exe", bytes)?;
        let read: Vec<PathBuf> = built.inputs.files.iter().map(|f| f.0.clone()).collect();
        let files = strata::project::files::told(&exe, &request, &read)?;
        let every: Vec<usize> = (0..built.tests.len()).collect();
        let results = run_tests(&exe, &files, root, temp.path(), &every, &built.tests, 0, Duration::from_secs(600), Duration::MAX)?;
        for r in results.values() {
            for p in &r.reached {
                if let Some((file, line)) = points.get(*p as usize) {
                    lines.entry(file.clone()).or_default().1.insert(*line);
                }
            }
        }
    }
    Ok((lines, tests))
}

/// `file` as a reader knows it: relative to `root` when inside it, without Windows' `\\?\`.
fn shown(file: &str, root: &Path) -> String {
    let plain = file.strip_prefix(r"\\?\").unwrap_or(file);
    let root = root.display().to_string();
    let root = root.strip_prefix(r"\\?\").unwrap_or(&root).to_string();
    match plain.get(..root.len()) {
        Some(head) if head.eq_ignore_ascii_case(&root) => plain[root.len()..].trim_start_matches(['\\', '/']).to_string(),
        _ => plain.to_string(),
    }
}

/// Lines written as runs: `3-5, 9`.
fn runs(lines: &[u32]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j + 1 < lines.len() && lines[j + 1] == lines[j] + 1 {
            j += 1;
        }
        out.push(if j == i { lines[i].to_string() } else { format!("{}-{}", lines[i], lines[j]) });
        i = j + 1;
    }
    out.join(", ")
}

// ------------------------------------------------------------------ the interface

/// A kit's `up` declarations, by module and by name, each as `strata fmt` writes it: a function's
/// signature, a type whole, a constant's or variable's type, a `use` passed on. What a comment says
/// is no part of them, and a type that is not written is the one the compiler gives (BUG 608).
pub fn interface(src: &Path) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
    let mut files = Vec::new();
    collect(src, &Way::from(src), &mut files).map_err(|e| format!("reading {}: {e}", src.display()))?;
    let mut out = BTreeMap::new();
    for file in files {
        let rel = file.strip_prefix(src).unwrap_or(&file).with_extension("").to_string_lossy().replace('\\', ".");
        let text = strata::locate::read_text(&file).map_err(|e| format!("reading {}: {e}", file.display()))?;
        let formatted = strata::fmt::format_source(&text, &file.display().to_string()).map_err(|d| d.to_string())?;
        let mut decls = declarations(&formatted);
        if decls.values().any(|d| untyped(d)) {
            let types = global_types(&file);
            for d in decls.values_mut().filter(|d| untyped(d)) {
                if let Some(ty) = d.rsplit(' ').next().and_then(|name| types.get(name)) {
                    d.push_str(&format!(": {ty}"));
                }
            }
        }
        out.insert(rel, decls);
    }
    Ok(out)
}

/// Whether `decl` is of a constant or a variable whose type is not written.
fn untyped(decl: &str) -> bool {
    let of_value = |kind: &str| decl.starts_with(&format!("up {kind} ")) || decl.starts_with(&format!("up threadlocal {kind} "));
    (of_value("let") || of_value("var")) && !decl.contains(": ")
}

/// The type of each constant and variable of the module in `file`; none when it does not pass the
/// checker, as an old version may not.
fn global_types(file: &Path) -> BTreeMap<String, String> {
    let request = crate::request_for(file, Product::Check { needs_main: false, tests: false });
    let Some(typed) = request.ok().and_then(|r| strata::driver::check_program(&r).ok()) else { return BTreeMap::new() };
    let same = |f: &str| strata::locate::identity(file).is_ok_and(|id| norm(&id.display().to_string()) == norm(f));
    let Some(module) = typed.module_files.iter().position(|f| same(f)) else { return BTreeMap::new() };
    let mark = format!("m{module}_");
    typed.globals.iter().filter_map(|g| Some((g.name.strip_prefix(&mark)?.to_string(), typed.types.display_ty(&g.ty)))).collect()
}

/// `line` without the comment that ends it.
fn uncommented(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => return line[..i].trim_end(),
            // A string, in which a `\` escapes unless it is raw, or a character.
            quote @ (b'"' | b'\'') => {
                let raw = i > 0 && b[i - 1] == b'r';
                i += 1;
                while i < b.len() && b[i] != quote {
                    i += if b[i] == b'\\' && !raw { 2 } else { 1 };
                }
            }
            _ => {}
        }
        i += 1;
    }
    line
}

fn collect(dir: &Path, way: &Way, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let p = entry.path();
        match way.on(&entry) {
            Entry::Folder(way) => collect(&p, &way, out)?,
            Entry::File if p.extension().is_some_and(|e| e == "str") => out.push(p),
            _ => {}
        }
    }
    Ok(())
}

/// `text` with its raw strings written as others are, each on one line: what stands in one looks like
/// code, and is none.
fn without_raw_strings(text: &str) -> String {
    let tokens = strata::lexer::Lexer::new(text, 0, "").tokenize().unwrap_or_default();
    let (mut out, mut done) = (String::with_capacity(text.len()), 0);
    for token in tokens {
        let at = token.span.start()..token.span.end();
        if let strata::lexer::TokenKind::Str(says) = &token.kind
            && text[at.clone()].starts_with('r')
        {
            out.push_str(&text[done..at.start]);
            out.push_str(&strata::fmt::string_literal(says));
            done = at.end;
        }
    }
    out.push_str(&text[done..]);
    out
}

/// The `up` declarations of formatted source, by kind and name.
fn declarations(text: &str) -> BTreeMap<String, String> {
    let text = without_raw_strings(text);
    let lines: Vec<&str> = text.lines().map(uncommented).filter(|l| !l.is_empty()).collect();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        i += 1;
        let Some(mut rest) = line.strip_prefix("up ") else { continue };
        // What comes before the kind, `extern` and its DLL among it, is of the declaration and not its name.
        while !["fn ", "let ", "var ", "type ", "use "].iter().any(|k| rest.starts_with(k)) {
            let Some((_, after)) = rest.split_once(' ') else { break };
            rest = after;
        }
        let (kind, body) = rest.split_once(' ').unwrap_or((rest, ""));
        let name: String = body.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
        let decl = match kind {
            "fn" => {
                // A long signature is several lines, to the one that closes it.
                let mut whole = line.to_string();
                if line.ends_with('(') {
                    while i < lines.len() {
                        let next = lines[i].trim();
                        whole.push('\n');
                        whole.push_str(next);
                        i += 1;
                        if next.starts_with(')') {
                            break;
                        }
                    }
                }
                whole.trim_end_matches('{').trim_end().to_string()
            }
            "let" | "var" => line.split(" = ").next().unwrap_or(line).to_string(),
            "type" => {
                // The whole type: its fields or its choices are its interface too.
                let mut whole = line.to_string();
                let indent = lines[i - 1].len() - line.len();
                while i < lines.len() {
                    let next = lines[i];
                    let deeper = next.len() - next.trim_start().len() > indent;
                    let closes = next.trim_start().starts_with('}') && next.len() - next.trim_start().len() == indent;
                    if !(deeper || closes) || next.trim().is_empty() {
                        break;
                    }
                    whole.push('\n');
                    whole.push_str(next.trim_end());
                    i += 1;
                    if closes {
                        break;
                    }
                }
                whole
            }
            _ => line.to_string(),
        };
        out.insert(format!("{kind} {name}"), decl);
    }
    out
}

/// What changed in a kit's interface from `old` to `new`: what was removed or changed (breaking),
/// and how many were added.
pub fn compare(old: &BTreeMap<String, BTreeMap<String, String>>, new: &BTreeMap<String, BTreeMap<String, String>>) -> (Vec<String>, usize) {
    let mut breaking = Vec::new();
    let mut added = 0;
    for (module, decls) in old {
        let Some(now) = new.get(module) else {
            breaking.push(format!("module {module} was removed"));
            continue;
        };
        for (key, was) in decls {
            match now.get(key) {
                None => breaking.push(format!("{module}: `{}` was removed", was.lines().next().unwrap_or(was))),
                // Of one the compiler did not give the type of, nothing can be said.
                Some(is) if is != was && !(untyped(is) || untyped(was)) => breaking.push(format!("{module}: `{}` became `{}`", flat(was), flat(is))),
                _ => {}
            }
        }
        added += now.keys().filter(|k| !decls.contains_key(*k)).count();
    }
    for (module, decls) in new {
        if !old.contains_key(module) {
            added += decls.len();
        }
    }
    (breaking, added)
}

fn flat(decl: &str) -> String {
    decl.lines().map(str::trim).collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------ licences

/// Judge `licences` (each `Some(expression)`) against `accepted`, with the toolchain's
/// `kit.data.spdx`: for `accepted` itself and then each licence, `ok`, `no`, or `bad <why>`.
fn judge(accepted: Option<&str>, licences: &[String]) -> Result<Vec<String>, String> {
    let temp = crate::started::Folder::new("licences")?;
    let source = temp.write("licences.str", include_bytes!("licences.str"))?;
    let built = strata::driver::build(&BuildRequest::new(&source, Product::Program)).map_err(|d| d.to_string())?;
    let exe = temp.write("licences.exe", built.bytes().ok_or("the licence checker was not made")?)?;
    let out = std::process::Command::new(&exe).arg(accepted.unwrap_or("-")).args(licences).output().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let said: Vec<String> = text.lines().map(str::to_string).collect();
    if said.len() != licences.len() + 1 {
        return Err(format!("the licence checker answered {} times for {} licences", said.len(), licences.len() + 1));
    }
    Ok(said)
}

// ------------------------------------------------------------------ the audit

/// Audit the project `file` belongs to (or `file` alone, outside one).
pub fn run(file: &Path, against: Option<&str>) -> Result<Vec<Said>, String> {
    let here = std::env::current_dir().unwrap_or_default();
    let folder = file.parent().map(|p| here.join(p)).unwrap_or_else(|| here.clone());
    let folder = strata::locate::identity(&folder).unwrap_or(folder);
    let project = Project::find(&folder)?;
    let root = project.as_ref().map(|p| p.root.clone()).unwrap_or(folder);
    let mut said = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // The project's own modules, and the files whose tests run.
    let (ours, test_files): (BTreeSet<String>, Vec<PathBuf>) = match &project {
        Some(p) => {
            let mut ours: BTreeSet<String> = p.modules()?.iter().map(|m| norm(&strata::locate::identity(m).unwrap_or(m.clone()).display().to_string())).collect();
            let tests = p.test_files()?;
            for t in &tests {
                ours.insert(norm(&strata::locate::identity(t).unwrap_or(t.clone()).display().to_string()));
            }
            (ours, tests)
        }
        None => {
            let id = strata::locate::identity(file).map_err(|e| format!("{}: {e}", file.display()))?;
            (BTreeSet::from([norm(&id.display().to_string())]), vec![id])
        }
    };
    let (lines, tests) = if test_files.is_empty() { (BTreeMap::new(), 0) } else { coverage(&test_files, &ours, project.as_ref(), &root, &mut warnings)? };
    if tests == 0 {
        let what = match &project {
            Some(p) => p.package.name.clone(),
            None => shown(&file.display().to_string(), &root),
        };
        said.push(finding(format!("coverage: {what} has no tests")));
    } else {
        for (file, (all, reached)) in &lines {
            let shown = shown(file, &root);
            let missed: Vec<u32> = all.difference(reached).copied().collect();
            // A generic function is compiled for the types it is used with, so one no test uses has no lines here.
            let unused = unused(file, all);
            if !unused.is_empty() {
                said.push(finding(format!("coverage: {shown}: no test uses {}", unused.join(", "))));
            }
            let pct = if all.is_empty() { 100 } else { reached.len() * 100 / all.len() };
            if missed.is_empty() && !unused.is_empty() {
                // Not every line, then.
            } else if missed.is_empty() {
                said.push(seen(format!("coverage: {shown}: every line of code reached ({})", all.len())));
            } else {
                said.push(finding(format!("coverage: {shown}: {} of {} lines of code reached ({pct}%); not reached: line{} {}", reached.len(), all.len(), if missed.len() == 1 { "" } else { "s" }, runs(&missed))));
            }
        }
        for m in &ours {
            if !lines.keys().any(|f| norm(f) == *m) {
                let shown = shown(m, &root);
                said.push(if functions(m).is_some_and(|f| f.is_empty()) {
                    seen(format!("coverage: {shown}: it has no code to reach"))
                } else {
                    finding(format!("coverage: {shown}: no test reaches it"))
                });
            }
        }
    }

    // A reproducible build: the program, or a kit's tests, built twice.
    let twice = |request: &BuildRequest| -> Result<Twice, String> {
        let a = strata::driver::build(request).map_err(|d| d.to_string())?;
        let b = strata::driver::build(request).map_err(|d| d.to_string())?;
        Ok((a.bytes().unwrap_or_default().to_vec(), b.bytes().unwrap_or_default().to_vec(), a.warnings.iter().map(|w| w.to_string()).collect()))
    };
    let request = match &project {
        Some(p) => match (p.entry(), p.package.kind) {
            (Some(entry), TargetKind::Exe) => Some(p.request(&entry, Product::Program, Mode::Release, None)?),
            (Some(entry), TargetKind::Gui) => Some(p.request(&entry, Product::Windowed, Mode::Release, None)?),
            _ => match test_files.first() {
                Some(t) => Some(p.request(t, Product::Tests, Mode::Release, None)?),
                None => None,
            },
        },
        None => Some(BuildRequest::new(test_files.first().map(PathBuf::as_path).unwrap_or(file), Product::Tests)),
    };
    if let Some(request) = request {
        let (a, b, w) = twice(&request)?;
        warnings.extend(w);
        if a == b {
            said.push(seen(format!("build: the same {} bytes, built twice", a.len())));
        } else {
            let at = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            said.push(finding(format!("build: two builds differ, first at byte {at} ({} and {} bytes)", a.len(), b.len())));
        }
    }

    if let Some(p) = &project {
        // The interface, for a kit, against an installed version of it.
        if p.package.kind == TargetKind::Kit {
            let store = Store::open()?;
            let others: Vec<String> = store.installed().into_iter().filter(|(n, v)| *n == p.package.name && *v != p.package.version).map(|(_, v)| v).collect();
            let chosen = match (against, others.len()) {
                (Some(v), _) => Some(v.to_string()),
                (None, 1) => Some(others[0].clone()),
                (None, 0) => {
                    said.push(seen(format!("interface: no other version of {} is installed to compare with", p.package.name)));
                    None
                }
                (None, _) => {
                    said.push(seen(format!("interface: {} versions of {} are installed ({}); name the one this replaces with --against", others.len(), p.package.name, others.join(", "))));
                    None
                }
            };
            if let Some(v) = chosen {
                let dir = store.kit_dir(&p.package.name, &v);
                if !dir.is_dir() {
                    return Err(format!("{} {v} is not installed (looked in {})", p.package.name, strata::locate::display(&dir)));
                }
                let (breaking, added) = compare(&interface(&dir.join("src"))?, &interface(&p.src_dir())?);
                for b in &breaking {
                    said.push(finding(format!("interface: against {} {v}, a breaking change: {b}", p.package.name)));
                }
                said.push(seen(format!("interface: against {} {v}: {} breaking change{}, {added} declaration{} added", p.package.name, breaking.len(), if breaking.len() == 1 { "" } else { "s" }, if added == 1 { "" } else { "s" })));
            }
        }

        // Dependencies and their licences.
        let mut kits: Vec<(String, Option<String>)> = Vec::new();
        if !p.dependencies.is_empty() {
            for (name, version, src) in Store::open()?.resolve(&p.dependencies, &p.package.name)? {
                let licence = src.parent().and_then(|d| Manifest::load(&d.join(strata::project::MANIFEST_NAME)).ok()).and_then(|m| m.package).and_then(|k| k.license);
                said.push(seen(format!("dependency: {name} {version}, installed")));
                kits.push((format!("{name} {version}"), licence));
            }
        }
        for (name, folder) in &p.dev_dependencies {
            said.push(finding(format!("dependency: {name} is used from its folder ({}), which is no release: make it a version in [dependencies]", strata::locate::display(folder))));
            let licence = Manifest::load(&folder.join(strata::project::MANIFEST_NAME)).ok().and_then(|m| m.package).and_then(|k| k.license);
            kits.push((name.clone(), licence));
        }
        for (name, src) in &p.workspace_kits {
            if *name == p.package.name {
                continue;
            }
            said.push(seen(format!("dependency: {name}, a member of the workspace")));
            let licence = src.parent().and_then(|d| Manifest::load(&d.join(strata::project::MANIFEST_NAME)).ok()).and_then(|m| m.package).and_then(|k| k.license);
            kits.push((name.clone(), licence));
        }
        let accepted = Manifest::load(&p.root.join(strata::project::MANIFEST_NAME)).ok().and_then(|m| m.rails_setting("licenses").map(str::to_string));
        let own = p.package.license.clone();
        if own.is_none() {
            said.push(finding(format!("licence: {} states none: give `license` in [package], an SPDX expression", p.package.name)));
        }
        let mut asked: Vec<String> = Vec::new();
        if let Some(l) = &own {
            asked.push(l.clone());
        }
        asked.extend(kits.iter().filter_map(|(_, l)| l.clone()));
        let answers = judge(accepted.as_deref(), &asked)?;
        if let Some(bad) = answers[0].strip_prefix("bad ") {
            said.push(finding(format!("licence: the licences accepted, `{}`, cannot be read: {}", accepted.clone().unwrap_or_default(), why(bad))));
        }
        let usable = !answers[0].starts_with("bad") && accepted.is_some();
        let mut k = 1;
        if let Some(l) = &own {
            match answers[k].as_str() {
                a if a.starts_with("bad ") => said.push(finding(format!("licence: {}'s own, `{l}`, cannot be read: {}", p.package.name, why(&a[4..])))),
                _ => said.push(seen(format!("licence: {} is offered under {l}", p.package.name))),
            }
            k += 1;
        }
        for (kit, licence) in &kits {
            let Some(l) = licence else {
                said.push(finding(format!("licence: kit {kit} states none")));
                continue;
            };
            match answers[k].as_str() {
                a if a.starts_with("bad ") => said.push(finding(format!("licence: kit {kit}'s, `{l}`, cannot be read: {}", why(&a[4..])))),
                "no" if usable => said.push(finding(format!("licence: kit {kit} is offered under {l}, which is not among the licences accepted ({})", accepted.clone().unwrap_or_default()))),
                _ => said.push(seen(format!("licence: kit {kit} is offered under {l}"))),
            }
            k += 1;
        }
    }

    // The stack: the compiler's warnings that a function takes much of it, each once.
    let mut stack: BTreeSet<String> = BTreeSet::new();
    for w in warnings.iter().filter(|w| w.contains(" of stack")) {
        stack.insert(w.clone());
    }
    for w in stack {
        said.push(finding(format!("stack: {w}")));
    }
    Ok(said)
}

/// `<byte> <why>` from the checker, said as words.
fn why(bad: &str) -> String {
    match bad.split_once(' ') {
        Some((at, why)) => format!("{why} (at byte {at})"),
        None => bad.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_shown_from_its_project() {
        let root = Path::new(r"C:\Games\Shapes");
        assert_eq!(shown(r"\\?\C:\Games\Shapes\src\area.str", root), r"src\area.str");
        assert_eq!(shown(r"c:\games\shapes\src\area.str", root), r"src\area.str");
        assert_eq!(shown(r"C:\Other\x.str", root), r"C:\Other\x.str");
    }

    #[test]
    fn statements_not_reached_are_written_as_runs() {
        assert_eq!(runs(&[3, 4, 5, 9, 11, 12]), "3-5, 9, 11-12");
        assert_eq!(runs(&[7]), "7");
    }

    #[test]
    fn a_removed_or_changed_up_declaration_breaks_and_an_added_one_does_not() {
        let old = "up type Point = {\n    x: i64,\n    y: i64,\n}\n\nup fn Point.len(p: Point) -> i64 {\n    return 0\n}\n\nup fn gone() {\n}\n\nfn private() {\n}\n\nup let LIMIT: i64 = 4\n";
        let new = "up type Point = {\n    x: i64,\n    y: i64,\n    z: i64,\n}\n\nup fn Point.len(p: Point) -> i64 {\n    return 1\n}\n\nup fn fresh() {\n}\n\nup let LIMIT: i64 = 5\n";
        let a = BTreeMap::from([("shapes".to_string(), declarations(old))]);
        let b = BTreeMap::from([("shapes".to_string(), declarations(new))]);
        let (breaking, added) = compare(&a, &b);
        assert_eq!(added, 1, "{breaking:?}");
        assert_eq!(breaking.len(), 2, "{breaking:?}");
        assert!(breaking.iter().any(|b| b.contains("`up type Point = { x: i64, y: i64, }` became `up type Point = { x: i64, y: i64, z: i64, }`")), "{breaking:?}");
        assert!(breaking.iter().any(|b| b.contains("`up fn gone()` was removed")), "{breaking:?}");
        // A body or a constant's value is no part of the interface.
        assert!(!breaking.iter().any(|b| b.contains("len") || b.contains("LIMIT")), "{breaking:?}");
    }

    #[test]
    fn bug751_a_raw_string_holds_no_declaration() {
        let of = |text: &str| declarations(&format!("up let HELP: str = r#\"\n{text}\n\"#\n\nup type Said = {{\n    by: str = r\"// {text}\",\n    to: i64,\n}}\n"));
        let (old, new) = (of("up fn shown() {"), of("up fn seen() {"));
        assert_eq!(old.keys().collect::<Vec<_>>(), ["let HELP", "type Said"]);
        assert_eq!(old["let HELP"], "up let HELP: str");
        assert!(old["type Said"].ends_with("by: str = \"// up fn shown() {\",\n    to: i64,\n}"), "{}", old["type Said"]);
        assert_eq!(old["let HELP"], new["let HELP"]);
        assert_eq!(declarations("up let É: str = \"é\"\nup let B: str = r\"é \"\n").len(), 2);
    }

    #[test]
    fn a_long_signature_and_a_foreign_function_are_compared_whole() {
        // BUG 540: of the first, only its first line was; of the others, only the last.
        let old = "up fn wide(\n    a: i64,\n    b: i64,\n) -> i64 {\n    return a\n}\n\nup extern \"kernel32.dll\" fn Beep(a: u32, b: u32) -> i32\nup extern \"kernel32.dll\" fn Gone()\nup extern \"kernel32.dll\" fn Last()\n";
        let new = "up fn wide(\n    a: i64,\n    b: f64,\n) -> i64 {\n    return a\n}\n\nup extern \"kernel32.dll\" fn Beep(a: u32) -> i32\nup extern \"kernel32.dll\" fn Last()\n";
        let a = BTreeMap::from([("shapes".to_string(), declarations(old))]);
        let b = BTreeMap::from([("shapes".to_string(), declarations(new))]);
        let (breaking, added) = compare(&a, &b);
        assert_eq!((breaking.len(), added), (3, 0), "{breaking:?}");
        assert!(breaking.iter().any(|b| b.contains("`up fn wide( a: i64, b: i64, ) -> i64` became `up fn wide( a: i64, b: f64, ) -> i64`")), "{breaking:?}");
        assert!(breaking.iter().any(|b| b.contains("fn Beep(a: u32) -> i32")) && breaking.iter().any(|b| b.contains("fn Gone()` was removed")), "{breaking:?}");
    }
}
