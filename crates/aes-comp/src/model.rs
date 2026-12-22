//! 3D elements: a model alone in its box, turned by `rx` and `ry` and lit as Keepframe's page
//! lights it with Three.js. `docs/cli.md` tells how the one becomes the other.

use crate::picture::{Picture, inside};
use crate::scene::{Element, Prop};
use aes_assets::{Imported, Kind, Registry};
use aes_render::{Gpu, Tracer, grade};
use aes_scene::{Resolved, resolve};
use serde_json::{Value, json};
use std::f64::consts::PI;
use std::io;
use std::path::Path;
use std::sync::Arc;
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;

/// A model with its lights and camera, `rx` and `ry` as its motion.
pub(crate) struct Model {
    /// The element's place in the scene.
    pub layer: usize,
    scene: Resolved,
    assets: Registry,
    /// The first frame it shows on.
    start: f64,
    double_sided: bool,
}

/// What a frame of the scene lasts in the model's own, in seconds: any number of frames a scene
/// may have fits in the ten minutes a scene for the path tracer may last.
const TICK: f64 = 0.001;
/// The longest side a model is traced at.
const LARGEST: f64 = 4096.0;

/// The page's `HemisphereLight(0xffffff, 0x444444, 1.2)`, as the sky that lights matte surfaces
/// the same. docs/cli.md tells callers how to write it for a scene of their own.
fn sky() -> Vec<u8> {
    // White under the 6500 K of the grade.
    const WHITE: [f64; 3] = [0.9955, 0.9890, 1.1292];
    const ROWS: usize = 64;
    let ground = f64::from(0x44) / 255.0;
    let (even, more) = (0.6 * (1.0 + ground), 0.6 * (1.0 - ground));
    let mut file = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {ROWS} +X 1\n").into_bytes();
    for row in 0..ROWS {
        let light = even + 1.5 * more * (PI * (row as f64 + 0.5) / ROWS as f64).cos();
        let color = WHITE.map(|c| c * light);
        let exponent = color[2].log2().floor() + 1.0;
        file.extend(color.map(|c| (c * 256.0 / exponent.exp2()).round().min(255.0) as u8));
        file.push((exponent + 128.0) as u8);
    }
    file
}

fn node(id: &str, position: [f64; 3], kind: Value) -> Value {
    json!({
        "id": id, "placement": {"kind": "at", "position": position, "rotation": [0, 0, 0]},
        "material": null, "bevel": null, "voids": [], "locked": false, "kind": kind,
    })
}

impl Model {
    /// The model `path` in the folder `dir`, for the element `e` at `layer` of a scene of `frames`.
    pub fn open(layer: usize, e: &Element, path: &str, dir: &Path, frames: u64) -> Result<Model, String> {
        let wrong = |e: &dyn std::fmt::Display| format!("{path}: {e}");
        let file = std::fs::read(inside(dir, path)?).map_err(|e| wrong(&e))?;
        let assets = Registry::held([("model", Kind::Mesh, file), ("sky", Kind::Hdri, sky())]);
        let Imported { mesh, double_sided, .. } = assets.mesh("model").map_err(|e| wrong(&e))?;
        // ponytail: Three.js boxes each part before it turns it, so a model with parts at odd
        // angles is a little smaller there; read the nodes' own boxes if one looks it.
        let side = |k: usize| {
            let all = mesh.positions.iter().map(|p| f64::from(p[k]));
            all.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
        };
        let sides = [0, 1, 2].map(side);
        let [w, h] = [e.canonical.width, e.canonical.height].map(|s| s.round_ties_even().max(1.0));
        let [x, y, z] = sides.map(|(lo, hi)| hi - lo);
        let extent = (x * h / w).max(y).max(z).max(1e-6);
        let center = sides.map(|(lo, hi)| -(lo + hi) / 2.0);

        let [first, last] = e.visible.map(|f| f.clamp(0, frames as i64 - 1));
        let turns = |id: &str, prop: Prop, axis: usize| {
            let key = |n: i64| {
                let mut value = [0.0; 3];
                value[axis] = e.prop(prop, n as f64).to_radians();
                json!({"t": (n - first) as f64 * TICK, "value": value, "bezier": null})
            };
            json!({
                "kind": "keys", "id": format!("{id}_keys"), "target": id, "curve": "linear",
                "position": [], "scale": [], "opacity": [], "rotation": (first..=last).map(key).collect::<Vec<_>>(),
            })
        };
        let product = json!({
            "kind": "asset", "key": "model", "height": null, "parts": [], "solidify": false, "file_materials": true,
        });
        let group = |child: Value| json!({"kind": "group", "children": [child]});
        let spin = node("spin", [0.0; 3], group(node("product", center, product)));
        let ir = json!({
            "ir": 2, "id": "element", "nodes": [node("tilt", [0.0; 3], group(spin))],
            "camera": {
                "id": "cam", "target": "tilt", "azimuth": 0, "elevation": 0, "distance": null,
                "projection": {"kind": "orthographic", "height": extent / 0.9},
            },
            "constraints": [], "overlays": [], "markers": [],
            "motion": {"kind": "par", "clips": [turns("tilt", Prop::Rx, 0), turns("spin", Prop::Ry, 1)]},
            "look": {
                "lens": 0.085, "fstop": null, "motion": {"kind": "spring", "period": 0.5, "damping": 0.7},
                "lights": [{
                    "id": "key", "kind": {"kind": "sun", "angle": 0.0175}, "kelvin": 6500,
                    "azimuth": 2f64.atan2(4.0), "elevation": (3.0 / 29f64.sqrt()).asin(), "exposure": (0.8 * PI).log2(),
                }],
                "environment": {"sky": {"kind": "hdri", "key": "sky", "rotation": 0}, "exposure": 0, "visible": false},
                "grade": {
                    "exposure": 0, "contrast": 1, "saturation": 1, "white_balance": 6500, "bloom": 0,
                    "halation": 0, "vignette": 0, "grain": 0, "tonemap": "srgb",
                },
                "provenance": {"preset": "page", "axes": [], "reference": null, "take": null},
            },
            // Its size comes below: a box may be any shape, a scene of its own may not.
            "output": {"fps": 30, "resolution": [64, 64], "duration": (last - first + 1) as f64 * TICK, "shutter": 0},
        });
        let mut found = vec![];
        let told =
            |found: &[aes_ir::Diagnostic]| found.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ");
        let ir = aes_ir::Scene::from_value(ir).map_err(|found| wrong(&told(&found)))?;
        let mut scene = resolve(&ir, &assets, &mut found).ok_or_else(|| wrong(&told(&found)))?;
        let shrink = (LARGEST / w.max(h)).min(1.0);
        scene.scene.output.resolution = [w, h].map(|s| (s * shrink).round().max(1.0) as u32);
        Ok(Model { layer, scene, assets, start: first as f64, double_sided })
    }

    pub fn tracer<'a>(&'a self, gpu: &'a Gpu) -> io::Result<Tracer<'a>> {
        let mut tracer = Tracer::new(gpu, &self.scene, &self.assets).map_err(io::Error::other)?;
        tracer.matte_sky = true;
        // ponytail: a file with materials of both kinds shows all its backs; tell the tracer which
        // is which if one ever has an open part that should hide its own.
        tracer.hide_backs = !self.double_sided;
        Ok(tracer)
    }

    /// The model on the scene's frame `f`.
    pub fn at(&self, tracer: &Tracer, f: f64, samples: u32) -> io::Result<Arc<Picture>> {
        let traced = tracer.frame((f - self.start).max(0.0) * TICK, samples).map_err(io::Error::other)?;
        let shown = grade(&traced, &self.scene.scene.look.grade, 0);
        let mut picture = Pixmap::new(shown.size[0] as u16, shown.size[1] as u16);
        for (to, from) in picture.data_mut().iter_mut().zip(&shown.pixels) {
            let [r, g, b, a] = from.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
            // No color is brighter than its alpha.
            *to = PremulRgba8 { r: r.min(a), g: g.min(a), b: b.min(a), a };
        }
        Ok(Arc::new(Picture::new(picture)))
    }
}
