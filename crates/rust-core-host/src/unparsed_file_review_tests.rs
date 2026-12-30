//! #343: a changed file that no bundled parser claims must not sink the whole review.
//! It is reviewed as text and flagged `is_fallback`; every other file keeps its semantic diff.
//! Uses the actual pinned Wasm guests, like the #193 live-review tests.
use super::*;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git").args(args).current_dir(repo)
        .output().expect("git available on CI");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

/// A bundle with only Python and JavaScript parsers, and a repo with one file of each.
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
    std::fs::write(repo.path().join("good.py"), "answer = 1\n").unwrap();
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

fn file<'a>(result: &'a Value, name: &str) -> &'a Value {
    result["commit_diff"]["file_diffs"].as_array().expect("file list").iter()
        .find(|d| d["new_filename"] == name || d["old_filename"] == name)
        .unwrap_or_else(|| panic!("{name} missing: {result:#}"))
}

#[test]
fn untracked_file_without_parser_is_a_text_fallback_not_a_failed_review() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("app.js"), "function f() { return 2; }\n").unwrap();
    std::fs::write(repo.path().join(".workspace.yaml"), "workspace: x\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    assert_eq!(result["commit_diff"]["file_diffs"].as_array().unwrap().len(), 3, "{result:#}");

    let unparsed = file(&result, ".workspace.yaml");
    assert_eq!(unparsed["is_fallback"], true, "{unparsed:#}");
    assert_eq!(unparsed["metadata"]["fallback_reason"], "no_parser", "{unparsed:#}");
    assert_eq!(unparsed["metadata"]["review_status"], "text_only", "{unparsed:#}");
    assert_eq!(result["commit_diff"]["parse_errors"], json!([]), "compared as text on purpose: {result:#}");
    assert_eq!(unparsed["metadata"]["engine_owner"], "rust", "{unparsed:#}");
    assert!(!unparsed["changes"].as_array().unwrap().is_empty(), "its text change is kept: {unparsed:#}");

    for name in ["good.py", "app.js"] {
        let parsed = file(&result, name);
        assert_eq!(parsed["is_fallback"], false, "{parsed:#}");
        assert_eq!(parsed["has_semantic_changes"], true, "{parsed:#}");
    }
}

#[test]
fn python_only_commit_with_an_unparsed_file_keeps_the_certified_python_diff() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("good.py"), "answer = 3\n").unwrap();
    std::fs::write(repo.path().join("notes.txt"), "hello\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    let python = file(&result, "good.py");
    assert_eq!(python["is_fallback"], false, "{python:#}");
    assert_eq!(python["has_semantic_changes"], true, "{python:#}");
    assert_eq!(file(&result, "notes.txt")["is_fallback"], true, "{result:#}");
}

#[test]
fn commit_of_only_unparsed_files_is_reviewed() {
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("notes.txt"), "hello\n").unwrap();
    let result = review(repo.path(), wasm.path());
    assert!(result.get("fallback").is_none(), "{result:#}");
    assert_eq!(result["commit_diff"]["file_diffs"].as_array().unwrap().len(), 1, "{result:#}");
    let text = file(&result, "notes.txt");
    assert_eq!(text["is_fallback"], true, "{text:#}");
    assert!(!text["changes"].as_array().unwrap().is_empty(), "{text:#}");
}

#[test]
fn nul_bearing_unparsed_content_is_not_reported_as_line_noise() {
    // Binary files are routed to the asset path by magic bytes before review; this covers
    // NUL-bearing text that still reaches it.
    let diff = unparsed_file_diff("a\0b", "a\0c", "data.dat", "data.dat").unwrap();
    assert_eq!(diff["is_fallback"], true, "{diff:#}");
    assert_eq!(diff["metadata"]["fallback_reason"], "no_parser_binary", "{diff:#}");
    assert_eq!(diff["changes"], json!([]), "{diff:#}");
    assert_eq!(diff["has_semantic_changes"], true, "the file did change: {diff:#}");
}

/// The subset of JSON Schema that docs/schemas/commit-diff.v1.schema.json uses: `type`,
/// `required`, `properties`, `items`, `enum`, `anyOf` and local `$ref`. Returns the paths that
/// fail, so the published contract is checked against a real review rather than trusted.
fn schema_errors(root: &Value, schema: &Value, value: &Value, path: &str, out: &mut Vec<String>) {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").expect("local $defs reference");
        return schema_errors(root, &root["$defs"][name], value, path, out);
    }
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        if !options.iter().any(|o| { let mut e = Vec::new(); schema_errors(root, o, value, path, &mut e); e.is_empty() }) {
            out.push(format!("{path}: matches no anyOf branch"));
        }
        return;
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        if !allowed.contains(value) {
            out.push(format!("{path}: {value} not in {allowed:?}"));
        }
    }
    if let Some(types) = schema.get("type") {
        let types: Vec<&str> = match types {
            Value::String(t) => vec![t.as_str()],
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        let actual = match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        if !types.iter().any(|t| *t == actual || (*t == "number" && actual == "integer")) {
            out.push(format!("{path}: {actual} is not {types:?}"));
            return;
        }
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if value.get(key).is_none() {
                out.push(format!("{path}: missing required {key}"));
            }
        }
    }
    if let (Some(properties), Some(object)) = (schema.get("properties").and_then(Value::as_object), value.as_object()) {
        for (key, sub) in properties {
            if let Some(child) = object.get(key) {
                schema_errors(root, sub, child, &format!("{path}/{key}"), out);
            }
        }
    }
    if let (Some(items), Some(array)) = (schema.get("items"), value.as_array()) {
        for (i, child) in array.iter().enumerate() {
            schema_errors(root, items, child, &format!("{path}/{i}"), out);
        }
    }
}

#[test]
fn commit_review_output_matches_the_published_v1_schema() {
    let schema: Value = serde_json::from_str(include_str!("../../../docs/schemas/commit-diff.v1.schema.json"))
        .expect("schema is JSON");
    // Mixed commit: certified Python, a Wasm-parsed file with a function edit, and a text fallback.
    let (repo, wasm) = fixture();
    std::fs::write(repo.path().join("good.py"), "answer = 2\n").unwrap();
    std::fs::write(repo.path().join("app.js"), "function g() { return 1; }\nfunction f() { return 2; }\n").unwrap();
    std::fs::write(repo.path().join("README.txt"), "notes\n").unwrap();
    let result = review(repo.path(), wasm.path());
    let commit = &result["commit_diff"];
    assert_eq!(commit["file_diffs"].as_array().map(Vec::len), Some(3), "{result:#}");
    let mut errors = Vec::new();
    schema_errors(&schema, &schema, commit, "", &mut errors);
    assert!(errors.is_empty(), "commit_diff violates the v1 contract: {errors:#?}\n{commit:#}");
    // The checker itself must reject a violation.
    let mut broken = commit.clone();
    broken["file_diffs"][0]["changes"] = json!([{"change_type": 1}]);
    let mut errors = Vec::new();
    schema_errors(&schema, &schema, &broken, "", &mut errors);
    assert!(!errors.is_empty(), "the schema check must catch a malformed change");
}

/// A file that can be read only in part keeps the review: it is reviewed, its lines are named in the
/// `parse_errors` of the whole review, and what it says fits the published contract.
#[test]
fn partly_read_files_are_reviewed_and_named_in_the_commit() {
    let schema: Value = serde_json::from_str(include_str!("../../../docs/schemas/commit-diff.v1.schema.json")).unwrap();
    let (repo, wasm) = fixture();
    let js = "function f() { return 1; }\n\nfunction g() { return a b; }\n\nfunction h(x) { return x * 2; }\n";
    let py = "import os\n\ndef f(x)\n    return 1\n\ndef g(x):\n    return os.path.join(x, x)\n\ndef h(x, y):\n    total = x + y\n    return total * 2\n";
    std::fs::write(repo.path().join("app.js"), js).unwrap();
    std::fs::write(repo.path().join("good.py"), py).unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "broken"]);
    std::fs::write(repo.path().join("app.js"), js.replace("x * 2", "x * 3")).unwrap();
    std::fs::write(repo.path().join("good.py"), py.replace("(x, x)", "(x, x, x)")).unwrap();
    let check = |names: &[&str]| {
        let result = review(repo.path(), wasm.path());
        let commit = &result["commit_diff"];
        let mut errors = Vec::new();
        schema_errors(&schema, &schema, commit, "", &mut errors);
        assert!(errors.is_empty(), "{errors:#?}\n{result:#}");
        assert_eq!(commit["parse_errors"].as_array().map(Vec::len), Some(names.len()), "{result:#}");
        for name in names {
            let diff = file(&result, name);
            assert_eq!(diff["metadata"]["review_status"], "partially_reviewed", "{diff:#}");
            assert_eq!(diff["incomplete"]["reason"], "unread_parts", "{diff:#}");
            assert_eq!(diff["is_fallback"], false, "{diff:#}");
            assert_eq!(diff["changes"].as_array().map(Vec::len), Some(1), "{diff:#}");
            let start = format!("{name}: Could not read line");
            assert!(commit["parse_errors"].as_array().unwrap().iter()
                .any(|error| error.as_str().unwrap().starts_with(&start)), "{result:#}");
        }
        assert_eq!(result["metadata"]["cross_file_index_status"], "partial", "{result:#}");
    };
    check(&["app.js", "good.py"]);
    // A commit of Python files only takes the certified route.
    git(repo.path(), &["checkout", "app.js"]);
    check(&["good.py"]);
}
