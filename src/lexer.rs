use crate::diag::{Diagnostic, Span};

/// A float written out: the `f64` and the `f32` nearest the text, each rounded once. The `f32` nearest
/// the `f64` may be another, where that stands halfway between two and the text does not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Real {
    pub wide: f64,
    pub single: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals & Identifiers
    Ident(String),
    Int(i64),
    /// A decimal literal above the signed 64-bit range. Only a `u64` can hold it.
    UInt(u64),
    Float(Real),
    Str(String),
    Char(u8),

    // Keywords
    Up,
    Use,
    Extern,
    Fn,
    Type,
    Let,
    Var,
    /// `threadlocal`, before a module-level `var` each thread has its own copy of.
    Threadlocal,
    If,
    Else,
    Loop,
    In,
    Match,
    Defer,
    ErrDefer,
    Return,
    Break,
    Continue,
    Try,
    Catch,
    Ok,
    Err,
    As,
    True,
    False,
    Null,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Dollar,
    Shl,
    Shr,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AmpAmp,
    PipePipe,
    Bang,
    /// `?`, which makes a type optional: `?T`.
    Question,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    /// `+%`, `-%`, `*%`: arithmetic that wraps round on overflow.
    PlusPercent,
    MinusPercent,
    StarPercent,
    /// `+%=`, `-%=`, `*%=`.
    PlusPercentEq,
    MinusPercentEq,
    StarPercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,

    // Punctuation
    Arrow,    // ->
    FatArrow, // =>
    DotDotDot, // ...
    DotDotEq, // ..=
    DotDot,   // ..
    DotStar,  // .*
    Dot,
    Comma,
    Colon,
    Semi,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,

    Label(String),
    /// A name in backticks, which in a pattern is the value the name has.
    Quoted(String),
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// A comment, which the token list leaves out. `text` is the comment as written, from its
/// `//` or `/*` to its end.
#[derive(Debug, Clone)]
pub struct Comment {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// The words of the language: those that are reserved, and those that mean something in one place only.
pub const WORDS: &[&str] = &[
    "fn", "type", "let", "var", "up", "use", "extern", "if", "else", "loop",
    "in", "match", "return", "defer", "errdefer", "threadlocal", "break", "continue", "try", "catch", "as",
    "interface", "packed", "union", "distinct", "align", "test", "bench", "true", "false", "null", "snode", "ok", "err",
];

pub struct Lexer<'a> {
    comments: Vec<Comment>,
    src: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
    file_id: usize,
    file_name: String,
    /// The number being read follows a `.`: it is a tuple's field, whole digits and no more,
    /// so that `t.0.1` is field 1 of field 0 and not `t.` and the float `0.1`.
    field_index: bool,
    no_comments: bool,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str, file_id: usize, file_name: impl Into<String>) -> Self {
        Self {
            comments: Vec::new(),
            src: src.as_bytes(),
            // A UTF-8 byte order mark, as some Windows editors write, is not part of the code
            // (BUG 268); offsets still count it, so spans index the text as read.
            pos: if src.starts_with('\u{feff}') { 3 } else { 0 },
            line: 1,
            col: 1,
            file_id,
            file_name: file_name.into(),
            field_index: false,
            no_comments: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    fn advance(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    pub fn tokenize(mut self) -> Result<Vec<Token>, Diagnostic> {
        self.no_comments = true;
        self.tokenize_inner()
    }

    /// As `tokenize`, and also the comments, in the order they appear.
    pub fn tokenize_with_comments(mut self) -> Result<(Vec<Token>, Vec<Comment>), Diagnostic> {
        let tokens = self.tokenize_inner()?;
        Ok((tokens, self.comments))
    }

    fn note_comment(&mut self, start: usize) {
        let text = String::from_utf8_lossy(&self.src[start..self.pos]).into_owned();
        self.comments.push(Comment { start, end: self.pos, text });
    }

    fn tokenize_inner(&mut self) -> Result<Vec<Token>, Diagnostic> {
        let mut tokens = Vec::new();
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' => {
                    self.advance();
                }
                b'\n' => {
                    let start = self.pos;
                    let line = self.line;
                    let col = self.col;
                    self.advance();
                    // Collapse consecutive newlines
                    if !matches!(tokens.last().map(|t: &Token| &t.kind), Some(TokenKind::Newline)) {
                        tokens.push(Token {
                            kind: TokenKind::Newline,
                            span: Span::new(self.file_id, start, self.pos, line, col),
                        });
                    }
                }
                b'/' if self.peek_at(1) == Some(b'/') => {
                    let start = self.pos;
                    if self.no_comments {
                        let n = self.src[start..].iter().position(|&c| c == b'\n').unwrap_or(self.src.len() - start);
                        self.pos += n;
                        self.col += n;
                        continue;
                    }
                    while let Some(c) = self.peek() {
                        if c == b'\n' {
                            break;
                        }
                        self.advance();
                    }
                    self.note_comment(start);
                }
                b'/' if self.peek_at(1) == Some(b'*') => {
                    let start = self.pos;
                    let line = self.line;
                    let col = self.col;
                    self.advance();
                    self.advance();
                    let mut depth = 1;
                    while depth > 0 {
                        match (self.peek(), self.peek_at(1)) {
                            (Some(b'/'), Some(b'*')) => {
                                self.advance();
                                self.advance();
                                depth += 1;
                            }
                            (Some(b'*'), Some(b'/')) => {
                                self.advance();
                                self.advance();
                                depth -= 1;
                            }
                            (Some(_), _) => {
                                self.advance();
                            }
                            (None, _) => {
                                return Err(Diagnostic::new(
                                    Span::new(self.file_id, start, self.pos, line, col),
                                    &self.file_name,
                                    "unterminated block comment",
                                ));
                            }
                        }
                    }
                    self.note_comment(start);
                }
                b'"' => {
                    tokens.push(self.lex_string()?);
                }
                b'r' if self.is_raw_string_start() => {
                    tokens.push(self.lex_raw_string()?);
                }
                b'\'' if self.is_label_start() => {
                    tokens.push(self.lex_label());
                }
                b'\'' => {
                    tokens.push(self.lex_char()?);
                }
                b'0'..=b'9' => {
                    self.field_index = matches!(tokens.last().map(|t: &Token| &t.kind), Some(TokenKind::Dot));
                    tokens.push(self.lex_number()?);
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    tokens.push(self.lex_ident());
                }
                _ => {
                    tokens.push(self.lex_punct()?);
                }
            }
        }
        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.file_id, self.pos, self.pos, self.line, self.col),
        });
        Ok(tokens)
    }

    fn lex_string(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        self.advance(); // opening "
        let mut s = String::new();
        while let Some(b) = self.advance() {
            match b {
                b'"' => {
                    return Ok(Token {
                        kind: TokenKind::Str(s),
                        span: Span::new(self.file_id, start, self.pos, line, col),
                    });
                }
                b'\\' => {
                    let (at, at_line, at_col) = (self.pos - 1, self.line, self.col - 1);
                    let esc = self.advance().ok_or_else(|| {
                        Diagnostic::new(
                            Span::new(self.file_id, start, self.pos, line, col),
                            &self.file_name,
                            "unterminated escape sequence in string literal",
                        )
                    })?;
                    match esc {
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'\\' => s.push('\\'),
                        b'"' => s.push('"'),
                        b'0' => s.push('\0'),
                        b'x' => {
                            let h1 = self.advance();
                            let h2 = self.advance();
                            let hex_val = |opt: Option<u8>| -> Option<u8> {
                                match opt? {
                                    b'0'..=b'9' => Some(opt? - b'0'),
                                    b'a'..=b'f' => Some(opt? - b'a' + 10),
                                    b'A'..=b'F' => Some(opt? - b'A' + 10),
                                    _ => None,
                                }
                            };
                            if let (Some(a), Some(b)) = (hex_val(h1), hex_val(h2)) {
                                s.push(((a << 4) | b) as char);
                            } else {
                                return Err(Diagnostic::new(
                                    Span::new(self.file_id, start, self.pos, line, col),
                                    &self.file_name,
                                    "invalid \\xHH hex escape in string literal",
                                ));
                            }
                        }
                        _ => {
                            // The whole character, which beyond ASCII is more than the one byte read.
                            let rest = std::str::from_utf8(&self.src[at + 1..]).ok().and_then(|text| text.chars().next()).unwrap_or('\n');
                            let (end, message) = match rest {
                                '\n' | '\r' => (at + 1, "a text does not go on over a line's end with a '\\': write its lines as they are, with no '\\', or '\\n' where one ends".to_string()),
                                c => (at + 1 + c.len_utf8(), format!("unknown escape sequence '\\{c}'")),
                            };
                            return Err(Diagnostic::new(Span::new(self.file_id, at, end, at_line, at_col), &self.file_name, message));
                        }
                    }
                }
                other => s.push(other as char),
            }
        }
        Err(Diagnostic::new(
            Span::new(self.file_id, start, self.pos, line, col),
            &self.file_name,
            "unterminated string literal",
        ))
    }

    fn is_raw_string_start(&self) -> bool {
        if self.peek() != Some(b'r') {
            return false;
        }
        let mut offset = 1;
        while self.peek_at(offset) == Some(b'#') {
            offset += 1;
        }
        self.peek_at(offset) == Some(b'"')
    }

    fn lex_raw_string(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        self.advance(); // 'r'
        let mut hashes = 0usize;
        while self.peek() == Some(b'#') {
            self.advance();
            hashes += 1;
        }
        self.advance(); // opening '"'
        let mut s = String::new();
        while let Some(b) = self.advance() {
            if b == b'"' {
                let mut matched = true;
                for i in 0..hashes {
                    if self.peek_at(i) != Some(b'#') {
                        matched = false;
                        break;
                    }
                }
                if matched {
                    for _ in 0..hashes {
                        self.advance();
                    }
                    return Ok(Token {
                        kind: TokenKind::Str(s),
                        span: Span::new(self.file_id, start, self.pos, line, col),
                    });
                }
            }
            s.push(b as char);
        }
        Err(Diagnostic::new(
            Span::new(self.file_id, start, self.pos, line, col),
            &self.file_name,
            "unterminated raw string literal",
        ))
    }

    fn is_label_start(&self) -> bool {
        if self.peek() != Some(b'\'') {
            return false;
        }
        let first = match self.peek_at(1) {
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => c,
            _ => return false,
        };
        let _ = first;
        self.peek_at(2) != Some(b'\'')
    }

    fn lex_label(&mut self) -> Token {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        self.advance(); // '\''
        let name_start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.advance();
            } else {
                break;
            }
        }
        let name = String::from_utf8_lossy(&self.src[name_start..self.pos]).to_string();
        Token {
            kind: TokenKind::Label(name),
            span: Span::new(self.file_id, start, self.pos, line, col),
        }
    }

    fn lex_char(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        self.advance(); // opening '
        let ch = match self.advance() {
            Some(b'\\') => match self.advance() {
                Some(b'n') => b'\n',
                Some(b'r') => b'\r',
                Some(b't') => b'\t',
                Some(b'\\') => b'\\',
                Some(b'\'') => b'\'',
                Some(b'"') => b'"',
                Some(b'0') => b'\0',
                // `\xHH`: any byte, written as two hex digits, as in a string literal.
                Some(b'x') => {
                    let hex = |b: Option<u8>| -> Option<u8> {
                        match b? {
                            c @ b'0'..=b'9' => Some(c - b'0'),
                            c @ b'a'..=b'f' => Some(c - b'a' + 10),
                            c @ b'A'..=b'F' => Some(c - b'A' + 10),
                            _ => None,
                        }
                    };
                    let high = hex(self.advance());
                    let low = hex(self.advance());
                    match (high, low) {
                        (Some(a), Some(b)) => (a << 4) | b,
                        _ => {
                            return Err(Diagnostic::new(
                                Span::new(self.file_id, start, self.pos, line, col),
                                &self.file_name,
                                "invalid \\xHH hex escape in character literal",
                            ));
                        }
                    }
                }
                _ => {
                    return Err(Diagnostic::new(
                        Span::new(self.file_id, start, self.pos, line, col),
                        &self.file_name,
                        "invalid character escape",
                    ));
                }
            },
            Some(c) if !c.is_ascii() => {
                while self.src.get(self.pos).is_some_and(|b| b & 0xC0 == 0x80) {
                    self.advance();
                }
                let shown = String::from_utf8_lossy(&self.src[start + 1..self.pos]).into_owned();
                let number = shown.chars().next().map_or(0, |c| c as u32);
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    format!("a character literal is one byte, and `{shown}` is {}: write it as text, \"{shown}\", or its number, 0x{number:X}", shown.len()),
                ));
            }
            Some(c) => c,
            None => {
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    "unterminated character literal",
                ));
            }
        };
        if self.advance() != Some(b'\'') {
            return Err(Diagnostic::new(
                Span::new(self.file_id, start, self.pos, line, col),
                &self.file_name,
                "expected closing quote for character literal",
            ));
        }
        Ok(Token {
            kind: TokenKind::Char(ch),
            span: Span::new(self.file_id, start, self.pos, line, col),
        })
    }

    /// The error for a hex, binary or octal literal with more than 64 bits of digits, in
    /// the words used for a decimal one.
    fn literal_too_large(&self, start: usize, line: usize, col: usize) -> Diagnostic {
        let text = String::from_utf8_lossy(&self.src[start..self.pos]);
        Diagnostic::new(
            Span::new(self.file_id, start, self.pos, line, col),
            &self.file_name,
            format!("integer literal '{text}' is too large for any integer type"),
        )
    }

    fn lex_number(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let tok = self.lex_number_digits()?;
        // A number runs into nothing: `0b102`, `0x1fz` and `12abc` are mistakes, not a
        // number followed by more.
        if let Some(b) = self.peek()
            && b.is_ascii_alphanumeric()
        {
            let binary = matches!(self.src.get(start..start + 2), Some(b"0b" | b"0B"));
            let message = if binary && b.is_ascii_digit() {
                format!("invalid binary digit '{}'", b as char)
            } else {
                // `5u8`, `1.0f`: what other languages write for the type.
                let suffix = matches!(b, b'u' | b'i' | b'f' | b'l' | b'U' | b'F' | b'L');
                let note = if suffix { "; its type is that of the place it goes to, or is said with `as`" } else { "" };
                format!("invalid character '{}' in number literal{note}", b as char)
            };
            return Err(Diagnostic::new(
                Span::new(self.file_id, self.pos, self.pos + 1, self.line, self.col),
                &self.file_name,
                message,
            ));
        }
        Ok(tok)
    }

    fn lex_number_digits(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'x' | b'X')) {
            self.advance();
            self.advance();
            let mut val: u64 = 0;
            let mut digits = 0;
            let mut overflow = false;
            while let Some(b) = self.peek() {
                if b == b'_' {
                    self.advance();
                    continue;
                }
                let d = match b {
                    b'0'..=b'9' => (b - b'0') as u64,
                    b'a'..=b'f' => (b - b'a' + 10) as u64,
                    b'A'..=b'F' => (b - b'A' + 10) as u64,
                    _ => break,
                };
                // A digit that would not fit in 64 bits is counted, not dropped: the literal
                // is refused below once all of it has been read.
                overflow |= val >> 60 != 0;
                val = (val << 4) | d;
                digits += 1;
                self.advance();
            }
            if overflow {
                return Err(self.literal_too_large(start, line, col));
            }
            if digits == 0 {
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    "expected hex digits after 0x",
                ));
            }
            return Ok(Token {
                kind: int_token(val),
                span: Span::new(self.file_id, start, self.pos, line, col),
            });
        }
        if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'b' | b'B')) {
            self.advance();
            self.advance();
            let mut val: u64 = 0;
            let mut digits = 0;
            let mut overflow = false;
            while let Some(b) = self.peek() {
                if b == b'_' {
                    self.advance();
                    continue;
                }
                match b {
                    b'0' | b'1' => {
                        overflow |= val >> 63 != 0;
                        val = (val << 1) | ((b - b'0') as u64);
                        digits += 1;
                        self.advance();
                    }
                    _ => break,
                }
            }
            if overflow {
                return Err(self.literal_too_large(start, line, col));
            }
            if digits == 0 {
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    "expected binary digits after 0b",
                ));
            }
            return Ok(Token {
                kind: int_token(val),
                span: Span::new(self.file_id, start, self.pos, line, col),
            });
        }
        if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'o' | b'O')) {
            self.advance();
            self.advance();
            let mut val: u64 = 0;
            let mut digits = 0;
            let mut overflow = false;
            while let Some(b) = self.peek() {
                if b == b'_' {
                    self.advance();
                    continue;
                }
                match b {
                    b'0'..=b'7' => {
                        overflow |= val >> 61 != 0;
                        val = (val << 3) | ((b - b'0') as u64);
                        digits += 1;
                        self.advance();
                    }
                    b'8' | b'9' => {
                        return Err(Diagnostic::new(
                            Span::new(self.file_id, self.pos, self.pos + 1, self.line, self.col),
                            &self.file_name,
                            format!("invalid octal digit '{}'", b as char),
                        ));
                    }
                    _ => break,
                }
            }
            if overflow {
                return Err(self.literal_too_large(start, line, col));
            }
            if digits == 0 {
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    "expected octal digits after 0o",
                ));
            }
            return Ok(Token {
                kind: int_token(val),
                span: Span::new(self.file_id, start, self.pos, line, col),
            });
        }

        let mut buf = String::new();
        let mut is_float = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                buf.push(b as char);
                self.advance();
            } else if b == b'_' {
                self.advance();
            } else if b == b'.' && !self.field_index && self.peek_at(1).map(|c| c.is_ascii_digit()).unwrap_or(false) {
                if is_float {
                    break;
                }
                is_float = true;
                buf.push('.');
                self.advance();
            } else {
                break;
            }
        }
        // Optional scientific exponent: `e`/`E` followed by optional `+`/`-` and 1+ digits
        if !self.field_index && matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            buf.push('e');
            self.advance();
            if let Some(sign @ (b'+' | b'-')) = self.peek() {
                buf.push(sign as char);
                self.advance();
            }
            let mut exp_digits = 0usize;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    buf.push(b as char);
                    exp_digits += 1;
                    self.advance();
                } else if b == b'_' {
                    self.advance();
                } else {
                    break;
                }
            }
            if exp_digits == 0 {
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    "expected exponent digits in float literal",
                ));
            }
        }
        let span = Span::new(self.file_id, start, self.pos, line, col);
        if is_float {
            let (Ok(wide), Ok(single)) = (buf.parse(), buf.parse()) else {
                return Err(Diagnostic::new(span, &self.file_name, format!("invalid float literal '{buf}'")));
            };
            Ok(Token { kind: TokenKind::Float(Real { wide, single }), span })
        } else {
            let kind = match buf.parse::<i64>() {
                Ok(v) => TokenKind::Int(v),
                Err(_) => TokenKind::UInt(buf.parse::<u64>().map_err(|_| {
                    Diagnostic::new(
                        span,
                        &self.file_name,
                        format!("integer literal '{buf}' is too large for any integer type"),
                    )
                })?),
            };
            Ok(Token { kind, span })
        }
    }

    fn lex_ident(&mut self) -> Token {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.advance();
            } else {
                break;
            }
        }
        let text = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
        let kind = match text {
            "up" => TokenKind::Up,
            "use" => TokenKind::Use,
            "extern" => TokenKind::Extern,
            "fn" => TokenKind::Fn,
            "type" => TokenKind::Type,
            "let" => TokenKind::Let,
            "var" => TokenKind::Var,
            "threadlocal" => TokenKind::Threadlocal,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "loop" => TokenKind::Loop,
            "in" => TokenKind::In,
            "match" => TokenKind::Match,
            "defer" => TokenKind::Defer,
            "errdefer" => TokenKind::ErrDefer,
            "return" => TokenKind::Return,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "try" => TokenKind::Try,
            "catch" => TokenKind::Catch,
            "ok" => TokenKind::Ok,
            "err" => TokenKind::Err,
            "as" => TokenKind::As,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "null" => TokenKind::Null,
            _ => TokenKind::Ident(text.to_string()),
        };
        Token {
            kind,
            span: Span::new(self.file_id, start, self.pos, line, col),
        }
    }

    /// How a reserved word is written, for the token it is lexed as; `None` for any other token.
    pub fn reserved_word(kind: &TokenKind) -> Option<&'static str> {
        Some(match kind {
            TokenKind::Up => "up",
            TokenKind::Use => "use",
            TokenKind::Extern => "extern",
            TokenKind::Fn => "fn",
            TokenKind::Type => "type",
            TokenKind::Let => "let",
            TokenKind::Var => "var",
            TokenKind::Threadlocal => "threadlocal",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::Loop => "loop",
            TokenKind::In => "in",
            TokenKind::Match => "match",
            TokenKind::Defer => "defer",
            TokenKind::ErrDefer => "errdefer",
            TokenKind::Return => "return",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::Try => "try",
            TokenKind::Catch => "catch",
            TokenKind::Ok => "ok",
            TokenKind::Err => "err",
            TokenKind::As => "as",
            TokenKind::True => "true",
            TokenKind::False => "false",
            TokenKind::Null => "null",
            _ => return None,
        })
    }

    fn lex_punct(&mut self) -> Result<Token, Diagnostic> {
        let start = self.pos;
        let line = self.line;
        let col = self.col;
        let b = self.advance().unwrap();
        let next = self.peek();
        let kind = match (b, next) {
            (b'-', Some(b'>')) => { self.advance(); TokenKind::Arrow }
            (b'=', Some(b'>')) => { self.advance(); TokenKind::FatArrow }
            (b'=', Some(b'=')) => { self.advance(); TokenKind::EqEq }
            (b'!', Some(b'=')) => { self.advance(); TokenKind::BangEq }
            (b'<', Some(b'=')) => { self.advance(); TokenKind::LtEq }
            (b'>', Some(b'=')) => { self.advance(); TokenKind::GtEq }
            (b'<', Some(b'<')) => {
                self.advance();
                if self.peek() == Some(b'=') {
                    self.advance();
                    TokenKind::ShlEq
                } else {
                    TokenKind::Shl
                }
            }
            (b'>', Some(b'>')) => {
                self.advance();
                if self.peek() == Some(b'=') {
                    self.advance();
                    TokenKind::ShrEq
                } else {
                    TokenKind::Shr
                }
            }
            (b'&', Some(b'&')) => { self.advance(); TokenKind::AmpAmp }
            (b'|', Some(b'|')) => { self.advance(); TokenKind::PipePipe }
            (b'&', Some(b'=')) => { self.advance(); TokenKind::AmpEq }
            (b'|', Some(b'=')) => { self.advance(); TokenKind::PipeEq }
            (b'^', Some(b'=')) => { self.advance(); TokenKind::CaretEq }
            (b'+', Some(b'%')) => {
                self.advance();
                if self.peek() == Some(b'=') { self.advance(); TokenKind::PlusPercentEq } else { TokenKind::PlusPercent }
            }
            (b'-', Some(b'%')) => {
                self.advance();
                if self.peek() == Some(b'=') { self.advance(); TokenKind::MinusPercentEq } else { TokenKind::MinusPercent }
            }
            (b'*', Some(b'%')) => {
                self.advance();
                if self.peek() == Some(b'=') { self.advance(); TokenKind::StarPercentEq } else { TokenKind::StarPercent }
            }
            (b'+', Some(b'=')) => { self.advance(); TokenKind::PlusEq }
            (b'-', Some(b'=')) => { self.advance(); TokenKind::MinusEq }
            (b'*', Some(b'=')) => { self.advance(); TokenKind::StarEq }
            (b'/', Some(b'=')) => { self.advance(); TokenKind::SlashEq }
            (b'%', Some(b'=')) => { self.advance(); TokenKind::PercentEq }
            (b'.', Some(b'.')) => {
                self.advance();
                if self.peek() == Some(b'.') {
                    self.advance();
                    TokenKind::DotDotDot
                } else if self.peek() == Some(b'=') {
                    self.advance();
                    TokenKind::DotDotEq
                } else {
                    TokenKind::DotDot
                }
            }
            (b'.', Some(b'*')) => { self.advance(); TokenKind::DotStar }
            (b'+', _) => TokenKind::Plus,
            (b'-', _) => TokenKind::Minus,
            (b'*', _) => TokenKind::Star,
            (b'/', _) => TokenKind::Slash,
            (b'%', _) => TokenKind::Percent,
            (b'&', _) => TokenKind::Amp,
            (b'|', _) => TokenKind::Pipe,
            (b'^', _) => TokenKind::Caret,
            (b'~', _) => TokenKind::Tilde,
            (b'$', _) => TokenKind::Dollar,
            (b'<', _) => TokenKind::Lt,
            (b'>', _) => TokenKind::Gt,
            (b'!', _) => TokenKind::Bang,
            (b'?', _) => TokenKind::Question,
            (b'=', _) => TokenKind::Eq,
            (b'.', _) => TokenKind::Dot,
            (b',', _) => TokenKind::Comma,
            (b':', _) => TokenKind::Colon,
            (b';', _) => TokenKind::Semi,
            (b'(', _) => TokenKind::LParen,
            (b')', _) => TokenKind::RParen,
            (b'[', _) => TokenKind::LBracket,
            (b']', _) => TokenKind::RBracket,
            (b'{', _) => TokenKind::LBrace,
            (b'}', _) => TokenKind::RBrace,
            (b'`', _) => {
                let from = self.pos;
                while self.src.get(self.pos).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                    self.advance();
                }
                let name = String::from_utf8_lossy(&self.src[from..self.pos]).into_owned();
                let closed = self.src.get(self.pos) == Some(&b'`');
                if name.is_empty() || name.as_bytes()[0].is_ascii_digit() || !closed {
                    return Err(Diagnostic::new(
                        Span::new(self.file_id, start, self.pos.max(start + 1), line, col),
                        &self.file_name,
                        "backticks hold one name, whose value a pattern is to be equal to: `` `limit` ``",
                    ));
                }
                self.advance();
                TokenKind::Quoted(name)
            }
            _ => {
                // The whole character, which beyond ASCII is more than the one byte read.
                let rest = std::str::from_utf8(&self.src[start..]).ok().and_then(|text| text.chars().next());
                let shown = rest.unwrap_or(b as char);
                while self.pos < start + shown.len_utf8() && self.pos < self.src.len() {
                    self.advance();
                }
                // `n @ 1..=5`, from Rust: a name comes before it.
                let before = self.src[..start].trim_ascii_end().last();
                let more = match shown {
                    '@' if before.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') => ": a pattern that names what it tests is a name and a guard, `n if n >= 1 && n <= 5 => ...`",
                    _ => "",
                };
                return Err(Diagnostic::new(
                    Span::new(self.file_id, start, self.pos, line, col),
                    &self.file_name,
                    format!("unexpected character '{shown}'{more}"),
                ));
            }
        };
        Ok(Token {
            kind,
            span: Span::new(self.file_id, start, self.pos, line, col),
        })
    }
}

impl TokenKind {
    /// The token as a message names it: as it is written (`return`, `=>`, the name itself),
    /// or what it is where it has no spelling of its own (the end of the line).
    pub fn spelled(&self) -> String {
        use TokenKind as K;
        if let Some(word) = Lexer::reserved_word(self) {
            return format!("`{word}`");
        }
        let sign = match self {
            K::Ident(name) => return format!("`{name}`"),
            K::Int(v) => return format!("`{v}`"),
            K::UInt(v) => return format!("`{v}`"),
            K::Float(v) => return format!("`{}`", v.wide),
            K::Str(_) => return "a string".to_string(),
            K::Char(_) => return "a character".to_string(),
            K::Label(name) => return format!("the label `'{name}`"),
            K::Quoted(name) => return format!("the name `{name}` in backticks"),
            K::Newline => return "the end of the line".to_string(),
            K::Eof => return "the end of the file".to_string(),
            K::Plus => "+",
            K::Minus => "-",
            K::Star => "*",
            K::Slash => "/",
            K::Percent => "%",
            K::Amp => "&",
            K::Pipe => "|",
            K::Caret => "^",
            K::Tilde => "~",
            K::Dollar => "$",
            K::Shl => "<<",
            K::Shr => ">>",
            K::EqEq => "==",
            K::BangEq => "!=",
            K::Lt => "<",
            K::LtEq => "<=",
            K::Gt => ">",
            K::GtEq => ">=",
            K::AmpAmp => "&&",
            K::PipePipe => "||",
            K::Bang => "!",
            K::Question => "?",
            K::Eq => "=",
            K::PlusEq => "+=",
            K::MinusEq => "-=",
            K::StarEq => "*=",
            K::SlashEq => "/=",
            K::PercentEq => "%=",
            K::PlusPercent => "+%",
            K::MinusPercent => "-%",
            K::StarPercent => "*%",
            K::PlusPercentEq => "+%=",
            K::MinusPercentEq => "-%=",
            K::StarPercentEq => "*%=",
            K::AmpEq => "&=",
            K::PipeEq => "|=",
            K::CaretEq => "^=",
            K::ShlEq => "<<=",
            K::ShrEq => ">>=",
            K::Arrow => "->",
            K::FatArrow => "=>",
            K::DotDotDot => "...",
            K::DotDotEq => "..=",
            K::DotDot => "..",
            K::DotStar => ".*",
            K::Dot => ".",
            K::Comma => ",",
            K::Colon => ":",
            K::Semi => ";",
            K::LParen => "(",
            K::RParen => ")",
            K::LBracket => "[",
            K::RBracket => "]",
            K::LBrace => "{",
            K::RBrace => "}",
            // Every word is a reserved word, taken above.
            _ => return format!("{self:?}"),
        };
        format!("`{sign}`")
    }
}

/// The token for an integer literal written in hex, binary or octal. A value above the
/// signed 64-bit range keeps its own kind, as a decimal one does, so that what was written
/// is not mistaken for a negative number.
fn int_token(value: u64) -> TokenKind {
    match i64::try_from(value) {
        Ok(v) => TokenKind::Int(v),
        Err(_) => TokenKind::UInt(value),
    }
}
