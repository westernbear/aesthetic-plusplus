//! The DSL front end: Python source in, validated [`Scene`] or [`CompScene`] out.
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
use aes_ir::{CompScene, Diagnostic, Edits, Scene, Severity};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
/// How deep a value, and so its type, may nest. `check` refuses a deeper type and `eval` a
/// deeper value, so comparing, lowering and dropping one recurse this deep at most.
pub const MAX_NESTING: u32 = 100;
use prelude::Prelude;
aes_ir::codes! {
    TYPE_ERROR = "DSL001" Error "Type error" "Match the signatures in the language reference; units are cm(), deg(), s() calls.";
    FORBIDDEN_IMPORT = "DSL002" Error "Import not allowed" "Import only `aesthetic` (as ae), `math`, or local sibling modules in the program's folder.";
    RUNTIME_ERROR = "DSL003" Error "The program raised an exception" "Fix the value the message and line point at.";
    LIMIT_EXCEEDED = "DSL004" Error "Step, depth or size budget exceeded" "Build fewer values; every loop must end.";
    NO_SCENE = "DSL005" Error "No `scene` value" "Bind the result of ae.scene(...), ae.comp(...), or ae.edit(...) on a scene the program is given, to the module-level name `scene`.";
    NON_FINITE = "DSL006" Error "NaN or infinite number" "Check divisions and math calls; every number must be finite.";
    SYNTAX_ERROR = "DSL007" Error "Syntax error" "Use only the constructs the language has; the message names the one that is not.";
}
/// The longest single-shot 3D program `compile` takes. The nesting limits bound how deep one line
/// can make a stage recurse; this bounds what a program's length adds and how long checking takes.
pub const MAX_SOURCE: usize = 32 << 10;
/// Total source budget for multi-shot compositions and modular multi-file programs compiled with
/// [`compile_program`], [`compile_comp`], [`compile_with_modules`] or [`compile_file`].
pub const MAX_COMP_SOURCE: usize = 512 << 10;
/// Maximum number of local sibling modules loaded from a program's directory.
const MAX_LOCAL_MODULES: usize = 64;
/// `compile` runs on a thread of its own with this stack, enough for the deepest recursion the
/// limits allow, whatever the caller's stack.
const STACK: usize = 256 << 20;

/// What a DSL program compiles to: either a 3D [`Scene`] (`ae.scene` / `ae.edit`) or a 2D/hybrid
/// [`CompScene`] (`ae.comp`).
#[derive(Debug, Clone, PartialEq)]
pub enum Compiled {
    Scene(Box<Scene>),
    Comp(Box<CompScene>),
}

/// Compiles a 3D scene program: `lex`, `parse`, `check`, `lower`, then `Scene::from_value`
/// (`IR005`, `IR006`) and `Scene::validate`, with `locate` giving the findings that have no line
/// one.
pub fn compile(source: &str) -> Result<Scene, Vec<Diagnostic>> {
    compile_on(source, &BTreeMap::new())
}

/// `compile` for a 3D program that may be changes (`ae.edit`) to one of `bases`, by its name.
pub fn compile_on(source: &str, bases: &BTreeMap<String, Scene>) -> Result<Scene, Vec<Diagnostic>> {
    if source.len() > MAX_SOURCE {
        let message = format!("the program is {} bytes; the limit is {MAX_SOURCE}", source.len());
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    match compile_inner(source, &BTreeMap::new(), bases)? {
        Compiled::Scene(scene) => Ok(*scene),
        Compiled::Comp(_) => Err(vec![Diagnostic::new(
            &NO_SCENE,
            None,
            "`scene` is CompScene, not the result of ae.scene(...) or ae.edit(...); use compile_program or compile_comp",
        )]),
    }
}

/// Compiles any program (`ae.scene`, `ae.edit`, or `ae.comp`) with the composition source budget.
pub fn compile_program(source: &str, bases: &BTreeMap<String, Scene>) -> Result<Compiled, Vec<Diagnostic>> {
    compile_with_modules(source, &BTreeMap::new(), bases)
}

/// Compiles a composition program (`ae.comp`).
pub fn compile_comp(source: &str) -> Result<CompScene, Vec<Diagnostic>> {
    match compile_program(source, &BTreeMap::new())? {
        Compiled::Comp(comp) => Ok(*comp),
        Compiled::Scene(_) => {
            Err(vec![Diagnostic::new(&NO_SCENE, None, "`scene` is Scene, not the result of ae.comp(...)")])
        }
    }
}

/// Compiles a program alongside sandboxed in-memory local modules (`module_name -> source`).
pub fn compile_with_modules(
    source: &str,
    modules: &BTreeMap<String, String>,
    bases: &BTreeMap<String, Scene>,
) -> Result<Compiled, Vec<Diagnostic>> {
    for key in modules.keys() {
        if !valid_module_key(key) {
            return Err(vec![Diagnostic::new(
                &FORBIDDEN_IMPORT,
                None,
                format!("`{key}` is not an allowed local module name"),
            )]);
        }
    }
    if modules.len() > MAX_LOCAL_MODULES {
        let message = format!("the program has {} local modules; the limit is {MAX_LOCAL_MODULES}", modules.len());
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    let total: usize = source.len() + modules.values().map(String::len).sum::<usize>();
    if total > MAX_COMP_SOURCE {
        let message = format!("the program and its modules are {total} bytes; the limit is {MAX_COMP_SOURCE}");
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    compile_inner(source, modules, bases)
}

/// Compiles a `.py` program on disk, discovering only the local sibling `.py` modules transitively
/// imported by the program (confined to the program's directory; symlinks escaping it or looping
/// are ignored, and unrelated `.py` files are never read or parsed).
pub fn compile_file(path: &Path, bases: &BTreeMap<String, Scene>) -> Result<Compiled, Vec<Diagnostic>> {
    let meta = std::fs::metadata(path)
        .map_err(|e| vec![Diagnostic::new(&RUNTIME_ERROR, None, format!("{}: {e}", path.display()))])?;
    if meta.len() > MAX_COMP_SOURCE as u64 {
        let message = format!("the program is {} bytes; the limit is {MAX_COMP_SOURCE}", meta.len());
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    let source = std::fs::read_to_string(path)
        .map_err(|e| vec![Diagnostic::new(&RUNTIME_ERROR, None, format!("{}: {e}", path.display()))])?;
    if source.len() > MAX_COMP_SOURCE {
        let message = format!("the program is {} bytes; the limit is {MAX_COMP_SOURCE}", source.len());
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let root = dir.canonicalize().ok();
    let main_canon = path.canonicalize().ok();
    std::thread::scope(|s| {
        let work = std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, || {
            let main = parse::parse(&lex::lex(&source)?, &source)?;
            let mut modules = BTreeMap::new();
            if let Some(root) = &root {
                collect_imported_modules(root, main_canon.as_deref(), &main, source.len(), &mut modules)?;
            }
            stages_parsed(&source, &main, &modules, bases)
        });
        work.expect("a thread can start").join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn valid_module_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(name, "aesthetic" | "math" | "typing" | "os" | "sys" | "random" | "time" | "datetime")
}

fn valid_module_key(key: &str) -> bool {
    !key.is_empty() && key.split('.').all(valid_module_ident)
}

/// Collects candidate dotted module names referenced by `import` and `from ... import ...` statements.
fn collect_stmt_imports(stmts: &[syntax::Stmt], out: &mut Vec<String>) {
    fn push_prefixes(dotted: &str, out: &mut Vec<String>) {
        let mut prefix = String::new();
        for seg in dotted.split('.') {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(seg);
            out.push(prefix.clone());
        }
    }
    for s in stmts {
        match &s.kind {
            syntax::StmtKind::Import(aliases) => {
                for a in aliases {
                    push_prefixes(&a.name, out);
                }
            }
            syntax::StmtKind::ImportFrom { module, names } => {
                push_prefixes(module, out);
                for a in names {
                    out.push(format!("{module}.{}", a.name));
                }
            }
            syntax::StmtKind::Def(def) => collect_stmt_imports(&def.body, out),
            syntax::StmtKind::Class(c) => collect_stmt_imports(&c.body, out),
            syntax::StmtKind::If { body, orelse, .. } => {
                collect_stmt_imports(body, out);
                collect_stmt_imports(orelse, out);
            }
            syntax::StmtKind::For { body, .. } => collect_stmt_imports(body, out),
            _ => {}
        }
    }
}

/// Reads `file` only after checking its metadata length fits within the remaining source budget.
fn read_bounded(file: &Path, total_bytes: &mut usize) -> Result<Option<String>, Vec<Diagnostic>> {
    let Ok(meta) = std::fs::metadata(file) else { return Ok(None) };
    if !meta.is_file() {
        return Ok(None);
    }
    let len = meta.len();
    if len > MAX_COMP_SOURCE as u64 || total_bytes.saturating_add(len as usize) > MAX_COMP_SOURCE {
        let would = (*total_bytes as u64).saturating_add(len);
        let message = format!("the program and its modules are {would} bytes; the limit is {MAX_COMP_SOURCE}");
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    let Ok(text) = std::fs::read_to_string(file) else { return Ok(None) };
    *total_bytes = total_bytes.saturating_add(text.len());
    if *total_bytes > MAX_COMP_SOURCE {
        let message = format!("the program and its modules are {} bytes; the limit is {MAX_COMP_SOURCE}", *total_bytes);
        return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
    }
    Ok(Some(text))
}

/// Transitively loads only the local user modules imported starting from `main`'s AST.
fn collect_imported_modules(
    root: &Path,
    main_file: Option<&Path>,
    main: &syntax::Module,
    mut total_bytes: usize,
    out: &mut BTreeMap<String, String>,
) -> Result<(), Vec<Diagnostic>> {
    let mut initial = vec![];
    collect_stmt_imports(&main.body, &mut initial);
    let mut queue: VecDeque<String> = initial.into_iter().collect();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);

    while let Some(mod_name) = queue.pop_front() {
        if !seen_names.insert(mod_name.clone()) || !valid_module_key(&mod_name) {
            continue;
        }
        let segs: Vec<&str> = mod_name.split('.').collect();
        // Walk parent directory segments while guarding against symlink escapes and cycles.
        let mut chain: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);
        let mut cur = root.to_path_buf();
        let mut parent_ok = true;
        for &seg in &segs[..segs.len() - 1] {
            cur.push(seg);
            let Ok(canon) = cur.canonicalize() else {
                parent_ok = false;
                break;
            };
            if !canon.starts_with(root) || !canon.is_dir() || !chain.insert(canon) {
                parent_ok = false;
                break;
            }
        }
        if !parent_ok {
            continue;
        }
        let last = segs[segs.len() - 1];
        let pkg_dir = cur.join(last);
        let mod_file = cur.join(format!("{last}.py"));

        let loaded_text: Option<String> = if let Ok(canon_dir) = pkg_dir.canonicalize()
            && canon_dir.starts_with(root)
            && canon_dir.is_dir()
            && chain.insert(canon_dir.clone())
        {
            if !seen_dirs.insert(canon_dir) {
                continue;
            }
            let init = pkg_dir.join("__init__.py");
            if let Ok(init_canon) = init.canonicalize()
                && init_canon.starts_with(root)
                && main_file.is_none_or(|m| m != init_canon)
                && let Some(text) = read_bounded(&init, &mut total_bytes)?
            {
                Some(text)
            } else {
                // Namespace package so `from pkg import sub` works cleanly without __init__.py.
                Some(String::new())
            }
        } else if let Ok(file_canon) = mod_file.canonicalize()
            && file_canon.starts_with(root)
            && file_canon.is_file()
            && main_file.is_none_or(|m| m != file_canon)
        {
            read_bounded(&mod_file, &mut total_bytes)?
        } else {
            None
        };

        let Some(text) = loaded_text else { continue };
        if out.len() >= MAX_LOCAL_MODULES {
            let message = format!("the program has more than {MAX_LOCAL_MODULES} local modules");
            return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
        }
        if let Ok(tokens) = lex::lex(&text)
            && let Ok(parsed) = parse::parse(&tokens, &text)
        {
            let mut next_imports = vec![];
            collect_stmt_imports(&parsed.body, &mut next_imports);
            queue.extend(next_imports);
        }
        out.insert(mod_name, text);
    }
    Ok(())
}

fn compile_inner(
    source: &str,
    modules: &BTreeMap<String, String>,
    bases: &BTreeMap<String, Scene>,
) -> Result<Compiled, Vec<Diagnostic>> {
    std::thread::scope(|s| {
        let stages = std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, || stages(source, modules, bases));
        stages.expect("a thread can start").join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The scene or composition a program's value is; where it is changes, the base with them made.
fn made(lowered: lower::Lowered, bases: &BTreeMap<String, Scene>) -> Result<Compiled, Vec<Diagnostic>> {
    let edits = match lowered {
        lower::Lowered::Scene(v) => return Scene::from_value(v).map(|s| Compiled::Scene(Box::new(s))),
        lower::Lowered::Comp(v) => return CompScene::from_value(v).map(|c| Compiled::Comp(Box::new(c))),
        lower::Lowered::Edits(v) => Edits::from_value(v)?,
    };
    let base = bases.get(&edits.base).ok_or_else(|| {
        let known: Vec<&str> = bases.keys().map(String::as_str).collect();
        let message = format!("there is no scene `{}` to edit here, only [{}]", edits.base, known.join(", "));
        vec![Diagnostic::new(&NO_SCENE, None, message)]
    })?;
    edits.apply(base).map(|s| Compiled::Scene(Box::new(s)))
}

fn stages(
    source: &str,
    modules: &BTreeMap<String, String>,
    bases: &BTreeMap<String, Scene>,
) -> Result<Compiled, Vec<Diagnostic>> {
    let main = parse::parse(&lex::lex(source)?, source)?;
    stages_parsed(source, &main, modules, bases)
}

fn stages_parsed(
    source: &str,
    main: &syntax::Module,
    modules: &BTreeMap<String, String>,
    bases: &BTreeMap<String, Scene>,
) -> Result<Compiled, Vec<Diagnostic>> {
    let prelude = if modules.is_empty() { Prelude::load()? } else { Prelude::load_with_user(modules)? };
    let lowered = lower::lower(&check::check(main, &prelude, source)?, source);
    let mut found = match lowered.and_then(|l| made(l, bases)) {
        Ok(Compiled::Scene(scene)) => {
            if source.len() > MAX_SOURCE {
                let message = format!("the program is {} bytes; the limit is {MAX_SOURCE}", source.len());
                return Err(vec![Diagnostic::new(&LIMIT_EXCEEDED, None, message)]);
            }
            if !modules.is_empty() {
                return Err(vec![Diagnostic::new(
                    &FORBIDDEN_IMPORT,
                    None,
                    "3D `ae.scene` programs must be single-file and cannot import local modules",
                )]);
            }
            let found = scene.validate();
            if found.iter().all(|d| d.severity != Severity::Error) {
                return Ok(Compiled::Scene(scene));
            }
            found
        }
        Ok(Compiled::Comp(comp)) => return Ok(Compiled::Comp(comp)),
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
