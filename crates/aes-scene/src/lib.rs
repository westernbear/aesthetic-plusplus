//! Resolve takes a valid IR scene to positions over time.
//! - Nodes are placed holders first (`Scene::holders`). `place_on` casts a ray onto its support,
//!   so nothing floats.
//! - Soft constraints and the camera are solved together by a local optimizer with a fixed
//!   seed and a fixed iteration count. Penalties come from parry signed distances.
//! - Motion is evaluated in closed form from the clip tree. A spring is the analytic
//!   damped oscillator.
//!
//! The same scene always resolves to the same result.

use aes_assets::Registry;
use aes_geom::Shape;
use aes_ir::{Diagnostic, NodeId, Scene};
use aes_media::OverlayState;
use std::collections::BTreeMap;

aes_ir::codes! {
    UNKNOWN_REF = "SLV001" Error "Refers to an id that is not in the scene"
        "Use the id of an existing node, camera, overlay, clip or marker.";
    WRONG_KIND = "SLV002" Error "The id names the wrong kind of thing for this use"
        "orbit and dolly take the camera, reveal takes an overlay, sync takes a cue, on_beat a beat grid; a CSG operand or void cutter is part of its result or host, so animate, frame or aim at that instead.";
    NO_SURFACE = "SLV003" Error "place_on found no surface under this offset"
        "Keep the offset inside the support's face.";
    CONFLICT = "SLV004" Error "These constraints cannot all hold"
        "Drop or change one of the listed constraints.";
    DOUBLE_DRIVE = "SLV005" Error "Two clips drive the same property at the same time"
        "Put them in seq(...), or shift one with delay(...).";
    NOT_POSITIVE = "SLV006" Error "A length of time, damping, bpm or fps is not above zero"
        "Driver durations and spring periods, holds, stagger and reveal steps, the gaps between keyframes, the output duration, damping, bpm and fps must be positive; instants, delays and lags may be zero.";
}

/// Rigid transform plus uniform scale. Rotation is a unit quaternion, xyzw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    /// Focal length in meters, read against `aes_ir::SENSOR`.
    pub lens: f64,
    /// Focus is at `target`.
    pub fstop: Option<f64>,
}

/// Everything at one time `t`, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub t: f64,
    /// World transform and opacity of every node that has a shape.
    pub nodes: BTreeMap<NodeId, (Transform, f64)>,
    pub camera: CameraPose,
    pub overlays: BTreeMap<NodeId, OverlayState>,
}

pub struct Resolved {
    pub scene: Scene,
    pub shapes: BTreeMap<NodeId, Shape>,
    /// Solved rest pose of every node with a shape, before motion.
    pub rest: BTreeMap<NodeId, Transform>,
    pub rest_camera: CameraPose,
    /// Seconds: `output.duration`, else the end of the last clip.
    pub duration: f64,
    /// Start and end of every track, in seconds.
    pub spans: BTreeMap<NodeId, (f64, f64)>,
}

/// Pushes errors and warnings to `out`; returns None after an error, `Scene::validate`'s
/// included.
pub fn resolve(scene: &Scene, assets: &Registry, out: &mut Vec<Diagnostic>) -> Option<Resolved> {
    let errs = scene.validate();
    if !errs.is_empty() {
        out.extend(errs);
        return None;
    }
    let _ = assets;
    todo!(
        "check references and ranges; assets.check; build shapes, passing each its container's material; place holders first; solve constraints + camera; spans from seq/par/stagger/delay/sync/on_beat; check overlapping spans"
    )
}

impl Resolved {
    /// Each track's S(t) over its span in `spans`.
    pub fn at(&self, t: f64) -> Frame {
        let _ = t;
        todo!()
    }
}
