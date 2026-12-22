//! Interfaces: boxes in boxes, each with a label, laid out by their coordinates. What a label
//! gets from a browser without asking (its place, its padding, its inherited color) is in here.

use crate::draw::color;
use crate::fonts::Faces;
use crate::scene::{UiComponent, UiKind, rgba};
use crate::text::Setting;
use serde_json::{Map, Value};
use vello_cpu::RenderContext;
use vello_cpu::kurbo::{Affine, Point, Rect, RoundedRect, Shape, Size};

pub struct Ui {
    pub root: UiComponent,
    /// For its labels, if it has any.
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

    /// Every label it and those in it ever show, a line each.
    pub fn labels(&self) -> String {
        let changed = self.states.iter().filter_map(|s| s.state.get("text")?.as_str());
        let mut all: Vec<String> = self.text.iter().map(String::as_str).chain(changed).map(str::to_owned).collect();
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
        self.component(ctx, &self.root, Inherited { color: [0, 0, 0, 255], px: 16.0 }, f);
        ctx.set_transform(before);
    }

    /// Paints a component whose corner is the context's origin.
    fn component(&self, ctx: &mut RenderContext, c: &UiComponent, from: Inherited, f: f64) {
        let none = Map::new();
        let now =
            c.states.iter().find(|s| s.frames[0] as f64 <= f && f <= s.frames[1] as f64).map_or(&none, |s| &s.state);
        if now.get("hidden").is_some_and(truthy) {
            return;
        }
        let r = c.size().to_rect();
        let radius = number(&c.props, "radius").clamp(0.0, r.width().min(r.height()) / 2.0);
        let shape = RoundedRect::from_rect(r, radius).to_path(0.01);
        if let Some(background) = hex(now, "background").or_else(|| hex(&c.props, "background")) {
            ctx.set_paint(color(background));
            ctx.fill_path(&shape);
        }
        let px = number(&c.props, "font_size");
        let own = Inherited {
            color: hex(now, "color").or_else(|| hex(&c.props, "color")).unwrap_or(from.color),
            px: if px == 0.0 { from.px } else { px.max(1.0) },
        };
        let label = now.get("text").and_then(Value::as_str).or(c.text.as_deref()).unwrap_or("");
        ctx.push_clip_layer(&shape);
        if let (Some(faces), false) = (&self.faces, label.is_empty()) {
            // Where a browser puts the text of a <button> and a <ul>.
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
        let here = *ctx.transform();
        for child in &c.children {
            ctx.set_transform(here * Affine::translate((child.bbox[0] - c.bbox[0], child.bbox[1] - c.bbox[1])));
            self.component(ctx, child, own, f);
        }
        ctx.set_transform(here);
        ctx.pop_layer();
    }
}
