mod mock;

use aes_ir::{Channel, ImageKey, Mapping, Material, Rgb, Scene, TexParam, Texture};
use aesthetic_plusplus_assets::{
    Asset, BlendShape, ImageTo3d, Kind, License, Meshy, Registry, TRIPO_MODEL, TriMesh, Tripo, write_glb, write_morphs,
};
use std::path::PathBuf;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aes-assets-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// One triangle in the XZ plane at height `y`, its vertices offset by `x`.
fn tri(mesh: &mut TriMesh, x: f32, y: f32) {
    let base = mesh.positions.len() as u32;
    mesh.positions.extend([[x, y, 0.0], [x + 1.0, y, 0.0], [x, y, 1.0]]);
    mesh.normals.extend([[0.0, 1.0, 0.0]; 3]);
    mesh.triangles.push([base, base + 1, base + 2]);
    mesh.parts.push(0);
}

fn mesh_asset(parts: &[&str]) -> Asset {
    Asset {
        kind: Kind::Mesh,
        license: License::Cc0,
        source: "test".into(),
        parts: parts.iter().map(|p| p.to_string()).collect(),
    }
}

#[test]
fn parts_are_connected_components_numbered_by_lowest_vertex() {
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 5.0, 0.0); // alone
    tri(&mut mesh, 0.0, 0.0);
    tri(&mut mesh, 1.0, 0.0); // shares the position (1, 0, 0) with the one before
    let root = temp("parts");
    let mut reg = Registry::open(&root).unwrap();
    reg.ingest("thing", &write_glb(&mesh), mesh_asset(&["lone", "pair"])).unwrap();

    let reopened = Registry::open(&root).unwrap();
    let got = reopened.mesh("thing").unwrap();
    assert_eq!(got.parts, ["lone", "pair"]);
    assert_eq!(got.mesh.parts, [0, 1, 1]);
    assert_eq!(got.mesh.triangles.len(), 3);
}

#[test]
fn a_pinned_file_that_changed_does_not_load() {
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 0.0, 0.0);
    let root = temp("tamper");
    let mut reg = Registry::open(&root).unwrap();
    reg.ingest("thing", &write_glb(&mesh), mesh_asset(&[])).unwrap();
    let file = root.join(&reg.entries["thing"].hash);
    let mut bytes = std::fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(reg.mesh("thing").unwrap_err().kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn ofl_is_for_fonts_only() {
    let mut reg = Registry::open(&temp("ofl")).unwrap();
    let asset = Asset { license: License::Ofl { credit: "x".into() }, ..mesh_asset(&[]) };
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 0.0, 0.0);
    assert!(reg.ingest("thing", &write_glb(&mesh), asset).is_err());
}

#[test]
fn check_names_each_missing_key_and_part_where_it_is_used() {
    let golden = include_str!("../../../examples/golden/serum_reveal.json");
    let scene = Scene::from_value(serde_json::from_str(golden).unwrap()).unwrap();
    let mut reg = Registry::open(&temp("check")).unwrap();
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 0.0, 0.0);
    tri(&mut mesh, 5.0, 0.0);
    reg.ingest("serum_bottle", &write_glb(&mesh), mesh_asset(&["glass", "cap"])).unwrap();

    let found: Vec<(String, Option<String>, Option<String>)> =
        reg.check(&scene).into_iter().map(|d| (d.code, d.at, d.actual)).collect();
    assert_eq!(
        found,
        [
            ("AST001".into(), Some("#look".into()), Some("nothing".into())),
            ("AST002".into(), Some("hero".into()), Some("liquid".into())),
        ]
    );
}

#[test]
fn tripo_sends_the_pinned_model_and_seed_then_downloads_the_result() {
    let (base, seen) = mock::serve(3, |req, base| match req.path.as_str() {
        "/generation/image-to-model" => (200, "application/json", br#"{"code":0,"data":{"task_id":"t1"}}"#.to_vec()),
        "/tasks/t1" => {
            let body = format!(r#"{{"code":0,"data":{{"status":"success","output":{{"model_url":"{base}/m.glb"}}}}}}"#);
            (200, "application/json", body.into_bytes())
        }
        _ => (200, "model/gltf-binary", b"GLB".to_vec()),
    });
    let tripo = Tripo { api_key: "k".into(), base_url: base };
    assert_eq!(tripo.generate(b"PNG", 7).unwrap(), b"GLB");

    let create = seen.recv().unwrap();
    assert_eq!(create.header("authorization"), Some("Bearer k"));
    let body = create.json();
    assert_eq!(body["model"], TRIPO_MODEL);
    assert_eq!(body["model_seed"], 7);
    assert_eq!(body["input"], "data:image/png;base64,UE5H");
    assert_eq!(seen.recv().unwrap().method, "GET");
}

#[test]
fn meshy_reports_a_failed_task() {
    let (base, _seen) = mock::serve(2, |req, _| match req.path.as_str() {
        "/image-to-3d" => (202, "application/json", br#"{"id":"m1"}"#.to_vec()),
        _ => (200, "application/json", br#"{"id":"m1","status":"FAILED"}"#.to_vec()),
    });
    let meshy = Meshy { api_key: "k".into(), base_url: base };
    let err = meshy.generate(b"PNG", 0).unwrap_err();
    assert!(err.to_string().contains("m1"), "{err}");
}

#[test]
fn a_gltf_whose_nodes_loop_is_refused() {
    let gltf =
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"children":[1]},{"children":[0]}]}"#;
    assert!(aesthetic_plusplus_assets::read_glb(gltf.as_bytes()).is_err());
}

#[test]
fn a_mirrored_part_keeps_its_front() {
    use base64::Engine;
    let floats = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0];
    let bytes: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut reg = Registry::open(&temp("mirrored")).unwrap();
    let mut read = |scale: &str, material: &str| {
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0,"scale":{scale}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"material":0}}]}}],
            "materials":[{material}],
            "buffers":[{{"byteLength":72,"uri":"data:application/octet-stream;base64,{data}"}}],
            "bufferViews":[{{"buffer":0,"byteLength":72}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
                {{"bufferView":0,"byteOffset":36,"componentType":5126,"count":3,"type":"VEC3"}}]}}"#
        );
        let key = format!("{scale}{material}");
        reg.ingest(&key, gltf.as_bytes(), mesh_asset(&[])).unwrap();
        reg.mesh(&key).unwrap()
    };
    for scale in ["[1,1,1]", "[-1,1,1]", "[-1,-1,1]"] {
        let mesh = read(scale, "{}").mesh;
        let [a, b, c] = mesh.triangles[0].map(|i| mesh.positions[i as usize]);
        // Both the corners' order and the normals say that it faces +z.
        let z = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        assert!(z > 0.0 && mesh.normals[0][2] > 0.0, "{scale}: {z}, {:?}", mesh.normals[0]);
    }
    assert!(!read("[1,1,1]", "{}").double_sided && read("[1,1,1]", r#"{"doubleSided":true}"#).double_sided);
}

#[test]
fn a_glb_brings_its_materials_uvs_and_images() {
    let mut reg = Registry::open(&temp("quads")).unwrap();
    reg.ingest("quads", include_bytes!("../../../fixtures/meshes/quads.glb"), mesh_asset(&[])).unwrap();
    let got = reg.mesh("quads").unwrap();
    assert_eq!(got.faces, [0, 0, 1, 1]);
    // The bottom left corner sits at the bottom of the image, whose v runs down.
    assert_eq!((got.mesh.positions[0], got.mesh.uvs[0]), ([-1.05, -0.5, 0.0], [0.0, 1.0]));

    let tex =
        |param, image: &str, channel| Texture { param, image: ImageKey(image.into()), mapping: Mapping::Uv, channel };
    let left = Material {
        base_color: Rgb::from_rec709([1.0; 3]),
        specular_roughness: 1.0,
        emission_luminance: 1.0,
        emission_color: Rgb([0.0; 3]),
        textures: vec![tex(TexParam::BaseColor, "quads#0", Channel::R)],
        ..Material::DEFAULT
    };
    let right = Material {
        base_color: Rgb::from_rec709([0.5; 3]),
        base_metalness: 1.0,
        specular_roughness: 0.5,
        emission_luminance: 1.0,
        emission_color: Rgb::from_rec709([1.0; 3]),
        textures: vec![
            tex(TexParam::BaseColor, "quads#1", Channel::R),
            tex(TexParam::GeometryOpacity, "quads#1", Channel::A),
            tex(TexParam::BaseMetalness, "quads#0", Channel::B),
            tex(TexParam::SpecularRoughness, "quads#0", Channel::G),
            tex(TexParam::Normal, "quads#0", Channel::R),
            tex(TexParam::Emission, "quads#1", Channel::R),
        ],
        ..Material::DEFAULT
    };
    assert_eq!(got.materials, [left, right]);

    // Top left texel: red in the PNG, yellow in the JPEG.
    for (key, want) in [("quads#0", [1.0, 0.0, 0.0, 1.0]), ("quads#1", [1.0, 1.0, 0.0, 1.0])] {
        let image = reg.image(key).unwrap();
        assert_eq!(image.dimensions(), (32, 32));
        let px = image.get_pixel(0, 0).0;
        assert!(px.iter().zip(want).all(|(a, b): (&f32, f32)| (a - b).abs() < 0.03), "{key}: {px:?}");
    }
    assert!(reg.image("quads#2").is_err());
}

#[test]
fn check_accepts_an_image_inside_a_mesh_and_only_one_that_is_there() {
    let golden = include_str!("../../../examples/golden/serum_reveal.json");
    let mut scene = Scene::from_value(serde_json::from_str(golden).unwrap()).unwrap();
    let mut reg = Registry::open(&temp("inside")).unwrap();
    reg.ingest("quads", include_bytes!("../../../fixtures/meshes/quads.glb"), mesh_asset(&[])).unwrap();
    let mut missing = |key: &str| {
        scene.nodes[0].material = Some(Material {
            textures: vec![Texture {
                param: TexParam::BaseColor,
                image: ImageKey(key.into()),
                mapping: Mapping::Uv,
                channel: Channel::R,
            }],
            ..Material::DEFAULT
        });
        reg.check(&scene).iter().any(|d| d.message.contains(key))
    };
    assert!(!missing("quads#1"));
    assert!(missing("quads#2"));
}

fn image_asset() -> Asset {
    Asset { kind: Kind::Image, license: License::Owned, source: "test".into(), parts: vec![] }
}

fn white(width: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(width, 1, image::Rgba([255; 4]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn what_the_engine_could_not_load_is_refused_at_ingest() {
    let mut reg = Registry::open(&temp("broken")).unwrap();
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 0.0, 0.0);
    let two_parts = (write_glb(&mesh), mesh_asset(&["a", "b"]));
    let hdr = |header: &str| (header.as_bytes().to_vec(), Asset { kind: Kind::Hdri, ..image_asset() });
    let cases = [
        ("not an image", (b"junk".to_vec(), image_asset())),
        ("too wide to load", (white(8193), image_asset())),
        ("not a glTF", (b"junk".to_vec(), mesh_asset(&[]))),
        ("parts it does not have", two_parts),
        ("not a font", (b"junk".to_vec(), Asset { kind: Kind::Font, ..image_asset() })),
        ("an HDRI without pixels", hdr("#?RADIANCE\n\n-Y 1 +X 1\n")),
        ("an HDRI of 2^64 pixels", hdr("#?RADIANCE\n\n-Y 4294967296 +X 4294967296\n")),
    ];
    for (what, (bytes, asset)) in cases {
        assert!(reg.ingest("x", &bytes, asset).is_err(), "{what}");
    }
    assert!(reg.entries.is_empty());
    reg.ingest("x", &white(2), image_asset()).unwrap();
}

#[test]
fn the_first_registry_with_a_key_wins_and_ingest_writes_only_there() {
    let (project, shared) = (temp("project"), temp("shared"));
    let mut both = Registry::open(&shared).unwrap();
    both.ingest("logo", &white(1), image_asset()).unwrap();
    both.ingest("sky", &white(2), image_asset()).unwrap();
    Registry::open(&project).unwrap().ingest("logo", &white(3), image_asset()).unwrap();
    let mut layered = Registry::layered(&[project.clone(), shared]).unwrap();
    let width = |r: &Registry, key: &str| r.image(key).unwrap().width();
    assert_eq!((width(&layered, "logo"), width(&layered, "sky")), (3, 2));
    layered.ingest("icon", &white(4), image_asset()).unwrap();
    assert_eq!(width(&layered, "icon"), 4);
    let own: Vec<String> = Registry::open(&project).unwrap().entries.into_keys().collect();
    assert_eq!(own, ["icon", "logo"]);
}

/// A triangle as glTF, changed by `edit`: accessors 0 positions, 1 normals, 2 indices, 3 UVs,
/// each on the buffer view of its number, and 4 with data for one of its many values.
fn triangle(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    use base64::Engine;
    let floats: [f32; 24] =
        [0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 1., 0., 0., 1., 0., 0., 1.];
    let mut bytes: Vec<u8> = floats.iter().flat_map(|f| f.to_le_bytes()).collect();
    bytes.extend([0, 0, 1, 0, 2, 0, 0, 0]);
    let uri =
        format!("data:application/octet-stream;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
    let mut j = serde_json::json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 3}, "indices": 2}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"},
            {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC2"},
            {"componentType": 5123, "count": 1u64 << 40, "type": "SCALAR", "sparse":
                {"count": 1, "indices": {"bufferView": 2, "componentType": 5123}, "values": {"bufferView": 2}}},
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 96, "byteLength": 6}, {"buffer": 0, "byteOffset": 72, "byteLength": 24},
        ],
        "buffers": [{"uri": uri, "byteLength": bytes.len()}],
    });
    edit(&mut j);
    serde_json::to_vec(&j).unwrap()
}

#[test]
fn a_mesh_whose_data_does_not_fit_is_refused() {
    let read = |path: &str, value: serde_json::Value| {
        let file = triangle(|j| {
            let (parent, key) = path.rsplit_once('/').unwrap();
            j.pointer_mut(parent).unwrap()[key] = value;
        });
        std::panic::catch_unwind(|| aesthetic_plusplus_assets::read_glb(&file).map(|m| m.triangles.len()))
    };
    let asset = serde_json::json!({"version": "2.0"});
    assert_eq!(read("/asset", asset).unwrap().unwrap(), 1);
    let sparse = serde_json::json!({"count": 9, "indices": {"bufferView": 2, "componentType": 5123}, "values": {"bufferView": 1}});
    for (path, value) in [
        ("/meshes/0/primitives/0/indices", 4.into()),
        ("/accessors/0/count", 0.into()),
        ("/accessors/0/byteOffset", (u64::MAX - 9).into()),
        ("/accessors/0/sparse", sparse),
        ("/accessors/1/count", 1.into()),
        ("/accessors/1/type", "VEC2".into()),
        ("/accessors/2/count", 0.into()),
        ("/accessors/2/count", (1u64 << 40).into()),
        ("/accessors/2/componentType", 5126.into()),
        ("/accessors/2/componentType", 5120.into()),
        ("/accessors/3/count", 1.into()),
        ("/accessors/3/type", "VEC3".into()),
        ("/accessors/3/componentType", 5125.into()),
        ("/bufferViews/0/byteStride", 4.into()),
        ("/bufferViews/0/byteLength", 1_000_000_000.into()),
        ("/bufferViews/0/byteOffset", (u64::MAX - 9).into()),
        ("/bufferViews/1/byteLength", 12.into()),
        ("/bufferViews/3/byteLength", 8.into()),
        ("/nodes/0/scale", serde_json::json!([1e39, 1, 1])),
    ] {
        let got = read(path, value.clone());
        assert!(matches!(got, Ok(Err(_))), "{path} = {value}: {got:?}");
    }
}

#[test]
fn processes_can_fill_one_registry_at_once() {
    let root = temp("together");
    std::thread::scope(|s| {
        for n in 0..16 {
            let root = &root;
            s.spawn(move || {
                Registry::open(root).unwrap().ingest(&format!("i{n}"), &white(n + 1), image_asset()).unwrap()
            });
        }
    });
    let reg = Registry::open(&root).unwrap();
    assert_eq!(reg.entries.len(), 16);
    assert!((0..16).all(|n| reg.image(&format!("i{n}")).is_ok()));
}

#[test]
fn a_glb_brings_its_blend_shapes_and_their_weights() {
    let mut mesh = TriMesh::default();
    tri(&mut mesh, 0.0, 0.0);
    let shape = |name: &str, weight, by| BlendShape { name: name.into(), weight, by: vec![by; mesh.positions.len()] };
    let morphs = [shape("Smile", 0.25, [0.0, 1.0, 0.0]), shape("blink", 0.0, [0.5, 0.0, 0.0])];
    let mut reg = Registry::open(&temp("morphs")).unwrap();
    reg.ingest("face", &write_morphs(&mesh, &morphs), mesh_asset(&[])).unwrap();
    let back = reg.mesh("face").unwrap();
    assert_eq!(back.mesh.positions, mesh.positions, "at rest: the weights are the scene's to use");
    assert_eq!(back.morphs, morphs);
}
