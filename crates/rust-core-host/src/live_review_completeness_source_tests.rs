//! A changed file whose syntax cannot be read does not stop the review of the others, and is
//! never presented as reviewed (#193): it is marked, and named in the review's `parse_errors`. Uses the actual pinned Wasm guests
//! and native Rust API, not a mocked or Python semantic result.
use super::*;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git").args(args).current_dir(repo)
        .output().expect("git available on CI");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    let staged_dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
        .expect("mandatory release CI provisions verified parser components");
    let wasm = tempfile::tempdir().expect("Wasm staging");
    for name in ["python_parser.wasm", "js_ts_parser.wasm", "yaml_parser.wasm"] {
        let source = Path::new(&staged_dir).join(name);
        assert!(source.is_file(), "trusted parser component absent: {}", source.display());
        std::fs::copy(source, wasm.path().join(name)).expect("copy pinned component");
    }
    std::fs::write(wasm.path().join("parser_manifest.json"), json!({
        "schema_version": 1,
        "parsers": {
            "python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]},
            "javascript": {"plugin_id": "js-ts", "wasm": "js_ts_parser.wasm", "extensions": [".js"]},
            "yaml": {"plugin_id": "yaml", "wasm": "yaml_parser.wasm", "extensions": [".yaml"]}
        },
        "extension_index": {".py": "python", ".js": "javascript", ".yaml": "yaml"}
    }).to_string()).expect("isolated manifest");

    let repo = tempfile::tempdir().expect("git repository");
    git(repo.path(), &["init"]);
    git(repo.path(), &["config", "user.name", "IntentumDiff Acceptance"]);
    git(repo.path(), &["config", "user.email", "test@example.invalid"]);
    std::fs::write(repo.path().join("good.py"), "answer = 1\n").unwrap();
    std::fs::write(repo.path().join("broken.js"), "function f() { return 1; }\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "baseline"]);
    (repo, wasm)
}

fn review(repo: &Path, wasm: &Path) -> Value {
    review_with(repo, wasm, "{}")
}

fn review_with(repo: &Path, wasm: &Path, config: &str) -> Value {
    let response = live_handle_review_impl(
        repo.to_str().expect("UTF-8 repo"), "HEAD", "", config,
        wasm.to_str().expect("UTF-8 Wasm staging"),
    ).expect("structured Rust result");
    serde_json::from_str(&response).expect("valid JSON envelope")
}

fn file<'a>(result: &'a Value, name: &str) -> &'a Value {
    result["commit_diff"]["file_diffs"].as_array().into_iter().flatten()
        .find(|diff| diff["new_filename"] == name).unwrap_or_else(|| panic!("no {name}: {result:#}"))
}

fn assert_not_reviewed(result: &Value, name: &str) {
    assert!(result.get("fallback").is_none(), "{result:#}");
    let diff = file(result, name);
    assert_eq!(diff["metadata"]["review_status"], "not_reviewed", "{diff:#}");
    assert_eq!(diff["is_fallback"], true, "{diff:#}");
    assert_eq!(diff["is_style_only"], false, "{diff:#}");
    assert!(!diff["parse_errors"].as_array().unwrap().is_empty(), "{diff:#}");
    let errors = result["commit_diff"]["parse_errors"].as_array().expect("array");
    assert_eq!(errors.len(), 1, "only the broken file: {errors:?}");
    assert!(errors[0].as_str().unwrap().starts_with(&format!("{name}: ")), "{errors:?}");
}

#[test]
fn mixed_review_keeps_the_other_files_and_marks_the_broken_one() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("broken.js"), "function f(\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert_not_reviewed(&result, "broken.js");
    let good = file(&result, "good.py");
    assert_eq!(good["is_fallback"], false, "{result:#}");
    assert_eq!(good["changes"].as_array().map(Vec::len), Some(1), "{result:#}");
    assert_eq!(result["metadata"]["cross_file_index_status"], "partial", "{result:#}");
    assert_eq!(result["metadata"]["index_errors"][0]["path"], "broken.js", "{result:#}");
    assert_eq!(result["metadata"]["index_errors"][0]["code"], "parser_error", "{result:#}");

    // Independent valid control: same pinned parser bytes can certify both
    // changes and may not be made to fail indiscriminately.
    std::fs::write(repo.path().join("broken.js"), "function f() { return 2; }\n").unwrap();
    let valid = review(repo.path(), wasm.path());
    assert!(valid.get("commit_diff").is_some(),
        "two valid changed files must still be reviewable: {valid:#}");
    assert!(valid.get("fallback").is_none(), "{valid:#}");
    let files = valid["commit_diff"]["file_diffs"].as_array().expect("complete file list");
    assert_eq!(files.len(), 2, "do not drop a valid changed file: {valid:#}");
    assert!(files.iter().all(|d| d["is_fallback"] == false && d["parse_errors"] == json!([])),
        "{valid:#}");
}

#[test]
fn python_only_review_keeps_the_other_files_and_marks_the_broken_one() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("other.py"), "def f():\n    return 1\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "second module"]);
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("other.py"), "def f(\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert_not_reviewed(&result, "other.py");
    assert_eq!(file(&result, "good.py")["changes"].as_array().map(Vec::len), Some(1), "{result:#}");
}

/// A parser that refuses a file outright (`{"error": ...}`) keeps its own message. A rule that
/// protects the file cannot be checked then, so the review stops rather than pass over it.
#[test]
fn file_a_parser_refuses_is_marked_unless_a_rule_protects_it() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("config.yaml"), "a: 1\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "config"]);
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("config.yaml"), "a: [1,\n").unwrap();
    let policy = |language: &str| std::fs::write(repo.path().join("intentumdiff.yaml"),
        format!("protected:\n  - {{language: {language}, path: a, severity: immutable}}\n")).unwrap();

    policy("json");
    let result = review(repo.path(), wasm.path());
    assert_not_reviewed(&result, "config.yaml");
    let message = file(&result, "config.yaml")["metadata"]["plugin_error"].as_str().expect("the parser's message");
    assert_eq!(result["commit_diff"]["parse_errors"][0], format!("config.yaml: {message}"));

    policy("yaml");
    let result = review(repo.path(), wasm.path());
    assert!(result.get("commit_diff").is_none(), "{result:#}");
    let reason = result["fallback"].as_str().unwrap();
    assert!(reason.starts_with("config.yaml: guardrail evaluation requires parsed trees"), "{reason}");
}

/// A host that turned text comparisons off gets the parser's refusal, not a text comparison.
#[test]
fn file_a_parser_refuses_declines_the_review_when_text_fallback_is_off() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("config.yaml"), "a: 1\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "config"]);
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("config.yaml"), "a: [1,\n").unwrap();
    assert_not_reviewed(&review(repo.path(), wasm.path()), "config.yaml");
    let declined = review_with(repo.path(), wasm.path(), r#"{"fallback_to_token_diff": false}"#);
    assert!(declined.get("commit_diff").is_none(), "{declined:#}");
    assert!(declined["fallback"].as_str().unwrap().starts_with("config.yaml: "), "{declined:#}");
}

/// Only what core itself marked is let through: a malformed or unmarked result declines.
#[test]
fn unmarked_or_malformed_results_still_decline_the_review() {
    let marked = crate::source_fallback::source_fallback_diff_impl(
        "def f(", "def g(", "a.py", "a.py", "python", "parse_errors").unwrap();
    assert!(certify_review_file(marked.clone(), "a.py", &mut Vec::new()).is_ok());
    for (pointer, value) in [
        ("/metadata/review_status", Value::Null),
        ("/is_fallback", json!(false)),
        ("/changes", json!({})),
        ("/parse_errors", json!([])),
        ("/metadata/engine_owner", json!("python")),
    ] {
        let mut invalid = marked.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        let mut errors = Vec::new();
        assert!(certify_review_file(invalid, "a.py", &mut errors).is_err(), "accepted {pointer}");
        assert!(errors.is_empty());
    }
}
