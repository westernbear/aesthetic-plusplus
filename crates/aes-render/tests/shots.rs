//! What the path tracer makes of bulbs, spots, relief and the camera's shift, roll and views.

use aes_assets::Registry;
use aes_media::Image;
use aes_scene::Resolved;
use aesthetic_plusplus_render::{Gpu, Tracer, blackbody};
use std::sync::OnceLock;

const SIZE: usize = 48;

fn gpu() -> &'static Gpu {
    static GPU: OnceLock<Gpu> = OnceLock::new();
    GPU.get_or_init(|| Gpu::new().unwrap())
}

fn registry() -> Registry {
    Registry::open(&std::env::temp_dir().join(format!("aes-shots-{}", std::process::id()))).unwrap()
}

/// `builders` that make `nodes`, seen by `camera` under `lights` in `world`, and more scene arguments.
fn resolve(builders: &str, nodes: &str, camera: &str, lights: &str, world: &str, more: &str) -> Resolved {
    let src = format!(
        r##"
import aesthetic as ae
from aesthetic.units import cm, deg, m

matte = ae.mat.DEFAULT.replace(base_color=ae.color.linear("#ffffff"), specular_weight=0.0)
{builders}
scene = ae.scene(
    "main", nodes=[{nodes}], camera=ae.cam.shot({camera}), resolution=({SIZE}, {SIZE}),
    look=ae.presets.clean().replace(lights=[{lights}], environment=ae.light.flat({world})), {more})
"##
    );
    let scene = aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    let mut out = vec![];
    aes_scene::resolve(&scene, &registry(), &mut out).unwrap_or_else(|| panic!("{out:?}"))
}

fn trace(scene: &Resolved, spp: u32) -> Image {
    Tracer::new(gpu(), scene, &registry()).unwrap().still(&scene.rest_frame(), spp).unwrap()
}

const BALL: &str = r#"ball = ae.geo.sphere("ball", cm(10), material=matte)"#;
/// Straight down on the ball from 60 cm.
const ABOVE: &str = r#""cam", target=ball, azimuth=deg(0), elevation=deg(89), distance=cm(60)"#;

#[test]
fn a_bulb_and_a_spot_light_as_a_softbox_does_and_a_spot_only_in_its_cone() {
    // A plate, so that what a narrow cone leaves out shows.
    let plate = r#"ball = ae.geo.cylinder("ball", cm(20), cm(20), material=matte)"#;
    let shot = |light: &str| {
        let light = format!("ae.light.{light}, azimuth=deg(0), elevation=deg(90), radius=cm(2), exposure=1.0)");
        trace(&resolve(plate, "ball", ABOVE, &light, "\"#000000\"", ""), 128).pixels
    };
    // Exposure 1 at 1.2 m from the plate's middle, whose top is 10 cm nearer.
    let gain = 2.0 / (1.1f64.powi(2) * std::f64::consts::PI);
    let expect = blackbody(aes_ir::NEUTRAL_KELVIN).map(|c| (c * gain) as f32);
    let (bulb, spot) = (shot("bulb(\"key\""), shot("spot(\"key\", cone=deg(8), blend=0.0"));
    let mean = |px: &[[f32; 4]], x: usize| {
        let block = (0..36).map(|i| px[(SIZE / 2 - 3 + i / 6) * SIZE + x - 3 + i % 6]);
        block.fold([0.0; 3], |sum, p| [0, 1, 2].map(|k| sum[k] + p[k] / 36.0))
    };
    for px in [&bulb, &spot] {
        let rgb = mean(px, SIZE / 2);
        assert!((0..3).all(|k| (rgb[k] - expect[k]).abs() < 0.05 * expect[k]), "{rgb:?} vs {expect:?}");
    }
    // The cone lights 8 cm to each side and blurs over 2 more; an eighth into the picture is past it.
    let (lit, dark) = (mean(&bulb, SIZE / 8), mean(&spot, SIZE / 8));
    assert!(lit[1] > 0.8 * expect[1] && dark[1] < 0.02 * expect[1], "{lit:?} {dark:?}");
}

#[test]
fn a_camera_shifts_and_rolls_the_picture() {
    let center = |target: &str, more: &str| {
        let builders = format!("{BALL}\naim = ae.at(ae.geo.group(\"aim\"), ({target}))");
        let camera = format!("\"cam\", target=aim, azimuth=deg(0), elevation=deg(0), distance=m(1){more}");
        let mut sum = [0.0f32; 3];
        for (i, p) in
            trace(&resolve(&builders, "ball, aim", &camera, "", "\"#ffffff\"", ""), 4).pixels.iter().enumerate()
        {
            let at = [(i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5, 1.0];
            sum = [0, 1, 2].map(|k| sum[k] + at[k] * p[3]);
        }
        [sum[0] / sum[2] / SIZE as f32, sum[1] / sum[2] / SIZE as f32]
    };
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.02 && (a[1] - b[1]).abs() < 0.02;
    let origin = "cm(0), cm(0), cm(0)";
    // A camera shifted right and up sees the ball further left and down.
    let (middle, shifted) = (center(origin, ""), center(origin, ", shift=(0.25, 0.125)"));
    assert!(near(middle, [0.5, 0.5]) && near(shifted, [0.25, 0.625]), "{middle:?} {shifted:?}");
    // Aimed left of the ball, it is right of the middle; tipped a quarter turn to the right, on top.
    let (right, tipped) = (center("cm(-10), cm(0), cm(0)", ""), center("cm(-10), cm(0), cm(0)", ", roll=deg(90)"));
    let off = right[0] - 0.5;
    assert!(off > 0.05 && near(tipped, [0.5, 0.5 - off]), "{right:?} {tipped:?}");
}

#[test]
fn a_backdrop_is_seen_and_does_not_light() {
    let camera = r#""cam", target=ball, azimuth=deg(0), elevation=deg(0), distance=m(1)"#;
    let scene = resolve(BALL, "ball", camera, "", r##""#ffffff", backdrop="#ff0000""##, "");
    let image = trace(&scene, 16);
    let red = scene.scene.look.environment.backdrop.unwrap().0;
    let (corner, ball) = (image.pixels[0], image.pixels[SIZE * SIZE / 2 + SIZE / 2]);
    assert!((0..3).all(|k| (corner[k] - red[k] as f32).abs() < 0.02), "{corner:?}");
    assert!((ball[0] - ball[2]).abs() < 0.05 && ball[0] > 0.8, "the white sky lights it: {ball:?}");
}

#[test]
fn relief_shows_by_its_weight() {
    let varied = |weight: f64| {
        let plate = format!(
            "bumps = ae.tex.math(\"multiply\", ae.tex.wave(3.0, \"bands_x\"), 0.01)\n\
             ball = ae.geo.cylinder(\"ball\", cm(30), cm(2), \
             material=ae.mat.vary(matte, \"height\", bumps).replace(height_weight={weight:?}))"
        );
        let sun = "ae.light.sun(\"key\", azimuth=deg(90), elevation=deg(40))";
        let px = trace(&resolve(&plate, "ball", ABOVE, sun, "\"#000000\"", ""), 32).pixels;
        let row = &px[SIZE / 2 * SIZE + SIZE / 4..SIZE / 2 * SIZE + SIZE * 3 / 4];
        let mean = row.iter().map(|p| p[1]).sum::<f32>() / row.len() as f32;
        (row.iter().map(|p| (p[1] - mean).powi(2)).sum::<f32>() / row.len() as f32).sqrt() / mean
    };
    let [none, half, all] = [0.0, 0.5, 1.0].map(varied);
    assert!(none < 0.05 && half > 2.0 * none && all > 1.2 * half, "{none} {half} {all}");
}

#[test]
fn a_view_is_the_shot_of_a_camera_standing_there() {
    let block = r#"ball = ae.geo.round_box("ball", (cm(10), cm(20), cm(40)), material=matte)"#;
    let other = r#""cam", target=ball, azimuth=deg(0), elevation=deg(0), distance=m(2)"#;
    let there = |id: &str| format!("\"{id}\", target=ball, azimuth=deg(70), elevation=deg(30), distance=m(1)");
    let views = format!("views=[ae.cam.shot({})]", there("side"));
    let scene = resolve(block, "ball", other, "", "\"#ffffff\"", &views);
    let mut frame = scene.rest_frame();
    frame.camera = scene.views()[0].1;
    let seen = Tracer::new(gpu(), &scene, &registry()).unwrap().still(&frame, 8).unwrap();
    let want = trace(&resolve(block, "ball", &there("cam"), "", "\"#ffffff\"", ""), 8);
    let covered: f32 = want.pixels.iter().map(|p| p[3]).sum();
    let apart: f32 = seen.pixels.iter().zip(&want.pixels).map(|(a, b)| (a[3] - b[3]).abs()).sum();
    assert!(covered > 100.0 && apart < 0.02 * covered, "{apart} of {covered}");
}
