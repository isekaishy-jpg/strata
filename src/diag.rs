use std::fmt;
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub file_id: usize,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(file_id: usize, start: usize, end: usize, line: usize, col: usize) -> Self {
        Self {
            file_id,
            start,
            end,
            line,
            col,
        }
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
        if self.span.line == 0 {
            return None;
        }
        let src = fs::read_to_string(&self.file_name).ok()?;
        src.lines().nth(self.span.line - 1).map(str::to_string)
    }

    /// The column to tell a person: counted in characters where the line can be read, and in
    /// bytes, as the span has it, where it cannot.
    pub fn column(&self) -> usize {
        match self.line_text() {
            Some(line) => column_shown(&line, self.span.col),
            None => self.span.col,
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `file_name` is the form that identifies the file; a person is shown a readable one.
        let shown = crate::locate::display(std::path::Path::new(&self.file_name));
        if self.span.line > 0 {
            let line_text = self.line_text();
            let col = line_text.as_deref().map_or(self.span.col, |line| column_shown(line, self.span.col));
            writeln!(f, "{}:{}:{}: error: {}", shown, self.span.line, col, self.message)?;
            if let Some(line_text) = line_text {
                let gutter = self.span.line.to_string();
                let pad = " ".repeat(gutter.len());
                let mut from = self.span.col.saturating_sub(1).min(line_text.len());
                while !line_text.is_char_boundary(from) {
                    from -= 1;
                }
                let mut to = (from + self.span.end.saturating_sub(self.span.start)).min(line_text.len());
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
