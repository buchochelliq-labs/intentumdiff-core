//! Order changes in data lists (#399): JSON arrays, YAML sequences, TOML arrays and arrays of
//! tables, and XML child elements are ordered, so moving an item is a change.
//!
//! Items are matched by exact content, then edited items by their id or name. Only items whose
//! relative order differs are reported, so an insertion that shifts later items is never a move.
//! Each moved item is reported once: the matcher's own drafts for the move are replaced. An item
//! that was also edited keeps its edits. An edited item without a name cannot be followed.
//! In the same way, a value that is equal on both sides carries no change inside it.
use crate::keyed_data::keyed_generic_label;
use crate::source_text::line_starts;
use crate::xml_schema::{xml_schema_coordinate_fn, XmlCoordinateFn};
use crate::{ChangeDraft, SemanticNode};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};

/// More moved items than this in one list become one change for the list.
const MAX_MOVES_PER_LIST: usize = 10;
/// Lists longer than this are compared for order, but get one change for the list.
const MAX_LOCATED_ITEMS: usize = 2_000;
const MAX_NAME_CHARS: usize = 60;

/// Rule id of the proof that only the spelling of YAML nulls (`null`, `~`, empty) changed.
pub(crate) const YAML_NULL_RULE: &str = "keyed_data.yaml_null_respelling";

type Digests<'a> = HashMap<&'a str, [u8; 32]>;

struct Side<'a> {
    source: &'a str,
    starts: Vec<usize>,
    digests: Digests<'a>,
    language: &'a str,
    /// Mapping members may be compared in any order.
    unordered: bool,
    /// Untagged null spellings may be compared as one value.
    nulls: bool,
    /// The identity an XML schema gives an element, such as a package reference's name.
    coordinate: Option<XmlCoordinateFn>,
}

fn applies(language: &str) -> bool {
    matches!(language, "json" | "yaml" | "toml" | "xml")
}

fn is_mapping(node: &SemanticNode, language: &str) -> bool {
    match language {
        "json" => node.node_type == "object",
        "yaml" => matches!(node.node_type.as_str(), "block_mapping" | "flow_mapping"),
        "toml" => matches!(node.node_type.as_str(), "document" | "table" | "inline_table" | "table_array_element"),
        _ => false,
    }
}

fn is_pair(node: &SemanticNode) -> bool {
    matches!(node.node_type.as_str(), "pair" | "block_mapping_pair" | "flow_pair")
}

fn is_null(node: &SemanticNode) -> bool {
    node.node_type == "null_scalar"
        || (matches!(node.node_type.as_str(), "plain_scalar" | "flow_node")
            && node.children.len() == 1 && is_null(&node.children[0]))
}

impl<'a> Side<'a> {
    fn new(tree: &'a SemanticNode, source: &'a str, language: &'a str) -> Option<Self> {
        // The same conditions as `unordered_mapping_equivalent`: an alias must follow its anchor,
        // a merge key depends on order, and an escape could spell one key twice. A tag can make
        // `null` a string.
        let unordered = match language {
            "yaml" => !source.contains(['&', '*', '!']) && !source.contains("<<"),
            "toml" => !source.contains("[["),
            _ => !source.contains('\\'),
        };
        let nulls = language == "yaml" && !source.contains('!');
        let mut side = Self { source, starts: line_starts(source), digests: HashMap::new(), language, unordered, nulls,
            coordinate: (language == "xml").then(|| xml_schema_coordinate_fn(tree, tree)).flatten() };
        side.digest(tree)?;
        Some(side)
    }

    fn span(&self, node: &SemanticNode) -> Option<(usize, usize)> {
        let p = &node.position;
        let start = self.starts.get(p.start_line as usize)? + p.start_col as usize;
        let end = self.starts.get(p.end_line as usize)? + p.end_col as usize;
        (start <= end && self.source.get(start..end).is_some()).then_some((start, end))
    }

    /// Source between children, without layout and separators.
    fn gap(&self, start: usize, end: usize) -> String {
        let text = &self.source[start..end];
        if self.language == "xml" { return text.split_whitespace().collect::<Vec<_>>().join(" "); }
        text.trim_matches(|c: char| c.is_whitespace() || c == ',').to_owned()
    }

    fn text(&self, node: &SemanticNode) -> Option<&'a str> {
        self.span(node).map(|(start, end)| self.source[start..end].trim())
    }

    /// Content identity: exact source bytes of the leaves, with mapping members in any order.
    /// `None` when a span is unusable, which declines the whole comparison.
    fn digest(&mut self, node: &'a SemanticNode) -> Option<[u8; 32]> {
        let children = node.children.iter().map(|c| self.digest(c)).collect::<Option<Vec<_>>>()?;
        let mut hash = Sha256::new();
        let mut part = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        if self.nulls && is_null(node) {
            part(b"yaml-null");
        } else if node.children.is_empty() {
            part(node.node_type.as_bytes());
            let text = self.text(node)?;
            // `-` with nothing after it is a list item whose value is null.
            if self.nulls && node.node_type == "block_sequence_item" && text == "-" {
                part(&1u64.to_le_bytes());
                part(b"-");
                part(&null_digest());
            } else {
                part(text.as_bytes());
            }
        } else {
            part(node.node_type.as_bytes());
            // YAML and JSON container labels are positions or copies of their content; a tag is not.
            if !matches!(self.language, "yaml" | "json") || node.label.starts_with('!') {
                part(node.label.as_bytes());
            }
            // Source the parser leaves out of the tree, such as a quoted TOML table name or XML text.
            let (start, end) = self.span(node)?;
            let (mut at, mut gaps) = (start, Vec::new());
            for child in &node.children {
                let (child_start, child_end) = self.span(child)?;
                if child_start < at || child_end > end { return None; }
                gaps.push(self.gap(at, child_start));
                at = child_end;
            }
            gaps.push(self.gap(at, end));
            // Where XML text stands between elements matters; elsewhere an empty gap says nothing.
            if self.language != "xml" { gaps.retain(|gap| !gap.is_empty()); }
            part(&(gaps.len() as u64).to_le_bytes());
            for gap in &gaps { part(gap.as_bytes()); }
            let mut children = children;
            // `key:` with nothing after it has the value null.
            if self.nulls && is_pair(node) && children.len() == 1 && self.text(node)?.ends_with(':') {
                children.push(null_digest());
            }
            if self.unordered && is_mapping(node, self.language) {
                let keys: HashSet<&str> = node.children.iter().filter_map(|c| self.key(c)).collect();
                if keys.len() == children.len() {
                    children.sort_unstable();
                }
            }
            for child in &children { part(child); }
        }
        let digest: [u8; 32] = hash.finalize().into();
        self.digests.insert(node.id.as_str(), digest);
        Some(digest)
    }

    fn key(&self, node: &'a SemanticNode) -> Option<&'a str> {
        match self.language {
            "toml" => (!node.label.is_empty()).then_some(node.label.as_str()),
            _ if is_pair(node) => node.children.first().and_then(|key| self.text(key)),
            _ => None,
        }
    }

    /// The id or name that identifies an item while its other content changes.
    fn identity(&self, node: &'a SemanticNode) -> Option<String> {
        let child = |kind: &str| ["id", "name", "key"].iter().find_map(|key| node.children.iter().find(|c| {
            let label = c.label.split('=').next().unwrap_or("");
            c.node_type == kind && label.eq_ignore_ascii_case(key)
        }));
        match self.language {
            "toml" => child("pair").and_then(|pair| self.text(pair)).map(str::to_owned),
            "xml" => Some(format!("{} {}", node.label, child("attribute").map_or("", |a| a.label.as_str()))),
            _ => is_named(node).then(|| node.label.clone()),
        }
    }

    fn of(&self, node: &SemanticNode) -> Option<&[u8; 32]> {
        self.digests.get(node.id.as_str())
    }

    /// The ordered lists directly inside `node`, by name (arrays of tables share a parent).
    fn lists(&self, node: &'a SemanticNode) -> Vec<(&'a str, Vec<&'a SemanticNode>)> {
        let kind = node.node_type.as_str();
        match self.language {
            "json" | "toml" if kind == "array" => vec![("", node.children.iter().collect())],
            "yaml" if matches!(kind, "block_sequence" | "flow_sequence") => vec![("", node.children.iter().collect())],
            "xml" if kind == "element" =>
                // A known schema looks these up by name, so their order says nothing.
                vec![("", node.children.iter().filter(|c| c.node_type == "element"
                    && self.coordinate.as_ref().is_none_or(|key| key(c).is_none())).collect())],
            "toml" if kind == "document" => {
                let mut groups: Vec<(&str, Vec<&SemanticNode>)> = Vec::new();
                for child in node.children.iter().filter(|c| c.node_type == "table_array_element") {
                    match groups.iter_mut().find(|(label, _)| *label == child.label) {
                        Some((_, items)) => items.push(child),
                        None => groups.push((child.label.as_str(), vec![child])),
                    }
                }
                groups
            }
            _ => Vec::new(),
        }
    }

    /// What a reader calls this item: its id or name, else its own text.
    fn name(&self, node: &SemanticNode) -> String {
        let label = node.label.trim();
        let text = if (self.language == "xml" && !label.is_empty()) || (self.language != "toml" && is_named(node)) {
            label.to_owned()
        } else {
            let text = self.text(node).unwrap_or(label);
            let text = if node.node_type == "block_sequence_item" { text.strip_prefix('-').unwrap_or(text) } else { text };
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        if text.chars().count() <= MAX_NAME_CHARS { return text; }
        text.chars().take(MAX_NAME_CHARS - 1).chain(['…']).collect()
    }
}

fn null_digest() -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(9u64.to_le_bytes());
    hash.update(b"yaml-null");
    hash.finalize().into()
}

/// Items not yet matched that carry the same id or name, where no other item on that side does.
fn named_pairs<'a>(old_items: &[&'a SemanticNode], new_items: &[&'a SemanticNode], a: &Side<'a>, b: &Side<'a>,
    settled: &Settled<'a>) -> Vec<(usize, usize)> {
    fn index<'a>(items: &[&'a SemanticNode], side: &Side<'a>) -> HashMap<(String, String), Vec<usize>> {
        let mut names: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (at, item) in items.iter().enumerate() {
            if let Some(name) = side.identity(item) { names.entry((item.node_type.clone(), name)).or_default().push(at); }
        }
        names
    }
    let (left, right) = (index(old_items, a), index(new_items, b));
    let mut pairs: Vec<(usize, usize)> = left.iter().filter_map(|(name, from)| match (from.as_slice(), right.get(name)?.as_slice()) {
        (&[from], &[to]) if !settled.old.contains(old_items[from].id.as_str()) && !settled.new.contains(new_items[to].id.as_str()) =>
            Some((from, to)),
        _ => None,
    }).collect();
    pairs.sort_unstable();
    pairs
}

/// The item and the YAML wrappers down to its value.
fn wrappers(node: &SemanticNode) -> Vec<&SemanticNode> {
    let value = value_node(node);
    let mut chain = vec![node];
    while !std::ptr::eq(chain[chain.len() - 1], value) { chain.push(&chain[chain.len() - 1].children[0]); }
    chain
}

/// The node a change is drawn on: the value itself rather than the YAML wrappers around it.
fn value_node(mut node: &SemanticNode) -> &SemanticNode {
    while node.children.len() == 1
        && matches!(node.node_type.as_str(), "block_sequence_item" | "flow_sequence_item" | "flow_node" | "block_node")
    {
        node = &node.children[0];
    }
    node
}

fn collect_ids<'a>(node: &'a SemanticNode, ids: &mut HashSet<&'a str>) {
    ids.insert(node.id.as_str());
    for child in &node.children { collect_ids(child, ids); }
}

#[derive(Default)]
struct Settled<'a> {
    old: HashSet<&'a str>,
    new: HashSet<&'a str>,
}

#[derive(Default)]
struct Found<'a> {
    moves: Vec<ChangeDraft<'a>>,
    old_ids: HashSet<&'a str>,
    new_ids: HashSet<&'a str>,
    /// Pairs whose move is not reported by itself: an edited item, whose move is reported here,
    /// and what an XML element carries with it.
    in_place: HashSet<(&'a str, &'a str)>,
}

impl<'a> Found<'a> {
    fn unchanged(&mut self, old: &'a SemanticNode, new: &'a SemanticNode) {
        collect_ids(old, &mut self.old_ids);
        collect_ids(new, &mut self.new_ids);
    }

    fn carried(&mut self, old: &'a SemanticNode, new: &'a SemanticNode) {
        self.in_place.insert((old.id.as_str(), new.id.as_str()));
        for (child, other) in old.children.iter().zip(&new.children) { self.carried(child, other); }
    }
}

fn compare<'a>(old: &'a SemanticNode, new: &'a SemanticNode, a: &Side<'a>, b: &Side<'a>, found: &mut Found<'a>) {
    if a.of(old) == b.of(new) {
        // XML whitespace is collapsed here although it can be content, so it does not prove that
        // nothing changed, only that this value did not move within its parent.
        if a.language != "xml" { found.unchanged(old, new); } else { found.carried(old, new); }
        return;
    }
    // Children already paired as list items need no further look. Ids are positions, so each
    // side has its own set.
    let mut settled = Settled::default();
    if old.node_type == new.node_type {
        let new_lists = b.lists(new);
        for (name, old_items) in a.lists(old) {
            let Some((_, new_items)) = new_lists.iter().find(|(other, _)| *other == name) else { continue };
            compare_list(old, &old_items, new_items, a, b, found, &mut settled);
        }
    }
    let left: Vec<&SemanticNode> = old.children.iter().filter(|c| !settled.old.contains(c.id.as_str())).collect();
    let right: Vec<&SemanticNode> = new.children.iter().filter(|c| !settled.new.contains(c.id.as_str())).collect();
    if is_mapping(old, a.language) && is_mapping(new, b.language) {
        let mut by_key: HashMap<&str, Vec<&SemanticNode>> = HashMap::new();
        for child in &right { if let Some(key) = b.key(child) { by_key.entry(key).or_default().push(child); } }
        for child in &left {
            // A repeated key names no single counterpart.
            let Some(key) = a.key(child) else { continue };
            if left.iter().filter(|c| a.key(c) == Some(key)).count() != 1 { continue; }
            if let Some([other]) = by_key.get(key).map(Vec::as_slice) { compare(child, other, a, b, found); }
        }
        return;
    }
    if left.len() == right.len() {
        for (child, other) in left.into_iter().zip(right) {
            if child.node_type == other.node_type { compare(child, other, a, b, found); }
        }
    }
}

/// Whether the label is this item's own id or name rather than its position or its kind.
fn is_named(node: &SemanticNode) -> bool {
    let label = node.label.trim();
    !label.is_empty() && label != "-" && !(label.starts_with('[') && label.ends_with(']'))
        && !node.children.is_empty() && !keyed_generic_label(label, &node.node_type)
}

/// The items that stay put: a longest run of `(from, to)` pairs already in the new order,
/// preferring items whose position did not change (a reversed list keeps its middle item).
fn stationary(pairs: &[(usize, usize)]) -> HashSet<usize> {
    let score = |at: usize| (1usize, usize::from(pairs[at].0 == pairs[at].1));
    let mut best: Vec<((usize, usize), Option<usize>)> = Vec::with_capacity(pairs.len());
    for at in 0..pairs.len() {
        let before = (0..at).filter(|earlier| pairs[*earlier].1 < pairs[at].1).map(|earlier| (best[earlier].0, earlier))
            .max_by(|x, y| x.0.cmp(&y.0).then(y.1.cmp(&x.1)));
        let own = score(at);
        best.push(match before {
            Some((total, earlier)) => ((total.0 + own.0, total.1 + own.1), Some(earlier)),
            None => (own, None),
        });
    }
    let mut kept = HashSet::new();
    let mut cursor = (0..best.len()).max_by(|x, y| best[*x].0.cmp(&best[*y].0).then(y.cmp(x)));
    while let Some(at) = cursor {
        kept.insert(at);
        cursor = best[at].1;
    }
    kept
}

#[allow(clippy::too_many_arguments)]
fn compare_list<'a>(parent: &'a SemanticNode, old_items: &[&'a SemanticNode], new_items: &[&'a SemanticNode],
    a: &Side<'a>, b: &Side<'a>, found: &mut Found<'a>, settled: &mut Settled<'a>) {
    let mut places: HashMap<&[u8; 32], VecDeque<usize>> = HashMap::new();
    for (index, item) in new_items.iter().enumerate() {
        if let Some(digest) = b.of(item) { places.entry(digest).or_default().push_back(index); }
    }
    let pairs: Vec<(usize, usize)> = old_items.iter().enumerate()
        .filter_map(|(index, item)| Some((index, places.get_mut(a.of(item)?)?.pop_front()?))).collect();
    // Equal items pair up in order, so a duplicate can look moved when one was only added or
    // removed (`1,2,1` to `2,1`). Only values that occur equally often on both sides say so.
    let mut balance: HashMap<&[u8; 32], isize> = HashMap::new();
    for digest in old_items.iter().filter_map(|i| a.of(i)) { *balance.entry(digest).or_default() += 1; }
    for digest in new_items.iter().filter_map(|i| b.of(i)) { *balance.entry(digest).or_default() -= 1; }
    let pairs: Vec<(usize, usize)> = pairs.into_iter()
        .filter(|(index, _)| a.of(old_items[*index]).is_some_and(|d| balance.get(d) == Some(&0))).collect();
    for (from, to) in &pairs {
        settled.old.insert(old_items[*from].id.as_str());
        settled.new.insert(new_items[*to].id.as_str());
        if a.language != "xml" { found.unchanged(old_items[*from], new_items[*to]); }
    }
    let edited = named_pairs(old_items, new_items, a, b, settled);
    for (from, to) in &edited {
        settled.old.insert(old_items[*from].id.as_str());
        settled.new.insert(new_items[*to].id.as_str());
        compare(old_items[*from], new_items[*to], a, b, found);
    }
    let unchanged = pairs.clone();
    let mut pairs = pairs;
    pairs.extend(&edited);
    pairs.sort_unstable();
    if pairs.windows(2).all(|pair| pair[0].1 < pair[1].1) { return; }

    for (from, to) in &edited {
        for old in wrappers(old_items[*from]) {
            for new in wrappers(new_items[*to]) { found.in_place.insert((old.id.as_str(), new.id.as_str())); }
        }
    }
    if a.language == "xml" {
        for (from, to) in &unchanged { found.unchanged(old_items[*from], new_items[*to]); }
    }
    let moved: Vec<(usize, usize)> = if pairs.len() > MAX_LOCATED_ITEMS { Vec::new() } else {
        let stationary = stationary(&pairs);
        pairs.iter().enumerate().filter(|(at, _)| !stationary.contains(at)).map(|(_, pair)| *pair).collect()
    };
    let mut report = |(from, to): (usize, usize), description: Option<String>| {
        let (item, other) = (value_node(old_items[from]), value_node(new_items[to]));
        let description = description.unwrap_or_else(|| {
            // Its neighbours can change around an item that keeps its position.
            let how = if from == to { "relative to its neighbours".to_owned() } else { format!("from position {} to {}", from + 1, to + 1) };
            format!("Move {}('{}') {how}", item.node_type, a.name(old_items[from]))
        });
        found.moves.push(ChangeDraft {
            change_type: "MOVE", old_node: Some(item), new_node: Some(other), old_index: Some(from), new_index: Some(to),
            confidence: 0.95, description, refactoring_kind: None, text_diff: None,
        });
    };
    if moved.is_empty() || moved.len() > MAX_MOVES_PER_LIST {
        // Drawn on the first item out of order: the list itself could be the whole file.
        if let Some(pair) = pairs.windows(2).find(|pair| pair[0].1 > pair[1].1) {
            report(pair[1], Some(format!("Reorder {} items in {}", pairs.len(), parent.node_type)));
        }
        return;
    }
    for pair in moved { report(pair, None); }
}

/// Report each list item that moved, in place of whatever the matcher made of it.
pub(crate) fn report_moves<'a>(changes: &mut Vec<ChangeDraft<'a>>, old: &'a SemanticNode, new: &'a SemanticNode,
    old_source: &'a str, new_source: &'a str, language: &'a str) {
    if !applies(language) || old_source == new_source { return; }
    let (Some(a), Some(b)) = (Side::new(old, old_source, language), Side::new(new, new_source, language)) else { return };
    let mut found = Found::default();
    compare(old, new, &a, &b, &mut found);
    // These values are the same on both sides, so a draft wholly about them is not an edit.
    changes.retain(|change| {
        !(change.old_node.is_none_or(|n| found.old_ids.contains(n.id.as_str()))
            && change.new_node.is_none_or(|n| found.new_ids.contains(n.id.as_str())))
            && !(matches!(change.change_type, "MOVE" | "REORDER")
                && matches!((change.old_node, change.new_node), (Some(o), Some(n))
                    if found.in_place.contains(&(o.id.as_str(), n.id.as_str()))))
    });
    changes.extend(found.moves);
}

/// Drop edits that only respell null, and say whether that is all that changed. `!` could make
/// a null-looking scalar a string, so tagged documents are left alone.
pub(crate) fn drop_null_respellings(changes: &mut Vec<ChangeDraft<'_>>, old: &SemanticNode, new: &SemanticNode,
    old_source: &str, new_source: &str) -> bool {
    if old_source.contains('!') || new_source.contains('!') { return false; }
    changes.retain(|change| !matches!((change.old_node, change.new_node), (Some(o), Some(n)) if is_null(o) && is_null(n)));
    let nulls = |tree: &SemanticNode| tree.descendants().iter().filter(|n| n.node_type == "null_scalar")
        .map(|n| n.label.clone()).collect::<Vec<_>>();
    if nulls(old) == nulls(new) { return false; }
    let sides = (Side::new(old, old_source, "yaml"), Side::new(new, new_source, "yaml"));
    let (Some(a), Some(b)) = sides else { return false };
    if a.of(old).is_none() || a.of(old) != b.of(new) { return false; }
    changes.clear();
    true
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "list_order_source_tests.rs"]
mod source_tests;
