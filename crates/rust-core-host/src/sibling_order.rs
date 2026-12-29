//! Two neighbours that changed places and are otherwise the same: two HTML elements, two lines of a
//! `.gitignore`, two properties of a model. Or one that went to another parent. The passes before
//! this one drop such a move, because an insertion above a node looks the same to them, and the
//! review was "incomplete" with no change.
//!
//! This runs only when a review has no change left and nothing proved that the files mean the same.
//! It says what moved when a change of the order explains the whole difference, and nothing else.
//!
//! Where a language looks a member up by its name, the order of the members says nothing. Then the
//! files are equivalent, and that is proved here.
use crate::source_text::{line_starts, node_text};
use crate::*;

/// More moved nodes than this below one parent become one change for the parent.
const MAX_MOVES: usize = 10;
const MAX_NAME_CHARS: usize = 60;

/// Documents, data and declarations. The statements of a program are not covered here.
pub(crate) fn applies(language: &str) -> bool {
    // JSON, YAML and TOML have rules of their own for the order of a list, which come first. In XML
    // it depends on the schema: the order of the packages of a project says nothing.
    language != "xml" && (content_class::content_class(language) != "code"
        || matches!(
            language,
            "html" | "vue" | "svelte" | "astro" | "css" | "scss" | "make" | "mfl" | "proto" | "graphql" | "sas" | "dax" | "m"
                | "tsql" | "plsql" | "sql" | "dbt-sql"
        ))
}

/// All that a node says, without the hash of the parser when *loose*: a hash can also hold layout.
fn key(node: &SemanticNode, loose: bool) -> String {
    let children: Vec<String> = node.children.iter().map(|child| key(child, loose)).collect();
    let mut hasher = Sha256::new();
    for part in [node.node_type.as_str(), node.label.as_str(), if loose { "" } else { node.structural_hash.as_str() }] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    children.iter().for_each(|child| hasher.update(child.as_bytes()));
    format!("{:x}", hasher.finalize())
}

/// Members that are looked up by their name. HCL: "the order of attributes is not significant".
/// Metaforge puts the assignments of a block in a map.
fn is_member(node: &SemanticNode, language: &str) -> bool {
    matches!((language, node.node_type.as_str()), ("hcl", "attribute") | ("mfl", "assignment"))
}

/// The members of *node* when each has a name of its own. Of two with one name, one wins.
fn members<'a>(node: &'a SemanticNode, language: &str) -> Option<HashSet<&'a str>> {
    let mut names = HashSet::new();
    let mut each = node.children.iter().filter(|child| is_member(child, language));
    each.all(|child| !child.label.is_empty() && names.insert(child.label.as_str())).then_some(names)
}

struct Order<'a> {
    old: &'a SemanticNode,
    new: &'a SemanticNode,
    /// (old place, new place) of each child that moved.
    moved: Vec<(usize, usize)>,
}

/// The places where only the order changed, or `None` when that does not explain the difference.
/// One without a moved child is a change of an order that says nothing.
fn orders<'a>(old: &'a SemanticNode, new: &'a SemanticNode, loose: bool, language: &str) -> Option<Vec<Order<'a>>> {
    if old.node_type != new.node_type || old.children.len() != new.children.len() {
        return None;
    }
    let keys = |node: &SemanticNode| node.children.iter().map(|child| key(child, loose)).collect::<Vec<_>>();
    let (a, b) = (keys(old), keys(new));
    let mut places: HashMap<&str, std::collections::VecDeque<usize>> = HashMap::new();
    b.iter().enumerate().for_each(|(at, key)| places.entry(key).or_default().push_back(at));
    // Equal ones keep their order.
    let found: Vec<Option<usize>> = a.iter().map(|key| places.get_mut(key.as_str())?.pop_front()).collect();
    if let Some(places) = found.into_iter().collect::<Option<Vec<usize>>>() {
        if places.is_sorted() {
            // The same children in the same order, so the difference is in the node itself.
            return None;
        }
        let by_name = members(old, language).is_some();
        let ordered: Vec<(usize, usize)> = places.into_iter().enumerate()
            .filter(|(at, _)| !(by_name && is_member(&old.children[*at], language))).collect();
        let still = longest_increasing_subsequence_positions(&ordered.iter().map(|(_, to)| *to).collect::<Vec<_>>());
        let moved = ordered.into_iter().enumerate().filter(|(at, _)| !still.contains(at)).map(|(_, place)| place).collect();
        return Some(vec![Order { old, new, moved }]);
    }
    let mut all = Vec::new();
    for ((x, y), _) in old.children.iter().zip(&new.children).zip(a.iter().zip(&b)).filter(|(_, (a, b))| a != b) {
        all.extend(orders(x, y, loose, language)?);
    }
    Some(all)
}

/// A node of the old tree that stands below another parent in the new one.
struct Moved<'a> {
    old: (&'a SemanticNode, &'a SemanticNode),
    new: (&'a SemanticNode, &'a SemanticNode),
}

/// The nodes that only went to another parent, or `None` when that does not explain the difference.
fn moved_elsewhere<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> Option<Vec<Moved<'a>>> {
    type Placed<'a> = Vec<(&'a SemanticNode, &'a SemanticNode)>;
    fn left<'a>(from: &'a SemanticNode, other: &[String], keys: &[String]) -> Vec<&'a SemanticNode> {
        let mut count: HashMap<&str, usize> = HashMap::new();
        other.iter().for_each(|key| *count.entry(key).or_default() += 1);
        let unmatched = from.children.iter().zip(keys).filter(|(_, key)| match count.get_mut(key.as_str()) {
            Some(known) if *known > 0 => {
                *known -= 1;
                false
            }
            _ => true,
        });
        unmatched.map(|(node, _)| node).collect()
    }
    /// False when two nodes differ and their children do not say how.
    fn gather<'a>(old: &'a SemanticNode, new: &'a SemanticNode, gone: &mut Placed<'a>, come: &mut Placed<'a>) -> bool {
        let keys = |node: &SemanticNode| node.children.iter().map(|child| key(child, true)).collect::<Vec<_>>();
        let (a, b) = (keys(old), keys(new));
        let (only_old, mut only_new) = (left(old, &b, &a), left(new, &a, &b));
        if only_old.is_empty() && only_new.is_empty() {
            return a != b;
        }
        for node in only_old {
            let same = |other: &&SemanticNode| {
                !node.children.is_empty() && other.node_type == node.node_type && other.label == node.label
            };
            match only_new.iter().position(same) {
                Some(at) if !gather(node, only_new.remove(at), gone, come) => return false,
                Some(_) => {}
                None => gone.push((old, node)),
            }
        }
        come.extend(only_new.into_iter().map(|node| (new, node)));
        true
    }
    let (mut gone, mut come) = (Vec::new(), Vec::new());
    if !gather(old, new, &mut gone, &mut come) || gone.is_empty() || gone.len() != come.len() || gone.len() > MAX_MOVES {
        return None;
    }
    gone.into_iter().map(|from| {
        let at = come.iter().position(|(_, node)| key(node, true) == key(from.1, true))?;
        Some(Moved { old: from, new: come.remove(at) })
    }).collect()
}

/// Adds what moved. True when nothing did but members whose order says nothing.
pub(crate) fn report<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    (old_source, language): (&str, &str),
) -> bool {
    if !applies(language) || !changes.is_empty() {
        return false;
    }
    let exact = orders(old_tree, new_tree, false, language).filter(|all| !all.is_empty());
    if exact.as_ref().is_some_and(|all| all.iter().all(|order| order.moved.is_empty())) {
        return true;
    }
    let found = exact.or_else(|| orders(old_tree, new_tree, true, language));
    let elsewhere = if found.is_none() { moved_elsewhere(old_tree, new_tree) } else { None };
    let old_starts = line_starts(old_source);
    let named = |node: &SemanticNode| {
        // A label that is the kind of the node, or its place, does not tell it from its neighbours.
        let label = node.label.trim();
        let text = if label.is_empty() || label == node.node_type { node_text(old_source, &old_starts, node) } else { None };
        let text = text.unwrap_or_else(|| label.to_owned()).split_whitespace().collect::<Vec<_>>().join(" ");
        let cut = if text.chars().count() > MAX_NAME_CHARS {
            text.chars().take(MAX_NAME_CHARS - 1).chain(['…']).collect()
        } else {
            text
        };
        format!("{}('{}')", node.node_type, cut.replace('\'', "\\'"))
    };
    let draft = |old_node, new_node, description| ChangeDraft {
        change_type: "MODIFICATION", old_node: Some(old_node), new_node: Some(new_node), description,
        old_index: None, new_index: None, confidence: 0.85, refactoring_kind: None, text_diff: None,
    };
    for node in elsewhere.into_iter().flatten() {
        // The new parent has no place in the old source, so it is named by its label.
        let to = format!("{}('{}')", node.new.0.node_type, node.new.0.label.replace('\'', "\\'"));
        let mut change = draft(node.old.1, node.new.1, format!("Move {} to {to}", named(node.old.1)));
        change.change_type = "MOVE";
        changes.push(change);
    }
    for order in found.into_iter().flatten() {
        if order.moved.len() > MAX_MOVES {
            changes.push(draft(order.old, order.new,
                format!("Reorder {} of the {} items in {}", order.moved.len(), order.old.children.len(), named(order.old))));
            continue;
        }
        for (from, to) in order.moved {
            let node = &order.old.children[from];
            let place = if from == to { "relative to its siblings".to_owned() } else { format!("from sibling {from} to {to}") };
            let mut change = draft(node, &order.new.children[to], format!("Reorder {} {place}", named(node)));
            (change.old_index, change.new_index) = (Some(from), Some(to));
            changes.push(change);
        }
    }
    false
}

#[cfg(test)]
#[path = "sibling_order_tests.rs"]
mod sibling_order_tests;
