use std::fs;

use assert_cmd::Command;
use indoc::indoc;
use predicates::prelude::*;
use tempfile::TempDir;

#[allow(deprecated)]
fn cmd() -> Command {
    Command::cargo_bin("review-plz").unwrap()
}

#[test]
fn schema_command_outputs_valid_json_schema() {
    let output = cmd().arg("schema").assert().success().get_output().stdout.clone();
    let parsed: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert!(parsed.get("properties").is_some());
}

#[test]
fn schema_example_outputs_valid_review_report() {
    let output = cmd()
        .args(["schema", "--example"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let parsed: review_plz::ReviewReport = serde_json::from_slice(&output).unwrap();
    assert_eq!(parsed.items.len(), 1);
}

#[test]
fn render_reads_stdin_and_defaults_to_plain_without_ansi() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("demo.rs"),
        indoc! {r#"
            fn main() {
                let v = vec![1].pop().unwrap();
            }
        "#},
    )
    .unwrap();

    let payload = serde_json::json!({
        "items": [{
            "severity": "warning",
            "title": "Avoid unwrap",
            "spans": [{
                "file": "demo.rs",
                "line": 2,
                "target": "unwrap()",
                "label": "panics on empty vec"
            }]
        }]
    })
    .to_string();

    cmd()
        .args(["render", "--root", dir.path().to_str().unwrap()])
        .write_stdin(payload)
        .assert()
        .success()
        .stdout(predicate::str::contains("warning[R1]: Avoid unwrap"))
        .stdout(predicate::str::contains("^^^^^^^^ panics on empty vec"))
        .stdout(predicate::str::contains("\x1b[").not())
        .stderr(predicate::str::is_empty());
}

#[test]
fn strict_mode_fails_with_exit_code_1_and_hint_on_line_drift() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("demo.rs"),
        indoc! {r#"
            fn a() {}
            fn b() {
                risky();
            }
        "#},
    )
    .unwrap();

    let payload = serde_json::json!({
        "items": [{
            "title": "Drifted span",
            "spans": [{
                "file": "demo.rs",
                "line": 1,
                "target": "risky()"
            }]
        }]
    })
    .to_string();

    cmd()
        .args([
            "render",
            "--root",
            dir.path().to_str().unwrap(),
            "--strict",
        ])
        .write_stdin(payload)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("error:"))
        .stderr(predicate::str::contains("Hint: update `line` to 3"));
}

#[test]
fn check_json_reports_structured_error_and_hint() {
    let dir = TempDir::new().unwrap();
    let payload = serde_json::json!({
        "items": [{
            "title": "Missing file",
            "spans": [{
                "file": "does_not_exist.rs",
                "line": 1
            }]
        }]
    })
    .to_string();

    let output = cmd()
        .args([
            "check",
            "--root",
            dir.path().to_str().unwrap(),
            "--format",
            "json",
        ])
        .write_stdin(payload)
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();

    let parsed: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(parsed["ok"], false);
    assert!(parsed["error"]["message"].as_str().unwrap().contains("does_not_exist.rs"));
    assert!(parsed["error"]["hint"].as_str().unwrap().contains("--root"));
}

#[test]
fn invalid_cli_usage_exits_with_code_2() {
    cmd()
        .args(["render", "--unknown-flag"])
        .assert()
        .code(2);
}
