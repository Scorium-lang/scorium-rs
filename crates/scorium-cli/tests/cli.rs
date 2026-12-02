//! End-to-end tests that run the `scorium` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scorium(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scorium")).args(args).current_dir(dir).output().expect("run scorium")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scorium-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_denied_for_a_bare_file_name() {
    let dir = temp_dir("symlink");
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(dir.join("secret.scor"), "secret = \"TOPSECRET\"\n").unwrap();
    std::os::unix::fs::symlink(dir.join("secret.scor"), root.join("safe.scor")).unwrap();
    std::fs::write(root.join("main.scor"), "include \"safe.scor\"\n").unwrap();

    let output = scorium(&root, &["eval", "main.scor"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stdout}");
    assert!(!stdout.contains("TOPSECRET"), "{stdout}");
    assert!(stderr.contains("scorium::eval::include_path_denied"), "{stderr}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn includes_next_to_a_bare_file_name_still_work() {
    let dir = temp_dir("relative");
    std::fs::write(dir.join("a.scor"), "x = 1\n").unwrap();
    std::fs::write(dir.join("main.scor"), "include \"a.scor\"\n").unwrap();
    let output = scorium(&dir, &["eval", "main.scor"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("x = 1"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn script_print_does_not_corrupt_check_json() {
    let dir = temp_dir("print");
    std::fs::write(dir.join("main.scor"), "script {\n    print(\"INJECTED\")\n}\n").unwrap();
    let output = scorium(&dir, &["check", "main.scor", "--json"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("stdout is exactly one JSON value");
    assert_eq!(result["ok"], true);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "INJECTED\n");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn json_modes_print_one_json_value_on_failure() {
    let dir = temp_dir("json-failure");
    std::fs::write(dir.join("bad-parse.scor"), "x = [\n").unwrap();
    std::fs::write(dir.join("bad-eval.scor"), "x = 1 / 0\n").unwrap();
    for (args, code) in [
        (["parse", "--json", "bad-parse.scor"], "scorium::parse::unexpected_eof"),
        (["eval", "--json", "bad-parse.scor"], "scorium::parse::unexpected_eof"),
        (["eval", "--json", "bad-eval.scor"], "scorium::eval::division_by_zero"),
        (["eval", "--json", "missing.scor"], "scorium::cli::io"),
    ] {
        let output = scorium(&dir, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let result: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{args:?}: stdout is not one JSON value: {e}"));
        assert_eq!(result["ok"], false, "{args:?}");
        assert_eq!(result["diagnostics"][0]["code"], code, "{args:?}");
        assert!(result["language_version"].is_string());
    }
    std::fs::remove_dir_all(&dir).ok();
}
