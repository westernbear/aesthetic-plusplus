//! 2D optical VFX, track mattes, extended blends, regional adjustment layers, procedural 2D
//! shaders, morphing shapes with border beams, cursor rigs, deterministic particles with SVG
//! target attractors, and multi-shot scene transitions.

use crate::draw::{color, show};
use crate::eval::{ease, fbm1d, sample_path};
use crate::fonts::Faces;
use crate::picture::{self, Picture};
use crate::scene::{
    AdjustmentSpec, Blend, Bloom, BorderBeam, CursorSpec, CursorStyle, Element, MatteMode, ParticleShape,
    ParticlesSpec, Prop, ShaderKind, ShaderSpec, ShapeSpec, Svg, Transition, TransitionKind, Vfx2d, load_path, rgba,
};
use crate::text::Setting;
use std::f64::consts::PI;
use vello_cpu::color::{AlphaColor, PremulRgba8, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Circle, Point, Rect, RoundedRect, Shape, Stroke};
use vello_cpu::{Pixmap, RenderContext, Resources};

// --- Deterministic hashing & 2D noise ---

fn hash_u64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn rand01(seed: u64, idx: u64) -> f64 {
    let h = hash_u64(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(idx));
    (h >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
}

fn noise2d(x: f64, y: f64, seed: u64) -> f64 {
    let (ix, iy) = (x.floor() as i64, y.floor() as i64);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let h = |a: i64, b: i64| {
        let k = (a as u64).wrapping_mul(0x517c_c1b7_2722_0a95) ^ (b as u64).wrapping_mul(0x94d0_49bb_1331_11eb);
        rand01(seed, k) * 2.0 - 1.0
    };
    let n00 = h(ix, iy);
    let n10 = h(ix + 1, iy);
    let n01 = h(ix, iy + 1);
    let n11 = h(ix + 1, iy + 1);
    let nx0 = n00 + (n10 - n00) * ux;
    let nx1 = n01 + (n11 - n01) * ux;
    nx0 + (nx1 - nx0) * uy
}

fn fbm2d(x: f64, y: f64, seed: u64, octaves: u32) -> f64 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves.clamp(1, 5) {
        sum += amp * noise2d(x * freq, y * freq, seed.wrapping_add(u64::from(o) * 7919));
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

fn mix_u8(a: u8, b: u8, t: f64) -> u8 {
    let t = t.clamp(0.0, 1.0);
    (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round().clamp(0.0, 255.0) as u8
}

fn mix_rgba(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    [mix_u8(a[0], b[0], t), mix_u8(a[1], b[1], t), mix_u8(a[2], b[2], t), mix_u8(a[3], b[3], t)]
}

fn palette_color(colors: &[String], t: f64) -> [u8; 4] {
    let parsed: Vec<[u8; 4]> = colors.iter().filter_map(|c| rgba(c)).collect();
    if parsed.is_empty() {
        return [255, 255, 255, 255];
    }
    if parsed.len() == 1 {
        return parsed[0];
    }
    let u = t.clamp(0.0, 1.0) * (parsed.len() - 1) as f64;
    let idx = (u.floor() as usize).min(parsed.len() - 2);
    mix_rgba(parsed[idx], parsed[idx + 1], u - idx as f64)
}

// --- Extended Blend Modes ---

/// Single-channel blend function in [0, 1] for extended blend modes.
pub(crate) fn blend_channel(mode: Blend, backdrop: f64, source: f64) -> f64 {
    match mode {
        Blend::Normal => source,
        Blend::Multiply => backdrop * source,
        Blend::Screen => 1.0 - (1.0 - backdrop) * (1.0 - source),
        Blend::Overlay => {
            if backdrop <= 0.5 {
                2.0 * backdrop * source
            } else {
                1.0 - 2.0 * (1.0 - backdrop) * (1.0 - source)
            }
        }
        Blend::Add => (backdrop + source).min(1.0),
        Blend::ColorDodge => {
            if backdrop <= 0.0 {
                0.0
            } else if source >= 1.0 {
                1.0
            } else {
                (backdrop / (1.0 - source)).min(1.0)
            }
        }
        Blend::Difference => (backdrop - source).abs(),
        Blend::Exclusion => backdrop + source - 2.0 * backdrop * source,
    }
}

/// Composites premultiplied `src` onto `dst` at `(ox, oy)` using `mode` and `opacity`.
pub(crate) fn composite_blend(dst: &mut Pixmap, src: &Pixmap, ox: i32, oy: i32, mode: Blend, opacity: f64) {
    let (dw, dh) = (i32::from(dst.width()), i32::from(dst.height()));
    let (sw, sh) = (i32::from(src.width()), i32::from(src.height()));
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    let y0 = 0.max(-oy);
    let y1 = sh.min(dh - oy);
    let x0 = 0.max(-ox);
    let x1 = sw.min(dw - ox);
    for sy in y0..y1 {
        let dy = (oy + sy) as usize;
        for sx in x0..x1 {
            let sp = src.sample(sx as u16, sy as u16);
            if sp.a == 0 {
                continue;
            }
            let dx = (ox + sx) as usize;
            let idx = dy * usize::from(dst.width()) + dx;
            let dp = dst.data()[idx];
            let sa = (f64::from(sp.a) / 255.0) * op;
            let da = f64::from(dp.a) / 255.0;
            let sr = if sp.a > 0 { f64::from(sp.r) / f64::from(sp.a) } else { 0.0 };
            let sg = if sp.a > 0 { f64::from(sp.g) / f64::from(sp.a) } else { 0.0 };
            let sb = if sp.a > 0 { f64::from(sp.b) / f64::from(sp.a) } else { 0.0 };
            let dr = if dp.a > 0 { f64::from(dp.r) / f64::from(dp.a) } else { 0.0 };
            let dg = if dp.a > 0 { f64::from(dp.g) / f64::from(dp.a) } else { 0.0 };
            let db = if dp.a > 0 { f64::from(dp.b) / f64::from(dp.a) } else { 0.0 };

            let (out_r, out_g, out_b, out_a) = if mode == Blend::Add {
                // True additive linear dodge: dst + src * op.
                let oa = (da + sa * (1.0 - da)).clamp(0.0, 1.0);
                (
                    (f64::from(dp.r) / 255.0 + sr * sa).min(1.0),
                    (f64::from(dp.g) / 255.0 + sg * sa).min(1.0),
                    (f64::from(dp.b) / 255.0 + sb * sa).min(1.0),
                    oa,
                )
            } else {
                let oa = sa + da * (1.0 - sa);
                let mix = |dc: f64, sc: f64| {
                    let b = blend_channel(mode, dc, sc);
                    (1.0 - da) * sc * sa + (1.0 - sa) * dc * da + sa * da * b
                };
                (mix(dr, sr), mix(dg, sg), mix(db, sb), oa)
            };
            let to_u8 = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
            let a = to_u8(out_a);
            dst.data_mut()[idx] =
                PremulRgba8 { r: to_u8(out_r).min(a), g: to_u8(out_g).min(a), b: to_u8(out_b).min(a), a };
        }
    }
}

// --- Track Matte ---

/// Modulates `target` in place by `matte` according to `mode`.
pub(crate) fn apply_matte(target: &mut Pixmap, matte: &Pixmap, mode: MatteMode) {
    let n = target.data().len().min(matte.data().len());
    for i in 0..n {
        let mp = matte.data()[i];
        let m = match mode {
            MatteMode::Alpha => f64::from(mp.a) / 255.0,
            MatteMode::AlphaInvert => 1.0 - f64::from(mp.a) / 255.0,
            MatteMode::Luma => (0.2126 * f64::from(mp.r) + 0.7152 * f64::from(mp.g) + 0.0722 * f64::from(mp.b)) / 255.0,
            MatteMode::LumaInvert => {
                1.0 - (0.2126 * f64::from(mp.r) + 0.7152 * f64::from(mp.g) + 0.0722 * f64::from(mp.b)) / 255.0
            }
        }
        .clamp(0.0, 1.0);
        let p = &mut target.data_mut()[i];
        p.r = (f64::from(p.r) * m).round().clamp(0.0, 255.0) as u8;
        p.g = (f64::from(p.g) * m).round().clamp(0.0, 255.0) as u8;
        p.b = (f64::from(p.b) * m).round().clamp(0.0, 255.0) as u8;
        p.a = (f64::from(p.a) * m).round().clamp(0.0, 255.0) as u8;
    }
}

// --- Extended Color & Adjustment Filters ---

#[derive(Clone, Copy)]
pub(crate) struct ColorAdjust {
    pub brightness: f64,
    pub saturate: f64,
    pub contrast: f64,
    pub grayscale: f64,
    pub invert: f64,
    pub hue_rotate: f64,
    pub tint: Option<[u8; 4]>,
    pub tint_amount: f64,
}

impl Default for ColorAdjust {
    fn default() -> Self {
        ColorAdjust {
            brightness: 1.0,
            saturate: 1.0,
            contrast: 1.0,
            grayscale: 0.0,
            invert: 0.0,
            hue_rotate: 0.0,
            tint: None,
            tint_amount: 0.0,
        }
    }
}

impl ColorAdjust {
    pub(crate) fn is_identity(&self) -> bool {
        self.brightness == 1.0
            && self.saturate == 1.0
            && self.contrast == 1.0
            && self.grayscale == 0.0
            && self.invert == 0.0
            && self.hue_rotate == 0.0
            && (self.tint.is_none() || self.tint_amount <= 0.0)
    }
}

pub(crate) fn apply_color_adjust(pix: &mut Pixmap, adj: ColorAdjust) {
    if adj.is_identity() {
        return;
    }
    let hue_rad = adj.hue_rotate.to_radians();
    let (cos_h, sin_h) = (hue_rad.cos(), hue_rad.sin());
    let sat = (adj.saturate.max(0.0)) * (1.0 - adj.grayscale.clamp(0.0, 1.0));
    let con = adj.contrast.max(0.0);
    let bri = adj.brightness.max(0.0);
    let inv = adj.invert.clamp(0.0, 1.0);
    let tint_amt = adj.tint_amount.clamp(0.0, 1.0);
    let tint_rgb = adj.tint.map(|c| [f64::from(c[0]) / 255.0, f64::from(c[1]) / 255.0, f64::from(c[2]) / 255.0]);

    for p in pix.data_mut() {
        if p.a == 0 {
            continue;
        }
        let a = f64::from(p.a) / 255.0;
        let mut r = (f64::from(p.r) / 255.0 / a) * bri;
        let mut g = (f64::from(p.g) / 255.0 / a) * bri;
        let mut b = (f64::from(p.b) / 255.0 / a) * bri;

        // Contrast about 0.5
        if con != 1.0 {
            r = (r - 0.5) * con + 0.5;
            g = (g - 0.5) * con + 0.5;
            b = (b - 0.5) * con + 0.5;
        }
        // Saturate + Grayscale
        if sat != 1.0 {
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            r = luma + (r - luma) * sat;
            g = luma + (g - luma) * sat;
            b = luma + (b - luma) * sat;
        }
        // Hue rotation (W3C matrix)
        if adj.hue_rotate != 0.0 {
            let nr = (0.213 + cos_h * 0.787 - sin_h * 0.213) * r
                + (0.715 - cos_h * 0.715 - sin_h * 0.715) * g
                + (0.072 - cos_h * 0.072 + sin_h * 0.928) * b;
            let ng = (0.213 - cos_h * 0.213 + sin_h * 0.143) * r
                + (0.715 + cos_h * 0.285 + sin_h * 0.140) * g
                + (0.072 - cos_h * 0.072 - sin_h * 0.283) * b;
            let nb = (0.213 - cos_h * 0.213 - sin_h * 0.787) * r
                + (0.715 - cos_h * 0.715 + sin_h * 0.715) * g
                + (0.072 + cos_h * 0.928 + sin_h * 0.072) * b;
            r = nr;
            g = ng;
            b = nb;
        }
        r = r.clamp(0.0, 1.0);
        g = g.clamp(0.0, 1.0);
        b = b.clamp(0.0, 1.0);
        // Tint
        if let Some([tr, tg, tb]) = tint_rgb
            && tint_amt > 0.0
        {
            r = r + (tr - r) * tint_amt;
            g = g + (tg - g) * tint_amt;
            b = b + (tb - b) * tint_amt;
        }
        // Invert
        if inv > 0.0 {
            r = r + ((1.0 - r) - r) * inv;
            g = g + ((1.0 - g) - g) * inv;
            b = b + ((1.0 - b) - b) * inv;
        }
        let premul = |v: f64| (v.clamp(0.0, 1.0) * a * 255.0).round().clamp(0.0, 255.0) as u8;
        p.r = premul(r);
        p.g = premul(g);
        p.b = premul(b);
    }
}

pub(crate) fn apply_adjustment_spec(pix: &mut Pixmap, spec: &AdjustmentSpec, f: f64) {
    let blur = spec.blur.as_ref().map_or(0.0, |t| t.at(f)).clamp(0.0, 128.0);
    if blur > 0.0 {
        let blurred = picture::blur_picture(&Picture::new(pix.clone()), blur);
        *pix = blurred.pixmap().clone();
    }
    let adj = ColorAdjust {
        brightness: spec.brightness.as_ref().map_or(1.0, |t| t.at(f)),
        saturate: spec.saturate.as_ref().map_or(1.0, |t| t.at(f)),
        contrast: spec.contrast.as_ref().map_or(1.0, |t| t.at(f)),
        grayscale: spec.grayscale.as_ref().map_or(0.0, |t| t.at(f)),
        invert: spec.invert.as_ref().map_or(0.0, |t| t.at(f)),
        hue_rotate: spec.hue_rotate.as_ref().map_or(0.0, |t| t.at(f)),
        tint: spec.tint.as_deref().and_then(rgba),
        tint_amount: spec.tint_amount.as_ref().map_or(0.0, |t| t.at(f)),
    };
    apply_color_adjust(pix, adj);
    if let Some(ca) = &spec.chromatic_aberration {
        let amount = ca.at(f);
        if amount.abs() > 0.01 {
            apply_chromatic(pix, amount, 0.0, false);
        }
    }
}

// --- 2D Optical VFX Passes ---

pub(crate) fn apply_bloom(pix: &mut Pixmap, bloom: &Bloom) {
    let intensity = bloom.intensity.max(0.0);
    let radius = bloom.radius.clamp(0.0, 128.0);
    if intensity <= 0.0 || radius <= 0.0 {
        return;
    }
    let thresh = bloom.threshold.clamp(0.0, 1.0);
    let tint = bloom
        .tint
        .as_deref()
        .and_then(rgba)
        .map_or([1.0, 1.0, 1.0], |c| [f64::from(c[0]) / 255.0, f64::from(c[1]) / 255.0, f64::from(c[2]) / 255.0]);
    let mut bright = Pixmap::new(pix.width(), pix.height());
    for (dst, src) in bright.data_mut().iter_mut().zip(pix.data()) {
        let luma = (0.2126 * f64::from(src.r) + 0.7152 * f64::from(src.g) + 0.0722 * f64::from(src.b)) / 255.0;
        if luma > thresh {
            let k = ((luma - thresh) / (1.0 - thresh).max(1e-4)).clamp(0.0, 1.0);
            *dst = PremulRgba8 {
                r: (f64::from(src.r) * k * tint[0]).round().clamp(0.0, 255.0) as u8,
                g: (f64::from(src.g) * k * tint[1]).round().clamp(0.0, 255.0) as u8,
                b: (f64::from(src.b) * k * tint[2]).round().clamp(0.0, 255.0) as u8,
                a: (f64::from(src.a) * k).round().clamp(0.0, 255.0) as u8,
            };
        }
    }
    let glow = picture::blur_picture(&Picture::new(bright), radius / 2.0);
    for (dst, g) in pix.data_mut().iter_mut().zip(glow.pixmap().data()) {
        let add = |d: u8, s: u8| (f64::from(d) + f64::from(s) * intensity).round().clamp(0.0, 255.0) as u8;
        dst.r = add(dst.r, g.r);
        dst.g = add(dst.g, g.g);
        dst.b = add(dst.b, g.b);
        dst.a = dst.a.max(add(dst.a, g.a));
    }
}

pub(crate) fn apply_chromatic(pix: &mut Pixmap, amount: f64, angle_deg: f64, radial: bool) {
    apply_chromatic_roi(pix, amount, angle_deg, radial, [0.0, 0.0, f64::from(pix.width()), f64::from(pix.height())]);
}

pub(crate) fn apply_chromatic_roi(pix: &mut Pixmap, amount: f64, angle_deg: f64, radial: bool, roi: [f64; 4]) {
    if amount.abs() < 0.05 {
        return;
    }
    let src = pix.clone();
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    let cx = 0.5 * (roi[0] + roi[2]);
    let cy = 0.5 * (roi[1] + roi[3]);
    let diag = ((roi[2] - roi[0]).abs() * 0.5).hypot((roi[3] - roi[1]).abs() * 0.5).max(1.0);
    let (cos_a, sin_a) = (angle_deg.to_radians().cos(), angle_deg.to_radians().sin());
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = if radial {
                let rx = (x as f64 + 0.5 - cx) / diag;
                let ry = (y as f64 + 0.5 - cy) / diag;
                (rx * amount, ry * amount)
            } else {
                (cos_a * amount, sin_a * amount)
            };
            let pr = picture::sample(&src, Point::new(x as f64 + 0.5 + dx, y as f64 + 0.5 + dy));
            let pg = src.sample(x as u16, y as u16);
            let pb = picture::sample(&src, Point::new(x as f64 + 0.5 - dx, y as f64 + 0.5 - dy));
            let a = pr.a.max(pg.a).max(pb.a);
            pix.data_mut()[y * w + x] = PremulRgba8 { r: pr.r.min(a), g: pg.g.min(a), b: pb.b.min(a), a };
        }
    }
}

pub(crate) fn apply_sheen(
    pix: &mut Pixmap,
    angle_deg: f64,
    width: f64,
    progress: f64,
    intensity: f64,
    color_hex: &str,
    roi: [f64; 4],
) {
    let [sr, sg, sb, sa] = rgba(color_hex).unwrap_or([255, 255, 255, 255]);
    let w = usize::from(pix.width());
    let h = usize::from(pix.height());
    if w == 0 || h == 0 || intensity <= 0.0 || width <= 0.0 {
        return;
    }
    let bw = (roi[2] - roi[0]).max(1.0);
    let bh = (roi[3] - roi[1]).max(1.0);
    let (cos_a, sin_a) = (angle_deg.to_radians().cos(), angle_deg.to_radians().sin());
    let sweep = -0.5 + progress * 2.0;
    let half_w = (width * 0.5).max(1e-4);
    let strength = intensity.clamp(0.0, 2.0) * (f64::from(sa) / 255.0);
    for y in 0..h {
        let ny = (y as f64 + 0.5 - roi[1]) / bh - 0.5;
        for x in 0..w {
            let p = &mut pix.data_mut()[y * w + x];
            if p.a == 0 {
                continue;
            }
            let nx = (x as f64 + 0.5 - roi[0]) / bw - 0.5;
            let proj = nx * cos_a + ny * sin_a + 0.5;
            let dist = ((proj - sweep) / half_w).abs();
            if dist < 1.0 {
                let falloff = (0.5 * (1.0 + (dist * PI).cos())).powf(1.5) * strength * (f64::from(p.a) / 255.0);
                let max_c = f64::from(p.a);
                p.r = (f64::from(p.r) + f64::from(sr) * falloff).round().clamp(0.0, max_c) as u8;
                p.g = (f64::from(p.g) + f64::from(sg) * falloff).round().clamp(0.0, max_c) as u8;
                p.b = (f64::from(p.b) + f64::from(sb) * falloff).round().clamp(0.0, max_c) as u8;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_refract(
    pix: &mut Pixmap,
    center: [f64; 2],
    radius: f64,
    strength: f64,
    ior: f64,
    chromatic: f64,
    round: f64,
    roi: [f64; 4],
) {
    let src = pix.clone();
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    if w == 0 || h == 0 || radius <= 0.0 {
        return;
    }
    let bw = (roi[2] - roi[0]).max(1.0);
    let bh = (roi[3] - roi[1]).max(1.0);
    let (cx, cy) = (roi[0] + center[0] * bw, roi[1] + center[1] * bh);
    let r_px = radius * bw.min(bh);
    let ior_k = (ior - 1.0).max(0.05) * strength;
    let corner_r = round.max(0.0);
    for y in 0..h {
        for x in 0..w {
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            let (dist, nx, ny) = if corner_r > 0.0 {
                let hx = (r_px - corner_r).max(0.0);
                let hy = (r_px * 0.6 - corner_r).max(0.0);
                let qx = dx.abs() - hx;
                let qy = dy.abs() - hy;
                let outside = qx.max(0.0).hypot(qy.max(0.0));
                let sdf = outside + qx.max(qy).min(0.0) - corner_r;
                if sdf > 0.0 {
                    continue;
                }
                let t = (1.0 + sdf / r_px.max(1.0)).clamp(0.0, 1.0);
                let len = dx.hypot(dy).max(1e-4);
                (t, dx / len, dy / len)
            } else {
                let d = dx.hypot(dy) / r_px.max(1.0);
                if d >= 1.0 {
                    continue;
                }
                let len = dx.hypot(dy).max(1e-4);
                (d, dx / len, dy / len)
            };
            // Convex glass lens normal displacement + subtle Fresnel rim highlight.
            let lens = (1.0 - dist * dist).max(0.0).sqrt();
            let disp = -dist * (1.0 - lens) * r_px * ior_k;
            let bx = x as f64 + 0.5 + nx * disp;
            let by = y as f64 + 0.5 + ny * disp;
            let chrom = chromatic * r_px * dist;
            let pr = picture::sample(&src, Point::new(bx + nx * chrom, by + ny * chrom));
            let pg = picture::sample(&src, Point::new(bx, by));
            let pb = picture::sample(&src, Point::new(bx - nx * chrom, by - ny * chrom));
            let rim = dist.powf(3.0) * 0.28;
            let a = pr.a.max(pg.a).max(pb.a);
            let add_rim = |c: u8| (f64::from(c) + rim * f64::from(a)).round().clamp(0.0, f64::from(a)) as u8;
            pix.data_mut()[y * w + x] = PremulRgba8 { r: add_rim(pr.r), g: add_rim(pg.g), b: add_rim(pb.b), a };
        }
    }
}

pub(crate) fn apply_barrel(pix: &mut Pixmap, strength: f64, zoom: f64, roi: [f64; 4]) {
    if strength.abs() < 1e-4 && (zoom - 1.0).abs() < 1e-4 {
        return;
    }
    let src = pix.clone();
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    let cx = 0.5 * (roi[0] + roi[2]);
    let cy = 0.5 * (roi[1] + roi[3]);
    let scale = ((roi[2] - roi[0]).abs() * 0.5).hypot((roi[3] - roi[1]).abs() * 0.5).max(1.0);
    let inv_zoom = 1.0 / zoom.max(0.05);
    for y in 0..h {
        for x in 0..w {
            let nx = (x as f64 + 0.5 - cx) / scale;
            let ny = (y as f64 + 0.5 - cy) / scale;
            let r2 = nx * nx + ny * ny;
            let k = (1.0 + strength * r2) * inv_zoom;
            let sx = cx + nx * k * scale;
            let sy = cy + ny * k * scale;
            pix.data_mut()[y * w + x] = picture::sample(&src, Point::new(sx, sy));
        }
    }
}

pub(crate) fn apply_halftone(
    pix: &mut Pixmap,
    cell_size: f64,
    angle_deg: f64,
    dot_scale: f64,
    dot_color: Option<&str>,
    bg_color: Option<&str>,
) {
    let cell = cell_size.clamp(2.0, 256.0);
    let src = pix.clone();
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    let (cos_a, sin_a) = (angle_deg.to_radians().cos(), angle_deg.to_radians().sin());
    let custom_dot = dot_color.and_then(rgba);
    let custom_bg = bg_color.and_then(rgba);
    for y in 0..h {
        for x in 0..w {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let rx = px * cos_a + py * sin_a;
            let ry = -px * sin_a + py * cos_a;
            let gx = (rx / cell).floor() * cell + cell * 0.5;
            let gy = (ry / cell).floor() * cell + cell * 0.5;
            let cx = gx * cos_a - gy * sin_a;
            let cy = gx * sin_a + gy * cos_a;
            let sample = picture::sample(&src, Point::new(cx, cy));
            if sample.a == 0 {
                pix.data_mut()[y * w + x] = PremulRgba8 { r: 0, g: 0, b: 0, a: 0 };
                continue;
            }
            let sa = f64::from(sample.a) / 255.0;
            let luma = (0.2126 * f64::from(sample.r) + 0.7152 * f64::from(sample.g) + 0.0722 * f64::from(sample.b))
                / f64::from(sample.a).max(1.0);
            let r_dot = (luma.sqrt() * 0.5 * cell * dot_scale.clamp(0.1, 1.5)).max(0.0);
            let dist = (rx - gx).hypot(ry - gy);
            let cov = (r_dot + 0.5 - dist).clamp(0.0, 1.0);
            let fg = custom_dot.unwrap_or_else(|| {
                [
                    (f64::from(sample.r) / sa).round().clamp(0.0, 255.0) as u8,
                    (f64::from(sample.g) / sa).round().clamp(0.0, 255.0) as u8,
                    (f64::from(sample.b) / sa).round().clamp(0.0, 255.0) as u8,
                    255,
                ]
            });
            let bg = custom_bg.unwrap_or([0, 0, 0, 0]);
            let fg_a = (f64::from(fg[3]) / 255.0) * cov;
            let bg_a = f64::from(bg[3]) / 255.0;
            let out_a = (fg_a + bg_a * (1.0 - fg_a)) * sa;
            let oa = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let premul = |fc: u8, bc: u8| {
                ((f64::from(fc) * fg_a + f64::from(bc) * bg_a * (1.0 - fg_a)) * sa).round().clamp(0.0, f64::from(oa))
                    as u8
            };
            pix.data_mut()[y * w + x] =
                PremulRgba8 { r: premul(fg[0], bg[0]), g: premul(fg[1], bg[1]), b: premul(fg[2], bg[2]), a: oa };
        }
    }
}

pub(crate) fn apply_mosaic(pix: &mut Pixmap, tile_size: f64) {
    let tile = tile_size.round().clamp(1.0, 512.0) as usize;
    if tile <= 1 {
        return;
    }
    let src = pix.clone();
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    for by in (0..h).step_by(tile) {
        let y1 = (by + tile).min(h);
        for bx in (0..w).step_by(tile) {
            let x1 = (bx + tile).min(w);
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in by..y1 {
                for x in bx..x1 {
                    let p = src.sample(x as u16, y as u16);
                    r += u64::from(p.r);
                    g += u64::from(p.g);
                    b += u64::from(p.b);
                    a += u64::from(p.a);
                    n += 1;
                }
            }
            let avg = PremulRgba8 {
                r: (r / n.max(1)) as u8,
                g: (g / n.max(1)) as u8,
                b: (b / n.max(1)) as u8,
                a: (a / n.max(1)) as u8,
            };
            for y in by..y1 {
                for x in bx..x1 {
                    pix.data_mut()[y * w + x] = avg;
                }
            }
        }
    }
}

pub(crate) fn apply_vfx_list(pix: &mut Pixmap, vfx: &[Vfx2d], f: f64, roi: [f64; 4]) {
    for pass in vfx {
        match pass {
            Vfx2d::Bloom { threshold, radius, intensity, tint } => {
                apply_bloom(
                    pix,
                    &Bloom { threshold: *threshold, radius: *radius, intensity: *intensity, tint: tint.clone() },
                );
            }
            Vfx2d::Sheen { angle, width, progress, intensity, color } => {
                apply_sheen(pix, *angle, *width, progress.at(f), *intensity, color, roi);
            }
            Vfx2d::Chromatic { amount, angle, radial } => {
                apply_chromatic_roi(pix, amount.at(f), *angle, *radial, roi);
            }
            Vfx2d::Refract { center, radius, strength, ior, chromatic, round } => {
                apply_refract(pix, *center, *radius, *strength, *ior, *chromatic, *round, roi);
            }
            Vfx2d::Barrel { strength, zoom } => apply_barrel(pix, *strength, *zoom, roi),
            Vfx2d::Halftone { cell_size, angle, dot_scale, color, bg } => {
                apply_halftone(pix, *cell_size, *angle, *dot_scale, color.as_deref(), bg.as_deref());
            }
            Vfx2d::Mosaic { tile_size } => apply_mosaic(pix, tile_size.at(f)),
            Vfx2d::Echo { .. } => {} // Handled at element-draw level across frames.
        }
    }
}

// --- Procedural 2D Shaders (`Kind::Shader`) ---

pub(crate) fn render_shader(spec: &ShaderSpec, width: u16, height: u16, f: f64, fps: f64) -> Picture {
    let mut pix = Pixmap::new(width, height);
    let (w, h) = (f64::from(width).max(1.0), f64::from(height).max(1.0));
    let t = spec.time.as_ref().map_or_else(|| (f / fps.max(1.0)) * spec.speed, |tr| tr.at(f));
    let scale = spec.scale.max(0.05);
    let seed = spec.seed;
    let colors = &spec.colors;

    for y in 0..usize::from(height) {
        let ny = (y as f64 + 0.5) / h;
        for x in 0..usize::from(width) {
            let nx = (x as f64 + 0.5) / w;
            let rgba_px = match spec.shader_kind {
                ShaderKind::Aurora => {
                    let u = nx * 3.0 * scale;
                    let v = ny * 2.0 * scale;
                    let wave = (u * 1.7 + t * 0.9 + fbm2d(u, v + t * 0.35, seed, 3) * 2.4).sin();
                    let ribbon = (1.0 - ((ny - 0.5 - wave * 0.22).abs() * 3.2)).clamp(0.0, 1.0);
                    let n = 0.5 + 0.5 * fbm2d(u * 1.4 - t * 0.2, v * 1.4 + t * 0.15, seed + 7, 3);
                    palette_color(colors, (ribbon * 0.75 + n * 0.25).clamp(0.0, 1.0))
                }
                ShaderKind::Swirl => {
                    let p0x = (nx - 0.5) * 3.2 * scale;
                    let p0y = (ny - 0.5) * 3.2 * scale;
                    let qx = fbm2d(p0x + t * 0.3, p0y - t * 0.2, seed, 3);
                    let qy = fbm2d(p0x - t * 0.25 + 5.2, p0y + t * 0.3 + 1.3, seed + 19, 3);
                    let rx = fbm2d(p0x + 2.2 * qx + t * 0.2, p0y + 2.2 * qy, seed + 37, 3);
                    let ry = fbm2d(p0x + 2.2 * qx, p0y + 2.2 * qy - t * 0.2, seed + 53, 3);
                    let v = 0.5 + 0.5 * fbm2d(p0x + 2.0 * rx, p0y + 2.0 * ry, seed + 97, 3);
                    palette_color(colors, v)
                }
                ShaderKind::Noise => {
                    let v = 0.5 + 0.5 * fbm2d(nx * 6.0 * scale + t * 0.4, ny * 6.0 * scale + t * 0.2, seed, 4);
                    palette_color(colors, v)
                }
                ShaderKind::DotGrid => {
                    let spacing = (24.0 / scale).clamp(4.0, 256.0);
                    let dot_r = (spec.params[0].max(0.15) * 2.2).clamp(0.7, spacing * 0.45);
                    let gx = ((x as f64 + 0.5) % spacing) - spacing * 0.5;
                    let gy = ((y as f64 + 0.5) % spacing) - spacing * 0.5;
                    let d = gx.hypot(gy);
                    let cov = (dot_r + 0.6 - d).clamp(0.0, 1.0);
                    let fg = colors.get(1).and_then(|c| rgba(c)).unwrap_or([255, 255, 255, 180]);
                    let bg = colors.first().and_then(|c| rgba(c)).unwrap_or([0, 0, 0, 0]);
                    mix_rgba(bg, fg, cov)
                }
                ShaderKind::CrosshairGrid => {
                    let spacing = (48.0 / scale).clamp(8.0, 256.0);
                    let arm = (spacing * 0.14).clamp(2.0, 12.0);
                    let gx = ((x as f64 + 0.5) % spacing) - spacing * 0.5;
                    let gy = ((y as f64 + 0.5) % spacing) - spacing * 0.5;
                    let line = (gx.abs() < 0.6 || gy.abs() < 0.6) as u8;
                    let cross = ((gx.abs() < 0.85 && gy.abs() < arm) || (gy.abs() < 0.85 && gx.abs() < arm)) as u8;
                    let bg = colors.first().and_then(|c| rgba(c)).unwrap_or([0, 0, 0, 0]);
                    let grid_c = colors.get(1).and_then(|c| rgba(c)).unwrap_or([255, 255, 255, 45]);
                    let cross_c = colors.get(2).and_then(|c| rgba(c)).unwrap_or([255, 255, 255, 160]);
                    if cross > 0 {
                        cross_c
                    } else if line > 0 {
                        grid_c
                    } else {
                        bg
                    }
                }
                ShaderKind::Checkerboard => {
                    let cell = (32.0 / scale).clamp(2.0, 512.0);
                    let ix = (x as f64 / cell).floor() as i64;
                    let iy = (y as f64 / cell).floor() as i64;
                    let odd = (ix + iy).rem_euclid(2) == 1;
                    let c0 = colors.first().and_then(|c| rgba(c)).unwrap_or([20, 22, 30, 255]);
                    let c1 = colors.get(1).and_then(|c| rgba(c)).unwrap_or([240, 242, 248, 255]);
                    if odd { c1 } else { c0 }
                }
                ShaderKind::RadialGlow => {
                    let dx = nx - 0.5;
                    let dy = ny - 0.5;
                    let ang = dy.atan2(dx) + t * 1.2;
                    let r = dx.hypot(dy) * 2.0 * scale;
                    let rays = 0.85 + 0.15 * (ang * 3.0).sin();
                    let glow = ((1.0 - r).clamp(0.0, 1.0)).powf(2.0) * rays;
                    let mut c = palette_color(colors, glow);
                    c[3] = (f64::from(c[3]) * glow.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
                    c
                }
                ShaderKind::LiquidWave => {
                    let level = (1.0 - spec.params[0].clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    let amp = (spec.params[1].abs()).clamp(0.01, 0.25);
                    let wave_y = level
                        + amp
                            * ((nx * 2.0 * PI * scale + t * 3.0).sin() * 0.65
                                + (nx * 4.0 * PI * scale - t * 2.1).cos() * 0.35);
                    let cov = ((ny - wave_y) * h * 0.7 + 0.5).clamp(0.0, 1.0);
                    let fg = palette_color(colors, ((ny - wave_y) * 2.0).clamp(0.0, 1.0));
                    [fg[0], fg[1], fg[2], (f64::from(fg[3]) * cov).round().clamp(0.0, 255.0) as u8]
                }
            };
            let a = f64::from(rgba_px[3]) / 255.0;
            pix.data_mut()[y * usize::from(width) + x] = PremulRgba8 {
                r: (f64::from(rgba_px[0]) * a).round().clamp(0.0, 255.0) as u8,
                g: (f64::from(rgba_px[1]) * a).round().clamp(0.0, 255.0) as u8,
                b: (f64::from(rgba_px[2]) * a).round().clamp(0.0, 255.0) as u8,
                a: rgba_px[3],
            };
        }
    }
    Picture::new(pix)
}

// --- Morphing Shape & Border Beam (`Kind::Shape`) ---

pub(crate) fn draw_shape(ctx: &mut RenderContext, e: &Element, spec: &ShapeSpec, f: f64) {
    let w = spec.width.as_ref().map_or(e.canonical.width, |t| t.at(f)).max(0.0);
    let h = spec.height.as_ref().map_or(e.canonical.height, |t| t.at(f)).max(0.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let rx = -e.canonical.anchor[0] * w;
    let ry = -e.canonical.anchor[1] * h;
    let rect = Rect::new(rx, ry, rx + w, ry + h);
    let r = spec.corner_radius.as_ref().map_or(e.corner_radius, |t| t.at(f)).clamp(0.0, w.min(h) / 2.0);
    let path = RoundedRect::from_rect(rect, r).to_path(0.05);

    if let Some(grad) = &spec.fill_gradient {
        ctx.set_paint(grad.paint(rect));
        ctx.fill_path(&path);
    } else if let Some(fill) = spec.fill.as_deref().and_then(rgba) {
        ctx.set_paint(color(fill));
        ctx.fill_path(&path);
    }

    if spec.stroke_width > 0.0 {
        ctx.set_stroke(Stroke::new(spec.stroke_width));
        if let Some(grad) = &spec.stroke_gradient {
            ctx.set_paint(grad.paint(rect));
            ctx.stroke_path(&path);
        } else if let Some(st) = spec.stroke.as_deref().and_then(rgba) {
            ctx.set_paint(color(st));
            ctx.stroke_path(&path);
        }
    }

    if let Some(beam) = &spec.border_beam {
        draw_border_beam(ctx, &path, beam, f);
    }
}

fn draw_border_beam(ctx: &mut RenderContext, path: &BezPath, beam: &BorderBeam, f: f64) {
    let head = beam.progress.as_ref().map_or_else(|| (f * beam.speed).rem_euclid(1.0), |t| t.at(f).rem_euclid(1.0));
    let len = beam.length.clamp(0.02, 0.95);
    let steps = 28usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let u = (head - len + len * (i as f64 / steps as f64)).rem_euclid(1.0);
        if let Some((pt, _)) = sample_path(path, u) {
            pts.push((pt, i as f64 / steps as f64));
        }
    }
    for seg in pts.windows(2) {
        let ((p0, t0), (p1, t1)) = (seg[0], seg[1]);
        if (p1 - p0).hypot() > 200.0 {
            continue;
        }
        let tm = 0.5 * (t0 + t1);
        let mut c = palette_color(&beam.colors, tm);
        let fade = (tm * PI).sin().powf(0.7);
        let mut line = BezPath::new();
        line.move_to(p0);
        line.line_to(p1);
        if beam.glow > 0.0 {
            let ga = (f64::from(c[3]) * fade * 0.25).round().clamp(0.0, 255.0) as u8;
            ctx.set_paint(color([c[0], c[1], c[2], ga]));
            ctx.set_stroke(Stroke::new(beam.width + beam.glow).with_caps(vello_cpu::kurbo::Cap::Round));
            ctx.stroke_path(&line);
        }
        c[3] = (f64::from(c[3]) * fade).round().clamp(0.0, 255.0) as u8;
        ctx.set_paint(color(c));
        ctx.set_stroke(Stroke::new(beam.width).with_caps(vello_cpu::kurbo::Cap::Round));
        ctx.stroke_path(&line);
    }
}

// --- Cursor Rig (`Kind::Cursor`) ---

pub(crate) fn draw_cursor(ctx: &mut RenderContext, e: &Element, spec: &CursorSpec, faces: Option<&Faces>, f: f64) {
    let vx = e.prop(Prop::X, f) - e.prop(Prop::X, (f - 1.0).max(0.0));
    let vy = e.prop(Prop::Y, f) - e.prop(Prop::Y, (f - 1.0).max(0.0));
    let tilt = (vx * spec.velocity_tilt).clamp(-35.0, 35.0);
    // Click squash pulse
    let mut click_scale: f64 = 1.0;
    let ripple_c = rgba(&spec.ripple_color).unwrap_or([91, 108, 255, 160]);
    for &cf in &spec.click_frames {
        let dt = f - cf;
        if (0.0..=18.0).contains(&dt) {
            let p = dt / 18.0;
            if dt <= 6.0 {
                click_scale = click_scale.min(1.0 - 0.18 * (dt / 6.0 * PI).sin());
            }
            let rr = spec.size * (0.3 + p * 1.6);
            let ra = (f64::from(ripple_c[3]) * (1.0 - p).powi(2)).round().clamp(0.0, 255.0) as u8;
            if ra > 0 {
                let ring = Circle::new((0.0, 0.0), rr).to_path(0.1);
                ctx.set_paint(color([ripple_c[0], ripple_c[1], ripple_c[2], ra]));
                ctx.set_stroke(Stroke::new(2.5 * (1.0 - p * 0.6)));
                ctx.stroke_path(&ring);
            }
        }
    }

    let before = *ctx.transform();
    let s = (spec.size / 24.0) * click_scale;
    ctx.set_transform(before * Affine::rotate((tilt + vy * 0.05 * spec.velocity_tilt).to_radians()) * Affine::scale(s));

    let fill = rgba(&spec.color).unwrap_or([255, 255, 255, 255]);
    let stroke = rgba(&spec.stroke).unwrap_or([0, 0, 0, 255]);
    let path_d = match spec.style {
        CursorStyle::Arrow => "M 0 0 L 0 21 L 5.2 16.2 L 8.8 23.5 L 11.8 22 L 8.2 14.8 L 15 14.8 Z",
        CursorStyle::Pointer => "M 6 0 L 10 0 L 10 10 L 14 9 L 17 11 L 19 13 L 18 22 L 8 22 L 3 15 L 5 12 L 6 13 Z",
        CursorStyle::Hand => "M 5 3 L 8 3 L 8 11 L 10 2 L 13 2 L 13 11 L 15 3 L 18 3 L 18 14 L 16 22 L 6 22 L 3 14 Z",
        CursorStyle::TextBeam => "M 4 0 L 12 0 L 12 2 L 9 2 L 9 20 L 12 20 L 12 22 L 4 22 L 4 20 L 7 20 L 7 2 L 4 2 Z",
    };
    if let Ok(path) = BezPath::from_svg(path_d) {
        ctx.set_paint(color(fill));
        ctx.fill_path(&path);
        ctx.set_paint(color(stroke));
        ctx.set_stroke(Stroke::new(1.8).with_join(vello_cpu::kurbo::Join::Round));
        ctx.stroke_path(&path);
    }

    ctx.set_transform(before);
    // Multiplayer name tag pill beside the cursor tip
    if let Some(tag) = &spec.tag
        && !tag.is_empty()
    {
        let pill_x = spec.size * 0.65;
        let pill_y = spec.size * 0.72;
        let font_px = (spec.size * 0.45).clamp(10.0, 28.0);
        let pad_x = font_px * 0.65;
        let pill_h = font_px * 1.75;
        let text_w = tag.chars().count() as f64 * font_px * 0.62;
        let pill_w = text_w + pad_x * 2.0;
        let pill_rect = Rect::new(pill_x, pill_y, pill_x + pill_w, pill_y + pill_h);
        let pill_path = RoundedRect::from_rect(pill_rect, pill_h * 0.5).to_path(0.05);
        ctx.set_paint(color(rgba(&spec.tag_bg).unwrap_or([91, 108, 255, 255])));
        ctx.fill_path(&pill_path);
        if let Some(faces) = faces {
            let (baseline, line_h) = faces.primary.plain_line(font_px);
            let setting = Setting { faces, px: font_px, tracking: 0.0, baseline, line_h };
            let glyphs = setting.glyphs(tag, pill_y + (pill_h - line_h) * 0.5, |_| pill_x + pad_x);
            ctx.set_paint(color(rgba(&spec.tag_color).unwrap_or([255, 255, 255, 255])));
            ctx.fill_path(&glyphs);
        }
    }
}

// --- Deterministic 2D Particle System + SVG Target Attractor (`Kind::Particles`) ---

fn sample_svg_targets(svg: &Svg, count: usize, width: f64, height: f64) -> Vec<Point> {
    let [vx, vy, vw, vh] = svg.view_box;
    let map = Affine::scale_non_uniform(width / vw.max(1e-4), height / vh.max(1e-4)) * Affine::translate((-vx, -vy));
    let paths: Vec<BezPath> =
        svg.paths.iter().filter_map(|p| load_path(&p.d, svg.view_box).ok().map(|(bp, _)| bp)).collect();
    if paths.is_empty() {
        return vec![];
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p_idx = i % paths.len();
        let u = (i / paths.len()) as f64 / ((count / paths.len()).max(1)) as f64;
        if let Some((pt, _)) = sample_path(&paths[p_idx], u) {
            out.push(map * pt);
        }
    }
    out
}

pub(crate) fn render_particles(spec: &ParticlesSpec, width: u16, height: u16, f: f64, fps: f64) -> Picture {
    let (w, h) = (f64::from(width), f64::from(height));
    let mut ctx = RenderContext::new(width, height);
    let count = spec.count.min(4000) as usize;
    let targets = spec.attractor_svg.as_ref().map(|s| sample_svg_targets(s, count, w, h)).unwrap_or_default();
    let attract = spec.attract_progress.as_ref().map_or(0.0, |t| t.at(f)).clamp(0.0, 1.0);
    let [ex, ey, ew, eh] = spec.emitter_box;
    let dt = f / fps.max(1.0);

    for i in 0..count {
        let idx = i as u64;
        let life_min = spec.lifetime[0].max(1.0);
        let life_max = spec.lifetime[1].max(life_min);
        let life = life_min + (life_max - life_min) * rand01(spec.seed, idx * 11 + 1);
        let birth = rand01(spec.seed, idx * 11 + 2) * life;
        let age_f = if !targets.is_empty() { f } else { (f + birth).rem_euclid(life) };
        let age_s = age_f / fps.max(1.0);
        let norm_age = (age_f / life).clamp(0.0, 1.0);

        let sx = (ex + ew * rand01(spec.seed, idx * 11 + 3)) * w;
        let sy = (ey + eh * rand01(spec.seed, idx * 11 + 4)) * h;
        let ang_off = (rand01(spec.seed, idx * 11 + 5) - 0.5) * 2.0 * spec.spread.to_radians();
        let (ca, sa) = (ang_off.cos(), ang_off.sin());
        let vx = spec.velocity[0] * ca - spec.velocity[1] * sa;
        let vy = spec.velocity[0] * sa + spec.velocity[1] * ca;
        let drag_k = if spec.drag > 0.0 { (1.0 - (-spec.drag * age_s).exp()) / spec.drag } else { age_s };
        let turb_x = spec.turbulence * fbm1d(dt * 1.4 + idx as f64 * 0.37, spec.seed + 101, 2);
        let turb_y = spec.turbulence * fbm1d(dt * 1.4 + idx as f64 * 0.53, spec.seed + 211, 2);

        let mut px = sx + vx * drag_k + 0.5 * spec.gravity[0] * age_s * age_s + turb_x;
        let mut py = sy + vy * drag_k + 0.5 * spec.gravity[1] * age_s * age_s + turb_y;

        if let Some(target) = targets.get(i)
            && attract > 0.0
        {
            let ease_a = attract * attract * (3.0 - 2.0 * attract);
            px = px + (target.x - px) * ease_a;
            py = py + (target.y - py) * ease_a;
        }

        let sz = spec.size[0] + (spec.size[1] - spec.size[0]) * rand01(spec.seed, idx * 11 + 6);
        let op_base = spec.opacity[0] + (spec.opacity[1] - spec.opacity[0]) * rand01(spec.seed, idx * 11 + 7);
        let env = if !targets.is_empty() { 1.0 } else { (norm_age * PI).sin().powf(0.5) };
        let alpha = (op_base * env).clamp(0.0, 1.0);
        if alpha <= 0.01 || sz <= 0.2 {
            continue;
        }
        let c = palette_color(&spec.colors, rand01(spec.seed, idx * 11 + 8));
        let col =
            AlphaColor::<Srgb>::from_rgba8(c[0], c[1], c[2], (f64::from(c[3]) * alpha).round().clamp(0.0, 255.0) as u8);

        match spec.shape {
            ParticleShape::Circle => {
                ctx.set_paint(col);
                ctx.fill_path(&Circle::new((px, py), sz * 0.5).to_path(0.1));
            }
            ParticleShape::Bokeh => {
                // Soft concentric bokeh disc
                let outer =
                    AlphaColor::<Srgb>::from_rgba8(c[0], c[1], c[2], (f64::from(c[3]) * alpha * 0.35).round() as u8);
                ctx.set_paint(outer);
                ctx.fill_path(&Circle::new((px, py), sz * 0.65).to_path(0.1));
                ctx.set_paint(col);
                ctx.fill_path(&Circle::new((px, py), sz * 0.38).to_path(0.1));
            }
            ParticleShape::Sparkle => {
                let r = sz * 0.6;
                let inner = r * 0.22;
                let mut star = BezPath::new();
                for k in 0..8 {
                    let a = k as f64 * PI / 4.0;
                    let rad = if k % 2 == 0 { r } else { inner };
                    let pt = Point::new(px + a.cos() * rad, py + a.sin() * rad);
                    if k == 0 {
                        star.move_to(pt);
                    } else {
                        star.line_to(pt);
                    }
                }
                star.close_path();
                ctx.set_paint(col);
                ctx.fill_path(&star);
            }
            ParticleShape::Petal => {
                let rot = age_s * 1.8 + idx as f64;
                let mut p = BezPath::new();
                p.move_to((0.0, -sz * 0.6));
                p.quad_to((sz * 0.45, 0.0), (0.0, sz * 0.6));
                p.quad_to((-sz * 0.45, 0.0), (0.0, -sz * 0.6));
                p.close_path();
                p.apply_affine(Affine::translate((px, py)) * Affine::rotate(rot));
                ctx.set_paint(col);
                ctx.fill_path(&p);
            }
            ParticleShape::Rect => {
                let rot = age_s * 1.2 + idx as f64;
                let mut p = Rect::new(-sz * 0.5, -sz * 0.35, sz * 0.5, sz * 0.35).to_path(0.1);
                p.apply_affine(Affine::translate((px, py)) * Affine::rotate(rot));
                ctx.set_paint(col);
                ctx.fill_path(&p);
            }
            ParticleShape::Ring => {
                ctx.set_paint(col);
                ctx.set_stroke(Stroke::new((sz * 0.16).max(1.0)));
                ctx.stroke_path(&Circle::new((px, py), sz * 0.5).to_path(0.1));
            }
        }
    }

    ctx.flush();
    let mut pix = Pixmap::new(width, height);
    ctx.render(&mut pix, &mut Resources::new());
    let pic = Picture::new(pix);
    if spec.blur > 0.0 { picture::blur_picture(&pic, spec.blur.clamp(0.0, 64.0)) } else { pic }
}

// --- Multi-Shot Transition Compositor ---

impl Transition {
    pub(crate) fn progress(&self, raw: f64) -> f64 {
        let p = raw.clamp(0.0, 1.0);
        self.ease.map_or(p, |e| ease(e, p)).clamp(0.0, 1.0)
    }
}

/// Blends outgoing shot `a` and incoming shot `b` at normalized transition progress `raw_p` in [0, 1].
pub(crate) fn blend_transition(a: &Pixmap, b: &Pixmap, tr: &Transition, raw_p: f64) -> Pixmap {
    let p = tr.progress(raw_p);
    // Invert the geometry while preserving the outgoing and incoming endpoints.
    let (a, b, p) = if tr.reverse == Some(true) { (b, a, 1.0 - p) } else { (a, b, p) };
    if p <= 0.0 {
        return a.clone();
    }
    if p >= 1.0 {
        return b.clone();
    }
    let (w, h) = (usize::from(a.width()), usize::from(a.height()));
    let mut out = Pixmap::new(a.width(), a.height());
    match tr.kind {
        TransitionKind::Cut => return if p < 0.5 { a.clone() } else { b.clone() },
        TransitionKind::Crossfade | TransitionKind::MatchMove => {
            for ((o, pa), pb) in out.data_mut().iter_mut().zip(a.data()).zip(b.data()) {
                *o = PremulRgba8 {
                    r: mix_u8(pa.r, pb.r, p),
                    g: mix_u8(pa.g, pb.g, p),
                    b: mix_u8(pa.b, pb.b, p),
                    a: 255,
                };
            }
        }
        TransitionKind::WhipPan | TransitionKind::Slide => {
            let (wf, hf) = (w as f64, h as f64);
            let rad = tr.direction.to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            // Ensure outgoing shot `a` fully exits the frame even on diagonal directions.
            let scale_x = if dx.abs() > 1e-6 { wf / dx.abs() } else { f64::INFINITY };
            let scale_y = if dy.abs() > 1e-6 { hf / dy.abs() } else { f64::INFINITY };
            let travel = scale_x.min(scale_y);
            let shift_x = dx * travel;
            let shift_y = dy * travel;
            let blur_len = if tr.kind == TransitionKind::Slide { 0.0 } else { (p * PI).sin() * 28.0 };
            let taps = if blur_len > 1.0 { 7 } else { 1 };
            let sample_clamped = |img: &Pixmap, sx: f64, sy: f64| {
                picture::sample(img, Point::new(sx.clamp(0.5, (wf - 0.5).max(0.5)), sy.clamp(0.5, (hf - 0.5).max(0.5))))
            };
            let box_dist2 = |sx: f64, sy: f64| {
                let ox = if sx < 0.0 {
                    -sx
                } else if sx > wf {
                    sx - wf
                } else {
                    0.0
                };
                let oy = if sy < 0.0 {
                    -sy
                } else if sy > hf {
                    sy - hf
                } else {
                    0.0
                };
                ox * ox + oy * oy
            };
            for y in 0..h {
                for x in 0..w {
                    let (mut r, mut g, mut b_) = (0.0, 0.0, 0.0);
                    for s in 0..taps {
                        let off = if taps == 1 { 0.0 } else { (s as f64 / (taps - 1) as f64 - 0.5) * blur_len };
                        let ax = x as f64 + 0.5 + p * shift_x + dx * off;
                        let ay = y as f64 + 0.5 + p * shift_y + dy * off;
                        let bx = ax - shift_x;
                        let by = ay - shift_y;
                        let sample = if ax >= 0.0 && ax < wf && ay >= 0.0 && ay < hf {
                            sample_clamped(a, ax, ay)
                        } else if (bx >= 0.0 && bx < wf && by >= 0.0 && by < hf)
                            || box_dist2(bx, by) <= box_dist2(ax, ay)
                        {
                            sample_clamped(b, bx, by)
                        } else {
                            sample_clamped(a, ax, ay)
                        };
                        r += f64::from(sample.r);
                        g += f64::from(sample.g);
                        b_ += f64::from(sample.b);
                    }
                    let inv = 1.0 / taps as f64;
                    out.data_mut()[y * w + x] = PremulRgba8 {
                        r: (r * inv).round().clamp(0.0, 255.0) as u8,
                        g: (g * inv).round().clamp(0.0, 255.0) as u8,
                        b: (b_ * inv).round().clamp(0.0, 255.0) as u8,
                        a: 255,
                    };
                }
            }
        }
        TransitionKind::ZoomThrough => {
            let [tx, ty] = tr.zoom_target.unwrap_or([0.5, 0.5]);
            let (cx, cy) = (tx * w as f64, ty * h as f64);
            let zoom_a = (1.0 + p * 3.5).max(1.0);
            let zoom_b = (0.25 + p * 0.75).max(0.1);
            for y in 0..h {
                for x in 0..w {
                    let px = x as f64 + 0.5;
                    let py = y as f64 + 0.5;
                    let ax = cx + (px - cx) / zoom_a;
                    let ay = cy + (py - cy) / zoom_a;
                    let bx = cx + (px - cx) / zoom_b;
                    let by = cy + (py - cy) / zoom_b;
                    let pa = picture::sample(a, Point::new(ax, ay));
                    // Incoming pixels outside the zoom aperture must not darken the edges.
                    let pb =
                        picture::sample(b, Point::new(bx.clamp(0.5, w as f64 - 0.5), by.clamp(0.5, h as f64 - 0.5)));
                    let mix_t = ((p - 0.25) / 0.5).clamp(0.0, 1.0);
                    out.data_mut()[y * w + x] = PremulRgba8 {
                        r: mix_u8(pa.r, pb.r, mix_t),
                        g: mix_u8(pa.g, pb.g, mix_t),
                        b: mix_u8(pa.b, pb.b, mix_t),
                        a: 255,
                    };
                }
            }
        }
        TransitionKind::Wipe => {
            let rad = tr.direction.to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            let norm = (dx.abs() + dy.abs()).max(1e-6);
            let bands: Vec<[u8; 4]> = tr.colors.iter().filter_map(|c| rgba(c)).collect();
            let feather = 1.0 / 60.0;
            let soft_sweep = -feather + p * (1.0 + 2.0 * feather);
            for y in 0..h {
                let ny = y as f64 / h.max(1) as f64;
                for x in 0..w {
                    let nx = x as f64 / w.max(1) as f64;
                    let proj = (((nx - 0.5) * dx + (ny - 0.5) * dy) / norm + 0.5).clamp(0.0, 1.0);
                    if bands.is_empty() {
                        let edge = ((soft_sweep - proj) / feather).clamp(0.0, 1.0);
                        let (pa, pb) = (a.data()[y * w + x], b.data()[y * w + x]);
                        out.data_mut()[y * w + x] = PremulRgba8 {
                            r: mix_u8(pa.r, pb.r, edge),
                            g: mix_u8(pa.g, pb.g, edge),
                            b: mix_u8(pa.b, pb.b, edge),
                            a: 255,
                        };
                    } else {
                        // Multi-color band wipe (Ref 04/05 4-color strips).
                        let band_w = 0.35;
                        let sweep = p * (1.0 + band_w);
                        let idx = y * w + x;
                        if proj > sweep {
                            out.data_mut()[idx] = a.data()[idx];
                        } else if proj < sweep - band_w {
                            out.data_mut()[idx] = b.data()[idx];
                        } else {
                            let local = ((sweep - proj) / band_w).clamp(0.0, 0.9999);
                            let c = bands[(local * bands.len() as f64) as usize];
                            out.data_mut()[idx] = PremulRgba8 { r: c[0], g: c[1], b: c[2], a: 255 };
                        }
                    }
                }
            }
        }
        TransitionKind::Flash | TransitionKind::Dip => {
            let base = if p < 0.5 { a } else { b };
            if tr.invert_flash {
                let amt = (p * PI).sin().powf(0.5);
                for (o, px) in out.data_mut().iter_mut().zip(base.data()) {
                    *o = PremulRgba8 {
                        r: mix_u8(px.r, 255 - px.r, amt),
                        g: mix_u8(px.g, 255 - px.g, amt),
                        b: mix_u8(px.b, 255 - px.b, amt),
                        a: 255,
                    };
                }
            } else {
                let dip = tr.kind == TransitionKind::Dip;
                let fc = tr.color.as_deref().and_then(rgba).unwrap_or(if dip { [0, 0, 0, 255] } else { [255; 4] });
                let amt = if dip { 1.0 - (2.0 * p - 1.0).abs() } else { (p * PI).sin() };
                for (o, px) in out.data_mut().iter_mut().zip(base.data()) {
                    *o = PremulRgba8 {
                        r: mix_u8(px.r, fc[0], amt),
                        g: mix_u8(px.g, fc[1], amt),
                        b: mix_u8(px.b, fc[2], amt),
                        a: 255,
                    };
                }
            }
        }
        TransitionKind::TileMatrix | TransitionKind::HalftoneWave => {
            let tile = tr.tile_size.unwrap_or((w.min(h) as f64 / 18.0).max(8.0)).clamp(4.0, 256.0);
            let (dx, dy) = (tr.direction.to_radians().cos(), tr.direction.to_radians().sin());
            let norm = (dx.abs() + dy.abs()).max(1e-6);
            for y in 0..h {
                let ty_i = (y as f64 / tile).floor();
                let cy_t = (ty_i + 0.5) * tile;
                for x in 0..w {
                    let tx_i = (x as f64 / tile).floor();
                    let cx_t = (tx_i + 0.5) * tile;
                    let proj = (((cx_t / w.max(1) as f64 - 0.5) * dx + (cy_t / h.max(1) as f64 - 0.5) * dy) / norm
                        + 0.5)
                        .clamp(0.0, 1.0);
                    let order = match tr.kind {
                        TransitionKind::TileMatrix => {
                            let jitter = rand01(42, (ty_i as u64).wrapping_mul(1_315_423_911) ^ (tx_i as u64)) * 0.25;
                            (proj * 0.75 + jitter).clamp(0.0, 1.0)
                        }
                        TransitionKind::HalftoneWave => proj,
                        _ => 0.0,
                    };
                    let local_p = ((p - order * 0.45) / 0.55).clamp(0.0, 1.0);
                    let lx = (x as f64 + 0.5 - cx_t).abs();
                    let ly = (y as f64 + 0.5 - cy_t).abs();
                    let inside = match tr.kind {
                        TransitionKind::HalftoneWave => lx.hypot(ly) <= local_p * tile * 0.72,
                        _ => lx.max(ly) <= local_p * tile * 0.52,
                    };
                    let idx = y * w + x;
                    out.data_mut()[idx] = if local_p > 0.0 && inside { b.data()[idx] } else { a.data()[idx] };
                }
            }
        }
        TransitionKind::MosaicRing => {
            let tint = tr.color.as_deref().and_then(rgba);
            let tile = tr.tile_size.unwrap_or((w.min(h) as f64 / 16.0).max(8.0)).clamp(4.0, 256.0);
            let [tx, ty] = tr.zoom_target.unwrap_or([0.5, 0.5]);
            let (cx, cy) = (tx * w as f64, ty * h as f64);
            let max_r = cx
                .hypot(cy)
                .max((w as f64 - cx).hypot(cy))
                .max(cx.hypot(h as f64 - cy))
                .max((w as f64 - cx).hypot(h as f64 - cy))
                .max(1.0);
            let ring_w = 0.26;
            let front = p * (1.0 + ring_w);
            let inner_edge = front - ring_w;
            for y in 0..h {
                let ty_i = (y as f64 / tile).floor();
                let cy_t = (ty_i + 0.5) * tile;
                for x in 0..w {
                    let tx_i = (x as f64 / tile).floor();
                    let cx_t = (tx_i + 0.5) * tile;
                    let dist_norm = (cx_t - cx).hypot(cy_t - cy) / max_r;
                    let idx = y * w + x;
                    if dist_norm < inner_edge {
                        out.data_mut()[idx] = b.data()[idx];
                    } else if dist_norm > front {
                        out.data_mut()[idx] = a.data()[idx];
                    } else {
                        // Expanding hollow ring of mosaic tiles between `inner_edge` and `front`.
                        let t_ring = ((front - dist_norm) / ring_w).clamp(0.0, 1.0);
                        let sx = (cx_t.round() as usize).min(w.saturating_sub(1)) as u16;
                        let sy = (cy_t.round() as usize).min(h.saturating_sub(1)) as u16;
                        let pa = a.sample(sx, sy);
                        let pb = b.sample(sx, sy);
                        let lx = (x as f64 + 0.5 - cx_t).abs();
                        let ly = (y as f64 + 0.5 - cy_t).abs();
                        let tile_pulse = (t_ring * PI).sin();
                        let inset = tile * (0.46 - 0.14 * tile_pulse);
                        if lx.max(ly) <= inset {
                            let pulse = |a, b, c: usize| {
                                let base = mix_u8(a, b, t_ring);
                                tint.map_or(base, |t| mix_u8(base, t[c], tile_pulse * f64::from(t[3]) / 255.0))
                            };
                            out.data_mut()[idx] = PremulRgba8 {
                                r: pulse(pa.r, pb.r, 0),
                                g: pulse(pa.g, pb.g, 1),
                                b: pulse(pa.b, pb.b, 2),
                                a: 255,
                            };
                        } else {
                            out.data_mut()[idx] = if t_ring >= 0.5 { b.data()[idx] } else { a.data()[idx] };
                        }
                    }
                }
            }
        }
        TransitionKind::Iris => {
            let [tx, ty] = tr.zoom_target.unwrap_or([0.5, 0.5]);
            let (cx, cy) = (tx * w as f64, ty * h as f64);
            let max_r = cx
                .hypot(cy)
                .max((w as f64 - cx).hypot(cy))
                .max(cx.hypot(h as f64 - cy))
                .max((w as f64 - cx).hypot(h as f64 - cy));
            let r_now = p * max_r;
            for y in 0..h {
                for x in 0..w {
                    let d = (x as f64 + 0.5 - cx).hypot(y as f64 + 0.5 - cy);
                    let cov = (r_now + 1.0 - d).clamp(0.0, 1.0);
                    let idx = y * w + x;
                    let (pa, pb) = (a.data()[idx], b.data()[idx]);
                    out.data_mut()[idx] = PremulRgba8 {
                        r: mix_u8(pa.r, pb.r, cov),
                        g: mix_u8(pa.g, pb.g, cov),
                        b: mix_u8(pa.b, pb.b, cov),
                        a: 255,
                    };
                }
            }
        }
    }
    out
}

/// Paints `pic` clipped to a rounded rectangle in local coordinates.
pub(crate) fn show_rounded(ctx: &mut RenderContext, pic: &Picture, rect: Rect, round: f64) {
    if round > 0.0 {
        let clip = RoundedRect::from_rect(rect, round.min(rect.width() / 2.0).min(rect.height() / 2.0)).to_path(0.05);
        ctx.push_clip_layer(&clip);
        show(ctx, pic, rect);
        ctx.pop_layer();
    } else {
        show(ctx, pic, rect);
    }
}
