//! Which name is which, read from a file's tokens: for every identifier, whether it is a
//! local (and which declaration made it), a member written after a `.` or as a field's name,
//! or a name of the module. The language server renames and finds references by this, so
//! that two locals of one spelling, or a local and a field, are not taken for one name.
//!
//! It follows the blocks and the places a local is declared: a function's parameters, `let`
//! and `var`, a `loop`'s variables, a `catch`'s error and a `match` arm's bindings. It has no
//! types: a member is known only by its spelling, and a bare name in a pattern is taken for a
//! binding when it starts with a small letter, as a choice's variants by custom do not.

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
}

/// A declaration waiting for the block it belongs to, or for the end of its statement.
struct Waiting {
    name: String,
    token: usize,
    nest: i32,
    depth: usize,
}

/// What each token names: `Some` for an identifier, `None` for anything else.
pub fn resolve(tokens: &[Token]) -> Vec<Option<Name>> {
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
    let kind = |i: usize| tokens.get(i).map(|t| &t.kind);
    let ident = |i: usize| match kind(i) {
        Some(TokenKind::Ident(name)) => Some(name.as_str()),
        _ => None,
    };
    let in_body = |scopes: &[Scope]| scopes.iter().any(|s| s.body);

    let mut i = 0;
    while i < tokens.len() {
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
                for_block.retain(|w| w.nest < nest);
                nest -= 1;
            }
            TokenKind::Fn => {
                awaiting_params = true;
                body_at.push(nest);
            }
            TokenKind::LBrace => {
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
                scopes.push(Scope { names, body, arm: None });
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
            TokenKind::Newline | TokenKind::Semi | TokenKind::Comma => {
                let ends_statement = !matches!(tokens[i].kind, TokenKind::Comma);
                while scopes.last().is_some_and(|s| s.arm == Some(nest)) {
                    scopes.pop();
                }
                if ends_statement {
                    let depth = scopes.len();
                    let mut k = 0;
                    while k < for_later.len() {
                        if for_later[k].nest == nest && for_later[k].depth == depth {
                            let w = for_later.remove(k);
                            if let Some(scope) = scopes.last_mut() {
                                scope.names.push((w.name, w.token));
                            }
                        } else {
                            k += 1;
                        }
                    }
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
            // A module's own `let`: a name of the module, though a `:` follows it.
            TokenKind::Let | TokenKind::Var if !in_body(&scopes) => {
                if ident(i + 1).is_some() {
                    out[i + 1] = Some(Name::Global);
                }
            }
            TokenKind::Let | TokenKind::Var => {
                let depth = scopes.len();
                if let Some(name) = ident(i + 1) {
                    out[i + 1] = Some(Name::Local(i + 1));
                    for_later.push(Waiting { name: name.to_string(), token: i + 1, nest, depth });
                } else if matches!(kind(i + 1), Some(TokenKind::LParen)) {
                    // `let (a, b) = pair`.
                    let mut k = i + 2;
                    while let Some(name) = ident(k) {
                        out[k] = Some(Name::Local(k));
                        for_later.push(Waiting { name: name.to_string(), token: k, nest, depth });
                        k += 1;
                        if !matches!(kind(k), Some(TokenKind::Comma)) {
                            break;
                        }
                        k += 1;
                    }
                }
            }
            TokenKind::Loop => {
                // `loop x in ...` and `loop i, x in ...`.
                let depth = scopes.len();
                let mut k = i + 1;
                let mut found = Vec::new();
                while let Some(name) = ident(k) {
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
                        for_block.push(Waiting { name, token, nest, depth });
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
                    for_block.push(Waiting { name: name.to_string(), token: i + 2, nest, depth: scopes.len() });
                }
            }
            TokenKind::FatArrow => {
                // The arm's pattern runs back to the start of its line, a guard left out.
                let mut start = i;
                let mut inner = 0;
                while start > 0 {
                    match &tokens[start - 1].kind {
                        TokenKind::RParen => inner += 1,
                        TokenKind::LParen if inner > 0 => inner -= 1,
                        TokenKind::Newline | TokenKind::LBrace | TokenKind::LParen | TokenKind::Semi => break,
                        TokenKind::Comma if inner == 0 => break,
                        _ => {}
                    }
                    start -= 1;
                }
                let end = (start..i).find(|&k| matches!(tokens[k].kind, TokenKind::If)).unwrap_or(i);
                let lone = end == start + 1;
                let mut bound: Vec<(String, usize)> = Vec::new();
                let mut inside = 0;
                for k in start..end {
                    match &tokens[k].kind {
                        TokenKind::LParen => inside += 1,
                        TokenKind::RParen => inside -= 1,
                        TokenKind::Ident(name)
                            if (inside > 0 || lone)
                                && name != "_"
                                && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
                                && !matches!(kind(k + 1), Some(TokenKind::LParen | TokenKind::Dot))
                                && !(k > 0 && matches!(tokens[k - 1].kind, TokenKind::Dot)) =>
                        {
                            out[k] = Some(Name::Local(k));
                            bound.push((name.clone(), k));
                        }
                        _ => {}
                    }
                }
                // The guard reads the arm's own bindings.
                for k in end..i {
                    if let TokenKind::Ident(name) = &tokens[k].kind
                        && !(k > 0 && matches!(tokens[k - 1].kind, TokenKind::Dot))
                        && let Some((_, token)) = bound.iter().find(|(held, _)| held == name)
                    {
                        out[k] = Some(Name::Local(*token));
                    }
                }
                if !bound.is_empty() {
                    if matches!(kind(i + 1), Some(TokenKind::LBrace)) {
                        let depth = scopes.len();
                        for (name, token) in bound {
                            for_block.push(Waiting { name, token, nest, depth });
                        }
                    } else {
                        scopes.push(Scope { names: bound, body: false, arm: Some(nest) });
                    }
                }
            }
            TokenKind::Ident(name) if out[i].is_none() => {
                let after_dot = i > 0 && matches!(tokens[i - 1].kind, TokenKind::Dot);
                let before_colon = matches!(kind(i + 1), Some(TokenKind::Colon));
                // `test "name" {` has a body as a function has.
                if name == "test" && matches!(kind(i + 1), Some(TokenKind::Str(_))) {
                    body_at.push(nest);
                }
                if params_at.last() == Some(&nest) && before_colon && !after_dot {
                    out[i] = Some(Name::Local(i));
                    for_block.push(Waiting { name: name.clone(), token: i, nest: nest - 1, depth: scopes.len() });
                } else if after_dot || before_colon {
                    out[i] = Some(Name::Member);
                } else {
                    let found = scopes.iter().rev().find_map(|s| s.names.iter().rev().find(|(held, _)| held == name));
                    out[i] = Some(match found {
                        Some((_, token)) => Name::Local(*token),
                        None => Name::Global,
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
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
        let idents: Vec<usize> = (0..tokens.len()).filter(|&i| matches!(tokens[i].kind, TokenKind::Ident(_))).collect();
        let mut out = Vec::new();
        for &i in &idents {
            let TokenKind::Ident(name) = &tokens[i].kind else { unreachable!() };
            out.push(match names[i] {
                Some(Name::Local(decl)) => format!("{name}@{}", idents.iter().position(|&k| k == decl).unwrap()),
                Some(Name::Member) => format!("{name}."),
                Some(Name::Global) => name.clone(),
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
}
