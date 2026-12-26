//! What a name written in a document is, for all an editor asks: found as a build finds it, by the `use` that
//! brings it in and by the module of its receiver's type, so that of two of one name the right one is shown.

use super::*;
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

/// A function's header: its name, how it reads, and each parameter as it is written there.
pub(super) struct Header {
    pub name: String,
    pub up: bool,
    pub label: String,
    pub params: Vec<String>,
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
    Some(Header { name, up: matches!(item.vis, crate::ast::Visibility::Up), label, params })
}

/// The headers of the functions in `src`. In a text that does not parse, as one being typed does not, each is
/// read by itself.
fn headers(uri: &str, src: &str) -> Vec<Header> {
    let parse = |text: &str| Lexer::new(text, 0, uri).tokenize().ok().and_then(|tokens| Parser::new(tokens, uri).parse_module().ok());
    if let Some(ast) = parse(src) {
        return ast.items.iter().filter_map(header).collect();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for line in src.split_inclusive('\n') {
        let from = start + (line.len() - line.trim_start().len());
        start += line.len();
        let text = &src[from..];
        if !["fn ", "up fn ", "extern ", "up extern "].iter().any(|lead| text.starts_with(lead)) {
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

pub(super) struct Lookup<'d> {
    pub here: Rc<Module>,
    docs: &'d HashMap<String, String>,
    facts: Option<&'d crate::lint::Facts>,
    names: Vec<Option<Name>>,
    read: RefCell<HashMap<String, Rc<Module>>>,
    named: RefCell<HashMap<(String, Vec<String>), Option<Rc<Module>>>>,
    /// What `module_in` found: which file a path is, Windows is asked, and that takes its time.
    files: RefCell<HashMap<std::path::PathBuf, Option<Rc<Module>>>>,
    /// What `named_in` found, by the module, the name and `lifted`: a file asks for the same few many times.
    leads: RefCell<HashMap<(String, String, bool), Option<At>>>,
    /// Where the facts are of the text as it was before an edit: that text's expressions by how they are
    /// written, and where the lines of the text as it is start.
    before: OnceCell<Option<Before<'d>>>,
}

type Before<'d> = (HashMap<&'d str, Vec<&'d (usize, usize, usize)>>, Vec<usize>);

impl<'d> Lookup<'d> {
    pub fn new(uri: &str, src: &str, docs: &'d HashMap<String, String>, facts: Option<&'d crate::lint::Facts>) -> Self {
        let mut out = Lookup { here: Rc::new(module(uri, src.to_string())), docs, facts, names: Vec::new(), read: Default::default(), named: Default::default(), files: Default::default(), leads: Default::default(), before: OnceCell::new() };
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
        let found = self.look_for(from, name, lifted);
        self.leads.borrow_mut().insert(key, found.clone());
        found
    }

    fn look_for(&self, from: &Rc<Module>, name: &str, lifted: bool) -> Option<At> {
        let (mut from, mut name, mut lifted) = (from.clone(), name.to_string(), lifted);
        // From `up use` to `up use`, which go round in a circle only in a program that is wrong.
        for _ in 0..16 {
            if declared_item(&from.tokens, &name).is_some_and(|up| up || !lifted) {
                return Some(At::Item(from, name));
            }
            let by = from.uses.iter().find(|u| u.given == name && (u.up || !lifted))?;
            if let Some(module) = self.module_named(&from, &by.parts) {
                return Some(At::Module(module));
            }
            let (item, path) = by.parts.split_last().filter(|(_, path)| !path.is_empty())?;
            let next = self.module_named(&from, path)?;
            name = item.clone();
            from = next;
            lifted = true;
        }
        None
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

    pub fn kind(&self, from: usize, to: usize) -> Option<&'d crate::lint::Kind> {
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
        let kind = self.kind(from, to).ok_or(())?;
        let home = self.type_of(kind);
        if let Some((module, record)) = &home {
            let whole = format!("{record}.{name}");
            if kind.fields.iter().any(|(field, _)| field == name) || module.functions.iter().any(|f| f.name == whole && self.sees(module, f.up)) {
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
pub(super) fn locals_at_end(uri: &str, src: &str) -> Vec<String> {
    let tokens = Lexer::new(src, 0, uri).tokenize().unwrap_or_default();
    crate::names::in_scope(&tokens)
}
