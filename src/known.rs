//! Calls worked out while compiling: a pure function (`IrFn::pure_fn`) given constants gives one
//! answer whenever it is called, so its body is run here and the answer written in place of the
//! call. `math.sin(0.5)` in a loop is a number in the program. The arithmetic is the compile-time
//! interpreter's (`crate::comptime::arith`), which gives the bits the processor does.

use crate::inline::Seen;
use crate::quick::HashMap;

use crate::ast::{BinaryOp, UnaryOp};
use crate::comptime::arith;
use crate::ir::{Instr, IrFn, IrGlobal, IrTy, MemSize, Terminator, VReg};
use crate::opt::{instr_def_any, mem_size_bytes};
use crate::types::GlobalId;

/// The most instructions run for one call, and for all of one function's: a call that takes more is
/// left to the program.
const ONE_CALL: usize = 20_000;
const ALL_CALLS: usize = 400_000;
/// How deep calls may go.
const DEPTH: usize = 40;

/// Put answers in place of the calls of `f` that have constants for arguments: whether there were
/// any.
pub(crate) fn work_out_calls(f: &mut IrFn, functions: Seen, globals: &HashMap<GlobalId, &IrGlobal>) -> bool {
    let mut defs = vec![0u32; f.vreg_types.len()];
    let mut constant: Vec<Option<u64>> = vec![None; f.vreg_types.len()];
    let mut pure_calls = false;
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Some(d) = instr_def_any(ins) {
            defs[d] += 1;
            constant[d] = match *ins {
                Instr::ConstInt { val, .. } => Some(val as u64),
                Instr::ConstFloat { val, .. } => Some(arith::round(val, f.vreg_types[d] == IrTy::F32).to_bits()),
                _ => None,
            };
        }
        pure_calls |= matches!(ins, Instr::Call { dst: Some(_), fn_id, .. } if functions.function(*fn_id).is_some_and(|g| g.pure_fn));
    }
    if !pure_calls {
        return false;
    }
    let known = |v: VReg| constant[v].filter(|_| defs[v] == 1);
    let mut left = ALL_CALLS;
    let mut any = false;
    let types = &f.vreg_types;
    for ins in f.blocks.iter_mut().flat_map(|b| &mut b.instrs) {
        let Instr::Call { dst: Some(dst), fn_id, args, .. } = ins else { continue };
        let Some(g) = functions.function(*fn_id).filter(|g| g.pure_fn && !g.has_sret) else { continue };
        let Some(values) = args.iter().map(|a| known(a.0)).collect::<Option<Vec<u64>>>() else { continue };
        let mut run = Run { functions, globals, memory: Vec::new(), steps: ONE_CALL.min(left) };
        let allowed = run.steps;
        let values: Vec<(u64, bool)> = values.into_iter().map(|v| (v, false)).collect();
        let answer = run.call(g, &values, 0);
        left -= allowed - run.steps;
        let Some((answer, false)) = answer else { continue };
        *ins = match types[*dst] {
            IrTy::I64 => Instr::ConstInt { dst: *dst, val: answer as i64 },
            // Which NaN an operation gives is the processor's to say.
            _ if f64::from_bits(answer).is_nan() => continue,
            _ => Instr::ConstFloat { dst: *dst, val: f64::from_bits(answer) },
        };
        any = true;
    }
    any
}

/// Memory a running function can reach, named by an address of its own: the piece's number and the
/// offset in it. The program's addresses are others, so one may be moved and gone by and nothing
/// else: a call that asks what one is, keeps it in memory or answers with it is left to the program.
enum Piece {
    Own(Vec<u8>),
    Data(GlobalId),
}

struct Run<'a> {
    functions: Seen<'a>,
    globals: &'a HashMap<GlobalId, &'a IrGlobal>,
    memory: Vec<Piece>,
    steps: usize,
}

const OFFSET: u64 = (1 << 32) - 1;

impl Run<'_> {
    /// The answer of `f`, or `None` where it is not worked out: it takes too long, or does what is
    /// not done here. An `f32` is held as the `f64` it is. Beside each value, whether it is an address.
    fn call(&mut self, f: &IrFn, args: &[(u64, bool)], depth: usize) -> Option<(u64, bool)> {
        if depth > DEPTH {
            return None;
        }
        let base = self.memory.len();
        self.memory.extend(f.slots.iter().map(|s| Piece::Own(vec![0; s.size])));
        let mut regs = vec![0u64; f.vreg_types.len()];
        let mut names = vec![false; f.vreg_types.len()];
        for ((p, _), a) in f.params.iter().zip(args) {
            (regs[*p], names[*p]) = *a;
        }
        let mut at = 0;
        loop {
            let b = &f.blocks[at];
            for ins in &b.instrs {
                self.steps = self.steps.checked_sub(1)?;
                self.step(f, ins, &mut regs, &mut names, base, depth)?;
            }
            self.steps = self.steps.checked_sub(1)?;
            at = match b.term {
                Terminator::Jump(t) => t,
                Terminator::Branch { cond, .. } if names[cond] => return None,
                Terminator::Branch { cond, then_bb, else_bb } => if regs[cond] != 0 { then_bb } else { else_bb },
                Terminator::Ret(v) => {
                    self.memory.truncate(base);
                    return Some(v.map_or((0, false), |(v, _)| (regs[v], names[v])));
                }
                _ => return None,
            };
        }
    }

    fn step(&mut self, f: &IrFn, ins: &Instr, regs: &mut [u64], names: &mut [bool], base: usize, depth: usize) -> Option<()> {
        // What becomes of an address: moved it is one still, gone by it is not asked about.
        let mut read = false;
        crate::codegen::emit::for_each_use(ins, |u| read |= names[u]);
        let moved = match *ins {
            Instr::SlotAddr { .. } | Instr::GlobalAddr { .. } => true,
            Instr::Copy { .. } | Instr::AddImm { .. } | Instr::BinOp { op: BinaryOp::Add, .. } => read,
            Instr::Select { cond, .. } if !names[cond] => read,
            Instr::Load { .. } | Instr::MemCopy { .. } | Instr::MemZero { .. } | Instr::Call { .. } => false,
            Instr::Store { val, .. } if !names[val] => false,
            _ if read => return None,
            _ => false,
        };
        if let Some(d) = instr_def_any(ins) {
            names[d] = moved;
        }
        // A row is not one word of a register: what makes one is not worked out here.
        let mut row = instr_def_any(ins).is_some_and(|d| matches!(f.vreg_types[d], IrTy::Wide { .. }));
        crate::codegen::emit::for_each_use(ins, |u| row |= matches!(f.vreg_types[u], IrTy::Wide { .. }));
        if row {
            return None;
        }
        let single = |v: VReg| f.vreg_types[v] == IrTy::F32;
        match *ins {
            Instr::Pos { .. } | Instr::Lanes { .. } | Instr::Below { .. } | Instr::Ended { .. } | Instr::Filled { .. } => {}
            Instr::Taken { .. } | Instr::Give { .. } => unreachable!("formed after every function is walked"),
            Instr::WideLoad { .. } | Instr::WideStore { .. } | Instr::LoadWhere { .. } | Instr::StoreWhere { .. } | Instr::WideOp { .. } | Instr::WideMath { .. } | Instr::Splat { .. } | Instr::Shuffle { .. } | Instr::WideSelect { .. } | Instr::WideMask { .. } => {
                unreachable!("made after every other pass")
            }
            Instr::ConstInt { dst, val } => regs[dst] = val as u64,
            Instr::ConstFloat { dst, val } => regs[dst] = arith::round(val, single(dst)).to_bits(),
            Instr::Copy { dst, src } => regs[dst] = regs[src],
            Instr::SlotAddr { dst, slot } => regs[dst] = self.name(base + slot),
            Instr::GlobalAddr { dst, global_id } => {
                // Data with an address in it is filled in when linking.
                let g = self.globals.get(&global_id)?;
                if g.init_str.is_some() || !g.init_strs.is_empty() || !g.init_fns.is_empty() || !g.init_self.is_empty() {
                    return None;
                }
                let there = self.memory.iter().position(|p| matches!(p, Piece::Data(id) if *id == global_id));
                let piece = there.unwrap_or_else(|| {
                    self.memory.push(Piece::Data(global_id));
                    self.memory.len() - 1
                });
                regs[dst] = self.name(piece);
            }
            Instr::Load { dst, addr, size, signed } => {
                let n = mem_size_bytes(size) as usize;
                let mut word = [0u8; 8];
                word[..n].copy_from_slice(self.bytes(regs[addr], n)?);
                let word = u64::from_le_bytes(word);
                regs[dst] = match size {
                    MemSize::F32 => arith::held_f32(word as u32)?.to_bits(),
                    MemSize::F64 | MemSize::B8 => word,
                    _ => arith::hold(word as i64, n as u32 * 8, signed) as u64,
                };
            }
            Instr::Store { addr, val, size } => {
                let n = mem_size_bytes(size) as usize;
                let word = match size {
                    MemSize::F32 => (f64::from_bits(regs[val]) as f32).to_bits() as u64,
                    _ => regs[val],
                };
                self.own_bytes(regs[addr], n)?.copy_from_slice(&word.to_le_bytes()[..n]);
            }
            Instr::MemCopy { dst, src, size, .. } => {
                let from = self.bytes(regs[src], size)?.to_vec();
                self.own_bytes(regs[dst], size)?.copy_from_slice(&from);
            }
            Instr::MemZero { dst, size } => self.own_bytes(regs[dst], size)?.fill(0),
            Instr::AddImm { dst, src, imm } => regs[dst] = regs[src].wrapping_add(imm as u64),
            Instr::MulImm { dst, src, imm } => regs[dst] = regs[src].wrapping_mul(imm as i64 as u64),
            Instr::DivImm { dst, src, divisor, signed, rem } => {
                regs[dst] = arith::int_binop(if rem { BinaryOp::Mod } else { BinaryOp::Div }, regs[src] as i64, divisor, signed)? as u64;
            }
            Instr::ShlImm { dst, src, shift } => regs[dst] = regs[src].wrapping_shl(shift as u32),
            Instr::ShrImm { dst, src, shift, signed } => {
                regs[dst] = if signed { ((regs[src] as i64) >> shift) as u64 } else { regs[src] >> shift };
            }
            Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed } => {
                regs[dst] = arith::int_binop(op, regs[lhs] as i64, regs[rhs] as i64, signed)? as u64;
            }
            Instr::BinOp { dst, op, lhs, rhs, ty, .. } => {
                let r = arith::float_binop(op, f64::from_bits(regs[lhs]), f64::from_bits(regs[rhs]), ty == IrTy::F32)?;
                regs[dst] = if crate::choices::is_comparison(op) { r as u64 } else { r.to_bits() };
            }
            Instr::UnOp { dst, op, src, ty } => {
                let v = regs[src];
                let float = ty.is_float();
                regs[dst] = match op {
                    UnaryOp::Neg if float => (-f64::from_bits(v)).to_bits(),
                    UnaryOp::Neg => (v as i64).wrapping_neg() as u64,
                    UnaryOp::Not => (v == 0) as u64,
                    UnaryOp::BitNot => !v,
                };
            }
            Instr::Math { dst, op, args, ty } => regs[dst] = arith::math(op, args.map(|a| regs[a]), ty)?,
            Instr::IntToFloat { dst, src, signed } => regs[dst] = arith::int_to_float(regs[src] as i64, 64, signed, single(dst)).to_bits(),
            Instr::FloatToInt { dst, src, size, signed } => {
                regs[dst] = arith::float_to_int(f64::from_bits(regs[src]), mem_size_bytes(size) as u32 * 8, signed) as u64;
            }
            Instr::FloatCast { dst, src, to_f32 } => regs[dst] = arith::round(f64::from_bits(regs[src]), to_f32).to_bits(),
            Instr::Trunc { dst, src, size, signed } => regs[dst] = arith::hold(regs[src] as i64, mem_size_bytes(size) as u32 * 8, signed) as u64,
            Instr::Select { dst, cond, yes, no } => regs[dst] = regs[if regs[cond] != 0 { yes } else { no }],
            Instr::Call { dst, fn_id, ref args, .. } => {
                let g = self.functions.function(fn_id)?;
                let values: Vec<(u64, bool)> = args.iter().map(|a| (regs[a.0], names[a.0])).collect();
                let answer = self.call(g, &values, depth + 1)?;
                if let Some(d) = dst {
                    (regs[d], names[d]) = answer;
                }
            }
            Instr::StringAddr { .. }
            | Instr::FnAddr { .. }
            | Instr::ExternAddr { .. }
            | Instr::CallExtern { .. }
            | Instr::CallIndirect { .. }
            | Instr::Intrinsic { .. } => return None,
        }
        Some(())
    }

    /// The address of a piece of memory. None is 0, which a function may ask about.
    fn name(&self, piece: usize) -> u64 {
        (piece as u64 + 1) << 32
    }

    fn bytes(&self, addr: u64, n: usize) -> Option<&[u8]> {
        let at = (addr & OFFSET) as usize;
        let all = match self.memory.get((addr >> 32).checked_sub(1)? as usize)? {
            Piece::Own(b) => b.as_slice(),
            Piece::Data(id) => &self.globals.get(id)?.init_bytes,
        };
        all.get(at..at.checked_add(n)?)
    }

    fn own_bytes(&mut self, addr: u64, n: usize) -> Option<&mut [u8]> {
        let at = (addr & OFFSET) as usize;
        match self.memory.get_mut((addr >> 32).checked_sub(1)? as usize)? {
            Piece::Own(b) => b.get_mut(at..at.checked_add(n)?),
            Piece::Data(_) => None,
        }
    }
}
