//! Modifiers: changes to a node's finished shape, on its triangles. A solid is closed again
//! afterwards; one that no longer closes goes on as a plain mesh.

use crate::field::{Spot, eval, mean};
use crate::{Builder, Built, EMPTY, NOT_SOLID, TOO_FINE, bounds, creased, raw, solidify_mesh};
use crate::{add, axis_angle, cross, dot, face_axes, length, normalize, rotate, scale, sub};
use aes_assets::TriMesh;
use aes_ir::{Axis, Face, Field, Material, Modifier, NodeId};
use manifold3d::Manifold;
use std::collections::HashMap;

/// Most triangles one node may have.
pub const LIMIT: usize = 4_000_000;

type P = [f64; 3];

impl Builder<'_> {
    pub(crate) fn modify(&mut self, id: &NodeId, built: Built, by: &Modifier) -> Option<Built> {
        let solid = matches!(built, Built::Solid(_));
        let mesh = match (built, by) {
            (Built::Nothing, _) => {
                return self.fail(&NOT_SOLID, id, format!("`{}` has modifiers but no shape of its own", id.0));
            }
            (Built::Solid(m), Modifier::Mirror { axis }) => {
                return Some(Built::Solid(m.union(&m.mirror(unit(*axis)))));
            }
            (Built::Solid(m), Modifier::Shell { thickness, open }) => match shell(&m, thickness.0, *open) {
                Some(m) => return Some(Built::Solid(m)),
                None => {
                    let msg = format!("walls {:.1} mm thick leave no room inside `{}`", thickness.0 * 1e3, id.0);
                    return self.fail(&EMPTY, id, msg);
                }
            },
            (Built::Mesh(_), Modifier::Shell { .. }) => {
                return self.fail(&NOT_SOLID, id, format!("`{}` is hollowed but is not a Solid", id.0));
            }
            // A long wall has no vertices along it to turn.
            (Built::Solid(m), Modifier::Twist { .. } | Modifier::Bend { .. }) => {
                let (lo, hi) = bounds(&m);
                raw(&m.refine_to_length(((hi[1] - lo[1]) / 32.0).max(1e-4)))
            }
            (Built::Solid(m), _) => raw(&m),
            (Built::Mesh(m), _) => m,
        };
        if let Modifier::Subdivide { levels, .. } = by
            && (mesh.triangles.len() as f64) * 4f64.powi(*levels as i32) > LIMIT as f64
        {
            let msg = format!("{} triangles split {levels} times are more than {LIMIT}", mesh.triangles.len());
            return self.fail(&TOO_FINE, id, msg);
        }
        let top = match by {
            Modifier::ExtrudeFaces { material: Some(m), .. } => Some(self.slot(m) as u32),
            _ => None,
        };
        let mesh = reshaped(mesh, by, top);
        Some(match if solid { solidify_mesh(&mesh) } else { None } {
            Some(m) => Built::Solid(m),
            None => Built::Mesh(creased(mesh)),
        })
    }

    /// `mesh`, whose triangles know no material yet, drawn with `material`: a Solid if it closes.
    pub(crate) fn skinned(&mut self, mut mesh: TriMesh, material: &Material) -> Built {
        let slot = self.slot(material) as u32;
        mesh.parts.fill(slot);
        if volume(&mesh) < 0.0 {
            mesh.triangles.iter_mut().for_each(|t| t.swap(1, 2));
        }
        match solidify_mesh(&mesh) {
            Some(m) => Built::Solid(m),
            None => Built::Mesh(creased(mesh)),
        }
    }
}

fn unit(axis: Axis) -> P {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

fn volume(m: &TriMesh) -> f64 {
    let p = |i: u32| m.positions[i as usize].map(f64::from);
    m.triangles.iter().map(|t| dot(p(t[0]), cross(p(t[1]), p(t[2])))).sum::<f64>() / 6.0
}

fn reshaped(mut mesh: TriMesh, by: &Modifier, top: Option<u32>) -> TriMesh {
    let ys = mesh.positions.iter().map(|p| f64::from(p[1]));
    let (lo, hi) = (ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max));
    let height = (hi - lo).max(1e-12);
    let mut mirrored = false;
    let mut each = |f: &dyn Fn(P) -> P| {
        mesh.positions.iter_mut().for_each(|p| *p = f(p.map(f64::from)).map(|c| c as f32));
    };
    match by {
        Modifier::Stretch { by } => {
            each(&|p| std::array::from_fn(|i| p[i] * by[i]));
            mirrored = by.iter().product::<f64>() < 0.0;
        }
        Modifier::Twist { angle } => {
            each(&|p| rotate(axis_angle([0.0, 1.0, 0.0], angle.0 * (p[1] - lo) / height), p));
        }
        Modifier::Bend { angle } if angle.0 != 0.0 => {
            let r = height / angle.0;
            each(&|[x, y, z]| {
                let (sin, cos) = (angle.0 * (y - lo) / height).sin_cos();
                [(r + x) * cos - r, lo + (r + x) * sin, z]
            });
        }
        Modifier::Bend { .. } => {}
        Modifier::Taper { top } => {
            each(&|[x, y, z]| {
                let k = 1.0 + (top - 1.0) * (y - lo) / height;
                [x * k, y, z * k]
            });
        }
        Modifier::Mirror { axis } => {
            let first = mesh.positions.len() as u32;
            let flip = |p: &[f32; 3]| std::array::from_fn(|i| if unit(*axis)[i] == 1.0 { -p[i] } else { p[i] });
            let copies: Vec<[f32; 3]> = mesh.positions.iter().map(flip).collect();
            let others: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| [t[0], t[2], t[1]].map(|i| i + first)).collect();
            mesh.positions.extend(copies);
            mesh.uvs.extend_from_within(..);
            mesh.triangles.extend(others);
            mesh.parts.extend_from_within(..);
        }
        Modifier::Subdivide { levels, smooth } => {
            let mut w = Welded::new(&mesh);
            for _ in 0..*levels {
                w = w.split(*smooth);
            }
            return w.mesh();
        }
        Modifier::Displace { by, vector } => return displaced(&mesh, by, *vector),
        Modifier::ExtrudeFaces { depth, scale, .. } => return raised(&mesh, depth, *scale, top),
        Modifier::Shell { .. } => unreachable!("only a Solid is hollowed"),
    }
    if mirrored {
        mesh.triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    mesh
}

/// Its corners, each a vertex with a UV, and its part.
type Polygon = (Vec<(usize, [f32; 2])>, u32);

/// Polygons over shared vertices, each corner with its own UV.
struct Welded {
    at: Vec<P>,
    faces: Vec<Polygon>,
    mapped: bool,
}

impl Welded {
    /// Vertices at one place become one, and pairs of triangles that halve a flat quad become
    /// that quad, so that a box subdivides as a box.
    fn new(mesh: &TriMesh) -> Welded {
        let mut index: HashMap<[u32; 3], usize> = HashMap::new();
        let mut at = vec![];
        let id: Vec<usize> = mesh
            .positions
            .iter()
            .map(|p| {
                *index.entry(p.map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                    at.push(p.map(f64::from));
                    at.len() - 1
                })
            })
            .collect();
        let mapped = !mesh.uvs.is_empty();
        let corner = |i: u32| (id[i as usize], if mapped { mesh.uvs[i as usize] } else { [0.0; 2] });
        let tris: Vec<[(usize, [f32; 2]); 3]> = mesh.triangles.iter().map(|t| t.map(corner)).collect();
        let normal =
            |t: &[(usize, [f32; 2]); 3]| normalize(cross(sub(at[t[1].0], at[t[0].0]), sub(at[t[2].0], at[t[0].0])));
        let reach = |a: usize, b: usize| length(sub(at[a], at[b]));
        // Each triangle's longest edge, from its corner k to the next, joins it to the
        // neighbor that calls the same edge its longest.
        let longest: Vec<usize> = tris
            .iter()
            .map(|t| {
                (0..3).max_by(|&a, &b| reach(t[a].0, t[(a + 1) % 3].0).total_cmp(&reach(t[b].0, t[(b + 1) % 3].0)))
            })
            .map(|k| k.expect("three edges"))
            .collect();
        let mut by_edge: HashMap<(usize, usize), usize> = HashMap::new();
        for (f, t) in tris.iter().enumerate() {
            by_edge.insert((t[longest[f]].0, t[(longest[f] + 1) % 3].0), f);
        }
        let mut faces = vec![];
        for (f, t) in tris.iter().enumerate() {
            let [a, b, c] = [0, 1, 2].map(|k| t[(longest[f] + k) % 3]);
            let mate = by_edge.get(&(b.0, a.0)).copied().filter(|&g| {
                let u = &tris[g];
                let same = |c: (usize, [f32; 2])| u.contains(&c);
                by_edge.get(&(a.0, b.0)) == Some(&f)
                    && mesh.parts[f] == mesh.parts[g]
                    && same(a)
                    && same(b)
                    && dot(normal(t), normal(u)) > 0.99999
            });
            match mate {
                Some(g) if g < f => {}
                Some(g) => faces.push((vec![a, tris[g][(longest[g] + 2) % 3], b, c], mesh.parts[f])),
                None => faces.push((vec![a, b, c], mesh.parts[f])),
            }
        }
        Welded { at, faces, mapped }
    }

    /// Every face cut in one quad a corner. `smooth` moves the vertices by Catmull and Clark's
    /// rule, which keeps the rims of an open mesh as curves.
    fn split(&self, smooth: bool) -> Welded {
        let mut at = self.at.clone();
        let mean = |ps: &mut dyn Iterator<Item = P>| {
            let (sum, n) = ps.fold(([0.0; 3], 0.0), |(s, n), p| (add(s, p), n + 1.0));
            scale(sum, 1.0 / n)
        };
        let centers: Vec<P> = self.faces.iter().map(|(c, _)| mean(&mut c.iter().map(|c| self.at[c.0]))).collect();
        // Each edge: the sum of its faces' centers, how many, and its new vertex.
        let mut edges: HashMap<(usize, usize), (P, u32, usize)> = HashMap::new();
        let mut order = vec![];
        let key = |a: usize, b: usize| (a.min(b), a.max(b));
        for ((c, _), center) in self.faces.iter().zip(&centers) {
            for i in 0..c.len() {
                let k = key(c[i].0, c[(i + 1) % c.len()].0);
                let e = edges.entry(k).or_insert_with(|| {
                    order.push(k);
                    at.push([0.0; 3]);
                    ([0.0; 3], 0, at.len() - 1)
                });
                *e = (add(e.0, *center), e.1 + 1, e.2);
            }
        }
        let mut around = vec![([0.0; 3], 0.0, [0.0; 3], 0.0); self.at.len()];
        for k in &order {
            let (sum, n, new) = edges[k];
            let mid = scale(add(self.at[k.0], self.at[k.1]), 0.5);
            let inner = n == 2;
            at[new] = if smooth && inner { scale(add(scale(mid, 2.0), sum), 0.25) } else { mid };
            for v in [k.0, k.1] {
                let a = &mut around[v];
                if inner { (a.0, a.1) = (add(a.0, mid), a.1 + 1.0) } else { (a.2, a.3) = (add(a.2, mid), a.3 + 1.0) }
            }
        }
        if smooth {
            let mut face_sum = vec![([0.0; 3], 0.0); self.at.len()];
            for ((c, _), center) in self.faces.iter().zip(&centers) {
                for (v, _) in c {
                    face_sum[*v] = (add(face_sum[*v].0, *center), face_sum[*v].1 + 1.0);
                }
            }
            for (v, p) in self.at.iter().enumerate() {
                let ((mids, n, rim, rims), (f, faces)) = (around[v], face_sum[v]);
                at[v] = if rims == 2.0 {
                    scale(add(scale(*p, 2.0), rim), 0.25)
                } else if rims > 0.0 || n < 3.0 {
                    *p
                } else {
                    let r = add(scale(f, 1.0 / faces), scale(mids, 2.0 / n));
                    scale(add(r, scale(*p, n - 3.0)), 1.0 / n)
                };
            }
        }
        let first = at.len();
        at.extend(centers);
        let half = |a: [f32; 2], b: [f32; 2]| [0, 1].map(|k| (a[k] + b[k]) / 2.0);
        let mut faces = vec![];
        for (f, (c, part)) in self.faces.iter().enumerate() {
            let n = c.len();
            let uv = c.iter().fold([0.0; 2], |s, c| [s[0] + c.1[0], s[1] + c.1[1]]).map(|s| s / n as f32);
            for i in 0..n {
                let (before, here, after) = (c[(i + n - 1) % n], c[i], c[(i + 1) % n]);
                let edge = |a: (usize, [f32; 2]), b: (usize, [f32; 2])| (edges[&key(a.0, b.0)].2, half(a.1, b.1));
                faces.push((vec![here, edge(here, after), (first + f, uv), edge(before, here)], *part));
            }
        }
        Welded { at, faces, mapped: self.mapped }
    }

    /// Area-weighted normals of the vertices.
    fn normals(&self) -> Vec<P> {
        let mut out = vec![[0.0; 3]; self.at.len()];
        for (c, _) in &self.faces {
            let p = |i: usize| self.at[c[i % c.len()].0];
            let n = (0..c.len()).fold([0.0; 3], |n, i| add(n, cross(p(i), p(i + 1))));
            c.iter().for_each(|(v, _)| out[*v] = add(out[*v], n));
        }
        out.into_iter().map(normalize).collect()
    }

    fn mesh(&self) -> TriMesh {
        let mut m = TriMesh::default();
        for (c, part) in &self.faces {
            let first = m.positions.len() as u32;
            m.positions.extend(c.iter().map(|(v, _)| self.at[*v].map(|c| c as f32)));
            if self.mapped {
                m.uvs.extend(c.iter().map(|(_, uv)| *uv));
            }
            for i in 1..c.len() as u32 - 1 {
                m.triangles.push([first, first + i, first + i + 1]);
                m.parts.push(*part);
            }
        }
        m
    }
}

fn limits(at: &[P]) -> ([f32; 3], [f32; 3]) {
    at.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
        (std::array::from_fn(|i| lo[i].min(p[i] as f32)), std::array::from_fn(|i| hi[i].max(p[i] as f32)))
    })
}

fn displaced(mesh: &TriMesh, by: &Field, vector: bool) -> TriMesh {
    let mut w = Welded::new(mesh);
    let (lo, hi) = limits(&w.at);
    let mut uv = vec![[0.0; 2]; w.at.len()];
    w.faces.iter().flat_map(|(c, _)| c).for_each(|(v, t)| uv[*v] = *t);
    let normals = w.normals();
    for ((p, n), uv) in w.at.iter_mut().zip(normals).zip(uv) {
        let v = eval(by, &Spot { at: p.map(|c| c as f32), normal: n.map(|c| c as f32), uv, lo, hi });
        *p = add(*p, if vector { v.map(f64::from) } else { scale(n, f64::from(mean(v))) });
    }
    w.mesh()
}

/// Every patch of connected triangles in one plane moved out and scaled about its center,
/// with walls down to where it was. `top` is the moved patches' material.
fn raised(mesh: &TriMesh, depth: &Field, by: f64, top: Option<u32>) -> TriMesh {
    let w = Welded::new(mesh);
    let (lo, hi) = limits(&w.at);
    let corners = |f: usize| w.faces[f].0.iter().map(|(v, _)| *v).collect::<Vec<_>>();
    let edges = |f: usize| {
        let c = corners(f);
        (0..c.len()).map(move |i| (c[i], c[(i + 1) % c.len()]))
    };
    let areas: Vec<P> =
        (0..w.faces.len()).map(|f| edges(f).fold([0.0; 3], |n, (a, b)| add(n, cross(w.at[a], w.at[b])))).collect();
    let owner: HashMap<(usize, usize), usize> =
        (0..w.faces.len()).flat_map(|f| edges(f).map(move |e| (e, f))).collect();
    let mut patch = vec![usize::MAX; w.faces.len()];
    let mut out = Welded { at: w.at.clone(), faces: vec![], mapped: w.mapped };
    for seed in 0..w.faces.len() {
        if patch[seed] != usize::MAX {
            continue;
        }
        let normal = normalize(areas[seed]);
        patch[seed] = seed;
        let mut members = vec![seed];
        let mut i = 0;
        while let Some(&f) = members.get(i) {
            i += 1;
            for (a, b) in edges(f) {
                if let Some(&g) = owner.get(&(b, a))
                    && patch[g] == usize::MAX
                    && w.faces[g].1 == w.faces[f].1
                    && dot(normalize(areas[g]), normal) > 0.9999
                {
                    patch[g] = seed;
                    members.push(g);
                }
            }
        }
        let mut center = [0.0; 3];
        let mut total = 0.0;
        for &f in &members {
            let c = corners(f);
            let mid = scale(c.iter().fold([0.0; 3], |s, v| add(s, w.at[*v])), 1.0 / c.len() as f64);
            center = add(center, scale(mid, length(areas[f])));
            total += length(areas[f]);
        }
        let center = scale(center, 1.0 / total.max(1e-300));
        let spot =
            Spot { at: center.map(|c| c as f32), normal: normal.map(|c| c as f32), uv: w.faces[seed].0[0].1, lo, hi };
        let up = scale(normal, f64::from(mean(eval(depth, &spot))));
        let mut raised: HashMap<usize, usize> = HashMap::new();
        for &f in &members {
            let (c, part) = &w.faces[f];
            let mut lift = |v: usize| {
                *raised.entry(v).or_insert_with(|| {
                    out.at.push(add(add(center, scale(sub(w.at[v], center), by)), up));
                    out.at.len() - 1
                })
            };
            let moved: Vec<_> = c.iter().map(|(v, uv)| (lift(*v), *uv)).collect();
            for i in 0..c.len() {
                let k = (i + 1) % c.len();
                let across = owner.get(&(c[k].0, c[i].0)).is_some_and(|&g| patch[g] == seed);
                if !across {
                    out.faces.push((vec![c[i], c[k], moved[k], moved[i]], *part));
                }
            }
            out.faces.push((moved, top.unwrap_or(*part)));
        }
    }
    out.mesh()
}

/// `m` less its own shape `t` smaller all round, through `open` too.
// ponytail: every vertex moves in until its faces have; a fold tighter than `t` crosses
// itself, which the subtraction still survives. Use an SDF offset if such walls look wrong.
fn shell(m: &Manifold, t: f64, open: Option<Face>) -> Option<Manifold> {
    let (lo, hi) = bounds(m);
    if (0..3).any(|i| hi[i] - lo[i] <= 2.0 * t) {
        return None;
    }
    let mut w = Welded::new(&raw(m));
    let mut planes: Vec<Vec<P>> = vec![vec![]; w.at.len()];
    for (c, _) in &w.faces {
        let p = |i: usize| w.at[c[i % c.len()].0];
        let n = normalize((0..c.len()).fold([0.0; 3], |n, i| add(n, cross(p(i), p(i + 1)))));
        for (v, _) in c {
            if planes[*v].iter().all(|q| dot(*q, n) < 0.9999) {
                planes[*v].push(n);
            }
        }
    }
    for (p, planes) in w.at.iter_mut().zip(&planes) {
        // The least move that takes the vertex `t` behind each of its planes.
        let mut rows = [[1e-6, 0.0, 0.0], [0.0, 1e-6, 0.0], [0.0, 0.0, 1e-6]];
        let mut want = [0.0; 3];
        for n in planes {
            (0..3).for_each(|i| rows[i] = add(rows[i], scale(*n, n[i])));
            want = sub(want, scale(*n, t));
        }
        let [a, b, c] = rows;
        let det = dot(a, cross(b, c));
        let by = [dot(want, cross(b, c)), dot(want, cross(c, a)), dot(want, cross(a, b))].map(|c| c / det);
        *p = add(*p, scale(by, (3.0 * t / length(by).max(1e-12)).min(1.0)));
    }
    let mut inner = solidify_mesh(&w.mesh()).filter(|m| m.volume() > 0.0)?;
    if let Some(face) = open.filter(|f| *f != Face::Center) {
        // The cavity's outline just inside that face, pushed out through the wall.
        let (n, _, _) = face_axes(face);
        let (lo, hi) = bounds(&inner);
        let end = (0..3).map(|i| if n[i] > 0.0 { hi[i] } else { -lo[i] } * n[i].abs()).sum::<f64>();
        let cap = inner.trim_by_plane(n, end - t / 2.0);
        let [x, y, z] = scale(n, 2.0 * t);
        inner = inner.union(&Manifold::batch_hull(&[cap.translate(x, y, z), cap]));
    }
    let hollow = m.difference(&inner);
    (!hollow.is_empty()).then_some(hollow)
}
