//! The H1 baseline: LLM-written bpy run in a resident Blender, its scene brought into the IR.

use crate::{APPROXIMATED, BPY_ERROR, Brief, Photos, SceneBackend, Shot};
use aes_assets::{Asset, BlendShape, Kind, License, Registry, TriMesh};
use aes_geom::{add, conj, cross, dot, from_axes, length, mul, normalize, rotate, scale, sub, to_euler};
use aes_ir::{
    Angle, Camera, Clip, Curve, Diagnostic, Driver, Duration, Environment, FactorKey, Field, Grade, IR_VERSION, Length,
    Light, LightKind, Look, Material, MeshKey, Morph, NEUTRAL_KELVIN, Node, NodeId, NodeKind, Output, Placement,
    PositionKey, Projection, Provenance, Rgb, RotationKey, SENSOR, Scene, Sky, Tonemap, VaryParam, Varying,
};
use aes_scene::{CameraPose, Resolved};
use gltf::animation::util::ReadOutputs;
use gltf::animation::{Interpolation, Property};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, TAU};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};

/// The H1 baseline: a resident Blender process running LLM-written bpy. Each program starts
/// from an empty factory scene (`read_factory_settings(use_empty=True)`), so nothing
/// carries over between attempts. Its scene comes back as glTF and is imported into the IR,
/// so everything after `scene` is the same for both conditions.
///
/// The programs run with the user's rights; give Blender a container or VM of its own.
pub struct BlenderBpy {
    child: Child,
    stdin: ChildStdin,
    /// Reply lines, read off Blender's stdout.
    replies: Receiver<String>,
    blender: PathBuf,
    /// Where each program's glTF, sidecar and pictures go.
    pub(crate) dir: PathBuf,
    /// What each id is in Blender, from the last import.
    pub(crate) sources: Sources,
}

/// What each imported id is in Blender.
pub type Sources = BTreeMap<NodeId, Source>;

/// The Blender object an id came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    /// Which of the object's primitives, one for each material it wears; None is the object.
    pub part: Option<usize>,
    pub material: Option<String>,
}

/// The server and what it imports. One JSON request per stdin line, one JSON reply line on
/// stdout; Blender's own output goes to stderr.
const SERVER: [(&str, &str); 3] = [
    ("server.py", include_str!("../blender/server.py")),
    ("patch.py", include_str!("../blender/patch.py")),
    ("shaders.py", include_str!("../blender/shaders.py")),
];
/// How long one program may run before Blender is restarted.
const PROGRAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

impl BlenderBpy {
    /// Starts `blender` in the background, ready to run programs.
    pub fn spawn(blender: &Path) -> io::Result<Self> {
        // Programs come from an LLM: Blender gets none of this process's environment, its API
        // keys included, past what it needs to start.
        // ponytail: not a sandbox; files and the network stay reachable, so run in a container or VM.
        let mut command = Command::new(blender);
        command.env_clear();
        for key in ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "LANG", "SYSTEMROOT", "USERPROFILE"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        // A new folder only this user can enter, under a name no one can guess: Blender never
        // writes through a folder or a link someone else made.
        let name = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), std::process::id());
        let dir = std::env::temp_dir().join(format!("aes-bpy-{name:016x}"));
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&dir)?;
        // Windows keeps each user's temporary folder to that user.
        #[cfg(not(unix))]
        std::fs::create_dir(&dir)?;
        for (file, text) in SERVER {
            std::fs::write(dir.join(file), text)?;
        }
        let mut child = command
            .args(["--background", "--factory-startup", "--python-exit-code", "1", "--python"])
            .arg(dir.join(SERVER[0].0))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (stdin, stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        let (tx, replies) = mpsc::channel();
        // Only replies reach stdout: the server sends Blender's own output to stderr.
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, stdin, replies, blender: blender.to_owned(), dir, sources: BTreeMap::new() })
    }

    /// The scene `program` makes as Cycles renders it, changed by `patch` (`blend::patch`): from
    /// the scene's camera, or from each of `cameras` that it has. Pictures are PNGs, each with
    /// its camera's name.
    pub(crate) fn render(
        &mut self,
        program: &str,
        patch: Option<&Value>,
        cameras: Option<&[&str]>,
        shot: &Shot,
    ) -> Photos {
        let request = json!({
            "program": program, "patch": patch, "cameras": cameras, "dir": self.dir,
            "size": shot.size, "samples": shot.samples, "quick": shot.quick,
        });
        let reply = self.done(&request)?;
        let made: Vec<(String, PathBuf)> =
            serde_json::from_value(reply["made"].clone()).map_err(|e| format!("unreadable reply from Blender: {e}"))?;
        made.into_iter()
            .map(|(name, path)| Ok((name, std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?)))
            .collect()
    }

    /// Writes the scene `program` makes, changed by `patch`, as a .blend file.
    pub(crate) fn save(&mut self, program: &str, patch: &Value, to: &Path) -> Result<(), String> {
        let to = std::path::absolute(to).map_err(|e| format!("{}: {e}", to.display()))?;
        self.done(&json!({"program": program, "patch": patch, "save": to})).map(drop)
    }

    fn done(&mut self, request: &Value) -> Result<Value, String> {
        let reply = self.ask(request)?;
        match reply["error"].as_str() {
            Some(e) => Err(e.to_owned()),
            None => Ok(reply),
        }
    }

    /// The server's reply to `request`. A Blender that exits or overruns is started again.
    fn ask(&mut self, request: &Value) -> Result<Value, String> {
        let sent = writeln!(self.stdin, "{request}").and_then(|()| self.stdin.flush());
        let reply = match sent {
            Ok(()) => self.replies.recv_timeout(PROGRAM_TIMEOUT),
            Err(_) => Err(RecvTimeoutError::Disconnected),
        };
        let lost = match reply {
            Ok(r) => return serde_json::from_str(&r).map_err(|e| format!("unreadable reply from Blender: {e}")),
            Err(RecvTimeoutError::Timeout) => format!("the program ran past {} s", PROGRAM_TIMEOUT.as_secs()),
            Err(RecvTimeoutError::Disconnected) => "Blender exited".to_owned(),
        };
        let _ = self.child.kill();
        let _ = self.child.wait();
        match BlenderBpy::spawn(&self.blender) {
            Ok(fresh) => {
                *self = fresh;
                Err(format!("{lost}; Blender was restarted"))
            }
            Err(e) => Err(format!("{lost}, and Blender could not be restarted: {e}")),
        }
    }
}

impl Drop for BlenderBpy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const BPY_REFERENCE: &str = "Write a Blender 4.2 Python program (bpy). It runs top to bottom in an empty \
scene, as after `bpy.ops.wm.read_factory_settings(use_empty=True)`: no objects, camera, lights or world. \
The scene is read back through glTF:
- Objects by name. A name becomes the object's id: lowercased, every other character `_`. Name what the \
brief names after it.
- `bpy.context.scene.camera` must be set; it is the shot.
- Meters, Z up. The shot is the scene's frame range at `render.fps`, at `render.resolution_x` by \
`resolution_y`. Animate object location, rotation and scale with keyframes. The last frame is the rest \
pose the checks judge.
- Materials: Principled BSDF inputs.
- Sun, area, point and spot lights, with energy and color.
- The world: one Background node's color and strength, and whether it gives light or is only seen \
(`cycles_visibility`).
- `view_settings.exposure`, the AgX (look None or Punchy), Filmic or Standard view, and `camera.data.dof` \
with `aperture_fstop`.
Approximated on the way:";

impl SceneBackend for BlenderBpy {
    /// The bpy reference, the empty start scene, and `BPY_LOSSES`; the same for every brief.
    fn language(&self, _: &Brief) -> String {
        BPY_LOSSES.iter().fold(BPY_REFERENCE.to_owned(), |out, (key, text)| format!("{out}\n- {key}: {text}"))
    }

    fn scene(&mut self, program: &str, assets: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene> {
        self.sources.clear();
        let fail = |out: &mut Vec<Diagnostic>, message: String, line: Option<u32>| {
            out.push(Diagnostic { line, ..Diagnostic::new(&BPY_ERROR, None, message) });
        };
        let (gltf, sidecar) = (self.dir.join("scene.glb"), self.dir.join("sidecar.json"));
        let reply = match self.ask(&json!({"program": program, "gltf": gltf, "sidecar": sidecar})) {
            Ok(reply) => reply,
            Err(e) => {
                fail(out, e, None);
                return None;
            }
        };
        if let Some(e) = reply["error"].as_str() {
            fail(out, e.to_owned(), reply["line"].as_u64().and_then(|l| u32::try_from(l).ok()));
            return None;
        }
        let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
        let (gltf, sidecar) = match (read(&gltf), read(&sidecar)) {
            (Ok(g), Ok(s)) => (g, s),
            (Err(e), _) | (_, Err(e)) => {
                fail(out, e, None);
                return None;
            }
        };
        let (scene, sources) = import_gltf(&gltf, &sidecar, assets, out)?;
        self.sources = sources;
        Some(scene)
    }

    fn photos(&mut self, program: &str, _: &Resolved, cameras: Option<&[&str]>, shot: &Shot) -> Option<Photos> {
        Some(self.render(program, None, cameras, shot))
    }

    /// Blender names in `at` and messages, lines where the program names them; hints kept for
    /// BPY codes only, the others being written for the DSL.
    fn explain(&self, program: &str, diags: &mut [Diagnostic]) {
        for d in diags {
            if let Some(Source { name, .. }) = d.at.as_ref().and_then(|at| self.sources.get(&NodeId(at.clone()))) {
                let quoted = [format!("\"{name}\""), format!("'{name}'")];
                let named = program.lines().position(|l| quoted.iter().any(|q| l.contains(q.as_str())));
                d.line = d.line.or(named.and_then(|i| u32::try_from(i + 1).ok()));
                d.at = Some(name.clone());
            }
            for (id, Source { name, .. }) in &self.sources {
                d.message = d.message.replace(&format!("`{}`", id.0), &format!("`{name}`"));
            }
            if !d.code.starts_with("BPY") {
                d.hint = None;
            }
        }
    }
}

/// What a Blender scene loses on its way into the IR, by key. The bpy prompt carries the
/// texts, and `import_gltf` notes each loss a scene has as `BPY001`, its message the key.
pub const BPY_LOSSES: &[(&str, &str)] = &[
    ("camera", "The camera does not zoom, moves only around one aim point, and focuses on it."),
    ("world", "The world is one uniform color: no HDRI, sky or texture. Light the product with lights."),
    (
        "materials",
        "Materials keep the procedural textures `ae.tex` has; an image is its mean color, and a node without an equal is left out.",
    ),
    ("scale", "Scale animates only uniformly."),
    ("lights", "Lights do not move; an area light is a rectangle that shines all over its front."),
    (
        "grade",
        "The view is AgX, base or Punchy, with the view exposure; other view transforms, looks and color curves are ignored.",
    ),
];

/// What `BlenderBpy::scene` writes beside the glTF (`blender/server.py`).
#[derive(Deserialize)]
struct Sidecar {
    /// `bpy.app.version_string`.
    blender: String,
    /// `render.fps / render.fps_base`.
    fps: f64,
    frame_start: i64,
    frame_end: i64,
    /// Pixels, after `resolution_percentage`.
    resolution: [u32; 2],
    /// `render.motion_blur_shutter` in frames; None when motion blur is off.
    shutter: Option<f64>,
    /// The scene camera's object name.
    camera: String,
    /// None when depth of field is off.
    fstop: Option<f64>,
    /// None when the world is not one uniform color.
    world: Option<World>,
    /// The scene camera's lens shift, in lengths of the frame's longer side.
    #[serde(default)]
    shift: [f64; 2],
    /// Each material's parameters as fields, colors in linear Rec.709 and points in Blender's
    /// axes (`blender/shaders.py`).
    #[serde(default)]
    materials: BTreeMap<String, BTreeMap<String, Value>>,
    /// Each mesh object's texture space.
    #[serde(default)]
    spaces: BTreeMap<String, TextureSpace>,
    /// Each object's shape keys and their weights.
    #[serde(default)]
    shapes: BTreeMap<String, BTreeMap<String, f64>>,
    /// `render.film_transparent`.
    transparent: bool,
    exposure: f64,
    tonemap: Tonemap,
    lights: Vec<Lamp>,
    /// `BPY_LOSSES` keys only the live scene shows.
    losses: Vec<String>,
}

#[derive(Deserialize)]
struct World {
    /// Linear Rec.709.
    color: [f64; 3],
    strength: f64,
    /// Whether it lights the scene, and whether the camera sees it.
    lit: bool,
    seen: bool,
}

/// Where an object's Generated coordinates are 0 and how far off they are 1, in its own frame,
/// and that frame's scale, all in Blender's axes.
#[derive(Deserialize)]
struct TextureSpace {
    low: [f64; 3],
    size: [f64; 3],
    scale: [f64; 3],
}

/// A light on the last frame, in glTF's axes (+Y up).
#[derive(Deserialize)]
struct Lamp {
    name: String,
    /// SUN, AREA, POINT or SPOT.
    kind: String,
    /// Meters: an area light's sides, a point or spot light's diameter.
    size: [f64; 2],
    /// A sun's angular diameter.
    angle: f64,
    /// How wide a spot's cone is in all, and how much of it fades.
    #[serde(default)]
    cone: f64,
    #[serde(default)]
    blend: f64,
    /// Watts; W/m² for a sun.
    energy: f64,
    /// Linear Rec.709.
    color: [f64; 3],
    position: [f64; 3],
    /// Where it shines.
    direction: [f64; 3],
}

/// Imports the bpy baseline's scene into the IR, with what each id is in Blender. `gltf`
/// is Blender's glTF export. `sidecar` is the JSON `BlenderBpy::scene` writes beside it with
/// what the exporter drops: the render settings, every light with its type and size, the
/// camera's lens shift, and its f-stop when its depth of field is on, the materials' graphs,
/// the shape keys, the world's color and strength when it is uniform, the view exposure and
/// look, and the `BPY_LOSSES` keys only the live scene shows (world, shader nodes, color
/// management). Whatever the IR can hold is carried, and
/// `BPY_LOSSES` names everything else; the rules below are how.
/// - Names become ids: lowercased, any other character `_`, an `n` in front when they do not
///   start with a letter, then made unique.
/// - Rest is each node's pose on the last frame, where a DSL entrance also ends. Keys are
///   offsets from it, sampled at the output fps with a `Linear` curve. They run from the last
///   frame before the pose first changes to the first after it last changes, behind a
///   `Delay` to that start, so a held pose is not motion.
/// - The node tree is kept. A node with children, several glTF primitives or no mesh becomes
///   a group placed `At` its local rest pose; otherwise it is an `Asset`. Rest scale is baked
///   into meshes and child offsets; animated uniform scale becomes scale keys.
/// - Each glTF primitive is ingested into `assets` as its own mesh (`License::Generated`,
///   provider "blender") and becomes an `Asset` with its material: the sidecar's, else glTF's
///   metallic-roughness and its KHR extensions mapped onto OpenPBR. Shape keys are the asset's
///   `morphs`, each with its weight.
/// - The camera aims at an empty group. One that both moves and turns aims at the point
///   nearest all its view rays over the shot, an orbit's pivot; any other at a point on its
///   rest view ray, the first hit or else the point nearest the center of the scene's bounds,
///   so its rest framing holds. Its lens comes from the field of view at rest across the
///   frame's long side; its moves become linear orbit and dolly segments, one per frame.
/// - Lights keep their type, size, color and world position. Their power is an exposure in
///   stops.
/// - The look has a `Sky::Flat` environment of the world's color and strength (black when
///   the world is not uniform), a grade neutral but for the view exposure (`NEUTRAL_KELVIN`) and
///   the view transform, the f-stop or None, and preset "bpy".
pub fn import_gltf(
    gltf: &[u8],
    sidecar: &[u8],
    assets: &mut Registry,
    out: &mut Vec<Diagnostic>,
) -> Option<(Scene, Sources)> {
    match import(gltf, sidecar, assets) {
        Ok((scene, sources, notes)) => {
            out.extend(notes);
            Some((plain(&scene), sources))
        }
        Err(d) => {
            out.push(*d);
            None
        }
    }
}

/// `scene` with its numbers as short as Blender's 32-bit floats deserve: 0.3, not
/// 0.30000001192092896. They are what a program is written with. Times are not from Blender.
fn plain(scene: &Scene) -> Scene {
    fn walk(v: &mut Value) {
        match v {
            Value::Number(n) if n.is_f64() => {
                let short = n.as_f64().and_then(|x| format!("{x:.6e}").parse::<f64>().ok());
                *v = json!(short.map(|x| x + 0.0));
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::Object(fields) => fields.values_mut().for_each(walk),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(scene).expect("the IR serializes");
    ["nodes", "camera", "views", "look"].iter().for_each(|part| walk(&mut value[part]));
    serde_json::from_value(value).expect("the same scene")
}

type Imported = (Scene, Sources, Vec<Diagnostic>);

fn broken(message: impl std::fmt::Display) -> Box<Diagnostic> {
    Box::new(Diagnostic::new(&BPY_ERROR, None, message.to_string()))
}

/// Below this, a pose or orbit value has not changed between frames.
const STILL: f64 = 1e-6;
/// How far the view may turn off the aim point or roll before the camera counts as lost.
const CAMERA_SLACK: f64 = PI / 180.0;

fn import(gltf: &[u8], sidecar: &[u8], assets: &mut Registry) -> Result<Imported, Box<Diagnostic>> {
    let side: Sidecar = serde_json::from_slice(sidecar).map_err(|e| broken(format!("unreadable sidecar: {e}")))?;
    let g = gltf::Gltf::from_slice(gltf).map_err(|e| broken(format!("unreadable glTF export: {e}")))?;
    let fps = side.fps;
    let frames = side.frame_end - side.frame_start + 1;
    if !(1.0..=f64::from(aes_scene::MAX_FPS)).contains(&fps)
        || frames < 1
        || frames as f64 / fps > aes_scene::MAX_DURATION
    {
        let msg = format!("frames {}–{} at {fps} fps", side.frame_start, side.frame_end);
        return Err(Box::new(Diagnostic::new(&aes_scene::OUT_OF_RANGE, Some("#output".into()), msg)));
    }
    let (frames, dt) = (frames as usize, 1.0 / fps);
    let rest = frames - 1;
    let blob = g.blob.as_deref();
    let mut losses: BTreeSet<&str> = side.losses.iter().map(String::as_str).collect();

    // The tree, parents first. The camera hangs outside it, with what hangs under it.
    let root = g.default_scene().or_else(|| g.scenes().next()).ok_or_else(|| broken("the glTF export has no scene"))?;
    let mut items: Vec<(gltf::Node, Option<usize>)> = vec![];
    let mut camera: Option<(gltf::Node, Option<usize>)> = None;
    let mut todo: Vec<(gltf::Node, Option<usize>)> = root.nodes().map(|n| (n, None)).collect();
    todo.reverse();
    let mut seen = vec![false; g.nodes().len()];
    while let Some((node, parent)) = todo.pop() {
        if std::mem::replace(&mut seen[node.index()], true) {
            return Err(broken(format!("glTF node {} is reached twice", node.index())));
        }
        if node.camera().is_some() {
            if camera.is_none() || node.name() == Some(side.camera.as_str()) {
                camera = Some((node, parent));
            }
            continue;
        }
        let at = items.len();
        let mut kids: Vec<(gltf::Node, Option<usize>)> = node.children().map(|c| (c, Some(at))).collect();
        kids.reverse();
        items.push((node, parent));
        todo.extend(kids);
    }
    let (camera, camera_parent) =
        camera.ok_or_else(|| broken("the scene has no camera; set bpy.context.scene.camera"))?;

    // Every world transform on every frame. glTF times are seconds; the first sample is the
    // first frame.
    let channels = channels(&g)?;
    let t0 = channels.values().flatten().map(|c| c.times[0]).fold(f64::INFINITY, f64::min);
    let t0 = if t0.is_finite() { t0 } else { 0.0 };
    let still = vec![];
    let own =
        |node: &gltf::Node, f: usize| local(node, channels.get(&node.index()).unwrap_or(&still), t0 + f as f64 * dt);
    // ponytail: every node on every frame is held at once; a shot near the 600 s × 240 fps
    // ceiling with hundreds of objects takes gigabytes. Stream per node if one ever does.
    let world: Vec<Vec<Affine>> = (0..frames)
        .map(|f| {
            let mut w: Vec<Affine> = Vec::with_capacity(items.len());
            for (node, parent) in &items {
                let m = own(node, f);
                w.push(parent.map_or(m, |p| compose(&w[p], &m)));
            }
            w
        })
        .collect();
    let lens_node: Vec<Affine> = (0..frames)
        .map(|f| {
            let m = own(&camera, f);
            camera_parent.map_or(m, |p| compose(&world[f][p], &m))
        })
        .collect();

    // Each node in its IR parent's frame. Rest scale is baked into meshes and offsets, so `k`
    // is uniform scale relative to rest.
    let size = |w: &Affine| det(w).abs().cbrt();
    let grown = |f: usize, i: usize| {
        let at_rest = size(&world[rest][i]);
        if at_rest > 1e-12 { size(&world[f][i]) / at_rest } else { 1.0 }
    };
    let poses: Vec<Vec<Pose>> = (0..items.len())
        .map(|i| {
            (0..frames)
                .map(|f| {
                    let (q, p) = rigid(&world[f][i]);
                    let k = grown(f, i);
                    match items[i].1 {
                        Some(j) => {
                            let ((qp, pp), kp) = (rigid(&world[f][j]), grown(f, j));
                            Pose { t: scale(rotate(conj(qp), sub(p, pp)), 1.0 / kp), q: mul(conj(qp), q), k: k / kp }
                        }
                        None => Pose { t: p, q, k },
                    }
                })
                .collect()
        })
        .collect();
    // What scale leaves after the rotation, against rest grown uniformly.
    let residual = |f: usize, i: usize| -> Affine {
        let (q, _) = rigid(&world[f][i]);
        let w = &world[f][i];
        [rotate(conj(q), w[0]), rotate(conj(q), w[1]), rotate(conj(q), w[2]), [0.0; 3]]
    };
    for i in 0..items.len() {
        let at_rest = residual(rest, i);
        let reach = at_rest[..3].iter().map(|c| length(*c)).fold(STILL, f64::max);
        let warped = (0..frames).any(|f| {
            let now = residual(f, i);
            (0..3).any(|c| length(sub(now[c], scale(at_rest[c], grown(f, i)))) > 1e-4 * reach)
        });
        if warped {
            losses.insert("scale");
        }
    }

    // Ids, meshes and materials, in tree order.
    let mut ids = Ids::default();
    let mut sources = Sources::new();
    let mut triangles: Vec<[[f64; 3]; 3]> = vec![];
    let mut children: Vec<Vec<usize>> = vec![vec![]; items.len()];
    for (i, (_, parent)) in items.iter().enumerate() {
        if let Some(p) = parent {
            children[*p].push(i);
        }
    }
    let mut parts: Vec<Parts> = vec![];
    for (i, (node, _)) in items.iter().enumerate() {
        let name = node.name().map_or_else(|| format!("node{}", node.index()), str::to_owned);
        let id = ids.take(&name);
        let whole = |name: &str| Source { name: name.to_owned(), part: None, material: None };
        sources.insert(id.clone(), whole(&name));
        let prims: Vec<gltf::Primitive> = node
            .mesh()
            .iter()
            .flat_map(|m| m.primitives())
            .filter(|p| p.mode() == gltf::mesh::Mode::Triangles)
            .collect();
        let group = !children[i].is_empty() || prims.len() != 1;
        let shapes = node.mesh().map(|m| aes_assets::shape_names(&m)).unwrap_or_default();
        let weights = side.shapes.get(&name);
        let mut meshes = vec![];
        for (k, prim) in prims.iter().enumerate() {
            let Some(mesh) = primitive(prim, blob) else { continue };
            let w = &world[rest][i];
            let at = |v: u32| apply(w, mesh.positions[v as usize].map(f64::from));
            triangles.extend(mesh.triangles.iter().map(|t| t.map(at)));
            let targets = prim.reader(|b| bin(b, blob)).read_morph_targets().map(|(by, ..)| by);
            let morphs: Vec<BlendShape> = shapes
                .iter()
                .zip(targets)
                .filter_map(|((name, _), by)| {
                    let by: Vec<[f32; 3]> = by?.collect();
                    (by.len() == mesh.positions.len()).then(|| BlendShape { name: name.clone(), weight: 0.0, by })
                })
                .collect();
            let key = ingest(&mesh, &morphs, &residual(rest, i), &side.blender, assets)
                .map_err(|e| broken(format!("could not store a mesh of `{name}`: {e}")))?;
            let worn = prim.material().name().filter(|m| side.materials.contains_key(*m));
            let material = match worn {
                Some(m) => from_fields(&side.materials[m], side.spaces.get(&name), group)
                    .map_err(|e| broken(format!("the material `{m}`: {e}")))?,
                None => openpbr(&prim.material(), &mut losses),
            };
            let part = if group { ids.take(&format!("{}_{k}", id.0)) } else { id.clone() };
            let source = Source { name: name.clone(), part: Some(k), material: worn.map(str::to_owned) };
            sources.insert(part.clone(), source);
            let morphs = morphs
                .into_iter()
                .map(|m| Morph { weight: weights.and_then(|w| w.get(&m.name)).copied().unwrap_or(0.0), name: m.name });
            meshes.push((part, key, morphs.collect(), material));
        }
        parts.push((id, meshes));
    }
    let mut nodes: Vec<Node> =
        (0..items.len()).filter(|&i| items[i].1.is_none()).map(|i| tree(i, &parts, &children, &poses, rest)).collect();

    // The camera, aimed at an empty group.
    let view: Vec<([f64; 4], [f64; 3])> = lens_node.iter().map(rigid).collect();
    let eye: Vec<[f64; 3]> = view.iter().map(|v| v.1).collect();
    let ahead: Vec<[f64; 3]> = view.iter().map(|v| rotate(v.0, [0.0, 0.0, -1.0])).collect();
    let moves = eye.iter().any(|e| length(sub(*e, eye[rest])) > STILL);
    let turns = ahead.iter().any(|a| dot(*a, ahead[rest]) < 1.0 - 1e-12);
    let aim = (moves && turns)
        .then(|| pivot(&eye, &ahead))
        .flatten()
        .unwrap_or_else(|| on_ray(eye[rest], ahead[rest], &triangles));
    let mut orbit: Vec<[f64; 3]> = vec![];
    for e in &eye {
        let v = sub(*e, aim);
        let d = length(v).max(STILL);
        let az = v[0].atan2(v[2]);
        orbit.push([orbit.last().map_or(az, |p| unwrap(p[0], az)), (v[1] / d).clamp(-1.0, 1.0).asin(), d]);
    }
    let [w, h] = side.resolution.map(f64::from);
    let optics = camera.camera().expect("a camera node");
    let (projection, lens) = match optics.projection() {
        gltf::camera::Projection::Perspective(p) => {
            let half = (f64::from(p.yfov()) / 2.0).tan();
            (Projection::Perspective, SENSOR / (2.0 * half * (w / h).max(1.0)))
        }
        gltf::camera::Projection::Orthographic(o) => {
            (Projection::Orthographic { height: Length(2.0 * f64::from(o.ymag())) }, 0.05)
        }
    };
    let camera_name = camera.name().map_or_else(|| "camera".to_owned(), str::to_owned);
    let camera_id = ids.take(&camera_name);
    sources.insert(camera_id.clone(), Source { name: camera_name.clone(), part: None, material: None });
    let aim_id = ids.take("aim");
    nodes.push(Node {
        id: aim_id.clone(),
        kind: NodeKind::Group { children: vec![] },
        material: None,
        placement: Some(Placement::At { position: aim.map(Length), rotation: [Angle(0.0); 3] }),
        modifiers: vec![],
        bevel: None,
        voids: vec![],
        locked: false,
    });
    let [az, el, distance] = orbit[rest];
    // How far each frame's camera is turned about its line of sight from one with its head up.
    let level =
        CameraPose { eye: [0.0; 3], target: [0.0; 3], projection, lens, fstop: None, roll: 0.0, shift: [0.0; 2] };
    let rolls: Vec<f64> = (0..frames)
        .map(|f| {
            let (right, up, _) = CameraPose { eye: eye[f], target: aim, ..level }.basis();
            let r = rotate(view[f].0, [1.0, 0.0, 0.0]);
            (-dot(r, up)).atan2(dot(r, right))
        })
        .collect();
    let off_aim = (0..frames).any(|f| {
        let toward = normalize(sub(aim, eye[f]));
        dot(toward, ahead[f]) < CAMERA_SLACK.cos() || wrap(rolls[f] - rolls[rest]).abs() > CAMERA_SLACK
    });
    if off_aim {
        losses.insert("camera");
    }
    let shift = side.shift.map(|s| s * (h / w).max(1.0));
    let camera = Camera {
        id: camera_id.clone(),
        target: aim_id,
        azimuth: Some(Angle(az)),
        elevation: Some(Angle(el)),
        distance: Some(Length(distance)),
        projection,
        roll: (rolls[rest].abs() > 1e-5).then_some(Angle(rolls[rest])),
        shift: (shift != [0.0; 2]).then_some(shift),
        lens: None,
    };

    // Lights, around the aim point from the camera's rest direction.
    let back = sub(eye[rest], aim);
    let base = back[0].atan2(back[2]);
    let mut lights = vec![];
    for lamp in &side.lights {
        if lamp.energy <= 0.0 || lamp.color.iter().all(|c| *c <= 0.0) {
            continue;
        }
        let distance = Length(length(sub(lamp.position, aim)).max(0.01));
        let radius = Length(lamp.size[0] / 2.0);
        let kind = match lamp.kind.as_str() {
            "SUN" => LightKind::Sun { angle: Angle(lamp.angle) },
            "AREA" => LightKind::Area { size: lamp.size.map(|s| Length(s.max(1e-3))), distance, target: None },
            "SPOT" => LightKind::Spot { radius, distance, target: None, cone: Angle(lamp.cone), blend: lamp.blend },
            _ => LightKind::Point { radius, distance, target: None },
        };
        let toward = scale(normalize(lamp.direction), -1.0);
        let id = ids.take(&lamp.name);
        sources.insert(id.clone(), Source { name: lamp.name.clone(), part: None, material: None });
        lights.push(Light {
            id,
            azimuth: Angle(wrap(toward[0].atan2(toward[2]) - base)),
            elevation: Angle(toward[1].clamp(-1.0, 1.0).asin()),
            exposure: (lamp.energy / watts(&kind)).log2(),
            kelvin: NEUTRAL_KELVIN,
            color: (lamp.color != [1.0; 3]).then(|| acescg(lamp.color)),
            position: (lamp.kind != "SUN").then(|| lamp.position.map(Length)),
            kind,
        });
    }

    // Motion: keys per node, orbit and dolly segments for the camera.
    let scene_id = ids.take("scene");
    let mut clips = vec![];
    for (i, poses) in poses.iter().enumerate() {
        let Some((a, b)) = span(poses, same) else { continue };
        let (r, run) = (&poses[rest], &poses[a..=b]);
        let at = |f: usize| Duration((f - a) as f64 * dt);
        let varies = |differ: &dyn Fn(&Pose, &Pose) -> bool| run.windows(2).any(|w| differ(&w[0], &w[1]));
        let position = if varies(&|p, q| length(sub(p.t, q.t)) > STILL) {
            (a..=b).map(|f| PositionKey { t: at(f), value: sub(poses[f].t, r.t).map(Length), bezier: None }).collect()
        } else {
            vec![]
        };
        let rotation = if varies(&|p, q| qdot(p.q, q.q).abs() < 1.0 - 1e-12) {
            let mut last: Option<[f64; 3]> = None;
            (a..=b)
                .map(|f| {
                    let e = to_euler(mul(conj(r.q), poses[f].q));
                    let e = last.map_or(e, |l| [0, 1, 2].map(|c| unwrap(l[c], e[c])));
                    last = Some(e);
                    RotationKey { t: at(f), value: e.map(Angle), bezier: None }
                })
                .collect()
        } else {
            vec![]
        };
        let scale = if varies(&|p, q| (p.k - q.k).abs() > STILL) {
            (a..=b).map(|f| FactorKey { t: at(f), value: poses[f].k / r.k, bezier: None }).collect()
        } else {
            vec![]
        };
        let target = parts[i].0.clone();
        let id = ids.take(&format!("{}_keys", target.0));
        sources.insert(id.clone(), sources[&target].clone());
        let keys = Clip::Keys { id, target, curve: Curve::Linear, position, rotation, scale, opacity: vec![] };
        clips.push(Clip::Delay { by: Duration(a as f64 * dt), clip: Box::new(keys) });
    }
    let step = || Driver::Ease { curve: Curve::Linear, dur: Duration(dt) };
    let o = orbit[rest];
    let mut segments = |what: &str, value: &dyn Fn(&[f64; 3]) -> Vec<f64>, make: &dyn Fn(NodeId, usize) -> Clip| {
        let Some((a, b)) = span(&orbit, |p, q| value(p).iter().zip(value(q)).all(|(x, y)| (x - y).abs() <= STILL))
        else {
            return;
        };
        let run = (a..b)
            .map(|f| {
                let id = ids.take(&format!("{}_{what}", camera_id.0));
                sources.insert(id.clone(), Source { name: camera_name.clone(), part: None, material: None });
                make(id, f)
            })
            .collect();
        clips.push(Clip::Delay { by: Duration(a as f64 * dt), clip: Box::new(Clip::Seq { clips: run }) });
    };
    let turn = |f: usize| [Angle(orbit[f][0] - o[0]), Angle(orbit[f][1] - o[1])];
    segments("orbit", &|p| vec![p[0], p[1]], &|id, f| Clip::Orbit {
        id,
        target: camera_id.clone(),
        start: turn(f),
        end: turn(f + 1),
        driver: step(),
    });
    segments("dolly", &|p| vec![p[2]], &|id, f| Clip::Dolly {
        id,
        target: camera_id.clone(),
        start: Length(orbit[f][2] - o[2]),
        end: Length(orbit[f + 1][2] - o[2]),
        driver: step(),
    });

    let seen = side.world.as_ref().is_none_or(|w| w.seen);
    let (sky, sky_exposure) = match &side.world {
        Some(w) if w.strength > 0.0 && w.lit => (acescg(w.color), w.strength.log2()),
        _ => (Rgb([0.0; 3]), 0.0),
    };
    let backdrop = side.world.as_ref().filter(|w| w.seen && !w.lit && !side.transparent);
    let backdrop = backdrop.map(|w| acescg(w.color.map(|c| c * w.strength)));
    let look = Look {
        lens: Length(lens),
        fstop: side.fstop,
        motion: step(),
        lights,
        environment: Environment {
            sky: Sky::Flat { color: sky },
            exposure: sky_exposure,
            visible: seen && !side.transparent,
            backdrop,
        },
        grade: Grade {
            exposure: side.exposure,
            contrast: 1.0,
            saturation: 1.0,
            white_balance: NEUTRAL_KELVIN,
            bloom: 0.0,
            halation: 0.0,
            vignette: 0.0,
            grain: 0.0,
            tonemap: side.tonemap,
        },
        provenance: Provenance { preset: "bpy".into(), axes: vec![], reference: None, take: None },
    };
    let output = Output {
        fps: fps.round() as u32,
        resolution: side.resolution,
        duration: Some(Duration(frames as f64 * dt)),
        shutter: Angle(side.shutter.map_or(0.0, |s| s * TAU)),
    };
    let scene = Scene {
        ir: IR_VERSION,
        id: scene_id,
        nodes,
        camera,
        views: vec![],
        constraints: vec![],
        motion: (!clips.is_empty()).then_some(Clip::Par { clips }),
        overlays: vec![],
        markers: vec![],
        look,
        output,
    };
    let notes = BPY_LOSSES
        .iter()
        .filter(|(key, _)| losses.contains(key))
        .map(|(key, _)| Diagnostic::new(&APPROXIMATED, None, *key))
        .collect();
    Ok((scene, sources, notes))
}

/// Linear Rec.709 as the IR has colors. A grey stays exactly grey.
fn acescg(c: [f64; 3]) -> Rgb {
    if c[0] == c[1] && c[1] == c[2] { Rgb(c) } else { Rgb::from_rec709(c) }
}

/// The power Blender gives a light of `kind` that is at exposure 0 here: watts, or W/m² for a sun.
/// Cycles spreads a light's power over its front, or all around, as a diffuse surface would.
pub(crate) fn watts(kind: &LightKind) -> f64 {
    match kind {
        LightKind::Sun { .. } => 1.0,
        LightKind::Area { .. } => PI,
        LightKind::Point { .. } | LightKind::Spot { .. } => 4.0 * PI,
    }
}

/// A material from its parameters' fields (`blender/shaders.py`). `space` is its object's, whose
/// box is not the node's own when the object is `split` into its materials.
fn from_fields(
    fields: &BTreeMap<String, Value>,
    space: Option<&TextureSpace>,
    split: bool,
) -> Result<Material, serde_json::Error> {
    let zero = |key: &str| fields.get(key).is_some_and(|f| f["value"] == 0.0);
    // What a parameter of weight 0 is does not show.
    let idle = |key: &str| {
        let weight = match key.split('_').next() {
            _ if key.ends_with("_weight") || key == "emission_luminance" => return false,
            Some("coat") => "coat_weight",
            Some("fuzz") => "fuzz_weight",
            Some("subsurface") => "subsurface_weight",
            Some("transmission") => "transmission_weight",
            Some("emission") => "emission_luminance",
            Some("thin") => "thin_film_thickness",
            _ => return false,
        };
        zero(weight)
    };
    let mut out = serde_json::to_value(Material { coat_darkening: 0.0, ..Material::DEFAULT })?;
    let mut varying = vec![];
    for (key, field) in fields.iter().filter(|(k, _)| !idle(k)) {
        let mut field = field.clone();
        localize(&mut field, space, split);
        let field: Field = serde_json::from_value(field)?;
        let still = match &field {
            Field::Constant { value } => Some([*value; 3]),
            Field::Tint { color } => Some(color.0),
            _ => None,
        };
        let param: Option<VaryParam> = serde_json::from_value(json!(key)).ok();
        match (still, param) {
            (None, Some(param)) => varying.push(Varying { param, field }),
            (Some(_), Some(VaryParam::Height)) => {}
            (Some([w, ..]), _) if key == "height_weight" && w == 1.0 => {}
            (still, _) => {
                let middle = aes_geom::field::Spot {
                    at: [0.5; 3],
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.5; 2],
                    lo: [0.0; 3],
                    hi: [1.0; 3],
                };
                let v = still.unwrap_or_else(|| aes_geom::field::eval(&field, &middle).map(f64::from));
                out[key] = if out[key].is_array() { json!(v) } else { json!(v.iter().sum::<f64>() / 3.0) };
            }
        }
    }
    let mut out: Material = serde_json::from_value(out)?;
    if out.thin_film_thickness.0 > 0.0 && !zero("thin_film_thickness") {
        out.thin_film_weight = 1.0;
    }
    out.varying = varying;
    Ok(out)
}

/// Turns a field's colors into ACEScg and its coordinates from Blender's into the node's frame.
fn localize(v: &mut Value, space: Option<&TextureSpace>, split: bool) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(|v| localize(v, space, split)),
        Value::Object(fields) => {
            if let Some(c) = fields.get("color").and_then(|c| serde_json::from_value::<[f64; 3]>(c.clone()).ok()) {
                fields.insert("color".into(), json!(acescg(c)));
            }
            if fields.get("kind").is_some_and(|k| k == "coord") {
                *v = from_blender(fields["space"].as_str().unwrap_or("object"), space, split);
                return;
            }
            fields.values_mut().for_each(|v| localize(v, space, split));
        }
        _ => {}
    }
}

/// One of Blender's coordinates, read in the node's frame: +Y up, in meters, UVs from the top.
fn from_blender(kind: &str, space: Option<&TextureSpace>, split: bool) -> Value {
    // Blender's (x, y, z) is (x, -z, y) here: a quarter turn about X. Scales swap Y and Z.
    let turn = [std::f64::consts::FRAC_PI_2, 0.0, 0.0];
    let moved = |space: &str, by: [f64; 3], turn: [f64; 3], size: [f64; 3]| json!({"kind": "moved", "at": {"kind": "coord", "space": space}, "by": by, "turn": turn, "scale": size});
    let inverse = |s: [f64; 3]| [s[0], s[2], s[1]].map(|s| if s.abs() > 1e-9 { 1.0 / s } else { 0.0 });
    match (kind, space) {
        ("uv", _) => moved("uv", [0.0, 1.0, 0.0], [0.0; 3], [1.0, -1.0, 1.0]),
        ("normal", _) => moved("normal", [0.0; 3], turn, [1.0; 3]),
        ("box", Some(s)) if split => {
            let by = std::array::from_fn(|k| if s.size[k] > 1e-9 { -s.low[k] / s.size[k] } else { 0.0 });
            moved("object", by, turn, inverse(std::array::from_fn(|k| s.size[k] * s.scale[k])))
        }
        ("box", _) => moved("box", [0.0, 1.0, 0.0], turn, [1.0; 3]),
        (_, s) => moved("object", [0.0; 3], turn, s.map_or([1.0; 3], |s| inverse(s.scale))),
    }
}

/// A node's id, and the id, mesh, shape keys and material of each of its primitives.
type Parts = (NodeId, Vec<(NodeId, MeshKey, Vec<Morph>, Material)>);

/// Node `i` and what hangs under it: an `Asset` for one primitive and no children, else a
/// group of its primitives and children; placed `At` its rest pose.
fn tree(i: usize, parts: &[Parts], children: &[Vec<usize>], poses: &[Vec<Pose>], rest: usize) -> Node {
    let asset = |(id, key, morphs, material): &(NodeId, MeshKey, Vec<Morph>, Material)| Node {
        id: id.clone(),
        kind: NodeKind::Asset {
            key: key.clone(),
            height: None,
            parts: vec![],
            solidify: false,
            file_materials: false,
            morphs: morphs.clone(),
        },
        material: Some(material.clone()),
        placement: None,
        modifiers: vec![],
        bevel: None,
        voids: vec![],
        locked: false,
    };
    let r = &poses[i][rest];
    let placement = Some(Placement::At { position: r.t.map(Length), rotation: to_euler(r.q).map(Angle) });
    let (id, meshes) = &parts[i];
    match meshes.as_slice() {
        [one] if children[i].is_empty() && &one.0 == id => Node { placement, ..asset(one) },
        _ => {
            let mut members: Vec<Node> = meshes.iter().map(asset).collect();
            members.extend(children[i].iter().map(|&c| tree(c, parts, children, poses, rest)));
            Node {
                id: id.clone(),
                kind: NodeKind::Group { children: members },
                material: None,
                placement,
                modifiers: vec![],
                bevel: None,
                voids: vec![],
                locked: false,
            }
        }
    }
}

#[derive(Default)]
struct Ids(BTreeSet<String>);

impl Ids {
    /// `name` lowercased, any other character `_`, an `n` in front unless it starts with a
    /// letter, then made unique.
    fn take(&mut self, name: &str) -> NodeId {
        let mut base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '_' })
            .collect();
        if !base.starts_with(|c: char| c.is_ascii_lowercase()) {
            base.insert(0, 'n');
        }
        let id = (1..)
            .map(|n| if n == 1 { base.clone() } else { format!("{base}_{n}") })
            .find(|id| !self.0.contains(id))
            .expect("some suffix is free");
        self.0.insert(id.clone());
        NodeId(id)
    }
}

/// One animated property of a node.
struct Channel {
    property: Property,
    times: Vec<f64>,
    /// Three or four wide.
    values: Vec<Vec<f64>>,
    step: bool,
}

fn bin<'a>(b: gltf::Buffer, blob: Option<&'a [u8]>) -> Option<&'a [u8]> {
    match b.source() {
        gltf::buffer::Source::Bin => blob,
        gltf::buffer::Source::Uri(_) => None,
    }
}

/// Every animated transform, by node index.
fn channels(g: &gltf::Gltf) -> Result<BTreeMap<usize, Vec<Channel>>, Box<Diagnostic>> {
    let blob = g.blob.as_deref();
    let mut out: BTreeMap<usize, Vec<Channel>> = BTreeMap::new();
    for ch in g.animations().flat_map(|a| a.channels().collect::<Vec<_>>()) {
        let r = ch.reader(|b| bin(b, blob));
        let (Some(times), Some(values)) = (r.read_inputs(), r.read_outputs()) else {
            return Err(broken("an animation channel has no samples"));
        };
        let values: Vec<Vec<f64>> = match values {
            ReadOutputs::Translations(v) | ReadOutputs::Scales(v) => v.map(|v| v.map(f64::from).to_vec()).collect(),
            ReadOutputs::Rotations(v) => v.into_f32().map(|v| v.map(f64::from).to_vec()).collect(),
            ReadOutputs::MorphTargetWeights(_) => continue,
        };
        let interpolation = ch.sampler().interpolation();
        // ponytail: a cubic spline's tangents are dropped and its values joined linearly;
        // Blender samples every frame, so only between-frame motion blur would see it.
        let values: Vec<Vec<f64>> = if interpolation == Interpolation::CubicSpline {
            values.chunks(3).filter_map(|c| c.get(1).cloned()).collect()
        } else {
            values
        };
        let times: Vec<f64> = times.map(f64::from).collect();
        if times.is_empty() || times.len() != values.len() {
            return Err(broken("an animation channel's times and values differ in count"));
        }
        let step = interpolation == Interpolation::Step;
        out.entry(ch.target().node().index()).or_default().push(Channel {
            property: ch.target().property(),
            times,
            values,
            step,
        });
    }
    Ok(out)
}

/// `c` at `t`, held at the ends.
fn sample(c: &Channel, t: f64) -> Vec<f64> {
    let i = c.times.partition_point(|&k| k <= t);
    if i == 0 {
        return c.values[0].clone();
    }
    if i == c.times.len() || c.step {
        return c.values[i - 1].clone();
    }
    let w = (t - c.times[i - 1]) / (c.times[i] - c.times[i - 1]);
    let (a, b) = (&c.values[i - 1], &c.values[i]);
    // q and -q are one turn: blend toward the nearer.
    let sign = if a.len() == 4 && a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
    a.iter().zip(b).map(|(x, y)| x + (sign * y - x) * w).collect()
}

/// `node`'s transform in its parent's frame at `t`.
fn local(node: &gltf::Node, channels: &[Channel], t: f64) -> Affine {
    let (t0, r0, s0) = node.transform().decomposed();
    let (mut tr, mut q, mut s) = (t0.map(f64::from), r0.map(f64::from), s0.map(f64::from));
    for c in channels {
        let v = sample(c, t);
        match c.property {
            Property::Translation => tr = [v[0], v[1], v[2]],
            Property::Rotation => {
                let n = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
                q = [v[0] / n, v[1] / n, v[2] / n, v[3] / n];
            }
            Property::Scale => s = [v[0], v[1], v[2]],
            Property::MorphTargetWeights => {}
        }
    }
    trs(tr, q, s)
}

/// A primitive's triangles in its node's frame.
fn primitive(prim: &gltf::Primitive, blob: Option<&[u8]>) -> Option<TriMesh> {
    let r = prim.reader(|b| bin(b, blob));
    let positions: Vec<[f32; 3]> = r.read_positions()?.collect();
    let indices: Vec<u32> = match r.read_indices() {
        Some(i) => i.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    let triangles: Vec<[u32; 3]> =
        indices.as_chunks().0.iter().copied().filter(|t| t.iter().all(|&v| (v as usize) < positions.len())).collect();
    let normals: Vec<[f32; 3]> = match r.read_normals() {
        Some(n) => n.collect(),
        None => aes_assets::vertex_normals(&positions, &triangles),
    };
    let uvs: Vec<[f32; 2]> = r.read_tex_coords(0).map(|t| t.into_f32().collect()).unwrap_or_default();
    (normals.len() == positions.len() && !triangles.is_empty()).then(|| TriMesh {
        parts: vec![0; triangles.len()],
        uvs: if uvs.len() == positions.len() { uvs } else { vec![] },
        positions,
        normals,
        triangles,
    })
}

/// Stores `mesh` with `bake` applied, under its hash.
fn ingest(
    mesh: &TriMesh,
    morphs: &[BlendShape],
    bake: &Affine,
    blender: &str,
    assets: &mut Registry,
) -> io::Result<MeshKey> {
    // Normals turn by the cofactor matrix; a mirroring bake also turns faces inside out.
    let mirrored = det(bake) < 0.0;
    let cof = [cross(bake[1], bake[2]), cross(bake[2], bake[0]), cross(bake[0], bake[1])];
    let normal = |n: [f32; 3]| {
        let n = normalize(linear(&[cof[0], cof[1], cof[2], [0.0; 3]], n.map(f64::from)));
        n.map(|v| (if mirrored { -v } else { v }) as f32)
    };
    let baked = TriMesh {
        positions: mesh.positions.iter().map(|p| apply(bake, p.map(f64::from)).map(|v| v as f32)).collect(),
        normals: mesh.normals.iter().map(|n| normal(*n)).collect(),
        triangles: mesh.triangles.iter().map(|t| if mirrored { [t[0], t[2], t[1]] } else { *t }).collect(),
        parts: mesh.parts.clone(),
        uvs: mesh.uvs.clone(),
    };
    let morphs: Vec<BlendShape> = morphs
        .iter()
        .map(|m| BlendShape {
            by: m.by.iter().map(|d| linear(bake, d.map(f64::from)).map(|v| v as f32)).collect(),
            name: m.name.clone(),
            weight: m.weight,
        })
        .collect();
    let bytes = aes_assets::write_morphs(&baked, &morphs);
    let key = format!("bpy_{}", &blake3::hash(&bytes).to_hex()[..16]);
    if !assets.entries.contains_key(&key) {
        let license = License::Generated { provider: "blender".into(), model: blender.into(), seed: 0 };
        let asset = Asset { kind: Kind::Mesh, license, source: "bpy program".into(), parts: vec![] };
        assets.ingest(&key, &bytes, asset)?;
    }
    Ok(MeshKey(key))
}

/// glTF metallic-roughness and its KHR extensions as OpenPBR: `aes_assets::Glb::material`
/// read backward. Textures are a loss.
fn openpbr(m: &gltf::Material, losses: &mut BTreeSet<&str>) -> Material {
    let pbr = m.pbr_metallic_roughness();
    let ext = |name: &str| m.extension_value(name).cloned().unwrap_or(Value::Null);
    let num = |v: &Value, field: &str, or: f64| v[field].as_f64().unwrap_or(or);
    let rgb = |v: &Value, field: &str, or: [f64; 3]| match v[field].as_array() {
        Some(a) if a.len() == 3 => [0, 1, 2].map(|k| a[k].as_f64().unwrap_or(or[k])),
        _ => or,
    };
    let textured = pbr.base_color_texture().is_some()
        || pbr.metallic_roughness_texture().is_some()
        || m.normal_texture().is_some()
        || m.emissive_texture().is_some()
        || m.occlusion_texture().is_some();
    if textured {
        losses.insert("materials");
    }
    let [r, g, b, a] = pbr.base_color_factor().map(f64::from);
    let base = Rgb::from_rec709([r, g, b]);
    // Blender writes doubleSided for backface culling, not for thin walls.
    let mut out = Material {
        base_color: base,
        base_metalness: f64::from(pbr.metallic_factor()),
        specular_roughness: f64::from(pbr.roughness_factor()),
        geometry_opacity: if m.alpha_mode() == gltf::material::AlphaMode::Opaque { 1.0 } else { a },
        ..Material::DEFAULT
    };
    let strength = num(&ext("KHR_materials_emissive_strength"), "emissiveStrength", 1.0);
    let emission = m.emissive_factor().map(|v| f64::from(v) * strength);
    let peak = emission.iter().copied().fold(0.0, f64::max);
    if peak > 0.0 {
        out.emission_luminance = peak;
        out.emission_color = Rgb::from_rec709(emission.map(|v| v / peak));
    }
    out.specular_ior = num(&ext("KHR_materials_ior"), "ior", 1.5);
    out.transmission_weight = num(&ext("KHR_materials_transmission"), "transmissionFactor", 0.0);
    let volume = ext("KHR_materials_volume");
    let depth = num(&volume, "attenuationDistance", f64::INFINITY);
    if out.transmission_weight > 0.0 {
        // glTF tints transmission by the base color; a volume's color is its absorption.
        out.transmission_color = base;
        if depth.is_finite() {
            out.transmission_color = Rgb::from_rec709(rgb(&volume, "attenuationColor", [1.0; 3]));
            out.transmission_depth = Length(depth);
        }
    }
    let coat = ext("KHR_materials_clearcoat");
    out.coat_weight = num(&coat, "clearcoatFactor", 0.0);
    out.coat_roughness = num(&coat, "clearcoatRoughnessFactor", 0.0);
    let sheen = ext("KHR_materials_sheen");
    let fuzz = rgb(&sheen, "sheenColorFactor", [0.0; 3]);
    let fuzz_weight = fuzz.iter().copied().fold(0.0, f64::max);
    if fuzz_weight > 0.0 {
        out.fuzz_weight = fuzz_weight;
        out.fuzz_color = Rgb::from_rec709(fuzz.map(|v| v / fuzz_weight));
        out.fuzz_roughness = num(&sheen, "sheenRoughnessFactor", 0.0);
    }
    let spec = ext("KHR_materials_specular");
    out.specular_weight = num(&spec, "specularFactor", 1.0);
    out.specular_color = Rgb::from_rec709(rgb(&spec, "specularColorFactor", [1.0; 3]));
    let film = ext("KHR_materials_iridescence");
    out.thin_film_weight = num(&film, "iridescenceFactor", 0.0);
    if out.thin_film_weight > 0.0 {
        out.thin_film_ior = num(&film, "iridescenceIor", 1.3);
        out.thin_film_thickness = Length(num(&film, "iridescenceThicknessMaximum", 400.0) * 1e-9);
    }
    out
}

/// From the last frame before `values` first change to the first after they last change.
fn span<T>(values: &[T], same: impl Fn(&T, &T) -> bool) -> Option<(usize, usize)> {
    let changes: Vec<usize> = (1..values.len()).filter(|&f| !same(&values[f - 1], &values[f])).collect();
    Some((changes.first()? - 1, *changes.last()?))
}

fn same(a: &Pose, b: &Pose) -> bool {
    length(sub(a.t, b.t)) <= STILL && qdot(a.q, b.q).abs() >= 1.0 - 1e-12 && (a.k - b.k).abs() <= STILL
}

fn qdot(a: [f64; 4], b: [f64; 4]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `v` moved by whole turns to within half a turn of `near`.
fn unwrap(near: f64, v: f64) -> f64 {
    v + TAU * ((near - v) / TAU).round()
}

fn wrap(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}

/// The point nearest every ray, by least squares; None when the rays are near parallel.
fn pivot(eyes: &[[f64; 3]], dirs: &[[f64; 3]]) -> Option<[f64; 3]> {
    let (mut m, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
    for (e, d) in eyes.iter().zip(dirs) {
        for (i, row) in m.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                let p = f64::from(i == j) - d[i] * d[j];
                *cell += p;
                b[i] += p * e[j];
            }
        }
    }
    let n = eyes.len() as f64;
    let d = dot(m[0], cross(m[1], m[2]));
    if d.abs() < 1e-9 * n * n * n {
        return None;
    }
    let adj = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let x = scale(linear(&[adj[0], adj[1], adj[2], [0.0; 3]], b), 1.0 / d);
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Where the rest view ray first meets the scene, else its point nearest the center of the
/// scene's bounds.
fn on_ray(eye: [f64; 3], dir: [f64; 3], triangles: &[[[f64; 3]; 3]]) -> [f64; 3] {
    let first = triangles.iter().filter_map(|t| hit(eye, dir, t)).fold(f64::INFINITY, f64::min);
    let t = if first.is_finite() {
        first
    } else {
        let (lo, hi) = triangles.iter().flatten().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| {
            (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])))
        });
        if lo[0] > hi[0] {
            1.0
        } else {
            let center = scale(add(lo, hi), 0.5);
            let along = dot(sub(center, eye), dir);
            if along > 1e-3 { along } else { length(sub(center, eye)).max(1.0) }
        }
    };
    add(eye, scale(dir, t))
}

/// How far along `dir` from `o` the ray meets triangle `t` (Möller–Trumbore).
fn hit(o: [f64; 3], dir: [f64; 3], t: &[[f64; 3]; 3]) -> Option<f64> {
    let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = sub(o, t[0]);
    let u = dot(s, p) / det;
    let q = cross(s, e1);
    let v = dot(dir, q) / det;
    let along = dot(e2, q) / det;
    ((0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && along > 1e-6).then_some(along)
}

/// Columns: the images of +X, +Y and +Z, then the translation.
pub(crate) type Affine = [[f64; 3]; 4];

/// A node in its IR parent's frame: translation, rotation, and uniform scale relative to rest.
struct Pose {
    t: [f64; 3],
    q: [f64; 4],
    k: f64,
}

pub(crate) fn trs(t: [f64; 3], q: [f64; 4], s: [f64; 3]) -> Affine {
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| rotate(q, e));
    [scale(x, s[0]), scale(y, s[1]), scale(z, s[2]), t]
}

pub(crate) fn linear(a: &Affine, v: [f64; 3]) -> [f64; 3] {
    add(add(scale(a[0], v[0]), scale(a[1], v[1])), scale(a[2], v[2]))
}

fn apply(a: &Affine, p: [f64; 3]) -> [f64; 3] {
    add(linear(a, p), a[3])
}

pub(crate) fn compose(parent: &Affine, child: &Affine) -> Affine {
    [linear(parent, child[0]), linear(parent, child[1]), linear(parent, child[2]), apply(parent, child[3])]
}

pub(crate) fn det(a: &Affine) -> f64 {
    dot(a[0], cross(a[1], a[2]))
}

/// The rotation and translation of `a`, without its scale and shear (Gram–Schmidt from X).
fn rigid(a: &Affine) -> ([f64; 4], [f64; 3]) {
    let unit = |v: [f64; 3], or: [f64; 3]| if length(v) > 1e-12 { normalize(v) } else { or };
    let x = unit(a[0], [1.0, 0.0, 0.0]);
    let other = if x[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let y = unit(sub(a[1], scale(x, dot(x, a[1]))), normalize(cross(x, cross(other, x))));
    (from_axes(x, y, cross(x, y)), a[3])
}
