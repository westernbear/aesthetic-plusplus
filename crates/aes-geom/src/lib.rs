//! Node geometry. Primitives are generated analytically with their fillets built in.
//! CSG, voids and feature-edge bevel run only on manifold Solids, in that order.
//! Imported meshes are used as they are, unless `solidify` asks for a watertight repair.

pub mod field;
mod modify;
mod pose;
mod prim;
mod query;

pub use pose::*;
pub use query::Collider;

use aes_assets::{Kind, Registry, TriMesh};
use aes_ir::{CsgOp, Diagnostic, Face, Material, Node, NodeId, NodeKind, Placement, TextAlign};
use manifold3d::{Manifold, MeshGL};
use std::collections::{BTreeMap, HashMap};

aes_ir::codes! {
    NOT_SOLID = "GEO001" Error "CSG, a void or a bevel was applied to a mesh that is not a Solid"
        "Use primitives here, or wrap the asset in ae.geo.solidify(...); imported meshes cannot be cut.";
    SOLIDIFY_FAILED = "GEO002" Error "The imported mesh could not be repaired into a Solid"
        "Use the asset without solidify, CSG, voids or bevel.";
    EMPTY = "GEO003" Error "The CSG result is empty"
        "Make the operands overlap; subtract keeps the base minus every cutter.";
    BEVEL_NARROWED = "GEO004" Warning "The bevel was narrowed to keep thin parts"
        "Use a smaller bevel(...) if the narrowing shows.";
    BEVEL_SKIPPED = "GEO005" Warning "The bevel failed and was left off"
        "Use a smaller bevel(...), or none.";
    UNREADABLE = "GEO006" Error "A registry file this node needs could not be read"
        "Nothing in the program to fix if the key is right: the asset registry is damaged.";
    SHAPELESS = "GEO007" Error "The points given for a shape enclose nothing"
        "Give an outline at least three points that are not in line, a path two, and a face only vertices that exist.";
    TOO_FINE = "GEO008" Error "The shape has too many triangles"
        "Use fewer subdivision levels or scattered copies, or a Height field for fine relief.";
    NO_MORPH = "GEO009" Error "The imported mesh has no such blend shape"
        "Use a name the asset lists.";
}

/// A node's own geometry. `solid` means a closed manifold. Physics uses a solid exactly
/// and an imported mesh through a convex decomposition.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// `mesh.parts` index `materials`.
    pub mesh: TriMesh,
    pub solid: bool,
    /// Each face's resolved material, by `Node.material`'s rule: an operand's or cutter's
    /// faces keep theirs, an asset's parts take `parts` or the node's.
    pub materials: Vec<Material>,
    /// Each void cutter's pose in this node's frame and its own shape: anchors on a cutter
    /// address the cavity it left.
    pub cutters: BTreeMap<NodeId, (Transform, Shape)>,
}

impl Shape {
    /// Axis-aligned bounds in the node's frame; zero for an empty shape.
    pub fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        if self.mesh.positions.is_empty() {
            return ([0.0; 3], [0.0; 3]);
        }
        self.mesh.positions.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
            (std::array::from_fn(|i| lo[i].min(f64::from(p[i]))), std::array::from_fn(|i| hi[i].max(f64::from(p[i]))))
        })
    }

    /// Distance along `dir` (unit) from `origin` to the nearest triangle, either side.
    pub fn ray(&self, origin: [f64; 3], dir: [f64; 3]) -> Option<f64> {
        let p = |i: u32| self.mesh.positions[i as usize].map(f64::from);
        self.mesh
            .triangles
            .iter()
            .filter_map(|t| {
                let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
                let (e1, e2) = (sub(b, a), sub(c, a));
                let h = cross(dir, e2);
                let det = dot(e1, h);
                if det.abs() < 1e-14 {
                    return None;
                }
                let s = sub(origin, a);
                let u = dot(s, h) / det;
                let q = cross(s, e1);
                let v = dot(dir, q) / det;
                let t = dot(e2, q) / det;
                (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-9).then_some(t)
            })
            .min_by(f64::total_cmp)
    }

    fn empty() -> Shape {
        Shape { mesh: TriMesh::default(), solid: false, materials: vec![], cutters: BTreeMap::new() }
    }
}

/// Builds `node`'s own geometry with its voids carved and its bevel applied.
/// CSG operands and void cutters are consumed. Group members are separate shapes, so a
/// group's own geometry is empty. `inherited` is the container's resolved material, or
/// `Material::DEFAULT` at the top. Meshes and fonts come from `assets`.
/// Pushes errors and warnings to `out`; returns None after an error.
pub fn build(node: &Node, inherited: &Material, assets: &Registry, out: &mut Vec<Diagnostic>) -> Option<Shape> {
    let mut b = Builder { assets, out, table: vec![], cutters: BTreeMap::new() };
    let built = b.node(node, inherited, None)?;
    let (table, cutters) = (b.table, b.cutters);
    Some(match built {
        Built::Solid(m) => Shape { cutters, ..shade(&m, table) },
        Built::Mesh(mesh) => Shape { mesh, solid: false, materials: table, cutters },
        Built::Nothing => Shape::empty(),
    })
}

enum Built {
    /// Faces carry their material's index into the table, then their UV if they have one, as
    /// properties.
    Solid(Manifold),
    Mesh(TriMesh),
    Nothing,
}

struct Builder<'a> {
    assets: &'a Registry,
    out: &'a mut Vec<Diagnostic>,
    table: Vec<Material>,
    cutters: BTreeMap<NodeId, (Transform, Shape)>,
}

impl Builder<'_> {
    fn slot(&mut self, m: &Material) -> usize {
        self.table.iter().position(|t| t == m).unwrap_or_else(|| {
            self.table.push(m.clone());
            self.table.len() - 1
        })
    }

    fn tagged(&mut self, m: Manifold, material: &Material) -> Manifold {
        let slot = self.slot(material) as f64;
        m.set_properties(1, move |p, _, _| p[0] = slot)
    }

    fn fail(&mut self, code: &aes_ir::Code, id: &NodeId, msg: String) -> Option<Built> {
        self.out.push(Diagnostic::new(code, Some(id.0.clone()), msg));
        None
    }

    /// The Solid `m`, or a failure if it holds nothing.
    fn shaped(&mut self, m: Manifold, id: &NodeId) -> Option<Built> {
        if m.is_empty() {
            return self.fail(&SHAPELESS, id, format!("`{}` has no volume", id.0));
        }
        Some(Built::Solid(m))
    }

    /// `mesh` drawn with `own`, or a failure if it has no triangles.
    fn meshed(&mut self, mesh: TriMesh, own: &Material, bevel: Option<f64>, id: &NodeId) -> Option<Built> {
        if mesh.triangles.is_empty() {
            return self.fail(&SHAPELESS, id, format!("`{}` has no faces", id.0));
        }
        if bevel.is_some() {
            self.left_off(id, "only primitives with a fillet can be beveled");
        }
        Some(self.skinned(mesh, own))
    }

    /// `bevel` is the widest bevel among the containers this node is an operand or cutter of.
    fn node(&mut self, node: &Node, inherited: &Material, bevel: Option<f64>) -> Option<Built> {
        let own = node.material.as_ref().unwrap_or(inherited);
        let bevel = node.bevel.map(|b| b.0).into_iter().chain(bevel).reduce(f64::max);
        let built = match &node.kind {
            NodeKind::RoundBox { size, fillet } => {
                let limit = size.iter().map(|l| l.0).fold(f64::INFINITY, f64::min) / 2.0;
                Built::Solid(prim::round_box(size.map(|l| l.0), self.fillet(fillet.0, bevel, limit, &node.id)))
            }
            NodeKind::Cylinder { radius, height, fillet } => {
                let f = self.fillet(fillet.0, bevel, radius.0.min(height.0 / 2.0), &node.id);
                Built::Solid(prim::cylinder(radius.0, height.0, f))
            }
            NodeKind::Sphere { radius } => Built::Solid(prim::sphere(radius.0)),
            NodeKind::Capsule { radius, height } => Built::Solid(prim::capsule(radius.0, height.0)),
            NodeKind::Torus { major, minor } => Built::Solid(prim::torus(major.0, minor.0)),
            NodeKind::Cyclorama { size, curve } => {
                if bevel.is_some() {
                    self.left_off(&node.id, "a cyclorama's edges are its curve");
                }
                Built::Solid(prim::cyclorama(size.map(|l| l.0), curve.0))
            }
            NodeKind::Cone { bottom, top, height } => {
                let limit = bottom.0.max(top.0).min(height.0) / 2.0;
                let f = self.fillet(0.0, bevel, limit, &node.id);
                self.shaped(prim::cone(bottom.0, top.0, height.0, f), &node.id)?
            }
            NodeKind::Icosphere { radius, subdivisions } => {
                if 20.0 * 4f64.powi(*subdivisions as i32) > modify::LIMIT as f64 {
                    return self.fail(&TOO_FINE, &node.id, format!("{subdivisions} subdivisions are too many"));
                }
                self.meshed(prim::icosphere(radius.0, *subdivisions), own, bevel, &node.id)?
            }
            NodeKind::Lathe { profile, sweep } => {
                let profile: Vec<_> = profile.iter().map(|p| p.map(|l| l.0)).collect();
                self.shaped(prim::lathe(&profile, bevel.unwrap_or(0.0), sweep.0.to_degrees()), &node.id)?
            }
            NodeKind::Extrude { outlines, depth, fillet, twist, taper } => {
                let outlines: Vec<Vec<_>> =
                    outlines.iter().map(|o| o.iter().map(|p| p.map(|l| l.0)).collect()).collect();
                let f = fillet.0.max(bevel.unwrap_or(0.0));
                let (m, used) = prim::extrude(&outlines, depth.0, f, twist.0.to_degrees(), *taper);
                if f > 0.0 && used == 0.0 {
                    self.left_off(&node.id, "a turned, tapered or too thin front does not round");
                } else if used < f * 0.999 {
                    self.narrowed(&node.id, f, used, "thin parts of the outline");
                }
                self.shaped(m, &node.id)?
            }
            NodeKind::Sweep { path, radius, section, scales, closed, smooth } => {
                let path: Vec<_> = path.iter().map(|p| p.map(|l| l.0)).collect();
                let section: Vec<_> = section.iter().map(|p| p.map(|l| l.0)).collect();
                let mesh = prim::sweep(&path, radius.map(|r| r.0), &section, scales, *closed, *smooth);
                self.meshed(mesh, own, bevel, &node.id)?
            }
            NodeKind::Loft { sections } => {
                let sections: Vec<_> =
                    sections.iter().map(|s| (s.height.0, s.outline.iter().map(|p| p.map(|l| l.0)).collect())).collect();
                self.meshed(prim::loft(&sections), own, bevel, &node.id)?
            }
            NodeKind::Blob { points, radius, blend } => {
                if bevel.is_some() {
                    self.left_off(&node.id, "a blob has no edges");
                }
                let points: Vec<_> = points.iter().map(|p| p.map(|l| l.0)).collect();
                self.shaped(prim::blob(&points, radius.0, blend.0), &node.id)?
            }
            NodeKind::Polyhedron { vertices, faces } => {
                let vertices: Vec<_> = vertices.iter().map(|p| p.map(|l| l.0)).collect();
                match prim::polyhedron(&vertices, faces) {
                    Some(mesh) => self.meshed(mesh, own, bevel, &node.id)?,
                    None => {
                        let msg = format!("a face names a vertex past the last, {}", vertices.len() as i64 - 1);
                        return self.fail(&SHAPELESS, &node.id, msg);
                    }
                }
            }
            NodeKind::Scatter { operands, count, size, upright } => {
                let mut parts = vec![];
                for o in operands {
                    parts.push(match self.node(o, own, bevel)? {
                        Built::Solid(m) => creased(raw(&m)),
                        Built::Mesh(m) => m,
                        Built::Nothing => return self.not_solid(o),
                    });
                }
                let [surface, item] = &parts[..] else { unreachable!("Scene::validate gives a scatter two operands") };
                if item.triangles.len().saturating_mul(*count as usize) > modify::LIMIT {
                    let msg = format!("{count} copies of {} triangles are too many", item.triangles.len());
                    return self.fail(&TOO_FINE, &node.id, msg);
                }
                // 24 bits: what a float holds exactly.
                let seed = (aes_ir::seed(&node.id, "scatter") & 0xFF_FFFF) as f32;
                let mut mesh = prim::scatter(surface, item, *count, *size, *upright, seed);
                if parts.iter().any(|p| p.uvs.is_empty()) {
                    mesh.uvs.clear();
                }
                Built::Mesh(mesh)
            }
            NodeKind::Text3d { text, font, size, depth, fillet, align } => {
                let bytes = match self.assets.file(&font.0, Kind::Font) {
                    Ok(b) => b,
                    Err(e) => return self.fail(&UNREADABLE, &node.id, format!("font `{}`: {e}", font.0)),
                };
                let align = match align {
                    TextAlign::Start => -1.0,
                    TextAlign::Center => 0.0,
                    TextAlign::End => 1.0,
                };
                let f = fillet.0.max(bevel.unwrap_or(0.0));
                match prim::text(&bytes, text, size.0, depth.0, f, align) {
                    Ok((m, used)) => {
                        if f > 0.0 && used == 0.0 {
                            self.left_off(&node.id, "the outline does not round cleanly");
                        } else if used < f * 0.999 {
                            self.narrowed(&node.id, f, used, "thin strokes");
                        }
                        Built::Solid(m)
                    }
                    Err(e) => return self.fail(&UNREADABLE, &node.id, format!("font `{}`: {e}", font.0)),
                }
            }
            NodeKind::Csg { op, operands } => self.csg(node, *op, operands, own, bevel)?,
            NodeKind::Asset { key, height, parts, solidify, file_materials, morphs } => {
                let imported = match self.assets.mesh(&key.0) {
                    Ok(i) => i,
                    Err(e) => return self.fail(&UNREADABLE, &node.id, format!("mesh `{}`: {e}", key.0)),
                };
                let mut mesh = imported.mesh;
                let names: Vec<_> = imported.morphs.iter().map(|m| m.name.as_str()).collect();
                if let Some(m) = morphs.iter().find(|m| !names.contains(&m.name.as_str())) {
                    let msg = format!("`{}` has no blend shape `{}`; it has: {}", key.0, m.name, names.join(", "));
                    return self.fail(&NO_MORPH, &node.id, msg);
                }
                let mut deformed = false;
                for shape in &imported.morphs {
                    let given = morphs.iter().rfind(|m| m.name == shape.name).map(|m| m.weight as f32);
                    let weight = given.unwrap_or(shape.weight);
                    if weight != 0.0 {
                        deformed = true;
                        for (p, d) in mesh.positions.iter_mut().zip(&shape.by) {
                            *p = std::array::from_fn(|i| p[i] + d[i] * weight);
                        }
                    }
                }
                if deformed {
                    mesh.normals = aes_assets::vertex_normals(&mesh.positions, &mesh.triangles);
                }
                if let Some(h) = height {
                    let ys = mesh.positions.iter().map(|p| p[1]);
                    let extent = ys.clone().fold(f32::MIN, f32::max) - ys.fold(f32::MAX, f32::min);
                    if extent > 0.0 {
                        let k = h.0 as f32 / extent;
                        mesh.positions.iter_mut().for_each(|p| *p = p.map(|c| c * k));
                    }
                }
                let from_file = *file_materials && node.material.is_none();
                let mut slots: HashMap<(u32, u32), u32> = HashMap::new();
                for (part, face) in mesh.parts.iter_mut().zip(&imported.faces) {
                    *part = *slots.entry((*part, *face)).or_insert_with(|| {
                        let name = imported.parts.get(*part as usize);
                        let rest = if from_file { &imported.materials[*face as usize] } else { own };
                        self.slot(parts.iter().find(|p| Some(&p.part) == name).map_or(rest, |p| &p.material)) as u32
                    });
                }
                match (*solidify, bevel) {
                    (false, Some(_)) => {
                        return self.fail(
                            &NOT_SOLID,
                            &node.id,
                            format!("`{}` is beveled but is not a Solid", node.id.0),
                        );
                    }
                    (false, None) => Built::Mesh(mesh),
                    (true, _) => {
                        let Some(m) = solidify_mesh(&mesh) else {
                            let msg = format!("`{}` does not close into a manifold", key.0);
                            return self.fail(&SOLIDIFY_FAILED, &node.id, msg);
                        };
                        if bevel.is_some() {
                            self.left_off(&node.id, "an imported mesh has no primitive edges to round");
                        }
                        Built::Solid(m)
                    }
                }
            }
            NodeKind::Group { .. } => Built::Nothing,
        };
        let built = match built {
            Built::Solid(m) => Built::Solid(self.tagged_if_bare(m, own)),
            other => other,
        };
        let built = node.modifiers.iter().try_fold(built, |b, m| self.modify(&node.id, b, m))?;
        if node.voids.is_empty() {
            return Some(built);
        }
        let Built::Solid(mut host) = built else {
            return self.fail(&NOT_SOLID, &node.id, format!("`{}` has voids but is not a Solid", node.id.0));
        };
        let host_bounds = bounds(&host);
        for cutter in &node.voids {
            let Some(Built::Solid(c)) = self.node(cutter, own, bevel) else { return self.not_solid(cutter) };
            let Some(Placement::Carve { face, offset }) = cutter.placement else {
                unreachable!("Scene::validate gives every cutter a Carve")
            };
            let t = carve(host_bounds, bounds(&c), face, offset.map(|l| l.0));
            self.cutters.insert(cutter.id.clone(), (t, shade(&c, self.table.clone())));
            host = host.difference(&c.transform(&t.matrix()));
        }
        Some(Built::Solid(host))
    }

    /// The fillet a primitive gets: its own or the bevel, whichever is wider, at most `limit`.
    fn fillet(&mut self, own: f64, bevel: Option<f64>, limit: f64, id: &NodeId) -> f64 {
        let f = own.max(bevel.unwrap_or(0.0));
        if bevel.is_some_and(|b| b > limit) {
            self.narrowed(id, f, limit, "the shape's own size");
        }
        f.min(limit)
    }

    fn narrowed(&mut self, id: &NodeId, asked: f64, used: f64, by: &str) {
        let msg = format!("bevel {:.2} mm narrowed to {:.2} mm by {by}", asked * 1e3, used * 1e3);
        self.out.push(Diagnostic::new(&BEVEL_NARROWED, Some(id.0.clone()), msg));
    }

    fn left_off(&mut self, id: &NodeId, why: &str) {
        self.out.push(Diagnostic::new(
            &BEVEL_SKIPPED,
            Some(id.0.clone()),
            format!("bevel on `{}` left off: {why}", id.0),
        ));
    }

    /// Primitives come untagged; everything built from tagged parts keeps its tags.
    fn tagged_if_bare(&mut self, m: Manifold, own: &Material) -> Manifold {
        if m.num_prop() == 0 { self.tagged(m, own) } else { m }
    }

    fn not_solid(&mut self, n: &Node) -> Option<Built> {
        self.fail(&NOT_SOLID, &n.id, format!("`{}` is not a Solid", n.id.0))
    }

    fn csg(&mut self, node: &Node, op: CsgOp, operands: &[Node], own: &Material, bevel: Option<f64>) -> Option<Built> {
        let mut parts = vec![];
        for o in operands {
            let Some(Built::Solid(m)) = self.node(o, own, bevel) else { return self.not_solid(o) };
            // ponytail: operands are posed by their own `At` only; one resting on another
            // operand sits at the CSG's origin. Seat them here if programs start doing that.
            let pose = match o.placement {
                Some(Placement::At { position, rotation }) => {
                    Transform::from_euler(position.map(|l| l.0), rotation.map(|a| a.0))
                }
                _ => Transform::IDENTITY,
            };
            parts.push(m.transform(&pose.matrix()));
        }
        let result = match op {
            CsgOp::Union => Manifold::batch_union(&parts),
            CsgOp::Difference => match parts.split_first() {
                Some((base, rest)) => base.difference(&Manifold::batch_union(rest)),
                None => Manifold::empty(),
            },
            CsgOp::Intersection => parts.into_iter().reduce(|a, b| a.intersection(&b)).unwrap_or_else(Manifold::empty),
        };
        if result.is_empty() {
            return self.fail(&EMPTY, &node.id, format!("`{}` has no volume", node.id.0));
        }
        Some(Built::Solid(result))
    }
}

/// The translation that sinks a cutter with `cutter` bounds into a host with `host` bounds
/// through `face`: the cutter's outer face flush with the host's, its center at the face's
/// center plus `offset` along the face axes. `Center` puts the two centers together.
pub fn carve(host: ([f64; 3], [f64; 3]), cutter: ([f64; 3], [f64; 3]), face: Face, offset: [f64; 2]) -> Transform {
    let (n, u, v) = face_axes(face);
    let mid = |(lo, hi): ([f64; 3], [f64; 3])| scale(add(lo, hi), 0.5);
    let half = |(lo, hi): ([f64; 3], [f64; 3])| dot(scale(sub(hi, lo), 0.5), n.map(f64::abs));
    let mut t = add(sub(mid(host), mid(cutter)), add(scale(u, offset[0]), scale(v, offset[1])));
    if face != Face::Center {
        t = add(t, scale(n, half(host) - half(cutter)));
    }
    Transform { translation: t, ..Transform::IDENTITY }
}

fn bounds(m: &Manifold) -> ([f64; 3], [f64; 3]) {
    m.bounding_box().map_or(([0.0; 3], [0.0; 3]), |b| (b.min(), b.max()))
}

/// A manifold of `mesh`, its parts as material tags, if its vertices merge into a closed one.
fn solidify_mesh(mesh: &TriMesh) -> Option<Manifold> {
    let mapped = !mesh.uvs.is_empty();
    let props: Vec<f32> = mesh
        .triangles
        .iter()
        .zip(&mesh.parts)
        .flat_map(|(t, &part)| {
            t.iter().flat_map(move |&i| {
                let p = mesh.positions[i as usize];
                let uv = if mapped { &mesh.uvs[i as usize][..] } else { &[] };
                [p[0], p[1], p[2], part as f32].into_iter().chain(uv.iter().copied())
            })
        })
        .collect();
    let tris: Vec<u32> = (0..mesh.triangles.len() as u32 * 3).collect();
    let gl = MeshGL::new(&props, if mapped { 6 } else { 4 }, &tris).ok()?.merge();
    let m = Manifold::from_meshgl(&gl).ok()?;
    (m.status().is_ok() && !m.is_empty()).then_some(m)
}

/// Faces meeting at more than this many degrees get separate normals.
const CREASE_DEGREES: f64 = 35.0;

fn shade(m: &Manifold, materials: Vec<Material>) -> Shape {
    Shape { mesh: creased(raw(m)), solid: true, materials, cutters: BTreeMap::new() }
}

/// The manifold's triangles, without normals.
fn raw(m: &Manifold) -> TriMesh {
    let gl = m.to_meshgl();
    let np = gl.num_prop();
    let props = gl.vert_properties();
    let triangles: Vec<[u32; 3]> = gl.tri_verts().as_chunks().0.to_vec();
    let vertices = || props.chunks_exact(np);
    TriMesh {
        positions: vertices().map(|v| [v[0], v[1], v[2]]).collect(),
        normals: vec![],
        uvs: if np > 5 { vertices().map(|v| [v[4], v[5]]).collect() } else { vec![] },
        parts: triangles
            .iter()
            .map(|t| if np > 3 { props[t[0] as usize * np + 3].round() as u32 } else { 0 })
            .collect(),
        triangles,
    }
}

/// `m` with crease-angle normals: a vertex shared by faces within `CREASE_DEGREES` of each
/// other gets their area-weighted mean.
fn creased(m: TriMesh) -> TriMesh {
    let pos = |i: u32| m.positions[i as usize].map(f64::from);
    let faces = &m.triangles;
    let normals: Vec<[f64; 3]> =
        faces.iter().map(|t| cross(sub(pos(t[1]), pos(t[0])), sub(pos(t[2]), pos(t[0])))).collect();
    let mut at: HashMap<[u64; 3], Vec<usize>> = HashMap::new();
    for (f, t) in faces.iter().enumerate() {
        for &i in t {
            at.entry(pos(i).map(f64::to_bits)).or_default().push(f);
        }
    }
    let cos = CREASE_DEGREES.to_radians().cos();
    let mut mesh = TriMesh::default();
    let mut index: HashMap<(u32, [u32; 3]), u32> = HashMap::new();
    for (f, t) in faces.iter().enumerate() {
        let nf = normalize(normals[f]);
        let corner = t.map(|i| {
            let n = at[&pos(i).map(f64::to_bits)]
                .iter()
                .filter(|&&g| dot(normalize(normals[g]), nf) >= cos)
                .fold([0.0; 3], |acc, &g| add(acc, normals[g]));
            let n = normalize(n).map(|c| c as f32);
            *index.entry((i, n.map(f32::to_bits))).or_insert_with(|| {
                mesh.positions.push(pos(i).map(|c| c as f32));
                mesh.normals.push(n);
                if !m.uvs.is_empty() {
                    mesh.uvs.push(m.uvs[i as usize]);
                }
                mesh.positions.len() as u32 - 1
            })
        });
        mesh.triangles.push(corner);
    }
    mesh.parts = m.parts;
    mesh
}
