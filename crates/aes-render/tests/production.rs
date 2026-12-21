use aes_assets::Registry;
use aes_ir::{Material, NodeId, Rgb};
use aes_render::{Gpu, blackbody, production};
use aes_scene::Resolved;

const SIZE: usize = 48;

fn registry() -> Registry {
    Registry::open(&std::env::temp_dir().join(format!("aes-production-{}", std::process::id()))).unwrap()
}

/// `nodes` and `extra` scene arguments, at 48 px square.
fn resolve(nodes: &str, extra: &str) -> Resolved {
    let src = format!(
        r##"
import aesthetic as ae
from aesthetic.units import cm, deg, s, ms

{nodes}
scene = ae.scene("main", nodes=[ball], resolution=({SIZE}, {SIZE}), {extra})
"##
    );
    let scene = aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let mut out = vec![];
    aes_scene::resolve(&scene, &registry(), &mut out).unwrap_or_else(|| panic!("{out:?}"))
}

const BALL: &str = r#"ball = ae.geo.sphere("ball", cm(10))"#;

fn look(environment: &str) -> String {
    format!(
        r#"camera=ae.cam.shot("cam", target=ball, azimuth=deg(0), elevation=deg(0), distance=cm(60)),
           look=ae.presets.clean().replace(lights=(), environment={environment})"#
    )
}

fn with(mut scene: Resolved, material: Material) -> Resolved {
    let shape = scene.shapes.get_mut(&NodeId("ball".into())).unwrap();
    shape.materials.iter_mut().for_each(|m| *m = material.clone());
    scene
}

/// Mean RGB over the pixels whose alpha is at least `min` within `r` of the center.
fn mean(px: &[[f32; 4]], r: f32, min: f32) -> [f32; 3] {
    let c = SIZE as f32 / 2.0;
    let inside: Vec<&[f32; 4]> = px
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let (x, y) = ((i % SIZE) as f32 + 0.5 - c, (i / SIZE) as f32 + 0.5 - c);
            (x * x + y * y).sqrt() <= r && p[3] >= min
        })
        .map(|(_, p)| p)
        .collect();
    assert!(!inside.is_empty());
    [0, 1, 2].map(|k| inside.iter().map(|p| p[k]).sum::<f32>() / inside.len() as f32)
}

#[test]
fn white_lobes_in_a_white_world_reflect_all_of_it() {
    // A white furnace: whatever a lossless lobe scatters, the uniform world sends back.
    let gpu = Gpu::new().unwrap();
    let white = Rgb([1.0; 3]);
    let diffuse = Material { base_color: white, specular_weight: 0.0, ..Material::DEFAULT };
    let glass = Material { transmission_weight: 1.0, specular_roughness: 0.0, ..Material::DEFAULT };
    let metal = Material { base_color: white, base_metalness: 1.0, specular_roughness: 0.05, ..Material::DEFAULT };
    for (name, m) in [("diffuse", diffuse), ("glass", glass), ("metal", metal)] {
        let scene = with(resolve(BALL, &look(r##"ae.light.flat("#ffffff")"##)), m);
        let image = production(&gpu, &scene, &registry(), 0.0, 32).unwrap();
        let rgb = mean(&image.pixels, 8.0, 1.0);
        assert!(rgb.iter().all(|c| (c - 1.0).abs() < 0.04), "{name}: {rgb:?}");
    }
}

#[test]
fn a_softbox_lights_by_its_exposure_over_distance_squared() {
    // Straight above a white diffuse ball, a small softbox of exposure 1 at 1.2 m gives the
    // top 2 / 1.2² of irradiance, so radiance 2 / (1.44 π); the world is black.
    let gpu = Gpu::new().unwrap();
    let extra = r##"camera=ae.cam.shot("cam", target=ball, azimuth=deg(0), elevation=deg(89), distance=cm(60)),
           look=ae.presets.clean().replace(
               lights=(ae.light.softbox("key", azimuth=deg(0), elevation=deg(90), size=(cm(4), cm(4)), exposure=1.0),),
               environment=ae.light.flat("#000000"))"##;
    let white = Material { base_color: Rgb([1.0; 3]), specular_weight: 0.0, ..Material::DEFAULT };
    let scene = with(resolve(BALL, extra), white);
    let image = production(&gpu, &scene, &registry(), 0.0, 64).unwrap();
    let rgb = mean(&image.pixels, 2.0, 1.0);
    // The top of the ball is 10 cm nearer the light than its center; the light is a
    // 6500 K blackbody of luminance 1.
    let gain = 2.0 / (1.1f64.powi(2) * std::f64::consts::PI);
    let expect = blackbody(aes_ir::NEUTRAL_KELVIN).map(|c| (c * gain) as f32);
    assert!((0..3).all(|k| (rgb[k] - expect[k]).abs() < 0.04 * expect[k]), "{rgb:?} vs {expect:?}");
}

#[test]
fn the_world_shows_only_when_visible_and_frames_repeat_exactly() {
    let gpu = Gpu::new().unwrap();
    let hidden = resolve(BALL, &look(r##"ae.light.flat("#808080")"##));
    let shown = resolve(BALL, &look(r##"ae.light.flat("#808080", visible=True)"##));
    let a = production(&gpu, &hidden, &registry(), 0.0, 4).unwrap();
    assert_eq!(a.pixels[0][3], 0.0);
    assert!(a.pixels[SIZE * SIZE / 2 + SIZE / 2][3] == 1.0);
    let b = production(&gpu, &shown, &registry(), 0.0, 4).unwrap();
    let aes_ir::Sky::Flat { color } = shown.scene.look.environment.sky else { unreachable!() };
    let corner = b.pixels[0];
    // OIDN's network moves even a flat color by a few percent.
    let tolerance = if cfg!(feature = "oidn") { 0.01 } else { 1e-3 };
    assert!(corner[3] == 1.0 && (corner[1] - color.0[1] as f32).abs() < tolerance, "{corner:?} vs {color:?}");
    assert_eq!(b, production(&gpu, &shown, &registry(), 0.0, 4).unwrap());
}

#[test]
fn a_fast_move_smears_across_the_shutter() {
    let gpu = Gpu::new().unwrap();
    let nodes = format!(
        "{BALL}\nzip = ae.motion.keys(\"zip\", ball, position=[(s(0), (cm(-150), cm(0), cm(0))), (s(1), (cm(150), cm(0), cm(0)))], curve=\"linear\")"
    );
    let partial = |shutter: &str| {
        let extra = format!("{}, motion=zip, shutter={shutter}", look(r##"ae.light.flat("#ffffff")"##));
        let image = production(&gpu, &resolve(&nodes, &extra), &registry(), 0.5, 16).unwrap();
        image.pixels.iter().filter(|p| p[3] > 0.1 && p[3] < 0.9).count()
    };
    let (still, blurred) = (partial("deg(1)"), partial("deg(180)"));
    assert!(blurred > 3 * still.max(1), "{still} → {blurred}");
}
