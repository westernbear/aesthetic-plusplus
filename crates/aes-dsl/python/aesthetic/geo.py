"""Node builders. Nothing is mutated: every function returns a new node."""

from aesthetic import _ir
from aesthetic._ir import Anchor, Angle, Face, Length, Material, NodeKind, TextAlign
from aesthetic.text import FONT
from aesthetic.units import cm, deg, m, mm


class Node(_ir.Node):
    """Any node. A group is a plain Node."""


class Solid(Node):
    """Closed and manifold: CSG, carve_void and bevel accept it."""


class Imported(Node):
    """Registry mesh. Collides through a convex decomposition; `solidify` it to carve or bevel."""


def _make[N: Node](cls: type[N], id: str, kind: NodeKind, material: Material | None = None) -> N:
    return cls(id=id, kind=kind, material=material, locked=False)


def round_box(id: str, size: tuple[Length, Length, Length], fillet: Length = cm(0), material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.RoundBox(size=size, fillet=fillet), material)


def cylinder(id: str, radius: Length, height: Length, fillet: Length = cm(0), material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Cylinder(radius=radius, height=height, fillet=fillet), material)


def sphere(id: str, radius: Length, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Sphere(radius=radius), material)


def capsule(id: str, radius: Length, height: Length, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Capsule(radius=radius, height=height), material)


def torus(id: str, major: Length, minor: Length, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Torus(major=major, minor=minor), material)


def stage(
    id: str,
    size: tuple[Length, Length, Length] = (m(4), m(3), m(4)),
    curve: Length = cm(60),
    material: Material | None = None,
) -> Solid:
    return _make(Solid, id, _ir.Cyclorama(size=size, curve=curve), material)


def text3d(
    id: str,
    text: str,
    size: Length,
    depth: Length,
    font: str = FONT,
    fillet: Length = mm(0.5),
    align: TextAlign = "center",
    material: Material | None = None,
) -> Solid:
    kind = _ir.Text3d(text=text, font=font, size=size, depth=depth, fillet=fillet, align=align)
    return _make(Solid, id, kind, material)


def union(id: str, *parts: Solid, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Csg(op="union", operands=parts), material)


def subtract(id: str, base: Solid, *cutters: Solid, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Csg(op="difference", operands=(base, *cutters)), material)


def intersect(id: str, *parts: Solid, material: Material | None = None) -> Solid:
    return _make(Solid, id, _ir.Csg(op="intersection", operands=parts), material)


def asset(
    id: str, key: str, height: Length | None = None, parts: dict[str, Material] | None = None,
    material: Material | None = None, file_materials: bool = False,
) -> Imported:
    """`file_materials` keeps the colors and textures the mesh came with where `parts` and `material` name none."""
    pm = tuple(_ir.PartMaterial(part=k, material=v) for k, v in sorted((parts or {}).items()))
    return _make(Imported, id, _ir.Asset(key=key, height=height, parts=pm, solidify=False, file_materials=file_materials), material)


def solidify(node: Imported) -> Solid:
    kind = node.kind
    if not isinstance(kind, _ir.Asset):
        raise ValueError("solidify takes an ae.geo.asset(...)")
    return Solid(
        id=node.id, kind=kind.replace(solidify=True), material=node.material, placement=node.placement,
        bevel=node.bevel, voids=node.voids, locked=node.locked,
    )


def group(id: str, *children: Node, material: Material | None = None) -> Node:
    return _make(Node, id, _ir.Group(children=children), material)


def bevel[S: Solid](node: S, width: Length) -> S:
    return node.replace(bevel=width)


def carve_void[S: Solid](host: S, cutter: Solid, face: Face = "front", offset: tuple[Length, Length] = (cm(0), cm(0))) -> S:
    return host.replace(voids=(*host.voids, cutter.replace(placement=_ir.Carve(face=face, offset=offset))))


def place_on[N: Node](node: N, on: Node, face: Face = "top", offset: tuple[Length, Length] | None = None, yaw: Angle | None = None) -> N:
    return node.replace(placement=_ir.PlaceOn(on=Anchor(node=on.id, face=face), offset=offset, yaw=yaw))


def recess[N: Node](node: N, into: Node, depth: Length, face: Face = "top", offset: tuple[Length, Length] | None = None, yaw: Angle | None = None) -> N:
    return node.replace(placement=_ir.Recess(into=Anchor(node=into.id, face=face), depth=depth, offset=offset, yaw=yaw))


def at[N: Node](node: N, position: tuple[Length, Length, Length], rotation: tuple[Angle, Angle, Angle] = (deg(0), deg(0), deg(0))) -> N:
    return node.replace(placement=_ir.At(position=position, rotation=rotation))


def lock[N: Node](node: N) -> N:
    return node.replace(locked=True)
