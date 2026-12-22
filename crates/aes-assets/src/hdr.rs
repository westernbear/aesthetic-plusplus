//! Radiance RGBE (.hdr) images, the format Poly Haven ships.

use std::io;

/// Width, height and linear RGB rows from the top.
pub struct Hdr {
    pub size: [usize; 2],
    pub pixels: Vec<[f32; 3]>,
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a Radiance HDR: {why}"))
}

/// The largest image read: 16k by 8k.
const MAX_PIXELS: usize = 16384 * 8192;

pub(crate) fn decode(bytes: &[u8]) -> io::Result<Hdr> {
    let mut at = 0;
    let mut line = || -> io::Result<&[u8]> {
        let end = bytes[at..].iter().position(|b| *b == b'\n').ok_or_else(|| bad("header ends early"))?;
        let l = &bytes[at..at + end];
        at += end + 1;
        Ok(l)
    };
    if !line()?.starts_with(b"#?") {
        return Err(bad("no #? signature"));
    }
    while !line()?.is_empty() {}
    let res = String::from_utf8_lossy(line()?).into_owned();
    let words: Vec<&str> = res.split_whitespace().collect();
    let (h, w) = match words.as_slice() {
        ["-Y", h, "+X", w] => (h.parse::<usize>(), w.parse::<usize>()),
        _ => return Err(bad("only -Y h +X w images")),
    };
    let (h, w) = (h.map_err(|_| bad("height"))?, w.map_err(|_| bad("width"))?);
    if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|n| n > MAX_PIXELS) {
        return Err(bad("size"));
    }
    let data = &bytes[at..];
    let mut pos = 0;
    let mut pixels = Vec::with_capacity(w * h);
    let mut scan = vec![[0u8; 4]; w];
    for _ in 0..h {
        let rle = (8..0x8000).contains(&w)
            && data.get(pos..pos + 2) == Some(&[2, 2])
            && data.get(pos + 2).is_some_and(|b| b & 0x80 == 0);
        if rle {
            pos += 4;
            for c in 0..4 {
                let mut x = 0;
                while x < w {
                    let n = *data.get(pos).ok_or_else(|| bad("scanline ends early"))? as usize;
                    pos += 1;
                    if n > 128 {
                        let (n, v) = (n - 128, *data.get(pos).ok_or_else(|| bad("run ends early"))?);
                        pos += 1;
                        if x + n > w {
                            return Err(bad("run overflows"));
                        }
                        scan[x..x + n].iter_mut().for_each(|p| p[c] = v);
                        x += n;
                    } else {
                        if n == 0 || x + n > w {
                            return Err(bad("dump overflows"));
                        }
                        let src = data.get(pos..pos + n).ok_or_else(|| bad("dump ends early"))?;
                        scan[x..x + n].iter_mut().zip(src).for_each(|(p, v)| p[c] = *v);
                        pos += n;
                        x += n;
                    }
                }
            }
        } else {
            let src = data.get(pos..pos + 4 * w).ok_or_else(|| bad("flat scanline ends early"))?;
            scan.iter_mut().zip(src.as_chunks::<4>().0).for_each(|(p, v)| p.copy_from_slice(v));
            pos += 4 * w;
        }
        pixels.extend(scan.iter().map(|p| {
            if p[3] == 0 {
                return [0.0; 3];
            }
            let f = (f32::from(p[3]) - 136.0).exp2();
            [p[0], p[1], p[2]].map(|c| (f32::from(c) + 0.5) * f)
        }));
    }
    Ok(Hdr { size: [w, h], pixels })
}

#[cfg(test)]
mod tests {
    #[test]
    fn flat_and_run_length_scanlines_decode_alike() {
        let w = 8;
        let px = [128u8, 64, 32, 129];
        let mut flat = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 8\n".to_vec();
        for _ in 0..2 * w {
            flat.extend(px);
        }
        let mut rle = b"#?RADIANCE\n\n-Y 2 +X 8\n".to_vec();
        for _ in 0..2 {
            rle.extend([2, 2, 0, w as u8]);
            for c in px {
                rle.extend([128 + w as u8, c]);
            }
        }
        let (a, b) = (super::decode(&flat).unwrap(), super::decode(&rle).unwrap());
        assert_eq!(a.size, [8, 2]);
        assert_eq!(a.pixels, b.pixels);
        // Exponent 129 is 2^(129 - 136) per step: 128.5 / 128 is about 1.
        assert!((a.pixels[0][0] - 1.0039).abs() < 1e-3, "{:?}", a.pixels[0]);
    }
}
