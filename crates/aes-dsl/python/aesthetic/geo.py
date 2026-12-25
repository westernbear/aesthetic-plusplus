"""Node builders. Nothing is mutated: every function returns a new node."""

from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import Anchor, Angle, Axis, Face, Field, Length, Material, Modifier, Morph, NodeKind, Section, TextAlign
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


def cone(id: str, bottom: Length, height: Length, top: Length = cm(0), material: Material | None = None) -> Solid:
    """`bottom` and `top` are radii."""
    return _make(Solid, id, _ir.Cone(bottom=bottom, top=top, height=height), material)


def icosphere(id: str, radius: Length, subdivisions: int = 2, material: Material | None = None) -> Solid:
    """A sphere of even triangles: low-poly rocks at 1, a base to displace at 5."""
    return _make(Solid, id, _ir.Icosphere(radius=radius, subdivisions=subdivisions), material)


def lathe(id: str, profile: Sequence[tuple[Length, Length]], sweep: Angle = deg(360), material: Material | None = None) -> Solid:
    """Turned shapes (bottles, bowls, knobs): `profile` is (distance from the axis, height) points."""
    return _make(Solid, id, _ir.Lathe(profile=tuple(profile), sweep=sweep), material)


def extrude(
    id: str, outline: Sequence[tuple[Length, Length]], depth: Length, holes: Sequence[Sequence[tuple[Length, Length]]] = (),
    fillet: Length = cm(0), twist: Angle = deg(0), taper: float = 1.0, material: Material | None = None,
) -> Solid:
    """A polygon of (x, y) points given `depth` along z."""
    outlines = (tuple(outline), *(tuple(h) for h in holes))
    return _make(Solid, id, _ir.Extrude(outlines=outlines, depth=depth, fillet=fillet, twist=twist, taper=taper), material)


def tube(
    id: str, path: Sequence[tuple[Length, Length, Length]], radius: Length, scales: Sequence[float] = (1.0,),
    closed: bool = False, smooth: bool = True, material: Material | None = None,
) -> Solid:
    """A round pipe along `path`: handles, cables, branches. One of `scales` a point makes it swell or thin."""
    kind = _ir.Sweep(path=tuple(path), radius=radius, scales=tuple(scales), closed=closed, smooth=smooth)
    return _make(Solid, id, kind, material)


def sweep(
    id: str, section: Sequence[tuple[Length, Length]], path: Sequence[tuple[Length, Length, Length]], scales: Sequence[float] = (1.0,),
    closed: bool = False, smooth: bool = True, material: Material | None = None,
) -> Solid:
    """A polygon of (x, y) points carried along `path`, scaled by one of `scales` a point."""
    kind = _ir.Sweep(path=tuple(path), section=tuple(section), scales=tuple(scales), closed=closed, smooth=smooth)
    return _make(Solid, id, kind, material)


def loft(id: str, sections: Sequence[tuple[Length, Sequence[tuple[Length, Length]]]], material: Material | None = None) -> Solid:
    """A skin over (height, polygon of (x, z) points) slices, lowest first."""
    slices = tuple(Section(height=y, outline=tuple(outline)) for y, outline in sections)
    return _make(Solid, id, _ir.Loft(sections=slices), material)


def blob(id: str, points: Sequence[tuple[Length, Length, Length]], radius: Length, blend: Length = cm(1), material: Material | None = None) -> Solid:
    """Balls melted together: clouds, dough, droplets."""
    return _make(Solid, id, _ir.Blob(points=tuple(points), radius=radius, blend=blend), material)


def polyhedron(
    id: str, vertices: Sequence[tuple[Length, Length, Length]], faces: Sequence[Sequence[int]], material: Material | None = None,
) -> Solid:
    """Any mesh. Each face lists its corners counter-clockwise seen from outside."""
    return _make(Solid, id, _ir.Polyhedron(vertices=tuple(vertices), faces=tuple(tuple(f) for f in faces)), material)


def scatter(
    id: str, item: Solid, over: Solid, count: int, size: tuple[float, float] = (1.0, 1.0), upright: bool = False,
    material: Material | None = None,
) -> Imported:
    """`count` copies of `item` on the surface of `over`, which is not drawn: add another node for it."""
    return _make(Imported, id, _ir.Scatter(operands=(over, item), count=count, size=size, upright=upright), material)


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
    material: Material | None = None, file_materials: bool = False, morphs: dict[str, float] | None = None,
) -> Imported:
    """`file_materials` keeps the colors and textures the mesh came with where `parts` and `material` name none.
    `morphs` are weights of the mesh's blend shapes: 0 at rest, 1 all the way, beyond to overshoot."""
    pm = tuple(_ir.PartMaterial(part=k, material=v) for k, v in sorted((parts or {}).items()))
    mw = tuple(Morph(name=k, weight=v) for k, v in sorted((morphs or {}).items()))
    kind = _ir.Asset(key=key, height=height, parts=pm, solidify=False, file_materials=file_materials, morphs=mw)
    return _make(Imported, id, kind, material)


def solidify(node: Imported) -> Solid:
    kind = node.kind
    if not isinstance(kind, _ir.Asset):
        raise ValueError("solidify takes an ae.geo.asset(...)")
    return Solid(
        id=node.id, kind=kind.replace(solidify=True), material=node.material, placement=node.placement,
        modifiers=node.modifiers, bevel=node.bevel, voids=node.voids, locked=node.locked,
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


def _modify[N: Node](node: N, modifier: Modifier) -> N:
    return node.replace(modifiers=(*node.modifiers, modifier))


def stretch[N: Node](node: N, x: float = 1.0, y: float = 1.0, z: float = 1.0) -> N:
    """Scale the shape along its axes: an ellipsoid from a sphere."""
    return _modify(node, _ir.Stretch(by=(x, y, z)))


def subdivide[N: Node](node: N, levels: int = 1, smooth: bool = True) -> N:
    """Split each triangle in four, `levels` times. `smooth` rounds the shape; without it the
    shape stays and gets fine enough to `displace`, `twist` or `bend`."""
    return _modify(node, _ir.Subdivide(levels=levels, smooth=smooth))


def displace[N: Node](node: N, by: Field, vector: bool = False) -> N:
    """Move the surface out by a field (`ae.tex`) in meters."""
    return _modify(node, _ir.Displace(by=by, vector=vector))


def extrude_faces[S: Solid](node: S, depth: Field, scale: float = 1.0, material: Material | None = None) -> S:
    """Raise each flat face by `depth` meters: spikes at scale 0, panels below 1."""
    return _modify(node, _ir.ExtrudeFaces(depth=depth, scale=scale, material=material))


def shell[S: Solid](node: S, thickness: Length, open: Face | None = "top") -> S:
    """Hollow it: a cup from a cylinder."""
    return _modify(node, _ir.Shell(thickness=thickness, open=open))


def mirror[S: Solid](node: S, axis: Axis = "x") -> S:
    return _modify(node, _ir.Mirror(axis=axis))


def twist[N: Node](node: N, angle: Angle) -> N:
    return _modify(node, _ir.Twist(angle=angle))


def bend[N: Node](node: N, angle: Angle) -> N:
    return _modify(node, _ir.Bend(angle=angle))


def taper[N: Node](node: N, top: float) -> N:
    return _modify(node, _ir.Taper(top=top))
