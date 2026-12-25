use aes_assets::{Asset, Kind, License, Registry};
use aes_ir::{Channel, ImageKey, Mapping, Material, NodeId, Rgb, TexParam, Texture};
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
    Registry::open(&std::env::temp_dir().join(format!("aes-production-{}", std::process::id()))).unwrap()
}

fn production(gpu: &Gpu, scene: &Resolved, assets: &Registry, t: f64, spp: u32) -> Result<Image, String> {
    Tracer::new(gpu, scene, assets)?.frame(t, spp)
}

/// `nodes` and `extra` scene arguments, at 48 px square.
fn resolve(nodes: &str, extra: &str) -> Resolved {
    resolve_with(&registry(), nodes, extra)
}

fn resolve_with(assets: &Registry, nodes: &str, extra: &str) -> Resolved {
    let src = format!(
        r##"
import aesthetic as ae
from aesthetic.units import cm, deg, m, mm, s, ms

{nodes}
scene = ae.scene("main", nodes=[ball], resolution=({SIZE}, {SIZE}), {extra})
"##
    );
    let scene = aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let mut out = vec![];
    aes_scene::resolve(&scene, assets, &mut out).unwrap_or_else(|| panic!("{out:?}"))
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
    let gpu = gpu();
    let white = Rgb([1.0; 3]);
    let diffuse = Material { base_color: white, specular_weight: 0.0, ..Material::DEFAULT };
    let glass = Material { transmission_weight: 1.0, specular_roughness: 0.0, ..Material::DEFAULT };
    let metal = Material { base_color: white, base_metalness: 1.0, specular_roughness: 0.05, ..Material::DEFAULT };
    let rough = |m: &Material, r: f64| Material { specular_roughness: r, ..m.clone() };
    let plastic = Material { base_color: white, ..Material::DEFAULT };
    let coated = Material { coat_weight: 1.0, coat_roughness: 0.4, ..plastic.clone() };
    let lacquered = Material { coat_weight: 1.0, ..metal.clone() };
    let velvet = Material { fuzz_weight: 1.0, fuzz_color: white, fuzz_roughness: 0.5, ..plastic.clone() };
    let chalk = Material { base_diffuse_roughness: 1.0, ..diffuse.clone() };
    for (name, m) in [
        ("rough metal", rough(&metal, 0.5)),
        ("roughest metal", rough(&metal, 1.0)),
        ("rough glass", rough(&glass, 0.6)),
        ("plastic", rough(&plastic, 0.3)),
        ("rough plastic", rough(&plastic, 0.9)),
        ("diamond", Material { specular_ior: 2.4, ..rough(&plastic, 0.5) }),
        ("coated", coated),
        ("lacquered metal", lacquered),
        ("velvet", velvet),
        ("chalk", chalk),
        ("diffuse", diffuse),
        ("glass", glass),
        ("metal", metal),
    ] {
        let scene = with(resolve(BALL, &look(r##"ae.light.flat("#ffffff")"##)), m);
        let image = production(gpu, &scene, &registry(), 0.0, 32).unwrap();
        let rgb = mean(&image.pixels, 8.0, 1.0);
        assert!(rgb.iter().all(|c| (c - 1.0).abs() < 0.04), "{name}: {rgb:?}");
    }
}

#[test]
fn a_matte_sky_lights_what_is_matte_and_shows_in_nothing_that_shines() {
    let gpu = gpu();
    let white = Rgb([1.0; 3]);
    let matte = Material { base_color: white, specular_weight: 0.0, ..Material::DEFAULT };
    let metal = Material { base_color: white, base_metalness: 1.0, ..Material::DEFAULT };
    let glass = Material { transmission_weight: 1.0, ..Material::DEFAULT };
    for (name, m, want) in [("matte", matte, 1.0), ("metal", metal, 0.0), ("glass", glass, 0.0)] {
        let scene = with(resolve(BALL, &look(r##"ae.light.flat("#ffffff")"##)), m);
        let mut tracer = Tracer::new(gpu, &scene, &registry()).unwrap();
        tracer.matte_sky = true;
        let rgb = mean(&tracer.frame(0.0, 32).unwrap().pixels, 8.0, 1.0);
        assert!(rgb.iter().all(|c| (c - want).abs() < 0.04), "{name}: {rgb:?}");
    }
}

#[test]
fn a_softbox_lights_by_its_exposure_over_distance_squared() {
    // Straight above a white diffuse ball, a small softbox of exposure 1 at 1.2 m gives the
    // top 2 / 1.2² of irradiance, so radiance 2 / (1.44 π); the world is black.
    let gpu = gpu();
    let extra = r##"camera=ae.cam.shot("cam", target=ball, azimuth=deg(0), elevation=deg(89), distance=cm(60)),
           look=ae.presets.clean().replace(
               lights=(ae.light.softbox("key", azimuth=deg(0), elevation=deg(90), size=(cm(4), cm(4)), exposure=1.0),),
               environment=ae.light.flat("#000000"))"##;
    let white = Material { base_color: Rgb([1.0; 3]), specular_weight: 0.0, ..Material::DEFAULT };
    let scene = with(resolve(BALL, extra), white);
    let image = production(gpu, &scene, &registry(), 0.0, 64).unwrap();
    let rgb = mean(&image.pixels, 2.0, 1.0);
    // The top of the ball is 10 cm nearer the light than its center; the light is a
    // 6500 K blackbody of luminance 1.
    let gain = 2.0 / (1.1f64.powi(2) * std::f64::consts::PI);
    let expect = blackbody(aes_ir::NEUTRAL_KELVIN).map(|c| (c * gain) as f32);
    assert!((0..3).all(|k| (rgb[k] - expect[k]).abs() < 0.04 * expect[k]), "{rgb:?} vs {expect:?}");
}

#[test]
fn the_world_shows_only_when_visible_and_frames_repeat_exactly() {
    let gpu = gpu();
    let hidden = resolve(BALL, &look(r##"ae.light.flat("#808080")"##));
    let shown = resolve(BALL, &look(r##"ae.light.flat("#808080", visible=True)"##));
    let a = production(gpu, &hidden, &registry(), 0.0, 4).unwrap();
    assert_eq!(a.pixels[0][3], 0.0);
    assert!(a.pixels[SIZE * SIZE / 2 + SIZE / 2][3] == 1.0);
    let b = production(gpu, &shown, &registry(), 0.0, 4).unwrap();
    let aes_ir::Sky::Flat { color } = shown.scene.look.environment.sky else { unreachable!() };
    let corner = b.pixels[0];
    // OIDN's network moves even a flat color by a few percent.
    let tolerance = if cfg!(feature = "oidn") { 0.01 } else { 1e-3 };
    assert!(corner[3] == 1.0 && (corner[1] - color.0[1] as f32).abs() < tolerance, "{corner:?} vs {color:?}");
    assert_eq!(b, production(gpu, &shown, &registry(), 0.0, 4).unwrap());
}

#[test]
fn a_fast_move_smears_across_the_shutter() {
    let gpu = gpu();
    let nodes = format!(
        "{BALL}\nzip = ae.motion.keys(\"zip\", ball, position=[(s(0), (cm(-150), cm(0), cm(0))), (s(1), (cm(150), cm(0), cm(0)))], curve=\"linear\")"
    );
    let partial = |shutter: &str| {
        let extra = format!("{}, motion=zip, shutter={shutter}", look(r##"ae.light.flat("#ffffff")"##));
        let image = production(gpu, &resolve(&nodes, &extra), &registry(), 0.5, 16).unwrap();
        image.pixels.iter().filter(|p| p[3] > 0.1 && p[3] < 0.9).count()
    };
    let (still, blurred) = (partial("deg(1)"), partial("deg(180)"));
    assert!(blurred > 3 * still.max(1), "{still} → {blurred}");
}

/// A registry holding `rgba` as the `size[0]` pixels wide PNG image `map`.
fn with_image(name: &str, size: [u32; 2], rgba: &[u8]) -> Registry {
    let root = std::env::temp_dir().join(format!("aes-production-{name}-{}", std::process::id()));
    let mut reg = Registry::open(&root).unwrap();
    let mut bytes = vec![];
    let mut encoder = png::Encoder::new(&mut bytes, size[0], size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().unwrap().write_image_data(rgba).unwrap();
    let asset = Asset { kind: Kind::Image, license: License::Cc0, source: "test".into(), parts: vec![] };
    reg.ingest("map", &bytes, asset.clone()).unwrap();
    let quads = include_bytes!("../../../fixtures/meshes/quads.glb");
    reg.ingest("quads", quads, Asset { kind: Kind::Mesh, ..asset }).unwrap();
    reg
}

/// The fixture's two unit quads, side by side and facing the camera, 2.1 m across a 2.4 m frame.
const QUADS: &str = r#"ball = ae.geo.asset("ball", "quads", file_materials=True)"#;

fn quads(lights: &str, environment: &str) -> String {
    format!(
        r#"camera=ae.cam.shot("cam", target=ball, azimuth=deg(0), elevation=deg(0), distance=m(4)),
           look=ae.presets.clean().replace(lens=mm(60), lights=({lights}), environment={environment})"#
    )
}

/// The pixel at `x`, `y` meters from the middle of the quads.
fn at(px: &[[f32; 4]], x: f32, y: f32) -> [f32; 4] {
    let [col, row] = [x, -y].map(|m| ((m / 2.4 + 0.5) * SIZE as f32) as usize);
    px[row * SIZE + col]
}

/// The image `map` on the mesh's UVs.
fn on_uv(param: TexParam, channel: Channel) -> Texture {
    Texture { param, image: ImageKey("map".into()), mapping: Mapping::Uv, channel }
}

#[test]
fn a_flat_normal_map_changes_nothing() {
    let gpu = gpu();
    let extra = r##"camera=ae.cam.shot("cam", target=ball, azimuth=deg(0), elevation=deg(0), distance=cm(60)),
           look=ae.presets.clean().replace(
               lights=(ae.light.softbox("key", azimuth=deg(60), elevation=deg(30), size=(cm(40), cm(40)), exposure=2.0),),
               environment=ae.light.flat("#000000"))"##;
    let assets = with_image("flat", [1, 1], &[128, 128, 255, 255]);
    let plain = Material { base_color: Rgb([1.0; 3]), specular_weight: 0.0, ..Material::DEFAULT };
    let map = Texture { mapping: Mapping::Projected { scale: 1.0 }, ..on_uv(TexParam::Normal, Channel::R) };
    let mapped = Material { textures: vec![map], ..plain.clone() };
    let [a, b] = [plain, mapped].map(|m| production(gpu, &with(resolve(BALL, extra), m), &assets, 0.0, 32).unwrap());
    let error = a.pixels.iter().zip(&b.pixels).map(|(a, b)| (a[1] - b[1]).abs()).sum::<f32>();
    let light = a.pixels.iter().map(|p| p[1]).sum::<f32>();
    assert!(light > 1.0 && error < 0.03 * light, "off by {error} of {light}");
}

#[test]
fn a_glb_is_drawn_in_its_own_textures_the_right_way_up() {
    let gpu = gpu();
    let assets = with_image("own", [1, 1], &[255; 4]);
    let scene = resolve_with(&assets, QUADS, &quads("", r##"ae.light.flat("#ffffff")"##));
    let image = production(gpu, &scene, &assets, 0.0, 32).unwrap();
    let (red, green, blue, yellow) = ([1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0]);
    // The left quad's image is a PNG, the right one's a JPEG with the colors in reverse.
    let corners = [
        (-0.8, 0.25),
        (-0.3, 0.25),
        (-0.8, -0.25),
        (-0.3, -0.25),
        (0.3, 0.25),
        (0.8, 0.25),
        (0.3, -0.25),
        (0.8, -0.25),
    ];
    for ((x, y), want) in corners.into_iter().zip([red, green, blue, yellow, yellow, blue, green, red]) {
        let [r, g, b, _] = at(&image.pixels, x, y).map(f64::from);
        let got = Rgb([r, g, b]).to_rec709();
        let right = got.iter().zip(want).all(|(c, on)| if on == 1 { *c > 0.6 } else { *c < 0.3 });
        assert!(right, "({x}, {y}): {got:?}, not {want:?}");
    }
}

#[test]
fn a_back_is_seen_through_only_when_hidden_and_only_by_the_camera() {
    let gpu = gpu();
    let assets = with_image("backs", [1, 1], &[255; 4]);
    for (azimuth, hide, want) in [(0, true, 1.0), (180, true, 0.0), (180, false, 1.0)] {
        let look = quads("", r##"ae.light.flat("#ffffff")"##).replace("deg(0), elev", &format!("deg({azimuth}), elev"));
        let scene = resolve_with(&assets, QUADS, &look);
        let mut tracer = Tracer::new(gpu, &scene, &assets).unwrap();
        tracer.hide_backs = hide;
        let image = tracer.frame(0.0, 16).unwrap();
        let alpha = at(&image.pixels, -0.5, 0.25)[3].min(at(&image.pixels, 0.5, 0.25)[3]);
        assert!((alpha - want).abs() < 0.01, "from {azimuth} degrees, hidden {hide}: {alpha}");
    }
}

#[test]
fn a_texture_blends_between_texels_and_scales_the_constant() {
    let gpu = gpu();
    let assets = with_image("blend", [2, 1], &[255, 255, 255, 0, 255, 255, 255, 255]);
    let scene = resolve_with(&assets, QUADS, &quads("", r##"ae.light.flat("#ffffff")"##));
    let fade = Material {
        geometry_opacity: 0.5,
        textures: vec![on_uv(TexParam::GeometryOpacity, Channel::A)],
        ..Material::DEFAULT
    };
    let image = production(gpu, &with(scene, fade), &assets, 0.0, 256).unwrap();
    // Texel centers sit a quarter of the way in from each side; the left quad starts at -1.05 m.
    for (u, want) in [(0.25, 0.0), (0.5, 0.25), (0.75, 0.5)] {
        let got = (-8..8).map(|k| at(&image.pixels, -1.05 + u, k as f32 * 0.05)[3]).sum::<f32>() / 16.0;
        assert!((got - want).abs() < 0.04, "at u = {u}: {got}, not {want}");
    }
}

#[test]
fn a_normal_map_on_uvs_leans_right_with_red_and_up_with_green() {
    let gpu = gpu();
    let lit = |name: &str, rgba: [u8; 4], azimuth: i32, elevation: i32| {
        let assets = with_image(name, [1, 1], &rgba);
        let sun = format!(r#"ae.light.sun("sun", azimuth=deg({azimuth}), elevation=deg({elevation}), exposure=1.0),"#);
        let scene = resolve_with(&assets, QUADS, &quads(&sun, r##"ae.light.flat("#000000")"##));
        let map = vec![on_uv(TexParam::Normal, Channel::R)];
        let m = Material { base_color: Rgb([1.0; 3]), specular_weight: 0.0, textures: map, ..Material::DEFAULT };
        at(&production(gpu, &with(scene, m), &assets, 0.0, 64).unwrap().pixels, -0.5, 0.0)[1]
    };
    // Normals 45 degrees off the quad's, toward its right and its top; the sun is there too.
    let [flat, right, up] = [[128, 128, 255, 255], [218, 128, 218, 255], [128, 218, 218, 255]];
    let want = [(right, 45, 0, 2f32.sqrt()), (right, -45, 0, 0.0), (up, 0, 45, 2f32.sqrt()), (up, 0, -45, 0.0)];
    for (i, (map, azimuth, elevation, gain)) in want.into_iter().enumerate() {
        let plain = lit(&format!("flat{i}"), flat, azimuth, elevation);
        let got = lit(&format!("lean{i}"), map, azimuth, elevation) / plain;
        assert!(
            (got - gain).abs() < 0.08,
            "{map:?} lit from {azimuth}, {elevation}: {got} of the flat map, not {gain}"
        );
    }
}

#[test]
fn an_orthographic_box_is_half_its_frame_from_any_distance_in_both_renderers() {
    let gpu = gpu();
    let node = r#"ball = ae.geo.round_box("ball", (cm(20), cm(20), cm(20)), fillet=cm(0))"#;
    for distance in [60, 300] {
        let extra = look(r##"ae.light.flat("#ffffff")"##);
        let mut scene = resolve(node, &extra).scene;
        scene.camera.azimuth = Some(aes_ir::Angle(0.0));
        scene.camera.elevation = Some(aes_ir::Angle(0.0));
        scene.camera.distance = Some(aes_ir::Length(f64::from(distance) / 100.0));
        scene.camera.projection = aes_ir::Projection::Orthographic { height: aes_ir::Length(0.4) };
        let scene = aes_scene::resolve(&scene, &registry(), &mut vec![]).unwrap();
        let traced = production(gpu, &scene, &registry(), 0.0, 16).unwrap();
        let size = [SIZE as u32; 2];
        let drawn = aesthetic_plusplus_render::draft(
            gpu,
            &scene,
            &scene.at(0.0),
            aesthetic_plusplus_render::View::Camera,
            size,
        );
        for (name, image) in [("traced", &traced), ("drafted", &drawn.color)] {
            let on: Vec<usize> = (0..SIZE * SIZE).filter(|i| image.pixels[*i][3] > 0.5).collect();
            let (x, y) = (on.iter().map(|i| i % SIZE), on.iter().map(|i| i / SIZE));
            let bounds = [x.clone().min(), x.max(), y.clone().min(), y.max()].map(Option::unwrap);
            let (lo, hi) = (SIZE / 4, SIZE * 3 / 4 - 1);
            assert_eq!(bounds, [lo, hi, lo, hi], "{name} from {distance} cm");
        }
    }
}

#[test]
fn keyed_materials_and_sky_show_in_both_renderers() {
    let gpu = gpu();
    let motion = r##"ae.par(
        ae.motion.material_keys("tint", ball, color=[(s(0), ae.color.linear("#ff0000")), (s(1), ae.color.linear("#00ff00"))]),
        ae.motion.sky_keys("dawn", exposure=[(s(0), 0.0), (s(1), 1.0)]))"##;
    let scene = resolve(BALL, &format!("{}, motion={motion}", look(r##"ae.light.flat("#ffffff")"##)));
    let middle = SIZE * SIZE / 2 + SIZE / 2;
    let rec709 = |p: [f32; 4]| Rgb([p[0], p[1], p[2]].map(f64::from)).to_rec709();
    // The last frame's shutter opens before the last key, so look a little past it.
    let [red, green] = [0.0, 1.1].map(|t| rec709(production(gpu, &scene, &registry(), t, 32).unwrap().pixels[middle]));
    assert!(red[0] > 5.0 * red[1] && green[1] > 5.0 * green[0], "{red:?} then {green:?}");
    assert!((green[1] / red[0] - 2.0).abs() < 0.3, "one stop: {red:?} then {green:?}");
    let size = [SIZE as u32; 2];
    let drawn =
        aesthetic_plusplus_render::draft(gpu, &scene, &scene.at(1.1), aesthetic_plusplus_render::View::Camera, size)
            .color;
    let drawn = rec709(drawn.pixels[middle]);
    assert!(drawn[1] > 5.0 * drawn[0], "{drawn:?}");
}

#[test]
fn a_tracer_repeats_a_frame_whatever_it_traced_before() {
    let gpu = gpu();
    let nodes = r##"box = ae.at(ae.geo.round_box("box", (cm(6), cm(6), cm(6))), (cm(8), cm(0), cm(0)))
ball = ae.geo.group("ball", ae.geo.sphere("orb", cm(5)), box)"##;
    let motion = r##"ae.par(
        ae.motion.spin("spin", box, by=deg(180), driver=ae.motion.ease(s(1))),
        ae.motion.material_keys("tint", ball, color=[(s(0), ae.color.linear("#ff0000")), (s(1), ae.color.linear("#00ff00"))]),
        ae.motion.sky_keys("dawn", exposure=[(s(0), 0.0), (s(1), 1.0)]))"##;
    let scene = resolve(nodes, &format!("{}, motion={motion}", look(r##"ae.light.flat("#ffffff")"##)));
    let tracer = Tracer::new(gpu, &scene, &registry()).unwrap();
    for t in [0.0, 0.9, 0.4] {
        assert_eq!(tracer.frame(t, 2), production(gpu, &scene, &registry(), t, 2), "at {t} s");
    }
}

#[test]
fn every_instance_of_many_is_hit() {
    let gpu = gpu();
    // A wall of 25 balls, each with a smaller one inside it: their boxes share a center, so no
    // plane parts them.
    let balls: Vec<String> = (0..50)
        .map(|i| {
            let (x, y, r) = (i / 2 % 5 * 5 - 10, i / 10 * 5 - 10, 2 - i % 2);
            format!("ae.at(ae.geo.sphere(\"b{i}\", cm({r})), (cm({x}), cm({y}), cm(0)))")
        })
        .collect();
    let nodes = format!("ball = ae.geo.group(\"ball\", {})", balls.join(", "));
    let scene = resolve(&nodes, &look(r##"ae.light.flat("#ffffff")"##));
    let traced = production(gpu, &scene, &registry(), 0.0, 8).unwrap();
    let drawn = aesthetic_plusplus_render::draft(
        gpu,
        &scene,
        &scene.at(0.0),
        aesthetic_plusplus_render::View::Camera,
        [SIZE as u32; 2],
    )
    .color;
    let on = |image: &Image, i: usize| image.pixels[i][3] > 0.5;
    let covered = (0..SIZE * SIZE).filter(|i| on(&drawn, *i)).count();
    let differ = (0..SIZE * SIZE).filter(|i| on(&traced, *i) != on(&drawn, *i)).count();
    assert!(covered > 200 && differ * 10 < covered, "{differ} of {covered} pixels differ");
}

#[test]
fn a_glowing_ball_shows_where_nothing_else_gives_light() {
    let gpu = gpu();
    let glow = Material { emission_luminance: 1.0, emission_color: Rgb([1.0; 3]), ..Material::DEFAULT };
    let scene = with(resolve(BALL, &look(r##"ae.light.flat("#000000")"##)), glow);
    let image = production(gpu, &scene, &registry(), 0.0, 4).unwrap();
    let [r, _, _, a] = image.pixels[SIZE * SIZE / 2 + SIZE / 2];
    assert!(a == 1.0 && (r - 1.0).abs() < 0.05, "{r} at alpha {a}");
}
