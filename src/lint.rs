//! Opt-in declaration-order hints.
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::ast::{ItemKind, TypeDefBody};
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Lexer, Token, TokenKind};
use crate::module::{ModuleId, ModuleLoader};
use crate::parser::Parser;
use crate::sema::Sema;

pub const CODE: &str = "redundant_snode";
pub const MESSAGE: &str = "The snode wrapper is unnecessary for declaration order.";

pub struct Hint {
    pub name: String,
    pub span: Span,
    pub deletions: Vec<Range<usize>>,
}

pub(crate) struct GroupUses {
    module: ModuleId,
    // Each member is visible early only from its own group's start to its declaration.
    early: HashMap<String, Vec<(Range<usize>, usize)>>,
    needed: Vec<Cell<bool>>,
}

impl GroupUses {
    pub(crate) fn reference(&self, module: ModuleId, span: Span, name: &str) {
        if module == self.module
            && let Some(entries) = self.early.get(name) {
                for (early, group) in entries {
                    if early.contains(&span.start) {
                        self.needed[*group].set(true);
                    }
                }
            }
    }
}

pub fn lint_source(path: &Path, src: &str) -> Result<Vec<Hint>, Diagnostic> {
    // Parsing recurses once per level of nesting; it gets the stack a build gets.
    crate::stack::with_room(|| lint_source_here(path, src))
}

fn lint_source_here(path: &Path, src: &str) -> Result<Vec<Hint>, Diagnostic> {
    lint_buffer(path, src, HashMap::new())
}

pub(crate) fn lint_buffer(
    path: &Path,
    src: &str,
    buffers: HashMap<PathBuf, &str>,
) -> Result<Vec<Hint>, Diagnostic> {
    let file = path.display().to_string();
    let tokens = Lexer::new(src, 0, &file).tokenize()?;
    let ast = Parser::new(tokens.clone(), &file).parse_module()?;
    let path = crate::locate::identity(path).unwrap_or_else(|_| path.to_owned());
    let loader = ModuleLoader::with_libraries(&path, crate::project::libraries_for(&path));
    let loader = match crate::project::import_root_for(&path) {
        Some(root) => loader.with_root(root),
        None => loader,
    };
    let program = loader.with_buffers(buffers).load_entry(&path, Some(ast))?;
    let ast = &program.modules[program.entry_id].ast;
    let mut uses = GroupUses {
        module: program.entry_id,
        early: HashMap::new(),
        needed: vec![Cell::new(false); ast.snodes.len()],
    };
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
        let mut later = HashSet::new();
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
                .push((group.span.start..item.span.start, index));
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
            name: group.name.clone(),
            span: group.name_span,
            deletions: wrapper_deletions(src, &delimiters),
        });
    }
    Sema::analyze_lints(program, &uses)?;
    Ok(hints
        .into_iter()
        .zip(uses.needed)
        .filter_map(|(hint, used)| (!used.get()).then_some(hint))
        .collect())
}

fn tokens_in(tokens: &[Token], span: Span) -> &[Token] {
    let start = tokens.partition_point(|t| t.span.start < span.start);
    let end = tokens.partition_point(|t| t.span.start < span.end);
    &tokens[start..end]
}

// Delete the wrapper tokens and otherwise empty wrapper lines. Preserve all comments,
// member text, and whitespace inside multiline strings.
fn wrapper_deletions(src: &str, delimiters: &[Span]) -> Vec<Range<usize>> {
    let mut edits: Vec<Range<usize>> = Vec::new();
    for token in delimiters {
        if let Some(last) = edits.last_mut()
            && src[last.end..token.start].trim().is_empty() {
                last.end = token.end;
                continue;
            }
        edits.push(token.start..token.end);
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
