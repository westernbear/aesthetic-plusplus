"""Writes the scenes of this folder and draws them in Chromium through Keepframe's own page: the
pictures and boxes `aes-comp` is compared with. See README.md for how to run it."""
import json, shutil, subprocess, sys, tempfile
from pathlib import Path
import numpy as np
from PIL import Image
from playwright.sync_api import BrowserType
from keepframe.compose.composer import compose
from keepframe.fonts.registry import FontRegistry
from keepframe.ir.schema import Scene, dump
from keepframe.render.renderer import render

# Hinting moves the labels of `ui` elements, and how far depends on the machine's font settings.
launch = BrowserType.launch
BrowserType.launch = lambda self, args=(), **more: launch(self, args=[*args, "--font-render-hinting=none"], **more)

HERE = Path(__file__).resolve().parent
W, H, FPS, LAST = 320, 180, 30, 29
OUT, IN_OUT, BACK = [0.33, 1, 0.68, 1], [0.65, 0, 0.35, 1], [0.34, 1.56, 0.64, 1]


def track(v):
    """A number, or keys as (frame, value[, ease])."""
    keys = v if isinstance(v, list) else [(0, v)]
    return {"keys": [dict(zip(("t", "v", "ease"), k)) for k in keys]}


def el(id, w, h, kind="sprite", visible=(0, LAST), z=0, anchor=(0.5, 0.5), tracks=None, **canonical):
    return {"id": id, "kind": kind, "visible": visible, "z": track(z),
            "tracks": {k: track(v) for k, v in (tracks or {}).items()},
            "canonical": {"width": w, "height": h, "anchor": anchor, **canonical}}


def text(id, s, x, y, w, h, family="Josefin Slab", weight=400, size=28, color="#000000", font=None, **style):
    fg = {"family_guess": family, "weight": weight, "size_px": size,
          "source": "uploaded" if family.startswith("Noto") else "bundled", **(font or {})}
    glyphs = style.pop("glyphs", None)
    return el(id, w, h, "text", anchor=(0, 0), tracks={"x": x, "y": y}, text=s, color=color, font=fg,
              style=style, **({"glyphs": glyphs} if glyphs else {}))


def scene(id, elements=(), background="#ffffff", **more):
    bg = {"kind": "color", "value": background} if isinstance(background, str) else background
    return {"schema": "keepframe.scene/1", "id": id, "size": [W, H], "fps": FPS, "frames": LAST + 1,
            "background": bg, "elements": list(elements), **more}


def stops(*s):
    return [{"offset": o, "color": c} for o, c in s]


# ---- Assets ------------------------------------------------------------------------------

def patches(w, h):
    """Four colors that tell the corners apart, a dark diagonal, and see-through round corners."""
    y, x = np.mgrid[0:h, 0:w] + 0.5
    rgb = np.where((x < w / 2)[..., None], np.where((y < h / 2)[..., None], (230, 60, 60), (60, 90, 220)),
                   np.where((y < h / 2)[..., None], (250, 200, 40), (40, 170, 110)))
    rgb = np.where((np.abs(x / w - y / h) < 0.08)[..., None], (20, 20, 30), rgb)
    r = min(w, h) / 4
    d = np.hypot(np.maximum(np.abs(x - w / 2) - w / 2 + r, 0), np.maximum(np.abs(y - h / 2) - h / 2 + r, 0))
    return np.dstack([rgb, np.clip(r - d + 0.5, 0, 1) * 255]).round().astype(np.uint8)


def bars(w, h, n, clip):
    """Frame n shows n of eight bars lit, so each frame is told from the one beside it. A clip is
    see-through between its bars, and shares no color with the background."""
    f = np.zeros((h, w, 4), np.uint8)
    f[..., :3], f[..., 3] = (30, 40, 70), 0 if clip else 255
    lit, unlit = ((230, 60, 60), (250, 250, 250)) if clip else ((240, 180, 60), (90, 100, 130))
    for i in range(8):
        x0, x1 = round(w * (i + 0.15) / 8), round(w * (i + 0.85) / 8)
        f[h // 6: h - h // 6, x0:x1] = (*(lit if i < n else unlit), 255)
    return f


def webm(path, w, h, clip):
    raw = b"".join(bars(w, h, n, clip).tobytes() for n in range(1, 9))
    subprocess.run(["ffmpeg", "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{w}x{h}", "-r", str(FPS),
                    "-i", "-", "-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p" if clip else "yuv420p", "-b:v", "0",
                    "-crf", "20", "-fflags", "+bitexact", "-flags:v", "+bitexact", str(path)], input=raw, check=True)


def assets(d):
    (d / "assets").mkdir(parents=True)
    save = lambda name, a: Image.fromarray(a).save(d / "assets" / name, optimize=True)
    match d.name:
        case "bg_image":
            save("plate.png", patches(160, 90)[..., :3])
        case "sprites" | "tilt" | "odd_sizes":
            save("patch.png", patches(48, 32))
            if d.name == "sprites":
                save("large.png", patches(480, 320))
        case "video":
            webm(d / "assets/bg.webm", W, H, False)
            webm(d / "assets/clip.webm", 96, 48, True)
            save("poster.png", bars(96, 48, 0, True))
        case "model":
            shutil.copy(HERE.parent / "meshes/quads.glb", d / "assets")


# ---- Scenes ------------------------------------------------------------------------------

LINEAR = {"kind": "linear", "angle": 100, "stops": stops((0.1, "#20e0ff"), (0.6, "#ffffff"), (0.9, "#ff40c0"))}
RADIAL = {"kind": "radial", "center": [0.3, 0.6], "radius": 0.7, "stops": stops((0, "#ffffff"), (1, "#3050ff"))}
DOWN = {"kind": "linear", "angle": 180, "stops": stops((0, "#ffffff"), (1, "#ffb000"))}
ODD = {"family_guess": "Josefin Slab", "weight": 600, "size_px": 28, "source": "bundled"}
patch, large = {"texture": "assets/patch.png"}, {"texture": "assets/large.png"}
HANGUL = {"fallback": "Noto Sans KR Subset", "fallback_weight": 700, "fallback_scale": 1.08}
STROKE = {"kind": "stroke", "color": "#ff3000", "width": 2}
SHADOW = {"kind": "shadow", "color": "#000000", "opacity": 0.7, "dx": 4, "dy": 5, "blur": 6}
GLOW = {"kind": "glow", "color": "#40c0ff", "opacity": 0.9, "blur": 10}
light = {"color": "#f0f0f0", "weight": 700, "size": 32}

SCENES = {
    "bg_linear": ([0], scene("bg_linear", background={"kind": "gradient", "gradient": LINEAR})),
    "bg_radial": ([0], scene("bg_radial", background={"kind": "gradient", "gradient": RADIAL})),
    "bg_keys": ([0, 7, 15, 29], scene("bg_keys", background={"kind": "gradient", "gradient_keys": [
        {"t": 4, "gradient": {"kind": "linear", "angle": 20, "stops": stops((0, "#102040"), (1, "#f04060"))}},
        {"t": 20, "gradient": {"kind": "linear", "angle": 200, "stops": stops((0.2, "#40c080"), (0.8, "#ffffff"))}}]})),
    "bg_image": ([0], scene("bg_image", background={"kind": "image", "value": "assets/plate.png"})),
    "sprites": ([0, 6, 15, 24, 29], scene("sprites", [
        el("move", 48, 32, tracks={"x": [(0, 40, OUT), (20, 120)], "y": [(0, 26, BACK), (24, 40)]}, **patch),
        el("spin", 48, 32, tracks={"x": 180, "y": 34, "rot": [(0, 0, IN_OUT), (29, 200)]}, **patch),
        el("skew", 48, 32, tracks={"x": 260, "y": 30, "skx": [(0, -30), (29, 30)], "rot": 10}, **patch),
        el("grow", 48, 32, anchor=(0, 0), tracks={"x": 12, "y": 66, "sx": [(0, 0.4), (29, 2)], "sy": [(0, 1), (29, 1.5)]}, **patch),
        el("shrink", 90, 60, tracks={"x": 180, "y": 90, "sx": [(0, 1), (29, 0.4)], "sy": [(0, 1), (29, 0.4)]}, **large),
        el("fade", 48, 32, visible=(3, 26), tracks={"x": 270, "y": 80, "opacity": [(3, 0), (15, 0.8), (26, 0.1)]}, **patch),
        el("reveal", 80, 40, tracks={"x": 60, "y": 150, "rot": -8, "reveal": [(0, 0), (24, 1)]}, **patch),
        el("under", 60, 40, z=[(0, 1), (15, 3)], tracks={"x": 200, "y": 150}, **patch),
        el("over", 60, 40, z=2, tracks={"x": 225, "y": 158, "rot": 90}, **patch),
        el("flip", 48, 32, tracks={"x": 290, "y": 150, "sx": -1, "opacity": 0.5}, **patch),
    ], "#e8e4da")),
    "tilt": ([0, 10, 29], scene("tilt", [
        el("left", 110, 80, tracks={"x": 80, "y": 90, "ry": [(0, 0), (29, 60)]}, **patch),
        el("right", 110, 80, tracks={"x": 240, "y": 90, "rx": [(0, -50), (29, 40)], "ry": 25, "rot": 15,
                                     "reveal": [(0, 0.5), (29, 1)]}, **patch),
    ], "#203040")),
    # Half of an odd size is no whole pixel, and Chromium rounds where a box starts.
    "odd_sizes": ([0, 29], scene("odd_sizes", [
        el("still", 49, 33, tracks={"x": 40, "y": 30}, **patch),
        el("part", 48.3, 32.6, tracks={"x": 110, "y": 30}, **patch),
        el("grow", 49, 33, tracks={"x": 180, "y": 30, "sx": [(0, 0.7), (29, 1.3)], "sy": [(0, 0.7), (29, 1.3)]}, **patch),
        el("spin", 49, 33, tracks={"x": 260, "y": 34, "rot": [(0, 10), (29, 70)]}, **patch),
        el("corner", 49, 33, anchor=(0.25, 0.9), tracks={"x": 40.4, "y": 100.2}, **patch),
        el("tilt", 71, 45, tracks={"x": 130, "y": 90, "ry": [(0, 20), (29, 50)]}, **patch),
        el("text", 121, 35, "text", tracks={"x": 240, "y": 90}, text="Odd box", color="#000000", font=ODD, style={}),
        el("turned", 121, 35, "text", tracks={"x": 80, "y": 145, "rot": [(0, 5), (29, -10)]}, text="Odd turn", color="#000000", font=ODD, style={}),
        el("grown", 121, 35, "text", tracks={"x": 230, "y": 145, "sx": 1.2, "sy": 1.2}, text="Odd size", color="#000000", font=ODD, style={}),
    ])),
    "text_latin": ([0], scene("text_latin", [
        text("thin", "Thin quick fox", 8, 4, 200, 34, weight=100),
        text("regular", "AVATAR Toffee", 8, 36, 220, 34, dx=2),
        text("bold", "Bold 0123", 180, 4, 136, 34, weight=700),
        text("wide", "TRACKED", 8, 68, 200, 32, size=24, weight=600, tracking_em=0.12),
        text("tight", "tightly set", 200, 68, 116, 32, size=26, tracking_em=-0.05, dy=1.4),
        text("lines", "Two lines\nof body gy", 8, 100, 140, 76, size=30, weight=500),
        text("slant", "Slanted", 160, 104, 150, 36, size=32, weight=700, shear_deg=12, dx=4),
        text("cut", "Cut by its box", 160, 144, 90, 24, size=26),
    ])),
    "text_turned": ([0, 29], scene("text_turned", [
        el("turned", 160, 40, "text", tracks={"x": 160, "y": 90, "rot": [(0, -12), (29, 20)]}, text="Turned",
           color="#000000", font={"family_guess": "Josefin Slab", "weight": 700, "size_px": 44, "source": "bundled"}),
    ])),
    "text_hangul": ([0], scene("text_hangul", [
        text("upload", "가나다 한글 Aa", 8, 8, 300, 50, family="Noto Sans KR Subset", weight=700, size=36),
        text("mixed", "Hello 한글 OK", 8, 66, 300, 44, size=32, font=HANGUL),
        text("spaced", "슬림 case", 8, 120, 300, 44, size=32, font=HANGUL, tracking_em=0.06),
    ])),
    "text_effects": ([0, 6, 12, 29], scene("text_effects", [
        text("stroke", "Stroke", 10, 4, 140, 40, **light, effects=[STROKE], dx=4),
        text("shadow", "Shadow", 165, 4, 140, 40, **light, effects=[SHADOW], dx=4),
        text("glow", "Glow", 10, 50, 100, 40, **light, effects=[GLOW, {**STROKE, "color": "#102080", "width": 1.5}], dx=6),
        text("linear", "Gradient", 125, 50, 180, 40, **light, fill=LINEAR, dx=4),
        text("radial", "Radial", 10, 96, 130, 40, **light, fill=RADIAL, shear_deg=10, dx=4),
        text("fade", "Fading out", 145, 96, 170, 40, **light, fill=DOWN, effects=[SHADOW], dx=4,
             fade={"angle": 90, "stops": [{"offset": 0.2, "alpha": 1}, {"offset": 1, "alpha": 0.2}]}),
        text("glyphs", "One by one", 10, 138, 190, 38, **light, dx=4,
             glyphs={"x": [0.06, 0.15, 0.24, 0.4, 0.5, 0.63, 0.72, 0.82], "delays": [0, 2, 4, 6, 8, 10, 12, 14], "ramp": 4}),
    ], "#5a6a7a")),
    "video": ([0, 2, 5, 9, 29], scene("video", [
        el("same", 96, 48, tracks={"x": 70, "y": 50}, texture="assets/poster.png", video="assets/clip.webm"),
        el("half", 96, 48, tracks={"x": 200, "y": 60, "rot": 12}, texture="assets/poster.png", video="assets/clip.webm",
           video_rate=0.5),
        el("late", 96, 48, visible=(3, 20), tracks={"x": 160, "y": 130}, texture="assets/poster.png",
           video="assets/clip.webm", video_rate=2),
    ], {"kind": "video", "value": "assets/bg.webm", "video_rate": 0.5})),
    "ui": ([0, 10, 20], scene("ui", [
        el("card", 200, 120, "ui", tracks={"x": 130, "y": 85}),
        # Never shown: it has the page embed the font that `main` sets the card in.
        text("font", "OrdersReadytohipSnd ", 0, 0, 300, 30) | {"visible": [0, 0], "tracks": {"opacity": track(0)}},
    ], "#d0d8e0", ui={"schema": "keepframe.ui/1", "components": [
        {"id": "card", "kind": "card", "bbox": [0, 0, 200, 120], "props": {"background": "#ffffff", "radius": 14}, "children": [
            {"id": "bar", "kind": "nav", "bbox": [10, 10, 190, 34], "props": {"background": "#304060", "radius": 6, "color": "#ffffff"},
             "text": "Orders"},
            {"id": "note", "kind": "generic", "bbox": [20, 40, 180, 66], "props": {"font_size": 21}, "text": "Ready to ship",
             "states": [{"frames": [16, 29], "state": {"text": "Shipped", "color": "#208040"}}]},
            {"id": "go", "kind": "button", "bbox": [20, 70, 120, 104], "props": {"background": "#2060f0", "radius": 17, "color": "#ffffff"}, "text": "Send",
             "states": [{"frames": [8, 15], "state": {"background": "#f06020"}}, {"frames": [16, 29], "state": {"hidden": True}}]},
            {"id": "dot", "kind": "generic", "bbox": [150, 60, 230, 140], "props": {"background": "#40c08080", "radius": 40}}]}]})),
    "model": ([0, 15, 29], scene("model", [
        el("quads", 240, 160, "3d", tracks={"x": 160, "y": 90, "ry": [(0, -20), (29, 50)], "rx": 15}, model="assets/quads.glb"),
    ], "#808890")),
}


def main(names):
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        shutil.copytree(HERE / "uploads", project / "fonts")
        fonts = FontRegistry.for_project(project)
        for name in names or SCENES:
            frames, data = SCENES[name]
            d = HERE / name
            shutil.rmtree(d, ignore_errors=True)
            assets(d)
            s = Scene.model_validate(data)
            (d / "scene.json").write_text(dump(s) + "\n")
            page = compose(s, d, project / f"{name}.html", fonts=fonts, font_wait=60)
            if name == "ui":
                # Chromium sets a component's text in the machine's own font; `aes` in a bundled one.
                html = page.read_text(encoding="utf-8")
                page.write_text(html.replace("#stage{", "#stage{font-family:kf-josefin-slab;", 1), encoding="utf-8")
            # Chromium now and then photographs a clip before the frame it was sent to is up.
            drawn, last = None, None
            for _ in range(8):
                drawn = render(page, s, project / name, frames=frames)
                now = [(drawn.frames_dir / f"f_{i:05d}.png").read_bytes() for i in range(len(frames))]
                if now == last:
                    break
                last = now
            else:
                sys.exit(f"{name}: no two drawings in a row are the same")
            (d / "chromium").mkdir()
            for i, f in enumerate(frames):
                Image.open(drawn.frames_dir / f"f_{i:05d}.png").convert("RGB").save(d / "chromium" / f"f_{f:05d}.png", optimize=True)
            boxes = {str(f): {k: b[i] for k, b in drawn.bboxes.items()} for i, f in enumerate(frames)}
            (d / "chromium/boxes.json").write_text(json.dumps(boxes, indent=1) + "\n")
            if not any((d / "assets").iterdir()):
                (d / "assets").rmdir()


main(sys.argv[1:])
