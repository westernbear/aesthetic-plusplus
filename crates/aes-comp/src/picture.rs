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

/// `shape` filled with `color` and blurred by `deviation`, as far as it shows inside `clip`, and
/// where that is. The blur is Chromium's: three box averages that come close to a bell curve but
/// end sooner.
pub fn blurred(shape: &BezPath, clip: Rect, color: AlphaColor<Srgb>, deviation: f64) -> Option<(Picture, Rect)> {
    let window = ((deviation * 3.0 * (2.0 * PI).sqrt() / 4.0 + 0.5) as usize).max(1);
    let reach = 1.5 * window as f64 + 1.0;
    let r = shape.bounding_box().inflate(reach, reach).intersect(clip.inflate(reach, reach)).expand();
    if r.area() <= 0.0 {
        return None;
    }
    let (w, h) = (r.width() as u16, r.height() as u16);
    let mut ctx = RenderContext::new(w, h);
    ctx.set_transform(Affine::translate(-r.origin().to_vec2()));
    ctx.set_paint(color);
    ctx.fill_path(shape);
    ctx.flush();
    let mut out = Pixmap::new(w, h);
    ctx.render(&mut out, &mut Resources::new());
    let alpha: Vec<f32> = out.data().iter().map(|p| f32::from(p.a)).collect();
    let alpha = averaged(&averaged(&alpha, w.into(), window), h.into(), window);
    let full = color.to_rgba8();
    for (pixel, a) in out.data_mut().iter_mut().zip(alpha) {
        let [r, g, b] = [full.r, full.g, full.b].map(|c| (f32::from(c) * a / 255.0).round() as u8);
        *pixel = PremulRgba8 { r, g, b, a: a.round() as u8 };
    }
    Some((Picture::new(out), r))
}

/// Rows of `across` values, each averaged three times over `window` neighbors; columns come out as
/// rows. Two even windows lean to either side, and the third is one wider.
fn averaged(values: &[f32], across: usize, window: usize) -> Vec<f32> {
    let down = values.len() / across;
    let mut out = vec![0.0; values.len()];
    let mut sums = vec![0.0f64; across + 1];
    for (y, row) in values.chunks(across).enumerate() {
        let mut row = row.to_vec();
        for (size, before) in [(window, window / 2), (window, (window - 1) / 2), (window | 1, window / 2)] {
            for (x, v) in row.iter().enumerate() {
                sums[x + 1] = sums[x] + f64::from(*v);
            }
            for (x, v) in row.iter_mut().enumerate() {
                let (from, to) = (x.saturating_sub(before), (x + size - before).min(across));
                *v = ((sums[to] - sums[from]) / size as f64) as f32;
            }
        }
        for (x, v) in row.into_iter().enumerate() {
            out[x * down + y] = v;
        }
    }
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
}
