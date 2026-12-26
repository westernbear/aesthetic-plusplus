# aesthetic: language specification

aesthetic is a statically typed Python DSL in which an LLM describes either a 3D product shot
(`ae.scene`) or a multi-shot 2D/2.5D/3D hybrid motion-graphics composition (`ae.comp`): geometry,
placement, camera, light, materials, motion, kinetic typography, reactive UI, shaders, transitions,
audio and look. A program builds immutable values and binds the final one to `scene`. The engine
turns that value into an IR, then into pixels. People read programs; LLMs write them.

This document is for people. Every rule lives in one place in the code, as a doc comment or
a docstring, and §2 says where; this document states only what no single code item owns. The
LLM never reads it: its system prompt carries the signatures its brief needs
(`SceneBackend::language`). The language itself, for whoever implements it, is
[frontend-spec.md](frontend-spec.md). Error codes are listed in [errors.md](errors.md).

## 1. A program

`examples/serum_reveal.py` is a complete shot, and `examples/` holds more. A program
imports `aesthetic as ae` and the units it uses, builds and places nodes, aims a camera, and
binds `ae.scene(...)` to `scene`. `examples/invalid/type_errors.py` shows what the type
checker rejects.

## 2. Where each rule lives

| Concern | Owner |
|---|---|
| Determinism | the `aes_ir` crate doc, `aes_dsl::compile`, the `aes_assets` crate doc, `Anthropic` |
| Canonical JSON, hashes, seeds | `canonical_json`, `ir_hash`, `seed` |
| Ids, holders, validation | `NodeId`, `Scene::holders`, `Scene::validate` |
| Units, coordinates, angle signs | the `aes_ir` crate doc, `Length`, `Angle`, `Duration` |
| Colors | `Rgb`, `DisplayRgb`, `ae.color` |
| The names a program can use | the prelude modules; `aesthetic/__init__.py` re-exports the top-level ones |
| Solid vs Imported, CSG, voids, bevel | the `ae.geo` classes, `NodeKind`, `Placement::Carve`, the `aes_geom` crate doc |
| Asset parts and registry keys | `MeshKey` and its siblings, `aes_assets::Asset`, `Registry::check` |
| Placement, constraints and the solver | `Placement`, `Constraint`, the `aes_scene` crate doc |
| Changes to a shape: subdivide, displace, shell, bend and more | `Modifier`, `Node.modifiers`, the `aes_geom::modify` module |
| Camera | `Camera`; lens and f-stop on `Look` where the camera names none, the sensor `aes_ir::SENSOR`; further cameras are `Scene.views` |
| Light and environment | `Light`, `LightKind`, `Environment` |
| Materials and their inheritance | `Material`, `Node.material`, `ae.mat` |
| Procedural textures | `Field`, `Varying`, `ae.tex`; `aes_geom::field::eval` and `field.wgsl` are one function in two languages, which a test in `aes_render::field` compares |
| Blend shapes | `Morph`, `ae.weigh` |
| Motion: clips, drivers, composition, timing | `Clip`, `Driver`, `Marker`, `aes_scene::Resolved` |
| Screen and 3D text | `TextOverlay`, `RevealUnit::units`, `NodeKind::Text3d`, `aes_media` |
| Looks, presets, sliders and pins | `Look`, `Provenance`, `presets.py` |
| Changing a scene that exists | `Edits`, `ae.edit`, `aes_dsl::compile_on`, `aes_dsl::emit::outline` |
| Edits, scope and locks | `aes_agent::apply`, `Scene::diff`, `Scene::lineage`, `aes_agent::guard` |
| Diagnostics | `aes_ir::Diagnostic`, `Severity`, `SceneBackend::explain`, [errors.md](errors.md) |
| Syntax, types, evaluation, budgets | [frontend-spec.md](frontend-spec.md), `aes_dsl::compile` |
| From Rust types to JSON and schema | `#[dsl]`, the `aes_dsl_derive` crate doc |
| From IR types to the names a program sees | the `aes_dsl::native` module doc |
| 2D/2.5D/3D hybrid compositions (`keepframe.scene/3`, `ae.comp`) | `aes_ir::comp::CompScene`, `aesthetic/{comp,layer,fx,ui,audio}.py`, `aes-comp` |

## Camera and edit timing in 0.0.3

The composition camera runs on the global frame clock. A shot camera runs on its local
clock. The compositor draws the two shots with their local cameras, blends them and
applies the global view. A continuous push can therefore run across a cut. The global
view samples the composited frame and extends edge pixels outside it. Use an oversize
layer with a shot camera when additional content needs to enter from off screen.

```python
import aesthetic as ae
from aesthetic.comp import camera, track, tracks

def panel(x, width):
    return ae.layer.shape("lead", width, 88, corner_radius=24, visible=(0, 59),
        tracks=tracks(x=track([(0, x)]), y=track([(0, 360)])))

a = ae.shot("button", 60, [panel(400, 180)])
b = ae.shot("input", 60, [panel(640, 720)],
    transition_in=ae.transition("match_move", 12, match_id="lead"))
scene = ae.comp("follow", size=(1280, 720), fps=30, shots=[a, b],
    camera=camera(zoom=track([(0, 1), (107, 1.1)])))
```

This yields 108 frames. The overlap starts at frame 48. Each overlap is limited to
the incoming shot length and the preceding shot's remaining frames after its own
entrance. For `match_move`, use a shared visible top-level element or group ID. Its
projected bounds interpolate before camera tilt while the contents crossfade.
For a contour morph, animate SVG paths or the shape's dimensions separately.

`slide` uses sharp translation and `whip_pan` adds directional blur. A direction of
zero moves the content left in both cases. A zero-degree `wipe` reveals toward the
right. Set `reverse=True` to pull back through a zoom or close an iris. `dip` goes
through black by default. `mosaic_ring` accepts a pulse color. A one-frame overlap
samples the midpoint. Camera roll and tilt describe a projected plane. For changing
occlusion or parallax from camera translation use a 3D scene with an orbit or dolly.
