//! Keepframe's `scene.json` (`keepframe.scene/1`, `/2`, and `/3`): layered 2D/2.5D/3D hybrid
//! compositions with groups/precomps, 2D camera, multi-shot timelines & transitions, track mattes,
//! adjustment layers, 2D VFX/shaders, kinetic typography, Flex/Grid UI, cursor rigs, morphing,
//! particles, and embedded full 3D `aes-ir::Scene` layers.

mod draw;
mod eval;
mod fonts;
mod model;
mod picture;
mod post;
mod scene;
mod svg;
mod text;
mod ui;
mod vfx;
mod video;

pub use draw::{FrameStats, MotionBlurOverride, Pen, Stage};
pub use fonts::Fonts;
pub use scene::{AudioClip, AudioKind, Element, Kind, Prop, Scene, TransitionKind};
pub use video::{Pictures, Reel};

aes_ir::codes! {
    BAD_SCENE = "COMP001" Error "Scene does not match keepframe.scene/1, /2 or /3" "Save the scene again with Keepframe or compile with aes; this engine reads the schema named in docs/cli.md.";
    MISSING_ASSET = "COMP002" Error "File of the scene cannot be read" "Put it back beside the scene: paths in a scene are relative to its folder and stay inside it.";
    MISSING_FONT = "COMP003" Error "No font to draw a text with" "Name the folders that hold the scene's fonts with --fonts: the project's own first, then Keepframe's.";
    STAND_IN_FONT = "COMP004" Warning "Text is drawn with another font" "The scene names a font no folder has. Give the element one of the fonts listed there to choose its looks.";
    NO_GLYPH = "COMP005" Warning "Characters are missing from the font" "Give the element a font, or a fallback font, that has them.";
    BAD_CLIP = "COMP006" Warning "Clip cannot be played; its poster stays on" "Clips are read by the ffmpeg on PATH, WebM ones with libvpx. Check that `ffmpeg -i` plays the file.";
    BAD_FILTER = "COMP007" Error "Filter cannot be drawn" "Give a filter's blur, brightness and saturate finite keys: blur is 0 or over, brightness and saturate are 0 or over.";
    BAD_SVG = "COMP008" Error "SVG cannot be drawn" "Give an SVG element a view box and paths with finite geometry.";
}
