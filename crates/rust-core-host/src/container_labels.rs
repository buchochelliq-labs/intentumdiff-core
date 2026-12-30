//! A container's label can be a copy of its source: the whole list `[ 'a', 'b' ]`, with its line
//! breaks and comments. Then a blank line or a comment in the list changed the label, and the
//! review said that the list changed.
//!
//! What such a node means is in its children and in the text between them, and both are compared
//! on their own. So its label is only a name for it, and is written here without the layout.

use crate::{code_spacing::label_hash, opaque_payload::span_at, unparsed_text, SemanticNode};

/// Text whose spaces count is not a container, although it can have children: `"a  ${b}"`.
fn holds_text(node_type: &str) -> bool {
    const TEXT: &[&str] = &[
        "string", "char", "regex", "template", "text", "heredoc", "quoted", "comment", "doc", "jsx",
        "xml", "markup", "command", "sigil", "atom", "symbol", "interpolat",
    ];
    TEXT.iter().any(|part| node_type.contains(part))
}

/// A list, a map, a tuple or a group in brackets.
fn is_container(node: &SemanticNode) -> bool {
    let is_empty = || node.label.chars().all(|c| c.is_whitespace() || "()[]{}".contains(c));
    (!node.children.is_empty() || is_empty()) && node.label.starts_with(['[', '{', '(', '<', '%', '#']) && !holds_text(&node.node_type)
}

/// Where parsers cut a label, and so where a cut label ends: at the same place on both sides,
/// however the source is laid out.
const LONGEST_CUT: usize = 120;

pub(crate) fn normalize(tree: &mut SemanticNode, source: &str, language: &str) {
    fn apply(node: &mut SemanticNode, source: &str, lines: &[usize], language: &str) -> bool {
        // Only a hash that is made of the label and the children, and of nothing else, can follow.
        let plain = node.structural_hash == label_hash(node);
        // Some parsers cut a long label.
        let copied = || {
            let (from, to) = span_at(node, source, lines)?;
            let text = &source[from..to];
            // A shorter label is whole: `(a, b)` names the declaration `(a, b) = c`.
            let cut = text.starts_with(node.label.as_str())
                && text.len() > node.label.len()
                && node.label.chars().count() >= LONGEST_CUT;
            (cut || text == node.label).then(|| {
                let whole = unparsed_text::on_one_line(text, language);
                if cut { whole.chars().take(LONGEST_CUT).collect() } else { whole }
            })
        };
        let label = is_container(node).then(copied).flatten().filter(|label| *label != node.label);
        let mut changed = label.is_some();
        for child in &mut node.children {
            changed |= apply(child, source, lines, language);
        }
        if let Some(label) = label {
            node.label = label;
        }
        if changed && plain {
            node.structural_hash = label_hash(node);
        }
        changed
    }
    if crate::entity_anchors::anchor_language(language) {
        apply(tree, source, &crate::rust_line_offsets(source), language);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(node_type: &str, label: &str, end: (u32, u32), children: Vec<SemanticNode>) -> SemanticNode {
        let id = if children.is_empty() { "0.0" } else { "0" };
        let mut node: SemanticNode = serde_json::from_value(serde_json::json!({
            "id": id, "node_type": node_type, "label": label, "structural_hash": "", "children": [],
            "position": {"start_line": 0, "start_col": 0, "end_line": end.0, "end_col": end.1},
        }))
        .expect("node");
        node.children = children;
        node.structural_hash = label_hash(&node);
        node
    }

    fn normalized(node_type: &str, source: &str) -> SemanticNode {
        let last = source.rsplit('\n').next().unwrap_or_default().len() as u32;
        let child = node("number", "1", (0, 0), vec![]);
        let mut tree = node(node_type, source, (source.matches('\n').count() as u32, last), vec![child]);
        normalize(&mut tree, source, "dart");
        tree
    }

    #[test]
    fn layout_and_comments_are_not_in_the_label_of_a_list() {
        let plain = normalized("list_literal", "[1, a(2), 'b  c']");
        assert_eq!(plain.label, "[1, a(2), 'b  c']");
        for other in ["[\n  1,\n\n  a( 2 ),\n  'b  c',\n]", "[\n  // one\n  1, a(2), /* x */ 'b  c' ]"] {
            let other = normalized("list_literal", other);
            assert_eq!((other.label, other.structural_hash), (plain.label.clone(), plain.structural_hash.clone()));
        }
    }

    #[test]
    fn a_label_that_the_parser_cut_is_the_same_for_any_layout() {
        let long = format!("[1, {}]", "word, ".repeat(60));
        let label = |source: &str| {
            let cut: String = source.chars().take(120).collect();
            let last = source.rsplit('\n').next().unwrap().len() as u32;
            let mut tree = node("list_literal", &cut, (source.matches('\n').count() as u32, last), vec![node("number", "1", (0, 0), vec![])]);
            normalize(&mut tree, source, "dart");
            tree.label
        };
        assert_eq!(label(&long), label(&long.replacen(", ", ",\n\n    // note\n  ", 3)));
        assert_ne!(label(&long), label(&long.replacen("word", "other", 1)));
    }

    /// Only one of these labels is the start of its source, so only one was written again.
    #[test]
    fn the_names_that_a_declaration_takes_apart_are_not_a_cut_label() {
        for source in ["(a, b) = c", "(a,\n  b) = c"] {
            let last = source.rsplit('\n').next().unwrap().len() as u32;
            let children = vec![node("identifier", "a", (0, 0), vec![])];
            let mut tree = node("variable_declarator", "(a, b)", (source.matches('\n').count() as u32, last), children);
            normalize(&mut tree, source, "kotlin");
            assert_eq!(tree.label, "(a, b)");
        }
    }

    #[test]
    fn other_words_and_text_stay() {
        let label = |node_type, source| normalized(node_type, source).label;
        assert_ne!(label("list_literal", "[1, 2]"), label("list_literal", "[1, 3]"));
        assert_ne!(label("list_literal", "['a  b']"), label("list_literal", "['a b']"));
        assert_ne!(label("list_literal", "[a b]"), label("list_literal", "[ab]"));
        assert_ne!(label("list_literal", "[a, b]"), label("list_literal", "[a b]"));
        let mut empty = node("list", "[\n]", (1, 1), vec![]);
        normalize(&mut empty, "[\n]", "haskell");
        assert_eq!(empty.label, "[]");
        assert_eq!(label("string_literal", "[a  b]"), "[a  b]");
    }
}
