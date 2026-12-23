//! Zero-dependency Language Server Protocol (LSP 3.17) server over JSON-RPC 2.0 (`strata lsp`).
//! Supports `initialize`, `textDocument/didOpen`, `textDocument/didChange`,
//! `textDocument/didClose`, `textDocument/publishDiagnostics`,
//! `textDocument/documentSymbol`, `shutdown`, and `exit`.
//!
//! A syntax error is shown as soon as an edit makes it. The rest of what `strata check` finds
//! (types, names, escapes, warnings) and the lint hints come from a thread of their own, which
//! checks the open documents with their imports and the editor's unsaved text once the edits
//! pause; meanwhile requests are answered, and a check an edit has overtaken is not shown.

use crate::quick::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
/// How long without an edit before it gives back the memory it holds for the next check.
const REST: Duration = Duration::from_secs(2);

/// What the thread answering requests and the checker's thread share.
struct Shared<'w, W> {
    out: Mutex<&'w mut W>,
    /// The edits so far: a check made for an earlier count is not shown.
    edits: AtomicU64,
    /// After `shutdown`, nothing more is checked or shown.
    stopped: AtomicBool,
    /// Each open document's lint hints, with the count of edits they were found at.
    hints: Mutex<HashMap<String, (u64, Vec<crate::lint::Hint>)>>,
    /// What each document's last check without an error learned of it: its expressions'
    /// types and its program's files. Kept while the document has an error, so that the
    /// line being typed is answered from the program as it last stood.
    facts: Mutex<HashMap<String, Arc<crate::lint::Facts>>>,
}

impl<W: Write> Shared<'_, W> {
    fn send(&self, json: &str) -> io::Result<()> {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        write_lsp_message(&mut **out, json)
    }

    fn current(&self, edit: u64) -> bool {
        !self.stopped.load(Ordering::SeqCst) && self.edits.load(Ordering::SeqCst) == edit
    }

    fn facts_of(&self, uri: &str) -> Option<Arc<crate::lint::Facts>> {
        self.facts.lock().unwrap_or_else(|e| e.into_inner()).get(uri).cloned()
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
        hints: Mutex::new(HashMap::default()),
        facts: Mutex::new(HashMap::default()),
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
    let mut docs: HashMap<String, String> = HashMap::default();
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
                    .and_then(|src| build_hover(&uri, src, line, character, &docs, shared.facts_of(&uri).as_deref()))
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
                    .and_then(|src| build_definition(&uri, src, line, character, &docs, shared.facts_of(&uri).as_deref()))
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
                    .map(|src| build_completions(&uri, src, line, character, &docs, shared.facts_of(&uri).as_deref()))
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
                let edit = match docs.get(&uri) {
                    Some(src) => build_rename(&uri, src, line, character, &new_name, &docs),
                    None => Err("the document is not open".to_string()),
                };
                // A rename that cannot be made is an error the editor shows (RequestFailed).
                let resp = match edit {
                    Ok(edit) => format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                        id.unwrap_or_else(|| "null".to_string()),
                        edit
                    ),
                    Err(why) => format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32803,\"message\":\"{}\"}}}}",
                        id.unwrap_or_else(|| "null".to_string()),
                        escape_json(&why)
                    ),
                };
                shared.send(&resp)?;
            }
            "textDocument/signatureHelp" => {
                let uri = json_get_string(&body, "uri").unwrap_or_default();
                let line = json_get_usize(&body, "line").unwrap_or(0);
                let character = json_get_usize(&body, "character").unwrap_or(0);
                let sig = docs
                    .get(&uri)
                    .and_then(|src| build_signature_help(&uri, src, line, character, &docs, shared.facts_of(&uri).as_deref()))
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
    let mut elsewhere: HashMap<String, Vec<String>> = HashMap::default();
    // For each document whose last check found no error, the files of its program as they
    // then stood: with none of them changed, it is not checked again (BUG 353).
    let mut seen: HashMap<String, crate::module::Inputs> = HashMap::default();
    // With no edit for a while, the memory of the last check goes back to Windows.
    let next = || match queue.recv_timeout(REST) {
        Err(mpsc::RecvTimeoutError::Timeout) => {
            crate::heap::rest();
            queue.recv().ok()
        }
        job => job.ok(),
    };
    while let Some(mut job) = next() {
        while let Ok(newer) = queue.recv_timeout(PAUSE) {
            job = newer;
        }
        check_job(&job, shared, lints, &mut elsewhere, &mut seen);
    }
}

/// A file's contents as they stand, by the hash a build knows a changed file by: an open
/// document's as the editor has them, any other file's as they are on disk (0 for one that
/// cannot be read). Each file is looked at once for one round of checks.
fn stamp(path: &std::path::Path, texts: &HashMap<std::path::PathBuf, &str>, known: &mut HashMap<std::path::PathBuf, u64>) -> u64 {
    if let Some(&at) = known.get(path) {
        return at;
    }
    let at = match texts.get(path) {
        Some(text) => crate::module::content_hash(text.as_bytes()),
        None => std::fs::read(path).map(|bytes| crate::module::content_hash(&bytes)).unwrap_or(0),
    };
    known.insert(path.to_path_buf(), at);
    at
}

/// Whether loading a program again would give the program `inputs` were recorded for: every
/// file it read holds what it held, and no file has appeared where an import was looked for
/// and not found. The open documents are asked first: they are in memory, and the one just
/// edited is nearly always what changed.
fn still_holds(inputs: &crate::module::Inputs, texts: &HashMap<std::path::PathBuf, &str>, known: &mut HashMap<std::path::PathBuf, u64>) -> bool {
    let (open, closed): (Vec<_>, Vec<_>) = inputs.files.iter().partition(|(file, _)| texts.contains_key(file));
    open.iter().all(|(file, was)| stamp(file, texts, known) == *was)
        && !inputs.missed.iter().any(|place| texts.contains_key(place) || place.is_file())
        && closed.iter().all(|(file, was)| stamp(file, texts, known) == *was)
}

fn check_job<W: Write>(
    job: &Job,
    shared: &Shared<'_, W>,
    lints: bool,
    elsewhere: &mut HashMap<String, Vec<String>>,
    seen: &mut HashMap<String, crate::module::Inputs>,
) {
    let path_of = |uri: &str| buffer_path(uri).map(|p| identity_or_self(&p));
    let texts: HashMap<_, _> = job.docs.iter().filter_map(|(u, s)| Some((path_of(u)?, s.as_str()))).collect();
    let mut stamps: HashMap<std::path::PathBuf, u64> = HashMap::default();
    seen.retain(|uri, _| job.docs.contains_key(uri));
    {
        let mut facts = shared.facts.lock().unwrap_or_else(|e| e.into_inner());
        facts.retain(|uri, _| job.docs.contains_key(uri));
    }
    let buffers: HashMap<_, _> = job.docs.iter().filter_map(|(u, s)| Some((buffer_path(u)?, s.as_str()))).collect();
    let open: HashMap<_, _> = job.docs.keys().filter_map(|u| Some((path_of(u)?, u.as_str()))).collect();
    let mut order: Vec<&String> = job.docs.keys().filter(|u| Some(*u) != job.first.as_ref()).collect();
    order.sort();
    if let Some(first) = job.first.as_ref().filter(|u| job.docs.contains_key(*u)) {
        order.insert(0, first);
    }
    // A closed document's errors shown in other files go with it.
    let closed: Vec<String> = elsewhere.keys().filter(|u| !job.docs.contains_key(*u)).cloned().collect();
    for uri in closed {
        for file in elsewhere.remove(&uri).unwrap_or_default() {
            if !elsewhere.values().any(|v| v.contains(&file)) && shared.current(job.edit) {
                let _ = shared.send(&publish(&file, &[]));
            }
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
        // Nothing its program is made of has changed since its last check: what was shown
        // for it stands, and its hints are this edit's too.
        if let Some(inputs) = seen.get(uri)
            && still_holds(inputs, &texts, &mut stamps)
        {
            if let Some(entry) = shared.hints.lock().unwrap_or_else(|e| e.into_inner()).get_mut(uri) {
                entry.0 = job.edit;
            }
            continue;
        }
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::lint::check_buffer(&path, src, buffers.clone())
        }));
        // A failure of the compiler's own has been reported on standard error; the editor goes on.
        let Ok(checked) = checked else { continue };
        let here = identity_or_self(&path);
        let mut entries = Vec::new();
        let mut hints = Vec::new();
        let mut others: std::collections::BTreeMap<std::path::PathBuf, Vec<String>> = Default::default();
        seen.remove(uri);
        // What this check read, kept only once its result has been shown: a check an edit
        // overtakes shows nothing, and the document must be checked again, not passed over.
        let mut read: Option<crate::module::Inputs> = None;
        match checked {
            Ok(found) => {
                // What the loader read, by the names the open documents go by; and what it
                // read just now is how each of those files stands for the rest of this round.
                let files: Vec<_> = found.facts.inputs.files.iter().map(|(file, hash)| (identity_or_self(file), *hash)).collect();
                for (file, hash) in &files {
                    stamps.entry(file.clone()).or_insert(*hash);
                }
                read = Some(crate::module::Inputs { files, missed: found.facts.inputs.missed.clone() });
                shared.facts.lock().unwrap_or_else(|e| e.into_inner()).insert(uri.clone(), Arc::new(found.facts));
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
            Err(errors) => {
                for error in errors.iter() {
                    let file = identity_or_self(std::path::Path::new(&error.file_name));
                    if file == here || error.file_name.is_empty() {
                        entries.push(diagnostic_entry(src, error, 1));
                    } else if !open.contains_key(&file) {
                        // An open document shows its own errors; another file's are shown in it.
                        let text = std::fs::read_to_string(&file).unwrap_or_default();
                        others.entry(file).or_default().push(diagnostic_entry(&text, error, 1));
                    }
                }
            }
        }
        let mut out = shared.out.lock().unwrap_or_else(|e| e.into_inner());
        if !shared.current(job.edit) {
            return;
        }
        let mut messages = vec![publish(uri, &entries)];
        let before = elsewhere.remove(uri).unwrap_or_default();
        if !others.is_empty() {
            messages.extend(others.iter().map(|(file, entries)| publish(&path_uri(file), entries)));
            elsewhere.insert(uri.clone(), others.keys().map(|file| path_uri(file)).collect());
        }
        for old in before.iter().filter(|old| !elsewhere.values().any(|v| v.contains(old))) {
            messages.push(publish(old, &[]));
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
        if let Some(read) = read {
            seen.insert(uri.clone(), read);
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
    let line0 = diag.span.line().saturating_sub(1);
    let byte0 = diag.span.col().saturating_sub(1);
    let byte_end = byte0 + (diag.span.end().saturating_sub(diag.span.start())).max(1);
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
        lint_range(src, hint.span.start(), hint.span.end()), hint.code, escape_json(hint.message)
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
    let decl = src.get(span.start()..span.end().min(src.len())).unwrap_or("");
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut from = 0;
    while let Some(rel) = decl.get(from..).and_then(|rest| rest.find(name)) {
        let at = from + rel;
        let before_ok = at == 0 || !is_ident(decl.as_bytes()[at - 1]);
        let after = at + name.len();
        let after_ok = after >= decl.len() || !is_ident(decl.as_bytes()[after]);
        // In `extern "gfx.dll" fn gfx()` the name is not the DLL's.
        let in_text = decl[..at].bytes().filter(|&b| b == b'"').count() % 2 == 1;
        if before_ok && after_ok && !in_text && !name.is_empty() {
            return byte_position(src, span.start() + at);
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
    let line = span.line().saturating_sub(1);
    (line, utf16_col(src, line, span.col().saturating_sub(1)))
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
        let a = lint_position(src, hint.span.start());
        let b = lint_position(src, hint.span.end());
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
            ItemKind::TestDef { name, bench, .. } => (12, format!("{} \"{}\"", if *bench { "bench" } else { "test" }, literal_text(name))),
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
        let (end_line, end_col) = byte_position(src, item.span.end());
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
        let text = &src[group.span.start()..group.span.end()];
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

/// A declaration as an editor shows it: `up fn first(n: i64) -> i64`. `None` for an item
/// that declares no name.
fn item_signature(item: &crate::ast::Item) -> Option<(String, String)> {
    let vis = if matches!(item.vis, crate::ast::Visibility::Up) { "up " } else { "" };
    let params_of = |params: &[crate::ast::Param]| params.iter().map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty))).collect::<Vec<_>>().join(", ");
    let ret_of = |ret: &Option<crate::ast::TypeExpr>| ret.as_ref().map(|r| format!(" -> {}", format_type_expr(r))).unwrap_or_default();
    match &item.kind {
        ItemKind::FnDef { name, type_params, params, ret, .. } => {
            let tps = if type_params.is_empty() {
                String::new()
            } else {
                format!("[{}]", type_params.iter().map(|tp| tp.name.clone()).collect::<Vec<_>>().join(", "))
            };
            Some((name.clone(), format!("{vis}fn {name}{tps}({}){}", params_of(params), ret_of(ret))))
        }
        ItemKind::ExternFn { dll, name, params, variadic, ret, .. } => {
            let mut ps = params_of(params);
            if *variadic {
                ps.push_str(if ps.is_empty() { "..." } else { ", ..." });
            }
            Some((name.clone(), format!("{vis}extern {} fn {name}({ps}){}", crate::fmt::string_literal(dll), ret_of(ret))))
        }
        ItemKind::ExternVar { dll, name, ty } => Some((name.clone(), format!("{vis}extern {} var {name}: {}", crate::fmt::string_literal(dll), format_type_expr(ty)))),
        ItemKind::TypeDef { name, body, .. } => {
            let kind = match body {
                TypeDefBody::Struct { fields, .. } => format!("struct ({} fields)", fields.len()),
                TypeDefBody::Union(vars, _) => format!("union ({} variants)", vars.len()),
                TypeDefBody::Interface(ms) => format!("interface ({} methods)", ms.len()),
                TypeDefBody::Alias(_) => "type alias".to_string(),
                TypeDefBody::Distinct(_) => "distinct type".to_string(),
            };
            Some((name.clone(), format!("{vis}type {name} // {kind}")))
        }
        ItemKind::Global { mutable, name, ty, .. } => {
            let kw = if *mutable { "var" } else { "let" };
            let ty = ty.as_ref().map(|t| format!(": {}", format_type_expr(t))).unwrap_or_default();
            Some((name.clone(), format!("{vis}{kw} {name}{ty}")))
        }
        _ => None,
    }
}

/// Where something is declared and how its declaration reads.
struct Decl {
    uri: String,
    place: Place,
    sig: String,
}

impl Decl {
    fn location(&self) -> String {
        let (line, start, end) = self.place;
        format!(
            "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{line},\"character\":{start}}},\"end\":{{\"line\":{line},\"character\":{end}}}}}}}",
            escape_json(&self.uri)
        )
    }
}

/// The declaration of `name` in the module whose text is `src`: an item of that name, or
/// for `Type.member` a method declared `fn Type.member` or a field of the record `Type`.
fn decl_in(uri: &str, src: &str, name: &str, require_up: bool) -> Option<Decl> {
    let last = name.rsplit('.').next().unwrap_or(name);
    if last.is_empty() || !src.contains(last) {
        return None;
    }
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let ast = Parser::new(tokens, uri).parse_module().ok()?;
    let width = last.encode_utf16().count().max(1);
    for item in &ast.items {
        let hidden = require_up && !matches!(item.vis, crate::ast::Visibility::Up);
        if let Some((item_name, sig)) = item_signature(item)
            && item_name == name
            && !hidden
        {
            // The name as written, and of `Type.member` its last part.
            let (line, col) = name_start(src, item.span, name);
            let col = col + name.encode_utf16().count() - last.encode_utf16().count();
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig });
        }
        if let (Some((owner, member)), ItemKind::TypeDef { name: ty, body: TypeDefBody::Struct { fields, .. }, .. }) = (name.rsplit_once('.'), &item.kind)
            && ty == owner
            && let Some(field) = fields.iter().find(|f| f.name == member)
        {
            let (line, col) = name_start(src, field.span, member);
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig: format!("{member}: {}", format_type_expr(&field.ty)) });
        }
    }
    None
}

/// The declaration of `name` among the open documents, as they stand, and then the files
/// of the document's program (`files`), the libraries' included.
fn decl_among(name: &str, docs: &HashMap<String, String>, files: &[std::path::PathBuf], require_up: bool) -> Option<Decl> {
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    let mut open = Vec::new();
    for doc_uri in uris {
        if let Some(found) = decl_in(doc_uri, &docs[doc_uri], name, require_up) {
            return Some(found);
        }
        open.extend(buffer_path(doc_uri).map(|p| identity_or_self(&p)));
    }
    for file in files {
        let file = identity_or_self(file);
        if open.contains(&file) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&file)
            && let Some(found) = decl_in(&path_uri(&file), &text, name, require_up)
        {
            return Some(found);
        }
    }
    None
}

/// The type the last check gave the expression written at `start..end` of `src`. In the
/// text that was checked, the expression at that very place; in a text edited since, the
/// nearest one written the same.
fn kind_of<'f>(facts: &'f crate::lint::Facts, src: &str, start: usize, end: usize) -> Option<&'f crate::lint::Kind> {
    let text = src.get(start..end).filter(|t| !t.is_empty())?;
    let found = if facts.src == src {
        facts.exprs.iter().find(|e| e.0 == start && e.1 == end)
    } else {
        let line = src[..start].bytes().filter(|&b| b == b'\n').count();
        facts.exprs.iter().filter(|e| facts.src.get(e.0..e.1) == Some(text)).min_by_key(|e| facts.line_of(e.0).abs_diff(line))
    };
    found.map(|e| &facts.kinds[e.2])
}

/// Where the chain of names that comes before `end` begins: `a.b.` in `a.b.name`. A range's
/// `..` is no part of one: `p.` in `i..p.len`.
fn chain_start(bytes: &[u8], end: usize) -> usize {
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut chain = end;
    while chain > 0 && (is_id(bytes[chain - 1]) || (bytes[chain - 1] == b'.' && !(chain > 1 && bytes[chain - 2] == b'.'))) {
        chain -= 1;
    }
    chain
}

/// The name at the cursor and the chain of names it ends (`a.b.name`), as byte offsets of
/// `src`: where the chain starts, where the name starts and where it ends.
fn chain_at(src: &str, line: usize, character: usize) -> Option<(usize, usize, usize)> {
    let bytes = src.as_bytes();
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut at = offset_at_position(src, line, character).min(bytes.len());
    if at >= bytes.len() || !is_id(bytes[at]) {
        if at > 0 && is_id(bytes[at - 1]) {
            at -= 1;
        } else {
            return None;
        }
    }
    let (mut start, mut end) = (at, at + 1);
    while start > 0 && is_id(bytes[start - 1]) {
        start -= 1;
    }
    while end < bytes.len() && is_id(bytes[end]) {
        end += 1;
    }
    let mut chain = chain_start(bytes, start);
    // `f().x` and `.5`: a chain starts with a name.
    while chain < start && (bytes[chain] == b'.' || bytes[chain].is_ascii_digit()) {
        chain += 1;
        while chain < start && bytes[chain - 1] != b'.' {
            chain += 1;
        }
    }
    Some((chain.min(start), start, end))
}

/// What the name at the cursor is: where it is declared, and what an editor shows for it.
struct Answer {
    decl: Option<(String, Place)>,
    hover: Option<String>,
}

/// Answer for the name at the cursor from the checked program (BUG 352): a local by the
/// declaration its tokens give it and the type the checker gave it; a member by its
/// receiver's type, or its receiver's module; any other name by its declaration in this
/// document, an open one, or a file of the program.
fn answer_at(uri: &str, src: &str, line: usize, character: usize, docs: &HashMap<String, String>, facts: Option<&crate::lint::Facts>) -> Option<Answer> {
    use crate::names::Name;
    let (chain, start, end) = chain_at(src, line, character)?;
    let name = &src[start..end];
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let index = tokens.iter().position(|t| crate::names::word(t).is_some_and(|(_, from)| t.span.start() + from == start))?;
    let names = crate::names::resolve(&tokens);
    let typed = |from: usize, to: usize| facts.and_then(|f| kind_of(f, src, from, to));
    let files: &[std::path::PathBuf] = facts.map(|f| f.files.as_slice()).unwrap_or(&[]);
    let of_decl = |d: Decl| Answer { decl: Some((d.uri, d.place)), hover: Some(d.sig) };
    match names.get(index).copied().flatten() {
        Some(Name::Local(decl)) => {
            // Its type where it is used; at its declaration, the type its uses have.
            let kind = typed(start, end).or_else(|| {
                (0..tokens.len()).filter(|&j| names[j] == Some(Name::Local(decl)) && j != decl).find_map(|j| typed(tokens[j].span.start(), tokens[j].span.end()))
            });
            Some(Answer { decl: Some((uri.to_string(), place_of(src, &tokens[decl], name.encode_utf16().count()))), hover: kind.map(|k| format!("{name}: {}", k.text)) })
        }
        Some(Name::Member) if chain < start => {
            let receiver = &src[chain..start - 1];
            // `io.println`: an item of the module the receiver names.
            let receiver_token = tokens.iter().position(|t| t.span.start() == chain);
            let is_local = receiver_token.is_some_and(|j| matches!(names[j], Some(Name::Local(_))));
            if !receiver.contains('.')
                && !is_local
                && let Some(parts) = use_of_alias(&tokens, receiver)
                && let Some((module_uri, module_src)) = module_document(buffer_path(uri).as_deref(), &parts, docs)
            {
                return decl_in(&module_uri, &module_src, name, true).map(of_decl);
            }
            // `v.push`, `p.x`: a method or a field of what the receiver is.
            let kind = typed(chain, start - 1);
            let whole = typed(chain, end).map(|k| format!("{}: {}", &src[chain..end], k.text));
            if let Some(kind) = kind {
                let field = kind.fields.iter().find(|(f, _)| f == name).map(|(f, ty)| format!("{f}: {ty}"));
                let decl = kind.record.as_ref().and_then(|record| decl_among(&format!("{record}.{name}"), docs, files, false));
                if field.is_some() || decl.is_some() {
                    let hover = field.or_else(|| decl.as_ref().map(|d| d.sig.clone()));
                    return Some(Answer { decl: decl.map(|d| (d.uri, d.place)), hover });
                }
            }
            // `Type.make`, `lib.Type.make`: a function of the type the receiver names.
            let owner = receiver.rsplit('.').next().unwrap_or(receiver);
            if let Some(found) = decl_among(&format!("{owner}.{name}"), docs, files, false) {
                return Some(of_decl(found));
            }
            whole.map(|hover| Answer { decl: None, hover: Some(hover) })
        }
        _ => {
            if let Some(found) = decl_in(uri, src, name, false) {
                return Some(of_decl(found));
            }
            let others: HashMap<String, String> = docs.iter().filter(|(u, _)| u.as_str() != uri).map(|(u, s)| (u.clone(), s.clone())).collect();
            if let Some(found) = decl_among(name, &others, files, true) {
                return Some(of_decl(found));
            }
            typed(start, end).map(|k| Answer { decl: None, hover: Some(format!("{name}: {}", k.text)) })
        }
    }
}

fn build_hover(uri: &str, src: &str, line: usize, character: usize, docs: &HashMap<String, String>, facts: Option<&crate::lint::Facts>) -> Option<String> {
    let text = match answer_at(uri, src, line, character, docs, facts).and_then(|a| a.hover) {
        Some(text) => text,
        None => {
            // No tokens to go by (the text does not lex): an item of this document by its name.
            let ident = ident_at_position(src, line, character)?;
            let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
            let ast = Parser::new(tokens, uri).parse_module().ok()?;
            ast.items.iter().filter_map(item_signature).find(|(name, _)| *name == ident)?.1
        }
    };
    let md = format!("```strata\n{text}\n```");
    Some(format!("{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}", escape_json(&md)))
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
    facts: Option<&crate::lint::Facts>,
) -> Option<String> {
    if let Some((decl_uri, place)) = answer_at(uri, src, line, character, docs, facts).and_then(|a| a.decl) {
        return Some(Decl { uri: decl_uri, place, sig: String::new() }.location());
    }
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
    seen: &mut crate::quick::HashSet<String>,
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

/// What can follow the `.` at the cursor, when what is before it is known (BUG 352): the
/// `up` items of the module it names, or the fields and methods of the type the last check
/// gave it. `None` when it is neither.
fn member_completions(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    prefix: &str,
    docs: &HashMap<String, String>,
    facts: Option<&crate::lint::Facts>,
) -> Option<Vec<String>> {
    let bytes = src.as_bytes();
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let dot = offset_at_position(src, line, character).checked_sub(prefix.len() + 1)?;
    if bytes.get(dot) != Some(&b'.') {
        return None;
    }
    let chain = chain_start(bytes, dot);
    let receiver = src.get(chain..dot).filter(|r| !r.is_empty() && !r.starts_with('.') && !r.as_bytes()[0].is_ascii_digit())?;
    let mut seen = crate::quick::HashSet::default();
    let mut items = Vec::new();
    // A module's alias, unless a local of that name hides it. The text being typed may not
    // lex whole; what does is enough to find the `use`.
    if !receiver.contains('.')
        && let Ok(tokens) = Lexer::new(src, 0, uri).tokenize()
        && let Some(parts) = use_of_alias(&tokens, receiver)
        && facts.and_then(|f| kind_of(f, src, chain, dot)).is_none()
        && let Some((module_uri, module_src)) = module_document(buffer_path(uri).as_deref(), &parts, docs)
    {
        collect_ast_completions(&module_uri, &module_src, true, false, prefix, &mut seen, &mut items);
        // A method is reached through its type, not the module.
        items.retain(|item| !item.split("\"label\":\"").nth(1).and_then(|rest| rest.split('"').next()).is_some_and(|label| label.contains('.')));
        return Some(items);
    }
    let facts = facts?;
    let kind = kind_of(facts, src, chain, dot)?;
    for (field, ty) in &kind.fields {
        if field.starts_with(prefix) && seen.insert(field.clone()) {
            items.push(format!("{{\"label\":\"{}\",\"kind\":5,\"detail\":\"{}\"}}", escape_json(field), escape_json(ty)));
        }
    }
    if let Some(record) = &kind.record {
        // Its methods, wherever in the program they are declared: `fn Record.name`.
        let lead = format!("fn {record}.");
        let mut scan = |text: &str| {
            let mut from = 0;
            while let Some(rel) = text[from..].find(&lead) {
                let at = from + rel + lead.len();
                let len = text[at..].bytes().take_while(|&b| is_id(b)).count();
                let method = &text[at..at + len];
                let whole = from + rel == 0 || !is_id(text.as_bytes()[from + rel - 1]);
                if whole && !method.is_empty() && method.starts_with(prefix) && seen.insert(method.to_string()) {
                    items.push(format!("{{\"label\":\"{}\",\"kind\":2,\"detail\":\"method of {}\"}}", escape_json(method), escape_json(record)));
                }
                from = at;
            }
        };
        let mut open = Vec::new();
        let mut uris: Vec<&String> = docs.keys().collect();
        uris.sort();
        for doc_uri in uris {
            scan(&docs[doc_uri]);
            open.extend(buffer_path(doc_uri).map(|p| identity_or_self(&p)));
        }
        for file in &facts.files {
            let file = identity_or_self(file);
            if !open.contains(&file)
                && let Ok(text) = std::fs::read_to_string(&file)
            {
                scan(&text);
            }
        }
    }
    (!items.is_empty() || kind.record.is_some()).then_some(items)
}

fn build_completions(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
    facts: Option<&crate::lint::Facts>,
) -> String {
    let (prefix, after_dot) = prefix_at_position(src, line, character);
    let mut seen = crate::quick::HashSet::default();
    let mut items = Vec::new();
    if after_dot && let Some(found) = member_completions(uri, src, line, character, &prefix, docs, facts) {
        return format!("[{}]", found.join(","));
    }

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
            "interface", "packed", "union", "test", "bench", "true", "false", "null", "snode", "ok", "err",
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

/// One place a name is written: its line and its first and last column, as the editor counts.
type Place = (usize, usize, usize);

/// Where the name under the cursor is written, document by document, and what it is.
struct Found {
    name: String,
    what: crate::names::Name,
    /// Whether the name is declared in the cursor's own document, as an item of its module.
    declared_here: bool,
    places: Vec<(String, Vec<Place>)>,
    /// Where a pattern binds a name by naming a field alone (`P { x, &y }`): what of the text a
    /// new name takes the place of, and what goes before it (`x: `, `y: &`).
    short: Vec<(Place, Place, String)>,
}

fn place_of(src: &str, tok: &crate::lexer::Token, len: usize) -> Place {
    let (line0, col0) = span_start(src, tok.span);
    let col0 = col0 + crate::names::word(tok).map_or(0, |(_, from)| from);
    (line0, col0, col0 + len)
}

/// Where each folder's files take library code from, asked once for one answer.
#[derive(Default)]
struct Kits(std::cell::RefCell<HashMap<std::path::PathBuf, Option<crate::locate::Libraries>>>);

impl Kits {
    /// The file a build reads for `use parts` in the file at `importer`, where it names library code.
    fn file_of(&self, importer: Option<&std::path::Path>, parts: &[&str]) -> Option<std::path::PathBuf> {
        if parts.len() < 2 || !matches!(parts[0], "std" | "kit") {
            return None;
        }
        let folder = importer.and_then(|path| path.parent()).unwrap_or(std::path::Path::new(""));
        let mut known = self.0.borrow_mut();
        let libraries = known.entry(folder.to_path_buf()).or_insert_with(|| {
            let own = importer.and_then(|path| crate::project::libraries_for(path).ok().flatten());
            own.or_else(crate::locate::Libraries::find)
        });
        libraries.as_ref()?.file_of(parts)
    }
}

/// Whether `use a.b.c`, written in the file at `importer`, names the module in the file at
/// `target`: a library's module or the file beside the importer first, as a build looks, and
/// otherwise (a document with no file, say) by the end of the target's path.
fn use_names(importer: Option<&std::path::Path>, parts: &[&str], target: &std::path::Path, kits: &Kits) -> bool {
    if parts.is_empty() {
        return false;
    }
    if let Some(file) = kits.file_of(importer, parts).filter(|file| file.is_file()) {
        return identity_or_self(&file) == target;
    }
    if let Some(dir) = importer.and_then(|p| p.parent()) {
        let mut beside = dir.to_path_buf();
        parts.iter().for_each(|part| beside.push(part));
        beside.set_extension("str");
        if beside.is_file() {
            return identity_or_self(&beside) == target;
        }
    }
    let mut held: Vec<String> = target.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    held.reverse();
    parts.len() <= held.len() && parts.iter().rev().zip(held.iter()).all(|(part, held)| part.to_lowercase() == *held)
}

/// The parts of the `use` in `tokens` that gives a module the name `alias`.
fn use_of_alias(tokens: &[crate::lexer::Token], alias: &str) -> Option<Vec<String>> {
    use crate::lexer::TokenKind as K;
    let mut i = 0;
    while i < tokens.len() {
        if matches!(tokens[i].kind, K::Use) {
            let mut parts: Vec<String> = Vec::new();
            let mut k = i + 1;
            while let Some(K::Ident(part)) = tokens.get(k).map(|t| &t.kind) {
                parts.push(part.clone());
                if !matches!(tokens.get(k + 1).map(|t| &t.kind), Some(K::Dot)) {
                    k += 1;
                    break;
                }
                k += 2;
            }
            let named = match (tokens.get(k).map(|t| &t.kind), tokens.get(k + 1).map(|t| &t.kind)) {
                (Some(K::As), Some(K::Ident(given))) => Some(given.as_str()),
                _ => parts.last().map(|p| p.as_str()),
            };
            if named == Some(alias) {
                return Some(parts);
            }
            i = k;
        } else {
            i += 1;
        }
    }
    None
}

/// The document of the module `use parts` names from the file at `importer`: an open one, as
/// it stands, or the file a build would read.
fn module_document(importer: Option<&std::path::Path>, parts: &[String], docs: &HashMap<String, String>) -> Option<(String, String)> {
    let parts: Vec<&str> = parts.iter().map(|p| p.as_str()).collect();
    let kits = Kits::default();
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    for doc_uri in uris {
        if let Some(path) = buffer_path(doc_uri)
            && use_names(importer, &parts, &identity_or_self(&path), &kits)
        {
            return Some((doc_uri.clone(), docs[doc_uri].clone()));
        }
    }
    let beside = importer.and_then(|p| p.parent()).map(|dir| {
        let mut path = parts.iter().fold(dir.to_path_buf(), |at, part| at.join(part));
        path.set_extension("str");
        path
    });
    kits.file_of(importer, &parts).into_iter().chain(beside).find_map(|path| {
        let text = std::fs::read_to_string(&path).ok()?;
        Some((path_uri(&identity_or_self(&path)), text))
    })
}

/// The names a module's tokens give to the module at `target`: for each `use` of it, the name
/// it goes by there (its last part, or what follows `as`). And for each `use` of the item
/// `name` of it by itself (`use dir.module.name`), the token of that last part and whether the
/// item keeps its own name there. Then whether an `up use` hands the item on under its name, so
/// that this module's users reach it here.
fn uses_of(tokens: &[crate::lexer::Token], importer: Option<&std::path::Path>, target: &std::path::Path, name: &str, kits: &Kits) -> (Vec<String>, Vec<(usize, bool)>, bool) {
    use crate::lexer::TokenKind as K;
    let names_target = |parts: &[&str]| use_names(importer, parts, target, kits);
    let mut aliases = Vec::new();
    let mut items = Vec::new();
    let mut lifted = false;
    let mut i = 0;
    while i < tokens.len() {
        if !matches!(tokens[i].kind, K::Use) {
            i += 1;
            continue;
        }
        let up = i > 0 && matches!(tokens[i - 1].kind, K::Up);
        let mut parts: Vec<(&str, usize)> = Vec::new();
        let mut k = i + 1;
        while let Some(K::Ident(part)) = tokens.get(k).map(|t| &t.kind) {
            parts.push((part.as_str(), k));
            if !matches!(tokens.get(k + 1).map(|t| &t.kind), Some(K::Dot)) {
                k += 1;
                break;
            }
            k += 2;
        }
        let alias = match (tokens.get(k).map(|t| &t.kind), tokens.get(k + 1).map(|t| &t.kind)) {
            (Some(K::As), Some(K::Ident(alias))) => Some(alias.as_str()),
            _ => None,
        };
        let path: Vec<&str> = parts.iter().map(|(part, _)| *part).collect();
        if names_target(&path) {
            aliases.push(alias.or(path.last().copied()).unwrap_or_default().to_string());
            lifted |= up;
        } else if path.len() >= 2 && path[path.len() - 1] == name && names_target(&path[..path.len() - 1]) {
            items.push((parts[parts.len() - 1].1, alias.is_none()));
            lifted |= up && alias.is_none();
        }
        i = k;
    }
    (aliases, items, lifted)
}

/// The `.str` files of the project that holds `path`: those under the outermost folder with a
/// `strata.toml` at or above it, build output and hidden folders left out. A file in no
/// project has the files beside it and no more: the folders below it are not this program's.
fn project_sources(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let beside = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut root = None;
    let mut dir = beside.clone();
    loop {
        if dir.join(crate::project::MANIFEST_NAME).is_file() {
            root = Some(dir.clone());
        }
        if !dir.pop() {
            break;
        }
    }
    let whole = root.is_some();
    let mut found = Vec::new();
    let mut folders = vec![root.unwrap_or(beside)];
    let mut read = 0;
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            read += 1;
            if read > 200_000 {
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".str") {
                found.push(path);
            } else if whole && !name.starts_with('.') && name != "build" && name != "target" && path.is_dir() {
                folders.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Whether `tokens` declare `name` as an item of their module, and whether with `up`.
fn declared_item(tokens: &[crate::lexer::Token], name: &str) -> Option<bool> {
    use crate::lexer::TokenKind as K;
    let mut depth = 0i32;
    for (i, tok) in tokens.iter().enumerate() {
        match &tok.kind {
            K::LBrace => depth += 1,
            K::RBrace => depth -= 1,
            K::Fn | K::Type | K::Let | K::Var if depth <= 1 => {
                let named = matches!(tokens.get(i + 1).map(|t| &t.kind), Some(K::Ident(n)) if n == name);
                let method = matches!(tokens.get(i + 2).map(|t| &t.kind), Some(K::Dot));
                // Inside a block only a `snode`'s members are items; a function's `let` is not.
                if named && !method && (depth == 0 || matches!(tok.kind, K::Fn)) {
                    let up = (1..=3).any(|back| i >= back && matches!(tokens[i - back].kind, K::Up));
                    return Some(up);
                }
            }
            _ => {}
        }
    }
    None
}

/// Every place the name at the cursor is written. A local is found in its own function; an
/// item of the module in its file, and by its module's name in the files that `use` it: the
/// open ones as they stand, and with `disk` the rest of the project as saved. A member (a
/// field, a method, a variant) is found by its spelling wherever a member is written, since
/// which type each belongs to is not known here.
fn find_name(uri: &str, src: &str, line: usize, character: usize, docs: &HashMap<String, String>, disk: bool) -> Option<Found> {
    use crate::lexer::TokenKind as K;
    use crate::names::Name;
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let (names, short) = crate::names::resolve_with_short(&tokens);
    let at = offset_at_position(src, line, character);
    let cursor = (0..tokens.len()).find(|&i| crate::names::word(&tokens[i]).is_some() && tokens[i].span.start() <= at && at <= tokens[i].span.end())?;
    let name = &crate::names::word(&tokens[cursor])?.0.to_string();
    let what = names[cursor]?;
    let spelled = |toks: &[crate::lexer::Token], i: usize| crate::names::word(&toks[i]).is_some_and(|(n, _)| n == name);
    // `module.item`, the module one this file imports: the item is found from where it is
    // declared, as if the cursor were there.
    if what == Name::Member
        && cursor >= 2
        && matches!(tokens[cursor - 1].kind, K::Dot)
        && names[cursor - 2] == Some(Name::Global)
        && !(cursor >= 3 && matches!(tokens[cursor - 3].kind, K::Dot))
        && let K::Ident(alias) = &tokens[cursor - 2].kind
        && let Some(parts) = use_of_alias(&tokens, alias)
    {
        let importer = buffer_path(uri).map(|p| identity_or_self(&p));
        let (module_uri, module_src) = module_document(importer.as_deref(), &parts, docs)?;
        let module_tokens = Lexer::new(&module_src, 0, &module_uri).tokenize().ok()?;
        let module_names = crate::names::resolve(&module_tokens);
        declared_item(&module_tokens, name)?;
        let declared = (0..module_tokens.len()).find(|&i| {
            module_names[i] == Some(Name::Global)
                && matches!(&module_tokens[i].kind, K::Ident(n) if n == name)
                && i > 0
                && matches!(module_tokens[i - 1].kind, K::Fn | K::Type | K::Let | K::Var)
        })?;
        let (decl_line, decl_col) = span_start(&module_src, module_tokens[declared].span);
        // The cursor's own document is read as it stands, open or not.
        let mut with_this = docs.clone();
        with_this.entry(uri.to_string()).or_insert_with(|| src.to_string());
        if module_uri == uri {
            return None;
        }
        return find_name(&module_uri, &module_src, decl_line, decl_col, &with_this, disk);
    }
    let mut found = Found { name: name.clone(), what, declared_here: false, places: Vec::new(), short: Vec::new() };
    match what {
        Name::Local(_) => {
            let here = (0..tokens.len()).filter(|&i| names[i] == Some(what)).map(|i| place_of(src, &tokens[i], name.len())).collect();
            found.places.push((uri.to_string(), here));
            for &i in short.iter().filter(|&&i| names[i] == Some(what)) {
                let place = place_of(src, &tokens[i], name.len());
                let view = i > 0 && matches!(tokens[i - 1].kind, K::Amp);
                let from = if view { place_of(src, &tokens[i - 1], 1) } else { place };
                found.short.push((place, (from.0, from.1, place.2), format!("{name}: {}", if view { "&" } else { "" })));
            }
        }
        Name::Member => {
            let mut uris: Vec<&String> = docs.keys().collect();
            uris.sort();
            for doc_uri in uris {
                let doc_src = &docs[doc_uri];
                let Ok(toks) = Lexer::new(doc_src, 0, doc_uri).tokenize() else { continue };
                let doc_names = crate::names::resolve(&toks);
                let here: Vec<Place> = (0..toks.len())
                    .filter(|&i| doc_names[i] == Some(Name::Member) && spelled(&toks, i))
                    .map(|i| place_of(doc_src, &toks[i], name.len()))
                    .collect();
                if !here.is_empty() {
                    found.places.push((doc_uri.clone(), here));
                }
            }
        }
        Name::Global => {
            let exported = declared_item(&tokens, name);
            found.declared_here = exported.is_some();
            let here = (0..tokens.len()).filter(|&i| names[i] == Some(Name::Global) && spelled(&tokens, i)).map(|i| place_of(src, &tokens[i], name.len())).collect();
            found.places.push((uri.to_string(), here));
            // Other modules reach it only if it is `up`, and then through their `use` of this one.
            let target = buffer_path(uri).map(|p| identity_or_self(&p));
            if let (Some(true), Some(target)) = (exported, target) {
                let mut others: Vec<(String, Option<std::path::PathBuf>, String)> = Vec::new();
                let mut open: Vec<std::path::PathBuf> = vec![target.clone()];
                let mut uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
                uris.sort();
                for doc_uri in uris {
                    let path = buffer_path(doc_uri).map(|p| identity_or_self(&p));
                    open.extend(path.clone());
                    others.push((doc_uri.clone(), path, docs[doc_uri].clone()));
                }
                if disk {
                    for path in project_sources(&target) {
                        let path = identity_or_self(&path);
                        if open.contains(&path) {
                            continue;
                        }
                        // A file that neither holds the name nor hands a module's on is not read further.
                        let Ok(text) = std::fs::read_to_string(&path) else { continue };
                        if text.contains(name.as_str()) || text.contains("up use") {
                            others.push((path_uri(&path), Some(path), text));
                        }
                    }
                }
                // The module, and those that hand its item on with `up use`, whose users name it there.
                let kits = Kits::default();
                let mut reached = vec![target];
                let mut written: Vec<std::collections::BTreeSet<Place>> = vec![Default::default(); others.len()];
                let mut next = 0;
                while let Some(target) = reached.get(next).cloned() {
                    next += 1;
                    for ((doc_uri, path, doc_src), written) in others.iter().zip(&mut written) {
                        let Ok(toks) = Lexer::new(doc_src, 0, doc_uri).tokenize() else { continue };
                        let (aliases, items, lifted) = uses_of(&toks, path.as_deref(), &target, name, &kits);
                        if aliases.is_empty() && items.is_empty() {
                            continue;
                        }
                        if let Some(path) = path.as_ref().filter(|path| lifted && !reached.contains(path)) {
                            reached.push(path.clone());
                        }
                        let doc_names = crate::names::resolve(&toks);
                        let bare = items.iter().any(|(_, keeps)| *keeps);
                        let here = (0..toks.len()).filter(|&i| {
                            spelled(&toks, i)
                                && (items.iter().any(|(token, _)| *token == i)
                                    || (bare && doc_names[i] == Some(Name::Global))
                                    || (i >= 2
                                        && doc_names[i] == Some(Name::Member)
                                        && matches!(toks[i - 1].kind, K::Dot)
                                        && doc_names[i - 2] == Some(Name::Global)
                                        && matches!(&toks[i - 2].kind, K::Ident(alias) if aliases.contains(alias))
                                        && !(i >= 3 && matches!(toks[i - 3].kind, K::Dot))))
                        });
                        written.extend(here.map(|i| place_of(doc_src, &toks[i], name.len())));
                    }
                }
                for ((doc_uri, ..), written) in others.into_iter().zip(written) {
                    if !written.is_empty() {
                        found.places.push((doc_uri, written.into_iter().collect()));
                    }
                }
            }
        }
    }
    Some(found)
}

fn build_references(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
) -> String {
    let Some(found) = find_name(uri, src, line, character, docs, true) else {
        return "[]".to_string();
    };
    let mut locs = Vec::new();
    for (doc_uri, places) in &found.places {
        for (l, s, e) in places {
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
    format!("[{}]", locs.join(","))
}

/// Why `places` of `src`, where `found` is written, cannot take `new_name`: one of them would then be
/// another name, or another name would be this one. The names are read again as they would be written.
fn rename_clash(uri: &str, src: &str, places: &[Place], found: &Found, new_name: &str) -> Option<String> {
    use crate::lexer::TokenKind as K;
    use crate::names::Name;
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let names = crate::names::resolve(&tokens);
    let renamed: Vec<bool> = tokens.iter().map(|t| crate::names::word(t).is_some_and(|(n, _)| n == found.name) && places.contains(&place_of(src, t, found.name.len()))).collect();
    // The text as it would be, and where in it each token of this one is.
    let mut after: Vec<crate::lexer::Token> = Vec::with_capacity(tokens.len());
    let mut at: Vec<usize> = Vec::with_capacity(tokens.len());
    for (i, token) in tokens.iter().enumerate() {
        let mut token = token.clone();
        if renamed[i] {
            let place = place_of(src, &tokens[i], found.name.len());
            if found.short.iter().any(|(short, ..)| *short == place) {
                // `P { x }` becomes `P { x: new }`, and `&x` becomes `x: &new`.
                let view = after.pop_if(|before| matches!(before.kind, K::Amp));
                let span = token.span;
                after.extend([K::Ident(found.name.clone()), K::Colon].map(|kind| crate::lexer::Token { kind, span }));
                if let Some(view) = view {
                    at[i - 1] = after.len();
                    after.push(view);
                }
            }
            token.kind = if matches!(token.kind, K::Quoted(_)) { K::Quoted(new_name.to_string()) } else { K::Ident(new_name.to_string()) };
        }
        at.push(after.len());
        after.push(token);
    }
    let then = crate::names::resolve(&after);
    let bare = (0..tokens.len()).any(|i| renamed[i] && names[i] == Some(Name::Global));
    let clash = (0..tokens.len()).find(|&i| {
        let was = names[i].map(|name| if let Name::Local(by) = name { Name::Local(at[by]) } else { name });
        let taken = bare && !renamed[i] && was == Some(Name::Global) && crate::names::word(&tokens[i]).is_some_and(|(n, _)| n == new_name);
        taken || then[at[i]] != was
    })?;
    let file = uri.rsplit('/').next().unwrap_or(uri);
    Some(format!("with '{}' renamed to '{new_name}', the code at {file}:{} would mean something else", found.name, tokens[clash].span.line()))
}

/// The edit that renames the name at the cursor, or why it cannot be renamed here. A rename
/// that could change another name, or miss a use, is refused and says so (BUG 351).
fn build_rename(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    new_name: &str,
    docs: &HashMap<String, String>,
) -> Result<String, String> {
    use crate::names::Name;
    let fits = !new_name.is_empty()
        && !new_name.as_bytes()[0].is_ascii_digit()
        && new_name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let reserved = Lexer::new(new_name, 0, uri).tokenize().is_ok_and(|toks| !matches!(toks.first().map(|t| &t.kind), Some(crate::lexer::TokenKind::Ident(_))));
    if !fits || reserved {
        return Err(format!("'{new_name}' cannot be a name"));
    }
    let Some(found) = find_name(uri, src, line, character, docs, true) else {
        return Err("there is no name here to rename".to_string());
    };
    let text_of = |doc_uri: &str| match docs.get(doc_uri) {
        Some(text) => text.clone(),
        None if doc_uri == uri => src.to_string(),
        None => buffer_path(doc_uri).and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default(),
    };
    match found.what {
        Name::Local(_) => {}
        Name::Member => {
            return Err(format!(
                "'{}' is a field, a method, a variant or another module's item here: which uses belong to it depends on types the language server does not work out, so it is not renamed",
                found.name
            ));
        }
        Name::Global if !found.declared_here => {
            return Err(format!("'{}' is not declared in this file: rename it in the file that declares it", found.name));
        }
        Name::Global => {
            // A foreign function goes by the name its DLL or object file gives it.
            let declared_in = found.places.first().map_or(uri, |(declared_in, _)| declared_in);
            let ast = Lexer::new(&text_of(declared_in), 0, uri).tokenize().and_then(|tokens| Parser::new(tokens, uri).parse_module());
            let foreign = |item: &crate::ast::Item| matches!(&item.kind, ItemKind::ExternFn { name, .. } | ItemKind::ExternVar { name, .. } if *name == found.name);
            if ast.is_ok_and(|ast| ast.items.iter().any(foreign)) {
                return Err(format!("'{}' is the name it has in the library it comes from, so it cannot be renamed here", found.name));
            }
            // `std`'s own, or an installed kit's: others use it too.
            let here = |uri: &str| buffer_path(uri).map(|path| identity_or_self(&path)).filter(|path| path.is_file());
            if declared_in != uri
                && let (Some(own), Some(theirs)) = (here(uri), here(declared_in))
                && !project_sources(&own).iter().any(|file| identity_or_self(file) == theirs)
            {
                return Err(format!("'{}' is declared in {}, which is not one of this project's files", found.name, crate::locate::plain(&theirs).display()));
            }
        }
    }
    if new_name != found.name {
        for (doc_uri, places) in &found.places {
            if let Some(why) = rename_clash(doc_uri, &text_of(doc_uri), places, &found, new_name) {
                return Err(why);
            }
        }
    }
    let mut file_entries = Vec::new();
    for (doc_uri, places) in &found.places {
        let edits: Vec<String> = places
            .iter()
            .map(|place| {
                // The field keeps its name where the pattern names it alone.
                let (&(l, s, e), before) = found.short.iter().find(|(at, ..)| at == place).map_or((place, ""), |(_, whole, before)| (whole, before.as_str()));
                format!(
                    "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}{}\"}}",
                    l,
                    s,
                    l,
                    e,
                    before,
                    escape_json(new_name)
                )
            })
            .collect();
        file_entries.push(format!("\"{}\":[{}]", escape_json(doc_uri), edits.join(",")));
    }
    Ok(format!("{{\"changes\":{{{}}}}}", file_entries.join(",")))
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

/// The call the cursor is in the brackets of.
struct Call {
    name: String,
    /// What comes before the name's `.`, where it has one, and where: `lib` in `lib.f(`, `Set` in
    /// `Set.make(`; nothing for what is not a chain of names, as in `f().g(`.
    receiver: Option<(usize, usize)>,
    /// How many arguments come before the cursor's.
    at: usize,
}

/// The call around `(line, character)`, read backwards from there: the text need not be whole.
fn find_call_context(src: &str, line: usize, character: usize) -> Option<Call> {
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
                    // Brackets round part of an argument, or a tuple's: the call is further out.
                    let before = src[..i].trim_end().bytes().next_back();
                    if before.is_none_or(|b| !(b.is_ascii_alphanumeric() || b"_)]}".contains(&b))) {
                        commas = 0;
                        continue;
                    }
                    open_paren = Some(i);
                    break;
                }
                paren_depth -= 1;
            }
            b']' => bracket_depth += 1,
            b'[' if bracket_depth > 0 => {
                bracket_depth -= 1;
            }
            // In a list that is an argument: the commas so far are the list's.
            b'[' => commas = 0,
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
    let receiver = (pos > 0 && bytes[pos - 1] == b'.').then(|| (chain_start(bytes, pos - 1), pos - 1));
    Some(Call { name: callee.to_string(), receiver, at: commas })
}

/// The signature and the parameters of the first function in `src` whose name is one `wanted`.
fn find_fn_signature_in_src(
    uri: &str,
    src: &str,
    wanted: &dyn Fn(&str) -> bool,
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
                    } if wanted(name) => {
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
                    } if wanted(name) => {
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
    for raw_line in src.lines() {
        let trimmed = raw_line.trim();
        if require_up && !trimmed.starts_with("up ") {
            continue;
        }
        let Some(fn_pos) = trimmed.find("fn ") else {
            continue;
        };
        let named = &trimmed[fn_pos + "fn ".len()..];
        let (name, after_name) = named.split_at(named.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(named.len()));
        if !wanted(name) {
            continue;
        }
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
    facts: Option<&crate::lint::Facts>,
) -> Option<String> {
    let Call { name: callee, receiver, at } = find_call_context(src, line, character)?;
    // In this document, then the open ones, then the program's files.
    let find = |wanted: &dyn Fn(&str) -> bool, files: &[std::path::PathBuf]| {
        find_fn_signature_in_src(uri, src, wanted, false).or_else(|| {
            let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
            other_uris.sort();
            let open = other_uris.into_iter().find_map(|other| find_fn_signature_in_src(other, &docs[other], wanted, true));
            open.or_else(|| files.iter().find_map(|file| find_fn_signature_in_src(&path_uri(file), &std::fs::read_to_string(file).ok()?, wanted, true)))
        })
    };
    let written = receiver.map(|(from, to)| (&src[from..to], from, to));
    let module = written.filter(|(text, ..)| !text.contains('.')).and_then(|(text, from, to)| {
        // A local of a module's name hides it.
        let hidden = facts.is_some_and(|f| kind_of(f, src, from, to).is_some());
        let parts = use_of_alias(&Lexer::new(src, 0, uri).tokenize().ok()?, text).filter(|_| !hidden)?;
        module_document(buffer_path(uri).as_deref(), &parts, docs)
    });
    // `v.push(x)`: `v` is the first parameter's, and `x` the second's.
    let mut passed = 0;
    let (label, params) = match (written, module) {
        (_, Some((module_uri, text))) => find_fn_signature_in_src(&module_uri, &text, &|name| name == callee, true)?,
        (None, None) => find(&|name| name == callee, &[])?,
        (Some((text, from, to)), None) => {
            let files = facts.map(|f| f.files.as_slice()).unwrap_or(&[]);
            // `Set.make(`, `lib.Set.make(`: a function of the type.
            let of_type = format!("{}.{callee}", text.rsplit('.').next().unwrap_or(text));
            match find(&|name| name == of_type, files) {
                Some(found) => found,
                None => {
                    passed = 1;
                    let record = facts.and_then(|f| kind_of(f, src, from, to)).and_then(|kind| kind.record.clone());
                    match record.map(|record| format!("{record}.{callee}")) {
                        Some(method) => find(&|name| name == method, files)?,
                        None => find(&|name| name.rsplit_once('.').is_some_and(|(_, last)| last == callee), &[])?,
                    }
                }
            }
        }
    };
    let active_param = at + passed;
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
    mod_aliases: &crate::quick::HashSet<String>,
    type_names: &crate::quick::HashSet<String>,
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
        | ExprKind::RowAt(e)
        | ExprKind::Fixed(e)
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
    mod_aliases: &crate::quick::HashSet<String>,
    type_names: &crate::quick::HashSet<String>,
    out: &mut Vec<(crate::diag::Span, String)>,
) {
    use crate::ast::StmtKind;
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => {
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
    let mut fn_params: HashMap<String, Vec<String>> = HashMap::default();
    collect_fn_param_names(uri, src, false, &mut fn_params);
    let mut other_uris: Vec<&String> = docs.keys().filter(|u| u.as_str() != uri).collect();
    other_uris.sort();
    for other_uri in other_uris {
        if let Some(other_src) = docs.get(other_uri) {
            collect_fn_param_names(other_uri, other_src, true, &mut fn_params);
        }
    }

    let mut mod_aliases = crate::quick::HashSet::default();
    let mut type_names = crate::quick::HashSet::default();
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
