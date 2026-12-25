//! Primitives and extruded text as manifold solids, centered on their bounding box.
//! Tessellation is fixed, so the same node always gives the same triangles.

use crate::{add, axis_angle, cross, dot, length, mul, normalize, rotate, scale, sub};
use aes_assets::TriMesh;
use manifold3d::{CrossSection, FillRule, JoinType, Manifold, MeshGL, triangulate_polygons};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use std::f64::consts::{FRAC_PI_2, PI};

/// Segments of a full circle.
pub const CIRCLE: i32 = 64;
/// Segments of a quarter-circle fillet.
const QUARTER: usize = 8;

pub fn round_box(size: [f64; 3], fillet: f64) -> Manifold {
    let f = fillet.min(size[0] / 2.0).min(size[1] / 2.0).min(size[2] / 2.0);
    if f <= 0.0 {
        return Manifold::cube(size[0], size[1], size[2], true);
    }
    let h = size.map(|s| s / 2.0 - f);
    let corners: Vec<Manifold> = (0..8)
        .map(|i| {
            let sign = |bit: usize| if i & bit == 0 { -1.0 } else { 1.0 };
            Manifold::sphere(f, (QUARTER * 4) as i32).translate(sign(1) * h[0], sign(2) * h[1], sign(4) * h[2])
        })
        .collect();
    Manifold::batch_hull(&corners)
}

/// Along Y, its rims rounded by `fillet`.
pub fn cylinder(radius: f64, height: f64, fillet: f64) -> Manifold {
    let f = fillet.min(radius).min(height / 2.0).max(0.0);
    let (r, h) = (radius, height / 2.0);
    let mut profile = vec![[0.0, -h]];
    profile.extend(arc([r - f, -h + f], f, -FRAC_PI_2, 0.0));
    profile.extend(arc([r - f, h - f], f, 0.0, FRAC_PI_2));
    profile.push([0.0, h]);
    about_y(&profile)
}

pub fn sphere(radius: f64) -> Manifold {
    Manifold::sphere(radius, CIRCLE)
}

/// Along Y; `height` includes the caps.
pub fn capsule(radius: f64, height: f64) -> Manifold {
    let half = (height / 2.0 - radius).max(0.0);
    Manifold::batch_hull(&[sphere(radius).translate(0.0, -half, 0.0), sphere(radius).translate(0.0, half, 0.0)])
}

/// In the XZ plane.
pub fn torus(major: f64, minor: f64) -> Manifold {
    let circle: Vec<[f64; 2]> = arc([major, 0.0], minor, -PI, PI - 2.0 * PI / CIRCLE as f64).collect();
    about_y(&circle)
}

/// Floor curving up into a back wall: the floor's top and the wall's front are the visible
/// surface, `THICKNESS` behind them. `size` is width, height and depth.
pub fn cyclorama(size: [f64; 3], curve: f64) -> Manifold {
    const THICKNESS: f64 = 0.01;
    let [w, h, d] = size;
    let c = curve.clamp(0.0, (d - THICKNESS).min(h - THICKNESS));
    // (z, y), counter-clockwise: the visible surface from the front edge back and up, then
    // the back face down and the underside forward.
    let back = -d / 2.0;
    let mut outline = vec![[d / 2.0, 0.0]];
    outline.extend(arc([back + THICKNESS + c, c], c, -FRAC_PI_2, -PI).collect::<Vec<_>>());
    outline.extend([[back + THICKNESS, h], [back, h], [back, -THICKNESS], [d / 2.0, -THICKNESS]]);
    // Counter-clockwise in (z, y) seen from -X; the shoelace sign settles it.
    if area(&outline) < 0.0 {
        outline.reverse();
    }
    let slab = CrossSection::from_simple_polygon(&outline).extrude(w);
    // (z, y, e) -> (x = -e + w/2, y, z): a proper rotation of the extrusion axes.
    let m = [0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, w / 2.0, 0.0, 0.0];
    let s = slab.transform(&m);
    recenter(s)
}

/// Text `size` tall at the cap height, `depth` deep, facing +Z, its front edges rounded by
/// `fillet`; lines are stacked by 1.2 em and placed by `align` (-1 start, 0 center, 1 end).
/// Glyphs the font lacks are skipped. Returns the solid and the fillet used: halved until
/// every stroke survives the inset, 0 when the rounded outline does not close.
// ponytail: no kerning or shaping; Text3d is for short logotypes. Use parley's shaping here
// if 3D text ever needs scripts that join.
pub fn text(
    font: &[u8],
    text: &str,
    size: f64,
    depth: f64,
    fillet: f64,
    align: f64,
) -> Result<(Manifold, f64), String> {
    let font = FontRef::new(font).map_err(|e| format!("the font does not load: {e}"))?;
    let em = f64::from(font.head().map_err(|e| e.to_string())?.units_per_em());
    let cap = font.os2().ok().and_then(|t| t.s_cap_height()).map(f64::from).filter(|c| *c > 0.0).unwrap_or(0.7 * em);
    let k = size / cap;
    let (charmap, outlines) = (font.charmap(), font.outline_glyphs());
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let mut polygons: Vec<Vec<[f64; 2]>> = vec![];
    for (row, line) in text.lines().enumerate() {
        let mut pen = Flatten { k, x: 0.0, y: -(row as f64) * 1.2 * em * k, polygons: vec![] };
        for ch in line.chars() {
            let Some(gid) = charmap.map(ch) else { continue };
            if let Some(g) = outlines.get(gid) {
                g.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen)
                    .map_err(|e| e.to_string())?;
            }
            pen.x += f64::from(metrics.advance_width(gid).unwrap_or(0.0)) * k;
        }
        let shift = -pen.x * (align + 1.0) / 2.0;
        polygons.extend(pen.polygons.into_iter().map(|p| p.into_iter().map(|[x, y]| [x + shift, y]).collect()));
    }
    // Overlapping contours (common in variable fonts) merge here.
    let glyphs = CrossSection::from_polygons_with_fill_rule(&polygons, FillRule::NonZero).simplify(1e-7);
    if glyphs.is_empty() {
        return Err("the font has none of the text's characters".into());
    }
    let (m, used) = push(&glyphs, depth, fillet);
    Ok((recenter(m), used))
}

/// `section` pushed `depth` along +Z, and the fillet its front got.
fn push(section: &CrossSection, depth: f64, fillet: f64) -> (Manifold, f64) {
    let count = section.to_polygons().len();
    let mut f = fillet.clamp(0.0, depth / 2.0);
    while f > 1e-5 && section.offset(-f, JoinType::Miter, 2.0, CIRCLE).to_polygons().len() != count {
        f /= 2.0;
    }
    match if f <= 1e-5 { None } else { rounded_extrusion(&section.to_polygons(), depth, f) } {
        Some(m) => (m, f),
        None => (section.extrude(depth), 0.0),
    }
}

/// Along Y, its rims rounded by `fillet`.
pub fn cone(bottom: f64, top: f64, height: f64, fillet: f64) -> Manifold {
    let h = height / 2.0;
    turned(&[[0.0, -h], [bottom, -h], [top, h], [0.0, h]], fillet, 360.0)
}

/// `profile`, points (distance from the axis, height), closed along the axis and turned about
/// Y, its corners rounded by `fillet`.
pub fn lathe(profile: &[[f64; 2]], fillet: f64, degrees: f64) -> Manifold {
    let mut p = profile.to_vec();
    if let (Some(&[_, first]), Some(&[_, last])) = (profile.first(), profile.last())
        && profile[0] != profile[profile.len() - 1]
    {
        p.extend([[0.0, last], [0.0, first]]);
    }
    turned(&p, fillet, degrees)
}

fn turned(half: &[[f64; 2]], fillet: f64, degrees: f64) -> Manifold {
    // Both sides of the axis, so that rounding leaves the axis alone; revolving takes one.
    let both = [half.to_vec(), half.iter().map(|[x, y]| [-x, *y]).collect()].map(|mut p: Vec<_>| {
        if area(&p) < 0.0 {
            p.reverse();
        }
        p
    });
    let section = CrossSection::from_polygons_with_fill_rule(&both, FillRule::NonZero);
    let inner = section.offset(-fillet, JoinType::Miter, 2.0, CIRCLE);
    let section =
        if fillet > 0.0 && !inner.is_empty() { inner.offset(fillet, JoinType::Round, 2.0, CIRCLE) } else { section };
    Manifold::revolve(&section, CIRCLE, degrees).rotate(-90.0, 0.0, 0.0)
}

/// `outlines` pushed `depth` along Z about z = 0, and the fillet its front got.
pub fn extrude(outlines: &[Vec<[f64; 2]>], depth: f64, fillet: f64, twist_degrees: f64, taper: f64) -> (Manifold, f64) {
    let section = CrossSection::from_polygons_with_fill_rule(outlines, FillRule::EvenOdd).simplify(1e-7);
    let (m, used) = if twist_degrees == 0.0 && taper == 1.0 {
        push(&section, depth, fillet)
    } else {
        let slices = (twist_degrees.abs() / 5.0).ceil() as i32;
        (Manifold::extrude_with_options(&section, depth, slices, twist_degrees, taper, taper), 0.0)
    };
    (m.translate(0.0, 0.0, -depth / 2.0), used)
}

/// Balls at `points`, melted together within `blend`.
pub fn blob(points: &[[f64; 3]], radius: f64, blend: f64) -> Manifold {
    let out = radius + blend;
    let (lo, hi) = points.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
        (std::array::from_fn(|i| lo[i].min(p[i] - out)), std::array::from_fn(|i| hi[i].max(p[i] + out)))
    });
    if points.is_empty() {
        return Manifold::empty();
    }
    let extent = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f64::max);
    let distance = |x: f64, y: f64, z: f64| {
        let to = |p: &[f64; 3]| (p[0] - x).hypot(p[1] - y).hypot(p[2] - z) - radius;
        -points.iter().map(to).fold(f64::MAX, |a, b| {
            let h = (blend - (a - b).abs()).max(0.0) / blend.max(1e-9);
            a.min(b) - h * h * blend / 4.0
        })
    };
    Manifold::from_sdf(distance, (lo, hi), (radius / 8.0).max(extent / 160.0), 0.0, radius * 1e-3)
}

/// Twenty triangles, split in four `subdivisions` times.
pub fn icosphere(radius: f64, subdivisions: u32) -> TriMesh {
    let g = f64::midpoint(1.0, 5f64.sqrt());
    let mut at: Vec<[f64; 3]> = vec![];
    for (a, b) in [(-1.0, g), (1.0, g), (-1.0, -g), (1.0, -g)] {
        at.extend([[a, b, 0.0], [0.0, a, b], [b, 0.0, a]]);
    }
    // The faces are the triples of points two apart.
    let next = |a: usize, b: usize| (length(sub(at[a], at[b])) - 2.0).abs() < 1e-9;
    let mut faces: Vec<[[f64; 3]; 3]> = vec![];
    for a in 0..12 {
        for b in a + 1..12 {
            for c in b + 1..12 {
                if next(a, b) && next(b, c) && next(a, c) {
                    let out = dot(cross(sub(at[b], at[a]), sub(at[c], at[a])), at[a]) > 0.0;
                    faces.push(if out { [at[a], at[b], at[c]] } else { [at[a], at[c], at[b]] }.map(normalize));
                }
            }
        }
    }
    for _ in 0..subdivisions {
        faces = faces
            .into_iter()
            .flat_map(|[a, b, c]| {
                let [ab, bc, ca] = [(a, b), (b, c), (c, a)].map(|(p, q)| normalize(add(p, q)));
                [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
            })
            .collect();
    }
    soup(faces.into_iter().map(|t| t.map(|p| scale(p, radius))))
}

/// Triangles that share no vertices, of part 0 and without normals.
fn soup(triangles: impl Iterator<Item = [[f64; 3]; 3]>) -> TriMesh {
    let positions: Vec<[f32; 3]> = triangles.flatten().map(|p| p.map(|c| c as f32)).collect();
    let n = positions.len() as u32 / 3;
    TriMesh {
        positions,
        triangles: (0..n).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect(),
        parts: vec![0; n as usize],
        ..TriMesh::default()
    }
}

/// Faces of any number of corners. None if one names a vertex that is not there.
pub fn polyhedron(vertices: &[[f64; 3]], faces: &[Vec<u32>]) -> Option<TriMesh> {
    let mut out = vec![];
    for f in faces {
        let p: Vec<[f64; 3]> = f.iter().map(|&i| vertices.get(i as usize).copied()).collect::<Option<_>>()?;
        let n = (0..p.len()).fold([0.0; 3], |n, i| add(n, cross(p[i], p[(i + 1) % p.len()])));
        if p.len() < 3 || length(n) == 0.0 {
            continue;
        }
        let n = normalize(n);
        let u = normalize(sub(p[1], p[0]));
        let v = cross(n, u);
        let flat: Vec<[f64; 2]> = p.iter().map(|q| [dot(*q, u), dot(*q, v)]).collect();
        let fan = || (1..p.len() as u32 - 1).map(|i| [0, i, i + 1]).collect();
        let split = if p.len() == 3 { None } else { triangulate_polygons(&[flat], 1e-12) };
        out.extend(
            split.filter(|s| s.len() == p.len() - 2).unwrap_or_else(fan).iter().map(|t| t.map(|i| p[i as usize])),
        );
    }
    Some(soup(out.into_iter()))
}

/// Skin over horizontal outlines of points (x, z), each at its height.
pub fn loft(sections: &[(f64, Vec<[f64; 2]>)]) -> TriMesh {
    // Seen from above, z runs down the page: an outline counter-clockwise in (x, -z) faces up.
    let mut rings: Vec<(f64, Vec<[f64; 2]>)> = sections
        .iter()
        .filter(|(_, o)| o.len() >= 3)
        .map(|(y, o)| {
            let mut o: Vec<[f64; 2]> = o.iter().map(|[x, z]| [*x, -z]).collect();
            if area(&o) < 0.0 {
                o.reverse();
            }
            (*y, o)
        })
        .collect();
    let n = rings.iter().map(|(_, o)| o.len()).max().unwrap_or(0);
    if rings.iter().any(|(_, o)| o.len() != n) {
        rings.iter_mut().for_each(|(_, o)| *o = resampled(o, n.max(CIRCLE as usize)));
    }
    let lift = |(y, o): &(f64, Vec<[f64; 2]>)| o.iter().map(|[x, z]| [*x, *y, -z]).collect::<Vec<_>>();
    skin(&rings.iter().map(lift).collect::<Vec<_>>(), false)
}

/// `n` points evenly along the closed `outline`, from where it crosses +x.
fn resampled(outline: &[[f64; 2]], n: usize) -> Vec<[f64; 2]> {
    let mid = outline.iter().fold([0.0; 2], |m, p| [m[0] + p[0], m[1] + p[1]]).map(|c| c / outline.len() as f64);
    let angle = |p: &[f64; 2]| (p[1] - mid[1]).atan2(p[0] - mid[0]).abs();
    let first = (0..outline.len()).min_by(|&a, &b| angle(&outline[a]).total_cmp(&angle(&outline[b]))).unwrap_or(0);
    let at = |i: usize| outline[(first + i) % outline.len()];
    let step = |i: usize| (at(i + 1)[0] - at(i)[0]).hypot(at(i + 1)[1] - at(i)[1]);
    let total: f64 = (0..outline.len()).map(step).sum();
    let (mut i, mut gone) = (0, 0.0);
    (0..n)
        .map(|k| {
            let want = total * k as f64 / n as f64;
            while i + 1 < outline.len() && gone + step(i) < want {
                gone += step(i);
                i += 1;
            }
            let t = if step(i) > 0.0 { (want - gone) / step(i) } else { 0.0 };
            [0, 1].map(|c| at(i)[c] + (at(i + 1)[c] - at(i)[c]) * t)
        })
        .collect()
}

/// `section`, or a circle of `radius`, carried along `path`.
pub fn sweep(
    path: &[[f64; 3]],
    radius: Option<f64>,
    section: &[[f64; 2]],
    scales: &[f64],
    closed: bool,
    smooth: bool,
) -> TriMesh {
    const STEPS: usize = 12;
    let mut section = match radius {
        Some(r) => arc([0.0; 2], r, 0.0, 2.0 * PI * 31.0 / 32.0).collect(),
        None => section.to_vec(),
    };
    if area(&section) < 0.0 {
        section.reverse();
    }
    let n = path.len();
    if n < 2 || section.len() < 3 {
        return TriMesh::default();
    }
    let scale_at = |i: usize| scales.get(i).or(scales.last()).copied().unwrap_or(1.0).max(1e-3);
    let (mut points, mut sizes) = (vec![], vec![]);
    for i in 0..if closed { n } else { n - 1 } {
        let near = |k: isize| {
            let j = i as isize + k;
            path[if closed { j.rem_euclid(n as isize) } else { j.clamp(0, n as isize - 1) } as usize]
        };
        let (a, b, c, d) = (near(-1), near(0), near(1), near(2));
        for s in 0..if smooth { STEPS } else { 1 } {
            let t = s as f64 / STEPS as f64;
            // Catmull-Rom.
            points.push(std::array::from_fn(|k| {
                let (p, q) = ((c[k] - a[k]) / 2.0, (d[k] - b[k]) / 2.0);
                let (e, f) = (2.0 * (b[k] - c[k]) + p + q, 3.0 * (c[k] - b[k]) - 2.0 * p - q);
                ((e * t + f) * t + p) * t + b[k]
            }));
            sizes.push(scale_at(i) + (scale_at((i + 1) % n) - scale_at(i)) * t);
        }
    }
    if !closed {
        points.push(path[n - 1]);
        sizes.push(scale_at(n - 1));
    }
    let count = points.len();
    let along = |i: usize| normalize(sub(points[(i + 1) % count], points[i]));
    let last = if closed { count } else { count - 1 };
    // The section's axes at each segment, turned no more than the path itself turns.
    let up = if along(0)[1].abs() > 0.999 { [0.0, 0.0, -1.0] } else { [0.0, 1.0, 0.0] };
    let u = normalize(cross(up, along(0)));
    let mut frames = vec![(u, cross(along(0), u))];
    for i in 1..last {
        let (u, v) = frames[i - 1];
        let turn = between(along(i - 1), along(i));
        frames.push((rotate(turn, u), rotate(turn, v)));
    }
    if closed {
        // The axes come round turned by some angle: undo it evenly along the way.
        let back = rotate(between(along(last - 1), along(0)), frames[last - 1].0);
        let off = dot(back, frames[0].1).atan2(dot(back, frames[0].0)) / (last - 1).max(1) as f64;
        for (i, (u, v)) in frames.iter_mut().enumerate() {
            let q = axis_angle(along(i), -off * i as f64);
            (*u, *v) = (rotate(q, *u), rotate(q, *v));
        }
    }
    let ring = |i: usize| -> Vec<[f64; 3]> {
        let before = if closed { (i + last - 1) % last } else { i.saturating_sub(1) };
        let after = if closed { i } else { i.min(last - 1) };
        let (t, (u, v)) = (along(before), frames[before]);
        // The plane that halves the corner, so that the pipe keeps its width around it.
        let miter = normalize(add(t, along(after)));
        section
            .iter()
            .map(|[x, y]| {
                let q = add(scale(u, x * sizes[i]), scale(v, y * sizes[i]));
                let slide = -dot(q, miter) / dot(t, miter).max(0.2);
                add(points[i], add(q, scale(t, slide)))
            })
            .collect()
    };
    skin(&(0..count).map(ring).collect::<Vec<_>>(), closed)
}

/// The least rotation that turns unit `a` onto unit `b`.
fn between(a: [f64; 3], b: [f64; 3]) -> [f64; 4] {
    let axis = cross(a, b);
    if length(axis) < 1e-12 { [0.0, 0.0, 0.0, 1.0] } else { axis_angle(normalize(axis), length(axis).atan2(dot(a, b))) }
}

/// Rings of equally many points, each counter-clockwise seen from the next one, joined in
/// order, with caps on the ends unless the last joins the first.
fn skin(rings: &[Vec<[f64; 3]>], closed: bool) -> TriMesh {
    let n = rings.first().map_or(0, Vec::len);
    if rings.len() < 2 || n < 3 {
        return TriMesh::default();
    }
    let mut out = vec![];
    for i in 0..if closed { rings.len() } else { rings.len() - 1 } {
        let (a, b) = (&rings[i], &rings[(i + 1) % rings.len()]);
        for j in 0..n {
            let k = (j + 1) % n;
            out.extend([[a[j], a[k], b[k]], [a[j], b[k], b[j]]]);
        }
    }
    if !closed {
        let cap = |r: &[[f64; 3]]| polyhedron(r, &[(0..n as u32).collect()]).expect("its own corners");
        let mut ends = [cap(&rings[0]), cap(&rings[rings.len() - 1])];
        ends[0].triangles.iter_mut().for_each(|t| t.swap(1, 2));
        let point = |m: &TriMesh, i: u32| m.positions[i as usize].map(f64::from);
        out.extend(ends.iter().flat_map(|m| m.triangles.iter().map(|t| t.map(|i| point(m, i)))));
    }
    soup(out.into_iter())
}

/// `count` copies of `item`, its lowest point set on `surface` and its Y along the normal or
/// `upright`, at a random spot, turn and size within `size`, all from `seed`.
pub fn scatter(surface: &TriMesh, item: &TriMesh, count: u32, size: [f64; 2], upright: bool, seed: f32) -> TriMesh {
    let corner = |i: u32| surface.positions[i as usize].map(f64::from);
    let mut reach = 0.0;
    let sums: Vec<f64> = surface
        .triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(corner);
            reach += length(cross(sub(b, a), sub(c, a)));
            reach
        })
        .collect();
    let base = item.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let mut out = TriMesh::default();
    if reach == 0.0 {
        return out;
    }
    for i in 0..count {
        let random = |k: f32| f64::from(crate::field::unit(&[seed, i as f32, k]));
        let t = surface.triangles[sums.partition_point(|s| *s < random(0.0) * reach).min(sums.len() - 1)];
        let [a, b, c] = t.map(corner);
        let (r, s) = (random(1.0).sqrt(), random(2.0));
        let at = add(scale(a, 1.0 - r), add(scale(b, r * (1.0 - s)), scale(c, r * s)));
        let normal = if upright { [0.0, 1.0, 0.0] } else { normalize(cross(sub(b, a), sub(c, a))) };
        let turn = mul(between([0.0, 1.0, 0.0], normal), axis_angle([0.0, 1.0, 0.0], 2.0 * PI * random(3.0)));
        let k = size[0] + (size[1] - size[0]) * random(4.0);
        let first = out.positions.len() as u32;
        let place = |p: &[f32; 3]| [p[0], p[1] - base, p[2]].map(|c| f64::from(c) * k);
        out.positions.extend(item.positions.iter().map(|p| add(at, rotate(turn, place(p))).map(|c| c as f32)));
        out.normals.extend(item.normals.iter().map(|n| rotate(turn, n.map(f64::from)).map(|c| c as f32)));
        out.uvs.extend(&item.uvs);
        out.triangles.extend(item.triangles.iter().map(|t| t.map(|i| i + first)));
        out.parts.extend(&item.parts);
    }
    out
}

/// The polygons extruded `depth` along +Z, the front edge rounded by `f` in `QUARTER`
/// rings, each ring the outline inset along its vertex miters. None if the rings do not
/// close into a manifold.
fn rounded_extrusion(polygons: &[Vec<[f64; 2]>], depth: f64, f: f64) -> Option<Manifold> {
    let miters: Vec<Vec<[f64; 2]>> = polygons
        .iter()
        .map(|p| {
            (0..p.len())
                .map(|i| {
                    let (a, b, c) = (p[(i + p.len() - 1) % p.len()], p[i], p[(i + 1) % p.len()]);
                    // Left normals: the material is left of each edge, outlines and holes alike.
                    let n = |u: [f64; 2], v: [f64; 2]| {
                        let (dx, dy) = (v[0] - u[0], v[1] - u[1]);
                        let l = dx.hypot(dy).max(1e-12);
                        [-dy / l, dx / l]
                    };
                    let (n1, n2) = (n(a, b), n(b, c));
                    let s = 1.0 + n1[0] * n2[0] + n1[1] * n2[1];
                    let m = [(n1[0] + n2[0]) / s.max(1e-3), (n1[1] + n2[1]) / s.max(1e-3)];
                    let l = m[0].hypot(m[1]);
                    if l > 2.0 { [m[0] * 2.0 / l, m[1] * 2.0 / l] } else { m }
                })
                .collect()
        })
        .collect();
    // Ring 0 is the back outline; rings 1..=QUARTER+1 climb the quarter circle to the front.
    let ring = |k: usize| -> (f64, f64) {
        if k == 0 {
            return (0.0, 0.0);
        }
        let t = (k - 1) as f64 / QUARTER as f64 * FRAC_PI_2;
        (f * (1.0 - t.cos()), depth - f + f * t.sin())
    };
    let rings = QUARTER + 2;
    let mut props: Vec<f32> = vec![];
    let mut tris: Vec<u32> = vec![];
    let mut base = 0u32;
    let mut starts = vec![];
    for (p, mt) in polygons.iter().zip(&miters) {
        starts.push(base);
        let n = p.len() as u32;
        for k in 0..rings {
            let (inset, z) = ring(k);
            for (q, d) in p.iter().zip(mt) {
                props.extend([(q[0] + d[0] * inset) as f32, (q[1] + d[1] * inset) as f32, z as f32]);
            }
        }
        for k in 0..rings as u32 - 1 {
            for i in 0..n {
                let j = (i + 1) % n;
                let (a, b) = (base + k * n + i, base + k * n + j);
                let (au, bu) = (a + n, b + n);
                tris.extend([a, b, bu, a, bu, au]);
            }
        }
        base += n * rings as u32;
    }
    let caps = triangulate_polygons(polygons, 1e-12)?;
    // Cap indices run over all outlines in turn; find the outline and the vertex in it.
    let at = |mut i: u32| {
        let mut poly = 0;
        while i >= polygons[poly].len() as u32 {
            i -= polygons[poly].len() as u32;
            poly += 1;
        }
        (starts[poly], polygons[poly].len() as u32, i)
    };
    let front = |i| {
        let (start, n, i) = at(i);
        start + n * (rings as u32 - 1) + i
    };
    let back = |i| {
        let (start, _, i) = at(i);
        start + i
    };
    for t in &caps {
        tris.extend(t.map(front));
        tris.extend([back(t[0]), back(t[2]), back(t[1])]);
    }
    let m = Manifold::from_meshgl(&MeshGL::new(&props, 3, &tris).ok()?).ok()?;
    (m.status().is_ok() && !m.is_empty()).then_some(m)
}

/// Outline commands flattened into polygons, scaled by `k` and offset by the pen position.
struct Flatten {
    k: f64,
    x: f64,
    y: f64,
    polygons: Vec<Vec<[f64; 2]>>,
}

impl Flatten {
    const STEPS: usize = 8;

    fn at(&self, x: f32, y: f32) -> [f64; 2] {
        [self.x + f64::from(x) * self.k, self.y + f64::from(y) * self.k]
    }

    fn last(&self) -> [f64; 2] {
        *self.polygons.last().and_then(|p| p.last()).expect("a contour starts with move_to")
    }

    fn push(&mut self, p: [f64; 2]) {
        self.polygons.last_mut().expect("a contour starts with move_to").push(p);
    }
}

impl OutlinePen for Flatten {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.polygons.push(vec![p]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.push(p);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (a, c, b) = (self.last(), self.at(cx, cy), self.at(x, y));
        for i in 1..=Self::STEPS {
            let t = i as f64 / Self::STEPS as f64;
            let s = 1.0 - t;
            self.push(std::array::from_fn(|k| s * s * a[k] + 2.0 * s * t * c[k] + t * t * b[k]));
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (a, c0, c1, b) = (self.last(), self.at(cx0, cy0), self.at(cx1, cy1), self.at(x, y));
        for i in 1..=Self::STEPS {
            let t = i as f64 / Self::STEPS as f64;
            let s = 1.0 - t;
            self.push(std::array::from_fn(|k| {
                s * s * s * a[k] + 3.0 * s * s * t * c0[k] + 3.0 * s * t * t * c1[k] + t * t * t * b[k]
            }));
        }
    }

    fn close(&mut self) {}
}

/// Points on a circle around `center` from angle `from` to `to`, both included, `QUARTER`
/// segments per quarter turn. A zero radius gives the center once.
fn arc(center: [f64; 2], r: f64, from: f64, to: f64) -> impl Iterator<Item = [f64; 2]> {
    let n = if r <= 0.0 { 0 } else { ((to - from).abs() / FRAC_PI_2 * QUARTER as f64).ceil() as usize };
    (0..=n).map(move |i| {
        let a = if n == 0 { from } else { from + (to - from) * i as f64 / n as f64 };
        [center[0] + r * a.cos(), center[1] + r * a.sin()]
    })
}

fn area(poly: &[[f64; 2]]) -> f64 {
    (0..poly.len())
        .map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Revolves a (radius, y) profile about Y.
fn about_y(profile: &[[f64; 2]]) -> Manifold {
    let mut p = profile.to_vec();
    if area(&p) < 0.0 {
        p.reverse();
    }
    // Manifold revolves about the section's Y axis and makes it Z; turn Z back to Y.
    Manifold::revolve(&CrossSection::from_simple_polygon(&p), CIRCLE, 360.0).rotate(-90.0, 0.0, 0.0)
}

fn recenter(m: Manifold) -> Manifold {
    match m.bounding_box() {
        Some(b) => {
            let (lo, hi) = (b.min(), b.max());
            m.translate(-(lo[0] + hi[0]) / 2.0, -(lo[1] + hi[1]) / 2.0, -(lo[2] + hi[2]) / 2.0)
        }
        None => m,
    }
}
