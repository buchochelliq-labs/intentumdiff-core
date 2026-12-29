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
        ("tsql", "a.tsql", selects, "Reorder statement select statement 'SELECT b FROM u' from sibling 1 to 0"),
        ("tsql", "a.tsql", ("DELETE FROM t;\nUPDATE u SET b = 2;\n", "UPDATE u SET b = 2;\nDELETE FROM t;\n"),
            "Reorder statement 'UPDATE u' from sibling 1 to 0"),
        ("tsql", "a.tsql", ("SELECT a FROM t;\nGO\nSELECT b FROM u;\n", "SELECT b FROM u;\nGO\nSELECT a FROM t;\n"),
            "Reorder batch 'SELECT b FROM u' from sibling 1 to 0"),
        ("sql", "a.sql", selects, "Reorder statement 'SELECT b FROM u' from sibling 1 to 0"),
        ("cmake", "CMakeLists.txt", ("set(A 1)\nadd_library(l a.c)\n", "add_library(l a.c)\nset(A 1)\n"),
            "Reorder statement call 'add_library(l)' from sibling 1 to 0"),
    ] {
        assert_eq!(descriptions(language, file, old, new), [format!("MODIFICATION {expected}")], "{language} {old:?}");
    }
}

#[test]
fn a_new_sql_statement_does_not_change_the_ones_below_it() {
    let two = "SELECT a FROM t;\nSELECT b FROM u;\n";
    let three = "SELECT z FROM z;\nSELECT a FROM t;\nSELECT b FROM u;\n";
    assert_eq!(descriptions("sql", "a.sql", two, three), ["ADDITION Add statement 'SELECT z FROM z'"]);
    assert_eq!(descriptions("sql", "a.sql", three, two), ["DELETION Remove statement 'SELECT z FROM z'"]);
    assert_eq!(
        descriptions("sql", "a.sql", two, "SELECT b FROM u;\nSELECT z FROM z;\nSELECT a FROM t;\n"),
        ["ADDITION Add statement 'SELECT z FROM z'",
            "MODIFICATION Reorder statement 'SELECT b FROM u' from sibling 1 to 0"]
    );
    // An edited statement is still an edit, and layout alone is nothing.
    assert_eq!(
        descriptions("sql", "a.sql", two, "SELECT a FROM t;\nSELECT c FROM u;\n"),
        ["MODIFICATION Change 'b' to 'c'"]
    );
    assert!(descriptions("sql", "a.sql", two, "SELECT a FROM t;\n\n\nSELECT b\nFROM u;\n").is_empty());
}

/// A `SELECT` that moved, with another number, was "Remove statement 'CREATE TABLE a'" and four more.
#[test]
fn a_statement_that_moved_and_was_edited_is_one_move_and_the_edit() {
    let (a, b) = ("CREATE TABLE a (id INT, name TEXT);\n", "CREATE TABLE b (id INT, v TEXT);\n");
    let c = "SELECT id, name FROM a WHERE id > 1 ORDER BY name;\n";
    let old = format!("{a}{b}{c}");
    let moved = "MODIFICATION Reorder statement 'SELECT id, name FROM a WHERE id > 1 ORDER BY name' from sibling 2 to 0";
    for (from, to, edit) in [
        ("> 1", "> 2", "MODIFICATION Change 1 to 2"),
        ("BY name", "BY id", "MODIFICATION Change 'name' to 'id'"),
        ("id, name", "id", "DELETION Remove term 'name'"),
        ("id, name", "name, id", "MODIFICATION Change 'id, name' to 'name, id'"),
        (" WHERE id > 1", "", "DELETION Remove WHERE clause 'WHERE id > 1'"),
        ("id >", "id >=", "MODIFICATION Change operator '>' to '>='"),
    ] {
        let new = format!("{}{a}{b}", c.replacen(from, to, 1));
        assert_eq!(descriptions("sql", "a.sql", &old, &new), [moved, edit], "{new}");
    }
    let new = format!("{}{a}{b}", c.replace("> 1", "> 2"));
    let found = descriptions("tsql", "a.tsql", &old, &new);
    assert_eq!(found, ["MODIFICATION Change WHERE clause 'id > 1' to 'id > 2'",
        "MODIFICATION Reorder select statement 'SELECT id, name FROM a WHERE id > 1 ORDER BY name' from sibling 2 to 0"]);
}

#[test]
fn an_edit_below_a_new_statement_is_only_that_edit() {
    let (a, c) = ("CREATE TABLE a (id INT);\n", "SELECT id FROM a WHERE id > 1;\n");
    let new = format!("DELETE FROM z;\n{a}{}", c.replace("> 1", "> 2"));
    assert_eq!(
        descriptions("sql", "a.sql", &format!("{a}{c}"), &new),
        ["ADDITION Add statement 'DELETE FROM z'", "MODIFICATION Change 1 to 2"]
    );
}

/// Two statements are one only without a doubt: about one table, and alike.
#[test]
fn another_statement_is_not_an_edited_one() {
    let (a, b) = ("UPDATE a SET n = 1 WHERE id = 7;\n", "CREATE TABLE b (id INT, v TEXT);\n");
    let c = "SELECT x FROM y;\n";
    for (gone, come) in [(a, "UPDATE c SET n = 1 WHERE id = 7;\n"), (c, "SELECT q, r, s FROM t, u WHERE q > r;\n")] {
        let old = format!("{b}{gone}DROP TABLE k;\n");
        let new = format!("{come}DROP TABLE k;\n{b}");
        let found = descriptions("sql", "a.sql", &old, &new);
        assert_eq!(found[0], format!("ADDITION Add statement '{}'", come.trim_end().trim_end_matches(';')));
        assert_eq!(found[1], format!("DELETION Remove statement '{}'", gone.trim_end().trim_end_matches(';')));
        assert!(found.len() == 3 && found[2].contains("Reorder"), "{found:?}");
    }
}
