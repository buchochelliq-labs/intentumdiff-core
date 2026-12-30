//! Complete routed review semantics for native callers and language bindings.
use serde_json::{json, Value};

/// Reconcile finalized tree changes into the complete public review DTO.
/// Hosts supply source, trees, filenames and optional schema/compile metadata.
pub fn complete(request: &Value) -> Result<Value, String> {
    let text = |key: &str| request.get(key).and_then(Value::as_str).ok_or_else(|| format!("missing {key}"));
    let language = text("language")?;
    let old_source = text("old_source")?;
    let new_source = text("new_source")?;
    let old_filename = text("old_filename")?;
    let new_filename = text("new_filename")?;
    // The parts that the parser could not read are left out here, and compared as text at the end.
    let sides = crate::partial_review::prepare(&request["old_tree"], &request["new_tree"], old_source, new_source, language);
    let (raw_old, raw_new) = (old_source, new_source);
    let readable;
    let (request, old_source, new_source) = match &sides {
        Some((old, new)) => {
            readable = {
                let mut request = request.clone();
                request["old_tree"] = old.tree.clone();
                request["new_tree"] = new.tree.clone();
                request
            };
            (&readable, old.source.as_str(), new.source.as_str())
        }
        None => (request, old_source, new_source),
    };
    let fin = request.get("finalized").filter(|v| v.is_object()).ok_or("missing finalized review")?;
    let mut diff = if language.eq_ignore_ascii_case("generic") {
        crate::native_generic_text_diff(language, old_source, new_source, old_filename, new_filename)?
    } else {
        let mut changes = fin.get("changes").and_then(Value::as_array).cloned().ok_or("finalized changes must be an array")?;
        let mut groups = fin.get("change_groups").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut ignored = fin.get("ignored_style_changes").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut style = fin.get("is_style_only").and_then(Value::as_bool).unwrap_or(false);
        let mut suppression_trace = fin.get("suppression_trace").cloned().unwrap_or(Value::Null);
        // Rule id of a proof that the sources are equivalent although not style-only (#252).
        let mut proof = fin.get("equivalence_proof").filter(|p| p.is_string()).cloned();
        let kinds = |changes: &[Value]| -> Vec<Value> {
            let mut counts: std::collections::BTreeMap<(String, String), u64> = Default::default();
            for change in changes {
                let node = if change["new_node"].is_object() { &change["new_node"] } else { &change["old_node"] };
                *counts.entry((change["change_type"].as_str().unwrap_or("").to_owned(),
                    node["node_type"].as_str().unwrap_or("").to_owned())).or_default() += 1;
            }
            counts.into_iter().map(|((change_type, node_type), count)|
                json!({"change_type":change_type,"node_type":node_type,"count":count})).collect()
        };
        if !changes.is_empty() {
            let inv = crate::invariance_groups::rust_apply_invariances_value(&json!({
                "changes":changes,"old_tree":request["old_tree"],"new_tree":request["new_tree"],
                "old_source":old_source,"new_source":new_source,"language":language
            }))?;
            let kept = inv["changes"].as_array().ok_or("invalid invariance changes")?.clone();
            // Existing indices refer to the pre-invariance list. Remap retained groups;
            // discard groups whose evidence was removed by equivalence.
            if kept != changes {
                let mut matched = vec![false; kept.len()];
                let mapping: Vec<Option<usize>> = changes.iter().map(|change| {
                    let found = kept.iter().enumerate().position(|(i, candidate)| !matched[i] && candidate == change);
                    if let Some(i) = found { matched[i] = true; }
                    found
                }).collect();
                groups.retain_mut(|group| {
                    if group["metadata"]["index_space"].as_str().is_some_and(|s| s != "final_changes") {
                        return true;
                    }
                    let Some(indices) = group.get("raw_change_indices").and_then(Value::as_array) else { return true; };
                    if indices.is_empty() { return true; }
                    let mapped: Vec<usize> = indices.iter().filter_map(|index| index.as_u64()
                        .and_then(|i| mapping.get(i as usize).copied().flatten())).collect();
                    if mapped.is_empty() { return false; }
                    if mapped.len() != indices.len() {
                        // Ordinary evidence survives partially; a relationship classification
                        // cannot retain its claim after part of its premise was removed.
                        if group["kind"] != "MEANINGFUL_CHANGE" { return false; }
                        for (field, side, attr) in [("old_labels", "old_node", "label"),
                            ("new_labels", "new_node", "label"), ("old_node_ids", "old_node", "id"),
                            ("new_node_ids", "new_node", "id")] {
                            let mut values: Vec<String> = Vec::new();
                            if attr == "label" {
                                let key = if side == "old_node" { "old_entity_label" } else { "new_entity_label" };
                                if let Some(label) = group["metadata"][key].as_str() { values.push(label.to_owned()); }
                            }
                            for value in mapped.iter().filter_map(|i| kept[*i][side][attr].as_str()) {
                                if !values.iter().any(|v| v == value) { values.push(value.to_owned()); }
                            }
                            group[field] = json!(values);
                        }
                    }
                    group["raw_change_indices"] = json!(mapped);
                    true
                });
                // An invariance that proved value equivalence names its rule instead of
                // claiming style-only (e.g. a number respelling, `9` -> `9.0`).
                let inv_proof = inv.get("equivalence_proof").filter(|p| p.is_string()).cloned();
                if kept.is_empty() && old_source != new_source {
                    match inv_proof {
                        Some(rule) => proof = Some(rule),
                        None => style = true,
                    }
                }
                if kept.is_empty() {
                    // Record the pass for an incomplete report (the invariances removed every change).
                    let mut passes = suppression_trace.as_array().cloned().unwrap_or_default();
                    passes.push(json!({"pass":"routed_review:invariances","removed":kinds(&changes),"added":[]}));
                    suppression_trace = json!(passes);
                }
            }
            changes = kept;
            groups.extend(inv["change_groups"].as_array().cloned().unwrap_or_default());
            let mut specific = inv["ignored_style_changes"].as_array().cloned().unwrap_or_default();
            specific.extend(ignored);
            ignored = specific;
        }
        if changes.is_empty() && !style && proof.is_none() {
            let old_tree = serde_json::from_value(request["old_tree"].clone()).map_err(|e| format!("old tree: {e}"))?;
            let new_tree = serde_json::from_value(request["new_tree"].clone()).map_err(|e| format!("new tree: {e}"))?;
            style = old_source == new_source || crate::opaque_payload::trees_equivalent(
                &old_tree, &new_tree, Some((old_source, new_source, language)));
            if !style {
                proof = crate::invariance_groups::literal_respelling_proof(&old_tree, &new_tree, old_source, new_source, language)
                    .map(|rule| json!(rule));
            }
        }
        // A Python literal written another way is style only, with the same evidence on every route.
        if language == "python" && changes.is_empty() {
            if let Some(rule) = proof.as_ref().and_then(Value::as_str).filter(|rule|
                [crate::literal_values::VALUE_RESPELLING_RULE, crate::invariance_groups::STRING_QUOTE_RESPELLING_RULE].contains(rule)) {
                style = true;
                groups.retain(|group| group["rule_id"] != rule);
            }
        }
        // Suppression alone is not proof of equivalence. Never fabricate style evidence
        // for different source trees merely because no changes survived refinement.
        if changes.is_empty() && style && old_source != new_source && ignored.is_empty() {
            let evidence = crate::invariance_groups::rust_build_style_only_evidence(&json!({
                "old_source":old_source,"new_source":new_source,"language":language
            }))?;
            groups.extend(evidence["change_groups"].as_array().cloned().unwrap_or_default());
            ignored.extend(evidence["ignored_style_changes"].as_array().cloned().unwrap_or_default());
        }
        let mut metadata = json!({});
        if !ignored.is_empty() { metadata["ignored_style_changes"] = json!(ignored); }
        if !style && (fin["no_surviving_changes"] == true || (changes.is_empty() && old_source != new_source)) {
            metadata["no_surviving_changes"] = json!(true);
        }
        // A suppressor that proved equivalence names its rule; completeness reads it (#252).
        if changes.is_empty() && !style {
            if let Some(proof) = proof {
                metadata["equivalence_proof"] = proof;
                metadata.as_object_mut().unwrap().remove("no_surviving_changes");
            }
        }
        // Name the kind of each changed node in the canonical vocabulary. Done here, after
        // the invariances compared changes for equality, and here only: this is where the
        // certified and component routes converge with the language in hand.
        crate::uast::annotate_construct_kinds(&mut changes, language);
        // And say it in the description, where the plain word loses nothing.
        crate::uast::name_kinds_in_descriptions(&mut changes, language);
        crate::plain_words::reword(&mut changes, &request["old_tree"], &request["new_tree"], language);
        crate::declaration_words::reword(&mut changes, (&request["old_tree"], old_source),
            (&request["new_tree"], new_source), language);
        reconcile_groups_to_final_changes(&changes, &mut groups);
        let mut diff = json!({"old_filename":old_filename,"new_filename":new_filename,"language":language,
            "has_semantic_changes":!changes.is_empty() && !style,"is_style_only":style,
            "changes":changes,"change_groups":groups,"metadata":metadata,
            "parse_errors":[],"llm_summary":"","gitignore_excluded":false,"is_fallback":false,"guardrail_violations":[]});
        // The shared completeness boundary (#252): every routed review states whether its
        // changes explain the source delta, with a sanitised repro outline when they do not.
        let context = crate::repro_outline::ReproContext { old_tree: &request["old_tree"],
            new_tree: &request["new_tree"], suppression_trace: &suppression_trace };
        crate::completeness::attach_with_context(&mut diff, Some((old_source, new_source)), Some(&context));
        if let Some(sides) = &sides { crate::partial_review::finish(&mut diff, raw_old, raw_new, sides, language); }
        diff
    };
    crate::content_class::attach(&mut diff);
    crate::completeness::attach(&mut diff, Some((raw_old, raw_new)));
    diff["metadata"]["engine_owner"] = json!("rust");
    diff["metadata"]["semantic_contract"] = json!("rust_finalize_review_v1");
    diff["metadata"]["rust_core"] = json!({"engine":"rust_finalize_review_v1", "stage":"per_stage_finalize_routing", "used":true});
    for (input, output) in [("schema_metadata", "schema"), ("compile_metadata", "compile_commands")] {
        if let Some(value) = request.get(input).filter(|v| !v.is_null()) { diff["metadata"][output] = value.clone(); }
    }
    Ok(diff)
}

/// Restore final-array ownership after every invariance/source group is appended.
/// Node identity survives filtering and sorting; metadata retains evidence provenance.
fn reconcile_groups_to_final_changes(changes: &[Value], groups: &mut [Value]) {
    for group in groups {
        let ids = |field: &str| group[field].as_array().into_iter().flatten()
            .filter_map(Value::as_str).collect::<std::collections::HashSet<_>>();
        let old_ids = ids("old_node_ids");
        let new_ids = ids("new_node_ids");
        let indices: Vec<usize> = if !old_ids.is_empty() || !new_ids.is_empty() {
            changes.iter().enumerate().filter_map(|(i, change)| {
                let owns = change["old_node"]["id"].as_str().is_some_and(|id| old_ids.contains(id))
                    || change["new_node"]["id"].as_str().is_some_and(|id| new_ids.contains(id));
                owns.then_some(i)
            }).collect()
        } else {
            match group["metadata"]["index_space"].as_str() {
                Some("final_changes") => group["raw_change_indices"].as_array().into_iter().flatten()
                    .filter_map(Value::as_u64).filter_map(|i| usize::try_from(i).ok())
                    .filter(|i| *i < changes.len()).collect(),
                Some("presentation_input" | "mixed") => Vec::new(),
                // Source evidence owns no changes; its producer emits honest [].
                _ => continue,
            }
        };
        group["raw_change_indices"] = json!(indices);
    }
}
