//! Built-in Intel-syntax x86_64 disassembler for Strata `.text` sections.
//! Decodes machine code emitted by `x86_64.rs` with function labels and symbol/IAT annotations.

use crate::quick::HashMap;

use crate::codegen::{CompiledObject, RelocKind};

const REGS64: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];
const REGS32: [&str; 16] = [
    "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "r8d", "r9d", "r10d", "r11d", "r12d",
    "r13d", "r14d", "r15d",
];
const REGS16: [&str; 16] = [
    "ax", "cx", "dx", "bx", "sp", "bp", "si", "di", "r8w", "r9w", "r10w", "r11w", "r12w", "r13w",
    "r14w", "r15w",
];
const REGS8: [&str; 16] = [
    "al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil", "r8b", "r9b", "r10b", "r11b", "r12b",
    "r13b", "r14b", "r15b",
];
const CC_NAMES: [&str; 16] = [
    "o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g",
];

pub fn disassemble_object(obj: &CompiledObject, text_rva: u32) -> String {
    let mut out = String::new();

    // Map text offset -> function name
    let mut fn_by_off: HashMap<usize, &str> = HashMap::default();
    for sym in &obj.fn_symbols {
        fn_by_off.insert(sym.offset, sym.name.as_str());
    }

    // Map relocation disp offset -> annotation string
    let mut reloc_note: HashMap<usize, String> = HashMap::default();
    for r in &obj.relocs {
        let note = match r.kind {
            RelocKind::CallExtern(eid) => {
                let e = &obj.externs[eid];
                format!("{}!{}", e.dll, e.name)
            }
            RelocKind::StringAddr(sid) => {
                let s = &obj.strings[sid];
                let preview: String = String::from_utf8_lossy(s).chars().take(28).collect();
                format!("str {:?}", preview)
            }
            RelocKind::GlobalAddr(gid) => format!("global {}", obj.globals[gid].name),
            RelocKind::Constant(id) => obj.constants.get(id).shown(),
            RelocKind::TlsIndex => "_tls_index".to_string(),
            RelocKind::TlsOffset(gid) => format!("thread-local {} (offset)", obj.globals[gid].name),
        };
        reloc_note.insert(r.offset, note);
    }

    let code = &obj.text;
    for sym in &obj.fn_symbols {
        out.push_str(&format!(
            "\n0x{:08X} <{}>:\n",
            text_rva + sym.offset as u32,
            sym.name
        ));
        let mut pos = sym.offset;
        let fn_end = (sym.offset + sym.size).min(code.len());
        // Jump tables sit after the code; they are data, not instructions.
        let end = sym.jump_tables.first().map_or(fn_end, |&(at, _)| at.min(fn_end));
        // Each statement's source position, where its code starts (`--debug` builds).
        let mut marks = sym.lines.iter().peekable();
        while pos < end {
            let start = pos;
            while let Some(m) = marks.next_if(|m| sym.offset + m.offset as usize <= start) {
                if m.line == 0 {
                    continue;
                }
                let file = obj.files.get(m.file as usize).map_or("?", String::as_str);
                let short = file.rsplit(['/', '\\']).next().unwrap_or(file);
                out.push_str(&format!("  ; {short}:{}:{}", m.line, m.col));
                // Code written in line says which line called for it.
                if let Some((file, line)) = m.called_from {
                    let file = obj.files.get(file as usize).map_or("?", String::as_str);
                    out.push_str(&format!(", in line at {}:{line}", file.rsplit(['/', '\\']).next().unwrap_or(file)));
                }
                out.push('\n');
            }
            let (mnemonic, next_pos, note_opt) =
                decode_one(code, pos, text_rva, &fn_by_off, &reloc_note);
            let len = (next_pos - start).max(1);
            let hex: Vec<String> = code[start..start + len]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect();
            let hex_str = hex.join(" ");
            if let Some(note) = note_opt {
                out.push_str(&format!(
                    "  {:08X}: {:<26} {:<32} ; {}\n",
                    text_rva + start as u32,
                    hex_str,
                    mnemonic,
                    note
                ));
            } else {
                out.push_str(&format!(
                    "  {:08X}: {:<26} {}\n",
                    text_rva + start as u32,
                    hex_str,
                    mnemonic
                ));
            }
            pos = start + len;
        }
        for &(base, entries) in &sym.jump_tables {
            out.push_str(&format!("  {:08X}: jump table, {} entries
", text_rva + base as u32, entries));
            for k in 0..entries {
                let at = base + 4 * k;
                let Some(bytes) = code.get(at..at + 4) else { break };
                let rel = i32::from_le_bytes(bytes.try_into().unwrap());
                let target = (base as i64 + rel as i64) as u32;
                let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
                out.push_str(&format!(
                    "  {:08X}: {:<26} {:<32} ; [{k}]
",
                    text_rva + at as u32,
                    hex.join(" "),
                    format!(".dd 0x{:08X}", text_rva + target)
                ));
            }
        }
    }
    out
}

/// The text of the one instruction `code` holds.
#[cfg(test)]
pub fn instruction_text(code: &[u8]) -> String {
    let (text, next, _) = decode_one(code, 0, 0, &HashMap::default(), &HashMap::default());
    assert_eq!(next, code.len(), "`{text}` is not the whole of {code:02X?}");
    text
}

fn decode_one(
    code: &[u8],
    mut pos: usize,
    text_rva: u32,
    fn_by_off: &HashMap<usize, &str>,
    reloc_note: &HashMap<usize, String>,
) -> (String, usize, Option<String>) {
    let mut lock = false;
    let mut p66 = false;
    let mut pf3 = false;
    let start = pos;
    let mut rex_w = false;
    let mut rex_r = false;
    let mut rex_x = false;
    let mut rex_b = false;

    // A segment prefix (FS or GS, as thread-local storage is reached: `gs:[0x58]`) comes before
    // REX and changes only the memory operand, so the rest is decoded and the segment named
    // before its `[` (BUG 275).
    if let Some(&seg @ (0x64 | 0x65)) = code.get(pos) {
        let name = if seg == 0x64 { "fs:" } else { "gs:" };
        let (text, next, note) = decode_one(code, pos + 1, text_rva, fn_by_off, reloc_note);
        let text = match text.find('[') {
            Some(at) => format!("{}{name}{}", &text[..at], &text[at..]),
            None => text,
        };
        return (text, next, note);
    }

    loop {
        if pos >= code.len() {
            return ("<eof>".to_string(), pos, None);
        }
        match code[pos] {
            0xF0 => {
                lock = true;
                pos += 1;
            }
            0x66 => {
                p66 = true;
                pos += 1;
            }
            0xF3 => {
                pf3 = true;
                pos += 1;
            }
            b if (0x40..=0x4F).contains(&b) => {
                rex_w = (b & 0x08) != 0;
                rex_r = (b & 0x04) != 0;
                rex_x = (b & 0x02) != 0;
                rex_b = (b & 0x01) != 0;
                pos += 1;
            }
            _ => break,
        }
    }

    let op = code[pos];
    pos += 1;
    let reg_name = |idx: usize, w: bool| -> &'static str {
        if w { REGS64[idx & 15] } else { REGS32[idx & 15] }
    };

    let prefix = if lock { "lock " } else { "" };

    if matches!(op, 0xC4 | 0xC5) {
        // The newer family, by the table the assembler writes it from.
        let note_at = std::cell::Cell::new(None);
        let operand = |at: usize, [r, x, b]: [bool; 3], general: Option<bool>| {
            let (reg, text, next, rip) = match general {
                Some(wide) => decode_modrm(code, x, at, r, b, wide, false, false),
                None => decode_modrm_xmm(code, x, at, r, b),
            };
            note_at.set(rip);
            (reg, text, next)
        };
        return match super::vex::decode(code, pos - 1, operand) {
            Some((text, next)) => (text, next, note_at.get().and_then(|o| reloc_note.get(&o).cloned())),
            None => (format!("db 0x{op:02X}"), pos, None),
        };
    }

    match op {
        0x90 if pf3 => return ("pause".to_string(), pos, None),
        0x90 => return ("nop".to_string(), pos, None),
        0xC3 => return ("ret".to_string(), pos, None),
        0xCC => return ("int3".to_string(), pos, None),
        0x99 if rex_w => return ("cqo".to_string(), pos, None),
        0x50..=0x57 => {
            let r = ((op - 0x50) as usize) | if rex_b { 8 } else { 0 };
            return (format!("push {}", REGS64[r]), pos, None);
        }
        0x58..=0x5F => {
            let r = ((op - 0x58) as usize) | if rex_b { 8 } else { 0 };
            return (format!("pop {}", REGS64[r]), pos, None);
        }
        0xB8..=0xBF => {
            let r = ((op - 0xB8) as usize) | if rex_b { 8 } else { 0 };
            if rex_w && pos + 8 <= code.len() {
                let imm = i64::from_le_bytes(code[pos..pos + 8].try_into().unwrap());
                return (format!("movabs {}, 0x{:X}", REGS64[r], imm), pos + 8, None);
            } else if pos + 4 <= code.len() {
                let imm = u32::from_le_bytes(code[pos..pos + 4].try_into().unwrap());
                return (format!("mov {}, 0x{:X}", REGS32[r], imm), pos + 4, None);
            }
        }
        0xE8 if pos + 4 <= code.len() => {
            let disp_off = pos;
            let rel = i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap());
            pos += 4;
            let target = (pos as i64 + rel as i64) as usize;
            let note = reloc_note
                .get(&disp_off)
                .cloned()
                .or_else(|| fn_by_off.get(&target).map(|n| format!("<{n}>")));
            return (
                format!("call 0x{:08X}", text_rva.wrapping_add(target as u32)),
                pos,
                note,
            );
        }
        // Jumps with a one-byte displacement, which the emitter uses when the target is near.
        0xEB if pos < code.len() => {
            let rel = code[pos] as i8;
            pos += 1;
            let target = (pos as i64 + rel as i64) as usize;
            return (format!("jmp 0x{:08X}", text_rva.wrapping_add(target as u32)), pos, None);
        }
        0x70..=0x7F if pos < code.len() => {
            let cc = CC_NAMES[(op - 0x70) as usize];
            let rel = code[pos] as i8;
            pos += 1;
            let target = (pos as i64 + rel as i64) as usize;
            return (format!("j{cc} 0x{:08X}", text_rva.wrapping_add(target as u32)), pos, None);
        }
        // `mov byte ptr [mem], imm8`
        0xC6 => {
            let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, true, false);
            pos = next;
            let imm = code.get(pos).copied().unwrap_or(0);
            return (format!("mov byte ptr {rm_str}, {imm}"), pos + 1, None);
        }
        // `mov word ptr [mem], imm16`
        0xC7 if p66 => {
            let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, false, false, true);
            pos = next;
            let imm = if pos + 2 <= code.len() { u16::from_le_bytes([code[pos], code[pos + 1]]) } else { 0 };
            return (format!("mov word ptr {rm_str}, {imm}"), pos + 2, None);
        }
        0xE9 if pos + 4 <= code.len() => {
            let disp_off = pos;
            let rel = i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap());
            pos += 4;
            let target = (pos as i64 + rel as i64) as usize;
            // Tail calls jump to the start of another function; name it like a call.
            let note = reloc_note
                .get(&disp_off)
                .cloned()
                .or_else(|| fn_by_off.get(&target).map(|n| format!("<{n}>")));
            return (
                format!("jmp 0x{:08X}", text_rva.wrapping_add(target as u32)),
                pos,
                note,
            );
        }
        0x88 | 0x89 | 0x8B | 0x8D | 0x63 | 0x01 | 0x29 | 0x21 | 0x09 | 0x31 | 0x39 | 0x85 | 0x86 | 0x87 | 0x03
        | 0x2B | 0x23 | 0x0B | 0x33 | 0x3B => {
            let modrm_byte = code.get(pos).copied().unwrap_or(0);
            let byte = matches!(op, 0x88 | 0x86);
            let (reg, rm_str, next, rip_disp_off) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, byte, p66);
            pos = next;
            let mut note = rip_disp_off.and_then(|o| reloc_note.get(&o).cloned());
            // A thread's own variable is so far into the thread's block: `[r10 + offset]`, the last four bytes.
            if note.is_none() && op == 0x8D {
                note = next.checked_sub(4).and_then(|o| reloc_note.get(&o).cloned());
            }
            // A function's address (a callback handed to foreign code, a function value) has
            // no relocation: the displacement is final. Name the function it reaches.
            if note.is_none()
                && op == 0x8D
                && let Some(o) = rip_disp_off.filter(|&o| o + 4 <= code.len())
            {
                let rel = i32::from_le_bytes(code[o..o + 4].try_into().unwrap());
                let target = (o as i64 + 4 + rel as i64) as usize;
                note = fn_by_off.get(&target).map(|n| format!("<{n}>"));
            }
            let r_s = if byte {
                REGS8[reg]
            } else if p66 {
                REGS16[reg]
            } else {
                reg_name(reg, rex_w)
            };
            let s = match op {
                0x88 => format!("mov byte ptr {rm_str}, {r_s}"),
                0x89 => format!("mov {rm_str}, {r_s}"),
                0x8B => format!("mov {r_s}, {rm_str}"),
                0x8D => format!("lea {r_s}, {rm_str}"),
                0x63 if (modrm_byte >> 6) == 3 => {
                    let rm = ((modrm_byte & 7) as usize) | if rex_b { 8 } else { 0 };
                    format!("movsxd {r_s}, {}", REGS32[rm])
                }
                0x63 => format!("movsxd {r_s}, dword ptr {rm_str}"),
                0x01 => format!("add {rm_str}, {r_s}"),
                0x29 => format!("sub {rm_str}, {r_s}"),
                0x21 => format!("and {rm_str}, {r_s}"),
                0x09 => format!("or {rm_str}, {r_s}"),
                0x31 => format!("xor {rm_str}, {r_s}"),
                0x39 => format!("cmp {rm_str}, {r_s}"),
                // The same operations into the register (BUG 275: `add rcx, gs:[0x58]`).
                0x03 => format!("add {r_s}, {rm_str}"),
                0x2B => format!("sub {r_s}, {rm_str}"),
                0x23 => format!("and {r_s}, {rm_str}"),
                0x0B => format!("or {r_s}, {rm_str}"),
                0x33 => format!("xor {r_s}, {rm_str}"),
                0x3B => format!("cmp {r_s}, {rm_str}"),
                0x85 => format!("test {rm_str}, {r_s}"),
                0x86 => format!("xchg byte ptr {rm_str}, {r_s}"),
                0x87 => format!("xchg {rm_str}, {r_s}"),
                _ => unreachable!(),
            };
            return (s, pos, note);
        }
        // A byte in memory compared with a constant.
        0x80 if code.get(pos).is_some_and(|m| (m >> 3) & 7 == 7 && m >> 6 != 3) => {
            let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, false, true, false);
            let imm = code.get(next).copied().unwrap_or(0);
            return (format!("cmp byte ptr {rm_str}, {imm}"), next + 1, None);
        }
        0x81 | 0x83 | 0xC7 => {
            let (ext, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, false, false);
            pos = next;
            let (imm, n2) = if op == 0x83 && pos < code.len() {
                (code[pos] as i8 as i32, pos + 1)
            } else if pos + 4 <= code.len() {
                (i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap()), pos + 4)
            } else {
                (0, pos)
            };
            pos = n2;
            let mnem = if op == 0xC7 {
                "mov"
            } else {
                match ext & 7 {
                    0 => "add",
                    1 => "or",
                    2 => "adc",
                    3 => "sbb",
                    4 => "and",
                    5 => "sub",
                    6 => "xor",
                    _ => "cmp",
                }
            };
            // A memory operand does not say its width; REX.W makes it 8 bytes, else 4.
            let width = match (rm_str.starts_with('['), rex_w) {
                (false, _) => "",
                (true, true) => "qword ptr ",
                (true, false) => "dword ptr ",
            };
            return (format!("{prefix}{mnem} {width}{rm_str}, {imm}"), pos, None);
        }
        0x69 | 0x6B => {
            let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
            pos = next;
            let (imm, n2) = if op == 0x6B && pos < code.len() {
                (code[pos] as i8 as i32, pos + 1)
            } else if pos + 4 <= code.len() {
                (i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap()), pos + 4)
            } else {
                (0, pos)
            };
            return (format!("imul {}, {rm_str}, {imm}", reg_name(reg, rex_w)), n2, None);
        }
        0xC1 | 0xD3 => {
            let (ext, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, false, false);
            pos = next;
            let mnem = match ext & 7 {
                0 => "rol",
                1 => "ror",
                4 => "shl",
                5 => "shr",
                7 => "sar",
                _ => "shift",
            };
            if op == 0xC1 && pos < code.len() {
                let sh = code[pos];
                return (format!("{mnem} {rm_str}, {sh}"), pos + 1, None);
            }
            return (format!("{mnem} {rm_str}, cl"), pos, None);
        }
        // `test` with a constant, a byte of it or four.
        0xF6 | 0xF7 if code.get(pos).is_some_and(|m| (m >> 3) & 7 == 0) => {
            let byte = op == 0xF6;
            let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, byte, false);
            let width = if byte { 1 } else { 4 };
            let mut imm = [0u8; 4];
            for (i, b) in code.iter().skip(next).take(width).enumerate() {
                imm[i] = *b;
            }
            return (format!("test {rm_str}, {}", i32::from_le_bytes(imm)), next + width, None);
        }
        0xF7 => {
            let (ext, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, false, false);
            let mnem = match ext & 7 {
                2 => "not",
                3 => "neg",
                4 => "mul",
                5 => "imul",
                6 => "div",
                7 => "idiv",
                _ => "grp3",
            };
            return (format!("{mnem} {rm_str}"), next, None);
        }
        0xFF => {
            let (ext, rm_str, next, rip_disp_off) =
                decode_modrm(code, rex_x, pos, false, rex_b, true, false, false);
            let note = rip_disp_off.and_then(|o| reloc_note.get(&o).cloned());
            let mnem = match ext & 7 {
                2 => "call",
                4 => "jmp",
                _ => "grp5",
            };
            return (format!("{mnem} {rm_str}"), next, note);
        }
        0x0F if pos < code.len() => {
            let op2 = code[pos];
            pos += 1;
            match op2 {
                0x80..=0x8F if pos + 4 <= code.len() => {
                    let cc = CC_NAMES[(op2 - 0x80) as usize];
                    let rel = i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap());
                    pos += 4;
                    let target = (pos as i64 + rel as i64) as usize;
                    return (
                        format!("j{cc} 0x{:08X}", text_rva.wrapping_add(target as u32)),
                        pos,
                        None,
                    );
                }
                // A `nop` of several bytes, with an operand that is not looked at.
                0x1F => {
                    let (_, _, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, rex_w, false, false);
                    return (format!("nop {}", next - start), next, None);
                }
                0xC8..=0xCF => return (format!("bswap {}", reg_name((op2 - 0xC8) as usize + if rex_b { 8 } else { 0 }, rex_w)), pos, None),
                0x90..=0x9F => {
                    let cc = CC_NAMES[(op2 - 0x90) as usize];
                    let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, false, true, false);
                    return (format!("set{cc} {rm_str}"), next, None);
                }
                0xAF => {
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
                    return (format!("imul {}, {rm_str}", reg_name(reg, rex_w)), next, None);
                }
                0xB6 | 0xBE | 0xB7 | 0xBF => {
                    let byte = matches!(op2, 0xB6 | 0xBE);
                    let from_reg = code.get(pos).is_some_and(|m| (m >> 6) == 3);
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, byte, !byte);
                    let mnem = if matches!(op2, 0xB6 | 0xB7) { "movzx" } else { "movsx" };
                    let src = if from_reg {
                        rm_str
                    } else {
                        format!("{} ptr {rm_str}", if byte { "byte" } else { "word" })
                    };
                    return (format!("{mnem} {}, {src}", reg_name(reg, rex_w)), next, None);
                }
                0xB8 if pf3 => {
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
                    return (format!("popcnt {}, {rm_str}", reg_name(reg, rex_w)), next, None);
                }
                0xBC | 0xBD if pf3 => {
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
                    let mnem = if op2 == 0xBC { "tzcnt" } else { "lzcnt" };
                    return (format!("{mnem} {}, {rm_str}", reg_name(reg, rex_w)), next, None);
                }
                0x40..=0x4F => {
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
                    return (format!("cmov{} {}, {rm_str}", CC_NAMES[(op2 - 0x40) as usize], reg_name(reg, rex_w)), next, None);
                }
                0xBC | 0xBD => {
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, false, false);
                    let mnem = if op2 == 0xBC { "bsf" } else { "bsr" };
                    return (format!("{mnem} {}, {rm_str}", reg_name(reg, rex_w)), next, None);
                }
                // The locked read-modify-writes, in their byte (C0, B0), word (66) and wider forms.
                0xC0 | 0xC1 | 0xB0 | 0xB1 => {
                    let byte = matches!(op2, 0xC0 | 0xB0);
                    let (reg, rm_str, next, _) = decode_modrm(code, rex_x, pos, rex_r, rex_b, rex_w, byte, p66);
                    let r_s = if byte {
                        REGS8[reg]
                    } else if p66 {
                        REGS16[reg]
                    } else {
                        reg_name(reg, rex_w)
                    };
                    let mnem = if matches!(op2, 0xC0 | 0xC1) { "xadd" } else { "cmpxchg" };
                    let size = if byte { "byte ptr " } else { "" };
                    return (format!("{prefix}{mnem} {size}{rm_str}, {r_s}"), next, None);
                }
                0xAE if code.get(pos) == Some(&0xF0) => return ("mfence".to_string(), pos + 1, None),
                // std.cpu's instructions.
                0xA2 => return ("cpuid".to_string(), pos, None),
                0x31 => return ("rdtsc".to_string(), pos, None),
                0x01 if code.get(pos) == Some(&0xD0) => return ("xgetbv".to_string(), pos + 1, None),
                0x18 if code.get(pos).is_some_and(|m| (m >> 3) & 7 == 1) => {
                    let (_, rm_str, next, _) = decode_modrm(code, rex_x, pos, false, rex_b, false, true, false);
                    return (format!("prefetcht0 {rm_str}"), next, None);
                }
                _ => {}
            }
        }
        _ => {}
    }
    (format!("db 0x{op:02X}"), pos, None)
}

/// Like `decode_modrm`, for instructions whose r/m operand is a vector register or memory.
fn decode_modrm_xmm(code: &[u8], x: bool, pos: usize, r: bool, b: bool) -> (usize, String, usize, Option<usize>) {
    match code.get(pos) {
        Some(&m) if (m >> 6) == 3 => {
            let reg = (((m >> 3) & 7) as usize) | if r { 8 } else { 0 };
            let rm = ((m & 7) as usize) | if b { 8 } else { 0 };
            (reg, format!("xmm{rm}"), pos + 1, None)
        }
        _ => decode_modrm(code, x, pos, r, b, true, false, false),
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_modrm(
    code: &[u8],
    rex_x: bool,
    mut pos: usize,
    rex_r: bool,
    rex_b: bool,
    rex_w: bool,
    is_byte: bool,
    is_word: bool,
) -> (usize, String, usize, Option<usize>) {
    if pos >= code.len() {
        return (0, "?".to_string(), pos, None);
    }
    let m = code[pos];
    pos += 1;
    let md = (m >> 6) & 3;
    let reg = (((m >> 3) & 7) as usize) | if rex_r { 8 } else { 0 };
    let rm_low = (m & 7) as usize;
    let rm = rm_low | if rex_b { 8 } else { 0 };

    if md == 3 {
        let name = if is_byte {
            REGS8[rm]
        } else if is_word {
            REGS16[rm]
        } else if rex_w {
            REGS64[rm]
        } else {
            REGS32[rm]
        };
        return (reg, name.to_string(), pos, None);
    }

    if md == 0 && rm_low == 5 {
        let disp_off = pos;
        let disp = if pos + 4 <= code.len() {
            i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap())
        } else {
            0
        };
        pos = (pos + 4).min(code.len());
        return (reg, format!("[rip + {disp}]"), pos, Some(disp_off));
    }

    // A SIB byte names the base, and an index register scaled by 1, 2, 4 or 8 unless the
    // index field is RSP's, which means none.
    let mut index_part = String::new();
    let base_name = if rm_low == 4 && pos < code.len() {
        let sib = code[pos];
        pos += 1;
        let base = ((sib & 7) as usize) | if rex_b { 8 } else { 0 };
        let index = (((sib >> 3) & 7) as usize) | if rex_x { 8 } else { 0 };
        if index != 4 {
            let scale = 1 << (sib >> 6);
            index_part = if scale == 1 {
                format!(" + {}", REGS64[index])
            } else {
                format!(" + {}*{scale}", REGS64[index])
            };
        }
        // A base field of RBP's with no displacement byte means no base at all: a 32-bit
        // displacement follows, absolute or from a segment's base (`gs:[0x58]`, BUG 275).
        if md == 0 && (sib & 7) == 5 {
            let disp = if pos + 4 <= code.len() {
                i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap())
            } else {
                0
            };
            pos = (pos + 4).min(code.len());
            let value = if disp < 0 { format!("-{:#x}", -(disp as i64)) } else { format!("{disp:#x}") };
            let index = index_part.trim_start_matches(" + ");
            let mem = if index.is_empty() { format!("[{value}]") } else { format!("[{index} + {value}]") };
            return (reg, mem, pos, None);
        }
        REGS64[base]
    } else {
        REGS64[rm]
    };
    let base_name = format!("{base_name}{index_part}");

    let mem = match md {
        0 => format!("[{base_name}]"),
        1 if pos < code.len() => {
            let d = code[pos] as i8;
            pos += 1;
            if d == 0 {
                format!("[{base_name}]")
            } else if d > 0 {
                format!("[{base_name} + {d}]")
            } else {
                format!("[{base_name} - {}]", -(d as i32))
            }
        }
        2 if pos + 4 <= code.len() => {
            let d = i32::from_le_bytes(code[pos..pos + 4].try_into().unwrap());
            pos += 4;
            if d >= 0 {
                format!("[{base_name} + {d}]")
            } else {
                format!("[{base_name} - {}]", -(d as i64))
            }
        }
        _ => format!("[{base_name}]"),
    };
    (reg, mem, pos, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::x86_64::{Asm, Mem, Reg};

    /// Decode `code` from the start, one instruction per line.
    fn decode_all(code: &[u8]) -> Vec<String> {
        let (fns, notes) = (HashMap::default(), HashMap::default());
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < code.len() {
            let (text, next, _) = decode_one(code, pos, 0x1000, &fns, &notes);
            out.push(text);
            pos = next;
        }
        out
    }

    #[test]
    fn a_function_address_is_named() {
        // `lea rcx, [rip - 16]` at offset 16 reaches offset 7, where `cb` starts; a
        // displacement that reaches no function start gets no name.
        let mut code = vec![0x90u8; 16];
        code.extend_from_slice(&[0x48, 0x8D, 0x0D, 0xF0, 0xFF, 0xFF, 0xFF]);
        code.extend_from_slice(&[0x48, 0x8D, 0x0D, 0x00, 0x00, 0x00, 0x00]);
        let fns: HashMap<usize, &str> = [(7usize, "cb")].into_iter().collect();
        let notes = HashMap::default();
        let (text, next, note) = decode_one(&code, 16, 0x1000, &fns, &notes);
        assert_eq!((text.as_str(), next, note.as_deref()), ("lea rcx, [rip + -16]", 23, Some("<cb>")));
        let (_, _, note) = decode_one(&code, 23, 0x1000, &fns, &notes);
        assert_eq!(note, None);
    }

    #[test]
    fn short_jumps_decode_with_their_targets() {
        // jmp +5 and je -2 (to itself), as the emitter shortens them.
        assert_eq!(decode_all(&[0xEB, 0x05]), ["jmp 0x00001007"]);
        assert_eq!(decode_all(&[0x74, 0xFE]), ["je 0x00001000"]);
        assert_eq!(decode_all(&[0x7F, 0x00]), ["jg 0x00001002"]);
    }

    #[test]
    fn segment_prefixes_and_operations_into_a_register_decode() {
        // BUG 275: thread-local storage is reached as `gs:[0x58]`, a SIB byte with neither base
        // nor index, and added into a register.
        assert_eq!(decode_all(&[0x65, 0x48, 0x03, 0x0C, 0x25, 0x58, 0, 0, 0]), ["add rcx, gs:[0x58]"]);
        assert_eq!(decode_all(&[0x64, 0x48, 0x8B, 0x04, 0x25, 0x30, 0, 0, 0]), ["mov rax, fs:[0x30]"]);
        assert_eq!(decode_all(&[0x48, 0x2B, 0xC1]), ["sub rax, rcx"]);
        // No base, an index scaled by 4.
        assert_eq!(decode_all(&[0x48, 0x33, 0x04, 0x8D, 0x10, 0, 0, 0]), ["xor rax, [rcx*4 + 0x10]"]);
    }

    #[test]
    fn index_registers_and_constant_stores_round_trip() {
        let mut asm = Asm::new();
        // RBP and R13 as a base need a displacement byte even when it is zero; R12 as a base
        // needs a SIB byte of its own; an index of R8 to R15 needs REX.X.
        asm.load64(Reg::Rax, Mem::indexed(Reg::Rbp, Reg::R13, 3, 0));
        asm.load64(Reg::Rdx, Mem::indexed(Reg::R12, Reg::Rcx, 0, 16));
        asm.store64(Mem::indexed(Reg::R13, Reg::R9, 2, -8), Reg::Rax);
        asm.load8_u(Reg::R9, Mem::indexed(Reg::Rcx, Reg::R10, 0, 0));
        asm.load64(Reg::Rbx, Mem::indexed(Reg::R9, Reg::R10, 3, 0x1234));
        asm.store_imm(Mem::indexed(Reg::Rcx, Reg::R8, 0, 0), 1, 1);
        asm.store_imm(Mem::at(Reg::Rbp, -16), 2, 513);
        asm.store_imm(Mem::at(Reg::Rbx, 8), 4, -5);
        asm.store_imm(Mem::at(Reg::R12, 0), 8, 7);
        assert_eq!(
            decode_all(&asm.code),
            [
                "mov rax, [rbp + r13*8]",
                "mov rdx, [r12 + rcx + 16]",
                "mov [r13 + r9*4 - 8], rax",
                "movzx r9, byte ptr [rcx + r10]",
                "mov rbx, [r9 + r10*8 + 4660]",
                "mov byte ptr [rcx + r8], 1",
                "mov word ptr [rbp - 16], 513",
                "mov dword ptr [rbx + 8], -5",
                "mov qword ptr [r12], 7",
            ]
        );
    }
}
