//! The front end's contracts. Golden IR was produced by the reference implementation this
//! front end replaces; a program must still compile to exactly that scene.
use aes_ir::{Scene, canonical_json};
use aesthetic_plusplus_dsl::compile;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Each program with the golden JSON beside it.
fn programs() -> Vec<(PathBuf, PathBuf)> {
    let mut v: Vec<_> = std::fs::read_dir(root().join("examples"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "py"))
        .map(|p| {
            let golden = root().join("examples/golden").join(p.file_stem().unwrap()).with_extension("json");
            (p, golden)
        })
        .collect();
    assert!(!v.is_empty());
    v.push((
        root().join("crates/aes-dsl/tests/every_builder.py"),
        root().join("crates/aes-dsl/tests/every_builder.json"),
    ));
    v
}

fn golden(path: &Path) -> Scene {
    let value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    Scene::from_value(value).unwrap_or_else(|e| panic!("{}: {e:?}", path.display()))
}

#[test]
fn goldens_are_valid_scenes() {
    for (_, path) in programs() {
        let scene = golden(&path);
        assert_eq!(scene.validate(), vec![], "{}", path.display());
        let again: Scene = serde_json::from_str(&canonical_json(&scene)).unwrap();
        assert_eq!(again, scene, "{}", path.display());
    }
}

#[test]
fn programs_compile_to_their_goldens() {
    for (program, path) in programs() {
        let scene = compile(&std::fs::read_to_string(&program).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e:?}", program.display()));
        assert_eq!(canonical_json(&scene), canonical_json(&golden(&path)), "{}", program.display());
    }
}

#[test]
fn type_checker_rejects_exactly_the_marked_lines() {
    let source = std::fs::read_to_string(root().join("examples/invalid/type_errors.py")).unwrap();
    let marked: Vec<u32> =
        source.lines().enumerate().filter(|(_, l)| l.ends_with("# error")).map(|(i, _)| i as u32 + 1).collect();
    let found = compile(&source).expect_err("the program has type errors");
    assert!(found.iter().all(|d| d.code == "DSL001"), "{found:?}");
    let mut lines: Vec<u32> = found.iter().map(|d| d.line.expect("a line")).collect();
    lines.dedup();
    assert_eq!(lines, marked);
}

/// A builder no program calls is a builder no golden covers.
#[test]
fn every_builder_calls_every_public_function() {
    let program = std::fs::read_to_string(root().join("crates/aes-dsl/tests/every_builder.py")).unwrap();
    let called = |name: &str| {
        program
            .match_indices(&format!("{name}("))
            .any(|(i, _)| !program[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    };
    let mut missing = vec![];
    for (_, source) in aesthetic_plusplus_dsl::prelude::MODULES {
        for line in source.lines() {
            let Some(rest) = line.strip_prefix("def ") else { continue };
            let name = &rest[..rest.find(['(', '[']).unwrap()];
            if !name.starts_with('_') && !called(name) {
                missing.push(name.to_string());
            }
        }
    }
    assert!(missing.is_empty(), "every_builder.py never calls {missing:?}");
}

#[test]
fn every_prelude_file_is_loaded() {
    let dir = root().join("crates/aes-dsl/python/aesthetic");
    let mut on_disk: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    on_disk.sort();
    let mut loaded: Vec<String> = aesthetic_plusplus_dsl::prelude::MODULES
        .iter()
        .map(|(name, _)| name.strip_prefix("aesthetic.").map_or("__init__.py".into(), |m| format!("{m}.py")))
        .collect();
    loaded.sort();
    assert_eq!(loaded, on_disk);
}
