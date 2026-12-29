//! Invariance equivalence groups (integer/string canonical values, quote and
//! formatting equivalence) and the apply-invariances entry values, extracted
//! from lib.rs verbatim (issue #29 monolith split, phase B).

use crate::*;

pub(crate) fn rust_apply_invariances_value(request: &Value) -> Result<Value, String> {
    match request
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("apply")
    {
        "apply" => rust_apply_review_invariances(request),
        "style_only" => rust_build_style_only_evidence(request),
        "zero_change_literal" => rust_build_zero_change_literal_evidence(request),
        other => Err(format!("unknown invariance mode: {other}")),
    }
}

pub(crate) fn rust_apply_review_invariances(request: &Value) -> Result<Value, String> {
    let language = request
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let old_source = request
        .get("old_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let new_source = request
        .get("new_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let old_tree: SemanticNode = serde_json::from_value(
        request
            .get("old_tree")
            .cloned()
            .ok_or_else(|| "old_tree is required".to_owned())?,
    )
    .map_err(|exc| format!("old_tree: {exc}"))?;
    let new_tree: SemanticNode = serde_json::from_value(
        request
            .get("new_tree")
            .cloned()
            .ok_or_else(|| "new_tree is required".to_owned())?,
    )
    .map_err(|exc| format!("new_tree: {exc}"))?;
    let mut changes = request
        .get("changes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut change_groups = Vec::new();
    let mut ignored_style_changes = Vec::new();

    if language == "css" {
        if let Some((groups, ignored)) =
            rust_css_color_equivalence(&changes, &old_tree, &new_tree, old_source, new_source)
        {
            changes.clear();
            change_groups.extend(groups);
            ignored_style_changes.extend(ignored);
        }
    }

    if matches!(language, "css" | "scss") {
        let mut kept = Vec::new();
        for change in changes {
            if let Some((group, ignored)) = rust_style_string_equivalence(&change, old_source, new_source, language) {
                change_groups.push(group);
                ignored_style_changes.push(ignored);
            } else {
                kept.push(change);
            }
        }
        changes = kept;
    }

    // Number respellings (`9` -> `9.0`) in JSON-number routes: each proved pair leaves the
    // review; a review it empties must also carry the whole-document proof, else every number
    // change is kept (suppression alone never claims equivalence, core #252).
    let mut equivalence_proof = None;
    if !changes.is_empty() && number_respelling_language(language) {
        let (kept, groups, ignored) =
            rust_apply_number_respelling_equivalences(&changes, old_source, new_source, language);
        if !groups.is_empty() && (!kept.is_empty()
            || number_respelling_equivalent(&old_tree, &new_tree, old_source, new_source, language))
        {
            if kept.is_empty() {
                equivalence_proof = Some(NUMBER_RESPELLING_RULE);
            }
            changes = kept;
            change_groups.extend(groups);
            ignored_style_changes.extend(ignored);
        }
    }

    if !changes.is_empty() && (rust_literal_invariance_language(language) || embedded_script_value_language(language)) {
        let (kept, groups, ignored) =
            rust_apply_literal_equivalences(changes, old_source, new_source, language);
        changes = kept;
        change_groups.extend(groups);
        ignored_style_changes.extend(ignored);
    }

    Ok(json!({
        "changes": changes,
        "change_groups": change_groups,
        "ignored_style_changes": ignored_style_changes,
        "equivalence_proof": equivalence_proof,
    }))
}

/// `keyed_data.number_exact_decimal_respelling`: a MODIFICATION between two whole `number`
/// leaf tokens whose spellings differ but whose exact decimals (`exact_json_number`) agree.
/// Only that label-only respelling is removed, so a mixed edit keeps its real change; a value,
/// sign or precision change, a number<->string change and any spelling the strict RFC 8259
/// grammar does not prove all stay meaningful. Equal hashes alone are never used as proof.
pub(crate) fn rust_apply_number_respelling_equivalences(
    changes: &[Value],
    old_source: &str,
    new_source: &str,
    language: &str,
) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let (old_starts, new_starts) = (source_line_starts(old_source), source_line_starts(new_source));
    let mut kept = Vec::new();
    let mut groups = Vec::new();
    let mut ignored = Vec::new();
    for change in changes {
        let proved = (rust_change_type(change) == "MODIFICATION")
            .then(|| Some((rust_change_node(change, "old_node")?, rust_change_node(change, "new_node")?)))
            .flatten()
            .and_then(|(old, new)| {
                let canonical = number_respelling_pair(
                    &old, &new, old_source, new_source, &old_starts, &new_starts)?;
                Some((old, new, canonical))
            });
        let Some((old, new, canonical)) = proved else {
            kept.push(change.clone());
            continue;
        };
        let metadata = json!({
            "index_space": "invariance_input",
            "reason": "Both number spellings denote the same exact decimal value; only the spelling changed.",
            "equivalence_kind": "canonical_value_equivalence",
            "canonical_old": format!("decimal({canonical})"),
            "canonical_new": format!("decimal({canonical})"),
            "old_label": old.label,
            "new_label": new.label,
            "old_node_type": old.node_type,
            "new_node_type": new.node_type,
            "risk": "green",
            "language": language,
        });
        groups.push(json!({
            "kind": "IGNORED_STYLE",
            "raw_change_indices": [],
            "old_labels": [old.label],
            "new_labels": [new.label],
            "old_node_ids": [old.id],
            "new_node_ids": [new.id],
            "confidence": 1.0,
            "rule_id": NUMBER_RESPELLING_RULE,
            "metadata": metadata.clone(),
        }));
        let mut item = metadata;
        item["rule_id"] = json!(NUMBER_RESPELLING_RULE);
        ignored.push(item);
    }
    (kept, groups, ignored)
}

pub(crate) fn rust_build_style_only_evidence(request: &Value) -> Result<Value, String> {
    let language = request
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let old_source = request
        .get("old_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let new_source = request
        .get("new_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if old_source == new_source {
        return Ok(rust_empty_invariance_result());
    }

    let mut groups = Vec::new();
    let mut ignored = Vec::new();
    let mut literal_spans = Vec::new();
    if rust_literal_invariance_language(language) {
        for (occurrence, item) in
            rust_source_string_literal_evidence(old_source, new_source, language)
                .into_iter()
                .enumerate()
        {
            literal_spans.push((item.old_span, item.new_span));
            let (group, ignored_item) = rust_source_literal_group(
                &item,
                "core.string_literal.decoded_value.safe",
                "Both string literal spellings decode to the same plain string value.",
                "canonical_value_equivalence",
                "amber",
                language,
                occurrence,
                "style_only_shortcut",
                0.95,
            );
            groups.push(group);
            ignored.push(ignored_item);
        }
    }

    // Name the comparison that actually established equivalence (#248): the generic text
    // route compares lines and never builds a parser tree.
    let reason = if request.get("evidence_source").and_then(Value::as_str) == Some("text_lines") {
        "The line-level text comparison found no added, removed, changed or relocated content lines, so only blank-line or line-ending layout edits were ignored while preserving source-span evidence."
    } else {
        "The parser-normalized tree is unchanged after trivia filtering, so source-only layout or comment edits were ignored while preserving source-span evidence."
    };
    for (occurrence, evidence) in rust_changed_source_evidence(old_source, new_source)
        .into_iter()
        .filter(|item| !rust_evidence_covered_by_literal(item, &literal_spans))
        .enumerate()
    {
        let (group, ignored_item) = rust_source_group(
            &evidence,
            "generic.style_only_shortcut.source_equivalence",
            reason,
            "syntactic_trivia",
            "amber",
            language,
            occurrence,
            "style_only_shortcut",
            0.75,
            None,
        );
        groups.push(group);
        ignored.push(ignored_item);
    }

    Ok(json!({
        "changes": [],
        "change_groups": groups,
        "ignored_style_changes": ignored,
    }))
}

pub(crate) fn rust_build_zero_change_literal_evidence(request: &Value) -> Result<Value, String> {
    let language = request
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !rust_literal_invariance_language(language) {
        return Ok(rust_empty_invariance_result());
    }
    let old_source = request
        .get("old_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let new_source = request
        .get("new_source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if old_source == new_source {
        return Ok(rust_empty_invariance_result());
    }
    let old_tree: SemanticNode = serde_json::from_value(
        request
            .get("old_tree")
            .cloned()
            .ok_or_else(|| "old_tree is required".to_owned())?,
    )
    .map_err(|exc| format!("old_tree: {exc}"))?;
    let new_tree: SemanticNode = serde_json::from_value(
        request
            .get("new_tree")
            .cloned()
            .ok_or_else(|| "new_tree is required".to_owned())?,
    )
    .map_err(|exc| format!("new_tree: {exc}"))?;
    let mut groups = Vec::new();
    let mut ignored = Vec::new();
    for (occurrence, item) in
        rust_tree_string_literal_evidence(&old_tree, &new_tree, old_source, new_source, language)
            .into_iter()
            .enumerate()
    {
        let (group, ignored_item) = rust_source_literal_group(
            &item,
            "core.string_literal.decoded_value.safe",
            "Both string literal spellings decode to the same plain string value.",
            "canonical_value_equivalence",
            "amber",
            language,
            occurrence,
            "zero_change_source_equivalence",
            0.95,
        );
        groups.push(group);
        ignored.push(ignored_item);
    }
    Ok(json!({
        "changes": [],
        "change_groups": groups,
        "ignored_style_changes": ignored,
    }))
}

pub(crate) fn rust_empty_invariance_result() -> Value {
    json!({
        "changes": [],
        "change_groups": [],
        "ignored_style_changes": [],
    })
}

// Synthetic style values retain raw source spelling. Suppress only a whole,
// matched leaf literal whose source bytes prove the same decoded string.
fn rust_style_string_equivalence(
    change: &Value, old_source: &str, new_source: &str, language: &str,
) -> Option<(Value, Value)> {
    if rust_change_type(change) != "MODIFICATION" { return None; }
    let old = rust_change_node(change, "old_node")?;
    let new = rust_change_node(change, "new_node")?;
    if old.node_type != "property_value" || new.node_type != "property_value"
        || !old.is_leaf() || !new.is_leaf() { return None; }
    let old_span = rust_source_span_offsets(old_source, &old.position)?;
    let new_span = rust_source_span_offsets(new_source, &new.position)?;
    let old_raw = old_source.get(old_span.0..old_span.1)?;
    let new_raw = new_source.get(new_span.0..new_span.1)?;
    if old_raw != old.label || new_raw != new.label || old_raw == new_raw { return None; }
    let decoded = decode_style_string(old_raw)?;
    if decoded != decode_style_string(new_raw)? { return None; }
    let evidence = RustSourceLiteralEvidence {
        old_label: old_raw.into(), new_label: new_raw.into(),
        canonical: format!("string({decoded})"), old_span, new_span,
    };
    let (mut group, ignored) = rust_source_literal_group(
        &evidence, "core.style_string.decoded_value.safe",
        "Both complete style string literals decode to the same plain string value.",
        "canonical_value_equivalence", "amber", language, 0, "source_literal", 0.95,
    );
    group["old_node_ids"] = json!([old.id]);
    group["new_node_ids"] = json!([new.id]);
    Some((group, ignored))
}

// CSS/Sass escapes differ from programming-language escapes (e.g. \\n is
// not a newline). Accept only quotes, backslashes and escaped physical line
// endings here; unsupported escapes and Sass interpolation remain meaningful.
fn decode_style_string(raw: &str) -> Option<String> {
    let quote = raw.chars().next()?;
    if !matches!(quote, '\'' | '"') || raw.len() < 2 || !raw.ends_with(quote)
        || raw.contains("#{") { return None; }
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    let mut value = String::new();
    while let Some(ch) = chars.next() {
        if ch == quote || matches!(ch, '\r' | '\n' | '\u{000c}') { return None; }
        if ch != '\\' { value.push(ch); continue; }
        match chars.next()? {
            ch @ ('\'' | '"' | '\\') => value.push(ch),
            '\n' | '\u{000c}' => {},
            '\r' => { if chars.peek() == Some(&'\n') { chars.next(); } },
            _ => return None,
        }
    }
    Some(value)
}

/// Component languages whose embedded JavaScript declaration initializers reach the core as
/// `declaration_value` leaves (#272). Only the leaf-literal equivalence applies to them; the
/// whole-source literal scans stay off, since their template markup is not JavaScript.
pub(crate) fn embedded_script_value_language(language: &str) -> bool {
    matches!(language, "astro" | "svelte")
}

pub(crate) fn rust_literal_invariance_language(language: &str) -> bool {
    matches!(
        language,
        "python" | "javascript" | "typescript" | "tsx" | "csharp"
    )
}

pub(crate) fn rust_apply_literal_equivalences(
    changes: Vec<Value>,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut kept = Vec::new();
    let mut groups = Vec::new();
    let mut ignored = Vec::new();
    for change in changes {
        // A literal nested in a parent draft proves only that literal's
        // spelling equivalent. Keep the parent draft whenever another paired
        // node also changed, since dropping it would hide that semantic delta.
        if let (Some(old), Some(new)) = (
            rust_change_node(&change, "old_node"),
            rust_change_node(&change, "new_node"),
        ) {
            if !old.children.is_empty() || !new.children.is_empty() {
                let proven_literal_id = rust_integer_literal_equivalence_group(&change, language)
                    .or_else(|| {
                        rust_string_literal_equivalence_group(
                            &change, old_source, new_source, language,
                        )
                    })
                    .and_then(|(group, _)| {
                        group["old_node_ids"].as_array()?.first()?.as_str().map(str::to_owned)
                    });
                let nodes = rust_owned_nodes_by_id(&new);
                let old_nodes = rust_owned_nodes_by_id(&old);
                let proven_literal_ancestors = proven_literal_id
                    .as_deref()
                    .map(|literal_id| {
                        old.descendants()
                            .into_iter()
                            .filter(|node| rust_node_contains_id(node, literal_id))
                            .map(|node| node.id.clone())
                            .collect::<HashSet<_>>()
                    })
                    .unwrap_or_default();
                let has_other_delta = old.node_type != new.node_type
                    || old.label != new.label
                    || old.parent_type != new.parent_type
                    || old.type_info != new.type_info
                    || old.facts != new.facts
                    || proven_literal_ancestors.iter().any(|id| {
                        let (Some(prior), Some(current)) =
                            (old_nodes.get(id), nodes.get(id.as_str()))
                        else {
                            return true;
                        };
                        opaque_payload::changed(prior, current, old_source, new_source, language)
                    })
                    || old.descendants().iter().any(|prior| {
                        if proven_literal_id.as_deref() == Some(prior.id.as_str()) {
                            return false;
                        }
                        let Some(current) = nodes.get(prior.id.as_str()) else {
                            return true;
                        };
                        prior.node_type != current.node_type
                            || prior.label != current.label
                            || prior.parent_type != current.parent_type
                            || prior.type_info != current.type_info
                            || prior.facts != current.facts
                            || (!proven_literal_ancestors.contains(&prior.id)
                                && prior.structural_hash != current.structural_hash)
                    })
                    || nodes.keys().any(|id| !old_nodes.contains_key(id));
                if has_other_delta {
                    kept.push(change);
                    continue;
                }
            }
        }
        if let (Some(old),Some(new)) = (rust_change_node(&change,"old_node"),rust_change_node(&change,"new_node")) {
            if (!old.children.is_empty() || !new.children.is_empty())
                && opaque_payload::changed(&old,&new,old_source,new_source,language) {
                kept.push(change);
                continue; // A descendant literal cannot prove the parent's own payload equivalent.
            }
        }
        if let Some((group, item)) = rust_integer_literal_equivalence_group(&change, language)
        {
            groups.push(group);
            ignored.push(item);
            continue;
        }
        if let Some((group, item)) =
            rust_string_literal_equivalence_group(&change, old_source, new_source, language)
        {
            groups.push(group);
            ignored.push(item);
            continue;
        }
        kept.push(change);
    }
    (kept, groups, ignored)
}

pub(crate) fn rust_integer_literal_equivalence_group(
    change: &Value,
    language: &str,
) -> Option<(Value, Value)> {
    if rust_change_type(change) != "MODIFICATION" {
        return None;
    }
    let (old_node, new_node) = rust_first_literal_pair(change, "integer")
        .or_else(|| rust_first_literal_pair(change, "integer_literal"))
        .or_else(|| rust_first_literal_pair(change, "numeric_literal"))?;
    if !(old_node.is_leaf() && new_node.is_leaf()) {
        return None;
    }
    let old_canonical = canonical_integer_literal_for_invariance(&old_node.label)?;
    let new_canonical = canonical_integer_literal_for_invariance(&new_node.label)?;
    if old_canonical != new_canonical || old_node.label == new_node.label {
        return None;
    }
    let metadata = json!({
        "index_space": "invariance_input",
        "reason": "Both integer literal spellings parse to the same exact integer value.",
        "equivalence_kind": "canonical_value_equivalence",
        "canonical_old": format!("int({old_canonical})"),
        "canonical_new": format!("int({new_canonical})"),
        "old_label": old_node.label,
        "new_label": new_node.label,
        "old_node_type": old_node.node_type,
        "new_node_type": new_node.node_type,
        "risk": "green",
        "language": language,
    });
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [old_node.label],
        "new_labels": [new_node.label],
        "old_node_ids": [old_node.id],
        "new_node_ids": [new_node.id],
        "confidence": 1.0,
        "rule_id": "core.integer_literal.canonical_value.safe",
        "metadata": metadata.clone(),
    });
    let mut ignored = metadata;
    ignored["rule_id"] = json!("core.integer_literal.canonical_value.safe");
    Some((group, ignored))
}

pub(crate) fn rust_string_literal_equivalence_group(
    change: &Value,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Option<(Value, Value)> {
    if rust_change_type(change) != "MODIFICATION" {
        return None;
    }
    let (old_node, new_node) = rust_first_literal_pair(change, "string")
        .or_else(|| rust_first_literal_pair(change, "string_literal"))
        .or_else(|| rust_first_literal_pair(change, "character_literal"))
        // #272: Astro frontmatter / Svelte <script> declarations project the initializer as a
        // `declaration_value` leaf; decode it as the JavaScript string it is.
        .or_else(|| embedded_script_value_language(language)
            .then(|| rust_first_literal_pair(change, "declaration_value")).flatten())?;
    if !(old_node.is_leaf() && new_node.is_leaf()) {
        return None;
    }
    let (old_start, old_end) = rust_source_span_offsets(old_source, &old_node.position)?;
    let (new_start, new_end) = rust_source_span_offsets(new_source, &new_node.position)?;
    let old_raw = old_source.get(old_start..old_end)?.trim();
    let new_raw = new_source.get(new_start..new_end)?.trim();
    if old_raw == new_raw {
        return None;
    }
    let old_decoded = decode_invariance_string_literal(old_raw, language)?;
    let new_decoded = decode_invariance_string_literal(new_raw, language)?;
    if old_decoded != new_decoded {
        return None;
    }
    let evidence = RustSourceLiteralEvidence {
        old_label: old_raw.to_owned(),
        new_label: new_raw.to_owned(),
        canonical: format!("string({old_decoded})"),
        old_span: (old_start, old_end),
        new_span: (new_start, new_end),
    };
    let (mut group, ignored) = rust_source_literal_group(
        &evidence,
        "core.string_literal.decoded_value.safe",
        "Both string literal spellings decode to the same plain string value.",
        "canonical_value_equivalence",
        "amber",
        language,
        0,
        "invariance_input",
        0.95,
    );
    group["old_node_ids"] = json!([old_node.id]);
    group["new_node_ids"] = json!([new_node.id]);
    group["old_labels"] = json!([old_raw]);
    group["new_labels"] = json!([new_raw]);
    group["metadata"]["old_node_type"] = json!(old_node.node_type);
    group["metadata"]["new_node_type"] = json!(new_node.node_type);
    Some((group, ignored))
}

pub(crate) fn rust_first_literal_pair(
    change: &Value,
    node_type: &str,
) -> Option<(SemanticNode, SemanticNode)> {
    let old_node = rust_change_node(change, "old_node")?;
    let new_node = rust_change_node(change, "new_node")?;
    if rust_node_matches_literal_type(&old_node.node_type, node_type)
        && rust_node_matches_literal_type(&new_node.node_type, node_type)
    {
        return Some((old_node, new_node));
    }
    let new_by_id = rust_owned_nodes_by_id(&new_node);
    for old_descendant in old_node.descendants() {
        if !rust_node_matches_literal_type(&old_descendant.node_type, node_type) {
            continue;
        }
        if let Some(new_descendant) = new_by_id.get(old_descendant.id.as_str()) {
            if rust_node_matches_literal_type(&new_descendant.node_type, node_type) {
                return Some((old_descendant.clone(), new_descendant.clone()));
            }
        }
    }
    None
}

pub(crate) fn rust_node_matches_literal_type(actual: &str, expected: &str) -> bool {
    actual == expected
        || (expected == "integer" && (actual.contains("integer") || actual == "numeric_literal"))
        || (expected == "string"
            && (actual.contains("string")
                || actual == "character_literal"
                || actual == "char_literal"))
}

pub(crate) fn rust_change_type(change: &Value) -> &str {
    change
        .get("change_type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn rust_change_node(change: &Value, key: &str) -> Option<SemanticNode> {
    serde_json::from_value(change.get(key)?.clone()).ok()
}

pub(crate) fn rust_owned_nodes_by_id(root: &SemanticNode) -> HashMap<String, SemanticNode> {
    let mut result = HashMap::new();
    result.insert(root.id.clone(), root.clone());
    for node in root.descendants() {
        result.insert(node.id.clone(), node.clone());
    }
    result
}

fn rust_node_contains_id(node: &SemanticNode, id: &str) -> bool {
    node.id == id || node.children.iter().any(|child| rust_node_contains_id(child, id))
}

pub(crate) fn canonical_integer_literal_for_invariance(label: &str) -> Option<String> {
    let mut stripped = label.trim();
    let mut sign = "";
    if let Some(rest) = stripped.strip_prefix('+') {
        stripped = rest;
    } else if let Some(rest) = stripped.strip_prefix('-') {
        sign = "-";
        stripped = rest;
    }
    let normalized = stripped.replace('_', "");
    if normalized.is_empty() {
        return None;
    }
    let (digits, radix) = if let Some(rest) = normalized
        .strip_prefix("0x")
        .or_else(|| normalized.strip_prefix("0X"))
    {
        (rest, 16)
    } else if let Some(rest) = normalized
        .strip_prefix("0o")
        .or_else(|| normalized.strip_prefix("0O"))
    {
        (rest, 8)
    } else if let Some(rest) = normalized
        .strip_prefix("0b")
        .or_else(|| normalized.strip_prefix("0B"))
    {
        (rest, 2)
    } else {
        (normalized.as_str(), 10)
    };
    if digits.is_empty() {
        return None;
    }
    let value = i128::from_str_radix(digits, radix).ok()?;
    Some(format!("{sign}{value}"))
}

pub(crate) fn decode_invariance_string_literal(raw: &str, language: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 2 || trimmed.contains('`') {
        return None;
    }
    let quote_start = trimmed
        .char_indices()
        .find_map(|(idx, ch)| matches!(ch, '\'' | '"').then_some(idx))?;
    let prefix = &trimmed[..quote_start];
    if language == "python" {
        if prefix
            .chars()
            .any(|ch| matches!(ch, 'f' | 'F' | 'b' | 'B' | 'r' | 'R'))
        {
            return None;
        }
    } else if matches!(language, "javascript" | "typescript" | "tsx" | "csharp") || embedded_script_value_language(language) {
        if !prefix.is_empty() || trimmed.starts_with(['@', '$']) {
            return None;
        }
    } else {
        return None;
    }
    let literal = &trimmed[quote_start..];
    let first = literal.chars().next()?;
    let last = literal.chars().last()?;
    if !matches!(first, '\'' | '"') || first != last {
        return None;
    }
    let inner = &literal[first.len_utf8()..literal.len() - last.len_utf8()];
    decode_basic_string_escapes(inner, first)
}

pub(crate) fn decode_basic_string_escapes(inner: &str, quote: char) -> Option<String> {
    let mut result = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == quote {
            return None;
        }
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        let escaped = chars.next()?;
        match escaped {
            '\\' => result.push('\\'),
            '\'' => result.push('\''),
            '"' => result.push('"'),
            'n' => result.push('\n'),
            'r' => result.push('\r'),
            't' => result.push('\t'),
            '0' => result.push('\0'),
            _ => return None,
        }
    }
    Some(result)
}

pub(crate) fn rust_tree_string_literal_evidence(
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Vec<RustSourceLiteralEvidence> {
    let new_by_id = rust_owned_nodes_by_id(new_tree);
    let mut result = Vec::new();
    for old_node in std::iter::once(old_tree).chain(old_tree.descendants().into_iter()) {
        if !rust_node_matches_literal_type(&old_node.node_type, "string") {
            continue;
        }
        let Some(new_node) = new_by_id.get(old_node.id.as_str()) else {
            continue;
        };
        if !rust_node_matches_literal_type(&new_node.node_type, "string") {
            continue;
        }
        let Some((old_start, old_end)) = rust_source_span_offsets(old_source, &old_node.position)
        else {
            continue;
        };
        let Some((new_start, new_end)) = rust_source_span_offsets(new_source, &new_node.position)
        else {
            continue;
        };
        let Some(old_raw) = old_source.get(old_start..old_end) else {
            continue;
        };
        let Some(new_raw) = new_source.get(new_start..new_end) else {
            continue;
        };
        if old_raw == new_raw {
            continue;
        }
        let Some(old_decoded) = decode_invariance_string_literal(old_raw, language) else {
            continue;
        };
        let Some(new_decoded) = decode_invariance_string_literal(new_raw, language) else {
            continue;
        };
        if old_decoded != new_decoded {
            continue;
        }
        result.push(RustSourceLiteralEvidence {
            old_label: old_raw.to_owned(),
            new_label: new_raw.to_owned(),
            canonical: format!("string({old_decoded})"),
            old_span: (old_start, old_end),
            new_span: (new_start, new_end),
        });
    }
    result
}

pub(crate) fn rust_source_string_literal_evidence(
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Vec<RustSourceLiteralEvidence> {
    let old_spans = rust_scan_string_literals(old_source, language);
    let new_spans = rust_scan_string_literals(new_source, language);
    if old_spans.is_empty() || old_spans.len() != new_spans.len() {
        return Vec::new();
    }
    old_spans
        .into_iter()
        .zip(new_spans)
        .filter_map(
            |((old_label, old_span, old_decoded), (new_label, new_span, new_decoded))| {
                if old_label == new_label || old_decoded != new_decoded {
                    return None;
                }
                Some(RustSourceLiteralEvidence {
                    old_label,
                    new_label,
                    canonical: format!("string({old_decoded})"),
                    old_span,
                    new_span,
                })
            },
        )
        .collect()
}

pub(crate) fn rust_scan_string_literals(
    source: &str,
    language: &str,
) -> Vec<(String, (usize, usize), String)> {
    let bytes = source.as_bytes();
    let mut result = Vec::new();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let ch = bytes[idx] as char;
        if !matches!(ch, '\'' | '"') {
            idx += 1;
            continue;
        }
        let start = idx;
        idx += 1;
        let mut escaped = false;
        while idx < bytes.len() {
            let current = bytes[idx] as char;
            idx += 1;
            if escaped {
                escaped = false;
                continue;
            }
            if current == '\\' {
                escaped = true;
                continue;
            }
            if current == ch {
                let end = idx;
                if let Some(raw) = source.get(start..end) {
                    if let Some(decoded) = decode_invariance_string_literal(raw, language) {
                        result.push((raw.to_owned(), (start, end), decoded));
                    }
                }
                break;
            }
        }
    }
    result
}

pub(crate) fn rust_changed_source_evidence(old_source: &str, new_source: &str) -> Vec<RustSourceEvidence> {
    let old_lines = rust_line_ranges(old_source);
    let new_lines = rust_line_ranges(new_source);
    if old_lines.len() > 512 || new_lines.len() > 512 {
        return rust_single_changed_source_evidence(old_source, new_source);
    }
    let n = old_lines.len();
    let m = new_lines.len();
    let mut dp = vec![0usize; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let index = i * (m + 1) + j;
            dp[index] = if old_lines[i].0 == new_lines[j].0 {
                1 + dp[(i + 1) * (m + 1) + j + 1]
            } else {
                dp[(i + 1) * (m + 1) + j].max(dp[i * (m + 1) + j + 1])
            };
        }
    }
    let mut evidence = Vec::new();
    let mut i = 0usize;
    let mut j = 0usize;
    while i < n || j < m {
        if i < n && j < m && old_lines[i].0 == new_lines[j].0 {
            i += 1;
            j += 1;
            continue;
        }
        let old_start_index = i;
        let new_start_index = j;
        while i < n || j < m {
            if i < n && j < m && old_lines[i].0 == new_lines[j].0 {
                break;
            }
            if j < m && (i == n || dp[i * (m + 1) + j + 1] >= dp[(i + 1) * (m + 1) + j]) {
                j += 1;
            } else if i < n {
                i += 1;
            } else {
                break;
            }
        }
        evidence.push(RustSourceEvidence {
            old_label: rust_source_label(rust_span_text(
                old_source,
                &old_lines,
                old_start_index,
                i,
            )),
            new_label: rust_source_label(rust_span_text(
                new_source,
                &new_lines,
                new_start_index,
                j,
            )),
            old_span: rust_line_span(old_source, &old_lines, old_start_index, i),
            new_span: rust_line_span(new_source, &new_lines, new_start_index, j),
        });
    }
    evidence
}

pub(crate) fn rust_line_ranges(source: &str) -> Vec<(&str, usize, usize)> {
    let mut result = Vec::new();
    let mut start = 0usize;
    for part in source.split_inclusive('\n') {
        let end = start + part.len();
        result.push((part, start, end));
        start = end;
    }
    if start < source.len() {
        result.push((&source[start..], start, source.len()));
    }
    result
}

pub(crate) fn rust_line_span(
    source: &str,
    lines: &[(&str, usize, usize)],
    start_index: usize,
    end_index: usize,
) -> (usize, usize) {
    let start = lines
        .get(start_index)
        .map(|line| line.1)
        .unwrap_or(source.len());
    let end = if end_index > start_index {
        lines
            .get(end_index.saturating_sub(1))
            .map(|line| line.2)
            .unwrap_or(start)
    } else {
        start
    };
    (start, end)
}

pub(crate) fn rust_span_text<'a>(
    source: &'a str,
    lines: &[(&str, usize, usize)],
    start_index: usize,
    end_index: usize,
) -> &'a str {
    let (start, end) = rust_line_span(source, lines, start_index, end_index);
    source.get(start..end).unwrap_or_default()
}

pub(crate) fn rust_single_changed_source_evidence(
    old_source: &str,
    new_source: &str,
) -> Vec<RustSourceEvidence> {
    if old_source == new_source {
        return Vec::new();
    }
    let mut prefix = 0usize;
    for (old_ch, new_ch) in old_source.chars().zip(new_source.chars()) {
        if old_ch != new_ch {
            break;
        }
        prefix += old_ch.len_utf8();
    }
    let mut old_suffix = old_source.len();
    let mut new_suffix = new_source.len();
    while old_suffix > prefix && new_suffix > prefix {
        let old_ch = old_source[..old_suffix].chars().next_back().unwrap();
        let new_ch = new_source[..new_suffix].chars().next_back().unwrap();
        if old_ch != new_ch {
            break;
        }
        old_suffix -= old_ch.len_utf8();
        new_suffix -= new_ch.len_utf8();
    }
    vec![RustSourceEvidence {
        old_label: rust_source_label(&old_source[prefix..old_suffix]),
        new_label: rust_source_label(&new_source[prefix..new_suffix]),
        old_span: (prefix, old_suffix),
        new_span: (prefix, new_suffix),
    }]
}

pub(crate) fn rust_source_label(value: &str) -> String {
    if value.is_empty() {
        return "<empty>".to_owned();
    }
    if value.trim().is_empty() {
        return "<whitespace>".to_owned();
    }
    let label = value
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .trim()
        .to_owned();
    if label.len() <= 80 {
        label
    } else {
        let truncated: String = label.chars().take(77).collect();
        format!("{truncated}...")
    }
}

pub(crate) fn rust_evidence_covered_by_literal(
    evidence: &RustSourceEvidence,
    literal_spans: &[((usize, usize), (usize, usize))],
) -> bool {
    literal_spans.iter().any(|(old_span, new_span)| {
        rust_span_within(evidence.old_span, *old_span)
            && rust_span_within(evidence.new_span, *new_span)
    })
}

pub(crate) fn rust_span_within(inner: (usize, usize), outer: (usize, usize)) -> bool {
    outer.0 <= inner.0 && inner.1 <= outer.1
}

pub(crate) fn rust_source_group(
    evidence: &RustSourceEvidence,
    rule_id: &str,
    reason: &str,
    equivalence_kind: &str,
    risk: &str,
    language: &str,
    occurrence: usize,
    index_space: &str,
    confidence: f64,
    canonical: Option<&str>,
) -> (Value, Value) {
    let mut metadata = json!({
        "index_space": index_space,
        "reason": reason,
        "equivalence_kind": equivalence_kind,
        "old_label": evidence.old_label,
        "new_label": evidence.new_label,
        "risk": risk,
        "language": language,
        "occurrence": occurrence,
        "evidence_depth": "source_span",
        "old_span": [evidence.old_span.0, evidence.old_span.1],
        "new_span": [evidence.new_span.0, evidence.new_span.1],
    });
    if let Some(canonical) = canonical {
        metadata["canonical_old"] = json!(canonical);
        metadata["canonical_new"] = json!(canonical);
    }
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [evidence.old_label],
        "new_labels": [evidence.new_label],
        "old_node_ids": [],
        "new_node_ids": [],
        "confidence": confidence,
        "rule_id": rule_id,
        "metadata": metadata.clone(),
    });
    let mut ignored = metadata.clone();
    ignored["rule_id"] = json!(rule_id);
    (group, ignored)
}

pub(crate) fn rust_source_literal_group(
    evidence: &RustSourceLiteralEvidence,
    rule_id: &str,
    reason: &str,
    equivalence_kind: &str,
    risk: &str,
    language: &str,
    occurrence: usize,
    index_space: &str,
    confidence: f64,
) -> (Value, Value) {
    let base = RustSourceEvidence {
        old_label: evidence.old_label.clone(),
        new_label: evidence.new_label.clone(),
        old_span: evidence.old_span,
        new_span: evidence.new_span,
    };
    rust_source_group(
        &base,
        rule_id,
        reason,
        equivalence_kind,
        risk,
        language,
        occurrence,
        index_space,
        confidence,
        Some(&evidence.canonical),
    )
}

pub(crate) fn rust_css_color_equivalence(
    changes: &[Value],
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
) -> Option<(Vec<Value>, Vec<Value>)> {
    if changes.is_empty() {
        return None;
    }
    let (old_normalized, old_tokens) = rust_canonicalize_css_colors(old_source);
    let (new_normalized, new_tokens) = rust_canonicalize_css_colors(new_source);
    if old_normalized != new_normalized {
        return None;
    }
    let evidence = rust_changed_color_evidence(&old_tokens, &new_tokens);
    if evidence.is_empty() {
        return None;
    }
    let old_labels = rust_labels_from_change_values(changes, "old_node");
    let new_labels = rust_labels_from_change_values(changes, "new_node");
    let old_node_ids = rust_node_ids_from_change_values(changes, "old_node")
        .unwrap_or_else(|| rust_all_node_ids_with_root(old_tree));
    let new_node_ids = rust_node_ids_from_change_values(changes, "new_node")
        .unwrap_or_else(|| rust_all_node_ids_with_root(new_tree));
    let mut groups = Vec::new();
    let mut ignored = Vec::new();
    for (occurrence, item) in evidence.into_iter().enumerate() {
        let metadata = json!({
            "index_space": "invariance_input",
            "reason": "Both CSS color spellings resolve to the same canonical sRGB color.",
            "equivalence_kind": "canonical_value_equivalence",
            "canonical_old": item.canonical.clone(),
            "canonical_new": item.canonical.clone(),
            "old_label": item.old_label.clone(),
            "new_label": item.new_label.clone(),
            "risk": "green",
            "language": "css",
            "occurrence": occurrence,
            "old_span": [item.old_span.0, item.old_span.1],
            "new_span": [item.new_span.0, item.new_span.1],
        });
        groups.push(json!({
            "kind": "IGNORED_STYLE",
            "raw_change_indices": [],
            "old_labels": rust_unique_strings([old_labels.clone(), vec![item.old_label.clone()]].concat()),
            "new_labels": rust_unique_strings([new_labels.clone(), vec![item.new_label.clone()]].concat()),
            "old_node_ids": old_node_ids.clone(),
            "new_node_ids": new_node_ids.clone(),
            "confidence": 1.0,
            "rule_id": "css.color.canonical_equivalence",
            "metadata": metadata.clone(),
        }));
        let mut ignored_item = metadata;
        ignored_item["rule_id"] = json!("css.color.canonical_equivalence");
        ignored.push(ignored_item);
    }
    Some((groups, ignored))
}

pub(crate) fn rust_canonicalize_css_colors(source: &str) -> (String, Vec<(String, String, (usize, usize))>) {
    // Only entire values of known color properties are color evidence. Scanning
    // arbitrary words rewrites selectors (.red), strings and custom-property data.
    let mut tokens = Vec::new();
    let mut replacements = Vec::new();
    let bytes = source.as_bytes();
    let mut start = 0;
    let mut in_block = false;
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    let mut nesting = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if comment {
            if c == b'*' && bytes.get(i + 1) == Some(&b'/') { comment = false; i += 2; continue; }
        } else if let Some(q) = quote {
            if escaped { escaped = false; }
            else if c == b'\\' { escaped = true; }
            else if c == q { quote = None; }
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            comment = true; i += 2; continue;
        } else if c == b'\'' || c == b'"' { quote = Some(c); }
        else if c == b'\\' { i += 2; continue; }
        else if matches!(c, b'(' | b'[') { nesting.push(c); }
        else if matches!(c, b')' | b']') {
            if nesting.pop() != Some(if c == b')' { b'(' } else { b'[' }) {
                return (source.to_owned(), Vec::new());
            }
        }
        else if !nesting.is_empty() {
            // Nested separators are custom-property/function token data, not
            // declarations. Brace-valued constructs remain conservatively exact.
            if matches!(c, b'{' | b'}') { return (source.to_owned(), Vec::new()); }
        }
        else if c == b'{' {
            // A brace within a value (notably a custom-property token stream)
            // does not introduce declarations we are entitled to interpret.
            if in_block && source[start..i].contains(':') {
                return (source.to_owned(), Vec::new());
            }
            in_block = true; start = i + 1;
        }
        else if c == b';' || c == b'}' {
            if in_block {
                let declaration = &source[start..i];
                if let Some(colon) = declaration.find(':') {
                    let property = declaration[..colon].trim().to_ascii_lowercase();
                    if matches!(property.as_str(), "color" | "background-color" | "border-color"
                        | "border-top-color" | "border-right-color" | "border-bottom-color"
                        | "border-left-color" | "outline-color" | "text-decoration-color"
                        | "background" | "fill" | "stroke") {
                        let raw = &declaration[colon + 1..];
                        let value = raw.trim();
                        let offset = start + colon + 1 + raw.len() - raw.trim_start().len();
                        let parsed = if value.starts_with('#') {
                            rust_parse_hex_color(value, 0).filter(|(_, _, end)| *end == value.len())
                        } else if value.to_ascii_lowercase().starts_with("rgb(") {
                            rust_parse_rgb_color(value, 0).filter(|(_, _, end)| *end == value.len())
                        } else {
                            rust_css_named_color(value).map(|(r, g, b)|
                                (value.to_owned(), rust_format_srgb(r, g, b), value.len()))
                        };
                        if let Some((label, canonical, len)) = parsed {
                            replacements.push((offset, offset + len, canonical.clone()));
                            tokens.push((label, canonical, (offset, offset + len)));
                        }
                    }
                }
            }
            start = i + 1;
            if c == b'}' { in_block = false; }
        }
        i += 1;
    }
    if !nesting.is_empty() || quote.is_some() || comment {
        return (source.to_owned(), Vec::new());
    }
    let mut output = source.to_owned();
    for (start, end, canonical) in replacements.into_iter().rev() {
        output.replace_range(start..end, &canonical);
    }
    (output, tokens)
}

pub(crate) fn rust_parse_hex_color(source: &str, start: usize) -> Option<(String, String, usize)> {
    let raw = source.get(start + 1..)?;
    let hex_len = raw
        .chars()
        .take_while(|ch| ch.is_ascii_hexdigit())
        .map(char::len_utf8)
        .sum::<usize>();
    if hex_len != 3 && hex_len != 6 {
        return None;
    }
    let end = start + 1 + hex_len;
    if source
        .get(end..)
        .and_then(|tail| tail.chars().next())
        .is_some_and(|ch| ch.is_ascii_hexdigit())
    {
        return None;
    }
    let label = source[start..end].to_owned();
    let mut digits = source[start + 1..end].to_owned();
    if digits.len() == 3 {
        digits = digits.chars().flat_map(|ch| [ch, ch]).collect();
    }
    let red = u8::from_str_radix(&digits[0..2], 16).ok()?;
    let green = u8::from_str_radix(&digits[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&digits[4..6], 16).ok()?;
    Some((label, rust_format_srgb(red, green, blue), end))
}

pub(crate) fn rust_parse_rgb_color(source: &str, start: usize) -> Option<(String, String, usize)> {
    let close = source.get(start..)?.find(')')? + start;
    let label = source[start..=close].to_owned();
    let inner = &source[start + 4..close];
    let parts: Vec<&str> = if inner.contains(',') {
        inner.split(',').map(str::trim).collect()
    } else {
        inner.split_whitespace().collect()
    };
    if parts.len() != 3 {
        return None;
    }
    let red = rust_parse_css_channel(parts[0])?;
    let green = rust_parse_css_channel(parts[1])?;
    let blue = rust_parse_css_channel(parts[2])?;
    Some((label, rust_format_srgb(red, green, blue), close + 1))
}

pub(crate) fn rust_parse_css_channel(value: &str) -> Option<u8> {
    let channel = value.parse::<u16>().ok()?;
    u8::try_from(channel).ok()
}

pub(crate) fn rust_starts_with_ascii_case_insensitive(source: &str, start: usize, needle: &str) -> bool {
    source
        .get(start..start.saturating_add(needle.len()))
        .is_some_and(|value| value.eq_ignore_ascii_case(needle))
}

pub(crate) fn rust_ascii_word_end(source: &str, start: usize) -> usize {
    let mut end = start;
    for ch in source[start..].chars() {
        if !ch.is_ascii_alphabetic() {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

pub(crate) fn rust_css_named_color(name: &str) -> Option<(u8, u8, u8)> {
    match name.to_ascii_lowercase().as_str() {
        "black" => Some((0, 0, 0)),
        "blue" => Some((0, 0, 255)),
        "cyan" => Some((0, 255, 255)),
        "fuchsia" => Some((255, 0, 255)),
        "gray" => Some((128, 128, 128)),
        "green" => Some((0, 128, 0)),
        "grey" => Some((128, 128, 128)),
        "lime" => Some((0, 255, 0)),
        "magenta" => Some((255, 0, 255)),
        "red" => Some((255, 0, 0)),
        "white" => Some((255, 255, 255)),
        "yellow" => Some((255, 255, 0)),
        _ => None,
    }
}

pub(crate) fn rust_format_srgb(red: u8, green: u8, blue: u8) -> String {
    format!("srgb({red},{green},{blue},1)")
}

pub(crate) fn rust_changed_color_evidence(
    old_tokens: &[(String, String, (usize, usize))],
    new_tokens: &[(String, String, (usize, usize))],
) -> Vec<RustColorEvidence> {
    if old_tokens.len() != new_tokens.len() {
        return Vec::new();
    }
    let mut result = Vec::new();
    for (old, new) in old_tokens.iter().zip(new_tokens) {
        if old.1 != new.1 {
            return Vec::new();
        }
        if old.0 != new.0 {
            result.push(RustColorEvidence {
                old_label: old.0.clone(),
                new_label: new.0.clone(),
                canonical: old.1.clone(),
                old_span: old.2,
                new_span: new.2,
            });
        }
    }
    result
}

pub(crate) fn rust_labels_from_change_values(changes: &[Value], key: &str) -> Vec<String> {
    rust_unique_strings(
        changes
            .iter()
            .filter_map(|change| rust_change_node(change, key))
            .flat_map(|node| {
                let mut labels = Vec::new();
                rust_collect_labels(&node, &mut labels);
                labels
            })
            .collect(),
    )
}

pub(crate) fn rust_node_ids_from_change_values(changes: &[Value], key: &str) -> Option<Vec<String>> {
    let ids = rust_unique_strings(
        changes
            .iter()
            .filter_map(|change| rust_change_node(change, key))
            .flat_map(|node| {
                let mut ids = Vec::new();
                rust_collect_node_ids(&node, &mut ids);
                ids
            })
            .collect(),
    );
    (!ids.is_empty()).then_some(ids)
}

pub(crate) fn rust_all_node_ids_with_root(root: &SemanticNode) -> Vec<String> {
    let mut ids = Vec::new();
    rust_collect_node_ids(root, &mut ids);
    ids
}

pub(crate) fn rust_collect_labels(node: &SemanticNode, labels: &mut Vec<String>) {
    if !node.label.is_empty() {
        labels.push(node.label.clone());
    }
    for child in &node.children {
        rust_collect_labels(child, labels);
    }
}

pub(crate) fn rust_collect_node_ids(node: &SemanticNode, ids: &mut Vec<String>) {
    ids.push(node.id.clone());
    for child in &node.children {
        rust_collect_node_ids(child, ids);
    }
}

pub(crate) fn rust_unique_strings(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}

pub(crate) fn rust_source_span_offsets(source: &str, position: &NodePosition) -> Option<(usize, usize)> {
    let offsets = recent_line_offsets(source);
    let start = rust_offset_from_line_col(source, &offsets, position.start_line, position.start_col)?;
    let end = rust_offset_from_line_col(source, &offsets, position.end_line, position.end_col)?;
    (start <= end).then_some((start, end))
}

/// `rust_line_offsets` of the last few sources. Many passes ask for one node after another, and
/// for a file of 280 KB that read the file again for each of its ninety thousand nodes. A source is
/// recognised by its text, so another one is never given the lines of this one.
pub(crate) fn recent_line_offsets(source: &str) -> std::rc::Rc<Vec<usize>> {
    type Recent = std::cell::RefCell<std::collections::VecDeque<(String, std::rc::Rc<Vec<usize>>)>>;
    thread_local!(static RECENT: Recent = const { std::cell::RefCell::new(std::collections::VecDeque::new()) });
    /// The old and the new side.
    const KEPT: usize = 2;
    if source.len() < 1024 {
        return std::rc::Rc::new(rust_line_offsets(source));
    }
    RECENT.with(|recent| {
        let mut recent = recent.borrow_mut();
        if let Some((_, offsets)) = recent.iter().find(|(known, _)| known == source) {
            return offsets.clone();
        }
        let offsets = std::rc::Rc::new(rust_line_offsets(source));
        recent.push_front((source.to_owned(), offsets.clone()));
        recent.truncate(KEPT);
        offsets
    })
}

pub(crate) fn rust_line_offsets(source: &str) -> Vec<usize> {
    std::iter::once(0).chain(source.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(at, _)| at + 1)).collect()
}

pub(crate) fn rust_offset_from_line_col(source: &str, offsets: &[usize], line: u32, col: u32) -> Option<usize> {
    let line = line as usize;
    let start = *offsets.get(line)?;
    // Columns are UTF-8 byte offsets within the line's content, excluding CRLF.
    // Keep original line starts so multiline spans still include every newline byte.
    let end = if let Some(next) = offsets.get(line.checked_add(1)?) {
        let end = next.checked_sub(1)?;
        if end > start && source.as_bytes()[end - 1] == b'\r' { end - 1 } else { end }
    } else {
        source.len()
    };
    let offset = start.checked_add(col as usize)?;
    (offset <= end && source.is_char_boundary(offset)).then_some(offset)
}

/// Style evidence must name unchanged matched calls, never surviving semantic edits.
pub(crate) fn python_call_layout_groups(
    matching: &[MatchPair<'_>], old_source: &str, new_source: &str,
) -> Vec<Value> {
    matching.iter().filter_map(|pair| {
        let old = pair.old_node;
        let new = pair.new_node;
        if old.node_type != "call" || new.node_type != "call"
            || old.structural_hash != new.structural_hash { return None; }
        let (os, oe) = rust_source_span_offsets(old_source, &old.position)?;
        let (ns, ne) = rust_source_span_offsets(new_source, &new.position)?;
        let old_text = old_source.get(os..oe)?;
        let new_text = new_source.get(ns..ne)?;
        // Exact semantic-tree equality includes literal contents. Different source
        // spans of the same call then supply layout evidence, including trailing commas.
        if old_text == new_text { return None; }
        Some(json!({
            "kind":"IGNORED_STYLE", "raw_change_indices":[],
            "old_labels":node_labels(Some(old)), "new_labels":node_labels(Some(new)),
            "old_node_ids":[old.id], "new_node_ids":[new.id], "confidence":1.0,
            "rule_id":"python.formatting.call_wrapping_equivalence",
            "metadata":{"reason":"Matched call has an unchanged semantic tree and changed source layout.",
                "old_position":old.position, "new_position":new.position, "evidence":"matched_call_source"}
        }))
    }).collect()
}

pub(crate) fn add_compact_superseded_group_for_refactorings(
    changes: &[ChangeDraft<'_>],
    finalization: &mut PythonReviewFinalization,
) {
    let refactoring_count = changes
        .iter()
        .filter(|change| change.change_type == "REFACTORING")
        .count();
    if refactoring_count == 0 {
        return;
    }
    let old_labels: Vec<String> = changes
        .iter()
        .filter(|change| change.change_type == "REFACTORING")
        .flat_map(|change| node_labels(change.old_node))
        .take(16)
        .collect();
    let new_labels: Vec<String> = changes
        .iter()
        .filter(|change| change.change_type == "REFACTORING")
        .flat_map(|change| node_labels(change.new_node))
        .take(16)
        .collect();
    finalization.change_groups.push(json!({
        "kind": "NOISE_SUPPRESSED",
        "raw_change_indices": [],
        "old_labels": old_labels,
        "new_labels": new_labels,
        "old_node_ids": [],
        "new_node_ids": [],
        "confidence": 0.82,
        "rule_id": "presentation.compact_superseded_meaningful_group",
        "metadata": {
            "reason": "refactoring_groups_replace_lower_level_meaningful_changes",
            "suppressed_count": refactoring_count,
        },
    }));
}

pub(crate) fn apply_python_literal_invariances(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
    finalization: &mut PythonReviewFinalization,
    language: &str,
) {
    let first_literal_group = finalization.change_groups.len();
    if language == "python" {
        for (group, ignored) in literal_values::drop_respellings(changes, old_tree, old_source, new_source, language) {
            finalization.change_groups.push(group);
            finalization.ignored_style_changes.push(ignored);
        }
    }
    let mut remove_indices = HashSet::new();
    let mut covered_literal_labels = HashSet::new();
    for (idx, change) in changes.iter().enumerate() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        if let (Some(old),Some(new)) = (change.old_node,change.new_node) {
            if (!old.children.is_empty() || !new.children.is_empty())
                && opaque_payload::changed(old,new,old_source,new_source,language) {
                continue;
            }
        }
        if let Some(group) = integer_literal_equivalence_group(change) {
            collect_literal_pair_labels(change, "integer", &mut covered_literal_labels);
            remove_indices.insert(idx);
            finalization.change_groups.push(group.0);
            finalization.ignored_style_changes.push(group.1);
            continue;
        }
        if let Some(group) = string_literal_equivalence_group(change, old_source, new_source, language) {
            collect_literal_pair_labels(change, "string", &mut covered_literal_labels);
            remove_indices.insert(idx);
            finalization.change_groups.push(group.0);
            finalization.ignored_style_changes.push(group.1);
        }
    }
    for (old_idx, new_idx, group, ignored) in
        literal_add_delete_equivalence_groups(changes, old_source, new_source, language)
    {
        remove_indices.insert(old_idx);
        remove_indices.insert(new_idx);
        collect_invariance_group_labels(&group, &mut covered_literal_labels);
        finalization.change_groups.push(group);
        finalization.ignored_style_changes.push(ignored);
    }
    if let Some((group, ignored)) =
        source_string_quote_equivalence_group(old_tree, new_tree, old_source, new_source, language)
    {
        if !finalization.change_groups.iter().any(|item| {
            item.get("rule_id").and_then(Value::as_str)
                == Some("core.string_literal.decoded_value.safe")
        }) {
            collect_invariance_group_labels(&group, &mut covered_literal_labels);
            finalization.change_groups.push(group);
            finalization.ignored_style_changes.push(ignored);
        }
    }
    if language == "python" {
        // A value occurring elsewhere in the file cannot own this edit. In
        // particular, a quote-only proof for 'plain' must not erase an independent
        // 'plain' -> b'plain' change through their formerly shared decoded label.
        let mut covered_old_ids = HashSet::new();
        let mut covered_new_ids = HashSet::new();
        for group in &finalization.change_groups[first_literal_group..] {
            for (key, covered) in [("old_node_ids", &mut covered_old_ids),
                                   ("new_node_ids", &mut covered_new_ids)] {
                if let Some(ids) = group.get(key).and_then(Value::as_array) {
                    covered.extend(ids.iter().filter_map(Value::as_str));
                }
            }
        }
        for (idx, change) in changes.iter().enumerate() {
            let covered = match change.change_type {
                "DELETION" => change.old_node.is_some_and(|node| covered_old_ids.contains(node.id.as_str())),
                "ADDITION" => change.new_node.is_some_and(|node| covered_new_ids.contains(node.id.as_str())),
                _ => false,
            };
            if covered { remove_indices.insert(idx); }
        }
    } else if !covered_literal_labels.is_empty() {
        for (idx, change) in changes.iter().enumerate() {
            if !matches!(change.change_type, "ADDITION" | "DELETION") {
                continue;
            }
            let Some(node) = change.old_node.or(change.new_node) else {
                continue;
            };
            if !matches!(node.node_type.as_str(), "integer" | "string") {
                continue;
            }
            let mut labels = vec![node.label.clone()];
            if let Some(decoded) = decode_simple_python_string(&node.label) {
                labels.push(decoded);
            }
            if labels
                .iter()
                .any(|label| covered_literal_labels.contains(label))
            {
                remove_indices.insert(idx);
            }
        }
    }
    if remove_indices.is_empty() {
        return;
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !remove_indices.contains(&index);
        index += 1;
        keep
    });
    if changes.is_empty() {
        finalization.is_style_only = false;
    }
}

pub(crate) fn collect_literal_pair_labels(
    change: &ChangeDraft<'_>,
    node_type: &str,
    labels: &mut HashSet<String>,
) {
    if let Some((old_node, new_node)) = first_literal_pair(change, node_type) {
        labels.insert(old_node.label.clone());
        labels.insert(new_node.label.clone());
        if let Some(decoded) = decode_simple_python_string(&old_node.label) {
            labels.insert(decoded);
        }
        if let Some(decoded) = decode_simple_python_string(&new_node.label) {
            labels.insert(decoded);
        }
    }
}

pub(crate) fn collect_invariance_group_labels(group: &Value, labels: &mut HashSet<String>) {
    for key in ["old_labels", "new_labels"] {
        if let Some(items) = group.get(key).and_then(Value::as_array) {
            for item in items.iter().filter_map(Value::as_str) {
                labels.insert(item.to_owned());
            }
        }
    }
    if let Some(metadata) = group.get("metadata").and_then(Value::as_object) {
        for key in ["old_label", "new_label"] {
            if let Some(label) = metadata.get(key).and_then(Value::as_str) {
                labels.insert(label.to_owned());
                if let Some(decoded) = decode_simple_python_string(label) {
                    labels.insert(decoded);
                }
            }
        }
    }
}

pub(crate) fn integer_literal_equivalence_group(
    change: &ChangeDraft<'_>,
) -> Option<(Value, Value)> {
    let (old_node, new_node) = first_literal_pair(change, "integer")?;
    let old_canonical = canonical_integer_literal(&old_node.label)?;
    let new_canonical = canonical_integer_literal(&new_node.label)?;
    if old_canonical != new_canonical || old_node.label == new_node.label {
        return None;
    }
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [old_node.label],
        "new_labels": [new_node.label],
        "old_node_ids": [old_node.id],
        "new_node_ids": [new_node.id],
        "confidence": 1.0,
        "rule_id": "core.integer_literal.canonical_value.safe",
        "metadata": {
            "canonical_old": format!("int({old_canonical})"),
            "canonical_new": format!("int({new_canonical})"),
            "old_label": old_node.label,
            "new_label": new_node.label,
        },
    });
    let ignored = json!({
        "language": "python",
        "rule_id": "core.integer_literal.canonical_value.safe",
        "reason": "Integer literal spelling changed but canonical value is equal.",
        "old_label": old_node.label,
        "new_label": new_node.label,
    });
    Some((group, ignored))
}

pub(crate) fn string_literal_equivalence_group(
    change: &ChangeDraft<'_>,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Option<(Value, Value)> {
    let (old_node, new_node) = first_literal_pair(change, "string")?;
    let old_span = rust_source_span_offsets(old_source, &old_node.position)?;
    let new_span = rust_source_span_offsets(new_source, &new_node.position)?;
    let old_raw = source_slice(old_source, &old_node.position)?;
    let new_raw = source_slice(new_source, &new_node.position)?;
    let (old_decoded, new_decoded) = literal_equivalent_values(old_raw, new_raw, language)?;
    if old_decoded != new_decoded || old_raw == new_raw {
        return None;
    }
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [old_decoded],
        "new_labels": [new_decoded],
        "old_node_ids": [old_node.id],
        "new_node_ids": [new_node.id],
        "confidence": 1.0,
        "rule_id": "core.string_literal.decoded_value.safe",
        "metadata": {
            "canonical_old": format!("string({old_decoded})"),
            "canonical_new": format!("string({new_decoded})"),
            "old_label": old_raw,
            "new_label": new_raw,
            "evidence_depth": "source_span",
            "old_span": [old_span.0, old_span.1],
            "new_span": [new_span.0, new_span.1],
        },
    });
    let ignored = json!({
        "language": "python",
        "rule_id": "core.string_literal.decoded_value.safe",
        "reason": "String quote spelling changed but decoded value is equal.",
        "old_label": old_raw,
        "new_label": new_raw,
    });
    Some((group, ignored))
}

pub(crate) fn literal_add_delete_equivalence_groups(
    changes: &[ChangeDraft<'_>],
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Vec<(usize, usize, Value, Value)> {
    let mut result = Vec::new();
    let mut used_deletions = HashSet::new();
    let mut used_additions = HashSet::new();
    for (old_idx, deletion) in changes.iter().enumerate() {
        if deletion.change_type != "DELETION" || used_deletions.contains(&old_idx) {
            continue;
        }
        let Some(old_node) = deletion.old_node else {
            continue;
        };
        for (new_idx, addition) in changes.iter().enumerate() {
            if addition.change_type != "ADDITION" || used_additions.contains(&new_idx) {
                continue;
            }
            let Some(new_node) = addition.new_node else {
                continue;
            };
            if old_node.node_type != new_node.node_type {
                continue;
            }
            let pair = match old_node.node_type.as_str() {
                "integer" => {
                    integer_literal_equivalence_values(old_node, new_node)
                }
                "string" => string_literal_equivalence_values(
                    old_node, new_node, old_source, new_source, language,
                ),
                _ => None,
            };
            let Some((group, ignored)) = pair else {
                continue;
            };
            used_deletions.insert(old_idx);
            used_additions.insert(new_idx);
            result.push((old_idx, new_idx, group, ignored));
            break;
        }
    }
    result
}

pub(crate) fn integer_literal_equivalence_values(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
) -> Option<(Value, Value)> {
    let old_canonical = canonical_integer_literal(&old_node.label)?;
    let new_canonical = canonical_integer_literal(&new_node.label)?;
    if old_canonical != new_canonical || old_node.label == new_node.label {
        return None;
    }
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [old_node.label],
        "new_labels": [new_node.label],
        "old_node_ids": [old_node.id],
        "new_node_ids": [new_node.id],
        "confidence": 1.0,
        "rule_id": "core.integer_literal.canonical_value.safe",
        "metadata": {
            "canonical_old": format!("int({old_canonical})"),
            "canonical_new": format!("int({new_canonical})"),
            "old_label": old_node.label,
            "new_label": new_node.label,
        },
    });
    let ignored = json!({
        "language": "python",
        "rule_id": "core.integer_literal.canonical_value.safe",
        "reason": "Integer literal spelling changed but canonical value is equal.",
        "old_label": old_node.label,
        "new_label": new_node.label,
    });
    Some((group, ignored))
}

pub(crate) fn string_literal_equivalence_values(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Option<(Value, Value)> {
    let old_span = rust_source_span_offsets(old_source, &old_node.position)?;
    let new_span = rust_source_span_offsets(new_source, &new_node.position)?;
    let old_raw = source_slice(old_source, &old_node.position)?;
    let new_raw = source_slice(new_source, &new_node.position)?;
    let (old_decoded, new_decoded) = literal_equivalent_values(old_raw, new_raw, language)?;
    if old_decoded != new_decoded || old_raw == new_raw {
        return None;
    }
    Some(string_literal_equivalence_payload(
        old_node,
        new_node,
        old_span,
        new_span,
        old_raw,
        new_raw,
        &old_decoded,
        &new_decoded,
    ))
}

pub(crate) fn source_string_quote_equivalence_group(
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> Option<(Value, Value)> {
    if old_source == new_source {
        return None;
    }
    let old_literals = source_string_literals(old_tree, old_source);
    let new_by_id: HashMap<&str, (&SemanticNode, String, String)> =
        source_string_literals(new_tree, new_source)
            .into_iter()
            .map(|(node, raw, decoded)| (node.id.as_str(), (node, raw, decoded)))
            .collect();
    for (old_node, old_raw, _) in old_literals {
        let Some((new_node, new_raw, _)) = new_by_id.get(old_node.id.as_str()) else {
            continue;
        };
        if old_raw == new_raw.as_str() { continue; }
        if let Some((old_decoded, new_decoded)) = literal_equivalent_values(&old_raw, new_raw, language) {
            return Some(string_literal_equivalence_payload(
                old_node,
                *new_node,
                rust_source_span_offsets(old_source, &old_node.position)?,
                rust_source_span_offsets(new_source, &new_node.position)?,
                &old_raw,
                new_raw,
                &old_decoded,
                &new_decoded,
            ));
        }
    }
    None
}

pub(crate) fn string_literal_equivalence_payload(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
    old_span: (usize, usize),
    new_span: (usize, usize),
    old_raw: &str,
    new_raw: &str,
    old_decoded: &str,
    new_decoded: &str,
) -> (Value, Value) {
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": [],
        "old_labels": [old_decoded],
        "new_labels": [new_decoded],
        "old_node_ids": [old_node.id],
        "new_node_ids": [new_node.id],
        "confidence": 1.0,
        "rule_id": "core.string_literal.decoded_value.safe",
        "metadata": {
            "canonical_old": format!("string({old_decoded})"),
            "canonical_new": format!("string({new_decoded})"),
            "old_label": old_raw,
            "new_label": new_raw,
            "evidence_depth": "source_span",
            "old_span": [old_span.0, old_span.1],
            "new_span": [new_span.0, new_span.1],
        },
    });
    let ignored = json!({
        "language": "python",
        "rule_id": "core.string_literal.decoded_value.safe",
        "reason": "String quote spelling changed but decoded value is equal.",
        "old_label": old_raw,
        "new_label": new_raw,
    });
    (group, ignored)
}

pub(crate) fn first_literal_pair<'a>(
    change: &'a ChangeDraft<'a>,
    node_type: &str,
) -> Option<(&'a SemanticNode, &'a SemanticNode)> {
    let old_node = change.old_node?;
    let new_node = change.new_node?;
    if old_node.node_type == node_type && new_node.node_type == node_type {
        return Some((old_node, new_node));
    }
    let new_by_id = all_descendant_node_refs_by_id(new_node);
    for old_descendant in old_node.descendants() {
        if old_descendant.node_type != node_type {
            continue;
        }
        if let Some(new_descendant) = new_by_id.get(old_descendant.id.as_str()) {
            if new_descendant.node_type == node_type {
                return Some((old_descendant, *new_descendant));
            }
        }
    }
    None
}

pub(crate) fn canonical_integer_literal(label: &str) -> Option<String> {
    let normalized = label.replace('_', "");
    if normalized.chars().all(|ch| ch.is_ascii_digit()) {
        Some(normalized)
    } else {
        None
    }
}

pub(crate) fn source_slice<'a>(source: &'a str, position: &NodePosition) -> Option<&'a str> {
    // Literal equivalence uses a deliberately single-line decoder. Coordinate
    // conversion must not expand which Python literal forms it can certify.
    if position.start_line != position.end_line {
        return None;
    }
    let (start, end) = rust_source_span_offsets(source, position)?;
    source.get(start..end)
}

/// Native Python proofs retain runtime type and escape interpretation. Other
/// language routes keep their existing decoder until their own contracts change.
fn literal_equivalent_values(old: &str, new: &str, language: &str) -> Option<(String, String)> {
    if language == "python" {
        return python_literals::equivalent_values(old, new);
    }
    let old = decode_simple_python_string(old)?;
    let new = decode_simple_python_string(new)?;
    (old == new).then_some((old, new))
}

pub(crate) fn decode_simple_python_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 2 {
        return None;
    }
    let quote_start = trimmed
        .char_indices()
        .find_map(|(idx, ch)| matches!(ch, '\'' | '"').then_some(idx))?;
    let prefix = &trimmed[..quote_start];
    if prefix.chars().any(|ch| matches!(ch, 'f' | 'F')) {
        return None;
    }
    if !prefix
        .chars()
        .all(|ch| matches!(ch, 'r' | 'R' | 'u' | 'U' | 'b' | 'B'))
    {
        return None;
    }
    let literal = &trimmed[quote_start..];
    let mut chars = literal.chars();
    let first = chars.next()?;
    let last = literal.chars().last()?;
    if !matches!(first, '\'' | '"') || first != last {
        return None;
    }
    Some(literal[1..literal.len() - 1].to_owned())
}

pub(crate) fn dedup_preserve(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values.into_iter().filter(|v| seen.insert(v.clone())).collect()
}

/// The formatting-equivalence IGNORED_STYLE rule for a language (port of
/// `_STYLE_RULE_BY_LANGUAGE` + `_STYLE_RULE_METADATA`, presentation.py). Returns
/// (rule_id, explanation, equivalence_kind, risk). Only csharp is finalize-routed today;
/// python/javascript share the family but run on other paths.
pub(crate) fn formatting_equivalence_rule(
    language: &str,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match language {
        "csharp" => Some((
            "csharp.formatting.initializer_query_output_wrapping_equivalence",
            "Formatting-only C# initializer, LINQ query, and output-call wrapper churn was \
             ignored because the review-level semantic changes are already represented by \
             more precise changes.",
            "syntactic_trivia",
            "amber",
        )),
        _ => None,
    }
}

/// Port of `_style_context_groups_from_final_changes` + `_style_groups_from_suppression`
/// (presentation.py) for the finalize-routed path (issue #57 Root B). When the surviving
/// MODIFICATIONs carry a csharp formatting anchor — an `order_by_clause` modification or a
/// format-string label — the formatter's initializer/LINQ/output wrapper churn was
/// compacted away, so emit an IGNORED_STYLE group recording that, alongside the precise
/// MEANINGFUL changes. Returns (group_json, ignored_entry_json). Provenance is
/// "suppression" (issue #51): relabelled suppression residue, never an equivalence PROOF —
/// it must not let a zero-change diff claim style-only.
pub(crate) fn formatting_equivalence_group_drafts(
    changes: &[ChangeDraft<'_>],
    language: &str,
) -> Option<(Value, Value)> {
    let (rule_id, explanation, equivalence_kind, risk) = formatting_equivalence_rule(language)?;
    let mods: Vec<(usize, &ChangeDraft)> = changes
        .iter()
        .enumerate()
        .filter(|(_, change)| {
            change.change_type == "MODIFICATION"
                && change.old_node.is_some()
                && change.new_node.is_some()
        })
        .collect();
    if mods.is_empty() {
        return None;
    }
    let has_anchor = mods.iter().any(|(_, change)| {
        [change.old_node, change.new_node]
            .into_iter()
            .flatten()
            .any(|node| node.node_type == "order_by_clause")
    }) || mods.iter().any(|(_, change)| {
        [change.old_node, change.new_node]
            .into_iter()
            .flatten()
            .any(|node| {
                node_labels(Some(node))
                    .iter()
                    .any(|label| label.contains("{0}") || label.contains("Name:"))
            })
    });
    if !has_anchor {
        return None;
    }
    let raw_indices: Vec<usize> = mods.iter().map(|(idx, _)| *idx).collect();
    let mut old_labels = Vec::new();
    let mut new_labels = Vec::new();
    let mut old_ids = Vec::new();
    let mut new_ids = Vec::new();
    for (_, change) in &mods {
        old_labels.extend(node_labels(change.old_node));
        new_labels.extend(node_labels(change.new_node));
        old_ids.extend(node_ids(change.old_node));
        new_ids.extend(node_ids(change.new_node));
    }
    let old_labels = dedup_preserve(old_labels);
    let new_labels = dedup_preserve(new_labels);
    let old_ids = dedup_preserve(old_ids);
    let new_ids = dedup_preserve(new_ids);
    let source_rule_ids = json!(["presentation.csharp.style_context_anchor"]);
    let group = json!({
        "kind": "IGNORED_STYLE",
        "raw_change_indices": raw_indices,
        "old_labels": old_labels,
        "new_labels": new_labels,
        "old_node_ids": old_ids,
        "new_node_ids": new_ids,
        "confidence": 0.7,
        "rule_id": rule_id,
        "metadata": {
            "index_space": "mixed",
            "source_group_count": 1,
            "source_rule_ids": source_rule_ids,
            "reason": explanation,
            "equivalence_kind": equivalence_kind,
            "risk": risk,
            "language": language,
        },
    });
    let ignored = json!({
        "language": language,
        "rule_id": rule_id,
        "reason": explanation,
        "equivalence_kind": equivalence_kind,
        "risk": risk,
        "provenance": "suppression",
        "source_group_count": 1,
        "source_rule_ids": source_rule_ids,
        "old_labels": old_labels,
        "new_labels": new_labels,
        "old_node_ids": old_ids,
        "new_node_ids": new_ids,
    });
    Some((group, ignored))
}


#[cfg(test)]
mod css_value_scope_tests {
    use super::*;

    #[test]
    fn css_colors_are_only_canonicalized_as_property_values() {
        let canonical = |s| rust_canonicalize_css_colors(s).0;
        assert_eq!(canonical("a{color:red}"), canonical("a{color:#ff0000}"));
        assert_eq!(canonical("a{background:rgb(255, 0, 0)}"), canonical("a{background:red}"));
        for (old, new) in [
            (".red{color:red}", ".RED{color:red}"),
            ("#abc{color:red}", "#aabbcc{color:red}"),
            ("a{content:\"red\"}", "a{content:\"RED\"}"),
            ("a{--theme:red}", "a{--theme:RED}"),
            ("a{animation-name:red}", "a{animation-name:RED}"),
            ("a{background:url(red)}", "a{background:url(RED)}"),
            ("x { --theme: { color: red; }; }", "x { --theme: { color: #f00; }; }"),
            ("a { --theme: (x; color: red;); }", "a { --theme: (x; color: #f00;); }"),
            ("a { --theme: [x; color: red;]; }", "a { --theme: [x; color: #f00;]; }"),
        ] {
            assert_ne!(canonical(old), canonical(new), "{old} versus {new}");
        }
    }
}

#[cfg(test)]
mod source_evidence_integrity_tests {
    use super::*;

    fn position(sl: u32, sc: u32, el: u32, ec: u32) -> NodePosition {
        NodePosition { start_line: sl, start_col: sc, end_line: el, end_col: ec }
    }

    fn node(id: &str, pos: NodePosition) -> SemanticNode {
        serde_json::from_value(json!({"id":id,"node_type":"string","label":"same",
            "structural_hash":"same","position":pos,"children":[]})).unwrap()
    }

    #[test]
    fn source_offsets_validate_rows_columns_and_utf8_boundaries() {
        let source = "é\r\n雪\nlast";
        assert_eq!(rust_source_span_offsets(source, &position(1,0,1,3)), Some((4,7)));
        assert_eq!(rust_source_span_offsets(source, &position(0,0,1,3)), Some((0,7)));
        for pos in [position(0,1,0,2), position(1,0,1,2), position(0,0,0,5),
            position(0,0,0,3), position(7,0,7,0), position(2,4,2,3), position(1,u32::MAX,1,u32::MAX)] {
            assert!(rust_source_span_offsets(source, &pos).is_none(), "invalid position accepted: {pos:?}");
        }
        assert_eq!(rust_source_span_offsets("x\n", &position(1,0,1,0)), Some((2,2)));
        assert_eq!(rust_source_span_offsets("", &position(0,0,0,0)), Some((0,0)));
    }

    #[test]
    fn multiline_offsets_preserve_crlf_without_expanding_literal_proofs() {
        let source = "// é\r\nvalue = \"\"\"雪\r\nline\"\"\"\r\n";
        let pos = position(1,8,2,7);
        let (start, end) = rust_source_span_offsets(source, &pos).unwrap();
        assert_eq!(source.get(start..end), Some("\"\"\"雪\r\nline\"\"\""));
        assert!(source_slice(source, &pos).is_none());
    }

    #[test]
    fn literal_evidence_producers_report_full_offsets_after_unicode_crlf() {
        let old_source = "// é\r\nvalue = '雪'\r\n";
        let new_source = "// 雪雪\r\nvalue = \"雪\"\r\n";
        let old = node("s", position(1,8,1,13));
        let new = node("s", position(1,8,1,13));
        let change = ChangeDraft { change_type:"MODIFICATION", old_node:Some(&old), new_node:Some(&new),
            old_index:None, new_index:None, confidence:1.0, description:String::new(), refactoring_kind:None, text_diff:None };
        let modification = string_literal_equivalence_group(&change, old_source, new_source, "python")
            .expect("multiline equivalent literal evidence").0;
        let pair = string_literal_equivalence_values(&old, &new, old_source, new_source, "python")
            .expect("multiline add/delete evidence").0;
        for group in [modification, pair] {
            assert_eq!(group["metadata"]["old_span"], json!([15,20]));
            assert_eq!(group["metadata"]["new_span"], json!([19,24]));
            assert_eq!(group["raw_change_indices"], json!([]));
        }
    }

    #[test]
    fn integer_invariance_producers_own_no_removed_changes() {
        let mut old = node("i", position(0,0,0,2));
        old.node_type = "integer".to_owned();
        old.label = "1_0".to_owned();
        let mut new = old.clone();
        new.label = "10".to_owned();
        let (_, groups, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old,"new_node":new})], "1_0", "10", "python");
        assert_eq!(groups[0]["raw_change_indices"], json!([]));
        let change = ChangeDraft { change_type:"MODIFICATION", old_node:Some(&old), new_node:Some(&new),
            old_index:None, new_index:None, confidence:1.0, description:String::new(), refactoring_kind:None, text_diff:None };
        assert_eq!(integer_literal_equivalence_group(&change).unwrap().0["raw_change_indices"], json!([]));
        assert_eq!(integer_literal_equivalence_values(&old, &new).unwrap().0["raw_change_indices"], json!([]));
    }

    #[test]
    fn literal_invariance_producer_owns_no_removed_change() {
        let old = node("s", position(0,0,0,3));
        let new = node("s", position(0,0,0,3));
        let (kept, groups, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old,"new_node":new})], "'x'", "\"x\"", "python");
        assert!(kept.is_empty());
        assert_eq!(groups[0]["raw_change_indices"], json!([]));
        assert_eq!(groups[0]["old_node_ids"], json!(["s"]));
        assert_eq!(groups[0]["metadata"]["index_space"], "invariance_input");
    }

    #[test]
    fn nested_literal_equivalence_keeps_unrelated_identifier_delta() {
        let mut old_literal = node("n", position(0, 0, 0, 2));
        old_literal.node_type = "integer".to_owned();
        old_literal.label = "10".to_owned();
        let mut new_literal = old_literal.clone();
        new_literal.label = "0xa".to_owned();
        let mut old_name = node("name", position(0, 3, 0, 7));
        old_name.node_type = "identifier".to_owned();
        old_name.label = "safe".to_owned();
        let mut new_name = old_name.clone();
        new_name.label = "danger".to_owned();
        let mut old_parent = node("root", position(0, 0, 0, 7));
        old_parent.node_type = "function_definition".to_owned();
        old_parent.children = vec![old_literal, old_name];
        let mut new_parent = old_parent.clone();
        new_parent.position = position(0, 0, 0, 10);
        new_parent.children = vec![new_literal, new_name];

        let (kept, groups, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old_parent,"new_node":new_parent})],
            "10 safe", "0xa danger", "python");
        assert_eq!(kept.len(), 1, "parent modification carries the identifier change");
        assert!(groups.is_empty(), "literal equivalence cannot consume the enclosing change");

        let mut hash_only_name = old_parent.children[1].clone();
        hash_only_name.structural_hash = "changed-hash".to_owned();
        hash_only_name.facts = Some(json!({"semantic_value":"changed"}));
        hash_only_name.position = position(0, 4, 0, 8);
        let mut hash_only_parent = old_parent.clone();
        hash_only_parent.position = position(0, 0, 0, 8);
        hash_only_parent.children = vec![new_parent.children[0].clone(), hash_only_name];
        let (kept, _, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old_parent,"new_node":hash_only_parent})],
            "10 safe", "0xa safe", "python");
        assert_eq!(kept.len(), 1, "paired sibling hash/facts delta must remain visible");

        let mut old_facts_parent = old_parent.clone();
        old_facts_parent.facts = Some(json!({"semantic_value":"before"}));
        let mut new_facts_parent = old_facts_parent.clone();
        new_facts_parent.facts = Some(json!({"semantic_value":"after"}));
        new_facts_parent.position = position(0, 0, 0, 8);
        new_facts_parent.children[0] = new_parent.children[0].clone();
        new_facts_parent.children[1].position = position(0, 4, 0, 8);
        let (kept, _, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old_facts_parent,"new_node":new_facts_parent})],
            "10 safe", "0xa safe", "python");
        assert_eq!(kept.len(), 1, "parent facts delta must remain visible");

        let mut old_intermediate = node("args", position(0, 1, 0, 11));
        old_intermediate.node_type = "argument_list".to_owned();
        old_intermediate.structural_hash = "old-args".to_owned();
        let mut new_intermediate = old_intermediate.clone();
        new_intermediate.structural_hash = "new-args".to_owned();
        let mut old_nested_literal = old_parent.children[0].clone();
        old_nested_literal.position = position(0, 2, 0, 4);
        let mut new_nested_literal = new_parent.children[0].clone();
        new_nested_literal.position = position(0, 2, 0, 5);
        let mut old_nested_name = old_parent.children[1].clone();
        old_nested_name.position = position(0, 6, 0, 10);
        let mut new_nested_name = old_nested_name.clone();
        new_nested_name.position = position(0, 7, 0, 11);
        old_intermediate.children = vec![old_nested_literal, old_nested_name];
        new_intermediate.children = vec![new_nested_literal, new_nested_name];
        let mut old_nested_parent = node("outer", position(0, 0, 0, 11));
        old_nested_parent.node_type = "function_definition".to_owned();
        old_nested_parent.structural_hash = "old-outer".to_owned();
        old_nested_parent.children = vec![old_intermediate];
        let mut new_nested_parent = old_nested_parent.clone();
        new_nested_parent.position = position(0, 0, 0, 12);
        new_nested_parent.structural_hash = "new-outer".to_owned();
        new_nested_parent.children = vec![new_intermediate];
        let (kept, _, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old_nested_parent,"new_node":new_nested_parent})],
            "f(10, safe)", "f(0xa; safe)", "python");
        assert_eq!(kept.len(), 1, "intermediate source-owned token delta must remain visible");
    }

    #[test]
    fn nested_literal_only_equivalence_still_suppresses_parent_draft() {
        let mut old_literal = node("n", position(0, 0, 0, 2));
        old_literal.node_type = "integer".to_owned();
        old_literal.label = "10".to_owned();
        let mut new_literal = old_literal.clone();
        new_literal.label = "0xa".to_owned();
        let mut old_parent = node("root", position(0, 0, 0, 2));
        old_parent.node_type = "argument_list".to_owned();
        old_parent.children = vec![old_literal];
        let mut new_parent = old_parent.clone();
        new_parent.children = vec![new_literal];

        let (kept, groups, _) = rust_apply_literal_equivalences(
            vec![json!({"change_type":"MODIFICATION","old_node":old_parent,"new_node":new_parent})],
            "10", "0xa", "python");
        assert!(kept.is_empty());
        assert_eq!(groups.len(), 1);
    }
}

/// Rule id recorded as `equivalence_proof` when a review's only delta is the quote
/// spelling of plain string literals (`"text"` <-> `'text'`).
pub(crate) const STRING_QUOTE_RESPELLING_RULE: &str = "core.string_literal.quote_respelling";

/// Languages whose single- and double-quoted literals are both plain strings with the
/// same value when the body holds no escape, interpolation or quote character.
fn string_quote_proof_language(language: &str) -> bool {
    matches!(language, "puppet" | "python" | "javascript" | "typescript" | "tsx"
        | "ruby" | "php" | "perl")
}

/// The body of a one-line, unprefixed `'..'` or `"..."` literal that no quoting style can
/// read differently: no backslash, interpolation sigil (`$`, `@`, `#`, `{`), backtick or
/// quote character. Anything else declines, so the proof never needs a decoder.
fn plain_quoted_body(raw: &str) -> Option<(char, &str)> {
    let first = raw.chars().next()?;
    if !matches!(first, '\'' | '"') || raw.len() < 2 || !raw.ends_with(first) {
        return None;
    }
    let body = &raw[1..raw.len() - 1];
    (!body.chars().any(|ch| matches!(ch, '\\' | '$' | '@' | '#' | '{' | '}' | '`' | '\'' | '"' | '\n' | '\r')))
        .then_some((first, body))
}

/// Whether two sources differ ONLY by the quote spelling of plain string literals (at
/// least one). Both trees must have identical shape and types, every respelled `string`
/// node must hold the same plain body under the other quote, and the text outside the
/// literal spans must be identical but for its layout and comments, so nothing the tree
/// omits is hidden by this proof.
#[cfg(test)]
pub(crate) fn string_quote_respelling_equivalent(old_tree: &SemanticNode, new_tree: &SemanticNode,
    old_source: &str, new_source: &str, language: &str) -> bool {
    literal_respelling_proof(old_tree, new_tree, old_source, new_source, language) == Some(STRING_QUOTE_RESPELLING_RULE)
}

/// Whether the new source differs from the old in its layout alone, once its literals have their
/// old spelling again. *new_pieces* is the text around them.
fn layout_differs_only(old_source: &str, old_spans: &[(usize, usize)], new_pieces: &[&str], language: &str) -> bool {
    if old_spans.len() + 1 != new_pieces.len() {
        return false;
    }
    let mut respelled = new_pieces[0].to_owned();
    for (&(start, end), piece) in old_spans.iter().zip(&new_pieces[1..]) {
        respelled.push_str(&old_source[start..end]);
        respelled.push_str(piece);
    }
    if !directives::all_unchanged(old_source, &respelled, language) {
        return false;
    }
    if language == "python" {
        let tokens = crate::live_server::python_significant_tokens;
        return matches!((tokens(old_source), tokens(&respelled)), (Ok(old), Ok(new)) if old == new);
    }
    match (opaque_payload::tokens(old_source, language), opaque_payload::tokens(&respelled, language)) {
        (Some(old), Some(new)) => old == new,
        _ => crate::unparsed_text::same_file(old_source, &respelled, language),
    }
}

/// The rule that proves two sources equal but for the spelling of literals: their quotes, or
/// also the way a number or an escape is written.
pub(crate) fn literal_respelling_proof(old_tree: &SemanticNode, new_tree: &SemanticNode,
    old_source: &str, new_source: &str, language: &str) -> Option<&'static str> {
    if old_source == new_source {
        return None;
    }
    struct Walk<'s> { old: &'s str, new: &'s str, old_spans: Vec<(usize, usize)>,
        new_spans: Vec<(usize, usize)>, respelled: usize, values: usize, language: &'s str }
    fn walk(o: &SemanticNode, n: &SemanticNode, w: &mut Walk<'_>, in_markup: bool) -> bool {
        let literals = literal_values::is_literal(o) && literal_values::is_literal(n);
        if !literals && (o.node_type != n.node_type || o.children.len() != n.children.len()) {
            return false;
        }
        if literals {
            if let (Some(a), Some(b)) = (source_slice(w.old, &o.position), source_slice(w.new, &n.position)) {
                if a != b {
                    let quotes_only = o.node_type == "string" && string_quote_proof_language(w.language)
                        && matches!((plain_quoted_body(a), plain_quoted_body(b)),
                            (Some((qa, ba)), Some((qb, bb))) if qa != qb && ba == bb);
                    if !quotes_only {
                        if !literal_values::respelled(o, n, a, b, w.language, in_markup) {
                            return false;
                        }
                        w.values += 1;
                    }
                    let (Some(sa), Some(sb)) = (rust_source_span_offsets(w.old, &o.position),
                        rust_source_span_offsets(w.new, &n.position)) else { return false };
                    w.old_spans.push(sa);
                    w.new_spans.push(sb);
                    w.respelled += 1;
                    return true;
                }
            }
        }
        if o.node_type != n.node_type || o.children.len() != n.children.len() {
            return false;
        }
        if o.children.is_empty() {
            return o.label == n.label;
        }
        let markup = o.node_type.starts_with("jsx_");
        o.children.iter().zip(&n.children).all(|(a, b)| walk(a, b, w, markup))
    }
    let mut w = Walk { old: old_source, new: new_source, old_spans: Vec::new(),
        new_spans: Vec::new(), respelled: 0, values: 0, language };
    if !walk(old_tree, new_tree, &mut w, false) || w.respelled == 0 {
        return None;
    }
    fn outside<'s>(source: &'s str, spans: &mut [(usize, usize)]) -> Option<Vec<&'s str>> {
        spans.sort_unstable();
        let (mut pieces, mut at) = (Vec::new(), 0);
        for &(start, end) in spans.iter() {
            if start < at { return None; }
            pieces.push(source.get(at..start)?);
            at = end;
        }
        pieces.push(source.get(at..)?);
        Some(pieces)
    }
    let (old_pieces, new_pieces) = (outside(old_source, &mut w.old_spans)?, outside(new_source, &mut w.new_spans)?);
    (old_pieces == new_pieces || layout_differs_only(old_source, &w.old_spans, &new_pieces, language))
        .then_some(if w.values == 0 { STRING_QUOTE_RESPELLING_RULE } else { literal_values::VALUE_RESPELLING_RULE })
}
