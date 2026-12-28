use intentumdiff_rust_core::api::{review_text, ReviewError};

#[test]
fn typed_review_keeps_move_evidence() -> Result<(), ReviewError> {
    let result = review_text(
        "# A\none\n# B\ntwo\n",
        "# B\ntwo\n# A\none\n",
        "a.md",
        "a.md",
    )?;
    assert!(result.has_semantic_changes);
    assert!(!result.is_style_only);
    assert_eq!(result.changes.len(), 1);
    assert_eq!(result.changes[0].change_type, "MOVE");
    assert_eq!(result.changes[0].old_node.as_ref().unwrap().label, "# B");
    assert!(result
        .change_groups
        .iter()
        .all(|g| g.kind != "IGNORED_STYLE"));
    Ok(())
}

#[test]
fn source_review_reports_missing_parser_as_unsupported() {
    use intentumdiff_rust_core::api::{review_sources, ReviewOptions};
    let root = tempfile::tempdir().unwrap();
    let error = review_sources(root.path(), root.path(), "a.ts", "const x = 1;", "const x = 2;", &ReviewOptions::default()).unwrap_err();
    assert!(matches!(error, ReviewError::Unsupported(ref reason) if reason.contains("no bundled parser")), "{error}");
}

#[test]
fn source_review_preserves_manifest_engine_error() {
    use intentumdiff_rust_core::api::{review_sources, ReviewOptions};
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("parser_manifest.json"), "{").unwrap();
    let error = review_sources(root.path(), root.path(), "a.py", "x = 1", "x = 2", &ReviewOptions::default()).unwrap_err();
    assert!(matches!(error, ReviewError::Engine(ref reason) if reason.contains("invalid parser manifest")), "{error}");
}

#[cfg(feature = "tier-c-wasm")]
#[test]
fn source_review_with_options_keeps_literal_edit() -> Result<(), ReviewError> {
    use intentumdiff_rust_core::api::{review_sources, ReviewOptions};
    let root = tempfile::tempdir().unwrap();
    let staged = std::path::PathBuf::from(std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("provision parser components"));
    // CI stages raw components, not a distributable parser inventory. Build the
    // inventory explicitly so this test exercises real component discovery.
    let parsers = tempfile::tempdir().unwrap();
    std::fs::copy(staged.join("python_parser.wasm"), parsers.path().join("python_parser.wasm")).unwrap();
    std::fs::write(parsers.path().join("parser_manifest.json"), serde_json::json!({
        "parsers": {"python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]}},
        "extension_index": {".py": "python"}
    }).to_string()).unwrap();
    let options = ReviewOptions { detect_refactorings: Some(true), guardrails_enabled: Some(false), ..Default::default() };
    let review = review_sources(root.path(), parsers.path(), "a.py", "def total(x):\n    return x + 1\n", "def total(x):\n    return x + 2\n", &options)?;
    assert!(review.has_semantic_changes);
    assert!(!review.is_style_only);
    assert_eq!(review.changes.len(), 1);
    let change = &review.changes[0];
    assert_eq!(change.change_type, "MODIFICATION");
    assert_eq!(change.old_node.as_ref().unwrap().label, "1");
    assert_eq!(change.new_node.as_ref().unwrap().label, "2");
    Ok(())
}

/// core #182: a `workflow.yml` with no language given was read as Python.
#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm (set INTENTUMDIFF_TEST_WASM_DIR or enable tier-c-wasm)")]
fn a_workflow_file_is_read_as_yaml_without_a_hint() {
    use intentumdiff_rust_core::api::{review_sources, ReviewOptions};
    let staged = std::path::PathBuf::from(std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("provision parser components"));
    let root = tempfile::tempdir().unwrap();
    let parsers = tempfile::tempdir().unwrap();
    for wasm in ["python_parser.wasm", "yaml_parser.wasm"] {
        std::fs::copy(staged.join(wasm), parsers.path().join(wasm)).unwrap();
    }
    std::fs::write(parsers.path().join("parser_manifest.json"), serde_json::json!({
        "parsers": {
            "python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]},
            "yaml": {"plugin_id": "yaml", "wasm": "yaml_parser.wasm", "extensions": [".yml", ".yaml"]},
        },
        "extension_index": {".py": "python", ".yml": "yaml", ".yaml": "yaml"}
    }).to_string()).unwrap();
    let source = |retries: u8| format!("name: nightly\nparameters:\n  - name: day\n    default: \"1\"\ntasks:\n  - task_key: load\n    max_retries: {retries}\n");
    let review = review_sources(root.path(), parsers.path(), "workflow.yml", &source(1), &source(2), &ReviewOptions::default()).unwrap();
    assert_eq!(review.language, "yaml");
    assert_eq!(review.changes.len(), 1);
    assert_eq!(review.changes[0].change_type, "MODIFICATION");
    assert_eq!(review.changes[0].new_node.as_ref().unwrap().label, "2");
}

#[test]
fn source_review_rejects_unsupported_refactoring_override() {
    use intentumdiff_rust_core::api::{review_sources, ReviewOptions};
    let root = tempfile::tempdir().unwrap();
    let options = ReviewOptions {
        detect_refactorings: Some(false),
        ..Default::default()
    };
    // Invalid configuration must be reported even before parser discovery.
    let error = review_sources(
        root.path(), root.path(), "a.py", "x = 1", "x = 2", &options,
    ).unwrap_err();
    assert!(
        matches!(error, ReviewError::Engine(ref reason)
            if reason.contains("detect_refactorings") && reason.contains("unsupported")),
        "{error}"
    );
}

#[test]
fn fuel_budget_is_the_engine_policy_with_unlimited_as_none() {
    use intentumdiff_rust_core::api::fuel_budget;
    assert_eq!(fuel_budget("{}", 1_000).unwrap(), Some(40_000_000));
    assert_eq!(fuel_budget(r#"{"plugin_fuel":-1}"#, 1_000).unwrap(), None);
    assert!(fuel_budget(r#"{"plugin_fuel":true}"#, 0).is_err());
}
