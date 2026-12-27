//! List order and YAML nulls judged from source through the registry-pinned parsers (#399).
use serde_json::{json, Value};

fn review(path: &str, old: &str, new: &str) -> Value {
    let language = path.rsplit('.').next().expect("extension");
    let wasm = format!("{language}_parser.wasm");
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    std::fs::copy(std::path::Path::new(&dir).join(&wasm), fixture.path().join(&wasm)).expect("copy exact verified parser bytes");
    let extension = format!(".{language}");
    std::fs::write(fixture.path().join("parser_manifest.json"), json!({
        "schema_version": 1,
        "parsers": {language: {"plugin_id": language, "wasm": wasm, "extensions": [extension]}},
        "extension_index": {extension: language}
    }).to_string()).expect("test-only manifest");
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), path, old, new, "{}", fixture.path().to_str().expect("UTF-8 path"),
    ).expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid response");
    assert!(response["diff"].is_object(), "{path} was declined: {response}");
    response["diff"].clone()
}

fn check(path: &str, old: &str, new: &str, expected: &[&str]) {
    let diff = review(path, old, new);
    let found: Vec<&str> = diff["changes"].as_array().expect("changes").iter()
        .map(|c| c["description"].as_str().unwrap_or("")).collect();
    assert_eq!(found, expected, "{old}{new}");
    assert_eq!(diff["has_semantic_changes"], !expected.is_empty(), "{old}{new}");
}

#[test]
fn a_moved_list_item_is_reported_once_and_by_value() {
    for (path, old, new, expected) in [
        ("a.json", "[1, 2]\n", "[2, 1]\n", vec!["Move number('2') from position 2 to 1"]),
        ("a.json", "[1, 2, 3]\n", "[3, 1, 2]\n", vec!["Move number('3') from position 3 to 1"]),
        ("a.json", "[1, 2, 3]\n", "[3, 2, 1]\n",
         vec!["Move number('1') from position 1 to 3", "Move number('3') from position 3 to 1"]),
        ("a.json", "{\"p\":[{\"x\":1},{\"x\":2}]}\n", "{\"p\":[{\"x\":2},{\"x\":1}]}\n",
         vec!["Move object('{\"x\":2}') from position 2 to 1"]),
        ("a.json", "[{\"name\":\"a\"},{\"name\":\"b\"}]\n", "[{\"name\":\"b\"},{\"name\":\"a\"}]\n",
         vec!["Move object('b') from position 2 to 1"]),
        ("a.yaml", "- 1\n- 2\n", "- 2\n- 1\n", vec!["Move plain_scalar('2') from position 2 to 1"]),
        ("a.yaml", "k:\n  - a\n  - b\n", "k:\n  - b\n  - a\n", vec!["Move plain_scalar('b') from position 2 to 1"]),
        ("a.yaml", "k: [a, b]\n", "k: [b, a]\n", vec!["Move plain_scalar('b') from position 2 to 1"]),
        ("a.yaml", "- x: 1\n- x: 2\n", "- x: 2\n- x: 1\n", vec!["Move block_mapping('x: 2') from position 2 to 1"]),
        ("a.yaml", "- name: p\n  v: 1\n- name: q\n  v: 2\n", "- name: q\n  v: 2\n- name: p\n  v: 1\n",
         vec!["Move block_mapping('q') from position 2 to 1"]),
        ("a.yaml", "--- !!omap\n- a: 1\n- b: 2\n", "--- !!omap\n- b: 2\n- a: 1\n",
         vec!["Move block_mapping('b: 2') from position 2 to 1"]),
        ("a.toml", "a = [1, 2]\n", "a = [2, 1]\n", vec!["Move integer('2') from position 2 to 1"]),
        ("a.toml", "[[p]]\nn = 1\n[[p]]\nn = 2\n", "[[p]]\nn = 2\n[[p]]\nn = 1\n",
         vec!["Move table_array_element('[[p]] n = 2') from position 2 to 1"]),
        ("a.xml", "<a><b/><c/></a>\n", "<a><c/><b/></a>\n", vec!["Move element('c') from position 2 to 1"]),
        ("a.xml", "<a><b>1</b><b>2</b></a>\n", "<a><b>2</b><b>1</b></a>\n", vec!["Move element('b') from position 2 to 1"]),
    ] {
        check(path, old, new, &expected);
    }
}

#[test]
fn a_move_is_not_hidden_by_another_edit() {
    check("a.json", "{\"a\":[1,2],\"b\":3}\n", "{\"a\":[2,1],\"b\":4}\n",
        &["Update number('3') -> number('4') in pair('b')", "Move number('2') from position 2 to 1"]);
    check("a.json", "[1,2,3]\n", "[2,1,3,4]\n", &["Insert -> number('4')", "Move number('2') from position 2 to 1"]);
    // The edited item stands where an unchanged one stood before.
    check("a.json", "[[1,2],3]\n", "[3,[2,1]]\n", &["Move number('2') from position 2 to 1"]);
    // The list sits in a named item that was itself shifted by an insertion, in reordered members.
    check("a.json", "[{\"id\":\"p\",\"v\":[1,2],\"w\":0}]\n", "[{\"id\":\"n\"},{\"id\":\"p\",\"w\":0,\"v\":[2,1]}]\n",
        &["Insert id 'n'", "Move number('2') from position 2 to 1"]);
}

#[test]
fn an_item_that_was_moved_and_edited_gives_both() {
    check("a.json", "[{\"id\":\"a\",\"v\":1},{\"id\":\"b\",\"v\":2}]\n", "[{\"id\":\"b\",\"v\":3},{\"id\":\"a\",\"v\":1}]\n",
        &["Update number('2') -> number('3') in pair('v')", "Move object('b') from position 2 to 1"]);
    // Both were edited.
    check("a.json", "[{\"id\":\"a\",\"v\":1},{\"id\":\"b\",\"v\":2}]\n", "[{\"id\":\"b\",\"v\":3},{\"id\":\"a\",\"v\":4}]\n",
        &["Update number('1') -> number('4') in pair('v')", "Update number('2') -> number('3') in pair('v')",
          "Move object('b') from position 2 to 1"]);
    check("a.yaml", "- name: a\n  v: 1\n- name: b\n  v: 2\n", "- name: b\n  v: 3\n- name: a\n  v: 1\n",
        &["Update integer_scalar('2') -> integer_scalar('3') in block_mapping_pair('v')", "Move block_mapping('b') from position 2 to 1"]);
    for (path, old, new) in [
        ("a.toml", "[[p]]\nname = \"a\"\nv = 1\n[[p]]\nname = \"b\"\nv = 2\n", "[[p]]\nname = \"b\"\nv = 3\n[[p]]\nname = \"a\"\nv = 1\n"),
        ("a.xml", "<a><b id=\"1\">x</b><b id=\"2\">y</b></a>\n", "<a><b id=\"2\">z</b><b id=\"1\">x</b></a>\n"),
    ] {
        let diff = review(path, old, new);
        let changes = diff["changes"].as_array().unwrap();
        assert_eq!(changes.iter().filter(|c| c["change_type"] == "MOVE").count(), 1, "{path}: {diff}");
        assert!(changes.iter().any(|c| c["change_type"] != "MOVE"), "{path}: {diff}");
    }
    // Edited in place, or only shifted: no move.
    check("a.json", "[{\"id\":\"a\",\"v\":1}]\n", "[{\"id\":\"n\"},{\"id\":\"a\",\"v\":2}]\n",
        &["Insert id 'n'", "Update number('1') -> number('2') in pair('v')"]);
}

#[test]
fn many_moves_in_one_list_are_one_change() {
    let list = |items: Vec<usize>| format!("{items:?}\n");
    check("a.json", &list((0..30).collect()), &list((0..30).rev().collect()), &["Reorder 30 items in array"]);
}

#[test]
fn an_item_that_was_only_shifted_or_restyled_is_not_a_move() {
    check("a.json", "[1,2,3]\n", "[0,1,2,3]\n", &["Insert -> number('0')"]);
    check("a.json", "[1,2,3]\n", "[2,3]\n", &["Delete number('1')"]);
    check("a.json", "[1,2]\n", "[\n  1,\n  2\n]\n", &[]);
    check("a.json", "[{\"a\":1,\"b\":2}]\n", "[{\"b\":2,\"a\":1}]\n", &[]);
    check("a.json", "[{\"a\":1,\"b\":2},3]\n", "[{\"b\":2,\"a\":1},4]\n", &["Update number('3') -> number('4')"]);
    check("a.yaml", "a: 1\nb: 2\n", "b: 2\na: 1\n", &[]);
    check("a.toml", "[a]\nx = 1\n[b]\ny = 2\n", "[b]\ny = 2\n[a]\nx = 1\n", &[]);
    check("a.xml", "<a x=\"1\" y=\"2\"/>\n", "<a y=\"2\" x=\"1\"/>\n", &[]);
    // A Maven or MSBuild dependency is looked up by name; the .NET case has its own tests.
    let dep = |id: &str| format!("<dependency><groupId>g</groupId><artifactId>{id}</artifactId></dependency>");
    let pom = |a: &str, b: &str| format!("<project><dependencies>{}{}</dependencies></project>\n", dep(a), dep(b));
    assert_eq!(review("pom.xml", &pom("a", "b"), &pom("b", "a"))["changes"], json!([]));
    // A quoted table name is not in the parser's tree; renaming it is still a change.
    let renamed = review("a.toml", "[s.\"old#a\"]\nip = 1\n", "[s.\"new#a\"]\nip = 1\n");
    assert_eq!(renamed["has_semantic_changes"], true, "{renamed}");
    for (old, new) in [("[1,2,1]\n", "[2,1]\n"), ("[2,1]\n", "[1,2,1]\n")] {
        let diff = review("a.json", old, new);
        assert!(diff["changes"].as_array().unwrap().iter().all(|c| c["change_type"] != "MOVE"), "{old}{new}{diff}");
        assert_eq!(diff["has_semantic_changes"], true);
    }
}

#[test]
fn yaml_null_spellings_are_one_value() {
    for old in ["null", "~", "", "NULL"] {
        for new in ["null", "~", "", "NULL"] {
            if old == new { continue; }
            for (a, b) in [(format!("a: {old}\nb: 1\n"), format!("a: {new}\nb: 1\n")),
                           (format!("- {old}\n- 1\n"), format!("- {new}\n- 1\n"))] {
                let diff = review("a.yaml", &a, &b);
                assert_eq!(diff["changes"], json!([]), "{a}{b}");
                assert_eq!(diff["completeness"], "equivalent", "{a}{b}{diff}");
                assert_eq!(diff["metadata"]["equivalence_proof"], super::YAML_NULL_RULE, "{a}{b}");
            }
        }
    }
    for (old, new) in [("null", "\"\""), ("null", "\"null\""), ("~", "'~'"), ("", "0"), ("null", "nul"), ("", "\"\"")] {
        let diff = review("a.yaml", &format!("a: {old}\n"), &format!("a: {new}\n"));
        assert_eq!(diff["has_semantic_changes"], true, "{old} -> {new}: {diff}");
    }
    // A tag makes these two different strings, and an alias must follow its anchor.
    for (old, new) in [("a: !!str null\n", "a: !!str ~\n"), ("a: &x 1\nb: *x\n", "b: *x\na: &x 1\n")] {
        assert_ne!(review("a.yaml", old, new)["completeness"], "equivalent", "{old}{new}");
    }
    // A real edit beside a respelled null is the only change.
    for new in ["~", ""] {
        let diff = review("a.yaml", "a: null\nb: 1\n", &format!("a: {new}\nb: 2\n"));
        assert_eq!(diff["changes"].as_array().unwrap().len(), 1, "{new}: {diff}");
    }
}
