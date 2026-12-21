//! Primitives and extruded text as manifold solids, centered on their bounding box.
//! Tessellation is fixed, so the same node always gives the same triangles.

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
    let count = glyphs.to_polygons().len();
    let mut f = fillet.clamp(0.0, depth / 2.0);
    while f > 1e-5 && glyphs.offset(-f, JoinType::Miter, 2.0, CIRCLE).to_polygons().len() != count {
        f /= 2.0;
    }
    if f <= 1e-5 {
        return Ok((recenter(glyphs.extrude(depth)), 0.0));
    }
    match rounded_extrusion(&glyphs.to_polygons(), depth, f) {
        Some(m) => Ok((recenter(m), f)),
        None => Ok((recenter(glyphs.extrude(depth)), 0.0)),
    }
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
