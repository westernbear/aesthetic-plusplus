// Production path tracer: one sample per pixel per dispatch, added into `accum`.
// Rays carry a time inside the shutter; instances and the camera move linearly across it.

const PI: f32 = 3.14159265;
const INF: f32 = 1e30;
const NONE: u32 = 0xffffffffu;
const EPS: f32 = 1e-4;
const MAX_EVENTS: u32 = 24u;

struct Node { lo: vec3f, first: u32, hi: vec3f, count: u32 }
struct Tri { i: vec4u }
// w holds the UV: u in p, v in n.
struct Vert { p: vec4f, n: vec4f }
struct Instance { open: array<vec4f, 3>, close: array<vec4f, 3>, root: u32, op0: f32, op1: f32, pad: u32 }
// tex[1].w is 1 for a material with a height field, else -1.
struct Material { v: array<vec4f, 12>, tex: array<vec4i, 2> }
struct Texture { offset: u32, w: u32, h: u32, scale: f32, uv: u32, channel: u32, pad: vec2u }
// Area: a = center, b and c = the full edges, d = normal (w = area), a.w = 0.
// Sun: a.w = 1, d = toward the sun (w = cosine of the half angle).
// Ball: a = center, a.w = 2, b.x = radius, d = where it faces (w = cosine of the half cone it
// shines in, -2 for all around), b.y = how fast it fades in from the cone's rim.
struct Light { a: vec4f, b: vec4f, c: vec4f, d: vec4f, radiance: vec4f }
// w: the aperture's radius, half the frame's width, half its height, the distance in focus.
struct Camera { eye: vec4f, right: vec4f, up: vec4f, fwd: vec4f }
struct Params {
    cam: array<Camera, 2>,
    size: vec2u, pass_: u32, seed: u32,
    // What the sky's texels are times.
    sky: vec4f,
    env_size: vec2u, env_rotation: f32, env_visible: u32,
    // instances, lights, bounces, 1 when the environment gives light
    counts: vec4u,
    // where the instances' hierarchy starts in nodes; whether rays run parallel; the images
    // accumulated: color, then for a denoiser albedo and normal; whether the environment lights
    // matte surfaces only
    top: u32, orthographic: u32, layers: u32, env_matte: u32,
    // whether the camera sees through the backs of surfaces, then where the albedo tables start
    // in cdf
    hide_backs: vec4u,
    // the frame's center in half frames, then a pixel's width a meter of depth and its width
    // at none
    shift: vec4f,
    // what the camera sees in the sky's place, where w is 1
    backdrop: vec4f,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> nodes: array<Node>;
@group(0) @binding(2) var<storage, read> tris: array<Tri>;
@group(0) @binding(3) var<storage, read> verts: array<Vert>;
@group(0) @binding(4) var<storage, read> instances: array<Instance>;
@group(0) @binding(5) var<storage, read> materials: array<Material>;
@group(0) @binding(6) var<storage, read> textures: array<Texture>;
@group(0) @binding(7) var<storage, read> texels: array<vec2u>;
@group(0) @binding(8) var<storage, read> lights: array<Light>;
@group(0) @binding(9) var<storage, read> env: array<vec2u>;
// The marginal CDF over rows (h values), then each row's CDF (w values a row), then the tables
// of albedo.rs.
@group(0) @binding(10) var<storage, read> cdf: array<f32>;
@group(0) @binding(11) var<storage, read_write> accum: array<vec4f>;

var<private> rng: u32;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rand() -> f32 {
    rng = pcg(rng);
    return f32(rng >> 8u) / 16777216.0;
}

fn lum(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2722287, 0.6740818, 0.0536895));
}

fn mis(a: f32, b: f32) -> f32 {
    return a * a / max(a * a + b * b, 1e-30);
}

// ---- Instances -------------------------------------------------------------------------

struct Xf { m: mat3x3f, t: vec3f }

fn xf_at(k: u32, tau: f32) -> Xf {
    let inst = instances[k];
    let r0 = mix(inst.open[0], inst.close[0], tau);
    let r1 = mix(inst.open[1], inst.close[1], tau);
    let r2 = mix(inst.open[2], inst.close[2], tau);
    return Xf(transpose(mat3x3f(r0.xyz, r1.xyz, r2.xyz)), vec3f(r0.w, r1.w, r2.w));
}

fn inv3(m: mat3x3f) -> mat3x3f {
    let r0 = cross(m[1], m[2]);
    let r1 = cross(m[2], m[0]);
    let r2 = cross(m[0], m[1]);
    return transpose(mat3x3f(r0, r1, r2)) * (1.0 / dot(m[0], r0));
}

// ---- Tracing ---------------------------------------------------------------------------

struct Hit { t: f32, inst: u32, tri: u32, u: f32, v: f32 }

fn box_t(n: Node, o: vec3f, inv: vec3f, tmax: f32) -> f32 {
    let a = (n.lo - o) * inv;
    let b = (n.hi - o) * inv;
    let near = max(max(min(a.x, b.x), min(a.y, b.y)), min(a.z, b.z));
    let far = min(min(max(a.x, b.x), max(a.y, b.y)), max(a.z, b.z));
    return select(INF, max(near, 0.0), near <= far && far > 0.0 && near < tmax);
}

fn safe_inv(d: vec3f) -> vec3f {
    let s = select(vec3f(-1.0), vec3f(1.0), d >= vec3f(0.0));
    return 1.0 / select(d, s * 1e-20, abs(d) < vec3f(1e-20));
}

// The hierarchy over instances and each instance's own are one tree: a leaf of the first
// leads into the root of the second, with the ray taken into the instance's frame.
fn trace(o: vec3f, d: vec3f, tau: f32, tmax: f32) -> Hit {
    var best = Hit(tmax, NONE, 0u, 0.0, 0.0);
    if params.counts.x == 0u {
        return best;
    }
    let world_inv = safe_inv(d);
    var oo = o;
    var od = d;
    var inv = world_inv;
    // The instance the ray is in, and the stack's height outside it.
    var k = NONE;
    var outside = 0u;
    // What to visit after `at`. Direct3D's FXC drops one of several writes to it in this loop, so
    // there is only one.
    var stack: array<u32, 64>;
    var sp = 0u;
    var at = params.top;
    loop {
        let n = nodes[at];
        if n.count == 0u {
            let ta = box_t(nodes[n.first], oo, inv, best.t);
            let tb = box_t(nodes[n.first + 1u], oo, inv, best.t);
            if max(ta, tb) < INF && sp < 64u {
                stack[sp] = select(n.first, n.first + 1u, ta <= tb);
                sp += 1u;
            }
            if min(ta, tb) < INF {
                at = select(n.first + 1u, n.first, ta <= tb);
                continue;
            }
        } else if k == NONE {
            k = n.first;
            outside = sp;
            let xf = xf_at(k, tau);
            let im = inv3(xf.m);
            oo = im * (o - xf.t);
            od = im * d;
            inv = safe_inv(od);
            at = instances[k].root;
            continue;
        } else {
            for (var i = n.first; i < n.first + n.count; i++) {
                let tri = tris[i].i;
                let p0 = verts[tri.x].p.xyz;
                let e1 = verts[tri.y].p.xyz - p0;
                let e2 = verts[tri.z].p.xyz - p0;
                let pv = cross(od, e2);
                let det = dot(e1, pv);
                if abs(det) < 1e-20 {
                    continue;
                }
                let id = 1.0 / det;
                let tv = oo - p0;
                let u = dot(tv, pv) * id;
                let qv = cross(tv, e1);
                let v = dot(od, qv) * id;
                let t = dot(e2, qv) * id;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > EPS && t < best.t {
                    best = Hit(t, k, i, u, v);
                }
            }
        }
        if sp == 0u {
            break;
        }
        if k != NONE && sp == outside {
            k = NONE;
            oo = o;
            od = d;
            inv = world_inv;
        }
        sp -= 1u;
        at = stack[sp];
    }
    return best;
}

// ---- Surfaces and materials ------------------------------------------------------------

struct Surface {
    p: vec3f, ng: vec3f, n: vec3f, t: vec3f, obj: vec3f, objn: vec3f, uv: vec2f,
    mat: u32, front: bool, opacity: f32,
    // The cosine between the surface and the ray.
    facing: f32,
}

fn surface(h: Hit, o: vec3f, d: vec3f, tau: f32) -> Surface {
    let xf = xf_at(h.inst, tau);
    let tri = tris[h.tri].i;
    let a = verts[tri.x];
    let b = verts[tri.y];
    let c = verts[tri.z];
    let w = 1.0 - h.u - h.v;
    let obj = a.p.xyz * w + b.p.xyz * h.u + c.p.xyz * h.v;
    let objn = normalize(a.n.xyz * w + b.n.xyz * h.u + c.n.xyz * h.v);
    let uv = vec2f(a.p.w, a.n.w) * w + vec2f(b.p.w, b.n.w) * h.u + vec2f(c.p.w, c.n.w) * h.v;
    let nm = transpose(inv3(xf.m));
    var ng = normalize(nm * cross(b.p.xyz - a.p.xyz, c.p.xyz - a.p.xyz));
    var n = normalize(nm * objn);
    let front = dot(d, ng) < 0.0;
    if !front {
        ng = -ng;
        n = -n;
    }
    if dot(n, -d) <= 0.0 {
        n = ng;
    }
    // Brushing runs along the object's up axis where it can.
    var up = xf.m * vec3f(0.0, 1.0, 0.0);
    if length(cross(up, n)) < 1e-3 * length(up) {
        up = xf.m * vec3f(1.0, 0.0, 0.0);
    }
    let t = normalize(up - n * dot(n, up));
    let inst = instances[h.inst];
    return Surface(o + d * h.t, ng, n, t, obj, objn, uv, tri.w, front, mix(inst.op0, inst.op1, tau), abs(dot(n, d)));
}

// Repeats past its edges; `uv` runs right and down the image.
fn texel(tx: Texture, uv: vec2f) -> vec4f {
    let size = vec2f(f32(tx.w), f32(tx.h));
    let p = fract(uv) * size - 0.5;
    let f = fract(p);
    let lo = vec2u((floor(p) + size) % size);
    let hi = vec2u((floor(p) + 1.0) % size);
    return mix(
        mix(load(tx, lo.x, lo.y), load(tx, hi.x, lo.y), f.x),
        mix(load(tx, lo.x, hi.y), load(tx, hi.x, hi.y), f.x),
        f.y,
    );
}

fn load(tx: Texture, x: u32, y: u32) -> vec4f {
    let q = texels[tx.offset + min(y, tx.h - 1u) * tx.w + min(x, tx.w - 1u)];
    return vec4f(unpack2x16float(q.x), unpack2x16float(q.y));
}

fn blend(n: vec3f) -> vec3f {
    let w = pow(abs(n), vec3f(4.0));
    return w / (w.x + w.y + w.z);
}

// The image seen along each object axis, `scale` repeats a meter, upright.
fn project(tx: Texture, obj: vec3f) -> array<vec4f, 3> {
    let p = obj * tx.scale;
    return array(
        texel(tx, vec2f(p.z, -p.y)), texel(tx, vec2f(p.x, -p.z)), texel(tx, vec2f(p.x, -p.y)),
    );
}

fn sample_tex(k: i32, s: Surface) -> vec4f {
    let tx = textures[k];
    if tx.uv == 1u {
        return texel(tx, s.uv);
    }
    let t = project(tx, s.obj);
    let w = blend(s.objn);
    return w.x * t[0] + w.y * t[1] + w.z * t[2];
}

fn sample_one(k: i32, s: Surface) -> f32 {
    return sample_tex(k, s)[textures[k].channel];
}

// The world normal an OpenGL normal map gives: green points up the image.
fn sample_normal(k: i32, s: Surface, h: Hit, tau: f32) -> vec3f {
    let tx = textures[k];
    let xf = xf_at(h.inst, tau);
    let side = select(-1.0, 1.0, s.front);
    if tx.uv == 0u {
        // Each projection tilts the surface's own normal, so a flat map leaves it alone.
        let t = project(tx, s.obj);
        let w = blend(s.objn);
        let x = t[0].xyz * 2.0 - 1.0;
        let y = t[1].xyz * 2.0 - 1.0;
        let z = t[2].xyz * 2.0 - 1.0;
        let n = s.objn;
        let m = w.x * vec3f(x.z * n.x, x.y + n.y, x.x + n.z)
            + w.y * vec3f(y.x + n.x, y.z * n.y, y.y + n.z)
            + w.z * vec3f(z.x + n.x, z.y + n.y, z.z * n.z);
        return normalize(transpose(inv3(xf.m)) * m) * side;
    }
    let tri = tris[h.tri].i;
    let a = verts[tri.x];
    let b = verts[tri.y];
    let c = verts[tri.z];
    let e1 = b.p.xyz - a.p.xyz;
    let e2 = c.p.xyz - a.p.xyz;
    let d1 = vec2f(b.p.w - a.p.w, b.n.w - a.n.w);
    let d2 = vec2f(c.p.w - a.p.w, c.n.w - a.n.w);
    let det = d1.x * d2.y - d2.x * d1.y;
    if abs(det) < 1e-12 {
        return s.n;
    }
    // Right and up the image, along the surface. v runs down.
    let n = s.n * side;
    let right = xf.m * (e1 * d2.y - e2 * d1.y) * sign(det);
    let up = xf.m * (e1 * d2.x - e2 * d1.x) * sign(det);
    let m = texel(tx, s.uv).xyz * 2.0 - 1.0;
    let flat_right = normalize(right - n * dot(n, right));
    let flat_up = normalize(up - n * dot(n, up));
    return normalize(flat_right * m.x + flat_up * m.y + n * m.z) * side;
}

// What fields may vary, before textures: `vary`, `vary_solid` and `vary_height`, which
// field.rs writes for each scene, set it.
struct Raw {
    base: vec3f, metal: f32, glow: vec3f, rough: f32,
    coat: f32, coat_rough: f32, trans: f32, opacity: f32, nits: f32,
}

fn raw(s: Surface) -> Raw {
    let v = materials[s.mat].v;
    return Raw(v[0].xyz, v[2].x, v[9].xyz, v[2].z, v[7].w, v[8].x, v[3].w, v[9].w, v[11].y);
}

// Transmission and opacity alone.
fn see_through(s: Surface) -> vec2f {
    var r = raw(s);
    vary_solid(s, &r);
    let k = materials[s.mat].tex[1].x;
    if k >= 0 { r.opacity *= sample_one(k, s); }
    return vec2f(r.trans, s.opacity * r.opacity);
}

// The normal `n` tilted by the material's height field, read `reach` meters apart.
fn relief(s: Surface, n: vec3f, h: Hit, tau: f32, reach: f32) -> vec3f {
    let xf = xf_at(h.inst, tau);
    let im = inv3(xf.m);
    let t = normalize(s.t - n * dot(n, s.t));
    let b = cross(n, t);
    let e = max(reach, 2e-6) / length(xf.m[0]);
    let tri = tris[h.tri].i;
    let p0 = verts[tri.x];
    let p1 = verts[tri.y];
    let p2 = verts[tri.z];
    let e1 = p1.p.xyz - p0.p.xyz;
    let e2 = p2.p.xyz - p0.p.xyz;
    let d1 = vec2f(p1.p.w - p0.p.w, p1.n.w - p0.n.w);
    let d2 = vec2f(p2.p.w - p0.p.w, p2.n.w - p0.n.w);
    let g = vec3f(dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let det = max(g.x * g.z - g.y * g.y, 1e-30);
    var here = 0.0;
    var right = 0.0;
    var up = 0.0;
    for (var i = 0u; i < 3u; i++) {
        var q = s;
        if i > 0u {
            let step = normalize(im * select(b, t, i == 1u)) * e;
            let k = vec2f(dot(step, e1), dot(step, e2));
            q.obj += step;
            q.uv += d1 * (g.z * k.x - g.y * k.y) / det + d2 * (g.x * k.y - g.y * k.x) / det;
        }
        let v = vary_height(q);
        if i == 0u { here = v; } else if i == 1u { right = v; } else { up = v; }
    }
    let side = select(-1.0, 1.0, s.front);
    return normalize(n - side * ((right - here) * t + (up - here) * b) / e);
}

struct M {
    base: vec3f, metal: f32, diff_rough: f32,
    spec_w: f32, spec_col: vec3f, alpha: vec2f, ior: f32,
    trans_w: f32, trans_col: vec3f, trans_depth: f32, disp: f32, abbe: f32,
    sss_w: f32, sss_col: vec3f,
    fuzz_w: f32, fuzz_col: vec3f, fuzz_rough: f32,
    coat_w: f32, coat_col: vec3f, coat_alpha: vec2f, coat_ior: f32, coat_dark: f32,
    emission: vec3f, opacity: f32,
    film_w: f32, film_nm: f32, film_ior: f32, thin: bool,
}

// OpenPBR's anisotropic roughness to GGX alphas (tangent, bitangent).
fn alphas(r: f32, a: f32) -> vec2f {
    let at = max(r * r * sqrt(2.0 / (1.0 + (1.0 - a) * (1.0 - a))), 1e-3);
    return vec2f(at, max((1.0 - a) * at, 1e-3));
}

fn material(s: Surface) -> M {
    let v = materials[s.mat].v;
    let tex = materials[s.mat].tex;
    var r = raw(s);
    vary(s, &r);
    var base = r.base * v[0].w;
    var metal = r.metal;
    var rough = r.rough;
    var coat_rough = r.coat_rough;
    var opacity = r.opacity;
    var emission = max(r.glow * r.nits, vec3f(0.0));
    if tex[0].x >= 0 { base *= sample_tex(tex[0].x, s).xyz; }
    if tex[0].y >= 0 { metal *= sample_one(tex[0].y, s); }
    if tex[0].z >= 0 { rough *= sample_one(tex[0].z, s); }
    if tex[0].w >= 0 { coat_rough *= sample_one(tex[0].w, s); }
    if tex[1].x >= 0 { opacity *= sample_one(tex[1].x, s); }
    if tex[1].z >= 0 { emission *= sample_tex(tex[1].z, s).xyz; }
    base = clamp(base, vec3f(0.0), vec3f(1.0));
    metal = clamp(metal, 0.0, 1.0);
    rough = clamp(rough, 0.0, 1.0);
    coat_rough = clamp(coat_rough, 0.0, 1.0);
    return M(
        base, metal, v[2].y,
        v[1].w, v[1].xyz, alphas(rough, v[2].w), v[4].x,
        clamp(r.trans, 0.0, 1.0), v[3].xyz, v[4].y, v[4].z, v[4].w,
        v[5].w, v[5].xyz,
        v[6].w, v[6].xyz, v[11].x,
        clamp(r.coat, 0.0, 1.0), v[7].xyz, alphas(coat_rough, v[8].y), v[8].z, v[8].w,
        emission, opacity,
        v[10].x, v[10].y, v[10].z, v[10].w > 0.5,
    );
}

// ---- BSDF pieces, in the shading frame (t, b, n) ---------------------------------------

fn fresnel(cosi: f32, eta: f32) -> f32 {
    let c = abs(cosi);
    let g2 = eta * eta - 1.0 + c * c;
    if g2 < 0.0 {
        return 1.0;
    }
    let g = sqrt(g2);
    let a = (g - c) / (g + c);
    let b = (c * (g + c) - 1.0) / (c * (g - c) + 1.0);
    return 0.5 * a * a * (1.0 + b * b);
}

// F82-tint: Schlick, pulled toward `tint` times Schlick at 82 degrees.
fn f82(mu: f32, f0: vec3f, tint: vec3f) -> vec3f {
    let m = clamp(mu, 0.0, 1.0);
    let schlick = f0 + (1.0 - f0) * pow(1.0 - m, 5.0);
    let mb = 1.0 / 7.0;
    let sb = f0 + (1.0 - f0) * pow(1.0 - mb, 5.0);
    let b = sb * (1.0 - tint) / (mb * pow(1.0 - mb, 6.0));
    return clamp(schlick - b * m * pow(1.0 - m, 6.0), vec3f(0.0), vec3f(1.0));
}

// Reflectance of a film of `nm` and `eta2` between air and `eta3`, at 630, 532 and 465 nm.
fn film(cos1: f32, eta2: f32, eta3: vec3f, nm: f32) -> vec3f {
    let s1 = 1.0 - cos1 * cos1;
    let s2 = s1 / (eta2 * eta2);
    if s2 >= 1.0 {
        return vec3f(1.0);
    }
    let cos2 = sqrt(1.0 - s2);
    let cos3 = sqrt(max(1.0 - s1 / (eta3 * eta3), vec3f(0.0)));
    let r12s = (cos1 - eta2 * cos2) / (cos1 + eta2 * cos2);
    let r12p = (eta2 * cos1 - cos2) / (eta2 * cos1 + cos2);
    let r23s = (eta2 * cos2 - eta3 * cos3) / (eta2 * cos2 + eta3 * cos3);
    let r23p = (eta3 * cos2 - eta2 * cos3) / (eta3 * cos2 + eta2 * cos3);
    let phi = 4.0 * PI * eta2 * nm * cos2 / vec3f(630.0, 532.0, 465.0);
    let c = cos(phi);
    let rs = (r12s * r12s + r23s * r23s + 2.0 * r12s * r23s * c) / (1.0 + r12s * r12s * r23s * r23s + 2.0 * r12s * r23s * c);
    let rp = (r12p * r12p + r23p * r23p + 2.0 * r12p * r23p * c) / (1.0 + r12p * r12p * r23p * r23p + 2.0 * r12p * r23p * c);
    return clamp(0.5 * (rs + rp), vec3f(0.0), vec3f(1.0));
}

fn ggx_d(h: vec3f, a: vec2f) -> f32 {
    let x = h.x / a.x;
    let y = h.y / a.y;
    let k = x * x + y * y + h.z * h.z;
    return 1.0 / (PI * a.x * a.y * k * k);
}

fn ggx_lambda(w: vec3f, a: vec2f) -> f32 {
    let t = (a.x * a.x * w.x * w.x + a.y * a.y * w.y * w.y) / max(w.z * w.z, 1e-12);
    return 0.5 * (sqrt(1.0 + t) - 1.0);
}

// Heitz's visible-normal sampling.
fn ggx_sample(v: vec3f, a: vec2f) -> vec3f {
    let vh = normalize(vec3f(a.x * v.x, a.y * v.y, v.z));
    let len2 = vh.x * vh.x + vh.y * vh.y;
    var t1 = vec3f(1.0, 0.0, 0.0);
    if len2 > 0.0 {
        t1 = vec3f(-vh.y, vh.x, 0.0) * inverseSqrt(len2);
    }
    let t2 = cross(vh, t1);
    let r = sqrt(rand());
    let phi = 2.0 * PI * rand();
    let p1 = r * cos(phi);
    let s = 0.5 * (1.0 + vh.z);
    let p2 = (1.0 - s) * sqrt(max(1.0 - p1 * p1, 0.0)) + s * r * sin(phi);
    let nh = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * vh;
    return normalize(vec3f(a.x * nh.x, a.y * nh.y, max(nh.z, 1e-6)));
}

// D·G2/(4·v.z·l.z) and the visible-normal pdf of `l`.
struct Spec { f: f32, pdf: f32 }

fn ggx(v: vec3f, l: vec3f, a: vec2f) -> Spec {
    if l.z <= 0.0 || v.z <= 0.0 {
        return Spec(0.0, 0.0);
    }
    let h = normalize(v + l);
    let d = ggx_d(h, a);
    let lv = ggx_lambda(v, a);
    let g2 = 1.0 / (1.0 + lv + ggx_lambda(l, a));
    return Spec(d * g2 / (4.0 * v.z * l.z), d / ((1.0 + lv) * 4.0 * v.z));
}

fn charlie(nh: f32, r: f32) -> f32 {
    let inv = 1.0 / max(r * r, 1e-3);
    return (2.0 + inv) * pow(max(1.0 - nh * nh, 1e-6), 0.5 * inv) / (2.0 * PI);
}

// ---- Albedo tables (albedo.rs) ----------------------------------------------------------

const GGX_ALBEDO: u32 = 0u;
const FUZZ_ALBEDO: u32 = 1024u;
const DIELECTRIC_ALBEDO: u32 = 2048u;
const GLASS_ALBEDO: u32 = 6144u;

// Bilinear in the table of `n` a side at `first`, by the cosine's root and the roughness.
fn albedo2(first: u32, n: u32, mu: f32, rough: f32) -> f32 {
    let p = clamp(vec2f(sqrt(max(mu, 0.0)), rough), vec2f(0.0), vec2f(1.0)) * f32(n - 1u);
    let lo = min(vec2u(p), vec2u(n - 2u));
    let f = p - vec2f(lo);
    let i = params.hide_backs.y + first + lo.y * n + lo.x;
    return mix(mix(cdf[i], cdf[i + 1u], f.x), mix(cdf[i + n], cdf[i + n + 1u], f.x), f.y);
}

// The same between the tables for the two nearest IORs; `at` from 0 to 1.
fn albedo3(first: u32, mu: f32, rough: f32, at: f32) -> f32 {
    let p = clamp(at, 0.0, 1.0) * 15.0;
    let lo = min(u32(p), 14u);
    return mix(albedo2(first + lo * 256u, 16u, mu, rough), albedo2(first + (lo + 1u) * 256u, 16u, mu, rough), p - f32(lo));
}

fn rough_of(a: vec2f) -> f32 {
    return sqrt(sqrt(a.x * a.y));
}

// The root of a dielectric's reflectance head on.
fn root_f0(ior: f32) -> f32 {
    return (ior - 1.0) / (ior + 1.0);
}

// What GGX of one bounce is to be times so that the light of every later one is not lost.
fn regain(mu: f32, a: vec2f, f0: vec3f) -> vec3f {
    let e = max(albedo2(GGX_ALBEDO, 32u, mu, rough_of(a)), 0.05);
    return 1.0 + f0 * (1.0 - e) / e;
}

// What a dielectric layer reflects, its later bounces included.
fn layer_albedo(mu: f32, a: vec2f, ior: f32) -> f32 {
    let r = root_f0(ior);
    return min(albedo3(DIELECTRIC_ALBEDO, mu, rough_of(a), 2.0 * abs(r)) * regain(mu, a, vec3f(r * r)).x, 1.0);
}

// The energy-preserving Oren-Nayar of Portsmouth, Kutz and Hill (2024).
const FON_A: f32 = 0.5 - 2.0 / (3.0 * PI);
const FON_B: f32 = 2.0 / 3.0 - 28.0 / (15.0 * PI);

fn fon_albedo(mu: f32, r: f32) -> f32 {
    let c = 1.0 - mu;
    let g = c * (0.0571085289 + c * (0.491881867 + c * (-0.332181442 + c * 0.0714429953)));
    return (1.0 + r * g) / (1.0 + FON_A * r);
}

fn eon(rho: vec3f, r: f32, v: vec3f, l: vec3f) -> vec3f {
    let s = dot(l, v) - l.z * v.z;
    let st = select(s, s / max(l.z, v.z), s > 0.0);
    let af = 1.0 / (1.0 + FON_A * r);
    let mean = af * (1.0 + FON_B * r);
    let ms = rho * rho * mean / (1.0 - rho * (1.0 - mean));
    let lost = max(1.0 - fon_albedo(v.z, r), 1e-7) * max(1.0 - fon_albedo(l.z, r), 1e-7) / max(1.0 - mean, 1e-7);
    return (rho * af * (1.0 + r * st) + ms * lost) / PI;
}

fn cosine_sample() -> vec3f {
    let r = sqrt(rand());
    let phi = 2.0 * PI * rand();
    return vec3f(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r * r, 0.0)));
}

// ---- Lobes ------------------------------------------------------------------------------

const FUZZ: u32 = 0u;
const COAT: u32 = 1u;
const METAL: u32 = 2u;
const SPEC: u32 = 3u;
const DIFFUSE: u32 = 4u;
const SSS: u32 = 5u;
const GLASS: u32 = 6u;

// What the layers above let through, from the view direction, and the lobe chances.
struct Layers { top: f32, under: vec3f, fs: f32, fuzz: f32, p: array<f32, 7> }

fn layers(m: M, mu: f32, ior: f32) -> Layers {
    var fuzz = 0.0;
    if m.fuzz_w > 0.0 {
        fuzz = albedo2(FUZZ_ALBEDO, 32u, mu, m.fuzz_rough);
    }
    let top = 1.0 - m.fuzz_w * min(fuzz, 1.0);
    // Glass has its own reflection, not this one.
    var fs = 0.0;
    if m.trans_w < 1.0 && m.metal < 1.0 {
        fs = min(m.spec_w * layer_albedo(mu, m.alpha, ior), 1.0);
    }
    var fc = 0.0;
    var under = vec3f(1.0);
    if m.coat_w > 0.0 {
        fc = m.coat_w * layer_albedo(mu, m.coat_alpha, m.coat_ior);
        // The coat's inside sends some of what the base gives off back at it, which darkens
        // the base by what it takes in each time.
        let away = (1.0 - (m.coat_ior - 1.0) / (4.08567 + 1.00071 * m.coat_ior)) / (m.coat_ior * m.coat_ior);
        let k = mix(fresnel(mu, m.coat_ior), 1.0 - away, mix(1.0, rough_of(m.alpha), max(m.metal, m.trans_w)));
        let base = mix(mix(m.base, m.sss_col, m.sss_w) * (1.0 - fs) + fs, m.base, m.metal);
        let dark = mix(vec3f(1.0), (1.0 - k) / (1.0 - mix(base, vec3f(1.0), m.trans_w) * k), m.coat_w * m.coat_dark);
        under = (1.0 - fc) * mix(vec3f(1.0), m.coat_col, m.coat_w) * dark;
    }
    let rest = top * lum(under);
    let opaque = rest * (1.0 - m.metal) * (1.0 - m.trans_w);
    var p = array<f32, 7>(
        m.fuzz_w * min(fuzz, 1.0) * lum(m.fuzz_col),
        top * fc,
        rest * m.metal * lum(f82(mu, m.base, m.spec_col)) * m.spec_w,
        opaque * fs * lum(m.spec_col),
        opaque * (1.0 - fs) * (1.0 - m.sss_w) * lum(m.base),
        opaque * (1.0 - fs) * m.sss_w * lum(m.sss_col),
        rest * (1.0 - m.metal) * m.trans_w,
    );
    var sum = 0.0;
    for (var i = 0u; i < 7u; i++) { sum += p[i]; }
    for (var i = 0u; i < 7u; i++) { p[i] = select(0.0, p[i] / sum, sum > 0.0); }
    return Layers(top, under, fs, fuzz, p);
}

struct Eval { f: vec3f, pdf: f32 }

// One lobe's BSDF (layer factors included) and its sampling pdf for `l`.
fn eval_lobe(k: u32, m: M, ly: Layers, v: vec3f, l: vec3f, ior: f32) -> Eval {
    if l.z <= 0.0 {
        return Eval(vec3f(0.0), 0.0);
    }
    let h = normalize(v + l);
    switch k {
        case FUZZ: {
            let vis = 1.0 / (4.0 * (l.z + v.z - l.z * v.z));
            return Eval(m.fuzz_w * m.fuzz_col * charlie(h.z, m.fuzz_rough) * vis / max(ly.fuzz, 1.0), l.z / PI);
        }
        case COAT: {
            let s = ggx(v, l, m.coat_alpha);
            let r = root_f0(m.coat_ior);
            let more = regain(v.z, m.coat_alpha, vec3f(r * r));
            return Eval(ly.top * m.coat_w * fresnel(dot(v, h), m.coat_ior) * s.f * more, s.pdf);
        }
        case METAL: {
            let s = ggx(v, l, m.alpha);
            var f = f82(dot(v, h), m.base, m.spec_col) * m.spec_w;
            if m.film_w > 0.0 {
                let sq = sqrt(clamp(m.base, vec3f(0.0), vec3f(0.99)));
                f = mix(f, film(dot(v, h), m.film_ior, (1.0 + sq) / (1.0 - sq), m.film_nm), m.film_w);
            }
            return Eval(ly.top * ly.under * m.metal * f * s.f * regain(v.z, m.alpha, m.base), s.pdf);
        }
        case SPEC: {
            let s = ggx(v, l, m.alpha);
            var f = vec3f(fresnel(dot(v, h), ior));
            if m.film_w > 0.0 {
                f = mix(f, film(dot(v, h), m.film_ior, vec3f(ior), m.film_nm), m.film_w);
            }
            let w = ly.top * ly.under * (1.0 - m.metal) * (1.0 - m.trans_w) * m.spec_w;
            let r = root_f0(ior);
            return Eval(w * m.spec_col * f * s.f * regain(v.z, m.alpha, vec3f(r * r)), s.pdf);
        }
        case DIFFUSE: {
            let w = ly.top * ly.under * (1.0 - m.metal) * (1.0 - m.trans_w) * (1.0 - ly.fs) * (1.0 - m.sss_w);
            return Eval(w * eon(m.base, m.diff_rough, v, l), l.z / PI);
        }
        case SSS: {
            let w = ly.top * ly.under * (1.0 - m.metal) * (1.0 - m.trans_w) * (1.0 - ly.fs) * m.sss_w;
            return Eval(w * m.sss_col / PI, l.z / PI);
        }
        default: {
            return Eval(vec3f(0.0), 0.0);
        }
    }
}

fn sample_dir(k: u32, m: M, v: vec3f) -> vec3f {
    switch k {
        case COAT: { return reflect(-v, ggx_sample(v, m.coat_alpha)); }
        case METAL, SPEC: { return reflect(-v, ggx_sample(v, m.alpha)); }
        default: { return cosine_sample(); }
    }
}

// ---- Lights and the environment ---------------------------------------------------------

fn env_uv(d: vec3f) -> vec2f {
    let c = cos(params.env_rotation);
    let s = sin(params.env_rotation);
    let x = c * d.x - s * d.z;
    let z = s * d.x + c * d.z;
    return vec2f(0.5 + atan2(-z, -x) / (2.0 * PI), 0.5 + asin(clamp(d.y, -1.0, 1.0)) / PI);
}

fn env_dir(uv: vec2f) -> vec3f {
    let phi = (uv.x - 0.5) * 2.0 * PI;
    let up = (uv.y - 0.5) * PI;
    let r = cos(up);
    let x = -cos(phi) * r;
    let z = -sin(phi) * r;
    let c = cos(params.env_rotation);
    let s = sin(params.env_rotation);
    return vec3f(c * x + s * z, sin(up), -s * x + c * z);
}

fn env_cell(uv: vec2f) -> vec2u {
    let size = params.env_size;
    let col = min(u32(uv.x * f32(size.x)), size.x - 1u);
    let row = min(u32((1.0 - uv.y) * f32(size.y)), size.y - 1u);
    return vec2u(col, row);
}

fn env_radiance(d: vec3f) -> vec3f {
    let c = env_cell(env_uv(d));
    let q = env[c.y * params.env_size.x + c.x];
    return vec4f(unpack2x16float(q.x), unpack2x16float(q.y)).xyz * params.sky.xyz;
}

fn cdf_step(i: u32, start: u32) -> f32 {
    return cdf[start + i] - select(0.0, cdf[start + i - 1u], i > 0u);
}

// First index in cdf[start..start + n] above u.
fn cdf_find(u: f32, start: u32, n: u32) -> u32 {
    var lo = 0u;
    var hi = n - 1u;
    while lo < hi {
        let mid = (lo + hi) / 2u;
        if cdf[start + mid] > u { hi = mid; } else { lo = mid + 1u; }
    }
    return lo;
}

fn env_pdf(d: vec3f) -> f32 {
    let size = params.env_size;
    let uv = env_uv(d);
    let c = env_cell(uv);
    let sin_t = cos((uv.y - 0.5) * PI);
    let p = cdf_step(c.y, 0u) * f32(size.y) * cdf_step(c.x, size.y + c.y * size.x) * f32(size.x);
    return p / (2.0 * PI * PI * max(sin_t, 1e-6));
}

fn env_sample() -> vec3f {
    let size = params.env_size;
    let u1 = rand();
    let row = cdf_find(u1, 0u, size.y);
    let row_lo = select(0.0, cdf[row - 1u], row > 0u);
    let fv = (u1 - row_lo) / max(cdf_step(row, 0u), 1e-12);
    let start = size.y + row * size.x;
    let u2 = rand();
    let col = cdf_find(u2, start, size.x);
    let col_lo = select(0.0, cdf[start + col - 1u], col > 0u);
    let fu = (u2 - col_lo) / max(cdf_step(col, start), 1e-12);
    let uv = vec2f((f32(col) + fu) / f32(size.x), 1.0 - (f32(row) + fv) / f32(size.y));
    return env_dir(uv);
}

fn strategies() -> f32 {
    return f32(params.counts.y + params.counts.w);
}

fn sun_pdf(k: u32) -> f32 {
    return 1.0 / (2.0 * PI * (1.0 - lights[k].d.w)) / strategies();
}

// The cosine of the cone a ball fills as seen from `to` away, or 2 from inside it.
fn ball_cone(to: vec3f, r: f32) -> f32 {
    let d2 = dot(to, to);
    return select(2.0, sqrt(max(1.0 - r * r / d2, 0.0)), d2 > r * r);
}

fn cone_pdf(cmax: f32, to: vec3f, r: f32) -> f32 {
    // 1 - cmax without the cancellation.
    let far = r * r / dot(to, to) / (1.0 + cmax);
    return 1.0 / (2.0 * PI * far) / strategies();
}

// How much of its light a ball sends against `d`: a spotlight's cone.
fn beam(k: u32, d: vec3f) -> f32 {
    let li = lights[k];
    if li.a.w != 2.0 || li.d.w < -1.0 {
        return 1.0;
    }
    return smoothstep(0.0, 1.0, (dot(-d, li.d.xyz) - li.d.w) * li.b.y);
}

struct LightSample { dir: vec3f, dist: f32, radiance: vec3f, pdf: f32, env: bool }

fn frame_of(n: vec3f) -> mat3x3f {
    let a = select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    let t = normalize(cross(a, n));
    return mat3x3f(t, cross(n, t), n);
}

fn sample_light(p: vec3f) -> LightSample {
    let n = params.counts.y + params.counts.w;
    if n == 0u {
        return LightSample(vec3f(0.0), INF, vec3f(0.0), 0.0, false);
    }
    let k = min(u32(rand() * f32(n)), n - 1u);
    if k == params.counts.y {
        let d = env_sample();
        return LightSample(d, INF, env_radiance(d), env_pdf(d) / strategies(), true);
    }
    let li = lights[k];
    if li.a.w == 2.0 {
        let to = li.a.xyz - p;
        let r = li.b.x;
        let cmax = ball_cone(to, r);
        if cmax > 1.0 {
            return LightSample(vec3f(0.0), INF, vec3f(0.0), 0.0, false);
        }
        let c = 1.0 - rand() * (r * r / dot(to, to) / (1.0 + cmax));
        let s = sqrt(max(1.0 - c * c, 0.0));
        let phi = 2.0 * PI * rand();
        let d = frame_of(normalize(to)) * vec3f(s * cos(phi), s * sin(phi), c);
        let along = dot(to, d);
        let near = along - sqrt(max(r * r - dot(to, to) + along * along, 0.0));
        return LightSample(d, near, li.radiance.xyz * beam(k, d), cone_pdf(cmax, to, r), false);
    }
    if li.a.w == 1.0 {
        let cmax = li.d.w;
        let c = 1.0 - rand() * (1.0 - cmax);
        let s = sqrt(max(1.0 - c * c, 0.0));
        let phi = 2.0 * PI * rand();
        let d = frame_of(li.d.xyz) * vec3f(s * cos(phi), s * sin(phi), c);
        return LightSample(d, INF, li.radiance.xyz, sun_pdf(k), false);
    }
    let q = li.a.xyz + (rand() - 0.5) * li.b.xyz + (rand() - 0.5) * li.c.xyz;
    let to = q - p;
    let dist = length(to);
    let d = to / dist;
    let cl = dot(-d, li.d.xyz);
    if cl <= 0.0 {
        return LightSample(d, dist, vec3f(0.0), 0.0, false);
    }
    return LightSample(d, dist, li.radiance.xyz, dist * dist / (li.d.w * cl) / strategies(), false);
}

struct AreaHit { k: u32, t: f32, pdf: f32 }

// The nearest softbox front or ball `d` meets before `tmax`.
fn hit_area(o: vec3f, d: vec3f, tmax: f32) -> AreaHit {
    var best = AreaHit(NONE, tmax, 0.0);
    for (var k = 0u; k < params.counts.y; k++) {
        let li = lights[k];
        if li.a.w == 2.0 {
            let to = li.a.xyz - o;
            let along = dot(to, d);
            let depth = li.b.x * li.b.x - dot(to, to) + along * along;
            let cmax = ball_cone(to, li.b.x);
            if along > 0.0 && depth > 0.0 && cmax <= 1.0 && along - sqrt(depth) < best.t {
                best = AreaHit(k, along - sqrt(depth), cone_pdf(cmax, to, li.b.x));
            }
            continue;
        }
        let dn = dot(d, li.d.xyz);
        if li.a.w == 1.0 || dn >= 0.0 {
            continue;
        }
        let t = dot(li.a.xyz - o, li.d.xyz) / dn;
        if t <= EPS || t >= best.t {
            continue;
        }
        let q = o + d * t - li.a.xyz;
        let x = dot(q, li.b.xyz) / dot(li.b.xyz, li.b.xyz);
        let y = dot(q, li.c.xyz) / dot(li.c.xyz, li.c.xyz);
        if abs(x) <= 0.5 && abs(y) <= 0.5 {
            best = AreaHit(k, t, t * t / (li.d.w * -dn) / strategies());
        }
    }
    return best;
}

// Whether nothing solid lies within `dist` along `d`; see-through surfaces pass by chance.
fn visible(o: vec3f, d: vec3f, dist: f32, tau: f32) -> bool {
    var at = o;
    var left = dist;
    for (var i = 0u; i < 8u; i++) {
        let h = trace(at, d, tau, left);
        if h.inst == NONE {
            return true;
        }
        let s = surface(h, at, d, tau);
        let through = see_through(s);
        if through.x > 0.0 || rand() < through.y {
            return false;
        }
        at = s.p - s.ng * EPS;
        left -= h.t;
    }
    return false;
}

// Cauchy's equation through `ior` at 587.6 nm with Abbe number `abbe`, at `um`.
fn cauchy(ior: f32, abbe: f32, um: f32) -> f32 {
    let b = (ior - 1.0) / (abbe * (1.0 / (0.4861 * 0.4861) - 1.0 / (0.6563 * 0.6563)));
    return ior - b / (0.5876 * 0.5876) + b / (um * um);
}

// ---- The path ----------------------------------------------------------------------------

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3u) {
    let size = params.size;
    if gid.x >= size.x || gid.y >= size.y {
        return;
    }
    let pix = gid.y * size.x + gid.x;
    rng = pcg(pix ^ pcg(params.pass_ * 0x9E3779B9u ^ params.seed));

    let tau = rand();
    let c0 = params.cam[0];
    let c1 = params.cam[1];
    let right = normalize(mix(c0.right.xyz, c1.right.xyz, tau));
    let up = normalize(mix(c0.up.xyz, c1.up.xyz, tau));
    let fwd = normalize(mix(c0.fwd.xyz, c1.fwd.xyz, tau));
    var o = mix(c0.eye.xyz, c1.eye.xyz, tau);
    let px = (vec2f(gid.xy) + vec2f(rand(), rand())) / vec2f(size);
    let across = right * (2.0 * px.x - 1.0 + params.shift.x) * mix(c0.right.w, c1.right.w, tau)
        + up * (1.0 - 2.0 * px.y + params.shift.y) * mix(c0.up.w, c1.up.w, tau);
    let aperture = mix(c0.eye.w, c1.eye.w, tau);
    var d = fwd;
    if params.orthographic == 1u {
        o += across;
    } else {
        d = normalize(fwd + across);
    }
    if aperture > 0.0 {
        let focus = o + d * (mix(c0.fwd.w, c1.fwd.w, tau) / dot(d, fwd));
        let r = aperture * sqrt(rand());
        let phi = 2.0 * PI * rand();
        o += (right * cos(phi) + up * sin(phi)) * r;
        d = normalize(focus - o);
    }

    var radiance = vec3f(0.0);
    var through = vec3f(1.0);
    var alpha = 0.0;
    var bounces = 0u;
    // The pdf the last bounce sampled with; 0 after a camera ray or a glass bounce, whose
    // light is counted whole.
    var last_pdf = 0.0;
    // Whether the environment lights the lobe that bounced last.
    var env_lit = true;
    var medium = vec3f(0.0);
    var hero = -1;
    // How far the path has come: what a pixel covers there sets how fine a relief it shows.
    var travel = 0.0;
    for (var event = 0u; event < MAX_EVENTS; event++) {
        let h = trace(o, d, tau, INF);
        if bounces > 0u {
            let a = hit_area(o, d, h.t);
            if a.k != NONE {
                let w = select(mis(last_pdf, a.pdf), 1.0, last_pdf == 0.0);
                radiance += through * lights[a.k].radiance.xyz * beam(a.k, d) * w;
                break;
            }
        }
        if h.inst == NONE {
            if bounces == 0u {
                if params.env_visible == 1u {
                    radiance += through * select(env_radiance(d), params.backdrop.xyz, params.backdrop.w == 1.0);
                    alpha = 1.0;
                }
                break;
            }
            if params.counts.w == 1u && env_lit {
                let w = select(mis(last_pdf, env_pdf(d) / strategies()), 1.0, last_pdf == 0.0);
                radiance += through * env_radiance(d) * w;
            }
            for (var k = 0u; k < params.counts.y; k++) {
                let li = lights[k];
                if li.a.w == 1.0 && dot(d, li.d.xyz) >= li.d.w {
                    let w = select(mis(last_pdf, sun_pdf(k)), 1.0, last_pdf == 0.0);
                    radiance += through * li.radiance.xyz * w;
                }
            }
            break;
        }
        through *= exp(-medium * h.t);
        travel += h.t;
        let s = surface(h, o, d, tau);
        let m = material(s);
        let hidden = bounces == 0u && params.hide_backs.x == 1u && !s.front;
        if hidden || rand() >= s.opacity * m.opacity {
            o = s.p - s.ng * EPS;
            continue;
        }
        if bounces == 0u {
            alpha = 1.0;
        }
        radiance += through * m.emission;
        if bounces >= params.counts.z {
            break;
        }
        bounces += 1u;

        var n = s.n;
        if materials[s.mat].tex[1].y >= 0 {
            let mapped = sample_normal(materials[s.mat].tex[1].y, s, h, tau);
            if dot(mapped, -d) > 0.0 {
                n = mapped;
            }
        }
        if materials[s.mat].tex[1].w >= 0 {
            let whole = relief(s, n, h, tau, travel * params.shift.z + params.shift.w);
            let tilted = normalize(mix(n, whole, materials[s.mat].v[11].z));
            if dot(tilted, -d) > 0.0 {
                n = tilted;
            }
        }
        if params.layers > 1u && bounces == 1u {
            let layer = size.x * size.y;
            accum[layer + pix] += vec4f(mix(m.base, vec3f(1.0), m.trans_w), 0.0);
            accum[2u * layer + pix] += vec4f(n, 0.0);
        }
        let tt = normalize(s.t - n * dot(n, s.t));
        let frame = mat3x3f(tt, cross(n, tt), n);
        let to_local = transpose(frame);
        let v = to_local * -d;

        var ior = m.ior;
        if m.trans_w > 0.0 && m.disp > 0.0 && !m.thin {
            if hero < 0 {
                hero = i32(min(u32(rand() * 3.0), 2u));
                // Not `one[hero] = 3.0`: Direct3D's FXC writes no vector at a runtime index in a loop.
                through *= select(vec3f(0.0), vec3f(3.0), vec3i(0, 1, 2) == vec3i(hero));
            }
            var um = array<f32, 3>(0.630, 0.532, 0.465);
            ior = cauchy(m.ior, m.abbe / m.disp, um[hero]);
        }
        // Inside a glass, the interface's ratio is inverted. The back of anything else is a side
        // like its front: imported planes have only one.
        let eta = select(1.0 / ior, ior, s.front || m.trans_w == 0.0);
        var ly = layers(m, v.z, eta);
        var u = rand();
        var k = 0u;
        for (; k < 6u; k++) {
            if u < ly.p[k] { break; }
            u -= ly.p[k];
        }
        let pk = ly.p[k];
        if pk <= 0.0 {
            break;
        }
        env_lit = params.env_matte == 0u || k == DIFFUSE || k == SSS || k == FUZZ;

        if k == GLASS {
            let hn = ggx_sample(v, m.alpha);
            let f = m.spec_w * fresnel(dot(v, hn), eta);
            var l = reflect(-v, hn);
            var weight = m.spec_col;
            var refracted = false;
            if rand() >= f {
                let r = refract(-v, hn, select(1.0 / eta, 1.0, m.thin));
                if dot(r, r) > 0.0 {
                    l = r;
                    refracted = true;
                    weight = select(vec3f(1.0), m.trans_col, m.trans_depth <= 0.0 && s.front);
                }
            }
            if (l.z <= 0.0) != refracted {
                break;
            }
            let g = (1.0 + ggx_lambda(v, m.alpha)) / (1.0 + ggx_lambda(v, m.alpha) + ggx_lambda(l, m.alpha));
            // What single bounces lose goes the way the others went.
            let kept = max(albedo3(GLASS_ALBEDO, v.z, rough_of(m.alpha), root_f0(select(eta, 1.0, m.thin)) + 0.5), 0.05);
            through *= weight * g / kept * ly.top * ly.under * (1.0 - m.metal) * m.trans_w / pk;
            d = frame * l;
            if refracted {
                o = s.p - s.ng * EPS;
                if !m.thin {
                    if s.front && m.trans_depth > 0.0 {
                        medium = -log(max(m.trans_col, vec3f(1e-4))) / m.trans_depth;
                    } else if !s.front {
                        medium = vec3f(0.0);
                    }
                }
            } else {
                o = s.p + s.ng * EPS;
            }
            last_pdf = 0.0;
        } else {
            let p = s.p + s.ng * EPS;
            let ls = sample_light(p);
            if ls.pdf > 0.0 && dot(ls.dir, s.ng) > 0.0 && (env_lit || !ls.env) {
                let e = eval_lobe(k, m, ly, v, to_local * ls.dir, eta);
                let cl = dot(ls.dir, n);
                if e.pdf > 0.0 && cl > 0.0 && visible(p, ls.dir, ls.dist, tau) {
                    radiance += through * ls.radiance * e.f * cl / (ls.pdf * pk) * mis(ls.pdf, e.pdf);
                }
            }
            let l = sample_dir(k, m, v);
            let e = eval_lobe(k, m, ly, v, l, eta);
            if e.pdf <= 0.0 {
                break;
            }
            d = frame * l;
            if dot(d, s.ng) <= 0.0 {
                break;
            }
            through *= e.f * l.z / (e.pdf * pk);
            o = p;
            last_pdf = e.pdf;
        }
        if bounces > 3u {
            let q = clamp(max(through.x, max(through.y, through.z)), 0.05, 0.95);
            if rand() > q {
                break;
            }
            through /= q;
        }
    }
    if all(radiance == radiance) && all(abs(radiance) < vec3f(1e30)) {
        accum[pix] += vec4f(radiance, alpha);
    }
}
