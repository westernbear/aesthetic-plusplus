//! Screen text and video files. Text is laid out with parley and drawn with vello_cpu
//! over the graded frame. Korean uses keep-all: lines break between words, never inside one.
//! Video goes to an ffmpeg child process.

use aes_assets::Registry;
use aes_ir::{RevealStyle, RevealUnit, TextOverlay};
use std::io;
use std::path::Path;
use std::process::Child;

/// RGBA f32, row-major. Scene-linear ACEScg before `grade`, display sRGB after it.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub size: [u32; 2],
    pub pixels: Vec<[f32; 4]>,
}

/// An overlay laid out on a frame of `size`, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// One box per `per.units(&overlay.text)`, in that order: x, y, width, height.
    pub units: Vec<[f32; 4]>,
    pub bounds: [f32; 4],
}

pub fn layout(overlay: &TextOverlay, per: RevealUnit, assets: &Registry, size: [u32; 2]) -> io::Result<Layout> {
    let _ = (overlay, per, assets, size);
    todo!()
}

/// An overlay at one instant. `revealed[i]` is the progress (0..1) of `per.units(&text)[i]`;
/// an overlay no reveal drives is all lines at 1.0.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayState {
    pub opacity: f64,
    pub per: RevealUnit,
    pub style: RevealStyle,
    pub revealed: Vec<f64>,
}

/// Draws each overlay in its state onto a graded (display) image.
pub fn draw(image: &mut Image, overlays: &[(&TextOverlay, &OverlayState)], assets: &Registry) -> io::Result<()> {
    let _ = (image, overlays, assets);
    todo!("each unit by its progress, in the overlay's reveal style")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// `-c:v prores_ks -profile:v 4444 -pix_fmt yuva444p10le`
    ProRes4444,
    /// `-c:v libx264 -pix_fmt yuv420p`
    H264,
}

/// Raw RGBA f32 frames on ffmpeg's stdin.
// ponytail: the ffmpeg CLI keeps codec licensing out of the binary; review it before shipping a product.
pub struct Encoder {
    child: Child,
}

impl Encoder {
    pub fn start(path: &Path, codec: Codec, fps: u32, size: [u32; 2]) -> io::Result<Self> {
        let _ = (path, codec, fps, size);
        todo!()
    }

    pub fn push(&mut self, frame: &Image) -> io::Result<()> {
        let _ = (&self.child, frame);
        todo!()
    }

    pub fn finish(self) -> io::Result<()> {
        todo!()
    }
}
