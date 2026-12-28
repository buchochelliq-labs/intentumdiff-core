//! Reviewing many files as one change without git (#345).
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// An empty folder of its own for one test, with the parsers the tests need in `parsers`.
fn workspace(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("intentumdiff-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let staged = PathBuf::from(std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
        .expect("set INTENTUMDIFF_TEST_WASM_DIR to verified parser components"));
    std::fs::create_dir_all(root.join("parsers")).unwrap();
    for wasm in ["python_parser.wasm", "metaforge_parser.wasm"] {
        std::fs::copy(staged.join(wasm), root.join("parsers").join(wasm)).unwrap_or_else(|e| panic!("{wasm}: {e}"));
    }
    write(&root, "parsers/parser_manifest.json", &json!({
        "parsers": {
            "python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]},
            "mfl": {"plugin_id": "metaforge", "wasm": "metaforge_parser.wasm", "extensions": [".mfl"]},
        },
        "extension_index": {".py": "python", ".mfl": "mfl"},
    }).to_string());
    root
}

fn write(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

fn run(root: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_intentumdiff"))
        .current_dir(root).args(args).args(["--wasm-dir", "parsers"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // A command that ignores its input may have closed it already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn review(root: &Path, args: &[&str], input: &str) -> Value {
    let done = run(root, args, input);
    assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
    serde_json::from_slice(&done.stdout).expect("JSON review")
}

/// `old path -> new path: descriptions`, then the moves between files.
fn summary(review: &Value) -> (Vec<String>, Vec<String>) {
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let files = review["file_diffs"].as_array().unwrap().iter().map(|file| {
        let changes: Vec<String> =
            file["changes"].as_array().unwrap().iter().map(|c| text(&c["description"])).collect();
        format!("{} -> {}: {}", text(&file["old_filename"]), text(&file["new_filename"]), changes.join("; "))
    }).collect();
    let moves = review["cross_file_changes"].as_array().unwrap().iter()
        .map(|c| format!("{} {}", text(&c["node_type"]), text(&c["description"]))).collect();
    (files, moves)
}

const USERS: &str = "table \"users\" {\n  column \"id\" { type = uuid }\n}\n";
const OTHER: &str = "table \"teams\" {\n  column \"id\" { type = uuid }\n}\n";

#[test]
fn a_table_moved_between_files_is_one_move_for_folders_pairs_and_git() {
    let root = workspace("moved-table");
    write(&root, "old/model/a.mfl", [OTHER, USERS].concat());
    write(&root, "old/model/b.mfl", "");
    write(&root, "new/model/a.mfl", OTHER);
    write(&root, "new/model/b.mfl", USERS);
    // Neither side changed this one, and this folder is not part of the project.
    write(&root, "old/same.py", "x = 1\n");
    write(&root, "new/same.py", "x = 1\n");
    write(&root, "new/.hg/store.py", "x = 1\n");

    let tree = review(&root, &["tree", "old", "new", "--json"], "");
    let (files, moves) = summary(&tree);
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(files[0].starts_with("model/a.mfl -> model/a.mfl: Delete block('users')"), "{files:?}");
    assert!(files[1].starts_with("model/b.mfl -> model/b.mfl: "), "{files:?}");
    assert_eq!(moves, ["table 'users' moved from 'model/a.mfl' to 'model/b.mfl'"]);

    let list = json!([
        {"old_path": "model/a.mfl", "new_path": "model/a.mfl", "old": "old/model/a.mfl", "new": "new/model/a.mfl"},
        {"new_path": "model/b.mfl", "old": null, "new": "new/model/b.mfl"},
    ]).to_string();
    let pairs = review(&root, &["pairs", "--json"], &list);
    assert_eq!(summary(&pairs), (files.clone(), moves.clone()));
    write(&root, "list.json", &list);
    assert_eq!(summary(&review(&root, &["pairs", "list.json", "--json"], "")), summary(&pairs));

    let git = |args: &[&str]| assert!(Command::new("git").current_dir(root.join("repo"))
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"]).args(args).output().unwrap().status.success());
    write(&root, "repo/model/a.mfl", [OTHER, USERS].concat());
    write(&root, "repo/model/b.mfl", "");
    git(&["init"]);
    git(&["add", "."]);
    git(&["commit", "-m", "old"]);
    write(&root, "repo/model/a.mfl", OTHER);
    write(&root, "repo/model/b.mfl", USERS);
    assert_eq!(summary(&review(&root, &["git", "repo", "--json"], "")), (files, moves));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn folders_report_added_deleted_renamed_and_binary_files() {
    let root = workspace("folder-files");
    write(&root, "old/gone.py", "def gone():\n    return 1\n");
    write(&root, "old/before.py", "def kept():\n    return 2\n");
    write(&root, "new/after.py", "def kept():\n    return 2\n");
    write(&root, "new/come.py", "def come():\n    return 3\n");
    write(&root, "new/logo.png", b"\x89PNG\r\n\x1a\n\0\0");

    let done = run(&root, &["tree", "old", "new", "--json"], "");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(String::from_utf8_lossy(&done.stderr), "not reviewed, not a text file: logo.png\n");
    let (files, _) = summary(&serde_json::from_slice(&done.stdout).unwrap());
    let names: Vec<&str> = files.iter().map(|f| f.split(':').next().unwrap()).collect();
    assert_eq!(names, ["before.py -> after.py", "come.py -> come.py", "gone.py -> gone.py"]);

    assert_eq!(summary(&review(&root, &["tree", "new", "new", "--json"], "")), (vec![], vec![]));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_list_that_cannot_be_reviewed_names_the_file() {
    let root = workspace("bad-list");
    for (list, expected) in [
        (r#"[{"new_path": "a.mfl", "old": null, "new": "nowhere.mfl"}]"#, "read nowhere.mfl"),
        (r#"[{"new_path": "a.mfl", "old": null, "new": null}]"#, "file pair 0 (a.mfl) has neither"),
        (r#"[{"old": null, "new": "x"}]"#, "neither old_path nor new_path"),
        (r#"[{"new_path": "a.mfl", "old_source": "x"}]"#, "old_source"),
        ("{}", "invalid list of file pairs"),
    ] {
        let done = run(&root, &["pairs", "--json"], list);
        let error = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(!done.status.success() && done.stdout.is_empty() && error.contains(expected), "{list}: {error}");
    }
    let done = run(&root, &["tree", "parsers", "nowhere"], "");
    assert!(!done.status.success() && String::from_utf8_lossy(&done.stderr).contains("read folder nowhere"));
    std::fs::remove_dir_all(&root).unwrap();
}
