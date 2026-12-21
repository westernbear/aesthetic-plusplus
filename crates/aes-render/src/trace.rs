//! The production path tracer's inputs, packed as `trace.wgsl` reads them, and its passes.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use aes_assets::{Kind, Registry};
use aes_geom::{Transform, add, cross, dot, length, normalize, scale, sub};
use aes_ir::{LightKind, Material, NodeId, Sky, TexParam};
use aes_media::Image;
use aes_scene::{CameraPose, Frame, Resolved};
use wgpu::util::DeviceExt;

use crate::{Gpu, bvh, grade, hdr};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vert {
    p: [f32; 4],
    n: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    open: [[f32; 4]; 3],
    close: [[f32; 4]; 3],
    root: u32,
    op0: f32,
    op1: f32,
    pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuMaterial {
    v: [[f32; 4]; 12],
    tex: [[i32; 4]; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Texture {
    offset: u32,
    w: u32,
    h: u32,
    scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Light {
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
    d: [f32; 4],
    radiance: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Camera {
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    fwd: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    cam: [Camera; 2],
    size: [u32; 2],
    pass: u32,
    seed: u32,
    tan: [f32; 2],
    aperture: f32,
    focus: f32,
    env_size: [u32; 2],
    env_rotation: f32,
    env_visible: u32,
    counts: [u32; 4],
}

/// Bounces after the first hit.
const BOUNCES: u32 = 8;
/// The environment is kept at most this wide.
const ENV_WIDTH: usize = 2048;

fn v4(v: [f64; 3], w: f64) -> [f32; 4] {
    [v[0] as f32, v[1] as f32, v[2] as f32, w as f32]
}

/// Rows of the 3×4 object-to-world matrix.
fn rows(t: &Transform) -> [[f32; 4]; 3] {
    let o = t.apply([0.0; 3]);
    let cols = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| sub(t.apply(e), o));
    [0, 1, 2].map(|r| [cols[0][r] as f32, cols[1][r] as f32, cols[2][r] as f32, o[r] as f32])
}

fn camera(c: &CameraPose) -> Camera {
    let (r, u, f) = c.basis();
    Camera { eye: v4(c.eye, 1.0), right: v4(r, 0.0), up: v4(u, 0.0), fwd: v4(f, 0.0) }
}

/// Half floats, two to a u32, as `unpack2x16float` reads them.
fn pack(c: [f32; 4]) -> [u32; 2] {
    let h = c.map(|x| u32::from(half::f16::from_f32(x.clamp(-65000.0, 65000.0)).to_bits()));
    [h[0] | h[1] << 16, h[2] | h[3] << 16]
}

/// The frame at `t`, exposed over `output.shutter` centered on it, `spp` samples a pixel,
/// denoised by OIDN with the `oidn` feature. Random numbers come from `aes_ir::seed` of the
/// camera and the frame number.
pub fn production(gpu: &Gpu, scene: &Resolved, assets: &Registry, t: f64, spp: u32) -> Result<Image, String> {
    let output = &scene.scene.output;
    let fps = f64::from(output.fps);
    let half_open = output.shutter.0 / (2.0 * PI) / fps / 2.0;
    let (f0, f1, mid) = (scene.at(t - half_open), scene.at(t + half_open), scene.at(t));

    let mut nodes: Vec<bvh::Node> = vec![];
    let mut tris: Vec<[u32; 4]> = vec![];
    let mut verts: Vec<Vert> = vec![];
    let mut instances: Vec<Instance> = vec![];
    let mut table = Table::default();
    for (id, (pose, op0)) in &f0.nodes {
        let shape = &scene.shapes[id];
        let m = &shape.mesh;
        if m.triangles.is_empty() {
            continue;
        }
        let (pose1, op1) = &f1.nodes[id];
        let (local, order) = bvh::build(&m.positions, &m.triangles);
        let (root, first_tri, first_vert) = (nodes.len() as u32, tris.len() as u32, verts.len() as u32);
        nodes.extend(
            local.iter().map(|n| bvh::Node { first: n.first + if n.count == 0 { root } else { first_tri }, ..*n }),
        );
        let materials: Vec<u32> =
            shape.materials.iter().map(|mat| table.material(mat, assets)).collect::<Result<_, _>>()?;
        tris.extend(order.iter().map(|&i| {
            let [a, b, c] = m.triangles[i as usize].map(|v| v + first_vert);
            [a, b, c, materials[m.parts[i as usize] as usize]]
        }));
        verts.extend(
            m.positions
                .iter()
                .zip(&m.normals)
                .map(|(p, n)| Vert { p: [p[0], p[1], p[2], 1.0], n: [n[0], n[1], n[2], 0.0] }),
        );
        instances.push(Instance {
            open: rows(pose),
            close: rows(pose1),
            root,
            op0: *op0 as f32,
            op1: *op1 as f32,
            pad: 0,
        });
    }
    let lights = lights(scene, &mid);
    let environment = &scene.scene.look.environment;
    let gain = environment.exposure.exp2();
    let (env_size, mut env) = match &environment.sky {
        Sky::Hdri { key, .. } => {
            let bytes = assets.file(&key.0, Kind::Hdri).map_err(|e| format!("HDRI `{}`: {e}", key.0))?;
            let image = hdr::decode(&bytes).map_err(|e| format!("HDRI `{}`: {e}", key.0))?;
            let to_ap1 = grade::from_rec709();
            let (size, pixels) = shrink(image.size, image.pixels);
            (size, pixels.iter().map(|p| grade::mul(&to_ap1, p.map(f64::from))).collect::<Vec<_>>())
        }
        Sky::Flat { color } => ([64, 32], vec![color.0; 64 * 32]),
    };
    env.iter_mut().for_each(|c| *c = scale(*c, gain));
    let cdf = env_cdf(env_size, &env);
    let lit = cdf.last().is_some_and(|w| *w > 0.0) && env.iter().any(|c| grade::luma(*c) > 0.0);
    let rotation = match environment.sky {
        Sky::Hdri { rotation, .. } => rotation.0,
        Sky::Flat { .. } => 0.0,
    };

    let size = output.resolution;
    let cam = &mid.camera;
    let tan_h = aes_ir::SENSOR / (2.0 * cam.lens);
    let params = |pass: u32| Params {
        cam: [camera(&f0.camera), camera(&f1.camera)],
        size,
        pass,
        seed: (aes_ir::seed(&scene.scene.camera.id, "production") ^ (t * fps).round() as u64) as u32,
        tan: [tan_h as f32, (tan_h * f64::from(size[1]) / f64::from(size[0])) as f32],
        aperture: cam.fstop.map_or(0.0, |f| cam.lens / (2.0 * f)) as f32,
        focus: dot(sub(cam.target, cam.eye), cam.forward()) as f32,
        env_size: env_size.map(|s| s as u32),
        env_rotation: rotation as f32,
        env_visible: u32::from(environment.visible),
        counts: [instances.len() as u32, lights.len() as u32, BOUNCES, u32::from(lit)],
    };
    // Empty storage bindings are not allowed; a zeroed element stands in.
    fn bytes<T: bytemuck::Pod + bytemuck::Zeroable>(v: &[T]) -> Vec<u8> {
        if v.is_empty() { bytemuck::bytes_of(&T::zeroed()).to_vec() } else { bytemuck::cast_slice(v).to_vec() }
    }
    let env_packed: Vec<[u32; 2]> = env.iter().map(|c| pack([c[0] as f32, c[1] as f32, c[2] as f32, 1.0])).collect();
    let inputs = [
        bytes(&nodes),
        bytes(&tris),
        bytes(&verts),
        bytes(&instances),
        bytes(&table.materials),
        bytes(&table.textures),
        bytes(&table.texels),
        bytes(&lights),
        bytes(&env_packed),
        bytes(&cdf),
    ];
    #[allow(unused_mut)]
    let mut pixels = gpu.trace(&inputs, size, spp, params);
    #[cfg(feature = "oidn")]
    denoise(size, &mut pixels)?;
    Ok(Image { size, pixels })
}

/// OIDN's ray-tracing filter over the color; alpha is kept.
// ponytail: no albedo or normal guides; write them from the first hit when detail smears.
#[cfg(feature = "oidn")]
fn denoise(size: [u32; 2], pixels: &mut [[f32; 4]]) -> Result<(), String> {
    let fail = |e: oidn::Error| format!("OIDN: {e:?}");
    let device = oidn::Device::new().map_err(fail)?;
    let mut rgb: Vec<f32> = pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    oidn::RayTracing::new(&device)
        .hdr(true)
        .image_dimensions(size[0] as usize, size[1] as usize)
        .filter_in_place(&mut rgb)
        .map_err(fail)?;
    device.get_error().map_err(fail)?;
    for (p, c) in pixels.iter_mut().zip(rgb.chunks_exact(3)) {
        p[..3].copy_from_slice(c);
    }
    Ok(())
}

impl Gpu {
    /// Runs `spp` passes of `trace.wgsl` and averages them.
    fn trace(&self, inputs: &[Vec<u8>; 10], size: [u32; 2], spp: u32, params: impl Fn(u32) -> Params) -> Vec<[f32; 4]> {
        let device = &self.device;
        let pipeline = self.tracer.get_or_init(|| {
            let module = device.create_shader_module(wgpu::include_wgsl!("trace.wgsl"));
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("trace"),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let storage = |b: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: b,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let buffers: Vec<wgpu::Buffer> = inputs.iter().map(|b| storage(b)).collect();
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let accum = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: pixels * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: pixels * 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }];
        entries.extend(
            buffers
                .iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32 + 1, resource: b.as_entire_binding() }),
        );
        entries.push(wgpu::BindGroupEntry { binding: 11, resource: accum.as_entire_binding() });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        // One pass a submission keeps each dispatch short enough for a watchdog.
        for pass in 0..spp {
            self.queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&params(pass)));
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut cpass = encoder.begin_compute_pass(&Default::default());
                cpass.set_pipeline(pipeline);
                cpass.set_bind_group(0, &bind, &[]);
                cpass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
            }
            if pass + 1 == spp {
                encoder.copy_buffer_to_buffer(&accum, 0, &readback, 0, pixels * 16);
            }
            self.queue.submit([encoder.finish()]);
        }
        readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map the accumulated frame"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes the frame");
        let data = readback.slice(..).get_mapped_range().expect("mapped above");
        let sums: &[[f32; 4]] = bytemuck::cast_slice(&data);
        let n = spp.max(1) as f32;
        sums.iter().map(|s| s.map(|c| c / n)).collect()
    }
}

/// Halves an equirect image until it is at most `ENV_WIDTH` wide.
fn shrink(mut size: [usize; 2], mut px: Vec<[f32; 3]>) -> ([usize; 2], Vec<[f32; 3]>) {
    while size[0] > ENV_WIDTH {
        let [w, h] = [size[0] / 2, size[1] / 2];
        px = (0..w * h)
            .map(|i| {
                let (x, y) = (2 * (i % w), 2 * (i / w));
                let at = |dx: usize, dy: usize| px[(y + dy) * size[0] + x + dx];
                let s = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                [0, 1, 2].map(|k| s.iter().map(|p| p[k]).sum::<f32>() / 4.0)
            })
            .collect();
        size = [w, h];
    }
    (size, px)
}

/// The marginal CDF over rows, then each row's CDF, weighted by luminance and solid angle.
fn env_cdf([w, h]: [usize; 2], px: &[[f64; 3]]) -> Vec<f32> {
    let mut rows = vec![0.0; h];
    let mut cdf = vec![0.0f32; h + w * h];
    for (y, row) in rows.iter_mut().enumerate() {
        let sin = ((y as f64 + 0.5) / h as f64 * PI).sin();
        let mut sum = 0.0;
        for x in 0..w {
            sum += grade::luma(px[y * w + x]).max(0.0) * sin;
            cdf[h + y * w + x] = sum as f32;
        }
        for c in &mut cdf[h + y * w..h + (y + 1) * w] {
            *c = if sum > 0.0 { (f64::from(*c) / sum) as f32 } else { 0.0 };
        }
        *row = sum;
    }
    let total: f64 = rows.iter().sum();
    let mut run = 0.0;
    for (y, r) in rows.iter().enumerate() {
        run += r;
        cdf[y] = if total > 0.0 { (run / total) as f32 } else { 0.0 };
    }
    cdf
}

/// Lights at `frame`: azimuths turn from the camera's rest direction about its target.
/// Area lights emit `2^exposure` spread over their area (UsdLux `normalize`), suns
/// `2^exposure` of irradiance.
fn lights(scene: &Resolved, frame: &Frame) -> Vec<Light> {
    let rest = &scene.rest_camera;
    let back = sub(rest.eye, rest.target);
    let base = back[0].atan2(back[2]);
    let center = |id: &NodeId| {
        let (pose, _) = &frame.nodes[id];
        let (lo, hi) = scene.shapes[id].bounds();
        if lo[0] > hi[0] { pose.apply([0.0; 3]) } else { pose.apply(scale(add(lo, hi), 0.5)) }
    };
    scene
        .scene
        .look
        .lights
        .iter()
        .map(|l| {
            let (az, el) = (base + l.azimuth.0, l.elevation.0);
            let dir = [az.sin() * el.cos(), el.sin(), az.cos() * el.cos()];
            let color = grade::blackbody(l.kelvin);
            let power = l.exposure.exp2();
            match &l.kind {
                LightKind::Area { size, distance, target } => {
                    let aim = target.as_ref().map_or(frame.camera.target, center);
                    let right = if cross([0.0, 1.0, 0.0], dir) == [0.0; 3] {
                        [1.0, 0.0, 0.0]
                    } else {
                        normalize(cross([0.0, 1.0, 0.0], dir))
                    };
                    let up = cross(dir, right);
                    let area = size[0].0 * size[1].0;
                    Light {
                        a: v4(add(aim, scale(dir, distance.0)), 0.0),
                        b: v4(scale(right, size[0].0), 0.0),
                        c: v4(scale(up, size[1].0), 0.0),
                        d: v4(scale(dir, -1.0), area),
                        radiance: v4(scale(color, power / area), 0.0),
                    }
                }
                LightKind::Sun { angle } => {
                    let cos_half = (angle.0.max(1e-3) / 2.0).cos();
                    let solid = 2.0 * PI * (1.0 - cos_half);
                    Light {
                        a: [0.0, 0.0, 0.0, 1.0],
                        b: [0.0; 4],
                        c: [0.0; 4],
                        d: v4(normalize(dir), cos_half),
                        radiance: v4(scale(color, power / solid), 0.0),
                    }
                }
            }
        })
        .filter(|l| length([l.radiance[0], l.radiance[1], l.radiance[2]].map(f64::from)) > 0.0)
        .collect()
}

/// Materials and textures in the shader's layout, each image loaded once.
#[derive(Default)]
struct Table {
    materials: Vec<GpuMaterial>,
    textures: Vec<Texture>,
    texels: Vec<[u32; 2]>,
    images: BTreeMap<(String, bool), (u32, u32, u32)>,
}

impl Table {
    fn material(&mut self, m: &Material, assets: &Registry) -> Result<u32, String> {
        let mut tex = [[-1i32; 4]; 2];
        for t in &m.textures {
            let slot = match t.param {
                TexParam::BaseColor => 0,
                TexParam::BaseMetalness => 1,
                TexParam::SpecularRoughness => 2,
                TexParam::CoatRoughness => 3,
                TexParam::GeometryOpacity => 4,
                TexParam::Normal => 5,
            };
            let (offset, w, h) = self.image(&t.image.0, t.param == TexParam::BaseColor, assets)?;
            tex[slot / 4][slot % 4] = self.textures.len() as i32;
            self.textures.push(Texture { offset, w, h, scale: t.scale as f32 });
        }
        let c = |c: aes_ir::Rgb, w: f64| v4(c.0, w);
        let emission = scale(m.emission_color.0, m.emission_luminance);
        self.materials.push(GpuMaterial {
            v: [
                c(m.base_color, m.base_weight),
                c(m.specular_color, m.specular_weight),
                v4([m.base_metalness, m.base_diffuse_roughness, m.specular_roughness], m.specular_roughness_anisotropy),
                c(m.transmission_color, m.transmission_weight),
                [
                    m.specular_ior as f32,
                    m.transmission_depth.0 as f32,
                    m.transmission_dispersion_scale as f32,
                    m.transmission_dispersion_abbe_number as f32,
                ],
                c(m.subsurface_color, m.subsurface_weight),
                c(m.fuzz_color, m.fuzz_weight),
                c(m.coat_color, m.coat_weight),
                [m.coat_roughness, m.coat_roughness_anisotropy, m.coat_ior, m.coat_darkening].map(|x| x as f32),
                v4(emission, m.geometry_opacity),
                [
                    m.thin_film_weight as f32,
                    (m.thin_film_thickness.0 * 1e9) as f32,
                    m.thin_film_ior as f32,
                    if m.geometry_thin_walled { 1.0 } else { 0.0 },
                ],
                [m.fuzz_roughness as f32, 0.0, 0.0, 0.0],
            ],
            tex,
        });
        Ok(self.materials.len() as u32 - 1)
    }

    /// A PNG from the registry: sRGB Rec.709 to linear ACEScg for colors, raw otherwise.
    // ponytail: PNG only, sampled nearest without mips; add JPEG when a provider needs it.
    fn image(&mut self, key: &str, color: bool, assets: &Registry) -> Result<(u32, u32, u32), String> {
        if let Some(found) = self.images.get(&(key.to_string(), color)) {
            return Ok(*found);
        }
        let bytes = assets.file(key, Kind::Image).map_err(|e| format!("image `{key}`: {e}"))?;
        let (w, h, px) = png_rgba(&bytes).map_err(|e| format!("image `{key}`: {e}"))?;
        let to_ap1 = grade::from_rec709();
        let decode = |c: f32| {
            let c = f64::from(c);
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let offset = self.texels.len() as u32;
        self.texels.extend(px.iter().map(|p| {
            if color {
                let lin = grade::mul(&to_ap1, [p[0], p[1], p[2]].map(decode));
                pack([lin[0] as f32, lin[1] as f32, lin[2] as f32, p[3]])
            } else {
                pack(*p)
            }
        }));
        let found = (offset, w, h);
        self.images.insert((key.to_string(), color), found);
        Ok(found)
    }
}

fn png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<[f32; 4]>), png::DecodingError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf)?;
    let (color, depth) = (info.color_type, info.bit_depth);
    let samples: Vec<f32> = match depth {
        png::BitDepth::Sixteen => buf[..info.buffer_size()]
            .chunks_exact(2)
            .map(|b| f32::from(u16::from_be_bytes([b[0], b[1]])) / 65535.0)
            .collect(),
        _ => buf[..info.buffer_size()].iter().map(|b| f32::from(*b) / 255.0).collect(),
    };
    let px = match color {
        png::ColorType::Grayscale => samples.iter().map(|g| [*g, *g, *g, 1.0]).collect(),
        png::ColorType::GrayscaleAlpha => samples.chunks_exact(2).map(|g| [g[0], g[0], g[0], g[1]]).collect(),
        png::ColorType::Rgb => samples.chunks_exact(3).map(|c| [c[0], c[1], c[2], 1.0]).collect(),
        _ => samples.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
    };
    Ok((info.width, info.height, px))
}
