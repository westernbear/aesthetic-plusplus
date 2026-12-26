//! `aes render` and `aes inspect`: a scene's frames as files, and as numbers.

use crate::{Assets, Fail, found, io, read_json};
use aes_assets::{Registry, write_whole};
use aes_comp::{Fonts, FrameStats, Kind, Prop, Stage};
use aes_ir::{Diagnostic, RevealUnit, Scene};
use aes_media::{AudioInput, Codec, Encoder, Image, nvenc};
use aes_render::{Gpu, Tracer, grade};
use aes_scene::Resolved;
use serde_json::{Map, Value, json};
use std::io::{Write, stderr, stdout};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

/// A scene and which of its frames.
#[derive(clap::Args)]
pub struct Shot {
    ir: PathBuf,
    #[command(flatten)]
    assets: Assets,
    #[command(flatten)]
    pick: Pick,
    /// The frame's size, such as 640x360, in place of the scene's.
    #[arg(long, value_parser = size)]
    size: Option<[u32; 2]>,
}

/// Every frame, unless one of these is given.
#[derive(clap::Args)]
#[group(multiple = false)]
struct Pick {
    /// One frame by number, from 0; 2.5 lies halfway between two.
    #[arg(long)]
    frame: Option<f64>,
    /// One frame by its time in seconds.
    #[arg(long)]
    time: Option<f64>,
    /// Frames A up to but not including B, as A..B.
    #[arg(long, value_parser = range)]
    frames: Option<Range<u64>>,
}

#[derive(clap::Args)]
pub struct Render {
    #[command(flatten)]
    shot: Shot,
    /// A `.mp4` (H.264) or `.mov` (ProRes 4444 with alpha) video, a `.png` of one frame, or a
    /// folder for `f_00000.png` and on. Without --spp, a folder for the four draft views.
    #[arg(long)]
    out: PathBuf,
    /// Path trace with this many samples a pixel. The models in a Keepframe scene get 64
    /// unless this says otherwise.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    spp: Option<u32>,
    /// The scene's view with this id in place of its camera, with nothing blurred by motion.
    #[arg(long, requires = "spp")]
    view: Option<String>,
    /// A folder of fonts for a Keepframe scene: a project's `fonts`, or `keepframe/fonts` itself.
    /// Of several, the first that has a font wins.
    #[arg(long)]
    fonts: Vec<PathBuf>,
    /// Encode `.mp4` on an NVIDIA GPU, or on the CPU where there is none.
    #[arg(long)]
    nvenc: bool,
    /// Motion-blur shutter in frames, overriding the Keepframe scene's `motion_blur`.
    #[arg(long, value_parser = shutter)]
    shutter: Option<f64>,
    /// Most motion-blur samples a frame may take, 1 to 256; `1` turns motion blur off.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=256))]
    samples: Option<u32>,
    /// Print what happens as one JSON object a line.
    #[arg(long)]
    json: bool,
}

fn shutter(s: &str) -> Result<f64, String> {
    let value: f64 = s.parse().map_err(|_| "a shutter is a number of frames, 0 or more")?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err("a shutter is a finite number of frames, 0 or more".into())
    }
}

fn size(s: &str) -> Result<[u32; 2], String> {
    let sides = s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
    sides.ok_or_else(|| "a size is WIDTHxHEIGHT, such as 640x360".into())
}

fn range(s: &str) -> Result<Range<u64>, String> {
    let ends = s.split_once("..").and_then(|(a, b)| Some(a.parse().ok()?..b.parse().ok()?));
    ends.ok_or_else(|| "frames are A..B, such as 0..24".into())
}

impl Pick {
    /// Frame numbers, whole but for a single one asked for by --frame or --time.
    fn of(&self, total: u64, fps: f64) -> Result<Vec<f64>, Fail> {
        let outside = || Fail::Io(format!("the scene has frames 0..{total}"));
        if let Some(f) = self.frame.or(self.time.map(|t| t * fps)) {
            return if (0.0..=total as f64).contains(&f) { Ok(vec![f]) } else { Err(outside()) };
        }
        let picked = self.frames.clone().unwrap_or(0..total);
        if picked.is_empty() || picked.end > total {
            return Err(outside());
        }
        Ok(picked.map(|i| i as f64).collect())
    }
}

/// Reads a `.json` IR/Keepframe scene or compiles a `.py` DSL program into JSON.
fn read_source(path: &Path) -> Result<Value, Fail> {
    if path.extension().and_then(|e| e.to_str()) == Some("py") {
        let compiled = aes_dsl::compile_file(path, &std::collections::BTreeMap::new()).map_err(Fail::Found)?;
        let val = match compiled {
            aes_dsl::Compiled::Scene(s) => serde_json::to_value(&s).expect("Scene serializes"),
            aes_dsl::Compiled::Comp(c) => serde_json::to_value(&c).expect("CompScene serializes"),
        };
        Ok(val)
    } else {
        read_json(path)
    }
}

/// Whether a file is a Keepframe scene: an IR names no schema.
fn is_comp(file: &Value) -> bool {
    file.get("schema").is_some()
}

/// To hundredths of a pixel.
fn round(b: [f64; 4]) -> [f64; 4] {
    b.map(|c| (c * 100.0).round() / 100.0)
}

/// To hundredths; a value whose hundreds overflow stays whole rather than becoming JSON null.
fn hundredths(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let scaled = v * 100.0;
    if !scaled.is_finite() {
        return v;
    }
    scaled.round() / 100.0
}

/// `2`, or `2.5` between frames.
fn number(frame: f64) -> Value {
    if frame.fract() == 0.0 { json!(frame as u64) } else { json!(frame) }
}

impl Shot {
    /// The scene, its registry and what was found on the way, all of it warnings.
    fn load(&self, file: Value) -> Result<(Resolved, Registry, Vec<Diagnostic>), Fail> {
        let mut scene = Scene::from_value(file).map_err(Fail::Found)?;
        scene.output.resolution = self.size.unwrap_or(scene.output.resolution);
        let registry = self.assets.open()?;
        let mut found = vec![];
        match aes_scene::resolve(&scene, &registry, &mut found) {
            Some(resolved) => Ok((resolved, registry, found)),
            None => Err(Fail::Found(found)),
        }
    }

    fn load_comp(&self, file: Value) -> Result<aes_comp::Scene, Fail> {
        if self.size.is_some() {
            return Err(Fail::Io("a Keepframe scene is drawn at its own size, without --size".into()));
        }
        aes_comp::Scene::from_value(file).map_err(Fail::Found)
    }

    /// Where everything is on each frame, in pixels from the top left corner.
    pub fn inspect(&self) -> Result<Value, Fail> {
        let file = read_source(&self.ir)?;
        if is_comp(&file) { self.inspect_comp(file) } else { self.inspect_ir(file) }
    }

    /// The frames asked for. A Keepframe scene shows nothing past its last, so its end is that one.
    fn comp_frames(&self, scene: &aes_comp::Scene) -> Result<Vec<f64>, Fail> {
        let last = (scene.frames - 1) as f64;
        Ok(self.pick.of(scene.frames, scene.fps)?.into_iter().map(|f| f.min(last)).collect())
    }

    fn inspect_comp(&self, file: Value) -> Result<Value, Fail> {
        let scene = self.load_comp(file)?;
        let total = scene.frames;
        let shot_spans: Vec<(usize, f64, f64)> = {
            let mut spans = Vec::with_capacity(scene.shots.len());
            let mut cursor = 0.0f64;
            for (i, sh) in scene.shots.iter().enumerate() {
                let dur = sh.frames.max(1) as f64;
                let overlap = if i > 0 {
                    sh.transition_in
                        .as_ref()
                        .filter(|t| t.kind != aes_comp::TransitionKind::Cut)
                        .map_or(0.0, |t| (t.duration as f64).min(dur).min(cursor))
                } else {
                    0.0
                };
                let start = (cursor - overlap).max(0.0);
                spans.push((i, start, start + dur));
                cursor = start + dur;
            }
            spans
        };
        let mut at = vec![];
        for f in self.comp_frames(&scene)? {
            let element = |e: &aes_comp::Element, lf: f64| {
                let bbox = if e.shows(lf) { e.bbox(lf, scene.size).map(round) } else { None };
                let mut said = Map::new();
                said.insert("bbox".into(), json!(bbox));
                said.insert("opacity".into(), json!(e.prop(Prop::Opacity, lf)));
                if e.kind == Kind::Text
                    && let Some(font) = &e.canonical.font
                {
                    let scale = e.prop(Prop::Sx, lf).abs().max(e.prop(Prop::Sy, lf).abs());
                    let px = font.size_px * scale;
                    if px.is_finite() && px > 0.0 {
                        said.insert("size_px".into(), json!(hundredths(px)));
                    }
                }
                (e.id.clone(), Value::Object(said))
            };
            let elements: Map<String, Value> = if scene.shots.is_empty() {
                scene.elements.iter().map(|e| element(e, f)).collect()
            } else {
                let mut map = Map::new();
                for &(idx, start, end) in &shot_spans {
                    if f >= start && f < end {
                        let lf = f - start;
                        for e in &scene.shots[idx].elements {
                            let (k, v) = element(e, lf);
                            map.insert(k, v);
                        }
                    }
                }
                map
            };
            at.push(json!({"frame": number(f), "time": f / scene.fps, "elements": elements}));
        }
        Ok(json!({
            "fps": scene.fps, "size": scene.size, "frames": total, "duration": total as f64 / scene.fps,
            "diagnostics": [], "at": at,
        }))
    }

    fn inspect_ir(&self, file: Value) -> Result<Value, Fail> {
        let (scene, registry, found) = self.load(file)?;
        let output = &scene.scene.output;
        let [w, h] = output.resolution.map(f64::from);
        // Text does not move, so one layout serves every frame.
        let mut texts = vec![];
        for o in &scene.scene.overlays {
            let laid = aes_media::layout(o, RevealUnit::Line, &registry, output.resolution);
            let [x, y, w, h] = io(laid, &self.ir)?.bounds.map(f64::from);
            texts.push((&o.id, round([x, y, x + w, y + h])));
        }
        let mut at = vec![];
        for f in self.pick.of(scene.frames(), f64::from(output.fps))? {
            let frame = scene.at(f / f64::from(output.fps));
            let nodes: Map<String, Value> = frame
                .nodes
                .iter()
                .map(|(id, (_, opacity))| {
                    let bbox = scene.screen_box(&frame, id).map(|[a, b, c, d]| round([a * w, b * h, c * w, d * h]));
                    (id.0.clone(), json!({"bbox": bbox, "opacity": opacity}))
                })
                .collect();
            let texts: Map<String, Value> = texts
                .iter()
                .map(|(id, bbox)| (id.0.clone(), json!({"bbox": bbox, "opacity": frame.overlays[*id].opacity})))
                .collect();
            let c = &frame.camera;
            at.push(json!({
                "frame": number(f), "time": frame.t, "nodes": nodes, "texts": texts,
                "camera": {"eye": c.eye, "target": c.target, "projection": c.projection, "lens": c.lens, "fstop": c.fstop},
            }));
        }
        Ok(json!({
            "fps": output.fps, "size": output.resolution, "frames": scene.frames(), "duration": scene.duration,
            "markers": scene.scene.markers, "clips": scene.spans, "diagnostics": found, "at": at,
        }))
    }
}

/// Where finished frames go.
enum Sink {
    Video(Encoder),
    Still(PathBuf),
    Folder(PathBuf),
}

/// A finished frame: traced, or drawn as opaque RGBA bytes.
enum Shown<'a> {
    Traced(&'a Image),
    Drawn([u32; 2], &'a [u8]),
}

impl Shown<'_> {
    fn png(&self) -> Vec<u8> {
        match self {
            Shown::Traced(image) => aes_render::png(image),
            Shown::Drawn(size, rgba) => aes_render::png_bytes(*size, rgba),
        }
    }
}

impl Sink {
    fn push(&mut self, frame: f64, shown: &Shown) -> std::io::Result<()> {
        match (self, shown) {
            (Sink::Video(encoder), Shown::Traced(image)) => encoder.push(image),
            (Sink::Video(encoder), Shown::Drawn(_, rgba)) => encoder.push_bytes(rgba),
            (Sink::Still(path), _) => write_whole(path, &shown.png()),
            (Sink::Folder(dir), _) => write_whole(&dir.join(format!("f_{frame:05}.png")), &shown.png()),
        }
    }

    fn finish(self) -> std::io::Result<()> {
        if let Sink::Video(encoder) = self { encoder.finish() } else { Ok(()) }
    }
}

/// What a scene render reports in its `done` event.
struct RenderStats {
    frames: u64,
    samples: u64,
    blurred: u64,
}

/// Takes a render's frames, and tells of each.
struct Delivery<'a> {
    render: &'a Render,
    sink: Sink,
    done: usize,
    total: usize,
    samples: u64,
    blurred: u64,
    last: Instant,
}

impl Delivery<'_> {
    fn push(&mut self, f: f64, shown: &Shown) -> Result<(), Fail> {
        self.send(f, shown, None)
    }

    fn push_stats(&mut self, f: f64, shown: &Shown, stats: FrameStats) -> Result<(), Fail> {
        self.samples += u64::from(stats.samples);
        self.blurred += u64::from(stats.blurred);
        self.send(f, shown, Some(stats))
    }

    fn send(&mut self, f: f64, shown: &Shown, stats: Option<FrameStats>) -> Result<(), Fail> {
        io(self.sink.push(f, shown), &self.render.out)?;
        let ms = self.last.elapsed().as_secs_f64() * 1000.0;
        self.last = Instant::now();
        self.done += 1;
        let (done, total) = (self.done, self.total);
        let mut event = json!({"event": "frame", "frame": number(f), "done": done, "total": total, "ms": ms});
        if let Some(stats) = stats {
            event["samples"] = json!(stats.samples);
            event["blurred"] = json!(stats.blurred);
        }
        self.render.say(event, &format!("frame {done}/{total}"))
    }
}

impl Render {
    pub fn run(self) -> Result<(), Fail> {
        let file = read_source(&self.shot.ir)?;
        let rendered: Result<Option<RenderStats>, Fail> =
            if is_comp(&file) { self.draw(file).map(Some) } else { self.trace(file).map(|()| None) };
        match rendered {
            Ok(stats) => {
                let mut done = json!({"event": "done", "out": self.out});
                if let Some(stats) = stats {
                    done["frames"] = json!(stats.frames);
                    done["samples"] = json!(stats.samples);
                    done["blurred"] = json!(stats.blurred);
                }
                self.say(done, "done")
            }
            Err(Fail::Found(errors)) => {
                self.say_found(&errors)?;
                Err(Fail::Told)
            }
            Err(e) => Err(e),
        }
    }

    fn say_found(&self, diagnostics: &[Diagnostic]) -> Result<(), Fail> {
        if self.json {
            return self.say(json!({"event": "diagnostics", "diagnostics": diagnostics}), "");
        }
        found(diagnostics);
        Ok(())
    }

    /// To a program on stdout, or in `words` to a person on stderr.
    fn say(&self, event: Value, words: &str) -> Result<(), Fail> {
        let said = if self.json { writeln!(stdout(), "{event}") } else { writeln!(stderr(), "{words}") };
        said.map_err(|e| Fail::Io(format!("no one hears how the render goes: {e}")))
    }

    fn draw(&self, file: Value) -> Result<RenderStats, Fail> {
        if self.view.is_some() {
            return Err(Fail::Io("--view goes with an IR; a Keepframe scene has no camera".into()));
        }
        let scene = self.shot.load_comp(file)?;
        let fonts = Fonts::open(&self.fonts).map_err(Fail::Io)?;
        let mut found = vec![];
        let dir = self.shot.ir.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let Some(mut stage) = Stage::open_with_assets(scene, dir, fonts, &self.shot.assets.roots, &mut found) else {
            return Err(Fail::Found(found));
        };
        if let Some(spp) = self.spp {
            stage.set_samples(spp);
        }
        stage.with_motion_blur(self.shutter, self.samples);
        if !found.is_empty() {
            self.say_found(&found)?;
        }
        let scene = stage.scene();
        let frames = self.shot.comp_frames(scene)?;
        let fps = scene.fps.max(1.0);
        let range_start_sec = frames.first().copied().unwrap_or(0.0) / fps;
        let duration_sec = frames.len() as f64 / fps;
        let range_end_sec = range_start_sec + duration_sec;
        let audio: Vec<AudioInput> = stage
            .resolved_audio()
            .iter()
            .filter_map(|(path, clip)| {
                if clip.start >= range_end_sec {
                    return None;
                }
                let skip = (range_start_sec - clip.start).max(0.0);
                let start_sec = (clip.start - range_start_sec).max(0.0);
                let trim_start = if clip.loop_audio {
                    if let Some(end) = clip.trim_end {
                        let period = (end - clip.trim_start).max(1e-6);
                        clip.trim_start + skip.rem_euclid(period)
                    } else {
                        clip.trim_start + skip
                    }
                } else {
                    let ts = clip.trim_start + skip;
                    if let Some(end) = clip.trim_end
                        && ts >= end
                    {
                        return None;
                    }
                    ts
                };
                let fade_in = (clip.fade_in - skip).max(0.0);
                let fade_out = if !clip.loop_audio
                    && let Some(end) = clip.trim_end
                {
                    let clip_end = clip.start + (end - clip.trim_start);
                    if clip_end - clip.fade_out >= range_end_sec { 0.0 } else { clip.fade_out }
                } else {
                    clip.fade_out
                };
                Some(AudioInput {
                    path: path.clone(),
                    start_sec,
                    trim_start,
                    trim_end: clip.trim_end,
                    volume: clip.volume,
                    fade_in,
                    fade_out,
                    loop_audio: clip.loop_audio,
                })
            })
            .collect();
        let sink = self.sink(&frames, |codec| {
            Encoder::start_bytes_with_audio(&self.out, codec, scene.fps, scene.size, duration_sec, &audio)
        })?;
        let mut delivery = self.delivery(sink, frames.len());
        stage.play_with_stats(&frames, |f, stats, drawn| {
            delivery.push_stats(f, &Shown::Drawn(scene.size, drawn.data_as_u8_slice()), stats)
        })?;
        let stats = RenderStats { frames: delivery.done as u64, samples: delivery.samples, blurred: delivery.blurred };
        io(delivery.sink.finish(), &self.out)?;
        Ok(stats)
    }

    fn delivery(&self, sink: Sink, total: usize) -> Delivery<'_> {
        Delivery { render: self, sink, done: 0, total, samples: 0, blurred: 0, last: Instant::now() }
    }

    fn trace(&self, file: Value) -> Result<(), Fail> {
        if self.shutter.is_some() || self.samples.is_some() {
            return Err(Fail::Io("--shutter and --samples go with a Keepframe scene; an IR has no motion blur".into()));
        }
        if !self.fonts.is_empty() {
            return Err(Fail::Io("--fonts goes with a Keepframe scene; an IR's fonts are in its registry".into()));
        }
        let (scene, registry, warnings) = &self.shot.load(file)?;
        if !warnings.is_empty() {
            self.say_found(warnings)?;
        }
        let out = &self.out;
        let Some(spp) = self.spp else {
            let Pick { frame, time, frames } = &self.shot.pick;
            if frame.is_some() || time.is_some() || frames.is_some() || self.shot.size.is_some() || self.nvenc {
                return Err(Fail::Io("--frame, --time, --frames, --size and --nvenc go with --spp".into()));
            }
            let gpu = Gpu::new().map_err(Fail::Io)?;
            io(std::fs::create_dir_all(out), out)?;
            for (view, image) in io(aes_render::drafts(&gpu, scene, registry), out)? {
                let path = out.join(format!("{view:?}.png").to_lowercase());
                io(write_whole(&path, &aes_render::png(&image)), &path)?;
            }
            return Ok(());
        };
        let output = &scene.scene.output;
        let fps = f64::from(output.fps);
        let frames = self.shot.pick.of(scene.frames(), fps)?;
        let sink = self.sink(&frames, |codec| Encoder::start(out, codec, fps, output.resolution))?;
        let delivery = self.delivery(sink, frames.len());
        let gpu = Gpu::new().map_err(Fail::Io)?;
        let tracer = Tracer::new(&gpu, scene, registry).map_err(Fail::Io)?;
        let from = match &self.view {
            Some(name) => {
                let views = scene.views();
                let found = views.iter().find(|(id, _)| id.0 == *name).map(|(_, pose)| *pose);
                let known: Vec<&str> = views.iter().map(|(id, _)| id.0.as_str()).collect();
                Some(found.ok_or_else(|| Fail::Io(format!("no view `{name}`, only [{}]", known.join(", "))))?)
            }
            None => None,
        };
        let shoot = |t: f64| match from {
            Some(camera) => {
                let mut frame = scene.at(t);
                frame.camera = camera;
                tracer.still(&frame, spp)
            }
            None => tracer.frame(t, spp),
        };
        // The GPU traces a frame while a second thread finishes the one before.
        std::thread::scope(|scope| {
            let (send, traced) = sync_channel(1);
            let finisher = scope.spawn(|| finish(scene, registry, delivery, traced));
            for f in &frames {
                let traced = shoot(f / fps);
                let failed = traced.is_err();
                // A closed channel means the finisher has failed too.
                if send.send((*f, traced)).is_err() || failed {
                    break;
                }
            }
            drop(send);
            // Reached only when every frame was traced: a panic above leaves the sink unfinished.
            let sink = finisher.join().expect("the finishing thread does not panic")?;
            io(sink.finish(), out)
        })
    }

    fn sink(&self, frames: &[f64], video: impl Fn(Codec) -> std::io::Result<Encoder>) -> Result<Sink, Fail> {
        let out = &self.out;
        let wrong = |what: &str| Fail::Io(format!("{}: {what}", out.display()));
        let codec = match out.extension().and_then(|e| e.to_str()) {
            Some("mp4") if self.nvenc && nvenc() => Codec::H264Nvenc,
            Some("mp4") => {
                if self.nvenc {
                    let why = "ffmpeg found no NVENC here, so libx264 encodes on the CPU";
                    self.say(json!({"event": "notice", "message": why}), why)?;
                }
                Codec::H264
            }
            _ if self.nvenc => return Err(wrong("--nvenc makes .mp4 videos")),
            Some("mov") => Codec::ProRes4444,
            Some("png") if frames.len() == 1 => return Ok(Sink::Still(out.clone())),
            Some("png") => return Err(wrong("a .png holds one frame: pick it with --frame or --time")),
            Some(_) => return Err(wrong("a render is a .mp4, .mov or .png file, or a folder")),
            None if frames[0].fract() != 0.0 => return Err(wrong("a frame between two goes in a .png file")),
            None => {
                io(std::fs::create_dir_all(out), out)?;
                return Ok(Sink::Folder(out.clone()));
            }
        };
        Ok(Sink::Video(io(video(codec), out)?))
    }
}

/// Grades each traced frame, lays its text over it and delivers it.
fn finish(
    scene: &Resolved,
    registry: &Registry,
    mut delivery: Delivery,
    traced: Receiver<(f64, Result<Image, String>)>,
) -> Result<Sink, Fail> {
    for (f, image) in traced {
        let t = f / f64::from(scene.scene.output.fps);
        let mut image = grade(&image.map_err(Fail::Io)?, &scene.grade_at(t), f.round() as u64);
        let frame = scene.at(t);
        io(aes_render::overlay(&mut image, scene, &frame, registry), &delivery.render.out)?;
        delivery.push(f, &Shown::Traced(&image))?;
    }
    Ok(delivery.sink)
}
