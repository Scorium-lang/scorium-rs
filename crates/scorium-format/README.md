<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-format

[![crates.io](https://img.shields.io/crates/v/scorium-format?style=flat-square&color=8EDDFF)](https://crates.io/crates/scorium-format)
[![docs.rs](https://img.shields.io/docsrs/scorium-format?style=flat-square&color=8EDDFF)](https://docs.rs/scorium-format)
[![Source Available](https://img.shields.io/badge/source-available-8EDDFF?style=flat-square)](https://github.com/Scorium-lang/scorium-rs/blob/main/LICENSE)

The canonical formatter for the
[Scorium configuration language](https://github.com/Scorium-lang/scorium-rs).
It prints directly from `scorium-core`'s AST, making output deterministic and
idempotent.

## Usage

```bash
cargo add scorium-core scorium-format
```

```rust
use scorium_core::{parse, Source};
use scorium_format::{format, format_with, FormatOptions};

let source = Source::new("settings.scor", "server{\nport=8080\n}\n");
let document = parse(&source)?;

let canonical = format(&document);
let two_spaces = format_with(&document, &FormatOptions { indent_width: 2 });

assert!(canonical.contains("    port = 8080"));
assert!(two_spaces.contains("  port = 8080"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The formatter:

- normalizes spacing, indentation, comments, and final newlines;
- preserves parentheses where they affect expression meaning;
- preserves raw `script { }` bodies byte-for-byte;
- preserves leading and one same-line trailing comment per item;
- does not preserve comments embedded inside expressions, lists, or calls.

See the [formatter behavior](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/LANGUAGE.md#comments)
and [embedding guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/EMBEDDING.md#5-format).

## Licensing

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).

Scorium is source-available under PolyForm Strict 1.0.0, not OSI-approved
open source. Commercial use requires a written agreement. See the
[repository licensing documents](https://github.com/Scorium-lang/scorium-rs#licensing).
