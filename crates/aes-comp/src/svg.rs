//! `Kind::Svg`: SVG path data parsed once, then filled and stroked by `vello_cpu`.
//! Supports `/2` animated trim-path dashes and `/3` path morphing, gradient fills/strokes,
//! and tapered strokes.

use crate::draw::{SHADOW_BLUR_LIMIT, SHADOW_LIMIT, color, shadow_color, show};
use crate::eval::{ease, sample_path};
use crate::picture::{self, Picture};
use crate::scene::{Element, Gradient, LineCap, LineJoin, MAX_DASHES, Svg, Track, load_path, rgba};
use vello_cpu::color::PremulRgba8;
use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Rect, Shape, Stroke, Vec2};
use vello_cpu::peniko::Fill;
use vello_cpu::{Pixmap, RenderContext, Resources};

const MORPH_SAMPLES: usize = 64;

/// The paths of an SVG element, parsed once when the stage opens.
pub(crate) struct SvgLook {
    view_box: [f64; 4],
    paths: Vec<ParsedPath>,
}

struct MorphTarget {
    t: f64,
    points: Vec<Point>,
    closed: bool,
    ease: Option<[f64; 4]>,
}

struct ParsedPath {
    path: BezPath,
    length: f64,
    fill: Option<[u8; 4]>,
    fill_gradient: Option<Gradient>,
    stroke: Option<[u8; 4]>,
    stroke_gradient: Option<Gradient>,
    stroke_width: f64,
    cap: Cap,
    join: Join,
    opacity: f64,
    dashes: Option<Vec<f64>>,
    dash_offset: Option<Track>,
    morphs: Vec<MorphTarget>,
    taper_start: f64,
    taper_end: f64,
}

fn paint_color(color: &Option<String>) -> Result<Option<[u8; 4]>, String> {
    match color.as_deref() {
        None | Some("none") => Ok(None),
        Some(text) => rgba(text).map(Some).ok_or_else(|| format!("{text:?} is not a hex color like #5b6cff")),
    }
}

fn resample_path(path: &BezPath, n: usize) -> (Vec<Point>, bool) {
    let closed = path.elements().iter().any(|e| matches!(e, PathEl::ClosePath));
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let u = if n <= 1 { 0.0 } else { i as f64 / (n - 1) as f64 };
        if let Some((pt, _)) = sample_path(path, u) {
            pts.push(pt);
        }
    }
    if pts.is_empty() {
        pts.push(Point::ZERO);
    }
    (pts, closed)
}

fn points_to_path(pts: &[Point], closed: bool) -> BezPath {
    let mut p = BezPath::new();
    for (i, pt) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(*pt);
        } else {
            p.line_to(*pt);
        }
    }
    if closed {
        p.close_path();
    }
    p
}

impl SvgLook {
    /// Parses every path once; nothing is parsed again while drawing frames.
    pub(crate) fn open(svg: &Svg) -> Result<SvgLook, String> {
        let [vx, vy, vw, vh] = svg.view_box;
        if !svg.view_box.iter().all(|v| v.is_finite()) || vw <= 0.0 || vh <= 0.0 {
            return Err(format!("view box {:?} needs finite numbers with width and height over 0", svg.view_box));
        }
        let mut paths = Vec::with_capacity(svg.paths.len());
        for p in &svg.paths {
            let (path, length) = load_path(&p.d, svg.view_box)?;
            let fill = paint_color(&p.fill)?;
            let stroke = paint_color(&p.stroke)?;
            if !p.stroke_width.is_finite() || p.stroke_width < 0.0 {
                return Err(format!("stroke width {} is not a finite number 0 or more", p.stroke_width));
            }
            if !p.opacity.is_finite() {
                return Err(format!("opacity {} is not finite", p.opacity));
            }
            let dashes = match &p.dash {
                None => None,
                Some(dash) => Some(dash.resolved(length)?.0),
            };
            let cap = match p.line_cap {
                LineCap::Butt => Cap::Butt,
                LineCap::Round => Cap::Round,
                LineCap::Square => Cap::Square,
            };
            let join = match p.line_join {
                LineJoin::Miter => Join::Miter,
                LineJoin::Round => Join::Round,
                LineJoin::Bevel => Join::Bevel,
            };
            let mut morphs = vec![];
            if !p.morph_keys.is_empty() {
                let (base_pts, base_closed) = resample_path(&path, MORPH_SAMPLES);
                morphs.push(MorphTarget { t: 0.0, points: base_pts, closed: base_closed, ease: None });
                for mk in &p.morph_keys {
                    let (mp, _) = load_path(&mk.d, svg.view_box)?;
                    let (pts, closed) = resample_path(&mp, MORPH_SAMPLES);
                    if let Some(prev) = morphs.last_mut()
                        && (prev.t - mk.t).abs() < 1e-9
                    {
                        prev.points = pts;
                        prev.closed = closed;
                        prev.ease = mk.ease;
                    } else {
                        morphs.push(MorphTarget { t: mk.t, points: pts, closed, ease: mk.ease });
                    }
                }
                morphs.sort_by(|a, b| a.t.total_cmp(&b.t));
            }
            paths.push(ParsedPath {
                path,
                length,
                fill,
                fill_gradient: p.fill_gradient.clone(),
                stroke,
                stroke_gradient: p.stroke_gradient.clone(),
                stroke_width: p.stroke_width,
                cap,
                join,
                opacity: p.opacity,
                dashes,
                dash_offset: p.dash.as_ref().and_then(|d| d.offset.clone()),
                morphs,
                taper_start: p.taper_start.clamp(0.0, 1.0),
                taper_end: p.taper_end.clamp(0.0, 1.0),
            });
        }
        Ok(SvgLook { view_box: [vx, vy, vw, vh], paths })
    }

    /// Maps the view box into a canonical box of `width` by `height`, its top-left at the origin.
    fn map(&self, width: f64, height: f64) -> Affine {
        let [vx, vy, vw, vh] = self.view_box;
        Affine::scale_non_uniform(width / vw, height / vh) * Affine::translate((-vx, -vy))
    }

    pub(crate) fn draw(&self, ctx: &mut RenderContext, box_size: (f64, f64), base_at: Affine, f: f64) {
        let vb = Rect::new(
            self.view_box[0],
            self.view_box[1],
            self.view_box[0] + self.view_box[2],
            self.view_box[1] + self.view_box[3],
        );
        ctx.set_transform(base_at * self.map(box_size.0, box_size.1));
        for path in &self.paths {
            path.paint(ctx, vb, f, false);
        }
    }

    /// Outer shadows shaped by the SVG's own fill and stroke, blurred and painted behind it.
    pub(crate) fn outer_shadows(&self, ctx: &mut RenderContext, e: &Element, r: Rect, f: f64) {
        let (w, h) = (r.width(), r.height());
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let vb = Rect::new(
            self.view_box[0],
            self.view_box[1],
            self.view_box[0] + self.view_box[2],
            self.view_box[1] + self.view_box[3],
        );
        let map = self.map(w, h);
        let scale = (w / self.view_box[2]).abs().max((h / self.view_box[3]).abs());
        let mut geometry: Option<Rect> = None;
        for path in &self.paths {
            let Some(b) = path.bounds(map, scale, f) else { continue };
            geometry = Some(match geometry {
                Some(all) => all.union(b),
                None => b,
            });
        }
        let Some(geometry) = geometry else { return };
        let ctx_transform = *ctx.transform();
        let target = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
        for s in e.shadow.iter().filter(|s| !s.inset) {
            let Some(shadow) = shadow_color(s) else { continue };
            let dx = s.dx.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let dy = s.dy.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let blur = s.blur.clamp(0.0, SHADOW_BLUR_LIMIT);
            let deviation = blur / 2.0;
            let reach = picture::blur_reach(deviation) + 1.0;
            let mut area = geometry.inflate(reach, reach);
            let to_target = ctx_transform * Affine::translate(Vec2::new(r.x0 + dx, r.y0 + dy));
            if let Some(visible) = visible_in(to_target, target, reach) {
                area = area.intersect(visible);
            }
            if area.width() <= 0.0 || area.height() <= 0.0 {
                continue;
            }
            let x0 = area.x0.floor();
            let y0 = area.y0.floor();
            let x1 = area.x1.ceil();
            let y1 = area.y1.ceil();
            let Some((cw, ch)) = picture::blur_size(x1 - x0, y1 - y0) else { continue };
            let mut off = RenderContext::new(cw, ch);
            off.set_transform(Affine::translate((-x0, -y0)) * map);
            for path in &self.paths {
                path.paint(&mut off, vb, f, true);
            }
            off.flush();
            let mut mask = Pixmap::new(cw, ch);
            off.render(&mut mask, &mut Resources::new());
            let full = shadow.to_rgba8();
            let shadow_alpha = f64::from(full.a) / 255.0;
            for pixel in mask.data_mut() {
                let alpha = (f64::from(pixel.a) * shadow_alpha).round().clamp(0.0, 255.0) as u8;
                let channel = |c: u8| (f64::from(c) * f64::from(alpha) / 255.0).round().clamp(0.0, 255.0) as u8;
                *pixel = PremulRgba8 { r: channel(full.r), g: channel(full.g), b: channel(full.b), a: alpha };
            }
            let soft = picture::blur_picture(&Picture::new(mask), deviation);
            let out = Rect::new(r.x0 + x0 + dx, r.y0 + y0 + dy, r.x0 + x1 + dx, r.y0 + y1 + dy);
            show(ctx, &soft, out);
        }
    }
}

/// The box rectangle that can map through `to_target` into `target`, widened by `pad` box units.
fn visible_in(to_target: Affine, target: Rect, pad: f64) -> Option<Rect> {
    let det = to_target.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let back = to_target.inverse();
    let corners = [
        back * Point::new(target.x0, target.y0),
        back * Point::new(target.x1, target.y0),
        back * Point::new(target.x1, target.y1),
        back * Point::new(target.x0, target.y1),
    ];
    if corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return None;
    }
    let xs = corners.map(|p| p.x);
    let ys = corners.map(|p| p.y);
    let bbox = Rect::new(
        xs.iter().cloned().fold(f64::INFINITY, f64::min),
        ys.iter().cloned().fold(f64::INFINITY, f64::min),
        xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    );
    Some(bbox.inflate(pad, pad))
}

impl ParsedPath {
    fn path_at(&self, f: f64) -> std::borrow::Cow<'_, BezPath> {
        if self.morphs.len() < 2 {
            return std::borrow::Cow::Borrowed(&self.path);
        }
        let next = self.morphs.partition_point(|m| m.t <= f);
        if next == 0 {
            return std::borrow::Cow::Owned(points_to_path(&self.morphs[0].points, self.morphs[0].closed));
        }
        let a = &self.morphs[next - 1];
        let Some(b) = self.morphs.get(next) else {
            return std::borrow::Cow::Owned(points_to_path(&a.points, a.closed));
        };
        let u = ((f - a.t) / (b.t - a.t).max(1e-9)).clamp(0.0, 1.0);
        let t = a.ease.map_or(u, |e| ease(e, u));
        let pts: Vec<Point> = a
            .points
            .iter()
            .zip(&b.points)
            .map(|(p, q)| Point::new(p.x + (q.x - p.x) * t, p.y + (q.y - p.y) * t))
            .collect();
        std::borrow::Cow::Owned(points_to_path(&pts, a.closed || b.closed))
    }

    /// Paints this path's fill and then its stroke. `white` draws the silhouette a shadow casts.
    fn paint(&self, ctx: &mut RenderContext, vb: Rect, f: f64, white: bool) {
        let opacity = self.opacity.clamp(0.0, 1.0);
        let path = self.path_at(f);
        let tone = |[r, g, b, a]: [u8; 4]| {
            let alpha = (f64::from(a) * opacity).round().clamp(0.0, 255.0) as u8;
            if white { [255, 255, 255, alpha] } else { [r, g, b, alpha] }
        };
        if let Some(grad) = &self.fill_gradient {
            if white {
                let alpha = (255.0 * opacity).round().clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    ctx.set_paint(color([255, 255, 255, alpha]));
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.fill_path(&path);
                }
            } else {
                ctx.push_opacity_layer(opacity as f32);
                ctx.set_paint(grad.paint(vb));
                ctx.set_fill_rule(Fill::NonZero);
                ctx.fill_path(&path);
                ctx.pop_layer();
            }
        } else if let Some(fill) = self.fill {
            let rgba = tone(fill);
            if rgba[3] > 0 {
                ctx.set_paint(color(rgba));
                ctx.set_fill_rule(Fill::NonZero);
                ctx.fill_path(&path);
            }
        }
        if self.stroke_width > 0.0 && (self.stroke.is_some() || self.stroke_gradient.is_some()) {
            if (self.taper_start > 0.0 || self.taper_end > 0.0) && self.dashes.is_none() {
                self.paint_tapered(ctx, vb, &path, opacity, white);
                return;
            }
            let mut style = Stroke::new(self.stroke_width).with_caps(self.cap).with_join(self.join);
            if let Some(dashes) = &self.dashes {
                let period: f64 = dashes.iter().sum();
                if period.is_finite() && period > 0.0 && self.length / period <= MAX_DASHES {
                    let offset = self.dash_offset.as_ref().map_or(0.0, |t| t.at(f));
                    style = style.with_dashes(offset, dashes.iter());
                }
            }
            ctx.set_stroke(style);
            if let Some(grad) = &self.stroke_gradient {
                if white {
                    let alpha = (255.0 * opacity).round().clamp(0.0, 255.0) as u8;
                    if alpha > 0 {
                        ctx.set_paint(color([255, 255, 255, alpha]));
                        ctx.stroke_path(&path);
                    }
                } else {
                    ctx.push_opacity_layer(opacity as f32);
                    ctx.set_paint(grad.paint(vb));
                    ctx.stroke_path(&path);
                    ctx.pop_layer();
                }
            } else if let Some(stroke) = self.stroke {
                let rgba = tone(stroke);
                if rgba[3] > 0 {
                    ctx.set_paint(color(rgba));
                    ctx.stroke_path(&path);
                }
            }
        }
    }

    fn paint_tapered(&self, ctx: &mut RenderContext, vb: Rect, path: &BezPath, opacity: f64, white: bool) {
        let steps = 40usize;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let u = i as f64 / steps as f64;
            if let Some((pt, _)) = sample_path(path, u) {
                pts.push((pt, u));
            }
        }
        let pushed_grad = if let Some(grad) = &self.stroke_gradient {
            if white {
                let a = (255.0 * opacity).round().clamp(0.0, 255.0) as u8;
                ctx.set_paint(color([255, 255, 255, a]));
                false
            } else {
                ctx.push_opacity_layer(opacity as f32);
                ctx.set_paint(grad.paint(vb));
                true
            }
        } else if let Some(stroke) = self.stroke {
            let a = (f64::from(stroke[3]) * opacity).round().clamp(0.0, 255.0) as u8;
            let c = if white { [255, 255, 255, a] } else { [stroke[0], stroke[1], stroke[2], a] };
            ctx.set_paint(color(c));
            false
        } else {
            return;
        };
        for seg in pts.windows(2) {
            let ((p0, u0), (p1, u1)) = (seg[0], seg[1]);
            let um = 0.5 * (u0 + u1);
            let s_fac = if self.taper_start > 0.0 { (um / self.taper_start).clamp(0.0, 1.0) } else { 1.0 };
            let e_fac = if self.taper_end > 0.0 { ((1.0 - um) / self.taper_end).clamp(0.0, 1.0) } else { 1.0 };
            let w = (self.stroke_width * s_fac.min(e_fac)).max(0.1);
            let mut line = BezPath::new();
            line.move_to(p0);
            line.line_to(p1);
            ctx.set_stroke(Stroke::new(w).with_caps(Cap::Round));
            ctx.stroke_path(&line);
        }
        if pushed_grad {
            ctx.pop_layer();
        }
    }

    /// The path's box after `map`, with room for its stroke.
    fn bounds(&self, map: Affine, scale: f64, f: f64) -> Option<Rect> {
        let path = self.path_at(f);
        if path.elements().is_empty() {
            return None;
        }
        let b = path.bounding_box();
        let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| {
            let p = map * Point::new(x, y);
            [p.x, p.y]
        });
        let xs = corners.map(|p| p[0]);
        let ys = corners.map(|p| p[1]);
        let min_x = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().cloned().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        if ![min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite()) {
            return None;
        }
        let pad = if (self.stroke.is_some() || self.stroke_gradient.is_some()) && self.stroke_width > 0.0 {
            self.stroke_width * 2.0 * scale + 2.0
        } else {
            2.0
        };
        Some(Rect::new(min_x, min_y, max_x, max_y).inflate(pad, pad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn look(path: serde_json::Value) -> SvgLook {
        let svg: Svg = serde_json::from_value(json!({"view_box": [0, 0, 24, 24], "paths": [path]})).unwrap();
        SvgLook::open(&svg).unwrap()
    }

    #[test]
    fn a_tiny_dash_that_would_make_too_many_dashes_is_refused() {
        for dash in [json!({"len": 1e-300}), json!({"pattern": [1e-300, 0.0]}), json!({"len": 0.0001})] {
            let svg: Svg = serde_json::from_value(json!({
                "view_box": [0, 0, 24, 24], "paths": [{"d": "M0 0L10 0", "stroke": "#fff", "dash": dash}]
            }))
            .unwrap();
            assert!(SvgLook::open(&svg).is_err(), "dash {dash} is refused before stroking");
        }
    }

    #[test]
    fn one_dash_length_means_len_on_len_off() {
        assert_eq!(look(json!({"d": "M0 0L10 0", "dash": {"len": 10.0}})).paths[0].dashes, Some(vec![10.0, 10.0]));
        assert_eq!(
            look(json!({"d": "M0 0L10 0", "dash": {"len": 6.0, "gap": 3.0}})).paths[0].dashes,
            Some(vec![6.0, 3.0])
        );
        assert_eq!(
            look(json!({"d": "M0 0L10 0", "dash": {"len": 1.0, "pattern": [10.0, 12.0]}})).paths[0].dashes,
            Some(vec![10.0, 12.0])
        );
    }

    #[test]
    fn morph_interpolates_midpoint_between_paths() {
        let l = look(json!({
            "d": "M0 0L10 0",
            "stroke": "#fff",
            "morph_keys": [{"t": 10.0, "d": "M0 10L10 10"}]
        }));
        let mid = l.paths[0].path_at(5.0);
        let b = mid.bounding_box();
        assert!((b.y0 - 5.0).abs() < 0.2 && (b.y1 - 5.0).abs() < 0.2, "{b:?}");
    }

    #[test]
    fn the_view_box_maps_onto_the_canonical_box() {
        let svg: Svg = serde_json::from_value(json!({
            "view_box": [10, 20, 100, 50], "paths": [{"d": "M10 20L110 70"}]
        }))
        .unwrap();
        let look = SvgLook::open(&svg).unwrap();
        let map = look.map(200.0, 100.0);
        let origin = map * Point::new(10.0, 20.0);
        let far = map * Point::new(110.0, 70.0);
        assert!((origin.x).abs() < 1e-9 && (origin.y).abs() < 1e-9, "{origin:?}");
        assert!((far.x - 200.0).abs() < 1e-9 && (far.y - 100.0).abs() < 1e-9, "{far:?}");
        let identity: Svg = serde_json::from_value(json!({
            "view_box": [0, 0, 24, 24], "paths": [{"d": "M4 2L19 11.5"}]
        }))
        .unwrap();
        let look = SvgLook::open(&identity).unwrap();
        for p in [Point::new(0.0, 0.0), Point::new(24.0, 24.0), Point::new(7.0, 10.0)] {
            let q = look.map(24.0, 24.0) * p;
            assert!((q - p).hypot() < 1e-12, "{p:?} -> {q:?}");
        }
    }
}
