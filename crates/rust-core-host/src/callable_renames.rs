//! Recover callable continuity before descendant scope gates run. A positional ID is
//! not identity: require an unchanged signature, comparable bodies, and a unique
//! candidate in both directions after existing identities have been consumed.
use crate::*;

const PARAMETER_LISTS: [&str; 5] = [
    "parameters",
    "formal_parameters",
    "parameter_list",
    "function_parameters",
    "method_parameters",
];

/// What a callable accepts, apart from its own name.
struct Signature<'a> {
    /// The direct child that carries the signature; it is not body evidence.
    child: &'a SemanticNode,
    /// Equal for two callables exactly when their signatures are equal.
    key: String,
    /// Whether `child` also spells the callable's name, so a rename changes it.
    holds_name: bool,
}

/// Grammars put the signature in one of three places: a parameter list directly under the
/// callable (most), the same list inside a declarator next to the name (C, C++), or a single
/// text leaf holding the whole header (Kotlin, Swift).
fn signature(node: &SemanticNode) -> Option<Signature<'_>> {
    let is_list = |c: &&SemanticNode| PARAMETER_LISTS.contains(&c.node_type.as_str());
    if let Some(list) = node.children.iter().find(is_list) {
        return Some(Signature { child: list, key: list.structural_hash.clone(), holds_name: false });
    }
    for child in &node.children {
        if child.node_type == "signature" && child.children.is_empty() {
            // Without the name exactly once, equality of the rest cannot be established.
            let (before, after) = split_name(&child.label, &node.label)?;
            return Some(Signature { child, key: format!("{before}\0{after}"), holds_name: true });
        }
        // `char *total(int x)` wraps the function declarator in a pointer declarator; the
        // wrappers are part of the return type, so they stay in the key.
        let mut wrappers = String::new();
        let mut declarator = Some(child).filter(|c| c.node_type.ends_with("_declarator"));
        while let Some(current) = declarator {
            wrappers.push_str(&current.node_type);
            wrappers.push('\0');
            if let Some(list) = current.children.iter().find(is_list) {
                return Some(Signature { child, key: wrappers + &list.structural_hash, holds_name: true });
            }
            declarator = current.children.iter().find(|c| c.node_type.ends_with("_declarator"));
        }
    }
    None
}

/// The text around `name`, when it occurs in `source` exactly once as a whole word.
fn split_name<'a>(source: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let mut matches = source.match_indices(name).filter(|(i, _)| {
        !source[..*i].chars().next_back().is_some_and(word)
            && !source[*i + name.len()..].chars().next().is_some_and(word)
    });
    let (i, _) = matches.next()?;
    if matches.next().is_some() { return None; }
    Some((&source[..i], &source[i + name.len()..]))
}

fn body_tokens(node: &SemanticNode) -> HashMap<(String, String), usize> {
    fn collect(n: &SemanticNode, out: &mut HashMap<(String, String), usize>) {
        *out.entry((n.node_type.clone(), n.label.clone()))
            .or_default() += 1;
        for c in &n.children {
            collect(c, out);
        }
    }
    let mut tokens = HashMap::new();
    let signature_id = signature(node).map(|s| s.child.id.as_str());
    for child in &node.children {
        if Some(child.id.as_str()) == signature_id
            || (anchor_is_name(child) && child.label == node.label)
        {
            continue;
        }
        collect(child, &mut tokens);
    }
    tokens
}

fn similarity(old: &SemanticNode, new: &SemanticNode) -> Option<f64> {
    if old.node_type != new.node_type
        || !anchor_is_function(old)
        || old.label.is_empty()
        || new.label.is_empty()
        || old.label == new.label
    {
        return None;
    }
    let (os, ns) = (signature(old)?, signature(new)?);
    if os.key != ns.key {
        return None;
    }
    let (a, b) = (body_tokens(old), body_tokens(new));
    let an: usize = a.values().sum();
    let bn: usize = b.values().sum();
    if an == 0 || bn == 0 || an.max(bn) > 2 * an.min(bn) {
        return None;
    }
    // Shared scaffolding alone (e.g. block/return in two constant getters) is
    // not evidence of continuity. Require an unchanged concrete body token.
    if !a.keys().any(|(kind, label)| {
        !label.is_empty() && label != kind && b.contains_key(&(kind.clone(), label.clone()))
    }) {
        return None;
    }
    let common: usize = a
        .iter()
        .map(|(k, v)| (*v).min(*b.get(k).unwrap_or(&0)))
        .sum();
    Some(common as f64 / (an + bn - common) as f64)
}

// Some parsers omit parameter nodes, nest their signature, or expose an opaque
// callable. Exact declaration-source evidence can still establish continuity;
// it must not depend on one grammar's parameter vocabulary or positional IDs.
pub(crate) fn exact_source_rename(old: &SemanticNode, new: &SemanticNode, sources: Option<(&str, &str)>) -> bool {
    if old.node_type != new.node_type || !anchor_is_function(old)
        || old.label.is_empty() || new.label.is_empty() || old.label == new.label {
        return false;
    }
    let Some((os, ns)) = sources else { return false; };
    let before = slice_source_text(&os.lines().collect::<Vec<_>>(), &old.position);
    let after = slice_source_text(&ns.lines().collect::<Vec<_>>(), &new.position);
    // An opaque, zero-width parser node supplies no body evidence. In that case
    // require the entire file to differ only at this one declaration-name token.
    let (before, after) = if before.is_empty() && after.is_empty() {
        let old_line = os.lines().nth(old.position.start_line as usize).unwrap_or("");
        let new_line = ns.lines().nth(new.position.start_line as usize).unwrap_or("");
        if !old_line.contains(&old.label) || !new_line.contains(&new.label) { return false; }
        (os, ns)
    } else { (before.as_str(), after.as_str()) };
    match (split_name(before, &old.label), split_name(after, &new.label)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn same_body(old: &SemanticNode, new: &SemanticNode, sources: Option<(&str, &str)>) -> bool {
    if exact_source_rename(old, new, sources) { return true; }
    // Ordered subtrees, not a bag of tokens: reordering calls is not an exact body.
    let body = |node: &SemanticNode| {
        node.children
            .iter()
            .filter(|c| !(anchor_is_name(c) && c.label == node.label))
            .map(|c| (c.node_type.clone(), c.structural_hash.clone()))
            .collect::<Vec<_>>()
    };
    if body(old) != body(new) {
        return false;
    }
    // Parser trees may omit punctuation such as + versus *. Verify exact source
    // evidence too before letting this candidate outrank another plausible body.
    sources.is_some_and(|(os, ns)| {
        let snippets = |node: &SemanticNode, source: &str| {
            let lines: Vec<_> = source.lines().collect();
            node.children
                .iter()
                .filter(|c| !(anchor_is_name(c) && c.label == node.label))
                .map(|c| slice_source_text(&lines, &c.position).trim().to_owned())
                .collect::<Vec<_>>()
        };
        snippets(old, os) == snippets(new, ns)
    })
}

/// Maximum open-old x open-new callable pairs `seed_renamed_callables` evaluates (#255).
pub(crate) const CALLABLE_RENAME_PAIR_BUDGET: usize = 250_000;

pub(crate) fn seed_renamed_callables<'a>(
    old: &TreeIndex<'a>,
    new: &TreeIndex<'a>,
    pairs: &mut Vec<MatchPair<'a>>,
    threshold: f64,
    sources: Option<(&str, &str)>,
) {
    let occupied_old: HashSet<&str> = pairs.iter().map(|p| p.old_node.id.as_str()).collect();
    let occupied_new: HashSet<&str> = pairs.iter().map(|p| p.new_node.id.as_str()).collect();
    let open_old: Vec<&'a SemanticNode> = old.named_entities.iter().copied().filter(|o| !occupied_old.contains(o.id.as_str())).collect();
    let open_new: Vec<&'a SemanticNode> = new.named_entities.iter().copied().filter(|n| !occupied_new.contains(n.id.as_str())).collect();
    // #255: the candidate graph is all open old x open new callables, each edge costing a
    // body-token / source comparison. Past the budget no continuity is inferred — the
    // entities stay honest ADDITION/DELETION evidence instead of an unbounded search.
    if open_old.len().saturating_mul(open_new.len()) > CALLABLE_RENAME_PAIR_BUDGET {
        return;
    }
    let mut candidates = Vec::new();
    for o in &open_old {
        for n in &open_new {
            // Enclosing named scope must retain its identity. Do not infer cross-scope renames.
            let same_scope = scope_path(old, o) == scope_path(new, n);
            if same_scope
                && label_match_parent_compatible(o, n, old, new)
                && (exact_source_rename(o, n, sources)
                    || similarity(o, n).is_some_and(|score| score >= threshold.max(0.5)))
            {
                candidates.push((*o, *n));
            }
        }
    }
    // Consume stronger evidence before positional/bottom-up matching can steal it.
    // A weak edge must not compete with an exact body at either end.
    let exact: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|(o, n)| same_body(o, n, sources))
        .collect();
    candidates.retain(|(o, n)| {
        same_body(o, n, sources) || !exact.iter().any(|(eo, en)| eo.id == o.id || en.id == n.id)
    });
    let mut old_degree: HashMap<&str, usize> = HashMap::new();
    let mut new_degree: HashMap<&str, usize> = HashMap::new();
    for (o, n) in &candidates {
        *old_degree.entry(o.id.as_str()).or_default() += 1;
        *new_degree.entry(n.id.as_str()).or_default() += 1;
    }
    for (o, n) in &candidates {
        if old_degree[o.id.as_str()] == 1 && new_degree[n.id.as_str()] == 1 {
            pairs.push(MatchPair {
                old_node: o,
                new_node: n,
            });
        }
    }
}

/// Pair up the nodes that only restate the callable's name in its header: the declarators
/// around it and the identifier itself. A qualifier or class name beside them is not one.
fn name_only_pairs(old: &SemanticNode, new: &SemanticNode, names: (&str, &str), out: &mut Vec<(String, String)>) {
    let declarator = |n: &SemanticNode| n.node_type.ends_with("_declarator");
    if old.node_type == new.node_type
        && (declarator(old) || (old.label == names.0 && new.label == names.1))
    {
        out.push((old.id.clone(), new.id.clone()));
    }
    let nested = |n: &SemanticNode| !PARAMETER_LISTS.contains(&n.node_type.as_str());
    for (o, n) in old.children.iter().filter(|c| nested(c)).zip(new.children.iter().filter(|c| nested(c))) {
        name_only_pairs(o, n, names, out);
    }
}

pub(crate) fn promote_rename_updates(changes: &mut Vec<ChangeDraft<'_>>, sources: Option<(&str, &str)>) {
    let mut name_pairs = Vec::new();
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else {
            continue;
        };
        let score = if exact_source_rename(old, new, sources) { Some(1.0) }
            else { similarity(old, new).filter(|s| *s >= 0.5) };
        let Some(score) = score else {
            continue;
        };
        change.change_type = "REFACTORING";
        change.refactoring_kind = Some("RENAME_SYMBOL");
        change.confidence = score;
        change.description = format!(
            "Rename {}('{}') -> ('{}')",
            old.node_type, old.label, new.label
        );
        if let (Some(os), Some(ns)) = (signature(old), signature(new)) {
            if os.holds_name && ns.holds_name && os.key == ns.key {
                if os.child.node_type == "signature" {
                    // One text leaf, already known to be identical apart from the name.
                    name_pairs.push((os.child.id.clone(), ns.child.id.clone()));
                } else {
                    name_only_pairs(os.child, ns.child, (&old.label, &new.label), &mut name_pairs);
                }
            }
        }
        for o in &old.children {
            for n in &new.children {
                if anchor_is_name(o)
                    && anchor_is_name(n)
                    && o.label == old.label
                    && n.label == new.label
                {
                    name_pairs.push((o.id.clone(), n.id.clone()));
                }
            }
        }
    }
    // Only the declaration's own name duplicates the rename; every body edit stays.
    changes.retain(|c| {
        !name_pairs.iter().any(|(o, n)| {
            c.old_node.is_some_and(|x| &x.id == o) || c.new_node.is_some_and(|x| &x.id == n)
        })
    });
}

pub(crate) fn scope_path<'b>(
    index: &'b TreeIndex<'_>,
    node: &SemanticNode,
) -> Vec<(String, String)> {
    let mut path = Vec::new();
    let mut cursor = node.id.as_str();
    while let Some(parent_id) = index.parent.get(cursor) {
        if let Some(parent) = index.by_id.get(parent_id) {
            if is_named_entity_type(&parent.node_type) {
                path.push((parent.node_type.clone(), parent.label.clone()));
            }
        }
        cursor = parent_id;
    }
    path
}
