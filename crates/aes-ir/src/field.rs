//! Fields: procedural textures and displacements, as expressions over the point they are read
//! at; and the modifiers that reshape a node.

use crate::{Angle, Axis, Channel, Face, Length, Material, Rgb, dsl};

/// A value that varies over a surface. Every field gives three numbers, a color or a vector;
/// one that gives a single number gives it three times, and a parameter that takes one number
/// reads the mean of the three. `at` is the point a pattern is read at; None is the node's own
/// frame, in meters.
///
/// The patterns are Blender's, so a scene looks the same exported there.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    /// One number everywhere.
    Constant { value: f64 },
    /// One color everywhere.
    Tint { color: Rgb },
    /// The point itself, or another thing known there.
    Coord { space: Space },
    /// Fractal noise around 0.5. `detail` is how many octaves are added, each `lacunarity`
    /// times finer and `roughness` times weaker; `w` picks another slice of the same noise.
    /// `color` gives three independent numbers.
    Noise {
        at: Option<Box<Field>>,
        scale: f64,
        detail: f64,
        roughness: f64,
        lacunarity: f64,
        distortion: f64,
        w: f64,
        color: bool,
    },
    /// Cells around scattered points (Voronoi). `randomness` 0 is a square grid.
    Cells { at: Option<Box<Field>>, scale: f64, feature: CellFeature, randomness: f64, w: f64 },
    /// Stripes along an axis, or rings around one, from 0 to 1.
    Wave {
        at: Option<Box<Field>>,
        scale: f64,
        shape: WaveShape,
        profile: WaveProfile,
        distortion: f64,
        detail: f64,
        detail_scale: f64,
        detail_roughness: f64,
        phase: Angle,
    },
    /// Cubes of `a` and `b` in turn.
    Checker { at: Option<Box<Field>>, scale: f64, a: Box<Field>, b: Box<Field> },
    /// Rows of bricks in the xy plane, each a mix of `a` and `b`, with `mortar` between them.
    /// `offset` shifts every second row, in bricks.
    Brick {
        at: Option<Box<Field>>,
        scale: f64,
        a: Box<Field>,
        b: Box<Field>,
        mortar: Box<Field>,
        mortar_size: f64,
        width: f64,
        height: f64,
        offset: f64,
    },
    /// 0 to 1 along x, or out from the origin.
    Gradient { at: Option<Box<Field>>, shape: GradientShape },
    /// Colors by the number `of`: `stops` in order of `at`.
    Ramp { of: Box<Field>, stops: Vec<Stop>, ease: RampEase },
    /// `a` toward `b` by `amount`.
    Blend { mode: BlendMode, amount: Box<Field>, a: Box<Field>, b: Box<Field> },
    /// Arithmetic on each of the three numbers; an operation of one operand ignores `b`.
    Math { op: MathOp, a: Box<Field>, b: Box<Field> },
    /// A point scaled, then turned, then moved: what to read a pattern at to resize or tilt it.
    Moved { at: Option<Box<Field>>, by: [f64; 3], turn: [Angle; 3], scale: [f64; 3] },
    /// 0 where the surface faces the viewer, rising to 1 at its silhouette; `blend` 0 to 1
    /// widens the rim.
    Rim { blend: f64 },
    /// One of the three numbers (`a` is not one).
    Part { of: Box<Field>, channel: Channel },
    /// A vector of three fields' numbers.
    Join { x: Box<Field>, y: Box<Field>, z: Box<Field> },
    /// A color with its hue turned (0.5 is unturned) and its saturation and value scaled.
    Hue { of: Box<Field>, hue: f64, saturation: f64, value: f64 },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    /// The node's own frame, in meters.
    Object,
    /// The node's bounding box, 0 to 1 along each side.
    Box,
    /// An imported mesh's UVs; 0 elsewhere.
    Uv,
    /// The surface normal, in the node's frame.
    Normal,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellFeature {
    /// Distance to the nearest point.
    F1,
    /// Distance to the second nearest point.
    F2,
    /// Distance to the nearest edge between cells.
    Edge,
    /// A random color for each cell.
    Color,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveShape {
    BandsX,
    BandsY,
    BandsZ,
    BandsDiagonal,
    RingsX,
    RingsY,
    RingsZ,
    RingsSpherical,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveProfile {
    Sine,
    Saw,
    Triangle,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientShape {
    Linear,
    Quadratic,
    Easing,
    Diagonal,
    Spherical,
    QuadraticSphere,
    Radial,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampEase {
    Linear,
    Smooth,
    /// Each stop's color up to the next one.
    Step,
}

/// A ramp's color at one value.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub at: f64,
    pub color: Rgb,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Mix,
    Add,
    Subtract,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    LinearLight,
    Darken,
    Lighten,
    Difference,
    Divide,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
    Minimum,
    Maximum,
    /// 1 where `a` is greater than `b`, else 0.
    Greater,
    /// 1 where `a` is less than `b`, else 0.
    Less,
    Modulo,
    /// `a` rounded down to a multiple of `b`.
    Snap,
    Sine,
    Cosine,
    Absolute,
    Fraction,
    /// `a` kept within 0 and 1.
    Clamp,
    SquareRoot,
    /// The length of the vector `a`.
    Magnitude,
    /// The vector `a` at length 1.
    Normalize,
    /// How bright the color `a` is, one number.
    Luminance,
}

/// A field in place of one parameter's constant. An image texture on the same parameter
/// multiplies it.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Varying {
    pub param: VaryParam,
    pub field: Field,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaryParam {
    BaseColor,
    BaseMetalness,
    SpecularRoughness,
    CoatWeight,
    CoatRoughness,
    TransmissionWeight,
    GeometryOpacity,
    EmissionColor,
    /// Nits.
    EmissionLuminance,
    /// Relief in meters. It turns the normal and leaves the outline; the `Displace` modifier
    /// moves the surface itself.
    Height,
}

/// A change to a node's shape.
// A node has a few of them at most.
#[allow(clippy::large_enum_variant)]
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Modifier {
    /// Scale along x, y and z about the node's origin: a sphere becomes an ellipsoid.
    Stretch { by: [f64; 3] },
    /// Cut every face in one quad a corner, `levels` times. `smooth` rounds the shape as it does
    /// (Catmull-Clark); otherwise it only makes room for a displacement or a bend.
    Subdivide { levels: u32, smooth: bool },
    /// Move the surface out along its normals by `by` in meters or, for a `vector` field, by
    /// that vector in the node's frame. The mesh must be fine enough to follow it.
    Displace { by: Field, vector: bool },
    /// Raise every flat face by `depth` in meters, read at its center, and scale its top.
    /// `material` is the raised tops'.
    ExtrudeFaces { depth: Field, scale: f64, material: Option<Material> },
    /// Hollow the shape to walls `thickness` thick, open on `open`.
    Shell { thickness: Length, open: Option<Face> },
    /// Join the shape with its mirror image across the plane through the node's origin.
    Mirror { axis: Axis },
    /// Turn it about Y, by `angle` from its bottom to its top.
    Twist { angle: Angle },
    /// Curl it about Z, its height becoming an arc of `angle`.
    Bend { angle: Angle },
    /// Scale x and z evenly from 1 at its bottom to `top` at its top.
    Taper { top: f64 },
}
