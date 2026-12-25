//! The way back into Blender: a scene that came from a program there, changed here, is the same
//! changes on the Blender scene. What nothing touched keeps all of Blender's detail, image
//! textures and modifiers included.

use crate::bpy::{Affine, BlenderBpy, Source, Sources, compose, det, linear, trs, watts};
use crate::{Brief, DslEngine, Photos, SceneBackend, Shot};
use aes_assets::Registry;
use aes_geom::{Shape, add, cross, dot, length, normalize, scale, sub};
use aes_ir::{
    Diagnostic, Light, LightKind, Material, Modifier, NEUTRAL_KELVIN, Node, NodeId, NodeKind, Rgb, Scene, Sky,
};
use aes_scene::{CameraPose, Resolved, resolve};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The DSL on a scene that a Blender program makes: its pictures are Blender's own, taken of
/// that scene with the program's changes on it.
pub struct Blend<'a> {
    blender: &'a mut BlenderBpy,
    program: String,
    start: Resolved,
    sources: Sources,
    /// Holds Blender's scene as the one a program may edit.
    pub dsl: DslEngine,
}

impl<'a> Blend<'a> {
    /// Brings out the scene `program` makes, and the DSL program to start from
    /// (`DslEngine::editing`). None when it cannot be, with why in `out`.
    pub fn open(
        blender: &'a mut BlenderBpy,
        program: &str,
        assets: &mut Registry,
        out: &mut Vec<Diagnostic>,
    ) -> Option<(Self, String)> {
        let scene = blender.scene(program, assets, out)?;
        let start = resolve(&scene, assets, out)?;
        let sources = blender.sources.clone();
        let (dsl, begin) = DslEngine::editing(scene);
        Some((Self { blender, program: program.to_owned(), start, sources, dsl }, begin))
    }

    /// Writes Blender's scene as a .blend file, with the changes that make it `scene`.
    pub fn save(&mut self, scene: &Resolved, to: &Path) -> Result<(), String> {
        let patch = self.patch(scene)?;
        self.blender.save(&self.program, &patch, to)
    }

    fn patch(&self, scene: &Resolved) -> Result<Value, String> {
        patch(&self.start, scene, &self.sources, &self.blender.dir).map_err(|e| e.to_string())
    }
}

impl SceneBackend for Blend<'_> {
    fn language(&self, brief: &Brief) -> String {
        self.dsl.language(brief)
    }

    fn scene(&mut self, program: &str, assets: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene> {
        self.dsl.scene(program, assets, out)
    }

    fn explain(&self, program: &str, diags: &mut [Diagnostic]) {
        self.dsl.explain(program, diags);
    }

    fn photos(&mut self, _: &str, scene: &Resolved, cameras: Option<&[&str]>, shot: &Shot) -> Option<Photos> {
        let patch = self.patch(scene);
        Some(patch.and_then(|patch| self.blender.render(&self.program, Some(&patch), cameras, shot)))
    }
}

/// What turns the Blender scene behind `start` into one behind `end`, for `blender/patch.py`.
/// New meshes go to files in `dir`.
/// - A node that moved moves its object, by the same step in the world. One that is only
///   stretched stretches its object.
/// - A node whose shape changed, or a new one, becomes a mesh of its own, and hides the object
///   it was. An object is replaced as a whole, all its materials' parts together.
/// - A material changes only in the parameters that differ.
/// - Lights, the camera's pose, lens and focus, a uniform world, the exposure and the view
///   transform follow.
// ponytail: the rest pose alone. Motion, text overlays, an HDRI and the rest of the grade stay
// behind; BlenderGym and BlenderBench compare stills.
pub fn patch(start: &Resolved, end: &Resolved, sources: &Sources, dir: &Path) -> std::io::Result<Value> {
    let nodes = |r: &Resolved| -> BTreeMap<NodeId, Node> {
        r.scene
            .walk()
            .into_iter()
            .filter(|(n, _)| r.rest.contains_key(&n.id))
            .map(|(n, _)| (n.id.clone(), n.clone()))
            .collect()
    };
    let (was, now) = (nodes(start), nodes(end));
    // Each object's node: the group its parts are in, or its one mesh.
    let mut home: BTreeMap<&str, &NodeId> = BTreeMap::new();
    for id in was.keys() {
        if let Some(s) = sources.get(id) {
            let first = home.entry(&s.name).or_insert(id);
            *first = if s.part.is_none() { id } else { *first };
        }
    }
    let step = |id: &NodeId| compose(&pose(end, id), &inverse(&pose(start, id)));
    // The objects whose mesh no longer is what Blender has, and how far each is only stretched.
    let mut remade: BTreeSet<&str> = BTreeSet::new();
    let mut gone: BTreeSet<&str> = BTreeSet::new();
    let mut stretched: BTreeMap<&NodeId, [f64; 3]> = BTreeMap::new();
    for (id, before) in &was {
        let Some(source) = sources.get(id) else { continue };
        match now.get(id) {
            None => {
                gone.insert(&source.name);
            }
            Some(after) if drawn(start, id) => {
                let at_home = home[source.name.as_str()];
                // A part moves with its object, or not at all.
                let apart = now.contains_key(at_home) && !near(&step(id), &step(at_home));
                match stretch(before, after) {
                    Some(by) if by == [1.0; 3] && !apart => {}
                    Some(by) if at_home == id => {
                        stretched.insert(id, by);
                    }
                    _ => {
                        remade.insert(&source.name);
                    }
                }
            }
            _ => {}
        }
    }
    let shown = |id: &NodeId| sources.get(id).is_some_and(|s| !remade.contains(s.name.as_str()));

    let mut moves = vec![];
    let mut morphs: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    let mut worn: Vec<(&Source, Material, Material)> = vec![];
    for (id, after) in &now {
        let (Some(before), Some(source)) = (was.get(id), sources.get(id)) else { continue };
        if home[source.name.as_str()] == id {
            let by = stretched.get(id).copied().unwrap_or([1.0; 3]);
            let to = compose(&pose(end, id), &trs([0.0; 3], [0.0, 0.0, 0.0, 1.0], by));
            let step = compose(&to, &inverse(&pose(start, id)));
            if !near(&step, &IDENTITY) {
                moves.push(json!({"name": source.name, "by": rows(&step)}));
            }
        }
        if let (NodeKind::Asset { morphs: old, .. }, NodeKind::Asset { morphs: new, .. }) = (&before.kind, &after.kind)
        {
            let weight =
                |of: &[aes_ir::Morph], name: &str| of.iter().rfind(|m| m.name == name).map_or(0.0, |m| m.weight);
            for m in old.iter().chain(new) {
                if weight(old, &m.name) != weight(new, &m.name) {
                    morphs.entry(&source.name).or_default().insert(m.name.clone(), json!(weight(new, &m.name)));
                }
            }
        }
        if drawn(start, id) && shown(id) {
            let (old, new) = (&start.shapes[id].materials[0], &end.shapes[id].materials[0]);
            worn.push((source, old.clone(), new.clone()));
        }
    }

    let mut meshes = vec![];
    for (id, shape) in &end.shapes {
        if shape.mesh.triangles.is_empty() || was.contains_key(id) && shown(id) {
            continue;
        }
        let kept = |k: usize| {
            let old = start.shapes.get(id)?.materials.get(k)?;
            sources.get(id)?.material.clone().filter(|_| old == &shape.materials[k])
        };
        let materials: Vec<Value> = (0..shape.materials.len())
            .map(|k| json!({"keep": kept(k), "params": params(&shape.materials[k])}))
            .collect();
        let file = dir.join(format!("{}.mesh", id.0));
        write_mesh(shape, &file)?;
        meshes.push(json!({
            "name": id.0, "file": file, "vertices": shape.mesh.positions.len(), "triangles": shape.mesh.triangles.len(),
            "materials": materials, "matrix": rows(&pose(end, id)),
        }));
    }

    Ok(json!({
        "moves": moves,
        "hide": remade.union(&gone).collect::<Vec<_>>(),
        "morphs": morphs.iter().map(|(name, weights)| json!({"name": name, "weights": weights})).collect::<Vec<_>>(),
        "lights": lights(start, end, sources),
        "meshes": meshes,
        "materials": materials(&worn),
        "camera": camera(start, end),
        "world": world(start, end),
        "exposure": end.scene.look.grade.exposure - start.scene.look.grade.exposure,
        "tonemap": Some(end.scene.look.grade.tonemap).filter(|t| *t != start.scene.look.grade.tonemap),
    }))
}

fn drawn(r: &Resolved, id: &NodeId) -> bool {
    r.shapes.get(id).is_some_and(|s| !s.mesh.triangles.is_empty())
}

/// How far `after` is `before` stretched along its axes; None when its shape is another.
/// Weights of the same mesh's blend shapes are not a change of shape here.
fn stretch(before: &Node, after: &Node) -> Option<[f64; 3]> {
    let mut by = [1.0; 3];
    let more = after.modifiers.strip_prefix(before.modifiers.as_slice())?;
    for m in more {
        let Modifier::Stretch { by: s } = m else { return None };
        by = std::array::from_fn(|k| by[k] * s[k]);
    }
    let bare = |n: &Node| {
        let mut kind = n.kind.clone();
        match &mut kind {
            NodeKind::Asset { morphs, .. } => morphs.clear(),
            NodeKind::Group { children } => children.clear(),
            _ => {}
        }
        kind
    };
    (bare(before) == bare(after) && before.bevel == after.bevel && before.voids == after.voids).then_some(by)
}

/// Materials to change, each once: everything that wears a Blender material when all of it
/// changes to the same, else the objects that do.
fn materials(worn: &[(&Source, Material, Material)]) -> Vec<Value> {
    let mut out: Vec<(Option<&str>, &Material, &Material, Vec<&Source>)> = vec![];
    for (source, old, new) in worn.iter().filter(|(_, old, new)| old != new) {
        let name = source.material.as_deref();
        match out.iter_mut().find(|(n, _, made, _)| *n == name && made == &new) {
            Some((.., on)) => on.push(source),
            None => out.push((name, old, new, vec![source])),
        }
    }
    out.iter()
        .map(|(name, old, new, on)| {
            let wearers = worn.iter().filter(|(s, ..)| s.material.as_deref() == *name).count();
            let (was, now) = (params(old), params(new));
            let mut changed: BTreeSet<&str> = now.keys().filter(|k| was[*k] != now[*k]).map(String::as_str).collect();
            // A layer that was not there shows with everything it is.
            for (weight, layer) in [
                ("coat_weight", "coat_"),
                ("fuzz_weight", "fuzz_"),
                ("subsurface_weight", "subsurface_"),
                ("transmission_weight", "transmission_"),
                ("emission_luminance", "emission_"),
            ] {
                if changed.contains(weight) && was[weight] == constant(0.0) {
                    changed.extend(now.keys().filter(|k| k.starts_with(layer)).map(String::as_str));
                }
            }
            json!({
                "name": name, "params": now, "changed": changed,
                "everywhere": name.is_some() && wearers == on.len(),
                "on": on.iter().map(|s| json!([s.name, s.part.unwrap_or(0)])).collect::<Vec<_>>(),
            })
        })
        .collect()
}

fn constant(v: f64) -> Value {
    json!({"kind": "constant", "value": v})
}

/// A material's parameters as fields with Rec.709 colors, by `blender/shaders.py`'s names.
fn params(m: &Material) -> Map<String, Value> {
    let tint = |c: Rgb| json!({"kind": "tint", "color": rec709(c)});
    let shown = m.base_color.0.map(|c| c * m.base_weight);
    let mut out = Map::new();
    let mut put = |key: &str, v: Value| out.insert(key.to_owned(), v);
    put("base_color", tint(Rgb(shown)));
    put("base_metalness", constant(m.base_metalness));
    put("specular_weight", constant(m.specular_weight));
    put("specular_color", tint(m.specular_color));
    put("specular_roughness", constant(m.specular_roughness));
    put("specular_roughness_anisotropy", constant(m.specular_roughness_anisotropy));
    put("specular_ior", constant(m.specular_ior));
    put("transmission_weight", constant(m.transmission_weight));
    put("transmission_color", tint(m.transmission_color));
    put("subsurface_weight", constant(m.subsurface_weight));
    put("subsurface_color", tint(m.subsurface_color));
    put("subsurface_radius", constant(m.subsurface_radius.0));
    put("subsurface_radius_scale", json!({"kind": "tint", "color": m.subsurface_radius_scale.0}));
    put("fuzz_weight", constant(m.fuzz_weight));
    put("fuzz_color", tint(m.fuzz_color));
    put("fuzz_roughness", constant(m.fuzz_roughness));
    put("coat_weight", constant(m.coat_weight));
    put("coat_color", tint(m.coat_color));
    put("coat_roughness", constant(m.coat_roughness));
    put("coat_ior", constant(m.coat_ior));
    put("thin_film_thickness", constant(m.thin_film_thickness.0 * m.thin_film_weight));
    put("thin_film_ior", constant(m.thin_film_ior));
    put("emission_color", tint(m.emission_color));
    put("emission_luminance", constant(m.emission_luminance));
    put("geometry_opacity", constant(m.geometry_opacity));
    put("height", constant(0.0));
    put("height_weight", constant(m.height_weight.unwrap_or(1.0)));
    for v in &m.varying {
        let mut field = serde_json::to_value(&v.field).expect("the IR serializes");
        to_rec709(&mut field);
        let param = serde_json::to_value(v.param).expect("the IR serializes");
        put(param.as_str().expect("a parameter's name"), field);
    }
    // Principled has one base color for what it reflects, scatters and lets through.
    let varies = |p: aes_ir::VaryParam| m.varying.iter().any(|v| v.param == p);
    if m.transmission_weight == 1.0 && !varies(aes_ir::VaryParam::TransmissionWeight) {
        let through = out["transmission_color"].clone();
        out["base_color"] = through;
    } else if m.subsurface_weight == 1.0 {
        let under = out["subsurface_color"].clone();
        out["base_color"] = under;
    }
    out
}

fn rec709(c: Rgb) -> [f64; 3] {
    let [r, g, b] = c.0;
    if r == g && g == b { c.0 } else { c.to_rec709().map(|v| v.max(0.0)) }
}

fn to_rec709(v: &mut Value) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(to_rec709),
        Value::Object(fields) => {
            if let Some(c) = fields.get("color").and_then(|c| serde_json::from_value::<Rgb>(c.clone()).ok()) {
                fields.insert("color".into(), json!(rec709(c)));
            }
            fields.values_mut().for_each(to_rec709);
        }
        _ => {}
    }
}

/// A light as Blender has one: where it stands, where it shines, its type and the settings of
/// that type.
struct Lamp {
    at: [f64; 3],
    ahead: [f64; 3],
    kind: &'static str,
    set: Map<String, Value>,
}

fn lamp(r: &Resolved, l: &Light) -> Lamp {
    let (at, toward) = r.stand(&r.rest_frame(), l);
    let (white, own) = (aes_render::blackbody(NEUTRAL_KELVIN), aes_render::blackbody(l.kelvin));
    let gel = l.color.map_or([1.0; 3], |c| c.0);
    let color = rec709(Rgb([0, 1, 2].map(|k| own[k] / white[k] * gel[k])));
    let mut set = Map::new();
    set.insert("energy".into(), json!(l.exposure.exp2() * watts(&l.kind)));
    set.insert("color".into(), json!(color));
    let mut put = |key: &str, v: Value| set.insert(key.to_owned(), v);
    let kind = match &l.kind {
        LightKind::Sun { angle } => {
            put("angle", json!(angle.0));
            "SUN"
        }
        LightKind::Area { size, .. } => {
            put("shape", json!("RECTANGLE"));
            put("size", json!(size[0].0));
            put("size_y", json!(size[1].0));
            "AREA"
        }
        LightKind::Point { radius, .. } => {
            put("shadow_soft_size", json!(radius.0));
            "POINT"
        }
        LightKind::Spot { radius, cone, blend, .. } => {
            put("shadow_soft_size", json!(radius.0));
            put("spot_size", json!(cone.0));
            put("spot_blend", json!(blend));
            "SPOT"
        }
    };
    Lamp { at, ahead: scale(toward, -1.0), kind, set }
}

fn lights(start: &Resolved, end: &Resolved, sources: &Sources) -> Vec<Value> {
    let (before, after) = (&start.scene.look.lights, &end.scene.look.lights);
    let mut out = vec![];
    for l in after {
        let new = lamp(end, l);
        let old = before.iter().find(|b| b.id == l.id).zip(sources.get(&l.id)).map(|(b, s)| (lamp(start, b), &s.name));
        match old {
            Some((old, name)) => {
                let turned = length(sub(new.ahead, old.ahead)) > 1e-9;
                let there = if turned { between(old.ahead, new.ahead) } else { IDENTITY };
                let step = compose(&shifted(new.at), &compose(&there, &shifted(scale(old.at, -1.0))));
                let sized = old.kind == new.kind;
                let set: Map<String, Value> =
                    new.set.into_iter().filter(|(k, v)| !sized || old.set.get(k) != Some(v)).collect();
                let matrix = (!near(&step, &IDENTITY)).then(|| rows(&step));
                if !set.is_empty() || matrix.is_some() {
                    out.push(json!({"name": name, "new": false, "kind": new.kind, "matrix": matrix, "set": set}));
                }
            }
            None => {
                let matrix = stood(&facing(new.at, new.ahead));
                out.push(json!({"name": l.id.0, "new": true, "kind": new.kind, "matrix": matrix, "set": new.set}));
            }
        }
    }
    for l in before.iter().filter(|b| !after.iter().any(|a| a.id == b.id)) {
        if let Some(s) = sources.get(&l.id) {
            let kind = lamp(start, l).kind;
            out.push(json!({"name": s.name, "new": false, "kind": kind, "matrix": null, "set": {"energy": 0.0}}));
        }
    }
    out
}

fn camera(start: &Resolved, end: &Resolved) -> Option<Value> {
    let (old, new) = (&start.rest_camera, &end.rest_camera);
    let frame = |c: &CameraPose| {
        let (r, u, f) = c.basis();
        [r, u, scale(f, -1.0), c.eye]
    };
    let matrix = (!near(&frame(old), &frame(new))).then(|| stood(&frame(new)));
    let [w, h] = end.scene.output.resolution.map(f64::from);
    let shift = [0, 1].map(|k| (new.shift[k] - old.shift[k]) * w / w.max(h));
    let focused = old.fstop != new.fstop || (new.fstop.is_some() && matrix.is_some());
    let fstop = focused.then(|| new.fstop.unwrap_or(0.0));
    let same = matrix.is_none() && old.lens == new.lens && shift == [0.0; 2] && fstop.is_none();
    (!same).then(|| {
        let focus = length(sub(new.target, new.eye));
        json!({"matrix": matrix, "zoom": new.lens / old.lens, "shift": shift, "fstop": fstop, "focus": focus})
    })
}

fn world(start: &Resolved, end: &Resolved) -> Option<Value> {
    let (old, new) = (&start.scene.look.environment, &end.scene.look.environment);
    match &new.sky {
        Sky::Flat { color } if old != new => Some(json!({
            "color": rec709(*color), "strength": new.exposure.exp2(), "backdrop": new.backdrop.map(rec709),
            "seen": new.visible || new.backdrop.is_some(),
        })),
        _ => None,
    }
}

fn write_mesh(shape: &Shape, file: &Path) -> std::io::Result<()> {
    let m = &shape.mesh;
    let turned = |v: &[f32; 3]| [v[0], -v[2], v[1]];
    let mut out: Vec<u8> = vec![];
    for v in m.positions.iter().chain(&m.normals).flat_map(turned) {
        out.extend(v.to_le_bytes());
    }
    for i in m.triangles.iter().flatten().chain(&m.parts) {
        out.extend(i.to_le_bytes());
    }
    for v in m.uvs.iter().flat_map(|uv| [uv[0], 1.0 - uv[1]]) {
        out.extend(v.to_le_bytes());
    }
    std::fs::write(file, out)
}

const IDENTITY: Affine = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

fn pose(r: &Resolved, id: &NodeId) -> Affine {
    let p = &r.rest[id];
    trs(p.translation, p.rotation, [p.scale; 3])
}

fn shifted(by: [f64; 3]) -> Affine {
    [IDENTITY[0], IDENTITY[1], IDENTITY[2], by]
}

fn near(a: &Affine, b: &Affine) -> bool {
    a.iter().zip(b).all(|(a, b)| length(sub(*a, *b)) < 1e-7)
}

fn inverse(a: &Affine) -> Affine {
    let d = det(a);
    let rows = [cross(a[1], a[2]), cross(a[2], a[0]), cross(a[0], a[1])].map(|r| scale(r, 1.0 / d));
    let col = |k: usize| [rows[0][k], rows[1][k], rows[2][k]];
    let turn = [col(0), col(1), col(2), [0.0; 3]];
    [turn[0], turn[1], turn[2], scale(linear(&turn, a[3]), -1.0)]
}

/// The shortest turn from one direction to another.
fn between(a: [f64; 3], b: [f64; 3]) -> Affine {
    let (from, to) = (facing([0.0; 3], a), facing([0.0; 3], b));
    let axis = cross(a, b);
    if length(axis) < 1e-9 {
        return compose(&to, &inverse(&from));
    }
    let (side, along) = (normalize(axis), dot(a, b).clamp(-1.0, 1.0));
    let sin = length(axis);
    let turn =
        |v: [f64; 3]| add(add(scale(v, along), scale(cross(side, v), sin)), scale(side, dot(side, v) * (1.0 - along)));
    [turn(IDENTITY[0]), turn(IDENTITY[1]), turn(IDENTITY[2]), [0.0; 3]]
}

/// A frame at `at` that looks along `ahead`, its -Z, with its head up.
fn facing(at: [f64; 3], ahead: [f64; 3]) -> Affine {
    let back = scale(normalize(ahead), -1.0);
    let right = cross([0.0, 1.0, 0.0], back);
    let right = if length(right) < 1e-6 { [1.0, 0.0, 0.0] } else { normalize(right) };
    [right, cross(back, right), back, at]
}

/// A transform of this frame, +Y up, as a matrix of Blender's, +Z up, row by row: what turns
/// Blender's axes into these comes first, and what turns them back last.
fn rows(a: &Affine) -> [[f64; 4]; 4] {
    // Blender's y is -z here, and its z is y.
    stood(&[a[0], scale(a[2], -1.0), a[1], a[3]])
}

/// Where a camera or a light stands, as a matrix of Blender's: both look along their own -Z
/// with +Y up there as here, so only the world's axes turn.
fn stood(a: &Affine) -> [[f64; 4]; 4] {
    let mut out = [[0.0, 0.0, 0.0, 1.0]; 4];
    for (k, v) in a.iter().enumerate() {
        (out[0][k], out[1][k], out[2][k]) = (v[0], -v[2], v[1]);
    }
    out
}
