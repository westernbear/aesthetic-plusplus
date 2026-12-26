# The command line

`aes` is how another program uses aesthetic++: it takes an IR file (or a DSL program) and an asset
registry, and gives back JSON and files. `aes <command> --help` lists every option.

| Command | Prints or writes |
|---|---|
| `compile <program.py>` | The scene as IR JSON (`Scene` or `keepframe.scene/3` `CompScene`), or the diagnostics. `--base NAME=ir.json` gives it a scene to change with `ae.edit("NAME", ...)` |
| `validate <ir.json>` | Diagnostics about the file's structure; needs no assets |
| `check <ir.json>` | Diagnostics about the resolved scene: assets, geometry, physics, composition, motion, text |
| `inspect <ir.json, scene.json, or comp.py>` | Where everything is on each frame |
| `render <ir.json, scene.json, or comp.py> --out <path>` | Pictures or a video (with audio when `audio` tracks are present) |
| `asset ingest <key> <file> --license <terms>`, `asset list` | The asset registry |
| `export <ir.json> --out <scene.glb>` | The rest pose as glTF |
| `diff <a.json> <b.json>` | What differs between two scenes |
| `agent`, `eval` | [Below](#directing-and-measuring); providers and keys are in the [README](../README.md) |

The IR has no size limit. Single-file 3D `ae.scene` DSL programs are capped at 32 KiB; multi-file
`ae.comp` composition programs (with local sibling `.py` imports in the same directory) allow up to
512 KiB total source.

## Rendering

`--spp N` path traces N samples a pixel. Without it `render` draws four draft views of the rest
pose into a folder and takes none of the options below but `--out`.

| Option | |
|---|---|
| `--frame N` | One frame, from 0; `2.5` lies halfway between two |
| `--time T` | One frame, by seconds |
| `--frames A..B` | Frames A up to but not including B; all of them without any of these three |
| `--size WxH` | In place of `output.resolution` |
| `--view ID` | From the scene's view of that id in place of its camera |
| `--out x.mp4` | H.264, by libx264 at `-crf 18`. `--nvenc` encodes on an NVIDIA GPU, or on the CPU with a notice where there is none |
| `--out x.mov` | ProRes 4444 with alpha |
| `--out x.png` | One frame, with alpha |
| `--out folder` | `f_00000.png` and on, numbered by the scene's frames, with alpha |

Alpha is straight, not premultiplied. A frame depends only on the scene, its number, the size and
`--spp`, so several processes may each render a range of the same scene into one folder.

The default build leaves the noise of a low `--spp` in. To denoise traced frames, unpack
[OpenImageDenoise 2.5](https://github.com/RenderKit/oidn/releases) and build with it; `aes` also
needs its library at run time, on `LD_LIBRARY_PATH` (on Windows, its `bin` on `PATH`):

```sh
OIDN_DIR=/path/to/oidn cargo build --release -p aesthetic_plusplus --features aes-render/oidn
```

A file gets its name when it is whole; until then there is `.part` in it (`shot.part.mov`,
`f_00000.png.part`). To cancel, kill the process: `.part` files are all it leaves.

`--assets <folder>` names an asset registry, `assets` by default. Given more than once, the first
folder that has a key wins and `asset ingest` writes to the first, so a project's own files can
lie over shared fonts and skies. Several processes may add to one registry at once. An image is at
most 8192 px a side, and a scene's images together have to fit in one GPU buffer: `render` says so
when they do not.

## What it prints

`compile`, `validate`, `check`, `inspect`, `asset list` and a `render` without `--json` that finds
something print one JSON value to standard output. `diff` prints lines of text. Words for people
go to standard error, where graphics drivers also write.

`render --json` prints one object a line as things happen:

```
{"event":"diagnostics","diagnostics":[…]}
{"event":"notice","message":"…"}
{"event":"frame","frame":0,"done":1,"total":120,"ms":84.1}
{"event":"done","out":"shot.mov"}
```

`diagnostics` comes only when there are some, `ms` is the time since the frame before, and only
`done` means that every file is there.

`inspect` takes `--frame`, `--time`, `--frames` and `--size` too:

```
{"fps":30,"size":[480,640],"frames":120,"duration":4.0,
 "markers":[…],"clips":{"spin_keys":[0.0,4.0]},"diagnostics":[],
 "at":[{"frame":0,"time":0.0,
        "camera":{"eye":[…],"target":[…],"projection":{…},"lens":0.085,"fstop":null},
        "nodes":{"product":{"bbox":[88.5,31.2,391.5,637.3],"opacity":1.0}},
        "texts":{}}]}
```

A `bbox` is left, top, right and bottom in pixels of the whole shape, also where another hides it,
and `null` when any of the shape is behind the camera.

| Exit code | |
|---|---|
| 0 | Done. There may be warnings |
| 1 | The scene or program has an error; the diagnostics say where |
| 2 | Wrong usage, or a file, device or encoder failed; the reason is on standard error |
| Any other | `aes` crashed, as it does when a graphics driver takes the device away mid-frame |

[errors.md](errors.md) lists the diagnostic codes. The `CMP` codes judge a shot as a whole
picture. `render` does not run them, and `check` on a cut-out made for another compositor may
report them where nothing is wrong.

## Directing and measuring

`agent <brief.txt> --out <folder>` directs a brief. It shows the model the finished, path-traced
shot after every program and goes on until the model says it is done or its turns for the take are spent.

| Option | |
|---|---|
| `--reference shot.png` | A picture the shot should look like |
| `--start scene.py`, `.json` or `.blend` | What the brief changes. Of a large scene the model sees an outline and writes only the changes |
| `--blender <path>` | For a `.blend`: Blender, 3.6 or 4.2, imports it, renders every program's shot in Cycles and saves each take as `scene.blend`. The file's own scripts do not run |

Each take's folder holds `program.py`, `scene.json`, `diagnostics.json`, `photo.png` and the draft views.
A program that says `ae.edit("start", ...)` compiles with `--base start=<folder>/start.json`.

`eval <tasks.json>` runs a task file under both conditions. `--only id,id` and `--condition dsl` or
`bpy` take a part of it. `--renders <folder>` writes each best take's pictures at the scene's size
with `--samples` a pixel, to `<condition>/<task>/<camera>.png`, one for each of the task's `cameras`.
For BlenderGym's tasks `uv run eval/blendergym/score.py <folder>` then gives BlenderGym's own two
picture scores.

## Keepframe scenes

`render` and `inspect` also take a Keepframe `scene.json`, told by its `"schema":
"keepframe.scene/1"`, `"keepframe.scene/2"`, or `"keepframe.scene/3"` (or an `ae.comp(...)` `.py`
program compiled directly), and draw it without a browser:

```sh
aes render project/scene.json --fonts project/fonts --fonts keepframe/fonts --out out.mp4 --json
```

This stands in for Keepframe's `compose` and `render` together: frames, video and boxes come from
the one file. The options, events and exit codes are those above, with these differences:

| | |
|---|---|
| `--fonts <folder>` | Where fonts are: a project's uploads (with `index.json`) or `keepframe/fonts` (with `manifest.json`). Of several, the first that has a font wins. A project without uploads has no such folder, and naming it does no harm |
| `--spp N` | For `kind: "3d"` elements alone, 64 by default. Only a scene with one of those needs a GPU |
| `--frame`, `--time` | The end of the scene, one past its last frame, is drawn as the last: nothing shows after that |
| `--size`, `--assets` | Not used: a scene has a size of its own, and its files lie beside it. `--size` is refused |
| `inspect` | `at[].elements` holds each element's `bbox` and `opacity` by its id, `bbox` being `null` where `visible` hides the element or it reaches behind the camera. There are no `markers`, `clips`, `nodes`, `texts` or `camera` |

A file the scene names and no one can read, or an uploaded font that is gone, is an error. A
stand-in for a font, a character no font has and a clip ffmpeg cannot play are warnings, in the
`diagnostics` event. A clip that breaks off before a frame the scene shows stops the render. Clips
are WebM, MP4 or MOV files; a playlist in place of one is not followed, as it could name files
outside the scene's folder.

### Scene v2 features

`"schema": "keepframe.scene/2"` adds optional compositor controls to the same scene. `inspect`
and `render` read it as they do `/1`; a `/1` scene draws unchanged:

| Field or option | |
|---|---|
| `filter`, `shadow`, `blend`, `clip`, `backdrop_blur` | Per-element compositing: tracked blur, brightness and saturate filters; outer and inset box shadows; `mix-blend-mode`; stage-space inset or circle clips; and backdrop blur in pixels |
| `svg` | An `svg` element's view box and paths, with fill, stroke, caps, joins and animated dash patterns or offsets |
| `text_steps`, `tracking` | Step-function text content over time, and letter spacing in em as a track |
| `post` | `grain` (`amount`, seeded `seed`, `variants`, `blend`) and `vignette` (`amount`), drawn once over each finished frame. Grain tiles are deterministic and cycle one per frame |
| `motion_blur` | `shutter`, `max_samples` (1 to 256), `start_threshold`, `split_threshold`: adaptive sub-frame supersampling. Still frames take one sample; moving frames take two or more up to `max_samples`, averaged with trapezoid weights and a single post pass |
| `--shutter F`, `--samples N` | Override the scene's `motion_blur`. `--samples 1` turns motion blur off; `--samples` is 1 to 256; either option only goes with a scene and exits 2 on an IR |
| `inspect` | Also emits a text element's effective rendered `size_px` (its font size scaled by the larger of `|sx|` and `|sy|`) |
| `render --json` | Each `frame` event adds `samples` and `blurred`; the final `done` event adds `frames`, `samples` and `blurred` totals |

### Scene v3 features (`keepframe.scene/3` & `ae.comp`)

`"schema": "keepframe.scene/3"` (authored via `ae.comp(...)` in `aes-dsl` or passed as JSON)
extends `/2` with multi-shot motion graphics, procedural VFX, reactive UI, audio muxing, and full
3D scene embedding while keeping `/1` and `/2` scenes unchanged:

| Feature | Details |
|---|---|
| Multi-shot timeline & transitions | `shots[]` with `transition_in`: `cut`, `crossfade`, `match_move`, `slide`, `whip_pan`, `zoom_through`, `wipe`, `flash`, `dip`, `tile_matrix`, `halftone_wave`, `mosaic_ring`, `iris` |
| 2D/2.5D virtual camera | Per-shot `camera` tracks (`x`, `y`, `zoom`, `roll`, `rx`, `ry`) and deterministic `shake` |
| Groups, viewports, mattes & adjustments | Real `group` hierarchy with `overflow_clip`/`corner_radius`/scroll tracks; `matte` (`alpha`, `alpha_invert`, `luma`, `luma_invert`); animated inset, SVG path, and gradient `clip`; region `adjustment` layers (`blur`, `grayscale`, `invert`, `tint`, `chromatic_aberration`) |
| Extended blends, VFX & shaders | `add`, `color_dodge`, `difference`, `exclusion` blends; `vfx` stack (`bloom`, `sheen`, `chromatic`, `refract`, `barrel`, `halftone`, `mosaic`, `echo`); procedural `shader` (`aurora`, `swirl`, `noise`, `dot_grid`, `crosshair_grid`, `checkerboard`, `radial_glow`, `liquid_wave`) |
| Kinetic & rich typography | Multi-span `rich_text` (per-span font/color/inline highlight progress), per-word/char/line `kinetic` animation, `typewriter`, `scramble`, `counter`, `path_text`, and `slot_wheel` modes |
| Reactive UI, charts, code & cursor | Flex/Grid UI layout (`flex_row`, `flex_col`, `grid`), animated charts (`gauge`, `bar`, `spline`, `equalizer`), syntax-highlighted `code` blocks with glyph-accurate width measurement, and `cursor` rigs (`arrow`/`pointer`/`hand`, click ripples, multiplayer tag, velocity tilt) |
| Shapes, morphing & particles | Animated `shape` dimensions/radii, rotating `beam` border glow, SVG `morph_keys`, track modifiers (`wiggle`, `loop_track`, `speed_ramp`, `path_follow`), and 2D `particles` (`bokeh`, `sparkle`, `petal`, `circle`, `ring`) with SVG silhouette attractors |
| Audio timeline & muxing | `audio` (`track`, `sfx`, `vo`) mixed and muxed into `.mp4`/`.mov` via FFmpeg `amix` (restricted with `-protocol_whitelist file` and an explicit audio `-format_whitelist`) |
| Full 3D embed & live textures | `scene3d` embeds a full `ae.scene(...)` (`aes-ir::Scene`) as a compositor layer, with `live_textures` rendering nested 2D `CompScene` frames into 3D material textures |
| Multi-shot `inspect` | Evaluates each active shot's local frame (including transition overlaps) and reports per-element `bbox`, `opacity`, and effective text `size_px` |

What it draws is what Chromium draws of Keepframe's page, compared pixel by pixel on one scene a
feature (`fixtures/comp`), but for this:

- Text in a font no folder has, `sans-serif` included, is set in the stand-in Keepframe's styled
  text already uses (Inter for most) with the warning `COMP004`. Chromium takes one of the
  machine's own fonts, so there the same scene looks different from machine to machine.
- An enlarged or turned layer is drawn sharp, where Chromium may enlarge or turn its pixels. A 3D
  element is not: it is traced at the size of its box and stretched, as on the page.
- The labels of `ui` elements lie at fractions of a pixel, unhinted, like all other text.
- A tilted element that reaches behind the camera is not drawn.
- The back of a model's surface is hidden unless a material of its file is `doubleSided`. A file
  with materials of both kinds shows all backs.

## License boundary

aesthetic++ is GPL-3.0-or-later. Starting `aes` as a process and exchanging files and JSON with it
keeps the two programs separate works as the FSF
[reads the license](https://www.gnu.org/licenses/gpl-faq.html#MereAggregation); linking the crates
makes one work of them, under the GPL. The license does not reach
[what a program puts out](https://www.gnu.org/licenses/gpl-faq.html#WhatCaseIsOutputGPL).

## Example: a 3D element from a web page

Keepframe draws an element of `kind: "3d"` with Three.js: the GLB centered under an orthographic
camera, turned by the `rx` and `ry` tracks, on a transparent canvas. `aes render scene.json` draws
such an element where it stands. To draw one alone, or with other light, here it is as IR:

| Keepframe | IR |
|---|---|
| `canonical.width`, `height` | `output.resolution` |
| Orthographic frame 2 high, the model scaled by `1.8 / extent` | `camera.projection.height` = `extent / 0.9`, `extent` being the largest of `size.x / aspect`, `size.y` and `size.z` of the GLB's bounding box |
| `camera.position.set(0, 0, 4)` | `camera.distance` `null`, which stands clear of a model of any size. A fixed distance has to: the camera does not see what is behind it |
| The model moved to its center | `position` of `product`: minus the center of that box |
| `rx`, `ry` (degrees) | Rotation about X on `tilt`, about Y on `spin` (radians) |
| A key's `t` (frames) and `ease` | `t` in seconds, and `bezier` on the key after it: here a key's curve leads into it |
| `outputEncoding = sRGBEncoding`, no tone mapping | `grade.tonemap`: `srgb` |
| `DirectionalLight(0xffffff, 0.8)` at (2, 3, 4) | A sun at `azimuth` atan2(2, 4) and `elevation` asin(3 / √29), `exposure` log2(0.8 π) |
| `HemisphereLight(0xffffff, 0x444444, 1.2)` | The sky below |
| `x`, `y`, `sx`, `sy`, `rot`, `opacity`, `reveal`, `z` | Left to the compositor that lays the picture down |

```json
{
  "ir": 2, "id": "element",
  "nodes": [{
    "id": "tilt", "placement": {"kind": "at", "position": [0, 0, 0], "rotation": [0.3491, 0, 0]},
    "material": null, "bevel": null, "voids": [], "locked": false,
    "kind": {"kind": "group", "children": [{
      "id": "spin", "placement": {"kind": "at", "position": [0, 0, 0], "rotation": [0, 0, 0]},
      "material": null, "bevel": null, "voids": [], "locked": false,
      "kind": {"kind": "group", "children": [{
        "id": "product",
        "placement": {"kind": "at", "position": [0, -0.076, 0], "rotation": [0, 0, 0]},
        "material": null, "bevel": null, "voids": [], "locked": false,
        "kind": {"kind": "asset", "key": "bottle", "height": null, "parts": [], "solidify": false,
                 "file_materials": true}
      }]}
    }]}
  }],
  "camera": {"id": "cam", "target": "tilt", "azimuth": 0, "elevation": 0, "distance": null,
             "projection": {"kind": "orthographic", "height": 0.1689}},
  "constraints": [], "overlays": [], "markers": [],
  "motion": {
    "kind": "keys", "id": "spin_keys", "target": "spin", "curve": "linear",
    "position": [], "scale": [], "opacity": [],
    "rotation": [{"t": 0, "value": [0, 0.6109, 0], "bezier": null},
                 {"t": 4, "value": [0, 6.8941, 0], "bezier": [0.65, 0, 0.35, 1]}]
  },
  "look": {
    "lens": 0.085, "fstop": null, "motion": {"kind": "spring", "period": 0.5, "damping": 0.7},
    "lights": [{"id": "key", "kind": {"kind": "sun", "angle": 0.0175},
                "azimuth": 0.4636, "elevation": 0.5909, "exposure": 1.3296, "kelvin": 6500}],
    "environment": {"sky": {"kind": "hdri", "key": "hemisphere", "rotation": 0},
                    "exposure": 0, "visible": false},
    "grade": {"exposure": 0, "contrast": 1, "saturation": 1, "white_balance": 6500, "bloom": 0,
              "halation": 0, "vignette": 0, "grain": 0, "tonemap": "srgb"},
    "provenance": {"preset": "page", "axes": [], "reference": null, "take": null}
  },
  "output": {"fps": 30, "resolution": [480, 640], "duration": null, "shutter": 0}
}
```

A hemisphere light is a sky of radiance `a + 1.5 b y` at height `y` (1 overhead, −1 below), where
`a` and `b` are half the sum and half the difference of its two colors, times its intensity. This
writes that sky, white under the grade's 6500 K:

```python
import math

def rgbe(color):
    m, e = math.frexp(max(color))
    return bytes(min(255, round(c * 256 / 2**e)) for c in color) + bytes([e + 128])

white, ground, rows = (0.9955, 0.9890, 1.1292), 0x44 / 255, 64
a, b = 1.2 * (1 + ground) / 2, 1.2 * (1 - ground) / 2
with open("hemisphere.hdr", "wb") as f:
    f.write(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y %d +X 1\n" % rows)
    for row in range(rows):
        light = a + 1.5 * b * math.cos(math.pi * (row + 0.5) / rows)
        f.write(rgbe([light * w for w in white]))
```

```sh
aes asset ingest bottle bottle.glb --license owned --assets project
aes asset ingest hemisphere hemisphere.hdr --license owned --assets project
aes render element.json --assets project --spp 128 --out frames --json
```

Against Three.js r128 with Keepframe's template, on a bottle textured with eight color patches
(480×640, 128 samples), the outlines agree within a pixel and the colors differ by this much, as
the mean over the channels, out of 255:

| Scene | Mean difference |
|---|---|
| As above | 10.1 |
| As above, the material's `specular_weight` 0 | 3.8 |
| A flat sky of the hemisphere light's average | 15.2 |
| As above, `tonemap` `agx` | 25.1 |

Most of the first row is the sky's reflection, which a Three.js hemisphere light does not have; it
lifts dark colors the most. To drop it, give `product` a `material` whose `base_color` texture is
`bottle#0`, the first image inside the GLB, on `uv` mapping. `aes render scene.json` leaves that
reflection out by itself, and keeps the highlights of the directional light.
