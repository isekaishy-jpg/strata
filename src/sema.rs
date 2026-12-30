use crate::quick::{HashMap, HashSet};

use crate::ast::*;
use crate::comptime::fixed::Worked;
use crate::diag::{Diagnostic, Errors, Span};
use crate::module::{ModuleId, ProgramModules};
use crate::typed_ast::*;
use crate::types::*;

mod alike;
mod endless;
mod bench;
mod explain;
mod hints;
mod pattern;
mod untaken;

#[derive(Debug, Clone, PartialEq)]
enum Symbol {
    Type(Ty),
    GenericType {
        mod_id: ModuleId,
        name: String,
    },
    Fn(FnId),
    GenericFn {
        mod_id: ModuleId,
        name: String,
    },
    Extern(ExternId),
    Global(GlobalId, Ty),
}

#[derive(Debug, Clone)]
struct TypeTemplate {
    type_params: Vec<TypeParam>,
    body: TypeDefBody,
}

#[derive(Debug, Clone)]
struct FnTemplate {
    type_params: Vec<TypeParam>,
    params: Vec<Param>,
    ret: Option<TypeExpr>,
    body: Block,
    /// How many names its module had declared or imported when the function was reached: its
    /// body is checked, whenever that is, seeing those and no later one.
    visible: usize,
}

/// A module's names, each with how many were there before it. A generic function's body is
/// checked later, for each set of type arguments, with the names its module had when the
/// function was declared: `limit` hides the rest for that while. Each template once kept a
/// copy of the whole table instead, and each instance made two more (BUG 326).
#[derive(Debug)]
struct Symbols {
    map: HashMap<String, (Symbol, usize)>,
    /// Names numbered at or above this are not seen.
    limit: usize,
    count: usize,
}

impl Default for Symbols {
    fn default() -> Self {
        Symbols { map: HashMap::default(), limit: usize::MAX, count: 0 }
    }
}

impl Symbols {
    fn get(&self, name: &str) -> Option<&Symbol> {
        self.map.get(name).filter(|(_, at)| *at < self.limit).map(|(sym, _)| sym)
    }

    fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Declare `name`, or give a name already seen a new meaning in its old place.
    fn insert(&mut self, name: String, sym: Symbol) {
        let at = match self.map.get(&name) {
            Some((_, at)) if *at < self.limit => *at,
            _ => {
                self.count += 1;
                self.count - 1
            }
        };
        self.map.insert(name, (sym, at));
    }

    /// Give `name` a meaning, or none, that is seen whatever `limit` hides, for a while: what it had before.
    fn lend(&mut self, name: &str, sym: Option<(Symbol, usize)>) -> Option<(Symbol, usize)> {
        match sym {
            Some(sym) => self.map.insert(name.to_string(), sym),
            None => self.map.remove(name),
        }
    }

    fn keys(&self) -> impl Iterator<Item = &String> {
        self.map.iter().filter(|(_, (_, at))| *at < self.limit).map(|(name, _)| name)
    }

    /// Every name of `other`, in the order it has them.
    fn extend_from(&mut self, other: &Symbols) {
        let mut names: Vec<(&String, &(Symbol, usize))> = other.map.iter().filter(|(_, (_, at))| *at < other.limit).collect();
        names.sort_by_key(|(_, (_, at))| *at);
        for (name, (sym, _)) in names {
            self.insert(name.clone(), sym.clone());
        }
    }
}

#[derive(Debug, Default)]
struct ModuleEnv {
    file_name: String,
    /// The module's name as imported: `std.bits`, `kit.crypto.sha3`.
    name: String,
    imports: HashMap<String, ModuleId>,
    symbols: Symbols,
    up_exports: HashMap<String, Symbol>,
    /// Every name the module declares, with the line of its first declaration: for the message
    /// when one is used before it.
    all_declared_names: HashMap<String, usize>,
    /// Pre-allocated placeholder IDs for same-module Struct/Union types, usable ONLY behind
    /// indirection (`*T`, `[]T`, `fn(...)`) before the type's definition is reached.
    forward_types: HashMap<String, Ty>,
    /// The files it embeds (`LoadedModule::embeds`).
    embeds: HashMap<String, std::sync::Arc<String>>,
}

/// A text written out: a `str`, unless bytes are what is wanted.
fn text_literal(text: String, expected: Option<&Ty>) -> TypedExpr {
    let ty = match expected {
        Some(t @ Ty::Slice(item)) if **item == Ty::U8 => t.clone(),
        _ => Ty::str_ty(),
    };
    TypedExpr { ty, kind: TypedExprKind::Str(text), at: NOWHERE }
}

/// A narrowing fact (`Sema::narrowed`).
#[derive(Clone)]
struct Narrow {
    name: String,
    depth: usize,
    levels: usize,
}

/// What gave a variable its value.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// Its own `let` or `var`, or the caller.
    Named,
    /// An arm of a `match`.
    Arm,
    /// A loop: a copy of the item, the item's address, or what `next` gave.
    Item,
    ItemPlace,
    Given,
    /// A loop's count of its turns, or the number a range has come to.
    Count,
}

struct LocalVar {
    ty: Ty,
    mutable: bool,
    decl_span: Option<Span>,
    used: bool,
    origin: Origin,
}

impl LocalVar {
    fn new(ty: Ty, mutable: bool) -> Self {
        Self {
            ty,
            mutable,
            decl_span: None,
            used: false,
            origin: Origin::Named,
        }
    }

    /// A name that a loop gives a value each turn.
    fn of_loop(ty: Ty, origin: Origin) -> Self {
        Self { origin, ..Self::new(ty, false) }
    }

    fn tracked(ty: Ty, mutable: bool, span: Span) -> Self {
        Self {
            ty,
            mutable,
            decl_span: Some(span),
            used: false,
            origin: Origin::Named,
        }
    }
}

/// Whether binary operator `op` applies to operands of type `t` (a union is handled apart), and
/// the kind of operand it wants if not.
fn operator_accepts(op: BinaryOp, t: &Ty) -> (bool, &'static str) {
    match op {
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => (t.is_numeric(), "integer or float"),
        BinaryOp::Mod
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::Shl
        | BinaryOp::Shr
        | BinaryOp::Rotl64
        | BinaryOp::Rotr64
        | BinaryOp::Rotl32
        | BinaryOp::Rotr32 => (t.is_int(), "integer"),
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            (t.is_numeric() || t.is_ptr(), "integer, float or pointer")
        }
        BinaryOp::Eq | BinaryOp::Ne => (t.is_scalar(), ""),
        BinaryOp::And | BinaryOp::Or => (true, ""),
    }
}

/// The operator a compound assignment applies (`+=` is `+`), or none for a plain `=`.
fn compound_binary_op(op: AssignOp) -> Option<BinaryOp> {
    Some(match op {
        AssignOp::Assign => return None,
        AssignOp::AddAssign | AssignOp::AddWrapAssign => BinaryOp::Add,
        AssignOp::SubAssign | AssignOp::SubWrapAssign => BinaryOp::Sub,
        AssignOp::MulAssign | AssignOp::MulWrapAssign => BinaryOp::Mul,
        AssignOp::DivAssign => BinaryOp::Div,
        AssignOp::ModAssign => BinaryOp::Mod,
        AssignOp::BitAndAssign => BinaryOp::BitAnd,
        AssignOp::BitOrAssign => BinaryOp::BitOr,
        AssignOp::BitXorAssign => BinaryOp::BitXor,
        AssignOp::ShlAssign => BinaryOp::Shl,
        AssignOp::ShrAssign => BinaryOp::Shr,
    })
}

/// A type argument read back as the expression it would be if the brackets were an index:
/// a name, a module-qualified name, or a value.
fn type_arg_as_expr(te: &TypeExpr) -> Option<Expr> {
    let kind = match &te.kind {
        TypeExprKind::Named { module: None, name, args } if args.is_empty() => ExprKind::Ident(name.clone()),
        TypeExprKind::Named { module: Some(m), name, args } if args.is_empty() => ExprKind::Field {
            base: Box::new(Expr { kind: ExprKind::Ident(m.clone()), span: te.span }),
            name: name.clone(),
        },
        TypeExprKind::Value(e) => return Some((**e).clone()),
        _ => return None,
    };
    Some(Expr { kind, span: te.span })
}

/// Whether `e` can only be a value: an item, what a pointer points to, what a call gives, or a field of one. A
/// name, and a name after a dot, may be a function's.
fn gives_a_value(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Index { .. } | ExprKind::Deref(_) | ExprKind::Call { .. } => true,
        ExprKind::Field { base, .. } => gives_a_value(base),
        _ => false,
    }
}

/// An index read back as the type argument it would be if the brackets gave one (M323): a name,
/// a module-qualified name, a generic type given its own arguments, a tuple of these, or a value.
fn expr_as_type_arg(e: &Expr) -> Option<TypeExpr> {
    let kind = match &e.kind {
        ExprKind::Ident(name) => TypeExprKind::Named { module: None, name: name.clone(), args: Vec::new() },
        ExprKind::Field { base, name } => match &base.kind {
            ExprKind::Ident(m) => TypeExprKind::Named { module: Some(m.clone()), name: name.clone(), args: Vec::new() },
            _ => return None,
        },
        ExprKind::Index { base, index } => match expr_as_type_arg(base)?.kind {
            TypeExprKind::Named { module, name, args } if args.is_empty() => {
                TypeExprKind::Named { module, name, args: vec![expr_as_type_arg(index)?] }
            }
            _ => return None,
        },
        ExprKind::Instantiate { base, type_args } => match expr_as_type_arg(base)?.kind {
            TypeExprKind::Named { module, name, args } if args.is_empty() => TypeExprKind::Named { module, name, args: type_args.clone() },
            _ => return None,
        },
        ExprKind::TupleLit(items) => TypeExprKind::Tuple(items.iter().map(expr_as_type_arg).collect::<Option<_>>()?),
        ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Bool(_) | ExprKind::Unary { .. } => TypeExprKind::Value(Box::new(e.clone())),
        _ => return None,
    };
    Some(TypeExpr { kind, span: e.span })
}

/// True if `ty` is, or contains where a type belongs, a value given for a value generic
/// parameter. A record or choice instance's arguments are not part of its `Ty`.
fn holds_generic_value(ty: &Ty) -> bool {
    match ty {
        Ty::Value(..) => true,
        Ty::Ptr(t) | Ty::Row(t) | Ty::Slice(t) | Ty::Array { elem: t, .. } | Ty::Optional(t) | Ty::Distinct(_, t) => holds_generic_value(t),
        Ty::ErrorUnion { ok, err } => holds_generic_value(ok) || holds_generic_value(err),
        Ty::Fn { params, ret, .. } => params.iter().any(holds_generic_value) || holds_generic_value(ret),
        _ => false,
    }
}

/// A chain of calls for an error: a call repeated in a row is written once with a count
/// (`deep (line 2) x 999`), and a long chain keeps its ends.
pub(crate) fn shorten_chain(chain: &[String]) -> String {
    let mut runs: Vec<(String, usize)> = Vec::new();
    for c in chain {
        match runs.last_mut() {
            Some((last, n)) if last == c => *n += 1,
            _ => runs.push((c.clone(), 1)),
        }
    }
    let shown: Vec<String> = runs.iter().map(|(c, n)| if *n > 1 { format!("{c} x {n}") } else { c.clone() }).collect();
    if shown.len() <= 12 {
        return shown.join(" -> ");
    }
    format!("{} -> ... {} more ... -> {}", shown[..5].join(" -> "), shown.len() - 10, shown[shown.len() - 5..].join(" -> "))
}

pub(crate) fn binary_op_symbol(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Mod => "%",
        BinaryOp::BitAnd => "&",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
        BinaryOp::Rotl64 | BinaryOp::Rotl32 => "rotl",
        BinaryOp::Rotr64 | BinaryOp::Rotr32 => "rotr",
    }
}

fn has_already(of: &str, what: &str, name: &str) -> String {
    format!("`{of}` already has a {what} `{name}`")
}

/// The type of a function of the language that takes and gives these.
fn strata_fn(params: &[Ty], ret: &Ty) -> Ty {
    Ty::Fn { params: params.to_vec(), ret: Box::new(ret.clone()), conv: CallConv::Strata, variadic: false }
}

/// Deepest chain of generic function bodies checked inside one another, and of generic types laid out so.
const MAX_GENERIC_DEPTH: usize = 64;

/// How the name of the local that gives a loop its items begins, where the program names none.
pub(crate) const LOOP_ITER: &str = "iter#";

/// Whether what is made `depth` levels inside others, with a name of `name` bytes, is of a kind that never ends.
/// Arguments that hold each other twice (`(T, T)`) double at every level, and would fill the memory long before
/// the levels ran out; one written with a name as long stands at the top, and is let be.
fn grows_without_end(depth: usize, name: impl Fn() -> usize) -> bool {
    depth >= MAX_GENERIC_DEPTH || depth >= 8 && name() > 1 << 16
}

/// The most bytes a value may take. Frame offsets and field displacements are 32-bit in the
/// machine code, so a larger type could not be addressed; computing its size could also wrap.
pub const MAX_TYPE_SIZE: usize = i32::MAX as usize;

/// Works out values as the program stands while it is checked. The interpreter, and the file list it
/// reports positions with, are made only when one needs code run: most never do, and a program may
/// have thousands of constants.
struct Shop<'s, 'a> {
    sema: &'s Sema<'a>,
    /// A function whose body is checked, which may run.
    ready: &'s dyn Fn(FnId) -> bool,
    files: &'s std::cell::OnceCell<Vec<String>>,
    machine: std::cell::RefCell<Option<crate::comptime::interp::Machine<'s>>>,
}

impl Shop<'_, '_> {
    fn with<R>(&self, work: impl FnOnce(&mut crate::comptime::interp::Machine) -> R) -> R {
        let sema = self.sema;
        let mut machine = self.machine.borrow_mut();
        work(machine.get_or_insert_with(|| {
            let view = crate::ir::ProgramView {
                types: &sema.types,
                externs: &sema.externs,
                globals: &sema.globals,
                functions: &sema.functions,
                files: self.files.get_or_init(|| sema.file_names()),
                reflect: sema.reflect,
                defaults: &sema.struct_defaults,
                debug_build: sema.program.debug_build,
            };
            crate::comptime::interp::Machine::new(view, self.ready, &sema.constants, &sema.kept)
        }))
    }

    /// The value of `e`, by running it.
    fn run(&self, e: &TypedExpr) -> Result<crate::comptime::Value, crate::comptime::EvalError> {
        self.with(|m| m.eval(e))
    }

    /// The value of the global `gid`, worked out now if it was left.
    fn fixed(&self, gid: GlobalId) -> Result<std::sync::Arc<crate::comptime::Value>, crate::comptime::EvalError> {
        if let Some(v) = self.sema.constants.borrow().get(&gid) {
            return Ok(v.clone());
        }
        // A `var` may change before it is read, so compile time never reads one.
        let g = &self.sema.globals[gid];
        if g.mutable || g.pending.is_none() {
            return Err(crate::comptime::EvalError::NotConstantGlobal(gid));
        }
        self.with(|m| m.fixed(gid))
    }
}

pub struct Sema<'a> {
    snode_lint: Option<&'a crate::lint::GroupUses>,
    /// `std.reflect`'s types, found the first time `type_info` is checked.
    reflect: Option<crate::typed_ast::ReflectTypes>,
    /// Whether `std.reflect` has been checked: only when the program needs it.
    reflect_checked: bool,
    program: ProgramModules,
    types: TypeTable,
    externs: Vec<ExternFnSig>,
    globals: Vec<TypedGlobal>,
    /// The memory they take together.
    global_bytes: usize,
    functions: Vec<TypedFn>,
    fn_sigs: Vec<(Vec<Ty>, Ty)>, // parallel to functions
    /// Wrappers made to hand a function to code expecting another calling convention, by
    /// (function, convention).
    conv_wrappers: HashMap<(FnId, CallConv), FnId>,
    /// The functions `through_interface` made, by the interface and which of its methods.
    given_on: HashMap<(InterfaceId, usize), FnId>,
    /// The instances of generic functions whose bodies did not check, and why.
    refused_fns: HashMap<FnId, Diagnostic>,
    /// The first error of each function's body that has one (`tell`).
    errors: Vec<Diagnostic>,
    /// Every function whose body has an error: compile time cannot run one, and says nothing of it.
    broken_fns: HashSet<FnId>,
    /// Compile time was asked to run one of those (`may_run`).
    ran_broken: std::cell::Cell<bool>,
    /// How many readings are under way whose error may be dropped for another reading's: what is
    /// wrong in a generic function's body is then only given back, and not told.
    trying: usize,
    /// How many arguments are being checked against a type they may themselves have told.
    asked_back: usize,
    /// Only the type of what is checked is asked for (`would_be`): it is in no program.
    guessing: bool,
    /// Generic functions went deeper than they may: each of them is given up, since going on in every
    /// one could ask for twice as many at each level.
    too_deep: bool,
    /// A generic type could not be laid out. It is known by then, without its fields, so that an error
    /// in a function's body ends the check: the next could be refused for a field that is there.
    half_laid_out: bool,
    /// Those handed to foreign code as they are.
    handed_out: HashSet<FnId>,
    /// Every function that is a value somewhere, and how the values are called that go to foreign code
    /// from a variable, where which function it is cannot be told: each of the first called so is
    /// handed out (`as_called`).
    fn_values: HashSet<FnId>,
    sent_out: HashSet<Vec<Option<bool>>>,
    warnings: Vec<Diagnostic>,

    mod_envs: Vec<ModuleEnv>,
    type_templates: HashMap<(ModuleId, String), TypeTemplate>,
    /// Expressions already checked, by where they are in memory, with what the check gave: the
    /// next check of one takes this and does no more. Code the checker writes out from the
    /// source (a format call as a block) holds
    /// copies of expressions it has already checked to learn their types; checked again inside
    /// what was written, each level of nesting doubled the work, gave every warning twice and
    /// made every function literal two functions (BUG 329). Entries live only while the code
    /// written from them is checked.
    prechecked: Vec<(usize, TypedExpr)>,
    /// For a choice, the function that gives a variant's name, the one that gives its text (true)
    /// and the one that finds the variant a text names: each made the first time it is wanted and
    /// called from every `name()`, failed `assert`, `text()` and `parse` after. Written out at each
    /// use they were the variants times the uses (BUGS 328, 331).
    choice_word_fns: HashMap<(UnionId, bool), FnId>,
    choice_parse_fns: HashMap<UnionId, FnId>,
    /// The comparisons and hashes written so far.
    alike: alike::Alike,
    /// Shared: a template is read at every call of its function and never changed.
    fn_templates: HashMap<(ModuleId, String), std::rc::Rc<FnTemplate>>,
    mono_types: HashMap<(ModuleId, String, Vec<Ty>), Ty>,
    mono_fns: HashMap<(ModuleId, String, Vec<Ty>), FnId>,

    /// Maps StructId/UnionId -> defining ModuleId (for UFCS lookup)
    type_origin: HashMap<Ty, ModuleId>,
    /// Reverse map from monomorphized StructId/UnionId -> its concrete type arguments (for generic inference)
    struct_mono_args: HashMap<StructId, Vec<Ty>>,
    union_mono_args: HashMap<UnionId, Vec<Ty>>,
    /// The generic type each instance is of; an alias that gives one is not it.
    made_from: HashMap<Ty, (ModuleId, String)>,
    /// The value of every module-level `let` worked out so far, for compile-time evaluation.
    constants: Worked,
    /// The results earlier builds kept.
    kept: std::sync::Arc<crate::comptime::kept::Kept>,
    /// The constants that are numbers with no type written: each takes its type where it is used, as
    /// the number itself would (`takes_its_type`).
    untyped: HashSet<GlobalId>,
    /// Functions whose bodies are checked, which compile-time code may run.
    bodies_done: HashSet<FnId>,
    /// Calls of a function whose body was not done yet, its own among them, for `refuse_endless`.
    own_calls: Vec<(FnId, ModuleId, Span)>,
    /// Optional default expressions for struct fields: (StructId, field_name) -> TypedExpr
    struct_defaults: HashMap<(StructId, String), TypedExpr>,
    /// Some record has a bit field: checked functions are rewritten without bit field reads.
    has_bit_fields: bool,
    /// The tests checked, in the order they are written.
    test_fns: Vec<TestDecl>,
    /// Canonical interned tuple structs: elem_tys -> StructId
    tuple_structs: HashMap<Vec<Ty>, StructId>,
    /// Active enclosing loop labels for `break 'lbl` / `continue 'lbl`
    loop_labels: Vec<Option<String>>,
    /// Whether the statement being checked sits inside a loop of the current function.
    /// `check_expr` has no `in_loop` parameter; expressions that hold statements read this.
    in_loop: bool,
    /// Whether the statement being checked is a `defer` or inside one.
    in_defer: bool,
    /// Checking what `$` marks.
    in_fixed: bool,
    /// The function whose body is being checked, by the name it was declared with.
    checking: Option<String>,
    /// In the body of a generic function: the methods its bounds ask of the types it is made for, by type
    /// and name, as its caller found them. They may stand below it, or be known to the caller alone.
    promised: Vec<(Ty, String, FnId)>,
    /// Set by `check_branch` for the `if`, `match` or block it hands to `check_expr`, which takes
    /// it: that one may leave on every way through it.
    is_branch: bool,
    /// Whether the statement being checked is a test's own, where a `try` whose error reaches the
    /// test fails it.
    in_test: bool,
    /// In a bench, where its loop over the rounds stands to the statement being checked.
    bench: Option<bench::Bench>,
    /// Set while what a bench's own loop goes over is checked: `testing.rounds()` may be it.
    rounds_may_stand: bool,
    /// The variables of the loops around the statement being checked, outermost first, each with
    /// the scope that declares it: a test's failure shows them.
    loop_vars: Vec<(String, usize)>,
    /// What the checker knows of `?T` variables here: each fact names a variable (by name and
    /// the scope that declares it) and how many levels of `?` it is known to hold a value
    /// through. The last fact for a variable counts; a block drops the facts it added; an
    /// assignment sets every fact for its variable to 0.
    narrowed: Vec<Narrow>,
    /// Variables of this function whose address has been taken, each by its name and the scope that
    /// declares it: never narrowed, as a write through the address could make one null.
    addr_taken: HashSet<(String, usize)>,
    /// For the `defer` being checked: what the rest of its block assigns or takes the address of.
    written_later: HashSet<String>,
    /// Set while an assignment's target is checked, which is the variable and not its value.
    no_narrowing: bool,
    /// What the last block checked knew at its end of the variables declared outside it: how
    /// many levels each is known to hold a value through. Read by `if` to join its branches.
    block_exit: Option<HashMap<(String, usize), usize>>,
    /// The generic functions and types whose bodies are being checked, each inside the one before: its types, and
    /// where it was asked for.
    asked: Vec<(String, Vec<Ty>, Diagnostic)>,
    /// The module of the generic function whose body is being checked, and how many of its names that sees.
    limited: Option<(ModuleId, usize)>,
    /// Parallel to `loop_labels`: whether some `break` targets that loop.
    loop_broken: Vec<bool>,
    /// `loop { }` statements no `break` leaves, keyed by (module, span start, span end), and calls
    /// of `testing.skip`: what never goes on to the next statement.
    endless_loops: HashSet<(ModuleId, usize, usize)>,
    /// `match` statements whose unguarded arms cover every value, keyed the same way.
    exhaustive_matches: HashSet<(ModuleId, usize, usize)>,
    /// Records and unions whose fields are being resolved. One may name itself only through
    /// a pointer, slice or function: held by value it would have no end.
    laying_out: Vec<(Ty, String)>,
    /// Records, choices and interfaces that are named and not laid out yet: those just above, and
    /// what the module being checked declares further down. Their size and fields are not known.
    unfinished: HashSet<Ty>,
    /// Generic types being instantiated, to stop one defined in terms of itself.
    instantiating: HashSet<(ModuleId, String, Vec<Ty>)>,
    /// Temporaries made for asserts' operands, numbered so each name is new (`$a0`, `$a1`, ...).
    assert_temps: usize,
}

impl<'lint> Sema<'lint> {
    pub fn analyze(program: ProgramModules) -> Result<TypedProgram, Errors> {
        Self::analyze_full(program, true, false, None)
    }

    pub fn analyze_with_options(
        program: ProgramModules,
        require_main: bool,
    ) -> Result<TypedProgram, Errors> {
        Self::analyze_full(program, require_main, false, None)
    }

    pub fn analyze_tests(program: ProgramModules) -> Result<TypedProgram, Errors> {
        Self::analyze_full(program, false, true, None)
    }

    /// Check the program as `strata lint` and the language server do, giving its warnings.
    pub(crate) fn analyze_lints(program: ProgramModules, uses: &'lint crate::lint::GroupUses) -> Result<(Vec<Diagnostic>, TypeTable), Errors> {
        Self::analyze_full(program, false, true, Some(uses)).map(|p| (p.warnings, p.types))
    }

    fn analyze_full(
        program: ProgramModules,
        require_main: bool,
        test_mode: bool,
        snode_lint: Option<&'lint crate::lint::GroupUses>,
    ) -> Result<TypedProgram, Errors> {
        let kept = std::sync::Arc::new(crate::comptime::kept::Kept::of(&program));
        let num_mods = program.modules.len();
        let mut mod_envs = Vec::with_capacity(num_mods);
        for m in &program.modules {
            let mut all_names = HashMap::default();
            for item in &m.ast.items {
                match &item.kind {
                    ItemKind::TypeDef { name, .. }
                    | ItemKind::FnDef { name, .. }
                    | ItemKind::ExternFn { name, .. }
                    | ItemKind::ExternVar { name, .. }
                    | ItemKind::Global { name, .. } => {
                        all_names.entry(name.clone()).or_insert(item.span.line());
                    }
                    ItemKind::Use { .. } | ItemKind::TestDef { .. } | ItemKind::Assert { .. } => {}
                }
            }
            mod_envs.push(ModuleEnv {
                file_name: m.path.display().to_string(),
                name: m.name.clone(),
                imports: m.imports.clone(),
                symbols: Symbols::default(),
                up_exports: HashMap::default(),
                all_declared_names: all_names,
                forward_types: HashMap::default(),
                embeds: m.embeds.clone(),
            });
        }

        let mut sema = Self {
            snode_lint,
            reflect: None,
            reflect_checked: false,
            program,
            types: TypeTable { distincts: vec!["str".to_string()], ..TypeTable::default() },
            externs: Vec::new(),
            globals: Vec::new(),
            global_bytes: 0,
            functions: Vec::new(),
            fn_sigs: Vec::new(),
            conv_wrappers: HashMap::default(),
            given_on: HashMap::default(),
            refused_fns: HashMap::default(),
            errors: Vec::new(),
            broken_fns: HashSet::default(),
            ran_broken: Default::default(),
            trying: 0,
            asked_back: 0,
            guessing: false,
            too_deep: false,
            half_laid_out: false,
            handed_out: HashSet::default(),
            fn_values: HashSet::default(),
            sent_out: HashSet::default(),
            warnings: Vec::new(),
            mod_envs,
            type_templates: HashMap::default(),
            prechecked: Vec::new(),
            choice_word_fns: HashMap::default(),
            choice_parse_fns: HashMap::default(),
            alike: Default::default(),
            fn_templates: HashMap::default(),
            mono_types: HashMap::default(),
            mono_fns: HashMap::default(),
            type_origin: HashMap::default(),
            struct_mono_args: HashMap::default(),
            union_mono_args: HashMap::default(),
            made_from: HashMap::default(),
            constants: Worked::default(),
            kept,
            untyped: HashSet::default(),
            bodies_done: HashSet::default(),
            own_calls: Vec::new(),
            struct_defaults: HashMap::default(),
            has_bit_fields: false,
            test_fns: Vec::new(),
            tuple_structs: HashMap::default(),
            loop_labels: Vec::new(),
            in_loop: false,
            in_defer: false,
            in_fixed: false,
            checking: None,
            promised: Vec::new(),
            is_branch: false,
            in_test: false,
            bench: None,
            rounds_may_stand: false,
            loop_vars: Vec::new(),
            narrowed: Vec::new(),
            addr_taken: HashSet::default(),
            written_later: HashSet::default(),
            no_narrowing: false,
            block_exit: None,
            asked: Vec::new(),
            limited: None,
            loop_broken: Vec::new(),
            endless_loops: HashSet::default(),
            exhaustive_matches: HashSet::default(),
            laying_out: Vec::new(),
            unfinished: HashSet::default(),
            instantiating: HashSet::default(),
            assert_temps: 0,
        };

        for mod_id in 0..num_mods {
            // `std.reflect` is checked when first needed, unless a module imports it by name or
            // it is the file being built; and not twice, where a module before it needed it.
            if Some(mod_id) == sema.program.reflect && (sema.reflect_checked || !sema.reflect_named()) {
                continue;
            }
            // Marked first: it uses `type_info` itself.
            sema.reflect_checked |= Some(mod_id) == sema.program.reflect;
            // What is wrong outside a function's body ends the check: the rest would be guesses.
            if let Err(why) = sema.check_module(mod_id) {
                sema.tell(why);
                break;
            }
        }
        sema.refuse_endless();
        sema.look_up_unused();
        if let Some(errors) = sema.told() {
            return Err(errors);
        }

        // Find entry `main` in entry module (or synthesize test-runner `main` in test mode)
        let entry_mod = sema.program.entry_id;
        let entry_fn = if test_mode && snode_lint.is_some() {
            // The linter reads the code; it needs no program, and loads no `std.testrun`.
            None
        } else if test_mode {
            Some(sema.synthesize_test_main()?)
        } else {
            match sema.mod_envs[entry_mod].symbols.get("main") {
                Some(Symbol::Fn(id)) => Some(*id),
                _ if !require_main => None,
                other => {
                    let why = match other {
                        None => "entry module must define a 'main' function",
                        Some(Symbol::GenericFn { .. }) => "the program starts in `fn main()`, and this `main` has type parameters, which nothing would give it",
                        Some(_) => "the program starts in `fn main()`, and `main` is something else here",
                    };
                    return Err(Diagnostic::new(
                        Span::default(),
                        &sema.mod_envs[entry_mod].file_name,
                        why,
                    )
                    .into());
                }
            }
        };

        let mut dll_exports = Vec::new();
        for (name, sym) in &sema.mod_envs[entry_mod].up_exports {
            if let Symbol::Fn(fid) = sym {
                dll_exports.push((name.clone(), *fid));
            }
        }
        dll_exports.sort_by(|a, b| a.0.cmp(&b.0));

        let files = sema.file_names();
        let mut struct_modules = vec![String::new(); sema.types.structs.len()];
        for (ty, &m) in &sema.type_origin {
            if let Ty::Struct(id) = ty
                && let Some(slot) = struct_modules.get_mut(*id)
            {
                *slot = sema.mod_envs[m].name.clone();
            }
        }
        sema.types.struct_modules = struct_modules;
        if let Some(lint) = sema.snode_lint {
            *lint.homes.borrow_mut() = std::mem::take(&mut sema.type_origin);
        }

        // Only the checker sees bit field reads: from here on each is shifts of its unit.
        if sema.has_bit_fields {
            for f in &mut sema.functions {
                f.lower_bit_fields();
            }
        }
        // Only the checker sees distinct types and rows: from here on each distinct type is its base
        // and each `^T` a `*T`, except in what `type_info` describes, which keeps them.
        {
            let kept = |tys: &mut dyn Iterator<Item = &Ty>| {
                let tys: Vec<&Ty> = tys.collect();
                tys.iter().any(|t| t.has_checked_only()).then(|| tys.into_iter().cloned().collect::<Vec<Ty>>())
            };
            sema.types.declared_fields = sema.types.structs.iter().enumerate().filter_map(|(i, s)| Some((i, kept(&mut s.fields.iter().map(|f| &f.ty))?))).collect();
            sema.types.declared_payloads = (sema.types.unions.iter().enumerate())
                .flat_map(|(i, u)| u.variants.iter().enumerate().map(move |(k, v)| ((i, k), v)))
                .filter_map(|(at, v)| Some((at, kept(&mut v.payload_tys.iter())?)))
                .collect();
            for f in &mut sema.functions {
                f.erase_distinct();
            }
            for g in &mut sema.globals {
                g.ty = g.ty.erased();
            }
            for e in &mut sema.externs {
                for t in &mut e.params {
                    *t = t.erased();
                }
                e.ret = e.ret.erased();
            }
            for i in &mut sema.types.interfaces {
                for m in &mut i.methods {
                    for t in &mut m.params {
                        *t = t.erased();
                    }
                    m.ret = m.ret.erased();
                }
            }
            for st in &mut sema.types.structs {
                for field in &mut st.fields {
                    field.ty = field.ty.erased();
                }
            }
            for u in &mut sema.types.unions {
                for v in &mut u.variants {
                    for t in &mut v.payload_tys {
                        *t = t.erased();
                    }
                }
            }
        }
        // What the functions had done to them already.
        let mut defaults = if sema.reflect.is_some() { std::mem::take(&mut sema.struct_defaults) } else { Default::default() };
        for e in defaults.values_mut() {
            e.made_ready();
        }
        let sent = |id: &&FnId| sema.sent_out.contains(&as_called(&sema.fn_sigs[**id].0, &sema.fn_sigs[**id].1));
        sema.handed_out.extend(sema.fn_values.iter().filter(sent));
        let of_trace = |name: &str| {
            match sema.mod_envs[sema.program.trace?].symbols.get(name) {
                Some(Symbol::Fn(id)) => Some(*id),
                _ => None,
            }
        };
        let load = sema.program.loads.and_then(|m| match sema.mod_envs[m].symbols.get("load") {
            Some(Symbol::Fn(id)) => Some(*id),
            _ => None,
        });
        let (trace_stop, trace_stop_from) = (of_trace("stop"), of_trace("stop_from"));
        let trace_tell = of_trace("tell");
        let reports = of_trace("crashed")
            .zip(of_trace("panicked"))
            .zip(of_trace("show"))
            .map(|((crashed, panicked), show)| crate::typed_ast::Reports { crashed, panicked, show });
        let test_error = sema.test_error();
        let mut program = TypedProgram {
            types: sema.types,
            externs: sema.externs,
            globals: sema.globals,
            functions: sema.functions,
            entry_fn,
            dll_exports,
            handed_out: sema.handed_out,
            warnings: sema.warnings,
            files,
            module_files: sema.mod_envs.iter().map(|m| m.file_name.clone()).collect(),
            tests: sema.test_fns,
            trace_stop,
            trace_stop_from,
            trace_tell,
            reports,
            load,
            dlls: std::mem::take(&mut sema.program.dlls),
            module_names: sema.mod_envs.iter().map(|m| m.name.clone()).collect(),
            test_error,
            defaults,
            reflect: sema.reflect,
            debug_build: sema.program.debug_build,
            worked: sema.constants.into_inner(),
            kept: sema.kept,
        };
        if !sema.program.used_only {
            // Those of a shipped module are worked out where that module is what is checked, or by the build that
            // uses them.
            let entry = sema.program.entry_id;
            let tested = sema.program.modules[entry].tests_of;
            let shipped = |(i, m): &(usize, &crate::module::LoadedModule)| {
                *i != entry && Some(*i) != tested && m.tests_of.is_none() && (m.name.starts_with("std.") || m.name.starts_with("kit."))
            };
            let left: HashSet<String> = if sema.program.every_value {
                HashSet::default()
            } else {
                sema.program.modules.iter().enumerate().filter(shipped).map(|(_, m)| m.path.display().to_string()).collect()
            };
            crate::comptime::fixed::all(&mut program, &left)?;
        }
        // No pointer, view or collection leaves the function owning what it points into.
        crate::escape::check(&program)?;
        Ok(program)
    }

    /// Whether a module imports `std.reflect` by name, or it is the file being built: then it is
    /// checked in its turn, as any module is.
    fn reflect_named(&self) -> bool {
        let Some(r) = self.program.reflect else { return false };
        r == self.program.entry_id
            || self.program.modules.iter().any(|m| m.tests_of == Some(r) || m.imports.values().any(|&i| i == r) || m.imported_symbols.values().any(|s| s.0 == r))
    }

    /// `std.reflect`, checked now if it is not yet, and visible to `mod_id` as `$reflect`; an
    /// error at `span` when the standard library has none. `why` says what needs it.
    fn need_reflect(&mut self, mod_id: ModuleId, span: Span, why: &str) -> Result<ModuleId, Diagnostic> {
        let Some(r) = self.program.reflect else {
            return Err(self.err(mod_id, span, format!("{why} `std.reflect`: it needs the standard library, and none with it was found")));
        };
        if !self.reflect_checked {
            self.reflect_checked = true;
            // From the middle of another module's function: none of its state is this one's.
            let narrowed = std::mem::take(&mut self.narrowed);
            let addr_taken = std::mem::take(&mut self.addr_taken);
            let checked = self.with_fresh_fn_context(|s| s.check_module(r));
            self.narrowed = narrowed;
            self.addr_taken = addr_taken;
            checked?;
        }
        self.mod_envs[mod_id].imports.entry(crate::module::REFLECT_ALIAS.to_string()).or_insert(r);
        Ok(r)
    }

    /// Why values of `ty` cannot be compared, if they cannot: it holds an overlay or an interface,
    /// whose bytes do not say what they mean. A pointer is compared by its address, so what it
    /// points at does not matter.
    fn incomparable(&self, ty: &Ty, seen: &mut HashSet<Ty>) -> Option<String> {
        match ty {
            Ty::Distinct(_, base) => self.incomparable(ty.run_of().unwrap_or(base), seen),
            // A slice is a view, and whether its place or its contents is meant it does not say.
            Ty::Slice(item) => {
                let shown = self.types.display_ty(ty);
                Some(match item.base() {
                    Ty::U8 => format!("{shown} is a view of bytes; `as str` takes them as one text, which is compared by its contents"),
                    _ => format!("{shown} is a view of a row; a `distinct` type made from it is one value, compared by its contents"),
                })
            }
            Ty::Interface(_) => Some(format!("{} is an interface", self.types.display_ty(ty))),
            Ty::Struct(id) => {
                let s = &self.types.structs[*id];
                if s.overlay {
                    return Some(format!("{} is an overlay", s.name));
                }
                if !seen.insert(ty.clone()) {
                    return None;
                }
                s.fields.iter().find_map(|f| self.incomparable(&f.ty, seen))
            }
            Ty::Optional(_) if ty.is_optional_pointer() => None,
            Ty::Array { elem, .. } | Ty::Optional(elem) => self.incomparable(elem, seen),
            Ty::Union(id) => {
                if !seen.insert(ty.clone()) {
                    return None;
                }
                let tys: Vec<Ty> = self.types.unions[*id].variants.iter().flat_map(|v| v.payload_tys.clone()).collect();
                tys.iter().find_map(|t| self.incomparable(t, seen))
            }
            Ty::ErrorUnion { ok, err } => self.incomparable(ok, seen).or_else(|| self.incomparable(err, seen)),
            _ => None,
        }
    }

    /// `a == b` (or `!=`) on a record, tuple, array or choice. One that is a few numbers is compared
    /// where it stands, number by number (`alike::compared_in_place`). Any other is a call of the
    /// comparison written for its shape (`alike`).
    ///
    /// The operands are compared through their addresses, so a left one that working out the right
    /// one may change is copied first: each is read when its turn comes (BUG 378).
    fn equality_call(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        op: BinaryOp,
        checked: (TypedExpr, TypedExpr),
        ty: &Ty,
    ) -> Result<TypedExpr, Diagnostic> {
        let symbol = binary_op_symbol(op);
        if let Some(why) = self.incomparable(ty, &mut HashSet::default()) {
            return Err(self.err(mod_id, span, format!("operator '{symbol}' cannot compare values of type {}: {why}", self.types.display_ty(ty))));
        }
        let (mut checked_left, checked_right) = checked;
        let mut before = Vec::new();
        if checked_left.is_place() && !checked_right.only_reads() {
            let copy = self.equality_temp();
            before.push(TypedStmt::Let { name: copy.clone(), ty: ty.clone(), init: checked_left, fixed: false });
            checked_left = TypedExpr { ty: ty.clone(), kind: TypedExprKind::Local(copy), at: NOWHERE };
        }
        let block = |stmts: Vec<TypedStmt>, value: TypedExpr| {
            let positions = vec![span; stmts.len()];
            TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Block { body: Box::new(TypedBlock { stmts, positions }), value: Box::new(value) }, at: NOWHERE }
        };
        if let Some(numbers) = alike::compared_in_place(&self.types, ty) {
            let to = Ty::Ptr(Box::new(ty.clone()));
            let mut sides = Vec::new();
            for side in [checked_left, checked_right] {
                let name = self.equality_temp();
                let init = TypedExpr { ty: to.clone(), kind: TypedExprKind::AddrOf(Box::new(side)), at: NOWHERE };
                before.push(TypedStmt::Let { name: name.clone(), ty: to.clone(), init, fixed: false });
                sides.push(TypedExpr { ty: to.clone(), kind: TypedExprKind::Local(name), at: NOWHERE });
            }
            let number = |side: usize, (offset, as_ty): &(usize, Ty)| {
                let kind = TypedExprKind::Field { base: Box::new(sides[side].clone()), offset: *offset, is_ptr_auto_deref: true };
                Box::new(TypedExpr { ty: as_ty.clone(), kind, at: NOWHERE })
            };
            let test = |op: BinaryOp, left: Box<TypedExpr>, right: Box<TypedExpr>| TypedExpr {
                ty: Ty::Bool,
                kind: TypedExprKind::Binary { op, wrapping: false, line: span.line(), left, right },
                at: NOWHERE,
            };
            let same = numbers
                .iter()
                .map(|n| test(BinaryOp::Eq, number(0, n), number(1, n)))
                .reduce(|a, b| test(BinaryOp::And, Box::new(a), Box::new(b)))
                .unwrap_or(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Bool(true), at: NOWHERE });
            let value = match op {
                BinaryOp::Ne => TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(same) }, at: NOWHERE },
                _ => same,
            };
            return Ok(block(before, value));
        }
        let from = self.need_reflect(mod_id, span, &format!("operator '{symbol}' compares {} with", self.types.display_ty(ty)))?;
        let same = self.alike(alike::What::Same, ty, from);
        let args = [checked_left, checked_right].map(|side| {
            let there = TypedExpr { ty: Ty::Ptr(Box::new(ty.clone())), kind: TypedExprKind::AddrOf(Box::new(side)), at: NOWHERE };
            let bytes = Ty::Ptr(Box::new(Ty::U8));
            TypedExpr { ty: bytes.clone(), kind: TypedExprKind::Cast { expr: Box::new(there), target_ty: bytes }, at: NOWHERE }
        });
        let same = TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Call { fn_id: same, args: args.into() }, at: NOWHERE };
        let value = match op {
            BinaryOp::Ne => TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(same) }, at: NOWHERE },
            _ => same,
        };
        Ok(if before.is_empty() { value } else { block(before, value) })
    }

    /// `==` (or `!=`) on two texts, or two runs of bytes taken as one value: the same length and the
    /// same bytes. Beside a literal of `WORDS_WRITTEN_OUT` words or fewer the length and the words
    /// are compared where the `==` stands; any other is `std.reflect`'s `same_text`, whose loop is
    /// the one that compares bytes.
    fn same_bytes(&mut self, mod_id: ModuleId, span: Span, op: BinaryOp, left: TypedExpr, right: TypedExpr) -> Result<TypedExpr, Diagnostic> {
        let test = |op: BinaryOp, left: TypedExpr, right: TypedExpr| TypedExpr {
            ty: Ty::Bool,
            kind: TypedExprKind::Binary { op, wrapping: false, line: span.line(), left: Box::new(left), right: Box::new(right) },
            at: NOWHERE,
        };
        let negated = |same: TypedExpr| match op {
            BinaryOp::Ne => TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(same) }, at: NOWHERE },
            _ => same,
        };
        let literal = |e: &TypedExpr| match &e.kind {
            TypedExprKind::Str(text) if text.chars().count() <= WORDS_WRITTEN_OUT * 8 => Some(text.chars().map(|c| c as u8).collect::<Vec<u8>>()),
            _ => None,
        };
        let (text, bytes) = match (literal(&right), literal(&left)) {
            (Some(bytes), _) => (left, bytes),
            (None, Some(bytes)) => (right, bytes),
            (None, None) => {
                let r = self.need_reflect(mod_id, span, &format!("operator '{}' compares {} through", binary_op_symbol(op), self.types.display_ty(&left.ty)))?;
                let Some(Symbol::Fn(callee)) = self.mod_envs[r].symbols.get("same_text") else {
                    return Err(self.err(mod_id, span, "`==` on text calls `reflect.same_text`, which the standard library found does not declare"));
                };
                let kind = TypedExprKind::Call { fn_id: *callee, args: vec![left, right] };
                return Ok(negated(TypedExpr { ty: Ty::Bool, kind, at: NOWHERE }));
            }
        };
        let ty = text.ty.clone();
        let name = self.equality_temp();
        let held = || Box::new(TypedExpr { ty: ty.clone(), kind: TypedExprKind::Local(name.clone()), at: NOWHERE });
        let number = |n: i64, ty: Ty| TypedExpr { ty, kind: TypedExprKind::Int(n), at: NOWHERE };
        let mut same = test(BinaryOp::Eq, TypedExpr { ty: Ty::I64, kind: TypedExprKind::SliceLen(held()), at: NOWHERE }, number(bytes.len() as i64, Ty::I64));
        for (at, width) in words_over(bytes.len()) {
            let word = [Ty::U8, Ty::U16, Ty::U32, Ty::U64][width.trailing_zeros() as usize].clone();
            let row = TypedExpr { ty: Ty::Row(Box::new(Ty::U8)), kind: TypedExprKind::SlicePtr(held()), at: NOWHERE };
            let there = TypedExpr { ty: word.clone(), kind: TypedExprKind::Field { base: Box::new(row), offset: at, is_ptr_auto_deref: true }, at: NOWHERE };
            let value = bytes[at..at + width].iter().rev().fold(0u64, |n, b| n << 8 | *b as u64);
            same = test(BinaryOp::And, same, test(BinaryOp::Eq, there, number(value as i64, word)));
        }
        let body = TypedBlock { stmts: vec![TypedStmt::Let { name: name.clone(), ty: ty.clone(), init: text, fixed: false }], positions: vec![span] };
        Ok(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Block { body: Box::new(body), value: Box::new(negated(same)) }, at: NOWHERE })
    }

    /// A name no program can write, for a value `==` keeps while it compares.
    fn equality_temp(&mut self) -> String {
        self.assert_temps += 1;
        format!("$e{}", self.assert_temps - 1)
    }

    /// The types `type_info` describes a type with, from `std.reflect`, which the loader loads for
    /// a module that calls `type_info` and knows by its place in `std`.
    fn reflect_types(&mut self, mod_id: ModuleId, span: Span) -> Result<crate::typed_ast::ReflectTypes, Diagnostic> {
        if let Some(found) = self.reflect {
            return Ok(found);
        }
        let missing = || "`type_info` gives a `*reflect.TypeInfo`, made of `std.reflect`'s types, which the standard library found does not declare".to_string();
        let r = self.need_reflect(mod_id, span, "`type_info` describes types with")?;
        let record = |name: &str| match self.mod_envs[r].symbols.get(name) {
            Some(Symbol::Type(Ty::Struct(id))) => Some(*id),
            _ => None,
        };
        let choice = |name: &str| match self.mod_envs[r].symbols.get(name) {
            Some(Symbol::Type(Ty::Union(id))) => Some(*id),
            _ => None,
        };
        let (Some(type_info), Some(field), Some(variant), Some(kind)) =
            (record("TypeInfo"), record("Field"), record("Variant"), choice("Kind"))
        else {
            return Err(self.err(mod_id, span, missing()));
        };
        let found = crate::typed_ast::ReflectTypes { type_info, field, variant, kind };
        self.reflect = Some(found);
        Ok(found)
    }

    fn err(&self, mod_id: ModuleId, span: Span, msg: impl Into<String>) -> Diagnostic {
        Diagnostic::new(span, &self.mod_envs[mod_id].file_name, msg)
    }

    /// What helps with a value of type `found` where one of type `expected` belongs.
    fn types_note(&self, expected: &Ty, found: &Ty) -> String {
        match conv_note(expected, found) {
            "" => self.how_to_give(expected, found).unwrap_or_else(|| self.two_of_one_name(expected, found)),
            note => note.to_string(),
        }
    }

    /// How a value of type `found` is made the `expected` it nearly is.
    fn how_to_give(&self, expected: &Ty, found: &Ty) -> Option<String> {
        let own = |t: &Ty| matches!(t, Ty::Distinct(..));
        let note = match (expected, found) {
            (Ty::ErrorUnion { ok, .. }, f) if **ok == *f => "; `ok(...)` makes it one".to_string(),
            (Ty::ErrorUnion { err, .. }, f) if **err == *f => "; `err(...)` makes it one".to_string(),
            (e, Ty::ErrorUnion { ok, .. }) if **ok == *e => MAY_FAIL.to_string(),
            (e, Ty::Optional(inner)) if **inner == *e => MAY_BE_NULL.to_string(),
            (Ty::Ptr(to), f) if **to == *f => "; `&` before a variable is a pointer to it".to_string(),
            (Ty::Interface(_), Ty::Struct(_) | Ty::Union(_) | Ty::Interface(_)) => "; an interface is made of an address: `&` before a variable is one".to_string(),
            (e, Ty::Ptr(to)) if **to == *e => "; what a pointer `p` leads to is `p.*`".to_string(),
            (Ty::Slice(e), Ty::Array { elem, .. }) if e == elem => "; a slice of all of an array is `a[..]`".to_string(),
            (e, f) if e.is_int() && f.is_float() && !own(e) && !own(f) => format!("; `as {}` drops what is after the point", self.types.display_ty(e)),
            (e, f) if e.is_numeric() && f.is_numeric() && !(own(e) && own(f)) => format!("; `as {}` converts it", self.types.display_ty(e)),
            _ => return None,
        };
        Some(note)
    }

    /// What to do with a value of type `ty` before anything is asked of what it may hold.
    fn how_to_open(ty: &Ty) -> &'static str {
        match ty {
            Ty::ErrorUnion { .. } => MAY_FAIL,
            Ty::Optional(_) => MAY_BE_NULL,
            _ => "",
        }
    }

    /// Where `ty` is a type of its own made from a record that has the field `name`: how it is read.
    fn field_of_what_it_is_made_from(&self, ty: &Ty, name: &str) -> Option<String> {
        let (own, of) = match ty {
            Ty::Ptr(to) => (&**to, Ty::Ptr(Box::new(to.base().clone()))),
            _ => (ty, ty.base().clone()),
        };
        let (Ty::Distinct(..), Ty::Struct(id)) = (own, own.base()) else { return None };
        self.types.structs[*id].fields.iter().find(|f| f.name == name)?;
        Some(format!("; it is a type of its own, made from a record: the fields are read from that, `(x as {}).{name}`", self.types.display_ty(&of)))
    }

    fn a_type_no_value(name: &str) -> String {
        format!("`{name}` is a type, not a value; a variable of it is written `let x: {name} = ...`, with its types in brackets if it takes any")
    }

    /// The error for a condition that is no `bool`.
    fn no_condition(&self, mod_id: ModuleId, span: Span, what: &str, ty: &Ty) -> Diagnostic {
        let note = match ty {
            Ty::Optional(_) => "; `x != null` says whether it holds something",
            t if t.is_ptr() => "; a pointer is never null",
            t if t.is_numeric() => "; compare it, as in `x != 0`",
            t => Self::how_to_open(t),
        };
        self.err(mod_id, span, format!("{what} must be bool, found {}{note}", self.types.display_ty(ty)))
    }

    /// Two types read alike when they hold types of one name from two modules: which these are.
    fn two_of_one_name(&self, a: &Ty, b: &Ty) -> String {
        if a == b || self.types.display_ty(a) != self.types.display_ty(b) {
            return String::new();
        }
        let (mut of_a, mut of_b) = (Vec::new(), Vec::new());
        self.named_in(a, &mut of_a);
        self.named_in(b, &mut of_b);
        let differ = of_a.iter().zip(&of_b).find_map(|(x, y)| {
            let [from_x, from_y] = [x, y].map(|t| self.type_origin.get(*t));
            (from_x != from_y).then(|| Some((self.type_base_name(x)?, *from_x?, *from_y?))).flatten()
        });
        differ.map_or(String::new(), |(name, x, y)| {
            format!("; the first `{name}` is of module `{}`, the other of module `{}`", self.mod_envs[x].name, self.mod_envs[y].name)
        })
    }

    /// The types with a name `ty` is made of, in the order they are read.
    fn named_in<'a>(&'a self, ty: &'a Ty, out: &mut Vec<&'a Ty>) {
        match ty {
            Ty::Ptr(t) | Ty::Row(t) | Ty::Optional(t) | Ty::Slice(t) | Ty::Array { elem: t, .. } => self.named_in(t, out),
            Ty::ErrorUnion { ok, err } => [ok, err].into_iter().for_each(|t| self.named_in(t, out)),
            Ty::Fn { params, ret, .. } => params.iter().chain([&**ret]).for_each(|t| self.named_in(t, out)),
            Ty::Struct(_) | Ty::Union(_) | Ty::Interface(_) | Ty::Distinct(..) => {
                out.push(ty);
                let given = match ty {
                    Ty::Struct(id) => self.struct_mono_args.get(id),
                    Ty::Union(id) => self.union_mono_args.get(id),
                    _ => None,
                };
                given.into_iter().flatten().for_each(|t| self.named_in(t, out));
                if let Ty::Struct(id) = ty
                    && !self.type_origin.contains_key(ty)
                {
                    self.types.structs[*id].fields.iter().for_each(|f| self.named_in(&f.ty, out));
                }
            }
            _ => {}
        }
    }

    /// A shift moves the bits of `shifted` by an amount from 0 to one less than its width.
    /// An amount the compiler can see outside that is refused; others are left to the
    /// `--debug` check.
    fn check_shift_amount(&self, mod_id: ModuleId, shifted: &Ty, amount: &TypedExpr, span: Span) -> Result<(), Diagnostic> {
        let Some(n) = self.const_int_in_type(amount) else {
            return Ok(());
        };
        let width = self.types.size_of(shifted) as i128 * 8;
        if n < 0 || n >= width {
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "shift amount {n} is out of range for `{}`, which takes 0 to {}; `bits.shl` and `bits.shr` from std.bits shift every bit out",
                    self.types.display_ty(shifted),
                    width - 1
                ),
            ));
        }
        Ok(())
    }

    /// The lowest and highest value an integer type can hold.
    fn int_limits(ty: &Ty) -> Option<(i128, i128)> {
        Some(match ty.base() {
            Ty::I8 => (i8::MIN as i128, i8::MAX as i128),
            Ty::I16 => (i16::MIN as i128, i16::MAX as i128),
            Ty::I32 => (i32::MIN as i128, i32::MAX as i128),
            Ty::I64 => (i64::MIN as i128, i64::MAX as i128),
            Ty::U8 => (0, u8::MAX as i128),
            Ty::U16 => (0, u16::MAX as i128),
            Ty::U32 => (0, u32::MAX as i128),
            Ty::U64 => (0, u64::MAX as i128),
            _ => return None,
        })
    }

    /// Give an integer literal its type: the integer type its surroundings ask for, or
    /// `i64` when they ask for none. `value` is the number as written, sign included. A
    /// value the type cannot hold is an error; it is never cut down to fit.
    fn typed_int_literal(
        &self,
        mod_id: ModuleId,
        span: Span,
        value: i128,
        expected: Option<&Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let ty = match expected {
            Some(t) if t.is_int() => t.clone(),
            _ => Ty::I64,
        };
        let (min, max) = Self::int_limits(&ty).expect("an integer type");
        if value < min || value > max {
            let name = self.types.display_ty(&ty);
            let mut msg = format!("integer literal {value} does not fit in `{name}`, which holds {min} to {max}");
            // A value written to set particular bits of a signed type fits the unsigned
            // type of the same size. Say how to ask for that.
            if min < 0 && ty != Ty::I64 && value > max && value <= 2 * max + 1 {
                msg.push_str(&format!("; to keep the same bits, write `{value} as {name}`"));
            }
            return Err(self.err(mod_id, span, msg));
        }
        Ok(TypedExpr {
            ty,
            kind: TypedExprKind::Int(value as i64),
            at: NOWHERE,
        })
    }

    /// An integer in a `match` pattern has to be a value the matched type can hold, or the
    /// arm could never be taken.
    fn check_pattern_value(&self, mod_id: ModuleId, span: Span, v: i128, ty: &Ty) -> Result<i64, Diagnostic> {
        let (min, max) = Self::int_limits(ty).expect("an integer type");
        if v < min || v > max {
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "pattern {v} can never match a `{}`, which holds {min} to {max}",
                    self.types.display_ty(ty)
                ),
            ));
        }
        Ok(v as i64)
    }

    /// The module whose items `mod_id` sees as its own: the file's module for the module of its
    /// tests (REFERENCE.md §11), and every other module itself.
    fn home(&self, mod_id: ModuleId) -> ModuleId {
        self.program.modules[mod_id].tests_of.unwrap_or(mod_id)
    }

    /// Whether code in `a` sees `b`'s items as its own, private ones too.
    fn same_home(&self, a: ModuleId, b: ModuleId) -> bool {
        self.home(a) == self.home(b)
    }

    /// Whether a variable never read is reported in `mod_id`: in the file the build starts
    /// from and in the rest of the program's own code, and not in a library's (BUG 330).
    fn warns_in(&self, mod_id: ModuleId) -> bool {
        self.same_home(mod_id, self.program.entry_id) || self.program.modules[self.home(mod_id)].own
    }

    fn check_module(&mut self, mod_id: ModuleId) -> Result<(), Diagnostic> {
        // 0. The module of a file's tests starts with every name the file declares or imports.
        if let Some(file) = self.program.modules[mod_id].tests_of {
            let (file_env, env) = if file < mod_id {
                let (before, after) = self.mod_envs.split_at_mut(mod_id);
                (&before[file], &mut after[0])
            } else {
                let (before, after) = self.mod_envs.split_at_mut(file);
                (&after[0], &mut before[mod_id])
            };
            env.symbols.extend_from(&file_env.symbols);
        }
        // 1. Process direct symbol imports (`use mod.Sym`) and re-lifts (`up use ...`).
        //    One name may arrive along several paths only if every path leads to the same symbol.
        let imported_syms = self.program.modules[mod_id].imported_symbols.clone();
        for (local_name, (target_mod, orig_name, span)) in imported_syms {
            let sym = self.lookup_up_export(mod_id, target_mod, &orig_name, span)?;
            // A test would check another function than the one of that name beside it (BUG 767).
            let in_file = self.program.modules[mod_id].tests_of.and_then(|file| self.mod_envs[file].symbols.get(&local_name));
            if in_file.is_some_and(|there| !self.same_symbol(there, &sym)) {
                return Err(self.err(mod_id, span, crate::module::two_in_tests(&local_name)));
            }
            self.mod_envs[mod_id].symbols.insert(local_name, sym);
        }
        let replaced = self.program.modules[mod_id].replaced_symbol_imports.clone();
        for (local_name, (earlier_mod, orig_name, span)) in replaced {
            let earlier = self.lookup_up_export(mod_id, earlier_mod, &orig_name, span)?;
            let (later_mod, _, later_span) = self.program.modules[mod_id].imported_symbols[&local_name].clone();
            if !self.mod_envs[mod_id].symbols.get(&local_name).is_some_and(|now| self.same_symbol(&earlier, now)) {
                return Err(self.err(
                    mod_id,
                    later_span,
                    format!(
                        "'{}' is imported from both '{}' and '{}'; rename one with 'as'",
                        local_name, self.program.modules[earlier_mod].name, self.program.modules[later_mod].name
                    ),
                ));
            }
        }

        let relifts = self.program.modules[mod_id].relifts.clone();
        for relift in relifts {
            let lifted: Vec<(String, Symbol)> = match relift.symbol {
                None => {
                    // `up use mod` -> re-lift all `up` exports of `from_module`
                    let mut all: Vec<(String, Symbol)> =
                        self.mod_envs[relift.from_module].up_exports.clone().into_iter().collect();
                    all.sort_by(|a, b| a.0.cmp(&b.0));
                    all
                }
                Some(sym_name) => {
                    let sym =
                        self.lookup_up_export(mod_id, relift.from_module, &sym_name, relift.span)?;
                    vec![(relift.exported_as.unwrap_or(sym_name), sym)]
                }
            };
            for (name, sym) in lifted {
                if let Some(existing) = self.mod_envs[mod_id].up_exports.get(&name)
                    && !self.same_symbol(existing, &sym) {
                        return Err(self.err(
                            mod_id,
                            relift.span,
                            format!(
                                "re-lifting '{}' from '{}' conflicts with a different '{}' already lifted by this module; rename one with 'as'",
                                name, self.program.modules[relift.from_module].name, name
                            ),
                        ));
                    }
                self.mod_envs[mod_id].up_exports.insert(name, sym);
            }
        }

        // 2. Pre-register placeholder IDs for same-module non-generic Struct/Union types
        //    so mutually recursive pointer/callback types (`*B`, `fn(*B)`) resolve cleanly
        //    while value-embedding still strictly enforces define-before-use order.
        let items = self.program.modules[mod_id].ast.items.clone();
        for item in &items {
            if let ItemKind::TypeDef {
                name,
                type_params,
                body,
            } = &item.kind
                && type_params.is_empty()
                    && !self.mod_envs[mod_id].forward_types.contains_key(name)
                {
                    match body {
                        TypeDefBody::Struct { layout, .. } => {
                            let id = self.types.structs.len();
                            self.types.structs.push(StructDef {
                                id,
                                overlay: layout.overlay,
                                name: name.clone(),
                                fields: Vec::new(),
                                size: 1,
                                align: 1,
                                asked_align: 1,
                            });
                            let ty = Ty::Struct(id);
                            self.type_origin.insert(ty.clone(), mod_id);
                            self.mod_envs[mod_id].forward_types.insert(name.clone(), ty);
                        }
                        TypeDefBody::Union(..) => {
                            let id = self.types.unions.len();
                            self.types.unions.push(UnionDef {
                                id,
                                name: name.clone(),
                                variants: Vec::new(),
                                size: 8,
                                align: 8,
                                tag_bytes: 1,
                                tag_signed: false,
                                tag_written: false,
                            });
                            let ty = Ty::Union(id);
                            self.type_origin.insert(ty.clone(), mod_id);
                            self.mod_envs[mod_id].forward_types.insert(name.clone(), ty);
                        }
                        TypeDefBody::Interface(_) => {
                            let id = self.types.interfaces.len();
                            self.types.interfaces.push(InterfaceDef {
                                id,
                                name: name.clone(),
                                methods: Vec::new(),
                            });
                            let ty = Ty::Interface(id);
                            self.type_origin.insert(ty.clone(), mod_id);
                            self.mod_envs[mod_id].forward_types.insert(name.clone(), ty);
                        }
                        TypeDefBody::Alias(_) | TypeDefBody::Distinct(_) => {}
                    }
                    self.unfinished.extend(self.mod_envs[mod_id].forward_types.get(name).cloned());
                }
        }

        // 3. Process items strictly in bottom-up declaration order!
        //    An `snode` counts as ONE node in that order: when its first member is reached,
        //    every member's signature is registered up front so members may call each other.
        let snode_decls = self.program.modules[mod_id].ast.snodes.clone();
        let mut snode_fn_ids: HashMap<String, FnId> = HashMap::default();
        for (index, item) in items.into_iter().enumerate() {
            self.refuse_a_name_twice(mod_id, &item)?;
            if let Some(k) = item.snode {
                let members = snode_decls[k].members.clone();
                if index == members.start {
                    let group = self.program.modules[mod_id].ast.items[members].to_vec();
                    self.preregister_snode(mod_id, &group, &mut snode_fn_ids)?;
                }
            }
            match item.kind {
                ItemKind::Use { .. } => {}
                ItemKind::ExternFn {
                    dll,
                    name,
                    params,
                    variadic,
                    ret,
                    conv,
                } => {
                    let mut param_tys = Vec::new();
                    for p in &params {
                        param_tys.push(self.resolve_type(mod_id, &p.ty, &HashMap::default())?);
                    }
                    let ret_ty = match &ret {
                        Some(r) => self.resolve_type(mod_id, r, &HashMap::default())?,
                        None => Ty::Void,
                    };
                    let mut crossing = param_tys.clone();
                    crossing.push(ret_ty.clone());
                    self.refuse_what_c_has_not(mod_id, &crossing, item.span)?;
                    let id = self.externs.len();
                    if conv == CallConv::Com && !matches!(param_tys.first(), Some(Ty::Ptr(_))) {
                        return Err(self.err(
                            mod_id,
                            item.span,
                            "an 'extern com' function takes the object it is called on ('this') as a pointer first",
                        ));
                    }
                    self.externs.push(ExternFnSig {
                        id,
                        own: self.program.modules[mod_id].dlls.get(&dll).copied(),
                        dll,
                        name: name.clone(),
                        params: param_tys,
                        variadic,
                        ret: ret_ty,
                        conv,
                        data: false,
                    });
                    let sym = Symbol::Extern(id);
                    self.ensure_unique_symbol(mod_id, &name, item.span)?;
                    self.register_symbol(mod_id, name, sym, item.vis);
                }
                ItemKind::ExternVar { dll, name, ty } => {
                    let ty = self.resolve_type(mod_id, &ty, &HashMap::default())?;
                    if matches!(ty, Ty::Void) || self.types.size_of(&ty) == 0 {
                        return Err(self.err(mod_id, item.span, "imported data must have a type with a size"));
                    }
                    let id = self.externs.len();
                    self.externs.push(ExternFnSig {
                        id,
                        own: self.program.modules[mod_id].dlls.get(&dll).copied(),
                        dll,
                        name: name.clone(),
                        params: Vec::new(),
                        variadic: false,
                        ret: ty,
                        conv: CallConv::C,
                        data: true,
                    });
                    self.ensure_unique_symbol(mod_id, &name, item.span)?;
                    self.register_symbol(mod_id, name, Symbol::Extern(id), item.vis);
                }
                ItemKind::TypeDef {
                    name,
                    type_params,
                    body,
                } => {
                    self.ensure_unique_symbol(mod_id, &name, item.span)?;
                    if !type_params.is_empty() {
                        self.type_templates.insert(
                            (mod_id, name.clone()),
                            TypeTemplate {
                                type_params,
                                body,
                            },
                        );
                        let sym = Symbol::GenericType {
                            mod_id,
                            name: name.clone(),
                        };
                        self.register_symbol(mod_id, name, sym, item.vis);
                    } else {
                        let ty = self.define_concrete_type(
                            mod_id,
                            &name,
                            &body,
                            &HashMap::default(),
                            item.vis,
                            None,
                        )?;
                        let sym = Symbol::Type(ty);
                        self.register_symbol(mod_id, name, sym, item.vis);
                    }
                }
                ItemKind::Global {
                    mutable,
                    thread_local,
                    name,
                    ty,
                    init,
                } => {
                    let expected = match &ty {
                        Some(te) => Some(self.resolve_type(mod_id, te, &HashMap::default())?),
                        None => None,
                    };
                    let mut locals = vec![HashMap::default()];
                    let typed_init = self.check_expr(
                        mod_id,
                        &init,
                        expected.as_ref(),
                        &mut locals,
                        &Ty::Void,
                        &HashMap::default(),
                    )?;
                    let number = ty.is_none() && !mutable && self.takes_its_type(mod_id, &init, &[]);
                    let gty = self.binding_type(mod_id, item.span, &name, expected, &typed_init.ty)?;
                    let id = self.make_global(mod_id, init.span, &name, format!("`{name}`"), typed_init, gty.clone(), mutable, thread_local, &HashMap::default())?;
                    if number {
                        self.untyped.insert(id);
                    }
                    let sym = Symbol::Global(id, gty);
                    self.ensure_unique_symbol(mod_id, &name, item.span)?;
                    self.register_symbol(mod_id, name, sym, item.vis);
                }
                ItemKind::FnDef {
                    name,
                    type_params,
                    params,
                    ret,
                    body,
                    conv,
                } => {
                    if conv.is_foreign() {
                        self.check_foreign_definition(mod_id, &name, &type_params, &params, ret.as_ref(), conv, item.span)?;
                    }
                    if item.snode.is_some() {
                        // Signature (or generic template) was registered by `preregister_snode`.
                        if type_params.is_empty() {
                            let fn_id = snode_fn_ids[&name];
                            self.checking = Some(name);
                            self.check_fn_body(mod_id, fn_id, &body)?;
                        }
                    } else if !type_params.is_empty() {
                        self.validate_method_receiver_type(mod_id, &name, item.span)?;
                        self.ensure_unique_symbol(mod_id, &name, item.span)?;
                        let sym = Symbol::GenericFn {
                            mod_id,
                            name: name.clone(),
                        };
                        self.register_symbol(mod_id, name.clone(), sym, item.vis);
                        let visible = self.mod_envs[mod_id].symbols.count;
                        self.fn_templates.insert(
                            (mod_id, name.clone()),
                            std::rc::Rc::new(FnTemplate {
                                type_params,
                                params,
                                ret,
                                body,
                                visible,
                            }),
                        );
                    } else {
                        let fn_id = self.register_fn_signature(mod_id, &name, &params, &ret, item.vis, item.span)?;
                        self.functions[fn_id].conv = conv;
                        self.checking = Some(name);
                        self.check_fn_body(mod_id, fn_id, &body)?;
                    }
                }
                ItemKind::Assert { cond } => {
                    // Checked here, in source order, so it sees the constants above it.
                    let mut locals = vec![HashMap::default()];
                    let typed = self.check_expr(mod_id, &cond, Some(&Ty::Bool), &mut locals, &Ty::Void, &HashMap::default())?;
                    if typed.ty != Ty::Bool {
                        return Err(self.err(
                            mod_id,
                            cond.span,
                            format!("assert requires a bool condition, found {}", self.types.display_ty(&typed.ty)),
                        ));
                    }
                    match self.constant_value(mod_id, &typed, cond.span, "a module-level `assert`") {
                        Ok(crate::comptime::Value::Int(0)) => return Err(self.err(mod_id, item.span, "assertion failed when compiling")),
                        Err(why) if !follows(&why) => return Err(why),
                        _ => {}
                    }
                }
                ItemKind::TestDef { name, expects, bench, body } => {
                    // Loaded only where the tests are wanted, in a module of their own.
                    if self.program.modules[mod_id].tests_of.is_some() {
                        let fn_id = self.functions.len();
                        let mangled = format!("{}{fn_id}_{} {name:?}", crate::diag::TEST_NAME, if bench { "bench" } else { "test" });
                        self.fn_sigs.push((Vec::new(), Ty::Void));
                        self.functions.push(TypedFn {
                            id: fn_id,
                            name: mangled,
                            file: self.mod_envs[mod_id].file_name.clone(),
                            params: Vec::new(),
                            ret: Ty::Void,
                            body: TypedBlock::made(Vec::new()),
                            conv: CallConv::Strata,
                            instead: None,
                        });
                        let mut scopes = vec![HashMap::default()];
                        self.in_test = true;
                        self.bench = bench.then_some(bench::Bench::Outside { looped: false });
                        let typed_body = self.check_block(mod_id, &body, &mut scopes, &Ty::Void, &HashMap::default(), false);
                        self.in_test = false;
                        let ended = self.bench.take();
                        self.loop_vars.clear();
                        let typed_body = typed_body.and_then(|typed| match ended {
                            Some(bench::Bench::Outside { looped: false }) => {
                                Err(self.err(mod_id, item.span, "a bench holds a loop over `testing.rounds()`, which is what it times: `loop i in testing.rounds() { .. }`"))
                            }
                            _ => Ok(typed),
                        });
                        self.end_body(fn_id, typed_body)?;
                        self.test_fns.push(TestDecl { name, fn_id, expects, bench });
                    }
                }
            }
        }
        Ok(())
    }

    /// What a function compiled in a foreign convention may not be: generic (foreign code
    /// knows one signature), the program's entry, or a `com` method without its object first.
    #[allow(clippy::too_many_arguments)]
    fn check_foreign_definition(
        &mut self,
        mod_id: ModuleId,
        name: &str,
        type_params: &[TypeParam],
        params: &[Param],
        ret: Option<&TypeExpr>,
        conv: CallConv,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !type_params.is_empty() {
            return Err(self.err(mod_id, span, format!("an '{}fn' cannot have type parameters: foreign code calls one signature", conv.prefix())));
        }
        let mut crossing = Vec::new();
        for p in params {
            crossing.push(self.resolve_type(mod_id, &p.ty, &HashMap::default())?);
        }
        if let Some(r) = ret {
            crossing.push(self.resolve_type(mod_id, r, &HashMap::default())?);
        }
        self.refuse_what_c_has_not(mod_id, &crossing, span)?;
        if name == "main" && mod_id == self.program.entry_id {
            return Err(self.err(mod_id, span, "'main' is called by the program's startup and cannot be 'extern'"));
        }
        if conv == CallConv::Com && !matches!(params.first().map(|p| &p.ty.kind), Some(TypeExprKind::Ptr(_))) {
            return Err(self.err(
                mod_id,
                span,
                "an 'extern com' function takes the object it is called on ('this') as a pointer first",
            ));
        }
        Ok(())
    }

    /// What the parameters and the result of a foreign signature cannot be: a choice whose size only Strata
    /// knows, and what may be missing and is no pointer, for C has pointers that may be null and nothing else.
    fn refuse_what_c_has_not(&mut self, mod_id: ModuleId, tys: &[Ty], span: Span) -> Result<(), Diagnostic> {
        self.refuse_unsized_choice(mod_id, tys, span)?;
        match tys.iter().find(|t| matches!(t.base(), Ty::Optional(_)) && !t.base().is_optional_pointer()) {
            None => Ok(()),
            Some(t) => Err(self.err(
                mod_id,
                span,
                format!("a `{}` has no C equivalent, so it cannot cross into foreign code; only `?*T`, `?^T` and `?fn` can", self.types.display_ty(t)),
            )),
        }
    }

    /// A choice whose variants carry nothing crosses into foreign code only with its size
    /// written (`type Kind: u32 = ...`), since foreign code knows nothing of the size Strata
    /// would choose: in a foreign signature, or in a record one reaches by value or through a
    /// pointer.
    fn refuse_unsized_choice(&mut self, mod_id: ModuleId, tys: &[Ty], span: Span) -> Result<(), Diagnostic> {
        let mut seen: HashSet<StructId> = HashSet::default();
        let mut todo: Vec<Ty> = tys.to_vec();
        while let Some(t) = todo.pop() {
            match t.base().clone() {
                Ty::Union(u) => {
                    let d = &self.types.unions[u];
                    if !d.tag_written && d.variants.iter().all(|v| v.payload_tys.is_empty()) {
                        return Err(self.err(
                            mod_id,
                            span,
                            format!("`{}` crosses into foreign code here, so the integer type of its values must be written: `type {}: u32 = ...`", d.name, d.name),
                        ));
                    }
                }
                Ty::Ptr(e) | Ty::Row(e) | Ty::Optional(e) | Ty::Slice(e) | Ty::Array { elem: e, .. } => todo.push(*e),
                Ty::Struct(sid) if seen.insert(sid) => {
                    todo.extend(self.types.structs[sid].fields.iter().map(|f| f.ty.clone()));
                }
                // A callback foreign code calls: what it passes and gets back cross too
                // (BUG 198).
                Ty::Fn { params, ret, conv, .. } if conv != crate::ast::CallConv::Strata => {
                    todo.extend(params);
                    todo.push(*ret);
                }
                Ty::Fn { params, ret, .. } => {
                    self.sent_out.insert(as_called(&params, &ret));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The function a path names where a value can be one (M323): `f`, `m.f`, `Type.f` and
    /// `m.Type.f`, with the path as written. A local of the same name is the local's.
    fn fn_path_symbol(&self, mod_id: ModuleId, e: &Expr, scopes: &[HashMap<String, LocalVar>]) -> Option<(Symbol, String)> {
        let found = match &e.kind {
            ExprKind::Ident(n) if Self::lookup_var(scopes, n).is_none() => {
                let s = self.mod_envs[mod_id].symbols.get(n).cloned()?;
                (s, n.clone())
            }
            ExprKind::Field { base, name } => match &base.kind {
                ExprKind::Ident(a) if Self::lookup_var(scopes, a).is_none() => {
                    if let Some(&tm) = self.mod_envs[mod_id].imports.get(a) {
                        (self.lookup_up_export(mod_id, tm, name, e.span).ok()?, format!("{a}.{name}"))
                    } else if matches!(self.mod_envs[mod_id].symbols.get(a), Some(Symbol::Type(_) | Symbol::GenericType { .. })) {
                        let scoped = format!("{a}.{name}");
                        (self.mod_envs[mod_id].symbols.get(&scoped).cloned()?, scoped)
                    } else {
                        return None;
                    }
                }
                ExprKind::Field { base: mb, name: tn } => match &mb.kind {
                    ExprKind::Ident(m) if Self::lookup_var(scopes, m).is_none() => {
                        let &tm = self.mod_envs[mod_id].imports.get(m)?;
                        (self.mod_envs[tm].up_exports.get(&format!("{tn}.{name}")).cloned()?, format!("{m}.{tn}.{name}"))
                    }
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        if !matches!(found.0, Symbol::Fn(_) | Symbol::GenericFn { .. }) {
            return None;
        }
        if let Some(lint) = self.snode_lint
            && !found.1.contains('.')
        {
            lint.reference(mod_id, e.span, &found.1);
        } else if let Some(lint) = self.snode_lint
            && let ExprKind::Field { base, .. } = &e.kind
            && let ExprKind::Ident(a) = &base.kind
            && !self.mod_envs[mod_id].imports.contains_key(a)
        {
            lint.reference(mod_id, e.span, &found.1);
        }
        Some(found)
    }

    /// The type arguments of the generic function `tm`/`tn` that make it the function type
    /// `expected`, told as a call tells them from its arguments (M323).
    fn infer_from_fn_type(&self, tm: ModuleId, tn: &str, expected: Option<&Ty>) -> Option<Vec<Ty>> {
        let Some(Ty::Fn { params, ret, .. }) = expected else { return None };
        let tmpl = self.fn_templates.get(&(tm, tn.to_string()))?;
        if tmpl.params.len() != params.len() {
            return None;
        }
        let tparams: HashSet<&str> = tmpl.type_params.iter().map(|t| t.name.as_str()).collect();
        let mut inferred: HashMap<String, Ty> = HashMap::default();
        for (p, t) in tmpl.params.iter().zip(params.iter()) {
            self.unify_type_expr(tm, &p.ty, t, &tparams, &mut inferred);
        }
        if let Some(r) = &tmpl.ret {
            self.unify_type_expr(tm, r, ret, &tparams, &mut inferred);
        }
        tmpl.type_params.iter().map(|t| inferred.get(&t.name).cloned()).collect()
    }

    /// A function named by a path, as a value (M323): a plain one as it is; a generic one given
    /// its type arguments, or told them by the function type it is expected to have.
    #[allow(clippy::too_many_arguments)]
    fn named_fn_value(
        &mut self,
        mod_id: ModuleId,
        sym: Symbol,
        written: &str,
        type_args: Option<&[TypeExpr]>,
        expected: Option<&Ty>,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        match sym {
            Symbol::Fn(fid) => {
                if type_args.is_some() {
                    return Err(self.err(mod_id, span, format!("'{written}' is not generic, so it takes no type arguments")));
                }
                Ok(self.fn_value(fid, expected))
            }
            Symbol::GenericFn { mod_id: tm, name: tn } => {
                let concrete = match type_args {
                    Some(given) => {
                        let wanted = self.fn_templates[&(tm, tn.clone())].type_params.len();
                        if given.len() != wanted {
                            return Err(self.err(
                                mod_id,
                                span,
                                format!("'{written}' takes {wanted} type argument(s), but {} are given", given.len()),
                            ));
                        }
                        let mut out = Vec::with_capacity(given.len());
                        for t in given {
                            out.push(self.resolve_type_arg(mod_id, t, type_subst)?);
                        }
                        out
                    }
                    None => match self.infer_from_fn_type(tm, &tn, expected) {
                        Some(found) => found,
                        None => {
                            return Err(self.err(
                                mod_id,
                                span,
                                format!("'{written}' is generic: give its type arguments (`{written}[...]`), or use it where a function type says what they are"),
                            ));
                        }
                    },
                };
                let fid = self.instantiate_generic_fn(tm, &tn, concrete, mod_id, span)?;
                Ok(self.fn_value(fid, expected))
            }
            _ => Err(self.err(mod_id, span, format!("'{written}' cannot be used as a value here"))),
        }
    }

    /// A named function as a value. Where a function type in another calling convention is
    /// expected (a callback handed to foreign code, say), the value is a wrapper the compiler
    /// makes once per function and convention, which takes the call in that convention and
    /// makes it in the function's own.
    fn fn_value(&mut self, fid: FnId, expected: Option<&Ty>) -> TypedExpr {
        let (params, ret) = self.fn_sigs[fid].clone();
        let conv = self.functions[fid].conv;
        self.fn_values.insert(fid);
        if let Some(Ty::Fn { params: ep, ret: er, conv: ec, variadic: false }) = expected
            && *ec != conv
            && *ep == params
            && **er == ret
        {
            // Where both conventions place every argument and the result alike (all scalars,
            // say), the function itself is what the other side expects.
            let target = if crate::ir::same_machine_signature(&self.types, &params, &ret, conv, *ec) {
                self.handed_out.insert(fid);
                fid
            } else {
                self.conv_wrapper(fid, *ec)
            };
            return TypedExpr { ty: expected.unwrap().clone(), kind: TypedExprKind::FnRef(target), at: NOWHERE };
        }
        TypedExpr {
            ty: Ty::Fn { params, ret: Box::new(ret), conv, variadic: false },
            kind: TypedExprKind::FnRef(fid),
            at: NOWHERE,
        }
    }

    /// The wrapper of `target` in convention `conv`: `return target(a0, a1, ...)`.
    fn conv_wrapper(&mut self, target: FnId, conv: CallConv) -> FnId {
        if let Some(&w) = self.conv_wrappers.get(&(target, conv)) {
            return w;
        }
        let (params, ret) = self.fn_sigs[target].clone();
        let names: Vec<String> = (0..params.len()).map(|i| format!("__arg{i}")).collect();
        let args = names
            .iter()
            .zip(&params)
            .map(|(n, t)| TypedExpr { ty: t.clone(), kind: TypedExprKind::Local(n.clone()), at: NOWHERE })
            .collect();
        let call = TypedExpr { ty: ret.clone(), kind: TypedExprKind::Call { fn_id: target, args }, at: NOWHERE };
        let stmt = if ret == Ty::Void { TypedStmt::Expr(call) } else { TypedStmt::Return(Some(call)) };
        let id = self.functions.len();
        let suffix = match conv {
            CallConv::Strata => "strata",
            CallConv::C => "c",
            CallConv::Win64 => "win64",
            CallConv::Com => "com",
        };
        let name = format!("{}__{suffix}", self.functions[target].name);
        self.fn_sigs.push((params.clone(), ret.clone()));
        self.functions.push(TypedFn {
            id,
            name,
            file: String::new(),
            params: names.into_iter().zip(params).collect(),
            ret,
            body: TypedBlock::made(vec![stmt]),
            conv,
            instead: None,
        });
        self.erase_distinct_in(id);
        self.conv_wrappers.insert((target, conv), id);
        id
    }

    /// A method of an interface as a function of the address of a value of it, with which that value stands for
    /// another interface that asks for the same: `show(&rw)`, where `show` takes an `R` and `rw` is an `RW`.
    fn through_interface(&mut self, iid: InterfaceId, method: usize) -> FnId {
        if let Some(&id) = self.given_on.get(&(iid, method)) {
            return id;
        }
        let (of, m) = (self.types.interfaces[iid].name.clone(), self.types.interfaces[iid].methods[method].clone());
        let local = |name: &str, ty: &Ty| TypedExpr { ty: ty.clone(), kind: TypedExprKind::Local(name.to_string()), at: NOWHERE };
        let mut params = vec![("__self".to_string(), Ty::Ptr(Box::new(Ty::Interface(iid))))];
        params.extend(m.params.iter().enumerate().map(|(i, t)| (format!("__arg{i}"), t.clone())));
        let call = TypedExpr {
            ty: m.ret.clone(),
            kind: TypedExprKind::InterfaceCall {
                receiver: Box::new(local(&params[0].0, &params[0].1)),
                is_ptr_recv: true,
                iface_id: iid,
                method_idx: method,
                args: params[1..].iter().map(|(n, t)| local(n, t)).collect(),
            },
            at: NOWHERE,
        };
        let stmt = if m.ret == Ty::Void { TypedStmt::Expr(call) } else { TypedStmt::Return(Some(call)) };
        let id = self.functions.len();
        self.fn_sigs.push((params.iter().map(|p| p.1.clone()).collect(), m.ret.clone()));
        self.functions.push(TypedFn {
            id,
            name: format!("{of}__{}", m.name),
            file: String::new(),
            params,
            ret: m.ret,
            body: TypedBlock::made(vec![stmt]),
            conv: CallConv::Strata,
            instead: None,
        });
        self.erase_distinct_in(id);
        self.given_on.insert((iid, method), id);
        id
    }

    /// A foreign function as a value of its `extern fn` type.
    fn extern_value(&self, eid: ExternId) -> TypedExpr {
        let e = &self.externs[eid];
        if e.data {
            // Imported data is the variable at the import's address: a place, like `p.*`.
            let addr = TypedExpr { ty: Ty::Ptr(Box::new(e.ret.clone())), kind: TypedExprKind::ExternRef(eid), at: NOWHERE };
            return TypedExpr { ty: e.ret.clone(), kind: TypedExprKind::Deref(Box::new(addr)), at: NOWHERE };
        }
        TypedExpr {
            ty: Ty::Fn { params: e.params.clone(), ret: Box::new(e.ret.clone()), conv: e.conv, variadic: e.variadic },
            kind: TypedExprKind::ExternRef(eid),
            at: NOWHERE,
        }
    }

    /// Arguments of a call through a function value: the listed parameters, then, for a
    /// variadic foreign function, any number of scalars and pointers.
    #[allow(clippy::too_many_arguments)]
    fn check_fn_value_args(
        &mut self,
        mod_id: ModuleId,
        params: &[Ty],
        variadic: bool,
        args: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<Vec<TypedExpr>, Diagnostic> {
        if !variadic {
            return self.check_call_args(mod_id, params, args, None, scopes, ret_ty, type_subst, span);
        }
        if args.len() < params.len() {
            return Err(self.err(
                mod_id,
                span,
                format!("expected at least {} argument(s), got {}", params.len(), args.len()),
            ));
        }
        let mut out = self.check_call_args(mod_id, params, &args[..params.len()], None, scopes, ret_ty, type_subst, span)?;
        for var_arg in &args[params.len()..] {
            out.push(self.check_open_arg(mod_id, var_arg, scopes, ret_ty, type_subst)?);
        }
        Ok(out)
    }

    /// An argument in the place of a C function's `...`.
    fn check_open_arg(
        &mut self,
        mod_id: ModuleId,
        arg: &Expr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let ta = self.check_expr(mod_id, arg, None, scopes, ret_ty, type_subst)?;
        if ta.ty.is_aggregate() {
            return Err(self.err(mod_id, arg.span, format!("variadic argument must be a scalar or pointer, found {}", self.types.display_ty(&ta.ty))));
        }
        if *ta.ty.base() == Ty::F32 {
            return Err(self.err(mod_id, arg.span, "a C function reads every float in its `...` as an `f64`: write `x as f64` for this `f32`"));
        }
        Ok(ta)
    }

    /// Resolve a non-generic function's signature and register it as a module symbol.
    /// Registration happens BEFORE the body is checked so self-recursion works, while
    /// later declarations remain invisible (bottom-up order).
    fn register_fn_signature(
        &mut self,
        mod_id: ModuleId,
        name: &str,
        params: &[Param],
        ret: &Option<TypeExpr>,
        vis: Visibility,
        span: Span,
    ) -> Result<FnId, Diagnostic> {
        self.validate_method_receiver_type(mod_id, name, span)?;
        self.ensure_unique_symbol(mod_id, name, span)?;
        let mut param_pairs = Vec::new();
        let mut param_tys = Vec::new();
        for p in params {
            let pt = self.resolve_type(mod_id, &p.ty, &HashMap::default())?;
            param_pairs.push((p.name.clone(), pt.clone()));
            param_tys.push(pt);
        }
        let ret_ty = match ret {
            Some(r) => self.resolve_type(mod_id, r, &HashMap::default())?,
            None => Ty::Void,
        };
        // The startup calls `main` with nothing and hands its result to the system as the exit
        // code. It has no arguments to give, and no memory for a result returned through it.
        if mod_id == self.program.entry_id && name == "main" && (!params.is_empty() || !(ret_ty == Ty::Void || ret_ty.is_int())) {
            return Err(self.err(
                mod_id,
                span,
                "'main' takes no parameters and returns nothing or an integer, which is the program's exit code",
            ));
        }
        let fn_id = self.functions.len();
        let mangled = if mod_id == self.program.entry_id && name == "main" {
            "main".to_string()
        } else {
            let safe = name.replace('.', "__");
            format!("m{mod_id}_{safe}")
        };
        self.fn_sigs.push((param_tys, ret_ty.clone()));
        self.functions.push(TypedFn {
            id: fn_id,
            name: mangled,
            file: self.mod_envs[mod_id].file_name.clone(),
            params: param_pairs,
            ret: ret_ty,
            body: TypedBlock::made(Vec::new()),
            conv: CallConv::Strata,
            instead: crate::builtins::instead_of(&self.mod_envs[mod_id].name, name),
        });
        self.register_symbol(mod_id, name.to_string(), Symbol::Fn(fn_id), vis);
        Ok(fn_id)
    }

    /// Keep `why` as one of the errors the check ends with: each place once, as a generic function wrong
    /// for several types is wrong once, and nothing for what only follows from another.
    fn tell(&mut self, why: Diagnostic) {
        let place = |d: &Diagnostic| (d.span.file_id(), d.span.start(), d.span.line());
        if !follows(&why) && !self.errors.iter().any(|e| place(e) == place(&why) && e.file_name == why.file_name) {
            self.errors.push(why);
        }
    }

    /// The errors told, in the order of the source: that of the modules, each after those it imports,
    /// and in one that of its text.
    fn told(&mut self) -> Option<Errors> {
        let mut errors = std::mem::take(&mut self.errors);
        let modules = &self.program.modules;
        errors.sort_by_key(|e| (modules.iter().position(|m| m.file_id == e.span.file_id()), e.span.start()));
        Errors::of(errors)
    }

    /// Whether compile time may run `id`: once its body is checked.
    fn may_run(&self, id: FnId) -> bool {
        if self.broken_fns.contains(&id) {
            self.ran_broken.set(true);
        }
        self.bodies_done.contains(&id)
    }

    /// A function's body is checked, or what is wrong with it is told, and the next function is begun
    /// with nothing left over from this one. An error given back ends the check.
    fn end_body(&mut self, fn_id: FnId, body: Result<TypedBlock, Diagnostic>) -> Result<(), Diagnostic> {
        match body {
            Ok(body) => {
                self.functions[fn_id].body = body;
                self.erase_distinct_in(fn_id);
                self.bodies_done.insert(fn_id);
            }
            Err(why) if self.half_laid_out => return Err(why),
            Err(why) => {
                self.tell(why);
                self.broken_fns.insert(fn_id);
                self.loop_labels.clear();
                self.loop_broken.clear();
                self.in_loop = false;
                self.in_defer = false;
                self.rounds_may_stand = false;
                self.loop_vars.clear();
                self.narrowed.clear();
                self.addr_taken.clear();
                self.written_later.clear();
                self.no_narrowing = false;
                self.block_exit = None;
                self.prechecked.clear();
                self.laying_out.clear();
                self.instantiating.clear();
                self.too_deep = false;
            }
        }
        Ok(())
    }

    /// Type-check the body of an already-registered non-generic function.
    fn check_fn_body(&mut self, mod_id: ModuleId, fn_id: FnId, body: &Block) -> Result<(), Diagnostic> {
        let param_pairs = self.functions[fn_id].params.clone();
        let ret_ty = self.functions[fn_id].ret.clone();
        let mut scopes = vec![HashMap::default()];
        for (pn, pt) in &param_pairs {
            scopes[0].insert(pn.clone(), LocalVar::new(pt.clone(), false));
        }
        let typed_body = self.check_block(mod_id, body, &mut scopes, &ret_ty, &HashMap::default(), false);
        let typed_body = typed_body.and_then(|typed| self.require_return(mod_id, body, &ret_ty).map(|()| typed));
        self.end_body(fn_id, typed_body)
    }

    /// A reading whose error the caller may drop for another reading's: what an error left open is
    /// closed again.
    fn try_reading<T>(
        &mut self,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        read: impl FnOnce(&mut Self, &mut Vec<HashMap<String, LocalVar>>) -> T,
    ) -> T {
        let (depth, known, labels, vars) = (scopes.len(), self.narrowed.len(), self.loop_labels.len(), self.loop_vars.len());
        let (in_loop, in_defer) = (self.in_loop, self.in_defer);
        self.trying += 1;
        let out = read(self, scopes);
        self.trying -= 1;
        scopes.truncate(depth);
        self.narrowed.truncate(known);
        self.loop_labels.truncate(labels);
        self.loop_broken.truncate(labels);
        self.loop_vars.truncate(vars);
        (self.in_loop, self.in_defer) = (in_loop, in_defer);
        out
    }

    /// The type `e` would have if it were worked out, or `None` where that cannot be told. Nothing is
    /// told of what is wrong in it, and no generic function is made for it.
    fn would_be(
        &mut self,
        mod_id: ModuleId,
        e: &Expr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        let warned = self.warnings.len();
        let outer = std::mem::replace(&mut self.guessing, true);
        let read = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, e, None, scopes, ret_ty, type_subst));
        self.guessing = outer;
        self.warnings.truncate(warned);
        read.ok().map(|t| t.ty)
    }

    /// `why`, an error in the body of the last of `asked`, with what only the call can tell: the types
    /// it was made for and where, and the call it all began with where that is another.
    fn told_where(&self, mut why: Diagnostic) -> Diagnostic {
        if self.too_deep || why.message.contains(MADE_AT) {
            return why;
        }
        let said = |(name, args, at): &(String, Vec<Ty>, Diagnostic)| {
            let args: Vec<String> = args.iter().map(|t| self.types.display_ty(t)).collect();
            let file = crate::locate::display(std::path::Path::new(&at.file_name));
            (format!("`{name}[{}]`", args.join(", ")), format!("{file}:{}:{}", at.span.line(), at.column()))
        };
        let (nearest, place) = said(self.asked.last().expect("one is being checked"));
        why.message += &format!("{MADE_AT}{nearest}, asked for at {place}");
        if let [first, _, ..] = self.asked.as_slice() {
            let (first, place) = said(first);
            why.message += &format!(", which began with {first} at {place}");
        }
        why
    }

    /// What is asked for a generic function whose body has the error `why` is given: the function, which
    /// its callers can be checked with, once the error is told; or the error, where it may be dropped.
    fn refused(&mut self, fn_id: FnId, why: Diagnostic) -> Result<FnId, Diagnostic> {
        if self.trying > 0 || self.too_deep || self.half_laid_out {
            return Err(why);
        }
        self.tell(why);
        Ok(fn_id)
    }

    /// Register all member signatures first, then
    /// generic templates whose visibility snapshot therefore includes all members.
    fn preregister_snode(
        &mut self,
        mod_id: ModuleId,
        members: &[Item],
        snode_fn_ids: &mut HashMap<String, FnId>,
    ) -> Result<(), Diagnostic> {
        for it in members {
            if let ItemKind::FnDef { name, type_params, params, ret, .. } = &it.kind {
                if type_params.is_empty() {
                    let fn_id = self.register_fn_signature(mod_id, name, params, ret, it.vis, it.span)?;
                    snode_fn_ids.insert(name.clone(), fn_id);
                } else {
                    self.validate_method_receiver_type(mod_id, name, it.span)?;
                    self.ensure_unique_symbol(mod_id, name, it.span)?;
                    let sym = Symbol::GenericFn { mod_id, name: name.clone() };
                    self.register_symbol(mod_id, name.clone(), sym, it.vis);
                }
            }
        }
        for it in members {
            if let ItemKind::FnDef { name, type_params, params, ret, body, .. } = &it.kind
                && !type_params.is_empty() {
                    self.fn_templates.insert(
                        (mod_id, name.clone()),
                        std::rc::Rc::new(FnTemplate {
                            type_params: type_params.clone(),
                            params: params.clone(),
                            ret: ret.clone(),
                            body: body.clone(),
                            visible: self.mod_envs[mod_id].symbols.count,
                        }),
                    );
                }
        }
        Ok(())
    }

    /// A function the compiler makes, with no source of its own.
    fn made_fn(&mut self, name: &str, params: Vec<(String, Ty)>, ret: Ty, stmts: Vec<TypedStmt>) -> FnId {
        let fn_id = self.functions.len();
        self.fn_sigs.push((params.iter().map(|(_, ty)| ty.clone()).collect(), ret.clone()));
        self.functions.push(TypedFn {
            id: fn_id,
            name: name.to_string(),
            file: String::new(),
            params,
            ret,
            body: TypedBlock::made(stmts),
            conv: CallConv::Strata,
            instead: None,
        });
        fn_id
    }

    /// A test program's `main`: `std.testrun.run(count, call, name)`, where `call(i)` runs test
    /// `i` and `name(i)` is its name. The entry module imports `std.testrun` (`with_test_runner`).
    fn synthesize_test_main(&mut self) -> Result<FnId, Diagnostic> {
        let entry = self.program.entry_id;
        let run = self.mod_envs[entry]
            .imports
            .get(crate::module::TEST_RUNNER_ALIAS)
            .and_then(|m| match self.mod_envs[*m].symbols.get("run") {
                Some(Symbol::Fn(id)) => Some(*id),
                _ => None,
            })
            .ok_or_else(|| {
                Diagnostic::new(Span::default(), &self.mod_envs[entry].file_name, "a test program needs `std.testrun`, which was not found")
            })?;
        let tests = self.test_fns.clone();
        let index = || TypedExpr { ty: Ty::I64, kind: TypedExprKind::Local("i".to_string()), at: NOWHERE };
        let is = |k: usize| TypedExpr {
            ty: Ty::Bool,
            kind: TypedExprKind::Binary {
                op: BinaryOp::Eq,
                wrapping: false,
                line: 0,
                left: Box::new(index()),
                right: Box::new(TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(k as i64), at: NOWHERE }),
            },
            at: NOWHERE,
        };
        // One `if` a test: a run looks its test up in a time that grows with the number of
        // tests, which for ten thousand is still far less than starting the program.
        let mut call_body = Vec::new();
        let mut name_body = Vec::new();
        // Whether a test expects the program to stop: only those have an `if`.
        let mut stops_body = Vec::new();
        // A program that uses `std.testing` has each test begun and ended by it, which checks
        // the test's blocks of `testing.alloc` and removes its folder.
        let hooks = self.mod_envs.iter().find(|m| m.name == "std.testing").and_then(|m| {
            match (m.symbols.get("begin_test"), m.symbols.get("end_test")) {
                (Some(Symbol::Fn(begin)), Some(Symbol::Fn(end))) => Some((*begin, *end)),
                _ => None,
            }
        });
        let told = self.test_error();
        let call_of = |fn_id: FnId, args: Vec<TypedExpr>| TypedStmt::Expr(TypedExpr { ty: Ty::Void, kind: TypedExprKind::Call { fn_id, args }, at: NOWHERE });
        for (k, TestDecl { name: tname, fn_id: tid, expects, .. }) in tests.iter().enumerate() {
            if expects.is_some() {
                stops_body.push(TypedStmt::If {
                    cond: Box::new(is(k)),
                    then_block: TypedBlock::made(vec![TypedStmt::Return(Some(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Bool(true), at: NOWHERE }))]),
                    else_block: None,
                });
            }
            let mut run = vec![call_of(*tid, Vec::new())];
            // An error that reached the test is what failed it, before anything it left behind.
            if let Some((_, end_of_test)) = told {
                run.push(call_of(end_of_test, Vec::new()));
            }
            if let Some((begin, end)) = hooks {
                run.insert(0, call_of(begin, vec![TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(k as i64), at: NOWHERE }]));
                run.push(call_of(end, Vec::new()));
            }
            run.push(TypedStmt::Return(None));
            call_body.push(TypedStmt::If { cond: Box::new(is(k)), then_block: TypedBlock::made(run), else_block: None });
            name_body.push(TypedStmt::If {
                cond: Box::new(is(k)),
                then_block: TypedBlock::made(vec![TypedStmt::Return(Some(TypedExpr {
                    ty: Ty::str_ty(),
                    kind: TypedExprKind::Str(tname.clone()),
                    at: NOWHERE,
                }))]),
                else_block: None,
            });
        }
        call_body.push(TypedStmt::Return(None));
        name_body.push(TypedStmt::Return(Some(TypedExpr { ty: Ty::str_ty(), kind: TypedExprKind::Str(String::new()), at: NOWHERE })));
        stops_body.push(TypedStmt::Return(Some(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Bool(false), at: NOWHERE })));
        let param = vec![("i".to_string(), Ty::I64)];
        let call = self.made_fn("__strata_test_call", param.clone(), Ty::Void, call_body);
        let name = self.made_fn("__strata_test_name", param.clone(), Ty::str_ty(), name_body);
        let stops = self.made_fn("__strata_test_stops", param, Ty::Bool, stops_body);
        let fn_ty = |ret: Ty| Ty::Fn { params: vec![Ty::I64], ret: Box::new(ret), conv: CallConv::Strata, variadic: false };
        let main = vec![TypedStmt::Return(Some(TypedExpr {
            ty: Ty::I64,
            kind: TypedExprKind::Call {
                fn_id: run,
                args: vec![
                    TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(tests.len() as i64), at: NOWHERE },
                    TypedExpr { ty: fn_ty(Ty::Void), kind: TypedExprKind::FnRef(call), at: NOWHERE },
                    TypedExpr { ty: fn_ty(Ty::str_ty()), kind: TypedExprKind::FnRef(name), at: NOWHERE },
                    TypedExpr { ty: fn_ty(Ty::Bool), kind: TypedExprKind::FnRef(stops), at: NOWHERE },
                ],
            },
            at: NOWHERE,
        }))];
        Ok(self.made_fn("__strata_test_main", Vec::new(), Ty::I64, main))
    }

    /// Of two fields, variants, parameters or methods of one name, nothing could reach the first; and a type
    /// named as one of the language's own is never found, for those are looked for first.
    fn refuse_a_name_twice(&self, mod_id: ModuleId, item: &Item) -> Result<(), Diagnostic> {
        let types = |of: &str, all: &[TypeParam]| -> Result<(), Diagnostic> {
            if let Some(p) = all.iter().find(|p| Ty::named(&p.name).is_some()) {
                return Err(self.err(mod_id, p.span, format!("`{}` is a type of the language: give this one another name", p.name)));
            }
            self.refuse_repeated(mod_id, of, "type parameter", all.iter().map(|p| (&p.name, p.span)))
        };
        let params = |of: &str, all: &[Param]| self.refuse_repeated(mod_id, of, "parameter", all.iter().map(|p| (&p.name, p.span)));
        match &item.kind {
            ItemKind::TypeDef { name, type_params, body } => {
                if Ty::named(name).is_some() {
                    return Err(self.err(mod_id, item.span, format!("`{name}` is a type of the language: give this one another name")));
                }
                types(name, type_params)?;
                match body {
                    TypeDefBody::Struct { fields, .. } => self.refuse_repeated(mod_id, name, "field", fields.iter().map(|f| (&f.name, f.span))),
                    TypeDefBody::Union(variants, _) => self.refuse_repeated(mod_id, name, "variant", variants.iter().map(|v| (&v.name, v.span))),
                    TypeDefBody::Interface(methods) => {
                        for m in methods {
                            params(&m.name, &m.params)?;
                        }
                        self.refuse_repeated(mod_id, name, "method", methods.iter().map(|m| (&m.name, m.span)))
                    }
                    TypeDefBody::Alias(_) | TypeDefBody::Distinct(_) => Ok(()),
                }
            }
            ItemKind::FnDef { name, type_params, params: taken, .. } => {
                types(name, type_params)?;
                params(name, taken)
            }
            ItemKind::ExternFn { name, params: taken, .. } => params(name, taken),
            _ => Ok(()),
        }
    }

    /// A call of the language's function `name`, where a function of the module, or a variable that holds one,
    /// has that name too: `(name)(x)` calls that.
    fn refuse_a_call_of_two(&self, mod_id: ModuleId, span: Span, name: &str, scopes: &[HashMap<String, LocalVar>]) -> Result<(), Diagnostic> {
        let calls = |ty: &Ty| matches!(ty.base(), Ty::Fn { .. });
        let own = match Self::lookup_var(scopes, name) {
            Some(held) => calls(&held.ty),
            None => match self.mod_envs[mod_id].symbols.get(name) {
                Some(Symbol::Global(_, ty)) => calls(ty),
                Some(Symbol::Type(_) | Symbol::GenericType { .. }) | None => false,
                Some(_) => true,
            },
        };
        if own {
            return Err(self.err(mod_id, span, format!("`{name}` here is the language's, and not the `{name}` this module has: give that one another name")));
        }
        Ok(())
    }

    /// `_` names nothing, so it may stand any number of times.
    fn refuse_repeated<'a>(&self, mod_id: ModuleId, of: &str, what: &str, names: impl Iterator<Item = (&'a String, Span)>) -> Result<(), Diagnostic> {
        let mut seen: HashSet<&str> = HashSet::default();
        for (name, span) in names {
            if name != "_" && !seen.insert(name) {
                return Err(self.err(mod_id, span, has_already(of, what, name)));
            }
        }
        Ok(())
    }

    fn validate_method_receiver_type(&self, mod_id: ModuleId, name: &str, span: Span) -> Result<(), Diagnostic> {
        if let Some((ty_name, method)) = name.split_once('.') {
            // Calls look for a method beside its type, so one declared elsewhere would not be found.
            if let Some((home, ..)) = self.program.modules[mod_id].imported_symbols.get(ty_name) {
                return Err(self.err(
                    mod_id,
                    span,
                    format!("the methods of `{ty_name}` are declared in its own module, `{}`; a function `{method}` that takes a `{ty_name}` or a pointer to one first is called `x.{method}()` as well", self.mod_envs[*home].name),
                ));
            }
            match self.mod_envs[mod_id].symbols.get(ty_name) {
                Some(Symbol::Type(ty)) => {
                    if let Ty::Union(uid) = ty.base()
                        && self.types.unions[*uid].variants.iter().any(|v| v.name == method)
                    {
                        return Err(self.err(mod_id, span, has_already(ty_name, "variant", method)));
                    }
                }
                Some(Symbol::GenericType { mod_id: of, name: tmpl }) => {
                    if let Some(TypeTemplate { body: TypeDefBody::Union(variants, _), .. }) = self.type_templates.get(&(*of, tmpl.clone()))
                        && variants.iter().any(|v| v.name == method)
                    {
                        return Err(self.err(mod_id, span, has_already(ty_name, "variant", method)));
                    }
                }
                _ => {
                    return Err(self.err(
                        mod_id,
                        span,
                        format!("unknown receiver type '{ty_name}' for method '{name}'{}", did_you_mean(ty_name, self.types_here(mod_id))),
                    ));
                }
            }
        }
        Ok(())
    }

    /// The lowest and highest value a bit field of `w` bits holds.
    fn bit_limits(ty: &Ty, w: u32) -> (i128, i128) {
        if *ty.base() == Ty::Bool {
            (0, 1)
        } else if ty.is_signed() {
            (-(1i128 << (w - 1)), (1i128 << (w - 1)) - 1)
        } else {
            (0, (1i128 << w) - 1)
        }
    }

    /// Refuse a constant that does not fit in bit field `name`, of type `ty` and `w` bits.
    fn refuse_bits(&self, mod_id: ModuleId, span: Span, name: &str, ty: &Ty, w: u32, value: &TypedExpr) -> Result<(), Diagnostic> {
        let TypedExprKind::Int(v) = value.kind else { return Ok(()) };
        let (lo, hi) = Self::bit_limits(ty, w);
        let v = if ty.is_signed() { v as i128 } else { v as u64 as i128 };
        if ty.is_int() && (v < lo || v > hi) {
            return Err(self.err(mod_id, span, format!("{v} does not fit in bit field '{name}', which holds {lo} to {hi} ({w} bits)")));
        }
        Ok(())
    }

    /// What stops a `--debug` build, and a constant in any build, where `value`, a local, does not fit
    /// in the bit field; nothing for a field that holds all of its type.
    fn stop_unless_bits_fit(&self, mod_id: ModuleId, span: Span, name: &str, ty: &Ty, w: u32, value: &TypedExpr) -> Option<TypedStmt> {
        use crate::typed_ast::{bit_binary, bit_literal, bit_unit_bits};
        if !ty.is_int() || w >= bit_unit_bits(ty) {
            return None;
        }
        let (lo, hi) = Self::bit_limits(ty, w);
        let v = || value.clone();
        let mut fits = bit_binary(BinaryOp::Le, v(), bit_literal(ty, hi as u64));
        if ty.is_signed() {
            fits = bit_binary(BinaryOp::And, bit_binary(BinaryOp::Ge, v(), bit_literal(ty, lo as i64 as u64)), fits);
        }
        let file = &self.mod_envs[mod_id].file_name;
        let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
        let stop = TypedStmt::If {
            cond: Box::new(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(fits) }, at: NOWHERE }),
            then_block: TypedBlock::made(vec![TypedStmt::Panic {
                msg: None,
                text: format!("panic at {file}:{}: the value does not fit in bit field '{name}', which holds {lo} to {hi} ({w} bits)\n", span.line()),
            }]),
            else_block: None,
        };
        Some(TypedStmt::If {
            cond: Box::new(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Intrinsic { op: crate::builtins::Intrinsic::Checked, args: vec![] }, at: NOWHERE }),
            then_block: TypedBlock::made(vec![stop]),
            else_block: None,
        })
    }

    /// `r.flags op= v` for a bit field: a read, change and write of its unit, through the
    /// record's address taken once. A constant that does not fit is an error; in a `--debug`
    /// build any value that does not fit stops the program.
    fn bit_field_assign(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        name: &str,
        target: TypedExpr,
        op: AssignOp,
        value: TypedExpr,
    ) -> Result<TypedStmt, Diagnostic> {
        use crate::typed_ast::{bit_binary, bit_field_value, bit_literal, bit_unit_bits, bit_unit_ty};
        let fty = target.ty.clone();
        let TypedExprKind::BitField { base, offset, is_ptr_auto_deref, shift, width } = target.kind else {
            unreachable!("a bit field")
        };
        let total = bit_unit_bits(&fty);
        let unit_ty = bit_unit_ty(&fty);
        let w = width as u32;
        if op == AssignOp::Assign {
            self.refuse_bits(mod_id, span, name, &fty, w, &value)?;
        }
        let k = span.start();
        let rec_ptr = if is_ptr_auto_deref {
            *base
        } else {
            TypedExpr { ty: Ty::Ptr(Box::new(base.ty.clone())), kind: TypedExprKind::AddrOf(base), at: NOWHERE }
        };
        let ptr_ty = rec_ptr.ty.clone();
        let p_name = format!("bitrec#{k}");
        let v_name = format!("bitval#{k}");
        let p = || TypedExpr { ty: ptr_ty.clone(), kind: TypedExprKind::Local(p_name.clone()), at: NOWHERE };
        let unit = || TypedExpr {
            ty: unit_ty.clone(),
            kind: TypedExprKind::Field { base: Box::new(p()), offset, is_ptr_auto_deref: true },
            at: NOWHERE,
        };
        let mut stmts = vec![TypedStmt::Let { name: p_name.clone(), ty: ptr_ty.clone(), init: rec_ptr, fixed: false }];
        let new_value = match compound_binary_op(op) {
            None => value,
            Some(bop) => {
                let wrapping = matches!(op, AssignOp::AddWrapAssign | AssignOp::SubWrapAssign | AssignOp::MulWrapAssign);
                let current = bit_field_value(unit(), &fty, shift, width);
                TypedExpr {
                    ty: fty.clone(),
                    kind: TypedExprKind::Binary { op: bop, wrapping, line: span.line(), left: Box::new(current), right: Box::new(value) },
                    at: NOWHERE,
                }
            }
        };
        stmts.push(TypedStmt::Let { name: v_name.clone(), ty: fty.clone(), init: new_value, fixed: false });
        let v = || TypedExpr { ty: fty.clone(), kind: TypedExprKind::Local(v_name.clone()), at: NOWHERE };
        stmts.extend(self.stop_unless_bits_fit(mod_id, span, name, &fty, w, &v()));
        let as_unit = if *fty.base() == Ty::Bool {
            TypedExpr { ty: unit_ty.clone(), kind: TypedExprKind::Cast { expr: Box::new(v()), target_ty: unit_ty.clone() }, at: NOWHERE }
        } else {
            v()
        };
        let field_mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
        let masked = if w < total { bit_binary(BinaryOp::BitAnd, as_unit, bit_literal(&unit_ty, field_mask)) } else { as_unit };
        let placed = if shift > 0 { bit_binary(BinaryOp::Shl, masked, bit_literal(&unit_ty, shift as u64)) } else { masked };
        let keep = !(field_mask << shift);
        let kept = bit_binary(BinaryOp::BitAnd, unit(), bit_literal(&unit_ty, keep));
        stmts.push(TypedStmt::Assign {
            target: Box::new(unit()),
            op: AssignOp::Assign,
            value: bit_binary(BinaryOp::BitOr, kept, placed),
            line: span.line(),
        });
        Ok(TypedStmt::Block(TypedBlock::made(stmts)))
    }

    /// A record literal's fields as (offset, value): the bit fields that share a unit become
    /// one value for it, each masked and shifted into place.
    fn pack_bit_fields(fields: Vec<(StructField, TypedExpr)>) -> Vec<(usize, TypedExpr)> {
        use crate::typed_ast::{bit_binary, bit_literal, bit_unit_bits, bit_unit_ty};
        let mut out: Vec<(usize, TypedExpr)> = Vec::with_capacity(fields.len());
        let mut units: Vec<(usize, TypedExpr)> = Vec::new();
        for (sf, value) in fields {
            let Some((shift, width)) = sf.bits else {
                out.push((sf.offset, value));
                continue;
            };
            let unit_ty = bit_unit_ty(&sf.ty);
            let as_unit = if *sf.ty.base() == Ty::Bool {
                TypedExpr { ty: unit_ty.clone(), kind: TypedExprKind::Cast { expr: Box::new(value), target_ty: unit_ty.clone() }, at: NOWHERE }
            } else {
                value
            };
            let w = width as u32;
            let masked = if w < bit_unit_bits(&sf.ty) {
                bit_binary(BinaryOp::BitAnd, as_unit, bit_literal(&unit_ty, (1u64 << w) - 1))
            } else {
                as_unit
            };
            let placed = if shift > 0 { bit_binary(BinaryOp::Shl, masked, bit_literal(&unit_ty, shift as u64)) } else { masked };
            match units.iter_mut().find(|(at, _)| *at == sf.offset) {
                Some((_, acc)) => {
                    let prev = std::mem::replace(acc, bit_literal(&unit_ty, 0));
                    *acc = bit_binary(BinaryOp::BitOr, prev, placed);
                }
                None => units.push((sf.offset, placed)),
            }
        }
        out.extend(units);
        out
    }

    /// A read of field `f` of the record `base` holds (or points at, when `through_ptr`).
    fn field_read(base: TypedExpr, f: &StructField, through_ptr: bool) -> TypedExpr {
        let kind = match f.bits {
            Some((shift, width)) => TypedExprKind::BitField {
                base: Box::new(base),
                offset: f.offset,
                is_ptr_auto_deref: through_ptr,
                shift,
                width,
            },
            None => TypedExprKind::Field { base: Box::new(base), offset: f.offset, is_ptr_auto_deref: through_ptr },
        };
        TypedExpr { ty: f.ty.clone(), kind, at: NOWHERE }
    }

    /// Whether the type has a method `name` (`fn Type.name`) that this module can call.
    fn has_method(&self, mod_id: ModuleId, ty: &Ty, name: &str) -> bool {
        let Some(base) = self.type_base_name(ty) else { return false };
        self.beside_type(mod_id, self.type_origin.get(ty).copied(), &format!("{base}.{name}")).is_some()
    }

    /// What `key` names for code in `mod_id` that has a value of a type from the module `origin`:
    /// what that module gives others, or, where both are one file's, what `mod_id` itself sees. A type
    /// of a file's tests reaches other code only through a generic function made for it, which then
    /// sees what the tests declare, as it would see a caller's own `up` items (BUG 430).
    fn beside_type(&self, mod_id: ModuleId, origin: Option<ModuleId>, key: &str) -> Option<(ModuleId, &Symbol)> {
        let (from, found) = match origin {
            Some(om) if self.program.modules[om].tests_of.is_some() => (om, self.mod_envs[om].symbols.get(key)),
            Some(om) if !self.same_home(om, mod_id) => (om, self.mod_envs[om].up_exports.get(key)),
            _ => (mod_id, self.mod_envs[mod_id].symbols.get(key)),
        };
        found.map(|s| (from, s))
    }

    /// Refuse the type's own method `key`, not found by [`Self::beside_type`], where it is declared
    /// further down: a function of its name that is no method is never what is meant (BUG 693).
    fn not_below(&self, mod_id: ModuleId, origin: Option<ModuleId>, key: &str, span: Span) -> Result<(), Diagnostic> {
        let here = origin.is_none_or(|om| self.program.modules[om].tests_of.is_none() && self.same_home(om, mod_id));
        if here && self.mod_envs[mod_id].all_declared_names.contains_key(key) {
            self.lookup_local_symbol(mod_id, key, span)?;
        }
        Ok(())
    }

    fn promised_method(&self, ty: &Ty, name: &str) -> Option<FnId> {
        self.promised.iter().find(|(of, m, _)| of == ty && m == name).map(|p| p.2)
    }

    fn type_base_name(&self, ty: &Ty) -> Option<&str> {
        match ty {
            Ty::Struct(sid) => {
                let full = self.types.structs[*sid].name.as_str();
                Some(full.split('[').next().unwrap_or(full))
            }
            Ty::Union(uid) => {
                let full = self.types.unions[*uid].name.as_str();
                Some(full.split('[').next().unwrap_or(full))
            }
            Ty::Distinct(id, _) => {
                let full = self.types.distincts[*id].as_str();
                Some(full.split('[').next().unwrap_or(full))
            }
            Ty::Interface(id) => {
                let full = self.types.interfaces[*id].name.as_str();
                Some(full.split('[').next().unwrap_or(full))
            }
            _ => None,
        }
    }

    /// The binding an assignment target writes into by name, if that binding is immutable:
    /// a `let` local or parameter, or a module-level `let`. Fields and array elements are
    /// followed to their root; anything reached through a pointer or slice is not a binding.
    fn immutable_assignment_root(&self, te: &TypedExpr, scopes: &[HashMap<String, LocalVar>]) -> Option<String> {
        match &te.kind {
            TypedExprKind::Local(name) => Self::lookup_var(scopes, name)
                .is_some_and(|lv| !lv.mutable)
                .then(|| name.clone()),
            TypedExprKind::Global(gid) => {
                let g = &self.globals[*gid];
                // Stored as `m{module}_{name}`; report the source name.
                (!g.mutable).then(|| g.name.split_once('_').map_or(g.name.clone(), |(_, n)| n.to_string()))
            }
            TypedExprKind::Field {
                base,
                is_ptr_auto_deref: false,
                ..
            }
            | TypedExprKind::BitField {
                base,
                is_ptr_auto_deref: false,
                ..
            } => self.immutable_assignment_root(base, scopes),
            TypedExprKind::Index { base, .. } if matches!(base.ty.base(), Ty::Array { .. }) => {
                self.immutable_assignment_root(base, scopes)
            }
            _ => None,
        }
    }

    /// What to say of an assignment to the `let` called `name`, or to a part of it.
    fn not_assigned(name: &str, whole: bool, scopes: &[HashMap<String, LocalVar>]) -> String {
        let part = if whole { "" } else { "part of " };
        if name.starts_with("fixed$") {
            return format!("cannot assign to {part}what `$` fixes into the program, which is only read; a `var` given it is a copy to write");
        }
        match Self::lookup_var(scopes, name).map_or(Origin::Named, |v| v.origin) {
            Origin::Arm => format!("cannot assign to {part}'{name}', which a pattern binds; write `&{name}` in the pattern to have a pointer to the part, and write through that, or give a `var` the value"),
            Origin::Item => format!("cannot assign to {part}`{name}`: it is a loop's copy of an item; loop over `&{name}` to change the item"),
            Origin::ItemPlace => format!("cannot assign to {part}`{name}`: it points to the item; `{name}.*` is the item"),
            Origin::Given => format!("cannot assign to {part}`{name}`, which the loop is given each turn; give a `var` the value to change it"),
            Origin::Count => format!("cannot assign to `{name}`, which the loop counts by; give a `var` the value to change it, or count by hand with `loop cond`"),
            Origin::Named => format!("cannot assign to {part}immutable binding '{name}'; declare it with 'var'"),
        }
    }

    /// Whether `te` is one byte of a text, `s[i]` of a `str` or of a type made from one.
    fn byte_of_text(te: &TypedExpr) -> bool {
        matches!(&te.kind, TypedExprKind::Index { base, .. } if Self::is_text(&base.ty))
    }

    /// Whether `ty` is `str`, or made from it.
    fn is_text(mut ty: &Ty) -> bool {
        while let Ty::Distinct(id, made_from) = ty {
            if *id == STR {
                return true;
            }
            ty = made_from;
        }
        false
    }

    fn lvalue_root_local(te: &TypedExpr) -> Option<&str> {
        match &te.kind {
            TypedExprKind::Local(name) => Some(name.as_str()),
            TypedExprKind::Field {
                base,
                is_ptr_auto_deref: false,
                ..
            }
            | TypedExprKind::BitField {
                base,
                is_ptr_auto_deref: false,
                ..
            } => Self::lvalue_root_local(base),
            TypedExprKind::Index { base, .. } if matches!(base.ty.base(), Ty::Array { .. }) => {
                Self::lvalue_root_local(base)
            }
            _ => None,
        }
    }

    fn local_escape_name(te: &TypedExpr) -> Option<&str> {
        match &te.kind {
            TypedExprKind::AddrOf(inner) => Self::lvalue_root_local(inner),
            TypedExprKind::SliceExpr { base, .. } if matches!(base.ty.base(), Ty::Array { .. }) => {
                Self::lvalue_root_local(base)
            }
            TypedExprKind::Cast { expr, .. } if te.ty.is_ptr() => {
                Self::local_escape_name(expr)
            }
            TypedExprKind::SlicePtr(row) => Self::local_escape_name(row),
            TypedExprKind::Ok(Some(inner)) | TypedExprKind::Err(inner) => Self::local_escape_name(inner),
            TypedExprKind::IfExpr {
                then_expr,
                else_expr,
                ..
            } => Self::local_escape_name(then_expr).or_else(|| Self::local_escape_name(else_expr)),
            TypedExprKind::MatchExpr { arms, .. } => arms.iter().find_map(|a| Self::local_escape_name(&a.body)),
            TypedExprKind::Block { value, .. } => Self::local_escape_name(value),
            _ => None,
        }
    }

    fn ensure_unique_symbol(&self, mod_id: ModuleId, name: &str, span: Span) -> Result<(), Diagnostic> {
        if self.mod_envs[mod_id].symbols.contains_key(name) {
            return Err(self.err(
                mod_id,
                span,
                format!("duplicate definition of '{name}' in module"),
            ));
        }
        Ok(())
    }

    fn register_symbol(&mut self, mod_id: ModuleId, name: String, sym: Symbol, vis: Visibility) {
        self.mod_envs[mod_id].symbols.insert(name.clone(), sym.clone());
        if vis == Visibility::Up {
            self.mod_envs[mod_id].up_exports.insert(name, sym);
        }
    }

    fn intern_tuple_struct(&mut self, elem_tys: Vec<Ty>) -> StructId {
        if let Some(&sid) = self.tuple_structs.get(&elem_tys) {
            return sid;
        }
        let names_tys: Vec<(String, Ty)> = elem_tys
            .iter()
            .enumerate()
            .map(|(i, t)| (i.to_string(), t.clone()))
            .collect();
        let (layout_fields, size, align) = self.types.compute_struct_layout(&names_tys, false);
        let disp: Vec<String> = elem_tys.iter().map(|t| self.types.display_ty(t)).collect();
        let id = self.types.structs.len();
        self.types.structs.push(StructDef {
            id,
            overlay: false,
            name: format!("({})", disp.join(", ")),
            fields: layout_fields,
            size,
            align,
            asked_align: 1,
        });
        self.tuple_structs.insert(elem_tys, id);
        id
    }

    /// Two imports name the same thing. The same DLL function declared in two modules counts
    /// as one import even though each declaration has its own extern id.
    fn same_symbol(&self, a: &Symbol, b: &Symbol) -> bool {
        match (a, b) {
            (Symbol::Extern(x), Symbol::Extern(y)) => {
                let (ex, ey) = (&self.externs[*x], &self.externs[*y]);
                x == y
                    || (ex.dll.eq_ignore_ascii_case(&ey.dll)
                        && ex.name == ey.name
                        && ex.params == ey.params
                        && ex.ret == ey.ret
                        && ex.variadic == ey.variadic
                        && ex.data == ey.data)
            }
            _ => a == b,
        }
    }

    fn lookup_up_export(
        &self,
        caller_mod: ModuleId,
        target_mod: ModuleId,
        name: &str,
        span: Span,
    ) -> Result<Symbol, Diagnostic> {
        if let Some(sym) = self.mod_envs[target_mod].up_exports.get(name) {
            return Ok(sym.clone());
        }
        if self.mod_envs[target_mod].symbols.contains_key(name) {
            return Err(self.err(
                caller_mod,
                span,
                format!(
                    "symbol '{}' in module '{}' is local (not lifted with 'up'); Strata enforces bottom-up visibility",
                    name, self.program.modules[target_mod].name
                ),
            ));
        }
        let hint = did_you_mean(
            name,
            self.mod_envs[target_mod].up_exports.keys().map(|s| s.as_str()),
        );
        Err(self.err(
            caller_mod,
            span,
            format!(
                "symbol '{}' not found in module '{}'{}",
                name, self.program.modules[target_mod].name, hint
            ),
        ))
    }

    /// Refuse a field or payload of type `ty` that holds, by value, a record or union whose
    /// fields are still being resolved: that type would contain itself without end. A finished
    /// record was checked when it was built, so only arrays, optionals, error unions and tuples
    /// (which are built on the spot) are looked into.
    fn refuse_holding_itself(&self, mod_id: ModuleId, ty: &Ty, what: &str, span: Span) -> Result<(), Diagnostic> {
        fn held(sema: &Sema, ty: &Ty) -> Option<Ty> {
            match ty {
                Ty::Struct(_) | Ty::Union(_) if sema.laying_out.iter().any(|(t, _)| t == ty) => Some(ty.clone()),
                Ty::Struct(id) if sema.types.structs[*id].name.starts_with('(') => {
                    sema.types.structs[*id].fields.iter().find_map(|f| held(sema, &f.ty))
                }
                Ty::Array { elem: t, .. } | Ty::Optional(t) | Ty::Distinct(_, t) => held(sema, t),
                Ty::ErrorUnion { ok, err } => held(sema, ok).or_else(|| held(sema, err)),
                _ => None,
            }
        }
        match held(self, ty) {
            Some(inner) => {
                let name = self.types.display_ty(&inner);
                // `next: ?Node`, where a list's link is meant.
                let through = if *ty == Ty::Optional(Box::new(inner)) { "?*" } else { "*" };
                Err(self.err(
                    mod_id,
                    span,
                    format!("{what} holds `{name}` by value inside `{name}` itself, so it would never end; hold it through a pointer (`{through}{name}`)"),
                ))
            }
            None => Ok(()),
        }
    }

    /// Refuse a value of type `ty`, or what is made for that type, where the type, or one it holds by
    /// value, is not laid out yet: its size, its fields and what `==` compares are not known, and
    /// what was made of a guess would stay so.
    fn refuse_unfinished(&self, mod_id: ModuleId, ty: &Ty, span: Span) -> Result<(), Diagnostic> {
        fn held<'t>(sema: &Sema, ty: &'t Ty) -> Option<&'t Ty> {
            match ty {
                Ty::Struct(_) | Ty::Union(_) | Ty::Interface(_) => sema.unfinished.contains(ty).then_some(ty),
                Ty::Array { elem: t, .. } | Ty::Optional(t) | Ty::Distinct(_, t) => held(sema, t),
                Ty::ErrorUnion { ok, err } => held(sema, ok).or_else(|| held(sema, err)),
                _ => None,
            }
        }
        if self.unfinished.is_empty() {
            return Ok(());
        }
        match held(self, ty) {
            Some(early) => {
                let name = self.types.display_ty(early);
                // Inside itself there is no place further down to move the use to.
                if let Some((_, what)) = self.laying_out.iter().find(|(t, _)| t == early) {
                    return Err(self.err(mod_id, span, format!("{what} holds `{name}` by value or needs its size inside `{name}` itself, where that is not known yet; hold it through a pointer (`*{name}`)")));
                }
                Err(self.err(mod_id, span, format!("cannot use '{name}' by value before its definition: only '*{name}', '^{name}' and '[]{name}' can be passed on until then (define '{name}' first)")))
            }
            None => Ok(()),
        }
    }

    /// The array type `[len]elem`, refused if it would take more than `MAX_TYPE_SIZE` bytes.
    fn array_ty(&self, mod_id: ModuleId, elem: Ty, len: usize, span: Span) -> Result<Ty, Diagnostic> {
        let bytes = self.types.size_of(&elem).checked_mul(len);
        if bytes.is_none_or(|b| b > MAX_TYPE_SIZE) {
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "`[{len}]{}` would take {}; a value can be at most 2 GiB (2,147,483,647 bytes)",
                    self.types.display_ty(&elem),
                    bytes.map_or("more than 2^64 bytes".to_string(), |b| format!("{b} bytes")),
                ),
            ));
        }
        Ok(Ty::Array { elem: Box::new(elem), len })
    }

    /// Refuse a record, union, tuple or error union that takes more than `MAX_TYPE_SIZE` bytes.
    fn refuse_oversized(&self, mod_id: ModuleId, ty: &Ty, span: Span) -> Result<(), Diagnostic> {
        let bytes = self.types.size_of(ty);
        if bytes > MAX_TYPE_SIZE {
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "`{}` would take {bytes} bytes; a value can be at most 2 GiB (2,147,483,647 bytes)",
                    self.types.display_ty(ty)
                ),
            ));
        }
        Ok(())
    }

    /// The value of each variant of a choice, and the bytes and sign of its tag. Variants with
    /// no written value count on from the one before (the first from 0). Only a choice whose
    /// variants carry nothing may give values or an integer type to hold them; with a written
    /// type the values must fit it, and without one the tag is as small as holds them all.
    fn choice_values(
        &mut self,
        mod_id: ModuleId,
        name: &str,
        variants: &[VariantDef],
        tag_te: Option<&TypeExpr>,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<(Vec<i64>, usize, bool), Diagnostic> {
        // The text each is known by, its name where it was given none, is its own.
        let mut texts: HashMap<String, &VariantDef> = HashMap::default();
        for v in variants {
            if let Some(other) = texts.insert(v.text.clone().unwrap_or_else(|| byte_text(&v.name)), v)
                && (v.text.is_some() || other.text.is_some())
            {
                return Err(self.err(mod_id, v.span, format!("`{}` and `{}` have the same text, so neither could be told by it", other.name, v.name)));
            }
        }
        let span = variants.first().map(|v| v.span).unwrap_or_default();
        let written = match tag_te {
            Some(te) => {
                let ty = self.resolve_type(mod_id, te, type_subst)?;
                if !ty.is_int() {
                    return Err(self.err(mod_id, span, format!("the values of `{name}` are held in an integer type, not {}: `type {name}: u32 = | A = 1`", self.types.display_ty(&ty))));
                }
                Some(ty)
            }
            None => None,
        };
        let numbered = written.is_some() || variants.iter().any(|v| v.value.is_some());
        if numbered && let Some(v) = variants.iter().find(|v| !v.payload.is_empty()) {
            return Err(self.err(mod_id, v.span, format!("`{name}` gives its variants values, so none may carry a value of its own, as `{}` does", v.name)));
        }
        if !numbered {
            return Ok(((0..variants.len() as i64).collect(), tag_bytes_for(variants.len()), false));
        }
        let mut tags: Vec<i128> = Vec::with_capacity(variants.len());
        // The value an unwritten one counts on to. None after the last value there is (BUG 197: it
        // wrapped around to the smallest).
        let mut next: Option<i128> = Some(0);
        let past_signed = |value: i128| value > i64::MAX as i128;
        for (i, v) in variants.iter().enumerate() {
            let value = match (v.value, next) {
                (Some(value), _) => value,
                (None, Some(value)) => value,
                (None, None) => {
                    let what = written.as_ref().map_or(if past_signed(tags[i - 1]) { "u64" } else { "i64" }.to_string(), |ty| self.types.display_ty(ty));
                    return Err(self.err(
                        mod_id,
                        v.span,
                        format!("`{}` would have the value after `{}`'s, which does not fit `{what}`: give it one", v.name, variants[i - 1].name),
                    ));
                }
            };
            if let Some(other) = variants.iter().zip(&tags).find(|(_, t)| **t == value).map(|(o, _)| o) {
                return Err(self.err(mod_id, v.span, format!("`{}` has the value {value}, as `{}` already does", v.name, other.name)));
            }
            tags.push(value);
            let last = if past_signed(value) || written.as_ref().is_some_and(|ty| *ty.base() == Ty::U64) { u64::MAX as i128 } else { i64::MAX as i128 };
            next = (value < last).then_some(value + 1);
        }
        // A `u64` above the signed range is kept from here on as its bits.
        let kept = |tags: &[i128]| tags.iter().map(|&t| t as i64).collect::<Vec<i64>>();
        if let Some(ty) = written {
            let (min, max) = Self::int_limits(&ty).unwrap_or((i64::MIN as i128, i64::MAX as i128));
            for (v, &value) in variants.iter().zip(&tags) {
                if value < min || value > max {
                    return Err(self.err(mod_id, v.span, format!("the value {value} of `{}` does not fit `{}`", v.name, self.types.display_ty(&ty))));
                }
            }
            return Ok((kept(&tags), self.types.size_of(&ty), ty.is_signed()));
        }
        let signed = tags.iter().any(|&t| t < 0);
        let fits = |bytes: u32| {
            let (least, most) = if signed { (-(1i128 << (bytes * 8 - 1)), 1i128 << (bytes * 8 - 1)) } else { (0, 1i128 << (bytes * 8)) };
            tags.iter().all(|&t| t >= least && t < most)
        };
        let Some(bytes) = [1u32, 2, 4, 8].into_iter().find(|&b| fits(b)) else {
            let over = tags.iter().position(|&t| past_signed(t)).unwrap_or(0);
            return Err(self.err(mod_id, variants[over].span, format!("no integer type holds both the value {} of `{}` and the negative ones of `{name}`", tags[over], variants[over].name)));
        };
        Ok((kept(&tags), bytes as usize, signed))
    }

    /// `Easing.count`: how many variants a choice has, unless one of them is called `count`.
    fn choice_count(&self, uid: UnionId, name: &str) -> Option<i128> {
        let u = &self.types.unions[uid];
        (name == "count" && !u.variants.iter().any(|v| v.name == "count")).then_some(u.variants.len() as i128)
    }

    /// The choice that `written.variant` makes a value of, where `written` is the generic choice `of`:
    /// its types are those of what is expected here. `None` where it has no such variant and nothing
    /// says that one is meant.
    fn variant_of_generic(&self, mod_id: ModuleId, span: Span, written: &str, of: (ModuleId, &str), variant: &str, expected: Option<&Ty>) -> Result<Option<UnionId>, Diagnostic> {
        let Some(meant) = self.generic_meant(of.0, of.1) else { return Ok(None) };
        let Some(TypeTemplate { body: TypeDefBody::Union(variants, _), type_params }) = self.type_templates.get(&(meant.0, meant.1.to_string())) else {
            return Ok(None);
        };
        // A `T` is accepted where a `?T` is expected.
        let wanted = expected.map(|t| if let Ty::Optional(held) = t { held } else { t });
        match wanted {
            Some(ty @ Ty::Union(uid)) if self.is_made_from(ty, of.0, of.1) => Ok(Some(*uid)),
            _ if !variants.iter().any(|v| v.name == variant) => Ok(None),
            Some(ty) => {
                let from = match self.made_from.get(ty) {
                    Some((m, n)) if n == meant.1 => format!(" of module `{}`; this one is of module `{}`", self.mod_envs[*m].name, self.mod_envs[meant.0].name),
                    _ => String::new(),
                };
                Err(self.err(mod_id, span, format!("`{written}.{variant}` is a variant of `{written}`, and what is wanted here is `{}`{from}", self.types.display_ty(ty))))
            }
            None => {
                let params: Vec<&str> = type_params.iter().map(|t| t.name.as_str()).collect();
                Err(self.err(mod_id, span, format!(
                    "nothing here says which `{written}[{}]` this is: write its type, as in `let x: {written}[...] = {written}.{variant}{}`",
                    params.join(", "),
                    if variants.iter().any(|v| v.name == variant && !v.payload.is_empty()) { "(...)" } else { "" },
                )))
            }
        }
    }

    /// The type of a record literal that names a generic type, `Box { v: 4 }`, where what is expected is
    /// made from that type, and else what to say of it. `None` where the name is no generic type's.
    fn record_wanted(&self, mod_id: ModuleId, written: &TypeExpr, expected: Option<&Ty>) -> Option<Result<Ty, String>> {
        let TypeExprKind::Named { module, name, .. } = &written.kind else { return None };
        let (at, generic) = self.generic_named(mod_id, module.as_deref(), name)?;
        // A `T` is accepted where a `?T` is expected.
        let wanted = expected.map(|t| if let Ty::Optional(held) = t { held } else { t });
        Some(match wanted {
            Some(ty @ Ty::Struct(_)) if self.is_made_from(ty, at, generic) => Ok(ty.clone()),
            _ => {
                let params: Vec<&str> = self.type_templates[&(at, generic.to_string())].type_params.iter().map(|t| t.name.as_str()).collect();
                let whole = module.as_ref().map_or(name.clone(), |m| format!("{m}.{name}"));
                Err(format!("nothing here says which `{whole}[{}]` this is: write its type, `{whole}[...] {{ ... }}`", params.join(", ")))
            }
        })
    }

    /// The choice a type parameter stands for in this instance, where `base` is its name and no
    /// variable has taken it: `T.count` and `T.parse(s)` in a generic function.
    fn choice_param(&self, base: &Expr, scopes: &[HashMap<String, LocalVar>], type_subst: &HashMap<String, Ty>) -> Option<Ty> {
        let ExprKind::Ident(name) = &base.kind else { return None };
        if Self::lookup_var(scopes, name).is_some() {
            return None;
        }
        type_subst.get(name).filter(|t| !matches!(t, Ty::Value(..))).cloned()
    }

    /// What to say of `T.x` where `T` is a type parameter, which has only what the language gives a choice.
    fn not_on_a_param(&self, mod_id: ModuleId, span: Span, base: &Expr, name: &str, ty: &Ty) -> Diagnostic {
        let ExprKind::Ident(param) = &base.kind else { unreachable!("a type parameter is a name") };
        let is = self.types.display_ty(ty);
        let why = if matches!(ty, Ty::Union(_)) {
            format!("through a type parameter a choice has `{param}.count`, `{param}.from(n)`, `{param}.parse(s)` and `loop v in {param}`, and no `{param}.{name}`")
        } else {
            format!("through a type parameter only a choice has functions, and `{param}` is `{is}` here: give the function itself, as `f: fn() -> {param}`")
        };
        self.err(mod_id, span, why)
    }

    /// The type `e` names where it is written as a value would be, `Level`, `mod.Level` or a type
    /// parameter: what `loop l in Level` walks. `None` for a value.
    fn type_written(&self, mod_id: ModuleId, e: &Expr, scopes: &[HashMap<String, LocalVar>], type_subst: &HashMap<String, Ty>) -> Option<Ty> {
        if let Some(ty) = self.choice_param(e, scopes, type_subst) {
            return Some(ty);
        }
        let sym = match &e.kind {
            ExprKind::Ident(name) if Self::lookup_var(scopes, name).is_none() => self.lookup_local_symbol(mod_id, name, e.span).ok()?,
            ExprKind::Field { base, name } => {
                let ExprKind::Ident(module) = &base.kind else { return None };
                if Self::lookup_var(scopes, module).is_some() {
                    return None;
                }
                let target = *self.mod_envs[mod_id].imports.get(module)?;
                self.lookup_up_export(mod_id, target, name, e.span).ok()?
            }
            _ => return None,
        };
        match sym {
            Symbol::Type(ty) => Some(ty),
            _ => None,
        }
    }

    /// Whether `uid` is a choice whose variants carry nothing: one that is a list of names.
    fn is_plain_choice(&self, uid: UnionId) -> bool {
        self.types.unions[uid].variants.iter().all(|v| v.payload_tys.is_empty())
    }

    /// `Easing.from(n)` and `Easing.parse(s)` on a choice, when the call names one of them and no
    /// variant is called so; `None` for any other name.
    #[allow(clippy::too_many_arguments)]
    fn check_choice_call(
        &mut self,
        mod_id: ModuleId,
        uid: UnionId,
        name: &str,
        args: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Option<Result<TypedExpr, Diagnostic>> {
        if self.types.unions[uid].variants.iter().any(|v| v.name == name) {
            return None;
        }
        let cname = self.types.unions[uid].name.clone();
        match name {
            "from" | "parse" if !self.is_plain_choice(uid) => {
                let what = if name == "from" { "number" } else { "text" };
                Some(Err(self.err(mod_id, span, format!("`{cname}.{name}` gives a variant for a {what}, so it is for a choice whose variants carry nothing"))))
            }
            "from" => Some(self.check_choice_from(mod_id, uid, args, scopes, ret_ty, type_subst, span)),
            "parse" => Some(self.check_choice_parse(mod_id, uid, args, scopes, ret_ty, type_subst, span)),
            "variants" => Some(Err(self.err(mod_id, span, format!("`loop v in {cname} {{ }}` goes through its variants; there is no `{cname}.variants()`")))),
            _ => None,
        }
    }

    /// `Easing.parse(s)`: the variant whose text `s` is, its name where it was given none, or `null`:
    /// a call of a function made once for the choice.
    #[allow(clippy::too_many_arguments)]
    fn check_choice_parse(
        &mut self,
        mod_id: ModuleId,
        uid: UnionId,
        args: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let cname = self.types.unions[uid].name.clone();
        if args.len() != 1 {
            return Err(self.err(mod_id, span, format!("`{cname}.parse` takes one text")));
        }
        let arg = self.check_expr(mod_id, &args[0], None, scopes, ret_ty, type_subst)?;
        if arg.ty != Ty::str_ty() {
            return Err(self.err(mod_id, args[0].span, format!("`{cname}.parse` takes a `str`, not {}", self.types.display_ty(&arg.ty))));
        }
        let want = Ty::Optional(Box::new(Ty::Union(uid)));
        let fn_id = match self.choice_parse_fns.get(&uid) {
            Some(&made) => made,
            None => {
                let made = self.make_choice_parse(mod_id, uid, span)?;
                self.choice_parse_fns.insert(uid, made);
                made
            }
        };
        Ok(TypedExpr { ty: want, kind: TypedExprKind::Call { fn_id, args: vec![arg] }, at: NOWHERE })
    }

    /// The function `Kind.parse` calls: `fn(text: str) -> ?Kind`, a `match` on the text with an arm for
    /// each variant's.
    fn make_choice_parse(&mut self, mod_id: ModuleId, uid: UnionId, span: Span) -> Result<FnId, Diagnostic> {
        const TEXT: &str = "parse#";
        // The choice, by a name no program can write.
        const KIND: &str = "Choice#";
        let ex = |kind: ExprKind| Expr { kind, span };
        let type_subst = &HashMap::from_iter([(KIND.to_string(), Ty::Union(uid))]);
        let returns = |pattern: Pattern, value: ExprKind| {
            let body = Block { stmts: vec![Stmt { kind: StmtKind::Return(Some(ex(value))), span }], span };
            MatchArm { pattern, guard: None, body, span }
        };
        let mut arms: Vec<MatchArm> = self.types.unions[uid]
            .variants
            .iter()
            .map(|v| returns(Pattern::Text(v.text().to_string(), span), ExprKind::Field { base: Box::new(ex(ExprKind::Ident(KIND.to_string()))), name: v.name.clone() }))
            .collect();
        arms.push(returns(Pattern::Wildcard, ExprKind::Null));
        let body = Block { stmts: vec![Stmt { kind: StmtKind::Match { scrutinee: ex(ExprKind::Ident(TEXT.to_string())), arms }, span }], span };
        let ret = Ty::Optional(Box::new(Ty::Union(uid)));
        let fn_id = self.functions.len();
        self.fn_sigs.push((vec![Ty::str_ty()], ret.clone()));
        self.functions.push(TypedFn {
            id: fn_id,
            name: format!("m{mod_id}_choice{uid}_parse{fn_id}"),
            file: self.mod_envs[mod_id].file_name.clone(),
            params: vec![(TEXT.to_string(), Ty::str_ty())],
            ret: ret.clone(),
            body: TypedBlock::made(Vec::new()),
            conv: CallConv::Strata,
            instead: None,
        });
        let mut scopes = vec![HashMap::from_iter([(TEXT.to_string(), LocalVar::new(Ty::str_ty(), false))])];
        let checked = self.with_fresh_fn_context(|sema| sema.check_block(mod_id, &body, &mut scopes, &ret, type_subst, false));
        self.functions[fn_id].body = checked?;
        self.erase_distinct_in(fn_id);
        self.bodies_done.insert(fn_id);
        Ok(fn_id)
    }

    /// A call of the function that gives `choice`'s variant's name, or, for `text`, its text (its
    /// name where it was given none): `fn(tag: i64) -> str`, a look in a table of them all by the
    /// variant's place. One is made for each choice that asks.
    fn choice_word(&mut self, uid: UnionId, text: bool, choice: TypedExpr) -> TypedExpr {
        const TAG: &str = "tag#";
        // Where no variant was given one, the texts are the names.
        let text = text && self.types.unions[uid].variants.iter().any(|v| v.given.is_some());
        let made = self.choice_word_fns.get(&(uid, text)).copied();
        let fn_id = made.unwrap_or_else(|| {
            let variants = &self.types.unions[uid].variants;
            let words: Vec<String> = variants.iter().map(|v| if text { v.text() } else { byte_text(&v.name) }).collect();
            let what = format!("choice{uid}_{}", if text { "text" } else { "name" });
            let whole = |kind: TypedExprKind| TypedExpr { ty: Ty::I64, kind, at: NOWHERE };
            // A variant's place: its tag, from the first's on where they follow one another.
            let first = variants.first().map_or(0, |v| v.tag);
            let tag = whole(TypedExprKind::Local(TAG.to_string()));
            let place = if variants.iter().zip(0..).all(|(v, i)| Some(v.tag) == first.checked_add(i)) {
                match first {
                    0 => tag,
                    _ => whole(TypedExprKind::Binary { op: BinaryOp::Sub, wrapping: true, line: 0, left: Box::new(tag), right: Box::new(whole(TypedExprKind::Int(first))) }),
                }
            } else {
                let mut arms: Vec<TypedMatchExprArm> = variants
                    .iter()
                    .zip(0..)
                    .map(|(v, i)| TypedMatchExprArm { pattern: TypedPattern::Int(v.tag), guard: None, body: whole(TypedExprKind::Int(i)) })
                    .collect();
                if let Some(last) = arms.last_mut() {
                    last.pattern = TypedPattern::Wildcard;
                }
                whole(TypedExprKind::MatchExpr { scrutinee: Box::new(tag), arms })
            };
            // The table: a `str` each, its length written and its pointer given by the linker.
            let ty = Ty::Array { elem: Box::new(Ty::str_ty()), len: words.len() };
            let id = self.globals.len();
            self.globals.push(TypedGlobal {
                id,
                name: format!("{what}s"),
                mutable: false,
                thread_local: false,
                ty: ty.clone(),
                init: crate::comptime::fixed::Init {
                    bytes: Some(words.iter().flat_map(|w| [0, w.chars().count() as u64]).flat_map(u64::to_le_bytes).collect()),
                    strs: words.into_iter().enumerate().map(|(i, w)| (16 * i, w)).collect(),
                    ..Default::default()
                },
                pending: None,
            });
            let table = TypedExpr { ty, kind: TypedExprKind::Global(id), at: NOWHERE };
            let word = TypedExpr { ty: Ty::str_ty(), kind: TypedExprKind::Index { base: Box::new(table), index: Box::new(place) }, at: NOWHERE };
            let fn_id = self.functions.len();
            self.fn_sigs.push((vec![Ty::I64], Ty::str_ty()));
            self.functions.push(TypedFn {
                id: fn_id,
                name: format!("{what}{fn_id}"),
                // The file of the function that first wanted it: it has no lines of its own.
                file: self.functions.last().map(|f| f.file.clone()).unwrap_or_default(),
                params: vec![(TAG.to_string(), Ty::I64)],
                ret: Ty::str_ty(),
                body: TypedBlock::made(vec![TypedStmt::Return(Some(word))]),
                conv: CallConv::Strata,
                instead: None,
            });
            self.bodies_done.insert(fn_id);
            self.choice_word_fns.insert((uid, text), fn_id);
            fn_id
        });
        TypedExpr { ty: Ty::str_ty(), kind: TypedExprKind::Call { fn_id, args: vec![choice_tag(choice)] }, at: NOWHERE }
    }

    /// `loop v in Level { }`: what the loop counts, and the variant at each count, worked out at the
    /// head of its body.
    fn choice_at(&self, uid: UnionId, count: &str) -> TypedExpr {
        let mut arms: Vec<TypedMatchExprArm> = self.types.unions[uid]
            .variants
            .iter()
            .enumerate()
            .map(|(i, v)| TypedMatchExprArm {
                pattern: TypedPattern::Int(i as i64),
                guard: None,
                body: TypedExpr { ty: Ty::Union(uid), kind: TypedExprKind::UnionLit { union_id: uid, tag: v.tag, payloads: Vec::new() }, at: NOWHERE },
            })
            .collect();
        if let Some(last) = arms.last_mut() {
            last.pattern = TypedPattern::Wildcard;
        }
        let at = TypedExpr { ty: Ty::I64, kind: TypedExprKind::Local(count.to_string()), at: NOWHERE };
        TypedExpr { ty: Ty::Union(uid), kind: TypedExprKind::MatchExpr { scrutinee: Box::new(at), arms }, at: NOWHERE }
    }

    /// `Kind.from(n)`: the variant of a choice whose variants carry nothing that has the value
    /// `n`, or `null`: the only way from a number to a variant. Checked as
    /// `match n { 1 => Kind.A, 7 => Kind.B, _ => null }`, the number widened first so that
    /// none is cut down to the choice's size before it is compared.
    #[allow(clippy::too_many_arguments)]
    fn check_choice_from(
        &mut self,
        mod_id: ModuleId,
        uid: UnionId,
        args: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let udef = self.types.unions[uid].clone();
        if args.len() != 1 {
            return Err(self.err(mod_id, span, format!("`{}.from` takes one number", udef.name)));
        }
        let arg = self.check_expr(mod_id, &args[0], None, scopes, ret_ty, type_subst)?;
        if !arg.ty.base().is_int() {
            return Err(self.err(mod_id, args[0].span, format!("`{}.from` takes an integer, not {}", udef.name, self.types.display_ty(&arg.ty))));
        }
        // The choice, by a name no program can write.
        const KIND: &str = "Choice#";
        let sp = span;
        let ex = |kind: ExprKind| Expr { kind, span: sp };
        // A `u64` is compared as one; anything else as an `i64`, which holds all its values.
        let wide = *arg.ty.base() == Ty::U64;
        let number = Box::new(args[0].clone());
        let checked = &*number as *const Expr as usize;
        let scrutinee = if wide {
            number
        } else {
            let i64_ty = TypeExpr { kind: TypeExprKind::Named { module: None, name: "i64".to_string(), args: Vec::new() }, span: sp };
            Box::new(ex(ExprKind::Cast { expr: number, ty: Box::new(i64_ty) }))
        };
        let mut arms = Vec::new();
        for v in &udef.variants {
            // A value the number's type cannot hold matches nothing: a negative one for a
            // `u64`, and one above the signed range (a `u64` choice's) for anything else.
            let above_signed = !udef.tag_signed && v.tag < 0;
            if (wide && v.tag < 0 && udef.tag_signed) || (!wide && above_signed) {
                continue;
            }
            arms.push(MatchExprArm {
                pattern: Pattern::Int(if wide { v.tag as u64 as i128 } else { v.tag as i128 }, sp),
                guard: None,
                value: ex(ExprKind::Field { base: Box::new(ex(ExprKind::Ident(KIND.to_string()))), name: v.name.clone() }),
                span: sp,
            });
        }
        arms.push(MatchExprArm { pattern: Pattern::Wildcard, guard: None, value: ex(ExprKind::Null), span: sp });
        let m = ex(ExprKind::MatchExpr { scrutinee, arms });
        let want = Ty::Optional(Box::new(Ty::Union(uid)));
        let mut type_subst = type_subst.clone();
        type_subst.insert(KIND.to_string(), Ty::Union(uid));
        self.prechecked.push((checked, arg));
        let made = self.check_expr(mod_id, &m, Some(&want), scopes, ret_ty, &type_subst);
        self.prechecked.retain(|(at, _)| *at != checked);
        made
    }

    fn define_concrete_type(
        &mut self,
        mod_id: ModuleId,
        name: &str,
        body: &TypeDefBody,
        type_subst: &HashMap<String, Ty>,
        vis: Visibility,
        mono_key: Option<&(ModuleId, String, Vec<Ty>)>,
    ) -> Result<Ty, Diagnostic> {
        match body {
            TypeDefBody::Alias(te) => self.resolve_type(mod_id, te, type_subst),
            TypeDefBody::Distinct(te) => {
                let base = self.resolve_type(mod_id, te, type_subst)?;
                if matches!(base, Ty::Void | Ty::Value(..)) {
                    return Err(self.err(
                        mod_id,
                        te.span,
                        format!("a distinct type needs a type that holds a value, not `{}`", self.types.display_ty(&base)),
                    ));
                }
                let id = self.types.distincts.len();
                // An instance's name has its type arguments in it.
                self.types.distincts.push(name.to_string());
                let ty = Ty::Distinct(id, Box::new(base));
                self.type_origin.insert(ty.clone(), mod_id);
                Ok(ty)
            }
            TypeDefBody::Struct { layout, fields } => {
                // Reuse pre-registered placeholder StructId (for same-module concrete types)
                // or allocate a fresh one (for monomorphized generic structs).
                let id = if type_subst.is_empty() {
                    if let Some(Ty::Struct(existing)) =
                        self.mod_envs[mod_id].forward_types.get(name).cloned()
                    {
                        existing
                    } else {
                        let new_id = self.types.structs.len();
                        self.types.structs.push(StructDef {
                            id: new_id,
                            overlay: layout.overlay,
                            name: name.to_string(),
                            fields: Vec::new(),
                            size: 1,
                            align: 1,
                            asked_align: 1,
                        });
                        new_id
                    }
                } else {
                    let new_id = self.types.structs.len();
                    self.types.structs.push(StructDef {
                        id: new_id,
                        overlay: layout.overlay,
                        name: name.to_string(),
                        fields: Vec::new(),
                        size: 1,
                        align: 1,
                        asked_align: 1,
                    });
                    new_id
                };
                let ty = Ty::Struct(id);
                self.type_origin.insert(ty.clone(), mod_id);
                if type_subst.is_empty() {
                    self.register_symbol(mod_id, name.to_string(), Symbol::Type(ty.clone()), vis);
                }
                if let Some(key) = mono_key {
                    self.mono_types.insert(key.clone(), ty.clone());
                }
                self.laying_out.push((ty.clone(), String::new()));
                self.unfinished.insert(ty.clone());

                let mut resolved_fields = Vec::new();
                for f in fields {
                    let what = format!("field '{}'", f.name);
                    self.laying_out.last_mut().expect("pushed above").1.clone_from(&what);
                    let fty = self.resolve_type(mod_id, &f.ty, type_subst)?;
                    self.refuse_holding_itself(mod_id, &fty, &what, f.span)?;
                    if let Some(def_expr) = &f.default {
                        if layout.overlay {
                            return Err(self.err(mod_id, f.span, "select a union member in the initializer instead of declaring a field default"));
                        }
                        let mut empty_scopes = vec![HashMap::default()];
                        let td = self.check_expr(
                            mod_id,
                            def_expr,
                            Some(&fty),
                            &mut empty_scopes,
                            &Ty::Void,
                            type_subst,
                        )?;
                        if td.ty != fty {
                            return Err(self.err(
                                mod_id,
                                def_expr.span,
                                format!(
                                    "default value for field '{}' expects {}, found {}{}",
                                    f.name,
                                    self.types.display_ty(&fty),
                                    self.types.display_ty(&td.ty),
                                    self.types_note(&fty, &td.ty)
                                ),
                            ));
                        }
                        if let Some(w) = f.bits {
                            self.refuse_bits(mod_id, def_expr.span, &f.name, &fty, w, &td)?;
                        }
                        self.struct_defaults.insert((id, f.name.clone()), td);
                    }
                    if let Some(w) = f.bits {
                        let total = crate::typed_ast::bit_unit_bits(&fty);
                        if !(fty.is_int() || *fty.base() == Ty::Bool) {
                            return Err(self.err(
                                mod_id,
                                f.span,
                                format!("bit field '{}' needs an integer or `bool` type, not `{}`", f.name, self.types.display_ty(&fty)),
                            ));
                        }
                        let total = if *fty.base() == Ty::Bool { 1 } else { total };
                        if w == 0 || w > total {
                            return Err(self.err(
                                mod_id,
                                f.span,
                                format!("bit field '{}' of `{}` is 1 to {total} bits wide, not {w}", f.name, self.types.display_ty(&fty)),
                            ));
                        }
                        self.has_bit_fields = true;
                    }
                    resolved_fields.push((f.name.clone(), fty, f.bits));
                }
                self.laying_out.pop();
                let (layout_fields, size, align) =
                    self.types.compute_record_layout_bits(&resolved_fields, *layout);
                self.types.structs[id] = StructDef {
                    id,
                    overlay: layout.overlay,
                    name: name.to_string(),
                    fields: layout_fields,
                    size,
                    align,
                    asked_align: layout.align.unwrap_or(1),
                };
                self.unfinished.remove(&ty);
                if let Some(last) = fields.last() {
                    self.refuse_oversized(mod_id, &ty, last.span)?;
                }
                Ok(ty)
            }
            TypeDefBody::Union(variants, tag_te) => {
                let id = if type_subst.is_empty() {
                    if let Some(Ty::Union(existing)) =
                        self.mod_envs[mod_id].forward_types.get(name).cloned()
                    {
                        existing
                    } else {
                        let new_id = self.types.unions.len();
                        self.types.unions.push(UnionDef {
                            id: new_id,
                            name: name.to_string(),
                            variants: Vec::new(),
                            size: 8,
                            align: 8,
                            tag_bytes: 1,
                            tag_signed: false,
                            tag_written: false,
                        });
                        new_id
                    }
                } else {
                    let new_id = self.types.unions.len();
                    self.types.unions.push(UnionDef {
                        id: new_id,
                        name: name.to_string(),
                        variants: Vec::new(),
                        size: 8,
                        align: 8,
                        tag_bytes: 1,
                        tag_signed: false,
                        tag_written: false,
                    });
                    new_id
                };
                let ty = Ty::Union(id);
                self.type_origin.insert(ty.clone(), mod_id);
                if type_subst.is_empty() {
                    self.register_symbol(mod_id, name.to_string(), Symbol::Type(ty.clone()), vis);
                }
                if let Some(key) = mono_key {
                    self.mono_types.insert(key.clone(), ty.clone());
                }
                self.laying_out.push((ty.clone(), String::new()));
                self.unfinished.insert(ty.clone());

                let mut resolved_variants = Vec::new();
                for v in variants {
                    let mut ptys = Vec::new();
                    let what = format!("variant '{}'", v.name);
                    self.laying_out.last_mut().expect("pushed above").1.clone_from(&what);
                    for p in &v.payload {
                        let pty = self.resolve_type(mod_id, p, type_subst)?;
                        self.refuse_holding_itself(mod_id, &pty, &what, v.span)?;
                        ptys.push(pty);
                    }
                    resolved_variants.push((v.name.clone(), ptys));
                }
                self.laying_out.pop();
                let (tags, tag_bytes, tag_signed) = self.choice_values(mod_id, name, variants, tag_te.as_ref(), type_subst)?;
                let tag_written = tag_te.is_some();
                let (mut layout_vars, size, align) = self.types.compute_union_layout(&resolved_variants, &tags, tag_bytes);
                for (made, v) in layout_vars.iter_mut().zip(variants) {
                    made.given = v.text.clone();
                }
                self.types.unions[id] = UnionDef {
                    id,
                    name: name.to_string(),
                    variants: layout_vars,
                    size,
                    align,
                    tag_bytes,
                    tag_signed,
                    tag_written,
                };
                self.unfinished.remove(&ty);
                if let Some(last) = variants.last() {
                    self.refuse_oversized(mod_id, &ty, last.span)?;
                }
                Ok(ty)
            }
            TypeDefBody::Interface(methods) => {
                let id = if type_subst.is_empty() {
                    if let Some(Ty::Interface(existing)) =
                        self.mod_envs[mod_id].forward_types.get(name).cloned()
                    {
                        existing
                    } else {
                        let new_id = self.types.interfaces.len();
                        self.types.interfaces.push(InterfaceDef {
                            id: new_id,
                            name: name.to_string(),
                            methods: Vec::new(),
                        });
                        new_id
                    }
                } else {
                    let new_id = self.types.interfaces.len();
                    self.types.interfaces.push(InterfaceDef {
                        id: new_id,
                        name: name.to_string(),
                        methods: Vec::new(),
                    });
                    new_id
                };
                let ty = Ty::Interface(id);
                self.type_origin.insert(ty.clone(), mod_id);
                if type_subst.is_empty() {
                    self.register_symbol(mod_id, name.to_string(), Symbol::Type(ty.clone()), vis);
                }
                if let Some(key) = mono_key {
                    self.mono_types.insert(key.clone(), ty.clone());
                }

                let mut resolved_methods = Vec::with_capacity(methods.len());
                for m in methods {
                    let mut ptys = Vec::with_capacity(m.params.len());
                    for p in &m.params {
                        ptys.push(self.resolve_type(mod_id, &p.ty, type_subst)?);
                    }
                    let ret = match &m.ret {
                        Some(rt) => self.resolve_type(mod_id, rt, type_subst)?,
                        None => Ty::Void,
                    };
                    resolved_methods.push(InterfaceMethodSig {
                        name: m.name.clone(),
                        params: ptys,
                        ret,
                    });
                }
                self.types.interfaces[id] = InterfaceDef {
                    id,
                    name: name.to_string(),
                    methods: resolved_methods,
                };
                self.unfinished.remove(&ty);
                Ok(ty)
            }
        }
    }

    fn resolve_type(
        &mut self,
        mod_id: ModuleId,
        te: &TypeExpr,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<Ty, Diagnostic> {
        let ty = self.resolve_type_inner(mod_id, te, type_subst, false)?;
        // A value is an argument for a value generic parameter, never the type of anything.
        if holds_generic_value(&ty) {
            return Err(self.err(mod_id, te.span, format!("`{}` is a value, not a type", crate::fmt::format_type(te))));
        }
        Ok(ty)
    }

    /// A type argument: a type, or a value for a value generic parameter, written as a number,
    /// `true` or `false`, an expression in parentheses, or the name of a constant.
    fn resolve_type_arg(
        &mut self,
        mod_id: ModuleId,
        te: &TypeExpr,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<Ty, Diagnostic> {
        if let TypeExprKind::Named { module, name, args } = &te.kind
            && args.is_empty()
            && (module.is_some() || !type_subst.contains_key(name))
        {
            let sym = match module {
                Some(m) => self.mod_envs[mod_id].imports.get(m).copied().and_then(|t| self.mod_envs[t].up_exports.get(name).cloned()),
                None => self.mod_envs[mod_id].symbols.get(name).cloned(),
            };
            if let Some(Symbol::Global(gid, gty)) = sym
                && (gty.is_int() || gty == Ty::Bool)
                && !self.globals[gid].mutable
                && let crate::comptime::Value::Int(v) = *self.fixed_value(mod_id, gid, te.span)?
            {
                return Ok(Ty::Value(v, Box::new(gty)));
            }
        }
        self.resolve_type_inner(mod_id, te, type_subst, false)
    }

    /// `ty` for a value parameter (`N: i64`, `B: bool`): the parameter's single bound when it is
    /// an integer type or `bool`. `None` for a type parameter.
    fn value_param_ty(&mut self, tmpl_mod: ModuleId, tp: &TypeParam) -> Option<Ty> {
        let [bound] = tp.bounds.as_slice() else { return None };
        let TypeExprKind::Named { module: None, name, args } = &bound.kind else { return None };
        if !args.is_empty() || self.mod_envs[tmpl_mod].symbols.contains_key(name) {
            return None;
        }
        Ty::named(name).filter(|t| *t == Ty::Bool || t.is_int())
    }

    /// Check each argument against its parameter: a value for a value parameter, held as the
    /// parameter's type (so `Ring[i64, 64]` names one instance however 64 was written), and a
    /// type for a type parameter.
    fn normalize_generic_args(
        &mut self,
        tmpl_mod: ModuleId,
        type_params: &[TypeParam],
        args: Vec<Ty>,
        caller_mod: ModuleId,
        span: Span,
    ) -> Result<Vec<Ty>, Diagnostic> {
        let mut out = Vec::with_capacity(args.len());
        for (tp, arg) in type_params.iter().zip(args) {
            match (self.value_param_ty(tmpl_mod, tp), arg) {
                (Some(want), Ty::Value(v, given)) => {
                    let ok = if want == Ty::Bool {
                        *given == Ty::Bool
                    } else {
                        let (gb, gs) = crate::comptime::arith::int_shape(&given).unwrap_or((64, true));
                        let (wb, ws) = crate::comptime::arith::int_shape(&want).unwrap_or((64, true));
                        given.is_int() && crate::comptime::arith::fits(crate::comptime::arith::exact(v, gb, gs), wb, ws)
                    };
                    if !ok {
                        return Err(self.err(
                            caller_mod,
                            span,
                            format!(
                                "`{}` takes a value of type {}, found {}",
                                tp.name,
                                self.types.display_ty(&want),
                                self.types.display_ty(&Ty::Value(v, given))
                            ),
                        ));
                    }
                    let (wb, ws) = crate::comptime::arith::int_shape(&want).unwrap_or((64, true));
                    out.push(Ty::Value(crate::comptime::arith::hold(v, wb, ws), Box::new(want)));
                }
                (Some(want), other) => {
                    return Err(self.err(
                        caller_mod,
                        span,
                        format!("`{}` takes a value of type {}, found the type {}", tp.name, self.types.display_ty(&want), self.types.display_ty(&other)),
                    ));
                }
                (None, Ty::Value(v, given)) => {
                    return Err(self.err(
                        caller_mod,
                        span,
                        format!("`{}` takes a type, found the value {}", tp.name, self.types.display_ty(&Ty::Value(v, given))),
                    ));
                }
                (None, other) => out.push(other),
            }
        }
        Ok(out)
    }

    fn resolve_type_inner(
        &mut self,
        mod_id: ModuleId,
        te: &TypeExpr,
        type_subst: &HashMap<String, Ty>,
        allow_forward: bool,
    ) -> Result<Ty, Diagnostic> {
        match &te.kind {
            TypeExprKind::Value(e) => {
                let mut locals = vec![HashMap::default()];
                let typed = self.check_expr(mod_id, e, None, &mut locals, &Ty::Void, type_subst)?;
                if !(typed.ty.is_int() || typed.ty == Ty::Bool) {
                    return Err(self.err(
                        mod_id,
                        e.span,
                        format!("a generic value must be an integer or bool, found {}", self.types.display_ty(&typed.ty)),
                    ));
                }
                match self.constant_value(mod_id, &typed, e.span, "a generic argument")? {
                    crate::comptime::Value::Int(v) => Ok(Ty::Value(v, Box::new(typed.ty))),
                    _ => unreachable!("an integer or bool gives an integer"),
                }
            }
            TypeExprKind::Ptr(inner) => Ok(Ty::Ptr(Box::new(
                self.resolve_type_inner(mod_id, inner, type_subst, true)?,
            ))),
            TypeExprKind::Row(inner) => Ok(Ty::Row(Box::new(
                self.resolve_type_inner(mod_id, inner, type_subst, true)?,
            ))),
            TypeExprKind::Optional(inner) => {
                // A `?T` holds its `T` in place, as a record field does, so `T` must be laid
                // out already unless something here points to it (BUG 207: `?Later` before
                // `Later` was given the size of a pointer); a `?*T` points, below.
                let t = self.resolve_type_inner(mod_id, inner, type_subst, allow_forward)?;
                if t == Ty::Void {
                    return Err(self.err(mod_id, te.span, "`?void` holds nothing either way; use `bool`"));
                }
                Ok(Ty::Optional(Box::new(t)))
            }
            TypeExprKind::Slice(inner) => Ok(Ty::Slice(Box::new(
                self.resolve_type_inner(mod_id, inner, type_subst, true)?,
            ))),
            TypeExprKind::Array { len, elem } => {
                let resolved_len = match len {
                    ArrayLen::Lit(n) => *n,
                    ArrayLen::Expr(expr) => {
                        let val = self.constant_int(mod_id, expr, "an array length", type_subst)?;
                        if val < 0 {
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!("array length cannot be negative ({})", val),
                            ));
                        }
                        val as usize
                    }
                };
                let elem_ty = self.resolve_type(mod_id, elem, type_subst)?;
                self.array_ty(mod_id, elem_ty, resolved_len, te.span)
            }
            TypeExprKind::ErrorUnion { ok, err } => {
                let ty = Ty::ErrorUnion {
                    ok: Box::new(self.resolve_type(mod_id, ok, type_subst)?),
                    err: Box::new(self.resolve_type(mod_id, err, type_subst)?),
                };
                self.refuse_oversized(mod_id, &ty, te.span)?;
                Ok(ty)
            }
            TypeExprKind::Fn { params, ret, conv, variadic } => {
                let mut ptys = Vec::with_capacity(params.len());
                for p in params {
                    ptys.push(self.resolve_type_inner(mod_id, p, type_subst, true)?);
                }
                let rty = match ret {
                    Some(r) => self.resolve_type_inner(mod_id, r, type_subst, true)?,
                    None => Ty::Void,
                };
                // A method is called on an object: its result pointer goes after `this`, so
                // there must be one.
                if *conv == CallConv::Com && !matches!(ptys.first(), Some(Ty::Ptr(_))) {
                    return Err(self.err(
                        mod_id,
                        te.span,
                        "an 'extern com' function takes the object it is called on ('this') as a pointer first",
                    ));
                }
                if conv.is_foreign() {
                    ptys.push(rty.clone());
                    self.refuse_what_c_has_not(mod_id, &ptys, te.span)?;
                    ptys.pop();
                }
                Ok(Ty::Fn {
                    params: ptys,
                    ret: Box::new(rty),
                    conv: *conv,
                    variadic: *variadic,
                })
            }
            TypeExprKind::Tuple(elems) => {
                let mut etys = Vec::with_capacity(elems.len());
                for e in elems {
                    let ety = self.resolve_type(mod_id, e, type_subst)?;
                    self.refuse_unfinished(mod_id, &ety, e.span)?;
                    etys.push(ety);
                }
                let ty = Ty::Struct(self.intern_tuple_struct(etys));
                self.refuse_oversized(mod_id, &ty, te.span)?;
                Ok(ty)
            }
            TypeExprKind::Named { module, name, args } => {
                if module.is_none() && args.is_empty() {
                    if let Some(sub) = type_subst.get(name) {
                        return Ok(sub.clone());
                    }
                    if let Some(ty) = Ty::named(name) {
                        return Ok(ty);
                    }
                }

                let sym = if let Some(m_alias) = module {
                    let Some(&target_mod) = self.mod_envs[mod_id].imports.get(m_alias) else {
                        return Err(self.err(
                            mod_id,
                            te.span,
                            self.no_module(mod_id, m_alias),
                        ));
                    };
                    self.lookup_up_export(mod_id, target_mod, name, te.span)?
                } else if !self.mod_envs[mod_id].symbols.contains_key(name) {
                    if let Some(fwd_ty) = self.mod_envs[mod_id].forward_types.get(name).cloned() {
                        if !args.is_empty() {
                            return Err(self.err(
                                mod_id,
                                te.span,
                                format!("type '{}' does not take type arguments", name),
                            ));
                        }
                        if allow_forward {
                            return Ok(fwd_ty);
                        }
                        return Err(self.err(
                            mod_id,
                            te.span,
                            format!(
                                "cannot embed forward-declared type '{}' by value before its definition (use '*{}' or define '{}' first)",
                                name, name, name
                            ),
                        ));
                    }
                    self.type_symbol(mod_id, name, te.span, type_subst)?
                } else {
                    self.type_symbol(mod_id, name, te.span, type_subst)?
                };

                match sym {
                    Symbol::Type(t) => {
                        if !args.is_empty() {
                            return Err(self.err(
                                mod_id,
                                te.span,
                                format!("type '{}' does not take type arguments", name),
                            ));
                        }
                        Ok(t)
                    }
                    Symbol::GenericType {
                        mod_id: tmpl_mod,
                        name: tmpl_name,
                    } => {
                        let mut concrete_args = Vec::new();
                        for a in args {
                            concrete_args.push(self.resolve_type_arg(mod_id, a, type_subst)?);
                        }
                        self.instantiate_generic_type(tmpl_mod, &tmpl_name, concrete_args, mod_id, te.span)
                    }
                    _ => Err(self.err(mod_id, te.span, format!("'{}' is not a type", name))),
                }
            }
        }
    }

    fn instantiate_generic_type(
        &mut self,
        tmpl_mod: ModuleId,
        tmpl_name: &str,
        concrete_args: Vec<Ty>,
        caller_mod: ModuleId,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let tmpl = self.type_templates[&(tmpl_mod, tmpl_name.to_string())].clone();
        let concrete_args = if tmpl.type_params.len() == concrete_args.len() {
            self.normalize_generic_args(tmpl_mod, &tmpl.type_params, concrete_args, caller_mod, span)?
        } else {
            concrete_args
        };
        let key = (tmpl_mod, tmpl_name.to_string(), concrete_args.clone());
        if let Some(existing) = self.mono_types.get(&key) {
            return Ok(existing.clone());
        }
        if tmpl.type_params.len() != concrete_args.len() {
            return Err(self.err(
                caller_mod,
                span,
                format!(
                    "type '{}' expects {} type argument(s), got {}",
                    tmpl_name,
                    tmpl.type_params.len(),
                    concrete_args.len()
                ),
            ));
        }
        let mut subst = HashMap::default();
        for (p, a) in tmpl.type_params.iter().zip(concrete_args.iter()) {
            subst.insert(p.name.clone(), a.clone());
        }
        self.check_generic_bounds(tmpl_mod, &tmpl.type_params, &concrete_args, &subst, caller_mod, span)?;
        let arg_names: Vec<String> = concrete_args
            .iter()
            .map(|t| self.types.display_ty(t))
            .collect();
        let mono_name = format!("{}[{}]", tmpl_name, arg_names.join(","));
        // A type that names itself with ever larger arguments (`G[?T]` in `G[T]`) would never stop.
        if grows_without_end(self.instantiating.len(), || mono_name.len()) {
            self.too_deep = true;
            return Err(self.err(
                caller_mod,
                span,
                format!("the type arguments of '{tmpl_name}' grow each time it is asked for, without an end"),
            ));
        }

        // An instance names itself through the cache once its record exists; only an alias
        // can ask for itself before then.
        if !self.instantiating.insert(key.clone()) {
            return Err(self.err(
                caller_mod,
                span,
                format!("type '{tmpl_name}' is defined in terms of itself"),
            ));
        }
        self.asked.push((tmpl_name.to_string(), concrete_args.clone(), self.err(caller_mod, span, "")));
        let ty = self.define_concrete_type(
            tmpl_mod,
            &mono_name,
            &tmpl.body,
            &subst,
            Visibility::Local,
            Some(&key),
        );
        self.instantiating.remove(&key);
        let ty = ty.map_err(|why| self.told_where(why)).inspect_err(|_| self.half_laid_out = true);
        self.asked.pop();
        let ty = ty?;
        // An alias, `type Swap[A, B] = Pair[B, A]`, gives a type that has its own arguments already.
        if !matches!(tmpl.body, TypeDefBody::Alias(_)) {
            match &ty {
                Ty::Struct(sid) => {
                    self.struct_mono_args.insert(*sid, concrete_args);
                }
                Ty::Union(uid) => {
                    self.union_mono_args.insert(*uid, concrete_args);
                }
                _ => {}
            }
            self.made_from.insert(ty.clone(), (tmpl_mod, tmpl_name.to_string()));
        }
        self.mono_types.insert(key, ty.clone());
        Ok(ty)
    }

    /// The methods the bounds ask for, once every type argument has them.
    fn check_generic_bounds(
        &mut self,
        tmpl_mod: ModuleId,
        type_params: &[TypeParam],
        concrete_args: &[Ty],
        subst: &HashMap<String, Ty>,
        caller_mod: ModuleId,
        span: Span,
    ) -> Result<Vec<(Ty, String, FnId)>, Diagnostic> {
        let mut promised = Vec::new();
        for (tp, arg_ty) in type_params.iter().zip(concrete_args.iter()) {
            // A value parameter's bound is its type, checked when the value was given.
            if self.value_param_ty(tmpl_mod, tp).is_some() {
                continue;
            }
            for bound_te in &tp.bounds {
                let bound_ty = self.resolve_type(tmpl_mod, bound_te, subst)?;
                let Ty::Interface(iid) = bound_ty else {
                    return Err(self.err(
                        caller_mod,
                        span,
                        format!(
                            "generic bound '{}' for type parameter '{}' must be an interface type",
                            self.types.display_ty(&bound_ty),
                            tp.name
                        ),
                    ));
                };
                if let Ty::Interface(given) = arg_ty {
                    let (given, bound) = (&self.types.interfaces[*given].name, &self.types.interfaces[iid].name);
                    return Err(self.err(
                        caller_mod,
                        span,
                        format!("`{}: {bound}` takes a type that has the methods itself, and `{given}` is an interface: a function for any interface value takes `{bound}` itself", tp.name),
                    ));
                }
                let found = self.resolve_interface_impl(caller_mod, span, arg_ty, iid).map_err(|reason| {
                    self.err(
                        caller_mod,
                        span,
                        format!(
                            "type argument '{}' for parameter '{}' does not satisfy bound '{}': {}",
                            self.types.display_ty(arg_ty),
                            tp.name,
                            self.types.interfaces[iid].name,
                            reason.message
                        ),
                    )
                })?;
                promised.extend(self.types.interfaces[iid].methods.iter().zip(found).map(|(m, id)| (arg_ty.clone(), m.name.clone(), id)));
            }
        }
        Ok(promised)
    }

    fn instantiate_generic_fn(
        &mut self,
        tmpl_mod: ModuleId,
        tmpl_name: &str,
        concrete_args: Vec<Ty>,
        caller_mod: ModuleId,
        span: Span,
    ) -> Result<FnId, Diagnostic> {
        let params = self.fn_templates[&(tmpl_mod, tmpl_name.to_string())].type_params.clone();
        let concrete_args = if params.len() == concrete_args.len() {
            self.normalize_generic_args(tmpl_mod, &params, concrete_args, caller_mod, span)?
        } else {
            concrete_args
        };
        // The hashes `std.hash` declares and the compiler writes, for what can be compared.
        let hashes = match tmpl_name {
            "of" if self.mod_envs[tmpl_mod].name == "std.hash" => Some(alike::What::Mixed),
            "keyed" if self.mod_envs[tmpl_mod].name == "std.hash" => Some(alike::What::Keyed),
            _ => None,
        };
        if hashes.is_some()
            && let [ty] = concrete_args.as_slice()
            && let Some(why) = self.incomparable(ty, &mut HashSet::default())
        {
            return Err(self.err(
                caller_mod,
                span,
                format!("`hash.{tmpl_name}` cannot take values of type {}: {why}", self.types.display_ty(ty)),
            ));
        }
        for ty in &concrete_args {
            self.refuse_unfinished(caller_mod, ty, span)?;
        }
        let key = (tmpl_mod, tmpl_name.to_string(), concrete_args.clone());
        if let Some(&existing) = self.mono_fns.get(&key) {
            // One that was refused is refused wherever it is asked for: the first time may have been
            // one of several readings of an argument, whose error nobody saw.
            return match self.refused_fns.get(&existing).cloned() {
                Some(why) => self.refused(existing, why),
                None => Ok(existing),
            };
        }
        // Each new set of type arguments is checked inside the body that asked for it. A
        // function that calls itself with ever larger arguments (`f[*T]` from `f[T]`) would
        // never stop.
        if grows_without_end(self.asked.len(), || concrete_args.iter().map(|t| self.types.display_ty(t).len()).max().unwrap_or(0)) {
            self.too_deep = true;
            return Err(self.err(
                caller_mod,
                span,
                format!(
                    "generic function '{}' is instantiated more than {} levels deep; its type arguments probably grow on every call",
                    tmpl_name, self.asked.len().min(MAX_GENERIC_DEPTH)
                ),
            ));
        }
        let tmpl = self.fn_templates[&(tmpl_mod, tmpl_name.to_string())].clone();
        if tmpl.type_params.len() != concrete_args.len() {
            return Err(self.err(
                caller_mod,
                span,
                format!(
                    "function '{}' expects {} type argument(s), got {}",
                    tmpl_name,
                    tmpl.type_params.len(),
                    concrete_args.len()
                ),
            ));
        }
        let mut subst = HashMap::default();
        for (p, a) in tmpl.type_params.iter().zip(concrete_args.iter()) {
            subst.insert(p.name.clone(), a.clone());
        }
        let promised = self.check_generic_bounds(tmpl_mod, &tmpl.type_params, &concrete_args, &subst, caller_mod, span)?;

        // The module's names as they were when the function was declared, so that bottom-up
        // declaration order holds inside its body.
        let outer = self.see_names_of(Some((tmpl_mod, tmpl.visible)));

        let res = (|| -> Result<FnId, Diagnostic> {
            let mut param_pairs = Vec::new();
            let mut param_tys = Vec::new();
            for p in &tmpl.params {
                let pt = self.resolve_type(tmpl_mod, &p.ty, &subst)?;
                param_pairs.push((p.name.clone(), pt.clone()));
                param_tys.push(pt);
            }
            let ret_ty = match &tmpl.ret {
                Some(r) => self.resolve_type(tmpl_mod, r, &subst)?,
                None => Ty::Void,
            };

            let fn_id = self.functions.len();
            let safe_name = tmpl_name.replace('.', "__");
            let mangled = format!("m{tmpl_mod}_{safe_name}_mono{fn_id}");
            // (A guess wants what it takes and gives; the next to ask makes it.)
            let guessing = self.guessing;
            if !guessing {
                self.mono_fns.insert(key, fn_id);
            }
            self.fn_sigs.push((param_tys, ret_ty.clone()));
            self.functions.push(TypedFn {
                id: fn_id,
                name: mangled,
                file: self.mod_envs[tmpl_mod].file_name.clone(),
                params: param_pairs.clone(),
                ret: ret_ty.clone(),
                body: TypedBlock::made(Vec::new()),
                conv: CallConv::Strata,
                // (The processor's instructions stand for functions of one type each.)
                instead: crate::builtins::instead_of(&self.mod_envs[tmpl_mod].name, tmpl_name)
                    .filter(|i| matches!(i, crate::builtins::Instead::WrittenIn | crate::builtins::Instead::OnRows(_) | crate::builtins::Instead::Turned | crate::builtins::Instead::Joined | crate::builtins::Instead::Unfilled)),
            });
            if guessing {
                return Ok(fn_id);
            }

            let mut scopes = vec![HashMap::default()];
            for (pn, pt) in &param_pairs {
                scopes[0].insert(pn.clone(), LocalVar::new(pt.clone(), false));
            }
            if let (Some(what), [ty]) = (hashes, concrete_args.as_slice()) {
                let by = self.alike(what, ty, tmpl_mod);
                self.functions[fn_id].body = alike::handed_on(by, what, &param_pairs);
                self.erase_distinct_in(fn_id);
                self.bodies_done.insert(fn_id);
                return Ok(fn_id);
            }
            self.asked.push((tmpl_name.to_string(), concrete_args.clone(), self.err(caller_mod, span, "")));
            let laying_out = self.laying_out.len();
            let body = self.with_fresh_fn_context(|sema| {
                sema.checking = Some(tmpl_name.to_string());
                sema.promised = promised;
                let body = sema.check_block(tmpl_mod, &tmpl.body, &mut scopes, &ret_ty, &subst, false)?;
                sema.require_return(tmpl_mod, &tmpl.body, &ret_ty).map(|()| body)
            });
            let body = body.map_err(|why| self.told_where(why));
            self.asked.pop();
            self.functions[fn_id].body = match body {
                Ok(body) => body,
                Err(why) => {
                    self.laying_out.truncate(laying_out);
                    self.broken_fns.insert(fn_id);
                    self.refused_fns.insert(fn_id, why.clone());
                    return self.refused(fn_id, why);
                }
            };
            self.erase_distinct_in(fn_id);
            self.bodies_done.insert(fn_id);
            Ok(fn_id)
        })();

        self.see_names_of(outer);
        res
    }

    /// The body to be checked is of this module and sees so many of its names; what it did before. Every
    /// other module is seen whole: one whose own function led here, and was hidden in part, too.
    fn see_names_of(&mut self, limited: Option<(ModuleId, usize)>) -> Option<(ModuleId, usize)> {
        let before = std::mem::replace(&mut self.limited, limited);
        if let Some((mod_id, _)) = before {
            self.mod_envs[mod_id].symbols.limit = usize::MAX;
        }
        if let Some((mod_id, visible)) = limited {
            self.mod_envs[mod_id].symbols.limit = visible;
        }
        before
    }

    /// `lookup_local_symbol` for a type's name: a slip is for another type, or one of the type parameters.
    fn type_symbol(&self, mod_id: ModuleId, name: &str, span: Span, type_subst: &HashMap<String, Ty>) -> Result<Symbol, Diagnostic> {
        self.lookup_local_symbol(mod_id, name, span).map_err(|mut told| {
            if told.message.starts_with("undefined symbol") {
                let types = self.types_here(mod_id).chain(Ty::NAMES).chain(type_subst.keys().map(|k| k.as_str()));
                told.message = format!("undefined symbol '{name}'{}", instead_of(name, types));
            }
            told
        })
    }

    fn lookup_local_symbol(
        &self,
        mod_id: ModuleId,
        name: &str,
        span: Span,
    ) -> Result<Symbol, Diagnostic> {
        if let Some(sym) = self.mod_envs[mod_id].symbols.get(name) {
            if let Some(lint) = self.snode_lint {
                lint.reference(mod_id, span, name);
            }
            return Ok(sym.clone());
        }
        if let Some(&line) = self.mod_envs[mod_id].all_declared_names.get(name) {
            // What is above is known already, but for the declaration this stands in.
            if line <= span.line() {
                return Err(self.err(mod_id, span, format!("`{name}` cannot be used in its own declaration")));
            }
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "cannot reference '{}' before its declaration (Strata enforces bottom-up declaration order); it is declared at line {line}, so move it above this use",
                    name
                ),
            ));
        }
        if Ty::named(name).is_some() {
            return Err(self.err(mod_id, span, format!("`{name}` is a type of the language, which nothing in brackets follows; an array of three is `[3]{name}`")));
        }
        if self.mod_envs[mod_id].imports.contains_key(name) {
            return Err(self.err(mod_id, span, format!("`{name}` is a module: what is in it is written `{name}.` and its name")));
        }
        let hint = instead_of(name, self.names_here(mod_id));
        Err(self.err(mod_id, span, format!("undefined symbol '{}'{}", name, hint)))
    }

    /// Every name that may stand alone in module `mod_id`, but for what is local to a function: for finding the one meant.
    fn names_here(&self, mod_id: ModuleId) -> impl Iterator<Item = &str> {
        let env = &self.mod_envs[mod_id];
        let language = Ty::NAMES.iter().copied().chain(crate::builtins::TABLE.iter().filter(|d| d.module.is_none()).map(|d| d.name));
        env.symbols.keys().map(|k| k.as_str()).chain(self.modules_here(mod_id)).chain(language)
    }

    fn types_here(&self, mod_id: ModuleId) -> impl Iterator<Item = &str> {
        self.mod_envs[mod_id].symbols.map.iter().filter(|s| matches!(s.1.0, Symbol::Type(_) | Symbol::GenericType { .. })).map(|s| s.0.as_str())
    }

    /// The modules brought in, but for what the compiler brings in itself.
    fn modules_here(&self, mod_id: ModuleId) -> impl Iterator<Item = &str> {
        self.mod_envs[mod_id].imports.keys().map(|k| k.as_str()).filter(|k| !k.starts_with('$'))
    }

    fn no_module(&self, mod_id: ModuleId, alias: &str) -> String {
        format!("unknown module '{alias}'{}", instead_of(alias, self.modules_here(mod_id)))
    }

    /// What is wrong with `base.name`, called or as a value, where `base` is a type and no function of its own was found: it is
    /// declared further down, or not at all, or is not for this module, or the type's arguments stand before its name.
    fn no_function_of_a_type(&self, mod_id: ModuleId, base: &Expr, name: &str, scopes: &[HashMap<String, LocalVar>], span: Span) -> Option<Diagnostic> {
        let (of, bracketed) = match &base.kind {
            ExprKind::Index { base, .. } | ExprKind::Instantiate { base, .. } => (&**base, true),
            _ => (base, false),
        };
        let (at, t) = match &of.kind {
            ExprKind::Ident(t) if Self::lookup_var(scopes, t).is_none() => (mod_id, t),
            ExprKind::Field { base: m, name: t } => match &m.kind {
                ExprKind::Ident(m) if Self::lookup_var(scopes, m).is_none() => (*self.mod_envs[mod_id].imports.get(m)?, t),
                _ => return None,
            },
            _ => return None,
        };
        let shown = dotted(of)?;
        let env = &self.mod_envs[at];
        let known = if at == mod_id { env.symbols.get(t) } else { env.up_exports.get(t) };
        let built_in = at == mod_id && !bracketed && !env.all_declared_names.contains_key(t) && Ty::named(t).is_some();
        if !built_in && !matches!(known, Some(Symbol::Type(_) | Symbol::GenericType { .. })) {
            return None;
        }
        let whole = format!("{t}.{name}");
        let found = if at != mod_id && env.symbols.contains_key(&whole) {
            self.lookup_up_export(mod_id, at, &whole, span).map(|_| ())
        } else if at == mod_id && env.all_declared_names.contains_key(&whole) {
            self.lookup_local_symbol(mod_id, &whole, span).map(|_| ())
        } else {
            if let Some(Symbol::GenericType { mod_id: from, name: generic }) = known
                && self.variant_of_generic(mod_id, span, &shown, (*from, generic), name, None).is_err()
            {
                return Some(self.err(mod_id, span, format!("the types in brackets are written where the value goes, as in `let x: {shown}[...] = {shown}.{name}(...)`")));
            }
            let there = env.symbols.keys().filter(|k| at == mod_id || env.up_exports.contains_key(*k));
            let hint = did_you_mean(name, there.filter_map(|k| k.strip_prefix(t.as_str())?.strip_prefix('.')));
            return Some(self.err(mod_id, span, format!("the type `{shown}` has no function `{name}`{hint}")));
        };
        match found {
            Err(told) => Some(told),
            Ok(()) if bracketed => Some(self.err(mod_id, span, format!("the types in brackets are written after the function's name: `{shown}.{name}[...](...)`"))),
            Ok(()) => None,
        }
    }

    fn not_a_function(&self, mod_id: ModuleId, span: Span, what: &str, ty: &Ty) -> Diagnostic {
        self.err(mod_id, span, format!("{what} is of type {}, not a function", self.types.display_ty(ty)))
    }

    /// `P(1)`, as other languages make or convert a value.
    fn a_type_not_a_function(&self, mod_id: ModuleId, span: Span, ty: &Ty) -> Diagnostic {
        let name = self.types.display_ty(ty);
        let instead = match ty {
            Ty::Struct(_) => format!("; a value of it is written `{name} {{ .. }}`"),
            Ty::Union(u) => self.types.unions[*u].variants.first().map_or(String::new(), |v| format!("; a value of it is written `{name}.{}{}`", v.name, if v.payload_tys.is_empty() { "" } else { "(..)" })),
            _ if ty.base().is_numeric() => format!("; a number is converted with `x as {name}`"),
            _ => String::new(),
        };
        self.err(mod_id, span, format!("`{name}` is a type, not a function{instead}"))
    }

    fn lookup_var<'a>(scopes: &'a [HashMap<String, LocalVar>], name: &str) -> Option<&'a LocalVar> {
        for s in scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn mark_var_used(scopes: &mut [HashMap<String, LocalVar>], name: &str) -> Option<Ty> {
        for s in scopes.iter_mut().rev() {
            if let Some(v) = s.get_mut(name) {
                v.used = true;
                return Some(v.ty.clone());
            }
        }
        None
    }

    /// The error for using a `?T` as the `T` it may not hold: dereferencing, indexing or calling
    /// it, or reading a field through it, before a check.
    fn maybe_null(&self, mod_id: ModuleId, span: Span, what: &TypedExpr, scopes: &[HashMap<String, LocalVar>]) -> Diagnostic {
        let ty = self.types.display_ty(&what.ty);
        let msg = match &what.kind {
            TypedExprKind::Local(n) if self.narrowed_at(mod_id, n, scopes).is_some_and(|(depth, _)| self.addr_taken.contains(&(n.clone(), depth))) => format!(
                "`{n}` is a `{ty}`, which may be null, and checking it does not help: its address is taken, so it may change by that; copy it with `let` and check the copy"
            ),
            TypedExprKind::Local(n) => format!(
                "`{n}` is a `{ty}`, which may be null; check it first (`if {n} == null {{ return }}`, or `if {n} != null {{ ... }}`)"
            ),
            TypedExprKind::Global(g) if !self.globals[*g].mutable => {
                format!("this is a `{ty}`, which may be null; check it first (`if X == null {{ return }}`)")
            }
            _ => format!("this is a `{ty}`, which may be null; put it in a local and check it first (`if x == null {{ return }}`)"),
        };
        self.err(mod_id, span, msg)
    }

    /// A `?T` used as the `T` it may not hold, which only narrowing or `match` can unwrap: an
    /// error. Anything else is passed back as it is.
    fn unchecked_use(&mut self, mod_id: ModuleId, span: Span, te: TypedExpr, scopes: &[HashMap<String, LocalVar>]) -> Result<TypedExpr, Diagnostic> {
        if matches!(te.ty, Ty::Optional(_)) {
            return Err(self.maybe_null(mod_id, span, &te, scopes));
        }
        Ok(te)
    }

    /// How many levels of `?` the variable `name`, declared in scope `depth`, is known to hold
    /// a value through.
    fn narrow_levels(&self, name: &str, depth: usize) -> usize {
        self.narrowed.iter().rev().find(|n| n.name == name && n.depth == depth).map_or(0, |n| n.levels)
    }

    /// Where what a check shows of `name` is kept, and its type: a variable's scope, or the outermost for a
    /// module-level `let`, `name` or `module.name`, which no variable in reach has the name of then. A `var` there
    /// is not kept: any function may write it.
    fn narrowed_at(&self, mod_id: ModuleId, name: &str, scopes: &[HashMap<String, LocalVar>]) -> Option<(usize, Ty)> {
        let first = name.split('.').next().unwrap_or(name);
        if let Some(depth) = scopes.iter().rposition(|s| s.contains_key(first)) {
            return (first == name).then(|| (depth, scopes[depth][name].ty.clone()));
        }
        let env = &self.mod_envs[mod_id];
        let sym = match name.split_once('.') {
            Some((module, name)) => self.mod_envs[*env.imports.get(module)?].up_exports.get(name),
            None => env.symbols.get(name),
        };
        match sym {
            Some(Symbol::Global(gid, ty)) if !self.globals[*gid].mutable => Some((0, ty.clone())),
            _ => None,
        }
    }

    /// Whether a check has shown the variable or module-level `let` `name` to hold a value.
    fn is_narrowed(&self, mod_id: ModuleId, name: &str, scopes: &[HashMap<String, LocalVar>]) -> bool {
        !self.narrowed.is_empty()
            && self.narrowed_at(mod_id, name, scopes).is_some_and(|(depth, _)| self.narrow_levels(name, depth) > 0)
    }

    /// `te`, which reads the variable or module-level `let` `name`, as the value it is known to hold.
    fn as_narrowed(&self, mod_id: ModuleId, name: &str, mut te: TypedExpr, scopes: &[HashMap<String, LocalVar>]) -> TypedExpr {
        if self.no_narrowing || self.narrowed.is_empty() || !matches!(te.ty, Ty::Optional(_)) {
            return te;
        }
        let Some((depth, _)) = self.narrowed_at(mod_id, name, scopes) else { return te };
        for _ in 0..self.narrow_levels(name, depth) {
            if let Ty::Optional(inner) = te.ty.clone() {
                te = TypedExpr { ty: *inner, kind: TypedExprKind::OptValue(Box::new(te)), at: NOWHERE };
            }
        }
        te
    }

    /// How many levels each variable declared in a scope below `outer` is known to hold a
    /// value through, now.
    fn known_levels(&self, outer: usize) -> HashMap<(String, usize), usize> {
        let mut out = HashMap::default();
        for n in &self.narrowed {
            if n.depth < outer {
                out.insert((n.name.clone(), n.depth), self.narrow_levels(&n.name, n.depth));
            }
        }
        out
    }

    /// Declare a local in the innermost scope. A variable of the same name declared there
    /// before is gone, and so is what was known of it (BUG 204: a new `let` kept the old one's
    /// null check, and a null was used as a value).
    fn declare_local(&mut self, scopes: &mut [HashMap<String, LocalVar>], name: String, lv: LocalVar) {
        let depth = scopes.len() - 1;
        self.end_narrowing(&name, depth);
        if !self.addr_taken.is_empty() {
            self.addr_taken.remove(&(name.clone(), depth));
        }
        scopes[depth].insert(name, lv);
    }

    /// The variable `name` may hold anything again: it was assigned, or its address taken.
    fn end_narrowing(&mut self, name: &str, depth: usize) {
        for n in self.narrowed.iter_mut().filter(|n| n.name == name && n.depth == depth) {
            n.levels = 0;
        }
    }

    /// The variables a condition, when it is `when`, shows to hold a value one level further.
    fn narrowing_facts(cond: &Expr, when: bool, out: &mut Vec<String>) {
        match &cond.kind {
            ExprKind::Binary { op: op @ (BinaryOp::Eq | BinaryOp::Ne), left, right, .. } => {
                let of = match (&left.kind, &right.kind) {
                    (_, ExprKind::Null) => left,
                    (ExprKind::Null, _) => right,
                    _ => return,
                };
                // `x != null` holds when true, `x == null` when false.
                if (*op == BinaryOp::Ne) == when {
                    out.extend(name_checked(of));
                }
            }
            ExprKind::Unary { op: UnaryOp::Not, expr } => Self::narrowing_facts(expr, !when, out),
            ExprKind::Binary { op: BinaryOp::And, left, right, .. } if when => {
                Self::facts_in_turn(left, right, true, out);
            }
            ExprKind::Binary { op: BinaryOp::Or, left, right, .. } if !when => {
                Self::facts_in_turn(left, right, false, out);
            }
            _ => {}
        }
    }

    /// What `left` and then `right` show, when both are `when`: of what `left` shows, only what `right`, worked
    /// out after it, does not write.
    fn facts_in_turn(left: &Expr, right: &Expr, when: bool, out: &mut Vec<String>) {
        let mut shown = Vec::new();
        Self::narrowing_facts(left, when, &mut shown);
        if !shown.is_empty() {
            let (mut written, mut addressed) = (Names::default(), Names::default());
            expr_names_written(right, &mut written, &mut addressed);
            shown.retain(|name| !written.contains(name));
        }
        out.append(&mut shown);
        Self::narrowing_facts(right, when, out);
    }

    /// The variable `e` is may now change through a pointer, so nothing is known of it.
    fn address_taken(&mut self, e: &Expr, scopes: &[HashMap<String, LocalVar>]) {
        if let Some(name) = root_name(e)
            && let Some(depth) = scopes.iter().rposition(|s| s.contains_key(&name))
        {
            self.end_narrowing(&name, depth);
            self.addr_taken.insert((name, depth));
        }
    }

    /// Add what `cond` shows when it is `when`; gives the length to truncate back to.
    fn assume(&mut self, mod_id: ModuleId, cond: &Expr, when: bool, scopes: &[HashMap<String, LocalVar>]) -> usize {
        let mark = self.narrowed.len();
        let mut names = Vec::new();
        Self::narrowing_facts(cond, when, &mut names);
        for name in names {
            let Some((depth, mut ty)) = self.narrowed_at(mod_id, &name, scopes) else { continue };
            let name = (name, depth);
            if self.addr_taken.contains(&name) {
                continue;
            }
            let (name, _) = name;
            let levels = self.narrow_levels(&name, depth);
            for _ in 0..levels {
                if let Ty::Optional(inner) = ty {
                    ty = *inner;
                }
            }
            if matches!(ty, Ty::Optional(_)) {
                self.narrowed.push(Narrow { name, depth, levels: levels + 1 });
            }
        }
        mark
    }

    /// Before a loop: what its body assigns or takes the address of may be null again when the
    /// loop comes round, whatever was known before it.
    fn forget_for_loop(&mut self, kind: &LoopKind, body: &Block, scopes: &[HashMap<String, LocalVar>]) {
        let mut assigned = HashSet::default();
        let mut addressed = HashSet::default();
        names_written_in(kind.names().cloned().collect(), &body.stmts, None, &mut assigned, &mut addressed);
        if let LoopKind::While(c) = kind {
            expr_names_written(c, &mut assigned, &mut addressed);
        }
        for name in assigned.iter().chain(addressed.iter()) {
            if let Some(depth) = scopes.iter().rposition(|s| s.contains_key(name)) {
                self.end_narrowing(name, depth);
                // (One not declared yet is a new variable each time round.)
                if addressed.contains(name) {
                    self.addr_taken.insert((name.clone(), depth));
                }
            }
        }
    }

    fn check_block(
        &mut self,
        mod_id: ModuleId,
        block: &Block,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        in_loop: bool,
    ) -> Result<TypedBlock, Diagnostic> {
        // A function's body is checked with only its parameters in scope: it starts knowing
        // nothing of its own variables, and nothing of the function it may be nested in.
        let fn_body = scopes.len() == 1;
        let outer = fn_body.then(|| (std::mem::take(&mut self.narrowed), std::mem::take(&mut self.addr_taken)));
        let mark = self.narrowed.len();
        scopes.push(HashMap::default());
        let mut stmts = Vec::with_capacity(block.stmts.len());
        let mut res = Ok(());
        for (i, st) in block.stmts.iter().enumerate() {
            self.before_a_defer(st, &block.stmts[i + 1..], None);
            match self.check_stmt(mod_id, st, scopes, ret_ty, type_subst, in_loop) {
                Ok(t) => stmts.push(t),
                Err(e) => {
                    res = Err(e);
                    break;
                }
            }
        }
        self.after_the_defers(&block.stmts, scopes);
        // What is known at the end of the block of the variables from outside it.
        let exit = self.known_levels(scopes.len() - 1);
        if res.is_ok() {
            self.close_scope(mod_id, scopes)?;
        } else {
            scopes.pop();
        }
        self.narrowed.truncate(mark);
        self.block_exit = Some(exit);
        if let Some((n, a)) = outer {
            self.narrowed = n;
            self.addr_taken = a;
        }
        res?;
        Ok(TypedBlock { stmts, positions: block.stmts.iter().map(|st| st.span).collect() })
    }

    /// What the rest of a block, `after` and the value it ends in, writes, where `st` is a `defer`: it
    /// runs when they have.
    fn before_a_defer(&mut self, st: &Stmt, after: &[Stmt], value: Option<&Expr>) {
        if matches!(st.kind, StmtKind::Defer(_) | StmtKind::ErrDefer(_)) && !self.narrowed.is_empty() {
            let (mut later, mut addressed) = (HashSet::default(), HashSet::default());
            names_written_in(Names::default(), after, value, &mut later, &mut addressed);
            later.extend(addressed);
            self.written_later = later;
        }
    }

    /// At the end of the block that holds `stmts`, whose scope is the innermost: its `defer`s run now, so
    /// what they write of the variables around it may be null again. (An `errdefer` leaves the function.)
    fn after_the_defers(&mut self, stmts: &[Stmt], scopes: &[HashMap<String, LocalVar>]) {
        let around = &scopes[..scopes.len() - 1];
        let mut own = Names::default();
        for st in stmts {
            if let StmtKind::Defer(put_off) = &st.kind {
                let (mut written, mut addressed) = (Names::default(), Names::default());
                stmt_names_written(put_off, &mut written, &mut addressed);
                for name in written.union(&addressed).filter(|n| !own.contains(*n)) {
                    if let Some(depth) = around.iter().rposition(|s| s.contains_key(name)) {
                        self.end_narrowing(name, depth);
                    }
                }
            }
            own.extend(names_declared(st));
        }
    }

    /// Leave the innermost scope, warning about each of its variables that was never read.
    ///
    /// One that holds a failure is refused instead, whatever its name: only `_ =` ignores a failure.
    fn close_scope(&mut self, mod_id: ModuleId, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<(), Diagnostic> {
        if let Some(popped) = scopes.pop() {
            let lost = popped.iter().filter(|(_, lv)| !lv.used && self.types.holds_failure(&lv.ty));
            if let Some((at, name, ty)) = lost.filter_map(|(name, lv)| Some((lv.decl_span?, name, &lv.ty))).min_by_key(|(at, ..)| at.start()) {
                return Err(self.err(mod_id, at, format!("`{name}` holds a failure ({}) and is never used; only `_ =` ignores a failure", self.types.display_ty(ty))));
            }
            let mut unused: Vec<(Span, String)> = popped
                .into_iter()
                .filter_map(|(name, lv)| {
                    if !lv.used && !name.starts_with('_') {
                        lv.decl_span.map(|sp| (sp, name))
                    } else {
                        None
                    }
                })
                .collect();
            unused.sort_by_key(|(sp, _)| sp.start());
            for (sp, name) in unused {
                self.warnings.push(self.err(
                    mod_id,
                    sp,
                    format!("unused variable '{name}' (prefix with '_' to silence)"),
                ));
            }
        }
        Ok(())
    }

    /// What to say of a loop with `try` over what cannot fail.
    fn nothing_fails(over: &str) -> String {
        format!("nothing can fail in going through {over}, and this loop says `try`")
    }

    /// `loop x in it { body }` over an iterator, checked as its expansion:
    ///
    /// ```text
    /// loop {
    ///     let x = it.next()          // a `?T`
    ///     if x == null { break }
    ///     body                       // x is a T here
    /// }
    /// ```
    ///
    /// A variable, field, element or dereferenced pointer after `in` is advanced where it is, which is
    /// found once, before the loop; anything else is held in a local of the loop. `loop i, x` counts the
    /// steps.
    #[allow(clippy::too_many_arguments)]
    fn check_iterator_loop(
        &mut self,
        mod_id: ModuleId,
        stmt: &Stmt,
        label: &Option<String>,
        index_var: &Option<String>,
        var: &str,
        tried: bool,
        iterable: &Expr,
        body: &Block,
        held: &TypedExpr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        in_loop: bool,
    ) -> Result<TypedStmt, Diagnostic> {
        let ty = &held.ty;
        let sp = iterable.span;
        let ex = |kind: ExprKind| Expr { kind, span: sp };
        let st = |kind: StmtKind| Stmt { kind, span: stmt.span };
        let id = stmt.span.start();
        // A place: a variable, or a field, an element or what a pointer points to (BUGS 191), which another
        // turn might find elsewhere (BUG 513).
        let in_place = matches!(iterable.kind, ExprKind::Ident(_));
        let by_address = !in_place && (Self::is_place(held) || root_name(iterable).is_some());
        let iter_name = format!("{LOOP_ITER}{id}");
        let next_name = format!("next#{id}");
        let count_name = format!("count#{id}");
        let source = if in_place { iterable.clone() } else { ex(ExprKind::Ident(iter_name.clone())) };
        // A dot goes through a pointer to a record by itself.
        let source = if by_address && !matches!(ty.base(), Ty::Struct(_)) { ex(ExprKind::Deref(Box::new(source))) } else { source };
        let next_call = ex(ExprKind::Call {
            callee: Box::new(ex(ExprKind::Field { base: Box::new(source), name: "next".to_string() })),
            type_args: Vec::new(),
            args: Vec::new(),
        });
        let next_call = if tried { ex(ExprKind::Try(Box::new(next_call))) } else { next_call };
        // An iterator is a value whose `next` gives a `?T`, or with `try` a `?T ! E`.
        scopes.push(HashMap::default());
        if !in_place {
            let ty = if by_address { Ty::Ptr(Box::new(ty.clone())) } else { ty.clone() };
            self.declare_local(scopes, iter_name.clone(), LocalVar::new(ty, true));
        }
        let mark = self.narrowed.len();
        let checked = self.check_expr(mod_id, &next_call, None, scopes, ret_ty, type_subst);
        self.narrowed.truncate(mark);
        scopes.pop();
        if let Ok(TypedExpr { ty: Ty::ErrorUnion { ok, err }, .. }) = &checked
            && matches!(**ok, Ty::Optional(_))
        {
            return Err(self.err(mod_id, sp, format!("`next` of `{}` can fail with {}, and this loop has no `try`", self.types.display_ty(ty), self.types.display_ty(err))));
        }
        if tried && self.has_method(mod_id, ty, "next") && let Err(why) = checked {
            // An iterator whose `next` gives a `?T`.
            let sure = why.message.starts_with("try expects T ! E, found ?");
            return Err(if sure { self.err(mod_id, sp, Self::nothing_fails(&format!("a `{}`", self.types.display_ty(ty)))) } else { why });
        }
        if !matches!(&checked, Ok(t) if matches!(t.ty, Ty::Optional(_))) {
            // A collection gives its iterators by method: point at one.
            let shown = match &iterable.kind {
                ExprKind::Ident(n) => n.clone(),
                _ => "it".to_string(),
            };
            let hint = ["iter", "keys"]
                .iter()
                .find(|m| self.has_method(mod_id, ty, m))
                .map(|m| format!("; try `{shown}.{m}()`"))
                .unwrap_or_default();
            return Err(self.err(
                mod_id,
                sp,
                format!(
                    "cannot loop over `{}`: it is not a slice, a range or an `Iterator` (it needs `fn next(self) -> ?T`){hint}",
                    self.types.display_ty(ty)
                ),
            ));
        }
        let mut steps = vec![
            st(StmtKind::Let { mutable: false, name: next_name.clone(), ty: None, init: next_call }),
            st(StmtKind::If {
                cond: Box::new(ex(ExprKind::Binary {
                    op: BinaryOp::Eq,
                    wrapping: false,
                    left: Box::new(ex(ExprKind::Ident(next_name.clone()))),
                    right: Box::new(ex(ExprKind::Null)),
                })),
                then_block: Block { stmts: vec![st(StmtKind::Break(None))], span: stmt.span },
                else_branch: None,
            }),
        ];
        let mut outer = Vec::new();
        if !in_place {
            let init = if by_address { ex(ExprKind::AddrOf(Box::new(iterable.clone()))) } else { iterable.clone() };
            outer.push(st(StmtKind::Let { mutable: true, name: iter_name, ty: None, init }));
        }
        if let Some(iv) = index_var {
            outer.push(st(StmtKind::Let { mutable: true, name: count_name.clone(), ty: None, init: ex(ExprKind::Int(0)) }));
            if iv != "_" {
                steps.push(st(StmtKind::Let { mutable: false, name: iv.clone(), ty: None, init: ex(ExprKind::Ident(count_name.clone())) }));
            }
            steps.push(st(StmtKind::Assign { target: Box::new(ex(ExprKind::Ident(count_name))), op: AssignOp::AddAssign, value: ex(ExprKind::Int(1)) }));
        }
        if var != "_" {
            steps.push(st(StmtKind::Let { mutable: false, name: var.to_string(), ty: None, init: ex(ExprKind::Ident(next_name)) }));
        }
        steps.push(st(StmtKind::Block(body.clone())));
        outer.push(st(StmtKind::Loop { label: label.clone(), kind: Box::new(LoopKind::Infinite), body: Block { stmts: steps, span: body.span } }));
        let before = self.warnings.len();
        let res = self.check_stmt(mod_id, &st(StmtKind::Block(Block { stmts: outer, span: stmt.span })), scopes, ret_ty, type_subst, in_loop);
        // A loop's own variables are not `let`s the program wrote: no unused-variable warning.
        let quiet: Vec<String> = [Some(var.to_string()), index_var.clone()].into_iter().flatten().map(|n| format!("unused variable '{n}'")).collect();
        let mut i = before;
        while i < self.warnings.len() {
            if self.warnings[i].span == stmt.span && quiet.iter().any(|q| self.warnings[i].message.starts_with(q.as_str())) {
                self.warnings.remove(i);
            } else {
                i += 1;
            }
        }
        // For an editor: the name after `in` is the iterator, and not what the steps made from it are.
        if let Some(lint) = self.snode_lint {
            lint.typed(mod_id, sp, ty);
        }
        res
    }

    /// `why` for the statement at `span`. A length and a generic value are worked out when compiling, where no
    /// local variable is seen: one written there is not a name nothing has, and is told as what it is.
    fn of_a_local(&self, mod_id: ModuleId, span: Span, scopes: &[HashMap<String, LocalVar>], mut why: Diagnostic) -> Diagnostic {
        if let Some(name) = self.local_not_seen(mod_id, span, scopes, &why) {
            why.message = format!("`{name}` is a local variable, which has no value yet when this is worked out, in compiling: a type, a number or a constant (`let N = 4` outside every function) can stand here");
        }
        why
    }

    /// The local variable that `why`, told of a place in `span`, takes for a name nothing has.
    fn local_not_seen<'a>(&self, mod_id: ModuleId, span: Span, scopes: &[HashMap<String, LocalVar>], why: &'a Diagnostic) -> Option<&'a str> {
        let name = why.message.strip_prefix("undefined symbol '")?.split('\'').next()?;
        let here = why.file_name == self.mod_envs[mod_id].file_name && (span.start()..=span.end()).contains(&why.span.start());
        (here && Self::lookup_var(scopes, name).is_some()).then_some(name)
    }

    fn check_stmt(
        &mut self,
        mod_id: ModuleId,
        stmt: &Stmt,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        in_loop: bool,
    ) -> Result<TypedStmt, Diagnostic> {
        if crate::stack::nesting_too_deep() {
            return Err(self.err(mod_id, stmt.span, crate::stack::TOO_DEEP));
        }
        // Running the deferred statements is part of leaving a scope, so a `defer` that
        // itself leaves the scope has no meaning (and lowering it would never finish).
        if self.in_defer && matches!(stmt.kind, StmtKind::Return(_)) {
            return Err(self.err(mod_id, stmt.span, "'return' is not allowed inside 'defer'"));
        }
        if self.in_fixed
            && let (StmtKind::Return(_), _) | (StmtKind::Break(_) | StmtKind::Continue(_), false) = (&stmt.kind, in_loop)
        {
            let word = match stmt.kind {
                StmtKind::Return(_) => "return",
                StmtKind::Break(_) => "break",
                _ => "continue",
            };
            return Err(self.err(mod_id, stmt.span, format!("'{word}' cannot leave a `$`, whose value is worked out when compiling")));
        }
        let outer_in_loop = std::mem::replace(&mut self.in_loop, in_loop);
        let res = self.check_stmt_inner(mod_id, stmt, scopes, ret_ty, type_subst, in_loop).map_err(|why| self.of_a_local(mod_id, stmt.span, scopes, why));
        self.in_loop = outer_in_loop;
        // An assigned variable holds what was assigned: what was known of it ends, after its
        // new value (which may read the old, as `node = node.next` does) was checked.
        if let StmtKind::Assign { target, .. } = &stmt.kind
            && let ExprKind::Ident(n) = &target.kind
            && let Some(depth) = scopes.iter().rposition(|s| s.contains_key(n))
        {
            self.end_narrowing(n, depth);
        }
        res
    }

    /// Check a function body with none of the enclosing function's loops, labels or `defer`, and
    /// not as a test's.
    fn with_fresh_fn_context<T>(&mut self, check: impl FnOnce(&mut Self) -> T) -> T {
        let labels = std::mem::take(&mut self.loop_labels);
        let broken = std::mem::take(&mut self.loop_broken);
        let in_loop = std::mem::replace(&mut self.in_loop, false);
        let in_defer = std::mem::replace(&mut self.in_defer, false);
        let in_fixed = std::mem::replace(&mut self.in_fixed, false);
        let in_test = std::mem::replace(&mut self.in_test, false);
        let bench = self.bench.take();
        let checking = self.checking.take();
        let promised = std::mem::take(&mut self.promised);
        let loop_vars = std::mem::take(&mut self.loop_vars);
        // By their places in the file: the same generic body may be open for other types.
        let endless = std::mem::take(&mut self.endless_loops);
        let exhaustive = std::mem::take(&mut self.exhaustive_matches);
        let out = check(self);
        self.endless_loops = endless;
        self.exhaustive_matches = exhaustive;
        self.loop_labels = labels;
        self.loop_broken = broken;
        self.in_loop = in_loop;
        self.in_defer = in_defer;
        self.in_fixed = in_fixed;
        self.in_test = in_test;
        self.bench = bench;
        self.checking = checking;
        self.promised = promised;
        self.loop_vars = loop_vars;
        out
    }

    /// Check a branch of an `if`, a `match` or a `catch` used for its value. It gives one, or it
    /// leaves (`TypedExpr::leaves`), and then its type is for the caller to say.
    fn check_branch(
        &mut self,
        mod_id: ModuleId,
        e: &Expr,
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        self.is_branch = matches!(e.kind, ExprKind::IfExpr { .. } | ExprKind::MatchExpr { .. } | ExprKind::Block { .. });
        self.check_expr(mod_id, e, expected, scopes, ret_ty, type_subst)
    }

    /// The error for an `if` or `match` (`what`) used for its value, of which every branch leaves.
    fn no_branch_gives(&self, mod_id: ModuleId, span: Span, what: &str) -> Diagnostic {
        self.err(mod_id, span, format!("every branch of this '{what}' leaves, so it has no value; write it as a statement"))
    }

    /// The last statement of a `catch`'s block, an `if` with an `else`, a `match` or a block, read
    /// as the value the block gives. `None` where it leaves on every way through it, or is no value.
    fn handler_value(st: &Stmt) -> Option<Expr> {
        fn block_leaves(b: &Block) -> bool {
            b.stmts.last().is_some_and(leaves)
        }
        fn leaves(st: &Stmt) -> bool {
            match &st.kind {
                StmtKind::Return(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { .. } => true,
                StmtKind::Block(b) => block_leaves(b),
                StmtKind::If { then_block, else_branch: Some(other), .. } => {
                    block_leaves(then_block)
                        && match &**other {
                            ElseBranch::Block(b) => block_leaves(b),
                            ElseBranch::ElseIf(s) => leaves(s),
                        }
                }
                StmtKind::Match { arms, .. } => arms.iter().all(|a| block_leaves(&a.body)),
                _ => false,
            }
        }
        if !matches!(st.kind, StmtKind::If { .. } | StmtKind::Match { .. } | StmtKind::Block(_)) || leaves(st) {
            return None;
        }
        let block = Block { stmts: vec![st.clone()], span: st.span };
        crate::parser::block_value("", block, "a 'catch' handler").ok()
    }

    /// Whether control can never run off the end of `block`: a statement of it always
    /// returns, breaks or continues, or never finishes. Call it after the block is checked.
    fn block_always_exits(&self, mod_id: ModuleId, block: &Block) -> bool {
        block.stmts.iter().any(|s| self.stmt_always_exits(mod_id, s))
    }

    fn stmt_always_exits(&self, mod_id: ModuleId, stmt: &Stmt) -> bool {
        let key = (mod_id, stmt.span.start(), stmt.span.end());
        match &stmt.kind {
            StmtKind::Return(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { .. } => true,
            StmtKind::Block(b) => self.block_always_exits(mod_id, b),
            StmtKind::If {
                then_block,
                else_branch: Some(els),
                ..
            } => {
                self.block_always_exits(mod_id, then_block)
                    && match els.as_ref() {
                        ElseBranch::Block(b) => self.block_always_exits(mod_id, b),
                        ElseBranch::ElseIf(s) => self.stmt_always_exits(mod_id, s),
                    }
            }
            StmtKind::Match { arms, .. } => {
                self.exhaustive_matches.contains(&key)
                    && arms.iter().all(|a| self.block_always_exits(mod_id, &a.body))
            }
            StmtKind::Loop { .. } | StmtKind::Expr(_) => self.endless_loops.contains(&key),
            _ => false,
        }
    }

    /// A function that returns a value must not be able to reach the end of its body:
    /// it would hand back whatever the return register happened to hold.
    fn require_return(&self, mod_id: ModuleId, body: &Block, ret_ty: &Ty) -> Result<(), Diagnostic> {
        if *ret_ty == Ty::Void || self.block_always_exits(mod_id, body) {
            return Ok(());
        }
        let span = body.stmts.last().map_or(body.span, |s| s.span);
        Err(self.err(
            mod_id,
            span,
            format!(
                "this function can reach its end without returning a value of type {}; add a '{}'",
                self.types.display_ty(ret_ty),
                if ret_ty.gives_nothing() { "return ok()" } else { "return" }
            ),
        ))
    }

    /// Refuse `p.*.x` and `p.*[i]` where `p.x` and `p[i]` are the same: each thing is written one way.
    /// `base` is what the dot or the brackets `then` follow, checked as `tb`.
    fn star_needed(&self, mod_id: ModuleId, span: Span, base: &Expr, tb: &TypedExpr, then: &str) -> Result<(), Diagnostic> {
        let (ExprKind::Deref(p), TypedExprKind::Deref(_)) = (&base.kind, &tb.kind) else { return Ok(()) };
        let goes_through = match tb.ty.base() {
            Ty::Array { .. } | Ty::Slice(_) => true,
            Ty::Struct(_) => then.starts_with('.'),
            _ => false,
        };
        if !goes_through {
            return Ok(());
        }
        let (what, p) = (if then.starts_with('.') { "a dot goes" } else { "brackets go" }, written(p).unwrap_or_default());
        Err(self.err(mod_id, span, format!("{what} through a pointer without the `.*`: write `{p}{then}`")))
    }

    /// The error for reading a field `name` that the record `id` has not.
    fn no_field(&self, mod_id: ModuleId, span: Span, id: StructId, name: &str) -> Diagnostic {
        let sdef = &self.types.structs[id];
        if sdef.name.starts_with('(') {
            let last = sdef.fields.len() - 1;
            return self.err(mod_id, span, format!("{} has no part `.{name}`: they are `.0` to `.{last}`", sdef.name));
        }
        let ty = Ty::Struct(id);
        let home = self.type_origin.get(&ty).copied().unwrap_or(mod_id);
        let method = self.type_base_name(&ty).is_some_and(|of| self.mod_envs[home].symbols.contains_key(&format!("{of}.{name}")));
        let hint = if method { format!("; it is a method, which is called: `x.{name}(...)`") } else { near_or_all(name, "fields", sdef.fields.iter().map(|f| f.name.as_str())) };
        self.err(mod_id, span, format!("struct '{}' has no field '{}'{}", sdef.name, name, hint))
    }

    /// The error for brackets on `tb`, a pointer to one thing with nothing in it to count.
    fn no_items(&self, mod_id: ModuleId, span: Span, base: &Expr, tb: &TypedExpr) -> Diagnostic {
        let what = written(base).map_or("this".to_string(), |w| format!("`{w}`"));
        let message = match tb.ty.base() {
            Ty::Ptr(to) => {
                let to = self.types.display_ty(to);
                format!("{what} points to one {to}, so there is nothing to count along; a pointer into a row of them is a `^{to}`")
            }
            _ => format!("cannot index into type {}", self.types.display_ty(&tb.ty)),
        };
        self.err(mod_id, span, message)
    }

    /// The type of a `let` or `var`: the one written, which its value must have, or else the value's.
    fn binding_type(&self, mod_id: ModuleId, span: Span, name: &str, written: Option<Ty>, value: &Ty) -> Result<Ty, Diagnostic> {
        let ty = written.unwrap_or_else(|| value.clone());
        if ty == *value {
            return Ok(ty);
        }
        let (expected, found) = (self.types.display_ty(&ty), self.types.display_ty(value));
        Err(self.err(mod_id, span, format!("type mismatch in binding '{name}': expected {expected}, found {found}{}", self.types_note(&ty, value))))
    }

    /// Whether an assignment can store into `te`: a variable, a dereference, or a field or
    /// element of one. Anything else is a temporary value with no storage to change.
    fn is_place(te: &TypedExpr) -> bool {
        match &te.kind {
            TypedExprKind::Local(_) | TypedExprKind::Global(_) | TypedExprKind::Deref(_) => true,
            TypedExprKind::Field {
                base,
                is_ptr_auto_deref,
                ..
            }
            | TypedExprKind::BitField {
                base,
                is_ptr_auto_deref,
                ..
            } => *is_ptr_auto_deref || Self::is_place(base),
            TypedExprKind::Index { base, .. } => {
                !matches!(base.ty.base(), Ty::Array { .. }) || Self::is_place(base)
            }
            _ => false,
        }
    }

    fn check_stmt_inner(
        &mut self,
        mod_id: ModuleId,
        stmt: &Stmt,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        in_loop: bool,
    ) -> Result<TypedStmt, Diagnostic> {
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                init,
            } => {
                let expected = match ty {
                    Some(te) => Some(self.resolve_type(mod_id, te, type_subst)?),
                    None => None,
                };
                let typed_init =
                    self.check_expr(mod_id, init, expected.as_ref(), scopes, ret_ty, type_subst)?;
                let var_ty = self.binding_type(mod_id, stmt.span, name, expected, &typed_init.ty)?;
                let track = self.warns_in(mod_id) && type_subst.is_empty();
                let mut lv = if track {
                    LocalVar::tracked(var_ty.clone(), *mutable, stmt.span)
                } else {
                    LocalVar::new(var_ty.clone(), *mutable)
                };
                // A variable of a loop over an iterator (`check_iterator_loop`).
                let of_loop = match &init.kind {
                    ExprKind::Ident(from) if from.starts_with("next#") => Some(Origin::Given),
                    ExprKind::Ident(from) if from.starts_with("count#") => Some(Origin::Count),
                    _ => None,
                };
                lv.origin = of_loop.unwrap_or(lv.origin);
                self.declare_local(scopes, name.clone(), lv);
                if of_loop.is_some() {
                    self.note_loop_var(name, scopes);
                }
                Ok(TypedStmt::Let {
                    name: name.clone(),
                    ty: var_ty,
                    init: typed_init,
                    fixed: !*mutable,
                })
            }
            StmtKind::LetPattern { mutable, pattern, init } => {
                let typed_init = self.check_expr(mod_id, init, None, scopes, ret_ty, type_subst)?;
                let real = Self::is_place(&typed_init);
                if real && pattern.has_view() {
                    self.address_taken(init, scopes);
                }
                let at = pattern::PatternAt { mod_id, span: stmt.span, ret_ty, type_subst };
                let typed = self.check_pattern(&at, pattern, &typed_init.ty, (real, false, *mutable), scopes)?;
                if !self.cannot_fail(&typed, &typed_init.ty) {
                    let word = if *mutable { "var" } else { "let" };
                    return Err(self.err(
                        mod_id,
                        pattern.span().unwrap_or(stmt.span),
                        format!("this pattern does not match every {}, and a `{word}` takes one that cannot fail: use a `match`", self.types.display_ty(&typed_init.ty)),
                    ));
                }
                let typed_init = if typed.points_in() { at_its_place(typed_init) } else { typed_init };
                Ok(TypedStmt::LetPattern { pattern: Box::new(typed), init: typed_init, fixed: !*mutable })
            }
            StmtKind::Assign { target, op, value } => {
                // Explicit discard: `_ = expr` (also opts out of must-use error union check)
                if *op == AssignOp::Assign && matches!(&target.kind, ExprKind::Ident(n) if n == "_") {
                    let typed_val =
                        self.check_expr(mod_id, value, None, scopes, ret_ty, type_subst)?;
                    return Ok(TypedStmt::Expr(typed_val));
                }
                if let ExprKind::Field { base, name } = &target.kind
                    && name.len() > 1
                    && name.bytes().all(|b| LETTERS.iter().any(|set| set.contains(&b)))
                    && let Some(done) = self.assign_letters(mod_id, stmt.span, target, base, name, *op, value, scopes, ret_ty, type_subst)?
                {
                    return Ok(done);
                }
                // The target is the variable, `?T` as declared, not a value it is known to hold.
                let whole_var = matches!(target.kind, ExprKind::Ident(_));
                let outer_no_narrowing = std::mem::replace(&mut self.no_narrowing, whole_var);
                let typed_target = self.check_expr(mod_id, target, None, scopes, ret_ty, type_subst);
                self.no_narrowing = outer_no_narrowing;
                let typed_target = typed_target?;
                // A `let` cannot change through its name, whole or in part (`x = ..`, `s.a = ..`,
                // `arr[i] += ..`), whether it is a local, a parameter or a module-level `let`.
                // Writes through a pointer (`p.a`, `slice[i]`) are not rooted in a binding.
                if let Some(name) = self.immutable_assignment_root(&typed_target, scopes) {
                    let whole = matches!(
                        typed_target.kind,
                        TypedExprKind::Local(_) | TypedExprKind::Global(_)
                    );
                    return Err(self.err(
                        mod_id,
                        target.span,
                        Self::not_assigned(&name, whole, scopes),
                    ));
                }
                if Self::byte_of_text(&typed_target) {
                    let bytes = text_bytes(target);
                    return Err(self.err(mod_id, target.span, format!("cannot assign to a byte of a str: a text is read and not written. Its bytes, to write, are had with {bytes}")));
                }
                // `s.len` and `s.ptr` read like fields, so say what to do instead.
                let slice_part = match &typed_target.kind {
                    TypedExprKind::SliceLen(_) => Some("len"),
                    TypedExprKind::SlicePtr(_) => Some("ptr"),
                    _ => None,
                };
                if let Some(part) = slice_part {
                    return Err(self.err(
                        mod_id,
                        target.span,
                        format!(
                            "cannot assign to a slice's '{part}'; a slice's 'len' and 'ptr' are read-only. Reslice instead, e.g. `s = s[a..b]`"
                        ),
                    ));
                }
                if !Self::is_place(&typed_target) {
                    return Err(self.err(
                        mod_id,
                        target.span,
                        "cannot assign to this expression; the target must be a variable, a dereference, or a field or element of one",
                    ));
                }
                let is_shift = matches!(op, AssignOp::ShlAssign | AssignOp::ShrAssign);
                let bare_literal = matches!(value.kind, ExprKind::Int(_) | ExprKind::UInt(_));
                // `v *= 2.0`: a number beside an array is of its elements' type.
                let on_arrays = *op != AssignOp::Assign && matches!(typed_target.ty.base(), Ty::Array { .. });
                let number = on_arrays && self.takes_its_type(mod_id, value, scopes);
                let typed_val = self.check_side(
                    mod_id,
                    value,
                    if is_shift && !bare_literal { None } else if number { Some(element_of(&typed_target.ty)) } else { Some(&typed_target.ty) },
                    scopes,
                    ret_ty,
                    type_subst,
                )?;
                if on_arrays {
                    let wraps = matches!(op, AssignOp::AddWrapAssign | AssignOp::SubWrapAssign | AssignOp::MulWrapAssign);
                    let bop = compound_binary_op(*op).expect("not a plain `=`");
                    self.arithmetic_on_arrays(mod_id, stmt.span, value.span, (bop, wraps), &typed_target, &typed_val)?;
                    return Ok(TypedStmt::Assign { target: Box::new(typed_target), op: *op, value: typed_val, line: stmt.span.line() });
                }
                if is_shift && typed_target.ty.is_int() && typed_val.ty.is_int() {
                    self.check_shift_amount(mod_id, &typed_target.ty, &typed_val, value.span)?;
                } else if typed_target.ty != typed_val.ty && compound_binary_op(*op).is_none_or(|bop| operator_accepts(bop, &typed_target.ty).0) {
                    return Err(self.err(
                        mod_id,
                        stmt.span,
                        format!(
                            "assignment type mismatch: expected {}, found {}{}",
                            self.types.display_ty(&typed_target.ty),
                            self.types.display_ty(&typed_val.ty),
                            self.types_note(&typed_target.ty, &typed_val.ty)
                        ),
                    ));
                }
                // `x op= y` is `x = x op y`, so the operator must take the target's type, as it
                // must in the expression.
                if let Some(bop) = compound_binary_op(*op) {
                    let (allowed, wants) = operator_accepts(bop, &typed_target.ty);
                    if !allowed {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!(
                                "operator '{}=' requires {} operands, found {}{}",
                                binary_op_symbol(bop),
                                wants,
                                self.types.display_ty(&typed_target.ty),
                                Self::how_to_open(&typed_target.ty)
                            ),
                        ));
                    }
                    if typed_target.ty.is_int()
                        && matches!(bop, BinaryOp::Div | BinaryOp::Mod)
                        && self.const_int_in_type(&typed_val) == Some(0)
                    {
                        let what = if bop == BinaryOp::Div { "division" } else { "remainder" };
                        return Err(self.err(mod_id, value.span, format!("{what} by zero: the divisor is always 0")));
                    }
                }
                let wraps = matches!(
                    op,
                    AssignOp::AddWrapAssign | AssignOp::SubWrapAssign | AssignOp::MulWrapAssign
                );
                if wraps && !typed_target.ty.is_int() {
                    return Err(self.err(
                        mod_id,
                        stmt.span,
                        format!(
                            "a wrapping assignment needs an integer on the left, found {}",
                            self.types.display_ty(&typed_target.ty)
                        ),
                    ));
                }
                if matches!(typed_target.kind, TypedExprKind::BitField { .. }) {
                    let name = match &target.kind {
                        ExprKind::Field { name, .. } => name.clone(),
                        _ => "?".to_string(),
                    };
                    return self.bit_field_assign(mod_id, stmt.span, &name, typed_target, *op, typed_val);
                }
                Ok(TypedStmt::Assign {
                    target: Box::new(typed_target),
                    op: *op,
                    value: typed_val,
                    line: stmt.span.line(),
                })
            }
            StmtKind::Expr(e) => {
                let te = self.check_expr(mod_id, e, None, scopes, ret_ty, type_subst)?;
                // `testing.skip(why)` ends the test: what follows it is not reached.
                if let Some(skip) = self.skip_named(mod_id, e)
                    && matches!(te.kind, TypedExprKind::Call { fn_id, .. } if fn_id == skip)
                {
                    self.endless_loops.insert((mod_id, stmt.span.start(), stmt.span.end()));
                    let text = format!("unreachable code reached at {}\n", self.file_and_line(mod_id, stmt.span));
                    return Ok(TypedStmt::Block(TypedBlock::made(vec![TypedStmt::Expr(te), TypedStmt::Panic { msg: None, text }])));
                }
                // Statements may follow one another on a line, so a stray value there
                // (`let total = price discount`) is a statement of its own; say so.
                if has_no_effect(e) {
                    self.warnings.push(self.err(
                        mod_id,
                        stmt.span,
                        "this expression has no effect; its value is thrown away".to_string(),
                    ));
                }
                if self.types.holds_failure(&te.ty) {
                    let of = match &e.kind {
                        ExprKind::Call { callee, .. } => dotted(callee).map(|name| format!(" of {name}")),
                        _ => None,
                    };
                    let ty = self.types.display_ty(&te.ty);
                    return Err(self.err(mod_id, stmt.span, format!("unused result{} ({ty}); only `_ =` ignores a failure", of.unwrap_or_default())));
                }
                Ok(TypedStmt::Expr(te))
            }
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let tc =
                    self.check_expr(mod_id, cond, Some(&Ty::Bool), scopes, ret_ty, type_subst)?;
                if tc.ty != Ty::Bool {
                    return Err(self.no_condition(mod_id, cond.span, "'if' condition", &tc.ty));
                }
                // Each branch knows what the condition shows when it leads there, and starts
                // from what was known before the `if`: an assignment in one branch does not
                // reach the other. After it, a fact holds only if both branches kept it.
                // One the type parameters rule out only has its names looked up.
                let always = self.settled(mod_id, cond, &tc, scopes, type_subst);
                let before: Vec<usize> = self.narrowed.iter().map(|n| n.levels).collect();
                let mark = self.assume(mod_id, cond, true, scopes);
                let tb = match always {
                    Some(false) => self.untaken_block(mod_id, then_block, scopes, type_subst).map(|()| TypedBlock::made(Vec::new())),
                    _ => self.check_block(mod_id, then_block, scopes, ret_ty, type_subst, in_loop),
                };
                let then_exit = self.block_exit.take().unwrap_or_default();
                self.narrowed.truncate(mark);
                let tb = tb?;
                let after_then: Vec<usize> = self.narrowed.iter().map(|n| n.levels).collect();
                for (n, &l) in self.narrowed.iter_mut().zip(&before) {
                    n.levels = l;
                }
                let mark = self.assume(mod_id, cond, false, scopes);
                let (eb, else_exit) = match else_branch {
                    None => (Ok(None), self.known_levels(scopes.len())),
                    Some(b) if always == Some(true) => (self.untaken_else(mod_id, b, scopes, type_subst).map(|()| None), HashMap::default()),
                    Some(b) => match b.as_ref() {
                        ElseBranch::Block(blk) => {
                            let r = self.check_block(mod_id, blk, scopes, ret_ty, type_subst, in_loop).map(Some);
                            (r, self.block_exit.take().unwrap_or_default())
                        }
                        ElseBranch::ElseIf(elif_stmt) => {
                            let r = self
                                .check_stmt(mod_id, elif_stmt, scopes, ret_ty, type_subst, in_loop)
                                .map(|st| Some(TypedBlock::made(vec![st])));
                            (r, self.known_levels(scopes.len()))
                        }
                    },
                };
                self.narrowed.truncate(mark);
                let eb = eb?;
                for (n, &l) in self.narrowed.iter_mut().zip(&after_then) {
                    n.levels = n.levels.min(l);
                }
                // After the `if`, a variable is known to hold a value if it does at the end of
                // every branch that can get there: `if p == null { return }` leaves only the
                // other way, and `if p == null { p = find() if p == null { return } }` both.
                let then_leaves = always == Some(false) || self.block_always_exits(mod_id, then_block);
                let else_leaves = match else_branch.as_deref() {
                    _ if always == Some(true) => true,
                    Some(ElseBranch::Block(blk)) => self.block_always_exits(mod_id, blk),
                    Some(ElseBranch::ElseIf(s)) => self.stmt_always_exits(mod_id, s),
                    None => false,
                };
                let joined: HashMap<(String, usize), usize> = match (then_leaves, else_leaves) {
                    (true, true) => HashMap::default(),
                    (true, false) => else_exit,
                    (false, true) => then_exit,
                    (false, false) => then_exit
                        .into_iter()
                        .filter_map(|(k, l)| else_exit.get(&k).map(|&m| (k, l.min(m))))
                        .collect(),
                };
                for (at, levels) in joined {
                    if levels > self.narrow_levels(&at.0, at.1) && !self.addr_taken.contains(&at) {
                        self.narrowed.push(Narrow { name: at.0, depth: at.1, levels });
                    }
                }
                self.hint_chain(mod_id, stmt.span, cond, then_block, else_branch.as_deref(), scopes, type_subst);
                if let Some(taken) = always {
                    return Ok(TypedStmt::Block(if taken { tb } else { eb.unwrap_or_else(|| TypedBlock::made(Vec::new())) }));
                }
                Ok(TypedStmt::If {
                    cond: Box::new(tc),
                    then_block: tb,
                    else_block: eb,
                })
            }
            StmtKind::Loop { label, kind, body } => {
                let cond = if let LoopKind::While(c) = &**kind { Some(c) } else { None };
                if let LoopKind::Each { index_var: Some(index), var, .. } = &**kind
                    && index == var
                    && var != "_"
                {
                    return Err(self.err(mod_id, stmt.span, format!("`{var}` cannot be both the number and the item of a turn: `loop i, x in xs` counts in `i`")));
                }
                self.forget_for_loop(kind, body, scopes);
                // `loop v in Level`: the variant each turn has, and what gives it.
                let mut walked: Option<(String, UnionId, TypedExpr)> = None;
                let typed_kind = match &**kind {
                    LoopKind::Infinite => TypedLoopKind::Infinite,
                    LoopKind::While(cond) => {
                        let tc = self.check_expr(
                            mod_id,
                            cond,
                            Some(&Ty::Bool),
                            scopes,
                            ret_ty,
                            type_subst,
                        )?;
                        if tc.ty != Ty::Bool {
                            return Err(self.no_condition(mod_id, cond.span, "loop condition", &tc.ty));
                        }
                        TypedLoopKind::While(tc)
                    }
                    LoopKind::Range { var, start, end, through } => {
                        let ts = self.check_expr(
                            mod_id,
                            start,
                            Some(&Ty::I64),
                            scopes,
                            ret_ty,
                            type_subst,
                        )?;
                        let te = self.check_expr(
                            mod_id,
                            end,
                            Some(&Ty::I64),
                            scopes,
                            ret_ty,
                            type_subst,
                        )?;
                        for (bound, at) in [(&ts, start.span), (&te, end.span)] {
                            if bound.ty != Ty::I64 {
                                let (found, note) = (self.types.display_ty(&bound.ty), self.types_note(&Ty::I64, &bound.ty));
                                return Err(self.err(mod_id, at, format!("a range counts in i64, and this bound is {found}{note}")));
                            }
                        }
                        // What is written out is known to run backwards, or to have a last number that cannot be counted past. (`5..5`
                        // has no turn and is let be: what writes code for every size comes to it.)
                        if let (Some(a), Some(b)) = (written_number(start), written_number(end))
                            && a > b
                        {
                            let dots = if *through { "..=" } else { ".." };
                            return Err(self.err(mod_id, start.span.merge(end.span), format!("`{a}{dots}{b}` holds no number: a range counts up; `iter.down` of `std.iter` counts down")));
                        }
                        if *through && written_number(end) == Some(i64::MAX) {
                            return Err(self.err(mod_id, end.span, "a loop cannot count through the largest i64"));
                        }
                        TypedLoopKind::Range {
                            var: var.clone(),
                            start: ts,
                            end: te,
                            through: *through,
                        }
                    }
                    LoopKind::Each { index_var, var, view, tried, iterable } if let Some(ty) = self.type_written(mod_id, iterable, scopes, type_subst) => {
                        if *view || *tried {
                            let shown = self.types.display_ty(&ty);
                            let why = if *view { format!("`&{var}` needs items that lie in memory, and the variants of `{shown}` do not") } else { Self::nothing_fails(&format!("the variants of `{shown}`")) };
                            return Err(self.err(mod_id, iterable.span, why));
                        }
                        let Ty::Union(uid) = ty else {
                            return Err(self.err(mod_id, iterable.span, format!("a loop goes through the variants of a choice, and `{}` is not one", self.types.display_ty(&ty))));
                        };
                        if let Some(v) = self.types.unions[uid].variants.iter().find(|v| !v.payload_tys.is_empty()) {
                            return Err(self.err(
                                mod_id,
                                iterable.span,
                                format!("a loop goes through a choice whose variants carry nothing, and `{}.{}` carries a value", self.types.unions[uid].name, v.name),
                            ));
                        }
                        let number = |n: i64| TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(n), at: NOWHERE };
                        let count = match index_var {
                            Some(iv) if iv != "_" => iv.clone(),
                            _ => format!("at#{}", stmt.span.start()),
                        };
                        if var != "_" {
                            walked = Some((var.clone(), uid, self.choice_at(uid, &count)));
                        }
                        TypedLoopKind::Range { var: count, start: number(0), end: number(self.types.unions[uid].variants.len() as i64), through: false }
                    }
                    LoopKind::Each {
                        index_var,
                        var,
                        view,
                        tried,
                        iterable,
                    } => {
                        // A bench's own level: its function's scope and its block's.
                        self.rounds_may_stand = matches!(self.bench, Some(bench::Bench::Outside { .. })) && scopes.len() == 2;
                        let ti = self.check_expr(mod_id, iterable, None, scopes, ret_ty, type_subst);
                        self.rounds_may_stand = false;
                        let ti = ti?;
                        if Self::is_rounds(&ti) {
                            return self.check_rounds_loop(mod_id, stmt, label, index_var, var, body, scopes, ret_ty, type_subst);
                        }
                        let elem_ty = match ti.ty.base() {
                            Ty::Slice(_) if *tried => {
                                return Err(self.err(mod_id, iterable.span, Self::nothing_fails(&format!("`{}`", self.types.display_ty(&ti.ty)))));
                            }
                            Ty::Slice(_) if *view && Self::is_text(&ti.ty) => {
                                return Err(self.err(mod_id, iterable.span, format!("`&{var}` is to write through, and a text is read and not written. Its bytes are had with `^{}[..]`", written(iterable).unwrap_or("s".to_string()))));
                            }
                            Ty::Slice(e) => (**e).clone(),
                            // A loop goes through a slice; an array is reached through one.
                            Ty::Array { .. } => {
                                return Err(self.err(
                                    mod_id,
                                    iterable.span,
                                    format!(
                                        "cannot loop over an array ({}); {}",
                                        self.types.display_ty(&ti.ty),
                                        array_loop_hint(iterable)
                                    ),
                                ));
                            }
                            // Anything else must be an iterator: the loop is its expansion.
                            _ => {
                                if *view {
                                    return Err(self.err(mod_id, iterable.span, format!("`&{var}` needs items that lie in memory, and `{}` gives them out one by one", self.types.display_ty(&ti.ty))));
                                }
                                return self.check_iterator_loop(
                                    mod_id, stmt, label, index_var, var, *tried, iterable, body, &ti, scopes, ret_ty, type_subst, in_loop,
                                );
                            }
                        };
                        TypedLoopKind::Each {
                            index_var: index_var.clone(),
                            var: var.clone(),
                            view: *view,
                            elem_ty,
                            iterable: ti,
                        }
                    }
                };
                scopes.push(HashMap::default());
                let outer_vars = self.loop_vars.len();
                match &typed_kind {
                    TypedLoopKind::Range { var, .. } => {
                        self.declare_local(scopes, var.clone(), LocalVar::of_loop(Ty::I64, Origin::Count));
                        if var != "_" && !var.contains('#') {
                            self.note_loop_var(var, scopes);
                        }
                    }
                    TypedLoopKind::Each {
                        index_var,
                        var,
                        view,
                        elem_ty,
                        ..
                    } => {
                        if let Some(iv) = index_var
                            && iv != "_" {
                                self.declare_local(scopes, iv.clone(), LocalVar::of_loop(Ty::I64, Origin::Count));
                                self.note_loop_var(iv, scopes);
                            }
                        if var != "_" {
                            let lv = if *view { LocalVar::of_loop(Ty::Ptr(Box::new(elem_ty.clone())), Origin::ItemPlace) } else { LocalVar::of_loop(elem_ty.clone(), Origin::Item) };
                            self.declare_local(scopes, var.clone(), lv);
                            self.note_loop_var(var, scopes);
                        }
                    }
                    _ => {}
                }
                if let Some((var, uid, _)) = &walked {
                    self.declare_local(scopes, var.clone(), LocalVar::of_loop(Ty::Union(*uid), Origin::Given));
                    self.note_loop_var(var, scopes);
                }
                self.loop_labels.push(label.clone());
                self.loop_broken.push(false);
                let mark = match cond {
                    Some(c) => self.assume(mod_id, c, true, scopes),
                    None => self.narrowed.len(),
                };
                let tb_res = self.check_block(mod_id, body, scopes, ret_ty, type_subst, true);
                self.loop_vars.truncate(outer_vars);
                self.narrowed.truncate(mark);
                self.loop_labels.pop();
                let broken = self.loop_broken.pop().unwrap_or(true);
                let mut tb = tb_res?;
                if let Some((name, uid, init)) = walked {
                    tb.stmts.insert(0, TypedStmt::Let { name, ty: Ty::Union(uid), init, fixed: false });
                    tb.positions.insert(0, stmt.span);
                }
                if matches!(&**kind, LoopKind::Infinite) && !broken {
                    self.endless_loops
                        .insert((mod_id, stmt.span.start(), stmt.span.end()));
                }
                scopes.pop();
                Ok(TypedStmt::Loop {
                    label: label.clone(),
                    kind: Box::new(typed_kind),
                    body: tb,
                })
            }
            StmtKind::Match { scrutinee, arms } => {
                let heads: Vec<_> = arms.iter().map(|a| (&a.pattern, a.guard.as_ref(), a.span)).collect();
                let (ts, typed_arms) = self.check_match(mod_id, scrutinee, &heads, scopes, ret_ty, type_subst, &mut |this, i, scopes| {
                    this.check_block(mod_id, &arms[i].body, scopes, ret_ty, type_subst, in_loop)
                })?;
                // A statement may leave numbers and `bool`s out; one that cannot fall through is
                // noted for `stmt_always_exits`.
                if self.check_cover(mod_id, &ts.ty, &covers(&typed_arms, arms.iter().map(|a| (&a.pattern, a.span))), false, stmt.span)? {
                    self.exhaustive_matches.insert((mod_id, stmt.span.start(), stmt.span.end()));
                }
                self.hint_match(mod_id, stmt.span, scrutinee, &ts.ty, arms, typed_arms.iter().map(|a| &a.pattern).collect(), scopes, type_subst);
                Ok(TypedStmt::Match {
                    scrutinee: ts,
                    arms: typed_arms,
                })
            }
            StmtKind::Defer(inner) | StmtKind::ErrDefer(inner) => {
                let on_error = matches!(stmt.kind, StmtKind::ErrDefer(_));
                if on_error {
                    if !matches!(ret_ty, Ty::ErrorUnion { .. }) {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!(
                                "`errdefer` runs when the function returns an error, and this one returns {}; use `defer`",
                                self.types.display_ty(ret_ty)
                            ),
                        ));
                    }
                    if self.in_defer {
                        return Err(self.err(mod_id, stmt.span, "`errdefer` cannot be inside a `defer` or `errdefer`, which cannot return"));
                    }
                }
                // Loops around the `defer` are out of reach from inside it: only a loop that
                // the deferred statement opens itself can be broken out of or continued.
                let outer_defer = std::mem::replace(&mut self.in_defer, true);
                // A deferred statement runs as its block is left: what is known here holds then
                // too, but for what the rest of the block may have written.
                let later = std::mem::take(&mut self.written_later);
                let outer_narrowed = self.narrowed.clone();
                for n in self.narrowed.iter_mut().filter(|n| later.contains(&n.name)) {
                    n.levels = 0;
                }
                let outer_labels = std::mem::take(&mut self.loop_labels);
                let outer_broken = std::mem::take(&mut self.loop_broken);
                // What it declares is there when it runs, so nothing around it can name that.
                scopes.push(HashMap::default());
                let res = self.check_stmt(mod_id, inner, scopes, ret_ty, type_subst, false);
                let closed = self.close_scope(mod_id, scopes);
                self.loop_labels = outer_labels;
                self.loop_broken = outer_broken;
                self.in_defer = outer_defer;
                self.narrowed = outer_narrowed;
                let res = Box::new(res?);
                closed?;
                Ok(if on_error { TypedStmt::ErrDefer(res) } else { TypedStmt::Defer(res) })
            }
            StmtKind::Return(_) if matches!(self.bench, Some(bench::Bench::Rounds { .. })) => {
                self.check_round_is_whole(mod_id, stmt.span, "return", None)?;
                unreachable!("a `return` leaves a round")
            }
            StmtKind::Return(opt_e) => match opt_e {
                None => {
                    if *ret_ty != Ty::Void {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!(
                                "missing return value; expected {}{}",
                                self.types.display_ty(ret_ty),
                                if ret_ty.gives_nothing() { "; write `return ok()`" } else { "" }
                            ),
                        ));
                    }
                    Ok(TypedStmt::Return(None))
                }
                Some(e) => {
                    let te = self.check_expr(mod_id, e, Some(ret_ty), scopes, ret_ty, type_subst)?;
                    if te.ty != *ret_ty {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!(
                                "return type mismatch: expected {}, found {}{}",
                                self.types.display_ty(ret_ty),
                                self.types.display_ty(&te.ty),
                                self.types_note(ret_ty, &te.ty)
                            ),
                        ));
                    }
                    if let Some(escaped) = Self::local_escape_name(&te) {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!(
                                "cannot return pointer or slice referencing local variable '{escaped}' (would dangle after function returns)"
                            ),
                        ));
                    }
                    Ok(TypedStmt::Return(Some(te)))
                }
            },
            StmtKind::Break(lbl) => {
                if !in_loop {
                    let msg = if self.in_defer {
                        "'break' cannot leave a 'defer'"
                    } else {
                        "'break' outside of loop"
                    };
                    return Err(self.err(mod_id, stmt.span, msg));
                }
                if let Some(name) = lbl
                    && !self
                        .loop_labels
                        .iter()
                        .rev()
                        .any(|l| l.as_deref() == Some(name.as_str()))
                    {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!("unknown loop label '{name}'{}", did_you_mean(name, self.loop_labels.iter().flatten().map(|l| l.as_str()))),
                        ));
                    }
                let target = match lbl {
                    Some(name) => self
                        .loop_labels
                        .iter()
                        .rposition(|l| l.as_deref() == Some(name.as_str())),
                    None => self.loop_broken.len().checked_sub(1),
                };
                self.check_round_is_whole(mod_id, stmt.span, "break", target)?;
                if let Some(slot) = target.and_then(|i| self.loop_broken.get_mut(i)) {
                    *slot = true;
                }
                Ok(TypedStmt::Break(lbl.clone()))
            }
            StmtKind::Continue(lbl) => {
                if !in_loop {
                    let msg = if self.in_defer {
                        "'continue' cannot leave a 'defer'"
                    } else {
                        "'continue' outside of loop"
                    };
                    return Err(self.err(mod_id, stmt.span, msg));
                }
                if let Some(name) = lbl
                    && !self
                        .loop_labels
                        .iter()
                        .rev()
                        .any(|l| l.as_deref() == Some(name.as_str()))
                    {
                        return Err(self.err(
                            mod_id,
                            stmt.span,
                            format!("unknown loop label '{name}'{}", did_you_mean(name, self.loop_labels.iter().flatten().map(|l| l.as_str()))),
                        ));
                    }
                let target = match lbl {
                    Some(name) => self.loop_labels.iter().rposition(|l| l.as_deref() == Some(name.as_str())),
                    None => self.loop_labels.len().checked_sub(1),
                };
                self.check_round_is_whole(mod_id, stmt.span, "continue", target)?;
                Ok(TypedStmt::Continue(lbl.clone()))
            }
            StmtKind::Block(b) => {
                let tb = self.check_block(mod_id, b, scopes, ret_ty, type_subst, in_loop)?;
                Ok(TypedStmt::Block(tb))
            }
            StmtKind::Panic { msg } => {
                self.refuse_a_call_of_two(mod_id, stmt.span, if msg.is_some() { "panic" } else { "unreachable" }, scopes)?;
                let file = &self.mod_envs[mod_id].file_name;
                let file = file.rsplit(['/', '\\']).next().unwrap_or(file).to_string();
                let line = stmt.span.line();
                let typed = match msg {
                    Some(m) => {
                        let t = self.check_expr(mod_id, m, Some(&Ty::str_ty()), scopes, ret_ty, type_subst)?;
                        if t.ty != Ty::str_ty() {
                            return Err(self.err(
                                mod_id,
                                m.span,
                                format!("`panic` takes a str message, found {}", self.types.display_ty(&t.ty)),
                            ));
                        }
                        Some(t)
                    }
                    None => None,
                };
                let text = if typed.is_some() {
                    format!("panic at {file}:{line}: ")
                } else {
                    format!("unreachable code reached at {file}:{line}\n")
                };
                Ok(TypedStmt::Panic { msg: typed, text })
            }
            StmtKind::Assert { cond, message, written } => {
                self.refuse_a_call_of_two(mod_id, stmt.span, "assert", scopes)?;
                let written = written.as_deref().map(|(text, start)| (text.as_str(), *start));
                self.check_assert(mod_id, stmt.span, (cond, message, written), scopes, ret_ty, type_subst)
            }
        }
    }

    fn check_expr(
        &mut self,
        mod_id: ModuleId,
        expr: &Expr,
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let mut typed = self.check_unplaced(mod_id, expr, expected, scopes, ret_ty, type_subst)?;
        if typed.at == NOWHERE {
            typed.at = Written::of(expr.span);
        }
        Ok(typed)
    }

    fn check_unplaced(
        &mut self,
        mod_id: ModuleId,
        expr: &Expr,
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        // A long chain such as `a + b + c + ...` is parsed in a loop but checked by
        // recursion, one level per term, so the depth is watched here as well.
        if crate::stack::nesting_too_deep() {
            return Err(self.err(mod_id, expr.span, crate::stack::TOO_DEEP));
        }
        if !self.prechecked.is_empty() {
            let here = expr as *const Expr as usize;
            if let Some(i) = self.prechecked.iter().position(|(at, _)| *at == here) {
                return Ok(self.prechecked.swap_remove(i).1);
            }
        }
        // Where a `?T` is expected (or a `??T`), a number, a tuple, an array or an operator (none of which can
        // make a `?T`) is read as the `T`, and a function named as a value is made the `T` it
        // is wrapped into (a foreign convention's thunk); the `?T` holding it follows below.
        let held = expected.map(|mut t| {
            while let Ty::Optional(inner) = t {
                t = inner;
            }
            t
        });
        let hint = match held {
            Some(held)
                if (matches!(held, Ty::Fn { .. }) && !matches!(expr.kind, ExprKind::Null))
                    || matches!(expr.kind, ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) | ExprKind::Str(_))
                    || matches!(expr.kind, ExprKind::TupleLit(_) | ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. })
                    || (held.is_numeric() && self.takes_its_type(mod_id, expr, scopes))
                    || matches!(expr.kind, ExprKind::Unary { .. } | ExprKind::Binary { .. }) =>
            {
                Some(held)
            }
            _ => expected,
        };
        // A literal where a distinct type is expected is read as its base, then is that type:
        // `let m: Meters = 1.5`, `id + 1`, `let v: Vec3 = [x, y, z]`. Anything else of the base type
        // is not one.
        let literal = |e: &Expr| {
            matches!(
                e.kind,
                ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Char(_) | ExprKind::Bool(_)
            )
        };
        let literal_like = || literal(expr)
            || matches!(&expr.kind, ExprKind::Unary { op: UnaryOp::Neg, expr: inner } if literal(inner))
            || matches!(expr.kind, ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. })
            || self.takes_its_type(mod_id, expr, scopes);
        let te = match hint {
            Some(d @ Ty::Distinct(..)) if literal_like() => {
                let mut te = self.check_expr_inner(mod_id, expr, Some(d.base()), scopes, ret_ty, type_subst)?;
                if te.ty == *d.base() {
                    te.ty = d.clone();
                }
                te
            }
            _ => self.check_expr_inner(mod_id, expr, hint, scopes, ret_ty, type_subst)?,
        };
        self.refuse_unfinished(mod_id, &te.ty, expr.span)?;
        // For an editor: what each expression of the checked document is (BUG 352).
        if let Some(lint) = self.snode_lint {
            lint.typed(mod_id, expr.span, &te.ty);
        }
        // The address of what has an interface's functions is accepted where the interface is expected.
        let te = match (held, &te.ty) {
            (Some(Ty::Interface(iid)), Ty::Ptr(of)) => {
                let method_fn_ids = self.resolve_interface_impl(mod_id, expr.span, &of.clone(), *iid)?;
                TypedExpr {
                    ty: Ty::Interface(*iid),
                    kind: TypedExprKind::MakeInterface { data_ptr: Box::new(te), iface_id: *iid, method_fn_ids },
                    at: NOWHERE,
                }
            }
            _ => te,
        };
        // A `T` is accepted where a `?T` is expected: the `?T` holding it.
        Ok(match expected {
            Some(exp @ Ty::Optional(_)) => Self::wrap_optional(te, exp),
            _ => te,
        })
    }

    /// An index or an end of a slice, which may be of any integer type: a number is an `i64`, and a `match`
    /// says itself what it gives, since it would hold its arms to what is asked of it.
    fn check_place(
        &mut self,
        mod_id: ModuleId,
        e: &Expr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let want = if matches!(e.kind, ExprKind::MatchExpr { .. }) { None } else { Some(&Ty::I64) };
        self.check_expr(mod_id, e, want, scopes, ret_ty, type_subst)
    }

    /// One side of an operator. Where an array is wanted, a number will do as well: an `if`, a `match` or
    /// a call that gives one is read again as that, where the first reading did not fit. Arithmetic reads its own
    /// two sides so, and has no need of it (BUG 514).
    fn check_side(
        &mut self,
        mod_id: ModuleId,
        e: &Expr,
        want: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        let Some(array) = want.filter(|t| matches!(t.base(), Ty::Array { .. })) else {
            return self.check_expr(mod_id, e, want, scopes, ret_ty, type_subst);
        };
        let read = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, e, want, scopes, ret_ty, type_subst));
        let fits = read.as_ref().is_ok_and(|t| t.ty == *array || t.ty == *element_of(array));
        if fits || matches!(e.kind, ExprKind::Binary { .. }) {
            return read;
        }
        let number = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, e, Some(element_of(array)), scopes, ret_ty, type_subst));
        number.or(read)
    }

    /// The type of `left op right` where one of them is a fixed array, or why there is none: both of one
    /// length and number type, or one of them a number of the other's elements' type.
    fn arithmetic_on_arrays(
        &self,
        mod_id: ModuleId,
        span: Span,
        right_span: Span,
        (op, wrapping): (BinaryOp, bool),
        left: &TypedExpr,
        right: &TypedExpr,
    ) -> Result<Ty, Diagnostic> {
        let sym = if wrapping { format!("{}%", binary_op_symbol(op)) } else { binary_op_symbol(op).to_string() };
        let show = |ty: &Ty| self.types.display_ty(ty);
        let is_array = |ty: &Ty| matches!(ty.base(), Ty::Array { .. });
        let array = if is_array(&left.ty) { &left.ty } else { &right.ty };
        let elem = element_of(array);
        if let Some(whole) = [&left.ty, &right.ty].into_iter().find(|t| is_array(t) && matches!(element_of(t).base(), Ty::Array { .. })) {
            let product = if op == BinaryOp::Mul { "; the product of a matrix and a matrix or a vector is `math.mul(a, b)`" } else { "" };
            return Err(self.err(mod_id, span, format!("operator '{sym}' is for arrays of numbers, and {} is an array of arrays{product}", show(whole))));
        }
        if matches!(op, BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge) {
            return Err(self.err(mod_id, span, format!("operator '{sym}' does not compare arrays ({}); compare their elements", show(array))));
        }
        // A shift amount counts positions: any integer type will do.
        let is_shift = matches!(op, BinaryOp::Shl | BinaryOp::Shr);
        let fits = match (is_array(&left.ty), is_array(&right.ty)) {
            (true, true) if is_shift => matches!((left.ty.base(), right.ty.base()), (Ty::Array { len: n, .. }, Ty::Array { len: m, .. }) if n == m) && element_of(&right.ty).is_int(),
            (true, true) => left.ty == right.ty,
            (true, false) if is_shift => right.ty.is_int(),
            (true, false) => right.ty == *elem,
            _ => left.ty == *elem || (is_shift && left.ty.is_int()),
        };
        if !fits {
            return Err(self.err(mod_id, span, format!("operator '{sym}' type mismatch: {} vs {}", show(&left.ty), show(&right.ty))));
        }
        // `1 << v` is of the number's type, and everything else of the array's.
        let shifted = if is_array(&left.ty) { elem } else { &left.ty };
        let (allowed, wants) = operator_accepts(op, if is_shift { shifted } else { elem });
        if !allowed || (wrapping && !elem.is_int()) {
            let wants = if wrapping { "integer" } else { wants };
            return Err(self.err(mod_id, span, format!("operator '{sym}' requires {wants} operands, found {}", show(array))));
        }
        if is_shift {
            self.check_shift_amount(mod_id, shifted, right, right_span)?;
        }
        if elem.is_int() && matches!(op, BinaryOp::Div | BinaryOp::Mod) && self.const_int_in_type(right) == Some(0) {
            let what = if op == BinaryOp::Div { "division" } else { "remainder" };
            return Err(self.err(mod_id, right_span, format!("{what} by zero: the divisor is always 0")));
        }
        Ok(match (is_shift && !is_array(&left.ty), array.base()) {
            (true, Ty::Array { len, .. }) => Ty::Array { elem: Box::new(left.ty.clone()), len: *len },
            _ => array.clone(),
        })
    }

    /// The places in an array of `len` numbers that `name` picks by letter, in order: `x`, `y`, `z` and
    /// `w`, or `r`, `g`, `b` and `a`.
    fn lettered(&self, mod_id: ModuleId, span: Span, whole: &Ty, elem: &Ty, len: usize, name: &str) -> Result<Vec<usize>, Diagnostic> {
        let shown = self.types.display_ty(whole);
        let set = LETTERS.iter().find(|set| set.contains(&name.as_bytes()[0]));
        let Some(set) = set.filter(|_| name.bytes().all(|b| LETTERS.iter().any(|set| set.contains(&b)))) else {
            return Err(self.err(mod_id, span, format!("cannot access field '{name}' on type {shown}")));
        };
        if !elem.base().is_numeric() || !(2..=4).contains(&len) {
            return Err(self.err(mod_id, span, format!("letters name the elements of an array of two, three or four numbers, and `{name}` was asked of {shown}; write an index")));
        }
        let mut places = Vec::with_capacity(name.len());
        for b in name.bytes() {
            let letter = b as char;
            let Some(i) = set.iter().position(|l| *l == b) else {
                return Err(self.err(mod_id, span, format!("`{name}` mixes the letters of a place, `x y z w`, and of a colour, `r g b a`")));
            };
            if i >= len {
                return Err(self.err(mod_id, span, format!("`{letter}` is past the end of {shown}, which has {len} elements")));
            }
            places.push(i);
        }
        Ok(places)
    }

    /// `v.xy = e`, or `v.xy *= e`: `None` where `base` is no array. The value is worked out first, all of
    /// it, so that `v.yx = v.xy` changes the two round.
    #[allow(clippy::too_many_arguments)]
    fn assign_letters(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        target: &Expr,
        base: &Expr,
        name: &str,
        op: AssignOp,
        value: &Expr,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<Option<TypedStmt>, Diagnostic> {
        // A module's variable may have such a name.
        if let ExprKind::Ident(m) = &base.kind
            && Self::lookup_var(scopes, m).is_none()
            && self.mod_envs[mod_id].imports.contains_key(m)
        {
            return Ok(None);
        }
        let tb = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
        self.star_needed(mod_id, target.span, base, &tb, &format!(".{name}"))?;
        let tb = inside(tb);
        let Ty::Array { elem, len } = tb.ty.base().clone() else { return Ok(None) };
        let places = self.lettered(mod_id, target.span, &tb.ty, &elem, len, name)?;
        if let Some(i) = (1..places.len()).find(|&i| places[..i].contains(&places[i])) {
            let twice = name.as_bytes()[i] as char;
            return Err(self.err(mod_id, target.span, format!("cannot assign to `{name}`: `{twice}` is in it twice, and one element cannot take two values")));
        }
        if let Some(root) = self.immutable_assignment_root(&tb, scopes) {
            return Err(self.err(mod_id, target.span, Self::not_assigned(&root, false, scopes)));
        }
        if !Self::is_place(&tb) {
            return Err(self.err(mod_id, target.span, "cannot assign to this expression; the target must be a variable, a dereference, or a field or element of one"));
        }
        let ty = Ty::Array { elem: elem.clone(), len: places.len() };
        let is_shift = matches!(op, AssignOp::ShlAssign | AssignOp::ShrAssign);
        let want = match op {
            AssignOp::Assign => Some(ty.clone()),
            _ if self.takes_its_type(mod_id, value, scopes) => Some((*elem).clone()),
            _ if is_shift => None,
            _ => Some(ty.clone()),
        };
        let given = match op {
            AssignOp::Assign => self.check_expr(mod_id, value, want.as_ref(), scopes, ret_ty, type_subst)?,
            _ => self.check_side(mod_id, value, want.as_ref(), scopes, ret_ty, type_subst)?,
        };
        let mut stmts = Vec::new();
        // Where the array is, found once and before the value, which may change what finds it
        // (`a[i].xy = f(&i)`). A variable is where it is.
        let whole = if matches!(tb.kind, TypedExprKind::Local(_) | TypedExprKind::Global(_)) || (has_no_effect(base) && given.only_reads()) {
            tb
        } else {
            let at = self.equality_temp();
            let ptr = Ty::Ptr(Box::new(tb.ty.clone()));
            let ty = tb.ty.clone();
            stmts.push(TypedStmt::Let { name: at.clone(), ty: ptr.clone(), init: TypedExpr { ty: ptr.clone(), kind: TypedExprKind::AddrOf(Box::new(tb)), at: NOWHERE }, fixed: false });
            TypedExpr { ty, kind: TypedExprKind::Deref(Box::new(TypedExpr { ty: ptr, kind: TypedExprKind::Local(at), at: NOWHERE })), at: NOWHERE }
        };
        let new = match compound_binary_op(op) {
            None if given.ty == ty => given,
            None => {
                let (want, found) = (self.types.display_ty(&ty), self.types.display_ty(&given.ty));
                return Err(self.err(mod_id, span, format!("assignment type mismatch: expected {want}, found {found}")));
            }
            Some(bop) => {
                // The elements as they are before the value is worked out, as for any `x op= y`.
                let (old, with) = (self.equality_temp(), self.equality_temp());
                let local = TypedExpr { ty: given.ty.clone(), kind: TypedExprKind::Local(with.clone()), at: NOWHERE };
                let picked = TypedExpr { ty: ty.clone(), kind: TypedExprKind::ArrayLit(places.iter().map(|&i| element_at(whole.clone(), &elem, i)).collect()), at: NOWHERE };
                let now = if given.only_reads() {
                    picked
                } else {
                    stmts.push(TypedStmt::Let { name: old.clone(), ty: ty.clone(), init: picked, fixed: false });
                    TypedExpr { ty: ty.clone(), kind: TypedExprKind::Local(old), at: NOWHERE }
                };
                let wraps = matches!(op, AssignOp::AddWrapAssign | AssignOp::SubWrapAssign | AssignOp::MulWrapAssign);
                self.arithmetic_on_arrays(mod_id, span, value.span, (bop, wraps), &now, &given)?;
                stmts.push(TypedStmt::Let { name: with, ty: given.ty.clone(), init: given, fixed: false });
                TypedExpr { ty: ty.clone(), kind: TypedExprKind::Binary { op: bop, wrapping: wraps, line: span.line(), left: Box::new(now), right: Box::new(local) }, at: NOWHERE }
            }
        };
        let made = self.equality_temp();
        stmts.push(TypedStmt::Let { name: made.clone(), ty: ty.clone(), init: new, fixed: false });
        let made = TypedExpr { ty, kind: TypedExprKind::Local(made), at: NOWHERE };
        for (k, &i) in places.iter().enumerate() {
            stmts.push(TypedStmt::Assign { target: Box::new(element_at(whole.clone(), &elem, i)), op: AssignOp::Assign, value: element_at(made.clone(), &elem, k), line: span.line() });
        }
        Ok(Some(TypedStmt::Block(TypedBlock::made(stmts))))
    }

    /// Whether `e` is a number with no type of its own: one written out, a constant that is one, or
    /// arithmetic on those. It is of whatever number type is wanted of it, and an `i64` or an `f64`
    /// where none is.
    fn takes_its_type(&self, mod_id: ModuleId, e: &Expr, scopes: &[HashMap<String, LocalVar>]) -> bool {
        let constant = |sym: Option<&Symbol>| matches!(sym, Some(Symbol::Global(g, _)) if self.untyped.contains(g));
        let mut e = e;
        loop {
            match &e.kind {
                ExprKind::Int(_) | ExprKind::UInt(_) | ExprKind::Float(_) => return true,
                ExprKind::Ident(name) => return Self::lookup_var(scopes, name).is_none() && constant(self.mod_envs[mod_id].symbols.get(name)),
                ExprKind::Field { base, name } => {
                    let ExprKind::Ident(module) = &base.kind else { return false };
                    let other = self.mod_envs[mod_id].imports.get(module);
                    return Self::lookup_var(scopes, module).is_none() && other.is_some_and(|&m| constant(self.mod_envs[m].up_exports.get(name)));
                }
                ExprKind::Unary { op: UnaryOp::Neg | UnaryOp::BitNot, expr } => e = expr,
                ExprKind::Binary { op, left, right, .. } => {
                    let gives_bool = matches!(
                        op,
                        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::And | BinaryOp::Or
                    );
                    if gives_bool || !self.takes_its_type(mod_id, right, scopes) {
                        return false;
                    }
                    e = left;
                }
                _ => return false,
            }
        }
    }

    /// The global `gid`, written `name`: a constant that takes its type is the number itself where
    /// another type than its usual one is wanted.
    fn global_value(&self, mod_id: ModuleId, span: Span, name: &str, gid: GlobalId, ty: Ty, expected: Option<&Ty>) -> Result<TypedExpr, Diagnostic> {
        use crate::comptime::Value;
        if let Some(want) = expected.filter(|w| **w != ty && self.untyped.contains(&gid)) {
            match self.constants.borrow().get(&gid).map(|v| &**v) {
                Some(&Value::Int(v)) if let Some((min, max)) = Self::int_limits(want).filter(|_| want.is_int()) => {
                    if (v as i128) < min || v as i128 > max {
                        let shown = self.types.display_ty(want);
                        return Err(self.err(mod_id, span, format!("`{name}` is {v}, which does not fit in `{shown}`, which holds {min} to {max}")));
                    }
                    return Ok(TypedExpr { ty: want.clone(), kind: TypedExprKind::Int(v), at: NOWHERE });
                }
                Some(&Value::Float(v)) if *want == Ty::F32 => return Ok(TypedExpr { ty: Ty::F32, kind: TypedExprKind::Float(v), at: NOWHERE }),
                _ => {}
            }
        }
        Ok(TypedExpr { ty, kind: TypedExprKind::Global(gid), at: NOWHERE })
    }

    /// `te` as a value of the `?T` (or `??T`) `want`, wrapped once per level it lacks; as it
    /// is when it is no `T` of that `?T`, for the caller to report.
    fn wrap_optional(te: TypedExpr, want: &Ty) -> TypedExpr {
        if te.ty == *want {
            return te;
        }
        let Ty::Optional(inner) = want else { return te };
        let te = Self::wrap_optional(te, inner);
        if te.ty == **inner {
            TypedExpr { ty: want.clone(), kind: TypedExprKind::OptWrap(Box::new(te)), at: NOWHERE }
        } else {
            te
        }
    }

    fn check_expr_inner(
        &mut self,
        mod_id: ModuleId,
        expr: &Expr,
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        match &expr.kind {
            ExprKind::Int(v) => self.typed_int_literal(mod_id, expr.span, *v as i128, expected),
            ExprKind::UInt(v) => self.typed_int_literal(mod_id, expr.span, *v as i128, expected),
            ExprKind::Float(v) => {
                let (ty, v) = match expected {
                    Some(Ty::F32) => (Ty::F32, v.single as f64),
                    _ => (Ty::F64, v.wide),
                };
                Ok(TypedExpr { ty, kind: TypedExprKind::Float(v), at: NOWHERE })
            }
            ExprKind::Bool(b) => Ok(TypedExpr {
                ty: Ty::Bool,
                kind: TypedExprKind::Bool(*b),
                at: NOWHERE,
            }),
            ExprKind::Str(s) => Ok(text_literal(s.clone(), expected)),
            ExprKind::Char(c) => {
                let ty = match expected {
                    Some(t) if t.is_int() => t.clone(),
                    _ => Ty::U8,
                };
                // A character is a byte value, held to the type it is given like a number:
                // `'\xff'` does not fit an `i8`.
                if let Some((min, max)) = Self::int_limits(&ty)
                    && !((min..=max).contains(&(*c as i128)))
                {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!("character value {} does not fit in `{}`, which holds {min} to {max}", *c, self.types.display_ty(&ty)),
                    ));
                }
                Ok(TypedExpr {
                    ty,
                    kind: TypedExprKind::Char(*c),
                    at: NOWHERE,
                })
            }
            ExprKind::Null => {
                let ty = match expected {
                    // The empty value of the `?T` expected.
                    Some(t @ Ty::Optional(_)) => t.clone(),
                    Some(t @ (Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. })) => {
                        let what = self.types.display_ty(t);
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!("`null` is not a `{what}`, which always points at something; one that may be absent is `?{what}`"),
                        ));
                    }
                    Some(t) if *t != Ty::Void && !matches!(t, Ty::ErrorUnion { .. }) => {
                        let what = self.types.display_ty(t);
                        return Err(self.err(mod_id, expr.span, format!("`null` here has no `?T` to be the empty value of: `{what}` is never null, and one that may be is `?{what}`")));
                    }
                    _ => return Err(self.err(mod_id, expr.span, "`null` here has no `?T` to be the empty value of")),
                };
                Ok(TypedExpr {
                    ty,
                    kind: TypedExprKind::Null,
                    at: NOWHERE,
                })
            }
            ExprKind::Ident(name) => {
                if let Some(lty) = Self::mark_var_used(scopes, name) {
                    let te = TypedExpr { ty: lty, kind: TypedExprKind::Local(name.clone()), at: NOWHERE };
                    // A `?T` known to hold a value is that value.
                    return Ok(self.as_narrowed(mod_id, name, te, scopes));
                }
                // A value generic parameter is its value in this instance.
                if let Some(Ty::Value(v, vty)) = type_subst.get(name) {
                    let kind = if **vty == Ty::Bool { TypedExprKind::Bool(*v != 0) } else { TypedExprKind::Int(*v) };
                    return Ok(TypedExpr { ty: (**vty).clone(), kind, at: NOWHERE });
                }
                let sym = match self.lookup_local_symbol(mod_id, name, expr.span) {
                    Ok(s) => s,
                    Err(mut diag) => {
                        if Ty::named(name).is_some() {
                            diag.message = format!("`{name}` is a type, not a value; a variable of it is written `let x: {name} = ...`");
                        } else if crate::builtins::global_named(name).is_some() {
                            diag.message = format!("`{name}` is a call, with what it takes in brackets: `{name}(...)`");
                        } else if let Some(t @ Ty::Union(id)) = expected.map(|t| if let Ty::Optional(t) = t { t } else { t })
                            && self.types.unions[*id].variants.iter().any(|v| v.name == *name)
                        {
                            diag.message = format!("undefined symbol '{name}'; the variant is written `{}.{name}`", self.types.display_ty(t));
                        } else if diag.message.starts_with("undefined symbol") {
                            let scope_iter = scopes.iter().flat_map(|s| s.keys().map(|k| k.as_str()));
                            let mut hint = instead_of(name, scope_iter.chain(self.names_here(mod_id)));
                            if hint.is_empty() && name.len() > 2 {
                                // A word of the language is short and near to many a name: one slip only.
                                hint = did_you_mean(name, crate::lexer::WORDS.iter().copied().filter(|w| edit_distance(name, w) == 1));
                            }
                            diag.message = format!("undefined symbol '{}'{}", name, hint);
                        }
                        return Err(diag);
                    }
                };
                match sym {
                    Symbol::Global(gid, ty) => {
                        let te = self.global_value(mod_id, expr.span, name, gid, ty, expected)?;
                        Ok(self.as_narrowed(mod_id, name, te, scopes))
                    }
                    Symbol::Fn(fid) => Ok(self.fn_value(fid, expected)),
                    Symbol::Extern(eid) => Ok(self.extern_value(eid)),
                    sym @ Symbol::GenericFn { .. } => self.named_fn_value(mod_id, sym, name, None, expected, type_subst, expr.span),
                    Symbol::Type(_) | Symbol::GenericType { .. } => Err(self.err(mod_id, expr.span, Self::a_type_no_value(name))),
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let want = expected;
                // A minus sign and the literal after it are one number: `-128` fits an `i8`
                // though 128 alone does not.
                if *op == UnaryOp::Neg && expected.is_none_or(|t| t.is_int()) {
                    let magnitude = match inner.kind {
                        ExprKind::Int(v) => Some(v as i128),
                        ExprKind::UInt(v) => Some(v as i128),
                        _ => None,
                    };
                    if let Some(m) = magnitude {
                        return self.typed_int_literal(mod_id, expr.span, -m, expected);
                    }
                }
                let ti = self.check_expr(mod_id, inner, want, scopes, ret_ty, type_subst)?;
                match op {
                    UnaryOp::Neg => {
                        if !element_of(&ti.ty).is_numeric() {
                            return Err(self.err(mod_id, expr.span, "unary '-' requires numeric operand"));
                        }
                        // As of two numbers, below: what can only overflow is refused now.
                        if ti.ty.is_int()
                            && let Some(a) = self.const_int_in_type(&ti)
                            && let Some((min, max)) = Self::int_limits(&ti.ty)
                            && !(min..=max).contains(&-a)
                        {
                            let shown = self.types.display_ty(&ti.ty);
                            return Err(self.err(mod_id, expr.span, format!("`-({a})` is {}, which does not fit in `{shown}` ({min} to {max}); write `0 -% x` if it is meant to wrap", -a)));
                        }
                        Ok(TypedExpr {
                            ty: ti.ty.clone(),
                            kind: TypedExprKind::Unary {
                                op: *op,
                                expr: Box::new(ti),
                            },
                            at: NOWHERE,
                        })
                    }
                    UnaryOp::Not => {
                        if ti.ty != Ty::Bool {
                            let note = if ti.ty.is_int() { "; `x == 0` asks whether a number is 0, and `~x` turns its bits over" } else { Self::how_to_open(&ti.ty) };
                            return Err(self.err(mod_id, expr.span, format!("unary '!' requires bool operand, found {}{note}", self.types.display_ty(&ti.ty))));
                        }
                        Ok(TypedExpr {
                            ty: Ty::Bool,
                            kind: TypedExprKind::Unary {
                                op: *op,
                                expr: Box::new(ti),
                            },
                            at: NOWHERE,
                        })
                    }
                    UnaryOp::BitNot => {
                        if !element_of(&ti.ty).is_int() {
                            return Err(self.err(mod_id, expr.span, "unary '~' requires integer operand"));
                        }
                        Ok(TypedExpr {
                            ty: ti.ty.clone(),
                            kind: TypedExprKind::Unary {
                                op: *op,
                                expr: Box::new(ti),
                            },
                            at: NOWHERE,
                        })
                    }
                }
            }
            ExprKind::Binary { op, wrapping, left, right } => {
                // `x == null` and `x != null` ask whether a `?T` holds a value.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                    let other = match (&left.kind, &right.kind) {
                        (_, ExprKind::Null) => Some(left),
                        (ExprKind::Null, _) => Some(right),
                        _ => None,
                    };
                    if let Some(other) = other {
                        let t = self.check_expr(mod_id, other, None, scopes, ret_ty, type_subst)?;
                        if matches!(t.ty, Ty::Optional(_)) {
                            let has = TypedExpr { ty: Ty::Bool, kind: TypedExprKind::OptHas(Box::new(t)), at: NOWHERE };
                            return Ok(if *op == BinaryOp::Ne {
                                has
                            } else {
                                TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Unary { op: UnaryOp::Not, expr: Box::new(has) }, at: NOWHERE }
                            });
                        }
                        // A `?T` variable that a check has narrowed holds a value here.
                        if let Some(name) = name_checked(other)
                            && self.is_narrowed(mod_id, &name, scopes)
                        {
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!("`{name}` was checked already: it holds a value here, so it is never null"),
                            ));
                        }
                        if matches!(t.ty, Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. }) {
                            let what = self.types.display_ty(&t.ty);
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!("a `{what}` is never null; one that may be is a `?{what}`"),
                            ));
                        }
                    }
                }
                let is_cmp = matches!(
                    op,
                    BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
                );
                let is_logic = matches!(op, BinaryOp::And | BinaryOp::Or);

                let exp_side = if is_logic {
                    Some(&Ty::Bool)
                } else if is_cmp {
                    None
                } else {
                    expected
                };

                // A number with no type of its own takes the other side's, whichever side it is on: the
                // other is checked first.
                let free = |e: &Expr, scopes: &[HashMap<String, LocalVar>]| self.takes_its_type(mod_id, e, scopes);
                // The right side is asked first: in a long chain it is the short one.
                let left_free = !free(right, scopes) && free(left, scopes);
                let is_literal = |e: &Expr| matches!(e.kind, ExprKind::Int(_) | ExprKind::UInt(_));
                // A shift amount keeps its own type, so `x << (match k { .. })` is not held to
                // `x`'s type, and never decides the shifted value's: a literal being shifted
                // takes the type its surroundings ask for (`hi | (1 << k)`), or i64.
                // Only a bare literal amount takes the shifted value's type.
                let amount_free = matches!(op, BinaryOp::Shl | BinaryOp::Shr) && !is_literal(right);
                let (tl, tr) = if amount_free {
                    let tl = self.check_side(mod_id, left, exp_side, scopes, ret_ty, type_subst)?;
                    let tr = self.check_expr(mod_id, right, None, scopes, ret_ty, type_subst)?;
                    (tl, tr)
                } else if left_free {
                    let tr = self.check_side(mod_id, right, exp_side, scopes, ret_ty, type_subst)?;
                    let tl = self.check_expr(mod_id, left, Some(element_of(&tr.ty)), scopes, ret_ty, type_subst)?;
                    (tl, tr)
                } else if is_logic {
                    // The right side runs only when the left is true (`&&`) or false (`||`),
                    // and knows what that shows: `p != null && p.ready`.
                    let tl = self.check_expr(mod_id, left, exp_side, scopes, ret_ty, type_subst)?;
                    // Where the type parameters settle it, only the names on the right are looked up.
                    if tl.ty == Ty::Bool && self.settled(mod_id, left, &tl, scopes, type_subst) == Some(*op == BinaryOp::Or) {
                        self.untaken_expr(mod_id, right, scopes, type_subst)?;
                        return Ok(TypedExpr { ty: Ty::Bool, kind: TypedExprKind::Bool(*op == BinaryOp::Or), at: NOWHERE });
                    }
                    let mark = self.assume(mod_id, left, *op == BinaryOp::And, scopes);
                    let tr = self.check_expr(mod_id, right, Some(&tl.ty), scopes, ret_ty, type_subst);
                    self.narrowed.truncate(mark);
                    (tl, tr?)
                } else if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                    // A pointer compares with a `?*T` (or a function with a `?fn`) as two
                    // `?*T`s: `w.hwnd == h` where `h` may be null is just false.
                    let tl = self.check_expr(mod_id, left, exp_side, scopes, ret_ty, type_subst)?;
                    if matches!(tl.ty, Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. }) {
                        let want = Ty::Optional(Box::new(tl.ty.clone()));
                        let tr = self.check_expr(mod_id, right, Some(&want), scopes, ret_ty, type_subst)?;
                        match tr.kind {
                            TypedExprKind::OptWrap(inner) => (tl, *inner),
                            _ if tr.ty == want => (Self::wrap_optional(tl, &want), tr),
                            _ => (tl, tr),
                        }
                    } else {
                        let tr = self.check_expr(mod_id, right, Some(&tl.ty), scopes, ret_ty, type_subst)?;
                        (tl, tr)
                    }
                } else {
                    let tl = self.check_side(mod_id, left, exp_side, scopes, ret_ty, type_subst)?;
                    // A number beside an array is of its elements' type.
                    let want = if self.takes_its_type(mod_id, right, scopes) { element_of(&tl.ty) } else { &tl.ty };
                    let tr = self.check_side(mod_id, right, Some(want), scopes, ret_ty, type_subst)?;
                    (tl, tr)
                };

                if is_logic {
                    for (side, typed) in [(left, &tl), (right, &tr)] {
                        if typed.ty != Ty::Bool {
                            return Err(self.no_condition(mod_id, side.span, &format!("each side of `{}`", binary_op_symbol(*op)), &typed.ty));
                        }
                    }
                    return Ok(TypedExpr {
                        ty: Ty::Bool,
                        kind: TypedExprKind::Binary {
                            op: *op,
                            wrapping: false,
                            line: expr.span.line(),
                            left: Box::new(tl),
                            right: Box::new(tr),
                        },
                        at: NOWHERE,
                    });
                }

                let arrays = matches!(tl.ty.base(), Ty::Array { .. }) || matches!(tr.ty.base(), Ty::Array { .. });
                if arrays && !matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                    let ty = self.arithmetic_on_arrays(mod_id, expr.span, right.span, (*op, *wrapping), &tl, &tr)?;
                    let kind = TypedExprKind::Binary { op: *op, wrapping: *wrapping, line: expr.span.line(), left: Box::new(tl), right: Box::new(tr) };
                    return Ok(TypedExpr { ty, kind, at: NOWHERE });
                }

                // A shift amount counts positions: any integer type will do.
                let is_shift = matches!(op, BinaryOp::Shl | BinaryOp::Shr);
                if tl.ty != tr.ty && !(is_shift && tl.ty.is_int() && tr.ty.is_int()) {
                    let note = match (tl.ty.run_of(), tr.ty.run_of()) {
                        (None, Some(_)) => self.types_note(&tr.ty, &tl.ty),
                        (None, None) => match (&tl.ty, &tr.ty) {
                            (Ty::ErrorUnion { .. } | Ty::Optional(_), _) => Self::how_to_open(&tl.ty).to_string(),
                            (_, Ty::ErrorUnion { .. } | Ty::Optional(_)) => Self::how_to_open(&tr.ty).to_string(),
                            (a, b) if a.is_numeric() && b.is_numeric() && !(matches!(a, Ty::Distinct(..)) && matches!(b, Ty::Distinct(..))) => "; `as` converts one to the other's type".to_string(),
                            (a, b) => match (a, &left.kind, b, &right.kind) {
                                // `x & 1 == 0`: the comparison is one side of the `&`.
                                (Ty::Bool, ExprKind::Binary { op: first, .. }, _, _) | (_, _, Ty::Bool, ExprKind::Binary { op: first, .. })
                                    if matches!(op, BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor) =>
                                {
                                    format!("; `{}` goes before `{sym}`: put the `{sym}` in brackets", binary_op_symbol(*first), sym = binary_op_symbol(*op))
                                }
                                (Ty::Bool, ExprKind::Binary { op: BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge, .. }, _, _) if is_cmp => {
                                    "; two are compared at a time: `a < b && b < c`".to_string()
                                }
                                _ => self.two_of_one_name(a, b),
                            },
                        },
                        _ => self.types_note(&tl.ty, &tr.ty),
                    };
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "operator '{}' type mismatch: {} vs {}{note}",
                            binary_op_symbol(*op),
                            self.types.display_ty(&tl.ty),
                            self.types.display_ty(&tr.ty)
                        ),
                    ));
                }

                // A text, or any run of bytes taken as one value.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne) && tl.ty.run_of().is_some() && tl.ty.is_byte_run() {
                    return self.same_bytes(mod_id, expr.span, *op, tl, tr);
                }

                // `==` and `!=` on a record, tuple or array call `std.reflect`'s `eq` (M345), and so do
                // those on a run of other items.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne) && (tl.ty.run_of().is_some() || matches!(tl.ty.base(), Ty::Struct(_) | Ty::Array { .. })) {
                    let ty = tl.ty.clone();
                    return self.equality_call(mod_id, expr.span, *op, (tl, tr), &ty);
                }

                if let Ty::Union(uid) = *tl.ty.base() {
                    if !matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!(
                                "operator '{}' is not supported on choice {}",
                                binary_op_symbol(*op),
                                self.types.display_ty(&tl.ty)
                            ),
                        ));
                    }
                    let is_unit_enum = self.types.unions[uid]
                        .variants
                        .iter()
                        .all(|v| v.payload_tys.is_empty());
                    if !is_unit_enum {
                        // `s == Shape.Empty`: a test for a variant with no values, which needs
                        // only the tag: the match `match s { Empty => true, _ => false }`.
                        let no_values = |t: &TypedExpr| match &t.kind {
                            TypedExprKind::UnionLit { tag, payloads, .. } if payloads.is_empty() => Some(*tag),
                            _ => None,
                        };
                        let (subject, typed, tag) = match (no_values(&tr), no_values(&tl)) {
                            (Some(tag), _) => (left, tl, tag),
                            (None, Some(tag)) => (right, tr, tag),
                            _ => {
                                let ty = tl.ty.clone();
                                return self.equality_call(mod_id, expr.span, *op, (tl, tr), &ty);
                            }
                        };
                        let vname = self.types.unions[uid].variants.iter().find(|v| v.tag == tag).map(|v| v.name.clone()).unwrap_or_default();
                        let sp = expr.span;
                        let is_eq = *op == BinaryOp::Eq;
                        let scrutinee = subject.clone();
                        let checked = &*scrutinee as *const Expr as usize;
                        let test = Expr {
                            kind: ExprKind::MatchExpr {
                                scrutinee,
                                arms: vec![
                                    MatchExprArm {
                                        pattern: Pattern::Named { path: vec![vname], args: Vec::new(), span: expr.span },
                                        guard: None,
                                        value: Expr { kind: ExprKind::Bool(is_eq), span: sp },
                                        span: sp,
                                    },
                                    MatchExprArm {
                                        pattern: Pattern::Wildcard,
                                        guard: None,
                                        value: Expr { kind: ExprKind::Bool(!is_eq), span: sp },
                                        span: sp,
                                    },
                                ],
                            },
                            span: sp,
                        };
                        self.prechecked.push((checked, typed));
                        let made = self.check_expr(mod_id, &test, Some(&Ty::Bool), scopes, ret_ty, type_subst);
                        self.prechecked.retain(|(at, _)| *at != checked);
                        return made;
                    }
                }

                if !matches!(tl.ty.base(), Ty::Union(_)) {
                    let t = &tl.ty;
                    let (allowed, wants) = operator_accepts(*op, t);
                    if !allowed {
                        let shown = self.types.display_ty(t);
                        let msg = if !is_cmp || !wants.is_empty() {
                            format!(
                                "operator '{}' requires {} operands, found {}{}",
                                binary_op_symbol(*op),
                                wants,
                                shown,
                                if *t == Ty::str_ty() && *op == BinaryOp::Add { "; `str.join` in std.str puts texts together" } else { Self::how_to_open(t) }
                            )
                        } else if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
                            && let Some(why) = self.incomparable(t, &mut HashSet::default())
                        {
                            format!("operator '{}' cannot compare values of type {shown}: {why}", binary_op_symbol(*op))
                        } else if matches!(t, Ty::ErrorUnion { .. }) {
                            format!(
                                "operator '{}' cannot compare error unions ({}); take the value out with 'try' or 'catch' first",
                                binary_op_symbol(*op),
                                shown
                            )
                        } else if matches!(t, Ty::Optional(_)) {
                            format!(
                                "operator '{}' cannot compare values of type {}; compare it with `null`, then compare the value it holds (`if x != null && x == y`)",
                                binary_op_symbol(*op),
                                shown
                            )
                        } else {
                            format!(
                                "operator '{}' cannot compare values of type {}; compare their fields or elements",
                                binary_op_symbol(*op),
                                shown
                            )
                        };
                        return Err(self.err(mod_id, expr.span, msg));
                    }
                }
                // Arithmetic on numbers written in the source is worked out here. If the
                // exact answer does not fit the type, the operation could never do anything
                // but overflow, so it is refused now and not left for a debug build to find.
                if !*wrapping
                    && tl.ty.is_int()
                    && matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
                    && let (Some(a), Some(b)) = (self.const_int_in_type(&tl), self.const_int_in_type(&tr)) {
                        // Two u64s can multiply past even 128 bits (BUGS 178).
                        let exact = match op {
                            BinaryOp::Add => a.checked_add(b),
                            BinaryOp::Sub => a.checked_sub(b),
                            _ => a.checked_mul(b),
                        };
                        let (min, max) = Self::int_limits(&tl.ty).expect("an integer type");
                        if exact.is_none_or(|x| x < min || x > max) {
                            let sym = binary_op_symbol(*op);
                            let is = exact.map_or(String::new(), |x| format!(" is {x}, which"));
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!(
                                    "`{a} {sym} {b}`{is} does not fit in `{}` ({min} to {max}); write `{sym}%` if it is meant to wrap",
                                    self.types.display_ty(&tl.ty)
                                ),
                            ));
                        }
                    }
                if is_shift && tl.ty.is_int() {
                    self.check_shift_amount(mod_id, &tl.ty, &tr, right.span)?;
                }
                // A divisor written as 0 can only fail, at run time, with a crash.
                if tl.ty.is_int()
                    && matches!(op, BinaryOp::Div | BinaryOp::Mod)
                    && self.const_int_in_type(&tr) == Some(0)
                {
                    let what = if *op == BinaryOp::Div { "division" } else { "remainder" };
                    return Err(self.err(mod_id, right.span, format!("{what} by zero: the divisor is always 0")));
                }
                // Only integers wrap round. A float has no such thing to ask for.
                if *wrapping && !tl.ty.is_int() {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "the wrapping operator `{}%` needs integer operands, found {}",
                            binary_op_symbol(*op),
                            self.types.display_ty(&tl.ty)
                        ),
                    ));
                }
                let res_ty = if is_cmp { Ty::Bool } else { tl.ty.clone() };
                Ok(TypedExpr {
                    ty: res_ty,
                    kind: TypedExprKind::Binary {
                        op: *op,
                        wrapping: *wrapping,
                        line: expr.span.line(),
                        left: Box::new(tl),
                        right: Box::new(tr),
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::AddrOf(inner) => {
                // A write through the address could make the variable null: it is never
                // narrowed again.
                if let ExprKind::Ident(n) = &inner.kind
                    && let Some(depth) = scopes.iter().rposition(|s| s.contains_key(n))
                {
                    self.end_narrowing(n, depth);
                    self.addr_taken.insert((n.clone(), depth));
                }
                let ti = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                if matches!(ti.kind, TypedExprKind::BitField { .. }) {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "a bit field has no address of its own; copy it into a variable and take that variable's",
                    ));
                }
                if Self::byte_of_text(&ti) {
                    let bytes = text_bytes(inner);
                    return Err(self.err(mod_id, expr.span, format!("cannot take the address of a byte of a str: a text is read and not written. Its bytes are had with {bytes}")));
                }
                Ok(TypedExpr {
                    ty: Ty::Ptr(Box::new(ti.ty.clone())),
                    kind: TypedExprKind::AddrOf(Box::new(ti)),
                    at: NOWHERE,
                })
            }
            ExprKind::Fixed(inner) => {
                // No statement in it can leave it: neither the loops around it nor the function are running then.
                let around = (std::mem::take(&mut self.loop_labels), std::mem::take(&mut self.loop_broken), std::mem::take(&mut self.in_loop), std::mem::replace(&mut self.in_fixed, true));
                let typed = self.check_expr(mod_id, inner, expected, scopes, &Ty::Void, type_subst);
                (self.loop_labels, self.loop_broken, self.in_loop, self.in_fixed) = around;
                let typed = typed?;
                if typed.ty == Ty::Void {
                    return Err(self.err(mod_id, expr.span, "`$` fixes a value into the program, and this gives none"));
                }
                if let Some(name) = crate::comptime::interp::outside_local(&typed) {
                    return Err(self.err(mod_id, expr.span, format!("`$` works its value out when compiling, when `{name}`, a local variable, has no value")));
                }
                if matches!(typed.kind, TypedExprKind::Int(_) | TypedExprKind::Float(_) | TypedExprKind::Bool(_) | TypedExprKind::Char(_) | TypedExprKind::Str(_))
                    || matches!(typed.kind, TypedExprKind::Global(gid) if !self.globals[gid].mutable)
                {
                    return Ok(typed);
                }
                let ty = typed.ty.clone();
                // One for each place it is written, and for each set of type arguments there.
                let gid = self.make_global(mod_id, expr.span, &format!("fixed${}", self.globals.len()), "what `$` marks".to_string(), typed, ty.clone(), false, false, type_subst)?;
                Ok(TypedExpr { ty, kind: TypedExprKind::Global(gid), at: NOWHERE })
            }
            ExprKind::RowAt(inner) => {
                if let ExprKind::SliceExpr { base, .. } = &inner.kind {
                    let piece = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                    let Some(item) = piece.ty.run_of() else {
                        let what = written(base).unwrap_or("p".to_string());
                        return Err(self.err(mod_id, expr.span, format!("`{what}[a..b]` is a row with a length already, a {}; `^` is not written before it", self.types.display_ty(&piece.ty))));
                    };
                    return Ok(TypedExpr { ty: Ty::Slice(Box::new(item.clone())), kind: piece.kind, at: NOWHERE });
                }
                let ExprKind::Index { base, index } = &inner.kind else {
                    let what = written(inner).map_or("this".to_string(), |w| format!("`{w}`"));
                    let one = written(inner).map_or("`&`".to_string(), |w| format!("`&{w}`"));
                    return Err(self.err(mod_id, expr.span, format!("{what} is not an item of a row, which `^` needs, as in `^a[i]`; {one} is a pointer to it alone")));
                };
                let tb = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                let tb = self.unchecked_use(mod_id, inner.span, tb, scopes)?;
                let tb = inside(tb);
                let ti = self.check_place(mod_id, index, scopes, ret_ty, type_subst)?;
                if !ti.ty.is_int() {
                    return Err(self.err(mod_id, index.span, "index must be an integer"));
                }
                let (elem, held) = match tb.ty.base() {
                    Ty::Row(e) => (e.clone(), false),
                    Ty::Slice(e) | Ty::Array { elem: e, .. } => (e.clone(), true),
                    _ => return Err(self.no_items(mod_id, inner.span, base, &tb)),
                };
                // The end of the row is a place in it too, with no item there.
                if let Ty::Array { len, .. } = tb.ty.base()
                    && !self.guessing
                    && let Some(i) = self.const_int_in_type(&ti)
                    && (i < 0 || i > *len as i128)
                {
                    return Err(self.err(mod_id, index.span, format!("{i} is past the end of an array of {len} elements")));
                }
                let kind = if held {
                    let rest = TypedExprKind::SliceExpr { base: Box::new(tb), start: Some(Box::new(ti)), end: None };
                    TypedExprKind::SlicePtr(Box::new(TypedExpr { ty: Ty::Slice(elem.clone()), kind: rest, at: NOWHERE }))
                } else {
                    let item = TypedExprKind::Index { base: Box::new(tb), index: Box::new(ti) };
                    TypedExprKind::AddrOf(Box::new(TypedExpr { ty: (*elem).clone(), kind: item, at: NOWHERE }))
                };
                Ok(TypedExpr { ty: Ty::Row(elem), kind, at: NOWHERE })
            }
            ExprKind::Deref(inner) => {
                let ti = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                let ti = self.unchecked_use(mod_id, expr.span, ti, scopes)?;
                if let Ty::Row(_) = ti.ty.base() {
                    let row = self.types.display_ty(&ti.ty);
                    let first = written(inner).map_or("its first item is at `[0]`".to_string(), |w| format!("its first item is `{w}[0]`"));
                    return Err(self.err(mod_id, expr.span, format!("a {row} is a row: {first}")));
                }
                let Ty::Ptr(elem) = ti.ty.clone() else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "cannot dereference non-pointer type {}",
                            self.types.display_ty(&ti.ty)
                        ),
                    ));
                };
                Ok(TypedExpr {
                    ty: *elem,
                    kind: TypedExprKind::Deref(Box::new(ti)),
                    at: NOWHERE,
                })
            }
            ExprKind::Cast { expr: inner, ty } => {
                let target_ty = self.resolve_type(mod_id, ty, type_subst)?;
                let ti = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                if let Ty::Interface(iid) = target_ty {
                    if ti.ty == Ty::Interface(iid) {
                        return Ok(ti);
                    }
                    let Ty::Ptr(concrete) = ti.ty.clone() else {
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!(
                                "cannot cast {} to interface '{}': expected pointer *T (use &val as {})",
                                self.types.display_ty(&ti.ty),
                                self.types.interfaces[iid].name,
                                self.types.interfaces[iid].name
                            ),
                        ));
                    };
                    let method_fn_ids =
                        self.resolve_interface_impl(mod_id, expr.span, &concrete, iid)?;
                    return Ok(TypedExpr {
                        ty: Ty::Interface(iid),
                        kind: TypedExprKind::MakeInterface {
                            data_ptr: Box::new(ti),
                            iface_id: iid,
                            method_fn_ids,
                        },
                        at: NOWHERE,
                    });
                }
                // A cast converts between numbers, between addresses, or between an
                // address and an integer; `bool` goes to and from integers, and a union
                // gives up its tag. Nothing else has a conversion, and letting it through
                // would hand the value's bits, or part of an aggregate, to the new type.
                // A distinct type converts as its base does, and to or from any type with the
                // same base, which only relabels the value.
                let from_full = ti.ty.clone();
                let same_base = from_full.erased() == target_ty.erased();
                let target_full = target_ty.clone();
                // The way from a run to its row is `^`, as the way to a row always is.
                if let Ty::Slice(item) = &target_full
                    && from_full.run_of() == Some(item)
                {
                    let one = written(inner).unwrap_or("x".to_string());
                    return Err(self.err(mod_id, expr.span, format!("the {} a {} is made from is `^{one}[..]`", self.types.display_ty(&target_full), self.types.display_ty(&from_full))));
                }
                let target_ty = target_ty.base().clone();
                let from = &from_full.base().clone();
                if let (Ty::Fn { conv: fc, .. }, Ty::Fn { conv: tc, .. }) = (from, &target_ty)
                    && fc != tc
                {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "cannot cast {} to {}: the two are called differently{}",
                            self.types.display_ty(from),
                            self.types.display_ty(&target_ty),
                            self.types_note(&target_ty, from)
                        ),
                    ));
                }
                let is_addr = |t: &Ty| matches!(t, Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. });
                // A `?*T` or `?fn` converts like an address, except to one that is never null,
                // which only a check can make.
                let is_opt_addr = |t: &Ty| t.is_optional_pointer();
                if is_opt_addr(from) && is_addr(&target_ty) {
                    return Err(self.maybe_null(mod_id, expr.span, &ti, scopes));
                }
                let any_addr = |t: &Ty| is_addr(t) || is_opt_addr(t);
                let allowed = *from != Ty::Void
                    && (same_base
                        || *from == target_ty
                        || (from.is_numeric() && target_ty.is_numeric())
                        || numbers_alike(from, &target_ty)
                        || (*from == Ty::Bool && target_ty.is_int())
                        || (from.is_int() && target_ty == Ty::Bool)
                        || (any_addr(from) && (any_addr(&target_ty) || target_ty.is_int()))
                        || (from.is_int() && any_addr(&target_ty))
                        || (matches!(from, Ty::Union(_)) && target_ty.is_int()));
                if !allowed {
                    // A number becomes a variant only by asking which one has it.
                    if let Ty::Union(u) = target_ty
                        && from.is_int()
                        && self.types.unions[u].variants.iter().all(|v| v.payload_tys.is_empty())
                    {
                        let name = &self.types.unions[u].name;
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!("a number becomes a `{name}` through `{name}.from(n)`, which gives `null` for a number no variant has"),
                        ));
                    }
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "cannot cast {} to {}",
                            self.types.display_ty(&from_full),
                            self.types.display_ty(&target_full)
                        ),
                    ));
                }
                // `strata lint` hints at a cast to the type the value already has: not in a
                // generic function or a generic type's method, where the cast may be to the same
                // type for some types and to another for the rest.
                if let Some(lint) = self.snode_lint
                    && type_subst.is_empty()
                    && from_full == target_full
                {
                    lint.note(mod_id, crate::lint::Found::Cast {
                        span: expr.span,
                        operand_end: inner.span.end(),
                        ty: self.types.display_ty(&target_full),
                    });
                }
                // A cast to the type a value already has, or to one with the same base, is the
                // value (with the type it is cast to).
                if same_base && from.is_aggregate() {
                    return Ok(TypedExpr { ty: target_full, kind: ti.kind, at: NOWHERE });
                }
                // A `bool` is only ever 0 or 1, so an integer becomes one by asking whether
                // it is nonzero; keeping its bits would make two true values unequal.
                if from.is_int() && target_ty == Ty::Bool {
                    let zero = TypedExpr {
                        ty: from.clone(),
                        kind: TypedExprKind::Int(0),
                        at: NOWHERE,
                    };
                    return Ok(TypedExpr {
                        ty: target_full,
                        kind: TypedExprKind::Binary {
                            op: BinaryOp::Ne,
                            wrapping: false,
                            line: expr.span.line(),
                            left: Box::new(ti),
                            right: Box::new(zero),
                        },
                        at: NOWHERE,
                    });
                }
                // A function made a plain pointer is on its way out of the program, as a rule.
                if let TypedExprKind::FnRef(id) = ti.kind {
                    self.handed_out.insert(id);
                } else if !matches!(target_ty, Ty::Fn { .. })
                    && let Ty::Fn { params, ret, conv: CallConv::Strata, .. } = if let Ty::Optional(f) = from { f.base() } else { from }
                {
                    self.sent_out.insert(as_called(params, ret));
                }
                Ok(TypedExpr {
                    ty: target_full.clone(),
                    kind: TypedExprKind::Cast {
                        expr: Box::new(ti),
                        target_ty: target_full,
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::Builtin { op, ty, field, args } => self.check_builtin(
                mod_id,
                expr.span,
                *op,
                ty.as_deref(),
                field.as_deref(),
                args,
                expected,
                scopes,
                ret_ty,
                type_subst,
            ),
            ExprKind::Field { base, name } => {
                // Case 0: a function by its path, a method or a generic one (M323).
                if let Some((sym, written)) = self.fn_path_symbol(mod_id, expr, scopes) {
                    return self.named_fn_value(mod_id, sym, &written, None, expected, type_subst, expr.span);
                }
                // `T.count` through a type parameter; and a variant of a choice in code the compiler
                // writes, where the choice has a name no program can write.
                if let Some(ty) = self.choice_param(base, scopes, type_subst) {
                    if let Ty::Union(uid) = ty {
                        if matches!(&base.kind, ExprKind::Ident(n) if n.ends_with('#')) {
                            return self.build_union_lit(mod_id, uid, name, &[], scopes, ret_ty, type_subst, expr.span);
                        }
                        if let Some(n) = self.choice_count(uid, name) {
                            return self.typed_int_literal(mod_id, expr.span, n, expected);
                        }
                    }
                    return Err(self.not_on_a_param(mod_id, expr.span, base, name, &ty));
                }
                // Case 1: Module-qualified global or unit union variant (`mod.CONST`)
                if let ExprKind::Ident(bname) = &base.kind
                    && Self::lookup_var(scopes, bname).is_none() {
                        if let Some(&target_mod) = self.mod_envs[mod_id].imports.get(bname) {
                            let sym = self.lookup_up_export(mod_id, target_mod, name, expr.span)?;
                            match sym {
                                Symbol::Global(gid, gty) => {
                                    let path = format!("{bname}.{name}");
                                    let te = self.global_value(mod_id, expr.span, &path, gid, gty, expected)?;
                                    return Ok(self.as_narrowed(mod_id, &path, te, scopes));
                                }
                                Symbol::Fn(fid) => {
                                    return Ok(self.fn_value(fid, expected));
                                }
                                Symbol::Extern(eid) => {
                                    return Ok(self.extern_value(eid));
                                }
                                Symbol::GenericFn { .. } => unreachable!("a function by its path was taken above"),
                                Symbol::Type(_) | Symbol::GenericType { .. } => {
                                    return Err(self.err(mod_id, expr.span, Self::a_type_no_value(&format!("{bname}.{name}"))));
                                }
                            }
                        }
                        // Case 2: Unit union variant `Color.Red` or generic `Option.None`
                        match self.mod_envs[mod_id].symbols.get(bname).cloned() {
                            Some(Symbol::Type(Ty::Union(uid))) => {
                                if let Some(n) = self.choice_count(uid, name) {
                                    return self.typed_int_literal(mod_id, expr.span, n, expected);
                                }
                                return self.build_union_lit(mod_id, uid, name, &[], scopes, ret_ty, type_subst, expr.span);
                            }
                            Some(Symbol::GenericType { mod_id: of, name: gname }) => {
                                if let Some(uid) = self.variant_of_generic(mod_id, expr.span, bname, (of, &gname), name, expected)? {
                                    return self.build_union_lit(mod_id, uid, name, &[], scopes, ret_ty, type_subst, expr.span);
                                }
                            }
                            _ => {}
                        }
                    }
                // Case 2b: Module-qualified unit union variant `m.Color.Red` or `opt.Option.None`
                if let ExprKind::Field {
                    base: mod_base,
                    name: type_name,
                } = &base.kind
                    && let ExprKind::Ident(m_alias) = &mod_base.kind
                        && Self::lookup_var(scopes, m_alias).is_none()
                            && let Some(&target_mod) = self.mod_envs[mod_id].imports.get(m_alias) {
                                match self.lookup_up_export(mod_id, target_mod, type_name, expr.span) {
                                    Ok(Symbol::Type(Ty::Union(uid))) => {
                                        if let Some(n) = self.choice_count(uid, name) {
                                            return self.typed_int_literal(mod_id, expr.span, n, expected);
                                        }
                                        return self.build_union_lit(
                                            mod_id, uid, name, &[], scopes, ret_ty, type_subst, expr.span,
                                        );
                                    }
                                    Ok(Symbol::GenericType { mod_id: of, name: gname }) => {
                                        let written = format!("{m_alias}.{type_name}");
                                        if let Some(uid) = self.variant_of_generic(mod_id, expr.span, &written, (of, &gname), name, expected)? {
                                            return self.build_union_lit(mod_id, uid, name, &[], scopes, ret_ty, type_subst, expr.span);
                                        }
                                    }
                                    _ => {}
                                }
                            }

                if let Some(told) = self.no_function_of_a_type(mod_id, base, name, scopes, expr.span) {
                    return Err(told);
                }

                // Case 3: Regular field access on struct, *struct (auto-deref), slice (.ptr/.len), or array (.len)
                let tb = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                let tb = self.unchecked_use(mod_id, expr.span, tb, scopes)?;
                self.star_needed(mod_id, expr.span, base, &tb, &format!(".{name}"))?;
                let tb = inside(tb);
                // A distinct array or slice has what its base has.
                let has = if matches!(tb.ty.base(), Ty::Array { .. } | Ty::Slice(_)) { tb.ty.base().clone() } else { tb.ty.clone() };
                match &has {
                    Ty::Slice(elem) => match name.as_str() {
                        "ptr" => Ok(TypedExpr {
                            ty: Ty::Row(elem.clone()),
                            kind: TypedExprKind::SlicePtr(Box::new(tb)),
                            at: NOWHERE,
                        }),
                        "len" => Ok(TypedExpr {
                            ty: Ty::I64,
                            kind: TypedExprKind::SliceLen(Box::new(tb)),
                            at: NOWHERE,
                        }),
                        _ => Err(self.err(
                            mod_id,
                            expr.span,
                            format!("slice has no field '{}' (valid fields: ptr, len)", name),
                        )),
                    },
                    Ty::Array { len, .. } if name == "len" => {
                        let known = TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(*len as i64), at: NOWHERE };
                        if has_no_effect(base) {
                            return Ok(known);
                        }
                        // The length is its type's, but what acts in it acts all the same (BUG 602): of an
                        // array that is somewhere, finding where; of any other, making it.
                        let made = if tb.is_place() { TypedExpr { ty: Ty::Ptr(Box::new(tb.ty.clone())), kind: TypedExprKind::AddrOf(Box::new(tb)), at: NOWHERE } } else { tb };
                        Ok(TypedExpr { ty: Ty::I64, kind: TypedExprKind::Block { body: Box::new(TypedBlock::made(vec![TypedStmt::Expr(made)])), value: Box::new(known) }, at: NOWHERE })
                    }
                    Ty::Array { elem, len } => {
                        let places = self.lettered(mod_id, expr.span, &tb.ty, elem, *len, name)?;
                        if let [one] = places[..] {
                            return Ok(element_at(tb, elem, one));
                        }
                        // Each element is read from the one array, worked out once.
                        let (before, from) = if has_no_effect(base) {
                            (None, tb)
                        } else {
                            let kept = self.equality_temp();
                            let from = TypedExpr { ty: tb.ty.clone(), kind: TypedExprKind::Local(kept.clone()), at: NOWHERE };
                            (Some(TypedStmt::Let { name: kept, ty: tb.ty.clone(), init: tb, fixed: false }), from)
                        };
                        let picked = TypedExpr {
                            ty: Ty::Array { elem: elem.clone(), len: places.len() },
                            kind: TypedExprKind::ArrayLit(places.iter().map(|&i| element_at(from.clone(), elem, i)).collect()),
                            at: NOWHERE,
                        };
                        Ok(match before {
                            None => picked,
                            Some(before) => TypedExpr { ty: picked.ty.clone(), kind: TypedExprKind::Block { body: Box::new(TypedBlock::made(vec![before])), value: Box::new(picked) }, at: NOWHERE },
                        })
                    }
                    // The field alone is copied out of the record's definition: copying the
                    // whole definition for each read made a record's fields, each read once,
                    // cost their square (BUG 284).
                    Ty::Struct(sid) => {
                        let sdef = &self.types.structs[*sid];
                        let Some(f) = sdef.fields.iter().find(|f| &f.name == name).cloned() else {
                            return Err(self.no_field(mod_id, expr.span, *sid, name));
                        };
                        Ok(Self::field_read(tb, &f, false))
                    }
                    Ty::Ptr(inner) => {
                        if let Ty::Struct(sid) = inner.as_ref() {
                            let sdef = &self.types.structs[*sid];
                            let Some(f) = sdef.fields.iter().find(|f| &f.name == name).cloned() else {
                                return Err(self.no_field(mod_id, expr.span, *sid, name));
                            };
                            Ok(Self::field_read(tb, &f, true))
                        } else {
                            Err(self.err(
                                mod_id,
                                expr.span,
                                format!(
                                    "cannot access field '{}' on type {}{}",
                                    name,
                                    self.types.display_ty(&tb.ty),
                                    self.field_of_what_it_is_made_from(&tb.ty, name).unwrap_or_default()
                                ),
                            ))
                        }
                    }
                    Ty::Row(_) => {
                        let row = self.types.display_ty(&tb.ty);
                        let first = written(base).map_or("its first item is at `[0]`".to_string(), |w| format!("its first item is `{w}[0]`"));
                        Err(self.err(mod_id, expr.span, format!("a {row} is a row, which has no '{name}'; {first}")))
                    }
                    Ty::Optional(_) => Err(self.maybe_null(mod_id, expr.span, &tb, scopes)),
                    _ => Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "cannot access field '{}' on type {}{}",
                            name,
                            self.types.display_ty(&tb.ty),
                            self.field_of_what_it_is_made_from(&tb.ty, name).unwrap_or(Self::how_to_open(&tb.ty).to_string())
                        ),
                    )),
                }
            }
            ExprKind::Index { base, index } => {
                // `f[i64]`: a generic function given its one type argument, as a value (M323).
                if let Some((sym @ Symbol::GenericFn { .. }, written)) = self.fn_path_symbol(mod_id, base, scopes) {
                    let Some(te) = expr_as_type_arg(index) else {
                        return Err(self.err(mod_id, index.span, crate::ast::NOT_WORKED_OUT_IN_BRACKETS));
                    };
                    return self.named_fn_value(mod_id, sym, &written, Some(std::slice::from_ref(&te)), expected, type_subst, expr.span);
                }
                let tb = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                let tb = self.unchecked_use(mod_id, expr.span, tb, scopes)?;
                self.star_needed(mod_id, expr.span, base, &tb, "[..]")?;
                let tb = inside(tb);
                let ti = self.check_place(mod_id, index, scopes, ret_ty, type_subst)?;
                if !ti.ty.is_int() {
                    return Err(self.err(mod_id, index.span, "index must be an integer"));
                }
                // A distinct array is indexed as its base is.
                let elem_ty = match tb.ty.base() {
                    Ty::Row(e) | Ty::Slice(e) | Ty::Array { elem: e, .. } => (**e).clone(),
                    Ty::Ptr(_) => return Err(self.no_items(mod_id, expr.span, base, &tb)),
                    Ty::Optional(_) => return Err(self.maybe_null(mod_id, expr.span, &tb, scopes)),
                    _ => {
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!(
                                "cannot index into type {}",
                                self.types.display_ty(&tb.ty)
                            ),
                        ));
                    }
                };
                // A number written as the index of a fixed-size array is checked now: outside
                // the array, the access could only read or write something else.
                if let Ty::Array { len, .. } = tb.ty.base()
                    && !self.guessing
                    && let Some(i) = self.const_int_in_type(&ti)
                    && (i < 0 || i >= *len as i128)
                {
                    return Err(self.err(
                        mod_id,
                        index.span,
                        format!("index {i} is out of bounds for an array of {len} elements"),
                    ));
                }
                Ok(TypedExpr {
                    ty: elem_ty,
                    kind: TypedExprKind::Index {
                        base: Box::new(tb),
                        index: Box::new(ti),
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::SliceExpr { base, start, end } => {
                let tb = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                let tb = self.unchecked_use(mod_id, expr.span, tb, scopes)?;
                self.star_needed(mod_id, expr.span, base, &tb, "[..]")?;
                let tb = inside(tb);
                let elem_ty = match tb.ty.base() {
                    Ty::Slice(e) | Ty::Array { elem: e, .. } | Ty::Row(e) => (**e).clone(),
                    Ty::Ptr(_) => return Err(self.no_items(mod_id, expr.span, base, &tb)),
                    _ => {
                        return Err(self.err(
                            mod_id,
                            expr.span,
                            format!("cannot slice type {}", self.types.display_ty(&tb.ty)),
                        ));
                    }
                };
                let ts = match start {
                    Some(s) => Some(Box::new(self.check_place(mod_id, s, scopes, ret_ty, type_subst)?)),
                    None => None,
                };
                let te = match end {
                    Some(e) => Some(Box::new(self.check_place(mod_id, e, scopes, ret_ty, type_subst)?)),
                    None => None,
                };
                for (bound, given) in [(&ts, start), (&te, end)] {
                    if let (Some(b), Some(g)) = (bound, given)
                        && !b.ty.is_int()
                    {
                        return Err(self.err(
                            mod_id,
                            g.span,
                            format!("a slice bound must be an integer, found {}", self.types.display_ty(&b.ty)),
                        ));
                    }
                }
                if matches!(tb.ty.base(), Ty::Row(_)) && te.is_none() {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "a row does not know where it ends, so a slice of it says: `p[0..n]`; `^p[i]` is the row from `i` on",
                    ));
                }
                // Bounds written as numbers are checked now, as a written index is.
                if !self.guessing {
                    let written = |bound: &Option<Box<TypedExpr>>, at: &Option<Box<Expr>>| Some((self.const_int_in_type(bound.as_ref()?)?, at.as_ref()?.span));
                    let (from, to) = (written(&ts, start), written(&te, end));
                    if let (Some((a, at)), Some((b, to))) = (from, to)
                        && a > b
                    {
                        return Err(self.err(mod_id, at.merge(to), format!("a slice from {a} to {b} runs backwards: it goes from its first item up to the one after its last")));
                    }
                    if let Ty::Array { len, .. } = tb.ty.base()
                        && let Some((n, at)) = [from, to].into_iter().flatten().find(|b| b.0 < 0 || b.0 > *len as i128)
                    {
                        return Err(self.err(mod_id, at, format!("a slice bound of {n} is outside an array of {len} elements, whose bounds are 0 to {len}")));
                    }
                }
                Ok(TypedExpr {
                    // A piece of a run taken as one value is one too.
                    ty: if tb.ty.run_of().is_some() { tb.ty.clone() } else { Ty::Slice(Box::new(elem_ty)) },
                    kind: TypedExprKind::SliceExpr {
                        base: Box::new(tb),
                        start: ts,
                        end: te,
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::StructLit { ty, fields } => {
                let given = !matches!(&ty.kind, TypeExprKind::Named { args, .. } if args.is_empty());
                let wanted = self.record_wanted(mod_id, ty, expected);
                let resolved = match &wanted {
                    Some(Ok(told)) if !given => told.clone(),
                    Some(Err(untold)) if !given => return Err(self.err(mod_id, expr.span, untold.clone())),
                    _ => self.resolve_type(mod_id, ty, type_subst)?,
                };
                if let TypeExprKind::Named { args, .. } = &ty.kind
                    && let Some(first) = args.first()
                    && matches!(&wanted, Some(Ok(told)) if *told == resolved)
                    && let Some(lint) = self.listing(mod_id, type_subst)
                {
                    lint.note(mod_id, crate::lint::Found::List { span: expr.span, first: first.span });
                }
                let Ty::Struct(sid) = resolved else {
                    let TypeExprKind::Named { name, .. } = &ty.kind else { unreachable!("a record is given by its name") };
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!("'{}' is not a struct type", name),
                    ));
                };
                let sdef = self.types.structs[sid].clone();
                if sdef.overlay && fields.len() > 1 {
                    return Err(self.err(mod_id, expr.span, "an untagged union initializer accepts at most one field"));
                }
                let mut seen_fields: HashSet<String> = HashSet::default();
                let mut typed_fields = Vec::new();
                for (fname, fexpr) in fields {
                    let Some(sf) = sdef.fields.iter().find(|f| &f.name == fname) else {
                        let hint = near_or_all(fname, "fields", sdef.fields.iter().map(|f| f.name.as_str()));
                        return Err(self.err(
                            mod_id,
                            fexpr.span,
                            format!("struct '{}' has no field '{}'{}", sdef.name, fname, hint),
                        ));
                    };
                    if !seen_fields.insert(fname.clone()) {
                        return Err(self.err(
                            mod_id,
                            fexpr.span,
                            format!("duplicate field '{}' in struct literal '{}'", fname, sdef.name),
                        ));
                    }
                    let tv = self.check_expr(
                        mod_id,
                        fexpr,
                        Some(&sf.ty),
                        scopes,
                        ret_ty,
                        type_subst,
                    )?;
                    if tv.ty != sf.ty {
                        return Err(self.err(
                            mod_id,
                            fexpr.span,
                            format!(
                                "field '{}' expects {}, found {}{}",
                                fname,
                                self.types.display_ty(&sf.ty),
                                self.types.display_ty(&tv.ty),
                                self.types_note(&sf.ty, &tv.ty)
                            ),
                        ));
                    }
                    if let Some((_, w)) = sf.bits {
                        self.refuse_bits(mod_id, fexpr.span, fname, &sf.ty, w as u32, &tv)?;
                    }
                    typed_fields.push((sf.clone(), tv));
                }
                for sf in &sdef.fields {
                    if !sdef.overlay && !seen_fields.contains(&sf.name) {
                        if let Some(def_val) = self.struct_defaults.get(&(sid, sf.name.clone())) {
                            typed_fields.push((sf.clone(), def_val.clone()));
                        } else {
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!(
                                    "struct '{}' is missing required field '{}' (no default value)",
                                    sdef.name, sf.name
                                ),
                            ));
                        }
                    }
                }
                // Bit fields are put together after the others: the values are worked out before that, in
                // the order written, where the order can matter, and so is one that may not fit.
                let mut before = Vec::new();
                if typed_fields.iter().any(|(sf, _)| sf.bits.is_some()) {
                    let ordered = typed_fields.iter().any(|(_, value)| !value.only_reads());
                    for (sf, value) in &mut typed_fields {
                        let is_number = matches!(value.kind, TypedExprKind::Int(_) | TypedExprKind::Bool(_));
                        let held = TypedExpr { ty: value.ty.clone(), kind: TypedExprKind::Local(self.equality_temp()), at: NOWHERE };
                        let stop = sf.bits.filter(|_| !is_number).and_then(|(_, w)| self.stop_unless_bits_fit(mod_id, expr.span, &sf.name, &sf.ty, w as u32, &held));
                        if !is_number && (ordered || stop.is_some()) {
                            let TypedExprKind::Local(name) = &held.kind else { unreachable!("made just above") };
                            let (name, ty) = (name.clone(), value.ty.clone());
                            before.push(TypedStmt::Let { name, ty, init: std::mem::replace(value, held), fixed: false });
                            before.extend(stop);
                        }
                    }
                }
                let made = TypedExpr {
                    ty: Ty::Struct(sid),
                    kind: TypedExprKind::StructLit {
                        struct_id: sid,
                        fields: Self::pack_bit_fields(typed_fields),
                    },
                    at: NOWHERE,
                };
                if before.is_empty() {
                    return Ok(made);
                }
                let positions = vec![expr.span; before.len()];
                Ok(TypedExpr { ty: made.ty.clone(), kind: TypedExprKind::Block { body: Box::new(TypedBlock { stmts: before, positions }), value: Box::new(made) }, at: NOWHERE })
            }
            ExprKind::ArrayLit(elems) => {
                if elems.is_empty() {
                    // Where a slice is wanted, one of nothing, at an address that is no item's.
                    if let Some(Ty::Slice(elem)) = expected {
                        let int = |v: i64| Box::new(TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(v), at: NOWHERE });
                        let align = self.types.align_of(elem) as i64;
                        let row = TypedExpr { ty: Ty::Row(elem.clone()), kind: TypedExprKind::Cast { expr: int(align), target_ty: Ty::Row(elem.clone()) }, at: NOWHERE };
                        return Ok(TypedExpr {
                            ty: Ty::Slice(elem.clone()),
                            kind: TypedExprKind::SliceExpr { base: Box::new(row), start: Some(int(0)), end: Some(int(0)) },
                            at: NOWHERE,
                        });
                    }
                    return Err(self.err(mod_id, expr.span, "`[]` is a slice of nothing, and no slice is wanted here"));
                }
                let exp_elem = match expected {
                    Some(Ty::Array { elem, .. }) => Some(elem.as_ref()),
                    _ => None,
                };
                let first = self.check_expr(mod_id, &elems[0], exp_elem, scopes, ret_ty, type_subst)?;
                let elem_ty = first.ty.clone();
                let mut typed_elems = vec![first];
                for e in &elems[1..] {
                    let te = self.check_expr(mod_id, e, Some(&elem_ty), scopes, ret_ty, type_subst)?;
                    if te.ty != elem_ty {
                        return Err(self.err(
                            mod_id,
                            e.span,
                            format!(
                                "array element type mismatch: expected {}, found {}{}",
                                self.types.display_ty(&elem_ty),
                                self.types.display_ty(&te.ty),
                                self.types_note(&elem_ty, &te.ty)
                            ),
                        ));
                    }
                    typed_elems.push(te);
                }
                let len = typed_elems.len();
                Ok(TypedExpr {
                    ty: self.array_ty(mod_id, elem_ty, len, expr.span)?,
                    kind: TypedExprKind::ArrayLit(typed_elems),
                    at: NOWHERE,
                })
            }
            ExprKind::ArrayRepeat { val, count } => {
                let count_val = self.constant_int(mod_id, count, "a repeat count", type_subst)?;
                if count_val <= 0 {
                    return Err(self.err(
                        mod_id,
                        count.span,
                        format!("array repeat length must be positive, found {count_val}"),
                    ));
                }
                let exp_elem = match expected {
                    Some(Ty::Array { elem, .. }) => Some(elem.as_ref()),
                    _ => None,
                };
                let typed_val = self.check_expr(mod_id, val, exp_elem, scopes, ret_ty, type_subst)?;
                let elem_ty = typed_val.ty.clone();
                let len = count_val as usize;
                Ok(TypedExpr {
                    ty: self.array_ty(mod_id, elem_ty, len, expr.span)?,
                    kind: TypedExprKind::ArrayRepeat {
                        val: Box::new(typed_val),
                        len,
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::TupleLit(elems) => {
                let expected_fields: Option<Vec<Ty>> = match expected {
                    Some(Ty::Struct(sid)) => Some(
                        self.types.structs[*sid]
                            .fields
                            .iter()
                            .map(|f| f.ty.clone())
                            .collect(),
                    ),
                    _ => None,
                };
                let mut elem_tys = Vec::with_capacity(elems.len());
                let mut typed_elems = Vec::with_capacity(elems.len());
                for (i, e) in elems.iter().enumerate() {
                    let exp_i = expected_fields.as_ref().and_then(|v| v.get(i));
                    let te = self.check_expr(mod_id, e, exp_i, scopes, ret_ty, type_subst)?;
                    elem_tys.push(te.ty.clone());
                    typed_elems.push(te);
                }
                let sid = self.intern_tuple_struct(elem_tys);
                let sdef = &self.types.structs[sid];
                let fields: Vec<(usize, TypedExpr)> = sdef
                    .fields
                    .iter()
                    .zip(typed_elems)
                    .map(|(sf, te)| (sf.offset, te))
                    .collect();
                Ok(TypedExpr {
                    ty: Ty::Struct(sid),
                    kind: TypedExprKind::StructLit {
                        struct_id: sid,
                        fields,
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                let told = type_args.first().and_then(|first| {
                    let lint = self.listing(mod_id, type_subst)?;
                    let told = self.try_reading(scopes, |sema, scopes| sema.check_call(mod_id, callee, &[], args, expected, scopes, ret_ty, type_subst, expr.span));
                    let Ok(TypedExpr { kind: TypedExprKind::Call { fn_id, .. }, .. }) = told else { return None };
                    Some((lint, fn_id, first.span))
                });
                let call = self.check_call(mod_id, callee, type_args, args, expected, scopes, ret_ty, type_subst, expr.span)?;
                if let Some((lint, told, first)) = told
                    && matches!(call.kind, TypedExprKind::Call { fn_id, .. } if fn_id == told)
                {
                    lint.note(mod_id, crate::lint::Found::List { span: expr.span, first });
                }
                Ok(call)
            }
            ExprKind::Ok(inner) => {
                let Some(Ty::ErrorUnion { ok, err }) = expected else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "'ok(...)' requires an expected error-union type (T ! E)",
                    ));
                };
                let typed_inner = match inner {
                    // `ok()` is the whole success of a `void ! E`.
                    None => {
                        if **ok != Ty::Void {
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!(
                                    "'ok()' carries no value, but the success type here is {}; write ok(value)",
                                    self.types.display_ty(ok)
                                ),
                            ));
                        }
                        None
                    }
                    Some(inner) => {
                        let ti =
                            self.check_expr(mod_id, inner, Some(ok), scopes, ret_ty, type_subst)?;
                        if ti.ty != **ok {
                            return Err(self.err(
                                mod_id,
                                expr.span,
                                format!(
                                    "ok(...) type mismatch: expected {}, found {}{}",
                                    self.types.display_ty(ok),
                                    self.types.display_ty(&ti.ty),
                                    self.types_note(ok, &ti.ty)
                                ),
                            ));
                        }
                        Some(Box::new(ti))
                    }
                };
                Ok(TypedExpr {
                    ty: Ty::ErrorUnion {
                        ok: ok.clone(),
                        err: err.clone(),
                    },
                    kind: TypedExprKind::Ok(typed_inner),
                    at: NOWHERE,
                })
            }
            ExprKind::Err(inner) => {
                let Some(Ty::ErrorUnion { ok, err }) = expected else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "'err(...)' requires an expected error-union type (T ! E)",
                    ));
                };
                let ti = self.check_expr(mod_id, inner, Some(err), scopes, ret_ty, type_subst)?;
                if ti.ty != **err {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "err(...) type mismatch: expected {}, found {}{}",
                            self.types.display_ty(err),
                            self.types.display_ty(&ti.ty),
                            self.types_note(err, &ti.ty)
                        ),
                    ));
                }
                Ok(TypedExpr {
                    ty: Ty::ErrorUnion {
                        ok: ok.clone(),
                        err: err.clone(),
                    },
                    kind: TypedExprKind::Err(Box::new(ti)),
                    at: NOWHERE,
                })
            }
            ExprKind::Try(_) if self.in_fixed => Err(self.err(
                mod_id,
                expr.span,
                "'try' cannot leave a `$`, whose value is worked out when compiling; `catch` gives a value in the failure's place",
            )),
            ExprKind::Try(inner) => {
                if self.in_defer {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "'try' is not allowed inside 'defer' (it would return from the function); handle the error with 'catch'",
                    ));
                }
                let ti = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                let Ty::ErrorUnion { ok, err } = ti.ty.clone() else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "try expects T ! E, found {}{}",
                            self.types.display_ty(&ti.ty),
                            Self::how_to_open(&ti.ty)
                        ),
                    ));
                };
                if self.in_test {
                    return self.try_in_test(mod_id, expr.span, ti, scopes);
                }
                let Ty::ErrorUnion { err: fn_err, .. } = ret_ty else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        "'try' can only be used in a function returning an error union (T ! E); `catch` gives a value in the failure's place",
                    ));
                };
                if err != *fn_err {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "try propagates {}, {} returns {}",
                            self.types.display_ty(&err),
                            self.checking.as_deref().unwrap_or("this function"),
                            self.types.display_ty(fn_err)
                        ),
                    ));
                }
                Ok(TypedExpr {
                    ty: *ok,
                    kind: TypedExprKind::Try(Box::new(ti)),
                    at: NOWHERE,
                })
            }
            ExprKind::Catch {
                expr: inner,
                err_binding,
                handler,
            } => {
                let ti = self.check_expr(mod_id, inner, None, scopes, ret_ty, type_subst)?;
                let Ty::ErrorUnion { ok, err } = ti.ty.clone() else {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "catch expects T ! E, found {}{}",
                            self.types.display_ty(&ti.ty),
                            Self::how_to_open(&ti.ty)
                        ),
                    ));
                };
                // Where a `?T` is expected and `T` is what the call gives on success, the `catch`
                // gives the `?T`: the value on success, or what the handler yields, which may be
                // `null`. A call that gives a `?U` keeps its own `null`.
                let value_ty: Ty = match expected {
                    Some(t @ Ty::Optional(i)) if **i == *ok && (t.is_optional_pointer() || !matches!(*ok, Ty::Optional(_))) => t.clone(),
                    _ => (*ok).clone(),
                };
                // `strata lint` hints that `catch |e| { return err(e) }` is `try`, in a function
                // whose error type is `e`'s, where the two do the same.
                if let Some(lint) = self.snode_lint
                    && let Some(bname) = err_binding
                    && let [only] = handler.stmts.as_slice()
                    && let StmtKind::Return(Some(ret)) = &only.kind
                    && let ExprKind::Err(e) = &ret.kind
                    && let ExprKind::Ident(n) = &e.kind
                    && n == bname
                    && let Ty::ErrorUnion { err: fn_err, .. } = ret_ty
                    && **fn_err == *err
                {
                    lint.note(mod_id, crate::lint::Found::Catch { span: expr.span, operand: inner.span });
                }
                scopes.push(HashMap::default());
                let eb = if let Some(bname) = err_binding {
                    self.declare_local(scopes, bname.clone(), LocalVar::new((*err).clone(), false));
                    Some((bname.clone(), (*err).clone()))
                } else {
                    None
                };
                // The handler stands in for the ok value: its block ends in an expression of
                // that type, or leaves with `return`, `break` or `continue`.
                let mut hstmts = Vec::new();
                let mut yields_value = false;
                // What the handler finds out is known only where it ran.
                let mark = self.narrowed.len();
                for (idx, st) in handler.stmts.iter().enumerate() {
                    // With no value to yield (`void ! E`), the last line is a statement like any
                    // other, so an error union left there is still refused.
                    let read = if idx + 1 < handler.stmts.len() || *ok == Ty::Void {
                        None
                    } else if let StmtKind::Expr(e) = &st.kind {
                        (!self.is_skip(mod_id, e)).then_some(std::borrow::Cow::Borrowed(e))
                    } else {
                        Self::handler_value(st).map(std::borrow::Cow::Owned)
                    };
                    if let Some(e) = read.as_deref() {
                            let mut te = self.check_branch(
                                mod_id,
                                e,
                                Some(&value_ty),
                                scopes,
                                ret_ty,
                                type_subst,
                            )?;
                            if te.leaves() {
                                te.stand_in_for(&value_ty);
                            }
                            if te.ty != value_ty {
                                return Err(self.err(
                                    mod_id,
                                    e.span,
                                    format!(
                                        "catch expects {}, found {}{}",
                                        self.types.display_ty(&value_ty),
                                        self.types.display_ty(&te.ty),
                                        self.types_note(&value_ty, &te.ty)
                                    ),
                                ));
                            }
                            yields_value = true;
                            hstmts.push(TypedStmt::Expr(te));
                            continue;
                        }
                    let in_loop = self.in_loop;
                    self.before_a_defer(st, &handler.stmts[idx + 1..], None);
                    hstmts.push(self.check_stmt(mod_id, st, scopes, ret_ty, type_subst, in_loop)?);
                }
                self.after_the_defers(&handler.stmts, scopes);
                self.narrowed.truncate(mark);
                self.close_scope(mod_id, scopes)?;
                if *ok != Ty::Void && !yields_value && !self.block_always_exits(mod_id, handler) {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "'catch' handler must end with a value of type {} or leave with 'return', 'break' or 'continue'",
                            self.types.display_ty(&ok)
                        ),
                    ));
                }
                Ok(TypedExpr {
                    ty: value_ty,
                    kind: TypedExprKind::Catch {
                        expr: Box::new(ti),
                        err_binding: eb.map(Box::new),
                        handler: Box::new(TypedBlock { stmts: hstmts, positions: handler.stmts.iter().map(|st| st.span).collect() }),
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let is_branch = std::mem::take(&mut self.is_branch);
                let tc =
                    self.check_expr(mod_id, cond, Some(&Ty::Bool), scopes, ret_ty, type_subst)?;
                if tc.ty != Ty::Bool {
                    return Err(self.no_condition(mod_id, cond.span, "'if' condition", &tc.ty));
                }
                // The side the type parameters rule out only has its names looked up.
                if let Some(taken) = self.settled(mod_id, cond, &tc, scopes, type_subst) {
                    let (it, other) = if taken { (then_expr, else_expr) } else { (else_expr, then_expr) };
                    self.untaken_expr(mod_id, other, scopes, type_subst)?;
                    // The first side's type is offered to a number or a `null` in the other, as ever.
                    let first = if taken || expected.is_some() { None } else { self.would_be(mod_id, other, scopes, ret_ty, type_subst) };
                    let mark = self.assume(mod_id, cond, taken, scopes);
                    let as_first = first.and_then(|ty| {
                        let warned = self.warnings.len();
                        let read = self.try_reading(scopes, |sema, scopes| sema.check_branch(mod_id, it, Some(&ty), scopes, ret_ty, type_subst));
                        if read.is_err() {
                            self.warnings.truncate(warned);
                        }
                        read.ok()
                    });
                    let it = match as_first {
                        Some(read) => Ok(read),
                        None => self.check_branch(mod_id, it, expected, scopes, ret_ty, type_subst),
                    };
                    self.narrowed.truncate(mark);
                    let mut it = it?;
                    // It leaves for these types: the value is the other side's, for others.
                    if it.leaves() {
                        match expected.cloned().or_else(|| self.would_be(mod_id, other, scopes, ret_ty, type_subst)) {
                            Some(ty) => it.stand_in_for(&ty),
                            None if is_branch => {}
                            None => return Err(self.no_branch_gives(mod_id, expr.span, "if")),
                        }
                    }
                    return Ok(it);
                }
                let mark = self.assume(mod_id, cond, true, scopes);
                let tt = self.check_branch(mod_id, then_expr, expected, scopes, ret_ty, type_subst);
                self.narrowed.truncate(mark);
                let mut tt = tt?;
                let mark = self.assume(mod_id, cond, false, scopes);
                let given = if tt.leaves() { expected } else { Some(&tt.ty) };
                let te = self.check_branch(mod_id, else_expr, given, scopes, ret_ty, type_subst);
                self.narrowed.truncate(mark);
                let mut te = te?;
                match (tt.leaves(), te.leaves()) {
                    (true, true) if !is_branch => return Err(self.no_branch_gives(mod_id, expr.span, "if")),
                    (true, _) => tt.stand_in_for(&te.ty),
                    (_, true) => te.stand_in_for(&tt.ty),
                    _ => {}
                }
                if tt.ty != te.ty {
                    return Err(self.err(
                        mod_id,
                        expr.span,
                        format!(
                            "'if' expression branches have incompatible types: {} vs {}{}",
                            self.types.display_ty(&tt.ty),
                            self.types.display_ty(&te.ty),
                            self.two_of_one_name(&tt.ty, &te.ty)
                        ),
                    ));
                }
                self.hint_chain_value(mod_id, expr, scopes, type_subst);
                Ok(TypedExpr {
                    ty: tt.ty.clone(),
                    kind: TypedExprKind::IfExpr {
                        cond: Box::new(tc),
                        then_expr: Box::new(tt),
                        else_expr: Box::new(te),
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                if arms.is_empty() {
                    return Err(self.err(mod_id, expr.span, "match expression must have at least one arm"));
                }
                let is_branch = std::mem::take(&mut self.is_branch);
                let mut arm_ty: Option<Ty> = expected.cloned();
                let heads: Vec<_> = arms.iter().map(|a| (&a.pattern, a.guard.as_ref(), a.span)).collect();
                let (ts, mut typed_arms) =
                    self.check_match(mod_id, scrutinee, &heads, scopes, ret_ty, type_subst, &mut |this, i, scopes| {
                        let arm = &arms[i];
                        let tv = this.check_branch(mod_id, &arm.value, arm_ty.as_ref(), scopes, ret_ty, type_subst)?;
                        if tv.leaves() {
                            return Ok(tv);
                        }
                        match &arm_ty {
                            Some(et) if tv.ty != *et => Err(this.err(
                                mod_id,
                                arm.span,
                                format!(
                                    "match arm type mismatch: expected {}, found {}{}",
                                    this.types.display_ty(et),
                                    this.types.display_ty(&tv.ty),
                                    this.types_note(et, &tv.ty)
                                ),
                            )),
                            Some(_) => Ok(tv),
                            None => {
                                arm_ty = Some(tv.ty.clone());
                                Ok(tv)
                            }
                        }
                    })?;
                self.check_cover(mod_id, &ts.ty, &covers(&typed_arms, arms.iter().map(|a| (&a.pattern, a.span))), true, expr.span)?;
                self.hint_match_value(mod_id, expr.span, scrutinee, &ts.ty, arms, typed_arms.iter().map(|a| &a.pattern).collect(), scopes, type_subst);
                if !is_branch && typed_arms.iter().all(|a| a.body.leaves()) {
                    return Err(self.no_branch_gives(mod_id, expr.span, "match"));
                }
                let ty = arm_ty.unwrap_or(Ty::Void);
                typed_arms.iter_mut().filter(|a| a.body.leaves()).for_each(|a| a.body.stand_in_for(&ty));
                Ok(TypedExpr {
                    ty,
                    kind: TypedExprKind::MatchExpr {
                        scrutinee: Box::new(ts),
                        arms: typed_arms,
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::Left => Ok(TypedExpr { ty: expected.cloned().unwrap_or(Ty::Void), kind: TypedExprKind::Left, at: NOWHERE }),
            ExprKind::Block { stmts, value } => {
                // The statements see the loops and labels of the statement the expression is
                // part of, so `break` and `continue` work in them as anywhere else there.
                let in_loop = self.in_loop;
                let is_branch = std::mem::take(&mut self.is_branch);
                scopes.push(HashMap::default());
                let mut typed = Vec::with_capacity(stmts.len());
                for (i, st) in stmts.iter().enumerate() {
                    self.before_a_defer(st, &stmts[i + 1..], Some(value));
                    typed.push(self.check_stmt(mod_id, st, scopes, ret_ty, type_subst, in_loop)?);
                }
                let tv = if is_branch {
                    self.check_branch(mod_id, value, expected, scopes, ret_ty, type_subst)?
                } else {
                    self.check_expr(mod_id, value, expected, scopes, ret_ty, type_subst)?
                };
                self.after_the_defers(stmts, scopes);
                self.close_scope(mod_id, scopes)?;
                Ok(TypedExpr {
                    ty: tv.ty.clone(),
                    kind: TypedExprKind::Block {
                        body: Box::new(TypedBlock { stmts: typed, positions: stmts.iter().map(|st| st.span).collect() }),
                        value: Box::new(tv),
                    },
                    at: NOWHERE,
                })
            }
            ExprKind::Instantiate { base, type_args } => match self.fn_path_symbol(mod_id, base, scopes) {
                Some((sym, written)) => self.named_fn_value(mod_id, sym, &written, Some(type_args), expected, type_subst, expr.span),
                None => Err(self.err(
                    mod_id,
                    expr.span,
                    "type arguments in brackets follow a generic function's name (`f[i64, u8]`), and this is not one",
                )),
            },
            ExprKind::FnLit { params, ret, body } => {
                self.refuse_repeated(mod_id, "fn", "parameter", params.iter().map(|p| (&p.name, p.span)))?;
                let mut param_pairs = Vec::with_capacity(params.len());
                let mut param_tys = Vec::with_capacity(params.len());
                for p in params {
                    let pt = self.resolve_type(mod_id, &p.ty, type_subst)?;
                    param_pairs.push((p.name.clone(), pt.clone()));
                    param_tys.push(pt);
                }
                let fn_ret = match ret {
                    Some(r) => self.resolve_type(mod_id, r, type_subst)?,
                    None => Ty::Void,
                };
                let fn_id = self.functions.len();
                let mangled = format!("m{mod_id}_anon{fn_id}");
                self.fn_sigs.push((param_tys.clone(), fn_ret.clone()));
                self.functions.push(TypedFn {
                    id: fn_id,
                    name: mangled,
                    file: self.mod_envs[mod_id].file_name.clone(),
                    params: param_pairs.clone(),
                    ret: fn_ret.clone(),
                    body: TypedBlock::made(Vec::new()),
                    conv: CallConv::Strata,
                    instead: None,
                });

                let mut fn_scopes = vec![HashMap::default()];
                for (pn, pt) in &param_pairs {
                    fn_scopes[0].insert(pn.clone(), LocalVar::new(pt.clone(), false));
                }
                let typed_body = self.with_fresh_fn_context(|sema| {
                    let typed = sema.check_block(mod_id, body, &mut fn_scopes, &fn_ret, type_subst, false)?;
                    sema.require_return(mod_id, body, &fn_ret).map(|()| typed)
                });
                self.functions[fn_id].body = typed_body.map_err(|mut why| {
                    if let Some(name) = self.local_not_seen(mod_id, body.span, scopes, &why) {
                        why.message = format!("`{name}` is a variable of the function around this one, and a function sees its own only: give it what it needs as a parameter");
                    }
                    why
                })?;
                self.erase_distinct_in(fn_id);
                self.bodies_done.insert(fn_id);

                Ok(self.fn_value(fn_id, expected))
            }
        }
    }

    fn build_union_lit(
        &mut self,
        mod_id: ModuleId,
        uid: UnionId,
        vname: &str,
        args: &[Expr],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let udef = self.types.unions[uid].clone();
        let Some(vdef) = udef.variants.iter().find(|v| v.name == vname) else {
            return Err(self.err(
                mod_id,
                span,
                format!("choice '{}' has no variant '{}'{}", udef.name, vname, near_or_all(vname, "variants", udef.variants.iter().map(|v| v.name.as_str()))),
            ));
        };
        if args.len() != vdef.payload_tys.len() {
            return Err(self.err(
                mod_id,
                span,
                format!(
                    "variant '{}.{}' expects {} argument(s), got {}",
                    udef.name,
                    vname,
                    vdef.payload_tys.len(),
                    args.len()
                ),
            ));
        }
        let mut payloads = Vec::new();
        for ((arg, pty), &off) in args
            .iter()
            .zip(vdef.payload_tys.iter())
            .zip(vdef.payload_offsets.iter())
        {
            let ta = self.check_expr(mod_id, arg, Some(pty), scopes, ret_ty, type_subst)?;
            if ta.ty != *pty {
                return Err(self.err(
                    mod_id,
                    arg.span,
                    format!(
                        "variant payload type mismatch: expected {}, found {}{}",
                        self.types.display_ty(pty),
                        self.types.display_ty(&ta.ty),
                        self.types_note(pty, &ta.ty)
                    ),
                ));
            }
            payloads.push((off, ta));
        }
        Ok(TypedExpr {
            ty: Ty::Union(uid),
            kind: TypedExprKind::UnionLit {
                union_id: uid,
                tag: vdef.tag,
                payloads,
            },
            at: NOWHERE,
        })
    }

    /// True if `e` is a variable, or fields of one: something that holds data rather than
    /// naming a function.
    fn rooted_in_variable(&self, mod_id: ModuleId, e: &Expr, scopes: &[HashMap<String, LocalVar>]) -> bool {
        match &e.kind {
            ExprKind::Ident(n) => {
                Self::lookup_var(scopes, n).is_some()
                    || matches!(self.mod_envs[mod_id].symbols.get(n), Some(Symbol::Global(..)))
            }
            // `lib.TABLE`: another module's `let` or `var`.
            ExprKind::Field { base, name: field } if matches!(&base.kind, ExprKind::Ident(m) if Self::lookup_var(scopes, m).is_none() && self.mod_envs[mod_id].imports.contains_key(m)) => {
                let ExprKind::Ident(m) = &base.kind else { return false };
                let other = self.mod_envs[mod_id].imports[m];
                matches!(self.mod_envs[other].symbols.get(field), Some(Symbol::Global(..)))
            }
            ExprKind::Field { base, .. } => self.rooted_in_variable(mod_id, base, scopes),
            _ => false,
        }
    }

    /// Refuse type arguments given to what has none: a function held in a value, a method of an interface, a
    /// variant of a choice.
    fn no_type_args(&self, mod_id: ModuleId, type_args: &[TypeExpr]) -> Result<(), Diagnostic> {
        match type_args.first() {
            Some(first) => Err(self.err(mod_id, first.span, "type arguments are for a generic function called by its name, and this is not one")),
            None => Ok(()),
        }
    }

    fn check_call(
        &mut self,
        mod_id: ModuleId,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[Expr],
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        // `fs[i](x)` and `self.handlers[0](x)`: brackets after an array, slice or pointer
        // index it, though the parser read them as type arguments (BUGS 182).
        if let [only] = type_args
            && let Some(index) = type_arg_as_expr(only)
        {
            let has_items = |ty: &Ty| matches!(ty.base(), Ty::Array { .. } | Ty::Slice(_) | Ty::Ptr(_) | Ty::Row(_));
            // What the brackets follow, and what of it is checked already.
            let mut of = Box::new(callee.clone());
            let mut checked = None;
            let indexes = match (&callee.kind, &mut of.kind) {
                // Typing the callee only marks its variable used, which the indexed call does too.
                _ if self.rooted_in_variable(mod_id, callee, scopes) => {
                    let read = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, callee, None, scopes, ret_ty, type_subst));
                    read.is_ok_and(|t| has_items(&t.ty))
                }
                // A field or a method of a value, `rows[i].handlers[j](x)` (BUG 897): the value is checked once,
                // for the reading that is taken.
                (ExprKind::Field { base, name }, ExprKind::Field { base: copy, .. }) if gives_a_value(base) => {
                    let typed = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                    let record = if let Ty::Ptr(to) = &typed.ty { &**to } else { &typed.ty };
                    let field = matches!(record, Ty::Struct(id) if self.types.structs[*id].fields.iter().any(|f| f.name == *name && has_items(&f.ty)));
                    let at: &Expr = if field { copy } else { base };
                    checked = Some(at as *const Expr as usize);
                    self.prechecked.push((at as *const Expr as usize, typed));
                    field
                }
                _ => gives_a_value(callee),
            };
            if indexes {
                let indexed = Expr { kind: ExprKind::Index { base: of, index: Box::new(index) }, span };
                let call = Expr { kind: ExprKind::Call { callee: Box::new(indexed), type_args: Vec::new(), args: args.to_vec() }, span };
                let made = self.check_expr(mod_id, &call, expected, scopes, ret_ty, type_subst);
                self.prechecked.retain(|(at, _)| Some(*at) != checked);
                return made;
            }
        }
        // Resolve explicit generic type arguments if any
        let mut concrete_targs = Vec::new();
        for ta in type_args {
            concrete_targs.push(self.resolve_type_arg(mod_id, ta, type_subst)?);
        }

        match &callee.kind {
            // Direct call: `foo(a, b)` or `foo[T](a, b)`, OR indirect call on local fn variable `f(a, b)`
            ExprKind::Ident(name) => {
                // A local holding a function, as narrowed: a `?fn` must be checked first. So is a module-level
                // `let` that a check has shown to hold one.
                if scopes.iter().any(|s| s.contains_key(name)) || self.is_narrowed(mod_id, name, scopes) {
                    let local = self.check_expr(mod_id, callee, None, scopes, ret_ty, type_subst)?;
                    let local = self.unchecked_use(mod_id, callee.span, local, scopes)?;
                    if let Ty::Fn { params, ret, variadic, .. } = local.ty.clone() {
                        self.no_type_args(mod_id, type_args)?;
                        let typed_args = self.check_fn_value_args(
                            mod_id, &params, variadic, args, scopes, ret_ty, type_subst, span,
                        )?;
                        return Ok(TypedExpr {
                            ty: *ret,
                            kind: TypedExprKind::CallIndirect { callee: Box::new(local), args: typed_args },
                            at: NOWHERE,
                        });
                    }
                    // A function may have the name of a variable here.
                    if !self.mod_envs[mod_id].all_declared_names.contains_key(name) {
                        return Err(self.not_a_function(mod_id, callee.span, &format!("`{name}`"), &local.ty));
                    }
                }
                if let Some(ty) = Ty::named(name).filter(|_| !self.mod_envs[mod_id].all_declared_names.contains_key(name)) {
                    return Err(self.a_type_not_a_function(mod_id, callee.span, &ty));
                }
                let sym = self.lookup_local_symbol(mod_id, name, callee.span)?;
                self.finish_symbol_call(mod_id, sym, concrete_targs, args, None, scopes, ret_ty, type_subst, span, expected)
            }
            // Qualified call or UFCS or Union Variant constructor: `x.foo(a, b)`
            ExprKind::Field { base, name } => {
                // 0. What the language gives a choice, through a type parameter: `T.parse(s)`
                if let Some(ty) = self.choice_param(base, scopes, type_subst) {
                    if let Ty::Union(uid) = ty
                        && let Some(r) = self.check_choice_call(mod_id, uid, name, args, scopes, ret_ty, type_subst, span)
                    {
                        return r;
                    }
                    return Err(self.not_on_a_param(mod_id, callee.span, base, name, &ty));
                }
                // 1. Module-qualified call: `io.println("hi")`
                if let ExprKind::Ident(m_alias) = &base.kind
                    && Self::lookup_var(scopes, m_alias).is_none() {
                        if let Some(&target_mod) = self.mod_envs[mod_id].imports.get(m_alias) {
                            if self.is_narrowed(mod_id, &format!("{m_alias}.{name}"), scopes) {
                                let held = self.check_expr(mod_id, callee, None, scopes, ret_ty, type_subst)?;
                                if let Ty::Fn { params, ret, variadic, .. } = held.ty.clone() {
                                    self.no_type_args(mod_id, type_args)?;
                                    let args = self.check_fn_value_args(
                                        mod_id, &params, variadic, args, scopes, ret_ty, type_subst, span,
                                    )?;
                                    return Ok(TypedExpr { ty: *ret, kind: TypedExprKind::CallIndirect { callee: Box::new(held), args }, at: NOWHERE });
                                }
                            }
                            let sym = self.lookup_up_export(mod_id, target_mod, name, callee.span)?;
                            return self.finish_symbol_call(
                                mod_id,
                                sym,
                                concrete_targs,
                                args,
                                None,
                                scopes,
                                ret_ty,
                                type_subst,
                                span, expected,
                            );
                        }
                        // 2. Associated type method (`Point.new(...)`) or Union variant constructor (`Shape.Circle(3.14)`)
                        match self.mod_envs[mod_id].symbols.get(m_alias).cloned() {
                            Some(Symbol::Type(Ty::Union(uid))) => {
                                let is_variant = self.types.unions[uid].variants.iter().any(|v| v.name == *name);
                                if is_variant {
                                    self.no_type_args(mod_id, type_args)?;
                                    return self.build_union_lit(
                                        mod_id, uid, name, args, scopes, ret_ty, type_subst, span,
                                    );
                                }
                                let scoped = format!("{m_alias}.{name}");
                                if let Some(sym) = self.mod_envs[mod_id].symbols.get(&scoped).cloned() {
                                    if let Some(lint) = self.snode_lint {
                                        lint.reference(mod_id, callee.span, &scoped);
                                    }
                                    return self.finish_symbol_call(
                                        mod_id, sym, concrete_targs, args, None, scopes, ret_ty, type_subst, span, expected,
                                    );
                                }
                                self.no_type_args(mod_id, type_args)?;
                                if let Some(r) = self.check_choice_call(mod_id, uid, name, args, scopes, ret_ty, type_subst, span) {
                                    return r;
                                }
                                self.no_type_args(mod_id, type_args)?;
                                return self.build_union_lit(
                                    mod_id, uid, name, args, scopes, ret_ty, type_subst, span,
                                );
                            }
                            Some(Symbol::Type(_)) => {
                                let scoped = format!("{m_alias}.{name}");
                                if let Some(sym) = self.mod_envs[mod_id].symbols.get(&scoped).cloned() {
                                    if let Some(lint) = self.snode_lint {
                                        lint.reference(mod_id, callee.span, &scoped);
                                    }
                                    return self.finish_symbol_call(
                                        mod_id, sym, concrete_targs, args, None, scopes, ret_ty, type_subst, span, expected,
                                    );
                                }
                            }
                            Some(Symbol::GenericType { mod_id: of, name: gname }) => {
                                let scoped = format!("{m_alias}.{name}");
                                if let Some(sym) = self.mod_envs[mod_id].symbols.get(&scoped).cloned() {
                                    if let Some(lint) = self.snode_lint {
                                        lint.reference(mod_id, callee.span, &scoped);
                                    }
                                    return self.finish_symbol_call(
                                        mod_id, sym, concrete_targs, args, None, scopes, ret_ty, type_subst, span, expected,
                                    );
                                }
                                if let Some(uid) = self.variant_of_generic(mod_id, callee.span, m_alias, (of, &gname), name, expected)? {
                                    self.no_type_args(mod_id, type_args)?;
                                    return self.build_union_lit(mod_id, uid, name, args, scopes, ret_ty, type_subst, span);
                                }
                            }
                            _ => {}
                        }
                    }
                // 2b. Module-qualified associated type method (`mod.Point.new(...)`) or union variant (`shapes.Shape.Circle(3.14)`)
                if let ExprKind::Field {
                    base: mod_base,
                    name: type_name,
                } = &base.kind
                    && let ExprKind::Ident(m_alias) = &mod_base.kind
                        && Self::lookup_var(scopes, m_alias).is_none()
                            && let Some(&target_mod) = self.mod_envs[mod_id].imports.get(m_alias) {
                                let scoped = format!("{type_name}.{name}");
                                if let Some(sym) = self.mod_envs[target_mod].up_exports.get(&scoped).cloned() {
                                    return self.finish_symbol_call(
                                        mod_id, sym, concrete_targs, args, None, scopes, ret_ty, type_subst, span, expected,
                                    );
                                }
                                match self.lookup_up_export(mod_id, target_mod, type_name, callee.span) {
                                    Ok(Symbol::Type(Ty::Union(uid))) => {
                                        self.no_type_args(mod_id, type_args)?;
                                        if let Some(r) = self.check_choice_call(mod_id, uid, name, args, scopes, ret_ty, type_subst, span) {
                                            return r;
                                        }
                                        self.no_type_args(mod_id, type_args)?;
                                        return self.build_union_lit(
                                            mod_id, uid, name, args, scopes, ret_ty, type_subst, span,
                                        );
                                    }
                                    Ok(Symbol::GenericType { mod_id: of, name: gname }) => {
                                        let written = format!("{m_alias}.{type_name}");
                                        if let Some(uid) = self.variant_of_generic(mod_id, callee.span, &written, (of, &gname), name, expected)? {
                                            self.no_type_args(mod_id, type_args)?;
                                            return self.build_union_lit(mod_id, uid, name, args, scopes, ret_ty, type_subst, span);
                                        }
                                    }
                                    _ => {}
                                }
                            }

                if let Some(told) = self.no_function_of_a_type(mod_id, base, name, scopes, span) {
                    return Err(told);
                }

                // 3. Check if `base.name` is a struct field of function type (`obj.cb(x)`), otherwise UFCS!
                let trecv = self.check_expr(mod_id, base, None, scopes, ret_ty, type_subst)?;
                // A method is called on a value: a `?*T` must be checked first.
                let trecv = self.unchecked_use(mod_id, base.span, trecv, scopes)?;
                // `e.name()` and `e.text()` on a choice: its variant's name as written, and the text
                // it was given, unless the choice has a method of its own called so.
                let choice = match &trecv.ty {
                    Ty::Union(u) => Some((*u, false)),
                    Ty::Ptr(inner) => match inner.as_ref() {
                        Ty::Union(u) => Some((*u, true)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((uid, through)) = choice
                    && matches!(name.as_str(), "name" | "text")
                    && args.is_empty()
                    && !self.has_method(mod_id, &Ty::Union(uid), name)
                {
                    // The receiver is checked already: the name is one call of the choice's own
                    // function.
                    let value = if through {
                        TypedExpr { ty: Ty::Union(uid), kind: TypedExprKind::Deref(Box::new(trecv)), at: NOWHERE }
                    } else {
                        trecv
                    };
                    return Ok(self.choice_word(uid, name == "text", value));
                }
                let field_fn = match &trecv.ty {
                    Ty::Struct(sid) => self.types.structs[*sid]
                        .fields
                        .iter()
                        .find(|f| f.name == *name)
                        .map(|f| (f.ty.clone(), f.offset, false)),
                    Ty::Ptr(inner) => match inner.as_ref() {
                        Ty::Struct(sid) => self.types.structs[*sid]
                            .fields
                            .iter()
                            .find(|f| f.name == *name)
                            .map(|f| (f.ty.clone(), f.offset, true)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((fn_ty @ Ty::Fn { .. }, offset, is_ptr_auto_deref)) = field_fn {
                    let Ty::Fn { params, ret, variadic, .. } = fn_ty.clone() else { unreachable!() };
                    self.no_type_args(mod_id, type_args)?;
                    let typed_args = self.check_fn_value_args(
                        mod_id,
                        &params,
                        variadic,
                        args,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?;
                    return Ok(TypedExpr {
                        ty: *ret,
                        kind: TypedExprKind::CallIndirect {
                            callee: Box::new(TypedExpr {
                                ty: fn_ty,
                                kind: TypedExprKind::Field {
                                    base: Box::new(trecv),
                                    offset,
                                    is_ptr_auto_deref,
                                },
                                at: NOWHERE,
                            }),
                            args: typed_args,
                        },
                        at: NOWHERE,
                    });
                }
                // 3b. Dynamic dispatch on `interface` fat pointer (`w.write(buf)`), and where it has no
                // such method a function, as for any other value.
                let iface_match = match &trecv.ty {
                    Ty::Interface(iid) => Some((*iid, false)),
                    Ty::Ptr(inner) => match inner.as_ref() {
                        Ty::Interface(iid) => Some((*iid, true)),
                        _ => None,
                    },
                    _ => None,
                };
                let own = iface_match.and_then(|(iid, through)| {
                    let (i, m) = self.types.interfaces[iid].methods.iter().enumerate().find(|(_, m)| m.name == *name)?;
                    Some((iid, through, i, m.clone()))
                });
                if let Some((iid, is_ptr_recv, method_idx, msig)) = own {
                    self.no_type_args(mod_id, type_args)?;
                    let typed_args = self.check_call_args(
                        mod_id,
                        &msig.params,
                        args,
                        None,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?;
                    return Ok(TypedExpr {
                        ty: msig.ret.clone(),
                        kind: TypedExprKind::InterfaceCall {
                            receiver: Box::new(trecv),
                            is_ptr_recv,
                            iface_id: iid,
                            method_idx,
                            args: typed_args,
                        },
                        at: NOWHERE,
                    });
                }
                let sym = match (self.resolve_ufcs_target(mod_id, &trecv.ty, name, callee.span), iface_match) {
                    (Err(_), Some((iid, _))) => {
                        let of = &self.types.interfaces[iid];
                        let hint = did_you_mean(name, of.methods.iter().map(|m| m.name.as_str()));
                        return Err(self.err(mod_id, callee.span, format!("interface '{}' has no method '{name}', and no function of that name is in scope{hint}", of.name)));
                    }
                    (found, _) => found?,
                };
                self.finish_symbol_call(
                    mod_id,
                    sym,
                    concrete_targs,
                    args,
                    Some(trecv),
                    scopes,
                    ret_ty,
                    type_subst,
                    span, expected,
                )
            }
            _ => {
                // Indirect call on arbitrary expression returning a fn pointer, e.g. `get_cb()(1, 2)`
                let tcallee = self.check_expr(mod_id, callee, None, scopes, ret_ty, type_subst)?;
                let tcallee = self.unchecked_use(mod_id, callee.span, tcallee, scopes)?;
                if let Ty::Fn { params, ret, variadic, .. } = tcallee.ty.clone() {
                    self.no_type_args(mod_id, type_args)?;
                    let typed_args = self.check_fn_value_args(
                        mod_id,
                        &params,
                        variadic,
                        args,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?;
                    Ok(TypedExpr {
                        ty: *ret,
                        kind: TypedExprKind::CallIndirect {
                            callee: Box::new(tcallee),
                            args: typed_args,
                        },
                        at: NOWHERE,
                    })
                } else if matches!(tcallee.ty, Ty::Optional(_)) {
                    Err(self.maybe_null(mod_id, callee.span, &tcallee, scopes))
                } else {
                    Err(self.not_a_function(mod_id, callee.span, "this", &tcallee.ty))
                }
            }
        }
    }

    /// What to say where the method `m` of interface `iid` is, on `concrete_ty`, the function type `is`.
    fn other_signature(&self, concrete_ty: &Ty, iid: InterfaceId, m: &InterfaceMethodSig, is: &Ty) -> String {
        let asked = strata_fn(&[&[Ty::Ptr(Box::new(concrete_ty.clone()))], &m.params[..]].concat(), &m.ret);
        format!(
            "method '{}' on type '{}' does not match interface '{}' signature: it is a `{}`, and the interface asks for a `{}`",
            m.name,
            self.types.display_ty(concrete_ty),
            self.types.interfaces[iid].name,
            self.types.display_ty(is),
            self.types.display_ty(&asked)
        )
    }

    fn resolve_interface_impl(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        concrete_ty: &Ty,
        iid: InterfaceId,
    ) -> Result<Vec<FnId>, Diagnostic> {
        let idef = self.types.interfaces[iid].clone();
        let ptr_ty = Ty::Ptr(Box::new(concrete_ty.clone()));
        let mut fn_ids = Vec::with_capacity(idef.methods.len());

        let origin_mod = self.type_origin.get(concrete_ty).copied();
        let base_type_name = self.type_base_name(concrete_ty).map(|s| s.to_string());
        for m in &idef.methods {
            if let Ty::Interface(rid) = *concrete_ty
                && let Some(i) = self.types.interfaces[rid].methods.iter().position(|own| own.name == m.name && own.params == m.params && own.ret == m.ret)
            {
                fn_ids.push(self.through_interface(rid, i));
                continue;
            }
            let scoped_name = base_type_name.as_ref().map(|t| format!("{t}.{}", m.name));
            let lookup_by_name = |key: &str| -> Option<Symbol> {
                self.beside_type(mod_id, origin_mod, key).map(|(_, s)| s).or_else(|| self.mod_envs[mod_id].symbols.get(key)).cloned()
            };
            let (sym_opt, matched_key) = if let Some(ref sk) = scoped_name {
                if let Some(s) = lookup_by_name(sk) {
                    (Some(s), sk.as_str())
                } else if let Some(id) = self.promised_method(concrete_ty, &m.name) {
                    (Some(Symbol::Fn(id)), sk.as_str())
                } else {
                    self.not_below(mod_id, origin_mod, sk, span)?;
                    (lookup_by_name(&m.name), m.name.as_str())
                }
            } else {
                (lookup_by_name(&m.name), m.name.as_str())
            };
            let Some(sym) = sym_opt.or_else(|| self.promised_method(concrete_ty, &m.name).map(Symbol::Fn)) else {
                // An interface that has one of the name, with other types.
                if let Ty::Interface(rid) = *concrete_ty
                    && let Some(own) = self.types.interfaces[rid].methods.iter().find(|own| own.name == m.name)
                {
                    let is = strata_fn(&[std::slice::from_ref(&ptr_ty), &own.params].concat(), &own.ret);
                    return Err(self.err(mod_id, span, self.other_signature(concrete_ty, iid, m, &is)));
                }
                return Err(self.err(
                    mod_id,
                    span,
                    format!(
                        "type '{}' does not implement interface '{}': missing method '{}'{}",
                        self.types.display_ty(concrete_ty),
                        idef.name,
                        m.name,
                        Self::how_to_open(concrete_ty)
                    ),
                ));
            };
            let fid = match sym {
                Symbol::Fn(fid) => fid,
                // A generic type's method (BUG 250): its type parameters are told from the
                // receiver, `*Gen[T]` against `*Gen[i64]`, and the method's other parameters and
                // result against the interface's, as a call through the receiver tells them.
                Symbol::GenericFn { mod_id: tmpl_mod, name: tmpl_name } => {
                    let tmpl = self.fn_templates[&(tmpl_mod, tmpl_name.clone())].clone();
                    let tparams: HashSet<&str> = tmpl.type_params.iter().map(|t| t.name.as_str()).collect();
                    let mut inferred: HashMap<String, Ty> = HashMap::default();
                    if tmpl.params.len() == 1 + m.params.len() {
                        self.unify_type_expr(tmpl_mod, &tmpl.params[0].ty, &ptr_ty, &tparams, &mut inferred);
                        for (p, t) in tmpl.params[1..].iter().zip(m.params.iter()) {
                            self.unify_type_expr(tmpl_mod, &p.ty, t, &tparams, &mut inferred);
                        }
                        if let Some(r) = &tmpl.ret {
                            self.unify_type_expr(tmpl_mod, r, &m.ret, &tparams, &mut inferred);
                        }
                    }
                    let Some(targs) = tmpl.type_params.iter().map(|t| inferred.get(&t.name).cloned()).collect::<Option<Vec<Ty>>>() else {
                        return Err(self.err(
                            mod_id,
                            span,
                            format!(
                                "type '{}' does not implement interface '{}': the type parameters of '{}' cannot be told from the receiver and the interface's signature",
                                self.types.display_ty(concrete_ty),
                                idef.name,
                                m.name
                            ),
                        ));
                    };
                    self.instantiate_generic_fn(tmpl_mod, &tmpl_name, targs, mod_id, span)?
                }
                _ => {
                    return Err(self.err(
                        mod_id,
                        span,
                        format!(
                            "type '{}' does not implement interface '{}': '{}' is not a function",
                            self.types.display_ty(concrete_ty),
                            idef.name,
                            m.name
                        ),
                    ));
                }
            };
            if let Some(lint) = self.snode_lint {
                lint.reference(mod_id, span, matched_key);
            }
            // The signature as declared: a checked body's own copy has its distinct types erased.
            let (f_params, f_ret) = &self.fn_sigs[fid];
            let expected_arity = 1 + m.params.len();
            if f_params.len() != expected_arity
                || f_params[0] != ptr_ty
                || *f_ret != m.ret
                || !f_params[1..]
                    .iter()
                    .zip(m.params.iter())
                    .all(|(pt, mt)| pt == mt)
            {
                return Err(self.err(
                    mod_id,
                    span,
                    self.other_signature(concrete_ty, iid, m, &strata_fn(f_params, f_ret)),
                ));
            }
            fn_ids.push(fid);
        }
        Ok(fn_ids)
    }

    fn resolve_ufcs_target(
        &self,
        mod_id: ModuleId,
        recv_ty: &Ty,
        name: &str,
        span: Span,
    ) -> Result<Symbol, Diagnostic> {
        let base_ty = match recv_ty {
            Ty::Ptr(inner) | Ty::Row(inner) => inner.as_ref(),
            other => other,
        };
        let origin_mod = self.type_origin.get(base_ty).copied();

        // 1. Prefer the type-scoped method `Type.method`, from the module that defines the type: a
        // module declares methods only on the types it names itself, so another module's type of
        // the same name (protobuf's `Writer` beside `bin.Writer`) is never the one meant.
        if let Some(ty_name) = self.type_base_name(base_ty) {
            let scoped = format!("{ty_name}.{name}");
            if let Some((from, sym)) = self.beside_type(mod_id, origin_mod, &scoped) {
                if let Some(lint) = self.snode_lint
                    && self.same_home(from, mod_id)
                {
                    lint.reference(mod_id, span, &scoped);
                }
                return Ok(sym.clone());
            }
        }

        // 2. What a bound of the function being checked promises.
        if let Some(id) = self.promised_method(base_ty, name).or_else(|| self.promised_method(recv_ty, name)) {
            return Ok(Symbol::Fn(id));
        }
        if let Some(ty_name) = self.type_base_name(base_ty) {
            self.not_below(mod_id, origin_mod, &format!("{ty_name}.{name}"), span)?;
        }

        // 3. Fall back to free-function UFCS in current module's visible symbols
        if let Some(sym) = self.mod_envs[mod_id].symbols.get(name) {
            if let Some(lint) = self.snode_lint {
                lint.reference(mod_id, span, name);
            }
            return Ok(sym.clone());
        }
        // 4. Fall back to free-function UFCS in the defining module of recv_ty (lifted `up`)
        if let Some((_, sym)) = self.beside_type(mod_id, origin_mod, name) {
            return Ok(sym.clone());
        }
        // A name for a type made of others, which is no type of its own, has no methods to find.
        let alias = |(other, sym): (&String, &Symbol)| {
            matches!(sym, Symbol::Type(t) if t == base_ty) && self.mod_envs[mod_id].symbols.contains_key(&format!("{other}.{name}"))
        };
        let named = self.mod_envs[mod_id].symbols.map.iter().filter(|s| alias((s.0, &s.1.0))).map(|s| s.0.clone()).min();
        let shown = self.types.display_ty(recv_ty);
        let of = self.types.display_ty(base_ty);
        let whole = format!("{}.{name}", of.split('[').next().unwrap_or_default());
        if self.mod_envs[mod_id].all_declared_names.contains_key(&whole) {
            self.lookup_local_symbol(mod_id, &whole, span)?;
        }
        let hint = named.map_or(String::new(), |n| {
            let of = self.types.display_ty(base_ty);
            format!("; `{n}` is only another name for `{of}`: for a type of its own, with methods, write `type {n} = distinct {of}`")
        });
        if let Some(how) = self.field_of_what_it_is_made_from(recv_ty, name) {
            return Err(self.err(mod_id, span, format!("cannot access field '{name}' on type {shown}{how}")));
        }
        if let Ty::Struct(id) = base_ty.base()
            && let Some(f) = self.types.structs[*id].fields.iter().find(|f| f.name == name)
            && matches!(&f.ty, Ty::Optional(held) if matches!(**held, Ty::Fn { .. }))
        {
            return Err(self.err(mod_id, span, format!("`{name}` of {shown} is a `{}`, which may be null; put it in a local and check it first (`if x == null {{ return }}`)", self.types.display_ty(&f.ty))));
        }
        let field = match base_ty.base() {
            Ty::Struct(id) => self.types.structs[*id].fields.iter().any(|f| f.name == name),
            Ty::Slice(_) => matches!(name, "len" | "ptr"),
            t => name == "len" && (matches!(t, Ty::Array { .. }) || *t == Ty::str_ty()),
        };
        if field {
            return Err(self.err(mod_id, span, format!("`{name}` is a field of {shown}, not a method: it is read with no brackets after it")));
        }
        // The type's own functions, by the names its module and this one know them by.
        let own = |at: ModuleId| self.mod_envs[at].symbols.keys().filter(move |k| at == mod_id || self.mod_envs[at].up_exports.contains_key(*k));
        let near = match self.type_base_name(base_ty) {
            Some(t) if hint.is_empty() => did_you_mean(name, own(mod_id).chain(origin_mod.into_iter().flat_map(own)).filter_map(|k| k.strip_prefix(t)?.strip_prefix('.'))),
            _ => String::new(),
        };
        Err(self.err(mod_id, span, format!("no method or UFCS function '{name}' found for type {shown}{hint}{near}")))
    }

    /// `bits.shl(x, n)` and the rest: `x` any integer, `n` any integer. A shift by an amount
    /// the compiler can see is negative is refused; a rotation takes any amount.
    #[allow(clippy::too_many_arguments)]
    /// The number a built-in that measures a type gives (`sizeof`, `alignof`, `offsetof`), for the
    /// type checker and the constant evaluator alike.
    #[allow(clippy::too_many_arguments)]
    fn measure_type(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        op: crate::builtins::Builtin,
        ty: &TypeExpr,
        field: Option<&str>,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<i128, Diagnostic> {
        use crate::builtins::Builtin;
        let name = crate::builtins::def_of(op).name;
        let resolved = self.resolve_type(mod_id, ty, type_subst)?;
        self.refuse_unfinished(mod_id, &resolved, ty.span)?;
        match op {
            Builtin::Sizeof => return Ok(self.types.size_of(&resolved) as i128),
            Builtin::Alignof => return Ok(self.types.align_of(&resolved) as i128),
            _ => {}
        }
        let Ty::Struct(sid) = resolved else {
            return Err(self.err(
                mod_id,
                span,
                format!("{name} requires a struct type, found {}", self.types.display_ty(&resolved)),
            ));
        };
        let sdef = &self.types.structs[sid];
        match op {
            Builtin::Offsetof => {
                let field = field.expect("offsetof names a field");
                match sdef.fields.iter().find(|f| f.name == field) {
                    Some(f) => Ok(f.offset as i128),
                    None => Err(self.err(mod_id, span, format!("struct '{}' has no field '{}'{}", sdef.name, field, near_or_all(field, "fields", sdef.fields.iter().map(|f| f.name.as_str()))))),
                }
            }
            other => unreachable!("{other:?} does not measure a type"),
        }
    }

    /// A call to a built-in every module sees, checked against its entry in
    /// `crate::builtins::TABLE`.
    #[allow(clippy::too_many_arguments)]
    fn check_builtin(
        &mut self,
        mod_id: ModuleId,
        span: Span,
        op: crate::builtins::Builtin,
        ty: Option<&TypeExpr>,
        field: Option<&str>,
        args: &[Expr],
        expected: Option<&Ty>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        use crate::builtins::{Args, Builtin, Param, Ret};
        let def = crate::builtins::def_of(op);
        let name = def.name;
        if def.module.is_none() {
            self.refuse_a_call_of_two(mod_id, span, name, scopes)?;
        }
        // A number the compiler works out obeys the rule for one written out: it must fit
        // the type it is given.
        if let Some(t) = ty {
            if op.measures_a_type() {
                let n = self.measure_type(mod_id, span, op, t, field, type_subst)?;
                return self.typed_int_literal(mod_id, span, n, expected);
            }
            let resolved = self.resolve_type(mod_id, t, type_subst)?;
            if op == Builtin::TypeInfo {
                let info = self.reflect_types(mod_id, span)?;
                return Ok(TypedExpr {
                    ty: Ty::Ptr(Box::new(Ty::Struct(info.type_info))),
                    // A distinct type is described as itself, with its base (M344).
                    kind: TypedExprKind::TypeInfo(resolved),
                    at: NOWHERE,
                });
            }
            unreachable!("{op:?} takes no type: {}", self.types.display_ty(&resolved));
        }
        let Args::Values(params) = def.args else {
            unreachable!("`{name}` is parsed with its type");
        };
        if args.len() != params.len() {
            let wanted = match params.len() {
                1 => "1 value".to_string(),
                n => format!("{n} values"),
            };
            return Err(self.err(mod_id, span, format!("`{name}` takes {wanted}, found {}", args.len())));
        }
        if op == Builtin::Embed
            && let ExprKind::Str(path) = &args[0].kind
        {
            // Read by the loader, which has refused the program where it could not.
            let text = self.mod_envs[mod_id].embeds[path].to_string();
            return Ok(text_literal(text, expected));
        }
        if matches!(op, Builtin::Panic | Builtin::Unreachable) {
            return Err(self.err(mod_id, span, format!("`{name}` stops the program and gives no value; write it as a statement of its own")));
        }
        let mut typed = Vec::with_capacity(args.len());
        for (arg, param) in args.iter().zip(params) {
            let hint = match param {
                Param::Bool => Some(Ty::Bool),
                Param::I64 => Some(Ty::I64),
                Param::F32 => Some(Ty::F32),
                Param::F64 => Some(Ty::F64),
                // The context's type, so that a literal is read as the integer wanted.
                Param::AnyInt => expected.filter(|t| t.is_int()).cloned(),
                Param::PtrI64 => Some(Ty::Ptr(Box::new(Ty::I64))),
                Param::Str => Some(Ty::str_ty()),
            };
            let t = self.check_expr(mod_id, arg, hint.as_ref(), scopes, ret_ty, type_subst)?;
            let fits = match param {
                Param::Bool => t.ty == Ty::Bool,
                Param::I64 => t.ty == Ty::I64,
                Param::F32 => t.ty == Ty::F32,
                Param::F64 => t.ty == Ty::F64,
                Param::AnyInt => t.ty.is_int(),
                Param::PtrI64 => t.ty == Ty::Ptr(Box::new(Ty::I64)),
                Param::Str => t.ty == Ty::str_ty(),
            };
            if !fits {
                return Err(self.err(
                    mod_id,
                    arg.span,
                    format!("`{name}` takes {}, found {}", param.describe(), self.types.display_ty(&t.ty)),
                ));
            }
            typed.push(t);
        }
        let ty = match def.ret {
            Ret::Void => Ty::Void,
            Ret::Bool => Ty::Bool,
            Ret::I64 => Ty::I64,
            Ret::F32 => Ty::F32,
            Ret::F64 => Ty::F64,
        };
        let kind = match op {
            Builtin::Intrinsic(i) => TypedExprKind::Intrinsic { op: i, args: typed },
            other => unreachable!("{other:?} is not called as a value"),
        };
        Ok(TypedExpr { ty, kind, at: NOWHERE })
    }

    /// `std.fmt`, where a function's last two parameters are a format and the values for it, `f: str, args: []fmt.Arg`.
    fn takes_format(&self, params: &[Ty]) -> Option<ModuleId> {
        let [.., f, args] = params else { return None };
        let Ty::Slice(elem) = args else { return None };
        if !matches!(**elem, Ty::Struct(_)) || *f != Ty::str_ty() {
            return None;
        }
        let owner = self.mod_envs.iter().position(|e| e.name == "std.fmt")?;
        matches!(self.mod_envs[owner].symbols.get("Arg"), Some(Symbol::Type(t)) if *t == **elem).then_some(owner)
    }

    /// `std.reflect`'s `Any`, where the program has it: a value seen through its description, written as what it is.
    fn any_ty(&self) -> Option<Ty> {
        match self.mod_envs.iter().find(|e| e.name == "std.reflect")?.symbols.get("Any") {
            Some(Symbol::Type(t)) => Some(t.clone()),
            _ => None,
        }
    }

    /// A call of a function that takes a format and its values, as `fmt.print("n = {}", n)`: the format, which must be
    /// written in the call, is checked against the values after it, and they are gathered as the `[]fmt.Arg` it takes,
    /// each with the function that writes it:
    ///
    /// ```text
    /// { var fmt#0 = n  var fmt#args = [fmt#.of_int(&fmt#0)]  print("n = {}", fmt#args[0..1]) }
    /// ```
    ///
    /// `fmt#` is `std.fmt` and `fmt#call` the function, under names no program can write, for the length of the check.
    /// Given the gathered values themselves, as a function hands on its own, it is a call like any other.
    #[allow(clippy::too_many_arguments)]
    fn check_format_call(
        &mut self,
        mod_id: ModuleId,
        owner: ModuleId,
        fn_id: FnId,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let (takes, fn_ret) = self.fn_sigs[fn_id].clone();
        let recv_n = usize::from(ufcs_recv.is_some());
        let lead = (takes.len() - 2).saturating_sub(recv_n);
        let mut only = None;
        if args.len() == lead + 2 {
            let typed = self.check_expr(mod_id, &args[lead + 1], None, scopes, ret_ty, type_subst)?;
            if Some(&typed.ty) == takes.last() {
                let mut done: Vec<Option<TypedExpr>> = vec![None; lead + 1];
                done.push(Some(typed));
                let args = self.check_call_args_with(mod_id, &takes, args, ufcs_recv, done, scopes, ret_ty, type_subst, span)?;
                return Ok(TypedExpr { ty: fn_ret, kind: TypedExprKind::Call { fn_id, args }, at: NOWHERE });
            }
            only = Some(typed);
        }
        let name = self.functions[fn_id].name.split_once('_').map_or("", |(_, n)| n).replace("__", ".");
        let name = if self.mod_envs[owner].symbols.get(&name).is_some_and(|s| matches!(s, Symbol::Fn(id) if *id == fn_id)) { format!("fmt.{name}") } else { name };
        let Some(format_arg) = args.get(lead) else {
            let before = match lead {
                0 => "",
                1 if name.starts_with("fmt.") => "the writer or allocator, then ",
                _ => "what comes first, then ",
            };
            return Err(self.err(mod_id, span, format!("`{name}` takes {before}a format such as \"n = {{}}\", then the values for it")));
        };
        let ExprKind::Str(format) = &format_arg.kind else {
            return Err(self.err(
                mod_id,
                format_arg.span,
                format!("the format of `{name}` is checked when compiling, so it is written in the call as a string, such as \"n = {{}}\""),
            ));
        };
        let places = crate::builtins::format_places(format).map_err(|m| self.err(mod_id, format_arg.span, m))?;
        let values = &args[lead + 1..];
        if values.len() != places.len() {
            let places_n = match places.len() {
                1 => "1 place for a value".to_string(),
                n => format!("{n} places for values"),
            };
            let values_n = match values.len() {
                1 => "1 value follows it".to_string(),
                n => format!("{n} values follow it"),
            };
            return Err(self.err(mod_id, format_arg.span, format!("this format has {places_n}, but {values_n}")));
        }
        // What comes before the format is worked out before the values, as it is written.
        let first: Vec<usize> = (0..lead).filter(|&i| !values.is_empty() && !has_no_effect(&args[i])).collect();
        // Which of `std.fmt`'s functions takes each value.
        let any = self.any_ty();
        let mut writers: Vec<(&str, &str)> = Vec::new();
        let mut checked_values = Vec::with_capacity(recv_n + first.len() + values.len());
        if let Some(recv) = ufcs_recv {
            // The value a method is called on goes by its address where that is what the function takes.
            let given = if takes[0] == Ty::Ptr(Box::new(recv.ty.clone())) {
                TypedExpr { ty: takes[0].clone(), kind: TypedExprKind::AddrOf(Box::new(recv)), at: NOWHERE }
            } else {
                recv
            };
            checked_values.push(given);
        }
        for &i in &first {
            checked_values.push(self.check_expr(mod_id, &args[i], takes.get(recv_n + i), scopes, ret_ty, type_subst)?);
        }
        for (k, (place, value)) in places.iter().zip(values).enumerate() {
            let typed = match only.take() {
                Some(typed) => typed,
                None => self.check_expr(mod_id, value, None, scopes, ret_ty, type_subst)?,
            };
            let ty = typed.ty.base().clone();
            if ty == Ty::Void {
                return Err(self.err(mod_id, value.span, format!("value {} gives nothing to write: it is `void`, what a function that returns nothing gives", k + 1)));
            }
            let shown = self.types.display_ty(&typed.ty);
            let number = ty.is_int() || ty.is_float();
            if place.radix.is_some() && !ty.is_int() {
                return Err(self.err(mod_id, value.span, format!("`{}` writes an integer in another base, but value {} is a `{shown}`", place.text, k + 1)));
            }
            if place.precision && !ty.is_float() {
                return Err(self.err(mod_id, value.span, format!("`{}` gives a float's decimals, but value {} is a `{shown}`", place.text, k + 1)));
            }
            if place.power && !ty.is_float() {
                return Err(self.err(mod_id, value.span, format!("`{}` writes a float with a power of ten, but value {} is a `{shown}`", place.text, k + 1)));
            }
            if place.plus && !number {
                return Err(self.err(mod_id, value.span, format!("`{}` writes a number with its sign, but value {} is a `{shown}`", place.text, k + 1)));
            }
            if place.zeros && !number {
                return Err(self.err(mod_id, value.span, format!("`{}` pads a number with zeros, but value {} is a `{shown}`", place.text, k + 1)));
            }
            // By what a value is; one of a type of its own is written through its description.
            let plain = typed.ty == ty;
            let (takes, whole) = match () {
                _ if shown == "str" => ("of_text", None),
                _ if any.as_ref() == Some(&ty) => ("of_held", None),
                _ if !plain => ("of_any", None),
                _ if ty == Ty::Bool => ("of_bool", None),
                _ if ty.is_int() => {
                    let signed = ty.is_signed();
                    let to = if signed { Ty::I64 } else { Ty::U64 };
                    (match (place.radix.is_some(), signed) {
                        (false, true) => "of_int",
                        (false, false) => "of_uint",
                        (true, true) => "of_int_in",
                        (true, false) => "of_uint_in",
                    }, Some(to))
                }
                _ if ty == Ty::F32 && place.power && !place.precision => ("of_power_f32", None),
                _ if ty.is_float() && place.power => ("of_power", Some(Ty::F64)),
                _ if ty.is_float() && place.precision => ("of_fixed", Some(Ty::F64)),
                _ if ty == Ty::F64 => ("of_f64", None),
                _ if ty == Ty::F32 => ("of_f32", None),
                _ => ("of_any", None),
            };
            let typed = match whole {
                Some(to) if to != ty => TypedExpr { ty: to.clone(), at: typed.at, kind: TypedExprKind::Cast { expr: Box::new(typed), target_ty: to } },
                _ => typed,
            };
            writers.push((takes, if place.wide || place.plus { "in_wide" } else if place.text == "{}" { "" } else { "in_told" }));
            checked_values.push(typed);
        }
        // The rewritten call, checked as code: `fmt#` names `std.fmt` while it is.
        const ALIAS: &str = "fmt#";
        const CALL: &str = "fmt#call";
        let sp = span;
        let ex = |kind: ExprKind| Expr { kind, span: sp };
        let st = |kind: StmtKind| Stmt { kind, span: sp };
        let id = span.start();
        let mut stmts = Vec::new();
        let mut anys = Vec::new();
        let mut call_args: Vec<Expr> = args[..lead].to_vec();
        if recv_n == 1 {
            let tmp = format!("fmt#{id}#on");
            // What it holds is checked already.
            stmts.push(st(StmtKind::Let { mutable: false, name: tmp.clone(), ty: None, init: ex(ExprKind::Null) }));
            call_args.insert(0, ex(ExprKind::Ident(tmp)));
        }
        for &i in &first {
            let tmp = format!("fmt#{id}#to{i}");
            stmts.push(st(StmtKind::Let { mutable: false, name: tmp.clone(), ty: None, init: args[i].clone() }));
            call_args[recv_n + i] = ex(ExprKind::Ident(tmp));
        }
        for (k, value) in values.iter().enumerate() {
            let tmp = format!("fmt#{id}#{k}");
            stmts.push(st(StmtKind::Let { mutable: true, name: tmp.clone(), ty: None, init: value.clone() }));
            let (takes, told) = writers[k];
            let of = |name: &str, args: Vec<Expr>| ex(ExprKind::Call {
                callee: Box::new(ex(ExprKind::Field { base: Box::new(ex(ExprKind::Ident(ALIAS.to_string()))), name: name.to_string() })),
                type_args: Vec::new(),
                args,
            });
            let value = of(takes, vec![ex(ExprKind::AddrOf(Box::new(ex(ExprKind::Ident(tmp)))))]);
            anys.push(if told.is_empty() { value } else { of(told, vec![value]) });
        }
        let gathered = if values.is_empty() {
            ex(ExprKind::Call {
                callee: Box::new(ex(ExprKind::Field { base: Box::new(ex(ExprKind::Ident(ALIAS.to_string()))), name: "nothing".to_string() })),
                type_args: Vec::new(),
                args: Vec::new(),
            })
        } else {
            let list = format!("fmt#{id}#args");
            stmts.push(st(StmtKind::Let { mutable: true, name: list.clone(), ty: None, init: ex(ExprKind::ArrayLit(anys)) }));
            ex(ExprKind::SliceExpr {
                base: Box::new(ex(ExprKind::Ident(list))),
                start: Some(Box::new(ex(ExprKind::Int(0)))),
                end: Some(Box::new(ex(ExprKind::Int(values.len() as i64)))),
            })
        };
        call_args.push(format_arg.clone());
        call_args.push(gathered);
        let call = ex(ExprKind::Call {
            callee: Box::new(ex(ExprKind::Ident(CALL.to_string()))),
            type_args: Vec::new(),
            args: call_args,
        });
        let block = ex(ExprKind::Block { stmts, value: Box::new(call) });
        // Each value is checked already: its copy in the block's `let` takes what that gave.
        let mut held = Vec::new();
        if let ExprKind::Block { stmts, .. } = &block.kind {
            for (stmt, typed) in stmts.iter().zip(checked_values) {
                if let StmtKind::Let { init, .. } = &stmt.kind {
                    let at = init as *const Expr as usize;
                    held.push(at);
                    self.prechecked.push((at, typed));
                }
            }
        }
        let previous = self.mod_envs[mod_id].imports.insert(ALIAS.to_string(), owner);
        let outer = self.mod_envs[mod_id].symbols.lend(CALL, Some((Symbol::Fn(fn_id), 0)));
        let checked = self.check_expr(mod_id, &block, None, scopes, ret_ty, type_subst);
        self.mod_envs[mod_id].symbols.lend(CALL, outer);
        self.prechecked.retain(|(at, _)| !held.contains(at));
        match previous {
            Some(p) => {
                self.mod_envs[mod_id].imports.insert(ALIAS.to_string(), p);
            }
            None => {
                self.mod_envs[mod_id].imports.remove(ALIAS);
            }
        }
        checked
    }

    #[allow(clippy::too_many_arguments)]
    /// A call of a `std.atomic` function, checked against its signature (`std/atomic.str`)
    /// and made one `Instr::Intrinsic`.
    fn check_atomic_call(
        &mut self,
        mod_id: ModuleId,
        owner: ModuleId,
        op: crate::builtins::AtomicFn,
        name: &str,
        value_ty: Option<&Ty>,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        use crate::builtins::{AtomicFn, Intrinsic, MemOrder};
        let Some(Symbol::Type(order_ty)) = self.mod_envs[owner].symbols.get("Order").cloned() else {
            return Err(self.err(mod_id, span, "std.atomic has no `Order`"));
        };
        // How many values come between the address and the order.
        let values = match op {
            AtomicFn::Load => 0,
            AtomicFn::Store | AtomicFn::Exchange | AtomicFn::Fetch(_) => 1,
            AtomicFn::CompareExchange => 2,
            AtomicFn::Fence => {
                let [o] = args else {
                    return Err(self.err(mod_id, span, "`atomic.fence` takes an order"));
                };
                let order = self.atomic_order(mod_id, o, &order_ty, scopes, ret_ty, type_subst)?;
                if order == 0 {
                    return Err(self.err(mod_id, o.span, "a fence takes `Acquire`, `Release`, `AcqRel` or `SeqCst`"));
                }
                let kind = TypedExprKind::Intrinsic { op: Intrinsic::Fence { order: MemOrder::from_index(order) }, args: Vec::new() };
                return Ok(TypedExpr { ty: Ty::Void, kind, at: NOWHERE });
            }
            AtomicFn::SpinHint => {
                if !args.is_empty() {
                    return Err(self.err(mod_id, span, "`atomic.spin_hint` takes no arguments"));
                }
                return Ok(TypedExpr { ty: Ty::Void, kind: TypedExprKind::Intrinsic { op: Intrinsic::SpinHint, args: Vec::new() }, at: NOWHERE });
            }
        };
        let given = args.len() + ufcs_recv.is_some() as usize;
        if given != values + 2 {
            return Err(self.err(mod_id, span, format!("`atomic.{name}` takes {} arguments, found {given}", values + 2)));
        }
        let mut rest = args.iter();
        let ptr = match ufcs_recv {
            Some(r) => r,
            None => {
                let p = rest.next().expect("an address");
                self.check_expr(mod_id, p, None, scopes, ret_ty, type_subst)?
            }
        };
        let Ty::Ptr(elem) = &ptr.ty else {
            return Err(self.err(mod_id, span, format!("`atomic.{name}` takes a pointer first, found {}", self.types.display_ty(&ptr.ty))));
        };
        let elem = (**elem).clone();
        if let Some(ty) = value_ty.filter(|t| **t != elem) {
            return Err(self.err(mod_id, span, format!("`atomic.{name}` is asked for a {}, and given a pointer to a {}", self.types.display_ty(ty), self.types.display_ty(&elem))));
        }
        let integer = elem.is_int() && matches!(self.types.size_of(&elem), 1 | 2 | 4 | 8);
        // A `?*T` or `?fn` is a bare pointer, so it is held like one (lock-free links).
        let pointer = elem.is_ptr() || elem.is_optional_pointer();
        if !(integer || pointer || elem == Ty::Bool) || (matches!(op, AtomicFn::Fetch(_)) && !integer) {
            let what = if matches!(op, AtomicFn::Fetch(_)) { "an integer" } else { "an integer, a pointer or a bool" };
            return Err(self.err(
                mod_id,
                span,
                format!("`atomic.{name}` works on {what}, found {}", self.types.display_ty(&elem)),
            ));
        }
        let mut typed = vec![ptr];
        for _ in 0..values {
            let v = rest.next().expect("a value");
            let tv = self.check_expr(mod_id, v, Some(&elem), scopes, ret_ty, type_subst)?;
            if tv.ty != elem {
                return Err(self.err(
                    mod_id,
                    v.span,
                    format!("`atomic.{name}` takes a {} here, found {}", self.types.display_ty(&elem), self.types.display_ty(&tv.ty)),
                ));
            }
            typed.push(tv);
        }
        let o = rest.next().expect("an order");
        let order = self.atomic_order(mod_id, o, &order_ty, scopes, ret_ty, type_subst)?;
        // Relaxed, Acquire, Release, AcqRel, SeqCst.
        let refused = match op {
            AtomicFn::Load => matches!(order, 2 | 3),
            AtomicFn::Store => matches!(order, 1 | 3),
            _ => false,
        };
        if refused {
            let which = ["Relaxed", "Acquire", "Release", "AcqRel", "SeqCst"][order as usize];
            return Err(self.err(mod_id, o.span, format!("`atomic.{name}` cannot be `{which}`")));
        }
        let bytes = self.types.size_of(&elem) as u8;
        let signed = elem.is_signed();
        let mem_order = MemOrder::from_index(order);
        let (intrinsic, ty) = match op {
            AtomicFn::Load => (Intrinsic::AtomicLoad { bytes, signed, order: mem_order }, elem),
            AtomicFn::Store => (Intrinsic::AtomicStore { bytes, order: mem_order }, Ty::Void),
            AtomicFn::Exchange => (Intrinsic::AtomicXchg { bytes, signed, order: mem_order }, elem),
            AtomicFn::CompareExchange => (Intrinsic::AtomicCas { bytes, signed, order: mem_order }, elem),
            AtomicFn::Fetch(rmw) => (Intrinsic::AtomicFetch { op: rmw, bytes, signed, order: mem_order }, elem),
            AtomicFn::Fence | AtomicFn::SpinHint => unreachable!("handled above"),
        };
        Ok(TypedExpr { ty, kind: TypedExprKind::Intrinsic { op: intrinsic, args: typed }, at: NOWHERE })
    }

    /// A call to a function of std.cpu: one instruction each (see `std/cpu.str`).
    #[allow(clippy::too_many_arguments)]
    fn check_cpu_call(
        &mut self,
        mod_id: ModuleId,
        owner: ModuleId,
        op: crate::builtins::CpuFn,
        name: &str,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        use crate::builtins::{CpuFn, Intrinsic};
        let mut given: Vec<TypedExpr> = ufcs_recv.into_iter().collect();
        let wanted = match op {
            CpuFn::Cpuid => 3,
            CpuFn::Prefetch => 1,
            CpuFn::Xcr0 | CpuFn::Cycles => 0,
        };
        if given.len() + args.len() != wanted {
            return Err(self.err(
                mod_id,
                span,
                format!("`cpu.{name}` takes {wanted} argument{}, found {}", if wanted == 1 { "" } else { "s" }, given.len() + args.len()),
            ));
        }
        let expected: Vec<Option<Ty>> = match op {
            CpuFn::Cpuid => {
                let Some(Symbol::Type(regs)) = self.mod_envs[owner].symbols.get("Registers").cloned() else {
                    return Err(self.err(mod_id, span, "std.cpu has no `Registers`"));
                };
                vec![Some(Ty::U32), Some(Ty::U32), Some(Ty::Ptr(Box::new(regs)))]
            }
            _ => vec![None],
        };
        for a in args {
            let want = expected.get(given.len()).cloned().flatten();
            let t = self.check_expr(mod_id, a, want.as_ref(), scopes, ret_ty, type_subst)?;
            if let Some(w) = &want
                && t.ty != *w
            {
                return Err(self.err(
                    mod_id,
                    a.span,
                    format!("`cpu.{name}` takes a {} here, found {}", self.types.display_ty(w), self.types.display_ty(&t.ty)),
                ));
            }
            given.push(t);
        }
        let (intrinsic, ty) = match op {
            CpuFn::Cpuid => (Intrinsic::Cpuid, Ty::Void),
            CpuFn::Xcr0 => (Intrinsic::Xcr0, Ty::U64),
            CpuFn::Cycles => (Intrinsic::Cycles, Ty::U64),
            CpuFn::Prefetch => {
                if !given[0].ty.is_ptr() {
                    return Err(self.err(
                        mod_id,
                        span,
                        format!("`cpu.prefetch` takes a pointer, found {}", self.types.display_ty(&given[0].ty)),
                    ));
                }
                (Intrinsic::Prefetch, Ty::Void)
            }
        };
        Ok(TypedExpr { ty, kind: TypedExprKind::Intrinsic { op: intrinsic, args: given }, at: NOWHERE })
    }

    /// The order an atomic operation names: its variant's number, which must be known when
    /// compiling.
    fn atomic_order(
        &mut self,
        mod_id: ModuleId,
        o: &Expr,
        order_ty: &Ty,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<i64, Diagnostic> {
        let t = self.check_expr(mod_id, o, Some(order_ty), scopes, ret_ty, type_subst)?;
        if t.ty != *order_ty {
            return Err(self.err(mod_id, o.span, format!("expected an `atomic.Order`, found {}", self.types.display_ty(&t.ty))));
        }
        match self.constant_value(mod_id, &t, o.span, "the order of an atomic operation")? {
            crate::comptime::Value::Bytes(b) => Ok(b[0] as i64),
            _ => Err(self.err(mod_id, o.span, "the order of an atomic operation must be known when compiling")),
        }
    }

    fn check_bits_call(
        &mut self,
        mod_id: ModuleId,
        op: BitsOp,
        name: &str,
        value_ty: Option<&Ty>,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let wanted = if ufcs_recv.is_some() { 1 } else { 2 };
        if args.len() != wanted {
            return Err(self.err(mod_id, span, format!("`bits.{name}` takes a value and an amount")));
        }
        let x = match ufcs_recv {
            Some(recv) => recv,
            None => self.check_expr(mod_id, &args[0], value_ty, scopes, ret_ty, type_subst)?,
        };
        if let Some(ty) = value_ty.filter(|t| **t != x.ty) {
            return Err(self.err(mod_id, span, format!("`bits.{name}` is asked for a {}, and given a {}", self.types.display_ty(ty), self.types.display_ty(&x.ty))));
        }
        let n_expr = &args[wanted - 1];
        // The amount keeps its own type; a bare literal is an i64.
        let literal = matches!(n_expr.kind, ExprKind::Int(_) | ExprKind::UInt(_));
        let n = self.check_expr(mod_id, n_expr, literal.then_some(&Ty::I64), scopes, ret_ty, type_subst)?;
        if !x.ty.is_int() {
            return Err(self.err(
                mod_id,
                span,
                format!("`bits.{name}` works on integers, found {}", self.types.display_ty(&x.ty)),
            ));
        }
        if !n.ty.is_int() {
            return Err(self.err(
                mod_id,
                n_expr.span,
                format!("the amount of `bits.{name}` must be an integer, found {}", self.types.display_ty(&n.ty)),
            ));
        }
        if matches!(op, BitsOp::Shl | BitsOp::Shr)
            && let Some(k) = self.const_int_in_type(&n)
            && k < 0
        {
            return Err(self.err(
                mod_id,
                n_expr.span,
                format!("shift amount {k} is negative; `bits.{name}` takes an amount from 0 up"),
            ));
        }
        Ok(TypedExpr {
            ty: x.ty.clone(),
            kind: TypedExprKind::Bits { op, x: Box::new(x), n: Box::new(n) },
            at: NOWHERE,
        })
    }

    fn finish_symbol_call(
        &mut self,
        mod_id: ModuleId,
        sym: Symbol,
        concrete_targs: Vec<Ty>,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
        expected: Option<&Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        // `math.mul` of a matrix and a vector is `mul_vector`: one name for the two products.
        let sym = match &sym {
            Symbol::GenericFn { mod_id: m, name } if name == "mul" && args.len() == 2 && self.of_std_math(&sym) => {
                let second = self.check_expr(mod_id, &args[1], None, scopes, ret_ty, type_subst)?;
                let vector = matches!(second.ty.base(), Ty::Array { elem, .. } if elem.base().is_numeric());
                self.prechecked.push((&args[1] as *const Expr as usize, second));
                if vector { Symbol::GenericFn { mod_id: *m, name: "mul_vector".to_string() } } else { sym }
            }
            _ => sym,
        };
        if self.of_std_math(&sym) || matches!(&sym, Symbol::GenericFn { name, .. } if name == "mul_vector") {
            let each = self.call_on_each(mod_id, &sym, &concrete_targs, args, ufcs_recv.as_ref(), scopes, ret_ty, type_subst, span);
            let result = match each {
                Ok(None) => self.finish_call(mod_id, sym, concrete_targs, args, ufcs_recv, scopes, ret_ty, type_subst, span, expected),
                Ok(Some(call)) => Ok(call),
                Err(e) => Err(e),
            };
            self.prechecked.retain(|(at, _)| !args.iter().any(|a| a as *const Expr as usize == *at));
            return result;
        }
        self.finish_call(mod_id, sym, concrete_targs, args, ufcs_recv, scopes, ret_ty, type_subst, span, expected)
    }

    /// Whether `sym` is a function `std.math` offers.
    fn of_std_math(&self, sym: &Symbol) -> bool {
        let is_math = |m: ModuleId| self.mod_envs.get(m).is_some_and(|env| env.name == "std.math" || env.name == "std.cmp");
        match sym {
            Symbol::GenericFn { mod_id, name } => is_math(*mod_id) && self.mod_envs[*mod_id].up_exports.contains_key(name),
            // A plain function's name is `m<module>_<name>`.
            Symbol::Fn(id) => self.functions[*id].name.strip_prefix('m').and_then(|rest| rest.split_once('_')).is_some_and(|(digits, name)| {
                digits.parse::<ModuleId>().is_ok_and(|m| is_math(m) && self.mod_envs[m].up_exports.contains_key(name))
            }),
            _ => false,
        }
    }

    /// A call of a function of `std.math` with an array of numbers where it takes a number: the function
    /// of each element, a number standing for an array of it. It is for one whose arguments are all of
    /// one number type and whose result is that type or a `bool`. `None` where no argument is an array,
    /// or the function is not one of those: it is then a call like any other.
    #[allow(clippy::too_many_arguments)]
    fn call_on_each(
        &mut self,
        mod_id: ModuleId,
        sym: &Symbol,
        targs: &[Ty],
        args: &[Expr],
        recv: Option<&TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let is_array = |t: &TypedExpr| matches!(t.ty.base(), Ty::Array { .. });
        // Each argument as it is by itself: not one that takes its type from the others.
        let mut typed: Vec<Option<TypedExpr>> = recv.map(|r| Some(r.clone())).into_iter().collect();
        let first = typed.len();
        for arg in args {
            let free = self.takes_its_type(mod_id, arg, scopes) || matches!(arg.kind, ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. });
            typed.push(if free { None } else { self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, arg, None, scopes, ret_ty, type_subst)).ok() });
        }
        let written = args.iter().position(|a| matches!(a.kind, ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. }));
        let plain = match sym {
            Symbol::Fn(id) => Some(*id),
            _ => None,
        };
        if typed.iter().flatten().all(|t| !is_array(t)) && written.is_none() {
            self.hand_on(args, typed.split_off(first));
            return Ok(None);
        }
        // The array the others are held to: one that has a type, or else the first that is written out.
        // An array of `bool`, for a parameter that is one (`math.select`'s condition), is held to it.
        let of_bools = |t: &TypedExpr| matches!(t.ty.base(), Ty::Array { elem, .. } if **elem == Ty::Bool);
        // (With every number written out, `math.select(c, [1.0; 4], [2.0; 4])`, it is the first of those.)
        let numbers_written = written.is_some() && !typed.iter().flatten().any(|t| t.ty.base().is_numeric());
        let whole = match typed.iter().flatten().find(|t| is_array(t) && !of_bools(t)).or(typed.iter().flatten().find(|t| is_array(t) && !numbers_written)) {
            Some(t) => t.ty.clone(),
            None => {
                let mut found = None;
                for i in (0..args.len()).filter(|&i| matches!(args[i].kind, ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. })) {
                    let hint = plain.and_then(|id| self.fn_sigs[id].0.get(first + i).cloned()).map(|t| Ty::Array { elem: Box::new(t), len: 1 });
                    let t = self.check_expr(mod_id, &args[i], hint.as_ref(), scopes, ret_ty, type_subst)?;
                    // A condition written out only where nothing else is.
                    let done = !of_bools(&t);
                    if done || found.is_none() {
                        found = Some(t.ty.clone());
                    }
                    if done {
                        typed[first + i] = Some(t);
                        break;
                    }
                }
                found.expect("there is an array")
            }
        };
        // Only conditions are arrays (`math.select(c, 1.0, x)`): the numbers are spread over as many.
        let whole = match whole.base() {
            Ty::Array { elem, len } if **elem == Ty::Bool => {
                let mut number = typed.iter().flatten().map(|t| t.ty.clone()).find(|t| t.base().is_numeric());
                // Or numbers written out, of the type the first has by itself.
                for arg in args.iter().filter(|_| typed.iter().any(Option::is_none)) {
                    if number.is_none() {
                        let read = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, arg, None, scopes, ret_ty, type_subst));
                        number = read.ok().map(|t| t.ty).filter(|t| t.base().is_numeric());
                    }
                }
                number.map_or(whole.clone(), |t| Ty::Array { elem: Box::new(t), len: *len })
            }
            _ => whole,
        };
        let elem = element_of(&whole).clone();
        // Where the first array is among the arguments, for a refusal to point at.
        let at_array = typed.iter().position(|t| t.as_ref().is_some_and(is_array)).or(written.map(|w| w + first)).unwrap_or(first);
        let span_of = |i: usize| if i < first { span } else { args[i - first].span };
        // A generic function of `std.math` whose parameters are all numbers (no array among them, as
        // `dot`'s or `mul`'s are): given an array it cannot take, it is refused at the call.
        let generic = match sym {
            Symbol::GenericFn { mod_id: m, name } => self.fn_templates[&(*m, name.clone())].params.iter().all(|p| matches!(p.ty.kind, TypeExprKind::Named { .. })),
            _ => false,
        };
        if !elem.base().is_numeric() {
            if generic {
                // One of `std.math`'s functions of a number, given an array of arrays: refused here,
                // and not inside the function, which would be given it whole.
                let found = self.types.display_ty(&whole);
                return Err(self.err(mod_id, span_of(at_array), format!("argument {} type mismatch: expected a number or an array of numbers, found {found}", at_array + 1)));
            }
            self.hand_on(args, typed.split_off(first));
            return Ok(None);
        }
        let fn_id = match sym {
            Symbol::Fn(id) => *id,
            Symbol::GenericFn { mod_id: m, name } => {
                let params = self.fn_templates[&(*m, name.clone())].type_params.len();
                if params != 1 {
                    self.hand_on(args, typed.split_off(first));
                    return Ok(None);
                }
                let of = targs.first().cloned().unwrap_or_else(|| elem.clone());
                self.instantiate_generic_fn(*m, name, vec![of], mod_id, span)?
            }
            _ => return Ok(None),
        };
        let (params, ret) = self.fn_sigs[fn_id].clone();
        // Its parameters are of one number type, or `bool`; its result that number or a `bool`.
        let number = params.iter().find(|p| p.is_numeric()).cloned();
        let alike = number.as_ref().is_some_and(|p| params.iter().all(|q| q == p || *q == Ty::Bool) && (ret == *p || ret == Ty::Bool));
        if !alike || params.len() != typed.len() {
            if generic {
                // A function that takes an array no element at a time (`ldexp`, `frexp`): the number
                // its instance for the element takes is what is wanted where the array is.
                if let Some(wanted) = params.get(at_array) {
                    let (wanted, found) = (self.types.display_ty(wanted), self.types.display_ty(&whole));
                    return Err(self.err(mod_id, span_of(at_array), format!("argument {} type mismatch: expected {wanted}, found {found}", at_array + 1)));
                }
            }
            self.hand_on(args, typed.split_off(first));
            return Ok(None);
        }
        let number = &number.expect("a number among them");
        let len = if let Ty::Array { len, .. } = whole.base() { *len } else { 0 };
        let bools = Ty::Array { elem: Box::new(Ty::Bool), len };
        let mut given = Vec::with_capacity(typed.len());
        for (i, t) in typed.into_iter().enumerate() {
            let flag = params[i] == Ty::Bool;
            let t = match t {
                // A number read by itself, an `if` that gives one say, is read again as the number wanted.
                Some(t) if !flag && i >= first && t.ty.is_numeric() && t.ty != *number => {
                    let again = self.try_reading(scopes, |sema, scopes| sema.check_expr(mod_id, &args[i - first], Some(number), scopes, ret_ty, type_subst));
                    again.unwrap_or(t)
                }
                Some(t) => t,
                None => {
                    let arg = &args[i - first];
                    let hint = if flag { &bools } else if self.takes_its_type(mod_id, arg, scopes) { number } else { &whole };
                    self.check_expr(mod_id, arg, Some(hint), scopes, ret_ty, type_subst)?
                }
            };
            if flag {
                // A condition: one `bool` for every element, or one for each.
                if t.ty != Ty::Bool && t.ty != bools {
                    let at = if i < first { span } else { args[i - first].span };
                    let (array, found) = (self.types.display_ty(&bools), self.types.display_ty(&t.ty));
                    return Err(self.err(mod_id, at, format!("argument {} type mismatch: expected bool or {array}, found {found}", i + 1)));
                }
                given.push(t);
                continue;
            }
            if t.ty != *number && (t.ty != whole || elem != *number) {
                let at = if i < first { span } else { args[i - first].span };
                let array = Ty::Array { elem: Box::new(number.clone()), len: if let Ty::Array { len, .. } = whole.base() { *len } else { 0 } };
                let (wanted, array, found) = (self.types.display_ty(number), self.types.display_ty(&array), self.types.display_ty(&t.ty));
                return Err(self.err(mod_id, at, format!("argument {} type mismatch: expected {wanted} or {array}, found {found}", i + 1)));
            }
            given.push(t);
        }
        let ty = match whole.base() {
            Ty::Array { len, .. } if ret == Ty::Bool => Ty::Array { elem: Box::new(Ty::Bool), len: *len },
            _ => whole,
        };
        Ok(Some(TypedExpr { ty, kind: TypedExprKind::Call { fn_id, args: given }, at: NOWHERE }))
    }

    /// The readings in `typed`, one for each of `args`, for the check of the call that follows: what was checked
    /// is not checked again.
    fn hand_on(&mut self, args: &[Expr], typed: Vec<Option<TypedExpr>>) {
        for (arg, typed) in args.iter().zip(typed) {
            if let Some(typed) = typed {
                self.prechecked.push((arg as *const Expr as usize, typed));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_call(
        &mut self,
        mod_id: ModuleId,
        sym: Symbol,
        concrete_targs: Vec<Ty>,
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
        expected: Option<&Ty>,
    ) -> Result<TypedExpr, Diagnostic> {
        if !concrete_targs.is_empty() && !matches!(sym, Symbol::GenericFn { .. }) {
            return Err(self.err(mod_id, span, "type arguments are for a generic function called by its name, and this is not one"));
        }
        // A function a `std` module declares and the compiler provides, such as std.bits's
        // shifts and rotations: a rotation becomes one instruction, which no function body
        // could promise.
        // Few modules have any: the module is asked first, before a name is copied.
        let has = |owner: ModuleId| owner < self.mod_envs.len() && crate::builtins::provides_for(&self.mod_envs[owner].name);
        let provided = match &sym {
            Symbol::GenericFn { mod_id: owner, name } if has(*owner) => Some((*owner, name.clone())),
            // A plain function's name is `m<module>_<name>`.
            Symbol::Fn(fn_id) => self.functions[*fn_id].name.strip_prefix('m').and_then(|rest| {
                let (digits, n) = rest.split_once('_')?;
                let owner = digits.parse::<ModuleId>().ok()?;
                has(owner).then(|| (owner, n.to_string()))
            }),
            _ => None,
        }
        .and_then(|(owner, name)| crate::builtins::in_module(&self.mod_envs[owner].name, &name).map(|d| (owner, name, d)));
        if let Some((owner, name, def)) = provided {
            match def.op {
                crate::builtins::Builtin::Bits(op) => {
                    return self.check_bits_call(
                        mod_id, op, &name, concrete_targs.first(), args, ufcs_recv, scopes, ret_ty, type_subst, span,
                    );
                }
                crate::builtins::Builtin::Atomic(op) => {
                    return self.check_atomic_call(mod_id, owner, op, &name, concrete_targs.first(), args, ufcs_recv, scopes, ret_ty, type_subst, span);
                }
                crate::builtins::Builtin::Rounds => return self.check_rounds_call(mod_id, span),
                crate::builtins::Builtin::Keep => {
                    let mut given: Vec<TypedExpr> = ufcs_recv.into_iter().collect();
                    for a in args {
                        given.push(self.check_expr(mod_id, a, None, scopes, ret_ty, type_subst)?);
                    }
                    if given.len() != 1 || !given[0].ty.is_ptr() {
                        return Err(self.err(mod_id, span, "`testing.keep` takes the address of a value: `testing.keep(&x)`"));
                    }
                    let kind = TypedExprKind::Intrinsic { op: crate::builtins::Intrinsic::Keep, args: given };
                    return Ok(TypedExpr { ty: Ty::Void, kind, at: NOWHERE });
                }
                crate::builtins::Builtin::Cpu(op) => {
                    return self.check_cpu_call(mod_id, owner, op, &name, args, ufcs_recv, scopes, ret_ty, type_subst, span);
                }
                other => unreachable!("{other:?} is not a std function"),
            }
        }
        match sym {
            Symbol::Fn(fn_id) => {
                self.note_open_call(fn_id, mod_id, span);
                let (param_tys, fn_ret) = self.fn_sigs[fn_id].clone();
                if let Some(owner) = self.takes_format(&param_tys) {
                    return self.check_format_call(mod_id, owner, fn_id, args, ufcs_recv, scopes, ret_ty, type_subst, span);
                }
                let typed_args = self.check_call_args(
                    mod_id,
                    &param_tys,
                    args,
                    ufcs_recv,
                    scopes,
                    ret_ty,
                    type_subst,
                    span,
                )?;
                Ok(TypedExpr {
                    ty: fn_ret,
                    kind: TypedExprKind::Call {
                        fn_id,
                        args: typed_args,
                    },
                    at: NOWHERE,
                })
            }
            Symbol::Extern(ext_id) if self.externs[ext_id].data => Err(self.err(
                mod_id,
                span,
                format!(
                    "'{}' is data imported from \"{}\", not a function; to call a function pointer it holds, copy it to a local first",
                    self.externs[ext_id].name, self.externs[ext_id].dll
                ),
            )),
            Symbol::Extern(ext_id) => {
                let ext = self.externs[ext_id].clone();
                let typed_args = if ext.variadic {
                    let fixed_n = ext.params.len();
                    let recv_n = if ufcs_recv.is_some() { 1 } else { 0 };
                    // A method call passes its receiver as the first declared parameter.
                    if recv_n > fixed_n {
                        return Err(self.err(
                            mod_id,
                            span,
                            format!(
                                "'{}' has no parameter before its variable arguments to take the value it is called on; call it as {}(...)",
                                ext.name, ext.name
                            ),
                        ));
                    }
                    let total = args.len() + recv_n;
                    if total < fixed_n {
                        return Err(self.err(
                            mod_id,
                            span,
                            format!("expected at least {} argument(s), got {}", fixed_n, total),
                        ));
                    }
                    let fixed_args_len = fixed_n - recv_n;
                    let mut out = self.check_call_args(
                        mod_id,
                        &ext.params,
                        &args[..fixed_args_len],
                        ufcs_recv,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?;
                    for var_arg in &args[fixed_args_len..] {
                        out.push(self.check_open_arg(mod_id, var_arg, scopes, ret_ty, type_subst)?);
                    }
                    out
                } else {
                    self.check_call_args(
                        mod_id,
                        &ext.params,
                        args,
                        ufcs_recv,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?
                };
                Ok(TypedExpr {
                    ty: ext.ret,
                    kind: TypedExprKind::CallExtern {
                        extern_id: ext_id,
                        args: typed_args,
                    },
                    at: NOWHERE,
                })
            }
            Symbol::GenericFn {
                mod_id: tmpl_mod,
                name: tmpl_name,
            } => {
                let (resolved_targs, prechecked) = if concrete_targs.is_empty() {
                    self.infer_generic_args(
                        tmpl_mod,
                        &tmpl_name,
                        args,
                        ufcs_recv.as_ref(),
                        expected,
                        mod_id,
                        scopes,
                        ret_ty,
                        type_subst,
                        span,
                    )?
                } else {
                    (concrete_targs, Vec::new())
                };
                let fn_id = self.instantiate_generic_fn(
                    tmpl_mod,
                    &tmpl_name,
                    resolved_targs,
                    mod_id,
                    span,
                )?;
                self.note_open_call(fn_id, mod_id, span);
                let (param_tys, fn_ret) = self.fn_sigs[fn_id].clone();
                let typed_args = self.check_call_args_with(
                    mod_id,
                    &param_tys,
                    args,
                    ufcs_recv,
                    prechecked,
                    scopes,
                    ret_ty,
                    type_subst,
                    span,
                )?;
                Ok(TypedExpr {
                    ty: fn_ret,
                    kind: TypedExprKind::Call {
                        fn_id,
                        args: typed_args,
                    },
                    at: NOWHERE,
                })
            }
            // A module-level `let` or `var` that holds a function (BUG 333): called through
            // its value, as a local that holds one is.
            Symbol::Global(gid, gty) if ufcs_recv.is_none() && matches!(gty.base(), Ty::Fn { .. }) => {
                let Ty::Fn { params, ret, variadic, .. } = gty.base().clone() else { unreachable!("matched above") };
                let typed_args = self.check_fn_value_args(mod_id, &params, variadic, args, scopes, ret_ty, type_subst, span)?;
                Ok(TypedExpr {
                    ty: *ret,
                    kind: TypedExprKind::CallIndirect { callee: Box::new(TypedExpr { ty: gty, kind: TypedExprKind::Global(gid), at: NOWHERE }), args: typed_args },
                    at: NOWHERE,
                })
            }
            Symbol::Global(gid, gty) if matches!(gty.base(), Ty::Optional(inner) if matches!(inner.base(), Ty::Fn { .. })) => {
                let check = if self.globals[gid].mutable { "take it into a `let` and check that" } else { "check it" };
                Err(self.err(mod_id, span, format!("this may hold no function: it is a `?fn`; {check} for `null` before calling it")))
            }
            Symbol::Global(_, ty) => Err(self.not_a_function(mod_id, span, "this", &ty)),
            Symbol::Type(ty) => Err(self.a_type_not_a_function(mod_id, span, &ty)),
            Symbol::GenericType { name, .. } => Err(self.err(mod_id, span, format!("`{name}` is a type, not a function"))),
        }
    }

    fn check_call_args(
        &mut self,
        mod_id: ModuleId,
        param_tys: &[Ty],
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<Vec<TypedExpr>, Diagnostic> {
        self.check_call_args_with(mod_id, param_tys, args, ufcs_recv, Vec::new(), scopes, ret_ty, type_subst, span)
    }

    /// As `check_call_args`, given arguments already checked once (by type inference for a
    /// generic call). One whose type is already the parameter's is used as it is: checking
    /// it again would check its own arguments again, and nested generic calls would cost
    /// twice as much at every level.
    #[allow(clippy::too_many_arguments)]
    fn check_call_args_with(
        &mut self,
        mod_id: ModuleId,
        param_tys: &[Ty],
        args: &[Expr],
        ufcs_recv: Option<TypedExpr>,
        mut prechecked: Vec<Option<TypedExpr>>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<Vec<TypedExpr>, Diagnostic> {
        let total = args.len() + if ufcs_recv.is_some() { 1 } else { 0 };
        if total != param_tys.len() {
            return Err(self.err(
                mod_id,
                span,
                format!("expected {} argument(s), got {}", param_tys.len(), total),
            ));
        }
        let mut out = Vec::with_capacity(total);
        let mut param_idx = 0;

        if let Some(recv) = ufcs_recv {
            let expected_first = &param_tys[0];
            if recv.ty == *expected_first {
                out.push(recv);
            } else if *expected_first == Ty::Ptr(Box::new(recv.ty.clone())) {
                // Auto-borrow `&recv` for UFCS!
                out.push(TypedExpr {
                    ty: expected_first.clone(),
                    kind: TypedExprKind::AddrOf(Box::new(recv)),
                    at: NOWHERE,
                });
            } else {
                return Err(self.err(
                    mod_id,
                    span,
                    format!(
                        "UFCS receiver type mismatch: expected {}, found {}{}",
                        self.types.display_ty(expected_first),
                        self.types.display_ty(&recv.ty),
                        self.types_note(expected_first, &recv.ty)
                    ),
                ));
            }
            param_idx = 1;
        }

        for (i, arg) in args.iter().enumerate() {
            let expected_ty = &param_tys[param_idx];
            let ta = match prechecked.get_mut(i).and_then(Option::take) {
                Some(done) if done.ty == *expected_ty => done,
                // The parameter's type may be known by this argument alone: no list of types in it is said by the place.
                Some(_) => {
                    self.asked_back += 1;
                    let ta = self.check_expr(mod_id, arg, Some(expected_ty), scopes, ret_ty, type_subst);
                    self.asked_back -= 1;
                    ta?
                }
                None => {
                    // One handed on was read without the parameter's type, which may be another.
                    let at = arg as *const Expr as usize;
                    self.prechecked.retain(|(of, typed)| *of != at || typed.ty == *expected_ty);
                    self.check_expr(mod_id, arg, Some(expected_ty), scopes, ret_ty, type_subst)?
                }
            };
            if ta.ty != *expected_ty {
                return Err(self.err(
                    mod_id,
                    arg.span,
                    format!(
                        "argument {} type mismatch: expected {}, found {}{}",
                        param_idx + 1,
                        self.types.display_ty(expected_ty),
                        self.types.display_ty(&ta.ty),
                        self.types_note(expected_ty, &ta.ty)
                    ),
                ));
            }
            out.push(ta);
            param_idx += 1;
        }
        Ok(out)
    }

    /// The file each module was read from, by the number its spans carry
    /// (`LoadedModule::file_id`), which is not its place in the list.
    fn file_names(&self) -> Vec<String> {
        let mut files = vec![String::new(); self.program.modules.iter().map(|m| m.file_id + 1).max().unwrap_or(0)];
        for m in &self.program.modules {
            files[m.file_id] = m.path.display().to_string();
        }
        files
    }

    /// The number integer expression `e` stands for, if it is known when compiling: its
    /// literals and named constants. `None` if any part is not known, or if
    /// working it out fails, which the check of that part reports.
    fn const_int_in_type(&self, e: &TypedExpr) -> Option<i128> {
        let ready = |id: FnId| self.may_run(id);
        let files = std::cell::OnceCell::new();
        let shop = Shop { sema: self, ready: &ready, files: &files, machine: Default::default() };
        crate::comptime::Evaluator { types: &self.types, fixed: &|gid| shop.fixed(gid), calls: None }.try_int(e)
    }

    /// Whether `e` holds, if that is known when compiling, as `const_int_in_type` knows a number.
    fn const_bool(&self, e: &TypedExpr) -> Option<bool> {
        let ready = |id: FnId| self.may_run(id);
        let files = std::cell::OnceCell::new();
        let shop = Shop { sema: self, ready: &ready, files: &files, machine: Default::default() };
        let ev = crate::comptime::Evaluator { types: &self.types, fixed: &|gid| shop.fixed(gid), calls: None };
        ev.int(e).ok().map(|v| v != 0)
    }

    /// Replace the types only the checker knows, distinct ones and rows, in a function whose body is
    /// checked, before the compile-time interpreter or lowering can see it.
    fn erase_distinct_in(&mut self, fn_id: FnId) {
        if self.has_bit_fields {
            self.functions[fn_id].lower_bit_fields();
        }
        self.functions[fn_id].erase_distinct();
    }

    /// The value of `e`, which `what` (such as "`TABLE`") requires to be known when
    /// compiling; an error at `span` says why it is not.
    fn constant_value(
        &self,
        mod_id: ModuleId,
        e: &TypedExpr,
        span: Span,
        what: &str,
    ) -> Result<crate::comptime::Value, Diagnostic> {
        let e = self.for_compile_time(e);
        self.ran_broken.set(false);
        let ready = |id: FnId| self.may_run(id);
        let files = std::cell::OnceCell::new();
        let shop = Shop { sema: self, ready: &ready, files: &files, machine: Default::default() };
        let ev = crate::comptime::Evaluator { types: &self.types, fixed: &|gid| shop.fixed(gid), calls: Some(&|x| shop.run(x)) };
        ev.eval(&e).map_err(|err| self.not_worked_out(mod_id, &err, what, span))
    }

    /// Why `what`, at `span`, could not be worked out: nothing to tell, where it needed a function
    /// whose own error is told.
    fn not_worked_out(&self, mod_id: ModuleId, err: &crate::comptime::EvalError, what: &str, span: Span) -> Diagnostic {
        if self.ran_broken.take() {
            return Diagnostic::new(span, &self.mod_envs[mod_id].file_name, "");
        }
        crate::comptime::fixed::report(err, &self.globals, what, span, &self.mod_envs[mod_id].file_name)
    }

    /// The value of the constant `gid`, needed at `span`.
    fn fixed_value(&self, mod_id: ModuleId, gid: GlobalId, span: Span) -> Result<std::sync::Arc<crate::comptime::Value>, Diagnostic> {
        self.ran_broken.set(false);
        let ready = |id: FnId| self.may_run(id);
        let files = std::cell::OnceCell::new();
        let shop = Shop { sema: self, ready: &ready, files: &files, machine: Default::default() };
        shop.fixed(gid).map_err(|err| self.not_worked_out(mod_id, &err, "a type's number", span))
    }

    /// What the type parameters in `type_subst` stand for, said the same in every build of the same
    /// files; `None` if one of them has no name to say it by.
    fn made_for(&self, type_subst: &HashMap<String, Ty>) -> Option<String> {
        let mut out = String::new();
        let mut params: Vec<_> = type_subst.iter().collect();
        params.sort_by_key(|p| p.0);
        for (name, ty) in params {
            out.push_str(name);
            out.push('=');
            self.write_known_as(ty, &mut out)?;
            out.push(' ');
        }
        Some(out)
    }

    fn write_known_as(&self, ty: &Ty, out: &mut String) -> Option<()> {
        let mut all = |kind: &str, tys: &mut dyn Iterator<Item = &Ty>| {
            out.push_str(kind);
            for t in tys {
                self.write_known_as(t, out)?;
                out.push(',');
            }
            out.push(')');
            Some(())
        };
        let none = Vec::new();
        let (name, args) = match ty {
            Ty::Ptr(t) => return all("ptr(", &mut [&**t].into_iter()),
            Ty::Row(t) => return all("row(", &mut [&**t].into_iter()),
            Ty::Optional(t) => return all("opt(", &mut [&**t].into_iter()),
            Ty::Slice(t) => return all("slice(", &mut [&**t].into_iter()),
            Ty::Array { elem, len } => return all(&format!("array {len}("), &mut [&**elem].into_iter()),
            Ty::ErrorUnion { ok, err } => return all("or(", &mut [&**ok, &**err].into_iter()),
            Ty::Fn { params, ret, conv, variadic } => return all(&format!("fn {conv:?} {variadic}("), &mut params.iter().chain([&**ret])),
            Ty::Value(v, t) => return all(&format!("value {v}("), &mut [&**t].into_iter()),
            Ty::Struct(id) => (&self.types.structs[*id].name, self.struct_mono_args.get(id).unwrap_or(&none)),
            Ty::Union(id) => (&self.types.unions[*id].name, self.union_mono_args.get(id).unwrap_or(&none)),
            Ty::Interface(id) => (&self.types.interfaces[*id].name, &none),
            Ty::Distinct(id, _) => (&self.types.distincts[*id], &none),
            plain => {
                out.push_str(&format!("{plain:?}"));
                return Some(());
            }
        };
        // One no module names is a tuple, which is what is in it.
        match (self.type_origin.get(ty), ty) {
            (Some(&m), _) => all(&format!("{} {name}(", self.mod_envs[m].file_name), &mut args.iter()),
            (None, Ty::Struct(id)) if name.starts_with('(') => all("tuple(", &mut self.types.structs[*id].fields.iter().map(|f| &f.ty)),
            _ => None,
        }
    }

    /// `e` as compile time takes it: with no type and no read that only the checker knows.
    fn for_compile_time<'e>(&self, e: &'e TypedExpr) -> std::borrow::Cow<'e, TypedExpr> {
        let written_out = matches!(e.kind, TypedExprKind::Int(_) | TypedExprKind::Float(_) | TypedExprKind::Bool(_) | TypedExprKind::Str(_));
        if written_out && !self.has_bit_fields && !e.ty.has_checked_only() {
            return std::borrow::Cow::Borrowed(e);
        }
        let mut c = e.clone();
        if self.has_bit_fields {
            c.lower_bit_fields();
        }
        c.erase_distinct();
        std::borrow::Cow::Owned(c)
    }

    /// A global with the first value `typed`, written at `span` and called `name`; `what` is what a
    /// message calls it. A value that
    /// needs code run is left to be worked out when something asks for it; any other is worked out
    /// here, and so is a thread's own, whose value is looked at.
    #[allow(clippy::too_many_arguments)]
    fn make_global(&mut self, mod_id: ModuleId, span: Span, name: &str, what: String, typed: TypedExpr, ty: Ty, mutable: bool, thread_local: bool, type_subst: &HashMap<String, Ty>) -> Result<GlobalId, Diagnostic> {
        use crate::comptime::EvalError;
        use crate::comptime::fixed::{Init, Pending};
        let id = self.globals.len();
        // Before the value is made, which takes as much memory here.
        self.global_bytes = self.global_bytes.saturating_add(crate::types::align_up(self.types.size_of(&ty), self.types.align_of(&ty)));
        if self.global_bytes > crate::driver::MAX_STORAGE {
            let total = self.global_bytes;
            return Err(self.err(mod_id, span, format!("with {what} the program's globals take {total} bytes; together they can take at most 1 GiB (put large data on the heap)")));
        }
        let left = {
            let e = self.for_compile_time(&typed);
            // One that reads another still to be worked out waits as that one does.
            let known = |gid: GlobalId| match self.constants.borrow().get(&gid) {
                Some(v) => Ok(v.clone()),
                None if self.globals[gid].mutable => Err(EvalError::NotConstantGlobal(gid)),
                None => Err(EvalError::NotConstant("a value still to be worked out".into())),
            };
            match (crate::comptime::Evaluator { types: &self.types, fixed: &known, calls: None }).eval(&e) {
                Ok(value) => Ok(value),
                Err(EvalError::NotConstant(_)) if !thread_local => Err(e.into_owned()),
                Err(EvalError::NotConstant(_)) => match self.constant_value(mod_id, &typed, span, &what) {
                    Err(why) if follows(&why) => Err(e.into_owned()),
                    value => Ok(value?),
                },
                Err(err) => return Err(crate::comptime::fixed::report(&err, &self.globals, &what, span, &self.mod_envs[mod_id].file_name)),
            }
        };
        let (init, pending) = match left {
            Ok(value) => {
                let init = Init::of(&value, &ty, &self.types, self.functions.len());
                // A `var` may change before it is read, so compile time never reads one.
                if !mutable {
                    self.constants.borrow_mut().insert(id, std::sync::Arc::new(value));
                }
                (init, None)
            }
            Err(expr) => {
                let place = self.made_for(type_subst).map(|made_for| crate::comptime::kept::Place { module: mod_id, at: span.start(), made_for });
                (Init::default(), Some(Box::new(Pending { expr, file: self.mod_envs[mod_id].file_name.clone(), span, what, place })))
            }
        };
        if thread_local && !init.fns.is_empty() {
            return Err(self.err(mod_id, span, format!("`{name}` is a `threadlocal var`, which cannot start as a function: give it `null` and set it when the thread starts")));
        }
        self.globals.push(TypedGlobal { id, name: format!("m{mod_id}_{name}"), mutable, thread_local, ty, init, pending });
        Ok(id)
    }

    /// The value of integer expression `expr` where the language requires a constant
    /// (`what`: "an array length", ...), type-checked and worked out when compiling.
    fn constant_int(
        &mut self,
        mod_id: ModuleId,
        expr: &Expr,
        what: &str,
        type_subst: &HashMap<String, Ty>,
    ) -> Result<i64, Diagnostic> {
        let mut locals = vec![HashMap::default()];
        let typed = self.check_expr(mod_id, expr, Some(&Ty::I64), &mut locals, &Ty::Void, type_subst)?;
        if !typed.ty.is_int() {
            return Err(self.err(
                mod_id,
                expr.span,
                format!("{what} must be an integer, found {}", self.types.display_ty(&typed.ty)),
            ));
        }
        let crate::comptime::Value::Int(v) = self.constant_value(mod_id, &typed, expr.span, what)? else {
            unreachable!("an integer expression gives an integer");
        };
        let (bits, signed) = crate::comptime::arith::int_shape(&typed.ty).unwrap_or((64, true));
        i64::try_from(crate::comptime::arith::exact(v, bits, signed))
            .map_err(|_| self.err(mod_id, expr.span, format!("{what} is too large")))
    }

    /// The type arguments of a call that gives none: told by its arguments, then by the type its result
    /// is wanted as, `wanted`, and last by a number that has no type of its own.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn infer_generic_args(
        &mut self,
        tmpl_mod: ModuleId,
        tmpl_name: &str,
        args: &[Expr],
        ufcs_recv: Option<&TypedExpr>,
        wanted: Option<&Ty>,
        caller_mod: ModuleId,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<(Vec<Ty>, Vec<Option<TypedExpr>>), Diagnostic> {
        let tmpl = self.fn_templates[&(tmpl_mod, tmpl_name.to_string())].clone();
        let total = args.len() + if ufcs_recv.is_some() { 1 } else { 0 };
        if total != tmpl.params.len() {
            return Err(self.err(
                caller_mod,
                span,
                format!(
                    "function '{}' expects {} argument(s), got {}",
                    tmpl_name,
                    tmpl.params.len(),
                    total
                ),
            ));
        }

        let tparam_set: HashSet<&str> = tmpl.type_params.iter().map(|s| s.name.as_str()).collect();
        let mut inferred: HashMap<String, Ty> = HashMap::default();

        let mut param_idx = 0;
        if let Some(recv) = ufcs_recv {
            let pat = &tmpl.params[0].ty;
            // Handle both direct match and UFCS auto-borrow (`*Vec[T]` vs `Vec[i64]`)
            if let TypeExprKind::Ptr(inner_pat) = &pat.kind {
                if !matches!(recv.ty, Ty::Ptr(_)) {
                    self.unify_type_expr(tmpl_mod, inner_pat, &recv.ty, &tparam_set, &mut inferred);
                } else {
                    self.unify_type_expr(tmpl_mod, pat, &recv.ty, &tparam_set, &mut inferred);
                }
            } else {
                self.unify_type_expr(tmpl_mod, pat, &recv.ty, &tparam_set, &mut inferred);
            }
            param_idx = 1;
        }

        let mut checked = Vec::with_capacity(args.len());
        // A number with no type of its own says what a parameter is only where nothing else does.
        let mut free = Vec::new();
        // Why an argument has no type by itself, when it is wrong and not only in want of one.
        let mut wrong = None;
        for arg in args {
            let ta = match self.try_reading(scopes, |sema, scopes| sema.check_expr(caller_mod, arg, None, scopes, ret_ty, type_subst)) {
                Ok(ta) => Some(ta),
                Err(why) => {
                    if !matches!(arg.kind, ExprKind::Null) {
                        wrong.get_or_insert(why);
                    }
                    None
                }
            };
            if let Some(ta) = &ta {
                if self.takes_its_type(caller_mod, arg, scopes) {
                    free.push((param_idx, ta.ty.clone()));
                } else {
                    self.unify_type_expr(tmpl_mod, &tmpl.params[param_idx].ty, &ta.ty, &tparam_set, &mut inferred);
                }
            }
            checked.push(ta);
            param_idx += 1;
        }
        if let (Some(wanted), Some(ret)) = (wanted, &tmpl.ret) {
            let alone = matches!(&ret.kind, TypeExprKind::Named { module: None, name, args } if args.is_empty() && tparam_set.contains(name.as_str()));
            match wanted {
                // A `T` alone is not told by a place that takes a `T` and something else besides, nor by an
                // array where a number does for each of its items.
                Ty::Optional(_) | Ty::ErrorUnion { .. } | Ty::Interface(_) if alone => {}
                Ty::Array { .. } if alone && !free.is_empty() => {}
                // A `T` is accepted where a `?T` is expected.
                Ty::Optional(held) if !matches!(ret.kind, TypeExprKind::Optional(_)) => self.unify_type_expr(tmpl_mod, ret, held, &tparam_set, &mut inferred),
                _ => self.unify_type_expr(tmpl_mod, ret, wanted, &tparam_set, &mut inferred),
            }
        }
        for (i, ty) in free {
            self.unify_type_expr(tmpl_mod, &tmpl.params[i].ty, &ty, &tparam_set, &mut inferred);
        }

        let mut out = Vec::with_capacity(tmpl.type_params.len());
        for tp in &tmpl.type_params {
            if let Some(t) = inferred.get(&tp.name) {
                out.push(t.clone());
            } else if let Some(why) = wrong {
                return Err(why);
            } else {
                return Err(self.err(
                    caller_mod,
                    span,
                    format!(
                        "could not infer type parameter '{}' for generic function '{}'; specify it explicitly with {}[...]",
                        tp.name, tmpl_name, tmpl_name
                    ),
                ));
            }
        }
        Ok((out, checked))
    }

    /// The generic type `name`, or `module.name`, is in module `at`.
    fn generic_named(&self, at: ModuleId, module: Option<&str>, name: &str) -> Option<(ModuleId, &str)> {
        let sym = match module {
            None => self.mod_envs[at].symbols.get(name),
            Some(m) => self.mod_envs[*self.mod_envs[at].imports.get(m)?].up_exports.get(name),
        };
        match sym {
            Some(Symbol::GenericType { mod_id, name }) => Some((*mod_id, name)),
            _ => None,
        }
    }

    /// The generic type an alias names, through any alias of an alias: `Opt` for `type Two[T] = Opt[(T, T)]`.
    /// `None` for one that comes back to itself, or names something else.
    fn generic_meant<'a>(&'a self, mut at: ModuleId, mut name: &'a str) -> Option<(ModuleId, &'a str)> {
        let mut seen = Vec::new();
        loop {
            match &self.type_templates.get(&(at, name.to_string()))?.body {
                TypeDefBody::Alias(TypeExpr { kind: TypeExprKind::Named { module, name: next, .. }, .. }) => {
                    if seen.contains(&(at, name)) {
                        return None;
                    }
                    seen.push((at, name));
                    (at, name) = self.generic_named(at, module.as_deref(), next)?;
                }
                TypeDefBody::Alias(_) => return None,
                _ => return Some((at, name)),
            }
        }
    }

    /// Whether an alias comes back to itself with nothing taken off on the way: `type A[T] = ?A[T]`.
    fn alias_without_end<'a>(&'a self, mut at: ModuleId, mut name: &'a str) -> bool {
        let mut seen = Vec::new();
        while let Some(TypeTemplate { body: TypeDefBody::Alias(body), .. }) = self.type_templates.get(&(at, name.to_string())) {
            if seen.contains(&(at, name)) {
                return true;
            }
            seen.push((at, name));
            let mut body = body;
            while let TypeExprKind::Optional(held) = &body.kind {
                body = held;
            }
            let TypeExprKind::Named { module, name: next, .. } = &body.kind else { return false };
            let Some(next) = self.generic_named(at, module.as_deref(), next) else { return false };
            (at, name) = next;
        }
        false
    }

    /// Whether `ty` was made from the generic type that `name` of module `at` is.
    fn is_made_from(&self, ty: &Ty, at: ModuleId, name: &str) -> bool {
        let made = self.made_from.get(ty).map(|(m, n)| (*m, n.as_str()));
        made.is_some() && made == self.generic_meant(at, name)
    }

    /// What `concrete`, given where module `at` writes `pat`, tells of the type parameters.
    fn unify_type_expr(
        &self,
        at: ModuleId,
        pat: &TypeExpr,
        concrete: &Ty,
        tparams: &HashSet<&str>,
        inferred: &mut HashMap<String, Ty>,
    ) {
        match &pat.kind {
            TypeExprKind::Named {
                module: None,
                name,
                args,
            } if args.is_empty() && tparams.contains(name.as_str()) => {
                inferred.entry(name.clone()).or_insert_with(|| concrete.clone());
            }
            TypeExprKind::Named { module, name, args } if !args.is_empty() => {
                // An alias is what it stands for: `Swap[A, B]` tells of `A` and `B` as `Pair[B, A]`.
                if let Some((of, alias)) = self.generic_named(at, module.as_deref(), name)
                    && let Some(TypeTemplate { type_params, body: TypeDefBody::Alias(body) }) = self.type_templates.get(&(of, alias.to_string()))
                {
                    let own: HashSet<&str> = type_params.iter().map(|t| t.name.as_str()).collect();
                    let mut told = HashMap::default();
                    if !self.alias_without_end(of, alias) {
                        self.unify_type_expr(of, body, concrete, &own, &mut told);
                    }
                    for (p, t) in args.iter().zip(type_params) {
                        if let Some(c) = told.get(&t.name) {
                            self.unify_type_expr(at, p, c, tparams, inferred);
                        }
                    }
                    return;
                }
                let concrete_args = match concrete {
                    Ty::Struct(sid) => self.struct_mono_args.get(sid),
                    Ty::Union(uid) => self.union_mono_args.get(uid),
                    _ => None,
                };
                if let Some(cargs) = concrete_args {
                    for (p, c) in args.iter().zip(cargs.iter()) {
                        self.unify_type_expr(at, p, c, tparams, inferred);
                    }
                }
            }
            // A row given for a pointer to one thing says what `T` is all the same; that it is the
            // other kind is said when the argument is checked.
            TypeExprKind::Ptr(p_inner) | TypeExprKind::Row(p_inner) => {
                if let Ty::Ptr(c_inner) | Ty::Row(c_inner) = concrete {
                    self.unify_type_expr(at, p_inner, c_inner, tparams, inferred);
                }
            }
            // A `T` is accepted where a `?T` is expected.
            TypeExprKind::Optional(p_inner) => match concrete {
                Ty::Optional(c_inner) => self.unify_type_expr(at, p_inner, c_inner, tparams, inferred),
                other => self.unify_type_expr(at, p_inner, other, tparams, inferred),
            },
            TypeExprKind::Slice(p_inner) => {
                // A run taken as one value says what its items are: that it is not their row is said when
                // the argument is checked, where a literal is given the type it needs.
                if let Ty::Slice(c_inner) = concrete.base() {
                    self.unify_type_expr(at, p_inner, c_inner, tparams, inferred);
                }
            }
            TypeExprKind::Array { elem: p_elem, len } => {
                if let Ty::Array { elem: c_elem, len: c_len } = concrete {
                    // `[N]T` with a value parameter `N` reads `N` from the argument's length.
                    if let ArrayLen::Expr(e) = len
                        && let ExprKind::Ident(n) = &e.kind
                        && tparams.contains(n.as_str())
                    {
                        inferred.entry(n.clone()).or_insert_with(|| Ty::Value(*c_len as i64, Box::new(Ty::I64)));
                    }
                    self.unify_type_expr(at, p_elem, c_elem, tparams, inferred);
                }
            }
            TypeExprKind::ErrorUnion { ok: p_ok, err: p_err } => {
                if let Ty::ErrorUnion { ok: c_ok, err: c_err } = concrete {
                    self.unify_type_expr(at, p_ok, c_ok, tparams, inferred);
                    self.unify_type_expr(at, p_err, c_err, tparams, inferred);
                }
            }
            TypeExprKind::Fn { params: p_params, ret: p_ret, conv: p_conv, .. } => {
                if let Ty::Fn { params: c_params, ret: c_ret, conv: c_conv, .. } = concrete {
                    if p_conv != c_conv {
                        return;
                    }
                    for (pp, cp) in p_params.iter().zip(c_params.iter()) {
                        self.unify_type_expr(at, pp, cp, tparams, inferred);
                    }
                    if let Some(pr) = p_ret {
                        self.unify_type_expr(at, pr, c_ret, tparams, inferred);
                    }
                }
            }
            TypeExprKind::Tuple(items) => {
                if let Ty::Struct(id) = concrete.base()
                    && self.types.structs[*id].name.starts_with('(')
                    && self.types.structs[*id].fields.len() == items.len()
                {
                    for (p, c) in items.iter().zip(&self.types.structs[*id].fields) {
                        self.unify_type_expr(at, p, &c.ty, tparams, inferred);
                    }
                }
            }
            TypeExprKind::Named { .. } | TypeExprKind::Value(_) => {}
        }
    }

    /// The scrutinee and arms of a `match`, a statement or an expression. Each arm's pattern
    /// and guard are checked in a scope of their own, which holds its bindings, and its body,
    /// arm `i`, by `check_body` in that scope. Exhaustiveness is the caller's: a statement
    /// `match` may leave integers uncovered.
    ///
    /// An arm knows what was known before the `match`, but for what its guard and those above it, which have
    /// run by then, may have written. After the `match` a fact holds only if every arm kept it.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn check_match<B>(
        &mut self,
        mod_id: ModuleId,
        scrutinee: &Expr,
        arms: &[(&Pattern, Option<&Expr>, Span)],
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        ret_ty: &Ty,
        type_subst: &HashMap<String, Ty>,
        check_body: &mut dyn FnMut(&mut Self, usize, &mut Vec<HashMap<String, LocalVar>>) -> Result<B, Diagnostic>,
    ) -> Result<(TypedExpr, Vec<TypedArm<B>>), Diagnostic> {
        let ts = self.check_expr(mod_id, scrutinee, None, scopes, ret_ty, type_subst)?;
        let real = Self::is_place(&ts);
        // A name in an arm may point into the variable matched, which may then change through it.
        if real && arms.iter().any(|a| a.0.has_view()) {
            self.address_taken(scrutinee, scopes);
        }
        let mut typed = Vec::with_capacity(arms.len());
        // What an arm finds out is known only where it was taken.
        let mark = self.narrowed.len();
        let mut kept: Vec<usize> = self.narrowed.iter().map(|n| n.levels).collect();
        for (i, &(pattern, guard, span)) in arms.iter().enumerate() {
            scopes.push(HashMap::default());
            let at = pattern::PatternAt { mod_id, span, ret_ty, type_subst };
            let tpat = self.check_pattern(&at, pattern, &ts.ty, (real, true, false), scopes)?;
            let tguard = match guard {
                Some(g) => {
                    let tg = self.check_expr(mod_id, g, Some(&Ty::Bool), scopes, ret_ty, type_subst)?;
                    if tg.ty != Ty::Bool {
                        scopes.pop();
                        return Err(self.err(
                            mod_id,
                            g.span,
                            format!("match guard must be bool, found {}", self.types.display_ty(&tg.ty)),
                        ));
                    }
                    Some(tg)
                }
                None => None,
            };
            let known: Vec<usize> = self.narrowed.iter().map(|n| n.levels).collect();
            let body = check_body(self, i, scopes)?;
            self.narrowed.truncate(mark);
            self.close_scope(mod_id, scopes)?;
            typed.push(TypedArm { pattern: tpat, guard: tguard, body });
            for ((n, k), l) in self.narrowed.iter_mut().zip(&mut kept).zip(known) {
                *k = (*k).min(n.levels);
                n.levels = l;
            }
        }
        for (n, k) in self.narrowed.iter_mut().zip(kept) {
            n.levels = n.levels.min(k);
        }
        let ts = if typed.iter().any(|a| a.pattern.points_in()) { at_its_place(ts) } else { ts };
        Ok((ts, typed))
    }
}

/// How the bytes of the text `s` are had, to write, given one of them, `s[i]`, as it is written.
fn text_bytes(item: &Expr) -> String {
    let text = match &item.kind {
        ExprKind::Index { base, .. } => written(base),
        _ => None,
    };
    format!("`^{}[..]`", text.unwrap_or("s".to_string()))
}

/// Whether evaluating `e` can do nothing but produce its value: literals, names and what is
/// built from them by arithmetic, field and element reads and casts. Calls, `try`, `catch`,
/// `if` and `match` are taken to act.
fn has_no_effect(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::UInt(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Ident(_) => true,
        ExprKind::Binary { left, right, .. } => has_no_effect(left) && has_no_effect(right),
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } | ExprKind::AddrOf(expr) | ExprKind::RowAt(expr) => has_no_effect(expr),
        // Worked out when compiling, so nothing is left for it to do.
        ExprKind::Fixed(_) => true,
        ExprKind::Field { base, .. } | ExprKind::Instantiate { base, .. } => has_no_effect(base),
        ExprKind::Index { base, index } => has_no_effect(base) && has_no_effect(index),
        ExprKind::TupleLit(items) | ExprKind::ArrayLit(items) => items.iter().all(has_no_effect),
        _ => false,
    }
}

/// `e` as it is written, for a message: a name and the fields after it.
fn written(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Field { base, name } => written(base).map(|b| format!("{b}.{name}")),
        ExprKind::Deref(base) => written(base).map(|b| format!("{b}.*")),
        _ => None,
    }
}

/// What a dot or brackets on `te` act on: through a pointer to an array or a slice, that.
fn inside(te: TypedExpr) -> TypedExpr {
    match te.ty.base() {
        Ty::Ptr(to) if matches!(to.base(), Ty::Array { .. } | Ty::Slice(_)) => TypedExpr { ty: (**to).clone(), kind: TypedExprKind::Deref(Box::new(te)), at: NOWHERE },
        _ => te,
    }
}

/// How a function of these parameters and this result is called, as far as a cast between function types
/// cannot change it: what each is, an `f32`, an `f64` or neither.
fn as_called(params: &[Ty], ret: &Ty) -> Vec<Option<bool>> {
    params.iter().chain([ret]).map(|t| t.base().is_float().then(|| *t.base() == Ty::F32)).collect()
}

/// The number `e` is written as, if it is a number.
fn written_number(e: &Expr) -> Option<i64> {
    match &e.kind {
        ExprKind::Int(n) => Some(*n),
        ExprKind::Unary { op: UnaryOp::Neg, expr, .. } => written_number(expr).and_then(i64::checked_neg),
        _ => None,
    }
}

/// The way to write a loop over the array `e` instead: through a slice of it, which a name
/// or a field can be sliced directly for, and any other array once it is stored.
fn array_loop_hint(e: &Expr) -> String {
    fn path(e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Ident(name) => Some(name.clone()),
            ExprKind::Field { base, name } => path(base).map(|b| format!("{b}.{name}")),
            _ => None,
        }
    }
    match path(e) {
        Some(p) => format!("loop over a slice of it, `{p}[..]`"),
        None => "store it with `let` first and loop over a slice of that, `name[..]`".to_string(),
    }
}

/// How many slips make `a` of `b`: a letter too many, one too few, another one, or two side by side the wrong way round.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut before = vec![0usize; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
            if i > 0 && j > 0 && ca == b[j - 1] && a[i - 1] == cb {
                curr[j + 1] = curr[j + 1].min(before[j - 1] + 1);
            }
        }
        std::mem::swap(&mut before, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Whether `why` only follows from an error told already (`Sema::not_worked_out`).
fn follows(why: &Diagnostic) -> bool {
    why.message.is_empty()
}

/// What a name nothing has may be: a module of `std` that is not brought in, or a slip for another name.
fn instead_of<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    // Asked of the folder's list, since a file answers to its name in any case.
    let file = format!("{name}.str");
    let module = |root: std::path::PathBuf| std::fs::read_dir(root.join("std")).is_ok_and(|mut all| all.any(|f| f.is_ok_and(|f| f.file_name() == *file)));
    if crate::locate::toolchain_root().is_some_and(module) {
        return format!("; `use std.{name}` brings in the module of that name");
    }
    did_you_mean(name, candidates)
}

/// The name near `target` among `names`, and where none is, all of them if they are few: what ends an error about
/// a field or a variant that is not there.
pub fn near_or_all<'a>(target: &str, what: &str, names: impl Iterator<Item = &'a str> + Clone) -> String {
    let near = did_you_mean(target, names.clone());
    let all: Vec<&str> = names.collect();
    if !near.is_empty() || all.is_empty() || all.len() > 8 {
        return near;
    }
    format!(" (valid {what}: {})", all.join(", "))
}

pub fn did_you_mean<'a>(target: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    // One letter for another is a different name, not a slip, in a name of one or two.
    let max_dist = match target.len() {
        0..=2 => 0,
        3 => 1,
        _ => 2,
    };
    let letters = |s: &str| {
        let mut all = s.as_bytes().to_vec();
        all.sort_unstable();
        all
    };
    let typed = letters(target);
    // Of two as near, the one of the same letters: `i46` is `i64`, not `i16`.
    let mut best: Option<(usize, bool, &str)> = None;
    for cand in candidates {
        if cand == target {
            continue;
        }
        let d = edit_distance(target, cand);
        let same_letters = cand.eq_ignore_ascii_case(target);
        if d <= max_dist || same_letters {
            match best {
                Some(b) if b <= (d, letters(cand) != typed, cand) => {}
                _ => best = Some((d, letters(cand) != typed, cand)),
            }
        }
    }
    match best {
        Some((.., suggestion)) => format!(" (did you mean '{}'?)", suggestion),
        None => String::new(),
    }
}

/// What is done with a `T ! E` before what it gives can be used.
/// Before the types a function was made for, in an error from inside it.
const MADE_AT: &str = "; this is in ";

const MAY_FAIL: &str = "; it may fail: `try` hands the failure on, and `catch` gives a value in its place";
/// What is done with a `?T` before what it holds can be used.
const MAY_BE_NULL: &str = "; it may be null: check it first (`if x == null { return }`), or `match` it";

/// Why a function value in one calling convention is not taken where another is expected.
fn conv_note(expected: &Ty, found: &Ty) -> &'static str {
    // The pointer in a `*T`, a `^T`, or a `?` of one.
    fn pointer(t: &Ty) -> Option<&Ty> {
        match t.base() {
            Ty::Optional(inner) => pointer(inner),
            t => t.is_ptr().then_some(t),
        }
    }
    match (expected, found) {
        (Ty::Fn { conv: e, .. }, Ty::Fn { conv: f, .. }) if e != f => {
            "; a function value keeps its calling convention: name the function itself here (the compiler then makes a wrapper), or define it with 'extern fn'"
        }
        (e, f) => match (pointer(e), pointer(f)) {
            (Some(Ty::Row(_)), Some(Ty::Ptr(to))) if matches!(to.base(), Ty::Array { .. }) => "; a `*` is to one thing: `^p[0]` is the row of an array's items",
            (Some(Ty::Row(_)), Some(Ty::Ptr(_))) => "; a `*` is to one thing, and a `^` is into a row of them: `^a[i]` is the row that starts at an item",
            (Some(Ty::Ptr(_)), Some(Ty::Row(_))) => "; a `^` is into a row, and a `*` is to one thing: `&p[i]` is one item of it",
            _ => match (if let Ty::Optional(inner) = e { inner } else { e }, f) {
                (Ty::Slice(e), f) if f.run_of() == Some(e) && f.is_byte_run() => "; the bytes of a text are `^s[..]`",
                (Ty::Slice(e), f) if f.run_of() == Some(e) => "; the row it is made from is `^x[..]`",
                (e, Ty::Slice(f)) if *e == Ty::str_ty() && **f == Ty::U8 => "; `as str` says that bytes are a text",
                (e, Ty::Slice(f)) if e.run_of() == Some(f) => "; `as` takes a slice as one value",
                _ => "",
            },
        },
    }
}

// The most words `==` on a text and a literal compares where it stands: 94 literals in 100 that
// programs compare with are this short, counted over `std`, the kits and the examples.
const WORDS_WRITTEN_OUT: usize = 2;

/// The reads that cover `len` bytes, each its place and its width: whole words, and for what is left
/// one more that overlaps them, or the fewest that fit where the text is shorter than that.
fn words_over(len: usize) -> Vec<(usize, usize)> {
    let width = match len {
        0 => return Vec::new(),
        1 => 1,
        2..=3 => 2,
        4..=7 => 4,
        _ => 8,
    };
    let mut reads: Vec<(usize, usize)> = (0..len / width).map(|k| (k * width, width)).collect();
    if !len.is_multiple_of(width) {
        reads.push((len - width, width));
    }
    reads
}

/// The arms of a `match` as `check_cover` weighs them: each pattern, whether a guard may let a value
/// it matches by, and where it is written.
fn covers<'t, 'p, B>(typed: &'t [TypedArm<B>], written: impl Iterator<Item = (&'p Pattern, Span)>) -> Vec<(&'t TypedPattern, bool, Span)> {
    typed.iter().zip(written).map(|(t, (p, span))| (&t.pattern, t.guard.is_some(), p.span().unwrap_or(span))).collect()
}

/// `e`, a place, read through its address, so that every pass sees the address is taken.
fn at_its_place(e: TypedExpr) -> TypedExpr {
    let ty = e.ty.clone();
    let there = TypedExpr { ty: Ty::Ptr(Box::new(ty.clone())), kind: TypedExprKind::AddrOf(Box::new(e)), at: NOWHERE };
    TypedExpr { ty, kind: TypedExprKind::Deref(Box::new(there)), at: NOWHERE }
}

/// What a check of `e` against `null` may be kept of: `x`, or `module.NAME`, as written.
fn name_checked(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(n) => Some(n.clone()),
        ExprKind::Field { base, name } => match &base.kind {
            ExprKind::Ident(module) => Some(format!("{module}.{name}")),
            _ => None,
        },
        _ => None,
    }
}

/// A name with what stands before its dots, `fs.close`, as it is written.
fn dotted(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(n) => Some(n.clone()),
        ExprKind::Field { base, name } => Some(format!("{}.{name}", dotted(base)?)),
        ExprKind::Instantiate { base, .. } => dotted(base),
        _ => None,
    }
}

/// The variable `e` is, or is a part of.
fn root_name(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(n) => Some(n.clone()),
        ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => root_name(base),
        _ => None,
    }
}

/// The names a block assigns whole (`x = ...`) and takes the address of (`&x`), but for those of the
/// variables it declares itself: what could make a narrowed `?T` null again (`Sema::forget_for_loop`).
fn names_written(b: &Block, assigned: &mut Names, addressed: &mut Names) {
    names_written_in(Names::default(), &b.stmts, None, assigned, addressed);
}

type Names = HashSet<String>;

/// The names a pattern binds.
fn names_bound(pattern: &Pattern) -> Names {
    let mut names = Names::default();
    pattern.each_name(&mut |name| {
        names.insert(name.to_string());
    });
    names
}

/// The names a statement declares for those after it.
fn names_declared(st: &Stmt) -> Names {
    match &st.kind {
        StmtKind::Let { name, .. } => [name.clone()].into_iter().collect(),
        StmtKind::LetPattern { pattern, .. } => names_bound(pattern),
        _ => Names::default(),
    }
}

/// `names_written` of statements one after another and the value they end in, where the names in `own`
/// are of variables of their own: a loop's, an arm's or a handler's, and from where a statement
/// declares a name again, that one.
fn names_written_in(mut own: Names, stmts: &[Stmt], value: Option<&Expr>, assigned: &mut Names, addressed: &mut Names) {
    let mut add = |own: &Names, find: &dyn Fn(&mut Names, &mut Names)| {
        if own.is_empty() {
            return find(assigned, addressed);
        }
        let (mut a, mut d) = (Names::default(), Names::default());
        find(&mut a, &mut d);
        assigned.extend(a.into_iter().filter(|n| !own.contains(n)));
        addressed.extend(d.into_iter().filter(|n| !own.contains(n)));
    };
    for st in stmts {
        add(&own, &|a, d| stmt_names_written(st, a, d));
        own.extend(names_declared(st));
    }
    if let Some(value) = value {
        add(&own, &|a, d| expr_names_written(value, a, d));
    }
}

fn stmt_names_written(st: &Stmt, a: &mut Names, d: &mut Names) {
    match &st.kind {
        StmtKind::Let { init, .. } => expr_names_written(init, a, d),
        StmtKind::LetPattern { pattern, init, .. } => {
            expr_names_written(init, a, d);
            if pattern.has_view() {
                d.extend(root_name(init));
            }
        }
        StmtKind::Assign { target, value, .. } => {
            if let ExprKind::Ident(n) = &target.kind {
                a.insert(n.clone());
            } else {
                expr_names_written(target, a, d);
            }
            expr_names_written(value, a, d);
        }
        StmtKind::Expr(e) | StmtKind::Return(Some(e)) | StmtKind::Panic { msg: Some(e) } => expr_names_written(e, a, d),
        StmtKind::Assert { cond, message, .. } => {
            expr_names_written(cond, a, d);
            for part in message {
                expr_names_written(part, a, d);
            }
        }
        StmtKind::If { cond, then_block, else_branch } => {
            expr_names_written(cond, a, d);
            names_written(then_block, a, d);
            match else_branch.as_deref() {
                Some(ElseBranch::Block(b)) => names_written(b, a, d),
                Some(ElseBranch::ElseIf(s)) => stmt_names_written(s, a, d),
                None => {}
            }
        }
        StmtKind::Loop { kind, body, .. } => {
            match &**kind {
                LoopKind::While(c) => expr_names_written(c, a, d),
                LoopKind::Range { start, end, .. } => {
                    expr_names_written(start, a, d);
                    expr_names_written(end, a, d);
                }
                LoopKind::Each { iterable, .. } => expr_names_written(iterable, a, d),
                LoopKind::Infinite => {}
            }
            names_written_in(kind.names().cloned().collect(), &body.stmts, None, a, d);
        }
        StmtKind::Match { scrutinee, arms } => {
            expr_names_written(scrutinee, a, d);
            if arms.iter().any(|arm| arm.pattern.has_view()) {
                d.extend(root_name(scrutinee));
            }
            for arm in arms {
                let own = names_bound(&arm.pattern);
                names_written_in(own.clone(), &[], arm.guard.as_ref(), a, d);
                names_written_in(own, &arm.body.stmts, None, a, d);
            }
        }
        StmtKind::Defer(s) | StmtKind::ErrDefer(s) => stmt_names_written(s, a, d),
        StmtKind::Block(b) => names_written(b, a, d),
        StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { msg: None } => {}
    }
}

fn expr_names_written(e: &Expr, a: &mut Names, d: &mut Names) {
    let mut go = |x: &Expr| expr_names_written(x, a, d);
    match &e.kind {
        ExprKind::AddrOf(inner) => {
            if let ExprKind::Ident(n) = &inner.kind {
                d.insert(n.clone());
            } else {
                expr_names_written(inner, a, d);
            }
        }
        ExprKind::Unary { expr: x, .. }
        | ExprKind::Deref(x)
        | ExprKind::RowAt(x)
        | ExprKind::Fixed(x)
        | ExprKind::Cast { expr: x, .. }
        | ExprKind::Try(x)
        | ExprKind::Err(x)
        | ExprKind::Field { base: x, .. }
        | ExprKind::Instantiate { base: x, .. }
        | ExprKind::Ok(Some(x)) => go(x),
        ExprKind::Binary { left, right, .. } | ExprKind::Index { base: left, index: right } => {
            go(left);
            go(right);
        }
        ExprKind::ArrayRepeat { val, count } => {
            go(val);
            go(count);
        }
        ExprKind::Call { callee, args, .. } => {
            go(callee);
            args.iter().for_each(go);
        }
        ExprKind::SliceExpr { base, start, end } => {
            go(base);
            if let Some(x) = start {
                go(x);
            }
            if let Some(x) = end {
                go(x);
            }
        }
        ExprKind::Builtin { args, .. } | ExprKind::ArrayLit(args) | ExprKind::TupleLit(args) => args.iter().for_each(go),
        ExprKind::StructLit { fields, .. } => fields.iter().for_each(|(_, x)| go(x)),
        ExprKind::Catch { expr: x, err_binding, handler } => {
            expr_names_written(x, a, d);
            names_written_in(err_binding.iter().cloned().collect(), &handler.stmts, None, a, d);
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            go(cond);
            go(then_expr);
            go(else_expr);
        }
        ExprKind::MatchExpr { scrutinee, arms } => {
            expr_names_written(scrutinee, a, d);
            if arms.iter().any(|arm| arm.pattern.has_view()) {
                d.extend(root_name(scrutinee));
            }
            for arm in arms {
                let own = names_bound(&arm.pattern);
                names_written_in(own.clone(), &[], arm.guard.as_ref(), a, d);
                names_written_in(own, &[], Some(&arm.value), a, d);
            }
        }
        ExprKind::Block { stmts, value } => names_written_in(Names::default(), stmts, Some(value), a, d),
        // A function literal is a function of its own, which captures nothing.
        ExprKind::FnLit { .. } => {}
        ExprKind::Int(_)
        | ExprKind::UInt(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Null
        | ExprKind::Left
        | ExprKind::Ident(_)
        | ExprKind::Ok(None) => {}
    }
}

/// The letters that name the elements of a short array of numbers: of a place, and of a colour.
pub(crate) const LETTERS: [&[u8; 4]; 2] = [b"xyzw", b"rgba"];

/// The type of an array's elements, or a type that is no array itself.
fn element_of(ty: &Ty) -> &Ty {
    if let Ty::Array { elem, .. } = ty.base() { elem } else { ty }
}

/// Element `i` of the array `from`.
fn element_at(from: TypedExpr, elem: &Ty, i: usize) -> TypedExpr {
    let index = TypedExpr { ty: Ty::I64, kind: TypedExprKind::Int(i as i64), at: NOWHERE };
    TypedExpr { ty: elem.clone(), kind: TypedExprKind::Index { base: Box::new(from), index: Box::new(index) }, at: NOWHERE }
}

/// Two fixed arrays of numbers of one length: a cast from the one to the other casts each number.
fn numbers_alike(from: &Ty, to: &Ty) -> bool {
    match (from, to) {
        (Ty::Array { elem: a, len: n }, Ty::Array { elem: b, len: m }) => n == m && a.base().is_numeric() && b.base().is_numeric(),
        _ => false,
    }
}

/// Text for a string the compiler makes: a string from the source holds one `char` per byte, so
/// each UTF-8 byte of `s` becomes a `char` of its own (`é` is two).
fn byte_text(s: &str) -> String {
    s.bytes().map(char::from).collect()
}

/// A condition's text on one line: what is between its words made one space, with no comment, and the texts in it as
/// they are, or, where one is of several lines, as a text of one line is written.
fn one_line(text: &str) -> String {
    let Ok(tokens) = crate::lexer::Lexer::new(text, 0, "").tokenize() else {
        return text.split_whitespace().collect::<Vec<_>>().join(" ");
    };
    let mut line = String::with_capacity(text.len());
    let mut end = 0;
    for t in tokens.iter().filter(|t| !matches!(t.kind, crate::lexer::TokenKind::Newline | crate::lexer::TokenKind::Eof)) {
        if t.span.start() > end && !line.is_empty() {
            line.push(' ');
        }
        end = t.span.end();
        let word = &text[t.span.start()..end];
        match &t.kind {
            crate::lexer::TokenKind::Str(s) if word.contains('\n') => line.push_str(&crate::fmt::string_literal(s)),
            _ => line.push_str(word),
        }
    }
    line
}

/// The number a choice's variant is told by, read where the choice stands, whatever it carries.
fn choice_tag(choice: TypedExpr) -> TypedExpr {
    TypedExpr { ty: Ty::I64, kind: TypedExprKind::Cast { expr: Box::new(choice), target_ty: Ty::I64 }, at: NOWHERE }
}
