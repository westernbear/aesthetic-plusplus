//! The four checker groups. Each finding names a node id or section, the expected and
//! actual values and a fix, so the LLM can repair without looking at pixels. The VLM judges
//! only meaning, taste and take ranking.

mod frame;
mod motion;
mod physics;

use aes_assets::Registry;
use aes_ir::{Code, Diagnostic, NodeId};
use aes_render::Gpu;
use aes_scene::Resolved;

aes_ir::codes! {
    PENETRATION = "PHY001" Error "Two solids intersect"
        "Put one on the other with place_on(...), or add clearance(...).";
    FLOATING = "PHY002" Error "The node hangs in the air"
        "Support it with place_on(...) or recess(...).";
    BURIED = "PHY003" Error "The node is sunk into its support"
        "Use place_on(...) to sit it on the surface, or recess(...) to sink it on purpose.";
    Z_FIGHTING = "PHY004" Error "Coplanar faces of two nodes overlap"
        "Offset one of them, or merge them with union(...).";
    FLIPPED_NORMALS = "PHY005" Warning "The imported mesh has inward-facing triangles"
        "Wrap the asset in ae.geo.solidify(...) to repair it.";
    IMPLAUSIBLE_SIZE = "PHY006" Warning "The real-world size is implausible for this object"
        "Set height= to the product's real size.";

    OFF_SLOT = "CMP001" Error "The node is not in its framing slot"
        "Change the slot, or loosen the other frame(...) constraints.";
    UNSAFE_AREA = "CMP002" Error "The node leaves the action-safe area"
        "Lower frame(..., size=...) or move the slot inward.";
    FLAT = "CMP003" Warning "The fore or back depth band is empty, so the shot reads flat"
        "Put a node in the empty band with frame(..., depth=...).";
    MERGED_SILHOUETTES = "CMP004" Warning "Silhouettes overlap in the frame"
        "Add separate(...) or move one node.";
    CAMERA_INSIDE = "CMP005" Error "The camera is inside geometry"
        "Increase distance or change the camera angles.";

    PREDICATE = "MOT001" Error "The motion breaks a timing rule of the brief"
        "Reorder or retime the clips named in the message.";
    OVERSHOOT = "MOT002" Warning "Overshoot exceeds the limit"
        "Lower the overshoot amount, or raise the spring's damping toward 1.";
    JERK = "MOT003" Warning "The motion jerks"
        "Use an eased or spring driver instead of linear keys.";
    CAMERA_SPEED = "MOT004" Warning "The camera moves too fast for the frame rate"
        "Give the move a longer driver, or a spring with a longer period.";
    PATH_COLLISION = "MOT005" Error "Solids intersect during motion"
        "Change the path or timing so they stay apart.";

    LOW_CONTRAST = "TXT001" Error "Text contrast against the frame is too low"
        "Change the text color, or place it over a darker or lighter area.";
    TEXT_TOO_SMALL = "TXT002" Error "Text is too small to read"
        "Raise size=.";
    TEXT_UNSAFE = "TXT003" Error "Text leaves the title-safe area"
        "Lower max_width or move the slot inward.";
    TEXT_OVERLAP = "TXT004" Error "Text covers the hero or other text"
        "Move the overlay to another slot, or frame the hero elsewhere.";
}

/// A timing rule a brief states about nodes. A node's motion runs from the start of the first
/// track on it to the end of the last, however the program arranged them; a node with no
/// track has none, so a predicate on it fails. In JSON: `{"before": ["a", "b"]}`,
/// `{"overlap": ["a", "b"]}`, `{"length": {"node": "a", "min": 1, "max": 2}}`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Predicate {
    /// `a`'s motion ends before `b`'s starts.
    Before(NodeId, NodeId),
    /// The two motions share some time.
    Overlap(NodeId, NodeId),
    /// The motion lasts between `min` and `max` seconds.
    Length { node: NodeId, min: f64, max: f64 },
}

/// Physics from shapes at rest, `MOT005` from shapes at sampled times; composition from the
/// camera draft (depth and ids); motion from sampling `Resolved::at`; text from
/// `aes_media::layout` over the graded draft.
/// A node passing through what it touches at rest (within `PHY002`'s tolerance), its support
/// included, is not a collision (`MOT005`): behind an opaque surface it reads as rising out of
/// it. Contact decides, not the IR support, so imported bpy scenes are exempt alike.
pub fn check(gpu: &Gpu, scene: &Resolved, assets: &Registry, predicates: &[Predicate]) -> Vec<Diagnostic> {
    let mut out = vec![];
    let touching = physics::check(scene, &mut out);
    frame::composition(gpu, scene, &mut out);
    motion::check(scene, predicates, &touching, &mut out);
    frame::text(gpu, scene, assets, &mut out);
    out
}

fn finding(
    code: &Code,
    at: &NodeId,
    message: String,
    expected: impl Into<String>,
    actual: impl Into<String>,
) -> Diagnostic {
    let mut d = Diagnostic::new(code, Some(at.0.clone()), message);
    d.expected = Some(expected.into());
    d.actual = Some(actual.into());
    d
}
