//! The post pass: deterministic vignette, seeded grain, 2D optical bloom, chromatic aberration,
//! and animated color grade drawn once over a finished frame.

use crate::scene::{Blend, Bloom, Post, Track};
use crate::vfx::{ColorAdjust, apply_bloom, apply_chromatic, apply_color_adjust, blend_channel};
use vello_cpu::Pixmap;

/// A grain canvas a tile of 256 pixels on a side, repeated over a half-resolution stage.
const TILE: usize = 256;
/// Most variants a scene can ask for.
const MAX_VARIANTS: u32 = 32;

/// Prepared grain tiles and post parameters. Built once when a stage opens.
pub(crate) struct PostPass {
    grain: Option<GrainPass>,
    vignette: f64,
    bloom: Option<Bloom>,
    chromatic_aberration: Option<Track>,
    invert: Option<Track>,
    contrast: Option<Track>,
    saturation: Option<Track>,
    brightness: Option<Track>,
}

struct GrainPass {
    tiles: Vec<Vec<u8>>,
    amount: f64,
    blend: Blend,
}

impl PostPass {
    pub(crate) fn new(post: &Post) -> PostPass {
        let grain = post.grain.as_ref().filter(|g| g.amount > 0.0).map(|g| GrainPass {
            tiles: tiles(g.seed, g.variants),
            amount: g.amount.clamp(0.0, 1.0),
            blend: g.blend.unwrap_or(Blend::Overlay),
        });
        let vignette = post.vignette.as_ref().map_or(0.0, |v| v.amount.clamp(0.0, 1.0));
        PostPass {
            grain,
            vignette,
            bloom: post.bloom.clone(),
            chromatic_aberration: post.chromatic_aberration.clone(),
            invert: post.invert.clone(),
            contrast: post.contrast.clone(),
            saturation: post.saturation.clone(),
            brightness: post.brightness.clone(),
        }
    }

    /// Applies bloom, chromatic aberration, color grade, vignette, and grain in order.
    pub(crate) fn apply(&self, pix: &mut Pixmap, f: f64) {
        if let Some(bloom) = &self.bloom {
            apply_bloom(pix, bloom);
        }
        if let Some(ca) = &self.chromatic_aberration {
            let amount = ca.at(f);
            if amount.abs() > 0.05 {
                apply_chromatic(pix, amount, 0.0, true);
            }
        }
        let adj = ColorAdjust {
            brightness: self.brightness.as_ref().map_or(1.0, |t| t.at(f)),
            saturate: self.saturation.as_ref().map_or(1.0, |t| t.at(f)),
            contrast: self.contrast.as_ref().map_or(1.0, |t| t.at(f)),
            invert: self.invert.as_ref().map_or(0.0, |t| t.at(f)),
            ..ColorAdjust::default()
        };
        if !adj.is_identity() {
            apply_color_adjust(pix, adj);
        }
        if self.vignette > 0.0 {
            paint_vignette(pix, self.vignette);
        }
        if let Some(grain) = &self.grain {
            paint_grain(pix, grain, f);
        }
    }
}

/// `variants` tiles of the seedable LCG noise sequence.
fn tiles(seed: u64, variants: u32) -> Vec<Vec<u8>> {
    let count = variants.clamp(1, MAX_VARIANTS) as usize;
    let mut out = Vec::with_capacity(count);
    let mut state = seed as f64;
    let mut rnd = || {
        state = (state * 1_103_515_245.0 + 12_345.0).trunc();
        let low = (state as u64 & 0xffff_ffff) as u32;
        state = f64::from(low & 0x7fff_ffff);
        state / 2_147_483_647.0
    };
    for _ in 0..count {
        let mut tile = vec![0u8; TILE * TILE];
        for pixel in &mut tile {
            *pixel = (rnd() * 255.0).round_ties_even().clamp(0.0, 255.0) as u8;
        }
        out.push(tile);
    }
    out
}

fn paint_vignette(pix: &mut Pixmap, amount: f64) {
    let (w, h) = (f64::from(pix.width()), f64::from(pix.height()));
    let (cx, cy) = (w / 2.0, h / 2.0);
    let rx = cx * std::f64::consts::SQRT_2;
    let ry = cy * std::f64::consts::SQRT_2;
    let across = usize::from(pix.width());
    for (i, p) in pix.data_mut().iter_mut().enumerate() {
        let x = (i % across) as f64 + 0.5 - cx;
        let y = (i / across) as f64 + 0.5 - cy;
        let r = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
        let alpha = amount * ((r - 0.55) / 0.45).clamp(0.0, 1.0);
        if alpha > 0.0 {
            let keep = 1.0 - alpha;
            p.r = (f64::from(p.r) * keep).round().clamp(0.0, 255.0) as u8;
            p.g = (f64::from(p.g) * keep).round().clamp(0.0, 255.0) as u8;
            p.b = (f64::from(p.b) * keep).round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn paint_grain(pix: &mut Pixmap, grain: &GrainPass, f: f64) {
    let tiles = &grain.tiles;
    let frame = f.round().max(0.0) as usize;
    let tile = &tiles[frame % tiles.len()];
    let (w, h) = (usize::from(pix.width()), usize::from(pix.height()));
    let (gw, gh) = ((w / 2).max(1), (h / 2).max(1));
    let across = w;
    let data = pix.data_mut();
    for y in 0..h {
        let sy = (y as f64 + 0.5) * gh as f64 / h as f64 - 0.5;
        let y0 = sy.floor() as i32;
        let fy = sy - sy.floor();
        for x in 0..w {
            let sx = (x as f64 + 0.5) * gw as f64 / w as f64 - 0.5;
            let x0 = sx.floor() as i32;
            let fx = sx - sx.floor();
            let top = mix(texel(tile, gw, gh, x0, y0), texel(tile, gw, gh, x0 + 1, y0), fx);
            let bottom = mix(texel(tile, gw, gh, x0, y0 + 1), texel(tile, gw, gh, x0 + 1, y0 + 1), fx);
            let source = mix(top, bottom, fy) / 255.0;
            let p = &mut data[y * across + x];
            let (r, g, b) = (p.r, p.g, p.b);
            let channel = |backdrop: u8| {
                let cb = f64::from(backdrop) / 255.0;
                let blended = blend_channel(grain.blend, cb, source);
                let out = cb + (blended - cb) * grain.amount;
                (out * 255.0).round().clamp(0.0, 255.0) as u8
            };
            *p = vello_cpu::color::PremulRgba8 { r: channel(r), g: channel(g), b: channel(b), a: p.a };
        }
    }
}

fn texel(tile: &[u8], gw: usize, gh: usize, x: i32, y: i32) -> f64 {
    let x = x.clamp(0, gw as i32 - 1) as usize % TILE;
    let y = y.clamp(0, gh as i32 - 1) as usize % TILE;
    f64::from(tile[y * TILE + x])
}

fn mix(a: f64, b: f64, u: f64) -> f64 {
    a + (b - a) * u
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grain_tiles_follow_the_lcg_sequence() {
        let tiles = tiles(1_234_567, 1);
        assert_eq!(&tiles[0][..6], &[241, 128, 143, 96, 152, 159]);
    }

    #[test]
    fn variants_clamp_and_grain_amount_zero_is_none() {
        assert_eq!(tiles(7, 0).len(), 1);
        assert_eq!(tiles(7, 99).len(), MAX_VARIANTS as usize);
        let post: Post = serde_json::from_value(serde_json::json!({
            "grain": {"amount": 0.0, "seed": 1234567, "variants": 6, "blend": "overlay"}
        }))
        .unwrap();
        assert!(PostPass::new(&post).grain.is_none());
    }
}
