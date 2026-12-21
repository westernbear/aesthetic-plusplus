//! Pixels.
//! - `draft` is a headless wgpu rasterizer for the loop (under 50 ms): flat-lit color,
//!   depth and node ids.
//! - `production` is a wgpu compute path tracer with its own BVH, the full OpenPBR model
//!   and OIDN denoising. Motion blur picks a time inside the shutter for each ray and
//!   interpolates instance transforms.
//! - `grade` takes scene-linear ACEScg to display through the look and a baked AgX LUT.
//!   There is no OCIO.

use aes_ir::{Grade, NodeId};
use aes_media::Image;
use aes_scene::Resolved;

/// wgpu device and queue.
pub struct Gpu(());

impl Gpu {
    pub fn new() -> Result<Self, String> {
        todo!("headless adapter; fail with the adapter list if none fits")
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
    pub color: Image,
    pub depth: Vec<f32>,
    pub ids: Vec<u32>,
    pub legend: Vec<NodeId>,
}

/// Bit-exact for the same scene, engine version and GPU family.
pub fn draft(gpu: &Gpu, scene: &Resolved, t: f64, view: View, size: [u32; 2]) -> Draft {
    let _ = (gpu, scene, t, view, size);
    todo!()
}

/// The frame at `t`, exposed over `output.shutter`. Random numbers come from `aes_ir::seed`.
pub fn production(gpu: &Gpu, scene: &Resolved, t: f64, spp: u32) -> Image {
    let _ = (gpu, scene, t, spp);
    todo!()
}

pub fn grade(image: &Image, grade: &Grade) -> Image {
    let _ = (image, grade);
    todo!("exposure, white balance, contrast, saturation, bloom, halation, vignette, grain, then AgX")
}
