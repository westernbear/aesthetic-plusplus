//! `aesthetic._ir`: the IR's types as the language sees them, derived from the schema `#[dsl]`
//! produced. The module is native; no source defines it.
//!
//! | schema shape            | in the language                                              |
//! |-------------------------|--------------------------------------------------------------|
//! | Record, Union variant   | [`Kind::Class`]: frozen, built by keyword, `replace(...)`     |
//! | Union                   | [`Kind::Union`]: the union of its variants' classes           |
//! | Newtype of a string     | [`Kind::Alias`] of `str` (`NodeId`): ids are string literals  |
//! | Newtype of a float      | [`Kind::Unit`] (`Length`)                                     |
//! | other Newtype           | [`Kind::Wrapper`] (`Rgb`): a class no other class converts to |
//! | Choice                  | [`Kind::Literal`]: a string that must be one of the tags      |
//!
//! A list field is a tuple in the language; wherever one is given, any sequence is accepted.
//! An optional field defaults to None and a list field to `()`; every other default belongs to
//! the prelude's builders.
use aes_ir::schema::{Dsl, Field, Shape, Ty, types};
use aes_ir::{COMP_SCHEMA, IR_VERSION, Material, NEUTRAL_KELVIN};
use serde_json::{Value, json};
use std::sync::OnceLock;

pub const MODULE: &str = "aesthetic._ir";

pub struct Native {
    pub name: &'static str,
    pub doc: &'static str,
    pub kind: Kind,
}

pub enum Kind {
    /// `replace(**fields)` takes any subset of `fields`, each typed like the constructor's.
    /// `tag` is the JSON key and value a union variant adds to its object.
    Class {
        fields: &'static [Field],
        tag: Option<(&'static str, &'static str)>,
    },
    /// The names of the variant classes.
    Union(Vec<&'static str>),
    Alias,
    /// Built from a number; `+` and `-` with its own kind, unary `-`, `*` and `/` by a plain
    /// number. Nothing else mixes with it.
    Unit,
    Wrapper(&'static Ty),
    Literal(Vec<&'static str>),
}

/// Every type reachable from `Scene`, plus the classes of union variants, sorted by schema
/// type name. Names are unique.
pub fn natives() -> &'static [Native] {
    static NATIVES: OnceLock<Vec<Native>> = OnceLock::new();
    NATIVES.get_or_init(build)
}

pub fn native(name: &str) -> Option<&'static Native> {
    natives().iter().find(|n| n.name == name)
}

/// What a constructor gives a field it is not passed.
pub enum Omitted {
    /// An optional field: `None`.
    None,
    /// A list field: `()`.
    Empty,
}

/// `None` when a constructor must be passed the field.
pub fn omitted(field: &Ty) -> Option<Omitted> {
    match field {
        Ty::Option(_) => Some(Omitted::None),
        Ty::List(_) => Some(Omitted::Empty),
        _ => None,
    }
}

fn build() -> Vec<Native> {
    let mut out = vec![];
    for def in types() {
        let (name, doc) = (def.name, def.doc);
        match &def.shape {
            Shape::Record(fields) => out.push(Native { name, doc, kind: Kind::Class { fields, tag: None } }),
            Shape::Newtype(Ty::Str) => out.push(Native { name, doc, kind: Kind::Alias }),
            Shape::Newtype(Ty::Float) => out.push(Native { name, doc, kind: Kind::Unit }),
            Shape::Newtype(ty) => out.push(Native { name, doc, kind: Kind::Wrapper(ty) }),
            Shape::Choice(vs) => {
                out.push(Native { name, doc, kind: Kind::Literal(vs.iter().map(|v| v.tag).collect()) })
            }
            Shape::Union { tag, variants } => {
                out.push(Native { name, doc, kind: Kind::Union(variants.iter().map(|v| v.name).collect()) });
                for v in *variants {
                    out.push(Native {
                        name: v.name,
                        doc: v.doc,
                        kind: Kind::Class { fields: v.fields, tag: Some((tag, v.tag)) },
                    });
                }
            }
        }
    }
    out
}

/// Module-level constants: name, schema type, and value as the IR's own JSON.
pub fn constants() -> Vec<(&'static str, Ty, Value)> {
    vec![
        ("IR_VERSION", Ty::Int, json!(IR_VERSION)),
        ("COMP_SCHEMA", Ty::Str, json!(COMP_SCHEMA)),
        ("NEUTRAL_KELVIN", Ty::Float, json!(NEUTRAL_KELVIN)),
        (
            "DEFAULT_MATERIAL",
            Ty::Named(Material::def),
            serde_json::to_value(Material::DEFAULT).expect("Material serializes"),
        ),
    ]
}
