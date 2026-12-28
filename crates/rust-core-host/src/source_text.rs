//! Bounded source text for change evidence (#300): what a changed node's source says, so a
//! consumer can tell WHAT changed without re-slicing the files. Whitespace is collapsed and
//! the text is capped; nodes whose span is larger than `MAX_SPAN_BYTES` carry none.
use crate::{ChangeDraft, SemanticNode};

/// Longest emitted text, in characters (a trailing `…` included).
pub(crate) const MAX_TEXT_CHARS: usize = 120;
/// Nodes spanning more source than this get no text at all.
pub(crate) const MAX_SPAN_BYTES: usize = 4096;

pub(crate) fn line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(source.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    starts
}

/// The node's bounded, whitespace-collapsed source text.
pub(crate) fn node_text(source: &str, starts: &[usize], node: &SemanticNode) -> Option<String> {
    node_text_full(source, starts, node).map(|text| bound(&text, 0))
}

/// `text` from character `skip` on (marked with a leading `…`), capped at MAX_TEXT_CHARS.
fn bound(text: &str, skip: usize) -> String {
    let mut out = String::new();
    if skip > 0 {
        out.push('…');
    }
    let rest: Vec<char> = text.chars().skip(skip).collect();
    let room = MAX_TEXT_CHARS - out.chars().count();
    if rest.len() <= room {
        out.extend(rest);
    } else {
        out.extend(&rest[..room - 1]);
        out.push('…');
    }
    out
}

/// Bounded old/new texts that keep the first difference in view: when either side is too long,
/// both windows start a little before the first differing character. None when equal.
fn bounded_pair(old: &str, new: &str) -> Option<(String, String)> {
    if old == new {
        return None;
    }
    let long = old.chars().count() > MAX_TEXT_CHARS || new.chars().count() > MAX_TEXT_CHARS;
    let prefix = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).count();
    let skip = if long { prefix.saturating_sub(MAX_TEXT_CHARS / 4) } else { 0 };
    Some((bound(old, skip), bound(new, skip)))
}

pub(crate) fn node_text_full(source: &str, starts: &[usize], node: &SemanticNode) -> Option<String> {
    let at = |line: u32, col: u32| -> Option<usize> {
        let offset = starts.get(line as usize)? + col as usize;
        (offset <= source.len() && source.is_char_boundary(offset)).then_some(offset)
    };
    let start = at(node.position.start_line, node.position.start_col)?;
    let end = at(node.position.end_line, node.position.end_col)?;
    if end <= start || end - start > MAX_SPAN_BYTES {
        return None;
    }
    let collapsed = source[start..end].split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

/// Fill `text_diff` for modifications that have none (non-leaf statements) with the bounded
/// old/new source, and additions/deletions of labelled nodes with the text that came or went.
/// Additions/deletions of unlabelled nodes name their text in the description instead.
pub(crate) fn annotate_source_text_drafts(changes: &mut [ChangeDraft<'_>], old_source: &str, new_source: &str) {
    if old_source.is_empty() && new_source.is_empty() {
        return;
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    for change in changes {
        match change.change_type {
            "MODIFICATION" if change.text_diff.is_none() => {
                let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
                if let (Some(a), Some(b)) = (node_text_full(old_source, &old_starts, old), node_text_full(new_source, &new_starts, new)) {
                    if let Some((a, b)) = bounded_pair(&a, &b) {
                        change.text_diff = Some(format!("{a} -> {b}"));
                    }
                }
            }
            _ => {}
        }
        if change.change_type == "MODIFICATION" && change.description.starts_with("Reorder ") {
            name_reordered_statement(change, old_source, &old_starts);
        }
        if change.change_type == "MODIFICATION" {
            name_fallback_labels(change, old_source, &old_starts, new_source, &new_starts);
        }
        match change.change_type {
            "DELETION" | "ADDITION" => {
                let (node, source, starts) = if change.change_type == "DELETION" {
                    (change.old_node, old_source, &old_starts)
                } else {
                    (change.new_node, new_source, &new_starts)
                };
                let Some(node) = node else { continue };
                // A real label already names the thing in the description. Its text is evidence beside
                // that (#330), so that a consumer can say what was added without the files.
                if !(node.label.is_empty() || node.label == node.node_type) {
                    if change.text_diff.is_none() {
                        change.text_diff = node_text(source, starts, node);
                    }
                    continue;
                }
                let Some(text) = node_text(source, starts, node) else { continue };
                let generic = format!("{}('{}')", node.node_type, node.label);
                if change.description.contains(&generic) {
                    change.description = change.description.replace(&generic, &format!("{}('{}')", node.node_type, text));
                }
            }
            _ => {}
        }
    }
}

/// Longest expression text that replaces a fallback label in a description.
const MAX_INLINE_EXPR_CHARS: usize = 60;

/// An expression node (no facts) whose label is not its own text: the parser fell back to the
/// first identifier inside it (`binary_operator('name')` for `"Hello, " + name`), which reads
/// as if only `name` changed. Returns the node's short source text to name it by instead.
fn fallback_label_text(source: &str, starts: &[usize], node: &SemanticNode) -> Option<String> {
    // A leaf's label IS its text; when they differ the parser normalised the label or spans a
    // whole source line (T-SQL `select_item('id')` at `SELECT id, name, email`), so the source
    // slice is not a better name. Fallback labels only arise on nodes with children.
    if node.facts.is_some() || node.children.is_empty() {
        return None;
    }
    // A fallback label is the node type or a copy of a descendant's label (the first identifier
    // inside); any other label (`select_clause('id, name, email')`) is the parser's own name.
    // An empty label on a node with children names nothing at all (Lua `function_call('')`).
    let is_fallback = node.label.is_empty()
        || node.label == node.node_type
        || node.descendants().iter().any(|d| d.label == node.label);
    if !is_fallback {
        return None;
    }
    let text = node_text_full(source, starts, node)?;
    (text != node.label && text.chars().count() <= MAX_INLINE_EXPR_CHARS).then_some(text)
}

/// "Reorder statement select_statement('SELECT')" does not say which one. A statement whose label is only
/// its type or its first word is named by its text.
fn name_reordered_statement(change: &mut ChangeDraft<'_>, old_source: &str, old_starts: &[usize]) {
    let Some(node) = change.old_node else { return };
    let Some(text) = node_text(old_source, old_starts, node) else { return };
    let first_word = text.split(' ').next().unwrap_or_default();
    if node.label.is_empty() || node.label == node.node_type || (node.label.eq_ignore_ascii_case(first_word) && text != node.label) {
        let named = format!("{}('{}')", node.node_type, text.replace('\'', "\\'"));
        change.description = change.description.replacen(&format!("{}('{}')", node.node_type, node.label), &named, 1);
    }
    // "Reorder statement statement(", "Reorder batch batch(".
    let doubled = format!("Reorder {0} {0}(", node.node_type);
    if change.description.starts_with(&doubled) {
        change.description = change.description.replacen(&doubled, &format!("Reorder {}(", node.node_type), 1);
    }
}

/// Make a modification's description quote what each side's expression actually says when its
/// label is only a fallback (#366 sweep: "Update binary_operator('name') -> string(...)").
fn name_fallback_labels(
    change: &mut ChangeDraft<'_>,
    old_source: &str,
    old_starts: &[usize],
    new_source: &str,
    new_starts: &[usize],
) {
    // The old side is the first occurrence and the new side the last, so when both sides
    // share a fallback label but only one qualifies, the other side keeps its own label.
    for (node, source, starts, new_side) in
        [(change.old_node, old_source, old_starts, false), (change.new_node, new_source, new_starts, true)]
    {
        let Some(node) = node else { continue };
        let Some(text) = fallback_label_text(source, starts, node) else { continue };
        let generic = format!("{}('{}')", node.node_type, node.label.replace('\'', "\\'"));
        let at = if new_side { change.description.rfind(&generic) } else { change.description.find(&generic) };
        if let Some(at) = at {
            let named = format!("{}('{}')", node.node_type, text.replace('\'', "\\'"));
            change.description.replace_range(at..at + generic.len(), &named);
        }
    }
}

/// Playground sweep: a short expression rewrite was reported once whole (`Update
/// binary_expression('n * n') -> call_expression('n.pow(2)')`) and again in pieces
/// (`Insert -> field_expression('n')`, `Insert -> arguments('(2)')`). When an expression-level
/// modification (no facts on either side) whose both texts fit in the description already shows
/// the whole edit, the changes lying entirely inside it repeat it and are dropped. Nodes with
/// facts (definitions, containers) are never hidden this way.
pub(crate) fn suppress_changes_inside_quoted_expression_updates(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_source: &str,
    new_source: &str,
    language: &str,
) {
    // SQL clauses have their own child-first reporting (`sql_profile`).
    if (old_source.is_empty() && new_source.is_empty()) || matches!(language, "sql" | "tsql") {
        return;
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let short = |source: &str, starts: &[usize], node: &SemanticNode| {
        node_text_full(source, starts, node).is_some_and(|text| text.chars().count() <= MAX_TEXT_CHARS)
    };
    // The description must literally show both whole texts, or it does not stand in for the
    // edits inside (`declaration('background')` names a property, not its value).
    let shown = |description: &str, source: &str, starts: &[usize], node: &SemanticNode| {
        node_text_full(source, starts, node).is_some_and(|text| {
            description.contains(&format!("('{}')", text.replace('\'', "\\'")))
        })
    };
    let anchors: Vec<(&SemanticNode, &SemanticNode)> = changes
        .iter()
        .filter(|c| c.change_type == "MODIFICATION")
        .filter_map(|c| Some((c.old_node?, c.new_node?, c.description.as_str())))
        .filter(|(old, new, description)| {
            old.facts.is_none()
                && new.facts.is_none()
                && !(old.children.is_empty() && new.children.is_empty())
                && short(old_source, &old_starts, old)
                && short(new_source, &new_starts, new)
                && shown(description, old_source, &old_starts, old)
                && shown(description, new_source, &new_starts, new)
        })
        .map(|(old, new, _)| (old, new))
        .collect();
    if anchors.is_empty() {
        return;
    }
    let strictly_inside = |node: &SemanticNode, container: &SemanticNode| {
        node.id.starts_with(&format!("{}.", container.id))
    };
    changes.retain(|change| {
        // Refactorings (a rename inside a rewritten parameter list) carry their own intent.
        if !matches!(change.change_type, "MODIFICATION" | "ADDITION" | "DELETION")
            || (change.old_node.is_none() && change.new_node.is_none())
        {
            return true;
        }
        // Only generic node updates repeat the anchor; a named edit (`Reorder argument ...`)
        // says something the quoted texts do not.
        let generic = ["Update ", "Insert -> ", "Delete "];
        if !generic.iter().any(|prefix| change.description.starts_with(prefix)) {
            return true;
        }
        if change.old_node.is_some_and(|n| n.facts.is_some()) || change.new_node.is_some_and(|n| n.facts.is_some()) {
            return true;
        }
        !anchors.iter().any(|(anchor_old, anchor_new)| {
            // The anchor itself, and any change touching nodes outside it, stay.
            if change.old_node.is_some_and(|n| n.id == anchor_old.id) && change.new_node.is_some_and(|n| n.id == anchor_new.id) {
                return false;
            }
            change.old_node.map_or(true, |n| strictly_inside(n, anchor_old) || n.id == anchor_old.id)
                && change.new_node.map_or(true, |n| strictly_inside(n, anchor_new) || n.id == anchor_new.id)
                && (change.old_node.is_some_and(|n| strictly_inside(n, anchor_old))
                    || change.new_node.is_some_and(|n| strictly_inside(n, anchor_new)))
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodePosition;

    fn expr(id: &str, node_type: &str, label: &str, end_col: u32) -> SemanticNode {
        SemanticNode {
            id: id.to_string(),
            node_type: node_type.to_string(),
            label: label.to_string(),
            position: NodePosition { start_line: 0, start_col: 6, end_line: 0, end_col },
            structural_hash: format!("h-{id}"),
            children: Vec::new(),
            parent_type: None,
            type_info: None,
            facts: None,
        }
    }

    fn modification<'a>(old: &'a SemanticNode, new: &'a SemanticNode, description: &str) -> ChangeDraft<'a> {
        ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old),
            new_node: Some(new),
            old_index: None,
            new_index: None,
            confidence: 0.9,
            description: description.to_string(),
            refactoring_kind: None,
            text_diff: None,
        }
    }

    #[test]
    fn modification_names_fallback_labelled_expression_by_its_text() {
        let old_src = "print(\"Hello, \" + name)\n";
        let new_src = "print(f\"Hello, {name}\")\n";
        let mut old = expr("o", "binary_operator", "name", 22);
        old.children.push(expr("o.0", "identifier", "name", 22));
        let new = expr("n", "string", "f\"Hello, {name}\"", 22);
        let mut changes =
            [modification(&old, &new, "Update binary_operator('name') -> string('f\"Hello, {name}\"')")];
        annotate_source_text_drafts(&mut changes, old_src, new_src);
        assert_eq!(
            changes[0].description,
            "Update binary_operator('\"Hello, \" + name') -> string('f\"Hello, {name}\"')"
        );
    }

    #[test]
    fn an_added_or_deleted_definition_carries_its_bounded_text() {
        let short = "def handle(req):\n    return req\n";
        let long = format!("def handle(req):\n    return {}\n", "req + ".repeat(40) + "req");
        let huge = format!("def handle(req):\n    return \"{}\"\n", "x".repeat(MAX_SPAN_BYTES));
        let text = |source: &str, change_type: &'static str, label: &str| {
            let mut node = expr("n", "function_definition", label, 0);
            node.position = NodePosition { start_line: 0, start_col: 0, end_line: 2, end_col: 0 };
            let mut change = modification(&node, &node, "Insert -> function_definition('handle')");
            change.change_type = change_type;
            if change_type == "ADDITION" { change.old_node = None } else { change.new_node = None }
            let (old, new) = if change_type == "ADDITION" { ("", source) } else { (source, "") };
            let mut changes = [change];
            annotate_source_text_drafts(&mut changes, old, new);
            changes[0].text_diff.clone()
        };
        for change_type in ["ADDITION", "DELETION"] {
            assert_eq!(text(short, change_type, "handle").as_deref(), Some("def handle(req): return req"));
            let bounded = text(&long, change_type, "handle").unwrap();
            assert_eq!(bounded.chars().count(), MAX_TEXT_CHARS);
            assert!(bounded.starts_with("def handle(req): return req + ") && bounded.ends_with('…'), "{bounded}");
            assert_eq!(text(&huge, change_type, "handle"), None);
            // An unlabelled node names its text in the description.
            assert_eq!(text(short, change_type, "function_definition"), None);
        }
    }

    #[test]
    fn shared_fallback_label_is_named_on_its_own_side_only() {
        // Old side is too long to inline, new side fits: the old side keeps its label.
        let old_src = format!("return {}\n", "x + ".repeat(20) + "x");
        let new_src = "return 0\n".to_string();
        let mut old = expr("o", "return_statement", "return_statement", 87);
        old.position.start_col = 0;
        old.children.push(expr("o.0", "identifier", "x", 8));
        let mut new = expr("n", "return_statement", "return_statement", 8);
        new.position.start_col = 0;
        new.children.push(expr("n.0", "integer", "0", 8));
        let mut changes = [modification(
            &old,
            &new,
            "Update return_statement('return_statement') -> return_statement('return_statement')",
        )];
        annotate_source_text_drafts(&mut changes, &old_src, &new_src);
        assert_eq!(
            changes[0].description,
            "Update return_statement('return_statement') -> return_statement('return 0')"
        );
    }

    #[test]
    fn modification_keeps_normalised_leaf_labels() {
        // T-SQL items/clauses are leaves positioned on their whole source line.
        let old = expr("o", "where_clause", "active = 1", 22);
        let new = expr("n", "where_clause", "u.active = 1", 22);
        let mut changes = [modification(&old, &new, "Update where_clause('active = 1') -> where_clause('u.active = 1')")];
        annotate_source_text_drafts(&mut changes, "WHERE active = 1;      \n", "WHERE u.active = 1;    \n");
        assert_eq!(changes[0].description, "Update where_clause('active = 1') -> where_clause('u.active = 1')");
    }

    #[test]
    fn modification_keeps_labels_of_definitions_and_long_expressions() {
        let old_src = format!("print({})\n", "a".repeat(80));
        let new_src = format!("print({})\n", "b".repeat(80));
        let old = expr("o", "identifier", "x", 86);
        let new = expr("n", "identifier", "y", 86);
        let mut changes = [modification(&old, &new, "Update identifier('x') -> identifier('y')")];
        annotate_source_text_drafts(&mut changes, &old_src, &new_src);
        assert_eq!(changes[0].description, "Update identifier('x') -> identifier('y')");

        let mut defn = expr("d", "function_definition", "f", 10);
        defn.facts = Some(serde_json::json!({"has_computation": false}));
        let mut changes = [modification(&defn, &defn, "Update function_definition('f') -> function_definition('f')")];
        annotate_source_text_drafts(&mut changes, "x = def f():", "x = def f():");
        assert_eq!(changes[0].description, "Update function_definition('f') -> function_definition('f')");
    }
}

/// Playground sweep: an inserted or deleted expression labelled by the first name inside it
/// (`Insert -> infix('name')` for Haskell `name ++ "!"`, `conditional_expression('excited')`)
/// reads as if that name were inserted. Operator expressions are named by their short text.
/// Runs after definitions written as operator forms (R `name <- function`) are named.
pub(crate) fn name_fallback_expression_insertions(changes: &mut [ChangeDraft<'_>], old_source: &str, new_source: &str) {
    if old_source.is_empty() && new_source.is_empty() {
        return;
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    for change in changes.iter_mut().filter(|c| matches!(c.change_type, "ADDITION" | "DELETION")) {
        let node = change.old_node.or(change.new_node);
        let operator = node.is_some_and(|n| {
            crate::node_facts::is_computation_node_type(&n.node_type)
                || matches!(n.node_type.as_str(), "infix" | "binary" | "infix_expression" | "additive_expression")
        });
        if operator {
            name_fallback_labels(change, old_source, &old_starts, new_source, &new_starts);
        }
    }
}
