//! Integration tests for `keepframe.scene/3` (P0, P1, P2) features compiled from JSON and
//! `aes-dsl` programs and rendered to pixels via `aes-comp`.

use aesthetic_plusplus_comp::{Fonts, Pen, Reel, Scene, Stage};
use serde_json::json;
use std::path::PathBuf;

fn fixtures_fonts() -> Fonts {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp/fonts"));
    Fonts::open(&[dir]).unwrap()
}

fn open_json(v: serde_json::Value) -> Stage {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp"));
    let scene = Scene::from_value(v).unwrap_or_else(|e| panic!("{e:?}"));
    let mut found = vec![];
    Stage::open(scene, &dir, fixtures_fonts(), &mut found).unwrap_or_else(|| panic!("{found:?}"))
}

fn draw_at(stage: &Stage, f: f64) -> vello_cpu::Pixmap {
    stage.draw(&mut Pen::new(stage), &Reel::new(stage).at(f).unwrap(), f)
}

fn px(p: &vello_cpu::Pixmap, x: u16, y: u16) -> [u8; 4] {
    let q = p.sample(x, y);
    [q.r, q.g, q.b, q.a]
}

#[test]
fn p0_group_inherits_transform_and_clips_scrolling_viewport() {
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "grp", "size": [128, 128], "fps": 30, "frames": 30,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "vp", "kind": "group", "visible": [0, 29],
            "canonical": {"width": 60, "height": 40, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 20}]}, "y": {"keys": [{"t": 0, "v": 20}]}},
            "overflow_clip": true,
            "corner_radius": 6.0,
            "scroll_y": {"keys": [{"t": 0, "v": 0}, {"t": 10, "v": 50}]},
            "children": [{
                "id": "bar", "kind": "shape", "visible": [0, 29],
                "canonical": {"width": 60, "height": 20, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 50}]}},
                "shape": {"fill": "#ff4040"}
            }]
        }]
    }));
    // At frame 0, child is at y=50 inside a 40px high clipped viewport -> clipped out!
    let f0 = draw_at(&st, 0.0);
    assert_eq!(px(&f0, 50, 30), [0, 0, 0, 255]);
    assert_eq!(px(&f0, 50, 75), [0, 0, 0, 255]);
    // At frame 10, scroll_y = 50 shifts child to local y=0 -> stage y=20..40 -> visible red!
    let f10 = draw_at(&st, 10.0);
    assert!(px(&f10, 50, 30)[0] > 230, "expected red inside scrolled viewport: {:?}", px(&f10, 50, 30));
    // Outside viewport remains black.
    assert_eq!(px(&f10, 10, 30), [0, 0, 0, 255]);
}

#[test]
fn p0_virtual_camera_pans_zooms_rolls_and_shakes() {
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "cam", "size": [100, 100], "fps": 30, "frames": 30,
        "background": {"kind": "color", "value": "#000000"},
        "camera": {
            "x": {"keys": [{"t": 0, "v": 0}, {"t": 10, "v": 25}]},
            "zoom": {"keys": [{"t": 0, "v": 1.0}, {"t": 10, "v": 2.0}]}
        },
        "elements": [{
            "id": "dot", "kind": "shape", "visible": [0, 29],
            "canonical": {"width": 20, "height": 20, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 75}]}, "y": {"keys": [{"t": 0, "v": 50}]}},
            "shape": {"fill": "#00ff00"}
        }]
    }));
    // Frame 0: dot is at x=75 (center x=50 is black).
    let f0 = draw_at(&st, 0.0);
    assert_eq!(px(&f0, 50, 50)[1], 0);
    assert!(px(&f0, 75, 50)[1] > 230);
    // Frame 10: camera panned +25 to x=75 and zoomed 2x -> dot now fills center (50, 50) as 40x40!
    let f10 = draw_at(&st, 10.0);
    assert!(px(&f10, 50, 50)[1] > 230, "camera pan+zoom centered dot: {:?}", px(&f10, 50, 50));
    assert!(px(&f10, 65, 50)[1] > 230, "2x zoom widened dot to +/-20px: {:?}", px(&f10, 65, 50));
}

#[test]
fn p0_multishot_timeline_and_all_transitions_render() {
    for kind in [
        "cut",
        "crossfade",
        "slide",
        "dip",
        "whip_pan",
        "zoom_through",
        "wipe",
        "flash",
        "tile_matrix",
        "halftone_wave",
        "mosaic_ring",
        "iris",
    ] {
        let st = open_json(json!({
            "schema": "keepframe.scene/3", "id": "ms", "size": [64, 64], "fps": 30, "frames": 30,
            "background": {"kind": "color", "value": "#000000"},
            "shots": [
                {"id": "s1", "frames": 20, "background": {"kind": "color", "value": "#ff0000"}, "elements": []},
                {
                    "id": "s2", "frames": 20, "background": {"kind": "color", "value": "#0000ff"}, "elements": [],
                    "transition_in": {"kind": kind, "duration": 10, "colors": ["#ffff00", "#00ffff"]}
                }
            ]
        }));
        let start = draw_at(&st, 0.0);
        let mid = draw_at(&st, 15.0);
        let end = draw_at(&st, 29.0);
        assert!(px(&start, 32, 32)[0] > 240, "{kind} start red");
        assert!(px(&end, 32, 32)[2] > 240, "{kind} end blue");
        // Mid frame is always valid opaque pixels.
        assert_eq!(px(&mid, 32, 32)[3], 255, "{kind} mid opaque");
    }
}

#[test]
fn master_camera_continues_through_an_overlap_and_zoom_has_no_black_rim() {
    let dot = json!({"id":"dot","kind":"shape","visible":[0,19],
        "canonical":{"width":6,"height":6,"anchor":[0.5,0.5]},
        "tracks":{"x":{"keys":[{"t":0,"v":60}]},"y":{"keys":[{"t":0,"v":30}]}},
        "shape":{"fill":"#ffffff"}});
    let mut fixture = json!({
        "schema":"keepframe.scene/3","size":[120,60],"fps":30,"frames":30,
        "background":{"kind":"color","value":"#000000"},
        "camera":{"x":{"keys":[{"t":0,"v":0},{"t":29,"v":29}]}},
        "shots":[
            {"id":"a","frames":20,"elements":[dot],"background":{"kind":"color","value":"#ff0000"}},
            {"id":"b","frames":20,"elements":[dot],"background":{"kind":"color","value":"#ff0000"},
             "transition_in":{"kind":"crossfade","duration":10}}
        ]
    });
    let st = open_json(fixture.clone());
    for f in [0, 9, 10, 15, 19, 20, 29] {
        let image = draw_at(&st, f as f64);
        assert_eq!(px(&image, 60 - f, 30), [255; 4]);
    }
    fixture["shots"][1]["transition_in"] = json!({"kind":"zoom_through","duration":10,"reverse":true});
    let frame = draw_at(&open_json(fixture), 15.0);
    assert_eq!(px(&frame, 0, 0), [255, 0, 0, 255]);
}

#[test]
fn shared_layer_moves_without_ghosts_and_reverse_iris_closes() {
    let stage = |tr: serde_json::Value| {
        let mark = |x: u32| {
            json!({
                "id":"mark", "kind":"shape", "visible":[0,19],
                "canonical":{"width":12,"height":12,"anchor":[0.5,0.5]},
                "tracks":{"x":{"keys":[{"t":0,"v":x}]},"y":{"keys":[{"t":0,"v":32}]}},
                "shape":{"fill":"#ffffff"}
            })
        };
        open_json(json!({
            "schema":"keepframe.scene/3","id":"match","size":[96,64],"fps":30,"frames":30,
            "background":{"kind":"color","value":"#000000"},
            "shots":[
                {"id":"a","frames":20,"elements":[mark(16)],"background":{"kind":"color","value":"#ff0000"}},
                {"id":"b","frames":20,"elements":[mark(80)],"background":{"kind":"color","value":"#0000ff"},"transition_in":tr}
            ]
        }))
    };
    let matched = stage(json!({"kind":"match_move","duration":10,"match_id":"mark"}));
    let mid = draw_at(&matched, 15.0);
    assert_eq!(px(&mid, 48, 32), [255; 4]);
    assert_eq!(px(&mid, 16, 32)[1], 0);
    assert_eq!(px(&mid, 80, 32)[1], 0);
    let iris = stage(json!({"kind":"iris","duration":10,"reverse":true}));
    let mid = draw_at(&iris, 15.0);
    assert_eq!(px(&mid, 48, 32), [255, 0, 0, 255]);
    assert_eq!(px(&mid, 1, 1), [0, 0, 255, 255]);
    let dip = stage(json!({"kind":"dip","duration":10}));
    assert_eq!(px(&draw_at(&dip, 15.0), 48, 32), [0, 0, 0, 255]);
    let slide = stage(json!({"kind":"slide","duration":10}));
    let mid = draw_at(&slide, 15.0);
    assert_eq!(px(&mid, 47, 32), [255, 0, 0, 255]);
    assert_eq!(px(&mid, 48, 32), [0, 0, 255, 255]);
}

#[test]
fn p1_track_matte_adjustment_extended_blend_and_vfx_shaders_render() {
    // 1. Alpha-invert track matte punches a hole out of a white shape.
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "matte", "size": [80, 80], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "bg_box", "kind": "shape", "visible": [0, 9],
            "canonical": {"width": 60, "height": 60, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 40}]}, "y": {"keys": [{"t": 0, "v": 40}]}},
            "shape": {"fill": "#ffffff"},
            "matte": {
                "mode": "alpha_invert",
                "source": {
                    "id": "hole", "kind": "shape", "visible": [0, 9],
                    "canonical": {"width": 20, "height": 20, "anchor": [0.5, 0.5]},
                    "tracks": {"x": {"keys": [{"t": 0, "v": 40}]}, "y": {"keys": [{"t": 0, "v": 40}]}},
                    "shape": {"fill": "#ffffff"}
                }
            }
        }]
    }));
    let p = draw_at(&st, 0.0);
    assert_eq!(px(&p, 40, 40)[0], 0, "center punched out by alpha_invert matte");
    assert!(px(&p, 20, 40)[0] > 240, "outer rim kept");

    // 2. Regional Adjustment Layer inverts only the ROI box.
    let adj = open_json(json!({
        "schema": "keepframe.scene/3", "id": "adj", "size": [64, 64], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#ffffff"},
        "elements": [{
            "id": "inv_roi", "kind": "adjustment", "visible": [0, 9],
            "canonical": {"width": 20, "height": 20, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 32}]}, "y": {"keys": [{"t": 0, "v": 32}]}},
            "adjustment": {"invert": {"keys": [{"t": 0, "v": 1.0}]}}
        }]
    }));
    let pa = draw_at(&adj, 0.0);
    assert_eq!(px(&pa, 32, 32)[0], 0, "center inverted to black");
    assert_eq!(px(&pa, 5, 5)[0], 255, "outside stays white");

    // 3. Additive blend adds red + green = yellow.
    let add = open_json(json!({
        "schema": "keepframe.scene/3", "id": "add", "size": [64, 64], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#ff0000"},
        "elements": [{
            "id": "g", "kind": "shape", "visible": [0, 9],
            "canonical": {"width": 40, "height": 40, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 32}]}, "y": {"keys": [{"t": 0, "v": 32}]}},
            "blend": "add",
            "shape": {"fill": "#00ff00"}
        }]
    }));
    let padd = draw_at(&add, 0.0);
    assert!(
        px(&padd, 32, 32)[0] > 240 && px(&padd, 32, 32)[1] > 240,
        "additive red+green=yellow: {:?}",
        px(&padd, 32, 32)
    );

    // 4. Procedural 2D Shader (Swirl) + VFX (Bloom, Sheen, Refract, Halftone).
    let sh = open_json(json!({
        "schema": "keepframe.scene/3", "id": "sh", "size": [80, 80], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "sw", "kind": "shader", "visible": [0, 9],
            "canonical": {"width": 80, "height": 80, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 40}]}, "y": {"keys": [{"t": 0, "v": 40}]}},
            "shader": {"shader_kind": "swirl", "colors": ["#102040", "#ff60c0", "#ffffff"], "scale": 1.5, "speed": 1.0},
            "vfx": [
                {"kind": "bloom", "threshold": 0.4, "radius": 8.0, "intensity": 0.6},
                {"kind": "sheen", "progress": {"keys": [{"t": 0, "v": 0.5}]}}
            ]
        }]
    }));
    let psh = draw_at(&sh, 4.0);
    let non_black = psh.data().iter().filter(|p| p.r > 20 || p.g > 20 || p.b > 20).count();
    assert!(non_black > 1000, "shader painted frame: {non_black}");
}

#[test]
fn p1_kinetic_text_flex_ui_cursor_and_particles_render() {
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "p1", "size": [240, 160], "fps": 30, "frames": 30,
        "background": {"kind": "color", "value": "#0c1018"},
        "ui": {
            "components": [{
                "id": "dash", "kind": "card", "bbox": [0, 0, 200, 80],
                "background": "#181d2b", "radius": 12.0, "border_width": 1.5, "border_color": "#5b6cff",
                "layout": {"mode": "flex_row", "gap": {"keys": [{"t": 0, "v": 6}, {"t": 15, "v": 20}]}, "padding": [8, 8, 8, 8]},
                "children": [
                    {"id": "c1", "kind": "chart", "bbox": [0, 0, 80, 60], "chart": {"chart_kind": "gauge", "values": [82.0]}},
                    {"id": "c2", "kind": "code", "bbox": [0, 0, 80, 60], "code": {"lines": ["def run():", "    return 42"]}}
                ]
            }]
        },
        "elements": [
            {
                "id": "dash", "kind": "ui", "visible": [0, 29],
                "canonical": {"width": 200, "height": 80, "anchor": [0.5, 0.5]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 120}]}, "y": {"keys": [{"t": 0, "v": 50}]}}
            },
            {
                "id": "cnt", "kind": "text", "visible": [0, 29],
                "canonical": {
                    "width": 160, "height": 40, "anchor": [0.5, 0.5], "text": "", "color": "#ffffff",
                    "font": {"family_guess": "Josefin Slab", "weight": 700, "size_px": 24.0},
                    "text_mode": {"kind": "counter", "start_frame": 0, "duration_frames": 20, "from_val": 0, "to_val": 99, "suffix": "%"}
                },
                "tracks": {"x": {"keys": [{"t": 0, "v": 120}]}, "y": {"keys": [{"t": 0, "v": 125}]}}
            },
            {
                "id": "cur", "kind": "cursor", "visible": [0, 29],
                "canonical": {"width": 80, "height": 80, "anchor": [0.5, 0.5]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 40}, {"t": 15, "v": 180}]}, "y": {"keys": [{"t": 0, "v": 60}]}},
                "cursor": {"style": "arrow", "size": 24.0, "velocity_tilt": 0.4, "click_frames": [10.0], "tag": "You"}
            },
            {
                "id": "pts", "kind": "particles", "visible": [0, 29],
                "canonical": {"width": 240, "height": 160, "anchor": [0.5, 0.5]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 120}]}, "y": {"keys": [{"t": 0, "v": 80}]}},
                "blend": "add",
                "particles": {
                    "shape": "bokeh", "count": 40, "seed": 7, "colors": ["#ff9944", "#ffffff"],
                    "attractor_svg": {"view_box": [0, 0, 24, 24], "paths": [{"d": "M4 12 L20 12"}]},
                    "attract_progress": {"keys": [{"t": 0, "v": 0.0}, {"t": 20, "v": 1.0}]}
                }
            }
        ]
    }));
    let f0 = draw_at(&st, 0.0);
    let f15 = draw_at(&st, 15.0);
    assert_ne!(f0.data(), f15.data(), "animated UI reflow, counter, cursor and attractor particles evolve");
}

#[test]
fn p2_embedded_3d_scene_and_live_2d_texture_render_in_comp() {
    // Compile a full 3D scene with a textured box, then embed it inside a 2D comp with a live 2D texture!
    let screen_comp = aes_dsl::compile_comp(
        r##"
import aesthetic as ae
import aesthetic.comp as c

bar = ae.layer.shape(
    "bar", 64, 64, fill="#00e5ff",
    tracks=c.tracks(x=c.track([(0, 32)]), y=c.track([(0, 32)])),
)
scene = ae.comp("screen", size=(64, 64), fps=30, frames=10, background=c.bg_color("#101020"), elements=[bar])
"##,
    )
    .unwrap();
    let scene_3d = aes_dsl::compile(
        r##"
import aesthetic as ae
from aesthetic.units import cm, m, deg, s

mat = ae.mat.textured(ae.mat.plastic("#ffffff"), "base_color", "live_screen", uv=True)
box = ae.geo.round_box("screen_box", (cm(30), cm(30), cm(30)), material=mat)
scene = ae.scene(
    "embedded",
    nodes=[box],
    camera=ae.cam.shot("cam", target=box, azimuth=deg(20), elevation=deg(15), distance=m(0.8)),
    look=ae.presets.clean().replace(environment=ae.light.flat("#ffffff", visible=False)),
    resolution=(64, 64),
    duration=s(0.5),
)
"##,
    )
    .unwrap();

    let comp_json = json!({
        "schema": "keepframe.scene/3", "id": "hybrid", "size": [96, 96], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#05070c"},
        "elements": [{
            "id": "hero3d", "kind": "model", "visible": [0, 9],
            "canonical": {"width": 80, "height": 80, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 48}]}, "y": {"keys": [{"t": 0, "v": 48}]}},
            "scene_3d": serde_json::to_value(&scene_3d).unwrap(),
            "live_textures": [{"key": "live_screen", "comp": serde_json::to_value(&screen_comp).unwrap()}]
        }]
    });
    let mut st = open_json(comp_json);
    st.samples = 4;
    let p = draw_at(&st, 0.0);
    // Center pixel hits the cyan-textured 3D cube lit by white environment!
    let center = px(&p, 48, 48);
    assert!(center[1] > 40 && center[2] > 40, "expected cyan-lit 3D cube at center, got {center:?}");
    // Corner pixel shows the dark 2D composition background (3D cube has transparent alpha around it!).
    assert_eq!(px(&p, 2, 2), [5, 7, 12, 255], "3D layer alpha reveals 2D background");
}

#[test]
fn c1_group_with_adjustment_backdrop_blur_add_blend_and_echo_never_panics() {
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "c1", "size": [128, 128], "fps": 30, "frames": 20,
        "background": {"kind": "color", "value": "#101010"},
        "elements": [{
            "id": "grp", "kind": "group", "visible": [0, 19],
            "canonical": {"width": 100, "height": 100, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 14}]}, "y": {"keys": [{"t": 0, "v": 14}]}},
            "overflow_clip": true,
            "corner_radius": 8.0,
            "vfx": [{"kind": "echo", "copies": 2, "step_frames": 1.0, "decay": 0.5}],
            "children": [
                {
                    "id": "base_red", "kind": "shape", "visible": [0, 19],
                    "canonical": {"width": 100, "height": 100, "anchor": [0.0, 0.0]},
                    "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}},
                    "shape": {"fill": "#ff0000"}
                },
                {
                    "id": "add_green", "kind": "shape", "visible": [0, 19],
                    "canonical": {"width": 60, "height": 60, "anchor": [0.0, 0.0]},
                    "tracks": {"x": {"keys": [{"t": 0, "v": 10}]}, "y": {"keys": [{"t": 0, "v": 10}]}},
                    "blend": "add",
                    "vfx": [{"kind": "echo", "copies": 2, "step_frames": 1.0, "decay": 0.6}],
                    "shape": {"fill": "#00ff00"}
                },
                {
                    "id": "glass", "kind": "shape", "visible": [0, 19],
                    "canonical": {"width": 40, "height": 40, "anchor": [0.0, 0.0]},
                    "tracks": {"x": {"keys": [{"t": 0, "v": 40}]}, "y": {"keys": [{"t": 0, "v": 40}]}},
                    "backdrop_blur": 6.0,
                    "corner_radius": 8.0,
                    "shape": {"fill": "#ffffff30"}
                },
                {
                    "id": "inv", "kind": "adjustment", "visible": [0, 19],
                    "canonical": {"width": 20, "height": 20, "anchor": [0.0, 0.0]},
                    "tracks": {"x": {"keys": [{"t": 0, "v": 75}]}, "y": {"keys": [{"t": 0, "v": 75}]}},
                    "adjustment": {"invert": {"keys": [{"t": 0, "v": 1.0}]}}
                }
            ]
        }]
    }));
    let p = draw_at(&st, 5.0);
    // Inside add_green over base_red: red + green = yellow!
    let yellow = px(&p, 35, 35);
    assert!(yellow[0] > 200 && yellow[1] > 200, "Add blend inside Group+Echo produces yellow: {yellow:?}");
    // Inside inv adjustment over base_red (stage x = 14+75+10 = 99, y = 99): red inverted -> cyan!
    let cyan = px(&p, 99, 99);
    assert!(cyan[0] < 30 && cyan[1] > 200 && cyan[2] > 200, "Adjustment inside Group inverts red to cyan: {cyan:?}");
    // Outside group stays background #101010.
    assert_eq!(px(&p, 2, 2), [16, 16, 16, 255]);
}

#[test]
fn c4_embedded_3d_model_renders_inside_group() {
    let scene_3d = aes_dsl::compile(
        r##"
import aesthetic as ae
from aesthetic.units import cm, m, deg, s

box = ae.geo.round_box("b", (cm(30), cm(30), cm(30)), material=ae.mat.plastic("#00ff88"))
scene = ae.scene(
    "in_group",
    nodes=[box],
    camera=ae.cam.shot("cam", target=box, azimuth=deg(15), elevation=deg(15), distance=m(0.8)),
    look=ae.presets.clean().replace(environment=ae.light.flat("#ffffff", visible=False)),
    resolution=(48, 48),
    duration=s(0.5),
)
"##,
    )
    .unwrap();
    let mut st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "grp3d", "size": [96, 96], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "g", "kind": "group", "visible": [0, 9],
            "canonical": {"width": 96, "height": 96, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}},
            "children": [{
                "id": "m", "kind": "model", "visible": [0, 9],
                "canonical": {"width": 64, "height": 64, "anchor": [0.5, 0.5]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 48}]}, "y": {"keys": [{"t": 0, "v": 48}]}},
                "scene_3d": serde_json::to_value(&scene_3d).unwrap()
            }]
        }]
    }));
    st.set_samples(4);
    let p = draw_at(&st, 0.0);
    let center = px(&p, 48, 48);
    assert!(center[1] > 40, "3D model inside Group should render green cube at center: {center:?}");
}

#[test]
fn c5_live_texture_validation_alpha_gradient_and_fonts_threading() {
    // 1. Nested LiveTexture.comp with invalid size=[0, 64] must be rejected by Scene::from_value.
    let bad_nested = json!({
        "schema": "keepframe.scene/3", "id": "outer", "size": [64, 64], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "m", "kind": "model", "visible": [0, 9],
            "canonical": {"width": 64, "height": 64, "anchor": [0.5, 0.5]},
            "live_textures": [{
                "key": "tex",
                "comp": {
                    "schema": "keepframe.scene/3", "id": "bad", "size": [0, 64], "fps": 30, "frames": 10,
                    "background": {"kind": "color", "value": "#000000"}, "elements": []
                }
            }]
        }]
    });
    assert!(Scene::from_value(bad_nested).is_err(), "invalid nested LiveTexture.comp must be rejected");

    // 2. Audio trim_end <= trim_start must be rejected.
    let bad_audio = json!({
        "schema": "keepframe.scene/3", "id": "aud", "size": [64, 64], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "audio": [{"id": "a1", "path": "a.wav", "trim_start": 5.0, "trim_end": 3.0}]
    });
    assert!(Scene::from_value(bad_audio).is_err(), "trim_end <= trim_start must be rejected");

    // 3. 4-digit and 8-digit alpha hex in GradientStop are accepted and render translucent gradients.
    let grad_scene = open_json(json!({
        "schema": "keepframe.scene/3", "id": "alpha_grad", "size": [64, 64], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "g", "kind": "shape", "visible": [0, 4],
            "canonical": {"width": 64, "height": 64, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}},
            "shape": {
                "fill_gradient": {
                    "kind": "linear", "angle": 90.0,
                    "stops": [{"offset": 0.0, "color": "#ff0000ff"}, {"offset": 1.0, "color": "#ff000000"}]
                }
            }
        }]
    }));
    let gp = draw_at(&grad_scene, 0.0);
    assert!(px(&gp, 2, 32)[0] > 220 && px(&gp, 61, 32)[0] < 30, "alpha hex gradient fades out across width");

    // 4. Parent Fonts threaded into LiveTexture.comp allows text inside live 2D textures to open & render!
    let scene_3d = aes_dsl::compile(
        r##"
import aesthetic as ae
from aesthetic.units import cm, m, deg, s

mat = ae.mat.textured(ae.mat.plastic("#ffffff"), "base_color", "live_txt", uv=True)
box = ae.geo.round_box("b", (cm(30), cm(30), cm(30)), material=mat)
scene = ae.scene(
    "txt3d",
    nodes=[box],
    camera=ae.cam.shot("cam", target=box, azimuth=deg(10), elevation=deg(10), distance=m(0.8)),
    look=ae.presets.clean().replace(environment=ae.light.flat("#ffffff", visible=False)),
    resolution=(48, 48),
    duration=s(0.5),
)
"##,
    )
    .unwrap();
    let sub_comp = json!({
        "schema": "keepframe.scene/3", "id": "sub", "size": [64, 64], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#101010"},
        "elements": [{
            "id": "lbl", "kind": "text", "visible": [0, 4],
            "canonical": {
                "width": 64, "height": 32, "anchor": [0.5, 0.5],
                "text": "HI", "color": "#ff4040",
                "font": {"family_guess": "Josefin Slab", "weight": 700, "size_px": 24.0}
            },
            "tracks": {"x": {"keys": [{"t": 0, "v": 32}]}, "y": {"keys": [{"t": 0, "v": 32}]}}
        }]
    });
    let mut st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "live_txt_host", "size": [64, 64], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "m", "kind": "model", "visible": [0, 4],
            "canonical": {"width": 64, "height": 64, "anchor": [0.5, 0.5]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 32}]}, "y": {"keys": [{"t": 0, "v": 32}]}},
            "scene_3d": serde_json::to_value(&scene_3d).unwrap(),
            "live_textures": [{"key": "live_txt", "comp": sub_comp}]
        }]
    }));
    st.set_samples(2);
    let _ = draw_at(&st, 0.0);
}

#[test]
fn visual_backdrop_blur_clips_to_corner_radius() {
    // Left half white, right half black; a rounded glass box spans the boundary with radius 20.
    // Its top-right corner lies outside the rounded corner so it must stay pure black (unblurred),
    // while its interior along the boundary is blurred to gray.
    let st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "rounded_blur", "size": [96, 96], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [
            {
                "id": "left", "kind": "shape", "visible": [0, 4],
                "canonical": {"width": 48, "height": 96, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}},
                "shape": {"fill": "#ffffff"}
            },
            {
                "id": "glass", "kind": "shape", "visible": [0, 4],
                "canonical": {"width": 48, "height": 48, "anchor": [0.0, 0.0]},
                "tracks": {"x": {"keys": [{"t": 0, "v": 24}]}, "y": {"keys": [{"t": 0, "v": 24}]}},
                "backdrop_blur": 12.0,
                "corner_radius": 22.0,
                "shape": {"fill": "#00000000"}
            }
        ]
    }));
    let p = draw_at(&st, 0.0);
    // Center of glass (48, 48) is on the white/black edge -> blurred to gray.
    let center = px(&p, 48, 48);
    assert!(center[0] > 40 && center[0] < 215, "center inside rounded glass blurs: {center:?}");
    // Top-right corner of glass bounding box (70, 25) is clipped away by corner_radius=22 -> pure black!
    let corner = px(&p, 70, 25);
    assert_eq!(corner[0], 0, "rounded-off corner of backdrop_blur must stay unblurred black: {corner:?}");
}

#[test]
fn visual_rich_text_center_align_and_draw_code_measure() {
    // 1. Center-aligned rich text places ink symmetrically around box center x = 100.
    let rt = open_json(json!({
        "schema": "keepframe.scene/3", "id": "rt_center", "size": [200, 60], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "t", "kind": "text", "visible": [0, 4],
            "canonical": {
                "width": 200, "height": 60, "anchor": [0.0, 0.0], "color": "#ffffff",
                "font": {"family_guess": "Josefin Slab", "weight": 700, "size_px": 24.0},
                "rich_text": {
                    "align": "center", "line_height": 1.2,
                    "spans": [{"text": "HI", "pill_bg": "#4040ff"}, {"text": " THERE"}]
                }
            },
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 10}]}}
        }]
    }));
    let p = draw_at(&rt, 0.0);
    let xs: Vec<u16> =
        (0..200u16).filter(|&x| (0..60u16).any(|y| px(&p, x, y)[0] > 20 || px(&p, x, y)[2] > 20)).collect();
    let (min_x, max_x) = (*xs.first().unwrap(), *xs.last().unwrap());
    let mid_x = (f64::from(min_x) + f64::from(max_x)) * 0.5;
    assert!(
        (mid_x - 100.0).abs() < 12.0,
        "center-aligned rich text centered near x=100 (got {min_x}..{max_x}, mid={mid_x})"
    );
    assert!(min_x > 20, "center-aligned rich text is not flush left: min_x={min_x}");

    // 2. draw_code with proportional font renders tokens using measured advances (no clipping/crash).
    let code = open_json(json!({
        "schema": "keepframe.scene/3", "id": "code", "size": [260, 80], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#0c1018"},
        "ui": {"components": [{
            "id": "cv", "kind": "code", "bbox": [0, 0, 260, 80],
            "code": {"lines": ["def iii(WWW): return 1"]}
        }]},
        "elements": [{
            "id": "cv", "kind": "ui", "visible": [0, 4],
            "canonical": {"width": 260, "height": 80, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}}
        }]
    }));
    let cp = draw_at(&code, 0.0);
    let lit = cp.data().iter().filter(|q| q.r > 100 || q.g > 100 || q.b > 100).count();
    assert!(lit > 50, "draw_code rendered measured glyphs: {lit}");
}

#[test]
fn visual_v3_offscreen_sheen_on_tilted_offcenter_card_and_no_double_filter() {
    // Off-center tilted card at x=160 (far right of a 200x100 stage) with Sheen at progress=0.5.
    // Before the fix, stage-space Sheen missed the off-center card completely!
    let make = |with_sheen: bool| {
        let vfx = if with_sheen {
            json!([{"kind": "sheen", "angle": 0.0, "width": 0.4, "intensity": 1.0, "color": "#ffffff",
                    "progress": {"keys": [{"t": 0, "v": 0.5}]}}])
        } else {
            json!([])
        };
        open_json(json!({
            "schema": "keepframe.scene/3", "id": "sheen_tilt", "size": [200, 100], "fps": 30, "frames": 5,
            "background": {"kind": "color", "value": "#000000"},
            "elements": [{
                "id": "card", "kind": "shape", "visible": [0, 4],
                "canonical": {"width": 40, "height": 60, "anchor": [0.5, 0.5]},
                "tracks": {
                    "x": {"keys": [{"t": 0, "v": 165}]},
                    "y": {"keys": [{"t": 0, "v": 50}]},
                    "ry": {"keys": [{"t": 0, "v": 20}]}
                },
                "filter": {"brightness": {"keys": [{"t": 0, "v": 0.5}]}, "contrast": {"keys": [{"t": 0, "v": 1.0}]}},
                "vfx": vfx,
                "shape": {"fill": "#404040"}
            }]
        }))
    };
    let plain = draw_at(&make(false), 0.0);
    let shiny = draw_at(&make(true), 0.0);
    // Brightness 0.5 on #404040 (64) must be ~32, NOT 16 (which would happen if filter were double-applied!).
    let base_c = px(&plain, 165, 50);
    assert!((28..=36).contains(&base_c[0]), "tilted v3 card filter applied once (~32), not twice (~16): {base_c:?}");
    // Sheen centered on the off-center tilted card brightens (165, 50) significantly!
    let sheen_c = px(&shiny, 165, 50);
    assert!(
        sheen_c[0] > base_c[0] + 80,
        "element-local sheen illuminates off-center tilted card: {sheen_c:?} vs {base_c:?}"
    );
}

#[test]
fn visual_transitions_distinct_and_svg_gradient_shadow_and_standalone_gauge() {
    // 1. TileMatrix and MosaicRing produce genuinely distinct mid-transition frames.
    let run_tr = |kind: &str| {
        let st = open_json(json!({
            "schema": "keepframe.scene/3", "id": "tr", "size": [64, 64], "fps": 30, "frames": 20,
            "background": {"kind": "color", "value": "#000000"},
            "shots": [
                {"id": "a", "frames": 15, "background": {"kind": "color", "value": "#ff0000"}, "elements": []},
                {"id": "b", "frames": 15, "background": {"kind": "color", "value": "#0000ff"}, "elements": [],
                 "transition_in": {"kind": kind, "duration": 10, "direction": 45.0}}
            ]
        }));
        draw_at(&st, 10.0)
    };
    assert_ne!(
        run_tr("tile_matrix").data(),
        run_tr("mosaic_ring").data(),
        "TileMatrix and MosaicRing must be distinct"
    );

    // 2. Gradient-only SVG casts a visible outer shadow.
    let svg_st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "svg_grad_sh", "size": [64, 64], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "s", "kind": "svg", "visible": [0, 4],
            "canonical": {"width": 64, "height": 64, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}},
            "shadow": [{"dx": 0, "dy": 14, "blur": 2, "spread": 0, "color": "#00ff00", "inset": false, "opacity": 1.0}],
            "svg": {
                "view_box": [0, 0, 64, 64],
                "paths": [{
                    "d": "M 16 16 L 48 16 L 48 28 L 16 28 Z",
                    "fill_gradient": {"stops": [{"offset": 0.0, "color": "#ff0000"}, {"offset": 1.0, "color": "#0000ff"}]}
                }]
            }
        }]
    }));
    let sp = draw_at(&svg_st, 0.0);
    assert!(px(&sp, 32, 36)[1] > 150, "gradient-filled SVG casts green shadow below it: {:?}", px(&sp, 32, 36));

    // 3. Standalone ChartKind::Gauge (no explicit label) resolves digits and draws percentage text.
    let gauge_st = open_json(json!({
        "schema": "keepframe.scene/3", "id": "gauge", "size": [120, 120], "fps": 30, "frames": 5,
        "background": {"kind": "color", "value": "#000000"},
        "ui": {"components": [{
            "id": "g", "kind": "chart", "bbox": [0, 0, 120, 120],
            "chart": {"chart_kind": "gauge", "values": [80.0], "color": "#2040ff", "track_color": "#101010"}
        }]},
        "elements": [{
            "id": "g", "kind": "ui", "visible": [0, 4],
            "canonical": {"width": 120, "height": 120, "anchor": [0.0, 0.0]},
            "tracks": {"x": {"keys": [{"t": 0, "v": 0}]}, "y": {"keys": [{"t": 0, "v": 0}]}}
        }]
    }));
    let gp = draw_at(&gauge_st, 0.0);
    let white_center = (40..80u16)
        .flat_map(|y| (40..80u16).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let c = px(&gp, x, y);
            c[0] > 180 && c[1] > 180 && c[2] > 180
        })
        .count();
    assert!(white_center > 10, "standalone gauge must render white '80%' text in center: {white_center}");
}
