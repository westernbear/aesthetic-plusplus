//! What a program reaches without defining it: the builtins every module sees
//! (`docs/frontend-spec.md` §9.2), the few methods on builtin values, and the native `math`
//! module (§4). `check` gives each its type and `eval` its behavior; both match on these enums,
//! so neither stage can have one the other lacks.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Float,
    Int,
    Len,
    All,
    Tuple,
    Sorted,
    Range,
    Min,
    Max,
    Abs,
    Round,
    IsInstance,
    /// An exception class: `ValueError("...")` is a value `raise` takes.
    Error(Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Value,
    Type,
    Key,
    Index,
    ZeroDivision,
}

impl Error {
    pub fn name(self) -> &'static str {
        match self {
            Error::Value => "ValueError",
            Error::Type => "TypeError",
            Error::Key => "KeyError",
            Error::Index => "IndexError",
            Error::ZeroDivision => "ZeroDivisionError",
        }
    }
}

pub const BUILTINS: &[(&str, Builtin)] = &[
    ("float", Builtin::Float),
    ("int", Builtin::Int),
    ("len", Builtin::Len),
    ("all", Builtin::All),
    ("tuple", Builtin::Tuple),
    ("sorted", Builtin::Sorted),
    ("range", Builtin::Range),
    ("min", Builtin::Min),
    ("max", Builtin::Max),
    ("abs", Builtin::Abs),
    ("round", Builtin::Round),
    ("isinstance", Builtin::IsInstance),
    ("ValueError", Builtin::Error(Error::Value)),
    ("TypeError", Builtin::Error(Error::Type)),
    ("KeyError", Builtin::Error(Error::Key)),
    ("IndexError", Builtin::Error(Error::Index)),
    ("ZeroDivisionError", Builtin::Error(Error::ZeroDivision)),
];

pub fn builtin(name: &str) -> Option<Builtin> {
    BUILTINS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// A method on a builtin value or a native instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `str.startswith(prefix)`
    StartsWith,
    /// `dict.items()`
    Items,
    /// `instance.replace(field=...)`
    Replace,
}

/// What a method is called on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receiver {
    Str,
    Dict,
    Instance,
}

pub fn method(on: Receiver, name: &str) -> Option<Method> {
    match (on, name) {
        (Receiver::Str, "startswith") => Some(Method::StartsWith),
        (Receiver::Dict, "items") => Some(Method::Items),
        (Receiver::Instance, "replace") => Some(Method::Replace),
        _ => None,
    }
}

/// A function of `math`; each takes and returns `float` unless `check` says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathFn {
    Radians,
    Degrees,
    Sin,
    Cos,
    Tan,
    Sqrt,
    Floor,
    Ceil,
    Log,
    Exp,
    Fabs,
    IsFinite,
}

pub const MATH: &[(&str, MathFn)] = &[
    ("radians", MathFn::Radians),
    ("degrees", MathFn::Degrees),
    ("sin", MathFn::Sin),
    ("cos", MathFn::Cos),
    ("tan", MathFn::Tan),
    ("sqrt", MathFn::Sqrt),
    ("floor", MathFn::Floor),
    ("ceil", MathFn::Ceil),
    ("log", MathFn::Log),
    ("exp", MathFn::Exp),
    ("fabs", MathFn::Fabs),
    ("isfinite", MathFn::IsFinite),
];

/// The constants of `math`.
pub const MATH_CONSTANTS: &[(&str, f64)] = &[("pi", std::f64::consts::PI)];

/// The one name of `typing`.
pub const SEQUENCE: &str = "Sequence";

/// The modules no source defines: their names resolve here, not in `prelude::MODULES`.
pub const IR: &str = crate::native::MODULE;
pub const MATH_MODULE: &str = "math";
/// Only the prelude imports it, for `Sequence`.
pub const TYPING: &str = "typing";
