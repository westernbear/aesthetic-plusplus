"""The camera. Its moves are clips (`ae.motion.orbit`, `ae.motion.dolly`) in the scene's motion tree."""

from aesthetic._ir import Angle, Camera, Length, Orthographic, Perspective
from aesthetic.geo import Node


def shot(
    id: str,
    target: Node,
    azimuth: Angle | None = None,
    elevation: Angle | None = None,
    distance: Length | None = None,
    ortho_height: Length | None = None,
    roll: Angle | None = None,
    shift: tuple[float, float] | None = None,
    lens: Length | None = None,
) -> Camera:
    """`ortho_height` makes the view orthographic, with a frame that tall. `lens` is the look's when None."""
    projection = Perspective() if ortho_height is None else Orthographic(height=ortho_height)
    return Camera(
        id=id, target=target.id, azimuth=azimuth, elevation=elevation, distance=distance, projection=projection,
        roll=roll, shift=shift, lens=lens,
    )
