//! SQL edits judged from source through the real registry-pinned component (core#382).
use serde_json::{json, Value};

fn review(old: &str, new: &str) -> Value {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    std::fs::copy(std::path::Path::new(&dir).join("sql_parser.wasm"), fixture.path().join("sql_parser.wasm"))
        .expect("copy exact verified parser bytes");
    std::fs::write(fixture.path().join("parser_manifest.json"), json!({
        "schema_version": 1,
        "parsers": {"sql": {"plugin_id": "sql", "wasm": "sql_parser.wasm", "extensions": [".sql"]}},
        "extension_index": {".sql": "sql"}
    }).to_string()).expect("test-only manifest");
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), "a.sql", old, new, "{}",
        fixture.path().to_str().expect("UTF-8 path"),
    ).expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid response");
    response["diff"].clone()
}

fn descriptions(diff: &Value) -> Vec<String> {
    diff["changes"].as_array().expect("changes").iter()
        .map(|c| c["description"].as_str().unwrap_or("").to_owned()).collect()
}

const QUERY: &str = "SELECT c.name, COUNT(*) AS n FROM customers c LEFT JOIN orders o ON o.cid = c.id \
WHERE o.status = 'Open' AND o.qty > 3 GROUP BY c.name HAVING COUNT(*) > 2 ORDER BY n DESC LIMIT 10;\n";

#[test]
fn keyword_case_comments_and_layout_are_equivalent() {
    let lower = "select c.name, count(*) as n from customers c left join orders o on o.cid = c.id \
where o.status = 'Open' and o.qty > 3 group by c.name having count(*) > 2 order by n desc limit 10;\n";
    let commented = QUERY.replace(" FROM", " /* the - table */ FROM").replace(" AND", " -- and\n AND");
    for (old, new) in [
        ("SELECT a FROM t;\n", "select a from t;\n"),
        ("SELECT b FROM t GROUP BY b;\n", "SELECT b FROM t /* g */ GROUP BY b;\n"),
        ("DELETE FROM t WHERE id IN (1, 2);\n", "delete from t where id in (1, 2);\n"),
        ("SELECT a FROM t WHERE a IS NOT NULL;\n", "Select a From t Where a Is Not Null;\n"),
        ("SELECT CASE WHEN a > 1 THEN 'x' END FROM t;\n", "SELECT CASE /* n */ WHEN a > 1 THEN 'x' END FROM t;\n"),
        ("UPDATE t SET a = NULL WHERE id = 7;\n", "update t set a = null where id = 7;\n"),
        ("CREATE TABLE t (id INT PRIMARY KEY, n VARCHAR(20) NOT NULL);\n",
         "create table t (id int primary key, n varchar(20) not null);\n"),
        (QUERY, lower),
        (QUERY, commented.as_str()),
    ] {
        let diff = review(old, new);
        assert_eq!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
        assert_eq!(diff["completeness"], "equivalent", "{old}{new}");
    }
}

#[test]
fn an_array_or_an_index_does_not_hide_comments_or_keyword_case() {
    // `[` opens a quoted name only when it closes in the same text. Before an array element it
    // does not, and the comparison without spelling was then skipped for the whole file.
    for (old, new) in [
        ("SELECT a[0], b FROM t;\n", "select a[0], b from t;\n"),
        ("SELECT ARRAY[1, 2, 3], x FROM t;\n", "SELECT ARRAY[1, /* two */ 2, 3], x FROM t;\n"),
        ("SELECT f(a, b)[0] FROM t;\n", "SELECT f(a, /* b */ b)[0] FROM t;\n"),
    ] {
        let diff = review(old, new);
        assert_eq!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
        assert_eq!(diff["completeness"], "equivalent", "{old}{new}");
    }
    for (old, new) in [
        ("SELECT a[0], b FROM t;\n", "SELECT a[1], b FROM t;\n"),
        ("SELECT a[k] FROM t;\n", "SELECT a[K] FROM t;\n"),
        ("SELECT ARRAY['x', 'y'] FROM t;\n", "SELECT ARRAY['X', 'y'] FROM t;\n"),
        ("SELECT ARRAY[1, 2] FROM t;\n", "SELECT ARRAY[2, 1] FROM t;\n"),
    ] {
        let diff = review(old, new);
        assert_ne!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
        assert_eq!(diff["has_semantic_changes"], true, "{old}{new}");
    }
}

#[test]
fn words_a_statement_means_the_same_without_are_equivalent() {
    for (old, new) in [
        ("SELECT a FROM t INNER JOIN u ON t.i = u.i;\n", "SELECT a FROM t JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t LEFT OUTER JOIN u ON t.i = u.i;\n", "SELECT a FROM t LEFT JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t FULL OUTER JOIN u ON t.i = u.i;\n", "SELECT a FROM t FULL JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t WHERE a <> 1;\n", "SELECT a FROM t WHERE a != 1;\n"),
        ("SELECT a FROM t ORDER BY a ASC, b DESC;\n", "SELECT a FROM t ORDER BY a, b DESC;\n"),
        ("SELECT a AS x, b + 1 AS y FROM t AS q;\n", "SELECT a x, b + 1 y FROM t q;\n"),
    ] {
        for (old, new) in [(old, new), (new, old)] {
            let diff = review(old, new);
            assert_eq!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
            assert_eq!(diff["completeness"], "equivalent", "{old}{new}");
        }
    }
    for (old, new) in [
        ("SELECT a FROM t LEFT OUTER JOIN u ON t.i = u.i;\n", "SELECT a FROM t JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t LEFT JOIN u ON t.i = u.i;\n", "SELECT a FROM t FULL OUTER JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t INNER JOIN u ON t.i = u.i;\n", "SELECT a FROM t CROSS JOIN u;\n"),
        ("SELECT a FROM t WHERE a <> 1;\n", "SELECT a FROM t WHERE a = 1;\n"),
        ("SELECT a FROM t WHERE a <> 1;\n", "SELECT a FROM t WHERE a < 1;\n"),
        ("SELECT a FROM t ORDER BY a ASC;\n", "SELECT a FROM t ORDER BY a DESC;\n"),
        ("SELECT a AS x FROM t;\n", "SELECT a FROM t;\n"),
        ("SELECT a FROM t WHERE a = '<>';\n", "SELECT a FROM t WHERE a = '!=';\n"),
    ] {
        let diff = review(old, new);
        assert!(!descriptions(&diff).is_empty(), "{old}{new}");
        assert_eq!(diff["completeness"], "complete", "{old}{new}");
    }
}

#[test]
fn a_change_made_only_of_keywords_is_reported_and_named() {
    for (old, new, expected) in [
        ("CREATE TABLE t (id INT, n VARCHAR(20) NOT NULL);\n", "CREATE TABLE t (id INT, n VARCHAR(20));\n",
         "Remove 'NOT NULL' from column_definition('n VARCHAR(20) NOT NULL')"),
        ("CREATE TABLE t (id INT);\n", "CREATE TABLE t (id INT PRIMARY KEY);\n",
         "Add 'PRIMARY KEY' to column_definition('id INT')"),
        ("SELECT DISTINCT a FROM t;\n", "SELECT a FROM t;\n", "Remove 'DISTINCT' from select"),
    ] {
        let diff = review(old, new);
        let got = descriptions(&diff);
        assert!(got.len() == 1 && got[0].starts_with(expected), "{old}{new}{got:?}");
        assert_eq!(diff["completeness"], "complete");
    }
    let union = review("SELECT a FROM t UNION ALL SELECT b FROM u;\n", "SELECT a FROM t UNION SELECT b FROM u;\n");
    assert!(descriptions(&union).iter().any(|d| d.starts_with("Remove 'ALL' from ")), "{union:#}");
}

#[test]
fn names_and_values_keep_their_letter_case() {
    for (old, new) in [
        ("SELECT \"A\" FROM t;\n", "SELECT \"a\" FROM t;\n"),
        ("SELECT a FROM t WHERE b = 'X';\n", "SELECT a FROM t WHERE b = 'x';\n"),
        ("SELECT Abc FROM t;\n", "SELECT abc FROM t;\n"),
        ("SELECT myfn(a) FROM t;\n", "SELECT MyFn(a) FROM t;\n"),
        ("SELECT '/* a */' FROM t;\n", "SELECT '/* b */' FROM t;\n"),
    ] {
        assert_eq!(review(old, new)["completeness"], "complete", "{old}{new}");
        assert!(!descriptions(&review(old, new)).is_empty(), "{old}{new}");
    }
}

#[test]
fn a_renamed_table_alias_is_one_change() {
    for (old, new, expected) in [
        ("SELECT x.b FROM t x, t y WHERE x.a = y.a;\n", "SELECT p.b FROM t p, t y WHERE p.a = y.a;\n",
         vec!["Rename alias 'x' -> 'p'"]),
        ("SELECT u.*, u.a + 1 AS n FROM users u JOIN orders o ON o.uid = u.id;\n",
         "SELECT x.*, x.a + 1 AS n FROM users x JOIN orders ord ON ord.uid = x.id;\n",
         vec!["Rename alias 'o' -> 'ord'", "Rename alias 'u' -> 'x'"]),
        ("SELECT u.id FROM users u WHERE u.id = 1;\n", "SELECT x.id FROM users x WHERE x.id = 2;\n",
         vec!["Rename alias 'u' -> 'x'", "Update literal('1') -> literal('2')"]),
    ] {
        let mut got = descriptions(&review(old, new));
        got.sort();
        assert_eq!(got, expected, "{old}{new}");
    }
}

#[test]
fn an_alias_that_means_something_else_is_not_a_rename() {
    for (old, new) in [
        // Swapped, left behind in one place, moved to another table, and taken from another alias.
        ("SELECT x.a FROM t x, u y;\n", "SELECT x.a FROM t y, u x;\n"),
        ("SELECT x.a, x.b FROM t x;\n", "SELECT p.a, x.b FROM t p;\n"),
        ("SELECT x.a FROM t x;\n", "SELECT p.a FROM u p;\n"),
        ("SELECT x.a, y.a FROM t x, u y;\n", "SELECT y.a, y.a FROM t y, u y;\n"),
    ] {
        let got = descriptions(&review(old, new));
        assert!(!got.is_empty(), "{old}{new}");
        assert!(!got.iter().any(|d| d.starts_with("Rename alias")), "{old}{new}{got:?}");
    }
}

/// core#398: each clause was a text comparison, or a vague "Change '1' to '2' in program".
#[test]
fn warehouse_statements_give_one_precise_change() {
    for (statement, from, to, expected) in [
        ("CREATE TABLE t (id INT, d DATE) USING DELTA PARTITIONED BY (d) TBLPROPERTIES ('a' = '1');", "'1'", "'2'", "literal"),
        ("CREATE TABLE t (id INT, d DATE) CLUSTER BY (id);", "(id);", "(d);", "identifier"),
        ("SELECT raw:a.b[1]::int FROM t;", "[1]", "[2]", "literal"),
        ("SELECT * FROM t PIVOT (SUM(x) FOR q IN ('a', 'b'));", "SUM", "MAX", "identifier"),
        ("OPTIMIZE t ZORDER BY (a);", "(a)", "(b)", "identifier"),
        ("COPY INTO t FROM 's3://x' FILEFORMAT = CSV;", "CSV", "JSON", "identifier"),
        ("SELECT a FROM t QUALIFY ROW_NUMBER() OVER (PARTITION BY a ORDER BY b) = 1;", "= 1", "= 2", "literal"),
        ("SELECT * EXCEPT (a) FROM t;", "(a)", "(b)", "identifier"),
        ("SELECT * FROM t TABLESAMPLE (1 PERCENT);", "(1", "(2", "literal"),
        ("SELECT * FROM t VERSION AS OF 1;", "OF 1", "OF 2", "literal"),
        ("FROM t |> WHERE a > 1;", "> 1;", "> 2;", "literal"),
    ] {
        let diff = review(&format!("{statement}\n"), &format!("{}\n", statement.replace(from, to)));
        let got = descriptions(&diff);
        assert!(got.len() == 1 && got[0].starts_with(&format!("Update {expected}(")), "{statement} {got:?}");
        assert_eq!(diff["completeness"], "complete", "{statement}");
    }
    let sorted = "SELECT a FROM t QUALIFY ROW_NUMBER() OVER (PARTITION BY a ORDER BY b) = 1;\n";
    let diff = review(sorted, &sorted.replace("BY b", "BY b DESC"));
    assert_eq!(descriptions(&diff), ["Add 'DESC' to order_target"]);
}

/// The old grammar ran out of its work budget at about 36 statements like these.
#[test]
fn a_file_of_two_hundred_statements_is_read() {
    let file = |value: u32| (0..200).map(|i| {
        let value = if i == 150 { value } else { 1 };
        format!("SELECT a, SUM(b) AS total FROM t{i} JOIN u ON t{i}.id = u.id WHERE c = {value} GROUP BY a ORDER BY a;\n")
    }).collect::<String>();
    let diff = review(&file(1), &file(9));
    assert_eq!(descriptions(&diff), ["Update literal('1') -> literal('9')"]);
    assert_eq!(diff["completeness"], "complete");
}
