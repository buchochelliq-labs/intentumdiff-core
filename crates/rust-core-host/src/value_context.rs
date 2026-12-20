//! Value updates that name their key (playground output sweep, pattern 3): in data, config and
//! style languages a changed value is reported on its own value node — `Update
//! double_quote_scalar('1.0') -> double_quote_scalar('2.0')` — which does not say WHICH key
//! changed. Append the nearest named ancestor (`in block_mapping_pair('version')`).
use crate::{semantic_node_refs_by_id_with_root, ChangeDraft, SemanticNode};
use std::collections::HashMap;

/// Languages whose values live under a named key / binding / property.
fn keyed_value_language(language: &str) -> bool {
    matches!(
        language,
        "yaml" | "xml" | "toml" | "json" | "ini" | "ocaml" | "reasonml" | "scss" | "css"
    )
}

/// How far up a value may sit below its key (`pair > value > integer`).
const MAX_KEY_DEPTH: usize = 4;

fn named_ancestor<'a>(node: &SemanticNode, by_id: &HashMap<&str, &'a SemanticNode>) -> Option<&'a SemanticNode> {
    let mut current = node.id.as_str();
    for _ in 0..MAX_KEY_DEPTH {
        let (parent_id, _) = current.rsplit_once('.')?;
        let parent = by_id.get(parent_id).copied()?;
        // The root (no further parent) is the document, not a key.
        parent_id.rsplit_once('.')?;
        if !parent.label.is_empty() && parent.label != parent.node_type && parent.label != node.label {
            return Some(parent);
        }
        current = parent_id;
    }
    None
}

pub(crate) fn name_value_update_keys(
    changes: &mut [ChangeDraft<'_>],
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    language: &str,
) {
    if !keyed_value_language(language) {
        return;
    }
    let old_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if !old.children.is_empty() || !new.children.is_empty() {
            continue;
        }
        let (Some(old_key), Some(new_key)) = (named_ancestor(old, &old_by_id), named_ancestor(new, &new_by_id)) else {
            continue;
        };
        // A renamed key is its own change; only name a key both sides agree on.
        if old_key.node_type != new_key.node_type || old_key.label != new_key.label {
            continue;
        }
        let context = format!(" in {}('{}')", old_key.node_type, old_key.label.replace('\'', "\\'"));
        if !change.description.ends_with(&context) {
            change.description.push_str(&context);
        }
    }
}
