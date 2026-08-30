# Roadmap

What Scorium does today, and what is planned. This document separates
**implemented** from **deferred** so it does not advertise features that do
not exist yet.

---

## Status

The stable Scorium language contract is `0.2.0`, and this implementation
passes all 34 shared conformance fixtures. The language core, sandboxed
evaluator, schema validator, canonical formatter, and CLI (`check`, `parse`,
`fmt`, `eval`) ship. The Rust crates are pre-1.0, so their public APIs may
change between minor versions.

---

## Implemented

### Language
- Nodes (with optional headers), leaves, nested nodes.
- Typed values: integers, floats, booleans, nil, bare/quoted strings, lists,
  colors (`#RRGGBB` / `#RRGGBBAA`), durations (`ms`/`s`/`m`).
- Variables: `@name` definition, `$name` bare-string interpolation, plain
  `name` references, sibling-leaf access in a node body.
- Expressions: arithmetic, comparison, boolean, unary; function calls; color
  methods (`darken`/`lighten`/`alpha`).
- Control flow: `if`/`elseif`/`else`, numeric `for` (with optional step),
  `while`, `local`, `return`, `fn`.
- `script { }` raw Lua under the sandbox.
- `include` with cycle detection and host path policy.
- Comments: `#`, `--`, and `--[[ ]]` block comments.

### Tooling
- `scorium` CLI: `check`, `parse`, `fmt`, `fmt --check` (with a line diff),
  `eval` (human-readable outline or `--json` tagged-value output).
- Canonical formatter, idempotent by construction, comment-preserving (at
  the documented granularity).
- Diagnostics through `miette`: spans, carets, typo suggestions.
- An offline shared-spec conformance runner covering 34/34 stable `0.2.0`
  fixtures.

### Integration
- `scorium-core` (parse, AST, values), `scorium-lua` (sandboxed runtime),
  `scorium-schema` (validation), `scorium-format` (formatter).
- Host value and host function registration through one shared registry.
- Host-defined custom validation types (`CustomType`).
- Runtime options for loop budget, instruction budget, and include policy.

---

## Deferred

These are not in this version. They are intended directions, not promises.

### Language
- **Host-pluggable literal *syntax*.** Today a host can add a `CustomType`
  that *validates* an already-parsed value; it cannot add a new token shape
  the lexer parses directly (for example a bespoke `10MB` byte-size literal).
- **Generic `for` over tables/iterators.** Only the numeric `for` is
  supported at the statement level. (`script { }` blocks can still use
  Lua's full generic `for` against `math`/`string`/`table`.)
- **More string escapes** (`\u{...}`, `\xNN`).
- **Nested block comments** and comment tracking inside expressions/lists.

### Schema
- **Schema file format.** Schemas are built in Rust today. A `.scor`-based
  schema language is deliberately deferred until there is a concrete need for
  one -- inventing an unstable schema language without a use case is not
  worth the churn.
- **Header validation helpers** beyond the host-defined `CustomType` path.

### Tooling
- **LSP / language server** (hover, completion, go-to-definition, diagnostics
  in the editor).
- **JSON output for `parse`** (today it prints the human-readable `Debug`
  tree; `eval --json` already exists, but the AST has no established
  cross-implementation JSON encoding to reuse the way conformance's
  tagged-value scheme covers evaluated entries).

### Ecosystem
- **More host functions** is the host's job, not Scorium's; a small
  optional "standard host function pack" (string formatting, math helpers)
  could be offered as a separate crate.
- **Versioning and migration guidance** once the API stabilises past 1.0.

---

## Non-goals

Scorium is deliberately **not** trying to be:

- a general-purpose programming language;
- a replacement for JSON as a machine-interchange format;
- plain Lua with cosmetic syntax;
- tied to any single application, compositor, desktop, or operating system.

If a feature would push Scorium toward one of these, it probably does not
belong in the core.
