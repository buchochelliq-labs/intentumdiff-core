//! SQL statements are matched by place. One new statement at the top of a script then read as edits
//! and deletions inside every statement below it, and two that changed places as edits of their parts.
//! When all that remains of one side is found unchanged in the other, whole statements were
//! added, deleted or reordered, and that is what is reported.
use crate::source_text::{line_starts, node_text};
use crate::*;

/// Equal in all that is reported. The hash alone does not see a label that is spelled differently.
fn same(a: &SemanticNode, b: &SemanticNode) -> bool {
    a.structural_hash == b.structural_hash
        && a.node_type == b.node_type
        && a.label == b.label
        && a.children.len() == b.children.len()
        && a.children.iter().zip(&b.children).all(|(x, y)| same(x, y))
}

pub(crate) fn report_whole_statement_changes<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) {
    let (old, new) = (&old_tree.children, &new_tree.children);
    if language != "sql" || changes.is_empty() || old.iter().chain(new).any(|n| n.node_type != "statement") {
        return;
    }
    let mut taken = vec![false; new.len()];
    // (old place, new place) of each statement found unchanged. Equal ones keep their order.
    let mut kept: Vec<(usize, usize)> = Vec::new();
    let mut deleted: Vec<usize> = Vec::new();
    for (at, statement) in old.iter().enumerate() {
        match (0..new.len()).find(|&i| !taken[i] && same(statement, &new[i])) {
            Some(place) => {
                taken[place] = true;
                kept.push((at, place));
            }
            None => deleted.push(at),
        }
    }
    let added: Vec<usize> = (0..new.len()).filter(|&i| !taken[i]).collect();
    let places: Vec<usize> = kept.iter().map(|&(_, place)| place).collect();
    let stationary = longest_increasing_subsequence_positions(&places);
    let nothing_whole = added.is_empty() && deleted.is_empty() && stationary.len() == kept.len();
    // With a statement left on both sides one may be an edit of the other.
    if kept.is_empty() || nothing_whole || !(added.is_empty() || deleted.is_empty()) {
        return;
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let named = |source: &str, starts: &[usize], node: &SemanticNode| {
        let text = node_text(source, starts, node).unwrap_or_else(|| node.label.clone());
        format!("{}('{}')", node.node_type, text.replace('\'', "\\'"))
    };
    let draft = |change_type, old_node: Option<&'a SemanticNode>, new_node: Option<&'a SemanticNode>, description| ChangeDraft {
        change_type, old_node, new_node, description, old_index: None, new_index: None,
        confidence: 0.85, refactoring_kind: None, text_diff: None,
    };
    changes.clear();
    for at in added {
        changes.push(draft("ADDITION", None, Some(&new[at]), format!("Insert -> {}", named(new_source, &new_starts, &new[at]))));
    }
    for at in deleted {
        changes.push(draft("DELETION", Some(&old[at]), None, format!("Delete {}", named(old_source, &old_starts, &old[at]))));
    }
    for (_, &(from, to)) in kept.iter().enumerate().filter(|(i, _)| !stationary.contains(i)) {
        let mut change = draft("MODIFICATION", Some(&old[from]), Some(&new[to]), if from == to {
            format!("Reorder {} relative to its siblings", named(old_source, &old_starts, &old[from]))
        } else {
            format!("Reorder {} from sibling {from} to {to}", named(old_source, &old_starts, &old[from]))
        });
        (change.old_index, change.new_index) = (Some(from), Some(to));
        changes.push(change);
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "statement_order_source_tests.rs"]
mod statement_order_source_tests;
