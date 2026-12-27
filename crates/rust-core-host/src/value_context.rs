//! Value updates that name their key (playground output sweep, pattern 3): in data, config and
//! style languages a changed value is reported on its own value node — `Update
//! double_quote_scalar('1.0') -> double_quote_scalar('2.0')` — which does not say WHICH key
//! changed. Append the nearest named ancestor (`in block_mapping_pair('version')`), and for a
//! binding declared in a named block, the block (`of block('sales.lead.email')`).
use crate::{semantic_node_refs_by_id_with_root, ChangeDraft, SemanticNode};
use std::collections::HashMap;

/// Languages whose values live under a named key / binding / property.
fn keyed_value_language(language: &str) -> bool {
    matches!(
        language,
        "yaml" | "xml" | "toml" | "json" | "ini" | "ocaml" | "reasonml" | "scss" | "css" | "mfl" | "gomod"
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

/// A named declaration that owns keyed settings: a labelled block, or a named `*_definition`
/// (`property "sla" { required = false }`).
fn declares_keys(node: &SemanticNode) -> bool {
    crate::declarative_blocks::is_identity_block(node)
        || (node.node_type.ends_with("_definition") && crate::declarative_blocks::is_identity_labelled(node))
}

/// The nearest ancestor that names a key. A list is labelled with its length (`[3]`); that is
/// a size, not a key, so the search continues past it.
fn key_ancestor<'a>(node: &SemanticNode, by_id: &HashMap<&str, &'a SemanticNode>) -> Option<&'a SemanticNode> {
    let mut key = named_ancestor(node, by_id);
    while let Some(list) = key.filter(|k| k.label.starts_with('[') && k.label.ends_with(']')) {
        key = named_ancestor(list, by_id);
    }
    key
}

/// ` in key('name')`, plus ` of block('owner')` when a named block declares the key: in a
/// block-structured model every field has a `type` and a `label`, so the key alone does not say
/// which field changed.
fn key_context(key: &SemanticNode, by_id: &HashMap<&str, &SemanticNode>) -> String {
    let mut context = format!(" in {}('{}')", key.node_type, key.label.replace('\'', "\\'"));
    let owner = key.id.rsplit_once('.').and_then(|(parent, _)| by_id.get(parent).copied());
    if let Some(block) = owner.filter(|owner| declares_keys(owner)) {
        context.push_str(&format!(" of {}('{}')", block.node_type, block.label.replace('\'', "\\'")));
    }
    context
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
        // An added or removed binding names its key but not the block that declares it.
        let lone = match change.change_type {
            "ADDITION" => change.new_node.map(|node| (node, &new_by_id)),
            "DELETION" => change.old_node.map(|node| (node, &old_by_id)),
            _ => None,
        };
        if let Some((node, by_id)) = lone {
            let owner = node.id.rsplit_once('.').and_then(|(parent, _)| by_id.get(parent).copied());
            if let Some(block) = owner.filter(|owner| {
                declares_keys(owner) && node.node_type == "assignment"
                    || (crate::declarative_blocks::is_identity_block(owner)
                        && crate::declarative_blocks::is_block_attribute(owner, node))
            }) {
                let context = format!(" in {}('{}')", block.node_type, block.label.replace('\'', "\\'"));
                if !change.description.ends_with(&context) {
                    change.description.push_str(&context);
                }
            } else if node.children.is_empty() {
                // A bare value added to or removed from a list (`columns = [.., "role"]`).
                if let Some(key) = key_ancestor(node, by_id) {
                    let context = key_context(key, by_id);
                    if !change.description.ends_with(&context) {
                        change.description.push_str(&context);
                    }
                }
            }
            continue;
        }
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        // A named block's label is already its full path (`sales.lead.title`).
        if crate::declarative_blocks::is_identity_block(old) || crate::declarative_blocks::is_identity_block(new) {
            continue;
        }
        let (Some(old_key), Some(new_key)) = (key_ancestor(old, &old_by_id), key_ancestor(new, &new_by_id)) else {
            continue;
        };
        // A value with children (a list, a call) is named only when it is the key's own value;
        // deeper containers are structure, reported by their own entries.
        let direct = |node: &SemanticNode, key: &SemanticNode| {
            node.id.rsplit_once('.').is_some_and(|(parent, _)| parent == key.id)
        };
        if (!old.children.is_empty() || !new.children.is_empty())
            && !(direct(old, old_key) && direct(new, new_key))
        {
            continue;
        }
        // A renamed key is its own change; only name a key both sides agree on. The same node
        // (one id, one type) whose label merely restates the edited value is still that key.
        let same_node = old_key.id == new_key.id && old_key.node_type == new_key.node_type;
        if old_key.node_type != new_key.node_type || (old_key.label != new_key.label && !same_node) {
            continue;
        }
        let context = key_context(new_key, &new_by_id);
        if !change.description.ends_with(&context) {
            change.description.push_str(&context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, node_type: &str, label: &str, children: Vec<SemanticNode>) -> SemanticNode {
        SemanticNode {
            id: id.into(), node_type: node_type.into(), label: label.into(),
            position: crate::NodePosition { start_line: 0, start_col: 0, end_line: 0, end_col: 1 },
            structural_hash: String::new(), children, parent_type: None, type_info: None, facts: None,
        }
    }

    /// `crm_field "title" { type = <kind>; searchable = true }` inside a model, as the MetaForge
    /// parser shapes it; `searchable` is present only when asked for.
    fn model(kind: &str, searchable: bool) -> SemanticNode {
        let binding = |id: &str, key: &str, value: SemanticNode| {
            node(id, "assignment", key, vec![node(&format!("{id}.0"), "operator", "=", vec![]), value])
        };
        let mut fields = vec![binding("0.0.0", "type", node("0.0.0.1", "type_expression", kind, vec![]))];
        if searchable {
            fields.push(binding("0.0.1", "searchable", node("0.0.1.1", "boolean", "true", vec![])));
        }
        node("0", "source_file", "model", vec![node("0.0", "block", "sales.lead.title", fields)])
    }

    fn draft<'a>(change_type: &'static str, description: &str, old: Option<&'a SemanticNode>, new: Option<&'a SemanticNode>) -> ChangeDraft<'a> {
        ChangeDraft {
            change_type, old_node: old, new_node: new, old_index: None, new_index: None,
            confidence: 1.0, description: description.into(), refactoring_kind: None, text_diff: None,
        }
    }

    #[test]
    fn a_go_mod_change_names_its_requirement() {
        let requirement = |version: &str, indirect: bool| {
            let mut parts = vec![
                node("0.0.0", "module_path", "a.b/c", vec![]),
                node("0.0.1", "version", version, vec![]),
            ];
            if indirect {
                parts.push(node("0.0.2", "indirect", "// indirect", vec![]));
            }
            node("0", "source_file", "source_file", vec![node("0.0", "require_spec", "a.b/c", parts)])
        };
        let (old, new) = (requirement("v1.0.0", false), requirement("v1.1.0", true));
        let (old_parts, new_parts) = (&old.children[0].children, &new.children[0].children);
        let mut changes = vec![
            draft("MODIFICATION", "Update version", Some(&old_parts[1]), Some(&new_parts[1])),
            draft("ADDITION", "Insert indirect", None, Some(&new_parts[2])),
        ];
        name_value_update_keys(&mut changes, &old, &new, "gomod");
        assert_eq!(changes[0].description, "Update version in require_spec('a.b/c')");
        assert_eq!(changes[1].description, "Insert indirect in require_spec('a.b/c')");
    }

    #[test]
    fn a_model_value_update_names_its_key_and_field() {
        let (old, new) = (model("text", false), model("long_text", true));
        let old_value = &old.children[0].children[0].children[1];
        let new_value = &new.children[0].children[0].children[1];
        let added = &new.children[0].children[1];
        let mut changes = vec![
            draft("MODIFICATION", "Update type_expression('text') -> type_expression('long_text')", Some(old_value), Some(new_value)),
            draft("ADDITION", "Insert -> assignment('searchable')", None, Some(added)),
        ];
        name_value_update_keys(&mut changes, &old, &new, "mfl");
        assert_eq!(
            changes[0].description,
            "Update type_expression('text') -> type_expression('long_text') in assignment('type') of block('sales.lead.title')"
        );
        assert_eq!(changes[1].description, "Insert -> assignment('searchable') in block('sales.lead.title')");

        // Applying the pass twice does not repeat the suffix.
        name_value_update_keys(&mut changes, &old, &new, "mfl");
        assert_eq!(changes[1].description, "Insert -> assignment('searchable') in block('sales.lead.title')");
    }
}
