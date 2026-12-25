//! Pixels.
//! - `draft` is a headless wgpu rasterizer for the loop (under 50 ms): flat-lit color,
//!   depth and node ids.
//! - `production` is a wgpu compute path tracer with its own BVH, OpenPBR's lobes and OIDN
//!   denoising (the `oidn` feature). Motion blur picks a time inside the shutter for each
//!   ray and interpolates instance transforms.
//! - `grade` takes scene-linear ACEScg to display through the look and AgX.
//!   There is no OCIO.

mod albedo;
mod bvh;
mod field;
mod grade;
mod trace;

pub use grade::{blackbody, grade};
pub use trace::Tracer;

use aes_assets::Registry;
use aes_geom::field::{Spot, eval};
use aes_geom::{add, scale, sub};
use aes_ir::{Length, NodeId, NodeKind, Projection, Sky, VaryParam};
use aes_media::Image;
use aes_scene::{CameraPose, Frame, Resolved};
use wgpu::util::DeviceExt;

/// wgpu device and queue, and the draft pipeline. Open one a process and clone it: while another
/// opens, the Vulkan loader (1.4.341) frees drivers that calls on the first are reading.
#[derive(Clone)]
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    draft: wgpu::RenderPipeline,
    /// The path tracers compiled so far, by source: scenes with fields bring code of their own.
    tracers: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, wgpu::ComputePipeline>>>,
}

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const IDS: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
const ZBUFFER: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

impl Gpu {
    /// The first adapter wgpu offers that renders to float targets, a software one included
    /// (`WGPU_BACKEND` and `WGPU_ADAPTER_NAME` choose).
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
            ..Default::default()
        };
        // The preferred adapter, else any other, that can render the draft's targets: GL
        // backends without float color buffers cannot.
        let mut found: Vec<wgpu::Adapter> =
            pollster::block_on(instance.request_adapter(&options)).into_iter().collect();
        found.extend(pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all())));
        let renders = |a: &wgpu::Adapter| {
            [COLOR, DEPTH, IDS, ZBUFFER].iter().all(|f| {
                a.get_texture_format_features(*f).allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            })
        };
        let Some(i) = found.iter().position(renders) else {
            let names: Vec<String> = found.iter().map(|a| format!("{:?}", a.get_info())).collect();
            return Err(format!("no GPU adapter renders to {COLOR:?}; found: [{}]", names.join(", ")));
        };
        let adapter = found.swap_remove(i);
        // The tracer binds eleven storage buffers, more than the portable default of eight.
        let descriptor = wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .map_err(|e| format!("{:?}: {e}", adapter.get_info()))?;
        let shader = device.create_shader_module(wgpu::include_wgsl!("draft.wgsl"));
        let target = |format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
        let draft = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("draft"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Uint32],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[target(COLOR), target(DEPTH), target(IDS)],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: ZBUFFER,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Ok(Gpu { device, queue, draft, tracers: Default::default() })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Camera,
    Front,
    Side,
    Top,
}

/// One draft view. Pixel `i` shows `legend[ids[i] - 1]`, or background where `ids[i]` is 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// Scene-linear ACEScg; alpha 0 where nothing, not even a visible environment, is seen.
    pub color: Image,
    /// Distance along the view direction, in meters; infinite on the background.
    pub depth: Vec<f32>,
    pub ids: Vec<u32>,
    pub legend: Vec<NodeId>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 3],
    id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    clip: [[f32; 4]; 4],
    eye: [f32; 4],
    forward: [f32; 4],
}

/// The orthographic views look at the nodes but not the backdrop, with this much margin.
const MARGIN: f64 = 1.15;

/// `frame` is `scene.at(t)` or `scene.rest_frame()`. Bit-exact for the same scene, engine
/// version and GPU family.
// ponytail: base colors at the corners of each triangle, no textures; a node is drawn whole once its opacity reaches
// one half, so a fade pops in the draft. Production shows the rest.
pub fn draft(gpu: &Gpu, scene: &Resolved, frame: &Frame, view: View, size: [u32; 2]) -> Draft {
    look(gpu, &Corners::of(scene, frame), frame, view, size)
}

/// The three corners of every triangle a frame draws, for all its views.
struct Corners {
    vertices: Vec<Vertex>,
    legend: Vec<NodeId>,
    /// The box around them, backdrops left out.
    lo: [f64; 3],
    hi: [f64; 3],
}

/// `color` of each of a mesh's `used` vertices, on every core: a scan's pattern is millions of
/// fields to evaluate.
fn tints(used: &[bool], color: impl Fn(usize) -> [f32; 3] + Sync) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; used.len()];
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let share = used.len().div_ceil(cores).max(4096);
    std::thread::scope(|s| {
        for (k, part) in out.chunks_mut(share).enumerate() {
            let color = &color;
            s.spawn(move || {
                for (i, c) in part.iter_mut().enumerate().map(|(j, c)| (k * share + j, c)).filter(|(i, _)| used[*i]) {
                    *c = color(i);
                }
            });
        }
    });
    out
}

impl Corners {
    fn of(scene: &Resolved, frame: &Frame) -> Corners {
        let mut legend = vec![];
        let mut vertices: Vec<Vertex> = vec![];
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let backdrops: Vec<&NodeId> = scene
            .scene
            .walk()
            .into_iter()
            .filter(|(n, _)| matches!(n.kind, NodeKind::Cyclorama { .. }))
            .map(|(n, _)| &n.id)
            .collect();
        for (id, (pose, opacity)) in &frame.nodes {
            let shape = &scene.shapes[id];
            let materials = scene.materials(frame, id);
            if *opacity < 0.5 || shape.mesh.triangles.is_empty() {
                continue;
            }
            legend.push(id.clone());
            let n = legend.len() as u32;
            let m = &shape.mesh;
            let (low, high) = shape.bounds();
            // Each part's one color, or every vertex's.
            let colors: Vec<Result<[f32; 3], Vec<[f32; 3]>>> = (0..materials.len() as u32)
                .map(|part| {
                    let material = &materials[part as usize];
                    let Some(v) = material.varying.iter().rfind(|v| v.param == VaryParam::BaseColor) else {
                        return Ok(scale(material.base_color.0, material.base_weight).map(|c| c as f32));
                    };
                    let mut used = vec![false; m.positions.len()];
                    let own = m.triangles.iter().zip(&m.parts).filter(|(_, p)| **p == part);
                    own.for_each(|(tri, _)| tri.iter().for_each(|i| used[*i as usize] = true));
                    Err(tints(&used, |i| {
                        let spot = Spot {
                            at: m.positions[i],
                            normal: m.normals[i],
                            uv: m.uvs.get(i).copied().unwrap_or_default(),
                            lo: low.map(|c| c as f32),
                            hi: high.map(|c| c as f32),
                        };
                        eval(&v.field, &spot).map(|c| c.clamp(0.0, 1.0) * material.base_weight as f32)
                    }))
                })
                .collect();
            for (tri, part) in m.triangles.iter().zip(&m.parts) {
                for &i in tri {
                    let color = match &colors[*part as usize] {
                        Ok(flat) => *flat,
                        Err(each) => each[i as usize],
                    };
                    let p = pose.apply(m.positions[i as usize].map(f64::from));
                    if !backdrops.contains(&id) {
                        lo = [0, 1, 2].map(|k| lo[k].min(p[k]));
                        hi = [0, 1, 2].map(|k| hi[k].max(p[k]));
                    }
                    let normal = pose.rotate(m.normals[i as usize].map(f64::from)).map(|c| c as f32);
                    vertices.push(Vertex { position: p.map(|c| c as f32), normal, color, id: n });
                }
            }
        }
        if lo[0] > hi[0] {
            (lo, hi) = ([-0.5; 3], [0.5; 3]);
        }
        Corners { vertices, legend, lo, hi }
    }
}

fn look(gpu: &Gpu, corners: &Corners, frame: &Frame, view: View, size: [u32; 2]) -> Draft {
    let Corners { vertices, legend, lo, hi } = corners;
    let camera = if view == View::Camera { frame.camera } else { along(view, *lo, *hi, size) };
    let env = &frame.environment;
    let background = match env.sky {
        _ if env.backdrop.is_some() => env.backdrop.map_or([0.0; 4], |c| [c.0[0], c.0[1], c.0[2], 1.0]),
        _ if !env.visible => [0.0; 4],
        Sky::Flat { color } => {
            let c = scale(color.0, env.exposure.exp2());
            [c[0], c[1], c[2], 1.0]
        }
        // ponytail: an HDRI reads as 18 % gray here; production samples it.
        Sky::Hdri { .. } => [0.18, 0.18, 0.18, 1.0],
    };
    render(gpu, vertices, &uniform(&camera, size), background, size, legend.clone())
}

/// `drafts` are this wide, at the output's aspect.
pub const DRAFT_WIDTH: u32 = 960;

/// Every view of the rest pose graded for display, the camera view with its overlays: what
/// `aes render` writes and the directing loop looks at.
pub fn drafts(gpu: &Gpu, scene: &Resolved, assets: &Registry) -> std::io::Result<Vec<(View, Image)>> {
    let [w, h] = scene.scene.output.resolution.map(f64::from);
    // resolve bounds the aspect; the clamp keeps a hand-built `Resolved` from asking for more.
    let tall = (f64::from(DRAFT_WIDTH) * h / w).round().clamp(1.0, f64::from(DRAFT_WIDTH) * aes_scene::ASPECT);
    let size = [DRAFT_WIDTH, tall as u32];
    let frame = scene.rest_frame();
    let corners = Corners::of(scene, &frame);
    [View::Camera, View::Front, View::Side, View::Top]
        .into_iter()
        .map(|view| {
            let mut image = grade(&look(gpu, &corners, &frame, view, size).color, &scene.scene.look.grade, 0);
            if view == View::Camera {
                overlay(&mut image, scene, &frame, assets)?;
            }
            Ok((view, image))
        })
        .collect()
}

/// The finished picture of the rest pose: path traced with `spp` samples a pixel at the output's
/// size, graded, with its overlays.
pub fn photo(gpu: &Gpu, scene: &Resolved, assets: &Registry, spp: u32) -> Result<Image, String> {
    let frame = scene.rest_frame();
    let traced = Tracer::new(gpu, scene, assets)?.still(&frame, spp)?;
    let mut image = grade(&traced, &scene.scene.look.grade, 0);
    overlay(&mut image, scene, &frame, assets).map_err(|e| e.to_string())?;
    Ok(image)
}

/// Draws the scene's text overlays as `frame` has them onto a graded image.
pub fn overlay(image: &mut Image, scene: &Resolved, frame: &Frame, assets: &Registry) -> std::io::Result<()> {
    let pairs: Vec<_> = scene.scene.overlays.iter().map(|o| (o, &frame.overlays[&o.id])).collect();
    aes_media::draw(image, &pairs, assets)
}

/// 8-bit RGBA PNG of display-encoded pixels, its alpha straight.
pub fn png(image: &Image) -> Vec<u8> {
    let straight = image.pixels.iter().flat_map(|p| aes_media::straight(*p));
    let pixels: Vec<u8> = straight.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    png_bytes(image.size, &pixels)
}

/// The same of pixels that are bytes already.
pub fn png_bytes([w, h]: [u32; 2], rgba: &[u8]) -> Vec<u8> {
    let mut bytes = vec![];
    let mut encoder = png::Encoder::new(&mut bytes, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().expect("an in-memory PNG header writes");
    writer.write_image_data(rgba).expect("an in-memory PNG writes");
    drop(writer);
    bytes
}

/// `CameraPose::project`'s mapping, depth from 1 cm to 10 km.
fn uniform(camera: &CameraPose, size: [u32; 2]) -> Uniform {
    let (r, u, f) = camera.basis();
    let [half_w, half_h] = camera.half(size);
    let (near, far) = (0.01, 10_000.0);
    let e = camera.eye;
    let row = |v: [f64; 3], k: f64, c: f64| [v[0] * k, v[1] * k, v[2] * k, -aes_geom::dot(v, e) * k + c];
    let [shift_x, shift_y] = [2.0 * camera.shift[0], 2.0 * half_w * camera.shift[1] / half_h];
    let perspective = camera.projection == Projection::Perspective;
    let [depth, w] = if perspective {
        [row(f, far / (far - near), -near * far / (far - near)), row(f, 1.0, 0.0)]
    } else {
        [row(f, 1.0 / (far - near), -near / (far - near)), [0.0, 0.0, 0.0, 1.0]]
    };
    Uniform {
        clip: columns([
            std::array::from_fn(|i| row(r, 1.0 / half_w, 0.0)[i] - shift_x * w[i]),
            std::array::from_fn(|i| row(u, 1.0 / half_h, 0.0)[i] - shift_y * w[i]),
            depth,
            w,
        ]),
        eye: [e[0], e[1], e[2], 1.0].map(|c| c as f32),
        forward: [f[0], f[1], f[2], f64::from(u8::from(perspective))].map(|c| c as f32),
    }
}

/// A view along an axis that fits the box `lo`..`hi` with `MARGIN`.
fn along(view: View, lo: [f64; 3], hi: [f64; 3], size: [u32; 2]) -> CameraPose {
    // Toward the eye, then which box axis is the frame's height and which its width.
    let (back, up, side) = match view {
        View::Front => ([0.0, 0.0, 1.0], 1, 0),
        View::Side => ([1.0, 0.0, 0.0], 1, 2),
        View::Top => ([0.0, 1.0, 0.0], 2, 0),
        View::Camera => unreachable!("the scene's own"),
    };
    let extent = sub(hi, lo);
    let height = (extent[up].max(extent[side] * f64::from(size[1]) / f64::from(size[0])) * MARGIN).max(2e-3);
    let target = scale(add(lo, hi), 0.5);
    let eye = add(target, scale(back, aes_geom::dot(extent, back) / 2.0 + 1.0));
    let projection = Projection::Orthographic { height: Length(height) };
    CameraPose { eye, target, projection, lens: 0.05, fstop: None, roll: 0.0, shift: [0.0; 2] }
}

fn columns(rows: [[f64; 4]; 4]) -> [[f32; 4]; 4] {
    [0, 1, 2, 3].map(|c| [0, 1, 2, 3].map(|r| rows[r][c] as f32))
}

fn render(
    gpu: &Gpu,
    vertices: &[Vertex],
    uniform: &Uniform,
    background: [f64; 4],
    size: [u32; 2],
    legend: Vec<NodeId>,
) -> Draft {
    let device = &gpu.device;
    let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
    let texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let out = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let targets = [texture(COLOR, out), texture(DEPTH, out), texture(IDS, out)];
    let zbuffer = texture(ZBUFFER, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let views: Vec<wgpu::TextureView> = targets.iter().map(|t| t.create_view(&Default::default())).collect();
    let clears = [
        wgpu::Color { r: background[0], g: background[1], b: background[2], a: background[3] },
        wgpu::Color { r: f64::INFINITY, g: 0.0, b: 0.0, a: 0.0 },
        wgpu::Color::TRANSPARENT,
    ];
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(uniform),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &gpu.draft.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let attachments: Vec<Option<wgpu::RenderPassColorAttachment>> = views
            .iter()
            .zip(clears)
            .map(|(view, clear)| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
                })
            })
            .collect();
        let zview = zbuffer.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draft"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &zview,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if !vertices.is_empty() {
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&gpu.draft);
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..vertices.len() as u32, 0..1);
        }
    }
    // Rows are copied out padded to 256 bytes.
    let texel = [16u32, 4, 4];
    let padded = texel.map(|b| (size[0] * b).div_ceil(256) * 256);
    let buffers: Vec<wgpu::Buffer> = padded
        .iter()
        .map(|p| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(p * size[1]),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        })
        .collect();
    for ((t, b), p) in targets.iter().zip(&buffers).zip(padded) {
        encoder.copy_texture_to_buffer(
            t.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: b,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(p), rows_per_image: None },
            },
            extent,
        );
    }
    gpu.queue.submit([encoder.finish()]);
    for b in &buffers {
        b.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map a readback buffer"));
    }
    device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes the draft");
    let rows = |i: usize| -> Vec<u8> {
        let data = buffers[i].slice(..).get_mapped_range().expect("mapped above");
        let row = (size[0] * texel[i]) as usize;
        data.chunks_exact(padded[i] as usize).flat_map(|r| r[..row].to_vec()).collect()
    };
    let color: Vec<f32> = bytemuck::pod_collect_to_vec(&rows(0));
    let depth: Vec<f32> = bytemuck::pod_collect_to_vec(&rows(1));
    let ids: Vec<u32> = bytemuck::pod_collect_to_vec(&rows(2));
    let pixels = color.as_chunks().0.to_vec();
    Draft { color: Image { size, pixels }, depth, ids, legend }
}
