//! Patterns: what each form tests and binds, what a name in one means, and whether the arms of a
//! `match` cover every value and are each of use.
//!
//! A name standing alone where a value would stand is the one thing in a pattern that could be read
//! two ways, so it is never read in silence: a capitalised one is a variant or a constant or an
//! error, and a lower-case one that is also a constant in sight, or a variant of the type matched,
//! is an error too, which says to write it in backticks to compare with it.

use super::*;

/// A name a pattern binds.
#[derive(Debug, Clone)]
pub(super) struct Bound {
    pub name: String,
    pub ty: Ty,
    /// `&name`: a pointer to the part.
    pub view: bool,
    pub span: Span,
}

/// What a pattern is checked with, the same through all of it.
pub(super) struct PatternAt<'a> {
    pub mod_id: ModuleId,
    /// Where the arm or the statement is, for a part that does not say where it is.
    pub span: Span,
    pub ret_ty: &'a Ty,
    pub type_subst: &'a HashMap<String, Ty>,
}

/// What is matched by a pattern, or by a part of one.
struct Part<'a> {
    ty: &'a Ty,
    /// It has a place to point at, and is not a value a call gave.
    real: bool,
    /// The whole of what a `match` is on, where a name for a `?T` is a name for its value.
    top: bool,
}

/// What a name in a pattern stands for.
enum Meaning {
    Bind,
    Variant,
    Constant,
}

/// What to write for a variant that Rust or Swift has and nothing here is called.
fn elsewhere(name: &str) -> Option<String> {
    let said = match name {
        "Some" => "there is no `Some`: a `match` on a `?T` takes `null`, and a name or a pattern for the value, `null => ...  v => ...`",
        "None" => "there is no `None`: a `?T` that holds nothing is `null`",
        "Ok" => "a result that went well is `ok(v)`, in lower case",
        "Err" => "a result that is an error is `err(e)`, in lower case",
        _ => return None,
    };
    Some(said.to_string())
}

impl Sema<'_> {
    /// Check `pattern` against a value of type `ty`, and declare the names it binds in the innermost
    /// scope, `mutable` or not. `real` says the value has a place, `top` that it is what a `match`
    /// is on.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_pattern(
        &mut self,
        at: &PatternAt,
        pattern: &Pattern,
        ty: &Ty,
        (real, top, mutable): (bool, bool, bool),
        scopes: &mut Vec<HashMap<String, LocalVar>>,
    ) -> Result<TypedPattern, Diagnostic> {
        let mut names = Vec::new();
        let typed = self.pattern(at, pattern, Part { ty, real, top }, &mut names, scopes)?;
        let track = self.warns_in(at.mod_id) && at.type_subst.is_empty();
        for b in names {
            let ty = if b.view { Ty::Ptr(Box::new(b.ty)) } else { b.ty };
            let mut lv = if track { LocalVar::tracked(ty, mutable, b.span) } else { LocalVar::new(ty, mutable) };
            if top {
                lv.origin = Origin::Arm;
            }
            self.declare_local(scopes, b.name, lv);
        }
        Ok(typed)
    }

    fn pattern(
        &mut self,
        at: &PatternAt,
        pattern: &Pattern,
        part: Part,
        names: &mut Vec<Bound>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
    ) -> Result<TypedPattern, Diagnostic> {
        if crate::stack::nesting_too_deep() {
            return Err(self.err(at.mod_id, at.span, crate::stack::TOO_DEEP));
        }
        let (ty, m, span) = (part.ty, at.mod_id, pattern.span().unwrap_or(at.span));
        // What does not depend on the type: `_`, alternatives, and a name that binds.
        match pattern {
            Pattern::Wildcard => return Ok(TypedPattern::Wildcard),
            Pattern::Or(all) => return self.alternatives(at, all, part, names, scopes),
            Pattern::Named { path, args, .. } if path.len() == 1 && args.is_empty() => {
                match self.meaning(at, &path[0], ty, scopes, span)? {
                    Meaning::Bind => return self.bound(at, &path[0], span, part, false, names),
                    Meaning::Constant => {
                        let e = Expr { kind: ExprKind::Ident(path[0].clone()), span };
                        return self.constant_pattern(at, &e, ty, scopes);
                    }
                    Meaning::Variant => {}
                }
            }
            Pattern::View(name, _) => {
                if !part.real {
                    return Err(self.err(m, span, format!("`&{name}` points into what is matched, which has no place of its own here: put it in a `let` or a `var` first, or write `{name}` for a copy")));
                }
                return self.bound(at, name, span, part, true, names);
            }
            Pattern::Equal(name, _) => {
                if let Some(p) = self.equal_pattern(at, name, span, ty, scopes)? {
                    return Ok(p);
                }
            }
            _ => {}
        }
        match (ty.base(), pattern) {
            (Ty::Optional(_), Pattern::Null) => return Ok(TypedPattern::Null),
            (Ty::Optional(inner), _) => {
                let inner = Part { ty: inner, real: part.real, top: false };
                return Ok(TypedPattern::Some(Box::new(self.pattern(at, pattern, inner, names, scopes)?)));
            }
            (_, Pattern::Null) => return Err(self.err(m, span, format!("`null` matches a `?T`, not {}", self.types.display_ty(ty)))),
            // A pattern against a pointer is against what it points at.
            (Ty::Ptr(to), _) => {
                let to = Part { ty: to, real: true, top: false };
                return Ok(TypedPattern::Through(Box::new(self.pattern(at, pattern, to, names, scopes)?)));
            }
            _ => {}
        }
        match pattern {
            Pattern::Int(v, _) => {
                if !ty.is_int() {
                    return Err(self.err(m, span, self.wrong_kind("a whole number", ty)));
                }
                Ok(TypedPattern::Int(self.check_pattern_value(m, span, *v, ty)?))
            }
            Pattern::Range { start, end, .. } => {
                if !ty.is_int() {
                    return Err(self.err(m, span, self.wrong_kind("a range of whole numbers", ty)));
                }
                if start > end {
                    return Err(self.err(m, span, format!("invalid range pattern {start}..={end}: lower bound exceeds upper bound")));
                }
                // (One above the signed range is kept from here on as a `u64`'s bits.)
                let (start, end) = (self.check_pattern_value(m, span, *start, ty)?, self.check_pattern_value(m, span, *end, ty)?);
                Ok(TypedPattern::Range { start, end, unsigned: *ty.base() == Ty::U64 })
            }
            Pattern::Bool(b) => {
                if *ty.base() != Ty::Bool {
                    return Err(self.err(m, span, self.wrong_kind("`true` or `false`", ty)));
                }
                Ok(TypedPattern::Bool(*b))
            }
            Pattern::Text(text, _) => self.text_pattern(at, span, text, None, ty, names, scopes),
            Pattern::TextAnd { text, ends, rest, .. } => self.text_pattern(at, span, text, Some((*ends, rest)), ty, names, scopes),
            Pattern::Named { path, args, .. } => {
                if path.len() > 1
                    && let Some(e) = self.qualified_constant(at, path, args, ty, scopes, span)?
                {
                    return self.constant_pattern(at, &e, ty, scopes);
                }
                self.variant_pattern(at, path.last().unwrap(), args, part, span, names, scopes)
            }
            // Only a variant is left: a name in backticks for one written in lower case.
            Pattern::Equal(name, _) => self.variant_pattern(at, name, &[], part, span, names, scopes),
            Pattern::Ok(inner, _) => {
                let Ty::ErrorUnion { ok, .. } = ty.base() else {
                    return Err(self.err(m, span, format!("`ok(...)` matches a result, `T ! E`, not {}", self.types.display_ty(ty))));
                };
                let parts = match inner {
                    None if **ok == Ty::Void => Vec::new(),
                    None => return Err(self.err(m, span, format!("this result's `ok` carries a {}: write `ok(v)`, or `ok(_)`", self.types.display_ty(ok)))),
                    Some(_) if **ok == Ty::Void => return Err(self.err(m, span, "this result's `ok` carries nothing: write `ok()`")),
                    Some(p) => vec![self.payload(at, p, ty, ok, part.real, names, scopes)?],
                };
                Ok(TypedPattern::Variant { tag: 0, parts })
            }
            Pattern::Err(inner, _) => {
                let Ty::ErrorUnion { err, .. } = ty.base() else {
                    return Err(self.err(m, span, format!("`err(...)` matches a result, `T ! E`, not {}", self.types.display_ty(ty))));
                };
                Ok(TypedPattern::Variant { tag: 1, parts: vec![self.payload(at, inner, ty, err, part.real, names, scopes)?] })
            }
            Pattern::Tuple(items, _) => {
                let fields = match ty.base() {
                    Ty::Struct(sid) if self.types.structs[*sid].name.starts_with('(') => self.types.structs[*sid].fields.clone(),
                    Ty::Struct(sid) => {
                        let name = &self.types.structs[*sid].name;
                        return Err(self.err(m, span, format!("`{name}` is a record: its pattern is written as it is, `{name} {{ a, b }}`")));
                    }
                    _ => return Err(self.err(m, span, format!("cannot destructure non-tuple type {}", self.types.display_ty(ty)))),
                };
                if items.len() != fields.len() {
                    let (want, got) = (fields.len(), items.len());
                    return Err(self.err(m, span, format!("tuple destructuring expects {want} binding(s), got {got}")));
                }
                let mut parts = Vec::new();
                for (i, (p, f)) in items.iter().zip(&fields).enumerate() {
                    self.field_part(at, i, p, f, part.real, names, scopes, &mut parts)?;
                }
                Ok(TypedPattern::Parts(parts))
            }
            Pattern::Record { ty: written, fields, open } => self.record_pattern(at, written, fields, *open, part, names, scopes),
            Pattern::List { front, rest, back, .. } => self.list_pattern(at, (front, rest.as_ref(), back), part, span, names, scopes),
            Pattern::Wildcard | Pattern::Or(_) | Pattern::View(..) | Pattern::Null => unreachable!("handled above"),
        }
    }

    /// `plain`, and what it was that stands in the pattern's place where that says more.
    fn wrong_kind(&self, what: &str, ty: &Ty) -> String {
        format!("{what} does not match {}", self.types.display_ty(ty))
    }

    /// Bind `name` to a part, a copy of it or a pointer to it.
    fn bound(&mut self, at: &PatternAt, name: &str, span: Span, part: Part, view: bool, names: &mut Vec<Bound>) -> Result<TypedPattern, Diagnostic> {
        if names.iter().any(|b| b.name == name) {
            return Err(self.err(at.mod_id, span, format!("`{name}` is bound twice in one pattern")));
        }
        // In a `match` on a `?T` a name is a name for its value, `null` being the other case.
        let inner = match part.ty.base() {
            Ty::Optional(inner) if part.top => Some((**inner).clone()),
            _ => None,
        };
        let ty = inner.clone().unwrap_or(part.ty.clone());
        names.push(Bound { name: name.to_string(), ty: ty.clone(), view, span });
        let bind = TypedPattern::Bind(Binding { name: name.to_string(), ty: if view { Ty::Ptr(Box::new(ty)) } else { ty }, view });
        Ok(if inner.is_some() { TypedPattern::Some(Box::new(bind)) } else { bind })
    }

    fn alternatives(&mut self, at: &PatternAt, all: &[Pattern], part: Part, names: &mut Vec<Bound>, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPattern, Diagnostic> {
        let mut typed = Vec::with_capacity(all.len());
        let mut first: Option<Vec<Bound>> = None;
        for p in all {
            let mut here = Vec::new();
            typed.push(self.pattern(at, p, Part { ..part }, &mut here, scopes)?);
            here.sort_by(|a, b| a.name.cmp(&b.name));
            let Some(f) = &first else {
                first = Some(here);
                continue;
            };
            let span = p.span().unwrap_or(at.span);
            let odd = f.iter().find(|b| !here.iter().any(|h| h.name == b.name)).or_else(|| here.iter().find(|h| !f.iter().any(|b| b.name == h.name)));
            if let Some(b) = odd {
                return Err(self.err(at.mod_id, span, format!("alternatives bind the same names: `{}` is bound in one and not in another", b.name)));
            }
            for (a, b) in f.iter().zip(&here) {
                if a.ty != b.ty || a.view != b.view {
                    let shown = |x: &Bound| format!("{}{}", if x.view { "*" } else { "" }, self.types.display_ty(&x.ty));
                    return Err(self.err(at.mod_id, span, format!("alternatives bind a name at one type: `{}` is a {} in one and a {} in another", a.name, shown(a), shown(b))));
                }
            }
        }
        for b in first.unwrap_or_default() {
            if names.iter().any(|n| n.name == b.name) {
                return Err(self.err(at.mod_id, b.span, format!("`{}` is bound twice in one pattern", b.name)));
            }
            names.push(b);
        }
        Ok(TypedPattern::Or(typed))
    }

    // ------------------------------------------------------------ what a name means

    /// The choice a pattern against `ty` would name a variant of.
    fn choice_matched(&self, ty: &Ty) -> Option<UnionId> {
        match ty.base() {
            Ty::Union(uid) => Some(*uid),
            Ty::Optional(t) | Ty::Ptr(t) => self.choice_matched(t),
            _ => None,
        }
    }

    pub(super) fn has_variant(&self, ty: &Ty, name: &str) -> bool {
        self.choice_matched(ty).is_some_and(|u| self.types.unions[u].variants.iter().any(|v| v.name == name))
    }

    /// Whether `name`, written here, is a constant: a module's `let`, or a value given to a generic.
    fn constant_in_sight(&self, at: &PatternAt, name: &str, scopes: &[HashMap<String, LocalVar>]) -> bool {
        if Self::lookup_var(scopes, name).is_some() {
            return false;
        }
        matches!(at.type_subst.get(name), Some(Ty::Value(..)))
            || matches!(self.mod_envs[at.mod_id].symbols.get(name), Some(Symbol::Global(g, _)) if !self.globals[*g].mutable)
    }

    fn meaning(&self, at: &PatternAt, name: &str, ty: &Ty, scopes: &[HashMap<String, LocalVar>], span: Span) -> Result<Meaning, Diagnostic> {
        let (variant, constant) = (self.has_variant(ty, name), self.constant_in_sight(at, name, scopes));
        let error = |text: String| Err(self.err(at.mod_id, span, text));
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            if constant {
                return error(format!("`{name}` is a constant here, and a bare name in a pattern binds: write `` `{name}` `` to compare with it, or another name to bind"));
            }
            if variant {
                let choice = &self.types.unions[self.choice_matched(ty).unwrap()].name;
                return error(format!("`{name}` is a variant of `{choice}`, and a bare lower-case name in a pattern binds: write `{choice}.{name}` or `` `{name}` `` for the variant, or another name to bind"));
            }
            return Ok(Meaning::Bind);
        }
        match (variant, constant) {
            (true, true) => {
                let choice = &self.types.unions[self.choice_matched(ty).unwrap()].name;
                error(format!("`{name}` is a variant of `{choice}` and a constant here: write `{choice}.{name}` for the variant, or `` `{name}` `` for the constant"))
            }
            (true, false) => Ok(Meaning::Variant),
            (false, true) => Ok(Meaning::Constant),
            (false, false) => {
                if Self::lookup_var(scopes, name).is_some() {
                    return error(format!("a capitalised name in a pattern is a variant or a constant, and `{name}` is a variable: write `` `{name}` `` to compare with it"));
                }
                if let Some(said) = self.declared_below(at, name) {
                    return error(said);
                }
                if let Some(said) = elsewhere(name) {
                    return error(said);
                }
                if let Some(uid) = self.choice_matched(ty) {
                    let u = &self.types.unions[uid];
                    let hint = near_or_all(name, "variants", u.variants.iter().map(|v| v.name.as_str()));
                    return error(format!("unknown variant '{name}' for choice '{}'{hint}. A capitalised name in a pattern is a variant or a constant; one that binds begins in lower case", u.name));
                }
                let symbols = &self.mod_envs[at.mod_id].symbols;
                let consts = symbols.keys().map(|k| k.as_str()).filter(|k| matches!(symbols.get(k), Some(Symbol::Global(..))));
                let hint = did_you_mean(name, consts);
                error(format!("no constant is called `{name}`{hint}: a capitalised name in a pattern is a variant or a constant, and one that binds begins in lower case"))
            }
        }
    }

    /// `Btn.Left` or `keys.SPACE`: the constant it names, as an expression, or `None` for a variant
    /// of the type matched.
    fn qualified_constant(&mut self, at: &PatternAt, path: &[String], args: &[Pattern], ty: &Ty, scopes: &[HashMap<String, LocalVar>], span: Span) -> Result<Option<Expr>, Diagnostic> {
        let first = &path[0];
        if Self::lookup_var(scopes, first).is_some() {
            let shown = path.join(".");
            return Err(self.err(at.mod_id, span, format!("`{shown}` is read when the program runs: compare with it in a guard, `x if x == {shown} => ...`")));
        }
        // The type before the last name, if it is one.
        let prefix = &path[..path.len() - 1];
        let named = match prefix {
            [t] => at.type_subst.get(t).cloned().map(Symbol::Type).or_else(|| self.mod_envs[at.mod_id].symbols.get(t).cloned()),
            [module, t] => self.mod_envs[at.mod_id].imports.get(module).and_then(|&o| self.mod_envs[o].up_exports.get(t).cloned()),
            _ => None,
        };
        let choice = self.choice_matched(ty);
        match &named {
            Some(Symbol::Type(t)) if let Ty::Union(uid) = t.base() => {
                if choice == Some(*uid) {
                    return Ok(None);
                }
                let (is, wanted) = (self.types.unions[*uid].name.clone(), self.types.display_ty(ty));
                return Err(self.err(at.mod_id, span, format!("`{}` is a variant of `{is}`, and what is matched here is a {wanted}", path.join("."))));
            }
            // A generic choice is named without its types, as when a value of it is made.
            Some(Symbol::GenericType { mod_id: of, name }) if let Some(uid) = choice => {
                if self.is_made_from(&Ty::Union(uid), *of, name) {
                    return Ok(None);
                }
                return Err(self.err(at.mod_id, span, format!("`{}` is of the choice `{}`, and what is matched here is a {}", path.join("."), prefix.join("."), self.types.display_ty(ty))));
            }
            None if choice.is_some() && !self.mod_envs[at.mod_id].imports.contains_key(first) => {
                let hint = did_you_mean(first, self.names_here(at.mod_id));
                return Err(self.err(at.mod_id, span, format!("nothing here is called `{first}`{hint}")));
            }
            _ => {}
        }
        if !args.is_empty() {
            return Err(self.err(at.mod_id, span, format!("`{}` is no variant of {}", path.join("."), self.types.display_ty(ty))));
        }
        let mut e = Expr { kind: ExprKind::Ident(first.clone()), span };
        for name in &path[1..] {
            e = Expr { kind: ExprKind::Field { base: Box::new(e), name: name.clone() }, span };
        }
        Ok(Some(e))
    }

    // ------------------------------------------------------------ constants and values

    /// The pattern of the values equal to constant `e`.
    pub(super) fn constant_pattern(&mut self, at: &PatternAt, e: &Expr, ty: &Ty, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPattern, Diagnostic> {
        // A `?T` and a pointer are matched by a constant of what they hold.
        match ty.base() {
            Ty::Optional(inner) => return Ok(TypedPattern::Some(Box::new(self.constant_pattern(at, e, inner, scopes)?))),
            Ty::Ptr(to) => return Ok(TypedPattern::Through(Box::new(self.constant_pattern(at, e, to, scopes)?))),
            _ => {}
        }
        let shown = written(e).unwrap_or("this constant".to_string());
        let te = self.check_expr(at.mod_id, e, Some(ty), scopes, at.ret_ty, at.type_subst)?;
        if te.ty.is_float() {
            return Err(self.err(at.mod_id, e.span, format!("`{shown}` is a float, which is no pattern: being equal to one is seldom what is meant. Compare in a guard, `x if x == {shown} => ...`")));
        }
        if te.ty != *ty {
            let (is, wanted) = (self.types.display_ty(&te.ty), self.types.display_ty(ty));
            return Err(self.err(at.mod_id, e.span, format!("`{shown}` is a {is}, and what is matched here is a {wanted}")));
        }
        let value = self.constant_value(at.mod_id, &te, e.span, &format!("`{shown}`"))?;
        match self.value_pattern(at, &value, ty, scopes, e.span)? {
            Some(p) => Ok(p),
            // One that holds an address is compared when the program runs.
            None => self.held_equal(at, e.clone(), ty, scopes),
        }
    }

    /// The pattern of a value worked out when compiling; `None` for one with a part a pattern has no
    /// way to write.
    fn value_pattern(&mut self, at: &PatternAt, value: &crate::comptime::Value, ty: &Ty, scopes: &mut Vec<HashMap<String, LocalVar>>, span: Span) -> Result<Option<TypedPattern>, Diagnostic> {
        use crate::comptime::Value;
        let read = |s: &Self, t: &Ty, b: &[u8], at: usize| b.get(at..).and_then(|b| Value::read_from(&t.erased(), &s.types, b));
        let part = |index: usize, off: usize, ty: &Ty, pattern| TypedPart { index, off, ty: ty.clone(), bits: None, pattern };
        Ok(Some(match (value, ty.base()) {
            (Value::Int(v), Ty::Bool) => TypedPattern::Bool(*v != 0),
            (Value::Int(v), t) if t.is_int() => TypedPattern::Int(*v),
            (Value::Int(v), Ty::Union(_)) => TypedPattern::Variant { tag: *v, parts: Vec::new() },
            (Value::Str(text), _) => return self.text_pattern(at, span, text, None, ty, &mut Vec::new(), scopes).map(Some),
            (Value::Bytes(b), Ty::Struct(sid)) => {
                let fields = self.types.structs[*sid].fields.clone();
                if self.types.structs[*sid].overlay || fields.iter().any(|f| f.bits.is_some()) {
                    return Ok(None);
                }
                let mut parts = Vec::new();
                for (i, f) in fields.iter().enumerate() {
                    let Some(v) = read(self, &f.ty, b, f.offset) else { return Ok(None) };
                    let Some(p) = self.value_pattern(at, &v, &f.ty, scopes, span)? else { return Ok(None) };
                    parts.push(part(i, f.offset, &f.ty, p));
                }
                TypedPattern::Parts(parts)
            }
            (Value::Bytes(b), Ty::Array { elem, len }) => {
                let size = self.types.size_of(elem);
                let mut items = Vec::new();
                for i in 0..*len {
                    let Some(v) = read(self, elem, b, i * size) else { return Ok(None) };
                    let Some(p) = self.value_pattern(at, &v, elem, scopes, span)? else { return Ok(None) };
                    items.push(p);
                }
                TypedPattern::List(Box::new(TypedList { elem: (**elem).clone(), len: Some(*len), front: items, back: Vec::new(), rest: None }))
            }
            (Value::Bytes(b), Ty::Union(uid)) => {
                let tag = self.types.tag_of_bytes(&Ty::Union(*uid), b);
                let Some(v) = self.types.unions[*uid].variants.iter().find(|v| v.tag == tag).cloned() else { return Ok(None) };
                let mut parts = Vec::new();
                for (i, (t, &off)) in v.payload_tys.iter().zip(&v.payload_offsets).enumerate() {
                    let Some(x) = read(self, t, b, off) else { return Ok(None) };
                    let Some(p) = self.value_pattern(at, &x, t, scopes, span)? else { return Ok(None) };
                    parts.push(part(i, off, t, p));
                }
                TypedPattern::Variant { tag, parts }
            }
            (Value::Float(_), _) => {
                return Err(self.err(at.mod_id, span, "a constant with a float in it is no pattern: being equal to one is seldom what is meant. Compare in a guard, `x if x == ... => ...`"));
            }
            _ => return Ok(None),
        }))
    }

    /// What to say of a name that the file declares further down.
    fn declared_below(&self, at: &PatternAt, name: &str) -> Option<String> {
        let here = &self.mod_envs[at.mod_id];
        let line = here.all_declared_names.get(name).filter(|_| here.symbols.get(name).is_none())?;
        Some(format!("`{name}` is declared at line {line}, below this use; Strata reads a file from the top, so move it above"))
    }

    /// `` `name` ``: what is equal to the value `name` has. `None` where it can only be a variant.
    fn equal_pattern(&mut self, at: &PatternAt, name: &str, span: Span, ty: &Ty, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<Option<TypedPattern>, Diagnostic> {
        let e = Expr { kind: ExprKind::Ident(name.to_string()), span };
        if self.constant_in_sight(at, name, scopes) {
            return self.constant_pattern(at, &e, ty, scopes).map(Some);
        }
        let local = Self::lookup_var(scopes, name).is_some();
        if !local && !matches!(self.mod_envs[at.mod_id].symbols.get(name), Some(Symbol::Global(..))) {
            if self.has_variant(ty, name) {
                // Down to the choice itself, and `None` there.
                return Ok(match ty.base() {
                    Ty::Optional(inner) => self.equal_pattern(at, name, span, &inner.clone(), scopes)?.map(|p| TypedPattern::Some(Box::new(p))),
                    _ => None,
                });
            }
            if let Some(said) = self.declared_below(at, name) {
                return Err(self.err(at.mod_id, span, said));
            }
            let hint = did_you_mean(name, scopes.iter().flat_map(|s| s.keys().map(|k| k.as_str())).chain(self.mod_envs[at.mod_id].symbols.keys().map(|k| k.as_str())));
            return Err(self.err(at.mod_id, span, format!("nothing here is called `{name}`{hint}; a name in backticks is compared with, and one without them binds")));
        }
        // Of its own type: a `T` is not made a `?T`, but compared with what the `?T` holds.
        let given = self.check_expr(at.mod_id, &e, None, scopes, at.ret_ty, at.type_subst)?;
        if given.ty.is_float() {
            return Err(self.err(at.mod_id, span, format!("`{name}` is a float, which is no pattern: being equal to one is seldom what is meant. Compare in a guard, `x if x == {name} => ...`")));
        }
        if given.ty != *ty {
            return Ok(Some(match ty.base() {
                Ty::Optional(inner) => TypedPattern::Some(Box::new(self.equal_pattern(at, name, span, &inner.clone(), scopes)?.expect("a variable is no variant"))),
                Ty::Ptr(to) => TypedPattern::Through(Box::new(self.equal_pattern(at, name, span, &to.clone(), scopes)?.expect("a variable is no variant"))),
                _ => {
                    let (is, wanted) = (self.types.display_ty(&given.ty), self.types.display_ty(ty));
                    return Err(self.err(at.mod_id, span, format!("`{name}` is a {is}, and what is matched here is a {wanted}")));
                }
            }));
        }
        self.held_equal(at, e, ty, scopes).map(Some)
    }

    /// Check `make`'s expressions with the part matched under a name of its own.
    fn held<T>(
        &mut self,
        ty: &Ty,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
        make: impl FnOnce(&mut Self, Expr, &mut Vec<HashMap<String, LocalVar>>) -> Result<T, Diagnostic>,
        span: Span,
    ) -> Result<(String, T), Diagnostic> {
        let name = self.equality_temp();
        scopes.push(HashMap::from_iter([(name.clone(), LocalVar::new(ty.clone(), false))]));
        let made = make(self, Expr { kind: ExprKind::Ident(name.clone()), span }, scopes);
        scopes.pop();
        Ok((name, made?))
    }

    fn held_equal(&mut self, at: &PatternAt, with: Expr, ty: &Ty, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPattern, Diagnostic> {
        let span = with.span;
        let (name, test) = self.held(
            ty,
            scopes,
            |s, part, scopes| {
                let e = Expr { kind: ExprKind::Binary { op: BinaryOp::Eq, wrapping: false, left: Box::new(part), right: Box::new(with) }, span };
                s.check_expr(at.mod_id, &e, Some(&Ty::Bool), scopes, at.ret_ty, at.type_subst)
            },
            span,
        )?;
        Ok(TypedPattern::Held(Box::new(Held { name, ty: ty.clone(), test, text: None, rest: None })))
    }

    // ------------------------------------------------------------ text

    #[allow(clippy::too_many_arguments)]
    fn text_pattern(
        &mut self,
        at: &PatternAt,
        span: Span,
        text: &str,
        rest: Option<(bool, &Rest)>,
        ty: &Ty,
        names: &mut Vec<Bound>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
    ) -> Result<TypedPattern, Diagnostic> {
        if *ty != Ty::str_ty() {
            let help = match ty.base() {
                Ty::Slice(item) if **item == Ty::U8 => "; bytes are taken for a text with `as str`",
                _ => "",
            };
            return Err(self.err(at.mod_id, span, format!("a text matches a str, not {}{help}", self.types.display_ty(ty))));
        }
        let ex = |kind: ExprKind| Expr { kind, span };
        let len = text.chars().count() as i64;
        let ends = rest.is_some_and(|r| r.0);
        if let Some((true, Rest { kind: RestKind::Row(name), span })) = rest {
            return Err(self.err(at.mod_id, *span, format!("a row has no end, so `^{name}` cannot stand before a text: write `..{name}`")));
        }
        let (name, (test, left)) = self.held(
            ty,
            scopes,
            |s, part, scopes| {
                let part = || Box::new(part.clone());
                let count = || ex(ExprKind::Field { base: part(), name: "len".to_string() });
                let number = |n: i64| ex(ExprKind::Int(n));
                let binary = |op, a: Expr, b: Expr| ex(ExprKind::Binary { op, wrapping: false, left: Box::new(a), right: Box::new(b) });
                // Where the text begins and ends in what is matched.
                let from = if ends { binary(BinaryOp::Sub, count(), number(len)) } else { number(0) };
                let to = if ends { None } else { Some(Box::new(number(len))) };
                let whole = ex(ExprKind::Str(text.to_string()));
                let test = if rest.is_none() {
                    binary(BinaryOp::Eq, *part(), whole)
                } else {
                    let piece = ex(ExprKind::SliceExpr { base: part(), start: Some(Box::new(from.clone())), end: to });
                    binary(BinaryOp::And, binary(BinaryOp::Ge, count(), number(len)), binary(BinaryOp::Eq, piece, whole))
                };
                let test = s.check_expr(at.mod_id, &test, Some(&Ty::Bool), scopes, at.ret_ty, at.type_subst)?;
                let after = ExprKind::SliceExpr { base: part(), start: if ends { None } else { Some(Box::new(number(len))) }, end: if ends { Some(Box::new(from)) } else { None } };
                let left = match rest.map(|r| (&r.1.kind, r.1.span)) {
                    None | Some((RestKind::Skipped, _)) => None,
                    Some((RestKind::Slice(n), at)) => Some((n, at, ex(after))),
                    Some((RestKind::Row(n), at)) => Some((n, at, ex(ExprKind::RowAt(Box::new(ex(after)))))),
                };
                let left = match left {
                    Some((n, sp, e)) => Some((n.clone(), sp, s.check_expr(at.mod_id, &e, None, scopes, at.ret_ty, at.type_subst)?)),
                    None => None,
                };
                Ok((test, left))
            },
            span,
        )?;
        let rest_bound = match left {
            Some((n, sp, value)) => {
                self.rest_name(at, &n, sp, &value.ty, names, scopes)?;
                Some((Binding { name: n, ty: value.ty.clone(), view: false }, value))
            }
            None => None,
        };
        let kind = match rest {
            None => TextAt::Whole,
            Some((false, _)) => TextAt::Start,
            Some((true, _)) => TextAt::End,
        };
        Ok(TypedPattern::Held(Box::new(Held { name, ty: ty.clone(), test, text: Some((text.to_string(), kind)), rest: rest_bound })))
    }

    /// A name for the rest of a text or a row, held to the rule every name in a pattern is.
    fn rest_name(&mut self, at: &PatternAt, name: &str, span: Span, ty: &Ty, names: &mut Vec<Bound>, scopes: &[HashMap<String, LocalVar>]) -> Result<(), Diagnostic> {
        let first = name.chars().next().unwrap_or('_');
        if first.is_ascii_uppercase() || self.constant_in_sight(at, name, scopes) {
            return Err(self.err(at.mod_id, span, format!("the rest is bound to a new name, which begins in lower case and is no constant's: `{name}` is not one")));
        }
        self.bound(at, name, span, Part { ty, real: false, top: false }, false, names).map(|_| ())
    }

    // ------------------------------------------------------------ parts

    #[allow(clippy::too_many_arguments)]
    fn payload(&mut self, at: &PatternAt, p: &Pattern, whole: &Ty, ty: &Ty, real: bool, names: &mut Vec<Bound>, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPart, Diagnostic> {
        let off = self.types.error_payload_offset(whole.base());
        let pattern = self.pattern(at, p, Part { ty, real, top: false }, names, scopes)?;
        Ok(TypedPart { index: 0, off, ty: ty.clone(), bits: None, pattern })
    }

    #[allow(clippy::too_many_arguments)]
    fn field_part(&mut self, at: &PatternAt, index: usize, p: &Pattern, f: &StructField, real: bool, names: &mut Vec<Bound>, scopes: &mut Vec<HashMap<String, LocalVar>>, out: &mut Vec<TypedPart>) -> Result<(), Diagnostic> {
        if let (Some(_), Pattern::View(n, span)) = (f.bits, p) {
            return Err(self.err(at.mod_id, *span, format!("`{}` is a bit field, which has no address: write `{n}` for a copy", f.name)));
        }
        let pattern = self.pattern(at, p, Part { ty: &f.ty, real: real && f.bits.is_none(), top: false }, names, scopes)?;
        out.push(TypedPart { index, off: f.offset, ty: f.ty.clone(), bits: f.bits, pattern });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn variant_pattern(&mut self, at: &PatternAt, name: &str, args: &[Pattern], part: Part, span: Span, names: &mut Vec<Bound>, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPattern, Diagnostic> {
        let m = at.mod_id;
        let Ty::Union(uid) = *part.ty.base() else {
            let shown = self.types.display_ty(part.ty);
            return Err(self.err(m, span, elsewhere(name).unwrap_or(format!("`{name}` with brackets is a variant of a choice, and what is matched here is {shown}"))));
        };
        let u = &self.types.unions[uid];
        let Some(v) = u.variants.iter().find(|v| v.name == name).cloned() else {
            let hint = near_or_all(name, "variants", u.variants.iter().map(|v| v.name.as_str()));
            return Err(self.err(m, span, elsewhere(name).unwrap_or(format!("unknown variant '{name}' for choice '{}'{hint}", u.name))));
        };
        if args.len() != v.payload_tys.len() {
            return Err(self.err(m, span, format!("variant '{name}' has {} payload field(s), pattern bound {}", v.payload_tys.len(), args.len())));
        }
        let mut parts = Vec::new();
        for (i, ((p, t), &off)) in args.iter().zip(&v.payload_tys).zip(&v.payload_offsets).enumerate() {
            let pattern = self.pattern(at, p, Part { ty: t, real: part.real, top: false }, names, scopes)?;
            parts.push(TypedPart { index: i, off, ty: t.clone(), bits: None, pattern });
        }
        Ok(TypedPattern::Variant { tag: v.tag, parts })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_pattern(&mut self, at: &PatternAt, ty: &TypeExpr, fields: &[FieldPattern], open: bool, part: Part, names: &mut Vec<Bound>, scopes: &mut Vec<HashMap<String, LocalVar>>) -> Result<TypedPattern, Diagnostic> {
        let m = at.mod_id;
        let named = self.resolve_type(m, ty, at.type_subst)?;
        let Ty::Struct(sid) = *named.base() else {
            return Err(self.err(m, ty.span, format!("{} is not a record: only one is matched by its fields", self.types.display_ty(&named))));
        };
        if named != *part.ty {
            let (is, wanted) = (self.types.display_ty(&named), self.types.display_ty(part.ty));
            return Err(self.err(m, ty.span, format!("this is a pattern for a {is}, and what is matched here is a {wanted}")));
        }
        let def = self.types.structs[sid].clone();
        let mut seen: Vec<&str> = Vec::new();
        let mut parts = Vec::new();
        for f in fields {
            let Some(i) = def.fields.iter().position(|d| d.name == f.name) else {
                let hint = near_or_all(&f.name, "fields", def.fields.iter().map(|d| d.name.as_str()));
                return Err(self.err(m, f.span, format!("struct '{}' has no field '{}'{hint}", def.name, f.name)));
            };
            if seen.contains(&f.name.as_str()) {
                return Err(self.err(m, f.span, format!("`{}` is matched twice in one pattern", f.name)));
            }
            seen.push(&f.name);
            self.field_part(at, i, &f.pattern, &def.fields[i], part.real, names, scopes, &mut parts)?;
        }
        let left: Vec<&str> = def.fields.iter().map(|d| d.name.as_str()).filter(|n| !seen.contains(n)).collect();
        if !open && !left.is_empty() {
            return Err(self.err(m, ty.span, format!("this pattern leaves out `{}` of `{}`: name it, or end with `..` for the fields not wanted", left.join("`, `"), def.name)));
        }
        Ok(TypedPattern::Parts(parts))
    }

    fn list_pattern(
        &mut self,
        at: &PatternAt,
        (front, rest, back): (&[Pattern], Option<&Rest>, &[Pattern]),
        part: Part,
        span: Span,
        names: &mut Vec<Bound>,
        scopes: &mut Vec<HashMap<String, LocalVar>>,
    ) -> Result<TypedPattern, Diagnostic> {
        let m = at.mod_id;
        let text = *part.ty == Ty::str_ty();
        // The bytes of a text are read and not written, so none of them is pointed at.
        let (elem, len, real) = match part.ty.base() {
            Ty::Array { elem, len } => ((**elem).clone(), Some(*len), part.real),
            Ty::Slice(elem) => ((**elem).clone(), None, !text),
            Ty::Row(elem) => ((**elem).clone(), None, true),
            _ => return Err(self.err(m, span, format!("`[...]` matches an array, a slice, a row or a text, not {}", self.types.display_ty(part.ty)))),
        };
        let row = matches!(part.ty.base(), Ty::Row(_));
        let given = front.len() + back.len();
        if row && (rest.is_none() || !back.is_empty()) {
            return Err(self.err(m, span, "a row has no length to match: end its pattern with `..` or `^rest`"));
        }
        if let Some(len) = len
            && (given > len || (rest.is_none() && given != len))
        {
            let few = if given < len { ": name each, or end with `..` for the rest" } else { "" };
            let items = if given == 1 { "item" } else { "items" };
            return Err(self.err(m, span, format!("this pattern is for {given} {items}, and the array has {len}{few}")));
        }
        let mut check = |s: &mut Self, all: &[Pattern]| -> Result<Vec<TypedPattern>, Diagnostic> {
            all.iter().map(|p| s.pattern(at, p, Part { ty: &elem, real, top: false }, names, scopes)).collect()
        };
        let typed_front = check(self, front)?;
        let typed_back = check(self, back)?;
        let rest = match rest {
            None => None,
            Some(r) => {
                let (name, ty) = match &r.kind {
                    RestKind::Skipped => (None, Ty::Void),
                    RestKind::Slice(n) if row => {
                        return Err(self.err(m, r.span, format!("a row has no length, so its rest is no slice: write `^{n}`")));
                    }
                    RestKind::Slice(n) if text => (Some(n), Ty::str_ty()),
                    RestKind::Slice(n) => (Some(n), Ty::Slice(Box::new(elem.clone()))),
                    RestKind::Row(n) => (Some(n), Ty::Row(Box::new(elem.clone()))),
                };
                if let Some(n) = name {
                    if len.is_some() && !part.real {
                        return Err(self.err(m, r.span, format!("`{n}` would point into an array that has no place of its own here: put it in a `let` or a `var` first")));
                    }
                    self.rest_name(at, n, r.span, &ty, names, scopes)?;
                }
                Some(name.map(|n| Binding { name: n.clone(), ty, view: false }))
            }
        };
        Ok(TypedPattern::List(Box::new(TypedList { elem, len, front: typed_front, back: typed_back, rest })))
    }

    // ------------------------------------------------------------ what the arms cover

    /// Hold the arms of a `match` on a `ty` to two rules: some value reaches each of them, and every
    /// value reaches one. True if every value does; a statement (`!all`) on a number or a `bool` may
    /// leave some out. An arm with a guard, or that compares with what is known only when the
    /// program runs, may let any value by.
    pub(super) fn check_cover(&self, mod_id: ModuleId, ty: &Ty, arms: &[(&TypedPattern, bool, Span)], all: bool, span: Span) -> Result<bool, Diagnostic> {
        // Down to the choice or the number, for the common forms, which are told apart by a look.
        let mut base = ty.base();
        while let Ty::Ptr(to) = base {
            base = to.base();
        }
        let wide = *base == Ty::U64;
        let mut whole = false;
        let mut spans = Spans::default();
        let (mut tags, mut texts, mut bools) = (HashSet::default(), HashSet::default(), [false; 2]);
        let mut rows: Vec<TypedPattern> = Vec::new();
        // Whether an arm so far is of a form only `useful` can weigh.
        let mut deep = false;
        for &(pattern, guarded, at) in arms {
            let mut alternatives = Vec::new();
            pattern.alternatives(&mut alternatives);
            let lets_by = guarded || pattern.compares();
            for p in alternatives {
                if whole {
                    return Err(self.err(mod_id, at, "unreachable match arm after wildcard '_': an arm above matches every value"));
                }
                let known = match p.through() {
                    TypedPattern::Wildcard | TypedPattern::Bind(_) => false,
                    TypedPattern::Int(_) | TypedPattern::Range { .. } => {
                        let (a, b) = p.through().int_span(wide).expect("a number");
                        if spans.holds(a, b) {
                            let what = if a == b { format!("value {a}") } else { format!("values {a} to {b}") };
                            return Err(self.err(mod_id, at, format!("duplicate match arm for {what}: an arm above matches it")));
                        }
                        true
                    }
                    TypedPattern::Bool(b) => {
                        if bools[*b as usize] {
                            return Err(self.err(mod_id, at, format!("duplicate match arm for bool '{b}'")));
                        }
                        true
                    }
                    TypedPattern::Variant { tag, parts } => {
                        if tags.contains(tag) {
                            let text = match base {
                                Ty::Union(uid) => {
                                    let u = &self.types.unions[*uid];
                                    let name = u.variants.iter().find(|v| v.tag == *tag).map_or("?", |v| v.name.as_str());
                                    format!("duplicate match arm for variant '{name}' on choice '{}'", u.name)
                                }
                                _ => format!("duplicate match arm for `{}`", if *tag == 0 { "ok" } else { "err" }),
                            };
                            return Err(self.err(mod_id, at, text));
                        }
                        parts.iter().all(|x| x.pattern.takes_all())
                    }
                    TypedPattern::Held(h) if matches!(h.text, Some((_, TextAt::Whole))) => {
                        let text = &h.text.as_ref().unwrap().0;
                        if texts.contains(text) {
                            return Err(self.err(mod_id, at, format!("duplicate match arm for \"{}\"", crate::ast::text_said(text).escape_debug())));
                        }
                        true
                    }
                    _ => false,
                };
                let row = p.weighed();
                if (deep || !known) && !p.takes_all() && !self.useful(&rows.iter().map(|r| vec![r]).collect::<Vec<_>>(), &[&row], std::slice::from_ref(ty)) {
                    return Err(self.err(mod_id, at, "unreachable match arm: the arms above match every value this one does"));
                }
                if lets_by {
                    continue;
                }
                match p.through() {
                    TypedPattern::Wildcard | TypedPattern::Bind(_) => whole = true,
                    n @ (TypedPattern::Int(_) | TypedPattern::Range { .. }) => {
                        let (a, b) = n.int_span(wide).expect("a number");
                        spans.add(a, b);
                    }
                    TypedPattern::Bool(b) => bools[*b as usize] = true,
                    TypedPattern::Variant { tag, .. } if known => {
                        tags.insert(*tag);
                    }
                    TypedPattern::Held(h) if known => {
                        texts.insert(h.text.as_ref().unwrap().0.clone());
                    }
                    _ => deep = true,
                }
                rows.push(row);
            }
        }
        if whole {
            return Ok(true);
        }
        let refs: Vec<Vec<&TypedPattern>> = rows.iter().map(|r| vec![r]).collect();
        let missing = match base {
            Ty::Bool if !deep => {
                if bools == [true; 2] {
                    return Ok(true);
                }
                if !all {
                    return Ok(false);
                }
                "non-exhaustive match expression on bool; cover both true and false or add '_'".to_string()
            }
            b if b.is_int() => {
                if Self::int_limits(b).is_some_and(|(min, max)| spans.holds(min, max)) {
                    return Ok(true);
                }
                if !all {
                    return Ok(false);
                }
                "match expression requires a wildcard '_' arm to be exhaustive".to_string()
            }
            Ty::Union(uid) => {
                let u = &self.types.unions[*uid];
                // The arms by what they say of the choice itself, behind any pointers.
                let inner: Vec<Vec<&TypedPattern>> = rows.iter().map(|r| vec![r.through()]).collect();
                let left: Vec<String> = u
                    .variants
                    .iter()
                    .filter(|v| !tags.contains(&v.tag))
                    .filter_map(|v| {
                        let picked: Vec<_> = inner.iter().filter_map(|r| r[0].parts_in(&Case::Tag(v.tag), v.payload_tys.len())).collect();
                        let blank = vec![EVERY; v.payload_tys.len()];
                        // Arms for part of a variant, but not all of its values.
                        self.useful(&picked, &blank, &v.payload_tys)
                            .then(|| if picked.is_empty() { v.name.clone() } else { format!("{} (not all its values)", v.name) })
                    })
                    .collect();
                if left.is_empty() {
                    return Ok(true);
                }
                format!("non-exhaustive match on choice '{}'; missing variant(s): {}", u.name, left.join(", "))
            }
            _ => {
                if !self.useful(&refs, &[EVERY], std::slice::from_ref(ty)) {
                    return Ok(true);
                }
                let has = |want: &dyn Fn(&TypedPattern) -> bool| rows.iter().any(|r| want(r.through()));
                match base {
                    Ty::Optional(_) => {
                        let (null, some) = (has(&|p| matches!(p, TypedPattern::Null)), has(&|p| matches!(p, TypedPattern::Some(_))));
                        let what = if !null { "`null`" } else if !some { "a name for its value" } else { "the rest of its values" };
                        format!("this match on a `?T` needs an arm for {what}, or `_`")
                    }
                    Ty::ErrorUnion { .. } => {
                        let (ok, err) = (has(&|p| matches!(p, TypedPattern::Variant { tag: 0, .. })), has(&|p| matches!(p, TypedPattern::Variant { tag: 1, .. })));
                        let left = match (ok, err) {
                            (false, _) => vec!["ok".to_string()],
                            (_, false) => vec!["err(e)".to_string()],
                            _ => self.left_of_result(&refs, ty),
                        };
                        format!("this match has no arm for {}", left.join(", "))
                    }
                    _ => format!("this match leaves out values of {}: add an arm for them, or `_`", self.types.display_ty(ty)),
                }
            }
        };
        Err(self.err(mod_id, span, missing))
    }

    /// What the arms `rows` of a match on a result `ty` leave out, where they have some for `ok` and some
    /// for `err`: `err(Busy)` for a variant, else the side alone.
    fn left_of_result(&self, rows: &[Vec<&TypedPattern>], ty: &Ty) -> Vec<String> {
        let Ty::ErrorUnion { ok, err } = ty.base() else { return Vec::new() };
        let part = |index: usize, ty: &Ty, pattern: TypedPattern| TypedPart { index, off: 0, ty: ty.clone(), bits: None, pattern };
        let mut left = Vec::new();
        for (tag, side, held) in [(0, "ok", &**ok), (1, "err", &**err)] {
            let open = |inside: TypedPattern| {
                let parts = if *held == Ty::Void { Vec::new() } else { vec![part(0, held, inside)] };
                self.useful(rows, &[&TypedPattern::Variant { tag, parts }], std::slice::from_ref(ty))
            };
            if !open(TypedPattern::Wildcard) {
                continue;
            }
            let Ty::Union(uid) = held.base() else {
                left.push(format!("every {side}"));
                continue;
            };
            for v in &self.types.unions[*uid].variants {
                let parts = v.payload_tys.iter().enumerate().map(|(i, t)| part(i, t, TypedPattern::Wildcard)).collect();
                if open(TypedPattern::Variant { tag: v.tag, parts }) {
                    left.push(format!("{side}({})", v.name));
                }
            }
        }
        left
    }

    /// Whether `pattern` matches every value of type `ty`, as one given to a `let` must.
    pub(super) fn cannot_fail(&self, pattern: &TypedPattern, ty: &Ty) -> bool {
        !pattern.compares() && !self.useful(&[vec![&pattern.weighed()]], &[EVERY], std::slice::from_ref(ty))
    }

    /// Whether some value matched by the patterns `q`, one for each of `tys`, is matched by none of
    /// `rows` (Maranget, "Warnings for pattern matching"). With `_` for each it asks whether the rows
    /// leave anything out; with an arm's own pattern, whether the arm is of any use.
    ///
    /// A column is split only into the cases its patterns name. The cases none names are matched by
    /// the rows with `_` there alone, whatever they carry, so those rows are looked at once for all
    /// of them (BUG 196: splitting into every case took time growing as a power of the number of
    /// values a variant carries).
    fn useful<'p>(&self, rows: &[Vec<&'p TypedPattern>], q: &[&'p TypedPattern], tys: &[Ty]) -> bool {
        let (Some(ty), false) = (tys.first(), rows.is_empty()) else { return rows.is_empty() };
        let base = ty.base();
        let with = |first: &'p TypedPattern, rest: &[&'p TypedPattern]| -> Vec<&'p TypedPattern> { std::iter::once(first).chain(rest.iter().copied()).collect() };
        if let TypedPattern::Or(all) = q[0] {
            return all.iter().any(|p| self.useful(rows, &with(p, &q[1..]), tys));
        }
        // Each row, once for each alternative of its first pattern.
        let mut open: Vec<Vec<&'p TypedPattern>> = Vec::with_capacity(rows.len());
        for r in rows {
            let mut firsts = Vec::new();
            r[0].alternatives(&mut firsts);
            open.extend(firsts.into_iter().map(|p| with(p, &r[1..])));
        }
        let split = |case: Case| -> bool {
            let new = self.types_in(base, &case);
            let turn = |row: &[&'p TypedPattern]| -> Option<Vec<&'p TypedPattern>> {
                let mut head = row[0].parts_in(&case, new.len())?;
                head.extend_from_slice(&row[1..]);
                Some(head)
            };
            let Some(q) = turn(q) else { return false };
            let next: Vec<_> = open.iter().filter_map(|r| turn(r)).collect();
            self.useful(&next, &q, &[&new, &tys[1..]].concat())
        };
        // The rows with `_` first, without it: all that matches a case no pattern names.
        let unnamed = || {
            let next: Vec<_> = open.iter().filter(|r| r[0].takes_all()).map(|r| r[1..].to_vec()).collect();
            self.useful(&next, &q[1..], &tys[1..])
        };
        let wide = *base == Ty::U64;
        let every = q[0].takes_all();
        if every && open.iter().all(|r| r[0].takes_all()) {
            return unnamed();
        }
        match base {
            Ty::Union(_) | Ty::ErrorUnion { .. } => {
                if let TypedPattern::Variant { tag, .. } = q[0] {
                    return split(Case::Tag(*tag));
                }
                let mut named: Vec<i64> = open.iter().filter_map(|r| if let TypedPattern::Variant { tag, .. } = r[0] { Some(*tag) } else { None }).collect();
                named.sort_unstable();
                named.dedup();
                let of = if let Ty::Union(uid) = base { self.types.unions[*uid].variants.len() } else { 2 };
                if named.len() < of { unnamed() } else { named.into_iter().any(|t| split(Case::Tag(t))) }
            }
            Ty::Bool => match q[0] {
                TypedPattern::Bool(b) => split(Case::Bool(*b)),
                _ if [true, false].iter().all(|b| open.iter().any(|r| matches!(r[0], TypedPattern::Bool(x) if x == b))) => split(Case::Bool(true)) || split(Case::Bool(false)),
                _ => unnamed(),
            },
            Ty::Optional(_) => match q[0] {
                TypedPattern::Null => split(Case::Null),
                TypedPattern::Some(_) => split(Case::Some),
                _ => {
                    let named = |null: bool| open.iter().any(|r| if null { matches!(r[0], TypedPattern::Null) } else { matches!(r[0], TypedPattern::Some(_)) });
                    if named(true) && named(false) { split(Case::Null) || split(Case::Some) } else { unnamed() }
                }
            },
            Ty::Struct(_) | Ty::Ptr(_) => split(Case::Only),
            Ty::Array { len, .. } => split(Case::Items { n: *len, more: false }),
            Ty::Slice(_) | Ty::Row(_) => {
                let least = |p: &TypedPattern| if let TypedPattern::List(l) = p { l.front.len() + l.back.len() } else { 0 };
                // The most items a list of one length names; and from the longest front and the longest back
                // together on, no item is both in one arm's front and in another's back (BUG 899).
                let (mut most, mut front, mut back) = (0, 0, 0);
                for p in open.iter().map(|r| r[0]).chain([q[0]]) {
                    if let TypedPattern::List(l) = p {
                        (most, front, back) = (most.max(least(p)), front.max(l.front.len()), back.max(l.back.len()));
                    }
                }
                let most = most.max(front + back);
                let open_ended = !matches!(q[0], TypedPattern::List(l) if l.rest.is_none());
                // A row is as long as it is asked to be.
                if matches!(base, Ty::Row(_)) {
                    return split(Case::Items { n: most, more: true });
                }
                if !open_ended {
                    return split(Case::Items { n: least(q[0]), more: false });
                }
                (least(q[0])..=most).any(|n| split(Case::Items { n, more: false })) || split(Case::Items { n: most + 1, more: true })
            }
            b if b.is_int() => {
                let mut named = Spans::default();
                let mut cuts = Vec::new();
                for (a, b) in open.iter().filter_map(|r| r[0].int_span(wide)) {
                    named.add(a, b);
                    cuts.extend([a, b + 1]);
                }
                let (from, to) = match (q[0].int_span(wide), Self::int_limits(b)) {
                    (Some(s), _) => s,
                    (None, Some((min, max))) if named.holds(min, max) => (min, max),
                    _ => return unnamed(),
                };
                cuts.retain(|c| *c > from && *c <= to);
                cuts.extend([from, to + 1]);
                cuts.sort_unstable();
                cuts.dedup();
                cuts.windows(2).any(|w| split(Case::Span(w[0], w[1] - 1, wide)))
            }
            _ => unnamed(),
        }
    }

    /// The types of what a value of type `base` holds in `case`.
    fn types_in(&self, base: &Ty, case: &Case) -> Vec<Ty> {
        match (case, base) {
            (Case::Tag(tag), Ty::Union(uid)) => self.types.unions[*uid].variants.iter().find(|v| v.tag == *tag).map(|v| v.payload_tys.clone()).unwrap_or_default(),
            (Case::Tag(0), Ty::ErrorUnion { ok, .. }) => if **ok == Ty::Void { Vec::new() } else { vec![(**ok).clone()] },
            (Case::Tag(_), Ty::ErrorUnion { err, .. }) => vec![(**err).clone()],
            (Case::Some, Ty::Optional(inner)) | (Case::Only, Ty::Ptr(inner)) => vec![(**inner).clone()],
            (Case::Only, Ty::Struct(sid)) => self.types.structs[*sid].fields.iter().map(|f| f.ty.clone()).collect(),
            (Case::Items { n, .. }, Ty::Array { elem, .. } | Ty::Slice(elem) | Ty::Row(elem)) => vec![(**elem).clone(); *n],
            _ => Vec::new(),
        }
    }
}

/// `_`, for a part no pattern says anything of.
const EVERY: &TypedPattern = &TypedPattern::Wildcard;

/// One way a value can be, by which a column of patterns is split.
enum Case {
    /// A variant, or 0 for `ok` and 1 for `err`.
    Tag(i64),
    Bool(bool),
    Null,
    Some,
    /// A record or what a pointer points at, which are one way only.
    Only,
    /// The numbers from one to another, and whether their bits are a `u64`'s.
    Span(i128, i128, bool),
    /// `n` items, or with `more` that many and any number after the first of them.
    Items { n: usize, more: bool },
}

/// Numbers, as spans that neither meet nor overlap: the first of each, and its last.
#[derive(Default)]
struct Spans(crate::quick::BTreeMap<i128, i128>);

impl Spans {
    /// Whether every number from `a` to `b` is among them.
    fn holds(&self, a: i128, b: i128) -> bool {
        self.0.range(..=a).next_back().is_some_and(|(_, &to)| b <= to)
    }

    fn add(&mut self, mut a: i128, mut b: i128) {
        while let Some((&from, &to)) = self.0.range(..=b + 1).next_back().filter(|(_, to)| **to >= a - 1) {
            (a, b) = (a.min(from), b.max(to));
            self.0.remove(&from);
        }
        self.0.insert(a, b);
    }
}

impl TypedPattern {
    /// Whether it matches everything and says nothing: `_`, or a name.
    fn takes_all(&self) -> bool {
        matches!(self, TypedPattern::Wildcard | TypedPattern::Bind(_))
    }

    /// The pattern, or what it is of the thing pointed at.
    fn through(&self) -> &TypedPattern {
        match self {
            TypedPattern::Through(p) => p.through(),
            p => p,
        }
    }

    fn alternatives<'p>(&'p self, out: &mut Vec<&'p TypedPattern>) {
        match self {
            TypedPattern::Or(all) => all.iter().for_each(|p| p.alternatives(out)),
            p => out.push(p),
        }
    }

    /// The numbers it matches, the first and the last.
    fn int_span(&self, wide: bool) -> Option<(i128, i128)> {
        let value = |v: i64| if wide { v as u64 as i128 } else { v as i128 };
        match self {
            TypedPattern::Int(v) => Some((value(*v), value(*v))),
            TypedPattern::Range { start, end, .. } => Some((value(*start), value(*end))),
            _ => None,
        }
    }

    /// Whether some part of it compares with a value known only when the program runs.
    fn compares(&self) -> bool {
        match self {
            TypedPattern::Held(h) => h.text.is_none(),
            TypedPattern::Some(p) | TypedPattern::Through(p) => p.compares(),
            TypedPattern::Variant { parts, .. } | TypedPattern::Parts(parts) => parts.iter().any(|p| p.pattern.compares()),
            TypedPattern::List(l) => l.front.iter().chain(&l.back).any(|p| p.compares()),
            TypedPattern::Or(all) => all.iter().any(|p| p.compares()),
            _ => false,
        }
    }

    /// The pattern as its cover is weighed: a text as the list of its bytes, and a comparison made
    /// when the program runs as `_`, there being values it matches.
    fn weighed(&self) -> TypedPattern {
        let parts = |parts: &[TypedPart]| parts.iter().map(|p| TypedPart { pattern: p.pattern.weighed(), ..p.clone() }).collect();
        let all = |all: &[TypedPattern]| all.iter().map(|p| p.weighed()).collect::<Vec<_>>();
        match self {
            TypedPattern::Held(h) => match &h.text {
                None => TypedPattern::Wildcard,
                Some((text, at)) => {
                    let bytes: Vec<_> = text.chars().map(|c| TypedPattern::Int(c as i64)).collect();
                    let (front, back) = if *at == TextAt::End { (Vec::new(), bytes) } else { (bytes, Vec::new()) };
                    TypedPattern::List(Box::new(TypedList { elem: Ty::U8, len: None, front, back, rest: (*at != TextAt::Whole).then_some(None) }))
                }
            },
            TypedPattern::Some(p) => TypedPattern::Some(Box::new(p.weighed())),
            TypedPattern::Through(p) => TypedPattern::Through(Box::new(p.weighed())),
            TypedPattern::Variant { tag, parts: ps } => TypedPattern::Variant { tag: *tag, parts: parts(ps) },
            TypedPattern::Parts(ps) => TypedPattern::Parts(parts(ps)),
            TypedPattern::List(l) => TypedPattern::List(Box::new(TypedList { elem: l.elem.clone(), len: l.len, front: all(&l.front), back: all(&l.back), rest: l.rest.clone() })),
            TypedPattern::Or(ps) => TypedPattern::Or(all(ps)),
            p => p.clone(),
        }
    }

    /// What the pattern says of each of the `n` things a value holds in `case`; `None` if it matches
    /// no such value.
    fn parts_in(&self, case: &Case, n: usize) -> Option<Vec<&TypedPattern>> {
        fn placed(parts: &[TypedPart], n: usize) -> Vec<&TypedPattern> {
            let mut out = vec![EVERY; n];
            for p in parts {
                out[p.index] = &p.pattern;
            }
            out
        }
        match (self, case) {
            (TypedPattern::Wildcard | TypedPattern::Bind(_), _) => Some(vec![EVERY; n]),
            (TypedPattern::Variant { tag, parts }, Case::Tag(t)) if tag == t => Some(placed(parts, n)),
            (TypedPattern::Parts(parts), Case::Only) => Some(placed(parts, n)),
            (TypedPattern::Bool(a), Case::Bool(b)) if a == b => Some(Vec::new()),
            (TypedPattern::Null, Case::Null) => Some(Vec::new()),
            (TypedPattern::Some(p), Case::Some) | (TypedPattern::Through(p), Case::Only) => Some(vec![p]),
            (TypedPattern::Int(_) | TypedPattern::Range { .. }, Case::Span(a, b, wide)) => {
                self.int_span(*wide).filter(|(x, y)| x <= a && b <= y).map(|_| Vec::new())
            }
            (TypedPattern::List(l), Case::Items { n, more }) => {
                let least = l.front.len() + l.back.len();
                if l.rest.is_none() && (*more || least != *n) || least > *n {
                    return None;
                }
                let mut out: Vec<&TypedPattern> = l.front.iter().collect();
                out.resize(*n - l.back.len(), EVERY);
                out.extend(&l.back);
                Some(out)
            }
            _ => None,
        }
    }
}
