//! Canonical AST-based formatter for Strata source files (`strata fmt`).

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Comment, Lexer};
use crate::parser::Parser;

pub fn format_source(src: &str, file_name: &str) -> Result<String, Diagnostic> {
    // Parsing recurses once per level of nesting; it gets the stack a build gets.
    crate::stack::with_room(|| format_source_here(src, file_name))
}

fn format_source_here(src: &str, file_name: &str) -> Result<String, Diagnostic> {
    let (tokens, comments) = Lexer::new(src, 0, file_name).tokenize_with_comments()?;
    let (ast, parens) = Parser::new(tokens, file_name).parse_module_with_parens()?;
    let mut line_starts = vec![0usize];
    line_starts.extend(src.bytes().enumerate().filter(|&(_, b)| b == b'\n').map(|(i, _)| i + 1));
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
        comments,
        next_comment: 0,
        flat: 0,
        line_starts,
        src: src.to_string(),
        parens: parens.into_iter().collect(),
    };
    f.fmt_module(&ast);
    Ok(f.out)
}

/// A type as the formatter writes it, for tools that show signatures (`strata doc`).
pub fn format_type(ty: &TypeExpr) -> String {
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
        comments: Vec::new(),
        next_comment: 0,
        flat: 0,
        line_starts: vec![0],
        src: String::new(),
        parens: crate::quick::HashSet::default(),
    };
    f.fmt_type(ty);
    f.out
}

/// The text of a string literal as the formatter writes it, quotes included.
pub fn string_literal(s: &str) -> String {
    let mut out = String::new();
    push_string_literal(&mut out, s);
    out
}

/// Write a string literal. It is a sequence of bytes, held one byte to a `char`. Text that
/// was written as UTF-8 goes back out as it was; a byte that is not part of valid text, or
/// is a control code, goes out as an escape.
fn push_string_literal(out: &mut String, s: &str) {
    let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
    out.push('"');
    let mut rest = &bytes[..];
    while !rest.is_empty() {
        let good = match std::str::from_utf8(rest) {
            Ok(_) => rest.len(),
            Err(e) => e.valid_up_to(),
        };
        let text = std::str::from_utf8(&rest[..good]).expect("checked just above");
        for ch in text.chars() {
            match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\0' => out.push_str("\\0"),
                c if (c as u32) < 0x20 || c == '\u{7f}' => {
                    out.push_str(&format!("\\x{:02X}", c as u32));
                }
                other => out.push(other),
            }
        }
        rest = &rest[good..];
        if let Some((&byte, after)) = rest.split_first() {
            out.push_str(&format!("\\x{byte:02X}"));
            rest = after;
        }
    }
    out.push('"');
}

struct Formatter {
    out: String,
    indent: usize,
    /// The source's comments, in order. The syntax tree does not hold them, so they are
    /// written back by position: each goes out just before the first declaration,
    /// statement, field or arm that follows it in the source.
    comments: Vec<Comment>,
    /// The first comment not yet written.
    next_comment: usize,
    /// Where each source line begins, for telling which line a position is on.
    line_starts: Vec<usize>,
    /// The source, for writing literals as they were spelled. Empty when formatting a lone
    /// type, which is then written from its value.
    src: String,
    /// The start and end of each expression the source has in parentheses of its own.
    parens: crate::quick::HashSet<(usize, usize)>,
    /// Above zero while a list is being tried on one line: the lists inside it are then
    /// written on that line too, and it is the outer one that breaks if the line is too long.
    flat: usize,
}

/// The longest line a list is left on: a call's arguments, a record's or an array's values
/// or a function's parameters that would end past it go one to a line (BUG 346). It is the
/// width the comments of `std` and the kits are wrapped to.
const MAX_WIDTH: usize = 100;

/// A list whose items take no more than this on one line is left on its line.
const SHORT_LIST: usize = 32;

/// How a list is written when it does not fit its line.
#[derive(Clone, Copy)]
struct List {
    /// The source from the list's opening bracket to its closing one: a comment in there
    /// keeps its place, which takes the list off its one line.
    span: (usize, usize),
    /// A record's values have a space inside the braces: `P { x: 1 }`.
    pad: bool,
    /// Short values (an array of numbers) go as many to a line as fit, not one each.
    fill: bool,
    /// What follows the last item with no comma of its own: a foreign function's `...`.
    tail: Option<&'static str>,
}

/// A value short enough that an array of them is written several to a line.
fn is_short_value(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Char(_) | ExprKind::Null | ExprKind::Ident(_) => true,
        ExprKind::Unary { expr, .. } => is_short_value(expr),
        ExprKind::Cast { expr, .. } => is_short_value(expr),
        ExprKind::Field { base, .. } => is_short_value(base),
        _ => false,
    }
}

/// A value that is itself a list in brackets: alone in a list it stays on the opening line
/// and breaks inside its own brackets, `v.push(Point {` ... `})`.
fn is_bracketed(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::StructLit { .. } | ExprKind::ArrayLit(_) | ExprKind::Call { .. } => true,
        ExprKind::AddrOf(inner) | ExprKind::RowAt(inner) | ExprKind::Fixed(inner) => is_bracketed(inner),
        _ => false,
    }
}

/// A character literal for byte `c`. A printable character is written as itself; any other
/// byte as an escape, so that a control code never sits invisibly in the source.
fn push_char_literal(out: &mut String, c: u8) {
    match c {
        b'\n' => out.push_str("'\\n'"),
        b'\r' => out.push_str("'\\r'"),
        b'\t' => out.push_str("'\\t'"),
        b'\\' => out.push_str("'\\\\'"),
        b'\'' => out.push_str("'\\''"),
        b'\0' => out.push_str("'\\0'"),
        other if (0x20..0x7f).contains(&other) => out.push_str(&format!("'{}'", other as char)),
        other => out.push_str(&format!("'\\x{other:02X}'")),
    }
}

/// How tightly an expression holds together, from 0 (loosest) to 13. An operand that is
/// looser than its place allows is printed in parentheses. The numbers for binary
/// operators are the parser's.
fn rank(e: &Expr) -> u8 {
    match &e.kind {
        // `if`, `match` and function literals end in a block and start with a keyword;
        // as an operand they are clearest, and always safe, in parentheses.
        ExprKind::Catch { .. }
        | ExprKind::IfExpr { .. }
        | ExprKind::MatchExpr { .. }
        | ExprKind::Block { .. }
        | ExprKind::Left
        | ExprKind::FnLit { .. } => 0,
        ExprKind::Binary { op, .. } => match op {
            BinaryOp::Or => 1,
            BinaryOp::And => 2,
            BinaryOp::BitOr => 3,
            BinaryOp::BitXor => 4,
            BinaryOp::BitAnd => 5,
            BinaryOp::Eq | BinaryOp::Ne => 6,
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => 7,
            BinaryOp::Shl | BinaryOp::Shr => 8,
            BinaryOp::Add | BinaryOp::Sub => 9,
            BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => 10,
            BinaryOp::Rotl64 | BinaryOp::Rotr64 | BinaryOp::Rotl32 | BinaryOp::Rotr32 => unreachable!("rotations have no syntax"),
        },
        ExprKind::Cast { .. } => CAST,
        ExprKind::Unary { .. } | ExprKind::AddrOf(_) | ExprKind::RowAt(_) | ExprKind::Try(_) => PREFIX,
        _ => POSTFIX,
    }
}
const CAST: u8 = 11;
const PREFIX: u8 = 12;
const POSTFIX: u8 = 13;

/// True if a struct literal would be the first thing the parser meets where it is looking
/// for the `{` that opens a block, as after `if` or `loop`.
fn exposes_struct_lit(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::StructLit { .. } => true,
        ExprKind::Binary { left, right, .. } => exposes_struct_lit(left) || exposes_struct_lit(right),
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => exposes_struct_lit(expr),
        // A fallback written without braces is as bare as what `catch` applies to.
        ExprKind::Catch { expr, handler, .. } => {
            exposes_struct_lit(expr)
                || catch_fallback(handler).is_some_and(exposes_struct_lit)
                || matches!(catch_leaving(handler), Some(Stmt { kind: StmtKind::Return(Some(e)), .. }) if exposes_struct_lit(e))
        }
        ExprKind::AddrOf(inner) | ExprKind::RowAt(inner) | ExprKind::Deref(inner) | ExprKind::Try(inner) => exposes_struct_lit(inner),
        ExprKind::Field { base, .. } | ExprKind::Index { base, .. } | ExprKind::SliceExpr { base, .. } | ExprKind::Instantiate { base, .. } => {
            exposes_struct_lit(base)
        }
        ExprKind::Call { callee, .. } => exposes_struct_lit(callee),
        _ => false,
    }
}

/// Whether `e` is one call of a function by its name or path, which `$` marks with no parentheses.
fn is_named_call(e: &Expr) -> bool {
    fn is_path(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Ident(name) => !crate::builtins::parser_reserves(name),
            ExprKind::Field { base, .. } => is_path(base),
            _ => false,
        }
    }
    matches!(&e.kind, ExprKind::Call { callee, .. } if is_path(callee))
}

/// The statement of a branch that only leaves, and so may stand without braces.
fn only_leaves(e: &Expr) -> Option<&Stmt> {
    match &e.kind {
        ExprKind::Block { stmts, value } if matches!(value.kind, ExprKind::Left) => match stmts.as_slice() {
            [only] => Some(only),
            _ => None,
        },
        _ => None,
    }
}

/// The handler of a `catch` that leaves, if it was written without braces.
fn catch_leaving(handler: &Block) -> Option<&Stmt> {
    match handler.stmts.as_slice() {
        [only] if only.span.start() == handler.span.start() && !matches!(only.kind, StmtKind::Expr(_)) => Some(only),
        _ => None,
    }
}

/// The handler of a `catch` when it is one expression, which is written without braces.
fn catch_fallback(handler: &Block) -> Option<&Expr> {
    match handler.stmts.as_slice() {
        [Stmt { kind: StmtKind::Expr(e), .. }] => Some(e),
        _ => None,
    }
}

/// True if `e` could be read as a type. In `a[i](x)` the parser tries `[i]` as a type
/// argument first, so an index like that is not safe as the thing being called.
fn reads_as_type(e: &Expr) -> bool {
    let is_name = |s: &str| !s.starts_with(|c: char| c.is_ascii_digit());
    let is_path = |e: &Expr| match &e.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { base, name } => matches!(base.kind, ExprKind::Ident(_)) && is_name(name),
        _ => false,
    };
    match &e.kind {
        // A value for a value generic parameter: `4`, `-1`, `true`.
        ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Bool(_) => true,
        ExprKind::Unary { op: UnaryOp::Neg, expr } => matches!(expr.kind, ExprKind::Int(_) | ExprKind::UInt(_)),
        // `T`, `mod.T`, `T[U]` and `(T, U)`.
        ExprKind::Index { base, index } => is_path(base) && reads_as_type(index),
        ExprKind::TupleLit(elems) => elems.iter().all(reads_as_type),
        _ => is_path(e),
    }
}

/// True if a `!` written after `ty` would be taken into it: a function type's return type
/// runs on as far as it can.
fn ends_in_return_type(ty: &TypeExpr) -> bool {
    match &ty.kind {
        TypeExprKind::Fn { ret, .. } => ret.is_some(),
        TypeExprKind::Ptr(inner) | TypeExprKind::Row(inner) | TypeExprKind::Optional(inner) | TypeExprKind::Slice(inner) => ends_in_return_type(inner),
        TypeExprKind::Array { elem, .. } => ends_in_return_type(elem),
        _ => false,
    }
}

/// A tuple field, `.0`. After a number or another such field its dot and digits would be
/// read as part of a decimal number.
fn is_tuple_index(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_digit())
}

impl Formatter {
    /// The line a source position is on, counting from zero.
    fn line_of(&self, pos: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= pos).saturating_sub(1)
    }

    /// A comment as it is written out. The output's lines end in `\n` whatever the source's
    /// end in, and that holds inside a block comment too.
    fn comment_text(c: &Comment) -> String {
        c.text.trim_end().replace("\r\n", "\n")
    }

    /// Write the comments that come before `pos` in the source, each on a line of its own
    /// at the current indent. Called at the start of an output line.
    fn comments_before(&mut self, pos: usize) {
        while let Some(c) = self.comments.get(self.next_comment) {
            if c.start >= pos {
                break;
            }
            let text = Self::comment_text(c);
            self.next_comment += 1;
            self.push_indent();
            self.out.push_str(&text);
            self.out.push('\n');
        }
    }

    /// The same for comments between declarations, where a blank line after a comment
    /// separates it from what follows and is kept.
    fn item_comments(&mut self, pos: usize) {
        while let Some(c) = self.comments.get(self.next_comment) {
            if c.start >= pos {
                break;
            }
            let (text, end) = (Self::comment_text(c), c.end);
            self.next_comment += 1;
            self.push_indent();
            self.out.push_str(&text);
            self.out.push('\n');
            let next_start = match self.comments.get(self.next_comment) {
                Some(n) if n.start < pos => n.start,
                _ => pos,
            };
            if pos != usize::MAX && self.line_of(next_start) > self.line_of(end.saturating_sub(1)) + 1 {
                self.out.push('\n');
            }
        }
    }

    /// If the next comment sits on the same source line as the end of what was just
    /// written, keep it on this output line. Called just before the line's newline.
    fn comment_after(&mut self, end: usize) {
        if let Some(c) = self.comments.get(self.next_comment) {
            let same_line = self.line_of(c.start) == self.line_of(end.saturating_sub(1));
            if c.start >= end && same_line && !c.text.contains('\n') {
                let text = Self::comment_text(c);
                self.next_comment += 1;
                self.out.push(' ');
                self.out.push_str(&text);
            }
        }
    }

    /// Print `e` where only an expression of rank `at_least` or tighter can stand bare. An
    /// operand that is itself an operator's expression keeps the parentheses the source gave
    /// it, needed or not: `(a as u64) | (b << 8)` and `a || (b && c)` say how they group.
    fn fmt_operand(&mut self, e: &Expr, at_least: u8) {
        let written = rank(e) < POSTFIX && self.parens.contains(&(e.span.start(), e.span.end()));
        if rank(e) < at_least || written {
            self.out.push('(');
            self.fmt_expr(e);
            self.out.push(')');
        } else {
            self.fmt_expr(e);
        }
    }

    /// Print `e` in parentheses.
    fn fmt_parens(&mut self, e: &Expr) {
        self.out.push('(');
        self.fmt_expr(e);
        self.out.push(')');
    }

    /// Print `e` where a `{` right after it opens a block. A struct literal there would be
    /// taken for the block, so the whole expression goes in parentheses.
    fn fmt_cond(&mut self, e: &Expr) {
        if exposes_struct_lit(e) {
            self.fmt_parens(e);
        } else {
            self.fmt_expr(e);
        }
    }

    /// Print `e` at the start of a statement, where `if` and `match` begin the statement of
    /// that name: the expression forms keep their parentheses there.
    fn fmt_stmt_start(&mut self, e: &Expr) {
        if matches!(e.kind, ExprKind::IfExpr { .. } | ExprKind::MatchExpr { .. }) {
            self.fmt_parens(e);
        } else {
            self.fmt_expr(e);
        }
    }

    /// Print the body of a `match` statement's arm. A lone statement goes straight after
    /// the `=>`, unless it would not read back as written: a block there would be taken for
    /// the arm's own braces, and a comment inside those braces needs them to stay in.
    fn fmt_arm_body(&mut self, arm: &MatchArm) {
        if let [only] = arm.body.stmts.as_slice() {
            let pending = self.comments.get(self.next_comment..).unwrap_or_default();
            let commented = pending
                .iter()
                .take_while(|c| c.start < arm.span.end())
                .any(|c| c.start < only.span.start() || c.start >= only.span.end());
            if !commented && !matches!(only.kind, StmtKind::Block(_)) {
                self.fmt_stmt(only);
                return;
            }
        }
        self.fmt_block(&arm.body);
    }

    /// Print a type where only a single type can stand: after `*`, `[]` or `[n]`, and on
    /// the error side of `!`. A `T ! E` there goes in parentheses.
    fn fmt_type_atom(&mut self, ty: &TypeExpr) {
        if matches!(ty.kind, TypeExprKind::ErrorUnion { .. }) {
            self.out.push('(');
            self.fmt_type(ty);
            self.out.push(')');
        } else {
            self.fmt_type(ty);
        }
    }

    /// `var name: T` of imported data.
    fn fmt_extern_var(&mut self, name: &str, ty: &TypeExpr) {
        self.out.push_str("var ");
        self.out.push_str(name);
        self.out.push_str(": ");
        self.fmt_type(ty);
    }

    /// `fn name(params, ...) -> ret` of a foreign declaration.
    fn fmt_extern_signature(&mut self, item: &Item, name: &str, params: &[Param], variadic: bool, ret: Option<&TypeExpr>) {
        self.out.push_str(&format!("fn {name}("));
        let end = ret.map_or(item.span.end(), |r| r.span.start());
        self.fmt_params((item.span.start(), end), None, params, variadic.then_some("..."));
        self.out.push(')');
        if let Some(r) = ret {
            self.out.push_str(" -> ");
            self.fmt_type(r);
        }
    }

    fn push_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn fmt_module(&mut self, m: &ModuleAst) {
        let mut groups = m.snodes.iter().peekable();
        let mut externs = m.extern_blocks.iter().peekable();
        let mut i = 0;
        let mut previous: Option<&ItemKind> = None;
        while i < m.items.len() || groups.peek().is_some() || externs.peek().is_some() {
            if let Some(block) = externs.next_if(|b| b.members.start == i) {
                if !self.out.is_empty() {
                    self.out.push('\n');
                }
                self.item_comments(block.span.start());
                self.out.push_str("extern ");
                push_string_literal(&mut self.out, &block.dll);
                if !block.conv.name().is_empty() {
                    self.out.push(' ');
                    self.out.push_str(block.conv.name());
                }
                self.out.push_str(" {\n");
                self.indent += 1;
                for member in &m.items[block.members.clone()] {
                    self.comments_before(member.span.start());
                    self.push_indent();
                    if member.vis == Visibility::Up {
                        self.out.push_str("up ");
                    }
                    match &member.kind {
                        ItemKind::ExternFn { name, params, variadic, ret, .. } => {
                            self.fmt_extern_signature(member, name, params, *variadic, ret.as_ref());
                        }
                        ItemKind::ExternVar { name, ty, .. } => self.fmt_extern_var(name, ty),
                        _ => {}
                    }
                    self.comment_after(member.span.end());
                    self.out.push('\n');
                }
                self.comments_before(block.span.end());
                self.indent -= 1;
                self.out.push_str("}\n");
                i = block.members.end;
                previous = None;
                continue;
            }
            if let Some(group) = groups.next_if(|g| g.members.start == i) {
                if !self.out.is_empty() {
                    self.out.push('\n');
                }
                self.item_comments(group.span.start());
                self.out.push_str(&format!("snode {} {{\n", group.name));
                self.indent += 1;
                for (index, member) in m.items[group.members.clone()].iter().enumerate() {
                    if index > 0 {
                        self.out.push('\n');
                    }
                    self.comments_before(member.span.start());
                    self.push_indent();
                    self.fmt_item(member);
                    self.comment_after(member.span.end());
                    self.out.push('\n');
                }
                self.comments_before(group.span.end());
                self.indent -= 1;
                self.out.push_str("}\n");
                i = group.members.end;
                previous = None;
                continue;
            }
            let item = &m.items[i];
            let has_comments =
                self.comments.get(self.next_comment).is_some_and(|c| c.start < item.span.start());
            let compact = !has_comments
                && matches!((previous, &item.kind),
                    (Some(ItemKind::Use { .. }), ItemKind::Use { .. }) |
                    (Some(ItemKind::ExternFn { .. } | ItemKind::ExternVar { .. }),
                     ItemKind::ExternFn { .. } | ItemKind::ExternVar { .. }));
            if !self.out.is_empty() && !compact {
                self.out.push('\n');
            }
            self.item_comments(item.span.start());
            self.fmt_item(item);
            self.comment_after(item.span.end());
            self.out.push('\n');
            previous = Some(&item.kind);
            i += 1;
        }
        // Comments after the last declaration.
        if self.next_comment < self.comments.len() {
            if !self.out.is_empty() {
                self.out.push('\n');
            }
            self.item_comments(usize::MAX);
        }
    }

    fn fmt_item(&mut self, item: &Item) {
        if item.test_only {
            self.out.push_str("test ");
        }
        if item.vis == Visibility::Up {
            self.out.push_str("up ");
        }
        match &item.kind {
            ItemKind::Use { path, alias } => {
                self.out.push_str("use ");
                self.out.push_str(&path.join("."));
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.out.push_str(a);
                }
            }
            ItemKind::ExternFn {
                dll,
                name,
                params,
                variadic,
                ret,
                conv,
            } => {
                self.out.push_str("extern ");
                push_string_literal(&mut self.out, dll);
                self.out.push(' ');
                if !conv.name().is_empty() {
                    self.out.push_str(conv.name());
                    self.out.push(' ');
                }
                self.fmt_extern_signature(item, name, params, *variadic, ret.as_ref());
            }
            ItemKind::ExternVar { dll, name, ty } => {
                self.out.push_str("extern ");
                push_string_literal(&mut self.out, dll);
                self.out.push(' ');
                self.fmt_extern_var(name, ty);
            }
            ItemKind::TypeDef {
                name,
                type_params,
                body,
            } => {
                self.out.push_str("type ");
                self.out.push_str(name);
                if !type_params.is_empty() {
                    self.out.push('[');
                    for (idx, tp) in type_params.iter().enumerate() {
                        if idx > 0 {
                            self.out.push_str(", ");
                        }
                        self.out.push_str(&tp.name);
                        if !tp.bounds.is_empty() {
                            self.out.push_str(": ");
                            for (bi, b) in tp.bounds.iter().enumerate() {
                                if bi > 0 {
                                    self.out.push_str(" + ");
                                }
                                self.fmt_type(b);
                            }
                        }
                    }
                    self.out.push(']');
                }
                if let TypeDefBody::Union(_, Some(tag)) = body {
                    self.out.push_str(": ");
                    self.fmt_type(tag);
                }
                // A union's variants start on the next line, so nothing follows the `=`.
                self.out.push_str(if matches!(body, TypeDefBody::Union(..)) { " =" } else { " = " });
                match body {
                    TypeDefBody::Alias(t) => self.fmt_type(t),
                    TypeDefBody::Distinct(t) => {
                        self.out.push_str("distinct ");
                        self.fmt_type(t);
                    }
                    TypeDefBody::Interface(methods) => {
                        self.out.push_str("interface {\n");
                        self.indent += 1;
                        for m in methods {
                            self.comments_before(m.span.start());
                            self.push_indent();
                            self.out.push_str("fn ");
                            self.out.push_str(&m.name);
                            self.out.push('(');
                            let end = m.ret.as_ref().map_or(m.span.end(), |r| r.span.start());
                            // Where its `self` is, which the syntax tree does not say.
                            let first = m.params.first().map_or(end, |p| p.span.start());
                            let own = self.src.get(m.span.start()..first).and_then(|text| text.rfind("self")).map_or(first, |at| m.span.start() + at);
                            self.fmt_params((m.span.start(), end), m.names_self.then_some(own), &m.params, None);
                            self.out.push(')');
                            if let Some(rt) = &m.ret {
                                self.out.push_str(" -> ");
                                self.fmt_type(rt);
                            }
                            // Comments stay where they were, as in a struct's body.
                            self.comment_after(m.span.end());
                            self.out.push('\n');
                        }
                        self.comments_before(item.span.end());
                        self.indent -= 1;
                        self.out.push('}');
                    }
                    TypeDefBody::Struct { layout, fields } => {
                        self.out.push_str(&layout.prefix());
                        self.out.push_str("{\n");
                        self.indent += 1;
                        for fd in fields {
                            self.comments_before(fd.span.start());
                            self.push_indent();
                            self.out.push_str(&fd.name);
                            self.out.push_str(": ");
                            self.fmt_type(&fd.ty);
                            if let Some(bits) = fd.bits {
                                self.out.push_str(&format!(":{bits}"));
                            }
                            if let Some(def) = &fd.default {
                                self.out.push_str(" = ");
                                self.fmt_expr(def);
                            }
                            self.out.push(',');
                            self.comment_after(fd.span.end());
                            self.out.push('\n');
                        }
                        self.comments_before(item.span.end());
                        self.indent -= 1;
                        self.out.push('}');
                    }
                    TypeDefBody::Union(vars, _) => {
                        self.out.push('\n');
                        self.indent += 1;
                        for (idx, v) in vars.iter().enumerate() {
                            if idx > 0 {
                                self.out.push('\n');
                            }
                            self.comments_before(v.span.start());
                            self.push_indent();
                            self.out.push_str("| ");
                            self.out.push_str(&v.name);
                            if !v.payload.is_empty() {
                                self.out.push('(');
                                self.fmt_types(&v.payload, (v.span.start(), v.span.end()));
                                self.out.push(')');
                            }
                            // As it is written, so that `0x10` stays `0x10`.
                            if let Some(given) = v.given_span.and_then(|at| self.src.get(at.start()..at.end())) {
                                self.out.push_str(" = ");
                                self.out.push_str(given.trim());
                            }
                            self.comment_after(v.span.end());
                        }
                        self.indent -= 1;
                    }
                }
            }
            ItemKind::Global {
                mutable,
                thread_local,
                name,
                ty,
                init,
            } => {
                if *thread_local {
                    self.out.push_str("threadlocal ");
                }
                self.out.push_str(if *mutable { "var " } else { "let " });
                self.out.push_str(name);
                if let Some(t) = ty {
                    self.out.push_str(": ");
                    self.fmt_type(t);
                }
                self.out.push_str(" = ");
                self.fmt_expr(init);
            }
            ItemKind::FnDef {
                name,
                type_params,
                params,
                ret,
                body,
                conv,
            } => {
                self.out.push_str(conv.prefix());
                self.out.push_str("fn ");
                self.out.push_str(name);
                if !type_params.is_empty() {
                    self.out.push('[');
                    for (idx, tp) in type_params.iter().enumerate() {
                        if idx > 0 {
                            self.out.push_str(", ");
                        }
                        self.out.push_str(&tp.name);
                        if !tp.bounds.is_empty() {
                            self.out.push_str(": ");
                            for (bi, b) in tp.bounds.iter().enumerate() {
                                if bi > 0 {
                                    self.out.push_str(" + ");
                                }
                                self.fmt_type(b);
                            }
                        }
                    }
                    self.out.push(']');
                }
                self.out.push('(');
                self.fmt_params((item.span.start(), ret.as_ref().map_or(body.span.start(), |r| r.span.start())), None, params, None);
                self.out.push(')');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.fmt_type(r);
                }
                self.out.push(' ');
                self.fmt_block(body);
            }
            ItemKind::Assert { cond } => {
                self.out.push_str("assert(");
                self.fmt_expr(cond);
                self.out.push(')');
            }
            ItemKind::TestDef { name, expects, bench, body } => {
                self.out.push_str(if *bench { "bench " } else { "test " });
                push_string_literal(&mut self.out, name);
                if let Some(text) = expects {
                    self.out.push_str(" expects panic(");
                    push_string_literal(&mut self.out, text);
                    self.out.push(')');
                }
                self.out.push(' ');
                self.fmt_block(body);
            }
        }
    }

    /// A function's parameters, between its parentheses; `span` is from where the function
    /// begins in the source to where the list is known to be over (the result type, the body),
    /// `own` where an interface's method has its `self`, and `tail` a foreign function's `...`.
    fn fmt_params(&mut self, span: (usize, usize), own: Option<usize>, params: &[Param], tail: Option<&'static str>) {
        let list = List { span, pad: false, fill: false, tail };
        // The parameter an item of the list is: none for `self`, the first where there is one.
        let param = |i: usize| if own.is_some() { i.checked_sub(1).map(|i| &params[i]) } else { Some(&params[i]) };
        let bounds = |i: usize| match param(i) {
            Some(p) => (p.span.start(), p.span.end(), false),
            None => own.map_or((0, 0, false), |at| (at, at + "self".len(), false)),
        };
        self.fmt_list(params.len() + own.is_some() as usize, list, &bounds, &|f, i| match param(i) {
            Some(p) => {
                f.out.push_str(&p.name);
                f.out.push_str(": ");
                f.fmt_type(&p.ty);
            }
            None => f.out.push_str("self"),
        });
    }

    /// The types in a tuple's, a function type's or a variant's parentheses, as `fmt_plain_list`.
    fn fmt_types(&mut self, types: &[TypeExpr], span: (usize, usize)) -> bool {
        self.fmt_plain_list(types.len(), span, &|i| (types[i].span.start(), types[i].span.end(), false), &|f, i| f.fmt_type(&types[i]))
    }

    /// Write the items of a list that stays on one line whatever its length, but for a comment
    /// among them, which keeps its place there as in any list. An item that `bounds` says is an
    /// expression places those inside it itself. True if the items went one to a line.
    fn fmt_plain_list(&mut self, n: usize, span: (usize, usize), bounds: &dyn Fn(usize) -> (usize, usize, bool), each: &dyn Fn(&mut Self, usize)) -> bool {
        let mut inside = self.comments[self.next_comment..].iter().map(|c| c.start).skip_while(|&at| at < span.0).take_while(|&at| at < span.1);
        let own = |at: usize| (0..n).map(bounds).any(|(start, end, expression)| expression && (start..end).contains(&at));
        if n > 0 && self.flat == 0 && inside.any(|at| !own(at)) {
            self.fmt_list(n, List { span, pad: false, fill: false, tail: None }, bounds, each);
            return true;
        }
        for i in 0..n {
            if i > 0 {
                self.out.push_str(", ");
            }
            each(self, i);
        }
        false
    }

    /// Whether a comment not yet written sits in the source between `start` and `end`.
    fn comment_inside(&self, start: usize, end: usize) -> bool {
        self.comments[self.next_comment..].iter().find(|c| c.start >= start).is_some_and(|c| c.start < end)
    }

    /// How many characters the output's last line has so far.
    fn line_len(&self) -> usize {
        let start = self.out.rfind('\n').map_or(0, |i| i + 1);
        self.out[start..].chars().count()
    }

    /// Write the `n` items of a list, between brackets its caller writes: `each` writes one,
    /// and `bounds` gives where it starts and ends in the source and whether it is itself
    /// a list in brackets. On one line with `, ` between them when that fits in
    /// `MAX_WIDTH`; otherwise one to a line, a level in, each with a comma and with the
    /// comments the source has among them, and the closing bracket on a line of its own.
    fn fmt_list(&mut self, n: usize, list: List, bounds: &dyn Fn(usize) -> (usize, usize, bool), each: &dyn Fn(&mut Self, usize)) {
        if n == 0 {
            if let Some(tail) = list.tail {
                self.out.push_str(tail);
            }
            return;
        }
        let one_line = |f: &mut Self| {
            if list.pad {
                f.out.push(' ');
            }
            for i in 0..n {
                if i > 0 {
                    f.out.push_str(", ");
                }
                each(f, i);
            }
            if let Some(tail) = list.tail {
                f.out.push_str(", ");
                f.out.push_str(tail);
            }
            if list.pad {
                f.out.push(' ');
            }
        };
        let mut commented = self.comment_inside(list.span.0, list.span.1);
        // Inside a list being tried on one line, and for a formatter with no source to
        // measure against (a lone type), there is one way to write it.
        if self.flat > 0 || self.src.is_empty() {
            return one_line(self);
        }
        // One bracketed value alone: it breaks inside its own brackets if it must, and a
        // comment inside those is its to place.
        if n == 1 && list.tail.is_none() {
            let (start, end, bracketed) = bounds(0);
            if bracketed && !self.comment_inside(list.span.0, start) && !self.comment_inside(end, list.span.1) {
                return one_line(self);
            }
        }
        if !commented {
            let (mark, comment) = (self.out.len(), self.next_comment);
            self.flat += 1;
            one_line(self);
            self.flat -= 1;
            // A block among the items (a `match`, a `catch`) has lines of its own: the
            // line the list opens on is the one that has to fit, with its closing bracket.
            let line_start = self.out[..mark].rfind('\n').map_or(0, |i| i + 1);
            let (first_end, closes) = match self.out[mark..].find('\n') {
                Some(i) => (mark + i, 0),
                None => (self.out.len(), 1),
            };
            // A comment that stood outside the list may have been put in a block inside it: from now
            // on it is one inside, as it will be for whoever formats this again.
            commented = self.next_comment != comment;
            if !commented && self.out[line_start..first_end].chars().count() + closes <= MAX_WIDTH {
                return;
            }
            // A few short items at the end of a line that is long for another reason (a
            // chain of `&&`, a long string before them) stay on it: a line each would make
            // the text longer and the line hardly shorter.
            if !commented && closes == 1 && self.out[mark..].chars().count() <= SHORT_LIST {
                return;
            }
            self.out.truncate(mark);
            self.next_comment = comment;
        }
        self.indent += 1;
        self.out.push('\n');
        if list.fill && !commented {
            self.push_indent();
            for i in 0..n {
                let at = self.out.len();
                self.flat += 1;
                each(self, i);
                self.flat -= 1;
                let item = self.out.split_off(at);
                if i > 0 {
                    // The item, the comma before it and the one after.
                    if self.line_len() + 2 + item.chars().count() + 1 > MAX_WIDTH {
                        self.out.push_str(",\n");
                        self.push_indent();
                    } else {
                        self.out.push_str(", ");
                    }
                }
                self.out.push_str(&item);
            }
            self.out.push_str(",\n");
        } else {
            for i in 0..n {
                let (start, end, _) = bounds(i);
                self.comments_before(start);
                self.push_indent();
                each(self, i);
                self.out.push(',');
                // A comment on the item's line and before the next item is the item's; one
                // past the list is the statement's.
                let next = if i + 1 < n { bounds(i + 1).0 } else { list.span.1 };
                if self.comment_inside(end, next) {
                    self.comment_after(end);
                }
                self.out.push('\n');
            }
            if let Some(tail) = list.tail {
                self.push_indent();
                self.out.push_str(tail);
                self.out.push('\n');
            }
            self.comments_before(list.span.1);
        }
        self.indent -= 1;
        self.push_indent();
    }

    fn fmt_type(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeExprKind::Value(e) => self.fmt_expr(e),
            TypeExprKind::Named { module, name, args } => {
                if let Some(m) = module {
                    self.out.push_str(m);
                    self.out.push('.');
                }
                self.out.push_str(name);
                if !args.is_empty() {
                    self.out.push('[');
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.fmt_type(a);
                    }
                    self.out.push(']');
                }
            }
            TypeExprKind::Ptr(inner) => {
                self.out.push('*');
                self.fmt_type_atom(inner);
            }
            TypeExprKind::Row(inner) => {
                self.out.push('^');
                self.fmt_type_atom(inner);
            }
            TypeExprKind::Optional(inner) => {
                self.out.push('?');
                self.fmt_type_atom(inner);
            }
            TypeExprKind::Slice(inner) => {
                self.out.push_str("[]");
                self.fmt_type_atom(inner);
            }
            TypeExprKind::Array { len, elem } => {
                match len {
                    ArrayLen::Lit(n) => {
                        let len = self.array_len_as_written(ty).unwrap_or_else(|| n.to_string());
                        self.out.push_str(&format!("[{len}]"));
                    }
                    // A length is read as a condition is: a `{` after it is not its own.
                    ArrayLen::Expr(e) => {
                        self.out.push('[');
                        self.fmt_cond(e);
                        self.out.push(']');
                    }
                }
                self.fmt_type_atom(elem);
            }
            TypeExprKind::ErrorUnion { ok, err } => {
                // `!` joins two single types and does not chain, and a function type on
                // its left would take the `!` for its own return type.
                if matches!(ok.kind, TypeExprKind::ErrorUnion { .. }) || ends_in_return_type(ok) {
                    self.out.push('(');
                    self.fmt_type(ok);
                    self.out.push(')');
                } else {
                    self.fmt_type(ok);
                }
                self.out.push_str(" ! ");
                self.fmt_type_atom(err);
            }
            TypeExprKind::Fn { params, ret, conv, variadic } => {
                self.out.push_str(conv.prefix());
                self.out.push_str("fn(");
                if *variadic {
                    for p in params {
                        self.fmt_type(p);
                        self.out.push_str(", ");
                    }
                    self.out.push_str("...");
                } else {
                    self.fmt_types(params, (ty.span.start(), ret.as_ref().map_or(ty.span.end(), |r| r.span.start())));
                }
                self.out.push(')');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.fmt_type(r);
                }
            }
            TypeExprKind::Tuple(elems) => {
                self.out.push('(');
                let broken = self.fmt_types(elems, (ty.span.start(), ty.span.end()));
                // Without its comma a one-element tuple is the element in parentheses.
                if elems.len() == 1 && !broken {
                    self.out.push(',');
                }
                self.out.push(')');
            }
        }
    }

    /// The statement of a branch that only leaves, if no comment stands beside it in its braces.
    fn lone_leaving<'e>(&self, e: &'e Expr) -> Option<&'e Stmt> {
        let only = only_leaves(e)?;
        let pending = self.comments.get(self.next_comment..).unwrap_or_default();
        let mut inside = pending.iter().skip_while(|c| c.start < e.span.start()).take_while(|c| c.start < e.span.end());
        (!inside.any(|c| c.start < only.span.start() || c.start >= only.span.end())).then_some(only)
    }

    /// Print a branch of an `if` expression: a block as written, a lone value between braces,
    /// on lines of its own when the other branch is a block (`blocks`), else on one line.
    fn fmt_branch(&mut self, e: &Expr, blocks: bool) {
        let leaves = self.lone_leaving(e);
        if let Some(leaves) = leaves.filter(|_| !blocks) {
            self.out.push_str("{ ");
            self.fmt_stmt(leaves);
            self.out.push_str(" }");
        } else if matches!(e.kind, ExprKind::Block { .. }) {
            self.fmt_expr(e);
        } else if blocks {
            self.out.push_str("{\n");
            self.indent += 1;
            self.comments_before(e.span.start());
            self.push_indent();
            self.fmt_expr(e);
            self.comment_after(e.span.end());
            self.out.push('\n');
            self.indent -= 1;
            self.push_indent();
            self.out.push('}');
        } else {
            self.out.push_str("{ ");
            self.fmt_expr(e);
            self.out.push_str(" }");
        }
    }

    /// Before the statement starting at `pos`: one blank line if the source left at least one
    /// after the statement ending at `prev_end`, then the comments in between, each followed
    /// by a blank line if one followed it in the source.
    fn stmt_gap(&mut self, prev_end: Option<usize>, pos: usize) {
        if let Some(end) = prev_end {
            let next = match self.comments.get(self.next_comment) {
                Some(c) if c.start < pos => c.start,
                _ => pos,
            };
            if self.line_of(next) > self.line_of(end.saturating_sub(1)) + 1 {
                self.out.push('\n');
            }
        }
        self.item_comments(pos);
    }

    fn fmt_block(&mut self, b: &Block) {
        // Its statements start lines of their own, whatever list the block is inside.
        let flat = std::mem::take(&mut self.flat);
        self.fmt_block_lines(b);
        self.flat = flat;
    }

    fn fmt_block_lines(&mut self, b: &Block) {
        self.out.push_str("{\n");
        self.indent += 1;
        let mut prev_end = None;
        for st in &b.stmts {
            self.stmt_gap(prev_end, st.span.start());
            self.push_indent();
            self.fmt_stmt(st);
            self.comment_after(st.span.end());
            self.out.push('\n');
            prev_end = Some(st.span.end());
        }
        // Comments before the closing brace.
        self.comments_before(b.span.end().saturating_sub(1));
        self.indent -= 1;
        self.push_indent();
        self.out.push('}');
    }

    fn fmt_stmt(&mut self, st: &Stmt) {
        match &st.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                init,
            } => {
                self.out.push_str(if *mutable { "var " } else { "let " });
                self.out.push_str(name);
                if let Some(t) = ty {
                    self.out.push_str(": ");
                    self.fmt_type(t);
                }
                self.out.push_str(" = ");
                self.fmt_expr(init);
            }
            StmtKind::LetPattern { mutable, pattern, init } => {
                self.out.push_str(if *mutable { "var " } else { "let " });
                self.fmt_pattern(pattern);
                self.out.push_str(" = ");
                self.fmt_expr(init);
            }
            StmtKind::Assign { target, op, value } => {
                self.fmt_stmt_start(target);
                let sym = match op {
                    AssignOp::Assign => " = ",
                    AssignOp::AddAssign => " += ",
                    AssignOp::SubAssign => " -= ",
                    AssignOp::MulAssign => " *= ",
                    AssignOp::AddWrapAssign => " +%= ",
                    AssignOp::SubWrapAssign => " -%= ",
                    AssignOp::MulWrapAssign => " *%= ",
                    AssignOp::DivAssign => " /= ",
                    AssignOp::ModAssign => " %= ",
                    AssignOp::BitAndAssign => " &= ",
                    AssignOp::BitOrAssign => " |= ",
                    AssignOp::BitXorAssign => " ^= ",
                    AssignOp::ShlAssign => " <<= ",
                    AssignOp::ShrAssign => " >>= ",
                };
                self.out.push_str(sym);
                self.fmt_expr(value);
            }
            StmtKind::Expr(e) => self.fmt_stmt_start(e),
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.out.push_str("if ");
                self.fmt_cond(cond);
                self.out.push(' ');
                self.fmt_block(then_block);
                if let Some(eb) = else_branch {
                    self.out.push_str(" else ");
                    match eb.as_ref() {
                        ElseBranch::Block(b) => self.fmt_block(b),
                        ElseBranch::ElseIf(elif) => self.fmt_stmt(elif),
                    }
                }
            }
            StmtKind::Loop { label, kind, body } => {
                if let Some(lbl) = label {
                    self.out.push('\'');
                    self.out.push_str(lbl);
                    self.out.push_str(": ");
                }
                self.out.push_str("loop ");
                match &**kind {
                    LoopKind::Infinite => {}
                    LoopKind::While(c) => {
                        self.fmt_cond(c);
                        self.out.push(' ');
                    }
                    LoopKind::Range { var, start, end, through } => {
                        self.out.push_str(var);
                        self.out.push_str(" in ");
                        self.fmt_cond(start);
                        self.out.push_str(if *through { "..=" } else { ".." });
                        self.fmt_cond(end);
                        self.out.push(' ');
                    }
                    LoopKind::Each {
                        index_var,
                        var,
                        view,
                        tried,
                        iterable,
                    } => {
                        if *tried {
                            self.out.push_str("try ");
                        }
                        if let Some(iv) = index_var {
                            self.out.push_str(iv);
                            self.out.push_str(", ");
                        }
                        if *view {
                            self.out.push('&');
                        }
                        self.out.push_str(var);
                        self.out.push_str(" in ");
                        self.fmt_cond(iterable);
                        self.out.push(' ');
                    }
                }
                self.fmt_block(body);
            }
            StmtKind::Match { scrutinee, arms } => {
                self.out.push_str("match ");
                self.fmt_cond(scrutinee);
                self.out.push_str(" {\n");
                self.indent += 1;
                for arm in arms {
                    self.comments_before(arm.span.start());
                    self.push_indent();
                    self.fmt_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.out.push_str(" if ");
                        self.fmt_cond(g);
                    }
                    self.out.push_str(" => ");
                    self.fmt_arm_body(arm);
                    self.comment_after(arm.span.end());
                    self.out.push('\n');
                }
                self.comments_before(st.span.end().saturating_sub(1));
                self.indent -= 1;
                self.push_indent();
                self.out.push('}');
            }
            StmtKind::Defer(inner) => {
                self.out.push_str("defer ");
                self.fmt_stmt(inner);
            }
            StmtKind::ErrDefer(inner) => {
                self.out.push_str("errdefer ");
                self.fmt_stmt(inner);
            }
            StmtKind::Return(opt) => {
                self.out.push_str("return");
                if let Some(e) = opt {
                    self.out.push(' ');
                    self.fmt_expr(e);
                }
            }
            StmtKind::Break(lbl) => {
                self.out.push_str("break");
                if let Some(l) = lbl {
                    self.out.push_str(" '");
                    self.out.push_str(l);
                }
            }
            StmtKind::Continue(lbl) => {
                self.out.push_str("continue");
                if let Some(l) = lbl {
                    self.out.push_str(" '");
                    self.out.push_str(l);
                }
            }
            StmtKind::Block(b) => self.fmt_block(b),
            StmtKind::Assert { cond, message, .. } => {
                self.out.push_str("assert(");
                self.fmt_expr(cond);
                for part in message {
                    self.out.push_str(", ");
                    self.fmt_expr(part);
                }
                self.out.push(')');
            }
            StmtKind::Panic { msg: Some(m) } => {
                self.out.push_str("panic(");
                self.fmt_expr(m);
                self.out.push(')');
            }
            StmtKind::Panic { msg: None } => self.out.push_str("unreachable()"),
        }
    }

    fn fmt_pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Wildcard => self.out.push('_'),
            Pattern::Null => self.out.push_str("null"),
            Pattern::Int(v, span) => self.fmt_pattern_value(*v, *span),
            Pattern::Range { start, end, start_span, end_span } => {
                self.fmt_pattern_value(*start, *start_span);
                self.out.push_str("..=");
                self.fmt_pattern_value(*end, *end_span);
            }
            Pattern::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Pattern::Named { path, args, .. } => {
                self.out.push_str(&path.join("."));
                if !args.is_empty() {
                    self.fmt_patterns('(', args, ')');
                }
            }
            Pattern::Equal(name, _) => {
                self.out.push('`');
                self.out.push_str(name);
                self.out.push('`');
            }
            Pattern::View(name, _) => {
                self.out.push('&');
                self.out.push_str(name);
            }
            Pattern::Text(text, span) => self.fmt_pattern_text(text, *span),
            Pattern::TextAnd { text, text_span, ends, rest } => {
                if *ends {
                    self.fmt_rest(rest);
                    self.out.push(' ');
                }
                self.fmt_pattern_text(text, *text_span);
                if !*ends {
                    self.out.push(' ');
                    self.fmt_rest(rest);
                }
            }
            Pattern::Ok(None, _) => self.out.push_str("ok()"),
            Pattern::Ok(Some(p), _) => {
                self.out.push_str("ok");
                self.fmt_patterns('(', std::slice::from_ref(p), ')');
            }
            Pattern::Err(p, _) => {
                self.out.push_str("err");
                self.fmt_patterns('(', std::slice::from_ref(p), ')');
            }
            Pattern::Tuple(all, _) => self.fmt_patterns('(', all, ')'),
            Pattern::Record { ty, fields, open } => {
                self.fmt_type(ty);
                self.out.push_str(" {");
                for (i, f) in fields.iter().enumerate() {
                    self.out.push_str(if i > 0 { ", " } else { " " });
                    if !f.short && !matches!(&f.pattern, Pattern::Named { path, args, .. } if args.is_empty() && *path == [f.name.as_str()]) {
                        self.out.push_str(&f.name);
                        self.out.push_str(": ");
                    }
                    self.fmt_pattern(&f.pattern);
                }
                if *open {
                    self.out.push_str(if fields.is_empty() { " .." } else { ", .." });
                }
                self.out.push_str(if fields.is_empty() && !*open { "}" } else { " }" });
            }
            Pattern::List { front, rest, back, .. } => {
                self.out.push('[');
                let mut first = true;
                let mut comma = |s: &mut Self| {
                    if !std::mem::take(&mut first) {
                        s.out.push_str(", ");
                    }
                };
                for p in front {
                    comma(self);
                    self.fmt_pattern(p);
                }
                if let Some(rest) = rest {
                    comma(self);
                    self.fmt_rest(rest);
                }
                for p in back {
                    comma(self);
                    self.fmt_pattern(p);
                }
                self.out.push(']');
            }
            Pattern::Or(pats) => {
                for (i, sub) in pats.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(" | ");
                    }
                    self.fmt_pattern(sub);
                }
            }
        }
    }

    fn fmt_patterns(&mut self, open: char, all: &[impl std::borrow::Borrow<Pattern>], close: char) {
        self.out.push(open);
        for (i, p) in all.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.fmt_pattern(p.borrow());
        }
        self.out.push(close);
    }

    fn fmt_rest(&mut self, rest: &Rest) {
        let (mark, name) = match &rest.kind {
            RestKind::Skipped => ("..", ""),
            RestKind::Slice(name) => ("..", name.as_str()),
            RestKind::Row(name) => ("^", name.as_str()),
        };
        self.out.push_str(mark);
        self.out.push_str(name);
    }

    /// A text in a pattern, as one in an expression is written.
    fn fmt_pattern_text(&mut self, text: &str, span: Span) {
        self.fmt_expr(&Expr { kind: ExprKind::Str(text.to_string()), span });
    }

    /// A pattern's number or character as the source spells it: `'+'` stays a character and
    /// `0x80` stays hex. A character is written from its byte, as one in an expression is.
    fn fmt_pattern_value(&mut self, v: i128, span: Span) {
        let text: String = self.src.get(span.start()..span.end()).unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
        if text.starts_with('\'')
            && let Ok(byte) = u8::try_from(v)
        {
            push_char_literal(&mut self.out, byte);
            return;
        }
        let digits = text.strip_prefix('-').unwrap_or(&text);
        let number = digits.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) && digits.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if number {
            self.out.push_str(&text);
        } else {
            self.out.push_str(&v.to_string());
        }
    }

    /// A string as the source spells it, so that `"\xCC\x81"` stays two escapes and does not
    /// become a character that cannot be seen. A control code written raw becomes its escape.
    /// A raw string is kept whole.
    fn string_as_written(&self, e: &Expr) -> Option<String> {
        let text = self.src.get(e.span.start()..e.span.end())?;
        if text.starts_with('r') && text.ends_with(['"', '#']) && text[1..].starts_with(['"', '#']) {
            return Some(text.to_string());
        }
        if text.len() < 2 || !text.starts_with('"') || !text.ends_with('"') {
            return None;
        }
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\x{:02X}", c as u32)),
                other => out.push(other),
            }
        }
        Some(out)
    }

    /// A number as the source spells it (`0xFF`, `0b1010`, `1_000_000`, `1.5e-9`): its span is
    /// its own token, so the text reads back as the same value. Strings and characters are
    /// written from their bytes instead, so that a control code never stays in the source.
    fn number_as_written(&self, e: &Expr) -> Option<String> {
        let text = self.src.get(e.span.start()..e.span.end())?;
        let number = !text.is_empty()
            && text.as_bytes()[0].is_ascii_digit()
            && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'));
        number.then(|| text.to_string())
    }

    /// An array length written as a number (`[0x100]u8`) as the source spells it. The length
    /// keeps only its value, so the text is read between the type's brackets.
    fn array_len_as_written(&self, ty: &TypeExpr) -> Option<String> {
        let text = self.src.get(ty.span.start()..ty.span.end())?;
        let inner = text.strip_prefix('[')?.split(']').next()?.trim();
        let number = !inner.is_empty()
            && inner.as_bytes()[0].is_ascii_digit()
            && inner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        number.then(|| inner.to_string())
    }

    fn fmt_expr(&mut self, e: &Expr) {
        if matches!(e.kind, ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_))
            && let Some(text) = self.number_as_written(e)
        {
            self.out.push_str(&text);
            return;
        }
        match &e.kind {
            ExprKind::Int(v) => self.out.push_str(&v.to_string()),
            ExprKind::UInt(v) => self.out.push_str(&v.to_string()),
            // A literal too large for an `f64` is infinity, which has no spelling of its
            // own: it is written as such a literal again.
            ExprKind::Float(v) if v.wide == f64::INFINITY => self.out.push_str("1e999"),
            ExprKind::Float(v) => {
                let s = v.wide.to_string();
                self.out.push_str(&s);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    self.out.push_str(".0");
                }
            }
            ExprKind::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            ExprKind::Null => self.out.push_str("null"),
            ExprKind::Left => {}
            ExprKind::Ident(n) => self.out.push_str(n),
            ExprKind::Char(c) => push_char_literal(&mut self.out, *c),
            ExprKind::Str(s) => match self.string_as_written(e) {
                Some(text) => self.out.push_str(&text),
                None => push_string_literal(&mut self.out, s),
            },
            ExprKind::Unary { op, expr } => {
                let sym = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "~",
                };
                self.out.push_str(sym);
                self.fmt_operand(expr, PREFIX);
            }
            ExprKind::Binary { op, wrapping, left, right } => {
                // Operators of one rank group from the left, so the right operand has to
                // be tighter than this operator and the left one only as tight.
                self.fmt_operand(left, rank(e));
                let sym = match op {
                    BinaryOp::Add => " + ",
                    BinaryOp::Sub => " - ",
                    BinaryOp::Mul => " * ",
                    BinaryOp::Div => " / ",
                    BinaryOp::Mod => " % ",
                    BinaryOp::BitAnd => " & ",
                    BinaryOp::BitOr => " | ",
                    BinaryOp::BitXor => " ^ ",
                    BinaryOp::Shl => " << ",
                    BinaryOp::Shr => " >> ",
                    BinaryOp::Eq => " == ",
                    BinaryOp::Ne => " != ",
                    BinaryOp::Lt => " < ",
                    BinaryOp::Le => " <= ",
                    BinaryOp::Gt => " > ",
                    BinaryOp::Ge => " >= ",
                    BinaryOp::And => " && ",
                    BinaryOp::Or => " || ",
                    BinaryOp::Rotl64 | BinaryOp::Rotr64 | BinaryOp::Rotl32 | BinaryOp::Rotr32 => unreachable!("rotations have no syntax"),
                };
                let sym = match (wrapping, op) {
                    (true, BinaryOp::Add) => " +% ",
                    (true, BinaryOp::Sub) => " -% ",
                    (true, BinaryOp::Mul) => " *% ",
                    _ => sym,
                };
                self.out.push_str(sym);
                self.fmt_operand(right, rank(e) + 1);
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                // `a[i](x)` is a call of `a` with the type argument `i` when `i` could be
                // a type, so an index that is called keeps its parentheses then.
                let generic_call = type_args.is_empty()
                    && (matches!(&callee.kind, ExprKind::Index { index, .. } if reads_as_type(index))
                        || matches!(&callee.kind, ExprKind::Instantiate { .. }));
                // A name the parser reads as a built-in when a `(` follows it (`assert`,
                // `sizeof`, ...) is a call of the user's own function only in
                // parentheses, so those stay.
                let reserved_callee = matches!(&callee.kind, ExprKind::Ident(name) if crate::builtins::parser_reserves(name));
                if generic_call || reserved_callee {
                    self.fmt_parens(callee);
                } else if let ExprKind::Field { base, name } = &callee.kind
                    && matches!(&base.kind, ExprKind::Fixed(inner) if is_named_call(inner))
                {
                    // `$f().g()` could be meant either way, so it is refused as written.
                    self.fmt_parens(base);
                    self.out.push('.');
                    self.out.push_str(name);
                } else {
                    self.fmt_operand(callee, POSTFIX);
                }
                if !type_args.is_empty() {
                    self.out.push('[');
                    for (i, t) in type_args.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.fmt_type(t);
                    }
                    self.out.push(']');
                }
                self.out.push('(');
                let list = List { span: (callee.span.end(), e.span.end()), pad: false, fill: false, tail: None };
                self.fmt_list(args.len(), list, &|i| (args[i].span.start(), args[i].span.end(), is_bracketed(&args[i])), &|f, i| f.fmt_expr(&args[i]));
                self.out.push(')');
            }
            ExprKind::Field { base, name } => {
                // `t.0.1` is `t` and the number `0.1`, so `(t.0).1` keeps its parentheses.
                let decimal = is_tuple_index(name)
                    && match &base.kind {
                        ExprKind::Field { name: inner, .. } => is_tuple_index(inner),
                        ExprKind::Int(_) | ExprKind::UInt(_) => true,
                        _ => false,
                    };
                if decimal {
                    self.fmt_parens(base);
                } else {
                    self.fmt_operand(base, POSTFIX);
                }
                self.out.push('.');
                self.out.push_str(name);
            }
            ExprKind::Index { base, index } => {
                self.fmt_operand(base, POSTFIX);
                self.out.push('[');
                self.fmt_expr(index);
                self.out.push(']');
            }
            ExprKind::Instantiate { base, type_args } => {
                self.fmt_operand(base, POSTFIX);
                self.out.push('[');
                for (i, t) in type_args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.fmt_type(t);
                }
                self.out.push(']');
            }
            ExprKind::SliceExpr { base, start, end } => {
                self.fmt_operand(base, POSTFIX);
                self.out.push('[');
                if let Some(s) = start {
                    self.fmt_expr(s);
                }
                self.out.push_str("..");
                if let Some(en) = end {
                    self.fmt_expr(en);
                }
                self.out.push(']');
            }
            ExprKind::Deref(inner) => {
                self.fmt_operand(inner, POSTFIX);
                self.out.push_str(".*");
            }
            ExprKind::AddrOf(inner) => {
                self.out.push('&');
                // `&&x` is the operator `&&`, so the address of an address is `&(&x)`.
                if matches!(inner.kind, ExprKind::AddrOf(_)) {
                    self.fmt_parens(inner);
                } else {
                    self.fmt_operand(inner, PREFIX);
                }
            }
            ExprKind::RowAt(inner) => {
                self.out.push('^');
                self.fmt_operand(inner, PREFIX);
            }
            ExprKind::Fixed(inner) => {
                self.out.push('$');
                if is_named_call(inner) {
                    self.fmt_expr(inner);
                } else {
                    self.fmt_parens(inner);
                }
            }
            ExprKind::Cast { expr, ty } => {
                self.fmt_operand(expr, CAST);
                self.out.push_str(" as ");
                self.fmt_type(ty);
            }
            ExprKind::Builtin { op, ty, field, args } => {
                // Written as its table entry's name with its arguments: the type first for
                // one that takes a type, then the field name or the values.
                self.out.push_str(crate::builtins::def_of(*op).name);
                self.out.push('(');
                let mut first = true;
                if let Some(ty) = ty {
                    self.fmt_type(ty);
                    first = false;
                }
                if let Some(field) = field {
                    self.out.push_str(", ");
                    self.out.push_str(field);
                }
                for a in args {
                    if !first {
                        self.out.push_str(", ");
                    }
                    self.fmt_expr(a);
                    first = false;
                }
                self.out.push(')');
            }
            ExprKind::StructLit { ty, fields } => {
                self.fmt_type(ty);
                if fields.is_empty() {
                    self.out.push_str(" {}");
                } else {
                    self.out.push_str(" {");
                    let list = List { span: (e.span.start(), e.span.end()), pad: true, fill: false, tail: None };
                    self.fmt_list(fields.len(), list, &|i| (fields[i].1.span.start(), fields[i].1.span.end(), false), &|f, i| {
                        let (name, value) = &fields[i];
                        // One given a value of its own name is written once.
                        if !matches!(&value.kind, ExprKind::Ident(v) if v == name) {
                            f.out.push_str(name);
                            f.out.push_str(": ");
                        }
                        f.fmt_expr(value);
                    });
                    self.out.push('}');
                }
            }
            ExprKind::ArrayLit(elems) => {
                self.out.push('[');
                let list = List { span: (e.span.start(), e.span.end()), pad: false, fill: elems.iter().all(is_short_value), tail: None };
                self.fmt_list(elems.len(), list, &|i| (elems[i].span.start(), elems[i].span.end(), is_bracketed(&elems[i])), &|f, i| f.fmt_expr(&elems[i]));
                self.out.push(']');
            }
            ExprKind::ArrayRepeat { val, count } => {
                self.out.push('[');
                self.fmt_expr(val);
                self.out.push_str("; ");
                self.fmt_expr(count);
                self.out.push(']');
            }
            ExprKind::TupleLit(elems) => {
                self.out.push('(');
                let bounds = |i: usize| (elems[i].span.start(), elems[i].span.end(), true);
                let broken = self.fmt_plain_list(elems.len(), (e.span.start(), e.span.end()), &bounds, &|f, i| f.fmt_expr(&elems[i]));
                // Without its comma a one-element tuple is the element in parentheses.
                if elems.len() == 1 && !broken {
                    self.out.push(',');
                }
                self.out.push(')');
            }
            ExprKind::Ok(inner) => {
                self.out.push_str("ok(");
                if let Some(inner) = inner {
                    self.fmt_expr(inner);
                }
                self.out.push(')');
            }
            ExprKind::Err(inner) => {
                self.out.push_str("err(");
                self.fmt_expr(inner);
                self.out.push(')');
            }
            ExprKind::Try(inner) => {
                self.out.push_str("try ");
                self.fmt_operand(inner, PREFIX);
            }
            ExprKind::Catch {
                expr,
                err_binding,
                handler,
            } => {
                // What `catch` applies to is an operand like any other. One more `catch`
                // may stand there bare only if its handler is a block: a fallback written
                // without braces runs on and would take the second `catch` for itself.
                let chained = matches!(&expr.kind,
                    ExprKind::Catch { handler: inner, .. } if catch_fallback(inner).is_none() && catch_leaving(inner).is_none());
                if chained {
                    self.fmt_expr(expr);
                } else {
                    self.fmt_operand(expr, 1);
                }
                self.out.push_str(" catch ");
                if let Some(eb) = err_binding {
                    self.out.push('|');
                    self.out.push_str(eb);
                    self.out.push_str("| ");
                }
                match (catch_fallback(handler), catch_leaving(handler)) {
                    (Some(fallback), _) => self.fmt_expr(fallback),
                    (_, Some(leaves)) => self.fmt_stmt(leaves),
                    _ => self.fmt_block(handler),
                }
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                // Once one branch is a block, both are written as blocks. `else if` reads
                // back as the `if` expression it is.
                let blocks = [then_expr, else_expr].iter().any(|b| matches!(b.kind, ExprKind::Block { .. }) && self.lone_leaving(b).is_none());
                self.out.push_str("if ");
                self.fmt_cond(cond);
                self.out.push(' ');
                self.fmt_branch(then_expr, blocks);
                self.out.push_str(" else ");
                if matches!(else_expr.kind, ExprKind::IfExpr { .. }) {
                    self.fmt_expr(else_expr);
                } else {
                    self.fmt_branch(else_expr, blocks);
                }
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                self.out.push_str("match ");
                self.fmt_cond(scrutinee);
                self.out.push_str(" {\n");
                self.indent += 1;
                for arm in arms {
                    self.comments_before(arm.span.start());
                    self.push_indent();
                    self.fmt_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.out.push_str(" if ");
                        self.fmt_cond(g);
                    }
                    self.out.push_str(" => ");
                    match self.lone_leaving(&arm.value) {
                        Some(leaves) => self.fmt_stmt(leaves),
                        None => self.fmt_expr(&arm.value),
                    }
                    self.comment_after(arm.span.end());
                    self.out.push('\n');
                }
                self.comments_before(e.span.end().saturating_sub(1));
                self.indent -= 1;
                self.push_indent();
                self.out.push('}');
            }
            ExprKind::Block { stmts, value } => {
                self.out.push_str("{\n");
                self.indent += 1;
                let mut prev_end = None;
                for st in stmts {
                    self.stmt_gap(prev_end, st.span.start());
                    self.push_indent();
                    self.fmt_stmt(st);
                    self.comment_after(st.span.end());
                    self.out.push('\n');
                    prev_end = Some(st.span.end());
                }
                // The value is the last line. An `if` or `match` there reads back as the
                // expression it is, since the block's last line is its value.
                if !matches!(value.kind, ExprKind::Left) {
                    self.stmt_gap(prev_end, value.span.start());
                    self.push_indent();
                    self.fmt_expr(value);
                    self.comment_after(value.span.end());
                    self.out.push('\n');
                }
                self.comments_before(e.span.end().saturating_sub(1));
                self.indent -= 1;
                self.push_indent();
                self.out.push('}');
            }
            ExprKind::FnLit { params, ret, body } => {
                self.out.push_str("fn(");
                self.fmt_params((e.span.start(), ret.as_ref().map_or(body.span.start(), |r| r.span.start())), None, params, None);
                self.out.push(')');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.fmt_type(r);
                }
                self.out.push(' ');
                self.fmt_block(body);
            }
        }
    }
}
