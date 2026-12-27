//! live-server#24 for commit reviews: a formatting-only Python file in the working tree must not
//! fail the WHOLE workspace review with "Rust batch did not complete every file". The certified
//! batch proves the file style-only and declines it; the commit review serves that proof as the
//! same `generic.style_only_shortcut` review the single-file live diff returns, and every other
//! changed file keeps its semantic diff. Uses the actual pinned Wasm guests, like #193.
use super::*;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git").args(args).current_dir(repo)
        .output().expect("git available on CI");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

const FORMATTED_OLD: &str = "def f(a,b):\n    return a+b\n";
const FORMATTED_NEW: &str = "def f(a, b):\n    return a + b\n";

/// A bundle with Python and JavaScript parsers, and a repo with two Python files and one JS file.
fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    let staged_dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
        .expect("mandatory release CI provisions verified parser components");
    let wasm = tempfile::tempdir().expect("Wasm staging");
    for name in ["python_parser.wasm", "js_ts_parser.wasm"] {
        let source = Path::new(&staged_dir).join(name);
        assert!(source.is_file(), "trusted parser component absent: {}", source.display());
        std::fs::copy(source, wasm.path().join(name)).expect("copy pinned component");
    }
    std::fs::write(wasm.path().join("parser_manifest.json"), json!({
        "schema_version": 1,
        "parsers": {
            "python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]},
            "javascript": {"plugin_id": "js-ts", "wasm": "js_ts_parser.wasm", "extensions": [".js"]}
        },
        "extension_index": {".py": "python", ".js": "javascript"}
    }).to_string()).expect("isolated manifest");

    let repo = tempfile::tempdir().expect("git repository");
    git(repo.path(), &["init"]);
    git(repo.path(), &["config", "user.name", "IntentumDiff Acceptance"]);
    git(repo.path(), &["config", "user.email", "test@example.invalid"]);
    std::fs::write(repo.path().join("m.py"), FORMATTED_OLD).unwrap();
    std::fs::write(repo.path().join("other.py"), "x = 1\n").unwrap();
    std::fs::write(repo.path().join("app.js"), "function f() { return 1; }\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "baseline"]);
    (repo, wasm)
}

fn review(repo: &Path, wasm: &Path) -> Value {
    let response = live_handle_review_impl(
        repo.to_str().expect("UTF-8 repo"), "HEAD", "", "{}",
        wasm.to_str().expect("UTF-8 Wasm staging"),
    ).expect("structured Rust result");
    serde_json::from_str(&response).expect("valid JSON envelope")
}

fn file_diff<'a>(result: &'a Value, name: &str) -> &'a Value {
    result["commit_diff"]["file_diffs"].as_array().expect("file_diffs")
        .iter().find(|d| d["new_filename"] == name)
        .unwrap_or_else(|| panic!("{name} dropped from the review: {result:#}"))
}

fn assert_style_only(diff: &Value) {
    assert_eq!(diff["is_style_only"], true, "{diff:#}");
    assert_eq!(diff["is_fallback"], false, "{diff:#}");
    assert_eq!(diff["parse_errors"], json!([]), "{diff:#}");
    assert!(diff.to_string().contains("generic.style_only_shortcut.source_equivalence"),
        "style-only evidence missing: {diff:#}");
}

#[test]
fn formatting_only_python_file_is_reviewed_not_uncertified() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("m.py"), FORMATTED_NEW).unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "style-only file failed the review: {result:#}");
    let files = result["commit_diff"]["file_diffs"].as_array().expect("certified commit");
    assert_eq!(files.len(), 1, "{result:#}");
    assert_style_only(file_diff(&result, "m.py"));
}

#[test]
fn all_python_workspace_reviews_formatting_only_and_real_change_together() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("m.py"), FORMATTED_NEW).unwrap();
    std::fs::write(repo.path().join("other.py"), "x = 2\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    assert_eq!(result["commit_diff"]["file_diffs"].as_array().map(Vec::len), Some(2), "{result:#}");
    assert_style_only(file_diff(&result, "m.py"));
    let other = file_diff(&result, "other.py");
    assert_eq!(other["is_style_only"], false, "{other:#}");
    assert!(other["changes"].as_array().is_some_and(|c| !c.is_empty()), "{other:#}");
}

#[test]
fn mixed_language_workspace_reviews_formatting_only_python_with_other_changes() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("m.py"), FORMATTED_NEW).unwrap();
    std::fs::write(repo.path().join("app.js"), "function f() { return 2; }\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    assert_eq!(result["commit_diff"]["file_diffs"].as_array().map(Vec::len), Some(2), "{result:#}");
    assert_style_only(file_diff(&result, "m.py"));
    let app = file_diff(&result, "app.js");
    assert!(app["changes"].as_array().is_some_and(|c| !c.is_empty()), "{app:#}");
}

#[test]
fn a_real_python_change_is_not_mistaken_for_style_only() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("m.py"), "def f(a,b):\n    return a-b\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    let m = file_diff(&result, "m.py");
    assert_eq!(m["is_style_only"], false, "{m:#}");
    assert!(m["changes"].as_array().is_some_and(|c| !c.is_empty()), "{m:#}");
}

/// core#397: the batch proves style equivalence without comments, so a changed shebang must not
/// reach the style-only completion.
#[test]
fn a_changed_python_directive_is_not_mistaken_for_style_only() {
    let (repo, wasm) = fixture();
    let committed = std::fs::read_to_string(repo.path().join("m.py")).unwrap();
    std::fs::write(repo.path().join("m.py"), format!("#!/usr/bin/env python3\n{committed}")).unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    let m = file_diff(&result, "m.py");
    assert_eq!(m["is_style_only"], false, "{m:#}");
    assert_eq!(m["changes"][0]["description"], "Insert -> directive('#!/usr/bin/env python3')", "{m:#}");
}
