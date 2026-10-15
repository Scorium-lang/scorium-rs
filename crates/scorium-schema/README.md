<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-schema

[![crates.io](https://img.shields.io/crates/v/scorium-schema?style=flat-square&color=8EDDFF)](https://crates.io/crates/scorium-schema)
[![docs.rs](https://img.shields.io/docsrs/scorium-schema?style=flat-square&color=8EDDFF)](https://docs.rs/scorium-schema)
[![Source Available](https://img.shields.io/badge/source-available-8EDDFF?style=flat-square)](https://github.com/Scorium-lang/scorium-rs/blob/main/LICENSE)

Schema construction and validation for evaluated
[Scorium configuration](https://github.com/Scorium-lang/scorium-rs). A host
declares accepted nodes, keys, headers, and value types through a Rust builder
API, then validates the ordered entry tree produced by `scorium-lua`.

## Usage

```bash
cargo add scorium-schema
```

```rust
use scorium_schema::{NodeSchema, Schema, ValueType};

let schema = Schema::builder()
    .node(
        "server",
        NodeSchema::builder()
            .required_key("host", ValueType::String)
            .required_key("port", ValueType::Integer)
            .key("timeout", ValueType::Duration)
            .build(),
    )
    .build();

// After parsing and evaluating:
// let result = schema.validate(&output.entries);
// for report in result.reports(&source) {
//     eprintln!("{report:?}");
// }
# let _ = schema;
```

Validation collects every problem rather than stopping at the first. It
supports:

- required and optional keys;
- built-in and list value types;
- host-defined `CustomType` validators;
- duplicate-key policies;
- header validation;
- unknown-node and unknown-key diagnostics with typo suggestions.

There is deliberately no `.scor` schema file format yet. See the
[embedding guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/EMBEDDING.md#4-validate-against-a-schema)
and [roadmap](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/ROADMAP.md).

## Licensing

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).

Scorium is source-available under PolyForm Strict 1.0.0, not OSI-approved
open source. Commercial use requires a written agreement. See the
[repository licensing documents](https://github.com/Scorium-lang/scorium-rs#licensing).
