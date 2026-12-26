from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import (
    Angle, Beat, Camera, Clip, Cue, Curve, Driver, Duration, Length, Light, RevealStyle, RevealUnit,
    Rgb, TextOverlay,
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


def step(dur: Duration) -> Driver:
    """Holds the start value for `dur`, then steps instantaneously to the end."""
    return _ir.Step(dur=dur)


def wiggle(dur: Duration, amplitude: float = 0.15, frequency: float = 6.0, seed: int = 1) -> Driver:
    """Deterministic seeded procedural wiggle driver over `dur`."""
    return _ir.Wiggle(amplitude=float(amplitude), frequency=float(frequency), dur=dur, seed=seed)


def repeat(clip: Clip, count: int = 2, ping_pong: bool = False) -> Clip:
    """Repeats `clip` `count` times, optionally reversing every alternate cycle."""
    return _ir.Repeat(clip=clip, count=count, ping_pong=ping_pong)


def camera_rig_keys(
    id: str,
    target: Camera,
    roll: Sequence[tuple[Duration, Angle]] = (),
    shift_x: Sequence[tuple[Duration, float]] = (),
    shift_y: Sequence[tuple[Duration, float]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """Keyframes camera `roll` and lens `shift` offsets."""
    return _ir.CameraRigKeys(
        id=id, target=target.id, curve=curve,
        roll=tuple(_ir.AngleKey(t=t, value=v, bezier=bezier) for t, v in roll),
        shift_x=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in shift_x),
        shift_y=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in shift_y),
    )


def grade_keys(
    id: str,
    exposure: Sequence[tuple[Duration, float]] = (),
    contrast: Sequence[tuple[Duration, float]] = (),
    saturation: Sequence[tuple[Duration, float]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """Keyframes post-process grade exposure, contrast and saturation."""
    return _ir.GradeKeys(
        id=id, curve=curve,
        exposure=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in exposure),
        contrast=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in contrast),
        saturation=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in saturation),
    )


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
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """`bezier` eases into every key in place of `curve`: CSS `cubic-bezier(x1, y1, x2, y2)`."""
    return _ir.Keys(
        id=id, target=target.id, curve=curve,
        position=tuple(_ir.PositionKey(t=t, value=v, bezier=bezier) for t, v in position),
        rotation=tuple(_ir.RotationKey(t=t, value=v, bezier=bezier) for t, v in rotation),
        scale=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in scale),
        opacity=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in opacity),
    )


def camera_keys(
    id: str,
    target: Camera,
    aim: Sequence[tuple[Duration, tuple[Length, Length, Length]]] = (),
    lens: Sequence[tuple[Duration, Length]] = (),
    fstop: Sequence[tuple[Duration, float]] = (),
    height: Sequence[tuple[Duration, Length]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """`aim` shifts the camera from rest; `height` is an orthographic frame's."""
    return _ir.CameraKeys(
        id=id, target=target.id, curve=curve,
        aim=tuple(_ir.PositionKey(t=t, value=v, bezier=bezier) for t, v in aim),
        lens=tuple(_ir.LengthKey(t=t, value=v, bezier=bezier) for t, v in lens),
        fstop=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in fstop),
        height=tuple(_ir.LengthKey(t=t, value=v, bezier=bezier) for t, v in height),
    )


def light_keys(
    id: str,
    target: Light,
    azimuth: Sequence[tuple[Duration, Angle]] = (),
    elevation: Sequence[tuple[Duration, Angle]] = (),
    exposure: Sequence[tuple[Duration, float]] = (),
    kelvin: Sequence[tuple[Duration, float]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    return _ir.LightKeys(
        id=id, target=target.id, curve=curve,
        azimuth=tuple(_ir.AngleKey(t=t, value=v, bezier=bezier) for t, v in azimuth),
        elevation=tuple(_ir.AngleKey(t=t, value=v, bezier=bezier) for t, v in elevation),
        exposure=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in exposure),
        kelvin=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in kelvin),
    )


def material_keys(
    id: str,
    target: Node,
    color: Sequence[tuple[Duration, Rgb]] = (),
    roughness: Sequence[tuple[Duration, float]] = (),
    emission: Sequence[tuple[Duration, float]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """On every material of a node or a group's members. Fade a node with `fade`."""
    return _ir.MaterialKeys(
        id=id, target=target.id, curve=curve,
        base_color=tuple(_ir.ColorKey(t=t, value=v, bezier=bezier) for t, v in color),
        specular_roughness=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in roughness),
        emission_luminance=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in emission),
    )


def sky_keys(
    id: str,
    exposure: Sequence[tuple[Duration, float]] = (),
    rotation: Sequence[tuple[Duration, Angle]] = (),
    color: Sequence[tuple[Duration, Rgb]] = (),
    curve: Curve = _CURVE,
    bezier: tuple[float, float, float, float] | None = None,
) -> Clip:
    """`rotation` turns an HDRI; `color` is a flat sky's."""
    return _ir.SkyKeys(
        id=id, curve=curve,
        exposure=tuple(_ir.FactorKey(t=t, value=v, bezier=bezier) for t, v in exposure),
        rotation=tuple(_ir.AngleKey(t=t, value=v, bezier=bezier) for t, v in rotation),
        color=tuple(_ir.ColorKey(t=t, value=v, bezier=bezier) for t, v in color),
    )
