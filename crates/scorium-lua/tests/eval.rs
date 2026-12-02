use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use miette::Diagnostic as _;
use scorium_core::entry::Entry;
use scorium_core::{Source, Value};
use scorium_lua::{IncludePolicy, Runtime, RuntimeOptions};

fn eval(src: &str) -> Vec<Entry> {
    eval_with(src, |_| {})
}

fn eval_with(src: &str, configure: impl FnOnce(&mut Runtime)) -> Vec<Entry> {
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).unwrap_or_else(|e| panic!("parse failed: {e}"));
    let mut runtime = Runtime::new().expect("sandbox init");
    configure(&mut runtime);
    let out = runtime.evaluate(&doc, &source, Path::new(".")).unwrap_or_else(|e| panic!("eval failed: {}", e.kind));
    out.entries
}

fn eval_err(src: &str) -> scorium_lua::EvalErrorKind {
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).expect("parse should succeed");
    let runtime = Runtime::new().expect("sandbox init");
    runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected eval error").kind
}

fn eval_err_with(src: &str, configure: impl FnOnce(&mut Runtime)) -> scorium_lua::EvalErrorKind {
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).expect("parse should succeed");
    let mut runtime = Runtime::new().expect("sandbox init");
    configure(&mut runtime);
    runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected eval error").kind
}

fn leaf<'a>(entries: &'a [Entry], key: &str) -> &'a Value {
    entries
        .iter()
        .find_map(|e| match e {
            Entry::Leaf(l) if l.key == key => Some(&l.value),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no leaf named `{key}`"))
}

fn node<'a>(entries: &'a [Entry], name: &str) -> &'a scorium_core::entry::NodeEntry {
    entries
        .iter()
        .find_map(|e| match e {
            Entry::Node(n) if n.name == name => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no node named `{name}`"))
}

#[test]
fn basic_node_and_leaves() {
    let entries = eval("server {\n    port = 8080\n    enabled = true\n}");
    let server = node(&entries, "server");
    assert_eq!(leaf(&server.children, "port"), &Value::Int(8080));
    assert_eq!(leaf(&server.children, "enabled"), &Value::Bool(true));
}

#[test]
fn variable_and_interpolation() {
    let entries = eval("@mod = SUPER\nbinding = $mod+Return");
    assert_eq!(leaf(&entries, "binding"), &Value::Str("SUPER+Return".to_string()));
}

#[test]
fn unicode_variable_interpolation_preserves_following_text() {
    let entries = eval("@café = olé\nbinding = $café+x");
    assert_eq!(leaf(&entries, "binding"), &Value::Str("olé+x".into()));
}

#[test]
fn interpolated_names_include_dashes() {
    let entries = eval("@a-b = 1\nx = $a-b");
    assert_eq!(leaf(&entries, "x"), &Value::Str("1".into()));
    let kind = eval_err("@a = 1\nx = $a-b");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::UndefinedInterpolation { .. }), "{kind:?}");
}

#[test]
fn postfix_chains_evaluate() {
    let entries = eval("@c = #808080\na = c.darken(0.5).lighten(0.5)\nb = (c).darken(0.5)\nl = [1] ~= nil");
    assert_eq!(leaf(&entries, "l"), &Value::Bool(true));
    let Value::Color(b) = leaf(&entries, "b") else { panic!() };
    assert_eq!(b.to_hex(true), "404040FF");
    let Value::Color(a) = leaf(&entries, "a") else { panic!() };
    assert_eq!(a.to_hex(true), "A0A0A0FF");
}

#[test]
fn undefined_interpolation_is_an_error() {
    let kind = eval_err("binding = $nope+Return");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::UndefinedInterpolation { .. }), "{kind:?}");
}

#[test]
fn arithmetic_expression() {
    let entries = eval("@base_port = 8000\nport = base_port + 1");
    assert_eq!(leaf(&entries, "port"), &Value::Int(8001));
}

#[test]
fn integer_overflow_is_a_diagnostic_instead_of_a_panic_or_wrap() {
    let kind = eval_err("value = 9223372036854775807 + 1");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ArithmeticOverflow { .. }), "{kind:?}");

    let kind = eval_err("@min = -9223372036854775807 - 1\nvalue = -min");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ArithmeticOverflow { .. }), "{kind:?}");
}

#[test]
fn minimum_integer_modulo_negative_one_is_zero() {
    let entries = eval("@min = -9223372036854775807 - 1\nvalue = min % -1");
    assert_eq!(leaf(&entries, "value"), &Value::Int(0));
}

#[test]
fn mixed_integer_float_comparisons_do_not_round_large_integers() {
    let entries = eval("equal = 9007199254740993 == 9007199254740992.0\ngreater = 9007199254740993 > 9007199254740992.0");
    assert_eq!(leaf(&entries, "equal"), &Value::Bool(false));
    assert_eq!(leaf(&entries, "greater"), &Value::Bool(true));
}

#[test]
fn condition_true_branch() {
    let entries = eval_with("if environment == production then\n    workers = 8\nelse\n    workers = 2\nend", |rt| {
        rt.register_value("environment", Value::Str("production".into()));
    });
    assert_eq!(leaf(&entries, "workers"), &Value::Int(8));
}

#[test]
fn condition_false_branch_uses_else() {
    let entries = eval_with("if environment == production then\n    workers = 8\nelse\n    workers = 2\nend", |rt| {
        rt.register_value("environment", Value::Str("staging".into()));
    });
    assert_eq!(leaf(&entries, "workers"), &Value::Int(2));
}

#[test]
fn for_loop_generates_siblings() {
    let entries = eval("for i = 1, 3 do\n    server {\n        name = node-$i\n        index = i\n    }\nend");
    let servers: Vec<_> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Node(n) if n.name == "server" => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(servers.len(), 3);
    assert_eq!(leaf(&servers[0].children, "name"), &Value::Str("node-1".into()));
    assert_eq!(leaf(&servers[0].children, "index"), &Value::Int(1));
    assert_eq!(leaf(&servers[2].children, "index"), &Value::Int(3));
}

#[test]
fn while_loop_terminates() {
    let entries = eval("local n = 0\nwhile n < 3 do\n    item {\n        value = n\n    }\n    n = n + 1\nend");
    let items: Vec<_> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Node(n) if n.name == "item" => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(items.len(), 3);
}

#[test]
fn function_definition_and_call() {
    let entries = eval(
        r#"
        fn service(name, port) {
            service {
                id = $name
                port = port
            }
        }
        service(web, 8080)
        "#,
    );
    let svc = node(&entries, "service");
    assert_eq!(leaf(&svc.children, "id"), &Value::Str("web".into()));
    assert_eq!(leaf(&svc.children, "port"), &Value::Int(8080));
}

#[test]
fn return_outside_a_function_is_an_error() {
    let kind = eval_err("return 1");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ReturnOutsideFunction { .. }), "{kind:?}");
}

#[test]
fn return_inside_a_nested_node_exits_the_function_without_emitting_the_node() {
    let entries = eval(
        r#"
        fn answer() {
            discarded {
                return 7
                unreachable = true
            }
            unreachable = true
        }
        result = answer()
        "#,
    );

    assert_eq!(leaf(&entries, "result"), &Value::Int(7));
    assert!(!entries.iter().any(|entry| matches!(entry, Entry::Node(node) if node.name == "discarded")));
    assert!(!entries.iter().any(|entry| matches!(entry, Entry::Leaf(leaf) if leaf.key == "unreachable")));
}

#[test]
fn return_inside_an_include_exits_the_active_function() {
    let dir = std::env::temp_dir().join(format!("scorium-test-include-return-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create fixture directory");
    std::fs::write(dir.join("return.scor"), "return 9\nunreachable = true\n").expect("write included fixture");

    let source =
        Source::new("<test>", "fn answer() {\n    include \"return.scor\"\n    unreachable = true\n}\nresult = answer()");
    let document = scorium_core::parse(&source).expect("parse should succeed");
    let runtime = Runtime::new().expect("sandbox init");
    let output = runtime.evaluate(&document, &source, &dir).expect("evaluation should succeed");
    std::fs::remove_dir_all(&dir).expect("remove fixture directory");

    assert_eq!(leaf(&output.entries, "result"), &Value::Int(9));
    assert!(!output.entries.iter().any(|entry| matches!(entry, Entry::Leaf(leaf) if leaf.key == "unreachable")));
}

/// A minimal in-memory `IncludeResolver`: keys are plain names (no
/// directories), and `resolve` just looks the target up directly --
/// demonstrating that a resolver owns its own addressing scheme
/// entirely, unrelated to filesystem paths.
#[derive(Debug)]
struct MapResolver(std::collections::HashMap<&'static str, &'static str>);

impl scorium_lua::IncludeResolver for MapResolver {
    fn resolve(&self, _base: &str, path: &str) -> Result<scorium_lua::ResolvedInclude, String> {
        if self.0.contains_key(path) {
            Ok(scorium_lua::ResolvedInclude { key: path.to_string(), base: path.to_string() })
        } else {
            Err(format!("no such virtual document `{path}`"))
        }
    }

    fn load(&self, key: &str) -> Result<String, String> {
        self.0.get(key).map(|text| text.to_string()).ok_or_else(|| format!("no such virtual document `{key}`"))
    }
}

#[test]
fn include_resolver_reads_from_a_non_filesystem_source() {
    let resolver = MapResolver(std::collections::HashMap::from([("child", "value = 1\n")]));
    let entries = eval_with("include \"child\"\n", |runtime| {
        let options = RuntimeOptions { include_resolver: Some(std::sync::Arc::new(resolver)), ..RuntimeOptions::default() };
        *runtime = Runtime::with_options(options).expect("sandbox init");
    });
    assert_eq!(leaf(&entries, "value"), &Value::Int(1));
}

#[test]
fn include_resolver_denial_is_include_path_denied() {
    let resolver = MapResolver(std::collections::HashMap::new());
    let err = eval_err_with("include \"missing\"\n", |runtime| {
        let options = RuntimeOptions { include_resolver: Some(std::sync::Arc::new(resolver)), ..RuntimeOptions::default() };
        *runtime = Runtime::with_options(options).expect("sandbox init");
    });
    assert!(matches!(err, scorium_lua::EvalErrorKind::IncludePathDenied { .. }));
}

#[test]
fn include_resolver_cycle_is_detected() {
    let resolver = MapResolver(std::collections::HashMap::from([("a", "include \"a\"\n")]));
    let err = eval_err_with("include \"a\"\n", |runtime| {
        let options = RuntimeOptions { include_resolver: Some(std::sync::Arc::new(resolver)), ..RuntimeOptions::default() };
        *runtime = Runtime::with_options(options).expect("sandbox init");
    });
    assert!(matches!(err, scorium_lua::EvalErrorKind::IncludeCycle { .. }));
}

#[test]
fn leaf_key_matching_a_fn_parameter_still_emits_a_leaf() {
    // `port` is both the fn's parameter name and a leaf key -- the leaf
    // must win here, not a silent no-op self-reassignment.
    let entries = eval(
        r#"
        fn service(port) {
            service {
                port = port
            }
        }
        service(8080)
        "#,
    );
    let svc = node(&entries, "service");
    assert_eq!(leaf(&svc.children, "port"), &Value::Int(8080));
}

#[test]
fn accumulator_local_inside_a_node_body_is_reassignable() {
    let entries = eval(
        r#"
        service {
            local total = 0
            for i = 1, 3 do
                total = total + i
            end
            sum = total
        }
        "#,
    );
    let svc = node(&entries, "service");
    assert_eq!(leaf(&svc.children, "sum"), &Value::Int(6));
}

#[test]
fn color_darken_method() {
    let entries = eval("primary = #8EDDFF\ndeep = primary.darken(1.0)");
    assert_eq!(leaf(&entries, "deep"), &Value::Color(scorium_core::ColorValue::rgb(0, 0, 0)));
}

#[test]
fn color_methods_reject_missing_wrong_or_extra_arguments() {
    for src in [
        "primary = #8EDDFF\ndeep = primary.darken()",
        "primary = #8EDDFF\ndeep = primary.darken(oops)",
        "primary = #8EDDFF\ndeep = primary.darken(0.2, 0.3)",
    ] {
        let kind = eval_err(src);
        assert!(matches!(kind, scorium_lua::EvalErrorKind::TypeError { .. }), "{kind:?}");
    }
}

#[test]
fn host_function_call_via_registry() {
    let entries = eval_with("terminal = select(kitty, alacritty, foot)", |rt| {
        rt.register_function("select", |args| {
            args.first().cloned().ok_or_else(|| "select() needs at least one argument".to_string())
        });
    });
    assert_eq!(leaf(&entries, "terminal"), &Value::Str("kitty".into()));
}

#[test]
fn unknown_function_is_an_error() {
    let kind = eval_err("x = nonexistent(1, 2)");
    assert!(matches!(kind, scorium_lua::EvalErrorKind::UnknownFunction { .. }), "{kind:?}");
}

#[test]
fn script_block_cannot_touch_filesystem() {
    let kind = eval_err("script {\n    local f = io.open(\"/etc/passwd\")\n}");
    let scorium_lua::EvalErrorKind::ScriptError { message, .. } = kind else { panic!("expected ScriptError, got {kind:?}") };
    assert!(message.contains("io"), "expected the sandbox to reject `io`, got: {message}");
}

#[test]
fn script_block_cannot_spawn_processes() {
    let kind = eval_err("script {\n    os.execute(\"echo pwned\")\n}");
    let scorium_lua::EvalErrorKind::ScriptError { message, .. } = kind else { panic!("expected ScriptError, got {kind:?}") };
    assert!(message.contains("os"), "expected the sandbox to reject `os`, got: {message}");
}

#[test]
fn script_block_can_use_math_and_string() {
    // Should not error: math/string/table are the only stdlibs exposed.
    let _entries = eval("script {\n    local x = math.floor(3.7)\n    local s = string.upper(\"hi\")\n}");
}

#[test]
fn native_host_function_is_callable_from_script_blocks() {
    let calls = Rc::new(Cell::new(0));
    let observed = Rc::clone(&calls);
    let _entries = eval_with("script {\n    notify(41)\n}", |rt| {
        rt.register_function("notify", move |args| {
            assert_eq!(args, &[Value::Int(41)]);
            observed.set(observed.get() + 1);
            Ok(Value::Nil)
        });
    });
    assert_eq!(calls.get(), 1);
}

#[test]
fn lua_host_function_is_callable_from_expressions_and_scripts() {
    let mut runtime = Runtime::new().unwrap();
    let double = runtime.lua().create_function(|_, value: i64| Ok(value * 2)).unwrap();
    runtime.register_lua_function("double", double);
    let source = Source::new("<test>", "value = double(21)\nscript {\n    assert(double(3) == 6)\n}");
    let doc = scorium_core::parse(&source).unwrap();
    let out = runtime.evaluate(&doc, &source, Path::new(".")).unwrap();
    assert_eq!(leaf(&out.entries, "value"), &Value::Int(42));
}

#[test]
fn script_globals_and_library_mutations_do_not_leak_between_blocks() {
    let _entries = eval(
        "script {\n    leaked = 1\n    math.abs = nil\n}\nscript {\n    assert(leaked == nil)\n    assert(math.abs(-1) == 1)\n}",
    );
}

#[test]
fn script_cannot_reach_shared_vm_state_through_base_functions() {
    let _entries =
        eval("script {\n    assert(collectgarbage == nil)\n    assert(getmetatable == nil)\n    assert(load == nil)\n}");
}

#[test]
fn script_cannot_load_files_or_code() {
    let _entries = eval(
        "script {\n    assert(dofile == nil)\n    assert(loadfile == nil)\n    assert(require == nil)\n    assert(string.dump == nil)\n    assert((\"\").dump == nil)\n    assert(string.pack == nil and (\"\").pack == nil and string.unpack == nil)\n    assert(warn == nil)\n    assert(utf8.len('h\\u{e9}') == 2)\n}",
    );
}

#[test]
fn script_cannot_read_a_file_through_loadfile() {
    let dir = std::env::temp_dir().join(format!("scorium-loadfile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let secret = dir.join("secret.lua");
    std::fs::write(&secret, "return 'TOPSECRET'").unwrap();
    let src = format!("script {{\n    local f = loadfile({:?})\n    error(f())\n}}", secret.display().to_string());
    let kind = eval_err(&src);
    let message = kind.to_string();
    assert_eq!(kind.code().map(|c| c.to_string()).as_deref(), Some("scorium::eval::script_error"));
    assert!(!message.contains("TOPSECRET"), "{message}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn script_environment_is_an_allowlist() {
    let _entries = eval(
        "script {\n    local names = {}\n    for k in pairs(_G) do names[#names + 1] = k end\n    table.sort(names)\n    assert(table.concat(names, ' ') == '_G _VERSION assert error ipairs math next pairs pcall print rawequal rawget rawlen rawset select setmetatable string table tonumber tostring type utf8 xpcall', table.concat(names, ' '))\n}",
    );
}

#[test]
fn script_math_has_no_randomness_or_compat_functions() {
    let _entries = eval(
        "script {\n    for _, name in ipairs({'random', 'randomseed', 'atan2', 'cosh', 'sinh', 'tanh', 'pow', 'frexp', 'ldexp', 'log10', 'deg', 'rad'}) do\n        assert(math[name] == nil, name)\n    end\n    assert(math.floor(2.5) == 2)\n}",
    );
}

#[test]
fn includes_merge_into_includer() {
    let dir = std::env::temp_dir().join(format!("scorium-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("theme.scor"), "@accent = teal\n").unwrap();
    let main_src = "include \"theme.scor\"\ncolor_name = $accent";
    let source = Source::new(dir.join("main.scor").display().to_string(), main_src);
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let out = runtime.evaluate(&doc, &source, &dir).unwrap_or_else(|e| panic!("{}", e.kind));
    assert_eq!(leaf(&out.entries, "color_name"), &Value::Str("teal".into()));
    assert!(out.entries.iter().any(|e| matches!(e, Entry::Include(_))));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn include_cycle_is_detected() {
    let dir = std::env::temp_dir().join(format!("scorium-test-cycle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.scor"), "include \"b.scor\"\n").unwrap();
    std::fs::write(dir.join("b.scor"), "include \"a.scor\"\n").unwrap();
    let source = Source::new(dir.join("a.scor").display().to_string(), std::fs::read_to_string(dir.join("a.scor")).unwrap());
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let err = runtime.evaluate(&doc, &source, &dir).expect_err("expected a cycle error");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::IncludeCycle { .. }), "{:?}", err.kind);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn includes_can_be_disabled_by_host() {
    let source = Source::new("<test>", "include \"whatever.scor\"");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::with_options(RuntimeOptions {
        include_policy: IncludePolicy { enabled: false, allow_parent_traversal: false },
        ..RuntimeOptions::default()
    })
    .unwrap();
    let err = runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected includes-disabled error");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::IncludesDisabled { .. }));
}

#[test]
fn default_include_policy_rejects_absolute_paths() {
    let dir = std::env::temp_dir().join(format!("scorium-test-absolute-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("outside.scor");
    std::fs::write(&target, "value = exposed\n").unwrap();
    let src = format!("include {:?}", target.display().to_string());
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let err = runtime.evaluate(&doc, &source, &dir).expect_err("absolute include must be denied");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{:?}", err.kind);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dots_inside_a_filename_are_not_parent_traversal() {
    let dir = std::env::temp_dir().join(format!("scorium-test-dot-name-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("theme..scor"), "value = allowed\n").unwrap();
    let source = Source::new("<test>", "include \"theme..scor\"");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let out = runtime.evaluate(&doc, &source, &dir).unwrap();
    assert_eq!(leaf(&out.entries, "value"), &Value::Str("allowed".into()));
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn default_include_policy_rejects_symlink_escapes() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("scorium-test-symlink-{}", std::process::id()));
    let base = root.join("base");
    let outside = root.join("outside.scor");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(&outside, "value = exposed\n").unwrap();
    symlink(&outside, base.join("linked.scor")).unwrap();
    let source = Source::new("<test>", "include \"linked.scor\"");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let err = runtime.evaluate(&doc, &source, &base).expect_err("symlink escape must be denied");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{:?}", err.kind);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn loop_budget_prevents_runaway_while() {
    let runtime = Runtime::with_options(RuntimeOptions { max_loop_iterations: 100, ..RuntimeOptions::default() }).unwrap();
    let source = Source::new("<test>", "local n = 0\nwhile true do\n    n = n + 1\nend");
    let doc = scorium_core::parse(&source).unwrap();
    let err = runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected loop budget error");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::LoopBudgetExceeded { .. }));
}

#[test]
fn call_depth_limit_prevents_recursive_function_stack_overflow() {
    let runtime = Runtime::with_options(RuntimeOptions { max_function_call_depth: 16, ..RuntimeOptions::default() }).unwrap();
    let source = Source::new("<test>", "fn recurse() {\n    return recurse()\n}\nvalue = recurse()");
    let doc = scorium_core::parse(&source).unwrap();
    let err = runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected recursive call limit");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::CallDepthExceeded { .. }), "{:?}", err.kind);
}

#[test]
fn lua_memory_limit_prevents_unbounded_allocation() {
    let runtime =
        Runtime::with_options(RuntimeOptions { max_lua_memory_bytes: 512 * 1024, ..RuntimeOptions::default() }).unwrap();
    let source = Source::new("<test>", "script {\n    local huge = string.rep(\"x\", 2 * 1024 * 1024)\n}");
    let doc = scorium_core::parse(&source).unwrap();
    let err = runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected Lua allocation to be bounded");
    assert!(matches!(err.kind, scorium_lua::EvalErrorKind::ScriptError { .. }), "{:?}", err.kind);
}

fn eval_err_with_options(src: &str, options: RuntimeOptions) -> scorium_lua::EvalErrorKind {
    let runtime = Runtime::with_options(options).unwrap();
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).unwrap();
    runtime.evaluate(&doc, &source, Path::new(".")).expect_err("expected eval error").kind
}

#[test]
fn instruction_budget_cannot_be_caught_by_pcall() {
    let options = RuntimeOptions { max_script_instructions: 100_000, ..RuntimeOptions::default() };
    let kind = eval_err_with_options(
        "script {\n    local caught = 0\n    while true do\n        pcall(function() while true do end end)\n        caught = caught + 1\n        if caught > 1000 then error('budget was swallowed') end\n    end\n}",
        options,
    );
    let message = kind.to_string();
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ScriptError { .. }), "{kind:?}");
    assert!(message.contains("instruction budget"), "{message}");
}

#[test]
fn instruction_budget_cannot_be_caught_by_xpcall() {
    let options = RuntimeOptions { max_script_instructions: 100_000, ..RuntimeOptions::default() };
    let kind = eval_err_with_options(
        "script {\n    local caught = 0\n    while true do\n        xpcall(function() while true do end end, function(e) return e end)\n        caught = caught + 1\n        if caught > 1000 then error('budget was swallowed') end\n    end\n}",
        options,
    );
    assert!(kind.to_string().contains("instruction budget"), "{kind}");
}

#[test]
fn pcall_still_catches_ordinary_errors() {
    let _entries = eval("script {\n    local ok, err = pcall(error, 'boom')\n    assert(not ok and err == 'boom')\n    assert(select('#', pcall(function() return 1, 2 end)) == 3)\n}");
}

#[test]
fn each_script_block_gets_a_fresh_budget() {
    let runtime =
        Runtime::with_options(RuntimeOptions { max_script_instructions: 100_000, ..RuntimeOptions::default() }).unwrap();
    let spin = "script {\n    for i = 1, 20000 do end\n}\n";
    let source = Source::new("<test>", spin.repeat(5));
    let doc = scorium_core::parse(&source).unwrap();
    runtime.evaluate(&doc, &source, Path::new(".")).unwrap();
}

#[test]
fn catastrophic_pattern_backtracking_is_bounded_by_the_budget() {
    let options = RuntimeOptions { max_script_instructions: 1_000_000, ..RuntimeOptions::default() };
    let started = std::time::Instant::now();
    let kind = eval_err_with_options(
        "script {\n    local s = string.rep('a', 40)\n    local ok = pcall(string.find, s, string.rep('a-', 12) .. 'b')\n    s:find(string.rep('a-', 12) .. 'b')\n}",
        options,
    );
    assert!(kind.to_string().contains("instruction budget"), "{kind}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "took {:?}", started.elapsed());
}

#[test]
fn plain_find_and_huge_table_moves_are_bounded_by_the_budget() {
    let options = RuntimeOptions { max_script_instructions: 1_000_000, ..RuntimeOptions::default() };
    let kind = eval_err_with_options("script {\n    table.move({}, 1, 1e15, 2)\n}", options.clone());
    assert!(kind.to_string().contains("instruction budget"), "{kind}");
    let kind = eval_err_with_options(
        "script {\n    local t = setmetatable({}, { __len = function() return 1e15 end })\n    table.insert(t, 1, 'x')\n}",
        options.clone(),
    );
    assert!(kind.to_string().contains("instruction budget"), "{kind}");
    let kind = eval_err_with_options(
        "script {\n    local s = string.rep('a', 2000000)\n    s:find(string.rep('a', 1000) .. 'b', 1, true)\n}",
        options,
    );
    assert!(kind.to_string().contains("instruction budget"), "{kind}");
}

#[test]
fn pattern_functions_keep_lua_semantics() {
    let _entries = eval(
        r#"script {
    assert(string.find("hello world", "o w") == 5)
    assert(select(2, ("hello"):find("l+")) == 4)
    assert(string.find("a.b", ".", 1, true) == 2)
    assert(string.find("abc", "b", -1) == nil)
    assert(string.match("  trim  ", "^%s*(.-)%s*$") == "trim")
    local k, v = string.match("key = value", "(%w+)%s*=%s*(%w+)")
    assert(k == "key" and v == "value")
    assert(string.match("abc", "()b") == 2)
    local words = {}
    for w in ("one two  three"):gmatch("%a+") do words[#words + 1] = w end
    assert(table.concat(words, ",") == "one,two,three")
    local out, n = string.gsub("hello world", "o", "0")
    assert(out == "hell0 w0rld" and n == 2)
    assert(string.gsub("abc", "%w", "%0%0") == "aabbcc")
    assert(string.gsub("$name is $age", "%$(%w+)", { name = "ann", age = 7 }) == "ann is 7")
    assert(string.gsub("abc", "b", function(c) return c:upper() end) == "aBc")
    assert(string.gsub("abc", "", "-") == "-a-b-c-")
    assert(string.gsub("abc", "x*", "-") == "-a-b-c-")
    assert(string.gsub("aaa", "a", "b", 2) == "bba")
    assert(string.gsub("hello", "^h", "j") == "jello")
    assert(not pcall(string.find, "a", "[a"))
    assert(not pcall(string.gsub, "a", "a", "%2"))
    assert(table.remove({1, 2, 3}) == 3)
    local t = {1, 3}
    table.insert(t, 2, 2)
    assert(table.concat(t, ",") == "1,2,3")
    assert(table.concat(table.move({1, 2, 3}, 1, 3, 2, {}), ",", 2, 4) == "1,2,3")
}"#,
    );
}

fn include_err(base: &Path, src: &str, allow_parent_traversal: bool) -> scorium_lua::EvalErrorKind {
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::with_options(RuntimeOptions {
        include_policy: IncludePolicy { enabled: true, allow_parent_traversal },
        ..RuntimeOptions::default()
    })
    .unwrap();
    runtime.evaluate(&doc, &source, base).expect_err("expected an include error").kind
}

/// A relative spelling of `target` from the current directory (`../../..`
/// up to the filesystem root, then down), so the base dir is relative.
fn relative_from_cwd(target: &Path) -> std::path::PathBuf {
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let target = target.canonicalize().unwrap();
    let mut relative = std::path::PathBuf::new();
    for _ in cwd.components().skip(1) {
        relative.push("..");
    }
    relative.join(target.strip_prefix("/").unwrap())
}

#[cfg(unix)]
#[test]
fn symlink_escapes_are_denied_for_relative_base_dirs() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("scorium-test-relative-base-{}", std::process::id()));
    let base = root.join("base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(root.join("outside.scor"), "value = exposed\n").unwrap();
    symlink(root.join("outside.scor"), base.join("linked.scor")).unwrap();
    let kind = include_err(&relative_from_cwd(&base), "include \"linked.scor\"", false);
    assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{kind:?}");
    std::fs::remove_dir_all(&root).ok();
}

fn traversal_runtime() -> Runtime {
    Runtime::with_options(RuntimeOptions {
        include_policy: IncludePolicy { enabled: true, allow_parent_traversal: true },
        ..RuntimeOptions::default()
    })
    .unwrap()
}

#[cfg(unix)]
#[test]
fn parent_traversal_opt_in_stays_inside_the_include_root() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("scorium-test-traversal-{}", std::process::id()));
    let base = root.join("project");
    std::fs::create_dir_all(base.join("sub")).unwrap();
    std::fs::write(base.join("sub").join("a.scor"), "include \"../theme.scor\"\n").unwrap();
    std::fs::write(base.join("theme.scor"), "@accent = teal\n").unwrap();
    std::fs::write(root.join("secret.scor"), "secret = 1\n").unwrap();
    std::fs::write(base.join("sub").join("escape.scor"), "include \"../../secret.scor\"\n").unwrap();
    symlink(root.join("secret.scor"), base.join("link.scor")).unwrap();

    // `..` may move between directories inside the root.
    let source = Source::new("<test>", "include \"sub/a.scor\"\nx = $accent");
    let doc = scorium_core::parse(&source).unwrap();
    let out = traversal_runtime().evaluate(&doc, &source, &base).unwrap();
    assert_eq!(leaf(&out.entries, "x"), &Value::Str("teal".into()));

    // ...but never out of it, from the entry file or from an included one:
    // the root stays the entry's directory for the whole evaluation.
    for src in ["include \"../secret.scor\"", "include \"sub/escape.scor\"", "include \"sub/../link.scor\""] {
        let kind = include_err(&base, src, true);
        assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{src}: {kind:?}");
    }
    // Absolute paths stay denied.
    let absolute = format!("include {:?}", root.join("secret.scor").display().to_string());
    let kind = include_err(&base, &absolute, true);
    assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{kind:?}");
    std::fs::remove_dir_all(&root).ok();
}

#[cfg(unix)]
#[test]
fn a_missing_include_target_is_checked_through_its_nearest_existing_parent() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("scorium-test-missing-{}", std::process::id()));
    let base = root.join("project");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(root.join("outside")).unwrap();
    symlink(root.join("outside"), base.join("linked")).unwrap();

    // Missing inside the root: the read fails with include_io.
    let kind = include_err(&base, "include \"nowhere/missing.scor\"", false);
    assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludeIo { .. }), "{kind:?}");
    // Missing, but its nearest existing parent is outside the root: denied.
    let kind = include_err(&base, "include \"linked/missing.scor\"", false);
    assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludePathDenied { .. }), "{kind:?}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn filesystem_root_works_as_an_include_base() {
    let kind = include_err(Path::new("/"), "include \"scorium-no-such-file-anywhere.scor\"", false);
    assert!(matches!(kind, scorium_lua::EvalErrorKind::IncludeIo { .. }), "{kind:?}");
}

#[test]
fn script_print_goes_to_the_log_sink() {
    let source = Source::new("<test>", "script {\n    print('hello', 1, 2.5, nil, true)\n    print()\n}\nx = 1");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let out = runtime.evaluate(&doc, &source, Path::new(".")).unwrap();
    assert_eq!(out.log, vec!["hello\t1\t2.5\tnil\ttrue".to_string(), String::new()]);
    assert!(out.warnings.is_empty());
}

#[test]
fn script_log_survives_a_failed_evaluation() {
    let source = Source::new("<test>", "script {\n    print('before')\n    error('boom')\n}");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    runtime.evaluate(&doc, &source, Path::new(".")).unwrap_err();
    assert_eq!(runtime.take_log(), vec!["before".to_string()]);
}

#[test]
fn script_output_is_capped() {
    let source = Source::new("<test>", "script {\n    for i = 1, 100000 do print(string.rep('x', 100)) end\n}");
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::new().unwrap();
    let out = runtime.evaluate(&doc, &source, Path::new(".")).unwrap();
    assert!(out.log.len() <= 1001, "{}", out.log.len());
    assert!(out.log.last().unwrap().contains("truncated"));
}

#[test]
fn memory_limit_cannot_be_caught_by_pcall() {
    let options = RuntimeOptions { max_lua_memory_bytes: 1024 * 1024, ..RuntimeOptions::default() };
    let kind = eval_err_with_options(
        "script {\n    local ok = pcall(string.rep, 'x', 16 * 1024 * 1024)\n    error('survived: ' .. tostring(ok))\n}",
        options,
    );
    assert!(kind.to_string().contains("memory limit"), "{kind}");
}

#[test]
fn parameters_and_loop_variables_are_not_reassigned() {
    let entries = eval("fn f(a) {\n    a = a + 1\n    return a\n}\nx = f(1)");
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(leaf(&entries, "a"), &Value::Int(2));
    assert_eq!(leaf(&entries, "x"), &Value::Int(1));
    let entries = eval("for i = 1, 2 do\n    i = i * 10\nend");
    let values: Vec<_> = entries
        .iter()
        .map(|e| match e {
            Entry::Leaf(l) => l.value.clone(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(values, vec![Value::Int(10), Value::Int(20)]);
    // A local still advances a loop counter.
    let entries = eval("local i = 0\nwhile i < 3 do\n    i = i + 1\nend\nx = i");
    assert_eq!(leaf(&entries, "x"), &Value::Int(3));
}

#[test]
fn integer_for_loops_are_exact_and_stop_before_overflow() {
    let entries = eval("for i = 9007199254740993, 9007199254740993 do\n    x = i\nend");
    assert_eq!(entries.len(), 1);
    assert_eq!(leaf(&entries, "x"), &Value::Int(9_007_199_254_740_993));
    let entries = eval("for i = 9223372036854775806, 9223372036854775807 do\n    x = i\nend");
    assert_eq!(entries.len(), 2);
    let entries = eval("for i = -9223372036854775807, -9223372036854775807 - 1, -1 do\n    x = i\nend");
    assert_eq!(entries.len(), 2);
    let entries = eval("for i = 0.5, 2 do\n    x = i\nend");
    let Entry::Leaf(last) = entries.last().unwrap() else { panic!() };
    assert_eq!((entries.len(), &last.value), (2, &Value::Float(1.5)));
}

fn eval_limited(src: &str, options: RuntimeOptions) -> Result<Vec<Entry>, scorium_lua::EvalErrorKind> {
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse(&source).unwrap();
    let runtime = Runtime::with_options(options).unwrap();
    runtime.evaluate(&doc, &source, Path::new(".")).map(|out| out.entries).map_err(|error| error.kind)
}

#[test]
fn step_budget_counts_loop_iterations_and_calls() {
    let steps = |n| RuntimeOptions { max_eval_steps: n, ..RuntimeOptions::default() };
    assert!(eval_limited("for i = 1, 3 do\n    x = i\nend", steps(3)).is_ok());
    let kind = eval_limited("for i = 1, 4 do\n    x = i\nend", steps(3)).unwrap_err();
    assert!(matches!(kind, scorium_lua::EvalErrorKind::StepBudgetExceeded { limit: 3, .. }), "{kind:?}");
    // Two iterations plus two calls are four steps.
    let src = "fn f() {\n}\nfor i = 1, 2 do\n    f()\nend";
    assert!(eval_limited(src, steps(4)).is_ok());
    assert!(eval_limited(src, steps(3)).is_err());
    // Host function calls are steps; color methods are not.
    let mut runtime = Runtime::with_options(steps(1)).unwrap();
    runtime.register_function("h", |_| Ok(Value::Int(1)));
    let source = Source::new("<test>", "@c = #808080\na = c.darken(0.5).lighten(0.5)\nb = h()\nc = h()");
    let doc = scorium_core::parse(&source).unwrap();
    let kind = runtime.evaluate(&doc, &source, Path::new(".")).unwrap_err().kind;
    assert!(matches!(kind, scorium_lua::EvalErrorKind::StepBudgetExceeded { .. }), "{kind:?}");
    // Exponential recursion stops long before the depth limit would.
    let fib = "fn fib(n) {\n    if n < 2 then\n        return n\n    end\n    return fib(n - 1) + fib(n - 2)\n}\nx = fib(30)";
    assert!(matches!(eval_limited(fib, steps(1000)), Err(scorium_lua::EvalErrorKind::StepBudgetExceeded { .. })));
}

#[test]
fn string_size_limit_counts_utf8_bytes() {
    let bytes = |n| RuntimeOptions { max_string_bytes: n, ..RuntimeOptions::default() };
    let src = "@a = abcdefghij\n@b = $a$a\nx = $b";
    assert!(eval_limited(src, bytes(20)).is_ok());
    let kind = eval_limited(src, bytes(19)).unwrap_err();
    assert!(matches!(kind, scorium_lua::EvalErrorKind::StringSizeExceeded { limit: 19, .. }), "{kind:?}");
    assert!(eval_limited("x = \"éé\"", bytes(3)).is_err());
    assert!(eval_limited("x = \"éé\"", bytes(4)).is_ok());
    assert!(eval_limited("x = abcd", bytes(3)).is_err());
    assert!(eval_limited("x = cert.pem", bytes(7)).is_err());
    // Host function results count too.
    let mut runtime = Runtime::with_options(bytes(3)).unwrap();
    runtime.register_function("long", |_| Ok(Value::List(vec![Value::Str("abcd".into())])));
    let source = Source::new("<test>", "x = long()");
    let doc = scorium_core::parse(&source).unwrap();
    let kind = runtime.evaluate(&doc, &source, Path::new(".")).unwrap_err().kind;
    assert!(matches!(kind, scorium_lua::EvalErrorKind::StringSizeExceeded { .. }), "{kind:?}");
}

#[test]
fn list_size_limit_is_per_list() {
    let items = |n| RuntimeOptions { max_list_items: n, ..RuntimeOptions::default() };
    assert!(eval_limited("x = [1, 2, 3]", items(3)).is_ok());
    assert!(eval_limited("x = [[1, 2, 3], [4, 5, 6]]", items(3)).is_ok());
    let kind = eval_limited("x = [1, 2, 3, 4]", items(3)).unwrap_err();
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ListSizeExceeded { limit: 3, .. }), "{kind:?}");
    let mut runtime = Runtime::with_options(items(2)).unwrap();
    runtime.register_function("many", |_| Ok(Value::List(vec![Value::Int(1); 3])));
    let source = Source::new("<test>", "x = many()");
    let doc = scorium_core::parse(&source).unwrap();
    let kind = runtime.evaluate(&doc, &source, Path::new(".")).unwrap_err().kind;
    assert!(matches!(kind, scorium_lua::EvalErrorKind::ListSizeExceeded { .. }), "{kind:?}");
}

#[test]
fn deep_recursion_within_the_configured_depth_does_not_overflow_the_stack() {
    let options = RuntimeOptions { max_function_call_depth: 10_000, ..RuntimeOptions::default() };
    let src = "fn f(n) {\n    if n == 0 then\n        return 0\n    end\n    return f(n - 1) + 1\n}\nx = f(5000)";
    let entries = eval_limited(src, options).unwrap();
    assert_eq!(leaf(&entries, "x"), &Value::Int(5000));
}

#[test]
fn deep_nesting_within_a_large_configured_limit_evaluates() {
    let src = format!("x = {}1{}", "(".repeat(20_000), ")".repeat(20_000));
    let source = Source::new("<test>", src);
    let doc = scorium_core::parse_with_nesting_limit(&source, 1_000_000).unwrap();
    let runtime = Runtime::new().unwrap();
    let out = runtime.evaluate(&doc, &source, Path::new(".")).unwrap();
    assert_eq!(leaf(&out.entries, "x"), &Value::Int(1));
    let nested = format!("x = {}1", "- ".repeat(20_000));
    let source = Source::new("<test>", nested);
    let doc = scorium_core::parse_with_nesting_limit(&source, 1_000_000).unwrap();
    assert_eq!(scorium_format::format(&doc).len(), "x = \n".len() + 20_000 * 3 + 1 - 2);
}
