//! One frame, drawn: the background, then each element in its place, the way Chromium lays out
//! Keepframe's page. Colors mix in 8-bit sRGB, as they do there.

use crate::eval::{Homography, Place};
use crate::model::Model;
use crate::picture::Picture;
use crate::scene::{BackgroundKind, Font, Gradient, GradientKind, Kind, Prop, Rgb, Scene, rgba};
use crate::text::{Text, lacking};
use crate::ui::Ui;
use crate::video::{Clip, Layer, Pictures, Playing, Reel};
use crate::{BAD_CLIP, Fonts, MISSING_ASSET, NO_GLYPH, picture};
use aes_ir::Diagnostic;
use aes_render::Gpu;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use vello_cpu::color::{AlphaColor, DynamicColor, PremulRgba8, Srgb};
use vello_cpu::kurbo::{Affine, Point, Rect, Shape, Vec2};
use vello_cpu::peniko::{self, BlendMode, ColorStop, Compose, ImageQuality, Mix};
use vello_cpu::{Pixmap, RenderContext, Resources};

/// A scene with everything it is drawn from.
pub struct Stage {
    scene: Scene,
    background: Option<Arc<Picture>>,
    /// What fills each element's box, in the scene's order.
    looks: Vec<Look>,
    /// The clips among them, and the background's.
    pub(crate) playing: Vec<Playing>,
    pub(crate) models: Vec<Model>,
    /// How many paths a pixel of a model gets.
    pub samples: u32,
    /// Opened for the first model.
    gpu: OnceLock<Gpu>,
}

enum Look {
    Nothing,
    Picture(Arc<Picture>),
    Text(Box<Text>),
    Ui(Box<Ui>),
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
        paint(kind, self.stops.iter().map(|s| (s.offset, color([s.color.0[0], s.color.0[1], s.color.0[2], 255]))))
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
            let [r, g, b] = Rgb::mix(a.color, b.color, u).0;
            *pixel = PremulRgba8 { r, g, b, a: 255 };
        }
        out.set_may_have_transparency(false);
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
    pub fn open(scene: Scene, dir: &Path, mut fonts: Fonts, found: &mut Vec<Diagnostic>) -> Option<Stage> {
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
            let file =
                picture::inside(dir, path).and_then(|f| Clip::open(&f).map(|_| f).map_err(|e| format!("{path}: {e}")));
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
        let (mut looks, mut models) = (vec![], vec![]);
        // Fonts that draw `text`, and a warning for what they lack.
        let mut faces = |at: &str, font: &Font, text: &str, found: &mut Vec<Diagnostic>| {
            let faces = fonts.resolve(at, font, text, dir, found)?;
            let lacking = lacking(text, &faces);
            if !lacking.is_empty() {
                let message = format!("no font here has a glyph for {lacking:?}");
                found.push(Diagnostic::new(&NO_GLYPH, Some(at.into()), message));
            }
            Some(faces)
        };
        for (i, e) in scene.elements.iter().enumerate() {
            let c = &e.canonical;
            // What the page puts into the element's box.
            let look = if let (Kind::Model, Some(path)) = (e.kind, &c.model) {
                let model = Model::open(i, e, path, dir, scene.frames);
                let missing = |why| found.push(Diagnostic::new(&MISSING_ASSET, Some(e.id.clone()), why));
                model.map(|m| models.push(m)).map_err(missing).ok().map(|()| Look::Nothing)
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
            } else if let (Kind::Text, Some(text), Some(font)) = (e.kind, &c.text, &c.font) {
                if text.is_empty() {
                    Some(Look::Nothing)
                } else {
                    faces(&e.id, font, text, found).map(|faces| Look::Text(Box::new(Text::set(c, text, font, &faces))))
                }
            } else if let Some(path) = &c.texture {
                // A clip that plays covers its poster.
                match &c.video {
                    Some(clip) if play(Some(i), &e.id, clip, c.video_rate, found) => Some(Look::Nothing),
                    _ => open(&e.id, path, found).map(Look::Picture),
                }
            } else {
                Some(Look::Nothing)
            };
            whole &= look.is_some();
            looks.push(look.unwrap_or(Look::Nothing));
        }
        whole.then_some(Stage { background, looks, playing, models, samples: 64, gpu: OnceLock::new(), scene })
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

    /// Frame `f`, opaque, with what `Reel::at` gives for it.
    pub fn draw(&self, pen: &mut Pen, clips: &Pictures, f: f64) -> Pixmap {
        let [w, h] = self.scene.size;
        let ctx = &mut pen.ctx;
        ctx.reset();
        let bg = &self.scene.background;
        let all = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        ctx.set_paint(color(
            if bg.kind == BackgroundKind::Color { rgba(&bg.value) } else { None }.unwrap_or([0, 0, 0, 255]),
        ));
        ctx.fill_rect(&all);
        if let Some(picture) = clips.0.get(&None).or(self.background.as_ref()) {
            show(ctx, picture, all);
        } else if let (BackgroundKind::Gradient, Some(g)) = (bg.kind, bg.gradient_at(f)) {
            show(ctx, &g.fill(self.scene.size), all);
        }
        for i in self.scene.stack(f) {
            self.element(ctx, clips, i, f);
        }
        ctx.flush();
        let mut out = Pixmap::new(w as u16, h as u16);
        ctx.render(&mut out, &mut pen.resources);
        out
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

    fn element(&self, ctx: &mut RenderContext, clips: &Pictures, i: usize, f: f64) {
        let e = &self.scene.elements[i];
        let opacity = e.prop(Prop::Opacity, f).clamp(0.0, 1.0);
        let r = e.canonical.rect();
        if opacity == 0.0 || r.area() == 0.0 {
            return;
        }
        match e.place(f, self.scene.size) {
            Place::Flat(at) => self.content(ctx, clips, i, f, at, opacity),
            Place::Tilted(h) => {
                let Some((picture, at)) = self.tilted(clips, i, f, h) else { return };
                ctx.push_opacity_layer(opacity as f32);
                ctx.set_transform(Affine::translate(at.origin().to_vec2()));
                ctx.set_paint(picture.brush([at.width(), at.height()], ImageQuality::Low).0);
                ctx.fill_rect(&at.with_origin(Point::ZERO));
                ctx.pop_layer();
            }
        }
        ctx.reset_transform();
    }

    /// An element's box, cut to what is revealed of it, with `at` taking its pixels to the context's.
    fn content(&self, ctx: &mut RenderContext, clips: &Pictures, i: usize, f: f64, at: Affine, opacity: f64) {
        let e = &self.scene.elements[i];
        let r = e.canonical.rect();
        ctx.set_transform(at);
        let reveal = e.prop(Prop::Reveal, f).clamp(0.0, 1.0);
        let revealed = Rect { x1: r.x0 + r.width() * reveal, ..r }.to_path(0.1);
        ctx.push_layer((reveal < 1.0).then_some(&revealed), None, Some(opacity as f32), None, None);
        // Chromium fits a picture to whole pixels.
        let whole = r.with_size((r.width().round(), r.height().round()));
        match &self.looks[i] {
            Look::Nothing => {
                if let Some(picture) = clips.0.get(&Some(i)) {
                    show(ctx, picture, whole);
                }
            }
            Look::Picture(p) => show(ctx, p, whole),
            Look::Text(t) => t.draw(ctx, r.origin()),
            Look::Ui(ui) => ui.draw(ctx, r.origin(), f),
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

    /// An element drawn flat, then seen at a tilt: the picture, and the frame's pixels it covers.
    fn tilted(&self, clips: &Pictures, i: usize, f: f64, h: Homography) -> Option<(Picture, Rect)> {
        let e = &self.scene.elements[i];
        let r = match &self.looks[i] {
            Look::Text(t) => t.extent + e.canonical.rect().origin().to_vec2(),
            Look::Ui(ui) => ui.extent() + e.canonical.rect().origin().to_vec2(),
            _ => e.canonical.rect(),
        };
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| [x, y]);
        // ponytail: an element that reaches behind the camera is not drawn; clip it there if one ever does.
        let [x0, y0, x1, y1] = h.bbox(r)?;
        let frame = Rect::new(0.0, 0.0, f64::from(self.scene.size[0]), f64::from(self.scene.size[1]));
        let at = Rect::new(x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0).expand().intersect(frame);
        if at.area() <= 0.0 {
            return None;
        }
        // Drawn as large as its nearest corner shows it, so that it is sharp there.
        let far = |c: [f64; 2], by: [f64; 2]| {
            let ([x, y], [u, v]) = (h.apply(c), h.apply([c[0] + by[0], c[1] + by[1]]));
            (u - x).hypot(v - y)
        };
        let scale =
            corners.iter().flat_map(|c| [far(*c, [0.01, 0.0]), far(*c, [0.0, 0.01])]).fold(0.0, f64::max) * 100.0;
        let scale = scale.min(4096.0 / r.width().max(r.height()));
        // A clear border smooths the edges below.
        let side = |s: f64| (s * scale).ceil() as u16 + 2;
        let (w, h_) = (side(r.width()), side(r.height()));
        let mut ctx = RenderContext::new(w, h_);
        let flat = Affine::translate((1.0 - r.x0 * scale, 1.0 - r.y0 * scale)) * Affine::scale(scale);
        self.content(&mut ctx, clips, i, f, flat, 1.0);
        ctx.flush();
        let mut drawn = Pixmap::new(w, h_);
        ctx.render(&mut drawn, &mut Resources::new());

        let back = h.inverse();
        let mut seen = Pixmap::new(at.width() as u16, at.height() as u16);
        let across = at.width() as usize;
        for (i, pixel) in seen.data_mut().iter_mut().enumerate() {
            let [x, y] = back.apply([at.x0 + (i % across) as f64 + 0.5, at.y0 + (i / across) as f64 + 0.5]);
            *pixel = picture::sample(&drawn, flat * Point::new(x, y));
        }
        Some((Picture::new(seen), at))
    }
}
