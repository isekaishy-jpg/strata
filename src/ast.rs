use crate::diag::Span;

/// A program's text for a message or a path: a string from the source holds one `char` per byte
/// (`é` is two), and this is what those bytes say.
pub fn text_said(held: &str) -> String {
    let bytes: Vec<u8> = held.chars().map(|c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[derive(Debug, Clone)]
pub struct ModuleAst {
    pub items: Vec<Item>,
    /// `snode name { ... }` declarations. Member functions are flattened into `items`
    /// (contiguously, in source order) and point back here via `Item::snode`.
    pub snodes: Vec<SnodeDecl>,
    /// `extern "dll" conv { ... }` blocks. Their declarations are flattened into `items`
    /// (contiguously, in source order); the block is kept so the formatter can print it back.
    pub extern_blocks: Vec<ExternBlockDecl>,
    /// The path in each `embed("path")`, for the loader to read the file.
    pub embeds: Vec<(String, Span)>,
}

/// A group of foreign function declarations sharing one library and calling convention.
#[derive(Debug, Clone)]
pub struct ExternBlockDecl {
    pub dll: String,
    pub conv: CallConv,
    pub span: Span,
    pub members: std::ops::Range<usize>,
}

/// The calling convention of a function or a function-pointer type: how arguments and
/// results travel between caller and callee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CallConv {
    /// Strata's own convention. Internal: the compiler is free to change it.
    #[default]
    Strata,
    /// The platform's C convention (`extern`); the Windows x64 convention on Windows.
    C,
    /// The Windows x64 convention on any target (`extern win64`).
    Win64,
    /// The Windows x64 convention with the C++ member-function rule for results (`extern com`):
    /// COM and C++ methods return every record through a hidden pointer after `this`.
    Com,
}

impl CallConv {
    /// The convention's name after `extern`; empty for the platform C convention.
    pub fn name(self) -> &'static str {
        match self {
            CallConv::Strata | CallConv::C => "",
            CallConv::Win64 => "win64",
            CallConv::Com => "com",
        }
    }

    /// The source text before `fn`: nothing, `extern `, `extern win64 ` or `extern com `.
    pub fn prefix(self) -> &'static str {
        match self {
            CallConv::Strata => "",
            CallConv::C => "extern ",
            CallConv::Win64 => "extern win64 ",
            CallConv::Com => "extern com ",
        }
    }

    pub fn is_foreign(self) -> bool {
        self != CallConv::Strata
    }
}

/// A named group of functions at one position in the module's declaration order.
#[derive(Debug, Clone)]
pub struct SnodeDecl {
    pub name: String,
    pub name_span: Span,
    pub span: Span,
    pub members: std::ops::Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Local, // private to this module (default)
    Up,    // lifted one stratum upward to direct importers
}

#[derive(Debug, Clone)]
pub struct Item {
    pub vis: Visibility,
    pub kind: ItemKind,
    pub span: Span,
    /// Index into `ModuleAst::snodes` when this item is a member of an `snode` block.
    pub snode: Option<usize>,
    /// Written `test fn ...`, `test use ...` and so on: part of the file's tests, built only in
    /// the file's own test build (REFERENCE.md §11).
    pub test_only: bool,
}

impl ModuleAst {
    /// The module with only the items `keep` takes, its `snode` and extern blocks renumbered to
    /// match. Their members must all be kept, or all dropped.
    pub fn keep_items(self, keep: impl Fn(&Item) -> bool) -> ModuleAst {
        let mut kept_before = Vec::with_capacity(self.items.len() + 1);
        let mut items = Vec::new();
        for item in self.items {
            kept_before.push(items.len());
            if keep(&item) {
                items.push(item);
            }
        }
        kept_before.push(items.len());
        let renumber = |r: &std::ops::Range<usize>| kept_before[r.start]..kept_before[r.end];
        let snodes = self.snodes.into_iter().map(|s| SnodeDecl { members: renumber(&s.members), ..s }).collect();
        let extern_blocks = self
            .extern_blocks
            .into_iter()
            .map(|b| ExternBlockDecl { members: renumber(&b.members), ..b })
            .collect();
        ModuleAst { items, snodes, extern_blocks, embeds: self.embeds }
    }

    /// Whether the item belongs to the file's tests: a `test "..."` or `bench "..."` block, or an item
    /// marked `test`.
    pub fn is_test_item(item: &Item) -> bool {
        item.test_only || matches!(item.kind, ItemKind::TestDef { .. })
    }
}

#[derive(Debug, Clone)]
pub enum ItemKind {
    /// `use a.b` or `up use a.b.Sym` (re-lifting a symbol upward)
    Use {
        path: Vec<String>,
        alias: Option<String>,
    },
    /// `extern "kernel32.dll" fn ExitProcess(code: u32)`, or `extern "x.dll" win64 fn ...`
    ExternFn {
        dll: String,
        name: String,
        params: Vec<Param>,
        variadic: bool,
        ret: Option<TypeExpr>,
        conv: CallConv,
    },
    /// `extern "python3.dll" var _Py_NoneStruct: PyObject`: a variable a DLL exports, or one
    /// defined in another object file (`extern "obj" var ...`)
    ExternVar {
        dll: String,
        name: String,
        ty: TypeExpr,
    },
    /// `type Foo[T: Bound] = ...`
    TypeDef {
        name: String,
        type_params: Vec<TypeParam>,
        body: TypeDefBody,
    },
    /// `fn foo[T: Bound](a: T) -> T { ... }`, or `extern fn foo(...)` for a function
    /// compiled in a foreign calling convention
    FnDef {
        name: String,
        type_params: Vec<TypeParam>,
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Block,
        conv: CallConv,
    },
    /// Module-level `let` or `var` global
    Global {
        mutable: bool,
        /// `threadlocal var`: each thread has its own copy, starting from the initializer.
        thread_local: bool,
        name: String,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    /// Unit test block: `test "name" { ... }`, or `test "name" expects panic("text") { ... }` for a
    /// test that passes only if it stops the program with a message containing `text`. With `bench`,
    /// `bench "name" { ... }`: what its loop over `testing.rounds()` does is timed by `strata bench`.
    TestDef {
        name: String,
        expects: Option<String>,
        bench: bool,
        body: Block,
    },
    /// `assert(cond)` at module level: checked when compiling.
    Assert {
        cond: Expr,
    },
}

/// A value parameter's argument that is more than a number or a name.
pub const NOT_WORKED_OUT_IN_BRACKETS: &str = "a value in these brackets is a number, `true`, `false` or a constant's name: name this one with a `let` first";

#[derive(Debug, Clone)]
pub struct TypeParam {
    pub name: String,
    pub span: Span,
    pub bounds: Vec<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    /// Whether `self` is written before the parameters. It says nothing: every method has one.
    pub names_self: bool,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeDefBody {
    Struct { layout: RecordLayout, fields: Vec<FieldDef> },
    /// A choice, and the integer type its variants' values are held in when one is written
    /// (`type Kind: u32 = | A = 1 | B = 7`).
    Union(Vec<VariantDef>, Option<TypeExpr>),
    Interface(Vec<InterfaceMethod>),
    Alias(TypeExpr),
    /// `type Meters = distinct f64`: a new type with the base's representation and operators.
    Distinct(TypeExpr),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RecordLayout {
    pub pack: Option<usize>,
    pub overlay: bool,
    /// `align(N)`: the record's alignment is at least N bytes, as a C `alignas(N)` or Windows
    /// `DECLSPEC_ALIGN(N)` makes it.
    pub align: Option<usize>,
}

impl RecordLayout {
    pub fn prefix(self) -> String {
        let mut prefix = match self.align {
            None => String::new(),
            Some(n) => format!("align({n}) "),
        };
        prefix.push_str(&match self.pack {
            None => String::new(),
            Some(1) => "packed ".to_string(),
            Some(n) => format!("packed({n}) "),
        });
        if self.overlay { prefix.push_str("union "); }
        prefix
    }
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: String,
    pub ty: TypeExpr,
    /// `flags: u32:3`: a bit field this many bits wide, in a unit of its type (`SPEC.md`).
    pub bits: Option<u32>,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub payload: Vec<TypeExpr>,
    pub span: Span,
    /// `A = 1`: the variant's value, for a choice whose variants carry nothing.
    pub value: Option<i128>,
    /// `A = "a"`: the text the variant is spelled by outside the program, a `char` for each byte.
    pub text: Option<String>,
    /// Where what follows the `=` is written: the one, the other, or both (`A = (1, "a")`).
    pub given_span: Option<Span>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeExprKind {
    Named {
        module: Option<String>,
        name: String,
        args: Vec<TypeExpr>,
    },
    Ptr(Box<TypeExpr>),
    /// `^T`: a pointer into a row of `T`s.
    Row(Box<TypeExpr>),
    /// `?T`: a `T`, or nothing (`null`).
    Optional(Box<TypeExpr>),
    Slice(Box<TypeExpr>),
    Array {
        len: ArrayLen,
        elem: Box<TypeExpr>,
    },
    ErrorUnion {
        ok: Box<TypeExpr>,
        err: Box<TypeExpr>,
    },
    /// `fn(A) -> R`, `extern fn(A, ...) -> R`, `extern com fn(...)`
    Fn {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
        conv: CallConv,
        variadic: bool,
    },
    Tuple(Vec<TypeExpr>),
    /// A value written among type arguments for a value generic parameter: `64` in
    /// `Ring[i64, 64]`, `-1` or `true`. A constant or another value parameter is written by
    /// name, which parses as a `Named` type.
    Value(Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum ArrayLen {
    Lit(usize),
    Expr(Box<Expr>),
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

// A statement and an expression take the room of their largest kind, and a program is made of them:
// what is large and in few of them is behind a `Box`.
#[derive(Debug, Clone)]
pub enum StmtKind {
    Let {
        mutable: bool,
        name: String,
        ty: Option<Box<TypeExpr>>,
        init: Expr,
    },
    /// `let (a, b) = pair`, `let Rect { w, h, .. } = frame`: any pattern that cannot fail.
    LetPattern {
        mutable: bool,
        pattern: Box<Pattern>,
        init: Expr,
    },
    Assign {
        target: Box<Expr>,
        op: AssignOp,
        value: Expr,
    },
    Expr(Expr),
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<ElseBranch>>,
    },
    Loop {
        label: Option<String>,
        kind: Box<LoopKind>,
        body: Block,
    },
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
    },
    Defer(Box<Stmt>),
    /// `errdefer`: run only when the function returns an error.
    ErrDefer(Box<Stmt>),
    Return(Option<Expr>),
    Break(Option<String>),
    Continue(Option<String>),
    Block(Block),
    /// `assert(cond)`, or `assert(cond, "format {}", args...)` with a message in `std.fmt`'s form.
    Assert {
        cond: Expr,
        /// The message's format string and arguments; empty for none.
        message: Vec<Expr>,
        /// The condition as written, and the source offset it starts at, so a failure can show
        /// it and the text of its parts; `None` when the parser was given no source.
        written: Option<Box<(String, usize)>>,
    },
    /// `panic(msg)`, or `unreachable()` with no message.
    Panic {
        msg: Option<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    ShlAssign,
    ShrAssign,
    /// `+%=`, `-%=` and `*%=`: the wrapping forms of `+=`, `-=` and `*=`.
    AddWrapAssign,
    SubWrapAssign,
    MulWrapAssign,
}

// `ElseBranch` already sits behind a `Box` in `Stmt::If`, so boxing `ElseIf` too would only add a
// second allocation per `else if`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ElseBranch {
    Block(Block),
    ElseIf(Stmt),
}

// Always behind a `Box` in `Stmt::Loop`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum LoopKind {
    Infinite,
    While(Expr),
    Range {
        var: String,
        start: Expr,
        end: Expr,
        /// `a..=b`: `end` has a turn too.
        through: bool,
    },
    Each {
        index_var: Option<String>,
        var: String,
        /// `loop &x in xs`: `x` points to the item where it lies.
        view: bool,
        /// `loop try x in it`: a failure to give the next item leaves the function.
        tried: bool,
        iterable: Expr,
    },
}

impl LoopKind {
    /// The names it gives its body.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        let (index, item) = match self {
            LoopKind::Infinite | LoopKind::While(_) => (None, None),
            LoopKind::Range { var, .. } => (None, Some(var)),
            LoopKind::Each { index_var, var, .. } => (index_var.as_ref(), Some(var)),
        };
        index.into_iter().chain(item)
    }
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    /// A number or a character, and where it is written, for the formatter to keep its
    /// spelling (`'+'`, `0x80`).
    Int(i128, Span),
    Range {
        start: i128,
        end: i128,
        /// Where each bound is written.
        start_span: Span,
        end_span: Span,
    },
    Bool(bool),
    /// `null`, in a `match` on a `?T`.
    Null,
    /// `Circle(r)`, `Shape.Empty`, `keys.SPACE`, `x`: a variant and a pattern for each of its
    /// values, a constant, or a name to bind. Which of them a name is, the checker says.
    Named {
        path: Vec<String>, // ["Shape", "Circle"] or ["Circle"]
        args: Vec<Pattern>,
        span: Span,
    },
    /// `` `limit` ``: whatever is equal to the value that name has.
    Equal(String, Span),
    /// `&name`: a pointer to the part where it lies.
    View(String, Span),
    /// A whole text.
    Text(String, Span),
    /// `"GET " ..path`, `..stem ".str"`: a text and what is left before or after it.
    TextAnd {
        text: String,
        text_span: Span,
        /// The rest stands before the text, which is then the end.
        ends: bool,
        rest: Rest,
    },
    /// `ok(v)`, `ok()`.
    Ok(Option<Box<Pattern>>, Span),
    Err(Box<Pattern>, Span),
    Tuple(Vec<Pattern>, Span),
    /// `P { x: a, y, .. }`.
    Record {
        ty: TypeExpr,
        fields: Vec<FieldPattern>,
        /// Written with `..`, for the fields not named.
        open: bool,
    },
    /// `[a, b]`, `[first, ..rest]`, `[.., last]`.
    List {
        front: Vec<Pattern>,
        rest: Option<Rest>,
        back: Vec<Pattern>,
        span: Span,
    },
    Or(Vec<Pattern>),
}

#[derive(Debug, Clone)]
pub struct FieldPattern {
    pub name: String,
    pub pattern: Pattern,
    /// Written by the field's name alone, which is then the name bound.
    pub short: bool,
    pub span: Span,
}

/// The rest of a text or a row of items in a pattern: `..`, `..name` or `^name`.
#[derive(Debug, Clone)]
pub struct Rest {
    pub kind: RestKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RestKind {
    Skipped,
    /// A slice of it, or a text of a text.
    Slice(String),
    /// A row from there on.
    Row(String),
}

impl Pattern {
    /// Call `f` on each name it binds. (One with a capital is a variant's or a constant's.)
    pub fn each_name(&self, f: &mut dyn FnMut(&str)) {
        match self {
            Pattern::Named { path, args, .. } if args.is_empty() && path.len() == 1 => {
                if !path[0].starts_with(|c: char| c.is_ascii_uppercase()) {
                    f(&path[0]);
                }
            }
            Pattern::Named { args: parts, .. } | Pattern::Tuple(parts, _) | Pattern::Or(parts) => parts.iter().for_each(|p| p.each_name(f)),
            Pattern::View(name, _) => f(name),
            Pattern::Ok(Some(p), _) | Pattern::Err(p, _) => p.each_name(f),
            Pattern::Record { fields, .. } => fields.iter().for_each(|field| field.pattern.each_name(f)),
            Pattern::List { front, rest, back, .. } => {
                front.iter().chain(back).for_each(|p| p.each_name(f));
                if let Some(Rest { kind: RestKind::Slice(name) | RestKind::Row(name), .. }) = rest {
                    f(name);
                }
            }
            Pattern::TextAnd { rest: Rest { kind: RestKind::Slice(name) | RestKind::Row(name), .. }, .. } => f(name),
            Pattern::Wildcard
            | Pattern::Int(..)
            | Pattern::Range { .. }
            | Pattern::Bool(_)
            | Pattern::Null
            | Pattern::Equal(..)
            | Pattern::Text(..)
            | Pattern::TextAnd { .. }
            | Pattern::Ok(None, _) => {}
        }
    }

    /// Whether some part of it is bound as `&name`.
    pub fn has_view(&self) -> bool {
        match self {
            Pattern::View(..) => true,
            Pattern::Named { args, .. } => args.iter().any(|p| p.has_view()),
            Pattern::Ok(Some(p), _) | Pattern::Err(p, _) => p.has_view(),
            Pattern::Tuple(all, _) | Pattern::Or(all) => all.iter().any(|p| p.has_view()),
            Pattern::Record { fields, .. } => fields.iter().any(|f| f.pattern.has_view()),
            // A rest with a name points into an array, and says nothing of a slice's variable.
            Pattern::List { front, rest, back, .. } => {
                rest.as_ref().is_some_and(|r| r.kind != RestKind::Skipped) || front.iter().chain(back).any(|p| p.has_view())
            }
            _ => false,
        }
    }

    /// Where the pattern is written, for one that says.
    pub fn span(&self) -> Option<Span> {
        match self {
            Pattern::Int(_, s) | Pattern::Equal(_, s) | Pattern::View(_, s) | Pattern::Text(_, s) => Some(*s),
            Pattern::Ok(_, s) | Pattern::Err(_, s) | Pattern::Tuple(_, s) => Some(*s),
            Pattern::Named { span, .. } | Pattern::List { span, .. } => Some(*span),
            Pattern::Range { start_span, end_span, .. } => Some(start_span.merge(*end_span)),
            Pattern::TextAnd { text_span, rest, ends, .. } => Some(if *ends { rest.span.merge(*text_span) } else { text_span.merge(rest.span) }),
            Pattern::Record { ty, .. } => Some(ty.span),
            Pattern::Or(all) => all.first().and_then(|p| p.span()),
            Pattern::Wildcard | Pattern::Bool(_) | Pattern::Null => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MatchExprArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    /// A decimal literal above the signed 64-bit range. Only a `u64` can hold it.
    UInt(u64),
    Float(crate::lexer::Real),
    Bool(bool),
    Str(String),
    Char(u8),
    Null,
    Ident(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        /// Written `+%`, `-%` or `*%`: the result is meant to wrap round on overflow.
        wrapping: bool,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    Field {
        base: Box<Expr>,
        name: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// A generic function given its type arguments, as a value: `f[A, B]`, `f[*u8]` (M323). A
    /// single name or value in brackets is read as an `Index`, which the checker takes for type
    /// arguments when what it follows is a generic function.
    Instantiate {
        base: Box<Expr>,
        type_args: Vec<TypeExpr>,
    },
    SliceExpr {
        base: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    Deref(Box<Expr>),
    AddrOf(Box<Expr>),
    /// `^a[i]`: the row that starts at an item.
    RowAt(Box<Expr>),
    /// `$make()`, `$(a + b)`: worked out when compiling and fixed into the program.
    Fixed(Box<Expr>),
    Cast {
        expr: Box<Expr>,
        ty: Box<TypeExpr>,
    },
    /// A built-in (`crate::builtins`): `sizeof(T)`, `offsetof(S, f)`, `field_name(S, i)`,
    /// `debug_build()`. `ty` is the type of one that takes a type, `field` the field name
    /// `offsetof` takes, and `args` the values.
    Builtin {
        op: crate::builtins::Builtin,
        ty: Option<Box<TypeExpr>>,
        field: Option<String>,
        args: Vec<Expr>,
    },
    StructLit {
        /// The record's name, a `Named` type.
        ty: Box<TypeExpr>,
        fields: Vec<(String, Expr)>,
    },
    ArrayLit(Vec<Expr>),
    ArrayRepeat {
        val: Box<Expr>,
        count: Box<Expr>,
    },
    TupleLit(Vec<Expr>),
    /// `ok(value)`, or `ok()` for the success of a `void ! E`.
    Ok(Option<Box<Expr>>),
    Err(Box<Expr>),
    Try(Box<Expr>),
    Catch {
        expr: Box<Expr>,
        err_binding: Option<String>,
        handler: Box<Block>,
    },
    IfExpr {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    MatchExpr {
        scrutinee: Box<Expr>,
        arms: Vec<MatchExprArm>,
    },
    /// A branch of an `if` or `match` expression written as a block: statements, then the
    /// value of the last line. A branch of one expression is that expression, not a `Block`.
    /// One that leaves instead ends in the statement that does, and its value is `Left`.
    Block {
        stmts: Vec<Stmt>,
        value: Box<Expr>,
    },
    /// Where a branch would give its value, had the statement before not left. Only the value
    /// of a `Block`.
    Left,
    FnLit {
        params: Vec<Param>,
        ret: Option<Box<TypeExpr>>,
        body: Box<Block>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    /// Rotations, which have no syntax of their own: the compiler makes them from
    /// `bits.rotl` and `bits.rotr` (std.bits). The amount is taken modulo the width; a 32-bit
    /// rotation works on the low 32 bits and leaves the rest 0.
    Rotl64,
    Rotr64,
    Rotl32,
    Rotr32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typed_ast::{TypedExpr, TypedStmt};

    /// What a build holds is mostly these. A kind that makes one larger belongs behind a `Box`.
    #[test]
    fn nodes_stay_small() {
        let sizes = [size_of::<Span>(), size_of::<Expr>(), size_of::<Stmt>(), size_of::<TypedExpr>(), size_of::<TypedStmt>()];
        let most = [20, 88, 152, 104, 176];
        assert!(sizes.iter().zip(most).all(|(&size, most)| size <= most), "{sizes:?} bytes, and at the most {most:?}");
    }
}
