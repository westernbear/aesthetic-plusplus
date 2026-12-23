//! `keepframe.scene/1` as Keepframe `f897b18` saves it (`keepframe/ir/schema.py`), and the
//! additive `/2` fields of the launch lowerer, as far as the picture depends on it. Fields that
//! only its editor reads are ignored.

use crate::{BAD_FILTER, BAD_SCENE, BAD_SVG};
use aes_ir::Diagnostic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vello_cpu::kurbo::{BezPath, PathEl, Point};

/// `/1` is what Keepframe saves; `/2` adds the optional launch fields, and both draw the same
/// when none of them are used.
const SCHEMAS: [&str; 2] = ["keepframe.scene/1", "keepframe.scene/2"];
/// The longest side of a frame or an element's box.
const MAX_SIDE: f64 = 16384.0;
/// Over two hours at 60 frames a second.
const MAX_FRAMES: u64 = 500_000;
/// Most adaptive motion-blur samples a frame may take.
pub(crate) const MAX_SAMPLES: u32 = 256;
/// How far a path may reach from its view box's corner, in view box diagonals.
const PATH_REACH: f64 = 1e6;
/// Most dashes one path may be cut into, so a tiny dash pattern cannot stall drawing.
pub(crate) const MAX_DASHES: f64 = 20_000.0;

#[derive(Debug, Clone, Deserialize)]
pub struct Scene {
    pub schema: String,
    pub size: [u32; 2],
    pub fps: f64,
    pub frames: u64,
    pub background: Background,
    /// Lowest first where `z` ties.
    pub elements: Vec<Element>,
    pub ui: Option<UiModel>,
    /// Grain and vignette, drawn after the elements (parsed here, drawn by the post pass).
    pub post: Option<Post>,
    /// Adaptive supersampling settings for motion blur (parsed here, run by the renderer).
    pub motion_blur: Option<MotionBlur>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Post {
    pub grain: Option<Grain>,
    pub vignette: Option<Vignette>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Grain {
    pub amount: f64,
    pub seed: u64,
    pub variants: u32,
    pub blend: Option<Blend>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Vignette {
    pub amount: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MotionBlur {
    pub shutter: f64,
    pub max_samples: u32,
    pub start_threshold: f64,
    pub split_threshold: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundKind {
    #[default]
    Color,
    Image,
    Gradient,
    Video,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Background {
    #[serde(default)]
    pub kind: BackgroundKind,
    /// A color, or the image's or video's path.
    #[serde(default = "black")]
    pub value: String,
    pub gradient: Option<Gradient>,
    #[serde(default)]
    pub gradient_keys: Vec<GradientKey>,
    /// Shown where the video is not.
    pub poster: Option<String>,
    #[serde(default = "one")]
    pub video_rate: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GradientKey {
    pub t: f64,
    pub gradient: Gradient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    #[default]
    Linear,
    Radial,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Gradient {
    #[serde(default)]
    pub kind: GradientKind,
    pub stops: Vec<GradientStop>,
    /// CSS degrees: 0 points up, 90 right.
    #[serde(default = "down")]
    pub angle: f64,
    /// Fractions of the box.
    #[serde(default = "middle")]
    pub center: [f64; 2],
    /// Fraction of half the box's diagonal.
    #[serde(default = "one")]
    pub radius: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GradientStop {
    pub offset: f64,
    pub color: Rgb,
}

/// `#rgb` or `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Rgb(pub [u8; 3]);

impl TryFrom<String> for Rgb {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        match rgba(&s) {
            Some([r, g, b, 255]) if s.len() == 4 || s.len() == 7 => Ok(Rgb([r, g, b])),
            _ => Err(format!("{s:?} is not #rgb or #rrggbb")),
        }
    }
}

/// A CSS hex color of 3, 4, 6 or 8 digits.
pub fn rgba(s: &str) -> Option<[u8; 4]> {
    let digits: Vec<u8> = s.strip_prefix('#')?.chars().map(|c| Some(c.to_digit(16)? as u8)).collect::<Option<_>>()?;
    let mut out = [255; 4];
    match digits.len() {
        3 | 4 => out.iter_mut().zip(&digits).for_each(|(o, d)| *o = d * 17),
        6 | 8 => out.iter_mut().zip(digits.chunks(2)).for_each(|(o, d)| *o = d[0] * 16 + d[1]),
        _ => return None,
    }
    Some(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Element {
    pub id: String,
    pub kind: Kind,
    pub canonical: Canonical,
    /// First and last frame it shows on.
    pub visible: [i64; 2],
    #[serde(default)]
    pub tracks: BTreeMap<Prop, Track>,
    #[serde(default = "zero")]
    pub z: Track,
    /// `"3d"`: a sprite whose model is still to be made. Until then it does not tilt.
    pub pending_asset: Option<String>,
    /// CSS `filter`: blur, brightness and saturate tracks.
    pub filter: Option<Filter>,
    /// CSS `box-shadow` list; outer shadows behind the element, inset ones behind its content.
    #[serde(default)]
    pub shadow: Vec<Shadow>,
    /// CSS `mix-blend-mode`.
    pub blend: Option<Blend>,
    /// CSS `clip-path`: a static stage-space box or a circle with a track radius.
    pub clip: Option<Clip>,
    /// CSS `backdrop-filter: blur(px)`.
    pub backdrop_blur: Option<f64>,
    /// SVG view box and paths (`Kind::Svg`).
    #[serde(default)]
    pub svg: Option<Svg>,
    /// Layout facts for `aes inspect`; drawing ignores them.
    pub qc: Option<Qc>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Svg {
    /// `[min_x, min_y, width, height]`, with width and height over 0.
    pub view_box: [f64; 4],
    pub paths: Vec<SvgPath>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SvgPath {
    pub d: String,
    /// `"none"` or a hex color of 3, 4, 6 or 8 digits.
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default = "one")]
    pub stroke_width: f64,
    #[serde(default)]
    pub line_cap: LineCap,
    #[serde(default)]
    pub line_join: LineJoin,
    /// `"none"` (default) or a hex color of 3, 4, 6 or 8 digits.
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub dash: Option<SvgDash>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SvgDash {
    /// A single SVG `stroke-dasharray` length: drawn as `[len, len]`.
    #[serde(default)]
    pub len: f64,
    /// The gap after `len`; defaults to `len` when absent.
    #[serde(default)]
    pub gap: Option<f64>,
    /// An explicit `stroke-dasharray`; overrides `len` and `gap` when present.
    #[serde(default)]
    pub pattern: Option<Vec<f64>>,
    /// Animated `stroke-dashoffset` in view box units.
    #[serde(default)]
    pub offset: Option<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Filter {
    pub blur: Option<Track>,
    pub brightness: Option<Track>,
    pub saturate: Option<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Shadow {
    #[serde(default)]
    pub dx: f64,
    #[serde(default)]
    pub dy: f64,
    #[serde(default)]
    pub blur: f64,
    #[serde(default)]
    pub spread: f64,
    pub color: String,
    #[serde(default)]
    pub inset: bool,
    #[serde(default = "one")]
    pub opacity: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    #[default]
    Normal,
    Screen,
    Overlay,
    Multiply,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Clip {
    /// `[x, y, width, height]` in stage pixels, optionally rounded.
    Inset {
        rect: [f64; 4],
        #[serde(default)]
        round: f64,
    },
    /// A circle in stage pixels with an animated radius.
    Circle { cx: f64, cy: f64, radius: Track },
}

#[derive(Debug, Clone, Deserialize)]
pub struct Qc {
    #[serde(default)]
    pub text: bool,
    #[serde(default)]
    pub words: usize,
    #[serde(default)]
    pub size_px: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Sprite,
    Ui,
    #[serde(rename = "3d")]
    Model,
    Group,
    Svg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Prop {
    X,
    Y,
    Sx,
    Sy,
    Rot,
    Skx,
    /// Always 0: Keepframe's own page ignores it.
    Sky,
    Opacity,
    Reveal,
    Rx,
    Ry,
    /// Letter spacing in em; rest is 0.
    Tracking,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Track {
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Key {
    /// In frames.
    pub t: f64,
    pub v: f64,
    /// A CSS cubic Bézier from this key to the next; without one, a straight line.
    pub ease: Option<[f64; 4]>,
}

/// An element at rest: its box, and what fills it.
#[derive(Debug, Clone, Deserialize)]
pub struct Canonical {
    pub width: f64,
    pub height: f64,
    /// The point its `x` and `y` place and it turns about, as fractions of the box.
    #[serde(default = "middle")]
    pub anchor: [f64; 2],
    pub texture: Option<String>,
    pub text: Option<String>,
    pub font: Option<Font>,
    pub color: Option<String>,
    pub model: Option<String>,
    pub style: Option<TextStyle>,
    pub video: Option<String>,
    #[serde(default = "one")]
    pub video_rate: f64,
    pub glyphs: Option<Glyphs>,
    /// Text that changes over time: the last step at or before a frame is what it says.
    #[serde(default)]
    pub text_steps: Vec<TextStep>,
    /// Letter spacing in em as a track (blur_title).
    pub tracking: Option<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TextStep {
    pub t: f64,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Font {
    pub family_guess: String,
    pub weight: f64,
    pub size_px: f64,
    pub source: Source,
    /// A font file beside the scene.
    pub file: Option<String>,
    /// The family of what this one has no glyph for.
    pub fallback: Option<String>,
    pub fallback_weight: Option<f64>,
    pub fallback_scale: f64,
}

impl Default for Font {
    fn default() -> Font {
        Font {
            family_guess: "sans-serif".into(),
            weight: 400.0,
            size_px: 32.0,
            source: Source::Generic,
            file: None,
            fallback: None,
            fallback_weight: None,
            fallback_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Bundled,
    Uploaded,
    System,
    #[default]
    Generic,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub fill: Option<Gradient>,
    pub fade: Option<Fade>,
    pub effects: Vec<Effect>,
    pub tracking_em: f64,
    pub shear_deg: f64,
    pub dx: f64,
    pub dy: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Fade {
    #[serde(default = "down")]
    pub angle: f64,
    pub stops: Vec<AlphaStop>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlphaStop {
    pub offset: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    Stroke,
    Shadow,
    Glow,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Effect {
    pub kind: EffectKind,
    pub color: String,
    #[serde(default = "one")]
    pub opacity: f64,
    /// How far a stroke reaches past the glyph.
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub dx: f64,
    #[serde(default)]
    pub dy: f64,
    /// A CSS blur radius: twice the Gaussian's deviation.
    #[serde(default)]
    pub blur: f64,
}

/// Glyphs that come in one after another, each a column of the box.
#[derive(Debug, Clone, Deserialize)]
pub struct Glyphs {
    /// Their centers, as fractions of the box's width.
    pub x: Vec<f64>,
    /// Frames after the element's first that each starts at.
    pub delays: Vec<f64>,
    /// Frames each takes.
    #[serde(default = "one")]
    pub ramp: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiModel {
    #[serde(default)]
    pub components: Vec<UiComponent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiKind {
    Nav,
    Card,
    Button,
    List,
    Table,
    Chart,
    Generic,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiComponent {
    pub id: String,
    pub kind: UiKind,
    /// x0, y0, x1, y1
    pub bbox: [f64; 4],
    pub text: Option<String>,
    #[serde(default)]
    pub props: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub children: Vec<UiComponent>,
    #[serde(default)]
    pub states: Vec<UiState>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiState {
    /// First and last.
    pub frames: [i64; 2],
    #[serde(default)]
    pub state: serde_json::Map<String, serde_json::Value>,
}

fn one() -> f64 {
    1.0
}
fn down() -> f64 {
    180.0
}
fn middle() -> [f64; 2] {
    [0.5, 0.5]
}
fn black() -> String {
    "#000000".into()
}
fn zero() -> Track {
    Track { keys: vec![Key { t: 0.0, v: 0.0, ease: None }] }
}

fn ascending(ts: impl IntoIterator<Item = f64>) -> bool {
    let ts: Vec<f64> = ts.into_iter().collect();
    ts.windows(2).all(|w| w[0] < w[1])
}

impl Track {
    fn check(&self) -> Result<(), String> {
        if self.keys.is_empty() || !ascending(self.keys.iter().map(|k| k.t)) {
            return Err("a track has at least one key, and its keys go up in time".into());
        }
        Ok(())
    }

    /// `/2` fields: their keys must also be finite numbers.
    fn check_finite(&self) -> Result<(), String> {
        self.check()?;
        if !self.keys.iter().all(|k| k.t.is_finite() && k.v.is_finite()) {
            return Err("a track's keys are finite numbers".into());
        }
        Ok(())
    }
}

impl Gradient {
    fn check(&self) -> Result<(), String> {
        if self.stops.len() < 2 || self.stops.windows(2).any(|w| w[0].offset > w[1].offset) || self.radius <= 0.0 {
            return Err("a gradient has two stops or more, in order, and a radius over 0".into());
        }
        Ok(())
    }
}

/// Reads `d` as a path whose points stay finite and within a million view box diagonals of
/// `view_box`'s corner, and returns it with its control polygon's length: an upper bound on the
/// curve's length that is cheap enough for hostile input.
pub(crate) fn load_path(d: &str, view_box: [f64; 4]) -> Result<(BezPath, f64), String> {
    let path = BezPath::from_svg(d).map_err(|e| format!("path data {d:?}: {e}"))?;
    let [vx, vy, vw, vh] = view_box;
    let reach = PATH_REACH * vw.hypot(vh).max(1.0);
    let inside =
        |p: Point| p.x.is_finite() && p.y.is_finite() && (p.x - vx).abs() <= reach && (p.y - vy).abs() <= reach;
    let outside = || format!("path data {d:?} is not finite or reaches over {PATH_REACH:.0} view boxes away");
    let chord = |a: Point, b: Point| (b - a).hypot();
    let mut length = 0.0;
    let (mut last, mut start) = (Point::ZERO, Point::ZERO);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if !inside(p) {
                    return Err(outside());
                }
                last = p;
                start = p;
            }
            PathEl::LineTo(p) => {
                if !inside(p) {
                    return Err(outside());
                }
                length += chord(last, p);
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                if !inside(c) || !inside(p) {
                    return Err(outside());
                }
                length += chord(last, c) + chord(c, p);
                last = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                if !inside(c1) || !inside(c2) || !inside(p) {
                    return Err(outside());
                }
                length += chord(last, c1) + chord(c1, c2) + chord(c2, p);
                last = p;
            }
            PathEl::ClosePath => {
                length += chord(last, start);
                last = start;
            }
        }
    }
    if !length.is_finite() {
        return Err(format!("path data {d:?} is too long"));
    }
    Ok((path, length))
}

impl Svg {
    fn check(&self) -> Result<(), String> {
        let [_, _, w, h] = self.view_box;
        if !self.view_box.iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
            return Err(format!(
                "`view_box` is [min_x, min_y, width, height] with finite sides over 0 (got {:?})",
                self.view_box
            ));
        }
        self.paths.iter().try_for_each(|p| p.check(self.view_box))
    }
}

impl SvgPath {
    fn check(&self, view_box: [f64; 4]) -> Result<(), String> {
        let (_, length) = load_path(&self.d, view_box)?;
        for (name, color) in [("stroke", &self.stroke), ("fill", &self.fill)] {
            if let Some(s) = color
                && s != "none"
                && rgba(s).is_none()
            {
                return Err(format!("`{name}` is \"none\" or a hex color like #5b6cff (got {s:?})"));
            }
        }
        if !self.stroke_width.is_finite() || self.stroke_width < 0.0 {
            return Err(format!("`stroke_width` is a finite number 0 or more (got {})", self.stroke_width));
        }
        if !self.opacity.is_finite() {
            return Err(format!("`opacity` is a finite number (got {})", self.opacity));
        }
        if let Some(dash) = &self.dash {
            dash.check(length)?;
        }
        Ok(())
    }
}

impl SvgDash {
    /// The pattern and its period, refusing lengths that would cut a path `length` long into more
    /// than `MAX_DASHES` dashes.
    pub(crate) fn resolved(&self, length: f64) -> Result<(Vec<f64>, f64), String> {
        if let Some(gap) = self.gap
            && (!gap.is_finite() || gap < 0.0)
        {
            return Err(format!("a dash `gap` is a finite number 0 or more (got {gap})"));
        }
        let pattern = match &self.pattern {
            Some(pattern) if !pattern.is_empty() => {
                if !pattern.iter().all(|v| v.is_finite() && *v >= 0.0) {
                    return Err("a dash `pattern` has finite lengths, none negative".into());
                }
                pattern.clone()
            }
            Some(_) => return Err("a dash `pattern` has at least one length".into()),
            None => {
                if !self.len.is_finite() || self.len <= 0.0 {
                    return Err(format!("a dash `len` is a finite number over 0 (got {})", self.len));
                }
                vec![self.len, self.gap.unwrap_or(self.len)]
            }
        };
        let period: f64 = pattern.iter().sum();
        if !period.is_finite() || period <= 0.0 {
            return Err("a dash pattern sums to a finite number over 0".into());
        }
        if length / period > MAX_DASHES {
            return Err(format!(
                "a dash pattern of period {period} cuts a path {length} long into over {MAX_DASHES:.0} dashes"
            ));
        }
        Ok((pattern, period))
    }

    fn check(&self, length: f64) -> Result<(), String> {
        self.resolved(length)?;
        if let Some(offset) = &self.offset {
            offset.check_finite()?;
        }
        Ok(())
    }
}

impl Element {
    fn check(&self) -> Result<(), String> {
        let c = &self.canonical;
        if ![c.width, c.height].iter().all(|s| (0.0..=MAX_SIDE).contains(s)) {
            return Err(format!("its box is {}x{}; a side is 0 to {MAX_SIDE} pixels", c.width, c.height));
        }
        if self.visible[0] > self.visible[1] {
            return Err("`visible` ends before it starts".into());
        }
        if c.video_rate <= 0.0 {
            return Err("`video_rate` is not over 0".into());
        }
        self.tracks.values().chain([&self.z]).try_for_each(Track::check)?;
        if let Some(t) = self.tracks.get(&Prop::Tracking) {
            t.check_finite()?;
        }
        if let Some(t) = &c.tracking {
            t.check_finite()?;
        }
        if !c.text_steps.iter().all(|s| s.t.is_finite()) || c.text_steps.windows(2).any(|w| w[0].t > w[1].t) {
            return Err("`text_steps` have finite times in order".into());
        }
        if self.qc.as_ref().is_some_and(|q| !q.size_px.is_finite()) {
            return Err("`qc` has a finite `size_px`".into());
        }
        for s in &self.shadow {
            let finite = [s.dx, s.dy, s.blur, s.spread, s.opacity].iter().all(|v| v.is_finite());
            if !finite || rgba(&s.color).is_none() {
                return Err(format!("a shadow has finite numbers and a color like #00000073 (got {:?})", s.color));
            }
        }
        if let Some(clip) = &self.clip {
            match clip {
                Clip::Inset { rect: [x, y, w, h], round } => {
                    let finite =
                        [x, y, w, h, round].iter().all(|v| v.is_finite()) && (x + w).is_finite() && (y + h).is_finite();
                    if !finite || *w < 0.0 || *h < 0.0 || *round < 0.0 {
                        return Err("an inset clip has a finite rect [x, y, w, h] with w, h and round 0 or more".into());
                    }
                }
                Clip::Circle { cx, cy, radius } => {
                    if !cx.is_finite() || !cy.is_finite() {
                        return Err("a circle clip has a finite center".into());
                    }
                    radius.check_finite()?;
                }
            }
        }
        if c.font.as_ref().is_some_and(|f| f.size_px <= 0.0) {
            return Err("`size_px` is not over 0".into());
        }
        if let Some(g) = &c.glyphs
            && (g.x.is_empty() || g.x.len() != g.delays.len() || g.x.windows(2).any(|w| w[0] > w[1]) || g.ramp < 1.0)
        {
            return Err("`glyphs` has one delay for each center, centers in order, and a ramp of 1 or more".into());
        }
        if let Some(style) = &c.style {
            style.fill.as_ref().map_or(Ok(()), Gradient::check)?;
            if style.fade.as_ref().is_some_and(|f| f.stops.is_empty()) {
                return Err("a fade has stops".into());
            }
        }
        Ok(())
    }

    /// Filter and backdrop blur, reported under `COMP007`.
    fn check_filter(&self) -> Result<(), String> {
        if let Some(b) = self.backdrop_blur
            && (!b.is_finite() || b < 0.0)
        {
            return Err("`backdrop_blur` is a finite number of pixels, 0 or more".into());
        }
        let Some(f) = &self.filter else { return Ok(()) };
        for (name, track, least) in
            [("blur", &f.blur, 0.0), ("brightness", &f.brightness, 0.0), ("saturate", &f.saturate, 0.0)]
        {
            if let Some(t) = track {
                t.check_finite()?;
                if t.keys.iter().any(|k| k.v < least) {
                    return Err(format!("filter `{name}` keys are {least} or more"));
                }
            }
        }
        Ok(())
    }

    /// The SVG payload, reported under `COMP008`.
    fn check_svg(&self) -> Result<(), String> {
        match &self.svg {
            Some(svg) => svg.check(),
            None if self.kind == Kind::Svg => Err("an `svg` element needs an `svg` object".into()),
            None => Ok(()),
        }
    }
}

impl Scene {
    pub fn from_value(value: serde_json::Value) -> Result<Scene, Vec<Diagnostic>> {
        let bad = |at: Option<String>, why: String| vec![Diagnostic::new(&BAD_SCENE, at, why)];
        let scene: Scene = serde_json::from_value(value).map_err(|e| bad(None, e.to_string()))?;
        if !SCHEMAS.contains(&scene.schema.as_str()) {
            return Err(bad(None, format!("the schema is {:?}, not one of {SCHEMAS:?}", scene.schema)));
        }
        if !scene.size.iter().all(|s| (1..=MAX_SIDE as u32).contains(s)) {
            return Err(bad(None, format!("`size` is {:?}; a side is 1 to {MAX_SIDE} pixels", scene.size)));
        }
        let drawable = scene.fps > 0.0 && scene.fps <= 1000.0 && (1..=MAX_FRAMES).contains(&scene.frames);
        if !drawable {
            let most = format!("up to {MAX_FRAMES} frames at up to 1000 fps can be drawn");
            return Err(bad(None, format!("{} frames at {} fps: {most}", scene.frames, scene.fps)));
        }
        let bg = &scene.background;
        let background = || -> Result<(), String> {
            if bg.kind == BackgroundKind::Gradient && bg.gradient.is_none() && bg.gradient_keys.is_empty() {
                return Err("a gradient background needs a gradient".into());
            }
            if bg.kind == BackgroundKind::Color && rgba(&bg.value).is_none_or(|[.., a]| a < 255) {
                return Err(format!("{:?} is not an opaque color like #102030", bg.value));
            }
            if !ascending(bg.gradient_keys.iter().map(|k| k.t)) || bg.video_rate <= 0.0 {
                return Err("gradient keys go up in time, and `video_rate` is over 0".into());
            }
            bg.gradient.iter().chain(bg.gradient_keys.iter().map(|k| &k.gradient)).try_for_each(Gradient::check)
        };
        background().map_err(|e| bad(Some("#background".into()), e))?;
        let post = || -> Result<(), String> {
            let Some(post) = &scene.post else { return Ok(()) };
            if let Some(g) = &post.grain
                && (!g.amount.is_finite() || g.amount < 0.0 || g.variants == 0)
            {
                return Err("`grain` has a finite amount 0 or more and at least one variant".into());
            }
            if let Some(v) = &post.vignette
                && (!v.amount.is_finite() || v.amount < 0.0)
            {
                return Err("`vignette` has a finite amount 0 or more".into());
            }
            Ok(())
        };
        post().map_err(|e| bad(Some("#post".into()), e))?;
        let motion = || -> Result<(), String> {
            let Some(m) = &scene.motion_blur else { return Ok(()) };
            let fine = m.shutter.is_finite()
                && m.shutter >= 0.0
                && (1..=MAX_SAMPLES).contains(&m.max_samples)
                && m.start_threshold.is_finite()
                && m.start_threshold >= 0.0
                && m.split_threshold.is_finite()
                && m.split_threshold >= 0.0;
            if !fine {
                return Err(format!(
                    "motion blur has a finite shutter and thresholds 0 or more, and 1 to {MAX_SAMPLES} samples"
                ));
            }
            Ok(())
        };
        motion().map_err(|e| bad(Some("#motion_blur".into()), e))?;
        let mut ids = std::collections::BTreeSet::new();
        for e in &scene.elements {
            e.check().map_err(|why| bad(Some(e.id.clone()), why))?;
            e.check_filter().map_err(|why| vec![Diagnostic::new(&BAD_FILTER, Some(e.id.clone()), why)])?;
            e.check_svg().map_err(|why| vec![Diagnostic::new(&BAD_SVG, Some(e.id.clone()), why)])?;
            if !ids.insert(&e.id) {
                return Err(bad(Some(e.id.clone()), "two elements have this id".into()));
            }
        }
        Ok(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn with(at: &str, value: Value) -> Result<Scene, Vec<Diagnostic>> {
        let mut scene = json!({
            "schema": SCHEMAS[0], "id": "s", "size": [64, 36], "fps": 29.97, "frames": 30,
            "background": {"kind": "color", "value": "#102030"},
            "elements": [{
                "id": "a", "kind": "text", "visible": [0, 29],
                "canonical": {"width": 10, "height": 10, "text": "a", "font": {"size_px": 9}},
                "tracks": {"x": {"keys": [{"t": 0, "v": 1.0}, {"t": 9, "v": 2.0}]}},
            }],
        });
        *scene.pointer_mut(at).expect("the scene has it") = value;
        Scene::from_value(scene)
    }

    #[test]
    fn what_keepframe_leaves_out_is_its_default() {
        let bg = with("/background", json!({})).unwrap().background;
        assert_eq!((bg.kind, bg.value.as_str()), (BackgroundKind::Color, "#000000"));
        let gradient = json!({"stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        let bg = with("/background", json!({"kind": "gradient", "gradient": gradient})).unwrap().background;
        assert_eq!(bg.gradient.unwrap().kind, GradientKind::Linear);
    }

    #[test]
    fn a_scene_that_cannot_be_drawn_is_refused_where_it_is_wrong() {
        assert!(with("/id", json!("t")).is_ok());
        let element = "/elements/0";
        for (at, value, blamed) in [
            ("/schema", json!("keepframe.scene/3"), None),
            ("/size", json!([0, 36]), None),
            ("/size", json!([64, 1_000_000]), None),
            ("/fps", json!(0), None),
            ("/frames", json!(0), None),
            ("/frames", json!(1_000_000_000_000u64), None),
            ("/background", json!({"kind": "gradient", "value": ""}), Some("#background")),
            ("/background/value", json!("url(x)"), Some("#background")),
            ("/background/value", json!("#10203080"), Some("#background")),
            (&format!("{element}/visible"), json!([9, 3]), Some("a")),
            (&format!("{element}/canonical/width"), json!(-1), Some("a")),
            (&format!("{element}/canonical/font/size_px"), json!(0), Some("a")),
            (&format!("{element}/tracks/x/keys/1/t"), json!(0), Some("a")),
            (&format!("{element}/tracks/x/keys"), json!([]), Some("a")),
        ] {
            let found = with(at, value.clone()).err().unwrap_or_else(|| panic!("{at} = {value} is taken"));
            assert_eq!((found[0].code.as_str(), found[0].at.as_deref()), ("COMP001", blamed), "{at} = {value}");
        }
    }

    fn put(root: &mut Value, at: &str, value: Value) {
        let parts: Vec<&str> = at.trim_start_matches('/').split('/').collect();
        let mut cur = root;
        for (i, part) in parts.iter().enumerate() {
            if i + 1 == parts.len() {
                match cur {
                    Value::Object(map) => {
                        map.insert((*part).into(), value);
                    }
                    Value::Array(arr) => {
                        arr[part.parse::<usize>().unwrap()] = value;
                    }
                    _ => panic!("{at} has no container at {part}"),
                }
                return;
            }
            let key = *part;
            cur = match cur {
                Value::Object(map) => map.entry(key.to_owned()).or_insert_with(|| json!({})),
                Value::Array(arr) => &mut arr[key.parse::<usize>().unwrap()],
                _ => panic!("{at} has a container at {key}"),
            };
        }
    }

    fn with2(at: &str, value: Value) -> Result<Scene, Vec<Diagnostic>> {
        let mut scene = json!({
            "schema": "keepframe.scene/2", "id": "s", "size": [64, 36], "fps": 29.97, "frames": 30,
            "background": {"kind": "color", "value": "#102030"},
            "elements": [{
                "id": "a", "kind": "text", "visible": [0, 29],
                "canonical": {"width": 10, "height": 10, "text": "a", "font": {"size_px": 9}},
                "tracks": {"x": {"keys": [{"t": 0, "v": 1.0}, {"t": 9, "v": 2.0}]}},
            }],
        });
        put(&mut scene, at, value);
        Scene::from_value(scene)
    }

    #[test]
    fn a_scene_two_parses_the_launch_fields() {
        let element = json!({
            "id": "e", "kind": "sprite", "visible": [0, 29],
            "canonical": {
                "width": 100, "height": 50, "text": "5", "font": {"family_guess": "Inter", "size_px": 20},
                "text_steps": [{"t": 5, "text": "0"}, {"t": 10, "text": "5"}],
                "tracking": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 0.2}]},
            },
            "tracks": {"tracking": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 0.1}]}},
            "filter": {
                "blur": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 8.0}]},
                "brightness": {"keys": [{"t": 0, "v": 1.0}]},
                "saturate": {"keys": [{"t": 0, "v": 0.5}]},
            },
            "shadow": [
                {"dx": 0, "dy": 4, "blur": 8, "spread": 1, "color": "#00000080", "inset": false, "opacity": 0.5},
                {"dx": 1, "dy": -1, "blur": 2, "spread": 0, "color": "#00000040", "inset": true},
            ],
            "blend": "screen",
            "clip": {"kind": "inset", "rect": [10, 12, 30, 20], "round": 6.0},
            "backdrop_blur": 12.0,
            "qc": {"text": true, "words": 2, "size_px": 22.5},
        });
        let circle = json!({
            "id": "c", "kind": "sprite", "visible": [0, 29],
            "canonical": {"width": 10, "height": 10},
            "clip": {"kind": "circle", "cx": 32.0, "cy": 18.0,
                     "radius": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 12.0}]}},
        });
        let file = json!({
            "schema": "keepframe.scene/2", "id": "s", "size": [64, 36], "fps": 30, "frames": 30,
            "background": {"kind": "color", "value": "#102030"},
            "post": {"grain": {"amount": 0.05, "seed": 1234567, "variants": 6, "blend": "overlay"},
                     "vignette": {"amount": 0.35}},
            "motion_blur": {"shutter": 0.5, "max_samples": 16, "start_threshold": 0.002, "split_threshold": 0.004},
            "elements": [element, circle],
        });
        let scene = Scene::from_value(file).unwrap();
        let post = scene.post.unwrap();
        assert_eq!(
            post.grain.as_ref().map(|g| (g.amount, g.seed, g.variants, g.blend)),
            Some((0.05, 1234567, 6, Some(Blend::Overlay)))
        );
        assert_eq!(post.vignette.unwrap().amount, 0.35);
        let mb = scene.motion_blur.unwrap();
        assert_eq!((mb.shutter, mb.max_samples, mb.start_threshold, mb.split_threshold), (0.5, 16, 0.002, 0.004));
        let e = &scene.elements[0];
        assert!(e.filter.as_ref().unwrap().blur.is_some());
        assert_eq!(e.shadow.len(), 2);
        assert!(!e.shadow[0].inset && e.shadow[0].opacity == 0.5);
        assert!(e.shadow[1].inset && e.shadow[1].opacity == 1.0);
        assert_eq!(e.blend, Some(Blend::Screen));
        assert!(matches!(e.clip, Some(Clip::Inset { rect: [10.0, 12.0, 30.0, 20.0], round: 6.0 })));
        assert_eq!(e.backdrop_blur, Some(12.0));
        let qc = e.qc.as_ref().unwrap();
        assert_eq!((qc.text, qc.words, qc.size_px), (true, 2, 22.5));
        assert_eq!(e.canonical.text_steps.len(), 2);
        assert!(e.canonical.tracking.is_some());
        assert!(e.tracks.contains_key(&Prop::Tracking));
        assert!(matches!(scene.elements[1].clip, Some(Clip::Circle { cx: 32.0, cy: 18.0, .. })));
    }

    #[test]
    fn a_bad_filter_is_refused_under_its_own_code() {
        use crate::BAD_FILTER;
        for (at, value) in [
            ("/elements/0/filter", json!({"blur": {"keys": [{"t": 0, "v": -1.0}]}})),
            ("/elements/0/filter", json!({"brightness": {"keys": [{"t": 0, "v": -0.5}]}})),
            ("/elements/0/filter", json!({"saturate": {"keys": []}})),
            ("/elements/0/backdrop_blur", json!(-2.0)),
        ] {
            let found = with2(at, value.clone()).err().unwrap_or_else(|| panic!("{at} = {value} is taken"));
            assert_eq!((found[0].code.as_str(), found[0].at.as_deref()), (BAD_FILTER.id, Some("a")), "{at} = {value}");
        }
    }

    #[test]
    fn scene_two_fields_are_checked_where_they_are_wrong() {
        for (at, value, blamed) in [
            ("/elements/0/shadow", json!([{"dx": 0, "dy": 1, "blur": 2, "spread": 0, "color": "not-a-color"}]), "a"),
            ("/elements/0/clip", json!({"kind": "inset", "rect": [0, 0, -1, 5]}), "a"),
            ("/elements/0/clip", json!({"kind": "inset", "rect": [0, 0, 5, 5], "round": -1}), "a"),
            ("/elements/0/clip", json!({"kind": "circle", "cx": 1, "cy": 2, "radius": {"keys": []}}), "a"),
            ("/elements/0/canonical/text_steps", json!([{"t": 5, "text": "a"}, {"t": 3, "text": "b"}]), "a"),
            ("/elements/0/tracks/tracking", json!({"keys": []}), "a"),
            ("/post", json!({"grain": {"amount": -1, "seed": 1, "variants": 6}}), "#post"),
            ("/post", json!({"grain": {"amount": 0.1, "seed": 1, "variants": 0}}), "#post"),
            ("/post", json!({"vignette": {"amount": -0.1}}), "#post"),
            (
                "/motion_blur",
                json!({"shutter": 0.5, "max_samples": 0, "start_threshold": 0.0, "split_threshold": 0.0}),
                "#motion_blur",
            ),
            (
                "/motion_blur",
                json!({"shutter": -0.5, "max_samples": 4, "start_threshold": 0.0, "split_threshold": 0.0}),
                "#motion_blur",
            ),
            (
                "/motion_blur",
                json!({"shutter": 0.5, "max_samples": 257, "start_threshold": 0.0, "split_threshold": 0.0}),
                "#motion_blur",
            ),
        ] {
            let found = with2(at, value.clone()).err().unwrap_or_else(|| panic!("{at} = {value} is taken"));
            assert_eq!((found[0].code.as_str(), found[0].at.as_deref()), ("COMP001", Some(blamed)), "{at} = {value}");
        }
    }

    #[test]
    fn a_bad_svg_is_refused_under_its_own_code() {
        let scene = |svg: Option<Value>| {
            let mut element = json!({
                "id": "a", "kind": "svg", "visible": [0, 29],
                "canonical": {"width": 10, "height": 10},
            });
            if let Some(svg) = svg {
                element["svg"] = svg;
            }
            Scene::from_value(json!({
                "schema": "keepframe.scene/2", "id": "s", "size": [64, 36], "fps": 30, "frames": 30,
                "background": {"kind": "color", "value": "#102030"},
                "elements": [element],
            }))
        };
        let good = json!({"view_box": [0, 0, 24, 24], "paths": [{"d": "M0 0L10 10", "stroke": "#fff"}]});
        assert!(scene(Some(good)).is_ok());
        for (why, svg) in [
            ("missing svg", None),
            ("bad path data", Some(json!({"view_box": [0, 0, 24, 24], "paths": [{"d": "M 0 0 L"}]}))),
            ("zero width view box", Some(json!({"view_box": [0, 0, 0, 24], "paths": [{"d": "M0 0L1 1"}]}))),
            (
                "invalid stroke color",
                Some(json!({"view_box": [0, 0, 24, 24], "paths": [{"d": "M0 0L1 1", "stroke": "red"}]})),
            ),
            (
                "negative dash len",
                Some(json!({"view_box": [0, 0, 24, 24],
                    "paths": [{"d": "M0 0L1 1", "dash": {"len": -5.0}}]})),
            ),
        ] {
            let found = scene(svg).err().unwrap_or_else(|| panic!("{why} is accepted"));
            assert_eq!((found[0].code.as_str(), found[0].at.as_deref()), (BAD_SVG.id, Some("a")), "{why}");
        }
    }

    #[test]
    fn hostile_dashes_and_paths_are_refused_quickly() {
        let scene = |path: Value| {
            Scene::from_value(json!({
                "schema": "keepframe.scene/2", "id": "s", "size": [64, 36], "fps": 30, "frames": 30,
                "background": {"kind": "color", "value": "#102030"},
                "elements": [{
                    "id": "a", "kind": "svg", "visible": [0, 29],
                    "canonical": {"width": 10, "height": 10},
                    "svg": {"view_box": [0, 0, 24, 24], "paths": [path]},
                }],
            }))
        };
        for (why, path) in [
            ("tiny dash len", json!({"d": "M0 0L10 0", "stroke": "#fff", "dash": {"len": 1e-300}})),
            ("huge path", json!({"d": "M0 0L1000000000000 0", "stroke": "#fff"})),
            ("huge quadratic control", json!({"d": "M0 0Q1000000000 1000000000 10 0", "stroke": "#fff"})),
            ("long path with tiny dash", json!({"d": "M0 0L1000000 0", "stroke": "#fff", "dash": {"len": 0.01}})),
            ("tiny dash pattern", json!({"d": "M0 0L100 0", "stroke": "#fff", "dash": {"pattern": [1e-300, 0.0]}})),
        ] {
            let found = scene(path).err().unwrap_or_else(|| panic!("{why} is accepted"));
            assert_eq!((found[0].code.as_str(), found[0].at.as_deref()), (BAD_SVG.id, Some("a")), "{why}");
        }
        // A pattern alone is a valid dash, even without a `len`.
        let good = json!({"d": "M0 0L10 0", "stroke": "#fff", "dash": {"pattern": [4.0, 2.0]}});
        assert!(scene(good).is_ok(), "a pattern-only dash is accepted");
    }
}
