use aes_assets::Registry;
use aes_ir::{Grade, Tonemap};
use aes_media::Image;
use aes_render::{Gpu, View, blackbody, draft, grade};
use aes_scene::Resolved;

/// A box on a pedestal before a flat blue surround, the camera on the box.
fn scene() -> Resolved {
    let src = r##"
import aesthetic as ae
from aesthetic.units import cm, deg

ped = ae.geo.round_box("ped", (cm(40), cm(10), cm(40)))
box = ae.place_on(ae.geo.round_box("box", (cm(10), cm(10), cm(10)), material=ae.mat.plastic("#ff0000")), ped)
scene = ae.scene(
    "main",
    nodes=[ped, box],
    camera=ae.cam.shot("cam", target=box, azimuth=deg(0), elevation=deg(0), distance=cm(80)),
    look=ae.presets.clean().replace(environment=ae.light.flat("#2040ff", visible=True)),
)
"##;
    let scene = aes_dsl::compile(src).unwrap_or_else(|e| panic!("{e:?}"));
    let root = std::env::temp_dir().join(format!("aes-render-{}", std::process::id()));
    let mut out = vec![];
    aes_scene::resolve(&scene, &Registry::open(&root).unwrap(), &mut out).unwrap_or_else(|| panic!("{out:?}"))
}

fn at(d: &aes_render::Draft, x: u32, y: u32) -> Option<&str> {
    let id = d.ids[(y * d.color.size[0] + x) as usize];
    (id > 0).then(|| d.legend[id as usize - 1].0.as_str())
}

#[test]
fn the_camera_draft_names_and_measures_what_it_sees() {
    let (gpu, scene) = (Gpu::new().unwrap(), scene());
    let d = draft(&gpu, &scene, &scene.at(0.0), View::Camera, [160, 90]);
    assert_eq!(at(&d, 80, 45), Some("box"));
    // Level and 80 cm from the box's center, so its front face is 75 cm away.
    let depth = d.depth[(45 * 160 + 80) as usize];
    assert!((depth - 0.75).abs() < 1e-3, "{depth}");
    assert_eq!(at(&d, 2, 2), None);
    assert!(d.depth[0].is_infinite());
    // The surround is the flat environment, and the box is lit red.
    let [r, g, b, a] = d.color.pixels[0];
    assert!(b > r && b > g && a == 1.0, "{:?}", d.color.pixels[0]);
    let [r, g, b, _] = d.color.pixels[(45 * 160 + 80) as usize];
    assert!(r > 5.0 * g && r > 5.0 * b, "{r} {g} {b}");
    assert_eq!(d, draft(&gpu, &scene, &scene.at(0.0), View::Camera, [160, 90]));
}

#[test]
fn the_side_views_frame_every_node_along_their_axis() {
    let (gpu, scene) = (Gpu::new().unwrap(), scene());
    let rows = |d: &aes_render::Draft, name: &str| -> Vec<u32> {
        let w = d.color.size[0];
        (0..d.ids.len() as u32).filter(|i| at(d, i % w, i / w) == Some(name)).map(|i| i / w).collect()
    };
    for view in [View::Front, View::Side] {
        let d = draft(&gpu, &scene, &scene.at(0.0), view, [120, 120]);
        // The box sits on top, above every row of the pedestal.
        let (top, bottom) = (rows(&d, "box"), rows(&d, "ped"));
        assert!(top.iter().max() < bottom.iter().min(), "{view:?}");
    }
    let d = draft(&gpu, &scene, &scene.rest_frame(), View::Top, [120, 120]);
    // From above the box covers the middle, and the pedestal shows around it.
    assert_eq!(at(&d, 60, 60), Some("box"));
    assert_eq!(at(&d, 60, 20), Some("ped"));
}

fn gray(v: f32) -> Image {
    Image { size: [1, 1], pixels: vec![[v, v, v, 1.0]] }
}

fn neutral() -> Grade {
    Grade {
        exposure: 0.0,
        contrast: 1.0,
        saturation: 1.0,
        white_balance: aes_ir::NEUTRAL_KELVIN,
        bloom: 0.0,
        halation: 0.0,
        vignette: 0.0,
        grain: 0.0,
        tonemap: Tonemap::Agx,
    }
}

#[test]
fn a_light_at_the_white_balance_renders_white() {
    for kelvin in [2700.0, 4000.0, 6500.0, 10000.0] {
        let c = blackbody(kelvin).map(|v| (v * 0.3) as f32);
        let g = Grade { white_balance: kelvin, ..neutral() };
        let [r, gr, b, _] = grade(&Image { size: [1, 1], pixels: vec![[c[0], c[1], c[2], 1.0]] }, &g, 0).pixels[0];
        assert!((r - gr).abs() < 2e-3 && (b - gr).abs() < 2e-3, "{kelvin} K: {r} {gr} {b}");
    }
}

#[test]
fn exposure_is_a_gain_and_agx_puts_mid_gray_near_half() {
    let g = neutral();
    let mid = grade(&gray(0.18), &g, 0).pixels[0][1];
    assert!((mid - 0.5).abs() < 0.02, "{mid}");
    let pushed = grade(&gray(0.09), &Grade { exposure: 1.0, ..g.clone() }, 0).pixels[0][1];
    assert!((pushed - mid).abs() < 1e-4);
    let levels: Vec<f32> = [0.001, 0.01, 0.1, 1.0, 10.0, 100.0].map(|v| grade(&gray(v), &g, 0).pixels[0][1]).to_vec();
    assert!(levels.windows(2).all(|w| w[0] < w[1]) && levels[5] <= 1.0, "{levels:?}");
}

#[test]
fn grain_changes_with_the_frame_and_vignette_darkens_the_corners() {
    let flat = Image { size: [64, 36], pixels: vec![[0.18, 0.18, 0.18, 1.0]; 64 * 36] };
    let g = Grade { grain: 0.02, ..neutral() };
    assert_eq!(grade(&flat, &g, 3), grade(&flat, &g, 3));
    assert_ne!(grade(&flat, &g, 3), grade(&flat, &g, 4));
    let v = grade(&flat, &Grade { vignette: 0.3, ..neutral() }, 0);
    assert!(v.pixels[0][1] < v.pixels[18 * 64 + 32][1] - 0.05);
}

#[test]
fn bloom_spreads_a_highlight() {
    let mut spot = Image { size: [64, 64], pixels: vec![[0.0, 0.0, 0.0, 1.0]; 64 * 64] };
    spot.pixels[32 * 64 + 32] = [500.0, 500.0, 500.0, 1.0];
    let near = |b: f64| grade(&spot, &Grade { bloom: b, ..neutral() }, 0).pixels[32 * 64 + 34][1];
    assert!(near(0.05) > near(0.0) + 0.01, "{} {}", near(0.05), near(0.0));
}
