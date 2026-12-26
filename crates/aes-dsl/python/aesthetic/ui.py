"""Dynamic Flex/Grid UI components, styled chrome, charts, syntax-highlighted code views and cursor rigs."""

from typing import Sequence

from aesthetic._ir import (
    CompBlend,
    CompCanonical,
    CompChart,
    CompChartKind,
    CompClip,
    CompCodeView,
    CompCursor,
    CompCursorStyle,
    CompElement,
    CompFilter,
    CompGradient,
    CompLayoutMode,
    CompMatte,
    CompPathFollow,
    CompShadow,
    CompTrack,
    CompTracks,
    CompUiComponent,
    CompUiKind,
    CompUiLayout,
    CompUiModel,
    CompUiState,
    CompVfx,
)


def state(
    frames: tuple[int, int],
    background: str | None = None,
    color: str | None = None,
    text: str | None = None,
    hidden: bool = False,
) -> CompUiState:
    """Frame-ranged state override for a UI component."""
    return CompUiState(frames=frames, background=background, color=color, text=text, hidden=hidden)


def chart(
    kind: CompChartKind,
    values: Sequence[float],
    max_value: float = 100.0,
    progress: CompTrack | None = None,
    color: str = "#5b6cff",
    track_color: str = "#222634",
    accent_color: str | None = None,
    label: str | None = None,
) -> CompChart:
    """Animated gauge, bar chart, spline area chart or LED equalizer."""
    return CompChart(
        chart_kind=kind, values=tuple(float(v) for v in values), progress=progress,
        max_value=float(max_value), color=color, track_color=track_color,
        accent_color=accent_color, label=label,
    )


def code(
    lines: Sequence[str],
    font_size: float = 15.0,
    line_height: float = 1.5,
    reveal_chars: CompTrack | None = None,
    glow_line: CompTrack | None = None,
    accent_color: str = "#7ee787",
) -> CompCodeView:
    """Syntax-highlighted streaming code view."""
    return CompCodeView(
        lines=tuple(lines), font_size=float(font_size), line_height=float(line_height),
        reveal_chars=reveal_chars, glow_line=glow_line, accent_color=accent_color,
    )


def layout(
    mode: CompLayoutMode = "fixed",
    gap: CompTrack | None = None,
    padding: tuple[float, float, float, float] = (0.0, 0.0, 0.0, 0.0),
    columns: int = 2,
    width: CompTrack | None = None,
    height: CompTrack | None = None,
) -> CompUiLayout:
    """Dynamic Flex/Grid layout container properties with animated reflow."""
    return CompUiLayout(mode=mode, gap=gap, padding=padding, columns=columns, width=width, height=height)


def component(
    id: str,
    bbox: tuple[float, float, float, float],
    kind: CompUiKind = "generic",
    text: str | None = None,
    background: str | None = None,
    background_gradient: CompGradient | None = None,
    color: str | None = None,
    radius: float = 0.0,
    font_size: float = 0.0,
    border_width: float = 0.0,
    border_color: str | None = None,
    border_gradient: CompGradient | None = None,
    opacity: float = 1.0,
    ui_layout: CompUiLayout | None = None,
    ui_chart: CompChart | None = None,
    ui_code: CompCodeView | None = None,
    children: Sequence[CompUiComponent] = (),
    states: Sequence[CompUiState] = (),
) -> CompUiComponent:
    """A styled UI component node."""
    return CompUiComponent(
        id=id, kind=kind, bbox=bbox, text=text, background=background,
        background_gradient=background_gradient, color=color, radius=float(radius),
        font_size=float(font_size), border_width=float(border_width),
        border_color=border_color, border_gradient=border_gradient, opacity=float(opacity),
        layout=ui_layout, chart=ui_chart, code=ui_code, children=tuple(children), states=tuple(states),
    )


def card(
    id: str,
    bbox: tuple[float, float, float, float],
    background: str = "#161922",
    radius: float = 16.0,
    border_width: float = 1.0,
    border_color: str | None = "#ffffff22",
    border_gradient: CompGradient | None = None,
    children: Sequence[CompUiComponent] = (),
    ui_layout: CompUiLayout | None = None,
    text: str | None = None,
    color: str | None = "#ffffff",
    font_size: float = 16.0,
    states: Sequence[CompUiState] = (),
) -> CompUiComponent:
    """Styled UI card container."""
    return component(
        id=id, bbox=bbox, kind="card", text=text, background=background, color=color,
        radius=radius, font_size=font_size, border_width=border_width, border_color=border_color,
        border_gradient=border_gradient, ui_layout=ui_layout, children=children, states=states,
    )


def button(
    id: str,
    bbox: tuple[float, float, float, float],
    text: str,
    background: str = "#5b6cff",
    color: str = "#ffffff",
    radius: float = 10.0,
    font_size: float = 15.0,
    states: Sequence[CompUiState] = (),
) -> CompUiComponent:
    """Styled UI button."""
    return component(
        id=id, bbox=bbox, kind="button", text=text, background=background,
        color=color, radius=radius, font_size=font_size, states=states,
    )


def flex_row(
    id: str,
    bbox: tuple[float, float, float, float],
    children: Sequence[CompUiComponent],
    gap: CompTrack | None = None,
    padding: tuple[float, float, float, float] = (12.0, 12.0, 12.0, 12.0),
    background: str | None = None,
    radius: float = 12.0,
    width: CompTrack | None = None,
    height: CompTrack | None = None,
) -> CompUiComponent:
    """Horizontal Flex container whose children reflow dynamically with animated gap or width."""
    return component(
        id=id, bbox=bbox, kind="generic", background=background, radius=radius,
        ui_layout=layout(mode="flex_row", gap=gap, padding=padding, width=width, height=height),
        children=children,
    )


def flex_col(
    id: str,
    bbox: tuple[float, float, float, float],
    children: Sequence[CompUiComponent],
    gap: CompTrack | None = None,
    padding: tuple[float, float, float, float] = (12.0, 12.0, 12.0, 12.0),
    background: str | None = None,
    radius: float = 12.0,
    width: CompTrack | None = None,
    height: CompTrack | None = None,
) -> CompUiComponent:
    """Vertical Flex container whose children reflow dynamically."""
    return component(
        id=id, bbox=bbox, kind="generic", background=background, radius=radius,
        ui_layout=layout(mode="flex_col", gap=gap, padding=padding, width=width, height=height),
        children=children,
    )


def grid(
    id: str,
    bbox: tuple[float, float, float, float],
    children: Sequence[CompUiComponent],
    columns: int = 3,
    gap: CompTrack | None = None,
    padding: tuple[float, float, float, float] = (12.0, 12.0, 12.0, 12.0),
    background: str | None = None,
    radius: float = 12.0,
    width: CompTrack | None = None,
    height: CompTrack | None = None,
) -> CompUiComponent:
    """Grid container (bento / 24-col responsive grid) with animated gap and width reflow."""
    return component(
        id=id, bbox=bbox, kind="generic", background=background, radius=radius,
        ui_layout=layout(mode="grid", columns=columns, gap=gap, padding=padding, width=width, height=height),
        children=children,
    )


def model(components: Sequence[CompUiComponent]) -> CompUiModel:
    """Wraps root UI component trees for a composition."""
    return CompUiModel(components=tuple(components))


def cursor(
    id: str,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    style: CompCursorStyle = "arrow",
    color: str = "#ffffff",
    stroke: str = "#000000",
    size: float = 28.0,
    velocity_tilt: float = 0.35,
    click_frames: Sequence[float] = (),
    ripple_color: str = "#5b6cff88",
    tag: str | None = None,
    tag_bg: str = "#5b6cff",
    tag_color: str = "#ffffff",
    z: CompTrack | None = None,
    shadow: Sequence[CompShadow] = (),
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Animated cursor rig with velocity-proportional tilt, click ripples and multiplayer tag."""
    box = max(64.0, size * 4.0)
    canon = CompCanonical(
        width=box, height=box, anchor=(0.5, 0.5),
        texture=None, text=None, font=None, color=None, model=None, style=None,
        video=None, video_rate=1.0, glyphs=None, text_steps=(), tracking=None,
        rich_text=None, kinetic=None, text_mode=None,
    )
    return CompElement(
        id=id, kind="cursor", canonical=canon, visible=visible, tracks=tracks, z=z,
        pending_asset=None, filter=None, shadow=tuple(shadow), blend=None, clip=None,
        backdrop_blur=None, svg=None, children=(), overflow_clip=False, corner_radius=0.0,
        scroll_x=None, scroll_y=None, matte=None, path_follow=path_follow, vfx=tuple(vfx),
        shader=None, adjustment=None, shape=None,
        cursor=CompCursor(
            style=style, color=color, stroke=stroke, size=float(size),
            velocity_tilt=float(velocity_tilt), click_frames=tuple(float(f) for f in click_frames),
            ripple_color=ripple_color, tag=tag, tag_bg=tag_bg, tag_color=tag_color,
        ),
        particles=None, scene_3d=None, scene_3d_time_offset=0.0, shadow_catcher=False,
        z_depth_split=None, live_textures=(),
    )


def ui_layer(
    id: str,
    width: float,
    height: float,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    backdrop_blur: float | None = None,
    corner_radius: float = 0.0,
    matte: CompMatte | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Places a `CompUiComponent` whose `id` matches into the composition."""
    canon = CompCanonical(
        width=float(width), height=float(height), anchor=anchor,
        texture=None, text=None, font=None, color=None, model=None, style=None,
        video=None, video_rate=1.0, glyphs=None, text_steps=(), tracking=None,
        rich_text=None, kinetic=None, text_mode=None,
    )
    return CompElement(
        id=id, kind="ui", canonical=canon, visible=visible, tracks=tracks, z=z,
        pending_asset=None, filter=filter, shadow=tuple(shadow), blend=blend, clip=clip,
        backdrop_blur=backdrop_blur, svg=None, children=(), overflow_clip=False,
        corner_radius=float(corner_radius), scroll_x=None, scroll_y=None, matte=matte,
        path_follow=None, vfx=tuple(vfx), shader=None, adjustment=None, shape=None,
        cursor=None, particles=None, scene_3d=None, scene_3d_time_offset=0.0,
        shadow_catcher=False, z_depth_split=None, live_textures=(),
    )
