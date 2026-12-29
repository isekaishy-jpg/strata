//! Which name is which, read from a file's tokens: for every identifier, whether it is a
//! local (and which declaration made it), a member written after a `.` or as a field's name,
//! or a name of the module. The language server renames and finds references by this, so
//! that two locals of one spelling, or a local and a field, are not taken for one name.
//!
//! It follows the blocks and the places a local is declared: a function's or a type's type
//! parameters, in all of that item, a function's parameters, `let` and `var`, a `loop`'s variables, a `catch`'s error and the names a pattern binds. It has no
//! types: a member is known only by its spelling, and a bare name in a pattern is taken for a
//! binding when it starts with a small letter, as the language has it.

use crate::lexer::{Token, TokenKind};

/// What an identifier names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    /// A local, by the index of the token that declares it. The declaring token has its own
    /// index.
    Local(usize),
    /// Written after a `.`, or before a `:` as a field's name: a field, a method, a variant,
    /// or an item of another module.
    Member,
    /// Anything else: an item of this module, a type, a module's alias.
    Global,
}

struct Scope {
    names: Vec<(String, usize)>,
    /// A function's or a test's body: `let` inside it declares a local.
    body: bool,
    /// A `match` arm with no block of its own: it ends with its line, at this nesting of
    /// brackets.
    arm: Option<i32>,
    /// A record being made, `P { x: 1, y }`: its fields are at this nesting of brackets.
    record: Option<i32>,
    /// A function or a type with type parameters: these are its names, up to the next item.
    item: bool,
}

/// A declaration waiting for the block it belongs to, or for the end of its statement.
struct Waiting {
    name: String,
    token: usize,
    nest: i32,
    depth: usize,
    /// The `=` of a `let`, before which no statement ends.
    eq: usize,
}

/// The identifier a token holds, with or without backticks, and where in the token it begins.
pub fn word(token: &Token) -> Option<(&str, usize)> {
    match &token.kind {
        TokenKind::Ident(name) => Some((name, 0)),
        TokenKind::Quoted(name) => Some((name, 1)),
        _ => None,
    }
}

/// The names the pattern in `tokens[start..end]` binds. Those that are a field's name as well
/// (`P { x, &y }`) are put in `short`.
struct Bound<'a> {
    tokens: &'a [Token],
    names: Vec<(String, usize)>,
    short: &'a mut Vec<usize>,
}

impl Bound<'_> {
    fn read(&mut self, start: usize, end: usize, out: &mut [Option<Name>]) {
        use TokenKind as T;
        let kind = |i: usize| self.tokens[start..end].get(i.wrapping_sub(start)).map(|t| &t.kind);
        // The brackets open here, innermost last: whether they are a record's.
        let mut open: Vec<bool> = Vec::new();
        let mut k = start;
        while k < end {
            match &self.tokens[k].kind {
                T::LParen | T::LBracket => open.push(false),
                T::LBrace => open.push(true),
                T::RParen | T::RBracket | T::RBrace => {
                    open.pop();
                }
                T::Ident(name) if name != "_" => {
                    let before = k.checked_sub(1).and_then(kind);
                    let after = kind(k + 1);
                    let in_record = open.last() == Some(&true);
                    if matches!(after, Some(T::LBracket)) {
                        // `Pair[i64] { ... }`: a type's own arguments bind nothing.
                        let mut depth = 0;
                        while k + 1 < end {
                            k += 1;
                            match &self.tokens[k].kind {
                                T::LBracket => depth += 1,
                                T::RBracket => depth -= 1,
                                _ => {}
                            }
                            if depth == 0 {
                                break;
                            }
                        }
                    } else if matches!(before, Some(T::Dot)) || (in_record && matches!(after, Some(T::Colon))) {
                        out[k] = Some(Name::Member);
                    } else if !matches!(after, Some(T::LParen | T::LBrace | T::Dot)) && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') {
                        // On both sides of a `|` a name is one name.
                        let first = self.names.iter().find(|(held, _)| held == name).map_or(k, |(_, token)| *token);
                        out[k] = Some(Name::Local(first));
                        if first == k {
                            self.names.push((name.clone(), k));
                        }
                        let of_field = match before {
                            Some(T::Amp) => k.checked_sub(2).and_then(kind),
                            other => other,
                        };
                        if in_record && !matches!(of_field, Some(T::Colon | T::Pipe | T::DotDot | T::Caret)) {
                            self.short.push(k);
                        }
                    }
                }
                _ => {}
            }
            k += 1;
        }
    }
}

/// Whether a value may end with token `k`.
fn ends_value(tokens: &[Token], k: usize) -> bool {
    use TokenKind as T;
    match &tokens[k].kind {
        T::Ident(_) | T::Quoted(_) => !matches!(k.checked_sub(1).map(|b| &tokens[b].kind), Some(T::DotDot | T::Caret)),
        T::Int(_) | T::UInt(_) | T::Float(_) | T::Str(_) | T::Char(_) | T::True | T::False | T::Null | T::DotStar | T::RParen | T::RBracket | T::RBrace => true,
        _ => false,
    }
}

/// Whether a statement begins with token `k`, on the line of the one before it.
fn begins_statement(tokens: &[Token], k: usize) -> bool {
    use TokenKind as T;
    let word = matches!(tokens[k].kind, T::Ident(_) | T::Label(_) | T::Let | T::Var | T::Loop | T::If | T::Match | T::Return | T::Break | T::Continue | T::Defer | T::ErrDefer | T::Try);
    if !word || k == 0 || !ends_value(tokens, k - 1) {
        return false;
    }
    // `x as [4]u8`: the brackets are a type's, and it goes on.
    let mut last = k - 1;
    while matches!(tokens[last].kind, T::RBracket) {
        let mut nest = 0;
        let open = (0..=last).rev().find(|&at| {
            nest += i32::from(matches!(tokens[at].kind, T::RBracket)) - i32::from(matches!(tokens[at].kind, T::LBracket));
            nest == 0
        });
        let Some(before) = open.and_then(|at| at.checked_sub(1)) else { break };
        if matches!(tokens[before].kind, T::As | T::Arrow | T::Question | T::Star | T::Caret) {
            return false;
        }
        last = before;
    }
    true
}

/// The names of the `let`s that end before token `at`, `nest` brackets deep in the block open now, are in scope from it.
fn in_scope_from(at: usize, for_later: &mut Vec<Waiting>, scopes: &mut [Scope], nest: i32) {
    let depth = scopes.len();
    let ended = for_later.extract_if(.., |w| w.nest == nest && w.depth == depth && w.eq <= at);
    let names = ended.map(|w| (w.name, w.token));
    match scopes.last_mut() {
        Some(scope) => scope.names.extend(names),
        None => names.for_each(drop),
    }
}

/// Where the pattern of the arm whose `=>` is at `arrow` begins.
fn arm_start(tokens: &[Token], arrow: usize) -> usize {
    use TokenKind as T;
    let mut start = arrow;
    let mut inner = 0;
    while start > 0 {
        match &tokens[start - 1].kind {
            // A `}` with something else after it than goes on from a pattern is the arm before's.
            T::RBrace if inner == 0 && !matches!(tokens[start].kind, T::FatArrow | T::Pipe | T::If) => break,
            T::RParen | T::RBracket | T::RBrace => inner += 1,
            T::LParen | T::LBracket | T::LBrace if inner > 0 => inner -= 1,
            T::LParen | T::LBracket | T::LBrace => break,
            T::Newline if inner == 0 && !(start > 1 && matches!(tokens[start - 2].kind, T::Pipe)) => break,
            T::Semi | T::Comma | T::FatArrow if inner == 0 => break,
            _ => {}
        }
        start -= 1;
    }
    // Two values side by side, outside brackets: the arm before ends with the first, on this line.
    let begins = |k: usize| matches!(&tokens[k].kind, T::Ident(_) | T::Quoted(_) | T::Int(_) | T::UInt(_) | T::Float(_) | T::Str(_) | T::Char(_) | T::True | T::False | T::Null);
    let mut inner = 0;
    let mut from = start;
    for (k, token) in tokens.iter().enumerate().take(arrow).skip(start) {
        if inner == 0 && k > start && begins(k) && ends_value(tokens, k - 1) {
            from = k;
        }
        match &token.kind {
            T::LParen | T::LBracket | T::LBrace => inner += 1,
            T::RParen | T::RBracket | T::RBrace => inner -= 1,
            _ => {}
        }
    }
    from
}

/// What each token names: `Some` for an identifier, `None` for anything else.
pub fn resolve(tokens: &[Token]) -> Vec<Option<Name>> {
    resolve_with_short(tokens).0
}

/// The same, and the tokens that name a field and are a name of that spelling as well: one a pattern binds,
/// `let P { x } = p`, or one a record is made with, `P { x }`.
pub fn resolve_with_short(tokens: &[Token]) -> (Vec<Option<Name>>, Vec<usize>) {
    let (names, short, ..) = walk(tokens);
    (names, short)
}

/// The locals that can be read where `tokens` end, the innermost first, and whether each is a type parameter.
pub fn in_scope(tokens: &[Token]) -> Vec<(String, bool)> {
    walk(tokens).2.into_iter().rev().flat_map(|s| s.names.into_iter().rev().map(move |(name, _)| (name, s.item))).collect()
}

/// The type parameters of the function or the type whose `fn` or `type` is token `at`: `T` and `N` of
/// `fn Row.of[T, N: i64](...)`, by the tokens that declare them.
fn type_parameters(tokens: &[Token], at: usize) -> Vec<(String, usize)> {
    use TokenKind as T;
    let kind = |i: usize| tokens.get(i).map(|t| &t.kind);
    let mut k = at + 1;
    while matches!(kind(k), Some(T::Ident(_))) && matches!(kind(k + 1), Some(T::Dot)) {
        k += 2;
    }
    k += 1;
    let mut out = Vec::new();
    if !matches!(kind(k), Some(T::LBracket)) {
        return out;
    }
    let mut nest = 0;
    while let Some(next) = kind(k) {
        match next {
            T::LParen | T::LBracket => nest += 1,
            T::RParen | T::RBracket => nest -= 1,
            T::Ident(name) if nest == 1 && matches!(kind(k - 1), Some(T::LBracket | T::Comma | T::Newline)) => out.push((name.clone(), k)),
            _ => {}
        }
        if nest == 0 {
            break;
        }
        k += 1;
    }
    out
}

/// The tokens that a pattern binds a name with: where the module has a constant of that name, an error.
pub fn bound_by_patterns(tokens: &[Token]) -> Vec<usize> {
    walk(tokens).3
}

/// What `resolve_with_short` gives, the scopes still open at the end, and what `bound_by_patterns` does.
fn walk(tokens: &[Token]) -> (Vec<Option<Name>>, Vec<usize>, Vec<Scope>, Vec<usize>) {
    let mut by_pattern: Vec<usize> = Vec::new();
    let mut short: Vec<usize> = Vec::new();
    let mut out: Vec<Option<Name>> = vec![None; tokens.len()];
    let mut scopes: Vec<Scope> = Vec::new();
    // Names for the next block opened at their nesting: parameters, loop variables, bindings.
    let mut for_block: Vec<Waiting> = Vec::new();
    // Names in scope once their statement has ended: `let x = x + 1` reads the outer `x`.
    let mut for_later: Vec<Waiting> = Vec::new();
    let mut nest: i32 = 0;
    // A function's body is the next block at one of these nestings: one for each `fn` read
    // whose block has not come, a function's type among its parameters included.
    let mut body_at: Vec<i32> = Vec::new();
    // Parameters are being read, inside brackets nested this deep (the innermost last).
    let mut params_at: Vec<i32> = Vec::new();
    let mut awaiting_params = false;
    // An `if`, a `loop` or a `match` whose block has not come, at these nestings: no record is made there
    // outside brackets, so the next `{` is the block's.
    let mut head_at: Vec<i32> = Vec::new();
    let kind = |i: usize| tokens.get(i).map(|t| &t.kind);
    let ident = |i: usize| match kind(i) {
        Some(TokenKind::Ident(name)) => Some(name.as_str()),
        _ => None,
    };
    let in_body = |scopes: &[Scope]| scopes.iter().any(|s| s.body);

    let mut i = 0;
    while i < tokens.len() {
        use TokenKind as T;
        // The next item, at the start of a line: a choice's variants stand there too, and are no item.
        if nest == 0
            && matches!(&scopes[..], [only] if only.item)
            && matches!(tokens[i].kind, T::Fn | T::Type | T::Let | T::Var | T::Use | T::Extern | T::Up | T::Ident(_))
            && matches!(i.checked_sub(1).and_then(kind), Some(T::Newline | T::Semi))
            && !matches!((0..i).rev().find(|&k| !matches!(tokens[k].kind, T::Newline)).and_then(kind), Some(T::Eq | T::Arrow))
        {
            scopes.clear();
        }
        if nest == 0 && scopes.is_empty() && matches!(tokens[i].kind, T::Fn | T::Type) {
            let names = type_parameters(tokens, i);
            if !names.is_empty() {
                names.iter().for_each(|(_, token)| out[*token] = Some(Name::Local(*token)));
                scopes.push(Scope { names, body: false, arm: None, record: None, item: true });
            }
        }
        // `let t = 0  t += x`: a statement ends too where another begins, on its own line.
        if !for_later.is_empty() && begins_statement(tokens, i) {
            in_scope_from(i, &mut for_later, &mut scopes, nest);
        }
        match &tokens[i].kind {
            TokenKind::LParen | TokenKind::LBracket => {
                nest += 1;
                if awaiting_params && matches!(tokens[i].kind, TokenKind::LParen) {
                    awaiting_params = false;
                    params_at.push(nest);
                }
            }
            TokenKind::RParen | TokenKind::RBracket => {
                if params_at.last() == Some(&nest) && matches!(tokens[i].kind, TokenKind::RParen) {
                    params_at.pop();
                }
                // What was waiting for a block inside these brackets had none.
                body_at.retain(|&at| at < nest);
                head_at.retain(|&at| at < nest);
                for_block.retain(|w| w.nest < nest);
                nest -= 1;
            }
            TokenKind::Fn => {
                awaiting_params = true;
                body_at.push(nest);
            }
            // `let g: fn(i64) -> i64 = `: a function's type, and no function with a body.
            TokenKind::Eq => {
                let depth = scopes.len();
                for_block.retain(|w| !(w.nest == nest && w.depth == depth));
                body_at.retain(|&at| at != nest);
                awaiting_params = false;
            }
            TokenKind::LBrace => {
                // What an interface asks for is a method, and its name no name of the module.
                if i >= 2 && !in_body(&scopes) && ident(i - 1) == Some("interface") && matches!(tokens[i - 2].kind, TokenKind::Eq) {
                    let mut k = i + 1;
                    while !matches!(kind(k), None | Some(TokenKind::RBrace)) {
                        if matches!(kind(k - 1), Some(TokenKind::Fn)) && ident(k).is_some() {
                            out[k] = Some(Name::Member);
                        }
                        k += 1;
                    }
                }
                let depth = scopes.len();
                let mut names = Vec::new();
                for_block.retain(|w| {
                    let here = w.nest == nest && w.depth == depth;
                    if here {
                        names.push((w.name.clone(), w.token));
                    }
                    !here
                });
                let body = body_at.contains(&nest);
                body_at.retain(|&at| at < nest);
                let head = head_at.pop_if(|at| *at == nest).is_some();
                let made = matches!(i.checked_sub(1).and_then(kind), Some(TokenKind::Ident(_) | TokenKind::RBracket));
                scopes.push(Scope { names, body, arm: None, record: (made && !body && !head).then_some(nest), item: false });
            }
            TokenKind::RBrace => {
                while scopes.last().is_some_and(|s| s.arm.is_some()) {
                    scopes.pop();
                }
                scopes.pop();
                let depth = scopes.len();
                for_later.retain(|w| w.depth <= depth);
                for_block.retain(|w| w.depth <= depth);
            }
            // An arm's body may begin on the next line.
            TokenKind::Newline if i > 0 && matches!(tokens[i - 1].kind, TokenKind::FatArrow | TokenKind::Newline) => {}
            TokenKind::Newline | TokenKind::Semi | TokenKind::Comma => {
                let ends_statement = !matches!(tokens[i].kind, TokenKind::Comma);
                while scopes.last().is_some_and(|s| s.arm == Some(nest)) {
                    scopes.pop();
                }
                if ends_statement {
                    let depth = scopes.len();
                    in_scope_from(i, &mut for_later, &mut scopes, nest);
                    // A declaration with no block after it (a foreign function, a function's
                    // type) has no body for its names.
                    let mut next = i + 1;
                    while matches!(kind(next), Some(TokenKind::Newline)) {
                        next += 1;
                    }
                    if !matches!(kind(next), Some(TokenKind::LBrace)) {
                        for_block.retain(|w| !(w.nest == nest && w.depth == depth));
                        body_at.retain(|&at| at != nest);
                        awaiting_params = false;
                    }
                }
            }
            // `type Form: u8 =`: the type's name, though a `:` follows it.
            TokenKind::Type if ident(i + 1).is_some() => out[i + 1] = Some(Name::Global),
            // A module's own `let`: a name of the module, though a `:` follows it.
            TokenKind::Let | TokenKind::Var if !in_body(&scopes) && ident(i + 1).is_some() => out[i + 1] = Some(Name::Global),
            TokenKind::Let | TokenKind::Var => {
                let depth = scopes.len();
                if let Some(name) = ident(i + 1)
                    && matches!(kind(i + 2), Some(TokenKind::Eq | TokenKind::Colon))
                {
                    out[i + 1] = Some(Name::Local(i + 1));
                    let eq = (i + 2..tokens.len()).find(|&k| matches!(tokens[k].kind, TokenKind::Eq | TokenKind::Newline)).unwrap_or(tokens.len());
                    for_later.push(Waiting { name: name.to_string(), token: i + 1, nest, depth, eq });
                } else {
                    // `let (a, b) = pair`, `let P { x, .. } = p`: a pattern, up to its `=`.
                    let mut inner = 0;
                    let mut end = i + 1;
                    while let Some(next) = kind(end) {
                        match next {
                            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => inner += 1,
                            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => inner -= 1,
                            TokenKind::Eq | TokenKind::Newline | TokenKind::Semi if inner == 0 => break,
                            _ => {}
                        }
                        if inner < 0 {
                            break;
                        }
                        end += 1;
                    }
                    let mut bound = Bound { tokens, names: Vec::new(), short: &mut short };
                    bound.read(i + 1, end, &mut out);
                    by_pattern.extend(bound.names.iter().map(|(_, token)| token));
                    for (name, token) in bound.names {
                        for_later.push(Waiting { name, token, nest, depth, eq: end });
                    }
                }
            }
            TokenKind::If | TokenKind::Match => head_at.push(nest),
            TokenKind::Loop => {
                head_at.push(nest);
                // `loop x in ...` and `loop i, x in ...`, with `try` before the names or `&` before `x`.
                let depth = scopes.len();
                let mut k = i + 1;
                if matches!(kind(k), Some(TokenKind::Try)) {
                    k += 1;
                }
                let mut found = Vec::new();
                loop {
                    if matches!(kind(k), Some(TokenKind::Amp)) {
                        k += 1;
                    }
                    let Some(name) = ident(k) else { break };
                    found.push((name.to_string(), k));
                    k += 1;
                    if !matches!(kind(k), Some(TokenKind::Comma)) {
                        break;
                    }
                    k += 1;
                }
                if matches!(kind(k), Some(TokenKind::In)) {
                    for (name, token) in found {
                        out[token] = Some(Name::Local(token));
                        for_block.push(Waiting { name, token, nest, depth, eq: 0 });
                    }
                }
            }
            TokenKind::Catch => {
                // `catch |e| { ... }`.
                if matches!(kind(i + 1), Some(TokenKind::Pipe))
                    && let Some(name) = ident(i + 2)
                    && matches!(kind(i + 3), Some(TokenKind::Pipe))
                {
                    out[i + 2] = Some(Name::Local(i + 2));
                    for_block.push(Waiting { name: name.to_string(), token: i + 2, nest, depth: scopes.len(), eq: 0 });
                }
            }
            TokenKind::FatArrow => {
                // A guard's `if` has no block.
                head_at.retain(|&at| at < nest);
                let start = arm_start(tokens, i);
                let end = (start..i).find(|&k| matches!(tokens[k].kind, TokenKind::If)).unwrap_or(i);
                let mut read = Bound { tokens, names: Vec::new(), short: &mut short };
                read.read(start, end, &mut out);
                let bound = read.names;
                by_pattern.extend(bound.iter().map(|(_, token)| token));
                // The guard reads the arm's own bindings.
                for k in end..i {
                    if let TokenKind::Ident(name) = &tokens[k].kind
                        && out[k] != Some(Name::Member)
                        && let Some((_, token)) = bound.iter().find(|(held, _)| held == name)
                    {
                        out[k] = Some(Name::Local(*token));
                    }
                }
                if !bound.is_empty() {
                    let mut body = i + 1;
                    while matches!(kind(body), Some(TokenKind::Newline)) {
                        body += 1;
                    }
                    if matches!(kind(body), Some(TokenKind::LBrace)) {
                        let depth = scopes.len();
                        for (name, token) in bound {
                            for_block.push(Waiting { name, token, nest, depth, eq: 0 });
                        }
                    } else {
                        scopes.push(Scope { names: bound, body: false, arm: Some(nest), record: None, item: false });
                    }
                }
            }
            TokenKind::Ident(name) if out[i].is_none() => {
                let after_dot = i > 0 && matches!(tokens[i - 1].kind, TokenKind::Dot);
                let before_colon = matches!(kind(i + 1), Some(TokenKind::Colon));
                // `test "name" {` and `bench "name" {` have a body as a function has.
                if (name == "test" || name == "bench") && matches!(kind(i + 1), Some(TokenKind::Str(_))) {
                    body_at.push(nest);
                }
                if params_at.last() == Some(&nest) && before_colon && !after_dot {
                    out[i] = Some(Name::Local(i));
                    for_block.push(Waiting { name: name.clone(), token: i, nest: nest - 1, depth: scopes.len(), eq: 0 });
                } else if after_dot || before_colon {
                    out[i] = Some(Name::Member);
                } else {
                    let found = scopes.iter().rev().find_map(|s| s.names.iter().rev().find(|(held, _)| held == name));
                    out[i] = Some(match found {
                        Some((_, token)) => Name::Local(*token),
                        None => Name::Global,
                    });
                    // `P { x: 1, y }`: alone where a field begins.
                    let alone = matches!(kind(i + 1), Some(TokenKind::Comma | TokenKind::RBrace | TokenKind::Newline));
                    if alone && scopes.last().is_some_and(|s| s.record == Some(nest)) {
                        let before = (0..i).rev().find(|&k| !matches!(tokens[k].kind, TokenKind::Newline)).unwrap_or(0);
                        let field = match &tokens[before].kind {
                            TokenKind::LBrace | TokenKind::Comma => true,
                            // On a line of its own, after a field that has ended.
                            _ => before + 1 < i && ends_value(tokens, before),
                        };
                        if field {
                            short.push(i);
                        }
                    }
                }
            }
            // `` `limit` `` in a pattern reads the name.
            TokenKind::Quoted(name) => {
                let found = scopes.iter().rev().find_map(|s| s.names.iter().rev().find(|(held, _)| held == name));
                out[i] = Some(found.map_or(Name::Global, |(_, token)| Name::Local(*token)));
            }
            _ => {}
        }
        i += 1;
    }
    (out, short, scopes, by_pattern)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;

    /// The names of `src`, each identifier with what it is: `x@3` for a local declared by
    /// the third identifier (from 0), `x.` for a member, `x` for a name of the module.
    fn named(src: &str) -> String {
        let tokens = Lexer::new(src, 0, "t.str").tokenize().unwrap();
        let names = resolve(&tokens);
        let idents: Vec<usize> = (0..tokens.len()).filter(|&i| word(&tokens[i]).is_some()).collect();
        let mut out = Vec::new();
        for &i in &idents {
            let (name, _) = word(&tokens[i]).unwrap();
            out.push(match names[i] {
                Some(Name::Local(decl)) => format!("{name}@{}", idents.iter().position(|&k| k == decl).unwrap()),
                Some(Name::Member) => format!("{name}."),
                Some(Name::Global) => name.to_string(),
                None => format!("{name}?"),
            });
        }
        out.join(" ")
    }

    #[test]
    fn two_functions_each_have_their_own_local() {
        let src = "fn a() -> i64 {\n    loop i in 0..3 {\n        show(i)\n    }\n    return 0\n}\n\nfn b() {\n    loop i in 0..3 {\n        show(i)\n    }\n}\n";
        assert_eq!(named(src), "a i64 i@2 show i@2 b i@6 show i@6");
    }

    #[test]
    fn a_local_a_field_and_an_item_of_one_spelling_are_three_names() {
        let src = "type P = { len: i64 }\n\nfn len() -> i64 { return 1 }\n\nfn f(p: P) -> i64 {\n    let len = p.len + len()\n    return len\n}\n";
        assert_eq!(named(src), "P len. i64 len i64 f p@6 P i64 len@9 p@6 len. len len@9");
    }

    #[test]
    fn a_let_is_in_scope_after_its_statement_and_inside_its_block_only() {
        let src = "fn f(x: i64) -> i64 {\n    if x > 0 {\n        let x = x + 1\n        show(x)\n    }\n    return x\n}\n";
        assert_eq!(named(src), "f x@1 i64 i64 x@1 x@5 x@1 show x@5 x@1");
    }

    #[test]
    fn a_let_is_in_scope_for_what_follows_it_on_its_line() {
        // BUG 912.
        let src = "fn f(a: i64) -> i64 { var t: i64 = 0  loop x in b { t += x }  let t = t + 1  if t > 2 { return t }  let (c, d) = g(t)  c.* = d  let e: [2]u8 = e as [2]u8  return e }\n";
        assert_eq!(named(src), "f a@1 i64 i64 t@4 i64 x@6 b t@4 x@6 t@10 t@4 t@10 t@10 c@14 d@15 g t@10 c@14 d@15 e@20 u8 e u8 e@20");
    }

    #[test]
    fn arms_on_one_line_each_bind_their_own() {
        let src = "fn f(o: ?i64, k: i64) -> i64 {\n    let a = match o { v => v null => k }\n    let b = match k { n if n > 0 => g(n) m => m + k }\n    return match k { x => if x > 0 { x } else { k } y => y }\n}\n";
        assert_eq!(named(src), "f o@1 i64 k@3 i64 i64 a@6 o@1 v@8 v@8 k@3 b@11 k@3 n@13 n@13 g n@13 m@17 m@17 k@3 k@3 x@21 x@21 x@21 k@3 y@25 y@25");
    }

    #[test]
    fn a_catch_and_a_match_arm_bind_names_for_their_bodies() {
        let src = "fn f(r: R, o: ?i64) -> i64 {\n    let v = get() catch |e| {\n        return code(e)\n    }\n    let n = match o {\n        null => 0\n        got => got + v\n    }\n    return match r {\n        Shape.Circle(rad) if rad > 0 => rad\n        Square(side) => {\n            side * n\n        }\n        _ => e\n    }\n}\n";
        assert_eq!(
            named(src),
            "f r@1 R o@3 i64 i64 v@6 get e@8 code e@8 n@11 o@3 got@13 got@13 v@6 r@1 Shape Circle. rad@19 rad@19 rad@19 Square side@23 side@23 n@11 _ e"
        );
    }

    #[test]
    fn a_struct_literals_fields_are_members_and_its_values_are_read() {
        let src = "fn f(a: i64) -> P {\n    var b = a\n    let (c, d) = pair(b)\n    return P { a: b, c: d }\n}\n\nextern \"k.dll\" fn g(a: i64) -> i64\nlet a: i64 = 1\n";
        assert_eq!(named(src), "f a@1 i64 P b@4 a@1 c@6 d@7 pair b@4 P a. b@4 c. d@7 g a@16 i64 i64 a i64");
    }

    #[test]
    fn a_field_named_alone_in_a_record_made_is_told_from_a_block() {
        // BUG 634, and 908 after a function's type: each name that stands for a field as well is written with a `!`.
        let marked = |src: &str| {
            let tokens = Lexer::new(src, 0, "t.str").tokenize().unwrap();
            let mut out = src.to_string();
            let mut short = resolve_with_short(&tokens).1;
            short.sort();
            for &i in short.iter().rev() {
                out.insert(tokens[i].span.end(), '!');
            }
            out
        };
        for src in [
            "fn f(a: i64) -> P {\n    return P { a!, b: a, c! }\n}\n",
            "fn f(a: i64) -> P {\n    return m.P[i64] {\n        b: a +\n            a\n        a!\n        c: (a, a)\n    }\n}\n",
            "fn f(a: i64, b: i64) -> i64 {\n    let c = if a { b } else { a }\n    loop a { b }\n    loop x in b { a }\n    return if (P { a! }).a == b { a } else { b }\n}\n",
            "fn f(o: O, a: i64) -> P {\n    return match o {\n        n if n > a => P { a!, b: if a { n } else { a } }\n        _ => P { b: g(a, a), a! }\n    }\n}\n",
            "fn f(n: i64) -> i64 {\n    let g: fn(i64) -> i64 = P { n! }.go\n    var h: ?fn(k: i64) -> P = null\n    let q = P { n! }\n    return g(n)\n}\n",
            "fn f(a: i64) -> i64 {\n    match a { 1 => g(P { a! }), _ => g(a) }\n    let P { x!, y: z } = P { x: a, y: a }\n    return x\n}\n",
        ] {
            assert_eq!(marked(&src.replace('!', "")), src);
        }
        // A type's name is its own, though a `:` follows it.
        assert_eq!(named("type Form: u8 =\n    | A\n\nfn Form.at(f: Form) -> Form { return f }\n"), "Form u8 A Form at. f@5 Form Form f@5");
    }

    #[test]
    fn every_form_of_pattern_binds_its_names() {
        // A text's rest, a row, a list's items and rest, and a name in backticks.
        let src = "fn f(s: str, n: i64, t: i64) {\n    match s {\n        \"GET \" ..path => show(path)\n        ..stem \".str\" => show(stem)\n        \"tag\" ^row => show(row)\n        [first, ..rest] => show(first, rest)\n        `t` | `g` => show(t)\n    }\n}\n";
        assert_eq!(
            named(src),
            "f s@1 str n@3 i64 t@5 i64 s@1 path@8 show path@8 stem@11 show stem@11 row@14 show row@14 first@17 rest@18 show first@17 rest@18 t@5 g show t@5"
        );
        // A record's fields, short and named, a view, a type's arguments; one name on both sides of `|`.
        let src = "fn f(p: P) {\n    match p {\n        m.P { x, inner: Q { y: b, .. }, .. } if x > b => {\n            show(x, b, y)\n        }\n        Pair[i64] { &a, .. } => a.* = 1\n        Shape.Circle(d) | Rect(d, _) => show(d)\n    }\n}\n";
        assert_eq!(
            named(src),
            "f p@1 P p@1 m P. x@6 inner. Q y. b@10 x@6 b@10 show x@6 b@10 y Pair i64 a@19 a@19 Shape Circle. d@23 Rect d@23 _ show d@23"
        );
    }

    #[test]
    fn a_type_parameter_is_a_name_of_its_item() {
        // BUG 852.
        let src = "type Row[T, N: i64] =\n    | One(T)\n    | All([N]T)\n\nup fn Row.at[T](r: *Row[T, 3], i: i64) -> T {\n    let T2 = sizeof(T)\n    return g[T](r, i)\n}\ntest fn N(T: i64) -> i64 { return T }\nfn pick[A: Has[i64], B](a: A) -> B\n{\n    return a as B\n}\nlet A: i64 = 1\n";
        assert_eq!(
            named(src),
            "Row T@1 N@2 i64 One T@1 All N@2 T@1 Row at. T@11 r@12 Row T@11 i@15 i64 T@11 T2@18 sizeof T@11 g T@11 r@12 i@15 test N T@27 i64 i64 T@27 pick A@32 Has i64 B@35 a@36 A@32 B@35 a@36 B@35 A i64"
        );
        let tokens = Lexer::new("fn f[T](x: T) {\n    let y = x\n", 0, "t.str").tokenize().unwrap();
        assert_eq!(in_scope(&tokens), [("y".to_string(), false), ("x".to_string(), false), ("T".to_string(), true)]);
    }

    #[test]
    fn a_function_an_interface_asks_for_is_a_member() {
        // BUG 852.
        let src = "type Tag = interface {\n    fn tag(self, n: i64) -> i64\n    fn on(self, f: fn(*u8) -> u32)\n}\nfn tag(n: i64) -> i64 { return n }\n";
        assert_eq!(named(src), "Tag interface tag. self n@4 i64 i64 on. self f@9 u8 u32 tag n@13 i64 i64 n@13");
    }

    #[test]
    fn a_let_binds_the_names_of_its_pattern() {
        let src = "fn f(p: P, x: i64) {\n    let P { x, name: label, .. } = make(x)\n    var ((a, b), [c, ..rest]) = p\n    show(x, label, name, a, b, c, rest)\n}\n";
        assert_eq!(
            named(src),
            "f p@1 P x@3 i64 P x@6 name. label@8 make x@3 a@11 b@12 c@13 rest@14 p@1 show x@6 label@8 name a@11 b@12 c@13 rest@14"
        );
    }

    #[test]
    fn arms_on_one_line_keep_their_own_names() {
        let src = "fn f(p: P) {\n    match p { P { x: 0, .. } => {} P { &y, .. } => { show(y) } }\n    let n = match p { [] => 0, [one] => one, [a, ..] =>\n        a\n    }\n}\n";
        assert_eq!(named(src), "f p@1 P p@1 P x. P y@7 show y@7 n@10 p@1 one@12 one@12 a@14 a@14");
    }
}
