// The patterns fields are made of, joined to trace.wgsl for a scene that uses them. Ports of
// Blender 4.2's Cycles kernel (Copyright 2011-2022 Blender Foundation, Apache-2.0); the CPU has
// the same ones in aes-geom's field.rs.

fn f_mean(v: vec3f) -> f32 {
    return (v.x + v.y + v.z) / 3.0;
}

fn f_rot(x: u32, n: u32) -> u32 {
    return (x << n) | (x >> (32u - n));
}

// Bob Jenkins' lookup3 of the first `n` words of `k`.
fn f_hash(k: vec4u, n: u32) -> u32 {
    let start = 0xdeadbefcu + (n << 2u);
    var a = start + k.x;
    var b = start + k.y;
    var c = start + k.z;
    if n == 4u {
        a -= c; a ^= f_rot(c, 4u); c += b;
        b -= a; b ^= f_rot(a, 6u); a += c;
        c -= b; c ^= f_rot(b, 8u); b += a;
        a -= c; a ^= f_rot(c, 16u); c += b;
        b -= a; b ^= f_rot(a, 19u); a += c;
        c -= b; c ^= f_rot(b, 4u); b += a;
        a += k.w;
    }
    c ^= b; c -= f_rot(b, 14u);
    a ^= c; a -= f_rot(c, 11u);
    b ^= a; b -= f_rot(a, 25u);
    c ^= b; c -= f_rot(b, 16u);
    a ^= c; a -= f_rot(c, 4u);
    b ^= a; b -= f_rot(a, 14u);
    c ^= b; c -= f_rot(b, 24u);
    return c;
}

fn f_unit2(a: f32, b: f32) -> f32 {
    return f32(f_hash(vec4u(bitcast<u32>(a), bitcast<u32>(b), 0u, 0u), 2u)) / 4294967295.0;
}

fn f_unit3(k: vec3f) -> f32 {
    return f32(f_hash(vec4u(bitcast<vec3u>(k), 0u), 3u)) / 4294967295.0;
}

fn f_unit4(k: vec4f) -> f32 {
    return f32(f_hash(bitcast<vec4u>(k), 4u)) / 4294967295.0;
}

// Far off by `seed`, along the first three axes or all.
fn f_shifted(p: vec4f, four: bool, seed: f32) -> vec4f {
    let by = 100.0 + 100.0 * vec4f(f_unit2(seed, 0.0), f_unit2(seed, 1.0), f_unit2(seed, 2.0), f_unit2(seed, 3.0));
    return p + select(vec4f(by.xyz, 0.0), by, four);
}

fn f_sign(v: f32, bit: u32) -> f32 {
    return select(-v, v, bit == 0u);
}

fn f_grad(hash: u32, d: vec4f, four: bool) -> f32 {
    if four {
        let h = hash & 31u;
        let u = select(d.y, d.x, h < 24u);
        let v = select(d.z, d.y, h < 16u);
        let s = select(d.w, d.z, h < 8u);
        return f_sign(u, h & 1u) + f_sign(v, h & 2u) + f_sign(s, h & 4u);
    }
    let h = hash & 15u;
    let u = select(d.y, d.x, h < 8u);
    let v = select(select(d.z, d.x, h == 12u || h == 14u), d.y, h < 4u);
    return f_sign(u, h & 1u) + f_sign(v, h & 2u);
}

// Perlin noise around 0.
fn f_snoise(at: vec4f, four: bool) -> f32 {
    let p = at % 100000.0 + select(vec4f(0.0), vec4f(0.5), abs(at) >= vec4f(1000000.0));
    let cell = floor(p);
    let f = p - cell;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let first = bitcast<vec4u>(vec4i(cell));
    var sum = 0.0;
    for (var i = 0u; i < select(8u, 16u, four); i++) {
        let bit = vec4u(i & 1u, i >> 1u & 1u, i >> 2u & 1u, i >> 3u & 1u);
        let w = select(1.0 - u, u, bit == vec4u(1u));
        let h = f_hash(first + bit, select(3u, 4u, four));
        sum += w.x * w.y * w.z * select(1.0, w.w, four) * f_grad(h, f - vec4f(bit), four);
    }
    return sum * select(0.9820, 0.8344, four);
}

// Octaves of noise, normalized around 0.5.
fn f_fbm(p: vec4f, four: bool, detail: f32, rough: f32, lacunarity: f32) -> f32 {
    var scale = 1.0;
    var amp = 1.0;
    var most = 0.0;
    var sum = 0.0;
    for (var i = 0u; i <= u32(detail); i++) {
        sum += f_snoise(p * scale, four) * amp;
        most += amp;
        amp *= rough;
        scale *= lacunarity;
    }
    let whole = 0.5 * sum / most + 0.5;
    let rest = detail - floor(detail);
    if rest == 0.0 {
        return whole;
    }
    let more = sum + f_snoise(p * scale, four) * amp;
    return mix(whole, 0.5 * more / (most + amp) + 0.5, rest);
}

// `q` is the point and w, scaled.
fn f_noise(q: vec4f, four: bool, detail: f32, rough: f32, lacunarity: f32, distortion: f32, color: bool) -> vec3f {
    var p = q;
    if distortion != 0.0 {
        let by = vec4f(
            f_snoise(f_shifted(q, four, 0.0), four),
            f_snoise(f_shifted(q, four, 1.0), four),
            f_snoise(f_shifted(q, four, 2.0), four),
            select(0.0, f_snoise(f_shifted(q, four, 3.0), four), four),
        );
        p += by * distortion;
    }
    let v = f_fbm(p, four, detail, rough, lacunarity);
    if !color {
        return vec3f(v);
    }
    let first = select(3.0, 4.0, four);
    return vec3f(
        v,
        f_fbm(f_shifted(p, four, first), four, detail, rough, lacunarity),
        f_fbm(f_shifted(p, four, first + 1.0), four, detail, rough, lacunarity),
    );
}

fn f_scatter(c: vec3f) -> vec3f {
    return vec3f(f_unit3(c), f_unit4(vec4f(c, 1.0)), f_unit4(vec4f(c, 2.0)));
}

// The way from `local` to the point scattered in the `i`th cell about `cell`.
fn f_toward(i: u32, cell: vec4f, local: vec4f, four: bool, randomness: f32) -> vec4f {
    let o = vec4f(f32(i % 3u), f32(i / 3u % 3u), f32(i / 9u % 3u), select(1.0, f32(i / 27u), four)) - 1.0;
    let c = cell + o;
    if four {
        return o + vec4f(f_unit4(c), f_unit4(c.wxyz), f_unit4(c.zwxy), f_unit4(c.yzwx)) * randomness - local;
    }
    return o + vec4f(f_scatter(c.xyz), 0.0) * randomness - local;
}

// Voronoi. `what`: 0 nearest distance, 1 second nearest, 2 distance to the edge, 3 color.
fn f_cells(p: vec4f, four: bool, what: u32, randomness: f32) -> vec3f {
    let cell = floor(p);
    let local = select(vec4f((p - cell).xyz, 0.0), p - cell, four);
    let count = select(27u, 81u, four);
    var first = 1e30;
    var second = 1e30;
    var closest = vec4f(0.0);
    var which = 0u;
    for (var i = 0u; i < count; i++) {
        let v = f_toward(i, cell, local, four, randomness);
        let d = length(v);
        if d < first {
            second = first;
            first = d;
            closest = v;
            which = i;
        } else if d < second {
            second = d;
        }
    }
    switch what {
        case 0u: { return vec3f(first); }
        case 1u: { return vec3f(second); }
        case 2u: {
            var edge = 1e30;
            for (var i = 0u; i < count; i++) {
                let v = f_toward(i, cell, local, four, randomness);
                let across = v - closest;
                let l = dot(across, across);
                if l > 0.0001 {
                    edge = min(edge, dot((v + closest) / 2.0, across) / sqrt(l));
                }
            }
            return vec3f(edge);
        }
        default: {
            let o = vec4f(f32(which % 3u), f32(which / 3u % 3u), f32(which / 9u % 3u), f32(which / 27u)) - 1.0;
            let c = cell + o;
            if four {
                return vec3f(f_unit4(c), f_unit4(c.zxwy), f_unit4(c.wzyx));
            }
            return f_scatter(c.xyz);
        }
    }
}

// `n` is the unbent wave's phase, `q` where its distortion is read.
fn f_wave(n0: f32, q: vec3f, profile: u32, distortion: f32, detail: f32, rough: f32) -> vec3f {
    var n = n0;
    if distortion != 0.0 {
        n += distortion * (f_fbm(vec4f(q, 0.0), false, detail, rough, 2.0) * 2.0 - 1.0);
    }
    let t = n / (2.0 * PI);
    switch profile {
        case 0u: { return vec3f(0.5 + 0.5 * sin(n - PI / 2.0)); }
        case 1u: { return vec3f(t - floor(t)); }
        default: { return vec3f(abs(t - floor(t + 0.5)) * 2.0); }
    }
}

fn f_checker(q: vec3f) -> bool {
    let c = vec3i(floor((q + 0.000001) * 0.999999)) & vec3i(1);
    return (c.x == c.y) == (c.z == 1);
}

fn f_brick(p: vec3f, a: vec3f, b: vec3f, mortar: vec3f, size: f32, width: f32, height: f32, offset: f32) -> vec3f {
    let row = floor(p.y / height);
    let x = p.x + select(0.0, width * offset, i32(row) % 2 == 0);
    let col = floor(x / width);
    let dx = x - width * col;
    let dy = p.y - height * row;
    if min(min(dx, dy), min(width - dx, height - dy)) < size {
        return mortar;
    }
    var n = bitcast<u32>((i32(row) << 16u) + (i32(col) & 0xffff));
    n = (n + 1013u) & 0x7fffffffu;
    n = (n >> 13u) ^ n;
    let k = (n * (n * n * 60493u + 19990303u) + 1376312589u) & 0x7fffffffu;
    return mix(a, b, clamp(0.5 * (f32(k) / 1073741824.0), 0.0, 1.0));
}

fn f_overlay(t: f32, a: vec3f, b: vec3f) -> vec3f {
    let low = a * (1.0 - t + 2.0 * t * b);
    let high = 1.0 - (1.0 - t + 2.0 * t * (1.0 - b)) * (1.0 - a);
    return select(high, low, a < vec3f(0.5));
}

// `a / b`, and 0 where b is.
fn f_div(a: vec3f, b: vec3f) -> vec3f {
    return select(a / select(b, vec3f(1.0), b == vec3f(0.0)), vec3f(0.0), b == vec3f(0.0));
}

fn f_pow(a: f32, b: f32) -> f32 {
    let whole = b == trunc(b);
    if a < 0.0 && !whole {
        return 0.0;
    }
    if a == 0.0 {
        return select(0.0, 1.0, b == 0.0);
    }
    let odd = whole && abs(b) % 2.0 == 1.0;
    return pow(abs(a), b) * select(1.0, -1.0, a < 0.0 && odd);
}

fn f_unitv(a: vec3f) -> vec3f {
    let l = length(a);
    return select(a, a / max(l, 1e-30), l > 0.0);
}

fn f_smooth(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}

// `facing` is the cosine between the surface and the viewer.
fn f_rim(facing: f32, blend: f32) -> vec3f {
    let b = clamp(blend, 0.0, 0.99999);
    let e = select(0.5 / (1.0 - b), 2.0 * b, b < 0.5);
    return vec3f(1.0 - pow(max(facing, 1e-6), e));
}

fn f_hue(c: vec3f, hue: f32, saturation: f32, value: f32) -> vec3f {
    let v = max(c.x, max(c.y, c.z));
    let d = v - min(c.x, min(c.y, c.z));
    if v == 0.0 || d == 0.0 {
        return max(vec3f(v * value), vec3f(0.0));
    }
    var sixths = 4.0 + (c.x - c.y) / d;
    if c.x == v {
        sixths = (c.y - c.z) / d;
    } else if c.y == v {
        sixths = 2.0 + (c.z - c.x) / d;
    }
    let turned = fract(fract(sixths / 6.0) + hue + 0.5) * 6.0;
    let f = fract(turned);
    let s = clamp(d / v * saturation, 0.0, 1.0);
    let w = v * value;
    let p = w * (1.0 - s);
    let q = w * (1.0 - s * f);
    let t = w * (1.0 - s * (1.0 - f));
    var out = vec3f(w, t, p);
    switch i32(turned) {
        case 1: { out = vec3f(q, w, p); }
        case 2: { out = vec3f(p, w, t); }
        case 3: { out = vec3f(p, q, w); }
        case 4: { out = vec3f(t, p, w); }
        case 5: { out = vec3f(w, p, q); }
        default: {}
    }
    return max(out, vec3f(0.0));
}
