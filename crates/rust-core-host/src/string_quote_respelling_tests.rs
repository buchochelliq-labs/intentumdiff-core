//! `core.string_literal.quote_respelling` on synthetic trees: the whole-document proof that
//! only plain string literals changed quote spelling (`"x"` <-> `'x'`).
use super::*;

/// `notify { <literal>: }` as `resource > string > string_content`, the shape the Puppet
/// component emits; `content` overrides the inner label to model a tree that disagrees.
fn resource(literal: &str) -> (String, SemanticNode) {
    let source = format!("notify {{ {literal}: }}\n");
    let start = "notify { ".len();
    let end = start + literal.len();
    let body = &literal[1..literal.len() - 1];
    let tree = serde_json::from_value(json!({
        "id": "0", "node_type": "resource", "label": "notify", "structural_hash": "r",
        "position": {"start_line": 0, "start_col": 0, "end_line": 1, "end_col": 0},
        "children": [{
            "id": "0.0", "node_type": "string", "label": literal, "structural_hash": "s",
            "position": {"start_line": 0, "start_col": start, "end_line": 0, "end_col": end},
            "children": [{
                "id": "0.0.0", "node_type": "string_content", "label": body, "structural_hash": "c",
                "position": {"start_line": 0, "start_col": start + 1, "end_line": 0, "end_col": end - 1},
                "children": [],
            }],
        }],
    }))
    .expect("valid synthetic tree");
    (source, tree)
}

fn proven(old: &str, new: &str, language: &str) -> bool {
    let ((old_source, old_tree), (new_source, new_tree)) = (resource(old), resource(new));
    string_quote_respelling_equivalent(&old_tree, &new_tree, &old_source, &new_source, language)
}

#[test]
fn plain_quote_respelling_is_proven() {
    assert!(proven("\"thisisa[bug]\"", "'thisisa[bug]'", "puppet"));
    assert!(proven("'a b'", "\"a b\"", "puppet"));
}

#[test]
fn identical_sources_are_not_a_respelling() {
    assert!(!proven("'a'", "'a'", "puppet"));
}

#[test]
fn escapes_and_interpolation_decline() {
    // Double quotes interpret these; single quotes do not, so the values may differ.
    for body in ["\\n", "$x", "${x}", "@x", "#{x}", "`x`", "it's"] {
        let (single, double) = (format!("'{body}'"), format!("\"{body}\""));
        assert!(!proven(&double, &single, "puppet"), "{body}");
    }
}

#[test]
fn value_change_declines() {
    assert!(!proven("\"a\"", "'b'", "puppet"));
}

#[test]
fn unlisted_language_declines() {
    // In C-family languages `'a'` is a character, not a string.
    assert!(!proven("\"a\"", "'a'", "c"));
    assert!(!proven("\"a\"", "'a'", "rust"));
}

#[test]
fn bytes_outside_the_literals_must_match() {
    let (old_source, old_tree) = resource("\"a\"");
    let (new_source, new_tree) = resource("'a'");
    let new_source = new_source.replace("notify", "notifx");
    assert!(!string_quote_respelling_equivalent(&old_tree, &new_tree, &old_source, &new_source, "puppet"));
}

#[test]
fn tree_shape_must_match() {
    let (old_source, old_tree) = resource("\"a\"");
    let (new_source, mut new_tree) = resource("'a'");
    new_tree.children[0].node_type = "concat".into();
    assert!(!string_quote_respelling_equivalent(&old_tree, &new_tree, &old_source, &new_source, "puppet"));
}
