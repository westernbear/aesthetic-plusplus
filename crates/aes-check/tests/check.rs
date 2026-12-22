//! One broken scene per finding, each built so that finding is the point of it.

use aes_assets::{Asset, Kind, License, Registry, TriMesh, write_glb};
use aes_ir::NodeId;
use aes_render::Gpu;
use aesthetic_plusplus_check::{Predicate, check};
use std::sync::OnceLock;

/// A 10 cm cube, its triangles wound outward unless `flip` turns one inward.
fn cube(flip: bool) -> TriMesh {
    let positions: Vec<[f32; 3]> =
        (0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { -0.05 } else { 0.05 })).collect();
    let mut triangles = vec![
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
    if flip {
        triangles[3] = [5, 6, 7];
    }
    let normals = positions.clone();
    TriMesh { positions, normals, parts: vec![0; triangles.len()], triangles, ..Default::default() }
}

fn registry() -> Registry {
    let root = std::env::temp_dir().join(format!("aes-check-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut reg = Registry::open(&root).unwrap();
    let font =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/fonts/NotoSansKR-Bold-subset.ttf")).unwrap();
    let ofl = License::Ofl { credit: "Copyright 2014-2021 Adobe".into() };
    reg.ingest("Pretendard", &font, Asset { kind: Kind::Font, license: ofl, source: "fixture".into(), parts: vec![] })
        .unwrap();
    for (key, flip) in [("flipped_cube", true), ("bottle_block", false)] {
        let generated = License::Generated { provider: "test".into(), model: "cube".into(), seed: 0 };
        let asset = Asset { kind: Kind::Mesh, license: generated, source: "test".into(), parts: vec!["body".into()] };
        reg.ingest(key, &write_glb(&cube(flip)), asset).unwrap();
    }
    reg
}

fn gpu() -> &'static Gpu {
    static GPU: OnceLock<Gpu> = OnceLock::new();
    GPU.get_or_init(|| Gpu::new().unwrap())
}

/// The codes `check` finds in a program: builders, then `scene = ...` from its arguments.
fn codes(builders: &str, args: &str, predicates: &[Predicate]) -> Vec<String> {
    let src = format!(
        "import aesthetic as ae\nfrom aesthetic.units import cm, mm, deg, s, ms\n\
         look = ae.presets.clean().replace(environment=ae.light.flat(\"#303030\", visible=True))\n\
         {builders}\nscene = ae.scene(\"main\", {args}, look=look)\n"
    );
    let scene = aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let reg = registry();
    let mut out = vec![];
    let r = aes_scene::resolve(&scene, &reg, &mut out).unwrap_or_else(|| panic!("{out:?}"));
    let mut found: Vec<String> = check(gpu(), &r, &reg, predicates).into_iter().map(|d| d.code).collect();
    found.dedup();
    found
}

const PED: &str = "ped = ae.geo.round_box(\"ped\", (cm(60), cm(10), cm(60)))";

fn on_ped(extra: &str) -> String {
    format!("{PED}\n{extra}")
}

#[test]
fn a_box_resting_on_a_pedestal_breaks_no_physics() {
    let found = codes(
        &on_ped("box = ae.place_on(ae.geo.round_box(\"box\", (cm(10), cm(10), cm(10))), ped)"),
        "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=box)",
        &[],
    );
    assert!(found.iter().all(|c| c == "CMP003"), "{found:?}");
}

#[test]
fn intersecting_and_floating_solids() {
    let b = "a = ae.place_on(ae.geo.sphere(\"a\", cm(5)), ped, offset=(cm(0), cm(0)))\n\
             b = ae.place_on(ae.geo.sphere(\"b\", cm(5)), ped, offset=(cm(3), cm(0)))\n\
             c = ae.at(ae.geo.sphere(\"c\", cm(3)), (cm(20), cm(40), cm(0)))";
    let found = codes(&on_ped(b), "nodes=[ped, a, b, c], camera=ae.cam.shot(\"cam\", target=ped)", &[]);
    assert!(found.contains(&"PHY001".into()) && found.contains(&"PHY002".into()), "{found:?}");
}

#[test]
fn a_wide_box_set_into_a_slot_sinks_into_its_walls() {
    let b = "trough = ae.geo.subtract(\"trough\", ae.geo.round_box(\"outer\", (cm(30), cm(10), cm(10))), \
                 ae.at(ae.geo.round_box(\"slot\", (cm(10), cm(10), cm(12))), (cm(0), cm(4), cm(0))))\n\
             lid = ae.place_on(ae.geo.round_box(\"lid\", (cm(20), cm(2), cm(8))), trough)";
    let found = codes(b, "nodes=[trough, lid], camera=ae.cam.shot(\"cam\", target=trough)", &[]);
    assert!(found.contains(&"PHY003".into()) && !found.contains(&"PHY001".into()), "{found:?}");
}

#[test]
fn an_inlay_flush_with_its_host_fights_for_depth() {
    let b = "inlay = ae.recess(ae.geo.round_box(\"inlay\", (cm(10), cm(10), cm(10))), ped, depth=cm(10))";
    let found = codes(&on_ped(b), "nodes=[ped, inlay], camera=ae.cam.shot(\"cam\", target=ped)", &[]);
    assert_eq!(found.iter().filter(|c| c.starts_with("PHY")).collect::<Vec<_>>(), ["PHY004"]);
}

#[test]
fn imported_meshes_are_checked_for_winding_and_real_size() {
    let b = "flip = ae.place_on(ae.geo.asset(\"flip\", \"flipped_cube\"), ped, offset=(cm(-15), cm(0)))\n\
             big = ae.place_on(ae.geo.asset(\"big\", \"bottle_block\", height=cm(90)), ped, offset=(cm(15), cm(0)))";
    let found = codes(&on_ped(b), "nodes=[ped, flip, big], camera=ae.cam.shot(\"cam\", target=ped)", &[]);
    assert!(found.contains(&"PHY005".into()) && found.contains(&"PHY006".into()), "{found:?}");
}

/// Two cubes on the camera's axis, the camera level on +Z, a metre from the back one.
const AXIS: &str = "back = ae.at(ae.geo.round_box(\"back\", (cm(20), cm(20), cm(20))), (cm(0), cm(0), cm(0)))\n\
                    front = ae.at(ae.geo.sphere(\"front\", cm(5)), (cm(0), cm(0), cm(30)))\n\
                    cam = ae.cam.shot(\"cam\", target=back, azimuth=deg(0), elevation=deg(0), distance=cm(100))";

#[test]
fn a_node_hidden_behind_another_is_off_its_slot() {
    let b = "wall = ae.at(ae.geo.round_box(\"wall\", (cm(40), cm(40), cm(2))), (cm(0), cm(0), cm(40)))\n\
             orb = ae.at(ae.geo.sphere(\"orb\", cm(5)), (cm(0), cm(0), cm(0)))\n\
             cam = ae.cam.shot(\"cam\", target=orb, azimuth=deg(0), elevation=deg(0), distance=cm(100))";
    let found = codes(b, "nodes=[wall, orb], camera=cam, constraints=[ae.frame(orb)]", &[]);
    assert!(found.contains(&"CMP001".into()), "{found:?}");
}

#[test]
fn a_subject_filling_the_frame_leaves_the_action_safe_area() {
    let found = codes(
        &on_ped("box = ae.place_on(ae.geo.round_box(\"box\", (cm(10), cm(10), cm(10))), ped)"),
        "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=box), constraints=[ae.frame(box, size=0.97)]",
        &[],
    );
    assert!(found.contains(&"CMP002".into()), "{found:?}");
}

#[test]
fn subjects_one_behind_the_other_merge() {
    let args = "nodes=[back, front], camera=cam, constraints=[ae.frame(front, depth=\"fore\")]";
    let found = codes(AXIS, args, &[]);
    assert!(found.contains(&"CMP004".into()), "{found:?}");
}

#[test]
fn a_camera_inside_its_target_is_reported() {
    let b = "box = ae.at(ae.geo.round_box(\"box\", (cm(20), cm(20), cm(20))), (cm(0), cm(0), cm(0)))";
    let found = codes(b, "nodes=[box], camera=ae.cam.shot(\"cam\", target=box, distance=cm(2))", &[]);
    assert!(found.contains(&"CMP005".into()), "{found:?}");
}

const TWO: &str = "a = ae.place_on(ae.geo.sphere(\"a\", cm(5)), ped, offset=(cm(-12), cm(0)))\n\
                   b = ae.place_on(ae.geo.sphere(\"b\", cm(5)), ped, offset=(cm(12), cm(0)))";

#[test]
fn timing_rules_of_the_brief_are_checked() {
    let motion = "ae.seq(ae.motion.rise(\"up_a\", a, by=cm(5), driver=ae.motion.ease(s(1))), \
                  ae.motion.rise(\"up_b\", b, by=cm(5), driver=ae.motion.ease(s(1))))";
    let args = format!("nodes=[ped, a, b], camera=ae.cam.shot(\"cam\", target=ped), motion={motion}");
    let id = |s: &str| NodeId(s.into());
    assert!(!codes(&on_ped(TWO), &args, &[Predicate::Before(id("a"), id("b"))]).contains(&"MOT001".into()));
    for p in [
        Predicate::Before(id("b"), id("a")),
        Predicate::Overlap(id("a"), id("b")),
        Predicate::Length { node: id("a"), min: 2.0, max: 3.0 },
        Predicate::Before(id("ped"), id("a")),
    ] {
        assert!(codes(&on_ped(TWO), &args, std::slice::from_ref(&p)).contains(&"MOT001".into()), "{p:?}");
    }
}

#[test]
fn bouncy_springs_linear_corners_and_whip_pans_are_flagged() {
    let motion = "ae.seq(ae.motion.rise(\"bounce\", a, by=cm(5), driver=ae.motion.spring(ms(400), 0.3)), \
                  ae.motion.keys(\"zigzag\", b, position=[(s(0), (cm(0), cm(0), cm(0))), (s(1), (cm(0), cm(5), cm(0))), (s(2), (cm(0), cm(0), cm(0)))], curve=\"linear\"), \
                  ae.motion.orbit(\"whip\", cam, by=deg(180), driver=ae.motion.ease(ms(300))))";
    let b = format!("{TWO}\ncam = ae.cam.shot(\"cam\", target=ped)");
    let found = codes(&on_ped(&b), &format!("nodes=[ped, a, b], camera=cam, motion={motion}"), &[]);
    for code in ["MOT002", "MOT003", "MOT004"] {
        assert!(found.contains(&code.into()), "{code}: {found:?}");
    }
}

#[test]
fn a_node_moving_through_another_collides() {
    let motion = "ae.motion.move(\"pass\", a, start=(cm(24), cm(0), cm(0)), driver=ae.motion.ease(s(1)))";
    let args = format!("nodes=[ped, a, b], camera=ae.cam.shot(\"cam\", target=ped), motion={motion}");
    assert!(codes(&on_ped(TWO), &args, &[]).contains(&"MOT005".into()));
}

#[test]
fn text_is_checked_for_size_safety_contrast_and_cover() {
    let b = "box = ae.place_on(ae.geo.round_box(\"box\", (cm(10), cm(10), cm(10))), ped)\n\
             tiny = ae.text.overlay(\"tiny\", \"small print\", slot=\"top_left\", size=0.01)\n\
             wide = ae.text.overlay(\"wide\", \"Supercalifragilisticexpialidocious\", slot=\"bottom_left\", size=0.12)\n\
             faint = ae.text.overlay(\"faint\", \"gray\", slot=\"top_right\", color=\"#383838\")\n\
             over = ae.text.overlay(\"over\", \"HERO\", slot=\"center\", size=0.2)\n\
             twin = ae.text.overlay(\"twin\", \"HERO\", slot=\"center\", size=0.2)";
    let args = "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=box), overlays=[tiny, wide, faint, over, twin]";
    let found = codes(&on_ped(b), args, &[]);
    for code in ["TXT001", "TXT002", "TXT003", "TXT004"] {
        assert!(found.contains(&code.into()), "{code}: {found:?}");
    }
}
