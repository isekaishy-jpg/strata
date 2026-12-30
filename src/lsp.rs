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
use lookup::{At, Lookup, uses};

mod lookup;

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
    /// Held while a question for a document's fixes lints it.
    linting: Mutex<()>,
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

    /// The hints of the document at `uri`, if they were found at `edit`.
    fn found_at(&self, edit: u64, uri: &str) -> Option<Vec<crate::lint::Hint>> {
        self.hints.lock().unwrap_or_else(|e| e.into_inner()).get(uri).filter(|(at, _)| *at == edit).map(|(_, hints)| hints.clone())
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
        linting: Mutex::new(()),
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
        let served = serve_messages(reader, scope, shared, &jobs, lints);
        // With the input ended, the checker finishes the last check and stops.
        drop(jobs);
        if let Err(panic) = checker.join() {
            std::panic::resume_unwind(panic);
        }
        served
    })
}

fn serve_messages<'s, R: BufRead, W: Write + Send>(
    reader: &mut R,
    scope: &'s std::thread::Scope<'s, '_>,
    shared: &'s Shared<'_, W>,
    jobs: &mpsc::Sender<Job>,
    lints: bool,
) -> io::Result<()> {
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
                let id = id.unwrap_or_else(|| "null".into());
                let edit = shared.edits.load(Ordering::SeqCst);
                let known = !lints || shared.found_at(edit, &uri).is_some();
                let answer = move |docs: &HashMap<String, String>| {
                    let actions = match docs.get(&uri) {
                        Some(src) if lints => lint_actions(&uri, src, &current_hints(shared, edit, docs, &uri), &body),
                        _ => Vec::new(),
                    };
                    shared.send(&format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{}]}}", actions.join(",")))
                };
                if known {
                    answer(&docs)?;
                } else {
                    // The program is to be linted first, which can take a second: what is asked meanwhile, as at
                    // the next letter typed, does not wait for it. An editor gone away reads no answer.
                    let docs = docs.clone();
                    std::thread::Builder::new().name("strata-lsp-fixes".to_string()).spawn_scoped(scope, move || drop(answer(&docs)))?;
                }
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
                // The places the name is used, without where it is declared, if the editor says so.
                let asked = body.split_once("\"includeDeclaration\"").and_then(|(_, rest)| rest.trim_start().strip_prefix(':'));
                let uses_only = asked.is_some_and(|value| value.trim_start().starts_with("false"));
                let refs = docs
                    .get(&uri)
                    .map(|src| {
                        let declared = if uses_only { answer_at(&uri, src, line, character, &docs, shared.facts_of(&uri).as_deref()).and_then(|a| a.decl) } else { None };
                        build_references(&uri, src, line, character, &docs, declared)
                    })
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
                    .map(|src| build_inlay_hints(&uri, src, &docs, shared.facts_of(&uri).as_deref()))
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
        shared.send(&publish(uri, &[diagnostic_entry(&Lines::of(src), &error, 1)]))?;
        broken = Some(uri.to_string());
    }
    // A checker that has stopped has no queue; nothing is lost by not checking.
    let _ = jobs.send(Job { edit, docs: docs.clone(), first: changed.map(str::to_string), broken });
    Ok(())
}

/// A document's lint hints as the edits up to `edit` left it: the checker's, if it found them already; else
/// found now, by one thread at a time, so that a second question for them is answered by the first.
fn current_hints<W: Write>(shared: &Shared<'_, W>, edit: u64, docs: &HashMap<String, String>, uri: &str) -> Vec<crate::lint::Hint> {
    let _one = shared.linting.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hints) = shared.found_at(edit, uri) {
        return hints;
    }
    let (Some(src), Some(path)) = (docs.get(uri), buffer_path(uri)) else { return Vec::new() };
    let buffers = docs.iter().filter_map(|(u, s)| Some((buffer_path(u)?, s.as_str()))).collect();
    let hints = crate::stack::with_room(|| crate::lint::lint_buffer(&path, src, buffers)).unwrap_or_default();
    let mut found = shared.hints.lock().unwrap_or_else(|e| e.into_inner());
    if shared.edits.load(Ordering::SeqCst) == edit {
        found.insert(uri.to_string(), (edit, hints.clone()));
    }
    hints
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
        // A document's syntax error was shown in place of what its last check found, so it is checked
        // again even where an undo makes it what it was (BUG 587); and so if the edit that broke it
        // is overtaken here by the undo.
        let mut unsay = |job: &Job| job.broken.as_ref().map(|uri| seen.remove(uri));
        unsay(&job);
        while let Ok(newer) = queue.recv_timeout(PAUSE) {
            job = newer;
            unsay(&job);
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
        && !inputs.absent.iter().any(|(folder, names)| crate::project::files::holds_dll(folder, names))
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
    // A file opened since its errors were shown for another's sake shows its own: not to be wiped (BUG 588).
    let shows_its_own = |uri: &str| path_of(uri).is_some_and(|path| open.contains_key(&path));
    let mut order: Vec<&String> = job.docs.keys().filter(|u| Some(*u) != job.first.as_ref()).collect();
    order.sort();
    if let Some(first) = job.first.as_ref().filter(|u| job.docs.contains_key(*u)) {
        order.insert(0, first);
    }
    // A closed document's errors shown in other files go with it.
    let closed: Vec<String> = elsewhere.keys().filter(|u| !job.docs.contains_key(*u)).cloned().collect();
    for uri in closed {
        for file in elsewhere.remove(&uri).unwrap_or_default() {
            if !shows_its_own(&file) && !elsewhere.values().any(|v| v.contains(&file)) && shared.current(job.edit) {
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
            let entries: Vec<_> = parse_error(uri, src).iter().map(|e| diagnostic_entry(&Lines::of(src), e, 1)).collect();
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
        let lines = Lines::of(src);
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
                read = Some(crate::module::Inputs { files, missed: found.facts.inputs.missed.clone(), absent: found.facts.inputs.absent.clone() });
                shared.facts.lock().unwrap_or_else(|e| e.into_inner()).insert(uri.clone(), Arc::new(found.facts));
                for warning in &found.warnings {
                    if identity_or_self(std::path::Path::new(&warning.file_name)) == here {
                        entries.push(diagnostic_entry(&lines, warning, 2));
                    }
                }
                if lints {
                    entries.extend(found.hints.iter().map(|hint| hint_entry(&lines, hint)));
                    hints = found.hints;
                }
            }
            Err(errors) => {
                for error in errors.iter() {
                    let file = identity_or_self(std::path::Path::new(&error.file_name));
                    if file == here || error.file_name.is_empty() {
                        entries.push(diagnostic_entry(&lines, error, 1));
                    } else if !open.contains_key(&file) {
                        // An open document shows its own errors; another file's are shown in it.
                        let text = std::fs::read_to_string(&file).unwrap_or_default();
                        others.entry(file).or_default().push(diagnostic_entry(&Lines::of(&text), error, 1));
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
        for old in before.iter().filter(|old| !shows_its_own(old) && !elsewhere.values().any(|v| v.contains(old))) {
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
fn diagnostic_entry(lines: &Lines, diag: &crate::diag::Diagnostic, severity: u8) -> String {
    let line0 = diag.span.line().saturating_sub(1);
    let byte0 = diag.span.col().saturating_sub(1);
    let byte_end = byte0 + (diag.span.end().saturating_sub(diag.span.start())).max(1);
    let col0 = lines.col(line0, byte0);
    let end_col = lines.col(line0, byte_end).max(col0 + 1);
    format!(
        "{{\"range\":{{\"start\":{{\"line\":{line0},\"character\":{col0}}},\"end\":{{\"line\":{line0},\"character\":{end_col}}}}},\"severity\":{severity},\"source\":\"strata\",\"message\":\"{}\"}}",
        escape_json(&diag.message)
    )
}

fn hint_entry(lines: &Lines, hint: &crate::lint::Hint) -> String {
    format!(
        "{{\"range\":{},\"severity\":4,\"source\":\"strata\",\"code\":\"{}\",\"message\":\"{}\"}}",
        lines.range(hint.span.start(), hint.span.end()), hint.code, escape_json(hint.message)
    )
}

fn publish(uri: &str, entries: &[String]) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{}]}}}}",
        escape_json(uri),
        entries.join(",")
    )
}

/// A text and where its lines start: a place in it is asked for many times in one answer, and counting the
/// lines before each would take the square of a long file's length.
struct Lines<'s> {
    src: &'s str,
    starts: Vec<usize>,
}

impl<'s> Lines<'s> {
    fn of(src: &'s str) -> Self {
        let starts = std::iter::once(0).chain(src.bytes().enumerate().filter(|&(_, b)| b == b'\n').map(|(at, _)| at + 1)).collect();
        Lines { src, starts }
    }

    /// The text of line `line`, counting from zero, without its line end.
    fn text(&self, line: usize) -> &'s str {
        let Some(&start) = self.starts.get(line) else { return "" };
        let text = &self.src[start..self.starts.get(line + 1).map_or(self.src.len(), |next| next - 1)];
        text.strip_suffix('\r').unwrap_or(text)
    }

    /// The editor counts a column in UTF-16 code units; the compiler counts bytes. This is the
    /// editor's column for a byte column on `line`. On a line of plain ASCII the two are equal.
    fn col(&self, line: usize, byte_col: usize) -> usize {
        let text = self.text(line);
        let mut at = byte_col.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        // A column past the end of the line stays as far past it.
        text[..at].encode_utf16().count() + byte_col.saturating_sub(text.len())
    }

    /// The editor's line and column, both from zero, for byte offset `at`.
    fn at(&self, at: usize) -> (usize, usize) {
        let at = at.min(self.src.len());
        let line = self.starts.partition_point(|&start| start <= at) - 1;
        (line, self.col(line, at - self.starts[line]))
    }

    fn range(&self, start: usize, end: usize) -> String {
        let ((l1, c1), (l2, c2)) = (self.at(start), self.at(end));
        format!("{{\"start\":{{\"line\":{l1},\"character\":{c1}}},\"end\":{{\"line\":{l2},\"character\":{c2}}}}}")
    }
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
fn name_start(lines: &Lines, span: crate::diag::Span, name: &str) -> (usize, usize) {
    let decl = lines.src.get(span.start()..span.end().min(lines.src.len())).unwrap_or("");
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
            return lines.at(span.start() + at);
        }
        from = at + name.len().max(1);
    }
    lines.at(span.start())
}

/// A string literal's text for display. It is held as bytes, one to a `char`.
fn literal_text(s: &str) -> String {
    let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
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
    let lines = Lines::of(src);
    hints.iter().filter(|hint| !hint.edits.is_empty()).filter(|hint| {
        let a = lines.at(hint.span.start());
        let b = lines.at(hint.span.end());
        if start == end { a <= start && start <= b } else { start < b && a < end }
    }).map(|hint| {
        let edits: Vec<_> = hint.edits.iter().map(|(range, text)| format!(
            "{{\"range\":{},\"newText\":\"{}\"}}", lines.range(range.start, range.end), escape_json(text)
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

    let lines = Lines::of(src);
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
        let (line0, col0) = lines.at(item.span.start());
        let (end_line, end_col) = lines.at(item.span.end());
        let range = format!(
            "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
            line0, col0, end_line, end_col.max(col0 * usize::from(end_line == line0))
        );
        let (name_line, name_col) = name_start(&lines, item.span, &name);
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
        let (start_line, start_col) = lines.at(group.span.start());
        let (end_line, end_col) = lines.at(group.span.end());
        let position = |line, col| format!("{{\"line\":{line},\"character\":{col}}}");
        let start = position(start_line, start_col);
        let end = position(end_line, end_col);
        let (name_line, name_col) = lines.at(group.name_span.start());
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
pub fn json_get_string(json: &str, key: &str) -> Option<String> {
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
                    // No other escape is JSON.
                    _ => return None,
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
    let type_param = |tp: &crate::ast::TypeParam| match tp.bounds.is_empty() {
        true => tp.name.clone(),
        false => format!("{}: {}", tp.name, tp.bounds.iter().map(format_type_expr).collect::<Vec<_>>().join(" + ")),
    };
    let ret_of = |ret: &Option<crate::ast::TypeExpr>| ret.as_ref().map(|r| format!(" -> {}", format_type_expr(r))).unwrap_or_default();
    match &item.kind {
        ItemKind::FnDef { name, type_params, params, ret, .. } => {
            let tps = if type_params.is_empty() {
                String::new()
            } else {
                format!("[{}]", type_params.iter().map(type_param).collect::<Vec<_>>().join(", "))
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
                TypeDefBody::Union(vars, _) => format!("choice ({} variants)", vars.len()),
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

/// A function an interface asks for, as an editor shows it: `fn Writer.write(self, b: []u8) -> i64`.
fn asked_signature(ty: &str, m: &crate::ast::InterfaceMethod) -> String {
    let own = m.params.iter().map(|p| format!(", {}: {}", p.name, format_type_expr(&p.ty))).collect::<String>();
    let ret = m.ret.as_ref().map(|r| format!(" -> {}", format_type_expr(r))).unwrap_or_default();
    format!("fn {ty}.{}(self{own}){ret}", m.name)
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
/// for `Type.member` a method declared `fn Type.member`, a field of the record `Type`, a
/// variant of the choice `Type` or a function the interface `Type` asks for.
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
            let (line, col) = name_start(&Lines::of(src), item.span, name);
            let col = col + name.encode_utf16().count() - last.encode_utf16().count();
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig });
        }
        if let (Some((owner, member)), ItemKind::TypeDef { name: ty, body: TypeDefBody::Struct { fields, .. }, .. }) = (name.rsplit_once('.'), &item.kind)
            && ty == owner
            && let Some(field) = fields.iter().find(|f| f.name == member)
        {
            let (line, col) = name_start(&Lines::of(src), field.span, member);
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig: format!("{member}: {}", format_type_expr(&field.ty)) });
        }
        if let (Some((owner, member)), ItemKind::TypeDef { name: ty, body: TypeDefBody::Union(variants, _), .. }) = (name.rsplit_once('.'), &item.kind)
            && ty == owner
            && let Some(variant) = variants.iter().find(|v| v.name == member)
        {
            let (line, col) = name_start(&Lines::of(src), variant.span, member);
            let carried = variant.payload.iter().map(format_type_expr).collect::<Vec<_>>().join(", ");
            let carried = if carried.is_empty() { carried } else { format!("({carried})") };
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig: format!("{owner}.{member}{carried}") });
        }
        if let (Some((owner, member)), ItemKind::TypeDef { name: ty, body: TypeDefBody::Interface(asked), .. }) = (name.rsplit_once('.'), &item.kind)
            && ty == owner
            && let Some(one) = asked.iter().find(|m| m.name == member)
        {
            let (line, col) = name_start(&Lines::of(src), one.span, member);
            return Some(Decl { uri: uri.to_string(), place: (line, col, col + width), sig: asked_signature(ty, one) });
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
    if facts.src == src {
        return kind_at(facts, start, end);
    }
    let line = src[..start].bytes().filter(|&b| b == b'\n').count();
    let found = facts.exprs.iter().filter(|e| facts.src.get(e.0..e.1) == Some(text)).min_by_key(|e| facts.line_of(e.0).abs_diff(line));
    found.map(|e| &facts.kinds[e.2])
}

/// The type of what the `let` or `var` whose name is token `decl` is given, `let x = ..`.
fn given_to<'f>(facts: &'f crate::lint::Facts, tokens: &[crate::lexer::Token], decl: usize) -> Option<&'f crate::lint::Kind> {
    use crate::lexer::TokenKind as K;
    let declared = decl > 0 && matches!(tokens[decl - 1].kind, K::Let | K::Var) && matches!(tokens.get(decl + 1)?.kind, K::Eq);
    let start = tokens.get(decl + 2).filter(|_| declared)?.span.start();
    // The longest that starts there comes first.
    facts.exprs.get(facts.exprs.partition_point(|e| e.0 < start)).filter(|e| e.0 == start).map(|e| &facts.kinds[e.2])
}

/// The same, of the text the facts are of.
fn kind_at(facts: &crate::lint::Facts, start: usize, end: usize) -> Option<&crate::lint::Kind> {
    let found = facts.exprs[facts.exprs.partition_point(|e| e.0 < start)..].iter().take_while(|e| e.0 == start).find(|e| e.1 == end);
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
#[derive(Default)]
struct Answer {
    decl: Option<(String, Place)>,
    hover: Option<String>,
}

/// Answer for the name at the cursor from the checked program (BUG 352): a local by the
/// declaration its tokens give it and the type the checker gave it; a member by its
/// receiver's type, or its receiver's module; any other name by its declaration in this
/// document, an open one, or a file of the program.
fn answer_at(uri: &str, src: &str, line: usize, character: usize, docs: &HashMap<String, String>, facts: Option<&crate::lint::Facts>) -> Option<Answer> {
    use crate::lexer::TokenKind as K;
    use crate::names::Name;
    let (chain, start, end) = chain_at(src, line, character)?;
    let name = &src[start..end];
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let index = tokens.iter().position(|t| crate::names::word(t).is_some_and(|(_, from)| t.span.start() + from == start))?;
    let names = crate::names::resolve(&tokens);
    let look = Lookup::new(uri, src, docs, facts);
    let typed = |from: usize, to: usize| facts.and_then(|f| kind_of(f, src, from, to));
    let files: &[std::path::PathBuf] = facts.map(|f| f.files.as_slice()).unwrap_or(&[]);
    let of_decl = |d: Decl| Answer { decl: Some((d.uri, d.place)), hover: Some(d.sig) };
    // A module is its file, and is shown as the `use` that brings it in, below what its text begins with.
    let of_module = |uri: String, src: &str, parts: &[String]| {
        // (To the end of its first sentence, which may be a few lines on.)
        let mut told = false;
        let about: String = src.lines().take_while(|line| line.starts_with("//!") && !std::mem::replace(&mut told, line.ends_with('.') || line.contains(". "))).map(|line| format!("{line}\n")).collect();
        Answer { decl: Some((uri, (0, 0, 0))), hover: Some(format!("{about}use {}", parts.join("."))) }
    };
    // In the path of a `use`: the module it names so far or the item it ends in, and nothing of a folder,
    // whatever here has that name.
    let word = |i: usize| matches!(tokens[i].kind, K::Ident(_));
    let mut first = index;
    while first >= 2 && matches!(tokens[first - 1].kind, K::Dot) && word(first - 2) {
        first -= 2;
    }
    if first > 0 && matches!(tokens[first - 1].kind, K::Use) {
        let parts: Vec<String> = src[chain..end].split('.').map(str::to_string).collect();
        let last = !matches!(tokens.get(index + 1).map(|t| &t.kind), Some(K::Dot));
        let importer = buffer_path(uri);
        if let Some((module_uri, module_src)) = module_document(importer.as_deref(), &parts, docs) {
            return Some(of_module(module_uri, &module_src, &parts));
        }
        let item = last && parts.len() >= 2;
        let module = if item { module_document(importer.as_deref(), &parts[..parts.len() - 1], docs) } else { None };
        return Some(module.and_then(|(module_uri, module_src)| decl_in(&module_uri, &module_src, name, true)).map(of_decl).unwrap_or_default());
    }
    match names.get(index).copied().flatten() {
        Some(Name::Local(decl)) if lookup::type_parameter(&tokens, index, name) == Some(decl) => {
            let hover = lookup::entry(src, &tokens, decl).map(str::to_string);
            Some(Answer { decl: Some((uri.to_string(), place_of(&Lines::of(src), &tokens[decl], name.encode_utf16().count()))), hover })
        }
        Some(Name::Local(decl)) => {
            // Its type where it is used; at its declaration, the type its uses have, or what it is given where
            // there are none.
            let kind = typed(start, end).or_else(|| {
                (0..tokens.len()).filter(|&j| names[j] == Some(Name::Local(decl)) && j != decl).find_map(|j| typed(tokens[j].span.start(), tokens[j].span.end()))
            });
            let kind = kind.or_else(|| given_to(facts.filter(|f| f.src == src)?, &tokens, decl));
            // A parameter nothing uses, or of a function that has no body: as it is written.
            let written = || matches!(lookup::before(&tokens, decl), Some(K::LParen | K::Comma)).then(|| lookup::entry(src, &tokens, decl)).flatten().filter(|text| text.contains(':'));
            let hover = kind.map(|k| format!("{name}: {}", k.text)).or_else(|| written().map(str::to_string));
            Some(Answer { decl: Some((uri.to_string(), place_of(&Lines::of(src), &tokens[decl], name.encode_utf16().count()))), hover })
        }
        Some(Name::Member) if index >= 2 && matches!(tokens[index - 1].kind, K::Dot) => {
            // From where its receiver begins: `a` in `a[1].b(c).name`.
            let chain = tokens[lookup::value_start(&tokens, index - 2)].span.start();
            // `v.push`, `p.x`, `io.println`, `Type.make`, `lib.Type.make`, `Color.Red`.
            let whole = || typed(chain, end).map(|k| format!("{}: {}", &src[chain..end], k.text));
            if let Ok(found) = look.member(chain, start - 1, name) {
                let field = match look.path_at(chain, start - 1) {
                    None => typed(chain, start - 1).and_then(|kind| kind.fields.iter().find(|(f, _)| f == name)).map(|(f, ty)| format!("{f}: {ty}")),
                    Some(_) => None,
                };
                let decl = found.and_then(|(module, item, _)| decl_in(&module.uri, &module.src, &item, false));
                let hover = field.or_else(|| decl.as_ref().map(|d| d.sig.clone())).or_else(whole);
                return Some(Answer { decl: decl.map(|d| (d.uri, d.place)), hover });
            }
            // The receiver is of a type not known yet: by its name, in case that is one.
            let owner = src[chain..start - 1].rsplit('.').next().unwrap_or_default();
            if let Some(found) = decl_among(&format!("{owner}.{name}"), docs, files, false) {
                return Some(of_decl(found));
            }
            whole().map(|hover| Answer { decl: None, hover: Some(hover) })
        }
        // Where an interface asks for it.
        Some(Name::Member) if index > 0 && matches!(tokens[index - 1].kind, K::Fn) => {
            let of = (0..index).rev().find(|&k| matches!(tokens[k].kind, K::Type)).and_then(|k| crate::names::word(tokens.get(k + 1)?))?.0;
            Some(decl_in(uri, src, &format!("{of}.{name}"), false).map(of_decl).unwrap_or_default())
        }
        Some(Name::Member) => {
            // `P { name: 1 }`, or the field where `P` declares it.
            let (first, last, open) = lookup::record_of(&tokens, index)?;
            let from = tokens[first].span.start();
            let field = |(module, item): (std::rc::Rc<lookup::Module>, String)| decl_in(&module.uri, &module.src, &format!("{item}.{name}"), false);
            let by_name = match look.path_at(from, tokens[last].span.end()) {
                Some(At::Item(module, item)) => field((module, item)),
                _ => None,
            };
            // `type P = other.P` has no fields of its own: those of what is made.
            let found = by_name.or_else(|| field(look.type_of(typed(from, tokens[lookup::closed(&tokens, open)?].span.end())?)?));
            Some(found.map(of_decl).unwrap_or_default())
        }
        _ => {
            // A variant in an arm, `Red =>`: of the type of what is matched.
            let variant = lookup::matched_at(&tokens, index)
                .and_then(|(first, last)| look.type_of(typed(tokens[first].span.start(), tokens[last].span.end())?))
                .and_then(|(module, of)| decl_in(&module.uri, &module.src, &format!("{of}.{name}"), false));
            if let Some(found) = variant.or_else(|| decl_in(uri, src, name, false)) {
                return Some(of_decl(found));
            }
            // An item brought in by itself (`use a.b.item`), perhaps under another name.
            match look.named_in(&look.here, name, false) {
                Some(At::Item(module, item)) => return Some(decl_in(&module.uri, &module.src, &item, false).map(of_decl).unwrap_or_default()),
                Some(At::Module(module)) => {
                    let parts = look.here.uses.iter().find(|u| u.given == name).map(|u| u.parts.clone()).unwrap_or_default();
                    return Some(of_module(module.uri.clone(), &module.src, &parts));
                }
                None => {}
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
    let text = match answer_at(uri, src, line, character, docs, facts) {
        Some(answer) => answer.hover?,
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
            let (line0, col0) = name_start(&Lines::of(src), item.span, ident);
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
    if let Some(answer) = answer_at(uri, src, line, character, docs, facts) {
        return answer.decl.map(|(uri, place)| Decl { uri, place, sig: String::new() }.location());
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

/// Offer what the module `src` declares, and give whether it could be read.
fn collect_ast_completions(
    uri: &str,
    src: &str,
    require_up: bool,
    after_dot: bool,
    prefix: &str,
    seen: &mut crate::quick::HashSet<String>,
    out: &mut Vec<String>,
) -> bool {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return false;
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return false;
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
    true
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
    let dot = offset_at_position(src, line, character).checked_sub(prefix.len() + 1)?;
    if bytes.get(dot) != Some(&b'.') {
        return None;
    }
    let look = Lookup::new(uri, src, docs, facts);
    let chain = look.receiver(dot);
    src.get(chain..dot).filter(|r| !r.is_empty() && !r.starts_with('.') && !r.as_bytes()[0].is_ascii_digit())?;
    let mut seen = crate::quick::HashSet::default();
    let mut items = Vec::new();
    let mut offer = |label: &str, kind: u8, detail: &str| {
        if label.starts_with(prefix) && seen.insert(label.to_string()) {
            items.push(completion(label, kind, detail));
        }
    };
    // A function of the type `ty` of `module`, by its own name; of a value, one that takes it.
    let functions = |module: &lookup::Module, ty: &str, value: bool, offer: &mut dyn FnMut(&str, u8, &str)| {
        for f in &module.functions {
            let first = || f.params.first().and_then(|p| p.split_once(": ")).map(|(_, of)| of.trim_start_matches(['*', '^']));
            let takes_it = || first().and_then(|of| of.split('[').next()?.rsplit('.').next()) == Some(ty);
            match f.name.split_once('.') {
                Some((owner, name)) if owner == ty && (value || !f.asked) && look.sees(module, f.up) && (!value || takes_it()) => offer(name, 2, &format!("method of {ty}")),
                // `a.add(b)`, of `fn add(a: Vec2, b: Vec2)`.
                None if value && look.sees(module, f.up) && takes_it() => offer(&f.name, 3, &f.label),
                _ => {}
            }
        }
    };
    match look.path_at(chain, dot) {
        Some(At::Module(module)) => {
            // Its own items, what it hands on by name, and all of each module it hands on.
            let mut left = vec![module];
            let mut read: Vec<String> = Vec::new();
            while let Some(module) = left.pop() {
                if read.contains(&module.uri) {
                    continue;
                }
                read.push(module.uri.clone());
                if !collect_ast_completions(&module.uri, &module.src, true, false, prefix, &mut seen, &mut items)
                    && let Some(facts) = facts.filter(|_| module.uri == uri)
                {
                    collect_ast_completions(uri, &facts.src, true, false, prefix, &mut seen, &mut items);
                }
                let mut offer = |label: &str, kind: u8, detail: &str| {
                    if label.starts_with(prefix) && seen.insert(label.to_string()) {
                        items.push(completion(label, kind, detail));
                    }
                };
                for u in module.uses.iter().filter(|u| u.up) {
                    match look.named_in(&module, &u.given, false) {
                        Some(At::Module(whole)) => left.push(whole),
                        _ => offer_use(&look, &module, u, &mut offer),
                    }
                }
            }
            // A method is reached through its type, not the module.
            items.retain(|item| !item.split("\"label\":\"").nth(1).and_then(|rest| rest.split('"').next()).is_some_and(|label| label.contains('.')));
            return Some(items);
        }
        Some(At::Item(module, ty)) if look.is_type(&module, &ty) => {
            let body = look.body(&module, &ty);
            offer_variants(&ty, body.as_deref(), &mut offer);
            functions(&module, &ty, false, &mut offer);
            if let Some(TypeDefBody::Union(variants, _)) = body.as_deref() {
                offer_of_a_choice(&ty, variants.iter().all(|v| v.payload.is_empty()), &mut offer);
            }
            return Some(items);
        }
        _ => {}
    }
    // `T.count`, of a type parameter.
    let index = look.here.tokens.partition_point(|t| t.span.start() < chain);
    let name = src.get(chain..dot)?;
    if look.is_local(chain) && lookup::type_parameter(&look.here.tokens, index, name).is_some() {
        offer_of_a_choice(name, true, &mut offer);
        return Some(items);
    }
    let Some((module, record, fields)) = look.record(chain, dot) else {
        look.kind(chain, dot)?.fields.iter().for_each(|(field, ty)| offer(field, 5, ty));
        return (!items.is_empty()).then_some(items);
    };
    fields.iter().for_each(|(field, ty)| offer(field, 5, ty));
    functions(&module, &record, true, &mut offer);
    if module.uri != look.here.uri {
        functions(&look.here, &record, true, &mut offer);
    }
    if matches!(look.body(&module, &record).as_deref(), Some(TypeDefBody::Union(..))) {
        offer("name", 2, "the variant's name, as it is declared");
        offer("text", 2, "the variant's text: its name, where it is given no other");
    }
    Some(items)
}

/// Offer what the language gives a choice `ty`, by its name: more of one that is `plain`, whose variants carry
/// nothing.
fn offer_of_a_choice(ty: &str, plain: bool, offer: &mut dyn FnMut(&str, u8, &str)) {
    offer("count", 21, "how many variants it has");
    if plain {
        offer("from", 2, &format!("{ty}.from(n) -> ?{ty}"));
        offer("parse", 2, &format!("{ty}.parse(s) -> ?{ty}"));
    }
}

/// Offer the variants of `ty`, if it is a choice.
fn offer_variants(ty: &str, body: Option<&TypeDefBody>, offer: &mut dyn FnMut(&str, u8, &str)) {
    if let Some(TypeDefBody::Union(variants, _)) = body {
        variants.iter().for_each(|v| offer(&v.name, 20, &format!("variant of {ty}")));
    }
}

fn completion(label: &str, kind: u8, detail: &str) -> String {
    format!("{{\"label\":\"{}\",\"kind\":{kind},\"detail\":\"{}\"}}", escape_json(label), escape_json(detail))
}

/// Offer the name `u`, a `use` of `from`, gives: a module's, or an item's.
fn offer_use(look: &Lookup, from: &std::rc::Rc<lookup::Module>, u: &lookup::Use, offer: &mut dyn FnMut(&str, u8, &str)) {
    match look.named_in(from, &u.given, false) {
        Some(At::Item(module, item)) => {
            let sig = decl_in(&module.uri, &module.src, &item, false).map(|d| d.sig).unwrap_or_default();
            let sig = sig.trim_start_matches("up ");
            let kind = match sig.split(' ').next() {
                Some("type") => 22,
                Some("let") => 21,
                Some("var") => 6,
                _ => 3,
            };
            offer(&u.given, kind, sig);
        }
        _ => offer(&u.given, 9, &format!("module {}", u.parts.join("."))),
    }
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
    if !after_dot {
        let mut offer = |label: &str, kind: u8, detail: &str| {
            if label.starts_with(&prefix) && seen.insert(label.to_string()) {
                items.push(completion(label, kind, detail));
            }
        };
        let look = Lookup::new(uri, src, docs, facts);
        let start = offset_at_position(src, line, character) - prefix.len();
        // Where a pattern begins, the variants of what is matched.
        let tokens = &look.here.tokens;
        let matched = lookup::matched_before(tokens, tokens.partition_point(|t| t.span.start() < start));
        if let Some((module, ty, _)) = matched.and_then(|(first, last)| look.record(tokens[first].span.start(), tokens[last].span.end())) {
            offer_variants(&ty, look.body(&module, &ty).as_deref(), &mut offer);
        }
        for (name, of_type) in lookup::locals_at_end(uri, &src[..start]) {
            if of_type { offer(&name, 25, "type parameter") } else { offer(&name, 6, "local") }
        }
        for u in &look.here.uses {
            offer_use(&look, &look.here, u, &mut offer);
        }
    }

    // While a line is being typed its text does not parse: this module as it was when it last did.
    if !collect_ast_completions(uri, src, false, after_dot, &prefix, &mut seen, &mut items)
        && let Some(facts) = facts
    {
        collect_ast_completions(uri, &facts.src, false, after_dot, &prefix, &mut seen, &mut items);
    }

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
        for kw in crate::lexer::WORDS {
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
    /// Where a field is named alone and the name is this one, in a pattern (`P { x, &y }`) or in a record
    /// made (`P { x }`): the document, the name, what of the text a new name takes the place of, and
    /// what goes before it (`x: `, `y: &`).
    short: Vec<(String, Place, Place, String)>,
}

/// Those of `Found::short` in one document: of the tokens at `short`, the ones `wanted`.
fn short_places(uri: &str, lines: &Lines, tokens: &[crate::lexer::Token], short: &[usize], name: &str, wanted: impl Fn(usize) -> bool) -> Vec<(String, Place, Place, String)> {
    let mut out = Vec::new();
    for &i in short.iter().filter(|&&i| wanted(i)) {
        let place = place_of(lines, &tokens[i], name.len());
        let view = i > 0 && matches!(tokens[i - 1].kind, crate::lexer::TokenKind::Amp);
        let from = if view { place_of(lines, &tokens[i - 1], 1) } else { place };
        out.push((uri.to_string(), place, (from.0, from.1, place.2), format!("{name}: {}", if view { "&" } else { "" })));
    }
    out
}

fn place_of(lines: &Lines, tok: &crate::lexer::Token, len: usize) -> Place {
    let (line0, col0) = lines.at(tok.span.start());
    let col0 = col0 + crate::names::word(tok).map_or(0, |(_, from)| from);
    (line0, col0, col0 + len)
}

/// The libraries a file in a folder sees, and its project's import root.
type OfFolder = (Option<crate::locate::Libraries>, Option<std::path::PathBuf>);

/// Where a file's imports are looked for, asked once for each folder in one answer.
#[derive(Default)]
struct Kits(std::cell::RefCell<HashMap<std::path::PathBuf, OfFolder>>);

impl Kits {
    /// The places a build looks for the module `parts`, imported by the file at `importer`, in the
    /// order it does: a library's module; or beside the importer, then from the project's import
    /// root. And whether those are all: in no project, the root is the folder of whatever program
    /// uses the file, which is not known here.
    fn places(&self, importer: Option<&std::path::Path>, parts: &[&str]) -> (Vec<std::path::PathBuf>, bool) {
        let folder = importer.and_then(|path| path.parent());
        let mut known = self.0.borrow_mut();
        let (libraries, root) = known.entry(folder.unwrap_or(std::path::Path::new("")).to_path_buf()).or_insert_with(|| {
            let own = importer.and_then(|path| crate::project::libraries_for(path).ok().flatten());
            (own.or_else(crate::locate::Libraries::find), importer.and_then(crate::project::import_root_for))
        });
        if parts.len() >= 2 && matches!(parts[0], "std" | "kit") {
            return (libraries.as_ref().and_then(|l| l.file_of(parts)).into_iter().collect(), libraries.is_some());
        }
        let from = |dir: &std::path::Path| {
            let mut path = parts.iter().fold(dir.to_path_buf(), |at, part| at.join(part));
            path.set_extension("str");
            path
        };
        (folder.into_iter().chain(root.as_deref()).map(from).collect(), root.is_some())
    }

    /// The file a build reads for the module `parts`, imported by the file at `importer`.
    fn file_of(&self, importer: Option<&std::path::Path>, parts: &[&str]) -> Option<std::path::PathBuf> {
        self.places(importer, parts).0.into_iter().find(|place| place.is_file())
    }
}

/// Whether `use a.b.c`, written in the file at `importer`, names the module in the file at
/// `target`: the file a build would read or, with none there, a document not saved yet in a place it
/// would look; and where those places are not all known, by the end of the target's path.
fn use_names(importer: Option<&std::path::Path>, parts: &[&str], target: &std::path::Path, kits: &Kits) -> bool {
    if parts.is_empty() {
        return false;
    }
    let (places, all) = kits.places(importer, parts);
    if let Some(file) = places.iter().find(|place| place.is_file()) {
        return identity_or_self(file) == target;
    }
    if all {
        return places.iter().any(|place| identity_or_self(place) == target);
    }
    let mut held: Vec<String> = target.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    held.reverse();
    parts.len() <= held.len() && parts.iter().rev().zip(held.iter()).all(|(part, held)| part.to_lowercase() == *held)
}

/// The parts of the `use` in `tokens` that gives a module the name `alias`.
fn use_of_alias(tokens: &[crate::lexer::Token], alias: &str) -> Option<Vec<String>> {
    uses(tokens).into_iter().find(|u| u.given == alias).map(|u| u.parts)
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
    let path = kits.file_of(importer, &parts)?;
    let text = std::fs::read_to_string(&path).ok()?;
    Some((path_uri(&identity_or_self(&path)), text))
}

/// The names a module's tokens give to the module at `target`: for each `use` of it, the name
/// it goes by there (its last part, or what follows `as`). And for each `use` of the item
/// `name` of it by itself (`use dir.module.name`), the token of that last part and whether the
/// item keeps its own name there. Then whether an `up use` hands the item on under its name, so
/// that this module's users reach it here.
fn uses_of(tokens: &[crate::lexer::Token], importer: Option<&std::path::Path>, target: &std::path::Path, name: &str, kits: &Kits) -> (Vec<String>, Vec<(usize, bool)>, bool) {
    let names_target = |parts: &[&str]| use_names(importer, parts, target, kits);
    let mut aliases = Vec::new();
    let mut items = Vec::new();
    let mut lifted = false;
    for u in uses(tokens) {
        let path: Vec<&str> = u.parts.iter().map(|part| part.as_str()).collect();
        if names_target(&path) {
            aliases.push(u.given);
            lifted |= u.up;
        } else if path.len() >= 2 && path[path.len() - 1] == name && names_target(&path[..path.len() - 1]) && kits.file_of(importer, &path).is_none() {
            items.push((u.last, !u.renamed));
            lifted |= u.up && !u.renamed;
        }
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
    let first = root.unwrap_or(beside);
    let mut folders = vec![(crate::locate::Way::from(&first), first)];
    let mut read = 0;
    while let Some((way, folder)) = folders.pop() {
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
            } else if whole && !name.starts_with('.') && name != "build" && name != "target"
                && let crate::locate::Entry::Folder(way) = way.on(&entry)
            {
                folders.push((way, path));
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
    // What an interface asks for is no item.
    let mut asked = false;
    for (i, tok) in tokens.iter().enumerate() {
        match &tok.kind {
            K::LBrace => {
                asked |= depth == 0 && i > 0 && matches!(&tokens[i - 1].kind, K::Ident(word) if word == "interface");
                depth += 1;
            }
            K::RBrace => {
                depth -= 1;
                asked &= depth > 0;
            }
            _ if asked => {}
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
        let (decl_line, decl_col) = Lines::of(&module_src).at(module_tokens[declared].span.start());
        // The cursor's own document is read as it stands, open or not.
        let mut with_this = docs.clone();
        with_this.entry(uri.to_string()).or_insert_with(|| src.to_string());
        if module_uri == uri {
            return None;
        }
        return find_name(&module_uri, &module_src, decl_line, decl_col, &with_this, disk);
    }
    let lines = Lines::of(src);
    let mut found = Found { name: name.clone(), what, declared_here: false, places: Vec::new(), short: Vec::new() };
    match what {
        Name::Local(_) => {
            let here = (0..tokens.len()).filter(|&i| names[i] == Some(what)).map(|i| place_of(&lines, &tokens[i], name.len())).collect();
            found.places.push((uri.to_string(), here));
            found.short = short_places(uri, &lines, &tokens, &short, name, |i| names[i] == Some(what));
        }
        Name::Member => {
            let mut uris: Vec<&String> = docs.keys().collect();
            uris.sort();
            for doc_uri in uris {
                let doc_src = &docs[doc_uri];
                let Ok(toks) = Lexer::new(doc_src, 0, doc_uri).tokenize() else { continue };
                let doc_names = crate::names::resolve(&toks);
                let doc_lines = Lines::of(doc_src);
                let here: Vec<Place> = (0..toks.len())
                    .filter(|&i| doc_names[i] == Some(Name::Member) && spelled(&toks, i))
                    .map(|i| place_of(&doc_lines, &toks[i], name.len()))
                    .collect();
                if !here.is_empty() {
                    found.places.push((doc_uri.clone(), here));
                }
            }
        }
        Name::Global => {
            let exported = declared_item(&tokens, name);
            found.declared_here = exported.is_some();
            let here = (0..tokens.len()).filter(|&i| names[i] == Some(Name::Global) && spelled(&tokens, i)).map(|i| place_of(&lines, &tokens[i], name.len())).collect();
            found.places.push((uri.to_string(), here));
            found.short = short_places(uri, &lines, &tokens, &short, name, |i| names[i] == Some(Name::Global) && spelled(&tokens, i));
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
                        let (doc_names, doc_short) = crate::names::resolve_with_short(&toks);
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
                        let doc_lines = Lines::of(doc_src);
                        written.extend(here.map(|i| place_of(&doc_lines, &toks[i], name.len())));
                        if bare {
                            found.short.extend(short_places(doc_uri, &doc_lines, &toks, &doc_short, name, |i| doc_names[i] == Some(Name::Global) && spelled(&toks, i)));
                        }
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
    left_out: Option<(String, Place)>,
) -> String {
    let Some(found) = find_name(uri, src, line, character, docs, true) else {
        return "[]".to_string();
    };
    let file = |uri: &str| buffer_path(uri).map(|p| identity_or_self(&p));
    let mut locs = Vec::new();
    for (doc_uri, places) in &found.places {
        let left_out = left_out.as_ref().filter(|(uri, _)| uri == doc_uri || (file(uri).is_some() && file(uri) == file(doc_uri)));
        for place @ (l, s, e) in places {
            if left_out.is_some_and(|(_, declared)| declared == place) {
                continue;
            }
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
/// `constant`: whether it is a module's `let`, by whose name no pattern may bind.
fn rename_clash(uri: &str, src: &str, places: &[Place], found: &Found, new_name: &str, constant: bool) -> Option<String> {
    use crate::lexer::TokenKind as K;
    use crate::names::Name;
    let tokens = Lexer::new(src, 0, uri).tokenize().ok()?;
    let names = crate::names::resolve(&tokens);
    let lines = Lines::of(src);
    let renamed: Vec<bool> = tokens.iter().map(|t| crate::names::word(t).is_some_and(|(n, _)| n == found.name) && places.contains(&place_of(&lines, t, found.name.len()))).collect();
    // The text as it would be, and where in it each token of this one is.
    let mut after: Vec<crate::lexer::Token> = Vec::with_capacity(tokens.len());
    let mut at: Vec<usize> = Vec::with_capacity(tokens.len());
    for (i, token) in tokens.iter().enumerate() {
        let mut token = token.clone();
        if renamed[i] {
            let place = place_of(&lines, &tokens[i], found.name.len());
            if found.short.iter().any(|(of, short, ..)| of == uri && *short == place) {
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
        // Beside another that is declared there under that name, `(a: i64, b: i64)` or `loop i, x in`: nothing
        // need read either.
        let beside = names[i] == Some(Name::Local(i))
            && !renamed[i]
            && crate::names::word(&tokens[i]).is_some_and(|(n, _)| n == new_name)
            && (0..tokens.len()).any(|j| {
                let one_list = || lookup::opened(&tokens, i).filter(|&at| matches!(tokens[at].kind, K::LParen | K::LBracket)).is_some_and(|at| lookup::opened(&tokens, j) == Some(at));
                let in_a_row = || i != j && tokens[i.min(j) + 1..i.max(j)].iter().all(|t| matches!(t.kind, K::Comma | K::Amp));
                renamed[j] && names[j] == Some(Name::Local(j)) && (one_list() || in_a_row())
            });
        taken || beside || then[at[i]] != was
    });
    let is_new = |k: usize| matches!(&after[k].kind, K::Ident(n) if n == new_name);
    let a_constant = || constant && bare || (1..after.len()).any(|k| is_new(k) && matches!(after[k - 1].kind, K::Let) && then[k] == Some(Name::Global));
    let bound = || crate::names::bound_by_patterns(&after).into_iter().find(|&k| is_new(k)).filter(|_| a_constant());
    let line = clash.map(|i| tokens[i].span.line()).or_else(|| bound().map(|k| after[k].span.line()))?;
    let file = uri.rsplit('/').next().unwrap_or(uri);
    Some(format!("with '{}' renamed to '{new_name}', the code at {file}:{} would mean something else", found.name, line))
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
    if !fits || reserved || new_name == "_" {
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
    let mut constant = false;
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
            constant = ast.as_ref().is_ok_and(|ast| ast.items.iter().any(|item| matches!(&item.kind, ItemKind::Global { mutable: false, name, .. } if *name == found.name)));
            let start = |item: &crate::ast::Item| found.name == "main" && matches!(&item.kind, ItemKind::FnDef { name, .. } if name == "main");
            if ast.as_ref().is_ok_and(|ast| ast.items.iter().any(start)) {
                return Err("'main' is where a program starts, and is found by that name, so it cannot be renamed".to_string());
            }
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
            if let Some(why) = rename_clash(doc_uri, &text_of(doc_uri), places, &found, new_name, constant) {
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
                let (&(l, s, e), before) = found.short.iter().find(|(of, at, ..)| of == doc_uri && at == place).map_or((place, ""), |(_, _, whole, before)| (whole, before.as_str()));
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
    start: usize,
    /// Where what comes before the name's `.` ends, if it has one: `lib` in `lib.f(`, `f()` in `f().g(`.
    receiver: Option<usize>,
    /// How many arguments come before the cursor's.
    at: usize,
}

/// The text up to `end` with what is no code (strings, characters, comments) made spaces: where each ends is
/// known only from the front, and the last may be open still.
fn code_before(src: &str, end: usize) -> Vec<u8> {
    let mut code = src.as_bytes()[..end].to_vec();
    let find = |from: usize, what: &str| src.get(from..end).and_then(|rest| rest.find(what)).map_or(end, |at| from + at + what.len());
    let mut i = 0;
    while i < end {
        let rest = &src.as_bytes()[i..end];
        let to = match rest {
            [b'/', b'/', ..] => find(i, "\n"),
            [b'/', b'*', ..] => {
                let (mut depth, mut at) = (1, i + 2);
                while depth > 0 && at < end {
                    let (step, by) = match &src.as_bytes()[at..end] {
                        [b'/', b'*', ..] => (2, 1),
                        [b'*', b'/', ..] => (2, -1),
                        _ => (1, 0),
                    };
                    at += step;
                    depth += by;
                }
                at
            }
            [b'r', after @ ..] if (i == 0 || !(code[i - 1].is_ascii_alphanumeric() || code[i - 1] == b'_')) && after.iter().find(|&&b| b != b'#') == Some(&b'"') => {
                let hashes = after.iter().take_while(|&&b| b == b'#').count();
                find(i + hashes + 2, &format!("\"{}", "#".repeat(hashes)))
            }
            // A label, `'outer`, is code.
            [b'\'', first, third, ..] if (first.is_ascii_alphabetic() || *first == b'_') && *third != b'\'' => i + 1,
            [quote @ (b'"' | b'\''), ..] => {
                let mut at = i + 1;
                while at < end && src.as_bytes()[at] != *quote {
                    at += if src.as_bytes()[at] == b'\\' { 2 } else { 1 };
                }
                (at + 1).min(end)
            }
            _ => {
                i += 1;
                continue;
            }
        };
        code[i..to].iter_mut().filter(|b| **b != b'\n').for_each(|b| *b = b' ');
        i = to;
    }
    code
}

/// The call around `(line, character)`, read backwards from there: the text need not be whole.
fn find_call_context(src: &str, line: usize, character: usize) -> Option<Call> {
    let code = code_before(src, offset_at_position(src, line, character));
    let bytes = code.as_slice();
    let mut i = bytes.len();
    let mut paren_depth: i32 = 0;
    let mut bracket_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    let mut commas: usize = 0;
    let mut open_paren: Option<usize> = None;

    while i > 0 {
        i -= 1;
        let b = bytes[i];
        match b {
            b')' => paren_depth += 1,
            b'(' => {
                if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 {
                    // Brackets round part of an argument, or a tuple's: the call is further out.
                    let before = bytes[..i].trim_ascii_end().last();
                    if before.is_none_or(|b| !(b.is_ascii_alphanumeric() || b"_)]}".contains(b))) {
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
    // The header of a function is no call of it.
    let whole = bytes[..pos].iter().rposition(|b| !(b.is_ascii_alphanumeric() || b"_.".contains(b))).map_or(0, |k| k + 1);
    let lead = bytes[..whole].trim_ascii_end();
    if lead.len() < whole && lead.ends_with(b"fn") && !lead[..lead.len() - 2].last().is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        return None;
    }
    let receiver = (pos > 0 && bytes[pos - 1] == b'.').then(|| pos - 1);
    Some(Call { name: callee.to_string(), start: pos, receiver, at: commas })
}

fn build_signature_help(
    uri: &str,
    src: &str,
    line: usize,
    character: usize,
    docs: &HashMap<String, String>,
    facts: Option<&crate::lint::Facts>,
) -> Option<String> {
    let Call { name, start, receiver, at } = find_call_context(src, line, character)?;
    // `v.push(x)`: `v` is the first parameter's, and `x` the second's.
    let look = Lookup::new(uri, src, docs, facts);
    let (module, index, passed) = look.called(&name, start, receiver.map(|end| (look.receiver(end), end)))?;
    let lookup::Header { label, params, .. } = &module.functions[index];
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
        escape_json(label),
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
        let lines = Lines::of(src);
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
            let (line0, col0) = name_start(&lines, item.span, &name);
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

fn collect_inlay_hints_expr(
    expr: &crate::ast::Expr,
    look: &Lookup,
    out: &mut Vec<(crate::diag::Span, String)>,
) {
    use crate::ast::ExprKind;
    match &expr.kind {
        ExprKind::Call { callee, args, .. } => {
            collect_inlay_hints_expr(callee, look, out);
            for a in args {
                collect_inlay_hints_expr(a, look, out);
            }
            let called = match &callee.kind {
                ExprKind::Ident(name) => look.called(name, callee.span.start(), None),
                ExprKind::Field { base, name } => look.called(name, callee.span.start(), Some((base.span.start(), base.span.end()))),
                _ => None,
            };
            if let Some((module, index, passed)) = called {
                for (param, arg) in module.functions[index].params[passed..].iter().zip(args) {
                    let Some((name, _)) = param.split_once(": ") else { break };
                    if name != "self" && name != "_" && !matches!(&arg.kind, ExprKind::Ident(written) if written == name) {
                        out.push((arg.span, name.to_string()));
                    }
                }
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_inlay_hints_expr(left, look, out);
            collect_inlay_hints_expr(right, look, out);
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
            collect_inlay_hints_expr(e, look, out);
        }
        ExprKind::Ok(e) => e.iter().for_each(|e| collect_inlay_hints_expr(e, look, out)),
        ExprKind::Instantiate { base, .. } => collect_inlay_hints_expr(base, look, out),
        ExprKind::Index { base, index } => {
            collect_inlay_hints_expr(base, look, out);
            collect_inlay_hints_expr(index, look, out);
        }
        ExprKind::SliceExpr { base, start, end } => {
            for e in std::iter::once(base).chain(start).chain(end) {
                collect_inlay_hints_expr(e, look, out);
            }
        }
        ExprKind::ArrayRepeat { val, count } => {
            collect_inlay_hints_expr(val, look, out);
            collect_inlay_hints_expr(count, look, out);
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            collect_inlay_hints_expr(cond, look, out);
            collect_inlay_hints_expr(then_expr, look, out);
            collect_inlay_hints_expr(else_expr, look, out);
        }
        ExprKind::MatchExpr { scrutinee, arms } => {
            collect_inlay_hints_expr(scrutinee, look, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_inlay_hints_expr(g, look, out);
                }
                collect_inlay_hints_expr(&arm.value, look, out);
            }
        }
        ExprKind::Block { stmts, value } => {
            let block = crate::ast::Block { stmts: stmts.clone(), span: expr.span };
            collect_inlay_hints_block(&block, look, out);
            collect_inlay_hints_expr(value, look, out);
        }
        ExprKind::Catch { expr: e, handler, .. } => {
            collect_inlay_hints_expr(e, look, out);
            collect_inlay_hints_block(handler, look, out);
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                collect_inlay_hints_expr(fe, look, out);
            }
        }
        ExprKind::ArrayLit(elems) | ExprKind::TupleLit(elems) | ExprKind::Builtin { args: elems, .. } => {
            for e in elems {
                collect_inlay_hints_expr(e, look, out);
            }
        }
        ExprKind::FnLit { body, .. } => {
            collect_inlay_hints_block(body, look, out);
        }
        ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Char(_) | ExprKind::Null | ExprKind::Ident(_) | ExprKind::Left => {}
    }
}

fn collect_inlay_hints_block(
    block: &crate::ast::Block,
    look: &Lookup,
    out: &mut Vec<(crate::diag::Span, String)>,
) {
    use crate::ast::StmtKind;
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => {
                collect_inlay_hints_expr(init, look, out);
            }
            StmtKind::Assign { target, value, .. } => {
                collect_inlay_hints_expr(target, look, out);
                collect_inlay_hints_expr(value, look, out);
            }
            StmtKind::Expr(e) => {
                collect_inlay_hints_expr(e, look, out);
            }
            StmtKind::Defer(s) | StmtKind::ErrDefer(s) => {
                let tmp = crate::ast::Block { stmts: vec![(**s).clone()], span: s.span };
                collect_inlay_hints_block(&tmp, look, out);
            }
            StmtKind::Return(Some(e)) | StmtKind::Panic { msg: Some(e) } => {
                collect_inlay_hints_expr(e, look, out);
            }
            StmtKind::If { cond, then_block, else_branch } => {
                collect_inlay_hints_expr(cond, look, out);
                collect_inlay_hints_block(then_block, look, out);
                if let Some(eb) = else_branch {
                    match &**eb {
                        crate::ast::ElseBranch::Block(b) => {
                            collect_inlay_hints_block(b, look, out);
                        }
                        crate::ast::ElseBranch::ElseIf(s) => {
                            let tmp = crate::ast::Block { stmts: vec![s.clone()], span: s.span };
                            collect_inlay_hints_block(&tmp, look, out);
                        }
                    }
                }
            }
            StmtKind::Loop { kind, body, .. } => {
                match &**kind {
                    crate::ast::LoopKind::Infinite => {}
                    crate::ast::LoopKind::While(e) | crate::ast::LoopKind::Each { iterable: e, .. } => collect_inlay_hints_expr(e, look, out),
                    crate::ast::LoopKind::Range { start, end, .. } => {
                        collect_inlay_hints_expr(start, look, out);
                        collect_inlay_hints_expr(end, look, out);
                    }
                }
                collect_inlay_hints_block(body, look, out);
            }
            StmtKind::Block(body) => collect_inlay_hints_block(body, look, out),
            StmtKind::Assert { cond, message, .. } => {
                for e in std::iter::once(cond).chain(message) {
                    collect_inlay_hints_expr(e, look, out);
                }
            }
            StmtKind::Match { scrutinee, arms } => {
                collect_inlay_hints_expr(scrutinee, look, out);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        collect_inlay_hints_expr(guard, look, out);
                    }
                    collect_inlay_hints_block(&arm.body, look, out);
                }
            }
            StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { msg: None } => {}
        }
    }
}

fn build_inlay_hints(uri: &str, src: &str, docs: &HashMap<String, String>, facts: Option<&crate::lint::Facts>) -> String {
    let Ok(tokens) = Lexer::new(src, 0, uri).tokenize() else {
        return "[]".to_string();
    };
    let Ok(ast) = Parser::new(tokens, uri).parse_module() else {
        return "[]".to_string();
    };
    let look = Lookup::new(uri, src, docs, facts);
    let mut found = Vec::new();
    for item in &ast.items {
        match &item.kind {
            ItemKind::FnDef { body, .. } | ItemKind::TestDef { body, .. } => collect_inlay_hints_block(body, &look, &mut found),
            ItemKind::Global { init: e, .. } | ItemKind::Assert { cond: e } => collect_inlay_hints_expr(e, &look, &mut found),
            ItemKind::TypeDef { body: TypeDefBody::Struct { fields, .. }, .. } => {
                fields.iter().filter_map(|f| f.default.as_ref()).for_each(|e| collect_inlay_hints_expr(e, &look, &mut found));
            }
            ItemKind::TypeDef { .. } | ItemKind::Use { .. } | ItemKind::ExternFn { .. } | ItemKind::ExternVar { .. } => {}
        }
    }
    let lines = Lines::of(src);
    let out: Vec<String> = found
        .iter()
        .map(|(span, pname)| {
            let (line0, col0) = lines.at(span.start());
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
