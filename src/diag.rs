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

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `file_name` is the form that identifies the file; a person is shown a readable one.
        let shown = crate::locate::display(std::path::Path::new(&self.file_name));
        if self.span.line > 0 {
            writeln!(
                f,
                "{}:{}:{}: error: {}",
                shown, self.span.line, self.span.col, self.message
            )?;
            if let Ok(src) = fs::read_to_string(&self.file_name)
                && let Some(line_text) = src.lines().nth(self.span.line - 1) {
                    let gutter = self.span.line.to_string();
                    let pad = " ".repeat(gutter.len());
                    let col_pad = " ".repeat(self.span.col.saturating_sub(1));
                    let caret_len = self
                        .span
                        .end
                        .saturating_sub(self.span.start)
                        .clamp(1, line_text.len().saturating_sub(self.span.col.saturating_sub(1)).max(1));
                    let carets = "^".repeat(caret_len);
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
