use std::collections::HashMap;
use std::fmt;

use crate::ast::{AssignOp, BinaryOp, CallConv, UnaryOp};
use crate::builtins::Instead;
use crate::typed_ast::*;
use crate::types::*;

pub type VReg = usize;
pub type SlotId = usize;
pub type BlockId = usize;
pub type StringId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrTy {
    I64,
    F32,
    F64,
}

impl IrTy {
    pub fn is_float(self) -> bool {
        matches!(self, IrTy::F32 | IrTy::F64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemSize {
    B1,
    B2,
    B4,
    B8,
    F32,
    F64,
}

#[derive(Debug, Clone)]
pub struct StackSlot {
    pub id: SlotId,
    pub size: usize,
    pub align: usize,
    /// What the slot holds, as the program names it: "`buf`" for a local, "parameter `a`"
    /// for a parameter passed by value. `None` for values the compiler keeps for a moment.
    /// Only messages read it.
    pub name: Option<String>,
    /// The local or parameter the slot holds, as a debugger shows it: its name and its type in
    /// `IrProgram::debug_types`. Recorded only in a `--debug` build.
    pub local: Option<(String, usize)>,
}

#[derive(Debug, Clone)]
pub enum Instr {
    ConstInt { dst: VReg, val: i64 },
    ConstFloat { dst: VReg, val: f64 },
    Copy { dst: VReg, src: VReg },
    StringAddr { dst: VReg, str_id: StringId },
    GlobalAddr { dst: VReg, global_id: GlobalId },
    FnAddr { dst: VReg, fn_id: FnId },
    /// The address of a foreign function: read from the import table for a DLL function,
    /// or the function itself for one in another object file.
    ExternAddr { dst: VReg, extern_id: ExternId },
    SlotAddr { dst: VReg, slot: SlotId },
    Load { dst: VReg, addr: VReg, size: MemSize, signed: bool },
    Store { addr: VReg, val: VReg, size: MemSize },
    /// The two places are apart or the same, or, for a copy of at most 32 bytes, `dst` is before `src`:
    /// it goes from the front.
    MemCopy { dst: VReg, src: VReg, size: usize },
    MemZero { dst: VReg, size: usize },
    AddImm { dst: VReg, src: VReg, imm: i64 },
    MulImm { dst: VReg, src: VReg, imm: i32 },
    /// `src / divisor`, or with `rem` `src % divisor`, for a divisor known when compiling.
    /// The divisor is never 0, and for a signed division never -1 or the lowest value, so
    /// this cannot fault. The emitter multiplies by the divisor's reciprocal: a hardware
    /// divide takes 20 to 90 cycles, which is most of a short loop's time.
    DivImm { dst: VReg, src: VReg, divisor: i64, signed: bool, rem: bool },
    ShlImm { dst: VReg, src: VReg, shift: u8 },
    ShrImm { dst: VReg, src: VReg, shift: u8, signed: bool },
    BinOp { dst: VReg, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy, signed: bool },
    UnOp { dst: VReg, op: UnaryOp, src: VReg, ty: IrTy },
    /// One of the processor's own operations, in place of the body of a function of `std` that means
    /// the same (`MathOp`), its operands the first `op.takes()` of `args`. `ty` is what it works on.
    /// Formed by the optimizer; before it only a square root and a fused multiply-add are, whose
    /// bodies are too slow for the interpreters.
    Math { dst: VReg, op: MathOp, args: [VReg; 3], ty: IrTy },
    /// `signed: false` reads all 64 bits of `src` as an unsigned number.
    IntToFloat { dst: VReg, src: VReg, signed: bool },
    /// Truncates toward zero into the integer type of the given size and signedness. A
    /// value outside that type's range becomes its nearest limit, and NaN becomes zero.
    FloatToInt { dst: VReg, src: VReg, size: MemSize, signed: bool },
    FloatCast { dst: VReg, src: VReg, to_f32: bool },
    Trunc { dst: VReg, src: VReg, size: MemSize, signed: bool },
    /// `yes` where `cond` is not 0 and `no` where it is, both worked out already. A float is chosen
    /// by a comparison of floats of its width, which is the instruction just before. Formed only
    /// after every other pass (`crate::choices`), so none of them sees one.
    Select { dst: VReg, cond: VReg, yes: VReg, no: VReg },
    Call { dst: Option<VReg>, fn_id: FnId, args: Vec<(VReg, IrTy)>, ret_ty: Option<IrTy> },
    CallExtern { dst: Option<VReg>, extern_id: ExternId, args: Vec<(VReg, IrTy)>, ret_ty: Option<IrTy> },
    /// `gives`: how a record comes back, where the first argument is where to write one
    /// (`IrFn::gives`).
    CallIndirect { dst: Option<VReg>, callee: VReg, args: Vec<(VReg, IrTy)>, ret_ty: Option<IrTy>, gives: Option<Gives> },
    /// One of the numbers a call gave back, which came in register number `from` of those of its kind
    /// (`crate::given`), all bits past its `size` 0. It is right after the call, with the others.
    Taken { dst: VReg, from: u8, size: MemSize },
    /// Put what the function gives back in the registers it is to be in. It is the last of its block,
    /// before a `Ret(None)`.
    Give { vals: Vec<(VReg, IrTy)> },
    /// An operation the compiler provides as a built-in (`crate::builtins::Intrinsic`). It
    /// reads and writes memory through its address arguments, so the optimizer never moves,
    /// folds or removes it. `dst` is its value, for one that gives one.
    Intrinsic { op: crate::builtins::Intrinsic, dst: Option<VReg>, args: Vec<VReg> },
    /// The source position of the statement whose code follows: file `file` of
    /// `IrProgram::files`, line and column from 1. Emits nothing; it marks where a
    /// statement's code starts, for the line table and compile-time errors. Present only when
    /// positions were asked for (`--debug`), and moved by no pass.
    /// `called_from`: for code inlined into another function, the file and line of the call
    /// in that function it was inlined at (the outermost, when inlined more than once).
    Pos { file: u32, line: u32, col: u32, called_from: Option<(u32, u32)> },
}

/// Callee of a `Terminator::TailCall`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailTarget {
    Direct(FnId),
    Extern(ExternId),
    Indirect(VReg),
}

#[derive(Debug, Clone)]
pub enum Terminator {
    None,
    Jump(BlockId),
    Branch { cond: VReg, then_bb: BlockId, else_bb: BlockId },
    Ret(Option<(VReg, IrTy)>),
    /// Return whatever `target(args)` returns, reusing this function's caller frame.
    /// Formed only by the final optimizer pass (`opt::form_tail_calls`), so earlier passes never see it.
    TailCall { target: TailTarget, args: Vec<(VReg, IrTy)> },
    /// Go to `targets[val - lo]` when `val - lo`, taken as unsigned, is below `targets.len()`,
    /// and to `default` otherwise. Codegen lowers it to a jump table. Formed only by the final
    /// optimizer pass (`opt::form_switches`), so earlier passes never see it.
    Switch { val: VReg, lo: i64, targets: Vec<BlockId>, default: BlockId },
}

impl Instr {
    /// Whether this is only the mark of where a statement starts. Every decision a pass makes
    /// about code (how much there is, what is next to what, whether a block is empty) is made
    /// without the marks, so that keeping them changes no code.
    pub fn is_mark(&self) -> bool {
        matches!(self, Instr::Pos { .. })
    }
}

/// A source position as `Instr::Pos` holds it: file, line, column and, for inlined code, the file
/// and line of the call it was inlined at.
pub type PosAt = (u32, u32, u32, Option<(u32, u32)>);

/// For each block of `f`, by its place in `f.blocks`, the statement its first instructions
/// belong to: the one a predecessor ended in (BUG 355). A block that goes on with a statement
/// after a run-time check's branch holds no `Pos` before that code, and what was last written in
/// the order the blocks happen to stand in is another statement's. Of several predecessors the
/// first in that order whose position is known is taken. `None` for the first block, and for
/// every block of a function that keeps no positions.
pub fn positions_at_block_starts(f: &IrFn) -> Vec<Option<PosAt>> {
    let last_in = |bb: &BasicBlock| -> Option<PosAt> {
        bb.instrs.iter().rev().find_map(|i| match *i {
            Instr::Pos { file, line, col, called_from } => Some((file, line, col, called_from)),
            _ => None,
        })
    };
    let mut starts: Vec<Option<PosAt>> = vec![None; f.blocks.len()];
    let own: Vec<Option<PosAt>> = f.blocks.iter().map(last_in).collect();
    if own.iter().all(|p| p.is_none()) {
        return starts;
    }
    let place: HashMap<BlockId, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); f.blocks.len()];
    for (i, b) in f.blocks.iter().enumerate() {
        let mut to = |t: &BlockId| {
            if let Some(&j) = place.get(t) {
                preds[j].push(i);
            }
        };
        match &b.term {
            Terminator::Jump(t) => to(t),
            Terminator::Branch { then_bb, else_bb, .. } => {
                to(then_bb);
                to(else_bb);
            }
            Terminator::Switch { targets, default, .. } => {
                targets.iter().for_each(&mut to);
                to(default);
            }
            Terminator::None | Terminator::Ret(_) | Terminator::TailCall { .. } => {}
        }
    }
    // A position reaches a block through a chain of blocks with none of their own; each pass
    // carries it one block further against the order, so a few passes settle it.
    loop {
        let mut changed = false;
        for i in 1..f.blocks.len() {
            if starts[i].is_some() {
                continue;
            }
            if let Some(at) = preds[i].iter().find_map(|&p| own[p].or(starts[p])) {
                starts[i] = Some(at);
                changed = true;
            }
        }
        if !changed {
            return starts;
        }
    }
}

/// An operation the processor has that the language has not: what a function of `std` written in
/// Strata means, done at once. `crate::comptime::arith::math` says what each gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MathOp {
    Sqrt,
    Abs,
    /// The first with the sign of the second.
    CopySign,
    Floor,
    Ceil,
    Trunc,
    /// To the nearest whole number, a tie to the even one.
    Even,
    /// `a * b + c`, rounded once. Of NaN operands the first one's comes out.
    Fma,
    /// A float's bits as a whole number, and back.
    Bits,
    FromBits,
    Popcnt,
    Ctz,
    Clz,
    /// The high 64 bits of the 128 of `a * b`, with no sign or with one.
    MulHigh,
    MulHighSigned,
    /// `a:b / c`, 128 bits by 64, where `a < c` so that the quotient is one word.
    DivWide,
    /// The eight bytes in the opposite order.
    Swap,
    /// IEEE 754-2019's `minimum` and `maximum`: a NaN either side gives a NaN, and `-0.0` is below
    /// `0.0`. Of a NaN's bits, those the instructions give: `min` joins the two `minsd` give each way
    /// round, `max` takes the sign from both of `maxsd`'s and the rest from either (`std.math`'s
    /// bodies say the same in Strata).
    Min,
    Max,
    /// `~a & b`, one instruction (`andn`). Formed by the optimizer alone (`opt::and_not`).
    AndNot,
    /// Whether `a + b`, `a - b` or `a * b` does not fit an `i64`, and whether `a * b` does not fit a
    /// `u64`: 1 or 0.
    AddOver,
    SubOver,
    MulOver,
    MulOverUnsigned,
    /// `a + b`, and the low half of `a * b`, as instructions that leave in the flags whether it fits;
    /// `a + (b < c)` and `a - (b < c)`, `b` and `c` without sign. Formed by `crate::flags` alone.
    Sum,
    Low,
    Carry,
    Borrow,
}

impl MathOp {
    /// How many operands it has.
    pub fn takes(self) -> usize {
        match self {
            MathOp::Fma | MathOp::DivWide | MathOp::Carry | MathOp::Borrow => 3,
            MathOp::CopySign | MathOp::Min | MathOp::Max | MathOp::MulHigh | MathOp::MulHighSigned | MathOp::Sum | MathOp::Low | MathOp::AndNot => 2,
            MathOp::AddOver | MathOp::SubOver | MathOp::MulOver | MathOp::MulOverUnsigned => 2,
            _ => 1,
        }
    }

    /// Whether its answer is yes or no, which the flags have.
    pub fn asks(self) -> bool {
        matches!(self, MathOp::AddOver | MathOp::SubOver | MathOp::MulOver | MathOp::MulOverUnsigned)
    }

    /// What its answer is, for operands of type `ty`.
    pub fn gives(self, ty: IrTy) -> IrTy {
        if self == MathOp::Bits { IrTy::I64 } else { ty }
    }
}

/// A number of a record that comes back in registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub off: u8,
    pub size: MemSize,
    /// The place is also that of a smaller number, as the value and the error of a `T ! E` are in one.
    pub shared: bool,
}

/// A record that comes back in registers: its numbers, and the memory it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gives {
    pub(crate) parts: [Part; 4],
    pub(crate) count: u8,
    pub(crate) size: u8,
    pub(crate) align: u8,
}

impl Gives {
    pub(crate) fn parts(&self) -> &[Part] {
        &self.parts[..self.count as usize]
    }
}

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub instrs: Vec<Instr>,
    pub term: Terminator,
}

#[derive(Debug, Clone)]
pub struct IrFn {
    pub id: FnId,
    pub name: String,
    pub params: Vec<(VReg, IrTy)>,
    pub ret_ty: Option<IrTy>,
    /// It writes a record through its first parameter, where to which its caller says.
    pub has_sret: bool,
    /// Foreign code calls it, which expects of it what Windows' rules say a function keeps.
    pub outside: bool,
    /// How that record comes back once `crate::given` has been over the program.
    pub gives: Option<Gives>,
    pub slots: Vec<StackSlot>,
    pub blocks: Vec<BasicBlock>,
    pub vreg_types: Vec<IrTy>,
    /// What it gives depends on its arguments and on data nothing writes alone, and giving it is all
    /// it does (`crate::inline`). Known once the program is optimized.
    pub pure_fn: bool,
    /// It is sure to return: it has no loop, and nor has what it calls.
    pub ends: bool,
    /// The instructions the optimizer puts in place of its body (`crate::builtins::instead_of`).
    pub instead: Option<crate::builtins::Instead>,
}

impl IrFn {
    /// Put the processor's instructions in place of the body, for a function that has any.
    pub(crate) fn put_instead(&mut self) {
        let Some(instead) = self.instead else { return };
        let arg = |i: usize| self.params.get(i).map_or(self.params[0].0, |p| p.0);
        let args = [arg(0), arg(1), arg(2)];
        let ret = self.ret_ty.expect("it gives a number");
        let mut instrs = Vec::new();
        let mut blocks = Vec::new();
        let types = &mut self.vreg_types;
        let mut put = |make: &dyn Fn(VReg) -> Instr, ty: IrTy| -> VReg {
            types.push(ty);
            instrs.push(make(types.len() - 1));
            types.len() - 1
        };
        let answer = match instead {
            Instead::DivWide => put(&|dst| Instr::Math { dst, op: MathOp::DivWide, args, ty: IrTy::I64 }, IrTy::I64),
            Instead::One(op, ty) => put(&|dst| Instr::Math { dst, op, args, ty }, op.gives(ty)),
            // A half less its last bit: with a half itself, the number just under a half would go to 1.
            Instead::Round(ty) => {
                let val = if ty == IrTy::F32 { f32::from_bits(0x3EFF_FFFF) as f64 } else { f64::from_bits(0x3FDF_FFFF_FFFF_FFFF) };
                let most = put(&|dst| Instr::ConstFloat { dst, val }, ty);
                let signed = put(&|dst| Instr::Math { dst, op: MathOp::CopySign, args: [most, args[0], args[0]], ty }, ty);
                let sum = put(&|dst| Instr::BinOp { dst, op: BinaryOp::Add, lhs: args[0], rhs: signed, ty, signed: true }, ty);
                put(&|dst| Instr::Math { dst, op: MathOp::Trunc, args: [sum; 3], ty }, ty)
            }
        };
        let answers = |v: VReg| Terminator::Ret(Some((v, ret)));
        if instead == Instead::DivWide {
            // The processor stops a division whose quotient does not fit.
            types.extend([IrTy::I64; 2]);
            let (fits, most) = (types.len() - 2, types.len() - 1);
            let asks = Instr::BinOp { dst: fits, op: BinaryOp::Lt, lhs: args[0], rhs: args[2], ty: IrTy::I64, signed: false };
            blocks.push(BasicBlock { id: 0, instrs: vec![asks], term: Terminator::Branch { cond: fits, then_bb: 1, else_bb: 2 } });
            blocks.push(BasicBlock { id: 1, instrs, term: answers(answer) });
            blocks.push(BasicBlock { id: 2, instrs: vec![Instr::ConstInt { dst: most, val: -1 }], term: answers(most) });
        } else {
            blocks.push(BasicBlock { id: 0, instrs, term: answers(answer) });
        }
        self.slots.clear();
        self.blocks = blocks;
        self.instead = None;
    }
}

#[derive(Debug, Clone)]
pub struct IrExtern {
    pub id: ExternId,
    pub dll: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct IrGlobal {
    pub id: GlobalId,
    pub name: String,
    pub size: usize,
    pub init_bytes: Vec<u8>,
    pub init_str: Option<StringId>,
    /// Strings elsewhere in the initializer, each the pointer of a `str` held in an array
    /// or a record: the offset of the pointer and the string, filled in when linking. The
    /// length beside it is in `init_bytes`.
    pub init_strs: Vec<(usize, StringId)>,
    /// Words of the initializer that hold a function's address, filled in when linking: the
    /// offset of each and the function. An interface's method table is one.
    pub init_fns: Vec<(usize, FnId)>,
    /// Words of the initializer that hold an address inside this same global, filled in when
    /// linking: the offset of each and the offset it points at. `type_info`'s descriptions,
    /// which point at one another and at their names, are one.
    pub init_self: Vec<(usize, usize)>,
    /// Module-level `let`: placed in read-only memory, so its contents never change and
    /// constant-offset reads can be folded (`opt::fold_read_only_global_loads`).
    pub read_only: bool,
    /// The alignment its type needs, at least 8.
    pub align: usize,
    /// `threadlocal var`: its initializer is the template each thread's copy starts from, and
    /// code reaches the copy of the thread it runs on (`Instr::GlobalAddr`).
    pub thread_local: bool,
}

#[derive(Debug, Clone)]
pub struct IrProgram {
    pub strings: Vec<Vec<u8>>,
    pub externs: Vec<IrExtern>,
    pub globals: Vec<IrGlobal>,
    pub functions: Vec<IrFn>,
    pub entry_fn: Option<FnId>,
    pub dll_exports: Vec<(String, FnId)>,
    /// The source files `Instr::Pos` names, by number.
    pub files: Vec<String>,
    /// The types of the locals slots record (`StackSlot::local`).
    pub debug_types: Vec<crate::debuginfo::DebugType>,
    /// `std.trace`'s `stop`, through which a `--debug` program's checks stop it.
    pub trace_stop: Option<FnId>,
    /// The compiler's own functions that a failed check or a `panic` calls: each says why and ends the
    /// program (`stop_fn`).
    pub stops: Vec<FnId>,
}

impl IrProgram {
    pub fn dump(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.strings.iter().enumerate() {
            out.push_str(&format!("str#{i} = {:?}\n", s));
        }
        for e in &self.externs {
            out.push_str(&format!("extern \"{}\" {}\n", e.dll, e.name));
        }
        for f in &self.functions {
            out.push_str(&format!("\nfn {}(", f.name));
            for (idx, (r, t)) in f.params.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("v{r}: {t:?}"));
            }
            out.push_str(&format!(") -> {:?}{} {{\n", f.ret_ty, if f.pure_fn { " pure" } else { "" }));
            for bb in &f.blocks {
                out.push_str(&format!("  bb{}:\n", bb.id));
                for ins in &bb.instrs {
                    out.push_str(&format!("    {:?}\n", ins));
                }
                out.push_str(&format!("    {:?}\n", bb.term));
            }
            out.push_str("}\n");
        }
        out
    }
}

impl fmt::Display for IrProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.dump())
    }
}

/// Where a value being worked out is to be written.
#[derive(Debug, Clone, Copy)]
enum Dest {
    /// An address held in a register.
    Addr(VReg),
    /// A stack slot, whose address is worked out where it is written.
    Slot(SlotId),
}

/// What lowering reads of a typed program: a finished one, or the type checker's state while
/// it is still checking, for compile-time calls.
#[derive(Clone, Copy)]
pub struct ProgramView<'a> {
    pub types: &'a TypeTable,
    pub externs: &'a [ExternFnSig],
    pub globals: &'a [TypedGlobal],
    pub functions: &'a [TypedFn],
    pub files: &'a [String],
    /// `std.reflect`'s types, when `type_info` is used.
    pub reflect: Option<crate::typed_ast::ReflectTypes>,
    /// The value of `debug_build()` for the compile-time interpreter, which runs with every
    /// check on whatever the build; lowering a program uses its own checks setting.
    pub debug_build: bool,
}

impl TypedProgram {
    pub fn view(&self) -> ProgramView<'_> {
        ProgramView {
            types: &self.types,
            externs: &self.externs,
            globals: &self.globals,
            functions: &self.functions,
            files: &self.files,
            reflect: self.reflect,
            // Read only by the compile-time interpreter, which gets its view from the checker.
            debug_build: false,
        }
    }
}

pub struct IrLowerer<'a> {
    prog: ProgramView<'a>,
    /// `std.trace`'s `stop` and its file, in a `--debug` program: its checks stop through it,
    /// except in that file, whose code ends the process itself.
    trace_stop: Option<(FnId, String)>,
    /// The functions `stop_id` has been asked for.
    stops: [Option<FnId>; 2],
    strings: Vec<Vec<u8>>,
    string_map: HashMap<Vec<u8>, StringId>,
    externs: Vec<IrExtern>,
    /// The `kernel32.dll` functions the run-time checks call, by name: each is looked for
    /// among the externs once, not at every check.
    kernel32: HashMap<String, ExternId>,
    globals: Vec<IrGlobal>,
    vtable_globals: HashMap<(InterfaceId, Vec<FnId>), GlobalId>,
    /// Storage used by the checks `--debug` adds, made the first time one needs it.
    debug_scratch: Option<GlobalId>,
    debug_checks: bool,
    /// Mark where each statement's code starts (`Instr::Pos`): in `--debug` builds, and where
    /// `BuildRequest::lines` asks.
    positions: bool,
    /// Lowering for the compile-time interpreter: a failed check stops with
    /// `Intrinsic::Fault`, carrying its message, instead of calling the system to report it.
    comptime: bool,
    /// The types of the locals recorded for a debugger, in a `--debug` build.
    debug_types: crate::debuginfo::DebugTypes,
    /// The types `type_info` was asked about, and those they reach, in the order their
    /// descriptions are laid out; and the global holding the descriptions.
    type_infos: Vec<Ty>,
    type_info_ids: HashMap<Ty, usize>,
    type_info_global: Option<GlobalId>,
}

/// Where a call goes.
#[derive(Clone, Copy)]
enum CallTarget {
    Direct(FnId),
    Extern(ExternId),
    Indirect(VReg),
}

struct FnBuilder<'b, 'a> {
    lowerer: &'b mut IrLowerer<'a>,
    ir_fn: IrFn,
    /// The source file the function was written in, for messages at run time.
    source_path: String,
    cur_bb: BlockId,
    ret_ty_ast: Ty,
    sret_vreg: Option<VReg>,
    /// For a function compiled in a foreign convention, how its result leaves.
    foreign_ret: Option<RetPass>,
    /// Stack of variable scopes: name -> (SlotId, Ty)
    var_scopes: Vec<HashMap<String, (SlotId, Ty)>>,
    /// Stack of defer scopes (parallel to lexical blocks)
    /// The deferred statements of each open scope, innermost last, each marked true if it is
    /// an `errdefer`, run only when the function returns an error.
    defer_scopes: Vec<Vec<(TypedStmt, bool)>>,
    /// Active loop targets: (label, continue_bb, break_bb, defer_scope_depth_at_loop)
    loop_stack: Vec<(Option<String>, BlockId, BlockId, usize)>,
    /// Where the statement being lowered is, when positions are kept: marked again at a stop,
    /// whose code may be laid out after the function's other statements.
    last_pos: Option<(u32, u32, u32)>,
}

impl<'a> IrLowerer<'a> {
    pub fn lower(prog: &'a TypedProgram) -> IrProgram {
        Self::lower_with_options(prog, false)
    }

    pub fn lower_with_options(full: &'a TypedProgram, debug_checks: bool) -> IrProgram {
        Self::lower_with_positions(full, debug_checks, debug_checks)
    }

    /// As [`Self::lower_with_options`], marking where each statement's code starts if asked, with
    /// or without the checks. The marks change no decision the optimizer makes, so a program
    /// without checks is byte for byte the same with them.
    pub fn lower_with_positions(full: &'a TypedProgram, debug_checks: bool, positions: bool) -> IrProgram {
        let prog = full.view();
        let mut lowerer = Self::new(prog, debug_checks, positions, false);
        if debug_checks && let Some(stop) = full.trace_stop {
            lowerer.trace_stop = Some((stop, full.functions[stop].file.clone()));
        }
        let mut functions = Vec::new();
        for f in prog.functions {
            let mut ir_fn = lowerer.lower_fn(f);
            ir_fn.outside = f.conv.is_foreign() || full.handed_out.contains(&f.id);
            functions.push(ir_fn);
        }
        let mut stops: Vec<(FnId, bool)> = [false, true].into_iter().filter_map(|m| lowerer.stops[m as usize].map(|id| (id, m))).collect();
        stops.sort_unstable();
        for &(id, with_message) in &stops {
            assert_eq!(id, functions.len(), "a function's number is its place");
            functions.push(lowerer.stop_fn(id, with_message));
        }
        lowerer.finish_type_infos();

        IrProgram {
            stops: lowerer.stops.into_iter().flatten().collect(),
            strings: lowerer.strings,
            externs: lowerer.externs,
            globals: lowerer.globals,
            functions,
            entry_fn: full.entry_fn,
            dll_exports: full.dll_exports.clone(),
            files: full.files.clone(),
            debug_types: lowerer.debug_types.list,
            trace_stop: lowerer.trace_stop.map(|(stop, _)| stop),
        }
    }

    /// A lowerer for the functions of `prog`, with its externs and globals ready: lower each
    /// with `lower_fn`. `comptime` lowers for the compile-time interpreter.
    pub fn new(prog: ProgramView<'a>, debug_checks: bool, positions: bool, comptime: bool) -> Self {
        let externs: Vec<IrExtern> = prog
            .externs
            .iter()
            .map(|e| IrExtern {
                id: e.id,
                dll: e.dll.clone(),
                name: e.name.clone(),
            })
            .collect();

        let mut lowerer = Self {
            prog,
            strings: Vec::new(),
            string_map: HashMap::new(),
            externs,
            kernel32: HashMap::new(),
            globals: Vec::new(),
            vtable_globals: HashMap::new(),
            debug_scratch: None,
            debug_checks,
            positions,
            comptime,
            debug_types: crate::debuginfo::DebugTypes::default(),
            type_infos: Vec::new(),
            type_info_ids: HashMap::new(),
            type_info_global: None,
            trace_stop: None,
            stops: [None; 2],
        };

        for g in prog.globals {
            let sz = prog.types.size_of(&g.ty).max(8);
            let mut init_bytes = vec![0u8; sz];
            let mut init_str = None;
            if let Some(bytes) = &g.init_bytes {
                init_bytes[..bytes.len()].copy_from_slice(bytes);
            } else if let Some(iv) = g.init_int {
                let bytes = iv.to_le_bytes();
                let n = bytes.len().min(sz);
                init_bytes[..n].copy_from_slice(&bytes[..n]);
            } else if let Some(fv) = g.init_float {
                if g.ty == Ty::F32 {
                    let bytes = (fv as f32).to_le_bytes();
                    let n = bytes.len().min(sz);
                    init_bytes[..n].copy_from_slice(&bytes[..n]);
                } else {
                    let bytes = fv.to_le_bytes();
                    let n = bytes.len().min(sz);
                    init_bytes[..n].copy_from_slice(&bytes[..n]);
                }
            } else if let Some(s) = &g.init_str {
                let sid = lowerer.intern_string(s);
                init_str = Some(sid);
                // Store exact raw byte length at offset 8..16; ptr at 0..8 will be patched by linker
                let len_bytes = (s.chars().count() as i64).to_le_bytes();
                if sz >= 16 {
                    init_bytes[8..16].copy_from_slice(&len_bytes);
                }
            }
            let init_strs = g.init_strs.iter().map(|(at, text)| (*at, lowerer.intern_string(text))).collect();
            lowerer.globals.push(IrGlobal {
                id: g.id,
                name: g.name.clone(),
                size: sz,
                init_bytes,
                init_str,
                init_strs,
                init_fns: g.init_fns.clone(),
                init_self: Vec::new(),
                read_only: !g.mutable,
                align: prog.types.align_of(&g.ty).max(8),
                thread_local: g.thread_local,
            });
        }
        lowerer
    }

    /// The string constants interned so far, by `StringId`.
    pub fn strings(&self) -> &[Vec<u8>] {
        &self.strings
    }

    /// The globals so far, by `GlobalId`: the program's, then any lowering added.
    pub fn globals(&self) -> &[IrGlobal] {
        &self.globals
    }

    /// The foreign functions, by `ExternId`.
    pub fn externs(&self) -> &[IrExtern] {
        &self.externs
    }

    fn intern_vtable(&mut self, iface_id: InterfaceId, method_fn_ids: &[FnId]) -> GlobalId {
        let key = (iface_id, method_fn_ids.to_vec());
        if let Some(&gid) = self.vtable_globals.get(&key) {
            return gid;
        }
        let gid = self.globals.len();
        let sz = (method_fn_ids.len() * 8).max(8);
        self.globals.push(IrGlobal {
            id: gid,
            name: format!("__vtable_{iface_id}_{gid}"),
            size: sz,
            init_bytes: vec![0u8; sz],
            init_str: None,
            init_strs: Vec::new(),
            // The method addresses, written by the linker into read-only data.
            init_fns: method_fn_ids.iter().enumerate().map(|(i, &f)| (i * 8, f)).collect(),
            init_self: Vec::new(),
            read_only: true,
            align: 8,
            thread_local: false,
        });
        self.vtable_globals.insert(key, gid);
        gid
    }

    /// A word of module-level storage for the checks `--debug` adds.
    fn debug_scratch_global(&mut self) -> GlobalId {
        if let Some(gid) = self.debug_scratch {
            return gid;
        }
        let gid = self.globals.len();
        self.globals.push(IrGlobal {
            id: gid,
            name: "__debug_scratch".to_string(),
            size: 8,
            init_bytes: vec![0u8; 8],
            init_str: None,
            init_strs: Vec::new(),
            init_fns: Vec::new(),
            init_self: Vec::new(),
            read_only: false,
            align: 8,
            thread_local: false,
        });
        self.debug_scratch = Some(gid);
        gid
    }

    /// The function that says why the program stops and ends it, asked for by a call of it: one is
    /// given a text, the other a text and a message to write after it, with a line end.
    fn stop_id(&mut self, with_message: bool) -> FnId {
        // The first one asked for has the first number after the program's own functions.
        let next = self.prog.functions.len() + self.stops.iter().flatten().count();
        *self.stops[with_message as usize].get_or_insert(next)
    }

    /// What `stop_id` names. Written once: a `panic` is then two or three instructions where it is.
    fn stop_fn(&mut self, id: FnId, with_message: bool) -> IrFn {
        let get_handle = self.ensure_kernel32("GetStdHandle");
        let write = self.ensure_kernel32("WriteFile");
        let exit = self.ensure_kernel32("ExitProcess");
        let written = self.debug_scratch_global();
        let count = if with_message { 4 } else { 2 };
        let mut types = vec![IrTy::I64; count];
        let mut instrs = Vec::new();
        let mut make = |instrs: &mut Vec<Instr>, ins: fn(VReg, i64) -> Instr, val: i64| -> VReg {
            types.push(IrTy::I64);
            instrs.push(ins(types.len() - 1, val));
            types.len() - 1
        };
        let number: fn(VReg, i64) -> Instr = |dst, val| Instr::ConstInt { dst, val };
        let standard_error = make(&mut instrs, number, -12);
        let handle = make(&mut instrs, number, 0);
        instrs.pop();
        instrs.push(Instr::CallExtern { dst: Some(handle), extern_id: get_handle, args: vec![(standard_error, IrTy::I64)], ret_ty: Some(IrTy::I64) });
        // Its text is UTF-8, and a console reads bytes in a code page that every program on it shares:
        // set for this and put back (`std.console` has the better way, which is longer).
        let (page_of, set_page) = (self.ensure_kernel32("GetConsoleOutputCP"), self.ensure_kernel32("SetConsoleOutputCP"));
        let page = make(&mut instrs, number, 0);
        instrs.pop();
        instrs.push(Instr::CallExtern { dst: Some(page), extern_id: page_of, args: Vec::new(), ret_ty: Some(IrTy::I64) });
        let utf8 = make(&mut instrs, number, 65001);
        instrs.push(Instr::CallExtern { dst: None, extern_id: set_page, args: vec![(utf8, IrTy::I64)], ret_ty: None });
        let mut parts = vec![(0, 1)];
        if with_message {
            let end = self.intern_text("\n");
            let end = make(&mut instrs, |dst, id| Instr::StringAddr { dst, str_id: id as StringId }, end as i64);
            parts.push((2, 3));
            parts.push((end, make(&mut instrs, number, 1)));
        }
        for (text, len) in parts {
            let count = make(&mut instrs, |dst, id| Instr::GlobalAddr { dst, global_id: id as GlobalId }, written as i64);
            let nothing = make(&mut instrs, number, 0);
            let args = [handle, text, len, count, nothing].map(|v| (v, IrTy::I64)).to_vec();
            instrs.push(Instr::CallExtern { dst: None, extern_id: write, args, ret_ty: None });
        }
        instrs.push(Instr::CallExtern { dst: None, extern_id: set_page, args: vec![(page, IrTy::I64)], ret_ty: None });
        let one = make(&mut instrs, number, 1);
        instrs.push(Instr::CallExtern { dst: None, extern_id: exit, args: vec![(one, IrTy::I64)], ret_ty: None });
        IrFn {
            pure_fn: false,
            ends: false,
            instead: None,
            id,
            name: if with_message { "strata_panic" } else { "strata_stop" }.to_string(),
            params: (0..count).map(|p| (p, IrTy::I64)).collect(),
            ret_ty: None,
            has_sret: false,
            gives: None,
            outside: false,
            slots: Vec::new(),
            blocks: vec![BasicBlock { id: 0, instrs, term: Terminator::Ret(None) }],
            vreg_types: types,
        }
    }

    fn ensure_kernel32(&mut self, name: &str) -> ExternId {
        if let Some(&id) = self.kernel32.get(name) {
            return id;
        }
        let id = match self.externs.iter().find(|e| e.dll.eq_ignore_ascii_case("kernel32.dll") && e.name == name) {
            Some(e) => e.id,
            None => {
                let id = self.externs.len();
                self.externs.push(IrExtern { id, dll: "kernel32.dll".to_string(), name: name.to_string() });
                id
            }
        };
        self.kernel32.insert(name.to_string(), id);
        id
    }

    /// A message the compiler composes (with a file name in it, say): stored as its UTF-8
    /// bytes. Source string literals hold one byte per `char` and go through `intern_string`.
    fn intern_text(&mut self, text: &str) -> StringId {
        let as_bytes: String = text.bytes().map(char::from).collect();
        self.intern_string(&as_bytes)
    }

    /// Where `ty`'s description sits: the descriptions' global and the offset in it. The first
    /// request makes the global; its contents are written once every function is lowered
    /// (`finish_type_infos`), since only then are all the types asked for known.
    fn type_info_at(&mut self, ty: &Ty) -> (GlobalId, usize) {
        let r = self.prog.reflect.expect("`type_info` is checked against std.reflect");
        let header = self.prog.types.structs[r.type_info].size;
        let index = self.type_info_index(ty);
        let global = match self.type_info_global {
            Some(g) => g,
            None => {
                let id = self.globals.len();
                self.globals.push(IrGlobal {
                    id,
                    name: "strata_type_info".to_string(),
                    size: 8,
                    init_bytes: vec![0; 8],
                    init_str: None,
                    init_strs: Vec::new(),
                    init_fns: Vec::new(),
                    init_self: Vec::new(),
                    read_only: true,
                    align: 8,
                    thread_local: false,
                });
                self.type_info_global = Some(id);
                id
            }
        };
        (global, index * header)
    }

    /// The descriptions' global, once a description has been asked for.
    pub(crate) fn type_info_global(&self) -> Option<GlobalId> {
        self.type_info_global
    }

    /// How many types are described so far, those reached included once finished.
    pub(crate) fn type_info_count(&self) -> usize {
        self.type_infos.len()
    }

    fn type_info_index(&mut self, ty: &Ty) -> usize {
        if let Some(&i) = self.type_info_ids.get(ty) {
            return i;
        }
        let i = self.type_infos.len();
        self.type_infos.push(ty.clone());
        self.type_info_ids.insert(ty.clone(), i);
        i
    }

    /// Write every description asked for, and those of the types they reach, into the
    /// descriptions' global: the `TypeInfo` headers first, in the order they were asked for,
    /// then the fields, variants and names they point at. Each record is written where
    /// `std.reflect`'s own declaration of it puts each field, found by name.
    pub(crate) fn finish_type_infos(&mut self) {
        let (Some(global), Some(r)) = (self.type_info_global, self.prog.reflect) else {
            return;
        };
        let types = self.prog.types;
        let mut i = 0;
        while i < self.type_infos.len() {
            let ty = self.type_infos[i].clone();
            for t in describe_type(types, &ty).reaches() {
                self.type_info_index(&t);
            }
            i += 1;
        }
        let info = &types.structs[r.type_info];
        let field = &types.structs[r.field];
        let variant = &types.structs[r.variant];
        let step = &types.structs[r.step];
        let op_tag_bytes = types.tag_size(&Ty::Union(r.op));
        let op_tag = |name: &str| -> i64 {
            types.unions[r.op].variants.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("std.reflect's Op has no `{name}`")).tag
        };
        let at = |s: &crate::types::StructDef, name: &str| -> usize {
            s.fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("std.reflect's {} has no `{name}`", s.name)).offset
        };
        let kind_tag_bytes = types.tag_size(&Ty::Union(r.kind));
        let kind_tag = |name: &str| -> i64 {
            types.unions[r.kind].variants.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("std.reflect's Kind has no `{name}`")).tag
        };
        let n = self.type_infos.len();
        let mut blob = Blob { bytes: vec![0; n * info.size], ptrs: Vec::new() };
        let header_of = |ids: &HashMap<Ty, usize>, t: &Ty| ids[t] * info.size;
        for (index, ty) in self.type_infos.iter().enumerate() {
            let d = describe_type(types, ty);
            let base = index * info.size;
            blob.int(base + at(info, "kind"), kind_tag(d.kind), kind_tag_bytes);
            blob.text(base + at(info, "name"), &types.display_ty(ty));
            blob.int(base + at(info, "size"), types.size_of(ty) as i64, 8);
            blob.int(base + at(info, "align"), types.align_of(ty) as i64, 8);
            blob.int(base + at(info, "len"), d.len, 8);
            blob.int(base + at(info, "tag_size"), d.tag_size, 8);
            blob.int(base + at(info, "tag_signed"), i64::from(types.tag_signed(ty.base())), 1);
            blob.int(base + at(info, "flag_at"), d.flag_at, 8);
            if let Some(e) = &d.elem {
                blob.ptr(base + at(info, "elem"), header_of(&self.type_info_ids, e));
            }
            if let Some(b) = &d.base {
                blob.ptr(base + at(info, "base"), header_of(&self.type_info_ids, b));
            }
            let write_fields = |blob: &mut Blob, list: &[FieldDesc]| -> usize {
                let start = blob.reserve(list.len() * field.size);
                for (k, f) in list.iter().enumerate() {
                    let rec = start + k * field.size;
                    blob.text(rec + at(field, "name"), &f.name);
                    blob.int(rec + at(field, "offset"), f.offset as i64, 8);
                    blob.ptr(rec + at(field, "info"), header_of(&self.type_info_ids, &f.ty));
                    blob.int(rec + at(field, "bit_offset"), f.bits.map_or(0, |b| b.0 as i64), 8);
                    blob.int(rec + at(field, "bit_width"), f.bits.map_or(0, |b| b.1 as i64), 8);
                }
                start
            };
            let write_plan = |blob: &mut Blob, list: &[StepDesc]| -> usize {
                let start = blob.reserve(list.len() * step.size);
                for (k, s) in list.iter().enumerate() {
                    let rec = start + k * step.size;
                    blob.int(rec + at(step, "op"), op_tag(s.op), op_tag_bytes);
                    blob.int(rec + at(step, "offset"), s.offset as i64, 8);
                    blob.int(rec + at(step, "len"), s.len as i64, 8);
                    if let Some(t) = &s.info {
                        blob.ptr(rec + at(step, "info"), header_of(&self.type_info_ids, t));
                    }
                }
                start
            };
            let plan_at = write_plan(&mut blob, &d.plan);
            blob.slice(base + at(info, "plan"), plan_at, d.plan.len());
            blob.int(base + at(info, "plain"), i64::from(d.plain), 1);
            let fields_at = write_fields(&mut blob, &d.fields);
            blob.slice(base + at(info, "fields"), fields_at, d.fields.len());
            let variants_at = blob.reserve(d.variants.len() * variant.size);
            for (k, v) in d.variants.iter().enumerate() {
                let rec = variants_at + k * variant.size;
                blob.text(rec + at(variant, "name"), &v.name);
                blob.int(rec + at(variant, "tag"), v.tag, 8);
                let payload_at = write_fields(&mut blob, &v.fields);
                blob.slice(rec + at(variant, "fields"), payload_at, v.fields.len());
                let vplan_at = write_plan(&mut blob, &v.plan);
                blob.slice(rec + at(variant, "plan"), vplan_at, v.plan.len());
            }
            blob.slice(base + at(info, "variants"), variants_at, d.variants.len());
        }
        let g = &mut self.globals[global];
        g.size = blob.bytes.len().max(8);
        blob.bytes.resize(g.size, 0);
        g.init_bytes = blob.bytes;
        g.init_self = blob.ptrs;
    }

    fn intern_string(&mut self, s: &str) -> StringId {
        let raw: Vec<u8> = s.chars().map(|c| c as u8).collect();
        if let Some(&id) = self.string_map.get(&raw) {
            return id;
        }
        let id = self.strings.len();
        self.strings.push(raw.clone());
        self.string_map.insert(raw, id);
        id
    }

    fn ir_ty_of(ty: &Ty) -> IrTy {
        match ty {
            Ty::F32 => IrTy::F32,
            Ty::F64 => IrTy::F64,
            _ => IrTy::I64,
        }
    }

    fn mem_size_of(ty: &Ty) -> MemSize {
        mem_size_of(ty)
    }

    pub fn lower_fn(&mut self, f: &TypedFn) -> IrFn {
        if f.conv.is_foreign() {
            return self.lower_foreign_fn(f);
        }
        let has_sret = f.ret.is_aggregate();
        let ret_ty = if f.ret == Ty::Void || has_sret {
            None
        } else {
            Some(Self::ir_ty_of(&f.ret))
        };

        let ir_fn = IrFn {
            pure_fn: false,
            ends: false, instead: f.instead,
            id: f.id,
            name: f.name.clone(),
            params: Vec::new(),
            ret_ty,
            has_sret,
            gives: crate::given::gives(self.prog.types, &f.ret),
            outside: false,
            slots: Vec::new(),
            blocks: vec![BasicBlock {
                id: 0,
                instrs: Vec::new(),
                term: Terminator::None,
            }],
            vreg_types: Vec::new(),
        };

        let mut b = FnBuilder {
            lowerer: self,
            ir_fn,
            source_path: f.file.clone(),
            cur_bb: 0,
            ret_ty_ast: f.ret.clone(),
            sret_vreg: None,
            foreign_ret: None,
            var_scopes: vec![HashMap::new()],
            defer_scopes: vec![Vec::new()],
            loop_stack: Vec::new(),
            last_pos: None,
        };

        if has_sret {
            let sr = b.new_vreg(IrTy::I64);
            b.ir_fn.params.push((sr, IrTy::I64));
            b.sret_vreg = Some(sr);
        }

        // Allocate stack slots for all parameters so they can have addresses taken (`&param`)
        for (pname, pty) in &f.params {
            // A 16-byte value arrives in two integer arguments; it is stored into the
            // parameter's slot, so the rest of the function sees it as before.
            if passed_in_two_registers(b.lowerer.prog.types, pty) {
                let lo = b.new_vreg(IrTy::I64);
                let hi = b.new_vreg(IrTy::I64);
                b.ir_fn.params.push((lo, IrTy::I64));
                b.ir_fn.params.push((hi, IrTy::I64));
                let slot = b.new_slot(16, 8);
                b.declare_local(slot, pname, pty);
                let saddr = b.new_vreg(IrTy::I64);
                b.emit(Instr::SlotAddr { dst: saddr, slot });
                b.emit(Instr::Store { addr: saddr, val: lo, size: MemSize::B8 });
                let haddr = b.new_vreg(IrTy::I64);
                b.emit(Instr::AddImm { dst: haddr, src: saddr, imm: 8 });
                b.emit(Instr::Store { addr: haddr, val: hi, size: MemSize::B8 });
                b.var_scopes[0].insert(pname.clone(), (slot, pty.clone()));
                continue;
            }
            let pr = b.new_vreg(if pty.is_aggregate() {
                IrTy::I64
            } else {
                Self::ir_ty_of(pty)
            });
            b.ir_fn.params.push((
                pr,
                if pty.is_aggregate() {
                    IrTy::I64
                } else {
                    Self::ir_ty_of(pty)
                },
            ));

            let sz = b.lowerer.prog.types.size_of(pty).max(1);
            let align = b.lowerer.prog.types.align_of(pty);
            let slot = b.new_slot(sz, align);
            b.name_slot(slot, format!("parameter `{pname}`"));
            b.declare_local(slot, pname, pty);
            let saddr = b.new_vreg(IrTy::I64);
            b.emit(Instr::SlotAddr { dst: saddr, slot });
            if pty.is_aggregate() {
                b.emit(Instr::MemCopy {
                    dst: saddr,
                    src: pr,
                    size: sz,
                });
            } else {
                b.emit(Instr::Store {
                    addr: saddr,
                    val: pr,
                    size: Self::mem_size_of(pty),
                });
            }
            b.var_scopes[0].insert(pname.clone(), (slot, pty.clone()));
        }

        b.lower_block(&f.body);

        if matches!(b.ir_fn.blocks[b.cur_bb].term, Terminator::None) {
            b.emit_defers_from(0, false);
            if f.ret == Ty::Void || has_sret {
                b.set_term(Terminator::Ret(None));
            } else {
                let z = b.new_vreg(Self::ir_ty_of(&f.ret));
                if f.ret.is_float() {
                    b.emit(Instr::ConstFloat { dst: z, val: 0.0 });
                } else {
                    b.emit(Instr::ConstInt { dst: z, val: 0 });
                }
                b.set_term(Terminator::Ret(Some((z, Self::ir_ty_of(&f.ret)))));
            }
        }

        // The interpreters run a body, which is what it means; but for these two it is too long.
        if matches!(f.instead, Some(Instead::One(MathOp::Sqrt | MathOp::Fma, _))) {
            b.ir_fn.put_instead();
        }
        b.ir_fn
    }

    /// A Strata function compiled in a foreign calling convention (`extern fn`, or a wrapper
    /// handing a function to foreign code): its parameters arrive, and its result leaves, as
    /// `arg_pass` and `ret_pass` say for that convention.
    fn lower_foreign_fn(&mut self, f: &TypedFn) -> IrFn {
        let conv = f.conv;
        let rp = ret_pass(self.prog.types, &f.ret, conv);
        let ret_ty = match rp {
            RetPass::Void => None,
            RetPass::Scalar => Some(Self::ir_ty_of(&f.ret)),
            // The record's bytes, or the hidden pointer handed back, in RAX.
            RetPass::Bytes(_) | RetPass::Hidden { .. } => Some(IrTy::I64),
            RetPass::Numbers => unreachable!("Strata's own rule"),
        };
        let ir_fn = IrFn {
            pure_fn: false,
            ends: false,
            instead: None,
            id: f.id,
            name: f.name.clone(),
            params: Vec::new(),
            ret_ty,
            // The hidden pointer is handled here, not by the Strata rules for one.
            has_sret: false,
            gives: None,
            outside: false,
            slots: Vec::new(),
            blocks: vec![BasicBlock { id: 0, instrs: Vec::new(), term: Terminator::None }],
            vreg_types: Vec::new(),
        };
        let mut b = FnBuilder {
            lowerer: self,
            ir_fn,
            source_path: f.file.clone(),
            cur_bb: 0,
            ret_ty_ast: f.ret.clone(),
            sret_vreg: None,
            foreign_ret: Some(rp),
            var_scopes: vec![HashMap::new()],
            defer_scopes: vec![Vec::new()],
            loop_stack: Vec::new(),
            last_pos: None,
        };
        let hidden = |b: &mut FnBuilder| {
            let h = b.new_vreg(IrTy::I64);
            b.ir_fn.params.push((h, IrTy::I64));
            b.sret_vreg = Some(h);
        };
        if rp == (RetPass::Hidden { after_this: false }) {
            hidden(&mut b);
        }
        for (index, (pname, pty)) in f.params.iter().enumerate() {
            let sz = b.lowerer.prog.types.size_of(pty).max(1);
            let align = b.lowerer.prog.types.align_of(pty);
            let slot = b.new_slot(sz, align);
            b.name_slot(slot, format!("parameter `{pname}`"));
            b.declare_local(slot, pname, pty);
            let saddr = b.new_vreg(IrTy::I64);
            match arg_pass(b.lowerer.prog.types, pty, conv) {
                ArgPass::Scalar => {
                    let pr = b.new_vreg(Self::ir_ty_of(pty));
                    b.ir_fn.params.push((pr, Self::ir_ty_of(pty)));
                    b.emit(Instr::SlotAddr { dst: saddr, slot });
                    // Stored at its own width: the caller may leave the upper bits undefined.
                    b.emit(Instr::Store { addr: saddr, val: pr, size: Self::mem_size_of(pty) });
                }
                ArgPass::Bytes(size) => {
                    let pr = b.new_vreg(IrTy::I64);
                    b.ir_fn.params.push((pr, IrTy::I64));
                    b.emit(Instr::SlotAddr { dst: saddr, slot });
                    b.emit(Instr::Store { addr: saddr, val: pr, size });
                }
                ArgPass::Address | ArgPass::Pair => {
                    let pr = b.new_vreg(IrTy::I64);
                    b.ir_fn.params.push((pr, IrTy::I64));
                    b.emit(Instr::SlotAddr { dst: saddr, slot });
                    b.emit(Instr::MemCopy { dst: saddr, src: pr, size: sz });
                }
            }
            b.var_scopes[0].insert(pname.clone(), (slot, pty.clone()));
            if index == 0 && rp == (RetPass::Hidden { after_this: true }) {
                hidden(&mut b);
            }
        }
        if let RetPass::Bytes(_) = rp {
            // The result is built in a slot of the function's own and read out at each return.
            let size = b.lowerer.prog.types.size_of(&f.ret);
            let align = b.lowerer.prog.types.align_of(&f.ret);
            let slot = b.new_slot(size, align);
            let addr = b.new_vreg(IrTy::I64);
            b.emit(Instr::SlotAddr { dst: addr, slot });
            b.sret_vreg = Some(addr);
        }

        b.lower_block(&f.body);

        if matches!(b.ir_fn.blocks[b.cur_bb].term, Terminator::None) {
            b.emit_defers_from(0, false);
            match rp {
                RetPass::Void => b.set_term(Terminator::Ret(None)),
                // A record result was returned on every path: this end is never reached.
                _ => {
                    let ty = b.ir_fn.ret_ty.unwrap_or(IrTy::I64);
                    let z = b.new_vreg(ty);
                    if ty == IrTy::I64 {
                        b.emit(Instr::ConstInt { dst: z, val: 0 });
                    } else {
                        b.emit(Instr::ConstFloat { dst: z, val: 0.0 });
                    }
                    b.set_term(Terminator::Ret(Some((z, ty))));
                }
            }
        }
        b.ir_fn
    }
}

// ------------------------------------------------------------------ calling conventions
//
// Every rule for how a value crosses a call lives here. A call in a foreign convention, a
// Strata function compiled in one, and the wrappers between conventions all ask these two
// functions. The foreign conventions are the Windows x64 convention: it is also the platform
// C convention on Windows. Another target's C convention would be another arm here.

/// How a value crosses a call as an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgPass {
    /// A scalar, in a register or stack slot of its own type.
    Scalar,
    /// A record's bytes in one integer register.
    Bytes(MemSize),
    /// The address of a copy the caller makes.
    Address,
    /// A 16-byte record as two integer arguments (the Strata convention only).
    Pair,
}

/// How a number of this type is kept in memory.
pub(crate) fn mem_size_of(ty: &Ty) -> MemSize {
    match ty {
        Ty::Bool | Ty::I8 | Ty::U8 => MemSize::B1,
        Ty::I16 | Ty::U16 => MemSize::B2,
        Ty::I32 | Ty::U32 => MemSize::B4,
        Ty::F32 => MemSize::F32,
        Ty::F64 => MemSize::F64,
        _ => MemSize::B8,
    }
}

/// How a result comes back from a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetPass {
    Void,
    /// A scalar in RAX or XMM0.
    Scalar,
    /// A record's bytes in RAX.
    Bytes(MemSize),
    /// Through a pointer the caller passes: the first argument, or the second (right after
    /// `this`) for a C++ or COM method. A foreign callee hands the pointer back in RAX.
    Hidden { after_this: bool },
    /// A record of a few numbers, each in a register (the Strata convention only).
    Numbers,
}

/// The register width of a record Windows x64 passes in a register: exactly 1, 2, 4 or 8
/// bytes. Any other size goes by address.
fn register_sized(size: usize) -> Option<MemSize> {
    match size {
        1 => Some(MemSize::B1),
        2 => Some(MemSize::B2),
        4 => Some(MemSize::B4),
        8 => Some(MemSize::B8),
        _ => None,
    }
}

pub(crate) fn arg_pass(types: &TypeTable, ty: &Ty, conv: CallConv) -> ArgPass {
    if !ty.is_aggregate() {
        return ArgPass::Scalar;
    }
    match conv {
        CallConv::Strata => {
            if passed_in_two_registers(types, ty) {
                ArgPass::Pair
            } else {
                ArgPass::Address
            }
        }
        CallConv::C | CallConv::Win64 | CallConv::Com => match register_sized(types.size_of(ty)) {
            Some(size) => ArgPass::Bytes(size),
            None => ArgPass::Address,
        },
    }
}

pub(crate) fn ret_pass(types: &TypeTable, ty: &Ty, conv: CallConv) -> RetPass {
    if *ty == Ty::Void {
        return RetPass::Void;
    }
    if !ty.is_aggregate() {
        return RetPass::Scalar;
    }
    match conv {
        CallConv::Strata if crate::given::gives(types, ty).is_some() => RetPass::Numbers,
        CallConv::Strata => RetPass::Hidden { after_this: false },
        CallConv::C | CallConv::Win64 => match register_sized(types.size_of(ty)) {
            Some(size) => RetPass::Bytes(size),
            None => RetPass::Hidden { after_this: false },
        },
        // A C++ member function returns every record through the hidden pointer.
        CallConv::Com => RetPass::Hidden { after_this: true },
    }
}

/// Whether a function of these parameter and result types is called the same way, register
/// for register, in conventions `a` and `b`: then a function of one can be handed over where
/// the other is expected without a wrapper.
pub(crate) fn same_machine_signature(types: &TypeTable, params: &[Ty], ret: &Ty, a: CallConv, b: CallConv) -> bool {
    params.iter().all(|p| arg_pass(types, p, a) == arg_pass(types, p, b)) && ret_pass(types, ret, a) == ret_pass(types, ret, b)
}

/// Whether a value of this type crosses a Strata call as two 8-byte integer arguments
/// instead of by address: a 16-byte aggregate (`str`, a slice, an interface, a struct of
/// two words). Both sides of every internal call, and the export wrappers, use this rule.
pub(crate) fn passed_in_two_registers(types: &TypeTable, ty: &Ty) -> bool {
    ty.is_aggregate() && types.size_of(ty) == 16 && types.align_of(ty) <= 8
}

/// Give every export that takes or returns an aggregate a wrapper that follows the Windows
/// x64 convention, and export the wrapper in its place.
///
/// A Strata function takes every aggregate by address and returns one through a hidden first
/// argument. Windows passes an aggregate of 1, 2, 4 or 8 bytes by value in a register and
/// returns one in RAX, and returns the hidden pointer of a larger one in RAX. Code in another
/// object or using a DLL calls an export the Windows way (`extern` calls are lowered so), so
/// without the wrapper it hands over a value where an address is expected. The function itself
/// keeps the Strata convention, since Strata code in the same object calls it directly.
pub fn add_export_wrappers(ir: &mut IrProgram, prog: &TypedProgram) {
    let in_register = |ty: &Ty| -> Option<MemSize> {
        if !ty.is_aggregate() {
            return None;
        }
        match prog.types.size_of(ty) {
            1 => Some(MemSize::B1),
            2 => Some(MemSize::B2),
            4 => Some(MemSize::B4),
            8 => Some(MemSize::B8),
            _ => None,
        }
    };
    for export in 0..ir.dll_exports.len() {
        let fid = ir.dll_exports[export].1;
        let Some(f) = prog.functions.iter().find(|f| f.id == fid) else {
            continue;
        };
        if f.conv.is_foreign() {
            continue;
        }
        if !f.ret.is_aggregate()
            && f.params.iter().all(|(_, ty)| in_register(ty).is_none() && !passed_in_two_registers(&prog.types, ty))
        {
            ir.functions[fid].outside = true;
            continue;
        }
        let mut w = IrFn {
            pure_fn: false,
            ends: false,
            instead: None,
            id: ir.functions.len(),
            name: format!("{}__c_abi", f.name),
            params: Vec::new(),
            ret_ty: None,
            has_sret: false,
            gives: None,
            outside: true,
            slots: Vec::new(),
            blocks: Vec::new(),
            vreg_types: Vec::new(),
        };
        fn vreg(w: &mut IrFn, ty: IrTy) -> VReg {
            w.vreg_types.push(ty);
            w.vreg_types.len() - 1
        }
        fn slot(w: &mut IrFn, size: usize, align: usize) -> SlotId {
            let id = w.slots.len();
            w.slots.push(StackSlot { id, size: size.max(1), align: align.max(1), name: None, local: None });
            id
        }
        let mut instrs = Vec::new();
        let mut args = Vec::new();
        // Where the result goes: a slot of the wrapper's, read back into RAX, or the
        // caller's memory, whose address the wrapper hands back in RAX.
        let mut result_slot = None;
        let mut result_ptr = None;
        if f.ret.is_aggregate() {
            match in_register(&f.ret) {
                Some(size) => {
                    let s = slot(&mut w, prog.types.size_of(&f.ret), prog.types.align_of(&f.ret));
                    let a = vreg(&mut w, IrTy::I64);
                    instrs.push(Instr::SlotAddr { dst: a, slot: s });
                    args.push((a, IrTy::I64));
                    result_slot = Some((a, size));
                }
                None => {
                    let p = vreg(&mut w, IrTy::I64);
                    w.params.push((p, IrTy::I64));
                    args.push((p, IrTy::I64));
                    result_ptr = Some(p);
                }
            }
        }
        for (_, ty) in &f.params {
            if let Some(size) = in_register(ty) {
                // Arrives as its bytes; the function wants the address of a copy.
                let p = vreg(&mut w, IrTy::I64);
                w.params.push((p, IrTy::I64));
                let s = slot(&mut w, prog.types.size_of(ty), prog.types.align_of(ty));
                let a = vreg(&mut w, IrTy::I64);
                instrs.push(Instr::SlotAddr { dst: a, slot: s });
                instrs.push(Instr::Store { addr: a, val: p, size });
                args.push((a, IrTy::I64));
            } else if passed_in_two_registers(&prog.types, ty) {
                // Arrives by address, as Windows passes 16 bytes; the function wants its
                // two halves.
                let p = vreg(&mut w, IrTy::I64);
                w.params.push((p, IrTy::I64));
                let lo = vreg(&mut w, IrTy::I64);
                instrs.push(Instr::Load { dst: lo, addr: p, size: MemSize::B8, signed: false });
                let ha = vreg(&mut w, IrTy::I64);
                instrs.push(Instr::AddImm { dst: ha, src: p, imm: 8 });
                let hi = vreg(&mut w, IrTy::I64);
                instrs.push(Instr::Load { dst: hi, addr: ha, size: MemSize::B8, signed: false });
                args.push((lo, IrTy::I64));
                args.push((hi, IrTy::I64));
            } else {
                let t = if ty.is_aggregate() { IrTy::I64 } else { IrLowerer::ir_ty_of(ty) };
                let p = vreg(&mut w, t);
                w.params.push((p, t));
                args.push((p, t));
            }
        }
        let term = if f.ret.is_aggregate() {
            instrs.push(Instr::Call { dst: None, fn_id: fid, args, ret_ty: None });
            w.ret_ty = Some(IrTy::I64);
            match (result_slot, result_ptr) {
                (Some((addr, size)), _) => {
                    let v = vreg(&mut w, IrTy::I64);
                    instrs.push(Instr::Load { dst: v, addr, size, signed: false });
                    Terminator::Ret(Some((v, IrTy::I64)))
                }
                (None, Some(p)) => Terminator::Ret(Some((p, IrTy::I64))),
                (None, None) => unreachable!("an aggregate result goes somewhere"),
            }
        } else if f.ret == Ty::Void {
            instrs.push(Instr::Call { dst: None, fn_id: fid, args, ret_ty: None });
            Terminator::Ret(None)
        } else {
            let t = IrLowerer::ir_ty_of(&f.ret);
            let d = vreg(&mut w, t);
            instrs.push(Instr::Call { dst: Some(d), fn_id: fid, args, ret_ty: Some(t) });
            w.ret_ty = Some(t);
            Terminator::Ret(Some((d, t)))
        };
        w.blocks.push(BasicBlock { id: 0, instrs, term });
        ir.dll_exports[export].1 = w.id;
        ir.functions.push(w);
    }
}

/// How many elements an operation on whole arrays is written out for, one after another; for more it
/// is a loop.
const WRITTEN_OUT: usize = 16;

/// How many elements are all worked out before any is written.
const ALL_FIRST: usize = 8;

/// What an element of arithmetic on arrays is made of (`FnBuilder::operands`).
enum Operand<'e> {
    /// The same for every element.
    Number(VReg),
    /// An array's, whose elements are of type `of`.
    Array { at: VReg, of: &'e Ty },
    Binary { op: (BinaryOp, bool, usize), of: &'e Ty, to: &'e Ty, sides: Box<(Operand<'e>, Operand<'e>)> },
    Unary { op: UnaryOp, of: &'e Ty, x: Box<Operand<'e>> },
    Cast { from: &'e Ty, to: &'e Ty, x: Box<Operand<'e>> },
    /// A function of `std.math`, of numbers.
    Call { fn_id: FnId, args: Vec<Operand<'e>> },
}

/// Whether `e` is an array worked out an element at a time: an operator on arrays, a cast of one, or a
/// function of numbers called with one.
fn element_by_element(e: &TypedExpr, functions: &[TypedFn]) -> bool {
    use TypedExprKind as K;
    matches!(e.ty, Ty::Array { .. })
        && match &e.kind {
            K::Binary { .. } | K::Unary { .. } | K::Cast { .. } => true,
            K::Call { fn_id, .. } => !functions[*fn_id].ret.is_aggregate(),
            _ => false,
        }
}

/// The operator of `x op= y`, and whether it is meant to wrap.
fn compound_operator(op: AssignOp) -> (BinaryOp, bool) {
    match op {
        AssignOp::AddAssign => (BinaryOp::Add, false),
        AssignOp::SubAssign => (BinaryOp::Sub, false),
        AssignOp::MulAssign => (BinaryOp::Mul, false),
        AssignOp::AddWrapAssign => (BinaryOp::Add, true),
        AssignOp::SubWrapAssign => (BinaryOp::Sub, true),
        AssignOp::MulWrapAssign => (BinaryOp::Mul, true),
        AssignOp::DivAssign => (BinaryOp::Div, false),
        AssignOp::ModAssign => (BinaryOp::Mod, false),
        AssignOp::BitAndAssign => (BinaryOp::BitAnd, false),
        AssignOp::BitOrAssign => (BinaryOp::BitOr, false),
        AssignOp::BitXorAssign => (BinaryOp::BitXor, false),
        AssignOp::ShlAssign => (BinaryOp::Shl, false),
        AssignOp::ShrAssign => (BinaryOp::Shr, false),
        AssignOp::Assign => unreachable!("it has no operator"),
    }
}

/// The type of the numbers of an array, or of a number.
fn number_of(ty: &Ty) -> &Ty {
    if let Ty::Array { elem, .. } = ty { elem } else { ty }
}

/// Whether `e` names memory, which may come to hold something else.
fn is_storage(e: &TypedExpr) -> bool {
    use TypedExprKind as K;
    matches!(e.kind, K::Local(_) | K::Global(_) | K::Field { .. } | K::Index { .. } | K::Deref(_))
}

/// Whether working `e` out writes nothing.
fn only_reads(e: &TypedExpr, functions: &[TypedFn]) -> bool {
    use TypedExprKind as K;
    let reads = |e: &TypedExpr| only_reads(e, functions);
    match &e.kind {
        K::Int(_) | K::Float(_) | K::Bool(_) | K::Char(_) | K::Str(_) | K::Null | K::Local(_) | K::Global(_) | K::FnRef(_) => true,
        K::Unary { expr: x, .. } | K::Cast { expr: x, .. } | K::Field { base: x, .. } | K::Deref(x) | K::AddrOf(x) | K::SlicePtr(x) | K::SliceLen(x) => reads(x),
        K::Binary { left, right, .. } => reads(left) && reads(right),
        K::Index { base, index } => reads(base) && reads(index),
        K::ArrayLit(items) => items.iter().all(reads),
        K::ArrayRepeat { val, .. } => reads(val),
        // A function of `std.math` writes nothing.
        K::Call { args, .. } if element_by_element(e, functions) => args.iter().all(reads),
        _ => false,
    }
}

/// Whether two expressions name the same memory for certain.
fn same_place(a: &TypedExpr, b: &TypedExpr) -> bool {
    use TypedExprKind as K;
    match (&a.kind, &b.kind) {
        (K::Local(a), K::Local(b)) => a == b,
        (K::Global(a), K::Global(b)) => a == b,
        (K::Int(a), K::Int(b)) => a == b,
        (K::Deref(a), K::Deref(b)) | (K::SlicePtr(a), K::SlicePtr(b)) => same_place(a, b),
        (K::Field { base: a, offset: i, is_ptr_auto_deref: p }, K::Field { base: b, offset: j, is_ptr_auto_deref: q }) => i == j && p == q && same_place(a, b),
        (K::Index { base: a, index: i }, K::Index { base: b, index: j }) => same_place(a, b) && same_place(i, j),
        _ => false,
    }
}

/// Whether each element of `value`, arithmetic on arrays, can be written to `target` before the next is
/// worked out: every array it reads is there itself, element for element, or somewhere else.
fn elements_stay_put(value: &TypedExpr, target: &TypedExpr, functions: &[TypedFn]) -> bool {
    use TypedExprKind as K;
    let stay = |e: &TypedExpr| elements_stay_put(e, target, functions);
    let Ty::Array { len, .. } = &value.ty else { return true };
    match &value.kind {
        _ if *len <= ALL_FIRST => true,
        K::Binary { left, right, .. } => stay(left) && stay(right),
        K::Unary { expr, .. } | K::Cast { expr, .. } => stay(expr),
        K::Call { args, .. } if element_by_element(value, functions) => args.iter().all(stay),
        _ if is_storage(value) => same_place(value, target) || !reads_storage(value, &assign_root(target)),
        // Made in memory of its own before any element is written.
        _ => true,
    }
}

/// What an assignment target's storage is rooted in.
enum AssignRoot<'t> {
    Local(&'t str),
    Global(GlobalId),
    /// Reached through a pointer or slice, so any memory the value reads might be it.
    Pointer,
}

fn assign_root(target: &TypedExpr) -> AssignRoot<'_> {
    match &target.kind {
        TypedExprKind::Local(name) => AssignRoot::Local(name),
        TypedExprKind::Global(gid) => AssignRoot::Global(*gid),
        TypedExprKind::Field {
            base,
            is_ptr_auto_deref: false,
            ..
        } => assign_root(base),
        TypedExprKind::Index { base, .. } if matches!(base.ty, Ty::Array { .. }) => {
            assign_root(base)
        }
        _ => AssignRoot::Pointer,
    }
}

/// Whether an aggregate `value` can be built directly in `target`'s memory.
///
/// False when building it could read the target after part of it has been overwritten:
/// `s = S { a: s.b, b: s.a }`, `arr = [arr[1], arr[0]]`, or `s = f(&s)` where the callee
/// writes its result while still reading through the pointer.
fn value_builds_safely_in(value: &TypedExpr, target: &TypedExpr, functions: &[TypedFn]) -> bool {
    match &value.kind {
        // One `MemCopy` from another place.
        TypedExprKind::Local(_)
        | TypedExprKind::Global(_)
        | TypedExprKind::Field { .. }
        | TypedExprKind::Index { .. }
        | TypedExprKind::Deref(_) => true,
        // Every read happens before the first write (`rest = rest[n..]`).
        TypedExprKind::Str(_)
        | TypedExprKind::SliceExpr { .. }
        | TypedExprKind::MakeInterface { .. } => true,
        _ if element_by_element(value, functions) => elements_stay_put(value, target, functions),
        _ => !reads_storage(value, &assign_root(target)),
    }
}

/// True if evaluating `e` might read the storage `root` names.
///
/// Conservative: a call or a read through a pointer always counts, because the lowering
/// does not know which locals have had their address taken.
fn reads_storage(e: &TypedExpr, root: &AssignRoot) -> bool {
    use TypedExprKind as K;
    match &e.kind {
        K::BitField { .. } => unreachable!("the checker rewrites bit fields before lowering"),
        K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::FnRef(_) | K::ExternRef(_) => {
            false
        }
        K::Local(name) => match root {
            AssignRoot::Local(r) => r == name,
            AssignRoot::Global(_) => false,
            AssignRoot::Pointer => true,
        },
        K::Global(gid) => match root {
            AssignRoot::Global(r) => r == gid,
            AssignRoot::Local(_) => false,
            AssignRoot::Pointer => true,
        },
        K::Field {
            base,
            is_ptr_auto_deref,
            ..
        } => *is_ptr_auto_deref || reads_storage(base, root),
        K::Index { base, index } => {
            !matches!(base.ty, Ty::Array { .. })
                || reads_storage(base, root)
                || reads_storage(index, root)
        }
        K::Deref(_) => true,
        K::SlicePtr(base) | K::SliceLen(base) => reads_storage(base, root),
        K::Unary { expr, .. } | K::Cast { expr, .. } | K::OptWrap(expr) | K::OptHas(expr) | K::OptValue(expr) => {
            reads_storage(expr, root)
        }
        K::Binary { left, right, .. } => reads_storage(left, root) || reads_storage(right, root),
        K::Bits { x, n, .. } => reads_storage(x, root) || reads_storage(n, root),
        K::AddrOf(place) => address_reads_storage(place, root),
        K::SliceExpr { base, start, end } => {
            let base_reads = if matches!(base.ty, Ty::Array { .. }) {
                address_reads_storage(base, root)
            } else {
                reads_storage(base, root)
            };
            base_reads
                || start.as_deref().is_some_and(|s| reads_storage(s, root))
                || end.as_deref().is_some_and(|x| reads_storage(x, root))
        }
        K::StructLit { fields, .. } => fields.iter().any(|(_, f)| reads_storage(f, root)),
        K::UnionLit { payloads, .. } => payloads.iter().any(|(_, p)| reads_storage(p, root)),
        K::ArrayLit(elems) => elems.iter().any(|x| reads_storage(x, root)),
        K::ArrayRepeat { val, .. } => reads_storage(val, root),
        K::Ok(None) => false,
        K::Ok(Some(inner)) | K::Err(inner) => reads_storage(inner, root),
        K::MakeInterface { data_ptr, .. } => reads_storage(data_ptr, root),
        K::IfExpr {
            cond,
            then_expr,
            else_expr,
        } => {
            reads_storage(cond, root)
                || reads_storage(then_expr, root)
                || reads_storage(else_expr, root)
        }
        K::MatchExpr { scrutinee, arms } => {
            reads_storage(scrutinee, root)
                || arms.iter().any(|arm| {
                    arm.guard.as_ref().is_some_and(|g| reads_storage(g, root))
                        || reads_storage(&arm.body, root)
                })
        }
        K::Call { .. }
        | K::CallExtern { .. }
        | K::CallIndirect { .. }
        | K::InterfaceCall { .. }
        | K::Try(_)
        | K::Catch { .. }
        | K::Block { .. }
        | K::Intrinsic { .. } => true,
    }
}

/// Like `reads_storage`, for computing the address of place `e` without loading from it.
fn address_reads_storage(e: &TypedExpr, root: &AssignRoot) -> bool {
    match &e.kind {
        TypedExprKind::Local(_) | TypedExprKind::Global(_) => false,
        TypedExprKind::Field {
            base,
            is_ptr_auto_deref: false,
            ..
        } => address_reads_storage(base, root),
        TypedExprKind::Index { base, index } if matches!(base.ty, Ty::Array { .. }) => {
            address_reads_storage(base, root) || reads_storage(index, root)
        }
        _ => reads_storage(e, root),
    }
}

impl<'b, 'a> FnBuilder<'b, 'a> {
    fn new_vreg(&mut self, ty: IrTy) -> VReg {
        let id = self.ir_fn.vreg_types.len();
        self.ir_fn.vreg_types.push(ty);
        id
    }

    fn new_slot(&mut self, size: usize, align: usize) -> SlotId {
        let id = self.ir_fn.slots.len();
        self.ir_fn.slots.push(StackSlot {
            id,
            size: size.max(1),
            align: align.max(1),
            name: None,
            local: None,
        });
        id
    }

    /// Record what `slot` holds, for messages about the frame.
    fn name_slot(&mut self, slot: SlotId, name: String) {
        self.ir_fn.slots[slot].name = Some(name);
    }

    /// Record that `slot` holds local or parameter `name` of type `ty`, for a debugger.
    fn declare_local(&mut self, slot: SlotId, name: &str, ty: &Ty) {
        if self.lowerer.positions && self.lowerer.debug_checks && !self.lowerer.comptime {
            let types = self.lowerer.prog.types;
            let t = self.lowerer.debug_types.describe(types, ty);
            self.ir_fn.slots[slot].local = Some((name.to_string(), t));
        }
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.ir_fn.blocks.len();
        self.ir_fn.blocks.push(BasicBlock {
            id,
            instrs: Vec::new(),
            term: Terminator::None,
        });
        id
    }

    fn emit(&mut self, instr: Instr) {
        self.ir_fn.blocks[self.cur_bb].instrs.push(instr);
    }

    fn set_term(&mut self, term: Terminator) {
        if matches!(self.ir_fn.blocks[self.cur_bb].term, Terminator::None) {
            self.ir_fn.blocks[self.cur_bb].term = term;
        }
    }

    fn is_terminated(&self) -> bool {
        !matches!(self.ir_fn.blocks[self.cur_bb].term, Terminator::None)
    }

    fn lookup_local(&self, name: &str) -> (SlotId, Ty) {
        for s in self.var_scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return v.clone();
            }
        }
        panic!("ICE: local '{}' not found during IR lowering", name);
    }

    /// Run the deferred statements of the scopes from `min_depth` in, innermost and latest
    /// first; `errdefer`s too if the way out returns an error.
    fn emit_defers_from(&mut self, min_depth: usize, on_error: bool) {
        let mut to_run = Vec::new();
        for depth in (min_depth..self.defer_scopes.len()).rev() {
            for (st, error_only) in self.defer_scopes[depth].iter().rev() {
                if on_error || !error_only {
                    to_run.push(st.clone());
                }
            }
        }
        for st in to_run {
            self.lower_stmt(&st);
        }
    }

    /// Run the deferred statements of scope `depth` as it is left by falling out of its end,
    /// which is never an error: its `errdefer`s are dropped.
    fn emit_scope_end_defers(&mut self, depth: usize) {
        if self.is_terminated() {
            return;
        }
        let defers = self.defer_scopes[depth].clone();
        for (d, error_only) in defers.iter().rev() {
            if self.is_terminated() {
                break;
            }
            if !error_only {
                self.lower_stmt(d);
            }
        }
    }

    /// End the function with `Ret(None)` after its result `value` has been written to the
    /// result slot, running the deferred statements: the `errdefer`s too when it is an error.
    /// Whether an error union worked out by a call holds one is known only when it runs, so
    /// both ways out are made, chosen by its tag.
    fn return_through_defers(&mut self, value: &TypedExpr) {
        let pending_on_error = self.defer_scopes.iter().flatten().any(|(_, error_only)| *error_only);
        let on_error = match &value.kind {
            _ if !pending_on_error => Some(false),
            TypedExprKind::Err(_) => Some(true),
            TypedExprKind::Ok(_) => Some(false),
            _ => None,
        };
        if let Some(on_error) = on_error {
            self.emit_defers_from(0, on_error);
            self.set_term(Terminator::Ret(None));
            return;
        }
        let sret = self.sret_vreg.expect("an error union is returned through the result slot");
        let ty = self.ret_ty_ast.clone();
        let tag = self.load_tag(sret, &ty);
        let ok_bb = self.new_block();
        let err_bb = self.new_block();
        self.set_term(Terminator::Branch { cond: tag, then_bb: err_bb, else_bb: ok_bb });
        for (bb, on_error) in [(ok_bb, false), (err_bb, true)] {
            self.cur_bb = bb;
            self.emit_defers_from(0, on_error);
            if !self.is_terminated() {
                self.set_term(Terminator::Ret(None));
            }
        }
    }

    /// Open the defer scope of a `catch` handler, whose statements are lowered one by one
    /// rather than through `lower_block`. Without it a `defer` in the handler would join the
    /// enclosing block's scope and run on every way out of that block, error or not.
    fn open_handler_scope(&mut self) -> usize {
        self.defer_scopes.push(Vec::new());
        self.defer_scopes.len() - 1
    }

    /// Run the handler's defers if it ends by falling through, then close its scope. A
    /// handler that leaves with `return`, `break` or `continue` has run them already.
    fn close_handler_scope(&mut self, depth: usize) {
        self.emit_scope_end_defers(depth);
        self.defer_scopes.pop();
    }

    /// Mark where statement `i` of `block` starts, when positions are kept.
    fn mark_statement(&mut self, block: &TypedBlock, i: usize) {
        if self.lowerer.positions
            && let Some(sp) = block.positions.get(i)
        {
            self.emit(Instr::Pos { file: sp.file_id as u32, line: sp.line as u32, col: sp.col as u32, called_from: None });
            self.last_pos = Some((sp.file_id as u32, sp.line as u32, sp.col as u32));
        }
    }

    fn lower_block(&mut self, block: &TypedBlock) {
        self.var_scopes.push(HashMap::new());
        self.defer_scopes.push(Vec::new());
        let depth = self.defer_scopes.len() - 1;

        for (i, st) in block.stmts.iter().enumerate() {
            if self.is_terminated() {
                break;
            }
            self.mark_statement(block, i);
            self.lower_stmt(st);
        }

        self.emit_scope_end_defers(depth);

        self.defer_scopes.pop();
        self.var_scopes.pop();
    }

    /// The arms of a `match`, statement or expression, after its scrutinee: each arm's
    /// pattern test, bindings and guard, then its body through `on_body`, which jumps to
    /// `merge_bb` unless it leaves. Ends in the block reached when no arm matches.
    fn lower_match_arms<B>(
        &mut self,
        scrutinee: &TypedExpr,
        arms: &[TypedArm<B>],
        merge_bb: BlockId,
        on_body: &mut dyn FnMut(&mut Self, &B),
    ) {
        // Where the `match` is, for the stop a corrupt tag makes.
        let at = self.here();
        let match_pos = self.last_pos;
        let (tag_vreg, union_slot) = if scrutinee.ty.is_aggregate() {
            let ssz = self.lowerer.prog.types.size_of(&scrutinee.ty);
            let slot = self.new_slot(ssz, 8);
            let addr = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: addr, slot });
            self.lower_expr_into(scrutinee, addr);
            // A `?T` is matched on its flag, as a choice is on its tag.
            let tag = if matches!(scrutinee.ty, Ty::Optional(_)) {
                self.load_opt_flag(addr, &scrutinee.ty)
            } else {
                self.load_tag(addr, &scrutinee.ty)
            };
            (tag, Some(slot))
        } else {
            (self.lower_scalar(scrutinee), None)
        };
        // A `?*T` or `?fn` is matched on whether its pointer is null, as a condition is a 0 or a
        // 1; its value arm binds the pointer.
        let (tag_vreg, opt_pointer) = if scrutinee.ty.is_optional_pointer() {
            let zero = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt { dst: zero, val: 0 });
            let has = self.new_vreg(IrTy::I64);
            self.emit(Instr::BinOp { dst: has, op: BinaryOp::Ne, lhs: tag_vreg, rhs: zero, ty: IrTy::I64, signed: false });
            (has, Some(tag_vreg))
        } else {
            (tag_vreg, None)
        };

        // Where the scrutinee is in memory, for patterns inside its values.
        let base = union_slot.map(|slot| {
            let a = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: a, slot });
            a
        });
        for arm in arms {
            let arm_bb = self.new_block();
            let next_bb = self.new_block();
            self.emit_pattern_match(&arm.pattern, tag_vreg, arm_bb, next_bb, base);

            self.cur_bb = arm_bb;
            self.var_scopes.push(HashMap::new());
            // A `?T`'s value: copied from the start of the `?T`, or the pointer itself.
            if let TypedPattern::Value(bname, bty) = &arm.pattern {
                let bsz = self.lowerer.prog.types.size_of(bty);
                let bslot = self.new_slot(bsz, self.lowerer.prog.types.align_of(bty));
                let daddr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: daddr, slot: bslot });
                match union_slot {
                    Some(uslot) => {
                        let src = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: src, slot: uslot });
                        self.emit(Instr::MemCopy { dst: daddr, src, size: bsz });
                    }
                    None => {
                        let p = opt_pointer.expect("a scalar `?T` is a pointer");
                        self.emit(Instr::Store { addr: daddr, val: p, size: MemSize::B8 });
                    }
                }
                self.var_scopes.last_mut().unwrap().insert(bname.clone(), (bslot, bty.clone()));
            }
            if let TypedPattern::Variant { bindings, .. } = &arm.pattern {
                let uslot = union_slot.unwrap();
                for (bname, bty, off) in bindings {
                    let bsz = self.lowerer.prog.types.size_of(bty);
                    let balign = self.lowerer.prog.types.align_of(bty);
                    let bslot = self.new_slot(bsz, balign);
                    let uaddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr { dst: uaddr, slot: uslot });
                    let paddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm {
                        dst: paddr,
                        src: uaddr,
                        imm: *off as i64,
                    });
                    let daddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr { dst: daddr, slot: bslot });
                    self.emit(Instr::MemCopy {
                        dst: daddr,
                        src: paddr,
                        size: bsz,
                    });
                    self.var_scopes
                        .last_mut()
                        .unwrap()
                        .insert(bname.clone(), (bslot, bty.clone()));
                }
            }
            if let Some(b) = base {
                self.bind_nested(&arm.pattern, b);
            }
            if let Some(guard) = &arm.guard {
                let gv = self.lower_scalar(guard);
                let body_bb = self.new_block();
                self.set_term(Terminator::Branch {
                    cond: gv,
                    then_bb: body_bb,
                    else_bb: next_bb,
                });
                self.cur_bb = body_bb;
            }
            on_body(self, &arm.body);
            self.var_scopes.pop();
            if !self.is_terminated() {
                self.set_term(Terminator::Jump(merge_bb));
            }
            self.cur_bb = next_bb;
        }
        // Every match is exhaustive, so a choice that reaches no arm had a tag naming none of
        // its variants (memory read as a choice it does not hold).
        if self.lowerer.debug_checks
            && !self.lowerer.comptime
            && !self.is_terminated()
            && let Ty::Union(_) = &scrutinee.ty
        {
            let msg = format!(
                "corrupt choice in {} ({}: a `match` on {} met a tag that is none of its variants)\n",
                self.ir_fn.name,
                at,
                self.lowerer.prog.types.display_ty(&scrutinee.ty),
            );
            self.last_pos = match_pos;
            self.emit_stop(&msg, None);
            let after = self.new_block();
            self.cur_bb = after;
        }
    }

    /// Lower a block expression: its statements in a scope of their own, then its value
    /// through `value`, then its `defer`s, which run after the value is worked out. Once a
    /// statement leaves (`return`, `break`), the rest is lowered into blocks nothing reaches,
    /// so that every variable the value names is still declared.
    fn lower_expr_block<T>(&mut self, body: &TypedBlock, value: impl FnOnce(&mut Self) -> T) -> T {
        self.var_scopes.push(HashMap::new());
        self.defer_scopes.push(Vec::new());
        let depth = self.defer_scopes.len() - 1;
        for (i, st) in body.stmts.iter().enumerate() {
            if self.is_terminated() {
                self.cur_bb = self.new_block();
            }
            self.mark_statement(body, i);
            self.lower_stmt(st);
        }
        if self.is_terminated() {
            self.cur_bb = self.new_block();
        }
        let out = value(self);
        self.emit_scope_end_defers(depth);
        self.defer_scopes.pop();
        self.var_scopes.pop();
        out
    }

    fn lower_stmt(&mut self, stmt: &TypedStmt) {
        match stmt {
            TypedStmt::Let { name, ty, init } => {
                let sz = self.lowerer.prog.types.size_of(ty);
                let align = self.lowerer.prog.types.align_of(ty);
                let slot = self.new_slot(sz, align);
                self.name_slot(slot, format!("`{name}`"));
                self.declare_local(slot, name, ty);
                let addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: addr, slot });
                if ty.is_aggregate() {
                    self.lower_expr_into(init, addr);
                } else if *ty == Ty::Void {
                    // `let _ = try f()` where `f` returns `void ! E`: nothing to store.
                    self.lower_for_effect(init);
                } else {
                    let v = self.lower_scalar(init);
                    self.emit(Instr::Store {
                        addr,
                        val: v,
                        size: IrLowerer::mem_size_of(ty),
                    });
                }
                self.var_scopes
                    .last_mut()
                    .unwrap()
                    .insert(name.clone(), (slot, ty.clone()));
            }
            TypedStmt::LetTuple { bindings, init } => {
                let tsz = self.lowerer.prog.types.size_of(&init.ty);
                let talign = self.lowerer.prog.types.align_of(&init.ty);
                let tslot = self.new_slot(tsz, talign);
                let taddr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: taddr,
                    slot: tslot,
                });
                self.lower_expr_into(init, taddr);

                for (bname, bty, off) in bindings {
                    if bname == "_" {
                        continue;
                    }
                    let bsz = self.lowerer.prog.types.size_of(bty);
                    let balign = self.lowerer.prog.types.align_of(bty);
                    let bslot = self.new_slot(bsz, balign);
                    let src_addr = if *off == 0 {
                        taddr
                    } else {
                        let a = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm {
                            dst: a,
                            src: taddr,
                            imm: *off as i64,
                        });
                        a
                    };
                    let dst_addr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr {
                        dst: dst_addr,
                        slot: bslot,
                    });
                    if bty.is_aggregate() {
                        self.emit(Instr::MemCopy {
                            dst: dst_addr,
                            src: src_addr,
                            size: bsz,
                        });
                    } else {
                        let v = self.new_vreg(IrLowerer::ir_ty_of(bty));
                        self.emit(Instr::Load {
                            dst: v,
                            addr: src_addr,
                            size: IrLowerer::mem_size_of(bty),
                            signed: bty.is_signed(),
                        });
                        self.emit(Instr::Store {
                            addr: dst_addr,
                            val: v,
                            size: IrLowerer::mem_size_of(bty),
                        });
                    }
                    self.var_scopes
                        .last_mut()
                        .unwrap()
                        .insert(bname.clone(), (bslot, bty.clone()));
                }
            }
            TypedStmt::Assign { target, op, value, line } => {
                let addr = self.lower_lvalue(target);
                if let (Ty::Array { elem, len }, true) = (&target.ty, *op != AssignOp::Assign) {
                    // `v += w`: what `w` is first, then each element read and written again, of `v` as
                    // it was before `w` was worked out.
                    let (bop, wrapping) = compound_operator(*op);
                    let before = if only_reads(value, self.lowerer.prog.functions) { addr } else { self.copied(addr, &target.ty) };
                    let w = self.operands(value, false);
                    let v = Operand::Array { at: before, of: elem };
                    let x = Operand::Binary { op: (bop, wrapping, *line), of: elem, to: elem, sides: Box::new((v, w)) };
                    let mut into = addr;
                    let apart = !elements_stay_put(value, target, self.lowerer.prog.functions);
                    let size = self.lowerer.prog.types.size_of(&target.ty);
                    if apart {
                        let slot = self.new_slot(size, self.lowerer.prog.types.align_of(&target.ty));
                        into = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: into, slot });
                    }
                    self.each_element(*len, elem, into, &mut |b, at| b.one_element(&x, at));
                    if apart {
                        self.emit(Instr::MemCopy { dst: addr, src: into, size });
                    }
                } else if target.ty.is_aggregate() {
                    // `lower_expr_into` writes the value piece by piece, so it needs a
                    // destination the value cannot read. A `let`/`var` slot is always one;
                    // an assignment target is one only when the check below says so.
                    if value_builds_safely_in(value, target, self.lowerer.prog.functions) {
                        self.lower_expr_into(value, addr);
                    } else {
                        let sz = self.lowerer.prog.types.size_of(&target.ty);
                        let align = self.lowerer.prog.types.align_of(&target.ty);
                        let tmp = self.new_slot(sz, align);
                        let taddr = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: taddr, slot: tmp });
                        self.lower_expr_into(value, taddr);
                        self.emit(Instr::MemCopy {
                            dst: addr,
                            src: taddr,
                            size: sz,
                        });
                    }
                } else {
                    // `x += e` adds to the `x` from before `e` (SPEC.md, "The order an expression is
                    // worked out in"). Where `e` only reads nothing can tell, and `x` is read last, next
                    // to the sum.
                    let read = |b: &mut Self| {
                        let dst = b.new_vreg(IrLowerer::ir_ty_of(&target.ty));
                        b.emit(Instr::Load { dst, addr, size: IrLowerer::mem_size_of(&target.ty), signed: target.ty.is_signed() });
                        dst
                    };
                    let before = (*op != AssignOp::Assign && !value.only_reads()).then(|| read(self));
                    let rhs = self.lower_scalar(value);
                    let final_val = if *op == AssignOp::Assign {
                        rhs
                    } else {
                        let ir_ty = IrLowerer::ir_ty_of(&target.ty);
                        let cur = before.unwrap_or_else(|| read(self));
                        let (bop, _) = compound_operator(*op);
                        let res = self.new_vreg(ir_ty);
                        if self.lowerer.debug_checks && matches!(bop, BinaryOp::Div | BinaryOp::Mod) {
                            let written = if bop == BinaryOp::Div { "/=" } else { "%=" };
                            self.emit_zero_divisor_check(rhs, &target.ty, *line, written);
                            self.emit_overflow_check(bop, cur, rhs, res, &target.ty, *line, written);
                        }
                        if self.lowerer.debug_checks && matches!(bop, BinaryOp::Shl | BinaryOp::Shr) {
                            let written = if bop == BinaryOp::Shl { "<<=" } else { ">>=" };
                            self.emit_shift_check(rhs, &target.ty, *line, written);
                        }
                        self.emit(Instr::BinOp {
                            dst: res,
                            op: bop,
                            lhs: cur,
                            rhs,
                            ty: ir_ty,
                            signed: target.ty.is_signed(),
                        });
                        let written = match op {
                            AssignOp::AddAssign => Some("+="),
                            AssignOp::SubAssign => Some("-="),
                            AssignOp::MulAssign => Some("*="),
                            _ => None,
                        };
                        if let (true, Some(written)) = (self.lowerer.debug_checks, written) {
                            self.emit_overflow_check(bop, cur, rhs, res, &target.ty, *line, written);
                        }
                        res
                    };
                    self.emit(Instr::Store {
                        addr,
                        val: final_val,
                        size: IrLowerer::mem_size_of(&target.ty),
                    });
                }
            }
            TypedStmt::Expr(e) => self.lower_for_effect(e),
            TypedStmt::If {
                cond,
                then_block,
                else_block,
            } => {
                let c = self.lower_scalar(cond);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();

                self.set_term(Terminator::Branch {
                    cond: c,
                    then_bb,
                    else_bb: if else_block.is_some() { else_bb } else { merge_bb },
                });

                self.cur_bb = then_bb;
                self.lower_block(then_block);
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }

                if let Some(eb) = else_block {
                    self.cur_bb = else_bb;
                    self.lower_block(eb);
                    if !self.is_terminated() {
                        self.set_term(Terminator::Jump(merge_bb));
                    }
                }

                self.cur_bb = merge_bb;
            }
            TypedStmt::Loop { label, kind, body } => {
                self.lower_loop(label.as_deref(), kind, body);
            }
            TypedStmt::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms);
            }
            TypedStmt::Defer(inner) => {
                self.defer_scopes.last_mut().unwrap().push(((**inner).clone(), false));
            }
            TypedStmt::ErrDefer(inner) => {
                self.defer_scopes.last_mut().unwrap().push(((**inner).clone(), true));
            }
            TypedStmt::Return(opt_e) => {
                if let (Some(e), Some(rp @ (RetPass::Bytes(_) | RetPass::Hidden { .. }))) = (opt_e, self.foreign_ret) {
                    // A record result in a foreign convention: built at the hidden pointer, or
                    // in the function's result slot, then handed back in RAX.
                    let at = self.sret_vreg.unwrap();
                    self.lower_expr_into(e, at);
                    let out = match rp {
                        RetPass::Bytes(size) => {
                            let v = self.new_vreg(IrTy::I64);
                            self.emit(Instr::Load { dst: v, addr: at, size, signed: false });
                            v
                        }
                        _ => at,
                    };
                    self.emit_defers_from(0, false);
                    self.set_term(Terminator::Ret(Some((out, IrTy::I64))));
                } else if let Some(e) = opt_e {
                    if self.ret_ty_ast.is_aggregate() {
                        let sret = self.sret_vreg.unwrap();
                        self.lower_expr_into(e, sret);
                        if matches!(self.ret_ty_ast, Ty::ErrorUnion { .. }) {
                            self.return_through_defers(e);
                        } else {
                            self.emit_defers_from(0, false);
                            self.set_term(Terminator::Ret(None));
                        }
                    } else {
                        let v = self.lower_scalar(e);
                        let rty = IrLowerer::ir_ty_of(&self.ret_ty_ast);
                        self.emit_defers_from(0, false);
                        self.set_term(Terminator::Ret(Some((v, rty))));
                    }
                } else {
                    self.emit_defers_from(0, false);
                    self.set_term(Terminator::Ret(None));
                }
            }
            TypedStmt::Break(lbl) => {
                let (_, _, break_bb, loop_defer_depth) = self
                    .find_loop_target(lbl.as_deref())
                    .clone();
                self.emit_defers_from(loop_defer_depth, false);
                self.set_term(Terminator::Jump(break_bb));
            }
            TypedStmt::Continue(lbl) => {
                let (_, cont_bb, _, loop_defer_depth) = self
                    .find_loop_target(lbl.as_deref())
                    .clone();
                self.emit_defers_from(loop_defer_depth, false);
                self.set_term(Terminator::Jump(cont_bb));
            }
            TypedStmt::Block(b) => {
                self.lower_block(b);
            }
            TypedStmt::Panic { msg, text } => {
                let parts = msg.as_ref().map(|m| {
                    let slot = self.new_slot(16, 8);
                    let at = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr { dst: at, slot });
                    self.lower_expr_into(m, at);
                    let ptr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Load { dst: ptr, addr: at, size: MemSize::B8, signed: false });
                    let len_at = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: len_at, src: at, imm: 8 });
                    let len = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Load { dst: len, addr: len_at, size: MemSize::B8, signed: false });
                    (ptr, len)
                });
                self.emit_stop(text, parts);
            }
            TypedStmt::Assert { cond, fail_msg, explain } => {
                let c = self.lower_scalar(cond);
                let ok_bb = self.new_block();
                let fail_bb = self.new_block();
                self.set_term(Terminator::Branch {
                    cond: c,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });

                self.cur_bb = fail_bb;
                if self.lowerer.comptime {
                    self.emit_comptime_fault(fail_msg);
                    self.cur_bb = ok_bb;
                    return;
                }
                if !explain.is_empty() {
                    // The explanation's calls end by stopping the program; the exit after them is
                    // there only so the block ends as every failed assert's does.
                    for s in explain {
                        self.lower_stmt(s);
                    }
                    let one = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: one, val: 1 });
                    self.emit_exit(one);
                    self.set_term(Terminator::Jump(ok_bb));
                    self.cur_bb = ok_bb;
                    return;
                }
                if !self.lowerer.debug_checks {
                    self.emit_stop_call(fail_msg, None);
                    self.set_term(Terminator::Jump(ok_bb));
                    self.cur_bb = ok_bb;
                    return;
                }
                let get_h = self.lowerer.ensure_kernel32("GetStdHandle");
                let write_f = self.lowerer.ensure_kernel32("WriteFile");
                let exit_p = self.lowerer.ensure_kernel32("ExitProcess");
                let sid = self.lowerer.intern_text(fail_msg);

                let stderr_id = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: stderr_id, val: -12 });
                let h = self.new_vreg(IrTy::I64);
                self.emit(Instr::CallExtern {
                    dst: Some(h),
                    extern_id: get_h,
                    args: vec![(stderr_id, IrTy::I64)],
                    ret_ty: Some(IrTy::I64),
                });
                let msg_ptr = self.new_vreg(IrTy::I64);
                self.emit(Instr::StringAddr { dst: msg_ptr, str_id: sid });
                let msg_len = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt {
                    dst: msg_len,
                    val: fail_msg.len() as i64,
                });
                let page = (!fail_msg.is_ascii()).then(|| self.emit_utf8_console());
                let w_slot = self.new_slot(4, 4);
                let w_addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: w_addr,
                    slot: w_slot,
                });
                let zero = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: zero, val: 0 });
                self.emit(Instr::CallExtern {
                    dst: None,
                    extern_id: write_f,
                    args: vec![
                        (h, IrTy::I64),
                        (msg_ptr, IrTy::I64),
                        (msg_len, IrTy::I64),
                        (w_addr, IrTy::I64),
                        (zero, IrTy::I64),
                    ],
                    ret_ty: None,
                });
                if let Some(page) = page {
                    self.emit_console_page(page);
                }
                let one = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: one, val: 1 });
                let _ = exit_p;
                self.emit_exit(one);
                self.set_term(Terminator::Jump(ok_bb));

                self.cur_bb = ok_bb;
            }
        }
    }

    fn find_loop_target(&self, lbl: Option<&str>) -> &(Option<String>, BlockId, BlockId, usize) {
        if let Some(name) = lbl {
            self.loop_stack
                .iter()
                .rev()
                .find(|(l, _, _, _)| l.as_deref() == Some(name))
                .expect("validated loop label must exist")
        } else {
            self.loop_stack.last().expect("break/continue inside loop")
        }
    }

    fn lower_loop(&mut self, label: Option<&str>, kind: &TypedLoopKind, body: &TypedBlock) {
        let lbl_owned = label.map(|s| s.to_string());
        let cond_bb = self.new_block();
        let body_bb = self.new_block();
        let step_bb = self.new_block();
        let exit_bb = self.new_block();
        let defer_depth = self.defer_scopes.len();

        match kind {
            TypedLoopKind::Infinite => {
                self.set_term(Terminator::Jump(body_bb));
                self.cur_bb = body_bb;
                self.loop_stack.push((lbl_owned, body_bb, exit_bb, defer_depth));
                self.lower_block(body);
                self.loop_stack.pop();
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(body_bb));
                }
                self.cur_bb = exit_bb;
            }
            TypedLoopKind::While(cond) => {
                self.set_term(Terminator::Jump(cond_bb));
                self.cur_bb = cond_bb;
                let c = self.lower_scalar(cond);
                self.set_term(Terminator::Branch {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });
                self.cur_bb = body_bb;
                self.loop_stack.push((lbl_owned, cond_bb, exit_bb, defer_depth));
                self.lower_block(body);
                self.loop_stack.pop();
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(cond_bb));
                }
                self.cur_bb = exit_bb;
            }
            TypedLoopKind::Range { var, start, end } => {
                let s_val = self.lower_scalar(start);
                let e_val = self.lower_scalar(end);
                let i_slot = self.new_slot(8, 8);
                let end_slot = self.new_slot(8, 8);
                let i_addr = self.new_vreg(IrTy::I64);
                let e_addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: i_addr, slot: i_slot });
                self.emit(Instr::Store { addr: i_addr, val: s_val, size: MemSize::B8 });
                self.emit(Instr::SlotAddr { dst: e_addr, slot: end_slot });
                self.emit(Instr::Store { addr: e_addr, val: e_val, size: MemSize::B8 });
                self.set_term(Terminator::Jump(cond_bb));

                self.cur_bb = cond_bb;
                let ia = self.new_vreg(IrTy::I64);
                let ea = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: ia, slot: i_slot });
                self.emit(Instr::SlotAddr { dst: ea, slot: end_slot });
                let iv = self.new_vreg(IrTy::I64);
                let ev = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: iv, addr: ia, size: MemSize::B8, signed: true });
                self.emit(Instr::Load { dst: ev, addr: ea, size: MemSize::B8, signed: true });
                let cmp = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: cmp,
                    op: BinaryOp::Lt,
                    lhs: iv,
                    rhs: ev,
                    ty: IrTy::I64,
                    signed: true,
                });
                self.set_term(Terminator::Branch {
                    cond: cmp,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.cur_bb = body_bb;
                self.var_scopes.push(HashMap::new());
                self.var_scopes
                    .last_mut()
                    .unwrap()
                    .insert(var.clone(), (i_slot, Ty::I64));
                self.loop_stack.push((lbl_owned, step_bb, exit_bb, defer_depth));
                self.lower_block(body);
                self.loop_stack.pop();
                self.var_scopes.pop();
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(step_bb));
                }

                self.cur_bb = step_bb;
                let ia2 = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: ia2, slot: i_slot });
                let cur = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: cur, addr: ia2, size: MemSize::B8, signed: true });
                let nxt = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm { dst: nxt, src: cur, imm: 1 });
                self.emit(Instr::Store { addr: ia2, val: nxt, size: MemSize::B8 });
                self.set_term(Terminator::Jump(cond_bb));

                self.cur_bb = exit_bb;
            }
            TypedLoopKind::Each {
                index_var,
                var,
                elem_ty,
                iterable,
            } => {
                // Evaluate iterable into (ptr_slot, len_slot)
                let ptr_slot = self.new_slot(8, 8);
                let len_slot = self.new_slot(8, 8);
                let idx_slot = self.new_slot(8, 8);

                match &iterable.ty {
                    Ty::Slice(_) => {
                        let tmp = self.new_slot(16, 8);
                        let taddr = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: taddr, slot: tmp });
                        self.lower_expr_into(iterable, taddr);
                        let p = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load { dst: p, addr: taddr, size: MemSize::B8, signed: false });
                        let la = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: la, src: taddr, imm: 8 });
                        let l = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load { dst: l, addr: la, size: MemSize::B8, signed: true });

                        let pa = self.new_vreg(IrTy::I64);
                        let lsa = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: pa, slot: ptr_slot });
                        self.emit(Instr::Store { addr: pa, val: p, size: MemSize::B8 });
                        self.emit(Instr::SlotAddr { dst: lsa, slot: len_slot });
                        self.emit(Instr::Store { addr: lsa, val: l, size: MemSize::B8 });
                    }
                    // The checker lets a loop go only through a slice (or a str, which is one).
                    _ => unreachable!("loop over {:?}", iterable.ty),
                }

                let zero = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: zero, val: 0 });
                let iaddr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: iaddr, slot: idx_slot });
                self.emit(Instr::Store { addr: iaddr, val: zero, size: MemSize::B8 });
                self.set_term(Terminator::Jump(cond_bb));

                self.cur_bb = cond_bb;
                let ia = self.new_vreg(IrTy::I64);
                let la = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: ia, slot: idx_slot });
                self.emit(Instr::SlotAddr { dst: la, slot: len_slot });
                let iv = self.new_vreg(IrTy::I64);
                let lv = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: iv, addr: ia, size: MemSize::B8, signed: true });
                self.emit(Instr::Load { dst: lv, addr: la, size: MemSize::B8, signed: true });
                let cmp = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: cmp,
                    op: BinaryOp::Lt,
                    lhs: iv,
                    rhs: lv,
                    ty: IrTy::I64,
                    signed: true,
                });
                self.set_term(Terminator::Branch {
                    cond: cmp,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.cur_bb = body_bb;
                let elem_sz = self.lowerer.prog.types.size_of(elem_ty);
                let elem_align = self.lowerer.prog.types.align_of(elem_ty);
                let var_slot = self.new_slot(elem_sz, elem_align);

                let pa = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: pa, slot: ptr_slot });
                let base_ptr = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: base_ptr, addr: pa, size: MemSize::B8, signed: false });
                let ia_b = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: ia_b, slot: idx_slot });
                let cur_i = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: cur_i, addr: ia_b, size: MemSize::B8, signed: true });
                let esz_v = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: esz_v, val: elem_sz as i64 });
                let off = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: off,
                    op: BinaryOp::Mul,
                    lhs: cur_i,
                    rhs: esz_v,
                    ty: IrTy::I64,
                    signed: true,
                });
                let elem_addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: elem_addr,
                    op: BinaryOp::Add,
                    lhs: base_ptr,
                    rhs: off,
                    ty: IrTy::I64,
                    signed: false,
                });
                let dst_addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: dst_addr, slot: var_slot });
                if elem_ty.is_aggregate() {
                    // The loop's variable is a copy of the element, but only the parts of it
                    // the body reads need copying: one field read of a 128-byte record is 8
                    // bytes a turn, not 128 (BUG 334).
                    match self.parts_read(body, var, elem_sz) {
                        Some(parts) => {
                            for (off, len) in parts {
                                let (to, from) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
                                self.emit(Instr::AddImm { dst: to, src: dst_addr, imm: off as i64 });
                                self.emit(Instr::AddImm { dst: from, src: elem_addr, imm: off as i64 });
                                self.emit(Instr::MemCopy { dst: to, src: from, size: len });
                            }
                        }
                        None => self.emit(Instr::MemCopy { dst: dst_addr, src: elem_addr, size: elem_sz }),
                    }
                } else {
                    let ev = self.new_vreg(IrLowerer::ir_ty_of(elem_ty));
                    self.emit(Instr::Load {
                        dst: ev,
                        addr: elem_addr,
                        size: IrLowerer::mem_size_of(elem_ty),
                        signed: elem_ty.is_signed(),
                    });
                    self.emit(Instr::Store {
                        addr: dst_addr,
                        val: ev,
                        size: IrLowerer::mem_size_of(elem_ty),
                    });
                }

                self.var_scopes.push(HashMap::new());
                if let Some(iv) = index_var
                    && iv != "_" {
                        self.var_scopes
                            .last_mut()
                            .unwrap()
                            .insert(iv.clone(), (idx_slot, Ty::I64));
                    }
                if var != "_" {
                    self.var_scopes
                        .last_mut()
                        .unwrap()
                        .insert(var.clone(), (var_slot, elem_ty.clone()));
                }
                self.loop_stack.push((lbl_owned, step_bb, exit_bb, defer_depth));
                self.lower_block(body);
                self.loop_stack.pop();
                self.var_scopes.pop();
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(step_bb));
                }

                self.cur_bb = step_bb;
                let ia2 = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: ia2, slot: idx_slot });
                let cur = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: cur, addr: ia2, size: MemSize::B8, signed: true });
                let nxt = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm { dst: nxt, src: cur, imm: 1 });
                self.emit(Instr::Store { addr: ia2, val: nxt, size: MemSize::B8 });
                self.set_term(Terminator::Jump(cond_bb));

                self.cur_bb = exit_bb;
            }
        }
    }

    /// A statement `match`: its arms' bodies are blocks.
    fn lower_match(&mut self, scrutinee: &TypedExpr, arms: &[TypedMatchArm]) {
        let merge_bb = self.new_block();
        self.lower_match_arms(scrutinee, arms, merge_bb, &mut |s, body| s.lower_block(body));
        if !self.is_terminated() {
            self.set_term(Terminator::Jump(merge_bb));
        }
        self.cur_bb = merge_bb;
    }

    /// What a pattern inside a value tests, read from the value at `addr`: a choice's tag, a
    /// `?T`'s flag (for `?*T`, whether the pointer is set), or the number or `bool` itself.
    fn nested_disc(&mut self, addr: VReg, ty: &Ty) -> VReg {
        match ty {
            Ty::Optional(_) if ty.is_optional_pointer() => {
                let p = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: p, addr, size: MemSize::B8, signed: false });
                let zero = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: zero, val: 0 });
                let has = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp { dst: has, op: BinaryOp::Ne, lhs: p, rhs: zero, ty: IrTy::I64, signed: false });
                has
            }
            Ty::Optional(_) => self.load_opt_flag(addr, ty),
            Ty::Union(_) | Ty::ErrorUnion { .. } => self.load_tag(addr, ty),
            _ => {
                let v = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: v, addr, size: IrLowerer::mem_size_of(ty), signed: ty.is_signed() });
                v
            }
        }
    }

    /// Bind the names of the patterns inside `pattern`'s values, the value it matched being at
    /// `addr`.
    fn bind_nested(&mut self, pattern: &TypedPattern, addr: VReg) {
        let TypedPattern::Variant { nested, .. } = pattern else { return };
        for (_, off, _, inner) in nested {
            let at = self.new_vreg(IrTy::I64);
            self.emit(Instr::AddImm { dst: at, src: addr, imm: *off as i64 });
            match inner {
                TypedPattern::Variant { bindings, .. } => {
                    for (bname, bty, boff) in bindings {
                        let src = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: src, src: at, imm: *boff as i64 });
                        self.bind_copy(bname, bty, src);
                    }
                    self.bind_nested(inner, at);
                }
                // A `?T`'s value is at its start; a `?*T`'s is the pointer itself.
                TypedPattern::Value(bname, bty) => self.bind_copy(bname, bty, at),
                _ => {}
            }
        }
    }

    /// A new local `name` of type `ty` holding a copy of the value at `src`.
    fn bind_copy(&mut self, name: &str, ty: &Ty, src: VReg) {
        let types = self.lowerer.prog.types;
        let size = types.size_of(ty);
        let slot = self.new_slot(size, types.align_of(ty));
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::SlotAddr { dst, slot });
        self.emit(Instr::MemCopy { dst, src, size });
        self.var_scopes.last_mut().unwrap().insert(name.to_string(), (slot, ty.clone()));
    }

    fn emit_pattern_match(
        &mut self,
        pattern: &TypedPattern,
        tag_vreg: VReg,
        arm_bb: BlockId,
        next_bb: BlockId,
        base: Option<VReg>,
    ) {
        match pattern {
            TypedPattern::Wildcard => {
                self.set_term(Terminator::Jump(arm_bb));
            }
            // The flag of a `?T`, or its pointer: zero for `null`.
            TypedPattern::Null => {
                self.set_term(Terminator::Branch { cond: tag_vreg, then_bb: next_bb, else_bb: arm_bb });
            }
            TypedPattern::Value(..) => {
                self.set_term(Terminator::Branch { cond: tag_vreg, then_bb: arm_bb, else_bb: next_bb });
            }
            TypedPattern::Int(v) => {
                let c = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: c, val: *v });
                let eq = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: eq,
                    op: BinaryOp::Eq,
                    lhs: tag_vreg,
                    rhs: c,
                    ty: IrTy::I64,
                    signed: true,
                });
                self.set_term(Terminator::Branch {
                    cond: eq,
                    then_bb: arm_bb,
                    else_bb: next_bb,
                });
            }
            TypedPattern::Range { start, end, unsigned } => {
                let lo = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: lo, val: *start });
                let ge = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: ge,
                    op: BinaryOp::Ge,
                    lhs: tag_vreg,
                    rhs: lo,
                    ty: IrTy::I64,
                    signed: !*unsigned,
                });
                let hi_bb = self.new_block();
                self.set_term(Terminator::Branch {
                    cond: ge,
                    then_bb: hi_bb,
                    else_bb: next_bb,
                });
                self.cur_bb = hi_bb;
                let hi = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: hi, val: *end });
                let le = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: le,
                    op: BinaryOp::Le,
                    lhs: tag_vreg,
                    rhs: hi,
                    ty: IrTy::I64,
                    signed: !*unsigned,
                });
                self.set_term(Terminator::Branch {
                    cond: le,
                    then_bb: arm_bb,
                    else_bb: next_bb,
                });
            }
            TypedPattern::Bool(b) => {
                let c = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt {
                    dst: c,
                    val: if *b { 1 } else { 0 },
                });
                let eq = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: eq,
                    op: BinaryOp::Eq,
                    lhs: tag_vreg,
                    rhs: c,
                    ty: IrTy::I64,
                    signed: true,
                });
                self.set_term(Terminator::Branch {
                    cond: eq,
                    then_bb: arm_bb,
                    else_bb: next_bb,
                });
            }
            TypedPattern::Variant { tag, nested, .. } => {
                let c = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: c, val: *tag });
                let eq = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: eq,
                    op: BinaryOp::Eq,
                    lhs: tag_vreg,
                    rhs: c,
                    ty: IrTy::I64,
                    signed: true,
                });
                let tests: Vec<&(usize, usize, Ty, TypedPattern)> = nested.iter().filter(|n| !n.3.is_wildcard()).collect();
                let Some(b) = base.filter(|_| !tests.is_empty()) else {
                    self.set_term(Terminator::Branch {
                        cond: eq,
                        then_bb: arm_bb,
                        else_bb: next_bb,
                    });
                    return;
                };
                // Then each pattern inside, on its value.
                let mut ok = self.new_block();
                self.set_term(Terminator::Branch { cond: eq, then_bb: ok, else_bb: next_bb });
                for (_, off, ty, inner) in tests {
                    self.cur_bb = ok;
                    let at = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: at, src: b, imm: *off as i64 });
                    let disc = self.nested_disc(at, ty);
                    ok = self.new_block();
                    self.emit_pattern_match(inner, disc, ok, next_bb, Some(at));
                }
                self.cur_bb = ok;
                self.set_term(Terminator::Jump(arm_bb));
            }
            TypedPattern::Or(subs) => {
                for (idx, sub) in subs.iter().enumerate() {
                    let is_last = idx + 1 == subs.len();
                    let fail_bb = if is_last { next_bb } else { self.new_block() };
                    self.emit_pattern_match(sub, tag_vreg, arm_bb, fail_bb, base);
                    if !is_last {
                        self.cur_bb = fail_bb;
                    }
                }
            }
        }
    }

    /// Stop with `msg`, as a failed check does: for the compile-time interpreter a `Fault`
    /// carrying the message.
    fn emit_comptime_fault(&mut self, msg: &str) {
        let sid = self.lowerer.intern_text(msg);
        let ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::StringAddr { dst: ptr, str_id: sid });
        let len = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: len, val: msg.len() as i64 });
        self.emit(Instr::Intrinsic { op: crate::builtins::Intrinsic::Fault, dst: None, args: vec![ptr, len] });
        self.set_term(Terminator::Ret(None));
    }

    fn emit_debug_trap(&mut self, msg: &str) {
        self.emit_stop(msg, None);
    }

    /// Write `text` to the standard error, then the string at `msg` (a pointer and a length)
    /// and a line end if there is one, and end the process with exit code 1. When compiling, a
    /// `Fault` carrying `text`, or the message. This is how a check added by `--debug` stops.
    /// Its one piece of working storage is a module-level word, not a slot in the function's
    /// frame: taking the address of a slot would stop the function's last call from becoming
    /// a jump, and a debug build would then run out of stack where a release build does not.
    fn emit_stop(&mut self, text: &str, msg: Option<(VReg, VReg)>) {
        if self.lowerer.comptime {
            match msg {
                Some((ptr, len)) => {
                    self.emit(Instr::Intrinsic { op: crate::builtins::Intrinsic::Fault, dst: None, args: vec![ptr, len] });
                    self.set_term(Terminator::Ret(None));
                }
                None => self.emit_comptime_fault(text),
            }
            return;
        }
        if !self.lowerer.debug_checks {
            self.emit_stop_call(text, msg);
            self.set_term(Terminator::Ret(None));
            return;
        }
        // In a `--debug` program it is all here, so that the stack it writes begins where it stopped.
        let get_h = self.lowerer.ensure_kernel32("GetStdHandle");
        let write_f = self.lowerer.ensure_kernel32("WriteFile");
        let konst = |b: &mut Self, val: i64| -> VReg {
            let v = b.new_vreg(IrTy::I64);
            b.emit(Instr::ConstInt { dst: v, val });
            v
        };
        let stderr_id = konst(self, -12);
        let h = self.new_vreg(IrTy::I64);
        self.emit(Instr::CallExtern {
            dst: Some(h),
            extern_id: get_h,
            args: vec![(stderr_id, IrTy::I64)],
            ret_ty: Some(IrTy::I64),
        });
        let written = self.lowerer.debug_scratch_global();
        let mut parts: Vec<(VReg, VReg)> = Vec::new();
        let text_part = |b: &mut Self, t: &str| -> (VReg, VReg) {
            let sid = b.lowerer.intern_text(t);
            let p = b.new_vreg(IrTy::I64);
            b.emit(Instr::StringAddr { dst: p, str_id: sid });
            (p, konst(b, t.len() as i64))
        };
        parts.push(text_part(self, text));
        if let Some(m) = msg {
            parts.push(m);
            parts.push(text_part(self, "\n"));
        }
        let page = (msg.is_some() || !text.is_ascii()).then(|| self.emit_utf8_console());
        for (ptr, len) in parts {
            let w_addr = self.new_vreg(IrTy::I64);
            self.emit(Instr::GlobalAddr { dst: w_addr, global_id: written });
            let zero = konst(self, 0);
            self.emit(Instr::CallExtern {
                dst: None,
                extern_id: write_f,
                args: vec![(h, IrTy::I64), (ptr, IrTy::I64), (len, IrTy::I64), (w_addr, IrTy::I64), (zero, IrTy::I64)],
                ret_ty: None,
            });
        }
        if let Some(page) = page {
            self.emit_console_page(page);
        }
        let one = konst(self, 1);
        self.emit_exit(one);
        self.set_term(Terminator::Ret(None));
    }

    /// Have the console read bytes as UTF-8, and give the code page it read them in, to be put back
    /// (`stop_fn`).
    fn emit_utf8_console(&mut self) -> VReg {
        let page_of = self.lowerer.ensure_kernel32("GetConsoleOutputCP");
        let page = self.new_vreg(IrTy::I64);
        self.emit(Instr::CallExtern { dst: Some(page), extern_id: page_of, args: Vec::new(), ret_ty: Some(IrTy::I64) });
        let utf8 = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: utf8, val: 65001 });
        self.emit_console_page(utf8);
        page
    }

    fn emit_console_page(&mut self, page: VReg) {
        let set_page = self.lowerer.ensure_kernel32("SetConsoleOutputCP");
        self.emit(Instr::CallExtern { dst: None, extern_id: set_page, args: vec![(page, IrTy::I64)], ret_ty: None });
    }

    /// Call the function that stops the program saying `text`, and the string at `msg` after it.
    fn emit_stop_call(&mut self, text: &str, msg: Option<(VReg, VReg)>) {
        let fn_id = self.lowerer.stop_id(msg.is_some());
        let sid = self.lowerer.intern_text(text);
        let ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::StringAddr { dst: ptr, str_id: sid });
        let len = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: len, val: text.len() as i64 });
        let args = [(ptr, len)].into_iter().chain(msg).flat_map(|(p, n)| [(p, IrTy::I64), (n, IrTy::I64)]).collect();
        self.emit(Instr::Call { dst: None, fn_id, args, ret_ty: None });
    }

    /// End the process with the exit code in `code`: in a `--debug` program through
    /// `std.trace.stop`, which writes the stack first, and otherwise (and in `std.trace` itself)
    /// with `ExitProcess`.
    fn emit_exit(&mut self, code: VReg) {
        match &self.lowerer.trace_stop {
            Some((stop, file)) if *file != self.source_path => {
                let stop = *stop;
                if let Some((file, line, col)) = self.last_pos {
                    self.emit(Instr::Pos { file, line, col, called_from: None });
                }
                self.emit(Instr::Call { dst: None, fn_id: stop, args: vec![(code, IrTy::I64)], ret_ty: None });
            }
            _ => {
                let exit_p = self.lowerer.ensure_kernel32("ExitProcess");
                self.emit(Instr::CallExtern { dst: None, extern_id: exit_p, args: vec![(code, IrTy::I64)], ret_ty: None });
            }
        }
    }

    /// In a `--debug` build, stop the program if `d = l op r` did not fit in `ty`.
    /// `written` is the operator as it appears in the source, such as `+` or `*=`.
    fn emit_overflow_check(&mut self, op: BinaryOp, l: VReg, r: VReg, d: VReg, ty: &Ty, line: usize, written: &str) {
        if !ty.is_int() || !matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div) {
            return;
        }
        let signed = ty.is_signed();
        let size = IrLowerer::mem_size_of(ty);
        // Division overflows only for the lowest value divided by -1, and the machine
        // instruction itself faults on that for `i64`, so this check reads the operands
        // alone and is emitted before the division.
        if op == BinaryOp::Div && !signed {
            return;
        }
        let bin = |b: &mut Self, op: BinaryOp, x: VReg, y: VReg, signed: bool| -> VReg {
            let v = b.new_vreg(IrTy::I64);
            b.emit(Instr::BinOp { dst: v, op, lhs: x, rhs: y, ty: IrTy::I64, signed });
            v
        };
        let konst = |b: &mut Self, val: i64| -> VReg {
            let v = b.new_vreg(IrTy::I64);
            b.emit(Instr::ConstInt { dst: v, val });
            v
        };
        let overflowed = if op == BinaryOp::Div {
            let lowest = konst(self, Self::lowest_signed(size));
            let minus_one = konst(self, -1);
            let a = bin(self, BinaryOp::Eq, l, lowest, true);
            let b = bin(self, BinaryOp::Eq, r, minus_one, true);
            bin(self, BinaryOp::BitAnd, a, b, true)
        } else if size != MemSize::B8 {
            // Both operands are in the type's range, so the 64-bit result is exact. It
            // overflowed if cutting it down to the type's width changes it.
            let cut = self.new_vreg(IrTy::I64);
            self.emit(Instr::Trunc { dst: cut, src: d, size, signed });
            bin(self, BinaryOp::Ne, cut, d, false)
        } else {
            match (op, signed) {
                // Signed add: the result's sign differs from both operands' signs.
                (BinaryOp::Add, true) => {
                    let a = bin(self, BinaryOp::BitXor, l, d, true);
                    let b2 = bin(self, BinaryOp::BitXor, r, d, true);
                    let x = bin(self, BinaryOp::BitAnd, a, b2, true);
                    let z = konst(self, 0);
                    bin(self, BinaryOp::Lt, x, z, true)
                }
                // Unsigned add: the result came out smaller than an operand.
                (BinaryOp::Add, false) => bin(self, BinaryOp::Lt, d, l, false),
                // Signed subtract: the operands' signs differ, and the result's sign
                // differs from the left operand's.
                (BinaryOp::Sub, true) => {
                    let a = bin(self, BinaryOp::BitXor, l, r, true);
                    let b2 = bin(self, BinaryOp::BitXor, l, d, true);
                    let x = bin(self, BinaryOp::BitAnd, a, b2, true);
                    let z = konst(self, 0);
                    bin(self, BinaryOp::Lt, x, z, true)
                }
                // Unsigned subtract: taking away more than there is.
                (BinaryOp::Sub, false) => bin(self, BinaryOp::Lt, l, r, false),
                // Multiply: unless the left side is zero, dividing the result by it has
                // to give back the right side. This is slow, and only a debug build pays.
                _ => {
                    let bad = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: bad, val: 0 });
                    let z = konst(self, 0);
                    let is_zero = bin(self, BinaryOp::Eq, l, z, true);
                    let done_bb = self.new_block();
                    let check_bb = self.new_block();
                    self.set_term(Terminator::Branch { cond: is_zero, then_bb: done_bb, else_bb: check_bb });
                    self.cur_bb = check_bb;
                    if signed {
                        // Dividing the lowest value by -1 is itself an overflow, so that
                        // case is answered directly: -1 times anything fits unless the
                        // other side is the lowest value.
                        let m1 = konst(self, -1);
                        let is_m1 = bin(self, BinaryOp::Eq, l, m1, true);
                        let neg_bb = self.new_block();
                        let div_bb = self.new_block();
                        self.set_term(Terminator::Branch { cond: is_m1, then_bb: neg_bb, else_bb: div_bb });
                        self.cur_bb = neg_bb;
                        let lowest = konst(self, i64::MIN);
                        let e = bin(self, BinaryOp::Eq, r, lowest, true);
                        self.emit(Instr::Copy { dst: bad, src: e });
                        self.set_term(Terminator::Jump(done_bb));
                        self.cur_bb = div_bb;
                    }
                    let q = bin(self, BinaryOp::Div, d, l, signed);
                    let differs = bin(self, BinaryOp::Ne, q, r, signed);
                    self.emit(Instr::Copy { dst: bad, src: differs });
                    self.set_term(Terminator::Jump(done_bb));
                    self.cur_bb = done_bb;
                    bad
                }
            }
        };
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        let at = if file.is_empty() { format!("line {line}") } else { format!("{file}:{line}") };
        let advice = if op == BinaryOp::Div {
            "the lowest value divided by -1 has no answer in the type".to_string()
        } else {
            let wrapping_form = match written.strip_suffix('=') {
                Some(base) => format!("{base}%="),
                None => format!("{written}%"),
            };
            format!("write `{wrapping_form}` if it is meant to wrap")
        };
        let msg = format!(
            "integer overflow in {} ({at}: `{written}` on {}); {advice}\n",
            self.ir_fn.name,
            self.lowerer.prog.types.display_ty(ty),
        );
        self.trap_if(overflowed, &msg);
    }

    /// The byte ranges of the local `name`, a record or array of `size` bytes, that `body`
    /// reads or writes through its fields, in order and not touching; `None` when the whole
    /// value is used somewhere (passed, copied, its address taken), or when the parts come to
    /// most of it. A local of the same name declared inside `body` is counted with it, which
    /// can only add to the ranges.
    fn parts_read(&self, body: &TypedBlock, name: &str, size: usize) -> Option<Vec<(usize, usize)>> {
        use std::collections::HashSet;
        let types = &self.lowerer.prog.types;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut inner: HashSet<*const TypedExpr> = HashSet::new();
        let mut whole = false;
        crate::escape::walk_block(body, &mut |e| match &e.kind {
            TypedExprKind::Local(n) if n == name => {
                if !inner.contains(&(e as *const TypedExpr)) {
                    whole = true;
                }
            }
            TypedExprKind::Field { is_ptr_auto_deref: false, .. } if !inner.contains(&(e as *const TypedExpr)) => {
                // The outermost field of a chain `name.a.b` is met first: its range is the
                // one read, and the fields and the local inside it are part of it.
                let mut at = e;
                let mut off = 0usize;
                let mut within: Vec<*const TypedExpr> = Vec::new();
                while let TypedExprKind::Field { base, offset, is_ptr_auto_deref: false } = &at.kind {
                    off += *offset;
                    at = base.as_ref();
                    within.push(at as *const TypedExpr);
                }
                if matches!(&at.kind, TypedExprKind::Local(n) if n == name) {
                    ranges.push((off, types.size_of(&e.ty)));
                    inner.extend(within);
                }
            }
            _ => {}
        });
        if whole || ranges.iter().any(|(off, len)| off + len > size) {
            return None;
        }
        ranges.sort_unstable();
        let mut parts: Vec<(usize, usize)> = Vec::new();
        for (off, len) in ranges {
            match parts.last_mut() {
                Some((start, held)) if off <= *start + *held => *held = (*held).max(off + len - *start),
                _ => parts.push((off, len)),
            }
        }
        let total: usize = parts.iter().map(|(_, len)| len).sum();
        (parts.len() <= 4 && total * 2 <= size).then_some(parts)
    }

    /// In a `--debug` build, stop the program if the divisor `r` of an integer `/` or `%` is
    /// zero: the processor's own fault would end it with nothing written.
    fn emit_zero_divisor_check(&mut self, r: VReg, ty: &Ty, line: usize, written: &str) {
        if !ty.is_int() {
            return;
        }
        let zero = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: zero, val: 0 });
        let is_zero = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: is_zero, op: BinaryOp::Eq, lhs: r, rhs: zero, ty: IrTy::I64, signed: true });
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        let at = if file.is_empty() { format!("line {line}") } else { format!("{file}:{line}") };
        let msg = format!(
            "division by zero in {} ({at}: `{written}` on {})\n",
            self.ir_fn.name,
            self.lowerer.prog.types.display_ty(ty),
        );
        self.trap_if(is_zero, &msg);
    }

    /// A std.bits shift or rotation of `x` by `n` (see `std/bits.str`).
    fn lower_bits(&mut self, op: BitsOp, x: &TypedExpr, n: &TypedExpr) -> VReg {
        let xv = self.lower_scalar(x);
        let nv = self.lower_scalar(n);
        let width = self.lowerer.prog.types.size_of(&x.ty) as i64 * 8;
        let signed = x.ty.is_signed();
        let konst = |b: &mut Self, val: i64| -> VReg {
            let v = b.new_vreg(IrTy::I64);
            b.emit(Instr::ConstInt { dst: v, val });
            v
        };
        let bin = |b: &mut Self, op: BinaryOp, lhs: VReg, rhs: VReg, signed: bool| -> VReg {
            let v = b.new_vreg(IrTy::I64);
            b.emit(Instr::BinOp { dst: v, op, lhs, rhs, ty: IrTy::I64, signed });
            v
        };
        match op {
            BitsOp::Rotl | BitsOp::Rotr => {
                let left = op == BitsOp::Rotl;
                let r = match width {
                    64 => bin(self, if left { BinaryOp::Rotl64 } else { BinaryOp::Rotr64 }, xv, nv, false),
                    32 => bin(self, if left { BinaryOp::Rotl32 } else { BinaryOp::Rotr32 }, xv, nv, false),
                    _ => {
                        // 8 and 16 bits: the two shifts of the value's own bits, the second
                        // by `(width - k) mod width`, so that a rotation by 0 shifts by 0.
                        let mask = konst(self, (1i64 << width) - 1);
                        let bits = bin(self, BinaryOp::BitAnd, xv, mask, false);
                        let wm1 = konst(self, width - 1);
                        let k = bin(self, BinaryOp::BitAnd, nv, wm1, false);
                        let w = konst(self, width);
                        let rest = bin(self, BinaryOp::Sub, w, k, false);
                        let back = bin(self, BinaryOp::BitAnd, rest, wm1, false);
                        let (first, second) = if left { (k, back) } else { (back, k) };
                        let hi = bin(self, BinaryOp::Shl, bits, first, false);
                        let lo = bin(self, BinaryOp::Shr, bits, second, false);
                        bin(self, BinaryOp::BitOr, hi, lo, false)
                    }
                };
                // Back to the type's own form: cut to its width, and sign-extended if signed.
                self.wrap_to_width(r, &x.ty)
            }
            BitsOp::Shl | BitsOp::Shr => {
                if self.lowerer.debug_checks && n.ty.is_signed() {
                    let zero = konst(self, 0);
                    let negative = bin(self, BinaryOp::Lt, nv, zero, true);
                    let msg = format!(
                        "negative shift amount in {} (`bits.{}`, which takes an amount from 0 up)\n",
                        self.ir_fn.name,
                        if op == BitsOp::Shl { "shl" } else { "shr" },
                    );
                    self.trap_if(negative, &msg);
                }
                // `in_range` is 1 when the amount is below the width, read unsigned; `keep`
                // is then all ones, and otherwise 0.
                let w = konst(self, width);
                let in_range = bin(self, BinaryOp::Lt, nv, w, false);
                let zero = konst(self, 0);
                let keep = bin(self, BinaryOp::Sub, zero, in_range, false);
                if op == BitsOp::Shl || !signed {
                    let shift_op = if op == BitsOp::Shl { BinaryOp::Shl } else { BinaryOp::Shr };
                    let shifted = bin(self, shift_op, xv, nv, false);
                    let r = bin(self, BinaryOp::BitAnd, shifted, keep, false);
                    self.wrap_to_width(r, &x.ty)
                } else {
                    // A signed value shifted out entirely leaves its sign: shift by
                    // `width - 1` instead, which the arithmetic shift fills with it.
                    let amount = bin(self, BinaryOp::BitAnd, nv, keep, false);
                    let all = konst(self, -1);
                    let off = bin(self, BinaryOp::BitXor, keep, all, false);
                    let wm1 = konst(self, width - 1);
                    let cap = bin(self, BinaryOp::BitAnd, wm1, off, false);
                    let a = bin(self, BinaryOp::BitOr, amount, cap, false);
                    bin(self, BinaryOp::Shr, xv, a, true)
                }
            }
        }
    }

    /// Where the statement being lowered is, as messages name it: `file:line`.
    fn here(&self) -> String {
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        let line = self.last_pos.map_or(0, |(_, line, _)| line);
        if file.is_empty() { format!("line {line}") } else { format!("{file}:{line}") }
    }

    /// In a `--debug` build: stop when an integer made a `*T` (or `?*T`) with `as` is not a
    /// multiple of `T`'s alignment. Null passes.
    fn emit_alignment_check(&mut self, addr: VReg, target: &Ty) {
        if !self.lowerer.debug_checks || self.lowerer.comptime {
            return;
        }
        let pointee = match target {
            Ty::Ptr(inner) => inner.as_ref(),
            Ty::Optional(opt) => match opt.as_ref() {
                Ty::Ptr(inner) => inner.as_ref(),
                _ => return,
            },
            _ => return,
        };
        let align = self.lowerer.prog.types.align_of(pointee) as i64;
        if align <= 1 {
            return;
        }
        let mask = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: mask, val: align - 1 });
        let low = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: low, op: BinaryOp::BitAnd, lhs: addr, rhs: mask, ty: IrTy::I64, signed: false });
        let zero = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: zero, val: 0 });
        let bad = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: bad, op: BinaryOp::Ne, lhs: low, rhs: zero, ty: IrTy::I64, signed: false });
        let msg = format!(
            "misaligned pointer in {} ({}: an integer made a `*{}` with `as` must be a multiple of {align}, its alignment)\n",
            self.ir_fn.name,
            self.here(),
            self.lowerer.prog.types.display_ty(pointee),
        );
        self.trap_if(bad, &msg);
    }

    /// In a `--debug` build: stop when a shift amount is not below the width of the value
    /// shifted. Read unsigned, a negative amount is refused too.
    fn emit_shift_check(&mut self, amount: VReg, ty: &Ty, line: usize, written: &str) {
        if !ty.is_int() {
            return;
        }
        let width = self.lowerer.prog.types.size_of(ty) as i64 * 8;
        let w = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: w, val: width });
        let bad = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: bad, op: BinaryOp::Ge, lhs: amount, rhs: w, ty: IrTy::I64, signed: false });
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        let at = if file.is_empty() { format!("line {line}") } else { format!("{file}:{line}") };
        let msg = format!(
            "shift amount out of range in {} ({at}: `{written}` on {} takes 0 to {}); `bits.shl` and `bits.shr` from std.bits shift every bit out\n",
            self.ir_fn.name,
            self.lowerer.prog.types.display_ty(ty),
            width - 1,
        );
        self.trap_if(bad, &msg);
    }

    /// The lowest value of a signed integer type of the given width.
    fn lowest_signed(size: MemSize) -> i64 {
        match size {
            MemSize::B1 => i8::MIN as i64,
            MemSize::B2 => i16::MIN as i64,
            MemSize::B4 => i32::MIN as i64,
            _ => i64::MIN,
        }
    }

    /// In a `--debug` build, stop the program if `-src` does not fit in signed type `ty`:
    /// the lowest value has no positive counterpart.
    fn emit_negation_check(&mut self, src: VReg, ty: &Ty) {
        if !ty.is_int() || !ty.is_signed() {
            return;
        }
        let lowest = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: lowest, val: Self::lowest_signed(IrLowerer::mem_size_of(ty)) });
        let overflowed = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: overflowed, op: BinaryOp::Eq, lhs: src, rhs: lowest, ty: IrTy::I64, signed: true });
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        // The line of the statement the `-` is in.
        let at = match (file.is_empty(), self.last_pos) {
            (false, Some((_, line, _))) => format!("{file}:{line}"),
            (true, Some((_, line, _))) => format!("line {line}"),
            (_, None) => file.to_string(),
        };
        let msg = format!(
            "integer overflow in {} ({at}: unary `-` on {}); write `0 -% x` if it is meant to wrap\n",
            self.ir_fn.name,
            self.lowerer.prog.types.display_ty(ty),
        );
        self.trap_if(overflowed, &msg);
    }

    /// Stop the program with `msg` when `cond` is nonzero.
    fn trap_if(&mut self, cond: VReg, msg: &str) {
        let overflowed = cond;
        let ok_bb = self.new_block();
        let fail_bb = self.new_block();
        self.set_term(Terminator::Branch { cond: overflowed, then_bb: fail_bb, else_bb: ok_bb });
        self.cur_bb = fail_bb;
        self.emit_debug_trap(msg);
        self.cur_bb = ok_bb;
    }

    /// In a `--debug` build: go on when `ok` holds, and otherwise print `msg` and stop.
    fn emit_debug_check(&mut self, ok: VReg, msg: &str) {
        let ok_bb = self.new_block();
        let fail_bb = self.new_block();
        self.set_term(Terminator::Branch { cond: ok, then_bb: ok_bb, else_bb: fail_bb });
        self.cur_bb = fail_bb;
        self.emit_debug_trap(msg);
        self.cur_bb = ok_bb;
    }

    fn emit_debug_null_check(&mut self, ptr: VReg, what: &str) {
        let zero_cmp = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt {
            dst: zero_cmp,
            val: 0,
        });
        let non_null = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp {
            dst: non_null,
            op: BinaryOp::Ne,
            lhs: ptr,
            rhs: zero_cmp,
            ty: IrTy::I64,
            signed: false,
        });
        let msg = format!(
            "null pointer dereference in {} ({})\n",
            self.ir_fn.name, what
        );
        let ok_bb = self.new_block();
        let fail_bb = self.new_block();
        self.set_term(Terminator::Branch {
            cond: non_null,
            then_bb: ok_bb,
            else_bb: fail_bb,
        });

        self.cur_bb = fail_bb;
        self.emit_debug_trap(&msg);
        self.cur_bb = ok_bb;
    }

    fn lower_lvalue(&mut self, expr: &TypedExpr) -> VReg {
        match &expr.kind {
            TypedExprKind::Local(name) => {
                let (slot, _) = self.lookup_local(name);
                let addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: addr, slot });
                addr
            }
            TypedExprKind::Global(gid) => {
                let addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::GlobalAddr {
                    dst: addr,
                    global_id: *gid,
                });
                addr
            }
            TypedExprKind::Deref(inner) => {
                let p = self.lower_scalar(inner);
                if self.lowerer.debug_checks {
                    self.emit_debug_null_check(p, "dereference");
                }
                p
            }
            // A `?T`'s value sits where the `?T` does: at its start, or as the pointer itself.
            TypedExprKind::OptValue(inner) => self.lower_lvalue(inner),
            TypedExprKind::Field {
                base,
                offset,
                is_ptr_auto_deref,
            } => {
                let baddr = if *is_ptr_auto_deref {
                    let p = self.lower_scalar(base);
                    if self.lowerer.debug_checks {
                        self.emit_debug_null_check(p, "field access");
                    }
                    p
                } else {
                    self.lower_lvalue(base)
                };
                if *offset == 0 {
                    baddr
                } else {
                    let faddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm {
                        dst: faddr,
                        src: baddr,
                        imm: *offset as i64,
                    });
                    faddr
                }
            }
            TypedExprKind::Index { base, index } => {
                let (base_ptr, bound_len) = match &base.ty {
                    Ty::Ptr(_) => {
                        let p = self.lower_scalar(base);
                        if self.lowerer.debug_checks {
                            self.emit_debug_null_check(p, "pointer index");
                        }
                        (p, None)
                    }
                    Ty::Slice(_) => {
                        let saddr = self.lower_lvalue(base);
                        let p = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load {
                            dst: p,
                            addr: saddr,
                            size: MemSize::B8,
                            signed: false,
                        });
                        let blen = if self.lowerer.debug_checks {
                            let laddr = self.new_vreg(IrTy::I64);
                            self.emit(Instr::AddImm {
                                dst: laddr,
                                src: saddr,
                                imm: 8,
                            });
                            let l = self.new_vreg(IrTy::I64);
                            self.emit(Instr::Load {
                                dst: l,
                                addr: laddr,
                                size: MemSize::B8,
                                signed: true,
                            });
                            Some((l, "slice"))
                        } else {
                            None
                        };
                        (p, blen)
                    }
                    Ty::Array { len, .. } => {
                        let p = self.lower_lvalue(base);
                        let blen = if self.lowerer.debug_checks {
                            let l = self.new_vreg(IrTy::I64);
                            self.emit(Instr::ConstInt {
                                dst: l,
                                val: *len as i64,
                            });
                            Some((l, "array"))
                        } else {
                            None
                        };
                        (p, blen)
                    }
                    _ => unreachable!(),
                };
                let idx = self.lower_scalar(index);
                if let Some((len_v, kind_lbl)) = bound_len {
                    // Single unsigned comparison catches both idx < 0 and idx >= len!
                    let in_bounds = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp {
                        dst: in_bounds,
                        op: BinaryOp::Lt,
                        lhs: idx,
                        rhs: len_v,
                        ty: IrTy::I64,
                        signed: false,
                    });
                    let msg = format!(
                        "bounds check failed in {} (index out of {} bounds)\n",
                        self.ir_fn.name, kind_lbl
                    );
                    let ok_bb = self.new_block();
                    let fail_bb = self.new_block();
                    self.set_term(Terminator::Branch {
                        cond: in_bounds,
                        then_bb: ok_bb,
                        else_bb: fail_bb,
                    });

                    self.cur_bb = fail_bb;
                    self.emit_debug_trap(&msg);
                    self.cur_bb = ok_bb;
                }
                let esz = self.lowerer.prog.types.size_of(&expr.ty) as i64;
                let off = if esz == 1 {
                    idx
                } else {
                    let szv = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: szv, val: esz });
                    let o = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp {
                        dst: o,
                        op: BinaryOp::Mul,
                        lhs: idx,
                        rhs: szv,
                        ty: IrTy::I64,
                        signed: true,
                    });
                    o
                };
                let res = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: res,
                    op: BinaryOp::Add,
                    lhs: base_ptr,
                    rhs: off,
                    ty: IrTy::I64,
                    signed: false,
                });
                res
            }
            _ => {
                // Materialize rvalue into a temp stack slot
                let sz = self.lowerer.prog.types.size_of(&expr.ty);
                let align = self.lowerer.prog.types.align_of(&expr.ty);
                let slot = self.new_slot(sz, align);
                let addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: addr, slot });
                if expr.ty.is_aggregate() {
                    self.lower_expr_into(expr, addr);
                } else {
                    let v = self.lower_scalar(expr);
                    self.emit(Instr::Store {
                        addr,
                        val: v,
                        size: IrLowerer::mem_size_of(&expr.ty),
                    });
                }
                addr
            }
        }
    }

    /// Evaluate `e` for what it does and throw its value away.
    fn lower_for_effect(&mut self, e: &TypedExpr) {
        if e.ty == Ty::Void {
            self.lower_void_expr(e);
        } else if e.ty.is_aggregate() {
            let sz = self.lowerer.prog.types.size_of(&e.ty);
            let slot = self.new_slot(sz, 8);
            let addr = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: addr, slot });
            self.lower_expr_into(e, addr);
        } else {
            let _ = self.lower_scalar(e);
        }
    }

    fn lower_void_expr(&mut self, expr: &TypedExpr) {
        match &expr.kind {
            TypedExprKind::Call { fn_id, args } if self.lowerer.prog.functions[*fn_id].conv.is_foreign() => {
                let conv = self.lowerer.prog.functions[*fn_id].conv;
                self.lower_foreign_call(CallTarget::Direct(*fn_id), conv, args, &expr.ty, None);
            }
            TypedExprKind::Call { fn_id, args } => {
                let ir_args = self.lower_call_args(args);
                self.emit(Instr::Call {
                    dst: None,
                    fn_id: *fn_id,
                    args: ir_args,
                    ret_ty: None,
                });
            }
            TypedExprKind::CallExtern { extern_id, args } => {
                let conv = self.lowerer.prog.externs[*extern_id].conv;
                self.lower_foreign_call(CallTarget::Extern(*extern_id), conv, args, &expr.ty, None);
            }
            TypedExprKind::CallIndirect { callee, args } if Self::conv_of_fn_ty(&callee.ty).is_foreign() => {
                let cv = self.lower_scalar(callee);
                let conv = Self::conv_of_fn_ty(&callee.ty);
                self.lower_foreign_call(CallTarget::Indirect(cv), conv, args, &expr.ty, None);
            }
            TypedExprKind::CallIndirect { callee, args } => {
                let cv = self.lower_scalar(callee);
                let ir_args = self.lower_call_args(args);
                self.emit(Instr::CallIndirect {
                    dst: None,
                    callee: cv,
                    args: ir_args,
                    ret_ty: None,
                    gives: None,
                });
            }
            TypedExprKind::InterfaceCall {
                receiver,
                is_ptr_recv,
                method_idx,
                args,
                ..
            } => {
                let (data_ptr, fn_ptr) =
                    self.lower_interface_receiver_and_callee(receiver, *is_ptr_recv, *method_idx);
                let mut ir_args = vec![(data_ptr, IrTy::I64)];
                ir_args.extend(self.lower_call_args(args));
                self.emit(Instr::CallIndirect {
                    dst: None,
                    callee: fn_ptr,
                    args: ir_args,
                    ret_ty: None,
                    gives: None,
                });
            }
            TypedExprKind::Intrinsic { op, args } => {
                self.lower_intrinsic(*op, args);
            }
            // `try f()` and `f() catch { .. }` on a `void ! E` have no value, but the call
            // still has to run and the error path still has to be taken. `lower_scalar`
            // does both and skips the missing payload.
            TypedExprKind::Try(_) | TypedExprKind::Catch { .. } => {
                let _ = self.lower_scalar(expr);
            }
            // Branches with no value still run.
            TypedExprKind::IfExpr { cond, then_expr, else_expr } => {
                let c = self.lower_scalar(cond);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::Branch { cond: c, then_bb, else_bb });
                for (bb, branch) in [(then_bb, then_expr), (else_bb, else_expr)] {
                    self.cur_bb = bb;
                    self.lower_for_effect(branch);
                    if !self.is_terminated() {
                        self.set_term(Terminator::Jump(merge_bb));
                    }
                }
                self.cur_bb = merge_bb;
            }
            TypedExprKind::MatchExpr { scrutinee, arms } => {
                let merge_bb = self.new_block();
                self.lower_match_arms(scrutinee, arms, merge_bb, &mut |s, value| s.lower_for_effect(value));
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }
                self.cur_bb = merge_bb;
            }
            TypedExprKind::Block { body, value } => self.lower_expr_block(body, |s| s.lower_for_effect(value)),
            _ => {}
        }
    }

    fn lower_interface_receiver_and_callee(
        &mut self,
        receiver: &TypedExpr,
        is_ptr_recv: bool,
        method_idx: usize,
    ) -> (VReg, VReg) {
        let recv_addr = if is_ptr_recv {
            self.lower_scalar(receiver)
        } else {
            let slot = self.new_slot(16, 8);
            let addr = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: addr, slot });
            self.lower_expr_into(receiver, addr);
            addr
        };
        let data_ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::Load {
            dst: data_ptr,
            addr: recv_addr,
            size: MemSize::B8,
            signed: false,
        });
        let vt_field_addr = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm {
            dst: vt_field_addr,
            src: recv_addr,
            imm: 8,
        });
        let vtable_ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::Load {
            dst: vtable_ptr,
            addr: vt_field_addr,
            size: MemSize::B8,
            signed: false,
        });
        let fn_slot_addr = if method_idx == 0 {
            vtable_ptr
        } else {
            let a = self.new_vreg(IrTy::I64);
            self.emit(Instr::AddImm {
                dst: a,
                src: vtable_ptr,
                imm: (method_idx * 8) as i64,
            });
            a
        };
        let fn_ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::Load {
            dst: fn_ptr,
            addr: fn_slot_addr,
            size: MemSize::B8,
            signed: false,
        });
        (data_ptr, fn_ptr)
    }

    fn lower_call_args(&mut self, args: &[TypedExpr]) -> Vec<(VReg, IrTy)> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            if a.ty.is_aggregate() {
                let sz = self.lowerer.prog.types.size_of(&a.ty);
                let align = self.lowerer.prog.types.align_of(&a.ty);
                let slot = self.new_slot(sz, align);
                self.name_slot(slot, "a copy of an argument passed by value".to_string());
                let addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: addr, slot });
                self.lower_expr_into(a, addr);
                // A 16-byte value goes in two integer arguments.
                if passed_in_two_registers(self.lowerer.prog.types, &a.ty) {
                    let lo = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Load { dst: lo, addr, size: MemSize::B8, signed: false });
                    let haddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: haddr, src: addr, imm: 8 });
                    let hi = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Load { dst: hi, addr: haddr, size: MemSize::B8, signed: false });
                    out.push((lo, IrTy::I64));
                    out.push((hi, IrTy::I64));
                    continue;
                }
                out.push((addr, IrTy::I64));
            } else {
                let v = self.lower_scalar(a);
                out.push((v, IrLowerer::ir_ty_of(&a.ty)));
            }
        }
        out
    }

    /// Arguments of a call in a foreign convention, each as `arg_pass` says: a scalar as
    /// itself, a record's bytes, or the address of a copy. Arguments past the declared ones of
    /// a variadic function are scalars and pointers.
    fn lower_foreign_args(&mut self, args: &[TypedExpr], conv: CallConv) -> Vec<(VReg, IrTy)> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            match arg_pass(self.lowerer.prog.types, &a.ty, conv) {
                ArgPass::Scalar => {
                    let v = self.lower_scalar(a);
                    out.push((v, IrLowerer::ir_ty_of(&a.ty)));
                }
                pass => {
                    let sz = self.lowerer.prog.types.size_of(&a.ty);
                    let align = self.lowerer.prog.types.align_of(&a.ty);
                    let slot = self.new_slot(sz, align);
                    let addr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr { dst: addr, slot });
                    self.lower_expr_into(a, addr);
                    if let ArgPass::Bytes(size) = pass {
                        let v = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load { dst: v, addr, size, signed: false });
                        out.push((v, IrTy::I64));
                    } else {
                        out.push((addr, IrTy::I64));
                    }
                }
            }
        }
        out
    }

    /// A call in a foreign calling convention: to a foreign function, through an `extern fn`
    /// value, or to a Strata function compiled in such a convention. A record result is
    /// written at `into`, or into a temporary when the value is not wanted; a scalar result
    /// is returned.
    fn lower_foreign_call(
        &mut self,
        target: CallTarget,
        conv: CallConv,
        args: &[TypedExpr],
        ret: &Ty,
        into: Option<VReg>,
    ) -> Option<VReg> {
        let rp = ret_pass(self.lowerer.prog.types, ret, conv);
        let mut ir_args = self.lower_foreign_args(args, conv);
        if let RetPass::Hidden { after_this } = rp {
            let at = match into {
                Some(at) => at,
                None => {
                    let slot = self.new_slot(self.lowerer.prog.types.size_of(ret), self.lowerer.prog.types.align_of(ret));
                    let at = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr { dst: at, slot });
                    at
                }
            };
            let pos = if after_this { ir_args.len().min(1) } else { 0 };
            ir_args.insert(pos, (at, IrTy::I64));
        }
        let (dst, ret_ty) = match rp {
            RetPass::Scalar => {
                let ty = IrLowerer::ir_ty_of(ret);
                (Some(self.new_vreg(ty)), Some(ty))
            }
            RetPass::Bytes(_) => (Some(self.new_vreg(IrTy::I64)), Some(IrTy::I64)),
            RetPass::Void | RetPass::Hidden { .. } => (None, None),
            RetPass::Numbers => unreachable!("Strata's own rule"),
        };
        match target {
            CallTarget::Direct(fn_id) => self.emit(Instr::Call { dst, fn_id, args: ir_args, ret_ty }),
            CallTarget::Extern(extern_id) => self.emit(Instr::CallExtern { dst, extern_id, args: ir_args, ret_ty }),
            CallTarget::Indirect(callee) => self.emit(Instr::CallIndirect { dst, callee, args: ir_args, ret_ty, gives: None }),
        }
        match rp {
            RetPass::Bytes(size) => {
                if let Some(at) = into {
                    self.emit(Instr::Store { addr: at, val: dst.unwrap(), size });
                }
                None
            }
            RetPass::Scalar => dst,
            RetPass::Void | RetPass::Hidden { .. } | RetPass::Numbers => None,
        }
    }

    /// The convention of a call through a value of this function type.
    fn conv_of_fn_ty(ty: &Ty) -> CallConv {
        if let Ty::Fn { conv, .. } = ty { *conv } else { CallConv::Strata }
    }

    fn lower_expr_into(&mut self, expr: &TypedExpr, dst_addr: VReg) {
        let sz = self.lowerer.prog.types.size_of(&expr.ty);
        match &expr.kind {
            // A `?T` that is not a pointer: the value, then its flag.
            TypedExprKind::Null if matches!(expr.ty, Ty::Optional(_)) => {
                self.store_opt_flag(dst_addr, &expr.ty, 0);
            }
            TypedExprKind::OptWrap(inner) => {
                self.store_expr(inner, dst_addr);
                self.store_opt_flag(dst_addr, &expr.ty, 1);
            }
            TypedExprKind::OptValue(inner) => {
                let src = self.lower_lvalue(inner);
                self.emit(Instr::MemCopy { dst: dst_addr, src, size: sz });
            }
            TypedExprKind::Str(s) => {
                let sid = self.lowerer.intern_string(s);
                let ptr = self.new_vreg(IrTy::I64);
                self.emit(Instr::StringAddr { dst: ptr, str_id: sid });
                let len = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt {
                    dst: len,
                    val: s.chars().count() as i64,
                });
                self.emit(Instr::Store {
                    addr: dst_addr,
                    val: ptr,
                    size: MemSize::B8,
                });
                let len_addr = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm {
                    dst: len_addr,
                    src: dst_addr,
                    imm: 8,
                });
                self.emit(Instr::Store {
                    addr: len_addr,
                    val: len,
                    size: MemSize::B8,
                });
            }
            TypedExprKind::Local(_)
            | TypedExprKind::Global(_)
            | TypedExprKind::Field { .. }
            | TypedExprKind::Index { .. }
            | TypedExprKind::Deref(_) => {
                let src = self.lower_lvalue(expr);
                self.emit(Instr::MemCopy {
                    dst: dst_addr,
                    src,
                    size: sz,
                });
            }
            TypedExprKind::StructLit { fields, .. } => {
                self.emit(Instr::MemZero {
                    dst: dst_addr,
                    size: sz,
                });
                for (off, fexpr) in fields {
                    // The block is zero already: a field whose value is a constant zero (a
                    // default `0`, `false`, `null`, or a record or array of them) needs no store.
                    if is_zero_value(fexpr) {
                        continue;
                    }
                    let faddr = if *off == 0 {
                        dst_addr
                    } else {
                        let a = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm {
                            dst: a,
                            src: dst_addr,
                            imm: *off as i64,
                        });
                        a
                    };
                    if fexpr.ty.is_aggregate() {
                        self.lower_expr_into(fexpr, faddr);
                    } else {
                        let v = self.lower_scalar(fexpr);
                        self.emit(Instr::Store {
                            addr: faddr,
                            val: v,
                            size: IrLowerer::mem_size_of(&fexpr.ty),
                        });
                    }
                }
            }
            TypedExprKind::ArrayLit(elems) => {
                let esz = self.lowerer.prog.types.size_of(&elems[0].ty);
                for (idx, e) in elems.iter().enumerate() {
                    let off = (idx * esz) as i64;
                    let eaddr = if off == 0 {
                        dst_addr
                    } else {
                        let a = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm {
                            dst: a,
                            src: dst_addr,
                            imm: off,
                        });
                        a
                    };
                    if e.ty.is_aggregate() {
                        self.lower_expr_into(e, eaddr);
                    } else {
                        let v = self.lower_scalar(e);
                        self.emit(Instr::Store {
                            addr: eaddr,
                            val: v,
                            size: IrLowerer::mem_size_of(&e.ty),
                        });
                    }
                }
            }
            // Arithmetic on arrays of numbers, and one cast to another kind: element by element, with no
            // array in between.
            TypedExprKind::Binary { .. } | TypedExprKind::Unary { .. } | TypedExprKind::Cast { .. } | TypedExprKind::Call { .. }
                if element_by_element(expr, self.lowerer.prog.functions) =>
            {
                let Ty::Array { elem, len } = &expr.ty else { unreachable!("asked above") };
                let x = self.operands(expr, false);
                self.each_element(*len, elem, dst_addr, &mut |b, at| b.one_element(&x, at));
            }
            TypedExprKind::ArrayRepeat { val, len } => {
                let is_zero = matches!(
                    &val.kind,
                    TypedExprKind::Int(0)
                        | TypedExprKind::Bool(false)
                        | TypedExprKind::Null
                ) || matches!(&val.kind, TypedExprKind::Float(f) if f.to_bits() == 0);
                if is_zero {
                    self.emit(Instr::MemZero {
                        dst: dst_addr,
                        size: sz,
                    });
                } else if *len > 0 {
                    // The first element is written, and the rest are copies of what is written
                    // so far, each copy as large as all before it: 65,536 bytes are 16 block
                    // copies, where a loop loaded and stored each element by itself (BUG 335).
                    let esz = self.lowerer.prog.types.size_of(&val.ty);
                    if val.ty.is_aggregate() {
                        self.lower_expr_into(val, dst_addr);
                    } else {
                        let v = self.lower_scalar(val);
                        self.emit(Instr::Store { addr: dst_addr, val: v, size: IrLowerer::mem_size_of(&val.ty) });
                    }
                    let mut done = 1usize;
                    while done < *len {
                        let more = done.min(*len - done);
                        let at = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: at, src: dst_addr, imm: (done * esz) as i64 });
                        self.emit(Instr::MemCopy { dst: at, src: dst_addr, size: more * esz });
                        done += more;
                    }
                }
            }
            TypedExprKind::UnionLit { tag, payloads, .. } => {
                self.emit(Instr::MemZero {
                    dst: dst_addr,
                    size: sz,
                });
                self.store_tag(dst_addr, &expr.ty, *tag);
                for (off, pexpr) in payloads {
                    let paddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm {
                        dst: paddr,
                        src: dst_addr,
                        imm: *off as i64,
                    });
                    self.store_expr(pexpr, paddr);
                }
            }
            TypedExprKind::SliceExpr { base, start, end } => {
                let (base_ptr, base_len) = match &base.ty {
                    // Slicing reads nothing, so a null pointer is fine here: an empty `Vec`
                    // slices its null pointer to an empty slice.
                    Ty::Ptr(_) => (self.lower_scalar(base), None),
                    Ty::Slice(_) => {
                        let saddr = self.lower_lvalue(base);
                        let p = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load {
                            dst: p,
                            addr: saddr,
                            size: MemSize::B8,
                            signed: false,
                        });
                        let la = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm {
                            dst: la,
                            src: saddr,
                            imm: 8,
                        });
                        let l = self.new_vreg(IrTy::I64);
                        self.emit(Instr::Load {
                            dst: l,
                            addr: la,
                            size: MemSize::B8,
                            signed: true,
                        });
                        (p, Some(l))
                    }
                    Ty::Array { len, .. } => {
                        let p = self.lower_lvalue(base);
                        let l = self.new_vreg(IrTy::I64);
                        self.emit(Instr::ConstInt {
                            dst: l,
                            val: *len as i64,
                        });
                        (p, Some(l))
                    }
                    _ => unreachable!(),
                };
                let s_idx = match start {
                    Some(s) => self.lower_scalar(s),
                    None => {
                        let z = self.new_vreg(IrTy::I64);
                        self.emit(Instr::ConstInt { dst: z, val: 0 });
                        z
                    }
                };
                let e_idx = match end {
                    Some(e) => self.lower_scalar(e),
                    None => base_len.unwrap(),
                };
                if self.lowerer.debug_checks {
                    // Read unsigned, `start <= end` also refuses a negative start, and
                    // `end <= len` a negative end.
                    let in_order = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp { dst: in_order, op: BinaryOp::Le, lhs: s_idx, rhs: e_idx, ty: IrTy::I64, signed: false });
                    let msg = format!("bounds check failed in {} (slice starts after it ends)\n", self.ir_fn.name);
                    self.emit_debug_check(in_order, &msg);
                    if let Some(len) = base_len {
                        let within = self.new_vreg(IrTy::I64);
                        self.emit(Instr::BinOp { dst: within, op: BinaryOp::Le, lhs: e_idx, rhs: len, ty: IrTy::I64, signed: false });
                        let what = if matches!(base.ty, Ty::Array { .. }) { "array" } else { "slice" };
                        let msg = format!("bounds check failed in {} (slice ends past the {what})\n", self.ir_fn.name);
                        self.emit_debug_check(within, &msg);
                    }
                }
                let elem_ty = match &expr.ty {
                    Ty::Slice(et) => et.as_ref(),
                    _ => unreachable!(),
                };
                let esz = self.lowerer.prog.types.size_of(elem_ty) as i64;
                let esz_v = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: esz_v, val: esz });
                let byte_off = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: byte_off,
                    op: BinaryOp::Mul,
                    lhs: s_idx,
                    rhs: esz_v,
                    ty: IrTy::I64,
                    signed: true,
                });
                let new_ptr = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: new_ptr,
                    op: BinaryOp::Add,
                    lhs: base_ptr,
                    rhs: byte_off,
                    ty: IrTy::I64,
                    signed: false,
                });
                let new_len = self.new_vreg(IrTy::I64);
                self.emit(Instr::BinOp {
                    dst: new_len,
                    op: BinaryOp::Sub,
                    lhs: e_idx,
                    rhs: s_idx,
                    ty: IrTy::I64,
                    signed: true,
                });
                self.emit(Instr::Store {
                    addr: dst_addr,
                    val: new_ptr,
                    size: MemSize::B8,
                });
                let la = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm {
                    dst: la,
                    src: dst_addr,
                    imm: 8,
                });
                self.emit(Instr::Store {
                    addr: la,
                    val: new_len,
                    size: MemSize::B8,
                });
            }
            TypedExprKind::Call { fn_id, args } if self.lowerer.prog.functions[*fn_id].conv.is_foreign() => {
                let conv = self.lowerer.prog.functions[*fn_id].conv;
                self.lower_foreign_call(CallTarget::Direct(*fn_id), conv, args, &expr.ty, Some(dst_addr));
            }
            TypedExprKind::Call { fn_id, args } => {
                let mut ir_args = vec![(dst_addr, IrTy::I64)];
                ir_args.extend(self.lower_call_args(args));
                self.emit(Instr::Call {
                    dst: None,
                    fn_id: *fn_id,
                    args: ir_args,
                    ret_ty: None,
                });
            }
            TypedExprKind::CallExtern { extern_id, args } => {
                let conv = self.lowerer.prog.externs[*extern_id].conv;
                self.lower_foreign_call(CallTarget::Extern(*extern_id), conv, args, &expr.ty, Some(dst_addr));
            }
            TypedExprKind::CallIndirect { callee, args } if Self::conv_of_fn_ty(&callee.ty).is_foreign() => {
                let cv = self.lower_scalar(callee);
                let conv = Self::conv_of_fn_ty(&callee.ty);
                self.lower_foreign_call(CallTarget::Indirect(cv), conv, args, &expr.ty, Some(dst_addr));
            }
            TypedExprKind::CallIndirect { callee, args } => {
                let cv = self.lower_scalar(callee);
                let mut ir_args = vec![(dst_addr, IrTy::I64)];
                ir_args.extend(self.lower_call_args(args));
                self.emit(Instr::CallIndirect {
                    dst: None,
                    callee: cv,
                    args: ir_args,
                    ret_ty: None,
                    gives: crate::given::gives(self.lowerer.prog.types, &expr.ty),
                });
            }
            TypedExprKind::MakeInterface {
                data_ptr,
                iface_id,
                method_fn_ids,
            } => {
                let dp = self.lower_scalar(data_ptr);
                self.emit(Instr::Store {
                    addr: dst_addr,
                    val: dp,
                    size: MemSize::B8,
                });
                // The table is read-only data the linker fills with the method addresses.
                let gid = self.lowerer.intern_vtable(*iface_id, method_fn_ids);
                let vt = self.new_vreg(IrTy::I64);
                self.emit(Instr::GlobalAddr {
                    dst: vt,
                    global_id: gid,
                });
                let vt_dst = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm {
                    dst: vt_dst,
                    src: dst_addr,
                    imm: 8,
                });
                self.emit(Instr::Store {
                    addr: vt_dst,
                    val: vt,
                    size: MemSize::B8,
                });
            }
            TypedExprKind::InterfaceCall {
                receiver,
                is_ptr_recv,
                method_idx,
                args,
                ..
            } => {
                let (data_ptr, fn_ptr) =
                    self.lower_interface_receiver_and_callee(receiver, *is_ptr_recv, *method_idx);
                let mut ir_args = vec![(dst_addr, IrTy::I64), (data_ptr, IrTy::I64)];
                ir_args.extend(self.lower_call_args(args));
                self.emit(Instr::CallIndirect {
                    dst: None,
                    callee: fn_ptr,
                    args: ir_args,
                    ret_ty: None,
                    gives: crate::given::gives(self.lowerer.prog.types, &expr.ty),
                });
            }
            TypedExprKind::Ok(inner) => {
                // The success of a `void ! E` is the zero tag alone. `ok(f())` with a
                // no-value `f` still calls it.
                let payload = match inner {
                    Some(v) if v.ty != Ty::Void => Some(&**v),
                    Some(call) => {
                        self.lower_void_expr(call);
                        None
                    }
                    None => None,
                };
                self.build_error_union(dst_addr, &expr.ty, false, payload);
            }
            TypedExprKind::Err(inner) => self.build_error_union(dst_addr, &expr.ty, true, Some(inner)),
            TypedExprKind::Try(inner) => {
                let ok = self.lower_try(inner);
                self.emit(Instr::MemCopy { dst: dst_addr, src: ok, size: sz });
            }
            TypedExprKind::Catch { expr: inner, err_binding, handler } => {
                self.lower_catch(inner, err_binding.as_ref(), handler, &expr.ty, Some(Dest::Addr(dst_addr)));
            }
            TypedExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.lower_scalar(cond);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::Branch {
                    cond: c,
                    then_bb,
                    else_bb,
                });
                self.cur_bb = then_bb;
                self.lower_expr_into(then_expr, dst_addr);
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }
                self.cur_bb = else_bb;
                self.lower_expr_into(else_expr, dst_addr);
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }
                self.cur_bb = merge_bb;
            }
            TypedExprKind::MatchExpr { scrutinee, arms } => {
                let merge_bb = self.new_block();
                self.lower_match_arms(scrutinee, arms, merge_bb, &mut |s, value| s.lower_expr_into(value, dst_addr));
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }
                self.cur_bb = merge_bb;
            }
            TypedExprKind::Block { body, value } => {
                self.lower_expr_block(body, |s| s.lower_expr_into(value, dst_addr));
            }
            _ => unreachable!("unexpected aggregate expr: {:?}", expr.kind),
        }
    }

    /// Bring the result of arithmetic on a `u8`/`u16`/`u32`/`i8`/`i16`/`i32` back into that
    /// type's range. Every vreg is 64 bits wide, so without this a narrow value only wraps
    /// when it is stored, and `(h * K) >> 7` differs from the same steps through a `let`.
    fn wrap_to_width(&mut self, value: VReg, ty: &Ty) -> VReg {
        let size = IrLowerer::mem_size_of(ty);
        if !ty.is_int() || !matches!(size, MemSize::B1 | MemSize::B2 | MemSize::B4) {
            return value;
        }
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::Trunc {
            dst,
            src: value,
            size,
            signed: ty.is_signed(),
        });
        dst
    }

    // Win64 only defines the low bits of a narrow integer return register.
    // Normalize them before any comparison or widening operation uses the vreg.
    fn normalize_abi_return(&mut self, value: VReg, ty: &Ty) -> VReg {
        let size = IrLowerer::mem_size_of(ty);
        if matches!(size, MemSize::B1 | MemSize::B2 | MemSize::B4) {
            let dst = self.new_vreg(IrTy::I64);
            self.emit(Instr::Trunc { dst, src: value, size, signed: ty.is_signed() });
            dst
        } else {
            value
        }
    }

    fn lower_scalar(&mut self, expr: &TypedExpr) -> VReg {
        let ir_ty = IrLowerer::ir_ty_of(&expr.ty);
        match &expr.kind {
            TypedExprKind::TypeInfo(ty) => {
                // When compiling, the interpreter gives the descriptions' global its contents as
                // they are when it is read (`Machine::global_addr`).
                let (global, offset) = self.lowerer.type_info_at(ty);
                let base = self.new_vreg(IrTy::I64);
                self.emit(Instr::GlobalAddr { dst: base, global_id: global });
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm { dst: d, src: base, imm: offset as i64 });
                d
            }
            TypedExprKind::Int(v) => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: d, val: *v });
                d
            }
            TypedExprKind::Float(v) => {
                let d = self.new_vreg(ir_ty);
                // An `f32` constant is the nearest single-precision number to what was
                // written. Rounding it here keeps the optimizer, which folds on the value
                // it is handed, in step with what the processor would have loaded.
                let val = if ir_ty == IrTy::F32 { *v as f32 as f64 } else { *v };
                self.emit(Instr::ConstFloat { dst: d, val });
                d
            }
            TypedExprKind::Bool(b) => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt {
                    dst: d,
                    val: if *b { 1 } else { 0 },
                });
                d
            }
            TypedExprKind::Char(c) => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt {
                    dst: d,
                    val: *c as i64,
                });
                d
            }
            TypedExprKind::Null => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: d, val: 0 });
                d
            }
            // `?*T` and `?fn` are the pointer, so a pointer is one as it is.
            TypedExprKind::OptWrap(inner) => self.lower_scalar(inner),
            TypedExprKind::OptHas(inner) => {
                if inner.ty.is_optional_pointer() {
                    let p = self.lower_scalar(inner);
                    let zero = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: zero, val: 0 });
                    let d = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp { dst: d, op: BinaryOp::Ne, lhs: p, rhs: zero, ty: IrTy::I64, signed: false });
                    d
                } else {
                    let at = self.lower_lvalue(inner);
                    self.load_opt_flag(at, &inner.ty)
                }
            }
            TypedExprKind::OptValue(inner) => {
                if inner.ty.is_optional_pointer() {
                    self.lower_scalar(inner)
                } else {
                    let at = self.lower_lvalue(inner);
                    let d = self.new_vreg(IrLowerer::ir_ty_of(&expr.ty));
                    self.emit(Instr::Load { dst: d, addr: at, size: IrLowerer::mem_size_of(&expr.ty), signed: expr.ty.is_signed() });
                    d
                }
            }
            TypedExprKind::FnRef(fn_id) => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::FnAddr {
                    dst: d,
                    fn_id: *fn_id,
                });
                d
            }
            TypedExprKind::Local(_)
            | TypedExprKind::Global(_)
            | TypedExprKind::Field { .. }
            | TypedExprKind::Index { .. }
            | TypedExprKind::Deref(_) => {
                let addr = self.lower_lvalue(expr);
                let d = self.new_vreg(ir_ty);
                self.emit(Instr::Load {
                    dst: d,
                    addr,
                    size: IrLowerer::mem_size_of(&expr.ty),
                    signed: expr.ty.is_signed(),
                });
                d
            }
            TypedExprKind::AddrOf(inner) => self.lower_lvalue(inner),
            TypedExprKind::SlicePtr(base) => {
                let saddr = self.lower_lvalue(base);
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load {
                    dst: d,
                    addr: saddr,
                    size: MemSize::B8,
                    signed: false,
                });
                d
            }
            TypedExprKind::SliceLen(base) => {
                let saddr = self.lower_lvalue(base);
                let la = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm {
                    dst: la,
                    src: saddr,
                    imm: 8,
                });
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load {
                    dst: d,
                    addr: la,
                    size: MemSize::B8,
                    signed: true,
                });
                d
            }
            TypedExprKind::Unary { op, expr: inner } => {
                let s = self.lower_scalar(inner);
                self.unary_number(*op, s, &expr.ty)
            }
            TypedExprKind::Binary { op, wrapping, line, left, right } => {
                // Short-circuit `&&` and `||`
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let res_slot = self.new_slot(8, 8);
                    let raddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr {
                        dst: raddr,
                        slot: res_slot,
                    });
                    let lv = self.lower_scalar(left);
                    self.emit(Instr::Store {
                        addr: raddr,
                        val: lv,
                        size: MemSize::B8,
                    });
                    let rhs_bb = self.new_block();
                    let merge_bb = self.new_block();
                    if *op == BinaryOp::And {
                        self.set_term(Terminator::Branch {
                            cond: lv,
                            then_bb: rhs_bb,
                            else_bb: merge_bb,
                        });
                    } else {
                        self.set_term(Terminator::Branch {
                            cond: lv,
                            then_bb: merge_bb,
                            else_bb: rhs_bb,
                        });
                    }
                    self.cur_bb = rhs_bb;
                    let rv = self.lower_scalar(right);
                    let raddr2 = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr {
                        dst: raddr2,
                        slot: res_slot,
                    });
                    self.emit(Instr::Store {
                        addr: raddr2,
                        val: rv,
                        size: MemSize::B8,
                    });
                    self.set_term(Terminator::Jump(merge_bb));

                    self.cur_bb = merge_bb;
                    let raddr3 = self.new_vreg(IrTy::I64);
                    self.emit(Instr::SlotAddr {
                        dst: raddr3,
                        slot: res_slot,
                    });
                    let out = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Load {
                        dst: out,
                        addr: raddr3,
                        size: MemSize::B8,
                        signed: false,
                    });
                    return out;
                }

                if matches!(left.ty, Ty::Union(_))
                    && matches!(op, BinaryOp::Eq | BinaryOp::Ne)
                {
                    let l = self.lower_union_tag(left);
                    let r = self.lower_union_tag(right);
                    let d = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp {
                        dst: d,
                        op: *op,
                        lhs: l,
                        rhs: r,
                        ty: IrTy::I64,
                        signed: true,
                    });
                    return d;
                }

                let l = self.lower_scalar(left);
                let r = self.lower_scalar(right);
                self.binary_number((*op, *wrapping, *line), l, r, &left.ty, &expr.ty)
            }
            TypedExprKind::Cast {
                expr: inner,
                target_ty,
            } => {
                if matches!(inner.ty, Ty::Union(_)) && target_ty.is_int() {
                    let tag = self.lower_union_tag(inner);
                    let d = self.new_vreg(IrTy::I64);
                    self.emit(Instr::Trunc {
                        dst: d,
                        src: tag,
                        size: IrLowerer::mem_size_of(target_ty),
                        signed: target_ty.is_signed(),
                    });
                    return d;
                }
                let s = self.lower_scalar(inner);
                self.cast_number(s, &inner.ty, target_ty)
            }
            TypedExprKind::Call { fn_id, args } if self.lowerer.prog.functions[*fn_id].conv.is_foreign() => {
                let conv = self.lowerer.prog.functions[*fn_id].conv;
                let d = self.lower_foreign_call(CallTarget::Direct(*fn_id), conv, args, &expr.ty, None).unwrap();
                self.normalize_abi_return(d, &expr.ty)
            }
            TypedExprKind::Call { fn_id, args } => {
                let ir_args = self.lower_call_args(args);
                let d = self.new_vreg(ir_ty);
                self.emit(Instr::Call {
                    dst: Some(d),
                    fn_id: *fn_id,
                    args: ir_args,
                    ret_ty: Some(ir_ty),
                });
                d
            }
            TypedExprKind::CallExtern { extern_id, args } => {
                let conv = self.lowerer.prog.externs[*extern_id].conv;
                let d = self.lower_foreign_call(CallTarget::Extern(*extern_id), conv, args, &expr.ty, None).unwrap();
                self.normalize_abi_return(d, &expr.ty)
            }
            TypedExprKind::CallIndirect { callee, args } if Self::conv_of_fn_ty(&callee.ty).is_foreign() => {
                let cv = self.lower_scalar(callee);
                let conv = Self::conv_of_fn_ty(&callee.ty);
                let d = self.lower_foreign_call(CallTarget::Indirect(cv), conv, args, &expr.ty, None).unwrap();
                self.normalize_abi_return(d, &expr.ty)
            }
            TypedExprKind::ExternRef(extern_id) => {
                let d = self.new_vreg(IrTy::I64);
                self.emit(Instr::ExternAddr { dst: d, extern_id: *extern_id });
                d
            }
            TypedExprKind::CallIndirect { callee, args } => {
                let cv = self.lower_scalar(callee);
                let ir_args = self.lower_call_args(args);
                let d = self.new_vreg(ir_ty);
                self.emit(Instr::CallIndirect {
                    dst: Some(d),
                    callee: cv,
                    args: ir_args,
                    ret_ty: Some(ir_ty),
                    gives: None,
                });
                self.normalize_abi_return(d, &expr.ty)
            }
            TypedExprKind::InterfaceCall {
                receiver,
                is_ptr_recv,
                method_idx,
                args,
                ..
            } => {
                let (data_ptr, fn_ptr) =
                    self.lower_interface_receiver_and_callee(receiver, *is_ptr_recv, *method_idx);
                let mut ir_args = vec![(data_ptr, IrTy::I64)];
                ir_args.extend(self.lower_call_args(args));
                let d = self.new_vreg(ir_ty);
                self.emit(Instr::CallIndirect {
                    dst: Some(d),
                    callee: fn_ptr,
                    args: ir_args,
                    ret_ty: Some(ir_ty),
                    gives: None,
                });
                self.normalize_abi_return(d, &expr.ty)
            }
            TypedExprKind::Try(inner) => {
                let ok = self.lower_try(inner);
                if expr.ty == Ty::Void {
                    let none = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: none, val: 0 });
                    return none;
                }
                let out = self.new_vreg(ir_ty);
                self.emit(Instr::Load {
                    dst: out,
                    addr: ok,
                    size: IrLowerer::mem_size_of(&expr.ty),
                    signed: expr.ty.is_signed(),
                });
                out
            }
            TypedExprKind::Catch { expr: inner, err_binding, handler } => {
                if expr.ty == Ty::Void {
                    self.lower_catch(inner, err_binding.as_ref(), handler, &expr.ty, None);
                    let none = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: none, val: 0 });
                    return none;
                }
                // The value arrives by either path, so it meets in a slot.
                let res_slot = self.new_slot(8, 8);
                self.lower_catch(inner, err_binding.as_ref(), handler, &expr.ty, Some(Dest::Slot(res_slot)));
                let addr = self.dest_addr(Dest::Slot(res_slot));
                let out = self.new_vreg(ir_ty);
                self.emit(Instr::Load {
                    dst: out,
                    addr,
                    size: IrLowerer::mem_size_of(&expr.ty),
                    signed: expr.ty.is_signed(),
                });
                out
            }
            TypedExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let res_slot = self.new_slot(8, 8);
                let c = self.lower_scalar(cond);
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.set_term(Terminator::Branch {
                    cond: c,
                    then_bb,
                    else_bb,
                });

                self.cur_bb = then_bb;
                let tv = self.lower_scalar(then_expr);
                let ra1 = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: ra1,
                    slot: res_slot,
                });
                self.emit(Instr::Store {
                    addr: ra1,
                    val: tv,
                    size: IrLowerer::mem_size_of(&expr.ty),
                });
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }

                self.cur_bb = else_bb;
                let ev = self.lower_scalar(else_expr);
                let ra2 = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: ra2,
                    slot: res_slot,
                });
                self.emit(Instr::Store {
                    addr: ra2,
                    val: ev,
                    size: IrLowerer::mem_size_of(&expr.ty),
                });
                if !self.is_terminated() {
                    self.set_term(Terminator::Jump(merge_bb));
                }

                self.cur_bb = merge_bb;
                let ra3 = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: ra3,
                    slot: res_slot,
                });
                let out = self.new_vreg(ir_ty);
                self.emit(Instr::Load {
                    dst: out,
                    addr: ra3,
                    size: IrLowerer::mem_size_of(&expr.ty),
                    signed: expr.ty.is_signed(),
                });
                out
            }
            TypedExprKind::MatchExpr { scrutinee, arms } => {
                let res_slot = self.new_slot(8, 8);
                let merge_bb = self.new_block();
                let size = IrLowerer::mem_size_of(&expr.ty);
                self.lower_match_arms(scrutinee, arms, merge_bb, &mut |s, value| {
                    let v = s.lower_scalar(value);
                    let ra = s.new_vreg(IrTy::I64);
                    s.emit(Instr::SlotAddr { dst: ra, slot: res_slot });
                    s.emit(Instr::Store { addr: ra, val: v, size });
                });
                if !self.is_terminated() {
                    // No arm matched. The type checker has shown this cannot happen, but
                    // the result is still given a value here, so that no path reads one
                    // that was never written. A final `_` arm leaves this block with no
                    // way in, and then nothing is needed.
                    let has_catch_all = arms
                        .last()
                        .is_some_and(|a| a.guard.is_none() && matches!(a.pattern, TypedPattern::Wildcard));
                    if !has_catch_all {
                        let zero = self.new_vreg(ir_ty);
                        if ir_ty.is_float() {
                            self.emit(Instr::ConstFloat { dst: zero, val: 0.0 });
                        } else {
                            self.emit(Instr::ConstInt { dst: zero, val: 0 });
                        }
                        let ra = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr {
                            dst: ra,
                            slot: res_slot,
                        });
                        self.emit(Instr::Store {
                            addr: ra,
                            val: zero,
                            size: IrLowerer::mem_size_of(&expr.ty),
                        });
                    }
                    self.set_term(Terminator::Jump(merge_bb));
                }
                self.cur_bb = merge_bb;
                let ra_out = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr {
                    dst: ra_out,
                    slot: res_slot,
                });
                let out = self.new_vreg(ir_ty);
                self.emit(Instr::Load {
                    dst: out,
                    addr: ra_out,
                    size: IrLowerer::mem_size_of(&expr.ty),
                    signed: expr.ty.is_signed(),
                });
                out
            }
            TypedExprKind::Block { body, value } => self.lower_expr_block(body, |s| s.lower_scalar(value)),
            TypedExprKind::Bits { op, x, n } => self.lower_bits(*op, x, n),
            TypedExprKind::Intrinsic { op, args } => {
                self.lower_intrinsic(*op, args).expect("an intrinsic used as a value gives one")
            }
            _ => unreachable!("unexpected scalar expr: {:?}", expr.kind),
        }
    }

    // ------------------------------------------------------------ tags and error unions
    //
    // Every read or write of a tag, and every error-union payload address, goes through
    // these, which take the layout from `TypeTable` (`tag_size`, `error_payload_offset`).

    /// How a tag of `ty` is loaded and stored.
    fn tag_mem_size(&self, ty: &Ty) -> MemSize {
        register_sized(self.lowerer.prog.types.tag_size(ty)).expect("a tag fits a register")
    }

    /// Whether the `?T` of type `ty` (not a pointer) at `addr` holds a value: 1 or 0.
    fn load_opt_flag(&mut self, addr: VReg, ty: &Ty) -> VReg {
        let at = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: at, src: addr, imm: self.lowerer.prog.types.opt_flag_offset(ty) as i64 });
        let flag = self.new_vreg(IrTy::I64);
        self.emit(Instr::Load { dst: flag, addr: at, size: MemSize::B1, signed: false });
        flag
    }

    /// Set whether the `?T` of type `ty` (not a pointer) at `addr` holds a value.
    fn store_opt_flag(&mut self, addr: VReg, ty: &Ty, has: i64) {
        let at = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: at, src: addr, imm: self.lowerer.prog.types.opt_flag_offset(ty) as i64 });
        let v = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: v, val: has });
        self.emit(Instr::Store { addr: at, val: v, size: MemSize::B1 });
    }

    /// The tag of the tagged union or error union of type `ty` at `addr`.
    fn load_tag(&mut self, addr: VReg, ty: &Ty) -> VReg {
        let size = self.tag_mem_size(ty);
        let tag = self.new_vreg(IrTy::I64);
        // A choice with negative values, or a signed written type, reads its tag as signed.
        let signed = self.lowerer.prog.types.tag_signed(ty);
        self.emit(Instr::Load { dst: tag, addr, size, signed });
        tag
    }

    /// Write tag `tag` into the tagged union or error union of type `ty` at `addr`.
    fn store_tag(&mut self, addr: VReg, ty: &Ty, tag: i64) {
        let size = self.tag_mem_size(ty);
        let val = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: val, val: tag });
        self.emit(Instr::Store { addr, val, size });
    }

    /// The address of the payload (the `ok` value or the error) of the error union of type
    /// `ty` at `addr`.
    fn error_payload_addr(&mut self, addr: VReg, ty: &Ty) -> VReg {
        let imm = self.lowerer.prog.types.error_payload_offset(ty) as i64;
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst, src: addr, imm });
        dst
    }

    /// `l op r`, two numbers of type `of`, as a `to`: with what a `--debug` build asks of it. A shift's
    /// amount may be of another type.
    fn binary_number(&mut self, (op, wrapping, line): (BinaryOp, bool, usize), l: VReg, r: VReg, of: &Ty, to: &Ty) -> VReg {
        let op_ty = IrLowerer::ir_ty_of(of);
        let d = self.new_vreg(IrLowerer::ir_ty_of(to));
        if self.lowerer.debug_checks && matches!(op, BinaryOp::Div | BinaryOp::Mod) {
            let written = if op == BinaryOp::Div { "/" } else { "%" };
            self.emit_zero_divisor_check(r, to, line, written);
            self.emit_overflow_check(op, l, r, d, to, line, written);
        }
        if self.lowerer.debug_checks && matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            let written = if op == BinaryOp::Shl { "<<" } else { ">>" };
            self.emit_shift_check(r, of, line, written);
        }
        self.emit(Instr::BinOp {
            dst: d,
            op,
            lhs: l,
            rhs: r,
            ty: op_ty,
            signed: of.is_signed(),
        });
        if self.lowerer.debug_checks && !wrapping && op != BinaryOp::Div {
            let written = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                _ => "*",
            };
            self.emit_overflow_check(op, l, r, d, to, line, written);
        }
        // These can leave bits above the type's width. Bitwise and/or/xor, `%`,
        // `>>` and unsigned `/` of in-range operands stay in range.
        let may_overflow = match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Shl => true,
            BinaryOp::Div => to.is_signed(),
            _ => false,
        };
        if may_overflow {
            self.wrap_to_width(d, to)
        } else {
            d
        }
    }

    fn unary_number(&mut self, op: UnaryOp, s: VReg, of: &Ty) -> VReg {
        if self.lowerer.debug_checks && op == UnaryOp::Neg {
            self.emit_negation_check(s, of);
        }
        let ty = IrLowerer::ir_ty_of(of);
        let d = self.new_vreg(ty);
        self.emit(Instr::UnOp { dst: d, op, src: s, ty });
        if matches!(op, UnaryOp::Neg | UnaryOp::BitNot) { self.wrap_to_width(d, of) } else { d }
    }

    /// What arithmetic on arrays is worked out from, each thing in it that is not arithmetic worked out
    /// once, left to right: an array as where it is, a number as itself. `acts`: something worked out
    /// after this may write to memory, so that an array is copied as it is now.
    fn operands<'e>(&mut self, e: &'e TypedExpr, acts: bool) -> Operand<'e> {
        let Ty::Array { elem, .. } = &e.ty else { return Operand::Number(self.lower_scalar(e)) };
        match &e.kind {
            TypedExprKind::Binary { op, wrapping, line, left, right } => {
                let l = self.operands(left, acts || !only_reads(right, self.lowerer.prog.functions));
                let r = self.operands(right, acts);
                Operand::Binary { op: (*op, *wrapping, *line), of: number_of(&left.ty), to: elem, sides: Box::new((l, r)) }
            }
            TypedExprKind::Unary { op, expr } => Operand::Unary { op: *op, of: elem, x: Box::new(self.operands(expr, acts)) },
            TypedExprKind::Cast { expr, .. } if expr.ty != e.ty => {
                Operand::Cast { from: number_of(&expr.ty), to: elem, x: Box::new(self.operands(expr, acts)) }
            }
            // A function of `std.math` on each element.
            TypedExprKind::Call { fn_id, args } if element_by_element(e, self.lowerer.prog.functions) => {
                let acts_after = |i: usize| acts || args[i + 1..].iter().any(|a| !only_reads(a, self.lowerer.prog.functions));
                let acts: Vec<bool> = (0..args.len()).map(acts_after).collect();
                let args = args.iter().zip(acts).map(|(a, acts)| self.operands(a, acts)).collect();
                Operand::Call { fn_id: *fn_id, args }
            }
            _ => {
                let mut at = self.lower_lvalue(e);
                if acts && is_storage(e) {
                    at = self.copied(at, &e.ty);
                }
                Operand::Array { at, of: elem }
            }
        }
    }

    /// The address of a copy of the `ty` at `at`.
    fn copied(&mut self, at: VReg, ty: &Ty) -> VReg {
        let (size, align) = (self.lowerer.prog.types.size_of(ty), self.lowerer.prog.types.align_of(ty));
        let slot = self.new_slot(size, align);
        let copy = self.new_vreg(IrTy::I64);
        self.emit(Instr::SlotAddr { dst: copy, slot });
        self.emit(Instr::MemCopy { dst: copy, src: at, size });
        copy
    }

    /// One element of what `operands` took apart, `at` giving where an array's is.
    fn one_element(&mut self, x: &Operand, at: &dyn Fn(&mut Self, VReg, usize) -> VReg) -> VReg {
        match x {
            Operand::Number(v) => *v,
            Operand::Array { at: base, of } => {
                let addr = at(self, *base, self.lowerer.prog.types.size_of(of));
                let dst = self.new_vreg(IrLowerer::ir_ty_of(of));
                self.emit(Instr::Load { dst, addr, size: mem_size_of(of), signed: of.is_signed() });
                dst
            }
            Operand::Binary { op, of, to, sides } => {
                let l = self.one_element(&sides.0, at);
                let r = self.one_element(&sides.1, at);
                self.binary_number(*op, l, r, of, to)
            }
            Operand::Call { fn_id, args } => {
                let f = &self.lowerer.prog.functions[*fn_id];
                let args = args.iter().zip(&f.params).map(|(a, (_, ty))| (self.one_element(a, at), IrLowerer::ir_ty_of(ty))).collect();
                let ret_ty = IrLowerer::ir_ty_of(&f.ret);
                let dst = self.new_vreg(ret_ty);
                self.emit(Instr::Call { dst: Some(dst), fn_id: *fn_id, args, ret_ty: Some(ret_ty) });
                dst
            }
            Operand::Unary { op, of, x } => {
                let s = self.one_element(x, at);
                self.unary_number(*op, s, of)
            }
            Operand::Cast { from, to, x } => {
                let s = self.one_element(x, at);
                self.cast_number(s, from, to)
            }
        }
    }

    /// `s`, of type `from`, as a `to`: a number, an address, or a `bool`.
    fn cast_number(&mut self, s: VReg, from: &Ty, to: &Ty) -> VReg {
        if from.is_int() && to.is_float() {
            let d = self.new_vreg(IrLowerer::ir_ty_of(to));
            // Narrower unsigned types are held zero-extended, so reading them as
            // signed is already right. Only `u64` can have its top bit set.
            self.emit(Instr::IntToFloat {
                dst: d,
                src: s,
                signed: *from != Ty::U64,
            });
            d
        } else if from.is_float() && to.is_int() {
            let d = self.new_vreg(IrTy::I64);
            self.emit(Instr::FloatToInt {
                dst: d,
                src: s,
                size: IrLowerer::mem_size_of(to),
                signed: to.is_signed(),
            });
            d
        } else if *from == Ty::F64 && *to == Ty::F32 {
            let d = self.new_vreg(IrTy::F32);
            self.emit(Instr::FloatCast {
                dst: d,
                src: s,
                to_f32: true,
            });
            d
        } else if *from == Ty::F32 && *to == Ty::F64 {
            let d = self.new_vreg(IrTy::F64);
            self.emit(Instr::FloatCast {
                dst: d,
                src: s,
                to_f32: false,
            });
            d
        } else if to.is_int() {
            // From an integer, a `bool` or an address: cut to the target's width.
            let d = self.new_vreg(IrTy::I64);
            self.emit(Instr::Trunc {
                dst: d,
                src: s,
                size: IrLowerer::mem_size_of(to),
                signed: to.is_signed(),
            });
            d
        } else {
            if from.is_int() {
                self.emit_alignment_check(s, to);
            }
            s
        }
    }

    /// Work out an array's elements one at a time and write each at its place from `dst`: `element` gives
    /// one, asked with where an array's is (from its start and the size of its elements). A short array
    /// is written out, a long one is a loop. Of one of `ALL_FIRST` or fewer, every element is worked out
    /// before any is written, whatever `dst` shares memory with; of a longer one each is written at once
    /// (`elements_stay_put`).
    fn each_element(&mut self, len: usize, to: &Ty, dst: VReg, element: &mut dyn FnMut(&mut Self, &dyn Fn(&mut Self, VReg, usize) -> VReg) -> VReg) {
        let size = self.lowerer.prog.types.size_of(to);
        if len <= WRITTEN_OUT {
            let mut made = Vec::with_capacity(len);
            for i in 0..len {
                let at = |b: &mut Self, base: VReg, size: usize| {
                    let dst = b.new_vreg(IrTy::I64);
                    b.emit(Instr::AddImm { dst, src: base, imm: (i * size) as i64 });
                    dst
                };
                made.push((i, element(self, &at)));
                if len > ALL_FIRST || i + 1 == len {
                    for (i, val) in made.drain(..) {
                        let addr = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: addr, src: dst, imm: (i * size) as i64 });
                        self.emit(Instr::Store { addr, val, size: mem_size_of(to) });
                    }
                }
            }
            return;
        }
        let slot = self.new_slot(8, 8);
        let place = |b: &mut Self| {
            let at = b.new_vreg(IrTy::I64);
            b.emit(Instr::SlotAddr { dst: at, slot });
            at
        };
        let zero = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: zero, val: 0 });
        let addr = place(self);
        self.emit(Instr::Store { addr, val: zero, size: MemSize::B8 });
        let (head, turn, after) = (self.new_block(), self.new_block(), self.new_block());
        self.set_term(Terminator::Jump(head));
        self.cur_bb = head;
        let (i, end, more) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
        let addr = place(self);
        self.emit(Instr::Load { dst: i, addr, size: MemSize::B8, signed: true });
        self.emit(Instr::ConstInt { dst: end, val: len as i64 });
        self.emit(Instr::BinOp { dst: more, op: BinaryOp::Lt, lhs: i, rhs: end, ty: IrTy::I64, signed: true });
        self.set_term(Terminator::Branch { cond: more, then_bb: turn, else_bb: after });
        self.cur_bb = turn;
        let at = |b: &mut Self, base: VReg, size: usize| {
            let (by, dst) = (b.new_vreg(IrTy::I64), b.new_vreg(IrTy::I64));
            b.emit(Instr::MulImm { dst: by, src: i, imm: size as i32 });
            b.emit(Instr::BinOp { dst, op: BinaryOp::Add, lhs: base, rhs: by, ty: IrTy::I64, signed: false });
            dst
        };
        let val = element(self, &at);
        let to_addr = at(self, dst, size);
        self.emit(Instr::Store { addr: to_addr, val, size: mem_size_of(to) });
        let next = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: next, src: i, imm: 1 });
        let addr = place(self);
        self.emit(Instr::Store { addr, val: next, size: MemSize::B8 });
        self.set_term(Terminator::Jump(head));
        self.cur_bb = after;
    }

    /// Write `value`, of any type, to `addr`.
    fn store_expr(&mut self, value: &TypedExpr, addr: VReg) {
        if value.ty.is_aggregate() {
            self.lower_expr_into(value, addr);
        } else {
            let v = self.lower_scalar(value);
            self.emit(Instr::Store { addr, val: v, size: IrLowerer::mem_size_of(&value.ty) });
        }
    }

    /// An `ok(value)` or `err(value)` of error-union type `ty` at `addr`: tag 0 or 1, then the
    /// payload. Nothing reads the bytes between or after them, which are left as they were:
    /// an error union cannot be compared whole, and is copied, branched on and taken apart by
    /// its tag and payload alone.
    fn build_error_union(&mut self, addr: VReg, ty: &Ty, is_err: bool, payload: Option<&TypedExpr>) {
        self.store_tag(addr, ty, is_err as i64);
        if let Some(p) = payload {
            let paddr = self.error_payload_addr(addr, ty);
            self.store_expr(p, paddr);
        }
    }

    /// Work out error union `eu` into a slot of its own and branch on its tag: an error goes
    /// to the first block, a success to the second. Gives the slot's address and the blocks;
    /// the current block is left terminated.
    fn branch_on_error(&mut self, eu: &TypedExpr) -> (VReg, BlockId, BlockId) {
        let size = self.lowerer.prog.types.size_of(&eu.ty);
        let slot = self.new_slot(size, 8);
        let addr = self.new_vreg(IrTy::I64);
        self.emit(Instr::SlotAddr { dst: addr, slot });
        self.lower_expr_into(eu, addr);
        let tag = self.load_tag(addr, &eu.ty);
        // The success block first, as code is laid out in block order.
        let ok_bb = self.new_block();
        let err_bb = self.new_block();
        self.set_term(Terminator::Branch { cond: tag, then_bb: err_bb, else_bb: ok_bb });
        (addr, err_bb, ok_bb)
    }

    /// `try eu`: on an error, return it from the function, running every `defer`; otherwise
    /// carry on in a new block. Gives the address of the `ok` value.
    fn lower_try(&mut self, eu: &TypedExpr) -> VReg {
        let (eu_addr, err_bb, ok_bb) = self.branch_on_error(eu);
        self.cur_bb = err_bb;
        let sret = self.sret_vreg.expect("a function with `try` returns an error union");
        let fn_ty = self.ret_ty_ast.clone();
        self.store_tag(sret, &fn_ty, 1);

        if let Ty::ErrorUnion { err, .. } = &eu.ty {
            let err_size = self.lowerer.prog.types.size_of(err);
            let src = self.error_payload_addr(eu_addr, &eu.ty);
            let dst = self.error_payload_addr(sret, &fn_ty);
            self.emit(Instr::MemCopy { dst, src, size: err_size });
        }
        self.emit_defers_from(0, true);
        self.set_term(Terminator::Ret(None));
        self.cur_bb = ok_bb;
        self.error_payload_addr(eu_addr, &eu.ty)
    }

    /// The address of a destination: one given, or a slot's, worked out where it is needed.
    fn dest_addr(&mut self, dest: Dest) -> VReg {
        match dest {
            Dest::Addr(a) => a,
            Dest::Slot(slot) => {
                let a = self.new_vreg(IrTy::I64);
                self.emit(Instr::SlotAddr { dst: a, slot });
                a
            }
        }
    }

    /// Copy a value of type `ty` from `src` to `dst`.
    fn copy_value(&mut self, dst: VReg, src: VReg, ty: &Ty) {
        if ty.is_aggregate() {
            let size = self.lowerer.prog.types.size_of(ty);
            self.emit(Instr::MemCopy { dst, src, size });
        } else {
            let size = IrLowerer::mem_size_of(ty);
            let v = self.new_vreg(IrLowerer::ir_ty_of(ty));
            self.emit(Instr::Load { dst: v, addr: src, size, signed: ty.is_signed() });
            self.emit(Instr::Store { addr: dst, val: v, size });
        }
    }

    /// `eu catch |e| { handler }` of type `ty`. Its value, the `ok` value or the handler's
    /// last expression, goes to `out`; `None` for one with no value. Leaves the current block
    /// where both paths meet.
    fn lower_catch(
        &mut self,
        eu: &TypedExpr,
        err_binding: Option<&(String, Ty)>,
        handler: &TypedBlock,
        ty: &Ty,
        out: Option<Dest>,
    ) {
        let (eu_addr, err_bb, ok_bb) = self.branch_on_error(eu);
        let merge_bb = self.new_block();

        self.cur_bb = ok_bb;
        if let Some(out) = out {
            let src = self.error_payload_addr(eu_addr, &eu.ty);
            let dst = self.dest_addr(out);
            self.copy_value(dst, src, ty);
        }
        self.set_term(Terminator::Jump(merge_bb));

        self.cur_bb = err_bb;
        self.var_scopes.push(HashMap::new());
        if let Some((name, bty)) = err_binding {
            let bsize = self.lowerer.prog.types.size_of(bty);
            let bslot = self.new_slot(bsize, 8);
            let src = self.error_payload_addr(eu_addr, &eu.ty);
            let dst = self.dest_addr(Dest::Slot(bslot));
            self.emit(Instr::MemCopy { dst, src, size: bsize });
            self.var_scopes.last_mut().unwrap().insert(name.clone(), (bslot, bty.clone()));
        }
        let depth = self.open_handler_scope();
        for (idx, st) in handler.stmts.iter().enumerate() {
            if self.is_terminated() {
                break;
            }
            self.mark_statement(handler, idx);
            if idx + 1 == handler.stmts.len()
                && let (TypedStmt::Expr(e), Some(out)) = (st, out)
            {
                let dst = self.dest_addr(out);
                self.store_expr(e, dst);
                continue;
            }
            self.lower_stmt(st);
        }
        self.close_handler_scope(depth);
        self.var_scopes.pop();
        if !self.is_terminated() {
            self.set_term(Terminator::Jump(merge_bb));
        }
        self.cur_bb = merge_bb;
    }

    /// One `Instr::Intrinsic`, after its arguments, left to right. Gives its value, for one
    /// that gives one.
    fn lower_intrinsic(&mut self, op: crate::builtins::Intrinsic, args: &[TypedExpr]) -> Option<VReg> {
        // A constant of the build, with the same value in a constant as when the program runs.
        if op == crate::builtins::Intrinsic::DebugBuild {
            let on = if self.lowerer.comptime { self.lowerer.prog.debug_build } else { self.lowerer.debug_checks };
            let d = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt { dst: d, val: on as i64 });
            return Some(d);
        }
        let args: Vec<VReg> = args.iter().map(|a| self.lower_scalar(a)).collect();
        let dst = op.has_result().then(|| self.new_vreg(IrTy::I64));
        self.emit(Instr::Intrinsic { op, dst, args });
        dst
    }

    fn lower_union_tag(&mut self, expr: &TypedExpr) -> VReg {
        if let TypedExprKind::UnionLit { tag, .. } = &expr.kind {
            let d = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt {
                dst: d,
                val: *tag,
            });
            return d;
        }
        let sz = self.lowerer.prog.types.size_of(&expr.ty);
        let align = self.lowerer.prog.types.align_of(&expr.ty);
        let tmp = self.new_slot(sz, align);
        let addr = self.new_vreg(IrTy::I64);
        self.emit(Instr::SlotAddr { dst: addr, slot: tmp });
        self.lower_expr_into(expr, addr);
        self.load_tag(addr, &expr.ty)
    }
}

/// A type as `std.reflect` describes it: which `Kind`, and what the description lists.
struct TypeDesc {
    kind: &'static str,
    /// How a value is compared and hashed, and whether that is one run over all its bytes.
    plan: Vec<StepDesc>,
    plain: bool,
    /// A distinct type's base, described too.
    base: Option<Ty>,
    fields: Vec<FieldDesc>,
    variants: Vec<VariantDesc>,
    elem: Option<Ty>,
    len: i64,
    tag_size: i64,
    flag_at: i64,
}

struct FieldDesc {
    name: String,
    offset: usize,
    ty: Ty,
    bits: Option<(u8, u8)>,
}

struct VariantDesc {
    name: String,
    tag: i64,
    fields: Vec<FieldDesc>,
    plan: Vec<StepDesc>,
}

/// One step of a comparison plan (`std.reflect.Step`): `op` names the `Op` variant, and `info` is
/// the type whose description the step points at.
#[derive(Clone)]
struct StepDesc {
    op: &'static str,
    offset: usize,
    len: usize,
    info: Option<Ty>,
}

// The most bytes a run of a plan is split into steps of 8, 4, 2 and 1 for; a longer one is one
// step. And the most steps an array's elements are written out into before it is one step.
const PLAN_SPLIT: usize = 64;
const PLAN_INLINE: usize = 16;

/// How a value of `ty` is compared and hashed, the plan its type description carries (REFERENCE.md
/// §5), and whether that is one run over all its bytes.
fn plan_of(types: &TypeTable, ty: &Ty) -> (Vec<StepDesc>, bool) {
    let mut raw = Vec::new();
    collect_steps(types, ty, 0, &mut raw);
    plan_from(raw, types.size_of(ty))
}

// The most comparisons `==` on a record is written out as, where it stands, rather than called.
const COMPARED_IN_PLACE: usize = 8;

/// For a type whose comparison plan is a few numbers, what `==` on it compares: the place of each
/// and the type it is compared as (its bytes as a whole number, a float by its value). `None` for
/// a larger type, or one that holds text, a choice or an optional, which `std.reflect` compares.
pub(crate) fn compared_in_place(types: &TypeTable, ty: &Ty) -> Option<Vec<(usize, Ty)>> {
    let (plan, _) = plan_of(types, ty);
    if plan.len() > COMPARED_IN_PLACE {
        return None;
    }
    plan.iter()
        .map(|s| {
            let as_ty = match (s.op, s.len) {
                ("Bytes", 1) => Ty::U8,
                ("Bytes", 2) => Ty::U16,
                ("Bytes", 4) => Ty::U32,
                ("Bytes", 8) => Ty::U64,
                ("Float", 4) => Ty::F32,
                ("Float", 8) => Ty::F64,
                _ => return None,
            };
            Some((s.offset, as_ty))
        })
        .collect()
}

/// The plan for steps collected at their offsets: the bytes merged into runs, each split into
/// steps of 8, 4, 2 and 1 bytes unless longer than `PLAN_SPLIT`.
fn plan_from(mut raw: Vec<StepDesc>, size: usize) -> (Vec<StepDesc>, bool) {
    raw.sort_by_key(|s| s.offset);
    let mut out: Vec<StepDesc> = Vec::new();
    let mut run: Option<(usize, usize)> = None;
    let flush = |run: &mut Option<(usize, usize)>, out: &mut Vec<StepDesc>| {
        let Some((start, end)) = run.take() else { return };
        let len = end - start;
        if len > PLAN_SPLIT {
            out.push(StepDesc { op: "Bytes", offset: start, len, info: None });
            return;
        }
        let mut at = start;
        while at < end {
            let width = [8, 4, 2, 1].into_iter().find(|w| *w <= end - at).unwrap_or(1);
            out.push(StepDesc { op: "Bytes", offset: at, len: width, info: None });
            at += width;
        }
    };
    for step in raw {
        if step.op == "Bytes" {
            match &mut run {
                Some((_, end)) if step.offset <= *end => *end = (*end).max(step.offset + step.len),
                _ => {
                    flush(&mut run, &mut out);
                    run = Some((step.offset, step.offset + step.len));
                }
            }
        } else {
            flush(&mut run, &mut out);
            out.push(step);
        }
    }
    flush(&mut run, &mut out);
    let mut covered = 0;
    let plain = out.iter().all(|s| {
        let next = s.op == "Bytes" && s.offset == covered;
        covered += s.len;
        next
    }) && covered == size;
    (out, plain)
}

/// The steps for a value of `ty` at `offset`, before runs are merged.
fn collect_steps(types: &TypeTable, ty: &Ty, offset: usize, out: &mut Vec<StepDesc>) {
    let size = types.size_of(ty);
    let step = |op: &'static str, info: Option<Ty>| StepDesc { op, offset, len: size, info };
    match ty {
        Ty::Distinct(_, base) => collect_steps(types, base, offset, out),
        Ty::Void | Ty::Value(..) => {}
        Ty::F32 | Ty::F64 => out.push(step("Float", None)),
        Ty::Slice(_) => out.push(step("Slice", Some(ty.clone()))),
        // `?*T` and `?fn` are the address, null for nothing.
        Ty::Optional(_) if ty.is_optional_pointer() => out.push(step("Bytes", None)),
        Ty::Optional(_) => out.push(step("Optional", Some(ty.clone()))),
        Ty::Array { elem, len } => {
            let (inner, plain) = plan_of(types, elem);
            let stride = types.size_of(elem);
            if plain {
                out.push(step("Bytes", None));
            } else if inner.len() * *len <= PLAN_INLINE {
                for i in 0..*len {
                    out.extend(inner.iter().map(|s| StepDesc { offset: offset + i * stride + s.offset, ..s.clone() }));
                }
            } else {
                out.push(step("Array", Some(ty.clone())));
            }
        }
        Ty::Struct(id) => {
            let s = &types.structs[*id];
            if s.overlay {
                out.push(step("Refused", None));
                return;
            }
            for f in &s.fields {
                // A bit field is its unit's bytes, which its neighbours share.
                if f.bits.is_some() {
                    out.push(StepDesc { op: "Bytes", offset: offset + f.offset, len: types.size_of(&f.ty), info: None });
                } else {
                    collect_steps(types, &f.ty, offset + f.offset, out);
                }
            }
        }
        Ty::Union(_) | Ty::ErrorUnion { .. } => out.push(step("Choice", Some(ty.clone()))),
        Ty::Interface(_) => out.push(step("Refused", None)),
        Ty::Bool | Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 | Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 | Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } => {
            out.push(step("Bytes", None))
        }
    }
}

impl TypeDesc {
    fn new(kind: &'static str) -> Self {
        TypeDesc { kind, plan: Vec::new(), plain: false, base: None, fields: Vec::new(), variants: Vec::new(), elem: None, len: 0, tag_size: 0, flag_at: -1 }
    }

    /// The types this description points at, each of which gets a description too.
    fn reaches(&self) -> Vec<Ty> {
        let mut out: Vec<Ty> = self.fields.iter().map(|f| f.ty.clone()).collect();
        out.extend(self.base.clone());
        out.extend(self.variants.iter().flat_map(|v| v.fields.iter().map(|f| f.ty.clone())));
        out.extend(self.elem.clone());
        let plans = self.plan.iter().chain(self.variants.iter().flat_map(|v| v.plan.iter()));
        out.extend(plans.filter_map(|s| s.info.clone()));
        out
    }
}

fn unnamed(offset: usize, ty: &Ty) -> FieldDesc {
    FieldDesc { name: String::new(), offset, ty: ty.clone(), bits: None }
}

/// How `std.reflect` describes `ty`, with its comparison plans.
fn describe_type(types: &TypeTable, ty: &Ty) -> TypeDesc {
    let mut d = describe_shape(types, ty);
    (d.plan, d.plain) = plan_of(types, ty);
    let size = types.size_of(ty);
    for v in &mut d.variants {
        let mut raw = Vec::new();
        for f in &v.fields {
            collect_steps(types, &f.ty, f.offset, &mut raw);
        }
        v.plan = plan_from(raw, size).0;
    }
    d
}

fn describe_shape(types: &TypeTable, ty: &Ty) -> TypeDesc {
    match ty {
        Ty::Void | Ty::Value(..) => TypeDesc::new("Void"),
        Ty::Bool => TypeDesc::new("Bool"),
        Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 => TypeDesc::new("Int"),
        Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 => TypeDesc::new("Uint"),
        Ty::F32 | Ty::F64 => TypeDesc::new("Float"),
        // As its base is, under its own name, with its base described too.
        Ty::Distinct(_, base) => {
            let mut d = describe_shape(types, base);
            d.base = Some((**base).clone());
            d
        }
        Ty::Ptr(e) | Ty::Row(e) | Ty::Slice(e) => {
            let mut d = TypeDesc::new(match ty {
                Ty::Ptr(_) => "Pointer",
                Ty::Row(_) => "Row",
                _ => "Slice",
            });
            d.elem = Some((**e).clone());
            d
        }
        Ty::Optional(e) => {
            let mut d = TypeDesc::new("Optional");
            d.elem = Some((**e).clone());
            // `?*T` and `?fn` are the pointer, null for nothing; any other has a flag byte.
            d.flag_at = if ty.is_optional_pointer() { -1 } else { types.opt_flag_offset(ty) as i64 };
            d
        }
        Ty::Array { elem, len } => {
            let mut d = TypeDesc::new("Array");
            d.elem = Some((**elem).clone());
            d.len = *len as i64;
            d
        }
        Ty::Struct(id) => {
            let s = &types.structs[*id];
            // A tuple is a record named after its types, with fields named `0`, `1`, ...
            let kind = if s.overlay { "Overlay" } else if s.name.starts_with('(') { "Tuple" } else { "Record" };
            let mut d = TypeDesc::new(kind);
            // Each field's type as declared: a distinct one kept.
            let declared = types.declared_fields.get(id);
            d.fields = s
                .fields
                .iter()
                .enumerate()
                .map(|(k, f)| FieldDesc {
                    name: f.name.clone(),
                    offset: f.offset,
                    ty: declared.and_then(|tys| tys.get(k)).unwrap_or(&f.ty).clone(),
                    bits: f.bits,
                })
                .collect();
            d
        }
        Ty::Union(id) => {
            let u = &types.unions[*id];
            let mut d = TypeDesc::new("Choice");
            d.tag_size = types.tag_size(ty) as i64;
            d.variants = u
                .variants
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    let tys = types.declared_payloads.get(&(*id, k)).unwrap_or(&v.payload_tys);
                    VariantDesc {
                        name: v.name.clone(),
                        tag: v.tag,
                        fields: tys.iter().zip(&v.payload_offsets).map(|(t, &o)| unnamed(o, t)).collect(),
                        plan: Vec::new(),
                    }
                })
                .collect();
            d
        }
        Ty::ErrorUnion { ok, err } => {
            let mut d = TypeDesc::new("ErrorUnion");
            d.tag_size = types.tag_size(ty) as i64;
            let at = types.error_payload_offset(ty);
            let payload = |t: &Ty| if *t == Ty::Void { Vec::new() } else { vec![unnamed(at, t)] };
            d.variants = vec![
                VariantDesc { name: "ok".to_string(), tag: 0, fields: payload(ok), plan: Vec::new() },
                VariantDesc { name: "err".to_string(), tag: 1, fields: payload(err), plan: Vec::new() },
            ];
            d
        }
        Ty::Interface(_) => TypeDesc::new("Interface"),
        Ty::Fn { .. } => TypeDesc::new("Function"),
    }
}

/// The descriptions' bytes as they are built, and the words in them that point back into
/// them (`IrGlobal::init_self`).
struct Blob {
    bytes: Vec<u8>,
    ptrs: Vec<(usize, usize)>,
}

impl Blob {
    fn int(&mut self, at: usize, v: i64, width: usize) {
        self.bytes[at..at + width].copy_from_slice(&v.to_le_bytes()[..width]);
    }

    fn ptr(&mut self, at: usize, target: usize) {
        self.ptrs.push((at, target));
    }

    /// `count` items starting at `start`, as a slice's pointer and length. An empty one points
    /// at the start of the descriptions, so that no slice is null.
    fn slice(&mut self, at: usize, start: usize, count: usize) {
        self.ptr(at, if count == 0 { 0 } else { start });
        self.int(at + 8, count as i64, 8);
    }

    /// Room for `n` bytes at the end, aligned to 8; where it starts.
    fn reserve(&mut self, n: usize) -> usize {
        let start = crate::types::align_up(self.bytes.len(), 8);
        self.bytes.resize(start + n, 0);
        start
    }

    /// A `str` at `at` holding `s`, whose bytes go at the end.
    fn text(&mut self, at: usize, s: &str) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(s.as_bytes());
        self.slice(at, start, s.len());
    }
}

/// Whether `e` is a constant whose bytes are all zero: `0`, `false`, `null`, `+0.0`, or a record,
/// array or repeated array made only of those. Storing one into memory just zeroed changes
/// nothing, and evaluating it has no effect.
fn is_zero_value(e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::Int(0) | TypedExprKind::Bool(false) | TypedExprKind::Null => true,
        TypedExprKind::Float(f) => f.to_bits() == 0,
        TypedExprKind::StructLit { fields, .. } => fields.iter().all(|(_, f)| is_zero_value(f)),
        TypedExprKind::ArrayLit(items) => items.iter().all(is_zero_value),
        TypedExprKind::ArrayRepeat { val, .. } => is_zero_value(val),
        _ => false,
    }
}
