<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-lsp

A small stdio language server for `.scor` files. It publishes stable Scorium
diagnostics (syntax first, then evaluation once syntax is valid) and provides
canonical whole-document formatting.

Evaluation runs with no host functions, host values, or application schema
registered -- it only catches errors the language itself defines: undefined
`$name` interpolation, unknown function calls, division by zero, `include`
failures, sandbox-limit overruns, and `script {}` bodies (run through the
same sandboxed Lua state `scorium`/`scorium-lua` hosts use -- no `io`, `os`,
`package`, `debug`, process, or network access). It does not know whether a
bare identifier a real host would resolve via a registered value or function
is "supposed" to be undefined here, so that case is silently not flagged
rather than reported as a false positive.

Host-specific schema validation is deliberately out of scope: there is no
schema file format for a generic editor server to load (see
`scorium-schema`'s own doc comment), and inventing one just for this would
recreate exactly the schema-description problem the project has declined to
solve without a concrete need. An embedding application validates against
its own schema explicitly, the same as it always has.

## Artwork license

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).
