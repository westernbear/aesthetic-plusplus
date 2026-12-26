//! Resolve takes a valid IR scene to positions over time.
//! - Nodes are placed holders first (`Scene::holders`). `place_on` casts a ray onto its support,
//!   so nothing floats.
//! - Soft constraints and the camera are solved together by a local optimizer with a fixed
//!   seed and a fixed iteration count. Penalties come from parry signed distances.
//! - Motion is evaluated in closed form from the clip tree. A spring is the analytic
//!   damped oscillator.
//!
//! The same scene always resolves to the same result.

mod motion;
mod refs;
mod solve;

pub use aes_geom::Transform;
pub use motion::drive;

use aes_assets::Registry;
use aes_geom::{Shape, add, cross, dot, euler, mul, normalize, scale, sub};
use aes_ir::{
    Angle, Camera, Diagnostic, Environment, Length, Light, LightKind, Look, Material, NodeId, Projection, RevealStyle,
    RevealUnit, Rgb, Scene, Severity, Sky,
};
use aes_media::OverlayState;
use motion::{Prop, Track, What};
use refs::Kind;
use std::collections::BTreeMap;

aes_ir::codes! {
    UNKNOWN_REF = "SLV001" Error "Refers to an id that is not in the scene"
        "Use the id of an existing node, camera, overlay, clip or marker.";
    WRONG_KIND = "SLV002" Error "The id names the wrong kind of thing for this use"
        "orbit, dolly and camera_keys take the camera, light_keys a light, reveal takes an overlay, sync takes a cue, on_beat a beat grid; a CSG operand or void cutter is part of its result or host, so animate, frame or aim at that instead.";
    NO_SURFACE = "SLV003" Error "place_on found no surface under this offset"
        "Keep the offset inside the support's face.";
    CONFLICT = "SLV004" Error "These constraints cannot all hold"
        "Drop or change one of the listed constraints.";
    DOUBLE_DRIVE = "SLV005" Error "Two clips drive the same property at the same time"
        "Put them in seq(...), or shift one with delay(...).";
    NOT_POSITIVE = "SLV006" Error "A length of time, damping, bpm, fps, lens, camera distance or frame height is not above zero"
        "Driver durations and spring periods, holds, stagger and reveal steps, the gaps between keyframes, the output duration, damping, bpm, fps, the lens, the camera distance and an orthographic height must be positive; instants, delays and lags may be zero.";
    OUT_OF_RANGE = "SLV007" Error "The output is larger, longer or faster than the engine renders"
        "Keep the resolution within 16–8192 px a side and 1:4–4:1, fps within 1–240, and the shot within 10 minutes.";
    IDLE_KEYS = "SLV008" Error "Keys on something this camera or sky does not have"
        "Key the height of an orthographic camera and the lens and f-stop of a perspective one; the color of a flat sky and the rotation of an HDRI.";
    BAD_BEZIER = "SLV009" Error "A bezier that runs back in time"
        "Keep x1 and x2 within 0 and 1, as CSS cubic-bezier does; y1 and y2 may overshoot.";
}

/// The output the engine renders: sides in pixels, aspect, fps and length in seconds.
pub const SIDE: (u32, u32) = (16, 8192);
pub const ASPECT: f64 = 4.0;
pub const MAX_FPS: u32 = 240;
pub const MAX_DURATION: f64 = 600.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub projection: Projection,
    /// Focal length in meters, read against `aes_ir::SENSOR`.
    pub lens: f64,
    /// Focus is at `target`; None is all in focus, as an orthographic view always is.
    pub fstop: Option<f64>,
    /// `Camera.roll` in radians, and `Camera.shift`.
    pub roll: f64,
    pub shift: [f64; 2],
}

impl CameraPose {
    /// The camera `distance` from `aim` at `azimuth` (about +Y, from +Z toward +X) and
    /// `elevation`, with `camera`'s projection and lens.
    pub fn orbit(
        aim: [f64; 3],
        azimuth: f64,
        elevation: f64,
        distance: f64,
        camera: &Camera,
        look: &Look,
    ) -> CameraPose {
        let (sa, ca) = azimuth.sin_cos();
        let (se, ce) = elevation.sin_cos();
        let eye = add(aim, scale([sa * ce, se, ca * ce], distance));
        let projection = camera.projection;
        let fstop = look.fstop.filter(|_| projection == Projection::Perspective);
        let (roll, shift) = (camera.roll.map_or(0.0, |r| r.0), camera.shift.unwrap_or([0.0; 2]));
        CameraPose { eye, target: aim, projection, lens: camera.lens.unwrap_or(look.lens).0, fstop, roll, shift }
    }

    pub fn forward(&self) -> [f64; 3] {
        normalize(sub(self.target, self.eye))
    }

    /// Right, up and forward: up toward +Y, then turned by the roll.
    pub fn basis(&self) -> ([f64; 3], [f64; 3], [f64; 3]) {
        let f = self.forward();
        let r = cross(f, [0.0, 1.0, 0.0]);
        let r = if dot(r, r) < 1e-12 { [1.0, 0.0, 0.0] } else { normalize(r) };
        let u = cross(r, f);
        let (s, c) = self.roll.sin_cos();
        (sub(scale(r, c), scale(u, s)), add(scale(u, c), scale(r, s)), f)
    }

    /// Half the width and height of a frame of `resolution`: in meters for an orthographic
    /// view, per meter of depth for a perspective one.
    pub fn half(&self, resolution: [u32; 2]) -> [f64; 2] {
        let [w, h] = resolution.map(f64::from);
        match self.projection {
            Projection::Perspective => {
                let tan = aes_ir::SENSOR / (2.0 * self.lens);
                [tan, tan * h / w]
            }
            Projection::Orthographic { height } => [height.0 / 2.0 * w / h, height.0 / 2.0],
        }
    }

    /// Where `p` lands in a frame of `resolution`, in frame fractions (x right, y down), and
    /// its depth along the view; None behind the camera.
    pub fn project(&self, p: [f64; 3], resolution: [u32; 2]) -> Option<([f64; 2], f64)> {
        let (r, u, f) = self.basis();
        let d = sub(p, self.eye);
        let z = dot(d, f);
        if z <= 1e-6 {
            return None;
        }
        let [w, h] = self.half(resolution);
        let depth = if self.projection == Projection::Perspective { z } else { 1.0 };
        // The shift is in frame widths, on both axes.
        let [sx, sy] = self.shift.map(|s| 2.0 * w * s);
        let (x, y) = ((dot(d, r) / depth - sx) / w, (dot(d, u) / depth - sy) / h);
        Some(([(x + 1.0) / 2.0, (1.0 - y) / 2.0], z))
    }
}

/// Everything at one time `t`, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub t: f64,
    /// World transform and opacity of every node that has a shape.
    pub nodes: BTreeMap<NodeId, (Transform, f64)>,
    pub camera: CameraPose,
    pub overlays: BTreeMap<NodeId, OverlayState>,
    pub lights: Vec<Light>,
    pub environment: Environment,
    /// The nodes whose materials are keyed; `Resolved::materials` has everyone's.
    materials: BTreeMap<NodeId, Vec<Material>>,
}

pub struct Resolved {
    pub scene: Scene,
    pub shapes: BTreeMap<NodeId, Shape>,
    /// Solved rest pose of every node with a shape, before motion.
    pub rest: BTreeMap<NodeId, Transform>,
    pub rest_camera: CameraPose,
    /// Seconds: `output.duration`, else the end of the last clip.
    pub duration: f64,
    /// Start and end of every track, in seconds.
    pub spans: BTreeMap<NodeId, (f64, f64)>,
    rig: solve::Rig,
    pose: solve::Rest,
    tracks: Vec<Track>,
}

/// Pushes errors and warnings to `out`; returns None after an error, `Scene::validate`'s
/// included.
pub fn resolve(scene: &Scene, assets: &Registry, out: &mut Vec<Diagnostic>) -> Option<Resolved> {
    let failed = |out: &Vec<Diagnostic>| out.iter().any(|d| d.severity == Severity::Error);
    out.extend(scene.validate());
    if failed(out) {
        return None;
    }
    let kinds = refs::kinds(scene);
    refs::check(scene, &kinds, out);
    out.extend(assets.check(scene));
    if failed(out) {
        return None;
    }
    // Each shape node gets its container's resolved material; walk visits containers first.
    let mut resolved: BTreeMap<&NodeId, Material> = BTreeMap::new();
    let mut shapes = BTreeMap::new();
    for (n, container) in scene.walk() {
        if kinds[&n.id] != Kind::Shape {
            continue;
        }
        let inherited = container.and_then(|c| resolved.get(c)).cloned().unwrap_or(Material::DEFAULT);
        resolved.insert(&n.id, n.material.clone().unwrap_or_else(|| inherited.clone()));
        if let Some(shape) = aes_geom::build(n, &inherited, assets, out) {
            shapes.insert(n.id.clone(), shape);
        }
    }
    if failed(out) {
        return None;
    }
    let rig = solve::Rig::new(scene, &shapes);
    let pose = rig.solve(scene, out)?;
    let (tracks, end) = motion::schedule(scene, out);
    let duration = scene.output.duration.map_or(end, |d| d.0);
    if duration > MAX_DURATION {
        out.push(Diagnostic::new(&OUT_OF_RANGE, Some("#output".into()), format!("the shot lasts {duration:.0} s")));
    }
    if failed(out) {
        return None;
    }
    let mut spans: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
    for k in &tracks {
        let s = spans.entry(k.id.clone()).or_insert((k.start, k.end));
        *s = (s.0.min(k.start), s.1.max(k.end));
    }
    let [az, el, dist] = pose.orbit;
    Some(Resolved {
        scene: scene.clone(),
        rest: pose.world.clone(),
        rest_camera: CameraPose::orbit(pose.aim, az, el, dist, &scene.camera, &scene.look),
        duration,
        spans,
        shapes,
        rig,
        pose,
        tracks,
    })
}

/// Translation, rotation (XYZ Euler) and scale offsets from rest.
#[derive(Debug, Clone, Copy)]
struct Offsets {
    position: [f64; 3],
    rotation: [f64; 3],
    scale: f64,
}

impl Resolved {
    /// The solved rest pose with no motion: every node opaque, every overlay shown.
    pub fn rest_frame(&self) -> Frame {
        let nodes = self.rest.iter().map(|(id, t)| (id.clone(), (*t, 1.0))).collect();
        let overlays = self
            .scene
            .overlays
            .iter()
            .map(|o| {
                let lines = RevealUnit::Line.units(&o.text).len();
                let state = OverlayState {
                    opacity: 1.0,
                    per: RevealUnit::Line,
                    style: RevealStyle::Fade,
                    revealed: vec![1.0; lines],
                };
                (o.id.clone(), state)
            })
            .collect();
        let look = &self.scene.look;
        let (lights, environment) = (look.lights.clone(), look.environment.clone());
        Frame { t: 0.0, nodes, camera: self.rest_camera, overlays, lights, environment, materials: BTreeMap::new() }
    }

    /// Each of `Scene.views` at rest, by its id: what it leaves None is the scene camera's.
    pub fn views(&self) -> Vec<(&NodeId, CameraPose)> {
        let [az, el, dist] = self.pose.orbit;
        let pose = |v: &Camera| {
            let aim = self.rig.center(&v.target, &self.rest);
            let (az, el) = (v.azimuth.map_or(az, |a| a.0), v.elevation.map_or(el, |a| a.0));
            CameraPose::orbit(aim, az, el, v.distance.map_or(dist, |d| d.0), v, &self.scene.look)
        };
        self.scene.views.iter().map(|v| (&v.id, pose(v))).collect()
    }

    /// Where `light` stands in `frame`, and the direction back along its light: a sun stands
    /// nowhere, and gives its target.
    pub fn stand(&self, frame: &Frame, light: &Light) -> ([f64; 3], [f64; 3]) {
        let rest = &self.rest_camera;
        let back = sub(rest.eye, rest.target);
        let (az, el) = (back[0].atan2(back[2]) + light.azimuth.0, light.elevation.0);
        let toward = [az.sin() * el.cos(), el.sin(), az.cos() * el.cos()];
        let center = |id: &NodeId| {
            let (pose, _) = &frame.nodes[id];
            let (lo, hi) = self.shapes[id].bounds();
            pose.apply(scale(add(lo, hi), 0.5))
        };
        let (target, distance) = match &light.kind {
            LightKind::Area { distance, target, .. }
            | LightKind::Point { distance, target, .. }
            | LightKind::Spot { distance, target, .. } => (target.as_ref(), distance.0),
            LightKind::Sun { .. } => (None, 0.0),
        };
        let at = match light.position {
            Some(p) => p.map(|c| c.0),
            None => add(target.map_or(frame.camera.target, center), scale(toward, distance)),
        };
        (at, toward)
    }

    /// What a node is drawn with in `frame`, numbered as its shape's parts are.
    pub fn materials<'a>(&'a self, frame: &'a Frame, id: &NodeId) -> &'a [Material] {
        frame.materials.get(id).unwrap_or(&self.shapes[id].materials)
    }

    /// The box around `node` in `frame`, in fractions of the frame from its top left corner:
    /// x0, y0, x1, y1. None when any of it is behind the camera.
    pub fn screen_box(&self, frame: &Frame, node: &NodeId) -> Option<[f64; 4]> {
        self.rig.screen_box(node, &frame.nodes[node].0, &frame.camera, &self.scene)
    }

    /// When `node` moves: from the start of the first track on it to the end of the last.
    pub fn motion(&self, node: &NodeId) -> Option<(f64, f64)> {
        let on = self.tracks.iter().filter(|k| &k.target == node);
        on.fold(None, |s, k| Some(s.map_or((k.start, k.end), |(a, b): (f64, f64)| (a.min(k.start), b.max(k.end)))))
    }

    /// How many frames `duration` takes. One that ends less than a hundredth of a frame past a
    /// whole number of them, as a rounded N / fps does, takes that number.
    pub fn frames(&self) -> u64 {
        ((self.duration * f64::from(self.scene.output.fps) - 0.01).ceil() as u64).max(1)
    }

    /// Each eased track's id and driver.
    pub fn drivers(&self) -> impl Iterator<Item = (&NodeId, &aes_ir::Driver)> {
        self.tracks.iter().filter_map(|k| match &k.what {
            What::Lerp { driver, .. } | What::Reveal { driver, .. } => Some((&k.id, driver)),
            What::Keys { .. } | What::Follow { .. } => None,
        })
    }

    /// Each track's S(t) over its span in `spans`.
    pub fn at(&self, t: f64) -> Frame {
        let nodes = self.rig.order.iter().map(|id| (id.clone(), (self.world(id, t), self.opacity(id, t)))).collect();
        let cam = &self.scene.camera.id;
        let orbit = motion::value(&self.tracks, cam, Prop::Orbit, t).unwrap_or(vec![0.0, 0.0]);
        let dolly = motion::value(&self.tracks, cam, Prop::Dolly, t).map_or(0.0, |d| d[0]);
        let [az, el, dist] = self.pose.orbit;
        let aim = motion::value(&self.tracks, cam, Prop::Aim, t).map_or([0.0; 3], |v| [v[0], v[1], v[2]]);
        let aim = add(self.pose.aim, aim);
        let (az, el, dist) = (az + orbit[0], el + orbit[1], dist + dolly);
        let mut camera = CameraPose::orbit(aim, az, el, dist, &self.scene.camera, &self.scene.look);
        let number = |id: &NodeId, p| motion::value(&self.tracks, id, p, t).map(|v| v[0]);
        camera.lens = number(cam, Prop::Lens).unwrap_or(camera.lens);
        camera.fstop = number(cam, Prop::Fstop).or(camera.fstop);
        camera.roll = number(cam, Prop::CameraRoll).unwrap_or(camera.roll);
        camera.shift = [
            number(cam, Prop::CameraShiftX).unwrap_or(camera.shift[0]),
            number(cam, Prop::CameraShiftY).unwrap_or(camera.shift[1]),
        ];
        if let Some(height) = number(cam, Prop::Height) {
            camera.projection = Projection::Orthographic { height: Length(height) };
        }
        let mut lights = self.scene.look.lights.clone();
        for l in &mut lights {
            l.azimuth = number(&l.id, Prop::Azimuth).map_or(l.azimuth, Angle);
            l.elevation = number(&l.id, Prop::Elevation).map_or(l.elevation, Angle);
            l.exposure = number(&l.id, Prop::Exposure).unwrap_or(l.exposure);
            l.kelvin = number(&l.id, Prop::Kelvin).unwrap_or(l.kelvin);
        }
        let mut environment = self.scene.look.environment.clone();
        let sky = NodeId(motion::SKY.into());
        environment.exposure = number(&sky, Prop::SkyExposure).unwrap_or(environment.exposure);
        match &mut environment.sky {
            Sky::Hdri { rotation, .. } => *rotation = number(&sky, Prop::SkyRotation).map_or(*rotation, Angle),
            Sky::Flat { color } => {
                *color =
                    motion::value(&self.tracks, &sky, Prop::SkyColor, t).map_or(*color, |c| Rgb([c[0], c[1], c[2]]));
            }
        }
        let materials =
            self.rig.order.iter().filter_map(|id| Some((id.clone(), self.keyed_materials(id, t)?))).collect();
        let overlays = self.scene.overlays.iter().map(|o| (o.id.clone(), self.overlay(o, t))).collect();
        Frame { t, nodes, camera, overlays, lights, environment, materials }
    }

    /// Post-process grade at time `t`, with any `GradeKeys` applied over `look.grade`.
    pub fn grade_at(&self, t: f64) -> aes_ir::Grade {
        let mut g = self.scene.look.grade.clone();
        let grade_id = NodeId(motion::GRADE.into());
        if let Some(v) = motion::value(&self.tracks, &grade_id, Prop::GradeExposure, t) {
            g.exposure = v[0];
        }
        if let Some(v) = motion::value(&self.tracks, &grade_id, Prop::GradeContrast, t) {
            g.contrast = v[0];
        }
        if let Some(v) = motion::value(&self.tracks, &grade_id, Prop::GradeSaturation, t) {
            g.saturation = v[0];
        }
        g
    }

    /// `id`'s materials with its keys on them, or its nearest container's; None without keys.
    fn keyed_materials(&self, id: &NodeId, t: f64) -> Option<Vec<Material>> {
        let nearest = |p| {
            let mut at = Some(id);
            while let Some(n) = at {
                if let Some(v) = motion::value(&self.tracks, n, p, t) {
                    return Some(v);
                }
                at = self.rig.container.get(n);
            }
            None
        };
        let [color, roughness, emission] = [Prop::BaseColor, Prop::Roughness, Prop::Emission].map(nearest);
        if [&color, &roughness, &emission].iter().all(|v| v.is_none()) {
            return None;
        }
        let mut materials = self.shapes[id].materials.clone();
        for m in &mut materials {
            m.base_color = color.as_ref().map_or(m.base_color, |c| Rgb([c[0], c[1], c[2]]));
            m.specular_roughness = roughness.as_ref().map_or(m.specular_roughness, |v| v[0]);
            m.emission_luminance = emission.as_ref().map_or(m.emission_luminance, |v| v[0]);
        }
        Some(materials)
    }

    fn overlay(&self, o: &aes_ir::TextOverlay, t: f64) -> OverlayState {
        let opacity = motion::value(&self.tracks, &o.id, Prop::Opacity, t).map_or(1.0, |v| v[0].clamp(0.0, 1.0));
        let reveals: Vec<&Track> =
            self.tracks.iter().filter(|k| k.target == o.id && k.prop() == Some(Prop::Reveal)).collect();
        let Some(first) = reveals.first() else {
            let lines = RevealUnit::Line.units(&o.text).len();
            return OverlayState {
                opacity,
                per: RevealUnit::Line,
                style: RevealStyle::Fade,
                revealed: vec![1.0; lines],
            };
        };
        let active = reveals.iter().rev().find(|k| k.start <= t).unwrap_or(first);
        let What::Reveal { per, style, .. } = &active.what else { unreachable!("filtered on Reveal") };
        let revealed = if active.start <= t { active.value(t) } else { active.first() };
        OverlayState {
            opacity,
            per: *per,
            style: *style,
            revealed: revealed.into_iter().map(|v| v.clamp(0.0, 1.0)).collect(),
        }
    }

    fn offsets(&self, id: &NodeId, t: f64) -> Offsets {
        let v = |p| motion::value(&self.tracks, id, p, t);
        let three = |p| v(p).map_or([0.0; 3], |v: Vec<f64>| [v[0], v[1], v[2]]);
        Offsets {
            position: three(Prop::Position),
            rotation: three(Prop::Rotation),
            scale: v(Prop::Scale).map_or(1.0, |s| s[0]),
        }
    }

    /// The followers' view of `leader`: its offsets `lag` ago, times `gain`.
    fn lagged(&self, leader: &NodeId, lag: f64, gain: f64, t: f64) -> Offsets {
        let o = self.offsets(leader, t - lag);
        Offsets {
            position: scale(o.position, gain),
            rotation: scale(o.rotation, gain),
            scale: 1.0 + (o.scale - 1.0) * gain,
        }
    }

    fn holders(&self, id: &NodeId) -> Vec<&NodeId> {
        let mut chain = vec![];
        let mut at = id;
        while let Some(p) = self.rig.parent.get(at) {
            chain.push(p);
            at = p;
        }
        chain
    }

    fn world(&self, id: &NodeId, t: f64) -> Transform {
        // A follower held by its leader sees the leader moved by the lagged offsets instead.
        let mut swap: Option<(&NodeId, Offsets)> = None;
        let mut own = self.offsets(id, t);
        for k in self.tracks.iter().filter(|k| &k.target == id) {
            let What::Follow { leader, lag, gain } = &k.what else { continue };
            let o = self.lagged(leader, *lag, *gain, t);
            if self.holders(id).contains(&leader) {
                swap = Some((leader, o));
            } else {
                own.position = add(own.position, o.position);
                own.rotation = add(own.rotation, o.rotation);
                own.scale *= o.scale;
            }
        }
        let mut world = self.moved(id, own);
        for h in self.holders(id) {
            let o = match swap {
                Some((leader, o)) if leader == h => o,
                _ => self.offsets(h, t),
            };
            world = world.then(&self.moved(h, o));
        }
        world
    }

    /// `id`'s rest pose in its parent's frame, moved by `o` about its pivot.
    fn moved(&self, id: &NodeId, o: Offsets) -> Transform {
        let rest = self.pose.local[id];
        let pivot = self.pose.pivot[id];
        let rotation = mul(rest.rotation, euler(o.rotation));
        let s = rest.scale * o.scale;
        let turned = Transform { translation: [0.0; 3], rotation, scale: s }.apply(pivot);
        let at_rest = rest.rotate(scale(pivot, rest.scale));
        Transform { translation: add(add(rest.translation, o.position), sub(at_rest, turned)), rotation, scale: s }
    }

    fn opacity(&self, id: &NodeId, t: f64) -> f64 {
        let own = |id: &NodeId| motion::value(&self.tracks, id, Prop::Opacity, t).map_or(1.0, |v| v[0].clamp(0.0, 1.0));
        let mut o = own(id);
        let mut at = id;
        while let Some(c) = self.rig.container.get(at) {
            o *= own(c);
            at = c;
        }
        o
    }
}
