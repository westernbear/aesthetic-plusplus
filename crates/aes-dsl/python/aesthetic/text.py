"""Screen text. Animate it with ae.motion.reveal or ae.motion.fade."""

from aesthetic._ir import Slot, TextAlign, TextOverlay
from aesthetic.color import display

# Registry font for screen and 3D text.
FONT = "Pretendard"


def overlay(
    id: str,
    text: str,
    slot: Slot = "bottom_left",
    size: float = 0.05,
    font: str = FONT,
    weight: int = 600,
    tracking: float = 0.0,
    line_height: float = 1.3,
    color: str = "#ffffff",
    max_width: float = 0.6,
    align: TextAlign = "start",
) -> TextOverlay:
    return TextOverlay(
        id=id, text=text, font=font, weight=weight, size=size, tracking=tracking,
        line_height=line_height, color=display(color), slot=slot, max_width=max_width, align=align,
    )
