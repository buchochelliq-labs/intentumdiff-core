// Declarative blocks (#338, #339, #340, #341). The fixtures are real parser
// output: the MFL trees come from buchochelliq-labs/intentumdiff-metaforge-parser, the HCL
// trees from buchochelliq-labs/intentumdiff-terraform-parser, and one case carries the trees
// quoted in #338 verbatim (an older MFL plugin that labelled blocks `attribute note`).
use crate::*;

fn case(name: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/declarative_blocks.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no fixture case {name}"))
        .clone()
}

fn review(name: &str) -> Value {
    let c = case(name);
    serde_json::from_str(
        &finalize_review_impl(
            &c["old_tree"].to_string(),
            &c["new_tree"].to_string(),
            c["old_source"].as_str().unwrap(),
            c["new_source"].as_str().unwrap(),
            c["language"].as_str().unwrap(),
            "{}",
        )
        .unwrap(),
    )
    .unwrap()
}

/// (change_type, refactoring_kind, old label, new label) for every reported change.
fn summary(result: &Value) -> Vec<(String, String, String, String)> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_owned();
    result["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (s(&c["change_type"]), s(&c["refactoring_kind"]), s(&c["old_node"]["label"]), s(&c["new_node"]["label"])))
        .collect()
}

fn row(t: &str, k: &str, old: &str, new: &str) -> (String, String, String, String) {
    (t.to_owned(), k.to_owned(), old.to_owned(), new.to_owned())
}

#[test]
fn mfl_block_rename_is_one_rename_refactoring() {
    let result = review("mfl_attribute_rename");
    assert_eq!(
        summary(&result),
        vec![row("REFACTORING", "RENAME_SYMBOL", "kernel.users.display_name", "kernel.users.full_name")],
        "{result}"
    );
    assert_eq!(result["completeness"], completeness::COMPLETE, "{result}");
}

#[test]
fn hcl_resource_rename_is_one_rename_without_no_op_moves() {
    // #339: was MOVE string_lit, MODIFICATION template_literal, MOVE body, DELETE + ADD block.
    let result = review("hcl_resource_rename");
    assert_eq!(
        summary(&result),
        vec![row("REFACTORING", "RENAME_SYMBOL", "resource aws_instance web", "resource aws_instance app")],
        "{result}"
    );
}

#[test]
fn block_rename_controls_stay_unpromoted() {
    // A body edit means it is not "the same block, renamed".
    let edited = review("mfl_rename_with_body_edit_is_not_a_rename");
    assert!(
        summary(&edited).iter().all(|(t, k, _, _)| t != "REFACTORING" && k.is_empty()),
        "{edited}"
    );
    assert!(!summary(&edited).is_empty(), "the edit must still be reported: {edited}");
    // Two relabelled blocks with one shared body: which became which is a guess.
    let ambiguous = review("mfl_ambiguous_renames_stay_unpaired");
    assert!(
        summary(&ambiguous).iter().all(|(t, _, _, _)| t != "REFACTORING"),
        "{ambiguous}"
    );
    assert_eq!(summary(&ambiguous).len(), 2, "both relabels stay reported: {ambiguous}");
}

#[test]
fn mfl_block_moved_between_parents_is_one_move() {
    // Path-qualified labels: the move changes `kernel.users.` to `kernel.accounts.`.
    let result = review("mfl_attribute_move_qualified_labels");
    assert_eq!(
        summary(&result),
        vec![row("MOVE", "", "kernel.users.note", "kernel.accounts.note")],
        "{result}"
    );
}

#[test]
fn issue_338_trees_report_the_move_instead_of_dropping_it() {
    // The trees quoted in #338: same label on both sides, same depth, different parent. The
    // move used to be suppressed as `block` move noise, leaving 0 changes and an incomplete
    // review (unexplained_source_delta).
    let result = review("mfl_attribute_move_issue_338_trees");
    assert_eq!(summary(&result), vec![row("MOVE", "", "attribute note", "attribute note")], "{result}");
    assert_eq!(result["completeness"], completeness::COMPLETE, "{result}");
}

#[test]
fn hcl_nested_block_move_is_reported_without_body_noise() {
    // #338 control: `ingress` moves between two resources whose attributes are identical.
    let result = review("hcl_nested_block_move");
    // Was: MOVE body -> body twice (the matcher cross-pairs the identical resource bodies),
    // DELETE ingress, ADD ingress.
    assert_eq!(summary(&result), vec![row("MOVE", "", "ingress", "ingress")], "{result}");
}

#[test]
fn value_reshaped_from_leaf_to_container_is_one_modification() {
    // `type = text` -> `type = varchar(512)`: the leaf type_expression gains type_arguments.
    let result = review("mfl_value_reshape");
    assert_eq!(
        summary(&result),
        vec![row("MODIFICATION", "", "text", "varchar(512)")],
        "{result}"
    );
}

#[test]
fn mfl_blocks_count_their_assignments_as_attributes() {
    // #341: MFL `assignment` children are keyed bindings, so blocks no longer report
    // attribute_count 0.
    let c = case("mfl_attribute_rename");
    let mut tree: SemanticNode = serde_json::from_value(c["old_tree"].clone()).unwrap();
    enrich_tree_facts(&mut tree);
    fn find<'a>(n: &'a SemanticNode, label: &str) -> Option<&'a SemanticNode> {
        if n.label == label {
            return Some(n);
        }
        n.children.iter().find_map(|c| find(c, label))
    }
    let column = find(&tree, "kernel.users.id").expect("column block");
    assert_eq!(column.facts.as_ref().unwrap()["attribute_count"], 1, "{:?}", column.facts);
    let entity = find(&tree, "kernel.users").expect("entity block");
    assert_eq!(entity.facts.as_ref().unwrap()["attribute_count"], 0, "{:?}", entity.facts);
    assert_eq!(entity.facts.as_ref().unwrap()["nested_block_count"], 3, "{:?}", entity.facts);
}

#[test]
fn block_attribute_rule_keeps_code_bodies_and_honours_declarations() {
    fn node(id: &str, node_type: &str, label: &str, children: Vec<SemanticNode>) -> SemanticNode {
        SemanticNode {
            id: id.to_owned(),
            node_type: node_type.to_owned(),
            label: label.to_owned(),
            position: NodePosition { start_line: 0, start_col: 0, end_line: 0, end_col: 1 },
            structural_hash: id.to_owned(),
            children,
            parent_type: None,
            type_info: None,
            facts: None,
        }
    }
    let value = || node("v", "integer", "1", vec![]);
    // A Python body is `block` labelled `block`: its assignments are statements, not attributes.
    let body = node("b", "block", "block", vec![node("a", "assignment", "x", vec![value()])]);
    assert_eq!(node_facts::derive_resource_facts(&body).unwrap()["attribute_count"], 0);
    // In a named block the same shape is a keyed binding.
    let named = node("b", "block", "kernel.t.c", vec![node("a", "assignment", "type", vec![value()])]);
    assert_eq!(node_facts::derive_resource_facts(&named).unwrap()["attribute_count"], 1);
    // The live review keeps the `=` token in the tree; it is not a second value.
    let with_operator = node("b", "block", "kernel.t.c", vec![node("a", "assignment", "type",
        vec![node("o", "operator", "=", vec![]), value()])]);
    assert_eq!(node_facts::derive_resource_facts(&with_operator).unwrap()["attribute_count"], 1);
    // A binding with two value children is not structurally a pair, unless the parser says so.
    let two = || vec![value(), node("w", "integer", "2", vec![])];
    let undeclared = node("b", "block", "kernel.t.c", vec![node("a", "property", "range", two())]);
    assert_eq!(node_facts::derive_resource_facts(&undeclared).unwrap()["attribute_count"], 0);
    let mut declared_child = node("a", "property", "range", two());
    declared_child.facts = Some(json!({"shape": "pair"}));
    let declared = node("b", "block", "kernel.t.c", vec![declared_child]);
    assert_eq!(node_facts::derive_resource_facts(&declared).unwrap()["attribute_count"], 1);
}

#[test]
fn mfl_block_moved_and_edited_reports_the_move_and_the_edit() {
    // #338 case 4: move `note` from A to B AND change `type = text` -> `string`. The matcher
    // leaves the blocks unpaired but pairs their content across them; the move used to vanish
    // as container noise, leaving only the type edit.
    let result = review("mfl_attribute_move_with_edit");
    let rows = summary(&result);
    assert!(rows.contains(&row("MOVE", "", "A.note", "B.note")), "the move must be reported: {result}");
    assert!(
        rows.iter().any(|(t, _, old, new)| t == "MODIFICATION" && old == "text" && new == "string"),
        "the type edit must stay: {result}"
    );
    assert_eq!(rows.len(), 2, "no other changes: {result}");
    assert_eq!(result["completeness"], completeness::COMPLETE, "{result}");
}

#[test]
fn same_name_block_with_an_unrelated_body_is_not_promoted_to_a_move() {
    // Control: nothing inside the old `note` relates to the new one, so there is no evidence of
    // a move. It stays a deletion and an addition.
    let result = review("mfl_same_name_unrelated_body_stays_add_delete");
    let rows = summary(&result);
    assert!(!rows.iter().any(|(t, _, _, _)| t == "MOVE"), "{result}");
    assert!(rows.contains(&row("DELETION", "", "A.note", "")), "{result}");
    assert!(rows.contains(&row("ADDITION", "", "", "B.note")), "{result}");
}
