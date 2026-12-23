//! Pixels to draw from: images, frames of clips, drawn layers.

use std::f64::consts::PI;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};
use vello_cpu::color::{AlphaColor, PremulRgba8, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Point, Rect, Shape};
use vello_cpu::peniko::{ImageAlphaType, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, PixelMetadata, Pixmap, RenderContext, Resources};

pub struct Picture {
    full: Arc<Pixmap>,
    /// Each half the size of the one before, down to one pixel.
    halves: OnceLock<Vec<Arc<Pixmap>>>,
}

impl Picture {
    pub fn new(full: Pixmap) -> Picture {
        Picture { full: Arc::new(full), halves: OnceLock::new() }
    }

    /// From rows of RGBA whose colors alpha has not dimmed.
    pub fn straight([w, h]: [u16; 2], mut rgba: Vec<u8>) -> Picture {
        rgba.shrink_to_fit();
        Picture::new(Pixmap::from_parts(rgba, w, h, PixelMetadata::new(ImageAlphaType::Alpha, true)))
    }

    /// The pixels themselves.
    pub(crate) fn pixmap(&self) -> &Pixmap {
        &self.full
    }

    /// A paint of the picture and the size it has in it, for drawing `to` pixels wide and high. A
    /// picture shrunk by more than about a third is painted from a smaller copy, whose pixels each
    /// stand for all they cover.
    pub fn brush(&self, to: [f64; 2], quality: ImageQuality) -> (Image, [f64; 2]) {
        let [w, h] = [self.full.width(), self.full.height()].map(f64::from);
        let times = (1.0 / (to[0] / w).max(to[1] / h)).log2().round().max(0.0) as usize;
        let from = match times {
            0 => &self.full,
            _ => {
                let halves = self.halves.get_or_init(|| halvings(&self.full));
                // A picture one pixel wide and high has no half.
                halves.get(times - 1).or(halves.last()).unwrap_or(&self.full)
            }
        };
        let sampler = ImageSampler { quality, ..ImageSampler::default() };
        let size = [from.width(), from.height()].map(f64::from);
        (Image { image: ImageSource::Pixmap(from.clone()), sampler }, size)
    }
}

fn halvings(full: &Pixmap) -> Vec<Arc<Pixmap>> {
    let mut all: Vec<Arc<Pixmap>> = vec![];
    loop {
        let from = all.last().map_or(full, |p| p);
        if from.width() == 1 && from.height() == 1 {
            return all;
        }
        let next = Arc::new(half(from));
        all.push(next);
    }
}

/// Which source pixels a pixel of the half covers, with how much of each. An odd side does not
/// halve evenly.
fn cover(side: u16) -> Vec<Vec<(usize, f32)>> {
    let to = (side / 2).max(1);
    let step = f64::from(side) / f64::from(to);
    // Divided last, the end of the last pixel is `side` itself and not a hair more.
    let edge = |i: u16| f64::from(u32::from(i) * u32::from(side)) / f64::from(to);
    (0..to)
        .map(|i| {
            let (from, end) = (edge(i), edge(i + 1));
            let covered = (from.floor() as usize..end.ceil() as usize).map(|s| {
                let part = end.min(s as f64 + 1.0) - from.max(s as f64);
                (s, (part / step) as f32)
            });
            covered.collect()
        })
        .collect()
}

fn half(from: &Pixmap) -> Pixmap {
    let (columns, rows) = (cover(from.width()), cover(from.height()));
    let mut out = Pixmap::new(columns.len() as u16, rows.len() as u16);
    let across = usize::from(from.width());
    let covered = rows.iter().flat_map(|row| columns.iter().map(move |column| (row, column)));
    for (pixel, (row, column)) in out.data_mut().iter_mut().zip(covered) {
        let mut sum = [0.0f32; 4];
        for (y, down) in row {
            for (x, along) in column {
                let p = from.data()[y * across + x];
                for (s, c) in sum.iter_mut().zip([p.r, p.g, p.b, p.a]) {
                    *s += f32::from(c) * down * along;
                }
            }
        }
        let [r, g, b, a] = sum.map(|s| (s + 0.5) as u8);
        *pixel = PremulRgba8 { r, g, b, a };
    }
    out
}

/// The largest window three box passes use, so a wild deviation cannot overflow arithmetic.
const MAX_BLUR_WINDOW: usize = 1 << 20;

/// Most pixels a temporary picture may have, so hostile spreads and blurs cannot exhaust memory.
pub(crate) const MAX_PIXELS: u64 = 64_000_000;

/// Most pixels one blur pass may touch, so a huge blur or offscreen cannot exhaust memory.
pub(crate) const MAX_BLUR_PIXELS: u64 = 16_000_000;

/// A whole width and height as pixmap dimensions, refusing degenerate, non-finite and
/// unreasonably large pictures.
pub(crate) fn whole_size(w: f64, h: f64) -> Option<(u16, u16)> {
    if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0 || w > f64::from(u16::MAX) || h > f64::from(u16::MAX) {
        return None;
    }
    let (w, h) = (w as u16, h as u16);
    (w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS).then_some((w, h))
}

/// Like `whole_size`, also refusing pictures larger than a blur can afford.
pub(crate) fn blur_size(w: f64, h: f64) -> Option<(u16, u16)> {
    let (w, h) = whole_size(w, h)?;
    (u64::from(w) * u64::from(h) <= MAX_BLUR_PIXELS).then_some((w, h))
}

/// The box window of Chromium's three box passes for a Gaussian `deviation`.
fn blur_window(deviation: f64) -> usize {
    if !deviation.is_finite() || deviation <= 0.0 {
        return 1;
    }
    let window = deviation * 3.0 * (2.0 * PI).sqrt() / 4.0 + 0.5;
    if window >= MAX_BLUR_WINDOW as f64 { MAX_BLUR_WINDOW } else { (window as usize).max(1) }
}

/// How far a blur of `deviation` reaches from what it blurs.
pub fn blur_reach(deviation: f64) -> f64 {
    1.5 * blur_window(deviation) as f64 + 1.0
}

/// `shape` filled with `color` and blurred by `deviation`, as far as it shows inside `clip`, and
/// where that is. The blur is Chromium's: three box averages that come close to a bell curve but
/// end sooner.
pub fn blurred(shape: &BezPath, clip: Rect, color: AlphaColor<Srgb>, deviation: f64) -> Option<(Picture, Rect)> {
    if !deviation.is_finite() || deviation < 0.0 {
        return None;
    }
    let window = blur_window(deviation);
    let reach = blur_reach(deviation);
    let r = shape.bounding_box().inflate(reach, reach).intersect(clip.inflate(reach, reach)).expand();
    let (w, h) = blur_size(r.width(), r.height())?;
    let mut ctx = RenderContext::new(w, h);
    ctx.set_transform(Affine::translate(-r.origin().to_vec2()));
    ctx.set_paint(color);
    ctx.fill_path(shape);
    ctx.flush();
    let mut out = Pixmap::new(w, h);
    ctx.render(&mut out, &mut Resources::new());
    let n = usize::from(w) * usize::from(h);
    let mut alpha = Vec::with_capacity(n);
    alpha.extend(out.data().iter().map(|p| f32::from(p.a)));
    let mut scratch = vec![0.0f32; n];
    averaged_into(&alpha, w.into(), window, &mut scratch);
    averaged_into(&scratch, h.into(), window, &mut alpha);
    let full = color.to_rgba8();
    for (pixel, a) in out.data_mut().iter_mut().zip(alpha) {
        let [r, g, b] = [full.r, full.g, full.b].map(|c| (f32::from(c) * a / 255.0).round() as u8);
        *pixel = PremulRgba8 { r, g, b, a: a.round() as u8 };
    }
    Some((Picture::new(out), r))
}

/// `pic` blurred by `deviation`, with the same three box passes on every premultiplied channel.
pub fn blur_picture(pic: &Picture, deviation: f64) -> Picture {
    let src = &pic.full;
    let (w, h) = (usize::from(src.width()), usize::from(src.height()));
    if !deviation.is_finite() || deviation <= 0.0 || w == 0 || h == 0 {
        return Picture::new(src.as_ref().clone());
    }
    let n = w * h;
    if n as u64 > MAX_BLUR_PIXELS {
        return Picture::new(src.as_ref().clone());
    }
    let window = blur_window(deviation);
    // Two buffers serve all four channels one at a time, not four channel copies plus four outputs.
    let mut channel = vec![0.0f32; n];
    let mut scratch = vec![0.0f32; n];
    let mut out = Pixmap::new(src.width(), src.height());
    for c in 0..4 {
        for (dst, pixel) in channel.iter_mut().zip(src.data()) {
            *dst = f32::from(match c {
                0 => pixel.r,
                1 => pixel.g,
                2 => pixel.b,
                _ => pixel.a,
            });
        }
        averaged_into(&channel, w, window, &mut scratch);
        averaged_into(&scratch, h, window, &mut channel);
        for (pixel, v) in out.data_mut().iter_mut().zip(channel.iter()) {
            let v = v.round().clamp(0.0, 255.0) as u8;
            match c {
                0 => pixel.r = v,
                1 => pixel.g = v,
                2 => pixel.b = v,
                _ => pixel.a = v,
            }
        }
    }
    Picture::new(out)
}

/// CSS `brightness(b)` and `saturate(s)` on `pic`, keeping its alpha. Works on straight colors and
/// premultiplies them back; does nothing when both are 1.
pub fn filter_color(pic: &mut Picture, brightness: f64, saturate: f64) {
    if brightness == 1.0 && saturate == 1.0 {
        return;
    }
    let src = &pic.full;
    let brightness = brightness.max(0.0);
    let saturate = saturate.max(0.0);
    let mut out = Pixmap::new(src.width(), src.height());
    for (to, from) in out.data_mut().iter_mut().zip(src.data()) {
        if from.a == 0 {
            *to = PremulRgba8 { r: 0, g: 0, b: 0, a: 0 };
            continue;
        }
        let alpha = f64::from(from.a) / 255.0;
        let r = f64::from(from.r) / 255.0 / alpha * brightness;
        let g = f64::from(from.g) / 255.0 / alpha * brightness;
        let b = f64::from(from.b) / 255.0 / alpha * brightness;
        // W3C Filter Effects `saturate` with Rec. 709 luma coefficients.
        let red =
            ((0.2126 + 0.7874 * saturate) * r + (0.7152 - 0.7152 * saturate) * g + (0.0722 - 0.0722 * saturate) * b)
                .clamp(0.0, 1.0);
        let green =
            ((0.2126 - 0.2126 * saturate) * r + (0.7152 + 0.2848 * saturate) * g + (0.0722 - 0.0722 * saturate) * b)
                .clamp(0.0, 1.0);
        let blue =
            ((0.2126 - 0.2126 * saturate) * r + (0.7152 - 0.7152 * saturate) * g + (0.0722 + 0.9278 * saturate) * b)
                .clamp(0.0, 1.0);
        let premul = |v: f64| (v * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        *to = PremulRgba8 { r: premul(red), g: premul(green), b: premul(blue), a: from.a };
    }
    pic.full = Arc::new(out);
    pic.halves = OnceLock::new();
}

/// Rows of `across` values, each averaged three times over `window` neighbors; columns come out as
/// rows. Two even windows lean to either side, and the third is one wider.
fn averaged_into(values: &[f32], across: usize, window: usize, out: &mut [f32]) {
    out.fill(0.0);
    if across == 0 || values.len() < across || out.len() != values.len() {
        return;
    }
    let down = values.len() / across;
    let window = window.clamp(1, MAX_BLUR_WINDOW);
    let mut sums = vec![0.0f64; across + 1];
    let mut row = vec![0.0f32; across];
    for (y, src) in values.chunks(across).enumerate() {
        if y >= down {
            break;
        }
        row.copy_from_slice(src);
        for (size, before) in [(window, window / 2), (window, (window - 1) / 2), (window | 1, window / 2)] {
            for (x, v) in row.iter().enumerate() {
                sums[x + 1] = sums[x] + f64::from(*v);
            }
            for (x, v) in row.iter_mut().enumerate() {
                let (from, to) = (x.saturating_sub(before), x.saturating_add(size).saturating_sub(before).min(across));
                *v = ((sums[to] - sums[from]) / size as f64) as f32;
            }
        }
        for (x, v) in row.iter().enumerate() {
            out[x * down + y] = *v;
        }
    }
}

/// `averaged_into`, allocating its output.
#[cfg(test)]
fn averaged(values: &[f32], across: usize, window: usize) -> Vec<f32> {
    let mut out = vec![0.0; values.len()];
    averaged_into(values, across, window, &mut out);
    out
}

/// The color at a point, blended from the four pixels around it. Clear outside.
pub fn sample(from: &Pixmap, at: Point) -> PremulRgba8 {
    let (x, y) = (at.x - 0.5, at.y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (u, v) = ((x - left) as f32, (y - top) as f32);
    let mut sum = [0.0f32; 4];
    for (dx, dy, part) in
        [(0.0, 0.0, (1.0 - u) * (1.0 - v)), (1.0, 0.0, u * (1.0 - v)), (0.0, 1.0, (1.0 - u) * v), (1.0, 1.0, u * v)]
    {
        let (px, py) = (left + dx, top + dy);
        if px < 0.0 || py < 0.0 || px >= f64::from(from.width()) || py >= f64::from(from.height()) {
            continue;
        }
        let p = from.sample(px as u16, py as u16);
        for (s, c) in sum.iter_mut().zip([p.r, p.g, p.b, p.a]) {
            *s += f32::from(c) * part;
        }
    }
    let [r, g, b, a] = sum.map(|s| (s + 0.5) as u8);
    PremulRgba8 { r, g, b, a }
}

/// A file a scene names, which must be inside its folder `dir`.
pub fn inside(dir: &Path, path: &str) -> Result<PathBuf, String> {
    let relative = Path::new(path);
    let plain = relative.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    let file = dir.join(relative);
    let real = |p: &Path| p.canonicalize().map_err(|e| format!("{path}: {e}"));
    // A link may lead out of the folder too.
    if !plain || !real(&file)?.starts_with(real(dir)?) {
        return Err(format!("{path} is not inside the scene's folder"));
    }
    Ok(file)
}

pub fn read(dir: &Path, path: &str) -> Result<Picture, String> {
    let file = inside(dir, path)?;
    let bad = |e: &dyn std::fmt::Display| format!("{path}: {e}");
    let bytes = std::fs::read(file).map_err(|e| bad(&e))?;
    // By its contents: Chromium does not ask the name either.
    let image = image::load_from_memory(&bytes).map_err(|e| bad(&e))?.into_rgba8();
    let (Ok(w), Ok(h)) = (u16::try_from(image.width()), u16::try_from(image.height())) else {
        return Err(bad(&"a side is over 65535 pixels"));
    };
    Ok(Picture::straight([w, h], image.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_keeps_the_average_even_of_an_odd_side() {
        let mut p = Pixmap::new(3, 1);
        for (x, v) in [30, 60, 90].into_iter().enumerate() {
            p.set_pixel(x as u16, 0, PremulRgba8 { r: v, g: v, b: v, a: 255 });
        }
        let h = half(&p);
        assert_eq!((h.width(), h.height()), (1, 1));
        assert_eq!(h.sample(0, 0).to_u8_array(), [60, 60, 60, 255]);
    }

    #[test]
    fn a_half_covers_each_pixel_of_the_whole_once() {
        for side in (1..=2000).chain([u16::MAX]) {
            let mut seen = 0.0;
            for covered in cover(side) {
                let last = covered.last().unwrap().0;
                assert!(last < side.into(), "{side}: pixel {last}");
                seen += covered.iter().map(|(_, part)| f64::from(*part)).sum::<f64>();
            }
            let to = f64::from((side / 2).max(1));
            assert!((seen - to).abs() < 1e-3 * to, "{side}: {seen} of {to}");
        }
    }

    #[test]
    fn a_blur_spreads_evenly_and_loses_nothing() {
        for window in [1, 2, 5, 6] {
            let mut dot = vec![0.0; 21 * 3];
            dot[21 + 10] = 1.0;
            let out = averaged(&dot, 21, window);
            let line: Vec<f32> = (0..21).map(|x| out[x * 3 + 1]).collect();
            assert!((line.iter().sum::<f32>() - 1.0).abs() < 1e-5, "{window}: {line:?}");
            assert!((0..10).all(|x| (line[x] - line[20 - x]).abs() < 1e-6), "{window}: {line:?}");
            // Three windows reach this far from the dot.
            let far = line.iter().rposition(|v| *v > 1e-6).unwrap() - 10;
            assert_eq!(far, (2 * window + (window | 1) - 3) / 2, "{window}: {line:?}");
        }
    }

    #[test]
    fn a_path_stays_inside_the_folder() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp/sprites"));
        assert!(inside(dir, "assets/patch.png").is_ok());
        for out in ["../ui/scene.json", "assets/../../ui/scene.json", "/etc/hostname", "assets/none.png"] {
            assert!(inside(dir, out).is_err(), "{out}");
        }
    }

    #[test]
    fn wild_blur_parameters_do_not_overflow_or_panic() {
        assert!(blur_reach(1e300).is_finite());
        assert_eq!(blur_window(1e300), MAX_BLUR_WINDOW);
        assert_eq!(blur_window(f64::NAN), 1);
        let out = averaged(&[1.0, 2.0, 3.0, 4.0], 2, usize::MAX);
        assert_eq!(out.len(), 4);
        let shape = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        let color = AlphaColor::<Srgb>::from_rgba8(0, 0, 0, 255);
        assert!(blurred(&shape, Rect::ZERO, color, f64::INFINITY).is_none());
        let degenerate = Rect::new(10.0, 10.0, 0.0, 0.0);
        assert!(blurred(&shape, degenerate, color, 1.0).is_none());
        let pic = Picture::straight([2, 2], vec![255; 16]);
        let soft = blur_picture(&pic, 1e300);
        assert_eq!((soft.pixmap().width(), soft.pixmap().height()), (2, 2));
        assert_eq!(averaged(&[], 0, 1), Vec::<f32>::new());
    }

    #[test]
    fn a_picture_blurs_and_color_filters_keep_alpha() {
        // One opaque white pixel in the middle spreads symmetrically.
        let side = 7usize;
        let mut rgba = vec![0u8; side * side * 4];
        let center = (3 * side + 3) * 4;
        rgba[center..center + 4].copy_from_slice(&[255, 255, 255, 255]);
        let pic = Picture::straight([side as u16, side as u16], rgba);
        let blurred = blur_picture(&pic, 1.0);
        let at = |x: u16, y: u16| {
            let p = blurred.pixmap().sample(x, y);
            [p.r, p.g, p.b, p.a]
        };
        assert!(at(3, 3)[3] < 255, "{:?}", at(3, 3));
        assert!(at(2, 3)[3] > 0 && at(4, 3)[3] > 0, "{:?} {:?}", at(2, 3), at(4, 3));
        assert_eq!(at(2, 3), at(4, 3));
        assert_eq!(at(3, 2), at(3, 4));
        assert_eq!(at(0, 0), [0, 0, 0, 0]);

        // Saturate removes color and brightness scales it; alpha stays as it was.
        let mut red = Picture::straight([1, 1], vec![255, 0, 0, 255]);
        filter_color(&mut red, 1.0, 0.0);
        let p = red.pixmap().sample(0, 0);
        assert_eq!((p.r, p.g, p.b, p.a), (54, 54, 54, 255));
        let mut half = Picture::straight([1, 1], vec![255, 0, 0, 128]);
        filter_color(&mut half, 0.5, 1.0);
        let p = half.pixmap().sample(0, 0);
        assert_eq!((p.r, p.g, p.b, p.a), (64, 0, 0, 128));

        // A no-op filter leaves the bytes alone.
        let mut same = Picture::straight([1, 1], vec![10, 20, 30, 40]);
        let before = same.pixmap().sample(0, 0);
        filter_color(&mut same, 1.0, 1.0);
        let after = same.pixmap().sample(0, 0);
        assert_eq!((before.r, before.g, before.b, before.a), (after.r, after.g, after.b, after.a));
    }
}
