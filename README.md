# aesthetic++

[![CI](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml/badge.svg)](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](https://github.com/westernbear/aesthetic-plusplus/blob/main/LICENSE)

A typed subset of Python for describing 3D product shots: geometry, placement, camera, light,
materials, motion, screen text and look. LLMs write the programs and people read them. The
compiler reports every error with its line, the expected type and the type it found, so a model
can repair its own program.

aesthetic++ is a research prototype. It tests one hypothesis: given the same model and the same
budget, an LLM working through this language, its checkers and a render-and-critique loop makes
better product hero shots than the same LLM writing Blender `bpy` directly.
[docs/architecture.md](https://github.com/westernbear/aesthetic-plusplus/blob/main/docs/architecture.md) describes the design, the roadmap and the evaluation.

## Status

| Part | State |
|---|---|
| Language front end (`aes-dsl`): lexer, parser, type checker, interpreter, IR-to-program emitter | Works. Every example compiles to its golden IR. |
| IR (`aes-ir`): types, canonical JSON, validation, diff | Works |
| Assets, geometry, scene resolution, checkers, media | Works. The example meshes are primitive stand-ins (`cargo xtask assets`). |
| Rendering: draft views, AgX grade, GPU path tracer | Works. Tested on lavapipe (software Vulkan); speed on a real GPU is unmeasured. |
| LLM loop (`aes-agent`): Anthropic, OpenAI, Gemini and OpenAI-compatible clients, repair, judge | Works against mock servers; not yet run against a real model's API. |
| bpy baseline: Blender over stdin, glTF import into the IR | Works with Blender 4.2.23 |
| CLI: `compile`, `validate`, `check`, `inspect`, `render`, `asset`, `export`, `diff`, `agent`, `eval` | Works |
| H1 evaluation: 30 briefs, BlenderGym placement and lighting subset | Runs end to end on BlenderGym ([below](#blendergym)); no H1 result yet. 10 of the 20 BlenderGym tasks fit the DSL's 32 KiB limit; `aes eval` skips the rest |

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

## Getting started

You need a stable Rust toolchain that supports edition 2024 (`rustup update stable`), cmake
(it builds manifold), a Vulkan driver (Mesa's lavapipe will do), and ffmpeg for video.

`cargo install aesthetic_plusplus` installs the command, `aes`. The examples are in this repository:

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

The bpy condition of `aes eval` needs Blender 4.2 LTS (`--blender`). It runs code the model writes
with your rights, so run it in a container or VM: Blender starts without this process's
environment, API keys included, but can still read your files and reach the network. `--blender`
also takes a wrapper script that starts Blender inside a sandbox such as `bwrap`.
`eval/blendergym/fetch.sh` fetches the BlenderGym subset into `eval/blendergym/data/tasks.json`.

### BlenderGym

`aes eval` ran the BlenderGym subset on 2026-12-23 with Blender 4.2.23 and Claude Code (Opus 5.6)
sitting in for the model: a local `openai-compatible` endpoint passed it each request and returned
what it wrote. This tests the pipeline. It is not evidence for or against H1:

- Each task was answered once, and the answer written in both languages, so the conditions could
  not differ by more than the import does. They agree to every digit shown.
- The answers came from measuring the reference image with scripts, which a model behind an API
  cannot do. The four takes of a task replay one conversation, and tokens were not counted.

| Task | Distance from the goal | Start scene | aesthetic++ | bpy |
|---|---|---|---|---|
| placement1 | the ball, cm | 139 | 2.4 | 2.4 |
| placement2 | | 167 | 2.4 | 2.4 |
| placement3 | | 78 | 2.4 | 2.4 |
| placement4 | | 131 | 14.6 | 14.6 |
| placement5 | | 87 | 16.8 | 16.8 |
| lighting6 | exposure, stops, mean of 5 lights | 0.51 | 1.12 | 1.12 |
| lighting7 | | 0.46 | 0.53 | 0.53 |
| lighting8 | | 1.09 | 0.52 | 0.52 |
| lighting9 | | 0.44 | 0.13 | 0.13 |
| lighting10 | | 1.28 | 1.58 | 1.58 |

What it showed:

- Placement works. In placement4 and placement5 the ball is under the table and ends 15 and 17 cm
  off, all of it along the view: the goals hold the ball 5 cm above the floor, and the answers put
  it on the floor, which looks the same from the camera.
- Lighting does not: three of five tasks ended further from the goal than they began. Draft views
  are lit from the camera, not by the scene's lights, so the loop shows the writer nothing of what
  it changed. The goals' pink lights also have no equal here, where a light has only a color
  temperature, and the distance leaves color out.
- No take was clean. The scenes come with 12 to 18 errors, nearly all parts that intersect
  (`PHY001`), and the brief forbids fixing them, so every take spends all its turns.
- placement6 to 10 (60 KiB as programs) and lighting1 to 5 (245 KiB) were skipped.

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
