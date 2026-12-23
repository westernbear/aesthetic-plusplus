//! `Kind::Svg`: SVG path data parsed once, then filled and stroked by `vello_cpu`.
//!
//! The view box maps onto the element's canonical box, so strokes stay in view box user units
//! and scale with the element, as SVG does.

use crate::draw::{SHADOW_BLUR_LIMIT, SHADOW_LIMIT, color, shadow_color, show};
use crate::picture::{self, Picture};
use crate::scene::{Element, LineCap, LineJoin, MAX_DASHES, Svg, Track, load_path, rgba};
use vello_cpu::color::PremulRgba8;
use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Shape, Stroke, Vec2};
use vello_cpu::peniko::Fill;
use vello_cpu::{Pixmap, RenderContext, Resources};

/// The paths of an SVG element, parsed once when the stage opens.
pub(crate) struct SvgLook {
    view_box: [f64; 4],
    paths: Vec<ParsedPath>,
}

struct ParsedPath {
    path: BezPath,
    length: f64,
    fill: Option<[u8; 4]>,
    stroke: Option<[u8; 4]>,
    stroke_width: f64,
    cap: Cap,
    join: Join,
    opacity: f64,
    dashes: Option<Vec<f64>>,
    dash_offset: Option<Track>,
}

fn paint_color(color: &Option<String>) -> Result<Option<[u8; 4]>, String> {
    match color.as_deref() {
        None | Some("none") => Ok(None),
        Some(text) => rgba(text).map(Some).ok_or_else(|| format!("{text:?} is not a hex color like #5b6cff")),
    }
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
            paths.push(ParsedPath {
                path,
                length,
                fill,
                stroke,
                stroke_width: p.stroke_width,
                cap,
                join,
                opacity: p.opacity,
                dashes,
                dash_offset: p.dash.as_ref().and_then(|d| d.offset.clone()),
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
        ctx.set_transform(base_at * self.map(box_size.0, box_size.1));
        for path in &self.paths {
            path.paint(ctx, f, false);
        }
    }

    /// Outer shadows shaped by the SVG's own fill and stroke, blurred and painted behind it.
    pub(crate) fn outer_shadows(&self, ctx: &mut RenderContext, e: &Element, r: Rect, f: f64) {
        let (w, h) = (r.width(), r.height());
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let map = self.map(w, h);
        let scale = (w / self.view_box[2]).abs().max((h / self.view_box[3]).abs());
        let mut geometry: Option<Rect> = None;
        for path in &self.paths {
            let Some(b) = path.bounds(map, scale) else { continue };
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
            // Only the box area that can show on the target canvas, plus blur bleed, is drawn.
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
                path.paint(&mut off, f, true);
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
    /// Paints this path's fill and then its stroke. `white` draws the silhouette a shadow casts.
    fn paint(&self, ctx: &mut RenderContext, f: f64, white: bool) {
        let opacity = self.opacity.clamp(0.0, 1.0);
        let tone = |[r, g, b, a]: [u8; 4]| {
            let alpha = (f64::from(a) * opacity).round().clamp(0.0, 255.0) as u8;
            if white { [255, 255, 255, alpha] } else { [r, g, b, alpha] }
        };
        if let Some(fill) = self.fill {
            let rgba = tone(fill);
            if rgba[3] > 0 {
                ctx.set_paint(color(rgba));
                ctx.set_fill_rule(Fill::NonZero);
                ctx.fill_path(&self.path);
            }
        }
        if let Some(stroke) = self.stroke
            && self.stroke_width > 0.0
        {
            let rgba = tone(stroke);
            if rgba[3] > 0 {
                ctx.set_paint(color(rgba));
                let mut style = Stroke::new(self.stroke_width).with_caps(self.cap).with_join(self.join);
                if let Some(dashes) = &self.dashes {
                    let period: f64 = dashes.iter().sum();
                    if period.is_finite() && period > 0.0 && self.length / period <= MAX_DASHES {
                        let offset = self.dash_offset.as_ref().map_or(0.0, |t| t.at(f));
                        style = style.with_dashes(offset, dashes.iter());
                    }
                }
                ctx.set_stroke(style);
                ctx.stroke_path(&self.path);
            }
        }
    }

    /// The path's box after `map`, with room for its stroke.
    fn bounds(&self, map: Affine, scale: f64) -> Option<Rect> {
        if self.path.elements().is_empty() {
            return None;
        }
        let b = self.path.bounding_box();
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
        // Miter joins reach at most `4` half widths past the path, plus antialiasing.
        let pad =
            if self.stroke.is_some() && self.stroke_width > 0.0 { self.stroke_width * 2.0 * scale + 2.0 } else { 2.0 };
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
