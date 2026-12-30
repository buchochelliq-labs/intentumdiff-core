//! `dialect_parser` over the C ABI: a host that selects by name itself ends up with the parser that
//! the native route takes. Through the real components.
use serde_json::{json, Value};

const TRANSACT: &str = "CREATE PROCEDURE dbo.p @id int AS\nBEGIN TRY\n  DECLARE @n int = 1;\n  SELECT a FROM t WITH (NOLOCK) WHERE b = @n;\n\
    END TRY\nBEGIN CATCH\n  THROW;\nEND CATCH\nGO\n";
const ORACLE: &str = "set define off\nPROMPT Installing\nDECLARE\n  n NUMBER := 1;\nBEGIN\n  p(n + 1);\nEND;\n/\n";
const MODEL: &str = "select a from {{ ref('x') }}\n";
const PLAIN: &str = "select a from b where c = 1;\n";

fn bundle() -> tempfile::TempDir {
    let from = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let dir = tempfile::tempdir().expect("isolated parser staging");
    let mut parsers = json!({});
    for (language, extension) in [("sql", ".sql"), ("tsql", ".tsql"), ("plsql", ".pkb"), ("json", ".json")] {
        let wasm = format!("{language}_parser.wasm");
        std::fs::copy(std::path::Path::new(&from).join(&wasm), dir.path().join(&wasm)).expect("copy exact verified parser bytes");
        parsers[language] = json!({"plugin_id": language, "wasm": wasm, "extensions": [extension], "names_complete": true});
    }
    let manifest = json!({"schema_version": 1, "parsers": parsers, "extension_index": {".sql": "sql"}});
    std::fs::write(dir.path().join("parser_manifest.json"), manifest.to_string()).expect("test-only manifest");
    dir
}

fn call(arguments: Value) -> Value {
    let arguments = arguments.as_array().expect("arguments").clone();
    serde_json::from_str(&crate::c_abi::dispatch("dialect_parser", &arguments)).expect("envelope")
}

fn answer(dir: &std::path::Path, sources: [&str; 2], config: &str, language: &str, plugin_id: &str) -> Value {
    let envelope = call(json!(["a.sql", sources[0], sources[1], config, dir.to_str().unwrap(), language, plugin_id]));
    assert_eq!(envelope["ok"], true, "{envelope}");
    envelope["result"].clone()
}

/// The header is longer than the 2048 bytes that a parser is shown when it is chosen by name.
fn with_header(body: &str) -> String {
    format!("{}{body}", "-- A line of the licence of this script.\n".repeat(60))
}

#[test]
fn a_host_that_selects_by_name_gets_the_parser_of_the_native_route() {
    let bundle = bundle();
    let dir = bundle.path();
    let mut found = std::collections::BTreeSet::new();
    let bodies = [TRANSACT, ORACLE, MODEL, PLAIN, "CREATE TABLE (;\n", "select '{{ a }}' from b;\n", ""];
    for config in ["{}", "", r#"{"language_hint": "sql"}"#, r#"{"plugin_id": "sql"}"#, r#"{"allowed_plugins": ["sql"]}"#,
        r#"{"allowed_plugins": ["sql", "tsql"]}"#, r#"{"max_cst_bytes": 60}"#] {
        let parsed: Value = serde_json::from_str(if config.is_empty() { "{}" } else { config }).unwrap();
        for old in bodies.map(with_header).iter().map(String::as_str).chain(bodies) {
            for new in [old.to_owned(), with_header(PLAIN), with_header(MODEL), String::new()] {
                let native = super::resolve_parser_for_sources("a.sql", old, &new, &parsed, dir.to_str().unwrap()).unwrap().unwrap();
                let chosen = super::parser_by_name("a.sql", old, &new, &parsed, dir.to_str().unwrap()).unwrap().unwrap();
                // A host knows a parser by its id in the list, or by the path of its component.
                for id in [chosen.plugin_id.clone(), chosen.wasm_path.clone()] {
                    let result = answer(dir, [old, &new], config, &chosen.language, &id);
                    assert_eq!(result["language"], native.language, "{config} {old:?} -> {new:?}");
                    if native.wasm_path == chosen.wasm_path {
                        assert_eq!((&result["plugin_id"], &result["wasm_path"]), (&json!(id), &Value::Null));
                    } else {
                        assert_eq!((&result["plugin_id"], &result["wasm_path"]), (&json!(native.plugin_id), &json!(native.wasm_path)));
                    }
                }
                found.insert(native.language);
            }
        }
    }
    assert!(["sql", "tsql", "plsql"].iter().all(|language| found.contains(*language)), "{found:?}");
    let sql = std::fs::read(dir.join("sql_parser.wasm")).unwrap();
    // An older build of the SQL component does not read dbt files.
    let reads_dbt = sql.windows(super::TEMPLATE.len()).any(|window| window == super::TEMPLATE.as_bytes());
    assert_eq!(found.contains(super::TEMPLATE), reads_dbt);
}

#[test]
fn an_answer_that_is_not_the_engines_to_change_stands() {
    let bundle = bundle();
    let dir = bundle.path();
    let text = with_header(TRANSACT);
    let other = tempfile::tempdir().unwrap();
    // Somebody else's parser for SQL, even one with the name of a bundled file.
    let theirs = other.path().join("sql_parser.wasm");
    std::fs::write(&theirs, "").unwrap();
    for id in ["acme-sql", theirs.to_str().unwrap(), "", "tsql", "json"] {
        assert_eq!(answer(dir, [&text, &text], "{}", "sql", id), json!({"language": "sql", "plugin_id": id, "wasm_path": null}));
    }
    // Without a packaged list there is nothing to choose from.
    assert_eq!(answer(other.path(), [&text, &text], "{}", "sql", "sql")["language"], "sql");
    // Another language is answered before anything is read, even the config.
    assert_eq!(answer(dir, [&text, &text], "[", "json", "json"), json!({"language": "json", "plugin_id": "json", "wasm_path": null}));
}

#[test]
fn wrong_arguments_are_errors() {
    let bundle = bundle();
    let dir = bundle.path().to_str().unwrap();
    for arguments in [
        json!(["a.sql", "", "", "{}", dir, "sql"]),
        json!(["a.sql", null, "", "{}", dir, "sql", "sql"]),
        json!(["a.sql", "a", "b", "{", dir, "sql", "sql"]),
        json!(["a.sql", "a", "b", r#"{"plugin_fuel": "much"}"#, dir, "sql", "sql"]),
    ] {
        assert_eq!(call(arguments.clone())["ok"], false, "{arguments}");
    }
}
