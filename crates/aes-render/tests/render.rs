use aes_assets::Registry;
use aes_ir::{Grade, Tonemap};
use aes_media::Image;
use aes_scene::Resolved;
use aesthetic_plusplus_render::{Gpu, View, blackbody, draft, grade, png};
use std::sync::OnceLock;

fn gpu() -> &'static Gpu {
    static GPU: OnceLock<Gpu> = OnceLock::new();
    GPU.get_or_init(|| Gpu::new().unwrap())
}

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

fn at(d: &aesthetic_plusplus_render::Draft, x: u32, y: u32) -> Option<&str> {
    let id = d.ids[(y * d.color.size[0] + x) as usize];
    (id > 0).then(|| d.legend[id as usize - 1].0.as_str())
}

#[test]
fn the_camera_draft_names_and_measures_what_it_sees() {
    let (gpu, scene) = (gpu(), scene());
    let d = draft(gpu, &scene, &scene.at(0.0), View::Camera, [160, 90]);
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
    assert_eq!(d, draft(gpu, &scene, &scene.at(0.0), View::Camera, [160, 90]));
}

#[test]
fn the_side_views_frame_every_node_along_their_axis() {
    let (gpu, scene) = (gpu(), scene());
    let rows = |d: &aesthetic_plusplus_render::Draft, name: &str| -> Vec<u32> {
        let w = d.color.size[0];
        (0..d.ids.len() as u32).filter(|i| at(d, i % w, i / w) == Some(name)).map(|i| i / w).collect()
    };
    for view in [View::Front, View::Side] {
        let d = draft(gpu, &scene, &scene.at(0.0), view, [120, 120]);
        // The box sits on top, above every row of the pedestal.
        let (top, bottom) = (rows(&d, "box"), rows(&d, "ped"));
        assert!(top.iter().max() < bottom.iter().min(), "{view:?}");
    }
    let d = draft(gpu, &scene, &scene.rest_frame(), View::Top, [120, 120]);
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
fn exposure_is_a_gain_and_agx_puts_mid_gray_at_its_srgb_value() {
    let g = neutral();
    let mid = grade(&gray(0.18), &g, 0).pixels[0][1];
    assert!((mid - 0.4614).abs() < 1e-3, "{mid}");
    let pushed = grade(&gray(0.09), &Grade { exposure: 1.0, ..g.clone() }, 0).pixels[0][1];
    assert!((pushed - mid).abs() < 1e-4);
    let levels: Vec<f32> = [0.001, 0.01, 0.1, 1.0, 10.0, 100.0].map(|v| grade(&gray(v), &g, 0).pixels[0][1]).to_vec();
    assert!(levels.windows(2).all(|w| w[0] < w[1]) && levels[5] <= 1.0, "{levels:?}");
}

/// Linear Rec.709 colors as Blender 4.2's own configuration shows them, by OpenColorIO.
#[test]
fn agx_is_the_one_blender_shows() {
    let cases: [([f64; 3], [f64; 3], [f64; 3]); 9] = [
        ([0.05, 0.05, 0.06], [0.2267, 0.2299, 0.2527], [0.1353, 0.1383, 0.16]),
        ([0.3, 0.2, 0.1], [0.5727, 0.4745, 0.347], [0.4491, 0.3587, 0.2423]),
        ([0.8, 0.1, 0.05], [0.7952, 0.3823, 0.281], [0.6858, 0.2638, 0.1506]),
        ([0.05, 0.1, 0.8], [0.2719, 0.435, 0.7766], [0.1073, 0.3296, 0.6752]),
        ([1.0, 0.6, 0.1], [0.7906, 0.6739, 0.4628], [0.7097, 0.5761, 0.3124]),
        ([4.0, 3.0, 2.0], [0.9161, 0.887, 0.8566], [0.8741, 0.8385, 0.8006]),
        ([0.01, 0.02, 0.005], [0.077, 0.1171, 0.0322], [0.0092, 0.032, 0.0005]),
        ([12.0, 1.0, 0.2], [1.0, 0.8231, 0.7746], [1.0, 0.7569, 0.6953]),
        ([0.02, 0.4, 0.05], [0.2439, 0.6146, 0.2508], [0.11, 0.4941, 0.1374]),
    ];
    for (c, base, punchy) in cases {
        let [r, g, b] = aes_ir::Rgb::from_rec709(c).0.map(|v| v as f32);
        let image = Image { size: [1, 1], pixels: vec![[r, g, b, 1.0]] };
        // Blender's table interpolates where this computes; Punchy leaves deep blues redder.
        for (tonemap, want, off) in [(Tonemap::Agx, base, 0.012), (Tonemap::AgxPunchy, punchy, 0.045)] {
            let out = grade(&image, &Grade { tonemap, ..neutral() }, 0).pixels[0];
            assert!((0..3).all(|k| (f64::from(out[k]) - want[k]).abs() < off), "{c:?}: {out:?}, not {want:?}");
        }
    }
}

/// OpenColorIO's own output with Blender 3.6's configuration.
#[test]
fn filmic_is_the_one_blender_shows() {
    let cases: [([f64; 3], [f64; 3]); 8] = [
        ([0.18; 3], [0.5002; 3]),
        ([0.02; 3], [0.1592; 3]),
        ([0.8, 0.1, 0.05], [0.7738, 0.3883, 0.2731]),
        ([0.05, 0.1, 0.8], [0.2731, 0.3883, 0.7738]),
        ([4.0, 2.0, 0.5], [0.9494, 0.8923, 0.695]),
        ([20.0, 1.0, 0.1], [1.0, 0.8093, 0.4141]),
        ([40.0, 40.0, 2.0], [1.0, 1.0, 0.8976]),
        ([0.1, 0.6, 0.2], [0.3883, 0.7268, 0.5207]),
    ];
    for (c, want) in cases {
        let [r, g, b] = aes_ir::Rgb::from_rec709(c).0.map(|v| v as f32);
        let image = Image { size: [1, 1], pixels: vec![[r, g, b, 1.0]] };
        let out = grade(&image, &Grade { tonemap: Tonemap::Filmic, ..neutral() }, 0).pixels[0];
        assert!((0..3).all(|k| (f64::from(out[k]) - want[k]).abs() < 0.004), "{c:?}: {out:?}, not {want:?}");
    }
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

#[test]
fn a_half_covered_pixel_keeps_the_color_of_the_solid_beside_it() {
    // Premultiplied, as the tracer averages it: half the samples saw the surface.
    let [r, g, b] = [0.6f32, 0.2, 0.05];
    let edge = Image { size: [2, 1], pixels: vec![[r, g, b, 1.0], [r / 2.0, g / 2.0, b / 2.0, 0.5]] };
    let look = Grade { exposure: 0.7, contrast: 1.2, saturation: 1.1, ..neutral() };
    let out = grade(&edge, &look, 0).pixels;
    assert_eq!(out[1][3], 0.5);
    assert!((0..3).all(|k| (out[1][k] / 0.5 - out[0][k]).abs() < 1e-5), "{out:?}");
}

#[test]
fn a_png_holds_straight_alpha() {
    let bytes = png(&Image { size: [2, 1], pixels: vec![[0.25, 0.5, 0.0, 0.5], [0.0; 4]] });
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut px = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut px).unwrap();
    assert_eq!(px, [128, 255, 0, 128, 0, 0, 0, 0]);
}

#[test]
fn the_srgb_tonemap_returns_a_surface_color_as_it_was_written() {
    // White and #3366cc, decoded as `ae.color.linear` does, under a light at the white balance.
    let light = blackbody(aes_ir::NEUTRAL_KELVIN);
    for hex in [[1.0; 3], [0x33, 0x66, 0xcc].map(|v| f64::from(v) / 255.0)] {
        let c = aes_ir::Rgb::from_rec709(hex.map(|c| ((c + 0.055) / 1.055).powf(2.4))).0;
        let [r, g, b] = [0, 1, 2].map(|k| (c[k] * light[k]) as f32);
        let image = Image { size: [1, 1], pixels: vec![[r, g, b, 1.0]] };
        let out = grade(&image, &Grade { tonemap: Tonemap::Srgb, ..neutral() }, 0).pixels[0];
        assert!((0..3).all(|k| (f64::from(out[k]) - hex[k]).abs() < 0.01), "{out:?}, not {hex:?}");
    }
}
