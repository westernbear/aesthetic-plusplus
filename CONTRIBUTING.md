# Contributing to aesthetic++

Thanks for helping. aesthetic++ is a research prototype with one maintainer. For anything larger
than a small fix, open an issue first, so we can agree on the change before you write it.

## Reporting bugs and asking for features

Use the issue forms. A bug report needs the smallest program or IR file that shows the problem,
the command you ran with its full output, and what you expected. Report security problems
privately instead: see [SECURITY.md](SECURITY.md).

## Setting up

Install a stable Rust toolchain (edition 2024), then run the checks CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Changing the language

- [docs/frontend-spec.md](docs/frontend-spec.md) defines the language. Change it in the same pull
  request as the code. Give each new rule a row in `crates/aes-dsl/tests/stages.rs`.
- The goldens pin what every program compiles to. After changing the prelude
  (`crates/aes-dsl/python/aesthetic/`) or a builder, regenerate the goldens that change, and check
  the new scene by hand before committing it:

  ```sh
  cargo run -q --bin aes -- compile examples/serum_reveal.py > examples/golden/serum_reveal.json
  cargo run -q --bin aes -- compile crates/aes-dsl/tests/every_builder.py > crates/aes-dsl/tests/every_builder.json
  ```

  The test compares canonical JSON, so the file's formatting does not matter.
- Diagnostic codes are declared with `aes_ir::codes!`. After adding or changing one, run
  `cargo xtask gen` to regenerate [docs/errors.md](docs/errors.md); a test fails while it is stale.

## How the code is written

- Keep one copy of every rule and value. If two places must change together, make one of them use
  the other.
- No wrappers that only pass calls through, and no options for things that never vary.
- A comment says why, not what the code does.
- Write a test only if it can catch a real bug, and test behavior rather than internals.
- Record design decisions in the decision log of [docs/architecture.md](docs/architecture.md).

## Pull requests

Keep each pull request to one topic, explain what it changes and why, and link its issue. CI must
pass before it is merged.

By contributing, you agree that your contributions are licensed under the project's license,
GPL-3.0-or-later.
