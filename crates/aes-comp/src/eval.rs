//! Where a scene's elements are on a frame: tracks (with Bezier easing, step/hold, wiggle,
//! loop/ping-pong and speed ramps), 2D/2.5D virtual camera, and SVG path following.

use crate::scene::{
    Background, Camera2d, Canonical, Element, Gradient, Key, Kind, LoopMode, PathFollow, Prop, Rgba, Scene, Track,
    TrackMod,
};
use vello_cpu::kurbo::{Affine, BezPath, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathSeg, Point, Rect, Vec2};

/// The stage's CSS perspective for a frame one pixel wide: a 50 mm lens on 36 mm film.
const PERSPECTIVE_PER_WIDTH: f64 = 50.0 / 36.0;

fn bezier(s: f64, a: f64, b: f64) -> f64 {
    3.0 * (1.0 - s) * (1.0 - s) * s * a + 3.0 * (1.0 - s) * s * s * b + s * s * s
}

/// How far a CSS cubic Bézier has come at `x` of its time.
pub(crate) fn ease([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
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

/// Deterministic 1D smooth value noise in [-1, 1] using SplitMix64 lattice hashing.
pub(crate) fn noise1d(x: f64, seed: u64) -> f64 {
    let i = x.floor() as i64;
    let f = x - x.floor();
    let u = f * f * (3.0 - 2.0 * f);
    let hash = |n: i64| {
        let mut z = (n as u64).wrapping_add(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z as f64 / u64::MAX as f64) * 2.0 - 1.0
    };
    let a = hash(i);
    let b = hash(i.wrapping_add(1));
    a + (b - a) * u
}

/// Multi-octave deterministic FBM noise in roughly [-1, 1].
pub(crate) fn fbm1d(x: f64, seed: u64, octaves: u32) -> f64 {
    let octs = octaves.clamp(1, 6);
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octs {
        sum += amp * noise1d(x * freq, seed.wrapping_add(u64::from(o) * 1013));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Evaluates raw keys without modifiers.
pub(crate) fn eval_keys(keys: &[Key], f: f64) -> f64 {
    if keys.is_empty() {
        return 0.0;
    }
    let next = keys.partition_point(|k| k.t <= f);
    if next == 0 {
        return keys[0].v;
    }
    let a = &keys[next - 1];
    if a.hold {
        return a.v;
    }
    let Some(b) = keys.get(next) else { return a.v };
    let u = (f - a.t) / (b.t - a.t);
    a.v + (b.v - a.v) * a.ease.map_or(u, |e| ease(e, u))
}

impl Track {
    /// Its value on frame `f`; the first and last keys hold on either side.
    /// Applies time modifiers (`SpeedRamp`, `Loop`) before sampling keys, and value modifiers
    /// (`Wiggle`) afterward.
    pub fn at(&self, f: f64) -> f64 {
        let mut t = f;
        for m in &self.modifiers {
            match m {
                TrackMod::SpeedRamp { keys } if !keys.is_empty() => {
                    t = eval_keys(keys, t);
                }
                TrackMod::Loop { mode, start, end } if end > start => {
                    let span = end - start;
                    if t >= *start {
                        let rel = t - start;
                        t = match mode {
                            LoopMode::Cycle => start + rel.rem_euclid(span),
                            LoopMode::PingPong => {
                                let period = 2.0 * span;
                                let p = rel.rem_euclid(period);
                                if p <= span { start + p } else { end - (p - span) }
                            }
                        };
                    }
                }
                _ => {}
            }
        }
        let mut val = eval_keys(&self.keys, t);
        for m in &self.modifiers {
            if let TrackMod::Wiggle { amplitude, frequency, seed, octaves } = m {
                // Frequency is cycles per 30 frames (approx Hz at 30 fps) so it is deterministic
                // without needing fps inside Track::at.
                val += amplitude * fbm1d(f * frequency / 30.0, *seed, *octaves);
            }
        }
        val
    }

    /// The value of the last key at or before `f`.
    pub fn step(&self, f: f64) -> f64 {
        self.keys[self.keys.partition_point(|k| k.t <= f).max(1) - 1].v
    }
}

/// Samples position and tangent angle (degrees) at normalized `u` in [0, 1] along an SVG path.
pub(crate) fn sample_path(path: &BezPath, u: f64) -> Option<(Point, f64)> {
    let segs: Vec<PathSeg> = path.segments().collect();
    if segs.is_empty() {
        return None;
    }
    let lengths: Vec<f64> = segs.iter().map(|s| s.arclen(0.5).max(1e-6)).collect();
    let total: f64 = lengths.iter().sum();
    if total <= 0.0 || !total.is_finite() {
        return None;
    }
    let target = u.clamp(0.0, 1.0) * total;
    let mut acc = 0.0;
    for (idx, (seg, len)) in segs.iter().zip(&lengths).enumerate() {
        if acc + len >= target || idx + 1 == segs.len() {
            let local = ((target - acc) / len).clamp(0.0, 1.0);
            let pt = seg.eval(local);
            let deriv = match seg {
                PathSeg::Line(l) => l.p1 - l.p0,
                PathSeg::Quad(q) => q.deriv().eval(local).to_vec2(),
                PathSeg::Cubic(c) => c.deriv().eval(local).to_vec2(),
            };
            let angle = deriv.y.atan2(deriv.x).to_degrees();
            return Some((pt, angle));
        }
        acc += len;
    }
    None
}

impl PathFollow {
    pub(crate) fn at(&self, f: f64) -> Option<(Point, f64)> {
        let path = BezPath::from_svg(&self.d).ok()?;
        let (pt, angle) = sample_path(&path, self.progress.at(f))?;
        let rot = if self.auto_orient { angle + self.offset_rot } else { self.offset_rot };
        Some((pt, rot))
    }
}

pub(crate) fn tilt_view(w: f64, h: f64, rx_deg: f64, ry_deg: f64) -> Homography {
    let (cx, cy) = (w * 0.5, h * 0.5);
    let d = w * (50.0 / 36.0);
    let (a, b) = (rx_deg.to_radians(), ry_deg.to_radians());
    let axes = [[b.cos(), a.sin() * b.sin(), -a.cos() * b.sin()], [0.0, a.cos(), a.sin()]];
    let axis = |u: f64, v: f64, z: f64| [u - cx * z / d, v - cy * z / d, -z / d];
    let i = axis(axes[0][0], axes[0][1], axes[0][2]);
    let j = axis(axes[1][0], axes[1][1], axes[1][2]);
    let hom = Homography([[i[0], j[0], cx], [i[1], j[1], cy], [i[2], j[2], 1.0]]);
    hom.then(Place::Flat(Affine::translate((-cx, -cy))).homography())
}

impl Camera2d {
    /// 2D view transform mapping world/stage coordinates into screen pixels on frame `f`.
    pub fn view_affine(&self, f: f64, fps: f64, size: [u32; 2]) -> Affine {
        let (mut cx, mut cy) = (self.x.as_ref().map_or(0.0, |t| t.at(f)), self.y.as_ref().map_or(0.0, |t| t.at(f)));
        let zoom = self.zoom.as_ref().map_or(1.0, |t| t.at(f)).clamp(1e-4, 1000.0);
        let mut roll = self.roll.as_ref().map_or(0.0, |t| t.at(f));
        if let Some(sh) = &self.shake
            && f >= sh.start
            && f <= sh.end
        {
            let age = (f - sh.start) / fps.max(1.0);
            let env = if sh.decay > 0.0 { (-sh.decay * age).exp() } else { 1.0 };
            let phase = (f / fps.max(1.0)) * sh.frequency;
            cx += sh.amplitude * env * fbm1d(phase, sh.seed, 3);
            cy += sh.amplitude * env * fbm1d(phase, sh.seed.wrapping_add(7919), 3);
            roll += sh.rot_amplitude * env * fbm1d(phase * 0.7, sh.seed.wrapping_add(15485), 2);
        }
        let px = self.anchor[0] * f64::from(size[0]);
        let py = self.anchor[1] * f64::from(size[1]);
        Affine::translate((px, py))
            * Affine::scale(zoom)
            * Affine::rotate((-roll).to_radians())
            * Affine::translate((-px - cx, -py - cy))
    }

    /// Optional 2.5D tilt angles (rx, ry in degrees) on frame `f`.
    pub fn tilt_deg(&self, f: f64) -> (f64, f64) {
        (self.rx.as_ref().map_or(0.0, |t| t.at(f)), self.ry.as_ref().map_or(0.0, |t| t.at(f)))
    }

    pub fn is_static(&self, lo: f64, mid: f64, hi: f64) -> bool {
        if let Some(sh) = &self.shake
            && sh.amplitude != 0.0
            && hi >= sh.start
            && lo <= sh.end
        {
            return false;
        }
        [&self.x, &self.y, &self.zoom, &self.roll, &self.rx, &self.ry]
            .into_iter()
            .flatten()
            .all(|t| t.at(lo) == t.at(mid) && t.at(lo) == t.at(hi))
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

    /// Multiplies two 3x3 homographies (`self * other`).
    pub fn then(self, other: Homography) -> Homography {
        let a = self.0;
        let b = other.0;
        Homography(std::array::from_fn(|r| {
            std::array::from_fn(|c| a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c])
        }))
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

    /// Pre-multiplies this placement by an outer affine transform (camera or parent group).
    pub fn under(self, outer: Affine) -> Place {
        if outer == Affine::IDENTITY {
            return self;
        }
        match self {
            Place::Flat(a) => Place::Flat(outer * a),
            Place::Tilted(h) => Place::Tilted(Place::Flat(outer).homography().then(h)),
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
        let (mut x, mut y, mut rot) = (p(Prop::X) + nudge[0], p(Prop::Y) + nudge[1], p(Prop::Rot));
        if let Some((pt, angle)) = self.path_follow.as_ref().and_then(|pf| pf.at(f)) {
            x += pt.x;
            y += pt.y;
            rot += angle;
        }
        let flat = Affine::rotate(rot.to_radians())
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
        self.bounds_under(f, size, Affine::IDENTITY)
    }

    pub(crate) fn bounds_under(&self, f: f64, size: [u32; 2], view: Affine) -> Option<[f64; 4]> {
        self.place_at(f, size, [0.0; 2]).under(view).homography().bbox(self.frame_rect(f))
    }

    fn frame_rect(&self, f: f64) -> Rect {
        let mut rect = self.canonical.rect();
        if let Some(shape) = &self.shape {
            let w = shape.width.as_ref().map_or(rect.width(), |t| t.at(f)).max(0.0);
            let h = shape.height.as_ref().map_or(rect.height(), |t| t.at(f)).max(0.0);
            let [x, y] = self.canonical.anchor;
            rect = Rect::new(-x * w, -y * h, (1.0 - x) * w, (1.0 - y) * h);
        }
        rect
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
    /// Geometry used by inspect. Clip masks and transition mattes are not applied.
    pub fn inspect_bounds(
        &self,
        el: &Element,
        shot: Option<usize>,
        local: f64,
        global: f64,
        matched: Option<[f64; 4]>,
    ) -> Option<[f64; 4]> {
        if !el.shows(local) {
            return None;
        }
        let camera = shot.and_then(|i| self.shots.get(i)).and_then(|s| s.camera.as_ref());
        let affine = |c: &Camera2d, t| c.view_affine(t, self.fps, self.size);
        let local_view = camera.map_or(Affine::IDENTITY, |c| affine(c, local));
        let tilt = |c: &Camera2d, t| {
            let (x, y) = c.tilt_deg(t);
            tilt_view(self.size[0] as f64, self.size[1] as f64, x, y)
        };
        let (mut matrix, rect) = if let Some([x, y, u, v]) = matched {
            (Place::Flat(Affine::IDENTITY).homography(), Rect::new(x, y, u, v))
        } else {
            (el.place_at(local, self.size, [0.0; 2]).under(local_view).homography(), el.frame_rect(local))
        };
        if let Some(c) = camera {
            matrix = tilt(c, local).then(matrix);
        }
        if let Some(c) = &self.camera {
            matrix = tilt(c, global).then(Place::Flat(affine(c, global)).homography()).then(matrix);
        }
        matrix.bbox(rect)
    }

    /// Bounds for a shared element after the two camera views, before camera tilt.
    pub fn match_box(&self, incoming: usize, fa: f64, fb: f64, raw: f64) -> Option<(&str, [f64; 4])> {
        let tr = self.shots.get(incoming)?.transition_in.as_ref()?;
        if tr.kind != crate::scene::TransitionKind::MatchMove {
            return None;
        }
        let id = tr.match_id.as_deref()?;
        let bounds = |i: usize, f: f64| {
            let sh = &self.shots[i];
            let el = sh.elements.iter().find(|e| e.id == id && e.shows(f))?;
            let view = sh.camera.as_ref().map_or(Affine::IDENTITY, |c| c.view_affine(f, self.fps, self.size));
            el.bounds_under(f, self.size, view)
        };
        let a = bounds(incoming.checked_sub(1)?, fa)?;
        let b = bounds(incoming, fb)?;
        let p = tr.progress(raw);
        Some((id, std::array::from_fn(|k| a[k] + p * (b[k] - a[k]))))
    }

    /// The elements that show on frame `f`, the lowest first.
    pub fn stack(&self, f: f64) -> Vec<usize> {
        stack_of(&self.elements, f)
    }
}

/// Elements from `list` visible on frame `f`, sorted by `z` ascending (stable on ties).
pub(crate) fn stack_of(list: &[Element], f: f64) -> Vec<usize> {
    let mut shown: Vec<usize> = (0..list.len()).filter(|i| list[*i].shows(f)).collect();
    shown.sort_by(|a, b| list[*a].z.step(f).trunc().total_cmp(&list[*b].z.step(f).trunc()));
    shown
}

fn mix(a: f64, b: f64, u: f64) -> f64 {
    a + (b - a) * u
}

impl Rgba {
    /// The nearest color `u` of the way from `a` to `b`.
    pub fn mix(a: Rgba, b: Rgba, u: f64) -> Rgba {
        Rgba(std::array::from_fn(|i| (mix(f64::from(a.0[i]), f64::from(b.0[i]), u) + 0.5).floor() as u8))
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
            s.color = Rgba::mix(s.color, t.color, u);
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
    fn track_hold_loop_wiggle_and_speed_ramp_work() {
        let hold: Track =
            serde_json::from_value(json!({"keys": [{"t": 0, "v": 10, "hold": true}, {"t": 10, "v": 20}]})).unwrap();
        assert_eq!(hold.at(5.0), 10.0);
        assert_eq!(hold.at(10.0), 20.0);

        let pp: Track = serde_json::from_value(json!({
            "keys": [{"t": 0, "v": 0}, {"t": 10, "v": 100}],
            "modifiers": [{"kind": "loop", "mode": "ping_pong", "start": 0, "end": 10}],
        }))
        .unwrap();
        assert!((pp.at(5.0) - 50.0).abs() < 1e-9);
        assert!((pp.at(15.0) - 50.0).abs() < 1e-9);
        assert!((pp.at(20.0) - 0.0).abs() < 1e-9);

        let wig: Track = serde_json::from_value(json!({
            "keys": [{"t": 0, "v": 50}],
            "modifiers": [{"kind": "wiggle", "amplitude": 10, "frequency": 6, "seed": 42, "octaves": 2}],
        }))
        .unwrap();
        assert_eq!(wig.at(7.0), wig.at(7.0));
        assert!((wig.at(7.0) - 50.0).abs() <= 10.0);
        assert_ne!(wig.at(0.0), wig.at(7.5));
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
