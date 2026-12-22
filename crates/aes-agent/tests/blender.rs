//! `BlenderBpy` against a real Blender: `AES_BLENDER`, else `blender` on PATH.
#![cfg(feature = "blender")]

use aes_assets::Registry;
use aes_ir::{Clip, Diagnostic, NodeKind, Severity};
use aesthetic_plusplus_agent::{BPY_LOSSES, BlenderBpy, Brief, SceneBackend};
use std::path::PathBuf;

fn blender() -> BlenderBpy {
    let path = std::env::var_os("AES_BLENDER").map_or_else(|| PathBuf::from("blender"), PathBuf::from);
    BlenderBpy::spawn(&path).expect("a Blender to run")
}

fn registry() -> Registry {
    let root = std::env::temp_dir().join(format!("aes-blender-test-{}", std::process::id()));
    Registry::open(&root).unwrap()
}

const SHOT: &str = r#"import bpy, math
scene = bpy.context.scene
scene.frame_start, scene.frame_end = 1, 24
bpy.ops.mesh.primitive_plane_add(size=4)
bpy.context.object.name = "Floor"
bpy.ops.mesh.primitive_cube_add(size=0.5, location=(0, 0, 0.25))
box = bpy.context.object
box.name = "Box"
box.keyframe_insert("rotation_euler", frame=1)
box.rotation_euler[2] = math.pi / 2
box.keyframe_insert("rotation_euler", frame=24)
bpy.ops.object.light_add(type="AREA", location=(1.5, -1.5, 2))
key = bpy.context.object
key.data.energy = 200
key.rotation_euler = (math.radians(50), 0, math.radians(45))
bpy.ops.object.camera_add(location=(0, -3, 1), rotation=(math.radians(80), 0, 0))
scene.camera = bpy.context.object
"#;

#[test]
fn a_program_comes_back_as_a_scene_with_blender_names() {
    let mut bpy = blender();
    let brief = Brief { text: "a box turns".into(), reference: None, predicates: vec![], start: None };
    let language = bpy.language(&brief);
    assert!(BPY_LOSSES.iter().all(|(_, text)| language.contains(text)));

    let mut assets = registry();
    let mut out = vec![];
    let scene = bpy.scene(SHOT, &mut assets, &mut out).unwrap_or_else(|| panic!("{out:#?}"));
    assert!(out.iter().all(|d| d.severity == Severity::Note), "{out:#?}");
    let ids: Vec<&str> = scene.nodes.iter().map(|n| n.id.0.as_str()).collect();
    assert!(ids.contains(&"floor") && ids.contains(&"box"), "{ids:?}");
    assert!(scene.nodes.iter().any(|n| n.id.0 == "box" && matches!(n.kind, NodeKind::Asset { .. })));
    let Some(Clip::Par { clips }) = &scene.motion else { panic!("the box turns") };
    assert!(clips.iter().any(|c| matches!(c, Clip::Delay { clip, .. } if matches!(clip.as_ref(), Clip::Keys { target, rotation, .. } if target.0 == "box" && !rotation.is_empty()))));
    assert_eq!(scene.look.lights.len(), 1);
    assert_eq!(scene.output.duration.map(|d| (d.0 * 24.0).round()), Some(24.0));
    let mut found = vec![];
    assert!(aes_scene::resolve(&scene, &assets, &mut found).is_some(), "{found:#?}");

    let mut diags = vec![Diagnostic::new(&aes_check::FLOATING, Some("box".into()), "`box` floats")];
    bpy.explain(SHOT, &mut diags);
    assert_eq!((diags[0].at.as_deref(), diags[0].line, diags[0].hint.as_deref()), (Some("Box"), Some(8), None));
    assert_eq!(diags[0].message, "`Box` floats");
}

#[test]
fn an_exception_is_bpy002_at_its_line_and_blender_carries_on() {
    let mut bpy = blender();
    let mut assets = registry();
    let mut out = vec![];
    assert!(bpy.scene("import bpy\nx = 1\nraise ValueError('no')\n", &mut assets, &mut out).is_none());
    assert_eq!((out[0].code.as_str(), out[0].line), ("BPY002", Some(3)));
    assert!(out[0].message.contains("ValueError"), "{}", out[0].message);
    let mut out = vec![];
    assert!(bpy.scene("import bpy\n", &mut assets, &mut out).is_none());
    assert!(out[0].message.contains("no camera"), "{out:#?}");
    let mut out = vec![];
    assert!(bpy.scene(SHOT, &mut assets, &mut out).is_some(), "{out:#?}");
}

/// With `AES_BLENDERGYM` set to the task file `eval/blendergym/fetch.sh` writes: each start
/// scene Blender gives back compiles again from the program `emit` writes of it. Scenes the
/// import rejects, and programs over the DSL's limits, are printed; `aes eval` skips those
/// tasks.
#[test]
fn blendergym_start_scenes_come_back_from_their_emitted_programs() {
    let Some(file) = std::env::var_os("AES_BLENDERGYM").map(PathBuf::from) else { return };
    let tasks: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let (mut bpy, mut assets) = (blender(), registry());
    let mut skipped = vec![];
    for task in &tasks {
        let start = file.parent().unwrap().join(task["start"].as_str().unwrap());
        let mut found = vec![];
        let Some(scene) = bpy.scene(&std::fs::read_to_string(start).unwrap(), &mut assets, &mut found) else {
            skipped.push((task["id"].clone(), found));
            continue;
        };
        let program = aes_dsl::emit::emit(&scene);
        match aes_dsl::compile(&program) {
            Ok(back) => assert_eq!(back, scene, "{}", task["id"]),
            Err(e) if e.iter().all(|d| d.code == "DSL004") => skipped.push((task["id"].clone(), e)),
            Err(e) => panic!("{}: {e:#?}", task["id"]),
        }
        eprintln!("{}: {} bytes", task["id"], program.len());
    }
    eprintln!("{} of {} start scenes imported; skipped: {skipped:#?}", tasks.len() - skipped.len(), tasks.len());
}
