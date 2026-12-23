//! Editor & LSP intelligence helpers: machine-readable JSON diagnostics and symbol outlines.

use crate::ast::{ItemKind, TypeDefBody, Visibility};
use crate::diag::Diagnostic;
use crate::lexer::Lexer;
use crate::parser::Parser;

pub fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            other => out.push(other),
        }
    }
    out
}

pub fn diagnostic_to_json(diag: &Diagnostic) -> String {
    format!(
        "{{\"ok\":false,\"diagnostics\":[{{\"file\":\"{}\",\"line\":{},\"col\":{},\"start\":{},\"end\":{},\"message\":\"{}\"}}]}}",
        escape_json(&crate::locate::plain(std::path::Path::new(&diag.file_name)).display().to_string()),
        diag.span.line(),
        diag.span.col(),
        diag.span.start(),
        diag.span.end(),
        escape_json(&diag.message)
    )
}

pub fn extract_symbols_json(src: &str, file_name: &str) -> Result<String, Diagnostic> {
    // Parsing recurses once per level of nesting; it gets the stack a build gets.
    crate::stack::with_room(|| extract_symbols_json_here(src, file_name))
}

fn extract_symbols_json_here(src: &str, file_name: &str) -> Result<String, Diagnostic> {
    let tokens = Lexer::new(src, 0, file_name).tokenize()?;
    let ast = Parser::new(tokens, file_name).parse_module()?;

    let mut entries = Vec::new();
    for item in &ast.items {
        let vis = match item.vis {
            Visibility::Up => "up",
            Visibility::Local => "local",
        };
        let (kind, name) = match &item.kind {
            // A module-level `assert` declares nothing.
            ItemKind::Assert { .. } => continue,
            ItemKind::FnDef { name, .. } => ("fn", name.clone()),
            ItemKind::ExternFn { name, .. } => ("extern_fn", name.clone()),
            ItemKind::ExternVar { name, .. } => ("extern_var", name.clone()),
            ItemKind::Global { mutable, name, .. } => {
                (if *mutable { "var" } else { "let" }, name.clone())
            }
            // A test's name is a string literal, held as bytes, one to a `char`; it is
            // shown as the text those bytes spell.
            ItemKind::TestDef { name, bench, .. } => {
                let bytes: Vec<u8> = name.chars().map(|c| c as u32 as u8).collect();
                (if *bench { "bench" } else { "test" }, String::from_utf8_lossy(&bytes).into_owned())
            }
            ItemKind::Use { path, .. } => ("use", path.join(".")),
            ItemKind::TypeDef { name, body, .. } => {
                let k = match body {
                    TypeDefBody::Struct { layout, .. } if layout.overlay => "c_union",
                    TypeDefBody::Struct { layout, .. } if layout.pack.is_some() => "packed_struct",
                    TypeDefBody::Struct { .. } => "struct",
                    TypeDefBody::Union(..) => "union",
                    TypeDefBody::Interface(_) => "interface",
                    TypeDefBody::Alias(_) => "alias",
                    TypeDefBody::Distinct(_) => "distinct",
                };
                (k, name.clone())
            }
        };
        entries.push(format!(
            "{{\"name\":\"{}\",\"kind\":\"{}\",\"vis\":\"{}\",\"line\":{},\"col\":{},\"start\":{},\"end\":{}}}",
            escape_json(&name),
            kind,
            vis,
            item.span.line(),
            item.span.col(),
            item.span.start(),
            item.span.end()
        ));
    }

    Ok(format!(
        "{{\"file\":\"{}\",\"symbols\":[{}]}}",
        escape_json(file_name),
        entries.join(",")
    ))
}
