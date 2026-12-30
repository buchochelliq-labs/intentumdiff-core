//! One changed file that cannot be reviewed must not cost the review of the others, whether they
//! come from a list, from two folders or from Git.
use super::*;
use std::path::PathBuf;
use std::process::Command;

struct Project {
    root: tempfile::TempDir,
}

impl Project {
    /// A small JSON or Python file that changes, next to `bad`, in the folders `old` and `new`.
    fn new(good: &str, bad: &str, old: &[u8], new: &[u8]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (good_old, good_new): (&[u8], &[u8]) =
            if good.ends_with(".py") { (b"q = 1\n", b"q = 2\n") } else { (b"{\"q\": 1}\n", b"{\"q\": 2}\n") };
        for (side, good_text, bad_text) in [("old", good_old, old), ("new", good_new, new)] {
            let folder = root.path().join(side);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join(good), good_text).unwrap();
            std::fs::write(folder.join(bad), bad_text).unwrap();
        }
        Self { root }
    }

    fn at(&self, path: &str) -> String {
        self.root.path().join(path).to_str().unwrap().to_owned()
    }

    fn git(&self, args: &[&str]) {
        let identity = ["-c", "user.name=a", "-c", "user.email=a@example.invalid", "-c", "commit.gpgsign=false"];
        let output = Command::new("git").arg("-C").arg(self.at("old")).args(identity).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    /// The review of the same change from each of the places it can come from.
    fn reviews(&self, good: &str, bad: &str, config: &str) -> Vec<(&'static str, Value)> {
        let bundle = bundle();
        let wasm = bundle.path().to_str().unwrap();
        let pairs: Vec<Value> = [good, bad].iter()
            .map(|name| json!({"new_path": name, "old": self.at(&format!("old/{name}")), "new": self.at(&format!("new/{name}"))}))
            .collect();
        let policy = self.at("new");
        let pairs = crate::tree_review::review_file_pairs_impl(&json!(pairs).to_string(), &policy, config, wasm);
        let tree = crate::tree_review::review_trees_impl(&self.at("old"), &self.at("new"), config, wasm);
        self.git(&["init", "-q"]);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "old"]);
        for entry in std::fs::read_dir(self.root.path().join("new")).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), self.root.path().join("old").join(entry.file_name())).unwrap();
        }
        let git = |old: &str, new: &str| crate::live_server::live_handle_review_impl(&self.at("old"), old, new, config, wasm);
        let working_tree = git("HEAD", "");
        self.git(&["add", "-A"]);
        let staged = git("HEAD", ":staged");
        self.git(&["commit", "-qm", "new"]);
        let commit = git("HEAD~1", "HEAD");
        [("pairs", pairs), ("tree", tree), ("working tree", working_tree), ("staged", staged), ("commit", commit)]
            .into_iter().map(|(from, raw)| (from, serde_json::from_str(&raw.unwrap()).unwrap())).collect()
    }
}

/// The JSON and Python parsers, with a manifest that says which files they read. The folder that CI
/// provides has none, and without one every file is compared as text.
fn bundle() -> tempfile::TempDir {
    let from = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("mandatory release CI provisions verified parser components");
    let dir = tempfile::tempdir().unwrap();
    let mut parsers = json!({});
    for (language, extension) in [("json", ".json"), ("python", ".py")] {
        let wasm = format!("{language}_parser.wasm");
        std::fs::copy(PathBuf::from(&from).join(&wasm), dir.path().join(&wasm)).expect("copy exact verified parser bytes");
        parsers[language] = json!({"plugin_id": language, "wasm": wasm, "extensions": [extension]});
    }
    let manifest = json!({"schema_version": 1, "parsers": parsers, "extension_index": {".json": "json", ".py": "python"}});
    std::fs::write(dir.path().join("parser_manifest.json"), manifest.to_string()).unwrap();
    dir
}

/// So little work for a parser that it reads a line and gives up on a long file.
const LITTLE_FUEL: &str = r#"{"plugin_fuel": 900000}"#;

fn long_file(last: usize) -> Vec<u8> {
    let items: String = (0..5_000).map(|i| format!("{i}, ")).collect();
    format!("[{items}{last}]\n").into_bytes()
}

fn file<'a>(review: &'a Value, name: &str) -> &'a Value {
    review["commit_diff"]["file_diffs"].as_array().into_iter().flatten()
        .find(|diff| diff["new_filename"] == name).unwrap_or_else(|| panic!("no {name}: {review:#}"))
}

/// The other file is reviewed, and the bad one is in the review as not reviewed, with the reason.
fn assert_only_one_left_out(good: &str, bad: &str, old: &[u8], new: &[u8], config: &str, reason: &str, compared: bool) {
    for (from, review) in Project::new(good, bad, old, new).reviews(good, bad, config) {
        assert!(review["fallback"].is_null(), "{from}: {review:#}");
        let reviewed = file(&review, good);
        assert_eq!(reviewed["is_fallback"], false, "{from}: {reviewed:#}");
        assert_eq!(reviewed["changes"].as_array().map(Vec::len), Some(1), "{from}: {reviewed:#}");
        let diff = file(&review, bad);
        assert_eq!(diff["metadata"]["review_status"], NOT_REVIEWED, "{from}: {diff:#}");
        assert_eq!(diff["is_fallback"], true, "{from}: {diff:#}");
        assert_eq!(diff["has_semantic_changes"], true, "{from}: {diff:#}");
        assert_eq!(diff["is_style_only"], false, "{from}: {diff:#}");
        assert_eq!(diff["changes"].as_array().map(Vec::len), Some(usize::from(compared)), "{from}: {diff:#}");
        assert_eq!(diff["completeness"], if compared { "complete" } else { "incomplete" }, "{from}: {diff:#}");
        let errors = review["commit_diff"]["parse_errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{from}: {errors:?}");
        let error = errors[0].as_str().unwrap();
        assert!(error.starts_with(&format!("{bad}: ")) && error.contains(reason), "{from}: {error}");
        assert!(!error.contains('\n'), "{from}: {error}");
        assert!(!review.to_string().contains('\u{fffd}'), "{from}: replacement characters are not source");
        assert_eq!(review["metadata"]["cross_file_index_status"], "partial", "{from}: {:#}", review["metadata"]);
    }
}

#[test]
fn file_whose_parser_gives_up() {
    assert_only_one_left_out("a.json", "b.json", &long_file(1), &long_file(2), LITTLE_FUEL,
        "call parser process for old source: ", true);
}

#[test]
fn file_whose_bytes_are_not_text() {
    for (good, bad) in [("a.json", "b.json"), ("a.py", "b.py"), ("a.json", "b.unknown")] {
        let project = |old: &[u8], new: &[u8]| {
            for (from, review) in Project::new(good, bad, old, new).reviews(good, bad, "{}") {
                let diff = file(&review, bad);
                assert_eq!(diff["metadata"]["review_status"], NOT_REVIEWED, "{from}: {review:#}");
                assert_eq!(diff["changes"], json!([]), "{from}: {diff:#}");
                assert_eq!(diff["has_semantic_changes"], true, "{from}: {diff:#}");
                assert_eq!(diff["completeness"], "incomplete", "{from}: {diff:#}");
                assert_eq!(file(&review, good)["changes"].as_array().map(Vec::len), Some(1), "{from}: {review:#}");
                assert!(review["commit_diff"]["parse_errors"][0].as_str().unwrap().contains("invalid UTF-8"), "{from}: {review:#}");
                assert!(!review.to_string().contains('\u{fffd}'), "{from}: replacement characters are not source");
            }
        };
        project(b"x = \"a\"\n", b"x = \"\xe9\"\n");
        project(b"x = \"\xe9\"\n", b"x = \"a\"\n");
    }
    assert_only_one_left_out("a.json", "b.json", b"{\"a\": 1}\n", b"{\"a\": \"\xe9\"}\n", "{}", "invalid UTF-8", false);
}

/// A limit the host sets, so the files of this test stay small.
#[test]
fn file_over_the_size_limit() {
    let config = r#"{"max_cst_bytes": 64}"#;
    for (good, bad) in [("a.json", "b.json"), ("a.py", "b.py")] {
        let text = |last: usize| match bad {
            "b.py" => format!("k = \"{}\"\nz = {last}\n", "x".repeat(90)),
            _ => format!("{{\"k\": \"{}\", \"z\": {last}}}\n", "x".repeat(90)),
        };
        for (from, review) in Project::new(good, bad, text(1).as_bytes(), text(2).as_bytes()).reviews(good, bad, config) {
            let diff = file(&review, bad);
            assert_eq!(diff["metadata"]["review_status"], NOT_REVIEWED, "{from}: {diff:#}");
            assert_eq!(diff["changes"][0]["new_node"]["label"], "2", "{from}: {diff:#}");
            assert!(diff["parse_errors"][0].as_str().unwrap().contains("size limit exceeded"), "{from}: {diff:#}");
            assert_eq!(file(&review, good)["changes"].as_array().map(Vec::len), Some(1), "{from}: {review:#}");
        }
    }
}

/// Too large even for the text comparison: the entry must not read as a file without changes.
#[test]
fn file_too_large_to_compare_says_that_it_changed() {
    let text = |last: &str| " ".repeat(MAX_SOURCE) + last;
    let diff = unreviewed(&text("1"), &text("2"), "b.json", "b.json", "json", "size limit exceeded").unwrap();
    assert_eq!((&diff["changes"], &diff["has_semantic_changes"], &diff["completeness"], &diff["parse_errors"]),
        (&json!([]), &json!(true), &json!("incomplete"), &json!(["size limit exceeded"])));
    let renamed = unreviewed(&text("1"), &text("1"), "a.json", "b.json", "json", "size limit exceeded").unwrap();
    assert_eq!((&renamed["has_semantic_changes"], &renamed["completeness"]), (&json!(false), &json!("complete")));
}

/// A rule that protects the file cannot be checked, and a host may refuse text comparisons: then
/// the review stops, as it does for a file with broken syntax.
#[test]
fn protected_file_and_refused_comparison_still_stop_the_review() {
    let long = long_file(2);
    for new in [long.as_slice(), b"{\"a\": \"\xe9\"}\n"] {
        let project = Project::new("a.json", "b.json", b"{\"a\": 1}\n", new);
        for (from, review) in project.reviews("a.json", "b.json", r#"{"plugin_fuel": 900000, "fallback_to_token_diff": false}"#) {
            assert!(review["fallback"].as_str().is_some_and(|reason| reason.starts_with("b.json: ")), "{from}: {review:#}");
        }
        let project = Project::new("a.py", "b.json", b"{\"a\": 1}\n", new);
        for side in ["old", "new"] {
            std::fs::write(project.root.path().join(side).join("intentumdiff.yaml"),
                "protected:\n  - {language: json, path: a, severity: immutable}\n").unwrap();
        }
        for (from, review) in project.reviews("a.py", "b.json", LITTLE_FUEL) {
            let reason = review["fallback"].as_str().unwrap_or_else(|| panic!("{from}: {review:#}"));
            assert!(reason.starts_with("b.json: guardrail evaluation requires parsed trees"), "{from}: {reason}");
        }
    }
}

#[test]
fn only_what_lies_in_the_file_is_a_file_fault() {
    let stack = "call parser process for new source: error while executing at wasm backtrace:\n    \
        0:  0x197d2 - <unknown>!<wasm function 396>\n    1: 0xb025 - <unknown>!<wasm function 166>: wasm trap: all fuel consumed";
    assert_eq!(file_fault(stack).unwrap(), "call parser process for new source: wasm trap: all fuel consumed");
    assert_eq!(file_fault("finalize: new tree: duplicate id 0.3").unwrap(), "finalize: new tree: duplicate id 0.3");
    for whole_review in ["load component: no such file", "instantiate parser component: x", "invalid config json: x",
        "guardrail evaluation requires parsed trees for applicable rules"] {
        assert_eq!(file_fault(whole_review), None);
    }
}

/// The rows other callers read keep their contract: exact text, or an error.
#[test]
fn rows_for_other_callers_never_hold_replacement_characters() {
    let project = Project::new("a.json", "b.json", b"{\"a\": 1}\n", b"{\"a\": \"\xe9\"}\n");
    project.reviews("a.json", "b.json", "{}");
    let error = crate::git_source::changed_sources(&project.at("old"), "HEAD~1", "HEAD").unwrap_err();
    assert!(error.contains("invalid UTF-8") && error.contains("b.json"), "{error}");
}

#[test]
fn printed_review_says_what_was_not_reviewed() {
    let diff = undecoded(&Undecoded { reason: "invalid UTF-8".into(), side: "new".into(), lifecycle: "modified".into(), same: false },
        "a.py", "a.py", "python").unwrap();
    let review = json!({"commit_diff": {"file_diffs": [diff], "cross_file_changes": [], "guardrail_violations": []}});
    let shown = crate::cli_presentation::commit_review_output(&review, None, false).unwrap();
    assert!(shown.stdout.starts_with("a.py: 0 change(s), not reviewed: invalid UTF-8\n"), "{}", shown.stdout);
}
