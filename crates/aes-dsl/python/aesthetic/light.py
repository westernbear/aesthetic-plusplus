"""Lights and the environment; a look carries both."""

from aesthetic import _ir
from aesthetic._ir import Angle, Environment, Length, Light
from aesthetic.color import linear
from aesthetic.geo import Node
from aesthetic.units import cm, deg, m


def softbox(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    distance: Length = m(1.2),
    size: tuple[Length, Length] = (cm(60), cm(60)),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
    target: Node | None = None,
) -> Light:
    return Light(
        id=id, kind=_ir.Area(size=size, distance=distance, target=target.id if target else None),
        azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin,
    )


def sun(
    id: str,
    azimuth: Angle,
    elevation: Angle,
    angle: Angle = deg(0.5),
    exposure: float = 0.0,
    kelvin: float = _ir.NEUTRAL_KELVIN,
) -> Light:
    return Light(
        id=id, kind=_ir.Sun(angle=angle),
        azimuth=azimuth, elevation=elevation, exposure=exposure, kelvin=kelvin,
    )


def hdri(key: str, rotation: Angle = deg(0), exposure: float = 0.0, visible: bool = False) -> Environment:
    return Environment(sky=_ir.Hdri(key=key, rotation=rotation), exposure=exposure, visible=visible)


def flat(color: str, exposure: float = 0.0, visible: bool = False) -> Environment:
    return Environment(sky=_ir.Flat(color=linear(color)), exposure=exposure, visible=visible)
