//! Budgeted wrappers for the `table` functions whose C loops can run far
//! longer than one VM instruction suggests.
//!
//! `table.move(a, 1, 1e15, 2)` copies element by element in C, and
//! `table.insert`/`table.remove` shift every element above the position,
//! where the length can come from a `__len` metamethod returning any
//! number. The count hook never fires inside those loops, so each wrapper
//! charges the loop's length to the instruction budget up front and only
//! then calls the original function.

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::budget::Budget;

pub(crate) fn install(lua: &Lua, table_lib: &Table, budget: &Budget) -> mlua::Result<()> {
    let original: Function = table_lib.raw_get("move")?;
    let b = budget.clone();
    let wrapped = lua.create_function(move |lua, args: MultiValue| {
        if let (Some(first), Some(last)) = (integer_arg(lua, &args, 1)?, integer_arg(lua, &args, 2)?) {
            if last >= first {
                b.charge(last.abs_diff(first).saturating_add(1))?;
            }
        }
        original.call::<MultiValue>(args)
    })?;
    table_lib.raw_set("move", wrapped)?;

    let original: Function = table_lib.raw_get("insert")?;
    let b = budget.clone();
    let wrapped = lua.create_function(move |lua, args: MultiValue| {
        if let (3, Some(LuaValue::Table(table)), Some(position)) = (args.len(), args.front(), integer_arg(lua, &args, 1)?) {
            let len = table.len()?;
            if len >= position {
                b.charge(len.abs_diff(position).saturating_add(1))?;
            }
        }
        original.call::<MultiValue>(args)
    })?;
    table_lib.raw_set("insert", wrapped)?;

    let original: Function = table_lib.raw_get("remove")?;
    let b = budget.clone();
    let wrapped = lua.create_function(move |lua, args: MultiValue| {
        if let Some(LuaValue::Table(table)) = args.front() {
            let len = table.len()?;
            let position = integer_arg(lua, &args, 1)?.unwrap_or(len);
            b.charge(len.abs_diff(position).saturating_add(1))?;
        }
        original.call::<MultiValue>(args)
    })?;
    table_lib.raw_set("remove", wrapped)
}

fn integer_arg(lua: &Lua, args: &MultiValue, index: usize) -> mlua::Result<Option<i64>> {
    match args.get(index) {
        None | Some(LuaValue::Nil) => Ok(None),
        Some(value) => lua.coerce_integer(value.clone()),
    }
}
