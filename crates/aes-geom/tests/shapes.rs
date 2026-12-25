//! Lathes, sweeps, lofts and the rest, and the modifiers, by the volume and size they must have.

use aes_assets::Registry;
use aes_ir::{Diagnostic, Material, Node};
use aesthetic_plusplus_geom::{Collider, Shape, build};
use std::f64::consts::PI;

fn node(expr: &str) -> Node {
    let src = format!(
        "import aesthetic as ae\nfrom aesthetic.units import cm, mm, deg\nn = {expr}\n\
         scene = ae.scene(\"main\", nodes=[n], camera=ae.cam.shot(\"cam\", target=n), look=ae.presets.hero())\n"
    );
    aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{expr}: {e:?}")).nodes.remove(0)
}

fn shape(expr: &str) -> (Option<Shape>, Vec<Diagnostic>) {
    let root = std::env::temp_dir().join(format!("aes-shapes-{}", std::process::id()));
    let mut out = vec![];
    let s = build(&node(expr), &Material::DEFAULT, &Registry::open(&root).unwrap(), &mut out);
    (s, out)
}

fn built(expr: &str) -> Shape {
    let (s, out) = shape(expr);
    assert!(out.is_empty(), "{expr}: {out:?}");
    s.unwrap()
}

/// In cubic centimeters.
fn volume(s: &Shape) -> f64 {
    let p = |i: u32| s.mesh.positions[i as usize].map(|c| f64::from(c) * 100.0);
    let of = |t: &[u32; 3]| {
        let [a, b, c] = t.map(p);
        a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    s.mesh.triangles.iter().map(of).sum::<f64>() / 6.0
}

fn size(s: &Shape) -> [f64; 3] {
    let (lo, hi) = s.bounds();
    std::array::from_fn(|i| (hi[i] - lo[i]) * 100.0)
}

const SQUARE: &str = "((cm(-1), cm(-1)), (cm(1), cm(-1)), (cm(1), cm(1)), (cm(-1), cm(1)))";

/// Expression, volume in cm³ and how far off it may be, in parts of it.
fn solids() -> Vec<(String, f64, f64)> {
    let cube = "ae.geo.round_box(\"n\", size=(cm(2), cm(2), cm(2)), fillet=cm(0))";
    let ball = "ae.geo.sphere(\"n\", cm(2))";
    let on = |f: &str, rest: &str| format!("ae.geo.{f}({cube}{rest})");
    vec![
        ("ae.geo.cone(\"n\", cm(3), cm(4))".into(), PI * 12.0, 0.01),
        ("ae.geo.cone(\"n\", cm(3), cm(4), top=cm(1))".into(), PI * 4.0 / 3.0 * 13.0, 0.01),
        ("ae.geo.icosphere(\"n\", cm(1), subdivisions=4)".into(), 4.0 / 3.0 * PI, 0.01),
        ("ae.geo.lathe(\"n\", ((cm(1), cm(0)), (cm(1), cm(5))))".into(), 5.0 * PI, 0.01),
        ("ae.geo.lathe(\"n\", ((cm(1), cm(0)), (cm(1), cm(5))), sweep=deg(90))".into(), 1.25 * PI, 0.01),
        (format!("ae.geo.extrude(\"n\", {SQUARE}, cm(3))"), 12.0, 1e-4),
        (format!("ae.geo.extrude(\"n\", {SQUARE}, cm(3), twist=deg(90))"), 12.0, 0.03),
        (format!("ae.geo.extrude(\"n\", {SQUARE}, cm(3), taper=0.0)"), 4.0, 1e-3),
        (format!("ae.geo.extrude(\"n\", {SQUARE}, cm(3), holes=[((cm(0), cm(0)), (cm(0.5), cm(0)), (cm(0), cm(0.5)))])"), 12.0 - 0.375, 1e-3),
        ("ae.geo.tube(\"n\", ((cm(0), cm(0), cm(0)), (cm(0), cm(9), cm(0))), radius=cm(1))".into(), 9.0 * PI, 0.01),
        (
            "ae.geo.tube(\"n\", ((cm(0), cm(0), cm(0)), (cm(5), cm(0), cm(0)), (cm(5), cm(5), cm(0))), radius=cm(1), smooth=False)".into(),
            10.0 * PI,
            0.01,
        ),
        // A ring of radius 5: the curve through 4 points runs up to 12% inside the circle.
        (
            "ae.geo.tube(\"n\", ((cm(5), cm(0), cm(0)), (cm(0), cm(0), cm(5)), (cm(-5), cm(0), cm(0)), (cm(0), cm(0), cm(-5))), radius=cm(1), closed=True)".into(),
            10.0 * PI * PI * 0.94,
            0.01,
        ),
        (format!("ae.geo.loft(\"n\", ((cm(0), {SQUARE}), (cm(3), {SQUARE})))"), 12.0, 1e-3),
        ("ae.geo.blob(\"n\", ((cm(0), cm(0), cm(0)),), radius=cm(2))".into(), 32.0 / 3.0 * PI, 0.03),
        (
            "ae.geo.polyhedron(\"n\", ((cm(0), cm(0), cm(0)), (cm(1), cm(0), cm(0)), (cm(0), cm(1), cm(0)), (cm(0), cm(0), cm(1))), ((0, 2, 1), (0, 1, 3), (0, 3, 2), (1, 2, 3)))".into(),
            1.0 / 6.0,
            1e-3,
        ),
        (on("stretch", ", x=2.0, y=0.5"), 8.0, 1e-4),
        (on("subdivide", ", levels=2, smooth=False"), 8.0, 1e-4),
        (format!("ae.geo.displace({ball}, ae.tex.value(0.005))"), 4.0 / 3.0 * PI * 2.5f64.powi(3), 0.01),
        (on("extrude_faces", ", ae.tex.value(0.01)"), 8.0 + 6.0 * 4.0, 1e-3),
        (on("shell", ", cm(0.25), open=None"), 8.0 - 1.5f64.powi(3), 1e-3),
        (on("shell", ", cm(0.25), open=\"top\""), 8.0 - 1.5 * 1.5 * 1.75, 1e-3),
        (on("twist", ", deg(90)"), 8.0, 0.03),
        (on("bend", ", deg(90)"), 8.0, 0.03),
        (on("taper", ", 0.5"), 4.0 * 2.0 * 7.0 / 12.0, 0.01),
        (on("mirror", ", \"x\""), 8.0, 1e-4),
    ]
}

#[test]
fn every_solid_closes_and_has_the_volume_it_should() {
    for (expr, want, tol) in solids() {
        let s = built(&expr);
        assert!(s.solid, "{expr} is not closed");
        let v = volume(&s);
        assert!((v / want - 1.0).abs() < tol, "{expr}: {v} cm³, not {want}");
        assert!(Collider::new(&s).volume() > 0.0);
        assert_eq!(s.mesh.positions.len(), s.mesh.normals.len());
    }
}

#[test]
fn a_smoothed_box_is_catmull_and_clarks_ball() {
    let s = built("ae.geo.subdivide(ae.geo.round_box(\"n\", size=(cm(2), cm(2), cm(2)), fillet=cm(0)), levels=4)");
    // Its limit surface: Blender's cube subdivided 4 times is 2 * 0.6677 across.
    let [x, y, z] = size(&s);
    assert!((x - y).abs() < 1e-4 && (y - z).abs() < 1e-4, "{x} {y} {z}: not even");
    assert!(s.solid && (x - 1.67).abs() < 0.02, "{x}");
}

#[test]
fn a_dense_hull_is_bounded_by_its_farthest_points() {
    let s = built("ae.geo.icosphere(\"n\", cm(10), subdivisions=5)");
    assert!(s.mesh.positions.len() > 10_000);
    let points = Collider::new(&s).hull_points();
    assert!(points.len() <= 2048, "{}", points.len());
    // From any side it reaches as far as the ball, within a thousandth.
    for i in 0..500 {
        let (a, b) = (f64::from(i) * 0.7, f64::from(i) * 0.31);
        let to = [a.cos() * b.cos(), b.sin(), a.sin() * b.cos()];
        let far = points.iter().map(|p| p[0] * to[0] + p[1] * to[1] + p[2] * to[2]).fold(0.0, f64::max);
        assert!((far / 0.1 - 1.0).abs() < 2e-3, "{far} toward {to:?}");
    }
}

#[test]
fn a_shell_with_an_open_neck_opens_only_there() {
    let s = built(
        "ae.geo.shell(ae.geo.lathe(\"n\", ((cm(4), cm(0)), (cm(4), cm(6)), (cm(1), cm(8)), (cm(1), cm(12)))), mm(2), open=\"top\")",
    );
    assert!(s.solid);
    // Down the neck there is nothing until the inside of the floor.
    let down = s.ray([0.0, 0.2, 0.0], [0.0, -1.0, 0.0]).unwrap();
    assert!((down - 0.198).abs() < 1e-3, "{down}");
    // The shoulder is whole.
    assert!((s.ray([0.02, 0.2, 0.0], [0.0, -1.0, 0.0]).unwrap() - 0.1267).abs() < 2e-3);
}

#[test]
fn scattered_copies_rest_on_the_surface_and_do_not_reshuffle() {
    let expr = "ae.geo.scatter(\"n\", ae.geo.sphere(\"item\", mm(1)), ae.geo.sphere(\"over\", cm(5)), count=50, size=(0.5, 1.0))";
    let (a, b) = (built(expr), built(expr));
    assert_eq!(a, b);
    assert!(!a.solid);
    let reach = |p: &[f32; 3]| p.map(|c| f64::from(c).powi(2)).iter().sum::<f64>().sqrt();
    let far: Vec<f64> = a.mesh.positions.iter().map(reach).collect();
    assert!(far.iter().all(|r| (0.0498..=0.0521).contains(r)), "a copy is off the surface");
}

#[test]
fn a_bad_shape_is_an_error_and_not_a_crash() {
    for (expr, code) in [
        ("ae.geo.extrude(\"n\", ((cm(0), cm(0)), (cm(1), cm(1))), cm(1))", "GEO007"),
        ("ae.geo.tube(\"n\", ((cm(0), cm(0), cm(0)),), radius=cm(1))", "GEO007"),
        ("ae.geo.polyhedron(\"n\", ((cm(0), cm(0), cm(0)),), ((0, 1, 2),))", "GEO007"),
        ("ae.geo.loft(\"n\", ())", "GEO007"),
        ("ae.geo.blob(\"n\", (), radius=cm(1))", "GEO007"),
        ("ae.geo.icosphere(\"n\", cm(1), subdivisions=30)", "GEO008"),
        ("ae.geo.subdivide(ae.geo.sphere(\"n\", cm(1)), levels=20)", "GEO008"),
        ("ae.geo.shell(ae.geo.sphere(\"n\", cm(1)), cm(1))", "GEO003"),
    ] {
        let (s, out) = shape(expr);
        assert!(s.is_none() && out.iter().any(|d| d.code == code), "{expr}: {out:?}");
    }
}
