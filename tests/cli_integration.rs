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
fn check_accepts_maximum_context_lines() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("demo.rs"), "first\nsecond\n").unwrap();
    let payload = serde_json::json!({
        "items": [{
            "title": "Large context",
            "context_lines": usize::MAX,
            "spans": [{ "file": "demo.rs", "line": 1 }]
        }]
    })
    .to_string();

    let output = cmd()
        .args(["check", "--format", "json", "--root", dir.path().to_str().unwrap()])
        .write_stdin(payload)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(result["ok"], true);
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
    assert_eq!(parsed["items"], 1);
    assert_eq!(parsed["spans"], 1);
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

#[test]
fn check_and_render_support_call_tree_and_report_dangling_ref_hint() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("flow.rs"),
        indoc! {r#"
            fn entry() {
                risky();
            }
            fn risky() {
                panic!("boom");
            }
        "#},
    )
    .unwrap();

    let valid_payload = serde_json::json!({
        "title": "Panic path",
        "call_tree": {
            "name": "entry",
            "ref": "N1",
            "children": [
                {
                    "name": "risky",
                    "ref": "N2",
                    "children": [
                        { "kind": "outcome", "name": "panic!" }
                    ]
                }
            ]
        },
        "items": [
            {
                "id": "N1",
                "severity": "note",
                "title": "entry",
                "spans": [{ "file": "flow.rs", "line": 2, "target": "risky()" }]
            },
            {
                "id": "N2",
                "severity": "error",
                "title": "risky",
                "spans": [{ "file": "flow.rs", "line": 5, "target": "panic!(\"boom\")" }]
            }
        ]
    })
    .to_string();

    let check_out = cmd()
        .args([
            "check",
            "--root",
            dir.path().to_str().unwrap(),
            "--format",
            "json",
        ])
        .write_stdin(valid_payload.clone())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let parsed: serde_json::Value = serde_json::from_slice(&check_out).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["call_tree_nodes"], 3);

    cmd()
        .args(["render", "--root", dir.path().to_str().unwrap()])
        .write_stdin(valid_payload)
        .assert()
        .success()
        .stdout(predicate::str::contains("Call Tree:"))
        .stdout(predicate::str::contains("[N2] (error)"))
        .stdout(predicate::str::contains("error[N2]: risky  (called by [N1] entry)"));

    let bad_payload = serde_json::json!({
        "call_tree": { "name": "entry", "ref": "MISSING" },
        "items": [{ "id": "N1", "title": "entry" }]
    })
    .to_string();

    cmd()
        .args(["check", "--root", dir.path().to_str().unwrap()])
        .write_stdin(bad_payload)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unknown item id `MISSING`"))
        .stderr(predicate::str::contains("Hint: available item ids: N1"));
}
