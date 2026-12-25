//! Fields as shader code: a scene's own functions, written after `trace.wgsl` and
//! `field.wgsl`, that vary each material's parameters over the surface.

use std::collections::{BTreeMap, HashMap};

use aes_geom::Transform;
use aes_ir::{
    BlendMode, CellFeature, Channel, Field, GradientShape, Material, MathOp, RampEase, Space, VaryParam, WaveProfile,
    WaveShape,
};

/// Node bounds, which `Space::Box` reads.
pub type Bounds = ([f64; 3], [f64; 3]);

/// What each function does for each number of a material: bodies in order, with the materials
/// that share one.
#[derive(Default)]
pub struct Code {
    vary: BTreeMap<String, Vec<u32>>,
    solid: BTreeMap<String, Vec<u32>>,
    height: BTreeMap<String, Vec<u32>>,
}

impl Code {
    /// Adds material number `slot`, on a node with `bounds`. Whether it has a height.
    pub fn add(&mut self, slot: u32, m: &Material, bounds: Bounds) -> bool {
        let body = |of: &[(VaryParam, &str)]| {
            let mut w = Writer { bounds, lines: vec![], known: HashMap::new() };
            let mut sets = vec![];
            for v in &m.varying {
                if let Some((_, target)) = of.iter().find(|(p, _)| *p == v.param) {
                    let value = w.field(&v.field);
                    let color = matches!(v.param, VaryParam::BaseColor | VaryParam::EmissionColor);
                    sets.push(if color {
                        format!("{target} = {value};")
                    } else {
                        format!("{target} = f_mean({value});")
                    });
                }
            }
            (!sets.is_empty()).then(|| [w.lines, sets].concat().join("\n            "))
        };
        let vary = body(&[
            (VaryParam::BaseColor, "(*r).base"),
            (VaryParam::BaseMetalness, "(*r).metal"),
            (VaryParam::SpecularRoughness, "(*r).rough"),
            (VaryParam::CoatWeight, "(*r).coat"),
            (VaryParam::CoatRoughness, "(*r).coat_rough"),
            (VaryParam::TransmissionWeight, "(*r).trans"),
            (VaryParam::GeometryOpacity, "(*r).opacity"),
            (VaryParam::EmissionColor, "(*r).glow"),
            (VaryParam::EmissionLuminance, "(*r).nits"),
        ]);
        let solid =
            body(&[(VaryParam::TransmissionWeight, "(*r).trans"), (VaryParam::GeometryOpacity, "(*r).opacity")]);
        let height = body(&[(VaryParam::Height, "h")]);
        let has_height = height.is_some();
        for (into, body) in [(&mut self.vary, vary), (&mut self.solid, solid), (&mut self.height, height)] {
            if let Some(body) = body {
                into.entry(body).or_default().push(slot);
            }
        }
        has_height
    }

    pub fn is_empty(&self) -> bool {
        self.vary.is_empty() && self.height.is_empty()
    }

    /// The functions `trace.wgsl` calls.
    pub fn wgsl(&self) -> String {
        let switch = |cases: &BTreeMap<String, Vec<u32>>| {
            let cases: String = cases
                .iter()
                .map(|(body, slots)| {
                    let slots: Vec<String> = slots.iter().map(|s| format!("{s}u")).collect();
                    format!("        case {}: {{\n            {body}\n        }}\n", slots.join(", "))
                })
                .collect();
            if cases.is_empty() {
                String::new()
            } else {
                format!("    switch s.mat {{\n{cases}        default: {{}}\n    }}\n")
            }
        };
        format!(
            "\nfn vary(s: Surface, r: ptr<function, Raw>) {{\n{}}}\n\
             \nfn vary_solid(s: Surface, r: ptr<function, Raw>) {{\n{}}}\n\
             \nfn vary_height(s: Surface) -> f32 {{\n    var h = 0.0;\n{}    return h;\n}}\n",
            switch(&self.vary),
            switch(&self.solid),
            switch(&self.height)
        )
    }
}

/// Lines of WGSL, each naming one field's value, a repeated one only once.
struct Writer {
    bounds: Bounds,
    lines: Vec<String>,
    known: HashMap<String, String>,
}

/// A literal, in parentheses if it has a sign.
fn num(v: f64) -> String {
    let v = v as f32;
    if v.is_sign_negative() { format!("({v:?})") } else { format!("{v:?}") }
}

fn vec3(v: [f64; 3]) -> String {
    format!("vec3f({}, {}, {})", num(v[0]), num(v[1]), num(v[2]))
}

impl Writer {
    fn name(&mut self, value: String) -> String {
        if let Some(name) = self.known.get(&value) {
            return name.clone();
        }
        let name = format!("v{}", self.lines.len());
        self.lines.push(format!("let {name} = {value};"));
        self.known.insert(value, name.clone());
        name
    }

    fn at(&mut self, at: &Option<Box<Field>>) -> String {
        at.as_ref().map_or("s.obj".into(), |f| self.field(f))
    }

    /// The name of a `vec3f` that holds `f`.
    fn field(&mut self, f: &Field) -> String {
        let value = match f {
            Field::Constant { value } => vec3([*value; 3]),
            Field::Tint { color } => vec3(color.0),
            Field::Coord { space } => match space {
                Space::Object => "s.obj".into(),
                Space::Box => {
                    let (lo, hi) = self.bounds;
                    let k = std::array::from_fn(|i| if hi[i] > lo[i] { 1.0 / (hi[i] - lo[i]) } else { 0.0 });
                    format!("(s.obj - {}) * {}", vec3(lo), vec3(k))
                }
                Space::Uv => "vec3f(s.uv, 0.0)".into(),
                Space::Normal => "s.objn".into(),
            },
            Field::Noise { at, scale, detail, roughness, lacunarity, distortion, w, color } => {
                let p = self.at(at);
                format!(
                    "f_noise(vec4f({p}, {}) * {}, {}, {}, {}, {}, {}, {color})",
                    num(*w),
                    num(*scale),
                    *w != 0.0,
                    num(detail.clamp(0.0, 15.0)),
                    num(roughness.max(0.0)),
                    num(*lacunarity),
                    num(*distortion)
                )
            }
            Field::Cells { at, scale, feature, randomness, w } => {
                let p = self.at(at);
                let what = match feature {
                    CellFeature::F1 => 0,
                    CellFeature::F2 => 1,
                    CellFeature::Edge => 2,
                    CellFeature::Color => 3,
                };
                let (w, scale, four) = (num(*w), num(*scale), *w != 0.0);
                format!("f_cells(vec4f({p}, {w}) * {scale}, {four}, {what}u, {})", num(*randomness))
            }
            Field::Wave { at, scale, shape, profile, distortion, detail, detail_scale, detail_roughness, phase } => {
                let p = self.at(at);
                let q = self.name(format!("({p} * {} + 0.000001) * 0.999999", num(*scale)));
                let n = match shape {
                    WaveShape::BandsX => format!("{q}.x * 20.0"),
                    WaveShape::BandsY => format!("{q}.y * 20.0"),
                    WaveShape::BandsZ => format!("{q}.z * 20.0"),
                    WaveShape::BandsDiagonal => format!("({q}.x + {q}.y + {q}.z) * 10.0"),
                    WaveShape::RingsX => format!("length({q}.yz) * 20.0"),
                    WaveShape::RingsY => format!("length({q}.xz) * 20.0"),
                    WaveShape::RingsZ => format!("length({q}.xy) * 20.0"),
                    WaveShape::RingsSpherical => format!("length({q}) * 20.0"),
                };
                let profile = match profile {
                    WaveProfile::Sine => 0,
                    WaveProfile::Saw => 1,
                    WaveProfile::Triangle => 2,
                };
                format!(
                    "f_wave({n} + {}, {q} * {}, {profile}u, {}, {}, {})",
                    num(phase.0),
                    num(*detail_scale),
                    num(*distortion),
                    num(detail.clamp(0.0, 15.0)),
                    num(detail_roughness.max(0.0))
                )
            }
            Field::Checker { at, scale, a, b } => {
                let (p, a, b) = (self.at(at), self.field(a), self.field(b));
                format!("select({b}, {a}, f_checker({p} * {}))", num(*scale))
            }
            Field::Brick { at, scale, a, b, mortar, mortar_size, width, height, offset } => {
                let p = self.at(at);
                let (a, b, mortar) = (self.field(a), self.field(b), self.field(mortar));
                let [scale, size, width, height, offset] = [scale, mortar_size, width, height, offset].map(|v| num(*v));
                format!("f_brick({p} * {scale}, {a}, {b}, {mortar}, {size}, {width}, {height}, {offset})")
            }
            Field::Gradient { at, shape } => {
                let p = self.at(at);
                let ball = format!("max(0.999999 - length({p}), 0.0)");
                let v = match shape {
                    GradientShape::Linear => format!("{p}.x"),
                    GradientShape::Quadratic => format!("max({p}.x, 0.0) * max({p}.x, 0.0)"),
                    GradientShape::Easing => format!("f_smooth(clamp({p}.x, 0.0, 1.0))"),
                    GradientShape::Diagonal => format!("({p}.x + {p}.y) * 0.5"),
                    GradientShape::Radial => format!("atan2({p}.y, {p}.x) / (2.0 * PI) + 0.5"),
                    GradientShape::Spherical => ball,
                    GradientShape::QuadraticSphere => format!("{ball} * {ball}"),
                };
                format!("vec3f(clamp({v}, 0.0, 1.0))")
            }
            Field::Ramp { of, stops, ease } => {
                let of = self.field(of);
                let t = self.name(format!("f_mean({of})"));
                let mut c = stops.first().map_or("vec3f(0.0)".into(), |s| vec3(s.color.0));
                for w in stops.windows(2) {
                    let (from, to, next) = (num(w[0].at), num(w[1].at), vec3(w[1].color.0));
                    c = self.name(if *ease == RampEase::Step || w[1].at <= w[0].at {
                        format!("select({c}, {next}, {t} >= {to})")
                    } else {
                        let k = format!("clamp(({t} - {from}) / ({to} - {from}), 0.0, 1.0)");
                        let k = if *ease == RampEase::Smooth { format!("f_smooth({k})") } else { k };
                        format!("mix({c}, {next}, {k})")
                    });
                }
                c
            }
            Field::Blend { mode, amount, a, b } => {
                let (amount, a, b) = (self.field(amount), self.field(a), self.field(b));
                let t = self.name(format!("clamp(f_mean({amount}), 0.0, 1.0)"));
                match mode {
                    BlendMode::Mix => format!("mix({a}, {b}, {t})"),
                    BlendMode::Add => format!("{a} + {b} * {t}"),
                    BlendMode::Subtract => format!("{a} - {b} * {t}"),
                    BlendMode::Multiply => format!("mix({a}, {a} * {b}, {t})"),
                    BlendMode::Screen => format!("1.0 - (1.0 - {t} * {b}) * (1.0 - {a})"),
                    BlendMode::Overlay => format!("f_overlay({t}, {a}, {b})"),
                    BlendMode::SoftLight => {
                        format!("mix({a}, (1.0 - {a}) * {b} * {a} + {a} * (1.0 - (1.0 - {b}) * (1.0 - {a})), {t})")
                    }
                    BlendMode::LinearLight => format!("{a} + {t} * (2.0 * {b} - 1.0)"),
                    BlendMode::Darken => format!("mix({a}, min({a}, {b}), {t})"),
                    BlendMode::Lighten => format!("mix({a}, max({a}, {b}), {t})"),
                    BlendMode::Difference => format!("mix({a}, abs({a} - {b}), {t})"),
                    BlendMode::Divide => {
                        format!("select(mix({a}, f_div({a}, {b}), {t}), {a}, {b} == vec3f(0.0))")
                    }
                }
            }
            Field::Math { op, a, b } => {
                let a = self.field(a);
                let one = |f: &str| format!("{f}({a})");
                match op {
                    MathOp::Sine => one("sin"),
                    MathOp::Cosine => one("cos"),
                    MathOp::Absolute => one("abs"),
                    MathOp::Fraction => one("fract"),
                    MathOp::Clamp => format!("clamp({a}, vec3f(0.0), vec3f(1.0))"),
                    MathOp::SquareRoot => format!("sqrt(max({a}, vec3f(0.0)))"),
                    MathOp::Magnitude => format!("vec3f(length({a}))"),
                    MathOp::Normalize => one("f_unitv"),
                    MathOp::Luminance => {
                        let [r, g, b] = aes_ir::AP1_LUMA;
                        format!("vec3f(dot({a}, vec3f({r}, {g}, {b})))")
                    }
                    _ => {
                        let b = self.field(b);
                        match op {
                            MathOp::Add => format!("{a} + {b}"),
                            MathOp::Subtract => format!("{a} - {b}"),
                            MathOp::Multiply => format!("{a} * {b}"),
                            MathOp::Divide => format!("f_div({a}, {b})"),
                            MathOp::Minimum => format!("min({a}, {b})"),
                            MathOp::Maximum => format!("max({a}, {b})"),
                            MathOp::Greater => format!("select(vec3f(0.0), vec3f(1.0), {a} > {b})"),
                            MathOp::Less => format!("select(vec3f(0.0), vec3f(1.0), {a} < {b})"),
                            // `a - b * trunc(a / b)`, as `%` is, and 0 for a zero `b`.
                            MathOp::Modulo => {
                                format!("select({a} - {b} * trunc(f_div({a}, {b})), vec3f(0.0), {b} == vec3f(0.0))")
                            }
                            MathOp::Snap => format!("floor(f_div({a}, {b})) * {b}"),
                            _ => format!("vec3f(f_pow({a}.x, {b}.x), f_pow({a}.y, {b}.y), f_pow({a}.z, {b}.z))"),
                        }
                    }
                }
            }
            Field::Moved { at, by, turn, scale } => {
                let p = self.at(at);
                let t = Transform::from_euler([0.0; 3], turn.map(|a| a.0));
                let col = |i: usize| vec3(t.rotate(std::array::from_fn(|k| if k == i { scale[i] } else { 0.0 })));
                format!("mat3x3f({}, {}, {}) * {p} + {}", col(0), col(1), col(2), vec3(*by))
            }
            Field::Rim { blend } => format!("f_rim(s.facing, {})", num(*blend)),
            Field::Part { of, channel } => {
                let of = self.field(of);
                match channel {
                    Channel::R => format!("{of}.xxx"),
                    Channel::G => format!("{of}.yyy"),
                    Channel::B => format!("{of}.zzz"),
                    Channel::A => vec3([1.0; 3]),
                }
            }
            Field::Join { x, y, z } => {
                let [x, y, z] = [x, y, z].map(|f| self.field(f));
                format!("vec3f(f_mean({x}), f_mean({y}), f_mean({z}))")
            }
            Field::Hue { of, hue, saturation, value } => {
                let of = self.field(of);
                format!("f_hue({of}, {}, {}, {})", num(*hue), num(*saturation), num(*value))
            }
        };
        self.name(value)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aes_geom::field::{Spot, eval};
    use aes_ir::{Angle, Rgb, Stop, Varying};
    use wgpu::util::DeviceExt;

    fn one(v: f64) -> Box<Field> {
        Box::new(Field::Constant { value: v })
    }

    /// Every kind of field and every option of each.
    pub fn every() -> Vec<Field> {
        let tint = |c| Box::new(Field::Tint { color: Rgb(c) });
        let noise = |w, color| Field::Noise {
            at: None,
            scale: 3.1,
            detail: 2.5,
            roughness: 0.6,
            lacunarity: 2.1,
            distortion: 0.4,
            w,
            color,
        };
        let (warm, cold) = (tint([0.8, 0.4, 0.1]), tint([0.1, 0.3, 0.9]));
        let stops = [(0.2, [0.1, 0.0, 0.5]), (0.5, [0.9, 0.2, 0.0]), (0.5, [0.0, 0.7, 0.0]), (0.9, [1.0; 3])];
        let stops = stops.map(|(at, c)| Stop { at, color: Rgb(c) }).to_vec();
        let mut all = vec![noise(0.0, false), noise(0.0, true), noise(0.7, true)];
        for space in [Space::Object, Space::Box, Space::Uv, Space::Normal] {
            all.push(Field::Coord { space });
        }
        for feature in [CellFeature::F1, CellFeature::F2, CellFeature::Edge, CellFeature::Color] {
            for w in [0.0, 0.6] {
                all.push(Field::Cells { at: None, scale: 2.3, feature, randomness: 0.8, w });
            }
        }
        use WaveShape::*;
        for (i, shape) in
            [BandsX, BandsY, BandsZ, BandsDiagonal, RingsX, RingsY, RingsZ, RingsSpherical].into_iter().enumerate()
        {
            all.push(Field::Wave {
                at: None,
                scale: 0.7,
                shape,
                profile: [WaveProfile::Sine, WaveProfile::Saw, WaveProfile::Triangle][i % 3],
                distortion: (i % 2) as f64,
                detail: 2.0,
                detail_scale: 1.2,
                detail_roughness: 0.45,
                phase: Angle(0.3),
            });
        }
        all.push(Field::Checker { at: None, scale: 2.3, a: warm.clone(), b: cold.clone() });
        all.push(Field::Brick {
            at: None,
            scale: 1.1,
            a: warm.clone(),
            b: cold.clone(),
            mortar: one(0.2),
            mortar_size: 0.03,
            width: 0.5,
            height: 0.25,
            offset: 0.5,
        });
        use GradientShape::*;
        for shape in [Linear, Quadratic, Easing, Diagonal, Spherical, QuadraticSphere, Radial] {
            all.push(Field::Gradient { at: None, shape });
        }
        for ease in [RampEase::Linear, RampEase::Smooth, RampEase::Step] {
            all.push(Field::Ramp { of: Box::new(noise(0.0, false)), stops: stops.clone(), ease });
        }
        use BlendMode as B;
        for mode in [
            B::Mix,
            B::Add,
            B::Subtract,
            B::Multiply,
            B::Screen,
            B::Overlay,
            B::SoftLight,
            B::LinearLight,
            B::Darken,
            B::Lighten,
            B::Difference,
            B::Divide,
        ] {
            all.push(Field::Blend { mode, amount: one(0.6), a: Box::new(noise(0.0, true)), b: cold.clone() });
        }
        let coord = || Box::new(Field::Coord { space: Space::Object });
        use MathOp as M;
        for op in [
            M::Add,
            M::Subtract,
            M::Multiply,
            M::Divide,
            M::Power,
            M::Minimum,
            M::Maximum,
            M::Greater,
            M::Less,
            M::Modulo,
            M::Snap,
            M::Sine,
            M::Cosine,
            M::Absolute,
            M::Fraction,
            M::Clamp,
            M::SquareRoot,
            M::Magnitude,
            M::Normalize,
            M::Luminance,
        ] {
            all.push(Field::Math { op, a: coord(), b: tint([0.7, 2.0, 0.0]) });
        }
        let moved = Field::Moved {
            at: None,
            by: [0.1, -0.2, 0.3],
            turn: [Angle(0.4), Angle(-1.1), Angle(2.0)],
            scale: [1.0, 2.0, -0.5],
        };
        for channel in [Channel::R, Channel::G, Channel::B, Channel::A] {
            all.push(Field::Part { of: Box::new(moved.clone()), channel });
        }
        all.push(Field::Join { x: one(0.1), y: coord(), z: Box::new(moved) });
        for hue in [0.5, 0.62, 0.9] {
            all.push(Field::Hue { of: warm.clone(), hue, saturation: 1.3, value: 0.8 });
        }
        all
    }

    /// `Material`s whose base color is each of `fields`.
    pub fn painted(fields: &[Field]) -> Vec<Material> {
        let paint = |f: &Field| Material {
            varying: vec![Varying { param: VaryParam::BaseColor, field: f.clone() }],
            ..Material::DEFAULT
        };
        fields.iter().map(paint).collect()
    }

    #[test]
    fn the_gpu_reads_every_field_as_the_cpu_does() {
        let fields = every();
        let (lo, hi) = ([-1.0, -1.0, -1.0], [2.0, 1.0, 0.5]);
        let mut code = Code::default();
        for (i, m) in painted(&fields).iter().enumerate() {
            code.add(i as u32, m, (lo, hi));
        }
        let spots: Vec<Spot> = [[0.13, 0.27, -0.41], [1.9, -0.6, 0.35], [-0.75, 0.31, 0.01], [0.62, 0.93, 0.44]]
            .into_iter()
            .map(|at| Spot {
                at,
                normal: [0.6, 0.0, 0.8],
                uv: [at[0], 0.7],
                lo: lo.map(|c| c as f32),
                hi: hi.map(|c| c as f32),
            })
            .collect();
        let src = format!(
            "const PI: f32 = 3.14159265;
             struct Surface {{ obj: vec3f, objn: vec3f, uv: vec2f, mat: u32, facing: f32 }}
             struct Raw {{ base: vec3f, metal: f32, glow: vec3f, rough: f32, coat: f32, coat_rough: f32, trans: f32, opacity: f32, nits: f32 }}
             @group(0) @binding(0) var<storage, read> spots: array<vec4f>;
             @group(0) @binding(1) var<storage, read_write> out: array<vec4f>;
             {}{}
             @compute @workgroup_size(1)
             fn main(@builtin(global_invocation_id) id: vec3u) {{
                 let p = spots[id.y].xyz;
                 let s = Surface(p, vec3f(0.6, 0.0, 0.8), vec2f(p.x, 0.7), id.x, 0.5);
                 var r: Raw;
                 vary(s, &r);
                 out[id.y * {}u + id.x] = vec4f(r.base, 1.0);
             }}",
            include_str!("field.wgsl"),
            code.wgsl(),
            fields.len()
        );
        let gpu = crate::Gpu::new().unwrap();
        let at: Vec<[f32; 4]> = spots.iter().map(|s| [s.at[0], s.at[1], s.at[2], 0.0]).collect();
        let count = (fields.len() * spots.len()) as u64;
        let device = &gpu.device;
        let make = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: count * 16,
                usage,
                mapped_at_creation: false,
            })
        };
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&at),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = make(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let read = make(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
        let pipeline = gpu.compute(&src);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: input.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: out.as_entire_binding() },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(fields.len() as u32, spots.len() as u32, 1);
        }
        encoder.copy_buffer_to_buffer(&out, 0, &read, 0, count * 16);
        gpu.queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let got: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&read.slice(..).get_mapped_range().unwrap());
        for (i, field) in fields.iter().enumerate() {
            for (k, spot) in spots.iter().enumerate() {
                let (got, want) = (got[k * fields.len() + i], eval(field, spot));
                let near = (0..3).all(|c| (got[c] - want[c]).abs() < 3e-3 * want[c].abs().max(1.0));
                assert!(near, "{field:?} at {:?}: GPU {got:?}, CPU {want:?}", spot.at);
            }
        }
    }
}
