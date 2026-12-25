from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import Angle, Camera, Clip, Constraint, Environment, Grade, Length, Light, Material, Morph, Pose, TextOverlay, Wear, Weigh
from aesthetic.geo import Node, group


def edit(
    base: str,
    remove: Sequence[str] = (),
    nodes: Sequence[Node] = (),
    poses: Sequence[Pose] = (),
    wear: Sequence[Wear] = (),
    weigh: Sequence[Weigh] = (),
    lights: Sequence[Light] = (),
    camera: Camera | None = None,
    lens: Length | None = None,
    fstop: float | None = None,
    environment: Environment | None = None,
    grade: Grade | None = None,
    constraints: Sequence[Constraint] = (),
    motion: Clip | None = None,
    overlays: Sequence[TextOverlay] = (),
) -> _ir.Edits:
    """The scene the program is given as `base`, with changes: bind it to `scene`. A node or light with an id the base has takes that one's place; what nothing names stays."""
    return _ir.Edits(
        base=base, remove=tuple(remove), nodes=tuple(nodes), poses=tuple(poses), wear=tuple(wear), weigh=tuple(weigh),
        lights=tuple(lights), camera=camera, lens=lens, fstop=fstop, environment=environment, grade=grade,
        constraints=tuple(constraints), motion=motion, overlays=tuple(overlays),
    )


def existing(id: str) -> Node:
    """Stands for the base scene's node `id`, to place on, aim at or frame. It is not one of `nodes`."""
    return group(id)


def pose(
    node: str,
    position: tuple[Length, Length, Length] | None = None,
    rotation: tuple[Angle, Angle, Angle] | None = None,
    stretch: tuple[float, float, float] | None = None,
) -> Pose:
    """Another pose for the base scene's `node`, in the frame of what holds it; None keeps what it has."""
    return Pose(node=node, position=position, rotation=rotation, stretch=stretch)


def wear(node: str, material: Material) -> Wear:
    """Another material for the base scene's `node`."""
    return Wear(node=node, material=material)


def weigh(node: str, morphs: dict[str, float]) -> Weigh:
    """Other weights for some blend shapes of the base scene's imported mesh `node`."""
    return Weigh(node=node, morphs=tuple(Morph(name=k, weight=v) for k, v in sorted(morphs.items())))
