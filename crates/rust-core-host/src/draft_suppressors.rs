//! Draft promotion + suppression passes, block 2 (same-id promotions and the
//! descendant/parent/move-noise suppressors), extracted from lib.rs verbatim
//! (issue #29 monolith split, phase B).

use crate::*;

// ── #253: complete paired-side delta coverage ─────────────────────────────────────────────
//
// A suppressor may only discard a draft when everything that draft reports is ALSO reported by
// surviving evidence. `DeltaCoverage` is that proof: two subtrees are covered when, after
// removing every node that is itself an endpoint of surviving evidence (old endpoints from the
// old side, new endpoints from the new side), what remains is position-for-position identical —
// same type, same label (or a label exactly derived by substituting reported descendant edits,
// or a reported rename), same remaining children. Set membership, label sets, substring
// containment or one-sided ancestry are NOT proofs: duplicated, moved or unpaired descendants
// cannot satisfy coverage by coincidence.
pub(crate) struct DeltaCoverage<'a> {
    old_ids: HashSet<&'a str>,
    new_ids: HashSet<&'a str>,
    pairs: Vec<(&'a SemanticNode, &'a SemanticNode)>,
    renames: HashSet<(&'a str, &'a str)>,
}

impl<'a> DeltaCoverage<'a> {
    /// Evidence = every draft in `changes` except the indices in `skip` (the drafts whose
    /// suppression is being proven).
    pub(crate) fn of(changes: &[ChangeDraft<'a>], skip: &HashSet<usize>) -> Self {
        let mut coverage = Self { old_ids: HashSet::new(), new_ids: HashSet::new(), pairs: Vec::new(), renames: HashSet::new() };
        for (index, change) in changes.iter().enumerate() {
            if skip.contains(&index) {
                continue;
            }
            if let Some(old) = change.old_node {
                coverage.old_ids.insert(old.id.as_str());
            }
            if let Some(new) = change.new_node {
                coverage.new_ids.insert(new.id.as_str());
            }
            if let (Some(old), Some(new)) = (change.old_node, change.new_node) {
                coverage.pairs.push((old, new));
                if change.change_type == "REFACTORING" && old.label != new.label {
                    coverage.renames.insert((old.label.as_str(), new.label.as_str()));
                }
            }
        }
        coverage
    }

    /// Whether every difference between `old` and `new` is reported by the evidence.
    pub(crate) fn covers(&self, old: &SemanticNode, new: &SemanticNode) -> bool {
        self.covers_at(old, new, 0)
    }

    fn covers_at(&self, old: &SemanticNode, new: &SemanticNode, depth: usize) -> bool {
        // Structure, not hashes: a structural_hash is only as complete as its producer (some
        // parsers hash text, some hash a qualified path), so it is never taken as proof here.
        if depth > 256 || old.node_type != new.node_type {
            return false;
        }
        if old.label != new.label && !self.label_explained(old, new) {
            return false;
        }
        let (old_kids, old_reported): (Vec<&SemanticNode>, Vec<&SemanticNode>) =
            old.children.iter().partition(|c| !self.old_ids.contains(c.id.as_str()));
        let (new_kids, new_reported): (Vec<&SemanticNode>, Vec<&SemanticNode>) =
            new.children.iter().partition(|c| !self.new_ids.contains(c.id.as_str()));
        // Align the unreported children in order. A child may also be absorbed by a REPORTED
        // sibling on the other side that contains an exact copy of it — wrapping
        // (`x` -> reported `abs(x)`) or unwrapping (reported `f(x)` -> `x`). Anything else
        // left over is an unreported delta.
        let absorbed = |node: &SemanticNode, wrappers: &[&SemanticNode], old_side: bool| {
            wrappers.iter().any(|wrapper| wrapper.descendants().into_iter().any(|inner| {
                if old_side { self.covers_at(node, inner, depth + 1) } else { self.covers_at(inner, node, depth + 1) }
            }))
        };
        let (mut i, mut j) = (0, 0);
        while i < old_kids.len() || j < new_kids.len() {
            if i < old_kids.len() && j < new_kids.len() && self.covers_at(old_kids[i], new_kids[j], depth + 1) {
                i += 1;
                j += 1;
            } else if i < old_kids.len() && absorbed(old_kids[i], &new_reported, true) {
                i += 1;
            } else if j < new_kids.len() && absorbed(new_kids[j], &old_reported, false) {
                j += 1;
            } else {
                return false;
            }
        }
        true
    }

    /// A label change is explained by a reported rename of that exact label, or when applying
    /// the reported edits strictly inside this node (each once, longest first) to the old
    /// label yields exactly the new label.
    fn label_explained(&self, old: &SemanticNode, new: &SemanticNode) -> bool {
        if self.renames.contains(&(old.label.as_str(), new.label.as_str())) {
            return true;
        }
        // A label that is only the grammar placeholder or a copy of one of its own children's
        // labels carries nothing the (recursively compared) children do not.
        let derived = |node: &SemanticNode| node.label == node.node_type
            || node.children.iter().any(|child| child.label == node.label);
        if derived(old) && derived(new) {
            return true;
        }
        let (old_prefix, new_prefix) = (format!("{}.", old.id), format!("{}.", new.id));
        let mut edits: Vec<(&str, &str)> = self
            .pairs
            .iter()
            .filter(|(o, n)| o.id.starts_with(&old_prefix) && n.id.starts_with(&new_prefix))
            .filter(|(o, n)| !o.label.is_empty() && o.label != n.label)
            .map(|(o, n)| (o.label.as_str(), n.label.as_str()))
            .collect();
        if edits.is_empty() {
            return false;
        }
        // A name extracted from an edited descendant (`function 'Answer'` from its signature
        // `function Answer() : Int`): the descendant edit is exactly this name change.
        let (old_name, new_name) = (old.label.to_lowercase(), new.label.to_lowercase());
        if !old_name.is_empty() && edits.iter().any(|(from, to)| {
            let from = from.to_lowercase();
            from.contains(&old_name) && from.replacen(&old_name, &new_name, 1) == to.to_lowercase()
        }) {
            return true;
        }
        edits.sort_by_key(|(o, _)| std::cmp::Reverse(o.len()));
        let mut text = old.label.clone();
        for (from, to) in edits {
            // Edits whose text is not part of this label (a summary label such as a callee
            // name) leave it untouched; the substituted result must still equal the new label.
            text = text.replacen(from, to, 1);
        }
        text == new.label
    }
}

/// #253: a descendant draft is covered by a surviving container only when EVERY side it has
/// lies inside the container's corresponding side (old in old, new in new). One-sided ancestry
/// — a node moved out of the container on one side — is not coverage.
pub(crate) fn draft_inside_container(
    child: &ChangeDraft<'_>,
    container_old: Option<&SemanticNode>,
    container_new: Option<&SemanticNode>,
) -> bool {
    let inside = |node: Option<&SemanticNode>, container: Option<&SemanticNode>| match (node, container) {
        (None, _) => true,
        (Some(node), Some(container)) => node.id.starts_with(&format!("{}.", container.id))
            && has_descendant_id_node(container, &std::iter::once(node.id.as_str()).collect()),
        (Some(_), None) => false,
    };
    (child.old_node.is_some() || child.new_node.is_some())
        && inside(child.old_node, container_old)
        && inside(child.new_node, container_new)
}

pub(crate) fn promote_same_id_named_line_moves_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    matching: &[MatchPair<'a>],
) {
    let existing_pairs: HashSet<(&str, &str, &str)> = changes
        .iter()
        .filter_map(|change| {
            Some((
                change.change_type,
                change.old_node?.id.as_str(),
                change.new_node?.id.as_str(),
            ))
        })
        .collect();
    // Insertion-shift discrimination (issue #32): within each parent, same-identity entities
    // whose RELATIVE line order is preserved (LIS of new start lines in old order) merely
    // shifted because content above them grew/shrank — not moves. Only order-inverted
    // entities promote to MOVE drafts.
    let mut group_members: HashMap<String, Vec<(&MatchPair<'a>, u32, u32)>> = HashMap::new();
    for pair in matching {
        if !is_named_entity_type(pair.old_node.node_type.as_str()) {
            continue;
        }
        if pair.old_node.id != pair.new_node.id
            || pair.old_node.label != pair.new_node.label
            || pair.old_node.position.start_line == pair.new_node.position.start_line
        {
            continue;
        }
        if existing_pairs.contains(&("MOVE", pair.old_node.id.as_str(), pair.new_node.id.as_str()))
        {
            continue;
        }
        let parent = pair
            .old_node
            .id
            .rsplit_once('.')
            .map(|(prefix, _)| prefix.to_owned())
            .unwrap_or_default();
        group_members.entry(parent).or_default().push((
            pair,
            pair.old_node.position.start_line,
            pair.new_node.position.start_line,
        ));
    }
    let mut promoted = Vec::new();
    for members in group_members.values_mut() {
        members.sort_by_key(|(_, old_line, _)| *old_line);
        let sequence: Vec<usize> = members
            .iter()
            .map(|(_, _, new_line)| *new_line as usize)
            .collect();
        let stationary = longest_increasing_subsequence_positions(&sequence);
        for (position, (pair, _, _)) in members.iter().enumerate() {
            if stationary.contains(&position) {
                continue;
            }
            promoted.push(edit_op_to_draft(EditOp {
                kind: "MOVE",
                old_node: Some(pair.old_node),
                new_node: Some(pair.new_node),
                old_index: None,
                new_index: None,
            }));
        }
    }
    changes.extend(promoted);
}

/// A document heading whose label is the heading's visible text (core #166): LaTeX sectioning
/// commands, AsciiDoc section titles and Markdown sections (labelled by their ATX or setext
/// heading, markdown-parser#4). Retitling one changes the document's content, so it is never a
/// behaviour-preserving symbol rename. INI `section` headers share the node type but name
/// configuration scopes, so the language decides.
pub(crate) fn is_document_heading(language: &str, node_type: &str) -> bool {
    match language.to_ascii_lowercase().as_str() {
        "latex" | "tex" | "markdown" | "md" => node_type == "section",
        "asciidoc" => node_type.starts_with("section_level_"),
        _ => false,
    }
}

pub(crate) fn promote_same_id_named_renames_from_add_delete_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    language: &str,
) {
    let deleted_entities: Vec<&SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node)
        .filter(|node| is_named_entity_type(node.node_type.as_str()))
        .collect();
    if deleted_entities.is_empty() {
        return;
    }
    let added_entities_by_key: HashMap<(&str, &str), &SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
        .filter(|node| is_named_entity_type(node.node_type.as_str()))
        .map(|node| ((node.node_type.as_str(), node.id.as_str()), node))
        .collect();
    if added_entities_by_key.is_empty() {
        return;
    }
    let existing_move_pairs: HashSet<(&str, &str)> = changes
        .iter()
        .filter(|change| change.change_type == "MOVE")
        .filter_map(|change| Some((change.old_node?.id.as_str(), change.new_node?.id.as_str())))
        .collect();
    let mut promoted_keys = HashSet::new();
    let mut promoted = Vec::new();
    for old_node in deleted_entities {
        // Callable continuity was already considered before matching. A positional
        // fallback here would override declined ambiguity and discard whole bodies.
        if anchor_is_function(old_node) {
            continue;
        }
        if old_node.id.is_empty() || old_node.node_type.is_empty() || old_node.label.is_empty() {
            continue;
        }
        let Some(new_node) =
            added_entities_by_key.get(&(old_node.node_type.as_str(), old_node.id.as_str()))
        else {
            continue;
        };
        if new_node.label.is_empty()
            || new_node.label == old_node.label
            || existing_move_pairs.contains(&(old_node.id.as_str(), old_node.id.as_str()))
            || !same_id_named_rename_looks_compatible_node(old_node, new_node)
            // A rename is only a rename when the BODY did not change. This promotion DISCARDS
            // the DELETION and ADDITION it collapses, so any change inside those subtrees is
            // discarded with them — and the survivor is labelled REFACTORING, which tells a
            // reviewer that behaviour did NOT change. Renaming a function while editing it is
            // one of the commonest shapes in review, so this silently marked risky changes safe.
            || !rename_body_is_unchanged(old_node, new_node)
        {
            continue;
        }
        promoted_keys.insert((old_node.node_type.clone(), old_node.id.clone()));
        if is_document_heading(language, old_node.node_type.as_str()) {
            // The heading text IS the content: report the retitle as a content change, with no
            // refactoring (behaviour-preserving) claim.
            promoted.push(ChangeDraft {
                change_type: "MODIFICATION",
                old_node: Some(old_node),
                new_node: Some(new_node),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!(
                    "Change {} title '{}' -> '{}'",
                    old_node.node_type.replace('_', " "), old_node.label, new_node.label
                ),
                refactoring_kind: None,
                text_diff: None,
            });
            continue;
        }
        // Same structural id + same type + different label = a RENAME (the entity stays put; only
        // its name changed), not a MOVE. Emitting MOVE here contradicted this function's own name
        // and surfaced a clean function rename (greet -> welcome) as MOVE + a redundant identifier
        // modification; the Python oracle collapses it to one change. Emit a REFACTORING rename.
        promoted.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_node),
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description: format!(
                "Rename {}('{}') -> ('{}')",
                old_node.node_type, old_node.label, new_node.label
            ),
            refactoring_kind: Some("RENAME_SYMBOL"),
            text_diff: None,
        });
    }
    if promoted_keys.is_empty() {
        return;
    }
    changes.retain(|change| {
        if !matches!(change.change_type, "DELETION" | "ADDITION") {
            return true;
        }
        let node = change.old_node.or(change.new_node);
        !node.is_some_and(|node| promoted_keys.contains(&(node.node_type.clone(), node.id.clone())))
    });
    changes.extend(promoted);
}

/// Node types that CARRY an entity's name rather than form part of its body.
///
/// Python spells it `identifier`; an INI section spells it `section_name`, whose label is the
/// literal string "section_name" and whose hash is a SHA of the name. That combination defeats
/// every content-based heuristic at once — the label never mentions the name, so no label
/// filter drops it, and the hash never contains the name either, so no contamination check
/// fires. It is recognisable only by its TYPE.
fn carries_entity_name(node_type: &str) -> bool {
    node_type == "identifier" || node_type == "name" || node_type.ends_with("_name")
}

/// Whether the two entities differ ONLY in their own name.
///
/// Compares the structural hash of every child except the entity's own identifier — that
/// identifier is precisely what a rename changes, so including it would make every rename look
/// like a body change. Everything else must match exactly.
///
/// Deliberately conservative: when the body differs we decline to promote, so the underlying
/// DELETION and ADDITION survive and the real changes are reported. Noisier than a single
/// tidy "Rename", and honest — a missed behavioural change presented as REFACTORING is the
/// worst output this engine can produce.
pub(crate) fn rename_body_is_unchanged(old_node: &SemanticNode, new_node: &SemanticNode) -> bool {
    if anchor_is_function(old_node) && anchor_is_function(new_node) {
        let shape = |node: &SemanticNode| node.children.iter()
            .filter(|c| !(carries_entity_name(&c.node_type) && c.label == node.label))
            .map(|c| (c.node_type.clone(), c.structural_hash.clone())).collect::<Vec<_>>();
        return shape(old_node) == shape(new_node);
    }
    // Exclude the child that CARRIES the entity's name, whatever its node type. Python spells
    // it `identifier`; a Markdown section holds its title in a child whose label is the section
    // label; line-scanner parsers (kotlin, swift, ini) keep the whole declaration line, so its
    // label and hash both move on a rename though nothing else did.
    //
    // Both names are tested on BOTH sides. Filtering with only the node's own label was
    // asymmetric: an ini value `host=server.example.com` contains `server` but not
    // `serverRenamed`, so it was dropped from one shape and kept in the other, and a pure
    // rename looked like a body change.
    // #253: a child that merely MENTIONS the name is not the name. Dropping it hid every edit
    // to it (`return total(x) + 1` -> `return calculate_total(x) + 2`); it is compared below
    // with the names normalised instead. Only a name-carrying child whose label is the name
    // itself (or the grammar's placeholder label, the INI `section_name`) is the identity.
    fn is_identity_child(child: &SemanticNode, old_name: &str, new_name: &str) -> bool {
        carries_entity_name(&child.node_type)
            && (child.label.is_empty()
                || child.label == child.node_type
                || normalise(&child.label, old_name, new_name).chars().all(|c| c == '\u{1}' || c.is_whitespace()))
    }
    fn body_shape<'a>(
        node: &'a SemanticNode,
        old_name: &str,
        new_name: &str,
    ) -> Vec<(&'a str, &'a str)> {
        node.children
            .iter()
            .filter(|child| !is_identity_child(child, old_name, new_name))
            .map(|child| (child.node_type.as_str(), child.structural_hash.as_str()))
            .collect()
    }

    // Structural hashes are the strongest evidence available, so they are used wherever they
    // can be trusted. A hash that CONTAINS the entity's name cannot be: an INI section's
    // children hash their qualified path, so renaming `[server]` to `[serverRenamed]`
    // re-hashes `host`, `port` and `timeout_seconds` even though not one was touched, and no
    // label-based filter recovers that — the name is inside the hash of children whose labels
    // never mention it.
    //
    // So the fallback is applied PER CHILD and only where the hash is demonstrably
    // name-contaminated. Applying it wholesale is wrong and was caught by
    // `a_rename_with_an_edited_body_is_not_an_unchanged_body`: a Python function body carries
    // its change in the hash while its label stays empty, so a blanket label comparison called
    // an edited body unchanged and handed #18 straight back.
    fn normalise(label: &str, old_name: &str, new_name: &str) -> String {
        let mut out = label.to_string();
        // Longest first, so renaming `server` -> `serverRenamed` does not leave `Renamed`
        // behind by replacing the prefix inside the longer name.
        let mut names = [old_name, new_name];
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for name in names {
            if !name.is_empty() {
                out = out.replace(name, "\u{1}");
            }
        }
        out
    }

    /// A child's comparable identity: its hash when that hash is trustworthy, and its
    /// name-normalised label plus subtree when the hash mentions the entity's name and so
    /// cannot distinguish a rename from an edit.
    fn child_key(child: &SemanticNode, old_name: &str, new_name: &str) -> String {
        let mentions = |text: &str| {
            let hit = |name: &str| !name.is_empty() && text.contains(name);
            hit(old_name) || hit(new_name)
        };
        if !mentions(&child.structural_hash) && !mentions(&child.label) {
            return format!("h\u{2}{}\u{2}{}", child.node_type, child.structural_hash);
        }
        let mut key = format!(
            "n\u{2}{}\u{2}{}",
            child.node_type,
            normalise(&child.label, old_name, new_name)
        );
        for grandchild in &child.children {
            key.push('\u{3}');
            key.push_str(&child_key(grandchild, old_name, new_name));
        }
        key
    }

    fn keyed_shape(node: &SemanticNode, old_name: &str, new_name: &str) -> Vec<String> {
        node.children
            .iter()
            .filter(|child| !is_identity_child(child, old_name, new_name))
            .map(|child| child_key(child, old_name, new_name))
            .collect()
    }

    let (old_name, new_name) = (old_node.label.as_str(), new_node.label.as_str());
    if body_shape(old_node, old_name, new_name) == body_shape(new_node, old_name, new_name) {
        return true;
    }
    keyed_shape(old_node, old_name, new_name) == keyed_shape(new_node, old_name, new_name)
}

pub(crate) fn same_id_named_rename_looks_compatible_node(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
) -> bool {
    if old_node.position.start_line == new_node.position.start_line {
        return true;
    }
    let mut new_descendants = HashMap::new();
    collect_descendant_identity_by_id_node(new_node, &mut new_descendants);
    has_matching_descendant_identity_node(old_node, &new_descendants)
}

pub(crate) fn collect_descendant_identity_by_id_node<'a>(
    node: &'a SemanticNode,
    result: &mut HashMap<&'a str, (&'a str, &'a str)>,
) {
    for child in &node.children {
        result.insert(
            child.id.as_str(),
            (child.node_type.as_str(), child.label.as_str()),
        );
        collect_descendant_identity_by_id_node(child, result);
    }
}

pub(crate) fn has_matching_descendant_identity_node(
    node: &SemanticNode,
    candidates: &HashMap<&str, (&str, &str)>,
) -> bool {
    node.children.iter().any(|child| {
        candidates
            .get(child.id.as_str())
            .is_some_and(|(candidate_type, candidate_label)| {
                *candidate_type == child.node_type && *candidate_label == child.label
            })
            || has_matching_descendant_identity_node(child, candidates)
    })
}

pub(crate) fn promote_imported_function_variable_renames_drafts<'a>(changes: &mut Vec<ChangeDraft<'a>>) {
    let deleted_functions: Vec<&SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node)
        .filter(|node| node.node_type == "function_definition")
        .collect();
    let added_imports: Vec<&SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
        .filter(|node| node.node_type == "import_from_statement")
        .collect();
    if deleted_functions.is_empty() || added_imports.is_empty() {
        return;
    }

    let mut additions = Vec::new();
    for old_function in deleted_functions {
        let Some(old_identifier) = first_parameter_identifier_node(old_function) else {
            continue;
        };
        let Some(new_identifier) = added_imports
            .iter()
            .filter_map(|import_node| best_import_identifier_node(import_node, &old_function.label))
            .max_by_key(|node| node.label.len())
        else {
            continue;
        };
        if old_identifier.label.is_empty()
            || new_identifier.label.is_empty()
            || old_identifier.label == new_identifier.label
            || change_pair_exists_drafts(
                changes,
                "REFACTORING",
                Some(old_identifier.id.as_str()),
                Some(new_identifier.id.as_str()),
            )
        {
            continue;
        }
        additions.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_identifier),
            new_node: Some(new_identifier),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description: format!(
                "Rename variable '{}' -> '{}'",
                old_identifier.label, new_identifier.label
            ),
            refactoring_kind: Some("RENAME_VARIABLE"),
            text_diff: None,
        });
    }
    changes.extend(additions);
}

pub(crate) fn collect_leaf_refs<'a>(node: &'a SemanticNode, out: &mut Vec<&'a SemanticNode>) {
    if node.children.is_empty() {
        out.push(node);
        return;
    }
    for child in &node.children {
        collect_leaf_refs(child, out);
    }
}

/// Root-to-node reference path inside `root`'s subtree (excluding `root` itself).
pub(crate) fn path_to_node<'a>(root: &'a SemanticNode, id: &str) -> Option<Vec<&'a SemanticNode>> {
    for child in &root.children {
        if child.id == id {
            return Some(vec![child]);
        }
        if let Some(mut path) = path_to_node(child, id) {
            path.insert(0, child);
            return Some(path);
        }
    }
    None
}

pub(crate) fn promote_label_updates_inside_moved_entities_drafts<'a>(changes: &mut Vec<ChangeDraft<'a>>) {
    let mut additions = Vec::new();
    for change in changes.iter() {
        if change.change_type != "MOVE" {
            continue;
        }
        let Some(old_entity) = change.old_node else {
            continue;
        };
        let Some(new_entity) = change.new_node else {
            continue;
        };
        if !is_entity_container_type(old_entity.node_type.as_str()) {
            continue;
        }
        let mut recovered_any = false;
        let old_descendants = all_descendant_node_refs_by_id(old_entity);
        let new_descendants = all_descendant_node_refs_by_id(new_entity);
        for (old_id, old_node) in old_descendants {
            let Some(new_node) = new_descendants.get(old_id) else {
                continue;
            };
            if old_node.node_type != new_node.node_type
                || !is_moved_child_update_type(old_node.node_type.as_str())
                || old_node.label == new_node.label
                || change_pair_exists_drafts(
                    changes,
                    "MODIFICATION",
                    Some(old_node.id.as_str()),
                    Some(new_node.id.as_str()),
                )
            {
                continue;
            }
            recovered_any = true;
            additions.push(ChangeDraft {
                change_type: "MODIFICATION",
                old_node: Some(old_node),
                new_node: Some(new_node),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!(
                    "Update {} -> {}",
                    format_node_ref(old_node),
                    format_node_ref(new_node)
                ),
                refactoring_kind: None,
                text_diff: None,
            });
        }

        // Id-based pairing only works when the move kept the subtree numbering. A move
        // across nesting levels (csharp block -> file-scoped namespace) renumbers every
        // descendant, the matcher never pairs the inner leaves (descendant seeding is
        // hash-gated), and the edit inside the moved entity vanished — the python side
        // recovers it by sequence-aligning the leaf (node_type, label) keys
        // (_recover_modifications_inside_moved_entities). Port: when the two subtrees
        // have the same leaf count, zip leaves positionally and surface each same-type
        // label delta at the deepest same-type/same-label ancestor pair (so the change
        // carries the enclosing member's name, e.g. method_declaration 'Bar'), falling
        // back to the leaf pair itself.
        if !recovered_any && old_entity.structural_hash != new_entity.structural_hash {
            let mut old_leaves = Vec::new();
            let mut new_leaves = Vec::new();
            collect_leaf_refs(old_entity, &mut old_leaves);
            collect_leaf_refs(new_entity, &mut new_leaves);
            if old_leaves.len() != new_leaves.len() {
                continue;
            }
            for (old_leaf, new_leaf) in old_leaves.iter().zip(&new_leaves) {
                if old_leaf.node_type != new_leaf.node_type || old_leaf.label == new_leaf.label
                {
                    continue;
                }
                let old_path = path_to_node(old_entity, old_leaf.id.as_str());
                let new_path = path_to_node(new_entity, new_leaf.id.as_str());
                let (mut anchor_old, mut anchor_new): (&SemanticNode, &SemanticNode) =
                    (old_leaf, new_leaf);
                if let (Some(old_path), Some(new_path)) = (old_path, new_path) {
                    for (old_ancestor, new_ancestor) in old_path.iter().zip(&new_path) {
                        if old_ancestor.node_type == new_ancestor.node_type
                            && old_ancestor.label == new_ancestor.label
                            && (is_named_entity_type(old_ancestor.node_type.as_str())
                                || is_moved_child_update_type(
                                    old_ancestor.node_type.as_str(),
                                ))
                        {
                            anchor_old = old_ancestor;
                            anchor_new = new_ancestor;
                        }
                    }
                }
                if change_pair_exists_drafts(
                    changes,
                    "MODIFICATION",
                    Some(anchor_old.id.as_str()),
                    Some(anchor_new.id.as_str()),
                ) || additions.iter().any(|draft| {
                    draft.old_node.is_some_and(|node| node.id == anchor_old.id)
                }) {
                    continue;
                }
                additions.push(ChangeDraft {
                    change_type: "MODIFICATION",
                    old_node: Some(anchor_old),
                    new_node: Some(anchor_new),
                    old_index: None,
                    new_index: None,
                    confidence: 0.85,
                    description: format!(
                        "Update inside moved {} '{}': {} -> {}",
                        old_entity.node_type,
                        old_entity.label,
                        format_node_ref(old_leaf),
                        format_node_ref(new_leaf)
                    ),
                    refactoring_kind: None,
                    text_diff: None,
                });
            }
        }
    }
    changes.extend(additions);
}

pub(crate) fn suppress_same_label_function_delete_for_addition_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
    matching: &[MatchPair<'_>],
) {
    // #253: a same-label ADDITION only accounts for a DELETION of the same entity in the SAME
    // scope — the parents must be matched to each other — and each addition accounts for at
    // most one deletion. `f` deleted from class A is not explained by `f` added to class B.
    let parent_of = |id: &str| id.rsplit_once('.').map(|(parent, _)| parent.to_owned());
    let matched_parents: HashSet<(String, String)> = matching
        .iter()
        .map(|pair| (pair.old_node.id.clone(), pair.new_node.id.clone()))
        .collect();
    let mut additions: HashMap<(&str, &str), Vec<Option<String>>> = HashMap::new();
    for node in changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
        .filter(|node| is_named_entity_type(node.node_type.as_str()))
    {
        additions
            .entry((node.node_type.as_str(), node.label.as_str()))
            .or_default()
            .push(parent_of(&node.id));
    }
    if additions.is_empty() {
        return;
    }
    let mut drop = HashSet::new();
    for (index, change) in changes.iter().enumerate() {
        if change.change_type != "DELETION" {
            continue;
        }
        let Some(node) = change.old_node else { continue };
        if !is_named_entity_type(node.node_type.as_str()) {
            continue;
        }
        let Some(candidates) = additions.get_mut(&(node.node_type.as_str(), node.label.as_str())) else {
            continue;
        };
        let old_parent = parent_of(&node.id);
        let same_scope = |new_parent: &Option<String>| match (&old_parent, new_parent) {
            (None, None) => true,
            (Some(o), Some(n)) => matched_parents.contains(&(o.clone(), n.clone())),
            _ => false,
        };
        if let Some(position) = candidates.iter().position(same_scope) {
            candidates.remove(position);
            drop.insert(index);
        }
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !drop.contains(&index);
        index += 1;
        keep
    });
}

/// Port of python `presentation.py::_suppress_haskell_signature_function_sibling_churn`
/// (language-gated to haskell by the caller). A Haskell routine is two sibling top-level
/// nodes — a `signature` (`f :: ...`) and a `function` (`f x = ...`) sharing the entity's
/// label. When the whole routine is added (or removed), the matcher emits BOTH a
/// `signature` and a `function` ADDITION/DELETION; the review only needs the `function`
/// one, so the sibling `signature` change is folded away as scaffold churn. Returns the
/// NOISE_SUPPRESSED evidence group when anything was suppressed.
pub(crate) fn suppress_haskell_signature_function_sibling_churn_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
) -> Option<Value> {
    let added_fn_labels: HashSet<&str> = changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
        .filter(|node| node.node_type == "function" && !node.label.is_empty())
        .map(|node| node.label.as_str())
        .collect();
    let deleted_fn_labels: HashSet<&str> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node)
        .filter(|node| node.node_type == "function" && !node.label.is_empty())
        .map(|node| node.label.as_str())
        .collect();
    if added_fn_labels.is_empty() && deleted_fn_labels.is_empty() {
        return None;
    }

    let mut old_labels = Vec::new();
    let mut new_labels = Vec::new();
    let mut old_ids = Vec::new();
    let mut new_ids = Vec::new();
    let mut suppressed = 0usize;
    changes.retain(|change| {
        let suppress = match change.change_type {
            "ADDITION" => change.new_node.is_some_and(|node| {
                node.node_type == "signature" && added_fn_labels.contains(node.label.as_str())
            }),
            "DELETION" => change.old_node.is_some_and(|node| {
                node.node_type == "signature" && deleted_fn_labels.contains(node.label.as_str())
            }),
            _ => false,
        };
        if suppress {
            if let Some(node) = change.old_node {
                collect_subtree_labels_and_ids(node, &mut old_labels, &mut old_ids);
            }
            if let Some(node) = change.new_node {
                collect_subtree_labels_and_ids(node, &mut new_labels, &mut new_ids);
            }
            suppressed += 1;
        }
        !suppress
    });
    if suppressed == 0 {
        return None;
    }
    Some(json!({
        "kind": "NOISE_SUPPRESSED",
        "raw_change_indices": [],
        "old_labels": dedup_preserve(old_labels),
        "new_labels": dedup_preserve(new_labels),
        "old_node_ids": dedup_preserve(old_ids),
        "new_node_ids": dedup_preserve(new_ids),
        "confidence": 0.75,
        "rule_id": "presentation.haskell.suppress_signature_function_sibling_churn",
        "metadata": {"index_space": "presentation_input", "suppressed_count": suppressed},
    }))
}

/// Port of python `presentation.py::_suppress_dart_signature_body_scaffold_churn`
/// (language-gated to dart by the caller). Dart's extractor exposes a function's
/// `function_signature` and `function_body` as siblings, so adding/editing a routine
/// leaks body scaffolding (`function_body`/`block`/`return_statement` add/delete, and
/// expression-body churn whose tokens are all rename labels) around the anchored
/// signature. Suppress that scaffold; keep the signature addition and real edits.
pub(crate) fn suppress_dart_signature_body_scaffold_churn_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
) -> Option<Value> {
    let mut rename_labels: HashSet<String> = HashSet::new();
    for change in changes.iter() {
        if change.change_type == "REFACTORING"
            && change
                .refactoring_kind
                .is_some_and(|kind| kind.contains("RENAME"))
        {
            if let Some(node) = change.old_node {
                if !node.label.is_empty() {
                    rename_labels.insert(node.label.clone());
                }
            }
            if let Some(node) = change.new_node {
                if !node.label.is_empty() {
                    rename_labels.insert(node.label.clone());
                }
            }
        }
    }

    // Operator leaves (#229) are structure, not rename content: a body whose only non-rename
    // labels are operators is still rename churn - but only when the removed and added
    // candidate subtrees carry the same operators, so `a + b` -> `x * y` stays visible.
    const SCAFFOLD_TYPES: [&str; 6] = [
        "additive_expression",
        "multiplicative_expression",
        "function_expression_body",
        "return_statement",
        "function_body",
        "block",
    ];
    fn concrete_and_operators(node: &SemanticNode) -> (Vec<&String>, Vec<&str>) {
        let (mut concrete, mut ops) = (Vec::new(), Vec::new());
        for n in std::iter::once(node).chain(node.descendants()) {
            if n.node_type == crate::operator_tokens::OPERATOR_NODE_TYPE {
                ops.push(n.label.as_str());
            } else if !n.label.is_empty() && n.label != node.node_type {
                concrete.push(&n.label);
            }
        }
        (concrete, ops)
    }
    let rename_churn = |node: &SemanticNode| {
        let (concrete, _) = concrete_and_operators(node);
        !concrete.is_empty() && concrete.iter().all(|label| rename_labels.contains(*label))
    };
    let (mut removed_ops, mut added_ops): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    if !rename_labels.is_empty() {
        for change in changes.iter() {
            let (node, side) = match change.change_type {
                "ADDITION" => (change.new_node, &mut added_ops),
                "DELETION" => (change.old_node, &mut removed_ops),
                _ => continue,
            };
            if let Some(node) = node.filter(|n| SCAFFOLD_TYPES.contains(&n.node_type.as_str())) {
                if rename_churn(node) {
                    side.extend(concrete_and_operators(node).1.into_iter().map(str::to_owned));
                }
            }
        }
    }
    removed_ops.sort();
    added_ops.sort();
    // Compare operators only when both sides have candidates here; when an earlier pass already
    // settled one side, this pass has nothing to compare and keeps the pre-#229 behaviour.
    let operators_unchanged = removed_ops.is_empty() || added_ops.is_empty() || removed_ops == added_ops;

    let mut old_labels = Vec::new();
    let mut new_labels = Vec::new();
    let mut old_ids = Vec::new();
    let mut new_ids = Vec::new();
    let mut suppressed = 0usize;
    changes.retain(|change| {
        let is_add = change.change_type == "ADDITION";
        let is_del = change.change_type == "DELETION";
        if !is_add && !is_del {
            return true;
        }
        let Some(node) = (if is_add { change.new_node } else { change.old_node }) else {
            return true;
        };
        let node_type = node.node_type.as_str();
        // The blanket function_body/block/return_statement arm died with the dart parser's
        // signature+body MERGE (#46/#72): whole-definition adds now travel as one
        // function_definition wrapper, so a bare body/block/return add-or-delete is a REAL
        // body edit that must surface (the trivial-body matrix's dart case). Only the
        // rename-label expression-churn arm remains.
        // Body kinds join the RENAME-CONDITIONED arm only (never blanket): a body node whose
        // concrete subtree labels are ALL rename participants is churn from a parameter
        // rename; one with any other content is a real edit and survives (trivial-body case).
        let suppress = SCAFFOLD_TYPES.contains(&node_type)
            && !rename_labels.is_empty()
            && rename_churn(node)
            && (operators_unchanged || concrete_and_operators(node).1.is_empty());
        if suppress {
            if is_add {
                collect_subtree_labels_and_ids(node, &mut new_labels, &mut new_ids);
            } else {
                collect_subtree_labels_and_ids(node, &mut old_labels, &mut old_ids);
            }
            suppressed += 1;
        }
        !suppress
    });
    if suppressed == 0 {
        return None;
    }
    Some(json!({
        "kind": "NOISE_SUPPRESSED",
        "raw_change_indices": [],
        "old_labels": dedup_preserve(old_labels),
        "new_labels": dedup_preserve(new_labels),
        "old_node_ids": dedup_preserve(old_ids),
        "new_node_ids": dedup_preserve(new_ids),
        "confidence": 0.75,
        "rule_id": "presentation.dart.suppress_signature_body_scaffold_churn",
        "metadata": {"index_space": "presentation_input", "suppressed_count": suppressed},
    }))
}

/// Collect a node's own + descendant labels (non-empty) and ids, mirroring python
/// `_labels`/`_node_ids` (self first, then descendants).
pub(crate) fn collect_subtree_labels_and_ids(
    node: &SemanticNode,
    labels: &mut Vec<String>,
    ids: &mut Vec<String>,
) {
    if !node.label.is_empty() {
        labels.push(node.label.clone());
    }
    ids.push(node.id.clone());
    for descendant in node.descendants() {
        if !descendant.label.is_empty() {
            labels.push(descendant.label.clone());
        }
        ids.push(descendant.id.clone());
    }
}

pub(crate) fn suppress_descendant_noise_drafts(changes: &mut Vec<ChangeDraft<'_>>) {
    // Suppression roots are split BY TYPE. A change inside a subtree that was DELETED (or,
    // on the new side, ADDED) is noise covered by that whole-subtree change. A change inside
    // a subtree that MOVED rode along with the move and is likewise noise. The distinction
    // that matters (issue #57 Root A): a MOVE whose OLD site is inside a DELETED container is
    // NOT noise — the node escaped the deletion, which IS the edit (csharp `name = "guest"`
    // leaving a collapsed `if`). So a MOVE/REORDER is suppressed on the old side only by a
    // MOVED ancestor, never by a mere deletion; a DELETION is still suppressed by a deleted
    // OR moved ancestor.
    let mut old_delete_roots: HashSet<String> = HashSet::new();
    let mut old_move_roots: HashSet<String> = HashSet::new();
    let mut new_add_roots: HashSet<String> = HashSet::new();
    let mut new_move_roots: HashSet<String> = HashSet::new();
    for change in changes.iter() {
        match change.change_type {
            "MOVE" => {
                if let Some(node) = change.old_node {
                    collect_suppression_root_id_node(node, &mut old_move_roots);
                }
                if let Some(node) = change.new_node {
                    collect_suppression_root_id_node(node, &mut new_move_roots);
                }
            }
            "DELETION" => {
                if let Some(node) = change.old_node {
                    collect_suppression_root_id_node(node, &mut old_delete_roots);
                }
            }
            "ADDITION" => {
                if let Some(node) = change.new_node {
                    collect_suppression_root_id_node(node, &mut new_add_roots);
                }
            }
            _ => {}
        }
    }
    if old_delete_roots.is_empty()
        && old_move_roots.is_empty()
        && new_add_roots.is_empty()
        && new_move_roots.is_empty()
    {
        return;
    }
    changes.retain(|change| match change.change_type {
        "DELETION" => !change.old_node.is_some_and(|node| {
            has_suppressed_ancestor_id(&node.id, &old_delete_roots)
                || has_suppressed_ancestor_id(&node.id, &old_move_roots)
        }),
        "MOVE" | "REORDER" => {
            let rode_along_old = change
                .old_node
                .is_some_and(|node| has_suppressed_ancestor_id(&node.id, &old_move_roots));
            let inside_new = change.new_node.is_some_and(|node| {
                has_suppressed_ancestor_id(&node.id, &new_move_roots)
                    || has_suppressed_ancestor_id(&node.id, &new_add_roots)
            });
            !(rode_along_old || inside_new)
        }
        "ADDITION" => !change.new_node.is_some_and(|node| {
            has_suppressed_ancestor_id(&node.id, &new_add_roots)
                || has_suppressed_ancestor_id(&node.id, &new_move_roots)
        }),
        _ => true,
    });
}

pub(crate) fn collect_suppression_root_id_node(node: &SemanticNode, result: &mut HashSet<String>) {
    if node.node_type == "module" {
        return;
    }
    result.insert(node.id.clone());
}

pub(crate) fn suppress_parent_modifications_drafts(
    changes: &mut Vec<ChangeDraft<'_>>, language: &str, sources: Option<(&str, &str)>,
) {
    // Member-level anchoring first: when an entity-container MODIFICATION (e.g.
    // method_declaration 'Bar') covers a bare LEAF modification, the member keeps the
    // review anchor and the leaf drops — MODIFICATION integer_literal('2') alone loses
    // the "which member changed" context (csharp file-scoped-namespace contract; python
    // presents the member level). Non-leaf children remain the more precise draft and
    // the parent drops, as before.
    //
    // Statement-profile anchoring (issue #57 delphi): for asm/bash/delphi the REVIEW UNIT is
    // the keyed statement — a statement-review-container MODIFICATION (`WriteLn(old)` ->
    // `WriteLn(new)`) anchors the review and its covered descendant MODIFICATIONs fold
    // (leaf or not), instead of the generic cascade preferring the innermost leaf.
    let statement_profiled = statement_profile_language(language);
    let mut drop_leaf = vec![false; changes.len()];
    for parent_index in 0..changes.len() {
        let parent = &changes[parent_index];
        if parent.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(parent_old), Some(parent_new)) = (parent.old_node, parent.new_node) else {
            continue;
        };
        let statement_anchor =
            statement_profiled && is_statement_review_container(parent_old, language);
        if !is_entity_container_type(parent_old.node_type.as_str()) && !statement_anchor {
            continue;
        }
        // A new title does not tell which text below it changed (#55).
        if crate::retitled_sections::is_retitled(parent_old, parent_new) {
            continue;
        }
        // Neither does an added `async`.
        if entity_anchors::async_differs(parent_old, parent_new) {
            continue;
        }
        // Nor does another word of its own, such as a type that is in no node: the change then
        // says `Change 'int' to 'long' in field`, and the new value is not in it.
        if sources.is_some_and(|(old, new)| opaque_payload::changed(parent_old, parent_new, old, new, language)) {
            continue;
        }
        for child_index in 0..changes.len() {
            if child_index == parent_index {
                continue;
            }
            let child = &changes[child_index];
            if child.change_type != "MODIFICATION" {
                continue;
            }
            let child_is_leaf = child
                .old_node
                .map_or(true, |node| node.children.is_empty())
                && child.new_node.map_or(true, |node| node.children.is_empty());
            // Statement anchors fold ALL covered descendant mods; entity anchors only leaves.
            if !child_is_leaf && !statement_anchor {
                continue;
            }
            // #253: folded only when every side of the child lies inside the anchor.
            if draft_inside_container(child, Some(parent_old), Some(parent_new)) {
                drop_leaf[child_index] = true;
            }
        }
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !drop_leaf[index];
        index += 1;
        keep
    });

    let mut modified_old_ids: HashSet<&str> = HashSet::new();
    let mut modified_new_ids: HashSet<&str> = HashSet::new();
    for change in changes.iter() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        if let Some(node) = change.old_node {
            modified_old_ids.insert(node.id.as_str());
        }
        if let Some(node) = change.new_node {
            modified_new_ids.insert(node.id.as_str());
        }
    }
    // #253: a descendant modification only replaces its parent when the parent's WHOLE delta
    // is reported by surviving evidence; a parent with an unrelated extra edit stays.
    let coverage = DeltaCoverage::of(changes, &HashSet::new());
    changes.retain(|change| {
        if change.change_type != "MODIFICATION" {
            return true;
        }
        // A statement-review-container MODIFICATION is the anchored review unit — never
        // dropped in favor of a more nested draft (its descendants folded above).
        if statement_profiled
            && change
                .old_node
                .is_some_and(|node| is_statement_review_container(node, language))
        {
            return true;
        }
        if change.old_node.zip(change.new_node).is_some_and(|(old, new)| entity_anchors::async_differs(old, new)) {
            return true;
        }
        if let (Some((old_source,new_source)),Some(old),Some(new)) =
            (sources,change.old_node,change.new_node) {
            if opaque_payload::changed(old,new,old_source,new_source,language) {
                return true; // A descendant edit cannot account for this node's own payload.
            }
        }
        let has_modified_old_descendant = change
            .old_node
            .is_some_and(|node| has_descendant_id_node(node, &modified_old_ids));
        let has_modified_new_descendant = change
            .new_node
            .is_some_and(|node| has_descendant_id_node(node, &modified_new_ids));
        if !(has_modified_old_descendant || has_modified_new_descendant) {
            return true;
        }
        match (change.old_node, change.new_node) {
            (Some(old), Some(new)) => !coverage.covers(old, new),
            _ => false,
        }
    });
}

pub(crate) fn has_descendant_id_node(node: &SemanticNode, ids: &HashSet<&str>) -> bool {
    node.children
        .iter()
        .any(|child| ids.contains(child.id.as_str()) || has_descendant_id_node(child, ids))
}

/// True when any hierarchical-id ancestor of `id` (its `a.b.c` prefixes) is in `set`.
/// Node ids are `parent.child_index`, so `0.1` is an ancestor of `0.1.2`.
pub(crate) fn id_ancestor_in_set(id: &str, set: &HashSet<&str>) -> bool {
    let mut cursor = id;
    while let Some((prefix, _)) = cursor.rsplit_once('.') {
        if set.contains(prefix) {
            return true;
        }
        cursor = prefix;
    }
    false
}

pub(crate) fn suppress_candidate_move_noise_drafts(changes: &mut Vec<ChangeDraft<'_>>) {
    let modified_pairs: HashSet<(&str, &str)> = changes
        .iter()
        .filter(|change| change.change_type == "MODIFICATION")
        .filter_map(|change| Some((change.old_node?.id.as_str(), change.new_node?.id.as_str())))
        .collect();
    // A MOVE of a "noise" statement type is usually a within-container REORDER — noise. But
    // when the statement relocated OUT of a container that is itself being DELETED (csharp
    // `name = "guest"` leaving a collapsed `if`, issue #57 Root A), the move IS the edit and
    // must survive. Distinguish by whether the moved node's old container is deleted.
    let updated_pairs: HashSet<(String, String)> = changes
        .iter()
        .filter(|change| matches!(change.change_type, "MODIFICATION" | "REFACTORING"))
        .filter_map(|change| Some((change.old_node?, change.new_node?)))
        .filter(|(old, new)| old.label != new.label)
        .map(|(old, new)| (old.id.clone(), new.id.clone()))
        .collect();
    let deleted_old_ids: HashSet<&str> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node.map(|node| node.id.as_str()))
        .collect();

    changes.retain(|change| {
        if change.change_type != "MOVE" {
            return true;
        }
        if let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) {
            if modified_pairs.contains(&(old_node.id.as_str(), new_node.id.as_str())) {
                return false;
            }
            if id_ancestor_in_set(old_node.id.as_str(), &deleted_old_ids) {
                return true;
            }
            // Playground sweep (Go `func add(a, b int)` -> `(x, y int)`): the renamed
            // parameter_declaration was re-matched, so its unchanged `int` surfaced as
            // `Move type_identifier('int') -> type_identifier('int')`. Same path, same text, same
            // start, under a parent reported as renamed: nothing moved. (An XML identity-key re-parenting
            // keeps its parent's label, so that move is kept.)
            let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned()).unwrap_or_default();
            if old_node.id == new_node.id
                && old_node.label == new_node.label
                && old_node.position.start_line == new_node.position.start_line
                && old_node.position.start_col == new_node.position.start_col
                && updated_pairs.contains(&(parent(&old_node.id), parent(&new_node.id)))
            {
                return false;
            }
            // A NESTING-DEPTH change is a block-membership change (python dedent: `print(x)`
            // leaving the function body; the off-side rule makes that a behavior change) — the
            // move IS the edit. Positional displacement (something inserted above) never changes
            // a node's depth, so this keeps genuine relocations without readmitting shift noise.
            let depth = |id: &str| id.matches('.').count();
            if depth(old_node.id.as_str()) != depth(new_node.id.as_str()) {
                return true;
            }
        }
        // #338: `block` is noise only as an anonymous code body (python `block`). A declarative
        // block names itself (`kernel.accounts.note`, `ingress`), so moving it to another
        // parent block is the edit, even at the same nesting depth.
        let node = change.old_node.or(change.new_node);
        !node.is_some_and(|node| {
            is_move_noise_type(node.node_type.as_str())
                && !crate::declarative_blocks::is_identity_block(node)
        })
    });
}

/// A renamed container is not a relocation (issue #57 payoff, ts function-rename): the
/// rename pair was promoted from unmatched DELETE+ADD, so its content-matched CHILDREN
/// (formal_parameters, statement_block) carry parent ids from two "different" containers
/// and the edit script flags them as MOVEs. A MOVE whose endpoints are both inside the
/// SAME refactoring pair's subtrees is stationary — the container renamed around it.
pub(crate) fn suppress_child_moves_under_refactoring_pair_drafts(changes: &mut Vec<ChangeDraft<'_>>) {
    let pairs: Vec<(String, String)> = changes
        .iter()
        .filter(|change| change.change_type == "REFACTORING")
        .filter_map(|change| {
            Some((
                format!("{}.", change.old_node?.id),
                format!("{}.", change.new_node?.id),
            ))
        })
        .collect();
    if pairs.is_empty() {
        return;
    }
    changes.retain(|change| {
        if change.change_type != "MOVE" {
            return true;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            return true;
        };
        !pairs.iter().any(|(old_prefix, new_prefix)| {
            old_node.id.starts_with(old_prefix.as_str())
                && new_node.id.starts_with(new_prefix.as_str())
        })
    });
}

/// #299: a MOVE whose old and new nodes both sit inside the matched old/new pair of one
/// MODIFICATION of a statement/expression is the surviving sub-expression of that edit (an
/// operand removed around it), not moved code. Fold it into the modification by dropping the
/// MOVE. Moves that cross a block/body boundary (statement reorders inside a modified
/// function, branch-to-branch moves) and modifications of entities/containers are left alone.
///
/// An identity-keyed node (an element with its own XML schema coordinate key: bundled POM /
/// MSBuild, or a user-registered dialect) is an entity boundary too: the profile forbids
/// pairing across identities, so a MOVE through one (`<price>` leaving `book[isbn=978-0]` for
/// `book[isbn=978-9]`) is the identity change the profile exists to surface, never a
/// sub-expression of the enclosing modification.
pub(crate) fn suppress_subexpression_moves_inside_modified_statement_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    language: &str,
) {
    if !changes.iter().any(|change| change.change_type == "MOVE") {
        return;
    }
    let coordinate_fn = if language == "xml" { xml_schema_coordinate_fn(old_tree, new_tree) } else { None };
    let old_keyed = identity_keyed_node_ids(old_tree, coordinate_fn.as_ref());
    let new_keyed = identity_keyed_node_ids(new_tree, coordinate_fn.as_ref());
    // A keyed modification root is an entity (refinement may pair book[978-0] with
    // book[978-9] after the matcher refused to): never a statement to fold moves into.
    let modified: Vec<(&SemanticNode, &SemanticNode)> = changes
        .iter()
        .filter(|change| change.change_type == "MODIFICATION")
        .filter_map(|change| Some((change.old_node?, change.new_node?)))
        .filter(|(old, new)| !is_move_container_type(&old.node_type) && !is_move_container_type(&new.node_type))
        .filter(|(old, new)| !old_keyed.contains(&old.id) && !new_keyed.contains(&new.id))
        .collect();
    if modified.is_empty() {
        return;
    }
    changes.retain(|change| {
        if change.change_type != "MOVE" {
            return true;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            return true;
        };
        !modified.iter().any(|(old_parent, new_parent)| {
            expression_path_within(old_parent, &old_node.id, &old_keyed)
                && expression_path_within(new_parent, &new_node.id, &new_keyed)
        })
    });
}

/// Ids of the nodes in `tree` that carry their own schema identity key under the profile
/// claiming the diffed pair (empty when no identity profile applies).
fn identity_keyed_node_ids(tree: &SemanticNode, coordinate_fn: Option<&XmlCoordinateFn>) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Some(coordinate_fn) = coordinate_fn else {
        return ids;
    };
    let mut stack = vec![tree];
    while let Some(node) = stack.pop() {
        if coordinate_fn(node).is_some() {
            ids.insert(node.id.clone());
        }
        stack.extend(node.children.iter());
    }
    ids
}

/// Entities, bodies and other statement containers: a move inside one is a real move.
fn is_move_container_type(node_type: &str) -> bool {
    is_entity_container_type(node_type)
        || is_function_entity_type(node_type)
        || is_class_entity_type(node_type)
        || node_type.ends_with("block")
        || node_type.ends_with("body")
        || node_type.ends_with("_list") && node_type.starts_with("statement")
        || matches!(node_type, "module" | "program" | "source_file" | "compilation_unit" | "suite"
            | "compound_statement" | "if_statement" | "else_clause" | "elif_clause" | "for_statement"
            | "while_statement" | "try_statement" | "with_statement" | "match_statement" | "switch_statement"
            | "case_clause" | "except_clause" | "finally_clause")
}

/// `target_id` is a strict descendant of `root` reached without passing a container or an
/// identity-keyed node (`keyed`); a keyed target is itself an entity, so it never qualifies.
fn expression_path_within(root: &SemanticNode, target_id: &str, keyed: &HashSet<String>) -> bool {
    fn walk(node: &SemanticNode, target_id: &str, keyed: &HashSet<String>) -> Option<bool> {
        for child in &node.children {
            if child.id == target_id {
                return Some(!keyed.contains(&child.id));
            }
            if target_id.starts_with(&format!("{}.", child.id)) {
                if is_move_container_type(&child.node_type) || keyed.contains(&child.id) {
                    return Some(false);
                }
                return walk(child, target_id, keyed);
            }
        }
        None
    }
    target_id.starts_with(&format!("{}.", root.id)) && walk(root, target_id, keyed) == Some(true)
}

pub(crate) fn suppress_child_modifications_under_preferred_parent_drafts(
    changes: &mut Vec<ChangeDraft<'_>>, sources: Option<(&str, &str, &str)>,
) {
    // A child whose own text changed (`final int x` -> `int x`) is the edit itself when nothing
    // else below the parent says so: the parent alone has no difference to show, and a later pass
    // removes it.
    let is_the_edit = |change: &ChangeDraft<'_>, parent: (Option<&SemanticNode>, Option<&SemanticNode>)| {
        let (Some(old), Some(new), (Some(old_parent), Some(new_parent)), Some((a, b, language))) =
            (change.old_node, change.new_node, parent, sources)
        else {
            return false;
        };
        opaque_payload::changed(old, new, a, b, language)
            && !leaf_label_delta(old_parent, new_parent, true)
            && !opaque_payload::changed(old_parent, new_parent, a, b, language)
    };
    // #253: the child is folded into a preferred parent only when every side it has lies inside
    // THAT parent's corresponding side (not old under one parent and new elsewhere).
    let parents: Vec<(Option<&SemanticNode>, Option<&SemanticNode>)> = changes
        .iter()
        .filter(|change| change.change_type == "MODIFICATION")
        .filter(|change| change.old_node.or(change.new_node)
            .is_some_and(|node| is_preferred_modification_parent_type(node.node_type.as_str())))
        .map(|change| (change.old_node, change.new_node))
        .filter(|(old, new)| !old.is_some_and(|n| n.node_type == "module") && !new.is_some_and(|n| n.node_type == "module"))
        .collect();
    if parents.is_empty() {
        return;
    }
    changes.retain(|change| {
        if change.change_type != "MODIFICATION" {
            return true;
        }
        if is_label_changing_identifier_modification_draft(change) {
            return true;
        }
        let node = change.old_node.or(change.new_node);
        if node.is_some_and(|node| is_preferred_modification_parent_type(node.node_type.as_str())) {
            return true;
        }
        !parents.iter().any(|(old, new)| draft_inside_container(change, *old, *new) && !is_the_edit(change, (*old, *new)))
    });
}

pub(crate) fn collect_descendant_ids_node(node: &SemanticNode, result: &mut HashSet<String>) {
    if node.node_type == "module" {
        return;
    }
    for child in &node.children {
        result.insert(child.id.clone());
        collect_descendant_ids_node(child, result);
    }
}

pub(crate) fn is_label_changing_identifier_modification_draft(change: &ChangeDraft<'_>) -> bool {
    let Some(old_node) = change.old_node else {
        return false;
    };
    let Some(new_node) = change.new_node else {
        return false;
    };
    old_node.node_type == "identifier"
        && new_node.node_type == "identifier"
        && old_node.label != new_node.label
}

/// Content leaves are leaves carrying a real token: containers default their label to
/// their node_type, so `label != node_type` separates `identifier(println)` from
/// structural shells like `statement_list(statement_list)`.
pub(crate) fn collect_content_leaf_ids<'a>(node: &'a SemanticNode, out: &mut Vec<&'a str>) {
    if node.children.is_empty() {
        if !node.label.is_empty() && node.label != node.node_type {
            out.push(node.id.as_str());
        }
        return;
    }
    for child in &node.children {
        collect_content_leaf_ids(child, out);
    }
}

pub(crate) fn collect_subtree_ids<'a>(node: &'a SemanticNode, out: &mut HashSet<&'a str>) {
    out.insert(node.id.as_str());
    for child in &node.children {
        collect_subtree_ids(child, out);
    }
}

pub(crate) fn suppress_candidate_container_noise_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    matching: &[MatchPair<'a>],
) {
    // NB: reorder fate is NOT decided here. This function used to also drop every
    // same-identity named-entity REORDER, duplicating (and pre-empting) the discrimination
    // in suppress_low_signal_reorders_drafts — so a genuine swap of two functions lost its
    // evidence in the refine pass and the diff read style-only (issue #12). Reorders flow
    // through to finalize, where insertion shifts are suppressed (with the NOISE_SUPPRESSED
    // group + count) and genuine relocations promote to MOVE.
    //
    // A bare `block`/`module` ADDITION/DELETION is wrapper noise ONLY when its content is
    // accounted for: every content leaf in its subtree is either matched to the other side
    // (re-wrapped unchanged code) or carried by another surviving non-container draft.
    // When the container is the SOLE carrier of unmatched content — an empty body gaining
    // its first statements — the earlier blanket drop erased the diff entirely (go
    // trivial-body -> 0 changes, issue #57 pilot). The first guard attempt ("no other
    // draft covers it", commit e8b5ce8) kept re-wrap containers whose children were
    // matched-but-not-drafted and broke 7 truthiness contracts; the matched-leaf test is
    // what distinguishes those from genuine new content.
    let matched_old: HashSet<&str> = matching
        .iter()
        .map(|pair| pair.old_node.id.as_str())
        .collect();
    let matched_new: HashSet<&str> = matching
        .iter()
        .map(|pair| pair.new_node.id.as_str())
        .collect();

    let is_container_draft = |change: &ChangeDraft<'_>| {
        matches!(change.change_type, "ADDITION" | "DELETION")
            && change
                .new_node
                .or(change.old_node)
                .is_some_and(|node| matches!(node.node_type.as_str(), "module" | "block"))
    };

    let mut drop = vec![false; changes.len()];
    for index in 0..changes.len() {
        if !is_container_draft(&changes[index]) {
            continue;
        }
        let change = &changes[index];
        let is_addition = change.change_type == "ADDITION";
        let node = if is_addition {
            change.new_node
        } else {
            change.old_node
        };
        let Some(node) = node else {
            drop[index] = true;
            continue;
        };
        let matched = if is_addition {
            &matched_new
        } else {
            &matched_old
        };
        // Coverage comes from other NON-container drafts on the same side; counting other
        // containers would let two nested container drafts cover each other and both drop.
        let mut covered: HashSet<&str> = HashSet::new();
        for (other_index, other) in changes.iter().enumerate() {
            if other_index == index || is_container_draft(other) {
                continue;
            }
            let other_node = if is_addition {
                other.new_node
            } else {
                other.old_node
            };
            if let Some(other_node) = other_node {
                collect_subtree_ids(other_node, &mut covered);
            }
        }
        let mut content_leaves: Vec<&str> = Vec::new();
        for child in &node.children {
            collect_content_leaf_ids(child, &mut content_leaves);
        }
        let sole_carrier = content_leaves
            .iter()
            .any(|leaf_id| !matched.contains(leaf_id) && !covered.contains(leaf_id));
        drop[index] = !sole_carrier;
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !drop[index];
        index += 1;
        keep
    });
}
/// A rename must never hide a behavioural change in the same entity.
///
/// The promotion this guards DISCARDS the DELETION/ADDITION pair it collapses, so any change
/// inside those subtrees is discarded with them — and the survivor is labelled REFACTORING,
/// which asserts behaviour did NOT change. See intentumdiff-core#18.
#[cfg(test)]
mod rename_body_tests {
    use super::*;

    fn node(id: &str, node_type: &str, label: &str, hash: &str, children: Vec<SemanticNode>)
        -> SemanticNode
    {
        SemanticNode {
            id: id.to_owned(),
            node_type: node_type.to_owned(),
            label: label.to_owned(),
            position: NodePosition { start_line: 1, start_col: 0, end_line: 1, end_col: 0 },
            structural_hash: hash.to_owned(),
            children,
            parent_type: None,
            type_info: None,
            facts: None,
        }
    }

    fn func(label: &str, body_hash: &str) -> SemanticNode {
        node("f1", "function_definition", label, "outer", vec![
            node("i1", "identifier", label, "ident-of-name", vec![]),
            node("b1", "block", "", body_hash, vec![]),
        ])
    }

    #[test]
    fn a_pure_rename_has_an_unchanged_body() {
        // The name differs, the body hash does not — exactly what REFACTORING is for.
        assert!(rename_body_is_unchanged(&func("total", "same"), &func("calculate_total", "same")));
    }

    /// An INI section, whose children hash their QUALIFIED PATH. Renaming the section therefore
    /// re-hashes every key inside it even though not one of them was edited — the section name
    /// is baked into the hash of children whose labels never mention it, so no label-based
    /// filter can recover the match.
    fn ini_section(name: &str, port: &str) -> SemanticNode {
        node("s1", "section", name, &format!("sec:{name}"), vec![
            node("k1", "property", "host = 0.0.0.0", &format!("{name}.host"), vec![]),
            node("k2", "property", &format!("port = {port}"), &format!("{name}.port"), vec![]),
            node("k3", "property", "timeout_seconds = 45", &format!("{name}.timeout"), vec![]),
        ])
    }

    #[test]
    fn a_renamed_ini_section_with_untouched_keys_has_an_unchanged_body() {
        // Every child hash differs, and every child label is identical. Hash comparison cannot
        // answer this; the normalised-shape fallback can.
        assert!(rename_body_is_unchanged(
            &ini_section("server", "8080"),
            &ini_section("serverRenamed", "8080"),
        ));
    }

    #[test]
    fn a_renamed_ini_section_with_an_edited_key_is_not_an_unchanged_body() {
        // The #18 guarantee, on the path that made the fallback necessary. `port` changed, so
        // this must NOT be promoted to a tidy REFACTORING even though the hashes are useless
        // here and every other key is untouched.
        assert!(!rename_body_is_unchanged(
            &ini_section("server", "8080"),
            &ini_section("serverRenamed", "9090"),
        ));
    }

    #[test]
    fn normalising_the_name_does_not_leave_a_suffix_behind() {
        // `server` is a PREFIX of `serverRenamed`. Replacing the short name first would turn
        // `serverRenamed` into `\u{1}Renamed` on one side and `\u{1}` on the other, so a pure
        // rename would look like a body change. Longest-first ordering is what prevents that.
        let old = node("s1", "section", "server", "h", vec![
            node("c1", "property", "alias = server", "a", vec![]),
        ]);
        let new = node("s1", "section", "serverRenamed", "h2", vec![
            node("c1", "property", "alias = serverRenamed", "b", vec![]),
        ]);
        assert!(rename_body_is_unchanged(&old, &new));
    }

    #[test]
    fn a_rename_with_an_edited_body_is_not_an_unchanged_body() {
        // THE regression. Previously the guard asked only whether the entity started on the
        // same line, so this promoted and the body edit vanished.
        assert!(!rename_body_is_unchanged(&func("total", "before"), &func("calculate_total", "after")));
    }

    #[test]
    fn the_entitys_own_identifier_is_ignored() {
        // Including it would make EVERY rename look like a body change, disabling the feature
        // rather than fixing it.
        let a = func("total", "same");
        let b = func("calculate_total", "same");
        assert_ne!(a.children[0].label, b.children[0].label, "fixture must differ by name");
        assert!(rename_body_is_unchanged(&a, &b));
    }

    #[test]
    fn a_body_gaining_a_statement_is_a_change() {
        let a = func("total", "same");
        let mut b = func("total", "same");
        b.children.push(node("s2", "if_statement", "", "new-guard", vec![]));
        assert!(!rename_body_is_unchanged(&a, &b));
    }
}

#[cfg(test)]
#[path = "moved_subexpression_tests.rs"]
mod moved_subexpression_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "identity_key_move_source_tests.rs"]
mod identity_key_move_source_tests;

#[cfg(test)]
#[path = "delta_coverage_tests.rs"]
mod delta_coverage_tests;

/// #340: a value rewritten into a different SHAPE (`type = text` ->
/// `type = varchar(512)`: a leaf `type_expression` becomes one with `type_arguments`) is one
/// edit. The value pair is promoted to a MODIFICATION, but the new value's own children were
/// inserted under it and survive as separate ADDITIONs. A leaf has no descendants for them to
/// match, so everything added below the leaf's partner is that MODIFICATION's new shape. The
/// mirror holds for DELETIONs below an old container whose partner is a leaf.
///
/// Only leaf partners qualify: under a modified CONTAINER an addition can be an independent
/// edit (a new sibling statement), so it stays.
pub(crate) fn fold_reshaped_leaf_value_children_drafts(changes: &mut Vec<ChangeDraft<'_>>) {
    let mut grown: Vec<String> = Vec::new(); // new-side prefixes: old leaf -> new container
    let mut shrunk: Vec<String> = Vec::new(); // old-side prefixes: old container -> new leaf
    for change in changes.iter() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        // The folded children are reported only through this MODIFICATION, so it must carry a
        // visible delta itself. A same-label one (a truncated `return 1;` -> `return`) can be
        // suppressed later as redundant, which would leave the edit unreported.
        if old.label == new.label && old.node_type == new.node_type {
            continue;
        }
        if old.children.is_empty() && !new.children.is_empty() {
            grown.push(format!("{}.", new.id));
        } else if new.children.is_empty() && !old.children.is_empty() {
            shrunk.push(format!("{}.", old.id));
        }
    }
    if grown.is_empty() && shrunk.is_empty() {
        return;
    }
    changes.retain(|change| match change.change_type {
        "ADDITION" => !change
            .new_node
            .is_some_and(|n| grown.iter().any(|p| n.id.starts_with(p.as_str()))),
        "DELETION" => !change
            .old_node
            .is_some_and(|n| shrunk.iter().any(|p| n.id.starts_with(p.as_str()))),
        _ => true,
    });
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "type_and_value_source_tests.rs"]
mod type_and_value_source_tests;
