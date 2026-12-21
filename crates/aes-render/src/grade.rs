//! The look's grade, in ACEScg, then AgX to display.

use aes_ir::{Grade, Tonemap};
use aes_media::Image;

pub(crate) type M3 = [[f64; 3]; 3];

const AP1_TO_XYZ: M3 = [
    [0.6624541811, 0.1340042065, 0.1561876870],
    [0.2722287168, 0.6740817658, 0.0536895174],
    [-0.0055746495, 0.0040607335, 1.0103391003],
];
const XYZ_TO_AP1: M3 = [
    [1.6410233797, -0.3248032942, -0.2364246952],
    [-0.6636628587, 1.6153315917, 0.0167563477],
    [0.0117218943, -0.0082844420, 0.9883948585],
];
const BRADFORD: M3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
const BRADFORD_INV: M3 =
    [[0.9869929, -0.1470543, 0.1599627], [0.4323053, 0.5183603, 0.0492912], [-0.0085287, 0.0400428, 0.9684867]];
const AP1_TO_REC709: M3 = [
    [1.7050509926, -0.6217921206, -0.0832588720],
    [-0.1302564175, 1.1408047366, -0.0105483191],
    [-0.0240033568, -0.1289689761, 1.1529723329],
];
/// ACEScg's white, (1, 1, 1).
const ACES_WHITE: [f64; 2] = [0.32168, 0.33767];
const LUMA: [f64; 3] = AP1_TO_XYZ[1];
const MID_GRAY: f64 = 0.18;

// AgX in Rec.709 (Sobotka's Blender config, with the polynomial sigmoid fit by bwrensch).
const AGX_INSET: M3 = [
    [0.842479062253094, 0.0784335999999992, 0.0792237451477643],
    [0.0423282422610123, 0.878468636469772, 0.0791661274605434],
    [0.0423756549057051, 0.0784336, 0.879142973793104],
];
const AGX_OUTSET: M3 = [
    [1.19687900512017, -0.0980208811401368, -0.0990297440797205],
    [-0.0528968517574562, 1.15190312990417, -0.0989611768448433],
    [-0.0529716355144438, -0.0980434501171241, 1.15107367264116],
];
const AGX_EV: [f64; 2] = [-12.47393, 4.026069];

pub(crate) fn mul(m: &M3, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn mat(a: &M3, b: &M3) -> M3 {
    [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

/// Chromaticity of a blackbody (Kim et al.'s fit of the Planckian locus, 1667–25000 K).
fn planck(kelvin: f64) -> [f64; 2] {
    let t = kelvin.clamp(1667.0, 25000.0);
    let (t1, t2, t3) = (1e3 / t, 1e6 / (t * t), 1e9 / (t * t * t));
    let x = if t <= 4000.0 {
        -0.2661239 * t3 - 0.2343589 * t2 + 0.8776956 * t1 + 0.179910
    } else {
        -3.0258469 * t3 + 2.1070379 * t2 + 0.2226347 * t1 + 0.240390
    };
    let (x2, x3) = (x * x, x * x * x);
    let y = if t <= 2222.0 {
        -1.1063814 * x3 - 1.34811020 * x2 + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x3 - 1.37418593 * x2 + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x3 - 5.87338670 * x2 + 3.75112997 * x - 0.37001483
    };
    [x, y]
}

fn xyz(xy: [f64; 2]) -> [f64; 3] {
    [xy[0] / xy[1], 1.0, (1.0 - xy[0] - xy[1]) / xy[1]]
}

/// Linear Rec.709 to ACEScg: `AP1_TO_REC709` inverted.
pub(crate) fn from_rec709() -> M3 {
    let m = &AP1_TO_REC709;
    let col = |k: usize| [m[0][k], m[1][k], m[2][k]];
    let (a, b, c) = (col(0), col(1), col(2));
    let rows = [aes_geom::cross(b, c), aes_geom::cross(c, a), aes_geom::cross(a, b)];
    let det = aes_geom::dot(a, rows[0]);
    rows.map(|r| r.map(|x| x / det))
}

/// A blackbody's color in ACEScg, at luminance 1: what a light of `kelvin` emits.
pub fn blackbody(kelvin: f64) -> [f64; 3] {
    mul(&XYZ_TO_AP1, xyz(planck(kelvin)))
}

/// Bradford adaptation in ACEScg from the white `from` to ACEScg's own.
fn adapt(from: [f64; 2]) -> M3 {
    let (src, dst) = (mul(&BRADFORD, xyz(from)), mul(&BRADFORD, xyz(ACES_WHITE)));
    let gain = [[dst[0] / src[0], 0.0, 0.0], [0.0, dst[1] / src[1], 0.0], [0.0, 0.0, dst[2] / src[2]]];
    mat(&XYZ_TO_AP1, &mat(&BRADFORD_INV, &mat(&gain, &mat(&BRADFORD, &AP1_TO_XYZ))))
}

/// Exposure, white balance, contrast and saturation, bloom and halation, vignette and
/// grain, then the AgX view transform; alpha passes through. `frame` reseeds the grain.
pub fn grade(image: &Image, grade: &Grade, frame: u64) -> Image {
    let [w, h] = image.size.map(|s| s as usize);
    let balance = adapt(planck(grade.white_balance)).map(|r| r.map(|c| c * grade.exposure.exp2()));
    let mut rgb: Vec<[f64; 3]> = image
        .pixels
        .iter()
        .map(|p| {
            let c = mul(&balance, [p[0], p[1], p[2]].map(f64::from));
            let c = c.map(|v| MID_GRAY * (v.max(0.0) / MID_GRAY).powf(grade.contrast));
            let l = luma(c);
            c.map(|v| l + (v - l) * grade.saturation)
        })
        .collect();
    let width = w as f64;
    if grade.bloom > 0.0 {
        let glow = blur(&rgb, w, h, 0.02 * width);
        for (c, g) in rgb.iter_mut().zip(glow) {
            *c = [0, 1, 2].map(|k| c[k] * (1.0 - grade.bloom) + g[k] * grade.bloom);
        }
    }
    if grade.halation > 0.0 {
        // Film's red-orange glow around highlights, from light above 1.
        let hot: Vec<[f64; 3]> = rgb.iter().map(|c| [(luma(*c) - 1.0).max(0.0); 3]).collect();
        let glow = blur(&hot, w, h, 0.006 * width);
        for (c, g) in rgb.iter_mut().zip(glow) {
            *c = [0, 1, 2].map(|k| c[k] + grade.halation * g[k] * [1.0, 0.3, 0.05][k]);
        }
    }
    let half = [w as f64 / 2.0, h as f64 / 2.0];
    let corner = (half[0] * half[0] + half[1] * half[1]).sqrt();
    let pixels = rgb
        .into_iter()
        .zip(&image.pixels)
        .enumerate()
        .map(|(i, (c, p))| {
            let (x, y) = ((i % w) as f64 + 0.5 - half[0], (i / w) as f64 + 0.5 - half[1]);
            let r2 = (x * x + y * y) / (corner * corner);
            let mut gain = 1.0 - grade.vignette * r2;
            if grade.grain > 0.0 {
                gain *= 1.0 + 2.0 * grade.grain * noise(frame, i as u64);
            }
            let out = agx(c.map(|v| v * gain), grade.tonemap);
            [out[0] as f32, out[1] as f32, out[2] as f32, p[3]]
        })
        .collect();
    Image { size: image.size, pixels }
}

pub(crate) fn luma(c: [f64; 3]) -> f64 {
    LUMA[0] * c[0] + LUMA[1] * c[1] + LUMA[2] * c[2]
}

/// Display-encoded Rec.709 from ACEScg.
fn agx(c: [f64; 3], look: Tonemap) -> [f64; 3] {
    let c = mul(&AGX_INSET, mul(&AP1_TO_REC709, c));
    let c = c.map(|v| {
        let x = (v.max(1e-10).log2().clamp(AGX_EV[0], AGX_EV[1]) - AGX_EV[0]) / (AGX_EV[1] - AGX_EV[0]);
        let (x2, x4) = (x * x, x * x * x * x);
        15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232
    });
    let c = match look {
        Tonemap::Agx => c,
        Tonemap::AgxPunchy => {
            let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            c.map(|v| l + 1.4 * (v.max(0.0).powf(1.35) - l))
        }
    };
    mul(&AGX_OUTSET, c).map(|v| v.clamp(0.0, 1.0))
}

/// Uniform in [-1, 1], from the frame and pixel (splitmix64).
fn noise(frame: u64, pixel: u64) -> f64 {
    let mut z = frame.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ pixel.wrapping_add(0xD1B5_4A32_D192_ED03);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// Gaussian of `sigma` pixels, as three box passes each way, edges clamped.
fn blur(src: &[[f64; 3]], w: usize, h: usize, sigma: f64) -> Vec<[f64; 3]> {
    let radius = (((12.0 * sigma * sigma / 3.0 + 1.0).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
    let mut a = src.to_vec();
    for _ in 0..3 {
        a = boxes(&a, w, h, radius, 1, w);
        a = boxes(&a, h, w, radius, w, 1);
    }
    a
}

/// A running-sum box of `2r + 1` along lines of `n` samples `step` apart, lines `next` apart.
fn boxes(src: &[[f64; 3]], n: usize, lines: usize, r: usize, step: usize, next: usize) -> Vec<[f64; 3]> {
    let mut out = vec![[0.0; 3]; src.len()];
    let k = 1.0 / (2 * r + 1) as f64;
    for line in 0..lines {
        let at = |i: isize| src[line * next + (i.clamp(0, n as isize - 1) as usize) * step];
        let mut sum = [0.0; 3];
        for i in -(r as isize)..=(r as isize) {
            sum = [0, 1, 2].map(|c| sum[c] + at(i)[c]);
        }
        for i in 0..n {
            out[line * next + i * step] = sum.map(|s| s * k);
            let (add, drop) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
            sum = [0, 1, 2].map(|c| sum[c] + add[c] - drop[c]);
        }
    }
    out
}
