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
use base64::Engine as _;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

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

/// Claude over the Messages API, raw HTTP: the official Rust SDK is async-only and in beta,
/// and `LlmClient` is synchronous.
/// - `POST {base_url}/v1/messages` with `anthropic-version: 2026-10-21`
///   and `content-type: application/json`.
/// - Body: `model`, `max_tokens`, `system`, `messages`, `thinking: {"type": "adaptive"}`,
///   `output_config: {"effort": ...}`, and top-level `cache_control` so repair turns read the
///   conversation so far from the cache. A PNG part becomes `{"type": "image", "source":
///   {"type": "base64", "media_type": "image/png", "data": ...}}`.
/// - A refusal is HTTP 200 with `stop_reason: "refusal"`; check it before reading `content`.
///   Server-side fallback is on: `anthropic-beta: server-side-fallback-2026-07-01` and
///   `"fallbacks": "default"` in the body.
/// - This API version rejects `temperature`, `top_p` and `top_k`. LLM output is not
///   reproducible; determinism starts at the IR.
pub struct Anthropic {
    /// `https://api.anthropic.com` unless a proxy or a test server stands in.
    pub base_url: String,
    pub credential: Credential,
    pub model: String,
    /// `low` to `max`. Claude Opus 5.5 defaults to `medium`; program writing wants `high`.
    pub effort: String,
}

impl Anthropic {
    /// `ANTHROPIC_API_KEY`, else `ANTHROPIC_AUTH_TOKEN`, with `claude-opus-5-5` at `high` effort,
    /// at `ANTHROPIC_BASE_URL` when it is set.
    pub fn from_env() -> Option<Self> {
        let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
        let credential = var("ANTHROPIC_API_KEY")
            .map(Credential::ApiKey)
            .or_else(|| var("ANTHROPIC_AUTH_TOKEN").map(Credential::Bearer))?;
        let base_url = var("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into());
        Some(Self { base_url, credential, model: "claude-opus-5-5".into(), effort: "high".into() })
    }
}

/// A reply longer than this is cut off and comes back as an error. A program fits in far
/// fewer, thinking included.
const MAX_TOKENS: u64 = 16_000;

impl LlmClient for Anthropic {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        let content = |parts: &[Part]| -> Vec<Value> {
            parts
                .iter()
                .map(|p| match p {
                    Part::Text(t) => json!({"type": "text", "text": t}),
                    Part::Png(png) => json!({"type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": BASE64.encode(png),
                    }}),
                })
                .collect()
        };
        let body = json!({
            "model": self.model,
            "max_tokens": MAX_TOKENS,
            "system": system,
            "messages": messages.iter().map(|m| json!({"role": role(m.role), "content": content(&m.parts)})).collect::<Vec<_>>(),
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": self.effort},
            "fallbacks": "default",
            "cache_control": {"type": "ephemeral"},
        });
        let auth = match &self.credential {
            Credential::ApiKey(key) => ("x-api-key", key.clone()),
            Credential::Bearer(token) => ("authorization", format!("Bearer {token}")),
        };
        let headers = [
            auth,
            ("anthropic-version", "2026-10-21".into()),
            ("anthropic-beta", "server-side-fallback-2026-07-01".into()),
        ];
        let r = post(&format!("{}/v1/messages", self.base_url), &headers, &body)?;
        match r["stop_reason"].as_str() {
            Some("refusal") => return Err(format!("refused: {}", r["stop_details"])),
            Some("max_tokens") => return Err(format!("the reply ran past {MAX_TOKENS} tokens")),
            _ => {}
        }
        // A non-streaming reply leaves out what a declined model wrote before its fallback,
        // so every text block is the answer; thinking blocks are not.
        let blocks = r["content"].as_array().ok_or_else(|| format!("no content in {r}"))?;
        let text = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
        let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
        Ok(Reply {
            text,
            input_tokens: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
            output_tokens: n("output_tokens"),
        })
    }
}

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn role(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

/// POSTs `body` as JSON and reads JSON back. A rate limit, an overload or a dropped
/// connection is tried again twice, after the server's `retry-after` or else 1 then 2 seconds.
fn post(url: &str, headers: &[(&str, String)], body: &Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let (mut failure, mut wait) = (String::new(), None);
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(wait.take().unwrap_or(1 << (attempt - 1))));
        }
        let mut request = agent.post(url);
        for (k, v) in headers {
            request = request.header(*k, v);
        }
        let mut response = match request.send_json(body) {
            Ok(r) => r,
            Err(e) => {
                failure = format!("{url}: {e}");
                continue;
            }
        };
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().map_err(|e| format!("{url}: {e}"))?;
        if (200..300).contains(&status) {
            return serde_json::from_str(&text).map_err(|e| format!("{url}: {e}"));
        }
        failure = format!("{url}: HTTP {status}: {text}");
        if !matches!(status, 408 | 429 | 500..=599) {
            break;
        }
        wait = response.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
    }
    Err(failure)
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
        let content = |parts: &[Part]| -> Value {
            let texts: Option<Vec<&str>> =
                parts.iter().map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
            match texts {
                Some(texts) => texts.join("\n\n").into(),
                None => parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(t) => json!({"type": "text", "text": t}),
                        Part::Png(png) => json!({"type": "image_url", "image_url": {
                            "url": format!("data:image/png;base64,{}", BASE64.encode(png)),
                        }}),
                    })
                    .collect(),
            }
        };
        let mut all = vec![json!({"role": "system", "content": system})];
        all.extend(messages.iter().map(|m| json!({"role": role(m.role), "content": content(&m.parts)})));
        let headers: Vec<_> = self.api_key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
        // ponytail: no max_tokens; the server fills the model's context, which differs by model.
        let body = json!({"model": self.model, "messages": all});
        let r = post(&format!("{}/v1/chat/completions", self.base_url), &headers, &body)?;
        let choice = &r["choices"][0];
        if let Some(refusal) = choice["message"]["refusal"].as_str() {
            return Err(format!("refused: {refusal}"));
        }
        if choice["finish_reason"] == "length" {
            return Err("the reply ran past the model's context".into());
        }
        let text = choice["message"]["content"].as_str().ok_or_else(|| format!("no reply text in {r}"))?.to_owned();
        let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
        Ok(Reply { text, input_tokens: n("prompt_tokens"), output_tokens: n("completion_tokens") })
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
        let mut diagnostics = vec![];
        let scene = backend.scene(program, &mut self.assets, &mut diagnostics);
        let mut views = vec![];
        if let Some(resolved) = scene.as_ref().and_then(|s| aes_scene::resolve(s, &self.assets, &mut diagnostics)) {
            diagnostics.extend(aes_check::check(&self.gpu, &resolved, &self.assets, predicates));
            // A font that fails to read after `resolve` found it leaves the take without views;
            // its diagnostics still stand.
            if let Ok(drafts) = aes_render::drafts(&self.gpu, &resolved, &self.assets) {
                views = drafts.iter().map(|(view, image)| (*view, aes_render::png(image))).collect();
            }
        }
        backend.explain(program, &mut diagnostics);
        Attempt { diagnostics, views, scene }
    }
}

/// The aesthetic DSL.
pub struct DslEngine;

/// The most prelude functions `DslEngine::language` shows.
const SYMBOLS: usize = 40;
/// What every program needs, by path: shown first, whatever the brief says.
const CORE: &[&str] = &[
    "scene.scene",
    "cam.shot",
    "presets.hero",
    "geo.asset",
    "geo.stage",
    "geo.place_on",
    "layout.frame",
    "units.cm",
    "units.deg",
    "units.s",
];
/// Module order for the functions the brief does not name.
const MODULES: &[&str] = &["geo", "motion", "mat", "light", "layout", "presets", "cam", "color", "text", "units"];
/// How a program starts: the `aesthetic` package's docstring.
const PRELUDE_INTRO: &str = "import aesthetic as ae\nfrom aesthetic.units import cm, deg, s\n\nBind the result of `ae.scene(...)` to the module-level name `scene`. Units are calls: cm(30), deg(25), s(1.2).";

/// A public prelude function as `DslEngine::language` shows it.
struct Symbol {
    /// `geo.place_on`: module and name.
    path: String,
    name: String,
    /// Its header as a program calls it (`ae.place_on(...)`), defaults shown as their values,
    /// then its docstring's first line.
    text: String,
}

/// Every public function of the prelude, in source order.
fn prelude_symbols() -> Vec<Symbol> {
    let source = |m: &str| aes_dsl::prelude::MODULES.iter().find(|(n, _)| *n == m).map_or("", |(_, s)| *s);
    // `from aesthetic.geo import at as at, ...` in the package makes `ae.at`.
    let top: BTreeSet<String> = source("aesthetic")
        .lines()
        .filter_map(|l| l.strip_prefix("from aesthetic."))
        .filter_map(|l| l.split_once(" import "))
        .flat_map(|(m, names)| names.split(", ").map(move |n| format!("{m}.{}", n.split(' ').next().unwrap_or(n))))
        .collect();
    // Module constants (`FONT = "Pretendard"`), so a default reads as its value.
    let constants: Vec<(&str, &str)> = aes_dsl::prelude::MODULES
        .iter()
        .flat_map(|(_, s)| s.lines())
        .filter_map(|l| {
            let (lhs, value) = l.split_once(" = ")?;
            let name = lhs.split(':').next()?;
            (name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && name.chars().any(|c| c.is_ascii_uppercase()))
            .then_some((name, value))
        })
        .collect();
    let mut out = vec![];
    for (module, src) in aes_dsl::prelude::MODULES {
        let Some(module) = module.strip_prefix("aesthetic.") else { continue };
        let lines: Vec<&str> = src.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let Some(rest) = line.strip_prefix("def ") else { continue };
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if name.starts_with('_') {
                continue;
            }
            let end = (i..lines.len()).find(|&j| lines[j].trim_end().ends_with(':')).unwrap_or(i);
            let mut header = lines[i..=end].iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
            header = header.replace("( ", "(").replace(", )", ")").trim_end_matches(':').to_owned();
            for (c, value) in &constants {
                for close in [",", ")"] {
                    header = header.replace(&format!("= {c}{close}"), &format!("= {value}{close}"));
                }
            }
            let path = format!("{module}.{name}");
            let call = if top.contains(&path) { format!("ae.{name}") } else { format!("ae.{path}") };
            let mut text = header.replacen(&format!("def {name}"), &call, 1);
            if let Some(doc) = lines.get(end + 1).and_then(|l| l.trim().strip_prefix("\"\"\"")) {
                text += &format!("\n    {}", doc.trim_end_matches("\"\"\""));
            }
            out.push(Symbol { path, name, text });
        }
    }
    out
}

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
    /// The import lines, then the signatures of at most `SYMBOLS` prelude functions: `CORE`,
    /// then those whose names the brief's words name, then the rest by module (`MODULES`).
    fn language(&self, brief: &Brief) -> String {
        let words: Vec<String> =
            brief.text.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_owned).collect();
        // `rises` names `rise`, and `rise` names `rises`.
        let named = |name: &str| {
            name.split('_')
                .filter(|part| part.len() >= 3)
                .any(|part| words.iter().any(|w| w.len() >= 3 && (w.starts_with(part) || part.starts_with(w.as_str()))))
        };
        let mut symbols = prelude_symbols();
        symbols.sort_by_key(|s| {
            let core = CORE.iter().position(|c| *c == s.path);
            let module = MODULES.iter().position(|m| s.path.starts_with(&format!("{m}."))).unwrap_or(MODULES.len());
            (core.unwrap_or(CORE.len()), !named(&s.name), module)
        });
        let mut out = String::from(PRELUDE_INTRO.trim());
        for s in symbols.iter().take(SYMBOLS) {
            out += &format!("\n\n{}", s.text);
        }
        out
    }

    fn scene(&mut self, program: &str, _: &mut Registry, out: &mut Vec<Diagnostic>) -> Option<Scene> {
        aes_dsl::compile(program).map_err(|found| out.extend(found)).ok()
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
/// - Each program may spend an equal share of what the budget still holds when it starts.
/// - A reply is search/replace blocks against the current program, else its first fenced
///   code block, else all of it, as the whole program.
/// - A program is done once clean. After `REPAIRS` repairs it is done if it has no errors,
///   and is otherwise written again in a fresh conversation. Its take is its best attempt.
/// - Takes without errors come first; the judge orders each group. The judge's turns are not
///   charged to the budget.
pub fn direct(
    llm: &dyn LlmClient,
    judge: &dyn LlmClient,
    backend: &mut dyn SceneBackend,
    engine: &mut Engine,
    brief: &Brief,
    budget: &mut Budget,
) -> Vec<Take> {
    let system = format!("{WRITER}\n\n{}", backend.language(brief));
    let mut opening = vec![Part::Text(brief.text.clone())];
    opening.extend(brief.reference.iter().map(|png| Part::Png(png.clone())));
    let mut takes = vec![];
    for i in 0..CANDIDATES {
        let left = (CANDIDATES - i) as u64;
        let share = Budget { turns: budget.turns / left as u32, tokens: budget.tokens / left };
        let (mut turns, mut tokens) = (0, 0);
        let mut best: Option<(Counts, String, Attempt)> = None;
        'program: while turns < share.turns && tokens < share.tokens {
            let mut messages = vec![Message { role: Role::User, parts: opening.clone() }];
            let mut program = String::new();
            for repair in 0..=REPAIRS {
                if turns >= share.turns || tokens >= share.tokens {
                    break 'program;
                }
                turns += 1;
                let Ok(reply) = llm.send(&system, &messages) else { break 'program };
                tokens += reply.input_tokens + reply.output_tokens;
                // Edits that do not apply leave the program as it was, not run again.
                let (attempt, ran) = match revise(&program, &reply.text) {
                    Ok(revised) => {
                        program = revised;
                        (engine.attempt(backend, &program, &brief.predicates), true)
                    }
                    Err(diagnostics) => (Attempt { diagnostics, views: vec![], scene: None }, false),
                };
                let counts = counts(&attempt.diagnostics);
                messages.push(Message { role: Role::Assistant, parts: vec![Part::Text(reply.text)] });
                messages.push(Message { role: Role::User, parts: feedback(&attempt) });
                let done = counts.errors == 0 && (counts.warnings == 0 || repair == REPAIRS);
                if ran && best.as_ref().is_none_or(|(b, ..)| counts <= *b) {
                    best = Some((counts, program.clone(), attempt));
                }
                if done {
                    break 'program;
                }
            }
        }
        budget.turns -= turns;
        budget.tokens = budget.tokens.saturating_sub(tokens);
        if let Some((_, program, attempt)) = best {
            takes.push(Take { program, attempt, turns, tokens });
        }
    }
    rank(judge, brief, takes)
}

/// How the writer answers; `SceneBackend::language` follows it in the system prompt.
const WRITER: &str = "You direct product shots by writing programs. The user gives a brief; reply with \
the whole program in one fenced code block. Each run comes back with its errors and warnings as JSON \
and its draft views: the camera, then front, side and top. Fix them with search/replace blocks, each \
search text copied exactly from the current program and unique in it:
<<<<<<< SEARCH
lines from the program
=======
their replacement
>>>>>>> REPLACE
or reply with the whole program again in a fenced code block.";

/// How the judge answers.
const JUDGE: &str = "You judge takes of a product shot against its brief on meaning and taste only: \
does the shot show what the brief asks for, and does it look good. Reply with the take numbers, best \
first, separated by commas.";

/// The program a reply makes of `program`: its search/replace blocks applied, else its first
/// fenced code block, else the whole reply.
fn revise(program: &str, reply: &str) -> Result<String, Vec<Diagnostic>> {
    let edits: Vec<Edit> = reply
        .split("<<<<<<< SEARCH\n")
        .skip(1)
        .filter_map(|block| {
            let (search, rest) = block.split_once("\n=======\n")?;
            let (replace, _) = rest.split_once("\n>>>>>>> REPLACE")?;
            Some(Edit { search: search.into(), replace: replace.into() })
        })
        .collect();
    if !edits.is_empty() {
        return apply(program, &edits);
    }
    let fenced = reply.split_once("```").and_then(|(_, rest)| {
        let (_, body) = rest.split_once('\n')?;
        Some(body.split_once("```").map_or(body, |(code, _)| code))
    });
    Ok(fenced.unwrap_or(reply).trim().to_owned() + "\n")
}

fn counts(diagnostics: &[Diagnostic]) -> Counts {
    let n = |s: Severity| diagnostics.iter().filter(|d| d.severity == s).count();
    Counts { errors: n(Severity::Error), warnings: n(Severity::Warning) }
}

/// What the writer sees of an attempt: its diagnostics, then its views.
fn feedback(attempt: &Attempt) -> Vec<Part> {
    let found = serde_json::to_string(&attempt.diagnostics).expect("diagnostics serialize");
    let mut parts = vec![Part::Text(if attempt.diagnostics.is_empty() { "No findings.".into() } else { found })];
    parts.extend(attempt.views.iter().map(|(_, png)| Part::Png(png.clone())));
    parts
}

/// Takes without errors first, each group in the judge's order; a take the judge leaves out
/// keeps its place after those it named.
fn rank(judge: &dyn LlmClient, brief: &Brief, takes: Vec<Take>) -> Vec<Take> {
    let mut order: Vec<usize> = vec![];
    if takes.len() > 1 {
        let mut parts = vec![Part::Text(format!("Brief: {}", brief.text))];
        if let Some(png) = &brief.reference {
            parts.extend([Part::Text("Reference:".into()), Part::Png(png.clone())]);
        }
        for (i, take) in takes.iter().enumerate() {
            parts.push(Part::Text(format!("Take {}:", i + 1)));
            parts.extend(take.attempt.views.first().map(|(_, png)| Part::Png(png.clone())));
        }
        let reply = judge.send(JUDGE, &[Message { role: Role::User, parts }]).map(|r| r.text).unwrap_or_default();
        for n in reply.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<usize>().ok()) {
            if (1..=takes.len()).contains(&n) && !order.contains(&(n - 1)) {
                order.push(n - 1);
            }
        }
    }
    let rest: Vec<usize> = (0..takes.len()).filter(|i| !order.contains(i)).collect();
    order.extend(rest);
    let mut slots: Vec<Option<Take>> = takes.into_iter().map(Some).collect();
    let mut ranked: Vec<Take> = order.into_iter().filter_map(|i| slots[i].take()).collect();
    ranked.sort_by_key(|t| counts(&t.attempt.diagnostics).errors > 0);
    ranked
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

/// Ordered by errors, then warnings: fewer is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
}

/// `takes` ranked best first, as `direct` returns them.
pub fn metrics(takes: &[Take]) -> Metrics {
    Metrics {
        best: takes.first().map(|t| counts(&t.attempt.diagnostics)),
        clean_takes: takes.iter().filter(|t| counts(&t.attempt.diagnostics).errors == 0).count(),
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
