//! Budgeted replacements for Lua's pattern functions (`string.find`,
//! `string.match`, `string.gmatch`, `string.gsub`).
//!
//! They are installed into the state's real `string` table, so both
//! `string.find(s, p)` and method syntax (`s:find(p)`, which goes through
//! the shared string metatable) use them. Matching work is charged to the
//! script instruction budget through [`crate::lua_pattern`]; `gsub`'s
//! result buffer is also kept under the Lua memory limit, since it is
//! built outside Lua's allocator.

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::budget::Budget;
use crate::lua_pattern::{find_plain, no_specials, start_position, Capture, MatchError, MatchState};

/// Installs the budgeted functions into `string`. `memory_limit` is the
/// configured Lua memory limit (`0` = unlimited).
pub(crate) fn install(lua: &Lua, string: &Table, budget: &Budget, memory_limit: usize) -> mlua::Result<()> {
    let b = budget.clone();
    string.raw_set("find", lua.create_function(move |lua, args: MultiValue| find_aux(lua, &b, &args, true))?)?;
    let b = budget.clone();
    string.raw_set("match", lua.create_function(move |lua, args: MultiValue| find_aux(lua, &b, &args, false))?)?;
    let b = budget.clone();
    string.raw_set("gmatch", lua.create_function(move |lua, args: MultiValue| gmatch(lua, &b, &args))?)?;
    let b = budget.clone();
    string.raw_set("gsub", lua.create_function(move |lua, args: MultiValue| gsub(lua, &b, &args, memory_limit))?)?;
    Ok(())
}

fn find_aux(lua: &Lua, budget: &Budget, args: &MultiValue, find: bool) -> mlua::Result<MultiValue> {
    let name = if find { "find" } else { "match" };
    let subject = check_string(lua, args, 0, name)?;
    let pattern = check_string(lua, args, 1, name)?;
    let src = subject.as_bytes();
    let pat = pattern.as_bytes();
    let init = start_position(opt_integer(lua, args, 2, 1, name)?, src.len()) - 1;
    if init > src.len() {
        return Ok(MultiValue::from_vec(vec![LuaValue::Nil]));
    }
    let plain = args.get(3).is_some_and(|v| !matches!(v, LuaValue::Nil | LuaValue::Boolean(false)));
    if find && (plain || no_specials(&pat)) {
        let (result, used) = find_plain(&src[init..], &pat, budget.remaining());
        let found = result.map_err(|e| convert(e, budget))?;
        budget.charge(used)?;
        return Ok(MultiValue::from_vec(match found {
            Some(at) => vec![LuaValue::Integer((init + at + 1) as i64), LuaValue::Integer((init + at + pat.len()) as i64)],
            None => vec![LuaValue::Nil],
        }));
    }
    let (anchor, pat) = strip_anchor(&pat);
    let mut ms = MatchState::new(&src, pat, budget.remaining());
    let mut start = init;
    let found = loop {
        if let Some(end) = ms.match_at(start).map_err(|e| convert(e, budget))? {
            break Some(end);
        }
        if anchor || start >= src.len() {
            break None;
        }
        start += 1;
    };
    budget.charge(ms.used())?;
    let Some(end) = found else { return Ok(MultiValue::from_vec(vec![LuaValue::Nil])) };
    let mut out = Vec::new();
    let captures = if find {
        out.push(LuaValue::Integer((start + 1) as i64));
        out.push(LuaValue::Integer(end as i64));
        ms.captures(None)
    } else {
        ms.captures(Some((start, end)))
    };
    for capture in captures.map_err(|e| convert(e, budget))? {
        out.push(capture_value(lua, &src, capture)?);
    }
    Ok(MultiValue::from_vec(out))
}

fn gmatch(lua: &Lua, budget: &Budget, args: &MultiValue) -> mlua::Result<Function> {
    let subject = check_string(lua, args, 0, "gmatch")?;
    let pattern = check_string(lua, args, 1, "gmatch")?;
    let len = subject.as_bytes().len();
    let mut position = start_position(opt_integer(lua, args, 2, 1, "gmatch")?, len) - 1;
    if position > len {
        position = len + 1;
    }
    let mut last_match: Option<usize> = None;
    let budget = budget.clone();
    lua.create_function_mut(move |lua, _: MultiValue| {
        let src = subject.as_bytes();
        let pat = pattern.as_bytes();
        let mut ms = MatchState::new(&src, &pat, budget.remaining());
        let mut start = position;
        let mut found = None;
        while start <= src.len() {
            if let Some(end) = ms.match_at(start).map_err(|e| convert(e, &budget))? {
                if Some(end) != last_match {
                    found = Some(end);
                    break;
                }
            }
            start += 1;
        }
        budget.charge(ms.used())?;
        let Some(end) = found else { return Ok(MultiValue::new()) };
        position = end;
        last_match = Some(end);
        let mut out = Vec::new();
        for capture in ms.captures(Some((start, end))).map_err(|e| convert(e, &budget))? {
            out.push(capture_value(lua, &src, capture)?);
        }
        Ok(MultiValue::from_vec(out))
    })
}

enum Replacement {
    Text(mlua::String),
    Table(Table),
    Function(Function),
}

fn gsub(lua: &Lua, budget: &Budget, args: &MultiValue, memory_limit: usize) -> mlua::Result<(LuaValue, i64)> {
    let subject = check_string(lua, args, 0, "gsub")?;
    let pattern = check_string(lua, args, 1, "gsub")?;
    let replacement = match args.get(2) {
        Some(value @ (LuaValue::String(_) | LuaValue::Integer(_) | LuaValue::Number(_))) => {
            Replacement::Text(lua.coerce_string(value.clone())?.expect("strings and numbers coerce to strings"))
        }
        Some(LuaValue::Table(table)) => Replacement::Table(table.clone()),
        Some(LuaValue::Function(function)) => Replacement::Function(function.clone()),
        other => {
            return Err(arg_error(2, "gsub", &format!("string/function/table expected, got {}", type_name(other))));
        }
    };
    let src = subject.as_bytes();
    let max_replacements = opt_integer(lua, args, 3, src.len() as i64 + 1, "gsub")?;
    let pat = pattern.as_bytes();
    let (anchor, pat) = strip_anchor(&pat);
    let output_cap = if memory_limit == 0 { usize::MAX } else { memory_limit.saturating_sub(lua.used_memory()) };

    let mut ms = MatchState::new(&src, pat, 0);
    let mut out = Vec::new();
    let mut count = 0i64;
    let mut changed = false;
    let mut position = 0usize;
    let mut last_match = None;
    while count < max_replacements {
        ms.refill(budget.remaining());
        let found = ms.match_at(position).map_err(|e| convert(e, budget))?;
        budget.charge(ms.used())?;
        match found {
            Some(end) if Some(end) != last_match => {
                count += 1;
                changed |= add_value(lua, &ms, &mut out, &src, position, end, &replacement, budget)?;
                position = end;
                last_match = Some(end);
            }
            _ if position < src.len() => {
                out.push(src[position]);
                position += 1;
            }
            _ => break,
        }
        if out.len() > output_cap {
            return Err(mlua::Error::MemoryError("not enough memory".into()));
        }
        if anchor {
            break;
        }
    }
    if !changed {
        return Ok((LuaValue::String(subject.clone()), count));
    }
    out.extend_from_slice(&src[position..]);
    Ok((LuaValue::String(lua.create_string(out)?), count))
}

/// Appends one replacement to `out`, returning whether anything changed.
#[allow(clippy::too_many_arguments)]
fn add_value(
    lua: &Lua,
    ms: &MatchState,
    out: &mut Vec<u8>,
    src: &[u8],
    start: usize,
    end: usize,
    replacement: &Replacement,
    budget: &Budget,
) -> mlua::Result<bool> {
    let value = match replacement {
        Replacement::Text(text) => {
            add_text(ms, out, src, start, end, &text.as_bytes(), budget)?;
            return Ok(true);
        }
        Replacement::Table(table) => {
            let key = ms.capture_at(0, start, end).map_err(|e| convert(e, budget))?;
            table.get::<LuaValue>(capture_value(lua, src, key)?)?
        }
        Replacement::Function(function) => {
            let mut call_args = Vec::new();
            for capture in ms.captures(Some((start, end))).map_err(|e| convert(e, budget))? {
                call_args.push(capture_value(lua, src, capture)?);
            }
            let results: MultiValue = function.call(MultiValue::from_vec(call_args))?;
            results.into_iter().next().unwrap_or(LuaValue::Nil)
        }
    };
    match value {
        LuaValue::Nil | LuaValue::Boolean(false) => {
            out.extend_from_slice(&src[start..end]);
            Ok(false)
        }
        value @ (LuaValue::String(_) | LuaValue::Integer(_) | LuaValue::Number(_)) => {
            let text = lua.coerce_string(value)?.expect("strings and numbers coerce to strings");
            out.extend_from_slice(&text.as_bytes());
            Ok(true)
        }
        other => Err(mlua::Error::RuntimeError(format!("invalid replacement value (a {})", type_name(Some(&other))))),
    }
}

/// Expands a replacement string: `%0`-`%9` captures and `%%`.
fn add_text(
    ms: &MatchState,
    out: &mut Vec<u8>,
    src: &[u8],
    start: usize,
    end: usize,
    text: &[u8],
    budget: &Budget,
) -> mlua::Result<()> {
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        i += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        match text.get(i).copied() {
            Some(b'%') => out.push(b'%'),
            Some(b'0') => out.extend_from_slice(&src[start..end]),
            Some(digit @ b'1'..=b'9') => {
                match ms.capture_at(usize::from(digit - b'1'), start, end).map_err(|e| convert(e, budget))? {
                    Capture::Range(a, b) => out.extend_from_slice(&src[a..b]),
                    Capture::Position(p) => out.extend_from_slice(p.to_string().as_bytes()),
                }
            }
            _ => return Err(mlua::Error::RuntimeError("invalid use of '%' in replacement string".into())),
        }
        i += 1;
    }
    Ok(())
}

fn strip_anchor(pat: &[u8]) -> (bool, &[u8]) {
    match pat.first() {
        Some(b'^') => (true, &pat[1..]),
        _ => (false, pat),
    }
}

fn capture_value(lua: &Lua, src: &[u8], capture: Capture) -> mlua::Result<LuaValue> {
    Ok(match capture {
        Capture::Range(a, b) => LuaValue::String(lua.create_string(&src[a..b])?),
        Capture::Position(p) => LuaValue::Integer(p as i64),
    })
}

fn convert(error: MatchError, budget: &Budget) -> mlua::Error {
    match error {
        MatchError::Pattern(message) => mlua::Error::RuntimeError(message),
        MatchError::Budget => budget.exhaust(),
    }
}

fn check_string(lua: &Lua, args: &MultiValue, index: usize, name: &str) -> mlua::Result<mlua::String> {
    let value = args.get(index);
    if let Some(value @ (LuaValue::String(_) | LuaValue::Integer(_) | LuaValue::Number(_))) = value {
        if let Some(text) = lua.coerce_string(value.clone())? {
            return Ok(text);
        }
    }
    Err(arg_error(index, name, &format!("string expected, got {}", type_name(value))))
}

fn opt_integer(lua: &Lua, args: &MultiValue, index: usize, default: i64, name: &str) -> mlua::Result<i64> {
    match args.get(index) {
        None | Some(LuaValue::Nil) => Ok(default),
        Some(value) => lua
            .coerce_integer(value.clone())?
            .ok_or_else(|| arg_error(index, name, &format!("number expected, got {}", type_name(Some(value))))),
    }
}

fn arg_error(index: usize, name: &str, message: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("bad argument #{} to '{name}' ({message})", index + 1))
}

/// Lua's own type names (`number` for both integer and float).
fn type_name(value: Option<&LuaValue>) -> &'static str {
    match value {
        None => "no value",
        Some(LuaValue::Integer(_) | LuaValue::Number(_)) => "number",
        Some(value) => value.type_name(),
    }
}
