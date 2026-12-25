//! The look: the craft values a preset chose, and where they came from.

use crate::{Driver, Environment, Length, Light, dsl};

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tonemap {
    /// A film-like shoulder: highlights roll off, and saturated colors soften toward white.
    Agx,
    AgxPunchy,
    /// Blender's Filmic, its view until 4.0: a softer shoulder than AgX's, and colors stay
    /// saturated until they are far brighter than white.
    Filmic,
    /// None: a surface lit to 1 at the white balance shows its color as written, and anything
    /// brighter clips. For matching a brand color or a web page.
    Srgb,
}

/// Compositor grade, applied in ACEScg before the view transform `tonemap`.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Grade {
    /// Stops.
    pub exposure: f64,
    /// 1 is neutral.
    pub contrast: f64,
    /// 1 is neutral.
    pub saturation: f64,
    /// Scene white point in kelvin; a light of this temperature renders white.
    pub white_balance: f64,
    pub bloom: f64,
    pub halation: f64,
    pub vignette: f64,
    pub grain: f64,
    pub tonemap: Tonemap,
}

/// One emotion-axis value, in [0, 1].
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct AxisValue {
    pub name: String,
    pub value: f64,
}

/// Which preset, axis values, reference and take produced a look.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Provenance {
    pub preset: String,
    pub axes: Vec<AxisValue>,
    /// Content hash of the reference image or clip the axes were estimated from.
    pub reference: Option<String>,
    /// Which of the brief's takes this program is, counting from 1.
    pub take: Option<u32>,
}

/// Width in meters of the full-frame sensor every `Look.lens` is read against; it spans the
/// frame's long side. Changing either changes what every IR lens means.
pub const SENSOR: f64 = 0.036;

/// The white balance in kelvin every preset uses, and the default light color.
pub const NEUTRAL_KELVIN: f64 = 6500.0;

/// Every scene has one, and a preset makes it. Re-evaluating a preset changes only the look.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// Focal length on a full-frame sensor.
    pub lens: Length,
    /// None keeps everything sharp.
    pub fstop: Option<f64>,
    /// The driver of every track that leaves its `driver` None.
    pub motion: Driver,
    pub lights: Vec<Light>,
    pub environment: Environment,
    pub grade: Grade,
    pub provenance: Provenance,
}
