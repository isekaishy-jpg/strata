//! The command line: one table of commands, one reader for their arguments.
//!
//! Every command is a row in [`COMMANDS`]: its name, the options it accepts, and the function
//! that carries it out. Arguments are read once, here, so an option means the same thing and is
//! accepted in any position whichever command it is given to. The help text is made from the
//! same table, so it cannot fall out of step with what is accepted.
//!
//! Exit status: 0 for success, 1 when the work failed (a compile error, a failed test, a file
//! that could not be read), 2 when the command itself was not understood. `run` and `test`
//! pass on the status of the program they ran.

mod bench;
mod build;
mod report;
mod testcache;
pub(crate) mod testrun;
mod tools;

use std::path::PathBuf;
use std::process::ExitCode;

use crate::sema::did_you_mean;
use report::Report;

/// An option a command accepts.
pub(crate) struct Opt {
    name: &'static str,
    short: Option<&'static str>,
    /// What the option's value is called in the help text; `None` for an option with no value.
    value: Option<&'static str>,
}

const fn flag(name: &'static str) -> Opt {
    Opt {
        name,
        short: None,
        value: None,
    }
}

const fn valued(name: &'static str, value: &'static str) -> Opt {
    Opt {
        name,
        short: None,
        value: Some(value),
    }
}

/// Accepted by every command.
const QUIET: Opt = Opt {
    name: "--quiet",
    short: Some("-q"),
    value: None,
};

/// Accepted by every command: the most memory the compiler itself takes (`crate::memory`).
const MAX_MEMORY: Opt = Opt {
    name: "--max-memory",
    short: None,
    value: Some("GB"),
};

pub(crate) struct Command {
    name: &'static str,
    /// The arguments that are not options, as the help text shows them.
    args: &'static str,
    /// How many such arguments are accepted: least and most.
    takes: (usize, usize),
    opts: &'static [Opt],
    /// Whether arguments after `--` are accepted (they are handed to the program being run).
    passes_args: bool,
    about: &'static str,
    run: fn(&Invocation) -> Outcome,
}

const MANY: usize = usize::MAX;

pub(crate) static COMMANDS: &[Command] = &[
    Command {
        name: "new",
        args: "<name>",
        takes: (1, 1),
        opts: &[flag("--kit"), flag("--megakit")],
        passes_args: false,
        about: "Scaffold a program, with --kit a library kit, or with --megakit a megakit of kits",
        run: tools::new,
    },
    Command {
        name: "build",
        args: "[file.str]",
        takes: (0, 1),
        opts: &[
            valued("-o", "out"),
            flag("--gui"),
            flag("--dll"),
            flag("--obj"),
            flag("--debug"),
            valued("--stack", "size"),
            valued("-p", "member"),
        ],
        passes_args: false,
        about: "Build the project here, or one file; --debug adds run-time checks",
        run: build::build,
    },
    Command {
        name: "run",
        args: "[file.str]",
        takes: (0, 1),
        opts: &[flag("--debug"), valued("--stack", "size"), valued("-p", "member")],
        passes_args: true,
        about: "Build and run the project here, or one file; arguments after -- go to the program",
        run: build::run,
    },
    Command {
        name: "test",
        args: "[file.str] [name]",
        takes: (0, 2),
        opts: &[
            flag("--debug"),
            flag("--both"),
            flag("--list"),
            flag("--json"),
            flag("--no-cache"),
            valued("--profile", "name"),
            valued("--timeout", "seconds"),
            valued("--mutant", "number"),
            valued("--stack", "size"),
            valued("-p", "member"),
        ],
        passes_args: false,
        about: "Run the `test \"...\"` blocks of the project here, or of one file",
        run: build::test,
    },
    Command {
        name: "bench",
        args: "[file.str] [name]",
        takes: (0, 2),
        opts: &[valued("--runs", "n"), valued("--profile", "name"), valued("--timeout", "seconds"), valued("--stack", "size"), valued("-p", "member")],
        passes_args: false,
        about: "Time the `bench \"...\"` blocks of the project here, or of one file; with --runs, a whole program n times",
        run: bench::bench,
    },
    Command {
        name: "check",
        args: "[file.str]",
        takes: (0, 1),
        opts: &[flag("--json"), valued("-p", "member")],
        passes_args: false,
        about: "Typecheck the project here, or one file (main only for programs)",
        run: build::check,
    },
    Command {
        name: "clean",
        args: "",
        takes: (0, 0),
        opts: &[],
        passes_args: false,
        about: "Remove the build folder of the project or workspace here",
        run: tools::clean,
    },
    Command {
        name: "kit",
        args: "install [folder] | pack [folder] | list | remove <name> [version]",
        takes: (1, 3),
        opts: &[valued("-o", "out")],
        passes_args: false,
        about: "Install a kit into your store, pack one to hand over, list what is installed, or remove one",
        run: tools::kit,
    },
    Command {
        name: "where",
        args: "",
        takes: (0, 0),
        opts: &[],
        passes_args: false,
        about: "Show where the toolchain, the kit store and the current project are",
        run: tools::where_,
    },
    Command {
        name: "fmt",
        args: "[file.str | folder]",
        takes: (0, 1),
        opts: &[
            Opt {
                name: "--write",
                short: Some("-w"),
                value: None,
            },
            flag("--check"),
        ],
        passes_args: false,
        about: "Format a source file canonically, or with --check or --write every file under a folder (this one, with none given)",
        run: tools::fmt,
    },
    Command {
        name: "lint",
        args: "[file.str | folder]",
        takes: (0, 1),
        opts: &[],
        passes_args: false,
        about: "Check a file, or every file under a folder, and print optional style hints",
        run: tools::lint,
    },
    Command {
        name: "doc",
        args: "<file.str | folder>",
        takes: (1, 1),
        opts: &[flag("--all"), valued("-o", "out.md"), valued("--into", "file.md")],
        passes_args: false,
        about: "Generate Markdown API docs for `up`-lifted items, or a folder's module list",
        run: tools::doc,
    },
    Command {
        name: "lsp",
        args: "",
        takes: (0, 0),
        opts: &[flag("--lint")],
        passes_args: false,
        about: "Start the language server, with optional lint hints",
        run: tools::lsp,
    },
    Command {
        name: "symbols",
        args: "<file.str>",
        takes: (1, 1),
        opts: &[],
        passes_args: false,
        about: "Emit a JSON symbol outline for editor tools",
        run: tools::symbols,
    },
    Command {
        name: "ir",
        args: "<file.str>",
        takes: (1, 1),
        opts: &[flag("--debug"), flag("--lines")],
        passes_args: false,
        about: "Print optimized Strata IR; with --lines or --debug, each statement's source line",
        run: tools::ir,
    },
    Command {
        name: "disasm",
        args: "<file.str>",
        takes: (1, 1),
        opts: &[flag("--debug"), flag("--lines")],
        passes_args: false,
        about: "Disassemble the compiled x86_64 machine code; with --lines or --debug, each statement's source line",
        run: tools::disasm,
    },
    Command {
        name: "dump",
        args: "<file.str>",
        takes: (1, 1),
        opts: &[flag("--dll")],
        passes_args: false,
        about: "Show the sections, imports, exports and symbols of the build",
        run: tools::dump,
    },
    Command {
        name: "inspect",
        args: "<file.exe|dll>",
        takes: (1, 1),
        opts: &[],
        passes_args: false,
        about: "Inspect any Windows PE32+ binary",
        run: tools::inspect,
    },
    Command {
        name: "link",
        args: "<a.obj> <b.obj>...",
        takes: (1, MANY),
        opts: &[valued("-o", "out.exe"), flag("--gui"), valued("--stack", "size")],
        passes_args: false,
        about: "Link AMD64 COFF object files into a Windows program",
        run: tools::link,
    },
    Command {
        name: "ar",
        args: "create <out.lib> <a.obj>... | list <in.lib>",
        takes: (2, MANY),
        opts: &[],
        passes_args: false,
        about: "Make or list a COFF archive",
        run: tools::ar,
    },
];

/// Why a command did not succeed.
pub(crate) enum Failure {
    /// The work failed; the message is printed and the status is 1.
    Failed(String),
    /// The work failed and has already been reported; the status is 1.
    Reported,
    /// The command was not understood; the message and the command's usage are printed and the
    /// status is 2.
    Misuse(String),
}

pub(crate) type Outcome = Result<(), Failure>;

impl Failure {
    pub(crate) fn failed(message: impl std::fmt::Display) -> Self {
        Failure::Failed(message.to_string())
    }

    pub(crate) fn misuse(message: impl std::fmt::Display) -> Self {
        Failure::Misuse(message.to_string())
    }
}

/// A command as it was given: what was asked for, read against the command's own options.
pub(crate) struct Invocation {
    /// The arguments that are not options, in order.
    pub(crate) args: Vec<String>,
    /// The arguments after `--`.
    pub(crate) passed: Vec<String>,
    given: Vec<(&'static str, Option<String>)>,
    pub(crate) report: Report,
}

impl Invocation {
    /// Whether an option was given. `name` is the option's long name.
    pub(crate) fn flag(&self, name: &str) -> bool {
        self.given.iter().any(|(n, _)| *n == name)
    }

    /// The value given for an option, if it was given. The last one wins.
    pub(crate) fn value(&self, name: &str) -> Option<&str> {
        self.given.iter().rev().find(|(n, _)| *n == name).and_then(|(_, v)| v.as_deref())
    }

    /// The first argument, as a path. Only for commands that take at least one.
    pub(crate) fn file(&self) -> PathBuf {
        PathBuf::from(&self.args[0])
    }
}

fn find_command(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

fn find_opt(command: &'static Command, arg: &str) -> Option<&'static Opt> {
    command
        .opts
        .iter()
        .chain([&QUIET, &MAX_MEMORY])
        .find(|o| o.name == arg || o.short == Some(arg))
}

/// Read a command's arguments against its options.
fn read(command: &'static Command, rest: &[String]) -> Result<Invocation, Failure> {
    let mut args = Vec::new();
    let mut passed = Vec::new();
    let mut given = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        i += 1;
        if arg == "--" {
            if !command.passes_args {
                return Err(Failure::misuse(format!("'strata {}' does not take arguments after --", command.name)));
            }
            passed.extend(rest[i..].iter().cloned());
            break;
        }
        if arg.len() > 1 && arg.starts_with('-') {
            let Some(opt) = find_opt(command, arg) else {
                let near = did_you_mean(arg, command.opts.iter().chain([&QUIET, &MAX_MEMORY]).map(|o| o.name));
                return Err(Failure::misuse(format!("'strata {}' has no option '{arg}'{near}", command.name)));
            };
            let value = match opt.value {
                None => None,
                Some(what) => {
                    let Some(value) = rest.get(i).filter(|v| !v.is_empty()) else {
                        return Err(Failure::misuse(format!("'{arg}' needs a value: {arg} <{what}>")));
                    };
                    i += 1;
                    Some(value.clone())
                }
            };
            given.push((opt.name, value));
        } else {
            args.push(arg.to_string());
        }
    }
    let (least, most) = command.takes;
    if args.len() < least {
        return Err(Failure::misuse(format!("'strata {}' needs {}", command.name, command.args)));
    }
    if args.len() > most {
        return Err(Failure::misuse(format!(
            "'strata {}' was given more than it takes: '{}'",
            command.name, args[most]
        )));
    }
    let quiet = given.iter().any(|(n, _)| *n == QUIET.name);
    Ok(Invocation {
        args,
        passed,
        given,
        report: Report::new(quiet),
    })
}

/// How a command is written, from its row in the table.
fn usage(command: &Command) -> String {
    let mut text = format!("strata {}", command.name);
    if !command.args.is_empty() {
        text.push(' ');
        text.push_str(command.args);
    }
    for opt in command.opts {
        match opt.value {
            Some(what) => text.push_str(&format!(" [{} <{what}>]", opt.name)),
            None => text.push_str(&format!(" [{}]", opt.name)),
        }
    }
    if command.passes_args {
        text.push_str(" [-- args...]");
    }
    text
}

fn help() -> String {
    let mut text = format!("Strata Compiler v{} (native Windows x86_64)\nUsage:\n", env!("CARGO_PKG_VERSION"));
    for command in COMMANDS {
        text.push_str(&format!("  {}\n      {}\n", usage(command), command.about));
    }
    text.push_str("  strata rails [level] [--check...] [file.str] [options]\n      Run rails' checks: strata-rails.exe, installed beside the compiler\n");
    text.push_str("  strata version [--build]\n      Print the compiler's version, or with --build the build it is\n");
    text.push_str("Every command also accepts --help (-h), which tells of that command alone, --quiet (-q), which hides status\nlines, and --max-memory <GB>, the most memory the compiler takes (half the machine's when not given).\n");
    text
}

/// `strata rails ...`: start `strata-rails.exe` from beside the compiler with the same arguments,
/// telling it which compiler started it so that it can refuse another build's (REFERENCE.md §12), and end
/// as it ends. Without it, say how to get it.
fn rails(args: &[String]) -> ExitCode {
    let exe = std::env::current_exe().ok();
    let Some(rails) = exe.as_ref().map(|e| e.with_file_name("strata-rails.exe")).filter(|r| r.is_file()) else {
        let place = exe.as_ref().and_then(|e| e.parent()).map(crate::locate::display).unwrap_or_else(|| "the compiler's folder".to_string());
        eprintln!(
            "strata rails needs strata-rails.exe beside strata.exe, in {place}; it is built and released with the compiler: \
             'cargo build --release' in the compiler's workspace makes both"
        );
        return ExitCode::from(1);
    };
    let mut child = std::process::Command::new(&rails);
    child.args(args).env("STRATA_RAILS_COMPILER_BUILD", crate::BUILD);
    if let Some(exe) = &exe {
        child.env("STRATA_RAILS_COMPILER", exe);
    }
    match crate::job::run(&mut child) {
        // Rails' own codes are 0 to 2; any other end (a crash's status) is a run that could not finish.
        Ok(status) => ExitCode::from(match status.code() {
            Some(code) if (0..=255).contains(&code) => code as u8,
            _ => 1,
        }),
        Err(e) => {
            eprintln!("strata rails could not start {}: {e}", crate::locate::display(&rails));
            ExitCode::from(1)
        }
    }
}

/// Carry out a command line. `args` is everything after the program's own name.
pub fn run(args: Vec<String>) -> ExitCode {
    let Some(name) = args.first() else {
        eprint!("{}", help());
        return ExitCode::from(2);
    };
    match name.as_str() {
        "--version" | "-V" | "version" => {
            if args.get(1).map(String::as_str) == Some("--build") {
                println!("{}", crate::BUILD);
            } else {
                println!("strata {}", env!("CARGO_PKG_VERSION"));
            }
            return ExitCode::SUCCESS;
        }
        "rails" => return rails(&args[1..]),
        "--help" | "-h" | "help" => {
            print!("{}", help());
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let Some(command) = find_command(name) else {
        if name.ends_with(".str") {
            // No file's name has a quote in it on Windows.
            let file = if name.contains(' ') { format!("\"{name}\"") } else { name.clone() };
            eprintln!("'{name}' is a file, and strata needs to be told what to do with it: `strata run {file}` runs it");
        } else {
            let near = did_you_mean(name, COMMANDS.iter().map(|c| c.name).chain(["rails", "help", "version"]));
            eprintln!("strata has no command '{name}'{near}; see 'strata help'");
        }
        return ExitCode::from(2);
    };
    if args[1..].iter().take_while(|a| *a != "--").any(|a| a == "--help" || a == "-h") {
        println!("usage: {}\n    {}", usage(command), command.about);
        return ExitCode::SUCCESS;
    }
    let outcome = read(command, &args[1..]).and_then(|invocation| {
        let most = invocation.value(MAX_MEMORY.name).map(crate::memory::gigabytes).transpose().map_err(Failure::misuse)?;
        crate::memory::limit_to(most);
        (command.run)(&invocation)
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Reported) => ExitCode::from(1),
        Err(Failure::Failed(message)) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
        Err(Failure::Misuse(message)) => {
            eprintln!("{message}");
            eprintln!("usage: {}", usage(command));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    fn read_as(line: &str) -> Result<Invocation, Failure> {
        let all = words(line);
        read(find_command(&all[0]).expect("a command"), &all[1..])
    }

    fn misuse_of(line: &str) -> String {
        match read_as(line) {
            Err(Failure::Misuse(message)) => message,
            _ => panic!("'{line}' should not be understood"),
        }
    }

    #[test]
    fn options_are_accepted_in_any_position() {
        for line in ["build --debug a.str -o out.exe", "build a.str -o out.exe --debug", "build -o out.exe --debug a.str"] {
            let inv = read_as(line).ok().expect(line);
            assert_eq!(inv.args, ["a.str"], "{line}");
            assert!(inv.flag("--debug") && !inv.flag("--gui"), "{line}");
            assert_eq!(inv.value("-o"), Some("out.exe"), "{line}");
        }
    }

    #[test]
    fn a_short_name_is_the_same_option() {
        assert!(read_as("fmt -w a.str").ok().unwrap().flag("--write"));
        assert!(read_as("fmt a.str --write").ok().unwrap().flag("--write"));
        assert!(read_as("build a.str -q").ok().unwrap().flag("--quiet"));
    }

    #[test]
    fn arguments_after_two_dashes_go_to_the_program() {
        let inv = read_as("run a.str --debug -- --debug -o x").ok().unwrap();
        assert_eq!(inv.args, ["a.str"]);
        assert!(inv.flag("--debug"));
        assert_eq!(inv.passed, ["--debug", "-o", "x"]);
        assert!(misuse_of("check a.str -- x").contains("does not take arguments after --"));
    }

    #[test]
    fn what_is_not_understood_is_refused_and_named() {
        assert!(misuse_of("build a.str --bogus").contains("no option '--bogus'"));
        assert!(misuse_of("check a.str --debug").contains("no option '--debug'"));
        assert!(misuse_of("build a.str -o").contains("needs a value"));
        // `fmt` and `lint` take a file, a folder or nothing (BUG 348); `symbols` needs its file.
        assert!(read_as("fmt").is_ok());
        assert!(misuse_of("symbols").contains("needs <file.str>"));
        assert!(misuse_of("check a.str b.str").contains("'b.str'"));
    }

    #[test]
    fn every_command_is_in_the_help_with_its_options() {
        let text = help();
        for command in COMMANDS {
            assert!(text.contains(&usage(command)), "{}", command.name);
            assert_eq!(COMMANDS.iter().filter(|c| c.name == command.name).count(), 1, "{}", command.name);
        }
        assert!(usage(find_command("build").unwrap()).contains("[-o <out>] [--gui] [--dll] [--obj] [--debug]"));
        assert!(usage(find_command("run").unwrap()).ends_with("[-- args...]"));
    }
}
