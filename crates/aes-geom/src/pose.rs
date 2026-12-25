//! Rigid transforms with uniform scale, and where one shape rests on another.

use crate::Shape;
use aes_ir::Face;

/// Rigid transform plus uniform scale: `p ↦ rotation · (scale · p) + translation`. Rotation is
/// a unit quaternion, xyzw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: f64,
}

impl Transform {
    pub const IDENTITY: Transform = Transform { translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], scale: 1.0 };

    /// A pose as the IR writes one: `rotation` turns about the parent's X, then Y, then Z.
    pub fn from_euler(position: [f64; 3], rotation: [f64; 3]) -> Self {
        Transform { translation: position, rotation: euler(rotation), scale: 1.0 }
    }

    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        add(self.rotate(scale(p, self.scale)), self.translation)
    }

    /// Turns a direction; scale and translation do not apply.
    pub fn rotate(&self, v: [f64; 3]) -> [f64; 3] {
        rotate(self.rotation, v)
    }

    /// `self` expressed in `parent`'s frame, taken to the frame `parent` is expressed in.
    pub fn then(&self, parent: &Transform) -> Transform {
        Transform {
            translation: parent.apply(self.translation),
            rotation: mul(parent.rotation, self.rotation),
            scale: parent.scale * self.scale,
        }
    }

    pub fn inverse(&self) -> Transform {
        let r = conj(self.rotation);
        let s = 1.0 / self.scale;
        Transform { translation: scale(rotate(r, self.translation), -s), rotation: r, scale: s }
    }

    /// Column-major 3x4, as manifold takes it.
    pub fn matrix(&self) -> [f64; 12] {
        let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| scale(self.rotate(e), self.scale));
        let t = self.translation;
        [x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2], t[0], t[1], t[2]]
    }
}

/// Quaternion for turning about X, then Y, then Z, each about the fixed parent axes.
pub fn euler(xyz: [f64; 3]) -> [f64; 4] {
    let q = |axis: [f64; 3], a: f64| axis_angle(axis, a);
    mul(q([0.0, 0.0, 1.0], xyz[2]), mul(q([0.0, 1.0, 0.0], xyz[1]), q([1.0, 0.0, 0.0], xyz[0])))
}

/// The XYZ angles `euler` turns by to give `q`, Y within ±90°. At ±90° X takes the whole
/// turn about the shared axis.
pub fn to_euler(q: [f64; 4]) -> [f64; 3] {
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| rotate(q, e));
    // Columns of R = Rz Ry Rx: x = (cz cy, sz cy, -sy), y = (.., .., cy sx), z = (.., .., cy cx).
    let ay = (-x[2]).clamp(-1.0, 1.0).asin();
    if x[0].hypot(x[1]) < 1e-9 {
        // R's second column is (sin(x ∓ z) · ±1, cos(x ∓ z), 0) with sin y = ±1.
        return [(-x[2] * y[0]).atan2(y[1]), ay, 0.0];
    }
    [y[2].atan2(z[2]), ay, x[1].atan2(x[0])]
}

/// The rotation taking +X, +Y and +Z to the orthonormal, right-handed `x`, `y` and `z`
/// (Shepperd's method).
pub fn from_axes(x: [f64; 3], y: [f64; 3], z: [f64; 3]) -> [f64; 4] {
    let trace = x[0] + y[1] + z[2];
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s]
    } else if x[0] > y[1] && x[0] > z[2] {
        let s = (1.0 + x[0] - y[1] - z[2]).sqrt() * 2.0;
        [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if y[1] > z[2] {
        let s = (1.0 + y[1] - x[0] - z[2]).sqrt() * 2.0;
        [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + z[2] - x[0] - y[1]).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s]
    };
    let n = q.iter().map(|c| c * c).sum::<f64>().sqrt();
    q.map(|c| c / n)
}

pub fn axis_angle(axis: [f64; 3], angle: f64) -> [f64; 4] {
    let (s, c) = (angle / 2.0).sin_cos();
    let a = normalize(axis);
    [a[0] * s, a[1] * s, a[2] * s, c]
}

pub fn mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

pub fn conj(q: [f64; 4]) -> [f64; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

pub fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let u = [q[0], q[1], q[2]];
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, q[3])), cross(u, t))
}

pub fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn length(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

pub fn normalize(a: [f64; 3]) -> [f64; 3] {
    let l = length(a);
    if l > 0.0 { scale(a, 1.0 / l) } else { a }
}

/// The face's outward normal and its two offset axes, in the node's own frame, as
/// `Face`'s doc numbers them.
pub fn face_axes(face: Face) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    match face {
        Face::Top | Face::Center => (y, x, z),
        Face::Bottom => ([0.0, -1.0, 0.0], x, z),
        Face::Front => (z, x, y),
        Face::Back => ([0.0, 0.0, -1.0], x, y),
        Face::Left => ([-1.0, 0.0, 0.0], z, y),
        Face::Right => (x, z, y),
    }
}

/// What of a shape comes down on a surface: all `seat` looks at, which a solver does thousands
/// of times.
#[derive(Debug, Clone)]
pub struct Foot {
    pub bounds: ([f64; 3], [f64; 3]),
    /// Its vertices farthest against the surface's normal, and those rounding could make so.
    pub lowest: Vec<[f64; 3]>,
}

impl Foot {
    /// `shape` in its own orientation, on a surface with the normal `surface`.
    pub fn of(shape: &Shape, surface: [f64; 3]) -> Foot {
        let bounds = shape.bounds();
        let points = || shape.mesh.positions.iter().map(|p| p.map(f64::from));
        let low = points().map(|p| dot(p, surface)).fold(f64::INFINITY, f64::min);
        let slack = 1e-9 * (1.0 + length(bounds.0).max(length(bounds.1)));
        Foot { bounds, lowest: points().filter(|p| dot(*p, surface) <= low + slack).collect() }
    }
}

/// Where a shape, given by its `Foot` on that surface, rests on `face` of `support`, as a transform in the support's frame: `offset`
/// from the face's center along its axes, turned by `yaw` about the surface normal, and sunk
/// `depth` into the surface. The shape keeps its orientation, and its extreme against the
/// surface touches the first point a ray finds coming in along the face normal. On a void
/// cutter (`cavity`) the face is the cavity's inside, found from the cutter's center outward;
/// `Center` puts the two centers together. None when the ray finds no surface.
pub fn seat(
    foot: &Foot,
    support: &Shape,
    face: Face,
    offset: [f64; 2],
    yaw: f64,
    depth: f64,
    cavity: bool,
) -> Option<Transform> {
    let (n, u, v) = face_axes(face);
    let (lo, hi) = support.bounds();
    let center = scale(add(lo, hi), 0.5);
    let on_face = add(center, add(scale(u, offset[0]), scale(v, offset[1])));
    let (lo_s, hi_s) = foot.bounds;
    let own_center = scale(add(lo_s, hi_s), 0.5);
    if face == Face::Center {
        return Some(Transform { translation: sub(on_face, own_center), ..Transform::IDENTITY });
    }
    let reach = length(sub(hi, lo)) + 1.0;
    let (origin, dir, surface) =
        if cavity { (on_face, n, scale(n, -1.0)) } else { (add(on_face, scale(n, reach)), scale(n, -1.0), n) };
    let hit = support.ray(origin, dir)?;
    let p = add(origin, scale(dir, hit));
    let rotation = axis_angle(surface, yaw);
    let lowest = foot.lowest.iter().map(|q| dot(rotate(rotation, *q), surface)).fold(f64::INFINITY, f64::min);
    let c = rotate(rotation, own_center);
    let lateral = sub(sub(p, c), scale(surface, dot(sub(p, c), surface)));
    let translation = add(lateral, scale(surface, dot(p, surface) - depth - lowest));
    Some(Transform { translation, rotation, scale: 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        length(sub(a, b)) < 1e-9
    }

    #[test]
    fn euler_turns_about_x_then_y_then_z() {
        let q = euler([std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2, 0.0]);
        // +Y turns to +Z about X, then +Z turns to +X about Y.
        assert!(close(rotate(q, [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_transform_then_its_inverse_is_the_identity() {
        let t = Transform { translation: [1.0, 2.0, 3.0], rotation: euler([0.3, -0.7, 1.1]), scale: 2.5 };
        let p = [0.4, -0.2, 0.9];
        assert!(close(t.inverse().apply(t.apply(p)), p));
        assert!(close(t.then(&t.inverse()).apply(p), p));
    }
}
