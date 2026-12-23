//! Rails' report (REFERENCE.md §12, "Levels"): what each run found (a program's, or each test's), the
//! findings apart from what could not be checked, how to replay each, and `--json` for tools.
//! A report is not a pass or a fail: rails' exit code says only whether it could run.

use crate::exact::memory::Place;

/// How one run ended, as the report tells it.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// A test passed, with nothing found; a program ended with this exit code.
    Ok,
    Exited(i64),
    /// The test failed on its own terms (an assert, a stop it did not expect), with what it said.
    Failed(String),
    /// The test ended itself, neither passed nor failed (`testing.skip`), for this reason.
    Skipped(String),
    /// The program's own check stopped it (a program run), with this exit code.
    Stopped(i64),
    /// Rails found something wrong and stopped the run there.
    Finding,
    /// The run met a foreign call rails cannot make: the rest was not checked.
    NotChecked(String),
    /// Checking it took more memory than rails may: the rest was not checked, for this reason.
    Limit(String),
}

/// Blocks never freed, grouped: what they are, their size, how many, and where each was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Leak {
    pub what: String,
    pub size: usize,
    pub count: usize,
    pub made: Place,
}

/// One run: a program's, or one test's.
#[derive(Debug, Clone)]
pub struct Run {
    /// The test's name; `None` for a program.
    pub test: Option<String>,
    pub status: Status,
    /// The finding, when there is one, and the stack it was found at, innermost first.
    pub finding: Option<String>,
    pub stack: Vec<Place>,
    pub leaks: Vec<Leak>,
    /// Memory handed to foreign code (`--native-calls`), checked no more.
    pub unchecked: Vec<String>,
    pub instructions: u64,
    /// The command that runs it again, the same way.
    pub replay: String,
    /// With `threads`: the thread orders tried, and the one with the finding.
    pub orders: Option<String>,
}

/// Group leaks that are the same block made at the same place, keeping the order they were made.
pub fn group_leaks(leaks: &[(String, usize, Place)]) -> Vec<Leak> {
    let mut out: Vec<Leak> = Vec::new();
    for (what, size, made) in leaks {
        match out.iter_mut().find(|l| l.what == *what && l.size == *size && l.made == *made) {
            Some(l) => l.count += 1,
            None => out.push(Leak { what: what.clone(), size: *size, count: 1, made: made.clone() }),
        }
    }
    out
}

impl Leak {
    pub fn describe(&self) -> String {
        let bytes = if self.size == 1 { "byte" } else { "bytes" };
        // The compiled engine counts what was never freed and keeps no record of where each
        // block was made: the replay, on the exact engine, says that.
        if self.made.file.is_empty() && self.made.function.is_empty() {
            return if self.count == 1 {
                format!("{} of {} {bytes} was never freed; the replay says where it was made", self.what, self.size)
            } else {
                let what = self.what.strip_prefix("a ").map(|w| w.replacen("block", "blocks", 1)).unwrap_or_else(|| self.what.clone());
                format!("{} {what} of {} {bytes} each were never freed; the replay says where each was made", self.count, self.size)
            };
        }
        if self.count == 1 {
            format!("{} of {} {bytes} was never freed; it was made in {}", self.what, self.size, self.made)
        } else {
            // "a heap block" made many: "heap blocks".
            let what = self.what.strip_prefix("a ").map(|w| w.replacen("block", "blocks", 1)).unwrap_or_else(|| self.what.clone());
            format!("{} {what} of {} {bytes} each were never freed; each was made in {}", self.count, self.size, self.made)
        }
    }
}

impl Run {
    pub fn has_findings(&self) -> bool {
        self.finding.is_some() || !self.leaks.is_empty()
    }
}

/// How many things this run of rails has found: findings, leaks and tests that failed. The
/// exit code goes by it when `--deny-findings` asks (BUG 357).
static FOUND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How a test that ended itself is told from what it wrote (`std/testrun.str`): it skipped itself, or
/// an error reached it, which is no stop that it may expect. `None` when it did neither.
pub fn ended_itself(out: &str, said: impl FnOnce() -> String) -> Option<Status> {
    if let Some(why) = out.lines().find_map(|l| l.split_once("\u{2}S").map(|(_, why)| why)) {
        return Some(Status::Skipped(why.trim().to_string()));
    }
    out.contains("\u{2}T!\n").then(|| Status::Failed(said()))
}

/// What a test said when it stopped: of what it wrote before the stack `--debug` writes after it
/// (BUG 263), the last line at the start of a line, since an assert's explanation follows it
/// indented (`    n: 3`).
pub fn last_said(out: &str, err: &str) -> String {
    let all = format!("{out}{err}");
    let before = all.split("the stack, innermost first:").next().unwrap_or(&all);
    let said = |l: &&str| !l.starts_with('\u{2}') && !l.trim().is_empty();
    before.lines().filter(said).rfind(|l| !l.starts_with(' ')).or_else(|| before.lines().rfind(said)).unwrap_or("it stopped the program").trim().to_string()
}

/// Count `n` more things found.
pub fn found(n: usize) {
    FOUND.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
}

/// Whether anything has been found.
pub fn any_found() -> bool {
    FOUND.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// What `runs` found: each run with a finding or a leak, and each test that failed.
fn count_found(runs: &[Run]) {
    found(runs.iter().filter(|r| r.has_findings() || matches!(r.status, Status::Failed(_))).count());
}

/// The report as a person reads it, on standard error.
pub fn print(check: &str, runs: &[Run]) {
    count_found(runs);
    let say = |line: String| eprintln!("rails {check}: {line}");
    for r in runs {
        let head = match &r.test {
            Some(name) => format!("test \"{name}\" ... "),
            None => String::new(),
        };
        match &r.status {
            Status::Ok if r.test.is_some() => say(format!("{head}{}", if r.has_findings() { "passed, with findings" } else { "ok" })),
            Status::Ok | Status::Exited(_) => {
                let code = if let Status::Exited(c) = r.status { c } else { 0 };
                // A run on the real machine (`native`) counts no instructions.
                let after = if r.instructions > 0 { format!(", after {} instructions", r.instructions) } else { String::new() };
                say(format!("{head}the program ended with exit code {code}{after}"))
            }
            Status::Failed(why) => say(format!("{head}failed: {why}")),
            Status::Skipped(why) => say(format!("{head}skipped: {why}")),
            Status::Stopped(code) => say(format!("{head}the program stopped itself, with exit code {code}")),
            Status::Finding => say(format!("{head}finding: the program {}", r.finding.as_deref().unwrap_or(""))),
            Status::NotChecked(call) => say(format!("{head}could not check the rest: the program calls {call}, which rails cannot run")),
            Status::Limit(why) => say(format!("{head}could not check the rest: {why}")),
        }
        for p in &r.stack {
            eprintln!("    in {p}");
        }
        if let Some(o) = &r.orders {
            eprintln!("    thread orders: {o}");
        }
        for note in &r.unchecked {
            say(format!("not checked: {note}"));
        }
        for l in &r.leaks {
            say(format!("finding: {}", l.describe()));
        }
        if r.has_findings() {
            eprintln!("    replay: {}", r.replay);
        }
    }
    let tests: Vec<&Run> = runs.iter().filter(|r| r.test.is_some()).collect();
    if !tests.is_empty() {
        let count = |f: &dyn Fn(&Run) -> bool| tests.iter().filter(|r| f(r)).count();
        let clean = count(&|r| matches!(r.status, Status::Ok) && !r.has_findings());
        let found = count(&|r| r.has_findings());
        let failed = count(&|r| matches!(r.status, Status::Failed(_)));
        let not_checked = count(&|r| matches!(r.status, Status::NotChecked(_) | Status::Limit(_)));
        let skipped = match count(&|r| matches!(r.status, Status::Skipped(_)) && !r.has_findings()) {
            0 => String::new(),
            n => format!(", {n} skipped"),
        };
        say(format!(
            "{} test{}: {clean} clean, {found} with findings, {failed} failed on {} own, {not_checked} not checked to the end{skipped}",
            tests.len(),
            if tests.len() == 1 { "" } else { "s" },
            if failed == 1 { "its" } else { "their" }
        ));
    }
}

/// `s` as a JSON string.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_place(p: &Place) -> String {
    let from = match &p.from {
        Some(f) => format!(",\"called_from\":{}", json_place(f)),
        None => String::new(),
    };
    format!("{{\"function\":{},\"file\":{},\"line\":{}{from}}}", json_str(&p.function), json_str(&p.file), p.line)
}

/// The report for tools: one JSON object, the file, the checks and each run.
pub fn json(file: &str, checks: &[&str], runs: &[Run]) -> String {
    count_found(runs);
    let mut items = Vec::new();
    for r in runs {
        let (status, extra) = match &r.status {
            Status::Ok => ("ok", String::new()),
            Status::Exited(c) => ("exited", format!(",\"exit_code\":{c}")),
            Status::Failed(why) => ("failed", format!(",\"failure\":{}", json_str(why))),
            Status::Skipped(why) => ("skipped", format!(",\"reason\":{}", json_str(why))),
            Status::Stopped(c) => ("stopped", format!(",\"exit_code\":{c}")),
            Status::Finding => ("finding", String::new()),
            Status::NotChecked(call) => ("not_checked", format!(",\"call\":{}", json_str(call))),
            Status::Limit(why) => ("not_checked", format!(",\"reason\":{}", json_str(why))),
        };
        let finding = match &r.finding {
            Some(f) => format!(",\"finding\":{},\"stack\":[{}]", json_str(f), r.stack.iter().map(json_place).collect::<Vec<_>>().join(",")),
            None => String::new(),
        };
        let leaks: Vec<String> = r
            .leaks
            .iter()
            .map(|l| format!("{{\"what\":{},\"size\":{},\"count\":{},\"made\":{}}}", json_str(&l.what), l.size, l.count, json_place(&l.made)))
            .collect();
        let unchecked: Vec<String> = r.unchecked.iter().map(|u| json_str(u)).collect();
        let test = match &r.test {
            Some(t) => json_str(t),
            None => "null".to_string(),
        };
        let orders = match &r.orders {
            Some(o) => format!(",\"orders\":{}", json_str(o)),
            None => String::new(),
        };
        items.push(format!(
            "{{\"test\":{test},\"status\":\"{status}\"{extra}{finding},\"leaks\":[{}],\"not_checked\":[{}],\"instructions\":{},\"replay\":{}{orders}}}",
            leaks.join(","),
            unchecked.join(","),
            r.instructions,
            json_str(&r.replay)
        ));
    }
    let checks: Vec<String> = checks.iter().map(|c| json_str(c)).collect();
    format!("{{\"file\":{},\"checks\":[{}],\"runs\":[{}]}}", json_str(file), checks.join(","), items.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32) -> Place {
        Place { function: "f".into(), file: "a.str".into(), line, from: None }
    }

    #[test]
    fn the_same_leak_made_many_times_is_one_line() {
        let raw = vec![("a heap block".to_string(), 24, at(3)), ("a heap block".to_string(), 24, at(3)), ("a heap block".to_string(), 8, at(4))];
        let g = group_leaks(&raw);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].describe(), "2 heap blocks of 24 bytes each were never freed; each was made in f (a.str:3)");
        assert_eq!(g[1].describe(), "a heap block of 8 bytes was never freed; it was made in f (a.str:4)");
    }

    #[test]
    fn json_escapes_and_nests() {
        assert_eq!(json_str("a\"b\\c\n\u{1}"), "\"a\\\"b\\\\c\\n\\u0001\"");
        let r = Run {
            test: Some("t".into()),
            status: Status::Finding,
            finding: Some("reads".into()),
            stack: vec![at(9)],
            leaks: Vec::new(),
            unchecked: Vec::new(),
            instructions: 5,
            replay: "strata rails --memory --test \"t\" a.str".into(),
            orders: None,
        };
        let j = json("a.str", &["memory"], &[r]);
        assert!(j.starts_with("{\"file\":\"a.str\",\"checks\":[\"memory\"],\"runs\":[{\"test\":\"t\",\"status\":\"finding\",\"finding\":\"reads\",\"stack\":[{\"function\":\"f\",\"file\":\"a.str\",\"line\":9}]"), "{j}");
        assert!(j.ends_with("\"instructions\":5,\"replay\":\"strata rails --memory --test \\\"t\\\" a.str\"}]}"), "{j}");
    }
}
