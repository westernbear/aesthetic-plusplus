//! What a field is worth at a point. The patterns are ports of Blender 4.2's Cycles kernel
//! (`kernel/svm/{noise,voronoi,wave,brick,checker,gradient}.h`, `util/hash.h`; Copyright
//! 2011-2022 Blender Foundation, Apache-2.0), in 32-bit floats because the hashes read their
//! bits. `aes-render`'s `field.wgsl` is the same code for the GPU.

use crate::Transform;
use aes_ir::{BlendMode, CellFeature, Channel, Field, GradientShape, MathOp, RampEase, Space, WaveProfile, WaveShape};
use std::f32::consts::{FRAC_PI_2, TAU};

type V = [f32; 3];

/// A place on a node's surface, in the node's frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Spot {
    pub at: V,
    pub normal: V,
    pub uv: [f32; 2],
    /// The node's bounds.
    pub lo: V,
    pub hi: V,
}

/// The one number a field stands for where one is wanted.
pub fn mean(v: V) -> f32 {
    (v[0] + v[1] + v[2]) / 3.0
}

/// `field` at `s`. A `Rim` has no viewer here and is 0.
pub fn eval(field: &Field, s: &Spot) -> V {
    let at = |at: &Option<Box<Field>>| at.as_ref().map_or(s.at, |f| eval(f, s));
    let one = |f: &Field| mean(eval(f, s));
    match field {
        Field::Constant { value } => [*value as f32; 3],
        Field::Tint { color } => rgb(color),
        Field::Coord { space } => match space {
            Space::Object => s.at,
            Space::Box => {
                std::array::from_fn(|i| if s.hi[i] > s.lo[i] { (s.at[i] - s.lo[i]) / (s.hi[i] - s.lo[i]) } else { 0.0 })
            }
            Space::Uv => [s.uv[0], s.uv[1], 0.0],
            Space::Normal => s.normal,
        },
        Field::Noise { at: p, scale, detail, roughness, lacunarity, distortion, w, color } => {
            let k = *scale as f32;
            let p = at(p);
            let axes = if *w != 0.0 { 4 } else { 3 };
            let fbm = |p: [f32; 4]| fbm(p, axes, *detail as f32, *roughness as f32, *lacunarity as f32);
            let mut q = [p[0] * k, p[1] * k, p[2] * k, *w as f32 * k];
            if *distortion != 0.0 {
                let from = q;
                for (i, c) in q.iter_mut().enumerate().take(axes) {
                    *c += snoise(shifted(from, axes, i as f32), axes) * *distortion as f32;
                }
            }
            let v = fbm(q);
            if *color {
                [v, fbm(shifted(q, axes, axes as f32)), fbm(shifted(q, axes, axes as f32 + 1.0))]
            } else {
                [v; 3]
            }
        }
        Field::Cells { at: p, scale, feature, randomness, w } => {
            let k = *scale as f32;
            let p = at(p);
            cells([p[0] * k, p[1] * k, p[2] * k, *w as f32 * k], *w != 0.0, *feature, *randomness as f32)
        }
        Field::Wave { at: p, scale, shape, profile, distortion, detail, detail_scale, detail_roughness, phase } => {
            let [x, y, z] = at(p).map(|c| (c * *scale as f32 + 0.000001) * 0.999999);
            let mut n = phase.0 as f32
                + match shape {
                    WaveShape::BandsX => x * 20.0,
                    WaveShape::BandsY => y * 20.0,
                    WaveShape::BandsZ => z * 20.0,
                    WaveShape::BandsDiagonal => (x + y + z) * 10.0,
                    WaveShape::RingsX => norm([0.0, y, z]) * 20.0,
                    WaveShape::RingsY => norm([x, 0.0, z]) * 20.0,
                    WaveShape::RingsZ => norm([x, y, 0.0]) * 20.0,
                    WaveShape::RingsSpherical => norm([x, y, z]) * 20.0,
                };
            if *distortion != 0.0 {
                let k = *detail_scale as f32;
                let f = fbm([x * k, y * k, z * k, 0.0], 3, *detail as f32, *detail_roughness as f32, 2.0);
                n += *distortion as f32 * (f * 2.0 - 1.0);
            }
            let t = n / TAU;
            [match profile {
                WaveProfile::Sine => 0.5 + 0.5 * (n - FRAC_PI_2).sin(),
                WaveProfile::Saw => t - t.floor(),
                WaveProfile::Triangle => (t - (t + 0.5).floor()).abs() * 2.0,
            }; 3]
        }
        Field::Checker { at: p, scale, a, b } => {
            let [x, y, z] = at(p).map(|c| (((c * *scale as f32 + 0.000001) * 0.999999).floor() as i32).rem_euclid(2));
            eval(if (x == y) == (z == 1) { a } else { b }, s)
        }
        Field::Brick { at: p, scale, a, b, mortar, mortar_size, width, height, offset } => {
            let p = at(p).map(|c| c * *scale as f32);
            let (width, height) = (*width as f32, *height as f32);
            let row = (p[1] / height).floor();
            let x = p[0] + if row as i32 % 2 == 0 { width * *offset as f32 } else { 0.0 };
            let col = (x / width).floor();
            let (dx, dy) = (x - width * col, p[1] - height * row);
            if dx.min(dy).min(width - dx).min(height - dy) < *mortar_size as f32 {
                return eval(mortar, s);
            }
            let brick = ((row as i32) << 16).wrapping_add(col as i32 & 0xFFFF) as u32;
            lerp(eval(a, s), eval(b, s), brick_noise(brick).clamp(0.0, 1.0))
        }
        Field::Gradient { at: p, shape } => {
            let p @ [x, y, _] = at(p);
            let ball = (0.999999 - norm(p)).max(0.0);
            let v = match shape {
                GradientShape::Linear => x,
                GradientShape::Quadratic => x.max(0.0).powi(2),
                GradientShape::Easing => smooth(x.clamp(0.0, 1.0)),
                GradientShape::Diagonal => (x + y) * 0.5,
                GradientShape::Radial => y.atan2(x) / TAU + 0.5,
                GradientShape::Spherical => ball,
                GradientShape::QuadraticSphere => ball * ball,
            };
            [v.clamp(0.0, 1.0); 3]
        }
        Field::Ramp { of, stops, ease } => {
            let v = f64::from(one(of));
            match stops.iter().rposition(|t| t.at <= v) {
                None => stops.first().map_or([0.0; 3], |t| rgb(&t.color)),
                Some(i) if i + 1 == stops.len() || *ease == RampEase::Step => rgb(&stops[i].color),
                Some(i) => {
                    let t = ((v - stops[i].at) / (stops[i + 1].at - stops[i].at)) as f32;
                    let t = if *ease == RampEase::Smooth { smooth(t) } else { t };
                    lerp(rgb(&stops[i].color), rgb(&stops[i + 1].color), t)
                }
            }
        }
        Field::Blend { mode, amount, a, b } => {
            let t = one(amount).clamp(0.0, 1.0);
            let (a, b) = (eval(a, s), eval(b, s));
            std::array::from_fn(|i| blend(*mode, t, a[i], b[i]))
        }
        Field::Math { op, a, b } => {
            let (a, b) = (eval(a, s), eval(b, s));
            match op {
                MathOp::Magnitude => [norm(a); 3],
                MathOp::Luminance => [(0..3).map(|k| a[k] * aes_ir::AP1_LUMA[k] as f32).sum(); 3],
                MathOp::Normalize if norm(a) == 0.0 => a,
                MathOp::Normalize => a.map(|c| c / norm(a)),
                _ => std::array::from_fn(|i| math(*op, a[i], b[i])),
            }
        }
        Field::Moved { at: p, by, turn, scale } => {
            let p = at(p);
            let t = Transform::from_euler(*by, turn.map(|a| a.0));
            t.apply(std::array::from_fn(|i| f64::from(p[i]) * scale[i])).map(|c| c as f32)
        }
        Field::Rim { .. } => [0.0; 3],
        Field::Part { of, channel } => {
            let v = eval(of, s);
            match channel {
                Channel::R => [v[0]; 3],
                Channel::G => [v[1]; 3],
                Channel::B => [v[2]; 3],
                Channel::A => [1.0; 3],
            }
        }
        Field::Join { x, y, z } => [one(x), one(y), one(z)],
        Field::Hue { of, hue, saturation, value } => {
            let [h, s, v] = to_hsv(eval(of, s));
            let h = (h + *hue as f32 + 0.5) % 1.0;
            from_hsv([h, (s * *saturation as f32).clamp(0.0, 1.0), v * *value as f32]).map(|c| c.max(0.0))
        }
    }
}

fn rgb(c: &aes_ir::Rgb) -> V {
    c.0.map(|c| c as f32)
}

fn norm([x, y, z]: V) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

fn lerp(a: V, b: V, t: f32) -> V {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn blend(mode: BlendMode, t: f32, a: f32, b: f32) -> f32 {
    let to = |b: f32| a + (b - a) * t;
    match mode {
        BlendMode::Mix => to(b),
        BlendMode::Add => to(a + b),
        BlendMode::Subtract => to(a - b),
        BlendMode::Multiply => to(a * b),
        BlendMode::Screen => 1.0 - (1.0 - t * b) * (1.0 - a),
        BlendMode::Overlay if a < 0.5 => a * (1.0 - t + 2.0 * t * b),
        BlendMode::Overlay => 1.0 - (1.0 - t + 2.0 * t * (1.0 - b)) * (1.0 - a),
        BlendMode::SoftLight => to((1.0 - a) * b * a + a * (1.0 - (1.0 - b) * (1.0 - a))),
        BlendMode::LinearLight => a + t * (2.0 * b - 1.0),
        BlendMode::Darken => to(a.min(b)),
        BlendMode::Lighten => to(a.max(b)),
        BlendMode::Difference => to((a - b).abs()),
        BlendMode::Divide if b == 0.0 => a,
        BlendMode::Divide => to(a / b),
    }
}

fn math(op: MathOp, a: f32, b: f32) -> f32 {
    match op {
        MathOp::Add => a + b,
        MathOp::Subtract => a - b,
        MathOp::Multiply => a * b,
        MathOp::Divide | MathOp::Modulo | MathOp::Snap if b == 0.0 => 0.0,
        MathOp::Divide => a / b,
        MathOp::Modulo => a % b,
        MathOp::Snap => (a / b).floor() * b,
        MathOp::Power if a < 0.0 && b != b.trunc() => 0.0,
        MathOp::Power => a.powf(b),
        MathOp::Minimum => a.min(b),
        MathOp::Maximum => a.max(b),
        MathOp::Greater => f32::from(u8::from(a > b)),
        MathOp::Less => f32::from(u8::from(a < b)),
        MathOp::Sine => a.sin(),
        MathOp::Cosine => a.cos(),
        MathOp::Absolute => a.abs(),
        MathOp::Fraction => a - a.floor(),
        MathOp::Clamp => a.clamp(0.0, 1.0),
        MathOp::SquareRoot => a.max(0.0).sqrt(),
        MathOp::Magnitude | MathOp::Normalize | MathOp::Luminance => unreachable!("they take the whole vector"),
    }
}

fn to_hsv([r, g, b]: V) -> V {
    let v = r.max(g).max(b);
    let d = v - r.min(g).min(b);
    if v == 0.0 || d == 0.0 {
        return [0.0, 0.0, v];
    }
    let sixths = if r == v {
        (g - b) / d
    } else if g == v {
        2.0 + (b - r) / d
    } else {
        4.0 + (r - g) / d
    };
    [(sixths / 6.0).rem_euclid(1.0), d / v, v]
}

fn from_hsv([h, s, v]: V) -> V {
    let h = h * 6.0;
    let f = h - h.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match h.floor() as i32 {
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        5 => [v, p, q],
        _ => [v, t, p],
    }
}

/// Bob Jenkins' lookup3 of up to four words.
fn hash(k: &[u32]) -> u32 {
    let turn = u32::rotate_left;
    let word = |i: usize| k.get(i).copied().unwrap_or(0);
    let start = 0xdead_beef_u32.wrapping_add((k.len() as u32) << 2).wrapping_add(13);
    let [mut a, mut b, mut c] = [0, 1, 2].map(|i| start.wrapping_add(word(i)));
    if k.len() == 4 {
        for (i, n) in [4, 6, 8, 16, 19, 4].into_iter().enumerate() {
            let (x, y, z) = match i % 3 {
                0 => (&mut a, b, &mut c),
                1 => (&mut b, c, &mut a),
                _ => (&mut c, a, &mut b),
            };
            *x = x.wrapping_sub(*z) ^ turn(*z, n);
            *z = z.wrapping_add(y);
        }
        a = a.wrapping_add(word(3));
    }
    for (i, n) in [14, 11, 25, 16, 4, 14, 24].into_iter().enumerate() {
        let (x, y) = match i % 3 {
            0 => (&mut c, b),
            1 => (&mut a, c),
            _ => (&mut b, a),
        };
        *x = (*x ^ y).wrapping_sub(turn(y, n));
    }
    c
}

/// A number from 0 to 1 out of up to four.
pub(crate) fn unit(k: &[f32]) -> f32 {
    let mut bits = [0; 4];
    k.iter().zip(&mut bits).for_each(|(f, b)| *b = f.to_bits());
    hash(&bits[..k.len()]) as f32 / u32::MAX as f32
}

/// `p`'s first `axes` coordinates moved far off by `seed`.
fn shifted(p: [f32; 4], axes: usize, seed: f32) -> [f32; 4] {
    std::array::from_fn(|i| if i < axes { p[i] + (100.0 + unit(&[seed, i as f32]) * 100.0) } else { p[i] })
}

/// Perlin noise around 0 in the first `axes` coordinates, 3 or 4.
fn snoise(p: [f32; 4], axes: usize) -> f32 {
    let p = p.map(|c| c % 100_000.0 + if c.abs() >= 1_000_000.0 { 0.5 } else { 0.0 });
    let cell = p.map(f32::floor);
    let f: [f32; 4] = std::array::from_fn(|i| p[i] - cell[i]);
    let u = f.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let mut sum = 0.0;
    for corner in 0..1_u32 << axes {
        let bit = |i: usize| corner >> i & 1;
        let d: [f32; 4] = std::array::from_fn(|i| f[i] - bit(i) as f32);
        let k: [u32; 4] = std::array::from_fn(|i| (cell[i] as i32 as u32).wrapping_add(bit(i)));
        let w: f32 = (0..axes).map(|i| if bit(i) == 1 { u[i] } else { 1.0 - u[i] }).product();
        sum += w * grad(hash(&k[..axes]), d, axes);
    }
    sum * if axes == 4 { 0.8344 } else { 0.9820 }
}

fn grad(h: u32, [x, y, z, w]: [f32; 4], axes: usize) -> f32 {
    let signed = |v: f32, bit: u32| if h & bit == 0 { v } else { -v };
    if axes == 4 {
        let h = h & 31;
        let u = if h < 24 { x } else { y };
        let v = if h < 16 { y } else { z };
        return signed(u, 1) + signed(v, 2) + signed(if h < 8 { z } else { w }, 4);
    }
    let h = h & 15;
    let u = if h < 8 { x } else { y };
    let v = match h {
        0..4 => y,
        12 | 14 => x,
        _ => z,
    };
    signed(u, 1) + signed(v, 2)
}

/// Octaves of noise, normalized around 0.5.
fn fbm(p: [f32; 4], axes: usize, detail: f32, roughness: f32, lacunarity: f32) -> f32 {
    let detail = detail.clamp(0.0, 15.0);
    let roughness = roughness.max(0.0);
    let (mut scale, mut amp, mut max, mut sum) = (1.0, 1.0, 0.0, 0.0);
    for _ in 0..=detail as u32 {
        sum += snoise(p.map(|c| c * scale), axes) * amp;
        max += amp;
        amp *= roughness;
        scale *= lacunarity;
    }
    let whole = 0.5 * sum / max + 0.5;
    let rest = detail - detail.floor();
    if rest == 0.0 {
        return whole;
    }
    let more = sum + snoise(p.map(|c| c * scale), axes) * amp;
    whole + (0.5 * more / (max + amp) + 0.5 - whole) * rest
}

fn cells(p: [f32; 4], four: bool, feature: CellFeature, randomness: f32) -> V {
    let cell = p.map(f32::floor);
    let local: [f32; 4] = std::array::from_fn(|i| if i == 3 && !four { 0.0 } else { p[i] - cell[i] });
    // The way to the point scattered in each neighboring cell, and that cell.
    let near: Vec<([f32; 4], [f32; 4])> = (0..if four { 81 } else { 27 })
        .map(|n| {
            let o = [n % 3, n / 3 % 3, n / 9 % 3, if four { n / 27 } else { 1 }].map(|c| (c - 1) as f32);
            let c @ [x, y, z, w]: [f32; 4] = std::array::from_fn(|i| cell[i] + o[i]);
            let r = if four {
                [unit(&c), unit(&[w, x, y, z]), unit(&[z, w, x, y]), unit(&[y, z, w, x])]
            } else {
                let [r, g, b] = scatter(c);
                [r, g, b, 0.0]
            };
            (std::array::from_fn(|i| o[i] + r[i] * randomness - local[i]), c)
        })
        .collect();
    let dot = |a: [f32; 4], b: [f32; 4]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let (mut first, mut second, mut closest) = (f32::MAX, f32::MAX, near[0]);
    for &(v, c) in &near {
        let d = dot(v, v).sqrt();
        if d < first {
            (second, first, closest) = (first, d, (v, c));
        } else if d < second {
            second = d;
        }
    }
    match feature {
        CellFeature::F1 => [first; 3],
        CellFeature::F2 => [second; 3],
        CellFeature::Color if four => {
            let c @ [x, y, z, w] = closest.1;
            [unit(&c), unit(&[z, x, w, y]), unit(&[w, z, y, x])]
        }
        CellFeature::Color => scatter(closest.1),
        CellFeature::Edge => {
            let edges = near.iter().filter_map(|(v, _)| {
                let across: [f32; 4] = std::array::from_fn(|i| v[i] - closest.0[i]);
                let l = dot(across, across);
                (l > 0.0001).then(|| dot(std::array::from_fn(|i| (v[i] + closest.0[i]) / 2.0), across) / l.sqrt())
            });
            [edges.fold(f32::MAX, f32::min); 3]
        }
    }
}

fn scatter([x, y, z, _]: [f32; 4]) -> V {
    [unit(&[x, y, z]), unit(&[x, y, z, 1.0]), unit(&[x, y, z, 2.0])]
}

fn brick_noise(n: u32) -> f32 {
    let n = n.wrapping_add(1013) & 0x7fff_ffff;
    let n = (n >> 13) ^ n;
    let k = n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19_990_303);
    0.5 * ((n.wrapping_mul(k).wrapping_add(1_376_312_589) & 0x7fff_ffff) as f32 / 1_073_741_824.0)
}
