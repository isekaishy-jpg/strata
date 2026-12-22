//! Blocks that do the same, made one: `match` arms with one body, written apart. A dispatch then has
//! fewer places to go to, and may be shorter for it (`opt::form_switches`).

use crate::quick::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::codegen::emit::{for_each_term_use, for_each_use};
use crate::ir::{BasicBlock, BlockId, Instr, IrFn, Terminator, VReg};
use crate::opt::{instr_def_any, remap_def_and_slot, remap_uses};

/// For each of `among`, the first of them that does what it does, where that is another. `own` says
/// of a value whether nothing outside the block given reads it.
pub(crate) fn same_as(f: &IrFn, among: impl Iterator<Item = BlockId>, own: &dyn Fn(VReg, BlockId) -> bool) -> HashMap<BlockId, BlockId> {
    let mut kinds: HashMap<u64, Vec<BlockId>> = HashMap::default();
    let mut same = HashMap::default();
    let mut seen = crate::quick::HashSet::default();
    for b in among.filter(|&b| seen.insert(b)) {
        let of_kind = kinds.entry(kind(&f.blocks[b])).or_default();
        match of_kind.iter().find(|&&a| alike(f, a, b, own)) {
            Some(&a) => {
                same.insert(b, a);
            }
            None => of_kind.push(b),
        }
    }
    same
}

/// A number two blocks that do the same have in common.
fn kind(b: &BasicBlock) -> u64 {
    let mut h = DefaultHasher::new();
    for i in b.instrs.iter().filter(|i| !i.is_mark()) {
        std::mem::discriminant(i).hash(&mut h);
        match *i {
            Instr::ConstInt { val, .. } | Instr::AddImm { imm: val, .. } => val.hash(&mut h),
            Instr::ConstFloat { val, .. } => val.to_bits().hash(&mut h),
            // Which one is called or named: the arms of a long `match` often differ in nothing else, and
            // all of one kind are compared with each other.
            Instr::Call { fn_id: id, .. } | Instr::FnAddr { fn_id: id, .. } => id.hash(&mut h),
            Instr::CallExtern { extern_id: id, .. } | Instr::GlobalAddr { global_id: id, .. } => id.hash(&mut h),
            Instr::StringAddr { str_id, .. } => str_id.hash(&mut h),
            _ => {}
        }
    }
    std::mem::discriminant(&b.term).hash(&mut h);
    h.finish()
}

/// Whether blocks `a` and `b` do the same: instruction for instruction, their values the same but
/// for those only the block itself reads, which may go by other names.
fn alike(f: &IrFn, a: BlockId, b: BlockId, own: &dyn Fn(VReg, BlockId) -> bool) -> bool {
    let code = |b: BlockId| f.blocks[b].instrs.iter().filter(|i| !i.is_mark());
    // What a value of the one is called in the other, once each has written it.
    let (mut to_b, mut to_a): (HashMap<VReg, VReg>, HashMap<VReg, VReg>) = (HashMap::default(), HashMap::default());
    let one_value = |to_b: &HashMap<VReg, VReg>, to_a: &HashMap<VReg, VReg>, x: VReg, y: VReg| match (to_b.get(&x), to_a.get(&y)) {
        (Some(&at_b), Some(&at_a)) => at_b == y && at_a == x,
        (None, None) => x == y,
        _ => false,
    };
    let bare = |i: &Instr| {
        let mut i = i.clone();
        remap_uses(&mut i, &|_| 0);
        remap_def_and_slot(&mut i, &|_| 0, 0);
        i
    };
    let mut rest = code(b);
    for x in code(a) {
        let Some(y) = rest.next() else { return false };
        // A float is the same by its bits: 0.0 and -0.0 are equal and are not one.
        let same = match (x, y) {
            (Instr::ConstFloat { val: p, .. }, Instr::ConstFloat { val: q, .. }) => p.to_bits() == q.to_bits(),
            _ => bare(x) == bare(y),
        };
        if !same {
            return false;
        }
        let (mut reads_x, mut reads_y) = (Vec::new(), Vec::new());
        for_each_use(x, |v| reads_x.push(v));
        for_each_use(y, |v| reads_y.push(v));
        if reads_x.len() != reads_y.len() || !reads_x.iter().zip(&reads_y).all(|(&p, &q)| one_value(&to_b, &to_a, p, q)) {
            return false;
        }
        match (instr_def_any(x), instr_def_any(y)) {
            (None, None) => {}
            (Some(p), Some(q)) if p == q || own(p, a) && own(q, b) && f.vreg_types[p] == f.vreg_types[q] => {
                // Either may have stood for another value before.
                if let Some(old) = to_b.insert(p, q) {
                    to_a.remove(&old);
                }
                if let Some(old) = to_a.insert(q, p)
                    && old != p
                {
                    to_b.remove(&old);
                }
            }
            _ => return false,
        }
    }
    if rest.next().is_some() {
        return false;
    }
    let (s, t) = (&f.blocks[a].term, &f.blocks[b].term);
    let ends_alike = match (s, t) {
        (Terminator::None, Terminator::None) => true,
        (Terminator::Jump(p), Terminator::Jump(q)) => p == q,
        (Terminator::Branch { then_bb: p, else_bb: q, .. }, Terminator::Branch { then_bb, else_bb, .. }) => p == then_bb && q == else_bb,
        (Terminator::Ret(p), Terminator::Ret(q)) => p.map(|r| r.1) == q.map(|r| r.1),
        (Terminator::TailCall { target: p, args: xs }, Terminator::TailCall { target: q, args: ys }) => {
            std::mem::discriminant(p) == std::mem::discriminant(q)
                && (matches!(p, crate::ir::TailTarget::Indirect(_)) || p == q)
                && xs.iter().map(|x| x.1).eq(ys.iter().map(|y| y.1))
        }
        _ => false,
    };
    let (mut reads_s, mut reads_t) = (Vec::new(), Vec::new());
    for_each_term_use(s, |v| reads_s.push(v));
    for_each_term_use(t, |v| reads_t.push(v));
    ends_alike && reads_s.len() == reads_t.len() && reads_s.iter().zip(&reads_t).all(|(&p, &q)| one_value(&to_b, &to_a, p, q))
}
