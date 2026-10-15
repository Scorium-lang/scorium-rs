<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-core

[![crates.io](https://img.shields.io/crates/v/scorium-core?style=flat-square&color=8EDDFF)](https://crates.io/crates/scorium-core)
[![docs.rs](https://img.shields.io/docsrs/scorium-core?style=flat-square&color=8EDDFF)](https://docs.rs/scorium-core)
[![Source Available](https://img.shields.io/badge/source-available-8EDDFF?style=flat-square)](https://github.com/Scorium-lang/scorium-rs/blob/main/LICENSE)

The application-independent foundation of the
[Scorium configuration language](https://github.com/Scorium-lang/scorium-rs):
source text, byte spans, lexer, parser, AST, typed values, and syntax
diagnostics.

Use this crate when an application needs to inspect Scorium syntax without
evaluating it, or as the shared foundation for the evaluator, formatter, and
schema crates.

## Usage

```bash
cargo add scorium-core
```

```rust
use scorium_core::{parse, Source};

let source = Source::new("settings.scor", "port = 8080\nenabled = true\n");
let document = parse(&source)?;

for item in &document.items {
    println!("{item:#?}");
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Parsing never evaluates expressions or reads included files. It returns a
typed syntax tree and `SyntaxError` diagnostics with source spans.

## Public surface

- `Source`, `Span`, and `Spanned` for source-aware processing;
- `parse` and `Document` for syntax trees;
- `Value`, `ColorValue`, `DurationValue`, and `DurationUnit`;
- public `ast`, `entry`, `lexer`, `parser`, `token`, and `diagnostic`
  modules for advanced integrations.

See the [language guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/LANGUAGE.md),
[grammar](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/GRAMMAR.md),
and [embedding guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/EMBEDDING.md).

## Licensing

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).

Scorium is source-available under PolyForm Strict 1.0.0, not OSI-approved
open source. Personal, educational, hobby, and local noncommercial use is
allowed; commercial use requires a written agreement. See the
[repository licensing documents](https://github.com/Scorium-lang/scorium-rs#licensing).
