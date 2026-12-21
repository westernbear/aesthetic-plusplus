//! Node geometry. Primitives are generated analytically with their fillets built in.
//! CSG, voids and feature-edge bevel run only on manifold Solids, in that order.
//! Imported meshes are used as they are, unless `solidify` asks for a watertight repair.

use aes_assets::{Imported, TriMesh};
use aes_ir::{Diagnostic, Material, Node};
use std::collections::BTreeMap;

aes_ir::codes! {
    NOT_SOLID = "GEO001" Error "CSG, a void or a bevel was applied to a mesh that is not a Solid"
        "Use primitives here, or wrap the asset in ae.geo.solidify(...); imported meshes cannot be cut.";
    SOLIDIFY_FAILED = "GEO002" Error "The imported mesh could not be repaired into a Solid"
        "Use the asset without solidify, CSG, voids or bevel.";
    EMPTY = "GEO003" Error "The CSG result is empty"
        "Make the operands overlap; subtract keeps the base minus every cutter.";
    BEVEL_NARROWED = "GEO004" Warning "The bevel was narrowed where edges are too short"
        "Use a smaller bevel(...) if the narrowing shows.";
    BEVEL_SKIPPED = "GEO005" Warning "The bevel failed and was left off"
        "Use a smaller bevel(...), or none.";
}

/// A node's own geometry. `solid` means a closed manifold. Physics uses a solid exactly
/// and an imported mesh through a convex decomposition.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// `mesh.parts` index `materials`.
    pub mesh: TriMesh,
    pub solid: bool,
    /// Each face's resolved material, by `Node.material`'s rule: an operand's or cutter's
    /// faces keep theirs, an asset's parts take `parts` or the node's.
    pub materials: Vec<Material>,
}

/// Builds `node`'s own geometry with its voids carved and its bevel applied.
/// CSG operands and void cutters are consumed. Group members are separate shapes, so a
/// group's own geometry is empty. `inherited` is the container's resolved material, or
/// `Material::DEFAULT` at the top. `imported` maps asset keys to their loaded meshes.
/// Pushes errors and warnings to `out`; returns None after an error.
pub fn build(
    node: &Node,
    inherited: &Material,
    imported: &BTreeMap<String, Imported>,
    out: &mut Vec<Diagnostic>,
) -> Option<Shape> {
    let _ = (node, inherited, imported, out);
    todo!(
        "primitives analytically; Text3d via CrossSection extrusion; CSG and voids in manifold3d; bevel by dihedral angle"
    )
}
