pub mod ast;
pub mod bench;
pub mod builtins;
mod alike;
mod asked;
mod choices;
mod early;
mod held;
pub mod cli;
pub mod codegen;
pub mod comptime;
pub mod debuginfo;
pub mod diag;
pub mod docgen;
pub mod driver;
pub mod escape;
mod few;
mod flags;
mod given;
mod heap;
pub mod fmt;
pub mod ide;
mod inline;
pub mod inspect;
pub mod ir;
pub mod job;
mod joined;
mod known;
mod layout;
mod lie;
mod made_for;
pub mod lexer;
pub mod linker;
pub mod lint;
pub mod locate;
pub mod lsp;
pub mod memory;
pub mod module;
pub mod names;
mod once;
mod only;
mod opened;
mod rows;
mod starts;
mod stepped;
pub mod opt;
pub mod parser;
pub mod project;
pub mod quick;
pub mod sema;
pub mod share;
pub mod stack;
pub mod typed_ast;
pub mod types;
mod turns;
mod wide;

use std::path::{Path, PathBuf};

use crate::codegen::CompiledObject;
use crate::diag::{Diagnostic, Errors};
use crate::driver::{BuildRequest, BuildResult, Output, Product};
use crate::ir::IrProgram;
use crate::linker::LinkReport;
use crate::locate::Libraries;

/// This build of the compiler: a hash of its version and every file of its source, stamped by
/// `build.rs`. Programs built on this library (`strata.exe`, `strata-rails.exe`) share it exactly
/// when they were built from the same source; `strata version --build` prints it.
pub const BUILD: &str = env!("STRATA_BUILD");

pub struct BuildOutput {
    pub ir: IrProgram,
    pub obj: CompiledObject,
    pub link: LinkReport,
}

// The functions below are fixed settings of one build request; see [`driver`]. A `std_dir` given
// outright names the standard library folder, with the shipped kits beside it.

fn request(entry_file: &Path, std_dir: Option<PathBuf>, product: Product) -> BuildRequest {
    BuildRequest {
        libraries: std_dir.map(|dir| Libraries::beside(&dir)),
        ..BuildRequest::new(entry_file, product)
    }
}

fn linked(result: BuildResult) -> BuildOutput {
    match result.output {
        Output::Linked { obj, link } => BuildOutput {
            ir: result.ir,
            obj,
            link,
        },
        _ => unreachable!("a program or library is always linked"),
    }
}

pub fn check_file(entry_file: &Path, std_dir: Option<PathBuf>) -> Result<IrProgram, Errors> {
    check_file_with_mode(entry_file, std_dir, true)
}

pub fn check_file_with_warnings(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
) -> Result<(IrProgram, Vec<Diagnostic>), Errors> {
    check_file_with_warnings_mode(entry_file, std_dir, true)
}

/// Like `check_file_with_warnings`; with `require_main` false the file may be a kit module.
pub fn check_file_with_warnings_mode(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
    require_main: bool,
) -> Result<(IrProgram, Vec<Diagnostic>), Errors> {
    let needs_main = require_main;
    let result = driver::build(&BuildRequest { lowered: true, ..request(entry_file, std_dir, Product::Check { needs_main, tests: false }) })?;
    Ok((result.ir, result.warnings))
}

pub fn check_file_with_mode(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
    require_main: bool,
) -> Result<IrProgram, Errors> {
    check_file_with_warnings_mode(entry_file, std_dir, require_main).map(|(ir, _)| ir)
}

/// A request for `source`, held in memory, named `entry_file`: diagnostics name it, and an import
/// with no `std.` or `kit.` prefix is looked for in its folder. The file is never read and need
/// not exist, and nothing is written.
fn source_request(entry_file: &Path, source: &str, std_dir: Option<PathBuf>, product: Product) -> BuildRequest {
    BuildRequest {
        source: Some(source.to_string()),
        ..request(entry_file, std_dir, product)
    }
}

/// Build a program from source held in memory (see [`source_request`]); `checks` turns on the
/// run-time checks of `--debug`.
pub fn compile_source(entry_file: &Path, source: &str, std_dir: Option<PathBuf>, checks: bool) -> Result<BuildOutput, Errors> {
    let request = BuildRequest { checks, ..source_request(entry_file, source, std_dir, Product::Program) };
    driver::build(&request).map(linked)
}

/// Build the `test` blocks of source held in memory into a test program; `checks` as
/// [`compile_source`].
pub fn compile_tests_source(entry_file: &Path, source: &str, std_dir: Option<PathBuf>, checks: bool) -> Result<BuildOutput, Errors> {
    let request = BuildRequest { checks, ..source_request(entry_file, source, std_dir, Product::Tests) };
    driver::build(&request).map(linked)
}

/// Check source held in memory as `strata check` does, without building it.
pub fn check_source(entry_file: &Path, source: &str, std_dir: Option<PathBuf>) -> Result<IrProgram, Errors> {
    let request = BuildRequest { lowered: true, ..source_request(entry_file, source, std_dir, Product::Check { needs_main: false, tests: true }) };
    driver::build(&request).map(|result| result.ir)
}

pub fn compile_file(entry_file: &Path, std_dir: Option<PathBuf>) -> Result<BuildOutput, Errors> {
    driver::build(&request(entry_file, std_dir, Product::Program)).map(linked)
}

pub fn compile_file_debug(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
) -> Result<BuildOutput, Errors> {
    let pdb_name = entry_file
        .file_stem()
        .map(|s| format!("{}.pdb", s.to_string_lossy()))
        .unwrap_or_else(|| "strata.pdb".to_string());
    let request = BuildRequest {
        checks: true,
        debug_info: Some(pdb_name),
        ..request(entry_file, std_dir, Product::Program)
    };
    driver::build(&request).map(linked)
}

pub fn compile_tests(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
) -> Result<BuildOutput, Errors> {
    driver::build(&request(entry_file, std_dir, Product::Tests)).map(linked)
}

pub fn compile_file_gui(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
) -> Result<BuildOutput, Errors> {
    driver::build(&request(entry_file, std_dir, Product::Windowed)).map(linked)
}

pub fn compile_dll(
    entry_file: &Path,
    dll_name: &str,
    std_dir: Option<PathBuf>,
) -> Result<BuildOutput, Errors> {
    let file_name = dll_name.to_string();
    driver::build(&request(entry_file, std_dir, Product::Library { file_name })).map(linked)
}

pub fn compile_coff_obj(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
) -> Result<Vec<u8>, Errors> {
    let result = driver::build(&request(entry_file, std_dir, Product::Object))?;
    match result.output {
        Output::Object(bytes) => Ok(bytes),
        _ => unreachable!("an object file was asked for"),
    }
}
