//! `strata lint`'s hints: an `snode` wrapper declaration order does not need, a cast to the type a
//! value already has, a `catch` that only returns the error, which is `try`, a list of type arguments
//! that says what is told without it, and what a `match` says
//! more plainly than what was written, or less (`patterns`). A hint has a fix, or there is none.
mod patterns;

use std::cell::{Cell, RefCell};
use crate::quick::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::ast::{ItemKind, TypeDefBody};
use crate::diag::{Diagnostic, Errors, Span};
use crate::lexer::{Lexer, Token, TokenKind};
use crate::module::{ModuleId, ModuleLoader};
use crate::sema::Sema;

pub const CODE: &str = "redundant_snode";
pub const MESSAGE: &str = "The snode wrapper is unnecessary for declaration order.";
pub const CAST_CODE: &str = "redundant_cast";
pub const CAST_MESSAGE: &str = "The value already has the type it is cast to.";
pub const TRY_CODE: &str = "catch_is_try";
pub const TRY_MESSAGE: &str = "A catch that only returns the error is `try`.";
pub const LIST_CODE: &str = "redundant_types";
pub const LIST_MESSAGE: &str = "The type arguments are what the arguments or the place say already.";
pub const EQ_CODE: &str = "match_is_eq";
pub const EQ_MESSAGE: &str = "A match on one value that carries nothing is a test with `==`.";
pub const CHAIN_CODE: &str = "chain_is_match";
pub const CHAIN_MESSAGE: &str = "Three or more tests of one thing with `==` are a `match`.";
pub const ARMS_CODE: &str = "same_arms";
pub const ARMS_MESSAGE: &str = "Arms that do the same are one arm, joined with `|`.";
pub const TEST_CODE: &str = "test_in_pattern";
pub const TEST_MESSAGE: &str = "A test of a name just bound can stand in the pattern.";

#[derive(Clone)]
pub struct Hint {
    pub code: &'static str,
    /// What the hint is about: the group's name, the type cast to, `catch`, or the value, the pattern
    /// or the name a `match` or a test is about.
    pub name: String,
    pub message: &'static str,
    /// The quick fix's title in an editor.
    pub fix: &'static str,
    pub span: Span,
    /// The fix: each range of the source replaced by its text, in order, none overlapping.
    pub edits: Vec<(Range<usize>, String)>,
}

/// What `Sema` finds while checking the entry module, for `lint_buffer` to confirm in the source.
pub(crate) enum Found {
    /// `operand as T` whose operand already has the type `ty`: the cast's span and where the
    /// operand ends.
    Cast { span: Span, operand_end: usize, ty: String },
    /// `operand catch |e| { return err(e) }`, in a function whose error type is `e`'s.
    Catch { span: Span, operand: Span },
    /// A call or a record whose list of type arguments, `first` the first of them, may be left out.
    List { span: Span, first: Span },
    /// `match on { value => ...  _ => ... }`, the two arms `one` and `rest`; `loose` where `on` is to
    /// stand in parentheses before `==`.
    IsEq { span: Span, on: Span, loose: bool, value: Word, one: Span, rest: Span },
    /// `if on == A { } else if on == B || on == C { } else { }`: what each condition compares with, and
    /// whether the last block is one statement or value, if there is a last.
    Chain { span: Span, on: Span, links: Vec<Link>, last: Option<bool> },
    /// The arms of a `match`.
    Arms(Vec<ArmFacts>),
    /// An arm whose `test`, `parts` joined by `&&`, has some that say what a name it binds is equal to:
    /// its guard, or the condition of the `if` that is all it does, whose block is `inner`.
    Tested { arm: Span, test: Span, parts: usize, tests: Vec<Tested>, inner: Option<Span> },
}

/// A value as a fix writes it.
pub(crate) enum Word {
    /// As it is written here.
    As(Span),
    Text(String),
}

pub(crate) struct Link {
    pub words: Vec<Word>,
    /// Its block is one statement, or one value.
    pub one: bool,
}

/// What a test of a bound name says.
pub(crate) struct Tested {
    /// Which of the parts of the whole test it is.
    pub part: usize,
    pub name: String,
    /// Where the pattern binds the name, and whether that is a record's field by its name alone.
    pub at: Span,
    pub short: bool,
    pub value: Word,
}

pub(crate) struct ArmFacts {
    pub span: Span,
    pub guarded: bool,
    /// It takes whatever comes.
    pub any: bool,
    pub heads: Vec<Head>,
    /// The names it binds, each with its type.
    pub binds: Vec<(String, String)>,
}

/// What a pattern asks of the whole value.
pub(crate) enum Head {
    Null,
    Tag(i64),
    /// A number from the first to the last.
    Values(i128, i128),
    /// Something not told apart here.
    Any,
}

impl Head {
    /// Whether no value is both.
    pub fn apart(&self, other: &Head) -> bool {
        match (self, other) {
            (Head::Tag(a), Head::Tag(b)) => a != b,
            (Head::Values(a, b), Head::Values(x, y)) => b < x || y < a,
            (Head::Null, Head::Tag(_) | Head::Values(..)) | (Head::Tag(_) | Head::Values(..), Head::Null) => true,
            _ => false,
        }
    }
}

pub(crate) struct GroupUses {
    /// The file being linted, and its tests, which are a module of their own.
    file: ModuleId,
    tests: ModuleId,
    // Each member is visible early only from its own group's start to its declaration.
    early: HashMap<String, Vec<(Range<usize>, usize)>>,
    needed: Vec<Cell<bool>>,
    found: RefCell<Vec<Found>>,
    /// Each expression of the module as it was checked: where it is and its type.
    typed: RefCell<Vec<(Span, crate::types::Ty)>>,
    /// The module that declares each type.
    pub(crate) homes: RefCell<HashMap<crate::types::Ty, ModuleId>>,
    /// Where the module's text has the word `match` or `if`: the checker makes some of its own.
    written: HashSet<usize>,
}

/// What a check without an error learned of a document, kept by the language server to
/// answer hover, definition and completion from the checked program (BUG 352).
pub(crate) struct Facts {
    /// The text that was checked.
    pub src: String,
    /// Where each line of it starts.
    pub lines: Vec<usize>,
    /// Each expression: its start, its end, and which of `kinds` it is. In the order of
    /// their starts, the longer of two that start together first.
    pub exprs: Vec<(usize, usize, usize)>,
    pub kinds: Vec<Kind>,
    /// The program's files, the libraries' included: where a method, a field or another
    /// module's item is declared.
    pub files: Vec<PathBuf>,
    /// What the program was loaded from, as a build records it: each file read with the hash
    /// of its contents, and each place an import was looked for and not found. Loading it
    /// again gives the same program while these hold.
    pub inputs: crate::module::Inputs,
}

/// A type an expression has.
pub(crate) struct Kind {
    /// As an error writes it: `*Vec[i64]`.
    pub text: String,
    /// The record, choice or interface it is, or points at, without its type arguments:
    /// `Vec`. Its methods are declared `fn Vec.name`.
    pub record: Option<String>,
    /// The file of the module that declares it, where its methods are too.
    pub home: Option<PathBuf>,
    /// A record's fields, each with its type.
    pub fields: Vec<(String, String)>,
}

impl Facts {
    /// The line an offset of the checked text is on.
    pub fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|&s| s <= at).saturating_sub(1)
    }

    fn new(src: &str, mut typed: Vec<(Span, crate::types::Ty)>, types: &crate::types::TypeTable, homes: &HashMap<crate::types::Ty, ModuleId>, files: Vec<PathBuf>, inputs: crate::module::Inputs) -> Self {
        use crate::types::Ty;
        // An expression checked more than once (a generic function's, an argument tried
        // twice) is what its last check made it.
        typed.reverse();
        let mut seen = HashSet::default();
        typed.retain(|(span, _)| span.end() > span.start() && span.end() <= src.len() && seen.insert((span.start(), span.end())));
        typed.sort_by_key(|(span, _)| (span.start(), std::cmp::Reverse(span.end())));
        let mut kinds: Vec<Kind> = Vec::new();
        // By what it is called and the module it is from: two modules may each have a type of one name.
        let mut known: HashMap<(String, Option<ModuleId>), usize> = HashMap::default();
        let mut exprs = Vec::with_capacity(typed.len());
        for (span, ty) in &typed {
            let text = types.display_ty(ty);
            let mut inner = ty;
            while let Ty::Ptr(to) = inner {
                inner = to;
            }
            let home = homes.get(inner).copied();
            let index = *known.entry((text.clone(), home)).or_insert_with(|| {
                let one = matches!(ty, Ty::Ptr(to) if std::ptr::eq(inner, &**to));
                let bare = |name: &str| name.split('[').next().unwrap_or(name).to_string();
                // An array's length, and the letters that name its elements (`sema`'s `LETTERS`); a
                // slice's row and length.
                let of_items = |items: &Ty| match items {
                    Ty::Slice(elem) => vec![("ptr".to_string(), format!("^{}", types.display_ty(elem))), ("len".to_string(), "i64".to_string())],
                    Ty::Array { elem, len } => {
                        let letters = if elem.base().is_numeric() && (2..=4).contains(len) { *len } else { 0 };
                        let named = crate::sema::LETTERS.iter().flat_map(|set| &set[..letters]).map(|l| ((*l as char).to_string(), types.display_ty(elem)));
                        std::iter::once(("len".to_string(), "i64".to_string())).chain(named).collect()
                    }
                    _ => Vec::new(),
                };
                let (record, fields) = match inner {
                    // `str` is no module's to declare.
                    Ty::Distinct(crate::types::STR, base) => (None, of_items(base.base())),
                    Ty::Distinct(id, base) => (Some(bare(&types.distincts[*id])), of_items(base.base())),
                    Ty::Array { .. } if one || std::ptr::eq(inner, ty) => (None, of_items(inner)),
                    Ty::Struct(id) => {
                        let def = &types.structs[*id];
                        (Some(bare(&def.name)), def.fields.iter().map(|f| (f.name.clone(), types.display_ty(&f.ty))).collect())
                    }
                    Ty::Union(id) => (Some(bare(&types.unions[*id].name)), Vec::new()),
                    Ty::Interface(id) => (Some(bare(&types.interfaces[*id].name)), Vec::new()),
                    Ty::Slice(_) => (None, of_items(inner)),
                    _ => (None, Vec::new()),
                };
                kinds.push(Kind { text, record, home: home.and_then(|m| files.get(m).cloned()), fields });
                kinds.len() - 1
            });
            exprs.push((span.start(), span.end(), index));
        }
        let lines = std::iter::once(0).chain(src.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1)).collect();
        Facts { src: src.to_string(), lines, exprs, kinds, files, inputs }
    }
}

impl GroupUses {
    /// Whether `module` is of the file being linted.
    pub(crate) fn is_of(&self, module: ModuleId) -> bool {
        module == self.file || module == self.tests
    }

    pub(crate) fn reference(&self, module: ModuleId, span: Span, name: &str) {
        if self.is_of(module)
            && let Some(entries) = self.early.get(name) {
                for (early, group) in entries {
                    if early.contains(&span.start()) {
                        self.needed[*group].set(true);
                    }
                }
            }
    }

    /// Note the type of an expression of `module`, kept only for the file being linted.
    pub(crate) fn typed(&self, module: ModuleId, span: Span, ty: &crate::types::Ty) {
        if self.is_of(module) {
            self.typed.borrow_mut().push((span, ty.clone()));
        }
    }

    /// Whether the `match` or `if` at `span` of `module` is one written in the file being linted.
    pub(crate) fn reads(&self, module: ModuleId, span: Span) -> bool {
        self.is_of(module) && self.written.contains(&span.start())
    }

    /// The type of the expression at `span`, checked not long ago.
    pub(crate) fn type_at(&self, span: Span) -> Option<crate::types::Ty> {
        self.typed.borrow().iter().rev().find(|t| t.0 == span).map(|t| t.1.clone())
    }

    /// Note a hint found in `module`, kept only for the file being linted.
    pub(crate) fn note(&self, module: ModuleId, found: Found) {
        if self.is_of(module) {
            self.found.borrow_mut().push(found);
        }
    }
}

pub fn lint_source(path: &Path, src: &str) -> Result<Vec<Hint>, Errors> {
    // Parsing recurses once per level of nesting; it gets the stack a build gets.
    crate::stack::with_room(|| lint_source_here(path, src))
}

fn lint_source_here(path: &Path, src: &str) -> Result<Vec<Hint>, Errors> {
    lint_buffer(path, src, HashMap::default())
}

pub(crate) fn lint_buffer(
    path: &Path,
    src: &str,
    buffers: HashMap<PathBuf, &str>,
) -> Result<Vec<Hint>, Errors> {
    check_buffer(path, src, buffers).map(|checked| checked.hints)
}

/// What checking a file finds when it has no error: its hints, and the checker's warnings.
pub(crate) struct Checked {
    pub hints: Vec<Hint>,
    pub warnings: Vec<Diagnostic>,
    pub facts: Facts,
}

/// Check the file at `path`, whose text is `src`, with its imports and `buffers` (an editor's
/// unsaved files, read in place of the files at their paths): the errors, or its hints and
/// warnings. Its tests are checked too.
pub(crate) fn check_buffer(
    path: &Path,
    src: &str,
    buffers: HashMap<PathBuf, &str>,
) -> Result<Checked, Errors> {
    let file = path.display().to_string();
    // The tokens are for the hints below; the loader parses the text, once.
    let tokens = Lexer::new(src, 0, &file).tokenize()?;
    let path = crate::locate::identity(path).unwrap_or_else(|_| path.to_owned());
    let libraries = crate::project::libraries_for(&path).map_err(|message| Diagnostic::new(crate::diag::Span::default(), file.clone(), message))?;
    let loader = ModuleLoader::with_libraries(&path, libraries).with_tests();
    let loader = match crate::project::import_root_for(&path) {
        Some(root) => loader.with_root(root),
        None => loader,
    };
    // Read by the loader as any other file is, from the text given, so it sees what the
    // module needs loaded for it (`std.reflect` for a `type_info`).
    let mut buffers = buffers;
    buffers.insert(path.clone(), src);
    let program = loader.with_buffers(buffers).load_entry(&path, None)?;
    let tests = program.entry_id;
    let file = program.modules[tests].tests_of.expect("the tests are of the file");
    let ast = &program.modules[file].ast;
    let mut uses = GroupUses {
        file,
        tests,
        early: HashMap::default(),
        needed: vec![Cell::new(false); ast.snodes.len()],
        found: RefCell::new(Vec::new()),
        typed: RefCell::new(Vec::new()),
        homes: RefCell::default(),
        written: tokens.iter().filter(|t| matches!(t.kind, TokenKind::Match | TokenKind::If)).map(|t| t.span.start()).collect(),
    };
    let files: Vec<PathBuf> = program.modules.iter().map(|m| m.path.clone()).collect();
    let inputs = program.inputs.clone();
    let mut hints = Vec::new();
    let interface_methods: HashSet<&str> = program
        .modules
        .iter()
        .flat_map(|m| &m.ast.items)
        .filter_map(|item| match &item.kind {
            ItemKind::TypeDef {
                body: TypeDefBody::Interface(methods),
                ..
            } => Some(methods),
            _ => None,
        })
        .flatten()
        .map(|method| method.name.as_str())
        .collect();
    for (index, group) in ast.snodes.iter().enumerate() {
        let mut later = HashSet::default();
        for item in ast.items[group.members.clone()].iter().rev() {
            let ItemKind::FnDef {
                name, type_params, ..
            } = &item.kind
            else {
                unreachable!()
            };
            uses.early
                .entry(name.clone())
                .or_default()
                .push((group.span.start()..item.span.start(), index));
            // Templates can be instantiated by another module with types we have never seen.
            // Retain the wrapper if a future instantiation could resolve a later member,
            // including an implicit interface method.
            if !type_params.is_empty() && !later.is_empty() {
                let member = tokens_in(&tokens, item.span);
                if !later.is_disjoint(&interface_methods)
                    || member.iter().any(
                        |t| matches!(&t.kind, TokenKind::Ident(n) if later.contains(n.as_str())),
                    )
                {
                    uses.needed[index].set(true);
                }
            }
            later.insert(name.as_str());
        }
        let header = tokens_in(&tokens, group.span);
        let open = header.iter().find(|t| t.kind == TokenKind::LBrace).unwrap();
        let close = header.last().unwrap();
        let delimiters = [header[0].span, group.name_span, open.span, close.span];
        hints.push(Hint {
            code: CODE,
            name: group.name.clone(),
            message: MESSAGE,
            fix: "Remove the snode wrapper",
            span: group.name_span,
            edits: wrapper_deletions(src, &delimiters).into_iter().map(|r| (r, String::new())).collect(),
        });
    }
    let (warnings, types) = Sema::analyze_lints(program, &uses)?;
    let facts = Facts::new(src, std::mem::take(&mut *uses.typed.borrow_mut()), &types, &uses.homes.borrow(), files, inputs);
    let mut hints: Vec<Hint> = hints
        .into_iter()
        .zip(uses.needed)
        .filter_map(|(hint, used)| (!used.get()).then_some(hint))
        .collect();
    // An expression may be checked more than once (an argument tried against overloads of an
    // inference, say): one hint each.
    let mut seen = HashSet::default();
    let source = patterns::Source { src, tokens: &tokens };
    for found in uses.found.into_inner() {
        match found {
            Found::Cast { span, operand_end, ty } => {
                // Only a cast written as one: the checker makes casts of its own.
                let operand_end = source.closed(operand_end);
                let written = src.get(operand_end..span.end()).is_some_and(|t| t.trim_start().starts_with("as"));
                if written && seen.insert((CAST_CODE, span.start())) {
                    hints.push(Hint {
                        code: CAST_CODE,
                        name: ty,
                        message: CAST_MESSAGE,
                        fix: "Remove the cast",
                        span,
                        edits: vec![(operand_end..span.end(), String::new())],
                    });
                }
            }
            Found::Catch { span, operand } => {
                let end = source.closed(operand.end());
                let handler = src.get(end..span.end()).unwrap_or("");
                if handler.trim_start().starts_with("catch") && seen.insert((TRY_CODE, span.start())) {
                    // A comment in the handler would go with it: the hint stands, with no fix.
                    let edits = if handler.contains("//") || handler.contains("/*") {
                        Vec::new()
                    } else {
                        let from = source.balanced(operand.start()..end).start;
                        vec![
                            (from..from, "try ".to_string()),
                            (end..span.end(), String::new()),
                        ]
                    };
                    hints.push(Hint {
                        code: TRY_CODE,
                        name: "catch".to_string(),
                        message: TRY_MESSAGE,
                        fix: "Use try",
                        span,
                        edits,
                    });
                }
            }
            Found::List { span, first } => {
                if let Some(list) = source.list_from(first.start())
                    && seen.insert((LIST_CODE, list.start))
                {
                    hints.push(Hint {
                        code: LIST_CODE,
                        name: src[list.clone()].to_string(),
                        message: LIST_MESSAGE,
                        fix: "Remove the type arguments",
                        span,
                        edits: vec![(list, String::new())],
                    });
                }
            }
            found => {
                hints.extend(patterns::hints(&source, &found).into_iter().filter(|h| seen.insert((h.code, h.span.start()))));
            }
        }
    }
    hints.sort_by_key(|h| h.span.start());
    Ok(Checked { hints, warnings, facts })
}

fn tokens_in(tokens: &[Token], span: Span) -> &[Token] {
    let start = tokens.partition_point(|t| t.span.start() < span.start());
    let end = tokens.partition_point(|t| t.span.start() < span.end());
    &tokens[start..end]
}

// Delete the wrapper tokens and otherwise empty wrapper lines. Preserve all comments,
// member text, and whitespace inside multiline strings.
fn wrapper_deletions(src: &str, delimiters: &[Span]) -> Vec<Range<usize>> {
    let mut edits: Vec<Range<usize>> = Vec::new();
    for token in delimiters {
        if let Some(last) = edits.last_mut()
            && src[last.end..token.start()].trim().is_empty() {
                last.end = token.end();
                continue;
            }
        edits.push(token.start()..token.end());
    }
    for edit in &mut edits {
        let start = src[..edit.start].rfind('\n').map_or(0, |i| i + 1);
        let end = src[edit.end..]
            .find('\n')
            .map_or(src.len(), |i| edit.end + i + 1);
        if src[start..edit.start].trim().is_empty() && src[edit.end..end].trim().is_empty() {
            *edit = start..end;
        }
    }
    edits
}
