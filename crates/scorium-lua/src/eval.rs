//! The statement interpreter and expression evaluator.
//!
//! Control flow (`if`/`for`/`while`/`fn`/`local`/`return`) is interpreted
//! directly in Rust, walking the AST -- not transpiled to Lua source and
//! not run through the Lua VM. Only expression *evaluation* mixes in
//! Lua-like semantics (Lua truthiness, `and`/`or` returning an operand
//! rather than a bool), and only `script { }` bodies run as real Lua,
//! through the sandboxed state on [`crate::Runtime`]. This keeps spans
//! and error messages precise (no text round-trip through a second
//! grammar) at the cost of re-implementing Lua's statement semantics in
//! Rust; see `docs/EMBEDDING.md` for the full rationale.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use scorium_core::ast::*;
use scorium_core::entry::{Entry, HostCallEntry, IncludeEntry, LeafEntry, NodeEntry};
use scorium_core::{ColorValue, DurationUnit, DurationValue, Source, Span, Value};

use crate::error::{EvalError, EvalErrorKind};
use crate::registry::HostFunction;
use crate::runtime::{IncludeResolver, Runtime};
use crate::sandbox;
use crate::scope::Scope;
use crate::value_bridge;

pub(crate) enum Flow {
    Normal,
    Return(Option<Value>),
}

pub(crate) struct Evaluator<'rt> {
    runtime: &'rt Runtime,
    scope: Scope,
    functions: HashMap<String, Rc<FnDef>>,
    sinks: Vec<Vec<Entry>>,
    source: Source,
    base_dir: PathBuf,
    /// The allowed include root: the entry document's directory. It stays
    /// the same for the whole evaluation (spec section 6), while
    /// `base_dir` follows the file being evaluated.
    include_root: PathBuf,
    ancestors: Vec<PathBuf>,
    loop_iterations: u64,
    eval_steps: u64,
    function_call_depth: u32,
    warnings: Vec<String>,
}

impl<'rt> Evaluator<'rt> {
    pub(crate) fn new(runtime: &'rt Runtime, source: Source, base_dir: PathBuf) -> Self {
        Self {
            runtime,
            scope: Scope::new(),
            functions: HashMap::new(),
            sinks: vec![Vec::new()],
            source,
            include_root: base_dir.clone(),
            base_dir,
            ancestors: Vec::new(),
            loop_iterations: 0,
            eval_steps: 0,
            function_call_depth: 0,
            warnings: Vec::new(),
        }
    }

    pub(crate) fn run(mut self, doc: &Document) -> Result<(Vec<Entry>, Vec<String>), EvalError> {
        self.exec_items(&doc.items)?;
        Ok((self.sinks.pop().unwrap_or_default(), self.warnings))
    }

    fn err(&self, kind: EvalErrorKind) -> EvalError {
        EvalError::new(kind, self.source.clone())
    }

    fn emit(&mut self, entry: Entry) {
        self.sinks.last_mut().expect("evaluate() always keeps a root sink").push(entry);
    }

    // -- statements -----------------------------------------------------

    fn exec_items(&mut self, items: &[Item]) -> Result<Flow, EvalError> {
        scorium_core::stack::grow(|| self.exec_items_guarded(items))
    }

    fn exec_items_guarded(&mut self, items: &[Item]) -> Result<Flow, EvalError> {
        for item in items {
            match self.exec_item(item)? {
                Flow::Normal => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_item(&mut self, item: &Item) -> Result<Flow, EvalError> {
        match &item.kind {
            ItemKind::Leaf(leaf) => {
                let value = self.eval_expr(&leaf.value)?;
                // `key = value` is overloaded: declaratively it's a leaf,
                // but it's also the only spelling Scorium has for
                // updating a `local` (there's no separate reassignment
                // statement). If `key` is already a lexical local, this
                // updates it in place instead of emitting an entry --
                // without this, a `while` loop counter could never
                // advance. See docs/GRAMMAR.md.
                if self.scope.is_reassignable_local(&leaf.key) {
                    self.scope.reassign_local(&leaf.key, value);
                } else {
                    self.emit(Entry::Leaf(LeafEntry { key: leaf.key.clone(), key_span: leaf.key_span, value, span: item.span }));
                }
                Ok(Flow::Normal)
            }
            ItemKind::Node(node) => self.exec_node(node, item.span),
            ItemKind::VarDef(v) => {
                let val = self.eval_expr(&v.value)?;
                self.scope.set_vardef(v.name.clone(), val);
                Ok(Flow::Normal)
            }
            ItemKind::Local(l) => {
                let val = self.eval_expr(&l.value)?;
                self.scope.set_local(l.name.clone(), val);
                Ok(Flow::Normal)
            }
            ItemKind::If(stmt) => self.exec_if(stmt),
            ItemKind::For(stmt) => self.exec_for(stmt, item.span),
            ItemKind::While(stmt) => self.exec_while(stmt, item.span),
            ItemKind::FnDef(f) => {
                self.functions.insert(f.name.clone(), Rc::new(f.clone()));
                Ok(Flow::Normal)
            }
            ItemKind::Return(r) => {
                if self.function_call_depth == 0 {
                    return Err(self.err(EvalErrorKind::ReturnOutsideFunction { span: item.span }));
                }
                let v = match &r.value {
                    Some(e) => Some(self.eval_expr(e)?),
                    None => None,
                };
                Ok(Flow::Return(v))
            }
            ItemKind::Script(s) => {
                self.exec_script(s, item.span)?;
                Ok(Flow::Normal)
            }
            ItemKind::Include(inc) => self.exec_include(inc, item.span),
            ItemKind::Call(expr) => self.exec_call_stmt(expr, item.span),
        }
    }

    fn exec_node(&mut self, node: &NodeDecl, span: Span) -> Result<Flow, EvalError> {
        let header = node.header.as_ref().map(|h| match h {
            HeaderValue::Bare(s) | HeaderValue::Quoted(s) => s.clone(),
        });
        self.sinks.push(Vec::new());
        self.scope.enter_node_body();
        self.scope.push();
        let result = self.exec_items(&node.body);
        self.scope.pop();
        self.scope.exit_node_body();
        let children = self.sinks.pop().unwrap_or_default();
        let flow = result?;
        if matches!(flow, Flow::Return(_)) {
            return Ok(flow);
        }
        self.emit(Entry::Node(NodeEntry {
            name: node.name.clone(),
            name_span: node.name_span,
            header,
            header_span: node.header_span,
            children,
            span,
        }));
        Ok(Flow::Normal)
    }

    fn exec_if(&mut self, stmt: &IfStmt) -> Result<Flow, EvalError> {
        if self.eval_expr(&stmt.cond)?.is_truthy() {
            return self.exec_scoped(&stmt.then_body);
        }
        for (cond, body) in &stmt.elifs {
            if self.eval_expr(cond)?.is_truthy() {
                return self.exec_scoped(body);
            }
        }
        match &stmt.else_body {
            Some(body) => self.exec_scoped(body),
            None => Ok(Flow::Normal),
        }
    }

    fn exec_scoped(&mut self, body: &[Item]) -> Result<Flow, EvalError> {
        self.scope.push();
        let result = self.exec_items(body);
        self.scope.pop();
        result
    }

    /// The numeric `for`. When start, stop and step are all `Int` it runs
    /// in exact `i64` arithmetic and ends, without an overflow error, when
    /// the next value would leave the `Int` range (spec section 3).
    /// Otherwise it steps in `f64`.
    fn exec_for(&mut self, stmt: &ForStmt, span: Span) -> Result<Flow, EvalError> {
        let start = self.eval_expr(&stmt.start)?;
        let stop = self.eval_expr(&stmt.stop)?;
        let step = match &stmt.step {
            Some(e) => self.eval_expr(e)?,
            None => Value::Int(1),
        };
        if let (Value::Int(start), Value::Int(stop), Value::Int(step)) = (&start, &stop, &step) {
            let (stop, step) = (*stop, *step);
            if step == 0 {
                return Err(self.err(EvalErrorKind::TypeError { message: "a `for` step cannot be 0".into(), span }));
            }
            let mut i = *start;
            while (step > 0 && i <= stop) || (step < 0 && i >= stop) {
                if let flow @ Flow::Return(_) = self.run_for_body(stmt, Value::Int(i), span)? {
                    return Ok(flow);
                }
                match i.checked_add(step) {
                    Some(next) => i = next,
                    None => break,
                }
            }
            return Ok(Flow::Normal);
        }
        let start = self.number_of(start, &stmt.start)?;
        let stop = self.number_of(stop, &stmt.stop)?;
        let step = match &stmt.step {
            Some(e) => self.number_of(step, e)?,
            None => 1.0,
        };
        if step == 0.0 {
            return Err(self.err(EvalErrorKind::TypeError { message: "a `for` step cannot be 0".into(), span }));
        }
        let mut i = start;
        while (step > 0.0 && i <= stop) || (step < 0.0 && i >= stop) {
            // 2^63 as f64; whole floats in range are shown as Int.
            const INT_LIMIT: f64 = 9_223_372_036_854_775_808.0;
            let loop_val =
                if i.fract() == 0.0 && (-INT_LIMIT..INT_LIMIT).contains(&i) { Value::Int(i as i64) } else { Value::Float(i) };
            if let flow @ Flow::Return(_) = self.run_for_body(stmt, loop_val, span)? {
                return Ok(flow);
            }
            i += step;
        }
        Ok(Flow::Normal)
    }

    fn run_for_body(&mut self, stmt: &ForStmt, value: Value, span: Span) -> Result<Flow, EvalError> {
        self.tick_budget(span)?;
        self.scope.push();
        self.scope.set_fixed(stmt.var.clone(), value);
        let flow = self.exec_items(&stmt.body);
        self.scope.pop();
        flow
    }

    fn number_of(&self, value: Value, expr: &Expr) -> Result<f64, EvalError> {
        value.as_number().ok_or_else(|| {
            self.err(EvalErrorKind::TypeError {
                message: format!("expected a number, found {}", value.type_name()),
                span: expr.span,
            })
        })
    }

    fn exec_while(&mut self, stmt: &WhileStmt, span: Span) -> Result<Flow, EvalError> {
        while self.eval_expr(&stmt.cond)?.is_truthy() {
            self.tick_budget(span)?;
            self.scope.push();
            let flow = self.exec_items(&stmt.body);
            self.scope.pop();
            match flow? {
                Flow::Normal => {}
                flow @ Flow::Return(_) => return Ok(flow),
            }
        }
        Ok(Flow::Normal)
    }

    fn tick_budget(&mut self, span: Span) -> Result<(), EvalError> {
        self.loop_iterations += 1;
        let limit = self.runtime.options().max_loop_iterations;
        if self.loop_iterations > limit {
            return Err(self.err(EvalErrorKind::LoopBudgetExceeded { limit, span }));
        }
        self.step(span)
    }

    /// Counts one evaluation step (a loop iteration or a call starting).
    fn step(&mut self, span: Span) -> Result<(), EvalError> {
        self.eval_steps += 1;
        let limit = self.runtime.options().max_eval_steps;
        if self.eval_steps > limit {
            return Err(self.err(EvalErrorKind::StepBudgetExceeded { limit, span }));
        }
        Ok(())
    }

    fn check_string_len(&self, length: usize, span: Span) -> Result<(), EvalError> {
        let limit = self.runtime.options().max_string_bytes;
        if length > limit {
            return Err(self.err(EvalErrorKind::StringSizeExceeded { length, limit, span }));
        }
        Ok(())
    }

    fn check_list_len(&self, length: usize, span: Span) -> Result<(), EvalError> {
        let limit = self.runtime.options().max_list_items;
        if length > limit {
            return Err(self.err(EvalErrorKind::ListSizeExceeded { length, limit, span }));
        }
        Ok(())
    }

    /// Applies the string and list size limits to a value that came from
    /// outside the evaluator (a host function or Lua), nested lists too.
    fn check_value_size(&self, value: &Value, span: Span) -> Result<(), EvalError> {
        match value {
            Value::Str(text) => self.check_string_len(text.len(), span),
            Value::List(items) => {
                self.check_list_len(items.len(), span)?;
                items.iter().try_for_each(|item| self.check_value_size(item, span))
            }
            _ => Ok(()),
        }
    }

    fn exec_script(&mut self, block: &ScriptBlock, span: Span) -> Result<(), EvalError> {
        let lua = self.runtime.lua();
        // Each block receives a fresh copy of the allowlisted environment
        // (see `sandbox.rs`), so one block cannot leak globals or library
        // mutations into the next, and nothing outside the allowlist
        // (`load`, `dofile`, `loadfile`, `collectgarbage`, `getmetatable`,
        // ...) is reachable at all.
        let env = sandbox::fresh_env(lua, self.runtime.script_template())
            .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;

        for (name, value) in self.scope.all_visible(self.runtime.registry()) {
            let lv = value_bridge::to_lua(lua, &value)
                .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
            env.set(name, lv).map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
        }
        for (name, function) in &self.runtime.registry().functions {
            let lua_function = match function {
                HostFunction::Native(function) => {
                    let function = Rc::clone(function);
                    lua.create_function(move |lua, args: mlua::MultiValue| {
                        let args: Vec<Value> = args.iter().map(value_bridge::from_lua).collect();
                        let result = function(&args).map_err(mlua::Error::RuntimeError)?;
                        value_bridge::to_lua(lua, &result)
                    })
                }
                HostFunction::Lua(function) => Ok(function.clone()),
            }
            .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
            env.set(name.as_str(), lua_function)
                .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
        }
        self.runtime.reset_script_budget();
        lua.load(&block.raw)
            .set_name("script")
            .set_environment(env)
            .exec()
            .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))
    }

    fn exec_include(&mut self, inc: &IncludeStmt, span: Span) -> Result<Flow, EvalError> {
        let options = self.runtime.options();
        if !options.include_policy.enabled {
            return Err(self.err(EvalErrorKind::IncludesDisabled { span }));
        }
        let path_str = self.eval_strlit(&inc.path, inc.path_span)?;

        if let Some(resolver) = options.include_resolver.clone() {
            return self.exec_include_via_resolver(resolver.as_ref(), path_str, span);
        }

        let include_path = Path::new(&path_str);
        let resolved = self.base_dir.join(include_path);
        if !include_allowed(&self.include_root, include_path, &resolved, options.include_policy.allow_parent_traversal) {
            return Err(self.err(EvalErrorKind::IncludePathDenied { path: path_str, span }));
        }
        let canonical = resolved.canonicalize().unwrap_or_else(|_| resolved.clone());
        if self.ancestors.contains(&canonical) {
            let mut chain: Vec<String> = self.ancestors.iter().map(|p| p.display().to_string()).collect();
            chain.push(canonical.display().to_string());
            return Err(self.err(EvalErrorKind::IncludeCycle { chain: chain.join(" -> "), span }));
        }

        let text = std::fs::read_to_string(&resolved)
            .map_err(|e| self.err(EvalErrorKind::IncludeIo { path: path_str.clone(), message: e.to_string(), span }))?;
        let included_source = Source::new(resolved.display().to_string(), text);
        let doc = scorium_core::parse_with_nesting_limit(&included_source, self.runtime.options().max_nesting_depth)
            .map_err(|e| self.err(EvalErrorKind::IncludeParse { path: path_str.clone(), message: e.to_string(), span }))?;

        self.emit(Entry::Include(IncludeEntry { path: path_str, resolved_path: Some(resolved.clone()), span }));

        let new_dir = resolved.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.base_dir.clone());
        let prev_source = std::mem::replace(&mut self.source, included_source);
        let prev_dir = std::mem::replace(&mut self.base_dir, new_dir);
        self.ancestors.push(canonical);

        // Each enclosing include overwrites the site, so it ends up as the
        // outermost `include` statement, in the entry document.
        let flow = self.exec_items(&doc.items).map_err(|mut error| {
            error.include_site = Some(span);
            error
        });

        self.ancestors.pop();
        self.source = prev_source;
        self.base_dir = prev_dir;

        flow
    }

    fn exec_include_via_resolver(
        &mut self,
        resolver: &dyn IncludeResolver,
        path_str: String,
        span: Span,
    ) -> Result<Flow, EvalError> {
        let base = self.base_dir.to_string_lossy().into_owned();
        let resolved = resolver
            .resolve(&base, &path_str)
            .map_err(|_| self.err(EvalErrorKind::IncludePathDenied { path: path_str.clone(), span }))?;
        let canonical = PathBuf::from(&resolved.key);
        if self.ancestors.contains(&canonical) {
            let mut chain: Vec<String> = self.ancestors.iter().map(|p| p.display().to_string()).collect();
            chain.push(canonical.display().to_string());
            return Err(self.err(EvalErrorKind::IncludeCycle { chain: chain.join(" -> "), span }));
        }

        let text = resolver
            .load(&resolved.key)
            .map_err(|message| self.err(EvalErrorKind::IncludeIo { path: path_str.clone(), message, span }))?;
        let included_source = Source::new(resolved.key.clone(), text);
        let doc = scorium_core::parse_with_nesting_limit(&included_source, self.runtime.options().max_nesting_depth)
            .map_err(|e| self.err(EvalErrorKind::IncludeParse { path: path_str.clone(), message: e.to_string(), span }))?;

        self.emit(Entry::Include(IncludeEntry { path: path_str, resolved_path: Some(canonical.clone()), span }));

        let new_dir = PathBuf::from(&resolved.base);
        let prev_source = std::mem::replace(&mut self.source, included_source);
        let prev_dir = std::mem::replace(&mut self.base_dir, new_dir);
        self.ancestors.push(canonical);

        // Each enclosing include overwrites the site, so it ends up as the
        // outermost `include` statement, in the entry document.
        let flow = self.exec_items(&doc.items).map_err(|mut error| {
            error.include_site = Some(span);
            error
        });

        self.ancestors.pop();
        self.source = prev_source;
        self.base_dir = prev_dir;

        flow
    }

    fn exec_call_stmt(&mut self, expr: &Expr, span: Span) -> Result<Flow, EvalError> {
        if let ExprKind::Call(callee, args) = &expr.kind {
            if let ExprKind::Ident(name) = &callee.kind {
                if !self.functions.contains_key(name) {
                    let arg_vals = args.iter().map(|a| self.eval_expr(a)).collect::<Result<Vec<_>, _>>()?;
                    let result = self.call_host(name, &arg_vals, span)?;
                    self.emit(Entry::HostCall(HostCallEntry { name: name.clone(), args: arg_vals, result: Some(result), span }));
                    return Ok(Flow::Normal);
                }
            }
        }
        self.eval_expr(expr)?;
        Ok(Flow::Normal)
    }

    // -- expressions ------------------------------------------------------

    fn eval_expr(&mut self, expr: &Expr) -> Result<Value, EvalError> {
        scorium_core::stack::grow(|| self.eval_expr_guarded(expr))
    }

    fn eval_expr_guarded(&mut self, expr: &Expr) -> Result<Value, EvalError> {
        match &expr.kind {
            ExprKind::Int(n) => Ok(Value::Int(*n)),
            ExprKind::Float(n) => Ok(Value::Float(*n)),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Nil => Ok(Value::Nil),
            ExprKind::Color(hex) => Ok(Value::Color(ColorValue::parse_hex(hex).expect("lexer only emits valid 6/8-digit hex"))),
            ExprKind::Duration(n, unit) => {
                Ok(Value::Duration(DurationValue::new(*n, DurationUnit::parse(unit).expect("lexer only emits ms/s/m units"))))
            }
            ExprKind::Str(lit) => self.eval_strlit(lit, expr.span).map(Value::Str),
            ExprKind::List(items) => {
                self.check_list_len(items.len(), expr.span)?;
                let vals = items.iter().map(|e| self.eval_expr(e)).collect::<Result<Vec<_>, _>>()?;
                Ok(Value::List(vals))
            }
            ExprKind::Ident(name) => match self.resolve_ident(name) {
                Some(value) => Ok(value),
                None => {
                    self.check_string_len(name.len(), expr.span)?;
                    Ok(Value::Str(name.clone()))
                }
            },
            ExprKind::Unary(op, operand) => {
                let v = self.eval_expr(operand)?;
                self.eval_unary(*op, v, expr.span)
            }
            ExprKind::Binary(op, l, r) => self.eval_binary(*op, l, r, expr.span),
            ExprKind::Call(callee, args) => self.eval_call(callee, args, expr.span),
            ExprKind::Member(base, field, field_span) => self.eval_member(base, field, *field_span),
        }
    }

    /// Resolves a bare identifier to a *real* binding: a lexical
    /// variable (local/loop-var/param), an `@`-defined variable, a
    /// sibling leaf already emitted earlier in the same node body (this
    /// is what makes `deep = primary.darken(0.25)` see an earlier
    /// `primary = #8EDDFF` leaf in the same block), or a host-registered
    /// value. Returns `None` if `name` isn't bound to anything -- the
    /// caller decides what "not bound" means (a literal string for a
    /// plain `Ident`, but a different fallback for `Member`).
    fn resolve_ident(&self, name: &str) -> Option<Value> {
        self.scope.lookup(name, self.runtime.registry()).or_else(|| self.lookup_sibling_leaf(name))
    }

    /// Sibling-leaf access is scoped to the *innermost* currently-open
    /// node body only, matching how a leaf like `deep = primary.darken(...)`
    /// reads an earlier `primary` leaf in the same block -- not an
    /// ancestor block's leaves.
    fn lookup_sibling_leaf(&self, name: &str) -> Option<Value> {
        self.sinks.last()?.iter().rev().find_map(|e| match e {
            Entry::Leaf(l) if l.key == name => Some(l.value.clone()),
            _ => None,
        })
    }

    /// Evaluates a string literal, checking the string size limit as the
    /// result grows so a long interpolation never builds past it.
    fn eval_strlit(&mut self, lit: &StrLit, span: Span) -> Result<String, EvalError> {
        match lit {
            StrLit::Quoted(s) => {
                self.check_string_len(s.len(), span)?;
                Ok(s.clone())
            }
            StrLit::Bare(parts) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        StrPart::Lit(s) => {
                            self.check_string_len(out.len() + s.len(), span)?;
                            out.push_str(s);
                        }
                        StrPart::Interp(name, name_span) => {
                            let value = self.scope.lookup(name, self.runtime.registry()).ok_or_else(|| {
                                self.err(EvalErrorKind::UndefinedInterpolation { name: name.clone(), span: *name_span })
                            })?;
                            let text = value.to_string();
                            self.check_string_len(out.len() + text.len(), span)?;
                            out.push_str(&text);
                        }
                    }
                }
                Ok(out)
            }
        }
    }

    fn eval_unary(&mut self, op: UnOp, v: Value, span: Span) -> Result<Value, EvalError> {
        match op {
            UnOp::Not => Ok(Value::Bool(!v.is_truthy())),
            UnOp::Neg => match v {
                Value::Int(i) => {
                    i.checked_neg().map(Value::Int).ok_or_else(|| self.err(EvalErrorKind::ArithmeticOverflow { span }))
                }
                Value::Float(f) => Ok(Value::Float(-f)),
                other => {
                    Err(self.err(EvalErrorKind::TypeError { message: format!("cannot negate a {}", other.type_name()), span }))
                }
            },
        }
    }

    fn eval_binary(&mut self, op: BinOp, l: &Expr, r: &Expr, span: Span) -> Result<Value, EvalError> {
        match op {
            BinOp::And => {
                let lv = self.eval_expr(l)?;
                if lv.is_truthy() {
                    self.eval_expr(r)
                } else {
                    Ok(lv)
                }
            }
            BinOp::Or => {
                let lv = self.eval_expr(l)?;
                if lv.is_truthy() {
                    Ok(lv)
                } else {
                    self.eval_expr(r)
                }
            }
            BinOp::Eq | BinOp::NotEq => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                let eq = values_equal(&lv, &rv);
                Ok(Value::Bool(if op == BinOp::Eq { eq } else { !eq }))
            }
            BinOp::Lt | BinOp::Gt | BinOp::LtEq | BinOp::GtEq => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                self.eval_compare(op, &lv, &rv, span)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                self.eval_arith(op, &lv, &rv, span)
            }
        }
    }

    fn eval_compare(&self, op: BinOp, l: &Value, r: &Value, span: Span) -> Result<Value, EvalError> {
        let ordering = match (l, r) {
            (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
            (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
            (Value::Int(a), Value::Float(b)) => cmp_int_float(*a, *b),
            (Value::Float(a), Value::Int(b)) => cmp_int_float(*b, *a).map(Ordering::reverse),
            (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
            _ => {
                return Err(self.err(EvalErrorKind::TypeError {
                    message: format!("cannot compare {} and {}", l.type_name(), r.type_name()),
                    span,
                }))
            }
        };
        // As in Lua, every ordered comparison involving NaN is false.
        Ok(Value::Bool(ordering.is_some_and(|ordering| compare_ordering(op, ordering))))
    }

    fn eval_arith(&self, op: BinOp, l: &Value, r: &Value, span: Span) -> Result<Value, EvalError> {
        if let (Value::Int(a), Value::Int(b)) = (l, r) {
            return match op {
                BinOp::Add => {
                    a.checked_add(*b).map(Value::Int).ok_or_else(|| self.err(EvalErrorKind::ArithmeticOverflow { span }))
                }
                BinOp::Sub => {
                    a.checked_sub(*b).map(Value::Int).ok_or_else(|| self.err(EvalErrorKind::ArithmeticOverflow { span }))
                }
                BinOp::Mul => {
                    a.checked_mul(*b).map(Value::Int).ok_or_else(|| self.err(EvalErrorKind::ArithmeticOverflow { span }))
                }
                BinOp::Mod => {
                    if *b == 0 {
                        Err(self.err(EvalErrorKind::DivisionByZero { span }))
                    } else if *b == -1 {
                        // The mathematical result is zero, but Rust's `%`
                        // operation overflows for i64::MIN / -1.
                        Ok(Value::Int(0))
                    } else {
                        Ok(Value::Int(a.rem_euclid(*b)))
                    }
                }
                BinOp::Div => {
                    if *b == 0 {
                        Err(self.err(EvalErrorKind::DivisionByZero { span }))
                    } else {
                        Ok(Value::Float(*a as f64 / *b as f64))
                    }
                }
                _ => unreachable!("non-arithmetic op reached eval_arith"),
            };
        }
        if let (Some(a), Some(b)) = (l.as_number(), r.as_number()) {
            return match op {
                BinOp::Add => Ok(Value::Float(a + b)),
                BinOp::Sub => Ok(Value::Float(a - b)),
                BinOp::Mul => Ok(Value::Float(a * b)),
                BinOp::Div => {
                    if b == 0.0 {
                        Err(self.err(EvalErrorKind::DivisionByZero { span }))
                    } else {
                        Ok(Value::Float(a / b))
                    }
                }
                BinOp::Mod => {
                    if b == 0.0 {
                        Err(self.err(EvalErrorKind::DivisionByZero { span }))
                    } else {
                        Ok(Value::Float(a.rem_euclid(b)))
                    }
                }
                _ => unreachable!("non-arithmetic op reached eval_arith"),
            };
        }
        Err(self.err(EvalErrorKind::TypeError {
            message: format!("cannot apply arithmetic to {} and {}", l.type_name(), r.type_name()),
            span,
        }))
    }

    fn eval_call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> Result<Value, EvalError> {
        if let ExprKind::Member(base, field, field_span) = &callee.kind {
            let base_val = self.eval_expr(base)?;
            let arg_vals = args.iter().map(|a| self.eval_expr(a)).collect::<Result<Vec<_>, _>>()?;
            return self.call_method(base_val, field, &arg_vals, *field_span);
        }
        let ExprKind::Ident(name) = &callee.kind else {
            return Err(self.err(EvalErrorKind::TypeError { message: "this expression is not callable".into(), span }));
        };
        let arg_vals = args.iter().map(|a| self.eval_expr(a)).collect::<Result<Vec<_>, _>>()?;
        if let Some(fn_def) = self.functions.get(name).cloned() {
            return self.call_user_fn(&fn_def, &arg_vals, span);
        }
        self.call_host(name, &arg_vals, span)
    }

    fn call_method(&self, base: Value, field: &str, args: &[Value], span: Span) -> Result<Value, EvalError> {
        match base {
            Value::Color(c) => {
                if !matches!(field, "darken" | "lighten" | "alpha") {
                    return Err(self.err(EvalErrorKind::TypeError { message: format!("color has no method `{field}`"), span }));
                }
                if args.len() != 1 {
                    return Err(self.err(EvalErrorKind::TypeError {
                        message: format!("color.{field}() expects exactly one numeric argument"),
                        span,
                    }));
                }
                let amount = args[0].as_number().ok_or_else(|| {
                    self.err(EvalErrorKind::TypeError {
                        message: format!("color.{field}() expects a number, found {}", args[0].type_name()),
                        span,
                    })
                })?;
                match field {
                    "darken" => Ok(Value::Color(c.darken(amount))),
                    "lighten" => Ok(Value::Color(c.lighten(amount))),
                    "alpha" => Ok(Value::Color(c.alpha(amount))),
                    _ => unreachable!("known color method checked above"),
                }
            }
            other => {
                Err(self
                    .err(EvalErrorKind::TypeError { message: format!("{} has no method `{field}`", other.type_name()), span }))
            }
        }
    }

    fn call_user_fn(&mut self, f: &FnDef, args: &[Value], span: Span) -> Result<Value, EvalError> {
        self.step(span)?;
        let limit = self.runtime.options().max_function_call_depth;
        if self.function_call_depth >= limit {
            return Err(self.err(EvalErrorKind::CallDepthExceeded { limit, span }));
        }
        self.function_call_depth += 1;
        self.scope.push();
        for (i, p) in f.params.iter().enumerate() {
            self.scope.set_fixed(p.clone(), args.get(i).cloned().unwrap_or(Value::Nil));
        }
        let flow = self.exec_items(&f.body);
        self.scope.pop();
        self.function_call_depth -= 1;
        Ok(match flow? {
            Flow::Return(v) => v.unwrap_or(Value::Nil),
            Flow::Normal => Value::Nil,
        })
    }

    fn call_host(&mut self, name: &str, args: &[Value], span: Span) -> Result<Value, EvalError> {
        let function = self.runtime.registry().get_function(name).cloned();
        if function.is_some() {
            self.step(span)?;
        }
        let result = self.call_host_function(name, function, args, span)?;
        self.check_value_size(&result, span)?;
        Ok(result)
    }

    fn call_host_function(
        &mut self,
        name: &str,
        function: Option<HostFunction>,
        args: &[Value],
        span: Span,
    ) -> Result<Value, EvalError> {
        match function {
            Some(HostFunction::Native(f)) => f(args).map_err(|message| self.err(EvalErrorKind::TypeError { message, span })),
            Some(HostFunction::Lua(f)) => {
                // Each call from an expression gets a fresh instruction
                // budget, like a `script { }` block does.
                self.runtime.reset_script_budget();
                let lua_args: Vec<mlua::Value> = args
                    .iter()
                    .map(|v| value_bridge::to_lua(self.runtime.lua(), v))
                    .collect::<mlua::Result<_>>()
                    .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
                let result = f
                    .call::<mlua::MultiValue>(mlua::MultiValue::from_vec(lua_args))
                    .map_err(|e| self.err(EvalErrorKind::ScriptError { message: e.to_string(), span }))?;
                let first = result.into_iter().next().unwrap_or(mlua::Value::Nil);
                Ok(value_bridge::from_lua(&first))
            }
            None => Err(self.err(EvalErrorKind::UnknownFunction { name: name.to_string(), span })),
        }
    }

    /// A bare (uncalled) `base.field` is ambiguous: it's the same shape
    /// whether someone meant member access (`theme.primary`, if `theme`
    /// turns out to be bound to something) or just wrote a dotted bare
    /// string (`certificate = cert.pem`). Real member *access* without a
    /// call isn't otherwise supported (colors only expose methods), so
    /// the rule is: if `base` isn't a real binding, this was always just
    /// a literal string; if it is, member access legitimately isn't
    /// supported on it and that's an error.
    fn eval_member(&mut self, base: &Expr, field: &str, span: Span) -> Result<Value, EvalError> {
        if let ExprKind::Ident(name) = &base.kind {
            if self.resolve_ident(name).is_none() {
                self.check_string_len(name.len() + 1 + field.len(), span)?;
                return Ok(Value::Str(format!("{name}.{field}")));
            }
        }
        let base_val = self.eval_expr(base)?;
        Err(self.err(EvalErrorKind::TypeError {
            message: format!(
                "{} has no field `{field}` (only method calls like `.{field}(...)` are supported)",
                base_val.type_name()
            ),
            span,
        }))
    }
}

/// The include containment check (spec section 6), enforced on canonical
/// paths against the allowed `root`, which is fixed for the evaluation:
///
/// - an absolute (or drive/root-prefixed) path is always denied;
/// - a `..` component is denied unless the host allows parent traversal;
/// - whatever the traversal setting, the canonical target must be inside
///   the canonical root. `..` can move between directories inside the
///   root, never out of it, and neither can a symlink.
///
/// An empty or relative root is made absolute against the current
/// directory first. A target that does not exist is checked through its
/// nearest existing ancestor, so a missing file inside the root goes on to
/// fail with `include_io`. Any other canonicalization failure denies.
fn include_allowed(root: &Path, include_path: &Path, resolved: &Path, allow_parent_traversal: bool) -> bool {
    if include_path.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return false;
    }
    if !allow_parent_traversal && include_path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let Some(root) = absolute_dir(root).and_then(|dir| dir.canonicalize().ok()) else { return false };
    let Some(target) = absolute_dir(resolved) else { return false };
    let mut checked = target.as_path();
    loop {
        match checked.canonicalize() {
            Ok(canonical) => return canonical.starts_with(&root),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => match checked.parent() {
                Some(parent) => checked = parent,
                None => return false,
            },
            Err(_) => return false,
        }
    }
}

/// Makes `path` absolute against the current directory, treating an
/// empty path (the parent of a bare file name) as `.`.
fn absolute_dir(path: &Path) -> Option<PathBuf> {
    let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        std::env::current_dir().ok().map(|cwd| cwd.join(path))
    }
}

fn values_equal(l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Int(a), Value::Float(b)) | (Value::Float(b), Value::Int(a)) => cmp_int_float(*a, *b) == Some(Ordering::Equal),
        _ => l == r,
    }
}

/// Exact ordering between an i64 and f64 without first rounding the integer
/// to f64. That rounding would incorrectly make 9_007_199_254_740_993 equal
/// to 9_007_199_254_740_992.0.
fn cmp_int_float(integer: i64, float: f64) -> Option<Ordering> {
    if float.is_nan() {
        return None;
    }
    const I64_MIN_AS_F64: f64 = -9_223_372_036_854_775_808.0;
    const I64_MAX_PLUS_ONE_AS_F64: f64 = 9_223_372_036_854_775_808.0;
    if float < I64_MIN_AS_F64 {
        return Some(Ordering::Greater);
    }
    if float >= I64_MAX_PLUS_ONE_AS_F64 {
        return Some(Ordering::Less);
    }

    let truncated = float.trunc() as i64;
    match integer.cmp(&truncated) {
        Ordering::Equal if float.fract() > 0.0 => Some(Ordering::Less),
        Ordering::Equal if float.fract() < 0.0 => Some(Ordering::Greater),
        ordering => Some(ordering),
    }
}

fn compare_ordering(op: BinOp, ordering: Ordering) -> bool {
    match op {
        BinOp::Lt => ordering == Ordering::Less,
        BinOp::Gt => ordering == Ordering::Greater,
        BinOp::LtEq => ordering != Ordering::Greater,
        BinOp::GtEq => ordering != Ordering::Less,
        _ => unreachable!("non-comparison op reached compare()"),
    }
}
