//! Types as the checker sees them (`docs/frontend-spec.md` §5): the type language,
//! assignability (§5.2), join, and how a type is written in a message.
use crate::builtins::{Builtin, Error, MathFn, Method};
use crate::native::{self, Kind, Native};
use aes_ir::schema::{Field, Ty as Schema};
use std::rc::Rc;

pub type ClassId = usize;

/// A native that is not a class (a `Unit`, `Wrapper`, `Literal` or `Union`), compared by
/// identity.
#[derive(Clone, Copy)]
pub struct NativeType(pub &'static Native);

impl PartialEq for NativeType {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl std::fmt::Debug for NativeType {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    /// Not known: an unannotated parameter, or an expression already reported. Assignable
    /// both ways, so one finding does not cause others.
    Any,
    /// The type of `raise`: assignable to everything.
    Never,
    None,
    Bool,
    Int,
    Float,
    Str,
    /// The type of the string literal `"center"`: a `str`, and a `Literal` native that has the tag.
    Lit(Rc<str>),
    /// An instance of a `Unit`, `Wrapper`, `Literal` or `Union` native.
    Native(NativeType),
    /// An instance of a class or of a subclass.
    Inst(ClassId),
    /// A type parameter, inside its function: opaque, with its bound's members.
    Param(usize),
    Tuple(Vec<Ty>),
    /// `tuple[T, ...]`
    TupleOf(Box<Ty>),
    /// `Sequence[T]`: a tuple or a list of `T`.
    Seq(Box<Ty>),
    List(Box<Ty>),
    Dict(Box<Ty>, Box<Ty>),
    /// A generator expression.
    Gen(Box<Ty>),
    Union(Vec<Ty>),
    /// `type[T]`: the class, native type or type parameter `T` itself. Calling it builds a `T`.
    TypeOf(Box<Ty>),
    /// `typing.Sequence` before it is subscripted.
    SequenceForm,
    Func(usize),
    Builtin(Builtin),
    Math(MathFn),
    Method(Method, Box<Ty>),
    /// What `raise` takes: `ValueError("...")`.
    Exception(Error),
    Module(Rc<str>),
}

impl Ty {
    /// How many types this one is made of, itself included, and how deep they nest.
    pub fn measure(&self) -> (usize, u32) {
        use Ty::*;
        let parts: Vec<&Ty> = match self {
            Tuple(ts) | Union(ts) => ts.iter().collect(),
            TupleOf(t) | Seq(t) | List(t) | Gen(t) | TypeOf(t) | Method(_, t) => vec![t],
            Dict(k, v) => vec![k, v],
            Any | Never | None | Bool | Int | Float | Str | Lit(_) | Native(_) | Inst(_) | Param(_) | SequenceForm
            | Func(_) | Builtin(_) | Math(_) | Exception(_) | Module(_) => vec![],
        };
        parts.iter().map(|t| t.measure()).fold((1, 1), |(size, depth), (s, d)| (size + s, depth.max(d + 1)))
    }
}

pub struct ClassInfo {
    pub name: String,
    /// The native whose fields the class has; `None` for a class with no native base.
    pub native: Option<&'static Native>,
    pub base: Option<ClassId>,
}

pub struct ParamInfo {
    pub name: String,
    pub bound: Ty,
}

/// The classes and type parameters a type can name.
pub struct Types {
    pub classes: Vec<ClassInfo>,
    pub params: Vec<ParamInfo>,
}

impl Default for Types {
    /// The native classes, in the order of `native::natives()`.
    fn default() -> Types {
        let classes = native::natives()
            .iter()
            .filter(|n| matches!(n.kind, Kind::Class { .. }))
            .map(|n| ClassInfo { name: n.name.into(), native: Some(n), base: None })
            .collect();
        Types { classes, params: vec![] }
    }
}

impl Types {
    pub fn class(&self, native: &Native) -> ClassId {
        self.classes
            .iter()
            .position(|c| c.base.is_none() && c.native.is_some_and(|n| n.name == native.name))
            .expect("a native class")
    }

    pub fn fields(&self, c: ClassId) -> &'static [Field] {
        match self.classes[c].native.map(|n| &n.kind) {
            Some(Kind::Class { fields, .. }) => fields,
            _ => &[],
        }
    }

    /// What an instance of the native `n` is.
    pub fn native(&self, n: &'static Native) -> Ty {
        match n.kind {
            Kind::Class { .. } => Ty::Inst(self.class(n)),
            Kind::Alias => Ty::Str,
            _ => Ty::Native(NativeType(n)),
        }
    }

    /// A schema type as a field reads (`param` false: a list is `tuple[T, ...]`) or as a
    /// constructor or `replace` takes it (`param` true: a list is any `Sequence[T]`).
    pub fn schema(&self, ty: &Schema, param: bool) -> Ty {
        match ty {
            Schema::Float => Ty::Float,
            Schema::Int => Ty::Int,
            Schema::Bool => Ty::Bool,
            Schema::Str => Ty::Str,
            Schema::Named(def) => self.native(native::native(def().name).expect("every IR type is native")),
            Schema::Option(t) => union(vec![self.schema(t, param), Ty::None]),
            Schema::List(t) if param => Ty::Seq(Box::new(self.schema(t, param))),
            Schema::List(t) => Ty::TupleOf(Box::new(self.schema(t, param))),
            Schema::Array(t, n) => Ty::Tuple(vec![self.schema(t, param); *n]),
        }
    }

    pub fn is_subclass(&self, mut a: ClassId, b: ClassId) -> bool {
        loop {
            if a == b {
                return true;
            }
            match self.classes[a].base {
                Some(base) => a = base,
                None => return false,
            }
        }
    }

    /// The members of a union, a native union's variant classes included.
    pub fn members(&self, t: &Ty) -> Vec<Ty> {
        match t {
            Ty::Union(ts) => ts.iter().flat_map(|t| self.members(t)).collect(),
            Ty::Native(NativeType(n)) => match &n.kind {
                Kind::Union(variants) => variants
                    .iter()
                    .map(|v| Ty::Inst(self.class(native::native(v).expect("a variant is native"))))
                    .collect(),
                _ => vec![t.clone()],
            },
            _ => vec![t.clone()],
        }
    }

    /// `S` assignable to `T` (§5.2).
    pub fn assignable(&self, s: &Ty, t: &Ty) -> bool {
        use Ty::*;
        if s == t {
            return true;
        }
        match (s, t) {
            (Any, _) | (_, Any) | (Never, _) => true,
            (Union(ss), _) => ss.iter().all(|s| self.assignable(s, t)),
            (_, Union(ts)) => ts.iter().any(|t| self.assignable(s, t)),
            (Native(NativeType(n)), _) if matches!(n.kind, Kind::Union(_)) => {
                self.members(s).iter().all(|s| self.assignable(s, t))
            }
            (_, Native(NativeType(n))) if matches!(n.kind, Kind::Union(_)) => {
                self.members(t).iter().any(|t| self.assignable(s, t))
            }
            (Param(p), _) => self.assignable(&self.params[*p].bound, t),
            (Int, Float) | (Lit(_), Str) => true,
            (Lit(tag), Native(NativeType(n))) => matches!(&n.kind, Kind::Literal(tags) if tags.contains(&&**tag)),
            (Native(NativeType(n)), Str) => matches!(n.kind, Kind::Literal(_)),
            (Inst(a), Inst(b)) => self.is_subclass(*a, *b),
            (Tuple(a), Tuple(b)) => a.len() == b.len() && a.iter().zip(b).all(|(s, t)| self.assignable(s, t)),
            (Tuple(a), TupleOf(t) | Seq(t)) => a.iter().all(|s| self.assignable(s, t)),
            (TupleOf(a) | List(a) | Seq(a), Seq(b))
            | (TupleOf(a), TupleOf(b))
            | (List(a), List(b))
            | (Gen(a), Gen(b)) => self.assignable(a, b),
            (TypeOf(a), TypeOf(b)) => self.assignable(a, b),
            (Dict(k, v), Dict(k2, v2)) => self.same(k, k2) && self.same(v, v2),
            _ => false,
        }
    }

    fn same(&self, a: &Ty, b: &Ty) -> bool {
        self.assignable(a, b) && self.assignable(b, a)
    }

    /// The union of two types, the wider one when one holds the other (`int | float` is
    /// `float`). Two different string literals join to `str`.
    pub fn join(&self, a: Ty, b: Ty) -> Ty {
        match (&a, &b) {
            (Ty::Any, _) | (_, Ty::Any) => Ty::Any,
            (Ty::Never, _) => b,
            (_, Ty::Never) => a,
            _ if self.assignable(&a, &b) => b,
            _ if self.assignable(&b, &a) => a,
            (Ty::Lit(_), Ty::Lit(_)) => Ty::Str,
            _ => union(vec![a, b]),
        }
    }

    pub fn join_all(&self, ts: impl IntoIterator<Item = Ty>) -> Ty {
        ts.into_iter().fold(Ty::Never, |a, b| self.join(a, b))
    }

    /// A type as a program writes it.
    pub fn show(&self, t: &Ty) -> String {
        let all = |ts: &[Ty]| ts.iter().map(|t| self.show(t)).collect::<Vec<_>>().join(", ");
        match t {
            Ty::Any => "Any".into(),
            Ty::Never => "Never".into(),
            Ty::None => "None".into(),
            Ty::Bool => "bool".into(),
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "str".into(),
            Ty::Lit(s) => format!("Literal[{s:?}]"),
            Ty::Native(NativeType(n)) => n.name.into(),
            Ty::Inst(c) => self.classes[*c].name.clone(),
            Ty::Param(p) => self.params[*p].name.clone(),
            Ty::Tuple(ts) if ts.is_empty() => "tuple[()]".into(),
            Ty::Tuple(ts) => format!("tuple[{}]", all(ts)),
            Ty::TupleOf(t) => format!("tuple[{}, ...]", self.show(t)),
            Ty::Seq(t) => format!("Sequence[{}]", self.show(t)),
            Ty::List(t) => format!("list[{}]", self.show(t)),
            Ty::Dict(k, v) => format!("dict[{}, {}]", self.show(k), self.show(v)),
            Ty::Gen(t) => format!("Generator[{}]", self.show(t)),
            Ty::Union(ts) => ts.iter().map(|t| self.show(t)).collect::<Vec<_>>().join(" | "),
            Ty::TypeOf(t) => format!("type[{}]", self.show(t)),
            Ty::SequenceForm => "Sequence".into(),
            Ty::Func(_) => "a function".into(),
            Ty::Builtin(b) => format!("the builtin {b:?}"),
            Ty::Math(m) => format!("math.{m:?}"),
            Ty::Method(m, _) => format!("the method {m:?}"),
            Ty::Exception(e) => e.name().into(),
            Ty::Module(m) => format!("the module {m}"),
        }
    }
}

/// The union of `ts`, flattened and without repeats; one member is itself, none is `Never`.
pub fn union(ts: Vec<Ty>) -> Ty {
    let mut out: Vec<Ty> = vec![];
    for t in ts {
        let items = match t {
            Ty::Union(inner) => inner,
            Ty::Never => vec![],
            t => vec![t],
        };
        for t in items {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    match out.len() {
        0 => Ty::Never,
        1 => out.pop().expect("one member"),
        _ => Ty::Union(out),
    }
}
