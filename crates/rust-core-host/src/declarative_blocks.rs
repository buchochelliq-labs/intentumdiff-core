//! Declarative blocks: labelled, nested configuration/schema blocks such as HCL
//! `resource "aws_instance" "web" { … }` or MFL `entity "users" { attribute "id" { … } }`.
//!
//! In these languages the block's label IS its identity (a Terraform address, a qualified
//! column name). Python, Rust and friends also emit a `block` node, but as an anonymous body
//! (`label == "block"` or empty). Every rule here keys on that distinction, so it never applies
//! to code bodies:
//!
//! - [`is_identity_labelled`]: the shared predicate.
//! - [`is_block_attribute`]: what a block's `attribute_count` fact counts (#341).
//! - [`promote_block_renames`]: a relabelled block whose body is unchanged is a rename (#339),
//!   and a block whose label changed only in its parent path moved (#338).
use crate::*;

/// The node's label names it, rather than restating its type (`block` / `body`) or being empty.
pub(crate) fn is_identity_labelled(node: &SemanticNode) -> bool {
    !node.label.is_empty() && node.label != node.node_type
}

/// A declarative block whose label is its identity. Anonymous code bodies (`block` labelled
/// `block`) are not.
pub(crate) fn is_identity_block(node: &SemanticNode) -> bool {
    node_facts::is_resource_block_node_type(node.node_type.as_str()) && is_identity_labelled(node)
}

/// A block-like wrapper without a name of its own: HCL `body`, Python `block`. It belongs to
/// whatever owns it.
pub(crate) fn is_anonymous_wrapper(node: &SemanticNode) -> bool {
    node_facts::is_resource_block_node_type(node.node_type.as_str()) && !is_identity_labelled(node)
}

/// The parser declared this node a keyed pair in the tree it emitted: `facts.shape == "pair"`,
/// the same fact the engine derives for its own keyed-pair vocabulary. A plugin can state this
/// without any WIT change (the tree crosses the boundary as JSON); see
/// docs/KEYED_PAIR_DECLARATION.md for the SDK follow-up.
pub(crate) fn declared_keyed_pair(node: &SemanticNode) -> bool {
    node.facts
        .as_ref()
        .and_then(|f| f.get("shape"))
        .and_then(Value::as_str)
        == Some("pair")
}

/// Is `child` one of `block`'s keyed attributes (`key = value`)?
///
/// Three sources, strongest first: the engine's keyed-pair vocabulary (`attribute` for HCL,
/// `pair`/`setting`/… for the mapping formats); a parser declaration
/// ([`declared_keyed_pair`]); and structure. Structurally, inside an identity-labelled block a
/// keyed binding is a non-block child labelled with its key that carries exactly one value
/// child (an `operator` token between them does not count). That shape is grammar-independent (MFL `assignment`, other plugins' `property` or
/// `field`), and the identity-block guard keeps code bodies (`block` labelled `block`, whose
/// `assignment` children are statements) out of it.
pub(crate) fn is_block_attribute(block: &SemanticNode, child: &SemanticNode) -> bool {
    let t = child.node_type.as_str();
    if t == "attribute" || node_facts::is_keyed_pair_node_type(t) || declared_keyed_pair(child) {
        return true;
    }
    is_identity_block(block)
        && !node_facts::is_resource_block_node_type(t)
        && is_identity_labelled(child)
        // The `=` between key and value is not a value. Whether it is still in the tree
        // depends on the entry point (the live review keeps operator tokens), and the fact
        // must not.
        && child.children.iter().filter(|c| c.node_type != "operator").count() == 1
}

/// Children of a block other than the name token(s) that merely restate its label. MFL and HCL
/// both repeat a block's name as `string` children; a rename changes them by definition, so
/// they are not body evidence.
fn block_body<'a>(node: &'a SemanticNode) -> impl Iterator<Item = &'a SemanticNode> {
    node.children.iter().filter(move |c| !is_block_name_token(node, c))
}

/// A string/identifier child whose text is one of the block label's words (`"web"` in
/// `resource aws_instance web`, `note` in `attribute note`) or its last dotted segment
/// (`full_name` in `kernel.users.full_name`). HCL wraps the text as `string_lit` ->
/// `template_literal`, so the token need not be a leaf.
fn is_block_name_token(block: &SemanticNode, child: &SemanticNode) -> bool {
    let t = child.node_type.as_str();
    let name_like = t.contains("string") || t.contains("identifier") || t.contains("literal") || t == "name";
    if !name_like || child.label.is_empty() {
        return false;
    }
    let text = child.label.trim_matches(|c| c == '"' || c == '\'');
    block
        .label
        .split(|c: char| c.is_whitespace() || c == '.')
        .any(|word| word.trim_matches(|c| c == '"' || c == '\'') == text)
}

/// Type plus the ordered (type, hash) of the non-name children: what a rename must preserve.
fn body_signature(node: &SemanticNode) -> Vec<String> {
    std::iter::once(node.node_type.clone())
        .chain(block_body(node).map(|c| format!("{}:{}", c.node_type, c.structural_hash)))
        .collect()
}

/// Same type, same body: the ordered non-name children hash identically.
fn same_block_body(old: &SemanticNode, new: &SemanticNode) -> bool {
    body_signature(old) == body_signature(new)
}

/// Split a block label into its qualifying path and its own name, at the last space or dot:
/// `kernel.users.email` -> (`kernel.users.`, `email`), `resource aws_instance web` ->
/// (`resource aws_instance `, `web`).
fn split_qualified(label: &str) -> (&str, &str) {
    match label.rfind(|c: char| c.is_whitespace() || c == '.') {
        Some(i) => (&label[..=i], &label[i + 1..]),
        None => ("", label),
    }
}

/// The label with its final word replaced is the other label: `kernel.users.display_name` ->
/// `kernel.users.full_name`, `resource aws_instance web` -> `resource aws_instance app`. A
/// change of block KIND (`resource` -> `data`) or of the enclosing path is not a rename of
/// this block.
fn only_final_name_differs(old: &str, new: &str) -> bool {
    let ((op, on), (np, nn)) = (split_qualified(old), split_qualified(new));
    op == np && on != nn && !on.is_empty() && !nn.is_empty()
}

/// Same own name under a different qualifying path: `kernel.users.note` ->
/// `kernel.accounts.note`. With path-qualified labels this is what moving a block to another
/// parent looks like, so it is a move of the block, not an edit of its name.
fn only_parent_path_differs(old: &str, new: &str) -> bool {
    let ((op, on), (np, nn)) = (split_qualified(old), split_qualified(new));
    on == nn && op != np && !on.is_empty() && !op.is_empty() && !np.is_empty()
}

fn move_draft<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> ChangeDraft<'a> {
    ChangeDraft {
        change_type: "MOVE",
        old_node: Some(old),
        new_node: Some(new),
        old_index: None,
        new_index: None,
        confidence: 1.0,
        description: format!("Move {}('{}') -> {}('{}')", old.node_type, old.label, new.node_type, new.label),
        refactoring_kind: None,
        text_diff: None,
    }
}

fn rename_draft<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> ChangeDraft<'a> {
    ChangeDraft {
        change_type: "REFACTORING",
        old_node: Some(old),
        new_node: Some(new),
        old_index: None,
        new_index: None,
        confidence: 1.0,
        description: format!("Rename {}('{}') -> ('{}')", old.node_type, old.label, new.label),
        refactoring_kind: Some("RENAME_SYMBOL"),
        text_diff: None,
    }
}

/// #339: a declarative block whose identity label changed while its body did not is a
/// RENAME_SYMBOL refactoring, the declarative analogue of the callable rename rules.
///
/// Two shapes reach here:
/// - the matcher paired the two blocks, giving a MODIFICATION (MFL);
/// - it did not, giving DELETION + ADDITION of the blocks plus MOVEs of their unchanged
///   children and an UPDATE of the name token (HCL).
///
/// For the second, the pair must be unique in both directions among unmatched blocks
/// ("ambiguous stays unpaired"), and the riders (name-token updates, child MOVEs from the old
/// block into the new one) fold into the one refactoring. Body edits are never covered: a
/// block whose body changed is not promoted at all.
pub(crate) fn promote_block_renames(changes: &mut Vec<ChangeDraft<'_>>) {
    // The edit script reports a matched pair that both changed label and changed parent as an
    // UPDATE *and* a MOVE. Once the update is recognised as the move it duplicates, drop it.
    let moved: HashSet<(String, String)> = changes
        .iter()
        .filter(|c| c.change_type == "MOVE")
        .filter_map(|c| Some((c.old_node?.id.clone(), c.new_node?.id.clone())))
        .collect();
    let mut duplicate_updates: HashSet<usize> = HashSet::new();
    // Shape 1: matched pair. The matcher's pairing is only positional when several relabelled
    // blocks share one body (`a`, `b` -> `c`, `d` with identical bodies), so a body shared by
    // two candidates on either side is ambiguous and stays a plain MODIFICATION.
    let is_rename_candidate = |c: &ChangeDraft<'_>| {
        c.change_type == "MODIFICATION"
            && c.old_node.zip(c.new_node).is_some_and(|(o, n)| {
                is_identity_block(o)
                    && is_identity_block(n)
                    && only_final_name_differs(&o.label, &n.label)
                    && same_block_body(o, n)
            })
    };
    let mut body_uses: HashMap<Vec<String>, usize> = HashMap::new();
    for c in changes.iter().filter(|c| is_rename_candidate(c)) {
        *body_uses.entry(body_signature(c.old_node.unwrap())).or_default() += 1;
    }
    for (i, change) in changes.iter_mut().enumerate() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if is_rename_candidate(&*change) {
            if body_uses.get(&body_signature(old)) == Some(&1) {
                *change = rename_draft(old, new);
            }
        } else if is_identity_block(old)
            && is_identity_block(new)
            && only_parent_path_differs(&old.label, &new.label)
        {
            // #338: matched across parents. Body edits, if any, are their own changes.
            if moved.contains(&(old.id.clone(), new.id.clone())) {
                duplicate_updates.insert(i);
            } else {
                *change = move_draft(old, new);
            }
        }
    }
    if !duplicate_updates.is_empty() {
        let mut index = 0usize;
        changes.retain(|_| {
            index += 1;
            !duplicate_updates.contains(&(index - 1))
        });
    }

    // Shape 2: an unmatched DELETION/ADDITION pair of blocks.
    // - identical body: renamed in place (only its own name changed) or moved (same name, or
    //   only its parent path changed; #338);
    // - edited body (#338, "move it and change `type`"): moved, when the own name is the same
    //   AND a paired change links content inside the old block to content inside the new one
    //   (the matcher kept the body's pieces together, just not the block). Its body edits stay.
    #[derive(Clone, Copy, PartialEq)]
    enum Kind { Rename, Move, EditedMove }
    let deleted: Vec<(usize, &SemanticNode)> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.change_type == "DELETION")
        .filter_map(|(i, c)| c.old_node.filter(|n| is_identity_block(n)).map(|n| (i, n)))
        .collect();
    let added: Vec<(usize, &SemanticNode)> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.change_type == "ADDITION")
        .filter_map(|(i, c)| c.new_node.filter(|n| is_identity_block(n)).map(|n| (i, n)))
        .collect();
    if deleted.is_empty() || added.is_empty() {
        return;
    }
    let inside = |id: Option<&str>, prefix: &str| id.is_some_and(|id| id.starts_with(prefix));
    let linked = |o: &SemanticNode, n: &SemanticNode| {
        let (op, np) = (format!("{}.", o.id), format!("{}.", n.id));
        changes.iter().any(|c| {
            matches!(c.change_type, "MOVE" | "MODIFICATION")
                && inside(c.old_node.map(|x| x.id.as_str()), &op)
                && inside(c.new_node.map(|x| x.id.as_str()), &np)
        })
    };
    let candidates: Vec<(usize, usize, Kind)> = deleted
        .iter()
        .enumerate()
        .flat_map(|(di, (_, o))| {
            let linked = &linked;
            added.iter().enumerate().filter_map(move |(ai, (_, n))| {
                let same_name = o.label == n.label || only_parent_path_differs(&o.label, &n.label);
                if same_block_body(o, n) {
                    if only_final_name_differs(&o.label, &n.label) {
                        return Some((di, ai, Kind::Rename));
                    }
                    return same_name.then_some((di, ai, Kind::Move));
                }
                (same_name && o.node_type == n.node_type && linked(o, n)).then_some((di, ai, Kind::EditedMove))
            })
        })
        .collect();
    let mut promoted: Vec<(usize, usize, Kind)> = Vec::new();
    for &(di, ai, kind) in &candidates {
        let unique = candidates.iter().filter(|(d, _, _)| *d == di).count() == 1
            && candidates.iter().filter(|(_, a, _)| *a == ai).count() == 1;
        if unique {
            promoted.push((deleted[di].0, added[ai].0, kind));
        }
    }
    if promoted.is_empty() {
        return;
    }
    let pairs: Vec<(String, String, Kind)> = promoted
        .iter()
        .map(|&(d, a, kind)| {
            (
                format!("{}.", changes[d].old_node.unwrap().id),
                format!("{}.", changes[a].new_node.unwrap().id),
                kind,
            )
        })
        .collect();
    let drop_adds: HashSet<usize> = promoted.iter().map(|&(_, a, _)| a).collect();
    let keep: HashSet<usize> = promoted.iter().map(|&(d, _, _)| d).collect();
    for &(d, a, kind) in &promoted {
        let (old, new) = (changes[d].old_node.unwrap(), changes[a].new_node.unwrap());
        changes[d] = if kind == Kind::Rename { rename_draft(old, new) } else { move_draft(old, new) };
    }
    let mut index = 0usize;
    changes.retain(|c| {
        let keep_index = index;
        index += 1;
        if drop_adds.contains(&keep_index) {
            return false;
        }
        if keep.contains(&keep_index) {
            return true;
        }
        // Riders: content that stayed inside the renamed or moved block (a MOVE, or a
        // name-token UPDATE, with the old end in the old block and the new end in the new
        // block), or a lone add/delete inside either block (the name token when the matcher
        // left it unpaired). With an identical body nothing else can be inside. With an edited
        // body only the riding MOVEs fold: its updates, additions and deletions are the edit.
        let old_id = c.old_node.map(|n| n.id.as_str());
        let new_id = c.new_node.map(|n| n.id.as_str());
        !pairs.iter().any(|(op, np, kind)| match (c.change_type, kind) {
            ("MOVE", _) => inside(old_id, op) && inside(new_id, np),
            (_, Kind::EditedMove) => false,
            ("MODIFICATION", _) => inside(old_id, op) && inside(new_id, np),
            ("DELETION", _) => inside(old_id, op),
            ("ADDITION", _) => inside(new_id, np),
            _ => false,
        })
    });
}

/// #338/#339: an anonymous wrapper (HCL `body`) belongs to its owner block, so when two named
/// blocks are matched, their wrappers must be matched to each other. The hash matcher instead
/// pairs identical wrappers across owners: move `ingress` from resource `a` to resource `b`
/// when both have `name = "same"`, and old `a.body` hashes like new `b.body`. The edit script
/// then reports two no-op `body -> body` MOVEs and never sees the ingress move.
///
/// Re-pair each such wrapper with its owner's partner's wrapper, drop the pairs that crossed
/// into or out of those wrappers, and re-match the two wrappers' contents locally: identical
/// subtrees first, then named children by (type, label), then a unique same-type anonymous
/// child. What no longer matches surfaces as DELETION/ADDITION, which
/// [`promote_block_renames`] folds back into a MOVE or RENAME when the block is unchanged.
pub(crate) fn augment_owned_wrapper_matching<'a>(
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    matching: Vec<MatchPair<'a>>,
) -> Vec<MatchPair<'a>> {
    let old_to_new: HashMap<&str, &str> = matching
        .iter()
        .map(|p| (p.old_node.id.as_str(), p.new_node.id.as_str()))
        .collect();
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    let mut fixes: Vec<(&'a SemanticNode, &'a SemanticNode)> = Vec::new();
    let mut stack: Vec<&'a SemanticNode> = vec![old_tree];
    while let Some(old) = stack.pop() {
        stack.extend(old.children.iter());
        if !is_identity_block(old) {
            continue;
        }
        let Some(new) = old_to_new.get(old.id.as_str()).and_then(|id| new_by_id.get(id).copied()) else {
            continue;
        };
        if !is_identity_block(new) {
            continue;
        }
        for ow in old.children.iter().filter(|c| is_anonymous_wrapper(c)) {
            let (olds, news) = (wrappers_of_type(old, &ow.node_type), wrappers_of_type(new, &ow.node_type));
            if olds.len() != 1 || news.len() != 1 {
                continue;
            }
            if old_to_new.get(ow.id.as_str()) != Some(&news[0].id.as_str()) {
                fixes.push((ow, news[0]));
            }
        }
    }
    if fixes.is_empty() {
        return matching;
    }
    let within = |id: &str, root: &str| id == root || id.strip_prefix(root).is_some_and(|rest| rest.starts_with('.'));
    let mut result: Vec<MatchPair<'a>> = matching
        .into_iter()
        .filter(|p| {
            !fixes.iter().any(|(ow, nw)| {
                within(p.old_node.id.as_str(), ow.id.as_str()) || within(p.new_node.id.as_str(), nw.id.as_str())
            })
        })
        .collect();
    for (ow, nw) in fixes {
        match_owned_subtrees(ow, nw, &mut result);
    }
    result
}

fn wrappers_of_type<'a>(node: &'a SemanticNode, node_type: &str) -> Vec<&'a SemanticNode> {
    node.children.iter().filter(|c| is_anonymous_wrapper(c) && c.node_type == node_type).collect()
}

fn match_identical<'a>(old: &'a SemanticNode, new: &'a SemanticNode, out: &mut Vec<MatchPair<'a>>) {
    out.push(MatchPair { old_node: old, new_node: new });
    for (o, n) in old.children.iter().zip(new.children.iter()) {
        match_identical(o, n, out);
    }
}

fn match_owned_subtrees<'a>(old: &'a SemanticNode, new: &'a SemanticNode, out: &mut Vec<MatchPair<'a>>) {
    out.push(MatchPair { old_node: old, new_node: new });
    let mut used: HashSet<usize> = HashSet::new();
    let mut pending: Vec<&'a SemanticNode> = Vec::new();
    // Identical subtrees, in order.
    for o in &old.children {
        let hit = new.children.iter().enumerate().find(|(i, n)| {
            !used.contains(i) && n.structural_hash == o.structural_hash && n.node_type == o.node_type
        });
        match hit {
            Some((i, n)) => {
                used.insert(i);
                match_identical(o, n, out);
            }
            None => pending.push(o),
        }
    }
    // Edited children: a named child by (type, label); an anonymous one when it is the only
    // remaining child of its type on both sides.
    for o in pending {
        let remaining = |t: &str| {
            new.children.iter().enumerate().filter(|(i, n)| !used.contains(i) && n.node_type == t).collect::<Vec<_>>()
        };
        let candidates = remaining(o.node_type.as_str());
        let hit = if is_identity_labelled(o) {
            candidates.into_iter().find(|(_, n)| n.label == o.label)
        } else if candidates.len() == 1 {
            candidates.into_iter().next()
        } else {
            None
        };
        if let Some((i, n)) = hit {
            used.insert(i);
            match_owned_subtrees(o, n, out);
        }
    }
}

#[cfg(test)]
#[path = "declarative_block_tests.rs"]
mod tests;
