# aesthetic++

[![CI](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml/badge.svg)](https://github.com/westernbear/aesthetic-plusplus/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

A typed subset of Python for describing 3D product shots: geometry, placement, camera, light,
materials, motion, screen text and look. LLMs write the programs and people read them. The
compiler reports every error with its line, the expected type and the type it found, so a model
can repair its own program.

aesthetic++ is a research prototype. It tests one hypothesis: given the same model and the same
budget, an LLM working through this language, its checkers and a render-and-critique loop makes
better product hero shots than the same LLM writing Blender `bpy` directly.
[docs/architecture.md](docs/architecture.md) describes the design, the roadmap and the evaluation.

## Status

| Part | State |
|---|---|
| Language front end (`aes-dsl`): lexer, parser, type checker, interpreter | Works. Every example compiles to its golden IR. |
| IR (`aes-ir`): types, canonical JSON, validation, diff | Works |
| CLI: `aes compile`, `aes validate`, `aes diff` | Works |
| Scene resolution, geometry, rendering, checkers, media, assets, the LLM loop | Skeleton: types and signatures, bodies are `todo!()` |
| CLI: `aes render`, `aes export`, `aes agent`, `aes eval` | Not yet |

## A program

From [examples/serum_reveal.py](examples/serum_reveal.py):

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

You need a stable Rust toolchain that supports edition 2024 (`rustup update stable`).

```sh
git clone https://github.com/westernbear/aesthetic-plusplus.git
cd aesthetic-plusplus
cargo build
cargo run -q -p aes -- compile examples/serum_reveal.py
```

`compile` prints the scene's IR as JSON. A program with errors prints a JSON array of
diagnostics instead and exits with 1. One of those for
[examples/invalid/type_errors.py](examples/invalid/type_errors.py):

```json
{"code":"DSL001","severity":"error","at":null,"line":11,"message":"`replace` has no parameter `lense`","expected":null,"actual":null,"hint":"did you mean `lens`?"}
```

`aes validate <ir.json>` checks an IR file, and `aes diff <before.json> <after.json>` lists the
nodes and sections that differ.

## Documentation

- [docs/language-spec.md](docs/language-spec.md): the language as a program writer sees it, and
  where each rule lives.
- [docs/frontend-spec.md](docs/frontend-spec.md): the definition of the language: grammar, types,
  evaluation, IR.
- [docs/errors.md](docs/errors.md): every diagnostic code, generated from the source.
- [docs/architecture.md](docs/architecture.md): crates, data flow, the agent loop, the roadmap and
  the decision log.

## Getting help and contributing

Ask questions and report bugs in [issues](https://github.com/westernbear/aesthetic-plusplus/issues).
Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.
[CONTRIBUTING.md](CONTRIBUTING.md) covers setup, the checks CI runs, and how to change the
language. Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

Maintained by [westernbear](https://github.com/westernbear).

## License

aesthetic++ is free software, licensed under the GNU General Public License, version 3 or (at
your option) any later version. See [LICENSE](LICENSE).
