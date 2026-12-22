//! `aes`: the pipeline from the command line. Diagnostics go to stdout as a JSON array
//! (exit 1); I/O failures go to stderr (exit 2).

use aes_agent::{Anthropic, BlenderBpy, Brief, Budget, DslEngine, Engine, SceneBackend, direct, distance, metrics};
use aes_assets::{Glb, Registry};
use aes_ir::{Diagnostic, Projection, Scene, Severity, canonical_json};
use aes_media::{Codec, Encoder, Image};
use aes_render::{Gpu, Tracer, grade};
use aes_scene::Resolved;
use clap::{Parser, Subcommand};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, sync_channel};

#[derive(Parser)]
#[command(about = "AI-first 3D motion graphics: DSL program -> IR -> pixels")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a DSL program and print its IR as canonical JSON.
    Compile { program: PathBuf },
    /// Check an IR file's structure.
    Validate { ir: PathBuf },
    /// Render an IR file: the four draft views of the rest pose as PNGs into the `--out`
    /// directory, or with --spp a production video (`.mp4` is H.264, `.mov` ProRes 4444).
    Render {
        ir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        spp: Option<u32>,
        /// The asset registry.
        #[arg(long, default_value = "assets")]
        assets: PathBuf,
    },
    /// Print the nodes and sections that differ between two IR files.
    Diff { before: PathBuf, after: PathBuf },
    /// Write the resolved rest pose as binary glTF: meshes, materials and the camera.
    Export {
        ir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// The asset registry.
        #[arg(long, default_value = "assets")]
        assets: PathBuf,
    },
    /// Direct a brief (a text file) with the LLM loop on Claude (`ant auth login` or
    /// `ANTHROPIC_API_KEY`). Each take, best first, goes to `--out/<rank>/`: its program,
    /// IR, diagnostics and draft views. The metrics go to stdout.
    Agent {
        brief: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// LLM turns the takes may spend between them.
        #[arg(long, default_value_t = 16)]
        turns: u32,
        /// Tokens, in and out, the takes may spend between them.
        #[arg(long, default_value_t = 2_000_000)]
        tokens: u64,
        /// The asset registry.
        #[arg(long, default_value = "assets")]
        assets: PathBuf,
    },
    /// Run the H1 evaluation: every task of a JSON task file (`eval/briefs.json`) under both
    /// conditions, the DSL and bpy for Blender, each with the same budget. Prints one report
    /// row per task and condition.
    Eval {
        tasks: PathBuf,
        /// LLM turns each task and condition may spend.
        #[arg(long, default_value_t = 16)]
        turns: u32,
        /// Tokens, in and out, each task and condition may spend.
        #[arg(long, default_value_t = 2_000_000)]
        tokens: u64,
        /// The asset registry.
        #[arg(long, default_value = "assets")]
        assets: PathBuf,
        /// The Blender the bpy condition runs. It runs what the LLM writes with your rights:
        /// give it a container or VM.
        #[arg(long, default_value = "blender")]
        blender: PathBuf,
    },
}

enum Fail {
    Found(Vec<Diagnostic>),
    Io(String),
}

fn read(path: &Path) -> Result<String, Fail> {
    std::fs::read_to_string(path).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))
}

/// Fails before any work when the credential is missing or no longer works.
fn claude() -> Result<Anthropic, Fail> {
    let claude = Anthropic::from_env().map_err(Fail::Io)?;
    claude.check().map_err(|e| Fail::Io(format!("Claude API: {e}")))?;
    Ok(claude)
}

/// One entry of an `aes eval` task file. Paths are relative to the file.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    id: String,
    text: String,
    #[serde(default)]
    predicates: Vec<aes_check::Predicate>,
    /// A PNG the shot should match.
    reference: Option<PathBuf>,
    /// A bpy program every take starts from; the DSL condition gets its scene as the program
    /// `aes_dsl::emit::emit` writes.
    start: Option<PathBuf>,
    /// A bpy program whose scene each condition's best take is measured against.
    goal: Option<PathBuf>,
}

fn read_ir(path: &Path) -> Result<Scene, Fail> {
    let value = serde_json::from_str(&read(path)?).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))?;
    Scene::from_value(value).map_err(Fail::Found)
}

fn io<T>(r: std::io::Result<T>, what: &Path) -> Result<T, Fail> {
    r.map_err(|e| Fail::Io(format!("{}: {e}", what.display())))
}

/// The scene resolved against the registry at `assets`; its warnings are printed.
fn resolve(ir: &Path, assets: &Path) -> Result<(Resolved, Registry), Fail> {
    let scene = read_ir(ir)?;
    let registry = io(Registry::open(assets), assets)?;
    let mut found = vec![];
    let resolved = aes_scene::resolve(&scene, &registry, &mut found).ok_or_else(|| Fail::Found(found.clone()))?;
    if !found.is_empty() {
        println!("{}", serde_json::to_string(&found).expect("diagnostics serialize"));
    }
    Ok((resolved, registry))
}

fn render(scene: &Resolved, registry: &Registry, out: &Path, spp: Option<u32>) -> Result<(), Fail> {
    let gpu = Gpu::new().map_err(Fail::Io)?;
    let Some(spp) = spp else {
        io(std::fs::create_dir_all(out), out)?;
        for (view, image) in io(aes_render::drafts(&gpu, scene, registry), out)? {
            let path = out.join(format!("{view:?}.png").to_lowercase());
            io(std::fs::write(&path, aes_render::png(&image)), &path)?;
        }
        return Ok(());
    };
    let codec = match out.extension().and_then(|e| e.to_str()) {
        Some("mp4") => Codec::H264,
        Some("mov") => Codec::ProRes4444,
        _ => return Err(Fail::Io(format!("{}: a video ends in .mp4 or .mov", out.display()))),
    };
    let output = &scene.scene.output;
    let frames = ((scene.duration * f64::from(output.fps)).ceil() as u64).max(1);
    let tracer = Tracer::new(&gpu, scene, registry).map_err(Fail::Io)?;
    let mut encoder = io(Encoder::start(out, codec, output.fps, output.resolution), out)?;
    let time = |i: u64| i as f64 / f64::from(output.fps);
    let finish = |traced: Receiver<(u64, Image)>| {
        for (i, image) in traced {
            let mut image = grade(&image, &scene.scene.look.grade, i);
            io(aes_render::overlay(&mut image, scene, &scene.at(time(i)), registry), out)?;
            io(encoder.push(&image), out)?;
            eprintln!("frame {}/{frames}", i + 1);
        }
        io(encoder.finish(), out)
    };
    // The GPU traces a frame while a second thread finishes the one before.
    std::thread::scope(|scope| {
        let (send, traced) = sync_channel(1);
        let finisher = scope.spawn(move || finish(traced));
        let mut failed = None;
        for i in 0..frames {
            match tracer.frame(time(i), spp) {
                // A closed channel: the finisher failed, and says why below.
                Ok(image) => {
                    if send.send((i, image)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(Fail::Io(e));
                    break;
                }
            }
        }
        drop(send);
        let finished = finisher.join().expect("the finishing thread does not panic");
        failed.map_or(finished, Err)
    })
}

/// The rest pose: a node a mesh with its materials, and the camera (looking down its -Z).
// ponytail: no lights, motion or text; KHR_lights_punctual has no area lights.
fn export(scene: &Resolved) -> Vec<u8> {
    let mut glb = Glb::default();
    let frame = scene.rest_frame();
    let mut roots = vec![];
    for (id, (pose, _)) in &frame.nodes {
        let shape = &scene.shapes[id];
        if shape.mesh.triangles.is_empty() {
            continue;
        }
        let materials: Vec<usize> = shape.materials.iter().map(|m| glb.material(m)).collect();
        let mesh = glb.mesh(&shape.mesh, Some(&materials));
        let node = json!({
            "name": id.0, "mesh": mesh,
            "translation": pose.translation, "rotation": pose.rotation, "scale": [pose.scale, pose.scale, pose.scale],
        });
        roots.push(glb.push("nodes", node));
    }
    let cam = &frame.camera;
    let [w, h] = cam.half(scene.scene.output.resolution);
    let camera = match cam.projection {
        Projection::Perspective => {
            json!({"type": "perspective", "perspective": {"yfov": 2.0 * h.atan(), "aspectRatio": w / h, "znear": 0.01}})
        }
        Projection::Orthographic { .. } => {
            json!({"type": "orthographic", "orthographic": {"xmag": w, "ymag": h, "znear": 0.01, "zfar": 10_000.0}})
        }
    };
    let camera = glb.push("cameras", camera);
    let (r, u, f) = cam.basis();
    let rotation = aes_geom::from_axes(r, u, aes_geom::scale(f, -1.0));
    let node = json!({"name": scene.scene.camera.id.0, "camera": camera, "translation": cam.eye, "rotation": rotation});
    roots.push(glb.push("nodes", node));
    glb.push("scenes", json!({"nodes": roots}));
    glb.finish()
}

fn run(cmd: Cmd) -> Result<(), Fail> {
    match cmd {
        Cmd::Compile { program } => {
            let scene = aes_dsl::compile(&read(&program)?).map_err(Fail::Found)?;
            println!("{}", canonical_json(&scene));
        }
        Cmd::Validate { ir } => {
            let found = read_ir(&ir)?.validate();
            if found.iter().any(|d| d.severity == Severity::Error) {
                return Err(Fail::Found(found));
            }
            println!("{}", serde_json::to_string(&found).expect("diagnostics serialize"));
        }
        Cmd::Diff { before, after } => {
            for key in read_ir(&before)?.diff(&read_ir(&after)?).map_err(Fail::Found)? {
                println!("{key}");
            }
        }
        Cmd::Render { ir, out, spp, assets } => {
            let (scene, registry) = resolve(&ir, &assets)?;
            render(&scene, &registry, &out, spp)?;
        }
        Cmd::Export { ir, out, assets } => {
            let (scene, _) = resolve(&ir, &assets)?;
            io(std::fs::write(&out, export(&scene)), &out)?;
        }
        Cmd::Agent { brief, out, turns, tokens, assets } => {
            let claude = claude()?;
            let brief = Brief { text: read(&brief)?, reference: None, predicates: vec![], start: None };
            let mut engine =
                Engine { gpu: Gpu::new().map_err(Fail::Io)?, assets: io(Registry::open(&assets), &assets)? };
            let mut budget = Budget { turns, tokens };
            let takes = direct(&claude, &claude, &mut DslEngine, &mut engine, &brief, &mut budget);
            for (rank, take) in takes.iter().enumerate() {
                let dir = out.join((rank + 1).to_string());
                io(std::fs::create_dir_all(&dir), &dir)?;
                let mut files = vec![
                    ("program.py".to_owned(), take.program.clone().into_bytes()),
                    (
                        "diagnostics.json".into(),
                        serde_json::to_vec(&take.attempt.diagnostics).expect("diagnostics serialize"),
                    ),
                ];
                files.extend(take.attempt.scene.iter().map(|s| ("scene.json".into(), canonical_json(s).into_bytes())));
                files.extend(
                    take.attempt.views.iter().map(|(v, png)| (format!("{v:?}.png").to_lowercase(), png.clone())),
                );
                for (name, bytes) in files {
                    let path = dir.join(name);
                    io(std::fs::write(&path, bytes), &path)?;
                }
            }
            let m = metrics(&takes);
            let best = m.best.map(|c| json!({"errors": c.errors, "warnings": c.warnings}));
            println!("{}", json!({"best": best, "clean_takes": m.clean_takes, "turns": m.turns, "tokens": m.tokens}));
        }
        Cmd::Eval { tasks: file, turns, tokens, assets, blender } => {
            let tasks: Vec<Task> =
                serde_json::from_str(&read(&file)?).map_err(|e| Fail::Io(format!("{}: {e}", file.display())))?;
            let claude = claude()?;
            let dir = file.parent().unwrap_or(Path::new("."));
            let mut engine =
                Engine { gpu: Gpu::new().map_err(Fail::Io)?, assets: io(Registry::open(&assets), &assets)? };
            let mut bpy = io(BlenderBpy::spawn(&blender), &blender)?;
            for task in tasks {
                let text = |p: &Option<PathBuf>| p.as_ref().map(|p| read(&dir.join(p))).transpose();
                let (start, goal) = (text(&task.start)?, text(&task.goal)?);
                // Start and goal scenes come out of Blender like every bpy take. A task whose
                // scenes do not, or whose start the DSL cannot take back (too large, most
                // often), is skipped with what was found.
                let mut scene = |program: &String| {
                    let mut found = vec![];
                    bpy.scene(program, &mut engine.assets, &mut found).ok_or(found)
                };
                let scenes = start.as_ref().map(&mut scene).transpose().and_then(|s| {
                    let dsl = s.map(|s| aes_dsl::emit::emit(&s));
                    if let Some(program) = &dsl {
                        aes_dsl::compile(program)?;
                    }
                    Ok((dsl, goal.as_ref().map(&mut scene).transpose()?))
                });
                let (dsl_start, goal) = match scenes {
                    Ok(scenes) => scenes,
                    Err(found) => {
                        println!("{}", json!({"task": task.id, "skipped": found}));
                        continue;
                    }
                };
                let goal = goal.map(|g| aes_scene::resolve(&g, &engine.assets, &mut vec![]));
                let reference = task.reference.map(|p| io(std::fs::read(dir.join(&p)), &p)).transpose()?;
                let conditions: [(&str, &mut dyn SceneBackend, Option<String>); 2] =
                    [("dsl", &mut DslEngine, dsl_start), ("bpy", &mut bpy, start)];
                for (condition, backend, start) in conditions {
                    let brief = Brief {
                        text: task.text.clone(),
                        reference: reference.clone(),
                        predicates: task.predicates.clone(),
                        start,
                    };
                    let takes = direct(&claude, &claude, backend, &mut engine, &brief, &mut Budget { turns, tokens });
                    let m = metrics(&takes);
                    let best = takes.first().and_then(|t| t.attempt.scene.as_ref());
                    let reached = match (&goal, best) {
                        (Some(Some(goal)), Some(best)) => aes_scene::resolve(best, &engine.assets, &mut vec![])
                            .map(|best| distance(&best, goal))
                            .map(|d| json!({"nodes": d.nodes, "camera": d.camera, "view": d.view, "exposure": d.exposure, "direction": d.direction})),
                        _ => None,
                    };
                    let best = m.best.map(|c| json!({"errors": c.errors, "warnings": c.warnings}));
                    println!(
                        "{}",
                        json!({"task": task.id, "condition": condition, "best": best, "clean_takes": m.clean_takes,
                            "turns": m.turns, "tokens": m.tokens, "goal": reached})
                    );
                }
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse().cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Found(found)) => {
            println!("{}", serde_json::to_string(&found).expect("diagnostics serialize"));
            ExitCode::from(1)
        }
        Err(Fail::Io(e)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
