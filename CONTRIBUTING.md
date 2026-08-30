# Contributing to Scorium

Thank you for your interest in contributing to Scorium. This document covers
the practical side of contributing. The legal side is covered in
[CONTRIBUTION_PERMISSION.md](./CONTRIBUTION_PERMISSION.md) and
[CONTRIBUTOR_TERMS.md](./CONTRIBUTOR_TERMS.md); please read both before
opening a pull request.

## Project status and scope

Scorium is a young project. The core language (lexer, parser, AST, typed
values, diagnostics), the sandboxed evaluator (control flow, includes, host
registry), the schema validator, and the canonical formatter are implemented
and tested. See [docs/ROADMAP.md](./docs/ROADMAP.md) for what is planned.

Good first contributions:

- Bug fixes with a regression test.
- New test fixtures that exercise documented behavior.
- Documentation improvements.
- Performance work on the lexer/parser hot paths.
- Clearer diagnostic messages.

Please open an issue before large feature work, so the design can be agreed
before you invest time in it.

## How to contribute

1. Fork the repository on GitHub (this is explicitly permitted by
   [CONTRIBUTION_PERMISSION.md](./CONTRIBUTION_PERMISSION.md)).
2. Create a branch whose primary purpose is preparing a contribution back to
   the official project.
3. Make your change. Match the surrounding style; keep modules focused.
4. Add or update tests. Do not weaken tests to make the build pass.
5. Make sure everything passes (see "Verification" below).
6. Open a pull request describing what changed and why.

## Verification

Before submitting, run from the repository root:

```bash
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --all-features
```

All four must pass. The CI workflow enforces the same.

The workspace test command also runs all 34 vendored stable Scorium `0.2.0`
conformance fixtures. Set `SCORIUM_SPEC_FIXTURES` to a specification
checkout's `conformance/v0.2.0` directory to test that corpus instead.

## Maintainer release process

All five public crates share the workspace version in `Cargo.toml`. Update
that version, refresh the matching workspace package versions in
`Cargo.lock`, and move the release notes into a non-empty
`## [<workspace-version>] - YYYY-MM-DD` section in `CHANGELOG.md`, then merge
or push the release commit to `main`. Once formatting, clippy, tests, the
workspace build, and CLI smoke tests pass, CI compares the workspace version
with every version already on crates.io. It publishes only crates whose
workspace version is newer, in dependency order; equal versions are skipped
and version downgrades fail. A separate RustSec audit must also pass before
the publish job can start. After every pending crate publishes successfully,
CI creates the matching `v<workspace-version>` Git tag and GitHub Release at
the exact release commit. The GitHub Release body is copied from that
version's changelog section; a missing or empty section fails release
creation. Documentation-only pushes and unchanged versions do not create
tags or releases.

Publishing uses the crates.io API token stored in the GitHub Actions secret
`SCORIUM`. The token must have publish access to:

- `scorium-core`
- `scorium-format`
- `scorium-lua`
- `scorium-schema`
- `scorium-cli`

Use a crates.io token restricted to these five crates and give it the shortest
practical expiry. Rotate it immediately if it may have been exposed. Never
write the token into repository files, logs, command arguments, or artifacts.

The publish job has GitHub `contents: write` only so it can create the
version tag and Release after crates.io succeeds. Checkout never persists
that GitHub token. The `SCORIUM` secret is injected only into the
`cargo publish` step as `CARGO_REGISTRY_TOKEN`.

For release hardening, every GitHub Action is pinned to an immutable commit
and checkout does not persist GitHub credentials. The authenticated step uses
Cargo's `--no-verify` option because compilation, tests, and locked dependency
checks have already passed; this prevents dependency build scripts from
running while the publishing credential is present. CI publishes in
dependency order and waits for each new crate version to appear in crates.io's
public sparse index before publishing the next dependent crate.

## Code quality expectations

- **Stable Rust.** The workspace targets a minimum Rust version declared in
  the root `Cargo.toml`. Avoid nightly-only features.
- **No `unwrap()` in library code** unless the invariant is provable and
  documented; prefer explicit error handling.
- **No unsafe code** unless strictly necessary and documented.
- **No type-error suppression** (`as any` does not apply; never use
  `unwrap_or` to hide a real failure, etc.).
- **Documented public APIs.** Every public item carries a doc comment.
- **Small modules.** Prefer focused files over oversized ones.
- **Clippy-clean and rustfmt-clean.**
- **Deterministic tests.** No network, no reliance on wall-clock time, no
  hidden filesystem assumptions beyond a writable temp directory.

## Tests

Tests live alongside the code (`crates/*/tests/`) and as a doctest in
`scorium-schema`. Crate-specific fixtures are under `tests/fixtures/`; the
shared language corpus is under
`crates/scorium-lua/tests/fixtures/conformance/v0.2.0/`. When you add a
feature, add a test that fails without it.

## Commit messages and history

Write clear commit messages in the imperative mood ("add color darken
method", not "added"). Keep history readable; the maintainers may squash or
rebase before merging.

## Licensing of contributions

By submitting a pull request, you agree to
[CONTRIBUTOR_TERMS.md](./CONTRIBUTOR_TERMS.md), which grants @fi3w0 the
rights needed to maintain, distribute, relicense, and commercially license
Scorium. Scorium is source-available under PolyForm Strict 1.0.0; it is **not
OSI-approved open source**, and contributors must be comfortable with that.

## Conduct

Be kind and technical. Assume good faith. Critique the work, not the person.

---

**Legal notice.** These contribution instructions are initial project terms.
They have not been reviewed by a lawyer.
