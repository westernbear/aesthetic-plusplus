"""Colors from sRGB hex codes ("#e8e2d6")."""

from aesthetic._ir import DisplayRgb, Rgb

# Linear Rec.709 (sRGB primaries, D65) to ACEScg (AP1, D60), Bradford adaptation.
_TO_AP1 = (
    (0.613097, 0.339523, 0.047380),
    (0.070194, 0.916354, 0.013452),
    (0.020616, 0.109570, 0.869814),
)


def _hex(code: str) -> tuple[float, float, float]:
    h = code[1:] if code.startswith("#") else code
    if len(h) != 6 or not all(c in "0123456789abcdefABCDEF" for c in h):
        raise ValueError("expected #rrggbb, got " + code)
    return (int(h[0:2], 16) / 255, int(h[2:4], 16) / 255, int(h[4:6], 16) / 255)


def display(code: str) -> DisplayRgb:
    return DisplayRgb(_hex(code))


def linear(code: str) -> Rgb:
    c = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in _hex(code)]
    r, g, b = (row[0] * c[0] + row[1] * c[1] + row[2] * c[2] for row in _TO_AP1)
    return Rgb((r, g, b))
