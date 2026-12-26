//! 3D elements: both Keepframe v1/v2 single GLB models (`canonical.model`) AND `/3` full
//! embedded `aes-ir::Scene` layers (`element.scene_3d`) with custom lighting, OpenPBR materials,
//! AgX/sRGB grading, motion blur, alpha, shadow catcher, Z-depth split, and dynamic 2D `CompScene`
//! live textures bound onto 3D mesh UVs.

use crate::draw::{Pen, Stage};
use crate::fonts::Fonts;
use crate::picture::{Picture, inside};
use crate::scene::{Element, LiveTexture, Prop};
use crate::video::Pictures;
use aes_assets::{Imported, Kind, Registry};
use aes_render::{Gpu, Tracer, grade};
use aes_scene::{Resolved, resolve};
use serde_json::{Value, json};
use std::f64::consts::PI;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;

/// A live 2D composition texture rendered per frame and injected into the 3D asset registry.
pub(crate) struct LiveTexStage {
    pub key: String,
    pub stage: Box<Stage>,
}

/// A 3D layer backed either by a Keepframe single GLB or a full `aes-ir::Scene`.
pub(crate) struct Model {
    /// The element's place in the scene.
    pub layer: usize,
    scene: Resolved,
    assets: Registry,
    /// The first frame it shows on.
    start: f64,
    /// Seconds per comp frame (`TICK` for legacy GLB, `1/fps` for embedded `scene_3d`).
    dt: f64,
    time_offset: f64,
    double_sided: bool,
    matte_sky: bool,
    /// Whether this model is a full embedded `aes-ir::Scene` (changes every frame, not only rx/ry).
    pub full_scene: bool,
    pub shadow_catcher: bool,
    pub live_textures: Vec<LiveTexStage>,
    /// Raw scene IR kept when `live_textures` require re-creating the tracer per frame.
    raw_ir: Option<aes_ir::Scene>,
}

/// What a frame of a legacy GLB lasts in the model's own, in seconds.
const TICK: f64 = 0.001;
/// The longest side a model is traced at.
const LARGEST: f64 = 4096.0;

/// The page's `HemisphereLight(0xffffff, 0x444444, 1.2)`, as the sky that lights matte surfaces
/// the same.
fn sky() -> Vec<u8> {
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

fn encode_pixmap_png(pix: &Pixmap) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(pix.data().len() * 4);
    for p in pix.data() {
        if p.a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let a = f32::from(p.a) / 255.0;
            rgba.push(((f32::from(p.r) / a).round().clamp(0.0, 255.0)) as u8);
            rgba.push(((f32::from(p.g) / a).round().clamp(0.0, 255.0)) as u8);
            rgba.push(((f32::from(p.b) / a).round().clamp(0.0, 255.0)) as u8);
            rgba.push(p.a);
        }
    }
    let mut out = vec![];
    let mut enc = png::Encoder::new(&mut out, u32::from(pix.width()), u32::from(pix.height()));
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut w) = enc.write_header() {
        let _ = w.write_image_data(&rgba);
    }
    out
}

impl Model {
    /// Legacy Keepframe v1/v2 single GLB model.
    pub fn open(layer: usize, e: &Element, path: &str, dir: &Path, frames: u64) -> Result<Model, String> {
        let wrong = |e: &dyn std::fmt::Display| format!("{path}: {e}");
        let file = std::fs::read(inside(dir, path)?).map_err(|e| wrong(&e))?;
        let assets = Registry::held([("model", Kind::Mesh, file), ("sky", Kind::Hdri, sky())]);
        let Imported { mesh, double_sided, .. } = assets.mesh("model").map_err(|e| wrong(&e))?;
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
            "output": {"fps": 30, "resolution": [64, 64], "duration": (last - first + 1) as f64 * TICK, "shutter": 0},
        });
        let mut found = vec![];
        let told =
            |found: &[aes_ir::Diagnostic]| found.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ");
        let ir = aes_ir::Scene::from_value(ir).map_err(|found| wrong(&told(&found)))?;
        let mut scene = resolve(&ir, &assets, &mut found).ok_or_else(|| wrong(&told(&found)))?;
        let shrink = (LARGEST / w.max(h)).min(1.0);
        scene.scene.output.resolution = [w, h].map(|s| (s * shrink).round().max(1.0) as u32);
        Ok(Model {
            layer,
            scene,
            assets,
            start: first as f64,
            dt: TICK,
            time_offset: 0.0,
            double_sided,
            matte_sky: true,
            full_scene: false,
            shadow_catcher: false,
            live_textures: vec![],
            raw_ir: None,
        })
    }

    /// `/3` Full embedded `aes-ir::Scene` layer with optional dynamic 2D `live_textures`.
    #[allow(clippy::too_many_arguments)]
    pub fn open_scene3d(
        layer: usize,
        e: &Element,
        ir: &aes_ir::Scene,
        dir: &Path,
        fps: f64,
        live: &[LiveTexture],
        fonts: &Fonts,
        asset_roots: &[PathBuf],
    ) -> Result<Model, String> {
        let mut live_stages = vec![];
        let mut held: Vec<(String, Kind, Vec<u8>)> = vec![];
        for lt in live {
            if let Some(sub_comp) = &lt.comp {
                let mut diags = vec![];
                let stage = Stage::open_with_assets((**sub_comp).clone(), dir, fonts.clone(), asset_roots, &mut diags)
                    .ok_or_else(|| format!("live texture `{}` failed to open: {diags:?}", lt.key))?;
                let mut pen = Pen::new(&stage);
                let initial = stage.draw(&mut pen, &Pictures::default(), 0.0);
                held.push((lt.key.clone(), Kind::Image, encode_pixmap_png(&initial)));
                live_stages.push(LiveTexStage { key: lt.key.clone(), stage: Box::new(stage) });
            }
        }
        let base_assets = {
            let mut roots = Vec::new();
            let local_assets = dir.join("assets");
            if local_assets.is_dir() {
                roots.push(local_assets);
            }
            for root in asset_roots {
                if !roots.contains(root) {
                    roots.push(root.clone());
                }
            }
            if roots.is_empty() {
                Registry::held([])
            } else {
                Registry::layered(&roots).unwrap_or_else(|_| Registry::held([]))
            }
        };
        let assets = if held.is_empty() {
            base_assets
        } else {
            base_assets.with_held(held.iter().map(|(k, kind, b)| (k.as_str(), *kind, b.clone())))
        };
        let mut found = vec![];
        let told =
            |found: &[aes_ir::Diagnostic]| found.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ");
        let mut scene = resolve(ir, &assets, &mut found).ok_or_else(|| told(&found))?;
        let [w, h] = [e.canonical.width, e.canonical.height].map(|s| s.round_ties_even().max(1.0));
        let shrink = (LARGEST / w.max(h)).min(1.0);
        scene.scene.output.resolution = [w, h].map(|s| (s * shrink).round().max(1.0) as u32);
        Ok(Model {
            layer,
            scene,
            assets,
            start: e.visible[0] as f64,
            dt: 1.0 / fps.max(1.0),
            time_offset: e.scene_3d_time_offset,
            double_sided: true,
            matte_sky: false,
            full_scene: true,
            shadow_catcher: e.shadow_catcher,
            live_textures: live_stages,
            raw_ir: (!live.is_empty()).then(|| ir.clone()),
        })
    }

    pub fn tracer<'a>(&'a self, gpu: &'a Gpu) -> io::Result<Tracer<'a>> {
        let mut tracer = Tracer::new(gpu, &self.scene, &self.assets).map_err(io::Error::other)?;
        tracer.matte_sky = self.matte_sky;
        tracer.hide_backs = !self.double_sided;
        Ok(tracer)
    }

    /// Traces frame `f`, re-binding live 2D comp textures onto 3D UVs when present.
    pub fn at_with_gpu(&self, gpu: &Gpu, tracer: &Tracer, f: f64, samples: u32) -> io::Result<Arc<Picture>> {
        let t = ((f - self.start).max(0.0) * self.dt + self.time_offset).max(0.0);
        let traced = if !self.live_textures.is_empty()
            && let Some(raw_ir) = &self.raw_ir
        {
            let mut held: Vec<(String, Kind, Vec<u8>)> = vec![];
            for lt in &self.live_textures {
                let mut pen = Pen::new(&lt.stage);
                let sub_f = (f - self.start).clamp(0.0, (lt.stage.scene().frames.saturating_sub(1)) as f64);
                let pix = lt.stage.draw(&mut pen, &Pictures::default(), sub_f);
                held.push((lt.key.clone(), Kind::Image, encode_pixmap_png(&pix)));
            }
            let frame_assets = self.assets.with_held(held.iter().map(|(k, kind, b)| (k.as_str(), *kind, b.clone())));
            let mut found = vec![];
            let mut resolved = resolve(raw_ir, &frame_assets, &mut found)
                .ok_or_else(|| io::Error::other(format!("live 3d resolve failed: {found:?}")))?;
            resolved.scene.output.resolution = self.scene.scene.output.resolution;
            let frame_tracer = Tracer::new(gpu, &resolved, &frame_assets).map_err(io::Error::other)?;
            frame_tracer.frame(t, samples).map_err(io::Error::other)?
        } else {
            tracer.frame(t, samples).map_err(io::Error::other)?
        };
        let shown = grade(&traced, &self.scene.grade_at(t), f.round().max(0.0) as u64);
        let mut picture = Pixmap::new(shown.size[0] as u16, shown.size[1] as u16);
        for (to, from) in picture.data_mut().iter_mut().zip(&shown.pixels) {
            let [r, g, b, a] = from.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
            if self.shadow_catcher && a == 255 {
                let luma = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0;
                let max_ch = r.max(g).max(b);
                let min_ch = r.min(g).min(b);
                if max_ch.saturating_sub(min_ch) <= 8 && luma > 0.35 {
                    let shadow_a = ((1.0 - luma) * 255.0).round().clamp(0.0, 255.0) as u8;
                    *to = PremulRgba8 { r: 0, g: 0, b: 0, a: shadow_a };
                    continue;
                }
            }
            *to = PremulRgba8 { r: r.min(a), g: g.min(a), b: b.min(a), a };
        }
        Ok(Arc::new(Picture::new(picture)))
    }
}
