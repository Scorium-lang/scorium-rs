//! The restricted environment a `script { }` block runs in.
//!
//! The environment is built from an explicit allowlist rather than by
//! copying the Lua state's globals and removing known-dangerous names: a
//! new base function in a future Lua or mlua release stays unreachable
//! until it is added here on purpose. The list follows the portable Lua
//! profile research (Lua 5.4 base functions minus anything that loads
//! code, touches files, reads clocks or randomness, or reaches state
//! outside the block's own `_ENV`).

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::budget::Budget;
use crate::script_output::ScriptOutput;
use crate::{lua_strlib, lua_tablelib};

/// Base functions and values a script can see (spec section 6). `print`
/// is the log-sink version installed by [`harden`].
const BASE_ALLOWLIST: &[&str] = &[
    "assert",
    "error",
    "ipairs",
    "next",
    "pairs",
    "pcall",
    "print",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "select",
    "setmetatable",
    "tonumber",
    "tostring",
    "type",
    "xpcall",
    "_VERSION",
];

/// `string` without `dump` (bytecode) and without `pack`, `packsize` and
/// `unpack`, which the Lua profile leaves out.
const STRING_ALLOWLIST: &[&str] =
    &["byte", "char", "find", "format", "gmatch", "gsub", "len", "lower", "match", "rep", "reverse", "sub", "upper"];

const TABLE_ALLOWLIST: &[&str] = &["concat", "insert", "move", "pack", "remove", "sort", "unpack"];

/// `math` without `random`/`randomseed` (nondeterministic), without the
/// Lua 5.3 compatibility functions (`atan2`, `cosh`, `sinh`, `tanh`, `pow`,
/// `frexp`, `ldexp`, `log10`) the vendored build still carries, and
/// without `deg`/`rad`, which the Lua profile leaves out.
const MATH_ALLOWLIST: &[&str] = &[
    "abs",
    "acos",
    "asin",
    "atan",
    "ceil",
    "cos",
    "exp",
    "floor",
    "fmod",
    "huge",
    "log",
    "max",
    "maxinteger",
    "min",
    "mininteger",
    "modf",
    "pi",
    "sin",
    "sqrt",
    "tan",
    "tointeger",
    "type",
    "ult",
];

const UTF8_ALLOWLIST: &[&str] = &["char", "charpattern", "codepoint", "codes", "len", "offset"];

/// Hardens the state's own library tables before the template copies
/// them. Every string shares one metatable whose `__index` is the state's
/// real `string` table, so `("").dump` would find `string.dump` even
/// though the block's own `string` copy leaves it out, and `s:find(p)`
/// calls the real `string.find`. The pattern functions and the looping
/// `table` functions are replaced with versions that charge their work to
/// the instruction budget (see `lua_strlib.rs` and `lua_tablelib.rs`),
/// and `print`/`warn` are routed to the evaluation's log sink.
pub(crate) fn harden(lua: &Lua, budget: &Budget, memory_limit: usize, output: &ScriptOutput) -> mlua::Result<()> {
    let globals = lua.globals();
    // `print` and `warn` would otherwise write to the host's stdout and
    // stderr. They are replaced in the state's globals too, so host Lua
    // functions get the same behaviour; scripts only see `print`.
    globals.raw_set("print", output.print_function(lua)?)?;
    globals.raw_set("warn", output.warn_function(lua)?)?;
    let string: Table = globals.raw_get("string")?;
    let names: Vec<LuaValue> =
        string.pairs::<LuaValue, LuaValue>().map(|pair| pair.map(|(k, _)| k)).collect::<mlua::Result<_>>()?;
    for name in names {
        let allowed = matches!(&name, LuaValue::String(s) if STRING_ALLOWLIST.iter().any(|n| s.as_bytes() == n.as_bytes()));
        if !allowed {
            string.raw_set(name, LuaValue::Nil)?;
        }
    }
    lua_strlib::install(lua, &string, budget, memory_limit)?;
    let table: Table = globals.raw_get("table")?;
    lua_tablelib::install(lua, &table, budget)
}

/// Builds the allowlisted template every block's environment is copied
/// from. Library tables here are copies, never the state's own tables.
pub(crate) fn template(lua: &Lua, budget: &Budget) -> mlua::Result<Table> {
    let globals = lua.globals();
    let env = lua.create_table()?;
    for name in BASE_ALLOWLIST {
        env.raw_set(*name, globals.raw_get::<LuaValue>(*name)?)?;
    }
    for name in ["pcall", "xpcall"] {
        let protected_call: Function = globals.raw_get(name)?;
        env.raw_set(name, budget_aware(lua, protected_call, budget.clone())?)?;
    }
    for (library, names) in
        [("string", STRING_ALLOWLIST), ("table", TABLE_ALLOWLIST), ("math", MATH_ALLOWLIST), ("utf8", UTF8_ALLOWLIST)]
    {
        let source: Table = globals.raw_get(library)?;
        let copy = lua.create_table()?;
        for name in names {
            copy.raw_set(*name, source.raw_get::<LuaValue>(*name)?)?;
        }
        env.raw_set(library, copy)?;
    }
    Ok(env)
}

/// Wraps `pcall`/`xpcall` so a spent instruction budget, or a hit memory
/// limit, is raised again after the protected call returns. Without this a
/// script could catch the error and keep running forever
/// (`while true do pcall(function() while true do end end) end`).
fn budget_aware(lua: &Lua, protected_call: Function, budget: Budget) -> mlua::Result<Function> {
    lua.create_function(move |_, args: MultiValue| {
        let results: MultiValue = protected_call.call(args)?;
        budget.check()?;
        if let (Some(LuaValue::Boolean(false)), Some(LuaValue::String(message))) = (results.front(), results.get(1)) {
            if message.as_bytes().ends_with(b"not enough memory") {
                return Err(budget.exhaust_memory());
            }
        }
        Ok(results)
    })
}

/// A fresh environment for one block. Library tables are copied again so
/// `math.abs = nil` in one block cannot poison a later one, and `_G`
/// points at the block's own environment.
pub(crate) fn fresh_env(lua: &Lua, template: &Table) -> mlua::Result<Table> {
    let env = lua.create_table()?;
    for pair in template.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        let value = match value {
            LuaValue::Table(table) => {
                let copy = lua.create_table()?;
                for entry in table.pairs::<LuaValue, LuaValue>() {
                    let (k, v) = entry?;
                    copy.raw_set(k, v)?;
                }
                LuaValue::Table(copy)
            }
            other => other,
        };
        env.raw_set(key, value)?;
    }
    env.raw_set("_G", env.clone())?;
    Ok(env)
}
