//! What a name written in a document is, for all an editor asks: found as a build finds it, by the `use` that
//! brings it in and by the module of its receiver's type, so that of two of one name the right one is shown.

use super::*;
use crate::ast::TypeExprKind;
use crate::lexer::{Token, TokenKind as K};
use crate::names::Name;
use std::cell::{OnceCell, RefCell};
use std::path::Path;
use std::rc::Rc;

/// A `use`: its path, the name it gives here, the token of its last part, and whether that name was given
/// with `as` and whether it is handed on (`up use`).
pub(super) struct Use {
    pub parts: Vec<String>,
    pub given: String,
    pub last: usize,
    pub renamed: bool,
    pub up: bool,
}

pub(super) fn uses(tokens: &[Token]) -> Vec<Use> {
    let kind = |i: usize| tokens.get(i).map(|t| &t.kind);
    let mut out = Vec::new();
    for at in (0..tokens.len()).filter(|&i| matches!(tokens[i].kind, K::Use)) {
        let mut parts: Vec<String> = Vec::new();
        let mut k = at + 1;
        while let Some(K::Ident(part)) = kind(k) {
            parts.push(part.clone());
            if !matches!(kind(k + 1), Some(K::Dot)) {
                break;
            }
            k += 2;
        }
        let Some(last) = parts.last().cloned() else { continue };
        let given = match (kind(k + 1), kind(k + 2)) {
            (Some(K::As), Some(K::Ident(given))) => Some(given.clone()),
            _ => None,
        };
        out.push(Use { renamed: given.is_some(), given: given.unwrap_or(last), parts, last: k, up: at > 0 && matches!(tokens[at - 1].kind, K::Up) });
    }
    out
}

/// The bracket that opens the one closed at `k`, or, from anywhere else, the one `k` is in.
pub(super) fn opened(tokens: &[Token], k: usize) -> Option<usize> {
    let mut nest = usize::from(!matches!(tokens[k].kind, K::RParen | K::RBracket | K::RBrace));
    for at in (0..k + usize::from(nest == 0)).rev() {
        match tokens[at].kind {
            K::RParen | K::RBracket | K::RBrace => nest += 1,
            K::LParen | K::LBracket | K::LBrace => {
                nest -= 1;
                if nest == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Where the value that ends with token `k` begins: `a` in `a.b[i](x).c`.
pub(super) fn value_start(tokens: &[Token], mut k: usize) -> usize {
    let ends = |k: usize| matches!(tokens[k].kind, K::RParen | K::RBracket | K::DotStar) || crate::names::word(&tokens[k]).is_some();
    loop {
        if matches!(tokens[k].kind, K::RParen | K::RBracket | K::RBrace) {
            let Some(open) = opened(tokens, k) else { return k };
            // What is called or indexed, or the type of a record made.
            if open == 0 || !ends(open - 1) {
                return open;
            }
            k = open - 1;
        } else if matches!(tokens[k].kind, K::DotStar) && k > 0 {
            k -= 1;
        } else if k >= 2 && matches!(tokens[k - 1].kind, K::Dot) {
            k -= 2;
        } else {
            return k;
        }
    }
}

/// The type of the record that token `index` is a field's name of, in a record made or taken apart, or in the
/// type itself: its first token and its last, and the bracket the fields are in.
pub(super) fn record_of(tokens: &[Token], index: usize) -> Option<(usize, usize, usize)> {
    let open = opened(tokens, index).filter(|&at| at > 0 && matches!(tokens[at].kind, K::LBrace))?;
    let is_eq = matches!(tokens[open - 1].kind, K::Eq);
    let mut last = open.checked_sub(1 + usize::from(is_eq))?;
    if matches!(tokens[last].kind, K::RBracket) {
        last = opened(tokens, last)?.checked_sub(1)?;
    }
    crate::names::word(&tokens[last])?;
    let first = value_start(tokens, last);
    (!is_eq || first > 0 && matches!(tokens[first - 1].kind, K::Type)).then_some((first, last, open))
}

/// The bracket that closes the one opened at `k`.
pub(super) fn closed(tokens: &[Token], k: usize) -> Option<usize> {
    let mut nest = 0;
    (k..tokens.len()).find(|&at| {
        nest += i32::from(matches!(tokens[at].kind, K::LParen | K::LBracket | K::LBrace)) - i32::from(matches!(tokens[at].kind, K::RParen | K::RBracket | K::RBrace));
        nest == 0
    })
}

/// The value that is matched where token `index` begins an arm's pattern, or one of its `|`: its first token and its last.
pub(super) fn matched_at(tokens: &[Token], index: usize) -> Option<(usize, usize)> {
    let follows = tokens.get(index + 1).is_some_and(|t| matches!(t.kind, K::FatArrow | K::Pipe | K::LParen | K::If));
    if !follows || index == 0 || matches!(tokens[index - 1].kind, K::FatArrow | K::Dot) {
        return None;
    }
    matched_in(tokens, opened(tokens, index)?)
}

/// The same, where a pattern may be written before token `index`, whatever comes after.
pub(super) fn matched_before(tokens: &[Token], index: usize) -> Option<(usize, usize)> {
    let before = (0..index).rev().find(|&k| !matches!(tokens[k].kind, K::Newline))?;
    match tokens[before].kind {
        K::LBrace | K::Comma => {}
        // Of a pattern, and not of what an arm gives, on its line or the next.
        K::Pipe => {
            let ends = tokens[..before].iter().rposition(|t| matches!(t.kind, K::LBrace | K::Comma | K::Newline | K::FatArrow))?;
            let ends = tokens[..=ends].iter().rposition(|t| !matches!(t.kind, K::Newline))?;
            if matches!(tokens[ends].kind, K::FatArrow) {
                return None;
            }
        }
        K::FatArrow => return None,
        _ if before + 1 < index => {}
        _ => return None,
    }
    matched_in(tokens, opened(tokens, index.min(tokens.len() - 1))?)
}

/// The value whose arms are in the braces opened at `open`.
fn matched_in(tokens: &[Token], open: usize) -> Option<(usize, usize)> {
    if !matches!(tokens[open].kind, K::LBrace) {
        return None;
    }
    let mut k = open;
    while k > 0 {
        k -= 1;
        match tokens[k].kind {
            K::Match => return (k + 1 < open).then_some((k + 1, open - 1)),
            K::RParen | K::RBracket | K::RBrace => k = opened(tokens, k)?,
            K::LParen | K::LBracket | K::LBrace | K::Newline | K::FatArrow => return None,
            _ => {}
        }
    }
    None
}

/// The type parameter called `name` of the function or the type that token `index` is in, by the token that declares it.
pub(super) fn type_parameter(tokens: &[Token], index: usize, name: &str) -> Option<usize> {
    let mut nest = 0;
    let mut item = None;
    for (k, t) in tokens[..index].iter().enumerate() {
        match t.kind {
            K::LParen | K::LBracket | K::LBrace => nest += 1,
            K::RParen | K::RBracket | K::RBrace => nest -= 1,
            K::Fn | K::Type if nest == 0 => item = Some(k),
            K::Use | K::Let | K::Var | K::Extern if nest == 0 => item = None,
            _ if nest == 0 && crate::names::word(t).is_some_and(|(n, _)| matches!(n, "test" | "bench")) => item = None,
            _ => {}
        }
    }
    let mut k = item? + 1;
    while crate::names::word(tokens.get(k)?).is_some() && matches!(tokens.get(k + 1)?.kind, K::Dot) {
        k += 2;
    }
    k += 1;
    if !matches!(tokens.get(k)?.kind, K::LBracket) {
        return None;
    }
    let mut nest = 0;
    for at in k..tokens.len() {
        match tokens[at].kind {
            K::LParen | K::LBracket => nest += 1,
            K::RParen | K::RBracket => {
                nest -= 1;
                if nest == 0 {
                    return None;
                }
            }
            _ if nest == 1 && matches!(before(tokens, at), Some(K::LBracket | K::Comma)) && crate::names::word(&tokens[at]).is_some_and(|(n, _)| n == name) => return Some(at),
            _ => {}
        }
    }
    None
}

/// What comes before token `at`, on its line or one above it.
pub(super) fn before(tokens: &[Token], at: usize) -> Option<&K> {
    tokens[..at].iter().rev().map(|t| &t.kind).find(|kind| !matches!(kind, K::Newline))
}

/// What is written from token `at` to the end of its place in a list: `n: i64` in `(m: i64, n: i64)`.
pub(super) fn entry<'s>(src: &'s str, tokens: &[Token], at: usize) -> Option<&'s str> {
    let mut nest = 0;
    let mut end = at;
    for t in &tokens[at..] {
        match t.kind {
            K::LParen | K::LBracket | K::LBrace => nest += 1,
            K::Comma if nest == 0 => break,
            K::RParen | K::RBracket | K::RBrace if nest == 0 => break,
            K::RParen | K::RBracket | K::RBrace => nest -= 1,
            // A list may be written over several lines.
            K::Newline => continue,
            _ => {}
        }
        end = t.span.end();
    }
    src.get(tokens[at].span.start()..end)
}

/// A function's header: its name, how it reads, and each parameter as it is written there.
pub(super) struct Header {
    pub name: String,
    pub up: bool,
    /// One an interface asks for: it is called of a value, and not of the interface.
    pub asked: bool,
    pub label: String,
    pub params: Vec<String>,
}

/// The header of the function `item` is, or of each its interface asks for.
fn headers_of(item: &crate::ast::Item) -> Vec<Header> {
    let up = matches!(item.vis, crate::ast::Visibility::Up);
    match &item.kind {
        ItemKind::TypeDef { name: ty, body: TypeDefBody::Interface(asked), .. } => asked
            .iter()
            .map(|m| {
                let own = m.params.iter().map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)));
                Header { name: format!("{ty}.{}", m.name), up, asked: true, label: asked_signature(ty, m), params: std::iter::once(format!("self: {ty}")).chain(own).collect() }
            })
            .collect(),
        _ => header(item).into_iter().collect(),
    }
}

fn header(item: &crate::ast::Item) -> Option<Header> {
    let (params, variadic) = match &item.kind {
        ItemKind::FnDef { params, .. } => (params, false),
        ItemKind::ExternFn { params, variadic, .. } => (params, *variadic),
        _ => return None,
    };
    let (name, label) = item_signature(item)?;
    let mut params: Vec<String> = params.iter().map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty))).collect();
    if variadic {
        params.push("...".to_string());
    }
    Some(Header { name, up: matches!(item.vis, crate::ast::Visibility::Up), asked: false, label, params })
}

/// The headers of the functions in `src`. In a text that does not parse, as one being typed does not, each is
/// read by itself.
fn headers(uri: &str, src: &str) -> Vec<Header> {
    let parse = |text: &str| Lexer::new(text, 0, uri).tokenize().ok().and_then(|tokens| Parser::new(tokens, uri).parse_module().ok());
    if let Some(ast) = parse(src) {
        return ast.items.iter().flat_map(headers_of).collect();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for line in src.split_inclusive('\n') {
        let from = start + (line.len() - line.trim_start().len());
        start += line.len();
        let text = &src[from..];
        let bare = text.trim_start_matches("test ").trim_start_matches("up ");
        // An interface, to the end of its braces: no other stand in it.
        if bare.starts_with("type ") && line.contains("interface {") {
            let whole = text.split_inclusive('}').next().unwrap_or(text);
            out.extend(parse(&format!("{whole}\n")).iter().flat_map(|ast| &ast.items).flat_map(headers_of));
            continue;
        }
        if !["fn ", "extern "].iter().any(|lead| bare.starts_with(lead)) {
            continue;
        }
        // Up to its body, or, for one that has none, its line's end.
        let mut nest = 0;
        let end = text.bytes().position(|b| {
            nest += i32::from(matches!(b, b'(' | b'[')) - i32::from(matches!(b, b')' | b']'));
            nest == 0 && matches!(b, b'{' | b'\n')
        });
        let head = text[..end.unwrap_or(text.len())].trim_end();
        let whole = if head.contains("extern ") { head.to_string() } else { format!("{head} {{\n}}\n") };
        out.extend(parse(&whole).iter().flat_map(|ast| &ast.items).filter_map(header));
    }
    out
}

/// A document, and what it declares.
pub(super) struct Module {
    pub uri: String,
    pub src: String,
    pub tokens: Vec<Token>,
    pub uses: Vec<Use>,
    pub functions: Vec<Header>,
}

/// What a name leads to: a module, or the item `1` of the module it is declared in.
#[derive(Clone)]
pub(super) enum At {
    Module(Rc<Module>),
    Item(Rc<Module>, String),
}

/// A type the program names: the module that declares it, its name there, and its fields with their types.
type Record = (Rc<Module>, String, Vec<(String, String)>);

/// An import, by the file it is in and the words of its path.
type Import = (String, Vec<String>);

pub(super) struct Lookup<'d> {
    pub here: Rc<Module>,
    docs: &'d HashMap<String, String>,
    facts: Option<&'d crate::lint::Facts>,
    names: Vec<Option<Name>>,
    read: RefCell<HashMap<String, Rc<Module>>>,
    named: RefCell<HashMap<Import, Option<Rc<Module>>>>,
    /// What `module_in` found: which file a path is, Windows is asked, and that takes its time.
    files: RefCell<HashMap<std::path::PathBuf, Option<Rc<Module>>>>,
    /// What `body` read, by the module.
    types: RefCell<HashMap<String, HashMap<String, Rc<TypeDefBody>>>>,
    /// What `named_in` found, by the module, the name and `lifted`: a file asks for the same few many times.
    leads: RefCell<HashMap<(String, String, bool), Option<At>>>,
    /// Where the facts are of the text as it was before an edit: that text's expressions by how they are
    /// written, and where the lines of the text as it is start.
    before: OnceCell<Option<Before<'d>>>,
}

type Before<'d> = (HashMap<&'d str, Vec<&'d (usize, usize, usize)>>, Vec<usize>);

impl<'d> Lookup<'d> {
    pub fn new(uri: &str, src: &str, docs: &'d HashMap<String, String>, facts: Option<&'d crate::lint::Facts>) -> Self {
        let mut out = Lookup { here: Rc::new(module(uri, src.to_string())), docs, facts, names: Vec::new(), read: Default::default(), named: Default::default(), files: Default::default(), leads: Default::default(), types: Default::default(), before: OnceCell::new() };
        out.names = crate::names::resolve(&out.here.tokens);
        out.read.borrow_mut().insert(uri.to_string(), out.here.clone());
        out
    }

    fn module(&self, uri: &str, src: impl FnOnce() -> Option<String>) -> Option<Rc<Module>> {
        if let Some(known) = self.read.borrow().get(uri) {
            return Some(known.clone());
        }
        let made = Rc::new(module(uri, src()?));
        self.read.borrow_mut().insert(uri.to_string(), made.clone());
        Some(made)
    }

    /// The module `parts` names from `from`, if it names one.
    fn module_named(&self, from: &Module, parts: &[String]) -> Option<Rc<Module>> {
        let key = (from.uri.clone(), parts.to_vec());
        if let Some(known) = self.named.borrow().get(&key) {
            return known.clone();
        }
        let found = module_document(buffer_path(&from.uri).as_deref(), parts, self.docs).and_then(|(uri, text)| self.module(&uri, || Some(text)));
        self.named.borrow_mut().insert(key, found.clone());
        found
    }

    /// The module in the file at `path`: as it stands in the editor, if it is open.
    fn module_in(&self, path: &Path) -> Option<Rc<Module>> {
        if let Some(known) = self.files.borrow().get(path) {
            return known.clone();
        }
        let found = self.open_or_read(path);
        self.files.borrow_mut().insert(path.to_path_buf(), found.clone());
        found
    }

    fn open_or_read(&self, path: &Path) -> Option<Rc<Module>> {
        let path = identity_or_self(path);
        let is_it = |uri: &str| buffer_path(uri).is_some_and(|p| identity_or_self(&p) == path);
        if is_it(&self.here.uri) {
            return Some(self.here.clone());
        }
        match self.docs.iter().find(|(uri, _)| is_it(uri)) {
            Some((uri, text)) => self.module(uri, || Some(text.clone())),
            None => self.module(&path_uri(&path), || std::fs::read_to_string(&path).ok()),
        }
    }

    /// What `name` is in `from`: with `lifted`, to a module that uses it.
    pub fn named_in(&self, from: &Rc<Module>, name: &str, lifted: bool) -> Option<At> {
        let key = (from.uri.clone(), name.to_string(), lifted);
        if let Some(known) = self.leads.borrow().get(&key) {
            return known.clone();
        }
        let found = self.look_for(from, name, lifted, 8);
        self.leads.borrow_mut().insert(key, found.clone());
        found
    }

    /// The same, from `up use` to `up use` at most `deep` times: they go round in a circle only in a program
    /// that is wrong.
    fn look_for(&self, from: &Rc<Module>, name: &str, lifted: bool, deep: usize) -> Option<At> {
        if deep == 0 {
            return None;
        }
        if declared_item(&from.tokens, name).is_some_and(|up| up || !lifted) {
            return Some(At::Item(from.clone(), name.to_string()));
        }
        if let Some(by) = from.uses.iter().find(|u| u.given == name && (u.up || !lifted)) {
            if let Some(module) = self.module_named(from, &by.parts) {
                return Some(At::Module(module));
            }
            let (item, path) = by.parts.split_last().filter(|(_, path)| !path.is_empty())?;
            return self.look_for(&self.module_named(from, path)?, item, true, deep - 1);
        }
        // `up use a.b`, of a module, hands on all that `b` lifts.
        let mut whole = from.uses.iter().filter(|u| u.up && lifted);
        whole.find_map(|u| self.look_for(&self.module_named(from, &u.parts)?, name, true, deep - 1))
    }

    /// Whether the name written at `at` is a local.
    pub fn is_local(&self, at: usize) -> bool {
        let index = self.here.tokens.partition_point(|t| t.span.start() < at);
        self.here.tokens.get(index).is_some_and(|t| t.span.start() == at) && matches!(self.names[index], Some(Name::Local(_)))
    }

    /// What the names `from..to` with dots between them lead to, when they are no value: `m`, `Type`, `m.Type`.
    pub fn path_at(&self, from: usize, to: usize) -> Option<At> {
        if self.is_local(from) {
            return None;
        }
        let mut parts = self.here.src.get(from..to)?.split('.').map(str::trim);
        let first = self.named_in(&self.here, parts.next()?, false)?;
        parts.try_fold(first, |at, part| match at {
            At::Module(module) => self.named_in(&module, part, true),
            At::Item(..) => None,
        })
    }

    /// Where the value that ends at `end` begins; by its letters alone in a text that does not lex.
    pub fn receiver(&self, end: usize) -> usize {
        let tokens = &self.here.tokens;
        match tokens.partition_point(|t| t.span.end() < end) {
            last if tokens.get(last).is_some_and(|t| t.span.end() == end) => tokens[value_start(tokens, last)].span.start(),
            _ => chain_start(self.here.src.as_bytes(), end),
        }
    }

    /// The type written where the name at `from..to` is declared, `m: *Tree[K, V]`, or the field that a chain
    /// of them ends with, `m.root`, if that is one with members of its own.
    fn declared(&self, from: usize, to: usize) -> Option<(Rc<Module>, String)> {
        let tokens = &self.here.tokens;
        let index = tokens.partition_point(|t| t.span.start() < from);
        tokens.get(index).filter(|t| t.span.start() == from)?;
        let end = index + tokens[index..].iter().position(|t| t.span.end() == to)?;
        if end > index {
            let field = crate::names::word(&tokens[end])?.0;
            let before = end.checked_sub(2).filter(|&k| k >= index && matches!(tokens[k + 1].kind, K::Dot))?;
            let (module, ty) = self.declared(from, tokens[before].span.end())?;
            let body = self.body(&module, &ty)?;
            let TypeDefBody::Struct { fields, .. } = &*body else { return None };
            let mut of = &fields.iter().find(|f| f.name == field)?.ty;
            while let TypeExprKind::Ptr(to) = &of.kind {
                of = to;
            }
            let TypeExprKind::Named { module: by, name, .. } = &of.kind else { return None };
            return self.with_members(match by {
                None => self.named_in(&module, name, false)?,
                Some(by) => match self.named_in(&module, by, false)? {
                    At::Module(other) => self.named_in(&other, name, true)?,
                    At::Item(..) => return None,
                },
            });
        }
        let Some(Name::Local(by)) = self.names[index] else { return None };
        if !matches!(tokens.get(by + 1)?.kind, K::Colon) {
            return None;
        }
        let first = (by + 2..tokens.len()).find(|&k| !matches!(tokens[k].kind, K::Star))?;
        let mut last = first;
        while matches!(tokens.get(last + 1)?.kind, K::Dot) {
            last += 2;
        }
        crate::names::word(tokens.get(last)?)?;
        self.with_members(self.path_at(tokens[first].span.start(), tokens[last].span.end())?)
    }

    /// The type `at` is, if it is a record, a choice or an interface.
    fn with_members(&self, at: At) -> Option<(Rc<Module>, String)> {
        match at {
            At::Item(module, item) => matches!(*self.body(&module, &item)?, TypeDefBody::Struct { .. } | TypeDefBody::Union(..) | TypeDefBody::Interface(_)).then_some((module, item)),
            At::Module(_) => None,
        }
    }

    /// What `ty` of `module` is made of. While a line is being typed its text does not parse: as it was when it
    /// last did.
    pub fn body(&self, module: &Module, ty: &str) -> Option<Rc<TypeDefBody>> {
        let mut types = self.types.borrow_mut();
        let of_module = types.entry(module.uri.clone()).or_insert_with(|| {
            let text = self.facts.filter(|_| module.uri == self.here.uri).map_or(module.src.as_str(), |f| f.src.as_str());
            let ast = Lexer::new(text, 0, &module.uri).tokenize().and_then(|tokens| Parser::new(tokens, &module.uri).parse_module());
            let items = ast.map(|ast| ast.items).unwrap_or_default();
            items.into_iter().filter_map(|item| if let ItemKind::TypeDef { name, body, .. } = item.kind { Some((name, Rc::new(body))) } else { None }).collect()
        });
        of_module.get(ty).cloned()
    }

    /// The type of the value at `from..to`, where the program names it. As it is written where the value is declared, and otherwise as the last check has it.
    pub fn record(&self, from: usize, to: usize) -> Option<Record> {
        let checked = self.kind(from, to).and_then(|kind| self.type_of(kind).map(|(module, name)| (module, name, kind.fields.clone())));
        match self.declared(from, to) {
            Some((module, name)) if !checked.as_ref().is_some_and(|c| c.0.uri == module.uri && c.1 == name) => {
                let fields = match self.body(&module, &name).as_deref() {
                    Some(TypeDefBody::Struct { fields, .. }) => fields.iter().map(|f| (f.name.clone(), format_type_expr(&f.ty))).collect(),
                    _ => Vec::new(),
                };
                Some((module, name, fields))
            }
            _ => checked,
        }
    }

    pub fn kind(&self, from: usize, to: usize) -> Option<&'d crate::lint::Kind> {
        // Brackets around the whole of it are no part of the value.
        let tokens = &self.here.tokens;
        let first = tokens.partition_point(|t| t.span.start() < from);
        if tokens.get(first).is_some_and(|t| t.span.start() == from && matches!(t.kind, K::LParen))
            && let Some(last) = closed(tokens, first).filter(|&last| last > first + 1 && tokens[last].span.end() == to)
        {
            return self.kind(tokens[first + 1].span.start(), tokens[last - 1].span.end());
        }
        let facts = self.facts?;
        let text = self.here.src.get(from..to).filter(|t| !t.is_empty())?;
        let before = self.before.get_or_init(|| {
            (facts.src != self.here.src).then(|| {
                let mut written: HashMap<&str, Vec<_>> = HashMap::default();
                for e in &facts.exprs {
                    if let Some(text) = facts.src.get(e.0..e.1) {
                        written.entry(text).or_default().push(e);
                    }
                }
                (written, Lines::of(&self.here.src).starts)
            })
        });
        // As `kind_of` finds it.
        let Some((written, starts)) = before else { return kind_at(facts, from, to) };
        let line = starts.partition_point(|&start| start <= from) - 1;
        written.get(text)?.iter().min_by_key(|e| facts.line_of(e.0).abs_diff(line)).map(|e| &facts.kinds[e.2])
    }

    /// The type a value is of, where the program names it: the module that declares it, and its name there.
    pub fn type_of(&self, kind: &crate::lint::Kind) -> Option<(Rc<Module>, String)> {
        Some((self.module_in(kind.home.as_ref()?)?, kind.record.clone()?))
    }

    /// Whether code here may name what `module` declares, `up` or not.
    pub fn sees(&self, module: &Module, up: bool) -> bool {
        up || module.uri == self.here.uri
    }

    /// The member `name` of the value or the type written at `from..to`: the module that declares it, its name
    /// there, and whether the value itself is the first thing it is given. `Err` when what is before the dot is
    /// not known.
    pub fn member(&self, from: usize, to: usize, name: &str) -> Result<Option<(Rc<Module>, String, bool)>, ()> {
        let of_item = |at: Option<At>, given: bool| match at {
            Some(At::Item(module, item)) => Some((module, item, given)),
            _ => None,
        };
        match self.path_at(from, to) {
            Some(At::Module(module)) => return Ok(of_item(self.named_in(&module, name, true), false)),
            Some(At::Item(module, item)) if self.is_type(&module, &item) => return Ok(Some((module, format!("{item}.{name}"), false))),
            _ => {}
        }
        let home = self.record(from, to);
        if home.is_none() && self.kind(from, to).is_none() {
            return Err(());
        }
        if let Some((module, record, fields)) = &home {
            let whole = format!("{record}.{name}");
            if fields.iter().any(|(field, _)| field == name) || module.functions.iter().any(|f| f.name == whole && self.sees(module, f.up)) {
                return Ok(Some((module.clone(), whole, true)));
            }
        }
        // A function that takes it first: one this module names, or one beside the type.
        Ok(of_item(self.named_in(&self.here, name, false).or_else(|| self.named_in(&home?.0, name, true)), true))
    }

    pub fn is_type(&self, module: &Module, name: &str) -> bool {
        module.tokens.windows(2).any(|w| matches!((&w[0].kind, &w[1].kind), (K::Type, K::Ident(n)) if n == name))
    }

    /// The function called `name` at `start`, with what is before its `.`, if anything is: its module, which of
    /// that module's it is, and how many of its parameters come before the first in the brackets.
    pub fn called(&self, name: &str, start: usize, receiver: Option<(usize, usize)>) -> Option<(Rc<Module>, usize, usize)> {
        let header = |module: Rc<Module>, name: &str, passed: usize| {
            let index = module.functions.iter().position(|f| f.name == name && self.sees(&module, f.up))?;
            Some((module, index, passed))
        };
        let open = || {
            let mut uris: Vec<&String> = self.docs.keys().filter(|uri| **uri != self.here.uri).collect();
            uris.sort();
            uris.into_iter().filter_map(|uri| self.module(uri, || Some(self.docs[uri].clone())))
        };
        let Some((from, to)) = receiver else {
            if self.is_local(start) {
                return None;
            }
            return match self.named_in(&self.here, name, false) {
                Some(At::Item(module, item)) => header(module, &item, 0),
                Some(At::Module(_)) => None,
                // One that no `use` brings in yet; or this text does not lex.
                None => std::iter::once(self.here.clone()).chain(open()).find_map(|module| header(module, name, 0)),
            };
        };
        match self.member(from, to, name) {
            Ok(found) => found.and_then(|(module, whole, given)| header(module, &whole, usize::from(given))),
            // Of a value whose type is not known: the one method of that name, if there is one.
            Err(()) => {
                let mut found = None;
                for module in std::iter::once(self.here.clone()).chain(open()) {
                    for (index, f) in module.functions.iter().enumerate() {
                        if f.name.rsplit_once('.').is_some_and(|(_, last)| last == name) && self.sees(&module, f.up) && found.replace((module.clone(), index, 1)).is_some() {
                            return None;
                        }
                    }
                }
                found
            }
        }
    }
}

fn module(uri: &str, src: String) -> Module {
    let tokens = Lexer::new(&src, 0, uri).tokenize().unwrap_or_default();
    Module { uri: uri.to_string(), uses: uses(&tokens), functions: headers(uri, &src), tokens, src }
}

/// The names in scope at the end of `src`, the innermost first: what may be read where it stops.
pub(super) fn locals_at_end(uri: &str, src: &str) -> Vec<(String, bool)> {
    let tokens = Lexer::new(src, 0, uri).tokenize().unwrap_or_default();
    crate::names::in_scope(&tokens)
}
