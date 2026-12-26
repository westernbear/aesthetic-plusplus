"""2D optical VFX, filters, shadows and post-processing passes."""

from aesthetic import _ir
from aesthetic._ir import (
    CompBlend,
    CompBloom,
    CompFilter,
    CompGrain,
    CompPost,
    CompShadow,
    CompTrack,
    CompVfx,
    CompVignette,
)


def bloom(threshold: float = 0.7, radius: float = 18.0, intensity: float = 0.8, tint: str | None = None) -> CompVfx:
    """Additive 2D optical bloom/glow pass on a layer."""
    return _ir.CompVfxBloom(threshold=float(threshold), radius=float(radius), intensity=float(intensity), tint=tint)


def sheen(
    progress: CompTrack,
    angle: float = 35.0,
    width: float = 0.25,
    intensity: float = 0.6,
    color: str = "#ffffff",
) -> CompVfx:
    """Diagonal specular sheen sweep across a card or layer."""
    return _ir.CompVfxSheen(
        angle=float(angle), width=float(width), progress=progress, intensity=float(intensity), color=color,
    )


def chromatic(amount: CompTrack, angle: float = 0.0, radial: bool = False) -> CompVfx:
    """RGB chromatic aberration split."""
    return _ir.CompVfxChromatic(amount=amount, angle=float(angle), radial=radial)


def refract(
    center: tuple[float, float] = (0.5, 0.5),
    radius: float = 0.45,
    strength: float = 0.35,
    ior: float = 1.45,
    chromatic: float = 0.02,
    round: float = 0.0,
) -> CompVfx:
    """Liquid-glass / magnifying-lens optical refraction and magnification."""
    return _ir.CompVfxRefract(
        center=center, radius=float(radius), strength=float(strength),
        ior=float(ior), chromatic=float(chromatic), round=float(round),
    )


def barrel(strength: float = 0.25, zoom: float = 1.0) -> CompVfx:
    """Barrel or pincushion radial distortion."""
    return _ir.CompVfxBarrel(strength=float(strength), zoom=float(zoom))


def halftone(
    cell_size: float = 8.0,
    angle: float = 45.0,
    dot_scale: float = 0.9,
    color: str | None = None,
    bg: str | None = None,
) -> CompVfx:
    """Halftone dot matrix quantization."""
    return _ir.CompVfxHalftone(
        cell_size=float(cell_size), angle=float(angle), dot_scale=float(dot_scale), color=color, bg=bg,
    )


def mosaic(tile_size: CompTrack) -> CompVfx:
    """Animated pixelate / mosaic tile quantization."""
    return _ir.CompVfxMosaic(tile_size=tile_size)


def echo(copies: int = 4, step_frames: float = 1.5, decay: float = 0.65) -> CompVfx:
    """Motion echo / afterimage trail."""
    return _ir.CompVfxEcho(copies=copies, step_frames=float(step_frames), decay=float(decay))


def filter(
    blur: CompTrack | None = None,
    brightness: CompTrack | None = None,
    saturate: CompTrack | None = None,
    contrast: CompTrack | None = None,
    grayscale: CompTrack | None = None,
    invert: CompTrack | None = None,
    hue_rotate: CompTrack | None = None,
) -> CompFilter:
    """Animated CSS-style color and blur filter tracks."""
    return CompFilter(
        blur=blur, brightness=brightness, saturate=saturate, contrast=contrast,
        grayscale=grayscale, invert=invert, hue_rotate=hue_rotate,
    )


def shadow(
    dx: float = 0.0,
    dy: float = 8.0,
    blur: float = 24.0,
    spread: float = 0.0,
    color: str = "#00000066",
    inset: bool = False,
    opacity: float = 1.0,
) -> CompShadow:
    """Outer or inset box shadow."""
    return CompShadow(
        dx=float(dx), dy=float(dy), blur=float(blur), spread=float(spread),
        color=color, inset=inset, opacity=float(opacity),
    )


def grain(amount: float = 0.04, seed: int = 1234567, variants: int = 6, blend: CompBlend | None = None) -> CompGrain:
    """Deterministic film grain overlay."""
    return CompGrain(amount=float(amount), seed=seed, variants=variants, blend=blend)


def vignette(amount: float = 0.3) -> CompVignette:
    """Radial edge darkening vignette."""
    return CompVignette(amount=float(amount))


def post(
    grain: CompGrain | None = None,
    vignette: CompVignette | None = None,
    bloom_threshold: float | None = None,
    bloom_radius: float = 20.0,
    bloom_intensity: float = 0.5,
    bloom_tint: str | None = None,
    chromatic_aberration: CompTrack | None = None,
    invert: CompTrack | None = None,
    contrast: CompTrack | None = None,
    saturation: CompTrack | None = None,
    brightness: CompTrack | None = None,
) -> CompPost:
    """Full-frame post-processing stack."""
    bl = (
        CompBloom(
            threshold=float(bloom_threshold), radius=float(bloom_radius),
            intensity=float(bloom_intensity), tint=bloom_tint,
        )
        if bloom_threshold is not None
        else None
    )
    return CompPost(
        grain=grain, vignette=vignette, bloom=bl, chromatic_aberration=chromatic_aberration,
        invert=invert, contrast=contrast, saturation=saturation, brightness=brightness,
    )
