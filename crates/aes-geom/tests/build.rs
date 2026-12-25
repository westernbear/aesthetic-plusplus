use aes_assets::{Asset, Kind, License, Registry, TriMesh, write_glb};
use aes_ir::{Diagnostic, Face, Material, Node, NodeId};
use aesthetic_plusplus_geom::{Collider, Foot, Shape, build, seat};

/// The top-level nodes of a program whose builders are `builders`.
fn nodes(builders: &str, nodes: &str) -> Vec<Node> {
    let src = format!(
        "import aesthetic as ae\nfrom aesthetic.units import cm, mm, deg\n{builders}\n\
         scene = ae.scene(\"main\", nodes=[{nodes}], camera=ae.cam.shot(\"cam\", target={nodes}), look=ae.presets.hero())\n"
    );
    let first = nodes.split(',').next().unwrap();
    let src = src.replace(&format!("target={nodes}"), &format!("target={first}"));
    aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}")).nodes
}

fn registry() -> Registry {
    let root = std::env::temp_dir().join(format!("aes-geom-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut reg = Registry::open(&root).unwrap();
    let font =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/fonts/NotoSansKR-Bold-subset.ttf")).unwrap();
    let ofl = License::Ofl { credit: "Copyright 2014-2021 Adobe".into() };
    reg.ingest("Pretendard", &font, Asset { kind: Kind::Font, license: ofl, source: "fixture".into(), parts: vec![] })
        .unwrap();
    // A tetrahedron: closed, so solidify can repair it into a Solid.
    let mesh = TriMesh {
        positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.0, 0.1], [0.0, 0.1, 0.0]],
        normals: vec![[0.0, 1.0, 0.0]; 4],
        triangles: vec![[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]],
        parts: vec![0; 4],
        ..Default::default()
    };
    let asset = Asset { kind: Kind::Mesh, license: License::Cc0, source: "test".into(), parts: vec!["body".into()] };
    reg.ingest("tet", &write_glb(&mesh), asset.clone()).unwrap();
    let mapped = TriMesh { uvs: vec![[0.25, 0.75]; 4], ..mesh };
    reg.ingest("mapped", &write_glb(&mapped), asset.clone()).unwrap();
    let quads = Asset { parts: vec!["left".into(), "right".into()], ..asset };
    reg.ingest("quads", include_bytes!("../../../fixtures/meshes/quads.glb"), quads).unwrap();
    reg
}

fn shape(n: &Node) -> (Option<Shape>, Vec<Diagnostic>) {
    let mut out = vec![];
    let s = build(n, &Material::DEFAULT, &registry(), &mut out);
    (s, out)
}

fn size(s: &Shape) -> [f64; 3] {
    let (lo, hi) = s.bounds();
    std::array::from_fn(|i| hi[i] - lo[i])
}

fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < tol)
}

fn volume(s: &Shape) -> f64 {
    Collider::new(s).volume()
}

#[test]
fn primitives_are_closed_and_as_large_as_asked() {
    let ns = nodes(
        "b = ae.geo.round_box(\"b\", size=(cm(30), cm(12), cm(20)), fillet=cm(1.5))\n\
         c = ae.geo.cylinder(\"c\", cm(4), cm(10), fillet=mm(5))\n\
         t = ae.geo.torus(\"t\", cm(10), cm(1))\n\
         k = ae.geo.capsule(\"k\", cm(2), cm(8))",
        "b, c, t, k",
    );
    let expect = [[0.30, 0.12, 0.20], [0.08, 0.10, 0.08], [0.22, 0.02, 0.22], [0.04, 0.08, 0.04]];
    for (n, want) in ns.iter().zip(expect) {
        let (s, out) = shape(n);
        let s = s.unwrap();
        assert!(out.is_empty(), "{out:?}");
        assert!(s.solid);
        assert!(close(size(&s), want, 1e-3), "{}: {:?} != {want:?}", n.id.0, size(&s));
        assert!(volume(&s) > 0.0, "{}", n.id.0);
    }
}

#[test]
fn a_fillet_takes_volume_off_the_edges_and_corners_only() {
    let ns = nodes("b = ae.geo.round_box(\"b\", size=(cm(10), cm(10), cm(10)), fillet=cm(1))", "b");
    let v = volume(&shape(&ns[0]).0.unwrap());
    // A 10 cm cube less (8 - 4π/3)·r³ at the corners and (4 - π)·r² along 3 sets of 4 edges.
    let (r, pi) = (0.01f64, std::f64::consts::PI);
    let want = 1e-3 - (8.0 - 4.0 * pi / 3.0) * r.powi(3) - 3.0 * (4.0 - pi) * r * r * (0.1 - 2.0 * r);
    assert!((v - want).abs() / want < 0.01, "{v} vs {want}");
}

#[test]
fn a_difference_keeps_each_operands_material_on_its_faces() {
    let ns = nodes(
        "u = ae.geo.subtract(\"u\", ae.geo.round_box(\"base\", (cm(10), cm(10), cm(10)), material=ae.mat.plastic(\"#ff0000\")), \
         ae.geo.sphere(\"hole\", cm(6), material=ae.mat.metal(\"#c0c0c0\")))",
        "u",
    );
    let s = shape(&ns[0]).0.unwrap();
    assert_eq!(s.materials.len(), 2);
    let mut seen = s.mesh.parts.clone();
    seen.sort();
    seen.dedup();
    assert_eq!(seen, [0, 1]);
    assert!(volume(&s) < 1e-3);
}

#[test]
fn an_empty_csg_result_is_reported() {
    let ns = nodes(
        "u = ae.geo.intersect(\"u\", ae.geo.sphere(\"a\", cm(1)), ae.geo.at(ae.geo.sphere(\"b\", cm(1)), (cm(10), cm(0), cm(0))))",
        "u",
    );
    let (s, out) = shape(&ns[0]);
    assert!(s.is_none());
    assert_eq!(out[0].code, "GEO003");
}

#[test]
fn an_imported_mesh_is_cut_only_once_solidified() {
    let ns = nodes(
        "a = ae.geo.carve_void(ae.geo.solidify(ae.geo.asset(\"a\", \"tet\")), ae.geo.sphere(\"h\", cm(1)), face=\"bottom\")\n\
         raw = ae.geo.asset(\"raw\", \"tet\")",
        "a, raw",
    );
    let (s, out) = shape(&ns[0]);
    assert!(out.is_empty(), "{out:?}");
    let s = s.unwrap();
    assert!(s.solid && volume(&s) < 0.1f64.powi(3) / 6.0);
    assert!(!shape(&ns[1]).0.unwrap().solid);
}

#[test]
fn a_void_is_flush_with_its_face_and_its_cutter_pose_is_kept() {
    let ns = nodes(
        "niche = ae.geo.round_box(\"niche\", size=(cm(14), cm(22), cm(8)))\n\
         wall = ae.geo.carve_void(ae.geo.round_box(\"wall\", size=(cm(60), cm(50), cm(12))), niche, face=\"front\")",
        "wall",
    );
    let s = shape(&ns[0]).0.unwrap();
    let (full, cut) = (0.60 * 0.50 * 0.12, 0.14 * 0.22 * 0.08);
    assert!((volume(&s) - (full - cut)).abs() < 1e-6, "{}", volume(&s));
    let (t, _) = &s.cutters[&NodeId("niche".into())];
    // The wall's front is at z = 6 cm and the niche is 8 cm deep: its center sits at z = 2 cm.
    assert!(close(t.translation, [0.0, 0.0, 0.02], 1e-9), "{:?}", t.translation);
}

#[test]
fn text_is_as_tall_as_its_cap_height_and_as_deep_as_asked() {
    let ns = nodes("logo = ae.geo.text3d(\"logo\", \"HI\", size=cm(2), depth=mm(3))", "logo");
    let (s, out) = shape(&ns[0]);
    assert!(out.is_empty(), "{out:?}");
    let d = size(&s.unwrap());
    // The font's declared cap height, which an H meets to within a couple of percent.
    assert!((d[1] - 0.02).abs() < 4e-4 && (d[2] - 0.003).abs() < 1e-6, "{d:?}");
}

#[test]
fn a_bevel_that_would_eat_a_thin_part_is_narrowed() {
    // A 4 mm fin on a block: a 3 mm opening would remove it, a 1.5 mm one keeps it.
    let ns = nodes(
        "u = ae.geo.bevel(ae.geo.union(\"u\", ae.geo.round_box(\"block\", (cm(4), cm(4), cm(4))), \
         ae.geo.at(ae.geo.round_box(\"fin\", (mm(4), cm(3), cm(4))), (cm(0), cm(3), cm(0)))), mm(3))",
        "u",
    );
    let (s, out) = shape(&ns[0]);
    assert_eq!(out.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["GEO004"], "{out:?}");
    assert!(size(&s.unwrap())[1] > 0.064);
}

#[test]
fn a_primitives_bevel_is_its_fillet() {
    let ns = nodes(
        "a = ae.geo.bevel(ae.geo.round_box(\"a\", (cm(10), cm(10), cm(10))), cm(1))\n\
         b = ae.geo.round_box(\"b\", (cm(10), cm(10), cm(10)), fillet=cm(1))",
        "a, b",
    );
    assert_eq!(shape(&ns[0]).0.unwrap().mesh, shape(&ns[1]).0.unwrap().mesh);
}

#[test]
fn building_twice_gives_the_same_shape() {
    let ns = nodes(
        "b = ae.geo.bevel(ae.geo.subtract(\"b\", ae.geo.cylinder(\"c\", cm(4), cm(10)), ae.geo.round_box(\"k\", (cm(2), cm(20), cm(2)))), mm(2))",
        "b",
    );
    assert_eq!(shape(&ns[0]).0, shape(&ns[0]).0);
}

#[test]
fn a_seated_shape_rests_on_the_surface_below_its_offset() {
    let ns = nodes(
        "p = ae.geo.round_box(\"p\", size=(cm(30), cm(12), cm(30)), fillet=cm(1.5))\nb = ae.geo.sphere(\"b\", cm(3))",
        "p, b",
    );
    let (p, b) = (shape(&ns[0]).0.unwrap(), shape(&ns[1]).0.unwrap());
    let up = [0.0, 1.0, 0.0];
    let t = seat(&Foot::of(&b, up), &p, Face::Top, [0.05, 0.0], 0.0, 0.0, false).unwrap();
    // The pedestal's top is flat at y = 6 cm away from its fillets; the ball's center is 3 cm above.
    assert!(close(t.translation, [0.05, 0.09, 0.0], 1e-6), "{:?}", t.translation);
    assert!(seat(&Foot::of(&b, up), &p, Face::Top, [1.0, 0.0], 0.0, 0.0, false).is_none());
}

#[test]
fn hangul_with_counters_extrudes_into_one_closed_solid() {
    let ns = nodes("t = ae.geo.text3d(\"t\", \"한글\", size=cm(3), depth=mm(5), align=\"start\")", "t");
    let (s, out) = shape(&ns[0]);
    assert!(out.is_empty(), "{out:?}");
    let s = s.unwrap();
    assert!(s.solid && volume(&s) > 0.0);
}

#[test]
fn a_rotation_comes_back_from_the_axes_it_turns_onto() {
    // Turns whose matrices have each diagonal entry largest, and a positive trace.
    for xyz in [[0.3, -0.2, 0.1], [3.0, 0.1, 0.2], [0.1, 3.0, 0.2], [0.2, 0.1, 3.0], [2.5, -1.0, 2.0]] {
        let q = aesthetic_plusplus_geom::euler(xyz);
        let [x, y, z] =
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| aesthetic_plusplus_geom::rotate(q, e));
        let back = aesthetic_plusplus_geom::from_axes(x, y, z);
        let same = (0..4).all(|k| (back[k] - q[k]).abs() < 1e-9) || (0..4).all(|k| (back[k] + q[k]).abs() < 1e-9);
        assert!(same, "{xyz:?}: {q:?} vs {back:?}");
    }
}

#[test]
fn euler_angles_come_back_from_their_rotation() {
    for xyz in [[0.3, -0.2, 0.1], [3.0, 0.1, 0.2], [-2.0, 1.4, -3.0], [0.0, 0.0, 0.0], [1.0, -1.5, 2.0]] {
        let back = aesthetic_plusplus_geom::to_euler(aesthetic_plusplus_geom::euler(xyz));
        assert!((0..3).all(|k| (back[k] - xyz[k]).abs() < 1e-9), "{xyz:?} came back as {back:?}");
    }
    // At Y = ±90° only the sum or difference of X and Z is defined; the rotation still is.
    for xyz in [[0.4, std::f64::consts::FRAC_PI_2, 0.3], [0.4, -std::f64::consts::FRAC_PI_2, -0.2]] {
        let q = aesthetic_plusplus_geom::euler(xyz);
        let back = aesthetic_plusplus_geom::euler(aesthetic_plusplus_geom::to_euler(q));
        let same = (0..4).all(|k| (back[k] - q[k]).abs() < 1e-9) || (0..4).all(|k| (back[k] + q[k]).abs() < 1e-9);
        assert!(same, "{xyz:?}: {q:?} vs {back:?}");
    }
}

#[test]
fn a_files_materials_draw_only_what_neither_the_parts_nor_the_node_cover() {
    let ns = nodes(
        "red = ae.mat.plastic(\"#ff0000\")\n\
         plain = ae.geo.asset(\"plain\", \"quads\")\n\
         own = ae.geo.asset(\"own\", \"quads\", file_materials=True)\n\
         part = ae.geo.asset(\"part\", \"quads\", file_materials=True, parts={\"right\": red})\n\
         node = ae.geo.asset(\"node\", \"quads\", file_materials=True, material=red)",
        "plain, own, part, node",
    );
    let file = registry().mesh("quads").unwrap().materials;
    let red = ns[3].material.clone().unwrap();
    let want = [
        [Material::DEFAULT, Material::DEFAULT],
        [file[0].clone(), file[1].clone()],
        [file[0].clone(), red.clone()],
        [red.clone(), red],
    ];
    for (n, want) in ns.iter().zip(want) {
        let s = shape(n).0.unwrap();
        let drawn: Vec<&Material> = [0, 2].map(|t| &s.materials[s.mesh.parts[t] as usize]).into();
        assert_eq!(drawn, want.iter().collect::<Vec<_>>(), "{}", n.id.0);
    }
}

#[test]
fn solidifying_a_mesh_keeps_its_uvs_and_gives_its_cuts_none() {
    let ns = nodes(
        "a = ae.geo.carve_void(ae.geo.solidify(ae.geo.asset(\"a\", \"mapped\")), ae.geo.sphere(\"h\", cm(1)), face=\"bottom\")",
        "a",
    );
    let m = shape(&ns[0]).0.unwrap().mesh;
    assert_eq!(m.uvs.len(), m.positions.len());
    assert!(m.uvs.contains(&[0.25, 0.75]) && m.uvs.contains(&[0.0, 0.0]));
}
