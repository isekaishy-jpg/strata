//! The exact engine (REFERENCE.md §12, "Speed: two engines", and R1, `memory`): the program run one
//! instruction at a time, every access checked.
//!
//! It takes the compiler's checked program, puts rails' checks into it (`rewrite`), lowers it with
//! the compiler's own lowering and its `--debug` checks, and runs the IR (`machine`), with the
//! foreign calls it can make made by rails itself (`shims`).

mod code;
pub mod host;
mod native;
pub mod machine;
pub mod memory;
pub mod race;
pub mod rewrite;
mod shims;
mod threads;

use std::io::Write;
use std::path::Path;

use strata::driver::Product;
use strata::ir::IrLowerer;

pub use machine::{End, Outcome};

/// How the engine runs a program.
#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Refuse every integer made a pointer.
    pub strict: bool,
    /// An empty host: no files, no environment, a clock of its own (`host.rs`).
    pub isolate: bool,
    /// What follows the program's name on its command line.
    pub args: Vec<String>,
    /// Make a foreign call rails has no shim for for real (`native.rs`).
    pub native_calls: bool,
    /// Run the file's tests: its test program, on its own, every test in one run (those that
    /// expect the program to stop are skipped, as the program does without the runner).
    pub tests: bool,
    /// `threads` (R2): the order threads run in, and how many synchronising steps a run in turn
    /// took (where a seeded run's drops fall). `None` for `memory` alone.
    pub threads: Option<(race::Order, u64)>,
    /// The most memory rails takes for the run, in bytes; past it the run ends, not checked to
    /// the end. 0: no limit.
    pub max_memory: u64,
}

/// A file built for the exact engine, ready to run as often as wanted: its IR with rails' checks
/// in it, and for a test program its tests, by number: each one's name and the text it expects
/// the program to stop with, if any.
pub struct Prepared {
    ir: strata::ir::IrProgram,
    sites: rewrite::Sites,
    pub tests: Vec<(String, Option<String>)>,
    /// Where the files that go with the program are (`strata::project::files::told`).
    files: String,
}

/// The path the program has: where its executable would be, the file made a `.exe`.
fn exe_of(file: &Path) -> std::path::PathBuf {
    let exe = file.with_extension("exe");
    std::path::absolute(&exe).unwrap_or(exe)
}

/// What one run is given beyond the options: environment variables, standard input, and the
/// folder it runs in.
#[derive(Debug, Default, Clone)]
pub struct Given {
    pub env: Vec<(String, String)>,
    pub stdin: Option<Vec<u8>>,
    /// What the runs before this one read of rails' own standard input, where `stdin` is not given.
    pub heard: std::rc::Rc<std::cell::RefCell<Vec<u8>>>,
    pub cwd: Option<String>,
}

/// Build `file` as the compiler does (with `options.tests`, its test program) for the exact engine.
pub fn prepare(file: &Path, options: &Options) -> Result<Prepared, String> {
    let product = if options.tests { Product::Tests } else { Product::Program };
    let request = strata::driver::BuildRequest { denies_debug: true, ..crate::request_for(file, product)? };
    let (mut program, inputs) = strata::driver::check_with_inputs(&request).map_err(|d| d.to_string())?;
    let read: Vec<_> = inputs.files.iter().map(|f| f.0.clone()).collect();
    let files = strata::project::files::told(&exe_of(file), &request, &read)?;
    let tests = program.tests.iter().map(|t| (t.name.clone(), t.expects.clone())).collect();
    let sites = rewrite::rewrite(&mut program, options.strict);
    let mut ir = strata::stack::with_room(|| IrLowerer::lower_by_elements(&program, true));
    crate::native::blocks_to_be_seen(&mut ir, true);
    strata::opt::jump_where_calls_go_round(&mut ir);
    Ok(Prepared { ir, sites, tests, files })
}

/// Run a prepared file once on the exact engine, its output to `out` and `err`.
pub fn execute(p: &Prepared, file: &Path, options: &Options, given: &Given, out: Box<dyn Write + '_>, err: Box<dyn Write + '_>) -> Outcome {
    let exe = exe_of(file).display().to_string();
    let mut host = host::Host::new(options.isolate, &exe, &options.args);
    if !options.isolate {
        let _ = host.set_var(strata::project::files::TOLD, Some(&p.files));
    }
    for (k, v) in &given.env {
        let _ = host.set_var(k, Some(v));
    }
    host.stdin = given.stdin.clone();
    host.heard = given.heard.clone();
    if let Some(dir) = &given.cwd
        && !options.isolate
    {
        host.cwd = dir.clone();
    }
    let mut machine = machine::Machine::new(&p.ir, &p.sites, host, out, err);
    machine.native_calls = options.native_calls;
    machine.max_memory = options.max_memory;
    if let Some((order, span)) = &options.threads {
        machine.race = Some(Box::new(race::Threads::new(race::Scheduler::new(order.clone(), *span))));
    }
    machine.run()
}
