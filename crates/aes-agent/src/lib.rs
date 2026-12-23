//! The directing loop and the H1 evaluation.
//! - The LLM writes a program, a backend runs it, and its errors, warnings and draft views
//!   come back.
//! - `CANDIDATES` programs double as the takes. Each gets `REPAIRS` repair turns, then is
//!   written again.
//! - Edits are search/replace blocks. The guard rejects edits that reach outside their
//!   declared scope or into a locked node.

use aes_assets::Registry;
use aes_check::Predicate;
use aes_ir::{Diagnostic, Scene, Severity};
use aes_render::{Gpu, View};
use std::collections::BTreeSet;

mod bpy;
mod llm;

pub use bpy::{BPY_LOSSES, BlenderBpy, import_gltf};
pub use llm::{
    Anthropic, Endpoint, Gemini, LlmClient, Message, OpenAiCompatible, OpenAiResponses, Part, Provider, Reply, Role,
};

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

pub struct Brief {
    pub text: String,
    /// Reference image the look should be measured from.
    pub reference: Option<Vec<u8>>,
    /// Over ids `text` names, which programs in both conditions must use.
    pub predicates: Vec<Predicate>,
    /// The program every take starts from, in the backend's language; None writes from
    /// scratch.
    pub start: Option<String>,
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
/// - With a start program, the brief comes with it and its run, and every program, rewrites
///   included, begins as it.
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
    if let Some(start) = &brief.start {
        let run = engine.attempt(backend, start, &brief.predicates);
        opening.push(Part::Text(format!("Edit this program; its run follows.\n```python\n{start}```")));
        opening.extend(feedback(&run));
    }
    let begin = brief.start.clone().unwrap_or_default();
    let mut takes = vec![];
    for i in 0..CANDIDATES {
        let left = (CANDIDATES - i) as u64;
        let share = Budget { turns: budget.turns / left as u32, tokens: budget.tokens / left };
        let (mut turns, mut tokens) = (0, 0);
        let mut best: Option<(Counts, String, Attempt)> = None;
        'program: while turns < share.turns && tokens < share.tokens {
            let mut messages = vec![Message { role: Role::User, parts: opening.clone() }];
            let mut program = begin.clone();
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

/// How far a take is from a goal scene, over what both hold. None where they share nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Distance {
    /// Mean distance between the rest positions of the nodes both have, in meters, empty
    /// groups left out.
    pub nodes: Option<f64>,
    /// Between the rest camera eyes, in meters.
    pub camera: f64,
    /// Between the rest view directions, eye to target, in radians.
    pub view: f64,
    /// Mean exposure difference of the lights both have, in stops.
    pub exposure: Option<f64>,
    /// Mean angle between those lights' directions (azimuth and elevation), in radians.
    pub direction: Option<f64>,
}

pub fn distance(take: &aes_scene::Resolved, goal: &aes_scene::Resolved) -> Distance {
    let mean = |v: Vec<f64>| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let gap = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    // An empty group holds nothing, so it is at most a point to look at. An imported camera
    // aims at one on the first surface its view ray meets: moving a node moves it, and
    // `view` already measures where the camera looks.
    let empty: Vec<&aes_ir::NodeId> = goal
        .scene
        .walk()
        .into_iter()
        .filter(|(n, _)| matches!(&n.kind, aes_ir::NodeKind::Group { children } if children.is_empty()))
        .map(|(n, _)| &n.id)
        .collect();
    let nodes = goal
        .rest
        .iter()
        .filter(|(id, _)| !empty.contains(id))
        .filter_map(|(id, g)| Some(gap(take.rest.get(id)?.translation, g.translation)))
        .collect();
    let lights: Vec<_> = goal
        .scene
        .look
        .lights
        .iter()
        .filter_map(|g| Some((take.scene.look.lights.iter().find(|l| l.id == g.id)?, g)))
        .collect();
    let toward = |l: &aes_ir::Light| {
        let (az, el) = (l.azimuth.0, l.elevation.0);
        [az.sin() * el.cos(), el.sin(), az.cos() * el.cos()]
    };
    // atan2 keeps small angles exact, where acos of the dot product does not.
    let angle = |a: [f64; 3], b: [f64; 3]| {
        let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        gap(cross, [0.0; 3]).atan2((0..3).map(|i| a[i] * b[i]).sum())
    };
    Distance {
        nodes: mean(nodes),
        camera: gap(take.rest_camera.eye, goal.rest_camera.eye),
        view: {
            let ahead = |c: &aes_scene::CameraPose| std::array::from_fn(|i| c.target[i] - c.eye[i]);
            angle(ahead(&take.rest_camera), ahead(&goal.rest_camera))
        },
        exposure: mean(lights.iter().map(|(t, g)| (t.exposure - g.exposure).abs()).collect()),
        direction: mean(lights.iter().map(|(t, g)| angle(toward(t), toward(g))).collect()),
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
