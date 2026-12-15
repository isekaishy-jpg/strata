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

pub fn run_benchmark(
    entry_file: &Path,
    std_dir: Option<PathBuf>,
    runs: usize,
) -> Result<BenchReport, String> {
    let runs = runs.max(1);
    let t0 = Instant::now();
    let out = compile_file(entry_file, std_dir).map_err(|e| e.to_string())?;
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let stem = entry_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bench");
    let exe_path = std::env::temp_dir().join(format!(
        "strata_bench_{}_{}.exe",
        stem,
        std::process::id()
    ));
    fs::write(&exe_path, &out.link.exe_bytes)
        .map_err(|e| format!("failed to write {}: {e}", exe_path.display()))?;

    // 1 warmup run (also verifies exit code == 0)
    let warm = Command::new(&exe_path)
        .output()
        .map_err(|e| format!("failed to execute benchmark: {e}"))?;
    if !warm.status.success() {
        let _ = fs::remove_file(&exe_path);
        return Err(format!(
            "benchmark exited with non-zero status: {:?}",
            warm.status.code()
        ));
    }

    let mut samples_ms = Vec::with_capacity(runs);
    for _ in 0..runs {
        let s = Instant::now();
        let res = Command::new(&exe_path)
            .output()
            .map_err(|e| format!("failed to execute benchmark: {e}"))?;
        let elapsed = s.elapsed().as_secs_f64() * 1000.0;
        if !res.status.success() {
            let _ = fs::remove_file(&exe_path);
            return Err(format!(
                "benchmark exited with non-zero status: {:?}",
                res.status.code()
            ));
        }
        samples_ms.push(elapsed);
    }
    let _ = fs::remove_file(&exe_path);

    samples_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let min_ms = samples_ms[0];
    let max_ms = samples_ms[samples_ms.len() - 1];
    let median_ms = samples_ms[samples_ms.len() / 2];

    Ok(BenchReport {
        compile_ms,
        text_bytes: out.obj.text.len(),
        exe_bytes: out.link.exe_bytes.len(),
        fn_count: out.obj.fn_symbols.len(),
        runs,
        min_ms,
        median_ms,
        max_ms,
    })
}

pub fn format_report(name: &str, r: &BenchReport) -> String {
    format!(
        "Strata Benchmark: {name}\n  Compile:  {:.2} ms\n  Binary:   {} bytes (.text: {} bytes, {} functions)\n  Runtime:  median {:.2} ms | min {:.2} ms | max {:.2} ms ({} runs)\n",
        r.compile_ms, r.exe_bytes, r.text_bytes, r.fn_count, r.median_ms, r.min_ms, r.max_ms, r.runs
    )
}
