//! What counts as a change of the order alone, on small trees.
use super::{moved_elsewhere, orders};
use crate::SemanticNode;
use serde_json::json;

fn leaf(id: &str, label: &str) -> serde_json::Value {
    json!({"id": id, "node_type": "item", "label": label, "structural_hash": label, "children": [],
        "position": {"start_line": 0, "start_col": 0, "end_line": 0, "end_col": 0}})
}

fn tree(groups: &[&[&str]]) -> SemanticNode {
    let children: Vec<_> = groups.iter().enumerate().map(|(g, labels)| {
        let mut group = leaf(&format!("0.{g}"), "group");
        group["structural_hash"] = json!(labels.join(","));
        group["children"] = labels.iter().enumerate().map(|(i, label)| leaf(&format!("0.{g}.{i}"), label)).collect();
        group
    }).collect();
    let mut root = leaf("0", "root");
    root["structural_hash"] = json!(format!("{groups:?}"));
    root["children"] = json!(children);
    serde_json::from_value(root).unwrap()
}

fn moved(old: &[&[&str]], new: &[&[&str]]) -> Option<Vec<Vec<(usize, usize)>>> {
    let (old, new) = (tree(old), tree(new));
    orders(&old, &new, false, "html").map(|all| all.into_iter().map(|order| order.moved).collect())
}

#[test]
fn only_a_change_of_the_order_is_one() {
    assert_eq!(moved(&[&["a", "b", "c"]], &[&["b", "a", "c"]]), Some(vec![vec![(1, 0)]]));
    // The last to the front is one move, not two.
    assert_eq!(moved(&[&["a", "b", "c"]], &[&["c", "a", "b"]]), Some(vec![vec![(2, 0)]]));
    assert_eq!(moved(&[&["a", "b"], &["x", "y"]], &[&["b", "a"], &["y", "x"]]).unwrap().len(), 2);
    // Something else changed too, so the order does not explain it.
    assert_eq!(moved(&[&["a", "b"], &["x", "y"]], &[&["b", "a"], &["x", "z"]]), None);
    assert_eq!(moved(&[&["a", "b"]], &[&["b", "c"]]), None);
    assert_eq!(moved(&[&["a", "b"]], &[&["b", "a", "c"]]), None);
    // An item that went to another list is not a change of the order.
    assert_eq!(moved(&[&["a"], &["b"]], &[&["b"], &["c"]]), None);
}

#[test]
fn members_that_are_looked_up_by_name_have_no_order() {
    let block = |labels: &[&str]| {
        let mut block = tree(&[labels]);
        for child in &mut block.children[0].children {
            child.node_type = if child.label.starts_with('#') { "block" } else { "assignment" }.to_owned();
        }
        block
    };
    let moved = |old: &[&str], new: &[&str], language| {
        let (old, new) = (block(old), block(new));
        orders(&old, &new, false, language).map(|all| all.into_iter().flat_map(|order| order.moved).collect::<Vec<_>>())
    };
    assert_eq!(moved(&["a", "b", "#c"], &["b", "#c", "a"], "mfl"), Some(vec![]));
    assert_eq!(moved(&["a", "#c", "#d"], &["#d", "a", "#c"], "mfl"), Some(vec![(2, 0)]));
    // The last of two with one name wins, and other languages say nothing about it.
    assert_eq!(moved(&["a", "a", "b"], &["b", "a", "a"], "mfl"), Some(vec![(2, 0)]));
    assert_eq!(moved(&["a", "b"], &["b", "a"], "proto"), Some(vec![(1, 0)]));
}

#[test]
fn a_node_below_another_parent_has_moved() {
    let moved = |old: &[&[&str]], new: &[&[&str]]| {
        let named = |groups: &[&[&str]]| {
            let mut all = tree(groups);
            all.children.iter_mut().enumerate().for_each(|(at, group)| group.label = format!("group {at}"));
            all
        };
        let (old, new) = (named(old), named(new));
        moved_elsewhere(&old, &new).map(|all| {
            let place = |node: super::Moved| format!("{}: {} -> {}", node.old.1.label, node.old.0.label, node.new.0.label);
            all.into_iter().map(place).collect::<Vec<_>>()
        })
    };
    assert_eq!(moved(&[&["a", "b"], &["c"]], &[&["a"], &["b", "c"]]), Some(vec!["b: group 0 -> group 1".to_owned()]));
    // An edit, or something that is only on one side, is not a move.
    assert_eq!(moved(&[&["a", "b"], &["c"]], &[&["a"], &["x", "c"]]), None);
    assert_eq!(moved(&[&["a", "b"], &["c"]], &[&["a"], &["b", "c", "d"]]), None);
    assert_eq!(moved(&[&["a", "b"]], &[&["a", "b"]]), None);
}
