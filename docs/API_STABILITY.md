# API stability

**Status: pre-1.0 (`scorium-rs` is at `0.1.3`).** This document describes how
the Rust *implementation's* API changes over time. It is unrelated to the
Scorium *language* version (`scorium-spec`'s `0.2.1`), which follows its own
scheme (`scorium-spec`'s `spec/00-overview.md`, "Versioning").

## What a version bump means here

Cargo/SemVer pre-1.0 rules apply literally: a `0.x` -> `0.(x+1)` bump MAY
break the public API of any crate in this workspace. A `0.x.y` -> `0.x.(y+1)`
patch bump MUST NOT break it. There is no "we'll be careful" gap between
those -- if a change is breaking, the minor version moves.

Each crate keeps its own `version.workspace = true` from `[workspace.package]`
in the root `Cargo.toml`; all first-party crates are released in lockstep as
one workspace version, so a breaking change in one crate (e.g. `scorium-lua`)
bumps the version consumers of *any* crate see, even `scorium-format` alone.

## Stability tiers

Not every crate has had equal exposure. Treat these differently when
deciding how tightly to pin a dependency:

- **Established** -- `scorium-core` (lex/parse/AST), `scorium-format`
  (canonical formatter), `scorium-lua` (evaluator + sandbox). Exercised by
  the full conformance corpus since `0.1.0`; changes here are usually
  additive or fixing a real conformance gap.
- **Newer, less exposed** -- `scorium-schema` (validation, including the
  `HeaderValidator` addition in this release), the `scorium` facade crate
  (`load_path`/`load_source`), and `scorium-cli`'s `--json` output shapes.
  Behavior is intentional and tested, but has had one real external
  consumer (AquaTTY) for a matter of days, not months.
- **Experimental** -- `scorium-lsp`. It is a first cut (syntax and
  evaluation diagnostics plus formatting; no host-schema-aware
  diagnostics, since there is no schema description format for a generic
  editor server to load); its request handling and initialization options
  should be expected to change as editor integration work continues.

`scorium.ast/1` (the `parse --json` syntax tree) and the `check --json`
diagnostic envelope are versioned independently as part of
[scorium-spec's tooling contract](https://github.com/Scorium-lang/scorium-spec/blob/main/tooling/README.md)
rather than by this crate's own version -- a `v1` contract is additive-only
by definition; a breaking change would ship as `v2` alongside `v1`, not
replace it silently.

## Deprecation policy

Before removing a public item:

1. Mark it `#[deprecated(since = "...", note = "...")]` pointing at its
   replacement.
2. Note the deprecation in `CHANGELOG.md` under `### Deprecated`.
3. Keep it working for at least one further minor version.
4. Remove it in a subsequent minor version, noted under `### Removed`.

A deprecation and its removal are never the same version bump, so
`cargo build` output gives at least one release cycle of warning before
code stops compiling.

## Upgrading

- Read `CHANGELOG.md`'s `### Added`/`### Changed`/`### Removed` sections for
  the versions between what you have and what you're moving to -- they are
  the authoritative diff, not this document.
- Pin an exact workspace version (`scorium-lua = "=0.1.3"`) if you want zero
  surprises pre-1.0; accept `^0.1` only if you're prepared to read the
  changelog before every `cargo update`.
- `cargo build --locked` in CI catches an unintended version bump from a
  loose `Cargo.lock` before it reaches production.
