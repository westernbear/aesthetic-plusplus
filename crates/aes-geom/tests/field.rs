//! The patterns against Blender's own (`field.json`, written by `field.py`).

use aes_ir::{Angle, CellFeature, Field, GradientShape, Rgb, WaveProfile, WaveShape};
use aesthetic_plusplus_geom::field::{Spot, eval};

fn cases() -> Vec<(&'static str, Field)> {
    let noise = |w, color| Field::Noise {
        at: None,
        scale: 1.7,
        detail: 2.5,
        roughness: 0.6,
        lacunarity: 2.1,
        distortion: 0.4,
        w,
        color,
    };
    let cells = |feature, w| Field::Cells { at: None, scale: 1.3, feature, randomness: 0.8, w };
    let wave = |shape, profile| Field::Wave {
        at: None,
        scale: 0.7,
        shape,
        profile,
        distortion: 1.5,
        detail: 2.0,
        detail_scale: 1.2,
        detail_roughness: 0.45,
        phase: Angle(0.3),
    };
    let tint = |c| Box::new(Field::Tint { color: Rgb(c) });
    let (red, green, blue) = (tint([1.0, 0.0, 0.0]), tint([0.0, 1.0, 0.0]), tint([0.0, 0.0, 1.0]));
    vec![
        ("noise", noise(0.0, false)),
        ("noise_color", noise(0.0, true)),
        ("noise_4d", noise(0.8, true)),
        ("cells_f1", cells(CellFeature::F1, 0.0)),
        ("cells_f2", cells(CellFeature::F2, 0.0)),
        ("cells_color", cells(CellFeature::Color, 0.0)),
        ("cells_edge", cells(CellFeature::Edge, 0.0)),
        ("cells_4d_f2", cells(CellFeature::F2, 0.6)),
        ("cells_4d_color", cells(CellFeature::Color, 0.6)),
        ("wave_bands", wave(WaveShape::BandsX, WaveProfile::Sine)),
        ("wave_rings", wave(WaveShape::RingsZ, WaveProfile::Triangle)),
        ("checker", Field::Checker { at: None, scale: 2.3, a: red.clone(), b: green.clone() }),
        (
            "brick",
            Field::Brick {
                at: None,
                scale: 1.1,
                a: red,
                b: green,
                mortar: blue,
                mortar_size: 0.03,
                width: 0.5,
                height: 0.25,
                offset: 0.5,
            },
        ),
        ("gradient_radial", Field::Gradient { at: None, shape: GradientShape::Radial }),
        ("gradient_easing", Field::Gradient { at: None, shape: GradientShape::Easing }),
    ]
}

#[test]
fn every_pattern_is_blenders() {
    let want: serde_json::Value = serde_json::from_str(include_str!("field.json")).unwrap();
    let read = |k: &str| serde_json::from_value::<Vec<[f32; 3]>>(want[k].clone()).unwrap();
    for (name, field) in cases() {
        for (at, want) in read("points").into_iter().zip(read(name)) {
            let got = eval(&field, &Spot { at, ..Spot::default() });
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 2e-4), "{name} at {at:?}: {got:?}, Blender {want:?}");
        }
    }
}
