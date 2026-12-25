//! `emit` writes a scene back as a program that compiles to the same scene.
use aes_ir::{Angle, Length, Material, Modifier, NodeKind, Placement, Scene};
use aesthetic_plusplus_dsl::{compile, compile_on, emit::emit, emit::outline};
use std::collections::BTreeMap;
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

fn golden(name: &str) -> Scene {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../examples/golden/{name}.json"));
    Scene::from_value(serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()).unwrap()
}

#[test]
fn an_outline_changes_nothing_and_stays_short() {
    let mut scene = golden("serum_reveal");
    let small = outline("shot", &scene);
    assert_eq!(compile_on(&small, &bases(&scene)).unwrap_or_else(|e| panic!("{e:#?}\n{small}")), scene);
    // Nodes past what fits are named, not written.
    let one = scene.nodes[0].clone();
    for i in 0..2000 {
        let mut n = one.clone();
        n.id.0 = format!("copy_{i}");
        n.voids.clear();
        if let NodeKind::Group { children } = &mut n.kind {
            children.clear();
        }
        n.placement =
            Some(Placement::At { position: [Length(i as f64), Length(0.0), Length(0.0)], rotation: [Angle(0.0); 3] });
        scene.nodes.push(n);
    }
    assert!(emit(&scene).len() > 32 << 10);
    let big = outline("shot", &scene);
    assert!(big.len() < 16 << 10 && big.contains("more of its"), "{}", big.len());
    assert_eq!(compile_on(&big, &bases(&scene)).unwrap_or_else(|e| panic!("{e:#?}\n{big}")), scene);
}

fn bases(scene: &Scene) -> BTreeMap<String, Scene> {
    BTreeMap::from([("shot".to_owned(), scene.clone())])
}

#[test]
fn edits_change_what_they_name() {
    let base = golden("serum_reveal");
    let hero = &base.nodes.iter().find(|n| n.id.0 == "hero").unwrap().id;
    let run = |args: &str| {
        let src =
            format!("import aesthetic as ae\nfrom aesthetic.units import cm, deg\nscene = ae.edit(\"shot\", {args})\n");
        compile_on(&src, &bases(&base))
    };
    let made = run("poses=[ae.pose(\"hero\", position=(cm(1), cm(2), cm(3)), stretch=(1.0, 2.0, 1.0))], \
                    wear=[ae.wear(\"hero\", ae.mat.DEFAULT)], lens=cm(5), \
                    nodes=[ae.at(ae.geo.sphere(\"ball\", cm(1)), (cm(9), cm(9), cm(9)))]")
    .unwrap();
    let mut want = base.clone();
    let node = want.nodes.iter_mut().find(|n| n.id == *hero).unwrap();
    let turned = match &node.placement {
        Some(Placement::At { rotation, .. }) => *rotation,
        _ => [Angle(0.0); 3],
    };
    node.placement = Some(Placement::At { position: [Length(0.01), Length(0.02), Length(0.03)], rotation: turned });
    node.modifiers.push(Modifier::Stretch { by: [1.0, 2.0, 1.0] });
    node.material = Some(Material::DEFAULT);
    want.look.lens = Length(0.05);
    want.nodes.push(made.nodes.last().unwrap().clone());
    assert_eq!(made.nodes.last().unwrap().id.0, "ball");
    assert_eq!(made, want);

    let codes = |r: Result<Scene, Vec<aes_ir::Diagnostic>>| -> Vec<String> {
        r.unwrap_err().iter().map(|d| d.code.to_string()).collect()
    };
    assert_eq!(
        codes(run("poses=[ae.pose(\"nobody\")], weigh=[ae.weigh(\"pedestal\", {\"smile\": 1.0})]")),
        ["IR009", "IR009"]
    );
    // The result is a scene like any other: the hero stood on what is gone.
    assert_eq!(codes(run("remove=[\"pedestal\"]")), ["IR003"]);
    assert_eq!(codes(compile("import aesthetic as ae\nscene = ae.edit(\"shot\")\n")), ["DSL005"]);
}
