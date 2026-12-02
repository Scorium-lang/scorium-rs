//! Variable resolution. Three layers, checked innermost-first:
//!
//! 1. lexically-scoped bindings (`for`/`fn`/`local`), pushed and popped
//!    around the block that owns them;
//! 2. `@name = value` definitions, visible everywhere after their
//!    declaration (one shared map, matching "definitions are visible
//!    after their declaration" and includes sharing one environment);
//! 3. host-registered values.
//!
//! An identifier that resolves nowhere isn't an error here -- the caller
//! falls back to treating it as a literal string, which is what lets
//! `select(kitty, alacritty, foot)` skip quoting.

use std::collections::HashMap;

use scorium_core::Value;

use crate::registry::Registry;

/// A lexical binding. Only `local` bindings can be reassigned by a
/// `key = value` item; parameters and `for` loop variables cannot.
struct Binding {
    value: Value,
    reassignable: bool,
}

#[derive(Default)]
pub struct Scope {
    lexical: Vec<HashMap<String, Binding>>,
    vardefs: HashMap<String, Value>,
    /// A stack of `lexical.len()` snapshots, one per currently-open node
    /// body -- see [`Self::is_reassignable_local`].
    node_boundaries: Vec<usize>,
}

impl Scope {
    pub fn new() -> Self {
        Self { lexical: vec![HashMap::new()], vardefs: HashMap::new(), node_boundaries: Vec::new() }
    }

    /// Call before pushing a node body's own scope frame. Locals declared
    /// at or below this depth (a function's parameters, an ancestor
    /// node's locals) become ineligible for `key = value` reassignment
    /// inside this node body -- only locals declared *within* it are.
    pub fn enter_node_body(&mut self) {
        self.node_boundaries.push(self.lexical.len());
    }

    pub fn exit_node_body(&mut self) {
        self.node_boundaries.pop();
    }

    pub fn push(&mut self) {
        self.lexical.push(HashMap::new());
    }

    pub fn pop(&mut self) {
        self.lexical.pop();
        if self.lexical.is_empty() {
            self.lexical.push(HashMap::new());
        }
    }

    /// Binds a `local`, which a later `name = value` item may reassign.
    pub fn set_local(&mut self, name: String, value: Value) {
        self.bind(name, value, true);
    }

    /// Binds a function parameter or `for` loop variable. It resolves
    /// like a local but is never reassigned: `port = port` inside a
    /// function emits a leaf.
    pub fn set_fixed(&mut self, name: String, value: Value) {
        self.bind(name, value, false);
    }

    fn bind(&mut self, name: String, value: Value, reassignable: bool) {
        self.lexical.last_mut().expect("at least one scope always present").insert(name, Binding { value, reassignable });
    }

    /// Does `key = value` reassign `name` instead of emitting a leaf
    /// (spec section 1, Reassignment)? Exactly when the innermost visible
    /// binding named `name` came from `local` and was declared within the
    /// innermost currently-open node body. This is what lets `n = n + 1`
    /// advance a `while` loop counter while `service { port = port }`
    /// and a function's `a = a + 1` (with `a` a parameter) emit leaves.
    pub fn is_reassignable_local(&self, name: &str) -> bool {
        let boundary = self.node_boundaries.last().copied().unwrap_or(0);
        for (depth, frame) in self.lexical.iter().enumerate().rev() {
            if let Some(binding) = frame.get(name) {
                return depth >= boundary && binding.reassignable;
            }
        }
        false
    }

    /// Updates the innermost binding of `name`. Callers must check
    /// [`Self::is_reassignable_local`] first.
    pub fn reassign_local(&mut self, name: &str, value: Value) {
        for frame in self.lexical.iter_mut().rev() {
            if let Some(binding) = frame.get_mut(name) {
                binding.value = value;
                return;
            }
        }
        unreachable!("reassign_local called without checking is_reassignable_local first");
    }

    pub fn set_vardef(&mut self, name: String, value: Value) {
        self.vardefs.insert(name, value);
    }

    pub fn lookup(&self, name: &str, registry: &Registry) -> Option<Value> {
        for frame in self.lexical.iter().rev() {
            if let Some(binding) = frame.get(name) {
                return Some(binding.value.clone());
            }
        }
        if let Some(v) = self.vardefs.get(name) {
            return Some(v.clone());
        }
        registry.get_value(name).cloned()
    }

    /// Every name currently visible, innermost-wins -- used to give a
    /// `script { }` block read access to Scorium variables as Lua
    /// globals. One-way: writes inside the script don't flow back.
    pub fn all_visible(&self, registry: &Registry) -> HashMap<String, Value> {
        let mut out = registry.values.clone();
        out.extend(self.vardefs.clone());
        for frame in &self.lexical {
            out.extend(frame.iter().map(|(name, binding)| (name.clone(), binding.value.clone())));
        }
        out
    }
}
