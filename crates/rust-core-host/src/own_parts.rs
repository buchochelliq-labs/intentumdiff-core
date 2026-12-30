//! The parts of a function belong to it.
//!
//! The matcher pairs equal subtrees wherever they stand. `(int a)` of a removed function was paired
//! with the `(int a)` of the next one, which had stayed. The review then said that the function
//! that stayed had lost its parameters and its return type, and had been given others.
//!
//! Here two functions are known to be the same one, by name. A part of the new one that was paired
//! outside the old one is paired again: with an equal part of the old one, if there is one. A pair
//! outside that is not even equal was only a guess, and is dropped, so that the parts can be paired
//! in place. An equal part that the old function does not have was moved here, and stays paired.
//!
//! The same holds for a struct or a class: a new one above a similar one took over its fields.
use crate::*;

/// The matched definitions that have no node type of their own: the `def f` of Elixir is a call. Only
/// a name that is defined once on each side tells which definition is meant.
pub(crate) fn definitions<'a>(
    old_root: &'a SemanticNode,
    new_root: &'a SemanticNode,
    matching: &[MatchPair<'a>],
    language: &str,
) -> Vec<(&'a SemanticNode, &'a SemanticNode)> {
    let named = |root: &'a SemanticNode| {
        let mut found: HashMap<(&str, &str), Vec<&'a SemanticNode>> = HashMap::new();
        for node in root.descendants() {
            let is_definition = definition_order::names_a_thing(node)
                || definition_forms::defining_keyword(node, language).is_some()
                || (node.node_type == "function" && node.label != "function" && !node.is_leaf());
            if is_definition {
                found.entry((node.node_type.as_str(), node.label.as_str())).or_default().push(node);
            }
        }
        found.into_values().filter(|nodes| nodes.len() == 1).map(|nodes| nodes[0].id.as_str()).collect::<HashSet<_>>()
    };
    let (old, new) = (named(old_root), named(new_root));
    matching
        .iter()
        .filter(|pair| old.contains(pair.old_node.id.as_str()) && new.contains(pair.new_node.id.as_str()))
        .filter(|pair| pair.old_node.label == pair.new_node.label)
        .map(|pair| (pair.old_node, pair.new_node))
        .collect()
}

/// The moves of whole parts from one function to another that stayed, the outermost ones only.
pub(crate) fn moved_between_functions<'a>(
    drafts: &[ChangeDraft<'a>],
    old_root: &'a SemanticNode,
    new_root: &'a SemanticNode,
) -> Vec<ChangeDraft<'a>> {
    let moves: Vec<_> = drafts
        .iter()
        .filter(|draft| draft.change_type == "MOVE")
        .filter_map(|draft| draft.old_node.zip(draft.new_node))
        .filter(|(old, _)| !old.is_leaf())
        .collect();
    if moves.is_empty() {
        return Vec::new();
    }
    let (old_parents, new_parents) = (anchor_parent_map(old_root), anchor_parent_map(new_root));
    fn function<'a>(node: &'a SemanticNode, parents: &HashMap<&'a str, &'a SemanticNode>) -> Option<&'a SemanticNode> {
        std::iter::successors(parents.get(node.id.as_str()), |parent| parents.get(parent.id.as_str()))
            .find(|parent| anchor_is_function(parent))
            .copied()
    }
    let inside: HashSet<&str> =
        moves.iter().flat_map(|(old, _)| old.descendants()).map(|node| node.id.as_str()).collect();
    moves
        .into_iter()
        .filter(|(old, _)| !inside.contains(old.id.as_str()))
        .filter_map(|(old, new)| {
            let (from, to) = (function(old, &old_parents)?, function(new, &new_parents)?);
            (from.label != to.label).then(|| ChangeDraft {
                change_type: "MOVE",
                old_node: Some(old),
                new_node: Some(new),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!("Move {} from {} to {}", old.node_type, format_node_ref(from), format_node_ref(to)),
                refactoring_kind: None,
                text_diff: None,
            })
        })
        .collect()
}

struct Pairs<'a> {
    new_of: HashMap<&'a str, &'a SemanticNode>,
    old_of: HashMap<&'a str, &'a SemanticNode>,
    /// Nodes of either side that lost their partner here.
    left_old: HashSet<&'a str>,
    left_new: HashSet<&'a str>,
}

impl<'a> Pairs<'a> {
    fn drop_old(&mut self, old: &'a SemanticNode) {
        if let Some(new) = self.new_of.remove(old.id.as_str()) {
            self.old_of.remove(new.id.as_str());
            self.left_new.insert(new.id.as_str());
        }
    }

    fn drop_new(&mut self, new: &'a SemanticNode) {
        if let Some(old) = self.old_of.remove(new.id.as_str()) {
            self.new_of.remove(old.id.as_str());
            self.left_old.insert(old.id.as_str());
        }
    }

    /// Pairs two equal subtrees, node by node.
    fn join(&mut self, old: &'a SemanticNode, new: &'a SemanticNode) {
        self.drop_old(old);
        self.drop_new(new);
        self.new_of.insert(old.id.as_str(), new);
        self.old_of.insert(new.id.as_str(), old);
        if old.children.len() == new.children.len() {
            old.children.iter().zip(&new.children).for_each(|(old, new)| self.join(old, new));
        }
    }
}

pub(crate) fn prefer<'a>(
    matching: Vec<MatchPair<'a>>,
    owners: &[(&'a SemanticNode, &'a SemanticNode)],
) -> Vec<MatchPair<'a>> {
    let mut pairs = Pairs {
        new_of: matching.iter().map(|pair| (pair.old_node.id.as_str(), pair.new_node)).collect(),
        old_of: matching.iter().map(|pair| (pair.new_node.id.as_str(), pair.old_node)).collect(),
        left_old: HashSet::new(),
        left_new: HashSet::new(),
    };
    let mut changed = false;
    for (old, new) in owners {
        let own: HashSet<&str> = old.descendants().into_iter().map(|node| node.id.as_str()).collect();
        let mine: HashSet<&str> = new.descendants().into_iter().map(|node| node.id.as_str()).collect();
        // The parts of the old function that are not paired with a part of the new one.
        let mut free: HashMap<(&str, &str), std::collections::VecDeque<&'a SemanticNode>> = HashMap::new();
        for node in old.descendants() {
            if !pairs.new_of.get(node.id.as_str()).is_some_and(|new| mine.contains(new.id.as_str())) {
                free.entry((node.node_type.as_str(), node.structural_hash.as_str())).or_default().push_back(node);
            }
        }
        if free.is_empty() {
            continue;
        }
        let mut pending: Vec<&'a SemanticNode> = new.children.iter().rev().collect();
        while let Some(node) = pending.pop() {
            // A function or class inside this one has parts of its own.
            if anchor_is_function(node) || anchor_is_entity(node) {
                continue;
            }
            let partner = pairs.old_of.get(node.id.as_str()).copied();
            // Without a partner: something in the equal part may have gone to another definition.
            let given_away = || {
                let equal = free.get(&(node.node_type.as_str(), node.structural_hash.as_str()));
                equal.and_then(|nodes| nodes.front()).is_some_and(|old| {
                    let taken_back = pairs.left_new.contains(node.id.as_str());
                    taken_back || std::iter::once(*old).chain(old.descendants()).any(|part| {
                        pairs.left_old.contains(part.id.as_str()) || pairs.new_of.get(part.id.as_str()).is_some_and(|new| !mine.contains(new.id.as_str()))
                    })
                })
            };
            let looks_outside = match partner {
                Some(old) => !own.contains(old.id.as_str()),
                None => !node.is_leaf() && given_away(),
            };
            if looks_outside {
                let equal = free
                    .get_mut(&(node.node_type.as_str(), node.structural_hash.as_str()))
                    .and_then(|nodes| {
                        // One that lies in a part paired just now is taken.
                        std::iter::from_fn(|| nodes.pop_front()).find(|old| {
                            !pairs.new_of.get(old.id.as_str()).is_some_and(|new| mine.contains(new.id.as_str()))
                        })
                    });
                if let Some(old) = equal {
                    pairs.join(old, node);
                    changed = true;
                    continue;
                }
                if partner.is_some_and(|foreign| {
                    foreign.structural_hash != node.structural_hash && !node.is_leaf() && !foreign.is_leaf()
                }) {
                    pairs.drop_new(node);
                    changed = true;
                }
            }
            pending.extend(node.children.iter().rev());
        }
    }
    if !changed {
        return matching;
    }
    let mut out: Vec<MatchPair<'a>> = matching
        .into_iter()
        .filter(|pair| pairs.new_of.get(pair.old_node.id.as_str()).is_some_and(|new| new.id == pair.new_node.id))
        .collect();
    let mut kept: HashSet<&str> = out.iter().map(|pair| pair.new_node.id.as_str()).collect();
    for (_, new) in owners {
        for node in new.descendants() {
            if let Some(old) = pairs.old_of.get(node.id.as_str()) {
                if kept.insert(node.id.as_str()) {
                    out.push(MatchPair { old_node: old, new_node: node });
                }
            }
        }
    }
    out
}
