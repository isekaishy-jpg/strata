//! The results of fixed values, kept from one build for the next.
//!
//! What a value is depends on the code that makes it and on nothing else: it reads no file and no
//! clock. So a result is kept under a key made of all that code could be: the contents of the file it
//! is written in and of every file that one can see through its imports, where in the file it is
//! written, the compiler, and the kind of build. What is written in a generic function may reach the
//! code of the types it is made for, which its own file need not import: its key is every file of the
//! program and those types. A changed file changes the key, and the result is worked out again.
//!
//! Only one that took long is looked for or kept: reading a small one takes longer than making it.
//! A build uses what it finds. `strata check` and the tests work every one out all the same and compare,
//! so a result that is not what its code gives is found, and is an error.

use super::interp;
use super::value::Value;
use crate::module::{ModuleId, ProgramModules, content_hash};
use crate::types::{Ty, TypeTable};
use crate::quick::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

/// The steps after which a kept result is looked for: a sixth of a millisecond's work, about twice
/// what looking costs.
pub const LOOK_AFTER: u64 = 50_000;
/// The steps a value takes for its result to be kept: writing one is most of a millisecond, once.
pub const KEEP_AFTER: u64 = 500_000;

/// How long a result nothing asks for is kept, and how often the folder is looked through.
const KEPT_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const HEADER: &[u8] = b"strata-kept 1\n";

/// Where a fixed value is written: what tells it from every other of its program.
#[derive(Debug, Clone)]
pub struct Place {
    pub module: ModuleId,
    /// The first byte of its expression in the module's file.
    pub at: usize,
    /// What the type parameters around it stand for, where it is in a generic function.
    pub made_for: String,
}

/// One module, as the results made by its code depend on it.
#[derive(Debug)]
struct Code {
    path: String,
    /// `None` for one whose text the loader did not have.
    contents: Option<u64>,
    /// Each name it gives a module, and the module; and the others it takes names from.
    names: Vec<(String, ModuleId)>,
}

/// The results kept for one program.
#[derive(Debug)]
pub struct Kept {
    modules: Vec<Code>,
    entry: ModuleId,
    /// `std.reflect`, which any code may use without importing it.
    reflect: Option<ModuleId>,
    checks: bool,
    /// Work every value out, and compare what was kept with it.
    pub compare: bool,
    folder: PathBuf,
    /// The compiler and the kind of build.
    maker: OnceLock<String>,
    keys: Vec<OnceLock<Option<u64>>>,
}

impl Kept {
    pub fn of(program: &ProgramModules) -> Kept {
        let modules: Vec<Code> = program
            .modules
            .iter()
            .map(|m| {
                let mut names: Vec<(String, ModuleId)> = m.imports.iter().map(|(name, &id)| (name.clone(), id)).collect();
                names.extend(m.imported_symbols.iter().map(|(name, s)| (format!("{name}={}", s.1), s.0)));
                names.extend(m.relifts.iter().map(|r| (String::new(), r.from_module)));
                names.extend(m.tests_of.map(|of| ("tests".to_string(), of)));
                names.sort();
                Code { path: m.path.display().to_string(), contents: m.contents, names }
            })
            .collect();
        Kept {
            keys: modules.iter().map(|_| OnceLock::new()).collect(),
            modules,
            entry: program.entry_id,
            reflect: program.reflect,
            checks: program.debug_build,
            compare: !program.used_only,
            folder: std::env::temp_dir().join("strata-kept-values"),
            maker: OnceLock::new(),
        }
    }

    /// A hash of module `from`'s code and of all it can see.
    fn code_seen_from(&self, from: ModuleId) -> Option<u64> {
        *self.keys[from].get_or_init(|| {
            // By path: the modules' numbers are this program's own.
            let mut seen = BTreeMap::new();
            let mut ways: Vec<ModuleId> = [from].into_iter().chain(self.reflect).collect();
            while let Some(id) = ways.pop() {
                let m = &self.modules[id];
                // The two halves of a file whose tests are being built have one path.
                if seen.insert((&m.path, id), m.contents?).is_none() {
                    ways.extend(m.names.iter().map(|n| n.1));
                }
            }
            let mut text = String::new();
            for ((path, id), contents) in seen {
                let _ = writeln!(text, "{contents:016x} {path}");
                for (name, of) in &self.modules[id].names {
                    let _ = writeln!(text, "{name} {}", self.modules[*of].path);
                }
            }
            Some(content_hash(text.as_bytes()))
        })
    }

    fn key(&self, place: &Place) -> Option<u64> {
        let mut text = self.maker.get_or_init(|| format!("{}\nchecks {}\n", crate::driver::compiler_identity(), self.checks)).clone();
        let _ = writeln!(text, "{} {}", self.modules[place.module].path, place.at);
        if place.made_for.is_empty() {
            let _ = writeln!(text, "{:016x}", self.code_seen_from(place.module)?);
        } else {
            let _ = writeln!(text, "{}\n{:016x}", place.made_for, self.code_seen_from(self.entry)?);
            // What the entry imports need not be all: a library's other files, given beside it.
            for m in 0..self.modules.len() {
                let _ = writeln!(text, "{:016x}", self.code_seen_from(m)?);
            }
        }
        Some(content_hash(text.as_bytes()))
    }

    fn file(&self, key: u64) -> PathBuf {
        self.folder.join(format!("{key:016x}.value"))
    }

    /// The result kept for the value of type `ty` written at `place`, if there is one.
    pub fn find(&self, place: &Place, ty: &Ty, types: &TypeTable) -> Option<Value> {
        let key = self.key(place)?;
        let path = self.file(key);
        let bytes = std::fs::read(&path).ok()?;
        let value = read_value(&bytes, key, ty, types)?;
        // Used now, as far as the cleaning of the folder is concerned; once a day is enough.
        let aged = std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|t| t > DAY));
        if aged {
            let _ = std::fs::File::options().append(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        }
        Some(value)
    }

    /// Keep `value`, just worked out. Where it cannot be written the next build works it out again,
    /// which is no error.
    pub fn keep(&self, place: &Place, value: &Value, ty: &Ty, types: &TypeTable) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let Some(key) = self.key(place) else { return };
        let Some(bytes) = write_value(value, key, ty, types) else { return };
        if std::fs::create_dir_all(&self.folder).is_err() {
            return;
        }
        crate::project::fresh::prune(&self.folder, KEPT_FOR, DAY);
        // Written beside it and moved into place, so another build never sees half of one.
        let part = self.folder.join(format!("{key:016x}.{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        if std::fs::write(&part, bytes).is_err() || std::fs::rename(&part, self.file(key)).is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }

    /// Compare what is kept for `place` with `value`, just worked out, and keep `value` where
    /// nothing is. What is wrong, if they are not the same.
    pub fn compare(&self, place: &Place, value: &Value, ty: &Ty, types: &TypeTable) -> Result<(), String> {
        let Some(key) = self.key(place) else { return Ok(()) };
        let Some(now) = write_value(value, key, ty, types) else { return Ok(()) };
        match std::fs::read(self.file(key)) {
            // One that cannot be read back is no result: it is written again.
            Ok(before) if before != now && read_value(&before, key, ty, types).is_some() => {
                self.keep(place, value, ty, types);
                Err("a result kept from an earlier build was not what its code gives: a fault in Strata. It is put right".to_string())
            }
            Ok(before) if before == now => Ok(()),
            _ => {
                self.keep(place, value, ty, types);
                Ok(())
            }
        }
    }
}

/// `value` as it is kept: the header, the key, what kind of value it is, its bytes, the strings in it
/// with their places, and a hash of it all. `None` for one that holds a function, which is
/// a number in this program only.
fn write_value(value: &Value, key: u64, ty: &Ty, types: &TypeTable) -> Option<Vec<u8>> {
    let mut out = HEADER.to_vec();
    out.extend(key.to_le_bytes());
    let mut part = |kind: u8, bytes: &[u8]| {
        out.push(kind);
        out.extend((bytes.len() as u64).to_le_bytes());
        out.extend(bytes);
    };
    match value {
        Value::Int(v) if !super::fixed::may_be_fn(ty) => part(b'i', &v.to_le_bytes()),
        Value::Int(_) => return None,
        Value::Float(f) => part(b'f', &f.to_bits().to_le_bytes()),
        Value::Str(t) => part(b's', &t.chars().map(|c| c as u8).collect::<Vec<u8>>()),
        Value::Bytes(b) => {
            let (mut fns, mut texts) = (Vec::new(), Vec::new());
            interp::fn_words(ty, b, 0, types, &mut fns);
            if !fns.is_empty() {
                return None;
            }
            interp::str_words(ty, b, 0, types, &mut texts);
            let mut b = b.clone();
            for (at, _) in &texts {
                b[*at..at + 8].fill(0);
            }
            part(b'b', &b);
            for (at, text) in texts {
                part(b't', &[&(at as u64).to_le_bytes()[..], &text].concat());
            }
        }
    }
    let hash = content_hash(&out);
    out.extend(hash.to_le_bytes());
    Some(out)
}

/// What `write_value` wrote under `key`; `None` for anything else.
fn read_value(kept: &[u8], key: u64, ty: &Ty, types: &TypeTable) -> Option<Value> {
    let (all, hash) = kept.split_last_chunk::<8>()?;
    if u64::from_le_bytes(*hash) != content_hash(all) {
        return None;
    }
    let mut rest = all.strip_prefix(HEADER)?.strip_prefix(&key.to_le_bytes()[..])?;
    let mut next = || -> Option<(u8, &[u8])> {
        let (kind, after) = rest.split_first()?;
        let (len, after) = after.split_first_chunk::<8>()?;
        let (bytes, after) = after.split_at_checked(u64::from_le_bytes(*len) as usize)?;
        rest = after;
        Some((*kind, bytes))
    };
    match next()? {
        (b'i', v) => Some(Value::Int(i64::from_le_bytes(v.try_into().ok()?))),
        (b'f', v) => Some(Value::Float(f64::from_bits(u64::from_le_bytes(v.try_into().ok()?)))),
        (b's', t) => Some(Value::Str(t.iter().map(|&b| b as char).collect())),
        (b'b', b) if b.len() == types.size_of(ty) => {
            let mut b = b.to_vec();
            while let Some((b't', text)) = next() {
                let (at, text) = text.split_first_chunk::<8>()?;
                let at = u64::from_le_bytes(*at) as usize;
                b.get_mut(at..at + 8)?.copy_from_slice(&interp::seal(text).to_le_bytes());
            }
            Some(Value::Bytes(b))
        }
        _ => None,
    }
}
