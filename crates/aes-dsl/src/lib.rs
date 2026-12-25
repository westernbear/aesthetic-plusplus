//! The DSL front end: Python source in, validated [`Scene`] out.
//!
//! The language is a typed subset of Python, implemented here: `docs/frontend-spec.md` defines
//! it, and the prelude (`python/aesthetic/`) is written in it. A program builds immutable
//! values and binds the final one to `scene`. Nothing in a program touches geometry; a
//! placement names a node and a face, and `aes-scene` resolves it later.
//!
//! | stage        | module     | does                                                      |
//! |--------------|------------|-----------------------------------------------------------|
//! | lex, parse   | `lex`, `parse` | source to the tree in `syntax`                        |
//! | check        | `check`, `ty` | imports, names, types, narrowing                       |
//! | IR generation| `lower`, `eval` | runs the program, returns the JSON of `scene`        |
//! | IR           | `aes_ir`   | `Scene::from_value`, `validate`; `native` is the IR as the language sees it |
//!
//! `builtins` names what every module sees without defining it, for `check` and `eval` alike.
//! `tests/front_end.rs` holds the stage contracts: golden IR for every example, and the lines
//! the checker must reject in `examples/invalid`; `tests/stages.rs` has a row for each rule
//! they do not reach.
pub mod builtins;
pub mod check;
pub mod emit;
pub mod eval;
pub mod lex;
pub mod lower;
pub mod native;
pub mod parse;
pub mod prelude;
pub mod syntax;
pub mod ty;
lalrpop_util::lalrpop_mod!(#[allow(clippy::all, dead_code, unused)] pub parser, "/parser.rs");
use aes_ir::{Diagnostic, Edits, Scene, Severity};
use std::collections::BTreeMap;
/// How deep a value, and so its type, may nest. `check` refuses a deeper type and `eval` a
/// deeper value, so comparing, lowering and dropping one recurse this deep at most.
pub const MAX_NESTING: u32 = 100;
use prelude::Prelude;
aes_ir::codes! {
    TYPE_ERROR = "DSL001" Error "Type error" "Match the signatures in the language reference; units are cm(), deg(), s() calls.";
    FORBIDDEN_IMPORT = "DSL002" Error "Import not allowed" "Import only `aesthetic` (as ae) and `math`.";
    RUNTIME_ERROR = "DSL003" Error "The program raised an exception" "Fix the value the message and line point at.";
    LIMIT_EXCEEDED = "DSL004" Error "Step, depth or size budget exceeded" "Build fewer values; every loop must end.";
    NO_SCENE = "DSL005" Error "No `scene` value" "Bind the result of ae.scene(...), or of ae.edit(...) on a scene the program is given, to the module-level name `scene`.";
    NON_FINITE = "DSL006" Error "NaN or infinite number" "Check divisions and math calls; every number must be finite.";
    SYNTAX_ERROR = "DSL007" Error "Syntax error" "Use only the constructs the language has; the message names the one that is not.";
}
/// The longest program `compile` takes. The nesting limits bound how deep one line can make a
/// stage recurse; this bounds what a program's length adds (a chain of classes, of function
/// defaults), and how long checking can take.
pub const MAX_SOURCE: usize = 32 << 10;
/// `compile` runs on a thread of its own with this stack, enough for the deepest recursion the
/// limits allow, whatever the caller's stack.
const STACK: usize = 256 << 20;

/// Compiles a program: `lex`, `parse`, `check`, `lower`, then `Scene::from_value` (`IR005`,
/// `IR006`) and `Scene::validate`, with `locate` giving the findings that have no line one.
pub fn compile(source: &str) -> Result<Scene, Vec<Diagnostic>> {
    compile_on(source, &BTreeMap::new())
}

/// `compile` for a program that may be changes (`ae.edit`) to one of `bases`, by its name.
pub fn compile_on(source: &str, bases: &BTreeMap<String, Scene>) -> Result<Scene, Vec<Diagnostic>> {
    if source.len() > MAX_SOURCE {
        let message = format!("the program is {} bytes; the limit is {MAX_SOURCE}", source.len());
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    std::thread::scope(|s| {
        let stages = std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, || stages(source, bases));
        stages.expect("a thread can start").join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The scene a program's value is; where it is changes, the base with them made.
fn made(lowered: lower::Lowered, bases: &BTreeMap<String, Scene>) -> Result<Scene, Vec<Diagnostic>> {
    let edits = match lowered {
        lower::Lowered::Scene(v) => return Scene::from_value(v),
        lower::Lowered::Edits(v) => Edits::from_value(v)?,
    };
    let base = bases.get(&edits.base).ok_or_else(|| {
        let known: Vec<&str> = bases.keys().map(String::as_str).collect();
        let message = format!("there is no scene `{}` to edit here, only [{}]", edits.base, known.join(", "));
        vec![Diagnostic::new(&NO_SCENE, None, message)]
    })?;
    edits.apply(base)
}

fn stages(source: &str, bases: &BTreeMap<String, Scene>) -> Result<Scene, Vec<Diagnostic>> {
    let prelude = Prelude::load()?;
    let main = parse::parse(&lex::lex(source)?, source)?;
    let lowered = lower::lower(&check::check(&main, &prelude, source)?, source);
    let mut found = match lowered.and_then(|l| made(l, bases)) {
        Ok(scene) => {
            let found = scene.validate();
            if found.iter().all(|d| d.severity != Severity::Error) {
                return Ok(scene);
            }
            found
        }
        Err(found) => found,
    };
    locate(source, &mut found);
    Err(found)
}
/// Gives each diagnostic without a `line` the first program line that holds the id in its
/// `at` as a string literal. `#overlays/title` looks for `title`; a section key alone has no
/// line.
pub fn locate(source: &str, diags: &mut [Diagnostic]) {
    for d in diags {
        let id = match d.at.as_deref() {
            Some(at) if at.starts_with('#') => at.split_once('/').map(|(_, id)| id),
            at => at,
        };
        d.line = d.line.or_else(|| {
            let id = id?;
            let quoted = [format!("\"{id}\""), format!("'{id}'")];
            source.lines().position(|l| quoted.iter().any(|q| l.contains(q.as_str()))).map(|i| i as u32 + 1)
        });
    }
}
