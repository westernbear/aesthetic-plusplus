//! Interfaces: boxes in boxes, each with a label, laid out by coordinates or dynamic Flex/Grid
//! reflow (`/3`), plus styled gradient borders, charts (gauge/bar/spline/equalizer) and
//! syntax-highlighted streaming code views.

use crate::draw::color;
use crate::fonts::Faces;
use crate::scene::{ChartKind, ChartSpec, CodeSpec, UiComponent, UiKind, UiLayoutMode, rgba};
use crate::text::Setting;
use serde_json::{Map, Value};
use std::f64::consts::PI;
use vello_cpu::RenderContext;
use vello_cpu::kurbo::{Affine, BezPath, Cap, Point, Rect, RoundedRect, Shape, Size, Stroke};

pub struct Ui {
    pub root: UiComponent,
    /// For its labels, charts and code views, if it has any.
    pub faces: Option<Faces>,
}

/// What a component passes on to those in it.
#[derive(Clone, Copy)]
struct Inherited {
    color: [u8; 4],
    px: f64,
}

/// A number as Keepframe reads it from a property: a string of one counts.
fn number(props: &Map<String, Value>, name: &str) -> f64 {
    let v = props.get(name);
    let v = v.and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
    v.filter(|v| v.is_finite()).unwrap_or(0.0)
}

fn hex(props: &Map<String, Value>, name: &str) -> Option<[u8; 4]> {
    rgba(props.get(name)?.as_str()?)
}

/// Whether JavaScript takes a value for true.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

impl UiComponent {
    fn size(&self) -> Size {
        let [x0, y0, x1, y1] = self.bbox;
        Size::new((x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    fn effective_size(&self, f: f64, forced: Option<Size>) -> Size {
        if let Some(sz) = forced {
            return sz;
        }
        let base = self.size();
        let Some(lay) = &self.layout else { return base };
        let w = lay.width.as_ref().map_or(base.width, |t| t.at(f).max(0.0));
        let h = lay.height.as_ref().map_or(base.height, |t| t.at(f).max(0.0));
        Size::new(w, h)
    }

    /// Every label, chart label and code line it and those in it ever show, a line each.
    pub fn labels(&self) -> String {
        let changed = self.states.iter().filter_map(|s| s.text.as_deref().or_else(|| s.state.get("text")?.as_str()));
        let mut all: Vec<String> = self.text.iter().map(String::as_str).chain(changed).map(str::to_owned).collect();
        if let Some(ch) = &self.chart {
            if let Some(lbl) = &ch.label {
                all.push(lbl.clone());
            } else if ch.chart_kind == ChartKind::Gauge {
                all.push("0123456789%".to_owned());
            }
        }
        if let Some(code) = &self.code {
            all.extend(code.lines.iter().cloned());
        }
        all.extend(self.children.iter().map(UiComponent::labels));
        all.retain(|label| !label.is_empty());
        all.join("\n")
    }
}

impl Ui {
    /// All it may paint, from its box's corner: nothing leaves the outermost component.
    pub fn extent(&self) -> Rect {
        self.root.size().to_rect()
    }

    /// Paints it on frame `f` with its box's corner at `corner` of the context's space.
    pub fn draw(&self, ctx: &mut RenderContext, corner: Point, f: f64) {
        let before = *ctx.transform();
        ctx.set_transform(before * Affine::translate(corner.to_vec2()));
        self.component(ctx, &self.root, Inherited { color: [0, 0, 0, 255], px: 16.0 }, f, None);
        ctx.set_transform(before);
    }

    /// Paints a component whose corner is the context's origin.
    fn component(&self, ctx: &mut RenderContext, c: &UiComponent, from: Inherited, f: f64, forced: Option<Size>) {
        let none = Map::new();
        let active = c.states.iter().find(|s| s.frames[0] as f64 <= f && f <= s.frames[1] as f64);
        let now = active.map_or(&none, |s| &s.state);
        if active.is_some_and(|s| s.hidden) || now.get("hidden").is_some_and(truthy) {
            return;
        }
        let opacity = c.opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return;
        }
        let sz = c.effective_size(f, forced);
        let r = sz.to_rect();
        if r.width() <= 0.0 || r.height() <= 0.0 {
            return;
        }
        let prop_radius = number(&c.props, "radius");
        let raw_radius = if prop_radius > 0.0 { prop_radius } else { c.radius };
        let radius = raw_radius.clamp(0.0, r.width().min(r.height()) / 2.0);
        let shape = RoundedRect::from_rect(r, radius).to_path(0.01);

        let pushed_op = opacity < 1.0;
        if pushed_op {
            ctx.push_opacity_layer(opacity as f32);
        }

        let state_bg = active.and_then(|s| s.background.as_deref()).and_then(rgba);
        let prop_bg = hex(now, "background").or_else(|| hex(&c.props, "background"));
        let typed_bg = c.background.as_deref().and_then(rgba);
        if let Some(bg) = state_bg.or(prop_bg) {
            ctx.set_paint(color(bg));
            ctx.fill_path(&shape);
        } else if let Some(grad) = &c.background_gradient {
            ctx.set_paint(grad.paint(r));
            ctx.fill_path(&shape);
        } else if let Some(bg) = typed_bg {
            ctx.set_paint(color(bg));
            ctx.fill_path(&shape);
        }

        let prop_px = number(&c.props, "font_size");
        let px = if prop_px > 0.0 { prop_px } else { c.font_size };
        let state_col = active.and_then(|s| s.color.as_deref()).and_then(rgba);
        let own = Inherited {
            color: state_col
                .or_else(|| hex(now, "color"))
                .or_else(|| hex(&c.props, "color"))
                .or_else(|| c.color.as_deref().and_then(rgba))
                .unwrap_or(from.color),
            px: if px == 0.0 { from.px } else { px.max(1.0) },
        };
        let label = active
            .and_then(|s| s.text.as_deref())
            .or_else(|| now.get("text").and_then(Value::as_str))
            .or(c.text.as_deref())
            .unwrap_or("");

        ctx.push_clip_layer(&shape);
        if let (Some(faces), false) = (&self.faces, label.is_empty()) {
            let (left, top, spare) = match c.kind {
                UiKind::Button => (6.0, 1.0, r.width() - 12.0),
                UiKind::List => (40.0, 0.0, 0.0),
                _ => (0.0, 0.0, 0.0),
            };
            let (baseline, line_h) = faces.primary.plain_line(own.px);
            let setting = Setting { faces, px: own.px, tracking: 0.0, baseline, line_h };
            let glyphs = setting.glyphs(label, top, |width| left + ((spare - width) / 2.0).max(0.0));
            ctx.set_paint(color(own.color));
            ctx.fill_path(&glyphs);
        }

        if let Some(chart) = &c.chart {
            draw_chart(ctx, r, chart, self.faces.as_ref(), f);
        }
        if let Some(code) = &c.code {
            draw_code(ctx, r, code, self.faces.as_ref(), f);
        }

        let here = *ctx.transform();
        self.draw_children(ctx, c, sz, own, here, f);
        ctx.set_transform(here);
        ctx.pop_layer();

        // 1px specular gradient or solid border drawn crisp over the edge.
        if c.border_width > 0.0 {
            let inset_r = r.inflate(-c.border_width * 0.5, -c.border_width * 0.5);
            if inset_r.width() > 0.0 && inset_r.height() > 0.0 {
                let border_shape =
                    RoundedRect::from_rect(inset_r, (radius - c.border_width * 0.5).max(0.0)).to_path(0.01);
                ctx.set_stroke(Stroke::new(c.border_width));
                if let Some(grad) = &c.border_gradient {
                    ctx.set_paint(grad.paint(r));
                    ctx.stroke_path(&border_shape);
                } else if let Some(bc) = c.border_color.as_deref().and_then(rgba) {
                    ctx.set_paint(color(bc));
                    ctx.stroke_path(&border_shape);
                }
            }
        }
        if pushed_op {
            ctx.pop_layer();
        }
    }

    fn draw_children(&self, ctx: &mut RenderContext, c: &UiComponent, sz: Size, own: Inherited, here: Affine, f: f64) {
        let Some(lay) = &c.layout else {
            for child in &c.children {
                ctx.set_transform(here * Affine::translate((child.bbox[0] - c.bbox[0], child.bbox[1] - c.bbox[1])));
                self.component(ctx, child, own, f, None);
            }
            return;
        };
        if lay.mode == UiLayoutMode::Fixed || c.children.is_empty() {
            for child in &c.children {
                ctx.set_transform(here * Affine::translate((child.bbox[0] - c.bbox[0], child.bbox[1] - c.bbox[1])));
                self.component(ctx, child, own, f, None);
            }
            return;
        }
        let [pt, pr, pb, pl] = lay.padding;
        let inner_w = (sz.width - pl - pr).max(0.0);
        let inner_h = (sz.height - pt - pb).max(0.0);
        let gap = lay.gap.as_ref().map_or(0.0, |t| t.at(f)).max(0.0);
        let n = c.children.len();
        match lay.mode {
            UiLayoutMode::FlexRow => {
                let total_gap = gap * n.saturating_sub(1) as f64;
                let cell_w = ((inner_w - total_gap) / n as f64).max(0.0);
                for (i, child) in c.children.iter().enumerate() {
                    let x = pl + i as f64 * (cell_w + gap);
                    ctx.set_transform(here * Affine::translate((x, pt)));
                    self.component(ctx, child, own, f, Some(Size::new(cell_w, inner_h)));
                }
            }
            UiLayoutMode::FlexCol => {
                let total_gap = gap * n.saturating_sub(1) as f64;
                let cell_h = ((inner_h - total_gap) / n as f64).max(0.0);
                for (i, child) in c.children.iter().enumerate() {
                    let y = pt + i as f64 * (cell_h + gap);
                    ctx.set_transform(here * Affine::translate((pl, y)));
                    self.component(ctx, child, own, f, Some(Size::new(inner_w, cell_h)));
                }
            }
            UiLayoutMode::Grid => {
                let cols = lay.columns.max(1) as usize;
                let rows = n.div_ceil(cols).max(1);
                let cell_w = ((inner_w - gap * cols.saturating_sub(1) as f64) / cols as f64).max(0.0);
                let cell_h = ((inner_h - gap * rows.saturating_sub(1) as f64) / rows as f64).max(0.0);
                for (i, child) in c.children.iter().enumerate() {
                    let (col, row) = (i % cols, i / cols);
                    let x = pl + col as f64 * (cell_w + gap);
                    let y = pt + row as f64 * (cell_h + gap);
                    ctx.set_transform(here * Affine::translate((x, y)));
                    self.component(ctx, child, own, f, Some(Size::new(cell_w, cell_h)));
                }
            }
            UiLayoutMode::Fixed => unreachable!(),
        }
    }
}

fn draw_chart(ctx: &mut RenderContext, r: Rect, chart: &ChartSpec, faces: Option<&Faces>, f: f64) {
    let prog = chart.progress.as_ref().map_or(1.0, |t| t.at(f)).clamp(0.0, 1.0);
    let fg = rgba(&chart.color).unwrap_or([91, 108, 255, 255]);
    let track = rgba(&chart.track_color).unwrap_or([34, 38, 52, 255]);
    let accent = chart.accent_color.as_deref().and_then(rgba).unwrap_or(fg);
    let max_v = chart.max_value.max(1e-6);
    let pad = 12.0;
    let inner = r.inflate(-pad, -pad);
    if inner.width() <= 2.0 || inner.height() <= 2.0 {
        return;
    }

    match chart.chart_kind {
        ChartKind::Gauge => {
            let val = chart.values.first().copied().unwrap_or(0.0) * prog;
            let frac = (val / max_v).clamp(0.0, 1.0);
            let rad = inner.width().min(inner.height()) * 0.42;
            let cx = inner.center().x;
            let cy = inner.center().y;
            let thickness = (rad * 0.22).clamp(4.0, 24.0);
            let arc = |end_frac: f64| {
                let mut p = BezPath::new();
                let start_a = -PI * 0.75;
                let span = PI * 1.5 * end_frac;
                let steps = 40usize;
                for i in 0..=steps {
                    let a = start_a + span * (i as f64 / steps as f64);
                    let pt = Point::new(cx + a.cos() * rad, cy + a.sin() * rad);
                    if i == 0 {
                        p.move_to(pt);
                    } else {
                        p.line_to(pt);
                    }
                }
                p
            };
            ctx.set_stroke(Stroke::new(thickness).with_caps(Cap::Round));
            ctx.set_paint(color(track));
            ctx.stroke_path(&arc(1.0));
            if frac > 0.0 {
                ctx.set_paint(color(fg));
                ctx.stroke_path(&arc(frac));
            }
            if let Some(faces) = faces {
                let txt = chart.label.clone().unwrap_or_else(|| format!("{}%", (frac * 100.0).round() as i64));
                let px = (rad * 0.48).clamp(12.0, 48.0);
                let (baseline, line_h) = faces.primary.plain_line(px);
                let setting = Setting { faces, px, tracking: 0.0, baseline, line_h };
                let glyphs = setting.glyphs(&txt, cy - line_h * 0.5, |tw| cx - tw * 0.5);
                ctx.set_paint(color([255, 255, 255, 255]));
                ctx.fill_path(&glyphs);
            }
        }
        ChartKind::Bar => {
            if chart.values.is_empty() {
                return;
            }
            let n = chart.values.len();
            let gap = (inner.width() * 0.04).clamp(3.0, 16.0);
            let bw = ((inner.width() - gap * n.saturating_sub(1) as f64) / n as f64).max(2.0);
            for (i, &v) in chart.values.iter().enumerate() {
                let frac = ((v * prog) / max_v).clamp(0.0, 1.0);
                let bh = inner.height() * frac;
                let x = inner.x0 + i as f64 * (bw + gap);
                let track_rect = Rect::new(x, inner.y0, x + bw, inner.y1);
                ctx.set_paint(color(track));
                ctx.fill_path(&RoundedRect::from_rect(track_rect, (bw * 0.25).min(6.0)).to_path(0.05));
                if bh > 0.5 {
                    let bar_rect = Rect::new(x, inner.y1 - bh, x + bw, inner.y1);
                    ctx.set_paint(color(if i + 1 == n { accent } else { fg }));
                    ctx.fill_path(&RoundedRect::from_rect(bar_rect, (bw * 0.25).min(6.0)).to_path(0.05));
                }
            }
        }
        ChartKind::Spline => {
            if chart.values.len() < 2 {
                return;
            }
            let n = chart.values.len();
            let pts: Vec<Point> = chart
                .values
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let x = inner.x0 + inner.width() * (i as f64 / (n - 1) as f64);
                    let frac = ((v * prog) / max_v).clamp(0.0, 1.0);
                    let y = inner.y1 - inner.height() * frac;
                    Point::new(x, y)
                })
                .collect();
            let mut curve = BezPath::new();
            curve.move_to(pts[0]);
            for i in 0..pts.len() - 1 {
                let p0 = pts[i];
                let p1 = pts[i + 1];
                let mid_x = 0.5 * (p0.x + p1.x);
                curve.curve_to(Point::new(mid_x, p0.y), Point::new(mid_x, p1.y), p1);
            }
            let mut area = curve.clone();
            area.line_to((pts[pts.len() - 1].x, inner.y1));
            area.line_to((pts[0].x, inner.y1));
            area.close_path();
            ctx.set_paint(color([fg[0], fg[1], fg[2], 60]));
            ctx.fill_path(&area);
            ctx.set_paint(color(fg));
            ctx.set_stroke(Stroke::new(3.0).with_caps(Cap::Round));
            ctx.stroke_path(&curve);
        }
        ChartKind::Equalizer => {
            if chart.values.is_empty() {
                return;
            }
            let n = chart.values.len();
            let gap = (inner.width() * 0.03).clamp(2.0, 12.0);
            let bw = ((inner.width() - gap * n.saturating_sub(1) as f64) / n as f64).max(2.0);
            let leds = 8usize;
            let led_gap = 3.0;
            let led_h = ((inner.height() - led_gap * (leds - 1) as f64) / leds as f64).max(2.0);
            for (i, &v) in chart.values.iter().enumerate() {
                let wave = 0.85 + 0.15 * (f * 0.25 + i as f64 * 0.9).sin();
                let lit = (((v * prog * wave) / max_v).clamp(0.0, 1.0) * leds as f64).round() as usize;
                let x = inner.x0 + i as f64 * (bw + gap);
                for k in 0..leds {
                    let y = inner.y1 - (k + 1) as f64 * led_h - k as f64 * led_gap;
                    let cell = Rect::new(x, y, x + bw, y + led_h);
                    let col = if k < lit { if k + 2 >= leds { accent } else { fg } } else { track };
                    ctx.set_paint(color(col));
                    ctx.fill_path(&RoundedRect::from_rect(cell, 2.0).to_path(0.05));
                }
            }
        }
    }
}

fn draw_code(ctx: &mut RenderContext, r: Rect, code: &CodeSpec, faces: Option<&Faces>, f: f64) {
    let Some(faces) = faces else { return };
    let px = code.font_size.clamp(8.0, 48.0);
    let line_h = px * code.line_height.clamp(1.0, 3.0);
    let (baseline, _) = faces.primary.plain_line(px);
    let setting = Setting { faces, px, tracking: 0.0, baseline, line_h };
    let max_chars = code.reveal_chars.as_ref().map(|t| t.at(f).max(0.0).floor() as usize);
    let glow_idx = code.glow_line.as_ref().map(|t| t.at(f));
    let accent = rgba(&code.accent_color).unwrap_or([126, 231, 135, 255]);
    let pad_x = 14.0;
    let pad_y = 12.0;

    let mut budget = max_chars.unwrap_or(usize::MAX);
    for (li, line) in code.lines.iter().enumerate() {
        if budget == 0 {
            break;
        }
        let y = r.y0 + pad_y + li as f64 * line_h;
        if y > r.y1 {
            break;
        }
        if let Some(gl) = glow_idx {
            let d = (li as f64 - gl).abs();
            if d < 1.2 {
                let alpha = ((1.0 - d / 1.2) * 55.0).round() as u8;
                let band = Rect::new(r.x0 + 4.0, y, r.x1 - 4.0, y + line_h);
                ctx.set_paint(color([accent[0], accent[1], accent[2], alpha]));
                ctx.fill_path(&RoundedRect::from_rect(band, 4.0).to_path(0.05));
            }
        }
        let shown: String = line.chars().take(budget).collect();
        budget = budget.saturating_sub(line.chars().count() + 1);
        let mut x = r.x0 + pad_x;
        let top = (y + baseline + 0.5).floor() - baseline;
        for (tok, col) in tokenize_code(&shown, accent) {
            if tok.is_empty() {
                continue;
            }
            let (glyphs, adv) = setting.measure(tok);
            ctx.set_paint(color(col));
            ctx.fill_path(&(Affine::translate((x, top)) * glyphs));
            x += adv;
        }
    }
}

fn tokenize_code(line: &str, accent: [u8; 4]) -> Vec<(&str, [u8; 4])> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return vec![(line, [130, 140, 160, 255])];
    }
    let mut out = vec![];
    let mut start = 0usize;
    let bytes = line.as_bytes();
    while start < bytes.len() {
        let b = bytes[start];
        if b == b'"' || b == b'\'' {
            let quote = b;
            let mut end = start + 1;
            while end < bytes.len() && bytes[end] != quote {
                end += 1;
            }
            if end < bytes.len() {
                end += 1;
            }
            out.push((&line[start..end], accent));
            start = end;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let mut end = start + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let word = &line[start..end];
            let col = match word {
                "def" | "fn" | "let" | "const" | "return" | "import" | "from" | "as" | "if" | "else" | "for" | "in"
                | "class" | "pub" | "struct" | "async" | "await" => [255, 123, 114, 255],
                "True" | "False" | "None" | "true" | "false" | "null" => [121, 192, 255, 255],
                _ => [230, 237, 243, 255],
            };
            out.push((word, col));
            start = end;
        } else if b.is_ascii_digit() {
            let mut end = start + 1;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            out.push((&line[start..end], [121, 192, 255, 255]));
            start = end;
        } else {
            let next = line[start..].chars().next().map_or(1, char::len_utf8);
            out.push((&line[start..start + next], [180, 190, 205, 255]));
            start += next;
        }
    }
    out
}
