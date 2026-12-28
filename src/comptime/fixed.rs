//! Fixed values: a module-level `let` or `var`'s first value, and what `$` marks.
//!
//! One that is only literals and names is worked out where it is declared. One that needs code run
//! is kept as it is written (`Pending`) and worked out once, the first time something asks: the
//! type checker for a number it needs, another fixed value that reads it, or, when a program is
//! built, its code: what the entry reaches names every global it reads (`work_out`), and a table
//! nothing names costs the build nothing. `strata check`, the tests and the tools that work from
//! the checked program have every one worked out (`all`), so one that fails is found though nothing
//! uses it.

use super::eval::EvalError;
use super::interp::{self, Machine};
use super::kept::Place;
use super::value::Value;
use crate::diag::{Diagnostic, Span};
use crate::ir::{Instr, IrProgram, StringId};
use crate::typed_ast::{TypedExpr, TypedGlobal, TypedProgram};
use crate::types::{FnId, GlobalId, Ty, TypeTable};
use std::cell::RefCell;
use crate::quick::HashMap;
use std::sync::Arc;

/// A value not worked out yet: what gives it, and what a message about it says.
#[derive(Debug, Clone)]
pub struct Pending {
    pub expr: TypedExpr,
    pub file: String,
    pub span: Span,
    /// "`TABLE`", or what `$` marks.
    pub what: String,
    /// What its result is kept under, if it may be.
    pub place: Option<Place>,
}

/// The values worked out so far.
pub type Worked = RefCell<HashMap<GlobalId, Arc<Value>>>;

/// A global's first value, as the program's data holds it.
#[derive(Debug, Clone, Default)]
pub struct Init {
    pub int: Option<i64>,
    pub float: Option<f64>,
    pub text: Option<String>,
    pub bytes: Option<Vec<u8>>,
    /// The words that are functions' addresses, each as its offset and its function:
    /// `let TABLE = [one, two]`. The value's own bytes are zero there, and the linker writes the
    /// address (BUG 333).
    pub fns: Vec<(usize, FnId)>,
    /// The strings held in an array or a record: the offset of each one's pointer, and its text,
    /// for the linker to point the word at (BUG 370). `let NAMES = ["alpha", "beta"]`.
    pub strs: Vec<(usize, String)>,
}

impl Init {
    /// `value`, of type `ty`, in a program of `functions` functions.
    pub fn of(value: &Value, ty: &Ty, types: &TypeTable, functions: usize) -> Init {
        let mut init = Init::default();
        match value {
            Value::Int(v) => match interp::fn_of(*v as u64) {
                // Only where the type says a function: -1 in an `i64` has the mark's bits too.
                Some(f)
                    if f < functions && may_be_fn(ty) =>
                {
                    init.fns.push((0, f));
                    init.int = Some(0);
                }
                _ => init.int = Some(*v),
            },
            Value::Float(f) => init.float = Some(*f),
            Value::Str(t) => init.text = Some(t.clone()),
            Value::Bytes(b) => {
                let mut b = b.clone();
                interp::fn_words(ty, &b, 0, types, &mut init.fns);
                init.fns.retain(|&(_, f)| f < functions);
                for &(at, _) in &init.fns {
                    b[at..at + 8].fill(0);
                }
                let mut texts = Vec::new();
                interp::str_words(ty, &b, 0, types, &mut texts);
                for (at, text) in texts {
                    b[at..at + 8].fill(0);
                    init.strs.push((at, text.iter().map(|&c| c as char).collect()));
                }
                init.bytes = Some(b);
            }
        }
        init
    }
}

/// Whether a value of `ty` held in one number may be a function's address.
pub fn may_be_fn(ty: &Ty) -> bool {
    match ty.base() {
        Ty::Fn { .. } => true,
        Ty::Optional(inner) => matches!(inner.base(), Ty::Fn { .. }),
        _ => false,
    }
}

/// The error a program is refused with when `what`, written at `span` of `file`, cannot be worked
/// out. One that failed because of another is reported where that other is.
pub fn report(err: &EvalError, globals: &[TypedGlobal], what: &str, span: Span, file: &str) -> Diagnostic {
    if let EvalError::Of(gid, err) = err
        && let Some(p) = &globals[*gid].pending
    {
        return report(err, globals, &p.what, p.span, &p.file);
    }
    let global_name = |gid: GlobalId| {
        let g = &globals[gid];
        let short = g.name.split_once('_').map_or(g.name.as_str(), |(_, n)| n).to_string();
        (short, g.mutable)
    };
    let reason = |err: &EvalError| -> String {
        match err {
            EvalError::NotConstant(why) => format!("compile time cannot use {why}"),
            EvalError::NotConstantGlobal(gid) => match global_name(*gid) {
                (n, true) => format!("it uses `{n}`, a `var`, which may change"),
                (n, false) => format!("`{n}` is not known when compiling"),
            },
            EvalError::Fault(m) => m.clone(),
            EvalError::InCall { .. } | EvalError::Of(..) => format!("{err:?}"),
        }
    };
    let msg = match err {
        EvalError::NotConstant(why) => format!("{what} must be known when compiling, but it uses {why}"),
        EvalError::NotConstantGlobal(gid) => match global_name(*gid) {
            (short, true) => format!("{what} must be known when compiling, but it uses `{short}`, a `var`, which may change"),
            (short, false) => format!("{what} must be known when compiling, but `{short}` is not"),
        },
        EvalError::Fault(m) => format!("working out {what} when compiling: {m}"),
        // `CRC32_TABLE -> crc_table (line 12) -> poly_step (line 4): ...`
        EvalError::InCall { chain, reason: why } => format!("{what} -> {}: {}", crate::sema::shorten_chain(chain), reason(why)),
        EvalError::Of(..) => unreachable!("only a pending value fails as another's reason"),
    };
    Diagnostic::new(span, file, msg)
}

/// Works out `program`'s values, each the first time it is asked for.
struct Workshop<'a> {
    program: &'a TypedProgram,
    worked: &'a Worked,
    machine: Option<Machine<'a>>,
}

impl<'a> Workshop<'a> {
    fn init(&mut self, gid: GlobalId) -> Result<Init, Diagnostic> {
        let (program, worked) = (self.program, self.worked);
        let machine = self.machine.get_or_insert_with(|| Machine::new(program.view(), &|_| true, worked, &program.kept));
        let value = machine.fixed(gid).map_err(|e| report(&e, &program.globals, "a constant", Span::default(), ""))?;
        Ok(Init::of(&value, &program.globals[gid].ty, &program.types, program.functions.len()))
    }
}

/// Work out every value of `program`, in the order they are declared.
pub fn all(program: &mut TypedProgram, but_of: &crate::quick::HashSet<String>) -> Result<(), Diagnostic> {
    let mut inits = Vec::new();
    {
        let worked = RefCell::new(std::mem::take(&mut program.worked));
        let mut shop = Workshop { program, worked: &worked, machine: None };
        for g in program.globals.iter().filter(|g| g.pending.as_ref().is_some_and(|p| !but_of.contains(&p.file))) {
            inits.push((g.id, shop.init(g.id)?));
        }
    }
    for (gid, init) in inits {
        program.globals[gid].init = init;
        program.globals[gid].pending = None;
    }
    Ok(())
}

/// Work out the values the code of `ir`, just lowered from `program`, can reach, and write them
/// into its data.
pub fn work_out(program: &TypedProgram, ir: &mut IrProgram) -> Result<(), Diagnostic> {
    if ir.unworked.is_empty() {
        return Ok(());
    }
    let worked = RefCell::new(program.worked.clone());
    let mut shop = Workshop { program, worked: &worked, machine: None };
    let mut strings: HashMap<Vec<u8>, StringId> = ir.strings.iter().cloned().zip(0..).collect();
    let (mut seen, mut read) = (vec![false; ir.functions.len()], vec![false; ir.globals.len()]);
    let mut ways: Vec<FnId> = ir.entry_fn.into_iter().chain(ir.crashed).chain(ir.show).chain(ir.load).chain(ir.dll_exports.iter().map(|e| e.1)).collect();
    while let Some(f) = ways.pop() {
        if std::mem::replace(&mut seen[f], true) {
            continue;
        }
        // The report of a fault, which is no function here, calls them.
        if Some(f) == ir.trace_stop {
            ways.extend(ir.trace_stop_from.into_iter().chain(ir.trace_tell));
        }
        let mut named = Vec::new();
        for ins in ir.functions[f].blocks.iter().flat_map(|b| &b.instrs) {
            match ins {
                Instr::Call { fn_id, .. } | Instr::FnAddr { fn_id, .. } => ways.push(*fn_id),
                Instr::GlobalAddr { global_id, .. } => named.push(*global_id),
                _ => {}
            }
        }
        for gid in named {
            if std::mem::replace(&mut read[gid], true) {
                continue;
            }
            if ir.unworked.remove(&gid) {
                let init = shop.init(gid)?;
                let texts = &mut ir.strings;
                let mut intern = |text: &str| {
                    let raw: Vec<u8> = text.chars().map(|c| c as u8).collect();
                    *strings.entry(raw).or_insert_with_key(|raw| {
                        texts.push(raw.clone());
                        texts.len() - 1
                    })
                };
                ir.globals[gid] = crate::ir::data_of(&program.types, &program.globals[gid], &init, &mut intern);
            }
            ways.extend(ir.globals[gid].init_fns.iter().map(|w| w.1));
        }
    }
    Ok(())
}
