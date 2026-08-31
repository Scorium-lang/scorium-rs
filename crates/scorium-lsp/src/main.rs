use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use miette::Diagnostic as _;
use scorium_core::{parse, Source, Span, SCORIUM_LANGUAGE_VERSION};
use serde_json::{json, Value};

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(stdin.lock(), stdout.lock())
}

fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut documents = HashMap::<String, String>::new();
    let mut shutdown = false;
    while let Some(message) = read_message(&mut input)? {
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        let id = message.get("id").cloned();
        match method {
            "initialize" => respond(
                &mut output,
                id,
                json!({
                    "capabilities": {
                        "textDocumentSync": 1,
                        "documentFormattingProvider": true
                    },
                    "serverInfo": { "name": "scorium-lsp", "version": env!("CARGO_PKG_VERSION") },
                    "experimental": { "scoriumLanguageVersion": SCORIUM_LANGUAGE_VERSION }
                }),
            )?,
            "shutdown" => {
                shutdown = true;
                respond(&mut output, id, Value::Null)?;
            }
            "exit" => break,
            "textDocument/didOpen" => {
                let document = &message["params"]["textDocument"];
                if let (Some(uri), Some(text)) = (document["uri"].as_str(), document["text"].as_str()) {
                    documents.insert(uri.to_string(), text.to_string());
                    publish(&mut output, uri, text)?;
                }
            }
            "textDocument/didChange" => {
                let uri = message["params"]["textDocument"]["uri"].as_str();
                let text = message["params"]["contentChanges"]
                    .as_array()
                    .and_then(|changes| changes.last())
                    .and_then(|change| change["text"].as_str());
                if let (Some(uri), Some(text)) = (uri, text) {
                    documents.insert(uri.to_string(), text.to_string());
                    publish(&mut output, uri, text)?;
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = message["params"]["textDocument"]["uri"].as_str() {
                    documents.remove(uri);
                    notify(&mut output, "textDocument/publishDiagnostics", json!({ "uri": uri, "diagnostics": [] }))?;
                }
            }
            "textDocument/formatting" => {
                let uri = message["params"]["textDocument"]["uri"].as_str().unwrap_or_default();
                let edits = documents.get(uri).map_or_else(Vec::new, |text| format_edits(uri, text));
                respond(&mut output, id, json!(edits))?;
            }
            _ if id.is_some() => respond_error(&mut output, id, -32601, "method not found")?,
            _ => {}
        }
        if shutdown && method == "exit" {
            break;
        }
    }
    Ok(())
}

fn read_message(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?;
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_message(output: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(value).expect("LSP messages are JSON");
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(&body)?;
    output.flush()
}

fn respond(output: &mut impl Write, id: Option<Value>, result: Value) -> io::Result<()> {
    write_message(output, &json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": result }))
}

fn respond_error(output: &mut impl Write, id: Option<Value>, code: i32, message: &str) -> io::Result<()> {
    write_message(
        output,
        &json!({
            "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": { "code": code, "message": message }
        }),
    )
}

fn notify(output: &mut impl Write, method: &str, params: Value) -> io::Result<()> {
    write_message(output, &json!({ "jsonrpc": "2.0", "method": method, "params": params }))
}

fn publish(output: &mut impl Write, uri: &str, text: &str) -> io::Result<()> {
    notify(output, "textDocument/publishDiagnostics", json!({ "uri": uri, "diagnostics": diagnostics(uri, text) }))
}

fn diagnostics(uri: &str, text: &str) -> Vec<Value> {
    let source = Source::new(uri, text);
    let document = match parse(&source) {
        Ok(document) => document,
        Err(error) => {
            let code = error.code().map(|code| code.to_string()).unwrap_or_else(|| "scorium::parse::unknown".into());
            return vec![json!({
                "range": range(text, error.span()),
                "severity": 1,
                "code": code,
                "source": "scorium",
                "message": error.to_string(),
            })];
        }
    };

    // No host functions/values are registered and no application schema
    // is known here -- this only catches errors the language itself
    // defines (undefined interpolation, unknown functions, division by
    // zero, include failures, sandbox limits, and `script {}` running
    // through the same sandboxed Lua state `scorium` and `scorium-lua`
    // hosts use). It does not know whether a bare identifier a host
    // would resolve via `hostValues`/`register_value` is "supposed" to
    // be undefined here.
    let Ok(runtime) = scorium_lua::Runtime::new() else { return Vec::new() };
    let base_dir = uri_to_base_dir(uri);
    match runtime.evaluate(&document, &source, &base_dir) {
        Ok(_) => Vec::new(),
        Err(error) => {
            // `error.src` may be an included file's source, not `source`
            // above, when the failure happened inside an `include` --
            // positions are computed against whichever text the span
            // actually indexes into, but are still published under the
            // edited document's own `uri` (there is no multi-document
            // diagnostic fan-out here yet).
            let error_text = error.src.text();
            vec![json!({
                "range": range(error_text, error.kind.span()),
                "severity": 1,
                "code": error.kind.code().map(|code| code.to_string()).unwrap_or_else(|| "scorium::eval::unknown".into()),
                "source": "scorium",
                "message": error.kind.to_string(),
            })]
        }
    }
}

fn uri_to_base_dir(uri: &str) -> std::path::PathBuf {
    uri.strip_prefix("file://")
        .map(std::path::Path::new)
        .and_then(|path| path.parent())
        .map(|parent| parent.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

fn format_edits(uri: &str, text: &str) -> Vec<Value> {
    let source = Source::new(uri, text);
    let Ok(document) = parse(&source) else { return Vec::new() };
    let formatted = scorium_format::format(&document);
    if formatted == text {
        return Vec::new();
    }
    vec![json!({
        "range": { "start": { "line": 0, "character": 0 }, "end": position(text, text.len()) },
        "newText": formatted,
    })]
}

fn range(text: &str, span: Span) -> Value {
    json!({ "start": position(text, span.start as usize), "end": position(text, span.end as usize) })
}

fn position(text: &str, byte_offset: usize) -> Value {
    let mut offset = byte_offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let start = prefix.rfind('\n').map_or(0, |index| index + 1);
    json!({ "line": line, "character": prefix[start..].encode_utf16().count() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn diagnostics_use_stable_codes_and_utf16_positions() {
        let values = diagnostics("file:///settings.scor", "name = \"😀\\q\"\n");
        assert_eq!(values[0]["code"], "scorium::lex::unexpected_char");
        assert_eq!(values[0]["range"]["start"], json!({ "line": 0, "character": 10 }));
    }

    #[test]
    fn diagnostics_run_evaluation_when_syntax_is_valid() {
        let values = diagnostics("file:///settings.scor", "port = 1 / 0\n");
        assert_eq!(values[0]["code"], "scorium::eval::division_by_zero");
    }

    #[test]
    fn diagnostics_are_empty_for_a_document_that_evaluates_cleanly() {
        let values = diagnostics("file:///settings.scor", "port = 8080\n");
        assert!(values.is_empty(), "{values:?}");
    }

    #[test]
    fn initialize_and_format_round_trip_over_lsp_framing() {
        let messages = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": {
                "uri": "file:///demo.scor", "text": "name=1\n"
            } } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting", "params": {
                "textDocument": { "uri": "file:///demo.scor" }, "options": { "tabSize": 4, "insertSpaces": true }
            } }),
        ];
        let mut input = Vec::new();
        for message in messages {
            let body = serde_json::to_vec(&message).unwrap();
            write!(input, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
            input.extend(body);
        }
        let mut output = Vec::new();
        serve(Cursor::new(input), &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("scoriumLanguageVersion"));
        assert!(text.contains("name = 1\\n"));
    }
}
