"""Presets: pure functions from emotion axes to concrete craft values.

Every axis is in [0, 1] and maps monotonically:
- weight: airy (0) .. heavy and premium (1). Longer lens, shallower focus, slower motion,
  lower exposure.
- snap: smooth (0) .. snappy and bouncy (1). Shorter spring period, lower damping.
- drama: bright and even (0) .. dramatic (1). Weaker fill, stronger rim, more contrast,
  bloom and vignette, darker environment.
- space: telephoto (0) .. wide-angle (1). Shorter lens.

A slider edits an axis value in the program's preset call; provenance records the call. An
override written after the call pins its value, so the axes that drive it no longer move it.
The takes are points in axis space, one program each. A look's lights are `key_light`,
`fill_light` and `rim_light`."""

from aesthetic import _ir, light, motion
from aesthetic._ir import AxisValue, Look, Provenance
from aesthetic.units import deg, m, mm, s


def _mix(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def look(
    weight: float = 0.5,
    snap: float = 0.5,
    drama: float = 0.5,
    space: float = 0.5,
    reference: str | None = None,
    take: int | None = None,
) -> Look:
    """A look straight from the axes."""
    return _look("look", weight, snap, drama, space, reference, take)


def hero(
    weight: float = 0.8, snap: float = 0.3, drama: float = 0.7, space: float = 0.4,
    reference: str | None = None, take: int | None = None,
) -> Look:
    """Premium hero: heavy, slow, dramatic."""
    return _look("hero", weight, snap, drama, space, reference, take)


def clean(
    weight: float = 0.3, snap: float = 0.4, drama: float = 0.15, space: float = 0.6,
    reference: str | None = None, take: int | None = None,
) -> Look:
    """Bright e-commerce: light, even, wide."""
    return _look("clean", weight, snap, drama, space, reference, take)


def playful(
    weight: float = 0.2, snap: float = 0.85, drama: float = 0.3, space: float = 0.5,
    reference: str | None = None, take: int | None = None,
) -> Look:
    """Bouncy and light."""
    return _look("playful", weight, snap, drama, space, reference, take)


def _look(preset: str, weight: float, snap: float, drama: float, space: float, reference: str | None, take: int | None) -> Look:
    axes = {"weight": weight, "snap": snap, "drama": drama, "space": space}
    for name, v in axes.items():
        if not 0.0 <= v <= 1.0:
            raise ValueError(name + " must be in [0, 1]")
    return Look(
        lens=mm(_mix(35, 100, 0.6 * weight + 0.4 * (1 - space))),
        fstop=_mix(8.0, 2.8, weight),
        motion=motion.spring(period=s(_mix(0.4, 1.0, weight) * _mix(1.2, 0.6, snap)), damping=_mix(0.95, 0.35, snap)),
        lights=(
            light.softbox("key_light", azimuth=deg(-40), elevation=deg(30)),
            light.softbox("fill_light", azimuth=deg(50), elevation=deg(10), exposure=-_mix(1.0, 3.5, drama)),
            light.softbox("rim_light", azimuth=deg(160), elevation=deg(25), size=(m(0.3), m(1.2)), exposure=_mix(-1.0, 1.0, drama)),
        ),
        environment=light.hdri("studio_small_09", exposure=-_mix(0.0, 2.0, drama)),
        grade=_ir.Grade(
            exposure=_mix(0.3, -0.3, weight), contrast=_mix(0.9, 1.3, drama), saturation=1.0,
            white_balance=_ir.NEUTRAL_KELVIN, bloom=_mix(0.02, 0.08, drama), halation=0.02,
            vignette=_mix(0.0, 0.35, drama), grain=0.015, tonemap="agx",
        ),
        provenance=Provenance(
            preset=preset, axes=tuple(AxisValue(name=n, value=v) for n, v in axes.items()),
            reference=reference, take=take,
        ),
    )
