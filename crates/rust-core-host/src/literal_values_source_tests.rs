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

/// The certified route reads Python without the parser component, which the other tests use.
fn certified_python(old: &str, new: &str) -> Value {
    diff_python_sources_final_impl(old, new, "a.py", "a.py", "", "{}", COMPLETE, true, None,
        PYTHON_PARSER_BACKEND_NATIVE, "modified").expect("certified diff")
}

#[test]
fn an_equal_python_literal_is_style_only_on_every_route() {
    for (old, new) in [("1", "0x1"), ("1_000", "1000"), ("1.0", "1e0"), ("'a'", "\"a\""), (r#""\u0061""#, "'a'")] {
        let (old, new) = (format!("def f():\n    return {old}\n"), format!("def f():\n    return {new}\n"));
        let component = review("a.py", &old, &new);
        let certified = certified_python(&old, &new);
        if !old.contains('\'') && !new.contains('\'') {
            assert_eq!(component["change_groups"], certified["change_groups"], "{old} {new}");
        }
        for (route, diff) in [("component", component), ("certified", certified)] {
            assert_eq!(diff["changes"], serde_json::json!([]), "{route} {old} {new}");
            assert_eq!(diff["completeness"], "equivalent", "{route} {old} {new}: {diff}");
            assert_eq!(diff["is_style_only"], true, "{route} {old} {new}: {diff}");
            assert!(diff["metadata"].get("no_surviving_changes").is_none(), "{route} {old} {new}: {diff}");
        }
    }
    let changed = certified_python("x = [1, 2]\n", "x = [0x1, 3]\n");
    assert_eq!(changed["changes"].as_array().unwrap().len(), 1, "{changed}");
    assert_eq!(changed["is_style_only"], false);
}

#[test]
fn a_formatter_that_changes_quotes_and_layout_gives_an_equivalent_file() {
    for (old, new) in [
        ("f('a',1)\n", "f(\"a\", 1)\n"), ("x = 'a'  # c\n", "x = \"a\"  # d\n"),
        ("def f(a='x'):\n  return {'k':a}\n", "def f(a=\"x\"):\n    return {\"k\": a}\n"),
        ("x = ['a','b']\n", "x = [\n    \"a\",\n    \"b\",\n]\n"), ("x = 0XFF;y = 1\n", "x = 0xFF; y = 1\n"),
    ] {
        for (route, diff) in [("component", review("a.py", old, new)), ("certified", certified_python(old, new))] {
            assert_eq!(diff["changes"], serde_json::json!([]), "{route} {old} {new}");
            assert_eq!(diff["completeness"], "equivalent", "{route} {old} {new}: {diff}");
        }
    }
    for (file, old, new) in [
        ("a.js", "f(0XFF,1);\n", "f(0xFF, 1); // c\n"), ("a.go", "package a\n\nvar x = f(0xFF,1)\n", "package a\n\nvar x = f(255, 1)\n"),
        ("a.rs", "const X: i64 = f(0xff,1);\n", "const X: i64 = f(255, 1);\n"), ("a.json", "{\"a\":1.0}\n", "{\n  \"a\": 1e0\n}\n"),
    ] {
        assert_eq!(review(file, old, new)["completeness"], "equivalent", "{old} {new}");
    }
    // Not only layout: none of these may be called equivalent.
    for (old, new) in [
        ("x = 'a'  # type: ignore\n", "x = \"a\"\n"), ("x = ('a')\n", "x = (\"a\",)\n"), ("x = y['a']\n", "x = y[\"a\",]\n"),
        ("x: int = ['a']  # type: ignore\n", "x: int = [\n    \"a\"\n]\n"), ("x = [\n    'a'\n]  # type: ignore\n", "x = [\"a\"]\n"),
        ("async def f():\n    async for x in y('a'): pass\n", "async def f():\n    for x in y(\"a\"): pass\n"),
        ("if x:\n    f('a')\n    g()\n", "if x:\n    f(\"a\")\ng()\n"),
    ] {
        for diff in [review("a.py", old, new), certified_python(old, new)] {
            assert_ne!(diff["completeness"], "equivalent", "{old} {new}: {diff}");
        }
    }
}

#[test]
fn a_check_directive_that_a_formatter_lost_is_reported() {
    for new in ["x: int = f(\n    \"a\"\n)\n", "x: int = f(\n    'a',\n)\n", "x:int = f(\"a\")\n"] {
        for diff in [review("a.py", "x: int = f('a')  # type: ignore\n", new), certified_python("x: int = f('a')  # type: ignore\n", new)] {
            let changes = diff["changes"].as_array().unwrap();
            assert_eq!(changes.len(), 1, "{new}: {diff}");
            assert_eq!(changes[0]["description"], "Delete check_directive('# type: ignore')", "{new}");
        }
    }
    // The edit of the line is reported, so the directive that left with it is not.
    let edited = certified_python("x = f(1)  # type: ignore\n", "x = f(12)\n");
    assert_eq!(edited["changes"].as_array().unwrap().len(), 1, "{edited}");
}
