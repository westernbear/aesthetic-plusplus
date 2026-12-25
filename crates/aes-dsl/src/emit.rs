//! IR to program: a scene written back as the language's own IR classes.

use aes_ir::schema::{Dsl, Field, Shape, Ty, TypeDef};
use aes_ir::{Edits, Material, Node, NodeKind, Placement, Pose, Scene, Wear, Weigh};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A program that compiles to `scene`. Every value is built by keyword from its
/// `aesthetic._ir` class. Each node is a statement of its own, named by its id, after the
/// nodes it holds; each distinct material is one, `DEFAULT_MATERIAL` with what differs
/// replaced.
// ponytail: the IR's classes, not the prelude's builders; the LLM edits it as written.
// Emitting `ae.geo.*` calls would read better but needs an inverse for every builder.
pub fn emit(scene: &Scene) -> String {
    program(serde_json::to_value(scene).expect("the IR serializes"), Scene::def())
}

/// How long the program `outline` writes may be.
const OUTLINE: usize = 12 << 10;

/// For a scene too large for `emit`: a program that edits the scene called `base` and changes
/// nothing, but writes out what is there to change, as far as `OUTLINE` goes: the camera, the
/// look, the lights, blend shapes, then node by node from the top level down where each stands
/// and what it wears.
pub fn outline(base: &str, scene: &Scene) -> String {
    let look = &scene.look;
    let mut edits = Edits {
        base: base.to_owned(),
        remove: vec![],
        nodes: vec![],
        poses: vec![],
        wear: vec![],
        weigh: vec![],
        lights: look.lights.clone(),
        camera: Some(scene.camera.clone()),
        lens: Some(look.lens),
        fstop: look.fstop,
        environment: Some(look.environment.clone()),
        grade: Some(look.grade.clone()),
        constraints: vec![],
        motion: None,
        overlays: vec![],
    };
    let program = |edits: &Edits| program(serde_json::to_value(edits).expect("the IR serializes"), Edits::def());
    let fits = |edits: &Edits| program(edits).len() <= OUTLINE;
    while !fits(&edits) && edits.lights.pop().is_some() {}
    // From the top level down, each level in the scene's order.
    let mut nodes: Vec<&Node> = scene.nodes.iter().collect();
    let mut at = 0;
    while at < nodes.len() {
        nodes.extend(nodes[at].children());
        at += 1;
    }
    for n in &nodes {
        if let NodeKind::Asset { morphs, .. } = &n.kind
            && !morphs.is_empty()
        {
            edits.weigh.push(Weigh { node: n.id.clone(), morphs: morphs.clone() });
            if !fits(&edits) {
                edits.weigh.pop();
            }
        }
    }
    let mut left = vec![];
    for n in &nodes {
        let before = (edits.poses.len(), edits.wear.len());
        if let Some(Placement::At { position, rotation }) = &n.placement {
            let (position, rotation) = (Some(*position), Some(*rotation));
            edits.poses.push(Pose { node: n.id.clone(), position, rotation, stretch: None });
        }
        if let Some(material) = &n.material {
            edits.wear.push(Wear { node: n.id.clone(), material: material.clone() });
        }
        if !left.is_empty() || !fits(&edits) {
            edits.poses.truncate(before.0);
            edits.wear.truncate(before.1);
            left.push(n.id.0.as_str());
        }
    }
    let mut more = String::new();
    if !left.is_empty() {
        let mut ids = left.join(" ");
        if ids.len() > 2000 {
            ids.truncate(ids[..2000].rfind(' ').unwrap_or(0));
            ids += " ...";
        }
        more = format!("# {} more of its {} nodes, not written out here: {ids}\n", left.len(), nodes.len());
    }
    format!("# The scene \"{base}\" has all of this already; change what should differ.\n{more}{}", program(&edits))
}

fn program(value: Value, def: &'static TypeDef) -> String {
    let mut e = Emitter {
        imports: BTreeSet::new(),
        default: serde_json::to_value(Material::DEFAULT).expect("the IR serializes"),
        statements: vec![],
        taken: BTreeSet::from(["scene".to_owned()]),
        materials: BTreeMap::new(),
    };
    let body = e.named(&value, def, 0);
    let imports: Vec<&str> = e.imports.into_iter().collect();
    let statements: String = e.statements.iter().map(|s| s.clone() + "\n").collect();
    format!("from aesthetic._ir import {}\n\n{statements}scene = {body}\n", imports.join(", "))
}

struct Emitter {
    imports: BTreeSet<&'static str>,
    default: Value,
    /// `name = value` lines, each before its first use.
    statements: Vec<String>,
    /// Names given so far; the imports never clash, being capitalized.
    taken: BTreeSet<String>,
    /// Each material's text and the name it was given.
    materials: BTreeMap<String, String>,
}

/// Width before a call or tuple breaks one item per line.
const WIDTH: usize = 100;

/// The language's keywords (`syntax.rs`), which no name may be.
const KEYWORDS: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else",
    "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not",
    "or", "pass", "raise", "return", "try", "type", "while", "with", "yield",
];

impl Emitter {
    fn value(&mut self, v: &Value, ty: &Ty, depth: usize) -> String {
        match ty {
            Ty::Float => float(v),
            Ty::Int => v.to_string(),
            Ty::Bool => if v.as_bool() == Some(true) { "True" } else { "False" }.to_owned(),
            // JSON's escapes are Python's.
            Ty::Str => v.to_string(),
            Ty::Option(inner) => {
                if v.is_null() {
                    "None".to_owned()
                } else {
                    self.value(v, inner, depth)
                }
            }
            Ty::List(inner) | Ty::Array(inner, _) => {
                let items: Vec<String> = v
                    .as_array()
                    .expect("a list in the IR's JSON")
                    .iter()
                    .map(|x| self.value(x, inner, depth + 1))
                    .collect();
                if items.len() == 1 { format!("({},)", items[0]) } else { layout("", &items, depth) }
            }
            Ty::Named(def) => self.named(v, def(), depth),
        }
    }

    fn named(&mut self, v: &Value, def: &'static TypeDef, depth: usize) -> String {
        match &def.shape {
            // Ids are string literals; choices are their tags.
            Shape::Newtype(Ty::Str) | Shape::Choice(_) => v.to_string(),
            Shape::Newtype(inner) => {
                self.imports.insert(def.name);
                format!("{}({})", def.name, self.value(v, inner, depth))
            }
            Shape::Record(fields) if def.name == "Material" => self.material(v, fields),
            Shape::Record(fields) if def.name == "Node" => {
                let node = self.call("Node", fields, v, 0);
                self.statement(v["id"].as_str().expect("a node's id"), node)
            }
            Shape::Record(fields) => self.call(def.name, fields, v, depth),
            Shape::Union { tag, variants } => {
                let t = v[*tag].as_str().expect("a union's tag");
                let variant = variants.iter().find(|x| x.tag == t).expect("a known variant");
                self.call(variant.name, variant.fields, v, depth)
            }
        }
    }

    fn call(&mut self, name: &'static str, fields: &[Field], v: &Value, depth: usize) -> String {
        self.imports.insert(name);
        let args: Vec<String> = fields
            .iter()
            .filter(|f| !defaulted(&f.ty, &v[f.name]))
            .map(|f| format!("{}={}", f.name, self.value(&v[f.name], &f.ty, depth + 1)))
            .collect();
        layout(name, &args, depth)
    }

    fn material(&mut self, v: &Value, fields: &[Field]) -> String {
        self.imports.insert("DEFAULT_MATERIAL");
        let changed: Vec<&Field> = fields.iter().filter(|f| v[f.name] != self.default[f.name]).collect();
        if changed.is_empty() {
            return "DEFAULT_MATERIAL".to_owned();
        }
        let args: Vec<String> =
            changed.iter().map(|f| format!("{}={}", f.name, self.value(&v[f.name], &f.ty, 1))).collect();
        let text = layout("DEFAULT_MATERIAL.replace", &args, 0);
        if let Some(name) = self.materials.get(&text) {
            return name.clone();
        }
        let name = self.statement(&format!("material_{}", self.materials.len() + 1), text.clone());
        self.materials.insert(text, name.clone());
        name
    }

    /// Adds `name = value`, `name` made unique and not a keyword, and returns the name.
    fn statement(&mut self, want: &str, value: String) -> String {
        let mut name = want.to_owned();
        while KEYWORDS.contains(&name.as_str()) || self.taken.contains(&name) {
            name.push('_');
        }
        self.taken.insert(name.clone());
        self.statements.push(format!("{name} = {value}"));
        name
    }
}

/// What a constructor gives a field it is not passed (`native::omitted`).
fn defaulted(ty: &Ty, v: &Value) -> bool {
    match ty {
        Ty::Option(_) => v.is_null(),
        Ty::List(_) => v.as_array().is_some_and(Vec::is_empty),
        _ => false,
    }
}

/// The shortest text that reads back as the same f64.
fn float(v: &Value) -> String {
    format!("{:?}", v.as_f64().expect("a number in the IR's JSON"))
}

/// `name(a, b)` on one line when it fits, else one item a line.
fn layout(name: &str, items: &[String], depth: usize) -> String {
    let flat = format!("{name}({})", items.join(", "));
    if flat.len() + 4 * depth <= WIDTH && !flat.contains('\n') {
        return flat;
    }
    let pad = "    ".repeat(depth + 1);
    let lines: Vec<String> = items.iter().map(|i| format!("{pad}{i},")).collect();
    format!("{name}(\n{}\n{})", lines.join("\n"), "    ".repeat(depth))
}
