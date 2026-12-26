//! `keepframe.scene/1` as Keepframe `f897b18` saves it (`keepframe/ir/schema.py`), the
//! additive `/2` compositor fields, and the `/3` unified motion-graphics fields compiled from
//! `aes-dsl` (`ae.comp(...)`). Fields that only an editor reads are ignored.

use crate::{BAD_FILTER, BAD_SCENE, BAD_SVG};
use aes_ir::Diagnostic;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use vello_cpu::kurbo::{BezPath, PathEl, Point};

/// `/1` is the base scene schema; `/2` adds optional compositor fields; `/3` adds groups,
/// 2D/2.5D camera, multi-shot timelines, audio, mattes, 2D VFX/shaders, kinetic typography,
/// Flex/Grid UI, cursor rigs, morphing, particles and embedded 3D `aes-ir::Scene` layers.
const SCHEMAS: [&str; 3] = ["keepframe.scene/1", "keepframe.scene/2", "keepframe.scene/3"];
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
    /// Optional 2D/2.5D virtual camera framing the scene (`/3`).
    #[serde(default)]
    pub camera: Option<Camera2d>,
    /// Lowest first where `z` ties.
    #[serde(default)]
    pub elements: Vec<Element>,
    /// Multi-shot timeline; when non-empty, shots play sequentially with transitions (`/3`).
    #[serde(default)]
    pub shots: Vec<Shot>,
    pub ui: Option<UiModel>,
    /// Audio tracks, SFX and VO clips muxed by ffmpeg (`/3`).
    #[serde(default)]
    pub audio: Vec<AudioClip>,
    /// Grain, vignette, bloom and color post pass.
    pub post: Option<Post>,
    /// Adaptive supersampling settings for motion blur.
    pub motion_blur: Option<MotionBlur>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Shot {
    pub id: String,
    pub frames: u64,
    #[serde(default)]
    pub background: Background,
    #[serde(default)]
    pub camera: Option<Camera2d>,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub ui: Option<UiModel>,
    #[serde(default)]
    pub post: Option<Post>,
    #[serde(default)]
    pub transition_in: Option<Transition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    #[default]
    Cut,
    Crossfade,
    MatchMove,
    Slide,
    Dip,
    WhipPan,
    ZoomThrough,
    Wipe,
    Flash,
    TileMatrix,
    HalftoneWave,
    MosaicRing,
    Iris,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Transition {
    #[serde(default)]
    pub kind: TransitionKind,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub direction: f64,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub ease: Option<[f64; 4]>,
    #[serde(default)]
    pub zoom_target: Option<[f64; 2]>,
    #[serde(default)]
    pub tile_size: Option<f64>,
    #[serde(default)]
    pub invert_flash: bool,
    pub reverse: Option<bool>,
    pub match_id: Option<String>,
}

impl Scene {
    /// Global start and effective overlap. The compositor has two inputs, so
    /// an incoming transition cannot consume a previous transition's frames.
    pub fn shot_spans(&self) -> Vec<(u64, u64)> {
        let (mut cursor, mut available) = (0u64, 0u64);
        self.shots
            .iter()
            .map(|shot| {
                let overlap = shot
                    .transition_in
                    .as_ref()
                    .filter(|t| t.kind != TransitionKind::Cut)
                    .map_or(0, |t| t.duration.min(shot.frames).min(available));
                let start = cursor.saturating_sub(overlap);
                available = shot.frames - overlap;
                cursor = start.saturating_add(shot.frames);
                (start, overlap)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioKind {
    #[default]
    Track,
    Sfx,
    Vo,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AudioClip {
    pub id: String,
    #[serde(default)]
    pub kind: AudioKind,
    pub path: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub trim_start: f64,
    #[serde(default)]
    pub trim_end: Option<f64>,
    #[serde(default = "one")]
    pub volume: f64,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default)]
    pub loop_audio: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CameraShake {
    pub amplitude: f64,
    #[serde(default)]
    pub rot_amplitude: f64,
    #[serde(default = "default_shake_freq")]
    pub frequency: f64,
    #[serde(default = "one_u64")]
    pub seed: u64,
    #[serde(default)]
    pub start: f64,
    #[serde(default = "big_frame")]
    pub end: f64,
    #[serde(default)]
    pub decay: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Camera2d {
    #[serde(default)]
    pub x: Option<Track>,
    #[serde(default)]
    pub y: Option<Track>,
    #[serde(default)]
    pub zoom: Option<Track>,
    #[serde(default)]
    pub roll: Option<Track>,
    #[serde(default)]
    pub rx: Option<Track>,
    #[serde(default)]
    pub ry: Option<Track>,
    #[serde(default = "middle")]
    pub anchor: [f64; 2],
    #[serde(default)]
    pub shake: Option<CameraShake>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Bloom {
    #[serde(default = "default_bloom_thresh")]
    pub threshold: f64,
    #[serde(default = "default_bloom_radius")]
    pub radius: f64,
    #[serde(default = "default_bloom_intensity")]
    pub intensity: f64,
    #[serde(default)]
    pub tint: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Post {
    pub grain: Option<Grain>,
    pub vignette: Option<Vignette>,
    #[serde(default)]
    pub bloom: Option<Bloom>,
    #[serde(default)]
    pub chromatic_aberration: Option<Track>,
    #[serde(default)]
    pub invert: Option<Track>,
    #[serde(default)]
    pub contrast: Option<Track>,
    #[serde(default)]
    pub saturation: Option<Track>,
    #[serde(default)]
    pub brightness: Option<Track>,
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

impl Default for Background {
    fn default() -> Self {
        Background {
            kind: BackgroundKind::Color,
            value: black(),
            gradient: None,
            gradient_keys: vec![],
            poster: None,
            video_rate: 1.0,
        }
    }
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
    pub color: Rgba,
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Rgba(pub [u8; 4]);

impl TryFrom<String> for Rgba {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        rgba(&s).map(Rgba).ok_or_else(|| format!("{s:?} is not #rgb, #rgba, #rrggbb or #rrggbbaa"))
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

fn deserialize_tracks<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<Prop, Track>, D::Error> {
    let raw: Option<BTreeMap<Prop, Option<Track>>> = Option::deserialize(d)?;
    Ok(raw.unwrap_or_default().into_iter().filter_map(|(k, v)| v.map(|t| (k, t))).collect())
}

fn deserialize_z<'de, D: Deserializer<'de>>(d: D) -> Result<Track, D::Error> {
    let raw: Option<Track> = Option::deserialize(d)?;
    Ok(raw.unwrap_or_else(zero))
}

#[derive(Debug, Clone, Deserialize)]
pub struct Element {
    pub id: String,
    pub kind: Kind,
    pub canonical: Canonical,
    /// First and last frame it shows on.
    pub visible: [i64; 2],
    #[serde(default, deserialize_with = "deserialize_tracks")]
    pub tracks: BTreeMap<Prop, Track>,
    #[serde(default = "zero", deserialize_with = "deserialize_z")]
    pub z: Track,
    /// `"3d"`: a sprite whose model is still to be made. Until then it does not tilt.
    pub pending_asset: Option<String>,
    /// CSS `filter`: blur, brightness, saturate and extended v3 tracks.
    pub filter: Option<Filter>,
    /// CSS `box-shadow` list; outer shadows behind the element, inset ones behind its content.
    #[serde(default)]
    pub shadow: Vec<Shadow>,
    /// CSS `mix-blend-mode` (+ additive/color-dodge/difference/exclusion in `/3`).
    pub blend: Option<Blend>,
    /// Stage-space or path/gradient clip mask.
    pub clip: Option<Clip>,
    /// CSS `backdrop-filter: blur(px)`.
    pub backdrop_blur: Option<f64>,
    /// SVG view box and paths (`Kind::Svg`).
    #[serde(default)]
    pub svg: Option<Svg>,
    /// Child elements inside `Kind::Group` (`/3`).
    #[serde(default)]
    pub children: Vec<Element>,
    /// When true on `Kind::Group`, clips children to the group's canonical box (`/3`).
    #[serde(default)]
    pub overflow_clip: bool,
    /// Rounded corner radius in local box pixels (`/3`).
    #[serde(default)]
    pub corner_radius: f64,
    /// Animated scroll offsets inside `Kind::Group` viewports (`/3`).
    #[serde(default)]
    pub scroll_x: Option<Track>,
    #[serde(default)]
    pub scroll_y: Option<Track>,
    /// Arbitrary track matte driven by another element (`/3`).
    #[serde(default)]
    pub matte: Option<TrackMatte>,
    /// Moves element along an SVG Bezier path with optional auto-orientation (`/3`).
    #[serde(default)]
    pub path_follow: Option<PathFollow>,
    /// Per-layer 2D optical VFX passes (`/3`).
    #[serde(default)]
    pub vfx: Vec<Vfx2d>,
    /// Procedural 2D shader payload (`Kind::Shader`, `/3`).
    #[serde(default)]
    pub shader: Option<ShaderSpec>,
    /// Regional adjustment layer payload (`Kind::Adjustment`, `/3`).
    #[serde(default)]
    pub adjustment: Option<AdjustmentSpec>,
    /// Morphing rounded shape & border-beam payload (`Kind::Shape`, `/3`).
    #[serde(default)]
    pub shape: Option<ShapeSpec>,
    /// Cursor rig payload (`Kind::Cursor`, `/3`).
    #[serde(default)]
    pub cursor: Option<CursorSpec>,
    /// Particle emitter payload (`Kind::Particles`, `/3`).
    #[serde(default)]
    pub particles: Option<ParticlesSpec>,
    /// Full 3D `aes-ir::Scene` embedded as a layer (`Kind::Model`, `/3`).
    #[serde(default)]
    pub scene_3d: Option<Box<aes_ir::Scene>>,
    #[serde(default)]
    pub scene_3d_time_offset: f64,
    #[serde(default)]
    pub shadow_catcher: bool,
    #[serde(default)]
    pub z_depth_split: Option<f64>,
    /// Dynamic 2D comp or video textures bound to 3D `ImageKey`s (`/3`).
    #[serde(default)]
    pub live_textures: Vec<LiveTexture>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LiveTexture {
    pub key: String,
    #[serde(default)]
    pub comp: Option<Box<Scene>>,
    #[serde(default)]
    pub video: Option<String>,
    #[serde(default = "one")]
    pub video_rate: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatteMode {
    #[default]
    Alpha,
    AlphaInvert,
    Luma,
    LumaInvert,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrackMatte {
    #[serde(default)]
    pub mode: MatteMode,
    pub source: Box<Element>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PathFollow {
    pub d: String,
    pub progress: Track,
    #[serde(default = "yes")]
    pub auto_orient: bool,
    #[serde(default)]
    pub offset_rot: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Vfx2d {
    #[serde(alias = "comp_vfx_bloom")]
    Bloom {
        #[serde(default = "default_bloom_thresh")]
        threshold: f64,
        #[serde(default = "default_bloom_radius")]
        radius: f64,
        #[serde(default = "default_bloom_intensity")]
        intensity: f64,
        #[serde(default)]
        tint: Option<String>,
    },
    #[serde(alias = "comp_vfx_sheen")]
    Sheen {
        #[serde(default = "default_sheen_angle")]
        angle: f64,
        #[serde(default = "default_sheen_width")]
        width: f64,
        progress: Track,
        #[serde(default = "default_sheen_intensity")]
        intensity: f64,
        #[serde(default = "white")]
        color: String,
    },
    #[serde(alias = "comp_vfx_chromatic")]
    Chromatic {
        amount: Track,
        #[serde(default)]
        angle: f64,
        #[serde(default)]
        radial: bool,
    },
    #[serde(alias = "comp_vfx_refract")]
    Refract {
        #[serde(default = "middle")]
        center: [f64; 2],
        #[serde(default = "default_refract_radius")]
        radius: f64,
        #[serde(default = "default_refract_strength")]
        strength: f64,
        #[serde(default = "default_ior")]
        ior: f64,
        #[serde(default)]
        chromatic: f64,
        #[serde(default)]
        round: f64,
    },
    #[serde(alias = "comp_vfx_barrel")]
    Barrel {
        #[serde(default)]
        strength: f64,
        #[serde(default = "one")]
        zoom: f64,
    },
    #[serde(alias = "comp_vfx_halftone")]
    Halftone {
        #[serde(default = "default_cell_size")]
        cell_size: f64,
        #[serde(default = "default_halftone_angle")]
        angle: f64,
        #[serde(default = "default_dot_scale")]
        dot_scale: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        bg: Option<String>,
    },
    #[serde(alias = "comp_vfx_mosaic")]
    Mosaic { tile_size: Track },
    #[serde(alias = "comp_vfx_echo")]
    Echo {
        #[serde(default = "default_echo_copies")]
        copies: u32,
        #[serde(default = "default_echo_step")]
        step_frames: f64,
        #[serde(default = "default_echo_decay")]
        decay: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderKind {
    #[default]
    Aurora,
    Swirl,
    Noise,
    DotGrid,
    CrosshairGrid,
    Checkerboard,
    RadialGlow,
    LiquidWave,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ShaderSpec {
    #[serde(default)]
    pub shader_kind: ShaderKind,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(default = "one_u64")]
    pub seed: u64,
    #[serde(default)]
    pub time: Option<Track>,
    #[serde(default)]
    pub params: [f64; 4],
}

#[derive(Debug, Clone, Deserialize)]
pub struct AdjustmentSpec {
    #[serde(default)]
    pub blur: Option<Track>,
    #[serde(default)]
    pub brightness: Option<Track>,
    #[serde(default)]
    pub saturate: Option<Track>,
    #[serde(default)]
    pub contrast: Option<Track>,
    #[serde(default)]
    pub invert: Option<Track>,
    #[serde(default)]
    pub grayscale: Option<Track>,
    #[serde(default)]
    pub hue_rotate: Option<Track>,
    #[serde(default)]
    pub tint: Option<String>,
    #[serde(default)]
    pub tint_amount: Option<Track>,
    #[serde(default)]
    pub chromatic_aberration: Option<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BorderBeam {
    #[serde(default = "two")]
    pub width: f64,
    #[serde(default = "default_beam_len")]
    pub length: f64,
    #[serde(default = "default_beam_speed")]
    pub speed: f64,
    #[serde(default)]
    pub progress: Option<Track>,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default = "default_beam_glow")]
    pub glow: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ShapeSpec {
    #[serde(default)]
    pub width: Option<Track>,
    #[serde(default)]
    pub height: Option<Track>,
    #[serde(default)]
    pub corner_radius: Option<Track>,
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub fill_gradient: Option<Gradient>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub stroke_gradient: Option<Gradient>,
    #[serde(default)]
    pub stroke_width: f64,
    #[serde(default)]
    pub border_beam: Option<BorderBeam>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Arrow,
    Pointer,
    Hand,
    TextBeam,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CursorSpec {
    #[serde(default)]
    pub style: CursorStyle,
    #[serde(default = "white")]
    pub color: String,
    #[serde(default = "black")]
    pub stroke: String,
    #[serde(default = "default_cursor_size")]
    pub size: f64,
    #[serde(default)]
    pub velocity_tilt: f64,
    #[serde(default)]
    pub click_frames: Vec<f64>,
    #[serde(default = "white")]
    pub ripple_color: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default = "default_tag_bg")]
    pub tag_bg: String,
    #[serde(default = "white")]
    pub tag_color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleShape {
    Circle,
    #[default]
    Bokeh,
    Sparkle,
    Petal,
    Rect,
    Ring,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ParticlesSpec {
    #[serde(default)]
    pub shape: ParticleShape,
    #[serde(default = "default_particle_count")]
    pub count: u32,
    #[serde(default = "one_u64")]
    pub seed: u64,
    #[serde(default = "unit_box")]
    pub emitter_box: [f64; 4],
    #[serde(default)]
    pub velocity: [f64; 2],
    #[serde(default)]
    pub spread: f64,
    #[serde(default)]
    pub gravity: [f64; 2],
    #[serde(default)]
    pub drag: f64,
    #[serde(default)]
    pub turbulence: f64,
    #[serde(default = "default_particle_size")]
    pub size: [f64; 2],
    #[serde(default = "default_particle_opacity")]
    pub opacity: [f64; 2],
    #[serde(default = "default_particle_life")]
    pub lifetime: [f64; 2],
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub blur: f64,
    #[serde(default)]
    pub attractor_svg: Option<Svg>,
    #[serde(default)]
    pub attract_progress: Option<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Svg {
    /// `[min_x, min_y, width, height]`, with width and height over 0.
    pub view_box: [f64; 4],
    pub paths: Vec<SvgPath>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MorphPathKey {
    pub t: f64,
    pub d: String,
    #[serde(default)]
    pub ease: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SvgPath {
    pub d: String,
    /// `"none"` or a hex color of 3, 4, 6 or 8 digits.
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub stroke_gradient: Option<Gradient>,
    #[serde(default = "one")]
    pub stroke_width: f64,
    #[serde(default)]
    pub line_cap: LineCap,
    #[serde(default)]
    pub line_join: LineJoin,
    /// `"none"` (default) or a hex color of 3, 4, 6 or 8 digits.
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub fill_gradient: Option<Gradient>,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub dash: Option<SvgDash>,
    #[serde(default)]
    pub morph_keys: Vec<MorphPathKey>,
    #[serde(default)]
    pub taper_start: f64,
    #[serde(default)]
    pub taper_end: f64,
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
    #[serde(default)]
    pub contrast: Option<Track>,
    #[serde(default)]
    pub grayscale: Option<Track>,
    #[serde(default)]
    pub invert: Option<Track>,
    #[serde(default)]
    pub hue_rotate: Option<Track>,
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
    Add,
    ColorDodge,
    Difference,
    Exclusion,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Clip {
    /// `[x, y, width, height]` in stage pixels, optionally rounded.
    #[serde(alias = "comp_clip_inset")]
    Inset {
        rect: [f64; 4],
        #[serde(default)]
        round: f64,
    },
    /// Animated stage-space rounded rectangle clip (`/3`).
    #[serde(alias = "comp_clip_anim_inset")]
    AnimInset {
        x: Track,
        y: Track,
        w: Track,
        h: Track,
        #[serde(default)]
        round: Option<Track>,
    },
    /// A circle in stage pixels with an animated radius.
    #[serde(alias = "comp_clip_circle")]
    Circle { cx: f64, cy: f64, radius: Track },
    /// Arbitrary SVG path clip mask, optionally inverted for X-ray cutouts (`/3`).
    #[serde(alias = "comp_clip_path")]
    Path {
        d: String,
        #[serde(default)]
        view_box: Option<[f64; 4]>,
        #[serde(default)]
        invert: bool,
    },
    /// Soft linear alpha-fade gradient mask (`/3`).
    #[serde(alias = "comp_clip_gradient")]
    Gradient {
        #[serde(default = "down")]
        angle: f64,
        stops: Vec<AlphaStop>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Sprite,
    Ui,
    #[serde(rename = "3d", alias = "model")]
    Model,
    Group,
    Svg,
    Shader,
    Adjustment,
    Shape,
    Cursor,
    Particles,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopMode {
    #[default]
    Cycle,
    PingPong,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackMod {
    #[serde(alias = "comp_wiggle")]
    Wiggle {
        amplitude: f64,
        #[serde(default = "default_wiggle_freq")]
        frequency: f64,
        #[serde(default = "one_u64")]
        seed: u64,
        #[serde(default = "two_u32")]
        octaves: u32,
    },
    #[serde(alias = "comp_loop")]
    Loop {
        #[serde(default)]
        mode: LoopMode,
        start: f64,
        end: f64,
    },
    #[serde(alias = "comp_speed_ramp")]
    SpeedRamp { keys: Vec<Key> },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Track {
    pub keys: Vec<Key>,
    #[serde(default)]
    pub modifiers: Vec<TrackMod>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Key {
    /// In frames.
    pub t: f64,
    pub v: f64,
    /// A CSS cubic Bézier from this key to the next; without one, a straight line.
    pub ease: Option<[f64; 4]>,
    /// When true, holds `v` until the next key (step/hold interpolation, `/3`).
    #[serde(default)]
    pub hold: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TextSpan {
    pub text: String,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub weight: Option<f64>,
    #[serde(default)]
    pub size_px: Option<f64>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub highlight_color: Option<String>,
    #[serde(default)]
    pub highlight_progress: Option<Track>,
    #[serde(default)]
    pub pill_bg: Option<String>,
    #[serde(default)]
    pub pill_radius: f64,
    #[serde(default)]
    pub inline_width: Option<Track>,
    #[serde(default)]
    pub inline_height: f64,
    #[serde(default)]
    pub inline_color: Option<String>,
    #[serde(default)]
    pub inline_image: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RichText {
    pub spans: Vec<TextSpan>,
    #[serde(default = "default_line_height")]
    pub line_height: f64,
    #[serde(default = "default_align")]
    pub align: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KineticUnit {
    Char,
    #[default]
    Word,
    Line,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KineticText {
    #[serde(default)]
    pub unit: KineticUnit,
    #[serde(default)]
    pub start_frame: f64,
    #[serde(default = "default_stagger")]
    pub stagger_frames: f64,
    #[serde(default = "default_kinetic_dur")]
    pub duration_frames: f64,
    #[serde(default)]
    pub ease: Option<[f64; 4]>,
    #[serde(default)]
    pub from_opacity: f64,
    #[serde(default)]
    pub from_x: f64,
    #[serde(default)]
    pub from_y: f64,
    #[serde(default = "one")]
    pub from_scale: f64,
    #[serde(default)]
    pub from_rot: f64,
    #[serde(default)]
    pub from_blur: f64,
    #[serde(default)]
    pub from_color: Option<String>,
    #[serde(default)]
    pub to_color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TextMode {
    #[serde(alias = "comp_typewriter")]
    Typewriter {
        #[serde(default)]
        start_frame: f64,
        #[serde(default = "default_cps")]
        cps: f64,
        #[serde(default = "yes")]
        caret: bool,
        #[serde(default = "default_tag_bg")]
        caret_color: String,
        #[serde(default)]
        placeholder: Option<String>,
    },
    #[serde(alias = "comp_scramble")]
    Scramble {
        #[serde(default)]
        start_frame: f64,
        #[serde(default = "default_kinetic_dur")]
        duration_frames: f64,
        #[serde(default = "default_charset")]
        charset: String,
        #[serde(default = "one_u64")]
        seed: u64,
    },
    #[serde(alias = "comp_counter")]
    Counter {
        #[serde(default)]
        start_frame: f64,
        #[serde(default = "default_kinetic_dur")]
        duration_frames: f64,
        #[serde(default)]
        from_val: f64,
        #[serde(default)]
        to_val: f64,
        #[serde(default)]
        decimals: u32,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        suffix: String,
        #[serde(default)]
        comma: bool,
        #[serde(default)]
        odometer: bool,
        #[serde(default)]
        ease: Option<[f64; 4]>,
    },
    #[serde(alias = "comp_path_text")]
    PathText {
        d: String,
        view_box: [f64; 4],
        #[serde(default)]
        offset: Option<Track>,
    },
    #[serde(alias = "comp_slot_wheel")]
    SlotWheel {
        items: Vec<String>,
        active_index: Track,
        #[serde(default = "default_slot_h")]
        item_height: f64,
        #[serde(default)]
        accent_color: Option<String>,
    },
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
    /// Letter spacing in em as a track.
    pub tracking: Option<Track>,
    /// Rich inline multi-span typography (`/3`).
    #[serde(default)]
    pub rich_text: Option<RichText>,
    /// Per-unit kinetic typography animation (`/3`).
    #[serde(default)]
    pub kinetic: Option<KineticText>,
    /// Special kinetic text mode: typewriter, scramble, counter, path text, slot wheel (`/3`).
    #[serde(default)]
    pub text_mode: Option<TextMode>,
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
    Code,
    Generic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLayoutMode {
    #[default]
    Fixed,
    FlexRow,
    FlexCol,
    Grid,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiLayout {
    #[serde(default)]
    pub mode: UiLayoutMode,
    #[serde(default)]
    pub gap: Option<Track>,
    #[serde(default)]
    pub padding: [f64; 4],
    #[serde(default = "two_u32")]
    pub columns: u32,
    #[serde(default)]
    pub width: Option<Track>,
    #[serde(default)]
    pub height: Option<Track>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Gauge,
    Bar,
    Spline,
    Equalizer,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChartSpec {
    #[serde(default)]
    pub chart_kind: ChartKind,
    #[serde(default)]
    pub values: Vec<f64>,
    #[serde(default)]
    pub progress: Option<Track>,
    #[serde(default = "hundred")]
    pub max_value: f64,
    #[serde(default = "default_tag_bg")]
    pub color: String,
    #[serde(default = "default_track_color")]
    pub track_color: String,
    #[serde(default)]
    pub accent_color: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CodeSpec {
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default = "default_code_size")]
    pub font_size: f64,
    #[serde(default = "default_code_lh")]
    pub line_height: f64,
    #[serde(default)]
    pub reveal_chars: Option<Track>,
    #[serde(default)]
    pub glow_line: Option<Track>,
    #[serde(default = "default_code_accent")]
    pub accent_color: String,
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
    /// Typed `/3` styling and layout fields (coexist seamlessly with `/1` & `/2` `props`).
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub background_gradient: Option<Gradient>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub radius: f64,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default)]
    pub border_width: f64,
    #[serde(default)]
    pub border_color: Option<String>,
    #[serde(default)]
    pub border_gradient: Option<Gradient>,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub layout: Option<UiLayout>,
    #[serde(default)]
    pub chart: Option<ChartSpec>,
    #[serde(default)]
    pub code: Option<CodeSpec>,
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
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub hidden: bool,
}

fn one() -> f64 {
    1.0
}
fn two() -> f64 {
    2.0
}
fn hundred() -> f64 {
    100.0
}
fn down() -> f64 {
    180.0
}
fn middle() -> [f64; 2] {
    [0.5, 0.5]
}
fn unit_box() -> [f64; 4] {
    [0.0, 0.0, 1.0, 1.0]
}
fn black() -> String {
    "#000000".into()
}
fn white() -> String {
    "#ffffff".into()
}
fn default_tag_bg() -> String {
    "#5b6cff".into()
}
fn default_track_color() -> String {
    "#222634".into()
}
fn default_code_accent() -> String {
    "#7ee787".into()
}
fn default_align() -> String {
    "left".into()
}
fn default_charset() -> String {
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789#@$%&*".into()
}
fn yes() -> bool {
    true
}
fn one_u64() -> u64 {
    1
}
fn two_u32() -> u32 {
    2
}
fn big_frame() -> f64 {
    999_999.0
}
fn default_shake_freq() -> f64 {
    18.0
}
fn default_wiggle_freq() -> f64 {
    4.0
}
fn default_bloom_thresh() -> f64 {
    0.7
}
fn default_bloom_radius() -> f64 {
    18.0
}
fn default_bloom_intensity() -> f64 {
    0.8
}
fn default_sheen_angle() -> f64 {
    35.0
}
fn default_sheen_width() -> f64 {
    0.25
}
fn default_sheen_intensity() -> f64 {
    0.6
}
fn default_refract_radius() -> f64 {
    0.45
}
fn default_refract_strength() -> f64 {
    0.35
}
fn default_ior() -> f64 {
    1.45
}
fn default_cell_size() -> f64 {
    8.0
}
fn default_halftone_angle() -> f64 {
    45.0
}
fn default_dot_scale() -> f64 {
    0.9
}
fn default_echo_copies() -> u32 {
    4
}
fn default_echo_step() -> f64 {
    1.5
}
fn default_echo_decay() -> f64 {
    0.65
}
fn default_beam_len() -> f64 {
    0.28
}
fn default_beam_speed() -> f64 {
    0.02
}
fn default_beam_glow() -> f64 {
    8.0
}
fn default_cursor_size() -> f64 {
    28.0
}
fn default_particle_count() -> u32 {
    80
}
fn default_particle_size() -> [f64; 2] {
    [4.0, 16.0]
}
fn default_particle_opacity() -> [f64; 2] {
    [0.25, 0.9]
}
fn default_particle_life() -> [f64; 2] {
    [30.0, 90.0]
}
fn default_line_height() -> f64 {
    1.25
}
fn default_stagger() -> f64 {
    3.0
}
fn default_kinetic_dur() -> f64 {
    12.0
}
fn default_cps() -> f64 {
    24.0
}
fn default_slot_h() -> f64 {
    64.0
}
fn default_code_size() -> f64 {
    15.0
}
fn default_code_lh() -> f64 {
    1.5
}
fn zero() -> Track {
    Track { keys: vec![Key { t: 0.0, v: 0.0, ease: None, hold: false }], modifiers: vec![] }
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

    /// `/2` & `/3` fields: their keys must also be finite numbers.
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
    pub(crate) fn check(&self) -> Result<(), String> {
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
        for mk in &self.morph_keys {
            load_path(&mk.d, view_box)?;
        }
        for (name, color) in [("stroke", &self.stroke), ("fill", &self.fill)] {
            if let Some(s) = color
                && s != "none"
                && rgba(s).is_none()
            {
                return Err(format!("`{name}` is \"none\" or a hex color like #5b6cff (got {s:?})"));
            }
        }
        if let Some(g) = &self.fill_gradient {
            g.check()?;
        }
        if let Some(g) = &self.stroke_gradient {
            g.check()?;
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
                Clip::AnimInset { x, y, w, h, round } => {
                    x.check_finite()?;
                    y.check_finite()?;
                    w.check_finite()?;
                    h.check_finite()?;
                    if let Some(r) = round {
                        r.check_finite()?;
                    }
                }
                Clip::Circle { cx, cy, radius } => {
                    if !cx.is_finite() || !cy.is_finite() {
                        return Err("a circle clip has a finite center".into());
                    }
                    radius.check_finite()?;
                }
                Clip::Path { d, view_box, .. } => {
                    load_path(d, view_box.unwrap_or([0.0, 0.0, 1000.0, 1000.0]))?;
                }
                Clip::Gradient { stops, .. } => {
                    if stops.is_empty() {
                        return Err("a gradient clip has stops".into());
                    }
                }
            }
        }
        if let Some(pf) = &self.path_follow {
            load_path(&pf.d, [0.0, 0.0, MAX_SIDE, MAX_SIDE])?;
            pf.progress.check_finite()?;
        }
        if let Some(matte) = &self.matte {
            matte.source.check()?;
        }
        if let Some(sx) = &self.scroll_x {
            sx.check_finite()?;
        }
        if let Some(sy) = &self.scroll_y {
            sy.check_finite()?;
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
        if let Some(sh) = &self.shape {
            for t in [&sh.width, &sh.height, &sh.corner_radius].into_iter().flatten() {
                t.check_finite()?;
            }
            if let Some(fill) = &sh.fill
                && rgba(fill).is_none()
            {
                return Err(format!("shape `fill` is not a hex color (got {fill:?})"));
            }
            if let Some(stroke) = &sh.stroke
                && rgba(stroke).is_none()
            {
                return Err(format!("shape `stroke` is not a hex color (got {stroke:?})"));
            }
            if !sh.stroke_width.is_finite() || sh.stroke_width < 0.0 {
                return Err("shape `stroke_width` is a finite number 0 or more".into());
            }
            if let Some(g) = &sh.fill_gradient {
                g.check()?;
            }
            if let Some(g) = &sh.stroke_gradient {
                g.check()?;
            }
            if let Some(beam) = &sh.border_beam {
                if ![beam.width, beam.length, beam.speed, beam.glow].iter().all(|v| v.is_finite())
                    || beam.width < 0.0
                    || beam.length <= 0.0
                    || beam.glow < 0.0
                {
                    return Err("border_beam parameters must be finite and non-negative".into());
                }
                if let Some(p) = &beam.progress {
                    p.check_finite()?;
                }
            }
        }
        if let Some(sh) = &self.shader {
            if !sh.scale.is_finite()
                || sh.scale <= 0.0
                || !sh.speed.is_finite()
                || !sh.params.iter().all(|v| v.is_finite())
            {
                return Err("shader `scale`, `speed` and `params` must be finite (`scale` > 0)".into());
            }
            if let Some(t) = &sh.time {
                t.check_finite()?;
            }
        }
        if let Some(adj) = &self.adjustment {
            for t in [
                &adj.blur,
                &adj.brightness,
                &adj.saturate,
                &adj.contrast,
                &adj.invert,
                &adj.grayscale,
                &adj.hue_rotate,
                &adj.tint_amount,
                &adj.chromatic_aberration,
            ]
            .into_iter()
            .flatten()
            {
                t.check_finite()?;
            }
            if let Some(tint) = &adj.tint
                && rgba(tint).is_none()
            {
                return Err(format!("adjustment `tint` is not a hex color (got {tint:?})"));
            }
        }
        for vfx in &self.vfx {
            match vfx {
                Vfx2d::Sheen { progress, .. } => progress.check_finite()?,
                Vfx2d::Chromatic { amount, .. } => amount.check_finite()?,
                Vfx2d::Mosaic { tile_size } => tile_size.check_finite()?,
                _ => {}
            }
        }
        if let Some(pt) = &self.particles {
            if let Some(svg) = &pt.attractor_svg {
                svg.check()?;
            }
            if let Some(p) = &pt.attract_progress {
                p.check_finite()?;
            }
        }
        for lt in &self.live_textures {
            if !lt.video_rate.is_finite() || lt.video_rate <= 0.0 {
                return Err(format!("live texture `{}` has non-positive `video_rate`", lt.key));
            }
        }
        for child in &self.children {
            child.check()?;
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
        if let Some(f) = &self.filter {
            for (name, track, least) in [
                ("blur", &f.blur, 0.0),
                ("brightness", &f.brightness, 0.0),
                ("saturate", &f.saturate, 0.0),
                ("contrast", &f.contrast, 0.0),
                ("grayscale", &f.grayscale, 0.0),
                ("invert", &f.invert, 0.0),
            ] {
                if let Some(t) = track {
                    t.check_finite()?;
                    if t.keys.iter().any(|k| k.v < least) {
                        return Err(format!("filter `{name}` keys are {least} or more"));
                    }
                }
            }
            if let Some(t) = &f.hue_rotate {
                t.check_finite()?;
            }
        }
        if let Some(matte) = &self.matte {
            matte.source.check_filter()?;
        }
        for child in &self.children {
            child.check_filter()?;
        }
        Ok(())
    }

    /// The SVG payload, reported under `COMP008`.
    fn check_svg(&self) -> Result<(), String> {
        match &self.svg {
            Some(svg) => svg.check()?,
            None if self.kind == Kind::Svg => return Err("an `svg` element needs an `svg` object".into()),
            None => {}
        }
        if let Some(matte) = &self.matte {
            matte.source.check_svg()?;
        }
        for child in &self.children {
            child.check_svg()?;
        }
        Ok(())
    }
}

fn check_camera(cam: &Option<Camera2d>) -> Result<(), String> {
    let Some(cam) = cam else { return Ok(()) };
    if !cam.anchor.iter().all(|v| v.is_finite()) {
        return Err("camera `anchor` values must be finite".into());
    }
    for t in [&cam.x, &cam.y, &cam.zoom, &cam.roll, &cam.rx, &cam.ry].into_iter().flatten() {
        t.check_finite()?;
    }
    if let Some(sh) = &cam.shake
        && ![sh.amplitude, sh.rot_amplitude, sh.frequency, sh.start, sh.end, sh.decay].iter().all(|v| v.is_finite())
    {
        return Err("camera `shake` values must be finite".into());
    }
    Ok(())
}

fn check_background(bg: &Background) -> Result<(), String> {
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
}

fn check_post(post: &Option<Post>) -> Result<(), String> {
    let Some(post) = post else { return Ok(()) };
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
    if let Some(b) = &post.bloom {
        if ![b.threshold, b.radius, b.intensity].iter().all(|v| v.is_finite()) || b.radius < 0.0 || b.intensity < 0.0 {
            return Err("`bloom` has finite threshold, radius >= 0 and intensity >= 0".into());
        }
        if let Some(tint) = &b.tint
            && rgba(tint).is_none()
        {
            return Err(format!("`bloom.tint` is not a hex color (got {tint:?})"));
        }
    }
    for t in [&post.chromatic_aberration, &post.invert, &post.contrast, &post.saturation, &post.brightness]
        .into_iter()
        .flatten()
    {
        t.check_finite()?;
    }
    Ok(())
}

fn check_live_textures(e: &Element, depth: u32) -> Result<(), Vec<Diagnostic>> {
    for lt in &e.live_textures {
        if let Some(sub) = &lt.comp {
            sub.validate_depth(depth + 1)?;
        }
    }
    if let Some(matte) = &e.matte {
        check_live_textures(&matte.source, depth)?;
    }
    for ch in &e.children {
        check_live_textures(ch, depth)?;
    }
    Ok(())
}

fn check_elements(elements: &[Element], depth: u32) -> Result<(), Vec<Diagnostic>> {
    let bad = |at: Option<String>, why: String| vec![Diagnostic::new(&BAD_SCENE, at, why)];
    let mut ids = std::collections::BTreeSet::new();
    for e in elements {
        e.check().map_err(|why| bad(Some(e.id.clone()), why))?;
        e.check_filter().map_err(|why| vec![Diagnostic::new(&BAD_FILTER, Some(e.id.clone()), why)])?;
        e.check_svg().map_err(|why| vec![Diagnostic::new(&BAD_SVG, Some(e.id.clone()), why)])?;
        check_live_textures(e, depth)?;
        if !ids.insert(&e.id) {
            return Err(bad(Some(e.id.clone()), "two elements have this id".into()));
        }
    }
    Ok(())
}

const MAX_LIVE_COMP_DEPTH: u32 = 8;

impl Scene {
    pub fn from_value(value: serde_json::Value) -> Result<Scene, Vec<Diagnostic>> {
        let bad = |at: Option<String>, why: String| vec![Diagnostic::new(&BAD_SCENE, at, why)];
        let scene: Scene = serde_json::from_value(value).map_err(|e| bad(None, e.to_string()))?;
        scene.validate_depth(0)?;
        Ok(scene)
    }

    fn validate_depth(&self, depth: u32) -> Result<(), Vec<Diagnostic>> {
        let bad = |at: Option<String>, why: String| vec![Diagnostic::new(&BAD_SCENE, at, why)];
        if depth > MAX_LIVE_COMP_DEPTH {
            return Err(bad(None, format!("nested live textures exceed max depth {MAX_LIVE_COMP_DEPTH}")));
        }
        if !SCHEMAS.contains(&self.schema.as_str()) {
            return Err(bad(None, format!("the schema is {:?}, not one of {SCHEMAS:?}", self.schema)));
        }
        if !self.size.iter().all(|s| (1..=MAX_SIDE as u32).contains(s)) {
            return Err(bad(None, format!("`size` is {:?}; a side is 1 to {MAX_SIDE} pixels", self.size)));
        }
        let drawable = self.fps > 0.0 && self.fps <= 1000.0 && (1..=MAX_FRAMES).contains(&self.frames);
        if !drawable {
            let most = format!("up to {MAX_FRAMES} frames at up to 1000 fps can be drawn");
            return Err(bad(None, format!("{} frames at {} fps: {most}", self.frames, self.fps)));
        }
        check_background(&self.background).map_err(|e| bad(Some("#background".into()), e))?;
        check_camera(&self.camera).map_err(|e| bad(Some("#camera".into()), e))?;
        check_post(&self.post).map_err(|e| bad(Some("#post".into()), e))?;
        let motion = || -> Result<(), String> {
            let Some(m) = &self.motion_blur else { return Ok(()) };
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
        check_elements(&self.elements, depth)?;
        for (index, shot) in self.shots.iter().enumerate() {
            if shot.frames == 0 || shot.frames > MAX_FRAMES {
                return Err(bad(Some(shot.id.clone()), "a shot has 1 to MAX_FRAMES frames".into()));
            }
            check_background(&shot.background).map_err(|e| bad(Some(shot.id.clone()), e))?;
            check_camera(&shot.camera).map_err(|e| bad(Some(shot.id.clone()), e))?;
            check_post(&shot.post).map_err(|e| bad(Some(shot.id.clone()), e))?;
            check_elements(&shot.elements, depth)?;
            if let Some(tr) = &shot.transition_in
                && tr.kind == TransitionKind::MatchMove
            {
                let err = || {
                    bad(
                        Some(shot.id.clone()),
                        "match_move needs an overlap and one shared top-level match_id in both adjacent shots".into(),
                    )
                };
                let Some(id) = tr.match_id.as_deref().filter(|s| !s.is_empty()) else { return Err(err()) };
                if index == 0
                    || tr.duration == 0
                    || self.shots[index - 1..=index]
                        .iter()
                        .any(|s| s.elements.iter().filter(|e| e.id == id).count() != 1)
                {
                    return Err(err());
                }
            }
        }
        for audio in &self.audio {
            if !audio.start.is_finite()
                || audio.start < 0.0
                || !audio.trim_start.is_finite()
                || audio.trim_start < 0.0
                || !audio.volume.is_finite()
                || audio.volume < 0.0
                || !audio.fade_in.is_finite()
                || audio.fade_in < 0.0
                || !audio.fade_out.is_finite()
                || audio.fade_out < 0.0
            {
                return Err(bad(Some(audio.id.clone()), "audio clip has non-negative finite timing and volume".into()));
            }
            if let Some(end) = audio.trim_end
                && (!end.is_finite() || end <= audio.trim_start)
            {
                return Err(bad(
                    Some(audio.id.clone()),
                    "`trim_end` must be finite and greater than `trim_start`".into(),
                ));
            }
        }
        Ok(())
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
            ("/schema", json!("keepframe.scene/99"), None),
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
    fn a_scene_two_parses_the_compositor_fields() {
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
