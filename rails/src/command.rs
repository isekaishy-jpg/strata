//! What a command line asks rails for: a level, checks of their own, a file, and the options that
//! shape the run (REFERENCE.md §12, "Levels").

use std::path::PathBuf;

/// A level: a few named steps from quick to thorough, each running everything the one before does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Light,
    Moderate,
    Heavy,
    Full,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Light, Level::Moderate, Level::Heavy, Level::Full];

    pub fn name(self) -> &'static str {
        match self {
            Level::Light => "light",
            Level::Moderate => "moderate",
            Level::Heavy => "heavy",
            Level::Full => "full",
        }
    }

    /// When the level is for, and what it adds to the one before it.
    pub fn about(self) -> &'static str {
        match self {
            Level::Light => "any time, before a commit: static; the tests in --debug; no compiler warnings; strata fmt changes nothing",
            Level::Moderate => "before merging: the tests in release too; native over the tests; a reproducible build",
            Level::Heavy => "before shipping: memory over the tests; threads with a few seeds; audit",
            Level::Full => "a release that must be certain: threads with many seeds, every order for small tests; mutate",
        }
    }

    pub fn named(word: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.name() == word)
    }
}

/// A check: what a level is built from, and a flag of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Check {
    Memory,
    Threads,
    Native,
    Static,
    Audit,
    Mutate,
}

impl Check {
    pub const ALL: [Check; 6] = [Check::Memory, Check::Threads, Check::Native, Check::Static, Check::Audit, Check::Mutate];

    pub fn name(self) -> &'static str {
        match self {
            Check::Memory => "memory",
            Check::Threads => "threads",
            Check::Native => "native",
            Check::Static => "static",
            Check::Audit => "audit",
            Check::Mutate => "mutate",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Check::Memory => "every load, store and free against a live block, bytes read before written, leaks",
            Check::Threads => "memory, with threads in an order from a seed: races, lock-order cycles, deadlocks",
            Check::Native => "the real program on rails' std: guard pages, handles and locks checked",
            Check::Static => "what can be seen without running: certain findings, and hints",
            Check::Audit => "what a release needs: coverage, a build made twice alike, a kit's interface against its last version, dependencies and licences",
            Check::Mutate => "mutation testing: the small changes to the code that no test notices",
        }
    }

    fn flagged(word: &str) -> Option<Check> {
        Check::ALL.into_iter().find(|c| word.strip_prefix("--") == Some(c.name()))
    }
}

/// One command line, read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Request {
    pub level: Option<Level>,
    /// Checks asked for by their flags, in the order of [`Check::ALL`], each once.
    pub checks: Vec<Check>,
    /// The program, or with `test` the file whose tests run.
    pub file: Option<PathBuf>,
    /// `--test [name]`: run the file's `test` blocks, or those whose name holds `name`.
    pub test: Option<Option<String>>,
    pub json: bool,
    pub exact: bool,
    pub native_calls: bool,
    pub isolate: bool,
    pub strict: bool,
    pub seeds: Option<u32>,
    /// `--seed n`: the one thread order to run, as a report's replay gives it (0: in turn).
    pub seed: Option<u64>,
    pub exhaustive: bool,
    /// `--max-memory <GB>`: the most memory rails takes checking one run.
    pub max_memory: Option<u64>,
    /// `--against <version>`: the installed version of a kit whose interface `audit` compares it with.
    pub against: Option<String>,
    /// `--deny-findings`: end with exit code 3 when anything was found.
    pub deny_findings: bool,
    /// What follows `--`: the program's own command line.
    pub args: Vec<String>,
}

impl Request {
    /// Nothing asked: rails runs nothing and lists the choices.
    pub fn is_empty(&self) -> bool {
        self.level.is_none() && self.checks.is_empty()
    }
}

/// What a command line can be besides a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Run(Request),
    Help,
    Version,
}

/// Read a command line (without the program's name). Misuse comes back as its message.
pub fn read(args: &[String]) -> Result<Line, String> {
    let mut request = Request::default();
    let mut i = 0;
    while i < args.len() {
        let word = args[i].as_str();
        i += 1;
        match word {
            "--" => {
                request.args = args[i..].to_vec();
                break;
            }
            "--help" | "-h" | "help" => return Ok(Line::Help),
            "--version" | "-V" | "version" => return Ok(Line::Version),
            "--json" => request.json = true,
            "--exact" => request.exact = true,
            "--deny-findings" => request.deny_findings = true,
            "--native-calls" => request.native_calls = true,
            "--isolate" => request.isolate = true,
            "--strict" => request.strict = true,
            "--exhaustive" => request.exhaustive = true,
            "--test" => {
                // A name follows unless the next word is an option or the file.
                let name = match args.get(i) {
                    Some(next) if !next.starts_with('-') && !next.ends_with(".str") => {
                        i += 1;
                        Some(next.clone())
                    }
                    _ => None,
                };
                request.test = Some(name);
            }
            "--max-memory" => {
                let Some(text) = args.get(i) else { return Err("--max-memory takes a number of gigabytes".into()) };
                i += 1;
                request.max_memory = Some(strata::memory::gigabytes(text)?);
            }
            "--against" => {
                let Some(text) = args.get(i) else { return Err("--against takes the version of the kit to compare with".into()) };
                i += 1;
                request.against = Some(text.clone());
            }
            "--seed" => {
                let Some(text) = args.get(i) else { return Err("--seed takes the number of a thread order".into()) };
                i += 1;
                match text.parse::<u64>() {
                    Ok(n) => request.seed = Some(n),
                    _ => return Err(format!("--seed takes the number of a thread order, 0 or more, not '{text}'")),
                }
            }
            "--seeds" => {
                let Some(text) = args.get(i) else { return Err("--seeds takes a number of thread orders".into()) };
                i += 1;
                match text.parse::<u32>() {
                    Ok(n) if n > 0 => request.seeds = Some(n),
                    _ => return Err(format!("--seeds takes a number of thread orders, 1 or more, not '{text}'")),
                }
            }
            _ => {
                if let Some(check) = Check::flagged(word) {
                    if !request.checks.contains(&check) {
                        request.checks.push(check);
                    }
                } else if let Some(level) = Level::named(word) {
                    if let Some(had) = request.level {
                        return Err(format!("one level at a time: '{}' and '{}'", had.name(), level.name()));
                    }
                    request.level = Some(level);
                } else if word.starts_with('-') {
                    return Err(format!("strata-rails has no option '{word}'{}; see 'strata-rails help'", near(word)));
                } else if word.ends_with(".str") {
                    if request.file.is_some() {
                        return Err(format!("one file at a time: '{word}' is a second"));
                    }
                    request.file = Some(PathBuf::from(word));
                } else {
                    return Err(format!("'{word}' is neither a level, a check's flag nor a .str file{}; see 'strata-rails help'", near(word)));
                }
            }
        }
    }
    request.checks.sort();
    // Nothing would be run, and a script would take that for a check that passed (BUG 694).
    if request.is_empty() && !args.is_empty() {
        let on = request.file.as_ref().map_or(String::new(), |f| format!(" {}", crate::quoted(&f.display().to_string())));
        return Err(format!("nothing was asked for: give a level, as in `strata rails light{on}`, or checks, as in `strata rails --memory{on}`; see 'strata-rails help'"));
    }
    Ok(Line::Run(request))
}

/// The options that are no check's.
const OPTIONS: [&str; 15] = [
    "--test", "--json", "--exact", "--native-calls", "--isolate", "--strict", "--seeds", "--seed", "--max-memory", "--exhaustive", "--against", "--deny-findings",
    "--help", "--version", "--",
];

/// The word that was perhaps meant by `word`, as an end to a message.
fn near(word: &str) -> String {
    let checks: Vec<String> = Check::ALL.iter().map(|c| format!("--{}", c.name())).collect();
    let words = Level::ALL.iter().map(|l| l.name()).chain(checks.iter().map(|c| c.as_str())).chain(OPTIONS);
    strata::sema::did_you_mean(word, words)
}

/// The levels and checks to choose from, and how a command line is written.
pub fn choices() -> String {
    let mut text = String::from("usage: strata rails [level] [--check...] [file.str] [options] [-- program arguments]\n\nLevels, each running everything the one before it does:\n");
    for level in Level::ALL {
        text.push_str(&format!("  {:<10}{}\n", level.name(), level.about()));
    }
    text.push_str("\nChecks, each also a flag of its own (alone, flags run only those checks; with a level, they add to it):\n");
    for check in Check::ALL {
        text.push_str(&format!("  --{:<9}{}\n", check.name(), check.about()));
    }
    text.push_str(
        "\nOptions:\n  --test [name]   run the file's tests, or those whose name holds `name`, one result each\n  \
         --json          the report as JSON, for tools\n  \
         --exact         memory and threads on the exact engine, the interpreter\n  \
         --native-calls  make foreign calls that have no shim for real, the memory handed to them unchecked\n  \
         --isolate       an empty host: no files, an empty environment and a fixed clock\n  \
         --strict        refuse every integer-to-pointer cast\n  \
         --seeds <n>     how many thread orders threads tries (8 when not given)\n  \
         --seed <n>      the one thread order to run, as a replay gives it (0: in turn)\n  \
         --max-memory <GB>  the most memory rails takes for one run (half the machine's when not given)\n  \
         --exhaustive    every thread order, for small tests\n  \
         --against <version>  the installed version of a kit that audit compares its interface with\n  \
         --deny-findings  end with exit code 3 when anything was found: a finding, a leak, a failed test\n\n\
         rails reports what it finds; the exit code says only whether it could run, unless\n\
         --deny-findings asks for 3 when something was found.\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[&str]) -> Result<Line, String> {
        read(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_level_flags_a_file_and_options_are_read() {
        let Ok(Line::Run(r)) = line(&["moderate", "--mutate", "--memory", "parse.str", "--test", "lines", "--json", "--seeds", "8"]) else { panic!() };
        assert_eq!(r.level, Some(Level::Moderate));
        assert_eq!(r.checks, vec![Check::Memory, Check::Mutate]);
        assert_eq!(r.file, Some(PathBuf::from("parse.str")));
        assert_eq!(r.test, Some(Some("lines".to_string())));
        assert!(r.json && !r.exact);
        assert_eq!(r.seeds, Some(8));
        let Ok(Line::Run(r)) = line(&["--memory", "p.str", "--", "--json", "x"]) else { panic!() };
        assert!(!r.json);
        assert_eq!(r.args, vec!["--json".to_string(), "x".to_string()]);
    }

    #[test]
    fn test_takes_a_name_only_when_one_follows() {
        let Ok(Line::Run(r)) = line(&["--memory", "--test", "a.str"]) else { panic!() };
        assert_eq!((r.test, r.file), (Some(None), Some(PathBuf::from("a.str"))));
        let Ok(Line::Run(r)) = line(&["--memory", "--test", "--json"]) else { panic!() };
        assert_eq!(r.test, Some(None));
    }

    #[test]
    fn nothing_asked_is_empty_and_misuse_is_named() {
        let Ok(Line::Run(r)) = line(&[]) else { panic!() };
        assert!(r.is_empty());
        assert_eq!(line(&["light", "full"]), Err("one level at a time: 'light' and 'full'".to_string()));
        assert!(line(&["--fast"]).unwrap_err().contains("no option '--fast'"));
        assert!(line(&["--seeds", "0"]).unwrap_err().contains("1 or more, not '0'"));
        let Ok(Line::Run(r)) = line(&["--memory", "--max-memory", "3", "a.str"]) else { panic!() };
        assert_eq!(r.max_memory, Some(3 << 30));
        let Ok(Line::Run(r)) = line(&["--audit", "--against", "1.2.0", "kit.str"]) else { panic!() };
        assert_eq!(r.against.as_deref(), Some("1.2.0"));
        assert!(line(&["--max-memory", "lots"]).unwrap_err().contains("a number of gigabytes, 1 or more, not 'lots'"));
        assert!(line(&["medium"]).unwrap_err().contains("'medium' is neither"));
        assert_eq!(line(&["--version"]), Ok(Line::Version));
        // BUG 694: a file with nothing to do to it is no check that passed.
        for words in [&["a.str"][..], &["--test", "a.str"], &["--json"]] {
            assert!(line(words).unwrap_err().contains("nothing was asked for"), "{words:?}");
        }
        assert!(line(&["--memry", "a.str"]).unwrap_err().contains("did you mean '--memory'?"));
        assert!(line(&["ligth"]).unwrap_err().contains("did you mean 'light'?"));
        for word in OPTIONS {
            assert!(!matches!(line(&[word]), Err(m) if m.contains("has no option")), "{word}");
        }
    }
}
