//! A file that the parser reads only in part: the rest is reviewed, the unread parts are marked,
//! and nothing in it is ever called equivalent.
use super::*;

const C: &str = "int one(int a) {\n    return a + 1;\n}\n\nstatic __init int two(void)\n{\n    int x = 5;\n    return x;\n}\n\nint three(int b) {\n    return b * 3;\n}\n";
const PYTHON: &str = "import os\n\ndef a(x):\n    return x + 1\n\ndef b(y)\n    return y\n\nclass C:\n    def m(self):\n        return 3\n\n    def n(self):\n        return 5\n";

fn call(name: &str, args: Value) -> Value {
    let raw = crate::c_abi::dispatch(name, args.as_array().unwrap());
    let envelope: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(envelope["ok"], true, "{envelope:#}");
    match &envelope["result"] {
        Value::String(text) => serde_json::from_str(text).unwrap(),
        other => other.clone(),
    }
}

fn wasm(name: &str) -> String {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    std::path::Path::new(&dir).join(name).to_str().unwrap().to_owned()
}

fn component(language: &str, file: &str, parser: &str, old: &str, new: &str) -> Value {
    crate::native_wasm_single_diff(language, &wasm(parser), old, new, file, file, "{}", None).unwrap()
}

fn c(old: &str, new: &str) -> Value {
    component("c", "a.c", "cpp_parser.wasm", old, new)
}

fn python(old: &str, new: &str) -> Value {
    let batch = call("diff_batch", json!([json!({"schema_version":1,"python_parser_backend":"native","config":{},
        "files":[{"old_source":old,"new_source":new,"old_filename":"a.py","new_filename":"a.py","language":"python"}]}).to_string()]));
    assert_eq!(batch["diffs"][0]["status"], "complete", "{batch:#}");
    batch["diffs"][0]["diff"].clone()
}

/// What every partial review of two different files says.
fn assert_partial(diff: &Value) {
    assert_eq!(diff["is_fallback"], false, "{diff:#}");
    assert_eq!(diff["is_style_only"], false, "{diff:#}");
    assert_eq!(diff["completeness"], "incomplete", "{diff:#}");
    assert_eq!(diff["incomplete"]["reason"], REASON_UNREAD_PARTS, "{diff:#}");
    assert_eq!(diff["metadata"]["review_status"], PARTIALLY_REVIEWED, "{diff:#}");
    assert!(diff["metadata"].get("equivalence_proof").is_none(), "{diff:#}");
    assert_eq!(diff["parse_errors"].as_array().map(Vec::len), Some(1), "{diff:#}");
    let changes = diff["changes"].as_array().unwrap();
    assert_eq!(diff["has_semantic_changes"], !changes.is_empty(), "{diff:#}");
    for group in diff["change_groups"].as_array().unwrap() {
        for index in group["raw_change_indices"].as_array().unwrap() {
            assert!((index.as_u64().unwrap() as usize) < changes.len(), "{diff:#}");
        }
    }
}

/// The lines (from 1) of the first change on the new side, and whether it is an unread part.
fn only_change(diff: &Value) -> (u64, bool) {
    let changes = diff["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{diff:#}");
    let node = &changes[0]["new_node"];
    (node["position"]["start_line"].as_u64().unwrap() + 1, node["node_type"] == "unparsed_source")
}

#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn an_unknown_macro_does_not_stop_the_review_of_the_other_functions() {
    let diff = c(C, &C.replace("b * 3", "b * 4"));
    assert_partial(&diff);
    assert_eq!(only_change(&diff), (12, false));
    let unread = &diff["incomplete"]["unread_parts"];
    for side in ["old", "new"] {
        assert_eq!(unread[side].as_array().map(Vec::len), Some(1), "{unread}");
        assert_eq!(unread[side][0]["start_line"], 4, "{unread}");
    }
    assert!(diff["incomplete"]["message"].as_str().unwrap().contains("line 5 of both versions"), "{diff:#}");
}

#[test]
fn python_is_reviewed_in_part_on_the_certified_route() {
    let diff = python(PYTHON, &PYTHON.replace("return 3", "return 4"));
    assert_partial(&diff);
    assert_eq!(only_change(&diff), (11, false));
    crate::validate_certified_semantic_diff_with_sources(&diff,
        Some((PYTHON, &PYTHON.replace("return 3", "return 4")))).unwrap();
}

#[test]
fn an_edit_in_an_unread_part_is_reported_with_its_line() {
    let diff = python(PYTHON, &PYTHON.replace("return y", "return z"));
    assert_partial(&diff);
    assert_eq!(only_change(&diff), (7, true));
    let change = &diff["changes"][0];
    assert_eq!(change["description"], "Line 7 could not be read, and the text there changed");
    assert_eq!((&change["old_node"]["label"], &change["new_node"]["label"]), (&json!("return y"), &json!("return z")));
}

#[test]
fn layout_and_comments_are_no_change_and_no_proof() {
    for (from, to) in [("import os", "import os  # note"), ("x + 1", "x  +  1"), ("class C", "\nclass C")] {
        let diff = python(PYTHON, &PYTHON.replace(from, to));
        assert_partial(&diff);
        assert_eq!(diff["changes"], json!([]), "{to:?}: {diff:#}");
        assert!(diff["incomplete"]["message"].as_str().unwrap().contains("does not prove"), "{diff:#}");
        assert_eq!(diff["incomplete"]["source_ranges"].as_array().map(Vec::len), Some(1), "{diff:#}");
    }
}

/// The parser drops the `+` without a trace, so no node changes with it.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn an_edit_that_no_node_shows_is_reported() {
    let old = C.replace("x = 5;", "x = 5 +;");
    let diff = c(&old, &old.replace("5 +;", "5 -;"));
    assert_partial(&diff);
    assert_eq!(only_change(&diff).0, 7, "{diff:#}");
}

/// A change that covers other lines does not stand for an edit that the review lost.
#[test]
fn a_lost_edit_is_reported_as_text() {
    let new = PYTHON.replace("return 3", "return 4").replace("x + 1", "x + 2");
    let review = |changes: Value| {
        let sides = (split(&tree(PYTHON), PYTHON, "python").unwrap(), split(&tree(&new), &new, "python").unwrap());
        let mut diff = json!({"language":"python","is_fallback":false,"changes":changes,"change_groups":[],"metadata":{"equivalence_proof":"x"}});
        finish(&mut diff, PYTHON, &new, &sides, "python");
        assert_partial(&diff);
        diff["changes"].as_array().unwrap().iter()
            .map(|change| change["new_node"]["position"]["start_line"].as_u64().unwrap() + 1).collect::<Vec<_>>()
    };
    let at = |line: u64, id: &str| json!({"id":id,"node_type":"integer","label":"",
        "position":{"start_line":line,"start_col":15,"end_line":line,"end_col":16}});
    let change = |line: u64| json!({"change_type":"MODIFICATION","old_node":at(line, "a"),"new_node":at(line, "b")});
    assert_eq!(review(json!([])), [4, 11]);
    assert_eq!(review(json!([change(10)])), [11, 4]);
    // One that points at a line nobody edited is a second reading of the same text.
    assert_eq!(review(json!([change(12), change(3), change(10)])), [4, 11]);
    // The root covers the whole file and says nothing about a place.
    let whole = json!({"id":"0","node_type":"module","label":"",
        "position":{"start_line":0,"start_col":0,"end_line":13,"end_col":0}});
    assert_eq!(review(json!([{"change_type":"MODIFICATION","old_node":whole,"new_node":whole}])), [1, 4, 11]);
}

/// Two edited lines side by side, of which the review found one.
#[test]
fn a_lost_line_beside_a_found_one_is_reported() {
    let old = PYTHON.replace("    return x + 1\n", "    y = x + 1\n    return y + x\n");
    let node = |id: &str| json!({"id":id,"node_type":"integer","label":id,
        "position":{"start_line":3,"start_col":12,"end_line":3,"end_col":13}});
    // A word, an operator, and a mark that is too little to call it a change of its own.
    for (edit, changes, places) in [("return z + x", 2, 0), ("return y - x", 2, 0), ("return y + x,", 1, 1)] {
        let new = old.replace("x + 1", "x + 2").replace("return y + x", edit);
        let sides = (split(&tree(&old), &old, "python").unwrap(), split(&tree(&new), &new, "python").unwrap());
        let mut diff = json!({"language":"python","is_fallback":false,"change_groups":[],"metadata":{},
            "changes":[{"change_type":"MODIFICATION","old_node":node("1"),"new_node":node("2")}]});
        finish(&mut diff, &old, &new, &sides, "python");
        assert_partial(&diff);
        assert_eq!(diff["changes"].as_array().map(Vec::len), Some(changes), "{edit}: {diff:#}");
        if changes == 2 { assert_eq!(diff["changes"][1]["description"], "Line 5 changed, and only the text could be compared"); }
        assert_eq!(diff["incomplete"]["source_ranges"].as_array().map(Vec::len), Some(places), "{edit}: {diff:#}");
    }
}

/// A new name is reported once. Its uses are no lost edits, but the same words elsewhere are.
#[test]
fn the_uses_of_a_new_name_are_not_reported_again() {
    let file = "import os\n\ndef a(count):\n    total = count + 1\n    total = total * 2\n\n    return total\n\ndef b(y)\n    return y\n\ndef c(q):\n    return q + 3\n";
    let diff = python(file, &file.replace("total", "result"));
    assert_partial(&diff);
    assert_eq!(diff["changes"].as_array().map(Vec::len), Some(1), "{diff:#}");
    assert_eq!(diff["changes"][0]["refactoring_kind"], "RENAME_VARIABLE", "{diff:#}");
    assert_eq!(diff["incomplete"]["source_ranges"], json!([]), "{diff:#}");

    let rename = json!({"refactoring_kind":"RENAME_VARIABLE","old_node":diff["changes"][0]["old_node"],"new_node":diff["changes"][0]["new_node"]});
    let new = file.replace("total", "result");
    let within = |new: &str| {
        let side = split(&tree(new), new, "python").unwrap();
        renamed(&rename, &tree(new), &Text::new(new, &side, "python")).map(|found| (found.names, found.within))
    };
    assert_eq!(within(&new), Some((("total", "result"), Some(2..7))));
    // The old name is still there, so the new one is no other name for it.
    assert_eq!(within(&new.replace("return result", "return total")), None);
    assert!(within(&new.replace("return q", "return total")).is_some(), "another function");
}

fn tree(source: &str) -> Value {
    serde_json::from_str(&crate::native_semantic_tree_json(source, 64_000_000).unwrap()).unwrap()
}

/// The error is new, so the rest of the file is read differently, but only one line was edited.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn a_new_error_is_reported_where_it_is() {
    for (from, to, line) in [("return x;", "return x +* y;", 8), ("int three(int b)", "MACRO int three(int b)", 11)] {
        let diff = c(C, &C.replace(from, to));
        assert_partial(&diff);
        let changes = diff["changes"].as_array().unwrap();
        assert!(!changes.is_empty(), "{diff:#}");
        for change in changes {
            for side in ["old_node", "new_node"].iter().filter(|side| change[**side].is_object()) {
                let at = &change[*side]["position"];
                assert!(at["start_line"].as_u64().unwrap() < line && at["end_line"].as_u64().unwrap() + 1 >= line, "{change:#}");
            }
        }
    }
}

/// An error that never closes puts the whole file in it, but the functions were read all the same.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn whole_functions_inside_an_error_are_reviewed() {
    let body = |from: usize, to: usize| (from..to).map(|n|
        format!("int f{n}(int a)\n{{\n    int b = a * {n};\n    return b + {n};\n}}\n\n")).collect::<String>();
    let old = format!("#if A\nint start(int a) {{\n#else\nint start(long a) {{\n#endif\n    return a;\n}}\n\n{}", body(10, 20));
    let raw: Value = serde_json::from_str(&crate::run_python_wasm_process_pair(&wasm("cpp_parser.wasm"), &old, "", "a.c", &old, "", "a.c",
        400_000_000, 64_000_000, "c").unwrap().0).unwrap();
    fn deepest(node: &Value, inside: bool) -> bool {
        let inside = inside || is_unread(node);
        inside && node["node_type"] == "function_definition" || children(node).any(|child| deepest(child, inside))
    }
    assert!(deepest(&raw, false), "the premise: functions inside an error: {raw:#}");
    let diff = c(&old, &old.replace("return b + 15", "return b + 99"));
    assert_partial(&diff);
    assert_eq!(only_change(&diff).1, false, "{diff:#}");
    assert!(diff["changes"][0]["new_node"]["label"].as_str().unwrap().contains("99"), "{diff:#}");
}

#[test]
fn a_file_that_is_mostly_unread_is_refused() {
    for (old, new) in [("def f(", "def g("), ("x = 1\n", "x = (1 + [2, {3\ny = (((\n")] {
        let diff = python(old, new);
        assert_eq!(diff["is_fallback"], true, "{diff:#}");
        assert_eq!(diff["metadata"]["review_status"], "not_reviewed", "{diff:#}");
    }
}

#[test]
fn identical_sources_have_nothing_to_explain() {
    let diff = python(PYTHON, PYTHON);
    assert_eq!(diff["metadata"]["review_status"], PARTIALLY_REVIEWED, "{diff:#}");
    assert_eq!((&diff["completeness"], &diff["incomplete"]), (&json!("complete"), &Value::Null), "{diff:#}");
    assert_eq!((&diff["changes"], &diff["is_style_only"]), (&json!([]), &json!(false)), "{diff:#}");
    assert!(crate::live_server::certify_live_diff_value(diff).is_ok());
}

#[test]
fn an_added_or_deleted_file_is_one_change_with_its_unread_parts() {
    for (old, new, kind) in [("", PYTHON, "ADDITION"), (PYTHON, "", "DELETION")] {
        let diff = python(old, new);
        assert_partial(&diff);
        assert_eq!(diff["changes"].as_array().map(Vec::len), Some(1), "{diff:#}");
        assert_eq!(diff["changes"][0]["change_type"], kind);
    }
}

/// To find the end of an error takes a parser more work than the text around it. The budget for the
/// size of the file is not enough here, and that is no reason to refuse it. A tight one is kept.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn a_parser_gets_the_fuel_to_find_the_end_of_an_error() {
    let functions: Vec<String> = (0..90).map(|n| format!("function f{n}(x) {{\n  const y = x + {n};\n  return y;\n}}\n")).collect();
    let old = format!("function b( {{ return 2; }}\n{}", functions.concat());
    let new = old.replace("x + 20;", "x + 99;");
    let review = |config: &str| crate::native_wasm_single_diff("javascript", &wasm("js_ts_parser.wasm"), &old, &new, "a.js", "a.js", config, None);
    let diff = review("{}").unwrap();
    assert_partial(&diff);
    assert_eq!(only_change(&diff), (83, false));
    let budget = crate::content_fuel_budget(20_000_000, (old.len() + new.len()) as u64);
    let used = diff["metadata"]["engine_telemetry"]["calls"][0]["fuel_consumed"].as_u64().unwrap();
    assert!(used > budget, "the premise: {used} of {budget}");
    assert!(review(r#"{"plugin_fuel":999999}"#).unwrap_err().contains("fuel"));
}

/// `/*/` opens a comment and does not close it. This crashed the review.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn a_comment_that_starts_with_a_slash_is_read() {
    let old = "int f(int a) {\n    return a /*/ note */ + 1;\n}\n";
    let diff = c(old, &old.replace("a /*/ note */ + 1", "a /*/ other */ - 1"));
    assert_eq!(diff["changes"].as_array().map(Vec::len), Some(1), "{diff:#}");
    let diff = c(old, &old.replace("note", "other"));
    assert_eq!(diff["completeness"], "equivalent", "{diff:#}");
}

/// The two steps that a binding calls give the review of the native chain.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn a_binding_gets_the_same_partial_review() {
    let new = C.replace("b * 3", "b * 4").replace("__init int", "__init long int");
    let config = json!({"parser_allowlist": null}).to_string();
    let tree = |source: &str| {
        let (raw, _) = crate::run_python_wasm_process_pair(&wasm("cpp_parser.wasm"), source, "", "a.c", source, "", "a.c",
            400_000_000, 64_000_000, "c").unwrap();
        let literal = call("enrich_literal_labels", json!([raw, source]));
        call("enrich_profile_labels", json!([literal.to_string(), source, "c"]))
    };
    let (a, b) = (tree(C), tree(&new));
    let finalized = call("finalize_review", json!([a.to_string(), b.to_string(), C, new, "c", config]));
    assert!(finalized.get("fallback_diff").is_none(), "{finalized:#}");
    let routed = call("complete_routed_review", json!([json!({"finalized":finalized,"language":"c","old_source":C,
        "new_source":new,"old_filename":"a.c","new_filename":"a.c","old_tree":a,"new_tree":b}).to_string()]));
    assert_partial(&routed);
    let native = c(C, &new);
    assert_eq!(routed["changes"], native["changes"]);
    assert_eq!(routed["incomplete"], native["incomplete"]);
}

/// A protected setting can be in the part that was not read.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
fn a_rule_that_applies_to_the_file_still_stops_the_review() {
    let new = C.replace("b * 3", "b * 4");
    let review = |language: &str| crate::native_wasm_single_diff("c", &wasm("cpp_parser.wasm"), C, &new, "a.c", "a.c", "{}",
        Some(&[json!({"rule_id":"r","severity":"immutable","language":language,"path":"two","message":"m","files":[]})]));
    assert!(review("c").unwrap_err().contains("requires parsed trees"));
    assert_partial(&review("json").unwrap());
}

/// The live route serves it, and does not take a mark that core did not make.
#[test]
fn the_live_route_takes_only_what_core_marked() {
    let diff = python(PYTHON, &PYTHON.replace("return 3", "return 4"));
    assert!(crate::live_server::certify_live_diff_value(diff.clone()).is_ok());
    for (pointer, value) in [("/metadata/review_status", Value::Null), ("/is_style_only", json!(true)),
        ("/incomplete/reason", json!("other")), ("/changes", json!({})), ("/is_fallback", json!(true))] {
        let mut other = diff.clone();
        *other.pointer_mut(pointer).unwrap() = value;
        assert!(crate::live_server::certify_live_diff_value(other).is_err(), "accepted {pointer}");
    }
}

/// Names and values in the file stay out of what a user may paste into a report.
#[test]
fn the_explanation_holds_no_source_text() {
    let old = PYTHON.replace("return y", "return secret_name") + "\nclass D:\n    def o(self):\n        return os.getcwd()\n";
    let diff = python(&old, &old.replace("secret_name", "secret_other"));
    assert_partial(&diff);
    assert!(!diff["incomplete"].to_string().contains("secret"), "{:#}", diff["incomplete"]);
}

#[test]
fn hunks_cover_exactly_the_lines_that_differ() {
    let check = |old: &str, new: &str| {
        let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
        let (mut i, mut j) = (0, 0);
        let mut found = 0;
        for hunk in hunks(old, new) {
            assert_eq!(a[i..hunk.old.start], b[j..hunk.new.start]);
            (i, j) = (hunk.old.end, hunk.new.end);
            found += 1;
        }
        assert_eq!(a[i..], b[j..]);
        found
    };
    assert_eq!(check("a\nb\nc\n", "a\nb\nc\n"), 0);
    assert_eq!(check("a\nb\nc\nd\n", "x\nb\nc\ny\nd\n"), 2);
    assert_eq!(check("", "a\n"), 1);
    // Too large for a table: found by the lines that are there once.
    let long: Vec<String> = (0..5000).map(|n| format!("line {n}\n")).collect();
    let mut other = long.clone();
    other[10] = "new\n".to_owned();
    other.remove(3000);
    other.insert(4500, "more\n".to_owned());
    assert_eq!(check(&long.concat(), &other.concat()), 3);
}
