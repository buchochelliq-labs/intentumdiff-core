//! dbt models and macros, through the real SQL component. The sources are our own.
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

fn review(old: &str, new: &str) -> Value {
    response("{}", old, new)["diff"].clone()
}

/// Whether the SQL component staged for the tests reads dbt files. The registry decides which
/// build that is, and an older one has only `sql`.
fn reads_dbt() -> bool {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let bytes = std::fs::read(std::path::Path::new(&dir).join("sql_parser.wasm")).expect("SQL component");
    bytes.windows(7).any(|window| window == b"dbt-sql")
}

const MODEL: &str = "{{ config(materialized='incremental', unique_key='id') }}

with totals as (
    select
        order_id,
        {% for method in ['card', 'cash'] -%}
        sum(case when method = '{{ method }}' then amount else 0 end) as {{ method }}_amount,
        {% endfor %}
        max(paid_at) as paid_at
    from {{ source('shop', 'payments') }}
    group by 1
)

select o.id, t.card_amount
from {{ ref('stg_orders') }} as o
left join totals as t on o.id = t.order_id
where o.status <> 'returned'
{% if is_incremental() %}
  and o.updated_at > (select max(updated_at) from {{ this }})
{% endif %}
";

const MACRO: &str = "{% macro cents_to_dollars(column_name, scale=2) -%}
    round({{ column_name }} / 100, {{ scale }})
{%- endmacro %}
";

/// Each of these edits is a change, and the review names what was edited.
#[test]
fn edits_of_a_model_and_a_macro_are_reported() {
    for (source, from, to, says) in [
        (MODEL, "ref('stg_orders')", "ref('stg_customers')", "Change 'stg_orders' to 'stg_customers' in ref()"),
        (MODEL, "'payments'", "'refunds'", "refunds"),
        (MODEL, "'shop'", "'store'", "store"),
        (MODEL, "materialized='incremental'", "materialized='table'", "Change materialized from 'incremental' to 'table' in config()"),
        (MODEL, "['card', 'cash']", "['card', 'coupon']", "coupon"),
        (MODEL, "o.updated_at >", "o.updated_at >=", ">="),
        (MODEL, "{% if is_incremental() %}", "{% if not is_incremental() %}", "not"),
        (MODEL, "{% if is_incremental() %}", "{%- if is_incremental() %}", "{%-"),
        (MODEL, "{{ method }}_amount", "{{ method }}_total", "_total"),
        (MODEL, "else 0", "else 1", "1"),
        (MODEL, "left join", "join", "JOIN"),
        (MODEL, "max(paid_at)", "min(paid_at)", "MIN"),
        (MACRO, "scale=2", "scale=3", "3"),
        (MACRO, "column_name, scale=2", "column_name, scale=2, extra=none", "extra"),
        (MACRO, "/ 100", "/ 10", "10"),
    ] {
        assert!(source.contains(from), "{from}");
        let new = source.replacen(from, to, 1);
        if !reads_dbt() {
            // The review says that it cannot read the file, and not that nothing changed.
            assert_ne!(review(source, &new)["completeness"], "equivalent");
            continue;
        }
        let diff = review(source, &new);
        assert_eq!((&diff["language"], &diff["completeness"]), (&json!("dbt-sql"), &json!("complete")), "{from} -> {to}\n{diff}");
        let said: Vec<&str> = diff["changes"].as_array().unwrap().iter().filter_map(|change| change["description"].as_str()).collect();
        assert!(said.iter().any(|text| text.contains(says)), "{from} -> {to}: {said:?}");
        assert!(said.len() <= 2, "{from} -> {to}: {said:?}");
    }
}

#[test]
fn formatting_of_a_model_is_equivalent() {
    for (from, to) in [
        ("\n", "\r\n"),
        ("    ", "  "),
        ("{{ ref('stg_orders') }}", "{{ref(\"stg_orders\")}}"),
        ("with totals", "-- don't ask\n{# nor here #}\nwith totals"),
        ("select ", "SELECT "),
        ("sum(", "SUM("),
        ("<>", "!="),
        ("left join", "left outer join"),
        ("group by 1\n)", "group by 1)"),
    ] {
        assert!(MODEL.contains(from), "{from}");
        if reads_dbt() {
            let diff = review(MODEL, &MODEL.replace(from, to));
            assert_eq!((&diff["language"], &diff["completeness"]), (&json!("dbt-sql"), &json!("equivalent")), "{from:?} -> {to:?}\n{diff}");
        }
    }
}

#[test]
fn the_whole_text_of_both_versions_says_whether_a_file_is_for_dbt() {
    let header = "-- A line of the licence of this script.\n".repeat(60);
    let plain = format!("{header}select a from b where c = 1\n");
    let model = plain.replace("from b", "from {{ ref('b') }}");
    let reads = if reads_dbt() { "dbt-sql" } else { "sql" };
    // The first tag stands after the start that the parser is chosen by, and in one version only.
    for (old, new) in [(&plain, &model), (&model, &plain), (&String::new(), &model), (&model, &String::new())] {
        let diff = review(old, new);
        assert!(diff.is_null() && reads == "sql" || diff["language"] == reads, "{diff}");
        assert_ne!(diff["completeness"], "equivalent");
    }
    // dbt runs what stands in a comment.
    let depends = "-- depends_on: {{ ref('a') }}\nselect 1 as b\n";
    if reads_dbt() {
        assert_eq!(review(depends, &depends.replace("'a'", "'c'"))["completeness"], "complete");
        assert_eq!(review(depends, &depends.replace("depends_on", "needs"))["completeness"], "equivalent");
    }
}

#[test]
fn sql_without_tags_in_its_code_stays_with_the_sql_parser() {
    for old in ["select a from b where c = 1;\n", "select '{{1,2},{3,4}}' as a;\n", "-- {{ later }}\nselect a from b;\n"] {
        let diff = review(old, &old.replace(" a", " z"));
        assert_eq!((&diff["language"], &diff["completeness"]), (&json!("sql"), &json!("complete")), "{old}\n{diff}");
    }
    // The caller's own choice stands.
    let edited = MODEL.replace("'returned'", "'lost'");
    assert_ne!(response(r#"{"language_hint": "sql"}"#, MODEL, &edited)["diff"]["language"], "dbt-sql");
    if reads_dbt() {
        for config in [r#"{"language_hint": "dbt-sql"}"#, r#"{"plugin_id": "sql"}"#] {
            let diff = response(config, MODEL, &edited)["diff"].clone();
            assert_eq!((&diff["language"], &diff["completeness"]), (&json!("dbt-sql"), &json!("complete")), "{config}\n{diff}");
        }
    }
}

#[test]
fn a_model_that_cannot_be_read_is_never_equivalent() {
    let broken = "select a from {{ ref('b') }}\n{% if c %}\nwhere d\n";
    for new in [broken.replace("'b'", "'e'"), broken.replace("where d", "where  d"), format!("{broken}\n")] {
        if !reads_dbt() && !new.contains("'e'") {
            continue; // The SQL parser takes this one for SQL, and its layout says nothing.
        }
        let answer = response("{}", broken, &new);
        assert_ne!(answer["diff"]["completeness"], "equivalent", "{answer}");
    }
}

/// The parser gives every word a node, so what lies between two nodes says nothing more. This needs
/// no component.
#[test]
fn the_letter_case_of_a_keyword_is_no_second_change() {
    let tree = |value: &str| {
        let at = |start: u32, end: u32| json!({"start_line": 0, "start_col": start, "end_line": 0, "end_col": end});
        json!({"id": "0", "node_type": "program", "label": "program", "structural_hash": format!("p{value}"), "position": at(0, 8), "children": [
            {"id": "0.0", "node_type": "select", "label": "SELECT", "structural_hash": format!("s{value}"), "position": at(0, 8), "children": [
                {"id": "0.0.0", "node_type": "literal", "label": value, "structural_hash": format!("l{value}"), "position": at(7, 8), "children": []}
            ]}
        ]}).to_string()
    };
    let review = |a: &str, b: &str, old: &str, new: &str| -> Value {
        serde_json::from_str(&crate::finalize_review_impl(&tree(a), &tree(b), old, new, "dbt-sql", "{}").expect("review")).expect("JSON")
    };
    let edited = review("1", "2", "select 1", "SELECT 2");
    assert_eq!(edited["changes"].as_array().map(Vec::len), Some(1), "{edited}");
    let same = review("1", "1", "select 1", "SELECT 1");
    assert_eq!((same["changes"].as_array().map(Vec::len), &same["is_style_only"]), (Some(0), &json!(true)), "{same}");
}
