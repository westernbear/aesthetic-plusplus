//! One frame, drawn: the background, then each element in its place, the way Chromium lays out
//! Keepframe's page. Colors mix in 8-bit sRGB, as they do there.

use crate::eval::{Homography, Place, stack_of};
use crate::fonts::Faces;
use crate::model::Model;
use crate::picture::Picture;
use crate::post::PostPass;
use crate::scene::{
    AudioClip, Background, BackgroundKind, Blend, ChartKind, Clip, Element, Font, Gradient, GradientKey, GradientKind,
    Kind, MotionBlur, Prop, Rgba, Scene, Shadow, Track, Transition, TransitionKind, UiComponent, Vfx2d, load_path,
    rgba,
};
use crate::svg::SvgLook;
use crate::text::{AdvancedTextFrame, Text, draw_advanced_text, lacking};
use crate::ui::Ui;
use crate::vfx;
use crate::video::{Clip as VideoClip, Layer, Pictures, Playing, Reel};
use crate::{BAD_CLIP, BAD_SVG, Fonts, MISSING_ASSET, NO_GLYPH, picture};
use aes_ir::Diagnostic;
use aes_render::Gpu;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use vello_cpu::color::{AlphaColor, DynamicColor, PremulRgba8, Srgb};
use vello_cpu::kurbo::{Affine, BezPath, Circle, ParamCurve, PathSeg, Point, Rect, RoundedRect, Shape, Vec2};
use vello_cpu::peniko::{self, BlendMode, ColorStop, Compose, ImageQuality, Mix};
use vello_cpu::{Pixmap, RenderContext, Resources};

/// What one drawn frame cost: the motion-blur samples spent, and whether they were averaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameStats {
    pub samples: u32,
    pub blurred: bool,
}

/// `render`'s `--shutter` and `--samples` overrides of the scene's `motion_blur`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MotionBlurOverride {
    pub shutter: Option<f64>,
    pub samples: Option<u32>,
}

pub(crate) struct ShotStage {
    pub(crate) stage: Stage,
    pub(crate) start: u64,
    pub(crate) frames: u64,
    pub(crate) transition_in: Option<Transition>,
}

/// Path from `Scene.elements` down to any element (including inside `Group` or `Matte`).
#[derive(Clone, Copy)]
enum ElementStep {
    Root(usize),
    Child(usize),
    Matte,
}

/// A scene with everything it is drawn from.
pub struct Stage {
    scene: Scene,
    background: Option<Arc<Picture>>,
    /// What fills each element's box, in the scene's order.
    looks: Vec<ElementLook>,
    /// Tree path for every opened element indexed by its monotonic `LayerId`.
    layer_paths: Vec<Vec<ElementStep>>,
    /// Multi-shot timeline sub-stages (empty for single-shot scenes).
    pub(crate) shots: Vec<ShotStage>,
    /// Validated audio clips (absolute resolved paths inside the scene folder).
    audio: Vec<(PathBuf, AudioClip)>,
    /// The clips among them, and the background's.
    pub(crate) playing: Vec<Playing>,
    pub(crate) models: Vec<Model>,
    /// How many paths a pixel of a model gets.
    pub samples: u32,
    /// Vignette, grain, bloom and color grade, drawn over finished frames.
    post: Option<PostPass>,
    /// Overrides of the scene's `motion_blur`, set before drawing.
    motion: MotionBlurOverride,
    /// Opened for the first model.
    gpu: OnceLock<Gpu>,
}

struct ElementLook {
    /// Unique monotonic index across every opened element (top-level, Group children, Matte sources).
    layer: usize,
    look: Look,
    matte: Option<Box<ElementLook>>,
}

enum Look {
    Nothing,
    Picture(Arc<Picture>),
    Text(Box<Text>),
    /// Text whose content or letter spacing changes over time; shaped once per distinct step
    /// and tracking, shared across drawing threads.
    DynamicText(Box<DynamicText>),
    /// `/3` rich text, kinetic text, typewriter, scramble, counter, path text or slot wheel.
    AdvancedText(Box<AdvancedText>),
    Ui(Box<Ui>),
    Svg(Box<SvgLook>),
    Group(Vec<ElementLook>),
    Cursor(Option<Box<Faces>>),
}

struct AdvancedText {
    font: Font,
    faces: Faces,
}

struct DynamicText {
    canonical: crate::scene::Canonical,
    font: Font,
    faces: Arc<Faces>,
    built: Mutex<HashMap<(String, i64), Arc<Text>>>,
}

impl DynamicText {
    fn new(canonical: crate::scene::Canonical, font: Font, faces: Faces) -> DynamicText {
        DynamicText { canonical, font, faces: Arc::new(faces), built: Mutex::new(HashMap::new()) }
    }

    /// The shaped text for frame `f`: the active text step and the effective tracking.
    fn at(&self, e: &Element, f: f64) -> Arc<Text> {
        let text = e.canonical.text_at(f);
        let tracking = e.tracking_em(f).clamp(-0.5, 2.0);
        let key = (text.to_owned(), (tracking * 10_000.0).round() as i64);
        if let Some(found) = self.built.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return found.clone();
        }
        let made = Arc::new(Text::set_with(&self.canonical, text, &self.font, &self.faces, tracking));
        self.built.lock().unwrap_or_else(|e| e.into_inner()).insert(key, made.clone());
        made
    }
}

/// What drawing reuses from frame to frame. Threads that draw at once have one each.
pub struct Pen {
    ctx: RenderContext,
    resources: Resources,
}

impl Pen {
    pub fn new(stage: &Stage) -> Pen {
        let [w, h] = stage.scene.size.map(|s| s as u16);
        Pen { ctx: RenderContext::new(w, h), resources: Resources::new() }
    }
}

pub(crate) fn color([r, g, b, a]: [u8; 4]) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(r, g, b, a)
}

pub(crate) fn paint(kind: peniko::Gradient, stops: impl Iterator<Item = (f64, AlphaColor<Srgb>)>) -> peniko::Gradient {
    let stops: Vec<ColorStop> = stops
        .map(|(offset, c)| ColorStop { offset: offset as f32, color: DynamicColor::from_alpha_color(c) })
        .collect();
    kind.with_stops(stops.as_slice())
}

/// The ends of a CSS linear gradient over `r`: its corners get the first and last colors.
pub(crate) fn ends(angle: f64, r: Rect) -> (Point, Point) {
    let (sin, cos) = angle.to_radians().sin_cos();
    let half = Vec2::new(sin, -cos) * ((r.width() * sin).abs() + (r.height() * cos).abs()) / 2.0;
    (r.center() - half, r.center() + half)
}

impl Gradient {
    /// As CSS paints it over `r`.
    pub(crate) fn paint(&self, r: Rect) -> peniko::Gradient {
        let kind = match self.kind {
            GradientKind::Linear => {
                let (from, to) = ends(self.angle, r);
                peniko::Gradient::new_linear(from, to)
            }
            GradientKind::Radial => {
                let center = r.origin() + Vec2::new(self.center[0] * r.width(), self.center[1] * r.height());
                peniko::Gradient::new_radial(center, (self.radius * r.width().hypot(r.height()) / 2.0) as f32)
            }
        };
        paint(kind, self.stops.iter().map(|s| (s.offset, color(s.color.0))))
    }

    /// A frame filled with it, each pixel the nearest color. A paint takes its colors from a
    /// table, whose steps a slow gradient would show.
    fn fill(&self, [w, h]: [u32; 2]) -> Picture {
        let r = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let (from, to) = ends(self.angle, r);
        let along = to - from;
        let center = Point::new(self.center[0] * r.width(), self.center[1] * r.height());
        let radius = self.radius * r.width().hypot(r.height()) / 2.0;
        let mut out = Pixmap::new(w as u16, h as u16);
        for (i, pixel) in out.data_mut().iter_mut().enumerate() {
            let at = Point::new((i as u32 % w) as f64 + 0.5, (i as u32 / w) as f64 + 0.5);
            let t = match self.kind {
                GradientKind::Linear => (at - from).dot(along) / along.hypot2(),
                GradientKind::Radial => at.distance(center) / radius,
            };
            let next = self.stops.partition_point(|s| s.offset <= t);
            let a = &self.stops[next.saturating_sub(1)];
            let b = &self.stops[next.min(self.stops.len() - 1)];
            let u = if b.offset > a.offset { (t - a.offset) / (b.offset - a.offset) } else { 0.0 };
            let [r, g, b, alpha] = Rgba::mix(a.color, b.color, u).0;
            let af = f64::from(alpha) / 255.0;
            *pixel = PremulRgba8 {
                r: (f64::from(r) * af).round().clamp(0.0, 255.0) as u8,
                g: (f64::from(g) * af).round().clamp(0.0, 255.0) as u8,
                b: (f64::from(b) * af).round().clamp(0.0, 255.0) as u8,
                a: alpha,
            };
        }
        if self.stops.iter().all(|s| s.color.0[3] == 255) {
            out.set_may_have_transparency(false);
        }
        Picture::new(out)
    }
}

/// Keeps of the layer drawn so far what `mask` is opaque over, and nothing outside `r`.
pub(crate) fn keep(ctx: &mut RenderContext, mask: peniko::Gradient, r: Rect) {
    ctx.push_blend_layer(BlendMode::new(Mix::Normal, Compose::DestIn));
    ctx.set_paint(mask);
    ctx.fill_rect(&r);
    ctx.pop_layer();
}

pub(crate) fn show(ctx: &mut RenderContext, picture: &Picture, r: Rect) {
    let [a, b, c, d, _, _] = ctx.transform().as_coeffs();
    let (brush, [w, h]) = picture.brush([a.hypot(b) * r.width(), c.hypot(d) * r.height()], ImageQuality::Medium);
    ctx.set_paint(brush);
    ctx.set_paint_transform(Affine::new([r.width() / w, 0.0, 0.0, r.height() / h, r.x0, r.y0]));
    ctx.fill_rect(&r);
    ctx.reset_paint_transform();
}

impl Stage {
    /// Reads what `scene`, saved in the folder `dir`, is drawn from. `None` where something is
    /// missing: `found` says what.
    pub fn open(scene: Scene, dir: &Path, fonts: Fonts, found: &mut Vec<Diagnostic>) -> Option<Stage> {
        Self::open_with_assets(scene, dir, fonts, &[], found)
    }

    /// Like [`Stage::open`], also threading external 3D asset registry roots (`--assets`) into
    /// embedded `scene_3d` layers and multi-shot sub-stages.
    pub fn open_with_assets(
        scene: Scene,
        dir: &Path,
        mut fonts: Fonts,
        asset_roots: &[PathBuf],
        found: &mut Vec<Diagnostic>,
    ) -> Option<Stage> {
        let mut read = BTreeMap::new();
        let mut whole = true;
        let mut open = |at: &str, path: &str, found: &mut Vec<Diagnostic>| -> Option<Arc<Picture>> {
            let picture = read.entry(path.to_owned()).or_insert_with(|| picture::read(dir, path).map(Arc::new));
            let missing = |e: &String| found.push(Diagnostic::new(&MISSING_ASSET, Some(at.into()), e));
            picture.as_ref().map_err(missing).ok().cloned()
        };
        let mut playing = vec![];
        // Whether the clip of a layer can be played. If not, its poster stays on.
        let mut play = |layer: Layer, at: &str, path: &str, rate: f64, found: &mut Vec<Diagnostic>| {
            let file = picture::inside(dir, path)
                .and_then(|f| VideoClip::open(&f).map(|_| f).map_err(|e| format!("{path}: {e}")));
            match file {
                Ok(file) => playing.push(Playing { layer, file, rate }),
                Err(e) => found.push(Diagnostic::new(&BAD_CLIP, Some(at.into()), e)),
            }
            playing.last().is_some_and(|p| p.layer == layer)
        };
        let bg = &scene.background;
        let background = match bg.kind {
            BackgroundKind::Video if !play(None, "#background", &bg.value, bg.video_rate, found) => {
                let poster = bg.poster.as_ref().map(|poster| open("#background", poster, found));
                whole &= !matches!(poster, Some(None));
                poster.flatten()
            }
            BackgroundKind::Image => {
                let picture = open("#background", &bg.value, found);
                whole &= picture.is_some();
                picture
            }
            BackgroundKind::Gradient if bg.gradient_keys.is_empty() => {
                bg.gradient.as_ref().map(|g| Arc::new(g.fill(scene.size)))
            }
            _ => None,
        };
        let mut shots = vec![];
        if !scene.shots.is_empty() {
            for (sh, (start, overlap)) in scene.shots.iter().zip(scene.shot_spans()) {
                let sub_scene = Scene {
                    schema: scene.schema.clone(),
                    size: scene.size,
                    fps: scene.fps,
                    frames: sh.frames,
                    background: sh.background.clone(),
                    camera: sh.camera.clone(),
                    elements: sh.elements.clone(),
                    shots: vec![],
                    ui: sh.ui.clone(),
                    audio: vec![],
                    post: sh.post.clone(),
                    motion_blur: None,
                };
                match Stage::open_with_assets(sub_scene, dir, fonts.clone(), asset_roots, found) {
                    Some(stage) => shots.push(ShotStage {
                        stage,
                        start,
                        frames: sh.frames,
                        transition_in: sh.transition_in.clone().map(|mut t| {
                            t.duration = overlap;
                            t
                        }),
                    }),
                    None => whole = false,
                }
            }
        }
        let mut audio = vec![];
        for clip in &scene.audio {
            match picture::inside(dir, &clip.path) {
                Ok(path) => audio.push((path, clip.clone())),
                Err(why) => {
                    found.push(Diagnostic::new(&MISSING_ASSET, Some(clip.id.clone()), why));
                    whole = false;
                }
            }
        }
        let (mut looks, mut models, mut layer_paths) = (vec![], vec![], vec![]);
        let mut cur_path = vec![];
        #[allow(clippy::too_many_arguments)]
        fn open_one(
            scene: &Scene,
            e: &Element,
            cur_path: &mut Vec<ElementStep>,
            layer_paths: &mut Vec<Vec<ElementStep>>,
            dir: &Path,
            asset_roots: &[PathBuf],
            fonts: &mut Fonts,
            read: &mut BTreeMap<String, Result<Arc<Picture>, String>>,
            playing: &mut Vec<Playing>,
            models: &mut Vec<Model>,
            found: &mut Vec<Diagnostic>,
        ) -> Option<ElementLook> {
            let layer = layer_paths.len();
            layer_paths.push(cur_path.clone());
            let mut open_pic = |at: &str, path: &str, found: &mut Vec<Diagnostic>| -> Option<Arc<Picture>> {
                let picture = read.entry(path.to_owned()).or_insert_with(|| picture::read(dir, path).map(Arc::new));
                let missing = |e: &String| found.push(Diagnostic::new(&MISSING_ASSET, Some(at.into()), e));
                picture.as_ref().map_err(missing).ok().cloned()
            };
            let mut play = |layer: Layer, at: &str, path: &str, rate: f64, found: &mut Vec<Diagnostic>| {
                let file = picture::inside(dir, path)
                    .and_then(|f| VideoClip::open(&f).map(|_| f).map_err(|e| format!("{path}: {e}")));
                match file {
                    Ok(file) => playing.push(Playing { layer, file, rate }),
                    Err(e) => found.push(Diagnostic::new(&BAD_CLIP, Some(at.into()), e)),
                }
                playing.last().is_some_and(|p| p.layer == layer)
            };
            let mut faces = |at: &str, font: &Font, text: &str, found: &mut Vec<Diagnostic>| {
                let faces = fonts.resolve(at, font, text, dir, found)?;
                let lacking = lacking(text, &faces);
                if !lacking.is_empty() {
                    let message = format!("no font here has a glyph for {lacking:?}");
                    found.push(Diagnostic::new(&NO_GLYPH, Some(at.into()), message));
                }
                Some(faces)
            };
            let c = &e.canonical;
            let look = if e.kind == Kind::Model
                && let Some(s3d) = &e.scene_3d
            {
                let model = Model::open_scene3d(layer, e, s3d, dir, scene.fps, &e.live_textures, fonts, asset_roots);
                let missing = |why| found.push(Diagnostic::new(&MISSING_ASSET, Some(e.id.clone()), why));
                model.map(|m| models.push(m)).map_err(missing).ok().map(|()| Look::Nothing)
            } else if let (Kind::Model, Some(path)) = (e.kind, &c.model) {
                let model = Model::open(layer, e, path, dir, scene.frames);
                let missing = |why| found.push(Diagnostic::new(&MISSING_ASSET, Some(e.id.clone()), why));
                model.map(|m| models.push(m)).map_err(missing).ok().map(|()| Look::Nothing)
            } else if e.kind == Kind::Group {
                let mut children = Vec::with_capacity(e.children.len());
                let mut ok = true;
                for (ci, ch) in e.children.iter().enumerate() {
                    cur_path.push(ElementStep::Child(ci));
                    match open_one(
                        scene,
                        ch,
                        cur_path,
                        layer_paths,
                        dir,
                        asset_roots,
                        fonts,
                        read,
                        playing,
                        models,
                        found,
                    ) {
                        Some(cl) => children.push(cl),
                        None => ok = false,
                    }
                    cur_path.pop();
                }
                ok.then_some(Look::Group(children))
            } else if e.kind == Kind::Cursor {
                let tag_faces = e
                    .cursor
                    .as_ref()
                    .and_then(|cur| cur.tag.as_deref())
                    .and_then(|tag| fonts.resolve(&e.id, &Font::default(), tag, dir, &mut vec![]).map(Box::new));
                Some(Look::Cursor(tag_faces))
            } else if matches!(e.kind, Kind::Shape | Kind::Shader | Kind::Adjustment | Kind::Particles) {
                Some(Look::Nothing)
            } else if e.kind == Kind::Ui {
                match scene.ui.iter().flat_map(|ui| &ui.components).find(|c| c.id == e.id) {
                    Some(root) => {
                        let labels = root.labels();
                        let faces = if labels.is_empty() {
                            Some(None)
                        } else {
                            faces(&e.id, &Font::default(), &labels, found).map(Some)
                        };
                        faces.map(|faces| Look::Ui(Box::new(Ui { root: root.clone(), faces })))
                    }
                    None => Some(Look::Nothing),
                }
            } else if e.kind == Kind::Text
                && let Some(font) = c.font.as_ref()
                && (c.text.is_some() || !c.text_steps.is_empty() || c.rich_text.is_some() || c.text_mode.is_some())
            {
                let advanced = c.rich_text.is_some() || c.kinetic.is_some() || c.text_mode.is_some();
                if advanced {
                    let mut sample = c.text.clone().unwrap_or_default();
                    if let Some(rt) = &c.rich_text {
                        for sp in &rt.spans {
                            sample.push_str(&sp.text);
                        }
                    }
                    if let Some(crate::scene::TextMode::SlotWheel { items, .. }) = &c.text_mode {
                        for it in items {
                            sample.push_str(it);
                        }
                    }
                    if sample.is_empty() {
                        sample.push('0');
                    }
                    faces(&e.id, font, &sample, found)
                        .map(|faces| Look::AdvancedText(Box::new(AdvancedText { font: font.clone(), faces })))
                } else {
                    let dynamic =
                        !c.text_steps.is_empty() || e.tracks.contains_key(&Prop::Tracking) || c.tracking.is_some();
                    if dynamic {
                        let mut all = String::new();
                        if let Some(text) = &c.text {
                            all.push_str(text);
                        }
                        for step in &c.text_steps {
                            all.push_str(&step.text);
                        }
                        if all.is_empty() {
                            Some(Look::Nothing)
                        } else {
                            faces(&e.id, font, &all, found).map(|faces| {
                                Look::DynamicText(Box::new(DynamicText::new(c.clone(), font.clone(), faces)))
                            })
                        }
                    } else {
                        let text = c.text.as_deref().unwrap_or("");
                        if text.is_empty() {
                            Some(Look::Nothing)
                        } else {
                            faces(&e.id, font, text, found)
                                .map(|faces| Look::Text(Box::new(Text::set(c, text, font, &faces))))
                        }
                    }
                }
            } else if e.kind == Kind::Svg {
                match e.svg.as_ref().map(SvgLook::open) {
                    Some(Ok(look)) => Some(Look::Svg(Box::new(look))),
                    Some(Err(why)) => {
                        found.push(Diagnostic::new(&BAD_SVG, Some(e.id.clone()), why));
                        None
                    }
                    None => {
                        let why = "an `svg` element needs an `svg` object".to_string();
                        found.push(Diagnostic::new(&BAD_SVG, Some(e.id.clone()), why));
                        None
                    }
                }
            } else if let Some(path) = &c.texture {
                match &c.video {
                    Some(clip) if play(Some(layer), &e.id, clip, c.video_rate, found) => Some(Look::Nothing),
                    _ => open_pic(&e.id, path, found).map(Look::Picture),
                }
            } else if let Some(clip) = &c.video {
                let _ = play(Some(layer), &e.id, clip, c.video_rate, found);
                Some(Look::Nothing)
            } else {
                Some(Look::Nothing)
            };
            let matte = match &e.matte {
                Some(m) => {
                    cur_path.push(ElementStep::Matte);
                    let ml = open_one(
                        scene,
                        &m.source,
                        cur_path,
                        layer_paths,
                        dir,
                        asset_roots,
                        fonts,
                        read,
                        playing,
                        models,
                        found,
                    );
                    cur_path.pop();
                    Some(Box::new(ml?))
                }
                None => None,
            };
            look.map(|look| ElementLook { layer, look, matte })
        }
        for (i, e) in scene.elements.iter().enumerate() {
            cur_path.clear();
            cur_path.push(ElementStep::Root(i));
            match open_one(
                &scene,
                e,
                &mut cur_path,
                &mut layer_paths,
                dir,
                asset_roots,
                &mut fonts,
                &mut read,
                &mut playing,
                &mut models,
                found,
            ) {
                Some(el) => looks.push(el),
                None => {
                    whole = false;
                    looks.push(ElementLook { layer: 0, look: Look::Nothing, matte: None });
                }
            }
        }
        let post = scene.post.as_ref().map(PostPass::new);
        whole.then_some(Stage {
            background,
            looks,
            layer_paths,
            shots,
            audio,
            playing,
            models,
            samples: 64,
            post,
            motion: MotionBlurOverride::default(),
            gpu: OnceLock::new(),
            scene,
        })
    }

    /// Sets path-tracing samples per pixel for 3D layers on this stage and all shot sub-stages.
    pub fn set_samples(&mut self, samples: u32) {
        self.samples = samples;
        for sh in &mut self.shots {
            sh.stage.set_samples(samples);
        }
    }

    /// Looks up an element anywhere in the scene tree by its monotonic `layer` id.
    pub(crate) fn element_by_layer(&self, layer: usize) -> &Element {
        let steps = &self.layer_paths[layer];
        let ElementStep::Root(root_i) = steps[0] else { unreachable!("element path starts with Root") };
        let mut cur = &self.scene.elements[root_i];
        for step in &steps[1..] {
            cur = match *step {
                ElementStep::Child(ci) => &cur.children[ci],
                ElementStep::Matte => &cur.matte.as_ref().expect("matte exists").source,
                ElementStep::Root(_) => unreachable!("Root only at index 0"),
            };
        }
        cur
    }

    /// Which shot indices (1 or 2 during a transition) are active at global frame `f`, with each
    /// shot's local frame number.
    pub(crate) fn active_shots(&self, f: f64) -> Vec<(usize, f64)> {
        let local = |s: &ShotStage| (f - s.start as f64).clamp(0.0, (s.frames.saturating_sub(1)) as f64);
        for idx in 1..self.shots.len() {
            let curr = &self.shots[idx];
            if let Some(tr) = &curr.transition_in
                && tr.kind != TransitionKind::Cut
                && tr.duration > 0
            {
                let t0 = curr.start as f64;
                let t1 = t0 + tr.duration as f64;
                if f >= t0 && f < t1 {
                    return vec![(idx - 1, local(&self.shots[idx - 1])), (idx, local(curr))];
                }
            }
        }
        let active =
            self.shots.iter().rposition(|s| f >= s.start as f64).or_else(|| (!self.shots.is_empty()).then_some(0));
        active.map(|idx| vec![(idx, local(&self.shots[idx]))]).unwrap_or_default()
    }

    /// Resolved audio clips inside the scene's directory, ready for `aes_media::Encoder`.
    pub fn resolved_audio(&self) -> &[(PathBuf, AudioClip)] {
        &self.audio
    }

    pub(crate) fn gpu(&self) -> io::Result<&Gpu> {
        if self.gpu.get().is_none() {
            _ = self.gpu.set(Gpu::new().map_err(io::Error::other)?);
        }
        Ok(self.gpu.get().expect("set above"))
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Sets `render`'s motion-blur overrides for frames drawn after this.
    pub fn with_motion_blur(&mut self, shutter: Option<f64>, samples: Option<u32>) -> &mut Self {
        self.motion = MotionBlurOverride { shutter, samples };
        self
    }

    /// The motion blur in force: the scene's, with `render`'s overrides applied.
    fn motion_blur(&self) -> Option<MotionBlur> {
        if self.motion.samples == Some(1) {
            return None;
        }
        let overridden = self.motion.shutter.is_some() || self.motion.samples.is_some();
        let mut blur = match (&self.scene.motion_blur, overridden) {
            (Some(blur), _) => blur.clone(),
            (None, true) => {
                MotionBlur { shutter: 0.5, max_samples: 16, start_threshold: 0.002, split_threshold: 0.004 }
            }
            (None, false) => return None,
        };
        if let Some(shutter) = self.motion.shutter {
            blur.shutter = shutter;
        }
        if let Some(samples) = self.motion.samples {
            blur.max_samples = samples;
        }
        blur.max_samples = blur.max_samples.clamp(1, 256);
        (blur.shutter.is_finite() && blur.shutter > 0.0 && blur.max_samples > 1).then_some(blur)
    }

    /// Frame `f`, opaque, with what `Reel::at` gives for it.
    pub fn draw(&self, pen: &mut Pen, clips: &Pictures, f: f64) -> Pixmap {
        let mut out = self.raw_draw(pen, clips, f);
        self.apply_post(&mut out, f);
        out
    }

    fn apply_post(&self, out: &mut Pixmap, f: f64) {
        if let Some(post) = &self.post {
            post.apply(out, f);
        }
    }

    fn raw_draw(&self, pen: &mut Pen, clips: &Pictures, f: f64) -> Pixmap {
        if !self.shots.is_empty() {
            let composite = self.draw_shots(pen, clips, f);
            // The master camera runs on the film clock, including during overlaps.
            if let Some(cam) = &self.scene.camera {
                let view = cam.view_affine(f, self.scene.fps, self.scene.size);
                let (rx, ry) = cam.tilt_deg(f);
                if view != Affine::IDENTITY || rx != 0.0 || ry != 0.0 {
                    return warp_camera(&composite, view, rx, ry);
                }
            }
            return composite;
        }
        self.draw_layers(pen, clips, f, None)
    }

    fn draw_layers(&self, pen: &mut Pen, clips: &Pictures, f: f64, target: Option<(&str, [f64; 4])>) -> Pixmap {
        let [w, h] = self.scene.size;
        let Pen { ctx, resources } = pen;
        ctx.reset();
        let bg = &self.scene.background;
        let all = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        ctx.set_paint(color(
            if bg.kind == BackgroundKind::Color { rgba(&bg.value) } else { None }.unwrap_or([0, 0, 0, 255]),
        ));
        ctx.fill_rect(&all);
        if let Some(picture) = clips.layers.get(&None).or(self.background.as_ref()) {
            show(ctx, picture, all);
        } else if let (BackgroundKind::Gradient, Some(g)) = (bg.kind, bg.gradient_at(f)) {
            show(ctx, &g.fill(self.scene.size), all);
        }
        let cam_view =
            self.scene.camera.as_ref().map_or(Affine::IDENTITY, |c| c.view_affine(f, self.scene.fps, self.scene.size));
        for i in self.scene.stack(f) {
            let el = &self.scene.elements[i];
            let mut view = cam_view;
            if let Some((id, [l, t, r, b])) = target
                && el.id == id
                && let Some([x, y, u, v]) = el.bounds_under(f, self.scene.size, cam_view)
                && u - x > 1e-6
                && v - y > 1e-6
            {
                view = Affine::translate((l, t))
                    * Affine::scale_non_uniform((r - l) / (u - x), (b - t) / (v - y))
                    * Affine::translate((-x, -y))
                    * cam_view;
            }
            self.element_item(ctx, resources, clips, el, &self.looks[i], view, f, true);
        }
        ctx.flush();
        let mut out = Pixmap::new(w as u16, h as u16);
        ctx.render(&mut out, resources);
        if let Some(cam) = &self.scene.camera {
            let (rx, ry) = cam.tilt_deg(f);
            if rx != 0.0 || ry != 0.0 {
                out = warp_camera(&out, Affine::IDENTITY, rx, ry);
            }
        }
        out
    }

    /// Evaluates a multi-shot timeline at global frame `f`, blending overlapping transitions.
    /// Uses pre-decoded per-shot `Pictures` from `Reel::at` when available so video/3D decoding is O(N).
    fn draw_shots(&self, pen: &mut Pen, clips: &Pictures, f: f64) -> Pixmap {
        let [w, h] = self.scene.size;
        let draw_shot = |pen: &mut Pen, si: usize, local_f: f64, target: Option<(&str, [f64; 4])>| -> Pixmap {
            let s = &self.shots[si];
            let fallback;
            let pictures = if let Some(items) = clips.shots.get(&si) {
                items
            } else {
                fallback = Reel::new(&s.stage).at(local_f).unwrap_or_default();
                &fallback
            };
            let mut out = s.stage.draw_layers(pen, pictures, local_f, target);
            s.stage.apply_post(&mut out, local_f);
            out
        };
        let active = self.active_shots(f);
        match active.as_slice() {
            [(si_a, lf_a), (si_b, lf_b)] => {
                let curr = &self.shots[*si_b];
                if let Some(tr) = &curr.transition_in
                    && tr.duration > 0
                {
                    let p = if tr.duration == 1 { 0.5 } else { *lf_b / tr.duration as f64 };
                    let target = self.scene.match_box(*si_b, *lf_a, *lf_b, p);
                    let pa = draw_shot(pen, *si_a, *lf_a, target);
                    let pb = draw_shot(pen, *si_b, *lf_b, target);
                    return vfx::blend_transition(&pa, &pb, tr, p);
                }
                draw_shot(pen, *si_b, *lf_b, None)
            }
            [(si, lf)] => draw_shot(pen, *si, *lf, None),
            _ => Pixmap::new(w as u16, h as u16),
        }
    }

    /// Draws frame `f` into `out` with the scene's post pass and adaptive motion blur, and
    /// reports what it cost. Without clip layers this matches `Stage::draw` when no blur applies.
    pub fn draw_frame(&self, pen: &mut Pen, f: f64, out: &mut Pixmap) -> FrameStats {
        self.draw_frame_with(pen, &Pictures::default(), f, out)
    }

    /// `draw_frame` with the clips `Reel::at` decoded for `f`; sub-frame samples share them.
    // ponytail: motion-blurred samples reuse the frame's decoded clip pictures; fetch sub-time pictures if sub-frame blurs of moving clips are needed.
    pub fn draw_frame_with(&self, pen: &mut Pen, clips: &Pictures, f: f64, out: &mut Pixmap) -> FrameStats {
        let [w, h] = self.scene.size;
        let mut single = |out: &mut Pixmap| {
            *out = self.raw_draw(pen, clips, f);
            self.apply_post(out, f);
            FrameStats { samples: 1, blurred: false }
        };
        let Some(blur) = self.motion_blur() else { return single(out) };
        if f.fract() != 0.0 {
            return single(out);
        }
        let max_f = self.scene.frames.saturating_sub(1) as f64;
        let t_lo = (f - blur.shutter / 2.0).clamp(0.0, max_f);
        let t_hi = (f + blur.shutter / 2.0).clamp(0.0, max_f);
        // A scene with no time under the shutter spends one sample.
        if t_lo >= t_hi {
            return single(out);
        }
        // Still frames cost one sample: skip the endpoints when nothing moves across the shutter.
        if self.is_static(t_lo, f, t_hi) {
            return single(out);
        }
        if blur.max_samples == 2 {
            let lo = self.raw_draw(pen, clips, t_lo);
            let hi = self.raw_draw(pen, clips, t_hi);
            if changed(&lo, &hi) <= blur.start_threshold {
                *out = lo;
                self.apply_post(out, f);
                return FrameStats { samples: 2, blurred: false };
            }
            let smp = [(t_lo, lo), (t_hi, hi)];
            *out = blend_samples(&smp, &smp[0].1, [w, h]);
            self.apply_post(out, f);
            return FrameStats { samples: 2, blurred: true };
        }
        let mid = self.raw_draw(pen, clips, f);
        let lo = self.raw_draw(pen, clips, t_lo);
        let hi = self.raw_draw(pen, clips, t_hi);
        let probe = changed(&lo, &mid).max(changed(&mid, &hi));
        if probe <= blur.start_threshold {
            *out = mid;
            self.apply_post(out, f);
            return FrameStats { samples: 3, blurred: false };
        }
        let mut smp: Vec<(f64, Pixmap)> = vec![(t_lo, lo), (f, mid), (t_hi, hi)];
        smp.sort_by(|a, b| a.0.total_cmp(&b.0));
        while (smp.len() as u32) < blur.max_samples {
            let mut worst = (f64::NEG_INFINITY, 0usize);
            for i in 0..smp.len() - 1 {
                let d = changed(&smp[i].1, &smp[i + 1].1);
                if d > worst.0 {
                    worst = (d, i);
                }
            }
            if worst.0 <= blur.split_threshold {
                break;
            }
            let t_new = (smp[worst.1].0 + smp[worst.1 + 1].0) / 2.0;
            let drawn = self.raw_draw(pen, clips, t_new);
            smp.insert(worst.1 + 1, (t_new, drawn));
        }
        // Trapezoid weights over the shutter interval; an empty weight
        // falls back to the middle sample rather than black.
        let fallback = smp.iter().find(|(t, _)| *t == f).map_or(&smp[0].1, |(_, p)| p);
        *out = blend_samples(&smp, fallback, [w, h]);
        self.apply_post(out, f);
        FrameStats { samples: smp.len() as u32, blurred: true }
    }

    /// Draws `frames`, as many at once as there are cores, and hands them to `take` in order.
    pub fn play<E: From<io::Error>>(
        &self,
        frames: &[f64],
        mut take: impl FnMut(f64, Pixmap) -> Result<(), E>,
    ) -> Result<(), E> {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let mut pens: Vec<Pen> = (0..cores.min(frames.len())).map(|_| Pen::new(self)).collect();
        let mut reel = Reel::new(self);
        let mut drawn = vec![];
        // Each round draws the next frames while those of the last are taken.
        for some in frames.chunks(cores).chain([&[][..]]) {
            let clips = some.iter().map(|f| reel.at(*f)).collect::<Result<Vec<_>, _>>()?;
            drawn = std::thread::scope(|scope| {
                let jobs = pens.iter_mut().zip(some).zip(&clips);
                let drawing: Vec<_> =
                    jobs.map(|((pen, f), clips)| scope.spawn(move || (*f, self.draw(pen, clips, *f)))).collect();
                drawn.drain(..).try_for_each(|(f, picture)| take(f, picture))?;
                Ok::<_, E>(drawing.into_iter().map(|d| d.join().expect("drawing does not panic")).collect())
            })?;
        }
        Ok(())
    }

    /// Draws `frames`, as many at once as there are cores, and hands them and what each cost to
    /// `take` in order. Clip frames are decoded in order before each round draws.
    pub fn play_with_stats<E: From<io::Error>>(
        &self,
        frames: &[f64],
        mut take: impl FnMut(f64, FrameStats, Pixmap) -> Result<(), E>,
    ) -> Result<(), E> {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let mut pens: Vec<Pen> = (0..cores.min(frames.len())).map(|_| Pen::new(self)).collect();
        let mut reel = Reel::new(self);
        let mut drawn = vec![];
        for some in frames.chunks(cores).chain([&[][..]]) {
            let clips = some.iter().map(|f| reel.at(*f)).collect::<Result<Vec<_>, _>>()?;
            drawn = std::thread::scope(|scope| {
                let jobs = pens.iter_mut().zip(some).zip(&clips);
                let drawing: Vec<_> = jobs
                    .map(|((pen, f), clips)| {
                        scope.spawn(move || {
                            let [w, h] = self.scene.size;
                            let mut out = Pixmap::new(w as u16, h as u16);
                            let stats = self.draw_frame_with(pen, clips, *f, &mut out);
                            (*f, stats, out)
                        })
                    })
                    .collect();
                drawn.drain(..).try_for_each(|(f, stats, picture)| take(f, stats, picture))?;
                Ok::<_, E>(drawing.into_iter().map(|d| d.join().expect("drawing does not panic")).collect())
            })?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn element_item(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        outer: Affine,
        f: f64,
        allow_echo: bool,
    ) {
        if allow_echo {
            let (ow, oh) = (ctx.width(), ctx.height());
            let full_r = Rect::new(0.0, 0.0, f64::from(ow), f64::from(oh));
            for pass in &e.vfx {
                if let Vfx2d::Echo { copies, step_frames, decay } = pass {
                    let n = (*copies).min(16);
                    for k in (1..=n).rev() {
                        let ef = f - f64::from(k) * step_frames;
                        if ef < e.visible[0] as f64 {
                            continue;
                        }
                        let ghost_op = decay.clamp(0.0, 1.0).powi(k as i32);
                        if ghost_op > 0.01 {
                            let mut off = RenderContext::new(ow, oh);
                            self.element_item(&mut off, resources, clips, e, el_look, outer, ef, false);
                            off.flush();
                            let mut ghost = Pixmap::new(ow, oh);
                            off.render(&mut ghost, resources);
                            let blend = e.blend.unwrap_or(Blend::Normal);
                            if matches!(blend, Blend::Add | Blend::ColorDodge | Blend::Difference | Blend::Exclusion) {
                                ctx.set_transform(Affine::IDENTITY);
                                ctx.flush();
                                let mut canvas = Pixmap::new(ow, oh);
                                ctx.render(&mut canvas, resources);
                                vfx::composite_blend(&mut canvas, &ghost, 0, 0, blend, ghost_op);
                                ctx.reset();
                                show(ctx, &Picture::new(canvas), full_r);
                            } else {
                                let mode = match blend {
                                    Blend::Screen => Some(BlendMode::new(Mix::Screen, Compose::SrcOver)),
                                    Blend::Overlay => Some(BlendMode::new(Mix::Overlay, Compose::SrcOver)),
                                    Blend::Multiply => Some(BlendMode::new(Mix::Multiply, Compose::SrcOver)),
                                    _ => None,
                                };
                                ctx.set_transform(Affine::IDENTITY);
                                ctx.push_layer(None, mode, Some(ghost_op as f32), None, None);
                                show(ctx, &Picture::new(ghost), full_r);
                                ctx.pop_layer();
                            }
                        }
                    }
                }
            }
        }
        let opacity = e.prop(Prop::Opacity, f).clamp(0.0, 1.0);
        let r = e.canonical.rect();
        if opacity == 0.0 || r.area() == 0.0 {
            return;
        }
        if e.kind == Kind::Adjustment {
            self.draw_adjustment(ctx, resources, clips, e, el_look, outer, f, opacity);
            ctx.reset_transform();
            return;
        }
        let custom_blend =
            matches!(e.blend, Some(Blend::Add | Blend::ColorDodge | Blend::Difference | Blend::Exclusion));
        let ext_filter = e.filter.as_ref().is_some_and(|fl| {
            fl.contrast.is_some() || fl.grayscale.is_some() || fl.invert.is_some() || fl.hue_rotate.is_some()
        });
        let has_pixel_vfx = e.vfx.iter().any(|v| !matches!(v, Vfx2d::Echo { .. }));
        let special_clip = matches!(e.clip, Some(Clip::Gradient { .. } | Clip::Path { invert: true, .. }));
        let v3_offscreen = e.matte.is_some() || custom_blend || ext_filter || has_pixel_vfx || special_clip;
        if v3_offscreen {
            self.element_v3_offscreen(ctx, resources, clips, e, el_look, outer, f, opacity);
            ctx.reset_transform();
            return;
        }
        let v2 = e.filter.is_some()
            || !e.shadow.is_empty()
            || e.blend.is_some()
            || e.clip.is_some()
            || e.backdrop_blur.is_some();
        if !v2 {
            match e.place(f, self.scene.size).under(outer) {
                Place::Flat(at) => self.content_item(ctx, resources, clips, e, el_look, f, at, opacity),
                Place::Tilted(h) => {
                    let Some((picture, at)) = self.tilted_item(clips, e, el_look, f, h, false, false) else {
                        return;
                    };
                    ctx.push_opacity_layer(opacity as f32);
                    ctx.set_transform(Affine::translate(at.origin().to_vec2()));
                    ctx.set_paint(picture.brush([at.width(), at.height()], ImageQuality::Low).0);
                    ctx.fill_rect(&at.with_origin(Point::ZERO));
                    ctx.pop_layer();
                }
            }
            ctx.reset_transform();
            return;
        }
        self.element_v2_item(ctx, resources, clips, e, el_look, outer, f);
        ctx.reset_transform();
    }

    /// Draws a regional adjustment layer over the pixels already painted beneath its shape/mask.
    #[allow(clippy::too_many_arguments)]
    fn draw_adjustment(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        outer: Affine,
        f: f64,
        opacity: f64,
    ) {
        let Some(adj) = &e.adjustment else { return };
        let (cw_ctx, ch_ctx) = (ctx.width(), ctx.height());
        let [w, h] = [u32::from(cw_ctx), u32::from(ch_ctx)];
        ctx.set_transform(Affine::IDENTITY);
        ctx.flush();
        let mut canvas = Pixmap::new(cw_ctx, ch_ctx);
        ctx.render(&mut canvas, resources);

        let place = e.place(f, self.scene.size).under(outer);
        let r = e.canonical.rect();
        let Some(bbox) = place_bbox(&place, r) else { return };
        let x0 = bbox[0].clamp(0.0, f64::from(w)).floor() as u32;
        let y0 = bbox[1].clamp(0.0, f64::from(h)).floor() as u32;
        let x1 = bbox[2].clamp(0.0, f64::from(w)).ceil() as u32;
        let y1 = bbox[3].clamp(0.0, f64::from(h)).ceil() as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (cw, ch) = ((x1 - x0) as u16, (y1 - y0) as u16);
        let mut crop = Pixmap::new(cw, ch);
        for yy in 0..ch {
            for xx in 0..cw {
                crop.set_pixel(xx, yy, canvas.sample((x0 + u32::from(xx)) as u16, (y0 + u32::from(yy)) as u16));
            }
        }
        vfx::apply_adjustment_spec(&mut crop, adj, f);

        let clip_region = placed_box_path(r, &place, corner_round(e));
        if let (Some(matte_spec), Some(matte_look)) = (&e.matte, &el_look.matte) {
            let mut full_adj = Pixmap::new(cw_ctx, ch_ctx);
            let mut mctx = RenderContext::new(cw_ctx, ch_ctx);
            mctx.push_clip_layer(&clip_region);
            show(&mut mctx, &Picture::new(crop), Rect::new(f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1)));
            mctx.pop_layer();
            mctx.flush();
            mctx.render(&mut full_adj, resources);
            let matte_pix = self.render_element_offscreen(
                clips,
                &matte_spec.source,
                matte_look,
                outer,
                f,
                cw_ctx,
                ch_ctx,
                resources,
            );
            vfx::apply_matte(&mut full_adj, &matte_pix, matte_spec.mode);
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_opacity_layer(opacity as f32);
            show(ctx, &Picture::new(full_adj), Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
            ctx.pop_layer();
            return;
        }
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(Some(&clip_region), None, Some(opacity as f32), None, None);
        show(ctx, &Picture::new(crop), Rect::new(f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1)));
        ctx.pop_layer();
    }

    /// Renders any single element (such as a track-matte source) into an offscreen Pixmap.
    #[allow(clippy::too_many_arguments)]
    fn render_element_offscreen(
        &self,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        outer: Affine,
        f: f64,
        w: u16,
        h: u16,
        resources: &mut Resources,
    ) -> Pixmap {
        let mut off = RenderContext::new(w, h);
        self.element_item(&mut off, resources, clips, e, el_look, outer, f, false);
        off.flush();
        let mut pix = Pixmap::new(w, h);
        off.render(&mut pix, resources);
        pix
    }

    /// Full `/3` offscreen element path supporting backdrop blur, track mattes, custom blends,
    /// extended color filters, inverted SVG/gradient clips and element-local 2D optical VFX.
    #[allow(clippy::too_many_arguments)]
    fn element_v3_offscreen(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        outer: Affine,
        f: f64,
        opacity: f64,
    ) {
        let (cw, ch) = (ctx.width(), ctx.height());
        let [w, h] = [u32::from(cw), u32::from(ch)];
        let stage_r = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let place = e.place(f, self.scene.size).under(outer);
        let r = e.canonical.rect();

        let backdrop = e
            .backdrop_blur
            .filter(|b| *b > 0.0)
            .and_then(|px| self.backdrop_blur(ctx, resources, e, &place, px.clamp(0.0, FILTER_BLUR_LIMIT)));

        let mut off = RenderContext::new(cw, ch);
        match place {
            Place::Flat(at) => self.content_v2_item(&mut off, resources, clips, e, el_look, f, at),
            Place::Tilted(hom) => {
                // Shadows yes, filter NO — filter is applied once below on `pix`.
                if let Some((pic, rect)) = self.tilted_item(clips, e, el_look, f, hom, true, false) {
                    off.set_transform(Affine::translate(rect.origin().to_vec2()));
                    off.set_paint(pic.brush([rect.width(), rect.height()], ImageQuality::Low).0);
                    off.fill_rect(&rect.with_origin(Point::ZERO));
                }
            }
        }
        off.reset_transform();
        off.flush();
        let mut pix = Pixmap::new(cw, ch);
        off.render(&mut pix, resources);

        // Apply filter (blur + extended color adjust) once.
        if let Some(fl) = &e.filter {
            let blur = fl.blur.as_ref().map_or(0.0, |t| t.at(f)).clamp(0.0, FILTER_BLUR_LIMIT);
            if blur > 0.0 {
                pix = picture::blur_picture(&Picture::new(pix), blur).pixmap().clone();
            }
            let adj = vfx::ColorAdjust {
                brightness: fl.brightness.as_ref().map_or(1.0, |t| t.at(f)),
                saturate: fl.saturate.as_ref().map_or(1.0, |t| t.at(f)),
                contrast: fl.contrast.as_ref().map_or(1.0, |t| t.at(f)),
                grayscale: fl.grayscale.as_ref().map_or(0.0, |t| t.at(f)),
                invert: fl.invert.as_ref().map_or(0.0, |t| t.at(f)),
                hue_rotate: fl.hue_rotate.as_ref().map_or(0.0, |t| t.at(f)),
                ..vfx::ColorAdjust::default()
            };
            vfx::apply_color_adjust(&mut pix, adj);
        }

        // Composite rounded backdrop blur behind the element's content.
        if let Some(backdrop) = &backdrop {
            let mut bctx = RenderContext::new(cw, ch);
            paint_backdrop(&mut bctx, backdrop, &place, r, corner_round(e));
            show(&mut bctx, &Picture::new(pix), stage_r);
            bctx.flush();
            let mut combined = Pixmap::new(cw, ch);
            bctx.render(&mut combined, resources);
            pix = combined;
        }

        // Apply per-layer optical VFX relative to the element's screen bbox.
        if !e.vfx.is_empty() {
            let roi = place_bbox(&place, r)
                .filter(|b| b.iter().all(|v| v.is_finite()) && b[2] > b[0] && b[3] > b[1])
                .unwrap_or([0.0, 0.0, f64::from(w), f64::from(h)]);
            vfx::apply_vfx_list(&mut pix, &e.vfx, f, roi);
        }

        // Apply stage clip (including Gradient fade clip and inverted SVG Path clip)
        if let Some(clip) = &e.clip {
            match clip {
                Clip::Gradient { angle, stops } => {
                    let (from, to) = ends(*angle, stage_r);
                    let along = to - from;
                    let len2 = along.hypot2().max(1e-6);
                    let mut sorted: Vec<[f64; 2]> =
                        stops.iter().map(|s| [s.offset.clamp(0.0, 1.0), s.alpha.clamp(0.0, 1.0)]).collect();
                    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]));
                    let pw = usize::from(pix.width());
                    let ph = usize::from(pix.height());
                    for y in 0..ph {
                        for x in 0..pw {
                            let pt = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                            let t = ((pt - from).dot(along) / len2).clamp(0.0, 1.0);
                            let idx = sorted.partition_point(|s| s[0] <= t);
                            let a = if idx == 0 {
                                sorted[0][1]
                            } else if idx >= sorted.len() {
                                sorted[sorted.len() - 1][1]
                            } else {
                                let (a0, a1) = (sorted[idx - 1], sorted[idx]);
                                let u = if a1[0] > a0[0] { (t - a0[0]) / (a1[0] - a0[0]) } else { 0.0 };
                                a0[1] + (a1[1] - a0[1]) * u
                            };
                            let p = &mut pix.data_mut()[y * pw + x];
                            p.r = (f64::from(p.r) * a).round().clamp(0.0, 255.0) as u8;
                            p.g = (f64::from(p.g) * a).round().clamp(0.0, 255.0) as u8;
                            p.b = (f64::from(p.b) * a).round().clamp(0.0, 255.0) as u8;
                            p.a = (f64::from(p.a) * a).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                Clip::Path { d, view_box, invert: true } => {
                    if let Ok((mut path, _)) = load_path(d, view_box.unwrap_or([0.0, 0.0, f64::from(w), f64::from(h)]))
                    {
                        if let Some([vx, vy, vw, vh]) = view_box {
                            path.apply_affine(
                                Affine::scale_non_uniform(f64::from(w) / vw.max(1e-4), f64::from(h) / vh.max(1e-4))
                                    * Affine::translate((-*vx, -*vy)),
                            );
                        }
                        let mut mctx = RenderContext::new(cw, ch);
                        mctx.set_paint(color([255, 255, 255, 255]));
                        mctx.fill_path(&path);
                        mctx.flush();
                        let mut mask = Pixmap::new(cw, ch);
                        mctx.render(&mut mask, resources);
                        vfx::apply_matte(&mut pix, &mask, crate::scene::MatteMode::AlphaInvert);
                    }
                }
                _ => {
                    if let Some(Some(path)) = clip_path(e, f, self.scene.size) {
                        let mut mctx = RenderContext::new(cw, ch);
                        mctx.set_paint(color([255, 255, 255, 255]));
                        mctx.fill_path(&path);
                        mctx.flush();
                        let mut mask = Pixmap::new(cw, ch);
                        mctx.render(&mut mask, resources);
                        vfx::apply_matte(&mut pix, &mask, crate::scene::MatteMode::Alpha);
                    } else if matches!(clip_path(e, f, self.scene.size), Some(None)) {
                        return;
                    }
                }
            }
        }

        // Apply arbitrary track matte
        if let (Some(matte_spec), Some(matte_look)) = (&e.matte, &el_look.matte) {
            let matte_pix =
                self.render_element_offscreen(clips, &matte_spec.source, matte_look, outer, f, cw, ch, resources);
            vfx::apply_matte(&mut pix, &matte_pix, matte_spec.mode);
        }

        let blend = e.blend.unwrap_or(Blend::Normal);
        if matches!(blend, Blend::Add | Blend::ColorDodge | Blend::Difference | Blend::Exclusion) {
            ctx.set_transform(Affine::IDENTITY);
            ctx.flush();
            let mut canvas = Pixmap::new(cw, ch);
            ctx.render(&mut canvas, resources);
            vfx::composite_blend(&mut canvas, &pix, 0, 0, blend, opacity);
            ctx.reset();
            show(ctx, &Picture::new(canvas), stage_r);
        } else {
            let mode = match blend {
                Blend::Screen => Some(BlendMode::new(Mix::Screen, Compose::SrcOver)),
                Blend::Overlay => Some(BlendMode::new(Mix::Overlay, Compose::SrcOver)),
                Blend::Multiply => Some(BlendMode::new(Mix::Multiply, Compose::SrcOver)),
                _ => None,
            };
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, mode, Some(opacity as f32), None, None);
            show(ctx, &Picture::new(pix), stage_r);
            ctx.pop_layer();
        }
    }

    /// An element's box, cut to what is revealed of it, with `at` taking its pixels to the context's.
    #[allow(clippy::too_many_arguments)]
    fn content_item(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        f: f64,
        at: Affine,
        opacity: f64,
    ) {
        let r = e.canonical.rect();
        ctx.set_transform(at);
        let reveal = e.prop(Prop::Reveal, f).clamp(0.0, 1.0);
        let revealed = Rect { x1: r.x0 + r.width() * reveal, ..r }.to_path(0.1);
        ctx.push_layer((reveal < 1.0).then_some(&revealed), None, Some(opacity as f32), None, None);
        let whole = r.with_size((r.width().round(), r.height().round()));
        match &el_look.look {
            Look::Nothing => match e.kind {
                Kind::Shape => {
                    if let Some(sh) = &e.shape {
                        vfx::draw_shape(ctx, e, sh, f);
                    }
                }
                Kind::Shader => {
                    if let Some(sh) = &e.shader
                        && let Some((sw, shh)) = picture::whole_size(r.width().round(), r.height().round())
                    {
                        let pic = vfx::render_shader(sh, sw, shh, f, self.scene.fps);
                        vfx::show_rounded(ctx, &pic, whole, e.corner_radius);
                    }
                }
                Kind::Particles => {
                    if let Some(pt) = &e.particles
                        && let Some((pw, ph)) = picture::whole_size(r.width().round(), r.height().round())
                    {
                        let pic = vfx::render_particles(pt, pw, ph, f, self.scene.fps);
                        show(ctx, &pic, whole);
                    }
                }
                _ => {
                    if let Some(picture) = clips.layers.get(&Some(el_look.layer)) {
                        vfx::show_rounded(ctx, picture, whole, e.corner_radius);
                    }
                }
            },
            Look::Picture(p) => vfx::show_rounded(ctx, p, whole, e.corner_radius),
            Look::Text(t) => t.draw(ctx, r.origin()),
            Look::DynamicText(d) => d.at(e, f).draw(ctx, r.origin()),
            Look::AdvancedText(a) => {
                draw_advanced_text(
                    ctx,
                    &e.canonical,
                    &a.font,
                    &a.faces,
                    AdvancedTextFrame {
                        corner: r.origin(),
                        tracking_em: e.tracking_em(f),
                        frame: f,
                        fps: self.scene.fps,
                    },
                );
            }
            Look::Ui(ui) => ui.draw(ctx, r.origin(), f),
            Look::Svg(svg) => {
                let base = at * Affine::translate(r.origin().to_vec2());
                svg.draw(ctx, (r.width(), r.height()), base, f);
                ctx.set_transform(at);
            }
            Look::Cursor(faces) => {
                if let Some(cur) = &e.cursor {
                    vfx::draw_cursor(ctx, e, cur, faces.as_deref(), f);
                }
            }
            Look::Group(child_looks) => {
                // Flatten children into an offscreen RenderContext with no open layers so nested
                // Adjustment, backdrop_blur and custom Blend children never panic or reset parent state.
                let (ow, oh) = (ctx.width(), ctx.height());
                let mut off = RenderContext::new(ow, oh);
                let sx = e.scroll_x.as_ref().map_or(0.0, |t| t.at(f));
                let sy = e.scroll_y.as_ref().map_or(0.0, |t| t.at(f));
                let child_outer = at * Affine::translate((r.x0 - sx, r.y0 - sy));
                for ci in stack_of(&e.children, f) {
                    self.element_item(
                        &mut off,
                        resources,
                        clips,
                        &e.children[ci],
                        &child_looks[ci],
                        child_outer,
                        f,
                        true,
                    );
                }
                off.flush();
                let mut grp_pix = Pixmap::new(ow, oh);
                off.render(&mut grp_pix, resources);
                let full_r = Rect::new(0.0, 0.0, f64::from(ow), f64::from(oh));
                ctx.set_transform(Affine::IDENTITY);
                if e.overflow_clip {
                    let mut vp = box_shape(r, e.corner_radius);
                    vp.apply_affine(at);
                    ctx.push_clip_layer(&vp);
                    show(ctx, &Picture::new(grp_pix), full_r);
                    ctx.pop_layer();
                } else {
                    show(ctx, &Picture::new(grp_pix), full_r);
                }
                ctx.set_transform(at);
            }
        }
        let columns = e.columns(f);
        if !columns.is_empty() {
            let w = r.width();
            let stop = |x: f64, a: f64| (x / w, AlphaColor::BLACK.with_alpha(a as f32));
            let stops = columns.iter().flat_map(|([x0, x1], a)| [stop(*x0, *a), stop(*x1, *a)]);
            let across = peniko::Gradient::new_linear((r.x0, r.y0), (r.x1, r.y0));
            keep(ctx, paint(across, stops), r);
        }
        ctx.pop_layer();
    }

    /// `keepframe.scene/2` compositing: backdrop blur, stage clip, blend, shadows and filter,
    /// in the order Chromium applies them. Every layer pushed here is popped before returning.
    #[allow(clippy::too_many_arguments)]
    fn element_v2_item(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        outer: Affine,
        f: f64,
    ) {
        let r = e.canonical.rect();
        let opacity = e.prop(Prop::Opacity, f).clamp(0.0, 1.0);
        if opacity == 0.0 || r.area() == 0.0 {
            return;
        }
        let place = e.place(f, self.scene.size).under(outer);
        let clip = match clip_path(e, f, self.scene.size) {
            Some(Some(path)) => Some(path),
            Some(None) => return,
            None => None,
        };

        let backdrop = e
            .backdrop_blur
            .filter(|b| *b > 0.0)
            .and_then(|px| self.backdrop_blur(ctx, resources, e, &place, px.clamp(0.0, FILTER_BLUR_LIMIT)));

        let (blur, brightness, saturate) = filter_at(e, f);
        let filtered = blur > 0.0 || brightness != 1.0 || saturate != 1.0;
        let blend = e.blend.filter(|b| *b != Blend::Normal).and_then(|b| match b {
            Blend::Screen => Some(Mix::Screen),
            Blend::Overlay => Some(Mix::Overlay),
            Blend::Multiply => Some(Mix::Multiply),
            _ => None,
        });
        let blend_mode = blend.map(|m| BlendMode::new(m, Compose::SrcOver));

        let filtered_tile = match (&place, filtered) {
            (Place::Flat(at), true) => {
                let Some(tile) =
                    self.filtered_flat_item(clips, f, e, el_look, r, blur, brightness, saturate, *at, resources)
                else {
                    return;
                };
                Some(tile)
            }
            _ => None,
        };
        let tilted_tile = match &place {
            Place::Tilted(h) => {
                let Some(tile) = self.tilted_item(clips, e, el_look, f, *h, true, true) else { return };
                Some(tile)
            }
            Place::Flat(_) => None,
        };

        let round = corner_round(e);
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(clip.as_ref(), blend_mode, Some(opacity as f32), None, None);
        match place {
            Place::Flat(at) => {
                if let Some((picture, rect)) = filtered_tile {
                    if let Some(backdrop) = &backdrop {
                        paint_backdrop(ctx, backdrop, &place, r, round);
                    }
                    ctx.set_transform(at);
                    show(ctx, &picture, rect);
                } else {
                    ctx.set_transform(at);
                    if !e.shadow.is_empty() {
                        self.outer_shadows_item(ctx, e, el_look, f, r);
                    }
                    if let Some(backdrop) = &backdrop {
                        paint_backdrop(ctx, backdrop, &place, r, round);
                        ctx.set_transform(at);
                    }
                    if e.shadow.iter().any(|s| s.inset) {
                        inset_shadows(ctx, e, r);
                    }
                    self.content_item(ctx, resources, clips, e, el_look, f, at, 1.0);
                }
            }
            Place::Tilted(_) => {
                let Some((picture, at)) = tilted_tile else { unreachable!("prepared above") };
                if let Some(backdrop) = &backdrop {
                    paint_backdrop(ctx, backdrop, &place, r, round);
                }
                ctx.set_transform(Affine::translate(at.origin().to_vec2()));
                ctx.set_paint(picture.brush([at.width(), at.height()], ImageQuality::Low).0);
                ctx.fill_rect(&at.with_origin(Point::ZERO));
            }
        }
        ctx.set_transform(Affine::IDENTITY);
        ctx.pop_layer();
        ctx.set_transform(Affine::IDENTITY);
    }

    /// Backdrop blur: snapshot the canvas (no layer may be open for `render_with`'s assertion),
    /// crop the element's stage box plus blur padding, blur it and return the picture with the
    /// stage rect it fills. The caller paints it inside the element's own layer.
    fn backdrop_blur(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        e: &Element,
        place: &Place,
        blur_px: f64,
    ) -> Option<(Picture, Rect)> {
        let (cw_ctx, ch_ctx) = (ctx.width(), ctx.height());
        let [w, h] = [u32::from(cw_ctx), u32::from(ch_ctx)];
        ctx.set_transform(Affine::IDENTITY);
        ctx.flush();
        let mut canvas = Pixmap::new(cw_ctx, ch_ctx);
        ctx.render(&mut canvas, resources);

        let r = e.canonical.rect();
        let bbox = place_bbox(place, r)?;
        if bbox.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let deviation = blur_px.clamp(0.0, FILTER_BLUR_LIMIT);
        let pad = picture::blur_reach(deviation);
        let clamp = |v: f64, side: f64| v.clamp(0.0, side);
        let x0 = clamp(bbox[0] - pad, f64::from(w)).floor() as u32;
        let y0 = clamp(bbox[1] - pad, f64::from(h)).floor() as u32;
        let x1 = clamp(bbox[2] + pad, f64::from(w)).ceil() as u32;
        let y1 = clamp(bbox[3] + pad, f64::from(h)).ceil() as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (cw, ch) = ((x1 - x0) as u16, (y1 - y0) as u16);
        let mut crop = Pixmap::new(cw, ch);
        for yy in 0..ch {
            for xx in 0..cw {
                let p = canvas.sample((x0 + u32::from(xx)) as u16, (y0 + u32::from(yy)) as u16);
                crop.set_pixel(xx, yy, p);
            }
        }
        let blurred = picture::blur_picture(&Picture::new(crop), deviation);
        Some((blurred, Rect::new(f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1))))
    }

    /// Draws outer shadows, inset shadows and the element's content, all with `at` mapping the
    /// element's own box into the context. Used by the filtered, tilted and v3 offscreen paths.
    #[allow(clippy::too_many_arguments)]
    fn content_v2_item(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        f: f64,
        at: Affine,
    ) {
        let r = e.canonical.rect();
        if !e.shadow.is_empty() {
            ctx.set_transform(at);
            self.outer_shadows_item(ctx, e, el_look, f, r);
        }
        if e.shadow.iter().any(|s| s.inset) {
            ctx.set_transform(at);
            inset_shadows(ctx, e, r);
        }
        self.content_item(ctx, resources, clips, e, el_look, f, at, 1.0);
    }

    /// Outer shadows in the element's own box coordinates. An SVG casts the shadow of its own
    /// fill and stroke; every other element casts its box's shadow.
    fn outer_shadows_item(&self, ctx: &mut RenderContext, e: &Element, el_look: &ElementLook, f: f64, r: Rect) {
        match &el_look.look {
            Look::Svg(svg) => svg.outer_shadows(ctx, e, r, f),
            _ => box_outer_shadows(ctx, e, r),
        }
    }

    /// Draws the element into a padded local-space offscreen, applies the filter and returns the
    /// picture with the local rect it fills.
    #[allow(clippy::too_many_arguments)]
    fn filtered_flat_item(
        &self,
        clips: &Pictures,
        f: f64,
        e: &Element,
        el_look: &ElementLook,
        r: Rect,
        blur: f64,
        brightness: f64,
        saturate: f64,
        at: Affine,
        resources: &mut Resources,
    ) -> Option<(Picture, Rect)> {
        let base = match &el_look.look {
            Look::Text(t) => t.extent + r.origin().to_vec2(),
            Look::DynamicText(d) => d.at(e, f).extent + r.origin().to_vec2(),
            Look::Ui(ui) => ui.extent() + r.origin().to_vec2(),
            _ => r,
        };
        let mut bounds = base.union(r);
        let mut shadow_reach: f64 = 0.0;
        for s in e.shadow.iter().filter(|s| !s.inset) {
            let dx = s.dx.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let dy = s.dy.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let blur_s = s.blur.clamp(0.0, SHADOW_BLUR_LIMIT);
            let spread = s.spread.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let boxed = r.inflate(spread, spread) + Vec2::new(dx, dy);
            if boxed.width() <= 0.0
                || boxed.height() <= 0.0
                || ![boxed.x0, boxed.y0, boxed.x1, boxed.y1].iter().all(|v| v.is_finite())
            {
                continue;
            }
            let reach = picture::blur_reach(blur_s / 2.0) + 2.0;
            shadow_reach = shadow_reach.max(reach);
            bounds = bounds.union(boxed.inflate(reach, reach));
        }
        let pad = if blur > 0.0 { picture::blur_reach(blur) } else { 0.0 };
        if blur > 0.0 {
            bounds = bounds.inflate(pad, pad);
        }
        if let Some(frame) = local_frame(at, self.scene.size) {
            let bleed = pad + shadow_reach;
            bounds = bounds.intersect(frame.inflate(bleed, bleed));
        }
        let x0 = bounds.x0.floor();
        let y0 = bounds.y0.floor();
        let x1 = bounds.x1.ceil();
        let y1 = bounds.y1.ceil();
        let (cw, ch) =
            if blur > 0.0 { picture::blur_size(x1 - x0, y1 - y0)? } else { picture::whole_size(x1 - x0, y1 - y0)? };
        let at = Affine::translate((-x0, -y0));
        let mut off = RenderContext::new(cw, ch);
        self.content_v2_item(&mut off, resources, clips, e, el_look, f, at);
        off.reset_transform();
        off.flush();
        let mut pix = Pixmap::new(cw, ch);
        off.render(&mut pix, resources);
        let mut picture = Picture::new(pix);
        if blur > 0.0 {
            picture = picture::blur_picture(&picture, blur);
        }
        picture::filter_color(&mut picture, brightness, saturate);
        Some((picture, Rect::new(x0, y0, x1, y1)))
    }

    /// An element drawn flat, then seen at a tilt: the picture, and the frame's pixels it covers.
    #[allow(clippy::too_many_arguments)]
    fn tilted_item(
        &self,
        clips: &Pictures,
        e: &Element,
        el_look: &ElementLook,
        f: f64,
        h: Homography,
        with_shadows: bool,
        with_filter: bool,
    ) -> Option<(Picture, Rect)> {
        let base = match &el_look.look {
            Look::Text(t) => t.extent + e.canonical.rect().origin().to_vec2(),
            Look::DynamicText(d) => d.at(e, f).extent + e.canonical.rect().origin().to_vec2(),
            Look::Ui(ui) => ui.extent() + e.canonical.rect().origin().to_vec2(),
            _ => e.canonical.rect(),
        };
        let r = visual_extent(e, base, e.canonical.rect(), f, with_shadows, with_filter);
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| [x, y]);
        let [x0, y0, x1, y1] = h.bbox(r)?;
        let frame = Rect::new(0.0, 0.0, f64::from(self.scene.size[0]), f64::from(self.scene.size[1]));
        let at = Rect::new(x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0).expand().intersect(frame);
        if at.area() <= 0.0 {
            return None;
        }
        let far = |c: [f64; 2], by: [f64; 2]| {
            let ([x, y], [u, v]) = (h.apply(c), h.apply([c[0] + by[0], c[1] + by[1]]));
            (u - x).hypot(v - y)
        };
        let scale =
            corners.iter().flat_map(|c| [far(*c, [0.01, 0.0]), far(*c, [0.0, 0.01])]).fold(0.0, f64::max) * 100.0;
        let extent = r.width().max(r.height());
        if !extent.is_finite() || extent <= 0.0 {
            return None;
        }
        let scale = scale.min(4096.0 / extent);
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let (blur, brightness, saturate) = if with_filter { filter_at(e, f) } else { (0.0, 1.0, 1.0) };
        let back = h.inverse();
        let side = |s: f64| (s * scale).ceil() + 2.0;
        let full = (side(r.width()), side(r.height()));
        let crop = (|| -> Option<[f64; 4]> {
            let (full_w, full_h) = full;
            if !full_w.is_finite() || !full_h.is_finite() || full_w < 1.0 || full_h < 1.0 {
                return None;
            }
            let corners = [
                back.apply([at.x0, at.y0]),
                back.apply([at.x1, at.y0]),
                back.apply([at.x1, at.y1]),
                back.apply([at.x0, at.y1]),
            ];
            if corners.iter().flatten().any(|v| !v.is_finite()) {
                return None;
            }
            let xs = corners.map(|p| p[0]);
            let ys = corners.map(|p| p[1]);
            let local = Rect::new(
                xs.iter().cloned().fold(f64::INFINITY, f64::min),
                ys.iter().cloned().fold(f64::INFINITY, f64::min),
                xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
                ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
            );
            let pad = if blur > 0.0 { picture::blur_reach(blur * scale) / scale } else { 0.0 } + 2.0 / scale;
            let want = if pad.is_finite() { local.inflate(pad, pad).intersect(r) } else { r };
            if want.width() <= 0.0 || want.height() <= 0.0 {
                return None;
            }
            let to_px = |p: f64, origin: f64| (p - origin) * scale + 1.0;
            let px0 = to_px(want.x0, r.x0).floor().clamp(0.0, full_w);
            let py0 = to_px(want.y0, r.y0).floor().clamp(0.0, full_h);
            let px1 = to_px(want.x1, r.x0).ceil().clamp(0.0, full_w);
            let py1 = to_px(want.y1, r.y0).ceil().clamp(0.0, full_h);
            (px1 > px0 && py1 > py0).then_some([px0, py0, px1 - px0, py1 - py0])
        })();
        let [ox, oy, crop_w, crop_h] = crop.unwrap_or([0.0, 0.0, full.0, full.1]);
        let (w, h_) = if with_filter && blur > 0.0 {
            picture::blur_size(crop_w, crop_h)?
        } else {
            picture::whole_size(crop_w, crop_h)?
        };
        let mut ctx = RenderContext::new(w, h_);
        let mut local_res = Resources::new();
        let flat = Affine::translate((1.0 - r.x0 * scale - ox, 1.0 - r.y0 * scale - oy)) * Affine::scale(scale);
        if with_shadows {
            self.content_v2_item(&mut ctx, &mut local_res, clips, e, el_look, f, flat);
        } else {
            self.content_item(&mut ctx, &mut local_res, clips, e, el_look, f, flat, 1.0);
        }
        ctx.flush();
        let mut drawn = Pixmap::new(w, h_);
        ctx.render(&mut drawn, &mut local_res);
        let drawn_picture = {
            let mut picture = Picture::new(drawn);
            if with_filter {
                if blur > 0.0 {
                    picture = picture::blur_picture(&picture, blur * scale);
                }
                picture::filter_color(&mut picture, brightness, saturate);
            }
            picture
        };
        let drawn = drawn_picture.pixmap();

        let mut seen = Pixmap::new(at.width() as u16, at.height() as u16);
        let across = at.width() as usize;
        for (i, pixel) in seen.data_mut().iter_mut().enumerate() {
            let [x, y] = back.apply([at.x0 + (i % across) as f64 + 0.5, at.y0 + (i / across) as f64 + 0.5]);
            *pixel = picture::sample(drawn, flat * Point::new(x, y));
        }
        Some((Picture::new(seen), at))
    }
}

impl Stage {
    /// Whether nothing that reaches the frame changes over `[lo, hi]`; conservative.
    fn is_static(&self, lo: f64, mid: f64, hi: f64) -> bool {
        if !self.shots.is_empty() {
            return false;
        }
        if let Some(cam) = &self.scene.camera
            && !cam.is_static(lo, mid, hi)
        {
            return false;
        }
        let bg = &self.scene.background;
        if bg.kind == BackgroundKind::Gradient && !gradient_static(bg, lo, mid, hi) {
            return false;
        }
        for playing in &self.playing {
            match playing.layer {
                None => return false,
                Some(id) => {
                    let e = self.element_by_layer(id);
                    if (e.visible[0] as f64) <= hi && lo <= (e.visible[1] as f64) {
                        return false;
                    }
                }
            }
        }
        self.scene.elements.iter().all(|e| element_static(&self.scene, e, lo, mid, hi))
    }
}

/// Applies optional 2.5D perspective tilt to a rendered camera frame.
fn warp_camera(src: &Pixmap, view: Affine, rx_deg: f64, ry_deg: f64) -> Pixmap {
    let (w, h) = (f64::from(src.width()), f64::from(src.height()));
    let back = crate::eval::tilt_view(w, h, rx_deg, ry_deg).inverse();
    let unview = view.inverse();
    let mut out = Pixmap::new(src.width(), src.height());
    let across = usize::from(src.width());
    for (idx, px) in out.data_mut().iter_mut().enumerate() {
        let sx = (idx % across) as f64 + 0.5;
        let sy = (idx / across) as f64 + 0.5;
        let [lx, ly] = back.apply([sx, sy]);
        let pt = unview * Point::new(lx, ly);
        *px = picture::sample(src, Point::new(pt.x.clamp(0.5, w - 0.5), pt.y.clamp(0.5, h - 0.5)));
    }
    out
}

/// Whether a track's value holds still over `[lo, hi]`.
fn track_static(track: &Track, lo: f64, mid: f64, hi: f64) -> bool {
    let v = track.at(lo);
    if v != track.at(mid) || v != track.at(hi) {
        return false;
    }
    track.keys.windows(2).all(|w| {
        let (a, b) = (&w[0], &w[1]);
        a.v == b.v || !(a.t < hi && b.t > lo)
    })
}

/// Whether animated gradient keys hold still over `[lo, hi]`.
fn gradient_static(bg: &Background, lo: f64, mid: f64, hi: f64) -> bool {
    let keys: &[GradientKey] = &bg.gradient_keys;
    if keys.is_empty() {
        return true;
    }
    let (a, b, c) = (bg.gradient_at(lo), bg.gradient_at(mid), bg.gradient_at(hi));
    if a != b || a != c {
        return false;
    }
    keys.windows(2).all(|w| w[0].gradient == w[1].gradient || !(w[0].t < hi && w[1].t > lo))
}

/// Whether a UI component or one inside it changes state or animated layout/chart/code within `[lo, hi]`.
fn component_changes(c: &UiComponent, lo: f64, mid: f64, hi: f64) -> bool {
    let crosses = |frames: [i64; 2]| {
        let (start, end) = (frames[0] as f64, frames[1] as f64);
        (start > lo && start <= hi) || (end >= lo && end < hi)
    };
    if c.states.iter().any(|s| crosses(s.frames)) {
        return true;
    }
    if let Some(lay) = &c.layout
        && [&lay.gap, &lay.width, &lay.height].into_iter().flatten().any(|t| !track_static(t, lo, mid, hi))
    {
        return true;
    }
    if let Some(ch) = &c.chart
        && (ch.chart_kind == ChartKind::Equalizer
            || ch.progress.as_ref().is_some_and(|t| !track_static(t, lo, mid, hi)))
    {
        return true;
    }
    if let Some(code) = &c.code
        && [&code.reveal_chars, &code.glow_line].into_iter().flatten().any(|t| !track_static(t, lo, mid, hi))
    {
        return true;
    }
    c.children.iter().any(|child| component_changes(child, lo, mid, hi))
}

/// Whether an element's drawing and visibility hold still over `[lo, hi]`; conservative.
fn element_static(scene: &Scene, e: &Element, lo: f64, mid: f64, hi: f64) -> bool {
    let (start, end) = (e.visible[0] as f64, e.visible[1] as f64);
    let shown = start <= lo && hi <= end;
    let hidden = end < lo || start > hi;
    if !shown && !hidden {
        return false;
    }
    if hidden {
        return true;
    }
    if matches!(e.kind, Kind::Model | Kind::Shader | Kind::Particles | Kind::Adjustment | Kind::Cursor)
        || e.path_follow.is_some()
        || e.matte.is_some()
        || !e.vfx.is_empty()
        || e.canonical.kinetic.is_some()
        || e.canonical.text_mode.is_some()
    {
        return false;
    }
    if let Some(sh) = &e.shape {
        if [&sh.width, &sh.height, &sh.corner_radius].into_iter().flatten().any(|t| !track_static(t, lo, mid, hi)) {
            return false;
        }
        if let Some(beam) = &sh.border_beam {
            match &beam.progress {
                Some(t) if !track_static(t, lo, mid, hi) => return false,
                None if beam.speed != 0.0 => return false,
                _ => {}
            }
        }
    }
    if e.kind == Kind::Group
        && (e.scroll_x.as_ref().is_some_and(|t| !track_static(t, lo, mid, hi))
            || e.scroll_y.as_ref().is_some_and(|t| !track_static(t, lo, mid, hi))
            || e.children.iter().any(|c| !element_static(scene, c, lo, mid, hi)))
    {
        return false;
    }
    if e.kind == Kind::Ui {
        let root = scene.ui.iter().flat_map(|ui| &ui.components).find(|c| c.id == e.id);
        if root.is_some_and(|root| component_changes(root, lo, mid, hi)) {
            return false;
        }
    }
    if e.tracks.values().any(|t| !track_static(t, lo, mid, hi)) || !track_static(&e.z, lo, mid, hi) {
        return false;
    }
    if let Some(filter) = &e.filter {
        for track in [
            &filter.blur,
            &filter.brightness,
            &filter.saturate,
            &filter.contrast,
            &filter.grayscale,
            &filter.invert,
            &filter.hue_rotate,
        ]
        .into_iter()
        .flatten()
        {
            if !track_static(track, lo, mid, hi) {
                return false;
            }
        }
    }
    if let Some(track) = &e.canonical.tracking
        && !track_static(track, lo, mid, hi)
    {
        return false;
    }
    if let Some(rt) = &e.canonical.rich_text {
        for sp in &rt.spans {
            if [&sp.highlight_progress, &sp.inline_width].into_iter().flatten().any(|t| !track_static(t, lo, mid, hi)) {
                return false;
            }
        }
    }
    if e.canonical.text_steps.iter().any(|s| lo < s.t && s.t <= hi) {
        return false;
    }
    if e.canonical.glyphs.is_some()
        && (!e.columns(lo).is_empty() || !e.columns(mid).is_empty() || !e.columns(hi).is_empty())
    {
        return false;
    }
    if let Some(clip) = &e.clip {
        match clip {
            Clip::Circle { radius, .. } if !track_static(radius, lo, mid, hi) => return false,
            Clip::AnimInset { x, y, w, h, round }
                if [Some(x), Some(y), Some(w), Some(h), round.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|t| !track_static(t, lo, mid, hi)) =>
            {
                return false;
            }
            _ => {}
        }
    }
    if let Some(svg) = &e.svg {
        for path in &svg.paths {
            if let Some(offset) = path.dash.as_ref().and_then(|d| d.offset.as_ref())
                && !track_static(offset, lo, mid, hi)
            {
                return false;
            }
            if !path.morph_keys.is_empty() {
                let max_t = path.morph_keys.iter().map(|mk| mk.t).fold(0.0_f64, f64::max);
                if lo < max_t {
                    return false;
                }
            }
        }
    }
    true
}

/// Fraction of half-resolution-sampled pixels that differ by more than 12 levels.
fn changed(a: &Pixmap, b: &Pixmap) -> f64 {
    let (w, h) = (usize::from(a.width()), usize::from(a.height()));
    let (aw, ah) = (a.data(), b.data());
    let (mut differing, mut total) = (0u64, 0u64);
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let p = aw[y * w + x];
            let q = ah[y * w + x];
            let d = p.r.abs_diff(q.r).max(p.g.abs_diff(q.g)).max(p.b.abs_diff(q.b));
            if d > 12 {
                differing += 1;
            }
            total += 1;
        }
    }
    if total == 0 { 0.0 } else { differing as f64 / total as f64 }
}

/// Trapezoid-weighted average of the samples over their times; `fallback` when they weigh
/// nothing at all (never the black frame zero would draw).
fn blend_samples(smp: &[(f64, Pixmap)], fallback: &Pixmap, [w, h]: [u32; 2]) -> Pixmap {
    let offs: Vec<f64> = smp.iter().map(|(t, _)| *t).collect();
    let n = offs.len();
    let weights: Vec<f64> = (0..n).map(|i| (offs[(i + 1).min(n - 1)] - offs[i.saturating_sub(1)]) / 2.0).collect();
    let total: f64 = weights.iter().sum();
    if !total.is_finite() || total <= 0.0 {
        return fallback.clone();
    }
    let mut frame = Pixmap::new(w as u16, h as u16);
    for (i, pixel) in frame.data_mut().iter_mut().enumerate() {
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        for ((_, drawn), weight) in smp.iter().zip(&weights) {
            let q = drawn.data()[i];
            r += f64::from(q.r) * weight;
            g += f64::from(q.g) * weight;
            b += f64::from(q.b) * weight;
        }
        let finish = |v: f64| ((v / total + 0.5).floor()).clamp(0.0, 255.0) as u8;
        *pixel = PremulRgba8 { r: finish(r), g: finish(g), b: finish(b), a: 255 };
    }
    frame
}

/// How large a shadow offset or spread may be drawn, in pixels.
pub(crate) const SHADOW_LIMIT: f64 = 4096.0;
/// How blurry a shadow may be drawn, in pixels.
pub(crate) const SHADOW_BLUR_LIMIT: f64 = 256.0;
/// How blurry a filter or backdrop may be drawn, in pixels.
pub(crate) const FILTER_BLUR_LIMIT: f64 = 256.0;

/// Filter values at frame `f`: blur in pixels, brightness and saturate multipliers.
fn filter_at(e: &Element, f: f64) -> (f64, f64, f64) {
    let Some(filter) = &e.filter else { return (0.0, 1.0, 1.0) };
    (
        filter.blur.as_ref().map_or(0.0, |t| t.at(f)).clamp(0.0, FILTER_BLUR_LIMIT),
        filter.brightness.as_ref().map_or(1.0, |t| t.at(f)).max(0.0),
        filter.saturate.as_ref().map_or(1.0, |t| t.at(f)).max(0.0),
    )
}

/// The stage-space clip path of an element. `None` means no clip; `Some(None)` means the clip is
/// empty on this frame and nothing should be drawn.
fn clip_path(e: &Element, f: f64, size: [u32; 2]) -> Option<Option<BezPath>> {
    let clip = e.clip.as_ref()?;
    let path = match clip {
        Clip::Inset { rect: [x, y, w, h], round } => {
            if !w.is_finite() || !h.is_finite() || *w <= 0.0 || *h <= 0.0 {
                return Some(None);
            }
            let r = Rect::new(*x, *y, *x + *w, *y + *h);
            if *round > 0.0 {
                RoundedRect::from_rect(r, round.min(*w / 2.0).min(*h / 2.0)).to_path(0.1)
            } else {
                r.to_path(0.1)
            }
        }
        Clip::AnimInset { x, y, w, h, round } => {
            let (xv, yv, wv, hv) = (x.at(f), y.at(f), w.at(f), h.at(f));
            if !wv.is_finite() || !hv.is_finite() || wv <= 0.0 || hv <= 0.0 {
                return Some(None);
            }
            let r = Rect::new(xv, yv, xv + wv, yv + hv);
            let rv = round.as_ref().map_or(0.0, |t| t.at(f)).max(0.0);
            if rv > 0.0 {
                RoundedRect::from_rect(r, rv.min(wv / 2.0).min(hv / 2.0)).to_path(0.1)
            } else {
                r.to_path(0.1)
            }
        }
        Clip::Circle { cx, cy, radius } => {
            let r = radius.at(f);
            if !r.is_finite() || r <= 0.0 {
                return Some(None);
            }
            Circle::new((*cx, *cy), r).to_path(0.1)
        }
        Clip::Path { d, view_box, .. } => {
            let vb = view_box.unwrap_or([0.0, 0.0, f64::from(size[0]), f64::from(size[1])]);
            let Ok((mut p, _)) = load_path(d, vb) else { return Some(None) };
            if let Some([vx, vy, vw, vh]) = view_box {
                p.apply_affine(
                    Affine::scale_non_uniform(f64::from(size[0]) / vw.max(1e-4), f64::from(size[1]) / vh.max(1e-4))
                        * Affine::translate((-*vx, -*vy)),
                );
            }
            p
        }
        Clip::Gradient { .. } => return None,
    };
    Some(Some(path))
}

fn affine_bbox(at: &Affine, r: Rect) -> [f64; 4] {
    let pts =
        [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].map(|p| {
            let q = *at * p;
            [q.x, q.y]
        });
    let xs = pts.map(|p| p[0]);
    let ys = pts.map(|p| p[1]);
    [
        xs.iter().cloned().fold(f64::INFINITY, f64::min),
        ys.iter().cloned().fold(f64::INFINITY, f64::min),
        xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    ]
}

fn place_bbox(place: &Place, r: Rect) -> Option<[f64; 4]> {
    match place {
        Place::Flat(at) => Some(affine_bbox(at, r)),
        Place::Tilted(h) => h.bbox(r),
    }
}

/// The stage frame's box in an element's local coordinates, or `None` for a degenerate affine.
fn local_frame(at: Affine, size: [u32; 2]) -> Option<Rect> {
    let det = at.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let frame = Rect::new(0.0, 0.0, f64::from(size[0]), f64::from(size[1]));
    let [x0, y0, x1, y1] = affine_bbox(&at.inverse(), frame);
    [x0, y0, x1, y1].iter().all(|v| v.is_finite()).then(|| Rect::new(x0, y0, x1, y1))
}

/// A blurred backdrop snapshot clipped to the element's placed (optionally rounded) box, painted
/// inside the element's layer so its opacity and blend mode apply to it too.
fn paint_backdrop(ctx: &mut RenderContext, backdrop: &(Picture, Rect), place: &Place, r: Rect, round: f64) {
    let box_path = placed_box_path(r, place, round);
    ctx.set_transform(Affine::IDENTITY);
    ctx.push_layer(Some(&box_path), None, None, None, None);
    show(ctx, &backdrop.0, backdrop.1);
    ctx.set_transform(Affine::IDENTITY);
    ctx.pop_layer();
}

/// The element's canonical box (with optional corner rounding) after its place, as a stage-space
/// path (used to clip backdrop blur and regional adjustments).
fn placed_box_path(r: Rect, place: &Place, round: f64) -> BezPath {
    let radius = round.clamp(0.0, r.width().min(r.height()) / 2.0);
    match place {
        Place::Flat(at) => {
            let mut path = box_shape(r, radius);
            path.apply_affine(*at);
            path
        }
        Place::Tilted(h) => {
            if radius > 0.0 {
                let rr = RoundedRect::from_rect(r, radius).to_path(0.5);
                let mut out = BezPath::new();
                for seg in rr.segments() {
                    let steps = match seg {
                        PathSeg::Line(_) => 1,
                        _ => 8,
                    };
                    for i in 0..=steps {
                        let pt = seg.eval(i as f64 / steps as f64);
                        let [x, y] = h.apply([pt.x, pt.y]);
                        if out.elements().is_empty() {
                            out.move_to((x, y));
                        } else if i > 0 {
                            out.line_to((x, y));
                        }
                    }
                }
                out.close_path();
                out
            } else {
                polygon([r.origin(), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].map(|p| {
                    let [x, y] = h.apply([p.x, p.y]);
                    [x, y]
                }))
            }
        }
    }
}

fn polygon(points: [[f64; 2]; 4]) -> BezPath {
    let mut path = BezPath::new();
    for (i, [x, y]) in points.into_iter().enumerate() {
        if i == 0 {
            path.move_to((x, y));
        } else {
            path.line_to((x, y));
        }
    }
    path.close_path();
    path
}

/// A rectangle path; `clockwise` and its opposite wind around each other to make a hole under the
/// nonzero fill rule.
fn rect_path(r: Rect, clockwise: bool) -> BezPath {
    let points = if clockwise {
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)]
    } else {
        [(r.x0, r.y0), (r.x0, r.y1), (r.x1, r.y1), (r.x1, r.y0)]
    };
    let mut path = BezPath::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 {
            path.move_to((x, y));
        } else {
            path.line_to((x, y));
        }
    }
    path.close_path();
    path
}

fn box_shape(rect: Rect, round: f64) -> BezPath {
    let r = round.clamp(0.0, rect.width().min(rect.height()) / 2.0);
    if r > 0.0 { RoundedRect::from_rect(rect, r).to_path(0.1) } else { rect.to_path(0.1) }
}

/// The corner radius shadows, backdrop blur and adjustments respect: `corner_radius` or an inset
/// clip's `round`, whichever is larger.
fn corner_round(e: &Element) -> f64 {
    let inset = match &e.clip {
        Some(Clip::Inset { round, .. }) if *round > 0.0 => *round,
        _ => 0.0,
    };
    e.corner_radius.max(inset)
}

pub(crate) fn shadow_color(s: &Shadow) -> Option<AlphaColor<Srgb>> {
    let [r, g, b, a] = rgba(&s.color)?;
    let alpha = (f64::from(a) * s.opacity.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    (alpha > 0).then(|| color([r, g, b, alpha]))
}

/// Outer box shadows, painted behind the element in its own box coordinates.
fn box_outer_shadows(ctx: &mut RenderContext, e: &Element, r: Rect) {
    let round = corner_round(e);
    for s in e.shadow.iter().filter(|s| !s.inset) {
        let Some(c) = shadow_color(s) else { continue };
        let dx = s.dx.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let dy = s.dy.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let blur = s.blur.clamp(0.0, SHADOW_BLUR_LIMIT);
        let spread = s.spread.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let boxed = r.inflate(spread, spread) + Vec2::new(dx, dy);
        if boxed.width() <= 0.0
            || boxed.height() <= 0.0
            || ![boxed.x0, boxed.y0, boxed.x1, boxed.y1].iter().all(|v| v.is_finite())
        {
            continue;
        }
        let shape = box_shape(boxed, round);
        let Some((picture, at)) = picture::blurred(&shape, boxed, c, blur / 2.0) else { continue };
        show(ctx, &picture, at);
    }
}

/// Inset shadows, painted behind the content and clipped inside the element's box.
fn inset_shadows(ctx: &mut RenderContext, e: &Element, r: Rect) {
    for s in e.shadow.iter().filter(|s| s.inset) {
        let Some(c) = shadow_color(s) else { continue };
        let dx = s.dx.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let dy = s.dy.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let blur = s.blur.clamp(0.0, SHADOW_BLUR_LIMIT);
        let spread = s.spread.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
        let inner = Rect::new(r.x0 + spread, r.y0 + spread, r.x1 - spread, r.y1 - spread) + Vec2::new(dx, dy);
        let hole = inner.width() > 0.0 && inner.height() > 0.0;
        let reach = picture::blur_reach(blur / 2.0).max(1.0) + 2.0;
        let cover = if hole { r.union(inner) } else { r };
        let outer = cover.inflate(reach, reach);
        let mut shape = rect_path(outer, true);
        if hole {
            shape.extend(rect_path(inner, false));
        }
        let Some((picture, at)) = picture::blurred(&shape, r, c, blur / 2.0) else { continue };
        let clip = box_shape(r, corner_round(e));
        ctx.push_layer(Some(&clip), None, None, None, None);
        show(ctx, &picture, at);
        ctx.pop_layer();
    }
}

/// The local box whose content an element's shadows and filter can touch.
fn visual_extent(e: &Element, base: Rect, r: Rect, f: f64, with_shadows: bool, with_filter: bool) -> Rect {
    if !with_shadows && !with_filter {
        return base;
    }
    let mut out = base.union(r);
    if with_shadows {
        for s in e.shadow.iter().filter(|s| !s.inset) {
            let dx = s.dx.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let dy = s.dy.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let blur = s.blur.clamp(0.0, SHADOW_BLUR_LIMIT);
            let spread = s.spread.clamp(-SHADOW_LIMIT, SHADOW_LIMIT);
            let boxed = r.inflate(spread, spread) + Vec2::new(dx, dy);
            if boxed.width() <= 0.0
                || boxed.height() <= 0.0
                || ![boxed.x0, boxed.y0, boxed.x1, boxed.y1].iter().all(|v| v.is_finite())
            {
                continue;
            }
            let reach = picture::blur_reach(blur / 2.0) + 2.0;
            out = out.union(boxed.inflate(reach, reach));
        }
    }
    if with_filter {
        let (blur, _, _) = filter_at(e, f);
        if blur > 0.0 {
            let pad = picture::blur_reach(blur);
            out = out.inflate(pad, pad);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fonts, FrameStats, Pen, Reel, Scene, Stage};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let path = std::env::temp_dir().join(format!("aes-comp-v2-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("assets")).unwrap();
            Temp(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn solid(&self, name: &str, rgba: [u8; 4]) -> String {
            let path = self.0.join("assets").join(name);
            image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba)).save(&path).unwrap();
            format!("assets/{name}")
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn merge(e: &mut Value, extra: Value) {
        if let (Some(to), Some(from)) = (e.as_object_mut(), extra.as_object()) {
            for (k, v) in from {
                if let (Some(Value::Object(a)), Value::Object(b)) = (to.get_mut(k), v) {
                    for (k2, v2) in b {
                        a.insert(k2.clone(), v2.clone());
                    }
                } else {
                    to.insert(k.clone(), v.clone());
                }
            }
        }
    }

    fn sprite(id: &str, x: f64, y: f64, w: f64, h: f64, texture: &str, extra: Value) -> Value {
        let mut e = json!({
            "id": id, "kind": "sprite", "visible": [0, 29],
            "canonical": {"width": w, "height": h, "anchor": [0.0, 0.0], "texture": texture},
            "tracks": {"x": {"keys": [{"t": 0, "v": x}]}, "y": {"keys": [{"t": 0, "v": y}]}},
            "z": {"keys": [{"t": 0, "v": 1}]},
        });
        merge(&mut e, extra);
        e
    }

    fn text_element(id: &str, x: f64, y: f64, text: &str, color: &str, extra: Value) -> Value {
        let mut e = json!({
            "id": id, "kind": "text", "visible": [0, 29],
            "canonical": {"width": 96.0, "height": 40.0, "anchor": [0.0, 0.0], "text": text,
                "color": color,
                "font": {"family_guess": "Josefin Slab", "weight": 700, "size_px": 28.0}},
            "tracks": {"x": {"keys": [{"t": 0, "v": x}]}, "y": {"keys": [{"t": 0, "v": y}]}},
            "z": {"keys": [{"t": 0, "v": 1}]},
        });
        merge(&mut e, extra);
        e
    }

    fn svg_element(id: &str, x: f64, y: f64, w: f64, h: f64, svg: Value, extra: Value) -> Value {
        let mut e = json!({
            "id": id, "kind": "svg", "visible": [0, 29],
            "canonical": {"width": w, "height": h, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": x}]}, "y": {"keys": [{"t": 0, "v": y}]}},
            "z": {"keys": [{"t": 0, "v": 1}]},
            "svg": svg,
        });
        merge(&mut e, extra);
        e
    }

    fn scene_file(size: [u32; 2], bg: &str, elements: Vec<Value>) -> Value {
        json!({
            "schema": "keepframe.scene/2", "id": "t", "size": size, "fps": 30, "frames": 30,
            "background": {"kind": "color", "value": bg},
            "elements": elements,
        })
    }

    fn build_stage(dir: &Path, file: Value, fonts: Fonts) -> Stage {
        let scene = Scene::from_value(file).unwrap();
        let mut found = vec![];
        Stage::open(scene, dir, fonts, &mut found).unwrap_or_else(|| panic!("{found:?}"))
    }

    fn stage(dir: &Path, size: [u32; 2], bg: &str, elements: Vec<Value>) -> Stage {
        build_stage(dir, scene_file(size, bg, elements), Fonts::open(&[]).unwrap())
    }

    fn text_stage(dir: &Path, size: [u32; 2], bg: &str, elements: Vec<Value>) -> Stage {
        let fonts =
            Fonts::open(&[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp/fonts"))]).unwrap();
        build_stage(dir, scene_file(size, bg, elements), fonts)
    }

    fn draw_at(stage: &Stage, f: f64) -> Pixmap {
        stage.draw(&mut Pen::new(stage), &Reel::new(stage).at(f).unwrap(), f)
    }

    fn pixel(p: &Pixmap, x: u16, y: u16) -> [u8; 4] {
        let q = p.sample(x, y);
        [q.r, q.g, q.b, q.a]
    }

    fn rightmost_ink(p: &Pixmap, bg: [u8; 3]) -> Option<usize> {
        let across = p.width() as usize;
        p.data().iter().enumerate().filter(|(_, q)| [q.r, q.g, q.b] != bg).map(|(i, _)| i % across).max()
    }

    #[test]
    fn a_stage_clip_inset_cuts_a_moving_element() {
        let tmp = Temp::new("clip_inset");
        let tex = tmp.solid("w.png", [255, 255, 255, 255]);
        let elements = vec![sprite(
            "s",
            0.0,
            0.0,
            10.0,
            10.0,
            &tex,
            json!({
                "clip": {"kind": "inset", "rect": [20.0, 10.0, 15.0, 16.0]},
                "tracks": {
                    "x": {"keys": [{"t": 0, "v": 30.0}]},
                    "y": {"keys": [{"t": 0, "v": 10.0}, {"t": 10, "v": 28.0}]},
                },
            }),
        )];
        let st = stage(tmp.path(), [64, 36], "#000000", elements);
        let p0 = draw_at(&st, 0.0);
        // Inside the element and the fixed stage clip.
        assert_eq!(pixel(&p0, 32, 15), [255, 255, 255, 255]);
        // Right of the fixed clip box (the element reaches x = 40, the clip ends at x = 35).
        assert_eq!(pixel(&p0, 37, 15)[0], 0);
        // Left of the element.
        assert_eq!(pixel(&p0, 25, 15)[0], 0);
        // The element moved below the clip box: clipped away everywhere.
        let p10 = draw_at(&st, 10.0);
        assert_eq!(pixel(&p10, 32, 15)[0], 0);
        assert_eq!(pixel(&p10, 32, 32)[0], 0);
    }

    #[test]
    fn a_circle_clip_hides_at_zero_radius_and_reveals_later() {
        let tmp = Temp::new("clip_circle");
        let tex = tmp.solid("w.png", [255, 255, 255, 255]);
        let elements = vec![sprite(
            "s",
            0.0,
            0.0,
            64.0,
            36.0,
            &tex,
            json!({
                "clip": {"kind": "circle", "cx": 32.0, "cy": 18.0,
                         "radius": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 10.0}]}},
            }),
        )];
        let st = stage(tmp.path(), [64, 36], "#000000", elements);
        let p0 = draw_at(&st, 0.0);
        assert!(p0.data().iter().all(|q| q.r == 0 && q.g == 0 && q.b == 0), "radius 0 hides the element");
        let p10 = draw_at(&st, 10.0);
        assert_eq!(pixel(&p10, 32, 18)[0], 255);
        assert_eq!(pixel(&p10, 2, 2)[0], 0);
        assert_eq!(pixel(&p10, 44, 18)[0], 0);
    }

    #[test]
    fn shadows_draw_behind_and_inside_the_box() {
        let tmp = Temp::new("shadow");
        let tex = tmp.solid("g.png", [128, 128, 128, 255]);
        let base = stage(tmp.path(), [64, 48], "#ffffff", vec![sprite("s", 22.0, 14.0, 20.0, 20.0, &tex, json!({}))]);
        let outer = stage(
            tmp.path(),
            [64, 48],
            "#ffffff",
            vec![sprite(
                "s",
                22.0,
                14.0,
                20.0,
                20.0,
                &tex,
                json!({"shadow": [{"dx": 0.0, "dy": 4.0, "blur": 6.0, "spread": 0.0,
                    "color": "#000000ff", "inset": false, "opacity": 0.8}]}),
            )],
        );
        let a = draw_at(&base, 0.0);
        let b = draw_at(&outer, 0.0);
        assert_eq!(pixel(&a, 32, 36), [255, 255, 255, 255]);
        let below = pixel(&b, 32, 36);
        assert!(below[0] < 240, "outer shadow darkens below the box: {below:?}");
        assert_eq!(pixel(&b, 32, 20), [128, 128, 128, 255]);

        let inset = stage(
            tmp.path(),
            [64, 48],
            "#ffffff",
            vec![sprite(
                "s",
                22.0,
                14.0,
                20.0,
                20.0,
                &tex,
                json!({"shadow": [{"dx": 0.0, "dy": 0.0, "blur": 4.0, "spread": 0.0,
                    "color": "#000000ff", "inset": true, "opacity": 0.8}]}),
            )],
        );
        let c = draw_at(&inset, 0.0);
        assert_eq!(pixel(&c, 23, 15), pixel(&a, 23, 15), "inset shadow sits behind opaque content");
        assert_eq!(pixel(&c, 32, 24)[0], 128);
        assert_eq!(pixel(&c, 10, 24), pixel(&a, 10, 24));

        // Where nothing opaque fills the box, the inset shadow shows inside its edge.
        let unfilled = |shadow: bool| {
            let mut e = json!({
                "id": "s", "kind": "sprite", "visible": [0, 29],
                "canonical": {"width": 20.0, "height": 20.0, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 22.0}]}, "y": {"keys": [{"t": 0, "v": 14.0}]}},
                "z": {"keys": [{"t": 0, "v": 1}]},
            });
            if shadow {
                e["shadow"] = json!([{"dx": 0.0, "dy": 0.0, "blur": 4.0, "spread": 0.0,
                    "color": "#000000ff", "inset": true, "opacity": 0.8}]);
            }
            stage(tmp.path(), [64, 48], "#ffffff", vec![e])
        };
        let clear = draw_at(&unfilled(false), 0.0);
        let shadowed = draw_at(&unfilled(true), 0.0);
        assert_eq!(pixel(&clear, 23, 15), [255, 255, 255, 255]);
        let edge = pixel(&shadowed, 23, 15);
        assert!(edge[0] < 240, "inset shadow shows where the box is transparent: {edge:?}");
        assert_eq!(pixel(&shadowed, 32, 24), pixel(&clear, 32, 24));
        assert_eq!(pixel(&shadowed, 10, 24), pixel(&clear, 10, 24));
    }

    #[test]
    fn wild_backdrop_blur_does_not_panic() {
        let tmp = Temp::new("wild_backdrop");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let glass = json!({
            "id": "glass", "kind": "sprite", "visible": [0, 29],
            "canonical": {"width": 16.0, "height": 16.0, "anchor": [0.0, 0.0], "texture": white},
            "tracks": {"x": {"keys": [{"t": 0, "v": 8.0}]}, "y": {"keys": [{"t": 0, "v": 8.0}]}},
            "z": {"keys": [{"t": 0, "v": 1}]},
            "backdrop_blur": 1e30,
        });
        let st = stage(tmp.path(), [32, 32], "#000000", vec![glass]);
        let p = draw_at(&st, 0.0);
        assert_eq!(pixel(&p, 16, 16), [255, 255, 255, 255]);
    }

    #[test]
    fn negative_shadow_spread_does_not_panic() {
        let tmp = Temp::new("negative_spread");
        let tex = tmp.solid("g.png", [128, 128, 128, 255]);
        let base = stage(tmp.path(), [64, 48], "#ffffff", vec![sprite("s", 22.0, 14.0, 20.0, 20.0, &tex, json!({}))]);
        let inverted = stage(
            tmp.path(),
            [64, 48],
            "#ffffff",
            vec![sprite(
                "s",
                22.0,
                14.0,
                20.0,
                20.0,
                &tex,
                json!({"shadow": [{"dx": 0.0, "dy": 0.0, "blur": 0.0, "spread": -100.0,
                    "color": "#000000", "inset": false, "opacity": 1.0}]}),
            )],
        );
        let a = draw_at(&base, 0.0);
        let b = draw_at(&inverted, 0.0);
        assert!(a.data_as_u8_slice() == b.data_as_u8_slice(), "an inverted shadow draws nothing");
    }

    #[test]
    fn blend_modes_change_the_composite() {
        let tmp = Temp::new("blend");
        let tex = tmp.solid("c.png", [51, 51, 51, 255]);
        let with = |blend: Option<&str>| {
            let mut extra = json!({});
            if let Some(b) = blend {
                extra["blend"] = json!(b);
            }
            stage(tmp.path(), [16, 16], "#999999", vec![sprite("s", 0.0, 0.0, 16.0, 16.0, &tex, extra)])
        };
        let normal = pixel(&draw_at(&with(None), 0.0), 8, 8);
        let screen = pixel(&draw_at(&with(Some("screen")), 0.0), 8, 8);
        let multiply = pixel(&draw_at(&with(Some("multiply")), 0.0), 8, 8);
        let overlay = pixel(&draw_at(&with(Some("overlay")), 0.0), 8, 8);
        assert_eq!((normal[0], normal[1], normal[2], normal[3]), (51, 51, 51, 255));
        assert!(screen[0] > normal[0] + 40, "screen lightens: {screen:?} vs {normal:?}");
        assert!(multiply[0] < normal[0].saturating_sub(10), "multiply darkens: {multiply:?} vs {normal:?}");
        assert_ne!(overlay, normal, "overlay differs from normal: {overlay:?}");
    }

    #[test]
    fn filters_transform_pixels_and_play_in_parallel() {
        let tmp = Temp::new("filter");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let red = tmp.solid("r.png", [255, 0, 0, 255]);
        let elements = vec![
            sprite(
                "bright",
                2.0,
                2.0,
                8.0,
                8.0,
                &white,
                json!({"filter": {"brightness": {"keys": [{"t": 0, "v": 1.0}, {"t": 10, "v": 0.5}]}}}),
            ),
            sprite("gray", 12.0, 2.0, 8.0, 8.0, &red, json!({"filter": {"saturate": {"keys": [{"t": 0, "v": 0.0}]}}})),
            sprite("soft", 24.0, 2.0, 4.0, 4.0, &white, json!({"filter": {"blur": {"keys": [{"t": 0, "v": 4.0}]}}})),
        ];
        let st = stage(tmp.path(), [40, 16], "#000000", elements);
        let p0 = draw_at(&st, 0.0);
        let p10 = draw_at(&st, 10.0);
        assert_eq!(pixel(&p0, 5, 5)[0], 255);
        let dim = pixel(&p10, 5, 5);
        assert!(dim[0] > 100 && dim[0] < 160, "brightness 0.5: {dim:?}");
        let gray = pixel(&p0, 15, 5);
        // The soft box's corrected sigma (8, not 4) bleeds 0..2 levels of white onto it.
        assert!(
            (54..=56).contains(&gray[0]) && gray[0] == gray[1] && gray[1] == gray[2] && gray[3] == 255,
            "saturate removes color: {gray:?}"
        );
        let soft_center = pixel(&p0, 26, 4);
        let soft_bleed = pixel(&p0, 23, 4);
        assert!(soft_center[0] < 255 && soft_center[0] > 0, "blur softens the box: {soft_center:?}");
        assert!(soft_bleed[0] > 0, "blur bleeds past the box: {soft_bleed:?}");

        // Parallel drawing (with its own RenderContext per thread) agrees with sequential.
        let frames: Vec<f64> = (0..10).map(f64::from).collect();
        let mut played = vec![];
        st.play(&frames, |f, picture| {
            played.push((f, picture));
            std::io::Result::Ok(())
        })
        .unwrap();
        let (mut pen, mut reel) = (Pen::new(&st), Reel::new(&st));
        for (f, picture) in played {
            let alone = st.draw(&mut pen, &reel.at(f).unwrap(), f);
            assert!(alone.data_as_u8_slice() == picture.data_as_u8_slice(), "frame {f}");
        }
    }

    #[test]
    fn backdrop_blur_softens_what_lies_behind() {
        let tmp = Temp::new("backdrop");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let elements = vec![
            sprite("left", 0.0, 0.0, 32.0, 32.0, &white, json!({"z": {"keys": [{"t": 0, "v": 1}]}})),
            json!({
                "id": "glass", "kind": "sprite", "visible": [0, 29],
                "canonical": {"width": 16.0, "height": 16.0, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 24.0}]}, "y": {"keys": [{"t": 0, "v": 8.0}]}},
                "z": {"keys": [{"t": 0, "v": 2}]},
                "backdrop_blur": 8.0,
            }),
        ];
        let st = stage(tmp.path(), [64, 32], "#000000", elements);
        let p = draw_at(&st, 0.0);
        let mid = pixel(&p, 32, 16);
        assert!(mid[0] > 30 && mid[0] < 225, "the boundary blurs to gray: {mid:?}");
        let sharp = pixel(&p, 32, 2);
        assert_eq!(sharp[0], 0, "outside the backdrop box stays sharp: {sharp:?}");

        let frames: Vec<f64> = (0..8).map(f64::from).collect();
        let mut played = vec![];
        st.play(&frames, |f, picture| {
            played.push((f, picture));
            std::io::Result::Ok(())
        })
        .unwrap();
        let (mut pen, mut reel) = (Pen::new(&st), Reel::new(&st));
        for (f, picture) in played {
            let alone = st.draw(&mut pen, &reel.at(f).unwrap(), f);
            assert!(alone.data_as_u8_slice() == picture.data_as_u8_slice(), "frame {f}");
        }
    }

    #[test]
    fn filter_blur_sigma_is_the_pixel_radius_and_bleed_is_unclipped() {
        let tmp = Temp::new("filter_sigma");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let scene = |blur: bool| {
            let mut extra = json!({});
            if blur {
                extra["filter"] = json!({"blur": {"keys": [{"t": 0, "v": 8.0}]}});
            }
            stage(tmp.path(), [64, 32], "#000000", vec![sprite("s", 16.0, 12.0, 32.0, 8.0, &white, extra)])
        };
        let sharp = draw_at(&scene(false), 0.0);
        let expected = picture::blur_picture(&Picture::new(sharp), 8.0);
        let expected = expected.pixmap();
        let got = draw_at(&scene(true), 0.0);
        let mut worst = 0i32;
        for y in 0..32u16 {
            for x in 0..64u16 {
                let q = expected.sample(x, y);
                let want = [q.r, q.g, q.b];
                let have = pixel(&got, x, y);
                for c in 0..3 {
                    worst = worst.max((i32::from(have[c]) - i32::from(want[c])).abs());
                }
            }
        }
        assert!(worst <= 2, "filter blur sigma 8 matches a direct blur: worst {worst}");
        let bleed = pixel(&got, 1, 16);
        assert!(bleed[0] > 0, "filter blur bleeds to the frame edge: {bleed:?}");
    }

    #[test]
    fn backdrop_blur_sigma_is_the_pixel_radius_and_bleed_is_unclipped() {
        let tmp = Temp::new("backdrop_sigma");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let backdrop =
            stage(tmp.path(), [320, 192], "#000000", vec![sprite("left", 0.0, 0.0, 80.0, 192.0, &white, json!({}))]);
        let glass = json!({
            "id": "glass", "kind": "sprite", "visible": [0, 29],
            "canonical": {"width": 80.0, "height": 72.0, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 120.0}]}, "y": {"keys": [{"t": 0, "v": 60.0}]}},
            "z": {"keys": [{"t": 0, "v": 1}]},
            "backdrop_blur": 20.0,
        });
        let with_glass = stage(
            tmp.path(),
            [320, 192],
            "#000000",
            vec![sprite("left", 0.0, 0.0, 80.0, 192.0, &white, json!({})), glass],
        );
        let base = draw_at(&backdrop, 0.0);
        let expected = picture::blur_picture(&Picture::new(base), 20.0);
        let expected = expected.pixmap();
        let got = draw_at(&with_glass, 0.0);
        let mut worst = 0i32;
        for y in 60..132u16 {
            for x in 120..200u16 {
                let q = expected.sample(x, y);
                let want = [q.r, q.g, q.b];
                let have = pixel(&got, x, y);
                for c in 0..3 {
                    worst = worst.max((i32::from(have[c]) - i32::from(want[c])).abs());
                }
            }
        }
        assert!(worst <= 1, "backdrop blur sigma 20 matches a direct blur: worst {worst}");
        // A feature 40 px left of the glass reaches inside it; the old 31 px padding clipped it.
        let bleed = pixel(&got, 120, 96);
        assert!(bleed[0] > 0, "backdrop blur bleeds past the old padding: {bleed:?}");
        assert_eq!(pixel(&got, 60, 96)[0], 255, "outside the glass stays sharp");
    }

    #[test]
    fn backdrop_blur_is_modulated_by_opacity_and_blend() {
        let tmp = Temp::new("backdrop_opacity");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let glass = |opacity: f64, blend: Option<&str>| {
            let mut e = json!({
                "id": "glass", "kind": "sprite", "visible": [0, 29],
                "canonical": {"width": 16.0, "height": 16.0, "anchor": [0.0, 0.0]},
                "tracks": {
                    "x": {"keys": [{"t": 0, "v": 24.0}]},
                    "y": {"keys": [{"t": 0, "v": 8.0}]},
                    "opacity": {"keys": [{"t": 0, "v": opacity}]},
                },
                "z": {"keys": [{"t": 0, "v": 2}]},
                "backdrop_blur": 10.0,
            });
            if let Some(b) = blend {
                e["blend"] = json!(b);
            }
            stage(tmp.path(), [64, 32], "#000000", vec![sprite("left", 0.0, 0.0, 32.0, 32.0, &white, json!({})), e])
        };
        let clear = draw_at(
            &stage(tmp.path(), [64, 32], "#000000", vec![sprite("left", 0.0, 0.0, 32.0, 32.0, &white, json!({}))]),
            0.0,
        );
        let invisible = draw_at(&glass(0.0, None), 0.0);
        assert!(clear.data_as_u8_slice() == invisible.data_as_u8_slice(), "opacity 0 leaves the backdrop alone");
        let full = pixel(&draw_at(&glass(1.0, None), 0.0), 32, 16);
        let half = pixel(&draw_at(&glass(0.5, None), 0.0), 32, 16);
        assert_eq!(pixel(&clear, 32, 16)[0], 0);
        assert!(full[0] > 60, "full opacity shows the blurred backdrop: {full:?}");
        assert!(half[0] > full[0] / 4, "half opacity blends the backdrop: {half:?}");
        assert!(half[0] < full[0] - 20, "half opacity is not full strength: {half:?} vs {full:?}");

        let uniform = |blend: Option<&str>| {
            let mut e = json!({
                "id": "glass", "kind": "sprite", "visible": [0, 29],
                "canonical": {"width": 16.0, "height": 16.0, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 24.0}]}, "y": {"keys": [{"t": 0, "v": 8.0}]}},
                "z": {"keys": [{"t": 0, "v": 1}]},
                "backdrop_blur": 10.0,
            });
            if let Some(b) = blend {
                e["blend"] = json!(b);
            }
            stage(tmp.path(), [64, 32], "#808080", vec![e])
        };
        let normal = pixel(&draw_at(&uniform(None), 0.0), 32, 16);
        let multiply = pixel(&draw_at(&uniform(Some("multiply")), 0.0), 32, 16);
        assert!(normal[0] > 120 && normal[0] < 136, "uniform backdrop stays gray: {normal:?}");
        assert!(multiply[0] < normal[0] - 30, "multiply darkens the backdrop: {multiply:?}");
    }

    #[test]
    fn translucent_text_color_keeps_its_alpha() {
        let tmp = Temp::new("text_alpha");
        let opaque =
            text_stage(tmp.path(), [96, 40], "#ffffff", vec![text_element("t", 0.0, 0.0, "A", "#ff0000", json!({}))]);
        let clear =
            text_stage(tmp.path(), [96, 40], "#ffffff", vec![text_element("t", 0.0, 0.0, "A", "#ff000080", json!({}))]);
        let a = draw_at(&opaque, 0.0);
        let b = draw_at(&clear, 0.0);
        let mut hit = 0;
        let mut sample = None;
        for (i, p) in a.data().iter().enumerate() {
            if p.r > 200 && p.g < 30 {
                hit += 1;
                sample = sample.or(Some(i));
            }
        }
        assert!(hit > 20, "the glyph has red ink: {hit}");
        let (pa, pb) = (a.data()[sample.unwrap()], b.data()[sample.unwrap()]);
        assert_eq!((pa.r, pa.g, pa.b, pa.a), (255, 0, 0, 255));
        assert!(pb.r > 200 && pb.g > 40 && pb.b > 40, "alpha blends with the white background: {pb:?}");
    }

    #[test]
    fn text_steps_change_the_drawn_letters() {
        let tmp = Temp::new("text_steps");
        let element = text_element(
            "t",
            0.0,
            0.0,
            "AB",
            "#000000",
            json!({"canonical": {"text_steps": [
                {"t": 0, "text": ""}, {"t": 5, "text": "A"}, {"t": 10, "text": "AB"}]}}),
        );
        let st = text_stage(tmp.path(), [96, 40], "#ffffff", vec![element]);
        let ink = |p: &Pixmap| p.data().iter().filter(|q| (q.r, q.g, q.b) != (255, 255, 255)).count();
        assert_eq!(ink(&draw_at(&st, 0.0)), 0);
        let one = ink(&draw_at(&st, 5.0));
        let two = ink(&draw_at(&st, 10.0));
        assert!(one > 0 && two > one, "{one} then {two}");
    }

    #[test]
    fn tracking_broadens_the_drawn_text() {
        let tmp = Temp::new("tracking");
        for (name, extra) in [
            ("element", json!({"tracks": {"tracking": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 0.5}]}}})),
            ("canonical", json!({"canonical": {"tracking": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 0.5}]}}})),
        ] {
            let element = text_element("t", 0.0, 0.0, "AB", "#000000", extra);
            let st = text_stage(tmp.path(), [96, 40], "#ffffff", vec![element]);
            let a = rightmost_ink(&draw_at(&st, 0.0), [255, 255, 255]).unwrap();
            let b = rightmost_ink(&draw_at(&st, 10.0), [255, 255, 255]).unwrap();
            assert!(b > a + 3, "{name}: {a} -> {b}");
        }
    }

    #[test]
    fn text_steps_contribute_to_font_checks() {
        let tmp = Temp::new("text_union");
        let element = text_element(
            "t",
            0.0,
            0.0,
            "A",
            "#000000",
            json!({"canonical": {"text_steps": [{"t": 0, "text": "A"}, {"t": 5, "text": "A\u{ac00}"}]}}),
        );
        let scene = Scene::from_value(scene_file([96, 40], "#ffffff", vec![element])).unwrap();
        let fonts =
            Fonts::open(&[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp/fonts"))]).unwrap();
        let mut found = vec![];
        let st = Stage::open(scene, tmp.path(), fonts, &mut found).unwrap();
        assert!(found.iter().any(|d| d.code == crate::NO_GLYPH.id), "{found:?}");
        let _ = draw_at(&st, 5.0);
    }

    const ICONS: [(&str, &str); 9] = [
        ("bolt", "M13 2L4 14h7l-1 8 9-12h-7z"),
        ("chart", "M4 20V10m6 10V4m6 16v-7m4 7H2"),
        ("lock", "M6 10V7a6 6 0 0112 0v3M5 10h14v11H5z"),
        ("spark", "M12 2l2.4 7.6L22 12l-7.6 2.4L12 22l-2.4-7.6L2 12l7.6-2.4z"),
        ("users", "M9 11a4 4 0 100-8 4 4 0 000 8zm-7 10a7 7 0 0114 0m1-10a3 3 0 100-6m2 16a6 6 0 00-3-5"),
        ("clock", "M12 22a10 10 0 100-20 10 10 0 000 20zm0-15v5l3 3"),
        ("link", "M10 14a5 5 0 007 0l3-3a5 5 0 00-7-7l-1 1m-1 9a5 5 0 01-7 0 5 5 0 010-7l3-3a5 5 0 017 0"),
        ("check", "M4 12l5 5L20 6"),
        ("globe", "M12 22a10 10 0 100-20 10 10 0 000 20zM2 12h20M12 2a15 15 0 010 20 15 15 0 010-20"),
    ];
    const CURSOR: &str = "M4 2l15 9.5-6.6 1.4 4 7.6-3 1.5-4-7.7L4 19z";

    #[test]
    fn svg_icons_and_cursor_draw_at_one_and_two_times() {
        let tmp = Temp::new("svg_icons");
        let ink = |p: &Pixmap| p.data().iter().filter(|q| (q.r, q.g, q.b) != (0, 0, 0)).count();
        for (name, d) in ICONS {
            for scale in [1.0, 2.0] {
                let side = 24.0 * scale;
                let svg = json!({
                    "view_box": [0, 0, 24, 24],
                    "paths": [{
                        "d": d, "stroke": "#ffffff", "stroke_width": 2.0,
                        "line_cap": "round", "line_join": "round", "fill": "none",
                    }],
                });
                let st = stage(
                    tmp.path(),
                    [64, 64],
                    "#000000",
                    vec![svg_element(name, 0.0, 0.0, side, side, svg, json!({}))],
                );
                let p = draw_at(&st, 0.0);
                assert!(ink(&p) > 20, "{name} at {scale}x has ink: {}", ink(&p));
            }
        }
        for scale in [1.0, 2.0] {
            let side = 24.0 * scale;
            let svg = json!({
                "view_box": [0, 0, 24, 24],
                "paths": [{
                    "d": CURSOR, "fill": "#ffffff", "stroke": "#111111",
                    "stroke_width": 1.3, "line_join": "round",
                }],
            });
            let st = stage(
                tmp.path(),
                [64, 64],
                "#000000",
                vec![svg_element("cursor", 0.0, 0.0, side, side, svg, json!({}))],
            );
            let p = draw_at(&st, 0.0);
            assert!(ink(&p) > 100, "cursor at {scale}x has ink: {}", ink(&p));
            let (x, y) = ((7.0 * scale) as u16, (10.0 * scale) as u16);
            let q = pixel(&p, x, y);
            assert!(q[0] > 180 && q[1] > 180 && q[2] > 180, "cursor fill at {scale}x: {q:?}");
        }
    }

    #[test]
    fn a_dashed_line_draws_on_with_dash_offset() {
        let tmp = Temp::new("svg_drawon");
        let svg = json!({
            "view_box": [0, 0, 200, 100],
            "paths": [{
                "d": "M 20 50 L 180 50",
                "stroke": "#ffffff", "stroke_width": 4.0, "line_cap": "butt", "fill": "none",
                "dash": {"len": 160.0, "offset": {"keys": [
                    {"t": 0, "v": 160.0}, {"t": 10, "v": 80.0}, {"t": 20, "v": 0.0}
                ]}},
            }],
        });
        let st =
            stage(tmp.path(), [200, 100], "#000000", vec![svg_element("line", 0.0, 0.0, 200.0, 100.0, svg, json!({}))]);
        let p0 = draw_at(&st, 0.0);
        assert!(p0.data().iter().all(|q| q.r == 0 && q.g == 0 && q.b == 0), "offset == len hides the line");
        let p10 = draw_at(&st, 10.0);
        assert!(pixel(&p10, 60, 50)[0] > 200, "the left half is drawn at frame 10: {:?}", pixel(&p10, 60, 50));
        assert_eq!(pixel(&p10, 140, 50)[0], 0, "the right half is off at frame 10: {:?}", pixel(&p10, 140, 50));
        let p20 = draw_at(&st, 20.0);
        assert!(pixel(&p20, 60, 50)[0] > 200, "the whole line is drawn at frame 20");
        assert!(pixel(&p20, 140, 50)[0] > 200, "the whole line is drawn at frame 20");
    }

    #[test]
    fn a_quadratic_curve_draws_on_and_a_dashed_ellipse_alternates() {
        let tmp = Temp::new("svg_curve");
        let svg = json!({
            "view_box": [0, 0, 200, 100],
            "paths": [
                {
                    "d": "M 10 90 Q 100 10 190 90",
                    "stroke": "#ffffff", "stroke_width": 3.0, "line_cap": "round", "fill": "none",
                    "dash": {"len": 210.0, "offset": {"keys": [
                        {"t": 0, "v": 210.0}, {"t": 10, "v": 105.0}, {"t": 20, "v": 0.0}
                    ]}},
                },
                {
                    "d": "M 30 35 a 70 25 0 1 0 140 0 a 70 25 0 1 0 -140 0",
                    "stroke": "#ff0000", "stroke_width": 2.0, "fill": "none",
                    "dash": {"len": 10.0, "pattern": [10.0, 12.0]},
                },
            ],
        });
        let st = stage(
            tmp.path(),
            [200, 100],
            "#000000",
            vec![svg_element("curve", 0.0, 0.0, 200.0, 100.0, svg, json!({}))],
        );
        let white = |p: &Pixmap, x: u16, y: u16| {
            let q = pixel(p, x, y);
            q[1] > 150 && q[2] > 150
        };
        let p0 = draw_at(&st, 0.0);
        assert!((0..100).all(|y| (0..200).all(|x| !white(&p0, x, y as u16))), "the curve is hidden at frame 0");
        let p10 = draw_at(&st, 10.0);
        assert!(white(&p10, 55, 60), "the first quarter of the Q curve is drawn at frame 10");
        assert!(!white(&p10, 145, 60), "the last quarter is off at frame 10");
        let p20 = draw_at(&st, 20.0);
        assert!(white(&p20, 55, 60) && white(&p20, 145, 60), "the whole Q curve at frame 20");

        // Sampling around the ellipse sees lit dashes and empty gaps in turn.
        let red = |x: f64, y: f64| {
            let (cx, cy) = (x.round() as i32, y.round() as i32);
            (-1..=1).any(|dy| {
                (-1..=1).any(|dx| {
                    let q = pixel(&p0, (cx + dx) as u16, (cy + dy) as u16);
                    q[0] > 100 && q[1] < 80 && q[2] < 80
                })
            })
        };
        let states: Vec<bool> = (0..180)
            .map(|i| {
                let a = f64::from(i) * 2.0_f64.to_radians();
                red(100.0 + 70.0 * a.cos(), 35.0 + 25.0 * a.sin())
            })
            .collect();
        let lit = states.iter().filter(|v| **v).count();
        let turns = (0..states.len()).filter(|i| states[*i] != states[(i + 1) % states.len()]).count();
        assert!((50..=130).contains(&lit), "about half the dashed ellipse is lit: {lit}");
        assert!(turns >= 8, "the ellipse alternates between dashes and gaps: {turns} turns");
    }

    #[test]
    fn svg_shadow_follows_the_paths_not_the_box() {
        let tmp = Temp::new("svg_shadow");
        let svg = json!({
            "view_box": [0, 0, 64, 64],
            "paths": [{
                "d": "M 8 8 L 56 56",
                "stroke": "#ffffff", "stroke_width": 3.0, "fill": "none",
            }],
        });
        let st = stage(
            tmp.path(),
            [64, 64],
            "#000000",
            vec![svg_element(
                "diag",
                0.0,
                0.0,
                64.0,
                64.0,
                svg,
                json!({
                    "shadow": [{"dx": 0.0, "dy": 0.0, "blur": 8.0, "spread": 0.0,
                        "color": "#ff0000ff", "inset": false, "opacity": 1.0}],
                }),
            )],
        );
        let p = draw_at(&st, 0.0);
        let on = pixel(&p, 32, 32);
        assert!(on[0] > 200 && on[1] > 200 && on[2] > 200, "the white line covers its shadow: {on:?}");
        let glow = pixel(&p, 24, 28);
        assert!(glow[0] > 20 && glow[1] < 60 && glow[2] < 60, "red glow beside the stroke: {glow:?}");
        for (x, y) in [(4u16, 58u16), (58, 4), (4, 60), (60, 4)] {
            let q = pixel(&p, x, y);
            assert_eq!((q[0], q[1], q[2]), (0, 0, 0), "empty corner ({x},{y}) has no box shadow: {q:?}");
        }
    }

    #[test]
    fn svg_dash_and_shadow_play_deterministically_across_threads() {
        let tmp = Temp::new("svg_parallel");
        let svg = json!({
            "view_box": [0, 0, 160, 120],
            "paths": [{
                "d": "M 10 20 Q 80 10 150 20",
                "stroke": "#ffff00", "stroke_width": 3.0, "line_cap": "round", "fill": "none",
                "dash": {"len": 140.0, "offset": {"keys": [{"t": 0, "v": 140.0}, {"t": 20, "v": 0.0}]}},
            }],
        });
        let st = stage(
            tmp.path(),
            [160, 120],
            "#000000",
            vec![svg_element(
                "e",
                0.0,
                0.0,
                160.0,
                120.0,
                svg,
                json!({
                    "shadow": [{"dx": 0.0, "dy": 6.0, "blur": 10.0, "spread": 0.0,
                        "color": "#ffffff80", "inset": false, "opacity": 0.8}],
                }),
            )],
        );
        let frames: Vec<f64> = (0..=20).map(f64::from).collect();
        let mut played = vec![];
        st.play(&frames, |f, picture| {
            played.push((f, picture));
            std::io::Result::Ok(())
        })
        .unwrap();
        assert_eq!(played.len(), frames.len());
        let (mut pen, mut reel) = (Pen::new(&st), Reel::new(&st));
        for (f, picture) in played {
            let alone = st.draw(&mut pen, &reel.at(f).unwrap(), f);
            assert!(alone.data_as_u8_slice() == picture.data_as_u8_slice(), "frame {f}");
        }
    }

    #[test]
    fn svg_works_with_filter_blend_clip_tilt_opacity_and_visible() {
        let tmp = Temp::new("svg_v2");
        let svg = json!({
            "view_box": [0, 0, 32, 32],
            "paths": [{"d": "M 4 4 L 28 28", "stroke": "#ffffff", "stroke_width": 4.0}],
        });
        let st = stage(
            tmp.path(),
            [64, 64],
            "#000000",
            vec![svg_element(
                "s",
                16.0,
                16.0,
                32.0,
                32.0,
                svg.clone(),
                json!({
                    "filter": {"blur": {"keys": [{"t": 0, "v": 2.0}]}},
                    "blend": "screen",
                    "clip": {"kind": "inset", "rect": [16.0, 16.0, 32.0, 32.0], "round": 4.0},
                    "tracks": {
                        "rx": {"keys": [{"t": 0, "v": 0.0}, {"t": 10, "v": 20.0}]},
                        "opacity": {"keys": [{"t": 0, "v": 1.0}, {"t": 10, "v": 0.5}]},
                    },
                }),
            )],
        );
        let p0 = draw_at(&st, 0.0);
        assert!(p0.data().iter().any(|q| q.r > 100), "a filtered, clipped svg draws");
        let p10 = draw_at(&st, 10.0);
        assert!(p10.data().iter().any(|q| q.r > 30), "a tilted svg draws");

        let hidden = stage(
            tmp.path(),
            [64, 64],
            "#000000",
            vec![svg_element("s", 0.0, 0.0, 32.0, 32.0, svg, json!({"visible": [5, 5]}))],
        );
        assert!(draw_at(&hidden, 0.0).data().iter().all(|q| q.r == 0));
        assert!(draw_at(&hidden, 5.0).data().iter().any(|q| q.r > 100));
    }

    #[test]
    fn post_vignette_darkens_corners_more_than_the_center() {
        let tmp = Temp::new("post_vignette");
        let with = |amount: Option<f64>| {
            let mut file = scene_file([64, 36], "#808080", vec![]);
            if let Some(amount) = amount {
                file["post"] = json!({"vignette": {"amount": amount}});
            }
            build_stage(tmp.path(), file, Fonts::open(&[]).unwrap())
        };
        let plain = draw_at(&with(None), 0.0);
        let zero = draw_at(&with(Some(0.0)), 0.0);
        assert!(plain.data_as_u8_slice() == zero.data_as_u8_slice(), "amount 0 is a no-op");
        let dark = draw_at(&with(Some(0.8)), 0.0);
        let center = pixel(&dark, 32, 18);
        let corner = pixel(&dark, 0, 0);
        assert_eq!(center, [128, 128, 128, 255], "inside the 55% stop nothing changes");
        assert!(corner[0] < center[0] - 80, "corner darkened: {corner:?} vs {center:?}");
    }

    #[test]
    fn post_grain_is_deterministic_and_cycles_its_variants() {
        let tmp = Temp::new("post_grain");
        let file = || {
            let mut file = scene_file([64, 36], "#303030", vec![]);
            file["post"] = json!({"grain": {"amount": 0.5, "seed": 1234567, "variants": 6, "blend": "overlay"}});
            file
        };
        let a = build_stage(tmp.path(), file(), Fonts::open(&[]).unwrap());
        let b = build_stage(tmp.path(), file(), Fonts::open(&[]).unwrap());
        let plain = build_stage(tmp.path(), scene_file([64, 36], "#303030", vec![]), Fonts::open(&[]).unwrap());
        let p0 = draw_at(&a, 0.0);
        let q0 = draw_at(&b, 0.0);
        assert!(p0.data_as_u8_slice() == q0.data_as_u8_slice(), "byte-identical across runs");
        assert!(p0.data_as_u8_slice() != draw_at(&plain, 0.0).data_as_u8_slice(), "grain changes pixels");
        let frames: Vec<Vec<u8>> = (0..7).map(|f| draw_at(&a, f as f64).data_as_u8_slice().to_vec()).collect();
        assert!(frames.windows(2).all(|w| w[0] != w[1]), "each frame gets its own tile");
        assert!(frames[6] == frames[0], "the variant wraps at frame 6");
    }

    fn moving_box(tmp: &Temp) -> Value {
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let mut file = scene_file(
            [64, 36],
            "#000000",
            vec![sprite(
                "box",
                0.0,
                14.0,
                6.0,
                12.0,
                &white,
                json!({"tracks": {"x": {"keys": [{"t": 0, "v": -172.0}, {"t": 10, "v": 228.0}]}}}),
            )],
        );
        file["motion_blur"] =
            json!({"shutter": 0.5, "max_samples": 16, "start_threshold": 0.002, "split_threshold": 0.004});
        file
    }

    #[test]
    fn motion_blur_costs_one_sample_on_a_still_frame() {
        let tmp = Temp::new("blur_still");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let mut file = scene_file([64, 36], "#000000", vec![sprite("s", 16.0, 10.0, 12.0, 12.0, &white, json!({}))]);
        file["motion_blur"] =
            json!({"shutter": 0.5, "max_samples": 16, "start_threshold": 0.002, "split_threshold": 0.004});
        let st = build_stage(tmp.path(), file, Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        let stats = st.draw_frame(&mut pen, 10.0, &mut out);
        assert_eq!(stats, FrameStats { samples: 1, blurred: false });
        let single = st.draw(&mut pen, &Reel::new(&st).at(10.0).unwrap(), 10.0);
        assert!(out.data_as_u8_slice() == single.data_as_u8_slice(), "still blur equals a plain draw");
    }

    #[test]
    fn motion_blur_trails_a_whip_panning_box() {
        let tmp = Temp::new("blur_whip");
        let st = build_stage(tmp.path(), moving_box(&tmp), Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        let stats = st.draw_frame(&mut pen, 5.0, &mut out);
        assert!(stats.blurred, "a whip pan blurs: {stats:?}");
        assert!(stats.samples > 3 && stats.samples <= 16, "adaptive samples: {stats:?}");
        // The box spans x = 22..46 across the shutter ([4.75, 5.25]); pixels along its path
        // receive a share of the samples and come out gray, not pure black or white.
        let mut grays = 0;
        for x in 24..44u16 {
            let v = pixel(&out, x, 20)[0];
            if v > 5 && v < 250 {
                grays += 1;
            }
        }
        assert!(grays >= 8, "motion trail has intermediate grays along the path: {grays}");
        assert_eq!(pixel(&out, 2, 20)[0], 0, "black ahead of the move");
    }

    #[test]
    fn motion_blur_override_with_one_sample_turns_it_off() {
        let tmp = Temp::new("blur_off");
        let mut st = build_stage(tmp.path(), moving_box(&tmp), Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        st.with_motion_blur(None, Some(1));
        let stats = st.draw_frame(&mut pen, 5.0, &mut out);
        assert_eq!(stats, FrameStats { samples: 1, blurred: false });
        // At frame 5 the box is x = 28..34; positions beside it stay black without blur.
        assert_eq!(pixel(&out, 30, 20)[0], 255);
        assert_eq!(pixel(&out, 20, 20)[0], 0);
        assert_eq!(pixel(&out, 40, 20)[0], 0);
    }

    #[test]
    fn play_with_stats_matches_draw_frame() {
        let tmp = Temp::new("blur_play");
        let st = build_stage(tmp.path(), moving_box(&tmp), Fonts::open(&[]).unwrap());
        let frames: Vec<f64> = (0..8).map(f64::from).collect();
        let mut played = vec![];
        st.play_with_stats(&frames, |f, stats, picture| {
            played.push((f, stats, picture));
            std::io::Result::Ok(())
        })
        .unwrap();
        assert_eq!(played.len(), frames.len());
        let mut pen = Pen::new(&st);
        for (f, stats, picture) in played {
            let mut out = Pixmap::new(64, 36);
            let alone = st.draw_frame(&mut pen, f, &mut out);
            assert_eq!(stats, alone, "frame {f} stats");
            assert!(picture.data_as_u8_slice() == out.data_as_u8_slice(), "frame {f} pixels");
        }
    }

    #[test]
    fn motion_blur_with_two_samples_reports_two() {
        let tmp = Temp::new("blur_two");
        let mut file = moving_box(&tmp);
        file["motion_blur"]["max_samples"] = json!(2);
        let st = build_stage(tmp.path(), file, Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        let stats = st.draw_frame(&mut pen, 5.0, &mut out);
        assert_eq!(stats, FrameStats { samples: 2, blurred: true });
    }

    #[test]
    fn a_one_frame_scene_takes_one_sample() {
        let tmp = Temp::new("blur_one_frame");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let mut file = scene_file(
            [64, 36],
            "#000000",
            vec![sprite(
                "box",
                0.0,
                14.0,
                6.0,
                12.0,
                &white,
                json!({"tracks": {"x": {"keys": [{"t": -1, "v": 0.0}, {"t": 1, "v": 40.0}]}}}),
            )],
        );
        file["frames"] = json!(1);
        file["motion_blur"] =
            json!({"shutter": 0.5, "max_samples": 16, "start_threshold": 0.002, "split_threshold": 0.004});
        let st = build_stage(tmp.path(), file, Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        let stats = st.draw_frame(&mut pen, 0.0, &mut out);
        assert_eq!(stats, FrameStats { samples: 1, blurred: false });
    }

    #[test]
    fn a_ui_state_change_across_the_shutter_is_motion_blurred() {
        let tmp = Temp::new("blur_ui_state");
        let mut file = scene_file(
            [64, 36],
            "#000000",
            vec![json!({
                "id": "e", "kind": "ui", "visible": [0, 29],
                "canonical": {"width": 64.0, "height": 36.0, "anchor": [0.0, 0.0]},
                "z": {"keys": [{"t": 0, "v": 1}]},
            })],
        );
        file["ui"] = json!({"components": [{
            "id": "e", "kind": "generic", "bbox": [0.0, 0.0, 64.0, 36.0],
            "props": {"background": "#0000ff"},
            "states": [
                {"frames": [0, 4], "state": {"background": "#ff0000"}},
                {"frames": [5, 29], "state": {"background": "#ffffff"}},
            ],
        }]});
        file["motion_blur"] =
            json!({"shutter": 1.0, "max_samples": 4, "start_threshold": 0.002, "split_threshold": 0.004});
        let st = build_stage(tmp.path(), file, Fonts::open(&[]).unwrap());
        let mut pen = Pen::new(&st);
        let mut out = Pixmap::new(64, 36);
        let stats = st.draw_frame(&mut pen, 5.0, &mut out);
        assert!(stats.blurred, "a UI state change across the shutter blurs: {stats:?}");
        assert!(stats.samples > 1 && stats.samples <= 4, "{stats:?}");
    }

    #[test]
    fn hostile_filter_and_svg_shadow_blur_stay_bounded() {
        let tmp = Temp::new("hostile_blur");
        let white = tmp.solid("w.png", [255, 255, 255, 255]);
        let start = std::time::Instant::now();
        let sprite_stage = stage(
            tmp.path(),
            [64, 36],
            "#000000",
            vec![sprite(
                "s",
                24.0,
                10.0,
                16.0,
                16.0,
                &white,
                json!({"filter": {"blur": {"keys": [{"t": 0, "v": 1e308}]}}}),
            )],
        );
        let p = draw_at(&sprite_stage, 0.0);
        assert_eq!((p.width(), p.height()), (64, 36));
        let svg = json!({
            "view_box": [0, 0, 64, 36],
            "paths": [{"d": "M 8 8 L 56 28", "stroke": "#ffffff", "stroke_width": 3.0, "fill": "none"}],
        });
        let svg_stage = stage(
            tmp.path(),
            [64, 36],
            "#000000",
            vec![svg_element(
                "s",
                0.0,
                0.0,
                64.0,
                36.0,
                svg,
                json!({"shadow": [{"dx": 0.0, "dy": 0.0, "blur": 1e308, "spread": 0.0,
                    "color": "#ff0000ff", "inset": false, "opacity": 1.0}]}),
            )],
        );
        let q = draw_at(&svg_stage, 0.0);
        assert_eq!((q.width(), q.height()), (64, 36));
        assert!(pixel(&q, 32, 18)[0] > 200, "the svg line still draws over its shadow: {:?}", pixel(&q, 32, 18));
        let elapsed = start.elapsed();
        assert!(elapsed.as_secs() < 10, "hostile blurs stayed bounded: {elapsed:?}");
    }
}
