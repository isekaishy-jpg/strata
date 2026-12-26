//! What the command line tells the person running it.
//!
//! Status lines say what is being done and what was made. They go to the error stream, so the
//! output of a command (formatted source, a report, what a program prints) stays clean when it
//! is piped or captured, and `--quiet` hides them. Errors are always shown, and warnings by `check` and
//! `build`: `run` and `test` of a file print only what the program prints.

use std::fmt::Display;
use std::path::Path;

use crate::diag::{Diagnostic, Errors};
use crate::ide::escape_json;
use crate::locate;

pub(crate) struct Report {
    quiet: bool,
}

impl Report {
    pub(crate) fn new(quiet: bool) -> Self {
        Self { quiet }
    }

    /// A status line: a verb and what it applies to, as in `Finished  hello.exe`.
    pub(crate) fn status(&self, verb: &str, what: impl Display) {
        if !self.quiet {
            eprintln!("{verb:>10}  {what}");
        }
    }

    /// A warning, in the same form as an error: where, then what.
    pub(crate) fn warning(&self, warning: &Diagnostic) {
        let file = locate::display(Path::new(&warning.file_name));
        if warning.span.line() > 0 {
            eprintln!("{file}:{}:{}: warning: {}", warning.span.line(), warning.column(), warning.message);
        } else {
            eprintln!("{file}: warning: {}", warning.message);
        }
    }
}

/// What `check --json` prints: whether the source passed, then every error, the first of each
/// function that has one, and every warning. An entry has the fields it always had, and after
/// them which of the two it is, so that a warning is not taken for an error.
pub(crate) fn diagnostics_json(errors: Option<&Errors>, warnings: &[&Diagnostic]) -> String {
    let entry = |severity: &str, d: &Diagnostic| {
        format!(
            "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"start\":{},\"end\":{},\"message\":\"{}\",\"severity\":\"{severity}\"}}",
            escape_json(&locate::plain(Path::new(&d.file_name)).display().to_string()),
            d.span.line(),
            d.span.col(),
            d.span.start(),
            d.span.end(),
            escape_json(&d.message)
        )
    };
    let told = errors.into_iter().flat_map(Errors::iter).map(|e| entry("error", e));
    let entries: Vec<String> = told.chain(warnings.iter().map(|w| entry("warning", w))).collect();
    format!("{{\"ok\":{},\"diagnostics\":[{}]}}", errors.is_none(), entries.join(","))
}

/// A count with its thousands separated: `1,234,567`.
pub(crate) fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{diagnostics_json, grouped};
    use crate::diag::{Diagnostic, Span};

    #[test]
    fn a_file_is_named_as_other_tools_take_it() {
        // BUG 402: the path as Windows' own calls take it, `\\\\?\\C:\\...`, was written out.
        let d = Diagnostic::new(Span::new(0, 0, 1, 1, 1), r"\\?\C:\a\b.str", "x".to_string());
        assert!(diagnostics_json(Some(&d.into()), &[]).contains(r#""file":"C:\\a\\b.str""#));
    }

    #[test]
    fn counts_are_grouped_in_threes() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(43520), "43,520");
        assert_eq!(grouped(1234567), "1,234,567");
    }
}
