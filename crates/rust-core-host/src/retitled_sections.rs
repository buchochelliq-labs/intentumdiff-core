//! A document section that was given another title while its text was edited too (core #55).
//!
//! The title is a section's only identity, so without this rule the whole section reads as deleted
//! and added, and the edit inside it is lost in the two. `callable_renames` does the same for functions.
use super::*;

/// Open old x open new sections compared. Past it they stay a deletion and an addition.
const PAIR_BUDGET: usize = 10_000;

/// The heading of a Markdown section, which other languages' `section` nodes do not have.
fn heading(node: &SemanticNode) -> Option<&SemanticNode> {
    (node.node_type == "section").then(|| node.children.first())?.filter(|c| c.node_type.ends_with("_heading"))
}

fn level(node: &SemanticNode) -> Option<&str> {
    heading(node)?.children.iter().find(|c| c.node_type == "heading_level").map(|c| c.label.as_str())
}

/// How often each word stands below the heading.
fn words(node: &SemanticNode, lines: &[&str]) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for child in &node.children[1..] {
        for word in slice_source_text(lines, &child.position).split_whitespace() {
            *out.entry(word.to_owned()).or_default() += 1;
        }
    }
    out
}

/// The part of the words of both sections that they share, when that is evidence at all.
fn similarity(a: &HashMap<String, usize>, b: &HashMap<String, usize>) -> Option<f64> {
    let common: usize = a.iter().map(|(word, count)| count.min(b.get(word).unwrap_or(&0))).sum();
    let all = a.values().sum::<usize>() + b.values().sum::<usize>() - common;
    (common >= 2 && common * 2 >= all).then(|| common as f64 / all as f64)
}

pub(crate) fn seed<'a>(
    old: &TreeIndex<'a>,
    new: &TreeIndex<'a>,
    pairs: &mut Vec<MatchPair<'a>>,
    sources: Option<(&str, &str)>,
) {
    let Some((old_source, new_source)) = sources else { return };
    let open = |index: &TreeIndex<'a>, taken: &HashSet<&str>| -> Vec<&'a SemanticNode> {
        index.named_entities.iter().copied()
            .filter(|n| heading(n).is_some() && !taken.contains(n.id.as_str())).collect()
    };
    let open_old = open(old, &pairs.iter().map(|p| p.old_node.id.as_str()).collect());
    let open_new = open(new, &pairs.iter().map(|p| p.new_node.id.as_str()).collect());
    if open_old.is_empty() || open_new.is_empty() || open_old.len() * open_new.len() > PAIR_BUDGET {
        return;
    }
    let (old_lines, new_lines): (Vec<_>, Vec<_>) = (old_source.lines().collect(), new_source.lines().collect());
    let old_words: Vec<_> = open_old.iter().map(|n| words(n, &old_lines)).collect();
    let new_words: Vec<_> = open_new.iter().map(|n| words(n, &new_lines)).collect();
    let mut scores = HashMap::new();
    for (i, o) in open_old.iter().enumerate() {
        for (j, n) in open_new.iter().enumerate() {
            if level(o) == level(n)
                && callable_renames::scope_path(old, o) == callable_renames::scope_path(new, n)
            {
                if let Some(score) = similarity(&old_words[i], &new_words[j]) {
                    scores.insert((i, j), score);
                }
            }
        }
    }
    for (&(i, j), &score) in &scores {
        // Clearly the best for both. Two sections that fit equally well are no evidence for either.
        let rival = scores.iter().any(|(&(x, y), &other)| (x == i) != (y == j) && other >= score);
        // An untouched body is paired by its place later on, as before.
        if !rival && !untouched_in_place(open_old[i], open_new[j]) {
            pairs.push(MatchPair { old_node: open_old[i], new_node: open_new[j] });
        }
    }
}

fn untouched_in_place(old: &SemanticNode, new: &SemanticNode) -> bool {
    old.id == new.id && crate::draft_suppressors::rename_body_is_unchanged(old, new)
}

/// Whether a change of these two is of the section's title, which says nothing about the text below it.
pub(crate) fn is_retitled(old: &SemanticNode, new: &SemanticNode) -> bool {
    heading(old).is_some() && heading(new).is_some() && old.label != new.label && level(old) == level(new)
}

/// The new title is stated once, in the words of a retitled section whose text did not change:
/// a change of the heading itself, or of a part of it, repeats it.
pub(crate) fn describe(changes: &mut Vec<ChangeDraft<'_>>) {
    let (mut old_ids, mut new_ids) = (HashSet::new(), HashSet::new());
    for change in changes.iter_mut().filter(|c| c.change_type == "MODIFICATION") {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if is_retitled(old, new) {
            change.description = format!("Change section title '{}' -> '{}'", old.label, new.label);
            crate::draft_suppressors::collect_subtree_ids(&old.children[0], &mut old_ids);
            crate::draft_suppressors::collect_subtree_ids(&new.children[0], &mut new_ids);
        }
    }
    changes.retain(|c| {
        let old_inside = c.old_node.is_none_or(|n| old_ids.contains(n.id.as_str()));
        let new_inside = c.new_node.is_none_or(|n| new_ids.contains(n.id.as_str()));
        !(old_inside && new_inside)
    });
}
