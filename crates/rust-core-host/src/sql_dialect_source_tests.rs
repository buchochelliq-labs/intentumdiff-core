//! Which parser reads a `.sql` file, through the real components.
use serde_json::{json, Value};

fn response(config: &str, old: &str, new: &str) -> Value {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    let mut parsers = json!({});
    for (language, extensions) in [("sql", json!([".sql"])), ("tsql", json!([".tsql"])), ("plsql", json!([".pkb"]))] {
        let wasm = format!("{language}_parser.wasm");
        std::fs::copy(std::path::Path::new(&dir).join(&wasm), fixture.path().join(&wasm)).expect("copy exact verified parser bytes");
        parsers[language] = json!({"plugin_id": language, "wasm": wasm, "extensions": extensions, "names_complete": true});
    }
    let manifest = json!({"schema_version": 1, "parsers": parsers, "extension_index": {".sql": "sql"}});
    std::fs::write(fixture.path().join("parser_manifest.json"), manifest.to_string()).expect("test-only manifest");
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), "a.sql", old, new, config, fixture.path().to_str().expect("UTF-8 path"),
    ).expect("native review");
    serde_json::from_str(&raw).expect("valid response")
}

/// The header is longer than the 2048 bytes that a parser is shown when it is chosen by name.
fn with_header(body: &str) -> String {
    format!("{}{body}", "-- A line of the licence of this script.\n".repeat(60))
}

const TRANSACT: &str = "CREATE PROCEDURE dbo.p @id int AS\nBEGIN TRY\n  DECLARE @n int = 1;\n  SELECT a FROM t WITH (NOLOCK) WHERE b = @n;\n\
    END TRY\nBEGIN CATCH\n  THROW;\nEND CATCH\nGO\n";
const ORACLE: &str = "set define off\nPROMPT Installing\nDECLARE\n  n NUMBER := 1;\nBEGIN\n  p(n + 1);\nEND;\n/\n";

#[test]
fn a_sql_file_that_the_sql_parser_cannot_read_goes_to_its_dialect() {
    for (language, body, from, to) in [("tsql", TRANSACT, "b = @n", "b > @n"), ("plsql", ORACLE, "n + 1", "n + 2")] {
        for old in [body.to_owned(), with_header(body)] {
            assert!(old.contains(from));
            let diff = response("{}", &old, &old.replace(from, to))["diff"].clone();
            assert_eq!(diff["language"], language, "{diff}");
            assert_eq!(diff["completeness"], "complete", "{diff}");
            assert_eq!(diff["is_fallback"], false, "{diff}");
            // A file that is new has only one version to go by.
            assert_eq!(response("{}", "", &old)["diff"]["language"], language);
        }
    }
}

#[test]
fn every_other_sql_file_stays_with_the_sql_parser() {
    let postgres = "CREATE TABLE t (a int);\nSELECT a FROM t WHERE b @@ to_tsquery('c');\n";
    // The SQL parser reads this one, whatever a dialect says of it.
    let both = "SELECT a FROM t WHERE b = 1; -- GO\n";
    for old in [postgres, both] {
        let diff = response("{}", old, &old.replace("SELECT a", "SELECT b"))["diff"].clone();
        assert_eq!(diff["language"], "sql", "{diff}");
    }
    // Nobody reads this, and the answer is what it was.
    let broken = "CREATE TABLE (;\n";
    let declined = |config: &str, old: &str, new: &str| {
        let answer = response(config, old, new);
        let code = answer["fallback_code"].as_str().unwrap_or_default();
        assert!(matches!(code, "native_parse_incomplete" | "plugin_parse_error"), "{answer}");
    };
    declined("{}", broken, "CREATE TABLE (;;\n");
    // One version is T-SQL and the other is not: no parser is sure of both.
    declined("{}", broken, TRANSACT);
    // The caller's own choice stands.
    let edited = TRANSACT.replace("b = @n", "b > @n");
    declined(r#"{"language_hint": "sql"}"#, TRANSACT, &edited);
    declined(r#"{"allowed_plugins": ["sql"]}"#, TRANSACT, &edited);
}
