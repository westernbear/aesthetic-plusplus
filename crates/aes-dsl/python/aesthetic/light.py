"""Lights and the environment; a look carries both."""

from aesthetic import _ir
from aesthetic._ir import Angle, Environment, Length, Light, Rgb
from aesthetic.color import linear
from aesthetic.geo import Node
from aesthetic.units import cm, deg, m


def _gel(color: str | None) -> Rgb | None:
    return linear(color) if color is not None else None


def softbox(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    distance: Length = m(1.2),
    size: tuple[Length, Length] = (cm(60), cm(60)),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
    target: Node | None = None,
    color: str | None = None,
) -> Light:
    return Light(
        id=id, kind=_ir.Area(size=size, distance=distance, target=target.id if target else None),
        azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin, color=_gel(color),
    )


def sun(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    angle: Angle = deg(0.5),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
    color: str | None = None,
) -> Light:
    return Light(
        id=id, kind=_ir.Sun(angle=angle),
        azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin, color=_gel(color),
    )


def bulb(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    distance: Length = m(1.2),
    radius: Length = cm(5),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
    target: Node | None = None,
    color: str | None = None,
) -> Light:
    """Shines all around."""
    return Light(
        id=id, kind=_ir.Point(radius=radius, distance=distance, target=target.id if target else None),
        azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin, color=_gel(color),
    )


def spot(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    distance: Length = m(1.2),
    cone: Angle = deg(45),
    blend: float = 0.15,
    radius: Length = cm(5),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
    target: Node | None = None,
    color: str | None = None,
) -> Light:
    """A cone of light toward its target; `blend` softens its edge."""
    kind = _ir.Spot(radius=radius, distance=distance, target=target.id if target else None, cone=cone, blend=blend)
    return Light(id=id, kind=kind, azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin, color=_gel(color))


def stand(light: Light, position: tuple[Length, Length, Length]) -> Light:
    """`light` at a world position, facing back along its azimuth and elevation."""
    return light.replace(position=position)


def hdri(
    key: str,
    rotation: Angle = deg(0),
    exposure: float = 0.0,
    visible: bool = False,
    backdrop: str | None = None,
) -> Environment:
    return Environment(
        sky=_ir.Hdri(key=key, rotation=rotation), exposure=exposure, visible=visible,
        backdrop=linear(backdrop) if backdrop else None,
    )


def flat(color: str, exposure: float = 0.0, visible: bool = False, backdrop: str | None = None) -> Environment:
    """One color all around. `backdrop` is what the camera sees behind the scene instead."""
    return Environment(
        sky=_ir.Flat(color=linear(color)), exposure=exposure, visible=visible,
        backdrop=linear(backdrop) if backdrop else None,
    )
