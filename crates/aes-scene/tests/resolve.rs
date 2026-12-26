use aes_assets::{Asset, Kind, License, Registry};
use aes_ir::{Clip, Diagnostic, NodeId, Scene};
use aesthetic_plusplus_scene::{Resolved, resolve};

/// A registry with what the presets name: the font fixture and a stand-in HDRI file.
fn registry() -> Registry {
    let root = std::env::temp_dir().join(format!("aes-scene-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut reg = Registry::open(&root).unwrap();
    let font =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/fonts/NotoSansKR-Bold-subset.ttf")).unwrap();
    let ofl = License::Ofl { credit: "Copyright 2014-2021 Adobe".into() };
    reg.ingest("Pretendard", &font, Asset { kind: Kind::Font, license: ofl, source: "fixture".into(), parts: vec![] })
        .unwrap();
    let hdri = Asset { kind: Kind::Hdri, license: License::Cc0, source: "test".into(), parts: vec![] };
    reg.ingest("studio_small_09", b"#?RADIANCE\n\n-Y 1 +X 1\n\x80\x80\x80\x80", hdri).unwrap();
    reg
}

/// A program: builders, then `scene = ...` from its arguments.
fn compile(builders: &str, args: &str) -> Scene {
    let src = format!(
        "import aesthetic as ae\nfrom aesthetic.units import cm, mm, deg, m, s, ms\n{builders}\nscene = ae.scene(\"main\", {args}, look=ae.presets.hero())\n"
    );
    aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn run(scene: &Scene) -> (Option<Resolved>, Vec<Diagnostic>) {
    let mut out = vec![];
    let r = resolve(scene, &registry(), &mut out);
    (r, out)
}

fn codes(out: &[Diagnostic]) -> Vec<&str> {
    out.iter().map(|d| d.code.as_str()).collect()
}

fn id(s: &str) -> NodeId {
    NodeId(s.into())
}

const PEDESTAL: &str = "ped = ae.geo.round_box(\"ped\", (cm(30), cm(10), cm(30)), fillet=cm(1))\n\
    box = ae.place_on(ae.geo.round_box(\"box\", (cm(6), cm(6), cm(6))), ped, offset=(cm(5), cm(0)))";

#[test]
fn a_placed_node_rests_exactly_on_its_support() {
    let (r, out) = run(&compile(PEDESTAL, "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped)"));
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let (bt, pt) = (r.rest[&id("box")], r.rest[&id("ped")]);
    // The box's bottom face center lands on the pedestal's top, 5 cm right of its center.
    let bottom = bt.apply([0.0, -0.03, 0.0]);
    let top = pt.apply([0.05, 0.05, 0.0]);
    assert!((0..3).all(|k| (bottom[k] - top[k]).abs() < 1e-6), "{bottom:?} vs {top:?}");
}

#[test]
fn an_offset_off_the_support_finds_no_surface() {
    let builders = PEDESTAL.replace("offset=(cm(5), cm(0))", "offset=(cm(50), cm(0))");
    let (r, out) = run(&compile(&builders, "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped)"));
    assert!(r.is_none());
    assert_eq!(codes(&out), ["SLV003"]);
}

#[test]
fn a_framed_node_lands_in_its_slot() {
    let builders = "ped = ae.geo.round_box(\"ped\", (cm(100), cm(10), cm(100)))\n\
        hero = ae.place_on(ae.geo.round_box(\"hero\", (cm(10), cm(20), cm(10))), ped)\n\
        orb = ae.place_on(ae.geo.sphere(\"orb\", cm(4)), ped)";
    let args = "nodes=[ped, hero, orb], camera=ae.cam.shot(\"cam\", target=hero, elevation=deg(12)), \
        constraints=[ae.frame(hero, slot=\"center\", size=0.5), ae.frame(orb, slot=\"bottom_left\", depth=\"fore\")]";
    let scene = compile(builders, args);
    let (r, out) = run(&scene);
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let cam = r.rest_camera;
    let res = scene.output.resolution;
    // The orb's lowest, leftmost silhouette point sits near the title-safe corner.
    let shape = &r.shapes[&id("orb")];
    let pts: Vec<[f64; 2]> = shape
        .mesh
        .positions
        .iter()
        .map(|p| cam.project(r.rest[&id("orb")].apply(p.map(f64::from)), res).unwrap().0)
        .collect();
    let left = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let bottom = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    assert!((left - 0.05).abs() < 0.03 && (bottom - 0.95).abs() < 0.03, "{left} {bottom}");
}

#[test]
fn constraints_that_cannot_hold_are_named() {
    let builders = "a = ae.at(ae.geo.sphere(\"a\", cm(5)), (cm(0), cm(0), cm(0)))\n\
        b = ae.at(ae.geo.sphere(\"b\", cm(5)), (cm(20), cm(0), cm(0)))";
    let args = "nodes=[a, b], camera=ae.cam.shot(\"cam\", target=a), constraints=[ae.clearance(a, b, min=cm(50))]";
    let (r, out) = run(&compile(builders, args));
    assert!(r.is_none());
    assert_eq!(codes(&out), ["SLV004"]);
    assert!(out[0].message.contains("clearance(a, b)"), "{}", out[0].message);
}

#[test]
fn tracks_are_placed_in_time_by_their_arrangement() {
    let builders = format!("{PEDESTAL}\nbeat = ae.motion.beat(\"beat\", bpm=120)\nhit = ae.motion.cue(\"hit\", s(3))");
    let motion = "ae.seq(\
        ae.motion.rise(\"up\", box, by=cm(2), driver=ae.motion.ease(s(1))),\
        ae.par(ae.motion.spin(\"spin\", box, by=deg(90), driver=ae.motion.ease(ms(500))), ae.hold(s(2))),\
        ae.stagger(ae.motion.pop(\"p1\", ped, driver=ae.motion.ease(s(1))), ae.motion.fade(\"f1\", box, start=0.0, driver=ae.motion.ease(s(1))), every=ms(250)),\
        ae.sync(ae.motion.orbit(\"turn\", cam, by=deg(30), driver=ae.motion.ease(s(1))), hit),\
        ae.on_beat(ae.motion.dolly(\"push\", cam, by=cm(-10), driver=ae.motion.ease(s(1))), beat, 8))";
    let args = format!("nodes=[ped, box], camera=cam, markers=[beat, hit], motion={motion}");
    let builders = format!("{builders}\ncam = ae.cam.shot(\"cam\", target=ped)");
    let (r, out) = run(&compile(&builders, &args));
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let span = |s: &str| r.spans[&id(s)];
    assert_eq!(span("up"), (0.0, 1.0));
    assert_eq!(span("spin"), (1.0, 1.5));
    assert_eq!(span("p1"), (3.0, 4.0));
    assert_eq!(span("f1"), (3.25, 4.25));
    assert_eq!(span("turn"), (3.0, 4.0));
    assert_eq!(span("push"), (4.0, 5.0));
    assert_eq!(r.duration, 5.0);
}

#[test]
fn two_tracks_on_one_property_at_once_are_refused() {
    let motion = "ae.par(ae.motion.rise(\"a\", box, by=cm(2)), ae.motion.rise(\"b\", box, by=cm(3)))";
    let args = format!("nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped), motion={motion}");
    let (r, out) = run(&compile(PEDESTAL, &args));
    assert!(r.is_none());
    assert_eq!(codes(&out), ["SLV005"]);
}

#[test]
fn ids_of_the_wrong_kind_and_unknown_ids_are_reported() {
    let args = "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped), \
        motion=ae.motion.dolly(\"push\", ae.cam.shot(\"cam\", target=ped), by=cm(5), driver=ae.motion.ease(s(1)))";
    let mut scene = compile(PEDESTAL, args);
    let Some(Clip::Dolly { target, .. }) = &mut scene.motion else { unreachable!() };
    *target = id("box");
    let (_, out) = run(&scene);
    assert_eq!(codes(&out), ["SLV002"]);
    let Some(Clip::Dolly { target, .. }) = &mut scene.motion else { unreachable!() };
    *target = id("nobody");
    let (_, out) = run(&scene);
    assert_eq!(codes(&out), ["SLV001"]);
}

#[test]
fn a_pop_grows_from_where_the_node_touches_its_support() {
    let args = "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped), motion=ae.motion.pop(\"pop\", box, driver=ae.motion.ease(s(1)))";
    let (r, out) = run(&compile(PEDESTAL, args));
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let base = |t: f64| r.at(t).nodes[&id("box")].0.apply([0.0, -0.03, 0.0]);
    let rest = r.rest[&id("box")].apply([0.0, -0.03, 0.0]);
    for t in [0.0, 0.3, 0.7, 1.0] {
        assert!((0..3).all(|k| (base(t)[k] - rest[k]).abs() < 1e-9), "t={t}: {:?}", base(t));
    }
    assert_eq!(r.at(0.0).nodes[&id("box")].0.scale, 0.0);
    assert_eq!(r.at(2.0).nodes[&id("box")].0.scale, 1.0);
}

#[test]
fn a_follower_lags_its_leader() {
    let builders = format!("{PEDESTAL}\nlid = ae.place_on(ae.geo.round_box(\"lid\", (cm(4), cm(1), cm(4))), box)");
    let motion = "ae.par(ae.motion.rise(\"up\", box, by=cm(10), driver=ae.motion.ease(s(1), \"linear\")), \
        ae.motion.follow(\"trail\", lid, box, lag=ms(200)))";
    let args = format!("nodes=[ped, box, lid], camera=ae.cam.shot(\"cam\", target=ped), motion={motion}");
    let (r, out) = run(&compile(&builders, &args));
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let y = |n: &str, t: f64| r.at(t).nodes[&id(n)].0.translation[1];
    let lift = |n: &str, t: f64| y(n, t) - r.rest[&id(n)].translation[1];
    // The box rises from 10 cm below; held by it, the lid rises with it 200 ms late.
    assert!((lift("box", 0.5) + 0.05).abs() < 1e-9, "{}", lift("box", 0.5));
    assert!((lift("lid", 0.5) + 0.07).abs() < 1e-9, "{}", lift("lid", 0.5));
    assert_eq!(r.spans[&id("trail")], (0.0, 1.2));
}

#[test]
fn resolving_twice_gives_the_same_poses() {
    let builders = "ped = ae.geo.round_box(\"ped\", (cm(100), cm(10), cm(100)))\n\
        hero = ae.place_on(ae.geo.round_box(\"hero\", (cm(10), cm(20), cm(10))), ped)\n\
        orb = ae.place_on(ae.geo.sphere(\"orb\", cm(4)), ped)";
    let args = "nodes=[ped, hero, orb], camera=ae.cam.shot(\"cam\", target=hero), \
        constraints=[ae.frame(orb, slot=\"third_right\"), ae.separate(hero, orb)]";
    let scene = compile(builders, args);
    let (a, b) = (run(&scene).0.unwrap(), run(&scene).0.unwrap());
    assert_eq!(a.rest, b.rest);
    assert_eq!(a.at(0.5), b.at(0.5));
}

#[test]
fn outputs_beyond_what_the_engine_renders_are_refused() {
    let base = compile(PEDESTAL, "nodes=[ped, box], camera=ae.cam.shot(\"cam\", target=ped)");
    for (resolution, fps) in [([0, 1080], 30), ([1920, 1], 30), ([8192, 16], 30), ([1920, 1080], 1000)] {
        let mut scene = base.clone();
        scene.output.resolution = resolution;
        scene.output.fps = fps;
        let (r, out) = run(&scene);
        assert!(r.is_none() && codes(&out).contains(&"SLV007"), "{resolution:?} {fps}: {out:?}");
    }
    let mut long = base.clone();
    long.output.duration = Some(aes_ir::Duration(3600.0));
    assert_eq!(codes(&run(&long).1), ["SLV007"]);
}

#[test]
fn an_orthographic_frame_is_as_tall_as_it_says_from_any_distance() {
    let shot = |distance: u32, height: u32| {
        let camera = format!(
            "camera=ae.cam.shot(\"cam\", target=ped, azimuth=deg(0), elevation=deg(0), distance=cm({distance}), ortho_height=cm({height}))"
        );
        run(&compile(PEDESTAL, &format!("nodes=[ped, box], {camera}")))
    };
    for distance in [100, 500] {
        let camera = shot(distance, 40).0.unwrap().rest_camera;
        assert_eq!(camera.fstop, None);
        let [x, y, z] = camera.target;
        let ([across, down], _) = camera.project([x + 0.1, y + 0.1, z + 0.3], [200, 100]).unwrap();
        assert!((across - 0.625).abs() < 1e-9 && (down - 0.25).abs() < 1e-9, "from {distance} cm: {across}, {down}");
    }
    assert_eq!(codes(&shot(100, 0).1), ["SLV006"]);
}

/// Two balls, one in a group, before `camera`, moved by `clip`.
fn keyed(camera: &str, clip: &str) -> (Option<Resolved>, Vec<Diagnostic>) {
    let builders = format!(
        "a = ae.geo.sphere(\"a\", cm(5), material=ae.mat.plastic(\"#ff0000\"))\n\
         duo = ae.geo.group(\"duo\", ae.geo.sphere(\"b\", cm(5)), ae.geo.sphere(\"c\", cm(5)))\n\
         cam = ae.cam.shot(\"cam\", target=a, distance=m(1){camera})\n\
         sun = ae.light.sun(\"sun\", azimuth=deg(0), elevation=deg(30))\n\
         green = ae.color.linear(\"#00ff00\")"
    );
    let src = format!(
        "import aesthetic as ae\nfrom aesthetic.units import cm, mm, deg, m, s, ms\n{builders}\n\
         look = ae.presets.clean().replace(lights=(sun,), environment=ae.light.flat(\"#000000\"))\n\
         scene = ae.scene(\"main\", nodes=[a, duo], camera=cam, look=look, motion={clip})\n"
    );
    run(&aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}")))
}

#[test]
fn keys_drive_the_camera_the_lights_the_sky_and_a_groups_materials() {
    let (r, out) = keyed(
        "",
        "ae.par(\n\
         ae.motion.camera_keys(\"zoom\", cam, aim=[(s(0), (cm(0), cm(0), cm(0))), (s(2), (cm(20), cm(0), cm(0)))], lens=[(s(0), mm(50)), (s(2), mm(100))], fstop=[(s(0), 2.0)], curve=\"linear\"),\n\
         ae.motion.light_keys(\"dawn\", sun, azimuth=[(s(0), deg(0)), (s(2), deg(90))], elevation=[(s(0), deg(10))], exposure=[(s(0), -4.0), (s(2), 2.0)], kelvin=[(s(0), 3000.0)], curve=\"linear\"),\n\
         ae.motion.sky_keys(\"sky\", exposure=[(s(0), 0.0), (s(2), 1.0)], color=[(s(0), green)], curve=\"linear\"),\n\
         ae.motion.material_keys(\"tint\", duo, color=[(s(0), green)], roughness=[(s(0), 0.0), (s(2), 1.0)], emission=[(s(0), 0.0), (s(2), 3.0)], bezier=(0.0, 0.0, 1.0, 1.0)))",
    );
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let (rest, f) = (r.rest_frame(), r.at(1.0));
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a}, not {b}");
    // Halfway: the camera and its aim have shifted alike.
    near(f.camera.target[0] - rest.camera.target[0], 0.1);
    near(f.camera.eye[0] - rest.camera.eye[0], 0.1);
    near(f.camera.lens, 0.075);
    assert_eq!(f.camera.fstop, Some(2.0));
    let sun = &f.lights[0];
    near(sun.azimuth.0, std::f64::consts::FRAC_PI_4);
    near(sun.elevation.0, 10f64.to_radians());
    assert_eq!((sun.exposure, sun.kelvin), (-1.0, 3000.0));
    let green = aes_ir::Rgb::from_rec709([0.0, 1.0, 0.0]);
    near(f.environment.exposure, 0.5);
    let aes_ir::Sky::Flat { color } = f.environment.sky else { panic!("a flat sky") };
    // The program's own numbers are rounded.
    assert!((color.0[1] - green.0[1]).abs() < 1e-6);
    // The keys reach the group's members and nothing else.
    assert_eq!(r.materials(&f, &id("a")), &r.shapes[&id("a")].materials[..]);
    for ball in ["b", "c"] {
        let m = &r.materials(&f, &id(ball))[0];
        assert_eq!(m.base_color, color);
        near(m.specular_roughness, 0.5);
        near(m.emission_luminance, 1.5);
    }
}

#[test]
fn a_height_key_resizes_an_orthographic_frame() {
    let clip = "ae.motion.camera_keys(\"zoom\", cam, height=[(s(0), cm(40)), (s(2), cm(20))], curve=\"linear\")";
    let r = keyed(", ortho_height=cm(40)", clip).0.unwrap();
    assert!((r.at(1.0).camera.half([100, 100])[1] - 0.15).abs() < 1e-9);
}

#[test]
fn keys_with_nothing_to_drive_and_backward_beziers_are_refused() {
    let ortho = ", ortho_height=cm(40)";
    let cases = [
        ("", "ae.motion.camera_keys(\"k\", cam, height=[(s(0), cm(40))])", "SLV008"),
        (ortho, "ae.motion.camera_keys(\"k\", cam, lens=[(s(0), mm(50))])", "SLV008"),
        ("", "ae.motion.sky_keys(\"k\", rotation=[(s(0), deg(5))])", "SLV008"),
        ("", "ae.motion.camera_keys(\"k\", cam, lens=[(s(0), mm(0))])", "SLV006"),
        ("", "ae.motion.sky_keys(\"k\", exposure=[(s(1), 0.0), (s(1), 1.0)])", "SLV006"),
        ("", "ae.motion.sky_keys(\"k\", exposure=[(s(1), 0.0)], bezier=(1.2, 0.0, 0.5, 1.0))", "SLV009"),
    ];
    for (camera, clip, code) in cases {
        let (r, out) = keyed(camera, clip);
        assert!(r.is_none() && codes(&out) == [code], "{clip}: {out:?}");
    }
}

#[test]
fn a_duration_of_n_frames_has_n_frames() {
    let ball =
        compile("ball = ae.geo.sphere(\"ball\", cm(5))", "nodes=[ball], camera=ae.cam.shot(\"cam\", target=ball)");
    let mut scene = run(&ball).0.unwrap();
    for fps in [24, 25, 30, 50, 60] {
        scene.scene.output.fps = fps;
        for n in 1..1000u32 {
            let exact = f64::from(n) / f64::from(fps);
            for duration in [exact, (exact * 1e4).round() / 1e4] {
                scene.duration = duration;
                assert_eq!(scene.frames(), u64::from(n), "{duration} s at {fps}");
            }
            scene.duration = exact + 0.1 / f64::from(fps);
            assert_eq!(scene.frames(), u64::from(n) + 1);
        }
    }
}

#[test]
fn step_wiggle_repeat_camera_rig_and_grade_keys_resolve() {
    let src = r##"
import aesthetic as ae
from aesthetic.units import cm, deg, m, s

a = ae.geo.sphere("a", cm(5))
b = ae.geo.sphere("b", cm(5))
c = ae.geo.sphere("c", cm(5))
cam = ae.cam.shot("cam", target=a, distance=m(1))
motion = ae.par(
    ae.motion.rise("r", a, by=cm(20), driver=ae.motion.step(s(2))),
    ae.motion.repeat(ae.motion.rise("r2", b, by=cm(10), driver=ae.motion.ease(s(1), curve="linear")), count=2, ping_pong=True),
    ae.motion.rise("w", c, by=cm(10), driver=ae.motion.wiggle(s(2), amplitude=0.5, frequency=3.0, seed=7)),
    ae.motion.camera_rig_keys("rig", cam, roll=[(s(0), deg(0)), (s(2), deg(10))], shift_x=[(s(0), 0.0), (s(2), 0.2)], shift_y=[(s(0), 0.0), (s(2), -0.1)], curve="linear"),
    ae.motion.grade_keys("grade", exposure=[(s(0), 0.0), (s(2), 1.0)], contrast=[(s(0), 1.0), (s(2), 1.4)], saturation=[(s(0), 1.0), (s(2), 0.6)], curve="linear"),
)
look = ae.presets.clean().replace(environment=ae.light.flat("#000000"))
scene = ae.scene("main", nodes=[a, b, c], camera=cam, look=look, motion=motion)
"##;
    let (r, out) = run(&aes_dsl::compile(src).unwrap_or_else(|e| panic!("{e:?}")));
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let rest_a = r.rest_frame().nodes[&id("a")].0.translation[1];
    let rest_b = r.rest_frame().nodes[&id("b")].0.translation[1];
    let rest_c = r.rest_frame().nodes[&id("c")].0.translation[1];
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a}, not {b}");
    // `rise` enters from -by up to rest (0.0).
    // Step(2s): holds -0.20m until t=2.0s, then jumps to rest (0.0).
    near(r.at(1.0).nodes[&id("a")].0.translation[1] - rest_a, -0.20);
    near(r.at(2.0).nodes[&id("a")].0.translation[1] - rest_a, 0.0);
    // Ping-pong repeat over 2x1s: t=0 -> -0.10, t=1.0 -> 0.0, t=1.5 -> -0.05, t=2.0 -> -0.10.
    near(r.at(1.0).nodes[&id("b")].0.translation[1] - rest_b, 0.0);
    near(r.at(1.5).nodes[&id("b")].0.translation[1] - rest_b, -0.05);
    near(r.at(2.0).nodes[&id("b")].0.translation[1] - rest_b, -0.10);
    // Deterministic wiggle moves c away from rest at mid-clip.
    let wc = r.at(0.73).nodes[&id("c")].0.translation[1] - rest_c;
    assert!(wc.abs() > 1e-4 && wc.is_finite(), "wiggle offset: {wc}");
    assert_eq!(wc, r.at(0.73).nodes[&id("c")].0.translation[1] - rest_c);
    // Camera rig keys interpolate roll and shift.
    let f1 = r.at(1.0);
    near(f1.camera.roll, 5f64.to_radians());
    near(f1.camera.shift[0], 0.1);
    near(f1.camera.shift[1], -0.05);
    // Grade keys interpolate exposure/contrast/saturation via Resolved::grade_at.
    let g1 = r.grade_at(1.0);
    near(g1.exposure, 0.5);
    near(g1.contrast, 1.2);
    near(g1.saturation, 0.8);
}

#[test]
fn repeat_ping_pong_reverses_seq_child_order_and_rejects_zero_count() {
    let src = r##"
import aesthetic as ae
from aesthetic.units import cm, m, s

a = ae.geo.sphere("a", cm(5))
cam = ae.cam.shot("cam", target=a, distance=m(1))
motion = ae.motion.repeat(
    ae.seq(
        ae.motion.move("m1", a, start=(cm(0), cm(0), cm(0)), end=(cm(100), cm(0), cm(0)), driver=ae.motion.ease(s(1), curve="linear")),
        ae.motion.move("m2", a, start=(cm(100), cm(0), cm(0)), end=(cm(100), cm(200), cm(0)), driver=ae.motion.ease(s(1), curve="linear")),
    ),
    count=2,
    ping_pong=True,
)
look = ae.presets.clean().replace(environment=ae.light.flat("#000000"))
scene = ae.scene("main", nodes=[a], camera=cam, look=look, motion=motion)
"##;
    let mut s = aes_dsl::compile(src).unwrap_or_else(|e| panic!("{e:?}"));
    let (r, out) = run(&s);
    let r = r.unwrap_or_else(|| panic!("{out:?}"));
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a}, not {b}");
    let rest = r.rest_frame().nodes[&id("a")].0.translation;
    // Forward pass: t=0..1 moves X 0->1, t=1..2 moves Y 0->2.
    // Reverse pass (ping_pong): t=2..3 reverses m2 FIRST (Y 2->0 at X=1), then t=3..4 reverses m1 (X 1->0 at Y=0)!
    let p25 = r.at(2.5).nodes[&id("a")].0.translation;
    near(p25[0] - rest[0], 1.0);
    near(p25[1] - rest[1], 1.0);
    let p35 = r.at(3.5).nodes[&id("a")].0.translation;
    near(p35[0] - rest[0], 0.5);
    near(p35[1] - rest[1], 0.0);

    // count == 0 must be rejected under SLV006.
    if let Some(Clip::Repeat { count, .. }) = &mut s.motion {
        *count = 0;
    }
    let (r0, found) = run(&s);
    assert!(r0.is_none());
    assert!(found.iter().any(|d| d.code == "SLV006"), "expected SLV006 for count=0: {found:?}");
}
