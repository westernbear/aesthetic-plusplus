//! Canonical JSON, hashes, seeds, reading and validating a scene, and diffs.
//!
//! Non-finite floats cannot reach the IR: JSON has none, and the DSL boundary
//! (`aes-dsl`) rejects NaN and infinities before deserializing.

use crate::schema::{Dsl, Shape, Ty, TypeDef};
use crate::{Diagnostic, Hash, IR_VERSION, Node, NodeId, Placement, Scene};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

crate::codes! {
    BAD_ID = "IR001" Error "Malformed id" "Ids match [a-z][a-z0-9_]*, e.g. \"hero\" or \"key_light\".";
    DUPLICATE_ID = "IR002" Error "Id used twice" "Give the scene and every node, camera, light, overlay, track and marker its own id.";
    UNKNOWN_SUPPORT = "IR003" Error "Placed on something that is not a node" "Place it on a node of this scene: place_on(x, pedestal).";
    SUPPORT_CYCLE = "IR004" Error "A node holds itself" "Nothing may rest on, or sit inside, something that rests on or contains it.";
    IR_VERSION_MISMATCH = "IR005" Error "Program built for another IR version" "Regenerate the prelude (cargo xtask gen) or use the engine it was built for.";
    NOT_A_SCENE = "IR006" Error "Value does not match the IR" "Build values with prelude functions, not by hand.";
    UNCARVED_CUTTER = "IR007" Error "A void cutter without a Carve placement" "Make cavities with ae.geo.carve_void(host, cutter, face).";
    STRAY_CARVE = "IR008" Error "A Carve placement on a node that is not a void cutter" "Only ae.geo.carve_void places with Carve; use place_on or at.";
    UNKNOWN_EDIT = "IR009" Error "A change to something the edited scene does not have" "Name what the scene has; ae.edit's `nodes` adds new ones.";
}

const HASH_CONTEXT: &str = "aesthetic++ 2026-12 ir hash v1";
const SEED_CONTEXT: &str = "aesthetic++ 2026-12 seed v1";

/// Canonical JSON: object keys sorted bytewise, no whitespace, `-0.0` written as `0.0`.
/// The same IR value gives the same bytes, whatever key order produced it.
pub fn canonical_json<T: Serialize>(v: &T) -> String {
    let v = serde_json::to_value(v).expect("IR types serialize to JSON");
    let mut out = String::new();
    write(&v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::from(k.as_str()).to_string());
                out.push(':');
                write(&o[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(x, out);
            }
            out.push(']');
        }
        Value::Number(n) if n.is_f64() && n.as_f64() == Some(0.0) => out.push_str("0.0"),
        other => out.push_str(&other.to_string()),
    }
}

/// blake3 of the canonical JSON.
pub fn ir_hash<T: Serialize>(v: &T) -> Hash {
    blake3::Hasher::new_derive_key(HASH_CONTEXT).update(canonical_json(v).as_bytes()).finalize()
}

/// Seed for one random parameter of one node: depends only on the node's id and the
/// parameter name, so editing anything else in the scene never reshuffles it.
pub fn seed(id: &NodeId, param: &str) -> u64 {
    let h = blake3::Hasher::new_derive_key(SEED_CONTEXT)
        .update(id.0.as_bytes())
        .update(&[0])
        .update(param.as_bytes())
        .finalize();
    u64::from_le_bytes(h.as_bytes()[..8].try_into().expect("32-byte hash"))
}

impl Scene {
    /// Reads a scene from its JSON value: an object built for another IR version is reported
    /// as that (`IR005`), anything else that is not a scene by its shape (`IR006`).
    pub fn from_value(v: Value) -> Result<Scene, Vec<Diagnostic>> {
        if let Some(ir) = v.get("ir").filter(|ir| ir.as_u64() != Some(u64::from(IR_VERSION))) {
            let msg = format!("IR version {ir}, but this engine reads {IR_VERSION}");
            return Err(vec![Diagnostic::new(&IR_VERSION_MISMATCH, Some("#ir".into()), msg)]);
        }
        serde_json::from_value(v).map_err(|e| vec![Diagnostic::new(&NOT_A_SCENE, None, e.to_string())])
    }

    /// Every node, depth first, with the group, CSG or void host that contains it.
    pub fn walk(&self) -> Vec<(&Node, Option<&NodeId>)> {
        fn go<'a>(n: &'a Node, parent: Option<&'a NodeId>, out: &mut Vec<(&'a Node, Option<&'a NodeId>)>) {
            out.push((n, parent));
            for c in n.children() {
                go(c, Some(&n.id), out);
            }
        }
        let mut out = vec![];
        for n in &self.nodes {
            go(n, None, &mut out);
        }
        out
    }

    /// The nodes each node depends on: the one that contains it and the one it rests on
    /// (`place_on`, `recess`). Nodes are resolved holders first, so the order of the node list
    /// carries no meaning. The scene must validate.
    pub fn holders(&self) -> Result<BTreeMap<&NodeId, Vec<&NodeId>>, Vec<Diagnostic>> {
        let errs = self.validate();
        if !errs.is_empty() {
            return Err(errs);
        }
        self.held()
    }

    /// `holders` for a scene that may not validate: supports must be nodes of this scene
    /// (`IR003`), and nothing may hold itself (`IR004`).
    fn held(&self) -> Result<BTreeMap<&NodeId, Vec<&NodeId>>, Vec<Diagnostic>> {
        let holders: BTreeMap<&NodeId, Vec<&NodeId>> =
            self.walk().into_iter().map(|(n, c)| (&n.id, c.into_iter().chain(n.support()).collect())).collect();
        let unknown: Vec<Diagnostic> = self
            .walk()
            .into_iter()
            .filter_map(|(n, _)| n.support().filter(|s| !holders.contains_key(s)).map(|s| (&n.id, s)))
            .map(|(id, s)| {
                let msg = format!("`{}` is placed on `{}`, which is not a node", id.0, s.0);
                Diagnostic::new(&UNKNOWN_SUPPORT, Some(id.0.clone()), msg)
            })
            .collect();
        if !unknown.is_empty() {
            return Err(unknown);
        }
        let cycles: Vec<Diagnostic> = holders
            .keys()
            .filter(|&&id| ancestors(&holders, id).contains(id))
            .map(|id| Diagnostic::new(&SUPPORT_CYCLE, Some(id.0.clone()), format!("`{}` holds itself", id.0)))
            .collect();
        if cycles.is_empty() { Ok(holders) } else { Err(cycles) }
    }

    /// Every id the scene declares, in a fixed order: the value of each field named `id`.
    /// References to ids use other field names (`target`, `on`, `cue`).
    fn declared_ids(&self) -> Vec<String> {
        let mut todo = vec![serde_json::to_value(self).expect("IR types serialize to JSON")];
        let mut ids = vec![];
        while let Some(v) = todo.pop() {
            match v {
                Value::Object(mut m) => {
                    if let Some(Value::String(id)) = m.remove("id") {
                        ids.push(id);
                    }
                    todo.extend(m.into_iter().map(|(_, v)| v));
                }
                Value::Array(items) => todo.extend(items),
                _ => {}
            }
        }
        ids
    }

    /// Structural checks the IR itself can answer: id syntax and uniqueness, supports that
    /// exist, nothing holding itself, Carve placements exactly on void cutters. Geometry and references to targets are checked later,
    /// by `aes-scene` and `aes-check`.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        for id in self.declared_ids() {
            if !valid_id(&id) {
                out.push(Diagnostic::new(&BAD_ID, Some(id.clone()), format!("bad id `{id}`")));
            }
            if seen.contains(&id) {
                out.push(Diagnostic::new(&DUPLICATE_ID, Some(id.clone()), format!("id `{id}` is used twice")));
            }
            seen.insert(id);
        }
        let cutters: BTreeSet<&NodeId> =
            self.walk().into_iter().flat_map(|(n, _)| n.voids.iter().map(|c| &c.id)).collect();
        for (n, _) in self.walk() {
            let id = Some(n.id.0.clone());
            match (cutters.contains(&n.id), matches!(n.placement, Some(Placement::Carve { .. }))) {
                (true, false) => out.push(Diagnostic::new(
                    &UNCARVED_CUTTER,
                    id,
                    format!("cutter `{}` has no Carve placement", n.id.0),
                )),
                (false, true) => {
                    out.push(Diagnostic::new(&STRAY_CARVE, id, format!("`{}` is not a void cutter", n.id.0)))
                }
                _ => {}
            }
        }
        if let Err(e) = self.held() {
            out.extend(e);
        }
        out
    }

    /// What changed between `self` and `after`, both of which must validate; empty exactly when
    /// their canonical JSON is equal. The keys:
    /// - a node id: the node's own content and what holds it, or the order of its children.
    ///   Adding or removing a node changes that node only.
    /// - `#field/<id>`: one item of a Scene list whose items have ids (`#overlays/title`).
    /// - `#field`: any other Scene field, or the order of such a list (`#nodes` for the
    ///   top-level nodes).
    pub fn diff(&self, after: &Scene) -> Result<BTreeSet<String>, Vec<Diagnostic>> {
        let errs: Vec<Diagnostic> = self.validate().into_iter().chain(after.validate()).collect();
        if !errs.is_empty() {
            return Err(errs);
        }
        let (a, b) = (self.keys(), after.keys());
        let mut out: BTreeSet<String> =
            a.hashes.keys().chain(b.hashes.keys()).filter(|k| a.hashes.get(*k) != b.hashes.get(*k)).cloned().collect();
        let kept = |v: &[String], other: &[String]| v.iter().filter(|i| other.contains(i)).cloned().collect::<Vec<_>>();
        for (key, x) in &a.order {
            if b.order.get(key).is_some_and(|y| kept(x, y) != kept(y, x)) {
                out.insert(key.clone());
            }
        }
        Ok(out)
    }

    /// Each key `diff` can name, with the keys a change to it falls under: a node's holders,
    /// transitively, and `#nodes`; a list item's `#field`. Edit scopes and locks match it.
    pub fn lineage(&self) -> Result<BTreeMap<String, BTreeSet<String>>, Vec<Diagnostic>> {
        let holders = self.holders()?;
        let keys = self.keys();
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for key in keys.hashes.keys().chain(keys.order.keys()) {
            let mut line = BTreeSet::from([key.clone()]);
            line.extend(keys.section.get(key).cloned());
            if let Some((id, _)) = holders.get_key_value(&NodeId(key.clone())) {
                line.extend(ancestors(&holders, id).into_iter().map(|i| i.0.clone()));
            }
            out.insert(key.clone(), line);
        }
        Ok(out)
    }

    /// The `diff` keys of this scene, read off the schema: the Scene's list of nodes, its
    /// lists of things with ids, and every other field.
    fn keys(&self) -> Keys {
        let mut k = Keys::default();
        let Value::Object(mut values) = serde_json::to_value(self).expect("IR types serialize to JSON") else {
            unreachable!("a Scene serializes to a JSON object")
        };
        let Shape::Record(fields) = &Scene::def().shape else { unreachable!("Scene is a record") };
        for f in fields.iter() {
            let field = format!("#{}", f.name);
            let v = values.remove(f.name).expect("every field serializes");
            match (&f.ty, v) {
                (Ty::List(Ty::Named(t)), _) if std::ptr::eq(t(), Node::def()) => {
                    let ids =
                        |nodes: &mut dyn Iterator<Item = &Node>| nodes.map(|n| n.id.0.clone()).collect::<Vec<_>>();
                    k.order.insert(field.clone(), ids(&mut self.nodes.iter()));
                    for (n, container) in self.walk() {
                        k.hashes.insert(n.id.0.clone(), ir_hash(&(n.shallow(), container)));
                        k.order.insert(n.id.0.clone(), ids(&mut n.children()));
                        k.section.insert(n.id.0.clone(), field.clone());
                    }
                }
                (Ty::List(Ty::Named(t)), Value::Array(items)) if has_id(t()) => {
                    let ids: Vec<String> = items.iter().map(|i| i["id"].as_str().expect("an id").to_string()).collect();
                    for (id, i) in ids.iter().zip(&items) {
                        let key = format!("{field}/{id}");
                        k.hashes.insert(key.clone(), ir_hash(i));
                        k.section.insert(key, field.clone());
                    }
                    k.order.insert(field, ids);
                }
                (_, v) => {
                    k.hashes.insert(field, ir_hash(&v));
                }
            }
        }
        k
    }
}

/// A scene's `diff` keys: hashes, the child order of each container, and the section each
/// node or list item falls under.
#[derive(Default)]
struct Keys {
    hashes: BTreeMap<String, Hash>,
    order: BTreeMap<String, Vec<String>>,
    section: BTreeMap<String, String>,
}

/// Whether every value of this type has an `id`.
fn has_id(t: &TypeDef) -> bool {
    match &t.shape {
        Shape::Record(fields) => fields.iter().any(|f| f.name == "id"),
        Shape::Union { variants, .. } => variants.iter().all(|v| v.fields.iter().any(|f| f.name == "id")),
        Shape::Newtype(_) | Shape::Choice(_) => false,
    }
}

/// Everything `id` depends on through `holders`, stopping at a repeat.
fn ancestors<'a>(holders: &BTreeMap<&'a NodeId, Vec<&'a NodeId>>, id: &'a NodeId) -> BTreeSet<&'a NodeId> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<&NodeId> = holders.get(id).cloned().unwrap_or_default();
    while let Some(h) = todo.pop() {
        if seen.insert(h) {
            todo.extend(holders.get(h).into_iter().flatten());
        }
    }
    seen
}

fn valid_id(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase())
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}
