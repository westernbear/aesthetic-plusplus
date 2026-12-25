//! The rest pose: hard placements, then the soft constraints and the camera together by
//! Nelder–Mead from a fixed start for a fixed number of steps.

use crate::{CONFLICT, CameraPose, NO_SURFACE};
use aes_assets::TriMesh;
use aes_geom::{Collider, Foot, Shape, Transform, add, dot, face_axes, length, normalize, scale, seat, sub};
use aes_ir::{Constraint, DEPTH_BAND as BAND, Depth, Diagnostic, Face, NodeId, NodeKind, Placement, Scene};
use parry3d_f64::math::{Pose, Rotation, Vector};
use parry3d_f64::shape::ConvexPolyhedron;
use std::collections::BTreeMap;

/// A value the program fixed, or the index of a solver variable.
#[derive(Debug, Clone, Copy)]
enum Free {
    Fixed(f64),
    Var(usize),
}

impl Free {
    fn get(self, x: &[f64]) -> f64 {
        match self {
            Free::Fixed(v) => v,
            Free::Var(i) => x[i],
        }
    }
}

#[derive(Debug, Clone)]
enum How {
    Fixed(Transform),
    Seat { support: NodeId, cavity: Option<NodeId>, face: Face, offset: [Free; 2], yaw: Free, depth: f64 },
}

/// The pose structure of a scene, and everything posing needs.
pub(crate) struct Rig {
    /// Nodes with shapes, each after its holders.
    pub order: Vec<NodeId>,
    /// Transform parent: the support (for a cavity, its host), else the containing group.
    pub parent: BTreeMap<NodeId, NodeId>,
    /// Containing group, for opacity.
    pub container: BTreeMap<NodeId, NodeId>,
    how: BTreeMap<NodeId, How>,
    /// What a node is seen and seated as: its shape, or for a group its posed members.
    pub surfaces: BTreeMap<NodeId, Shape>,
    /// Convex hulls, for silhouettes and for the gaps the solver weighs.
    hulls: BTreeMap<NodeId, Vec<[f64; 3]>>,
    convex: BTreeMap<NodeId, ConvexPolyhedron>,
    /// Of every seated node, on the face it is seated on.
    feet: BTreeMap<NodeId, Foot>,
    camera: [Free; 3],
    /// Screen offsets of the aim, when the camera's target is framed.
    aim: Option<[usize; 2]>,
    start: Vec<f64>,
    steps: Vec<f64>,
}

/// Each node's local and world transform and pivot.
type Posed = (BTreeMap<NodeId, Transform>, BTreeMap<NodeId, Transform>, BTreeMap<NodeId, [f64; 3]>);

/// The solved rest pose.
pub(crate) struct Rest {
    /// Each node in its transform parent's frame.
    pub local: BTreeMap<NodeId, Transform>,
    pub world: BTreeMap<NodeId, Transform>,
    /// The point each node turns and scales about, in its own frame: where it touches its
    /// support, else its origin.
    pub pivot: BTreeMap<NodeId, [f64; 3]>,
    pub aim: [f64; 3],
    /// Azimuth, elevation, distance.
    pub orbit: [f64; 3],
}

const RESTARTS: usize = 4;
/// How much of the frame height the camera's target fills when nothing says otherwise.
const HERO_FILL: f64 = 0.5;
const DEFAULT_ELEVATION: f64 = 10.0 * std::f64::consts::PI / 180.0;

impl Rig {
    pub fn new(scene: &Scene, shapes: &BTreeMap<NodeId, Shape>) -> Rig {
        let walk = scene.walk();
        let nodes: BTreeMap<&NodeId, &aes_ir::Node> = walk.iter().map(|(n, _)| (&n.id, *n)).collect();
        // Cutter id -> host id.
        let hosts: BTreeMap<&NodeId, &NodeId> =
            walk.iter().flat_map(|(n, _)| n.voids.iter().map(move |v| (&v.id, &n.id))).collect();
        let mut rig = Rig {
            order: vec![],
            parent: BTreeMap::new(),
            container: BTreeMap::new(),
            how: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            hulls: BTreeMap::new(),
            convex: BTreeMap::new(),
            feet: BTreeMap::new(),
            camera: [Free::Fixed(0.0); 3],
            aim: None,
            start: vec![],
            steps: vec![],
        };
        let var = |rig: &mut Rig, start: f64, step: f64| {
            rig.start.push(start);
            rig.steps.push(step);
            Free::Var(rig.start.len() - 1)
        };
        for (n, container) in &walk {
            if !shapes.contains_key(&n.id) {
                continue;
            }
            if let Some(c) = container {
                rig.container.insert(n.id.clone(), (*c).clone());
            }
            let how = match &n.placement {
                Some(Placement::PlaceOn { on: a, offset, yaw })
                | Some(Placement::Recess { into: a, offset, yaw, .. }) => {
                    let depth = match &n.placement {
                        Some(Placement::Recess { depth, .. }) => depth.0,
                        _ => 0.0,
                    };
                    let (support, cavity) = match hosts.get(&a.node) {
                        Some(host) => ((*host).clone(), Some(a.node.clone())),
                        None => (a.node.clone(), None),
                    };
                    let offset = match offset {
                        Some(o) => o.map(|l| Free::Fixed(l.0)),
                        None => [var(&mut rig, 0.0, 0.03), var(&mut rig, 0.0, 0.03)],
                    };
                    let yaw = match yaw {
                        Some(y) => Free::Fixed(y.0),
                        None => var(&mut rig, 0.0, 0.4),
                    };
                    rig.parent.insert(n.id.clone(), support.clone());
                    How::Seat { support, cavity, face: a.face, offset, yaw, depth }
                }
                Some(Placement::At { position, rotation }) => {
                    if let Some(c) = container {
                        rig.parent.insert(n.id.clone(), (*c).clone());
                    }
                    How::Fixed(Transform::from_euler(position.map(|l| l.0), rotation.map(|a| a.0)))
                }
                _ => {
                    if let Some(c) = container {
                        rig.parent.insert(n.id.clone(), (*c).clone());
                    }
                    How::Fixed(Transform::IDENTITY)
                }
            };
            rig.how.insert(n.id.clone(), how);
        }
        // Holders first: a node after its transform parent and its container.
        let mut placed: Vec<NodeId> = vec![];
        while placed.len() < rig.how.len() {
            let before = placed.len();
            for id in rig.how.keys() {
                let ready =
                    [rig.parent.get(id), rig.container.get(id)].into_iter().flatten().all(|h| placed.contains(h));
                if !placed.contains(id) && ready {
                    placed.push(id.clone());
                }
            }
            assert!(placed.len() > before, "Scene::holders rules out cycles");
        }
        rig.order = placed;
        // Groups are seen and seated as their members fixed in the group's frame, deepest first.
        for id in rig.order.iter().rev() {
            let shape = match &nodes[id].kind {
                NodeKind::Group { .. } => {
                    let members: Vec<(&Shape, Transform)> = rig
                        .order
                        .iter()
                        .filter(|m| rig.parent.get(*m) == Some(id))
                        .filter_map(|m| match &rig.how[m] {
                            How::Fixed(t) => rig.surfaces.get(m).map(|s| (s, *t)),
                            How::Seat { .. } => None,
                        })
                        .collect();
                    merged(&members)
                }
                _ => shapes[id].clone(),
            };
            rig.surfaces.insert(id.clone(), shape);
        }
        for (id, how) in &rig.how {
            if let How::Seat { cavity, face, .. } = how {
                rig.feet.insert(id.clone(), Foot::of(&rig.surfaces[id], normal(*face, cavity.is_some())));
            }
        }
        for (id, s) in &rig.surfaces {
            let c = Collider::new(s);
            let hull = if c.is_empty() { vec![] } else { c.hull_points() };
            let points: Vec<Vector> = hull.iter().map(|p| Vector::new(p[0], p[1], p[2])).collect();
            if let Some(convex) = ConvexPolyhedron::from_convex_hull(&points) {
                rig.convex.insert(id.clone(), convex);
            }
            rig.hulls.insert(id.clone(), hull);
        }
        let cam = &scene.camera;
        let framed =
            scene.constraints.iter().any(|c| matches!(c, Constraint::Frame { node, .. } if node == &cam.target));
        // The default distance fills HERO_FILL of the frame with the target's bounding sphere,
        // seen through the lens; an orthographic view only has to stand clear of it.
        let (lo, hi) = rig.surfaces[&cam.target].bounds();
        let radius = (length(sub(hi, lo)) / 2.0).max(1e-3);
        let [w, h] = scene.output.resolution.map(f64::from);
        let lens = cam.lens.unwrap_or(scene.look.lens).0;
        let fit = radius / (aes_ir::SENSOR / (2.0 * lens) * h / w * HERO_FILL);
        let azimuth = cam.azimuth.map_or_else(|| var(&mut rig, 0.0, 0.3), |a| Free::Fixed(a.0));
        let elevation = cam.elevation.map_or_else(|| var(&mut rig, DEFAULT_ELEVATION, 0.15), |a| Free::Fixed(a.0));
        let distance = cam.distance.map_or_else(|| var(&mut rig, fit, fit * 0.2), |d| Free::Fixed(d.0));
        rig.camera = [azimuth, elevation, distance];
        if framed {
            let i = rig.start.len();
            var(&mut rig, 0.0, 0.05);
            var(&mut rig, 0.0, 0.05);
            rig.aim = Some([i, i + 1]);
        }
        rig
    }

    /// Every node's pose for solver variables `x`; Err names a node with no surface under it.
    fn pose(&self, x: &[f64]) -> Result<Posed, NodeId> {
        let (mut local, mut world, mut pivot) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for id in &self.order {
            let (t, p) = match &self.how[id] {
                How::Fixed(t) => (*t, [0.0; 3]),
                How::Seat { support, cavity, face, offset, yaw, depth } => {
                    let o = [offset[0].get(x), offset[1].get(x)];
                    let (surface, on, inside) = match cavity {
                        Some(c) => {
                            let (pose, s) = &self.surfaces[support].cutters[c];
                            (s, *pose, true)
                        }
                        None => (&self.surfaces[support], Transform::IDENTITY, false),
                    };
                    let foot = &self.feet[id];
                    let t = seat(foot, surface, *face, o, yaw.get(x), *depth, inside).ok_or_else(|| id.clone())?;
                    (t.then(&on), contact(foot, &t, normal(*face, inside)))
                }
            };
            let w = match self.parent.get(id) {
                Some(parent) => t.then(&world[parent]),
                None => t,
            };
            local.insert(id.clone(), t);
            world.insert(id.clone(), w);
            pivot.insert(id.clone(), p);
        }
        Ok((local, world, pivot))
    }

    fn camera(
        &self,
        scene: &Scene,
        x: &[f64],
        world: &BTreeMap<NodeId, Transform>,
    ) -> (CameraPose, [f64; 3], [f64; 3]) {
        let [az, el, dist] = self.camera.map(|f| f.get(x));
        let center = self.center(&scene.camera.target, world);
        let mut pose = CameraPose::orbit(center, az, el, dist, &scene.camera, &scene.look);
        if let Some([i, j]) = self.aim {
            let (right, up, _) = pose.basis();
            let shift = add(scale(right, x[i] * dist), scale(up, x[j] * dist));
            pose.eye = add(pose.eye, shift);
            pose.target = add(pose.target, shift);
        }
        let aim = pose.target;
        (pose, aim, [az, el, dist])
    }

    /// The world center of a node's bounding box.
    pub fn center(&self, id: &NodeId, world: &BTreeMap<NodeId, Transform>) -> [f64; 3] {
        let (lo, hi) = self.surfaces[id].bounds();
        world[id].apply(scale(add(lo, hi), 0.5))
    }

    /// The node's silhouette box in frame fractions: x0, y0, x1, y1. None if any of it is
    /// behind the camera.
    pub fn screen_box(&self, id: &NodeId, world: &Transform, camera: &CameraPose, scene: &Scene) -> Option<[f64; 4]> {
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for p in &self.hulls[id] {
            let (s, _) = camera.project(world.apply(*p), scene.output.resolution)?;
            b = [b[0].min(s[0]), b[1].min(s[1]), b[2].max(s[0]), b[3].max(s[1])];
        }
        b[0].is_finite().then_some(b)
    }

    /// Each constraint's penalty and whether it holds, for variables `x`.
    fn terms(&self, scene: &Scene, x: &[f64]) -> Result<Vec<(f64, bool)>, NodeId> {
        let (_, world, _) = self.pose(x)?;
        let (camera, aim, _) = self.camera(scene, x, &world);
        let gap = |a: &NodeId, b: &NodeId| self.gap(a, b, &world);
        let aim_depth = length(sub(aim, camera.eye));
        let mut terms = vec![];
        for c in &scene.constraints {
            terms.push(match c {
                Constraint::Near { a, b, distance, priority } => {
                    let over = (gap(a, b) - distance.0).max(0.0);
                    (priority * (over / 0.01).powi(2), over <= 1e-3)
                }
                Constraint::Clearance { a, b, min, priority } => {
                    let short = (min.0 - gap(a, b)).max(0.0);
                    (priority * (short / 0.01).powi(2), short <= 1e-3)
                }
                Constraint::Align { nodes, axis, priority } => {
                    let k = *axis as usize;
                    let vs: Vec<f64> = nodes.iter().map(|n| self.center(n, &world)[k]).collect();
                    let mean = vs.iter().sum::<f64>() / vs.len() as f64;
                    let worst = vs.iter().map(|v| (v - mean).abs()).fold(0.0, f64::max);
                    (priority * vs.iter().map(|v| ((v - mean) / 0.01).powi(2)).sum::<f64>(), worst <= 1e-3)
                }
                Constraint::Facing { node, toward, priority } => {
                    let from = self.center(node, &world);
                    let to = toward.as_ref().map_or(camera.eye, |t| self.center(t, &world));
                    let front = world[node].rotate([0.0, 0.0, 1.0]);
                    let flat = |v: [f64; 3]| normalize([v[0], 0.0, v[2]]);
                    let cos = dot(flat(front), flat(sub(to, from)));
                    (priority * (1.0 - cos) * 100.0, cos >= 5f64.to_radians().cos())
                }
                Constraint::Frame { node, slot, depth, size, priority } => {
                    let Some(b) = self.screen_box(node, &world[node], &camera, scene) else {
                        terms.push((priority * 1e4, false));
                        continue;
                    };
                    let (point, anchor) = slot.anchor();
                    let at = [b[0] + anchor[0] * (b[2] - b[0]), b[1] + anchor[1] * (b[3] - b[1])];
                    let miss = [at[0] - point[0], at[1] - point[1]];
                    let mut p = (miss[0] / 0.02).powi(2) + (miss[1] / 0.02).powi(2);
                    let mut ok = miss[0].abs() <= 0.03 && miss[1].abs() <= 0.03;
                    let z = dot(sub(self.center(node, &world), camera.eye), camera.forward()) / aim_depth;
                    let band_miss = match depth {
                        Depth::Fore => (z - (1.0 - BAND)).max(0.0),
                        Depth::Mid => ((z - 1.0).abs() - BAND).max(0.0),
                        Depth::Back => ((1.0 + BAND) - z).max(0.0),
                    };
                    p += (band_miss / 0.05).powi(2);
                    ok &= band_miss <= 0.01;
                    if let Some(s) = size {
                        let rel = ((b[3] - b[1]) - s) / s;
                        p += (rel / 0.05).powi(2);
                        ok &= rel.abs() <= 0.15;
                    }
                    (priority * p, ok)
                }
                Constraint::Separate { nodes, priority } => {
                    let boxes: Vec<Option<[f64; 4]>> =
                        nodes.iter().map(|n| self.screen_box(n, &world[n], &camera, scene)).collect();
                    let mut worst: f64 = 0.0;
                    for (i, a) in boxes.iter().enumerate() {
                        for b in &boxes[i + 1..] {
                            if let (Some(a), Some(b)) = (a, b) {
                                worst = worst.max(overlap(a, b));
                            }
                        }
                    }
                    (priority * (worst / 0.02).powi(2), worst <= 0.02)
                }
            });
        }
        Ok(terms)
    }

    /// The air between two nodes' convex hulls; 0 when they touch.
    // ponytail: hulls, so a node inside another's concavity counts as touching. Exact gaps
    // (manifold's min_gap) cost seconds at solver ranges; aes-check measures the real ones.
    fn gap(&self, a: &NodeId, b: &NodeId, world: &BTreeMap<NodeId, Transform>) -> f64 {
        let pose = |t: &Transform| {
            let [x, y, z, w] = t.rotation;
            Pose::from_parts(
                Vector::new(t.translation[0], t.translation[1], t.translation[2]),
                Rotation::from_xyzw(x, y, z, w),
            )
        };
        match (self.convex.get(a), self.convex.get(b)) {
            (Some(ca), Some(cb)) => {
                parry3d_f64::query::distance(&pose(&world[a]), ca, &pose(&world[b]), cb).map_or(0.0, |d| d.distance)
            }
            _ => 0.0,
        }
    }

    fn objective(&self, scene: &Scene, x: &[f64]) -> f64 {
        let Ok(terms) = self.terms(scene, x) else { return 1e9 };
        let mut f: f64 = terms.iter().map(|(p, _)| p).sum();
        // Gentle pulls toward the defaults, so freedom nothing uses stays put.
        for (i, (s, d)) in self.start.iter().zip(&self.steps).enumerate() {
            f += 1e-3 * ((x[i] - s) / d).powi(2);
        }
        f
    }

    /// Solves, then reports constraints that still do not hold (SLV004) and nodes with no
    /// surface under them (SLV003).
    pub fn solve(&self, scene: &Scene, out: &mut Vec<Diagnostic>) -> Option<Rest> {
        // Restarting from the best point with a fresh simplex gets it out of collapsed simplices.
        // ponytail: one local search from the defaults, so a feasible but far arrangement (a
        // `fore` node that must cross the support) can still end in SLV004; multi-start from
        // spread azimuths and offsets if briefs hit it.
        let mut x = self.start.clone();
        // With no constraint only the pulls toward the start are left, unless it hangs in the air.
        let settled = scene.constraints.is_empty() && self.pose(&x).is_ok();
        for _ in 0..if settled { 0 } else { RESTARTS } {
            x = nelder_mead(|x| self.objective(scene, x), &x, &self.steps, 100 * self.start.len().max(1));
        }
        let (local, world, pivot) = match self.pose(&x) {
            Ok(p) => p,
            Err(id) => {
                let msg = format!("no surface under `{}` where it was placed", id.0);
                out.push(Diagnostic::new(&NO_SURFACE, Some(id.0.clone()), msg));
                return None;
            }
        };
        let broken: Vec<String> = self
            .terms(scene, &x)
            .expect("posed above")
            .iter()
            .zip(&scene.constraints)
            .filter(|((_, ok), _)| !ok)
            .map(|(_, c)| describe(c))
            .collect();
        if !broken.is_empty() {
            let msg = format!("these do not all hold: {}", broken.join(", "));
            let at = scene.constraints.iter().zip(self.terms(scene, &x).expect("posed above")).find(|(_, (_, ok))| !ok);
            out.push(Diagnostic::new(&CONFLICT, at.map(|(c, _)| subject(c).0.clone()), msg));
            return None;
        }
        let (_, aim, orbit) = self.camera(scene, &x, &world);
        Some(Rest { local, world, pivot, aim, orbit })
    }
}

/// The outward normal of the surface at a support's `face`, or `inside` its cavity.
fn normal(face: Face, inside: bool) -> [f64; 3] {
    let n = face_axes(face).0;
    if inside { scale(n, -1.0) } else { n }
}

/// The point of a shape, posed by `t` on a surface whose outward normal is `surface`, that
/// touches it: the middle of its extreme against the surface, in its own frame.
fn contact(foot: &Foot, t: &Transform, surface: [f64; 3]) -> [f64; 3] {
    let normal = t.inverse().rotate(surface);
    let (lo, hi) = foot.bounds;
    let c = scale(add(lo, hi), 0.5);
    let low = foot.lowest.iter().map(|p| dot(*p, normal)).fold(f64::INFINITY, f64::min);
    if !low.is_finite() {
        return [0.0; 3];
    }
    add(c, scale(normal, low - dot(c, normal)))
}

fn merged(members: &[(&Shape, Transform)]) -> Shape {
    let mut mesh = TriMesh::default();
    for (s, t) in members {
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(s.mesh.positions.iter().map(|p| t.apply(p.map(f64::from)).map(|c| c as f32)));
        mesh.normals.extend(s.mesh.normals.iter().map(|n| t.rotate(n.map(f64::from)).map(|c| c as f32)));
        mesh.triangles.extend(s.mesh.triangles.iter().map(|tr| tr.map(|i| i + base)));
        mesh.parts.extend(std::iter::repeat_n(0, s.mesh.triangles.len()));
    }
    Shape { mesh, solid: false, materials: vec![], cutters: BTreeMap::new() }
}

/// The area two boxes share, as a fraction of the smaller.
fn overlap(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = |r: &[f64; 4]| ((r[2] - r[0]) * (r[3] - r[1])).max(1e-12);
    w * h / area(a).min(area(b))
}

fn subject(c: &Constraint) -> &NodeId {
    match c {
        Constraint::Near { a, .. } | Constraint::Clearance { a, .. } => a,
        Constraint::Align { nodes, .. } | Constraint::Separate { nodes, .. } => &nodes[0],
        Constraint::Facing { node, .. } | Constraint::Frame { node, .. } => node,
    }
}

fn describe(c: &Constraint) -> String {
    let ids = |ns: &[NodeId]| ns.iter().map(|n| n.0.as_str()).collect::<Vec<_>>().join(", ");
    match c {
        Constraint::Near { a, b, .. } => format!("near({}, {})", a.0, b.0),
        Constraint::Clearance { a, b, .. } => format!("clearance({}, {})", a.0, b.0),
        Constraint::Align { nodes, .. } => format!("align({})", ids(nodes)),
        Constraint::Separate { nodes, .. } => format!("separate({})", ids(nodes)),
        Constraint::Facing { node, .. } => format!("facing({})", node.0),
        Constraint::Frame { node, .. } => format!("frame({})", node.0),
    }
}

/// Minimizes `f` from `x0`, the first simplex stepping each variable by `step`, for exactly
/// `iterations` steps: the same input always gives the same result.
fn nelder_mead(f: impl Fn(&[f64]) -> f64, x0: &[f64], step: &[f64], iterations: usize) -> Vec<f64> {
    let n = x0.len();
    if n == 0 {
        return vec![];
    }
    let mut simplex: Vec<(Vec<f64>, f64)> = (0..=n)
        .map(|i| {
            let mut x = x0.to_vec();
            if i > 0 {
                x[i - 1] += step[i - 1];
            }
            let v = f(&x);
            (x, v)
        })
        .collect();
    let lerp = |a: &[f64], b: &[f64], k: f64| -> Vec<f64> { a.iter().zip(b).map(|(a, b)| a + k * (b - a)).collect() };
    for _ in 0..iterations {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        let centroid: Vec<f64> =
            (0..n).map(|k| simplex[..n].iter().map(|(x, _)| x[k]).sum::<f64>() / n as f64).collect();
        let worst = simplex[n].clone();
        let reflected = lerp(&centroid, &worst.0, -1.0);
        let fr = f(&reflected);
        if fr < simplex[0].1 {
            let expanded = lerp(&centroid, &worst.0, -2.0);
            let fe = f(&expanded);
            simplex[n] = if fe < fr { (expanded, fe) } else { (reflected, fr) };
        } else if fr < simplex[n - 1].1 {
            simplex[n] = (reflected, fr);
        } else {
            let contracted = lerp(&centroid, &worst.0, 0.5);
            let fc = f(&contracted);
            if fc < worst.1 {
                simplex[n] = (contracted, fc);
            } else {
                let best = simplex[0].0.clone();
                for s in simplex.iter_mut().skip(1) {
                    s.0 = lerp(&best, &s.0, 0.5);
                    s.1 = f(&s.0);
                }
            }
        }
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    simplex.swap_remove(0).0
}

#[cfg(test)]
mod tests {
    #[test]
    fn nelder_mead_finds_a_bowls_bottom() {
        let x =
            super::nelder_mead(|x| (x[0] - 1.0).powi(2) + 10.0 * (x[1] + 2.0).powi(2), &[0.0, 0.0], &[0.5, 0.5], 300);
        assert!((x[0] - 1.0).abs() < 1e-4 && (x[1] + 2.0).abs() < 1e-4, "{x:?}");
    }
}
