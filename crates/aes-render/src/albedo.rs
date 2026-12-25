//! How much light each microfacet lobe sends back, tabulated: what `trace.wgsl` divides by so
//! that a rough surface loses none (Turquin 2019, "Practical multiple scattering compensation
//! for microfacet models") and what lies under a layer gets only what the layer lets through.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Entries a side of the tables over angle and roughness, and of those over an IOR too.
pub const FINE: usize = 32;
pub const COARSE: usize = 16;

/// In `trace.wgsl`'s order: GGX with no Fresnel, the fuzz, a dielectric's reflection, and a
/// glass's reflection and transmission together. The angle runs fastest, by its cosine's
/// square root, then the roughness, then `(ior - 1) / (ior + 1)`: 0 to 1/2, for glass -1/2 to
/// 1/2.
pub fn tables() -> &'static [f32] {
    static TABLES: OnceLock<Vec<f32>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut out = vec![];
        let mut table = |n: usize, slices: usize, of: &dyn Fn([f64; 3], f64, f64) -> f64| {
            for k in 0..slices {
                for r in 0..n {
                    for m in 0..n {
                        let at = |i: usize, n: usize| i as f64 / (n - 1).max(1) as f64;
                        let mu = at(m, n).powi(2).max(1e-4);
                        let v = [(1.0 - mu * mu).sqrt(), 0.0, mu];
                        out.push(of(v, at(r, n), at(k, slices)) as f32);
                    }
                }
            }
        };
        let ior = |s: f64| (1.0 + s) / (1.0 - s);
        table(FINE, 1, &|v, r, _| reflected(v, alpha(r), |_| 1.0));
        table(FINE, 1, &|v, r, _| sheen(v, r));
        table(COARSE, COARSE, &|v, r, k| reflected(v, alpha(r), |c| fresnel(c, ior(k / 2.0))));
        table(COARSE, COARSE, &|v, r, k| glass(v, alpha(r), ior(k - 0.5)));
        out
    })
}

fn alpha(roughness: f64) -> f64 {
    (roughness * roughness).max(1e-3)
}

/// The mean over a Hammersley set of points in the unit square.
fn over(f: impl Fn(f64, f64) -> f64) -> f64 {
    const N: u32 = 256;
    (0..N).map(|i| f((f64::from(i) + 0.5) / f64::from(N), f64::from(i.reverse_bits()) / 2f64.powi(32))).sum::<f64>()
        / f64::from(N)
}

fn lambda(z: f64, a: f64) -> f64 {
    let t = a * a * (1.0 - z * z) / (z * z).max(1e-12);
    0.5 * ((1.0 + t).sqrt() - 1.0)
}

/// `ggx_sample` in the shader.
fn facet(v: [f64; 3], a: f64, u: f64, w: f64) -> [f64; 3] {
    let l = (a * a * v[0] * v[0] + v[2] * v[2]).sqrt();
    let vh = [a * v[0] / l, 0.0, v[2] / l];
    let t2 = [-vh[2], 0.0, vh[0]];
    let (r, phi) = (u.sqrt(), 2.0 * PI * w);
    let p1 = r * phi.cos();
    let s = 0.5 * (1.0 + vh[2]);
    let p2 = (1.0 - s) * (1.0 - p1 * p1).max(0.0).sqrt() + s * r * phi.sin();
    let k = (1.0 - p1 * p1 - p2 * p2).max(0.0).sqrt();
    let n = [a * (p2 * t2[0] + k * vh[0]), a * p1, (p2 * t2[2] + k * vh[2]).max(1e-6)];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    n.map(|c| c / l)
}

fn fresnel(cos: f64, eta: f64) -> f64 {
    let g2 = eta * eta - 1.0 + cos * cos;
    if g2 < 0.0 {
        return 1.0;
    }
    let g = g2.sqrt();
    let a = (g - cos) / (g + cos);
    let b = (cos * (g + cos) - 1.0) / (cos * (g - cos) + 1.0);
    0.5 * a * a * (1.0 + b * b)
}

/// What a lobe with Fresnel term `f` reflects of light toward `v`.
fn reflected(v: [f64; 3], a: f64, f: impl Fn(f64) -> f64) -> f64 {
    let lv = lambda(v[2], a);
    over(|u, w| {
        let h = facet(v, a, u, w);
        let c = v[0] * h[0] + v[2] * h[2];
        let z = 2.0 * c * h[2] - v[2];
        if z <= 0.0 { 0.0 } else { f(c) * (1.0 + lv) / (1.0 + lv + lambda(z, a)) }
    })
}

fn glass(v: [f64; 3], a: f64, eta: f64) -> f64 {
    let lv = lambda(v[2], a);
    let g = |z: f64| (1.0 + lv) / (1.0 + lv + lambda(z, a));
    over(|u, w| {
        let h = facet(v, a, u, w);
        let c = v[0] * h[0] + v[2] * h[2];
        let f = fresnel(c, eta);
        let up = 2.0 * c * h[2] - v[2];
        // Snell through the facet: cos² of the refracted angle.
        let k = 1.0 - (1.0 - c * c) / (eta * eta);
        let down = if k > 0.0 { (c / eta - k.sqrt()) * h[2] - v[2] / eta } else { 1.0 };
        (if up > 0.0 { f * g(up) } else { 0.0 }) + if down < 0.0 { (1.0 - f) * g(down) } else { 0.0 }
    })
}

/// `charlie` in the shader with its visibility term.
fn sheen(v: [f64; 3], r: f64) -> f64 {
    let inv = 1.0 / (r * r).max(1e-3);
    over(|u, w| {
        let (s, phi) = (u.sqrt(), 2.0 * PI * w);
        let l = [s * phi.cos(), s * phi.sin(), (1.0 - u).sqrt()];
        let h = [l[0] + v[0], l[1], l[2] + v[2]];
        let nh = h[2] / (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
        let d = (2.0 + inv) * (1.0 - nh * nh).max(1e-6).powf(0.5 * inv) / (2.0 * PI);
        // The cosine cancels against the sampling, and leaves pi.
        PI * d / (4.0 * (l[2] + v[2] - l[2] * v[2]))
    })
}
