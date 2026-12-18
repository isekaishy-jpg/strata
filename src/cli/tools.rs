//! The commands that do not build a program to keep: scaffolding, formatting, documentation,
//! inspection, the language server, and the object-file tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::build::{compile, file_request};
use super::report::grouped;
use super::{Failure, Invocation, Outcome};
use crate::driver::{BuildResult, Output, Product};

fn read_text(path: &Path) -> Result<String, Failure> {
    fs::read_to_string(path).map_err(|e| Failure::failed(format!("failed to read {}: {e}", path.display())))
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, Failure> {
    fs::read(path).map_err(|e| Failure::failed(format!("failed to read {}: {e}", path.display())))
}

fn write_file(path: &Path, bytes: &[u8]) -> Outcome {
    fs::write(path, bytes).map_err(|e| Failure::failed(format!("failed to write {}: {e}", path.display())))
}

pub(super) fn new(inv: &Invocation) -> Outcome {
    let name = &inv.args[0];
    let dir = PathBuf::from(name);
    let (what, created) = if inv.flag("--kit") {
        ("kit", crate::project::scaffold_kit(&dir, name))
    } else if inv.flag("--megakit") {
        ("megakit", crate::project::scaffold_megakit(&dir, name))
    } else {
        ("project", crate::project::scaffold_project(&dir, name))
    };
    let manifest = created.map_err(Failure::failed)?;
    inv.report.status("Created", format!("{what} {name} ({})", manifest.display()));
    Ok(())
}

pub(super) fn fmt(inv: &Invocation) -> Outcome {
    let input = inv.file();
    let src = read_text(&input)?;
    let formatted = crate::fmt::format_source(&src, &input.display().to_string()).map_err(Failure::failed)?;
    if inv.flag("--check") {
        if src.replace("\r\n", "\n") == formatted {
            return Ok(());
        }
        return Err(Failure::failed(format!("Needs formatting: {}", input.display())));
    }
    if inv.flag("--write") {
        write_file(&input, formatted.as_bytes())?;
        inv.report.status("Formatted", input.display());
    } else {
        print!("{formatted}");
    }
    Ok(())
}

pub(super) fn lint(inv: &Invocation) -> Outcome {
    let input = inv.file();
    let src = fs::read_to_string(&input).map_err(|e| Failure::failed(format!("{}: {e}", input.display())))?;
    let hints = crate::lint::lint_source(&input, &src).map_err(Failure::failed)?;
    for hint in hints {
        let about = match hint.code {
            crate::lint::CODE => format!("snode '{}'", hint.name),
            crate::lint::CAST_CODE => format!("cast to {}", hint.name),
            _ => hint.name.clone(),
        };
        println!(
            "{}:{}:{}: hint[{}]: {}: {}",
            input.display(),
            hint.span.line,
            hint.span.col,
            hint.code,
            about,
            hint.message
        );
    }
    Ok(())
}

pub(super) fn doc(inv: &Invocation) -> Outcome {
    let input = inv.file();
    if input.is_dir() {
        return doc_index(inv, &input);
    }
    if inv.value("--into").is_some() {
        return Err(Failure::misuse("--into takes a folder's module list: give a folder, such as `strata doc std --into SPEC.md`"));
    }
    let src = read_text(&input)?;
    let mod_name = input.file_stem().and_then(|s| s.to_str()).unwrap_or("module");
    let md = crate::docgen::generate_markdown(&src, &input.display().to_string(), mod_name, inv.flag("--all"))
        .map_err(Failure::failed)?;
    match inv.value("-o") {
        Some(out) => {
            write_file(Path::new(out), md.as_bytes())?;
            inv.report.status("Wrote", format!("API docs to {out}"));
        }
        None => print!("{md}"),
    }
    Ok(())
}

/// A folder's module list: printed, written to `-o`, or put between the folder's markers in the
/// file `--into` names (`<!-- begin: strata doc NAME -->` and `<!-- end: strata doc NAME -->`).
fn doc_index(inv: &Invocation, dir: &Path) -> Outcome {
    let list = crate::docgen::module_index(dir).map_err(Failure::failed)?;
    if let Some(into) = inv.value("--into") {
        let name = dir
            .canonicalize()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| dir.display().to_string());
        let path = Path::new(into);
        let text = read_text(path)?;
        let updated = crate::docgen::splice_index(&text, &name, &list).map_err(|e| Failure::failed(format!("{into}: {e}")))?;
        if updated == text {
            inv.report.status("Unchanged", format!("{into}'s list of {name} modules"));
        } else {
            write_file(path, updated.as_bytes())?;
            inv.report.status("Updated", format!("{into}'s list of {name} modules"));
        }
        return Ok(());
    }
    match inv.value("-o") {
        Some(out) => {
            write_file(Path::new(out), list.as_bytes())?;
            inv.report.status("Wrote", format!("module list to {out}"));
        }
        None => print!("{list}"),
    }
    Ok(())
}

pub(super) fn bench(inv: &Invocation) -> Outcome {
    let input = inv.file();
    let runs = match inv.value("--runs") {
        None => 5,
        Some(text) => text
            .parse::<usize>()
            .map_err(|_| Failure::misuse(format!("--runs needs a whole number, not '{text}'")))?,
    };
    let runs = runs.max(1);
    // The file is built as `build` and `run` build it, so it sees the kits of its project.
    let started = Instant::now();
    let result = compile(&file_request(inv, &input, Product::Program)?)?;
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0;
    let Output::Linked { obj, link } = &result.output else {
        return Ok(());
    };
    let mut samples = timed_runs(&input, &link.exe_bytes, runs).map_err(Failure::failed)?;
    samples.sort_by(f64::total_cmp);
    let report = crate::bench::BenchReport {
        compile_ms,
        text_bytes: obj.text.len(),
        exe_bytes: link.exe_bytes.len(),
        fn_count: obj.fn_symbols.len(),
        runs,
        min_ms: samples[0],
        median_ms: samples[samples.len() / 2],
        max_ms: samples[samples.len() - 1],
    };
    print!("{}", crate::bench::format_report(&input.display().to_string(), &report));
    Ok(())
}

/// Run a built program once to warm up, then `runs` times, and return how long each of those
/// took in milliseconds. A run that does not end with status 0 ends the benchmark.
fn timed_runs(input: &Path, exe: &[u8], runs: usize) -> Result<Vec<f64>, String> {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("bench");
    let exe_path = std::env::temp_dir().join(format!("strata_bench_{stem}_{}.exe", std::process::id()));
    fs::write(&exe_path, exe).map_err(|e| format!("failed to write {}: {e}", exe_path.display()))?;
    let mut samples = Vec::with_capacity(runs);
    let mut outcome = Ok(());
    for run in 0..=runs {
        let started = Instant::now();
        let output = Command::new(&exe_path).output();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        match output {
            Err(e) => outcome = Err(format!("failed to execute benchmark: {e}")),
            Ok(output) if !output.status.success() => {
                outcome = Err(format!("benchmark exited with non-zero status: {:?}", output.status.code()));
            }
            Ok(_) if run > 0 => samples.push(elapsed),
            Ok(_) => {}
        }
        if outcome.is_err() {
            break;
        }
    }
    let _ = fs::remove_file(&exe_path);
    outcome.map(|()| samples)
}

pub(super) fn lsp(inv: &Invocation) -> Outcome {
    crate::lsp::run_stdio_lsp_with_lints(inv.flag("--lint")).map_err(|e| Failure::failed(format!("strata lsp error: {e}")))
}

pub(super) fn symbols(inv: &Invocation) -> Outcome {
    let input = inv.file();
    let src = read_text(&input)?;
    match crate::ide::extract_symbols_json(&src, &input.display().to_string()) {
        Ok(json) => {
            println!("{json}");
            Ok(())
        }
        Err(e) => {
            println!("{}", crate::ide::diagnostic_to_json(&e));
            Err(Failure::Reported)
        }
    }
}

/// Build one file as a program (or with `as_dll`, a library) without keeping the output.
fn built(inv: &Invocation, as_dll: bool) -> Result<BuildResult, Failure> {
    let input = inv.file();
    let product = if as_dll {
        // A path such as `.` has no file name to make the library's from.
        let named = input.with_extension("dll");
        let file_name = named.file_name().and_then(|name| name.to_str()).unwrap_or("strata.dll").to_string();
        Product::Library { file_name }
    } else {
        Product::Program
    };
    compile(&file_request(inv, &input, product)?)
}

pub(super) fn ir(inv: &Invocation) -> Outcome {
    print!("{}", built(inv, false)?.ir.dump());
    Ok(())
}

pub(super) fn disasm(inv: &Invocation) -> Outcome {
    let result = built(inv, false)?;
    if let Output::Linked { obj, link } = &result.output {
        print!("{}", crate::codegen::disassemble_object(obj, link.text_rva));
    }
    Ok(())
}

pub(super) fn dump(inv: &Invocation) -> Outcome {
    let result = built(inv, inv.flag("--dll"))?;
    let Output::Linked { obj, link } = &result.output else {
        return Ok(());
    };
    println!("=== Strata PE32+ Link Report ===");
    println!("Total binary size : {} bytes", link.exe_bytes.len());
    println!("Entry point RVA   : 0x{:08X}", link.entry_rva);
    println!("  .text  RVA=0x{:08X} size={} bytes", link.text_rva, link.text_size);
    println!("  .rdata RVA=0x{:08X} size={} bytes", link.rdata_rva, link.rdata_size);
    println!("  .data  RVA=0x{:08X} size={} bytes", link.data_rva, link.data_size);
    println!("Imports:");
    for (dll, fns) in &link.imports {
        println!("  {dll}: {}", fns.join(", "));
    }
    if !link.exports.is_empty() {
        println!("Exports (DLL): {}", link.exports.join(", "));
    }
    println!("Functions (.text):");
    for sym in &obj.fn_symbols {
        println!("  0x{:08X}  {:>5} bytes  {}", link.text_rva + sym.offset as u32, sym.size, sym.name);
    }
    Ok(())
}

pub(super) fn inspect(inv: &Invocation) -> Outcome {
    let input = inv.file();
    let bytes = read_bytes(&input)?;
    let report = crate::inspect::inspect_pe64(&bytes).map_err(|e| Failure::failed(format!("inspect error: {e}")))?;
    print!("{}", crate::inspect::format_report(&report, &input.display().to_string()));
    Ok(())
}

pub(super) fn link(inv: &Invocation) -> Outcome {
    let out_path = PathBuf::from(inv.value("-o").unwrap_or("a.exe"));
    let mut buffers = Vec::new();
    for path in &inv.args {
        buffers.push(read_bytes(Path::new(path))?);
    }
    // Each input goes by the name it was given, so an error can say which file it means.
    let slices: Vec<(&str, &[u8])> = inv.args.iter().map(String::as_str).zip(buffers.iter().map(|b| b.as_slice())).collect();
    let exe = crate::linker::link_named_coff_objects(&slices).map_err(Failure::failed)?;
    write_file(&out_path, &exe)?;
    inv.report.status(
        "Linked",
        format!("{} object(s) into {} ({} bytes)", slices.len(), out_path.display(), grouped(exe.len())),
    );
    Ok(())
}

pub(super) fn ar(inv: &Invocation) -> Outcome {
    match inv.args[0].as_str() {
        "create" => {
            if inv.args.len() < 3 {
                return Err(Failure::misuse("'strata ar create' needs <out.lib> and at least one <a.obj>"));
            }
            let out_path = PathBuf::from(&inv.args[1]);
            let mut names = Vec::new();
            let mut buffers = Vec::new();
            for arg in &inv.args[2..] {
                let path = Path::new(arg);
                names.push(path.file_name().and_then(|s| s.to_str()).unwrap_or("member.obj").to_string());
                buffers.push(read_bytes(path)?);
            }
            let members: Vec<(&str, &[u8])> =
                names.iter().zip(buffers.iter()).map(|(n, b)| (n.as_str(), b.as_slice())).collect();
            let lib = crate::linker::create_coff_archive(&members).map_err(Failure::failed)?;
            write_file(&out_path, &lib)?;
            inv.report.status(
                "Archived",
                format!("{} member(s) into {} ({} bytes)", members.len(), out_path.display(), grouped(lib.len())),
            );
            Ok(())
        }
        "list" => {
            if inv.args.len() != 2 {
                return Err(Failure::misuse("'strata ar list' takes one <in.lib>"));
            }
            let bytes = read_bytes(Path::new(&inv.args[1]))?;
            let archive = crate::linker::CoffArchive::parse(&bytes).map_err(Failure::failed)?;
            for member in &archive.members {
                println!("{}: {}", member.name, member.object.defined_external_symbols().join(", "));
            }
            Ok(())
        }
        other => Err(Failure::misuse(format!("'strata ar' has no action '{other}'; it has 'create' and 'list'"))),
    }
}

/// `strata kit`: the user's store of installed kits.
pub(super) fn kit(inv: &Invocation) -> Outcome {
    use crate::project::{MANIFEST_NAME, Project, Step, Store};
    let action = inv.args[0].as_str();
    let folder = PathBuf::from(inv.args.get(1).map(String::as_str).unwrap_or("."));
    if action != "pack" && inv.flag("-o") {
        return Err(Failure::misuse("'-o' says where 'strata kit pack' writes; it goes with nothing else"));
    }
    match action {
        "install" => {
            let store = Store::open().map_err(Failure::failed)?;
            let libraries = crate::locate::Libraries::find();
            let steps = store.install(&folder, libraries.as_ref()).map_err(Failure::failed)?;
            for step in &steps {
                match step {
                    Step::Installed { name, version } => inv.report.status("Installed", format!("{name} {version}")),
                    Step::AlreadyInstalled { name, version } => {
                        inv.report.status("Unchanged", format!("{name} {version} (already installed)"))
                    }
                }
            }
            Ok(())
        }
        "pack" => {
            let project = Project::load(&folder.join(MANIFEST_NAME)).map_err(Failure::failed)?;
            let out = match inv.value("-o") {
                Some(out) => PathBuf::from(out),
                None => {
                    // The usual place is this tool's own to rewrite; one that was named is not.
                    let out = project.build_dir.join("pack").join(&project.package.name);
                    let _ = fs::remove_dir_all(&out);
                    out
                }
            };
            let packed = project.pack(&out, None).map_err(Failure::failed)?;
            for (name, version) in &packed {
                inv.report.status("Packed", format!("{name} {version}"));
            }
            let package = &project.package;
            inv.report.status(
                "Finished",
                format!("{} {} in {}", package.name, package.version, crate::locate::display(&out)),
            );
            Ok(())
        }
        "list" => {
            if inv.args.len() > 1 {
                return Err(Failure::misuse("'strata kit list' takes nothing more"));
            }
            let store = Store::open().map_err(Failure::failed)?;
            for (name, version) in store.installed() {
                println!("{name} {version}");
                // A megakit's members, with the siblings each brings (M336).
                let path = store.kit_dir(&name, &version).join(crate::project::MANIFEST_NAME);
                if let Ok(m) = crate::project::Manifest::load(&path)
                    && m.package.as_ref().is_some_and(|p| p.kind == crate::project::TargetKind::Megakit)
                {
                    for member in m.members.iter().flatten() {
                        let member = member.to_string_lossy().replace('\\', "/");
                        let siblings = m.member_siblings.iter().find(|(n, _)| *n == member).map(|(_, s)| s.join(", ")).unwrap_or_default();
                        let kits = m.member_kits.iter().find(|(n, _)| *n == member).map(|(_, k)| k.join(", ")).unwrap_or_default();
                        let with = match (siblings.is_empty(), kits.is_empty()) {
                            (true, true) => String::new(),
                            (false, true) => format!(" (with {siblings})"),
                            (true, false) => format!(" (with kits {kits})"),
                            (false, false) => format!(" (with {siblings}; kits {kits})"),
                        };
                        println!("  {name}.{member}{with}");
                    }
                }
            }
            Ok(())
        }
        other => Err(Failure::misuse(format!(
            "'strata kit' has no action '{other}'; it has 'install', 'pack' and 'list'"
        ))),
    }
}

/// `strata where`: where code comes from, and what project this is.
pub(super) fn where_(_inv: &Invocation) -> Outcome {
    use crate::locate::{self, HOME_VAR, STORE_VAR};
    let from = |var: &str| if std::env::var_os(var).is_some_and(|v| !v.is_empty()) { format!(" (from {var})") } else { String::new() };
    let plain = |path: &Path| locate::plain(&locate::identity(path).unwrap_or_else(|_| path.to_path_buf())).display().to_string();
    match locate::toolchain_root() {
        Some(root) => {
            let libraries = locate::Libraries::in_root(&root);
            println!("toolchain  {}{}", plain(&root), from(HOME_VAR));
            println!("      std  {}", plain(&libraries.std));
            println!("     kits  {}", plain(&libraries.kit));
        }
        None => println!("toolchain  not found: set {HOME_VAR} to the folder holding std and kit"),
    }
    match locate::kit_store() {
        Some(store) => println!("    store  {}{}", plain(&store), from(STORE_VAR)),
        None => println!("    store  none: set {STORE_VAR} to a folder for installed kits"),
    }
    let here = std::env::current_dir().map_err(|e| Failure::failed(format!("failed to read the current directory: {e}")))?;
    match crate::project::Project::find_all(&here) {
        Ok(Some(found)) => {
            for project in &found.projects {
                let package = &project.package;
                match &project.megakit {
                    Some(mega) => println!("  project  {}, a member of megakit {mega}, in {}", project.shown_name(), plain(&project.root)),
                    None => println!("  project  {} {} in {}", package.name, package.version, plain(&project.root)),
                }
                println!("   output  {}", plain(&project.build_dir));
            }
            if found.projects.is_empty() {
                println!("  project  a workspace with no members");
            }
        }
        Ok(None) => println!("  project  none here"),
        Err(e) => println!("  project  {e}"),
    }
    Ok(())
}
