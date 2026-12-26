//! The `strata` program. Everything it does is in the library; see `strata::cli`.

use std::process::ExitCode;

fn main() -> ExitCode {
    strata::job::end_where_nobody_reads();
    // The compiler walks nested source by recursion, and the stack a program starts with
    // (1 MB on Windows) holds only a few hundred levels of it. The command runs with room
    // for any source a person or a generator would write; past that the compiler reports
    // the nesting as an error (see `strata::stack`).
    // `args` panics at one that is no text, as a file's name may be; this names no file.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    strata::stack::with_room(move || strata::cli::run(args))
}
