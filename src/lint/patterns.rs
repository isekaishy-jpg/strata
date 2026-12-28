//! The fixes of the hints about a `match`, and about tests that would be one. `sema/hints.rs` says
//! where they are; here they are written out of the source. A fix that would lose a comment, or move
//! the lines of a text, is not made, and then nothing is hinted at.

use std::ops::Range;

use super::{ARMS_CODE, ArmFacts, CHAIN_CODE, EQ_CODE, Hint, Link, TEST_CODE, Tested, Word};
use crate::diag::Span;
use crate::lexer::{Token, TokenKind};

/// The longest line a fix puts a whole `if` on.
const WIDTH: usize = 100;

/// The source, to write a fix from.
pub(super) struct Source<'a> {
    pub src: &'a str,
    pub tokens: &'a [Token],
}

/// What stands between braces, or an arm's one statement or value, its lines moved to the left edge.
struct Body {
    lines: Vec<String>,
    /// Where it is in the source.
    at: Range<usize>,
}

/// An arm as its tokens show it.
struct Arm {
    pattern: Range<usize>,
    /// Where the `=>` ends.
    arrow: usize,
    /// All of it.
    whole: Range<usize>,
    body: Range<usize>,
}

impl Source<'_> {
    fn within(&self, range: &Range<usize>) -> &[Token] {
        let from = self.tokens.partition_point(|t| t.span.start() < range.start);
        let to = self.tokens.partition_point(|t| t.span.start() < range.end);
        &self.tokens[from..to]
    }

    /// `range` with the brackets it cuts apart: what is in parentheses is known by where it is inside
    /// them, so `(a) + (b)` begins at the `a` and ends at the `b`.
    pub fn balanced(&self, range: Range<usize>) -> Range<usize> {
        let (mut open, mut unopened) = (0usize, 0usize);
        for t in self.within(&range) {
            match t.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace if open > 0 => open -= 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => unopened += 1,
                _ => {}
            }
        }
        // What stands between such a bracket and the range is brackets too.
        let before = self.within(&(0..range.start));
        let after = self.within(&(range.end..self.src.len()));
        let opens = |t: &&Token| matches!(t.kind, TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace);
        let closes = |t: &&Token| matches!(t.kind, TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace);
        let start = unopened.checked_sub(1).and_then(|n| before.iter().rev().filter(opens).nth(n)).map_or(range.start, |t| t.span.start());
        let end = open.checked_sub(1).and_then(|n| after.iter().filter(closes).nth(n)).map_or(range.end, |t| t.span.end());
        start..end
    }

    /// Where the brackets closed right after `at` end: `((a + b)) as T` has its operand end at the `b`.
    pub fn closed(&self, at: usize) -> usize {
        self.within(&(at..self.src.len())).iter().take_while(|t| t.kind == TokenKind::RParen).last().map_or(at, |t| t.span.end())
    }

    /// The list in square brackets whose first item begins at `first`, unless a comment would go with it.
    pub fn list_from(&self, first: usize) -> Option<Range<usize>> {
        let open = self.within(&(0..first)).last().filter(|t| t.kind == TokenKind::LBracket)?.span.start();
        let mut depth = 0usize;
        let close = self.within(&(open..self.src.len())).iter().find(|t| {
            match t.kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => depth -= 1,
                _ => {}
            }
            depth == 0
        })?;
        let list = open..close.span.end();
        (self.comments(&list) == 0).then_some(list)
    }

    fn text(&self, span: Span) -> &str {
        &self.src[self.balanced(span.start()..span.end())]
    }

    /// How many of the spaces between tokens in `range` hold a comment.
    fn comments(&self, range: &Range<usize>) -> usize {
        let mut at = range.start;
        let mut n = 0;
        let tokens = self.within(range).iter().filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof));
        for (start, end) in tokens.map(|t| (t.span.start(), t.span.end())).chain([(range.end, range.end)]) {
            if at < start && (self.src[at..start].contains("//") || self.src[at..start].contains("/*")) {
                n += 1;
            }
            at = at.max(end);
        }
        n
    }

    /// Whether a text or another token in `range` goes over a line's end.
    fn has_long_token(&self, range: &Range<usize>) -> bool {
        self.within(range).iter().any(|t| t.kind != TokenKind::Newline && self.src[t.span.start()..t.span.end()].contains('\n'))
    }

    /// The spaces the line of `at` begins with.
    fn indent(&self, at: usize) -> usize {
        let line = &self.src[self.src[..at].rfind('\n').map_or(0, |i| i + 1)..];
        line.len() - line.trim_start_matches(' ').len()
    }

    /// The column of `at`, from 0.
    fn column(&self, at: usize) -> usize {
        at - self.src[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Where the brace closing the one at `open` ends.
    fn closing(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for t in self.within(&(open..self.src.len())) {
            match t.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(t.span.end());
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn arm(&self, span: Span) -> Option<Arm> {
        let (mut depth, mut arrow, mut before) = (0usize, None, span.start());
        for t in self.within(&(span.start()..self.src.len())) {
            match t.kind {
                TokenKind::FatArrow if depth == 0 => {
                    arrow = Some(t.span.end());
                    break;
                }
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.checked_sub(1)?,
                // The guard ends the pattern.
                TokenKind::If if depth == 0 => break,
                _ => {}
            }
            before = t.span.end();
        }
        let arrow = match arrow {
            Some(at) => at,
            None => {
                let mut depth = 0usize;
                self.within(&(before..self.src.len())).iter().find_map(|t| {
                    match t.kind {
                        TokenKind::FatArrow if depth == 0 => return Some(t.span.end()),
                        TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    None
                })?
            }
        };
        let first = self.within(&(arrow..self.src.len())).iter().find(|t| t.kind != TokenKind::Newline)?;
        let end = if first.kind == TokenKind::LBrace { self.closing(first.span.start())? } else { self.balanced(first.span.start()..span.end()).end };
        (end > first.span.start()).then(|| Arm { pattern: span.start()..before, arrow, whole: span.start()..end, body: first.span.start()..end })
    }

    /// What `range` holds: inside its braces where it is a block.
    fn body(&self, range: &Range<usize>) -> Option<Body> {
        if self.has_long_token(range) {
            return None;
        }
        let text = &self.src[range.clone()];
        let block = text.starts_with('{');
        let inner = if block { &text[1..text.len() - 1] } else { text };
        let mut lines: Vec<&str> = inner.lines().map(str::trim_end).collect();
        // What follows a brace on its line stands at no indent of its own.
        let first = lines.first().map(|l| l.trim_start()).unwrap_or("");
        let head = (!first.is_empty()).then(|| first.to_string());
        if !lines.is_empty() {
            lines.remove(0);
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let spaces = |l: &str| l.len() - l.trim_start_matches(' ').len();
        if lines.iter().any(|l| l.trim_start_matches(' ').starts_with('\t')) {
            return None;
        }
        let edge = if block { lines.iter().filter(|l| !l.is_empty()).map(|l| spaces(l)).min().unwrap_or(0) } else { self.indent(range.start) };
        let moved = lines.iter().map(|l| l[edge.min(spaces(l))..].to_string());
        Some(Body { lines: head.into_iter().chain(moved).collect(), at: range.clone() })
    }

    /// The end of a line here.
    fn newline(&self) -> &'static str {
        if self.src.contains("\r\n") { "\r\n" } else { "\n" }
    }

    /// `body` between braces, the last under a line of `indent` spaces; on one line if it is one.
    fn block(&self, body: &Body, indent: usize) -> String {
        match &body.lines[..] {
            [] => "{}".to_string(),
            [one] if !self.ends_in_comment(body) => format!("{{ {one} }}"),
            _ => self.tall(body, indent),
        }
    }

    fn tall(&self, body: &Body, indent: usize) -> String {
        if body.lines.is_empty() {
            return "{}".to_string();
        }
        let nl = self.newline();
        let mut out = String::from("{");
        for line in &body.lines {
            out.push_str(nl);
            if !line.is_empty() {
                out.push_str(&" ".repeat(indent + 4));
                out.push_str(line);
            }
        }
        out.push_str(nl);
        out.push_str(&" ".repeat(indent));
        out.push('}');
        out
    }

    fn ends_in_comment(&self, body: &Body) -> bool {
        self.comments(&body.at) > 0
    }

    fn word(&self, word: &Word) -> String {
        match word {
            // A pattern has a number without the parentheses it may be written in.
            Word::As(span) => {
                let of = self.balanced(span.start()..span.end());
                self.within(&of).iter().filter(|t| !matches!(t.kind, TokenKind::LParen | TokenKind::RParen)).map(|t| &self.src[t.span.start()..t.span.end()]).collect()
            }
            Word::Text(t) => t.clone(),
        }
    }

    /// Whether a comparison in the place of `range` needs no parentheses: nothing on either side of it is
    /// an operator's.
    fn stands_alone(&self, range: &Range<usize>) -> bool {
        use TokenKind as T;
        let before = self.within(&(0..range.start)).last().map(|t| &t.kind);
        let after = self.within(&(range.end..self.src.len())).first().map(|t| &t.kind);
        matches!(before, None | Some(T::Newline | T::Return | T::Eq | T::LParen | T::LBracket | T::LBrace | T::Comma | T::Colon | T::FatArrow | T::If))
            && matches!(after, None | Some(T::Newline | T::RParen | T::RBracket | T::RBrace | T::LBrace | T::Comma | T::Eof))
    }

    /// `match x { V => { a }  _ => { b } }` as `if x == V { a } else { b }`.
    pub fn is_eq(&self, span: Span, on: Span, loose: bool, value: &Word, one: Span, rest: Span) -> Option<Hint> {
        let all = span.start()..span.end();
        let (one, rest) = (self.arm(one)?, self.arm(rest)?);
        if self.comments(&all) != self.comments(&one.body) + self.comments(&rest.body) {
            return None;
        }
        let (a, b) = (self.body(&one.body)?, self.body(&rest.body)?);
        let on_text = self.text(on);
        // `_` of a `match` on `null` has the optional itself, where an `else` has what it holds.
        let value = self.word(value);
        if value == "null" && self.within(&rest.body).iter().any(|t| self.within(&(on.start()..on.end())).iter().any(|o| matches!(o.kind, TokenKind::Ident(_)) && o.kind == t.kind)) {
            return None;
        }
        let test = |op: &str| if loose { format!("if ({on_text}) {op} {value} ") } else { format!("if {on_text} {op} {value} ") };
        let indent = self.indent(span.start());
        let yes = |body: &Body| match &body.lines[..] {
            [one] if one == "true" => Some(true),
            [one] if one == "false" => Some(false),
            _ => None,
        };
        let written = match (a.lines.is_empty(), b.lines.is_empty()) {
            (true, true) => return None,
            (true, false) => test("!=") + &self.block(&b, indent),
            (false, true) => test("==") + &self.block(&a, indent),
            // The test is the value itself.
            _ if yes(&a).is_some_and(|y| yes(&b) == Some(!y)) && self.comments(&all) == 0 => {
                let on = if loose { format!("({on_text})") } else { on_text.to_string() };
                let test = format!("{on} {} {value}", if yes(&a) == Some(true) { "==" } else { "!=" });
                if self.stands_alone(&all) { test } else { format!("({test})") }
            }
            (false, false) => {
                let short = format!("{}{} else {}", test("=="), self.block(&a, indent), self.block(&b, indent));
                if short.contains('\n') || self.column(span.start()) + short.len() > WIDTH {
                    format!("{}{} else {}", test("=="), self.tall(&a, indent), self.tall(&b, indent))
                } else {
                    short
                }
            }
        };
        Some(Hint {
            code: EQ_CODE,
            name: value,
            message: super::EQ_MESSAGE,
            fix: "Write it with `==`",
            span: upto(span, on.end()),
            edits: vec![(all, written)],
        })
    }

    /// `if x == A { a } else if x == B { b } else { c }` as a `match`.
    pub fn chain(&self, span: Span, on: Span, links: &[Link], last: Option<bool>) -> Option<Hint> {
        // The rest of a longer one, whose first tests are of something else, cannot follow its `else`.
        if self.within(&(0..span.start())).iter().rfind(|t| t.kind != TokenKind::Newline).is_some_and(|t| t.kind == TokenKind::Else) {
            return None;
        }
        // The blocks, as the tokens show them: a condition holds no brace outside parentheses.
        let mut blocks = Vec::new();
        let (mut depth, mut open) = (0usize, None);
        let mut skip = 0;
        for t in self.within(&(span.start()..span.end())) {
            if t.span.start() < skip {
                continue;
            }
            match t.kind {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => depth = depth.checked_sub(1)?,
                TokenKind::LBrace if depth == 0 => {
                    skip = self.closing(t.span.start())?;
                    blocks.push(t.span.start()..skip);
                    open.get_or_insert(t.span.start());
                }
                _ => {}
            }
        }
        if blocks.len() != links.len() + usize::from(last.is_some()) || blocks.last()?.end != span.end() {
            return None;
        }
        let all = span.start()..span.end();
        if self.comments(&all) != blocks.iter().map(|b| self.comments(b)).sum::<usize>() {
            return None;
        }
        let indent = self.indent(span.start());
        let nl = self.newline();
        let pad = " ".repeat(indent + 4);
        let mut out = format!("match {} {{", self.text(on));
        let ones = links.iter().map(|l| l.one).chain(last);
        for (k, (block, one)) in blocks.iter().zip(ones).enumerate() {
            let words = match links.get(k) {
                Some(link) => {
                    link.words.iter().map(|w| self.word(w)).collect::<Vec<_>>().join(" | ")
                }
                None => "_".to_string(),
            };
            let body = self.body(block)?;
            let begins = self.within(block).iter().filter(|t| t.kind != TokenKind::Newline).nth(1).map(|t| t.kind.clone());
            let bare = one && body.lines.len() == 1 && self.comments(block) == 0 && !matches!(begins, Some(TokenKind::LBrace | TokenKind::If | TokenKind::Match | TokenKind::Loop));
            let written = if bare { body.lines[0].clone() } else { self.block(&body, indent + 4) };
            out.push_str(&format!("{nl}{pad}{words} => {written}"));
        }
        if last.is_none() {
            out.push_str(&format!("{nl}{pad}_ => {{}}"));
        }
        out.push_str(&format!("{nl}{}}}", " ".repeat(indent)));
        Some(Hint {
            code: CHAIN_CODE,
            name: self.text(on).to_string(),
            message: super::CHAIN_MESSAGE,
            fix: "Write it as a `match`",
            span: upto(span, open?),
            edits: vec![(all, out)],
        })
    }

    /// Arms with one body, joined with `|`: a hint for each that could go with one before it.
    pub fn same_arms(&self, facts: &[ArmFacts]) -> Vec<Hint> {
        let mut hints = Vec::new();
        let Some(arms) = facts.iter().map(|f| self.arm(f.span)).collect::<Option<Vec<Arm>>>() else { return hints };
        let mut gone = vec![false; arms.len()];
        // None for an arm that is joined to no other.
        let bodies: Vec<Option<Vec<&TokenKind>>> =
            arms.iter().zip(facts).map(|(arm, f)| if f.guarded || f.any { None } else { self.words(&arm.body) }).collect();
        for j in 1..arms.len() {
            if bodies[j].is_none() {
                continue;
            }
            // Tried where arm `i` is, before those between: up from `j` as far as they are apart from it.
            let apart = |f: &ArmFacts| f.heads.iter().all(|a| facts[j].heads.iter().all(|b| a.apart(b)));
            let least = (1..j).rev().find(|&k| !apart(&facts[k])).unwrap_or(0);
            for i in least..j {
                if gone[i] || bodies[i] != bodies[j] || facts[i].binds != facts[j].binds {
                    continue;
                }
                // The arm and what is said of it, from the end of the one before.
                let before = arms[j - 1].whole.end;
                let after = self.within(&(arms[j].whole.end..self.src.len())).first().filter(|t| t.kind == TokenKind::Comma).map_or(arms[j].whole.end, |t| t.span.end());
                let line_end = self.src[after..].find('\n').map_or(self.src.len(), |n| after + n + 1);
                if self.comments(&(before..line_end)) > 0 {
                    break;
                }
                let line = self.src[..arms[j].whole.start].rfind('\n').map_or(0, |n| n + 1);
                let own = self.src[line..arms[j].whole.start].trim().is_empty() && self.src[after..line_end].trim().is_empty();
                // One comma stays between the arms on either side: `3, -1 => 0` is not `3 -1 => 0`.
                let comma = self.within(&(before..arms[j].whole.start)).iter().find(|t| t.kind == TokenKind::Comma).map_or(before, |t| t.span.end());
                let cut = match own {
                    true => line..line_end,
                    false if after > arms[j].whole.end => before..arms[j].whole.end,
                    false => comma..arms[j].whole.end,
                };
                let pattern = &self.src[arms[j].pattern.clone()];
                gone[j] = true;
                hints.push(Hint {
                    code: ARMS_CODE,
                    name: pattern.to_string(),
                    message: super::ARMS_MESSAGE,
                    fix: "Join the two arms",
                    span: upto(facts[j].span, arms[j].pattern.end),
                    edits: vec![(arms[i].pattern.end..arms[i].pattern.end, format!(" | {pattern}")), (cut, String::new())],
                });
                break;
            }
        }
        hints
    }

    /// The tokens `range` is written with, or none where a comment is among them.
    fn words(&self, range: &Range<usize>) -> Option<Vec<&TokenKind>> {
        (self.comments(range) == 0).then(|| self.within(range).iter().map(|t| &t.kind).filter(|k| **k != TokenKind::Newline).collect())
    }

    /// `V(k) if k == A => ...`, or `V(k) => { if k == A { ... } }`, as `V(A) => ...`.
    pub fn tested(&self, arm: Span, test: Span, parts: usize, tests: &[Tested], inner: Option<Span>) -> Option<Hint> {
        let span = arm;
        let arm = self.arm(arm)?;
        let named = |name: &str| self.within(&arm.whole).iter().filter(|t| matches!(&t.kind, TokenKind::Ident(n) | TokenKind::Quoted(n) if n == name)).count();
        let mut tests: Vec<&Tested> = tests.iter().filter(|t| named(&t.name) == 2).collect();
        tests.sort_by_key(|t| t.at.start());
        let first = tests.first()?;
        // The test from its `if`, cut at each `&&` outside parentheses.
        let word = self.within(&(arm.whole.start..test.end())).iter().rfind(|t| t.kind == TokenKind::If && t.span.end() <= test.start())?;
        let block = match inner {
            Some(b) => Some(self.within(&(test.end()..arm.whole.end)).iter().find(|t| t.kind == TokenKind::LBrace && t.span.start() <= b.start()).map(|t| t.span.start())?),
            None => None,
        };
        let end = match block {
            Some(at) => at,
            None => self.within(&(test.end()..arm.arrow)).iter().find(|t| t.kind == TokenKind::FatArrow)?.span.start(),
        };
        let cond = word.span.end()..end;
        let mut cuts = vec![cond.start];
        let mut depth = 0usize;
        for t in self.within(&cond) {
            match t.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.checked_sub(1)?,
                TokenKind::AmpAmp if depth == 0 => cuts.extend([t.span.start(), t.span.end()]),
                _ => {}
            }
        }
        cuts.push(cond.end);
        if cuts.len() != 2 * parts || self.comments(&cond) > 0 {
            return None;
        }
        let left: Vec<&str> = (0..parts).filter(|k| !tests.iter().any(|t| t.part == *k)).map(|k| self.src[cuts[2 * k]..cuts[2 * k + 1]].trim()).collect();
        let mut edits: Vec<(Range<usize>, String)> = tests
            .iter()
            .map(|t| {
                let value = self.word(&t.value);
                (t.at.start()..t.at.end(), if t.short { format!("{}: {value}", t.name) } else { value })
            })
            .collect();
        match block {
            _ if !left.is_empty() => edits.push((cond, format!(" {} ", left.join(" && ")))),
            // What is said between the pattern and its `if` would go with the `if`.
            None if self.comments(&(arm.pattern.end..cond.end)) > 0 => return None,
            None => edits.push((arm.pattern.end..cond.end, " ".to_string())),
            Some(open) => {
                let held = open..self.closing(open)?;
                if self.comments(&arm.body) != self.comments(&held) {
                    return None;
                }
                edits.push((arm.body.clone(), self.block(&self.body(&held)?, self.indent(span.start()))));
            }
        }
        Some(Hint {
            code: TEST_CODE,
            name: first.name.clone(),
            message: super::TEST_MESSAGE,
            fix: "Write the test in the pattern",
            span: first.at,
            edits,
        })
    }
}

/// `span` from its start to `end`.
fn upto(span: Span, end: usize) -> Span {
    Span::new(span.file_id(), span.start(), end, span.line(), span.col())
}

/// The hints of what `found` says, in no order.
pub(super) fn hints(source: &Source, found: &super::Found) -> Vec<Hint> {
    use super::Found;
    match found {
        Found::IsEq { span, on, loose, value, one, rest } => source.is_eq(*span, *on, *loose, value, *one, *rest).into_iter().collect(),
        Found::Chain { span, on, links, last } => source.chain(*span, *on, links, *last).into_iter().collect(),
        Found::Arms(facts) => source.same_arms(facts),
        Found::Tested { arm, test, parts, tests, inner } => source.tested(*arm, *test, *parts, tests, *inner).into_iter().collect(),
        Found::Cast { .. } | Found::Catch { .. } | Found::List { .. } => Vec::new(),
    }
}
