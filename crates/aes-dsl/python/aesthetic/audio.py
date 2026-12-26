"""Audio tracks, SFX and voice-over clips muxed into the final video by ffmpeg."""

from aesthetic._ir import CompAudioClip


def track(
    id: str,
    path: str,
    start: float = 0.0,
    trim_start: float = 0.0,
    trim_end: float | None = None,
    volume: float = 1.0,
    fade_in: float = 0.0,
    fade_out: float = 0.0,
    loop: bool = False,
) -> CompAudioClip:
    """Background music or bed track on the composition timeline (times in seconds)."""
    return CompAudioClip(
        id=id, kind="track", path=path, start=float(start), trim_start=float(trim_start),
        trim_end=trim_end, volume=float(volume), fade_in=float(fade_in), fade_out=float(fade_out),
        loop_audio=loop,
    )


def sfx(
    id: str,
    path: str,
    at: float = 0.0,
    volume: float = 1.0,
    trim_start: float = 0.0,
    trim_end: float | None = None,
) -> CompAudioClip:
    """One-shot sound effect placed at `at` seconds."""
    return CompAudioClip(
        id=id, kind="sfx", path=path, start=float(at), trim_start=float(trim_start),
        trim_end=trim_end, volume=float(volume), fade_in=0.0, fade_out=0.0, loop_audio=False,
    )


def vo(
    id: str,
    path: str,
    start: float = 0.0,
    volume: float = 1.0,
    trim_start: float = 0.0,
    trim_end: float | None = None,
    fade_in: float = 0.0,
    fade_out: float = 0.0,
) -> CompAudioClip:
    """Voice-over / narration clip placed at `start` seconds."""
    return CompAudioClip(
        id=id, kind="vo", path=path, start=float(start), trim_start=float(trim_start),
        trim_end=trim_end, volume=float(volume), fade_in=float(fade_in), fade_out=float(fade_out),
        loop_audio=False,
    )
