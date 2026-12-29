use crate::quick::{HashMap, HashSet};
use std::fmt;

use crate::ast::{AssignOp, BinaryOp, CallConv, UnaryOp};
use crate::builtins::{Instead, OnRows};
use crate::comptime::fixed::Init;
use crate::diag::Place;
use crate::typed_ast::*;
use crate::types::*;

mod pattern;
mod text_table;

pub type VReg = usize;
pub type SlotId = usize;
pub type BlockId = usize;
pub type StringId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IrTy {
    I64,
    F32,
    F64,
    /// A row: `n` numbers side by side in one register. The ordinary instructions carry one (`Load`, `Store`, `BinOp`, `Math`, `Copy`),
    /// so that a pass treats it as any value; the instructions for lanes are made of them last
    /// (`crate::rows::settle`). Never in a program lowered for the interpreters (`IrLowerer::rows`),
    /// whose registers hold one number.
    Wide { of: Kind, n: u8 },
}

/// What the numbers of a row are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    F32,
    F64,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
}

impl Kind {
    pub const ALL: [Kind; 10] = [Kind::F32, Kind::F64, Kind::I8, Kind::U8, Kind::I16, Kind::U16, Kind::I32, Kind::U32, Kind::I64, Kind::U64];

    pub fn of(ty: &Ty) -> Option<Kind> {
        Some(match ty.base() {
            Ty::F32 => Kind::F32,
            Ty::F64 => Kind::F64,
            Ty::I8 => Kind::I8,
            Ty::U8 => Kind::U8,
            Ty::I16 => Kind::I16,
            Ty::U16 => Kind::U16,
            Ty::I32 => Kind::I32,
            Ty::U32 => Kind::U32,
            Ty::I64 => Kind::I64,
            Ty::U64 => Kind::U64,
            _ => return None,
        })
    }

    pub fn bytes(self) -> usize {
        match self {
            Kind::I8 | Kind::U8 => 1,
            Kind::I16 | Kind::U16 => 2,
            Kind::F32 | Kind::I32 | Kind::U32 => 4,
            Kind::F64 | Kind::I64 | Kind::U64 => 8,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Kind::F32 | Kind::F64)
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Kind::I8 | Kind::I16 | Kind::I32 | Kind::I64)
    }

    /// How one of them is read and written by itself, and the register it is then in.
    pub fn one(self) -> (MemSize, IrTy) {
        match self {
            Kind::F32 => (MemSize::F32, IrTy::F32),
            Kind::F64 => (MemSize::F64, IrTy::F64),
            _ => (match self.bytes() { 1 => MemSize::B1, 2 => MemSize::B2, 4 => MemSize::B4, _ => MemSize::B8 }, IrTy::I64),
        }
    }
}

impl IrTy {
    /// Of a row of floats, whether they are of 32 bits.
    pub fn single(self) -> Option<bool> {
        match self {
            IrTy::Wide { of: Kind::F32, .. } => Some(true),
            IrTy::Wide { of: Kind::F64, .. } => Some(false),
            _ => None,
        }
    }

    /// A row of `n` floats.
    pub fn floats(single: bool, n: u8) -> IrTy {
        IrTy::Wide { of: if single { Kind::F32 } else { Kind::F64 }, n }
    }

    pub fn is_float(self) -> bool {
        matches!(self, IrTy::F32 | IrTy::F64)
    }

    /// Whether its value is kept in a register of floats: a float, or several.
    pub fn in_xmm(self) -> bool {
        !matches!(self, IrTy::I64)
    }

    /// The bytes of the elements a wide value has, in the 16 or 32 of its register.
    pub fn wide_bytes(self) -> usize {
        match self {
            IrTy::Wide { of, n } => n as usize * of.bytes(),
            _ => 0,
        }
    }

    /// Whether it needs the register's 256 bits.
    pub fn ymm(self) -> bool {
        self.wide_bytes() > 16
    }

    /// How many numbers a row has.
    pub fn items(self) -> usize {
        match self {
            IrTy::Wide { n, .. } => n as usize,
            _ => 1,
        }
    }

    /// How a row is read and written.
    pub fn row_size(self) -> MemSize {
        match self {
            IrTy::Wide { of, n } => MemSize::Row { of, n },
            _ => unreachable!("a row's type"),
        }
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
    /// A row's (`IrTy::Wide`).
    Row { of: Kind, n: u8 },
}

/// The most bytes one value has: what a pass that asks which reads a write may touch looks back by.
pub const WIDEST: i64 = 32;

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

#[derive(Debug, Clone, PartialEq)]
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
    /// The two places are apart or the same, unless `over`: they may then lie over each other in part,
    /// and `dst` holds after it what `src` held before. `by_32`: copied 32 bytes at a time, as what it
    /// holds is worked (`TypeTable::worked_by_32`), and not 16.
    MemCopy { dst: VReg, src: VReg, size: usize, over: bool, by_32: bool },
    MemZero { dst: VReg, size: usize },
    /// `imm` is a number of 32 bits with a sign, which is what the processor adds.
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
    /// Which values belong together, each an element's of one operation on a small array (M393):
    /// written where the operation is lowered, after its last store, and read and taken out by
    /// `crate::wide`. It is not a use of them, emits nothing, and no pass moves it.
    Lanes { vals: Vec<VReg> },
    /// `val`, read as a choice's tag, is one of `0..n` from here on. Written by lowering, and read and
    /// taken out by `crate::opt::form_switches`. As `Lanes`, not a use, no code, and moved by no pass:
    /// the same byte read before for something else may be any.
    Below { val: VReg, n: i64 },
    /// `bytes` of memory at `addr` in the first lanes of `dst`, the rest of the register whatever came.
    /// With `whole` the memory holds whole numbers of that size, with a sign or without, and each lane
    /// is the float `IntToFloat` makes of one.
    WideLoad { dst: VReg, addr: VReg, bytes: u8, whole: Option<(MemSize, bool)> },
    /// The first `bytes` of `val`'s lanes to `addr`, and nothing beside them.
    WideStore { addr: VReg, val: VReg, bytes: u8 },
    /// A row at `addr` read, and one written, only in the lanes that `mask` has all ones in, a row of whole
    /// numbers as wide as the lanes, of four bytes or eight. The other lanes touch no memory, which may not be
    /// there, and read as 0. `bytes` is the row's.
    LoadWhere { dst: VReg, addr: VReg, mask: VReg, bytes: u8 },
    StoreWhere { addr: VReg, val: VReg, mask: VReg, bytes: u8 },
    /// `op` (`+`, `-`, `*`, `/`) lane by lane.
    WideOp { dst: VReg, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy },
    /// The float `src` in every lane.
    Splat { dst: VReg, src: VReg, ty: IrTy },
    /// One of the processor's operations of `std.math` (`MathOp`), lane by lane, the same bits in each
    /// lane as `Math` gives for one: `Min`, `Max`, `Sqrt`, `Abs`, `CopySign`, `Floor`, `Ceil`, `Trunc`,
    /// `Even`, `Fma`.
    WideMath { dst: VReg, op: MathOp, args: [VReg; 3], ty: IrTy },
    /// Lane by lane, `yes` where `lhs op rhs` holds and `no` where it does not (`args` is `[lhs, rhs,
    /// yes, no]`): a float chosen by a comparison of floats, as `Select` chooses one, the comparison
    /// kept in the register for the choice.
    WideSelect { dst: VReg, op: BinaryOp, args: [VReg; 4], ty: IrTy },
    /// A whole number whose bit `i` is whether `lhs op rhs` holds in lane `i`: comparisons that go to
    /// `bits.mask`, which are never each made a `bool`. The bits of lanes with no element are 0 only
    /// where the lanes fill the register. `ty` is that of the two sides.
    WideMask { dst: VReg, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy },
    /// Lane `i` of `dst` is lane `picks[i]` of `src`: a name of several letters (`v.zyx`).
    Shuffle { dst: VReg, src: VReg, picks: [u8; 4], ty: IrTy },
    /// The source position of the statement whose code follows: file `file` of
    /// `IrProgram::files`, line and column from 1; line 0 for code the compiler made, after what was
    /// written into it. Emits nothing; it marks where a
    /// statement's code starts, for the line table and compile-time errors. Present only when
    /// positions were asked for (`--debug`), and moved by no pass.
    /// `called_from`: for code inlined into another function, the file and line of the call
    /// in that function it was inlined at (the outermost, when inlined more than once).
    /// `scope`: which of `IrFn::scopes` names what the program can name there.
    Pos { file: u32, line: u32, col: u32, called_from: Option<(u32, u32)>, scope: u32 },
    /// The scope the local in `slot` was declared in ends here, or a loop's turn does. Only what is
    /// lowered for an interpreter that keeps account of memory has it ([`IrLowerer::lower_by_elements`]):
    /// no pass and no code generation sees one.
    Ended { slot: SlotId },
    /// What was never written of `slot` counts as zeros from here: a `let` is about to be compared,
    /// padding and all, with the copy kept of it. Where `Ended` is, and nowhere else.
    Filled { slot: SlotId },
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
        matches!(self, Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. })
    }
}

/// One name a debugger can show, where all that `up` has can be named too. Of two alike the one here is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    pub up: u32,
    /// Where its value is (`StackSlot::local`); none once nothing uses it.
    pub slot: Option<SlotId>,
}

/// A source position as `Instr::Pos` holds it: file, line, column, for inlined code the file
/// and line of the call it was inlined at, and its scope.
pub type PosAt = (u32, u32, u32, Option<(u32, u32)>, u32);

/// For variants whose tags do not count on from the first: the least tag, and for each number from it
/// to the greatest the place of the variant with that tag, counted from 1, 0 where there is none.
/// None where the tags do count on, or lie so far apart that the table would be large for what it saves.
fn places_by_tag(tags: &[i64]) -> Option<(i64, Vec<u16>)> {
    let (&least, &greatest) = (tags.iter().min()?, tags.iter().max()?);
    if tags.iter().enumerate().all(|(k, &t)| t == tags[0].wrapping_add(k as i64)) || tags.len() >= usize::from(u16::MAX) {
        return None;
    }
    let span = usize::try_from(greatest.checked_sub(least)?).ok()?;
    if span >= tags.len() * 8 + 64 {
        return None;
    }
    let mut places = vec![0; span + 1];
    for (k, &t) in tags.iter().enumerate() {
        places[(t - least) as usize] = k as u16 + 1;
    }
    Some((least, places))
}

/// For each block of `f`, by its place in `f.blocks`, the statement its first instructions
/// belong to: the one a predecessor ended in (BUG 355). Code as it is lowered says so itself, at the
/// start of each block (`FnBuilder::emit`); a block an optimizer pass makes may not, and what was last
/// written in the order the blocks happen to stand in is another statement's. Of several predecessors the
/// first in that order whose position is known is taken. `None` for the first block, and for
/// every block of a function that keeps no positions.
pub fn positions_at_block_starts(f: &IrFn) -> Vec<Option<PosAt>> {
    let last_in = |bb: &BasicBlock| -> Option<PosAt> {
        bb.instrs.iter().rev().find_map(|i| match *i {
            Instr::Pos { file, line, col, called_from, scope } => Some((file, line, col, called_from, scope)),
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
    /// Two halves of a row side by side; `ty` is that of the row they make. A half may be a number: a
    /// float, or as many of a general register's low bits as half the row has.
    Join,
    /// Of each 16 bytes of two rows, two of the first's numbers there and then two of the second's, or
    /// one and one of doubles: which, as `vshufps` and `vshufpd` have it.
    Pick(u8),
    /// The first halves of two rows side by side, or their second.
    Sides(u8),
    /// The low bits of a general register as a row of eight bytes or fewer, whose type is `ty`.
    Word,
    /// Whole numbers of a size, with a sign or without, side by side in the bits of the operand (a
    /// general register's where they are eight bytes or fewer, and otherwise a row's), each made a
    /// float; `ty` is that of the row they make.
    Spread(MemSize, bool),
    /// The `f32`s of a row of half the size, each made an `f64`; `ty` is that of the row they make.
    Widen,
    /// A row's numbers with their signs turned over.
    Negate,
    /// Number `i` of a row, and the row with another number there; `ty` is the row's.
    Item(u8),
    Put(u8),
    /// The first half of a row or its second, a row half as long.
    Half(u8),
    /// The low eight bits as eight bytes of 1 or 0, which is a row of `bool`, and back. Of a row of
    /// `bool`, `ty` being its type, a bit for each.
    Bools,
    Mask,
    /// Whether each number of a row is so to its fellow of another, as a row of `bool`, whose type is
    /// `ty`: sixteen of them or thirty-two (`Instr::WideMask` gives a bit for each).
    Holds(BinaryOp),
    /// The whole numbers of a row, each made as wide as `ty`'s, with the sign the row's kind has or
    /// none; as many `bool`s in a general register are bytes with none. Where they are as wide, the
    /// same bits taken for another kind.
    Extend,
    /// The whole numbers of a row, each cut to its low bits, as many as `ty`'s have.
    Narrow,
    /// The same of numbers with a sign, each made the nearest there is in `ty`'s kind.
    Pack,
    /// A row's numbers moved down by so many bytes, zeros coming in above: of sixteen bytes or fewer.
    Past(u8),
    /// All ones in each lane where the first is so to the second, whole numbers or floats, and 0 in the
    /// others, `ty`'s being whole numbers as wide; and the third there, and 0 in the others.
    Where(BinaryOp),
    Keep(BinaryOp),
    /// Of two rows of two-byte numbers the high half of each product, with a sign or without as `ty`'s kind
    /// is; and `(a * b + 0x4000) >> 15` of numbers with a sign.
    High,
    HighRound,
    /// The sum or the difference of numbers of one byte or two, made the nearest there is in `ty`'s kind.
    Near(BinaryOp),
    /// `(a + b + 1) >> 1` of numbers of one byte or two without a sign.
    Average,
    /// The products of two-byte numbers with a sign, each two beside each other added up; `ty` is a row of four-byte
    /// numbers, half as many.
    Pairs,
    /// How far bytes without a sign are from each other, each eight beside each other added up; `ty` is a row of
    /// eight-byte numbers, an eighth as many.
    Apart,
    /// Of each 16 bytes of two rows the numbers of the lower halves by turns, or of the upper: the first's and then the second's.
    Weave(u8),
    /// The `f64`s of a row, each made the nearest `f32`; `ty` is that of the row they make.
    Single,
    /// A round of AES forward or backward, of a block and a round key, or the last round of either; what turns a round
    /// key for the way back; and the product, with no carry between the bits, of one half of the first by one of the
    /// second, as `vpclmulqdq`'s last byte has it.
    Aes { back: bool, last: bool },
    AesKey,
    NoCarry(u8),
    /// Of the eight-byte numbers of two rows the low halves multiplied, taken with a sign or without: the whole
    /// product, eight bytes again.
    LowHalves(bool),
    /// The `f32`s of a row, each made an `i32` as `as` makes one: the nearest there is of one too large
    /// or too small, and 0 of a NaN.
    Whole,
    /// A row's whole numbers with every bit turned over.
    Flip,
    /// A row of numbers of four or eight bytes the other way round, the last first.
    Turned,
    /// Shifted by one amount, a number, or each by its own, those of a row: 0 to 63, past the width as
    /// the numbers' own shift has it.
    Up,
    Down,
    /// The same by an amount that is known.
    UpBy(u8),
    DownBy(u8),
}

impl MathOp {
    /// How many operands it has.
    pub fn takes(self) -> usize {
        match self {
            MathOp::Fma | MathOp::Keep(_) | MathOp::DivWide | MathOp::Carry | MathOp::Borrow => 3,
            MathOp::Aes { .. } | MathOp::NoCarry(_) | MathOp::High | MathOp::HighRound | MathOp::Near(_) | MathOp::Average | MathOp::Pairs | MathOp::Apart | MathOp::Weave(_) | MathOp::Pick(_) | MathOp::Sides(_) | MathOp::Holds(_) | MathOp::Where(_) | MathOp::Up | MathOp::Down | MathOp::CopySign | MathOp::LowHalves(_) | MathOp::Join | MathOp::Put(_) | MathOp::Min | MathOp::Max | MathOp::MulHigh | MathOp::MulHighSigned | MathOp::Sum | MathOp::Low | MathOp::AndNot => 2,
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
        match (self, ty) {
            (MathOp::Bits, _) | (MathOp::Mask, IrTy::Wide { .. }) => IrTy::I64,
            (MathOp::Item(_), IrTy::Wide { of, .. }) => of.one().1,
            (MathOp::Half(_), IrTy::Wide { of, n }) => IrTy::Wide { of, n: n / 2 },
            _ => ty,
        }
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
    /// What can be named where, told by the number an `Instr::Pos` has; each after the one it is in. The
    /// first has no name. Told only in a build a debugger is to read; otherwise it is empty.
    pub scopes: Vec<Named>,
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
    /// The scope with one more name than `up` has: what is in `slot`.
    pub(crate) fn scope_in(&mut self, up: u32, slot: Option<SlotId>) -> u32 {
        if self.scopes.is_empty() {
            self.scopes.push(Named { up: 0, slot: None });
        }
        self.scopes.push(Named { up, slot });
        (self.scopes.len() - 1) as u32
    }

    /// Put the processor's instructions in place of the body, for a function that has any.
    pub(crate) fn put_instead(&mut self) {
        // One that is only written in has its own body.
        let Some(instead) = self.instead.filter(|i| !i.is_own_body()) else { return };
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
            Instead::WrittenIn | Instead::WhenCompiling(_) | Instead::Small | Instead::InPlaceOfSmall | Instead::OnRows(_) | Instead::Turned | Instead::Joined | Instead::Unfilled | Instead::Block(_) => unreachable!("asked above"),
            Instead::DivWide => put(&|dst| Instr::Math { dst, op: MathOp::DivWide, args, ty: IrTy::I64 }, IrTy::I64),
            Instead::One(op, ty) => put(&|dst| Instr::Math { dst, op, args, ty }, op.gives(ty)),
            Instead::Round(ty) => {
                let val = just_under_a_half(ty == IrTy::F32);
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
        self.scopes.clear();
        self.blocks = blocks;
        self.instead = None;
    }
}

#[derive(Debug, Clone)]
pub struct IrExtern {
    pub id: ExternId,
    pub dll: String,
    pub name: String,
    /// The program's own DLL it is in (`IrProgram::dlls`), where a package brings it.
    pub own: Option<usize>,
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

impl IrGlobal {
    /// Whether it starts as nothing but zeros, which a file need not hold.
    pub fn starts_zero(&self) -> bool {
        self.init_str.is_none() && self.init_strs.is_empty() && self.init_fns.is_empty() && self.init_self.is_empty() && self.init_bytes.iter().all(|&b| b == 0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct IrProgram {
    /// The globals whose first value is not worked out: none of them may be in a finished program
    /// (`crate::comptime::fixed::work_out`).
    pub unworked: HashSet<GlobalId>,
    pub strings: Vec<Vec<u8>>,
    /// Those that are an embedded file's contents, which begin at a multiple of 16.
    pub embedded: HashSet<StringId>,
    pub externs: Vec<IrExtern>,
    pub globals: Vec<IrGlobal>,
    pub functions: Vec<IrFn>,
    pub entry_fn: Option<FnId>,
    pub dll_exports: Vec<(String, FnId)>,
    /// The source files `Instr::Pos` names, by number.
    pub files: Vec<String>,
    /// The file of each module, by the number in a function's or a global's name (`m3_count`).
    pub module_files: Vec<String>,
    /// The types of the locals slots record (`StackSlot::local`).
    pub debug_types: Vec<crate::debuginfo::DebugType>,
    /// `std.trace`'s `stop`, through which a `--debug` program's checks stop it.
    pub trace_stop: Option<FnId>,
    /// Its `stop_from`, which the report of a fault calls (`emit::FaultReport`); kept where `stop` is.
    pub trace_stop_from: Option<FnId>,
    /// Its `tell`, which says why before either is called.
    pub trace_tell: Option<FnId>,
    /// The functions that a failed check or a `panic` calls: each says why and ends the program. The
    /// compiler's own (`stop_fn`), and `std.trace`'s `panicked` where the program has it.
    pub stops: Vec<FnId>,
    /// `std.trace`'s `crashed`, in a program: what Windows calls for a fault nothing handled.
    pub crashed: Option<FnId>,
    /// Its `panicked`, where a `panic` goes to it.
    pub panicked: Option<FnId>,
    /// Its `show`, in a windowed program.
    pub show: Option<FnId>,
    /// The DLLs the program brings with it, and `std.dlls`' `load`, which loads them before `main`
    /// where anything of theirs is used.
    pub dlls: Vec<crate::project::dlls::OwnDll>,
    pub load: Option<FnId>,
    /// An object file the program is joined with uses something of theirs, which the code here does not
    /// show.
    pub load_for_objects: bool,
    /// Every caller is to be in the stack of a program that stops: a call made last is a jump only where
    /// the calls would otherwise go on without end (`opt::form_tail_calls`).
    pub whole_stacks: bool,
}

/// Whether `name`, a function's or a global's, is that of `of` in `std.<module>`, by the file each module
/// is (`IrProgram::module_files`). A program may have a `my_of`, or an `of` of its own (BUG 765).
pub fn is_stds(module_files: &[String], name: &str, module: &str, of: &str) -> bool {
    let numbered = name.strip_prefix('m').and_then(|n| n.split_once('_')).filter(|n| n.1 == of);
    let Some(file) = numbered.and_then(|n| module_files.get(n.0.parse::<usize>().ok()?)) else { return false };
    let mut parts = file.rsplit(['/', '\\']);
    let named = parts.next().and_then(|n| n.strip_suffix(".str"));
    named.is_some_and(|n| n.eq_ignore_ascii_case(module)) && parts.next().is_some_and(|d| d.eq_ignore_ascii_case("std"))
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
    /// `TypedProgram::defaults`.
    pub defaults: &'a HashMap<(crate::types::StructId, String), TypedExpr>,
    /// The value of `debug_build()`, in constants and when the program runs. Which checks are put
    /// in is lowering's own setting: a constant is worked out with every check, whatever the build.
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
            defaults: &self.defaults,
            debug_build: self.debug_build,
        }
    }
}

/// The data the program holds for `g`, whose first value is `init`; `intern` numbers a string.
pub fn data_of(types: &TypeTable, g: &TypedGlobal, init: &Init, intern: &mut dyn FnMut(&str) -> StringId) -> IrGlobal {
    let sz = types.size_of(&g.ty).max(8);
    let mut init_bytes = vec![0u8; sz];
    let mut init_str = None;
    let mut start = |bytes: &[u8]| {
        let n = bytes.len().min(sz);
        init_bytes[..n].copy_from_slice(&bytes[..n]);
    };
    if let Some(bytes) = &init.bytes {
        start(bytes);
    } else if let Some(iv) = init.int {
        start(&iv.to_le_bytes());
    } else if let Some(fv) = init.float {
        if g.ty == Ty::F32 {
            start(&(fv as f32).to_le_bytes());
        } else {
            start(&fv.to_le_bytes());
        }
    } else if let Some(s) = &init.text {
        init_str = Some(intern(s));
        // Its length in bytes at offset 8; the linker writes the pointer before it.
        init_bytes[8..16].copy_from_slice(&(s.chars().count() as i64).to_le_bytes());
    }
    IrGlobal {
        id: g.id,
        name: g.name.clone(),
        size: sz,
        init_bytes,
        init_str,
        init_strs: init.strs.iter().map(|(at, text)| (*at, intern(text))).collect(),
        init_fns: init.fns.clone(),
        init_self: Vec::new(),
        read_only: !g.mutable,
        align: types.align_of(&g.ty).max(8),
        thread_local: g.thread_local,
    }
}

/// `std.trace`'s `stop` and `tell`, and its file.
struct TraceStop {
    stop: FnId,
    tell: FnId,
    file: String,
}

pub struct IrLowerer<'a> {
    /// The function values that can only be one function, and the function being lowered.
    only: Option<crate::only::Only>,
    here: FnId,
    prog: ProgramView<'a>,
    /// What a `--debug` program's checks stop through, except in `std.trace`'s own file, whose code ends the
    /// process itself.
    trace_stop: Option<TraceStop>,
    /// `std.trace`'s, which a `panic` of a release program goes to.
    reports: Option<Reports>,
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
    /// Whether an array of floats that fills registers is worked as rows (`IrTy::Wide`): not for the
    /// interpreters, the one that runs when compiling and rails', which hold one number at a time.
    rows: bool,
    /// The types of the locals recorded for a debugger, in a `--debug` build.
    debug_types: crate::debuginfo::DebugTypes,
    /// The types `type_info` was asked about, and those they reach, in the order their
    /// descriptions are laid out; and the global holding the descriptions.
    type_infos: Vec<Ty>,
    type_info_ids: HashMap<Ty, usize>,
    type_info_global: Option<GlobalId>,
    /// The functions that read a description's `start`: where the program can come to one, the descriptions have theirs.
    ask_starts: HashSet<FnId>,
}

/// Where a call goes.
#[derive(Clone, Copy)]
enum CallTarget {
    Direct(FnId),
    Extern(ExternId),
    Indirect(VReg),
}

/// Where a name's value is.
#[derive(Clone, Copy)]
enum Home {
    /// In a local of its own.
    Slot(SlotId),
    /// At an address, in memory that keeps what is there while the name is in use.
    At(VReg),
}

/// Where an element of an array lies, of one that starts at a register and has elements of a size.
type At<'e, B> = dyn Fn(&mut B, VReg, usize) -> VReg + 'e;

/// The names of a scope and where their values are.
#[derive(Default, Clone)]
struct Names {
    by_name: HashMap<String, (Home, Ty)>,
    /// The locals of its own among them, in the order they were declared.
    slots: Vec<SlotId>,
    /// `IrFn::scopes` as it was last told of it: the scope around it, how many of `slots` it had, and its number.
    told: (u32, usize, u32),
}

impl Names {
    fn insert(&mut self, name: String, (home, ty): (Home, Ty)) {
        if let Home::Slot(slot) = home {
            self.slots.push(slot);
        }
        self.by_name.insert(name, (home, ty));
    }

    fn get(&self, name: &str) -> Option<&(Home, Ty)> {
        self.by_name.get(name)
    }

    /// Those of `other` too.
    fn extend(&mut self, other: Names) {
        self.slots.extend(other.slots);
        self.by_name.extend(other.by_name);
    }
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
    /// Stack of variable scopes: where each name is, and its type. A block has one, and one more
    /// after each `defer` in it, so that what a deferred statement may name is the scopes there
    /// were when it was come to (BUG 553).
    var_scopes: Vec<Names>,
    /// Stack of defer scopes (parallel to lexical blocks)
    /// The deferred statements of each open scope, innermost last, each marked true if it is
    /// an `errdefer`, run only when the function returns an error.
    defer_scopes: Vec<Vec<(AtEnd, bool)>>,
    /// The names something in the function takes the address, a slice or a
    /// row of (`viewed`).
    viewed: HashSet<String>,
    /// Active loop targets: (label, continue_bb, break_bb, defer_scope_depth_at_loop)
    loop_stack: Vec<(Option<String>, BlockId, BlockId, usize)>,
    /// Where the statement being lowered is, when positions are kept, and what is being lowered of it.
    /// What is lowered inside it (`aside`) gives both back.
    statement: Option<Place>,
    last_pos: Option<Place>,
    /// The block last added to, and the place its code is marked with there (`emit`).
    marked: Option<(BlockId, Place)>,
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
        Self::lower_all(full, debug_checks, positions, true)
    }

    /// As [`Self::lower_with_options`], for an interpreter whose registers hold one number: an array of
    /// floats is worked by its elements.
    pub fn lower_by_elements(full: &'a TypedProgram, debug_checks: bool) -> IrProgram {
        Self::lower_all(full, debug_checks, debug_checks, false)
    }

    fn lower_all(full: &'a TypedProgram, debug_checks: bool, positions: bool, rows: bool) -> IrProgram {
        let prog = full.view();
        let mut lowerer = Self::new(prog, debug_checks, positions, false);
        lowerer.rows = rows;
        if debug_checks && let Some((stop, tell)) = full.trace_stop.zip(full.trace_tell) {
            lowerer.trace_stop = Some(TraceStop { stop, tell, file: full.functions[stop].file.clone() });
        }
        lowerer.reports = full.reports;
        let mut functions = Vec::new();
        if !debug_checks {
            lowerer.only = Some(crate::only::find(full));
        }
        for f in prog.functions {
            lowerer.here = f.id;
            let mut ir_fn = lowerer.lower_fn(f);
            ir_fn.outside = f.conv.is_foreign() || full.handed_out.contains(&f.id) || Some(f.id) == full.trace_stop_from || Some(f.id) == full.trace_tell;
            functions.push(ir_fn);
        }
        let mut stops: Vec<(FnId, bool)> = [false, true].into_iter().filter_map(|m| lowerer.stops[m as usize].map(|id| (id, m))).collect();
        stops.sort_unstable();
        for &(id, with_message) in &stops {
            assert_eq!(id, functions.len(), "a function's number is its place");
            functions.push(lowerer.stop_fn(id, with_message));
        }
        lowerer.finish_type_infos();
        if lowerer.comes_to_starts(full, &functions) {
            lowerer.put_starts(full);
        }

        IrProgram {
            unworked: prog.globals.iter().filter(|g| g.pending.is_some()).map(|g| g.id).collect(),
            stops: lowerer.stops.into_iter().flatten().chain(full.reports.map(|r| r.panicked)).collect(),
            crashed: full.reports.map(|r| r.crashed),
            panicked: full.reports.map(|r| r.panicked),
            show: full.reports.map(|r| r.show),
            dlls: full.dlls.clone(),
            load: full.load,
            load_for_objects: false,
            whole_stacks: lowerer.trace_stop.is_some(),
            strings: lowerer.strings,
            embedded: HashSet::default(),
            externs: lowerer.externs,
            globals: lowerer.globals,
            functions,
            entry_fn: full.entry_fn,
            dll_exports: full.dll_exports.clone(),
            files: full.files.clone(),
            module_files: full.module_files.clone(),
            debug_types: lowerer.debug_types.list,
            trace_stop_from: lowerer.trace_stop.as_ref().and(full.trace_stop_from),
            trace_tell: lowerer.trace_stop.as_ref().map(|t| t.tell),
            trace_stop: lowerer.trace_stop.map(|t| t.stop),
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
                own: e.own,
            })
            .collect();

        let mut lowerer = Self {
            only: None,
            here: 0,
            prog,
            reports: None,
            strings: Vec::new(),
            string_map: HashMap::default(),
            externs,
            kernel32: HashMap::default(),
            globals: Vec::new(),
            vtable_globals: HashMap::default(),
            debug_scratch: None,
            debug_checks,
            positions,
            comptime,
            rows: !comptime,
            debug_types: crate::debuginfo::DebugTypes::default(),
            type_infos: Vec::new(),
            type_info_ids: HashMap::default(),
            type_info_global: None,
            ask_starts: HashSet::default(),
            trace_stop: None,
            stops: [None; 2],
        };

        for g in prog.globals {
            let data = data_of(prog.types, g, &g.init, &mut |s| lowerer.intern_string(s));
            lowerer.globals.push(data);
        }
        lowerer
    }

    /// Give the global `g` its first value, worked out since this lowerer was made.
    pub fn give(&mut self, g: &TypedGlobal, init: &Init) {
        let types = self.prog.types;
        self.globals[g.id] = data_of(types, g, init, &mut |s| self.intern_string(s));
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
            scopes: Vec::new(),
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
                self.externs.push(IrExtern { id, dll: "kernel32.dll".to_string(), name: name.to_string(), own: None });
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

    /// The bytes the headers of the descriptions take, which come before what they point at.
    pub(crate) fn type_info_headers(&self) -> usize {
        self.prog.reflect.map_or(0, |r| self.type_infos.len() * self.prog.types.structs[r.type_info].size)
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
            let fields_at = write_fields(&mut blob, &d.fields);
            blob.slice(base + at(info, "fields"), fields_at, d.fields.len());
            let variants_at = blob.reserve(d.variants.len() * variant.size);
            for (k, v) in d.variants.iter().enumerate() {
                let rec = variants_at + k * variant.size;
                blob.text(rec + at(variant, "name"), &v.name);
                blob.int(rec + at(variant, "tag"), v.tag, 8);
                let payload_at = write_fields(&mut blob, &v.fields);
                blob.slice(rec + at(variant, "fields"), payload_at, v.fields.len());
            }
            blob.slice(base + at(info, "variants"), variants_at, d.variants.len());
            let tags: Vec<i64> = d.variants.iter().map(|v| v.tag).collect();
            if let Some((least, places)) = places_by_tag(&tags) {
                blob.int(base + at(info, "least_tag"), least, 8);
                let places_at = blob.reserve(places.len() * 2);
                for (k, &place) in places.iter().enumerate() {
                    blob.int(places_at + k * 2, i64::from(place), 2);
                }
                blob.slice(base + at(info, "places"), places_at, places.len());
            }
        }
        let g = &mut self.globals[global];
        g.size = blob.bytes.len().max(8);
        blob.bytes.resize(g.size, 0);
        g.init_bytes = blob.bytes;
        g.init_self = blob.ptrs;
    }

    /// Whether the program can come to a function that reads a description's `start`.
    fn comes_to_starts(&self, full: &TypedProgram, functions: &[IrFn]) -> bool {
        if self.ask_starts.is_empty() {
            return false;
        }
        let mut seen: HashSet<FnId> = HashSet::default();
        let mut work: Vec<FnId> = full.entry_fn.into_iter().chain(full.dll_exports.iter().map(|x| x.1)).collect();
        while let Some(f) = work.pop() {
            if f >= functions.len() || !seen.insert(f) {
                continue;
            }
            if self.ask_starts.contains(&f) {
                return true;
            }
            for ins in functions[f].blocks.iter().flat_map(|b| &b.instrs) {
                match ins {
                    Instr::Call { fn_id, .. } | Instr::FnAddr { fn_id, .. } => work.push(*fn_id),
                    Instr::GlobalAddr { global_id, .. } => work.extend(self.globals[*global_id].init_fns.iter().map(|x| x.1)),
                    _ => {}
                }
            }
        }
        false
    }

    /// Write what each record described starts as after the descriptions, and where that is into its own.
    fn put_starts(&mut self, full: &'a TypedProgram) {
        let Some(global) = self.type_info_global else { return };
        let worked = std::cell::RefCell::new(full.worked.clone());
        let mut machine = None;
        let mut run = |e: &TypedExpr| {
            let machine = machine.get_or_insert_with(|| crate::comptime::interp::Machine::new(full.view(), &|_| true, &worked, &full.kept));
            machine.default(e).expect("every function may be run")
        };
        let g = &mut self.globals[global];
        let mut blob = Blob { bytes: std::mem::take(&mut g.init_bytes), ptrs: std::mem::take(&mut g.init_self) };
        let (mut strs, mut fns) = (Vec::new(), Vec::new());
        for index in 0..self.type_infos.len() {
            let Some(id) = self.record_described(index) else { continue };
            let Some(start) = crate::starts::of(self.prog, id, &mut run) else { continue };
            let to = blob.reserve(start.bytes.len());
            blob.bytes[to..to + start.bytes.len()].copy_from_slice(&start.bytes);
            blob.ptr(self.start_word(index), to);
            strs.extend(start.strs.into_iter().map(|(at, s)| (to + at, self.intern_string(&s))));
            fns.extend(start.fns.into_iter().map(|(at, f)| (to + at, f)));
        }
        let g = &mut self.globals[global];
        (g.init_strs, g.init_fns) = (strs, fns);
        g.size = blob.bytes.len();
        (g.init_bytes, g.init_self) = (blob.bytes, blob.ptrs);
    }

    /// Whether any function lowered so far reads a description's `start`.
    pub(crate) fn asks_starts(&self) -> bool {
        !self.ask_starts.is_empty()
    }

    /// The record that description `index` is of, if it is of one.
    pub(crate) fn record_described(&self, index: usize) -> Option<crate::types::StructId> {
        if let Ty::Struct(id) = self.type_infos[index].base() { Some(*id) } else { None }
    }

    /// Where among the descriptions the `start` of the one numbered `index` is.
    pub(crate) fn start_word(&self, index: usize) -> usize {
        let info = &self.prog.types.structs[self.prog.reflect.expect("types are described").type_info];
        index * info.size + info.fields.iter().find(|f| f.name == "start").expect("std.reflect's TypeInfo has `start`").offset
    }

    pub(crate) fn intern_string(&mut self, s: &str) -> StringId {
        let raw: Vec<u8> = s.chars().map(|c| c as u8).collect();
        if let Some(&id) = self.string_map.get(&raw) {
            return id;
        }
        let id = self.strings.len();
        self.strings.push(raw.clone());
        self.string_map.insert(raw, id);
        id
    }

    /// `halves_of_a_row`, in a program whose arrays are worked by rows.
    fn passed_in_halves(&self, ty: &Ty) -> Option<(IrTy, IrTy)> {
        halves_of_a_row(ty).filter(|_| self.rows)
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
            scopes: Vec::new(),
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
            var_scopes: vec![Names::default()],
            defer_scopes: vec![Vec::new()],
            viewed: viewed(&f.body),
            loop_stack: Vec::new(),
            statement: None,
            last_pos: None,
            marked: None,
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
                if let Some((row, half)) = b.lowerer.passed_in_halves(pty) {
                    let (lo, hi, whole) = (b.new_vreg(half), b.new_vreg(half), b.new_vreg(row));
                    b.ir_fn.params.extend([(lo, half), (hi, half)]);
                    let slot = b.new_slot(16, 8);
                    b.declare_local(slot, pname, pty);
                    b.emit(Instr::Math { dst: whole, op: MathOp::Join, args: [lo, hi, lo], ty: row });
                    let addr = b.new_vreg(IrTy::I64);
                    b.emit(Instr::SlotAddr { dst: addr, slot });
                    b.emit(Instr::Store { addr, val: whole, size: row.row_size() });
                    b.var_scopes[0].insert(pname.clone(), (Home::Slot(slot), pty.clone()));
                    b.hold(pname, pty, slot, Kept::Parameter);
                    continue;
                }
                let [(lo_ty, lo_size), (hi_ty, hi_size)] = crate::given::halves(b.lowerer.prog.types, pty);
                let lo = b.new_vreg(lo_ty);
                let hi = b.new_vreg(hi_ty);
                b.ir_fn.params.push((lo, lo_ty));
                b.ir_fn.params.push((hi, hi_ty));
                let slot = b.new_slot(16, 8);
                b.declare_local(slot, pname, pty);
                let saddr = b.new_vreg(IrTy::I64);
                b.emit(Instr::SlotAddr { dst: saddr, slot });
                b.emit(Instr::Store { addr: saddr, val: lo, size: lo_size });
                let haddr = b.new_vreg(IrTy::I64);
                b.emit(Instr::AddImm { dst: haddr, src: saddr, imm: 8 });
                b.emit(Instr::Store { addr: haddr, val: hi, size: hi_size });
                b.var_scopes[0].insert(pname.clone(), (Home::Slot(slot), pty.clone()));
                b.hold(pname, pty, slot, Kept::Parameter);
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
                b.copy_value(saddr, pr, pty);
            } else {
                b.store_as(saddr, pr, pty);
            }
            b.var_scopes[0].insert(pname.clone(), (Home::Slot(slot), pty.clone()));
            b.hold(pname, pty, slot, Kept::Parameter);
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
            scopes: Vec::new(),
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
            var_scopes: vec![Names::default()],
            defer_scopes: vec![Vec::new()],
            viewed: viewed(&f.body),
            loop_stack: Vec::new(),
            statement: None,
            last_pos: None,
            marked: None,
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
                    b.store_as(saddr, pr, pty);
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
                    b.emit(Instr::MemCopy { dst: saddr, src: pr, size: sz, over: false, by_32: false });
                }
            }
            b.var_scopes[0].insert(pname.clone(), (Home::Slot(slot), pty.clone()));
            b.hold(pname, pty, slot, Kept::Parameter);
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

/// The row a 16-byte value is, and half of one: such a value crosses a call as two halves in registers
/// of floats, where the others that `passed_in_two_registers` says of cross as two whole numbers. Put
/// down as two numbers and read as a row, it would be waited for.
fn halves_of_a_row(ty: &Ty) -> Option<(IrTy, IrTy)> {
    let Ty::Array { elem, len } = ty.base() else { return None };
    let row @ IrTy::Wide { of, n } = row_type(*len, elem.base())? else { return None };
    if n as usize != *len || row.wide_bytes() != 16 {
        return None;
    }
    Some((row, IrTy::Wide { of, n: n / 2 }))
}

/// Whether a value of this type crosses a Strata call as two 8-byte arguments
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
            scopes: Vec::new(),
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
                let [(lo_ty, lo_size), (hi_ty, hi_size)] = halves_of_a_row(ty).map_or_else(|| crate::given::halves(&prog.types, ty), |(_, half)| [(half, half.row_size()); 2]);
                let p = vreg(&mut w, IrTy::I64);
                w.params.push((p, IrTy::I64));
                let lo = vreg(&mut w, lo_ty);
                instrs.push(Instr::Load { dst: lo, addr: p, size: lo_size, signed: false });
                let ha = vreg(&mut w, IrTy::I64);
                instrs.push(Instr::AddImm { dst: ha, src: p, imm: 8 });
                let hi = vreg(&mut w, hi_ty);
                instrs.push(Instr::Load { dst: hi, addr: ha, size: hi_size, signed: false });
                args.push((lo, lo_ty));
                args.push((hi, hi_ty));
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

/// The same of arithmetic whose elements a register may hold several of: up to four registers of `f32`.
const LANES_WRITTEN_OUT: usize = 32;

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

/// The row an array of `len` numbers of type `ty` is worked by, where it fills whole registers: four
/// or more, 16 bytes or a multiple of 32. Two and three stay numbers: they do not fill a
/// register, and a vector of three is read by its letters as often as whole (`crate::wide` joins what
/// is left whole of them).
pub(crate) fn row_type(len: usize, ty: &Ty) -> Option<IrTy> {
    let of = Kind::of(ty)?;
    let bytes = len * of.bytes();
    let n = match bytes {
        16 if len >= 4 => len,
        _ if bytes > 0 && bytes.is_multiple_of(32) => 32 / of.bytes(),
        _ => return None,
    };
    Some(IrTy::Wide { of, n: n as u8 })
}

/// What an array is worked by, more than one element at a time.
#[derive(Clone, Copy)]
enum Whole {
    Row(IrTy),
    /// As many `bool`s, answers of a comparison of rows.
    Answers(usize),
}

impl Whole {
    fn items(self) -> usize {
        match self {
            Whole::Row(row) => row.items(),
            Whole::Answers(n) => n,
        }
    }

    fn size(self) -> MemSize {
        match self {
            Whole::Row(row) => row.row_size(),
            Whole::Answers(n) => bools_size(n),
        }
    }
}

/// A half less its last bit, which `round` adds: with a half itself, the number just under a half would
/// go to 1.
fn just_under_a_half(single: bool) -> f64 {
    if single { f32::from_bits(0x3EFF_FFFF) as f64 } else { f64::from_bits(0x3FDF_FFFF_FFFF_FFFF) }
}

/// How `n` `bool`s side by side are read and written: in a general register, or as a row.
fn bools_size(n: usize) -> MemSize {
    match n {
        4 => MemSize::B4,
        8 => MemSize::B8,
        _ => MemSize::Row { of: Kind::U8, n: n as u8 },
    }
}

/// A row of that many `bool`s, where they are more than a general register holds.
fn row_of_bools(n: usize) -> Option<IrTy> {
    (n > 8).then_some(IrTy::Wide { of: Kind::U8, n: n as u8 })
}

/// The whole numbers that are made floats side by side (`MathOp::Spread`): of a size that four bytes
/// hold with their sign.
fn spread_from(ty: &Ty) -> Option<(MemSize, bool)> {
    Some(match ty {
        Ty::U8 => (MemSize::B1, false),
        Ty::I8 => (MemSize::B1, true),
        Ty::U16 => (MemSize::B2, false),
        Ty::I16 => (MemSize::B2, true),
        Ty::I32 => (MemSize::B4, true),
        _ => return None,
    })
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

/// Whether two places of one type are the same or lie wholly apart, for certain: parts of one thing,
/// parts of two variables, or a part of a variable and what a pointer leads to, where nothing points
/// into the variable (`viewed`). A whole variable has no value of its own type lying across its edge.
/// Two pointers or rows may lead anywhere, an array's `*[5]f64` may begin inside another, and what the
/// members of a `union` hold may lie partly over each other.
fn same_or_apart(a: &TypedExpr, b: &TypedExpr, viewed: &HashSet<String>, types: &TypeTable) -> bool {
    fn whole(e: &TypedExpr) -> bool {
        matches!(e.kind, TypedExprKind::Local(_) | TypedExprKind::Global(_))
    }
    /// What `e` is a part of, from the nearest out, as far as the pointer or the row it is reached by.
    fn around(e: &TypedExpr) -> Vec<&TypedExpr> {
        let (mut out, mut e) = (Vec::new(), e);
        while let TypedExprKind::Field { base, .. } | TypedExprKind::Index { base, .. } | TypedExprKind::Deref(base) = &e.kind {
            out.push(&**base);
            e = base;
        }
        out
    }
    if whole(a) || whole(b) {
        return true;
    }
    let in_union = |e: &TypedExpr| {
        around(e).iter().any(|x| {
            let of = if let Ty::Ptr(to) = x.ty.base() { to.base() } else { x.ty.base() };
            matches!(of, Ty::Struct(id) if types.structs[*id].overlay)
        })
    };
    match (assign_root(a), assign_root(b)) {
        (AssignRoot::Local(x), AssignRoot::Local(y)) if x != y => true,
        (AssignRoot::Global(x), AssignRoot::Global(y)) if x != y => true,
        (AssignRoot::Local(_), AssignRoot::Local(_)) | (AssignRoot::Global(_), AssignRoot::Global(_)) | (AssignRoot::Pointer, AssignRoot::Pointer) if in_union(a) && in_union(b) => same_place(a, b),
        (AssignRoot::Pointer, AssignRoot::Pointer) => around(a).iter().any(|x| around(b).iter().any(|y| same_place(x, y))),
        (AssignRoot::Pointer, AssignRoot::Local(name)) | (AssignRoot::Local(name), AssignRoot::Pointer) => !viewed.contains(name),
        (AssignRoot::Pointer, AssignRoot::Global(_)) | (AssignRoot::Global(_), AssignRoot::Pointer) => false,
        _ => true,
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

/// What is done as a scope ends.
#[derive(Clone)]
enum AtEnd {
    /// A deferred statement, and how many scopes there were where it stands: it is lowered at each
    /// way out, and names there what it named here, whatever has the same name since. It is where it
    /// stands, whichever way out runs it.
    Run(Box<TypedStmt>, usize, Option<Place>),
    /// A `let` or a parameter compared with the copy kept of it.
    Held(Held),
    /// A local gone, where that is said ([`Instr::Ended`]).
    Ended(SlotId),
}

/// What is not to change once it has its value.
#[derive(Clone, Copy)]
enum Kept {
    Let,
    Parameter,
    /// A loop's copy of an item.
    Item,
    /// What a loop counts by.
    Count,
    /// What a loop's iterator gave.
    Given,
    /// What an arm's pattern binds.
    Bound,
    /// The failure a `catch` is given.
    Failure,
}

#[derive(Clone)]
struct Held {
    /// It, as a message names it.
    what: String,
    /// What to write where it is to change.
    instead: String,
    slot: SlotId,
    copy: SlotId,
    size: usize,
}

/// The names `body` takes the address, a slice or a row of, whole or in part, which something may
/// then be written through.
fn viewed(body: &TypedBlock) -> HashSet<String> {
    let mut names = HashSet::default();
    crate::escape::walk_block(body, &mut |e| {
        let of = match &e.kind {
            TypedExprKind::AddrOf(of) => of,
            TypedExprKind::SliceExpr { base, .. } | TypedExprKind::SlicePtr(base) if matches!(base.ty.base(), Ty::Array { .. }) => base,
            _ => return,
        };
        if let Some(name) = pattern::part_of(of) {
            names.insert(name.to_string());
        }
    });
    names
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
        K::Int(_) | K::Float(_) | K::Bool(_) | K::Str(_) | K::TypeInfo(_) | K::Char(_) | K::Null | K::Left | K::FnRef(_) | K::ExternRef(_) => {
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
                    let mut compared = false;
                    arm.pattern.exprs(&mut |e| compared |= reads_storage(e, root));
                    compared
                        || arm.guard.as_ref().is_some_and(|g| reads_storage(g, root))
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

    /// Whether each name the program gives a value has all of it in memory, for a debugger to show.
    fn shows_locals(&self) -> bool {
        self.lowerer.positions && self.lowerer.debug_checks && !self.lowerer.comptime
    }

    /// Record that `slot` holds local or parameter `name` of type `ty`, for a debugger: any name a value is
    /// bound to, but for `_` and those the compiler makes up, which no program can write.
    fn declare_local(&mut self, slot: SlotId, name: &str, ty: &Ty) {
        if self.shows_locals() && name != "_" && !name.contains('#') {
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

    /// Add `instr` to the block being made, and before it the mark of where it is written, if it is the
    /// first of its block or what is before it is written elsewhere. Every block of code says where it is:
    /// nothing the optimizer does to the ways between blocks can then change it (BUG 667).
    fn emit(&mut self, instr: Instr) {
        if let Some(at) = self.last_pos
            && !instr.is_mark()
            && self.marked != Some((self.cur_bb, at))
        {
            self.mark(at);
        }
        self.ir_fn.blocks[self.cur_bb].instrs.push(instr);
    }

    fn mark(&mut self, at: Place) {
        let (file, line, col) = at;
        self.marked = Some((self.cur_bb, at));
        let scope = if self.shows_locals() { self.scope_here() } else { 0 };
        self.ir_fn.blocks[self.cur_bb].instrs.push(Instr::Pos { file, line, col, called_from: None, scope });
    }

    /// The scope of the names that can be read now, for a debugger.
    fn scope_here(&mut self) -> u32 {
        let mut here = 0;
        for names in &mut self.var_scopes {
            let (up, count, at) = names.told;
            let (from, mut last) = if up == here && count > 0 { (count, at) } else { (0, here) };
            for &slot in &names.slots[from..] {
                if self.ir_fn.slots[slot].local.is_some() {
                    last = self.ir_fn.scope_in(last, Some(slot));
                }
            }
            names.told = (here, names.slots.len(), last);
            here = last;
        }
        here
    }

    /// Lower something with a place of its own, and then go on where this was.
    fn aside<T>(&mut self, lower: impl FnOnce(&mut Self) -> T) -> T {
        let was = (self.statement, self.last_pos);
        let out = lower(self);
        (self.statement, self.last_pos) = was;
        out
    }

    /// Lower `e` where it is written, when that is on another line of the statement. What stands before the
    /// statement is no part of it: a field's default, which is written where its type is.
    fn on_its_line<T>(&mut self, e: &TypedExpr, lower: impl FnOnce(&mut Self) -> T) -> T {
        let (Some(from), Some(was)) = (self.statement, self.last_pos) else { return lower(self) };
        let at = e.at.place();
        if at.0 != from.0 || at.1 < from.1 || at.1 == was.1 {
            return lower(self);
        }
        self.last_pos = Some(at);
        let out = lower(self);
        self.last_pos = Some(was);
        out
    }

    fn set_term(&mut self, term: Terminator) {
        if matches!(self.ir_fn.blocks[self.cur_bb].term, Terminator::None) {
            self.ir_fn.blocks[self.cur_bb].term = term;
        }
    }

    fn is_terminated(&self) -> bool {
        !matches!(self.ir_fn.blocks[self.cur_bb].term, Terminator::None)
    }

    fn lookup_local(&self, name: &str) -> (Home, Ty) {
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
            self.lower_at_end(&st);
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
                self.lower_at_end(d);
            }
        }
    }

    fn lower_at_end(&mut self, what: &AtEnd) {
        match what {
            AtEnd::Run(st, scopes, at) => {
                let since = self.var_scopes.split_off(*scopes);
                self.aside(|b| {
                    (b.statement, b.last_pos) = (*at, *at);
                    b.lower_in_scope(|b| b.lower_stmt(st));
                });
                self.var_scopes.extend(since);
            }
            AtEnd::Held(held) => self.check_held(held),
            AtEnd::Ended(slot) => self.emit(Instr::Ended { slot: *slot }),
        }
    }

    /// Lower what `inside` does in a scope of its own, and then what was deferred in it.
    fn lower_in_scope(&mut self, inside: impl FnOnce(&mut Self)) {
        let scopes = self.var_scopes.len();
        self.var_scopes.push(Names::default());
        self.defer_scopes.push(Vec::new());
        inside(self);
        self.emit_scope_end_defers(self.defer_scopes.len() - 1);
        self.defer_scopes.pop();
        self.var_scopes.truncate(scopes);
    }

    /// Keep `st` for the ways out of the innermost scope.
    fn defer(&mut self, st: &TypedStmt, error_only: bool) {
        let scopes = self.var_scopes.len();
        self.defer_scopes.last_mut().unwrap().push((AtEnd::Run(Box::new(st.clone()), scopes, self.statement), error_only));
        self.var_scopes.push(Names::default());
    }

    /// In a build with checks, for a `let`, a parameter or a loop's item just given its value: keep a copy of it
    /// if anything in the function takes its address, a slice or a row of it, to be compared when
    /// its scope ends.
    fn hold(&mut self, name: &str, ty: &Ty, slot: SlotId, kept: Kept) {
        if !self.lowerer.debug_checks || !self.viewed.contains(name) {
            return;
        }
        let size = self.lowerer.prog.types.size_of(ty);
        if size == 0 {
            return;
        }
        let copy = self.new_slot(size, self.lowerer.prog.types.align_of(ty));
        self.name_slot(copy, format!("the copy of `{name}` it is compared with"));
        let (from, to) = (self.slot_addr(slot), self.slot_addr(copy));
        self.copy_value(to, from, ty);
        let copied = "copy it into a `var`".to_string();
        let (what, instead) = match kept {
            Kept::Let => (format!("`let {name}` ({})", self.here()), "declare it with `var`".to_string()),
            Kept::Parameter => (format!("the parameter `{name}`"), copied),
            Kept::Item => (format!("`{name}`, a loop's copy of an item ({}),", self.here()), format!("loop over `&{name}`")),
            Kept::Count => (format!("`{name}`, which a loop counts by ({}),", self.here()), copied),
            Kept::Bound => (format!("`{name}`, which a pattern binds ({}),", self.here()), format!("write `&{name}` in the pattern for the part itself, or copy it into a `var`,")),
            Kept::Failure => (format!("`{name}`, the failure a `catch` was given ({}),", self.here()), copied),
            Kept::Given => (format!("`{name}`, which a loop was given ({}),", self.here()), copied),
        };
        self.defer_scopes.last_mut().unwrap().push((AtEnd::Held(Held { what, instead, slot, copy, size }), false));
    }

    /// Say where the local in `slot` ends, being declared in the innermost scope just now.
    fn mark_end(&mut self, slot: SlotId) {
        if self.marks_ends() {
            self.defer_scopes.last_mut().unwrap().push((AtEnd::Ended(slot), false));
        }
    }

    /// Whether it is said where locals end ([`Instr::Ended`]).
    fn marks_ends(&self) -> bool {
        !self.lowerer.rows && !self.lowerer.comptime
    }

    fn slot_addr(&mut self, slot: SlotId) -> VReg {
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::SlotAddr { dst, slot });
        dst
    }

    /// Nonzero if the `size` bytes at `now` are not those at `was`.
    fn bytes_differ(&mut self, now: VReg, was: VReg, size: usize) -> VReg {
        // The most words compared one after another, in place of a loop.
        const IN_LINE: usize = 8;
        let words = size / 8;
        let differ = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: differ, val: 0 });
        if words > IN_LINE {
            let at = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt { dst: at, val: 0 });
            let (body, after) = (self.new_block(), self.new_block());
            self.set_term(Terminator::Jump(body));
            self.cur_bb = body;
            let (a, b) = (self.sum(now, at), self.sum(was, at));
            self.add_difference(differ, a, b, 0, MemSize::B8);
            self.emit(Instr::AddImm { dst: at, src: at, imm: 8 });
            let end = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt { dst: end, val: words as i64 * 8 });
            let more = self.new_vreg(IrTy::I64);
            self.emit(Instr::BinOp { dst: more, op: BinaryOp::Lt, lhs: at, rhs: end, ty: IrTy::I64, signed: true });
            self.set_term(Terminator::Branch { cond: more, then_bb: body, else_bb: after });
            self.cur_bb = after;
        } else {
            for word in 0..words {
                self.add_difference(differ, now, was, word * 8, MemSize::B8);
            }
        }
        let mut done = words * 8;
        for (bytes, width) in [(4, MemSize::B4), (2, MemSize::B2), (1, MemSize::B1)] {
            if size - done >= bytes {
                self.add_difference(differ, now, was, done, width);
                done += bytes;
            }
        }
        self.number(BinaryOp::Ne, differ, 0, false)
    }

    /// Stop if what `held` names is no longer what it was when it was made.
    fn check_held(&mut self, held: &Held) {
        if self.marks_ends() {
            self.emit(Instr::Filled { slot: held.slot });
            self.emit(Instr::Filled { slot: held.copy });
        }
        let (now, was) = (self.slot_addr(held.slot), self.slot_addr(held.copy));
        let changed = self.bytes_differ(now, was, held.size);
        let msg = format!(
            "{} changed before its scope ended, in {}: something wrote to it through its address, a row or a slice of it; {} if it is to change\n",
            held.what, self.named(), held.instead
        );
        self.trap_if(changed, &msg);
    }

    fn sum(&mut self, lhs: VReg, rhs: VReg) -> VReg {
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst, op: BinaryOp::Add, lhs, rhs, ty: IrTy::I64, signed: false });
        dst
    }

    /// Set in `differ` the bits in which what is `at` bytes past `a` and past `b` differ.
    fn add_difference(&mut self, differ: VReg, a: VReg, b: VReg, at: usize, size: MemSize) {
        let mut read = |from: VReg| {
            let (addr, dst) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
            self.emit(Instr::AddImm { dst: addr, src: from, imm: at as i64 });
            self.emit(Instr::Load { dst, addr, size, signed: false });
            dst
        };
        let (lhs, rhs) = (read(a), read(b));
        let bits = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: bits, op: BinaryOp::BitXor, lhs, rhs, ty: IrTy::I64, signed: false });
        self.emit(Instr::BinOp { dst: differ, op: BinaryOp::BitOr, lhs: differ, rhs: bits, ty: IrTy::I64, signed: false });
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
            self.mark(sp.place());
            self.statement = Some(sp.place());
            self.last_pos = self.statement;
        }
    }

    fn lower_block(&mut self, block: &TypedBlock) {
        self.aside(|b| {
            b.lower_in_scope(|b| {
                for (i, st) in block.stmts.iter().enumerate() {
                    if b.is_terminated() {
                        break;
                    }
                    b.mark_statement(block, i);
                    b.lower_stmt(st);
                }
            });
        });
    }

    /// Lower a block expression: its statements in a scope of their own, then its value
    /// through `value`, then its `defer`s, which run after the value is worked out. Once a
    /// statement leaves (`return`, `break`), the rest is lowered into blocks nothing reaches,
    /// so that every variable the value names is still declared.
    fn lower_expr_block<T>(&mut self, body: &TypedBlock, value: impl FnOnce(&mut Self) -> T) -> T {
        let scopes = self.var_scopes.len();
        self.var_scopes.push(Names::default());
        self.defer_scopes.push(Vec::new());
        let depth = self.defer_scopes.len() - 1;
        self.aside(|b| {
            for (i, st) in body.stmts.iter().enumerate() {
                if b.is_terminated() {
                    b.cur_bb = b.new_block();
                }
                b.mark_statement(body, i);
                b.lower_stmt(st);
            }
        });
        if self.is_terminated() {
            self.cur_bb = self.new_block();
        }
        let out = value(self);
        self.emit_scope_end_defers(depth);
        self.defer_scopes.pop();
        self.var_scopes.truncate(scopes);
        out
    }

    fn lower_stmt(&mut self, stmt: &TypedStmt) {
        match stmt {
            TypedStmt::Let { name, ty, init, fixed } => {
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
                    self.store_as(addr, v, ty);
                }
                self.var_scopes
                    .last_mut()
                    .unwrap()
                    .insert(name.clone(), (Home::Slot(slot), ty.clone()));
                self.mark_end(slot);
                if *fixed {
                    // What a loop over an iterator is given, as `check_iterator_loop` writes it out.
                    let from = if let TypedExprKind::OptValue(held) = &init.kind { held } else { init };
                    let given = matches!(&from.kind, TypedExprKind::Local(from) if from.starts_with("next#"));
                    self.hold(name, ty, slot, if given { Kept::Given } else { Kept::Let });
                }
            }
            TypedStmt::LetPattern { pattern, init, fixed } => self.lower_let_pattern(pattern, init, *fixed),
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
                    let apart = !elements_stay_put(value, target, self.lowerer.prog.functions);
                    self.each_element(*len, elem, addr, apart, &x);
                } else if let Ty::Array { elem, len } = &value.ty
                    && element_by_element(value, self.lowerer.prog.functions)
                {
                    let x = self.operands(value, false);
                    let apart = !elements_stay_put(value, target, self.lowerer.prog.functions);
                    self.each_element(*len, elem, addr, apart, &x);
                } else if target.ty.is_aggregate() {
                    // `lower_expr_into` writes the value piece by piece, so it needs a
                    // destination the value cannot read. A `let`/`var` slot is always one;
                    // an assignment target is one only when the check below says so.
                    if is_storage(value) && !same_or_apart(target, value, &self.viewed, self.lowerer.prog.types) {
                        let from = self.lower_lvalue(value);
                        let types = self.lowerer.prog.types;
                        self.emit(Instr::MemCopy { dst: addr, src: from, size: types.size_of(&target.ty), over: true, by_32: types.worked_by_32(&target.ty) });
                    } else if matches!(&value.kind, TypedExprKind::Call { fn_id, args } if self.turned(*fn_id, args, addr) || self.block_step(*fn_id, args, addr)) {
                        // All of it was read before any was written.
                    } else if value_builds_safely_in(value, target, self.lowerer.prog.functions) {
                        self.lower_expr_into(value, addr);
                    } else {
                        let sz = self.lowerer.prog.types.size_of(&target.ty);
                        let align = self.lowerer.prog.types.align_of(&target.ty);
                        let tmp = self.new_slot(sz, align);
                        let taddr = self.new_vreg(IrTy::I64);
                        self.emit(Instr::SlotAddr { dst: taddr, slot: tmp });
                        self.lower_expr_into(value, taddr);
                        self.copy_value(addr, taddr, &target.ty);
                    }
                } else {
                    // `x += e` adds to the `x` from before `e` (SPEC.md, "The order an expression is
                    // worked out in"). Where `e` only reads nothing can tell, and `x` is read last, next
                    // to the sum.
                    let read = |b: &mut Self| {
                        let dst = b.new_vreg(IrLowerer::ir_ty_of(&target.ty));
                        b.load_as(dst, addr, &target.ty);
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
                    self.store_as(addr, final_val, &target.ty);
                }
            }
            TypedStmt::Expr(e) => self.lower_for_effect(e),
            TypedStmt::If {
                cond,
                then_block,
                else_block,
            } => {
                if let TypedExprKind::Intrinsic { op: crate::builtins::Intrinsic::Checked, .. } = cond.kind {
                    if self.lowerer.debug_checks {
                        self.lower_block(then_block);
                    }
                    return;
                }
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
                self.defer(inner, false);
            }
            TypedStmt::ErrDefer(inner) => {
                self.defer(inner, true);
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
                self.emit_told_stop(fail_msg, None);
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
            TypedLoopKind::Range { var, start, end, through } => {
                let s_val = self.lower_scalar(start);
                let mut e_val = self.lower_scalar(end);
                // Through `b` is up to `b + 1`: the one shape of a counted loop that the optimizer knows.
                if *through {
                    if self.lowerer.debug_checks || self.lowerer.comptime {
                        let (most, is_most) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
                        self.emit(Instr::ConstInt { dst: most, val: i64::MAX });
                        self.emit(Instr::BinOp { dst: is_most, op: BinaryOp::Eq, lhs: e_val, rhs: most, ty: IrTy::I64, signed: true });
                        let msg = format!("a loop cannot count through the largest i64, in {} ({})\n", self.named(), self.here());
                        self.trap_if(is_most, &msg);
                    }
                    let past = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: past, src: e_val, imm: 1 });
                    e_val = past;
                }
                let i_slot = self.new_slot(8, 8);
                self.name_slot(i_slot, format!("`{var}`"));
                self.declare_local(i_slot, var, &Ty::I64);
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
                self.var_scopes.push(Names::default());
                self.var_scopes
                    .last_mut()
                    .unwrap()
                    .insert(var.clone(), (Home::Slot(i_slot), Ty::I64));
                self.loop_stack.push((lbl_owned, step_bb, exit_bb, defer_depth));
                self.lower_in_scope(|b| {
                    b.hold(var, &Ty::I64, i_slot, Kept::Count);
                    b.lower_block(body);
                });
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
                if self.marks_ends() {
                    self.emit(Instr::Ended { slot: i_slot });
                }
            }
            TypedLoopKind::Each {
                index_var,
                var,
                view,
                elem_ty,
                iterable,
            } => {
                // Evaluate iterable into (ptr_slot, len_slot)
                let ptr_slot = self.new_slot(8, 8);
                let len_slot = self.new_slot(8, 8);
                let idx_slot = self.new_slot(8, 8);
                if let Some(at) = index_var {
                    self.name_slot(idx_slot, format!("`{at}`"));
                    self.declare_local(idx_slot, at, &Ty::I64);
                }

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
                let var_slot = if *view { self.new_slot(8, 8) } else { self.new_slot(elem_sz, elem_align) };
                let var_ty = if *view { Ty::Ptr(Box::new(elem_ty.clone())) } else { elem_ty.clone() };
                self.declare_local(var_slot, var, &var_ty);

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
                if *view {
                    self.emit(Instr::Store { addr: dst_addr, val: elem_addr, size: MemSize::B8 });
                } else if elem_ty.is_aggregate() {
                    // The loop's variable is a copy of the element, but only the parts of it
                    // the body reads need copying: one field read of a 128-byte record is 8
                    // bytes a turn, not 128 (BUG 334).
                    match if self.shows_locals() { None } else { self.parts_read(body, var, elem_sz) } {
                        Some(parts) => {
                            for (off, len) in parts {
                                let (to, from) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
                                self.emit(Instr::AddImm { dst: to, src: dst_addr, imm: off as i64 });
                                self.emit(Instr::AddImm { dst: from, src: elem_addr, imm: off as i64 });
                                self.emit(Instr::MemCopy { dst: to, src: from, size: len, over: false, by_32: self.lowerer.prog.types.worked_by_32(elem_ty) });
                            }
                        }
                        None => self.copy_value(dst_addr, elem_addr, elem_ty),
                    }
                } else {
                    let ev = self.new_vreg(IrLowerer::ir_ty_of(elem_ty));
                    self.load_as(ev, elem_addr, elem_ty);
                    self.store_as(dst_addr, ev, elem_ty);
                }

                self.var_scopes.push(Names::default());
                if let Some(iv) = index_var
                    && iv != "_" {
                        self.var_scopes
                            .last_mut()
                            .unwrap()
                            .insert(iv.clone(), (Home::Slot(idx_slot), Ty::I64));
                    }
                if var != "_" {
                    self.var_scopes
                        .last_mut()
                        .unwrap()
                        .insert(var.clone(), (Home::Slot(var_slot), var_ty));
                }
                self.loop_stack.push((lbl_owned, step_bb, exit_bb, defer_depth));
                self.lower_in_scope(|b| {
                    b.mark_end(var_slot);
                    if let Some(iv) = index_var {
                        b.hold(iv, &Ty::I64, idx_slot, Kept::Count);
                    }
                    if var != "_" && !*view {
                        b.hold(var, elem_ty, var_slot, Kept::Item);
                    }
                    b.lower_block(body);
                });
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
                if self.marks_ends() {
                    self.emit(Instr::Ended { slot: idx_slot });
                }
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

    /// The function being lowered as its source names it, for what a check says when it stops a program.
    fn named(&self) -> String {
        crate::diag::readable(&self.ir_fn.name)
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
            match self.lowerer.reports {
                Some(reports) => self.emit_panicked(reports.panicked, text, msg),
                None => self.emit_stop_call(text, msg),
            }
            self.set_term(Terminator::Ret(None));
            return;
        }
        self.emit_told_stop(text, msg);
        self.set_term(Terminator::Ret(None));
    }

    /// Say `text`, and the string at `msg` after it, and stop, in a `--debug` build: through `std.trace`,
    /// called from here, so that the stack it writes begins where it stopped. A library and an object file
    /// have no `std.trace`, and its own code does not call itself.
    fn emit_told_stop(&mut self, text: &str, msg: Option<(VReg, VReg)>) {
        let tell = match &self.lowerer.trace_stop {
            Some(trace) if trace.file != self.source_path => trace.tell,
            _ => return self.emit_stop_call(text, msg),
        };
        let mut parts = vec![self.text_part(text)];
        if let Some(msg) = msg {
            parts.extend([msg, self.text_part("\n")]);
        }
        for (ptr, len) in parts {
            self.emit(Instr::Call { dst: None, fn_id: tell, args: vec![(ptr, IrTy::I64), (len, IrTy::I64)], ret_ty: None });
        }
        let one = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: one, val: 1 });
        self.emit_exit(one);
    }

    /// Where the text `t` is, and how long.
    fn text_part(&mut self, t: &str) -> (VReg, VReg) {
        let sid = self.lowerer.intern_text(t);
        let ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::StringAddr { dst: ptr, str_id: sid });
        let len = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: len, val: t.len() as i64 });
        (ptr, len)
    }

    /// Call `std.trace`'s `panicked`, which says `text`, the string at `msg` after it, and the calls
    /// that led here. Its last argument is `layout::go_to_stops`'s to give.
    fn emit_panicked(&mut self, panicked: FnId, text: &str, msg: Option<(VReg, VReg)>) {
        let sid = self.lowerer.intern_text(text);
        let ptr = self.new_vreg(IrTy::I64);
        self.emit(Instr::StringAddr { dst: ptr, str_id: sid });
        let none = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: none, val: 0 });
        let (message, len) = msg.unwrap_or((none, none));
        let args = [ptr, message, len, none].map(|v| (v, IrTy::I64)).to_vec();
        self.emit(Instr::Call { dst: None, fn_id: panicked, args, ret_ty: None });
    }

    /// Call the function that stops the program saying `text`, and the string at `msg` after it.
    fn emit_stop_call(&mut self, text: &str, msg: Option<(VReg, VReg)>) {
        let fn_id = self.lowerer.stop_id(msg.is_some());
        let args = [self.text_part(text)].into_iter().chain(msg).flat_map(|(p, n)| [(p, IrTy::I64), (n, IrTy::I64)]).collect();
        self.emit(Instr::Call { dst: None, fn_id, args, ret_ty: None });
    }

    /// End the process with the exit code in `code`: in a `--debug` program through
    /// `std.trace.stop`, which writes the stack first, and otherwise (and in `std.trace` itself)
    /// with `ExitProcess`.
    fn emit_exit(&mut self, code: VReg) {
        match &self.lowerer.trace_stop {
            Some(trace) if trace.file != self.source_path => {
                let stop = trace.stop;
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
            self.named(),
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
        use crate::quick::HashSet;
        let types = &self.lowerer.prog.types;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut inner: HashSet<*const TypedExpr> = HashSet::default();
        let mut whole = false;
        crate::escape::walk_block(body, &mut |e| match &e.kind {
            TypedExprKind::Local(n) if n == name && !inner.contains(&(e as *const TypedExpr)) => whole = true,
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
            self.named(),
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
                        self.named(),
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
            self.named(),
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
            self.named(),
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

    /// In a `--debug` build, stop the program if `-src` does not fit in `ty`: the lowest value of a signed
    /// type has no positive counterpart, and no number but 0 of an unsigned one has a negative.
    fn emit_negation_check(&mut self, src: VReg, ty: &Ty) {
        if !ty.is_int() {
            return;
        }
        let (op, bound) = if ty.is_signed() { (BinaryOp::Eq, Self::lowest_signed(IrLowerer::mem_size_of(ty))) } else { (BinaryOp::Ne, 0) };
        let edge = self.new_vreg(IrTy::I64);
        self.emit(Instr::ConstInt { dst: edge, val: bound });
        let overflowed = self.new_vreg(IrTy::I64);
        self.emit(Instr::BinOp { dst: overflowed, op, lhs: src, rhs: edge, ty: IrTy::I64, signed: true });
        let file = self.source_path.rsplit(['/', '\\']).next().unwrap_or("");
        // The line of the statement the `-` is in.
        let at = match (file.is_empty(), self.last_pos) {
            (false, Some((_, line, _))) => format!("{file}:{line}"),
            (true, Some((_, line, _))) => format!("line {line}"),
            (_, None) => file.to_string(),
        };
        let msg = format!(
            "integer overflow in {} ({at}: unary `-` on {}); write `0 -% x` if it is meant to wrap\n",
            self.named(),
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
            self.named(), what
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
        self.on_its_line(expr, |b| b.lower_lvalue_here(expr))
    }

    fn lower_lvalue_here(&mut self, expr: &TypedExpr) -> VReg {
        match &expr.kind {
            TypedExprKind::Local(name) => {
                match self.lookup_local(name).0 {
                    Home::Slot(slot) => self.slot_addr(slot),
                    Home::At(addr) => addr,
                }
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
                if let Some(r) = self.lowerer.prog.reflect
                    && let Some(id) = match base.ty.base() {
                        Ty::Struct(id) => Some(*id),
                        Ty::Ptr(t) => if let Ty::Struct(id) = **t { Some(id) } else { None },
                        _ => None,
                    }
                    && id == r.type_info
                    && self.lowerer.prog.types.structs[id].fields.iter().any(|f| f.name == "start" && f.offset == *offset)
                {
                    let here = self.lowerer.here;
                    self.lowerer.ask_starts.insert(here);
                }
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
            // An array's element at a constant place is at a constant offset from it, as a record's
            // field is: the optimizer splits such an array into its elements as it does a record
            // (`sroa_fn`). A constant out of range is refused when compiling.
            TypedExprKind::Index { base, index }
                if matches!(base.ty, Ty::Array { .. }) && matches!(index.kind, TypedExprKind::Int(_)) =>
            {
                let TypedExprKind::Int(k) = index.kind else { unreachable!() };
                let p = self.lower_lvalue(base);
                let esz = self.lowerer.prog.types.size_of(&expr.ty) as i64;
                let res = self.new_vreg(IrTy::I64);
                self.emit(Instr::AddImm { dst: res, src: p, imm: k * esz });
                res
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
                        "bounds check failed in {} ({}: index out of {} bounds)\n",
                        self.named(), self.here(), kind_lbl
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
                    self.store_as(addr, v, &expr.ty);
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
            let slot = self.new_slot(sz, self.lowerer.prog.types.align_of(&e.ty).max(8));
            let addr = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: addr, slot });
            self.lower_expr_into(e, addr);
        } else {
            let _ = self.lower_scalar(e);
        }
    }

    fn lower_void_expr(&mut self, expr: &TypedExpr) {
        self.on_its_line(expr, |b| b.lower_void_expr_here(expr))
    }

    fn lower_void_expr_here(&mut self, expr: &TypedExpr) {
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
            TypedExprKind::Intrinsic { op: op @ crate::builtins::Intrinsic::Same, args } => {
                let args = args.iter().map(|a| self.lower_scalar(a)).collect();
                self.emit(Instr::Intrinsic { op: *op, dst: None, args });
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
        if let Some(fn_id) = self.lowerer.only.as_ref().and_then(|o| o.at(self.lowerer.here, receiver)).filter(|_| !is_ptr_recv).map(|w| w[method_idx]) {
            let dst = self.new_vreg(IrTy::I64);
            self.emit(Instr::FnAddr { dst, fn_id });
            return (data_ptr, dst);
        }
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
                    if let Some((row, half)) = self.lowerer.passed_in_halves(&a.ty) {
                        let whole = self.new_vreg(row);
                        self.emit(Instr::Load { dst: whole, addr, size: row.row_size(), signed: false });
                        for k in 0..2 {
                            let v = self.new_vreg(half);
                            self.emit(Instr::Math { dst: v, op: MathOp::Half(k), args: [whole; 3], ty: row });
                            out.push((v, half));
                        }
                        continue;
                    }
                    let [(lo_ty, lo_size), (hi_ty, hi_size)] = crate::given::halves(self.lowerer.prog.types, &a.ty);
                    let lo = self.new_vreg(lo_ty);
                    self.emit(Instr::Load { dst: lo, addr, size: lo_size, signed: false });
                    let haddr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: haddr, src: addr, imm: 8 });
                    let hi = self.new_vreg(hi_ty);
                    self.emit(Instr::Load { dst: hi, addr: haddr, size: hi_size, signed: false });
                    out.push((lo, lo_ty));
                    out.push((hi, hi_ty));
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
        self.on_its_line(expr, |b| b.lower_expr_into_here(expr, dst_addr))
    }

    fn lower_expr_into_here(&mut self, expr: &TypedExpr, dst_addr: VReg) {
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
                self.copy_value(dst_addr, src, &expr.ty);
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
                self.copy_value(dst_addr, src, &expr.ty);
                // An interface value whose methods are known goes on with them known.
                if let Ty::Interface(iface) = expr.ty
                    && let Some(ways) = self.lowerer.only.as_ref().and_then(|o| o.at(self.lowerer.here, expr)).map(<[FnId]>::to_vec)
                {
                    let global_id = self.lowerer.intern_vtable(iface, &ways);
                    let val = self.new_vreg(IrTy::I64);
                    self.emit(Instr::GlobalAddr { dst: val, global_id });
                    let addr = self.new_vreg(IrTy::I64);
                    self.emit(Instr::AddImm { dst: addr, src: dst_addr, imm: 8 });
                    self.emit(Instr::Store { addr, val, size: MemSize::B8 });
                }
            }
            TypedExprKind::StructLit { fields, .. } => {
                // Cleared first, unless every byte of it is written below.
                let types = self.lowerer.prog.types;
                // With room in it that is to stay as it is, each field for itself, zeros too.
                let each = fields.iter().any(|(_, f)| self.unfilled(f));
                let written: usize = fields.iter().filter(|(_, f)| !is_zero_value(f)).map(|(_, f)| types.size_of(&f.ty)).sum();
                if !each && (written != sz || !types.is_filled(&expr.ty)) {
                    self.emit(Instr::MemZero {
                        dst: dst_addr,
                        size: sz,
                    });
                }
                for (off, fexpr) in fields {
                    // The block is zero already: a field whose value is a constant zero (a
                    // default `0`, `false`, `null`, or a record or array of them) needs no store.
                    if !each && is_zero_value(fexpr) {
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
                        self.store_as(faddr, v, &fexpr.ty);
                    }
                }
            }
            TypedExprKind::ArrayLit(elems) if let Some(row) = self.row_of(elems.len(), &elems[0].ty) => {
                let items: Vec<VReg> = elems.iter().map(|e| self.lower_scalar(e)).collect();
                for (k, items) in items.chunks(row.items()).enumerate() {
                    let val = self.joined(items, row);
                    self.store_row(dst_addr, k, val, row);
                }
            }
            TypedExprKind::ArrayLit(elems) => {
                let esz = self.lowerer.prog.types.size_of(&elems[0].ty);
                let mut lanes = Vec::with_capacity(elems.len());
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
                        self.store_as(eaddr, v, &e.ty);
                        lanes.push(v);
                    }
                }
                // Elements that may belong together: those of a name of several letters do
                // (`crate::wide`).
                if lanes.len() > 1 && lanes.len() <= WRITTEN_OUT && elems[0].ty.is_float() {
                    self.emit(Instr::Lanes { vals: lanes });
                }
            }
            // Arithmetic on arrays of numbers, and one cast to another kind: element by element, with no
            // array in between.
            TypedExprKind::Binary { .. } | TypedExprKind::Unary { .. } | TypedExprKind::Cast { .. } | TypedExprKind::Call { .. }
                if element_by_element(expr, self.lowerer.prog.functions) =>
            {
                let Ty::Array { elem, len } = &expr.ty else { unreachable!("asked above") };
                let x = self.operands(expr, false);
                self.each_element(*len, elem, dst_addr, false, &x);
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
                } else if self.row_of(*len, &val.ty).is_some() {
                    let v = self.lower_scalar(val);
                    self.each_element(*len, &val.ty, dst_addr, false, &Operand::Number(v));
                } else if (2..=WRITTEN_OUT).contains(len) && val.ty.is_float() {
                    // A few floats are each written, as those of `[x, x, x]` are: what reads them later
                    // then finds the number itself, and together they may be one store (`crate::wide`).
                    let v = self.lower_scalar(val);
                    let esz = self.lowerer.prog.types.size_of(&val.ty);
                    for i in 0..*len {
                        let at = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: at, src: dst_addr, imm: (i * esz) as i64 });
                        self.store_as(at, v, &val.ty);
                    }
                    self.emit(Instr::Lanes { vals: vec![v; *len] });
                } else if *len > 0 {
                    // The first element is written, and the rest are copies of what is written
                    // so far, each copy as large as all before it: 65,536 bytes are 16 block
                    // copies, where a loop loaded and stored each element by itself (BUG 335).
                    let esz = self.lowerer.prog.types.size_of(&val.ty);
                    if val.ty.is_aggregate() {
                        self.lower_expr_into(val, dst_addr);
                    } else {
                        let v = self.lower_scalar(val);
                        self.store_as(dst_addr, v, &val.ty);
                    }
                    let mut done = 1usize;
                    while done < *len {
                        let more = done.min(*len - done);
                        let at = self.new_vreg(IrTy::I64);
                        self.emit(Instr::AddImm { dst: at, src: dst_addr, imm: (done * esz) as i64 });
                        self.emit(Instr::MemCopy { dst: at, src: dst_addr, size: more * esz, over: false, by_32: self.lowerer.prog.types.worked_by_32(&expr.ty) });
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
                    // `end <= len` a negative end. A row goes on before its start too.
                    let in_order = self.new_vreg(IrTy::I64);
                    self.emit(Instr::BinOp { dst: in_order, op: BinaryOp::Le, lhs: s_idx, rhs: e_idx, ty: IrTy::I64, signed: base_len.is_none() });
                    let msg = format!("bounds check failed in {} ({}: slice starts after it ends)\n", self.named(), self.here());
                    self.emit_debug_check(in_order, &msg);
                    if let Some(len) = base_len {
                        let within = self.new_vreg(IrTy::I64);
                        self.emit(Instr::BinOp { dst: within, op: BinaryOp::Le, lhs: e_idx, rhs: len, ty: IrTy::I64, signed: false });
                        let what = if matches!(base.ty, Ty::Array { .. }) { "array" } else { "slice" };
                        let msg = format!("bounds check failed in {} ({}: slice ends past the {what})\n", self.named(), self.here());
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
            TypedExprKind::Call { fn_id, args } if self.turned(*fn_id, args, dst_addr) || self.block_step(*fn_id, args, dst_addr) => {}
            _ if self.unfilled(expr) => {}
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
                self.copy_value(dst_addr, ok, &expr.ty);
            }
            TypedExprKind::Catch { expr: inner, err_binding, handler } => {
                self.lower_catch(inner, err_binding.as_deref(), handler, &expr.ty, Some(Dest::Addr(dst_addr)));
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
            TypedExprKind::Left => {}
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
        self.on_its_line(expr, |b| b.lower_scalar_here(expr))
    }

    fn lower_scalar_here(&mut self, expr: &TypedExpr) -> VReg {
        if let Some(fn_id) = self.lowerer.only.as_ref().and_then(|o| o.at(self.lowerer.here, expr)).filter(|_| matches!(expr.ty, Ty::Fn { .. })).map(|w| w[0]) {
            let dst = self.new_vreg(IrTy::I64);
            self.emit(Instr::FnAddr { dst, fn_id });
            return dst;
        }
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
                    self.load_as(d, at, &expr.ty);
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
                self.load_as(d, addr, &expr.ty);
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
                if let Some(asked) = self.asked_of_rows(*fn_id, args) {
                    return asked;
                }
                if let Some(joined) = self.joined_rows(*fn_id, args) {
                    return joined;
                }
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
                self.load_as(out, ok, &expr.ty);
                out
            }
            TypedExprKind::Catch { expr: inner, err_binding, handler } => {
                if expr.ty == Ty::Void {
                    self.lower_catch(inner, err_binding.as_deref(), handler, &expr.ty, None);
                    let none = self.new_vreg(IrTy::I64);
                    self.emit(Instr::ConstInt { dst: none, val: 0 });
                    return none;
                }
                // The value arrives by either path, so it meets in a slot.
                let res_slot = self.new_slot(8, 8);
                self.lower_catch(inner, err_binding.as_deref(), handler, &expr.ty, Some(Dest::Slot(res_slot)));
                let addr = self.dest_addr(Dest::Slot(res_slot));
                let out = self.new_vreg(ir_ty);
                self.load_as(out, addr, &expr.ty);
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
                self.store_as(ra1, tv, &expr.ty);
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
                self.store_as(ra2, ev, &expr.ty);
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
                self.load_as(out, ra3, &expr.ty);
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
                        .is_some_and(|a| a.guard.is_none() && matches!(a.pattern, TypedPattern::Wildcard | TypedPattern::Bind(_)));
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
                        self.store_as(ra, zero, &expr.ty);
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
                self.load_as(out, ra_out, &expr.ty);
                out
            }
            TypedExprKind::Block { body, value } => self.lower_expr_block(body, |s| s.lower_scalar(value)),
            TypedExprKind::Left => {
                let none = self.new_vreg(ir_ty);
                self.emit(if ir_ty.is_float() { Instr::ConstFloat { dst: none, val: 0.0 } } else { Instr::ConstInt { dst: none, val: 0 } });
                none
            }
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
            // `[x; n]`: the same number for every element, with no array in between.
            TypedExprKind::ArrayRepeat { val, .. } if !val.ty.is_aggregate() => Operand::Number(self.lower_scalar(val)),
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
        self.copy_value(copy, at, ty);
        copy
    }

    /// One element of what `operands` took apart, `at` giving where an array's is.
    fn one_element(&mut self, x: &Operand, at: &dyn Fn(&mut Self, VReg, usize) -> VReg) -> VReg {
        match x {
            Operand::Number(v) => *v,
            Operand::Array { at: base, of } => {
                let addr = at(self, *base, self.lowerer.prog.types.size_of(of));
                let dst = self.new_vreg(IrLowerer::ir_ty_of(of));
                self.load_as(dst, addr, of);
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

    /// The row an array is worked by (`row_type`), in a program that is worked so.
    fn row_of(&self, len: usize, ty: &Ty) -> Option<IrTy> {
        row_type(len, ty).filter(|_| self.lowerer.rows)
    }

    /// A row's worth of numbers side by side, joined two and two: written one at a time and read back
    /// whole, they would be waited for.
    fn joined(&mut self, items: &[VReg], row: IrTy) -> VReg {
        let IrTy::Wide { of, .. } = row else { unreachable!("a row's type") };
        if items.iter().all(|&v| v == items[0]) {
            let dst = self.new_vreg(row);
            self.emit(Instr::Splat { dst, src: items[0], ty: row });
            return dst;
        }
        let mut now = items.to_vec();
        let mut n = 1;
        while now.len() > 1 {
            n *= 2;
            let ty = IrTy::Wide { of, n };
            now = now
                .chunks(2)
                .map(|two| {
                    let dst = self.new_vreg(ty);
                    self.emit(Instr::Math { dst, op: MathOp::Join, args: [two[0], two[1], two[0]], ty });
                    dst
                })
                .collect();
        }
        now[0]
    }

    /// Write `val`, row number `k` of the array at `dst`.
    fn store_row(&mut self, dst: VReg, k: usize, val: VReg, row: IrTy) {
        let addr = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: addr, src: dst, imm: (k * row.wide_bytes()) as i64 });
        self.emit(Instr::Store { addr, val, size: row.row_size() });
    }

    /// The row where `at` gives of the array at `base`.
    fn row_at(&mut self, base: VReg, row: IrTy, at: &At<'_, Self>) -> VReg {
        let addr = at(self, base, row.wide_bytes() / row.items());
        let dst = self.new_vreg(row);
        self.emit(Instr::Load { dst, addr, size: row.row_size(), signed: false });
        dst
    }

    /// One row of what `operands` took apart, its first element where `at` gives an array's. What the
    /// processor has an operation for is worked whole, and what it has none for by its elements, their
    /// answers joined.
    fn one_row(&mut self, x: &Operand, row: IrTy, at: &At<'_, Self>) -> VReg {
        let IrTy::Wide { of: kind, n } = row else { unreachable!("a row's type") };
        let Some(single) = row.single() else { return self.row_of_whole(x, kind, n, at) };
        let number = if single { Ty::F32 } else { Ty::F64 };
        match x {
            Operand::Number(v) => {
                let dst = self.new_vreg(row);
                self.emit(Instr::Splat { dst, src: *v, ty: row });
                dst
            }
            Operand::Array { at: base, of } if **of == number => self.row_at(*base, row, at),
            Operand::Binary { op, of, sides, .. } if **of == number && matches!(op.0, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div) => {
                let (lhs, rhs) = (self.one_row(&sides.0, row, at), self.one_row(&sides.1, row, at));
                let dst = self.new_vreg(row);
                self.emit(Instr::BinOp { dst, op: op.0, lhs, rhs, ty: row, signed: true });
                dst
            }
            Operand::Unary { op: UnaryOp::Neg, x, .. } => {
                let src = self.one_row(x, row, at);
                self.math_row(MathOp::Negate, &[src], row)
            }
            Operand::Cast { from, x, .. } if let (Operand::Array { at: base, .. }, Some(of)) = (&**x, spread_from(from)) => {
                let bytes = crate::opt::mem_size_bytes(of.0) as usize;
                let addr = at(self, *base, bytes);
                // Eight bytes or fewer are a number's own size; sixteen and thirty-two a row's, whatever it holds.
                let (ty, size) = match bytes * n as usize {
                    4 => (IrTy::I64, MemSize::B4),
                    8 => (IrTy::I64, MemSize::B8),
                    whole => (IrTy::floats(true, (whole / 4) as u8), IrTy::floats(true, (whole / 4) as u8).row_size()),
                };
                let packed = self.new_vreg(ty);
                self.emit(Instr::Load { dst: packed, addr, size, signed: false });
                self.math_row(MathOp::Spread(of.0, of.1), &[packed], row)
            }
            // Any other row of them is worked first.
            Operand::Cast { from, x, .. } if spread_from(from).is_some() => {
                let of = Kind::of(from).expect("a whole number");
                let from = self.one_row(x, IrTy::Wide { of, n }, at);
                self.math_row(MathOp::Spread(of.one().0, of.is_signed()), &[from], row)
            }
            Operand::Cast { from: Ty::F32, to: Ty::F64, x } => {
                let half = self.one_row(x, IrTy::Wide { of: Kind::F32, n }, at);
                self.math_row(MathOp::Widen, &[half], row)
            }
            Operand::Call { fn_id, args } if let Some(Instead::OnRows(on_rows)) = self.lowerer.prog.functions[*fn_id].instead => match on_rows {
                OnRows::One(op) => {
                    let vals: Vec<VReg> = args.iter().map(|a| self.one_row(a, row, at)).collect();
                    self.math_row(op, &vals, row)
                }
                OnRows::Clamp => {
                    let vals: Vec<VReg> = args.iter().map(|a| self.one_row(a, row, at)).collect();
                    let least = self.math_row(MathOp::Max, &[vals[0], vals[1]], row);
                    self.math_row(MathOp::Min, &[least, vals[2]], row)
                }
                OnRows::Sign => {
                    let v = self.one_row(&args[0], row, at);
                    let [none, one, less] = [0.0, 1.0, -1.0].map(|val| {
                        let dst = self.new_vreg(if single { IrTy::F32 } else { IrTy::F64 });
                        self.emit(Instr::ConstFloat { dst, val });
                        self.one_row(&Operand::Number(dst), row, at)
                    });
                    let below = self.choose_row(BinaryOp::Lt, [v, none, less, v], row);
                    self.choose_row(BinaryOp::Gt, [v, none, one, below], row)
                }
                // As `Instead::Round` has it of one number.
                OnRows::Round => {
                    let v = self.one_row(&args[0], row, at);
                    let most = self.new_vreg(if single { IrTy::F32 } else { IrTy::F64 });
                    self.emit(Instr::ConstFloat { dst: most, val: just_under_a_half(single) });
                    let most = self.one_row(&Operand::Number(most), row, at);
                    let signed = self.math_row(MathOp::CopySign, &[most, v], row);
                    let sum = self.new_vreg(row);
                    self.emit(Instr::BinOp { dst: sum, op: BinaryOp::Add, lhs: v, rhs: signed, ty: row, signed: true });
                    self.math_row(MathOp::Trunc, &[sum], row)
                }
                OnRows::Select => self.chosen_row(x, args, row, at),
                OnRows::Compare(_) | OnRows::Mask | OnRows::Any | OnRows::All => unreachable!("its answers are no floats"),
            },
            _ => self.row_by_items(x, row, at),
        }
    }

    /// `math.select` of rows, `x` being the call and `args` what it is given.
    fn chosen_row(&mut self, x: &Operand, args: &[Operand], row: IrTy, at: &At<'_, Self>) -> VReg {
        let IrTy::Wide { of: kind, n } = row else { unreachable!("a row's type") };
        let (op, l, r) = match &args[0] {
            // Chosen by a comparison of numbers of the same width, which is all one.
            Operand::Call { fn_id: c, args: sides }
                if let Some(Instead::OnRows(OnRows::Compare(op))) = self.lowerer.prog.functions[*c].instead
                    && let Some(of) = Kind::of(&self.lowerer.prog.functions[*c].params[0].1)
                    && of.bytes() == kind.bytes() =>
            {
                let compared = IrTy::Wide { of, n };
                (op, self.one_row(&sides[0], compared, at), self.one_row(&sides[1], compared, at))
            }
            // By `bool`s: those that are not 0. (`crate::rows::settle` goes back to the comparison
            // they were made by, where it is known.)
            chosen if self.gives_answers(chosen, n as usize) => {
                let bools = self.one_whole(chosen, Whole::Answers(n as usize), at);
                let each = match kind {
                    Kind::F32 | Kind::F64 => self.math_row(MathOp::Spread(MemSize::B1, false), &[bools], row),
                    _ if kind.bytes() == 1 => bools,
                    _ => self.math_row(MathOp::Extend, &[bools], row),
                };
                let ty = self.ir_fn.vreg_types[each];
                let none = self.new_vreg(if kind.is_float() { kind.one().1 } else { IrTy::I64 });
                self.emit(if kind.is_float() { Instr::ConstFloat { dst: none, val: 0.0 } } else { Instr::ConstInt { dst: none, val: 0 } });
                (BinaryOp::Ne, each, self.one_row(&Operand::Number(none), ty, at))
            }
            _ => return self.row_by_items(x, row, at),
        };
        let (yes, no) = (self.one_row(&args[1], row, at), self.one_row(&args[2], row, at));
        self.choose_row(op, [l, r, yes, no], row)
    }

    /// Whether the processor has instructions for what `x` does last, of rows of whole numbers of this
    /// kind. A program that checks what it works out has none for what is checked.
    fn whole_at_once(&self, x: &Operand, kind: Kind) -> bool {
        let checked = self.lowerer.debug_checks;
        match x {
            Operand::Number(_) => true,
            Operand::Array { of, .. } => Kind::of(of) == Some(kind),
            Operand::Binary { op: (op, wrapping, _), sides, .. } => match op {
                BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => true,
                BinaryOp::Add | BinaryOp::Sub => *wrapping || !checked,
                BinaryOp::Mul => (*wrapping || !checked) && kind.bytes() < 8,
                BinaryOp::Shl | BinaryOp::Shr => {
                    let least = if matches!(sides.1, Operand::Number(_)) { 2 } else { 4 };
                    !checked && kind.bytes() >= least && !(*op == BinaryOp::Shr && kind == Kind::I64)
                }
                _ => false,
            },
            Operand::Unary { op, .. } => *op == UnaryOp::BitNot || *op == UnaryOp::Neg && !checked,
            Operand::Cast { from, .. } => match Kind::of(from) {
                Some(Kind::F32) => kind == Kind::I32,
                Some(Kind::F64) | None => false,
                Some(_) => true,
            },
            Operand::Call { fn_id, .. } => match self.lowerer.prog.functions[*fn_id].instead {
                Some(Instead::OnRows(OnRows::One(MathOp::Min | MathOp::Max) | OnRows::Clamp | OnRows::Select)) => true,
                Some(Instead::OnRows(OnRows::One(MathOp::Abs))) => !kind.is_signed() || !checked && kind.bytes() < 8,
                _ => false,
            },
        }
    }

    /// `one_row` of whole numbers.
    fn row_of_whole(&mut self, x: &Operand, kind: Kind, n: u8, at: &At<'_, Self>) -> VReg {
        let row = IrTy::Wide { of: kind, n };
        if !self.whole_at_once(x, kind) {
            return self.row_by_items(x, row, at);
        }
        match x {
            Operand::Number(v) => {
                let dst = self.new_vreg(row);
                self.emit(Instr::Splat { dst, src: *v, ty: row });
                dst
            }
            Operand::Array { at: base, .. } => self.row_at(*base, row, at),
            Operand::Binary { op: (op @ (BinaryOp::Shl | BinaryOp::Shr), ..), sides, .. } => {
                let v = self.one_row(&sides.0, row, at);
                // As the numbers' own shift goes round at 64.
                let mut low = self.new_vreg(IrTy::I64);
                self.emit(Instr::ConstInt { dst: low, val: 63 });
                let (by, ty) = match &sides.1 {
                    Operand::Number(by) => (*by, IrTy::I64),
                    each => {
                        low = self.one_row(&Operand::Number(low), row, at);
                        (self.one_row(each, row, at), row)
                    }
                };
                let amount = self.new_vreg(ty);
                self.emit(Instr::BinOp { dst: amount, op: BinaryOp::BitAnd, lhs: by, rhs: low, ty, signed: false });
                self.math_row(if *op == BinaryOp::Shl { MathOp::Up } else { MathOp::Down }, &[v, amount], row)
            }
            Operand::Binary { op, sides, .. } => {
                let (lhs, rhs) = (self.one_row(&sides.0, row, at), self.one_row(&sides.1, row, at));
                let dst = self.new_vreg(row);
                self.emit(Instr::BinOp { dst, op: op.0, lhs, rhs, ty: row, signed: kind.is_signed() });
                dst
            }
            Operand::Unary { op, x, .. } => {
                let src = self.one_row(x, row, at);
                self.math_row(if *op == UnaryOp::Neg { MathOp::Negate } else { MathOp::Flip }, &[src], row)
            }
            Operand::Cast { from, x, .. } => {
                let of = Kind::of(from).expect("asked by `whole_at_once`");
                // The same bits, read as what they are taken for.
                if let (Operand::Array { at: base, .. }, true) = (&**x, of.bytes() == kind.bytes() && !of.is_float()) {
                    return self.row_at(*base, row, at);
                }
                if of.bytes() > kind.bytes() {
                    return self.narrowed(x, of, row, at);
                }
                let v = self.one_row(x, IrTy::Wide { of, n }, at);
                self.math_row(if of.is_float() { MathOp::Whole } else { MathOp::Extend }, &[v], row)
            }
            Operand::Call { fn_id, args } => {
                let Some(Instead::OnRows(on_rows)) = self.lowerer.prog.functions[*fn_id].instead else { unreachable!("asked by `whole_at_once`") };
                match on_rows {
                    OnRows::Select => self.chosen_row(x, args, row, at),
                    OnRows::One(MathOp::Abs) => {
                        let v = self.one_row(&args[0], row, at);
                        if kind.is_signed() { self.math_row(MathOp::Abs, &[v], row) } else { v }
                    }
                    OnRows::One(op) => {
                        let (a, b) = (self.one_row(&args[0], row, at), self.one_row(&args[1], row, at));
                        self.lesser_or_greater(op, a, b, row)
                    }
                    OnRows::Clamp => {
                        let [v, lo, hi] = [0, 1, 2].map(|k| self.one_row(&args[k], row, at));
                        let least = self.lesser_or_greater(MathOp::Max, v, lo, row);
                        self.lesser_or_greater(MathOp::Min, least, hi, row)
                    }
                    _ => unreachable!("asked by `whole_at_once`"),
                }
            }
        }
    }

    /// A row of the whole numbers `x` works out as wider ones of kind `of`, cut to the row's: made from as
    /// many rows of those as it takes, and joined.
    fn narrowed(&mut self, x: &Operand, of: Kind, row: IrTy, at: &At<'_, Self>) -> VReg {
        let IrTy::Wide { of: kind, n } = row else { unreachable!("a row's type") };
        let rows = (n as usize * of.bytes()).div_ceil(32) as u8;
        let each = n / rows;
        let mut now: Vec<VReg> = (0..rows)
            .map(|k| {
                let at = |b: &mut Self, base: VReg, size: usize| {
                    let first = at(b, base, size);
                    let dst = b.new_vreg(IrTy::I64);
                    b.emit(Instr::AddImm { dst, src: first, imm: (k as usize * each as usize * size) as i64 });
                    dst
                };
                let v = self.one_row(x, IrTy::Wide { of, n: each }, &at);
                self.math_row(MathOp::Narrow, &[v], IrTy::Wide { of: kind, n: each })
            })
            .collect();
        let mut n = each;
        while now.len() > 1 {
            n *= 2;
            now = now.chunks(2).map(|two| self.math_row(MathOp::Join, two, IrTy::Wide { of: kind, n })).collect();
        }
        now[0]
    }

    /// The lesser of each two whole numbers, or the greater: where the processor has no instruction for
    /// it, by a comparison.
    fn lesser_or_greater(&mut self, op: MathOp, a: VReg, b: VReg, row: IrTy) -> VReg {
        let IrTy::Wide { of: kind, .. } = row else { unreachable!("a row's type") };
        if kind.bytes() < 8 {
            return self.math_row(op, &[a, b], row);
        }
        self.choose_row(if op == MathOp::Min { BinaryOp::Lt } else { BinaryOp::Gt }, [a, b, a, b], row)
    }

    /// How many answers at a time a `[len]bool` worked out by `x` is made of: as many as a row has numbers,
    /// where it is a comparison of rows.
    fn answers_of(&self, len: usize, x: &Operand) -> Option<usize> {
        let Operand::Call { fn_id, .. } = x else { return None };
        let f = &self.lowerer.prog.functions[*fn_id];
        let row = matches!(f.instead, Some(Instead::OnRows(OnRows::Compare(_)))).then(|| self.row_of(len, &f.params[0].1))??;
        Some(row.items())
    }

    /// Whether `x` gives `n` answers at once (`answers`).
    fn gives_answers(&self, x: &Operand, n: usize) -> bool {
        matches!(x, Operand::Array { of: Ty::Bool, .. }) && matches!(n, 4 | 8 | 16 | 32) || self.answers_of(n, x) == Some(n)
    }

    /// `n` answers of `x`, sixteen or thirty-two, as a row of `bool`.
    fn row_of_answers(&mut self, x: &Operand, n: usize, at: &At<'_, Self>) -> VReg {
        let row = row_of_bools(n).expect("asked for of as many as a row has");
        match x {
            Operand::Array { at: base, .. } => self.row_at(*base, row, at),
            Operand::Call { fn_id, args } => {
                let (op, lhs, rhs, _) = self.compared(*fn_id, args, n, at);
                self.math_row(MathOp::Holds(op), &[lhs, rhs], row)
            }
            _ => unreachable!("asked by `answers_of`"),
        }
    }

    /// The two rows that a comparison of `n` numbers has, and of which kind they are.
    fn compared(&mut self, fn_id: FnId, args: &[Operand], n: usize, at: &At<'_, Self>) -> (BinaryOp, VReg, VReg, IrTy) {
        let f = &self.lowerer.prog.functions[fn_id];
        let (Some(Instead::OnRows(OnRows::Compare(op))), Some(row)) = (f.instead, self.row_of(n, &f.params[0].1)) else {
            unreachable!("asked by `answers_of`")
        };
        (op, self.one_row(&args[0], row, at), self.one_row(&args[1], row, at), row)
    }

    /// `n` answers of `x`, the first where `at` gives an array's: a bit for each.
    fn answers(&mut self, x: &Operand, n: usize, at: &At<'_, Self>) -> VReg {
        match x {
            Operand::Array { .. } if let Some(ty) = row_of_bools(n) => {
                let bools = self.row_of_answers(x, n, at);
                let dst = self.new_vreg(IrTy::I64);
                self.emit(Instr::Math { dst, op: MathOp::Mask, args: [bools; 3], ty });
                dst
            }
            Operand::Array { at: base, .. } => {
                let addr = at(self, *base, 1);
                let bools = self.new_vreg(IrTy::I64);
                self.emit(Instr::Load { dst: bools, addr, size: bools_size(n), signed: false });
                self.math_number(MathOp::Mask, bools)
            }
            Operand::Call { fn_id, args } => {
                let (op, lhs, rhs, row) = self.compared(*fn_id, args, n, at);
                let dst = self.new_vreg(IrTy::I64);
                self.emit(Instr::WideMask { dst, op, lhs, rhs, ty: row });
                dst
            }
            _ => unreachable!("asked by `answers_of`"),
        }
    }

    /// `bits.mask`, `math.any` and `math.all` of a comparison of rows, or of a `[N]bool` kept in memory
    /// that is as long as one's: with no `bool` made. Nothing for any other call.
    fn asked_of_rows(&mut self, fn_id: FnId, args: &[TypedExpr]) -> Option<VReg> {
        let what = match self.lowerer.prog.functions[fn_id].instead {
            Some(Instead::OnRows(what @ (OnRows::Mask | OnRows::Any | OnRows::All))) if self.lowerer.rows => what,
            _ => return None,
        };
        let Ty::Array { len, .. } = args[0].ty else { return None };
        // How it is known without working anything out.
        let functions = self.lowerer.prog.functions;
        let n = match &args[0].kind {
            TypedExprKind::Call { fn_id, .. } if matches!(functions[*fn_id].instead, Some(Instead::OnRows(OnRows::Compare(_)))) => {
                self.row_of(len, &functions[*fn_id].params[0].1)?.items()
            }
            _ if is_storage(&args[0]) && matches!(len, 4 | 8 | 16) => len,
            _ if is_storage(&args[0]) && len > 0 && len.is_multiple_of(32) => 32,
            _ => return None,
        };
        if len > 64 {
            return None;
        }
        let x = self.operands(&args[0], false);
        let mut whole: Option<VReg> = None;
        for i in (0..len).step_by(n) {
            let from = |b: &mut Self, base: VReg, size: usize| {
                let dst = b.new_vreg(IrTy::I64);
                b.emit(Instr::AddImm { dst, src: base, imm: (i * size) as i64 });
                dst
            };
            let mut bits = self.answers(&x, n, &from);
            if let Some(before) = whole {
                let (moved, joined) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
                self.emit(Instr::ShlImm { dst: moved, src: bits, shift: i as u8 });
                self.emit(Instr::BinOp { dst: joined, op: BinaryOp::BitOr, lhs: before, rhs: moved, ty: IrTy::I64, signed: false });
                bits = joined;
            }
            whole = Some(bits);
        }
        let whole = whole.expect("a row has answers");
        let (op, against) = match what {
            OnRows::Any => (BinaryOp::Ne, 0),
            OnRows::All => (BinaryOp::Eq, if len == 64 { -1 } else { (1i64 << len) - 1 }),
            _ => return Some(whole),
        };
        let (rhs, dst) = (self.new_vreg(IrTy::I64), self.new_vreg(IrTy::I64));
        self.emit(Instr::ConstInt { dst: rhs, val: against });
        self.emit(Instr::BinOp { dst, op, lhs: whole, rhs, ty: IrTy::I64, signed: false });
        Some(dst)
    }

    /// Whether `e` is `mem.unfilled`, for which nothing is done here. A `--debug` build fills it with a pattern; for
    /// rails (`lower_by_elements`), which finds what is read before it is written, that would be writing it.
    fn unfilled(&self, e: &TypedExpr) -> bool {
        !(self.lowerer.comptime || self.lowerer.debug_checks && self.lowerer.rows)
            && matches!(&e.kind, TypedExprKind::Call { fn_id, .. } if self.lowerer.prog.functions[*fn_id].instead == Some(Instead::Unfilled))
    }

    /// `math.transpose` of floats into `dst`, where a side of the table fills a register or the table is of
    /// four `f32` by four. All of it is read before any is written. False of any other call, for which
    /// nothing is done.
    ///
    /// Within the halves of a register numbers move at no cost of waiting, and between them they do not. So
    /// what is four places on (two, of doubles) is put in the second half of the same register, and all that
    /// is left is to turn four numbers by four in both halves at once; or three, as they lie one after
    /// another in memory.
    fn turned(&mut self, fn_id: FnId, args: &[TypedExpr], dst: VReg) -> bool {
        if !self.lowerer.rows || self.lowerer.prog.functions[fn_id].instead != Some(Instead::Turned) {
            return false;
        }
        let Ty::Array { elem: column, len: columns } = &args[0].ty else { unreachable!("it takes a table") };
        let Ty::Array { elem, len: rows } = &**column else { unreachable!("it takes a table") };
        let (columns, rows) = (*columns, *rows);
        let Some(kind) = Kind::of(elem).filter(|k| k.is_float()) else { return false };
        let half = 16 / kind.bytes();
        let full = 2 * half;
        let sides = |n: usize| n == 2 || n == 3 || n == 4 || n == full;
        if !(sides(columns) && sides(rows) && (columns == full || rows == full || columns == half && rows == half)) {
            return false;
        }
        let row = |n: usize| IrTy::Wide { of: kind, n: n as u8 };
        let from = self.lower_lvalue(&args[0]);
        let read = |b: &mut Self, k: usize, n: usize| b.row_at(from, row(n), &|b, base, _| b.moved_on(base, 16 * k));
        // What goes where, a row and the sixteen bytes it is put from.
        let out: Vec<(usize, VReg)> = if columns == half && rows == half {
            let lines: Vec<VReg> = (0..columns).map(|c| read(self, c, half)).collect();
            self.quarter_turned(&lines, row(half)).into_iter().enumerate().collect()
        } else if columns == full && rows == 3 {
            // Six times sixteen bytes, the last three beside the first.
            let [a, b, c] = [0, 1, 2].map(|k| {
                let (first, second) = (read(self, k, half), read(self, k + 3, half));
                self.math_row(MathOp::Join, &[first, second], row(full))
            });
            let mut pick = |x: VReg, y: VReg, single: u8, double: u8| self.math_row(MathOp::Pick(if full == 8 { single } else { double }), &[x, y], row(full));
            let out = if full == 8 {
                let (xy, yz) = (pick(b, c, 0x9E, 0), pick(a, b, 0x49, 0));
                [pick(a, xy, 0x8C, 0), pick(yz, xy, 0xD8, 0), pick(yz, c, 0xCD, 0)]
            } else {
                [pick(a, b, 0, 0b1010), pick(a, c, 0, 0b0101), pick(b, c, 0, 0b1010)]
            };
            out.into_iter().enumerate().map(|(k, v)| (2 * k, v)).collect()
        } else if columns == full && rows == 2 && full == 8 {
            // Eight pairs, taken apart.
            let [a, b] = [0, 1].map(|k| {
                let (first, second) = (read(self, k, half), read(self, k + 2, half));
                self.math_row(MathOp::Join, &[first, second], row(full))
            });
            vec![(0, self.math_row(MathOp::Pick(0x88), &[a, b], row(full))), (2, self.math_row(MathOp::Pick(0xDD), &[a, b], row(full)))]
        } else if columns == full {
            // As many rows at a time as half a register has numbers.
            let whole: Vec<VReg> = if rows == full { (0..columns).map(|c| read(self, 2 * c, full)).collect() } else { Vec::new() };
            let mut out = Vec::new();
            for g in 0..rows / half {
                let lines: Vec<VReg> = (0..half)
                    .map(|c| {
                        if rows == full {
                            return self.math_row(MathOp::Sides(g as u8), &[whole[c], whole[c + half]], row(full));
                        }
                        let (first, second) = (read(self, c, half), read(self, c + half, half));
                        self.math_row(MathOp::Join, &[first, second], row(full))
                    })
                    .collect();
                out.extend(self.quarter_turned(&lines, row(full)).into_iter().enumerate().map(|(k, v)| (2 * (g * half + k), v)));
            }
            out
        } else {
            let lines: Vec<VReg> = (0..columns).map(|c| read(self, 2 * c, full)).collect();
            let turned = if columns == 3 {
                let (x, y, z) = (lines[0], lines[1], lines[2]);
                let mut pick = |x: VReg, y: VReg, how: u8| self.math_row(MathOp::Pick(how), &[x, y], row(full));
                if full == 8 {
                    let (xy, yz, zx) = (pick(x, y, 0x88), pick(y, z, 0xDD), pick(z, x, 0xD8));
                    vec![pick(xy, zx, 0x88), pick(yz, xy, 0xD8), pick(zx, yz, 0xDD)]
                } else {
                    vec![pick(x, y, 0b0000), pick(z, x, 0b1010), pick(y, z, 0b1111)]
                }
            } else if columns == 2 && full == 8 {
                // Two of each side by side, and then one of each in turn.
                [0x44, 0xEE]
                    .map(|two| {
                        let pairs = self.math_row(MathOp::Pick(two), &[lines[0], lines[1]], row(full));
                        self.math_row(MathOp::Pick(0xD8), &[pairs, pairs], row(full))
                    })
                    .to_vec()
            } else {
                self.quarter_turned(&lines, row(full))
            };
            let apart = turned.len();
            let halves = |b: &mut Self, v: VReg, k: u8| {
                let dst = b.new_vreg(row(half));
                b.emit(Instr::Math { dst, op: MathOp::Half(k), args: [v; 3], ty: row(full) });
                dst
            };
            (0..2 * apart).map(|k| (k, halves(self, turned[k % apart], (k / apart) as u8))).collect()
        };
        for (at, val) in out {
            let addr = self.moved_on(dst, 16 * at);
            let IrTy::Wide { n, .. } = self.ir_fn.vreg_types[val] else { unreachable!("a row") };
            self.emit(Instr::Store { addr, val, size: row(n as usize).row_size() });
        }
        true
    }

    /// One of `cpu`'s steps on a block of sixteen bytes, which is there for it even in a program that checks what it
    /// does; false of any other call.
    fn block_step(&mut self, fn_id: FnId, args: &[TypedExpr], dst: VReg) -> bool {
        let Some(Instead::Block(op)) = self.lowerer.prog.functions[fn_id].instead.filter(|_| self.lowerer.rows) else { return false };
        let row = IrTy::Wide { of: Kind::U8, n: 16 };
        let rows: Vec<VReg> = args
            .iter()
            .map(|a| {
                let from = self.lower_lvalue(a);
                self.row_at(from, row, &|_, base, _| base)
            })
            .collect();
        let val = self.math_row(op, &rows, row);
        self.emit(Instr::Store { addr: dst, val, size: row.row_size() });
        true
    }

    /// `math`'s sum of a few floats, or of the products of a few pairs, where they fill one register or, eight of
    /// `f64`, two: each number added to its neighbour, then the pairs, then the halves, which is the order the body
    /// has. Nothing for any other call, nor for four of `f32`: those are often in registers of their own (a turn's),
    /// and to gather them takes longer than is saved.
    fn joined_rows(&mut self, fn_id: FnId, args: &[TypedExpr]) -> Option<VReg> {
        if !self.lowerer.rows || self.lowerer.prog.functions[fn_id].instead != Some(Instead::Joined) {
            return None;
        }
        let Ty::Array { elem, len } = &args[0].ty else { return None };
        let kind = Kind::of(elem).filter(|k| k.is_float())?;
        let row = self.row_of(*len, elem).filter(|row| row.wide_bytes() == 32 && *len <= 8)?;
        let IrTy::Wide { n, .. } = row else { return None };
        let sides: Vec<Operand> = args.iter().map(|a| self.operands(a, false)).collect();
        let mut rows = Vec::new();
        for first in (0..*len).step_by(n as usize) {
            let at = |b: &mut Self, base: VReg, size: usize| b.moved_on(base, first * size);
            let of: Vec<VReg> = sides.iter().map(|x| self.one_row(x, row, &at)).collect();
            rows.push(if let &[lhs, rhs] = of.as_slice() { self.added(BinaryOp::Mul, lhs, rhs, row) } else { of[0] });
        }
        let last = *rows.last().expect("a row at least");
        // Neighbours: of two rows of doubles the pairs of both lie side by side afterwards.
        let (even, odd) = match (kind.bytes(), rows.len()) {
            (4, _) => (rows[0], self.math_row(MathOp::Pick(0b1111_0101), &[rows[0], last], row)),
            (_, 1) => (rows[0], self.math_row(MathOp::Pick(0b1111), &[rows[0], last], row)),
            _ => (self.math_row(MathOp::Pick(0b0000), &[rows[0], last], row), self.math_row(MathOp::Pick(0b1111), &[rows[0], last], row)),
        };
        let mut sum = self.added(BinaryOp::Add, even, odd, row);
        if kind.bytes() == 4 {
            let on = self.math_row(MathOp::Pick(0b1110_1110), &[sum, sum], row);
            sum = self.added(BinaryOp::Add, sum, on, row);
        }
        let ty = IrTy::Wide { of: kind, n: n / 2 };
        let [low, high] = [0, 1].map(|k| {
            let dst = self.new_vreg(ty);
            self.emit(Instr::Math { dst, op: MathOp::Half(k), args: [sum; 3], ty: row });
            dst
        });
        sum = self.added(BinaryOp::Add, low, high, ty);
        let number = if kind.bytes() == 4 { IrTy::F32 } else { IrTy::F64 };
        let item = |b: &mut Self, k: u8| {
            let dst = b.new_vreg(number);
            b.emit(Instr::Math { dst, op: MathOp::Item(k), args: [sum; 3], ty });
            dst
        };
        let first = item(self, 0);
        if rows.len() == 1 {
            return Some(first);
        }
        let second = item(self, 1);
        Some(self.added(BinaryOp::Add, first, second, number))
    }

    fn added(&mut self, op: BinaryOp, lhs: VReg, rhs: VReg, ty: IrTy) -> VReg {
        let dst = self.new_vreg(ty);
        self.emit(Instr::BinOp { dst, op, lhs, rhs, ty, signed: true });
        dst
    }

    /// Four rows of `f32`, or two of `f64`, each sixteen bytes of them turned about their diagonal.
    fn quarter_turned(&mut self, lines: &[VReg], ty: IrTy) -> Vec<VReg> {
        let mut pick = |x: VReg, y: VReg, how: u8| self.math_row(MathOp::Pick(how), &[x, y], ty);
        if let &[a, b] = lines {
            return vec![pick(a, b, 0b0000), pick(a, b, 0b1111)];
        }
        let &[a, b, c, d] = lines else { unreachable!("four numbers in sixteen bytes, or two") };
        let (ab, ab_on) = (pick(a, b, 0x44), pick(a, b, 0xEE));
        let (cd, cd_on) = (pick(c, d, 0x44), pick(c, d, 0xEE));
        vec![pick(ab, cd, 0x88), pick(ab, cd, 0xDD), pick(ab_on, cd_on, 0x88), pick(ab_on, cd_on, 0xDD)]
    }

    /// The address `by` bytes on from `base`: `base` itself where it is none, so that a variable read and written whole is
    /// seen to be, and is kept in a register.
    fn moved_on(&mut self, base: VReg, by: usize) -> VReg {
        if by == 0 {
            return base;
        }
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst, src: base, imm: by as i64 });
        dst
    }

    fn math_number(&mut self, op: MathOp, of: VReg) -> VReg {
        let dst = self.new_vreg(IrTy::I64);
        self.emit(Instr::Math { dst, op, args: [of; 3], ty: IrTy::I64 });
        dst
    }

    fn math_row(&mut self, op: MathOp, args: &[VReg], row: IrTy) -> VReg {
        let dst = self.new_vreg(row);
        let arg = |k: usize| args.get(k).copied().unwrap_or(args[0]);
        self.emit(Instr::Math { dst, op, args: [arg(0), arg(1), arg(2)], ty: row });
        dst
    }

    /// `yes` where `l op r` holds and `no` where it does not, `args` being `[l, r, yes, no]`.
    fn choose_row(&mut self, op: BinaryOp, args: [VReg; 4], row: IrTy) -> VReg {
        let dst = self.new_vreg(row);
        self.emit(Instr::WideSelect { dst, op, args, ty: row });
        dst
    }

    fn one_whole(&mut self, x: &Operand, whole: Whole, at: &At<'_, Self>) -> VReg {
        match whole {
            Whole::Row(row) => self.one_row(x, row, at),
            Whole::Answers(n) if row_of_bools(n).is_some() => self.row_of_answers(x, n, at),
            Whole::Answers(n) => {
                let bits = self.answers(x, n, at);
                self.math_number(MathOp::Bools, bits)
            }
        }
    }

    fn row_by_items(&mut self, x: &Operand, row: IrTy, at: &At<'_, Self>) -> VReg {
        let items: Vec<VReg> = (0..row.items())
            .map(|i| {
                let at = |b: &mut Self, base: VReg, size: usize| {
                    let first = at(b, base, size);
                    let dst = b.new_vreg(IrTy::I64);
                    b.emit(Instr::AddImm { dst, src: first, imm: (i * size) as i64 });
                    dst
                };
                self.one_element(x, &at)
            })
            .collect();
        self.joined(&items, row)
    }

    /// Work out an array's elements and write each at its place from `dst`: as rows where the array fills
    /// registers (`row_of`), and otherwise one at a time. A short array is written out; a long one is a
    /// loop, a turn of it a row or as many elements as `crate::wide` may join, and what is left after the
    /// last turn written out. Of one of `ALL_FIRST` elements or fewer, all are worked out before any is
    /// written, whatever `dst` shares memory with; of a longer one they are written as they are made,
    /// unless `apart` says that one written may be read for another (`elements_stay_put`).
    fn each_element(&mut self, len: usize, to: &Ty, dst: VReg, apart: bool, x: &Operand) {
        let size = self.lowerer.prog.types.size_of(to);
        let row = match (self.row_of(len, to), self.answers_of(len, x)) {
            // What only a call of a number each can work out is written as it is made: joined to be written
            // whole, it would be work for nothing.
            (Some(_), _) if matches!(x, Operand::Call { fn_id, .. } if !matches!(self.lowerer.prog.functions[*fn_id].instead, Some(Instead::OnRows(_)))) => None,
            // The same of whole numbers, where the processor has no instruction for what is done last.
            (Some(IrTy::Wide { of, .. }), _) if !of.is_float() && !self.whole_at_once(x, of) => None,
            (Some(row), _) => Some(Whole::Row(row)),
            (_, Some(n)) if *to == Ty::Bool => Some(Whole::Answers(n)),
            _ => None,
        };
        let a_turn = match (row, to) {
            (Some(row), _) => row.items(),
            (None, Ty::F64) => ALL_FIRST / 2,
            (None, Ty::F32 | Ty::Bool) => ALL_FIRST,
            _ => 1,
        };
        let most = match (row, Kind::of(to)) {
            // Four registers of anything else.
            (Some(row), None) => 4 * row.items(),
            (Some(row), Some(of)) if !of.is_float() => 4 * row.items(),
            _ if a_turn > 1 => LANES_WRITTEN_OUT,
            _ => WRITTEN_OUT,
        };
        if len <= most {
            let from = |at: usize| {
                move |b: &mut Self, base: VReg, size: usize| b.moved_on(base, at * size)
            };
            let mut made = Vec::with_capacity(len);
            let mut lanes = Vec::with_capacity(len);
            for i in (0..len).step_by(row.map_or(1, |r| r.items())) {
                let val = match row {
                    Some(row) => self.one_whole(x, row, &from(i)),
                    None => self.one_element(x, &from(i)),
                };
                made.push((i, val));
                if len > ALL_FIRST && !apart || i + row.map_or(1, |r| r.items()) == len {
                    for (i, val) in made.drain(..) {
                        let addr = from(i)(self, dst, size);
                        match row {
                            Some(row) => self.emit(Instr::Store { addr, val, size: row.size() }),
                            None => self.store_as(addr, val, to),
                        }
                        lanes.push(val);
                    }
                }
            }
            // Which values belong together, for the optimizer to work in one register where they
            // still do once it has done the rest (`crate::wide`).
            if row.is_none() && len > 1 && a_turn > 1 {
                self.emit(Instr::Lanes { vals: lanes });
            }
            return;
        }
        if apart {
            let slot = self.new_slot(len * size, self.lowerer.prog.types.align_of(to));
            let made = self.new_vreg(IrTy::I64);
            self.emit(Instr::SlotAddr { dst: made, slot });
            self.each_element(len, to, made, false, x);
            self.emit(Instr::MemCopy { dst, src: made, size: len * size, over: false, by_32: len * size >= 32 });
            return;
        }
        let turned = len - len % a_turn;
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
        self.emit(Instr::ConstInt { dst: end, val: turned as i64 });
        self.emit(Instr::BinOp { dst: more, op: BinaryOp::Lt, lhs: i, rhs: end, ty: IrTy::I64, signed: true });
        self.set_term(Terminator::Branch { cond: more, then_bb: turn, else_bb: after });
        self.cur_bb = turn;
        let turn_at = |b: &mut Self, base: VReg, size: usize| {
            let (by, dst) = (b.new_vreg(IrTy::I64), b.new_vreg(IrTy::I64));
            b.emit(Instr::MulImm { dst: by, src: i, imm: size as i32 });
            b.emit(Instr::BinOp { dst, op: BinaryOp::Add, lhs: base, rhs: by, ty: IrTy::I64, signed: false });
            dst
        };
        if let Some(row) = row {
            let val = self.one_whole(x, row, &turn_at);
            let addr = turn_at(self, dst, size);
            self.emit(Instr::Store { addr, val, size: row.size() });
        } else {
            self.elements_together(0..a_turn, to, dst, &turn_at, x);
        }
        let next = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: next, src: i, imm: a_turn as i64 });
        let addr = place(self);
        self.emit(Instr::Store { addr, val: next, size: MemSize::B8 });
        self.set_term(Terminator::Jump(head));
        self.cur_bb = after;
        self.elements_together(turned..len, to, dst, &|_, base, _| base, x);
    }

    /// The elements `which` of `each_element`, counted from where `from` puts an array: all worked out,
    /// then all written.
    fn elements_together(&mut self, which: std::ops::Range<usize>, to: &Ty, dst: VReg, from: &At<'_, Self>, x: &Operand) {
        let mut lanes = Vec::with_capacity(which.len());
        let at = |i: usize| {
            move |b: &mut Self, base: VReg, size: usize| {
                let base = from(b, base, size);
                let dst = b.new_vreg(IrTy::I64);
                b.emit(Instr::AddImm { dst, src: base, imm: (i * size) as i64 });
                dst
            }
        };
        for i in which.clone() {
            lanes.push(self.one_element(x, &at(i)));
        }
        let size = self.lowerer.prog.types.size_of(to);
        for (i, &val) in which.zip(&lanes) {
            let addr = at(i)(self, dst, size);
            self.store_as(addr, val, to);
        }
        if lanes.len() > 1 && (to.is_float() || *to == Ty::Bool) {
            self.emit(Instr::Lanes { vals: lanes });
        }
    }

    /// Write the number `val`, of type `ty`, at `addr`. A `void` is no bytes, so there is nothing to
    /// write, and what lies at `addr` is something else's (BUGS.md 406).
    fn store_as(&mut self, addr: VReg, val: VReg, ty: &Ty) {
        if *ty != Ty::Void {
            self.emit(Instr::Store { addr, val, size: IrLowerer::mem_size_of(ty) });
        }
    }

    /// Read a number of type `ty` at `addr`; of a `void`, which is no bytes, nothing.
    fn load_as(&mut self, dst: VReg, addr: VReg, ty: &Ty) {
        if *ty == Ty::Void {
            self.emit(Instr::ConstInt { dst, val: 0 });
        } else {
            self.emit(Instr::Load { dst, addr, size: IrLowerer::mem_size_of(ty), signed: ty.is_signed() });
        }
    }

    /// Write `value`, of any type, to `addr`.
    fn store_expr(&mut self, value: &TypedExpr, addr: VReg) {
        if value.ty.is_aggregate() {
            self.lower_expr_into(value, addr);
        } else {
            let v = self.lower_scalar(value);
            self.store_as(addr, v, &value.ty);
        }
    }

    /// An `ok(value)` or `err(value)` of error-union type `ty` at `addr`: tag 0 or 1, then the
    /// payload. Nothing reads the bytes between or after them, which are left as they were:
    /// an error union cannot be compared whole, and is copied, branched on and taken apart by
    /// its tag and payload alone.
    fn build_error_union(&mut self, addr: VReg, ty: &Ty, is_err: bool, payload: Option<&TypedExpr>) {
        self.store_tag(addr, ty, is_err as i64);
        if let Some(p) = payload {
            self.clear_shared(addr, ty, &p.ty);
            let paddr = self.error_payload_addr(addr, ty);
            self.store_expr(p, paddr);
        }
    }

    /// Where the value and the error of a `T ! E` that comes back in registers are of two sizes, and
    /// `of` is the smaller: clear their place, which the larger may have been in. What is written there
    /// next is then the whole of it (`given.rs`, `one_size`).
    fn clear_shared(&mut self, addr: VReg, ty: &Ty, of: &Ty) {
        let types = self.lowerer.prog.types;
        let Some(gives) = crate::given::gives(types, ty) else { return };
        let Some(&Part { off, size, .. }) = gives.parts().iter().find(|p| p.shared) else { return };
        if types.size_of(of) as i64 >= crate::opt::mem_size_bytes(size) {
            return;
        }
        let at = self.new_vreg(IrTy::I64);
        self.emit(Instr::AddImm { dst: at, src: addr, imm: off as i64 });
        let kind = crate::given::type_of(size);
        let val = self.new_vreg(kind);
        self.emit(match kind {
            IrTy::I64 => Instr::ConstInt { dst: val, val: 0 },
            _ => Instr::ConstFloat { dst: val, val: 0.0 },
        });
        self.emit(Instr::Store { addr: at, val, size });
    }

    /// Work out error union `eu` into a slot of its own and branch on its tag: an error goes
    /// to the first block, a success to the second. Gives the slot's address and the blocks;
    /// the current block is left terminated.
    fn branch_on_error(&mut self, eu: &TypedExpr) -> (VReg, BlockId, BlockId) {
        let size = self.lowerer.prog.types.size_of(&eu.ty);
        let slot = self.new_slot(size, self.lowerer.prog.types.align_of(&eu.ty).max(8));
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
            let src = self.error_payload_addr(eu_addr, &eu.ty);
            let dst = self.error_payload_addr(sret, &fn_ty);
            self.clear_shared(sret, &fn_ty, err);
            self.copy_value(dst, src, err);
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
            let types = self.lowerer.prog.types;
            self.emit(Instr::MemCopy { dst, src, size: types.size_of(ty), over: false, by_32: types.worked_by_32(ty) });
        } else {
            let v = self.new_vreg(IrLowerer::ir_ty_of(ty));
            self.load_as(v, src, ty);
            self.store_as(dst, v, ty);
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
            match (ty, &eu.ty) {
                // The value of a `T ! E` where a `?T` is wanted.
                (Ty::Optional(inner), Ty::ErrorUnion { ok, .. }) if ty != &**ok && !ty.is_optional_pointer() => {
                    self.copy_value(dst, src, inner);
                    self.store_opt_flag(dst, ty, 1);
                }
                _ => self.copy_value(dst, src, ty),
            }
        }
        self.set_term(Terminator::Jump(merge_bb));

        self.cur_bb = err_bb;
        let scopes = self.var_scopes.len();
        self.var_scopes.push(Names::default());
        let mut bound = None;
        if let Some((name, bty)) = err_binding {
            let bsize = self.lowerer.prog.types.size_of(bty);
            let bslot = self.new_slot(bsize, self.lowerer.prog.types.align_of(bty).max(8));
            self.name_slot(bslot, format!("`{name}`"));
            self.declare_local(bslot, name, bty);
            bound = Some(bslot);
            let src = self.error_payload_addr(eu_addr, &eu.ty);
            let dst = self.dest_addr(Dest::Slot(bslot));
            self.copy_value(dst, src, bty);
            self.var_scopes.last_mut().unwrap().insert(name.clone(), (Home::Slot(bslot), bty.clone()));
        }
        let depth = self.open_handler_scope();
        if let (Some(slot), Some((name, ty))) = (bound, err_binding) {
            self.mark_end(slot);
            self.hold(name, ty, slot, Kept::Failure);
        }
        self.aside(|b| {
            for (idx, st) in handler.stmts.iter().enumerate() {
                if b.is_terminated() {
                    break;
                }
                b.mark_statement(handler, idx);
                if idx + 1 == handler.stmts.len()
                    && let (TypedStmt::Expr(e), Some(out)) = (st, out)
                {
                    let dst = b.dest_addr(out);
                    b.store_expr(e, dst);
                    continue;
                }
                b.lower_stmt(st);
            }
            b.close_handler_scope(depth);
        });
        self.var_scopes.truncate(scopes);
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
            let d = self.new_vreg(IrTy::I64);
            self.emit(Instr::ConstInt { dst: d, val: self.lowerer.prog.debug_build as i64 });
            return Some(d);
        }
        let args: Vec<VReg> = args.iter().map(|a| self.lower_scalar(a)).collect();
        let dst = op.has_result().then(|| {
            let ty = if op == crate::builtins::Intrinsic::Same { self.ir_fn.vreg_types[args[0]] } else { IrTy::I64 };
            self.new_vreg(ty)
        });
        self.emit(Instr::Intrinsic { op, dst, args });
        dst
    }

    fn lower_union_tag(&mut self, expr: &TypedExpr) -> VReg {
        // One that carries nothing. What another carries is worked out, though only the tag is asked for.
        if let TypedExprKind::UnionLit { tag, payloads, .. } = &expr.kind
            && payloads.is_empty()
        {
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
}

impl TypeDesc {
    fn new(kind: &'static str) -> Self {
        TypeDesc { kind, base: None, fields: Vec::new(), variants: Vec::new(), elem: None, len: 0, tag_size: 0, flag_at: -1 }
    }

    /// The types this description points at, each of which gets a description too.
    fn reaches(&self) -> Vec<Ty> {
        let mut out: Vec<Ty> = self.fields.iter().map(|f| f.ty.clone()).collect();
        out.extend(self.base.clone());
        out.extend(self.variants.iter().flat_map(|v| v.fields.iter().map(|f| f.ty.clone())));
        out.extend(self.elem.clone());
        out
    }
}

fn unnamed(offset: usize, ty: &Ty) -> FieldDesc {
    FieldDesc { name: String::new(), offset, ty: ty.clone(), bits: None }
}

/// How `std.reflect` describes `ty`.
fn describe_type(types: &TypeTable, ty: &Ty) -> TypeDesc {
    match ty {
        Ty::Void | Ty::Value(..) => TypeDesc::new("Void"),
        Ty::Bool => TypeDesc::new("Bool"),
        Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 => TypeDesc::new("Int"),
        Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 => TypeDesc::new("Uint"),
        Ty::F32 | Ty::F64 => TypeDesc::new("Float"),
        // As its base is, under its own name, with its base described too.
        Ty::Distinct(_, base) => {
            let mut d = describe_type(types, base);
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
                VariantDesc { name: "ok".to_string(), tag: 0, fields: payload(ok) },
                VariantDesc { name: "err".to_string(), tag: 1, fields: payload(err) },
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
pub(crate) fn is_zero_value(e: &TypedExpr) -> bool {
    match &e.kind {
        TypedExprKind::Int(0) | TypedExprKind::Bool(false) | TypedExprKind::Null => true,
        TypedExprKind::Float(f) => f.to_bits() == 0,
        TypedExprKind::StructLit { fields, .. } => fields.iter().all(|(_, f)| is_zero_value(f)),
        TypedExprKind::ArrayLit(items) => items.iter().all(is_zero_value),
        TypedExprKind::ArrayRepeat { val, .. } => is_zero_value(val),
        _ => false,
    }
}
