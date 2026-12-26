# aesthetic++

[![CI](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml/badge.svg)](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](https://github.com/westernbear/aesthetic-plusplus/blob/main/LICENSE)

A typed subset of Python for describing 3D product shots (`ae.scene`) and multi-shot 2D/2.5D/3D
hybrid motion-graphics compositions (`ae.comp`): geometry, placement, camera, light, materials,
motion, kinetic typography, reactive UI, shaders, transitions, audio and look. LLMs write the
programs and people read them. The compiler reports every error with its line, the expected type
and the type it found, so a model can repair its own program.

aesthetic++ is a research prototype. It tests one hypothesis: given the same model and the same
budget, an LLM working through this language, its checkers and a render-and-critique loop makes
better product hero shots than the same LLM writing Blender `bpy` directly.
[docs/architecture.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/architecture.md) describes the design, the roadmap and the evaluation.

## Status

| Part | State |
|---|---|
| Language front end (`aes-dsl`): lexer, parser, type checker, interpreter, IR-to-program emitter | Works. Compiles 3D `ae.scene` (32 KiB single-file sandbox) and multi-file 2D/2.5D/3D `ae.comp` (`keepframe.scene/3`, up to 512 KiB). |
| IR (`aes-ir`): 3D `Scene` + 2D/hybrid `CompScene` (`keepframe.scene/3`), canonical JSON, validation, diff | Works |
| 2D/2.5D/3D hybrid compositor (`aes-comp`): `keepframe.scene/1–3`, multi-shot transitions, 2D camera, groups/viewports, mattes/VFX/shaders, kinetic text, Flex/Grid UI, cursor, particles, embedded `ae.scene` + live 2D textures, FFmpeg audio muxing | Works. Verified by 22 Chromium pixel-parity tests and v3 regression/CLI tests. |
| Assets, geometry, scene resolution, checkers, media | Works. The example meshes are primitive stand-ins (`cargo xtask assets`). |
| Rendering: draft views, AgX grade, GPU path tracer | Works. Tested on lavapipe (software Vulkan); speed on a real GPU is unmeasured. |
| LLM loop (`aes-agent`): Anthropic, OpenAI, Gemini and OpenAI-compatible clients, repair, judge | Works against mock servers; not yet run against a real model's API. |
| Blender: the bpy baseline over stdin, import into the IR, changes carried back into a `.blend` | Works with Blender 3.6.23 and 4.2.23 |
| CLI: `compile`, `validate`, `check`, `inspect`, `render`, `asset`, `export`, `diff`, `agent`, `eval` | Works |
| H1 evaluation: 30 briefs, all five BlenderGym categories | Runs end to end; no H1 result yet; BlenderGym on ten tasks only, behind plain `bpy` ([below](#blendergym)) |

## A program

From [examples/serum_reveal.py](https://github.com/westernbear/aesthetic-plusplus/blob/main/examples/serum_reveal.py):

```python
import aesthetic as ae
from aesthetic.units import cm, deg, s

stage = ae.geo.stage("stage", material=ae.mat.plastic("#d9d4cc", roughness=0.6))
pedestal = ae.place_on(ae.geo.round_box("pedestal", size=(cm(30), cm(12), cm(30)), fillet=cm(1.5)), stage)
hero = ae.place_on(ae.geo.asset("hero", "serum_bottle", height=cm(14)), pedestal)
cam = ae.cam.shot("cam", target=hero)
hit = ae.motion.cue("hit", at=s(0.8))

scene = ae.scene(
    "main",
    nodes=[stage, pedestal, hero],
    camera=cam,
    constraints=[ae.frame(hero, slot="third_left", depth="mid", size=0.55)],
    markers=[hit],
    motion=ae.par(
        ae.motion.orbit("drift", cam, by=deg(25), driver=ae.motion.ease(s(4))),
        ae.sync(ae.motion.rise("intro", hero, by=cm(4)), hit),
    ),
    look=ae.presets.hero(),
)
```

For multi-shot 2D/2.5D/3D motion graphics (`keepframe.scene/3`), bind `ae.comp(...)` to `scene`
(local sibling `.py` modules such as `theme.py` can be imported):

```python
import aesthetic as ae
from aesthetic.comp import bg_color, key, track, tracks
from aesthetic.layer import font, text
from aesthetic.audio import track as audio_track

s0 = ae.shot(
    "hero",
    frames=60,
    background=bg_color("#0b0c10"),
    elements=[
        text(
            "title",
            "aesthetic++",
            600,
            96,
            font_spec=font("Inter", size_px=72, weight=700, source="bundled"),
            color="#f5f6f7",
            tracks=tracks(x=track([key(0, 340.0)]), y=track([key(0, 312.0)])),
        ),
    ],
)
scene = ae.comp("reel", size=(1280, 720), fps=30.0, shots=[s0], audio=[audio_track("bgm", "bgm.wav")])
```

## Getting started

You need a stable Rust toolchain that supports edition 2024 (`rustup update stable`), cmake
(it builds manifold), a Vulkan driver (Mesa's lavapipe will do), and ffmpeg for video.

`cargo install aesthetic_plusplus --version 0.0.3 --locked` installs the command, `aes`. The examples are in this repository:

```sh
git clone https://github.com/westernbear/aesthetic-plusplus.git
cd aesthetic-plusplus
cargo build
cargo run -q --bin aes -- compile examples/serum_reveal.py
```

`compile` prints the scene's IR as JSON. A program with errors prints a JSON array of
diagnostics instead and exits with 1. One of those for
[examples/invalid/type_errors.py](https://github.com/westernbear/aesthetic-plusplus/blob/main/examples/invalid/type_errors.py):

```json
{"code":"DSL001","severity":"error","at":null,"line":11,"message":"`replace` has no parameter `lense`","expected":null,"actual":null,"hint":"did you mean `lens`?"}
```

`aes validate <ir.json>` checks an IR file, and `aes diff <before.json> <after.json>` lists the
nodes and sections that differ.

To render, first fill the asset registry, `assets/`, with the example meshes, font and HDRI:

```sh
cargo xtask assets
cargo run -q --bin aes -- compile examples/serum_reveal.py > serum.json
cargo run -q --bin aes -- render serum.json --out views/            # four draft views as PNG
cargo run -q --bin aes -- render serum.json --out serum.mp4 --spp 64  # path-traced video
cargo run -q --bin aes -- render serum.json --out frames/ --spp 64  # PNGs with alpha
cargo run -q --bin aes -- render reel.py --out reel.mp4            # direct ae.comp render (+ audio)
cargo run -q --bin aes -- export serum.json --out serum.glb
```

`aes agent <brief.txt> --out takes/` directs a brief, and `aes eval eval/briefs.json` runs the H1
evaluation: each brief under both conditions with the same budget, one JSON line per brief and
condition. Both ask Claude unless `--provider` names another API, and check the endpoint and its
key before any work:

| `--provider` | API | Key |
|---|---|---|
| `anthropic` (default) | Anthropic Messages | `ant auth login`, or `ANTHROPIC_API_KEY` |
| `openai` | OpenAI Chat Completions | `OPENAI_API_KEY` |
| `openai-responses` | OpenAI Responses | `OPENAI_API_KEY` |
| `gemini` | Gemini `generateContent` | `GEMINI_API_KEY` or `GOOGLE_API_KEY` |
| `openrouter`, `deepseek`, `xai`, `groq`, `together` | Chat Completions | `OPENROUTER_API_KEY`, `DEEPSEEK_API_KEY`, `XAI_API_KEY`, `GROQ_API_KEY`, `TOGETHER_API_KEY` |
| `ollama` | Chat Completions at `http://localhost:11434/v1` | none |
| `openai-compatible` | Chat Completions at `--base-url` | none, or the variable `--api-key-env` names |

Every provider but `anthropic` needs `--model`, and the model must take images: the loop shows it
draft views. `--base-url`, or a variable such as `OPENAI_BASE_URL`, points a provider at another
server, and `--api-key-env` names another variable to read the key from:

```sh
aes agent brief.txt --out takes/ --provider gemini --model <model>
aes eval eval/briefs.json --provider openai-compatible --base-url http://localhost:8000 --model <model>
```

The bpy condition of `aes eval` needs Blender, 3.6 or 4.2 LTS (`--blender`). It runs code the model writes
with your rights, so run it in a container or VM: Blender starts without this process's
environment, API keys included, but can still read your files and reach the network. `--blender`
also takes a wrapper script that starts Blender inside a sandbox such as `bwrap`.
`eval/blendergym/fetch.sh` fetches BlenderGym into `eval/blendergym/data/tasks.json`.

### BlenderGym

[BlenderGym](https://blendergym.github.io) (CVPR 2025) asks a model to change a Blender scene until it
looks like a goal picture. `fetch.sh` makes a task file of all five of its categories, `aes eval
--renders` renders the answers in its own cameras, and `score.py` computes its two picture scores:

```sh
aes eval eval/blendergym/data/tasks.json --blender <Blender 3.6> --renders out/ --provider openai --model <model>
uv run eval/blendergym/score.py out/
```

**On ten tasks, aesthetic++ came out behind plain `bpy`.** The run of 2026-12-25 took commit 64c9ffe and
two tasks a category, drawn by a fixed seed from those not used in development. Both conditions had the
same model and the same 16 turns. Lower is better, and 0 is the goal's own picture:

| Mean of two tasks | Start PL | aesthetic++ PL | `bpy` PL | Start N-CLIP | aesthetic++ N-CLIP | `bpy` N-CLIP |
|---|---|---|---|---|---|---|
| Blend shape | 0.00795 | 0.00007 | 0.00013 | 0.01207 | 0.00070 | 0.00050 |
| Placement | 0.00206 | 0.00079 | 0.00017 | 0.01849 | 0.00820 | 0.00198 |
| Geometry | 0.10986 | 0.01384 | 0.01091 | 0.06980 | 0.03048 | 0.02102 |
| Lighting | 0.02508 | 0.00099 | 0.00100 | 0.03841 | 0.00202 | 0.00265 |
| Material | 0.04808 | 0.02966 | 0.00067 | 0.06327 | 0.02346 | 0.01000 |

- Ten tasks of 280, run once, are too few to rank anything, or to set beside the published leaderboard.
- The model was Claude Opus 5.6 through Claude Code without tools, not the bare API.
- The Chamfer distance, BlenderGym's third score, is not computed.
- The run met a bug: each time a scene was rendered again, an object or light the program moves was moved
  once more from where it last stood. It spoiled the placement pictures, and may have touched the
  lighting ones. It is fixed since, on scenes of this project's own; the scores above are from before.
- Geometry and material tasks change a few numbers in a node program. `bpy` starts from that program;
  aesthetic++ starts from its result and has to rebuild it.

This project does not tune for the benchmark: no part of the loop computes its scores or sees a goal
scene, and nothing is special to its tasks. Its files were opened during development, though. The
settings of all 38 scene files and the pictures of 29 start scenes were read to find what the importer
lacked (Blender 3.6, Filmic, a backdrop, the choice of UV map, relief strength), and three slow or
overlong steps of the loop were found on its rooms. The goals were compared with the answers of a trial
run on 2026-12-23 (ten placement and lighting tasks) and of the run above, which is how missing light
colors and the bug above came up; they were not used otherwise. So a score of this project on BlenderGym
is not one on unseen data.

## Documentation

- [docs/language-spec.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/language-spec.md): the language as a program writer sees it, and
  where each rule lives.
- [docs/frontend-spec.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/frontend-spec.md): the definition of the language: grammar, types,
  evaluation, IR.
- [docs/cli.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/cli.md): using `aes` from another program: its options, JSON, files and exit
  codes, with a textured GLB on a transparent ground as the example.
- [docs/errors.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/errors.md): every diagnostic code, generated from the source.
- [docs/architecture.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/architecture.md): crates, data flow, the agent loop, the roadmap and
  the decision log.

## Getting help and contributing

Ask questions and report bugs in [issues](https://github.com/westernbear/aesthetic-plusplus/issues).
Report vulnerabilities privately, as [SECURITY.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/SECURITY.md) describes.
[CONTRIBUTING.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/CONTRIBUTING.md) covers setup, the checks CI runs, and how to change the
language. Everyone taking part follows the [code of conduct](https://github.com/westernbear/aesthetic-plusplus/blob/main/CODE_OF_CONDUCT.md).

Maintained by [westernbear](https://github.com/westernbear).

## License

aesthetic++ is free software, licensed under the GNU General Public License, version 3 or (at
your option) any later version. See [LICENSE](https://github.com/westernbear/aesthetic-plusplus/blob/main/LICENSE).
