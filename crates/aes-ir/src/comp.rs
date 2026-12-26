//! Composition IR (`keepframe.scene/3`): multi-shot 2D/2.5D/3D hybrid motion graphics scenes.
//!
//! Every type here carries `#[dsl]`, so `aes-dsl` exposes it under `aesthetic._ir` and compiles
//! `ae.comp(...)` programs directly to canonical JSON that `aes-comp` renders without loss.
//! All type and union-variant names are prefixed with `Comp` so they never collide with the
//! 3D `Scene` IR types in `aesthetic._ir`.

use crate::{Diagnostic, Scene, dsl};

/// Schema identifier written on compositions compiled from `aes-dsl`.
pub const COMP_SCHEMA: &str = "keepframe.scene/3";

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompBgKind {
    Color,
    Image,
    Gradient,
    Video,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompGradientKind {
    Linear,
    Radial,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompGradientStop {
    pub offset: f64,
    pub color: String,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompGradient {
    pub kind: CompGradientKind,
    pub stops: Vec<CompGradientStop>,
    pub angle: f64,
    pub center: [f64; 2],
    pub radius: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompGradientKey {
    pub t: f64,
    pub gradient: CompGradient,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompBackground {
    pub kind: CompBgKind,
    pub value: String,
    pub gradient: Option<CompGradient>,
    pub gradient_keys: Vec<CompGradientKey>,
    pub poster: Option<String>,
    pub video_rate: f64,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompLoopMode {
    Cycle,
    PingPong,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompKey {
    pub t: f64,
    pub v: f64,
    pub ease: Option<[f64; 4]>,
    pub hold: bool,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum CompTrackMod {
    CompWiggle { amplitude: f64, frequency: f64, seed: u64, octaves: u32 },
    CompLoop { mode: CompLoopMode, start: f64, end: f64 },
    CompSpeedRamp { keys: Vec<CompKey> },
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTrack {
    pub keys: Vec<CompKey>,
    pub modifiers: Vec<CompTrackMod>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTracks {
    pub x: Option<CompTrack>,
    pub y: Option<CompTrack>,
    pub sx: Option<CompTrack>,
    pub sy: Option<CompTrack>,
    pub rot: Option<CompTrack>,
    pub skx: Option<CompTrack>,
    pub opacity: Option<CompTrack>,
    pub reveal: Option<CompTrack>,
    pub rx: Option<CompTrack>,
    pub ry: Option<CompTrack>,
    pub tracking: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompBlend {
    Normal,
    Screen,
    Overlay,
    Multiply,
    Add,
    ColorDodge,
    Difference,
    Exclusion,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompGrain {
    pub amount: f64,
    pub seed: u64,
    pub variants: u32,
    pub blend: Option<CompBlend>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompVignette {
    pub amount: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompBloom {
    pub threshold: f64,
    pub radius: f64,
    pub intensity: f64,
    pub tint: Option<String>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompPost {
    pub grain: Option<CompGrain>,
    pub vignette: Option<CompVignette>,
    pub bloom: Option<CompBloom>,
    pub chromatic_aberration: Option<CompTrack>,
    pub invert: Option<CompTrack>,
    pub contrast: Option<CompTrack>,
    pub saturation: Option<CompTrack>,
    pub brightness: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompMotionBlur {
    pub shutter: f64,
    pub max_samples: u32,
    pub start_threshold: f64,
    pub split_threshold: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompCameraShake {
    pub amplitude: f64,
    pub rot_amplitude: f64,
    pub frequency: f64,
    pub seed: u64,
    pub start: f64,
    pub end: f64,
    pub decay: f64,
}

/// 2D/2.5D virtual camera framing a composition or shot.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompCamera {
    pub x: Option<CompTrack>,
    pub y: Option<CompTrack>,
    pub zoom: Option<CompTrack>,
    pub roll: Option<CompTrack>,
    pub rx: Option<CompTrack>,
    pub ry: Option<CompTrack>,
    pub anchor: [f64; 2],
    pub shake: Option<CompCameraShake>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompLineCap {
    Butt,
    Round,
    Square,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompLineJoin {
    Miter,
    Round,
    Bevel,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompSvgDash {
    pub len: f64,
    pub gap: Option<f64>,
    pub pattern: Option<Vec<f64>>,
    pub offset: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompMorphPathKey {
    pub t: f64,
    pub d: String,
    pub ease: Option<[f64; 4]>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompSvgPath {
    pub d: String,
    pub stroke: Option<String>,
    pub stroke_gradient: Option<CompGradient>,
    pub stroke_width: f64,
    pub line_cap: CompLineCap,
    pub line_join: CompLineJoin,
    pub fill: Option<String>,
    pub fill_gradient: Option<CompGradient>,
    pub opacity: f64,
    pub dash: Option<CompSvgDash>,
    pub morph_keys: Vec<CompMorphPathKey>,
    pub taper_start: f64,
    pub taper_end: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompSvg {
    pub view_box: [f64; 4],
    pub paths: Vec<CompSvgPath>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompFilter {
    pub blur: Option<CompTrack>,
    pub brightness: Option<CompTrack>,
    pub saturate: Option<CompTrack>,
    pub contrast: Option<CompTrack>,
    pub grayscale: Option<CompTrack>,
    pub invert: Option<CompTrack>,
    pub hue_rotate: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompShadow {
    pub dx: f64,
    pub dy: f64,
    pub blur: f64,
    pub spread: f64,
    pub color: String,
    pub inset: bool,
    pub opacity: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompAlphaStop {
    pub offset: f64,
    pub alpha: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum CompClip {
    CompClipInset { rect: [f64; 4], round: f64 },
    CompClipAnimInset { x: CompTrack, y: CompTrack, w: CompTrack, h: CompTrack, round: Option<CompTrack> },
    CompClipCircle { cx: f64, cy: f64, radius: CompTrack },
    CompClipPath { d: String, view_box: Option<[f64; 4]>, invert: bool },
    CompClipGradient { angle: f64, stops: Vec<CompAlphaStop> },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompMatteMode {
    Alpha,
    AlphaInvert,
    Luma,
    LumaInvert,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompMatte {
    pub mode: CompMatteMode,
    pub source: Box<CompElement>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompPathFollow {
    pub d: String,
    pub progress: CompTrack,
    pub auto_orient: bool,
    pub offset_rot: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum CompVfx {
    CompVfxBloom { threshold: f64, radius: f64, intensity: f64, tint: Option<String> },
    CompVfxSheen { angle: f64, width: f64, progress: CompTrack, intensity: f64, color: String },
    CompVfxChromatic { amount: CompTrack, angle: f64, radial: bool },
    CompVfxRefract { center: [f64; 2], radius: f64, strength: f64, ior: f64, chromatic: f64, round: f64 },
    CompVfxBarrel { strength: f64, zoom: f64 },
    CompVfxHalftone { cell_size: f64, angle: f64, dot_scale: f64, color: Option<String>, bg: Option<String> },
    CompVfxMosaic { tile_size: CompTrack },
    CompVfxEcho { copies: u32, step_frames: f64, decay: f64 },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompShaderKind {
    Aurora,
    Swirl,
    Noise,
    DotGrid,
    CrosshairGrid,
    Checkerboard,
    RadialGlow,
    LiquidWave,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompShader {
    pub shader_kind: CompShaderKind,
    pub colors: Vec<String>,
    pub scale: f64,
    pub speed: f64,
    pub seed: u64,
    pub time: Option<CompTrack>,
    pub params: [f64; 4],
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompAdjustment {
    pub blur: Option<CompTrack>,
    pub brightness: Option<CompTrack>,
    pub saturate: Option<CompTrack>,
    pub contrast: Option<CompTrack>,
    pub invert: Option<CompTrack>,
    pub grayscale: Option<CompTrack>,
    pub hue_rotate: Option<CompTrack>,
    pub tint: Option<String>,
    pub tint_amount: Option<CompTrack>,
    pub chromatic_aberration: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompBorderBeam {
    pub width: f64,
    pub length: f64,
    pub speed: f64,
    pub progress: Option<CompTrack>,
    pub colors: Vec<String>,
    pub glow: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompShape {
    pub width: Option<CompTrack>,
    pub height: Option<CompTrack>,
    pub corner_radius: Option<CompTrack>,
    pub fill: Option<String>,
    pub fill_gradient: Option<CompGradient>,
    pub stroke: Option<String>,
    pub stroke_gradient: Option<CompGradient>,
    pub stroke_width: f64,
    pub border_beam: Option<CompBorderBeam>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompCursorStyle {
    Arrow,
    Pointer,
    Hand,
    TextBeam,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompCursor {
    pub style: CompCursorStyle,
    pub color: String,
    pub stroke: String,
    pub size: f64,
    pub velocity_tilt: f64,
    pub click_frames: Vec<f64>,
    pub ripple_color: String,
    pub tag: Option<String>,
    pub tag_bg: String,
    pub tag_color: String,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompParticleShape {
    Circle,
    Bokeh,
    Sparkle,
    Petal,
    Rect,
    Ring,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompParticles {
    pub shape: CompParticleShape,
    pub count: u32,
    pub seed: u64,
    pub emitter_box: [f64; 4],
    pub velocity: [f64; 2],
    pub spread: f64,
    pub gravity: [f64; 2],
    pub drag: f64,
    pub turbulence: f64,
    pub size: [f64; 2],
    pub opacity: [f64; 2],
    pub lifetime: [f64; 2],
    pub colors: Vec<String>,
    pub blur: f64,
    pub attractor_svg: Option<CompSvg>,
    pub attract_progress: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompFontSource {
    Bundled,
    Uploaded,
    System,
    Generic,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompFont {
    pub family_guess: String,
    pub weight: f64,
    pub size_px: f64,
    pub source: CompFontSource,
    pub file: Option<String>,
    pub fallback: Option<String>,
    pub fallback_weight: Option<f64>,
    pub fallback_scale: f64,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompEffectKind {
    Stroke,
    Shadow,
    Glow,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTextEffect {
    pub kind: CompEffectKind,
    pub color: String,
    pub opacity: f64,
    pub width: f64,
    pub dx: f64,
    pub dy: f64,
    pub blur: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompFade {
    pub angle: f64,
    pub stops: Vec<CompAlphaStop>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTextStyle {
    pub fill: Option<CompGradient>,
    pub fade: Option<CompFade>,
    pub effects: Vec<CompTextEffect>,
    pub tracking_em: f64,
    pub shear_deg: f64,
    pub dx: f64,
    pub dy: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompGlyphs {
    pub x: Vec<f64>,
    pub delays: Vec<f64>,
    pub ramp: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTextStep {
    pub t: f64,
    pub text: String,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTextSpan {
    pub text: String,
    pub font_family: Option<String>,
    pub weight: Option<f64>,
    pub size_px: Option<f64>,
    pub color: Option<String>,
    pub highlight_color: Option<String>,
    pub highlight_progress: Option<CompTrack>,
    pub pill_bg: Option<String>,
    pub pill_radius: f64,
    pub inline_width: Option<CompTrack>,
    pub inline_height: f64,
    pub inline_color: Option<String>,
    pub inline_image: Option<String>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompRichText {
    pub spans: Vec<CompTextSpan>,
    pub line_height: f64,
    pub align: String,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompKineticUnit {
    Char,
    Word,
    Line,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompKineticText {
    pub unit: CompKineticUnit,
    pub start_frame: f64,
    pub stagger_frames: f64,
    pub duration_frames: f64,
    pub ease: Option<[f64; 4]>,
    pub from_opacity: f64,
    pub from_x: f64,
    pub from_y: f64,
    pub from_scale: f64,
    pub from_rot: f64,
    pub from_blur: f64,
    pub from_color: Option<String>,
    pub to_color: Option<String>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum CompTextMode {
    CompTypewriter {
        start_frame: f64,
        cps: f64,
        caret: bool,
        caret_color: String,
        placeholder: Option<String>,
    },
    CompScramble {
        start_frame: f64,
        duration_frames: f64,
        charset: String,
        seed: u64,
    },
    CompCounter {
        start_frame: f64,
        duration_frames: f64,
        from_val: f64,
        to_val: f64,
        decimals: u32,
        prefix: String,
        suffix: String,
        comma: bool,
        odometer: bool,
        ease: Option<[f64; 4]>,
    },
    CompPathText {
        d: String,
        view_box: [f64; 4],
        offset: Option<CompTrack>,
    },
    CompSlotWheel {
        items: Vec<String>,
        active_index: CompTrack,
        item_height: f64,
        accent_color: Option<String>,
    },
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompCanonical {
    pub width: f64,
    pub height: f64,
    pub anchor: [f64; 2],
    pub texture: Option<String>,
    pub text: Option<String>,
    pub font: Option<CompFont>,
    pub color: Option<String>,
    pub model: Option<String>,
    pub style: Option<CompTextStyle>,
    pub video: Option<String>,
    pub video_rate: f64,
    pub glyphs: Option<CompGlyphs>,
    pub text_steps: Vec<CompTextStep>,
    pub tracking: Option<CompTrack>,
    pub rich_text: Option<CompRichText>,
    pub kinetic: Option<CompKineticText>,
    pub text_mode: Option<CompTextMode>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompKind {
    Text,
    Sprite,
    Ui,
    Model,
    Group,
    Svg,
    Shader,
    Adjustment,
    Shape,
    Cursor,
    Particles,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompLiveTexture {
    pub key: String,
    pub comp: Option<Box<CompScene>>,
    pub video: Option<String>,
    pub video_rate: f64,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompElement {
    pub id: String,
    pub kind: CompKind,
    pub canonical: CompCanonical,
    pub visible: [i64; 2],
    pub tracks: Option<CompTracks>,
    pub z: Option<CompTrack>,
    pub pending_asset: Option<String>,
    pub filter: Option<CompFilter>,
    pub shadow: Vec<CompShadow>,
    pub blend: Option<CompBlend>,
    pub clip: Option<CompClip>,
    pub backdrop_blur: Option<f64>,
    pub svg: Option<CompSvg>,
    pub children: Vec<CompElement>,
    pub overflow_clip: bool,
    pub corner_radius: f64,
    pub scroll_x: Option<CompTrack>,
    pub scroll_y: Option<CompTrack>,
    pub matte: Option<CompMatte>,
    pub path_follow: Option<CompPathFollow>,
    pub vfx: Vec<CompVfx>,
    pub shader: Option<CompShader>,
    pub adjustment: Option<CompAdjustment>,
    pub shape: Option<CompShape>,
    pub cursor: Option<CompCursor>,
    pub particles: Option<CompParticles>,
    pub scene_3d: Option<Box<Scene>>,
    pub scene_3d_time_offset: f64,
    pub shadow_catcher: bool,
    pub z_depth_split: Option<f64>,
    pub live_textures: Vec<CompLiveTexture>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompUiKind {
    Nav,
    Card,
    Button,
    List,
    Table,
    Chart,
    Code,
    Generic,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompLayoutMode {
    Fixed,
    FlexRow,
    FlexCol,
    Grid,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompUiLayout {
    pub mode: CompLayoutMode,
    pub gap: Option<CompTrack>,
    pub padding: [f64; 4],
    pub columns: u32,
    pub width: Option<CompTrack>,
    pub height: Option<CompTrack>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompChartKind {
    Gauge,
    Bar,
    Spline,
    Equalizer,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompChart {
    pub chart_kind: CompChartKind,
    pub values: Vec<f64>,
    pub progress: Option<CompTrack>,
    pub max_value: f64,
    pub color: String,
    pub track_color: String,
    pub accent_color: Option<String>,
    pub label: Option<String>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompCodeView {
    pub lines: Vec<String>,
    pub font_size: f64,
    pub line_height: f64,
    pub reveal_chars: Option<CompTrack>,
    pub glow_line: Option<CompTrack>,
    pub accent_color: String,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompUiState {
    pub frames: [i64; 2],
    pub background: Option<String>,
    pub color: Option<String>,
    pub text: Option<String>,
    pub hidden: bool,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompUiComponent {
    pub id: String,
    pub kind: CompUiKind,
    pub bbox: [f64; 4],
    pub text: Option<String>,
    pub background: Option<String>,
    pub background_gradient: Option<CompGradient>,
    pub color: Option<String>,
    pub radius: f64,
    pub font_size: f64,
    pub border_width: f64,
    pub border_color: Option<String>,
    pub border_gradient: Option<CompGradient>,
    pub opacity: f64,
    pub layout: Option<CompUiLayout>,
    pub chart: Option<CompChart>,
    pub code: Option<CompCodeView>,
    pub children: Vec<CompUiComponent>,
    pub states: Vec<CompUiState>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompUiModel {
    pub components: Vec<CompUiComponent>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompTransitionKind {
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

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompTransition {
    pub kind: CompTransitionKind,
    pub duration: u64,
    pub direction: f64,
    pub color: Option<String>,
    pub colors: Vec<String>,
    pub ease: Option<[f64; 4]>,
    pub zoom_target: Option<[f64; 2]>,
    pub tile_size: Option<f64>,
    pub invert_flash: bool,
    pub reverse: Option<bool>,
    pub match_id: Option<String>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompShot {
    pub id: String,
    pub frames: u64,
    pub background: CompBackground,
    pub camera: Option<CompCamera>,
    pub elements: Vec<CompElement>,
    pub ui: Option<CompUiModel>,
    pub post: Option<CompPost>,
    pub transition_in: Option<CompTransition>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompAudioKind {
    Track,
    Sfx,
    Vo,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompAudioClip {
    pub id: String,
    pub kind: CompAudioKind,
    pub path: String,
    pub start: f64,
    pub trim_start: f64,
    pub trim_end: Option<f64>,
    pub volume: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub loop_audio: bool,
}

/// Top-level 2D/hybrid composition (`keepframe.scene/3`).
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct CompScene {
    pub schema: String,
    pub id: String,
    pub size: [u32; 2],
    pub fps: f64,
    pub frames: u64,
    pub background: CompBackground,
    pub camera: Option<CompCamera>,
    pub elements: Vec<CompElement>,
    pub shots: Vec<CompShot>,
    pub ui: Option<CompUiModel>,
    pub audio: Vec<CompAudioClip>,
    pub post: Option<CompPost>,
    pub motion_blur: Option<CompMotionBlur>,
}

impl CompScene {
    pub fn from_value(v: serde_json::Value) -> Result<CompScene, Vec<Diagnostic>> {
        serde_json::from_value(v).map_err(|e| vec![Diagnostic::new(&crate::canon::NOT_A_SCENE, None, e.to_string())])
    }
}
