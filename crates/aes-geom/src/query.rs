//! Distances and overlaps between placed shapes, for the solver and the checkers.

use crate::{Shape, Transform, dot};
use manifold3d::{Manifold, MeshGL};

/// A shape as a closed volume: a Solid as it is, an imported mesh as the convex hulls of its
/// connected parts.
// ponytail: one hull per part is a coarse convex decomposition; a part whose own shape is
// strongly concave (a mug's handle) collides as its hull. Swap in VHACD if that shows.
#[derive(Clone)]
pub struct Collider(Manifold);

impl Collider {
    pub fn new(shape: &Shape) -> Collider {
        let m = &shape.mesh;
        if shape.solid {
            let props: Vec<f32> = m.positions.as_flattened().to_vec();
            let tris: Vec<u32> = m.triangles.as_flattened().to_vec();
            let gl = MeshGL::new(&props, 3, &tris).expect("a well-formed mesh").merge();
            return Collider(Manifold::from_meshgl(&gl).unwrap_or_else(|_| Manifold::empty()));
        }
        let parts = m.parts.iter().max().map_or(0, |p| p + 1);
        let hulls: Vec<Manifold> = (0..parts)
            .map(|part| {
                let points: Vec<[f64; 3]> = m
                    .triangles
                    .iter()
                    .zip(&m.parts)
                    .filter(|(_, p)| **p == part)
                    .flat_map(|(t, _)| t.map(|i| m.positions[i as usize].map(f64::from)))
                    .collect();
                Manifold::hull_pts(&points)
            })
            .collect();
        Collider(Manifold::batch_union(&hulls))
    }

    pub fn placed(&self, t: &Transform) -> Collider {
        Collider(self.0.transform(&t.matrix()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The air between the two, or `search` when it is at least that; 0 when they touch or
    /// overlap.
    pub fn gap(&self, other: &Collider, search: f64) -> f64 {
        self.0.min_gap(&other.0, search)
    }

    /// The volume the two share, in cubic meters.
    pub fn overlap(&self, other: &Collider) -> f64 {
        self.0.intersection(&other.0).volume()
    }

    /// Whether `p` lies inside: an odd number of crossings along a ray out of it.
    pub fn contains(&self, p: [f64; 3]) -> bool {
        let far = [p[0] + 1e3, p[1] + 0.37e3, p[2] + 0.11e3];
        self.0.ray_cast(p, far).len() % 2 == 1
    }

    pub fn volume(&self) -> f64 {
        self.0.volume()
    }
}

impl Collider {
    /// The vertices of its convex hull: what bounds its silhouette from any view. Of a hull with
    /// more than `HULL`, as a finely divided ball has, those farthest out in `HULL` directions,
    /// which bound it to about a thousandth of its size.
    pub fn hull_points(&self) -> Vec<[f64; 3]> {
        const HULL: usize = 2048;
        let gl = self.0.hull().to_meshgl();
        let np = gl.num_prop();
        let points: Vec<[f64; 3]> =
            gl.vert_properties().chunks_exact(np).map(|p| [p[0], p[1], p[2]].map(f64::from)).collect();
        if points.len() <= HULL {
            return points;
        }
        // A Fibonacci spiral: directions spread evenly over the sphere.
        let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        let far = (0..HULL).filter_map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / HULL as f64;
            let (sin, cos) = (golden * i as f64).sin_cos();
            let r = (1.0 - y * y).sqrt();
            (0..points.len()).max_by(|a, b| {
                let along = |p: &usize| dot(points[*p], [r * cos, y, r * sin]);
                along(a).total_cmp(&along(b))
            })
        });
        far.collect::<std::collections::BTreeSet<_>>().into_iter().map(|i| points[i]).collect()
    }
}
