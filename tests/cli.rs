//! Verify that the executable selects an input mode before opening a configuration file.

use std::process::Command;

#[test]
fn config_conflicts_with_every_explicit_run_flag() {
    let dir = tempfile::tempdir().unwrap();
    let flags: &[&[&str]] = &[
        &["--model-url", "https://model.example"],
        &["--model-name", "fixture"],
        &["--api-key", "fixture-secret"],
        &["--effort", "medium"],
        &["--url", "https://catalog.example"],
        &["--query", "books"],
        &["--output", "records"],
        &["--proxy", "http://127.0.0.1:7890"],
        &["--username", "user"],
        &["--password", "fixture-secret"],
        &["--chromium", "chromium"],
        &["--single-file"],
        &["--expand-attachments"],
        &["-v"],
    ];
    for flag in flags {
        let output = Command::new(env!("CARGO_BIN_EXE_dbsearcher"))
            .current_dir(dir.path())
            .args(["--config", "absent.toml"])
            .args(*flag)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{flag:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("cannot be used"), "{stderr}");
        assert!(!stderr.contains("fixture-secret"));
    }
    assert!(!dir.path().join("records").exists());
}
