<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup-light.svg">
    <img src="https://raw.githubusercontent.com/Scorium-lang/scorium-rs/main/assets/brand/lockup.svg" alt="Scorium - Rust implementation (RS)" width="360">
  </picture>
</p>

# scorium-lua

[![crates.io](https://img.shields.io/crates/v/scorium-lua?style=flat-square&color=8EDDFF)](https://crates.io/crates/scorium-lua)
[![docs.rs](https://img.shields.io/docsrs/scorium-lua?style=flat-square&color=8EDDFF)](https://docs.rs/scorium-lua)
[![Source Available](https://img.shields.io/badge/source-available-8EDDFF?style=flat-square)](https://github.com/Scorium-lang/scorium-rs/blob/main/LICENSE)

The sandboxed evaluator for the
[Scorium configuration language](https://github.com/Scorium-lang/scorium-rs).
It evaluates a `scorium-core` document into an ordered entry tree, interprets
Scorium control flow, resolves includes, and runs raw `script { }` blocks in
a restricted vendored Lua 5.4 runtime.

## Usage

```bash
cargo add scorium-core scorium-lua
```

```rust
use std::path::Path;

use scorium_core::{parse, Source, Value};
use scorium_lua::Runtime;

let source = Source::new("settings.scor", "workers = double(4)\n");
let document = parse(&source)?;

let mut runtime = Runtime::new()?;
runtime.register_function("double", |args| match args.first() {
    Some(Value::Int(value)) => Ok(Value::Int(value * 2)),
    _ => Err("double() expects one integer".into()),
});

let output = runtime.evaluate(&document, &source, Path::new("."))?;
assert_eq!(output.entries.len(), 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Sandbox

The Lua state exposes `math`, `string`, and `table`, but not `io`, `os`,
`package`, `debug`, process spawning, filesystem APIs, or networking.
`RuntimeOptions` controls:

- total Scorium loop iterations;
- Scorium function-call depth;
- Lua instructions per script block;
- Lua-owned memory;
- include enablement and path traversal.

Host functions are explicit capabilities and can exceed the sandbox if the
host implements them dangerously. See the complete
[security model](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/SECURITY.md)
and [embedding guide](https://github.com/Scorium-lang/scorium-rs/blob/main/docs/EMBEDDING.md).

## Licensing

Logo artwork by [Fi3w0](https://github.com/Fi3w0) is licensed under
[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/); see the
[artwork license](https://github.com/Scorium-lang/scorium-rs/blob/main/assets/brand/LICENSE).

Scorium is source-available under PolyForm Strict 1.0.0, not OSI-approved
open source. Commercial use requires a written agreement. See the
[repository licensing documents](https://github.com/Scorium-lang/scorium-rs#licensing).
