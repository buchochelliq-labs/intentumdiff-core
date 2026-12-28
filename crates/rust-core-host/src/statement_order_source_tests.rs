//! Whole statements that changed places, came or went (tsql-parser#8), through the real parsers.
use crate::*;
use serde_json::Value;

fn descriptions(language: &str, filename: &str, old: &str, new: &str) -> Vec<String> {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(format!("{language}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    let diff: Value = native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, filename, filename, "{}", None)
        .expect("wasm diff");
    diff["changes"].as_array().unwrap().iter()
        .map(|c| format!("{} {}", c["change_type"].as_str().unwrap(), c["description"].as_str().unwrap()))
        .collect()
}

#[test]
fn statements_that_changed_places_are_a_change_of_the_order() {
    let selects = ("SELECT a FROM t;\nSELECT b FROM u;\n", "SELECT b FROM u;\nSELECT a FROM t;\n");
    for (language, file, (old, new), expected) in [
        ("tsql", "a.tsql", selects, "Reorder statement select_statement('SELECT b FROM u') from sibling 1 to 0"),
        ("tsql", "a.tsql", ("DELETE FROM t;\nUPDATE u SET b = 2;\n", "UPDATE u SET b = 2;\nDELETE FROM t;\n"),
            "Reorder statement('UPDATE u') from sibling 1 to 0"),
        ("tsql", "a.tsql", ("SELECT a FROM t;\nGO\nSELECT b FROM u;\n", "SELECT b FROM u;\nGO\nSELECT a FROM t;\n"),
            "Reorder batch('SELECT b FROM u') from sibling 1 to 0"),
        ("sql", "a.sql", selects, "Reorder statement('SELECT b FROM u') from sibling 1 to 0"),
        ("cmake", "CMakeLists.txt", ("set(A 1)\nadd_library(l a.c)\n", "add_library(l a.c)\nset(A 1)\n"),
            "Reorder statement call('add_library(l)') from sibling 1 to 0"),
    ] {
        assert_eq!(descriptions(language, file, old, new), [format!("MODIFICATION {expected}")], "{language} {old:?}");
    }
}

#[test]
fn a_new_sql_statement_does_not_change_the_ones_below_it() {
    let two = "SELECT a FROM t;\nSELECT b FROM u;\n";
    let three = "SELECT z FROM z;\nSELECT a FROM t;\nSELECT b FROM u;\n";
    assert_eq!(descriptions("sql", "a.sql", two, three), ["ADDITION Insert -> statement('SELECT z FROM z')"]);
    assert_eq!(descriptions("sql", "a.sql", three, two), ["DELETION Delete statement('SELECT z FROM z')"]);
    assert_eq!(
        descriptions("sql", "a.sql", two, "SELECT b FROM u;\nSELECT z FROM z;\nSELECT a FROM t;\n"),
        ["ADDITION Insert -> statement('SELECT z FROM z')",
            "MODIFICATION Reorder statement('SELECT b FROM u') from sibling 1 to 0"]
    );
    // An edited statement is still an edit, and layout alone is nothing.
    assert_eq!(
        descriptions("sql", "a.sql", two, "SELECT a FROM t;\nSELECT c FROM u;\n"),
        ["MODIFICATION Update identifier('b') -> identifier('c')"]
    );
    assert!(descriptions("sql", "a.sql", two, "SELECT a FROM t;\n\n\nSELECT b\nFROM u;\n").is_empty());
}
