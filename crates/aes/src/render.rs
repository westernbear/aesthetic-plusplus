//! `aes render` and `aes inspect`: a scene's frames as files, and as numbers.

use crate::{Assets, Fail, found, io, read_ir};
use aes_assets::Registry;
use aes_ir::{Diagnostic, RevealUnit};
use aes_media::{Codec, Encoder, Image, nvenc};
use aes_render::{Gpu, Tracer, grade};
use aes_scene::Resolved;
use serde_json::{Map, Value, json};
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
    /// Path trace with this many samples a pixel.
    #[arg(long)]
    spp: Option<u32>,
    /// Encode `.mp4` on an NVIDIA GPU, or on the CPU where there is none.
    #[arg(long)]
    nvenc: bool,
    /// Print what happens as one JSON object a line.
    #[arg(long)]
    json: bool,
}

fn size(s: &str) -> Result<[u32; 2], String> {
    let sides = s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
    sides.ok_or_else(|| "a size is WIDTHxHEIGHT, such as 640x360".into())
}

fn range(s: &str) -> Result<Range<u64>, String> {
    let ends = s.split_once("..").and_then(|(a, b)| Some(a.parse().ok()?..b.parse().ok()?));
    ends.ok_or_else(|| "frames are A..B, such as 0..24".into())
}

fn frame_count(scene: &Resolved) -> u64 {
    ((scene.duration * f64::from(scene.scene.output.fps)).ceil() as u64).max(1)
}

impl Pick {
    /// Frame numbers, whole but for a single one asked for by --frame or --time.
    fn of(&self, scene: &Resolved) -> Result<Vec<f64>, Fail> {
        let total = frame_count(scene);
        let outside = || Fail::Io(format!("the scene has frames 0..{total}"));
        if let Some(f) = self.frame.or(self.time.map(|t| t * f64::from(scene.scene.output.fps))) {
            return if (0.0..=total as f64).contains(&f) { Ok(vec![f]) } else { Err(outside()) };
        }
        let picked = self.frames.clone().unwrap_or(0..total);
        if picked.is_empty() || picked.end > total {
            return Err(outside());
        }
        Ok(picked.map(|i| i as f64).collect())
    }
}

/// `2`, or `2.5` between frames.
fn number(frame: f64) -> Value {
    if frame.fract() == 0.0 { json!(frame as u64) } else { json!(frame) }
}

impl Shot {
    /// The scene, its registry and what was found on the way, all of it warnings.
    fn load(&self) -> Result<(Resolved, Registry, Vec<Diagnostic>), Fail> {
        let mut scene = read_ir(&self.ir)?;
        scene.output.resolution = self.size.unwrap_or(scene.output.resolution);
        let registry = self.assets.open()?;
        let mut found = vec![];
        match aes_scene::resolve(&scene, &registry, &mut found) {
            Some(resolved) => Ok((resolved, registry, found)),
            None => Err(Fail::Found(found)),
        }
    }

    /// Where everything is on each frame, in pixels from the top left corner.
    pub fn inspect(&self) -> Result<Value, Fail> {
        let (scene, registry, found) = self.load()?;
        let output = &scene.scene.output;
        let [w, h] = output.resolution.map(f64::from);
        let round = |b: [f64; 4]| b.map(|c| (c * 100.0).round() / 100.0);
        // Text does not move, so one layout serves every frame.
        let mut texts = vec![];
        for o in &scene.scene.overlays {
            let laid = aes_media::layout(o, RevealUnit::Line, &registry, output.resolution);
            let [x, y, w, h] = io(laid, &self.ir)?.bounds.map(f64::from);
            texts.push((&o.id, round([x, y, x + w, y + h])));
        }
        let mut at = vec![];
        for f in self.pick.of(&scene)? {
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
            "fps": output.fps, "size": output.resolution, "frames": frame_count(&scene), "duration": scene.duration,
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

impl Sink {
    fn push(&mut self, frame: f64, image: &Image) -> std::io::Result<()> {
        match self {
            Sink::Video(encoder) => encoder.push(image),
            Sink::Still(path) => write_whole(path, &aes_render::png(image)),
            Sink::Folder(dir) => write_whole(&dir.join(format!("f_{frame:05}.png")), &aes_render::png(image)),
        }
    }

    fn finish(self) -> std::io::Result<()> {
        if let Sink::Video(encoder) = self { encoder.finish() } else { Ok(()) }
    }
}

/// Writes under another name first, so a file under its own is whole.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_added_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(part, path)
}

impl Render {
    pub fn run(self) -> Result<(), Fail> {
        match self.shot.load() {
            Ok((scene, registry, warnings)) => {
                if !warnings.is_empty() {
                    self.say_found(&warnings);
                }
                self.render(&scene, &registry)?;
                self.say(json!({"event": "done", "out": self.out}), "done");
                Ok(())
            }
            Err(Fail::Found(errors)) => {
                self.say_found(&errors);
                Err(Fail::Told)
            }
            Err(e) => Err(e),
        }
    }

    fn say_found(&self, diagnostics: &[Diagnostic]) {
        if self.json {
            println!("{}", json!({"event": "diagnostics", "diagnostics": diagnostics}));
        } else {
            found(diagnostics);
        }
    }

    /// To a program on stdout, or in `words` to a person on stderr.
    fn say(&self, event: Value, words: &str) {
        if self.json { println!("{event}") } else { eprintln!("{words}") }
    }

    fn render(&self, scene: &Resolved, registry: &Registry) -> Result<(), Fail> {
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
        let frames = self.shot.pick.of(scene)?;
        let sink = self.sink(scene, &frames)?;
        let gpu = Gpu::new().map_err(Fail::Io)?;
        let tracer = Tracer::new(&gpu, scene, registry).map_err(Fail::Io)?;
        // The GPU traces a frame while a second thread finishes the one before.
        std::thread::scope(|scope| {
            let (send, traced) = sync_channel(1);
            let finisher = scope.spawn(|| self.finish(scene, registry, sink, traced, frames.len()));
            for f in &frames {
                let traced = tracer.frame(f / f64::from(scene.scene.output.fps), spp);
                let failed = traced.is_err();
                // A closed channel means the finisher has failed too.
                if send.send((*f, traced)).is_err() || failed {
                    break;
                }
            }
            drop(send);
            finisher.join().expect("the finishing thread does not panic")
        })
    }

    fn sink(&self, scene: &Resolved, frames: &[f64]) -> Result<Sink, Fail> {
        let out = &self.out;
        let wrong = |what: &str| Fail::Io(format!("{}: {what}", out.display()));
        let codec = match out.extension().and_then(|e| e.to_str()) {
            Some("mp4") if self.nvenc && nvenc() => Codec::H264Nvenc,
            Some("mp4") => {
                if self.nvenc {
                    let why = "ffmpeg found no NVENC here, so libx264 encodes on the CPU";
                    self.say(json!({"event": "notice", "message": why}), why);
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
        let output = &scene.scene.output;
        Ok(Sink::Video(io(Encoder::start(out, codec, output.fps, output.resolution), out)?))
    }

    fn finish(
        &self,
        scene: &Resolved,
        registry: &Registry,
        mut sink: Sink,
        traced: Receiver<(f64, Result<Image, String>)>,
        total: usize,
    ) -> Result<(), Fail> {
        let mut last = Instant::now();
        for (done, (f, image)) in traced.into_iter().enumerate() {
            let mut image = grade(&image.map_err(Fail::Io)?, &scene.scene.look.grade, f.round() as u64);
            let frame = scene.at(f / f64::from(scene.scene.output.fps));
            io(aes_render::overlay(&mut image, scene, &frame, registry), &self.out)?;
            io(sink.push(f, &image), &self.out)?;
            let ms = last.elapsed().as_secs_f64() * 1000.0;
            last = Instant::now();
            let (done, frame) = (done + 1, number(f));
            let event = json!({"event": "frame", "frame": frame, "done": done, "total": total, "ms": ms});
            self.say(event, &format!("frame {done}/{total}"));
        }
        io(sink.finish(), &self.out)
    }
}
