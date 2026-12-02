//! Where a script's `print` and `warn` go: the evaluation's warnings, never
//! the host's stdout or stderr (which would corrupt `--json` output and
//! the LSP stream). The buffer is capped so a script printing in a loop
//! cannot grow host memory outside the Lua memory limit.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, MultiValue, Value as LuaValue};

const MAX_LINES: usize = 1000;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Default)]
pub(crate) struct ScriptOutput {
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    lines: Vec<String>,
    bytes: usize,
    truncated: bool,
}

impl ScriptOutput {
    fn push(&self, line: String) {
        let mut state = self.state.borrow_mut();
        if state.truncated {
            return;
        }
        if state.lines.len() >= MAX_LINES || state.bytes + line.len() > MAX_BYTES {
            state.truncated = true;
            state.lines.push("script output truncated: too many print/warn calls".into());
            return;
        }
        state.bytes += line.len();
        state.lines.push(line);
    }

    /// Takes the lines collected so far. The cap keeps counting across
    /// takes until [`Self::reset`].
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.state.borrow_mut().lines)
    }

    pub(crate) fn reset(&self) {
        *self.state.borrow_mut() = State::default();
    }

    /// `print(...)`: `tostring` of each argument, tab-separated, like Lua.
    pub(crate) fn print_function(&self, lua: &Lua) -> mlua::Result<Function> {
        let tostring: Function = lua.globals().raw_get("tostring")?;
        let output = self.clone();
        lua.create_function(move |_, args: MultiValue| {
            let mut parts = Vec::with_capacity(args.len());
            for value in args {
                parts.push(tostring.call::<mlua::String>(value)?.to_string_lossy());
            }
            output.push(format!("script print: {}", parts.join("\t")));
            Ok(())
        })
    }

    /// `warn(msg1, ...)`: string arguments concatenated, like Lua 5.4. A
    /// single argument starting with `@` is a control message and ignored.
    pub(crate) fn warn_function(&self, lua: &Lua) -> mlua::Result<Function> {
        let output = self.clone();
        lua.create_function(move |lua, args: MultiValue| {
            if args.is_empty() {
                return Err(mlua::Error::RuntimeError("bad argument #1 to 'warn' (string expected, got no value)".into()));
            }
            let mut text = String::new();
            for (index, value) in args.iter().enumerate() {
                let piece = match value {
                    LuaValue::String(_) | LuaValue::Integer(_) | LuaValue::Number(_) => lua.coerce_string(value.clone())?,
                    _ => None,
                };
                let Some(piece) = piece else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "bad argument #{} to 'warn' (string expected, got {})",
                        index + 1,
                        value.type_name()
                    )));
                };
                text.push_str(&piece.to_string_lossy());
            }
            if args.len() == 1 && text.starts_with('@') {
                return Ok(());
            }
            output.push(format!("script warn: {text}"));
            Ok(())
        })
    }
}
