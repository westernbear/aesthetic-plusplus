//! Changes to a scene, for one too large to write out as a program.

use crate::canon::{NOT_A_SCENE, UNKNOWN_EDIT};
use crate::{
    Angle, Camera, Clip, Constraint, Diagnostic, Environment, Grade, Length, Light, Material, Modifier, Morph, Node,
    NodeId, NodeKind, Placement, Scene, TextOverlay, dsl,
};

/// A scene that exists already, with changes. What no change names stays as it is.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Edits {
    /// The scene's name where the program runs.
    pub base: String,
    /// Nodes taken out, with everything in them. This comes before all other changes.
    pub remove: Vec<NodeId>,
    /// New nodes at the top level. One with the id of a node of the scene takes its place.
    pub nodes: Vec<Node>,
    pub poses: Vec<Pose>,
    pub wear: Vec<Wear>,
    pub weigh: Vec<Weigh>,
    /// New lights, or by id in place of the scene's.
    pub lights: Vec<Light>,
    pub camera: Option<Camera>,
    pub lens: Option<Length>,
    pub fstop: Option<f64>,
    pub environment: Option<Environment>,
    pub grade: Option<Grade>,
    /// More constraints; the scene's stay.
    pub constraints: Vec<Constraint>,
    /// In place of all the scene's motion.
    pub motion: Option<Clip>,
    /// More texts, or by id in place of the scene's.
    pub overlays: Vec<TextOverlay>,
}

/// Another pose for a node, in the frame of what holds it. What is None stays.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    pub node: NodeId,
    pub position: Option<[Length; 3]>,
    pub rotation: Option<[Angle; 3]>,
    /// Times its size along its own axes.
    pub stretch: Option<[f64; 3]>,
}

/// Another material for a node.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Wear {
    pub node: NodeId,
    pub material: Material,
}

/// Other weights for some of an imported mesh's blend shapes; the rest stay.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Weigh {
    pub node: NodeId,
    pub morphs: Vec<Morph>,
}

impl Edits {
    /// Reads them from their JSON value (`IR006`).
    pub fn from_value(v: serde_json::Value) -> Result<Edits, Vec<Diagnostic>> {
        serde_json::from_value(v).map_err(|e| vec![Diagnostic::new(&NOT_A_SCENE, None, e.to_string())])
    }

    /// `base` with the changes made. Each must name something `base` has (`IR009`); the
    /// result still has to validate.
    pub fn apply(&self, base: &Scene) -> Result<Scene, Vec<Diagnostic>> {
        let mut scene = base.clone();
        let mut lost = vec![];
        let mut unknown = |id: &NodeId, what: &str| {
            let message = format!("`{}` is no {what} of `{}`", id.0, self.base);
            lost.push(Diagnostic::new(&UNKNOWN_EDIT, Some(id.0.clone()), message));
        };
        for id in &self.remove {
            if !take(&mut scene.nodes, id) {
                unknown(id, "node");
            }
        }
        for node in &self.nodes {
            match find(&mut scene.nodes, &node.id) {
                Some(old) => *old = node.clone(),
                None => scene.nodes.push(node.clone()),
            }
        }
        for m in &self.poses {
            let Some(node) = find(&mut scene.nodes, &m.node) else {
                unknown(&m.node, "node");
                continue;
            };
            if m.position.is_some() || m.rotation.is_some() {
                let (at, turned) = match &node.placement {
                    Some(Placement::At { position, rotation }) => (*position, *rotation),
                    _ => ([Length(0.0); 3], [Angle(0.0); 3]),
                };
                let (position, rotation) = (m.position.unwrap_or(at), m.rotation.unwrap_or(turned));
                node.placement = Some(Placement::At { position, rotation });
            }
            node.modifiers.extend(m.stretch.map(|by| Modifier::Stretch { by }));
        }
        for w in &self.wear {
            match find(&mut scene.nodes, &w.node) {
                Some(node) => node.material = Some(w.material.clone()),
                None => unknown(&w.node, "node"),
            }
        }
        for w in &self.weigh {
            match find(&mut scene.nodes, &w.node).map(|n| &mut n.kind) {
                Some(NodeKind::Asset { morphs, .. }) => {
                    for new in &w.morphs {
                        match morphs.iter_mut().find(|m| m.name == new.name) {
                            Some(old) => old.weight = new.weight,
                            None => morphs.push(new.clone()),
                        }
                    }
                }
                _ => unknown(&w.node, "imported mesh"),
            }
        }
        put(&mut scene.look.lights, &self.lights, |l| &l.id);
        put(&mut scene.overlays, &self.overlays, |o| &o.id);
        scene.constraints.extend(self.constraints.iter().cloned());
        let look = &mut scene.look;
        look.lens = self.lens.unwrap_or(look.lens);
        look.fstop = self.fstop.or(look.fstop);
        if let Some(environment) = &self.environment {
            look.environment = environment.clone();
        }
        if let Some(grade) = &self.grade {
            look.grade = grade.clone();
        }
        if let Some(camera) = &self.camera {
            scene.camera = camera.clone();
        }
        if self.motion.is_some() {
            scene.motion = self.motion.clone();
        }
        if lost.is_empty() { Ok(scene) } else { Err(lost) }
    }
}

/// `Node::children`, to change them.
fn nested(node: &mut Node) -> impl Iterator<Item = &mut Vec<Node>> {
    let inside = match &mut node.kind {
        NodeKind::Group { children: c } | NodeKind::Csg { operands: c, .. } | NodeKind::Scatter { operands: c, .. } => {
            Some(c)
        }
        _ => None,
    };
    inside.into_iter().chain([&mut node.voids])
}

fn find<'a>(nodes: &'a mut [Node], id: &NodeId) -> Option<&'a mut Node> {
    nodes.iter_mut().find_map(|n| if n.id == *id { Some(n) } else { nested(n).find_map(|inside| find(inside, id)) })
}

/// Takes a node out; false when there is none.
fn take(nodes: &mut Vec<Node>, id: &NodeId) -> bool {
    let before = nodes.len();
    nodes.retain(|n| n.id != *id);
    nodes.len() < before || nodes.iter_mut().any(|n| nested(n).any(|inside| take(inside, id)))
}

/// Each of `new` in place of the one of `items` with its id, else after them.
fn put<T: Clone>(items: &mut Vec<T>, new: &[T], id: impl Fn(&T) -> &NodeId) {
    for x in new {
        match items.iter_mut().find(|old| id(old) == id(x)) {
            Some(old) => *old = x.clone(),
            None => items.push(x.clone()),
        }
    }
}
