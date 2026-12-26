//! `aes`: the pipeline from the command line. Diagnostics go to stdout as a JSON array
//! (exit 1); I/O failures go to stderr (exit 2).

mod asset;
mod render;

use aes_agent::{
    Blend, BlenderBpy, Brief, Budget, DslEngine, Endpoint, Engine, LlmClient, Photos, Provider, SceneBackend, Shot,
    Take, direct, distance, metrics,
};
use aes_assets::{Glb, Registry};
use aes_ir::{Diagnostic, Projection, Scene, Severity, canonical_json};
use aes_render::Gpu;
use aes_scene::Resolved;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(about = "AI-first 3D motion graphics: DSL program -> IR -> pixels")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a DSL program and print its IR as canonical JSON.
    Compile {
        program: PathBuf,
        /// A scene the program may edit with `ae.edit`: its name there, and its IR file.
        #[arg(long = "base", value_name = "NAME=IR")]
        bases: Vec<String>,
    },
    /// Check an IR file's structure.
    Validate { ir: PathBuf },
    /// Render an IR file: four draft views of the rest pose, or with --spp path-traced frames. Or
    /// draw a Keepframe `scene.json`.
    Render(render::Render),
    /// Print where every node and text is on each frame, the camera, and when clips run and
    /// markers fall, as JSON.
    Inspect(render::Shot),
    /// Print what the engine's checks find in an IR file; exits 1 on an error.
    Check {
        ir: PathBuf,
        #[command(flatten)]
        assets: Assets,
    },
    /// Fill or list an asset registry.
    #[command(subcommand)]
    Asset(asset::Cmd),
    /// Print the nodes and sections that differ between two IR files.
    Diff { before: PathBuf, after: PathBuf },
    /// Write the resolved rest pose as binary glTF: meshes, materials and the camera.
    Export {
        ir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        assets: Assets,
    },
    /// Direct a brief (a text file) with the LLM loop. Each take, best first, goes to
    /// `--out/<rank>/`: its program, IR, diagnostics, finished shot and draft views. The metrics
    /// go to stdout.
    Agent {
        brief: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// A PNG the shot should look like.
        #[arg(long)]
        reference: Option<PathBuf>,
        /// What the brief changes: a DSL program (.py), an IR file (.json), or a Blender scene
        /// (.blend), whose takes Blender renders and saves as `scene.blend`. `--out/start.json`
        /// is the scene a take's program names "start".
        #[arg(long)]
        start: Option<PathBuf>,
        /// The Blender for a .blend `--start`. The file's own scripts do not run.
        #[arg(long, default_value = "blender")]
        blender: PathBuf,
        /// LLM turns the takes may spend between them.
        #[arg(long, default_value_t = 16)]
        turns: u32,
        /// Tokens, in and out, the takes may spend between them.
        #[arg(long, default_value_t = 2_000_000)]
        tokens: u64,
        #[command(flatten)]
        llm: Llm,
        #[command(flatten)]
        assets: Assets,
    },
    /// Run the H1 evaluation: every task of a JSON task file (`eval/briefs.json`) under both
    /// conditions, the DSL and bpy for Blender, each with the same budget. Prints one report
    /// row per task and condition.
    Eval {
        tasks: PathBuf,
        /// Only the tasks with these ids, separated by commas.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Only this condition.
        #[arg(long, value_parser = ["dsl", "bpy"])]
        condition: Option<String>,
        /// Write each best take's finished pictures to `<renders>/<condition>/<task>/<camera>.png`.
        #[arg(long)]
        renders: Option<PathBuf>,
        /// Samples a pixel in `--renders`.
        #[arg(long, default_value_t = 512)]
        samples: u32,
        /// LLM turns each task and condition may spend.
        #[arg(long, default_value_t = 16)]
        turns: u32,
        /// Tokens, in and out, each task and condition may spend.
        #[arg(long, default_value_t = 2_000_000)]
        tokens: u64,
        #[command(flatten)]
        llm: Llm,
        #[command(flatten)]
        assets: Assets,
        /// The Blender the bpy condition runs. It runs what the LLM writes with your rights:
        /// give it a container or VM.
        #[arg(long, default_value = "blender")]
        blender: PathBuf,
    },
}

#[derive(clap::Args)]
struct Llm {
    /// The LLM endpoint
    #[arg(long, default_value = "anthropic",
        value_parser = PossibleValuesParser::new(Provider::names()).try_map(|s| s.parse::<Provider>()))]
    provider: Provider,
    /// The model to ask. Only `anthropic` has a default
    #[arg(long)]
    model: Option<String>,
    /// Where the API is, instead of the provider's own address
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// The environment variable that holds the API key, instead of the provider's own
    #[arg(long, value_name = "NAME")]
    api_key_env: Option<String>,
}

impl Llm {
    /// Fails before any work when the endpoint or the credential does not answer.
    fn open(self) -> Result<Box<dyn LlmClient>, Fail> {
        let Llm { provider, model, base_url, api_key_env } = self;
        let endpoint = Endpoint { provider, model, base_url, api_key_env };
        let client = endpoint.client(|k| std::env::var(k).ok()).map_err(Fail::Io)?;
        client.check().map_err(|e| Fail::Io(format!("{provider}: {e}")))?;
        Ok(client)
    }
}

#[derive(clap::Args)]
struct Assets {
    /// An asset registry. Of several, the first that has a key wins.
    #[arg(long = "assets", default_value = "assets")]
    roots: Vec<PathBuf>,
}

impl Assets {
    fn open(&self) -> Result<Registry, Fail> {
        Registry::layered(&self.roots).map_err(|e| Fail::Io(format!("{:?}: {e}", self.roots)))
    }
}

enum Fail {
    Found(Vec<Diagnostic>),
    /// Diagnostics already on stdout.
    Told,
    Io(String),
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Fail {
        Fail::Io(e.to_string())
    }
}

fn found(diagnostics: &[Diagnostic]) {
    println!("{}", serde_json::to_string(diagnostics).expect("diagnostics serialize"));
}

/// Prints `diagnostics`; an error among them fails the command.
fn verdict(diagnostics: Vec<Diagnostic>) -> Result<(), Fail> {
    found(&diagnostics);
    if diagnostics.iter().any(|d| d.severity == Severity::Error) { Err(Fail::Told) } else { Ok(()) }
}

fn read(path: &Path) -> Result<String, Fail> {
    std::fs::read_to_string(path).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))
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
    /// A bpy program every take starts from; the DSL condition edits the scene it makes
    /// (`Blend`).
    start: Option<PathBuf>,
    /// A bpy program whose scene each condition's best take is measured against.
    goal: Option<PathBuf>,
    /// Blender cameras `--renders` shows a take from, where they exist; none is the shot's.
    #[serde(default)]
    cameras: Vec<String>,
}

/// The size and cost of the finished shots the loop shows its writer.
const PHOTO: Shot = Shot { size: [768, 768], samples: 128, quick: true };

/// A bpy program that opens a .blend file.
fn opens(blend: &Path) -> Result<String, Fail> {
    let path = io(std::path::absolute(blend), blend)?;
    // JSON's string literals are Python's.
    Ok(format!("import bpy\nbpy.ops.wm.open_mainfile(filepath={}, use_scripts=False)\n", json!(path)))
}

/// The best take's finished pictures, each with its camera's name.
fn pictures(engine: &Engine, backend: &mut dyn SceneBackend, take: &Take, cameras: &[String], samples: u32) -> Photos {
    let scene = take.attempt.scene.as_ref().ok_or("the take has no scene")?;
    let scene = aes_scene::resolve(scene, &engine.assets, &mut vec![]).ok_or("the take does not resolve")?;
    let shot = Shot { size: scene.scene.output.resolution, samples, quick: false };
    let cameras: Vec<&str> = cameras.iter().map(String::as_str).collect();
    backend.photos(&take.program, &scene, (!cameras.is_empty()).then_some(&cameras), &shot).unwrap_or_else(|| {
        let image = aes_render::photo(&engine.gpu, &scene, &engine.assets, samples)?;
        Ok(vec![(scene.scene.camera.id.0.clone(), aes_render::png(&image))])
    })
}

fn read_json(path: &Path) -> Result<Value, Fail> {
    serde_json::from_str(&read(path)?).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))
}

fn read_ir(path: &Path) -> Result<Scene, Fail> {
    Scene::from_value(read_json(path)?).map_err(Fail::Found)
}

fn io<T>(r: std::io::Result<T>, what: &Path) -> Result<T, Fail> {
    r.map_err(|e| Fail::Io(format!("{}: {e}", what.display())))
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
        Cmd::Compile { program, bases } => {
            let named = |base: &String| {
                let (name, ir) = base.split_once('=').ok_or_else(|| Fail::Io(format!("{base}: not NAME=IR")))?;
                Ok((name.to_owned(), read_ir(Path::new(ir))?))
            };
            let bases = bases.iter().map(named).collect::<Result<BTreeMap<_, _>, Fail>>()?;
            match aes_dsl::compile_file(&program, &bases).map_err(Fail::Found)? {
                aes_dsl::Compiled::Scene(scene) => println!("{}", canonical_json(&scene)),
                aes_dsl::Compiled::Comp(comp) => {
                    let val = serde_json::to_value(&comp).expect("CompScene serializes");
                    aes_comp::Scene::from_value(val).map_err(Fail::Found)?;
                    println!("{}", canonical_json(&comp));
                }
            }
        }
        Cmd::Validate { ir } => {
            let file = read_json(&ir)?;
            if file.get("schema").is_some() {
                aes_comp::Scene::from_value(file).map_err(Fail::Found)?;
                verdict(vec![])?;
            } else {
                verdict(Scene::from_value(file).map_err(Fail::Found)?.validate())?;
            }
        }
        Cmd::Diff { before, after } => {
            for key in read_ir(&before)?.diff(&read_ir(&after)?).map_err(Fail::Found)? {
                println!("{key}");
            }
        }
        Cmd::Render(render) => render.run()?,
        Cmd::Inspect(shot) => println!("{}", shot.inspect()?),
        Cmd::Check { ir, assets } => {
            let (scene, registry) = (read_ir(&ir)?, assets.open()?);
            let mut found = vec![];
            if let Some(resolved) = aes_scene::resolve(&scene, &registry, &mut found) {
                found.extend(aes_check::check(&Gpu::new().map_err(Fail::Io)?, &resolved, &registry, &[]));
            }
            verdict(found)?;
        }
        Cmd::Asset(cmd) => asset::run(cmd)?,
        Cmd::Export { ir, out, assets } => {
            let mut warnings = vec![];
            let resolved = aes_scene::resolve(&read_ir(&ir)?, &assets.open()?, &mut warnings);
            let resolved = resolved.ok_or_else(|| Fail::Found(warnings.clone()))?;
            if !warnings.is_empty() {
                found(&warnings);
            }
            io(std::fs::write(&out, export(&resolved)), &out)?;
        }
        Cmd::Agent { brief, out, reference, start, blender, turns, tokens, llm, assets } => {
            let client = llm.open()?;
            let reference = reference.map(|p| io(std::fs::read(&p), &p)).transpose()?;
            let mut brief = Brief { text: read(&brief)?, reference, predicates: vec![], start: None };
            let mut engine = Engine { gpu: Gpu::new().map_err(Fail::Io)?, assets: assets.open()?, photo: PHOTO };
            let (mut dsl, mut bpy, mut blend) = (DslEngine::default(), None, None);
            if let Some(start) = &start {
                let program = match start.extension().and_then(|e| e.to_str()) {
                    Some("py") => read(start)?,
                    Some("json") => {
                        let (editing, program) = DslEngine::editing(read_ir(start)?);
                        dsl = editing;
                        program
                    }
                    Some("blend") => {
                        let bpy = bpy.insert(io(BlenderBpy::spawn(&blender), &blender)?);
                        let mut found = vec![];
                        let opened = Blend::open(bpy, &opens(start)?, &mut engine.assets, &mut found);
                        let (opened, program) = opened.ok_or(Fail::Found(found))?;
                        blend = Some(opened);
                        program
                    }
                    _ => return Err(Fail::Io(format!("{}: a start is a .py, .json or .blend", start.display()))),
                };
                brief.start = Some(program);
            }
            let bases = blend.as_ref().map_or(&dsl, |b| &b.dsl).bases.values();
            for base in bases {
                io(std::fs::create_dir_all(&out), &out)?;
                let path = out.join("start.json");
                io(std::fs::write(&path, canonical_json(base)), &path)?;
            }
            let backend: &mut dyn SceneBackend = match &mut blend {
                Some(blend) => blend,
                None => &mut dsl,
            };
            let mut budget = Budget { turns, tokens };
            let takes = direct(client.as_ref(), client.as_ref(), backend, &mut engine, &brief, &mut budget);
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
                files.extend(take.attempt.photo.iter().map(|png| ("photo.png".into(), png.clone())));
                for (name, bytes) in files {
                    let path = dir.join(name);
                    io(std::fs::write(&path, bytes), &path)?;
                }
                let resolve = |s| aes_scene::resolve(s, &engine.assets, &mut vec![]);
                if let (Some(blend), Some(scene)) = (&mut blend, take.attempt.scene.as_ref().and_then(resolve)) {
                    blend.save(&scene, &dir.join("scene.blend")).map_err(Fail::Io)?;
                }
            }
            let m = metrics(&takes);
            let best = m.best.map(|c| json!({"errors": c.errors, "warnings": c.warnings}));
            println!("{}", json!({"best": best, "clean_takes": m.clean_takes, "turns": m.turns, "tokens": m.tokens}));
        }
        Cmd::Eval { tasks: file, only, condition, renders, samples, turns, tokens, llm, assets, blender } => {
            let mut tasks: Vec<Task> =
                serde_json::from_str(&read(&file)?).map_err(|e| Fail::Io(format!("{}: {e}", file.display())))?;
            if let Some(id) = only.iter().find(|id| tasks.iter().all(|t| t.id != **id)) {
                return Err(Fail::Io(format!("{}: no task `{id}`", file.display())));
            }
            tasks.retain(|t| only.is_empty() || only.contains(&t.id));
            let client = llm.open()?;
            let dir = file.parent().unwrap_or(Path::new("."));
            let mut engine = Engine { gpu: Gpu::new().map_err(Fail::Io)?, assets: assets.open()?, photo: PHOTO };
            let mut bpy = io(BlenderBpy::spawn(&blender), &blender)?;
            for task in tasks {
                let text = |p: &Option<PathBuf>| p.as_ref().map(|p| read(&dir.join(p))).transpose();
                let (start, goal) = (text(&task.start)?, text(&task.goal)?);
                // Start and goal scenes come out of Blender like every bpy take. A task whose
                // scenes do not is skipped with what was found.
                let mut found = vec![];
                let mut scene = |program: &String| bpy.scene(program, &mut engine.assets, &mut found);
                let goal = goal.as_ref().map(&mut scene);
                if let Some(None) = goal {
                    println!("{}", json!({"task": task.id, "skipped": found}));
                    continue;
                }
                let goal = goal.flatten().and_then(|g| aes_scene::resolve(&g, &engine.assets, &mut vec![]));
                let reference = task.reference.map(|p| io(std::fs::read(dir.join(&p)), &p)).transpose()?;
                let run = |name: &str, backend: &mut dyn SceneBackend, engine: &mut Engine, start: Option<String>| {
                    let brief = Brief {
                        text: task.text.clone(),
                        reference: reference.clone(),
                        predicates: task.predicates.clone(),
                        start,
                    };
                    let budget = &mut Budget { turns, tokens };
                    let takes = direct(client.as_ref(), client.as_ref(), backend, engine, &brief, budget);
                    let m = metrics(&takes);
                    let best = takes.first().and_then(|t| t.attempt.scene.as_ref());
                    let reached = goal
                        .as_ref()
                        .zip(best.and_then(|best| aes_scene::resolve(best, &engine.assets, &mut vec![])))
                        .map(|(goal, best)| distance(&best, goal))
                        .map(|d| json!({"nodes": d.nodes, "camera": d.camera, "view": d.view, "exposure": d.exposure, "direction": d.direction}));
                    let counts = m.best.map(|c| json!({"errors": c.errors, "warnings": c.warnings}));
                    let mut row = json!({"task": task.id, "condition": name, "best": counts,
                        "clean_takes": m.clean_takes, "turns": m.turns, "tokens": m.tokens, "goal": reached});
                    if let (Some(to), Some(take)) = (&renders, takes.first()) {
                        let to = to.join(name).join(&task.id);
                        io(std::fs::create_dir_all(&to), &to)?;
                        match pictures(engine, backend, take, &task.cameras, samples) {
                            Ok(made) => {
                                for (camera, png) in made {
                                    let path = to.join(format!("{camera}.png"));
                                    io(std::fs::write(&path, png), &path)?;
                                }
                            }
                            Err(e) => row["renders"] = json!(e),
                        }
                        let path = to.join("program.py");
                        io(std::fs::write(&path, &take.program), &path)?;
                    }
                    println!("{row}");
                    Ok::<(), Fail>(())
                };
                let wanted = |name: &str| condition.as_ref().is_none_or(|c| c == name);
                if wanted("dsl") {
                    match &start {
                        None => run("dsl", &mut DslEngine::default(), &mut engine, None)?,
                        Some(start) => match Blend::open(&mut bpy, start, &mut engine.assets, &mut found) {
                            Some((mut blend, begin)) => run("dsl", &mut blend, &mut engine, Some(begin))?,
                            None => {
                                println!("{}", json!({"task": task.id, "skipped": found}));
                                continue;
                            }
                        },
                    }
                }
                if wanted("bpy") {
                    run("bpy", &mut bpy, &mut engine, start.clone())?;
                }
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse().cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Found(diagnostics)) => {
            found(&diagnostics);
            ExitCode::from(1)
        }
        Err(Fail::Told) => ExitCode::from(1),
        Err(Fail::Io(e)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
