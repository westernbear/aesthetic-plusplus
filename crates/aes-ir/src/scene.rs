//! Units, nodes, placement, constraints, camera, lights, overlays, the scene.

use crate::{Clip, Look, Material, Modifier, dsl};

/// Length in meters. Write `cm(30)`, `mm(4)` or `m(1.2)`, never a bare number. Axes are
/// right-handed: +Y up, +Z toward the front, +X to the right of a camera at rest on +Z.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Length(pub f64);

/// Angle in radians. Write `deg(25)` or `rad(0.4)`. Right-handed: a positive angle turns
/// counter-clockwise looking down its axis. An azimuth turns about +Y from +Z toward +X, so
/// a positive one moves to the right of a camera at rest on +Z; an elevation turns up from
/// the horizon. A rotation [x, y, z] turns about the parent's X, then Y, then Z.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Angle(pub f64);

/// Time in seconds. Write `s(1.2)` or `ms(80)`.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Duration(pub f64);

/// Registry key of a mesh.
#[dsl]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MeshKey(pub String);

/// Registry key of an HDRI.
#[dsl]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HdriKey(pub String);

/// Registry key of a font.
#[dsl]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontKey(pub String);

/// Registry key of a texture image.
#[dsl]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageKey(pub String);

/// Id of the scene or of a node, camera, light, overlay, track or marker.
/// Matches `[a-z][a-z0-9_]*` and is unique in the scene.
#[dsl]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub String);

/// Linear ACEScg, for materials and the environment.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub [f64; 3]);

/// Linear ACEScg (AP1, D60) to linear Rec.709 (sRGB primaries, D65), Bradford-adapted:
/// the colors glTF, Blender and PNG textures hold.
pub const AP1_TO_REC709: [[f64; 3]; 3] = [
    [1.7050509926, -0.6217921206, -0.0832588720],
    [-0.1302564175, 1.1408047366, -0.0105483191],
    [-0.0240033568, -0.1289689761, 1.1529723329],
];

/// What each ACEScg channel gives of a color's luminance.
pub const AP1_LUMA: [f64; 3] = [0.2722287168, 0.6740817658, 0.0536895174];

impl Rgb {
    pub fn to_rec709(self) -> [f64; 3] {
        AP1_TO_REC709.map(|row| row[0] * self.0[0] + row[1] * self.0[1] + row[2] * self.0[2])
    }

    /// `AP1_TO_REC709` inverted.
    pub fn from_rec709(c: [f64; 3]) -> Rgb {
        let m = &AP1_TO_REC709;
        let col = |k: usize| [m[0][k], m[1][k], m[2][k]];
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
        };
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (a, b, d) = (col(0), col(1), col(2));
        let rows = [cross(b, d), cross(d, a), cross(a, b)];
        let det = dot(a, rows[0]);
        Rgb(rows.map(|r| dot(r, c) / det))
    }
}

/// Display sRGB, 0..1, applied after the view transform: for screen text.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayRgb(pub [f64; 3]);

/// A face of a node's bounding volume. An offset on a face is two lengths in the node's own
/// axes: (x, z) on top, bottom and center, (x, y) on front and back, (z, y) on left and right.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
    Center,
}

/// Symbolic reference to a surface, resolved by the engine after the program has run.
/// On a void's cutter it addresses the inside of the cavity: `place_on(case, niche, "bottom")` sits on its floor.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Anchor {
    pub node: NodeId,
    pub face: Face,
}

/// Hard placement. The support becomes the node's transform parent and is resolved first.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Placement {
    /// Rest on a surface. The engine raycasts onto the real geometry, so floating is impossible.
    PlaceOn {
        on: Anchor,
        /// Offset within the surface from the face center; None leaves it to the solver.
        offset: Option<[Length; 2]>,
        /// Rotation about the surface normal; None leaves it to the solver.
        yaw: Option<Angle>,
    },
    /// Sink into a surface by `depth` (inlays, buttons, set stones).
    Recess { into: Anchor, depth: Length, offset: Option<[Length; 2]>, yaw: Option<Angle> },
    /// Pose in the transform parent's frame. Escape hatch: the floating checker still runs.
    At { position: [Length; 3], rotation: [Angle; 3] },
    /// A void cutter's, and only a cutter's: sink into the host through `face`. The cutter's
    /// extent along the face normal is the cavity depth.
    Carve { face: Face, offset: [Length; 2] },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsgOp {
    Union,
    Difference,
    Intersection,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Start,
    Center,
    End,
}

/// What a node is. Primitives, `Csg` and `Text3d` are Solids; an `Asset` is an imported mesh
/// until `solidify` succeeds; a `Group` has no geometry of its own.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    /// Box with analytically rounded edges; `size` is the full extent along x, y and z, and
    /// `fillet` 0 gives sharp edges.
    RoundBox {
        size: [Length; 3],
        fillet: Length,
    },
    /// Cylinder along Y with rounded rims.
    Cylinder {
        radius: Length,
        height: Length,
        fillet: Length,
    },
    Sphere {
        radius: Length,
    },
    /// Capsule along Y; `height` includes the caps.
    Capsule {
        radius: Length,
        height: Length,
    },
    /// Torus in the XZ plane.
    Torus {
        major: Length,
        minor: Length,
    },
    /// Seamless photo backdrop: a floor curving up into a back wall. `size` is the full width,
    /// height and depth.
    Cyclorama {
        size: [Length; 3],
        curve: Length,
    },
    /// Cone along Y; a `top` above zero cuts its tip off.
    Cone {
        bottom: Length,
        top: Length,
        height: Length,
    },
    /// Sphere of flat triangles of about one size: 20 at `subdivisions` 0, four times as many
    /// at each level.
    Icosphere {
        radius: Length,
        subdivisions: u32,
    },
    /// Turned on a lathe: `profile`, points (distance from the axis, height), swept about Y by
    /// `sweep`. The outline closes along the axis.
    Lathe {
        profile: Vec<[Length; 2]>,
        sweep: Angle,
    },
    /// `outlines`, polygons of points (x, y), pushed `depth` along Z. An outline inside another
    /// is a hole. The front is turned by `twist` and scaled by `taper`; `fillet` rounds the
    /// edges of a front that is neither.
    Extrude {
        outlines: Vec<Vec<[Length; 2]>>,
        depth: Length,
        fillet: Length,
        twist: Angle,
        taper: f64,
    },
    /// `section`, a polygon of points (x, y) about the origin, carried along `path`: a pipe, a
    /// handle, a cable. `scales`, one a path point or one for all, scale it.
    Sweep {
        path: Vec<[Length; 3]>,
        /// A round section, in place of `section`.
        radius: Option<Length>,
        section: Vec<[Length; 2]>,
        scales: Vec<f64>,
        /// Joins the last point to the first.
        closed: bool,
        /// Passes through the points in a curve, not in straight lines.
        smooth: bool,
    },
    /// Skin over horizontal `sections`, from the lowest up.
    Loft {
        sections: Vec<Section>,
    },
    /// Balls of `radius` at `points`, melted together where they come within `blend`.
    Blob {
        points: Vec<[Length; 3]>,
        radius: Length,
        blend: Length,
    },
    /// Any mesh: each face lists its corners counter-clockwise as seen from outside. A Solid if
    /// its faces close, else like an imported mesh.
    Polyhedron {
        vertices: Vec<[Length; 3]>,
        faces: Vec<Vec<u32>>,
    },
    /// `count` copies of the second of `operands` over the surface of the first, which is not
    /// drawn. Each stands on its lowest point, scaled by a random factor within `size` and
    /// turned at random about its own Y, which points along the surface normal, or up for
    /// `upright`. Not a Solid.
    Scatter {
        operands: Vec<Node>,
        count: u32,
        size: [f64; 2],
        upright: bool,
    },
    /// Extruded 3D text; `size` is the cap height. Screen text is a `TextOverlay`.
    Text3d {
        text: String,
        font: FontKey,
        size: Length,
        depth: Length,
        fillet: Length,
        align: TextAlign,
    },
    /// Boolean of Solid operands in order; `difference` subtracts every later operand from the first.
    Csg {
        op: CsgOp,
        operands: Vec<Node>,
    },
    /// Mesh from the asset registry (library or image-to-3D).
    Asset {
        /// Registry key; the registry pins it to a content hash.
        key: MeshKey,
        /// Scale uniformly to this real-world height; None keeps the registry size.
        height: Option<Length>,
        /// OpenPBR per connected component, by the part names the registry lists.
        parts: Vec<PartMaterial>,
        /// Try to repair into a Solid; failure is an error, not a silent fallback.
        solidify: bool,
        /// Draw faces that neither `parts` nor the node's own material covers with the mesh
        /// file's materials and textures, not the container's material.
        file_materials: bool,
        /// The mesh file's blend shapes that are not at rest.
        morphs: Vec<Morph>,
    },
    /// Container; children share its material, and those without a support of their own its
    /// placement and motion.
    Group {
        children: Vec<Node>,
    },
}

/// One horizontal slice of a loft: a polygon of points (x, z).
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub height: Length,
    pub outline: Vec<[Length; 2]>,
}

/// How far a mesh is moved toward one of its blend shapes: 0 is at rest and 1 all the way.
/// Weights below 0 and above 1 overshoot, and several add up.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Morph {
    pub name: String,
    pub weight: f64,
}

/// Material for one named connected component of an imported mesh.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct PartMaterial {
    pub part: String,
    pub material: Material,
}

/// A scene node. Its transform parent is its support (`place_on`, `recess`) if it has one,
/// else the group, CSG or void host that contains it.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    /// None takes the material of the group, CSG result or void host that contains the node,
    /// and `ae.mat.DEFAULT` at the top. Each face of a CSG result or carved host keeps the
    /// material of the operand or cutter it came from. An asset's covers the parts `parts`
    /// leaves out.
    pub material: Option<Material>,
    pub placement: Option<Placement>,
    /// Changes to the shape, in order, before `voids` are carved.
    pub modifiers: Vec<Modifier>,
    /// Feature-edge bevel width, applied after CSG (Solids only). Shrinks where edges are short.
    pub bevel: Option<Length>,
    /// Cutters carved into this Solid, each placed with `Carve`. Anchors on a cutter address
    /// the cavity's inside.
    pub voids: Vec<Node>,
    /// Edits may not change this node or anything placed in or on it. Motion and
    /// constraints that name it are their own sections.
    pub locked: bool,
}

/// A camera. The scene camera's angles and distance left None are solved from the framing
/// constraints; one of `Scene.views` takes the scene camera's.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    pub id: NodeId,
    /// Node the camera aims at; framing slots offset the aim.
    pub target: NodeId,
    /// Around the target; 0 looks along -Z at its front.
    pub azimuth: Option<Angle>,
    pub elevation: Option<Angle>,
    pub distance: Option<Length>,
    pub projection: Projection,
    /// Turn about the line of sight; a positive one tips the camera to its right. None keeps
    /// the horizon level.
    pub roll: Option<Angle>,
    /// Lens shift (right, up) in frame widths: moves the picture without turning the camera.
    pub shift: Option<[f64; 2]>,
    /// Focal length, when not `Look.lens`.
    pub lens: Option<Length>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection {
    /// Seen through `Look.lens`.
    Perspective,
    /// Parallel rays through a frame `height` tall, everything in focus; the lens and f-stop
    /// do nothing. What lies behind the camera is still not seen.
    Orthographic { height: Length },
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum LightKind {
    /// Rectangular softbox, (width, height), facing `target` from `distance`; None is the
    /// camera's target.
    Area { size: [Length; 2], distance: Length, target: Option<NodeId> },
    /// Distant light; `angle` is its angular diameter (bigger = softer shadows).
    Sun { angle: Angle },
    /// Bulb shining all around: a sphere of `radius`, `distance` from `target`.
    Point { radius: Length, distance: Length, target: Option<NodeId> },
    /// Spotlight facing `target`: a cone `cone` wide in all, fading over the outer `blend` (0 to
    /// 1) of it.
    Spot { radius: Length, distance: Length, target: Option<NodeId>, cone: Angle, blend: f64 },
}

/// A light. Azimuth is measured from the camera's rest direction, so a rig survives the
/// solver moving the camera.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    pub id: NodeId,
    pub kind: LightKind,
    pub azimuth: Angle,
    pub elevation: Angle,
    /// Brightness in stops (UsdLux `exposure`, with `intensity` 1).
    pub exposure: f64,
    /// Color temperature in kelvin.
    pub kelvin: f64,
    /// Gel: a color its light is multiplied by.
    pub color: Option<Rgb>,
    /// Where it stands in the world, in place of its distance from its target. Azimuth and
    /// elevation then only say which way it faces: back along them.
    pub position: Option<[Length; 3]>,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Sky {
    /// Registry HDRI (Poly Haven), turned about +Y by `rotation`.
    Hdri { key: HdriKey, rotation: Angle },
    /// One color all around.
    Flat { color: Rgb },
}

/// Light from all around the scene.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Environment {
    pub sky: Sky,
    pub exposure: f64,
    /// False lights the scene without being seen.
    pub visible: bool,
    /// A color behind the scene in the sky's place, before the grade. It gives no light, and no
    /// mirror or glass shows it.
    pub backdrop: Option<Rgb>,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// Screen position: the center, the left and right rule-of-thirds lines at mid height, and
/// the six corner and edge anchors of the title-safe area.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Center,
    ThirdLeft,
    ThirdRight,
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// Inner fraction of the frame that text stays in (SMPTE ST 2046-1 title-safe).
pub const TITLE_SAFE: f64 = 0.90;
/// Inner fraction of the frame that subjects stay in (SMPTE ST 2046-1 action-safe).
pub const ACTION_SAFE: f64 = 0.93;

impl Slot {
    /// Where a box goes for this slot, in frame fractions (x right, y down): the point, and
    /// the point of the box that sits on it, in fractions of the box (0 left or top, 1 right or
    /// bottom).
    pub fn anchor(self) -> ([f64; 2], [f64; 2]) {
        let (lo, hi) = ((1.0 - TITLE_SAFE) / 2.0, (1.0 + TITLE_SAFE) / 2.0);
        match self {
            Slot::Center => ([0.5, 0.5], [0.5, 0.5]),
            Slot::ThirdLeft => ([1.0 / 3.0, 0.5], [0.5, 0.5]),
            Slot::ThirdRight => ([2.0 / 3.0, 0.5], [0.5, 0.5]),
            Slot::TopLeft => ([lo, lo], [0.0, 0.0]),
            Slot::TopCenter => ([0.5, lo], [0.5, 0.0]),
            Slot::TopRight => ([hi, lo], [1.0, 0.0]),
            Slot::BottomLeft => ([lo, hi], [0.0, 1.0]),
            Slot::BottomCenter => ([0.5, hi], [0.5, 1.0]),
            Slot::BottomRight => ([hi, hi], [1.0, 1.0]),
        }
    }
}

/// Fore is at least this fraction nearer than the camera target's center, back this much
/// farther, mid between.
pub const DEPTH_BAND: f64 = 0.1;

/// Depth band for the three-plane composition.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Fore,
    Mid,
    Back,
}

/// Soft constraint. Solved, with the camera, over the freedom hard placement leaves; each
/// `priority` is the constraint's weight in the solver's objective. Unsatisfiable sets are
/// reported, never silently dropped.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Constraint {
    /// Keep `a` within `distance` of `b`.
    Near { a: NodeId, b: NodeId, distance: Length, priority: f64 },
    /// Line up node centers along an axis.
    Align { nodes: Vec<NodeId>, axis: Axis, priority: f64 },
    /// Turn `node`'s front (+Z) toward `toward`, or toward the camera when None.
    Facing { node: NodeId, toward: Option<NodeId>, priority: f64 },
    /// Keep at least `min` of air between `a` and `b`.
    Clearance { a: NodeId, b: NodeId, min: Length, priority: f64 },
    /// Put `node` in a screen slot and depth band; `size` is its fraction of frame height.
    Frame { node: NodeId, slot: Slot, depth: Depth, size: Option<f64>, priority: f64 },
    /// Keep these silhouettes apart in the frame.
    Separate { nodes: Vec<NodeId>, priority: f64 },
}

/// Screen text composited after the view transform (display-referred).
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct TextOverlay {
    pub id: NodeId,
    pub text: String,
    /// Registry font family, e.g. "Pretendard".
    pub font: FontKey,
    pub weight: u32,
    /// Cap height as a fraction of frame height.
    pub size: f64,
    /// Letter spacing in em.
    pub tracking: f64,
    /// Line pitch as a multiple of the em size.
    pub line_height: f64,
    pub color: DisplayRgb,
    pub slot: Slot,
    /// Wrap width as a fraction of frame width. Korean breaks between words (keep-all).
    pub max_width: f64,
    pub align: TextAlign,
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub enum Marker {
    /// Beat grid: beat n is at `offset + n * 60 / bpm`, counting from 0.
    Beat { id: NodeId, bpm: f64, offset: Duration },
    /// Named cue.
    Cue { id: NodeId, at: Duration },
}

#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub fps: u32,
    pub resolution: [u32; 2],
    /// None ends with the longest motion.
    pub duration: Option<Duration>,
    /// Shutter angle for motion blur; `deg(180)` exposes half the frame interval.
    pub shutter: Angle,
}

/// A whole shot.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// IR version; must equal `IR_VERSION`.
    pub ir: u32,
    pub id: NodeId,
    pub nodes: Vec<Node>,
    pub camera: Camera,
    /// More cameras on the same scene, for seeing it from elsewhere. `camera` alone moves and
    /// shoots.
    pub views: Vec<Camera>,
    pub constraints: Vec<Constraint>,
    /// All motion, camera moves included.
    pub motion: Option<Clip>,
    pub overlays: Vec<TextOverlay>,
    pub markers: Vec<Marker>,
    pub look: Look,
    pub output: Output,
}

impl Node {
    /// Structural children: group members, CSG operands, void cutters.
    pub fn children(&self) -> impl Iterator<Item = &Node> {
        let nested: &[Node] = match &self.kind {
            NodeKind::Group { children: c }
            | NodeKind::Csg { operands: c, .. }
            | NodeKind::Scatter { operands: c, .. } => c,
            NodeKind::RoundBox { .. }
            | NodeKind::Cylinder { .. }
            | NodeKind::Sphere { .. }
            | NodeKind::Capsule { .. }
            | NodeKind::Torus { .. }
            | NodeKind::Cyclorama { .. }
            | NodeKind::Cone { .. }
            | NodeKind::Icosphere { .. }
            | NodeKind::Lathe { .. }
            | NodeKind::Extrude { .. }
            | NodeKind::Sweep { .. }
            | NodeKind::Loft { .. }
            | NodeKind::Blob { .. }
            | NodeKind::Polyhedron { .. }
            | NodeKind::Text3d { .. }
            | NodeKind::Asset { .. } => &[],
        };
        nested.iter().chain(&self.voids)
    }

    /// This node without its children: what changes when it does and not when they do.
    /// Which node holds a child, and where, is the child's own.
    pub(crate) fn shallow(&self) -> Node {
        let mut n = self.clone();
        match &mut n.kind {
            NodeKind::Group { children: c }
            | NodeKind::Csg { operands: c, .. }
            | NodeKind::Scatter { operands: c, .. } => c.clear(),
            NodeKind::RoundBox { .. }
            | NodeKind::Cylinder { .. }
            | NodeKind::Sphere { .. }
            | NodeKind::Capsule { .. }
            | NodeKind::Torus { .. }
            | NodeKind::Cyclorama { .. }
            | NodeKind::Cone { .. }
            | NodeKind::Icosphere { .. }
            | NodeKind::Lathe { .. }
            | NodeKind::Extrude { .. }
            | NodeKind::Sweep { .. }
            | NodeKind::Loft { .. }
            | NodeKind::Blob { .. }
            | NodeKind::Polyhedron { .. }
            | NodeKind::Text3d { .. }
            | NodeKind::Asset { .. } => {}
        }
        n.voids.clear();
        n
    }

    /// The node this one is placed on or recessed into, if any.
    pub fn support(&self) -> Option<&NodeId> {
        match &self.placement {
            Some(Placement::PlaceOn { on, .. }) => Some(&on.node),
            Some(Placement::Recess { into, .. }) => Some(&into.node),
            _ => None,
        }
    }
}
