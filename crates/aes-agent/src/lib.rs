//! The directing loop and the H1 evaluation.
//! - The LLM writes a program, a backend runs it, and its errors, warnings and draft views
//!   come back.
//! - `CANDIDATES` programs double as the takes. Each gets `REPAIRS` repair turns, then is
//!   written again.
//! - Edits are search/replace blocks. The guard rejects edits that reach outside their
//!   declared scope or into a locked node.

use aes_assets::Registry;
use aes_check::Predicate;
use aes_ir::{Diagnostic, NodeId, Scene, Severity};
use aes_render::{Gpu, View};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::process::Child;

aes_ir::codes! {
    OUT_OF_SCOPE = "EDT001" Error "The edit changed something outside its declared scope"
        "Change only what the scope names, or add the extra ids to the scope.";
    LOCKED = "EDT002" Error "The edit changed a locked node or something placed in or on it"
        "Leave locked nodes as they are; only the user can unlock them.";
    NO_MATCH = "EDT003" Error "A search block matches nothing"
        "Copy the search text exactly from the current program.";
    AMBIGUOUS = "EDT004" Error "A search block matches more than once"
        "Add surrounding lines until the search text is unique.";
    UNKNOWN_SCOPE = "EDT005" Error "A scope item is not a node id or a section key"
        "Scope with node ids and section keys such as #camera, #look or #overlays/title.";
    APPROXIMATED = "BPY001" Note "Part of the Blender scene could not be carried into the IR"
        "Nothing for the program to fix; `BPY_LOSSES` lists what is approximated.";
    BPY_ERROR = "BPY002" Error "The bpy program raised an exception"
        "Fix the value the message and line point at.";
}

/// Programs per brief. They double as the takes the user picks from.
pub const CANDIDATES: usize = 4;
/// Repair turns per program before it is written again.
pub const REPAIRS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Png(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// A model behind an HTTP API. `Err` covers transport failures and refusals.
pub trait LlmClient {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String>;
}

pub enum Credential {
    /// Sent as `x-api-key`.
    ApiKey(String),
    /// Sent as `authorization: Bearer ...`.
    Bearer(String),
}

/// Claude over the Messages API, raw HTTP (Anthropic has no Rust SDK).
/// - `POST https://api.anthropic.com/v1/messages` with `anthropic-version: 2026-10-21`
///   and `content-type: application/json`.
/// - Body: `model`, `max_tokens`, `system`, `messages`, `thinking: {"type": "adaptive"}`,
///   `output_config: {"effort": ...}`. A PNG part becomes `{"type": "image", "source":
///   {"type": "base64", "media_type": "image/png", "data": ...}}`.
/// - A refusal is HTTP 200 with `stop_reason: "refusal"`; check it before reading `content`.
///   Server-side fallback is on: `anthropic-beta: server-side-fallback-2026-07-01` and
///   `"fallbacks": "default"` in the body.
/// - This API version rejects `temperature`, `top_p` and `top_k`. LLM output is not
///   reproducible; determinism starts at the IR.
pub struct Anthropic {
    pub credential: Credential,
    pub model: String,
    /// `low` to `max`. Claude Opus 5.5 defaults to `medium`; program writing wants `high`.
    pub effort: String,
}

impl Anthropic {
    /// `ANTHROPIC_API_KEY`, else `ANTHROPIC_AUTH_TOKEN`, with `claude-opus-5-5` at `high` effort.
    pub fn from_env() -> Option<Self> {
        let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
        let credential = var("ANTHROPIC_API_KEY")
            .map(Credential::ApiKey)
            .or_else(|| var("ANTHROPIC_AUTH_TOKEN").map(Credential::Bearer))?;
        Some(Self { credential, model: "claude-opus-5-5".into(), effort: "high".into() })
    }
}

impl LlmClient for Anthropic {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let _ = (&self.credential, system, messages);
        todo!()
    }
}

/// An OpenAI-compatible server such as vLLM, for the small open model in H1:
/// `POST {base_url}/v1/chat/completions`, PNG parts as `image_url` data URLs.
pub struct OpenAiCompatible {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl LlmClient for OpenAiCompatible {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let _ = (system, messages);
        todo!()
    }
}

/// One run of a program: what it produced and what was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub diagnostics: Vec<Diagnostic>,
    /// Draft views as PNG.
    pub views: Vec<(View, Vec<u8>)>,
    /// The IR, when the program produced one.
    pub scene: Option<Scene>,
}

/// What the LLM writes programs in. Both H1 conditions run through the same loop, and their
/// scenes through the same `Engine::attempt`.
pub trait SceneBackend {
    /// The language part of the system prompt, cut to what `brief` needs.
    fn language(&self, brief: &Brief) -> String;
    /// The scene `program` describes. Pushes what went wrong to `out`; None after an error.
    fn scene(&mut self, program: &str, assets: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene>;
    /// Words the diagnostics on the last `scene` in the program's own language: names,
    /// lines and hints.
    fn explain(&self, program: &str, diags: &mut [Diagnostic]);
}

/// Resolves, checks and drafts the scenes of both backends.
pub struct Engine {
    pub gpu: Gpu,
    pub assets: Registry,
}

impl Engine {
    /// Runs `program` through `backend`, then resolves, checks and drafts its scene;
    /// `backend.explain` words the diagnostics.
    pub fn attempt(&mut self, backend: &mut dyn SceneBackend, program: &str, predicates: &[Predicate]) -> Attempt {
        let _ = (backend, program, predicates);
        todo!("backend.scene, aes_scene::resolve, aes_check::check, backend.explain, aes_render::draft")
    }
}

/// The aesthetic DSL.
pub struct DslEngine;

/// The H1 baseline: a resident Blender process running LLM-written bpy. Each program starts
/// from an empty factory scene (`read_factory_settings(use_empty=True)`), so nothing
/// carries over between attempts. Its scene comes back as glTF and is imported into the IR,
/// so everything after `scene` is the same for both conditions.
pub struct BlenderBpy {
    child: Child,
    /// Each id's Blender object name, from the last import.
    names: BTreeMap<NodeId, String>,
}

impl BlenderBpy {
    /// Starts `blender` in the background, ready to run programs.
    pub fn spawn(blender: &Path) -> io::Result<Self> {
        let _ = blender;
        todo!("blender --background with a script that reads programs from stdin")
    }
}

impl SceneBackend for DslEngine {
    fn language(&self, brief: &Brief) -> String {
        let _ = brief;
        todo!(
            "the signatures (from `check`) of at most about 40 symbols, chosen one by one: always scene, cam.shot, a preset, place_on, frame and the units in use, then the builders the brief calls for; defaults shown as their values"
        )
    }

    fn scene(&mut self, program: &str, assets: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene> {
        let _ = (program, assets, out);
        todo!("aes_dsl::compile")
    }

    fn explain(&self, program: &str, diags: &mut [Diagnostic]) {
        aes_dsl::locate(program, diags);
    }
}

impl SceneBackend for BlenderBpy {
    fn language(&self, brief: &Brief) -> String {
        let _ = brief;
        todo!("a bpy reference, the empty start scene, and BPY_LOSSES")
    }

    fn scene(&mut self, program: &str, assets: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene> {
        let _ = (&self.child, program, assets, out);
        todo!(
            "reset Blender, run the program (an exception is BPY002), export glTF and its sidecar, import_gltf into self.names"
        )
    }

    fn explain(&self, program: &str, diags: &mut [Diagnostic]) {
        let _ = (&self.names, program, diags);
        todo!(
            "Blender names in `at` and messages, lines where the program names them; hints kept for BPY codes only, the others being written for the DSL"
        )
    }
}

/// What a Blender scene loses on its way into the IR, by key. The bpy prompt carries the
/// texts, and `import_gltf` notes each loss a scene has as `BPY001`, its message the key.
pub const BPY_LOSSES: &[(&str, &str)] = &[
    ("camera", "The camera has no roll, does not zoom, moves only around one aim point, and focuses on it."),
    ("world", "The world is one uniform color: no HDRI, sky or texture. Light the product with lights."),
    ("materials", "Materials keep only what glTF holds: no procedural shader nodes."),
    ("scale", "Scale animates only uniformly."),
    (
        "lights",
        "Lights keep only a color temperature and do not move; every light but the sun is a softbox facing the camera's aim point.",
    ),
    (
        "grade",
        "The view is AgX, base or Punchy, with the view exposure; other view transforms, looks and color curves are ignored.",
    ),
];

/// Imports the bpy baseline's scene into the IR, with each id's Blender object name. `gltf`
/// is Blender's glTF export. `sidecar` is the JSON `BlenderBpy::scene` writes beside it with
/// what the exporter drops: the render settings, every light with its type and size, the
/// camera's f-stop when its depth of field is on, the world's color and strength when it is
/// uniform, the view exposure and look, and the `BPY_LOSSES` keys only the live scene shows
/// (world, shader nodes, color management). Whatever the IR can hold is carried, and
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
///   provider "blender") and becomes an `Asset` with its material: glTF metallic-roughness
///   and its KHR extensions mapped onto OpenPBR.
/// - The camera aims at an empty group. One that both moves and turns aims at the point
///   nearest all its view rays over the shot, an orbit's pivot; any other at a point on its
///   rest view ray, the first hit or else the point nearest the center of the scene's bounds,
///   so its rest framing holds. Its lens comes from the field of view at rest across the
///   frame's long side; its moves become linear orbit and dolly segments, one per frame.
/// - Suns stay suns. Area lights become softboxes of their size, and point and spot lights
///   small softboxes. Colors become the nearest kelvin, power exposures in stops.
/// - The look has a `Sky::Flat` environment of the world's color and strength (black when
///   the world is not uniform), a grade neutral but for the view exposure (`NEUTRAL_KELVIN`),
///   `AgxPunchy` for the Punchy look, the f-stop or None, and preset "bpy".
pub fn import_gltf(
    gltf: &[u8],
    sidecar: &[u8],
    assets: &mut Registry,
    out: &mut Vec<Diagnostic>,
) -> Option<(Scene, BTreeMap<NodeId, String>)> {
    let _ = (gltf, sidecar, assets, out);
    todo!()
}

pub struct Brief {
    pub text: String,
    /// Reference image the look should be measured from.
    pub reference: Option<Vec<u8>>,
    /// Over ids `text` names, which programs in both conditions must use.
    pub predicates: Vec<Predicate>,
}

/// What a task may still spend. Both H1 conditions get the same budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub turns: u32,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Take {
    pub program: String,
    pub attempt: Attempt,
    /// LLM turns spent on this take, rewrites from scratch included.
    pub turns: u32,
    pub tokens: u64,
}

/// Writes and repairs programs while `budget` lasts.
/// Returns the takes ranked best first by `judge`, a VLM that judges meaning and taste only.
pub fn direct(
    llm: &dyn LlmClient,
    judge: &dyn LlmClient,
    backend: &mut dyn SceneBackend,
    engine: &mut Engine,
    brief: &Brief,
    budget: &mut Budget,
) -> Vec<Take> {
    let _ = (llm, judge, backend, engine, brief, budget);
    todo!()
}

/// Primary H1 metrics. They do not depend on the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    /// Errors and warnings in the best take; None when no take came back.
    pub best: Option<Counts>,
    /// Takes that finished without errors.
    pub clean_takes: usize,
    pub turns: u32,
    pub tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
}

/// `takes` ranked best first, as `direct` returns them.
pub fn metrics(takes: &[Take]) -> Metrics {
    let count = |t: &Take, s: Severity| t.attempt.diagnostics.iter().filter(|d| d.severity == s).count();
    Metrics {
        best: takes
            .first()
            .map(|t| Counts { errors: count(t, Severity::Error), warnings: count(t, Severity::Warning) }),
        clean_takes: takes.iter().filter(|t| count(t, Severity::Error) == 0).count(),
        turns: takes.iter().map(|t| t.turns).sum(),
        tokens: takes.iter().map(|t| t.tokens).sum(),
    }
}

/// One search/replace block.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub search: String,
    pub replace: String,
}

/// Applies the edits in order, each to the result of the one before.
/// Each search text must occur exactly once at that point.
pub fn apply(program: &str, edits: &[Edit]) -> Result<String, Vec<Diagnostic>> {
    let mut out = program.to_owned();
    for e in edits {
        let at = out.find(&e.search);
        let code = match at {
            None => &NO_MATCH,
            Some(i) if out.rfind(&e.search) != Some(i) => &AMBIGUOUS,
            Some(i) => {
                out.replace_range(i..i + e.search.len(), &e.replace);
                continue;
            }
        };
        return Err(vec![Diagnostic::new(code, None, format!("search block:\n{}", e.search))]);
    }
    Ok(out)
}

/// Checks the IR change an edit made. A scope item is a key as `Scene::diff` names them: a
/// node id covers the node and everything held in or on it before the edit (after it, for a
/// new node); `#overlays` covers each `#overlays/<id>`. A locked node and everything it holds,
/// before or after, may not change whatever the scope, so nothing new can be placed on it,
/// and only the user can unlock it. It still moves with its support and takes a material it
/// inherits from its container.
pub fn guard(before: &Scene, after: &Scene, scope: &[String]) -> Result<(), Vec<Diagnostic>> {
    let changed = before.diff(after)?;
    let (was, now) = (before.lineage()?, after.lineage()?);
    let mut errs: Vec<Diagnostic> = scope
        .iter()
        .filter(|s| !was.contains_key(*s) && !now.contains_key(*s))
        .map(|s| {
            Diagnostic::new(
                &UNKNOWN_SCOPE,
                Some(s.clone()),
                format!("scope item `{s}` is not a node id or a section key"),
            )
        })
        .collect();
    let locked: BTreeSet<String> =
        before.walk().into_iter().filter(|(n, _)| n.locked).map(|(n, _)| n.id.0.clone()).collect();
    let none = BTreeSet::new();
    for key in changed {
        let (a, b) = (was.get(&key).unwrap_or(&none), now.get(&key).unwrap_or(&none));
        let home = if was.contains_key(&key) { a } else { b };
        if let Some(lock) = a.union(b).find(|k| locked.contains(*k)) {
            let msg =
                if *lock == key { format!("`{key}` is locked") } else { format!("`{key}` is held by locked `{lock}`") };
            errs.push(Diagnostic::new(&LOCKED, Some(key.clone()), msg));
        } else if !scope.iter().any(|s| home.contains(s)) {
            let msg = format!("`{key}` changed; scope is [{}]", scope.join(", "));
            errs.push(Diagnostic::new(&OUT_OF_SCOPE, Some(key), msg));
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}
