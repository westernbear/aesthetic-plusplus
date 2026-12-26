//! Neutral description of every IR type, produced by `#[dsl]`.
//! `aes_dsl::native` turns it into the classes of `aesthetic._ir`; nothing here knows the language.

use crate::{CompScene, Edits, Scene};
use std::collections::BTreeMap;

/// Implemented by `#[dsl]`.
pub trait Dsl {
    fn def() -> &'static TypeDef;
}

pub struct TypeDef {
    pub name: &'static str,
    pub doc: &'static str,
    pub shape: Shape,
}

pub enum Shape {
    /// Struct with named fields; JSON object.
    Record(&'static [Field]),
    /// One-field tuple struct; JSON is the inner value.
    Newtype(Ty),
    /// Enum of unit variants; JSON is the variant's tag string.
    Choice(&'static [Variant]),
    /// Enum with struct-like variants; JSON object whose `tag` key names the variant.
    Union { tag: &'static str, variants: &'static [Variant] },
}

pub struct Variant {
    pub name: &'static str,
    pub tag: &'static str,
    pub doc: &'static str,
    pub fields: &'static [Field],
}

pub struct Field {
    pub name: &'static str,
    pub ty: Ty,
    pub doc: &'static str,
}

pub enum Ty {
    Float,
    Int,
    Bool,
    Str,
    /// Another IR type. A function, so recursive types (Node in Node) stay finite.
    Named(fn() -> &'static TypeDef),
    Option(&'static Ty),
    List(&'static Ty),
    Array(&'static Ty, usize),
}

/// The language: every type reachable from [`Scene`], [`Edits`] and [`CompScene`], sorted by name.
pub fn types() -> Vec<&'static TypeDef> {
    let mut found = BTreeMap::new();
    let mut todo = vec![Scene::def(), Edits::def(), CompScene::def()];
    while let Some(t) = todo.pop() {
        if let Some(seen) = found.insert(t.name, t) {
            assert!(std::ptr::eq(seen, t), "two IR types are named `{}`", t.name);
            continue;
        }
        let mut tys: Vec<&Ty> = match &t.shape {
            Shape::Record(fs) => fs.iter().map(|f| &f.ty).collect(),
            Shape::Newtype(ty) => vec![ty],
            Shape::Choice(_) => vec![],
            Shape::Union { variants: vs, .. } => vs.iter().flat_map(|v| v.fields).map(|f| &f.ty).collect(),
        };
        while let Some(ty) = tys.pop() {
            match ty {
                Ty::Named(def) => todo.push(def()),
                Ty::Option(t) | Ty::List(t) | Ty::Array(t, _) => tys.push(t),
                Ty::Float | Ty::Int | Ty::Bool | Ty::Str => {}
            }
        }
    }
    found.into_values().collect()
}
