//! Spellings of one value, and values that only look alike, through the real parsers (#50).
use crate::*;
use serde_json::Value;

fn review(file: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let (language, component) = match file.rsplit_once('.').unwrap().1 {
        "py" => ("python", "python"), "js" => ("javascript", "js_ts"), "ts" => ("typescript", "js_ts"), "tsx" => ("tsx", "js_ts"),
        "json" => ("json", "json"), "go" => ("go", "go"), "java" => ("java", "java"), "rs" => ("rust", "rust"),
        "c" => ("c", "cpp"), "cs" => ("csharp", "csharp"), other => panic!("{other}"),
    };
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None).expect("wasm diff")
}

#[test]
fn another_spelling_of_a_value_is_equivalent() {
    for (file, template, old, new) in [
        ("a.py", "x = @\n", "170141183460469231731687303715884105728", "0x80000000000000000000000000000000"),
        ("a.py", "x = @\n", "1.0", "1e0"), ("a.py", "x = @\n", r#""\u0061""#, "'a'"),
        ("a.js", "x = @;\n", "1.0", "1e0"), ("a.js", "x = @;\n", "0xff", "255"), ("a.js", "x = @;\n", r#""\u0061""#, "'a'"),
        ("a.ts", "const x = @;\n", "1_000", "1e3"), ("a.tsx", "const x = <a b={@} />;\n", "0xff", "255"),
        ("a.json", "{\"a\": @}\n", r#""\u0061""#, r#""a""#), ("a.json", "{\"a\": @}\n", "1.0", "1e0"),
        ("a.go", "package a\n\nvar x = @\n", "0xff", "255"), ("a.java", "class A { int x = @; }\n", "0xff", "255"),
        ("a.rs", "const X: i64 = @;\n", "0xff", "255"), ("a.c", "int x = @;\n", "0xff", "255"),
        ("a.cs", "class A { int x = @; }\n", "0xff", "255"),
    ] {
        let diff = review(file, &template.replace('@', old), &template.replace('@', new));
        assert_eq!(diff["changes"], serde_json::json!([]), "{file} {old} {new}");
        assert_eq!(diff["completeness"], "equivalent", "{file} {old} {new}: {diff}");
    }
}

#[test]
fn a_value_that_only_looks_alike_is_a_change() {
    for (file, template, old, new) in [
        ("a.py", "x = @\n", "1", "1.0"), ("a.py", "x = @\n", "-0.0", "0.0"), ("a.py", "x = @\n", r#"b"\u0061""#, r#"b"a""#),
        ("a.js", "x = @;\n", "-0", "0"), ("a.js", "x = @;\n", "1n", "1"), ("a.js", "x = @;\n", "010", "10"),
        ("a.tsx", "const x = <a b=@ />;\n", r#""\u0061""#, r#""a""#),
        ("a.tsx", "const x = <a b=@ />;\n", r"'\u0061'", "'a'"), ("a.js", "const x = <a b=@ />;\n", r"'\u0061'", r#""a""#),
        ("a.json", "{\"a\": @}\n", "9007199254740992", "9007199254740993"), ("a.json", "{\"a\": @}\n", "-0", "0"),
        ("a.go", "package a\n\nvar x = @\n", "1", "1.0"), ("a.java", "class A { long x = @; }\n", "1", "1L"),
        ("a.c", "long x = @;\n", "0xffffffff", "4294967295"), ("a.c", "int x = @;\n", "010", "8"),
    ] {
        let diff = review(file, &template.replace('@', old), &template.replace('@', new));
        assert!(!diff["changes"].as_array().unwrap().is_empty(), "{file} {old} {new}: {diff}");
    }
}

#[test]
fn a_respelling_does_not_hide_another_edit() {
    let diff = review("a.js", "f(0xff, 1);\n", "f(255, 2);\n");
    let changes = diff["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{diff}");
    assert!(changes[0]["description"].as_str().unwrap().contains("'1'"), "{diff}");
}

#[test]
fn an_equal_spelling_says_where_it_is_and_what_its_value_is() {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join("python_parser.wasm");
    for (old, new, value) in [("1_000", "1000", "int(1000)"), ("'a.b'", "\"a.b\"", "string(a.b)"), ("1.50", "15e-1", "float(15e-1)")] {
        let diff = native_wasm_single_diff("python", parser.to_str().unwrap(), &format!("x = {old}\n"), &format!("x = {new}\n"),
            "a.py", "a.py", "{}", None).expect("wasm diff");
        let groups = diff["change_groups"].as_array().unwrap();
        let meta = &groups.iter().find(|group| group["metadata"]["canonical_old"] == value).unwrap_or_else(|| panic!("{value}: {diff}"))["metadata"];
        assert_eq!((meta["old_label"].as_str(), meta["new_label"].as_str()), (Some(old), Some(new)));
        assert_eq!(meta["evidence_depth"], "source_span");
        assert_eq!(meta["old_span"], serde_json::json!([4, 4 + old.len()]));
        assert_eq!(meta["new_span"], serde_json::json!([4, 4 + new.len()]));
    }
}
