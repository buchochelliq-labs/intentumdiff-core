// Extracted verbatim from lib.rs (issue #85, lib.rs split round 2).
use crate::*;

pub(crate) fn sql_clause_role(node_type: &str) -> Option<&'static str> {
    Some(match node_type {
        "from" | "from_clause" => "from",
        "group_by" | "group_by_clause" => "group_by",
        "having" | "having_clause" => "having",
        "join" | "join_clause" => "join",
        "limit" | "limit_clause" => "limit",
        "order_by" | "order_by_clause" => "order_by",
        "select" | "select_clause" => "select",
        "where" | "where_clause" => "where",
        _ => return None,
    })
}

/// python query_profiles._is_generic_label (query variant).
pub(crate) fn sql_is_generic_label(label: &str, node_type: &str) -> bool {
    let text = label.trim();
    if text.is_empty() {
        return true;
    }
    let lowered = text.to_lowercase();
    lowered == node_type.to_lowercase()
        || matches!(
            lowered.as_str(),
            "binary_expression" | "dax_file" | "field" | "from" | "join" | "order_by"
                | "program" | "relation" | "select" | "select_expression" | "select_statement"
                | "statement" | "term" | "where"
        )
}

/// python `_normalize_sql_identifier`: strip quotes/brackets, take after the last dot, collapse
/// whitespace, lowercase.
pub(crate) fn sql_normalize_identifier(label: &str) -> String {
    let mut text = label.trim();
    text = text.trim_matches('"').trim_matches('\'');
    text = text.trim_matches(|c| c == '[' || c == ']');
    let text = match text.rsplit_once('.') {
        Some((_, tail)) => tail,
        None => text,
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A selected term that is a simple (optionally dotted) identifier is known by its last segment;
/// any other term by its spelling-free hash, so a comment or an alias rename keeps it the same (#382).
pub(crate) fn sql_term_identity(term: &SemanticNode) -> String {
    let text = term.label.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_matches('"').trim_matches('\'');
    let is_ident = |s: &str| {
        let mut chars = s.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    let segments: Vec<&str> = text.split('.').collect();
    match segments.as_slice() {
        [single] if is_ident(single) => single.to_lowercase(),
        [qualifier, name] if is_ident(qualifier) && is_ident(name) => name.to_lowercase(),
        _ => term.structural_hash.clone(),
    }
}

pub(crate) fn sql_first_descendant_of_type<'a>(
    node: &'a SemanticNode,
    types: &[&str],
) -> Option<&'a SemanticNode> {
    node.descendants()
        .into_iter()
        .find(|n| types.contains(&n.node_type.to_lowercase().as_str()))
}

/// python `_sql_relation_base`.
pub(crate) fn sql_relation_base(node: &SemanticNode) -> String {
    if let Some(obj) = sql_first_descendant_of_type(node, &["object_reference"]) {
        if !obj.label.is_empty() {
            return sql_normalize_identifier(&obj.label);
        }
    }
    if !node.label.is_empty() && !sql_is_generic_label(&node.label, &node.node_type) {
        if let Some(first) = node.label.split_whitespace().next() {
            return sql_normalize_identifier(first);
        }
    }
    String::new()
}

pub(crate) fn sql_pos_sorted<'a>(mut nodes: Vec<&'a SemanticNode>) -> Vec<&'a SemanticNode> {
    nodes.sort_by(|a, b| resource_node_sort_key(a).cmp(&resource_node_sort_key(b)));
    nodes
}

pub(crate) fn sql_same_type_ordinal_in(node: &SemanticNode, scope_nodes: Vec<&SemanticNode>) -> usize {
    let mut ordinal = 0;
    for candidate in sql_pos_sorted(scope_nodes) {
        if candidate.id == node.id {
            return ordinal;
        }
        if candidate.node_type == node.node_type {
            ordinal += 1;
        }
    }
    ordinal
}

/// python `_sql_statement_kind`.
pub(crate) fn sql_statement_kind(statement: &SemanticNode) -> String {
    for child in &statement.children {
        let ct = child.node_type.to_lowercase();
        if matches!(ct.as_str(), "select" | "select_clause" | "select_statement") {
            return "select".to_string();
        }
        if let Some(kind) = ct.strip_suffix("_statement") {
            return kind.to_string();
        }
    }
    let own = statement.node_type.to_lowercase();
    if own == "select_statement" {
        "select".to_string()
    } else {
        own
    }
}

/// The position of each statement among the statements of its type, in source order. Counted once
/// per tree: every key needs it, and counting per key made large files quadratic.
pub(crate) fn sql_statement_ordinals(root: &SemanticNode) -> HashMap<&str, usize> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let all = std::iter::once(root).chain(root.descendants())
        .filter(|n| matches!(n.node_type.to_lowercase().as_str(), "statement" | "select_statement"))
        .collect();
    sql_pos_sorted(all).into_iter().map(|node| {
        let next = seen.entry(node.node_type.as_str()).or_default();
        *next += 1;
        (node.id.as_str(), *next - 1)
    }).collect()
}

/// python `_sql_statement_key`.
pub(crate) fn sql_statement_key(
    node: &SemanticNode,
    by_id: &HashMap<&str, &SemanticNode>,
    ordinals: &HashMap<&str, usize>,
) -> Option<Vec<String>> {
    let lowered = node.node_type.to_lowercase();
    let statement = if matches!(lowered.as_str(), "statement" | "select_statement") {
        Some(node)
    } else {
        nearest_ancestor_of_types(node.id.as_str(), by_id, &["statement", "select_statement"])
    }?;
    let ordinal = ordinals.get(statement.id.as_str()).copied().unwrap_or_default();
    Some(vec![
        "sql".into(),
        "statement".into(),
        sql_statement_kind(statement),
        ordinal.to_string(),
    ])
}

/// python `_sql_field_context`: the enclosing clause role (self included).
pub(crate) fn sql_field_context(node: &SemanticNode, by_id: &HashMap<&str, &SemanticNode>) -> Option<&'static str> {
    if let Some(role) = sql_clause_role(node.node_type.to_lowercase().as_str()) {
        return Some(role);
    }
    let mut current = node.id.clone();
    while let Some((parent_id, _)) = current.rsplit_once('.') {
        if let Some(parent) = by_id.get(parent_id).copied() {
            if let Some(role) = sql_clause_role(parent.node_type.to_lowercase().as_str()) {
                return Some(role);
            }
        }
        current = parent_id.to_string();
    }
    None
}

/// python `_select_output_term`: the outermost `term` on the path up to a select_expression.
pub(crate) fn sql_select_output_term<'a>(
    node: &'a SemanticNode,
    by_id: &HashMap<&str, &'a SemanticNode>,
) -> Option<&'a SemanticNode> {
    let mut output: Option<&SemanticNode> = None;
    let mut current: &SemanticNode = node;
    loop {
        if current.node_type.to_lowercase() == "term" {
            output = Some(current);
        }
        let Some((parent_id, _)) = current.id.rsplit_once('.') else {
            return output;
        };
        let Some(parent) = by_id.get(parent_id).copied() else {
            return output;
        };
        if parent.node_type.to_lowercase() == "select_expression" {
            return output;
        }
        current = parent;
    }
}

/// python query_profiles._sql_key.
pub(crate) fn sql_key(
    node: &SemanticNode,
    by_id: &HashMap<&str, &SemanticNode>,
    root: &SemanticNode,
    ordinals: &HashMap<&str, usize>,
) -> Option<Vec<String>> {
    let node_type = node.node_type.to_lowercase();
    let statement_key = sql_statement_key(node, by_id, ordinals);

    if matches!(node_type.as_str(), "statement" | "select_statement") {
        return statement_key;
    }

    if let (Some(role), Some(stmt)) = (sql_clause_role(&node_type), statement_key.as_ref()) {
        let mut key = stmt.clone();
        key.push("clause".into());
        key.push(role.into());
        if role == "join" {
            let relation_name = sql_first_descendant_of_type(node, &["relation"])
                .map(sql_relation_base)
                .unwrap_or_default();
            if relation_name.is_empty() {
                let statement = nearest_ancestor_of_types(
                    node.id.as_str(),
                    by_id,
                    &["statement", "select_statement"],
                );
                let scope: Vec<&SemanticNode> = statement
                    .map(|s| s.descendants())
                    .unwrap_or_else(|| std::iter::once(root).chain(root.descendants()).collect());
                key.push(sql_same_type_ordinal_in(node, scope).to_string());
            } else {
                key.push(relation_name);
            }
        }
        return Some(key);
    }

    if node_type == "relation" {
        if let Some(stmt) = statement_key.as_ref() {
            let base = sql_relation_base(node);
            if !base.is_empty() {
                let mut key = stmt.clone();
                key.push("relation".into());
                key.push(base);
                return Some(key);
            }
        }
    }

    if node_type == "object_reference" {
        if let Some(relation) =
            nearest_ancestor_of_types(node.id.as_str(), by_id, &["relation"])
        {
            if direct_child_under(relation.id.as_str(), node, by_id)
                .is_some_and(|child| child.id == node.id)
            {
                if let Some(mut relation_key) = sql_key(relation, by_id, root, ordinals) {
                    relation_key.push("object".into());
                    return Some(relation_key);
                }
            }
        }
    }

    if node_type == "field" {
        if let Some(stmt) = statement_key.as_ref() {
            let context = sql_field_context(node, by_id)?;
            if context == "select" {
                if let Some(term) = sql_select_output_term(node, by_id) {
                    let term_identity = if sql_is_generic_label(&term.label, &term.node_type) {
                        sql_normalize_identifier(&node.label)
                    } else {
                        sql_term_identity(term)
                    };
                    let mut key = stmt.clone();
                    key.push("field".into());
                    key.push(context.into());
                    key.push(term_identity);
                    key.push(sql_normalize_identifier(&node.label));
                    return Some(key);
                }
            }
            let mut key = stmt.clone();
            key.push("field".into());
            key.push(context.into());
            key.push(sql_normalize_identifier(&node.label));
            return Some(key);
        }
    }

    if node_type == "term" {
        if let Some(stmt) = statement_key.as_ref() {
            let field = sql_first_descendant_of_type(node, &["field"]);
            let context = sql_field_context(node, by_id);
            if let (Some(field), Some("select")) = (field, context) {
                if let Some(output_term) = sql_select_output_term(node, by_id) {
                    if output_term.id != node.id {
                        return None;
                    }
                }
                let identity = if !sql_is_generic_label(&node.label, &node_type) {
                    sql_term_identity(node)
                } else {
                    sql_normalize_identifier(&field.label)
                };
                let mut key = stmt.clone();
                key.push("select_term".into());
                key.push(identity);
                return Some(key);
            }
        }
    }

    if matches!(node_type.as_str(), "binary_expression" | "order_target") {
        if let Some(stmt) = statement_key.as_ref() {
            let context = sql_field_context(node, by_id);
            let field = sql_first_descendant_of_type(node, &["field"]);
            if let (Some(context), Some(field)) = (context, field) {
                let clause = {
                    let mut current = node.id.clone();
                    let mut found: Option<&SemanticNode> = None;
                    while let Some((parent_id, _)) = current.rsplit_once('.') {
                        if let Some(parent) = by_id.get(parent_id).copied() {
                            if sql_clause_role(parent.node_type.to_lowercase().as_str()).is_some()
                            {
                                found = Some(parent);
                                break;
                            }
                        }
                        current = parent_id.to_string();
                    }
                    found
                };
                let scope: Vec<&SemanticNode> = match clause {
                    Some(clause) => clause.descendants(),
                    None => std::iter::once(root).chain(root.descendants()).collect(),
                };
                let mut key = stmt.clone();
                key.push(node_type.clone());
                key.push(context.into());
                key.push(sql_normalize_identifier(&field.label));
                key.push(sql_same_type_ordinal_in(node, scope).to_string());
                return Some(key);
            }
        }
    }

    None
}

const SQL_REVIEW_TYPES: &[&str] = &[
    "binary_expression", "field", "from", "group_by", "group_by_clause", "having",
    "having_clause", "join", "join_clause", "limit", "limit_clause", "order_by",
    "order_by_clause", "relation", "select", "select_clause", "term", "where", "where_clause",
];

/// python query_profiles.is_query_profile_review_container (sql).
pub(crate) fn is_sql_review_container(node: &SemanticNode) -> bool {
    let lowered = node.node_type.to_lowercase();
    SQL_REVIEW_TYPES.contains(&lowered.as_str())
        && !node.label.is_empty()
        && !sql_is_generic_label(&node.label, &node.node_type)
}

/// python query_profiles.augment_query_profile_matching (sql): drop cross-key positional
/// matches, then pair unmatched keyed nodes by identical key (position order).
pub(crate) fn augment_sql_query_matching<'a>(
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    matching: Vec<MatchPair<'a>>,
    language: &str,
) -> Vec<MatchPair<'a>> {
    if language != "sql" {
        return matching;
    }
    let old_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    let old_ordinals = sql_statement_ordinals(old_tree);
    let old_keys: HashMap<&str, Vec<String>> = old_by_id
        .iter()
        .filter_map(|(id, node)| sql_key(node, &old_by_id, old_tree, &old_ordinals).map(|k| (*id, k)))
        .collect();
    let new_ordinals = sql_statement_ordinals(new_tree);
    let new_keys: HashMap<&str, Vec<String>> = new_by_id
        .iter()
        .filter_map(|(id, node)| sql_key(node, &new_by_id, new_tree, &new_ordinals).map(|k| (*id, k)))
        .collect();

    let mut result: Vec<MatchPair<'a>> = Vec::new();
    let mut matched_old: HashSet<String> = HashSet::new();
    let mut matched_new: HashSet<String> = HashSet::new();
    for pair in matching {
        let ok = old_keys.get(pair.old_node.id.as_str());
        let nk = new_keys.get(pair.new_node.id.as_str());
        if (ok.is_some() || nk.is_some()) && (ok.is_none() || nk.is_none() || ok != nk) {
            continue;
        }
        if matched_old.contains(pair.old_node.id.as_str())
            || matched_new.contains(pair.new_node.id.as_str())
        {
            continue;
        }
        matched_old.insert(pair.old_node.id.clone());
        matched_new.insert(pair.new_node.id.clone());
        result.push(pair);
    }

    let mut new_by_key: HashMap<&Vec<String>, Vec<&SemanticNode>> = HashMap::new();
    for (id, key) in &new_keys {
        if matched_new.contains(*id) {
            continue;
        }
        if let Some(node) = new_by_id.get(id).copied() {
            new_by_key.entry(key).or_default().push(node);
        }
    }
    for nodes in new_by_key.values_mut() {
        nodes.sort_by(|a, b| resource_node_sort_key(a).cmp(&resource_node_sort_key(b)));
    }
    let mut old_nodes: Vec<&SemanticNode> = old_keys
        .keys()
        .filter_map(|id| old_by_id.get(id).copied())
        .collect();
    old_nodes.sort_by(|a, b| resource_node_sort_key(a).cmp(&resource_node_sort_key(b)));
    for old_node in old_nodes {
        if matched_old.contains(old_node.id.as_str()) {
            continue;
        }
        let Some(key) = old_keys.get(old_node.id.as_str()) else {
            continue;
        };
        let Some(candidates) = new_by_key.get_mut(key) else {
            continue;
        };
        if candidates.is_empty() {
            continue;
        }
        let new_node = candidates.remove(0);
        matched_old.insert(old_node.id.clone());
        matched_new.insert(new_node.id.clone());
        result.push(MatchPair { old_node, new_node });
    }
    // Parts with equal spelling-free hashes in the same place are the same, whatever the
    // heuristics above made of repeated names (`FROM t x, t y`) (#382).
    let mut same = Vec::new();
    pair_identical_parts(old_tree, new_tree, &mut same);
    let same_old: HashSet<&str> = same.iter().map(|p| p.old_node.id.as_str()).collect();
    let same_new: HashSet<&str> = same.iter().map(|p| p.new_node.id.as_str()).collect();
    result.retain(|p| {
        !same_old.contains(p.old_node.id.as_str()) && !same_new.contains(p.new_node.id.as_str())
    });
    result.extend(same);
    result
}

/// Pairs, node by node, the equal subtrees of `old` and `new`, going down through nodes that
/// differ while their children still line up: by position, or by hash in order.
fn pair_identical_parts<'a>(old: &'a SemanticNode, new: &'a SemanticNode, pairs: &mut Vec<MatchPair<'a>>) {
    if old.structural_hash == new.structural_hash {
        pairs.push(MatchPair { old_node: old, new_node: new });
    } else if old.node_type != new.node_type {
        return;
    }
    if old.children.len() == new.children.len() {
        for (old, new) in old.children.iter().zip(&new.children) {
            pair_identical_parts(old, new, pairs);
        }
        return;
    }
    let mut rest = new.children.iter();
    for old in &old.children {
        let mut ahead = rest.clone();
        if let Some(new) = ahead.find(|new| new.structural_hash == old.structural_hash) {
            pair_identical_parts(old, new, pairs);
            rest = ahead;
        }
    }
}

/// python query_profiles.augment_query_profile_changes (sql): demote same-key MOVEs (a clause
/// merely displaced by an inserted JOIN) to MODIFICATIONs when content changed or drop them,
/// surface per-descendant modifications, and recover keyed review-container add/deletes.
pub(crate) fn augment_sql_query_changes_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    language: &str,
) {
    if !matches!(language, "sql" | "tsql") {
        return;
    }
    // Equal hashes with different labels are one thing spelled twice, or an alias rename, which is
    // reported once below (#382).
    changes.retain(|change| match (change.old_node, change.new_node) {
        (Some(old), Some(new)) if change.change_type == "MODIFICATION" => {
            // An unchanged statement in another place is a change of the order.
            old.structural_hash != new.structural_hash || change.description.starts_with("Reorder ")
        }
        _ => true,
    });
    if language == "tsql" {
        // T-SQL has no query profile, but its clauses repeat their reported parts the same way.
        suppress_sql_clause_modifications_explained_by_children(changes);
        for rename in tsql_spelling::alias_renames(old_tree, new_tree) {
            changes.push(alias_rename_draft(rename.old, rename.new, &rename.from, &rename.to));
        }
        return;
    }
    let old_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    let old_ordinals = sql_statement_ordinals(old_tree);
    let old_keys: HashMap<&str, Vec<String>> = old_by_id
        .iter()
        .filter_map(|(id, node)| sql_key(node, &old_by_id, old_tree, &old_ordinals).map(|k| (*id, k)))
        .collect();
    let new_ordinals = sql_statement_ordinals(new_tree);
    let new_keys: HashMap<&str, Vec<String>> = new_by_id
        .iter()
        .filter_map(|(id, node)| sql_key(node, &new_by_id, new_tree, &new_ordinals).map(|k| (*id, k)))
        .collect();
    let old_key_set: HashSet<&Vec<String>> = old_keys.values().collect();
    let new_key_set: HashSet<&Vec<String>> = new_keys.values().collect();

    let mut existing_pairs: HashSet<(String, String)> = changes
        .iter()
        .filter(|c| c.change_type == "MODIFICATION")
        .filter_map(|c| Some((c.old_node?.id.clone(), c.new_node?.id.clone())))
        .collect();

    // MOVE demotion + per-descendant modifications.
    let mut extra: Vec<ChangeDraft<'a>> = Vec::new();
    let mut replaced: Vec<ChangeDraft<'a>> = Vec::new();
    changes.retain(|change| {
        if change.change_type != "MOVE" {
            return true;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            return true;
        };
        let same_key = old_keys.get(old_node.id.as_str()).is_some()
            && old_keys.get(old_node.id.as_str()) == new_keys.get(new_node.id.as_str());
        if !same_key {
            return true;
        }
        if old_node.structural_hash != new_node.structural_hash {
            replaced.push(ChangeDraft {
                change_type: "MODIFICATION",
                old_node: Some(old_node),
                new_node: Some(new_node),
                old_index: None,
                new_index: None,
                confidence: change.confidence.min(0.88),
                description: format!(
                    "Update {}({:?}) -> {}({:?})",
                    old_node.node_type, old_node.label, new_node.node_type, new_node.label
                ),
                refactoring_kind: None,
                text_diff: None,
            });
            // Per-descendant review-container modifications inside the demoted move.
            let new_desc_by_key: HashMap<&Vec<String>, &SemanticNode> = new_node
                .descendants()
                .into_iter()
                .filter(|d| is_sql_review_container(d))
                .filter_map(|d| new_keys.get(d.id.as_str()).map(|k| (k, d)))
                .collect();
            for old_desc in old_node.descendants() {
                let Some(key) = old_keys.get(old_desc.id.as_str()) else {
                    continue;
                };
                if !is_sql_review_container(old_desc) {
                    continue;
                }
                let Some(new_desc) = new_desc_by_key.get(key).copied() else {
                    continue;
                };
                let pair = (old_desc.id.clone(), new_desc.id.clone());
                if existing_pairs.contains(&pair)
                    || old_desc.structural_hash == new_desc.structural_hash
                {
                    continue;
                }
                existing_pairs.insert(pair);
                extra.push(ChangeDraft {
                    change_type: "MODIFICATION",
                    old_node: Some(old_desc),
                    new_node: Some(new_desc),
                    old_index: None,
                    new_index: None,
                    confidence: change.confidence.min(0.86),
                    description: format!(
                        "Update {}({:?}) -> {}({:?})",
                        old_desc.node_type, old_desc.label, new_desc.node_type, new_desc.label
                    ),
                    refactoring_kind: None,
                    text_diff: None,
                });
            }
        }
        false
    });
    changes.extend(replaced);
    changes.extend(extra);

    // Keyed review-container ADD/DELETE recovery (unmatched-ancestor guarded).
    let mentioned_old: HashSet<&str> = changes
        .iter()
        .filter_map(|c| c.old_node.map(|n| n.id.as_str()))
        .collect();
    let mentioned_new: HashSet<&str> = changes
        .iter()
        .filter_map(|c| c.new_node.map(|n| n.id.as_str()))
        .collect();
    let has_unmatched_ancestor = |node: &SemanticNode,
                                  by_id: &HashMap<&str, &SemanticNode>,
                                  keys: &HashMap<&str, Vec<String>>,
                                  opposite: &HashSet<&Vec<String>>| {
        let mut current = node.id.clone();
        while let Some((parent_id, _)) = current.rsplit_once('.') {
            if let Some(parent) = by_id.get(parent_id).copied() {
                if let Some(key) = keys.get(parent_id) {
                    if !opposite.contains(key) && is_sql_review_container(parent) {
                        return true;
                    }
                }
            }
            current = parent_id.to_string();
        }
        false
    };
    let mut recovered: Vec<ChangeDraft<'a>> = Vec::new();
    let mut old_nodes: Vec<&SemanticNode> = old_keys
        .keys()
        .filter_map(|id| old_by_id.get(id).copied())
        .collect();
    old_nodes.sort_by(|a, b| resource_node_sort_key(a).cmp(&resource_node_sort_key(b)));
    for old_node in old_nodes {
        let Some(key) = old_keys.get(old_node.id.as_str()) else {
            continue;
        };
        if new_key_set.contains(key)
            || mentioned_old.contains(old_node.id.as_str())
            || !is_sql_review_container(old_node)
            || has_unmatched_ancestor(old_node, &old_by_id, &old_keys, &new_key_set)
        {
            continue;
        }
        recovered.push(ChangeDraft {
            change_type: "DELETION",
            old_node: Some(old_node),
            new_node: None,
            old_index: None,
            new_index: None,
            confidence: 0.94,
            description: format!("Delete {}({:?})", old_node.node_type, old_node.label),
            refactoring_kind: None,
            text_diff: None,
        });
    }
    let mut new_nodes: Vec<&SemanticNode> = new_keys
        .keys()
        .filter_map(|id| new_by_id.get(id).copied())
        .collect();
    new_nodes.sort_by(|a, b| resource_node_sort_key(a).cmp(&resource_node_sort_key(b)));
    for new_node in new_nodes {
        let Some(key) = new_keys.get(new_node.id.as_str()) else {
            continue;
        };
        if old_key_set.contains(key)
            || mentioned_new.contains(new_node.id.as_str())
            || !is_sql_review_container(new_node)
            || has_unmatched_ancestor(new_node, &new_by_id, &new_keys, &old_key_set)
        {
            continue;
        }
        recovered.push(ChangeDraft {
            change_type: "ADDITION",
            old_node: None,
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 0.94,
            description: format!("Insert -> {}({:?})", new_node.node_type, new_node.label),
            refactoring_kind: None,
            text_diff: None,
        });
    }
    drop_recovered_parts_already_reported(&mut recovered, changes);
    changes.extend(recovered);
    drop_repeated_modifications(changes);
    suppress_sql_clause_modifications_explained_by_children(changes);
    for rename in sql_spelling::alias_renames(old_tree, new_tree) {
        changes.push(alias_rename_draft(rename.old, rename.new, &rename.old.label, &rename.new.label));
    }
}

fn alias_rename_draft<'a>(old: &'a SemanticNode, new: &'a SemanticNode, from: &str, to: &str) -> ChangeDraft<'a> {
    ChangeDraft {
        change_type: "REFACTORING",
        old_node: Some(old),
        new_node: Some(new),
        old_index: None,
        new_index: None,
        confidence: 0.95,
        description: format!("Rename alias '{from}' -> '{to}'"),
        refactoring_kind: Some("RENAME_VARIABLE"),
        text_diff: None,
    }
}

/// A renamed column changes the key of the term or comparison around it, so that part looks
/// deleted and inserted. When the edits reported inside it explain every difference, the delete
/// and the insert repeat them: `SELECT a` -> `SELECT b` is one change, not three.
fn drop_recovered_parts_already_reported(recovered: &mut Vec<ChangeDraft<'_>>, changes: &[ChangeDraft<'_>]) {
    let pairs: HashSet<(&str, &str)> = changes
        .iter()
        .filter_map(|c| Some((c.old_node?.id.as_str(), c.new_node?.id.as_str())))
        .collect();
    let old_reported: HashSet<&str> = changes
        .iter()
        .filter(|c| c.new_node.is_none())
        .filter_map(|c| c.old_node.map(|n| n.id.as_str()))
        .collect();
    let new_reported: HashSet<&str> = changes
        .iter()
        .filter(|c| c.old_node.is_none())
        .filter_map(|c| c.new_node.map(|n| n.id.as_str()))
        .collect();
    let inside = |id: &str, node: &SemanticNode| {
        id.strip_prefix(node.id.as_str()).is_some_and(|rest| rest.starts_with('.'))
    };
    let mut drop = vec![false; recovered.len()];
    for (old_id, new_id) in &pairs {
        let deleted = recovered.iter().position(|c| c.old_node.is_some_and(|n| inside(old_id, n)));
        let inserted = recovered.iter().position(|c| c.new_node.is_some_and(|n| inside(new_id, n)));
        let (Some(deleted), Some(inserted)) = (deleted, inserted) else { continue };
        let (Some(old), Some(new)) = (recovered[deleted].old_node, recovered[inserted].new_node) else {
            continue;
        };
        if sql_children_explained(old, new, &pairs, &old_reported, &new_reported, 0) {
            drop[deleted] = true;
            drop[inserted] = true;
        }
    }
    let mut kept = drop.into_iter().map(|dropped| !dropped);
    recovered.retain(|_| kept.next().unwrap_or(true));
}

/// The same two nodes are one modification, however many steps found it.
fn drop_repeated_modifications(changes: &mut Vec<ChangeDraft<'_>>) {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    changes.retain(|c| match (c.change_type, c.old_node, c.new_node) {
        ("MODIFICATION", Some(old), Some(new)) => seen.insert((old.id.clone(), new.id.clone())),
        _ => true,
    });
}

/// A clause MODIFICATION (`from('FROM users WHERE active = 1') -> from('FROM users u LEFT JOIN
/// ... ORDER BY u.name')`) whose every difference is already reported inside it — child
/// modifications, inserted/deleted clauses — repeats them as one opaque text update (playground
/// sweep). Drop it when its old/new subtrees are explained by those reports; a parent with any
/// unreported difference stays.
fn suppress_sql_clause_modifications_explained_by_children(changes: &mut Vec<ChangeDraft<'_>>) {
    let mut drop = vec![false; changes.len()];
    for (index, change) in changes.iter().enumerate() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if old.children.is_empty() || new.children.is_empty() {
            continue;
        }
        let others = changes.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, c)| c);
        let mut pairs = HashSet::new();
        let (mut old_reported, mut new_reported) = (HashSet::new(), HashSet::new());
        for other in others {
            match (other.old_node, other.new_node) {
                (Some(o), Some(n)) => {
                    pairs.insert((o.id.as_str(), n.id.as_str()));
                }
                (Some(o), None) => {
                    old_reported.insert(o.id.as_str());
                }
                (None, Some(n)) => {
                    new_reported.insert(n.id.as_str());
                }
                _ => {}
            }
        }
        let any_inside = pairs.iter().any(|(o, _)| o.starts_with(&format!("{}.", old.id)))
            || old_reported.iter().any(|o| o.starts_with(&format!("{}.", old.id)))
            || new_reported.iter().any(|n| n.starts_with(&format!("{}.", new.id)));
        if any_inside && sql_children_explained(old, new, &pairs, &old_reported, &new_reported, 0) {
            drop[index] = true;
        }
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !drop[index];
        index += 1;
        keep
    });
}

pub(crate) fn sql_children_explained(
    old: &SemanticNode,
    new: &SemanticNode,
    pairs: &HashSet<(&str, &str)>,
    old_reported: &HashSet<&str>,
    new_reported: &HashSet<&str>,
    depth: usize,
) -> bool {
    if depth > 128 || old.node_type != new.node_type {
        return false;
    }
    let old_kids: Vec<&SemanticNode> =
        old.children.iter().filter(|c| !old_reported.contains(c.id.as_str())).collect();
    let new_kids: Vec<&SemanticNode> =
        new.children.iter().filter(|c| !new_reported.contains(c.id.as_str())).collect();
    if old_kids.len() != new_kids.len() {
        return false;
    }
    old_kids.iter().zip(&new_kids).all(|(o, n)| {
        o.structural_hash == n.structural_hash
            || pairs.contains(&(o.id.as_str(), n.id.as_str()))
            || (!o.children.is_empty()
                && sql_children_explained(o, n, pairs, old_reported, new_reported, depth + 1))
    })
}

