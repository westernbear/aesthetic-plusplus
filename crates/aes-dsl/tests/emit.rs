//! `emit` writes a scene back as a program that compiles to the same scene.
use aes_ir::Scene;
use aesthetic_plusplus_dsl::{compile, emit::emit};
use std::path::Path;

fn round_trip(scene: &Scene, what: &str) {
    let program = emit(scene);
    let back = compile(&program).unwrap_or_else(|e| panic!("{what}: {e:#?}\n{program}"));
    assert_eq!(&back, scene, "{what}");
}

#[test]
fn every_example_scene_comes_back_from_its_emitted_program() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/golden");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let json = std::fs::read_to_string(&path).unwrap();
        round_trip(&Scene::from_value(serde_json::from_str(&json).unwrap()).unwrap(), &path.display().to_string());
        // Ids that are a keyword or the program's own `scene` get another name.
        let renamed = json.replace("\"hero\"", "\"scene\"").replace("\"pedestal\"", "\"if\"");
        if renamed != json {
            round_trip(&Scene::from_value(serde_json::from_str(&renamed).unwrap()).unwrap(), "renamed");
            seen += 1;
        }
    }
    assert!(seen >= 1);
}

#[test]
fn nodes_and_repeated_materials_are_statements_of_their_own() {
    let json =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/golden/serum_reveal.json"))
            .unwrap();
    let program = emit(&Scene::from_value(serde_json::from_str(&json).unwrap()).unwrap());
    assert!(program.contains("\nhero = Node(") && program.contains("\nscene = Scene("), "{program}");
    assert!(program.lines().filter(|l| l.contains("Node(")).all(|l| !l.starts_with(' ')), "{program}");
    let materials = program.lines().filter(|l| l.contains("= DEFAULT_MATERIAL.replace(")).count();
    assert_eq!(materials, program.matches("DEFAULT_MATERIAL.replace(").count(), "{program}");
}
