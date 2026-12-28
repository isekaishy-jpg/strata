use crate::ast::{AssignOp, BinaryOp, UnaryOp};
use crate::diag::{Diagnostic, Place, Span};
use crate::types::{ExternId, FnId, GlobalId, InterfaceId, StructId, Ty, TypeTable, UnionId};

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub types: TypeTable,
    pub externs: Vec<ExternFnSig>,
    pub globals: Vec<TypedGlobal>,
    pub functions: Vec<TypedFn>,
    pub entry_fn: Option<FnId>,
    /// Functions marked `up` in the entry module (exported when building a Windows `.dll`)
    pub dll_exports: Vec<(String, FnId)>,
    /// Functions handed to foreign code as they are.
    pub handed_out: crate::quick::HashSet<FnId>,
    /// Non-fatal compiler warnings (e.g. unused local bindings)
    pub warnings: Vec<Diagnostic>,
    /// The files, by the `file_id` of the spans in them: the order they were read in.
    pub files: Vec<String>,
    /// The file of each module, by module number: the number in a global's name (`m3_count`),
    /// which is not the order `files` has, the order the files were read in.
    pub module_files: Vec<String>,
    /// A test program's tests, in the order they are numbered.
    pub tests: Vec<TestDecl>,
    /// `std.trace`'s `stop`, through which a `--debug` program stops, when it was loaded.
    pub trace_stop: Option<FnId>,
    /// Its `stop_from`, the same for a fault.
    pub trace_stop_from: Option<FnId>,
    /// Its `tell`, which says why, before either.
    pub trace_tell: Option<FnId>,
    /// Its `crashed`, `panicked` and `show`, by which every program says why it ends.
    pub reports: Option<Reports>,
    /// The DLLs the program brings with it, and `std.dlls`' `load`, which loads them.
    pub dlls: Vec<crate::project::dlls::OwnDll>,
    pub load: Option<FnId>,
    /// Each module's name as it is imported, by module number.
    pub module_names: Vec<String>,
    /// In a test program, `std.testreport`'s `error`, which says that an error reached the test, and
    /// its `end_of_test`, called after a test returns.
    pub test_error: Option<(FnId, FnId)>,
    /// `std.reflect`'s types, when `type_info` is used: what its descriptions are made of.
    pub reflect: Option<ReflectTypes>,
    /// What each record's fields are when they are left out, for the descriptions of a program that asks.
    pub defaults: crate::quick::HashMap<(StructId, String), TypedExpr>,
    /// The value of `debug_build()`: whether the build is a `--debug` one, but for rails
    /// (`BuildRequest::denies_debug`).
    pub debug_build: bool,
    /// The fixed values worked out while checking.
    pub worked: crate::quick::HashMap<GlobalId, std::sync::Arc<crate::comptime::Value>>,
    /// Those kept from earlier builds.
    pub kept: std::sync::Arc<crate::comptime::kept::Kept>,
}

/// The functions of `std.trace` a program says why it ends with.
#[derive(Debug, Clone, Copy)]
pub struct Reports {
    /// What Windows calls for a fault nothing handled.
    pub crashed: FnId,
    /// What a `panic` goes to in a release build.
    pub panicked: FnId,
    /// What a windowed program shows it with; no other program has it.
    pub show: FnId,
}

/// The `std.reflect` types a `type_info` description is built from.
/// The compiler writes them as their own layouts say, found by field and variant name.
#[derive(Debug, Clone, Copy)]
pub struct ReflectTypes {
    pub type_info: StructId,
    pub field: StructId,
    pub variant: StructId,
    pub kind: UnionId,
}

#[derive(Debug, Clone)]
pub struct ExternFnSig {
    pub id: ExternId,
    pub dll: String,
    pub name: String,
    pub params: Vec<Ty>,
    pub variadic: bool,
    pub ret: Ty,
    /// How it is called: the platform C convention, `win64` or `com`.
    pub conv: crate::ast::CallConv,
    /// Imported data (`extern "dll" var name: T`), not a function: `ret` is its type and its
    /// address is the import's.
    pub data: bool,
    /// The program's own DLL it is in (`TypedProgram::dlls`), where a package brings it.
    pub own: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct TypedGlobal {
    pub id: GlobalId,
    pub name: String,
    pub mutable: bool,
    /// `threadlocal var`: each thread has its own copy (Windows static TLS).
    pub thread_local: bool,
    pub ty: Ty,
    /// Its first value; nothing yet while it is `pending`.
    pub init: crate::comptime::fixed::Init,
    /// What gives its first value, while that is not worked out (`crate::comptime::fixed`).
    pub pending: Option<Box<crate::comptime::fixed::Pending>>,
}

#[derive(Debug, Clone)]
pub struct TypedFn {
    pub id: FnId,
    pub name: String,
    /// The source file the function was written in; empty for one the compiler made.
    pub file: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub body: TypedBlock,
    /// Its calling convention: Strata's, or a foreign one for `extern fn` definitions and the
    /// wrappers the compiler makes to hand a function to foreign code.
    pub conv: crate::ast::CallConv,
    /// For a function of `std` the processor has instructions for, which.
    pub instead: Option<crate::builtins::Instead>,
}

/// What a std.bits call does. See `std/bits.str` for each one's meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitsOp {
    Shl,
    Shr,
    Rotl,
    Rotr,
}

#[derive(Debug, Clone)]
pub struct TypedBlock {
    pub stmts: Vec<TypedStmt>,
    /// Where each statement starts in the source, one to a statement; empty for a block the
    /// compiler made itself.
    pub positions: Vec<Span>,
}

impl TypedBlock {
    /// A block the compiler made, with no source positions.
    pub fn made(stmts: Vec<TypedStmt>) -> Self {
        TypedBlock { stmts, positions: Vec::new() }
    }
}

#[derive(Debug, Clone)]
pub enum TypedStmt {
    Let {
        name: String,
        ty: Ty,
        init: TypedExpr,
        /// Written `let` in the source, so that it is not to change; false for a `var` and for what
        /// the compiler names itself.
        fixed: bool,
    },
    /// `let` or `var` with a pattern that cannot fail; `fixed` for a `let`.
    LetPattern {
        pattern: Box<TypedPattern>,
        init: TypedExpr,
        fixed: bool,
    },
    Assign {
        target: Box<TypedExpr>,
        op: AssignOp,
        value: TypedExpr,
        /// The source line, for messages about this operation at run time.
        line: usize,
    },
    Expr(TypedExpr),
    If {
        cond: Box<TypedExpr>,
        then_block: TypedBlock,
        else_block: Option<TypedBlock>,
    },
    Loop {
        label: Option<String>,
        kind: Box<TypedLoopKind>,
        body: TypedBlock,
    },
    Match {
        scrutinee: TypedExpr,
        arms: Vec<TypedMatchArm>,
    },
    Defer(Box<TypedStmt>),
    ErrDefer(Box<TypedStmt>),
    Return(Option<TypedExpr>),
    Break(Option<String>),
    Continue(Option<String>),
    Block(TypedBlock),
    Assert {
        cond: TypedExpr,
        fail_msg: String,
        /// What a compiled program does when `cond` is false, in place of writing `fail_msg`:
        /// calls that say what was compared, ending in one that stops the program. Empty for the
        /// plain message. Code run while compiling always uses `fail_msg`, since these calls are
        /// foreign code there.
        explain: Vec<TypedStmt>,
    },
    /// `panic(msg)` or `unreachable()`: write `text`, then the message and a line end if
    /// there is one, and stop.
    Panic {
        msg: Option<TypedExpr>,
        text: String,
    },
}

#[derive(Debug, Clone)]
pub enum TypedLoopKind {
    Infinite,
    While(TypedExpr),
    Range {
        var: String,
        start: TypedExpr,
        end: TypedExpr,
        /// `end` has a turn too.
        through: bool,
    },
    Each {
        index_var: Option<String>,
        var: String,
        /// `var` is a pointer to the item where it lies, and no copy of it.
        view: bool,
        elem_ty: Ty,
        iterable: TypedExpr,
    },
}

/// One arm of a `match`: its pattern, its guard, and its body, a block for a statement
/// `match` and a value for an expression.
#[derive(Debug, Clone)]
pub struct TypedArm<B> {
    pub pattern: TypedPattern,
    pub guard: Option<TypedExpr>,
    pub body: B,
}

/// An arm of a statement `match`.
pub type TypedMatchArm = TypedArm<TypedBlock>;
/// An arm of a `match` expression.
pub type TypedMatchExprArm = TypedArm<TypedExpr>;

/// A name bound by a pattern: a copy of a part, or for `&name` (`view`) a pointer to it, whose type
/// `ty` then is.
#[derive(Debug, Clone)]
pub struct Binding {
    pub name: String,
    pub ty: Ty,
    pub view: bool,
}

#[derive(Debug, Clone)]
pub enum TypedPattern {
    Wildcard,
    Bind(Binding),
    Int(i64),
    Range {
        start: i64,
        end: i64,
        /// The bounds are a `u64`'s bits and are compared as unsigned numbers.
        unsigned: bool,
    },
    Bool(bool),
    /// `null`, matching a `?T` that holds nothing.
    Null,
    /// A `?T` that holds a value the pattern matches.
    Some(Box<TypedPattern>),
    /// A pointer to what the pattern matches.
    Through(Box<TypedPattern>),
    /// A variant of a choice, or a result: 0 is `ok` and 1 `err`.
    Variant { tag: i64, parts: Vec<TypedPart> },
    /// A record or a tuple, by its fields.
    Parts(Vec<TypedPart>),
    List(Box<TypedList>),
    Held(Box<Held>),
    Or(Vec<TypedPattern>),
}

/// One part of a value: its place among them, its offset, and the pattern it must match.
#[derive(Debug, Clone)]
pub struct TypedPart {
    pub index: usize,
    pub off: usize,
    pub ty: Ty,
    /// A bit field: its lowest bit in the unit at `off`, and its width.
    pub bits: Option<(u8, u8)>,
    pub pattern: TypedPattern,
}

/// Items by their places: the first of them, the last, and what is between.
#[derive(Debug, Clone)]
pub struct TypedList {
    pub elem: Ty,
    /// How many an array has; the length of a slice is read, and a row has none.
    pub len: Option<usize>,
    pub front: Vec<TypedPattern>,
    pub back: Vec<TypedPattern>,
    /// There may be more than the items written, and the name they have if one is given.
    pub rest: Option<Option<Binding>>,
}

/// A part compared by an expression, which reads it by the name `name`.
#[derive(Debug, Clone)]
pub struct Held {
    pub name: String,
    pub ty: Ty,
    pub test: TypedExpr,
    /// The text it is compared with and where in it, for a literal.
    pub text: Option<(String, TextAt)>,
    /// What is left of the text, and its value.
    pub rest: Option<(Binding, TypedExpr)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAt {
    Whole,
    Start,
    End,
}


/// One test of a test program: its name, its function, and the text it expects the program to
/// stop with, if it is declared `expects panic("text")`.
#[derive(Debug, Clone)]
pub struct TestDecl {
    pub name: String,
    pub fn_id: FnId,
    pub expects: Option<String>,
    /// Declared `bench`: it holds a loop over `testing.rounds()`.
    pub bench: bool,
}

/// Where an expression is written, small, since every one says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    line: u32,
    col: u16,
    file: u16,
}

/// Where what the compiler makes itself is: no line is 0.
pub const NOWHERE: Written = Written { line: 0, col: 0, file: 0 };

impl Written {
    /// `span`'s start, or nowhere if it is in a file numbered past what fits.
    pub fn of(span: Span) -> Self {
        let (file, line, col) = span.place();
        u16::try_from(file).map_or(NOWHERE, |file| Written { line, col: u16::try_from(col).unwrap_or(u16::MAX), file })
    }

    pub fn place(self) -> Place {
        (self.file as u32, self.line, self.col as u32)
    }
}

#[derive(Debug, Clone)]
pub struct TypedExpr {
    pub ty: Ty,
    pub kind: TypedExprKind,
    /// Where it is written: a statement may go over several lines, and a call in it is on one.
    pub at: Written,
}

#[derive(Debug, Clone)]
pub enum TypedExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    /// `type_info(T)`: the address of `T`'s read-only description (`std.reflect.TypeInfo`).
    TypeInfo(Ty),
    Char(u8),
    /// `null`: a null pointer, or the empty value of the `?T` that is its type.
    Null,
    /// A `T` where a `?T` is expected: the `?T` holding it.
    OptWrap(Box<TypedExpr>),
    /// Whether a `?T` holds a value: `x != null`.
    OptHas(Box<TypedExpr>),
    /// The value of a `?T` the checker knows holds one (narrowed after a null check).
    OptValue(Box<TypedExpr>),
    Local(String),
    Global(GlobalId),
    FnRef(FnId),
    /// The address of a foreign function, as a value of its `extern fn` type.
    ExternRef(ExternId),
    Unary {
        op: UnaryOp,
        expr: Box<TypedExpr>,
    },
    Binary {
        op: BinaryOp,
        /// The operator was written in its wrapping form (`+%`, `-%`, `*%`).
        wrapping: bool,
        /// The source line, for messages about this operation at run time.
        line: usize,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    Call {
        fn_id: FnId,
        args: Vec<TypedExpr>,
    },
    CallExtern {
        extern_id: ExternId,
        args: Vec<TypedExpr>,
    },
    CallIndirect {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
    },
    MakeInterface {
        data_ptr: Box<TypedExpr>,
        iface_id: InterfaceId,
        method_fn_ids: Vec<FnId>,
    },
    InterfaceCall {
        receiver: Box<TypedExpr>,
        is_ptr_recv: bool,
        iface_id: InterfaceId,
        method_idx: usize,
        args: Vec<TypedExpr>,
    },
    Field {
        base: Box<TypedExpr>,
        offset: usize,
        is_ptr_auto_deref: bool,
    },
    /// A bit field (`r.flags` of `flags: u32:3`), seen only by the checker: an assignment to
    /// one becomes a read, change and write of its unit, and a read becomes shifts of its unit
    /// (`TypedExpr::lower_bit_fields`) before anything is lowered.
    BitField {
        base: Box<TypedExpr>,
        offset: usize,
        is_ptr_auto_deref: bool,
        shift: u8,
        width: u8,
    },
    SlicePtr(Box<TypedExpr>),
    SliceLen(Box<TypedExpr>),
    Index {
        base: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    SliceExpr {
        base: Box<TypedExpr>,
        start: Option<Box<TypedExpr>>,
        end: Option<Box<TypedExpr>>,
    },
    Deref(Box<TypedExpr>),
    AddrOf(Box<TypedExpr>),
    Cast {
        expr: Box<TypedExpr>,
        target_ty: Ty,
    },
    StructLit {
        struct_id: StructId,
        fields: Vec<(usize, TypedExpr)>, // (offset, expr)
    },
    ArrayLit(Vec<TypedExpr>),
    ArrayRepeat {
        val: Box<TypedExpr>,
        len: usize,
    },
    UnionLit {
        union_id: UnionId,
        tag: i64,
        payloads: Vec<(usize, TypedExpr)>, // (offset, expr)
    },
    /// `None` is `ok()`: the success of a `void ! E`, which carries no value.
    Ok(Option<Box<TypedExpr>>),
    Err(Box<TypedExpr>),
    Try(Box<TypedExpr>),
    Catch {
        expr: Box<TypedExpr>,
        err_binding: Option<Box<(String, Ty)>>,
        handler: Box<TypedBlock>,
    },
    IfExpr {
        cond: Box<TypedExpr>,
        then_expr: Box<TypedExpr>,
        else_expr: Box<TypedExpr>,
    },
    MatchExpr {
        scrutinee: Box<TypedExpr>,
        arms: Vec<TypedMatchExprArm>,
    },
    /// A call to `shl`, `shr`, `rotl` or `rotr` in std.bits, which the compiler provides.
    Bits {
        op: BitsOp,
        x: Box<TypedExpr>,
        n: Box<TypedExpr>,
    },
    /// Statements in a scope of their own, then `value`; the block's `defer`s run after
    /// `value` is worked out.
    Block {
        body: Box<TypedBlock>,
        value: Box<TypedExpr>,
    },
    /// The value of a `Block` whose statements always leave: never reached, and of the type the
    /// other branches give.
    Left,
    /// An operation carried by `Instr::Intrinsic` (`crate::builtins::Intrinsic`).
    Intrinsic {
        op: crate::builtins::Intrinsic,
        args: Vec<TypedExpr>,
    },
}

// ---------------------------------------------------------------- distinct types erased
//
// A distinct type (`type Meters = distinct f64`), and whether a pointer is to one thing or into a row
// (`*T`, `^T`), matter only to the checker. Before anything is lowered, every distinct type is replaced
// by its base and every `^T` by a `*T`, so lowering, the optimizer and the compile-time
// interpreter see only the types they always have.

fn erase_ty(ty: &mut Ty) {
    if ty.has_checked_only() {
        *ty = ty.erased();
    }
}

impl TypedExpr {
    /// Whether this is a branch that leaves, on every way through it, and so gives no value.
    pub fn leaves(&self) -> bool {
        match &self.kind {
            TypedExprKind::Left => true,
            TypedExprKind::Block { value, .. } => value.leaves(),
            TypedExprKind::IfExpr { then_expr, else_expr, .. } => then_expr.leaves() && else_expr.leaves(),
            TypedExprKind::MatchExpr { arms, .. } => arms.iter().all(|a| a.body.leaves()),
            _ => false,
        }
    }

    /// Give a branch that leaves the type of the branches beside it.
    pub fn stand_in_for(&mut self, ty: &Ty) {
        self.ty = ty.clone();
        match &mut self.kind {
            TypedExprKind::Block { value, .. } => value.stand_in_for(ty),
            TypedExprKind::IfExpr { then_expr, else_expr, .. } => {
                then_expr.stand_in_for(ty);
                else_expr.stand_in_for(ty);
            }
            TypedExprKind::MatchExpr { arms, .. } => arms.iter_mut().for_each(|a| a.body.stand_in_for(ty)),
            _ => {}
        }
    }
}

impl TypedFn {
    /// Replace every distinct type in the function by its base.
    pub fn erase_distinct(&mut self) {
        for (_, t) in &mut self.params {
            erase_ty(t);
        }
        erase_ty(&mut self.ret);
        self.body.erase_distinct();
    }
}

impl TypedBlock {
    pub fn erase_distinct(&mut self) {
        for s in &mut self.stmts {
            s.erase_distinct();
        }
    }
}

impl TypedStmt {
    pub fn erase_distinct(&mut self) {
        match self {
            TypedStmt::Let { ty, init, .. } => {
                erase_ty(ty);
                init.erase_distinct();
            }
            TypedStmt::LetPattern { pattern, init, .. } => {
                pattern.erase_distinct();
                init.erase_distinct();
            }
            TypedStmt::Assign { target, value, .. } => {
                target.erase_distinct();
                value.erase_distinct();
            }
            TypedStmt::Expr(e) => e.erase_distinct(),
            TypedStmt::Assert { cond, explain, .. } => {
                cond.erase_distinct();
                for s in explain {
                    s.erase_distinct();
                }
            }
            TypedStmt::If { cond, then_block, else_block } => {
                cond.erase_distinct();
                then_block.erase_distinct();
                if let Some(b) = else_block {
                    b.erase_distinct();
                }
            }
            TypedStmt::Loop { kind, body, .. } => {
                match &mut **kind {
                    TypedLoopKind::Infinite => {}
                    TypedLoopKind::While(c) => c.erase_distinct(),
                    TypedLoopKind::Range { start, end, .. } => {
                        start.erase_distinct();
                        end.erase_distinct();
                    }
                    TypedLoopKind::Each { elem_ty, iterable, .. } => {
                        erase_ty(elem_ty);
                        iterable.erase_distinct();
                    }
                }
                body.erase_distinct();
            }
            TypedStmt::Match { scrutinee, arms } => {
                scrutinee.erase_distinct();
                for arm in arms {
                    arm.pattern.erase_distinct();
                    if let Some(g) = &mut arm.guard {
                        g.erase_distinct();
                    }
                    arm.body.erase_distinct();
                }
            }
            TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => s.erase_distinct(),
            TypedStmt::Return(e) => {
                if let Some(e) = e {
                    e.erase_distinct();
                }
            }
            TypedStmt::Break(_) | TypedStmt::Continue(_) => {}
            TypedStmt::Block(b) => b.erase_distinct(),
            TypedStmt::Panic { msg, .. } => {
                if let Some(m) = msg {
                    m.erase_distinct();
                }
            }
        }
    }
}

impl TypedPattern {
    /// Call `f` on this pattern and every one in it, the outer first.
    pub fn each<'p>(&'p self, f: &mut dyn FnMut(&'p TypedPattern)) {
        f(self);
        match self {
            TypedPattern::Some(p) | TypedPattern::Through(p) => p.each(f),
            TypedPattern::Variant { parts, .. } | TypedPattern::Parts(parts) => parts.iter().for_each(|x| x.pattern.each(f)),
            TypedPattern::List(l) => l.front.iter().chain(&l.back).for_each(|p| p.each(f)),
            TypedPattern::Or(all) => all.iter().for_each(|p| p.each(f)),
            _ => {}
        }
    }

    fn each_mut(&mut self, f: &mut dyn FnMut(&mut TypedPattern)) {
        f(self);
        match self {
            TypedPattern::Some(p) | TypedPattern::Through(p) => p.each_mut(f),
            TypedPattern::Variant { parts, .. } | TypedPattern::Parts(parts) => parts.iter_mut().for_each(|x| x.pattern.each_mut(f)),
            TypedPattern::List(l) => l.front.iter_mut().chain(&mut l.back).for_each(|p| p.each_mut(f)),
            TypedPattern::Or(all) => all.iter_mut().for_each(|p| p.each_mut(f)),
            _ => {}
        }
    }

    /// The names the pattern binds, each once, though every alternative has it.
    pub fn bindings(&self) -> Vec<&Binding> {
        let mut out: Vec<&Binding> = Vec::new();
        self.each(&mut |p| {
            let b = match p {
                TypedPattern::Bind(b) => Some(b),
                TypedPattern::List(l) => l.rest.as_ref().and_then(|r| r.as_ref()),
                TypedPattern::Held(h) => h.rest.as_ref().map(|r| &r.0),
                _ => None,
            };
            if let Some(b) = b
                && !out.iter().any(|o| o.name == b.name)
            {
                out.push(b);
            }
        });
        out
    }

    /// Whether it points into what it matches, which must then be matched where it lies.
    pub fn points_in(&self) -> bool {
        match self {
            TypedPattern::Bind(b) => b.view,
            // What is behind a pointer or a slice has its own place.
            TypedPattern::Through(_) => false,
            TypedPattern::List(l) if l.len.is_none() => false,
            TypedPattern::List(l) => matches!(l.rest, Some(Some(_))) || l.front.iter().chain(&l.back).any(|p| p.points_in()),
            TypedPattern::Some(p) => p.points_in(),
            TypedPattern::Variant { parts, .. } | TypedPattern::Parts(parts) => parts.iter().any(|p| p.pattern.points_in()),
            TypedPattern::Or(all) => all.iter().any(|p| p.points_in()),
            _ => false,
        }
    }

    /// The names bound to records, choices and the like that lie behind a pointer or in a slice, and
    /// so in memory that is not what is matched.
    pub fn bound_behind(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.each(&mut |p| {
            let there: &mut dyn Iterator<Item = &TypedPattern> = match p {
                TypedPattern::Through(q) => &mut std::iter::once(&**q),
                TypedPattern::List(l) if l.len.is_none() => &mut l.front.iter().chain(&l.back),
                _ => return,
            };
            out.extend(there.flat_map(|q| q.bindings()).filter(|b| b.ty.is_aggregate() && !b.view).map(|b| b.name.as_str()));
        });
        out
    }

    /// Call `f` on each expression the pattern works out.
    pub fn exprs<'p>(&'p self, f: &mut dyn FnMut(&'p TypedExpr)) {
        self.each(&mut |p| {
            if let TypedPattern::Held(h) = p {
                f(&h.test);
                h.rest.iter().for_each(|r| f(&r.1));
            }
        });
    }

    /// Call `f` on each expression the pattern works out, and not on those inside them.
    pub fn held_mut(&mut self, f: &mut dyn FnMut(&mut TypedExpr)) {
        self.each_mut(&mut |p| {
            if let TypedPattern::Held(h) = p {
                f(&mut h.test);
                h.rest.iter_mut().for_each(|r| f(&mut r.1));
            }
        });
    }

    pub fn exprs_mut(&mut self, f: &mut dyn FnMut(&mut TypedExpr)) {
        self.held_mut(&mut |e| e.exprs_mut(f));
    }

    pub fn erase_distinct(&mut self) {
        self.each_mut(&mut |p| match p {
            TypedPattern::Bind(b) => erase_ty(&mut b.ty),
            TypedPattern::Variant { parts, .. } | TypedPattern::Parts(parts) => parts.iter_mut().for_each(|x| erase_ty(&mut x.ty)),
            TypedPattern::List(l) => {
                erase_ty(&mut l.elem);
                if let Some(Some(b)) = &mut l.rest {
                    erase_ty(&mut b.ty);
                }
            }
            TypedPattern::Held(h) => {
                erase_ty(&mut h.ty);
                h.test.erase_distinct();
                if let Some((b, e)) = &mut h.rest {
                    erase_ty(&mut b.ty);
                    e.erase_distinct();
                }
            }
            _ => {}
        });
    }
}

impl TypedExpr {
    pub fn erase_distinct(&mut self) {
        erase_ty(&mut self.ty);
        use TypedExprKind as K;
        match &mut self.kind {
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_)
            | K::FnRef(_) | K::ExternRef(_) => {}
            K::OptWrap(e) | K::OptHas(e) | K::OptValue(e) | K::SlicePtr(e) | K::SliceLen(e) | K::Deref(e)
            | K::AddrOf(e) | K::Err(e) | K::Try(e) => e.erase_distinct(),
            K::Unary { expr, .. } => expr.erase_distinct(),
            K::Binary { left, right, .. } => {
                left.erase_distinct();
                right.erase_distinct();
            }
            K::Call { args, .. } | K::CallExtern { args, .. } | K::Intrinsic { args, .. } | K::ArrayLit(args) => {
                for a in args {
                    a.erase_distinct();
                }
            }
            K::CallIndirect { callee, args } => {
                callee.erase_distinct();
                for a in args {
                    a.erase_distinct();
                }
            }
            K::MakeInterface { data_ptr, .. } => data_ptr.erase_distinct(),
            K::InterfaceCall { receiver, args, .. } => {
                receiver.erase_distinct();
                for a in args {
                    a.erase_distinct();
                }
            }
            K::Field { base, .. } | K::BitField { base, .. } => base.erase_distinct(),
            K::Index { base, index } => {
                base.erase_distinct();
                index.erase_distinct();
            }
            K::SliceExpr { base, start, end } => {
                base.erase_distinct();
                if let Some(s) = start {
                    s.erase_distinct();
                }
                if let Some(e) = end {
                    e.erase_distinct();
                }
            }
            K::Cast { expr, target_ty } => {
                expr.erase_distinct();
                erase_ty(target_ty);
            }
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => {
                for (_, e) in fields {
                    e.erase_distinct();
                }
            }
            K::ArrayRepeat { val, .. } => val.erase_distinct(),
            K::Ok(e) => {
                if let Some(e) = e {
                    e.erase_distinct();
                }
            }
            K::Catch { expr, err_binding, handler } => {
                expr.erase_distinct();
                if let Some((_, t)) = err_binding.as_deref_mut() {
                    erase_ty(t);
                }
                handler.erase_distinct();
            }
            K::IfExpr { cond, then_expr, else_expr } => {
                cond.erase_distinct();
                then_expr.erase_distinct();
                else_expr.erase_distinct();
            }
            K::MatchExpr { scrutinee, arms } => {
                scrutinee.erase_distinct();
                for arm in arms {
                    arm.pattern.erase_distinct();
                    if let Some(g) = &mut arm.guard {
                        g.erase_distinct();
                    }
                    arm.body.erase_distinct();
                }
            }
            K::Bits { x, n, .. } => {
                x.erase_distinct();
                n.erase_distinct();
            }
            K::Block { body, value } => {
                body.erase_distinct();
                value.erase_distinct();
            }
        }
    }
}

// ---------------------------------------------------------------- every expression, mutably

impl TypedBlock {
    /// Call `f` on every expression in the block, inner ones before the ones holding them.
    pub fn exprs_mut(&mut self, f: &mut dyn FnMut(&mut TypedExpr)) {
        for s in &mut self.stmts {
            s.exprs_mut(f);
        }
    }
}

impl TypedStmt {
    pub fn exprs_mut(&mut self, f: &mut dyn FnMut(&mut TypedExpr)) {
        match self {
            TypedStmt::Let { init, .. } => init.exprs_mut(f),
            TypedStmt::LetPattern { pattern, init, .. } => {
                init.exprs_mut(f);
                pattern.exprs_mut(f);
            }
            TypedStmt::Assign { target, value, .. } => {
                target.exprs_mut(f);
                value.exprs_mut(f);
            }
            TypedStmt::Expr(e) => e.exprs_mut(f),
            TypedStmt::Assert { cond, explain, .. } => {
                cond.exprs_mut(f);
                for s in explain {
                    s.exprs_mut(f);
                }
            }
            TypedStmt::If { cond, then_block, else_block } => {
                cond.exprs_mut(f);
                then_block.exprs_mut(f);
                if let Some(b) = else_block {
                    b.exprs_mut(f);
                }
            }
            TypedStmt::Loop { kind, body, .. } => {
                match &mut **kind {
                    TypedLoopKind::Infinite => {}
                    TypedLoopKind::While(c) => c.exprs_mut(f),
                    TypedLoopKind::Range { start, end, .. } => {
                        start.exprs_mut(f);
                        end.exprs_mut(f);
                    }
                    TypedLoopKind::Each { iterable, .. } => iterable.exprs_mut(f),
                }
                body.exprs_mut(f);
            }
            TypedStmt::Match { scrutinee, arms } => {
                scrutinee.exprs_mut(f);
                for arm in arms {
                    arm.pattern.exprs_mut(f);
                    if let Some(g) = &mut arm.guard {
                        g.exprs_mut(f);
                    }
                    arm.body.exprs_mut(f);
                }
            }
            TypedStmt::Defer(s) | TypedStmt::ErrDefer(s) => s.exprs_mut(f),
            TypedStmt::Return(Some(e)) => e.exprs_mut(f),
            TypedStmt::Panic { msg: Some(m), .. } => m.exprs_mut(f),
            TypedStmt::Block(b) => b.exprs_mut(f),
            TypedStmt::Return(None) | TypedStmt::Panic { msg: None, .. } | TypedStmt::Break(_) | TypedStmt::Continue(_) => {}
        }
    }
}

impl TypedExpr {
    pub fn exprs_mut(&mut self, f: &mut dyn FnMut(&mut TypedExpr)) {
        use TypedExprKind as K;
        match &mut self.kind {
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_)
            | K::FnRef(_) | K::ExternRef(_) => {}
            K::OptWrap(e) | K::OptHas(e) | K::OptValue(e) | K::SlicePtr(e) | K::SliceLen(e) | K::Deref(e)
            | K::AddrOf(e) | K::Err(e) | K::Try(e) => e.exprs_mut(f),
            K::Unary { expr, .. } | K::Cast { expr, .. } => expr.exprs_mut(f),
            K::Binary { left, right, .. } => {
                left.exprs_mut(f);
                right.exprs_mut(f);
            }
            K::Call { args, .. } | K::CallExtern { args, .. } | K::Intrinsic { args, .. } | K::ArrayLit(args) => {
                for a in args {
                    a.exprs_mut(f);
                }
            }
            K::CallIndirect { callee, args } => {
                callee.exprs_mut(f);
                for a in args {
                    a.exprs_mut(f);
                }
            }
            K::MakeInterface { data_ptr, .. } => data_ptr.exprs_mut(f),
            K::InterfaceCall { receiver, args, .. } => {
                receiver.exprs_mut(f);
                for a in args {
                    a.exprs_mut(f);
                }
            }
            K::Field { base, .. } | K::BitField { base, .. } => base.exprs_mut(f),
            K::Index { base, index } => {
                base.exprs_mut(f);
                index.exprs_mut(f);
            }
            K::SliceExpr { base, start, end } => {
                base.exprs_mut(f);
                if let Some(s) = start {
                    s.exprs_mut(f);
                }
                if let Some(e) = end {
                    e.exprs_mut(f);
                }
            }
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => {
                for (_, e) in fields {
                    e.exprs_mut(f);
                }
            }
            K::ArrayRepeat { val, .. } => val.exprs_mut(f),
            K::Ok(Some(e)) => e.exprs_mut(f),
            K::Ok(None) => {}
            K::Catch { expr, handler, .. } => {
                expr.exprs_mut(f);
                handler.exprs_mut(f);
            }
            K::IfExpr { cond, then_expr, else_expr } => {
                cond.exprs_mut(f);
                then_expr.exprs_mut(f);
                else_expr.exprs_mut(f);
            }
            K::MatchExpr { scrutinee, arms } => {
                scrutinee.exprs_mut(f);
                for arm in arms {
                    arm.pattern.exprs_mut(f);
                    if let Some(g) = &mut arm.guard {
                        g.exprs_mut(f);
                    }
                    arm.body.exprs_mut(f);
                }
            }
            K::Bits { x, n, .. } => {
                x.exprs_mut(f);
                n.exprs_mut(f);
            }
            K::Block { body, value } => {
                body.exprs_mut(f);
                value.exprs_mut(f);
            }
        }
        f(self);
    }
}

// ---------------------------------------------------------------- bit fields

/// The width in bits of the unit a bit field of type `ty` is held in (a `bool` in a byte).
pub fn bit_unit_bits(ty: &Ty) -> u32 {
    match ty.base() {
        Ty::Bool | Ty::I8 | Ty::U8 => 8,
        Ty::I16 | Ty::U16 => 16,
        Ty::I32 | Ty::U32 => 32,
        _ => 64,
    }
}

/// The type of the unit a bit field of type `ty` is held in.
pub fn bit_unit_ty(ty: &Ty) -> Ty {
    if *ty.base() == Ty::Bool { Ty::U8 } else { ty.clone() }
}

/// An integer of type `ty` with the given bits, sign-extended from the type's width when the
/// type is signed, as an `Int` holds it.
pub fn bit_literal(ty: &Ty, bits: u64) -> TypedExpr {
    let width = bit_unit_bits(ty);
    let v = if width == 64 {
        bits as i64
    } else if ty.is_signed() {
        ((bits << (64 - width)) as i64) >> (64 - width)
    } else {
        (bits & ((1u64 << width) - 1)) as i64
    };
    TypedExpr { ty: ty.clone(), kind: TypedExprKind::Int(v), at: NOWHERE }
}

pub fn bit_binary(op: BinaryOp, left: TypedExpr, right: TypedExpr) -> TypedExpr {
    let ty = if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::And | BinaryOp::Or) {
        Ty::Bool
    } else {
        left.ty.clone()
    };
    TypedExpr {
        ty,
        kind: TypedExprKind::Binary { op, wrapping: false, line: 0, left: Box::new(left), right: Box::new(right) },
        at: NOWHERE,
    }
}

/// The value of a bit field whose unit is `unit` (of the unit type): shifted down and masked,
/// or, for a signed type, shifted to the top and back down so that its sign spreads.
pub fn bit_field_value(unit: TypedExpr, ty: &Ty, shift: u8, width: u8) -> TypedExpr {
    let total = bit_unit_bits(ty);
    let unit_ty = unit.ty.clone();
    let (shift, width) = (shift as u32, width as u32);
    let amount = |n: u32| bit_literal(&unit_ty, n as u64);
    let value = if ty.is_signed() {
        let up = total - shift - width;
        let raised = if up > 0 { bit_binary(BinaryOp::Shl, unit, amount(up)) } else { unit };
        if total - width > 0 { bit_binary(BinaryOp::Shr, raised, amount(total - width)) } else { raised }
    } else {
        let lowered = if shift > 0 { bit_binary(BinaryOp::Shr, unit, amount(shift)) } else { unit };
        if width < total {
            bit_binary(BinaryOp::BitAnd, lowered, bit_literal(&unit_ty, (1u64 << width) - 1))
        } else {
            lowered
        }
    };
    if *ty.base() == Ty::Bool {
        bit_binary(BinaryOp::Ne, value, bit_literal(&unit_ty, 0))
    } else {
        value
    }
}

impl TypedExpr {
    /// Whether working this out only reads: it calls nothing and runs no statement, so nothing
    /// read before it can have changed after it.
    pub fn only_reads(&self) -> bool {
        use TypedExprKind as K;
        match &self.kind {
            K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::Local(_) | K::Global(_)
            | K::FnRef(_) | K::ExternRef(_) => true,
            K::OptWrap(e) | K::OptHas(e) | K::OptValue(e) | K::SlicePtr(e) | K::SliceLen(e) | K::Deref(e) | K::AddrOf(e)
            | K::Unary { expr: e, .. } | K::Cast { expr: e, .. } | K::Field { base: e, .. } | K::BitField { base: e, .. }
            | K::ArrayRepeat { val: e, .. } => e.only_reads(),
            K::Binary { left: a, right: b, .. } | K::Index { base: a, index: b } | K::Bits { x: a, n: b, .. } => a.only_reads() && b.only_reads(),
            K::ArrayLit(items) => items.iter().all(Self::only_reads),
            K::StructLit { fields, .. } | K::UnionLit { payloads: fields, .. } => fields.iter().all(|(_, e)| e.only_reads()),
            _ => false,
        }
    }

    /// Whether this is `[]`, a slice of nothing: the checker makes it from a number as an address, one that is no
    /// item's and that nothing reads by, which is no cast of the program's.
    pub fn is_empty_slice(&self) -> bool {
        let TypedExprKind::SliceExpr { base, start: Some(start), end: Some(end) } = &self.kind else { return false };
        matches!(&base.kind, TypedExprKind::Cast { expr, .. } if matches!(expr.kind, TypedExprKind::Int(_)))
            && matches!((&start.kind, &end.kind), (TypedExprKind::Int(0), TypedExprKind::Int(0)))
    }

    /// Whether this names storage that something else can write to, rather than a value made here.
    pub fn is_place(&self) -> bool {
        use TypedExprKind as K;
        match &self.kind {
            K::Local(_) | K::Global(_) | K::Deref(_) => true,
            K::Field { base, is_ptr_auto_deref, .. } | K::BitField { base, is_ptr_auto_deref, .. } => *is_ptr_auto_deref || base.is_place(),
            K::Index { base, .. } => matches!(base.ty.base(), Ty::Ptr(_) | Ty::Row(_) | Ty::Slice(_)) || base.is_place(),
            K::OptValue(e) => e.is_place(),
            _ => false,
        }
    }

    /// Leave in it no type and no read that only the checker knows, before it is run or lowered.
    pub fn made_ready(&mut self) {
        self.lower_bit_fields();
        self.erase_distinct();
    }

    /// Rewrite every bit field read into shifts of its unit.
    pub fn lower_bit_fields(&mut self) {
        self.exprs_mut(&mut |e| {
            if let TypedExprKind::BitField { .. } = e.kind {
                let TypedExprKind::BitField { base, offset, is_ptr_auto_deref, shift, width } =
                    std::mem::replace(&mut e.kind, TypedExprKind::Null)
                else {
                    unreachable!()
                };
                let unit = TypedExpr {
                    ty: bit_unit_ty(&e.ty),
                    kind: TypedExprKind::Field { base, offset, is_ptr_auto_deref },
                    at: NOWHERE,
                };
                *e = bit_field_value(unit, &e.ty, shift, width);
            }
        });
    }
}

impl TypedFn {
    pub fn lower_bit_fields(&mut self) {
        self.body.exprs_mut(&mut |e| {
            if matches!(e.kind, TypedExprKind::BitField { .. }) {
                e.lower_bit_fields();
            }
        });
    }
}
