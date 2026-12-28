//! The compiler's built-ins, in one table.
//!
//! A built-in is written as a call: `sizeof(T)`, `bits.rotl(x, 3)`, `atomic.load(p, atomic.Order.Acquire)`. Each
//! entry in [`TABLE`] gives its name, where it is seen, what goes between its parentheses,
//! its signature when it takes values, and what it is. The parser, the type checker, the
//! formatter, the IR lowering and editor completion all read this table, so a new built-in
//! is an entry here; one that needs a new machine instruction is also an [`Intrinsic`],
//! emitted in `codegen/emit.rs`.

use crate::ast::BinaryOp;
use crate::ir::{IrTy, MathOp};
use crate::typed_ast::BitsOp;

/// What a built-in is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// `panic(message)`: a statement that stops the program with the message, the file and
    /// the line.
    Panic,
    /// `unreachable()`: a statement marking a path that never runs; it stops the program with
    /// the file and the line if it does.
    Unreachable,
    /// `sizeof(T)`: a constant.
    Sizeof,
    /// `alignof(T)`: a constant.
    Alignof,
    /// `offsetof(S, field)`: a constant.
    Offsetof,
    /// A `std.fmt` call with a format checked when compiling: `fmt.print("n = {}", n)`.
    /// `type_info(T)`: a `*reflect.TypeInfo`, a read-only description of `T` built when
    /// compiling.
    TypeInfo,
    /// `assert(cond)`: a statement, at the start of one or at module level.
    Assert,
    /// An operation carried by `Instr::Intrinsic`.
    Intrinsic(Intrinsic),
    /// A `std.bits` function the compiler provides.
    Bits(BitsOp),
    /// A `std.atomic` function the compiler provides.
    Atomic(AtomicFn),
    /// A `std.cpu` function the compiler provides.
    Cpu(CpuFn),
    /// `embed("path")`: a file's contents, as a text literal of them.
    Embed,
    /// `testing.keep(&x)`.
    Keep,
    /// `testing.rounds()`, which a bench loops over.
    Rounds,
}

/// A `std.cpu` function: each one processor instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuFn {
    /// `cpuid`, into a record of the four registers.
    Cpuid,
    /// `xgetbv` of register 0: which register state the system saves.
    Xcr0,
    /// `rdtsc`.
    Cycles,
    /// `prefetcht0`.
    Prefetch,
}

/// A `std.atomic` function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicFn {
    Load,
    Store,
    Exchange,
    CompareExchange,
    Fetch(AtomicRmw),
    Fence,
    SpinHint,
}

/// The arithmetic of an atomic read-modify-write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicRmw {
    Add,
    Sub,
    And,
    Or,
    Xor,
}

impl Builtin {
    /// True for a built-in whose value is a number measured from a type: `sizeof`,
    /// `alignof`, `offsetof`, `field_count`, `field_offset`, `field_size`.
    pub fn measures_a_type(self) -> bool {
        matches!(
            self,
            Builtin::Sizeof | Builtin::Alignof | Builtin::Offsetof
        )
    }
}

/// The memory order an atomic operation asks for (`std.atomic.Order`), as the program wrote it.
/// x86 gives every atomic load acquire and every store release order, so code generation needs
/// only whether one is sequentially consistent; the IR keeps the order whole, for a processor
/// that orders less, and for tools that check what the program asked for (rails' `threads`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemOrder {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

impl MemOrder {
    /// The order of `atomic.Order`'s variant number `n`.
    pub fn from_index(n: i64) -> MemOrder {
        match n {
            1 => MemOrder::Acquire,
            2 => MemOrder::Release,
            3 => MemOrder::AcqRel,
            4 => MemOrder::SeqCst,
            _ => MemOrder::Relaxed,
        }
    }

    /// Whether it orders the accesses after it after the release it reads from.
    pub fn acquires(self) -> bool {
        matches!(self, MemOrder::Acquire | MemOrder::AcqRel | MemOrder::SeqCst)
    }

    /// Whether it orders the accesses before it before an acquire that reads it.
    pub fn releases(self) -> bool {
        matches!(self, MemOrder::Release | MemOrder::AcqRel | MemOrder::SeqCst)
    }
}

/// An operation carried by one IR instruction, `Instr::Intrinsic`, which the optimizer
/// treats as reading and writing memory it cannot see: it is never moved past another
/// access, folded or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intrinsic {
    /// Read the `bytes`-byte value at `args[0]` in one access, extended by its sign or zeros.
    AtomicLoad { bytes: u8, signed: bool, order: MemOrder },
    /// Write `args[1]` to the `bytes` bytes at `args[0]` in one access; with `xchg` for a
    /// sequentially consistent store, which also orders it before later loads.
    AtomicStore { bytes: u8, order: MemOrder },
    /// `xchg`: write `args[1]` at `args[0]` and give the value it held.
    AtomicXchg { bytes: u8, signed: bool, order: MemOrder },
    /// `lock cmpxchg`: store `args[2]` at `args[0]` if it holds `args[1]`, and give the value
    /// it held.
    AtomicCas { bytes: u8, signed: bool, order: MemOrder },
    /// Combine `args[1]` into the value at `args[0]` (`lock xadd` for adding and subtracting, a
    /// `lock cmpxchg` loop otherwise) and give the value it held.
    AtomicFetch { op: AtomicRmw, bytes: u8, signed: bool, order: MemOrder },
    /// A fence: a locked instruction for a sequentially consistent one; otherwise only the compiler's, as
    /// x86 orders loads and stores as the others ask.
    Fence { order: MemOrder },
    /// `pause`, in a spin-wait loop.
    SpinHint,
    /// `cpuid` of leaf `args[0]` and subleaf `args[1]`, its EAX, EBX, ECX and EDX written as
    /// four `u32` at `args[2]`.
    Cpuid,
    /// `xgetbv` with ECX 0: the processor state the system saves (XCR0).
    Xcr0,
    /// `rdtsc`: the time-stamp counter.
    Cycles,
    /// `prefetcht0 [args[0]]`: a hint to bring the line into every cache level. It reads and
    /// writes nothing a program can see, so it orders no memory access.
    Prefetch,
    /// The value at `args[0]` is taken as used and as perhaps changed, with whatever else is in
    /// memory: no code, and nothing the optimizer sees through (`testing.keep`). With no argument it
    /// is `testing.rounds()` in a checked loop over it, which nothing lowers.
    Keep,
    /// The number, `bool` or pointer `args[0]`, which the optimizer cannot tell is the same. Without a
    /// result it is only taken as used. A copy between registers at most. Made by the checker, for
    /// what a bench times.
    Same,
    /// `debug_build()`: true in a `--debug` build. Lowered to a constant, so a check under
    /// `if debug_build()` costs nothing in other builds.
    DebugBuild,
    /// Whether the code around it is lowered with a `--debug` build's checks: that build's, and
    /// a constant's in every build. Only as an `if`'s condition, which lowering answers. Made by
    /// the checker, around a check of its own.
    Checked,
    /// A check a `--debug` build makes failed: stop with the message of `args[1]` bytes at
    /// `args[0]`. Made only when lowering for the compile-time interpreter, which reports it;
    /// never compiled to machine code.
    Fault,
}

impl Intrinsic {
    /// True if it gives a value.
    pub fn has_result(self) -> bool {
        matches!(
            self,
            Intrinsic::AtomicLoad { .. }
                | Intrinsic::AtomicXchg { .. }
                | Intrinsic::AtomicCas { .. }
                | Intrinsic::AtomicFetch { .. }
                | Intrinsic::DebugBuild
                | Intrinsic::Checked
                | Intrinsic::Same
                | Intrinsic::Xcr0
                | Intrinsic::Cycles
        )
    }

    /// True if argument `i` is an address the operation reads or writes through, rather than
    /// a value it stores. A frame address passed as a stored value escapes the frame; one
    /// passed as an address does not.
    pub fn is_address(self, i: usize) -> bool {
        match self {
            Intrinsic::AtomicLoad { .. }
            | Intrinsic::AtomicStore { .. }
            | Intrinsic::AtomicXchg { .. }
            | Intrinsic::AtomicCas { .. }
            | Intrinsic::AtomicFetch { .. } => i == 0,
            Intrinsic::Fence { .. }
            | Intrinsic::SpinHint
            | Intrinsic::DebugBuild
            | Intrinsic::Checked
            | Intrinsic::Xcr0
            | Intrinsic::Cycles
            // The address is anyone's from here on, so a frame slot it is of escapes.
            | Intrinsic::Keep
            | Intrinsic::Same => false,
            Intrinsic::Cpuid => i == 2,
            Intrinsic::Prefetch => i == 0,
            Intrinsic::Fault => true,
        }
    }
}

/// What goes between a built-in's parentheses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Args {
    /// A type: `sizeof(T)`.
    Type,
    /// A struct type and one of its fields' names: `offsetof(S, len)`.
    TypeAndField,
    /// Values of these types.
    Values(&'static [Param]),
    /// What the `std` function declares.
    Declared,
}

/// The type a built-in takes for one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    Bool,
    I64,
    F32,
    F64,
    /// Any integer type.
    AnyInt,
    /// `*i64`.
    PtrI64,
    /// `str`.
    Str,
}

impl Param {
    /// How the parameter is written in an error.
    pub fn describe(self) -> &'static str {
        match self {
            Param::Bool => "bool",
            Param::I64 => "i64",
            Param::F32 => "f32",
            Param::F64 => "f64",
            Param::AnyInt => "an integer",
            Param::PtrI64 => "*i64",
            Param::Str => "a str",
        }
    }
}

/// The type of a built-in's value, for one that takes values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ret {
    Void,
    Bool,
    I64,
    F32,
    F64,
}

/// One built-in.
#[derive(Debug)]
pub struct Def {
    pub name: &'static str,
    /// For a function a `std` module declares and the compiler provides, that module;
    /// `None` for one every module sees.
    pub module: Option<&'static str>,
    pub op: Builtin,
    pub args: Args,
    pub ret: Ret,
    /// One line, for editor completion.
    pub doc: &'static str,
}

const fn global(name: &'static str, op: Builtin, args: Args, ret: Ret, doc: &'static str) -> Def {
    Def { name, module: None, op, args, ret, doc }
}

const fn atomic(name: &'static str, op: AtomicFn, doc: &'static str) -> Def {
    Def { name, module: Some("std.atomic"), op: Builtin::Atomic(op), args: Args::Declared, ret: Ret::Void, doc }
}

const fn cpu(name: &'static str, op: CpuFn, doc: &'static str) -> Def {
    Def { name, module: Some("std.cpu"), op: Builtin::Cpu(op), args: Args::Declared, ret: Ret::Void, doc }
}

const fn testing(name: &'static str, op: Builtin, doc: &'static str) -> Def {
    Def { name, module: Some("std.testing"), op, args: Args::Declared, ret: Ret::Void, doc }
}

const fn bits(name: &'static str, op: BitsOp, doc: &'static str) -> Def {
    Def { name, module: Some("std.bits"), op: Builtin::Bits(op), args: Args::Declared, ret: Ret::Void, doc }
}

/// One place for a value in a format, `{}` or `{:...}`: what its value must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatPlace {
    /// The text between the braces, for messages.
    pub text: String,
    /// `x`, `X`, `b` or `o`: an integer in another base.
    pub radix: Option<char>,
    /// `e`: a float as a digit, decimals and a power of ten.
    pub power: bool,
    /// `+`: a sign before a number that is not below zero.
    pub plus: bool,
    /// `.N`: a float's decimals.
    pub precision: bool,
    /// `0`: zeros after the sign, for a number.
    pub zeros: bool,
    /// A width.
    pub wide: bool,
}

/// The places for values in a format string, in order; or what is wrong with it. A place is
/// `{}` or `{:[[fill]align][+][0][width][.precision][type]}`, with `<`, `>` or `^` for the
/// alignment and `x`, `X`, `b` or `o` for the type; `{{` and `}}` are a brace.
pub fn format_places(f: &str) -> Result<Vec<FormatPlace>, String> {
    let chars: Vec<char> = crate::ast::text_said(f).chars().collect();
    let digits = |s: &[char], from: usize| s[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut places = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (c == '{' || c == '}') && chars.get(i + 1) == Some(&c) {
            i += 2;
            continue;
        }
        if c == '}' {
            return Err("a `}` with no `{` before it: write `}}` for the character".to_string());
        }
        if c != '{' {
            i += 1;
            continue;
        }
        let Some(len) = chars[i + 1..].iter().position(|&ch| ch == '}') else {
            return Err("a `{` with no `}` after it: write `{{` for the character".to_string());
        };
        let inner: String = chars[i + 1..i + 1 + len].iter().collect();
        let text = format!("{{{inner}}}");
        let mut place = FormatPlace { text: text.clone(), radix: None, power: false, plus: false, precision: false, zeros: false, wide: false };
        if !inner.is_empty() {
            let Some(spec) = inner.strip_prefix(':') else {
                return Err(format!("`{text}`: a place for a value is `{{}}`, or `{{:` and a format for the value, such as `{{:x}}` or `{{:.2}}`"));
            };
            let s: Vec<char> = spec.chars().collect();
            let aligned = |ch: char| matches!(ch, '<' | '>' | '^');
            let mut k = if s.len() >= 2 && aligned(s[1]) {
                2
            } else if !s.is_empty() && aligned(s[0]) {
                1
            } else {
                0
            };
            if s.get(k) == Some(&'+') {
                place.plus = true;
                k += 1;
            }
            if s.get(k) == Some(&'0') {
                place.zeros = true;
                k += 1;
            }
            let width = digits(&s, k);
            k += width;
            place.wide = width > 0;
            let mut decimals = 0;
            if s.get(k) == Some(&'.') {
                decimals = digits(&s, k + 1);
                k += 1 + decimals;
                if decimals == 0 {
                    return Err(format!("`{text}`: a `.` is followed by the number of decimals, such as `{{:.2}}`"));
                }
                place.precision = true;
            }
            // As `std.fmt` reads them.
            if width.max(decimals) > 18 {
                return Err(format!("`{text}`: a width and a number of decimals are of at most 18 digits"));
            }
            if let Some(&t) = s.get(k) {
                if !matches!(t, 'x' | 'X' | 'b' | 'o' | 'e') {
                    return Err(format!("`{text}`: `{t}` is not a format; one is `x` or `X` (base 16), `b` (base 2), `o` (base 8) or `e` (a float with a power of ten), after an alignment (`<`, `>`, `^`), `+`, `0`, a width and `.` with decimals"));
                }
                if t == 'e' { place.power = true } else { place.radix = Some(t) }
                k += 1;
            }
            if k != s.len() {
                return Err(format!("`{text}`: the format is `[[fill]align][+][0][width][.decimals][x|X|b|o|e]`"));
            }
        }
        places.push(place);
        i += len + 2;
    }
    Ok(places)
}

/// Every built-in.
pub static TABLE: &[Def] = &[
    global("sizeof", Builtin::Sizeof, Args::Type, Ret::I64, "the size of a type in bytes"),
    global("alignof", Builtin::Alignof, Args::Type, Ret::I64, "the alignment of a type in bytes"),
    global("offsetof", Builtin::Offsetof, Args::TypeAndField, Ret::I64, "a struct field's offset in bytes, by name"),
    global("type_info", Builtin::TypeInfo, Args::Type, Ret::Void, "a read-only description of a type, as a `*reflect.TypeInfo`"),
    global(
        "debug_build",
        Builtin::Intrinsic(Intrinsic::DebugBuild),
        Args::Values(&[]),
        Ret::Bool,
        "true in a `--debug` build: for checks that cost nothing in other builds",
    ),
    global("embed", Builtin::Embed, Args::Values(&[Param::Str]), Ret::Void, "a file's contents in the program, as a `str` or a `[]u8`: the path is from this source file"),
    global("assert", Builtin::Assert, Args::Values(&[Param::Bool]), Ret::Void, "stop if the condition is false"),
    global("panic", Builtin::Panic, Args::Values(&[Param::Str]), Ret::Void, "stop the program with a message, the file and the line"),
    global("unreachable", Builtin::Unreachable, Args::Values(&[]), Ret::Void, "mark a path that never runs; stop with the file and the line if it does"),
    bits("shl", BitsOp::Shl, "shift left by any amount"),
    bits("shr", BitsOp::Shr, "shift right by any amount"),
    bits("rotl", BitsOp::Rotl, "rotate left"),
    bits("rotr", BitsOp::Rotr, "rotate right"),
    atomic("load", AtomicFn::Load, "read a value in one access"),
    atomic("store", AtomicFn::Store, "write a value in one access"),
    atomic("exchange", AtomicFn::Exchange, "write a value and give the one it replaced"),
    atomic("compare_exchange", AtomicFn::CompareExchange, "write a value if the old one is as expected; give the old one"),
    atomic("fetch_add", AtomicFn::Fetch(AtomicRmw::Add), "add; give the old value"),
    atomic("fetch_sub", AtomicFn::Fetch(AtomicRmw::Sub), "subtract; give the old value"),
    atomic("fetch_and", AtomicFn::Fetch(AtomicRmw::And), "AND bits in; give the old value"),
    atomic("fetch_or", AtomicFn::Fetch(AtomicRmw::Or), "OR bits in; give the old value"),
    atomic("fetch_xor", AtomicFn::Fetch(AtomicRmw::Xor), "XOR bits in; give the old value"),
    atomic("fence", AtomicFn::Fence, "order memory accesses on either side"),
    atomic("spin_hint", AtomicFn::SpinHint, "tell the processor this is a spin-wait loop"),
    cpu("cpuid_into", CpuFn::Cpuid, "the four registers `cpuid` gives for a leaf"),
    cpu("xcr0", CpuFn::Xcr0, "the processor state the system saves"),
    cpu("cycles", CpuFn::Cycles, "the processor's time-stamp counter"),
    testing("keep", Builtin::Keep, "take a value as used, and as perhaps changed: for what is timed"),
    testing("rounds", Builtin::Rounds, "what a `bench` loops over: only what is in the loop is timed"),
    cpu("prefetch", CpuFn::Prefetch, "bring the memory at an address into the caches"),
];

/// The built-in every module sees by this name.
pub fn global_named(name: &str) -> Option<&'static Def> {
    TABLE.iter().find(|d| d.module.is_none() && d.name == name)
}

/// The built-in that is `module`'s function `name`, for one a `std` module declares.
pub fn in_module(module: &str, name: &str) -> Option<&'static Def> {
    if !provides_for(module) {
        return None;
    }
    TABLE.iter().find(|d| d.module == Some(module) && d.name == name)
}

/// Whether any built-in belongs to the `std` module named `module`. Every call of a function
/// asks, and for nearly every module the answer is no: one lookup, not a pass over the table.
pub fn provides_for(module: &str) -> bool {
    static MODULES: std::sync::OnceLock<crate::quick::HashSet<&'static str>> = std::sync::OnceLock::new();
    MODULES.get_or_init(|| TABLE.iter().filter_map(|d| d.module).collect()).contains(module)
}

/// What the optimizer puts in place of a function's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instead {
    /// One operation on numbers of one type.
    One(MathOp, IrTy),
    /// To the nearest whole number, a tie away from zero: what is just under a half added, with the
    /// number's sign, and the fraction dropped.
    Round(IrTy),
    /// A division of 128 bits by 64, and all ones where the quotient does not fit.
    DivWide,
    /// Its own body, written in wherever it is called and whatever it costs there by the inliner's
    /// count: what the comparisons given to it become then is less than the call (`crate::wide`).
    WrittenIn,
    /// Its own body when the program runs; when compiling this number, or nothing where it gives
    /// nothing: the body asks the system for what only a run has, or minds other threads.
    WhenCompiling(i64),
    /// Its own body, a small one, where the program has no other use for the function marked
    /// `InPlaceOfSmall`; a call of that where it has, which gives the same and is there anyway
    /// (`crate::opt::prune_unreachable`).
    Small,
    /// Its own body, which `Small`'s calls go to where the program has it.
    InPlaceOfSmall,
    /// Its own body for a number. Of arrays of floats that are worked as rows (`crate::ir::IrTy::Wide`),
    /// the row's instructions: lowering makes them, and not a call for each element.
    OnRows(OnRows),
    /// Of sixteen bytes at once, by an instruction that not every processor of the set has: a program that uses one
    /// asks for it before it starts (`codegen::processor`).
    Block(MathOp),
    /// Its own body, but where a side of the table fills a register: that is turned about its diagonal by
    /// shuffles, which lowering makes.
    Turned,
    /// Its own body, but where the numbers fill registers: those are halved by shuffles, which lowering makes, and
    /// added in the body's order. Of one row, or of the products of two.
    Joined,
    /// Nothing at all when a program without `--debug`'s checks runs: what it gives is whatever the memory it
    /// goes to held. Its own body for a number, when compiling and with the checks.
    Unfilled,
}

/// What a function of `std.math` is of rows of floats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnRows {
    One(MathOp),
    /// `min(max(x, lo), hi)`.
    Clamp,
    /// 1 above zero, -1 below it, and what is neither as it is.
    Sign,
    /// As `Instead::Round`.
    Round,
    /// A comparison, which `Select` and the three after it take.
    Compare(BinaryOp),
    Select,
    /// What is asked of a row of answers: a bit for each, whether any holds, and whether all do.
    Mask,
    Any,
    All,
}

impl Instead {
    /// Whether its body goes wherever it is called.
    pub fn written_in(self) -> bool {
        matches!(self, Instead::WrittenIn | Instead::OnRows(OnRows::Mask | OnRows::Any | OnRows::All))
    }
}

impl Instead {
    /// Whether the function keeps its own body when the program runs.
    pub fn is_own_body(self) -> bool {
        !matches!(self, Instead::One(..) | Instead::Round(_) | Instead::DivWide)
    }
}

/// For a function of `std` that the processor has instructions for, which. Its body, written in
/// Strata, is what it means: the instructions give the same for every input, and tests beside it
/// hold them to it. The body is what runs when compiling, in rails' exact engine and on a processor
/// the compiler has no instructions for; `sqrt` and `fma` alone are done at once there too, the
/// bodies being long.
pub fn instead_of(module: &str, name: &str) -> Option<Instead> {
    if module == "std.cpu" {
        return Some(Instead::Block(match name {
            "aesenc" => MathOp::Aes { back: false, last: false },
            "aesenclast" => MathOp::Aes { back: false, last: true },
            "aesdec" => MathOp::Aes { back: true, last: false },
            "aesdeclast" => MathOp::Aes { back: true, last: true },
            "aesimc" => MathOp::AesKey,
            "clmul_low" => MathOp::NoCarry(0x00),
            "clmul_high" => MathOp::NoCarry(0x11),
            "clmul_cross" => MathOp::NoCarry(0x10),
            _ => return None,
        }));
    }
    if module == "std.bits" {
        let op = match name {
            "mul_high" => MathOp::MulHigh,
            "mul_high_signed" => MathOp::MulHighSigned,
            "swap_bytes" => MathOp::Swap,
            "popcnt_64" => MathOp::Popcnt,
            "ctz_64" => MathOp::Ctz,
            "clz_64" => MathOp::Clz,
            "div_wide_quotient" => return Some(Instead::DivWide),
            "mask" => return Some(Instead::OnRows(OnRows::Mask)),
            "mask_few" => return Some(Instead::WrittenIn),
            _ => return None,
        };
        return Some(Instead::One(op, IrTy::I64));
    }
    // One thread runs when compiling, so no other is in a map.
    if module == "std.map" && matches!(name, "enter" | "leave") {
        return Some(Instead::WhenCompiling(0));
    }
    if module == "std.hash" && name == "program_key" {
        return Some(Instead::WhenCompiling(0x5354_5241_5441));
    }
    if module == "std.num" {
        return match name {
            "format_f64" => Some(Instead::InPlaceOfSmall),
            "format_f64_small" => Some(Instead::Small),
            _ => None,
        };
    }
    if module == "std.mem" && name == "unfilled" {
        return Some(Instead::Unfilled);
    }
    // The comparisons, which `std.math` gives on.
    if module == "std.cmp" && !matches!(name, "lt" | "le" | "gt" | "ge" | "eq" | "ne") || !matches!(module, "std.math" | "std.cmp") {
        return None;
    }
    let both: [(&str, &str, MathOp); 10] = [
        ("sqrt_64", "sqrt_32", MathOp::Sqrt),
        ("abs_64", "abs_32", MathOp::Abs),
        ("copysign_64", "copysign_32", MathOp::CopySign),
        ("min_64", "min_32", MathOp::Min),
        ("max_64", "max_32", MathOp::Max),
        ("floor_64", "floor_32", MathOp::Floor),
        ("ceil_64", "ceil_32", MathOp::Ceil),
        ("trunc_64", "trunc_32", MathOp::Trunc),
        ("round_even_64", "round_even_32", MathOp::Even),
        ("fma_64", "fma_32", MathOp::Fma),
    ];
    for (f64_name, f32_name, op) in both {
        if name == f64_name {
            return Some(Instead::One(op, IrTy::F64));
        }
        if name == f32_name {
            return Some(Instead::One(op, IrTy::F32));
        }
    }
    Some(match name {
        "round_64" => Instead::Round(IrTy::F64),
        "round_32" => Instead::Round(IrTy::F32),
        "any" => Instead::OnRows(OnRows::Any),
        "all" => Instead::OnRows(OnRows::All),
        "sqrt" => Instead::OnRows(OnRows::One(MathOp::Sqrt)),
        "abs" => Instead::OnRows(OnRows::One(MathOp::Abs)),
        "copysign" => Instead::OnRows(OnRows::One(MathOp::CopySign)),
        "min" => Instead::OnRows(OnRows::One(MathOp::Min)),
        "max" => Instead::OnRows(OnRows::One(MathOp::Max)),
        "floor" => Instead::OnRows(OnRows::One(MathOp::Floor)),
        "ceil" => Instead::OnRows(OnRows::One(MathOp::Ceil)),
        "trunc" => Instead::OnRows(OnRows::One(MathOp::Trunc)),
        "round_even" => Instead::OnRows(OnRows::One(MathOp::Even)),
        "fma" => Instead::OnRows(OnRows::One(MathOp::Fma)),
        "round" => Instead::OnRows(OnRows::Round),
        "clamp" => Instead::OnRows(OnRows::Clamp),
        "sign" => Instead::OnRows(OnRows::Sign),
        "select" => Instead::OnRows(OnRows::Select),
        "transpose" => Instead::Turned,
        "sum_row" | "dot_row" => Instead::Joined,
        "lt" => Instead::OnRows(OnRows::Compare(BinaryOp::Lt)),
        "le" => Instead::OnRows(OnRows::Compare(BinaryOp::Le)),
        "gt" => Instead::OnRows(OnRows::Compare(BinaryOp::Gt)),
        "ge" => Instead::OnRows(OnRows::Compare(BinaryOp::Ge)),
        "eq" => Instead::OnRows(OnRows::Compare(BinaryOp::Eq)),
        "ne" => Instead::OnRows(OnRows::Compare(BinaryOp::Ne)),
        "add_passes" => Instead::One(MathOp::AddOver, IrTy::I64),
        "sub_passes" => Instead::One(MathOp::SubOver, IrTy::I64),
        "mul_passes" => Instead::One(MathOp::MulOver, IrTy::I64),
        "mul_passes_u64" => Instead::One(MathOp::MulOverUnsigned, IrTy::I64),
        _ => return None,
    })
}

/// The entry for a built-in.
pub fn def_of(op: Builtin) -> &'static Def {
    TABLE.iter().find(|d| d.op == op).expect("every built-in has an entry")
}

/// The built-ins every module sees, for editor completion.
pub fn globals() -> impl Iterator<Item = &'static Def> {
    TABLE.iter().filter(|d| d.module.is_none())
}

/// True if the parser takes `name` followed by `(` as a built-in, so that calling a
/// function of that name needs the name in parentheses.
pub fn parser_reserves(name: &str) -> bool {
    global_named(name).is_some()
}

/// Built-ins taken out, and what does what each did. Those of a type's description (M345):
/// `type_info` is the one way to ask about a type, beside `sizeof`, `alignof` and `offsetof`. Those of
/// numbers (M379): the function of `std.math` is the one name.
pub fn retired(name: &str) -> Option<&'static str> {
    Some(match name {
        "type_name" => "a type's description says it, as `type_info(T).name`",
        "sqrt_f64" => "it is `math.sqrt(x)`, of `std.math`",
        "popcnt_u64" => "it is `bits.popcnt(x)`, of `std.bits`",
        "ctz_u64" => "it is `bits.ctz(x)`, of `std.bits`",
        "clz_u64" => "it is `bits.clz(x)`, of `std.bits`",
        "field_count" => "a type's description says it, as `type_info(T).fields.len`",
        "field_name" => "a type's description says it, as `type_info(T).fields[i].name`",
        "field_offset" => "a type's description says it, as `type_info(T).fields[i].offset`",
        "field_size" => "a type's description says it, as `type_info(T).fields[i].info.size`",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_where_they_are_seen() {
        for (i, a) in TABLE.iter().enumerate() {
            for b in &TABLE[i + 1..] {
                assert!(!(a.name == b.name && a.module == b.module), "`{}` is in the table twice", a.name);
                assert_ne!(a.op, b.op, "`{}` and `{}` are the same built-in", a.name, b.name);
            }
        }
    }

    /// A function of `std` that moves to another module, or takes another name, is no longer known here, and nothing
    /// would say so: it is only slower.
    #[test]
    fn what_is_known_by_name_is_in_std() {
        let std = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
        let declared = |module: &str| -> Vec<String> {
            let file = std.join(module).with_extension("str");
            let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let name = |l: &str| Some(l.strip_prefix("up ").unwrap_or(l).strip_prefix("fn ")?.split(['(', '[']).next()?.trim().to_string());
            text.lines().filter_map(name).collect()
        };
        let modules = ["bits", "map", "hash", "num", "mem", "math", "cmp", "cpu"].map(|m| (m, declared(m)));
        // Every name `instead_of` has, as it is written there.
        let source = include_str!("builtins.rs");
        let from = source.find("pub fn instead_of(").expect("it is here");
        let written = &source[from..from + source[from..].find("\n}\n").expect("it ends")];
        let mut names: Vec<&str> = written.split('"').skip(1).step_by(2).filter(|n| !n.starts_with("std.")).collect();
        names.sort_unstable();
        names.dedup();
        assert!(names.len() > 60, "{names:?}");
        for name in names {
            let there = modules.iter().any(|(m, fns)| instead_of(&format!("std.{m}"), name).is_some() && fns.iter().any(|f| f == name));
            assert!(there, "`{name}` is known by its name, and no module of `std` has it where it is looked for");
        }
        for def in TABLE {
            if let Some(module) = def.module {
                assert!(declared(&module["std.".len()..]).iter().any(|f| f == def.name), "`{module}` has no `{}`", def.name);
            }
        }
    }
}
