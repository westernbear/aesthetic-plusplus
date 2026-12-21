"""The camera. Its moves are clips (`ae.motion.orbit`, `ae.motion.dolly`) in the scene's motion tree."""

from aesthetic._ir import Angle, Camera, Length
from aesthetic.geo import Node


def shot(
    id: str,
    target: Node,
    azimuth: Angle | None = None,
    elevation: Angle | None = None,
    distance: Length | None = None,
) -> Camera:
    return Camera(
        id=id, target=target.id, azimuth=azimuth, elevation=elevation, distance=distance,
    )
