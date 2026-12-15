//! Descriptions of the types a debugger shows: what the PDB writer (`linker::pdb`) turns into
//! CodeView type records. Made while lowering to IR, where the type checker's types are known,
//! for the locals of a `--debug` build.

use crate::types::{Ty, TypeTable};
use std::collections::HashMap;

/// A type as a debugger sees it. Types refer to each other by their place in the table, and a
/// type always comes after the types it is made of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DebugType {
    Int { bytes: u8, signed: bool },
    Float { bytes: u8 },
    Bool,
    /// A pointer to the type at this place.
    Ptr(usize),
    Array { elem: usize, len: u64, bytes: u64 },
    /// A record: its name, size, and fields (name, offset, type).
    Record { name: String, bytes: u64, fields: Vec<(String, u64, usize)> },
    /// A record named before its definition, for a pointer inside the record to itself; a
    /// debugger finds the definition by the name.
    ForwardRecord { name: String },
    /// Anything else (a choice, an interface, a function), shown as its bytes.
    Opaque { bytes: u64 },
    /// A bit field: `length` bits from bit `position` of a unit of the type at this place.
    BitField { base: usize, length: u8, position: u8 },
}

/// A record field to describe: its name, offset, type, and bit position and width.
type FieldParts = (String, u64, Ty, Option<(u8, u8)>);

/// The table of descriptions, each made once.
#[derive(Debug, Default, Clone)]
pub struct DebugTypes {
    pub list: Vec<DebugType>,
    seen: HashMap<DebugType, usize>,
    by_ty: HashMap<Ty, usize>,
    /// Records whose fields are being described.
    open: std::collections::HashSet<Ty>,
    /// How many records bear each name, to tell apart those of different modules.
    name_counts: Option<HashMap<String, usize>>,
}

impl DebugTypes {
    /// A record's name, unique in the program: a debugger finds a record by its name, so one
    /// that another module's record shares is qualified by its module (`other.Node`).
    fn record_name(&mut self, types: &TypeTable, id: usize) -> String {
        let counts = self.name_counts.get_or_insert_with(|| {
            let mut c = HashMap::new();
            for s in &types.structs {
                *c.entry(s.name.clone()).or_insert(0) += 1;
            }
            c
        });
        let name = &types.structs[id].name;
        match types.struct_modules.get(id) {
            Some(m) if !m.is_empty() && counts.get(name).copied().unwrap_or(0) > 1 => format!("{m}.{name}"),
            _ => name.clone(),
        }
    }

    fn intern(&mut self, t: DebugType) -> usize {
        if let Some(&i) = self.seen.get(&t) {
            return i;
        }
        let i = self.list.len();
        self.list.push(t.clone());
        self.seen.insert(t, i);
        i
    }

    /// The place of `ty`'s description, made with what it refers to if not made yet.
    pub fn describe(&mut self, types: &TypeTable, ty: &Ty) -> usize {
        if let Some(&i) = self.by_ty.get(ty) {
            return i;
        }
        let t = match ty {
            Ty::I8 => DebugType::Int { bytes: 1, signed: true },
            Ty::I16 => DebugType::Int { bytes: 2, signed: true },
            Ty::I32 => DebugType::Int { bytes: 4, signed: true },
            Ty::I64 => DebugType::Int { bytes: 8, signed: true },
            Ty::U8 => DebugType::Int { bytes: 1, signed: false },
            Ty::U16 => DebugType::Int { bytes: 2, signed: false },
            Ty::U32 => DebugType::Int { bytes: 4, signed: false },
            Ty::U64 => DebugType::Int { bytes: 8, signed: false },
            Ty::F32 => DebugType::Float { bytes: 4 },
            Ty::F64 => DebugType::Float { bytes: 8 },
            Ty::Bool => DebugType::Bool,
            Ty::Ptr(inner) => {
                let e = self.describe(types, inner);
                DebugType::Ptr(e)
            }
            Ty::Array { elem, len } => {
                let e = self.describe(types, elem);
                DebugType::Array { elem: e, len: *len as u64, bytes: types.size_of(ty) as u64 }
            }
            // A slice is a pointer and a length.
            Ty::Slice(inner) => {
                let e = self.describe(types, inner);
                let p = self.intern(DebugType::Ptr(e));
                let n = self.describe(types, &Ty::I64);
                let name = if **inner == Ty::U8 { "str".to_string() } else { format!("[]{}", types.display_ty(inner)) };
                DebugType::Record { name, bytes: 16, fields: vec![("ptr".into(), 0, p), ("len".into(), 8, n)] }
            }
            // A record being described is referred to by name until it is done.
            Ty::Struct(id) if self.open.contains(ty) => {
                let name = self.record_name(types, *id);
                return self.intern(DebugType::ForwardRecord { name });
            }
            Ty::Struct(id) => {
                self.open.insert(ty.clone());
                let s = &types.structs[*id];
                let fields: Vec<FieldParts> =
                    s.fields.iter().map(|f| (f.name.clone(), f.offset as u64, f.ty.erased(), f.bits)).collect();
                let bytes = s.size as u64;
                let name = self.record_name(types, *id);
                let fields = fields
                    .into_iter()
                    .map(|(n, o, t, bits)| {
                        let at = self.describe(types, &t);
                        match bits {
                            Some((position, length)) => (n, o, self.intern(DebugType::BitField { base: at, length, position })),
                            None => (n, o, at),
                        }
                    })
                    .collect();
                self.open.remove(ty);
                DebugType::Record { name, bytes, fields }
            }
            // `?*T` and `?fn` are the pointer; any other `?T` its value and the flag after it.
            Ty::Optional(inner) if ty.is_optional_pointer() => return self.describe(types, inner),
            Ty::Optional(inner) => {
                let v = self.describe(types, inner);
                let has = self.describe(types, &Ty::Bool);
                DebugType::Record {
                    name: types.display_ty(ty),
                    bytes: types.size_of(ty) as u64,
                    fields: vec![("value".into(), 0, v), ("has".into(), types.opt_flag_offset(ty) as u64, has)],
                }
            }
            Ty::Void => DebugType::Opaque { bytes: 0 },
            _ => DebugType::Opaque { bytes: types.size_of(ty) as u64 },
        };
        let i = self.intern(t);
        self.by_ty.insert(ty.clone(), i);
        i
    }
}
