//! Keepframe's `scene.json`: a flat frame of text, sprites and video layers, each moved by
//! keyframes. This crate draws it the way Keepframe's own page looks in Chromium, without a
//! browser. `fixtures/comp` holds what Chromium draws, and `tests/chromium.rs` compares.

mod draw;
mod eval;
mod fonts;
mod model;
mod picture;
mod scene;
mod text;
mod ui;
mod video;

pub use draw::{Pen, Stage};
pub use eval::Homography;
pub use fonts::Fonts;
pub use scene::{Element, Prop, SCHEMA, Scene};
pub use video::{Pictures, Reel};

aes_ir::codes! {
    BAD_SCENE = "COMP001" Error "Scene does not match keepframe.scene/1" "Save the scene again with Keepframe; this engine reads the schema named in docs/cli.md.";
    MISSING_ASSET = "COMP002" Error "File of the scene cannot be read" "Put it back beside the scene: paths in a scene are relative to its folder and stay inside it.";
    MISSING_FONT = "COMP003" Error "No font to draw a text with" "Name the folders that hold the scene's fonts with --fonts: the project's own first, then Keepframe's.";
    STAND_IN_FONT = "COMP004" Warning "Text is drawn with another font" "The scene names a font no folder has. Give the element one of the fonts listed there to choose its looks.";
    NO_GLYPH = "COMP005" Warning "Characters are missing from the font" "Give the element a font, or a fallback font, that has them.";
    BAD_CLIP = "COMP006" Warning "Clip cannot be played; its poster stays on" "Clips are read by the ffmpeg on PATH, WebM ones with libvpx. Check that `ffmpeg -i` plays the file.";
}
