//! The declarative motion tree. Every leaf compiles to a closed-form S(t);
//! there are no frame callbacks.

use crate::{Angle, Duration, Length, NodeId, Rgb, dsl};

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    Linear,
    SineInOut,
    CubicInOut,
    CubicOut,
    QuintOut,
    ExpoOut,
    Step,
}

/// How a track travels from `start` to `end`, and so how long it lasts.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Driver {
    /// Easing over `dur`.
    Ease { curve: Curve, dur: Duration },
    /// Damped spring, closed-form. `period` is the undamped period; `damping` is the damping
    /// ratio: 1 settles without overshoot, lower bounces. It lasts until its unit step
    /// response stays within 0.1 % of 1, a time set by `period` and `damping` alone.
    Spring { period: Duration, damping: f64 },
    /// Run past the end and come back (ease-out-back); `amount` 1.70158 is about 10 % overshoot.
    Overshoot { amount: f64, dur: Duration },
    /// Pull back before moving (ease-in-back); same `amount` scale as Overshoot.
    Anticipate { amount: f64, dur: Duration },
    /// Holds `start` until `dur`, then steps instantaneously to `end`.
    Step { dur: Duration },
    /// Deterministic seeded noise oscillation around the linear ramp over `dur`.
    Wiggle { amplitude: f64, frequency: f64, dur: Duration, seed: u64 },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealStyle {
    Fade,
    Rise,
    Wipe,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealUnit {
    Line,
    Word,
    /// One character; a Hangul syllable block counts as one.
    Char,
}

/// A translation offset from rest at `t`. On every kind of key, `bezier` eases into it in
/// place of the clip's curve: CSS `cubic-bezier(x1, y1, x2, y2)`.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct PositionKey {
    pub t: Duration,
    pub value: [Length; 3],
    pub bezier: Option<[f64; 4]>,
}

/// A rotation offset from rest (XYZ Euler) at `t`.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct RotationKey {
    pub t: Duration,
    pub value: [Angle; 3],
    pub bezier: Option<[f64; 4]>,
}

/// A number without a unit at `t`.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct FactorKey {
    pub t: Duration,
    pub value: f64,
    pub bezier: Option<[f64; 4]>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct LengthKey {
    pub t: Duration,
    pub value: Length,
    pub bezier: Option<[f64; 4]>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct AngleKey {
    pub t: Duration,
    pub value: Angle,
    pub bezier: Option<[f64; 4]>,
}

/// A color at `t`; between keys, linear light is mixed.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct ColorKey {
    pub t: Duration,
    pub value: Rgb,
    pub bezier: Option<[f64; 4]>,
}

/// Motion tree. Arranging clips place their children in time. Tracks (the clips with an id)
/// animate a `target`: a node, an overlay, the camera or a light; SkyKeys has the one sky.
/// - Positions, rotations and camera angles, distance and aim are offsets from the rest pose,
///   where the composition is solved; scale is a factor of rest size. Everything else replaces
///   the value the scene states; opacity and reveal progress are clamped to [0, 1].
/// - A property takes the value of the last track on it that has started, and before any
///   has, the first one's start value. Two tracks on one property may not run at once.
/// - Sync, OnBeat and Follow take no time in their parent: Sync and OnBeat start their clip
///   at the marker wherever they sit, and Follow runs from the start of its leader's first
///   track until `lag` after its last ends.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Clip {
    /// Children one after another.
    Seq { clips: Vec<Clip> },
    /// Children together.
    Par { clips: Vec<Clip> },
    /// Children start `every` apart.
    Stagger { clips: Vec<Clip>, every: Duration },
    /// Start `clip` after `by`.
    Delay { by: Duration, clip: Box<Clip> },
    /// Nothing, for `dur`.
    Hold { dur: Duration },
    /// Start `clip` at a cue.
    Sync { cue: NodeId, clip: Box<Clip> },
    /// Start `clip` on beat `n` of a beat grid.
    OnBeat { grid: NodeId, n: u32, clip: Box<Clip> },
    /// Translation offset from rest.
    Move { id: NodeId, target: NodeId, start: [Length; 3], end: [Length; 3], driver: Option<Driver> },
    /// Rotation offset from rest.
    Turn { id: NodeId, target: NodeId, start: [Angle; 3], end: [Angle; 3], driver: Option<Driver> },
    /// Uniform scale factor (1 = rest).
    Scale { id: NodeId, target: NodeId, start: f64, end: f64, driver: Option<Driver> },
    /// Opacity of a node or overlay. A group's multiplies its members', whatever their supports.
    Fade { id: NodeId, target: NodeId, start: f64, end: f64, driver: Driver },
    /// Camera (azimuth, elevation) offsets around its aim point; `target` is the camera.
    Orbit { id: NodeId, target: NodeId, start: [Angle; 2], end: [Angle; 2], driver: Driver },
    /// Camera distance offset; negative moves closer. `target` is the camera.
    Dolly { id: NodeId, target: NodeId, start: Length, end: Length, driver: Driver },
    /// Follow-through: `target` moves by the offsets of `leader`'s own Move, Turn, Scale and
    /// Keys tracks as they were `lag` earlier, scaled by `gain`. On a target held by `leader`,
    /// this replaces the motion it inherits.
    Follow { id: NodeId, target: NodeId, leader: NodeId, lag: Duration, gain: f64 },
    /// Reveal an overlay unit by unit, each unit starting `every` after the previous.
    Reveal { id: NodeId, target: NodeId, style: RevealStyle, per: RevealUnit, every: Duration, driver: Driver },
    /// Keyframes, the escape hatch when no primitive fits; `curve` eases into each key. Each
    /// `t` counts from the clip's start, and the clip lasts until its last key.
    Keys {
        id: NodeId,
        target: NodeId,
        curve: Curve,
        position: Vec<PositionKey>,
        rotation: Vec<RotationKey>,
        scale: Vec<FactorKey>,
        opacity: Vec<FactorKey>,
    },
    /// Keyframes, timed as in Keys, for what Orbit and Dolly leave of the camera. `aim` shifts
    /// the camera with its aim point; `height` is an orthographic frame's.
    CameraKeys {
        id: NodeId,
        target: NodeId,
        curve: Curve,
        aim: Vec<PositionKey>,
        lens: Vec<LengthKey>,
        fstop: Vec<FactorKey>,
        height: Vec<LengthKey>,
    },
    LightKeys {
        id: NodeId,
        target: NodeId,
        curve: Curve,
        azimuth: Vec<AngleKey>,
        elevation: Vec<AngleKey>,
        exposure: Vec<FactorKey>,
        kelvin: Vec<FactorKey>,
    },
    /// On every material a node is drawn with; a group's reach the members without keys of
    /// their own on the same parameter.
    MaterialKeys {
        id: NodeId,
        target: NodeId,
        curve: Curve,
        base_color: Vec<ColorKey>,
        specular_roughness: Vec<FactorKey>,
        emission_luminance: Vec<FactorKey>,
    },
    /// `rotation` turns an HDRI; `color` is a flat sky's.
    SkyKeys { id: NodeId, curve: Curve, exposure: Vec<FactorKey>, rotation: Vec<AngleKey>, color: Vec<ColorKey> },
    /// Keyframed camera `roll` and lens `shift` (x, y) offsets.
    CameraRigKeys {
        id: NodeId,
        target: NodeId,
        curve: Curve,
        roll: Vec<AngleKey>,
        shift_x: Vec<FactorKey>,
        shift_y: Vec<FactorKey>,
    },
    /// Keyframed post-process grade parameters (`exposure`, `contrast`, `saturation`).
    GradeKeys {
        id: NodeId,
        curve: Curve,
        exposure: Vec<FactorKey>,
        contrast: Vec<FactorKey>,
        saturation: Vec<FactorKey>,
    },
    /// Repeats a clip `count` times, optionally ping-ponging back and forth.
    Repeat { clip: Box<Clip>, count: u32, ping_pong: bool },
}

impl RevealUnit {
    /// The units a reveal shows one by one, in order: authored lines (not layout lines, so
    /// reveal does not depend on layout), words, or chars. Whitespace and blank lines are not
    /// units.
    // ponytail: chars, not grapheme clusters. Precomposed Hangul is one char; add
    // unicode-segmentation if emoji or decomposed jamo reach overlays.
    pub fn units(self, text: &str) -> Vec<&str> {
        match self {
            RevealUnit::Line => text.lines().filter(|l| !l.trim().is_empty()).collect(),
            RevealUnit::Word => text.split_whitespace().collect(),
            RevealUnit::Char => text
                .char_indices()
                .filter(|(_, c)| !c.is_whitespace())
                .map(|(i, c)| &text[i..i + c.len_utf8()])
                .collect(),
        }
    }
}
