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
| LLM loop (`aes-agent`): Claude and OpenAI-compatible clients, repair, judge | Works against mock servers; not yet run against a real model. |
| bpy baseline: Blender over stdin, glTF import into the IR | Works with Blender 4.2.23 |
| CLI: `compile`, `validate`, `check`, `inspect`, `render`, `asset`, `export`, `diff`, `agent`, `eval` | Works |
| H1 evaluation: 30 briefs, BlenderGym placement and lighting subset | Ready to run; no results yet. 10 of the 20 BlenderGym tasks fit the DSL's 32 KiB limit; `aes eval` skips the rest |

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

`aes agent <brief.txt> --out takes/` directs a brief with Claude. Sign in with `ant auth login`,
or set `ANTHROPIC_API_KEY`; both commands check the credential before any work. `aes eval eval/briefs.json` runs the H1 evaluation: each brief under
both conditions with the same budget, one JSON line per brief and condition. The bpy condition
needs Blender 4.2 LTS (`--blender`). It runs code the model writes with your rights, so run it
in a container or VM: Blender starts without this process's environment, API keys included, but
can still read your files and reach the network. `--blender` also takes a wrapper script that
starts Blender inside a sandbox such as `bwrap`. `eval/blendergym/fetch.sh` fetches the BlenderGym subset into
`eval/blendergym/data/tasks.json`.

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
