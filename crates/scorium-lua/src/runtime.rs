//! The public entry point: a sandboxed [`Runtime`] that evaluates a
//! parsed [`Document`] into a tree of [`Entry`] values.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use mlua::{Lua, LuaOptions, StdLib, Table};
use scorium_core::entry::Entry;
use scorium_core::{Document, Source, Value};

use crate::budget::Budget;
use crate::error::EvalError;
use crate::eval::Evaluator;
use crate::registry::Registry;
use crate::sandbox;
use crate::script_output::ScriptOutput;

/// Whether, and how strictly, `include "..."` is allowed.
#[derive(Debug, Clone)]
pub struct IncludePolicy {
    pub enabled: bool,
    /// If `false` (the default), include paths with a `..` component are
    /// rejected. If `true`, `..` may move between directories inside the
    /// include root (the entry document's directory), never out of it.
    /// Absolute paths and symlink escapes are rejected either way.
    pub allow_parent_traversal: bool,
}

impl Default for IncludePolicy {
    fn default() -> Self {
        Self { enabled: true, allow_parent_traversal: false }
    }
}

/// The result of resolving one `include "path"` against a base: a
/// canonical `key` identifying the target (used for cycle detection and
/// as the `Entry::Include`'s resolved path) and the `base` that nested
/// includes found inside it should resolve against next. For the
/// built-in filesystem resolver these are the resolved file's path and
/// its containing directory, respectively -- a custom resolver is free
/// to give both any meaning suited to its own address space.
#[derive(Debug, Clone)]
pub struct ResolvedInclude {
    pub key: String,
    pub base: String,
}

/// A host-supplied alternative to filesystem-backed `include "..."`
/// resolution, for content that isn't (only) on local disk -- content
/// addressed by URL, stored in a database, or held as unsaved editor
/// buffers. Overrides `IncludePolicy`'s containment/traversal checks
/// entirely: a custom resolver owns its own path-safety policy.
///
/// There is no default implementation of this trait; when
/// [`RuntimeOptions::include_resolver`] is `None` (the default),
/// `include` resolves against the local filesystem exactly as it always
/// has, honoring [`IncludePolicy`].
pub trait IncludeResolver: fmt::Debug + Send + Sync {
    /// Resolves `path` (as written in `include "path"`) against `base`.
    /// Return `Err(reason)` to raise `scorium::eval::include_path_denied`.
    fn resolve(&self, base: &str, path: &str) -> Result<ResolvedInclude, String>;

    /// Loads the content behind a `key` previously returned by
    /// [`Self::resolve`]. Return `Err(reason)` to raise
    /// `scorium::eval::include_io`.
    fn load(&self, key: &str) -> Result<String, String>;
}

#[derive(Debug, Clone)]
pub struct RuntimeOptions {
    pub include_policy: IncludePolicy,
    /// Overrides filesystem-backed `include` resolution when set. See
    /// [`IncludeResolver`].
    pub include_resolver: Option<Arc<dyn IncludeResolver>>,
    /// Total `for`/`while` loop iterations allowed across one
    /// evaluation, as a sandbox limit against runaway config scripts.
    pub max_loop_iterations: u64,
    /// Evaluation steps allowed across one evaluation, including included
    /// files: one per `for`/`while` iteration and one per call of a
    /// Scorium `fn` or host function from an expression or call statement
    /// (color methods are not steps). Step `N + 1` raises
    /// `scorium::eval::step_budget_exceeded`. Stops programs, such as a
    /// doubly recursive `fn`, that do exponential work inside the loop
    /// and depth limits.
    pub max_eval_steps: u64,
    /// The largest string value, in UTF-8 bytes. Literals, interpolated
    /// bare strings, identifier fallback strings, host function results
    /// and values from Lua all count; a longer one raises
    /// `scorium::eval::string_size_exceeded`.
    pub max_string_bytes: usize,
    /// The most items one list value may hold (nested lists count toward
    /// their own list). A longer one raises
    /// `scorium::eval::list_size_exceeded`.
    pub max_list_items: usize,
    /// Maximum nesting depth for calls to Scorium `fn` definitions.
    pub max_function_call_depth: u32,
    /// Lua VM instructions allowed per `script { }` block.
    pub max_script_instructions: u64,
    /// Maximum bytes the restricted Lua state may allocate. This caps
    /// strings, tables, compiled chunks, and other Lua-owned memory across
    /// an evaluation runtime. Set to `0` to disable the memory limit.
    pub max_lua_memory_bytes: usize,
    /// Nesting limit used when parsing included files (see
    /// `scorium_core::parse_with_nesting_limit`). Hosts parse the entry
    /// document themselves and should pass the same limit there.
    pub max_nesting_depth: usize,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            include_policy: IncludePolicy::default(),
            include_resolver: None,
            max_loop_iterations: 1_000_000,
            max_eval_steps: 10_000_000,
            max_string_bytes: 16 * 1024 * 1024,
            max_list_items: 1_000_000,
            max_function_call_depth: 256,
            max_script_instructions: 50_000_000,
            max_lua_memory_bytes: 64 * 1024 * 1024,
            max_nesting_depth: scorium_core::DEFAULT_MAX_NESTING_DEPTH,
        }
    }
}

#[derive(Debug)]
pub struct EvalOutput {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
    /// Messages scripts sent to the log sink with `print`, in order. They
    /// never go to the process's stdout or stderr; a command-line host
    /// writes them to stderr itself.
    pub log: Vec<String>,
}

/// A sandboxed evaluation environment: a restricted Lua state (no `io`,
/// `os`, `package`, `debug`, process, or network access -- only an
/// allowlisted subset of the base functions, `math`, `string`, and
/// `table`) plus the host's function/value registrations.
pub struct Runtime {
    lua: Lua,
    registry: Registry,
    options: RuntimeOptions,
    script_budget: Budget,
    script_template: Table,
    script_output: ScriptOutput,
}

impl Runtime {
    pub fn new() -> Result<Self, mlua::Error> {
        Self::with_options(RuntimeOptions::default())
    }

    pub fn with_options(options: RuntimeOptions) -> Result<Self, mlua::Error> {
        let lua = Lua::new_with(StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8, LuaOptions::default())?;
        lua.set_memory_limit(options.max_lua_memory_bytes)?;
        let budget = Budget::new(options.max_script_instructions);
        {
            let budget = budget.clone();
            lua.set_hook(mlua::HookTriggers::new().every_nth_instruction(1000), move |_lua, _debug| {
                budget.charge(1000)?;
                Ok(mlua::VmState::Continue)
            });
        }
        let script_output = ScriptOutput::default();
        sandbox::harden(&lua, &budget, options.max_lua_memory_bytes, &script_output)?;
        let script_template = sandbox::template(&lua, &budget)?;
        Ok(Self { lua, registry: Registry::default(), options, script_budget: budget, script_template, script_output })
    }

    /// Registers a host function reachable from expressions (`f(a, b)`)
    /// and from `script { }` blocks alike -- the "one registry, multiple
    /// surfaces" mechanism. See `docs/EMBEDDING.md`.
    pub fn register_function(
        &mut self,
        name: impl Into<String>,
        f: impl Fn(&[Value]) -> Result<Value, String> + 'static,
    ) -> &mut Self {
        self.registry.register_function(name, f);
        self
    }

    /// Registers a host-provided Lua function through the same registry.
    pub fn register_lua_function(&mut self, name: impl Into<String>, f: mlua::Function) -> &mut Self {
        self.registry.register_lua_function(name, f);
        self
    }

    /// Registers a host-provided value, reachable as a plain identifier
    /// in expressions (e.g. `environment` resolving to a host-supplied
    /// string) and inside `script { }` blocks.
    pub fn register_value(&mut self, name: impl Into<String>, value: Value) -> &mut Self {
        self.registry.register_value(name, value);
        self
    }

    pub fn options(&self) -> &RuntimeOptions {
        &self.options
    }

    /// Accesses the restricted Lua state for advanced host integration,
    /// primarily to create a function for [`Self::register_lua_function`].
    /// Values created by a different [`Lua`] state cannot be registered.
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    pub(crate) fn registry(&self) -> &Registry {
        &self.registry
    }

    pub(crate) fn script_template(&self) -> &Table {
        &self.script_template
    }

    /// Takes the log-sink messages (`print` output) collected since the
    /// last evaluation started. A successful evaluation already returns
    /// them in [`EvalOutput::log`]; after a failed one, call this to get
    /// the messages printed before the failure.
    pub fn take_log(&self) -> Vec<String> {
        self.script_output.take()
    }

    pub(crate) fn reset_script_budget(&self) {
        self.script_budget.reset();
    }

    /// Evaluates an already-parsed document. `base_dir` is where relative
    /// `include "..."` paths resolve from -- typically the directory
    /// containing `source`, or the current directory for an in-memory
    /// source with no file of its own.
    pub fn evaluate(&self, doc: &Document, source: &Source, base_dir: &Path) -> Result<EvalOutput, EvalError> {
        self.reset_script_budget();
        self.script_output.reset();
        let evaluator = Evaluator::new(self, source.clone(), base_dir.to_path_buf());
        let (entries, warnings) = evaluator.run(doc)?;
        Ok(EvalOutput { entries, warnings, log: self.script_output.take() })
    }
}
