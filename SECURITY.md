# Security policy

## Supported versions

aesthetic++ has no releases yet. Fixes land on `main` only.

## Reporting a vulnerability

Do not open a public issue. Report it privately on GitHub:
[Report a vulnerability](https://github.com/westernbear/aesthetic-plusplus/security/advisories/new).
Only the maintainer can read the report. Include the program or file that triggers it, the command
you ran, and what it lets an attacker do.

## Scope

`aes compile` runs programs that an LLM wrote, so it treats every program as untrusted. A program
can only build values: the language has no file, network or process access. Its imports are limited
to `aesthetic` and `math`, and limits on source length, nesting, types, steps, call depth and value size bound every compile
(`DSL004`, listed in [the spec](docs/frontend-spec.md#11-decisions)).
In scope, for example:

- a program that reads or writes anything outside its own values;
- a program that hangs, crashes or exhausts memory despite the limits;
- an IR file that makes `aes validate` or `aes diff` do the same.
