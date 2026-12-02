# Changelog

All notable changes to Scorium are recorded here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
once it reaches 1.0. Until then, the public API may change between minor
versions.

## [Unreleased]

### Security

- New whole-evaluation limits from spec sections 3 and 6:
  `RuntimeOptions::max_eval_steps` (default 10,000,000; one step per loop
  iteration and per `fn` or host function call, raising
  `scorium::eval::step_budget_exceeded`), `max_string_bytes` (16 MiB per
  string value, `scorium::eval::string_size_exceeded`) and
  `max_list_items` (1,000,000 per list, `scorium::eval::list_size_exceeded`).
  The step budget stops programs such as a doubly recursive `fn` that do
  exponential work inside the loop and call-depth limits.
- `script { }` blocks run in an environment built from the spec's Lua profile
  allowlist. Before this, `dofile` and `loadfile` were reachable and could
  read any file the host process could read. `warn`, `string.dump`,
  `string.pack`/`packsize`/`unpack`, `math.random`, `math.randomseed`,
  `math.deg`/`rad`, and the Lua 5.3 compatibility math functions are gone
  too; `utf8` is added. String methods (`("x"):dump`) use the same
  restricted `string` table.
- A script can no longer catch its own instruction-budget or memory-limit
  error with `pcall` or `xpcall` and loop forever. Exhaustion is latched and
  re-raised until the block ends.
- Lua pattern matching (`string.find`, `match`, `gmatch`, `gsub`) and the
  element loops in `table.move`, `table.insert`, and `table.remove` count
  against the script instruction budget. A backtracking pattern or a huge
  `table.move` used to run unbounded inside a single VM instruction.
- The include symlink check no longer fails open for a relative base
  directory. `scorium eval main.scor` passed an empty base directory, the
  canonicalization failed, and a symlink pointing outside the directory was
  followed. Base directories are made absolute first, and canonicalization
  failures deny the include.
- Include containment is checked against one root for the whole
  evaluation, the entry document's directory (spec section 6). Before, each
  included file was checked against its own directory, so a nested include
  could climb out of the project one level at a time.
  `allow_parent_traversal = true` now allows `..` only between directories
  inside that root; absolute paths and symlink escapes stay denied. A
  missing target is checked through its nearest existing parent directory.
  A base directory of `/` works.

### Fixed

- Recursion in the parser, evaluator and formatter grows its stack on
  demand (new dependency: `stacker`), so any configured
  `max_function_call_depth` or nesting limit works without overflowing
  the native stack. Before, about 4000 nested `fn` calls overflowed an
  8 MiB stack in a release build, and debug builds needed more than a
  2 MiB thread for the default nesting limit. Dropping a deeply nested
  syntax tree no longer recurses on the native stack either.
- `scorium-lsp` percent-decodes `file://` URIs, so includes resolve for
  documents in folders with spaces or other escaped characters. A message
  with a huge `Content-Length` is skipped instead of allocated. An error
  inside an included file is reported on the `include` statement of the
  open document, naming the file, instead of at the included file's line
  and column. `EvalError` gains `include_site` for this.
- `scorium parse --json` and `scorium eval --json` print one JSON value on
  failure too: the `check --json` object with `ok: false` and the
  diagnostics, instead of human-readable text.
- Deeply nested input (`((((...))))` thousands deep, long unary chains,
  deeply nested nodes) raises the new `scorium::parse::nesting_too_deep`
  instead of overflowing the stack and aborting the process. The limit
  defaults to 256 levels; `scorium_core::parse_with_nesting_limit` and
  `RuntimeOptions::max_nesting_depth` set it. Binary operands count, so
  `1 + 2 + 3` uses two levels.
- `scorium fmt` follows spec section 4: a unary operand that is itself an
  operator expression keeps its parentheses (`-(-1)`, `not (not x)`, and
  `- -y` prints as `-(-y)` instead of the comment `--y`); a comparison
  operand of a comparison keeps its parentheses on both sides; floats and
  duration amounts print the shortest round-trip digits without exponent
  notation, and durations are no longer clamped to the `i64` range
  (`10000000000000000000ms` used to print as `9223372036854775807ms`);
  colors print in upper case; comments after the last item of a block
  are kept; and the output never starts with a blank line.
- Function parameters and `for` loop variables are no longer reassigned by
  a `name = value` item; it emits a leaf, as the spec requires. Only
  `local` bindings are reassigned.
- A `for` loop whose start, stop and step are all integers runs in exact
  64-bit arithmetic (`for i = 9007199254740993, 9007199254740993` runs
  once) and ends instead of overflowing when the next value would leave
  the `Int` range.
- Parsing follows spec section 1. Only one item per line: `a = 1 b = 2`
  and `f() f()` are `scorium::parse::unexpected_token`. A bare `return`
  never takes its value from the next line, and `return }` works.
  Comparisons do not chain (`1 < 2 < 3` is an error). Postfix chains work
  on any primary (`c.darken(0.5).lighten(0.5)`, `(c).darken(1)`), and a
  list can be an operand (`[1] ~= nil`). `$a-b` interpolates the variable
  `a-b`.
- Lexing follows the spec's word rules (section 1). `.5` is a float and
  `.5s` a duration; `5.`, `5.s` and `1.2.3s` are bare strings instead of
  numbers. `1==2` and `a==b` are `scorium::lex::squeezed_operator`. A `'`
  outside a `script { }` body is `scorium::lex::unexpected_char`. A `#`
  after a complete value is a comment even before hex digits
  (`x = 1 #ffffff`).
- An integer literal above the `i64` range raises the new
  `scorium::lex::integer_out_of_range` instead of silently becoming a bare
  string, including in lists and headers. `-9223372036854775808` is out of
  range too, since the minus is an operator.
- Script `print` no longer writes to the host's stdout, where it corrupted
  `check --json` output and the `scorium-lsp` message stream. Each call is
  one message in the new `EvalOutput::log` (`LoadedScorium::log`), capped
  at 1000 messages or 64 KiB per evaluation; `Runtime::take_log` returns
  the messages of a failed evaluation. The CLI writes them to stderr.

## [0.1.4] - 2026-08-31

### Added

- Tooling contract v1 support: `check --json` diagnostics with UTF-16 ranges
  and a portable `parse --json` syntax tree shared with JavaScript and Go.
- The high-level `scorium` facade crate for file/source loading.
- `scorium-lsp`, providing live diagnostics (syntax, then evaluation once
  syntax is valid -- undefined interpolation, unknown functions, division
  by zero, include failures, sandbox-limit overruns) and canonical
  whole-document formatting. No host-schema-aware diagnostics, since there
  is no schema description format for a generic editor server to load.
- The expanded 56-fixture Scorium `0.2.1` conformance corpus, including schema
  and explicit capability cases.
- `docs/API_STABILITY.md`, documenting stability tiers, the deprecation
  policy, and upgrade guidance ahead of `1.0`.
- `IncludeResolver`, letting a host override `include "..."` resolution for
  content that isn't (only) on local disk. `include_policy`'s containment
  checks still apply when no resolver is set (the default, unchanged
  behavior).

### Fixed

- Invalid quoted-string escapes are rejected with
  `scorium::lex::unexpected_char` instead of being accepted silently.
- Schema header validation and deterministic missing-required-key ordering now
  match the other ports.

## [0.1.3] - 2026-08-30

### Added
- `scorium eval --json` prints the evaluated tree as tagged-value JSON,
  using the same encoding as `scorium-spec`'s conformance fixtures
  (`conformance/README.md`), instead of only the human-readable outline.
- `scorium fmt --check` now prints a line diff of what would change, not
  just that the file isn't formatted.

### Fixed
- Removed `scorium::include::cycle`, a diagnostic variant that was defined
  but never actually raised anywhere in the evaluator --
  `scorium::eval::include_cycle` is the real, only include-cycle code, as
  `scorium-spec`'s diagnostics document already noted. Removed its stale
  row from `docs/DIAGNOSTICS.md` too.

### Changed
- Future GitHub Release notes are copied from the matching version section of
  this changelog.
- `COMMERCIAL.md`'s reselling/redistribution wording now matches
  `scorium-js`'s and `scorium-spec`'s (any Scorium package registry, not
  just crates.io).
- `docs/LANGUAGE.md`'s section numbering now matches `scorium-js`'s guide
  exactly (Comments and formatting is `§11`, Security limitations is `§12`
  in both).

## [0.1.2] - 2026-08-30

### Added
- A native Rust runner for all 34 stable Scorium `0.2.0` conformance fixtures,
  covering values, evaluation, diagnostics, formatting, and sandbox limits.
- The stable conformance corpus is vendored for deterministic offline CI runs,
  with an environment-variable override for testing a specification checkout.

### Changed
- Documentation now identifies Scorium `0.2.0` as the supported stable
  language contract.

### Fixed
- Reject `return` outside a Scorium function with the stable
  `scorium::eval::return_outside_function` diagnostic.
- Propagate function returns through nested node and include bodies without
  emitting a partially evaluated node.

## [0.1.1] - 2026-08-30

### Added
- Package-specific READMEs for all five published crates, included in each
  crates.io archive.
- Automated crates.io publishing through a crate-scoped GitHub Actions secret
  after formatting, clippy, tests, build, CLI smoke tests, and a RustSec
  dependency audit pass.
- Automatic `v<workspace-version>` Git tags and GitHub Releases after every
  successful new-version publish.

### Changed
- Repository and package metadata now use the canonical
  `Scorium-lang/scorium-rs` URL.
- Release workflows pin third-party actions to immutable commits, avoid
  persisted checkout credentials and dependency build scripts during
  publishing, and wait for registry-index propagation between crates.

## [0.1.0] - 2026-08-08

### Added
- `scorium-core`: source handling, byte-offset spans, lexer, parser, AST,
  typed literal values (integers, floats, booleans, nil, strings, lists,
  colors, durations), and syntax diagnostics rendered with `miette`.
- `scorium-lua`: sandboxed evaluation runtime built on `mlua` (Lua 5.4,
  vendored). The Lua state exposes only `math`, `string`, and `table`.
  Direct statement interpretation for `if`/`elseif`/`else`, numeric `for`,
  `while`, `fn`, `local`, and `return`. `script { }` blocks run as real Lua.
  Variable definition (`@name`), bare-string `$name` interpolation, plain
  identifiers in expressions, sibling-leaf access, color methods
  (`darken`/`lighten`/`alpha`), arithmetic, comparison, and boolean
  operators. Includes with cycle detection and configurable path policy.
  One host registry shared by the expression and `script` surfaces. Loop and
  instruction budgets as sandbox limits.
- `scorium-schema`: builder API for declaring valid nodes and keys, expected
  value types, required keys, duplicate-key policies, unknown-node/key
  handling, and Levenshtein-based typo suggestions. Custom-type extension
  point for host-defined validation.
- `scorium-format`: canonical formatter rendering straight from the AST,
  with idempotent output, four-space indentation, comment preservation
  (leading and one trailing per item), and byte-for-byte `script { }` bodies.
- `scorium` command-line tool with `check`, `parse`, `fmt`, `fmt --check`,
  and `eval` subcommands.
- `examples/embedding/`, a complete parse + evaluate + validate example that
  registers a host value and a host function and validates against a schema.
- Example `.scor` files: `basic.scor`, `variables.scor`, `conditions.scor`,
  `loops.scor`.
- Project legal and branding files: `LICENSE` (PolyForm Strict 1.0.0),
  `COMMERCIAL.md`, `TRADEMARKS.md`, `CONTRIBUTING.md`,
  `CONTRIBUTION_PERMISSION.md`, `CONTRIBUTOR_TERMS.md`, `SECURITY.md`.
- Project documentation under `docs/`: language guide, grammar, embedding,
  diagnostics, security model, licensing, and roadmap.
- CI workflow running `cargo fmt --check`, `cargo clippy`, `cargo test`, and
  `cargo build` across the workspace.

### Fixed
- Preserve expression grouping when formatting, so `scorium fmt` cannot
  change precedence or associativity.
- Enforce include containment for absolute paths, `..` components, and
  symlink escapes under the default policy.
- Expose registered native and Lua host functions inside isolated
  `script { }` environments without leaking global or library mutations.
- Report integer overflow instead of wrapping or panicking, and compare
  mixed integers/floats without precision loss.
- Bound Lua memory and recursive Scorium function depth.
- Preserve text following interpolated Unicode variable names.
- Treat `script { }` contents as raw Lua during lexing, including compact
  operators and Lua long-bracket strings/comments containing braces.

### Notes
- Scorium is source-available under PolyForm Strict 1.0.0 and is **not**
  OSI-approved open source. See `docs/LICENSING.md`.

[Unreleased]: https://github.com/Scorium-lang/scorium-rs/compare/v0.1.4...HEAD
[0.1.4]: https://github.com/Scorium-lang/scorium-rs/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/Scorium-lang/scorium-rs/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Scorium-lang/scorium-rs/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Scorium-lang/scorium-rs/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Scorium-lang/scorium-rs/releases/tag/v0.1.0
