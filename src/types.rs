use std::fmt;

pub type StructId = usize;
/// A distinct type (`type Meters = distinct f64`): its number in `TypeTable::distincts`.
pub type DistinctId = usize;
/// `str`, the distinct type the language gives: one text, laid out as the `[]u8` it is made from.
pub const STR: DistinctId = 0;
pub type UnionId = usize;
pub type InterfaceId = usize;
pub type FnId = usize;
pub type ExternId = usize;
pub type GlobalId = usize;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    /// `*T`: a pointer to one `T`.
    Ptr(Box<Ty>),
    /// `^T`: a pointer to a `T` in a row of them, which brackets count along. Only the checker tells it
    /// from a `*T`: it is made one (`Ty::erased`) before anything is lowered.
    Row(Box<Ty>),
    /// `?T`: a `T` or nothing. `?*T` and `?fn` are the pointer, with null for nothing; any
    /// other is the value and then a byte that is 1 when there is one (`TypeTable::size_of`).
    Optional(Box<Ty>),
    Slice(Box<Ty>),
    Array { elem: Box<Ty>, len: usize },
    Struct(StructId),
    Union(UnionId),
    Interface(InterfaceId),
    ErrorUnion { ok: Box<Ty>, err: Box<Ty> },
    /// A function pointer: its parameters, result, calling convention, and whether it takes
    /// C variadic arguments after the listed ones (foreign conventions only).
    Fn { params: Vec<Ty>, ret: Box<Ty>, conv: crate::ast::CallConv, variadic: bool },
    /// A value given for a value generic parameter (`N` in `Ring[T, N: i64]`), held as its
    /// parameter's integer or `bool` type holds it. It appears only among type arguments and
    /// in the substitution that makes an instance; it is never the type of a value.
    Value(i64, Box<Ty>),
    /// `type Meters = distinct f64`: the base type's representation and operators, but not
    /// interchangeable with it or with another distinct type. Only the checker sees one: it is
    /// replaced by its base (`Ty::erased`) before anything is lowered.
    Distinct(DistinctId, Box<Ty>),
}

impl Ty {
    /// The type itself, or a distinct type's base: what decides how a value is held.
    pub fn base(&self) -> &Ty {
        match self {
            Ty::Distinct(_, base) => base.base(),
            other => other,
        }
    }

    /// The type with every distinct type in it replaced by its base, and every `^T` by a `*T`.
    pub fn erased(&self) -> Ty {
        match self {
            Ty::Distinct(_, base) => base.erased(),
            Ty::Ptr(t) | Ty::Row(t) => Ty::Ptr(Box::new(t.erased())),
            Ty::Optional(t) => Ty::Optional(Box::new(t.erased())),
            Ty::Slice(t) => Ty::Slice(Box::new(t.erased())),
            Ty::Array { elem, len } => Ty::Array { elem: Box::new(elem.erased()), len: *len },
            Ty::ErrorUnion { ok, err } => Ty::ErrorUnion { ok: Box::new(ok.erased()), err: Box::new(err.erased()) },
            Ty::Fn { params, ret, conv, variadic } => Ty::Fn {
                params: params.iter().map(Ty::erased).collect(),
                ret: Box::new(ret.erased()),
                conv: *conv,
                variadic: *variadic,
            },
            Ty::Value(v, t) => Ty::Value(*v, Box::new(t.erased())),
            other => other.clone(),
        }
    }

    /// Whether a type only the checker knows, a distinct one or a `^T`, appears anywhere in the type.
    pub fn has_checked_only(&self) -> bool {
        match self {
            Ty::Distinct(..) | Ty::Row(_) => true,
            Ty::Ptr(t) | Ty::Optional(t) | Ty::Slice(t) | Ty::Value(_, t) => t.has_checked_only(),
            Ty::Array { elem, .. } => elem.has_checked_only(),
            Ty::ErrorUnion { ok, err } => ok.has_checked_only() || err.has_checked_only(),
            Ty::Fn { params, ret, .. } => ret.has_checked_only() || params.iter().any(Ty::has_checked_only),
            _ => false,
        }
    }

    /// `str`: one text, where `[]u8` is a row of bytes. A distinct type like any other made from a
    /// slice, but for its literals.
    pub fn str_ty() -> Ty {
        Ty::Distinct(STR, Box::new(Ty::Slice(Box::new(Ty::U8))))
    }

    /// The items of a distinct type made from a slice: a run taken as one value, which is compared
    /// by its contents, and a piece of which is one too. `None` for any other type, a plain slice
    /// among them: that is a view of a row.
    pub fn run_of(&self) -> Option<&Ty> {
        match (self, self.base()) {
            (Ty::Distinct(..), Ty::Slice(item)) => Some(item),
            _ => None,
        }
    }

    /// Whether the type is held as bytes in a row with their length: a `str`, a `[]u8`, or a
    /// distinct type of either.
    pub fn is_byte_run(&self) -> bool {
        matches!(self.base(), Ty::Slice(item) if *item.base() == Ty::U8)
    }

    pub fn is_int(&self) -> bool {
        matches!(
            self.base(),
            Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 | Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64
        )
    }

    pub fn is_signed(&self) -> bool {
        matches!(self.base(), Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64)
    }

    pub fn is_float(&self) -> bool {
        matches!(self.base(), Ty::F32 | Ty::F64)
    }

    /// What the types of the language are called.
    pub const NAMES: [&'static str; 13] = ["void", "bool", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "str"];

    /// The type of the language called `name`, one of `NAMES`.
    pub fn named(name: &str) -> Option<Ty> {
        Some(match name {
            "void" => Ty::Void,
            "bool" => Ty::Bool,
            "i8" => Ty::I8,
            "i16" => Ty::I16,
            "i32" => Ty::I32,
            "i64" => Ty::I64,
            "u8" => Ty::U8,
            "u16" => Ty::U16,
            "u32" => Ty::U32,
            "u64" => Ty::U64,
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            "str" => Ty::str_ty(),
            _ => return None,
        })
    }

    pub fn is_numeric(&self) -> bool {
        self.is_int() || self.is_float()
    }

    /// A `void ! E`, which says only whether it failed.
    pub fn gives_nothing(&self) -> bool {
        matches!(self, Ty::ErrorUnion { ok, .. } if **ok == Ty::Void)
    }

    pub fn is_ptr(&self) -> bool {
        matches!(self.base(), Ty::Ptr(_) | Ty::Row(_))
    }

    /// A `?T` held as the pointer it may be, with null for nothing: `?*T` and `?fn`.
    pub fn is_optional_pointer(&self) -> bool {
        matches!(self.base(), Ty::Optional(inner) if matches!(inner.base(), Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. }))
    }

    pub fn is_scalar(&self) -> bool {
        matches!(
            self.base(),
            Ty::Bool
                | Ty::I8
                | Ty::I16
                | Ty::I32
                | Ty::I64
                | Ty::U8
                | Ty::U16
                | Ty::U32
                | Ty::U64
                | Ty::F32
                | Ty::F64
                | Ty::Ptr(_)
                | Ty::Row(_)
                | Ty::Fn { .. }
        ) || self.is_optional_pointer()
    }

    pub fn is_aggregate(&self) -> bool {
        (matches!(self.base(), Ty::Optional(_)) && !self.is_optional_pointer())
            || matches!(
            self.base(),
            Ty::Slice(_)
                | Ty::Array { .. }
                | Ty::Struct(_)
                | Ty::Union(_)
                | Ty::Interface(_)
                | Ty::ErrorUnion { .. }
        )
    }
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub ty: Ty,
    pub offset: usize,
    /// A bit field (`flags: u32:3`): its lowest bit within the unit of its type at `offset`,
    /// and its width.
    pub bits: Option<(u8, u8)>,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub id: StructId,
    pub overlay: bool,
    pub name: String,
    pub fields: Vec<StructField>,
    pub size: usize,
    pub align: usize,
    /// The N of its `align(N)`, which no `packed` around it lowers; 1 without one.
    pub asked_align: usize,
}

#[derive(Debug, Clone)]
pub struct UnionVariant {
    pub name: String,
    /// The text it was given where it is declared, a `char` for each byte.
    pub given: Option<String>,
    pub tag: i64,
    pub payload_tys: Vec<Ty>,
    pub payload_offsets: Vec<usize>,
}

impl UnionVariant {
    /// The text the variant is known by outside the program: what it was given, or its name.
    pub fn text(&self) -> String {
        self.given.clone().unwrap_or_else(|| self.name.bytes().map(char::from).collect())
    }
}

#[derive(Debug, Clone)]
pub struct UnionDef {
    pub id: UnionId,
    pub name: String,
    pub variants: Vec<UnionVariant>,
    pub size: usize,
    pub align: usize,
    /// The bytes of the tag, at the start, and whether it is read as a signed number (a
    /// choice whose written type is signed, or with a negative value).
    pub tag_bytes: usize,
    pub tag_signed: bool,
    /// Whether the integer type the values are held in is written (`type Kind: u32`), as a
    /// choice must be to cross into foreign code.
    pub tag_written: bool,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethodSig {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

#[derive(Debug, Clone)]
pub struct InterfaceDef {
    pub id: InterfaceId,
    pub name: String,
    pub methods: Vec<InterfaceMethodSig>,
}

#[derive(Debug, Clone, Default)]
pub struct TypeTable {
    pub structs: Vec<StructDef>,
    pub unions: Vec<UnionDef>,
    pub interfaces: Vec<InterfaceDef>,
    /// The name of the module that defines each record, by record number, as code imports it
    /// (`kit.ds.mpmc`); empty for a record no module names, such as a tuple's. Filled once
    /// checking is done.
    pub struct_modules: Vec<String>,
    /// The name of each distinct type, by its number.
    pub distincts: Vec<String>,
    /// The field types of each record, and the payload types of each choice's variants, as declared,
    /// distinct types and rows kept, for `type_info`'s descriptions: only of those that have any.
    /// Filled before the checker erases them from everything else.
    pub declared_fields: crate::quick::HashMap<StructId, Vec<Ty>>,
    pub declared_payloads: crate::quick::HashMap<(UnionId, usize), Vec<Ty>>,
}

/// The size of the tag that says which of `count` variants a tagged union holds: the
/// smallest of 1, 2 and 4 bytes that numbers them all. It sits at offset 0, before the payload.
pub fn tag_bytes_for(count: usize) -> usize {
    if count <= 1 << 8 {
        1
    } else if count <= 1 << 16 {
        2
    } else {
        4
    }
}

/// The tag of an error union says only whether it holds the `ok` value or the error.
const ERROR_TAG_BYTES: usize = 1;

pub fn align_up(offset: usize, align: usize) -> usize {
    if align <= 1 {
        return offset;
    }
    (offset + align - 1) & !(align - 1)
}

impl TypeTable {
    /// Whether a value of type `ty` is a `T ! E`, or has one inside it: not behind a pointer or in a
    /// slice, which are views of what is held elsewhere.
    pub fn holds_failure(&self, ty: &Ty) -> bool {
        match ty {
            Ty::ErrorUnion { .. } => true,
            Ty::Optional(t) | Ty::Distinct(_, t) | Ty::Value(_, t) => self.holds_failure(t),
            Ty::Array { elem, .. } => self.holds_failure(elem),
            Ty::Struct(id) => self.structs[*id].fields.iter().any(|f| self.holds_failure(&f.ty)),
            Ty::Union(id) => self.unions[*id].variants.iter().flat_map(|v| &v.payload_tys).any(|t| self.holds_failure(t)),
            _ => false,
        }
    }

    pub fn size_of(&self, ty: &Ty) -> usize {
        match ty {
            Ty::Void => 0,
            Ty::Bool | Ty::I8 | Ty::U8 => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Ptr(_) | Ty::Row(_) | Ty::Fn { .. } => 8,
            // The value, then a byte that says whether there is one.
            Ty::Optional(_) if ty.is_optional_pointer() => 8,
            Ty::Optional(inner) => align_up(self.size_of(inner) + 1, self.align_of(inner)),
            Ty::Slice(_) | Ty::Interface(_) => 16, // { ptr/data (8), len/vtable (8) }
            Ty::Array { elem, len } => self.size_of(elem) * len,
            // Never the type of a value.
            Ty::Value(..) => 0,
            Ty::Distinct(_, base) => self.size_of(base),
            Ty::Struct(id) => self.structs[*id].size,
            Ty::Union(id) => self.unions[*id].size,
            Ty::ErrorUnion { ok, err } => {
                // { tag at offset 0, then the payload, the larger of `ok` and `err` }
                let payload = self.size_of(ok).max(self.size_of(err));
                align_up(self.error_payload_offset(ty) + payload, self.align_of(ty))
            }
        }
    }

    /// Whether a `ty` holds numbers the processor works 32 bytes at a time, at a place where a copy made
    /// so reads and writes them whole: `[8]f32`, `[4]f64`, a record of them. A read is kept waiting by a
    /// write of part of it just before, so a copy goes by the size its parts are worked in, and by no
    /// larger one: 16 for `[4][4]f32` (PERFORMANCE.md, entry 128).
    pub fn worked_by_32(&self, ty: &Ty) -> bool {
        match ty.base() {
            Ty::Array { elem, len } if matches!(elem.base(), Ty::F32 | Ty::F64) => self.size_of(elem) * len >= 32,
            Ty::Array { elem, len } => *len > 0 && self.worked_by_32(elem),
            Ty::Struct(id) => self.structs[*id].fields.iter().any(|f| f.offset.is_multiple_of(32) && self.worked_by_32(&f.ty)),
            _ => false,
        }
    }

    /// Whether every byte of a `ty` is a byte of a number, an address or a `bool` in it, so that
    /// writing it writes all of them: no padding, and no value that may be there or not.
    pub fn is_filled(&self, ty: &Ty) -> bool {
        match ty.base() {
            Ty::Optional(_) => ty.is_optional_pointer(),
            Ty::Array { elem, .. } => self.is_filled(elem),
            Ty::Struct(id) => {
                let s = &self.structs[*id];
                !s.overlay
                    && s.fields.iter().map(|f| self.size_of(&f.ty)).sum::<usize>() == s.size
                    && s.fields.iter().all(|f| f.bits.is_none() && self.is_filled(&f.ty))
            }
            Ty::Void | Ty::Union(_) | Ty::ErrorUnion { .. } | Ty::Value(..) => false,
            _ => true,
        }
    }

    /// The size in bytes of the tag of a tagged union or error union, at offset 0.
    pub fn tag_size(&self, ty: &Ty) -> usize {
        match ty {
            Ty::Union(id) => self.unions[*id].tag_bytes,
            Ty::ErrorUnion { .. } => ERROR_TAG_BYTES,
            other => unreachable!("{other:?} has no tag"),
        }
    }

    /// The tag of a value of type `ty`, a choice or a result, whose bytes begin `bytes`.
    pub fn tag_of_bytes(&self, ty: &Ty, bytes: &[u8]) -> i64 {
        let size = self.tag_size(ty);
        let mut t = [0u8; 8];
        t[..size].copy_from_slice(&bytes[..size]);
        let v = i64::from_le_bytes(t);
        // A signed tag narrower than 8 bytes spreads its sign.
        let shift = if self.tag_signed(ty) { 64 - 8 * size as u32 } else { 0 };
        (v << shift) >> shift
    }

    /// Where the byte saying whether a `?T` that is not a pointer holds a value sits: right
    /// after the value.
    pub fn opt_flag_offset(&self, ty: &Ty) -> usize {
        match ty {
            Ty::Optional(inner) if !ty.is_optional_pointer() => self.size_of(inner),
            other => unreachable!("{other:?} has no flag"),
        }
    }

    /// The offset of an error union's payload, its `ok` value or its error.
    pub fn error_payload_offset(&self, ty: &Ty) -> usize {
        match ty {
            // The payload follows the tag, aligned as the larger of its two kinds needs.
            Ty::ErrorUnion { ok, err } => align_up(ERROR_TAG_BYTES, self.align_of(ok).max(self.align_of(err))),
            other => unreachable!("{other:?} is not an error union"),
        }
    }

    pub fn align_of(&self, ty: &Ty) -> usize {
        match ty {
            Ty::Void | Ty::Bool | Ty::I8 | Ty::U8 => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            Ty::I64
            | Ty::U64
            | Ty::F64
            | Ty::Ptr(_)
            | Ty::Row(_)
            | Ty::Fn { .. }
            | Ty::Slice(_)
            | Ty::Interface(_) => 8,
            Ty::ErrorUnion { ok, err } => self.align_of(ok).max(self.align_of(err)).max(ERROR_TAG_BYTES),
            Ty::Optional(inner) => self.align_of(inner),
            Ty::Array { elem, .. } => self.align_of(elem),
            Ty::Value(..) => 1,
            Ty::Distinct(_, base) => self.align_of(base),
            Ty::Struct(id) => self.structs[*id].align,
            Ty::Union(id) => self.unions[*id].align,
        }
    }

    /// The alignment that `align(N)` asks for a `ty`, by its own declaration or that of a
    /// record held in it: what a `packed` record around it keeps. 1 where none does.
    fn kept_align(&self, ty: &Ty) -> usize {
        match ty {
            Ty::ErrorUnion { ok, err } => self.kept_align(ok).max(self.kept_align(err)),
            Ty::Optional(inner) | Ty::Array { elem: inner, .. } | Ty::Distinct(_, inner) => self.kept_align(inner),
            Ty::Struct(id) => {
                let def = &self.structs[*id];
                def.fields.iter().map(|f| self.kept_align(&f.ty)).fold(def.asked_align, usize::max)
            }
            Ty::Union(id) => {
                let payloads = self.unions[*id].variants.iter().flat_map(|v| &v.payload_tys);
                payloads.map(|t| self.kept_align(t)).fold(1, usize::max)
            }
            _ => 1,
        }
    }

    pub fn compute_struct_layout(
        &self,
        fields: &[(String, Ty)],
        packed: bool,
    ) -> (Vec<StructField>, usize, usize) {
        self.compute_record_layout(fields, crate::ast::RecordLayout { pack: packed.then_some(1), overlay: false, align: None })
    }

    pub fn compute_record_layout(
        &self,
        fields: &[(String, Ty)],
        layout: crate::ast::RecordLayout,
    ) -> (Vec<StructField>, usize, usize) {
        let with_bits: Vec<(String, Ty, Option<u32>)> = fields.iter().map(|(n, t)| (n.clone(), t.clone(), None)).collect();
        self.compute_record_layout_bits(&with_bits, layout)
    }

    /// A record's layout, its bit fields placed as Microsoft's C compiler places them: a bit
    /// field shares the unit the previous one is in while their types have the same size and
    /// its bits fit, filling it from the lowest bit; otherwise it starts a new unit of its
    /// type, aligned as that type is (at most to `pack`). Any other field ends the unit. In an
    /// untagged union a bit field does not raise the alignment, as it does not in Microsoft's.
    pub fn compute_record_layout_bits(
        &self,
        fields: &[(String, Ty, Option<u32>)],
        layout: crate::ast::RecordLayout,
    ) -> (Vec<StructField>, usize, usize) {
        let mut extent = 0usize;
        let mut max_align = 1usize;
        let mut out = Vec::with_capacity(fields.len());
        // The unit being filled: its offset, its size in bytes and the bits used.
        let mut unit: Option<(usize, usize, u32)> = None;
        for (name, ty, bits) in fields {
            let a = match layout.pack {
                Some(n) => self.align_of(ty).min(n).max(self.kept_align(ty)),
                None => self.align_of(ty),
            };
            let s = self.size_of(ty);
            if bits.is_none() || !layout.overlay {
                max_align = max_align.max(a);
            }
            let (offset, field_bits) = match *bits {
                Some(w) if layout.overlay => (0, Some((0u8, w as u8))),
                Some(w) => match unit {
                    Some((at, size, used)) if size == s && used + w <= 8 * s as u32 => {
                        unit = Some((at, size, used + w));
                        (at, Some((used as u8, w as u8)))
                    }
                    _ => {
                        let at = align_up(extent, a);
                        unit = Some((at, s, w));
                        (at, Some((0u8, w as u8)))
                    }
                },
                None => {
                    unit = None;
                    (if layout.overlay { 0 } else { align_up(extent, a) }, None)
                }
            };
            out.push(StructField {
                name: name.clone(),
                ty: ty.clone(),
                offset,
                bits: field_bits,
            });
            extent = extent.max(offset + s);
        }
        // `align(N)` raises the record's alignment, and so its size, to at least N.
        let max_align = max_align.max(layout.align.unwrap_or(1));
        let total = align_up(extent, max_align).max(1);
        (out, total, max_align)
    }

    /// Whether the tag of the choice `ty` is read as a signed number.
    pub fn tag_signed(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Union(id) if self.unions[*id].tag_signed)
    }

    /// A choice's variants laid out after a tag of `tag_bytes`, variant `i` taking the value
    /// `tags[i]`.
    pub fn compute_union_layout(
        &self,
        variants: &[(String, Vec<Ty>)],
        tags: &[i64],
        tag_bytes: usize,
    ) -> (Vec<UnionVariant>, usize, usize) {
        let mut max_payload = 0usize;
        let mut max_align = tag_bytes;
        let mut out = Vec::with_capacity(variants.len());
        for (idx, (name, tys)) in variants.iter().enumerate() {
            let mut off = tag_bytes; // the tag is first
            let mut offsets = Vec::with_capacity(tys.len());
            for ty in tys {
                let a = self.align_of(ty);
                let s = self.size_of(ty);
                max_align = max_align.max(a);
                off = align_up(off, a);
                offsets.push(off);
                off += s;
            }
            max_payload = max_payload.max(off - tag_bytes);
            out.push(UnionVariant {
                name: name.clone(),
                given: None,
                tag: tags[idx],
                payload_tys: tys.clone(),
                payload_offsets: offsets,
            });
        }
        let total = align_up(tag_bytes + max_payload, max_align);
        (out, total, max_align)
    }

    pub fn display_ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Void => "void".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::I8 => "i8".to_string(),
            Ty::I16 => "i16".to_string(),
            Ty::I32 => "i32".to_string(),
            Ty::I64 => "i64".to_string(),
            Ty::U8 => "u8".to_string(),
            Ty::U16 => "u16".to_string(),
            Ty::U32 => "u32".to_string(),
            Ty::U64 => "u64".to_string(),
            Ty::F32 => "f32".to_string(),
            Ty::F64 => "f64".to_string(),
            Ty::Ptr(inner) => format!("*{}", self.display_ty(inner)),
            Ty::Row(inner) => format!("^{}", self.display_ty(inner)),
            Ty::Optional(inner) => format!("?{}", self.display_ty(inner)),
            Ty::Distinct(id, _) => self.distincts.get(*id).cloned().unwrap_or_else(|| "distinct".to_string()),
            Ty::Value(v, ty) if **ty == Ty::Bool => (*v != 0).to_string(),
            Ty::Value(v, ty) if **ty == Ty::U64 => (*v as u64).to_string(),
            Ty::Value(v, _) => v.to_string(),
            Ty::Slice(inner) => format!("[]{}", self.display_ty(inner)),
            Ty::Array { elem, len } => format!("[{len}]{}", self.display_ty(elem)),
            Ty::Struct(id) => self.structs[*id].name.clone(),
            Ty::Union(id) => self.unions[*id].name.clone(),
            Ty::Interface(id) => self.interfaces[*id].name.clone(),
            Ty::ErrorUnion { ok, err } => {
                format!("{} ! {}", self.display_ty(ok), self.display_ty(err))
            }
            Ty::Fn { params, ret, conv, variadic } => {
                let mut ps: Vec<String> = params.iter().map(|p| self.display_ty(p)).collect();
                if *variadic {
                    ps.push("...".to_string());
                }
                if **ret == Ty::Void {
                    format!("{}fn({})", conv.prefix(), ps.join(", "))
                } else {
                    format!("{}fn({}) -> {}", conv.prefix(), ps.join(", "), self.display_ty(ret))
                }
            }
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}
