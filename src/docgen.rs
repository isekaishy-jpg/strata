//! Native Markdown API documentation generator (`strata doc <file.str>`).
//! Extracts `//!` module docs, `///` item doc comments, and `up`-lifted API signatures
//! while respecting Strata's bottom-up visibility boundaries.

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::Lexer;
use crate::parser::Parser;

pub fn generate_markdown(
    src: &str,
    file_name: &str,
    module_name: &str,
    include_private: bool,
) -> Result<String, Diagnostic> {
    // Parsing recurses once per level of nesting; it gets the stack a build gets.
    crate::stack::with_room(|| generate_markdown_here(src, file_name, module_name, include_private))
}

fn generate_markdown_here(
    src: &str,
    file_name: &str,
    module_name: &str,
    include_private: bool,
) -> Result<String, Diagnostic> {
    let tokens = Lexer::new(src, 0, file_name).tokenize()?;
    let module = Parser::new(tokens, file_name).parse_module()?;
    let lines = lines_of(src);

    let mut out = String::new();
    out.push_str(&format!("# Module `{module_name}`\n\n"));

    // Extract leading `//!` module-level doc comments
    let mod_docs = extract_module_docs(&lines);
    if !mod_docs.is_empty() {
        out.push_str(&mod_docs);
        out.push_str("\n\n");
    }

    // Re-lifted modules (`up use`)
    let up_uses: Vec<(&[String], Option<&str>)> = module
        .items
        .iter()
        .filter_map(|it| {
            if it.vis == Visibility::Up
                && let ItemKind::Use { path, alias } = &it.kind {
                    return Some((path.as_slice(), alias.as_deref()));
                }
            None
        })
        .collect();
    if !up_uses.is_empty() {
        out.push_str("## Re-Lifted Modules (`up use`)\n\n");
        for (path, alias) in up_uses {
            let p = path.join(".");
            if let Some(a) = alias {
                out.push_str(&format!("- `up use {p} as {a}`\n"));
            } else {
                out.push_str(&format!("- `up use {p}`\n"));
            }
        }
        out.push('\n');
    }

    // Items marked `test` belong to the file's tests, never to its documentation.
    let visible = |it: &Item| !it.test_only && (include_private || it.vis == Visibility::Up);

    let types: Vec<&Item> = module
        .items
        .iter()
        .filter(|it| visible(it) && matches!(it.kind, ItemKind::TypeDef { .. }))
        .collect();
    if !types.is_empty() {
        out.push_str("## Types\n\n");
        for it in types {
            if let ItemKind::TypeDef {
                name,
                type_params,
                body,
            } = &it.kind
            {
                let vis_kw = if it.vis == Visibility::Up { "up " } else { "" };
                let tparams = format_type_params(type_params);
                out.push_str(&format!("### `{name}{tparams}`\n\n"));
                out.push_str("```strata\n");
                match body {
                    TypeDefBody::Alias(te) => {
                        out.push_str(&format!(
                            "{vis_kw}type {name}{tparams} = {}\n",
                            format_type_expr(te)
                        ));
                    }
                    TypeDefBody::Distinct(te) => {
                        out.push_str(&format!(
                            "{vis_kw}type {name}{tparams} = distinct {}\n",
                            format_type_expr(te)
                        ));
                    }
                    TypeDefBody::Interface(methods) => {
                        out.push_str(&format!("{vis_kw}type {name}{tparams} = interface {{\n"));
                        for m in methods {
                            out.push_str(&inner_docs(src, &lines, m.span));
                            let written = m.params.iter().map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)));
                            let ps: Vec<String> = m.names_self.then(|| "self".to_string()).into_iter().chain(written).collect();
                            let ret_s = match &m.ret {
                                Some(rt) => format!(" -> {}", format_type_expr(rt)),
                                None => String::new(),
                            };
                            out.push_str(&format!("    fn {}({}){ret_s}\n", m.name, ps.join(", ")));
                        }
                        out.push_str("}\n");
                    }
                    TypeDefBody::Struct { layout, fields } => {
                        let pk = layout.prefix();
                        out.push_str(&format!("{vis_kw}type {name}{tparams} = {pk}{{\n"));
                        for f in fields {
                            out.push_str(&inner_docs(src, &lines, f.span));
                            let def_str = if f.default.is_some() { " = ..." } else { "" };
                            let bits = f.bits.map(|b| format!(":{b}")).unwrap_or_default();
                            out.push_str(&format!(
                                "    {}: {}{bits}{def_str},\n",
                                f.name,
                                format_type_expr(&f.ty)
                            ));
                        }
                        out.push_str("}\n");
                    }
                    TypeDefBody::Union(variants, tag) => {
                        let held = tag.as_ref().map(|t| format!(": {}", format_type_expr(t))).unwrap_or_default();
                        out.push_str(&format!("{vis_kw}type {name}{tparams}{held} =\n"));
                        for v in variants {
                            out.push_str(&inner_docs(src, &lines, v.span));
                            // What it is given as it is written, such as `0x10`.
                            let given = v.given_span.and_then(|at| src.get(at.start()..at.end())).map(|s| format!(" = {}", s.trim())).unwrap_or_default();
                            let carried = if v.payload.is_empty() {
                                String::new()
                            } else {
                                let ps: Vec<String> = v.payload.iter().map(format_type_expr).collect();
                                format!("({})", ps.join(", "))
                            };
                            out.push_str(&format!("    | {}{carried}{given}\n", v.name));
                        }
                    }
                }
                out.push_str("```\n\n");
                let doc = extract_item_docs(&lines, it.span.line());
                if !doc.is_empty() {
                    out.push_str(&doc);
                    out.push_str("\n\n");
                }
            }
        }
    }

    let globals: Vec<&Item> = module
        .items
        .iter()
        .filter(|it| visible(it) && matches!(it.kind, ItemKind::Global { .. }))
        .collect();
    if !globals.is_empty() {
        out.push_str("## Constants & Globals\n\n");
        for it in globals {
            if let ItemKind::Global {
                mutable, thread_local, name, ty, ..
            } = &it.kind
            {
                let vis_kw = if it.vis == Visibility::Up { "up " } else { "" };
                let kw = match (*thread_local, *mutable) {
                    (true, _) => "threadlocal var",
                    (false, true) => "var",
                    (false, false) => "let",
                };
                let ty_s = ty
                    .as_ref()
                    .map(|t| format!(": {}", format_type_expr(t)))
                    .unwrap_or_default();
                out.push_str(&format!("### `{name}`\n\n"));
                out.push_str(&format!("```strata\n{vis_kw}{kw} {name}{ty_s}\n```\n\n"));
                let doc = extract_item_docs(&lines, it.span.line());
                if !doc.is_empty() {
                    out.push_str(&doc);
                    out.push_str("\n\n");
                }
            }
        }
    }

    let fns: Vec<&Item> = module
        .items
        .iter()
        .filter(|it| visible(it) && matches!(it.kind, ItemKind::FnDef { .. }))
        .collect();
    if !fns.is_empty() {
        out.push_str("## Functions\n\n");
        for it in fns {
            if let ItemKind::FnDef {
                name,
                type_params,
                params,
                ret,
                conv,
                ..
            } = &it.kind
            {
                let vis_kw = if it.vis == Visibility::Up { "up " } else { "" };
                let tparams = format_type_params(type_params);
                let ps: Vec<String> = params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let ret_s = ret
                    .as_ref()
                    .map(|r| format!(" -> {}", format_type_expr(r)))
                    .unwrap_or_default();
                out.push_str(&format!("### `{name}`\n\n"));
                out.push_str(&format!(
                    "```strata\n{vis_kw}{}fn {name}{tparams}({}){ret_s}\n```\n\n",
                    conv.prefix(),
                    ps.join(", ")
                ));
                if let Some(group) = it.snode {
                    out.push_str(&format!("Member of `snode {}`.\n\n", module.snodes[group].name));
                }
                let doc = extract_item_docs(&lines, it.span.line());
                if !doc.is_empty() {
                    out.push_str(&doc);
                    out.push_str("\n\n");
                }
            }
        }
    }

    let externs: Vec<&Item> = module
        .items
        .iter()
        .filter(|it| visible(it) && matches!(it.kind, ItemKind::ExternFn { .. } | ItemKind::ExternVar { .. }))
        .collect();
    if !externs.is_empty() {
        out.push_str("## Extern FFI Bindings\n\n");
        for it in externs {
            if let ItemKind::ExternVar { dll, name, ty } = &it.kind {
                let vis_kw = if it.vis == Visibility::Up { "up " } else { "" };
                let dll = crate::fmt::string_literal(dll);
                out.push_str(&format!("- `{vis_kw}extern {dll} var {name}: {}`{}\n", format_type_expr(ty), doc_beside(&lines, it)));
            }
            if let ItemKind::ExternFn {
                dll,
                name,
                params,
                variadic,
                ret,
                conv,
            } = &it.kind
            {
                let vis_kw = if it.vis == Visibility::Up { "up " } else { "" };
                let mut ps: Vec<String> = params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                    .collect();
                if *variadic {
                    ps.push("...".to_string());
                }
                let ret_s = ret
                    .as_ref()
                    .map(|r| format!(" -> {}", format_type_expr(r)))
                    .unwrap_or_default();
                // The DLL's name is a string literal: written as one, it keeps its escapes.
                let dll = crate::fmt::string_literal(dll);
                let conv_s = if conv.name().is_empty() { String::new() } else { format!("{} ", conv.name()) };
                out.push_str(&format!(
                    "- `{vis_kw}extern {dll} {conv_s}fn {name}({}){ret_s}`{}\n",
                    ps.join(", "),
                    doc_beside(&lines, it)
                ));
            }
        }
        out.push('\n');
    }

    Ok(out)
}

/// The lines of `src`, without the mark some editors put before the first.
fn lines_of(src: &str) -> Vec<&str> {
    src.strip_prefix('\u{feff}').unwrap_or(src).lines().collect()
}

fn extract_module_docs(lines: &[&str]) -> String {
    let mut doc_lines = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("//!") {
            doc_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        } else if trimmed.is_empty() && doc_lines.is_empty() {
            continue;
        } else {
            break;
        }
    }
    doc_lines.join("\n")
}

/// An item's doc comment after it in a list, its lines under the list's mark.
fn doc_beside(lines: &[&str], it: &Item) -> String {
    let doc = extract_item_docs(lines, it.span.line());
    if doc.is_empty() { doc } else { format!(": {}", doc.replace('\n', "\n  ")) }
}

/// The comment over a field, a variant or an interface's function, as it stands in the declaration: over
/// the first of a line alone, since what is over that line is not of the others, nor of a type written in one.
fn inner_docs(src: &str, lines: &[&str], at: Span) -> String {
    let before = src.get(..at.start()).map_or("", |s| s.rsplit('\n').next().unwrap_or(s)).trim();
    if !matches!(before, "" | "|") {
        return String::new();
    }
    extract_item_docs(lines, at.line()).lines().map(|l| format!("    /// {l}").trim_end().to_string() + "\n").collect()
}

fn extract_item_docs(lines: &[&str], item_line_1based: usize) -> String {
    if item_line_1based <= 1 {
        return String::new();
    }
    let mut idx = item_line_1based.saturating_sub(2);
    let mut collected = Vec::new();
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if let Some(rest) = trimmed.strip_prefix("///") {
            collected.push(rest.strip_prefix(' ').unwrap_or(rest));
            if idx == 0 {
                break;
            }
            idx -= 1;
        } else {
            break;
        }
    }
    collected.reverse();
    collected.join("\n")
}

fn format_type_params(tps: &[TypeParam]) -> String {
    if tps.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = tps
            .iter()
            .map(|tp| {
                if tp.bounds.is_empty() {
                    tp.name.clone()
                } else {
                    let bs: Vec<String> = tp.bounds.iter().map(format_type_expr).collect();
                    format!("{}: {}", tp.name, bs.join(" + "))
                }
            })
            .collect();
        format!("[{}]", parts.join(", "))
    }
}

/// A type as it is written in source. The formatter's own printer is used, so that a
/// signature shown here is one that could be written: a named array length, the
/// parentheses a type needs and a one-element tuple's comma are all kept.
fn format_type_expr(te: &TypeExpr) -> String {
    crate::fmt::format_type(te)
}

/// A Markdown list of the modules in `dir`, one line each: the module's name and the first
/// sentence of its `//!` documentation. Files are taken in name order; folders are left out.
/// `SPEC.md`'s list of `std` modules is this list for `std/` (`strata doc std --into SPEC.md`).
pub fn module_index(dir: &std::path::Path) -> Result<String, String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files = Vec::new();
    for entry in read {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.is_file() && path.extension().is_some_and(|x| x == "str") {
            files.push(path);
        }
    }
    files.sort();
    let mut out = String::new();
    for path in files {
        let src = crate::locate::read_text(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let lines = lines_of(&src);
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let summary = first_sentence(&extract_module_docs(&lines));
        if summary.is_empty() {
            out.push_str(&format!("- `{name}`\n"));
        } else {
            out.push_str(&format!("- `{name}`: {summary}\n"));
        }
    }
    Ok(out)
}

/// The first sentence of the first paragraph of `docs`, its lines joined: up to the first full
/// stop followed by a space or the end, outside backquotes (so `README.md` does not end it).
fn first_sentence(docs: &str) -> String {
    let words: Vec<&str> = docs.lines().map(str::trim).take_while(|l| !l.is_empty()).collect();
    let text = words.join(" ");
    let mut in_code = false;
    for (i, c) in text.char_indices() {
        match c {
            '`' => in_code = !in_code,
            '.' if !in_code && text[i + 1..].chars().next().is_none_or(char::is_whitespace) => {
                return text[..=i].to_string();
            }
            _ => {}
        }
    }
    text
}

/// `text` with the lines between `<!-- begin: strata doc NAME -->` and
/// `<!-- end: strata doc NAME -->` replaced by `body`, in the text's own line endings.
pub fn splice_index(text: &str, name: &str, body: &str) -> Result<String, String> {
    let begin = format!("<!-- begin: strata doc {name} -->");
    let end = format!("<!-- end: strata doc {name} -->");
    let b = text.find(&begin).ok_or_else(|| format!("no `{begin}` line to put the list after"))?;
    let after_begin = text[b..].find('\n').map(|n| b + n + 1).ok_or_else(|| format!("nothing after `{begin}`"))?;
    let e = text[after_begin..]
        .find(&end)
        .map(|n| after_begin + n)
        .ok_or_else(|| format!("no `{end}` line after `{begin}`"))?;
    let body = if text.contains("\r\n") { body.replace("\r\n", "\n").replace('\n', "\r\n") } else { body.to_string() };
    Ok(format!("{}{}{}", &text[..after_begin], body, &text[e..]))
}

#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn first_sentence_stops_at_a_full_stop_outside_code() {
        assert_eq!(first_sentence("The protocol (`README.md`). More."), "The protocol (`README.md`).");
        assert_eq!(first_sentence("Two lines\njoined. Then more"), "Two lines joined.");
        assert_eq!(first_sentence("No stop at all\n\nSecond paragraph."), "No stop at all");
        assert_eq!(first_sentence("Version 1.5 is out."), "Version 1.5 is out.");
    }

    /// BUG 737: the first line's comment was not known for one after a byte-order mark.
    #[test]
    fn a_byte_order_mark_hides_no_comment() {
        let told = generate_markdown("\u{feff}//! What it is for.\n\nup fn f() {}\n", "m.str", "m", false).unwrap();
        assert!(told.contains("# Module `m`\n\nWhat it is for.\n"), "{told}");
        assert!(generate_markdown("\u{feff}/// What it does.\nup fn f() {}\n", "m.str", "m", false).unwrap().contains("What it does."));
    }

    #[test]
    fn splice_keeps_the_markers_and_line_endings() {
        let text = "a\r\n<!-- begin: strata doc std -->\r\nold\r\n<!-- end: strata doc std -->\r\nz\r\n";
        let out = splice_index(text, "std", "- `x`\n- `y`\n").unwrap();
        assert_eq!(out, "a\r\n<!-- begin: strata doc std -->\r\n- `x`\r\n- `y`\r\n<!-- end: strata doc std -->\r\nz\r\n");
        assert!(splice_index("no markers", "std", "").is_err());
    }
}
