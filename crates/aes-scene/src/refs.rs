//! What every id names, and the references and ranges `Scene::validate` leaves to resolve.

use crate::motion::{Prop, keyed};
use crate::{ASPECT, BAD_BEZIER, IDLE_KEYS, MAX_FPS, NOT_POSITIVE, OUT_OF_RANGE, SIDE, UNKNOWN_REF, WRONG_KIND};
use aes_ir::{
    Clip, Constraint, Diagnostic, Driver, LightKind, Marker, NodeId, NodeKind, Placement, Projection, Scene, Sky,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A node with its own shape: top-level nodes and group members.
    Shape,
    /// A CSG operand: part of its result.
    Operand,
    /// A void cutter: anchors on it address its cavity.
    Cutter,
    Camera,
    /// One of `Scene.views`, which nothing refers to.
    View,
    Overlay,
    Cue,
    Beat,
    Light,
    Track,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Shape => "a node",
            Kind::Operand => "a CSG operand",
            Kind::Cutter => "a void cutter",
            Kind::Camera => "the camera",
            Kind::View => "a view",
            Kind::Overlay => "an overlay",
            Kind::Cue => "a cue",
            Kind::Beat => "a beat grid",
            Kind::Light => "a light",
            Kind::Track => "a clip",
        }
    }
}

pub(crate) fn kinds(scene: &Scene) -> BTreeMap<NodeId, Kind> {
    let nodes: BTreeMap<&NodeId, &aes_ir::Node> = scene.walk().into_iter().map(|(n, _)| (&n.id, n)).collect();
    let mut kinds = BTreeMap::new();
    for (n, container) in scene.walk() {
        let host = container.map(|c| nodes[c]);
        let kind = match host {
            Some(h) if h.voids.iter().any(|v| v.id == n.id) => Kind::Cutter,
            Some(h) if matches!(h.kind, NodeKind::Csg { .. } | NodeKind::Scatter { .. }) => Kind::Operand,
            _ => Kind::Shape,
        };
        kinds.insert(n.id.clone(), kind);
    }
    kinds.insert(scene.camera.id.clone(), Kind::Camera);
    kinds.extend(scene.views.iter().map(|v| (v.id.clone(), Kind::View)));
    kinds.extend(scene.overlays.iter().map(|o| (o.id.clone(), Kind::Overlay)));
    kinds.extend(scene.look.lights.iter().map(|l| (l.id.clone(), Kind::Light)));
    for m in &scene.markers {
        match m {
            Marker::Cue { id, .. } => kinds.insert(id.clone(), Kind::Cue),
            Marker::Beat { id, .. } => kinds.insert(id.clone(), Kind::Beat),
        };
    }
    if let Some(clip) = &scene.motion {
        tracks(clip, &mut |c| {
            if let Some(id) = track_id(c) {
                kinds.insert(id.clone(), Kind::Track);
            }
        });
    }
    kinds
}

/// Calls `f` on `clip` and every clip inside it, parents first.
pub(crate) fn tracks<'a>(clip: &'a Clip, f: &mut impl FnMut(&'a Clip)) {
    f(clip);
    match clip {
        Clip::Seq { clips } | Clip::Par { clips } | Clip::Stagger { clips, .. } => {
            clips.iter().for_each(|c| tracks(c, f));
        }
        Clip::Delay { clip, .. } | Clip::Sync { clip, .. } | Clip::OnBeat { clip, .. } | Clip::Repeat { clip, .. } => {
            tracks(clip, f)
        }
        _ => {}
    }
}

pub(crate) fn track_id(c: &Clip) -> Option<&NodeId> {
    match c {
        Clip::Move { id, .. }
        | Clip::Turn { id, .. }
        | Clip::Scale { id, .. }
        | Clip::Fade { id, .. }
        | Clip::Orbit { id, .. }
        | Clip::Dolly { id, .. }
        | Clip::Follow { id, .. }
        | Clip::Reveal { id, .. }
        | Clip::Keys { id, .. }
        | Clip::CameraKeys { id, .. }
        | Clip::CameraRigKeys { id, .. }
        | Clip::LightKeys { id, .. }
        | Clip::MaterialKeys { id, .. }
        | Clip::SkyKeys { id, .. }
        | Clip::GradeKeys { id, .. } => Some(id),
        _ => None,
    }
}

struct Checker<'a> {
    kinds: &'a BTreeMap<NodeId, Kind>,
    out: &'a mut Vec<Diagnostic>,
}

impl Checker<'_> {
    fn refer(&mut self, at: &NodeId, id: &NodeId, allowed: &[Kind]) {
        match self.kinds.get(id) {
            None => {
                let msg = format!("`{}` is not in the scene", id.0);
                self.out.push(Diagnostic::new(&UNKNOWN_REF, Some(at.0.clone()), msg));
            }
            Some(k) if !allowed.contains(k) => {
                let want: Vec<_> = allowed.iter().map(|k| k.noun()).collect();
                let msg = format!("`{}` is {}, where this takes {}", id.0, k.noun(), want.join(" or "));
                self.out.push(Diagnostic::new(&WRONG_KIND, Some(at.0.clone()), msg));
            }
            Some(_) => {}
        }
    }

    /// Above zero, or at least zero where `zero_ok`.
    fn positive(&mut self, at: &str, what: &str, v: f64, zero_ok: bool) {
        if !(v > 0.0 || zero_ok && v == 0.0) {
            self.out.push(Diagnostic::new(&NOT_POSITIVE, Some(at.into()), format!("{what} is {v}")));
        }
    }

    fn driver(&mut self, at: &str, d: &Driver) {
        match d {
            Driver::Ease { dur, .. }
            | Driver::Overshoot { dur, .. }
            | Driver::Anticipate { dur, .. }
            | Driver::Step { dur }
            | Driver::Wiggle { dur, .. } => self.positive(at, "the duration", dur.0, false),
            Driver::Spring { period, damping } => {
                self.positive(at, "the spring period", period.0, false);
                self.positive(at, "the damping", *damping, false);
            }
        }
    }
}

/// SLV001, SLV002 and SLV006.
pub(crate) fn check(scene: &Scene, kinds: &BTreeMap<NodeId, Kind>, out: &mut Vec<Diagnostic>) {
    let mut c = Checker { kinds, out };
    let node = [Kind::Shape];
    let camera = &scene.camera;
    for camera in std::iter::once(camera).chain(&scene.views) {
        c.refer(&camera.id, &camera.target, &node);
        if let Some(d) = camera.distance {
            c.positive(&camera.id.0, "the camera distance", d.0, false);
        }
        if let Projection::Orthographic { height } = camera.projection {
            c.positive(&camera.id.0, "the frame height", height.0, false);
        }
        if let Some(lens) = camera.lens {
            c.positive(&camera.id.0, "the lens", lens.0, false);
        }
    }
    c.positive("#look", "the lens", scene.look.lens.0, false);
    for k in &scene.constraints {
        let (at, ids): (&NodeId, Vec<&NodeId>) = match k {
            Constraint::Near { a, b, .. } | Constraint::Clearance { a, b, .. } => (a, vec![a, b]),
            Constraint::Align { nodes, .. } | Constraint::Separate { nodes, .. } => (&nodes[0], nodes.iter().collect()),
            Constraint::Facing { node, toward, .. } => (node, std::iter::once(node).chain(toward).collect()),
            Constraint::Frame { node, .. } => (node, vec![node]),
        };
        ids.into_iter().for_each(|id| c.refer(at, id, &node));
    }
    for l in &scene.look.lights {
        if let LightKind::Area { target: Some(t), .. }
        | LightKind::Point { target: Some(t), .. }
        | LightKind::Spot { target: Some(t), .. } = &l.kind
        {
            c.refer(&l.id, t, &node);
        }
    }
    for (n, _) in scene.walk() {
        if let Some(Placement::PlaceOn { on: a, .. } | Placement::Recess { into: a, .. }) = &n.placement {
            c.refer(&n.id, &a.node, &[Kind::Shape, Kind::Cutter]);
        }
    }
    c.driver("#look", &scene.look.motion);
    c.positive("#output", "fps", f64::from(scene.output.fps), false);
    let [w, h] = scene.output.resolution;
    let side = |v: u32| (SIDE.0..=SIDE.1).contains(&v);
    let aspect = f64::from(w) / f64::from(h.max(1));
    if !side(w) || !side(h) || !(1.0 / ASPECT..=ASPECT).contains(&aspect) || scene.output.fps > MAX_FPS {
        let msg = format!("{w}×{h} at {} fps", scene.output.fps);
        c.out.push(Diagnostic::new(&OUT_OF_RANGE, Some("#output".into()), msg));
    }
    if let Some(d) = scene.output.duration {
        c.positive("#output", "the duration", d.0, false);
    }
    for m in &scene.markers {
        match m {
            Marker::Beat { id, bpm, offset } => {
                c.positive(&id.0, "bpm", *bpm, false);
                c.positive(&id.0, "the offset", offset.0, true);
            }
            Marker::Cue { id, at } => c.positive(&id.0, "the cue time", at.0, true),
        }
    }
    let Some(root) = &scene.motion else { return };
    let mut clips = vec![];
    tracks(root, &mut |k| clips.push(k));
    let motion = NodeId("#motion".into());
    for k in clips {
        let at = track_id(k).unwrap_or(&motion).0.clone();
        match k {
            Clip::Stagger { every, .. } => c.positive(&at, "the stagger step", every.0, false),
            Clip::Delay { by, .. } => c.positive(&at, "the delay", by.0, true),
            Clip::Hold { dur } => c.positive(&at, "the hold", dur.0, false),
            Clip::Sync { cue, .. } => c.refer(&motion, cue, &[Kind::Cue]),
            Clip::OnBeat { grid, .. } => c.refer(&motion, grid, &[Kind::Beat]),
            Clip::Move { id, target, driver, .. }
            | Clip::Turn { id, target, driver, .. }
            | Clip::Scale { id, target, driver, .. } => {
                c.refer(id, target, &node);
                if let Some(d) = driver {
                    c.driver(&at, d);
                }
            }
            Clip::Fade { id, target, driver, .. } => {
                c.refer(id, target, &[Kind::Shape, Kind::Overlay]);
                c.driver(&at, driver);
            }
            Clip::Orbit { id, target, driver, .. } | Clip::Dolly { id, target, driver, .. } => {
                c.refer(id, target, &[Kind::Camera]);
                c.driver(&at, driver);
            }
            Clip::Follow { id, target, leader, lag, .. } => {
                c.refer(id, target, &node);
                c.refer(id, leader, &node);
                c.positive(&at, "the lag", lag.0, true);
            }
            Clip::Reveal { id, target, every, driver, .. } => {
                c.refer(id, target, &[Kind::Overlay]);
                c.positive(&at, "the reveal step", every.0, false);
                c.driver(&at, driver);
            }
            Clip::Keys { id, target, .. } | Clip::MaterialKeys { id, target, .. } => c.refer(id, target, &node),
            Clip::CameraKeys { id, target, .. } | Clip::CameraRigKeys { id, target, .. } => {
                c.refer(id, target, &[Kind::Camera])
            }
            Clip::LightKeys { id, target, .. } => c.refer(id, target, &[Kind::Light]),
            Clip::Repeat { count, .. } => c.positive(&at, "the repeat count", f64::from(*count), false),
            Clip::SkyKeys { .. } | Clip::GradeKeys { .. } => {}
            Clip::Seq { .. } | Clip::Par { .. } => {}
        }
        let flat = matches!(scene.look.environment.sky, Sky::Flat { .. });
        let perspective = camera.projection == Projection::Perspective;
        for (prop, keys) in keyed(k) {
            let idle = match prop {
                Prop::Height if perspective => Some("a perspective camera has no frame height"),
                Prop::Lens | Prop::Fstop if !perspective => Some("an orthographic camera has no lens"),
                Prop::SkyRotation if flat => Some("a flat sky looks the same from every side"),
                Prop::SkyColor if !flat => Some("an HDRI has its own colors"),
                _ => None,
            };
            if let Some(msg) = idle {
                c.out.push(Diagnostic::new(&IDLE_KEYS, Some(at.clone()), msg));
            }
            c.positive(&at, "the first key's time", keys[0].t, true);
            for w in keys.windows(2) {
                c.positive(&at, "the gap between keys", w[1].t - w[0].t, false);
            }
            for key in &keys {
                if matches!(prop, Prop::Lens | Prop::Fstop | Prop::Height | Prop::Kelvin) {
                    c.positive(&at, "a key's value", key.value[0], false);
                }
                if let Some([x1, _, x2, _]) = key.bezier
                    && ![x1, x2].iter().all(|x| (0.0..=1.0).contains(x))
                {
                    let msg = format!("the bezier into the key at {:.2} s has x1 {x1} and x2 {x2}", key.t);
                    c.out.push(Diagnostic::new(&BAD_BEZIER, Some(at.clone()), msg));
                }
            }
        }
    }
}
