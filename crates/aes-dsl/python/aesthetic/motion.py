from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import (
    Angle, Beat, Camera, Clip, Cue, Curve, Driver, Duration, Length, RevealStyle, RevealUnit,
    TextOverlay,
)
from aesthetic.geo import Node
from aesthetic.units import cm, deg, ms, s

_BACK = 1.70158
_CURVE: Curve = "cubic_in_out"


def ease(dur: Duration, curve: Curve = _CURVE) -> Driver:
    return _ir.Ease(curve=curve, dur=dur)


def spring(period: Duration, damping: float) -> Driver:
    return _ir.Spring(period=period, damping=damping)


def overshoot(dur: Duration, amount: float = _BACK) -> Driver:
    return _ir.Overshoot(amount=amount, dur=dur)


def anticipate(dur: Duration, amount: float = _BACK) -> Driver:
    return _ir.Anticipate(amount=amount, dur=dur)


def seq(*clips: Clip) -> Clip:
    return _ir.Seq(clips=clips)


def par(*clips: Clip) -> Clip:
    return _ir.Par(clips=clips)


def stagger(*clips: Clip, every: Duration) -> Clip:
    return _ir.Stagger(clips=clips, every=every)


def delay(clip: Clip, by: Duration) -> Clip:
    return _ir.Delay(by=by, clip=clip)


def hold(dur: Duration) -> Clip:
    return _ir.Hold(dur=dur)


def beat(id: str, bpm: float, offset: Duration = s(0)) -> Beat:
    return _ir.Beat(id=id, bpm=bpm, offset=offset)


def cue(id: str, at: Duration) -> Cue:
    return _ir.Cue(id=id, at=at)


def sync(clip: Clip, cue: Cue) -> Clip:
    return _ir.Sync(cue=cue.id, clip=clip)


def on_beat(clip: Clip, grid: Beat, n: int) -> Clip:
    return _ir.OnBeat(grid=grid.id, n=n, clip=clip)


def move(
    id: str,
    target: Node,
    start: tuple[Length, Length, Length],
    end: tuple[Length, Length, Length] = (cm(0), cm(0), cm(0)),
    driver: Driver | None = None,
) -> Clip:
    return _ir.Move(id=id, target=target.id, start=start, end=end, driver=driver)


def rise(id: str, target: Node, by: Length, driver: Driver | None = None) -> Clip:
    """Enter from `by` below and rise into the rest pose, out of the support if it has one."""
    return move(id, target, start=(cm(0), -by, cm(0)), driver=driver)


def turn(
    id: str,
    target: Node,
    start: tuple[Angle, Angle, Angle],
    end: tuple[Angle, Angle, Angle] = (deg(0), deg(0), deg(0)),
    driver: Driver | None = None,
) -> Clip:
    return _ir.Turn(id=id, target=target.id, start=start, end=end, driver=driver)


def spin(id: str, target: Node, by: Angle, driver: Driver | None = None) -> Clip:
    """Turn `by` about the vertical axis, ending at rest."""
    return turn(id, target, start=(deg(0), -by, deg(0)), driver=driver)


def scale(id: str, target: Node, start: float, end: float = 1.0, driver: Driver | None = None) -> Clip:
    return _ir.Scale(id=id, target=target.id, start=start, end=end, driver=driver)


def pop(id: str, target: Node, driver: Driver | None = None) -> Clip:
    """Grow from nothing to rest size."""
    return scale(id, target, start=0.0, driver=driver)


def fade(id: str, target: Node | TextOverlay, start: float, driver: Driver, end: float = 1.0) -> Clip:
    return _ir.Fade(id=id, target=target.id, start=start, end=end, driver=driver)


def orbit(id: str, target: Camera, by: Angle, driver: Driver) -> Clip:
    """Sweep `by` around the camera's aim point into the rest angle."""
    return _ir.Orbit(id=id, target=target.id, start=(-by, deg(0)), end=(deg(0), deg(0)), driver=driver)


def dolly(id: str, target: Camera, by: Length, driver: Driver) -> Clip:
    """Push in from `by` farther away to the rest distance."""
    return _ir.Dolly(id=id, target=target.id, start=by, end=cm(0), driver=driver)


def follow(id: str, target: Node, leader: Node, lag: Duration = ms(80), gain: float = 1.0) -> Clip:
    return _ir.Follow(id=id, target=target.id, leader=leader.id, lag=lag, gain=gain)


def reveal(
    id: str,
    target: TextOverlay,
    driver: Driver,
    style: RevealStyle = "rise",
    per: RevealUnit = "char",
    every: Duration = ms(35),
) -> Clip:
    return _ir.Reveal(id=id, target=target.id, style=style, per=per, every=every, driver=driver)


def keys(
    id: str,
    target: Node,
    position: Sequence[tuple[Duration, tuple[Length, Length, Length]]] = (),
    rotation: Sequence[tuple[Duration, tuple[Angle, Angle, Angle]]] = (),
    scale: Sequence[tuple[Duration, float]] = (),
    opacity: Sequence[tuple[Duration, float]] = (),
    curve: Curve = _CURVE,
) -> Clip:
    return _ir.Keys(
        id=id, target=target.id, curve=curve,
        position=tuple(_ir.PositionKey(t=t, value=v) for t, v in position),
        rotation=tuple(_ir.RotationKey(t=t, value=v) for t, v in rotation),
        scale=tuple(_ir.FactorKey(t=t, value=v) for t, v in scale),
        opacity=tuple(_ir.FactorKey(t=t, value=v) for t, v in opacity),
    )
