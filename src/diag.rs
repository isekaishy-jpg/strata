use std::fmt;
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    file_id: u32,
    start: u32,
    end: u32,
    line: u32,
    col: u32,
}

impl Span {
    /// A file is under 4 GB: what is past that is kept as the last place there is.
    pub fn new(file_id: usize, start: usize, end: usize, line: usize, col: usize) -> Self {
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        Self { file_id: n(file_id), start: n(start), end: n(end), line: n(line), col: n(col) }
    }
    pub fn file_id(self) -> usize {
        self.file_id as usize
    }
    pub fn start(self) -> usize {
        self.start as usize
    }
    pub fn end(self) -> usize {
        self.end as usize
    }
    pub fn line(self) -> usize {
        self.line as usize
    }
    pub fn col(self) -> usize {
        self.col as usize
    }
    pub fn place(self) -> Place {
        (self.file_id, self.line, self.col)
    }

    /// This, reaching at least to `end`.
    pub fn until(self, end: usize) -> Self {
        Self::new(self.file_id(), self.start(), end.max(self.end()), self.line(), self.col())
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            file_id: self.file_id,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            line: self.line,
            col: self.col,
        }
    }
}

/// Where code is, as the stack a stopping program prints and a debugger say it: file, line and column.
pub type Place = (u32, u32, u32);

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
    pub file_name: String,
}

impl Diagnostic {
    pub fn new(span: Span, file_name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            file_name: file_name.into(),
        }
    }
}

/// The column a person counts for byte `col` (from 1) of `line`: its characters, not its
/// bytes, so that what follows text beyond ASCII is where an editor shows it.
pub fn column_shown(line: &str, col: usize) -> usize {
    let mut at = col.saturating_sub(1).min(line.len());
    while !line.is_char_boundary(at) {
        at -= 1;
    }
    line[..at].chars().count() + 1
}

impl Diagnostic {
    /// The line of the file the diagnostic is about, as the file is on disk now.
    fn line_text(&self) -> Option<String> {
        if self.span.line() == 0 {
            return None;
        }
        let src = fs::read_to_string(&self.file_name).ok()?;
        src.lines().nth(self.span.line() - 1).map(str::to_string)
    }

    /// The column to tell a person: counted in characters where the line can be read, and in
    /// bytes, as the span has it, where it cannot.
    pub fn column(&self) -> usize {
        match self.line_text() {
            Some(line) => column_shown(&line, self.span.col()),
            None => self.span.col(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `file_name` is the form that identifies the file; a person is shown a readable one.
        let shown = crate::locate::display(std::path::Path::new(&self.file_name));
        if self.span.line() > 0 {
            let line_text = self.line_text();
            let col = line_text.as_deref().map_or(self.span.col(), |line| column_shown(line, self.span.col()));
            writeln!(f, "{}:{}:{}: error: {}", shown, self.span.line(), col, self.message)?;
            if let Some(line_text) = line_text {
                let gutter = self.span.line().to_string();
                let pad = " ".repeat(gutter.len());
                let mut from = self.span.col().saturating_sub(1).min(line_text.len());
                while !line_text.is_char_boundary(from) {
                    from -= 1;
                }
                let mut to = (from + self.span.end().saturating_sub(self.span.start())).min(line_text.len());
                while !line_text.is_char_boundary(to) {
                    to -= 1;
                }
                // Under each character before the place, a space, and under a tab a tab: the
                // carets then stand under what they mark whatever a tab's width is.
                let col_pad: String = line_text[..from].chars().map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
                let carets = "^".repeat(line_text[from..to].chars().count().max(1));
                writeln!(f, " {gutter} | {line_text}")?;
                write!(f, " {pad} | {col_pad}{carets}")?;
            }
            Ok(())
        } else {
            write!(f, "{}: error: {}", shown, self.message)
        }
    }
}

impl std::error::Error for Diagnostic {}

/// The most errors printed at once: the rest are counted.
const PRINTED: usize = 20;

/// What stopped a build or a check: one error, or the first of each function that has one, in the
/// order of the source. It stands for the first where one is wanted.
#[derive(Debug, Clone)]
pub struct Errors {
    first: Diagnostic,
    rest: Vec<Diagnostic>,
}

impl Errors {
    /// Those of `all`, if it has any.
    pub fn of(all: Vec<Diagnostic>) -> Option<Self> {
        let mut all = all.into_iter();
        Some(Self { first: all.next()?, rest: all.collect() })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        std::iter::once(&self.first).chain(&self.rest)
    }
}

impl From<Diagnostic> for Errors {
    fn from(first: Diagnostic) -> Self {
        Self { first, rest: Vec::new() }
    }
}

impl std::ops::Deref for Errors {
    type Target = Diagnostic;
    fn deref(&self) -> &Diagnostic {
        &self.first
    }
}

impl fmt::Display for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.first.fmt(f)?;
        for error in self.rest.iter().take(PRINTED - 1) {
            write!(f, "\n{error}")?;
        }
        match self.rest.len().saturating_sub(PRINTED - 1) {
            0 => Ok(()),
            1 => write!(f, "\nand 1 more error"),
            more => write!(f, "\nand {more} more errors"),
        }
    }
}

impl std::error::Error for Errors {}

/// A function's name as the program writes it, from the one the compiler gives it: `parse` for `m3_parse`,
/// `Vec.push` for `m3_Vec__push_mono12`, `test "adds"` for `__strata_test_7_test "adds"`. What the compiler
/// made by itself keeps its name.
pub fn readable(name: &str) -> String {
    fn after_number(s: &str) -> Option<&str> {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        s[digits..].strip_prefix('_').filter(|_| digits > 0)
    }
    if name.starts_with("__") {
        return name.strip_prefix(TEST_NAME).and_then(after_number).unwrap_or(name).to_string();
    }
    let bare = name.strip_prefix('m').and_then(after_number).unwrap_or(name);
    let bare = match bare.rsplit_once("_mono") {
        Some((base, digits)) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => bare,
    };
    bare.replace("__", ".")
}

/// What the compiler's name for a test begins with; its number and `test "its name"` follow.
pub const TEST_NAME: &str = "__strata_test_";

#[cfg(test)]
mod tests {
    use super::readable;

    #[test]
    fn names_read_as_written() {
        for (given, written) in [
            ("m12_parse_line", "parse_line"),
            ("m3_Vec__push_mono26", "Vec.push"),
            ("m4_Mutex__lock", "Mutex.lock"),
            ("main", "main"),
            ("max", "max"),
            ("m_x", "m_x"),
            ("__strata_test_main", "__strata_test_main"),
            ("__strata_test_12_test \"a__b _mono3\"", "test \"a__b _mono3\""),
        ] {
            assert_eq!(readable(given), written);
        }
    }
}
