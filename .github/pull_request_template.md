## What and why

<!-- What this changes and the problem it solves. Link the issue: "Closes #123". -->

## Checklist

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass.
- [ ] A language change updates `docs/frontend-spec.md`, and each new rule has a row in `crates/aes-dsl/tests/stages.rs`.
- [ ] A prelude or builder change regenerates the goldens it affects.
- [ ] A design decision is recorded in the decision log of `docs/architecture.md`.
