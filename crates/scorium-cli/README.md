<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-cli

[![crates.io](https://img.shields.io/crates/v/scorium-cli?style=flat-square&color=8EDDFF)](https://crates.io/crates/scorium-cli)
[![Source Available](https://img.shields.io/badge/source-available-8EDDFF?style=flat-square)](https://github.com/Scorium-lang/scorium-rs/blob/main/LICENSE)

The `scorium` command-line interface for checking, inspecting, evaluating,
and canonically formatting
[Scorium configuration files](https://github.com/Scorium-lang/scorium-rs).

## Install

```bash
cargo install scorium-cli
```

The installed executable is named `scorium`.

## Commands

```text
scorium check <file>        parse and evaluate; report diagnostics
scorium parse <file>        print the parsed syntax tree
scorium fmt <file>          format a file in place
scorium fmt --check <file>  fail if a file is not canonically formatted
scorium eval <file>         print the evaluated configuration tree
```

Examples:

```bash
scorium check settings.scor
scorium fmt --check settings.scor
scorium fmt settings.scor
scorium eval settings.scor
```

`check` and `eval` use the generic sandboxed runtime. Variables,
expressions, control flow, functions, includes, and `script { }` work, but
application-specific host functions and schema validation require embedding
the library crates.

See the [language guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/LANGUAGE.md),
[diagnostics](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/DIAGNOSTICS.md),
and [embedding guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/EMBEDDING.md).

## Licensing

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).

Scorium is source-available under PolyForm Strict 1.0.0, not OSI-approved
open source. Commercial use requires a written agreement. See the
[repository licensing documents](https://github.com/Scorium-lang/scorium-rs#licensing).
