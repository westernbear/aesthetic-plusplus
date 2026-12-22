//! Every scene of `fixtures/comp` against what Chromium draws of it through Keepframe's page.

use aesthetic_plusplus_comp::{Fonts, Pen, Reel, Scene, Stage};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Pixels a box may be off by: what Keepframe allows between its own preview and Chromium.
const BOX: f64 = 1.5;
/// How far, on average over an element's own area, a color channel of 0 to 1 may be off.
const L1: f64 = 0.03;
/// The share of a text's ink that has to be Chromium's too. The rest is how dark edges come out.
const LETTERS: f64 = 0.85;

fn dir(scene: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp")).join(scene)
}

fn read(scene: &str) -> Scene {
    let text = std::fs::read_to_string(dir(scene).join("scene.json")).unwrap();
    Scene::from_value(serde_json::from_str(&text).unwrap()).unwrap()
}

fn scenes() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir(""))
        .unwrap()
        .map(|d| d.unwrap().path())
        .filter(|d| d.join("scene.json").exists())
        .map(|d| d.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Chromium's boxes: frame, element, x0 y0 x1 y1.
fn boxes(scene: &str) -> BTreeMap<u32, BTreeMap<String, [f64; 4]>> {
    serde_json::from_str(&std::fs::read_to_string(dir(scene).join("chromium/boxes.json")).unwrap()).unwrap()
}

#[test]
fn every_box_is_where_chromium_puts_it() {
    let mut seen = 0;
    for name in scenes() {
        let scene = read(&name);
        for (frame, boxes) in boxes(&name) {
            for e in &scene.elements {
                let (ours, theirs) = (e.bbox(f64::from(frame), scene.size).unwrap(), boxes[&e.id]);
                let off = ours.iter().zip(theirs).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                assert!(off <= BOX, "{name} frame {frame} {}: {ours:?} for {theirs:?}", e.id);
                seen += 1;
            }
        }
    }
    assert!(seen > 80, "{seen} boxes");
}

/// Rows of RGB.
struct Picture {
    size: [usize; 2],
    rgb: Vec<[u8; 3]>,
}

fn theirs(scene: &str, frame: u32) -> Picture {
    let png = image::open(dir(scene).join(format!("chromium/f_{frame:05}.png"))).unwrap().to_rgb8();
    Picture { size: [png.width() as usize, png.height() as usize], rgb: png.pixels().map(|p| p.0).collect() }
}

fn ours(stage: &Stage, frame: u32) -> Picture {
    let pixels = stage.draw(&mut Pen::new(stage), &Reel::new(stage).at(frame.into()).unwrap(), frame.into());
    assert!(pixels.data().iter().all(|p| p.a == 255), "frame {frame} is not opaque");
    let size = [usize::from(pixels.width()), usize::from(pixels.height())];
    Picture { size, rgb: pixels.data().iter().map(|p| [p.r, p.g, p.b]).collect() }
}

fn open(name: &str) -> Stage {
    open_with(name, |_| ())
}

/// The scene after a change to its file.
fn open_with(name: &str, change: impl FnOnce(&mut Value)) -> Stage {
    let mut file = serde_json::from_str(&std::fs::read_to_string(dir(name).join("scene.json")).unwrap()).unwrap();
    change(&mut file);
    let fonts = Fonts::open(&[dir("fonts"), dir("uploads")]).unwrap();
    let mut found = vec![];
    let scene = Scene::from_value(file).unwrap();
    Stage::open(scene, &dir(name), fonts, &mut found).unwrap_or_else(|| panic!("{name}: {found:?}"))
}

/// The pixels a box touches, within the frame: x0, y0, x1, y1.
fn area(size: [usize; 2], [x0, y0, x1, y1]: [f64; 4], grow: f64) -> [usize; 4] {
    let within = |v: f64, side: usize| v.clamp(0.0, side as f64) as usize;
    [
        within((x0 - grow).floor(), size[0]),
        within((y0 - grow).floor(), size[1]),
        within((x1 + grow).ceil(), size[0]),
        within((y1 + grow).ceil(), size[1]),
    ]
}

/// The mean difference of a channel over an area.
fn l1(a: &Picture, b: &Picture, [x0, y0, x1, y1]: [usize; 4]) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for y in y0..y1 {
        for i in y * a.size[0] + x0..y * a.size[0] + x1 {
            sum += a.rgb[i].iter().zip(b.rgb[i]).map(|(a, b)| u64::from(a.abs_diff(b))).sum::<u64>();
            n += 3;
        }
    }
    sum as f64 / n.max(1) as f64 / 255.0
}

/// How dark each pixel of an area is, from 0 for white to 1 for black.
fn ink(p: &Picture, [x0, y0, x1, y1]: [usize; 4]) -> Vec<([usize; 2], f64)> {
    let dark = |x: usize, y: usize| 1.0 - p.rgb[y * p.size[0] + x].iter().map(|c| f64::from(*c)).sum::<f64>() / 765.0;
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| ([x, y], dark(x, y)))).collect()
}

/// How much of the ink of two pictures of an area is in both, and how far their middles are apart.
/// Edges count by their shade: strokes thinner than a pixel have little else.
fn alike(a: &[([usize; 2], f64)], b: &[([usize; 2], f64)]) -> (f64, f64) {
    let sum = |of: fn(f64, f64) -> f64| a.iter().zip(b).map(|((_, a), (_, b))| of(*a, *b)).sum::<f64>();
    let middle = |ink: &[([usize; 2], f64)], i: usize| {
        ink.iter().map(|(at, v)| at[i] as f64 * v).sum::<f64>() / ink.iter().map(|(_, v)| v).sum::<f64>()
    };
    let off = (middle(a, 0) - middle(b, 0)).hypot(middle(a, 1) - middle(b, 1));
    (sum(f64::min) / sum(f64::max), off)
}

/// Every text of a scene of black text on white: the share of ink that is Chromium's too, and
/// how far its middle is from Chromium's.
fn letters(name: &str, stage: &Stage) -> Vec<(String, f64, f64)> {
    let mut all = vec![];
    for (frame, boxes) in boxes(name) {
        let (a, b) = (ours(stage, frame), theirs(name, frame));
        for (id, at) in boxes {
            let area = area(a.size, at, 0.0);
            let (both, off) = alike(&ink(&a, area), &ink(&b, area));
            all.push((format!("{name} frame {frame} {id}"), both, off));
        }
    }
    all
}

/// The worst mean difference any element of a scene has on any frame, and where.
fn worst(name: &str, stage: &Stage, grow: f64) -> (f64, String) {
    let mut worst = (0.0, String::new());
    for (frame, boxes) in boxes(name) {
        let (a, b) = (ours(stage, frame), theirs(name, frame));
        for e in stage.scene().elements.iter().filter(|e| e.shows(f64::from(frame))) {
            let off = l1(&a, &b, area(a.size, boxes[&e.id], grow));
            if off > worst.0 {
                worst = (off, format!("{name} frame {frame} {}", e.id));
            }
        }
    }
    worst
}

#[test]
fn a_background_is_chromiums_to_the_last_bit() {
    for name in ["bg_linear", "bg_radial", "bg_keys"] {
        let stage = open(name);
        for frame in boxes(name).into_keys() {
            let (a, b) = (ours(&stage, frame), theirs(name, frame));
            let off = a.rgb.iter().flatten().zip(b.rgb.iter().flatten()).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(off <= Some(1), "{name} frame {frame} is off by {off:?} of 255");
        }
    }
}

#[test]
fn a_picture_fills_the_background() {
    let off = l1(&ours(&open("bg_image"), 0), &theirs("bg_image", 0), [0, 0, 320, 180]);
    assert!(off <= L1, "{off}");
}

#[test]
fn sprites_move_as_in_chromium() {
    for name in ["sprites", "tilt"] {
        let (off, at) = worst(name, &open(name), 0.0);
        println!("{at}: {off:.4}");
        assert!(off <= L1, "{at} is off by {off:.4}");
    }
}

/// Half of an odd size is no whole pixel. Chromium's boxes do not tell where it draws then.
#[test]
fn a_box_of_an_odd_size_starts_where_chromium_draws_it() {
    let stage = open("odd_sizes");
    for (frame, boxes) in boxes("odd_sizes") {
        let (a, b) = (ours(&stage, frame), theirs("odd_sizes", frame));
        for e in &stage.scene().elements {
            let area = area(a.size, boxes[&e.id], 2.0);
            let off = l1(&a, &b, area);
            let (_, apart) = alike(&ink(&a, area), &ink(&b, area));
            assert!(off <= L1 && apart < 0.25, "frame {frame} {}: {off:.4}, {apart:.2} px apart", e.id);
        }
    }
}

#[test]
fn letters_are_chromiums() {
    for name in ["text_latin", "text_turned", "text_hangul"] {
        for (at, both, off) in letters(name, &open(name)) {
            println!("{at}: {both:.3} alike, {off:.2} px off");
            assert!(both >= LETTERS && off <= BOX, "{at}: {both:.3} alike, {off:.2} px off");
        }
    }
}

#[test]
fn text_effects_are_chromiums() {
    // As far as the widest glow of the scene reaches past its box.
    let (off, at) = worst("text_effects", &open("text_effects"), 21.0);
    println!("{at}: {off:.4}");
    assert!(off <= L1, "{at} is off by {off:.4}");
}

/// The next weight, a pixel of size or place, a little less room: each is told from the right text.
#[test]
fn letters_set_wrong_are_not_chromiums() {
    for (name, id, part, value) in [
        ("text_latin", "thin", "font/weight", json!(200)),
        ("text_latin", "regular", "font/weight", json!(500)),
        ("text_latin", "bold", "font/weight", json!(600)),
        ("text_latin", "regular", "font/size_px", json!(27.0)),
        ("text_latin", "regular", "style/dx", json!(1.0)),
        ("text_latin", "lines", "style/dy", json!(1.0)),
        ("text_latin", "wide", "style/tracking_em", json!(0.1)),
        ("text_latin", "tight", "style/tracking_em", json!(0.0)),
        ("text_latin", "slant", "style/shear_deg", json!(8.0)),
        ("text_hangul", "mixed", "font/fallback_scale", json!(0.9)),
        ("text_hangul", "spaced", "style/tracking_em", json!(0.0)),
    ] {
        let stage = open_with(name, |file| {
            let elements = file["elements"].as_array_mut().unwrap();
            let e = elements.iter_mut().find(|e| e["id"] == id).unwrap();
            *e["canonical"].pointer_mut(&format!("/{part}")).unwrap() = value.clone();
        });
        let (_, both, off) = letters(name, &stage).into_iter().find(|(at, ..)| at.ends_with(id)).unwrap();
        assert!(both < LETTERS, "{id} {part} = {value}: {both:.3} alike, {off:.2} px off");
    }
}

/// An average hides a small part, so `change` takes one away or alters it. Where that shows, the
/// picture has to get much farther from Chromium's.
fn counts(name: &str, part: &str, change: impl FnOnce(&mut Value)) {
    let (theirs, whole, changed) = (theirs(name, 0), ours(&open(name), 0), ours(&open_with(name, change), 0));
    let shows: Vec<usize> = (0..whole.rgb.len()).filter(|i| whole.rgb[*i] != changed.rgb[*i]).collect();
    let off = |p: &Picture| {
        let far = |i: &usize| p.rgb[*i].iter().zip(theirs.rgb[*i]).map(|(a, b)| f64::from(a.abs_diff(b))).sum::<f64>();
        shows.iter().map(far).sum::<f64>() / (shows.len() * 3) as f64 / 255.0
    };
    let (right, wrong) = (off(&whole), off(&changed));
    println!("{part}: {right:.4}, changed {wrong:.4}");
    assert!(wrong > 2.5 * right, "{part}: {right:.4}, changed {wrong:.4}");
}

#[test]
fn every_part_of_a_text_effect_counts() {
    for (id, part, value) in [
        ("stroke", "effects", json!([])),
        ("stroke", "effects/0/width", json!(1.0)),
        ("shadow", "effects", json!([])),
        ("shadow", "effects/0/blur", json!(0.0)),
        ("shadow", "effects/0/dy", json!(-5.0)),
        ("glow", "effects/0/opacity", json!(0.0)),
        ("glow", "effects/0/blur", json!(4.0)),
        ("linear", "fill", Value::Null),
        ("linear", "fill/angle", json!(10.0)),
        ("radial", "fill", Value::Null),
        ("radial", "shear_deg", json!(0.0)),
        ("fade", "fade", Value::Null),
    ] {
        counts("text_effects", &format!("{id} {part} = {value}"), |file| {
            let elements = file["elements"].as_array_mut().unwrap();
            let e = elements.iter_mut().find(|e| e["id"] == id).unwrap();
            *e["canonical"]["style"].pointer_mut(&format!("/{part}")).unwrap() = value;
        });
    }
}

#[test]
fn every_part_of_an_interface_counts() {
    for (child, part, value) in [(0, "text", Value::Null), (2, "props/radius", json!(0)), (3, "props/radius", json!(0))]
    {
        counts("ui", &format!("{child} {part} = {value}"), |file| {
            let child = &mut file["ui"]["components"][0]["children"][child];
            *child.pointer_mut(&format!("/{part}")).unwrap() = value;
        });
    }
}

#[test]
fn clips_show_the_frame_chromium_shows() {
    let stage = open("video");
    let (off, at) = worst("video", &stage, 0.0);
    println!("{at}: {off:.4}");
    assert!(off <= L1, "{at} is off by {off:.4}");
    // The background, where no element covers it: a bar lights up for each frame of the clip.
    for frame in boxes("video").into_keys() {
        let off = l1(&ours(&stage, frame), &theirs("video", frame), [0, 70, 320, 110]);
        assert!(off <= L1, "the background of frame {frame} is off by {off:.4}");
    }
}

#[test]
fn a_reel_gives_a_frame_again_after_later_ones() {
    let stage = open("video");
    let mut reel = Reel::new(&stage);
    let mut draw = |f: f64| stage.draw(&mut Pen::new(&stage), &reel.at(f).unwrap(), f).data_as_u8_slice().to_vec();
    let (early, late) = (draw(5.0), draw(29.0));
    assert!(early != late);
    assert!(early == draw(5.0));
}

#[test]
fn an_interface_is_chromiums_down_to_its_labels() {
    let stage = open("ui");
    // The card, then its bar, its note and its button, each small enough that a wrong label shows.
    let parts = [[30, 25, 230, 145], [40, 35, 220, 59], [50, 65, 210, 91], [50, 95, 150, 129]];
    for frame in boxes("ui").into_keys() {
        for part in parts {
            let off = l1(&ours(&stage, frame), &theirs("ui", frame), part);
            println!("ui frame {frame} {part:?}: {off:.4}");
            assert!(off <= L1, "ui frame {frame} {part:?} is off by {off:.4}");
        }
    }
}

#[test]
fn labels_sit_on_chromiums_baselines() {
    let (stage, theirs) = (open("ui"), theirs("ui", 0));
    // Around the letters alone, with room to move ours a pixel up or down.
    for part in [[42, 37, 120, 57], [52, 67, 200, 89], [70, 97, 130, 120]] {
        let off = |down: isize| {
            let mut ours = ours(&stage, 0);
            let width = ours.size[0] as isize;
            let all = ours.rgb.len() as isize;
            ours.rgb.rotate_right((down * width).rem_euclid(all) as usize);
            l1(&ours, &theirs, part)
        };
        let best = [-1, 0, 1].into_iter().min_by(|&a, &b| off(a).total_cmp(&off(b)));
        assert_eq!(best, Some(0), "how far down the label in {part:?} belongs");
    }
}

#[test]
fn frames_drawn_at_once_are_those_drawn_one_by_one() {
    for name in ["video", "text_effects"] {
        let stage = open(name);
        let frames: Vec<f64> = (0..30).map(f64::from).collect();
        let mut played = vec![];
        stage
            .play(&frames, |f, picture| {
                played.push((f, picture));
                std::io::Result::Ok(())
            })
            .unwrap();
        assert_eq!(played.iter().map(|(f, _)| *f).collect::<Vec<_>>(), frames, "{name}: every frame, in order");
        let (mut pen, mut reel) = (Pen::new(&stage), Reel::new(&stage));
        for (f, picture) in played {
            let alone = stage.draw(&mut pen, &reel.at(f).unwrap(), f);
            assert!(alone.data_as_u8_slice() == picture.data_as_u8_slice(), "{name} frame {f}");
        }
    }
}

#[test]
fn a_frame_that_is_not_taken_ends_the_drawing() {
    let mut taken = 0;
    let ended = open("sprites").play(&[0.0; 100], |_, _| {
        taken += 1;
        Err(std::io::Error::other("the disk is full"))
    });
    assert_eq!((ended.unwrap_err().to_string().as_str(), taken), ("the disk is full", 1));
}

#[test]
fn a_model_is_lit_and_turned_as_in_chromium() {
    let stage = open("model");
    for frame in boxes("model").into_keys() {
        let (ours, theirs) = (ours(&stage, frame), theirs("model", frame));
        let unlike = |p: &Picture| {
            let apart = |c: &[u8; 3]| c.iter().zip([0x80u8, 0x88, 0x90]).any(|(a, b)| a.abs_diff(b) > 24);
            let hit: Vec<[usize; 2]> = p
                .rgb
                .iter()
                .enumerate()
                .filter(|(_, c)| apart(c))
                .map(|(i, _)| [i % p.size[0], i / p.size[0]])
                .collect();
            let [xs, ys] = [0, 1].map(|k| hit.iter().map(|at| at[k]).collect::<BTreeSet<_>>());
            [*xs.first().unwrap(), *ys.first().unwrap(), xs.last().unwrap() + 1, ys.last().unwrap() + 1]
        };
        let (a, b) = (unlike(&ours), unlike(&theirs));
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1), "model frame {frame}: {a:?} for {b:?}");
        let off = l1(&ours, &theirs, b);
        println!("model frame {frame}: {off:.4}");
        assert!(off <= 0.05, "model frame {frame} is off by {off:.4}");
    }
}

#[test]
fn an_element_without_what_its_kind_shows_is_its_texture() {
    let scene = |kind: &str| {
        let text = std::fs::read_to_string(dir("sprites").join("scene.json")).unwrap();
        let mut scene: serde_json::Value = serde_json::from_str(&text).unwrap();
        for e in scene["elements"].as_array_mut().unwrap() {
            e["kind"] = kind.into();
            // A model turns by these where a picture tilts.
            e["tracks"].as_object_mut().unwrap().retain(|prop, _| prop != "rx" && prop != "ry");
        }
        let scene = Scene::from_value(scene).unwrap();
        Stage::open(scene, &dir("sprites"), Fonts::open(&[]).unwrap(), &mut vec![]).unwrap()
    };
    let sprite = ours(&scene("sprite"), 0);
    for kind in ["text", "3d"] {
        assert!(ours(&scene(kind), 0).rgb == sprite.rgb, "{kind}");
    }
}

#[test]
fn a_model_fits_a_box_of_any_shape_and_any_time() {
    // Wider than a scene for the path tracer may be, and on for ever.
    let stage = open_with("model", |file| {
        let e = &mut file["elements"][0];
        e["visible"] = json!([i64::MIN, i64::MAX]);
        (e["canonical"]["width"], e["canonical"]["height"]) = (json!(300.0), json!(40.0));
        e["tracks"]["rx"] = json!({"keys": [{"t": 0, "v": 0.0}]});
    });
    let drawn = ours(&stage, 29);
    let shows = |y: usize| (0..320).any(|x| drawn.rgb[y * 320 + x] != drawn.rgb[0]);
    assert!(shows(90) && !shows(65) && !shows(115), "it is as high as its box");
}

/// glTF hides the backs of a material that is not `doubleSided`, and so does Three.js.
#[test]
fn a_model_of_one_side_is_gone_from_behind() {
    let stage = open_with("model", |file| {
        let tracks = &mut file["elements"][0]["tracks"];
        (tracks["rx"], tracks["ry"]) = (json!({"keys": [{"t": 0, "v": 0}]}), json!({"keys": [{"t": 0, "v": 180}]}));
    });
    let drawn = ours(&stage, 0);
    assert!(drawn.rgb.iter().all(|c| *c == drawn.rgb[0]));
}

#[test]
fn a_poster_that_is_gone_stops_the_render_when_its_clip_is_gone_too() {
    let open = |poster: &str| {
        let mut file: Value =
            serde_json::from_str(&std::fs::read_to_string(dir("video").join("scene.json")).unwrap()).unwrap();
        file["background"]["value"] = "assets/none.webm".into();
        file["background"]["poster"] = poster.into();
        let mut found = vec![];
        let scene = Scene::from_value(file).unwrap();
        let stage = Stage::open(scene, &dir("video"), Fonts::open(&[]).unwrap(), &mut found);
        (stage.is_some(), found.into_iter().map(|d| d.code).collect::<Vec<_>>())
    };
    assert_eq!(open("assets/poster.png"), (true, vec!["COMP006".to_owned()]));
    assert_eq!(open("assets/none.png"), (false, vec!["COMP006".to_owned(), "COMP002".to_owned()]));
}

#[test]
fn a_scene_of_huge_numbers_is_drawn_all_the_same() {
    for name in ["sprites", "tilt", "text_effects", "ui"] {
        for (prop, v) in [("x", 1e300), ("y", -1e15), ("sx", 1e300), ("sy", 1e9), ("rot", 1e300), ("ry", 1e18)] {
            let stage = open_with(name, |file| {
                for e in file["elements"].as_array_mut().unwrap() {
                    e["tracks"][prop] = json!({"keys": [{"t": 0, "v": v}]});
                }
            });
            ours(&stage, 0);
        }
    }
}
