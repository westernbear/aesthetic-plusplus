from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import Angle, Camera, Clip, Constraint, Duration, Look, Marker, TextOverlay
from aesthetic.geo import Node
from aesthetic.units import deg


def scene(
    id: str,
    nodes: Sequence[Node],
    camera: Camera,
    look: Look,
    motion: Clip | None = None,
    constraints: Sequence[Constraint] = (),
    views: Sequence[Camera] = (),
    overlays: Sequence[TextOverlay] = (),
    markers: Sequence[Marker] = (),
    fps: int = 30,
    resolution: tuple[int, int] = (1920, 1080),
    duration: Duration | None = None,
    shutter: Angle = deg(180),
) -> _ir.Scene:
    return _ir.Scene(
        ir=_ir.IR_VERSION, id=id, nodes=tuple(nodes), camera=camera, views=tuple(views), constraints=tuple(constraints),
        motion=motion, overlays=tuple(overlays), markers=tuple(markers),
        look=look,
        output=_ir.Output(fps=fps, resolution=resolution, duration=duration, shutter=shutter),
    )
