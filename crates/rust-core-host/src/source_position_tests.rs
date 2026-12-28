//! Where a change is, and what it is, through the real parsers.
use crate::*;
use serde_json::Value;

fn review(language: &str, component: &str, file: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None).expect("wasm diff")
}

/// #159: a reviewer is sent to the line of the change, not to the top of the file.
#[test]
fn an_added_or_changed_item_has_its_own_source_lines() {
    let adf = r#"{
  "name": "CopyPipeline",
  "properties": {
    "activities": [
      {"name": "CopyData", "type": "Copy"}@
    ]
  }
}
"#;
    let job = "name: etl\ntasks:\n  - task_key: ingest\n    notebook_task:\n      notebook_path: /a\n@";
    for (language, component, file, template, old, new, needle) in [
        ("adf", "adf", "pipeline.json", adf, "", ",\n      {\"name\": \"LogSuccess\", \"type\": \"WebActivity\"}", "LogSuccess"),
        ("databricks-workflow", "databricks", "job.yml", job, "", "  - task_key: publish\n    notebook_task:\n      notebook_path: /b\n", "publish"),
        ("css", "css", "a.css", ".a {\n  margin: 0;\n  color: @;\n}\n", "red", "blue", "blue"),
        ("scss", "scss", "a.scss", ".a {\n  .b {\n    color: @;\n  }\n}\n", "red", "blue", "blue"),
        ("mdx", "mdx", "a.mdx", "# Title\n\nFirst.\n\n<Note kind=\"@\" />\n", "a", "b", "kind=\"b\""),
    ] {
        let after = template.replace('@', new);
        let diff = review(language, component, file, &template.replace('@', old), &after);
        let wanted = after.lines().position(|line| line.contains(needle)).unwrap() as u64;
        let changes = diff["changes"].as_array().unwrap();
        assert!(!changes.is_empty(), "{language}: {diff}");
        let covers = changes.iter().any(|change| {
            let at = &change["new_node"]["position"];
            let (start, end) = (at["start_line"].as_u64().unwrap_or(0), at["end_line"].as_u64().unwrap_or(0));
            // The change itself, not the whole file around it.
            start > 0 && (start..=end).contains(&wanted)
        });
        assert!(covers, "{language}: no change is at line {wanted}: {diff}");
    }
}

/// #328: part of a word before a non-ASCII letter was read as an identifier of its own.
#[test]
fn an_abap_text_with_a_non_ascii_letter_is_one_edit() {
    let (old, new) = ("REPORT zprobe.\nWRITE `café`.\n", "REPORT zprobe.\nWRITE `cafe雪`.\n");
    let diff = review("abap", "abap", "probe.abap", old, new);
    let changes = diff["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{diff}");
    assert_eq!(changes[0]["change_type"], "MODIFICATION");
    assert!(changes[0]["refactoring_kind"].is_null(), "{diff}");
    assert!(changes[0]["old_node"]["label"].as_str().unwrap().contains("`café`"), "{diff}");
    assert!(changes[0]["new_node"]["label"].as_str().unwrap().contains("`cafe雪`"), "{diff}");
    let groups = diff["change_groups"].as_array().unwrap();
    assert!(groups.iter().all(|group| group["kind"] != "RENAME_VARIABLE"), "{diff}");
    assert_eq!(groups.iter().filter(|group| group["kind"] == "MEANINGFUL_CHANGE").count(), 1, "{diff}");
    for word in ["\"CAF\"", "\"CAFE\""] {
        assert!(!diff.to_string().contains(word), "{word}: {diff}");
    }
    assert_eq!(review("abap", "abap", "probe.abap", old, old)["changes"], serde_json::json!([]));
}
