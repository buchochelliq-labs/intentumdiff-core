//! Conservative source evidence when a semantic interpretation is unavailable.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
pub(crate) const MAX_SOURCE: usize = 4 * 1024 * 1024;
/// `metadata.review_status` of a file whose syntax could not be read: its text comparison is
/// served, but nothing in it was reviewed. A host must show it as such.
pub(crate) const NOT_REVIEWED: &str = "not_reviewed";

/// Why core marked this file as not reviewed, in the parser's words where it gave any.
pub(crate) fn not_reviewed_reason(diff: &Value) -> Option<&str> {
    if diff["metadata"]["review_status"] != NOT_REVIEWED { return None; }
    diff["metadata"]["plugin_error"].as_str().or_else(|| diff["parse_errors"][0].as_str())
}

pub(crate) fn parse_errors_present_impl(source: &str, tree: &str, language: &str) -> Result<String, String> {
    crate::check_byte_limit("source", source, MAX_SOURCE)?;
    crate::check_byte_limit("tree", tree, 16 * 1024 * 1024)?;
    if language.eq_ignore_ascii_case("python") && crate::parse_python_tree(source)?.root_node().has_error() {
        return Ok("true".into());
    }
    let root: Value = serde_json::from_str(tree).map_err(|e| format!("tree: {e}"))?;
    let mut pending = vec![&root];
    while let Some(node) = pending.pop() {
        if node.get("type").or_else(|| node.get("node_type")).and_then(Value::as_str) == Some("ERROR")
            || node.get("is_error").and_then(Value::as_bool) == Some(true)
            || node.get("is_missing").and_then(Value::as_bool) == Some(true) {
            return Ok("true".into());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) { pending.extend(children); }
    }
    Ok("false".into())
}

/// Where the parser that core itself holds could not read *source*, for the language it reads. The
/// tree that is made of it does not keep every one of these places.
pub(crate) fn native_error_spans(source: &str, language: &str) -> Vec<(usize, usize)> {
    fn walk(node: tree_sitter::Node<'_>, source: &str, out: &mut Vec<(usize, usize)>) {
        let blank = |start: usize, end: usize| source.get(start..end).is_none_or(|text| text.trim().is_empty());
        let mut cursor = node.walk();
        if !(node.is_error() || node.is_missing()) {
            for child in node.children(&mut cursor).filter(|child| child.has_error()) { walk(child, source, out); }
            return;
        }
        // As in the tree: a construct that was read whole inside the error is not part of it.
        fn read_inside<'t>(error: tree_sitter::Node<'t>, out: &mut Vec<tree_sitter::Node<'t>>) {
            let mut cursor = error.walk();
            for child in error.named_children(&mut cursor) {
                let lines = child.end_position().row + 1 - child.start_position().row;
                if child.is_error() {
                    read_inside(child, out);
                } else if child.named_child_count() > 0 && lines as u64 >= crate::partial_review::WHOLE_LINES {
                    out.push(child);
                }
            }
        }
        let mut read = Vec::new();
        read_inside(node, &mut read);
        let mut at = node.start_byte();
        for child in read {
            if !blank(at, child.start_byte()) { out.push((at, child.start_byte())); }
            walk(child, source, out);
            at = child.end_byte();
        }
        if node.is_missing() || !blank(at, node.end_byte()) { out.push((at, node.end_byte())); }
    }
    let mut out = Vec::new();
    if language.eq_ignore_ascii_case("python") {
        if let Ok(tree) = crate::parse_python_tree(source) { walk(tree.root_node(), source, &mut out); }
    }
    out
}

fn point(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset];
    (prefix.bytes().filter(|b| *b == b'\n').count(), prefix.rfind('\n').map_or(offset, |i| offset-i-1))
}
fn node(source: &str, start: usize, end: usize, id: &str) -> Value {
    let (start_line, start_col) = point(source, start);
    let (end_line, end_col) = point(source, end);
    json!({"id": id, "node_type": "unparsed_source", "label": source[start..end].chars().take(160).collect::<String>(),
        "position": {"start_line":start_line,"start_col":start_col,"end_line":end_line,"end_col":end_col},
        "structural_hash":hex::encode(Sha256::digest(source[start..end].as_bytes())),"children":[]})
}

pub(crate) fn source_fallback_diff_impl(old: &str, new: &str, old_filename: &str, new_filename: &str, language: &str, reason: &str) -> Result<Value, String> {
    crate::check_byte_limit("old source", old, MAX_SOURCE)?;
    crate::check_byte_limit("new source", new, MAX_SOURCE)?;
    let prefix: usize = old.chars().zip(new.chars()).take_while(|(a,b)| a==b).map(|(c,_)| c.len_utf8()).sum();
    let suffix: usize = old[prefix..].chars().rev().zip(new[prefix..].chars().rev()).take_while(|(a,b)| a==b).map(|(c,_)| c.len_utf8()).sum();
    let (old_end, new_end) = (old.len()-suffix, new.len()-suffix);
    let changed = old != new;
    let mut changes = vec![];
    if changed {
        let kind = if old_end == prefix { "ADDITION" } else if new_end == prefix { "DELETION" } else { "MODIFICATION" };
        changes.push(json!({"change_type":kind,
            "old_node":if old_end>prefix {node(old,prefix,old_end,"source.old")} else {Value::Null},
            "new_node":if new_end>prefix {node(new,prefix,new_end,"source.new")} else {Value::Null},
            "description":"Source changed; semantic equivalence is unknown (source fallback)","confidence":0.5}));
    }
    let mut diff = crate::semantic_diff_payload(old_filename,new_filename,changes,changed,crate::COMPLETE,json!({"engine":"rust_source_fallback_v1", "certification":"rust_source_fallback_v1", "trust_tier":"first_party_core_builder", "python_parser_backend":"source_comparison", "wasm_boundary":"not_applicable"}));
    diff["language"] = json!(language);
    diff["is_fallback"] = json!(true);
    crate::content_class::attach(&mut diff);
    diff["metadata"]["rust_core"]["supported_language"] = json!(language);
    diff["metadata"]["engine_owner"] = json!("rust");
    diff["metadata"]["semantic_contract"] = json!("rust_source_fallback_v1");
    diff["metadata"]["fallback_reason"] = json!(reason);
    diff["metadata"]["source_ranges"] = json!({"old_start_byte":prefix,"old_end_byte":old_end,"new_start_byte":prefix,"new_end_byte":new_end});
    diff["metadata"]["preview_limit_chars"] = json!(160);
    if reason == "parse_errors" { diff["parse_errors"] = json!(["Incomplete or invalid syntax; source changes preserved without a semantic interpretation"]); }
    // core #314: the parser component returned its in-band error for a side (`Empty semantic
    // tree`, `Unclosed script or style block`, ...). Same evidence as a parse error.
    if reason == "plugin_parse_error" { diff["parse_errors"] = json!(["The parser could not read this input (incomplete or invalid syntax); source changes preserved without a semantic interpretation"]); }
    if matches!(reason, "parse_errors" | "plugin_parse_error") { diff["metadata"]["review_status"] = json!(NOT_REVIEWED); }
    if changed { diff["change_groups"] = json!([{"kind":"MEANINGFUL_CHANGE","raw_change_indices":[0],"confidence":0.5,"rule_id":"source.incomplete_review","metadata":{"semantic_equivalence":"unknown"}}]); }
    crate::completeness::attach(&mut diff, Some((old, new)));
    Ok(diff)
}

/// Core #314: the review of a pair where a parser component could not read one `side` (`old` or
/// `new`) and returned its in-band error `message`. Core decides, not the binding: with
/// `fallback_to_token_diff` (the default) the result is `{"diff": <source fallback>}`, typed
/// `fallback_reason = "plugin_parse_error"` with the parser's message, so a file mid-edit keeps its
/// edit instead of failing the review. With the fallback disabled it is the typed decline
/// `{"declined": true, "fallback_code": "plugin_parse_error", "reason": ...}`, which a binding
/// surfaces as the parser error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plugin_parse_error_review_impl(
    old: &str, new: &str, old_filename: &str, new_filename: &str, language: &str,
    side: &str, message: &str, config_json: &str,
) -> Result<Value, String> {
    if !matches!(side, "old" | "new") {
        return Err(format!("side must be \"old\" or \"new\", got {side:?}"));
    }
    let config = crate::RustCoreConfig::from_json(config_json)?;
    let reason = format!("{}{side}): {message}", crate::live_server::PLUGIN_ERROR_PREFIX);
    if !config.fallback_to_token_diff {
        return Ok(json!({"declined": true, "fallback_code": "plugin_parse_error", "reason": reason}));
    }
    Ok(json!({"diff": plugin_parse_error_diff(old, new, old_filename, new_filename, language, side, message)?}))
}

/// The text comparison of a pair whose `side` the parser component refused with `message`.
pub(crate) fn plugin_parse_error_diff(old: &str, new: &str, old_filename: &str, new_filename: &str,
    language: &str, side: &str, message: &str) -> Result<Value, String> {
    let mut diff = source_fallback_diff_impl(old, new, old_filename, new_filename, language, "plugin_parse_error")?;
    diff["metadata"]["plugin_error"] = json!(message);
    diff["metadata"]["plugin_error_side"] = json!(side);
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_python_commit_preserves_unknown_source_evidence() {
        for new in ["def g(", "def f("] {
            let request = json!({"schema_version":1,"mode":"commit_json",
                "old_ref":"HEAD","new_ref":"","python_parser_backend":"native",
                "config":{},"parallel":false,"files":[{"old_source":"def f(","new_source":new,
                "old_filename":"edit.py","new_filename":"edit.py","language":"python",
                "parser_plugin_id":"python","parser_wasm_path":""}]});
            let (control, payload) = crate::diff_batch_commit_json_impl(&request.to_string()).unwrap();
            assert_eq!(control["status"], crate::COMPLETE);
            let commit: Value = serde_json::from_slice(&payload.unwrap()).unwrap();
            let diff = &commit["file_diffs"][0];
            assert_eq!(diff["is_fallback"], true);
            assert_eq!(diff["is_style_only"], false);
            assert_eq!(diff["metadata"]["rust_core"]["status"], crate::COMPLETE);
            assert_eq!(diff["metadata"]["semantic_contract"], "rust_source_fallback_v1");
            assert!(!diff["parse_errors"].as_array().unwrap().is_empty());
            assert_eq!(diff["changes"].as_array().unwrap().len(), usize::from(new != "def f("));
            if new != "def f(" {
                assert_eq!(diff["changes"][0]["old_node"]["label"], "f");
                assert_eq!(diff["changes"][0]["new_node"]["label"], "g");
                assert_eq!(diff["changes"][0]["new_node"]["position"]["start_col"], 4);
                assert_eq!(diff["change_groups"][0]["metadata"]["semantic_equivalence"], "unknown");
            }
        }
    }

    #[test]
    fn source_fallback_certification_remains_fail_closed() {
        for (old, new) in [("", "def f("), ("def f(", "")] {
            let diff = source_fallback_diff_impl(old, new, "edit.py", "edit.py", "python", "parse_errors").unwrap();
            crate::validate_certified_semantic_diff(&diff).unwrap();
        }
        let diff = source_fallback_diff_impl("def f(", "def g(", "edit.py", "edit.py", "python", "parse_errors").unwrap();
        crate::validate_certified_semantic_diff(&diff).unwrap();
        for (pointer, value) in [
            ("/metadata/rust_core/status", json!("COMPLETE")),
            ("/metadata/rust_core/details/certification", json!("unknown")),
            ("/metadata/rust_core/details/certification", json!(crate::PYTHON_NATIVE_V4KB_CERTIFICATION)),
            ("/metadata/rust_core/details/certification", Value::Null),
            ("/metadata/fallback_reason", json!("")),
            ("/changes/0/new_node", Value::Null),
            ("/metadata/rust_core/details/trust_tier", json!("untrusted")),
            ("/metadata/semantic_contract", json!("unknown")),
            ("/is_fallback", json!(false)),
            ("/is_style_only", json!(true)),
            ("/metadata/source_ranges/new_end_byte", json!(0)),
            ("/metadata/source_ranges/new_end_byte", json!(4)),
            ("/metadata/source_ranges/new_start_byte", json!(3)),
            ("/change_groups/0/kind", json!("REFACTORING")),
            ("/change_groups/0/kind", json!("STYLE_ONLY")),
            ("/change_groups/0/rule_id", json!("unknown")),
            ("/parse_errors", json!([])),
            ("/change_groups/0/metadata/semantic_equivalence", json!("equivalent")),
            ("/changes/0/new_node/position/end_col", json!(0)),
            ("/changes/0/new_node/position", Value::Null),
            ("/changes/0/new_node/node_type", json!("function_definition")),
            ("/changes/0/change_type", json!("REFACTORING")),
        ] {
            let mut invalid = diff.clone();
            *invalid.pointer_mut(pointer).unwrap() = value;
            assert!(crate::validate_certified_semantic_diff(&invalid).is_err(), "accepted {pointer}: {invalid}");
        }
        let mut unchanged = source_fallback_diff_impl("def f(", "def f(", "edit.py", "edit.py", "python", "parse_errors").unwrap();
        crate::validate_certified_semantic_diff(&unchanged).unwrap();
        unchanged["change_groups"] = diff["change_groups"].clone();
        assert!(crate::validate_certified_semantic_diff(&unchanged).is_err());
    }
}
