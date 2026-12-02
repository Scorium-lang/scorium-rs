# Security Model

Scorium is designed to evaluate configuration from sources that are trusted
enough to *configure* an application but not trusted to run arbitrary code.
This document describes the sandbox, what it forbids, and the host's
responsibilities.

---

## Threat model

A `.scor` file author should be able to express configuration, including
loops, conditions, and functions, **without** gaining the ability to:

- read or write files;
- spawn processes or execute commands;
- open network connections;
- load native modules;
- read arbitrary environment variables;
- consume unbounded CPU or memory.

Anything beyond configuration is a **capability the host grants
explicitly**.

---

## The sandbox

### The Lua state

`script { }` blocks run against an `mlua` (Lua 5.4, vendored) state opened
with **only** these standard libraries:

| Exposed | `math`, `string`, `table` |
| --- | --- |
| **Removed entirely** | `io`, `os`, `package`, `debug`, `loadfile`, `dofile`, `require`, `loadlib` |

There is no `os.execute`, no `io.open`, no `package.loadlib`, no
`debug.getregistry`. Each block's environment is built from an explicit
allowlist, not by removing names from the full set of globals:

| Allowed | |
| --- | --- |
| Base | `assert error ipairs next pairs pcall print rawequal rawget rawlen rawset select setmetatable tonumber tostring type xpcall _G _VERSION` |
| `string` | `byte char find format gmatch gsub len lower match rep reverse sub upper` |
| `table` | `concat insert move pack remove sort unpack` |
| `math` | `abs acos asin atan ceil cos exp floor fmod huge log max maxinteger min mininteger modf pi sin sqrt tan tointeger type ult` |
| `utf8` | `char charpattern codepoint codes len offset` |

This is the Lua profile allowlist from the spec (section 6).

Everything else is unreachable, including `load`, `loadfile`, `dofile`,
`collectgarbage`, `getmetatable`, `warn`, `string.dump`, `string.pack`,
`math.random`, and the Lua 5.3 compatibility math functions. The state's
shared `string` table, which strings reach through their metatable
(`("").dump`), is cut down to the same allowlist. The host-registered values and functions in scope
are added on top. `print` never reaches the host's stdout or stderr: each call
becomes one message in `EvalOutput::log` (the log sink), which the CLI
writes to stderr.

### Resource limits

| Limit | Default | Controlled by |
| --- | --- | --- |
| Total loop iterations per evaluation | 1,000,000 | `RuntimeOptions::max_loop_iterations` |
| Evaluation steps (loop iterations plus `fn` and host function calls) | 10,000,000 | `RuntimeOptions::max_eval_steps` |
| UTF-8 bytes in one string value | 16 MiB | `RuntimeOptions::max_string_bytes` |
| Items in one list value | 1,000,000 | `RuntimeOptions::max_list_items` |
| Syntax nesting depth | 256 | `RuntimeOptions::max_nesting_depth` |
| Nested Scorium `fn` calls | 256 | `RuntimeOptions::max_function_call_depth` |
| Lua VM instructions per `script { }` block | 50,000,000 | `RuntimeOptions::max_script_instructions` |
| Lua-owned memory per runtime | 64 MiB | `RuntimeOptions::max_lua_memory_bytes` |

The instruction limit is enforced by an instruction-counting hook that fires
on every 1000th VM instruction; exceeding it raises a `script_error`.
Exhaustion is terminal: the script's `pcall` and `xpcall` are wrapped so
they re-raise the budget error instead of letting the script swallow it and
keep running. A hit memory limit is latched and re-raised the same way.

Some library functions do their work inside a single VM instruction, out of
the hook's sight. `string.find`, `string.match`, `string.gmatch`, and
`string.gsub` therefore use a port of Lua's pattern matcher that charges
every matching step to the same budget (a backtracking pattern can
otherwise run for hours), and `table.move`, `table.insert`, and
`table.remove` charge the length of their element-shifting loops before
running. The
loop limit is checked once per iteration and raises `loop_budget_exceeded`.
The call-depth limit prevents recursive Scorium functions from overflowing
the host's Rust stack.
Lua's allocator enforces the memory limit across strings, tables, and
compiled chunks; allocation failure is reported as a `script_error`.

### Includes

`include "..."` is mediated by the host's `IncludePolicy`:

- `enabled` (default `true`) -- the host can turn includes off entirely.
- `allow_parent_traversal` (default `false`) -- when `false`, `..` path
  components are rejected. Setting it to `true` allows `..` to move
  between directories inside the include root, never out of it. Absolute
  paths are always rejected.
- The include root is the entry document's directory and stays the same
  for the whole evaluation: an included file resolves its own includes
  from its own directory, but containment is always checked against the
  root.
- Containment is checked on canonical paths, so a symlink cannot leave
  the root either. A relative or empty root (a bare `main.scor` on the
  command line) is made absolute first. A missing target is checked
  through its nearest existing parent directory: inside the root the
  include fails with `include_io`, outside it is denied. Any other
  canonicalization failure denies the include.
- Include **cycles** are detected and reported with the full include chain.
- Relative paths resolve against the including file's directory.

---

## What a `.scor` file cannot do

- **Filesystem.** No `io`, no file reads/writes, no `loadfile`/`dofile`.
- **Processes.** No `os.execute`, no `os.exit` impact on the host, no
  process spawning.
- **Network.** No sockets, no HTTP, no DNS.
- **Native modules.** No `require`, no `package.loadlib`.
- **Environment.** No `os.getenv`.
- **Debug.** No `debug` library -- no registry or metatable tampering.
- **Unbounded loops.** Both `for`/`while` and `script { }` Lua loops are
  bounded.

---

## Host responsibility

The sandbox caps what a `.scor` file can do **on its own**. It does not cap
what a `.scor` file can ask the **host** to do. A host that registers

```rust
runtime.register_function("shell", |args| {
    /* run a command */
});
```

has handed the config file a shell capability. That is the host's choice, and
the host owns the consequences.

Guidance:

- **Register only safe functions.** Treat every registered function as a
  capability you are granting the config file.
- **Prefer pure functions.** Functions that compute a value from their
  arguments are safe by construction.
- **Tighten include policy for untrusted input.** Start from
  `IncludePolicy::default()` or disable includes.
- **Evaluate in a disposable context** if you accept truly untrusted
  configuration, in case of a panic from a parser bug.

---

## Reporting vulnerabilities

See the root [`SECURITY.md`](../SECURITY.md) for how to report a
vulnerability privately. In short: do **not** open a public issue for a
security problem; use the project's private security contact.

In scope for the security policy:

- Any way a `.scor` file escapes the sandbox (files, processes, network,
  native modules, secret env vars, unbounded resources).
- Crashes or panics reachable from parsing or evaluating untrusted input.
- Bypass of the loop or instruction budgets.
- Include path-traversal or cycle-detection bypass.

Out of scope:

- Issues that require the host to have already registered a dangerous
  function. That is the host's security decision.
- DoS that requires the operator to already trust the file.

---

## No `unsafe`

The library crates contain no `unsafe` code. (The `mlua` FFI into Lua uses
`unsafe` internally, as any FFI must; that is `mlua`'s responsibility, not
Scorium's.)
