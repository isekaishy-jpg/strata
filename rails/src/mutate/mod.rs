//! `mutate` (REFERENCE.md §12): whether the tests would notice a mistake. The tested file's own code is
//! changed slightly in the IR, through the compiler's one pass before code generation: a
//! comparison (`<` and `<=`, `>` and `>=`, `==` and `!=`), arithmetic (`+` and `-`, `*` to `+`), a
//! whole number one more, `||` and `&&` one for the other, a condition turned round. Every change is
//! built into one program behind a switch, the mutant the run is given (`std.testrun.mutant`, `strata test --mutant n`), and each point records which test
//! reaches it. The tests run once as written, through the test runner's protocol, giving each
//! test's time and the points it reaches; then each mutant runs against only the tests that reach
//! it, with a time limit a few times theirs. A mutant they all pass is one no test noticed: its file,
//! line and change are reported.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use strata::ast::BinaryOp;
use strata::driver::{BuildRequest, ExtraPass, Product};
use strata::ir::{Instr, IrGlobal, IrProgram, IrTy, MemSize, Terminator, VReg};

/// One place in the tested code changed one way.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub file: String,
    pub line: u32,
    pub function: String,
    pub change: String,
}

fn op_text(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        _ => "?",
    }
}

/// The change made to an operation, if it is one mutation testing changes.
fn changed(op: BinaryOp) -> Option<BinaryOp> {
    Some(match op {
        BinaryOp::Lt => BinaryOp::Le,
        BinaryOp::Le => BinaryOp::Lt,
        BinaryOp::Gt => BinaryOp::Ge,
        BinaryOp::Ge => BinaryOp::Gt,
        BinaryOp::Eq => BinaryOp::Ne,
        BinaryOp::Ne => BinaryOp::Eq,
        BinaryOp::Add => BinaryOp::Sub,
        BinaryOp::Sub => BinaryOp::Add,
        BinaryOp::Mul => BinaryOp::Add,
        _ => return None,
    })
}

/// Whether `line` writes the whole number `n` (or `-n`) in decimal, not as part of a name or a
/// longer number: `x + 16` shows 16, `w16` and `160` do not.
fn writes_number(line: &str, n: i64) -> bool {
    let want = n.unsigned_abs().to_string();
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.')) {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
            let more = i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'.');
            if !more && line[start..i].replace('_', "") == want {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// A path as compared: one kind of slash, one case, no `\\?\` before it.
pub(crate) fn norm(p: &str) -> String {
    let p = p.replace('/', "\\").to_ascii_lowercase();
    p.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(p)
}

/// The module number in a function's name (`m3_parse` is 3), if it has one.
fn module_of(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('m')?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !rest[digits.len()..].starts_with('_') {
        return None;
    }
    digits.parse().ok()
}

struct Emit<'a> {
    vregs: &'a mut Vec<IrTy>,
    out: Vec<Instr>,
}

impl Emit<'_> {
    fn reg(&mut self) -> VReg {
        self.vregs.push(IrTy::I64);
        self.vregs.len() - 1
    }
    fn int(&mut self, v: i64) -> VReg {
        let r = self.reg();
        self.out.push(Instr::ConstInt { dst: r, val: v });
        r
    }
    fn bin(&mut self, op: BinaryOp, l: VReg, r: VReg) -> VReg {
        let d = self.reg();
        self.out.push(Instr::BinOp { dst: d, op, lhs: l, rhs: r, ty: IrTy::I64, signed: false });
        d
    }
    /// 1 when the run is mutant `k`, else 0.
    fn is_on(&mut self, g: &Globals, k: i64) -> VReg {
        let ga = self.reg();
        self.out.push(Instr::GlobalAddr { dst: ga, global_id: g.mutant });
        let m = self.reg();
        self.out.push(Instr::Load { dst: m, addr: ga, size: MemSize::B8, signed: true });
        let kv = self.int(k);
        self.bin(BinaryOp::Eq, m, kv)
    }
    /// The same, and point `p` marked reached.
    fn switch(&mut self, g: &Globals, k: i64, p: i64) -> VReg {
        let on = self.is_on(g, k);
        let ra = self.reg();
        self.out.push(Instr::GlobalAddr { dst: ra, global_id: g.table });
        let at = self.reg();
        self.out.push(Instr::AddImm { dst: at, src: ra, imm: p });
        let one = self.int(1);
        self.out.push(Instr::Store { addr: at, val: one, size: MemSize::B1 });
        on
    }
}

struct Globals {
    mutant: usize,
    reached: usize,
    count: usize,
    table: usize,
}

/// A `--debug` check's own code in `f`: the values it decides with and the blocks whose branches
/// are its. From each branch to a block that stops the program, back through the comparisons, bit
/// operations and copies its condition is made from (not through `+`, `-` and `*`, the program's
/// arithmetic it checks), and through each branch whose arms, before the next statement starts,
/// set one of those values (the multiplication check chooses its answer so).
fn check_code(f: &strata::ir::IrFn, stops: &HashSet<usize>) -> (HashSet<VReg>, HashSet<usize>) {
    let index: HashMap<usize, usize> = f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
    let starts_statement = |id: usize| index.get(&id).is_some_and(|&i| matches!(f.blocks[i].instrs.first(), Some(Instr::Pos { .. })));
    let mut values: HashSet<VReg> = HashSet::new();
    let mut branches: HashSet<usize> = HashSet::new();
    for b in &f.blocks {
        if let Terminator::Branch { cond, then_bb, else_bb } = b.term
            && (stops.contains(&then_bb) || stops.contains(&else_bb))
        {
            values.insert(cond);
            branches.insert(b.id);
        }
    }
    loop {
        let before = (values.len(), branches.len());
        for b in &f.blocks {
            for ins in &b.instrs {
                match ins {
                    Instr::BinOp { dst, op, lhs, rhs, .. } if values.contains(dst) && !matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) => {
                        values.insert(*lhs);
                        values.insert(*rhs);
                    }
                    Instr::Copy { dst, src } if values.contains(dst) => {
                        values.insert(*src);
                    }
                    _ => {}
                }
            }
        }
        for b in &f.blocks {
            let Terminator::Branch { cond, then_bb, else_bb } = b.term else { continue };
            if branches.contains(&b.id) {
                continue;
            }
            let mut seen: HashSet<usize> = HashSet::new();
            let mut todo = vec![then_bb, else_bb];
            let mut sets = false;
            while let Some(id) = todo.pop() {
                if !seen.insert(id) || seen.len() > 16 || starts_statement(id) {
                    continue;
                }
                let Some(&i) = index.get(&id) else { continue };
                let blk = &f.blocks[i];
                if blk.instrs.iter().any(|ins| matches!(ins, Instr::Copy { dst, .. } if values.contains(dst))) {
                    sets = true;
                    break;
                }
                match blk.term {
                    Terminator::Jump(t) => todo.push(t),
                    Terminator::Branch { then_bb, else_bb, .. } => {
                        todo.push(then_bb);
                        todo.push(else_bb);
                    }
                    _ => {}
                }
            }
            if sets {
                branches.insert(b.id);
                values.insert(cond);
            }
        }
        if (values.len(), branches.len()) == before {
            return (values, branches);
        }
    }
}

/// Whether the program changes `op` as arithmetic, which a check has the operands and the result of.
fn is_arithmetic(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
}

/// The arithmetic each check of `f` is of, by the block whose branch stops the program: what the
/// branch's condition is made from, where that is a result and what it is the result of. A check
/// is written for the operation as it was, and one changed is no mistake it should stop at.
fn checked(f: &strata::ir::IrFn, stops: &HashSet<usize>) -> Vec<(usize, Vec<VReg>)> {
    let mut made_by: HashMap<VReg, Vec<&Instr>> = HashMap::new();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        if let Instr::BinOp { dst, .. } | Instr::Copy { dst, .. } = ins {
            made_by.entry(*dst).or_default().push(ins);
        }
    }
    let mut out = Vec::new();
    for b in &f.blocks {
        let Terminator::Branch { cond, then_bb, else_bb } = b.term else { continue };
        if !stops.contains(&then_bb) && !stops.contains(&else_bb) {
            continue;
        }
        let mut seen: HashSet<VReg> = HashSet::new();
        let mut todo = vec![cond];
        let mut results = Vec::new();
        while let Some(v) = todo.pop() {
            if !seen.insert(v) {
                continue;
            }
            for ins in made_by.get(&v).into_iter().flatten() {
                match ins {
                    Instr::BinOp { op, lhs, rhs, .. } if is_arithmetic(*op) => results.push((v, *lhs, *rhs)),
                    Instr::BinOp { lhs, rhs, .. } => todo.extend([*lhs, *rhs]),
                    Instr::Copy { src, .. } => todo.push(*src),
                    _ => {}
                }
            }
        }
        results.retain(|(_, l, r)| seen.contains(l) || seen.contains(r));
        if !results.is_empty() {
            out.push((b.id, results.into_iter().map(|r| r.0).collect()));
        }
    }
    out
}

/// The values something besides the checks reads, `checking` being the checks' own: a number that is
/// an operand of the program's is the program's, whatever check looks at it too.
fn read_by_the_program(f: &strata::ir::IrFn, checking: &HashSet<VReg>) -> HashSet<VReg> {
    let mut read = HashSet::new();
    for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
        let own = match ins {
            Instr::BinOp { dst, op, .. } => checking.contains(dst) && !is_arithmetic(*op),
            Instr::Copy { dst, .. } => checking.contains(dst),
            _ => false,
        };
        if !own {
            strata::codegen::emit::for_each_use(ins, |v| {
                read.insert(v);
            });
        }
    }
    read
}

/// The arithmetic the compiler made for `a[i]` and `a[lo..hi]` in `f` (BUG 260), recognised by its
/// shape: an index's `base + i * size`, the product by the element's size, a constant, and the sum
/// read only as an address; a slice's `start * size`, `base + that` and `end - start`. Each is the
/// compiler's whatever the line shows, so it is not changed. Arithmetic a program writes for an
/// address it reads at once, `p + i * 8`, has the same shape and is left too.
fn compiler_arith(f: &strata::ir::IrFn) -> HashSet<VReg> {
    let mut consts: HashSet<VReg> = HashSet::new();
    let mut defs: Vec<(VReg, BinaryOp, VReg, VReg)> = Vec::new();
    // Each value's reads: all of them, and those as an address.
    let mut reads: HashMap<VReg, (usize, usize)> = HashMap::new();
    for b in &f.blocks {
        for ins in &b.instrs {
            match ins {
                Instr::ConstInt { dst, .. } => {
                    consts.insert(*dst);
                }
                Instr::BinOp { dst, op, lhs, rhs, .. } => defs.push((*dst, *op, *lhs, *rhs)),
                _ => {}
            }
            strata::codegen::emit::for_each_use(ins, |v| reads.entry(v).or_default().0 += 1);
            let mut address = |v: VReg| reads.entry(v).or_default().1 += 1;
            match ins {
                Instr::Load { addr, .. } | Instr::Store { addr, .. } => address(*addr),
                Instr::MemCopy { dst, src, .. } => {
                    address(*dst);
                    address(*src);
                }
                Instr::MemZero { dst, .. } => address(*dst),
                Instr::AddImm { src, .. } => address(*src),
                _ => {}
            }
        }
        if let Terminator::Branch { cond, .. } = b.term {
            reads.entry(cond).or_default().0 += 1;
        }
    }
    let mut made = HashSet::new();
    for &(m, op, l, r) in &defs {
        if op != BinaryOp::Mul || !(consts.contains(&l) || consts.contains(&r)) {
            continue;
        }
        let (start, size) = if consts.contains(&r) { (l, r) } else { (r, l) };
        for &(a, aop, al, ar) in &defs {
            if aop != BinaryOp::Add || (al != m && ar != m) {
                continue;
            }
            let (all, as_address) = reads.get(&a).copied().unwrap_or_default();
            let length = defs.iter().find(|&&(_, sop, _, sr)| sop == BinaryOp::Sub && sr == start).map(|d| d.0);
            if all > 0 && all == as_address {
                made.extend([a, m, size]);
            } else if let Some(len) = length {
                made.extend([a, m, size, len]);
            }
        }
    }
    made
}

/// Where each block of `f` starts, as the last statement said before it: by the blocks every way to
/// it goes through, and not by the order they are kept in. A condition of several tests is several
/// blocks, and only the first says its line.
fn starts(f: &strata::ir::IrFn) -> Vec<(u32, u32)> {
    let above = strata::opt::immediate_dominators(f);
    let last = |b: usize| f.blocks[b].instrs.iter().rev().find_map(|i| if let Instr::Pos { file, line, .. } = i { Some((*file, *line)) } else { None });
    (0..f.blocks.len()).map(|b| std::iter::successors(above[b], |&b| above[b]).find_map(last).unwrap_or((u32::MAX, 0))).collect()
}

/// What `b`'s branch is of, as written and turned round, when it is the one of a `||` or `&&`: it
/// keeps the first test's answer, and goes on to the second or to where the answer is read. Turned
/// round it goes on where it would have stopped, which is what the other of the two does.
fn joins(f: &strata::ir::IrFn, b: usize) -> Option<(&'static str, &'static str)> {
    let Terminator::Branch { cond, then_bb, else_bb } = f.blocks[b].term else { return None };
    let kept = f.blocks[b].instrs.iter().find_map(|i| match i {
        Instr::Store { addr, val, size: MemSize::B8 } if *val == cond => Some(*addr),
        _ => None,
    })?;
    let slot = f.blocks[b].instrs.iter().find_map(|i| match i {
        Instr::SlotAddr { dst, slot } if *dst == kept => Some(*slot),
        _ => None,
    })?;
    let read_at = |id: usize| matches!(f.blocks[id].instrs.get(..2), Some([Instr::SlotAddr { dst, slot: s }, Instr::Load { addr, .. }]) if *s == slot && addr == dst);
    if read_at(then_bb) {
        Some(("||", "&&"))
    } else if read_at(else_bb) {
        Some(("&&", "||"))
    } else {
        None
    }
}

/// Put the mutation points into `ir`: every mutable operation and condition of `tested`'s own code
/// (not its tests', `std`'s or the kits'), recorded in `points`. The program sets up the table
/// each point marks when it starts.
pub fn pass(ir: &mut IrProgram, tested: &str, points: &Mutex<Vec<Point>>) {
    let find = |suffix: &str| ir.globals.iter().position(|g| g.name.ends_with(suffix));
    let Some(count) = find("_reached_count") else { return };
    let prefix = ir.globals[count].name.trim_end_matches("reached_count").to_string();
    let (Some(mutant), Some(reached)) = (ir.globals.iter().position(|g| g.name == format!("{prefix}mutant")), ir.globals.iter().position(|g| g.name == format!("{prefix}reached"))) else {
        return;
    };
    let Some(file_id) = ir.files.iter().position(|f| norm(f) == norm(tested)) else { return };
    // An operation is changed only where its line shows it: the address arithmetic, slice lengths
    // and loop steps the compiler makes for `a[i]`, `a[lo..hi]` or `loop i in 0..n` are its own,
    // and a change to them is not one a person could see in the source.
    let source: Vec<String> = std::fs::read_to_string(tested).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default();
    let shows = |line: u32, op: BinaryOp| source.get((line as usize).wrapping_sub(1)).is_some_and(|l| l.contains(op_text(op)));
    let shows_number = |line: u32, n: i64| source.get((line as usize).wrapping_sub(1)).is_some_and(|l| writes_number(l, n));
    let short = ir.files[file_id].rsplit(['/', '\\']).next().unwrap_or("").to_string();
    // The tested file's functions; its tests are the module after its own (REFERENCE.md §11).
    let in_file = |f: &strata::ir::IrFn| f.blocks.iter().flat_map(|b| &b.instrs).any(|i| matches!(i, Instr::Pos { file, .. } if *file as usize == file_id));
    let modules: Vec<u32> = ir.functions.iter().filter(|f| in_file(f)).filter_map(|f| module_of(&f.name)).collect();
    let tests_module = if modules.iter().collect::<std::collections::HashSet<_>>().len() > 1 { modules.iter().max().copied() } else { None };
    let table = ir.globals.len();
    let g = Globals { mutant, reached, count, table };
    // What a `--debug` check stops the program through: its code is the compiler's, not the
    // program's, and is not changed.
    let stop_fn = ir.trace_stop;
    let exits: HashSet<usize> = ir.externs.iter().filter(|e| e.name == "ExitProcess").map(|e| e.id).collect();
    let mut found: Vec<Point> = Vec::new();
    let mut keys: HashMap<(String, u32, String, u32), i64> = HashMap::new();
    for f in &mut ir.functions {
        if f.name.starts_with("__strata_test") || module_of(&f.name).is_some_and(|m| Some(m) == tests_module) {
            continue;
        }
        let stops: HashSet<usize> = f
            .blocks
            .iter()
            .filter(|b| {
                b.instrs.iter().any(|i| match i {
                    Instr::Call { fn_id, .. } => Some(*fn_id) == stop_fn,
                    Instr::CallExtern { extern_id, .. } => exits.contains(extern_id),
                    _ => false,
                })
            })
            .map(|b| b.id)
            .collect();
        let (checking, check_branches) = check_code(f, &stops);
        let made = compiler_arith(f);
        let checked = checked(f, &stops);
        let programs = read_by_the_program(f, &checking);
        // The mutant of each arithmetic operation changed, by its result.
        let mut mutant_of: HashMap<VReg, i64> = HashMap::new();
        let name = strata_name(&f.name);
        let mut nth: HashMap<(u32, String), u32> = HashMap::new();
        let starts = starts(f);
        let joined: Vec<_> = (0..f.blocks.len()).map(|b| joins(f, b)).collect();
        for (at, b) in f.blocks.iter_mut().enumerate() {
            let mut here = starts[at];
            let check = check_branches.contains(&b.id);
            // A block that stops the program is the check's own: what it passes is the compiler's.
            let stop = stops.contains(&b.id);
            let mut e = Emit { vregs: &mut f.vreg_types, out: Vec::with_capacity(b.instrs.len()) };
            for ins in std::mem::take(&mut b.instrs) {
                if let Instr::Pos { file, line, .. } = &ins {
                    here = (*file, *line);
                }
                let ours = here.0 as usize == file_id && !stop;
                match ins {
                    // The check's own comparisons are left; the arithmetic it checks is the program's.
                    Instr::BinOp { dst, op, lhs, rhs, ty: IrTy::I64, signed }
                        if ours && changed(op).is_some() && shows(here.1, op) && !made.contains(&dst) && (!checking.contains(&dst) || is_arithmetic(op)) =>
                    {
                        let alt = changed(op).unwrap();
                        let k = point_of(&mut found, &mut keys, &mut nth, Point { file: short.clone(), line: here.1, function: name.clone(), change: format!("`{}` became `{}`", op_text(op), op_text(alt)) });
                        if is_arithmetic(op) {
                            mutant_of.insert(dst, k);
                        }
                        let o = e.reg();
                        e.out.push(Instr::BinOp { dst: o, op, lhs, rhs, ty: IrTy::I64, signed });
                        let m = e.reg();
                        e.out.push(Instr::BinOp { dst: m, op: alt, lhs, rhs, ty: IrTy::I64, signed });
                        let on = e.switch(&g, k, k - 1);
                        // dst = on ? m : o, without a branch: o ^ ((o ^ m) & -on).
                        let zero = e.int(0);
                        let neg = e.bin(BinaryOp::Sub, zero, on);
                        let x = e.bin(BinaryOp::BitXor, o, m);
                        let y = e.bin(BinaryOp::BitAnd, x, neg);
                        e.out.push(Instr::BinOp { dst, op: BinaryOp::BitXor, lhs: o, rhs: y, ty: IrTy::I64, signed: false });
                    }
                    // A whole number the line writes, one more.
                    Instr::ConstInt { dst, val } if ours && (!checking.contains(&dst) || programs.contains(&dst)) && !made.contains(&dst) && val != i64::MAX && shows_number(here.1, val) => {
                        let k = point_of(&mut found, &mut keys, &mut nth, Point { file: short.clone(), line: here.1, function: name.clone(), change: format!("`{val}` became `{}`", val + 1) });
                        let o = e.int(val);
                        let on = e.switch(&g, k, k - 1);
                        // dst = o + on: the mutant's one more.
                        e.out.push(Instr::BinOp { dst, op: BinaryOp::Add, lhs: o, rhs: on, ty: IrTy::I64, signed: false });
                    }
                    other => e.out.push(other),
                }
            }
            // A condition of the tested code, turned round, or its `||` and `&&` one for the other.
            if let Terminator::Branch { cond, then_bb, else_bb } = b.term.clone()
                && here.0 as usize == file_id
                && !check
            {
                let change = joined[at].map_or("the condition was turned round".to_string(), |(was, now)| format!("`{was}` became `{now}`"));
                let k = point_of(&mut found, &mut keys, &mut nth, Point { file: short.clone(), line: here.1, function: name.clone(), change });
                let on = e.switch(&g, k, k - 1);
                let zero = e.int(0);
                let truth = e.bin(BinaryOp::Ne, cond, zero);
                let turned = e.bin(BinaryOp::BitXor, truth, on);
                b.term = Terminator::Branch { cond: turned, then_bb, else_bb };
            }
            b.instrs = e.out;
        }
        // The check of an operation says nothing while that is the one changed.
        for (id, results) in checked {
            let changed: Vec<i64> = results.iter().filter_map(|r| mutant_of.get(r).copied()).collect();
            let Some(b) = f.blocks.iter_mut().find(|b| b.id == id).filter(|_| !changed.is_empty()) else { continue };
            let Terminator::Branch { cond, then_bb, else_bb } = b.term else { continue };
            let mut e = Emit { vregs: &mut f.vreg_types, out: Vec::new() };
            let zero = e.int(0);
            let mut on = zero;
            for k in changed {
                let this = e.is_on(&g, k);
                on = e.bin(BinaryOp::BitOr, on, this);
            }
            let truth = e.bin(BinaryOp::Ne, cond, zero);
            let cond = if stops.contains(&then_bb) {
                let off = e.bin(BinaryOp::Eq, on, zero);
                e.bin(BinaryOp::BitAnd, truth, off)
            } else {
                e.bin(BinaryOp::BitOr, truth, on)
            };
            b.instrs.append(&mut e.out);
            b.term = Terminator::Branch { cond, then_bb, else_bb };
        }
    }
    if found.is_empty() {
        return;
    }
    // The table the points mark, one byte each, and the program pointing `testrun` at it first.
    let n = found.len();
    ir.globals.push(IrGlobal {
        id: table,
        name: "__rails_reached".to_string(),
        size: n.max(8),
        init_bytes: vec![0; n.max(8)],
        init_str: None,
        init_strs: Vec::new(),
        init_fns: Vec::new(),
        init_self: Vec::new(),
        read_only: false,
        align: 8,
        thread_local: false,
    });
    if let Some(entry) = ir.entry_fn
        && let Some(f) = ir.functions.iter_mut().find(|f| f.id == entry)
    {
        let mut e = Emit { vregs: &mut f.vreg_types, out: Vec::new() };
        let t = e.reg();
        e.out.push(Instr::GlobalAddr { dst: t, global_id: g.table });
        let r = e.reg();
        e.out.push(Instr::GlobalAddr { dst: r, global_id: g.reached });
        e.out.push(Instr::Store { addr: r, val: t, size: MemSize::B8 });
        let c = e.int(n as i64);
        let ca = e.reg();
        e.out.push(Instr::GlobalAddr { dst: ca, global_id: g.count });
        e.out.push(Instr::Store { addr: ca, val: c, size: MemSize::B8 });
        let start = std::mem::take(&mut e.out);
        let b0 = &mut f.blocks[0].instrs;
        b0.splice(0..0, start);
    }
    *points.lock().unwrap() = found;
}

/// A function's name as the program writes it: no module number, a method's type and name
/// joined by a dot, and a generic function's instance named as the function (`SlotMap.insert`).
fn strata_name(name: &str) -> String {
    let bare = match module_of(name) {
        Some(m) => &name[format!("m{m}_").len()..],
        None => name,
    };
    let bare = match bare.rfind("_mono") {
        Some(at) if at + 5 < bare.len() && bare[at + 5..].bytes().all(|c| c.is_ascii_digit()) => &bare[..at],
        _ => bare,
    };
    bare.replace("__", ".")
}

/// The mutant number of `p`, its point added if it is new. The instances of one generic function
/// share their points: the same change at the same place of the same function, counted in order
/// along it, is one mutant, switched in every instance at once and reached through any of them.
fn point_of(found: &mut Vec<Point>, keys: &mut HashMap<(String, u32, String, u32), i64>, nth: &mut HashMap<(u32, String), u32>, p: Point) -> i64 {
    let count = nth.entry((p.line, p.change.clone())).or_insert(0);
    let ordinal = *count;
    *count += 1;
    *keys.entry((p.function.clone(), p.line, p.change.clone(), ordinal)).or_insert_with(|| {
        found.push(p);
        found.len() as i64
    })
}

// ------------------------------------------------------------------ running the tests

/// What one test did in one run.
#[derive(Debug, Default, Clone)]
pub(crate) struct Result1 {
    pub(crate) passed: bool,
    /// It ended itself, neither passed nor failed (`testing.skip`).
    pub(crate) skipped: bool,
    pub(crate) time: Duration,
    pub(crate) reached: Vec<u64>,
}

/// Run `tests` of the program at `exe` through the runner's protocol, as mutant `mutant`, each
/// process given at most `limit`: each test's result, those that were not run when time ran out
/// counted as not passed.
pub(crate) fn run_tests(exe: &Path, files: &str, root: &Path, temp: &Path, tests: &[usize], isolated: &[bool], mutant: u64, limit: Duration) -> HashMap<usize, Result1> {
    let mut results: HashMap<usize, Result1> = HashMap::new();
    let mut queue: Vec<usize> = tests.to_vec();
    let started = Instant::now();
    while !queue.is_empty() {
        // An isolated test in a process of its own; the others together.
        let batch: Vec<usize> = if isolated[queue[0]] { vec![queue.remove(0)] } else {
            let (b, rest): (Vec<usize>, Vec<usize>) = queue.iter().partition(|t| !isolated[**t]);
            queue = rest;
            b
        };
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            for t in batch.iter().chain(queue.iter()) {
                results.entry(*t).or_default();
            }
            break;
        }
        let mut cmd = Command::new(exe);
        cmd.current_dir(root)
            .env("STRATA_TEST_RUNNER", "1")
            .env("STRATA_TEST_TEMP", temp)
            .env(strata::project::files::TOLD, files)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if mutant != 0 {
            cmd.env("STRATA_TEST_MUTANT", mutant.to_string());
        }
        let Ok(mut child) = cmd.spawn() else {
            for t in &batch {
                results.entry(*t).or_default();
            }
            continue;
        };
        let input: String = batch.iter().map(|t| format!("{t}\n")).collect();
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        let mut stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        });
        let t0 = Instant::now();
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            if t0.elapsed() > left {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let out = reader.join().unwrap_or_default();
        let total = t0.elapsed();
        // The marks: `T+i` a start, `Ri,j` the points it reached, `T=i` a pass, `S` and why a skip.
        let mut current: Option<usize> = None;
        let mut ran: Vec<usize> = Vec::new();
        for line in out.split(|b| *b == b'\n') {
            // After whatever the test wrote and did not end the line of.
            let Some(at) = line.iter().rposition(|b| *b == 2) else { continue };
            let text = String::from_utf8_lossy(&line[at + 1..]);
            if let Some(n) = text.strip_prefix("T+").and_then(|n| n.trim().parse::<usize>().ok()) {
                current = Some(n);
                ran.push(n);
                results.entry(n).or_default();
            } else if let Some(n) = text.strip_prefix("T=").and_then(|n| n.trim().parse::<usize>().ok()) {
                results.entry(n).or_default().passed = true;
            } else if text.starts_with('S')
                && let Some(t) = current
            {
                results.entry(t).or_default().skipped = true;
            } else if let Some(list) = text.strip_prefix('R')
                && let Some(t) = current
            {
                let r = results.entry(t).or_default();
                r.reached.extend(list.split(',').filter_map(|p| p.trim().parse::<u64>().ok()));
            }
        }
        // Each test's share of the process's time.
        for t in &ran {
            if let Some(r) = results.get_mut(t) {
                r.time = total / ran.len().max(1) as u32;
            }
        }
        // A test the process never reached (it stopped, or ran out of time) goes again, alone.
        for t in &batch {
            if !ran.contains(t) {
                if t0.elapsed() > left {
                    results.entry(*t).or_default();
                } else {
                    queue.push(*t);
                }
            }
        }
        if ran.is_empty() {
            // Nothing ran at all: count the batch as not passed rather than loop.
            for t in &batch {
                results.entry(*t).or_default();
            }
            queue.retain(|t| !batch.contains(t));
        }
    }
    results
}

/// The outcome of mutation testing a file.
pub struct Outcome {
    pub mutants: usize,
    /// Mutants no test reaches: no test could notice them.
    pub unreached: Vec<Point>,
    pub noticed: usize,
    /// Mutants every test that reaches them passes: the change went unnoticed.
    pub survived: Vec<(Point, Vec<String>)>,
    /// Tests that fail as the file is written, left out.
    pub failing: Vec<String>,
}

/// Mutation test `file`: build its test program with every mutant in it, run its tests once as
/// written and then each mutant against the tests that reach it.
pub fn run(file: &Path, only: Option<&str>) -> Result<Outcome, String> {
    let tested = strata::locate::identity(file).map_err(|e| format!("{}: {e}", file.display()))?.display().to_string();
    let points = Arc::new(Mutex::new(Vec::new()));
    let (p2, t2) = (Arc::clone(&points), tested.clone());
    // A `--debug` build: its IR keeps where each statement is, which the pass needs to find the
    // tested file's code and name each change's line.
    let request = BuildRequest {
        extra_pass: Some(ExtraPass { name: "rails mutate".to_string(), run: Arc::new(move |ir: &mut IrProgram| pass(ir, &t2, &p2)) }),
        ..crate::request_for(file, Product::Tests)?
    };
    let built = strata::driver::build(&request).map_err(|d| d.to_string())?;
    let bytes = built.bytes().ok_or("the test program was not made")?.to_vec();
    let temp: PathBuf = std::env::temp_dir().join(format!("strata_rails_mutate_{}", std::process::id()));
    std::fs::create_dir_all(&temp).map_err(|e| e.to_string())?;
    let exe = temp.join("mutants.exe");
    std::fs::write(&exe, &bytes).map_err(|e| e.to_string())?;
    let read: Vec<PathBuf> = built.inputs.files.iter().map(|f| f.0.clone()).collect();
    let files = strata::project::files::told(&exe, &request, &read)?;
    let here = std::env::current_dir().unwrap_or_default();
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_else(|| here.clone());
    let root = strata::project::Project::find(&folder).ok().flatten().map(|p| p.root).unwrap_or(here);
    let points = points.lock().unwrap().clone();
    let tests = &built.tests;
    // The tests that do not expect the program to stop, and match the name asked for.
    let chosen: Vec<usize> = (0..tests.len()).filter(|i| tests[*i].expects.is_none() && only.is_none_or(|w| tests[*i].name.contains(w))).collect();
    let isolated: Vec<bool> = tests.iter().map(|t| t.isolated).collect();
    let first = run_tests(&exe, &files, &root, &temp, &chosen, &isolated, 0, Duration::from_secs(600));
    // A test that skips itself here says nothing of any mutant.
    let chosen: Vec<usize> = chosen.into_iter().filter(|t| !first.get(t).is_some_and(|r| r.skipped)).collect();
    let failing: Vec<usize> = chosen.iter().copied().filter(|t| !first.get(t).is_some_and(|r| r.passed)).collect();
    let green: Vec<usize> = chosen.iter().copied().filter(|t| !failing.contains(t)).collect();
    let mut outcome = Outcome {
        mutants: points.len(),
        unreached: Vec::new(),
        noticed: 0,
        survived: Vec::new(),
        failing: failing.iter().map(|t| tests[*t].name.clone()).collect(),
    };
    for (p, point) in points.iter().enumerate() {
        let reaching: Vec<usize> = green.iter().copied().filter(|t| first[t].reached.contains(&(p as u64))).collect();
        if reaching.is_empty() {
            outcome.unreached.push(point.clone());
            continue;
        }
        // A few times their own time, and never less than a second.
        let normal: Duration = reaching.iter().map(|t| first[t].time).sum();
        let limit = (normal * 5).max(Duration::from_secs(1));
        let res = run_tests(&exe, &files, &root, &temp, &reaching, &isolated, p as u64 + 1, limit);
        if reaching.iter().all(|t| res.get(t).is_some_and(|r| r.passed)) {
            outcome.survived.push((point.clone(), reaching.iter().map(|t| tests[*t].name.clone()).collect()));
        } else {
            outcome.noticed += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&temp);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_function_is_named_as_the_program_writes_it() {
        assert_eq!(super::strata_name("m3_SlotMap__insert_mono257"), "SlotMap.insert");
        assert_eq!(super::strata_name("m3_live_mono269"), "live");
        assert_eq!(super::strata_name("m12_Handle__eq"), "Handle.eq");
        assert_eq!(super::strata_name("m2_mono_count"), "mono_count");
        assert_eq!(super::strata_name("main"), "main");
    }

    #[test]
    fn a_line_writes_a_number_only_as_a_whole() {
        assert!(super::writes_number("    if x + 16 > n {", 16));
        assert!(super::writes_number("let y = -3", -3));
        assert!(super::writes_number("const MAX = 65_536", 65536));
        assert!(!super::writes_number("let w16 = 160", 16));
        assert!(!super::writes_number("let f = 1.5", 1));
        assert!(!super::writes_number("let h = 0x10", 0));
        assert!(!super::writes_number("let n = 2u8", 2));
    }

    use super::*;

    #[test]
    fn each_operation_has_its_one_change() {
        assert_eq!(changed(BinaryOp::Lt), Some(BinaryOp::Le));
        assert_eq!(changed(BinaryOp::Mul), Some(BinaryOp::Add));
        assert_eq!(changed(BinaryOp::Div), None);
        assert_eq!(module_of("m12_parse"), Some(12));
        assert_eq!(module_of("main"), None);
        assert_eq!(strata_name("m3_Vec__push"), "Vec.push");
    }
}
