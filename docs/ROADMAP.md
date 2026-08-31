# Roadmap

The cross-language roadmap lives in `scorium-spec/ROADMAP.md`. This document
records how the Rust implementation participates without presenting shared
work as a Rust-only feature.

## Status

`scorium-rs` implements language version `0.2.1` and passes all 56 shared
fixtures. It is the full-capability port: the language core, schema validator,
formatter, CLI, and sandboxed Lua runtime ship in the workspace.

## Delivered roadmap 1-6

1. The 56-fixture behavior baseline covers diagnostics, includes, schema, and
   Lua capability gates.
2. Rust behavior matches the JavaScript and Go ports; malformed escapes found
   during parity work now produce the specified diagnostic.
3. `scorium check --json` and `scorium parse --json` implement tooling contract
   v1, including UTF-16 editor ranges and the portable syntax tree.
4. The `scorium` facade crate provides `load`, `load_with_runtime`, and
   `load_source_with_runtime` while re-exporting the lower-level layers.
5. `scorium-lsp` provides live syntax diagnostics and canonical formatting
   without evaluating code during editing.
6. AquaTTY exercises the matching Go behavior in a real host; Lua was not
   needed for that configuration workflow.

## Next evidence gates

- Add schema-aware LSP diagnostics only when hosts have a stable way to expose
  their application schema to the server.
- Add virtual or asynchronous include resolution when a concrete host cannot
  use filesystem loading.
- Publish API migration guidance before 1.0 once the high-level loader has
  seen more than one real integration.

Host-pluggable literal syntax, a schema file language, generic iteration, more
string escapes, and deeper comment retention remain deferred. They require a
user workflow and a spec revision with fixtures, not an implementation-only
experiment.

## Non-goals

Scorium is not a general-purpose language, a JSON replacement, plain Lua with
different punctuation, or a format tied to one application.
