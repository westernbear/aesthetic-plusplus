//! Text the way Chromium sets it with `text-rendering: geometricPrecision`, plus `/3` rich
//! inline spans, per-unit kinetic typography, typewriter+caret, scramble decoder, numeric
//! counter/odometer, curved path text, and cylindrical slot wheel reels.

use crate::draw::{color, ends, keep, paint, show};
use crate::eval::{ease, lu, round4, sample_path};
use crate::fonts::{Face, Faces};
use crate::picture::{Picture, blurred};
use crate::scene::{
    Canonical, EffectKind, Font, KineticText, KineticUnit, RichText, TextMode, TextStyle, load_path, rgba,
};
use harfrust::{Buffer, Feature, ShapeOptions, ShaperFont, Tag, shape};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::Size;
use skrifa::{GlyphId, MetadataProvider};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Join, Point, Rect, RoundedRect, Shape, Stroke};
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
    pub(crate) fn set(&self, run: &str, px: f64, tracking: f64, from: Point, out: &mut BezPath) -> f64 {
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

    pub fn measure(&self, text: &str) -> (BezPath, f64) {
        let mut set = BezPath::new();
        let mut x = 0.0;
        for (run, falls) in runs(text, self.faces) {
            let (face, px) = match &self.faces.fallback {
                Some((face, scale)) if falls => (face, self.px * scale),
                _ => (&self.faces.primary, self.px),
            };
            x = face.set(run, px, self.tracking, Point::new(x, self.baseline), &mut set);
        }
        (set, x)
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
        let reach = effects.iter().map(|e| match e.kind {
            EffectKind::Stroke => e.width + 1.0,
            _ => e.offset.0.abs().max(e.offset.1.abs()) + 2.0 * e.blur + 1.0,
        });
        let pad = reach.fold(0.0, f64::max).ceil();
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

// --- `/3` Advanced Kinetic Typography Renderer ---

fn mix_col(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t).round().clamp(0.0, 255.0) as u8)
}

fn format_number(val: f64, decimals: u32, comma: bool) -> String {
    let d = decimals.min(6) as usize;
    let formatted = format!("{val:.d$}");
    if !comma {
        return formatted;
    }
    let (int_part, frac_part) = match formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (formatted.as_str(), None),
    };
    let (sign, digits) = match int_part.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", int_part),
    };
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: String = grouped.chars().rev().collect();
    match frac_part {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

fn scramble_string(target: &str, f: f64, start: f64, duration: f64, charset: &str, seed: u64) -> String {
    let chars: Vec<char> = target.chars().collect();
    let pool: Vec<char> =
        if charset.is_empty() { "ABCDEF0123456789".chars().collect() } else { charset.chars().collect() };
    let dur = duration.max(1.0);
    let progress = ((f - start) / dur).clamp(0.0, 1.0);
    let locked = (progress * chars.len() as f64).floor() as usize;
    let frame_step = (f * 0.5).floor() as u64;
    chars
        .iter()
        .enumerate()
        .map(|(i, &ch)| {
            if ch.is_whitespace() || i < locked || progress >= 1.0 {
                ch
            } else {
                let mut h = seed
                    .wrapping_add((i as u64).wrapping_mul(2654435761))
                    .wrapping_add(frame_step.wrapping_mul(1597334677));
                h = (h ^ (h >> 16)).wrapping_mul(0x45d9f3b);
                h ^= h >> 16;
                pool[(h as usize) % pool.len()]
            }
        })
        .collect()
}

/// Frame-dependent parameters for `draw_advanced_text`.
pub(crate) struct AdvancedTextFrame {
    pub corner: Point,
    pub tracking_em: f64,
    pub frame: f64,
    pub fps: f64,
}

/// Draws `/3` rich text, kinetic per-unit text, typewriter, scramble, counter, path text or slot wheel.
pub(crate) fn draw_advanced_text(
    ctx: &mut RenderContext,
    c: &Canonical,
    font: &Font,
    faces: &Faces,
    state: AdvancedTextFrame,
) {
    let AdvancedTextFrame { corner, tracking_em, frame: f, fps } = state;
    let before = *ctx.transform();
    let at = before * Affine::translate(corner.to_vec2());
    ctx.set_transform(at);
    let base_col = rgba(c.color.as_deref().unwrap_or("#ffffff")).unwrap_or([255, 255, 255, 255]);
    let px = font.size_px.clamp(4.0, LARGEST.0);
    let tracking = px * tracking_em.clamp(-0.5, 2.0);
    let (baseline, line_h) = faces.primary.plain_line(px);

    if let Some(mode) = &c.text_mode {
        match mode {
            TextMode::Typewriter { start_frame, cps, caret, caret_color, placeholder } => {
                let full = c.text_at(f);
                let elapsed = ((f - start_frame) / fps.max(1.0)).max(0.0);
                let shown_n = (elapsed * cps.max(0.1)).floor() as usize;
                let shown: String = full.chars().take(shown_n).collect();
                let setting = Setting { faces, px, tracking, baseline, line_h };
                let (glyphs, adv) = setting.measure(&shown);
                let top = ((c.height - line_h) * 0.5).max(0.0);
                ctx.set_transform(at * Affine::translate((0.0, top)));
                ctx.set_paint(color(base_col));
                ctx.fill_path(&glyphs);
                if let Some(ph) = placeholder
                    && !ph.is_empty()
                {
                    let (ph_glyphs, _) = setting.measure(ph);
                    let clip_r = Rect::new(adv + 2.0, 0.0, c.width.max(adv + 2.0), c.height);
                    if clip_r.width() > 0.0 {
                        ctx.push_clip_layer(&clip_r.to_path(0.1));
                        ctx.set_paint(color([base_col[0], base_col[1], base_col[2], 95]));
                        ctx.fill_path(&ph_glyphs);
                        ctx.pop_layer();
                    }
                }
                if *caret {
                    let blink = ((f / (fps * 0.4).max(1.0)).floor() as i64) % 2 == 0 || shown_n < full.chars().count();
                    if blink {
                        let cc = rgba(caret_color).unwrap_or([91, 108, 255, 255]);
                        let caret_r =
                            Rect::new(adv + 2.0, top + 2.0, adv + 2.0 + (px * 0.08).max(2.0), top + line_h - 2.0);
                        ctx.set_transform(at);
                        ctx.set_paint(color(cc));
                        ctx.fill_path(&RoundedRect::from_rect(caret_r, 1.5).to_path(0.05));
                    }
                }
                ctx.set_transform(before);
                return;
            }
            TextMode::Scramble { start_frame, duration_frames, charset, seed } => {
                let text = scramble_string(c.text_at(f), f, *start_frame, *duration_frames, charset, *seed);
                let setting = Setting { faces, px, tracking, baseline, line_h };
                let top = ((c.height - line_h) * 0.5).max(0.0);
                let glyphs = setting.glyphs(&text, top, |_| 0.0);
                ctx.set_paint(color(base_col));
                ctx.fill_path(&glyphs);
                ctx.set_transform(before);
                return;
            }
            TextMode::Counter {
                start_frame,
                duration_frames,
                from_val,
                to_val,
                decimals,
                prefix,
                suffix,
                comma,
                odometer,
                ease: ez,
            } => {
                let u = ((f - start_frame) / duration_frames.max(1.0)).clamp(0.0, 1.0);
                let p = ez.map_or(u, |e| ease(e, u));
                let val = from_val + (to_val - from_val) * p;
                let text = format!("{prefix}{}{suffix}", format_number(val, *decimals, *comma));
                let setting = Setting { faces, px, tracking, baseline, line_h };
                let top = ((c.height - line_h) * 0.5).max(0.0);
                if *odometer {
                    let clip = Rect::new(0.0, top, c.width, top + line_h).to_path(0.05);
                    ctx.push_clip_layer(&clip);
                    let frac = val.fract().abs();
                    let mut x = 0.0;
                    for ch in text.chars() {
                        let s = ch.to_string();
                        let (g, w) = setting.measure(&s);
                        let dy =
                            if ch.is_ascii_digit() && u > 0.0 && u < 1.0 { (frac - 0.5) * line_h * 0.35 } else { 0.0 };
                        ctx.set_transform(at * Affine::translate((x, top + dy)));
                        ctx.set_paint(color(base_col));
                        ctx.fill_path(&g);
                        x += w;
                    }
                    ctx.set_transform(at);
                    ctx.pop_layer();
                } else {
                    let glyphs = setting.glyphs(&text, top, |_| 0.0);
                    ctx.set_paint(color(base_col));
                    ctx.fill_path(&glyphs);
                }
                ctx.set_transform(before);
                return;
            }
            TextMode::PathText { d, view_box, offset } => {
                if let Ok((path, _)) = load_path(d, *view_box) {
                    let [vx, vy, vw, vh] = *view_box;
                    let map = Affine::scale_non_uniform(c.width / vw.max(1e-4), c.height / vh.max(1e-4))
                        * Affine::translate((-vx, -vy));
                    let text = c.text_at(f);
                    let chars: Vec<char> = text.chars().collect();
                    let base_off = offset.as_ref().map_or(0.0, |t| t.at(f));
                    let setting = Setting { faces, px, tracking, baseline, line_h };
                    let mut total_w = 0.0;
                    let mut measured = Vec::with_capacity(chars.len());
                    for ch in &chars {
                        let s = ch.to_string();
                        let (g, w) = setting.measure(&s);
                        measured.push((g, w, total_w));
                        total_w += w;
                    }
                    let span = total_w.max(c.width).max(1.0);
                    for (g, w, x_off) in measured {
                        let u = (base_off + (x_off + w * 0.5) / span).clamp(0.0, 1.0);
                        if let Some((pt, angle)) = sample_path(&path, u) {
                            let mp = map * pt;
                            ctx.set_transform(
                                at * Affine::translate((mp.x, mp.y))
                                    * Affine::rotate(angle.to_radians())
                                    * Affine::translate((-w * 0.5, -baseline)),
                            );
                            ctx.set_paint(color(base_col));
                            ctx.fill_path(&g);
                        }
                    }
                }
                ctx.set_transform(before);
                return;
            }
            TextMode::SlotWheel { items, active_index, item_height, accent_color } => {
                let idx = active_index.at(f);
                let cy = c.height * 0.5;
                let ih = item_height.max(12.0);
                let clip = Rect::new(0.0, 0.0, c.width, c.height).to_path(0.05);
                ctx.push_clip_layer(&clip);
                let setting = Setting { faces, px, tracking, baseline, line_h };
                let accent = accent_color.as_deref().and_then(rgba).unwrap_or(base_col);
                for (i, item) in items.iter().enumerate() {
                    let dist = i as f64 - idx;
                    if dist.abs() > 3.5 {
                        continue;
                    }
                    let y = cy + dist * ih;
                    let scale = (1.0 - dist.abs() * 0.14).clamp(0.5, 1.0);
                    let alpha = (1.0 - (dist.abs() / 2.6)).clamp(0.0, 1.0).powf(1.4);
                    if alpha <= 0.01 {
                        continue;
                    }
                    let (g, w) = setting.measure(item);
                    let col = if dist.abs() < 0.5 {
                        mix_col(accent, base_col, (dist.abs() * 2.0).clamp(0.0, 1.0))
                    } else {
                        base_col
                    };
                    let final_c = [col[0], col[1], col[2], (f64::from(col[3]) * alpha).round().clamp(0.0, 255.0) as u8];
                    ctx.set_transform(
                        at * Affine::translate((c.width * 0.5, y))
                            * Affine::scale_non_uniform(scale, scale)
                            * Affine::translate((-w * 0.5, -line_h * 0.5)),
                    );
                    ctx.set_paint(color(final_c));
                    ctx.fill_path(&g);
                }
                ctx.set_transform(at);
                ctx.pop_layer();
                ctx.set_transform(before);
                return;
            }
        }
    }

    if let Some(rich) = &c.rich_text {
        draw_rich_text(ctx, rich, faces, px, tracking, base_col, c.width, c.height, at, f);
        ctx.set_transform(before);
        return;
    }

    if let Some(kin) = &c.kinetic {
        draw_kinetic_text(ctx, c.text_at(f), kin, faces, px, tracking, base_col, c.width, c.height, at, f);
        ctx.set_transform(before);
        return;
    }

    let fallback = Text::set_with(c, c.text_at(f), font, faces, tracking_em);
    ctx.set_transform(before);
    fallback.draw(ctx, corner);
}

enum RichItem {
    Inline {
        width: f64,
        height: f64,
        color: [u8; 4],
        radius: f64,
        gap_after: f64,
    },
    Text {
        glyphs: BezPath,
        adv: f64,
        lh: f64,
        color: [u8; 4],
        highlight_color: Option<[u8; 4]>,
        highlight_progress: f64,
        pill_bg: Option<[u8; 4]>,
        pill_radius: f64,
        pill_pad: f64,
    },
}

impl RichItem {
    fn footprint(&self) -> f64 {
        match self {
            RichItem::Inline { width, gap_after, .. } => width + gap_after,
            RichItem::Text { adv, pill_pad, .. } => adv + 2.0 * pill_pad,
        }
    }
}

/// Splits a line fragment into alternating non-whitespace word runs and whitespace runs.
fn split_words(s: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0usize;
    let mut in_ws: Option<bool> = None;
    for (idx, ch) in s.char_indices() {
        let ws = ch.is_whitespace();
        if in_ws.is_some_and(|prev| prev != ws) {
            out.push(&s[start..idx]);
            start = idx;
        }
        in_ws = Some(ws);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_rich_text(
    ctx: &mut RenderContext,
    rich: &RichText,
    faces: &Faces,
    base_px: f64,
    tracking: f64,
    base_col: [u8; 4],
    box_w: f64,
    _box_h: f64,
    at: Affine,
    f: f64,
) {
    let line_h = base_px * rich.line_height.clamp(0.8, 3.0);
    let mut lines: Vec<(Vec<RichItem>, f64)> = vec![];
    let mut cur_line: Vec<RichItem> = vec![];
    let mut line_w = 0.0;

    let flush_line = |lines: &mut Vec<(Vec<RichItem>, f64)>, cur_line: &mut Vec<RichItem>, line_w: &mut f64| {
        lines.push((std::mem::take(cur_line), *line_w));
        *line_w = 0.0;
    };

    for span in &rich.spans {
        if let Some(iw) = &span.inline_width {
            let w = iw.at(f).max(0.0);
            let h = if span.inline_height > 0.0 { span.inline_height } else { base_px * 0.9 };
            if w > 0.5 {
                let gap = base_px * 0.25;
                if line_w + w > box_w && line_w > 0.0 {
                    flush_line(&mut lines, &mut cur_line, &mut line_w);
                }
                let c = span.inline_color.as_deref().and_then(rgba).unwrap_or([91, 108, 255, 255]);
                let item = RichItem::Inline {
                    width: w,
                    height: h,
                    color: c,
                    radius: span.pill_radius.max(4.0),
                    gap_after: gap,
                };
                line_w += item.footprint();
                cur_line.push(item);
            }
            continue;
        }

        let spx = span.size_px.unwrap_or(base_px).clamp(4.0, LARGEST.0);
        let (baseline, lh) = faces.primary.plain_line(spx);
        let setting = Setting { faces, px: spx, tracking, baseline, line_h: lh };
        let col = span.color.as_deref().and_then(rgba).unwrap_or(base_col);
        let hl_col = span.highlight_color.as_deref().and_then(rgba);
        let hl_prog = span.highlight_progress.as_ref().map_or(1.0, |t| t.at(f)).clamp(0.0, 1.0);
        let pill_bg = span.pill_bg.as_deref().and_then(rgba);
        let pill_pad = if pill_bg.is_some() { 6.0 } else { 0.0 };
        let pill_radius = span.pill_radius.max(4.0);

        let push_run = |run_text: &str, cur_line: &mut Vec<RichItem>, line_w: &mut f64| {
            if run_text.is_empty() {
                return;
            }
            let (glyphs, adv) = setting.measure(run_text);
            let item = RichItem::Text {
                glyphs,
                adv,
                lh,
                color: col,
                highlight_color: hl_col,
                highlight_progress: hl_prog,
                pill_bg,
                pill_radius,
                pill_pad,
            };
            *line_w += item.footprint();
            cur_line.push(item);
        };

        for (li, part) in span.text.split('\n').enumerate() {
            if li > 0 {
                flush_line(&mut lines, &mut cur_line, &mut line_w);
            }
            let mut run = String::new();
            let mut wrapped_here = false;
            for tok in split_words(part) {
                let is_ws = tok.chars().all(char::is_whitespace);
                if wrapped_here && is_ws && cur_line.is_empty() && run.is_empty() {
                    continue;
                }
                let mut candidate = run.clone();
                candidate.push_str(tok);
                let (_, cand_adv) = setting.measure(&candidate);
                let cand_w = cand_adv + 2.0 * pill_pad;
                if line_w + cand_w > box_w && (!cur_line.is_empty() || !run.is_empty()) {
                    let trimmed = run.trim_end();
                    push_run(trimmed, &mut cur_line, &mut line_w);
                    run.clear();
                    flush_line(&mut lines, &mut cur_line, &mut line_w);
                    wrapped_here = true;
                    if !is_ws {
                        run.push_str(tok);
                    }
                } else {
                    run.push_str(tok);
                    wrapped_here = false;
                }
            }
            push_run(&run, &mut cur_line, &mut line_w);
        }
    }
    if !cur_line.is_empty() {
        flush_line(&mut lines, &mut cur_line, &mut line_w);
    }

    for (line_idx, (items, lw)) in lines.into_iter().enumerate() {
        let y = line_idx as f64 * line_h;
        let mut x = match rich.align.as_str() {
            "center" => ((box_w - lw) * 0.5).max(0.0),
            "right" | "end" => (box_w - lw).max(0.0),
            _ => 0.0,
        };
        for item in items {
            match item {
                RichItem::Inline { width, height, color: c, radius, gap_after } => {
                    let rect = Rect::new(x, y + (line_h - height) * 0.5, x + width, y + (line_h + height) * 0.5);
                    ctx.set_transform(at);
                    ctx.set_paint(color(c));
                    ctx.fill_path(&RoundedRect::from_rect(rect, radius).to_path(0.05));
                    x += width + gap_after;
                }
                RichItem::Text {
                    glyphs,
                    adv,
                    lh,
                    color: col,
                    highlight_color,
                    highlight_progress,
                    pill_bg,
                    pill_radius,
                    pill_pad,
                } => {
                    let total_w = adv + 2.0 * pill_pad;
                    let text_y = y + (line_h - lh).max(0.0) * 0.5;
                    if let Some(hc) = highlight_color
                        && highlight_progress > 0.0
                    {
                        let hr = Rect::new(x, text_y + 2.0, x + total_w * highlight_progress, text_y + lh + 2.0);
                        ctx.set_transform(at);
                        ctx.set_paint(color(hc));
                        ctx.fill_path(&RoundedRect::from_rect(hr, 4.0).to_path(0.05));
                    }
                    if let Some(bg) = pill_bg {
                        let pr = Rect::new(x, text_y - 2.0, x + total_w, text_y + lh + 2.0);
                        ctx.set_transform(at);
                        ctx.set_paint(color(bg));
                        ctx.fill_path(&RoundedRect::from_rect(pr, pill_radius).to_path(0.05));
                    }
                    ctx.set_transform(at * Affine::translate((x + pill_pad, text_y)));
                    ctx.set_paint(color(col));
                    ctx.fill_path(&glyphs);
                    x += total_w;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_kinetic_text(
    ctx: &mut RenderContext,
    text: &str,
    kin: &KineticText,
    faces: &Faces,
    px: f64,
    tracking: f64,
    base_col: [u8; 4],
    _box_w: f64,
    box_h: f64,
    at: Affine,
    f: f64,
) {
    let (baseline, line_h) = faces.primary.plain_line(px);
    let setting = Setting { faces, px, tracking, baseline, line_h };
    let from_c = kin.from_color.as_deref().and_then(rgba).unwrap_or(base_col);
    let to_c = kin.to_color.as_deref().and_then(rgba).unwrap_or(base_col);

    // Split text into units with their (x, y) placement.
    let lines: Vec<&str> = text.split('\n').collect();
    let total_h = lines.len() as f64 * line_h;
    let start_y = ((box_h - total_h) * 0.5).max(0.0);
    let mut unit_idx = 0usize;

    for (li, line) in lines.iter().enumerate() {
        let y = start_y + li as f64 * line_h;
        let tokens: Vec<String> = match kin.unit {
            KineticUnit::Line => vec![(*line).to_string()],
            KineticUnit::Word => {
                let mut v = vec![];
                let mut cur = String::new();
                for ch in line.chars() {
                    if ch.is_whitespace() {
                        if !cur.is_empty() {
                            v.push(std::mem::take(&mut cur));
                        }
                        v.push(ch.to_string());
                    } else {
                        cur.push(ch);
                    }
                }
                if !cur.is_empty() {
                    v.push(cur);
                }
                v
            }
            KineticUnit::Char => line.chars().map(|ch| ch.to_string()).collect(),
        };

        let mut x = 0.0;
        for tok in tokens {
            let (glyphs, adv) = setting.measure(&tok);
            if tok.trim().is_empty() {
                x += adv;
                continue;
            }
            let t0 = kin.start_frame + unit_idx as f64 * kin.stagger_frames;
            let raw = ((f - t0) / kin.duration_frames.max(1.0)).clamp(0.0, 1.0);
            let p = kin.ease.map_or(raw, |e| ease(e, raw));
            unit_idx += 1;

            let opacity = (kin.from_opacity + (1.0 - kin.from_opacity) * p).clamp(0.0, 1.0);
            if opacity <= 0.005 {
                x += adv;
                continue;
            }
            let dx = kin.from_x * (1.0 - p);
            let dy = kin.from_y * (1.0 - p);
            let sc = (kin.from_scale + (1.0 - kin.from_scale) * p).max(0.01);
            let rot = kin.from_rot * (1.0 - p);
            let blur_r = (kin.from_blur * (1.0 - p)).max(0.0);
            let mut col = mix_col(from_c, to_c, p);
            col[3] = (f64::from(col[3]) * opacity).round().clamp(0.0, 255.0) as u8;

            let pivot = Point::new(x + adv * 0.5, y + line_h * 0.5);
            let unit_xf = at
                * Affine::translate((pivot.x + dx, pivot.y + dy))
                * Affine::rotate(rot.to_radians())
                * Affine::scale(sc)
                * Affine::translate((-adv * 0.5, -line_h * 0.5));

            if blur_r > 0.4 {
                let clip = glyphs.bounding_box().inflate(blur_r * 2.0 + 4.0, blur_r * 2.0 + 4.0);
                if let Some((pic, rect)) = blurred(&glyphs, clip, color(col), blur_r / 2.0) {
                    ctx.set_transform(unit_xf);
                    show(ctx, &pic, rect);
                }
            } else {
                ctx.set_transform(unit_xf);
                ctx.set_paint(color(col));
                ctx.fill_path(&glyphs);
            }
            x += adv;
        }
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

    #[test]
    fn counter_and_scramble_format_deterministically() {
        assert_eq!(format_number(12345.67, 1, true), "12,345.7");
        assert_eq!(scramble_string("HELLO", 30.0, 0.0, 20.0, "XYZ", 1), "HELLO");
        assert_eq!(scramble_string("HELLO", 0.0, 0.0, 20.0, "X", 1), "XXXXX");
    }
}
