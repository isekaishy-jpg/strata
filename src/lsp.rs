//! Zero-dependency Language Server Protocol (LSP 3.17) server over JSON-RPC 2.0 (`strata lsp`).
//! Supports `initialize`, `textDocument/didOpen`, `textDocument/didChange`,
//! `textDocument/didClose`, `textDocument/publishDiagnostics`,
//! `textDocument/documentSymbol`, `shutdown`, and `exit`.
//!
//! A syntax error is shown as soon as an edit makes it. The rest of what `strata check` finds
//! (types, names, escapes, warnings) and the lint hints come from a thread of their own, which
//! checks the open documents with their imports and the editor's unsaved text once the edits
//! pause; meanwhile requests are answered, and a check an edit has overtaken is not shown.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use crate::ast::{ItemKind, TypeDefBody};
use crate::ide::escape_json;
use crate::lexer::Lexer;
use crate::parser::Parser;

/// Run the LSP server on process stdin/stdout.
pub fn run_stdio_lsp() -> io::Result<()> {
    run_stdio_lsp_with_lints(false)
}

pub fn run_stdio_lsp_with_lints(lints: bool) -> io::Result<()> {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    // Not locked here: the checker's thread writes too, each message whole under `Shared::out`.
    let mut writer = io::stdout();
    serve_lsp_with_lints(&mut reader, &mut writer, lints)
}

/// Serve LSP messages over arbitrary `BufRead` / `Write` streams (used by CLI and tests).
pub fn serve_lsp<R: BufRead, W: Write + Send>(reader: &mut R, writer: &mut W) -> io::Result<()> {
    serve_lsp_with_lints(reader, writer, false)
}

/// How long the server waits after an edit, for another, before it checks the code.
const PAUSE: Duration = Duration::from_millis(150);

/// What the thread answering requests and the checker's thread share.
struct Shared<'w, W> {
    out: Mutex<&'w mut W>,
    /// The edits so far: a check made for an earlier count is not shown.
    edits: AtomicU64,
    /// After `shutdown`, nothing more is checked or shown.
    stopped: AtomicBool,
    /// Each open document's lint hints, with the count of edits they were found at.
    hints: Mutex<HashMap<String, (u64, Vec<crate::lint::Hint>)>>,
}

impl<W: Write> Shared<'_, W> {
    fn send(&self, json: &str) -> io::Result<()> {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        write_lsp_message(&mut **out, json)
    }

    fn current(&self, edit: u64) -> bool {
        !self.stopped.load(Ordering::SeqCst) && self.edits.load(Ordering::SeqCst) == edit
    }
}

/// The open documents as an edit left them, for the checker.
struct Job {
    edit: u64,
    docs: HashMap<String, String>,
    /// The document edited, checked first.
    first: Option<String>,
    /// The document edited, if its syntax error is shown already.
    broken: Option<String>,
}

pub fn serve_lsp_with_lints<R: BufRead, W: Write + Send>(reader: &mut R, writer: &mut W, lints: bool) -> io::Result<()> {
    let shared = Shared {
        out: Mutex::new(writer),
        edits: AtomicU64::new(0),
        stopped: AtomicBool::new(false),
        hints: Mutex::new(HashMap::new()),
    };
    let shared = &shared;
    std::thread::scope(|scope| {
        let (jobs, queue) = mpsc::channel();
        // The checker recurses as a build does, so it has a build's stack.
        let checker = std::thread::Builder::new()
            .name("strata-lsp-check".to_string())
            .stack_size(crate::stack::COMMAND_STACK_BYTES)
            .spawn_scoped(scope, move || check_documents(queue, shared, lints))?;
        let served = serve_messages(reader, shared, &jobs, lints);
        // With the input ended, the checker finishes the last check and stops.
        drop(jobs);
        if let Err(panic) = checker.join() {
            std::panic::resume_unwind(panic);
        }
        served
    })
}

fn serve_messages<R: BufRead, W: Write>(reader: &mut R, shared: &Shared<'_, W>, jobs: &mpsc::Sender<Job>, lints: bool) -> io::Result<()> {
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown_requested = false;

    while let Some(body) = read_lsp_message(reader)? {
        let method = json_get_string(&body, "method").unwrap_or_default();
        let id = json_get_id(&body);

        match method.as_str() {
            "initialize" => {
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"codeActionProvider\":{lints},\"documentSymbolProvider\":true,\"workspaceSymbolProvider\":true,\"inlayHintProvider\":true,\"documentFormattingProvider\":true,\"hoverProvider\":true,\"definitionProvider\":true,\"referencesProvider\":true,\"renameProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\".\"]}},\"signatureHelpProvider\":{{\"triggerCharacters\":[\"(\",\",\"]}}}},\"serverInfo\":{{\"name\":\"strata-lsp\",\"version\":\"{}\"}}}}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    env!("CARGO_PKG_VERSION")
                );
                shared.send(&resp)?;
            }
            "initialized" => {}
            "textDocument/didOpen" | "textDocument/didChange" => {
                // A change notification may carry several changes, each a whole document
                // under full sync; the last of them is the document now.
                let text = if method == "textDocument/didChange" {
                    json_get_last_string(&body, "text")
                } else {
                    json_get_string(&body, "text")
                };
                if let (Some(uri), Some(text)) = (json_get_string(&body, "uri"), text) {
                    docs.insert(uri.clone(), text);
                    schedule(shared, jobs, &docs, Some(&uri))?;
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = json_get_string(&body, "uri") {
                    docs.remove(&uri);
                    shared.hints.lock().unwrap_or_else(|e| e.into_inner()).remove(&uri);
                    // Counted first: a check under way then shows nothing after the empty list
                    // (it compares the count under the lock the list is written under). The
                    // documents left read the closed one's file from disk now.
                    schedule(shared, jobs, &docs, None)?;
                    shared.send(&publish(&uri, &[]))?;
                }
            }
            "textDocument/codeAction" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let actions = match docs.get(&uri) {
                    Some(src) if lints => lint_actions(&uri, src, &current_hints(shared, &docs, &uri), &body),
                    _ => Vec::new(),
                };
                let id = id.unwrap_or_else(|| "null".into());
                shared.send(&format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{}]}}", actions.join(",")))?;
            }
            "textDocument/documentSymbol" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let syms = docs
                    .get(&uri)
                    .map(|src| build_document_symbols(&uri, src))
                    .unwrap_or_else(|| "[]".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    syms
                );
                shared.send(&resp)?;
            }
            "textDocument/formatting" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let edits = docs
                    .get(&uri)
                    .map(|src| build_formatting_edits(&uri, src))
                    .unwrap_or_else(|| "[]".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    edits
                );
                shared.send(&resp)?;
            }
            "textDocument/hover" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let hover = docs
                    .get(&uri)
                    .and_then(|src| build_hover(&uri, src, line, character))
                    .unwrap_or_else(|| "null".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    hover
                );
                shared.send(&resp)?;
            }
            "textDocument/definition" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let def = docs
                    .get(&uri)
                    .and_then(|src| build_definition(&uri, src, line, character, &docs))
                    .unwrap_or_else(|| "null".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    def
                );
                shared.send(&resp)?;
            }
            "textDocument/completion" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let items = docs
                    .get(&uri)
                    .map(|src| build_completions(&uri, src, line, character, &docs))
                    .unwrap_or_else(|| "[]".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    items
                );
                shared.send(&resp)?;
            }
            "textDocument/references" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let refs = docs
                    .get(&uri)
                    .map(|src| build_references(&uri, src, line, character, &docs))
                    .unwrap_or_else(|| "[]".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    refs
                );
                shared.send(&resp)?;
            }
            "textDocument/rename" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let new_name = json_get_string(&body, "newName").unwrap_or_default();
                let edit = docs
                    .get(&uri)
                    .and_then(|src| build_rename(&uri, src, line, character, &new_name, &docs))
                    .unwrap_or_else(|| "null".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    edit
                );
                shared.send(&resp)?;
            }
            "textDocument/signatureHelp" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let sig = docs
                    .get(&uri)
                    .and_then(|src| build_signature_help(&uri, src, line, character, &docs))
                    .unwrap_or_else(|| "null".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    sig
                );
                shared.send(&resp)?;
            }
            "workspace/symbol" => {
                let query = json_get_string(&body, "query").unwrap_or_default();
                let syms = build_workspace_symbols(&query, &docs);
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    syms
                );
                shared.send(&resp)?;
            }
            "textDocument/inlayHint" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let hints_json = docs
                    .get(&uri)
                    .map(|src| build_inlay_hints(&uri, src, &docs))
                    .unwrap_or_else(|| "[]".to_string());
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id.unwrap_or_else(|| "null".to_string()),
                    hints_json
                );
                shared.send(&resp)?;
            }
            "shutdown" => {
                shutdown_requested = true;
                shared.stopped.store(true, Ordering::SeqCst);
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}",
                    id.unwrap_or_else(|| "null".to_string())
                );
                shared.send(&resp)?;
            }
            "exit" => {
                let _ = shutdown_requested;
                break;
            }
            _ => {
                // Reply with MethodNotFound for unknown requests that have an `id`
                if let Some(req_id) = id {
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32601,\"message\":\"Method not found: {}\"}}}}",
                        req_id,
                        escape_json(&method)
                    );
                    shared.send(&resp)?;
                }
            }
        }
    }
    Ok(())
}

fn buffer_path(uri: &str) -> Option<std::path::PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let mut bytes = encoded.bytes();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'%' {
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            (high * 16 + low) as u8
        } else { byte });
    }
    let path = String::from_utf8(decoded).ok()?;
    let mut local = path.as_str();
    if local.starts_with("localhost/") {
        local = &local["localhost".len()..];
    }
    if !local.starts_with('/') { return None; }
    if cfg!(windows) && local.as_bytes().get(2) == Some(&b':') {
        local = &local[1..];
    }
    let path = std::path::PathBuf::from(local);
    Some(crate::locate::identity(&path).or_else(|_| {
        let parent = crate::locate::identity(path.parent().unwrap_or(&path))?;
        Ok::<_, std::io::Error>(parent.join(path.file_name().unwrap_or_default()))
    }).unwrap_or(path))
}

/// Count an edit, show the edited document's syntax error if it has one, and give the checker
/// the documents as they are now. `changed` is the document edited, if one was.
fn schedule<W: Write>(shared: &Shared<'_, W>, jobs: &mpsc::Sender<Job>, docs: &HashMap<String, String>, changed: Option<&str>) -> io::Result<()> {
    let edit = shared.edits.fetch_add(1, Ordering::SeqCst) + 1;
    let mut broken = None;
    if let Some(uri) = changed
        && let Some(src) = docs.get(uri)
        && let Some(error) = parse_error(uri, src)
    {
        shared.send(&publish(uri, &[diagnostic_entry(src, &error, 1)]))?;
        broken = Some(uri.to_string());
    }
    // A checker that has stopped has no queue; nothing is lost by not checking.
    let _ = jobs.send(Job { edit, docs: docs.clone(), first: changed.map(str::to_string), broken });
    Ok(())
}

/// A document's lint hints: the checker's, if found since the last edit; else found now.
fn current_hints<W: Write>(shared: &Shared<'_, W>, docs: &HashMap<String, String>, uri: &str) -> Vec<crate::lint::Hint> {
    let edit = shared.edits.load(Ordering::SeqCst);
    if let Some((at, hints)) = shared.hints.lock().unwrap_or_else(|e| e.into_inner()).get_mut(uri)
        && *at == edit
    {
        return hints.clone();
    }
    let (Some(src), Some(path)) = (docs.get(uri), buffer_path(uri)) else { return Vec::new() };
    let buffers = docs.iter().filter_map(|(u, s)| Some((buffer_path(u)?, s.as_str()))).collect();
    crate::stack::with_room(|| crate::lint::lint_buffer(&path, src, buffers)).unwrap_or_default()
}

/// The checker's thread: wait for a pause in the edits, each newer one taking the place of the
/// one before, then check the documents as the last left them; until the input ends.
fn check_documents<W: Write>(queue: mpsc::Receiver<Job>, shared: &Shared<'_, W>, lints: bool) {
    // For each document, the file its last check showed an error in when that file is not open.
    let mut elsewhere: HashMap<String, String> = HashMap::new();
    while let Ok(mut job) = queue.recv() {
        while let Ok(newer) = queue.recv_timeout(PAUSE) {
            job = newer;
        }
        check_job(&job, shared, lints, &mut elsewhere);
    }
}

fn check_job<W: Write>(job: &Job, shared: &Shared<'_, W>, lints: bool, elsewhere: &mut HashMap<String, String>) {
    let path_of = |uri: &str| buffer_path(uri).map(|p| identity_or_self(&p));
    let buffers: HashMap<_, _> = job.docs.iter().filter_map(|(u, s)| Some((buffer_path(u)?, s.as_str()))).collect();
    let open: HashMap<_, _> = job.docs.keys().filter_map(|u| Some((path_of(u)?, u.as_str()))).collect();
    let mut order: Vec<&String> = job.docs.keys().filter(|u| Some(*u) != job.first.as_ref()).collect();
    order.sort();
    if let Some(first) = job.first.as_ref().filter(|u| job.docs.contains_key(*u)) {
        order.insert(0, first);
    }
    // A closed document's error shown in another file goes with it.
    let closed: Vec<String> = elsewhere.keys().filter(|u| !job.docs.contains_key(*u)).cloned().collect();
    for uri in closed {
        let file = elsewhere.remove(&uri).unwrap_or_default();
        if !elsewhere.values().any(|v| *v == file) && shared.current(job.edit) {
            let _ = shared.send(&publish(&file, &[]));
        }
    }
    for uri in order {
        if !shared.current(job.edit) {
            return;
        }
        if job.broken.as_ref() == Some(uri) {
            continue;
        }
        let src = &job.docs[uri];
        // A document with no file (an untitled one) has only its syntax checked.
        let Some(path) = buffer_path(uri) else {
            let entries: Vec<_> = parse_error(uri, src).iter().map(|e| diagnostic_entry(src, e, 1)).collect();
            if shared.current(job.edit) {
                let _ = shared.send(&publish(uri, &entries));
            }
            continue;
        };
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::lint::check_buffer(&path, src, buffers.clone())
        }));
        // A failure of the compiler's own has been reported on standard error; the editor goes on.
        let Ok(checked) = checked else { continue };
        let here = identity_or_self(&path);
        let mut entries = Vec::new();
        let mut hints = Vec::new();
        let mut other = None;
        match checked {
            Ok(found) => {
                for warning in &found.warnings {
                    if identity_or_self(std::path::Path::new(&warning.file_name)) == here {
                        entries.push(diagnostic_entry(src, warning, 2));
                    }
                }
                if lints {
                    entries.extend(found.hints.iter().map(|hint| hint_entry(src, hint)));
                    hints = found.hints;
                }
            }
            Err(error) => {
                let file = identity_or_self(std::path::Path::new(&error.file_name));
                if file == here || error.file_name.is_empty() {
                    entries.push(diagnostic_entry(src, &error, 1));
                } else if !open.contains_key(&file) {
                    // An open document shows its own errors; another file's is shown in it.
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    other = Some((path_uri(&file), diagnostic_entry(&text, &error, 1)));
                }
            }
        }
        let mut out = shared.out.lock().unwrap_or_else(|e| e.into_inner());
        if !shared.current(job.edit) {
            return;
        }
        let mut messages = vec![publish(uri, &entries)];
        let before = match other {
            Some((file, entry)) => {
                messages.push(publish(&file, &[entry]));
                elsewhere.insert(uri.clone(), file)
            }
            None => elsewhere.remove(uri),
        };
        if let Some(old) = before
            && !elsewhere.values().any(|v| *v == old)
        {
            messages.push(publish(&old, &[]));
        }
        if lints {
            shared.hints.lock().unwrap_or_else(|e| e.into_inner()).insert(uri.clone(), (job.edit, hints));
        }
        for message in messages {
            // An editor gone away reads nothing more; there is nothing else to do.
            if write_lsp_message(&mut **out, &message).is_err() {
                return;
            }
        }
    }
}

fn identity_or_self(path: &std::path::Path) -> std::path::PathBuf {
    crate::locate::identity(path).unwrap_or_else(|_| path.to_owned())
}

/// A `file:` URI for a path, as editors read one.
fn path_uri(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).replace('\\', "/");
    let mut uri = String::from(if text.starts_with('/') { "file://" } else { "file:///" });
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn parse_error(uri: &str, src: &str) -> Option<crate::diag::Diagnostic> {
    Lexer::new(src, 0, uri).tokenize().and_then(|toks| Parser::new(toks, uri).parse_module()).err()
}

/// A diagnostic in `src` as the protocol has one: `severity` 1 an error, 2 a warning.
fn diagnostic_entry(src: &str, diag: &crate::diag::Diagnostic, severity: u8) -> String {
    let line0 = diag.span.line.saturating_sub(1);
    let byte0 = diag.span.col.saturating_sub(1);
    let byte_end = byte0 + (diag.span.end.saturating_sub(diag.span.start)).max(1);
    let col0 = utf16_col(src, line0, byte0);
    let end_col = utf16_col(src, line0, byte_end).max(col0 + 1);
    format!(
        "{{\"range\":{{\"start\":{{\"line\":{line0},\"character\":{col0}}},\"end\":{{\"line\":{line0},\"character\":{end_col}}}}},\"severity\":{severity},\"source\":\"strata\",\"message\":\"{}\"}}",
        escape_json(&diag.message)
    )
}

fn hint_entry(src: &str, hint: &crate::lint::Hint) -> String {
    format!(
        "{{\"range\":{},\"severity\":4,\"source\":\"strata\",\"code\":\"{}\",\"message\":\"{}\"}}",
        lint_range(src, hint.span.start, hint.span.end), hint.code, escape_json(hint.message)
    )
}

fn publish(uri: &str, entries: &[String]) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{}]}}}}",
        escape_json(uri),
        entries.join(",")
    )
}

/// The text of line `line`, counting from zero, without its line end.
fn line_text(src: &str, line: usize) -> &str {
    let text = src.split('\n').nth(line).unwrap_or("");
    text.strip_suffix('\r').unwrap_or(text)
}

/// The editor counts a column in UTF-16 code units; the compiler counts bytes. This is the
/// editor's column for a byte column on `line`. On a line of plain ASCII the two are equal.
fn utf16_col(src: &str, line: usize, byte_col: usize) -> usize {
    let text = line_text(src, line);
    let mut at = byte_col.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    // A column past the end of the line stays as far past it.
    text[..at].encode_utf16().count() + byte_col.saturating_sub(text.len())
}

/// The other way: the byte column in `text`, one line, for a column the editor sent. A
/// column inside a character is the character's start, and one past the end is the end.
fn byte_col(text: &str, utf16_col: usize) -> usize {
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        if units + ch.len_utf16() > utf16_col {
            return at;
        }
        units += ch.len_utf16();
    }
    text.len()
}

/// Where the declared name in `span` starts, as the editor counts. The span begins at the
/// declaration's first word (`fn`, `up`, `type`); the name is the first whole word after
/// that equal to `name`. Falls back to the span's start.
fn name_start(src: &str, span: crate::diag::Span, name: &str) -> (usize, usize) {
    let decl = src.get(span.start..span.end.min(src.len())).unwrap_or("");
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut from = 0;
    while let Some(rel) = decl.get(from..).and_then(|rest| rest.find(name)) {
        let at = from + rel;
        let before_ok = at == 0 || !is_ident(decl.as_bytes()[at - 1]);
        let after = at + name.len();
        let after_ok = after >= decl.len() || !is_ident(decl.as_bytes()[after]);
        if before_ok && after_ok && !name.is_empty() {
            return byte_position(src, span.start + at);
        }
        from = at + name.len().max(1);
    }
    span_start(src, span)
}

/// The editor's line and column for byte offset `at` of `src`.
fn byte_position(src: &str, at: usize) -> (usize, usize) {
    let before = &src[..at.min(src.len())];
    let line = before.bytes().filter(|&b| b == b'\n').count();
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    (line, utf16_col(src, line, at - line_start))
}

/// Where a span starts, as the editor counts: line and column, both from zero.
fn span_start(src: &str, span: crate::diag::Span) -> (usize, usize) {
    let line = span.line.saturating_sub(1);
    (line, utf16_col(src, line, span.col.saturating_sub(1)))
}

/// A string literal's text for display. It is held as bytes, one to a `char`.
fn literal_text(s: &str) -> String {
    let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn lint_position(src: &str, byte: usize) -> (usize, usize) {
    let before = &src[..byte];
    let line = before.bytes().filter(|&b| b == b'\n').count();
    let tail = before.rsplit('\n').next().unwrap_or("");
    (line, tail.encode_utf16().count())
}

fn lint_range(src: &str, start: usize, end: usize) -> String {
    let (l1, c1) = lint_position(src, start);
    let (l2, c2) = lint_position(src, end);
    format!("{{\"start\":{{\"line\":{l1},\"character\":{c1}}},\"end\":{{\"line\":{l2},\"character\":{c2}}}}}")
}

// Select a direct object member; code action contexts may contain unrelated nested ranges.
fn object_member<'a>(object: &'a str, key: &str) -> Option<&'a str> {
    let bytes = object.as_bytes();
    let mut depth: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 { break; }
            }
            b'"' => {
                let start = i + 1;
                i = start;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' { i += 1; }
                    i += 1;
                }
                if depth == 1 && object.get(start..i) == Some(key)
                    && let Some(value) = object.get(i+1..)?.trim_start().strip_prefix(':') {
                        return Some(value.trim_start());
                    }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn lint_actions(uri: &str, src: &str, hints: &[crate::lint::Hint], request: &str) -> Vec<String> {
    let Some(params) = object_member(request, "params") else { return Vec::new() };
    if let Some(only) = object_member(params, "context").and_then(|c| object_member(c, "only")) {
        let kinds = only.strip_prefix('[').and_then(|s| s.split_once(']')).map(|(s, _)| s);
        if !kinds.is_some_and(|k| k.split(',').any(|s| s.trim() == "\"quickfix\"")) {
            return Vec::new();
        }
    }
    let position = |object: &str| Some((json_get_usize(object, "line")?, json_get_usize(object, "character")?));
    let selection = || {
        let range = object_member(params, "range")?;
        Some((position(object_member(range, "start")?)?, position(object_member(range, "end")?)?))
    };
    let Some((start, end)) = selection() else { return Vec::new() };
    hints.iter().filter(|hint| !hint.edits.is_empty()).filter(|hint| {
        let a = lint_position(src, hint.span.start);
        let b = lint_position(src, hint.span.end);
        if start == end { a <= start && start <= b } else { start < b && a < end }
    }).map(|hint| {
        let edits: Vec<_> = hint.edits.iter().map(|(range, text)| format!(
            "{{\"range\":{},\"newText\":\"{}\"}}", lint_range(src, range.start, range.end), escape_json(text)
        )).collect();
        format!("{{\"title\":\"{}\",\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{\"{}\":[{}]}}}}}}",
            escape_json(hint.fix), escape_json(uri), edits.join(","))
    }).collect()
}

fn build_document_symbols(uri: &str, src: &str) -> String {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return "[]".to_string();
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return "[]".to_string();
    };

    let mut entries = Vec::new();
    for item in &ast.items {
        // LSP SymbolKind: 12=Function, 23=Struct, 10=Enum, 14=Constant, 13=Variable, 2=Module
        let (kind_num, name) = match &item.kind {
            ItemKind::Assert { .. } => continue,
            ItemKind::FnDef { name, .. } => (12, name.clone()),
            ItemKind::ExternFn { name, .. } => (12, name.clone()),
            ItemKind::ExternVar { name, .. } => (13, name.clone()),
            ItemKind::Global { mutable, name, .. } => (if *mutable { 13 } else { 14 }, name.clone()),
            ItemKind::TestDef { name, .. } => (12, format!("test \"{}\"", literal_text(name))),
            ItemKind::Use { path, .. } => (2, path.join(".")),
            ItemKind::TypeDef { name, body, .. } => {
                let k = match body {
                    TypeDefBody::Struct { .. } => 23,
                    TypeDefBody::Union(..) => 10,
                    TypeDefBody::Interface(_) => 11,
                    TypeDefBody::Alias(_) | TypeDefBody::Distinct(_) => 23,
                };
                (k, name.clone())
            }
        };
        // The range is the whole declaration; the selection range is its name.
        let (line0, col0) = span_start(src, item.span);
        let (end_line, end_col) = byte_position(src, item.span.end);
        let range = format!(
            "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
            line0, col0, end_line, end_col.max(col0 * usize::from(end_line == line0))
        );
        let (name_line, name_col) = name_start(src, item.span, &name);
        let selection = format!(
            "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
            name_line,
            name_col,
            name_line,
            name_col + name.encode_utf16().count().max(1)
        );
        entries.push(format!(
            "{{\"name\":\"{}\",\"kind\":{},\"range\":{},\"selectionRange\":{}}}",
            escape_json(&name),
            kind_num,
            range,
            selection
        ));
    }
    if ast.snodes.is_empty() {
        return format!("[{}]", entries.join(","));
    }
    let mut outline = Vec::new();
    let mut symbols = entries.into_iter();
    let mut next_item = 0;
    for group in &ast.snodes {
        outline.extend(symbols.by_ref().take(group.members.start - next_item));
        let children: Vec<_> = symbols.by_ref().take(group.members.len()).collect();
        next_item = group.members.end;
        let text = &src[group.span.start..group.span.end];
        let (start_line, start_col) = span_start(src, group.span);
        let end_line = start_line + text.bytes().filter(|&b| b == b'\n').count();
        let end_col = match text.rsplit_once('\n') {
            Some((_, last)) => last.encode_utf16().count(),
            None => start_col + text.encode_utf16().count(),
        };
        let position = |line, col| format!("{{\"line\":{line},\"character\":{col}}}");
        let start = position(start_line, start_col);
        let end = position(end_line, end_col);
        let (name_line, name_col) = span_start(src, group.name_span);
        let name_start = position(name_line, name_col);
        let name_end = position(name_line, name_col + group.name.len());
        outline.push(format!(
            "{{\"name\":\"{}\",\"kind\":3,\"range\":{{\"start\":{start},\"end\":{end}}},\"selectionRange\":{{\"start\":{name_start},\"end\":{name_end}}},\"children\":[{}]}}",
            escape_json(&group.name), children.join(",")
        ));
    }
    outline.extend(symbols);
    format!("[{}]", outline.join(","))
}

pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_len: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        // A header's name is matched in any case, as in HTTP, which the protocol follows.
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
                && let Ok(len) = value.trim().parse::<usize>() {
                    content_len = Some(len);
                }
    }
    let Some(len) = content_len else {
        return Ok(None);
    };
    // The body is read as it comes, not into a buffer of the size the header claims: a
    // length no message has would otherwise ask for that much memory before any arrives.
    let mut buf = Vec::new();
    reader.by_ref().take(len as u64).read_to_end(&mut buf)?;
    if buf.len() < len {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

pub fn write_lsp_message<W: Write>(writer: &mut W, json: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    writer.flush()
}

/// Like `json_get_string`, for the last member named `key` instead of the first.
fn json_get_last_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let mut end = json.len();
    while let Some(at) = json[..end].rfind(&needle) {
        if let Some(value) = json_get_string(&json[at..], key) {
            return Some(value);
        }
        end = at;
    }
    None
}

/// Extract a JSON string value for `"key"` (handles standard JSON escapes).
fn json_get_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let bytes = json.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = json[search_from..].find(&needle) {
        let mut i = search_from + rel + needle.len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            search_from = i;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            search_from = i;
            continue;
        }
        i += 1;
        let mut out = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' {
                return Some(out);
            }
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                match bytes[i] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'u' if i + 4 < bytes.len() => {
                        let mut code = u32::from_str_radix(json.get(i + 1..i + 5)?, 16).ok()?;
                        i += 4;
                        if (0xd800..=0xdbff).contains(&code) {
                            // A high surrogate pairs with the low one after it. Without one
                            // it stands for no character, and is shown as U+FFFD, the way
                            // editors show it: the rest of the text is still the text.
                            let low = (json.get(i + 1..i + 3) == Some("\\u"))
                                .then(|| json.get(i + 3..i + 7).and_then(|h| u32::from_str_radix(h, 16).ok()))
                                .flatten()
                                .filter(|low| (0xdc00..=0xdfff).contains(low));
                            match low {
                                Some(low) => {
                                    code = 0x10000 + ((code - 0xd800) << 10) + low - 0xdc00;
                                    i += 6;
                                }
                                None => code = 0xfffd,
                            }
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other as char),
                }
            } else {
                // Advance full UTF-8 char
                let ch = json[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            i += 1;
        }
        return None;
    }
    None
}

/// Extract the raw JSON `"id"` token (integer or quoted string) of a message. Only the
/// message's own member counts: a notification such as `$/cancelRequest` names another
/// request's id inside its `params`, and a notification is never answered.
fn json_get_id(json: &str) -> Option<String> {
    let value = object_member(json, "id")?;
    let bytes = value.as_bytes();
    if bytes.first() == Some(&b'"') {
        let mut i = 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return Some(value[..=i].to_string()),
                _ => i += 1,
            }
        }
        return None;
    }
    let end = bytes.iter().position(|b| !(b.is_ascii_digit() || *b == b'-')).unwrap_or(bytes.len());
    (end > 0).then(|| value[..end].to_string())
}

fn build_formatting_edits(uri: &str, src: &str) -> String {
    let Ok(formatted) = crate::fmt::format_source(src, uri) else {
        return "[]".to_string();
    };
    if src.replace("\r\n", "\n") == formatted {
        return "[]".to_string();
    }
    let lines: Vec<&str> = src.split('\n').collect();
    let end_line = lines.len().saturating_sub(1);
    let end_char = lines.last().map(|l| l.encode_utf16().count()).unwrap_or(0);
    format!(
        "[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}\"}}]",
        end_line,
        end_char,
        escape_json(&formatted)
    )
}

fn ident_at_position(src: &str, line: usize, character: usize) -> Option<String> {
    let target_line = src.split('\n').nth(line)?;
    let bytes = target_line.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let idx = byte_col(target_line, character).min(bytes.len().saturating_sub(1));
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut pos = idx;
    if !is_id(bytes[pos]) {
        if pos > 0 && is_id(bytes[pos - 1]) {
            pos -= 1;
        } else {
            return None;
        }
    }
    let mut start = pos;
    while start > 0 && is_id(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = pos + 1;
    while end < bytes.len() && is_id(bytes[end]) {
        end += 1;
    }
    Some(target_line[start..end].to_string())
}

fn build_hover(uri: &str, src: &str, line: usize, character: usize) -> Option<String> {
    let ident = ident_at_position(src, line, character)?;
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let ast = Parser::new(tokens, uri).parse_module().ok()?;

    for item in &ast.items {
        let vis = if matches!(item.vis, crate::ast::Visibility::Up) {
            "up "
        } else {
            ""
        };
        let sig = match &item.kind {
            ItemKind::FnDef {
                name,
                type_params,
                params,
                ret,
                ..
            } if name == &ident => {
                let tps = if type_params.is_empty() {
                    String::new()
                } else {
                    let parts: Vec<String> = type_params.iter().map(|tp| tp.name.clone()).collect();
                    format!("[{}]", parts.join(", "))
                };
                let ps: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                let r = if ret.is_some() { " -> ..." } else { "" };
                Some(format!("{vis}fn {name}{tps}({}){r}", ps.join(", ")))
            }
            ItemKind::ExternFn {
                dll, name, params, ..
            } if name == &ident => {
                let ps: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                Some(format!("{vis}extern {} fn {name}({})", crate::fmt::string_literal(dll), ps.join(", ")))
            }
            ItemKind::ExternVar { dll, name, .. } if name == &ident => {
                Some(format!("{vis}extern {} var {name}", crate::fmt::string_literal(dll)))
            }
            ItemKind::TypeDef { name, body, .. } if name == &ident => {
                let kind = match body {
                    TypeDefBody::Struct { fields, .. } => format!("struct ({} fields)", fields.len()),
                    TypeDefBody::Union(vars, _) => format!("union ({} variants)", vars.len()),
                    TypeDefBody::Interface(ms) => format!("interface ({} methods)", ms.len()),
                    TypeDefBody::Alias(_) => "type alias".to_string(),
                    TypeDefBody::Distinct(_) => "distinct type".to_string(),
                };
                Some(format!("{vis}type {name} // {kind}"))
            }
            ItemKind::Global { mutable, name, .. } if name == &ident => {
                let kw = if *mutable { "var" } else { "let" };
                Some(format!("{vis}{kw} {name}"))
            }
            _ => None,
        };
        if let Some(s) = sig {
            let md = format!("```strata\n{s}\n```");
            return Some(format!(
                "{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}",
                escape_json(&md)
            ));
        }
    }
    None
}

fn find_item_definition(uri: &str, src: &str, ident: &str, require_up: bool) -> Option<String> {
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let ast = Parser::new(tokens, uri).parse_module().ok()?;
    for item in &ast.items {
        if require_up && !matches!(item.vis, crate::ast::Visibility::Up) {
            continue;
        }
        let matched = match &item.kind {
            ItemKind::FnDef { name, .. }
            | ItemKind::ExternFn { name, .. }
            | ItemKind::ExternVar { name, .. }
            | ItemKind::TypeDef { name, .. }
            | ItemKind::Global { name, .. } => name == ident,
            _ => false,
        };
        if matched {
            let (line0, col0) = name_start(src, item.span, ident);
            let end_col = col0 + ident.encode_utf16().count().max(1);
            return Some(format!(
                "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                escape_json(uri),
                line0,
                col0,
                line0,
                end_col
            ));
        }
    }
    None
}

fn build_definition(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
) -> Option<String> {
    let ident = ident_at_position(src, line, character)?;
    if let Some(loc) = find_item_definition(uri, src, &ident, false) {
        return Some(loc);
    }
    // Cross-file lookup for `up`-exported symbols in other open documents
    let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
    other_uris.sort();
    for other_uri in other_uris {
        if let Some(other_src) = docs.get(other_uri)
            && let Some(loc) = find_item_definition(other_uri, other_src, &ident, true) {
                return Some(loc);
            }
    }
    None
}

fn prefix_at_position(src: &str, line: usize, character: usize) -> (String, bool) {
    let Some(target_line) = src.lines().nth(line) else {
        return (String::new(), false);
    };
    let bytes = target_line.as_bytes();
    let col = byte_col(target_line, character);
    let mut start = col;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    let after_dot = start > 0 && bytes[start - 1] == b'.';
    (target_line[start..col].to_string(), after_dot)
}

fn collect_ast_completions(
    uri: &str,
    src: &str,
    require_up: bool,
    after_dot: bool,
    prefix: &str,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<String>,
) {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return;
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return;
    };
    for item in &ast.items {
        if require_up && !matches!(item.vis, crate::ast::Visibility::Up) {
            continue;
        }
        if after_dot {
            match &item.kind {
                ItemKind::TypeDef {
                    body: TypeDefBody::Struct { fields, .. },
                    ..
                } => {
                    for f in fields {
                        if f.name.starts_with(prefix) && seen.insert(f.name.clone()) {
                            out.push(format!(
                                "{{\"label\":\"{}\",\"kind\":5,\"detail\":\"field\"}}",
                                escape_json(&f.name)
                            ));
                        }
                    }
                }
                ItemKind::FnDef { name, params, .. } if !params.is_empty() => {
                    let short = name.split_once('.').map(|(_, m)| m).unwrap_or(name.as_str());
                    if short.starts_with(prefix) && seen.insert(short.to_string()) {
                        out.push(format!(
                            "{{\"label\":\"{}\",\"kind\":2,\"detail\":\"method\"}}",
                            escape_json(short)
                        ));
                    }
                }
                _ => {}
            }
            continue;
        }
        let entry: Option<(&str, u32, &str)> = match &item.kind {
            ItemKind::FnDef { name, .. } => Some((name.as_str(), 3, "fn")),
            ItemKind::ExternFn { name, .. } => Some((name.as_str(), 3, "extern fn")),
            ItemKind::ExternVar { name, .. } => Some((name.as_str(), 6, "extern var")),
            ItemKind::TypeDef { name, body, .. } => {
                let (k, d) = match body {
                    TypeDefBody::Struct { .. } => (22, "struct"),
                    TypeDefBody::Union(..) => (13, "union"),
                    TypeDefBody::Interface(_) => (8, "interface"),
                    TypeDefBody::Alias(_) | TypeDefBody::Distinct(_) => (22, "type"),
                };
                Some((name.as_str(), k, d))
            }
            ItemKind::Global { mutable, name, .. } => {
                Some((name.as_str(), if *mutable { 6 } else { 21 }, if *mutable { "var" } else { "let" }))
            }
            _ => None,
        };
        if let Some((label, kind, detail)) = entry
            && label.starts_with(prefix) && seen.insert(label.to_string()) {
                out.push(format!(
                    "{{\"label\":\"{}\",\"kind\":{},\"detail\":\"{}\"}}",
                    escape_json(label),
                    kind,
                    detail
                ));
            }
    }
}

fn build_completions(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
) -> String {
    let (prefix, after_dot) = prefix_at_position(src, line, character);
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();

    collect_ast_completions(uri, src, false, after_dot, &prefix, &mut seen, &mut items);

    let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
    other_uris.sort();
    for other_uri in other_uris {
        if let Some(other_src) = docs.get(other_uri) {
            collect_ast_completions(other_uri, other_src, true, after_dot, &prefix, &mut seen, &mut items);
        }
    }

    if !after_dot {
        // Every built-in every module sees, from the compiler's own table.
        for b in crate::builtins::globals() {
            if b.name.starts_with(&prefix) && seen.insert(b.name.to_string()) {
                items.push(format!(
                    "{{\"label\":\"{}\",\"kind\":3,\"detail\":\"built-in: {}\"}}",
                    b.name,
                    crate::ide::escape_json(b.doc)
                ));
            }
        }
        const KEYWORDS: &[&str] = &[
            "fn", "type", "let", "var", "up", "use", "extern", "if", "else", "loop",
            "match", "return", "defer", "errdefer", "threadlocal", "break", "continue", "try", "catch", "as",
            "interface", "packed", "union", "test", "true", "false", "null", "snode", "ok", "err",
        ];
        for kw in KEYWORDS {
            if kw.starts_with(&prefix) && seen.insert((*kw).to_string()) {
                items.push(format!(
                    "{{\"label\":\"{}\",\"kind\":14,\"detail\":\"keyword\"}}",
                    kw
                ));
            }
        }
    }

    format!("[{}]", items.join(","))
}

fn find_ident_tokens(uri: &str, src: &str, ident: &str) -> Vec<(usize, usize, usize)> {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for tok in tokens {
        if let crate::lexer::TokenKind::Ident(name) = tok.kind
            && name == ident {
                let (line0, col0) = span_start(src, tok.span);
                hits.push((line0, col0, col0 + name.len()));
            }
    }
    hits
}

fn build_references(
    _uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
) -> String {
    let Some(ident) = ident_at_position(src, line, character) else {
        return "[]".to_string();
    };
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    let mut locs = Vec::new();
    for doc_uri in uris {
        if let Some(doc_src) = docs.get(doc_uri) {
            for (l, s, e) in find_ident_tokens(doc_uri, doc_src, &ident) {
                locs.push(format!(
                    "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                    escape_json(doc_uri),
                    l,
                    s,
                    l,
                    e
                ));
            }
        }
    }
    format!("[{}]", locs.join(","))
}

fn build_rename(
    _uri: &str,
    src: &str,
    line: usize,
    character: usize,
    new_name: &str,
    docs: &HashMap<String, String>,
) -> Option<String> {
    if new_name.is_empty()
        || !new_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let ident = ident_at_position(src, line, character)?;
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    let mut file_entries = Vec::new();
    for doc_uri in uris {
        if let Some(doc_src) = docs.get(doc_uri) {
            let hits = find_ident_tokens(doc_uri, doc_src, &ident);
            if hits.is_empty() {
                continue;
            }
            let edits: Vec<String> = hits
                .into_iter()
                .map(|(l, s, e)| {
                    format!(
                        "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}\"}}",
                        l,
                        s,
                        l,
                        e,
                        escape_json(new_name)
                    )
                })
                .collect();
            file_entries.push(format!(
                "\"{}\":[{}]",
                escape_json(doc_uri),
                edits.join(",")
            ));
        }
    }
    Some(format!("{{\"changes\":{{{}}}}}", file_entries.join(",")))
}

/// A type as it is written in source, by the formatter's own printer: a signature shown in
/// the editor is then one that could be written, parentheses and array lengths included.
fn format_type_expr(ty: &crate::ast::TypeExpr) -> String {
    crate::fmt::format_type(ty)
}

fn offset_at_position(src: &str, line: usize, character: usize) -> usize {
    let mut cur_line = 0usize;
    let mut line_start = 0usize;
    for (i, b) in src.bytes().enumerate() {
        if cur_line == line {
            let rest = &src[line_start..];
            let line_end = rest.find('\n').unwrap_or(rest.len());
            return line_start + byte_col(&rest[..line_end], character);
        }
        if b == b'\n' {
            cur_line += 1;
            line_start = i + 1;
        }
    }
    if cur_line == line {
        let rest = &src[line_start..];
        let line_end = rest.find('\n').unwrap_or(rest.len());
        return line_start + byte_col(&rest[..line_end], character);
    }
    src.len()
}

/// Find the enclosing function call `(callee_name, active_param_index)` at `(line, character)`.
fn find_call_context(src: &str, line: usize, character: usize) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    let cursor = offset_at_position(src, line, character).min(bytes.len());
    let mut i = cursor;
    let mut paren_depth: i32 = 0;
    let mut bracket_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    let mut commas: usize = 0;
    let mut open_paren: Option<usize> = None;

    while i > 0 {
        i -= 1;
        let b = bytes[i];
        // Skip string/char literals backwards
        if b == b'"' || b == b'\'' {
            let quote = b;
            while i > 0 {
                i -= 1;
                if bytes[i] == quote && (i == 0 || bytes[i - 1] != b'\\') {
                    break;
                }
            }
            continue;
        }
        match b {
            b')' => paren_depth += 1,
            b'(' => {
                if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 {
                    open_paren = Some(i);
                    break;
                }
                paren_depth -= 1;
            }
            b']' => bracket_depth += 1,
            b'[' if bracket_depth > 0 => {
                bracket_depth -= 1;
            }
            b'}' => brace_depth += 1,
            b'{' => {
                if brace_depth > 0 {
                    brace_depth -= 1;
                } else {
                    return None;
                }
            }
            b',' if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                commas += 1;
            }
            _ => {}
        }
    }

    let mut pos = open_paren?;
    while pos > 0 && bytes[pos - 1].is_ascii_whitespace() {
        pos -= 1;
    }
    // Skip optional generic type args `foo[T, U](...)`
    if pos > 0 && bytes[pos - 1] == b']' {
        let mut depth = 1i32;
        pos -= 1;
        while pos > 0 && depth > 0 {
            pos -= 1;
            if bytes[pos] == b']' {
                depth += 1;
            } else if bytes[pos] == b'[' {
                depth -= 1;
            }
        }
        while pos > 0 && bytes[pos - 1].is_ascii_whitespace() {
            pos -= 1;
        }
    }
    let end = pos;
    while pos > 0 && (bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_') {
        pos -= 1;
    }
    if pos == end {
        return None;
    }
    let callee = &src[pos..end];
    if matches!(callee, "if" | "loop" | "match" | "fn" | "return") {
        return None;
    }
    Some((callee.to_string(), commas))
}

fn find_fn_signature_in_src(
    uri: &str,
    src: &str,
    callee: &str,
    require_up: bool,
) -> Option<(String, Vec<String>)> {
    if let Ok(tokens) = Lexer::new(src, 0, uri).tokenize()
        && let Ok(ast) = Parser::new(tokens, uri).parse_module() {
            for item in &ast.items {
                if require_up && !matches!(item.vis, crate::ast::Visibility::Up) {
                    continue;
                }
                let vis = if matches!(item.vis, crate::ast::Visibility::Up) {
                    "up "
                } else {
                    ""
                };
                match &item.kind {
                    ItemKind::FnDef {
                        name,
                        type_params,
                        params,
                        ret,
                        ..
                    } if name == callee || name.ends_with(&format!(".{callee}")) => {
                        let tps = if type_params.is_empty() {
                            String::new()
                        } else {
                            let parts: Vec<String> = type_params
                                .iter()
                                .map(|tp| {
                                    if tp.bounds.is_empty() {
                                        tp.name.clone()
                                    } else {
                                        let bs: Vec<String> =
                                            tp.bounds.iter().map(format_type_expr).collect();
                                        format!("{}: {}", tp.name, bs.join(" + "))
                                    }
                                })
                                .collect();
                            format!("[{}]", parts.join(", "))
                        };
                        let param_labels: Vec<String> = params
                            .iter()
                            .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                            .collect();
                        let ret_str = match ret {
                            Some(r) => format!(" -> {}", format_type_expr(r)),
                            None => String::new(),
                        };
                        let label = format!("{vis}fn {name}{tps}({}){ret_str}", param_labels.join(", "));
                        return Some((label, param_labels));
                    }
                    ItemKind::ExternFn {
                        dll,
                        name,
                        params,
                        variadic,
                        ret,
                        ..
                    } if name == callee => {
                        let mut param_labels: Vec<String> = params
                            .iter()
                            .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                            .collect();
                        if *variadic {
                            param_labels.push("...".to_string());
                        }
                        let ret_str = match ret {
                            Some(r) => format!(" -> {}", format_type_expr(r)),
                            None => String::new(),
                        };
                        let label = format!(
                            "{vis}extern {} fn {name}({}){ret_str}",
                            crate::fmt::string_literal(dll),
                            param_labels.join(", ")
                        );
                        return Some((label, param_labels));
                    }
                    _ => {}
                }
            }
            return None;
        }

    // Fallback when the active buffer has an incomplete call (syntax error mid-typing):
    // scan top-level `fn <callee>(...)` / `up fn <callee>(...)` header lines directly.
    let needle = format!("fn {callee}");
    for raw_line in src.lines() {
        let trimmed = raw_line.trim();
        if require_up && !trimmed.starts_with("up ") {
            continue;
        }
        let Some(fn_pos) = trimmed.find(&needle) else {
            continue;
        };
        let after_name = &trimmed[fn_pos + needle.len()..];
        let after_gen = if after_name.starts_with('[') {
            match after_name.find(']') {
                Some(close_b) => &after_name[close_b + 1..],
                None => continue,
            }
        } else {
            after_name
        };
        if !after_gen.starts_with('(') {
            continue;
        }
        let Some(close_p) = after_gen.find(')') else {
            continue;
        };
        let params_inner = after_gen[1..close_p].trim();
        let param_labels: Vec<String> = if params_inner.is_empty() {
            Vec::new()
        } else {
            params_inner
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let header = trimmed.trim_end_matches('{').trim().to_string();
        return Some((header, param_labels));
    }
    None
}

fn build_signature_help(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
) -> Option<String> {
    let (callee, active_param) = find_call_context(src, line, character)?;

    let found = find_fn_signature_in_src(uri, src, &callee, false).or_else(|| {
        let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
        other_uris.sort();
        for other_uri in other_uris {
            if let Some(other_src) = docs.get(other_uri)
                && let Some(sig) = find_fn_signature_in_src(other_uri, other_src, &callee, true) {
                    return Some(sig);
                }
        }
        None
    })?;

    let (label, params) = found;
    let params_json: Vec<String> = params
        .iter()
        .map(|p| format!("{{\"label\":\"{}\"}}", escape_json(p)))
        .collect();
    let clamped_param = if params.is_empty() {
        0
    } else {
        active_param.min(params.len() - 1)
    };
    Some(format!(
        "{{\"signatures\":[{{\"label\":\"{}\",\"parameters\":[{}]}}],\"activeSignature\":0,\"activeParameter\":{}}}",
        escape_json(&label),
        params_json.join(","),
        clamped_param
    ))
}

fn build_workspace_symbols(query: &str, docs: &HashMap<String, String>) -> String {
    let q_lower = query.to_ascii_lowercase();
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    let mut entries = Vec::new();

    for uri in uris {
        let Some(src) = docs.get(uri) else {
            continue;
        };
        let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
            continue;
        };
        let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
            continue;
        };
        for item in &ast.items {
            let (kind_num, name) = match &item.kind {
                ItemKind::FnDef { name, .. } => (12, name.clone()),
                ItemKind::ExternFn { name, .. } => (12, name.clone()),
                ItemKind::ExternVar { name, .. } => (13, name.clone()),
                ItemKind::Global { mutable, name, .. } => {
                    (if *mutable { 13 } else { 14 }, name.clone())
                }
                ItemKind::TypeDef { name, body, .. } => {
                    let k = match body {
                        TypeDefBody::Struct { .. } => 23,
                        TypeDefBody::Union(..) => 10,
                        TypeDefBody::Interface(_) => 11,
                        TypeDefBody::Alias(_) | TypeDefBody::Distinct(_) => 23,
                    };
                    (k, name.clone())
                }
                ItemKind::Use { .. } | ItemKind::TestDef { .. } | ItemKind::Assert { .. } => continue,
            };
            if !q_lower.is_empty() && !name.to_ascii_lowercase().contains(&q_lower) {
                continue;
            }
            let (line0, col0) = name_start(src, item.span, &name);
            let end_col = col0 + name.encode_utf16().count().max(1);
            entries.push(format!(
                "{{\"name\":\"{}\",\"kind\":{},\"location\":{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}}}",
                escape_json(&name),
                kind_num,
                escape_json(uri),
                line0,
                col0,
                line0,
                end_col
            ));
        }
    }
    format!("[{}]", entries.join(","))
}

fn collect_fn_param_names(
    uri: &str,
    src: &str,
    require_up: bool,
    out: &mut HashMap<String, Vec<String>>,
) {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return;
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return;
    };
    for item in &ast.items {
        if require_up && !matches!(item.vis, crate::ast::Visibility::Up) {
            continue;
        }
        match &item.kind {
            ItemKind::FnDef { name, params, .. } | ItemKind::ExternFn { name, params, .. } => {
                let pnames: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                out.entry(name.clone()).or_insert_with(|| pnames.clone());
                if let Some((_, short)) = name.split_once('.') {
                    out.entry(short.to_string()).or_insert(pnames);
                }
            }
            _ => {}
        }
    }
}

fn collect_inlay_hints_expr(
    expr: &crate::ast::Expr,
    fn_params: &HashMap<String, Vec<String>>,
    mod_aliases: &std::collections::HashSet<String>,
    type_names: &std::collections::HashSet<String>,
    out: &mut Vec<(crate::diag::Span, String)>,
) {
    use crate::ast::ExprKind;
    match &expr.kind {
        ExprKind::Call { callee, args, .. } => {
            collect_inlay_hints_expr(callee, fn_params, mod_aliases, type_names, out);
            for a in args {
                collect_inlay_hints_expr(a, fn_params, mod_aliases, type_names, out);
            }
            let target: Option<(&str, usize)> = match &callee.kind {
                ExprKind::Ident(n) => Some((n.as_str(), 0)),
                ExprKind::Field { base, name } => match &base.kind {
                    ExprKind::Ident(b) if mod_aliases.contains(b) || type_names.contains(b) => {
                        Some((name.as_str(), 0))
                    }
                    ExprKind::Field { base: mb, .. }
                        if matches!(&mb.kind, ExprKind::Ident(m) if mod_aliases.contains(m)) =>
                    {
                        Some((name.as_str(), 0))
                    }
                    _ => Some((name.as_str(), 1)),
                },
                _ => None,
            };
            if let Some((cname, offset)) = target
                && let Some(pnames) = fn_params.get(cname) {
                    for (idx, arg) in args.iter().enumerate() {
                        let Some(pname) = pnames.get(idx + offset) else {
                            break;
                        };
                        if pname == "self" || pname == "_" {
                            continue;
                        }
                        if matches!(&arg.kind, ExprKind::Ident(an) if an == pname) {
                            continue;
                        }
                        out.push((arg.span, pname.clone()));
                    }
                }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_inlay_hints_expr(left, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_expr(right, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::Unary { expr: e, .. }
        | ExprKind::AddrOf(e)
        | ExprKind::Deref(e)
        | ExprKind::Cast { expr: e, .. }
        | ExprKind::Try(e)
        | ExprKind::Err(e)
        | ExprKind::Field { base: e, .. } => {
            collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::Ok(Some(e)) => {
            collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::Index { base, index } => {
            collect_inlay_hints_expr(base, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_expr(index, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            collect_inlay_hints_expr(cond, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_expr(then_expr, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_expr(else_expr, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::MatchExpr { scrutinee, arms } => {
            collect_inlay_hints_expr(scrutinee, fn_params, mod_aliases, type_names, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_inlay_hints_expr(g, fn_params, mod_aliases, type_names, out);
                }
                collect_inlay_hints_expr(&arm.value, fn_params, mod_aliases, type_names, out);
            }
        }
        ExprKind::Block { stmts, value } => {
            let block = crate::ast::Block { stmts: stmts.clone(), span: expr.span };
            collect_inlay_hints_block(&block, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_expr(value, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::Catch { expr: e, handler, .. } => {
            collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
            collect_inlay_hints_block(handler, fn_params, mod_aliases, type_names, out);
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                collect_inlay_hints_expr(fe, fn_params, mod_aliases, type_names, out);
            }
        }
        ExprKind::ArrayLit(elems) | ExprKind::TupleLit(elems) => {
            for e in elems {
                collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
            }
        }
        ExprKind::FnLit { body, .. } => {
            collect_inlay_hints_block(body, fn_params, mod_aliases, type_names, out);
        }
        _ => {}
    }
}

fn collect_inlay_hints_block(
    block: &crate::ast::Block,
    fn_params: &HashMap<String, Vec<String>>,
    mod_aliases: &std::collections::HashSet<String>,
    type_names: &std::collections::HashSet<String>,
    out: &mut Vec<(crate::diag::Span, String)>,
) {
    use crate::ast::StmtKind;
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::Let { init, .. } | StmtKind::LetTuple { init, .. } => {
                collect_inlay_hints_expr(init, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::Assign { target, value, .. } => {
                collect_inlay_hints_expr(target, fn_params, mod_aliases, type_names, out);
                collect_inlay_hints_expr(value, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::Expr(e) => {
                collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::Defer(s) | StmtKind::ErrDefer(s) => {
                let tmp = crate::ast::Block { stmts: vec![(**s).clone()], span: s.span };
                collect_inlay_hints_block(&tmp, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::Return(Some(e)) => {
                collect_inlay_hints_expr(e, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::If { cond, then_block, else_branch } => {
                collect_inlay_hints_expr(cond, fn_params, mod_aliases, type_names, out);
                collect_inlay_hints_block(then_block, fn_params, mod_aliases, type_names, out);
                if let Some(eb) = else_branch {
                    match &**eb {
                        crate::ast::ElseBranch::Block(b) => {
                            collect_inlay_hints_block(b, fn_params, mod_aliases, type_names, out);
                        }
                        crate::ast::ElseBranch::ElseIf(s) => {
                            let tmp = crate::ast::Block { stmts: vec![s.clone()], span: s.span };
                            collect_inlay_hints_block(&tmp, fn_params, mod_aliases, type_names, out);
                        }
                    }
                }
            }
            StmtKind::Loop { body, .. } => {
                collect_inlay_hints_block(body, fn_params, mod_aliases, type_names, out);
            }
            StmtKind::Match { scrutinee, arms } => {
                collect_inlay_hints_expr(scrutinee, fn_params, mod_aliases, type_names, out);
                for arm in arms {
                    collect_inlay_hints_block(&arm.body, fn_params, mod_aliases, type_names, out);
                }
            }
            _ => {}
        }
    }
}

fn build_inlay_hints(uri: &str, src: &str, docs: &HashMap<String, String>) -> String {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return "[]".to_string();
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return "[]".to_string();
    };
    let mut fn_params: HashMap<String, Vec<String>> = HashMap::new();
    collect_fn_param_names(uri, src, false, &mut fn_params);
    let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
    other_uris.sort();
    for other_uri in other_uris {
        if let Some(other_src) = docs.get(other_uri) {
            collect_fn_param_names(other_uri, other_src, true, &mut fn_params);
        }
    }

    let mut mod_aliases = std::collections::HashSet::new();
    let mut type_names = std::collections::HashSet::new();
    for item in &ast.items {
        match &item.kind {
            ItemKind::Use { path, alias, .. } => {
                let a = alias
                    .as_ref()
                    .or_else(|| path.last())
                    .cloned()
                    .unwrap_or_default();
                mod_aliases.insert(a);
            }
            ItemKind::TypeDef { name, .. } => {
                type_names.insert(name.clone());
            }
            _ => {}
        }
    }

    let mut found = Vec::new();
    for item in &ast.items {
        if let ItemKind::FnDef { body, .. } | ItemKind::TestDef { body, .. } = &item.kind {
            collect_inlay_hints_block(body, &fn_params, &mod_aliases, &type_names, &mut found);
        }
    }
    let out: Vec<String> = found
        .iter()
        .map(|(span, pname)| {
            let (line0, col0) = span_start(src, *span);
            format!(
                "{{\"position\":{{\"line\":{},\"character\":{}}},\"label\":\"{}:\"{}}}",
                line0,
                col0,
                escape_json(pname),
                ",\"kind\":2,\"paddingRight\":true"
            )
        })
        .collect();
    format!("[{}]", out.join(","))
}

fn json_get_usize(json: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let bytes = json.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = json[search_from..].find(&needle) {
        let mut i = search_from + rel + needle.len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            search_from = i;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > start {
            return json[start..i].parse::<usize>().ok();
        }
        search_from = i;
    }
    None
}
