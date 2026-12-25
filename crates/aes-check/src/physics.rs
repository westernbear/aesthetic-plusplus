//! Physics at rest: overlaps, support, coplanar faces, mesh orientation and real size.

use crate::{BURIED, FLIPPED_NORMALS, FLOATING, IMPLAUSIBLE_SIZE, PENETRATION, Z_FIGHTING, finding};
use aes_assets::TriMesh;
use aes_geom::{Collider, Shape, Transform, add, cross, dot, length, normalize, scale, sub};
use aes_ir::{Diagnostic, Node, NodeId, NodeKind, Placement};
use aes_scene::Resolved;
use parry3d_f64::math::Vector;
use parry3d_f64::query::{Ray, RayCast};
use std::cell::LazyCell;
use std::collections::{BTreeMap, HashSet};

/// Nearer than this, two nodes touch; a node this far from everything floats.
pub(crate) const TOUCH: f64 = 0.002;
/// Shared volume up to this fraction of the smaller node is contact, not overlap.
const OVERLAP: f64 = 1e-3;

/// Every node with geometry, as a collider in its own frame.
pub(crate) fn colliders(scene: &Resolved) -> BTreeMap<&NodeId, Collider> {
    scene
        .shapes
        .iter()
        .filter(|(_, s)| !s.mesh.triangles.is_empty())
        .map(|(id, s)| (id, Collider::new(s)))
        .filter(|(_, c)| !c.is_empty())
        .collect()
}

/// Whether the two share more than contact.
pub(crate) fn overlap(a: &Collider, b: &Collider) -> Option<f64> {
    let v = a.overlap(b);
    (v > OVERLAP * a.volume().min(b.volume()) && v > 1e-9).then_some(v)
}

/// World bounding box of a shape posed by `t`.
pub(crate) fn bounds(shape: &Shape, t: &Transform) -> ([f64; 3], [f64; 3]) {
    let (lo, hi) = shape.bounds();
    let corners = (0..8).map(|i| t.apply([0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] })));
    corners.fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(l, h), p| {
        ([0, 1, 2].map(|k| l[k].min(p[k])), [0, 1, 2].map(|k| h[k].max(p[k])))
    })
}

pub(crate) fn near(a: &([f64; 3], [f64; 3]), b: &([f64; 3], [f64; 3]), margin: f64) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] + margin && b.0[k] <= a.1[k] + margin)
}

/// Returns the pairs that touch at rest.
pub(crate) fn check<'a>(scene: &'a Resolved, out: &mut Vec<Diagnostic>) -> HashSet<(&'a NodeId, &'a NodeId)> {
    let walk = scene.scene.walk();
    let nodes: BTreeMap<&NodeId, &Node> = walk.iter().map(|(n, _)| (&n.id, *n)).collect();
    let hosts: BTreeMap<&NodeId, &NodeId> =
        walk.iter().flat_map(|(n, _)| n.voids.iter().map(move |v| (&v.id, &n.id))).collect();
    // What a node is placed on, a cavity's host for a cutter.
    let support = |id: &NodeId| nodes[id].support().map(|s| *hosts.get(s).unwrap_or(&s));
    let recessed =
        |a: &NodeId, b: &NodeId| matches!(nodes[a].placement, Some(Placement::Recess { .. })) && support(a) == Some(b);
    let local = colliders(scene);
    let world: BTreeMap<&NodeId, Collider> = local.iter().map(|(id, c)| (*id, c.placed(&scene.rest[*id]))).collect();
    let boxes: BTreeMap<&NodeId, _> =
        world.keys().map(|id| (*id, bounds(&scene.shapes[*id], &scene.rest[*id]))).collect();
    let faces: BTreeMap<&NodeId, _> = world.keys().map(|id| (*id, Faces::new(&scene.shapes[*id].mesh))).collect();
    let ids: Vec<&NodeId> = world.keys().copied().collect();
    let mut touching: HashSet<(&NodeId, &NodeId)> = HashSet::new();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            if !near(&boxes[a], &boxes[b], TOUCH) {
                continue;
            }
            if world[a].gap(&world[b], TOUCH) < TOUCH {
                touching.extend([(*a, *b), (*b, *a)]);
            }
            for (x, y) in [(*a, *b), (*b, *a)] {
                let (on, under) = ((&faces[x], &scene.rest[x]), (&faces[y], &scene.rest[y]));
                let area = coplanar(on, under, &boxes[y], &world[y]);
                if area > COPLANAR {
                    let msg = format!("faces of `{}` and `{}` lie in one plane, facing the same way", x.0, y.0);
                    out.push(finding(
                        &Z_FIGHTING,
                        x,
                        msg,
                        "an offset of at least 0.5 mm",
                        format!("{:.1} cm² coplanar", area * 1e4),
                    ));
                    break;
                }
            }
            if recessed(a, b) || recessed(b, a) {
                continue;
            }
            if let Some(v) = overlap(&world[a], &world[b]) {
                let actual = format!("{:.1} cm³ shared", v * 1e6);
                let d = if support(a) == Some(b) {
                    finding(
                        &BURIED,
                        a,
                        format!("`{}` sinks into its support `{}`", a.0, b.0),
                        "resting on its surface",
                        actual,
                    )
                } else if support(b) == Some(a) {
                    finding(
                        &BURIED,
                        b,
                        format!("`{}` sinks into its support `{}`", b.0, a.0),
                        "resting on its surface",
                        actual,
                    )
                } else {
                    finding(&PENETRATION, a, format!("`{}` and `{}` intersect", a.0, b.0), "no shared volume", actual)
                };
                out.push(d);
            }
        }
    }
    if ids.len() > 1 {
        for id in ids.iter().filter(|id| !touching.iter().any(|(a, _)| a == *id)) {
            let msg = format!("`{}` touches nothing", id.0);
            out.push(finding(&FLOATING, id, msg, format!("within {} mm of a support", TOUCH * 1e3), "in the air"));
        }
    }
    for id in &ids {
        let NodeKind::Asset { key, .. } = &nodes[*id].kind else { continue };
        let shape = &scene.shapes[*id];
        if !shape.solid && flipped(&shape.mesh) {
            out.push(finding(
                &FLIPPED_NORMALS,
                id,
                format!("`{}` has triangles facing inward", id.0),
                "outward faces",
                "some inward",
            ));
        }
        let (lo, hi) = boxes[id];
        let height = hi[1] - lo[1];
        if let Some((word, min, max)) = SIZES.iter().find(|(w, ..)| key.0.contains(w))
            && !(*min..=*max).contains(&height)
        {
            let msg = format!(
                "`{}` is {:.1} cm tall; a real {word} is {:.0}–{:.0} cm",
                id.0,
                height * 100.0,
                min * 100.0,
                max * 100.0
            );
            out.push(finding(
                &IMPLAUSIBLE_SIZE,
                id,
                msg,
                format!("{:.0}–{:.0} cm", min * 100.0, max * 100.0),
                format!("{:.1} cm", height * 100.0),
            ));
        }
    }
    touching
}

/// Real heights by a word in the asset key, first match wins.
// ponytail: a short table of common products; extend it as briefs name new ones.
const SIZES: [(&str, f64, f64); 14] = [
    ("headphones", 0.12, 0.30),
    ("earbuds", 0.02, 0.08),
    ("phone", 0.10, 0.20),
    ("watch", 0.025, 0.07),
    ("serum", 0.04, 0.20),
    ("perfume", 0.04, 0.20),
    ("bottle", 0.04, 0.40),
    ("mug", 0.06, 0.16),
    ("cup", 0.05, 0.16),
    ("candle", 0.04, 0.35),
    ("sneaker", 0.06, 0.20),
    ("shoe", 0.06, 0.20),
    ("lamp", 0.15, 1.90),
    ("chair", 0.60, 1.30),
];

/// Coplanar area that reads as z-fighting.
const COPLANAR: f64 = 1e-5;
/// Triangles of a shape sampled for coplanar faces.
const SAMPLES: usize = 512;

/// A mesh as `coplanar` reads it. The tree its rays go through is made for the first of them:
/// a scan can have millions of triangles, and most lie nowhere near another node.
struct Faces<'a> {
    mesh: &'a TriMesh,
    area: f64,
    tree: LazyCell<Option<parry3d_f64::shape::TriMesh>, Box<dyn FnOnce() -> Option<parry3d_f64::shape::TriMesh> + 'a>>,
}

impl<'a> Faces<'a> {
    fn new(mesh: &'a TriMesh) -> Self {
        let p = |i: u32| mesh.positions[i as usize].map(f64::from);
        let area = |t: &[u32; 3]| length(cross(sub(p(t[1]), p(t[0])), sub(p(t[2]), p(t[0])))) / 2.0;
        let tree = move || {
            let points = mesh.positions.iter().map(|p| Vector::from(p.map(f64::from))).collect();
            parry3d_f64::shape::TriMesh::new(points, mesh.triangles.clone()).ok()
        };
        Faces { mesh, area: mesh.triangles.iter().map(area).sum(), tree: LazyCell::new(Box::new(tree)) }
    }
}

/// Area of `a`'s faces lying on a face of `b` that faces the same way. A point just outside
/// such a face of `a` is also outside `b`, and `b`'s surface is right behind it.
fn coplanar(
    (a, ta): (&Faces, &Transform),
    (b, tb): (&Faces, &Transform),
    around: &([f64; 3], [f64; 3]),
    wb: &Collider,
) -> f64 {
    const LIFT: f64 = 5e-4;
    let to_b = tb.inverse();
    let m = a.mesh;
    let step = m.triangles.len().div_ceil(SAMPLES).max(1);
    let (mut hit, mut seen) = (0.0, 0.0);
    for tri in m.triangles.iter().step_by(step) {
        let [p, q, r] = tri.map(|i| ta.apply(m.positions[i as usize].map(f64::from)));
        let n = cross(sub(q, p), sub(r, p));
        let area = length(n) / 2.0;
        if area < 1e-12 {
            continue;
        }
        seen += area;
        let n = normalize(n);
        let o = add(scale(add(add(p, q), r), 1.0 / 3.0), scale(n, LIFT));
        if !near(&(o, o), around, 1.2 * LIFT) {
            continue;
        }
        let back = Ray::new(to_b.apply(o).into(), to_b.rotate(scale(n, -1.0)).into());
        let behind = b.tree.as_ref().and_then(|b| b.cast_local_ray(&back, 1.2 * LIFT / tb.scale, false));
        if behind.is_some_and(|t| (t * tb.scale - LIFT).abs() < 0.2 * LIFT) && !wb.contains(o) {
            hit += area;
        }
    }
    if seen > 0.0 { hit / seen * a.area * ta.scale * ta.scale } else { 0.0 }
}

/// A part with negative volume, or an edge two triangles run the same way.
fn flipped(m: &TriMesh) -> bool {
    let p = |i: u32| m.positions[i as usize].map(f64::from);
    let mut volume: BTreeMap<u32, f64> = BTreeMap::new();
    let mut edges = HashSet::new();
    for (t, part) in m.triangles.iter().zip(&m.parts) {
        *volume.entry(*part).or_default() += dot(p(t[0]), cross(p(t[1]), p(t[2]))) / 6.0;
        for k in 0..3 {
            if !edges.insert((t[k], t[(k + 1) % 3])) {
                return true;
            }
        }
    }
    volume.values().any(|v| *v < 0.0)
}
