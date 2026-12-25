//! `import_gltf` on hand-made exports. The real Blender is exercised by `--features blender`.

use aes_assets::{Glb, Registry, TriMesh};
use aes_ir::{Clip, LightKind, Material, NodeId, NodeKind, Placement, Rgb, Severity, Sky, Tonemap};
use aesthetic_plusplus_agent::import_gltf;
use serde_json::{Value, json};
use std::f64::consts::FRAC_PI_2;

fn registry(name: &str) -> Registry {
    let root = std::env::temp_dir().join(format!("aes-bpy-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    Registry::open(&root).unwrap()
}

/// A unit cube about the origin; its first six triangles are part 0, the rest part `second`.
fn cube(second: u32) -> TriMesh {
    let positions: Vec<[f32; 3]> =
        (0..8).map(|i: u32| [i & 1, (i >> 1) & 1, (i >> 2) & 1].map(|b| b as f32 - 0.5)).collect();
    let triangles = vec![
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    let normals = positions.iter().map(|p| p.map(|c| c * 2.0 / 3f32.sqrt())).collect();
    let parts = (0..12).map(|t| if t < 6 { 0 } else { second }).collect();
    TriMesh { positions, normals, triangles, parts, ..Default::default() }
}

fn sidecar(frames: i64, lights: Value, losses: Value) -> Vec<u8> {
    json!({
        "blender": "4.2.0",
        "fps": 24.0,
        "frame_start": 1,
        "frame_end": frames,
        "resolution": [1920, 1080],
        "shutter": null,
        "camera": "Camera",
        "fstop": 2.8,
        "world": {"color": [0.05, 0.05, 0.05], "strength": 2.0, "lit": true, "seen": true},
        "transparent": false,
        "exposure": 0.5,
        "tonemap": "agx_punchy",
        "lights": lights,
        "losses": losses,
    })
    .to_string()
    .into_bytes()
}

fn camera(g: &mut Glb) -> usize {
    g.push("cameras", json!({"type": "perspective", "perspective": {"yfov": 0.6, "znear": 0.1, "aspectRatio": 1.7778}}))
}

fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() < tol)
}

fn find<'a>(nodes: &'a [aes_ir::Node], id: &str) -> &'a aes_ir::Node {
    nodes.iter().find(|n| n.id.0 == id).unwrap_or_else(|| panic!("no `{id}`"))
}

fn at(node: &aes_ir::Node) -> ([f64; 3], [f64; 3]) {
    match &node.placement {
        Some(Placement::At { position, rotation }) => (position.map(|l| l.0), rotation.map(|a| a.0)),
        other => panic!("`{}` is placed {other:?}", node.id.0),
    }
}

fn bounds(assets: &Registry, node: &aes_ir::Node) -> ([f64; 3], [f64; 3]) {
    let NodeKind::Asset { key, .. } = &node.kind else { panic!("`{}` is not an asset", node.id.0) };
    let mesh = assets.mesh(&key.0).unwrap().mesh;
    mesh.positions.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
        (std::array::from_fn(|k| lo[k].min(f64::from(p[k]))), std::array::from_fn(|k| hi[k].max(f64::from(p[k]))))
    })
}

fn same_material(a: &Material, b: &Material) {
    let fields = |m: &Material| {
        vec![
            m.base_color.0.to_vec(),
            vec![m.base_metalness, m.specular_roughness, m.specular_ior, m.coat_weight, m.coat_roughness],
            vec![m.transmission_weight, m.transmission_depth.0],
            m.transmission_color.0.to_vec(),
            vec![m.geometry_opacity, m.emission_luminance],
        ]
    };
    for (x, y) in fields(a).concat().iter().zip(fields(b).concat()) {
        assert!((x - y).abs() < 1e-5, "{a:?}\n!=\n{b:?}");
    }
}

#[test]
fn a_still_scene_keeps_its_tree_materials_camera_lights_and_look() {
    let red = Material {
        base_color: Rgb([0.6, 0.1, 0.1]),
        base_metalness: 1.0,
        specular_roughness: 0.25,
        coat_weight: 0.5,
        coat_roughness: 0.1,
        ..Material::DEFAULT
    };
    let glass = Material {
        transmission_weight: 1.0,
        transmission_color: Rgb([0.8, 0.9, 0.85]),
        transmission_depth: aes_ir::Length(0.02),
        specular_ior: 1.45,
        specular_roughness: 0.0,
        ..Material::DEFAULT
    };
    let mut g = Glb::default();
    let (m_red, m_glass) = (g.material(&red), g.material(&glass));
    let pedestal = g.mesh(&cube(0), Some(&[m_red]));
    let bottle = g.mesh(&cube(1), Some(&[m_glass, m_red]));
    let cap = g.mesh(&cube(0), Some(&[m_red]));
    let cam = camera(&mut g);
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let nodes = [
        json!({"name": "Pedestal", "mesh": pedestal, "translation": [0.0, 0.25, 0.0], "scale": [2.0, 0.5, 2.0]}),
        json!({"name": "Cap", "mesh": cap, "translation": [0.0, 1.0, 0.0]}),
        json!({"name": "Bottle.001", "mesh": bottle, "children": [1], "translation": [0.5, 0.5, 0.0],
               "rotation": [0.0, s, 0.0, s], "scale": [0.5, 0.5, 0.5]}),
        json!({"name": "3D Text"}),
        json!({"name": "pedestal", "translation": [0.0, 0.0, -3.0]}),
        json!({"name": "Camera", "camera": cam, "translation": [0.0, 0.3, 5.0]}),
    ];
    for n in nodes {
        g.push("nodes", n);
    }
    g.push("scenes", json!({"nodes": [0, 2, 3, 4, 5]}));
    let lights = json!([
        {"name": "Sun", "kind": "SUN", "size": [0.0, 0.0], "angle": 0.01, "energy": 3.0, "color": [1.0, 1.0, 1.0],
         "position": [0.0, 5.0, 0.0], "direction": [0.0, -s, -s]},
        {"name": "Key", "kind": "AREA", "size": [1.0, 0.5], "angle": 0.0, "energy": 100.0, "color": [1.0, 1.0, 1.0],
         "position": [2.0, 2.3, 3.0], "direction": [-0.5773502691896258, -0.5773502691896258, -0.5773502691896258]},
    ]);
    // The key light faces (0, 0.3, 1), the aim: (2, 2, 2) away from it.
    let mut assets = registry("still");
    let mut out = vec![];
    let (scene, sources) =
        import_gltf(&g.finish(), &sidecar(1, lights, json!(["materials"])), &mut assets, &mut out).unwrap();

    let ids: Vec<&str> = scene.nodes.iter().map(|n| n.id.0.as_str()).collect();
    assert_eq!(ids, ["pedestal", "bottle_001", "n3d_text", "pedestal_2", "aim"]);
    let bottle = &sources[&NodeId("bottle_001_1".into())];
    assert_eq!((bottle.name.as_str(), bottle.part), ("Bottle.001", Some(1)));
    assert_eq!(sources[&NodeId("pedestal_2".into())].name, "pedestal");

    // Rest scale is baked into meshes and child offsets.
    let pedestal = find(&scene.nodes, "pedestal");
    assert_eq!(at(pedestal), ([0.0, 0.25, 0.0], [0.0; 3]));
    let (lo, hi) = bounds(&assets, pedestal);
    assert!(close(lo, [-1.0, -0.25, -1.0], 1e-6) && close(hi, [1.0, 0.25, 1.0], 1e-6), "{lo:?} {hi:?}");
    same_material(pedestal.material.as_ref().unwrap(), &red);
    let bottle = find(&scene.nodes, "bottle_001");
    let (position, rotation) = at(bottle);
    assert!(close(position, [0.5, 0.5, 0.0], 1e-6) && close(rotation, [0.0, FRAC_PI_2, 0.0], 1e-6), "{rotation:?}");
    let NodeKind::Group { children } = &bottle.kind else { panic!("the bottle has parts and a child") };
    let members: Vec<&str> = children.iter().map(|n| n.id.0.as_str()).collect();
    assert_eq!(members, ["bottle_001_0", "bottle_001_1", "cap"]);
    same_material(children[0].material.as_ref().unwrap(), &glass);
    let cap = find(children, "cap");
    assert!(close(at(cap).0, [0.0, 0.5, 0.0], 1e-6), "{:?}", at(cap));
    let (lo, hi) = bounds(&assets, cap);
    assert!(close(lo, [-0.25; 3], 1e-6) && close(hi, [0.25; 3], 1e-6));
    assert!(matches!(&find(&scene.nodes, "n3d_text").kind, NodeKind::Group { children } if children.is_empty()));

    // The rest view ray meets the pedestal's front face. glTF holds f32s, hence 1e-6.
    assert!(close(at(find(&scene.nodes, "aim")).0, [0.0, 0.3, 1.0], 1e-6), "{:?}", at(find(&scene.nodes, "aim")));
    let c = &scene.camera;
    assert_eq!((c.id.0.as_str(), c.target.0.as_str()), ("camera", "aim"));
    assert!(c.azimuth.unwrap().0.abs() < 1e-6 && c.elevation.unwrap().0.abs() < 1e-6);
    assert!((c.distance.unwrap().0 - 4.0).abs() < 1e-6);
    let lens = 0.036 / (2.0 * 0.3f64.tan() * 1920.0 / 1080.0);
    assert!((scene.look.lens.0 - lens).abs() < 1e-6, "{} vs {lens}", scene.look.lens.0);

    // Lights stay where Blender put them, white is neutral, and power is in stops.
    let [sun, key] = &scene.look.lights[..] else { panic!("two lights") };
    assert!(matches!(sun.kind, LightKind::Sun { .. }));
    assert_eq!((sun.kelvin, key.kelvin), (6500.0, 6500.0));
    assert!((sun.exposure - 3f64.log2()).abs() < 1e-6, "{}", sun.exposure);
    assert!((sun.elevation.0 - std::f64::consts::FRAC_PI_4).abs() < 1e-6);
    assert!((key.exposure - (100.0 / std::f64::consts::PI).log2()).abs() < 1e-6);
    let LightKind::Area { size, distance, target: None } = &key.kind else { panic!("a softbox at the aim") };
    assert_eq!(size.map(|l| l.0), [1.0, 0.5]);
    let (az, el) = (key.azimuth.0, key.elevation.0);
    let placed = [az.sin() * el.cos(), el.sin(), az.cos() * el.cos()].map(|v| v * distance.0);
    assert!(close([placed[0], placed[1] + 0.3, placed[2] + 1.0], [2.0, 2.3, 3.0], 1e-6), "{placed:?}");

    let look = &scene.look;
    assert_eq!((look.fstop, look.grade.exposure, look.grade.tonemap), (Some(2.8), 0.5, Tonemap::AgxPunchy));
    assert_eq!(look.provenance.preset, "bpy");
    assert!(matches!(&look.environment.sky, Sky::Flat { color } if *color == Rgb([0.05; 3])));
    assert_eq!((look.environment.exposure, look.environment.visible), (1.0, true));
    assert_eq!((scene.output.fps, scene.output.duration.map(|d| d.0)), (24, Some(1.0 / 24.0)));
    assert!(scene.motion.is_none());

    let notes: Vec<(&str, Severity, &str)> =
        out.iter().map(|d| (d.code.as_str(), d.severity, d.message.as_str())).collect();
    assert_eq!(notes, [("BPY001", Severity::Note, "materials")]);
    let mut found = vec![];
    assert!(aes_scene::resolve(&scene, &assets, &mut found).is_some(), "{found:#?}");
    assert!(found.iter().all(|d| d.severity != Severity::Error), "{found:#?}");
    // The DSL condition starts from the same scene, written as a program.
    let program = aes_dsl::emit::emit(&scene);
    assert_eq!(aes_dsl::compile(&program).unwrap_or_else(|e| panic!("{e:#?}\n{program}")), scene);
}

/// Writes an animation of `node`'s `path` with one sample per frame, frames 1–10 at 24 fps.
fn animate(g: &mut Glb, node: usize, path: &str, values: &[Vec<f32>]) -> Value {
    let times: Vec<f32> = (1..=values.len()).map(|f| f as f32 / 24.0).collect();
    let input = g.accessor(&times, 5126, "SCALAR", None, None);
    let kind = if values[0].len() == 4 { "VEC4" } else { "VEC3" };
    let output = g.accessor(&values.concat(), 5126, kind, None, None);
    json!({"input": input, "output": output, "node": node, "path": path})
}

#[test]
fn moving_nodes_and_an_orbiting_camera_come_back_frame_for_frame() {
    let mut g = Glb::default();
    let mat = g.material(&Material::DEFAULT);
    let mesh = g.mesh(&cube(0), Some(&[mat]));
    let cam = camera(&mut g);
    g.push("nodes", json!({"name": "Box", "mesh": mesh, "children": [1]}));
    g.push("nodes", json!({"name": "Lid", "mesh": mesh, "translation": [0.0, 1.0, 0.0]}));
    g.push("nodes", json!({"name": "Camera", "camera": cam}));
    g.push("scenes", json!({"nodes": [0, 2]}));
    // Box: still to frame 4, slides to x = 1 by frame 7, grows to 1.5 by frame 9.
    let x = [0.0, 0.0, 0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0, 1.0, 1.0];
    let s = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.25, 1.5, 1.5];
    // Camera: around (0, 0.5, 0) at 4 m, 0.1 rad a frame, 1.5 m up, looking at it.
    let pivot = [0.0, 0.5, 0.0];
    let eye = |f: usize| [4.0 * (0.1 * f as f64).sin(), 1.5, 4.0 * (0.1 * f as f64).cos()];
    let turn = |f: usize| {
        let e = eye(f);
        let ahead = aes_geom::normalize(aes_geom::sub(pivot, e));
        let right = aes_geom::normalize(aes_geom::cross(ahead, [0.0, 1.0, 0.0]));
        aes_geom::from_axes(right, aes_geom::cross(right, ahead), aes_geom::scale(ahead, -1.0))
    };
    let channels = [
        animate(&mut g, 0, "translation", &x.map(|x| vec![x as f32, 0.0, 0.0])),
        animate(&mut g, 0, "scale", &s.map(|s| vec![s as f32; 3])),
        animate(&mut g, 2, "translation", &(0..10).map(|f| eye(f).map(|v| v as f32).to_vec()).collect::<Vec<_>>()),
        animate(&mut g, 2, "rotation", &(0..10).map(|f| turn(f).map(|v| v as f32).to_vec()).collect::<Vec<_>>()),
    ];
    let samplers: Vec<Value> = channels
        .iter()
        .map(|c| json!({"input": c["input"], "output": c["output"], "interpolation": "LINEAR"}))
        .collect();
    let channels: Vec<Value> = channels
        .iter()
        .enumerate()
        .map(|(i, c)| json!({"sampler": i, "target": {"node": c["node"], "path": c["path"]}}))
        .collect();
    g.push("animations", json!({"channels": channels, "samplers": samplers}));
    let mut assets = registry("moving");
    let mut out = vec![];
    let (scene, _) = import_gltf(&g.finish(), &sidecar(10, json!([]), json!([])), &mut assets, &mut out).unwrap();
    assert!(out.is_empty(), "{out:#?}");

    // Box keys start on frame 4 (index 3), the last before it first moves.
    let Some(Clip::Par { clips }) = &scene.motion else { panic!("motion") };
    let Clip::Delay { by, clip } = &clips[0] else { panic!("keys behind a delay") };
    assert!((by.0 - 3.0 / 24.0).abs() < 1e-12);
    let Clip::Keys { target, position, rotation, scale, .. } = clip.as_ref() else { panic!("keys") };
    assert_eq!((target.0.as_str(), position.len(), rotation.len(), scale.len()), ("box", 6, 0, 6));
    assert!(clips.len() == 2 || clips.len() == 3, "keys, orbit, and a dolly only if the distance moves: {clips:#?}");

    // The aim is the orbit's pivot, and every frame resolves to Blender's pose.
    assert!((scene.camera.distance.unwrap().0 - 17f64.sqrt()).abs() < 1e-5);
    let mut found = vec![];
    let resolved = aes_scene::resolve(&scene, &assets, &mut found).unwrap_or_else(|| panic!("{found:#?}"));
    assert!(found.iter().all(|d| d.severity != Severity::Error), "{found:#?}");
    for f in 0..10 {
        let frame = resolved.at(f as f64 / 24.0);
        let world = |id: &str| frame.nodes[&NodeId(id.into())].0;
        let lid = world("lid").apply([0.0; 3]);
        assert!(close(world("box_0").apply([0.0; 3]), [x[f], 0.0, 0.0], 1e-6), "frame {f}");
        assert!(close(lid, [x[f], s[f], 0.0], 1e-6), "frame {f}: lid at {lid:?}");
        assert!(close(frame.camera.eye, eye(f), 1e-5), "frame {f}: {:?} vs {:?}", frame.camera.eye, eye(f));
        assert!(close(frame.camera.target, pivot, 1e-5), "frame {f}");
    }
}

#[test]
fn an_export_that_cannot_be_read_or_has_no_camera_is_an_error() {
    let mut assets = registry("broken");
    let mut out = vec![];
    assert!(import_gltf(b"not glTF", &sidecar(1, json!([]), json!([])), &mut assets, &mut out).is_none());
    assert_eq!(out[0].code, "BPY002");
    let mut g = Glb::default();
    g.push("nodes", json!({"name": "Empty"}));
    g.push("scenes", json!({"nodes": [0]}));
    let mut out = vec![];
    assert!(import_gltf(&g.finish(), &sidecar(1, json!([]), json!([])), &mut assets, &mut out).is_none());
    assert!(out[0].code == "BPY002" && out[0].message.contains("no camera"), "{out:#?}");
    let mut g = Glb::default();
    let cam = camera(&mut g);
    g.push("nodes", json!({"name": "Camera", "camera": cam}));
    g.push("scenes", json!({"nodes": [0]}));
    let mut out = vec![];
    let long = sidecar(24 * 3600, json!([]), json!([]));
    assert!(import_gltf(&g.finish(), &long, &mut assets, &mut out).is_none());
    assert_eq!(out[0].code, "SLV007");
}
