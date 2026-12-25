//! The production path tracer's inputs, packed as `trace.wgsl` reads them, and its passes.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use aes_assets::Registry;
use aes_geom::{Transform, cross, length, normalize, scale, sub};
use aes_ir::{LightKind, Mapping, Material, NodeId, Projection, Rgb, Sky, TexParam};
use aes_media::Image;
use aes_scene::{CameraPose, Frame, Resolved};
use wgpu::util::DeviceExt;

use crate::{Gpu, albedo, bvh, field, grade};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vert {
    /// Position and u.
    p: [f32; 4],
    /// Normal and v.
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
    uv: u32,
    channel: u32,
    pad: [u32; 2],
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
    /// w: the aperture's radius.
    eye: [f32; 4],
    /// w: half the frame's width, as `CameraPose::half` gives it.
    right: [f32; 4],
    /// w: half its height.
    up: [f32; 4],
    /// w: the distance in focus.
    fwd: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    cam: [Camera; 2],
    size: [u32; 2],
    pass: u32,
    seed: u32,
    /// What the sky's texels are times.
    sky: [f32; 4],
    env_size: [u32; 2],
    env_rotation: f32,
    env_visible: u32,
    counts: [u32; 4],
    top: u32,
    orthographic: u32,
    layers: u32,
    env_matte: u32,
    hide_backs: [u32; 4],
    shift: [f32; 4],
    backdrop: [f32; 4],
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

fn camera(c: &CameraPose, size: [u32; 2]) -> Camera {
    let (r, u, f) = c.basis();
    let [w, h] = c.half(size);
    let aperture = c.fstop.map_or(0.0, |f| c.lens / (2.0 * f));
    Camera { eye: v4(c.eye, aperture), right: v4(r, w), up: v4(u, h), fwd: v4(f, length(sub(c.target, c.eye))) }
}

/// Half floats, two to a u32, as `unpack2x16float` reads them.
fn pack(c: [f32; 4]) -> [u32; 2] {
    let h = c.map(|x| u32::from(half::f16::from_f32(x.clamp(-65000.0, 65000.0)).to_bits()));
    [h[0] | h[1] << 16, h[2] | h[3] << 16]
}

/// A scene on the GPU, to trace at any time. Its meshes, textures and sky are loaded once; a
/// frame brings the poses, materials, lights and camera of its instant.
pub struct Tracer<'a> {
    gpu: &'a Gpu,
    scene: &'a Resolved,
    pipeline: wgpu::ComputePipeline,
    meshes: Vec<Mesh>,
    /// Each material's textures, the meshes' materials one after another.
    textures: Vec<[[i32; 4]; 2]>,
    env_size: [u32; 2],
    /// False for a sky without light.
    env_lit: bool,
    /// Where the albedo tables start behind the sky's CDF.
    tables: u32,
    /// The sky lights matte surfaces and shows in none that reflect or let light through, as the
    /// ambient and hemisphere lights of real-time renderers do.
    pub matte_sky: bool,
    /// The camera sees through the backs of surfaces, as in real-time renderers, which draw one
    /// side of each. Light meets them all the same.
    pub hide_backs: bool,
    /// The meshes' hierarchies, then from `top` on the frame's, whose leaves are instances.
    nodes: wgpu::Buffer,
    top: u32,
    /// By binding, for the inputs that stay.
    fixed: Vec<(u32, wgpu::Buffer)>,
    params: wgpu::Buffer,
    accum: wgpu::Buffer,
    readback: wgpu::Buffer,
    #[cfg(feature = "oidn")]
    oidn: oidn::Device,
}

/// A node's mesh: its hierarchy's root and its bounds.
struct Mesh {
    id: NodeId,
    root: u32,
    bounds: bvh::Bounds,
}

/// Images a pixel accumulates: color, and for OIDN the albedo and normal of what it shows.
const LAYERS: usize = if cfg!(feature = "oidn") { 3 } else { 1 };

impl<'a> Tracer<'a> {
    pub fn new(gpu: &'a Gpu, scene: &'a Resolved, assets: &Registry) -> Result<Self, String> {
        let limits = gpu.device.limits();
        let room = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let mut nodes: Vec<bvh::Node> = vec![];
        let mut tris: Vec<[u32; 4]> = vec![];
        let mut verts: Vec<Vert> = vec![];
        let mut meshes = vec![];
        let mut table = Table { room: (room / 8) as usize, ..Default::default() };
        let mut textures: Vec<[[i32; 4]; 2]> = vec![];
        let mut code = field::Code::default();
        for (id, shape) in &scene.shapes {
            let m = &shape.mesh;
            if m.triangles.is_empty() || !scene.rest.contains_key(id) {
                continue;
            }
            let corners = |t: &[u32; 3]| bvh::bounds(t.iter().map(|i| m.positions[*i as usize]));
            let (local, order) = bvh::build(&m.triangles.iter().map(corners).collect::<Vec<_>>(), 4);
            let (root, first_tri, first_vert) = (nodes.len() as u32, tris.len() as u32, verts.len() as u32);
            nodes.extend(
                local.iter().map(|n| bvh::Node { first: n.first + if n.count == 0 { root } else { first_tri }, ..*n }),
            );
            let first_material = textures.len() as u32;
            for material in &shape.materials {
                let mut tex = table.textures_of(material, assets)?;
                if code.add(textures.len() as u32, material, shape.bounds()) {
                    tex[1][3] = 1;
                }
                textures.push(tex);
            }
            tris.extend(order.iter().map(|&i| {
                let [a, b, c] = m.triangles[i as usize].map(|v| v + first_vert);
                [a, b, c, first_material + m.parts[i as usize]]
            }));
            verts.extend(m.positions.iter().zip(&m.normals).enumerate().map(|(i, (p, n))| {
                let [u, v] = m.uvs.get(i).copied().unwrap_or_default();
                Vert { p: [p[0], p[1], p[2], u], n: [n[0], n[1], n[2], v] }
            }));
            meshes.push(Mesh { id: id.clone(), root, bounds: (local[0].lo, local[0].hi) });
        }
        let (env_size, env) = match &scene.scene.look.environment.sky {
            Sky::Hdri { key, .. } => {
                let image = assets.hdri(&key.0).map_err(|e| format!("HDRI `{}`: {e}", key.0))?;
                let (size, pixels) = shrink(image.size, image.pixels);
                (size, pixels.iter().map(|p| Rgb::from_rec709(p.map(f64::from)).0).collect::<Vec<_>>())
            }
            // White: the color comes with the frame.
            Sky::Flat { .. } => ([64, 32], vec![[1.0; 3]; 64 * 32]),
        };
        let mut cdf = env_cdf(env_size, &env);
        let env_lit = cdf.last().is_some_and(|w| *w > 0.0);
        let tables = cdf.len() as u32;
        cdf.extend(albedo::tables());
        let env_packed: Vec<[u32; 2]> =
            env.iter().map(|c| pack([c[0] as f32, c[1] as f32, c[2] as f32, 1.0])).collect();

        let top = nodes.len() as u32;
        // A binary tree with an instance a leaf has fewer nodes than twice its leaves.
        nodes.extend(vec![bvh::Node::default(); 2 * meshes.len()]);
        let storage = wgpu::BufferUsages::STORAGE;
        let load = |what: &str, bytes: Vec<u8>, usage| {
            let (size, most) = (bytes.len() as u64, room >> 20);
            if size > room {
                return Err(format!("the {what} take {} MiB, more than the {most} MiB this GPU binds", size >> 20));
            }
            Ok(gpu.buffer(&bytes, usage))
        };
        let pixels = scene.scene.output.resolution.iter().map(|s| u64::from(*s)).product::<u64>();
        let frame = pixels * 16 * LAYERS as u64;
        if frame > room {
            return Err(format!("a frame takes {} MiB, more than the {} MiB this GPU binds", frame >> 20, room >> 20));
        }
        let empty = |size, usage| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
        };
        Ok(Tracer {
            gpu,
            scene,
            pipeline: gpu.tracer(&code),
            meshes,
            textures,
            env_size: env_size.map(|s| s as u32),
            env_lit,
            tables,
            matte_sky: false,
            hide_backs: false,
            nodes: load("meshes", bytes(&nodes), storage | wgpu::BufferUsages::COPY_DST)?,
            top,
            fixed: vec![
                (2, load("meshes", bytes(&tris), storage)?),
                (3, load("meshes", bytes(&verts), storage)?),
                (6, load("textures", bytes(&table.textures), storage)?),
                (7, load("textures", bytes(&table.texels), storage)?),
                (9, load("HDRI", bytes(&env_packed), storage)?),
                (10, load("HDRI", bytes(&cdf), storage)?),
            ],
            params: empty(size_of::<Params>() as u64, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST),
            accum: empty(frame, storage | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST),
            readback: empty(frame, wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ),
            #[cfg(feature = "oidn")]
            oidn: oidn::Device::new().map_err(|e| format!("OIDN: {e:?}"))?,
        })
    }

    /// The frame at `t`, exposed over `output.shutter` centered on it, `spp` samples a pixel,
    /// denoised by OIDN with the `oidn` feature. Random numbers come from `aes_ir::seed` of the
    /// camera and the frame number.
    pub fn frame(&self, t: f64, spp: u32) -> Result<Image, String> {
        let scene = self.scene;
        let output = &scene.scene.output;
        let fps = f64::from(output.fps);
        let half_open = output.shutter.0 / (2.0 * PI) / fps / 2.0;
        let frames = [scene.at(t - half_open), scene.at(t + half_open), scene.at(t)];
        self.trace(&frames, (t * fps).round() as u64, spp)
    }

    /// `frame` as it stands, nothing in it moving: the rest pose, or another camera's view.
    pub fn still(&self, frame: &Frame, spp: u32) -> Result<Image, String> {
        self.trace(&[frame.clone(), frame.clone(), frame.clone()], 0, spp)
    }

    /// The shutter opens on the first of the frames and closes on the second; what does not
    /// move is the third's.
    fn trace(&self, [f0, f1, mid]: &[Frame; 3], number: u64, spp: u32) -> Result<Image, String> {
        let scene = self.scene;
        let size = scene.scene.output.resolution;
        let mut instances = vec![];
        let mut boxes = vec![];
        let mut materials = vec![];
        for mesh in &self.meshes {
            let ((open, op0), (close, op1)) = (&f0.nodes[&mesh.id], &f1.nodes[&mesh.id]);
            let (open, close) = (rows(open), rows(close));
            boxes.push(swept(&mesh.bounds, &[open, close]));
            instances.push(Instance { open, close, root: mesh.root, op0: *op0 as f32, op1: *op1 as f32, pad: 0 });
            for m in scene.materials(mid, &mesh.id) {
                materials.push(GpuMaterial { v: constants(m), tex: self.textures[materials.len()] });
            }
        }
        let (tree, order) = bvh::build(&boxes, 1);
        let tree: Vec<bvh::Node> =
            tree.iter().map(|n| bvh::Node { first: n.first + if n.count == 0 { self.top } else { 0 }, ..*n }).collect();
        let instances: Vec<Instance> = order.iter().map(|i| instances[*i as usize]).collect();
        let lights = lights(scene, mid);
        let (color, rotation) = match &mid.environment.sky {
            Sky::Hdri { rotation, .. } => ([1.0; 3], rotation.0),
            Sky::Flat { color } => (color.0, 0.0),
        };
        let sky = scale(color, mid.environment.exposure.exp2());
        let params = |pass: u32| Params {
            cam: [camera(&f0.camera, size), camera(&f1.camera, size)],
            size,
            pass,
            seed: (aes_ir::seed(&scene.scene.camera.id, "production") ^ number) as u32,
            sky: v4(sky, 0.0),
            env_size: self.env_size,
            env_rotation: rotation as f32,
            env_visible: u32::from(mid.environment.visible || mid.environment.backdrop.is_some()),
            backdrop: mid.environment.backdrop.map_or([0.0; 4], |c| v4(c.0, 1.0)),
            counts: [
                instances.len() as u32,
                lights.len() as u32,
                BOUNCES,
                u32::from(self.env_lit && grade::luma(sky) > 0.0),
            ],
            top: self.top,
            orthographic: u32::from(mid.camera.projection != Projection::Perspective),
            layers: LAYERS as u32,
            env_matte: u32::from(self.matte_sky),
            hide_backs: [u32::from(self.hide_backs), self.tables, 0, 0],
            shift: {
                let [w, h] = mid.camera.half(size);
                let [x, y] = mid.camera.shift;
                let pixel = 2.0 * w / f64::from(size[0]);
                let flat = mid.camera.projection != Projection::Perspective;
                let [near, far] = if flat { [pixel, 0.0] } else { [0.0, pixel] };
                [2.0 * x, 2.0 * w * y / h, far, near].map(|c| c as f32)
            },
        };

        let Gpu { device, queue, .. } = self.gpu;
        queue.write_buffer(&self.nodes, u64::from(self.top) * size_of::<bvh::Node>() as u64, &bytes(&tree));
        let moving = [(4, bytes(&instances)), (5, bytes(&materials)), (8, bytes(&lights))]
            .map(|(binding, b)| (binding, self.gpu.buffer(&b, wgpu::BufferUsages::STORAGE)));
        let own = [(0, &self.params), (1, &self.nodes), (11, &self.accum)];
        let entries: Vec<wgpu::BindGroupEntry> = own
            .into_iter()
            .chain(self.fixed.iter().chain(&moving).map(|(binding, b)| (*binding, b)))
            .map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() })
            .collect();
        let layout = &self.pipeline.get_bind_group_layout(0);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries });
        // One pass a submission keeps each dispatch short enough for a watchdog.
        for pass in 0..spp {
            queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params(pass)));
            let mut encoder = device.create_command_encoder(&Default::default());
            if pass == 0 {
                encoder.clear_buffer(&self.accum, 0, None);
            }
            {
                let mut cpass = encoder.begin_compute_pass(&Default::default());
                cpass.set_pipeline(&self.pipeline);
                cpass.set_bind_group(0, &bind, &[]);
                cpass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
            }
            if pass + 1 == spp {
                encoder.copy_buffer_to_buffer(&self.accum, 0, &self.readback, 0, self.accum.size());
            }
            queue.submit([encoder.finish()]);
        }
        let lost = |e: &dyn std::fmt::Display| format!("the GPU did not finish the frame: {e}");
        let (tell, told) = std::sync::mpsc::channel();
        self.readback.slice(..).map_async(wgpu::MapMode::Read, move |r| _ = tell.send(r));
        device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| lost(&e))?;
        told.recv().map_err(|e| lost(&e))?.map_err(|e| lost(&e))?;
        let sums: Vec<[f32; 4]> = {
            let data = self.readback.slice(..).get_mapped_range().map_err(|e| lost(&e))?;
            let n = spp.max(1) as f32;
            bytemuck::cast_slice::<_, [f32; 4]>(&data).iter().map(|s| s.map(|c| c / n)).collect()
        };
        self.readback.unmap();
        #[cfg(feature = "oidn")]
        let sums = denoise(&self.oidn, size, sums)?;
        Ok(Image { size, pixels: sums })
    }
}

/// `v` as bytes. Empty storage bindings are not allowed; a zeroed element stands in.
fn bytes<T: bytemuck::Pod>(v: &[T]) -> Vec<u8> {
    if v.is_empty() { bytemuck::bytes_of(&T::zeroed()).to_vec() } else { bytemuck::cast_slice(v).to_vec() }
}

/// The world bounds of the box `b` under each of `poses`, and so of every pose mixed from
/// them, with room for the rounding of rays taken into the object's frame.
fn swept(b: &bvh::Bounds, poses: &[[[f32; 4]; 3]]) -> bvh::Bounds {
    let corners = (0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { b.0[k] } else { b.1[k] }));
    let at = |m: &[[f32; 4]; 3], p: [f32; 3]| m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]);
    let (lo, hi) = bvh::bounds(corners.flat_map(|p| poses.iter().map(move |m| at(m, p))));
    let far = lo.iter().chain(&hi).fold(0.0f32, |a, c| a.max(c.abs()));
    (lo.map(|c| c - far * 1e-5), hi.map(|c| c + far * 1e-5))
}

/// OIDN's ray-tracing filter over the color layer, guided by the albedo and normal layers;
/// alpha is kept.
#[cfg(feature = "oidn")]
fn denoise(device: &oidn::Device, size: [u32; 2], mut layers: Vec<[f32; 4]>) -> Result<Vec<[f32; 4]>, String> {
    let fail = |e: oidn::Error| format!("OIDN: {e:?}");
    let count = size[0] as usize * size[1] as usize;
    let [mut rgb, albedo, normal] = [0, 1, 2]
        .map(|k| layers[k * count..(k + 1) * count].iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<f32>>());
    oidn::RayTracing::try_new(device)
        .map_err(fail)?
        .hdr(true)
        .image_dimensions(size[0] as usize, size[1] as usize)
        .albedo_normal(&albedo, &normal)
        .filter_in_place(&mut rgb)
        .map_err(fail)?;
    device.get_error().map_err(fail)?;
    layers.truncate(count);
    for (p, c) in layers.iter_mut().zip(rgb.as_chunks::<3>().0) {
        p[..3].copy_from_slice(c);
    }
    Ok(layers)
}

impl Gpu {
    fn buffer(&self, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
    }

    pub(crate) fn compute(&self, source: &str) -> wgpu::ComputePipeline {
        let source = wgpu::ShaderSource::Wgsl(source.into());
        let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source });
        self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("trace"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    fn tracer(&self, code: &field::Code) -> wgpu::ComputePipeline {
        let patterns = if code.is_empty() { "" } else { include_str!("field.wgsl") };
        let source = [include_str!("trace.wgsl"), patterns, &code.wgsl()].concat();
        let mut known = self.tracers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pipeline) = known.get(&source) {
            return pipeline.clone();
        }
        // A search over a field's numbers makes a new shader each time.
        if known.len() >= 16 {
            known.clear();
        }
        let pipeline = self.compute(&source);
        known.insert(source, pipeline.clone());
        pipeline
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
/// Area lights emit `2^exposure` spread over their area (UsdLux `normalize`), balls over their
/// disk, so that both light alike head on; suns `2^exposure` of irradiance.
fn lights(scene: &Resolved, frame: &Frame) -> Vec<Light> {
    frame
        .lights
        .iter()
        .map(|l| {
            let (at, dir) = scene.stand(frame, l);
            let gel = l.color.map_or([1.0; 3], |c| c.0);
            let white = grade::blackbody(l.kelvin);
            let color = [0, 1, 2].map(|k| white[k] * gel[k]);
            let power = l.exposure.exp2();
            let ball = |radius: f64, cone: f64, fade: f64| {
                let r = radius.max(1e-4);
                Light {
                    a: v4(at, 2.0),
                    b: [r as f32, fade as f32, 0.0, 0.0],
                    c: [0.0; 4],
                    d: v4(scale(dir, -1.0), cone),
                    radiance: v4(scale(color, power / (PI * r * r)), 0.0),
                }
            };
            match &l.kind {
                LightKind::Area { size, .. } => {
                    let right = if cross([0.0, 1.0, 0.0], dir) == [0.0; 3] {
                        [1.0, 0.0, 0.0]
                    } else {
                        normalize(cross([0.0, 1.0, 0.0], dir))
                    };
                    let up = cross(dir, right);
                    let area = size[0].0 * size[1].0;
                    Light {
                        a: v4(at, 0.0),
                        b: v4(scale(right, size[0].0), 0.0),
                        c: v4(scale(up, size[1].0), 0.0),
                        d: v4(scale(dir, -1.0), area),
                        radiance: v4(scale(color, power / area), 0.0),
                    }
                }
                LightKind::Point { radius, .. } => ball(radius.0, -2.0, 0.0),
                LightKind::Spot { radius, cone, blend, .. } => {
                    let rim = (cone.0 / 2.0).cos();
                    let fade = 1.0 / ((1.0 - rim) * blend).max(1e-6);
                    ball(radius.0, rim, fade)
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

/// A material's constants in the shader's order.
fn constants(m: &Material) -> [[f32; 4]; 12] {
    let c = |c: Rgb, w: f64| v4(c.0, w);
    [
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
        c(m.emission_color, m.geometry_opacity),
        [
            m.thin_film_weight as f32,
            (m.thin_film_thickness.0 * 1e9) as f32,
            m.thin_film_ior as f32,
            if m.geometry_thin_walled { 1.0 } else { 0.0 },
        ],
        [m.fuzz_roughness as f32, m.emission_luminance as f32, m.height_weight.unwrap_or(1.0) as f32, 0.0],
    ]
}

/// Textures in the shader's layout, each image loaded once.
#[derive(Default)]
struct Table {
    textures: Vec<Texture>,
    texels: Vec<[u32; 2]>,
    /// Most texels the GPU binds.
    room: usize,
    images: BTreeMap<(String, bool), (u32, u32, u32)>,
}

impl Table {
    /// Loads `m`'s textures: which one each parameter reads, or -1.
    fn textures_of(&mut self, m: &Material, assets: &Registry) -> Result<[[i32; 4]; 2], String> {
        let mut tex = [[-1i32; 4]; 2];
        for t in &m.textures {
            let slot = match t.param {
                TexParam::BaseColor => 0,
                TexParam::BaseMetalness => 1,
                TexParam::SpecularRoughness => 2,
                TexParam::CoatRoughness => 3,
                TexParam::GeometryOpacity => 4,
                TexParam::Normal => 5,
                TexParam::Emission => 6,
            };
            let color = matches!(t.param, TexParam::BaseColor | TexParam::Emission);
            let (offset, w, h) = self.image(&t.image.0, color, assets)?;
            tex[slot / 4][slot % 4] = self.textures.len() as i32;
            let (uv, scale) = match t.mapping {
                Mapping::Uv => (1, 0.0),
                Mapping::Projected { scale } => (0, scale as f32),
            };
            self.textures.push(Texture { offset, w, h, scale, uv, channel: t.channel as u32, pad: [0; 2] });
        }
        Ok(tex)
    }

    /// A registry image: sRGB Rec.709 to linear ACEScg for colors, raw otherwise.
    // ponytail: no mips; the samples of a pixel average what a far texture packs into it.
    fn image(&mut self, key: &str, color: bool, assets: &Registry) -> Result<(u32, u32, u32), String> {
        if let Some(found) = self.images.get(&(key.to_string(), color)) {
            return Ok(*found);
        }
        let image = assets.image(key).map_err(|e| format!("image `{key}`: {e}"))?;
        let (w, h) = image.dimensions();
        if self.texels.len() + w as usize * h as usize > self.room {
            return Err(format!(
                "image `{key}`: the textures take more than the {} MiB this GPU binds",
                self.room >> 17
            ));
        }
        let decode = |c: f32| {
            let c = f64::from(c);
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let offset = self.texels.len() as u32;
        self.texels.extend(image.pixels().map(|px| {
            let p = px.0;
            if color {
                let lin = Rgb::from_rec709([p[0], p[1], p[2]].map(decode)).0;
                pack([lin[0] as f32, lin[1] as f32, lin[2] as f32, p[3]])
            } else {
                pack(p)
            }
        }));
        let found = (offset, w, h);
        self.images.insert((key.to_string(), color), found);
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_assets::{Asset, Kind, License};

    #[test]
    fn textures_the_gpu_cannot_bind_are_an_error() {
        let dir = std::env::temp_dir().join(format!("aes-texels-{}", std::process::id()));
        let mut assets = Registry::open(&dir).unwrap();
        let png = crate::png(&Image { size: [2, 2], pixels: vec![[1.0; 4]; 4] });
        let asset = Asset { kind: Kind::Image, license: License::Cc0, source: "test".into(), parts: vec![] };
        assets.ingest("white", &png, asset).unwrap();
        for (room, loads) in [(3, false), (4, true)] {
            let mut table = Table { room, ..Default::default() };
            assert_eq!(table.image("white", true, &assets).is_ok(), loads, "{room}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
