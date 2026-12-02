use std::cell::RefCell;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use miette::Diagnostic;
use scorium_core::entry::Entry;
use scorium_core::{ColorValue, DurationUnit, DurationValue, Source, Value};
use scorium_lua::{Runtime, RuntimeOptions};
use scorium_schema::{DuplicateKeyPolicy, NodeSchema, NodeSchemaBuilder, Schema, SchemaBuilder, SchemaErrorKind, ValueType};
use serde_json::Value as Json;

const VERSION: &str = "v0.2.1";
const EXPECTED_FIXTURES: usize = 56;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFixtureDir(PathBuf);

impl TempFixtureDir {
    fn new() -> Result<Self, String> {
        let suffix = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("scorium-conformance-{}-{suffix}", std::process::id()));
        fs::create_dir(&path).map_err(|error| format!("create {}: {error}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for TempFixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stable_v0_2_1_conformance_corpus() {
    let root = fixture_root();
    let mut fixture_paths = Vec::new();
    for category in ["values", "evaluation", "diagnostics", "formatter", "sandbox", "schema"] {
        let mut paths = fs::read_dir(root.join(category))
            .unwrap_or_else(|error| panic!("read {}: {error}", root.join(category).display()))
            .map(|entry| entry.expect("read fixture path").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
            .collect::<Vec<_>>();
        paths.sort();
        fixture_paths.extend(paths);
    }

    assert_eq!(fixture_paths.len(), EXPECTED_FIXTURES, "unexpected fixture count under {}", root.display());

    let mut failures = Vec::new();
    for path in &fixture_paths {
        if let Err(error) = run_fixture(path) {
            failures.push(format!("{}: {error}", path.strip_prefix(&root).unwrap_or(path).display()));
        }
    }

    assert!(
        failures.is_empty(),
        "Scorium 0.2.1 conformance failed ({}/{} passed):\n{}",
        EXPECTED_FIXTURES - failures.len(),
        EXPECTED_FIXTURES,
        failures.join("\n")
    );
}

/// The draft corpus for the next language version, run only when
/// `SCORIUM_NEXT_FIXTURES` points at a `conformance/next` directory. It
/// lists every failing fixture instead of stopping at the first.
#[test]
fn next_conformance_corpus() {
    let Some(root) = std::env::var_os("SCORIUM_NEXT_FIXTURES").map(PathBuf::from) else { return };
    // Debug builds need more stack per nesting level than a test thread
    // has; give the corpus the stack of a main thread.
    std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || run_next_corpus(root)).unwrap().join().unwrap();
}

/// Draft fixtures that would abort the whole test process. A Scorium
/// `fn` call takes a few KiB of host stack, so 5000 nested calls do not
/// fit in 8 MiB.
const KNOWN_STACK_OVERFLOWS: &[&str] = &["sandbox/deep-recursion-within-configured-depth.json"];

fn run_next_corpus(root: PathBuf) {
    let mut fixture_paths = Vec::new();
    for category in ["values", "evaluation", "diagnostics", "formatter", "sandbox", "schema", "script"] {
        let Ok(entries) = fs::read_dir(root.join(category)) else { continue };
        let mut paths = entries
            .map(|entry| entry.expect("read fixture path").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
            .collect::<Vec<_>>();
        paths.sort();
        fixture_paths.extend(paths);
    }
    let mut failures = Vec::new();
    for path in &fixture_paths {
        let relative = path.strip_prefix(&root).unwrap_or(path);
        if KNOWN_STACK_OVERFLOWS.iter().any(|known| relative == Path::new(known)) {
            failures.push(format!("{}: not run, it overflows the host stack", relative.display()));
            continue;
        }
        if let Err(error) = run_fixture(path) {
            let first_line = error.lines().next().unwrap_or_default().to_string();
            failures.push(format!("{}: {first_line}", path.strip_prefix(&root).unwrap_or(path).display()));
        }
    }
    assert!(
        failures.is_empty(),
        "next conformance: {}/{} passed, failing:\n{}",
        fixture_paths.len() - failures.len(),
        fixture_paths.len(),
        failures.join("\n")
    );
}

fn fixture_root() -> PathBuf {
    std::env::var_os("SCORIUM_SPEC_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("conformance").join(VERSION))
}

fn run_fixture(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let fixture: Json = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let name = string_field(&fixture, "name")?;

    if skip_for_capabilities(&fixture, &["lua"]) {
        return Ok(());
    }

    if fixture.get("input").is_some() {
        return run_formatter_fixture(&fixture).map_err(|error| format!("{name}: {error}"));
    }

    if fixture.get("schema").is_some() {
        return run_schema_fixture(&fixture).map_err(|error| format!("{name}: {error}"));
    }

    if fixture.get("calls").is_some() {
        return Err(format!("{name}: exported-callback calls are not supported"));
    }

    let (actual, log, captured) = evaluate_fixture(&fixture)?;
    if let Some(expected) = fixture.get("expect_log") {
        let expected = expected.as_array().ok_or("expect_log must be an array")?;
        let expected = expected.iter().map(|line| line.as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
        if log != expected {
            return Err(format!("{name}: expected log {expected:?}, got {log:?}"));
        }
    }
    if let Some(expected) = fixture.get("expect_captured") {
        let expected = expected.as_array().ok_or("expect_captured must be an array")?;
        if captured.len() != expected.len() {
            return Err(format!("{name}: expected {} capture calls, got {}", expected.len(), captured.len()));
        }
        for (index, (actual, expected)) in captured.iter().zip(expected).enumerate() {
            let expected = expected.as_array().ok_or("captured call must be an array")?;
            if actual.len() != expected.len() {
                return Err(format!("{name}: capture call {index}: expected {} arguments, got {actual:?}", expected.len()));
            }
            for (value, expected) in actual.iter().zip(expected) {
                compare_value(value, expected, &format!("capture[{index}]")).map_err(|error| format!("{name}: {error}"))?;
            }
        }
    }
    if let Some(expected_error) = fixture.get("expect_error") {
        let expected_code = string_field(expected_error, "code")?;
        return match actual {
            Err(actual_code) if actual_code == expected_code => Ok(()),
            Err(actual_code) => Err(format!("{name}: expected error {expected_code}, got {actual_code}")),
            Ok(_) => Err(format!("{name}: expected error {expected_code}, evaluation succeeded")),
        };
    }

    let entries = actual.map_err(|code| format!("{name}: unexpected diagnostic {code}"))?;
    let expected = fixture.get("expect").ok_or_else(|| format!("{name}: missing expect"))?;
    if string_field(expected, "type")? != "entries" {
        return Err(format!("{name}: only entries expectations are supported"));
    }
    compare_entries(&entries, array_field(expected, "value")?, "root").map_err(|error| format!("{name}: {error}"))
}

fn run_formatter_fixture(fixture: &Json) -> Result<(), String> {
    let input = string_field(fixture, "input")?;
    let expected = string_field(fixture, "output")?;
    let source = Source::new("<formatter-fixture>", input);
    let document = scorium_core::parse(&source).map_err(|error| format!("parse failed: {error}"))?;
    let actual = scorium_format::format(&document);
    if actual != expected {
        return Err(format!("formatter output mismatch\nexpected: {expected:?}\nactual:   {actual:?}"));
    }

    let canonical_source = Source::new("<formatter-idempotency>", actual.clone());
    let canonical_document =
        scorium_core::parse(&canonical_source).map_err(|error| format!("canonical output failed to parse: {error}"))?;
    let repeated = scorium_format::format(&canonical_document);
    if repeated != actual {
        return Err("formatter output is not idempotent".into());
    }
    Ok(())
}

type Captured = Rc<RefCell<Vec<Vec<Value>>>>;
type Evaluated = (Result<Vec<Entry>, String>, Vec<String>, Vec<Vec<Value>>);

fn evaluate_fixture(fixture: &Json) -> Result<Evaluated, String> {
    let (options, host) = runtime_options(fixture.get("options"))?;
    let mut runtime = Runtime::with_options(options).map_err(|error| format!("initialize runtime: {error}"))?;
    let captured: Captured = Rc::default();
    for (name, value) in host.values {
        runtime.register_value(name, value);
    }
    for name in host.functions {
        match name.as_str() {
            "capture" => {
                let captured = captured.clone();
                runtime.register_function("capture", move |args| {
                    captured.borrow_mut().push(args.to_vec());
                    Ok(Value::Nil)
                });
            }
            other => return Err(format!("host function {other} cannot be expressed in this port")),
        }
    }

    let temp;
    let (source, base_dir) = if let Some(source) = fixture.get("source") {
        (Source::new("<conformance>", source.as_str().ok_or("source must be a string")?), PathBuf::from("."))
    } else {
        temp = TempFixtureDir::new()?;
        let files = fixture.get("files").and_then(Json::as_object).ok_or("fixture needs source or files")?;
        for (relative, contents) in files {
            let relative_path = Path::new(relative);
            if relative_path.is_absolute() || relative_path.components().any(|part| matches!(part, Component::ParentDir)) {
                return Err(format!("unsafe fixture file path: {relative}"));
            }
            let destination = temp.0.join(relative_path);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
            }
            fs::write(&destination, contents.as_str().ok_or("fixture file contents must be strings")?)
                .map_err(|error| format!("write {}: {error}", destination.display()))?;
        }
        let entry = Path::new(string_field(fixture, "entry")?);
        if entry.is_absolute() || entry.components().any(|part| matches!(part, Component::ParentDir)) {
            return Err("unsafe fixture entry path".into());
        }
        let entry_path = temp.0.join(entry);
        let contents = fs::read_to_string(&entry_path).map_err(|error| format!("read {}: {error}", entry_path.display()))?;
        let base = entry_path.parent().ok_or("fixture entry has no parent")?.to_path_buf();
        (Source::new(entry_path.display().to_string(), contents), base)
    };

    let document = match scorium_core::parse_with_nesting_limit(&source, runtime.options().max_nesting_depth) {
        Ok(document) => document,
        Err(error) => return Ok((Err(diagnostic_code(&error)), Vec::new(), Vec::new())),
    };
    let result = match runtime.evaluate(&document, &source, &base_dir) {
        Ok(output) => (Ok(output.entries), output.log),
        Err(error) => (Err(diagnostic_code(&error.kind)), runtime.take_log()),
    };
    let captured = captured.take();
    Ok((result.0, result.1, captured))
}

#[derive(Default)]
struct HostSetup {
    values: Vec<(String, Value)>,
    functions: Vec<String>,
}

fn runtime_options(value: Option<&Json>) -> Result<(RuntimeOptions, HostSetup), String> {
    let mut options = RuntimeOptions::default();
    let mut host = HostSetup::default();
    let Some(value) = value else { return Ok((options, host)) };
    let object = value.as_object().ok_or("options must be an object")?;
    for (key, value) in object {
        if key == "host_values" {
            for (name, value) in value.as_object().ok_or("host_values must be an object")? {
                host.values.push((name.clone(), tagged_value(value)?));
            }
            continue;
        }
        if key == "host_functions" {
            let names = value.as_array().ok_or("host_functions must be an array")?;
            host.functions = names.iter().map(|name| name.as_str().unwrap_or_default().to_string()).collect();
            continue;
        }
        if key == "includes_enabled" {
            options.include_policy.enabled = value.as_bool().ok_or("includes_enabled must be a boolean")?;
            continue;
        }
        if key == "allow_parent_traversal" {
            options.include_policy.allow_parent_traversal = value.as_bool().ok_or("allow_parent_traversal must be a boolean")?;
            continue;
        }
        let number = value.as_u64().ok_or_else(|| format!("option {key} must be a non-negative integer"))?;
        match key.as_str() {
            "max_loop_iterations" => options.max_loop_iterations = number,
            "max_function_call_depth" => {
                options.max_function_call_depth = number.try_into().map_err(|_| format!("option {key} exceeds u32"))?;
            }
            "max_script_instructions" => options.max_script_instructions = number,
            "max_eval_steps" => options.max_eval_steps = number,
            "max_string_bytes" => {
                options.max_string_bytes = number.try_into().map_err(|_| format!("option {key} exceeds usize"))?;
            }
            "max_list_items" => {
                options.max_list_items = number.try_into().map_err(|_| format!("option {key} exceeds usize"))?;
            }
            "max_nesting_depth" => {
                options.max_nesting_depth = number.try_into().map_err(|_| format!("option {key} exceeds usize"))?;
            }
            "max_script_memory_bytes" => {
                options.max_lua_memory_bytes = number.try_into().map_err(|_| format!("option {key} exceeds usize"))?;
            }
            _ => return Err(format!("unknown runtime option {key}")),
        }
    }
    Ok((options, host))
}

fn tagged_value(value: &Json) -> Result<Value, String> {
    let text = || string_field(value, "value");
    Ok(match string_field(value, "type")? {
        "int" => Value::Int(text()?.parse().map_err(|error| format!("{error}"))?),
        "float" => Value::Float(parse_float(text()?)?),
        "bool" => Value::Bool(value.get("value").and_then(Json::as_bool).ok_or("bool value must be a boolean")?),
        "nil" => Value::Nil,
        "string" => Value::Str(text()?.into()),
        "color" => Value::Color(ColorValue::parse_hex(text()?.trim_start_matches('#')).ok_or("bad color")?),
        "duration" => {
            let (amount, unit) = parse_duration(text()?)?;
            Value::Duration(DurationValue::new(amount, unit))
        }
        "list" => Value::List(array_field(value, "value")?.iter().map(tagged_value).collect::<Result<Vec<_>, _>>()?),
        other => return Err(format!("unknown value tag {other}")),
    })
}

fn skip_for_capabilities(fixture: &Json, capabilities: &[&str]) -> bool {
    let has = |name: &str| capabilities.contains(&name);
    fixture
        .get("requires")
        .and_then(Json::as_array)
        .is_some_and(|items| items.iter().filter_map(Json::as_str).any(|name| !has(name)))
        || fixture.get("excludes").and_then(Json::as_array).is_some_and(|items| items.iter().filter_map(Json::as_str).any(has))
}

fn run_schema_fixture(fixture: &Json) -> Result<(), String> {
    let source = Source::new("<schema-fixture>", string_field(fixture, "source")?);
    let document = scorium_core::parse(&source).map_err(|error| format!("parse failed: {error}"))?;
    let runtime = Runtime::new().map_err(|error| format!("initialize runtime: {error}"))?;
    let entries = runtime
        .evaluate(&document, &source, Path::new("."))
        .map_err(|error| format!("evaluation failed: {}", error.kind))?
        .entries;

    let description = fixture.get("schema").and_then(Json::as_object).ok_or("schema must be an object")?;
    let mut builder = Schema::builder();
    if description.get("allow_unknown_nodes").and_then(Json::as_bool).unwrap_or(false) {
        builder = builder.allow_unknown_nodes(true);
    }
    builder = add_schema_keys(builder, description.get("root_keys"))?;
    if let Some(nodes) = description.get("nodes").and_then(Json::as_object) {
        let mut names = nodes.keys().collect::<Vec<_>>();
        names.sort();
        for name in names {
            builder = builder.node(name, build_node_schema(&nodes[name])?);
        }
    }
    let result = builder.build().validate(&entries);
    if fixture.get("expect_valid").and_then(Json::as_bool) == Some(true) {
        return if result.is_valid() { Ok(()) } else { Err(format!("expected valid schema result, got {:?}", result.errors)) };
    }

    let expected = fixture.get("expect_errors").and_then(Json::as_array).ok_or("expect_errors must be an array")?;
    if result.errors.len() != expected.len() {
        return Err(format!("expected {} schema errors, got {}: {:?}", expected.len(), result.errors.len(), result.errors));
    }
    for (index, (actual, expected)) in result.errors.iter().zip(expected).enumerate() {
        let fields = schema_error_fields(actual);
        let expected_code = string_field(expected, "code")?;
        if fields.0 != expected_code
            || expected.get("node").and_then(Json::as_str).is_some_and(|value| fields.1 != Some(value))
            || expected.get("key").and_then(Json::as_str).is_some_and(|value| fields.2 != Some(value))
            || expected.get("suggestion").and_then(Json::as_str).is_some_and(|value| fields.3 != Some(value))
        {
            return Err(format!("schema error {index} mismatch: expected {expected}, got {actual:?}"));
        }
    }
    Ok(())
}

trait SchemaBuilderLike: Sized {
    fn add_key(self, name: &str, value_type: ValueType, required: bool) -> Self;
}

impl SchemaBuilderLike for SchemaBuilder {
    fn add_key(self, name: &str, value_type: ValueType, required: bool) -> Self {
        if required {
            self.required_key(name, value_type)
        } else {
            self.key(name, value_type)
        }
    }
}

impl SchemaBuilderLike for NodeSchemaBuilder {
    fn add_key(self, name: &str, value_type: ValueType, required: bool) -> Self {
        if required {
            self.required_key(name, value_type)
        } else {
            self.key(name, value_type)
        }
    }
}

fn add_schema_keys<T: SchemaBuilderLike>(mut builder: T, value: Option<&Json>) -> Result<T, String> {
    let Some(keys) = value.and_then(Json::as_object) else { return Ok(builder) };
    let mut names = keys.keys().collect::<Vec<_>>();
    names.sort();
    for name in names {
        let key = keys[name].as_object().ok_or("schema key must be an object")?;
        let value_type = schema_value_type(key.get("type").ok_or("schema key needs type")?)?;
        let required = key.get("required").and_then(Json::as_bool).ok_or("schema key required must be a boolean")?;
        builder = builder.add_key(name, value_type, required);
    }
    Ok(builder)
}

fn build_node_schema(value: &Json) -> Result<NodeSchema, String> {
    let object = value.as_object().ok_or("schema node must be an object")?;
    let mut builder = NodeSchema::builder();
    if object.get("allow_unknown_keys").and_then(Json::as_bool).unwrap_or(false) {
        builder = builder.allow_unknown_keys(true);
    }
    let duplicate_policy = match object.get("duplicate_key_policy").and_then(Json::as_str).unwrap_or("error") {
        "error" => DuplicateKeyPolicy::Error,
        "first-wins" => DuplicateKeyPolicy::FirstWins,
        "last-wins" => DuplicateKeyPolicy::LastWins,
        other => return Err(format!("unknown duplicate policy {other}")),
    };
    builder = builder.duplicate_key_policy(duplicate_policy);
    if let Some(headers) = object.get("allowed_headers").and_then(Json::as_array) {
        let allowed = headers
            .iter()
            .map(|header| {
                if header.is_null() {
                    Ok(None)
                } else {
                    header.as_str().map(|value| Some(value.to_string())).ok_or("header must be a string or null")
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        builder = builder.header(move |header| {
            if allowed.iter().any(|candidate| candidate.as_deref() == header) {
                Ok(())
            } else {
                Err("header is not allowed by the fixture".into())
            }
        });
    }
    builder = add_schema_keys(builder, object.get("keys"))?;
    if let Some(nodes) = object.get("nodes").and_then(Json::as_object) {
        let mut names = nodes.keys().collect::<Vec<_>>();
        names.sort();
        for name in names {
            builder = builder.node(name, build_node_schema(&nodes[name])?);
        }
    }
    Ok(builder.build())
}

fn schema_value_type(value: &Json) -> Result<ValueType, String> {
    if let Some(name) = value.as_str() {
        return match name {
            "any" => Ok(ValueType::Any),
            "boolean" => Ok(ValueType::Boolean),
            "color" => Ok(ValueType::Color),
            "duration" => Ok(ValueType::Duration),
            "float" => Ok(ValueType::Float),
            "integer" => Ok(ValueType::Integer),
            "string" => Ok(ValueType::String),
            other => Err(format!("unknown schema value type {other}")),
        };
    }
    let inner = value.get("list").ok_or("schema value type must be a string or list")?;
    Ok(ValueType::List(Box::new(schema_value_type(inner)?)))
}

fn schema_error_fields(error: &SchemaErrorKind) -> (&str, Option<&str>, Option<&str>, Option<&str>) {
    match error {
        SchemaErrorKind::UnknownNode { suggestion, .. } => ("scorium::schema::unknown_node", None, None, suggestion.as_deref()),
        SchemaErrorKind::UnknownKey { name, node, suggestion, .. } => {
            ("scorium::schema::unknown_key", Some(node), Some(name), suggestion.as_deref())
        }
        SchemaErrorKind::WrongType { key, .. } => ("scorium::schema::wrong_type", None, Some(key), None),
        SchemaErrorKind::MissingRequiredKey { key, node, .. } => {
            ("scorium::schema::missing_required_key", Some(node), Some(key), None)
        }
        SchemaErrorKind::DuplicateKey { key, .. } => ("scorium::schema::duplicate_key", None, Some(key), None),
        SchemaErrorKind::InvalidHeader { node, .. } => ("scorium::schema::invalid_header", Some(node), None, None),
    }
}

fn diagnostic_code(diagnostic: &dyn Diagnostic) -> String {
    diagnostic.code().map(|code| code.to_string()).unwrap_or_else(|| "<no diagnostic code>".into())
}

fn compare_entries(actual: &[Entry], expected: &[Json], location: &str) -> Result<(), String> {
    if actual.len() != expected.len() {
        return Err(format!("{location}: expected {} entries, got {}", expected.len(), actual.len()));
    }
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        compare_entry(actual, expected, &format!("{location}[{index}]"))?;
    }
    Ok(())
}

fn compare_entry(actual: &Entry, expected: &Json, location: &str) -> Result<(), String> {
    match (actual, string_field(expected, "kind")?) {
        (Entry::Leaf(actual), "leaf") => {
            compare_string(&actual.key, string_field(expected, "key")?, location, "key")?;
            compare_value(&actual.value, expected.get("value").ok_or("leaf expectation missing value")?, location)
        }
        (Entry::Node(actual), "node") => {
            compare_string(&actual.name, string_field(expected, "name")?, location, "name")?;
            let expected_header = expected.get("header").ok_or("node expectation missing header")?.as_str();
            if actual.header.as_deref() != expected_header {
                return Err(format!("{location}: expected header {expected_header:?}, got {:?}", actual.header));
            }
            compare_entries(&actual.children, array_field(expected, "children")?, &format!("{location}.children"))
        }
        (Entry::Include(actual), "include") => compare_string(&actual.path, string_field(expected, "path")?, location, "path"),
        (Entry::HostCall(_), expected_kind) => Err(format!("{location}: host call cannot match {expected_kind}")),
        (actual, expected_kind) => Err(format!("{location}: expected {expected_kind}, got {}", entry_kind(actual))),
    }
}

fn compare_value(actual: &Value, expected: &Json, location: &str) -> Result<(), String> {
    let tag = string_field(expected, "type")?;
    let matches = match (actual, tag) {
        (Value::Int(actual), "int") => {
            *actual == string_field(expected, "value")?.parse::<i64>().map_err(|error| error.to_string())?
        }
        (Value::Float(actual), "float") => {
            let expected = parse_float(string_field(expected, "value")?)?;
            (actual.is_nan() && expected.is_nan()) || actual == &expected
        }
        (Value::Bool(actual), "bool") => Some(*actual) == expected.get("value").and_then(Json::as_bool),
        (Value::Nil, "nil") => expected.get("value").is_none(),
        (Value::Str(actual), "string") => actual == string_field(expected, "value")?,
        (Value::Color(actual), "color") => format!("#{}", actual.to_hex(true)) == string_field(expected, "value")?,
        (Value::Duration(actual), "duration") => {
            let (amount, unit) = parse_duration(string_field(expected, "value")?)?;
            actual.amount == amount && actual.unit == unit
        }
        (Value::List(actual), "list") => {
            let expected = array_field(expected, "value")?;
            if actual.len() != expected.len() {
                false
            } else {
                for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                    compare_value(actual, expected, &format!("{location}[{index}]"))?;
                }
                true
            }
        }
        _ => false,
    };
    if matches {
        Ok(())
    } else {
        Err(format!("{location}: expected {expected}, got {actual:?}"))
    }
}

fn parse_float(value: &str) -> Result<f64, String> {
    match value {
        "nan" => Ok(f64::NAN),
        "inf" => Ok(f64::INFINITY),
        "-inf" => Ok(f64::NEG_INFINITY),
        value => value.parse::<f64>().map_err(|error| error.to_string()),
    }
}

fn parse_duration(value: &str) -> Result<(f64, DurationUnit), String> {
    for suffix in ["ms", "s", "m"] {
        if let Some(amount) = value.strip_suffix(suffix) {
            return Ok((amount.parse::<f64>().map_err(|error| error.to_string())?, DurationUnit::parse(suffix).unwrap()));
        }
    }
    Err(format!("invalid duration fixture value {value}"))
}

fn compare_string(actual: &str, expected: &str, location: &str, field: &str) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{location}: expected {field} {expected:?}, got {actual:?}"))
    }
}

fn entry_kind(entry: &Entry) -> &'static str {
    match entry {
        Entry::Leaf(_) => "leaf",
        Entry::Node(_) => "node",
        Entry::Include(_) => "include",
        Entry::HostCall(_) => "hostcall",
    }
}

fn string_field<'a>(value: &'a Json, field: &str) -> Result<&'a str, String> {
    value.get(field).and_then(Json::as_str).ok_or_else(|| format!("{field} must be a string"))
}

fn array_field<'a>(value: &'a Json, field: &str) -> Result<&'a [Json], String> {
    value.get(field).and_then(Json::as_array).map(Vec::as_slice).ok_or_else(|| format!("{field} must be an array"))
}
