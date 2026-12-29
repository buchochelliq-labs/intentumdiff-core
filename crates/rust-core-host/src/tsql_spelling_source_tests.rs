//! T-SQL edits judged from source through the real registry-pinned component (core#382).
use serde_json::{json, Value};

fn review(old: &str, new: &str) -> Value {
    review_as("tsql", old, new)
}

/// The folder with the parser of *language*. Shared, because a parser is compiled once per path.
fn parsers(language: &str) -> &'static std::path::Path {
    static FOLDERS: std::sync::OnceLock<[tempfile::TempDir; 2]> = std::sync::OnceLock::new();
    let folders = FOLDERS.get_or_init(|| ["sql", "tsql"].map(|language| {
        let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
        let wasm = format!("{language}_parser.wasm");
        let folder = tempfile::tempdir().expect("isolated parser staging");
        std::fs::copy(std::path::Path::new(&dir).join(&wasm), folder.path().join(&wasm))
            .expect("copy exact verified parser bytes");
        let extension = format!(".{language}");
        std::fs::write(folder.path().join("parser_manifest.json"), json!({
            "schema_version": 1,
            "parsers": {language: {"plugin_id": language, "wasm": wasm, "extensions": [extension]}},
            "extension_index": {extension.as_str(): language}
        }).to_string()).expect("test-only manifest");
        folder
    }));
    folders[usize::from(language == "tsql")].path()
}

fn review_as(language: &str, old: &str, new: &str) -> Value {
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), &format!("a.{language}"), old, new, "{}",
        parsers(language).to_str().expect("UTF-8 path"),
    ).expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid response");
    response["diff"].clone()
}

fn descriptions(diff: &Value) -> Vec<String> {
    diff["changes"].as_array().expect("changes").iter()
        .map(|c| c["description"].as_str().unwrap_or("").to_owned()).collect()
}


#[test]
fn words_a_clause_means_the_same_without_are_equivalent() {
    for (old, new) in [
        ("SELECT a FROM t INNER JOIN u ON t.i = u.i;\n", "SELECT a FROM t JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t LEFT OUTER JOIN u ON t.i = u.i;\n", "SELECT a FROM t LEFT JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t WHERE a <> 1;\n", "SELECT a FROM t WHERE a != 1;\n"),
        ("SELECT a FROM t ORDER BY a ASC, b DESC;\n", "SELECT a FROM t ORDER BY a, b DESC;\n"),
        ("SELECT a AS b, CAST(c AS int) AS d FROM t;\n", "SELECT a b, CAST(c AS int) d FROM t;\n"),
        ("UPDATE o SET a = 1 FROM t o INNER JOIN u ON o.i = u.i;\n", "UPDATE o SET a = 1 FROM t o JOIN u ON o.i = u.i;\n"),
        ("CREATE PROCEDURE p AS\nBEGIN\nSELECT a FROM t INNER JOIN u ON t.i <> u.i;\nEND\n",
         "create procedure p as\nbegin\nselect a from t join u on t.i != u.i;\nend\n"),
    ] {
        let diff = review(old, new);
        assert_eq!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
        assert_eq!(diff["completeness"], "equivalent", "{old}{new}");
    }
}

#[test]
fn words_that_matter_are_reported() {
    for (old, new) in [
        ("SELECT a FROM t LEFT JOIN u ON t.i = u.i;\n", "SELECT a FROM t JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t OUTER APPLY f(t.i) u;\n", "SELECT a FROM t CROSS APPLY f(t.i) u;\n"),
        ("SELECT a FROM t INNER HASH JOIN u ON t.i = u.i;\n", "SELECT a FROM t INNER LOOP JOIN u ON t.i = u.i;\n"),
        ("SELECT a FROM t ORDER BY a ASC;\n", "SELECT a FROM t ORDER BY a DESC;\n"),
        ("SELECT a FROM t WHERE a < 1;\n", "SELECT a FROM t WHERE a <> 1;\n"),
        ("SELECT a AS b FROM t;\n", "SELECT a AS B2 FROM t;\n"),
        ("SELECT CAST(a AS int) FROM t;\n", "SELECT CAST(a AS bigint) FROM t;\n"),
        ("SELECT a FROM t WHERE a = 'INNER JOIN';\n", "SELECT a FROM t WHERE a = 'JOIN';\n"),
        ("SELECT [A] FROM t;\n", "SELECT [a] FROM t;\n"),
        ("SELECT 'A' FROM t;\n", "SELECT 'a' FROM t;\n"),
        ("SELECT a FROM t WHERE b = 'a  b';\n", "SELECT a FROM t WHERE b = 'a b';\n"),
        ("SELECT DISTINCT a FROM t;\n", "SELECT a FROM t;\n"),
        ("SELECT TOP 5 a FROM t;\n", "SELECT TOP 6 a FROM t;\n"),
    ] {
        let found = descriptions(&review(old, new));
        assert_eq!(found.len(), 1, "{old}{new}{found:?}");
    }
}

#[test]
fn a_renamed_alias_is_one_rename() {
    for (old, new) in [
        ("SELECT x.b FROM t x, t2 y WHERE x.a = y.a;\n", "SELECT p.b FROM t p, t2 y WHERE p.a = y.a;\n"),
        ("SELECT x.b FROM t AS x JOIN u AS y ON x.a = y.a ORDER BY x.b;\n",
         "SELECT p.b FROM t AS p JOIN u AS y ON p.a = y.a ORDER BY p.b;\n"),
        ("SELECT y.b FROM u y JOIN dbo.t x ON x.a = y.a;\n", "SELECT y.b FROM u y JOIN dbo.t p ON p.a = y.a;\n"),
        ("UPDATE x SET x.a = 1 FROM t x WHERE x.b = 2;\n", "UPDATE p SET p.a = 1 FROM t p WHERE p.b = 2;\n"),
        ("CREATE PROCEDURE q AS\nBEGIN\nSELECT x.b FROM t x WHERE x.a = 1;\nSELECT x.c FROM v x;\nEND\n",
         "CREATE PROCEDURE q AS\nBEGIN\nSELECT p.b FROM t p WHERE p.a = 1;\nSELECT x.c FROM v x;\nEND\n"),
    ] {
        let place = if old.starts_with("CREATE PROCEDURE q") { " in function 'q'" } else { "" };
        assert_eq!(descriptions(&review(old, new)), [format!("Rename alias 'x' to 'p'{place}")], "{old}{new}");
    }
    let both = descriptions(&review(
        "SELECT x.b FROM t x WHERE x.a = 1;\n", "SELECT p.b FROM t p WHERE p.a = 2;\n"));
    assert_eq!(both.len(), 2, "the condition changed too: {both:?}");
    assert!(both.iter().any(|d| d == "Rename alias 'x' to 'p'"), "{both:?}");
}

#[test]
fn an_alias_that_is_not_only_renamed_is_not_called_a_rename() {
    for (old, new) in [
        // One use now takes its column from the other table.
        ("SELECT x.b, x.a FROM t x JOIN u y ON x.i = y.i;\n", "SELECT x.b, y.a FROM t x JOIN u y ON x.i = y.i;\n"),
        // The aliases traded tables.
        ("SELECT x.b FROM t x JOIN u y ON x.i = y.i;\n", "SELECT x.b FROM t y JOIN u x ON x.i = y.i;\n"),
        // Another table under another name.
        ("SELECT x.b FROM t x;\n", "SELECT p.b FROM v p;\n"),
        // The old name is still used.
        ("SELECT x.b, x.c FROM t x;\n", "SELECT p.b, x.c FROM t p;\n"),
        // A column, not an alias.
        ("SELECT x FROM t x;\n", "SELECT p FROM t x;\n"),
    ] {
        let found = descriptions(&review(old, new));
        assert!(!found.is_empty() && found.iter().all(|d| !d.starts_with("Rename alias")), "{old}{new}{found:?}");
    }
}

/// More than 50 harmless and 50 real edits, each in both dialects (core#382). A harmless edit gives
/// no change, or only the one it names.
#[test]
fn harmless_edits_are_quiet_and_real_edits_are_reported_in_both_dialects() {
    let edits: Value = serde_json::from_str(include_str!("sql_edit_fixtures.json")).unwrap();
    let mut wrong = Vec::new();
    for language in ["sql", "tsql"] {
        for (kind, edits) in edits.as_object().unwrap() {
            assert!(edits.as_array().unwrap().len() >= 50);
            for edit in edits.as_array().unwrap() {
                let text = |i: usize| edit[i].as_str().unwrap_or("");
                let diff = review_as(language, text(0), text(1));
                let found = descriptions(&diff);
                let right = match kind.as_str() {
                    "real" => !found.is_empty(),
                    _ if text(2).is_empty() => found.is_empty() && diff["completeness"] != "incomplete",
                    _ => found == [text(2)],
                };
                if !right {
                    wrong.push(format!("{language} {kind}: {} => {}: {found:?} {}", text(0), text(1), diff["completeness"]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
