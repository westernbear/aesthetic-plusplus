//! Where a scene's elements are on a frame. The rules are those of Keepframe's `ir/tracks.py` and
//! `ir/gradient.py`, which its page follows.

use crate::scene::{Background, Canonical, Element, Gradient, Kind, Prop, Rgb, Scene, Track};
use vello_cpu::kurbo::{Affine, Rect, Vec2};

/// The stage's CSS perspective for a frame one pixel wide: a 50 mm lens on 36 mm film.
const PERSPECTIVE_PER_WIDTH: f64 = 50.0 / 36.0;

fn bezier(s: f64, a: f64, b: f64) -> f64 {
    3.0 * (1.0 - s) * (1.0 - s) * s * a + 3.0 * (1.0 - s) * s * s * b + s * s * s
}

/// How far a CSS cubic Bézier has come at `x` of its time.
fn ease([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let (mut lo, mut hi, mut s) = (0.0, 1.0, x);
    for _ in 0..40 {
        if bezier(s, x1, x2) < x {
            lo = s
        } else {
            hi = s
        }
        s = 0.5 * (lo + hi);
    }
    bezier(s, y1, y2)
}

impl Track {
    /// Its value on frame `f`; the first and last keys hold on either side.
    pub fn at(&self, f: f64) -> f64 {
        let next = self.keys.partition_point(|k| k.t <= f);
        if next == 0 {
            return self.keys[0].v;
        }
        let a = &self.keys[next - 1];
        let Some(b) = self.keys.get(next) else { return a.v };
        let u = (f - a.t) / (b.t - a.t);
        a.v + (b.v - a.v) * a.ease.map_or(u, |e| ease(e, u))
    }

    /// The value of the last key at or before `f`.
    pub fn step(&self, f: f64) -> f64 {
        self.keys[self.keys.partition_point(|k| k.t <= f).max(1) - 1].v
    }
}

/// From an element's own pixels, its anchor at the origin, to the frame's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography(pub [[f64; 3]; 3]);

impl Homography {
    pub fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [a, b, w] = self.0.map(|r| r[0] * x + r[1] * y + r[2]);
        [a / w, b / w]
    }

    /// The smallest upright box around `r`: x0, y0, x1, y1. None if any of it is behind the camera.
    pub fn bbox(&self, r: Rect) -> Option<[f64; 4]> {
        let corners = [[r.x0, r.y0], [r.x1, r.y0], [r.x1, r.y1], [r.x0, r.y1]];
        if corners.iter().any(|c| self.depth(*c) <= 0.0) {
            return None;
        }
        let corners = corners.map(|p| self.apply(p));
        let (x, y) = (corners.map(|c| c[0]), corners.map(|c| c[1]));
        let low = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
        let high = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        Some([low(x), low(y), high(x), high(y)])
    }

    /// Over 0 in front of the camera.
    fn depth(&self, [x, y]: [f64; 2]) -> f64 {
        self.0[2][0] * x + self.0[2][1] * y + self.0[2][2]
    }

    /// Up to a scale, which `apply` divides out.
    pub fn inverse(&self) -> Homography {
        let m = &self.0;
        let minor = |r: [usize; 2], c: [usize; 2]| m[r[0]][c[0]] * m[r[1]][c[1]] - m[r[0]][c[1]] * m[r[1]][c[0]];
        let others = |i: usize| [(i + 1) % 3, (i + 2) % 3];
        Homography(std::array::from_fn(|r| std::array::from_fn(|c| minor(others(c), others(r)))))
    }
}

/// How an element lies on a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Flat(Affine),
    /// Turned out of the frame's plane, and seen in perspective.
    Tilted(Homography),
}

impl Place {
    pub fn homography(&self) -> Homography {
        match self {
            Place::Tilted(h) => *h,
            Place::Flat(a) => {
                let [a, b, c, d, e, f] = a.as_coeffs();
                Homography([[a, c, e], [b, d, f], [0.0, 0.0, 1.0]])
            }
        }
    }
}

impl Canonical {
    /// Its box around its anchor.
    pub fn rect(&self) -> Rect {
        let [x, y] = [-self.anchor[0] * self.width, -self.anchor[1] * self.height];
        Rect::new(x, y, x + self.width, y + self.height)
    }

    /// What the text says on frame `f`: the last step at or before it (holding the first before
    /// that), or the static text when there are no steps.
    pub fn text_at(&self, f: f64) -> &str {
        if self.text_steps.is_empty() {
            return self.text.as_deref().unwrap_or("");
        }
        let next = self.text_steps.partition_point(|s| s.t <= f).max(1);
        &self.text_steps[next - 1].text
    }
}

/// A CSS length as Blink lays it out: four decimals in the page, then 64ths of a pixel.
pub(crate) fn lu(v: f64) -> f64 {
    (round4(v) * 64.0).round_ties_even() / 64.0
}

pub(crate) fn round4(v: f64) -> f64 {
    (v * 1e4).round_ties_even() / 1e4
}

impl Element {
    pub fn prop(&self, prop: Prop, f: f64) -> f64 {
        let rest = matches!(prop, Prop::Sx | Prop::Sy | Prop::Opacity | Prop::Reveal);
        self.tracks.get(&prop).map_or(f64::from(u8::from(rest)), |t| t.at(f))
    }

    pub fn shows(&self, f: f64) -> bool {
        self.visible[0] as f64 <= f && f <= self.visible[1] as f64
    }

    /// Letter spacing in em on frame `f`: the element's own track, else its canonical track,
    /// else the style's fixed value.
    pub fn tracking_em(&self, f: f64) -> f64 {
        if let Some(t) = self.tracks.get(&Prop::Tracking) {
            t.at(f)
        } else if let Some(t) = &self.canonical.tracking {
            t.at(f)
        } else {
            self.canonical.style.as_ref().map_or(0.0, |s| s.tracking_em)
        }
    }

    /// Where it is drawn: half a pixel beside its `bbox` if a side is odd and centered. Chromium
    /// rounds where a box starts before it moves it, but not in the box it reports.
    pub fn place(&self, f: f64, size: [u32; 2]) -> Place {
        let c = &self.canonical;
        let nudge = |side: f64, anchor: f64| {
            let start = lu(-anchor * side);
            (start + 0.5).floor() - start
        };
        self.place_at(f, size, [nudge(c.width, c.anchor[0]), nudge(c.height, c.anchor[1])])
    }

    /// CSS `translate(x, y) rotateX(rx) rotateY(ry) rotate(rot) skewX(skx) scale(sx, sy)`, seen
    /// from in front of the middle of a frame of `size`, and moved by `nudge`.
    fn place_at(&self, f: f64, size: [u32; 2], nudge: [f64; 2]) -> Place {
        let p = |prop| self.prop(prop, f);
        let (x, y) = (p(Prop::X) + nudge[0], p(Prop::Y) + nudge[1]);
        let flat = Affine::rotate(p(Prop::Rot).to_radians())
            * Affine::skew(p(Prop::Skx).to_radians().tan(), 0.0)
            * Affine::scale_non_uniform(p(Prop::Sx), p(Prop::Sy));
        let (a, b) = (p(Prop::Rx).to_radians(), p(Prop::Ry).to_radians());
        // A model spins with rx and ry instead, and so will a sprite that waits for its model.
        let spins = self.kind == Kind::Model || self.pending_asset.as_deref() == Some("3d");
        if spins || (a == 0.0 && b == 0.0) {
            return Place::Flat(flat.then_translate(Vec2::new(x, y)));
        }
        let d = f64::from(size[0]) * PERSPECTIVE_PER_WIDTH;
        let [cx, cy] = size.map(|s| f64::from(s) / 2.0);
        // Columns of rotateX · rotateY: where the element's own x and y axes point.
        let axes = [[b.cos(), a.sin() * b.sin(), -a.cos() * b.sin()], [0.0, a.cos(), a.sin()]];
        let [m00, m10, m01, m11, _, _] = flat.as_coeffs();
        let axis = |along: f64, down: f64| {
            let [u, v, z]: [f64; 3] = std::array::from_fn(|i| axes[0][i] * along + axes[1][i] * down);
            [u - cx * z / d, v - cy * z / d, -z / d]
        };
        let (i, j) = (axis(m00, m10), axis(m01, m11));
        Place::Tilted(Homography([[i[0], j[0], x], [i[1], j[1], y], [i[2], j[2], 1.0]]))
    }

    /// The smallest upright box around it: x0, y0, x1, y1.
    pub fn bbox(&self, f: f64, size: [u32; 2]) -> Option<[f64; 4]> {
        self.place_at(f, size, [0.0; 2]).homography().bbox(self.canonical.rect())
    }

    /// Each glyph's column in the box's pixels, and how far it has come in; empty without any or
    /// once all have.
    pub fn columns(&self, f: f64) -> Vec<([f64; 2], f64)> {
        let Some(g) = &self.canonical.glyphs else { return vec![] };
        let w = self.canonical.width;
        // Python rounds a half to even, and Keepframe cuts its columns with that.
        let mut edges: Vec<f64> = g.x.windows(2).map(|c| ((c[0] + c[1]) / 2.0 * w).round_ties_even()).collect();
        edges.insert(0, 0.0);
        edges.push(w.ceil());
        let alphas = g.delays.iter().map(|d| ((f - self.visible[0] as f64 - d) / g.ramp).clamp(0.0, 1.0));
        let columns: Vec<_> = edges.windows(2).map(|e| [e[0], e[1]]).zip(alphas).collect();
        if columns.iter().all(|(_, a)| *a == 1.0) { vec![] } else { columns }
    }
}

impl Scene {
    /// The elements that show on frame `f`, the lowest first.
    pub fn stack(&self, f: f64) -> Vec<usize> {
        let mut shown: Vec<usize> = (0..self.elements.len()).filter(|i| self.elements[*i].shows(f)).collect();
        shown.sort_by(|a, b| self.elements[*a].z.step(f).trunc().total_cmp(&self.elements[*b].z.step(f).trunc()));
        shown
    }
}

fn mix(a: f64, b: f64, u: f64) -> f64 {
    a + (b - a) * u
}

impl Rgb {
    /// The nearest color `u` of the way from `a` to `b`.
    pub fn mix(a: Rgb, b: Rgb, u: f64) -> Rgb {
        Rgb(std::array::from_fn(|i| (mix(f64::from(a.0[i]), f64::from(b.0[i]), u) + 0.5).floor() as u8))
    }
}

impl Gradient {
    /// `u` of the way to `to`. Gradients of different kinds do not mix: the first holds.
    fn toward(&self, to: &Gradient, u: f64) -> Gradient {
        let mut g = self.clone();
        if self.kind != to.kind || self.stops.len() != to.stops.len() {
            return g;
        }
        g.angle = mix(self.angle, to.angle, u);
        g.radius = mix(self.radius, to.radius, u);
        g.center = std::array::from_fn(|i| mix(self.center[i], to.center[i], u));
        for (s, t) in g.stops.iter_mut().zip(&to.stops) {
            s.offset = mix(s.offset, t.offset, u);
            s.color = Rgb::mix(s.color, t.color, u);
        }
        g
    }
}

impl Background {
    pub fn gradient_at(&self, f: f64) -> Option<Gradient> {
        let keys = &self.gradient_keys;
        let next = keys.partition_point(|k| k.t <= f);
        match (next.checked_sub(1).map(|i| &keys[i]), keys.get(next)) {
            (Some(a), Some(b)) => Some(a.gradient.toward(&b.gradient, (f - a.t) / (b.t - a.t))),
            (Some(k), None) | (None, Some(k)) => Some(k.gradient.clone()),
            (None, None) => self.gradient.clone(),
        }
    }
}

/// The frame of a clip that shows `after` frames into its layer.
pub fn source_frame(after: f64, rate: f64) -> u64 {
    // The small push absorbs what `0.1 · 30` falls short of 3 by.
    (after.max(0.0) * rate + 1e-6).floor() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn element(value: serde_json::Value) -> Element {
        let mut e = json!({"id": "e", "kind": "sprite", "visible": [2, 29],
            "canonical": {"width": 40.0, "height": 20.0, "anchor": [0.5, 0.5]}});
        e.as_object_mut().unwrap().extend(value.as_object().unwrap().clone());
        serde_json::from_value(e).unwrap()
    }

    /// Keepframe `f897b18`: `[bezier_y(x, e) for x in (0.1, 0.35, 0.5, 0.8)]`.
    #[test]
    fn an_ease_is_keepframes() {
        let cases = [
            ([0.33, 1.0, 0.68, 1.0], [0.2720923853334395, 0.7232358412433872, 0.8722017480412535, 0.9914041416831512]),
            (
                [0.65, 0.0, 0.35, 1.0],
                [0.008942503210226853, 0.17073628888415956, 0.4999999999993179, 0.958464516489653],
            ),
            ([0.34, 1.56, 0.64, 1.0], [0.40393304197905905, 0.9780166654043755, 1.0874006702186485, 1.042474380236662]),
        ];
        for (e, want) in cases {
            for (x, want) in [0.1, 0.35, 0.5, 0.8].into_iter().zip(want) {
                assert!((ease(e, x) - want).abs() < 1e-9, "{e:?} at {x}: {} for {want}", ease(e, x));
            }
        }
    }

    #[test]
    fn a_track_holds_before_its_first_key_and_after_its_last() {
        let t: Track = serde_json::from_value(json!({"keys": [{"t": 4, "v": 1.0}, {"t": 8, "v": 3.0}]})).unwrap();
        assert_eq!([0.0, 4.0, 5.0, 8.0, 99.0].map(|f| t.at(f)), [1.0, 1.0, 1.5, 3.0, 3.0]);
        assert_eq!([0.0, 7.9, 8.0].map(|f| t.step(f)), [1.0, 1.0, 3.0]);
    }

    #[test]
    fn a_higher_z_takes_over_on_the_frame_of_its_key() {
        let mut scene: Scene = serde_json::from_value(json!({
            "schema": "keepframe.scene/1", "size": [64, 64], "fps": 30, "frames": 30, "elements": [],
            "background": {"kind": "color", "value": "#000"}}))
        .unwrap();
        let z = json!({"keys": [{"t": 0, "v": 1}, {"t": 15, "v": 3}]});
        scene.elements = vec![element(json!({"z": z})), element(json!({"z": {"keys": [{"t": 0, "v": 2}]}}))];
        assert_eq!([1.0, 14.0, 15.0].map(|f| scene.stack(f)), [vec![], vec![0, 1], vec![1, 0]]);
    }

    #[test]
    fn an_inverse_undoes_a_tilt() {
        let e = element(json!({"tracks": {"x": {"keys": [{"t": 0, "v": 30}]}, "ry": {"keys": [{"t": 0, "v": 50}]},
            "rx": {"keys": [{"t": 0, "v": -20}]}, "rot": {"keys": [{"t": 0, "v": 15}]}}}));
        let h = e.place(0.0, [320, 180]).homography();
        let [x, y] = h.inverse().apply(h.apply([12.0, -7.0]));
        assert!((x - 12.0).abs() < 1e-9 && (y + 7.0).abs() < 1e-9, "{x} {y}");
    }

    #[test]
    fn what_reaches_behind_the_camera_has_no_box() {
        let turned = |ry: f64| {
            element(json!({"canonical": {"width": 4000, "height": 10},
            "tracks": {"ry": {"keys": [{"t": 0, "v": ry}]}}}))
        };
        assert!(turned(10.0).bbox(0.0, [320, 180]).is_some());
        assert_eq!(turned(80.0).bbox(0.0, [320, 180]), None);
    }

    #[test]
    fn a_clip_plays_at_its_rate() {
        assert_eq!([0.0, 1.0, 2.0, 3.0].map(|f| source_frame(f, 0.5)), [0, 0, 1, 1]);
        assert_eq!([-1.0, 0.0, 3.0].map(|f| source_frame(f, 2.0)), [0, 0, 6]);
        assert_eq!(source_frame(30.0, 0.1), 3);
    }

    #[test]
    fn text_steps_hold_the_last_step_and_tracking_prefers_the_element_track() {
        let stepped = element(json!({
            "kind": "text",
            "canonical": {"width": 40, "height": 20, "text": "final",
                "text_steps": [{"t": 5.0, "text": ""}, {"t": 10.0, "text": "5"}, {"t": 15.0, "text": "10"}],
                "style": {"tracking_em": 0.1}},
        }));
        let want = ["", "", "", "", "5", "5", "10", "10"];
        assert_eq!([0.0, 4.9, 5.0, 9.9, 10.0, 14.9, 15.0, 99.0].map(|f| stepped.canonical.text_at(f)), want);
        let plain = element(json!({"canonical": {"width": 10, "height": 10, "text": "hi"}}));
        assert_eq!(plain.canonical.text_at(12.0), "hi");

        // Style, then canonical.tracking, then the element's own track wins.
        assert_eq!(stepped.tracking_em(0.0), 0.1);
        let canon = element(json!({
            "canonical": {"width": 10, "height": 10, "text": "a",
                "style": {"tracking_em": 0.1},
                "tracking": {"keys": [{"t": 0, "v": 0.2}, {"t": 10, "v": 0.4}]}},
        }));
        assert!((canon.tracking_em(5.0) - 0.3).abs() < 1e-9);
        assert_eq!([0.0, 10.0].map(|f| canon.tracking_em(f)), [0.2, 0.4]);
        let own = element(json!({
            "canonical": {"width": 10, "height": 10, "text": "a",
                "tracking": {"keys": [{"t": 0, "v": 0.2}]}},
            "tracks": {"tracking": {"keys": [{"t": 0, "v": 0.7}, {"t": 10, "v": -0.1}]}},
        }));
        assert!((own.tracking_em(5.0) - 0.3).abs() < 1e-9);
        assert_eq!(own.prop(Prop::Tracking, 0.0), 0.7);
        assert_eq!(plain.prop(Prop::Tracking, 0.0), 0.0);
    }
}
