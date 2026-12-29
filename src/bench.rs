//! Native micro-benchmark & binary-size profiler (`strata bench <file.str> [--runs N]`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use crate::compile_file;

#[derive(Debug, Clone)]
pub struct BenchReport {
    pub compile_ms: f64,
    pub text_bytes: usize,
    pub exe_bytes: usize,
    pub fn_count: usize,
    pub runs: usize,
    pub min_ms: f64,
    pub median_ms: f64,
    pub max_ms: f64,
}

/// Build `entry_file` as a program and measure it: `strata bench`'s report for a file that
/// belongs to no project.
pub fn run_benchmark(entry_file: &Path, std_dir: Option<PathBuf>, runs: usize) -> Result<BenchReport, String> {
    let t0 = Instant::now();
    let out = compile_file(entry_file, std_dir).map_err(|e| e.to_string())?;
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;
    measure(entry_file, compile_ms, out.obj.text.len(), out.obj.fn_symbols.len(), &out.link.exe_bytes, runs, &|_| Ok(String::new()))
}

/// The report for a program already built: `exe` run once to warm up and then `runs` times
/// (at least once), told what `told` gives for its path (`project::files::TOLD`). A run that does not
/// end with status 0 ends the benchmark.
pub fn measure(
    input: &Path,
    compile_ms: f64,
    text_bytes: usize,
    fn_count: usize,
    exe: &[u8],
    runs: usize,
    told: &dyn Fn(&Path) -> Result<String, String>,
) -> Result<BenchReport, String> {
    let runs = runs.max(1);
    let mut samples = timed_runs(input, exe, runs, told)?;
    samples.sort_by(f64::total_cmp);
    Ok(BenchReport {
        compile_ms,
        text_bytes,
        exe_bytes: exe.len(),
        fn_count,
        runs,
        min_ms: samples[0],
        median_ms: samples[samples.len() / 2],
        max_ms: samples[samples.len() - 1],
    })
}

/// Run a built program once to warm up, then `runs` times, and return how long each of those
/// took in milliseconds.
fn timed_runs(input: &Path, exe: &[u8], runs: usize, told: &dyn Fn(&Path) -> Result<String, String>) -> Result<Vec<f64>, String> {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("bench");
    let exe_path = std::env::temp_dir().join(format!("strata_bench_{stem}_{}.exe", std::process::id()));
    fs::write(&exe_path, exe).map_err(|e| format!("failed to write {}: {e}", exe_path.display()))?;
    let told = told(&exe_path)?;
    let mut samples = Vec::with_capacity(runs);
    let mut outcome = Ok(());
    for run in 0..=runs {
        let started = Instant::now();
        let output = crate::job::output(Command::new(&exe_path).env(crate::project::files::TOLD, &told));
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        match output {
            Err(e) => outcome = Err(format!("failed to execute benchmark: {e}")),
            Ok(output) if !output.status.success() => {
                outcome = Err(format!("{}, and is not timed", crate::cli::testrun::describe(output.status.code())));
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

pub fn format_report(name: &str, r: &BenchReport) -> String {
    format!(
        "Strata Benchmark: {name}\n  Compile:  {:.2} ms\n  Binary:   {} bytes (.text: {} bytes, {} functions)\n  Runtime:  median {:.2} ms | min {:.2} ms | max {:.2} ms ({} runs)\n",
        r.compile_ms, r.exe_bytes, r.text_bytes, r.fn_count, r.median_ms, r.min_ms, r.max_ms, r.runs
    )
}
