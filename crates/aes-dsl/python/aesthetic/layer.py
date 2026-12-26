"""2D/2.5D/3D composition layers: sprites, video, kinetic text, SVG, groups, shapes, shaders, particles and 3D scenes."""

from typing import Sequence

from aesthetic import _ir
from aesthetic._ir import (
    CompAdjustment,
    CompAlphaStop,
    CompBlend,
    CompBorderBeam,
    CompCanonical,
    CompClip,
    CompEffectKind,
    CompElement,
    CompFade,
    CompFilter,
    CompFont,
    CompFontSource,
    CompGlyphs,
    CompGradient,
    CompKineticText,
    CompKineticUnit,
    CompKind,
    CompLineCap,
    CompLineJoin,
    CompLiveTexture,
    CompMatte,
    CompMatteMode,
    CompMorphPathKey,
    CompParticleShape,
    CompParticles,
    CompPathFollow,
    CompRichText,
    CompScene,
    CompShader,
    CompShaderKind,
    CompShadow,
    CompShape,
    CompSvg,
    CompSvgDash,
    CompSvgPath,
    CompTextEffect,
    CompTextMode,
    CompTextSpan,
    CompTextStep,
    CompTextStyle,
    CompTrack,
    CompTracks,
    CompVfx,
    Scene,
)


def _base_element(
    id: str,
    kind: CompKind,
    canon: CompCanonical,
    visible: tuple[int, int],
    tracks: CompTracks | None,
    z: CompTrack | None,
    filter: CompFilter | None,
    shadow: Sequence[CompShadow],
    blend: CompBlend | None,
    clip: CompClip | None,
    backdrop_blur: float | None,
    corner_radius: float,
    matte: CompMatte | None,
    path_follow: CompPathFollow | None,
    vfx: Sequence[CompVfx],
) -> CompElement:
    return CompElement(
        id=id, kind=kind, canonical=canon, visible=visible, tracks=tracks, z=z,
        pending_asset=None, filter=filter, shadow=tuple(shadow), blend=blend, clip=clip,
        backdrop_blur=backdrop_blur, svg=None, children=(), overflow_clip=False,
        corner_radius=float(corner_radius), scroll_x=None, scroll_y=None, matte=matte,
        path_follow=path_follow, vfx=tuple(vfx), shader=None, adjustment=None, shape=None,
        cursor=None, particles=None, scene_3d=None, scene_3d_time_offset=0.0,
        shadow_catcher=False, z_depth_split=None, live_textures=(),
    )


def _empty_canon(width: float, height: float, anchor: tuple[float, float]) -> CompCanonical:
    return CompCanonical(
        width=float(width), height=float(height), anchor=anchor,
        texture=None, text=None, font=None, color=None, model=None, style=None,
        video=None, video_rate=1.0, glyphs=None, text_steps=(), tracking=None,
        rich_text=None, kinetic=None, text_mode=None,
    )


# --- Clips, Mattes, Path Follow ---

def clip_inset(rect: tuple[float, float, float, float], round: float = 0.0) -> CompClip:
    """Static stage-space rounded rectangle clip `[x, y, width, height]`."""
    return _ir.CompClipInset(rect=rect, round=float(round))


def clip_anim_inset(
    x: CompTrack,
    y: CompTrack,
    w: CompTrack,
    h: CompTrack,
    round: CompTrack | None = None,
) -> CompClip:
    """Animated stage-space rounded rectangle clip."""
    return _ir.CompClipAnimInset(x=x, y=y, w=w, h=h, round=round)


def clip_circle(cx: float, cy: float, radius: CompTrack) -> CompClip:
    """Circle clip with an animated radius."""
    return _ir.CompClipCircle(cx=float(cx), cy=float(cy), radius=radius)


def clip_path(d: str, view_box: tuple[float, float, float, float] | None = None, invert: bool = False) -> CompClip:
    """Arbitrary SVG path clip mask (optionally inverted for X-ray cutouts)."""
    return _ir.CompClipPath(d=d, view_box=view_box, invert=invert)


def clip_gradient(stops: Sequence[tuple[float, float]], angle: float = 180.0) -> CompClip:
    """Soft linear alpha-fade gradient mask."""
    parsed = tuple(CompAlphaStop(offset=float(o), alpha=float(a)) for o, a in stops)
    return _ir.CompClipGradient(angle=float(angle), stops=parsed)


def matte(source: CompElement, mode: CompMatteMode = "alpha") -> CompMatte:
    """Arbitrary track matte (alpha, alpha_invert, luma, luma_invert) driven by `source`."""
    return CompMatte(mode=mode, source=source)


def path_follow(d: str, progress: CompTrack, auto_orient: bool = True, offset_rot: float = 0.0) -> CompPathFollow:
    """Moves an element along an SVG Bezier path with optional tangent auto-orientation."""
    return CompPathFollow(d=d, progress=progress, auto_orient=auto_orient, offset_rot=float(offset_rot))


# --- Typography Helpers ---

def font(
    family: str = "Inter",
    size_px: float = 48.0,
    weight: float = 500.0,
    source: CompFontSource = "bundled",
    file: str | None = None,
    fallback: str | None = None,
    fallback_weight: float | None = None,
    fallback_scale: float = 1.0,
) -> CompFont:
    """Font specification for 2D text layers."""
    return CompFont(
        family_guess=family, weight=float(weight), size_px=float(size_px), source=source,
        file=file, fallback=fallback, fallback_weight=fallback_weight, fallback_scale=float(fallback_scale),
    )


def text_effect(
    kind: CompEffectKind,
    color: str = "#000000",
    opacity: float = 1.0,
    width: float = 2.0,
    dx: float = 0.0,
    dy: float = 0.0,
    blur: float = 0.0,
) -> CompTextEffect:
    """Stroke, shadow or glow effect on text glyphs."""
    return CompTextEffect(
        kind=kind, color=color, opacity=float(opacity), width=float(width),
        dx=float(dx), dy=float(dy), blur=float(blur),
    )


def text_fade(stops: Sequence[tuple[float, float]], angle: float = 180.0) -> CompFade:
    """Linear alpha fade across text."""
    return CompFade(angle=float(angle), stops=tuple(CompAlphaStop(offset=float(o), alpha=float(a)) for o, a in stops))


def text_style(
    fill: CompGradient | None = None,
    fade: CompFade | None = None,
    effects: Sequence[CompTextEffect] = (),
    tracking_em: float = 0.0,
    shear_deg: float = 0.0,
    dx: float = 0.0,
    dy: float = 0.0,
) -> CompTextStyle:
    """Rich visual styling for a text element."""
    return CompTextStyle(
        fill=fill, fade=fade, effects=tuple(effects), tracking_em=float(tracking_em),
        shear_deg=float(shear_deg), dx=float(dx), dy=float(dy),
    )


def text_step(t: float, text: str) -> CompTextStep:
    """Text replacement step at frame `t`."""
    return CompTextStep(t=float(t), text=text)


def glyphs(x: Sequence[float], delays: Sequence[float], ramp: float = 4.0) -> CompGlyphs:
    """Per-column glyph reveal timing."""
    return CompGlyphs(x=tuple(float(v) for v in x), delays=tuple(float(d) for d in delays), ramp=float(ramp))


def span(
    text: str,
    font_family: str | None = None,
    weight: float | None = None,
    size_px: float | None = None,
    color: str | None = None,
    highlight_color: str | None = None,
    highlight_progress: CompTrack | None = None,
    pill_bg: str | None = None,
    pill_radius: float = 6.0,
    inline_width: CompTrack | None = None,
    inline_height: float = 0.0,
    inline_color: str | None = None,
    inline_image: str | None = None,
) -> CompTextSpan:
    """One styled inline span or reflowing inline pill/badge inside rich text."""
    return CompTextSpan(
        text=text, font_family=font_family, weight=weight, size_px=size_px, color=color,
        highlight_color=highlight_color, highlight_progress=highlight_progress,
        pill_bg=pill_bg, pill_radius=float(pill_radius), inline_width=inline_width,
        inline_height=float(inline_height), inline_color=inline_color, inline_image=inline_image,
    )


def kinetic(
    unit: CompKineticUnit = "word",
    start_frame: float = 0.0,
    stagger_frames: float = 3.0,
    duration_frames: float = 12.0,
    ease: tuple[float, float, float, float] | None = (0.22, 1.0, 0.36, 1.0),
    from_opacity: float = 0.0,
    from_x: float = 0.0,
    from_y: float = 24.0,
    from_scale: float = 1.0,
    from_rot: float = 0.0,
    from_blur: float = 0.0,
    from_color: str | None = None,
    to_color: str | None = None,
) -> CompKineticText:
    """Per-character, per-word or per-line independent kinetic typography animation."""
    return CompKineticText(
        unit=unit, start_frame=float(start_frame), stagger_frames=float(stagger_frames),
        duration_frames=float(duration_frames), ease=ease, from_opacity=float(from_opacity),
        from_x=float(from_x), from_y=float(from_y), from_scale=float(from_scale),
        from_rot=float(from_rot), from_blur=float(from_blur), from_color=from_color, to_color=to_color,
    )


def typewriter_mode(
    start_frame: float = 0.0,
    cps: float = 24.0,
    caret: bool = True,
    caret_color: str = "#5b6cff",
    placeholder: str | None = None,
) -> CompTextMode:
    """Caret-synced typewriter reveal with optional placeholder linear wipe."""
    return _ir.CompTypewriter(
        start_frame=float(start_frame), cps=float(cps), caret=caret,
        caret_color=caret_color, placeholder=placeholder,
    )


def scramble_mode(
    start_frame: float = 0.0,
    duration_frames: float = 24.0,
    charset: str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789#@$%&*",
    seed: int = 1,
) -> CompTextMode:
    """Glyph scramble decoder text mode."""
    return _ir.CompScramble(
        start_frame=float(start_frame), duration_frames=float(duration_frames), charset=charset, seed=seed,
    )


def counter_mode(
    start_frame: float,
    duration_frames: float,
    start_val: float,
    end_val: float,
    decimals: int = 0,
    prefix: str = "",
    suffix: str = "",
    comma: bool = False,
    odometer: bool = False,
    ease: tuple[float, float, float, float] | None = (0.22, 1.0, 0.36, 1.0),
) -> CompTextMode:
    """Animated numeric counter or rolling odometer."""
    return _ir.CompCounter(
        start_frame=float(start_frame), duration_frames=float(duration_frames),
        from_val=float(start_val), to_val=float(end_val), decimals=decimals,
        prefix=prefix, suffix=suffix, comma=comma, odometer=odometer, ease=ease,
    )


def path_text_mode(
    d: str,
    view_box: tuple[float, float, float, float] = (0.0, 0.0, 400.0, 200.0),
    offset: CompTrack | None = None,
) -> CompTextMode:
    """Places glyphs along a curved SVG Bezier path."""
    return _ir.CompPathText(d=d, view_box=view_box, offset=offset)


def slot_wheel_mode(
    items: Sequence[str],
    active_index: CompTrack,
    item_height: float = 64.0,
    accent_color: str | None = None,
) -> CompTextMode:
    """Vertical cylindrical drumroll / slot wheel text reel."""
    return _ir.CompSlotWheel(
        items=tuple(items), active_index=active_index, item_height=float(item_height), accent_color=accent_color,
    )


# --- Layer Builders ---

def sprite(
    id: str,
    texture: str,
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
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Image sprite layer."""
    canon = _empty_canon(width, height, anchor).replace(texture=texture)
    return _base_element(
        id, "sprite", canon, visible, tracks, z, filter, shadow, blend, clip, backdrop_blur, corner_radius, matte, path_follow, vfx,
    )


def video(
    id: str,
    path: str,
    width: float,
    height: float,
    poster: str | None = None,
    rate: float = 1.0,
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
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Video clip layer (including alpha WebM/MOV)."""
    canon = _empty_canon(width, height, anchor).replace(texture=poster or path, video=path, video_rate=float(rate))
    return _base_element(
        id, "sprite", canon, visible, tracks, z, filter, shadow, blend, clip, backdrop_blur, corner_radius, matte, path_follow, vfx,
    )


def text(
    id: str,
    content: str,
    width: float,
    height: float,
    font_spec: CompFont | None = None,
    color: str = "#ffffff",
    style: CompTextStyle | None = None,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    text_steps: Sequence[CompTextStep] = (),
    tracking: CompTrack | None = None,
    glyph_reveal: CompGlyphs | None = None,
    kinetic_anim: CompKineticText | None = None,
    mode: CompTextMode | None = None,
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    backdrop_blur: float | None = None,
    matte: CompMatte | None = None,
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """2D typography layer with optional kinetic per-unit animation or special text mode."""
    f = font_spec if font_spec is not None else font()
    canon = _empty_canon(width, height, anchor).replace(
        text=content, font=f, color=color, style=style, glyphs=glyph_reveal,
        text_steps=tuple(text_steps), tracking=tracking, kinetic=kinetic_anim, text_mode=mode,
    )
    return _base_element(
        id, "text", canon, visible, tracks, z, filter, shadow, blend, clip, backdrop_blur, 0.0, matte, path_follow, vfx,
    )


def rich_text(
    id: str,
    spans: Sequence[CompTextSpan],
    width: float,
    height: float,
    font_spec: CompFont | None = None,
    color: str = "#ffffff",
    line_height: float = 1.25,
    align: str = "left",
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    kinetic_anim: CompKineticText | None = None,
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    matte: CompMatte | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Inline multi-font, multi-color, highlighter and inline-badge reflowing text layer."""
    f = font_spec if font_spec is not None else font()
    rt = CompRichText(spans=tuple(spans), line_height=float(line_height), align=align)
    canon = _empty_canon(width, height, anchor).replace(
        text="", font=f, color=color, rich_text=rt, kinetic=kinetic_anim,
    )
    return _base_element(
        id, "text", canon, visible, tracks, z, filter, shadow, blend, clip, None, 0.0, matte, None, vfx,
    )


def svg_dash(
    length: float = 0.0,
    gap: float | None = None,
    pattern: Sequence[float] | None = None,
    offset: CompTrack | None = None,
) -> CompSvgDash:
    """Animated SVG stroke dash / trim-path specification."""
    pat = tuple(float(v) for v in pattern) if pattern is not None else None
    return CompSvgDash(len=float(length), gap=gap, pattern=pat, offset=offset)


def morph_key(t: float, d: str, ease: tuple[float, float, float, float] | None = None) -> CompMorphPathKey:
    """SVG path morphing keyframe at frame `t`."""
    return CompMorphPathKey(t=float(t), d=d, ease=ease)


def svg_path(
    d: str,
    stroke: str | None = None,
    stroke_gradient: CompGradient | None = None,
    stroke_width: float = 2.0,
    line_cap: CompLineCap = "round",
    line_join: CompLineJoin = "round",
    fill: str | None = None,
    fill_gradient: CompGradient | None = None,
    opacity: float = 1.0,
    dash: CompSvgDash | None = None,
    morph_keys: Sequence[CompMorphPathKey] = (),
    taper_start: float = 0.0,
    taper_end: float = 0.0,
) -> CompSvgPath:
    """One vector path with optional morphing, trim-path dash, gradient stroke and tapered ends."""
    return CompSvgPath(
        d=d, stroke=stroke, stroke_gradient=stroke_gradient, stroke_width=float(stroke_width),
        line_cap=line_cap, line_join=line_join, fill=fill, fill_gradient=fill_gradient,
        opacity=float(opacity), dash=dash, morph_keys=tuple(morph_keys),
        taper_start=float(taper_start), taper_end=float(taper_end),
    )


def svg(
    id: str,
    view_box: tuple[float, float, float, float],
    paths: Sequence[CompSvgPath],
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
    matte: CompMatte | None = None,
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Vector SVG layer with trim-path, morphing, gradient and tapered stroke support."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "svg", canon, visible, tracks, z, filter, shadow, blend, clip, None, 0.0, matte, path_follow, vfx,
    ).replace(svg=CompSvg(view_box=view_box, paths=tuple(paths)))


def group(
    id: str,
    children: Sequence[CompElement],
    width: float = 1920.0,
    height: float = 1080.0,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    overflow_clip: bool = False,
    corner_radius: float = 0.0,
    scroll_x: CompTrack | None = None,
    scroll_y: CompTrack | None = None,
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    backdrop_blur: float | None = None,
    matte: CompMatte | None = None,
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Hierarchical 2D group / precomp with parent-child transform inheritance and optional clipping."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "group", canon, visible, tracks, z, filter, shadow, blend, clip, backdrop_blur, corner_radius, matte, path_follow, vfx,
    ).replace(children=tuple(children), overflow_clip=overflow_clip, scroll_x=scroll_x, scroll_y=scroll_y)


def viewport(
    id: str,
    width: float,
    height: float,
    children: Sequence[CompElement],
    corner_radius: float = 16.0,
    scroll_x: CompTrack | None = None,
    scroll_y: CompTrack | None = None,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    shadow: Sequence[CompShadow] = (),
    backdrop_blur: float | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Scrollable `overflow: hidden` rounded clipping viewport container."""
    return group(
        id=id, children=children, width=width, height=height, visible=visible, tracks=tracks,
        anchor=anchor, z=z, overflow_clip=True, corner_radius=corner_radius,
        scroll_x=scroll_x, scroll_y=scroll_y, shadow=shadow, backdrop_blur=backdrop_blur, vfx=vfx,
    )


def border_beam(
    width: float = 2.0,
    length: float = 0.28,
    speed: float = 0.02,
    progress: CompTrack | None = None,
    colors: Sequence[str] = ("#ff6b6b", "#ffb86c", "#ffffff"),
    glow: float = 8.0,
) -> CompBorderBeam:
    """Animated luminous gradient beam travelling around a rounded container border."""
    return CompBorderBeam(
        width=float(width), length=float(length), speed=float(speed),
        progress=progress, colors=tuple(colors), glow=float(glow),
    )


def shape(
    id: str,
    width: float,
    height: float,
    fill: str | None = "#ffffff",
    fill_gradient: CompGradient | None = None,
    stroke: str | None = None,
    stroke_gradient: CompGradient | None = None,
    stroke_width: float = 0.0,
    corner_radius: float = 0.0,
    anim_width: CompTrack | None = None,
    anim_height: CompTrack | None = None,
    anim_radius: CompTrack | None = None,
    beam: CompBorderBeam | None = None,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    backdrop_blur: float | None = None,
    matte: CompMatte | None = None,
    path_follow: CompPathFollow | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Morphing rounded-rect / pill / orb container with gradient fill, specular stroke and border beam."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "shape", canon, visible, tracks, z, filter, shadow, blend, clip, backdrop_blur, corner_radius, matte, path_follow, vfx,
    ).replace(
        shape=CompShape(
            width=anim_width, height=anim_height, corner_radius=anim_radius,
            fill=fill, fill_gradient=fill_gradient, stroke=stroke, stroke_gradient=stroke_gradient,
            stroke_width=float(stroke_width), border_beam=beam,
        ),
    )


def shader(
    id: str,
    shader_kind: CompShaderKind,
    width: float,
    height: float,
    colors: Sequence[str] = ("#0b1021", "#5b6cff", "#ff6bd6"),
    scale: float = 1.0,
    speed: float = 1.0,
    seed: int = 1,
    time: CompTrack | None = None,
    params: tuple[float, float, float, float] = (1.0, 0.5, 0.0, 0.0),
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    corner_radius: float = 0.0,
    matte: CompMatte | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Procedural 2D shader layer (aurora, swirl, noise, dot_grid, crosshair_grid, checkerboard, radial_glow, liquid_wave)."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "shader", canon, visible, tracks, z, None, (), blend, clip, None, corner_radius, matte, None, vfx,
    ).replace(
        shader=CompShader(
            shader_kind=shader_kind, colors=tuple(colors), scale=float(scale),
            speed=float(speed), seed=seed, time=time, params=params,
        ),
    )


def adjustment(
    id: str,
    width: float,
    height: float,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    blur: CompTrack | None = None,
    brightness: CompTrack | None = None,
    saturate: CompTrack | None = None,
    contrast: CompTrack | None = None,
    invert: CompTrack | None = None,
    grayscale: CompTrack | None = None,
    hue_rotate: CompTrack | None = None,
    tint: str | None = None,
    tint_amount: CompTrack | None = None,
    chromatic_aberration: CompTrack | None = None,
    corner_radius: float = 0.0,
    clip: CompClip | None = None,
    matte: CompMatte | None = None,
) -> CompElement:
    """Regional adjustment layer modifying all pixels drawn beneath its shape/mask."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "adjustment", canon, visible, tracks, z, None, (), None, clip, None, corner_radius, matte, None, (),
    ).replace(
        adjustment=CompAdjustment(
            blur=blur, brightness=brightness, saturate=saturate, contrast=contrast,
            invert=invert, grayscale=grayscale, hue_rotate=hue_rotate, tint=tint,
            tint_amount=tint_amount, chromatic_aberration=chromatic_aberration,
        ),
    )


def particles(
    id: str,
    width: float,
    height: float,
    shape_kind: CompParticleShape = "bokeh",
    count: int = 80,
    seed: int = 1,
    emitter_box: tuple[float, float, float, float] = (0.0, 0.0, 1.0, 1.0),
    velocity: tuple[float, float] = (0.0, -40.0),
    spread: float = 35.0,
    gravity: tuple[float, float] = (0.0, 0.0),
    drag: float = 0.02,
    turbulence: float = 12.0,
    size: tuple[float, float] = (4.0, 16.0),
    opacity: tuple[float, float] = (0.25, 0.9),
    lifetime: tuple[float, float] = (30.0, 90.0),
    colors: Sequence[str] = ("#ff9e44", "#ffd166", "#ffffff"),
    blur: float = 0.0,
    attractor_svg: CompSvg | None = None,
    attract_progress: CompTrack | None = None,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    blend: CompBlend | None = "add",
    clip: CompClip | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Deterministic seeded 2D particle emitter with optional SVG silhouette target attractor."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "particles", canon, visible, tracks, z, None, (), blend, clip, None, 0.0, None, None, vfx,
    ).replace(
        particles=CompParticles(
            shape=shape_kind, count=count, seed=seed, emitter_box=emitter_box,
            velocity=velocity, spread=float(spread), gravity=gravity, drag=float(drag),
            turbulence=float(turbulence), size=size, opacity=opacity, lifetime=lifetime,
            colors=tuple(colors), blur=float(blur), attractor_svg=attractor_svg,
            attract_progress=attract_progress,
        ),
    )


def model(
    id: str,
    path: str,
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
    matte: CompMatte | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Single GLB 3D element (Keepframe v1/v2 compatible)."""
    canon = _empty_canon(width, height, anchor).replace(model=path)
    return _base_element(
        id, "model", canon, visible, tracks, z, filter, shadow, blend, clip, None, 0.0, matte, None, vfx,
    )


def live_texture(
    key: str,
    comp: CompScene | None = None,
    video: str | None = None,
    rate: float = 1.0,
) -> CompLiveTexture:
    """Binds a dynamic 2D composition or video clip to a 3D `ImageKey` texture."""
    return CompLiveTexture(key=key, comp=comp, video=video, video_rate=float(rate))


def scene3d(
    id: str,
    scene: Scene,
    width: float,
    height: float,
    visible: tuple[int, int] = (0, 89),
    tracks: CompTracks | None = None,
    anchor: tuple[float, float] = (0.5, 0.5),
    z: CompTrack | None = None,
    time_offset: float = 0.0,
    shadow_catcher: bool = False,
    z_depth_split: float | None = None,
    live_textures: Sequence[CompLiveTexture] = (),
    filter: CompFilter | None = None,
    shadow: Sequence[CompShadow] = (),
    blend: CompBlend | None = None,
    clip: CompClip | None = None,
    matte: CompMatte | None = None,
    vfx: Sequence[CompVfx] = (),
) -> CompElement:
    """Full OpenPBR path-traced `ae.scene(...)` embedded as a 1st-class 2D composition layer."""
    canon = _empty_canon(width, height, anchor)
    return _base_element(
        id, "model", canon, visible, tracks, z, filter, shadow, blend, clip, None, 0.0, matte, None, vfx,
    ).replace(
        scene_3d=scene, scene_3d_time_offset=float(time_offset), shadow_catcher=shadow_catcher,
        z_depth_split=z_depth_split, live_textures=tuple(live_textures),
    )
