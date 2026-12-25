"""Procedural textures: fields, values that vary over a surface. Give one to a material with
`ae.mat.vary(material, "base_color", field)`, or to a shape with `ae.geo.displace(node, field)`.
Wherever a field is taken, so is a plain number."""

from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import Angle, BlendMode, CellFeature, Channel, Field, GradientShape, MathOp, RampEase, Rgb, Space, Stop, WaveProfile, WaveShape
from aesthetic.color import linear
from aesthetic.units import deg


def value(number: float) -> Field:
    return _ir.Constant(value=number)


_FIELDS = (
    _ir.Constant, _ir.Tint, _ir.Coord, _ir.Noise, _ir.Cells, _ir.Wave, _ir.Checker, _ir.Brick, _ir.Gradient, _ir.Ramp,
    _ir.Blend, _ir.Math, _ir.Moved, _ir.Rim, _ir.Part, _ir.Join, _ir.Hue,
)


def _field(x: Field | float) -> Field:
    return x if isinstance(x, _FIELDS) else _ir.Constant(value=x)


def color(code: str) -> Field:
    return _ir.Tint(color=linear(code))


def coords(space: Space = "object") -> Field:
    """The point itself: in meters in the node's frame, 0 to 1 across its "box", its "uv" or its "normal"."""
    return _ir.Coord(space=space)


def noise(
    scale: float, detail: float = 2.0, roughness: float = 0.5, lacunarity: float = 2.0, distortion: float = 0.0,
    w: float = 0.0, colored: bool = False, at: Field | None = None,
) -> Field:
    """Cloudy noise around 0.5, with `scale` blobs a meter; `detail` adds finer octaves."""
    return _ir.Noise(
        at=at, scale=scale, detail=detail, roughness=roughness, lacunarity=lacunarity, distortion=distortion, w=w, color=colored,
    )


def cells(scale: float, feature: CellFeature = "f1", randomness: float = 1.0, w: float = 0.0, at: Field | None = None) -> Field:
    """Voronoi cells, `scale` a meter: scales, pebbles, cracks (`"edge"`), patches (`"color"`)."""
    return _ir.Cells(at=at, scale=scale, feature=feature, randomness=randomness, w=w)


def wave(
    scale: float, shape: WaveShape = "bands_x", profile: WaveProfile = "sine", distortion: float = 0.0, detail: float = 2.0,
    detail_scale: float = 1.0, detail_roughness: float = 0.5, phase: Angle = deg(0), at: Field | None = None,
) -> Field:
    """Stripes or rings; `distortion` makes them wood grain or marble."""
    return _ir.Wave(
        at=at, scale=scale, shape=shape, profile=profile, distortion=distortion, detail=detail,
        detail_scale=detail_scale, detail_roughness=detail_roughness, phase=phase,
    )


def checker(scale: float, a: Field | float = 1.0, b: Field | float = 0.0, at: Field | None = None) -> Field:
    return _ir.Checker(at=at, scale=scale, a=_field(a), b=_field(b))


def brick(
    scale: float, a: Field | float = 0.8, b: Field | float = 0.6, mortar: Field | float = 0.0, mortar_size: float = 0.02,
    width: float = 0.5, height: float = 0.25, offset: float = 0.5, at: Field | None = None,
) -> Field:
    return _ir.Brick(
        at=at, scale=scale, a=_field(a), b=_field(b), mortar=_field(mortar), mortar_size=mortar_size,
        width=width, height=height, offset=offset,
    )


def gradient(shape: GradientShape = "linear", at: Field | None = None) -> Field:
    return _ir.Gradient(at=at, shape=shape)


def ramp(of: Field, stops: Sequence[tuple[float, str]], ease: RampEase = "linear") -> Field:
    """Colors by a field's number: `ramp(noise(5), [(0.4, "#1a0f08"), (0.6, "#c08040")])`."""
    return _ir.Ramp(of=of, stops=tuple(Stop(at=at, color=linear(code)) for at, code in stops), ease=ease)


def levels(of: Field, stops: Sequence[tuple[float, float]], ease: RampEase = "linear") -> Field:
    """A ramp of numbers: remaps a field's contrast."""
    return _ir.Ramp(of=of, stops=tuple(Stop(at=at, color=Rgb((v, v, v))) for at, v in stops), ease=ease)


def blend(a: Field | float, b: Field | float, amount: Field | float = 0.5, mode: BlendMode = "mix") -> Field:
    return _ir.Blend(mode=mode, amount=_field(amount), a=_field(a), b=_field(b))


def math(op: MathOp, a: Field | float, b: Field | float = 0.0) -> Field:
    return _ir.Math(op=op, a=_field(a), b=_field(b))


def moved(
    at: Field | None = None, by: tuple[float, float, float] = (0.0, 0.0, 0.0),
    turn: tuple[Angle, Angle, Angle] = (deg(0), deg(0), deg(0)), scale: tuple[float, float, float] = (1.0, 1.0, 1.0),
) -> Field:
    """A point to read a pattern `at`: `noise(5, at=moved(scale=(1.0, 8.0, 1.0)))` is stretched noise."""
    return _ir.Moved(at=at, by=by, turn=turn, scale=scale)


def rim(blend: float = 0.5) -> Field:
    """0 facing the viewer, 1 at the silhouette."""
    return _ir.Rim(blend=blend)


def part(of: Field, channel: Channel) -> Field:
    return _ir.Part(of=of, channel=channel)


def join(x: Field | float, y: Field | float, z: Field | float) -> Field:
    return _ir.Join(x=_field(x), y=_field(y), z=_field(z))


def hue(of: Field, hue: float = 0.5, saturation: float = 1.0, value: float = 1.0) -> Field:
    return _ir.Hue(of=of, hue=hue, saturation=saturation, value=value)
