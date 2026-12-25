//! The look's grade, in ACEScg, then the view transform to display.

use aes_ir::{AP1_LUMA, Grade, NEUTRAL_KELVIN, Tonemap};
use aes_media::{Image, straight};

type M3 = [[f64; 3]; 3];

const AP1_TO_XYZ: M3 =
    [[0.6624541811, 0.1340042065, 0.1561876870], AP1_LUMA, [-0.0055746495, 0.0040607335, 1.0103391003]];
const XYZ_TO_AP1: M3 = [
    [1.6410233797, -0.3248032942, -0.2364246952],
    [-0.6636628587, 1.6153315917, 0.0167563477],
    [0.0117218943, -0.0082844420, 0.9883948585],
];
const BRADFORD: M3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
const BRADFORD_INV: M3 =
    [[0.9869929, -0.1470543, 0.1599627], [0.4323053, 0.5183603, 0.0492912], [-0.0085287, 0.0400428, 0.9684867]];
/// ACEScg's white, (1, 1, 1).
const ACES_WHITE: [f64; 2] = [0.32168, 0.33767];
const MID_GRAY: f64 = 0.18;

// AgX as Blender 4.2 shows it (Troy Sobotka's, in Eary Chow's version), in Rec.2020. Blender
// keeps it as a table; this is what the table was made from.
const REC709_TO_REC2020: M3 = [
    [0.6274038959, 0.3292830384, 0.0433130657],
    [0.0690972894, 0.9195403951, 0.0113623156],
    [0.0163914389, 0.0880133079, 0.8955952532],
];
const REC2020_TO_REC709: M3 = [
    [1.6604910021, -0.5876411388, -0.0728498633],
    [-0.1245504745, 1.1328998971, -0.0083494226],
    [-0.0181507634, -0.1005788980, 1.1187296614],
];
const LUMA_REC709: [f64; 3] = [0.2126390059, 0.7151686788, 0.0721923154];
const LUMA_REC2020: [f64; 3] = [0.2627002120, 0.6779980715, 0.0593017165];
const AGX_INSET: M3 = [
    [0.8566271533160, 0.0951212405382, 0.0482516061459],
    [0.1373189729298, 0.7612419906026, 0.1014390364676],
    [0.1118982129999, 0.0767994186032, 0.8113023683969],
];
const AGX_INSET_INV: M3 = [
    [1.1974410768877, -0.1442615126980, -0.0531795641897],
    [-0.1964746263213, 1.3540951314697, -0.1576205051484],
    [-0.1465574171066, -0.1082840587885, 1.2548414758951],
];
const AGX_OUTSET: M3 = [
    [1.1271005818144, -0.1106066430966, -0.0164939387178],
    [-0.1413297634984, 1.1578237022163, -0.0164939387178],
    [-0.1413297634984, -0.1106066430966, 1.2519364065950],
];
/// Stops around middle gray that the curve covers.
const AGX_EV: [f64; 2] = [-10.0, 6.5];
/// How much a color keeps of its own hue, which the curve on each channel turns.
const AGX_HUE: f64 = 0.6;
/// Blender's Punchy look on AgX's 25-stop log encoding, sampled evenly from 0 to 1.
const PUNCHY: [f64; 33] = [
    0.07489, 0.07681, 0.07874, 0.08067, 0.08355, 0.09014, 0.10284, 0.12519, 0.16217, 0.21258, 0.26094, 0.30376,
    0.34136, 0.37421, 0.40573, 0.43745, 0.46938, 0.50147, 0.53374, 0.56619, 0.59878, 0.63152, 0.66440, 0.69742,
    0.73057, 0.76385, 0.79726, 0.83078, 0.86442, 0.89816, 0.93200, 0.96594, 1.0,
];
/// log2 of where that encoding starts, Filmic's too.
const PUNCHY_LOW: f64 = -12.47393;
/// Filmic: how far toward white, as log2 of the share, a color goes by its brightest channel on
/// that encoding, from step 42 of 64.
const FILMIC_WHITEN: [f64; 14] =
    [-11.63, -10.36, -9.5, -8.8, -8.2, -7.64, -7.13, -6.63, -6.16, -5.69, -5.24, -4.79, -4.34, -3.9];
/// Its curve, over the part of the encoding below `FILMIC_WHITE`, sampled evenly.
const FILMIC: [f64; 33] = [
    0.0, 0.0020, 0.0045, 0.0077, 0.0118, 0.0170, 0.0237, 0.0321, 0.0428, 0.0562, 0.0730, 0.0938, 0.1194, 0.1506,
    0.1880, 0.2322, 0.2833, 0.3411, 0.4047, 0.4727, 0.5424, 0.6117, 0.6787, 0.7411, 0.7973, 0.8462, 0.8874, 0.9211,
    0.9477, 0.9681, 0.9830, 0.9934, 1.0,
];
const FILMIC_WHITE: f64 = 0.66;

fn mul(m: &M3, v: [f64; 3]) -> [f64; 3] {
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

/// A blackbody's color in ACEScg, at luminance 1: what a light of `kelvin` emits. Seen by an eye
/// used to `NEUTRAL_KELVIN`, whose light is ACEScg's own white, (1, 1, 1).
pub fn blackbody(kelvin: f64) -> [f64; 3] {
    let neutral = adapt(xyz(planck(NEUTRAL_KELVIN)));
    let c = mul(&neutral, mul(&XYZ_TO_AP1, xyz(planck(kelvin))));
    let l = luma(c);
    c.map(|v| v / l)
}

/// Bradford adaptation in ACEScg from the white `from`, in XYZ, to ACEScg's own.
fn adapt(from: [f64; 3]) -> M3 {
    let (src, dst) = (mul(&BRADFORD, from), mul(&BRADFORD, xyz(ACES_WHITE)));
    let gain = [[dst[0] / src[0], 0.0, 0.0], [0.0, dst[1] / src[1], 0.0], [0.0, 0.0, dst[2] / src[2]]];
    mat(&XYZ_TO_AP1, &mat(&BRADFORD_INV, &mat(&gain, &mat(&BRADFORD, &AP1_TO_XYZ))))
}

/// Exposure, white balance, contrast and saturation, bloom and halation, vignette and
/// grain, then the view transform. Each step sees a pixel's color undimmed by its alpha, which
/// passes through. `frame` reseeds the grain.
// ponytail: glow past a silhouette on a transparent ground has no alpha to show with and is
// lost; raise alpha by the glow's share if a transparent shot needs its halo.
pub fn grade(image: &Image, grade: &Grade, frame: u64) -> Image {
    let [w, h] = image.size.map(|s| s as usize);
    let white = mul(&AP1_TO_XYZ, blackbody(grade.white_balance));
    let balance = adapt(white).map(|r| r.map(|c| c * grade.exposure.exp2()));
    let mut rgb = by_row(w, h, |y, row: &mut [[f64; 3]]| {
        for (c, p) in row.iter_mut().zip(&image.pixels[y * w..]) {
            let [r, g, b, a] = straight(*p).map(f64::from);
            let v = mul(&balance, [r, g, b]);
            let v = v.map(|v| MID_GRAY * (v.max(0.0) / MID_GRAY).powf(grade.contrast));
            let l = luma(v);
            *c = v.map(|v| (l + (v - l) * grade.saturation) * a);
        }
    });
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
    let pixels = by_row(w, h, |y, row: &mut [[f32; 4]]| {
        for (x, out) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let (dx, dy) = (x as f64 + 0.5 - half[0], y as f64 + 0.5 - half[1]);
            let r2 = (dx * dx + dy * dy) / (corner * corner);
            let mut gain = 1.0 - grade.vignette * r2;
            if grade.grain > 0.0 {
                gain *= 1.0 + 2.0 * grade.grain * noise(frame, i as u64);
            }
            let alpha = image.pixels[i][3];
            let a = f64::from(alpha);
            let c = if a > 0.0 { view(rgb[i].map(|v| v * gain / a), grade.tonemap) } else { [0.0; 3] };
            *out = [(c[0] * a) as f32, (c[1] * a) as f32, (c[2] * a) as f32, alpha];
        }
    });
    Image { size: image.size, pixels }
}

pub(crate) fn luma(c: [f64; 3]) -> f64 {
    (0..3).map(|k| AP1_LUMA[k] * c[k]).sum()
}

/// Display-encoded Rec.709 from ACEScg.
fn view(c: [f64; 3], tonemap: Tonemap) -> [f64; 3] {
    let c = mul(&aes_ir::AP1_TO_REC709, c);
    let encode = |v: f64| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    if tonemap == Tonemap::Srgb {
        return c.map(|v| encode(v.clamp(0.0, 1.0)));
    }
    if tonemap == Tonemap::Filmic {
        return filmic(c);
    }
    let mut c = mul(&AGX_INSET, lifted(mul(&REC709_TO_REC2020, c), LUMA_REC2020));
    if tonemap == Tonemap::AgxPunchy {
        let darker =
            c.map(|v| (sampled(&PUNCHY, (v.max(1e-10).log2() - PUNCHY_LOW) / 25.0) * 25.0 + PUNCHY_LOW).exp2());
        c = mul(&AGX_INSET, lifted(mul(&AGX_INSET_INV, darker), LUMA_REC2020));
    }
    let own = hsv(c)[0];
    let [hue, saturation, value] = hsv(c.map(|v| {
        let stops = (v.max(1e-10) / MID_GRAY).log2();
        sigmoid(((stops - AGX_EV[0]) / (AGX_EV[1] - AGX_EV[0])).clamp(0.0, 1.0)).clamp(0.0, 1.0).powf(2.4)
    }));
    let toward = (own - hue + 0.5).rem_euclid(1.0) - 0.5;
    let c = lifted(mul(&AGX_OUTSET, from_hsv([hue + toward * AGX_HUE, saturation, value])), LUMA_REC2020);
    lifted(mul(&REC2020_TO_REC709, c), LUMA_REC709).map(|v| encode(v.clamp(0.0, 1.0)))
}

/// `table` over 0 to 1, straight between its steps.
fn sampled(table: &[f64; 33], x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0) * 32.0;
    let i = (x as usize).min(31);
    table[i] + (table[i + 1] - table[i]) * (x - i as f64)
}

/// Blender's Filmic, from linear Rec.709 to its display: colors go toward white as they get
/// brighter, then one curve for every channel. Mixes in the encoding, as Blender's table does.
fn filmic(c: [f64; 3]) -> [f64; 3] {
    let coded = |v: f64| (v.max(1e-10).log2() - PUNCHY_LOW) / 25.0;
    let c = c.map(|v| (coded(v).clamp(0.0, 1.0) * 25.0 + PUNCHY_LOW).exp2());
    let top = c.into_iter().fold(0.0, f64::max);
    let step = coded(top) * 64.0;
    let share = |i: usize| match i.checked_sub(42) {
        None => 0.0,
        Some(i) => FILMIC_WHITEN.get(i).map_or(1.0, |s| s.exp2()),
    };
    let (i, part) = (step as usize, step.fract());
    c.map(|v| {
        let [low, high] = [i, i + 1].map(|i| coded(v + (top - v) * share(i)));
        sampled(&FILMIC, (low + (high - low) * part) / FILMIC_WHITE)
    })
}

/// AgX's curve, from its log encoding to a 2.4 power one, steepest at middle gray.
fn sigmoid(x: f64) -> f64 {
    const SLOPE: f64 = 2.4;
    const POWER: f64 = 1.5;
    let (x0, y0) = (-AGX_EV[0] / (AGX_EV[1] - AGX_EV[0]), MID_GRAY.powf(1.0 / 2.4));
    let (run, rise) = if x < x0 { (x0, y0) } else { (1.0 - x0, 1.0 - y0) };
    let reach = ((SLOPE * run).powf(-POWER) * ((SLOPE * run / rise).powf(POWER) - 1.0)).powf(-1.0 / POWER);
    let t = SLOPE * (x - x0) / reach;
    y0 + reach * t / (1.0 + t.abs().powf(POWER)).powf(1.0 / POWER)
}

/// A color with its negative parts raised to 0, and no brighter for it.
fn lifted(c: [f64; 3], luma: [f64; 3]) -> [f64; 3] {
    let low = c.iter().copied().fold(0.0, f64::min);
    if low == 0.0 {
        return c;
    }
    // Its luminance, and how much its opponent falls short of its own peak.
    let weight = |c: [f64; 3]| {
        let top = c.iter().copied().fold(f64::MIN, f64::max);
        let across = c.map(|v| top - v);
        let dot = |v: [f64; 3]| (0..3).map(|k| v[k] * luma[k]).sum::<f64>();
        across.iter().copied().fold(0.0, f64::max) - dot(across) + dot(c)
    };
    let up = c.map(|v| v - low);
    let (was, now) = (weight(c), weight(up));
    if now > was { up.map(|v| v * (was / now).max(0.0)) } else { up }
}

/// Hue in turns, saturation and value.
fn hsv([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (top, low) = (r.max(g).max(b), r.min(g).min(b));
    let d = top - low;
    let hue = match top {
        _ if d <= 0.0 => 0.0,
        _ if top == r => ((g - b) / d).rem_euclid(6.0),
        _ if top == g => (b - r) / d + 2.0,
        _ => (r - g) / d + 4.0,
    };
    [hue / 6.0, if top > 0.0 { d / top } else { 0.0 }, top]
}

fn from_hsv([h, s, v]: [f64; 3]) -> [f64; 3] {
    [5.0, 3.0, 1.0].map(|n| {
        let k: f64 = (n + h * 6.0).rem_euclid(6.0);
        v * (1.0 - s * k.min(4.0 - k).clamp(0.0, 1.0))
    })
}

/// Uniform in [-1, 1], from the frame and pixel (splitmix64).
fn noise(frame: u64, pixel: u64) -> f64 {
    let mut z = frame.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ pixel.wrapping_add(0xD1B5_4A32_D192_ED03);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// `h` rows of `w`, each written by `fill` from its number, on every core.
fn by_row<T: Copy + Default + Send>(w: usize, h: usize, fill: impl Fn(usize, &mut [T]) + Sync) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    let band = h.div_ceil(std::thread::available_parallelism().map_or(1, |n| n.get())).max(1);
    std::thread::scope(|s| {
        for (k, rows) in out.chunks_mut(w * band).enumerate() {
            let fill = &fill;
            s.spawn(move || rows.chunks_mut(w).enumerate().for_each(|(y, row)| fill(k * band + y, row)));
        }
    });
    out
}

/// Gaussian of `sigma` pixels, as three box passes each way, edges clamped.
fn blur(src: &[[f64; 3]], w: usize, h: usize, sigma: f64) -> Vec<[f64; 3]> {
    let radius = (((12.0 * sigma * sigma / 3.0 + 1.0).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
    let mut a = src.to_vec();
    for (w, h) in [(w, h), (h, w)] {
        for _ in 0..3 {
            a = boxes(&a, w, h, radius);
        }
        // Columns become rows, so that each way runs along memory.
        a = by_row(h, w, |x, row| row.iter_mut().enumerate().for_each(|(y, c)| *c = a[y * w + x]));
    }
    a
}

/// A running-sum box of `2r + 1` along each row.
fn boxes(src: &[[f64; 3]], w: usize, h: usize, r: usize) -> Vec<[f64; 3]> {
    let k = 1.0 / (2 * r + 1) as f64;
    by_row(w, h, |y, row| {
        let line = &src[y * w..(y + 1) * w];
        let at = |i: isize| line[i.clamp(0, w as isize - 1) as usize];
        let mut sum = [0.0; 3];
        for i in -(r as isize)..=(r as isize) {
            sum = [0, 1, 2].map(|c| sum[c] + at(i)[c]);
        }
        for (i, out) in row.iter_mut().enumerate() {
            *out = sum.map(|s| s * k);
            let (add, drop) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
            sum = [0, 1, 2].map(|c| sum[c] + add[c] - drop[c]);
        }
    })
}
