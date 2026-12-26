"""Composition roots, multi-shot timelines, transitions, 2D/2.5D camera, backgrounds and tracks."""

from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import (
    CompAudioClip,
    CompBackground,
    CompCamera,
    CompCameraShake,
    CompElement,
    CompGradient,
    CompGradientKey,
    CompGradientKind,
    CompGradientStop,
    CompKey,
    CompLoopMode,
    CompMotionBlur,
    CompPost,
    CompScene,
    CompShot,
    CompTrack,
    CompTrackMod,
    CompTracks,
    CompTransition,
    CompTransitionKind,
    CompUiModel,
)


def key(
    t: float,
    v: float,
    ease: tuple[float, float, float, float] | None = None,
    hold: bool = False,
) -> CompKey:
    """One keyframe at frame `t` with value `v`."""
    return CompKey(t=float(t), v=float(v), ease=ease, hold=hold)


def wiggle(amplitude: float, frequency: float = 4.0, seed: int = 1, octaves: int = 2) -> CompTrackMod:
    """Deterministic procedural noise modifier added to a track."""
    return _ir.CompWiggle(amplitude=float(amplitude), frequency=float(frequency), seed=seed, octaves=octaves)


def loop_track(start: float, end: float, mode: CompLoopMode = "cycle") -> CompTrackMod:
    """Repeats or ping-pongs track evaluation between frames `start` and `end`."""
    return _ir.CompLoop(mode=mode, start=float(start), end=float(end))


def speed_ramp(keys: Sequence[CompKey]) -> CompTrackMod:
    """Remaps evaluation time through a keyframe curve (input frame -> effective frame)."""
    return _ir.CompSpeedRamp(keys=tuple(keys))


def track(
    keys: Sequence[CompKey | tuple[float, float]],
    modifiers: Sequence[CompTrackMod] = (),
) -> CompTrack:
    """An animated scalar track from `CompKey` items or `(frame, value)` pairs."""
    out = tuple(
        k if isinstance(k, CompKey) else CompKey(t=float(k[0]), v=float(k[1]), ease=None, hold=False)
        for k in keys
    )
    return CompTrack(keys=out, modifiers=tuple(modifiers))


def tracks(
    x: CompTrack | None = None,
    y: CompTrack | None = None,
    sx: CompTrack | None = None,
    sy: CompTrack | None = None,
    rot: CompTrack | None = None,
    skx: CompTrack | None = None,
    opacity: CompTrack | None = None,
    reveal: CompTrack | None = None,
    rx: CompTrack | None = None,
    ry: CompTrack | None = None,
    tracking: CompTrack | None = None,
) -> CompTracks:
    """Transform and property tracks for a 2D/2.5D element."""
    return CompTracks(
        x=x, y=y, sx=sx, sy=sy, rot=rot, skx=skx, opacity=opacity, reveal=reveal, rx=rx, ry=ry, tracking=tracking,
    )


def stop(offset: float, color: str) -> CompGradientStop:
    """A gradient stop at `offset` (0..1) with hex `color`."""
    return CompGradientStop(offset=float(offset), color=color)


def gradient(
    stops: Sequence[CompGradientStop | tuple[float, str]],
    kind: CompGradientKind = "linear",
    angle: float = 180.0,
    center: tuple[float, float] = (0.5, 0.5),
    radius: float = 1.0,
) -> CompGradient:
    """Linear or radial CSS-style gradient."""
    parsed = tuple(
        s if isinstance(s, CompGradientStop) else CompGradientStop(offset=float(s[0]), color=s[1])
        for s in stops
    )
    return CompGradient(kind=kind, stops=parsed, angle=float(angle), center=center, radius=float(radius))


def gradient_key(t: float, grad: CompGradient) -> CompGradientKey:
    """Animated background gradient keyframe at frame `t`."""
    return CompGradientKey(t=float(t), gradient=grad)


def bg_color(color: str = "#000000") -> CompBackground:
    """Solid opaque hex color background."""
    return CompBackground(kind="color", value=color, gradient=None, gradient_keys=(), poster=None, video_rate=1.0)


def bg_gradient(
    grad: CompGradient | None = None,
    keys: Sequence[CompGradientKey] = (),
) -> CompBackground:
    """Static or animated gradient background."""
    return CompBackground(
        kind="gradient", value="#000000", gradient=grad, gradient_keys=tuple(keys), poster=None, video_rate=1.0,
    )


def bg_image(path: str) -> CompBackground:
    """Image background relative to the scene folder."""
    return CompBackground(kind="image", value=path, gradient=None, gradient_keys=(), poster=None, video_rate=1.0)


def bg_video(path: str, poster: str | None = None, rate: float = 1.0) -> CompBackground:
    """Video background relative to the scene folder."""
    return CompBackground(
        kind="video", value=path, gradient=None, gradient_keys=(), poster=poster, video_rate=float(rate),
    )


def camera_shake(
    amplitude: float,
    frequency: float = 18.0,
    start: float = 0.0,
    end: float = 999999.0,
    decay: float = 0.0,
    rot_amplitude: float = 0.0,
    seed: int = 1,
) -> CompCameraShake:
    """Deterministic procedural camera shake."""
    return CompCameraShake(
        amplitude=float(amplitude), rot_amplitude=float(rot_amplitude), frequency=float(frequency),
        seed=seed, start=float(start), end=float(end), decay=float(decay),
    )


def camera(
    x: CompTrack | None = None,
    y: CompTrack | None = None,
    zoom: CompTrack | None = None,
    roll: CompTrack | None = None,
    rx: CompTrack | None = None,
    ry: CompTrack | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    shake: CompCameraShake | None = None,
) -> CompCamera:
    """2D/2.5D virtual camera (pan, zoom, roll, tilt and shake)."""
    return CompCamera(x=x, y=y, zoom=zoom, roll=roll, rx=rx, ry=ry, anchor=anchor, shake=shake)


def motion_blur(
    shutter: float = 0.5,
    max_samples: int = 16,
    start_threshold: float = 0.002,
    split_threshold: float = 0.004,
) -> CompMotionBlur:
    """Adaptive 2D subframe motion blur settings."""
    return CompMotionBlur(
        shutter=float(shutter), max_samples=max_samples,
        start_threshold=float(start_threshold), split_threshold=float(split_threshold),
    )


def transition(
    kind: CompTransitionKind = "crossfade",
    duration: int = 15,
    direction: float = 0.0,
    color: str | None = None,
    colors: Sequence[str] = (),
    ease: tuple[float, float, float, float] | None = None,
    zoom_target: tuple[float, float] | None = None,
    tile_size: float | None = None,
    invert_flash: bool = False,
    reverse: bool = False,
    match_id: str | None = None,
) -> CompTransition:
    """Overlap consecutive shots. match_move follows the same top-level layer ID in both."""
    return CompTransition(
        kind=kind, duration=duration, direction=float(direction), color=color, colors=tuple(colors),
        ease=ease, zoom_target=zoom_target, tile_size=tile_size, invert_flash=invert_flash,
        reverse=reverse, match_id=match_id,
    )


def shot(
    id: str,
    frames: int,
    elements: Sequence[CompElement] = (),
    background: CompBackground | None = None,
    camera: CompCamera | None = None,
    ui: CompUiModel | None = None,
    post: CompPost | None = None,
    transition_in: CompTransition | None = None,
) -> CompShot:
    """One shot in a multi-shot composition timeline."""
    bg = background if background is not None else bg_color("#000000")
    return CompShot(
        id=id, frames=frames, background=bg, camera=camera,
        elements=tuple(elements), ui=ui, post=post, transition_in=transition_in,
    )


def comp(
    id: str,
    size: tuple[int, int] = (1920, 1080),
    fps: float = 30.0,
    frames: int | None = None,
    background: CompBackground | None = None,
    camera: CompCamera | None = None,
    elements: Sequence[CompElement] = (),
    shots: Sequence[CompShot] = (),
    ui: CompUiModel | None = None,
    audio: Sequence[CompAudioClip] = (),
    post: CompPost | None = None,
    motion_blur: CompMotionBlur | None = None,
) -> CompScene:
    """Top-level 2D/hybrid composition (`keepframe.scene/3`). Bind to `scene`."""
    bg = background if background is not None else bg_color("#000000")
    shot_tuple = tuple(shots)
    total = frames
    if total is None:
        if len(shot_tuple) > 0:
            acc = 0
            available = 0
            for idx in range(len(shot_tuple)):
                sh = shot_tuple[idx]
                overlap = 0
                tr = sh.transition_in
                if idx > 0:
                    if tr is not None:
                        if tr.kind != "cut":
                            overlap = min(tr.duration, sh.frames, available)
                acc = acc + sh.frames - overlap
                available = sh.frames - overlap
            total = max(1, acc)
        else:
            total = 90
    return CompScene(
        schema=_ir.COMP_SCHEMA, id=id, size=size, fps=float(fps), frames=total,
        background=bg, camera=camera, elements=tuple(elements), shots=shot_tuple,
        ui=ui, audio=tuple(audio), post=post, motion_blur=motion_blur,
    )
