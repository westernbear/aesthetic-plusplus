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
