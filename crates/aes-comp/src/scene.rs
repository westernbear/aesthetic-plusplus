//! `keepframe.scene/1` as Keepframe `f897b18` saves it (`keepframe/ir/schema.py`), as far as the
//! picture depends on it. Fields that only its editor reads are ignored.

use crate::BAD_SCENE;
use aes_ir::Diagnostic;
use serde::Deserialize;
use std::collections::BTreeMap;

const SCHEMA: &str = "keepframe.scene/1";
/// The longest side of a frame or an element's box.
const MAX_SIDE: f64 = 16384.0;
/// Over two hours at 60 frames a second.
const MAX_FRAMES: u64 = 500_000;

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
}

#[derive(Debug, Clone, Deserialize)]
pub struct Track {
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, Deserialize)]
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
}

impl Gradient {
    fn check(&self) -> Result<(), String> {
        if self.stops.len() < 2 || self.stops.windows(2).any(|w| w[0].offset > w[1].offset) || self.radius <= 0.0 {
            return Err("a gradient has two stops or more, in order, and a radius over 0".into());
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
}

impl Scene {
    pub fn from_value(value: serde_json::Value) -> Result<Scene, Vec<Diagnostic>> {
        let bad = |at: Option<String>, why: String| vec![Diagnostic::new(&BAD_SCENE, at, why)];
        let scene: Scene = serde_json::from_value(value).map_err(|e| bad(None, e.to_string()))?;
        if scene.schema != SCHEMA {
            return Err(bad(None, format!("the schema is {:?}, not {SCHEMA:?}", scene.schema)));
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
        let mut ids = std::collections::BTreeSet::new();
        for e in &scene.elements {
            e.check().map_err(|why| bad(Some(e.id.clone()), why))?;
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
            "schema": SCHEMA, "id": "s", "size": [64, 36], "fps": 29.97, "frames": 30,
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
            ("/schema", json!("keepframe.scene/2"), None),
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
}
