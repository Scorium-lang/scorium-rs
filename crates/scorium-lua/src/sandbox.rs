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

/// Base functions and values a script can see.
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
    "warn",
    "xpcall",
    "_VERSION",
];

/// `string` without `dump` (which serializes bytecode).
const STRING_ALLOWLIST: &[&str] = &[
    "byte", "char", "find", "format", "gmatch", "gsub", "len", "lower", "match", "pack", "packsize", "rep", "reverse", "sub",
    "unpack", "upper",
];

const TABLE_ALLOWLIST: &[&str] = &["concat", "insert", "move", "pack", "remove", "sort", "unpack"];

/// `math` without `random`/`randomseed` (nondeterministic) and without the
/// Lua 5.3 compatibility functions (`atan2`, `cosh`, `sinh`, `tanh`, `pow`,
/// `frexp`, `ldexp`, `log10`) the vendored build still carries.
const MATH_ALLOWLIST: &[&str] = &[
    "abs",
    "acos",
    "asin",
    "atan",
    "ceil",
    "cos",
    "deg",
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
    "rad",
    "sin",
    "sqrt",
    "tan",
    "tointeger",
    "type",
    "ult",
];

/// Removes what a script could still reach outside its `_ENV`. Every
/// string shares one metatable whose `__index` is the state's real
/// `string` table, so `("").dump` would find `string.dump` even though
/// the block's own `string` copy leaves it out.
pub(crate) fn harden(lua: &Lua) -> mlua::Result<()> {
    let string: Table = lua.globals().raw_get("string")?;
    string.raw_set("dump", LuaValue::Nil)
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
    for (library, names) in [("string", STRING_ALLOWLIST), ("table", TABLE_ALLOWLIST), ("math", MATH_ALLOWLIST)] {
        let source: Table = globals.raw_get(library)?;
        let copy = lua.create_table()?;
        for name in names {
            copy.raw_set(*name, source.raw_get::<LuaValue>(*name)?)?;
        }
        env.raw_set(library, copy)?;
    }
    Ok(env)
}

/// Wraps `pcall`/`xpcall` so a spent instruction budget is raised again
/// after the protected call returns. Without this a script could catch
/// the budget error and keep running forever
/// (`while true do pcall(function() while true do end end) end`).
fn budget_aware(lua: &Lua, protected_call: Function, budget: Budget) -> mlua::Result<Function> {
    lua.create_function(move |_, args: MultiValue| {
        let results: MultiValue = protected_call.call(args)?;
        budget.check()?;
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
