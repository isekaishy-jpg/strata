//! A build gives the same bytes every time, though the order the compiler's tables are walked in is
//! another (`src/quick.rs`).

use std::path::Path;
use std::process::Command;

#[test]
fn a_program_is_the_same_whatever_order_tables_are_walked_in() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("strata_repeatable_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out.exe");
    for name in ["self_coff_compiler", "physics_bench", "ui_showcase"] {
        for more in [&[][..], &["--debug"]] {
            let built = |seed: &str| {
                let run = Command::new(env!("CARGO_BIN_EXE_strata"))
                    .arg("build")
                    .arg(root.join("examples").join(format!("{name}.str")))
                    .arg("-o")
                    .arg(&out)
                    .args(more)
                    .env("STRATA_HASH_SEED", seed)
                    .output()
                    .unwrap();
                assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
                std::fs::read(&out).unwrap()
            };
            let first = built("0");
            for seed in ["1", "11400714819323198485", "6148914691236517205"] {
                assert!(built(seed) == first, "{name} {more:?} is another program with the tables' order from {seed}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
