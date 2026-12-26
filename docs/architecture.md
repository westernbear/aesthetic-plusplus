# Architecture

## Goal and hypothesis

aesthetic++ is a research prototype. Hypothesis **H1**: given the same model and the same
budget, an LLM working through this DSL, its checkers and a VLM loop produces better
product hero shots than the same LLM writing Blender `bpy` directly.

The first target is a **3D product hero shot** with image-to-3D assets. These are deferred
to v2:
- the architectural grammar (archways, terraces, cantilevers, `suspend_from`);
- clutter scattering;
- most compositing effects;
- audio beat analysis.

## Crates

Each crate depends only on crates above it. On crates.io, `aes` is a cipher, so the packages have the
project's full name: the folder `aes-ir` holds `aesthetic_plusplus_ir`, and `aes` holds
`aesthetic_plusplus`.

```
aes-dsl-derive   #[dsl]: serde attributes + schema for each IR type
aes-ir           the contract: IR types, canonical JSON, hashes, seeds, reading, validation, diff, reveal units, Diagnostic
aes-dsl          the language: lex, parse, check, lower; `aesthetic._ir` (native), the prelude, compile, locate, emit
aes-assets       hash-pinned registry (meshes, HDRIs, fonts, images), Imported, check, ImageTo3d: Tripo, Meshy
aes-geom         node meshes: analytic primitives, CSG (manifold3d 3.5), voids, bevel, solidify
aes-media        Image; text layout (parley, keep-all), overlay drawing (vello_cpu), ffmpeg Encoder
aes-scene        resolve: references, shapes, placement, constraint + camera solve, S(t)
aes-render       draft (wgpu raster) and production (wgpu path tracer, OIDN), grade and view transform
aes-comp         Keepframe's layered 2D scenes: tracks, fonts, text, clips and models as one picture, without a browser
aes-check        physics, composition, motion and text checkers
aes-agent        LLM clients, scene backends (DSL, bpy + glTF import), loop, edit guard, H1 metrics, goal distance
aes              CLI: compile validate check inspect render asset export diff agent eval
xtask            cargo xtask gen: docs/errors.md; cargo xtask assets: the example registry
```

Every stage that can tell the LLM something owns its diagnostic codes, declared with
`aes_ir::codes!`. `docs/errors.md` is generated from those declarations.

Heavy dependencies, pinned in the workspace `Cargo.toml`: manifold3d 0.4.2 (manifold 3.5,
built with cmake) for CSG, parry3d-f64 for scene queries, wgpu for the draft raster and the
path tracer, OIDN behind aes-render's `oidn` feature, parley and skrifa for text, vello_cpu
for overlays and 2D scenes, harfrust and wuff for the text and fonts of those, gltf for every GLB, the `anthropic` SDK (on a tokio runtime) for Claude and ureq for other HTTP. ffmpeg is a program, not a crate; Blender
too, for the bpy condition only.

## Data flow

```
program.py ──aes_dsl::compile──▶ Scene (IR) ──aes_scene::resolve──▶ Resolved
   lex, parse, check, lower   from_value    validate (IR00x), SLV00x, GEO00x, AST00x   │
                                                                                       ├─▶ aes_check::check ──▶ Diagnostics
                                                                                       ├─▶ aes_render::draft ──▶ 4 views + depth + ids
                                                                                       └─▶ production ▶ grade ▶ aes_media::draw ▶ Encoder
```

- `Resolved::at(t)` gives the whole state of the scene at time t.
- `production` samples times inside the shutter for motion blur.
- Overlays are drawn after `grade`, in display space.

## The loop

1. `CANDIDATES` = 4 programs are written per brief, and they double as the takes.
2. Each program gets up to `REPAIRS` = 3 further turns, fed by its diagnostics, the finished shot and
   the draft views. A clean program goes on too, until its writer says `DONE`: no finding does not
   mean that it is the shot the brief asked for.
3. A program that still fails is written again.
4. The VLM ranks the takes on meaning and taste. It never reports geometry: the checkers do.

Edits are search/replace blocks with a declared scope. The guard rejects any change outside
the scope and any change to a locked node.

## Roadmap

| Phase | Scope | Done when |
|---|---|---|
| 0: eval harness | 30 product-hero briefs plus a BlenderGym subset; both backends; `aes eval` | Baseline numbers for bpy |
| 1: H1 critical path | `compile`, `resolve`, the checkers, `draft`, the loop | H1 measured at month 3 |
| 2: production (parallel to 1) | path tracer, OpenPBR, OIDN, motion blur, AgX grade, text, ffmpeg | Final-quality video |
| 3: Layer 0 / H2 | intent → craft UX, reference extraction, take picker, axis sliders | Non-experts direct a shot |

Beside the hypothesis, another program can start `aes` as its renderer ([cli.md](cli.md)). Keepframe,
a web video editor, was the first, in two finished stages:

| Stage | Scope | Done when |
|---|---|---|
| 1: 3D elements | Textured GLBs, alpha, orthographic camera, keyed camera, lights and materials, frame ranges, JSON | A `kind: "3d"` element matches its Three.js drawing |
| 2: 2D scenes | `aes-comp`: a separate document for layered 2D scenes, in which a 3D scene is one layer | Each feature's scene in `fixtures/comp` has Chromium's pixels, not only its boxes |

2D layers stay out of `Scene`: it is what the LLM writes and what H1 measures.

After H1:
- **H1b**: helper-library learning;
- **H1c**: fine-tuning with checker scores as the RL reward, and Phase 3 widgets;
- **H2**: non-expert UX.

## H1 evaluation

- **Conditions.** The same LLM writes either aesthetic programs (`DslEngine`) or bpy for a
  resident Blender (`BlenderBpy`). Both conditions get the same turn, token and candidate
  budgets. Blender's scene is imported into the IR (`import_gltf`), so from there on both
  conditions get the same resolve, checkers, draft views and renderer. Each backend words
  the diagnostics in its own language (`SceneBackend::explain`).
- **Tasks.** Briefs name the ids their timing predicates use, and ask for no screen text,
  which the baseline cannot draw; 3D text is allowed.
- **Models.** One frontier model (Claude through the Messages API) and one small open model
  (served by vLLM).
- **Primary metrics** do not depend on the renderer: errors and warnings in the best take,
  number of clean takes, turns and tokens.
- **Secondary metrics.** Both conditions are rendered by the same renderer. Then pairwise
  human preference and VLM Elo.

## Assets

- Image-to-3D: Tripo H3.1 is primary (version pinned, seed passed). Meshy 7.5 is the backup,
  with training on user data turned off.
- Only shape and base color are requested. The base color helps a person name the
  connected components on a turntable at ingest. A part's OpenPBR material covers it; a file's
  own materials and textures draw only under `file_materials`.
- Library: Poly Haven (HDRIs), ambientCG (materials) and Objaverse, filtered to CC0 and
  CC-BY, with attribution recorded.

## Decision log

Decisions from the design interview (Q1–Q40) are reflected in the code;
[language-spec.md](language-spec.md) indexes where. The skeleton differs from the approved plan as
follows.

| Plan | Skeleton | Why |
|---|---|---|
| `#[derive(Dsl)]` registering through `inventory` | Attribute macro `#[dsl]` that also writes the serde attributes. The schema is collected by walking from `Scene::def()`. | One place owns the serde convention. inventory warned on rustc 1.95 and was not needed. |
| `cargo xtask gen-dsl [--check]` | `cargo xtask gen`, plus a test that fails while a generated file is stale | A separate check flag is easy to forget. |
| Error enum in `aes-check` | Each stage owns its codes (`codes!`); `errors.md` is generated | Stable crates must not depend on the most volatile one. |
| Anchors as properties (`pedestal.top`) | Face argument: `place_on(hero, pedestal, face="top")` | The subset has no properties (`docs/frontend-spec.md` §1). It also removes eight symbols. |
| `Camera.motion`, camera move clips on the camera | Camera moves are clips in `scene(..., motion=...)` | One motion tree. |
| `Anchor.void`, `Spot`/`Point` lights, `LightPlacement` | Removed | No builder produced them. A cutter's anchor already addresses the cavity. |
| Subtree hashes keyed by path | Each node hashes its own content and what holds it; `Scene::diff` and `Scene::lineage` answer what changed and what covers it | Editing a void cutter changed the host's hash, so the scope guard could not tell what actually changed. |
| Node paths (`stage/pedestal/hero`) for seeds, edits and diagnostics | The unique id everywhere; `Scene::holders` keeps the structure | Moving a support changed every path under it: a locked node counted as edited, and its noise was reshuffled. |
| `Void { cutter, face, offset }` on the host | Void cutters are nodes with a `Carve { face, offset }` placement (`IR007` without one, `IR008` elsewhere) | Moving a cutter changed the host's key: a locked cutter could be moved under the host's scope. |
| Diff keys inferred from the data | Keyed lists come from the schema; membership is the member's key, order the container's | A scene's first constraint crashed the diff, and removing a group member needed the group in scope. |
| Diff sections listed by hand | Diff validates both scenes, then takes one key per Scene field (`#field`, or `#field/<id>` per item) | Duplicate ids overwrote each other in the diff, and fields left off the list (`id`, `ir`) were never guarded. |
| `Look` kept grade and provenance; the preset's lens, f-stop and motion copied into the camera and clips by hand | The IR `Look` holds every craft value, the rig included; a track driver left None is the look's | Examples silently lost depth of field. A slider now changes only `#look`. |
| Track `dur` beside its `driver` | The driver carries its duration (`ease(s(4))`); a spring lasts until it settles | A spring with a duration, and an ease without one, could be written. |
| `_ir`, `_fields` and `replace` generated per class | `aesthetic._ir` is native: `aes_dsl::native` derives each class from the schema | 60 copies of the same code, and private methods in what the LLM reads. |
| Value-to-IR errors in `aes-dsl` (`DSL007`) | `Scene::from_value` in `aes-ir`: version first (`IR005`), then shape (`IR006`) | The CLI and `compile` read IR the same way; a version mismatch used to surface as a shape error. |
| `TriMesh` in `aes-geom` | In `aes-assets`; `aes-geom` depends on it | The registry no longer waits on the pinned manifold3d. |
| Transform parent (support, else container) for edit scopes | `Scene::holders`: support and container both; scopes and locks follow either | A locked group's member with its own support escaped the lock, and re-parenting a node pulled it into scope. |
| Placement in program order | Holders first; the node list order carries no meaning, but the diff still reports it (`#nodes`) | The order was a convention nothing checked, and the diff missed reorders. |
| `Key { value: Vec<f64> }` plus `Property` | Typed `position`, `rotation`, `scale`, `opacity` key lists on `Keys` | Units were stripped before the property was known: degrees passed as a position. |
| `replace(**kw)` | A typed keyword-only `replace` per class (`frontend-spec.md` §5.7) | `look.replace(lens=85)` type-checked and meant 85 m. |
| `Image` in `aes-render` | In `aes-media`; `aes-render` depends on it | Text and encoding no longer depend on the crate that will pull in wgpu. |
| CPython round-trip | Golden IR per example (`examples/golden`), compared with `compile`'s scene | The reference implementation's output survives its removal, and caught relative imports, `@property` and `TypeVar(...)` while it ran. |
| Horizon-level check | Dropped | The IR camera has no roll; the horizon is level by construction. |
| Policy struct (N=4, repair 3) | Constants `CANDIDATES` and `REPAIRS` | They are fixed by the H1 protocol. |
| One `Rgb` for every color, as a bare tuple | `Rgb` (linear ACEScg) and `DisplayRgb` (screen text) are distinct value classes; every non-string newtype is a class | A display color in a material, or a linear one on text, type-checked. |
| `sync(clip, marker, beat=None)` with a runtime check | `sync(clip, cue)` and `on_beat(clip, grid, n)`; `beat` and `cue` return their own type | The pairing rule was a `ValueError`, not a type. |
| `fade(start=0.0)` | `fade` requires `start` | `fade("out", x, end=0.0)` faded from 0 to 0 without a word. |
| Four takes in one program | One program per take | The other takes were built and thrown away; the slider edits the axis in the program. |
| Track values outside its span undefined | A track holds its start value before and its end value after | Every evaluator would have picked its own. |
| `asset()` without `material` | `asset(material=)`; an asset's material covers the parts `parts` leaves out | Unlisted parts had no defined look. |
| A hand-written list of declared ids | Every field named `id` declares one, read off the serialized scene | A new list with ids would have skipped the uniqueness check and the diff would have merged its items. |
| Diff keys built in one function and parsed in another | `Scene::keys` records each key's section as it builds it; the nodes field is found by its schema type | Renaming the field would have silently brought back whole-subtree hashes. |
| `resolve` and `lineage` trust that `validate` ran | Both validate | Callers had to know the order; the CLI went straight to `resolve`. |
| `Node.material` None meant the prelude's `mat.DEFAULT` | `Material::DEFAULT` in Rust, emitted as `DEFAULT_MATERIAL`; None inherits from the container | The renderer needed a second copy of the defaults, and materials on CSG operands had no meaning. |
| `Spring { stiffness, damping, mass }` | `Spring { period, damping }`, damping as a ratio | Scaling all three gave the same motion as different IR, and raw values had no sense of scale. |
| `Sync { marker, beat: Option }` | `Sync { cue }` and `OnBeat { grid, n }` | The IR still allowed a beat index on a cue. |
| `Environment { hdri: Option, color }` | `sky: Hdri { key, rotation } \| Flat { color }`; `target` only on the softbox | The color was dead next to an HDRI, and a sun had a target. |
| `aes-media` depends on `aes-scene` | Reveal units are `RevealUnit::units` in `aes-ir`; `OverlayState` lives in `aes-media`, which `aes-scene` depends on | Text and encoding sat on top of the solver. |
| `Diagnostic.line` with no owner | `aes_dsl::locate`, run by `compile` and the DSL backend | Nothing set it, and section keys had no rule. |
| Angle signs unstated | One convention on `Angle` | A key light from camera-left could come out mirrored. |
| `Camera.lens`, `fstop` and `sensor` beside `Look.lens` and `fstop` | The look alone holds lens and f-stop; the sensor is `aes_ir::SENSOR` | A lens set on the camera silently stopped the sliders, and a sensor override changed what every preset lens meant. |
| `Light.intensity` and `exposure` | `exposure` only, in stops | Two knobs multiplied; nothing set `intensity`. |
| `scene(look=presets.look())` | `look` is required | A program without a preset call had nothing for a slider to edit, and `scene` imported the presets. |
| Node materials inherited by a prose rule | `aes_geom::build` takes the container's material and returns per-face `Shape.materials` | The renderer, the draft and glTF export would each have re-implemented the walk, and CSG results could not keep their operands' materials. |
| `OverlayState` without the reveal style | `OverlayState.style` | `draw` could not tell a wipe from a rise. |
| `locate` overwrote every `line` | It fills only missing lines | Type and runtime errors lost the lines the checker and the runtime gave them. |
| Public `holders` on an unvalidated scene | `holders` validates first | Duplicate ids silently merged their holders. |
| Spring settles "eventually"; no range checks | It lasts its 0.1 % settling time, set by period and damping alone; `SLV006` rejects non-positive spans, damping, bpm and fps | Timing after a spring had no definition, and a zero damping never ended. |
| `__all__` beside the imports in `aesthetic/__init__.py` | `import x as x` re-exports | Every new top-level name needed two edits. |
| Examples as the only runtime test of the prelude | `crates/aes-dsl/tests/every_builder.py` calls every builder | About twenty builders never ran. |
| A track holds its end value; overlaps are `SLV005` | A property takes the last started track's value; only overlapping runs are `SLV005` | Two tracks in `seq` both defined the property at every time. |
| Camera, opacity and reveal tracks fall back to the look's spring | They name their driver; only node transform tracks may leave it None | A 360° orbit under `playful` overshot by 77°, and a fade-out came back at 5 %. Opacity and reveal progress are also clamped to [0, 1]. |
| Part names only in the registry entry | `Registry::mesh` returns `Imported { mesh, parts }`; `Registry::check` owns `AST001` and `AST002` | `aes_geom::build` could not map `parts={"cap": ...}` to the mesh. Texture images became `Kind::Image`. |
| `aes-check` re-deriving clip timing | `Resolved.spans` | `MOT001` predicates would have walked seq/stagger/sync timing a second time. |
| `replace` typed lists as tuples | `replace` takes any sequence and stores a tuple | `look.replace(lights=[...])` failed the type check while every builder took lists. |
| `presets.look()` recorded "custom" | It records "look" | Mapping provenance back to the call needed a name table. |
| `every_builder.py` covered what the examples left out | It calls every public prelude function, and a test checks that | A builder only the examples used broke when an example changed. |
| A spec restating the stubs, `include_str!`'d into the prompt | The spec indexes where each rule lives; prompts carry the prelude's signatures only | Every rule had two homes, and maintainer text cost prompt tokens. Lock and priority rules moved to `guard` and `Constraint`. |
| Test helpers copied in two crates | `aes-ir/tests/common`, included by the edit tests through `#[path]` | A change to `Node`'s fields had to touch both. |
| Whether an entrance may pass through its support (asked after the interview) | Yes: `MOT005` ignores what a node touches at rest, its support included | `rise` must start below a product resting on a pedestal; behind an opaque support it reads as rising out of the surface. The checker no longer catches a spring bouncing into its support. |
| bpy scenes exported as glTF for rendering, with no path to the checkers (asked after the interview) | `import_gltf` turns them into IR; `SceneBackend::scene` feeds one `Engine::attempt` for both conditions; `grade` always takes a grade | Checker metrics need a resolved scene. The IR camera has no roll and moves by orbit and dolly only, so bpy cameras are approximated, and the bpy prompt carries `BPY_LOSSES`. `BPY001` is a `Note`: counted as a warning, the import's own loss would have cut the baseline's score and spent its repair turns. |
| Clip timing for sync, on_beat, follow and keys left open | They take no time in their parent; follow runs while its leader's own tracks do and replaces inherited motion; key times count from the clip's start | `Resolved.spans` had no rule for them, and a cap following the bottle it sits on would have moved twice. |
| Registry keys as plain strings (`asset`, `key`, `font`, `image`) | `MeshKey`, `HdriKey`, `FontKey`, `ImageKey`, found through the schema by `Registry::check` | `check` listed the fields by hand, as ids once were. |
| `SENSOR` in aes-scene | `aes_ir::SENSOR` beside `Look` | It defines what every IR lens means. |
| One feedback path, written for the DSL, for both conditions | `SceneBackend::explain`: the DSL locates ids; bpy maps them back to Blender names and drops DSL hints | bpy repairs were told to use `place_on(...)` about ids they never wrote, with no line. |
| Brief predicates over clip ids | Over node ids; a node's motion spans the tracks on it | The import's sampled keys have ids no brief can name. |
| `MOT005` exemption keyed to the IR support | Keyed to contact at rest | Imported meshes are placed `At`, so the same shot passed in one condition and failed in the other. |
| `NEUTRAL` white balance only in `light.py` | `aes_ir::NEUTRAL_KELVIN`, rendered into the prelude | The bpy import needs the neutral grade too. |
| glTF alone as the baseline's scene | glTF plus a sidecar of what Blender's exporter drops: light types and sizes, the f-stop, render settings | The exporter drops area lights, the usual product key light, so bpy drafts came out black. |
| Imported tree flattened to world transforms; rest pose unstated | Tree kept as groups; rest is the last frame; one asset per glTF primitive | A child got keys for its parent's moves and failed predicates the DSL shot passed; an entrance rested sunk in its support; a welded component could span two materials. |
| Baseline losses in a doc comment | `BPY_LOSSES`, the text the bpy prompt carries | A prompt cannot read a doc comment. |
| Imported keys over the whole shot; camera aimed at its first hit; losses noted only where the glTF shows them | Keys span only real change; the camera aims at its view rays' common point; `BPY_LOSSES` is keyed, and the sidecar carries the losses only the live scene shows | Held poses failed every `Before`, a turntable orbited the bottle's front face, and a gray world or a noise texture went unnoted. |
| Every Blender camera aimed at its rays' common point; f-stop always carried; world and view black or neutral | Only a moving, turning camera aims at that point; the f-stop only with depth of field on; uniform worlds, view exposure and Punchy carried | A tilt collapsed the camera onto its eye, Blender's default 2.8 blurred every bpy shot, and a white e-commerce world rendered black. |
| Monty to run programs, `ty` to check them, `.pyi` and `_ir.py` generated for both | The front end is written in Rust: `lex`, `parse`, `check`, `lower` in `aes-dsl`, specified in `docs/frontend-spec.md`; `aesthetic._ir` is native | The project's author wants to write the lexer, parser, type system and IR generation. The IR, its schema, the prelude source and the golden outputs stay as the contract. Cost: the sandbox is now the interpreter's own budgets (`DSL004`), not a subprocess. |
| The Python prelude as the oracle that tests ran | Golden IR beside each example; two tests wait for `compile` | Nothing runs Python any more; the goldens are what Monty produced. |
| The author writes all four stages (2026-12-20) | The author wrote the lexer and the full Python 3.14 grammar and handed the rest over: their tokens and grammar are kept, constructs outside the subset parse and are refused by name; `check` and `lower` (an interpreter, `eval.rs`) are new; `geo.solidify` copies `Node`'s fields by name | The author asked for the hand-over. Keeping the full grammar gives each refused construct an exact message; dropping `getattr` and `**e` keeps the language free of reflection. |
| `license = "UNLICENSED"`, unpublished | GPL-3.0-or-later, public on GitHub (2026-12-21); formatted by rustfmt at 120 columns, checked in CI | The author's choices at publishing. A 120-column width keeps the existing dense style with the smallest reformat. |
| Step, call-depth and element budgets on the run only | Limits at every stage: 32 KiB of source, expression and block nesting, type size, inference depth, value depth and written-out size, work charged per value walked, a 256 MiB stack for `compile` (2026-12-21) | A security review found programs of a few lines that overflowed the stack (deep expressions, nested values, chained generators) or ran for minutes (doubling a shared value or a type, dict keys compared in full). The run's budgets counted only expressions and elements, not the work one expression does. |
| Library licenses CC0 and CC-BY only | `License::Ofl` for fonts, refused on anything else (2026-12-21) | Pretendard, the default screen and 3D text font, is SIL OFL, as are most Korean fonts. |
| A glTF reader for assets only | `aes_assets::read_glb` and `Glb` read and write every GLB: registry meshes, the xtask stand-ins, the bpy import's primitives and `aes export` | Each would have framed GLB chunks and accessors its own way. |
| Tripo H3.1 and Meshy 7.5 through their APIs as planned | Tripo's v3 API (`v3.1-20260211`, image inline as a data URL) and Meshy's v2 API (`meshy-7.5`), both written from their docs and tested against a local mock | No keys were available. Meshy takes no seed, so a Meshy result is not reproducible from its license record. |
| `aes_geom::build` reads an `imported` map of meshes | It takes the asset `Registry`, and reports a registry file it cannot read as `GEO006` (2026-12-21) | Text3d needs font bytes as well as meshes, and the registry already checks each file against its pinned hash. |
| `Shape` holds a node's mesh and materials | It also holds each void cutter's pose and shape (`Shape.cutters`) | Anchors on a cutter address the cavity it left, so resolve needs the cutter where `build` put it. |
| Feature-edge bevel run after CSG and voids | A bevel widens the fillet of every primitive in the node, operands and cutters included; `GEO004` when a primitive is too small for it, `GEO005` on cycloramas and solidified assets | A Minkowski opening took about 10 s for a 450-triangle CSG result. Folding into fillets is exact and instant; the rims where operands meet stay sharp. |
| Text3d fillet | Lofted: the outline inset along its vertex miters in rings up a quarter circle, the fillet halved while a stroke would vanish (`GEO004`), `GEO005` if the rings do not close | The front edge is what the light catches; a stepped stack of offset extrusions would show its steps. |
| CSG operands placed anywhere | Operands are posed by their own `at(...)`; anything else sits at the CSG's origin | Every example builds CSG from centered or `at`-placed parts. |
| A physics shape for every node | `aes_geom::Collider`: a Solid as it is, an imported mesh as one convex hull per connected part | Gaps, overlap volumes and inside tests come from manifold; a hull per part is coarse only for a strongly concave part. |
| Example meshes from image-to-3D | `cargo xtask assets` builds stand-ins for `serum_bottle`, `phone_case_clear`, `headphones_over_ear` and `smartwatch` from primitives (DSL programs run through `aes_geom::build`, `License::Generated` by provider `xtask`), with one named part per piece | No provider keys here; the stand-ins keep the examples and tests runnable and swap out by ingesting a real mesh under the same key. |
| Fonts and HDRIs | `cargo xtask assets` downloads Pretendard Variable v1.3.9 (OFL; Text3d uses its default weight, 400) and Poly Haven's `studio_small_09` at 2k (CC0), each checked against a pinned blake3 | The look presets and text default name them; pins catch an upstream change before it reaches a render. |
| parley 0.14 for screen text | parley 0.13 with `parlance` held at 0.1.1, both without system fonts | parley 0.14 and parlance 0.1.2 need rustc 1.96; the toolchain here is 1.95. Only registry fonts, so a render never depends on the machine's fonts. |
| Slots and safe areas, each stage on its own | `aes_ir::Slot::anchor`, `TITLE_SAFE` (90 %) and `ACTION_SAFE` (93 %, SMPTE ST 2046-1) | Layout, the Frame constraint and the composition and text checks must agree on where a slot is. |
| `Encoder` writes the codec's defaults | ffmpeg reads planar float (`gbrapf32le`) and writes BT.709, matrix and tags | ffmpeg has no packed float RGBA input, and untagged H.264 decodes with BT.601 in most players. |
| `aes_scene::Transform` | `aes_scene` re-exports `aes_geom::Transform` | Seating (`aes_geom::seat`) and CSG already pose with it; two types for one transform would need conversions at every call. |
| parry3d (f32) for scene queries | `parry3d-f64`; the solver measures gaps between convex hulls with GJK, rays and seats use the real triangles | Positions are f64 throughout. Exact gaps from manifold took seconds per objective evaluation; hulls read a node inside another's concavity as touching, and the checks measure real gaps. |
| Soft constraints by one optimizer | Nelder–Mead from fixed defaults (azimuth 0, elevation 10°, the distance where the target fills half the frame height, offsets 0, yaw 0) for 100 steps per variable, restarted 4 times from its best point; penalties are dimensionless (misses over 1 cm, 2 % of the frame, 5 % of a size), with a weak pull to the defaults | Same input, same result, with no seed. One local search can miss a feasible but distant arrangement; SLV004 then names the constraints. |
| Depth bands | Fore is at least 10 % nearer than the camera target's center, back 10 % farther, mid between | At 20 %, the shipped `headphones_orbit` (a floor-standing orb at bottom left in front of a framed subject) had no solution: at 12° elevation such a node is at most about 16 % nearer. |
| What a group is seen and seated as | Its members placed with `at` (or not placed), merged in the group's frame | A group has no geometry of its own; members seated on something else move with that support, not the group. |
| Keys move nodes only | `camera_keys`, `light_keys`, `material_keys` and `sky_keys`, with a list of typed keys a parameter; keys that nothing reads (a lens under an orthographic camera) are an error | A product shot also zooms, dims and tints; each unit keeps its type. |
| Named curves only | A key may carry `bezier`, CSS's `cubic-bezier` handles into it; without one the clip's `curve` holds | Motion written for the web carries over exactly. |
| Renderers read `scene.look` | `Frame` holds the instant's lights, environment and keyed materials; `Resolved::materials` gives any node's | One place knows what is animated, and a long shot does not copy still materials every frame. |
| Pivot for `turn`, `pop` and `keys` scale | Where the node touches its support (the middle of its extreme against the surface), else its origin | A popping or turning product stays on its pedestal. |
| `grade(image, grade)` | `grade(image, grade, frame)` | Grain must change every frame, and nothing else in the call does. |
| A baked AgX LUT | AgX evaluated per pixel: ACEScg to linear Rec.709, Sobotka's inset and outset matrices, bwrensch's polynomial fit of the sigmoid (Punchy: power 1.35, saturation 1.4); the result is display-encoded, as AgX's sigmoid targets a 2.2 display | No LUT file to ship, version or interpolate; the fit's error is far below 8-bit steps. |
| White balance | Bradford adaptation from the blackbody chromaticity at `white_balance` (Kim et al.'s fit) to ACEScg's white; lights emit `aes_render::blackbody(kelvin)` | One definition of a kelvin value for lights and the grade, so a light at the white balance renders white. |
| `Image` alpha unstated | Premultiplied everywhere; the grade works on the color divided by alpha; PNG and ProRes 4444 are written straight, H.264 over black | A half-covered edge pixel went through AgX's curve at half its color, so cut-outs had a dark rim. |
| AgX is the only view transform | `Tonemap::Srgb`, no view transform; the presets keep AgX | AgX softens saturated colors, and a brand color or a web page has to match. Colors are exact under light at the white balance; a flat white surround is D65, which the 6500 K balance renders a little warm. |
| Perspective only | `Camera.projection`: perspective, or orthographic with the frame's height in meters. `CameraPose::half` is the one place that knows the frame's extent, for the solver, the checkers, both renderers and the glTF export | 2D compositions place 3D elements by pixels, which a lens cannot give at every depth. |
| Draft shading | Base color times a two-sided headlight; textures, transparency and emission left to production; a node is drawn once its opacity reaches one half; an HDRI surround reads as 18 % gray. The front, side and top views are orthographic and fit every node but cycloramas | The draft is for ids, depth and layout at loop speed (10–20 ms a view on lavapipe). |
| `draft(gpu, scene, t, ...)` | `draft(gpu, scene, frame, ...)`, with `Resolved::rest_frame` beside `Resolved::at` | Composition is checked on the solved rest pose: frame constraints describe it, and an orbit would otherwise move every subject off its slot. |
| Where composition and text are judged | Composition at rest; text at the last frame, where reveals have ended and the camera has settled. Subjects for the action-safe and merge checks are the camera target and framed nodes | A pedestal or backdrop may fill the frame; the subject may not. |
| Physics tolerances | Touching within 2 mm; overlap beyond 0.1 % of the smaller volume; an overlap with a node's own support is PHY003, any other PHY001, a recess none; z-fighting from 10 mm² of same-facing coplanar faces, sampled on 512 triangles | Seated nodes touch to float precision; a stand-in cube on a cube must not read as either error. |
| PHY006 sizes | A table of real heights by a word in the asset key (`headphones`, `phone`, `bottle`, ...), first match wins | Registry keys are free text; the table covers the products briefs name. |
| Motion thresholds | Overshoot over 15 %; a jerk is a velocity change over 90 % of the peak between two frames, velocities taken over 0.1 ms from one frame before the shot; the camera may sweep 3 % of the frame (or change distance 3 %) a frame; collisions sampled at 10 fps at most | Linear keys start, stop and turn at full speed in one frame; even a quick spring takes several. |
| Text thresholds | Cap height at least 2.5 % of the frame; WCAG contrast 4.5:1, or 3:1 from a cap height of 4 %, against the 10th or 90th percentile of the graded background, whichever is nearer the text; text may cover 2 % of the hero | A busy background is judged by its part closest to the text's lightness. |
| Depth band in the solver only | `aes_ir::DEPTH_BAND`, read by the solver and by CMP003 | The two must agree on what fore and back mean. |
| `production(gpu, scene, t, spp) -> Image` | `Tracer::new(gpu, scene, assets)` loads meshes, textures and the sky once; `Tracer::frame(t, spp)` brings poses, materials, lights and the camera. Both return `Result<_, String>` | Loading is the same work for every frame. The HDRI and textures live in the registry, and one that is missing, unreadable or larger than the GPU binds is an error, not a panic. |
| Light units unstated | UsdLux with `normalize` on: an area light's radiance is `2^exposure` over its area in m², a sun gives `2^exposure` of irradiance, both tinted by `blackbody(kelvin)`; azimuth turns from the rest camera's direction about the target's center at that frame | At 1.2 m an exposure-0 softbox lights white diffuse to about mid gray, so the presets' stops read as photographers mean them. |
| Shutter placement unstated | Centered on the frame's time | Keyframes land mid-smear, as Blender's default does. |
| One BVH over the scene | An SAH BVH (16 bins) a shape, built once, and one a frame over the instances, each bounded where its shutter-open and close poses put it; an instance's 3×4 matrix is interpolated between the two | Motion blur needs no refit, and a ray meets only the instances near it: 100 balls trace 8 times faster, three nodes as fast as a loop over them. |
| "the full OpenPBR model" | Stochastic layering: fuzz (Charlie, albedo taken as 0.25 when dimming the layers below), coat, F82-tint metal, dielectric GGX with exact Fresnel, Fujii Oren–Nayar, thin film (Airy, at 630/532/465 nm, metal IOR from F0), glass with Beer absorption and hero-channel dispersion (Cauchy through the Abbe number). Subsurface is a Lambert lobe of its color; `transmission_scatter`, `coat_darkening` and the coat's effect on the specular IOR are ignored | Each lobe is the spec's shape; the layering, subsurface and volumes are where the cost was. |
| Texture lookup unstated | An image multiplies its parameter's constant, as in glTF; it lies on the mesh's own UVs or is projected along the node's axes at `scale` repeats a meter; bilinear, repeating, no mips; base color and emission are sRGB Rec.709, other parameters raw, a one-number parameter reads the `channel` it names | GLBs come textured, with roughness and metalness in two channels of one image. `ae.mat.textured` sets the constant to 1, so a program's texture still stands for the whole value. |
| `read_glb` drops materials | `Registry::mesh` returns the file's materials and each triangle's; `file_materials` (default false) draws with them where neither `parts` nor the node's material does. An image inside a GLB is the image key `<mesh>#<number>` | Products arrive as textured GLBs. The default keeps the H1 conditions as they were. |
| Environment mapping unstated | Blender's equirect convention (glTF axes), halved until at most 2048 px wide, importance-sampled by luminance × solid angle | A bpy scene and ours light the same way from the same file. |
| Softboxes seen by the camera | Hidden from camera rays, seen in reflections | Studio softboxes sit off frame; a white card on screen is never wanted. |
| Default device limits | `Gpu::new` asks for the adapter's own limits | The tracer binds eleven storage buffers; the portable default is eight. |
| OIDN always on | The `oidn` feature, guided by the first hit's albedo (white through glass) and shading normal, which the tracer accumulates only with the feature | OIDN is a native library; the default build must not need it or pay for its guides. |
| `aes render` output unstated | Without `--spp`, `camera.png`, `front.png`, `side.png` and `top.png` of the rest pose into the `--out` directory, 960 px wide at the output's aspect, graded, the camera view with its overlays; with `--spp`, one traced frame every frame interval of the duration, graded and overlaid, encoded by extension (`.mp4` H.264, `.mov` ProRes 4444) | The rest pose is what the checks judge and the loop shows the model. |
| Commands find assets themselves | `--assets`, `assets/` by default, on every command that resolves; given more than once, the first registry with a key wins and ingest writes to the first | A project keeps its own files beside a shared set of fonts and HDRIs. |
| Ingest stores what it is given | `Registry::ingest` decodes the file the way the engine will, embedded images and part names included, and refuses what fails | A user's upload fails at upload, with its reason, not in the middle of a render. |
| One video, whole, from `aes render` | `--frame`, `--time` and `--frames` pick frames; the `--out` name picks a video, one PNG or a folder of them; `--json` reports each frame on stdout | A caller splits a shot over processes and follows them; `docs/cli.md` is the contract. |
| Cancelling a render unstated | Kill the process: a file has its own name only once it is whole, `.part` until then | No protocol to keep, and no cut-off video passes for a finished one. |
| `aes export` contents unstated | The rest pose: each node a glTF node with its world transform and mesh, materials through `Glb::material` (metallic-roughness and KHR extensions), and the camera; no lights, motion or text | KHR_lights_punctual has no area lights, and the bpy baseline exports its own scenes. |
| Each crate converting ACEScg itself | `aes_ir::AP1_TO_REC709` and `Rgb::to_rec709`/`from_rec709`, used by the grade, the tracer's HDRI and textures and glTF export | glTF, Blender, Poly Haven and PNG all hold linear Rec.709. |
| Claude client through the Rust SDK | The `anthropic` crate (0.3, in beta); each `Anthropic` blocks on a one-thread tokio runtime of its own. `OpenAiCompatible` stays on `ureq` | The SDK is async-only and `LlmClient` is synchronous. The SDK finds an `ant auth login` sign-in and tries 408, 409, 429 and 5xx twice more after `retry-after`. |
| `Anthropic` endpoint fixed | `Anthropic::new` takes an `anthropic::Client`; `from_env` reads `ANTHROPIC_BASE_URL` through the SDK | Proxies and the mock-server tests stand in for the API. |
| Credentials found at the first call | `aes agent` and `aes eval` list one model, which is free, before any work | The SDK looks credentials up lazily, and `direct` ends a program on a failed call, so a missing or expired sign-in would otherwise give empty takes. |
| Prompt caching unstated | Top-level `cache_control` on every Claude request; cache reads and writes count as input tokens against the budget | Repair turns resend the conversation so far. |
| Assistant turns echoed whole | Text only | Thinking blocks may be stripped from earlier turns; the loop keeps no tool calls. |
| `DslEngine::language` from `check` | Each public prelude function's header from its source, defaults that name module constants shown as their values, then its docstring's first line; ordered `CORE`, then those whose names the brief's words name, then by module. All of them since 2026-12-25, with the IR's classes after them; it was cut at 40 | The prelude source is what `check` reads. `CORE` adds `geo.asset` and `geo.stage` to the list the skeleton named: every product shot has both. |
| Budget split unstated | Each program may spend an equal share of what is left when it starts; the judge is not charged | One program cannot starve the others; both H1 conditions judge the same way. |
| Reply format unstated | Search/replace blocks, else the first fenced code block, else the whole reply, as the program; findings go back as the diagnostics' JSON then the four views | Models answer in either form; JSON is what `aes` already prints. |
| What a take is | Each program's best run by errors, then warnings, over its repairs and rewrites; edits that do not apply are not a run | A worse repair or rewrite must not lose a better program. |
| Ranking unstated | Takes without errors first, each group in the judge's order | The judge sees meaning and taste only; correctness comes from the engine. |
| Draft PNGs in the CLI | `aes_render::drafts`, `overlay` and `png`, shared by `aes render` and `Engine::attempt` | The loop sees exactly what `aes render` writes. |
| `aes agent` output unstated | `--out/<rank>/` holds `program.py`, `scene.json`, `diagnostics.json` and the view PNGs; the metrics go to stdout; `--turns` (16) and `--tokens` (2,000,000) set the budget | Each take stays inspectable. |
| How the bpy programs reach Blender | `blender --background --factory-startup --python-expr` with `blender/server.py`: one JSON request per stdin line, one JSON reply line on stdout, which the server takes for itself (Blender's own output goes to stderr); a program that dies or runs past 300 s restarts Blender and is BPY002 | Blender's C output is block-buffered, so a flush can end mid-line and swallow a reply written after it; a hung program must not stall the eval. The programs run with the user's rights, so Blender gets a container or VM. |
| The sidecar's fields | Render settings, every visible light on the last frame (kind, size, energy, color, position and direction in glTF axes), f-stop, uniform world, film transparency, view exposure and look, Blender version, and the losses only Blender sees | The exporter skips area lights (`export_lights=False` drops the others too, so one source holds them all). |
| glTF time base | The first animation sample is the first frame; frames step by 1/fps from it | Blender's exporter writes either absolute or slid times depending on version and options; the first sample is the first frame either way in `SCENE` mode with forced sampling. |
| Rest scale and shear | Each node's frame is the rotation and translation of its world transform (Gram–Schmidt from X); the remaining scale and shear is baked into its meshes, mirrored meshes with their faces turned | Exact at rest for any Blender transform; animated scale that is not uniform against rest is the `scale` loss. |
| Mesh keys of the bpy baseline | `bpy_` and the first 16 hex digits of the blake3 of the baked GLB; ingested once | Takes of one brief keep distinct meshes, and an unchanged mesh is stored once. |
| Light units | Sun exposure log2(W/m²); area log2(P/π); point and spot log2(P/4π²), each times the color's luminance after mapping Rec.709 white to `NEUTRAL_KELVIN`'s blackbody | Cycles' conventions as read from its sources; to be checked against a Blender render. White lights stay neutral under the neutral grade. |
| Camera loss | Noted when the view turns more than 1° off the aim point or rolls more than 1° on any frame, or the lens is not perspective; Blender adds lens animation and shift | An orbit about the aim reproduces every eye position; what it cannot hold is where the camera looks. |
| Blender version unstated | Blender 4.2 LTS, tested at 4.2.23 | 4.2.3's glTF exporter raises `KeyError` sampling a camera's data in `SCENE` animation mode, so no scene with a camera exports. |
| `eval/briefs/*.toml` | One JSON task file per suite (`eval/briefs.json`): `id`, `text`, `predicates`, and optional `reference` PNG, `start` and `goal` bpy programs, paths relative to the file | serde_json is already a dependency; one file per suite is what `aes eval` reads. |
| Edits from a start scene | `Brief::start`, a program in the backend's language: the brief comes with it and its run, and every program, rewrites included, begins as it | BlenderGym tasks are edits of a given scene. |
| The DSL condition's start | The bpy start program's scene, imported (`import_gltf`) and written by `aes_dsl::emit` in the IR's own classes: one statement per node, named by its id, after the nodes it holds, and one per distinct material, `DEFAULT_MATERIAL.replace(...)`. Since 2026-12-25 a start over 16 KiB is an outline of itself, `ae.edit("start")`, that its writer adds changes to; before, it was skipped in both conditions | Both conditions start from the same scene. Builder calls would read better but need an inverse for every builder; the IR classes round-trip exactly. Nested, BlenderGym's scenes spent 43 % of their bytes on indentation. The limit stays: BlenderGym's lighting rooms emit over 300 KB, more than an LLM turn should carry. |
| BlenderGym's metrics (photometric loss, CLIP) | `aes_agent::distance` from the best take to the goal scene: rest node positions (empty groups left out), camera eye and view direction, light exposure and direction | Both conditions' scenes are IR; pixel metrics would compare our renderer's frames with Blender's goal renders. An imported still camera aims at an empty group on the first surface its view ray meets: moving a box moved the goal's aim, and the DSL take, whose aim stays where the start put it, scored the move twice. |
| BlenderGym data in the repository | `eval/blendergym/fetch.sh` downloads it into a git-ignored folder and writes the task file; the subset is BlenderGym's own: placement and lighting instances 1 to 10 | BlenderGym states no license. Its programs expect their `.blend` open, so each gets an `open_mainfile` line first. All 20 start scenes import; 10 emit within 32 KiB and compile back to the same scene (placement 1–5, 7 KB; lighting 6–10, 9 KB) and 10 do not (placement 6–10, 58 KB; lighting 1–5, 241 KB). |
| `aes eval` report unstated | One JSON line per task and condition (best take's counts, clean takes, turns, tokens, goal distance), or one `skipped` line with what Blender gave back when a start or goal scene does not import | Lines stream while the eval runs; sums are a `jq` away. |
| `Gpu::new` takes what wgpu offers | The preferred adapter, else any other, that renders to the draft's float targets; else an error listing them all | A GL adapter without float color buffers (a machine with no Vulkan driver) failed in pipeline creation, a panic, not an error. |
| Blender's environment and scratch folder | Blender starts with an empty environment plus `PATH`, `HOME`, the temp and locale variables; it writes into a new 0700 folder with a random name, removed on drop. BlenderGym's zip is pinned to a dataset commit and its SHA-256 | LLM programs run there: they must not read the API keys, nor write through a folder or link another user planted in the temp folder, nor come from a changed zip. A sandbox (container, VM, `bwrap` behind `--blender`) is still the user's to set up. |
| Images inside a mesh file, in a scene | `<mesh key>#<n>` passes the asset check when the file has that image | A scene may put its own material on a product and keep the file's label. |
| Who may add to a registry | Any number of processes: `ingest` holds a lock on `registry.lock` from its read of `registry.json` to the rename, and files get their names whole | A web service starts one `aes` per upload; without the lock entries were lost without a word. |
| Meshes from anyone | `import` checks every accessor's type, count, stride and bounds before the gltf crate reads it | The crate panics on some malformed files and quietly leaves the data of others out. |
| A render that stops early | Only the thread that traced every frame gives the video its name; an `Encoder` dropped before `finish` kills ffmpeg and removes its `.part` | A lost GPU device panics inside wgpu. The closed channel looked like the end, and a cut-off video got its final name. |
| Frames in a duration | `Resolved::frames`: a duration less than a hundredth of a frame past a whole number of frames takes that number | N / fps is rarely exact in binary, and callers round it: 31/30 s made 32 frames. |
| Grading speed | Rows on every core, the blur three times along rows and three along columns turned into rows, PNGs at `Compression::Fast` | At 1080p on four cores the grade and PNG took 0.7 to 1.4 s a frame, more than a GPU needs to trace one; now 0.2 to 0.5 s, the pixels the same bit for bit. |
| Windows and macOS in CI | The same steps on all three systems, on the software or paravirtual adapter each runner has; text files are LF everywhere | Editors run on Windows GPUs. The goldens, the generated docs and the 32 KiB limit count bytes. |
| The editor's scenes land within 2 px of Chromium's | One scene a feature with the pixels Chromium drew once (`fixtures/comp`); `aes-comp`'s tests compare the area of each element on its worst frame | A box comes from the numbers in the scene: a wrong font or a missing shadow left it where it was. |
| Elements drawn where their `bbox` says | Moved by what Chromium rounds off the box's start: half a pixel for a centered side of odd length | Only real scenes had odd sizes; `odd_sizes` in `fixtures/comp` now does. |
| Backs of one-sided materials drawn | Hidden from the camera for Keepframe's models (`Tracer::hide_backs`), as in Three.js; an IR's stay | A flat logo turned around showed its back where Chromium shows nothing. |
| Letters compared as ink or no ink, 0.90 of it shared | Compared by shade, 0.85 shared; the next weight, one pixel of size or place score under 0.75 | A thin stroke is all edge: right letters scored 0.81 where a pixel fell on the other side of half. |
| Reference pictures with the machine's hinting | Drawn with `--font-render-hinting=none` | Hinting moves the labels of `ui` elements to whole pixels, differently from machine to machine. No other scene changed. |
| Reference pictures of clips | `reference.py` draws until two runs in a row are the same | One run in 20 caught a clip before the frame it was sent to was up. |
| Blurred shadows and glows from vello_cpu's Gaussian filter | Three box averages in `aes-comp`, as in Chromium | The bell curve reached farther: outside the letters a glow summed to 1.43 times Chromium's. |
| Gradients behind a scene | Computed pixel by pixel, as the nearest color | vello_cpu paints from a table of colors, up to 2/255 off where a gradient is slow. |
| The hemisphere light of Three.js | `Tracer::matte_sky`: the sky lights matte surfaces and shows in none that shine | As a plain sky it was reflected too, and lifted dark colors by 13 to 18 out of 255. |
| One frame after another | `Stage::play` draws as many frames at once as there are cores, and hands them on in order | Each frame depends on nothing but its number and its clips' pictures, which one thread decodes in order. |
| `aes agent` and `aes eval` wired only to `Anthropic` | `--provider` picks a row of `PROVIDERS` in `llm.rs`: a wire format (Anthropic Messages, OpenAI Chat Completions or Responses, Gemini), an address and key variables. `Endpoint::client` builds the client. Only `anthropic` has a default model, and `openai-compatible` reads no key variable unless `--api-key-env` names one | Most hosts speak Chat Completions, so a new one is a row, not a client. Model names go stale. `OPENAI_API_KEY` must not go to whatever server `--base-url` names, nor a key into argv. |
| `OpenAiCompatible` adds `/v1` to its base URL | Only to one without a path | OpenRouter and Groq serve the API under `/api/v1` and `/openai/v1`. |
| Textures only as image files | `Field`: a tree of noise, cells, waves, bricks, ramps and math that any material parameter, the relief or a displacement can follow; evaluated per ray hit in `field.wgsl` and per vertex in `aes_geom::field::eval` | Wood, stone, rust and tiles are functions in every 3D tool, and a model can write one but not paint an image. `tests/field.json` holds what Blender makes of each pattern, and a test compares the two implementations. |
| Shapes from primitives, CSG and files | Cone, icosphere, lathe, extrusion, sweep, loft, blob, polyhedron and scatter; `Node.modifiers` for subdivision, displacement, shell, mirror, twist, bend, taper and raised faces | Vases, bottles, cables and scales had to be meshes from outside. |
| Lights: sun, area and point, white by temperature | Spots, gels (`Light.color`), a light's own `position`, a backdrop only the camera sees; the camera has roll, shift and a lens of its own; `Scene.views` are more cameras | What a Blender or glTF scene can hold and the IR could not, it lost at import. |
| AgX and sRGB | Filmic too, and AgX as Blender draws it | Scenes made before Blender 4.0 are graded with Filmic. The AgX change moves middle gray from 0.50 to 0.46 in every render. |
| Every program is a whole scene | `Edits`: what to add, remove, move, stretch, recolor or relight of a scene given by name; `Edits::apply` makes the whole scene, `IR009` names what it does not have | A furnished room is hundreds of KB as a program. Changing one lamp in it should take one line, and cannot break the rest. |
| A changed Blender scene rendered here | `blend::patch` carries the difference between the start and the take back into Blender, which renders and saves it | The import loses modifiers, image textures and node trees nothing here can draw; what a take leaves alone keeps all of them. Motion, overlays, an HDRI and the grade past exposure and view stay behind. |
| The writer sees four drafts | It also sees the finished shot, path traced at up to 768 px (`Engine.photo`) | Drafts are lit from the camera: a change to a light, a material's gloss or a texture's relief did not show in them. |
| Every finding in every turn | Those the start already had are told once and not held against a take; past `TOLD` = 40 only their number by code | A room came with 607, 150 KB in a prompt, none of them what the brief was about. |
| Coplanar faces by a ray against every triangle; pattern colors at every triangle corner of every view; hulls and seats over every vertex of a mesh in every solver step | parry's tree for the rays, made when the first needs it; colors once a vertex, on every core, for all views; a hull over 2,048 points by its farthest in 2,048 directions; `Foot` holds the vertices that can touch the support; no search without constraints | Scenes with millions of triangles took minutes a turn. The findings and drafts of the examples and of a scene with 1.5 million triangles are the same, bit for bit; that scene's drafts went from 54 s to 12 s on a desktop. |
| `aes-dsl` only compiled 3D `Scene`; Keepframe `aes-comp` stopped at `/2` without groups, cameras, multi-shot timelines, audio, 2D VFX, kinetic text, dynamic UI or full 3D embed | `keepframe.scene/3` (`CompScene` in `aes-ir`, `ae.comp(...)` + `layer`/`audio`/`fx`/`ui` prelude in `aes-dsl`, `compile_file` with sandboxed sibling modules and 512 KiB `MAX_COMP_SOURCE`, real `Group`/precomp/2D camera/multi-shot transitions/track mattes/regional adjustments/2D VFX & shaders/kinetic text/Flex UI/cursor/particles/full `aes-ir::Scene` + live 2D texture embed in `aes-comp`, and FFmpeg `-filter_complex amix` audio muxing in `aes-media`) | Keepframe agents write `aes` directly for multi-shot 2D/2.5D/3D hybrid motion graphics while keeping 3D `ae.scene(...)`, all golden IRs, and `keepframe.scene/1 & /2` pixel-compatible. |
