//! Text the way Chromium sets it with `text-rendering: geometricPrecision`: outlines without
//! hinting, advances in fractions of a pixel, baselines on whole ones. The rules are those of
//! Keepframe's `fonts/raster.py`, which its page follows too.

use crate::draw::{color, ends, keep, paint, show};
use crate::eval::{lu, round4};
use crate::fonts::{Face, Faces};
use crate::picture::{Picture, blurred};
use crate::scene::{Canonical, EffectKind, Font, TextStyle, rgba};
use harfrust::{Buffer, Feature, ShapeOptions, ShaperFont, Tag, shape};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::Size;
use skrifa::{GlyphId, MetadataProvider};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Join, Point, Rect, Shape, Stroke};
use vello_cpu::peniko;
use vello_cpu::{PaintType, RenderContext};

/// The largest font, in pixels, and how many times its line's height it may be.
const LARGEST: (f64, f64) = (4096.0, 8.0);
/// The largest Chromium itself sets.
const LARGEST_PLAIN: f64 = 10_000.0;

/// Laid out text, in pixels from its box's corner.
pub struct Text {
    glyphs: BezPath,
    /// CSS skews what is painted, gradient and stroke included.
    slant: Affine,
    fill: PaintType,
    /// In the order they are painted: what is blurred, then strokes.
    effects: Vec<Painted>,
    fade: Option<peniko::Gradient>,
    clip: Option<Rect>,
    /// All it may paint.
    pub extent: Rect,
}

struct Painted {
    kind: EffectKind,
    color: AlphaColor<Srgb>,
    opacity: f64,
    width: f64,
    offset: (f64, f64),
    blur: f64,
    /// It drawn, where it is blurred, and where that goes in the box.
    blurred: Option<(Picture, Rect)>,
}

impl Face {
    /// Whole pixels above and below the baseline at a size.
    fn line(&self, px: f64) -> (f64, f64) {
        let [up, down] = [self.ascent, self.descent].map(|v| v * px / self.units_per_em);
        let [a, d] = [up, down].map(|v| (v + 0.5).floor());
        // Blink takes a pixel from the ascent rather than cut a descender.
        if d < down && a >= 1.0 { (a - 1.0, d + 1.0) } else { (a, d) }
    }

    /// The baseline and the height of a line in a page that sets neither a line's height nor
    /// `geometricPrecision`, without which Blink takes nothing from the ascent.
    pub fn plain_line(&self, px: f64) -> (f64, f64) {
        let [up, down, gap] = [self.ascent, self.descent, self.gap].map(|v| (v * px / self.units_per_em + 0.5).floor());
        (up, up + down + gap)
    }

    /// The baseline in a line `line_h` pixels high.
    fn baseline(&self, px: f64, line_h: f64) -> f64 {
        let (up, down) = self.line(px);
        let half = ((lu(line_h) - up - down) * 64.0 / 2.0).trunc() / 64.0;
        up + half.floor()
    }

    /// Adds a run that starts at `from`, and tells where the next one does.
    fn set(&self, run: &str, px: f64, tracking: f64, from: Point, out: &mut BezPath) -> f64 {
        let mut buffer = Buffer::new();
        buffer.push_str(run);
        buffer.guess_segment_properties();
        // Chromium drops ligatures from spaced text.
        let off = [b"liga", b"clig"].map(|t| Feature::new(Tag::new(t), 0, ..));
        let features = if tracking == 0.0 { &[][..] } else { &off };
        shape(&ShaperFont::new(&self.shaper), &mut buffer, ShapeOptions::new().features(features))
            .expect("a buffer of text whose direction is guessed can be shaped");
        let font = self.font();
        let outlines = font.outline_glyphs();
        let k = px / self.units_per_em;
        let mut x = from.x;
        let infos = buffer.glyph_infos();
        for (i, (info, pos)) in infos.iter().zip(buffer.glyph_positions()).enumerate() {
            let at = Affine::translate((x + f64::from(pos.x_offset) * k, from.y - f64::from(pos.y_offset) * k));
            if let Some(glyph) = outlines.get(GlyphId::new(info.glyph_id)) {
                let settings = DrawSettings::unhinted(Size::unscaled(), &self.location);
                // A glyph the font has broken is left out, as in Chromium.
                _ = glyph.draw(settings, &mut Pen { at: at * Affine::scale_non_uniform(k, -k), out });
            }
            x += f64::from(pos.x_advance) * k;
            if infos.get(i + 1).is_none_or(|next| next.cluster != info.cluster) {
                x += tracking;
            }
        }
        x
    }
}

struct Pen<'a> {
    at: Affine,
    out: &'a mut BezPath,
}

impl Pen<'_> {
    fn point(&self, x: f32, y: f32) -> Point {
        self.at * Point::new(x.into(), y.into())
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out.move_to(self.point(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.out.line_to(self.point(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.out.quad_to(self.point(cx, cy), self.point(x, y));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.out.curve_to(self.point(ax, ay), self.point(bx, by), self.point(x, y));
    }
    fn close(&mut self) {
        self.out.close_path();
    }
}

/// A line cut where its font changes: a character is the fallback's only where the primary lacks
/// it and the fallback has it.
fn runs<'a>(line: &'a str, faces: &Faces) -> Vec<(&'a str, bool)> {
    let falls = |c: char| faces.fallback.as_ref().is_some_and(|(f, _)| !faces.primary.has(c) && f.has(c));
    let mut runs: Vec<(usize, bool)> = vec![];
    for (i, c) in line.char_indices() {
        if runs.last().is_none_or(|(_, last)| *last != falls(c)) {
            runs.push((i, falls(c)));
        }
    }
    let end = |i: usize| runs.get(i + 1).map_or(line.len(), |next| next.0);
    runs.iter().enumerate().map(|(i, (from, falls))| (&line[*from..end(i)], *falls)).collect()
}

/// The characters of a text neither font has.
pub fn lacking(text: &str, faces: &Faces) -> String {
    let has = |c| faces.primary.has(c) || faces.fallback.as_ref().is_some_and(|(f, _)| f.has(c));
    let mut lacking: Vec<char> = text.chars().filter(|c| !c.is_whitespace() && !c.is_control() && !has(*c)).collect();
    lacking.sort_unstable();
    lacking.dedup();
    lacking.into_iter().collect()
}

/// How a text is set.
pub struct Setting<'a> {
    pub faces: &'a Faces,
    pub px: f64,
    pub tracking: f64,
    /// Of the first line, from its top.
    pub baseline: f64,
    pub line_h: f64,
}

impl Setting<'_> {
    /// The outlines of `text`, its first line's top at `top` and each line's left edge where
    /// `left` puts one so wide.
    pub fn glyphs(&self, text: &str, top: f64, left: impl Fn(f64) -> f64) -> BezPath {
        let mut glyphs = BezPath::new();
        for (i, line) in text.split('\n').enumerate() {
            let y = (top + self.baseline + i as f64 * lu(self.line_h) + 0.5).floor();
            let (mut set, mut x) = (BezPath::new(), 0.0);
            for (run, falls) in runs(line, self.faces) {
                let (face, px) = match &self.faces.fallback {
                    Some((face, scale)) if falls => (face, self.px * scale),
                    _ => (&self.faces.primary, self.px),
                };
                x = face.set(run, px, self.tracking, Point::new(x, y), &mut set);
            }
            glyphs.extend(Affine::translate((left(x), 0.0)) * set);
        }
        glyphs
    }
}

impl Text {
    pub fn set(c: &Canonical, text: &str, font: &Font, faces: &Faces) -> Text {
        let tracking_em = c.style.as_ref().map_or(0.0, |s| s.tracking_em);
        Text::set_with(c, text, font, faces, tracking_em)
    }

    /// Like `set`, with letter spacing in em supplied by the caller (a tracking track can move it).
    pub fn set_with(c: &Canonical, text: &str, font: &Font, faces: &Faces, tracking_em: f64) -> Text {
        let r = Rect::new(0.0, 0.0, c.width, c.height);
        // A text without a style in a font it does not carry is plain text to the page.
        let plain = !faces.named && c.style.is_none();
        let none = TextStyle::default();
        let style = c.style.as_ref().unwrap_or(&none);
        let side = r.width().max(r.height()).max(1.0);
        let line_h = round4(r.height() / if plain { 1 } else { text.split('\n').count() } as f64);
        let largest = if plain { LARGEST_PLAIN } else { LARGEST.0.min((LARGEST.1 * line_h).max(LARGEST.1)) };
        let px = round4(font.size_px.min(largest));
        let tracking = px * tracking_em.clamp(-0.5, 2.0);
        let first = faces.primary.baseline(px, line_h);
        let (dx, dy) = (lu(style.dx.clamp(-side, side)), lu(style.dy.clamp(-side, side)));
        let glyphs = Setting { faces, px, tracking, baseline: first, line_h }.glyphs(text, dy, |_| dx);
        let k = style.shear_deg.clamp(-60.0, 60.0).to_radians().tan();
        let slant = Affine::new([1.0, 0.0, -k, 1.0, k * (dy + first), 0.0]);

        // Keep an 8-digit color's alpha: muted text is translucent, not forced opaque.
        let painted = |c: &str| color(rgba(c).unwrap_or([0, 0, 0, 255]));
        let mut effects: Vec<Painted> = style
            .effects
            .iter()
            .map(|e| Painted {
                kind: e.kind,
                color: painted(&e.color),
                opacity: e.opacity.clamp(0.0, 1.0),
                width: e.width.clamp(0.0, (side / 4.0).min(32.0)),
                offset: (e.dx.clamp(-side.min(256.0), side.min(256.0)), e.dy.clamp(-side.min(256.0), side.min(256.0))),
                blur: e.blur.clamp(0.0, side.min(128.0)),
                blurred: None,
            })
            .collect();
        effects.sort_by_key(|e| e.kind == EffectKind::Stroke);
        // How far past the box the page lets effects show.
        let reach = effects.iter().map(|e| match e.kind {
            EffectKind::Stroke => e.width + 1.0,
            _ => e.offset.0.abs().max(e.offset.1.abs()) + 2.0 * e.blur + 1.0,
        });
        let pad = reach.fold(0.0, f64::max).ceil();
        // Plain text runs out of its box.
        let clip = (!plain).then(|| r.inflate(pad, pad));
        for e in effects.iter_mut().filter(|e| e.kind != EffectKind::Stroke && e.blur > 0.0) {
            let shape = Affine::translate(e.offset) * slant * glyphs.clone();
            let alpha = e.color.split().1 * e.opacity as f32;
            e.blurred = blurred(&shape, clip.unwrap_or(r), e.color.with_alpha(alpha), e.blur / 2.0);
        }
        let fade = style.fade.as_ref().map(|fade| {
            let mut stops: Vec<[f64; 2]> =
                fade.stops.iter().map(|s| [s.offset, s.alpha].map(|v| v.clamp(0.0, 1.0))).collect();
            stops.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
            let (from, to) = ends(fade.angle, r);
            let black = |[at, alpha]: [f64; 2]| (at, AlphaColor::BLACK.with_alpha(alpha as f32));
            paint(peniko::Gradient::new_linear(from, to), stops.into_iter().map(black))
        });
        Text {
            fill: match &style.fill {
                Some(gradient) => gradient.paint(r).into(),
                None => painted(c.color.as_deref().unwrap_or("#000")).into(),
            },
            extent: clip.unwrap_or_else(|| r.union((slant * glyphs.clone()).bounding_box())),
            glyphs,
            slant,
            effects,
            fade,
            clip,
        }
    }

    /// Paints it with its box's corner at `corner` of the context's space.
    pub fn draw(&self, ctx: &mut RenderContext, corner: Point) {
        let before = *ctx.transform();
        let at = before * Affine::translate(corner.to_vec2());
        ctx.set_transform(at);
        let clip = self.clip.map(|r| r.to_path(0.1));
        ctx.push_layer(clip.as_ref(), None, None, None, None);
        for e in &self.effects {
            if let Some((picture, r)) = &e.blurred {
                show(ctx, picture, *r);
                continue;
            }
            ctx.push_layer(None, None, Some(e.opacity as f32), None, None);
            ctx.set_paint(e.color);
            if e.kind == EffectKind::Stroke {
                ctx.set_transform(at * self.slant);
                ctx.set_stroke(Stroke::new(2.0 * e.width).with_join(Join::Miter).with_miter_limit(4.0));
                ctx.stroke_path(&self.glyphs);
            } else {
                ctx.set_transform(at * Affine::translate(e.offset) * self.slant);
            }
            ctx.fill_path(&self.glyphs);
            ctx.pop_layer();
        }
        ctx.set_transform(at * self.slant);
        ctx.set_paint(self.fill.clone());
        ctx.fill_path(&self.glyphs);
        ctx.set_transform(at);
        if let Some(fade) = &self.fade {
            keep(ctx, fade.clone(), self.extent);
        }
        ctx.pop_layer();
        ctx.set_transform(before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fonts;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_line_is_as_high_as_the_page_makes_it() {
        // Text the page has a font for shares its box among its lines. Any other it sets as plain
        // text, each line as high as the box and as large as asked.
        let comp = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp"));
        let mut fonts = Fonts::open(&[comp.join("fonts")]).unwrap();
        let mut height = |family: &str, px: f64| {
            let canonical = json!({"width": 100, "height": 2, "font": {"family_guess": family, "size_px": px}});
            let c: Canonical = serde_json::from_value(canonical).unwrap();
            let font = c.font.as_ref().unwrap();
            let faces = fonts.resolve("e", font, "x\nx", comp, &mut vec![]).unwrap();
            Text::set(&c, "x\nx", font, &faces).glyphs.bounding_box().height()
        };
        let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
        let (named, plain) = (height("Josefin Slab", 4.0), height("sans-serif", 4.0));
        assert!(near(plain - named, 1.0), "{named} {plain}");
        assert!(height("sans-serif", 60.0) > 2.0 * height("Josefin Slab", 60.0));
    }
}
