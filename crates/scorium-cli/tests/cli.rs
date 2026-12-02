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
    assert_eq!(result["diagnostics"][0]["severity"], "warning");
    assert!(result["diagnostics"][0]["message"].as_str().unwrap().contains("INJECTED"));
    std::fs::remove_dir_all(&dir).ok();
}
