use std::fs;

fn test_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("scorium-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn load_resolves_includes_relative_to_the_file() {
    let dir = test_dir("load");
    fs::write(dir.join("child.scor"), "child = 2\n").unwrap();
    let main = dir.join("main.scor");
    fs::write(&main, "root = 1\ninclude \"child.scor\"\n").unwrap();

    let loaded = scorium::load(&main).unwrap();
    assert_eq!(loaded.source.name(), main.display().to_string());
    assert_eq!(loaded.entries.len(), 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn load_source_keeps_the_diagnostic_name() {
    let runtime = scorium::Runtime::new().unwrap();
    let source = scorium::Source::new("settings.scor", "bad = 1s + 1s\n");
    let error = scorium::load_source_with_runtime(source, ".", &runtime).unwrap_err();
    assert!(error.to_string().contains("cannot apply arithmetic"));
}
