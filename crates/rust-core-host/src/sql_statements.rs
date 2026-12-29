//! SQL statements are matched by place. One new statement at the top of a script then read as edits
//! and deletions inside every statement below it, and two that changed places as edits of their parts.
//! So each statement is looked for on the other side, first unchanged and then edited, and what is
//! reported is whole statements that came, went or moved, and the parts of those that were edited.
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

/// What a statement does and to what: `UPDATE a.b`. `None` for the name of a query, which has none.
fn subject(words: &[&str]) -> (Vec<String>, Option<String>) {
    const LEADING: &[&str] = &[
        "ALTER", "CREATE", "DECLARE", "DELETE", "DROP", "EXEC", "EXECUTE", "EXISTS", "FROM", "FUNCTION", "IF", "INDEX", "INSERT",
        "INTO", "MATERIALIZED", "MERGE", "NOT", "OR", "PROC", "PROCEDURE", "REPLACE", "SCHEMA", "SEQUENCE", "SET", "TABLE",
        "TEMP", "TEMPORARY", "TRIGGER", "TRUNCATE", "TYPE", "UNIQUE", "UPDATE", "VIEW",
    ];
    let does: Vec<String> = words.iter().map(|word| word.to_uppercase()).take_while(|word| LEADING.contains(&word.as_str())).collect();
    if does.is_empty() {
        return (words.first().map(|word| word.to_uppercase()).into_iter().collect(), None);
    }
    let rest = &words[does.len()..];
    let mut name = rest.first().map(|word| word.to_lowercase()).unwrap_or_default();
    for pair in rest.get(1..).unwrap_or_default().chunks_exact(2).take_while(|pair| pair[0] == ".") {
        name = format!("{name}.{}", pair[1].to_lowercase());
    }
    (does, Some(name))
}

/// The share of the words that two statements have in common, from 0 to 1.
fn likeness(a: &[&str], b: &[&str]) -> f64 {
    let mut count: HashMap<String, usize> = HashMap::new();
    a.iter().for_each(|word| *count.entry(word.to_lowercase()).or_default() += 1);
    let common = b.iter().filter(|word| match count.get_mut(&word.to_lowercase()) {
        Some(left) if *left > 0 => {
            *left -= 1;
            true
        }
        _ => false,
    });
    2.0 * common.count() as f64 / (a.len() + b.len()).max(1) as f64
}

/// The least [`likeness`] of a statement and its edited form.
const MIN_LIKENESS: f64 = 0.6;

/// Pairs of an old and a new statement that are the same one, edited: they do the same to the
/// same table, and each is the only best match of the other. A doubt leaves both out.
fn edited(old: &[(usize, &str)], new: &[(usize, &str)], language: &str) -> Vec<(usize, usize)> {
    let read = |side: &[(usize, &str)]| -> Vec<Vec<String>> {
        side.iter().map(|(_, text)| unparsed_text::words(text, language).into_iter().map(str::to_owned).collect()).collect()
    };
    let (a, b) = (read(old), read(new));
    let score = |x: &[String], y: &[String]| {
        let (x, y): (Vec<&str>, Vec<&str>) = (x.iter().map(String::as_str).collect(), y.iter().map(String::as_str).collect());
        if subject(&x) == subject(&y) { likeness(&x, &y) } else { 0.0 }
    };
    let table: Vec<Vec<f64>> = a.iter().map(|x| b.iter().map(|y| score(x, y)).collect()).collect();
    let only_best = |scores: &mut dyn Iterator<Item = f64>| {
        let scores: Vec<f64> = scores.collect();
        let best = scores.iter().copied().fold(MIN_LIKENESS, f64::max);
        let mut at = scores.iter().enumerate().filter(|(_, score)| **score >= best).map(|(at, _)| at);
        at.next().filter(|_| at.next().is_none())
    };
    (0..a.len()).filter_map(|x| {
        let y = only_best(&mut table[x].iter().copied())?;
        (only_best(&mut table.iter().map(|row| row[y])) == Some(x)).then_some((old[x].0, new[y].0))
    }).collect()
}

struct Sides<'s> {
    old: (&'s str, Vec<usize>),
    new: (&'s str, Vec<usize>),
}

impl Sides<'_> {
    fn text(side: &(&str, Vec<usize>), node: &SemanticNode) -> String {
        node_text(side.0, &side.1, node).unwrap_or_else(|| node.label.clone())
    }

    fn named(side: &(&str, Vec<usize>), node: &SemanticNode) -> String {
        format!("{}('{}')", node.node_type, Self::text(side, node).replace('\'', "\\'"))
    }

    /// The smallest parts in which two forms of one statement differ.
    fn edits<'a>(&self, old: &'a SemanticNode, new: &'a SemanticNode, out: &mut Vec<ChangeDraft<'a>>) {
        if same(old, new) {
            return;
        }
        let mut left: Vec<&SemanticNode> = new.children.iter().collect();
        let mut gone = Vec::new();
        let mut last = 0;
        let mut in_order = true;
        for child in &old.children {
            match left.iter().position(|other| same(child, other)) {
                Some(at) => {
                    in_order &= at >= last;
                    last = at;
                    left.remove(at);
                }
                None => gone.push(child),
            }
        }
        let alike = gone.len() == left.len() && gone.iter().zip(&left).all(|(a, b)| a.node_type == b.node_type);
        let own = |side: &(&str, Vec<usize>), node| opaque_payload::gaps_at(node, side.0, &side.1, &[]).unwrap_or_default().join(" ");
        let same_own = || unparsed_text::same(&own(&self.old, old), &own(&self.new, new), "sql");
        // A label that is the text of the node changes with its parts.
        let compact = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let is_text = |side, node: &SemanticNode| compact(&node.label) == compact(&Self::text(side, node));
        let same_label = old.label == new.label || (is_text(&self.old, old) && is_text(&self.new, new));
        if in_order && alike && !gone.is_empty() && same_label && same_own() {
            gone.into_iter().zip(left).for_each(|(a, b)| self.edits(a, b, out));
        } else if in_order && gone.is_empty() != left.is_empty() && old.node_type != "statement" {
            out.extend(gone.into_iter().map(|node| draft("DELETION", Some(node), None, format!("Delete {}", Self::named(&self.old, node)))));
            out.extend(left.into_iter().map(|node| draft("ADDITION", None, Some(node), format!("Insert -> {}", Self::named(&self.new, node)))));
        } else {
            let text = format!("Update {} -> {}", Self::named(&self.old, old), Self::named(&self.new, new));
            out.push(draft("MODIFICATION", Some(old), Some(new), text));
        }
    }

    fn reorder<'a>(&self, old: &'a SemanticNode, new: &'a SemanticNode, (from, to): (usize, usize)) -> ChangeDraft<'a> {
        let mut change = draft("MODIFICATION", Some(old), Some(new), if from == to {
            format!("Reorder {} relative to its siblings", Self::named(&self.old, old))
        } else {
            format!("Reorder {} from sibling {from} to {to}", Self::named(&self.old, old))
        });
        (change.old_index, change.new_index) = (Some(from), Some(to));
        change
    }
}

fn draft<'a>(
    change_type: &'static str,
    old_node: Option<&'a SemanticNode>,
    new_node: Option<&'a SemanticNode>,
    description: String,
) -> ChangeDraft<'a> {
    ChangeDraft {
        change_type, old_node, new_node, description, old_index: None, new_index: None,
        confidence: 0.85, refactoring_kind: None, text_diff: None,
    }
}

/// How the statements of one list became those of another.
struct Plan {
    /// (old place, new place) of each statement found unchanged, and of each that was edited.
    kept: Vec<(usize, usize)>,
    edited: Vec<(usize, usize)>,
    deleted: Vec<usize>,
    added: Vec<usize>,
    moved: Vec<(usize, usize)>,
}

fn plan(old: &[SemanticNode], new: &[SemanticNode], sides: &Sides, language: &str) -> Plan {
    let mut taken = vec![false; new.len()];
    // Equal ones keep their order.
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
    let mut added: Vec<usize> = (0..new.len()).filter(|&i| !taken[i]).collect();
    let texts = |side: &(&str, Vec<usize>), nodes: &[SemanticNode], at: &[usize]| -> Vec<(usize, String)> {
        at.iter().map(|&i| (i, Sides::text(side, &nodes[i]))).collect()
    };
    let (a, b) = (texts(&sides.old, old, &deleted), texts(&sides.new, new, &added));
    fn borrowed(side: &[(usize, String)]) -> Vec<(usize, &str)> {
        side.iter().map(|(at, text)| (*at, text.as_str())).collect()
    }
    let edited = edited(&borrowed(&a), &borrowed(&b), language);
    deleted.retain(|at| !edited.iter().any(|(from, _)| from == at));
    added.retain(|at| !edited.iter().any(|(_, to)| to == at));
    let mut all: Vec<(usize, usize)> = kept.iter().chain(&edited).copied().collect();
    all.sort_unstable();
    let still = longest_increasing_subsequence_positions(&all.iter().map(|(_, to)| *to).collect::<Vec<_>>());
    let moved = all.into_iter().enumerate().filter(|(at, _)| !still.contains(at)).map(|(_, pair)| pair).collect();
    Plan { kept, edited, deleted, added, moved }
}

pub(crate) fn report_whole_statement_changes<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) {
    if changes.is_empty() || !matches!(language, "sql" | "tsql") {
        return;
    }
    let sides = Sides { old: (old_source, line_starts(old_source)), new: (new_source, line_starts(new_source)) };
    let (old, new) = (&old_tree.children, &new_tree.children);
    if language == "tsql" {
        // Its statements are matched well, so only a move beside an edit is missing.
        let is_batches = old.len() == new.len() && old.iter().chain(new).all(|node| node.node_type == "batch");
        if is_batches && !changes.iter().any(|change| matches!(change.change_type, "MOVE" | "REORDER") || change.description.starts_with("Reorder")) {
            for (old, new) in old.iter().zip(new) {
                let plan = plan(&old.children, &new.children, &sides, language);
                changes.extend(plan.moved.into_iter().map(|(from, to)| sides.reorder(&old.children[from], &new.children[to], (from, to))));
            }
        }
        return;
    }
    if old.iter().chain(new).any(|n| n.node_type != "statement") {
        return;
    }
    let plan = plan(old, new, &sides, language);
    // Every statement is where it was: the edits in them are told apart already.
    let in_place = plan.moved.is_empty() && plan.added.is_empty() && plan.deleted.is_empty();
    // Statements that are left on both sides, with nothing else moved, may be edits of each other.
    let unclear = plan.moved.is_empty() && old.len() == new.len() && !plan.added.is_empty();
    if (plan.kept.is_empty() && plan.edited.is_empty()) || in_place || unclear {
        return;
    }
    changes.clear();
    for at in plan.added {
        changes.push(draft("ADDITION", None, Some(&new[at]), format!("Insert -> {}", Sides::named(&sides.new, &new[at]))));
    }
    for at in plan.deleted {
        changes.push(draft("DELETION", Some(&old[at]), None, format!("Delete {}", Sides::named(&sides.old, &old[at]))));
    }
    for (from, to) in plan.moved {
        changes.push(sides.reorder(&old[from], &new[to], (from, to)));
    }
    for (from, to) in plan.edited {
        sides.edits(&old[from], &new[to], changes);
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "statement_order_source_tests.rs"]
mod statement_order_source_tests;
