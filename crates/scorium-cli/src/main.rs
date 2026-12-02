//! `scorium`: the command-line front end for the Scorium configuration
//! language.
//!
//! Subcommands:
//!
//! ```text
//! scorium check <file>          parse + evaluate; report diagnostics
//! scorium parse <file>          print the parsed syntax tree
//! scorium fmt <file>            format a file in place
//! scorium fmt --check <file>    exit non-zero if a file isn't formatted,
//!                                printing a line diff of what would change
//! scorium eval <file>           print the evaluated configuration tree
//! scorium eval <file> --json    print it as tagged-value JSON instead,
//!                                using the same encoding as scorium-spec's
//!                                conformance fixtures (conformance/README.md)
//! ```
//!
//! `check` and `eval` run against a *generic* runtime: no host functions
//! or schema are attached, because those are application-specific and a
//! real embedding application supplies its own. Control flow, variables,
//! arithmetic, includes, and `script { }` blocks all work without a host;
//! only host-registered operations are unavailable. See `docs/EMBEDDING.md`
//! for how a host wires those in.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use miette::Diagnostic as _;
use scorium_core::entry::Entry;
use scorium_core::{diagnostic, parse, Source, Span, Value, SCORIUM_LANGUAGE_VERSION};
use scorium_format::format;
use scorium_lua::Runtime;

mod portable;

#[derive(Parser)]
#[command(name = "scorium", version, about = "Check, format, parse, and evaluate .scor configuration files")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Parse and evaluate a file, reporting any diagnostics found.
    Check {
        /// Path to a `.scor` file.
        path: PathBuf,
        /// Report a stable machine-readable result.
        #[arg(long)]
        json: bool,
    },
    /// Parse a file and print its syntax tree for debugging.
    Parse {
        /// Path to a `.scor` file.
        path: PathBuf,
        /// Print the stable, implementation-neutral syntax tree.
        #[arg(long)]
        json: bool,
    },
    /// Format a file. Without `--check`, the file is rewritten in place.
    Fmt {
        /// Path to a `.scor` file.
        path: PathBuf,
        /// Exit non-zero without writing if the file isn't already formatted.
        #[arg(long)]
        check: bool,
    },
    /// Parse, evaluate, and print the resulting configuration tree.
    Eval {
        /// Path to a `.scor` file.
        path: PathBuf,
        /// Print tagged-value JSON (scorium-spec's conformance encoding)
        /// instead of the human-readable outline.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Check { path, json } => run_check(&path, json),
        Command::Parse { path, json } => run_parse(&path, json),
        Command::Fmt { path, check } => run_fmt(&path, check),
        Command::Eval { path, json } => run_eval(&path, json),
    }
}

/// Reads a `.scor` file into a [`Source`], or prints an error and returns a
/// failure code. Keeping this in one place means every subcommand reports
/// a missing/unreadable file the same way.
fn load(path: &Path) -> Result<Source, ExitCode> {
    match Source::from_path(path) {
        Ok(source) => Ok(source),
        Err(err) => {
            eprintln!("error: cannot read {}: {err}", path.display());
            Err(ExitCode::FAILURE)
        }
    }
}

/// The directory a file's relative `include "..."` paths resolve against.
/// A bare file name (`main.scor`) has an empty parent, which means the
/// current directory.
fn base_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Writes the messages scripts printed to the log sink to stderr, one per
/// line, in every mode (tooling contract: they never reach stdout).
fn print_script_log(runtime: &Runtime, output: Option<&scorium_lua::EvalOutput>) {
    let lines = match output {
        Some(output) => output.log.clone(),
        None => runtime.take_log(),
    };
    for line in lines {
        eprintln!("{line}");
    }
}

/// Reports a parse error through `miette` with the source excerpt attached.
fn print_parse_error(err: scorium_core::SyntaxError, source: &Source) {
    eprintln!("{:?}", diagnostic::with_source(err, source));
}

fn position_json(text: &str, byte_offset: usize) -> serde_json::Value {
    let mut offset = byte_offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let character = prefix[line_start..].encode_utf16().count();
    serde_json::json!({ "line": line, "character": character })
}

fn check_diagnostic(
    code: String,
    message: String,
    source_name: &str,
    text: &str,
    span: Span,
    severity: &str,
) -> serde_json::Value {
    serde_json::json!({
        "code": code,
        "stage": code.split("::").nth(1).unwrap_or("cli"),
        "severity": severity,
        "message": message,
        "source": source_name,
        "range": {
            "start": position_json(text, span.start as usize),
            "end": position_json(text, span.end as usize),
        },
        "related": [],
    })
}

fn cli_diagnostic(code: &str, message: String, source_name: &str) -> serde_json::Value {
    check_diagnostic(code.to_string(), message, source_name, "", Span::default(), "error")
}

fn print_check_json(path: &Path, ok: bool, entries: Option<usize>, diagnostics: Vec<serde_json::Value>) {
    let mut result = serde_json::json!({
        "ok": ok,
        "language_version": SCORIUM_LANGUAGE_VERSION,
        "source": path.display().to_string(),
        "diagnostics": diagnostics,
    });
    if let Some(entries) = entries {
        result["entries"] = serde_json::json!(entries);
    }
    println!("{}", serde_json::to_string_pretty(&result).expect("check results are always representable as JSON"));
}

/// Reads `path`. On failure reports it, as the `check --json` object when
/// `json` is set, and returns the exit code.
fn load_for(path: &Path, json: bool) -> Result<Source, ExitCode> {
    if !json {
        return load(path);
    }
    Source::from_path(path).map_err(|err| {
        let diagnostic = cli_diagnostic("scorium::cli::io", err.to_string(), &path.display().to_string());
        print_check_json(path, false, None, vec![diagnostic]);
        ExitCode::FAILURE
    })
}

/// Reports a parse failure, as the `check --json` object when `json` is
/// set (tooling contract: `--json` output is one JSON value even on
/// failure).
fn report_parse_failure(path: &Path, json: bool, err: scorium_core::SyntaxError, source: &Source) -> ExitCode {
    if json {
        let code = err.code().map(|code| code.to_string()).unwrap_or_else(|| "scorium::parse::unknown".into());
        let diagnostic = check_diagnostic(code, err.to_string(), source.name(), source.text(), err.span(), "error");
        print_check_json(path, false, None, vec![diagnostic]);
    } else {
        print_parse_error(err, source);
    }
    ExitCode::FAILURE
}

/// Reports a failure to start the runtime, as JSON when `json` is set.
fn report_runtime_failure(path: &Path, json: bool, err: impl std::fmt::Display, source: &Source) -> ExitCode {
    if json {
        print_check_json(path, false, None, vec![cli_diagnostic("scorium::cli::runtime", err.to_string(), source.name())]);
    } else {
        eprintln!("error: failed to start evaluation runtime: {err}");
    }
    ExitCode::FAILURE
}

/// Reports an evaluation failure, as JSON when `json` is set.
fn report_eval_failure(path: &Path, json: bool, err: scorium_lua::EvalError) -> ExitCode {
    if json {
        let code = err.kind.code().map(|code| code.to_string()).unwrap_or_else(|| "scorium::eval::unknown".into());
        let diagnostic = check_diagnostic(code, err.kind.to_string(), err.src.name(), err.src.text(), err.kind.span(), "error");
        print_check_json(path, false, None, vec![diagnostic]);
    } else {
        eprintln!("{:?}", err.report());
    }
    ExitCode::FAILURE
}

fn run_check(path: &Path, json: bool) -> ExitCode {
    let source = match load_for(path, json) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let doc = match parse(&source) {
        Ok(doc) => doc,
        Err(err) => return report_parse_failure(path, json, err, &source),
    };
    let runtime = match Runtime::new() {
        Ok(rt) => rt,
        Err(err) => return report_runtime_failure(path, json, err, &source),
    };
    let result = runtime.evaluate(&doc, &source, base_dir(path));
    print_script_log(&runtime, result.as_ref().ok());
    match result {
        Ok(output) => {
            if json {
                let diagnostics = output
                    .warnings
                    .iter()
                    .map(|warning| {
                        check_diagnostic(
                            "scorium::eval::warning".into(),
                            warning.clone(),
                            source.name(),
                            source.text(),
                            Span::default(),
                            "warning",
                        )
                    })
                    .collect();
                print_check_json(path, true, Some(output.entries.len()), diagnostics);
                return ExitCode::SUCCESS;
            }
            for warning in &output.warnings {
                eprintln!("warning: {warning}");
            }
            println!(
                "{}: ok ({} entries, generic runtime -- no schema or host functions attached)",
                path.display(),
                output.entries.len()
            );
            ExitCode::SUCCESS
        }
        Err(err) => report_eval_failure(path, json, err),
    }
}

fn run_parse(path: &Path, json: bool) -> ExitCode {
    let source = match load_for(path, json) {
        Ok(s) => s,
        Err(code) => return code,
    };
    match parse(&source) {
        Ok(doc) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&portable::document(&doc)).expect("AST is always representable as JSON")
                );
            } else {
                println!("{:#?}", doc);
            }
            ExitCode::SUCCESS
        }
        Err(err) => report_parse_failure(path, json, err, &source),
    }
}

fn run_fmt(path: &Path, check: bool) -> ExitCode {
    let source = match load(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let doc = match parse(&source) {
        Ok(doc) => doc,
        Err(err) => {
            print_parse_error(err, &source);
            return ExitCode::FAILURE;
        }
    };
    let formatted = format(&doc);
    if check {
        if formatted == source.text() {
            ExitCode::SUCCESS
        } else {
            eprintln!("{}: not formatted (run `scorium fmt {}` to fix)", path.display(), path.display());
            print_format_diff(source.text(), &formatted);
            ExitCode::FAILURE
        }
    } else {
        match std::fs::write(path, formatted.as_bytes()) {
            Ok(()) => {
                println!("{}: formatted", path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: cannot write {}: {err}", path.display());
                ExitCode::FAILURE
            }
        }
    }
}

fn run_eval(path: &Path, json: bool) -> ExitCode {
    let source = match load_for(path, json) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let doc = match parse(&source) {
        Ok(doc) => doc,
        Err(err) => return report_parse_failure(path, json, err, &source),
    };
    let runtime = match Runtime::new() {
        Ok(rt) => rt,
        Err(err) => return report_runtime_failure(path, json, err, &source),
    };
    let result = runtime.evaluate(&doc, &source, base_dir(path));
    print_script_log(&runtime, result.as_ref().ok());
    match result {
        Ok(output) => {
            for warning in &output.warnings {
                eprintln!("warning: {warning}");
            }
            if json {
                let encoded = serde_json::json!({
                    "type": "entries",
                    "value": output.entries.iter().map(entry_to_json).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&encoded).expect("entries are always representable as JSON"));
            } else {
                print_entries(&output.entries, 0);
                // Make it explicit that this is the generic tree: host-registered
                // functions and schema validation are an embedding application's
                // responsibility, not something the standalone CLI can provide.
                eprintln!(
                    "(evaluated against the generic runtime: {} entries; host \
                     functions and schema validation require an embedding application)",
                    output.entries.len()
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => report_eval_failure(path, json, err),
    }
}

/// Encodes an evaluated entry using the same tagged-value JSON scheme
/// `scorium-spec`'s conformance fixtures use (`conformance/README.md`),
/// so `scorium eval --json`'s output is directly comparable to a fixture's
/// `expect` field rather than inventing a second, CLI-only encoding.
fn entry_to_json(entry: &Entry) -> serde_json::Value {
    match entry {
        Entry::Leaf(leaf) => serde_json::json!({
            "kind": "leaf",
            "key": leaf.key,
            "value": value_to_json(&leaf.value),
        }),
        Entry::Node(node) => serde_json::json!({
            "kind": "node",
            "name": node.name,
            "header": node.header,
            "children": node.children.iter().map(entry_to_json).collect::<Vec<_>>(),
        }),
        Entry::Include(inc) => serde_json::json!({
            "kind": "include",
            "path": inc.path,
        }),
        Entry::HostCall(call) => serde_json::json!({
            "kind": "hostCall",
            "name": call.name,
            "args": call.args.iter().map(value_to_json).collect::<Vec<_>>(),
            "result": call.result.as_ref().map(value_to_json),
        }),
    }
}

fn value_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Int(n) => serde_json::json!({ "type": "int", "value": n.to_string() }),
        Value::Float(f) => serde_json::json!({ "type": "float", "value": format_float(*f) }),
        Value::Bool(b) => serde_json::json!({ "type": "bool", "value": b }),
        Value::Nil => serde_json::json!({ "type": "nil" }),
        Value::Str(s) => serde_json::json!({ "type": "string", "value": s }),
        Value::Color(c) => serde_json::json!({
            "type": "color",
            "value": format!("#{:02X}{:02X}{:02X}{:02X}", c.r, c.g, c.b, c.a),
        }),
        Value::Duration(d) => serde_json::json!({
            "type": "duration",
            "value": format!("{}{}", format_float(d.amount), d.unit.suffix()),
        }),
        Value::List(items) => serde_json::json!({
            "type": "list",
            "value": items.iter().map(value_to_json).collect::<Vec<_>>(),
        }),
    }
}

/// Matches the fixed tokens `conformance/README.md`'s tagged-value encoding
/// requires for the three floats native JSON numbers can't represent.
fn format_float(f: f64) -> String {
    if f.is_nan() {
        "nan".to_string()
    } else if f == f64::INFINITY {
        "inf".to_string()
    } else if f == f64::NEG_INFINITY {
        "-inf".to_string()
    } else {
        f.to_string()
    }
}

/// A minimal LCS-based line diff, formatted like a compact unified diff.
/// Good enough for a config file's typical formatter changes (spacing,
/// comment normalization) without pulling in a diff crate for one CLI flag.
fn print_format_diff(original: &str, formatted: &str) {
    let a: Vec<&str> = original.lines().collect();
    let b: Vec<&str> = formatted.lines().collect();
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > 4_000_000 {
        eprintln!("(diff omitted: file too large)");
        return;
    }
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            println!("- {}", a[i]);
            i += 1;
        } else {
            println!("+ {}", b[j]);
            j += 1;
        }
    }
    while i < n {
        println!("- {}", a[i]);
        i += 1;
    }
    while j < m {
        println!("+ {}", b[j]);
        j += 1;
    }
}

/// Prints an evaluated entry tree as an indented, human-readable outline.
/// Distinct from the `Debug` impl (which exposes every field): this is the
/// shape an embedding application's user would recognise as "the config".
fn print_entries(entries: &[Entry], depth: usize) {
    let indent = "  ".repeat(depth);
    for entry in entries {
        match entry {
            Entry::Leaf(leaf) => {
                println!("{}{} = {}", indent, leaf.key, format_value(&leaf.value));
            }
            Entry::Node(node) => {
                if let Some(header) = &node.header {
                    println!("{}{} {} {{", indent, node.name, header);
                } else {
                    println!("{}{} {{", indent, node.name);
                }
                print_entries(&node.children, depth + 1);
                println!("{indent}}}");
            }
            Entry::Include(inc) => {
                if let Some(resolved) = &inc.resolved_path {
                    println!("{}include {:?} -> {}", indent, inc.path, resolved.display());
                } else {
                    println!("{}include {:?}", indent, inc.path);
                }
            }
            Entry::HostCall(call) => {
                println!("{}{}()", indent, call.name);
            }
        }
    }
}

/// Renders a value for the `eval` outline. Strings are quoted so they're
/// distinguishable from booleans/numbers/identifiers, matching how a reader
/// would expect config output to look.
fn format_value(value: &Value) -> String {
    match value {
        Value::Str(s) => format!("{s:?}"),
        _ => value.to_string(),
    }
}
