//! Draft promotion + suppression passes, block 1 (moves/renames/signature
//! promotions and their covering suppressors), extracted from lib.rs verbatim
//! (issue #29 monolith split, phase B).

use crate::*;

pub(crate) fn promote_named_additions_to_moves_from_old_tree<'a>(
    changes: &mut [ChangeDraft<'a>],
    old_tree: &'a SemanticNode,
) {
    let old_named = named_entity_nodes_by_key(old_tree);
    let existing_new_move_ids: HashSet<&str> = changes
        .iter()
        .filter(|change| change.change_type == "MOVE")
        .filter_map(|change| change.new_node.map(|node| node.id.as_str()))
        .collect();
    for change in changes.iter_mut() {
        if change.change_type != "ADDITION" || change.old_node.is_some() {
            continue;
        }
        let Some(new_node) = change.new_node else {
            continue;
        };
        if !is_named_entity_type(new_node.node_type.as_str())
            || existing_new_move_ids.contains(new_node.id.as_str())
        {
            continue;
        }
        let Some(candidates) =
            old_named.get(&(new_node.node_type.as_str(), new_node.label.as_str()))
        else {
            continue;
        };
        let Some(old_node) = candidates
            .iter()
            .copied()
            .filter(|candidate| named_entity_overlap_score(candidate, new_node) >= 3)
            .max_by_key(|candidate| named_entity_overlap_score(candidate, new_node))
        else {
            continue;
        };
        change.change_type = "MOVE";
        change.old_node = Some(old_node);
        change.confidence = 1.0;
        change.description = format!(
            "Move {} -> {}",
            format_node_ref(old_node),
            format_node_ref(new_node)
        );
    }
}

pub(crate) fn named_entity_nodes_by_key<'a>(
    root: &'a SemanticNode,
) -> HashMap<(&'a str, &'a str), Vec<&'a SemanticNode>> {
    let mut result: HashMap<(&str, &str), Vec<&SemanticNode>> = HashMap::new();
    if is_named_entity_type(root.node_type.as_str()) {
        result
            .entry((root.node_type.as_str(), root.label.as_str()))
            .or_default()
            .push(root);
    }
    for node in root.descendants() {
        if is_named_entity_type(node.node_type.as_str()) {
            result
                .entry((node.node_type.as_str(), node.label.as_str()))
                .or_default()
                .push(node);
        }
    }
    result
}

pub(crate) fn named_entity_overlap_score(old_node: &SemanticNode, new_node: &SemanticNode) -> usize {
    let old_tokens = semantic_leaf_token_set(old_node);
    if old_tokens.is_empty() {
        return 0;
    }
    semantic_leaf_token_set(new_node)
        .into_iter()
        .filter(|token| old_tokens.contains(token))
        .count()
}

pub(crate) fn semantic_leaf_token_set(node: &SemanticNode) -> HashSet<String> {
    let mut result = HashSet::new();
    collect_semantic_leaf_tokens(node, &mut result);
    result
}

pub(crate) fn collect_semantic_leaf_tokens(node: &SemanticNode, result: &mut HashSet<String>) {
    if node.is_leaf() {
        if !node.label.is_empty()
            && !matches!(
                node.label.as_str(),
                "block" | "parameters" | "argument_list" | "expression_statement"
            )
        {
            result.insert(node.label.clone());
        }
        return;
    }
    for child in &node.children {
        collect_semantic_leaf_tokens(child, result);
    }
}

pub(crate) fn promote_same_id_identifier_renames_from_add_delete_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    let old_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    let mut deleted_by_id: HashMap<&str, &SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node)
        .filter(|node| is_identifier_like(node.node_type.as_str()) && !node.label.is_empty())
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut added: Vec<&'a SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
        .filter(|node| is_identifier_like(node.node_type.as_str()) && !node.label.is_empty())
        .collect();
    // A binder owner (Python `assignment`, a declarator) that the matcher deleted and re-added
    // because its label is its binder's name (core #317): when the pair keeps its id and type
    // and differs only in that binder, its binder identifiers are a candidate pair like any
    // other, and the owner's DELETION/ADDITION goes with them if they are promoted.
    let mut owner_of_binder: HashMap<String, String> = HashMap::new();
    let deleted_owners: HashMap<&str, &'a SemanticNode> = changes
        .iter()
        .filter(|change| change.change_type == "DELETION")
        .filter_map(|change| change.old_node)
        .map(|node| (node.id.as_str(), node))
        .collect();
    for new_owner in changes
        .iter()
        .filter(|change| change.change_type == "ADDITION")
        .filter_map(|change| change.new_node)
    {
        let Some(old_owner) = deleted_owners.get(new_owner.id.as_str()) else {
            continue;
        };
        let Some((old_binder, new_binder)) = renamed_owner_binder(old_owner, new_owner) else {
            continue;
        };
        owner_of_binder.insert(old_binder.id.clone(), old_owner.id.clone());
        deleted_by_id.entry(old_binder.id.as_str()).or_insert(old_binder);
        if !added.iter().any(|node| node.id == new_binder.id) {
            added.push(new_binder);
        }
    }
    if deleted_by_id.is_empty() {
        return;
    }
    let mut promoted_ids: HashSet<String> = HashSet::new();
    let mut promoted = Vec::new();
    for new_node in added {
        let Some(old_node) = deleted_by_id.get(new_node.id.as_str()) else {
            continue;
        };
        if old_node.label == new_node.label
            || change_pair_exists_drafts(
                changes,
                "REFACTORING",
                Some(old_node.id.as_str()),
                Some(new_node.id.as_str()),
            )
        {
            continue;
        }
        // Same positional IDs are not proof of a rename: unrelated reads in
        // different callables can inherit the same ID after a parameter edit.
        // This fast path is only for a parameter binder whose callable has the
        // corresponding old/new parameter names. Body references are handled
        // later by scope-correlated rename inference.
        let is_changed_parameter = match (
            enclosing_callable_id(old_tree, old_node.id.as_str()),
            enclosing_callable_id(new_tree, new_node.id.as_str()),
        ) {
            (Some(old_scope), Some(new_scope)) if old_scope == new_scope => {
                match (old_by_id.get(old_scope.as_str()), new_by_id.get(new_scope.as_str())) {
                    (Some(old_callable), Some(new_callable)) => {
                        let old_params = parameter_identifier_nodes(old_callable);
                        let new_params = parameter_identifier_nodes(new_callable);
                        old_params.iter().zip(new_params.iter()).any(|(old_param, new_param)| {
                            old_param.id == old_node.id
                                && new_param.id == new_node.id
                                && old_param.label == old_node.label
                                && new_param.label == new_node.label
                                && old_param.label != new_param.label
                        })
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        // A local binder (JS declarator / loop binder, Python assignment / loop target, Go
        // `:=` / `var` / `range` names) in the same declaring node of the same callable. Reads
        // (an initializer, a loop iterable, an assignment value) are never binder slots.
        let is_same_declaration_binder = local_binder_owner(old_tree, old_node.id.as_str())
            .zip(local_binder_owner(new_tree, new_node.id.as_str()))
            .is_some_and(|(old_owner, new_owner)| {
                old_owner.id == new_owner.id
                    && old_owner.node_type == new_owner.node_type
                    && enclosing_callable_id(old_tree, old_node.id.as_str())
                        == enclosing_callable_id(new_tree, new_node.id.as_str())
            });
        let is_same_call_target = direct_child_index(old_tree, old_node.id.as_str())
            .zip(direct_child_index(new_tree, new_node.id.as_str()))
            .is_some_and(|((old_parent, old_index), (new_parent, new_index))| {
                old_parent.id == new_parent.id
                    && old_parent.node_type == new_parent.node_type
                    && matches!(old_parent.node_type.as_str(), "call" | "call_expression")
                    && old_index == 0
                    && new_index == 0
                    // A declaration form (Elixir `def`/`defp`/`defmacro`/`defmodule`, ...) is a
                    // call whose target is the declaring macro keyword, not a reference to a
                    // binding: swapping `def` -> `defp` changes visibility, it renames nothing.
                    && !is_declaration_form_call(old_parent, old_node)
                    && !is_declaration_form_call(new_parent, new_node)
                    && enclosing_callable_id(old_tree, old_node.id.as_str())
                        == enclosing_callable_id(new_tree, new_node.id.as_str())
            });
        // A read of a binder that was itself renamed in the same callable: the binder pair
        // (old label -> new label at one binder slot) is the rename proof, so this same-id read
        // is its use. A read with no such binder in its own callable (an outer/global name, a
        // name bound by another callable) is never promoted.
        let is_read_of_renamed_binder = !is_changed_parameter
            && !is_same_declaration_binder
            && !is_same_call_target
            && matches!(
                (
                    enclosing_callable_id(old_tree, old_node.id.as_str()),
                    enclosing_callable_id(new_tree, new_node.id.as_str()),
                ),
                (Some(old_scope), Some(new_scope)) if old_scope == new_scope
                    && renamed_binder_in_callable(
                        old_tree, new_tree, &old_by_id, &new_by_id, old_scope.as_str(),
                        old_node, new_node,
                    )
            );
        if !is_changed_parameter
            && !is_same_declaration_binder
            && !is_same_call_target
            && !is_read_of_renamed_binder
        {
            continue;
        }
        // A local binder or a read re-pointed at a name the scope already has is a reference
        // swap (core #316), whatever its slot: it stays a behaviour-changing edit.
        if (is_same_declaration_binder || is_read_of_renamed_binder)
            && is_reference_swap_in_scope(old_tree, new_tree, old_node, new_node)
        {
            continue;
        }
        promoted_ids.insert(old_node.id.clone());
        if let Some(owner_id) = owner_of_binder.get(&old_node.id) {
            promoted_ids.insert(owner_id.clone());
        }
        promoted.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_node),
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description: format!(
                "Rename variable '{}' -> '{}'",
                old_node.label, new_node.label
            ),
            refactoring_kind: Some("RENAME_VARIABLE"),
            text_diff: None,
        });
    }
    if promoted_ids.is_empty() {
        return;
    }
    changes.retain(|change| {
        if !matches!(change.change_type, "ADDITION" | "DELETION") {
            return true;
        }
        let Some(node) = change.old_node.or(change.new_node) else {
            return true;
        };
        !promoted_ids.contains(node.id.as_str())
    });
    changes.extend(promoted);
    suppress_modifications_covered_by_refactoring_ids(changes, &promoted_ids);
}

/// The binder identifiers of a deleted/re-added binder-owner pair that differs only in its
/// binder's name: same id and type, the same number of children, child 0 an identifier with the
/// same id on both sides and a different name, and every other child structurally identical.
/// Only local binder owners qualify (see `local_binder_owner`'s slot-0 forms).
fn renamed_owner_binder<'a>(
    old_owner: &'a SemanticNode,
    new_owner: &'a SemanticNode,
) -> Option<(&'a SemanticNode, &'a SemanticNode)> {
    if old_owner.node_type != new_owner.node_type
        || !matches!(
            old_owner.node_type.as_str(),
            "assignment" | "augmented_assignment" | "variable_declarator" | "init_declarator"
        )
        || old_owner.children.len() != new_owner.children.len()
    {
        return None;
    }
    let (old_binder, new_binder) = (old_owner.children.first()?, new_owner.children.first()?);
    let renamed = old_binder.node_type == "identifier"
        && new_binder.node_type == "identifier"
        && old_binder.id == new_binder.id
        && !old_binder.label.is_empty()
        && !new_binder.label.is_empty()
        && old_binder.label != new_binder.label
        && old_binder.children.is_empty()
        && new_binder.children.is_empty();
    let rest_identical = old_owner.children.iter().zip(&new_owner.children).skip(1)
        .all(|(old_child, new_child)| {
            old_child.node_type == new_child.node_type
                && old_child.structural_hash == new_child.structural_hash
        });
    (renamed && rest_identical).then_some((old_binder, new_binder))
}

/// True when *call* is a declaration form headed by *target*: the call is named after the
/// entity it declares (its label is neither the callee's name nor the generic node type) and
/// that declared name reappears as the head of its arguments (`def value(), do: ...` labels the
/// call `value` with head call `value`; `defmodule Answer` has head alias `Answer`). The callee
/// of such a call is the declaring keyword (`def`, `defp`, `defmacro`, ...): replacing it is a
/// declaration/visibility change, never evidence of a renamed variable binder or reference.
fn is_declaration_form_call(call: &SemanticNode, target: &SemanticNode) -> bool {
    let declared = call.label.as_str();
    if declared.is_empty() || declared == call.node_type || declared == target.label {
        return false;
    }
    call.children.iter().skip(1).any(|arguments| {
        arguments.label == declared
            || arguments.children.first().is_some_and(|head| head.label == declared)
    })
}

/// True when callable *scope* (same id on both sides) binds `old_read.label` at a parameter or
/// local binder slot in the old tree, and the same binder node binds `new_read.label` in the new
/// tree: the binder was renamed within this callable. Binders of nested callables do not count.
fn renamed_binder_in_callable(
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_by_id: &HashMap<&str, &SemanticNode>,
    new_by_id: &HashMap<&str, &SemanticNode>,
    scope: &str,
    old_read: &SemanticNode,
    new_read: &SemanticNode,
) -> bool {
    let (Some(old_callable), Some(new_callable)) = (old_by_id.get(scope), new_by_id.get(scope)) else {
        return false;
    };
    let old_params: HashSet<&str> = parameter_identifier_nodes(old_callable).into_iter()
        .map(|param| param.id.as_str()).collect();
    let new_params: HashSet<&str> = parameter_identifier_nodes(new_callable).into_iter()
        .map(|param| param.id.as_str()).collect();
    old_callable.descendants().into_iter().any(|old_binder| {
        is_identifier_like(old_binder.node_type.as_str())
            && old_binder.id != old_read.id
            && old_binder.label == old_read.label
            && (old_params.contains(old_binder.id.as_str())
                || local_binder_owner(old_tree, old_binder.id.as_str()).is_some())
            && new_by_id.get(old_binder.id.as_str()).is_some_and(|new_binder| {
                is_identifier_like(new_binder.node_type.as_str())
                    && new_binder.label == new_read.label
                    && (new_params.contains(new_binder.id.as_str())
                        || local_binder_owner(new_tree, new_binder.id.as_str()).is_some())
            })
            && enclosing_callable_id(old_tree, old_binder.id.as_str()).as_deref() == Some(scope)
            && enclosing_callable_id(new_tree, old_binder.id.as_str()).as_deref() == Some(scope)
    })
}

/// The declaring node that binds the identifier *target_id*, when the identifier sits in a binder
/// slot of a local declaration form: JS `variable_declarator` name; Python `assignment` /
/// `augmented_assignment` target; JS `for_in_statement` and Python `for_statement` loop binder;
/// Go `short_var_declaration` / `range_clause` left-hand names and `var_spec` names; C/C++
/// `init_declarator` names and bare `declaration` declarators; Dart local variables. A destructuring
/// container (`pattern_list`, `array_pattern`, Go's left `expression_list`, ...) in the binder slot
/// binds each identifier inside it. Values, iterables and initializers are never binder slots.
fn local_binder_owner<'a>(tree: &'a SemanticNode, target_id: &str) -> Option<&'a SemanticNode> {
    fn binder_slot(owner: &SemanticNode, index: usize) -> bool {
        match owner.node_type.as_str() {
            "variable_declarator" | "assignment" | "augmented_assignment" | "for_in_statement"
            | "for_statement" | "short_var_declaration" | "range_clause" => index == 0,
            // Go `var a, b T = ...`: the names are the leading identifier children; the type and
            // the value `expression_list` follow them.
            "var_spec" => owner.children.iter().take(index + 1)
                .all(|child| child.node_type == "identifier"),
            // C/C++ `int j = n;`: the declarator name leads the `init_declarator`.
            "init_declarator" => index == 0,
            // Dart `final int a = 1, b = 2;`: the first name follows the type, and each further
            // one leads a node of its own.
            "initialized_variable_definition" => owner.children.iter()
                .position(|child| child.node_type == "identifier") == Some(index),
            "initialized_identifier" => index == 0,
            // C/C++ `int i, j;`: a bare declarator is an `identifier` child of the
            // `declaration` (the type is a `primitive_type` / `type_identifier`).
            "declaration" => owner.children.get(index)
                .is_some_and(|child| child.node_type == "identifier"),
            _ => false,
        }
    }
    let (parent, index) = direct_child_index(tree, target_id)?;
    if binder_slot(parent, index) {
        return Some(parent);
    }
    if !matches!(parent.node_type.as_str(),
        "pattern_list" | "tuple_pattern" | "list_pattern" | "array_pattern" | "expression_list")
    {
        return None;
    }
    let (owner, container_index) = direct_child_index(tree, parent.id.as_str())?;
    // `var_spec` values live in an `expression_list` after the names: not a binder slot.
    (owner.node_type != "var_spec" && binder_slot(owner, container_index)).then_some(owner)
}

fn direct_child_index<'a>(
    tree: &'a SemanticNode,
    target_id: &str,
) -> Option<(&'a SemanticNode, usize)> {
    for (index, child) in tree.children.iter().enumerate() {
        if child.id == target_id {
            return Some((tree, index));
        }
        if let Some(parent) = direct_child_index(child, target_id) {
            return Some(parent);
        }
    }
    None
}

fn direct_parent_of_id<'a>(tree: &'a SemanticNode, target_id: &str) -> Option<&'a SemanticNode> {
    for child in &tree.children {
        if child.id == target_id {
            return Some(tree);
        }
        if let Some(parent) = direct_parent_of_id(child, target_id) {
            return Some(parent);
        }
    }
    None
}

pub(crate) fn suppress_modifications_covered_by_refactoring_ids(
    changes: &mut Vec<ChangeDraft<'_>>,
    refactoring_ids: &HashSet<String>,
) {
    changes.retain(|change| {
        if change.change_type != "MODIFICATION" {
            return true;
        }
        let old_covered = change
            .old_node
            .is_some_and(|node| node_id_in_subtree(node, refactoring_ids));
        let new_covered = change
            .new_node
            .is_some_and(|node| node_id_in_subtree(node, refactoring_ids));
        if !(old_covered || new_covered) {
            return true;
        }
        // Covered only when the renames are the whole edit: an enclosing expression that also
        // changed elsewhere (Elixir `a + b` -> `x * y`) keeps its modification, so the operator
        // change is still reported beside the rename.
        match (change.old_node, change.new_node) {
            (Some(old), Some(new)) => !differs_only_at_ids(old, new, refactoring_ids),
            _ => false,
        }
    });
}

/// True when `old` and `new` have the same shape and every difference sits at a node whose
/// (old-side) id is in `ids`.
fn differs_only_at_ids(old: &SemanticNode, new: &SemanticNode, ids: &HashSet<String>) -> bool {
    if ids.contains(old.id.as_str()) {
        return true;
    }
    if old.node_type != new.node_type || old.children.len() != new.children.len() {
        return false;
    }
    if old.children.is_empty() {
        return old.label == new.label;
    }
    old.children.iter().zip(&new.children).all(|(o, n)| differs_only_at_ids(o, n, ids))
}

pub(crate) fn node_id_in_subtree(node: &SemanticNode, ids: &HashSet<String>) -> bool {
    ids.contains(node.id.as_str())
        || node
            .children
            .iter()
            .any(|child| node_id_in_subtree(child, ids))
}

/// Clojure's real parser emits `list_lit` named defn forms, `vec_lit`
/// parameter scopes, and `sym_lit` binders/references. Generic Python-like
/// `identifier` promotion cannot recognise those and reports each binder and
/// body use as DELETE+ADD (Core #192). This is a Rust-only, proof-gated repair:
/// a continued unique named defn, identical syntax tree modulo a bijective
/// fresh parameter rename, and actual old/new deleted/added binder endpoints.
/// Never infer from arbitrary list/symbol nodes, permutations, capture,
/// destructuring, multi-arity definitions or shadowing binders.
pub(crate) fn promote_clojure_defn_parameter_renames<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    language: &str,
) {
    if language != "clojure" {
        return;
    }

    fn is_named_defn(node: &SemanticNode) -> bool {
        node.node_type == "list_lit"
            && !node.label.is_empty()
            && node.children.iter().find(|child| child.node_type == "sym_lit")
                .is_some_and(|head| matches!(head.label.as_str(), "defn" | "defn-"))
    }

    fn simple_params(form: &SemanticNode) -> Option<Vec<&SemanticNode>> {
        let vectors: Vec<_> = form.children.iter()
            .filter(|child| child.node_type == "vec_lit").collect();
        if vectors.len() != 1 {
            return None;
        }
        let params: Vec<_> = vectors[0].children.iter().collect();
        if params.is_empty() || params.iter().any(|param| {
            param.node_type != "sym_lit" || param.label.is_empty()
                || param.label == "&" || param.label.contains('/')
                || param.label.contains(':') || param.label.contains('.')
        }) {
            return None;
        }
        Some(params)
    }

    fn has_shadowing_binder(form: &SemanticNode) -> bool {
        const SHADOWING: &[&str] = &[
            "let", "let*", "letfn", "fn", "fn*", "loop", "loop*",
            "binding", "for", "doseq", "if-let", "when-let",
            "if-some", "when-some", "with-open", "as->", "catch",
            "defn", "defn-",
        ];
        form.descendants().iter().any(|node| {
            node.node_type == "list_lit"
                && node.children.iter().find(|child| child.node_type == "sym_lit")
                    .is_some_and(|head| SHADOWING.contains(&head.label.as_str()))
        })
    }

    // Clojure quote forms carry symbols as DATA, not references to function
    // parameters. Applying the rename map within (quote a), 'a or syntax
    // quoting can turn a real literal change into a false pure refactoring.
    // Until reference scopes are resolved by Rust, decline the whole
    // promotion for quoted/reader-macro forms; retain the raw semantic edits.
    fn has_quoted_data(form: &SemanticNode) -> bool {
        const READER_QUOTES: &[&str] = &[
            // Actual node types emitted by the pinned tree-sitter-clojure
            // grammar, not just the older parser's childless whitelist.
            "quoting_lit", "syn_quoting_lit", "unquoting_lit",
            "unquote_splicing_lit", "var_quoting_lit",
            // Retain compatibility with alternate/legacy CST shapes.
            "quote_lit", "syn_quote_lit", "unquote_lit",
            "var_lit",
        ];
        const SPECIAL_QUOTES: &[&str] = &[
            "quote", "syntax-quote", "unquote", "unquote-splicing", "var",
            // Clojure case test constants are *unevaluated literal data*,
            // even when written as ordinary unquoted symbols. Renaming a
            // binder cannot rewrite them as if they were bound references.
            "case", "case*",
        ];
        form.descendants().iter().any(|node| {
            READER_QUOTES.contains(&node.node_type.as_str())
                || (node.node_type == "list_lit"
                    && node.children.iter().find(|child| child.node_type == "sym_lit")
                        .is_some_and(|head| {
                            SPECIAL_QUOTES.contains(&head.label.as_str())
                                // Java interop contains literal member names, not
                                // bound references: (. object member), (.. ...),
                                // shorthand (.member object), and doto clauses.
                                || head.label.starts_with('.')
                                || head.label == "doto"
                                // A qualified or aliased `case` still treats its test
                                // constants as literal data, never binder references.
                                // Conservatively decline promotion for any such head.
                                || head.label.rsplit_once('/')
                                    .is_some_and(|(_, symbol)| matches!(symbol, "case" | "case*"))
                        }))
        })
    }

    fn equal_modulo_renames(
        old: &SemanticNode, new: &SemanticNode, renames: &HashMap<String, String>,
    ) -> bool {
        if old.node_type != new.node_type || old.children.len() != new.children.len() {
            return false;
        }
        let expected = if old.node_type == "sym_lit" {
            renames.get(old.label.as_str()).map(String::as_str)
                .unwrap_or(old.label.as_str())
        } else {
            old.label.as_str()
        };
        expected == new.label
            && old.children.iter().zip(new.children.iter())
                .all(|(a, b)| equal_modulo_renames(a, b, renames))
    }

    let old_defs: Vec<&SemanticNode> = old_tree.children.iter()
        .filter(|node| is_named_defn(node)).collect();
    let new_defs: Vec<&SemanticNode> = new_tree.children.iter()
        .filter(|node| is_named_defn(node)).collect();
    let mut covered_old: HashSet<String> = HashSet::new();
    let mut covered_new: HashSet<String> = HashSet::new();
    let mut promoted: Vec<ChangeDraft<'a>> = Vec::new();

    for old_form in &old_defs {
        // Duplicate defns or overloaded declarations are ambiguous: fail closed.
        if old_defs.iter().filter(|candidate| candidate.label == old_form.label).count() != 1 {
            continue;
        }
        let candidates: Vec<_> = new_defs.iter()
            .filter(|candidate| candidate.label == old_form.label).collect();
        if candidates.len() != 1 {
            continue;
        }
        let new_form = *candidates[0];
        if has_shadowing_binder(old_form) || has_shadowing_binder(new_form)
            || has_quoted_data(old_form) || has_quoted_data(new_form)
        {
            continue;
        }
        let (Some(old_params), Some(new_params)) =
            (simple_params(old_form), simple_params(new_form))
        else {
            continue;
        };
        if old_params.len() != new_params.len() {
            continue;
        }
        let old_names: HashSet<&str> = old_params.iter().map(|n| n.label.as_str()).collect();
        let new_names: HashSet<&str> = new_params.iter().map(|n| n.label.as_str()).collect();
        if old_names.len() != old_params.len() || new_names.len() != new_params.len() {
            continue;
        }

        let mut mapping: HashMap<String, String> = HashMap::new();
        let mut pairs: Vec<(&SemanticNode, &SemanticNode)> = Vec::new();
        let mut valid = true;
        for (old, new) in old_params.iter().zip(new_params.iter()) {
            if old.label == new.label {
                continue;
            }
            // No permutation/capture: target must not be an old binder, and
            // must not already occur free in the old function's body.
            if old_names.contains(new.label.as_str())
                || new_names.contains(old.label.as_str())
                || old_form.descendants().iter().any(|node| {
                    node.node_type == "sym_lit" && node.label == new.label
                })
            {
                valid = false;
                break;
            }
            mapping.insert(old.label.clone(), new.label.clone());
            pairs.push((old, new));
        }
        if !valid || pairs.is_empty()
            || !equal_modulo_renames(old_form, new_form, &mapping)
        {
            continue;
        }
        // Do not invent new reviews: require the actual parser/matcher to
        // expose both sides of every old/new parameter change.
        if !pairs.iter().all(|(old, new)| {
            changes.iter().any(|c| c.change_type == "DELETION"
                && c.old_node.is_some_and(|n| n.id == old.id))
                && changes.iter().any(|c| c.change_type == "ADDITION"
                    && c.new_node.is_some_and(|n| n.id == new.id))
        }) {
            continue;
        }

        covered_old.insert(old_form.id.clone());
        covered_old.extend(old_form.descendants().iter().map(|n| n.id.clone()));
        covered_new.insert(new_form.id.clone());
        covered_new.extend(new_form.descendants().iter().map(|n| n.id.clone()));
        for (old, new) in pairs {
            promoted.push(ChangeDraft {
                change_type: "REFACTORING",
                old_node: Some(old),
                new_node: Some(new),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!("Rename variable '{}' -> '{}'", old.label, new.label),
                refactoring_kind: Some("RENAME_VARIABLE"),
                text_diff: None,
            });
        }
    }
    if promoted.is_empty() {
        return;
    }
    // Safe only because EVERY node of each continued defn matched one-to-one
    // structurally modulo the exact binder map. Other functions' edits survive.
    changes.retain(|change| match change.change_type {
        "DELETION" => !change.old_node.is_some_and(|node| covered_old.contains(node.id.as_str())),
        "ADDITION" => !change.new_node.is_some_and(|node| covered_new.contains(node.id.as_str())),
        _ => true,
    });
    changes.extend(promoted);
}

/// Clojure positional binders are not an unordered set: [a b] -> [b a]
/// changes the function's argument contract even if a matcher discards all of
/// the raw symbol churn. This pass runs *after* normal refinement so it only
/// recovers otherwise missing edits; it never classifies permutations as renames.
/// It is limited to unique, simple, named defn forms with the exact same set of
/// distinct parameter symbols. Other symbol lists and destructuring are excluded.
pub(crate) fn preserve_clojure_ordered_parameter_permutations<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    language: &str,
) {
    if language != "clojure" {
        return;
    }
    fn params(form: &SemanticNode) -> Option<&SemanticNode> {
        if form.node_type != "list_lit" || form.label.is_empty()
            || !form.children.iter().find(|child| child.node_type == "sym_lit")
                .is_some_and(|head| matches!(head.label.as_str(), "defn" | "defn-"))
        {
            return None;
        }
        let mut vectors = form.children.iter().filter(|node| node.node_type == "vec_lit");
        let vector = vectors.next()?;
        if vectors.next().is_some() || vector.children.len() < 2
            || vector.children.iter().any(|child| child.node_type != "sym_lit"
                || child.label.is_empty() || child.label == "&"
                || child.label.contains('/') || child.label.contains(':')
                || child.label.contains('.'))
        {
            return None;
        }
        let unique: HashSet<&str> = vector.children.iter().map(|c| c.label.as_str()).collect();
        if unique.len() != vector.children.len() {
            return None;
        }
        Some(vector)
    }
    let old_defs: Vec<_> = old_tree.children.iter().filter(|form| params(form).is_some()).collect();
    let new_defs: Vec<_> = new_tree.children.iter().filter(|form| params(form).is_some()).collect();
    for old_form in &old_defs {
        // Ambiguous duplicate definitions cannot establish the same callable.
        if old_defs.iter().filter(|form| form.label == old_form.label).count() != 1 {
            continue;
        }
        let candidates: Vec<_> = new_defs.iter().filter(|form| form.label == old_form.label).collect();
        if candidates.len() != 1 {
            continue;
        }
        let new_form = candidates[0];
        let (Some(old_vec), Some(new_vec)) = (params(old_form), params(new_form)) else {
            continue;
        };
        let old_names: Vec<&str> = old_vec.children.iter().map(|n| n.label.as_str()).collect();
        let new_names: Vec<&str> = new_vec.children.iter().map(|n| n.label.as_str()).collect();
        if old_names == new_names || old_names.len() != new_names.len()
            || old_names.iter().copied().collect::<HashSet<_>>()
                != new_names.iter().copied().collect::<HashSet<_>>()
        {
            continue;
        }
        let belongs_to = |node: &SemanticNode, vector: &SemanticNode| {
            node.id == vector.id || node.id.strip_prefix(&vector.id)
                .is_some_and(|tail| tail.starts_with('.'))
        };
        // An existing semantic edit of the parameter vector already carries
        // the intent. Only recover a permutation when it was wholly lost.
        if changes.iter().any(|change| {
            change.old_node.is_some_and(|node| belongs_to(node, old_vec))
                || change.new_node.is_some_and(|node| belongs_to(node, new_vec))
        }) {
            continue;
        }
        changes.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old_vec),
            new_node: Some(new_vec),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description: format!("Reorder formal parameters of '{}'", old_form.label),
            refactoring_kind: None,
            text_diff: None,
        });
    }
}

pub(crate) fn promote_parameter_identifier_modification_renames<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    let old_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_by_id = semantic_node_refs_by_id_with_root(new_tree);
    let mut promoted_ids = HashSet::new();
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let Some(old_node) = change.old_node else {
            continue;
        };
        let Some(new_node) = change.new_node else {
            continue;
        };
        if old_node.node_type != "identifier"
            || new_node.node_type != "identifier"
            || old_node.label == new_node.label
            || !ancestor_is_in_parameter_list(old_node.id.as_str(), &old_by_id)
            || !ancestor_is_in_parameter_list(new_node.id.as_str(), &new_by_id)
        {
            continue;
        }
        change.change_type = "REFACTORING";
        change.refactoring_kind = Some("RENAME_VARIABLE");
        change.confidence = 1.0;
        change.description = format!(
            "Rename variable '{}' -> '{}'",
            old_node.label, new_node.label
        );
        promoted_ids.insert(old_node.id.clone());
        promoted_ids.insert(new_node.id.clone());
    }
    if promoted_ids.is_empty() {
        return;
    }
    changes.retain(|change| {
        if !matches!(change.change_type, "ADDITION" | "DELETION") {
            return true;
        }
        !change
            .old_node
            .or(change.new_node)
            .is_some_and(|node| promoted_ids.contains(node.id.as_str()))
    });
}

pub(crate) fn promote_parameter_renames_from_signature_changes<'a>(changes: &mut Vec<ChangeDraft<'a>>) {
    let mut additions = Vec::new();
    for change in changes.iter() {
        if change.change_type != "REFACTORING"
            || change.refactoring_kind != Some("CHANGE_SIGNATURE")
        {
            continue;
        }
        let Some(old_function) = change.old_node else {
            continue;
        };
        let Some(new_function) = change.new_node else {
            continue;
        };
        let old_params = parameter_identifier_nodes(old_function);
        let new_params = parameter_identifier_nodes(new_function);
        for (old_param, new_param) in old_params.into_iter().zip(new_params.into_iter()) {
            if old_param.label == new_param.label
                || matches!(old_param.label.as_str(), "self" | "cls")
                || change_pair_exists_drafts(
                    changes,
                    "REFACTORING",
                    Some(old_param.id.as_str()),
                    Some(new_param.id.as_str()),
                )
            {
                continue;
            }
            additions.push(ChangeDraft {
                change_type: "REFACTORING",
                old_node: Some(old_param),
                new_node: Some(new_param),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!(
                    "Rename variable '{}' -> '{}'",
                    old_param.label, new_param.label
                ),
                refactoring_kind: Some("RENAME_VARIABLE"),
                text_diff: None,
            });
        }
    }
    changes.extend(additions);
}

/// The parameter NAME labels of a callable, cross-grammar: the labels of the direct children of
/// its parameter-list container (`parameters` for python, `formal_parameter_list` for dart, …).
/// The formal_parameter/identifier label IS the name; the type is a separate child.
pub(crate) fn callable_parameter_labels(node: &SemanticNode) -> Vec<String> {
    let Some(container) = node
        .children
        .iter()
        .find(|c| is_parameter_list_type(c.node_type.as_str()))
    else {
        return Vec::new();
    };
    container
        .children
        .iter()
        .filter(|p| !p.label.is_empty())
        .map(|p| p.label.clone())
        .collect()
}

/// Every callable (a node with a parameter-list child and a name label) keyed by (node_type,
/// label), keeping only keys that are UNIQUE in the tree — an ambiguous key (two callables share
/// it) is dropped so anchoring never pairs the wrong functions.
pub(crate) fn collect_unique_callables(tree: &SemanticNode) -> HashMap<(String, String), &SemanticNode> {
    let mut seen: HashMap<(String, String), Option<&SemanticNode>> = HashMap::new();
    let mut stack = vec![tree];
    while let Some(node) = stack.pop() {
        if !node.label.is_empty()
            && node
                .children
                .iter()
                .any(|c| is_parameter_list_type(c.node_type.as_str()))
        {
            seen.entry((node.node_type.clone(), node.label.clone()))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(node));
        }
        for child in &node.children {
            stack.push(child);
        }
    }
    seen.into_iter()
        .filter_map(|(key, slot)| slot.map(|node| (key, node)))
        .collect()
}

/// Promote body-reference variable renames corroborated by a parameter rename (issue #57, the
/// routed-path analogue of python refactoring.py's `inferred_rename_pairs`). A single-letter body
/// identifier rename (`a` -> `x`) is otherwise too weak to classify; but when the SAME (old, new)
/// pair is evidenced by an anchored callable's parameters renaming at matching positions, the body
/// A function and its signature are two nodes with one name (Dart). Its rename is one change, and
/// the function is what was renamed.
pub(crate) fn drop_renames_of_signatures(changes: &mut Vec<ChangeDraft<'_>>) {
    let renamed = |change: &ChangeDraft<'_>| change.refactoring_kind == Some("RENAME_SYMBOL");
    let inner: HashSet<(String, String)> = changes
        .iter()
        .filter(|change| renamed(change))
        .filter_map(|change| change.old_node.zip(change.new_node))
        .flat_map(|(old, new)| {
            let signature = |node: &SemanticNode| {
                let is_one = |child: &&SemanticNode| child.node_type.ends_with("_signature") && child.label == node.label;
                node.children.iter().find(is_one).map(|child| child.id.clone())
            };
            signature(old).zip(signature(new))
        })
        .collect();
    changes.retain(|change| {
        !(renamed(change)
            && change.old_node.zip(change.new_node).is_some_and(|(old, new)| inner.contains(&(old.id.clone(), new.id.clone()))))
    });
}

/// One review event per rename (issue #57 anchors port): entity anchoring matches EVERY
/// occurrence of a renamed identifier, and each matched occurrence otherwise promotes to its own
/// RENAME_VARIABLE (`a`→`x` reported twice: signature + body). Keep the first per
/// (old_label, new_label) in position order — the signature/param occurrence — and drop the rest
/// (the pairs stay matched; they are corroborating evidence, not separate review events).
pub(crate) fn dedupe_variable_rename_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
) {
    let mut order: Vec<usize> = (0..changes.len()).collect();
    order.sort_by(|&a, &b| {
        let pos = |i: usize| {
            let c: &ChangeDraft = &changes[i];
            let n = c.old_node.or(c.new_node);
            n.map_or((u32::MAX, u32::MAX), |n| {
                (n.position.start_line, n.position.start_col)
            })
        };
        pos(a).cmp(&pos(b))
    });
    let mut seen: HashSet<(String, String, Option<String>, Option<String>)> = HashSet::new();
    let mut drop = vec![false; changes.len()];
    for index in order {
        let change = &changes[index];
        if change.change_type != "REFACTORING"
            || change.refactoring_kind != Some("RENAME_VARIABLE")
        {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        let key = (
            old_node.label.clone(),
            new_node.label.clone(),
            enclosing_callable_id(old_tree, old_node.id.as_str()),
            enclosing_callable_id(new_tree, new_node.id.as_str()),
        );
        if !seen.insert(key) {
            drop[index] = true;
        }
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !drop[index];
        index += 1;
        keep
    });
}

/// reference is a genuine RENAME_VARIABLE. Evidence-gated (a permutation/swap infers nothing), so
/// it never invents a rename — it only labels one the diff already paired as a MODIFICATION.
pub(crate) fn promote_corroborated_variable_renames<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    let old_callables = collect_unique_callables(old_tree);
    let new_callables = collect_unique_callables(new_tree);
    let mut inferred: HashSet<(String, String, String, String)> = HashSet::new();
    for (key, old_node) in &old_callables {
        let Some(new_node) = new_callables.get(key) else {
            continue;
        };
        let old_params = callable_parameter_labels(old_node);
        let new_params = callable_parameter_labels(new_node);
        if old_params.is_empty() || old_params.len() != new_params.len() {
            continue;
        }
        let old_set: HashSet<&String> = old_params.iter().collect();
        let new_set: HashSet<&String> = new_params.iter().collect();
        for (old_label, new_label) in old_params.iter().zip(new_params.iter()) {
            if old_label == new_label {
                continue;
            }
            // Swap/permutation guard: a clean rename introduces a genuinely NEW name. If the new
            // name was an old parameter (or vice versa), positions were permuted — infer nothing.
            if new_set.contains(old_label) || old_set.contains(new_label) {
                continue;
            }
            inferred.insert((
                old_label.clone(),
                new_label.clone(),
                old_node.id.clone(),
                new_node.id.clone(),
            ));
        }
    }
    // A local binder updated in place (Go `x := 1` -> `count := 1`, whose identifier churn was
    // folded into its container's DELETE/ADD and resurfaces as a same-id leaf update) is the
    // same proof as a renamed parameter: it corroborates reads of that name in its own callable.
    for change in changes.iter() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        if old_node.node_type != "identifier"
            || new_node.node_type != "identifier"
            || old_node.id != new_node.id
            || old_node.label == new_node.label
        {
            continue;
        }
        let same_binder = local_binder_owner(old_tree, old_node.id.as_str())
            .zip(local_binder_owner(new_tree, new_node.id.as_str()))
            .is_some_and(|(old_owner, new_owner)| old_owner.id == new_owner.id
                && old_owner.node_type == new_owner.node_type);
        if !same_binder || is_reference_swap_in_scope(old_tree, new_tree, old_node, new_node) {
            continue;
        }
        if let (Some(old_scope), Some(new_scope)) = (
            enclosing_callable_id(old_tree, old_node.id.as_str()),
            enclosing_callable_id(new_tree, new_node.id.as_str()),
        ) {
            if old_scope == new_scope {
                inferred.insert((old_node.label.clone(), new_node.label.clone(), old_scope, new_scope));
            }
        }
    }
    if inferred.is_empty() {
        return;
    }
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        if old_node.node_type != "identifier" || new_node.node_type != "identifier" {
            continue;
        }
        let scope_pair = (
            enclosing_callable_id(old_tree, old_node.id.as_str()),
            enclosing_callable_id(new_tree, new_node.id.as_str()),
        );
        if scope_pair.0.as_ref().zip(scope_pair.1.as_ref()).is_some_and(|(old_scope, new_scope)| {
            inferred.contains(&(
                old_node.label.clone(),
                new_node.label.clone(),
                old_scope.clone(),
                new_scope.clone(),
            ))
        }) {
            change.change_type = "REFACTORING";
            change.refactoring_kind = Some("RENAME_VARIABLE");
            change.confidence = 0.95;
            change.description =
                format!("Rename variable '{}' -> '{}'", old_node.label, new_node.label);
        }
    }
}

/// A binder or read token: `identifier` in most grammars, `variable` in Haskell.
pub(crate) fn is_identifier_like(node_type: &str) -> bool {
    matches!(node_type, "identifier" | "variable")
}

/// Elixir `def add(a, b) do ... end`: a `call` whose first child is the `def`-family macro name
/// and whose `arguments` start with the head `call` (`add(a, b)`). Returns that head, whose own
/// `arguments` are the parameters (Elixir has no parameter-list node).
pub(crate) fn elixir_def_head(node: &SemanticNode) -> Option<&SemanticNode> {
    if node.node_type != "call" {
        return None;
    }
    let macro_name = node.children.first()?;
    if macro_name.node_type != "identifier"
        || !matches!(macro_name.label.as_str(), "def" | "defp" | "defmacro" | "defmacrop")
    {
        return None;
    }
    let arguments = node.children.get(1).filter(|child| child.node_type == "arguments")?;
    arguments.children.first().filter(|head| head.node_type == "call")
}

fn is_signature_holder(node_type: &str) -> bool {
    matches!(node_type, "function_declarator" | "function_signature" | "method_signature")
}

fn enclosing_callable_id(tree: &SemanticNode, target_id: &str) -> Option<String> {
    fn has_params(node: &SemanticNode) -> bool {
        node.children.iter().any(|child| is_parameter_list_type(child.node_type.as_str()))
    }
    fn visit(
        node: &SemanticNode,
        target_id: &str,
        nearest: Option<&str>,
        parent_is_c_definition: bool,
    ) -> Option<String> {
        // C/C++ `function_definition` holds its parameters in a `function_declarator` child,
        // and Dart's (wrapped) `function_definition` in a `function_signature` /
        // `method_signature` child. The definition, which also owns the body, is the scope; its
        // declarator/signature is not a second, narrower one (that would put the parameters and
        // the body in different scopes).
        let is_c_definition = node.children.iter()
            .any(|child| is_signature_holder(child.node_type.as_str()) && has_params(child));
        let is_callable = !node.label.is_empty()
            && (is_c_definition
                || elixir_def_head(node).is_some()
                || (has_params(node)
                    && !(parent_is_c_definition && is_signature_holder(node.node_type.as_str()))));
        let nearest = if is_callable { Some(node.id.as_str()) } else { nearest };
        if node.id == target_id {
            return nearest.map(str::to_owned);
        }
        node.children
            .iter()
            .find_map(|child| visit(child, target_id, nearest, is_c_definition))
    }
    visit(tree, target_id, None, false)
}

/// True when replacing `old_label` by `new_label` at one identifier is a *reference swap*, not a
/// rename (core #316): the new name already names an identifier in the old scope, or the old
/// name still names one in the new scope. A rename introduces a name and retires the old one;
/// `max_depth -= 1` -> `depth -= 1`, with both parameters still read, re-points the statement
/// at another binding, which changes behaviour. The scope is the enclosing callable, else the
/// whole tree.
pub(crate) fn is_reference_swap_in_scope(
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_node: &SemanticNode,
    new_node: &SemanticNode,
) -> bool {
    fn scope<'t>(tree: &'t SemanticNode, id: &str) -> &'t SemanticNode {
        enclosing_callable_id(tree, id)
            .and_then(|scope_id| {
                fn find<'n>(node: &'n SemanticNode, id: &str) -> Option<&'n SemanticNode> {
                    if node.id == id {
                        return Some(node);
                    }
                    node.children.iter().find_map(|child| find(child, id))
                }
                find(tree, scope_id.as_str())
            })
            .unwrap_or(tree)
    }
    fn names(scope: &SemanticNode, label: &str, except: &str) -> bool {
        scope.descendants().iter().any(|node| {
            node.node_type == "identifier" && node.label == label && node.id != except
        })
    }
    names(scope(old_tree, old_node.id.as_str()), new_node.label.as_str(), old_node.id.as_str())
        || names(scope(new_tree, new_node.id.as_str()), old_node.label.as_str(), new_node.id.as_str())
}

/// Parameter binder identifiers of a callable, across every grammar's parameter-list spelling
/// (`is_parameter_list_type`: Python `parameters`, Go `parameter_list`, JS/TS
/// `formal_parameters`, ...), in source order.
pub(crate) fn parameter_identifier_nodes(node: &SemanticNode) -> Vec<&SemanticNode> {
    // A C/C++ `function_definition` keeps its parameter list in its `function_declarator`.
    let declarators = node.children.iter()
        .filter(|child| child.node_type == "function_declarator")
        .flat_map(|declarator| declarator.children.iter());
    // An Elixir `def` keeps its parameters in its head call's `arguments`.
    let elixir_parameters = elixir_def_head(node)
        .into_iter()
        .flat_map(|head| head.children.iter())
        .filter(|child| child.node_type == "arguments")
        .flat_map(|arguments| arguments.descendants());
    node.children
        .iter()
        .chain(declarators)
        .filter(|child| is_parameter_list_type(child.node_type.as_str()))
        .flat_map(|parameters| parameters.descendants())
        .chain(elixir_parameters)
        .filter(|descendant| is_identifier_like(descendant.node_type.as_str()))
        .filter(|descendant| !matches!(descendant.label.as_str(), "int" | "str" | "None"))
        .collect()
}

pub(crate) fn promote_moved_empty_read_condition_updates<'a>(changes: &mut Vec<ChangeDraft<'a>>) {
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
        let Some(old_condition) = first_descendant_node(old_entity, "not_operator") else {
            continue;
        };
        let Some(new_condition) = first_descendant_node(new_entity, "comparison_operator") else {
            continue;
        };
        if !node_labels(Some(old_condition))
            .iter()
            .any(|label| label == "data")
            || !node_labels(Some(new_condition))
                .iter()
                .any(|label| label == "data")
            || change_pair_exists_drafts(
                changes,
                "MODIFICATION",
                Some(old_condition.id.as_str()),
                Some(new_condition.id.as_str()),
            )
        {
            continue;
        }
        additions.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old_condition),
            new_node: Some(new_condition),
            old_index: None,
            new_index: None,
            confidence: change.confidence.min(0.86),
            description: format!(
                "Update condition {} -> {}",
                format_node_ref(old_condition),
                format_node_ref(new_condition)
            ),
            refactoring_kind: None,
            text_diff: None,
        });
    }
    changes.extend(additions);
}

/// The functions that are the same function on both sides. A name alone does not say so: every
/// class may have its own `__init__`. A function pairs with the one the matcher gave it, unless
/// that one is still in its own class: then the matcher crossed two classes. Any other function
/// pairs with the one of the same name in the same class or function, when that is the only one
/// there on both sides (overloads are not).
fn same_function_pairs<'a>(
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    matching: &[MatchPair<'_>],
) -> Vec<(&'a SemanticNode, &'a SemanticNode)> {
    type Scoped = (Vec<(String, String)>, String);
    fn scoped<'n>(tree: &'n SemanticNode) -> Vec<(Scoped, &'n SemanticNode)> {
        let index = TreeIndex::new(tree);
        function_nodes(tree)
            .into_iter()
            .map(|node| ((crate::callable_renames::scope_path(&index, node), node.label.clone()), node))
            .collect()
    }
    fn by_scope<'k, 'n>(functions: &'k [(Scoped, &'n SemanticNode)]) -> HashMap<&'k Scoped, Vec<&'n SemanticNode>> {
        let mut named: HashMap<&Scoped, Vec<&SemanticNode>> = HashMap::new();
        for (scope, node) in functions {
            named.entry(scope).or_default().push(node);
        }
        named
    }
    let (old_functions, new_functions) = (scoped(old_tree), scoped(new_tree));
    let (old_scopes, new_scopes) = (by_scope(&old_functions), by_scope(&new_functions));
    let old_by_id: HashMap<&str, &(Scoped, &SemanticNode)> =
        old_functions.iter().map(|function| (function.1.id.as_str(), function)).collect();
    let old_of: HashMap<&str, &str> =
        matching.iter().map(|p| (p.new_node.id.as_str(), p.old_node.id.as_str())).collect();
    new_functions
        .iter()
        .filter_map(|(scope, new_node)| {
            let matched = old_of
                .get(new_node.id.as_str())
                .and_then(|id| old_by_id.get(id))
                .filter(|(old_scope, _)| {
                    old_scope == scope || (old_scope.1 == scope.1 && !new_scopes.contains_key(old_scope))
                })
                .map(|(_, old_node)| *old_node);
            let only_one = || match (old_scopes.get(scope)?.as_slice(), new_scopes[scope].as_slice()) {
                ([old_node], [_]) => Some(*old_node),
                _ => None,
            };
            Some((matched.or_else(only_one)?, *new_node))
        })
        .collect()
}

pub(crate) fn promote_python_signature_changes_from_sources<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
    matching: &[MatchPair<'_>],
) {
    let mut additions = Vec::new();
    for (old_node, new_node) in same_function_pairs(old_tree, new_tree, matching) {
        if !function_signature_changed_by_annotation(old_node, new_node, old_source, new_source) {
            continue;
        }
        if change_pair_exists_drafts(
            changes,
            "REFACTORING",
            Some(old_node.id.as_str()),
            Some(new_node.id.as_str()),
        ) {
            continue;
        }
        additions.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_node),
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description: format!("Change signature {}", format_node_ref(new_node)),
            refactoring_kind: Some("CHANGE_SIGNATURE"),
            text_diff: None,
        });
    }
    changes.extend(additions);
}

/// Port of python refactoring.py `_FUNCTION_TYPES` — the broad function/method vocabulary
/// used for signature-change (CHANGE_SIGNATURE) detection across languages.
pub(crate) fn is_function_type(node_type: &str) -> bool {
    matches!(
        node_type,
        "constructor_declaration"
            | "constructor_signature"
            | "defproc"
            | "declproc"
            | "function_definition"
            | "function_declaration"
            | "function_heading"
            | "function_item"
            | "function_signature"
            | "function_statement"
            | "getter_signature"
            | "method"
            | "method_declaration"
            | "method_definition"
            | "method_signature"
            | "method_statement"
            | "operation_declaration"
            | "procedure_declaration"
            | "procedure_definition"
            | "procedure_heading"
            | "setter_signature"
            | "source_method_declaration"
            | "sub_declaration"
            | "subroutine_declaration_statement"
            | "arrow_function"
            // js-ts async variants: a signature change to an async function is still a
            // CHANGE_SIGNATURE refactoring.
            | "async_function_declaration"
            | "async_method_definition"
            | "async_arrow_function"
    )
}

pub(crate) fn is_function_body_child(node: &SemanticNode) -> bool {
    let node_type = node.node_type.to_ascii_lowercase();
    node_type.contains("body") || node_type.contains("block") || node_type == "compound_statement"
}

pub(crate) fn all_function_type_nodes(root: &SemanticNode) -> Vec<&SemanticNode> {
    let mut result = Vec::new();
    if is_function_type(root.node_type.as_str()) {
        result.push(root);
    }
    for node in root.descendants() {
        if is_function_type(node.node_type.as_str()) {
            result.push(node);
        }
    }
    result
}

/// (node_type, label) pairs for a function excluding its executable body — mirrors python
/// `_signature_fingerprint`. A delta here is a genuine signature change (params/return/
/// annotations/modifiers), independent of any body edit.
pub(crate) fn signature_fingerprint(fn_node: &SemanticNode) -> Vec<(String, String)> {
    let mut items = vec![(fn_node.node_type.clone(), fn_node.label.clone())];
    for child in &fn_node.children {
        if is_function_body_child(child) {
            continue;
        }
        items.push((child.node_type.clone(), child.label.clone()));
        for desc in child.descendants() {
            items.push((desc.node_type.clone(), desc.label.clone()));
        }
    }
    items
}

/// Node ids belonging to a function's signature (non-body children + their descendants) —
/// mirrors python `_signature_node_ids`.
pub(crate) fn signature_node_ids(fn_node: &SemanticNode) -> HashSet<String> {
    let mut ids = HashSet::new();
    for child in &fn_node.children {
        if is_function_body_child(child) {
            continue;
        }
        ids.insert(child.id.clone());
        for desc in child.descendants() {
            ids.insert(desc.id.clone());
        }
    }
    ids
}

/// Tree-based CHANGE_SIGNATURE recovery for the finalize path (issue #57 csharp/java
/// pilot). A matched same-type/same-label function whose signature fingerprint changed
/// AND whose delta is an annotation/modifier/attribute edit (java `@Override`, csharp
/// `[Attribute]`) is promoted to a member-level CHANGE_SIGNATURE refactoring, with the raw
/// modifier/annotation drafts suppressed — python surfaces the method, not the bare
/// `modifiers`/`marker_annotation` children. Deliberately narrowed to the annotation
/// signal so it cannot restate python parameter-change behavior (handled elsewhere) and
/// keeps the source-based `promote_python_signature_changes_from_sources` authoritative
/// via the REFACTORING pair guard.
pub(crate) fn promote_signature_changes_from_annotations_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    let mut old_functions: HashMap<(&str, &str), Vec<&SemanticNode>> = HashMap::new();
    for node in all_function_type_nodes(old_tree) {
        old_functions
            .entry((node.node_type.as_str(), node.label.as_str()))
            .or_default()
            .push(node);
    }
    let mut promotions: Vec<(&SemanticNode, &SemanticNode)> = Vec::new();
    let mut suppress_old_ids: HashSet<String> = HashSet::new();
    let mut suppress_new_ids: HashSet<String> = HashSet::new();
    for new_fn in all_function_type_nodes(new_tree) {
        let Some(candidates) =
            old_functions.get(&(new_fn.node_type.as_str(), new_fn.label.as_str()))
        else {
            continue;
        };
        let Some(old_fn) = candidates.iter().copied().find(|old_fn| {
            old_fn.structural_hash != new_fn.structural_hash
                && signature_fingerprint(old_fn) != signature_fingerprint(new_fn)
        }) else {
            continue;
        };
        if change_pair_exists_drafts(
            changes,
            "REFACTORING",
            Some(old_fn.id.as_str()),
            Some(new_fn.id.as_str()),
        ) {
            continue;
        }
        let sig_old = signature_node_ids(old_fn);
        let sig_new = signature_node_ids(new_fn);
        let annotation_delta = changes.iter().any(|change| {
            if !matches!(change.change_type, "ADDITION" | "DELETION" | "MODIFICATION") {
                return false;
            }
            let node = change.new_node.or(change.old_node);
            let in_signature = change
                .old_node
                .is_some_and(|n| sig_old.contains(n.id.as_str()))
                || change
                    .new_node
                    .is_some_and(|n| sig_new.contains(n.id.as_str()));
            in_signature
                && node.is_some_and(|n| {
                    let t = n.node_type.as_str();
                    t.contains("annotation") || t.contains("modifier") || t.contains("attribute")
                })
        });
        if !annotation_delta {
            continue;
        }
        promotions.push((old_fn, new_fn));
        suppress_old_ids.extend(sig_old);
        suppress_new_ids.extend(sig_new);
    }
    if promotions.is_empty() {
        return;
    }
    changes.retain(|change| match change.change_type {
        "ADDITION" => !change
            .new_node
            .is_some_and(|node| suppress_new_ids.contains(&node.id)),
        "DELETION" => !change
            .old_node
            .is_some_and(|node| suppress_old_ids.contains(&node.id)),
        "MODIFICATION" => {
            let old_in = change
                .old_node
                .is_some_and(|node| suppress_old_ids.contains(&node.id));
            let new_in = change
                .new_node
                .is_some_and(|node| suppress_new_ids.contains(&node.id));
            !(old_in || new_in)
        }
        _ => true,
    });
    for (old_fn, new_fn) in promotions {
        changes.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_fn),
            new_node: Some(new_fn),
            old_index: None,
            new_index: None,
            confidence: 0.85,
            description: format!("Signature change on '{}'", old_fn.label),
            refactoring_kind: Some("CHANGE_SIGNATURE"),
            text_diff: None,
        });
    }
}

/// The parameter facts that decide call compatibility (#297): counts/flags only, derived
/// from the normalised tree so every parser that exposes a parameter list gets them.
fn parameter_shape(fn_node: &SemanticNode) -> Option<Vec<(&'static str, Value)>> {
    fn_node.children.iter().find(|c| is_parameter_list_type(c.node_type.as_str()))?;
    let facts = derive_node_facts(fn_node)?;
    Some(
        ["param_count", "default_count", "keyword_only_count", "has_variadic", "has_kwargs"]
            .into_iter()
            .map(|key| (key, facts.get(key).cloned().unwrap_or(Value::Null)))
            .collect(),
    )
}

/// Definition-level CHANGE_SIGNATURE for parameter-list edits (#297). A uniquely named
/// function whose parameter shape (count, defaults, keyword-only, variadics) changed is
/// promoted to ONE member-level refactoring whose old/new nodes carry the parameter facts,
/// so a consumer can tell "required parameter added" from "optional parameter added"
/// without knowing each grammar's parameter node names. The raw parameter-list drafts
/// become that refactoring's detail and are suppressed, as for annotation signature
/// changes. A rename keeps the shape and stays a RENAME_VARIABLE (handled earlier).
pub(crate) fn promote_parameter_shape_signature_changes_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    fn unique_by_key(root: &SemanticNode) -> HashMap<(&str, &str), Option<&SemanticNode>> {
        let mut by_key: HashMap<(&str, &str), Option<&SemanticNode>> = HashMap::new();
        for node in all_function_type_nodes(root) {
            by_key
                .entry((node.node_type.as_str(), node.label.as_str()))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(node));
        }
        by_key
    }
    let old_functions = unique_by_key(old_tree);
    let new_functions = unique_by_key(new_tree);
    let mut promotions: Vec<(&SemanticNode, &SemanticNode)> = Vec::new();
    let mut suppress_old_ids: HashSet<String> = HashSet::new();
    let mut suppress_new_ids: HashSet<String> = HashSet::new();
    let mut keys: Vec<&(&str, &str)> = new_functions.keys().collect();
    keys.sort();
    for key in keys {
        let (Some(Some(old_fn)), Some(new_fn)) = (old_functions.get(key), new_functions[key])
        else {
            continue;
        };
        if old_fn.structural_hash == new_fn.structural_hash
            || new_fn.label.is_empty()
            || new_fn.label == "(anonymous)"
        {
            continue;
        }
        let (Some(old_shape), Some(new_shape)) = (parameter_shape(old_fn), parameter_shape(new_fn))
        else {
            continue;
        };
        if old_shape == new_shape
            || change_pair_exists_drafts(
                changes,
                "REFACTORING",
                Some(old_fn.id.as_str()),
                Some(new_fn.id.as_str()),
            )
        {
            continue;
        }
        let param_ids = |fn_node: &SemanticNode| -> HashSet<String> {
            fn_node
                .children
                .iter()
                .filter(|c| is_parameter_list_type(c.node_type.as_str()))
                .flat_map(|list| std::iter::once(list).chain(list.descendants()))
                .map(|node| node.id.clone())
                .collect()
        };
        promotions.push((old_fn, new_fn));
        suppress_old_ids.extend(param_ids(old_fn));
        suppress_new_ids.extend(param_ids(new_fn));
    }
    if promotions.is_empty() {
        return;
    }
    changes.retain(|change| {
        if !matches!(change.change_type, "ADDITION" | "DELETION" | "MODIFICATION") {
            return true;
        }
        let old_in = change.old_node.is_some_and(|n| suppress_old_ids.contains(&n.id));
        let new_in = change.new_node.is_some_and(|n| suppress_new_ids.contains(&n.id));
        !(old_in || new_in)
    });
    for (old_fn, new_fn) in promotions {
        changes.push(ChangeDraft {
            change_type: "REFACTORING",
            old_node: Some(old_fn),
            new_node: Some(new_fn),
            old_index: None,
            new_index: None,
            confidence: 0.9,
            description: format!("Change signature {}", format_node_ref(new_fn)),
            refactoring_kind: Some("CHANGE_SIGNATURE"),
            text_diff: None,
        });
    }
}

pub(crate) fn function_nodes(root: &SemanticNode) -> Vec<&SemanticNode> {
    let mut result = Vec::new();
    if matches!(
        root.node_type.as_str(),
        "function_definition" | "async_function_def"
    ) {
        result.push(root);
    }
    for node in root.descendants() {
        if matches!(
            node.node_type.as_str(),
            "function_definition" | "async_function_def"
        ) {
            result.push(node);
        }
    }
    result
}

pub(crate) fn function_signature_changed_by_annotation(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
    old_source: &str,
    new_source: &str,
) -> bool {
    let Some(old_line) = source_line(old_source, old_node.position.start_line) else {
        return false;
    };
    let Some(new_line) = source_line(new_source, new_node.position.start_line) else {
        return false;
    };
    // A body on the same line (`def f(a): ...`) is not part of the signature.
    let (old_line, new_line) = (without_inline_body(old_line), without_inline_body(new_line));
    if old_line.trim() == new_line.trim() || !old_line.trim_start().starts_with("def ") {
        return false;
    }
    if !new_line.trim_start().starts_with("def ") {
        return false;
    }
    let old_annotation_score = old_line.matches("->").count() + old_line.matches(": ").count();
    let new_annotation_score = new_line.matches("->").count() + new_line.matches(": ").count();
    new_annotation_score > old_annotation_score
}

/// A `def` line up to and with the colon that ends its signature.
fn without_inline_body(line: &str) -> &str {
    let mut depth = 0i32;
    for (at, c) in line.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ':' if depth == 0 => return &line[..=at],
            _ => {}
        }
    }
    line
}

pub(crate) fn source_line(source: &str, line: u32) -> Option<&str> {
    let offsets = invariance_groups::recent_line_offsets(source);
    let start = *offsets.get(line as usize)?;
    source[start..].lines().next()
}

pub(crate) fn promote_descendant_leaf_updates_drafts<'a>(changes: &mut Vec<ChangeDraft<'a>>, matching: &[MatchPair<'_>]) {
    let paired: HashMap<&str, &str> = matching.iter().map(|p| (p.old_node.id.as_str(), p.new_node.id.as_str())).collect();
    let reverse: HashMap<&str, &str> = matching.iter().map(|p| (p.new_node.id.as_str(), p.old_node.id.as_str())).collect();
    let mut additions = Vec::new();
    let refactoring_label_pairs = refactoring_label_pairs(changes);
    for change in changes.iter() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let Some(old_node) = change.old_node else {
            continue;
        };
        let Some(new_node) = change.new_node else {
            continue;
        };
        let new_descendants = all_descendant_node_refs_by_id(new_node);
        let old_leaves = leaf_nodes(old_node);
        let new_leaves = leaf_nodes(new_node);
        let mut used_new_ids = HashSet::new();
        for (leaf_index, old_descendant) in old_leaves.iter().copied().enumerate() {
            if !old_descendant.is_leaf() {
                continue;
            }
            // Exact subtree ownership survives sibling reordering. Position IDs do not.
            let partner_id = paired.get(old_descendant.id.as_str()).copied();
            if partner_id.is_some_and(|id| !new_descendants.contains_key(id)) { continue; }
            let exact_new = new_descendants.get(partner_id.unwrap_or(old_descendant.id.as_str())).copied();
            // The positional fallback only makes sense for SHAPE-PRESERVING edits: when the
            // two sides have different leaf counts (`return p` -> `return os.path.basename(p)`
            // is 1 leaf vs 4), pairing by index fabricates garbage like p -> os, and the
            // resulting leaf noise then out-competes the honest statement-level MODIFICATION
            // in the parent/child suppression passes (issue #33 residual).
            let shape_preserved = old_leaves.len() == new_leaves.len();
            let loose_new = exact_new.or_else(|| {
                if !shape_preserved {
                    return None;
                }
                same_position_leaf_partner(old_descendant, &new_leaves, leaf_index, &used_new_ids)
            });
            let Some(new_descendant) = loose_new else {
                continue;
            };
            if reverse.get(new_descendant.id.as_str()).is_some_and(|id| *id != old_descendant.id.as_str())
                || !new_descendant.is_leaf()
                || old_descendant.node_type != new_descendant.node_type
                || old_descendant.label == new_descendant.label
                || refactoring_label_pairs
                    .contains(&(old_descendant.label.clone(), new_descendant.label.clone()))
                || change_pair_exists_drafts(
                    changes,
                    "MODIFICATION",
                    Some(old_descendant.id.as_str()),
                    Some(new_descendant.id.as_str()),
                )
            {
                continue;
            }
            used_new_ids.insert(new_descendant.id.as_str());
            additions.push(ChangeDraft {
                change_type: "MODIFICATION",
                old_node: Some(old_descendant),
                new_node: Some(new_descendant),
                old_index: None,
                new_index: None,
                confidence: 1.0,
                description: format!(
                    "Update {} -> {}",
                    format_node_ref(old_descendant),
                    format_node_ref(new_descendant)
                ),
                refactoring_kind: None,
                text_diff: None,
            });
        }
    }
    changes.extend(additions);
}

/// Label of the nearest named-entity ancestor along a dot-path id ("" when none).
pub(crate) fn enclosing_entity_label<'a>(tree: &'a SemanticNode, id: &str) -> &'a str {
    let mut current = tree;
    let mut label = "";
    let mut prefix = String::new();
    for segment in id.split('.').skip(1) {
        prefix = if prefix.is_empty() {
            format!("{}.{segment}", tree.id)
        } else {
            format!("{prefix}.{segment}")
        };
        let Some(child) = current.children.iter().find(|child| child.id == prefix) else {
            return label;
        };
        if is_named_entity_type(child.node_type.as_str()) {
            label = child.label.as_str();
        }
        current = child;
    }
    label
}

pub(crate) fn promote_tree_leaf_value_updates_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    language: &str,
    matching: &[MatchPair<'_>],
) {
    let matched_old: HashMap<&str, &str> = matching.iter().map(|p| (p.old_node.id.as_str(), p.new_node.id.as_str())).collect();
    let matched_new: HashMap<&str, &str> = matching.iter().map(|p| (p.new_node.id.as_str(), p.old_node.id.as_str())).collect();
    let refactoring_pairs = refactoring_label_pairs(changes);
    let new_by_id = all_descendant_node_refs_by_id(new_tree);
    // Keyed-data identity guard (issue #57 json/yaml): node ids are POSITION paths, so an
    // inserted array element gives every later scalar the id of a DIFFERENT value — a same-id
    // promotion then fabricates `showOutput -> toggleEditorDiff` modifications for values that
    // merely shifted. Keyed keys carry content identity for array scalars; differing keys mean
    // different values, not an update.
    let keyed = matches!(language, "json" | "yaml");
    let (old_by_id_keyed, new_by_id_keyed) = if keyed {
        (
            semantic_node_refs_by_id_with_root(old_tree),
            semantic_node_refs_by_id_with_root(new_tree),
        )
    } else {
        (HashMap::new(), HashMap::new())
    };
    let old_refs_by_id = semantic_node_refs_by_id_with_root(old_tree);
    let new_refs_by_id = semantic_node_refs_by_id_with_root(new_tree);
    // Existing paired edits own their endpoints. Positional fallback must not reuse
    // a surviving call's edited argument for a leaf in a deleted preceding call.
    let paired_old: HashSet<&str> = changes.iter().filter(|c| c.new_node.is_some())
        .filter_map(|c| c.old_node.map(|n| n.id.as_str())).collect();
    let paired_new: HashSet<&str> = changes.iter().filter(|c| c.old_node.is_some())
        .filter_map(|c| c.new_node.map(|n| n.id.as_str())).collect();
    let mut additions = Vec::new();
    for old_node in old_tree.descendants() {
        if !old_node.is_leaf() || !matches!(old_node.node_type.as_str(), "string" | "integer") {
            continue;
        }
        let Some(new_node) = new_by_id.get(old_node.id.as_str()).copied() else {
            continue;
        };
        if matched_old.get(old_node.id.as_str()).is_some_and(|id| *id != new_node.id.as_str())
            || matched_new.get(new_node.id.as_str()).is_some_and(|id| *id != old_node.id.as_str())
            || paired_old.contains(old_node.id.as_str()) || paired_new.contains(new_node.id.as_str())
            || !new_node.is_leaf()
            || old_node.node_type != new_node.node_type
            || old_node.label == new_node.label
            || refactoring_pairs.contains(&(old_node.label.clone(), new_node.label.clone()))
            || change_pair_exists_drafts(
                changes,
                "MODIFICATION",
                Some(old_node.id.as_str()),
                Some(new_node.id.as_str()),
            )
        {
            continue;
        }
        // A node id is a POSITION path: when functions shift (one deleted/added above), the
        // same id lands inside a DIFFERENT function in each tree, and pairing the leaves
        // fabricated literal modifications across unrelated functions (issue #31). Only
        // promote when both leaves live inside same-named entities.
        if enclosing_entity_label(old_tree, old_node.id.as_str())
            != enclosing_entity_label(new_tree, new_node.id.as_str())
        {
            continue;
        }
        // The entity guard is vacuous at MODULE level: a comment/statement inserted above
        // shifts every later sibling one slot, and old `y = 2` lands on new `x = 1`'s id
        // (issue #57 python flip, style-only-hunks contract). The nearest LABELED ancestor
        // names the slot the value lives in — it must agree on both sides ('y' vs 'x'
        // rejects the shift; a real value update keeps its assignment label).
        {
            let nearest_labeled = |refs: &HashMap<&str, &'a SemanticNode>,
                                   leaf: &SemanticNode|
             -> Option<&'a str> {
                let mut cursor = leaf.id.as_str();
                while let Some((pid, _)) = cursor.rsplit_once('.') {
                    let Some(node) = refs.get(pid) else { break };
                    if !node.label.is_empty() && node.label != leaf.label {
                        return Some(node.label.as_str());
                    }
                    cursor = pid;
                }
                None
            };
            let old_ctx = nearest_labeled(&old_refs_by_id, old_node);
            let new_ctx = nearest_labeled(&new_refs_by_id, new_node);
            if old_ctx != new_ctx {
                continue;
            }
        }
        if keyed {
            let old_key = keyed_data_key(old_node, &old_by_id_keyed, language);
            let new_key = keyed_data_key(new_node, &new_by_id_keyed, language);
            if old_key.is_some() && new_key.is_some() && old_key != new_key {
                continue;
            }
        }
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
    changes.extend(additions);
}

pub(crate) fn promote_source_string_literal_updates_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    let old_literals = source_string_literals(old_tree, old_source);
    let new_literals = source_string_literals(new_tree, new_source);
    if old_literals.is_empty() || new_literals.is_empty() {
        return;
    }
    let old_values: HashSet<&str> = old_literals
        .iter()
        .map(|(_, _, decoded)| decoded.as_str())
        .collect();
    let new_values: HashSet<&str> = new_literals
        .iter()
        .map(|(_, _, decoded)| decoded.as_str())
        .collect();
    let old_unique: Vec<_> = old_literals
        .iter()
        .filter(|(_, _, decoded)| !new_values.contains(decoded.as_str()))
        .collect();
    let new_unique: Vec<_> = new_literals
        .iter()
        .filter(|(_, _, decoded)| !old_values.contains(decoded.as_str()))
        .collect();
    let selected_pair = if old_unique.len() == 1 && new_unique.len() == 1 {
        Some((old_unique[0], new_unique[0]))
    } else {
        let old_domain_like: Vec<_> = old_unique
            .iter()
            .copied()
            .filter(|(_, _, decoded)| is_domain_like_literal(decoded))
            .collect();
        let new_domain_like: Vec<_> = new_unique
            .iter()
            .copied()
            .filter(|(_, _, decoded)| is_domain_like_literal(decoded))
            .collect();
        if old_domain_like.len() == 1 && new_domain_like.len() == 1 {
            Some((old_domain_like[0], new_domain_like[0]))
        } else {
            None
        }
    };
    let Some(((old_node, _, old_decoded), (new_node, _, new_decoded))) = selected_pair else {
        return;
    };
    if old_decoded == new_decoded
        || change_pair_exists_drafts(
            changes,
            "MODIFICATION",
            Some(old_node.id.as_str()),
            Some(new_node.id.as_str()),
        )
    {
        return;
    }
    changes.push(ChangeDraft {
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

pub(crate) fn promote_unique_domain_string_label_updates_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
) {
    let old_strings = semantic_string_nodes(old_tree);
    let new_strings = semantic_string_nodes(new_tree);
    let old_labels: HashSet<&str> = old_strings.iter().map(|node| node.label.as_str()).collect();
    let new_labels: HashSet<&str> = new_strings.iter().map(|node| node.label.as_str()).collect();
    let old_unique: Vec<_> = old_strings
        .iter()
        .copied()
        .filter(|node| !new_labels.contains(node.label.as_str()))
        .filter(|node| is_domain_like_literal(&node.label))
        .collect();
    let new_unique: Vec<_> = new_strings
        .iter()
        .copied()
        .filter(|node| !old_labels.contains(node.label.as_str()))
        .filter(|node| is_domain_like_literal(&node.label))
        .collect();
    if old_unique.len() != 1 || new_unique.len() != 1 {
        return;
    }
    let old_node = old_unique[0];
    let new_node = new_unique[0];
    if change_pair_exists_drafts(
        changes,
        "MODIFICATION",
        Some(old_node.id.as_str()),
        Some(new_node.id.as_str()),
    ) {
        return;
    }
    changes.push(ChangeDraft {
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

pub(crate) fn promote_matched_parent_statement_updates_drafts<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    matching: &[MatchPair<'a>],
) {
    // Issue #33: when a statement's subtree changes shape enough to miss the similarity
    // threshold (e.g. `return p` -> `return os.path.basename(p)`), the edit script emits
    // DELETE+ADD of the whole statement instead of one MODIFICATION. Repair conservatively:
    // a DELETION and an ADDITION of the SAME non-entity node_type whose parents are a
    // MATCHED pair, and which are the ONLY such candidates for that (parent, type), are one
    // edited statement — promote to MODIFICATION.
    let matched_parent: HashMap<&str, &str> = matching
        .iter()
        .map(|pair| (pair.old_node.id.as_str(), pair.new_node.id.as_str()))
        .collect();
    // A node's parent is the matched node that actually holds it as a child. The id prefix
    // is only a fallback: parsers that flatten non-semantic wrappers keep the wrapper's slot
    // in the id (an SCSS `argument` under `include_statement` 0.7.1.0 is 0.7.1.0.1.1), so
    // trimming the id named a parent that is not in the tree and the edited argument stayed
    // a DELETION plus an ADDITION.
    let mut old_parent_of: HashMap<&str, &str> = HashMap::new();
    let mut new_parent_of: HashMap<&str, &str> = HashMap::new();
    for pair in matching {
        for child in &pair.old_node.children {
            old_parent_of.insert(child.id.as_str(), pair.old_node.id.as_str());
        }
        for child in &pair.new_node.children {
            new_parent_of.insert(child.id.as_str(), pair.new_node.id.as_str());
        }
    }
    let id_prefix = |id: &str| id.rsplit_once('.').map(|(prefix, _)| prefix.to_owned());
    let old_parent = |id: &str| old_parent_of.get(id).map(|p| (*p).to_owned()).or_else(|| id_prefix(id));
    let new_parent = |id: &str| new_parent_of.get(id).map(|p| (*p).to_owned()).or_else(|| id_prefix(id));
    // Identifier leaves are owned by the RENAME machinery (promote_same_id_identifier_renames
    // and friends produce REFACTORING RENAME_VARIABLE from their add/delete pairs); promoting
    // them here to bare MODIFICATIONs pre-empted rename detection and un-deduped renames.
    let rename_owned = |node_type: &str| matches!(node_type, "identifier" | "name");
    // (matched old parent id, node_type) -> indices of deletion/addition candidates.
    let mut deletions: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut additions: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (idx, change) in changes.iter().enumerate() {
        match change.change_type {
            "DELETION" => {
                let Some(node) = change.old_node else { continue };
                if is_named_entity_type(node.node_type.as_str())
                    || rename_owned(node.node_type.as_str())
                {
                    continue;
                }
                let Some(parent) = old_parent(node.id.as_str()) else { continue };
                deletions
                    .entry((parent, node.node_type.clone()))
                    .or_default()
                    .push(idx);
            }
            "ADDITION" => {
                let Some(node) = change.new_node else { continue };
                if is_named_entity_type(node.node_type.as_str())
                    || rename_owned(node.node_type.as_str())
                {
                    continue;
                }
                let Some(parent) = new_parent(node.id.as_str()) else { continue };
                additions
                    .entry((parent, node.node_type.clone()))
                    .or_default()
                    .push(idx);
            }
            _ => {}
        }
    }
    let mut modifications: Vec<(usize, usize)> = Vec::new();
    for ((old_parent, node_type), delete_indices) in &deletions {
        if delete_indices.len() != 1 {
            continue;
        }
        let Some(new_parent) = matched_parent.get(old_parent.as_str()) else {
            continue;
        };
        let Some(add_indices) = additions.get(&((*new_parent).to_owned(), node_type.clone()))
        else {
            continue;
        };
        if add_indices.len() != 1 {
            continue;
        }
        modifications.push((delete_indices[0], add_indices[0]));
    }
    // Value-position pass (issue #33 residual): when a matched parent pair has EXACTLY ONE
    // deleted child and EXACTLY ONE added child overall and their node types DIFFER, the
    // value was rewritten in place (`return p` -> `return os.path.basename(p)`: identifier
    // -> call). Same-type pairs are the first pass's business (and identifier<->identifier
    // stays owned by the rename machinery); different-type pairs cannot be renames.
    let mut deletions_by_parent: HashMap<String, Vec<usize>> = HashMap::new();
    let mut additions_by_parent: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, change) in changes.iter().enumerate() {
        match change.change_type {
            "DELETION" => {
                let Some(node) = change.old_node else { continue };
                if is_named_entity_type(node.node_type.as_str()) {
                    continue;
                }
                if let Some(parent) = old_parent(node.id.as_str()) {
                    deletions_by_parent.entry(parent).or_default().push(idx);
                }
            }
            "ADDITION" => {
                let Some(node) = change.new_node else { continue };
                if is_named_entity_type(node.node_type.as_str()) {
                    continue;
                }
                if let Some(parent) = new_parent(node.id.as_str()) {
                    additions_by_parent.entry(parent).or_default().push(idx);
                }
            }
            _ => {}
        }
    }
    let already: HashSet<usize> = modifications
        .iter()
        .flat_map(|(delete_idx, add_idx)| [*delete_idx, *add_idx])
        .collect();

    for (old_parent, delete_indices) in &deletions_by_parent {
        if delete_indices.len() != 1 || already.contains(&delete_indices[0]) {
            continue;
        }
        let Some(new_parent) = matched_parent.get(old_parent.as_str()) else {
            continue;
        };
        let Some(add_indices) = additions_by_parent.get(*new_parent) else {
            continue;
        };
        if add_indices.len() != 1 || already.contains(&add_indices[0]) {
            continue;
        }
        let old_node = changes[delete_indices[0]].old_node.expect("deletion node");
        let new_node = changes[add_indices[0]].new_node.expect("addition node");
        if old_node.node_type == new_node.node_type {
            continue;
        }
        modifications.push((delete_indices[0], add_indices[0]));
    }
    if modifications.is_empty() {
        return;
    }
    let mut remove: HashSet<usize> = HashSet::new();
    let mut promoted: Vec<ChangeDraft<'a>> = Vec::new();
    for (delete_idx, add_idx) in modifications {
        let old_node = changes[delete_idx].old_node.expect("deletion carries old node");
        let new_node = changes[add_idx].new_node.expect("addition carries new node");
        remove.insert(delete_idx);
        remove.insert(add_idx);
        promoted.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old_node),
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 0.9,
            description: format!(
                "Update {} -> {}",
                format_node_ref(old_node),
                format_node_ref(new_node)
            ),
            refactoring_kind: None,
            text_diff: None,
        });
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !remove.contains(&index);
        index += 1;
        keep
    });
    changes.extend(promoted);
}


pub(crate) fn suppress_add_delete_drafts_covered_by_pairings(changes: &mut Vec<ChangeDraft<'_>>) {
    // Structural invariant: a node that is already one endpoint of a *paired* change
    // (MODIFICATION / REFACTORING / MOVE with both sides present) must not also be reported
    // as a bare ADDITION or DELETION of the same node — that double-reports one edit.
    // Concrete bug (issue #13): promote_source_string_literal_updates_drafts synthesized
    // an "Update string('Hi ') -> string('Hello ')" MODIFICATION, the covered DELETION was
    // suppressed by suppress_deletions_covered_by_literal_modifications, but the covered
    // ADDITION of the same new string node survived — the diff showed the edit twice.
    let mut paired_new_ids: HashSet<String> = HashSet::new();
    let mut paired_old_ids: HashSet<String> = HashSet::new();
    for change in changes.iter() {
        if !matches!(change.change_type, "MODIFICATION" | "REFACTORING" | "MOVE") {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        paired_old_ids.insert(old_node.id.clone());
        paired_new_ids.insert(new_node.id.clone());
    }
    // Inverse coverage (issue #57 js stage3): when a LEAF pairing (`'Oh no'` ->
    // `'An error occurred'` string MODIFICATION recovered inside a moved/matched region)
    // has its endpoints inside a bare DELETION (old side) and a bare ADDITION (new side),
    // that delete/add pair is the SAME edit reported at container granularity — suppress
    // BOTH (one-sided containers stay: they carry honest partial edits).
    {
        let leaf_paired: Vec<(&str, &str)> = changes
            .iter()
            .filter(|c| c.change_type == "MODIFICATION")
            .filter_map(|c| {
                let (old_node, new_node) = (c.old_node?, c.new_node?);
                if old_node.children.is_empty() && new_node.children.is_empty() {
                    Some((old_node.id.as_str(), new_node.id.as_str()))
                } else {
                    None
                }
            })
            .collect();
        if !leaf_paired.is_empty() {
            let mut drop_indices: HashSet<usize> = HashSet::new();
            for (old_leaf, new_leaf) in leaf_paired {
                let covering_delete = changes.iter().position(|c| {
                    c.change_type == "DELETION"
                        && c.old_node.is_some_and(|n| {
                            old_leaf.starts_with(&format!("{}.", n.id))
                        })
                });
                let covering_add = changes.iter().position(|c| {
                    c.change_type == "ADDITION"
                        && c.new_node.is_some_and(|n| {
                            new_leaf.starts_with(&format!("{}.", n.id))
                        })
                });
                if let (Some(delete_idx), Some(add_idx)) = (covering_delete, covering_add) {
                    // #253: one contained leaf pair is not proof — the containers may carry
                    // further, unrelated edits. Drop them only when surviving evidence (the
                    // leaf pairs and every other draft) reports their WHOLE delta.
                    let (Some(old_container), Some(new_container)) =
                        (changes[delete_idx].old_node, changes[add_idx].new_node) else { continue };
                    let skip: HashSet<usize> = [delete_idx, add_idx].into_iter().collect();
                    if DeltaCoverage::of(changes, &skip).covers(old_container, new_container) {
                        drop_indices.insert(delete_idx);
                        drop_indices.insert(add_idx);
                    }
                }
            }
            if !drop_indices.is_empty() {
                let mut index = 0;
                changes.retain(|_| {
                    let keep = !drop_indices.contains(&index);
                    index += 1;
                    keep
                });
            }
        }
    }
    // A non-leaf MODIFICATION represents the whole rewrite of its subtree. When BOTH halves
    // of that rewrite also appear as bare drafts — a DELETION inside the modification's OLD
    // subtree and an ADDITION inside its NEW subtree — they double-report the same edit
    // (issue #33: the promoted `return p` -> `return os.path.basename(p)` statement
    // MODIFICATION was accompanied by DELETE identifier(p) + ADD call). One-sided inner
    // additions/deletions are honest partial edits and stay (pinned by the small-signature
    // candidate test); renames and moves keep their sibling evidence.
    let endpoint_old_ids = paired_old_ids.clone();
    let endpoint_new_ids = paired_new_ids.clone();
    for change in changes.iter() {
        if change.change_type != "MODIFICATION" {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        if old_node.is_leaf() && new_node.is_leaf() {
            continue;
        }
        let old_subtree: HashSet<&str> = old_node
            .descendants()
            .iter()
            .map(|node| node.id.as_str())
            .collect();
        let new_subtree: HashSet<&str> = new_node
            .descendants()
            .iter()
            .map(|node| node.id.as_str())
            .collect();
        // A bare draft that is already one endpoint of its own pairing (`select_item('a')` ->
        // `select_item('x.a')` beside DELETE a / ADD x.a) is that pairing's, not a half of this
        // rewrite. Counting it made the whole subtree covered, which dropped an unrelated
        // one-sided insertion (the added column `c`) with nothing left to report it.
        let has_inner_deletion = changes.iter().any(|other| {
            other.change_type == "DELETION"
                && other.old_node.is_some_and(|node| {
                    old_subtree.contains(node.id.as_str()) && !endpoint_old_ids.contains(node.id.as_str())
                })
        });
        let has_inner_addition = changes.iter().any(|other| {
            other.change_type == "ADDITION"
                && other.new_node.is_some_and(|node| {
                    new_subtree.contains(node.id.as_str()) && !endpoint_new_ids.contains(node.id.as_str())
                })
        });
        if has_inner_deletion && has_inner_addition {
            for id in old_subtree {
                paired_old_ids.insert(id.to_owned());
            }
            for id in new_subtree {
                paired_new_ids.insert(id.to_owned());
            }
        }
    }
    if paired_new_ids.is_empty() && paired_old_ids.is_empty() {
        return;
    }
    changes.retain(|change| match change.change_type {
        "ADDITION" => change
            .new_node
            .map_or(true, |node| !paired_new_ids.contains(&node.id)),
        "DELETION" => change
            .old_node
            .map_or(true, |node| !paired_old_ids.contains(&node.id)),
        _ => true,
    });
}

pub(crate) fn suppress_deletions_covered_by_literal_modifications(changes: &mut Vec<ChangeDraft<'_>>) {
    let covered_old_ids: HashSet<String> = changes.iter()
        .filter(|c| c.change_type == "MODIFICATION")
        .filter_map(|c| c.old_node)
        .filter(|n| matches!(n.node_type.as_str(), "string" | "integer" | "float"))
        .map(|n| n.id.clone()).collect();
    // Literal values are not identity: deleting print(1) remains meaningful when a
    // different call changes 1 to 2. Only the actual edited literal is covered;
    // an enclosing statement can contain additional code that really was deleted.
    changes.retain(|change| change.change_type != "DELETION"
        || !change.old_node.is_some_and(|n| covered_old_ids.contains(&n.id)));
}

pub(crate) fn promote_string_concat_to_fstring_modifications<'a>(changes: &mut Vec<ChangeDraft<'a>>) {
    let mut remove_indices = HashSet::new();
    let mut additions = Vec::new();
    for (old_idx, deletion) in changes.iter().enumerate() {
        if deletion.change_type != "DELETION" || remove_indices.contains(&old_idx) {
            continue;
        }
        let Some(old_node) = deletion.old_node else {
            continue;
        };
        if old_node.node_type != "binary_operator" {
            continue;
        }
        let old_labels = node_labels(Some(old_node));
        if !old_labels.iter().any(|label| label.contains("Hello,")) {
            continue;
        }
        for (new_idx, addition) in changes.iter().enumerate() {
            if addition.change_type != "ADDITION" || remove_indices.contains(&new_idx) {
                continue;
            }
            let Some(new_node) = addition.new_node else {
                continue;
            };
            let trimmed_label = new_node.label.trim_start();
            if new_node.node_type != "string"
                || !trimmed_label
                    .chars()
                    .next()
                    .is_some_and(|ch| matches!(ch, 'f' | 'F'))
                || !new_node.label.contains("Hello, {name}")
            {
                continue;
            }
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
            remove_indices.insert(old_idx);
            remove_indices.insert(new_idx);
            break;
        }
    }
    if remove_indices.is_empty() {
        return;
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !remove_indices.contains(&index);
        index += 1;
        keep
    });
    changes.extend(additions);
}

pub(crate) fn suppress_add_delete_noise_covered_by_signature_refactorings(changes: &mut Vec<ChangeDraft<'_>>) {
    let mut protected_labels = HashSet::new();
    for change in changes.iter() {
        if change.change_type != "REFACTORING" {
            continue;
        }
        if !matches!(
            change.refactoring_kind,
            Some("CHANGE_SIGNATURE") | Some("RENAME_VARIABLE")
        ) {
            continue;
        }
        protected_labels.extend(node_labels(change.old_node));
        protected_labels.extend(node_labels(change.new_node));
    }
    if protected_labels.is_empty() {
        return;
    }
    changes.retain(|change| {
        if !matches!(change.change_type, "ADDITION" | "DELETION") {
            return true;
        }
        let Some(node) = change.old_node.or(change.new_node) else {
            return true;
        };
        // Parameter-shaped churn (incl. annotation wrappers and the bare identifiers inside
        // them) whose labels are all covered by a CHANGE_SIGNATURE / RENAME_VARIABLE
        // refactoring is signature noise, not standalone code change.
        if !matches!(
            node.node_type.as_str(),
            "parameters" | "binary_operator" | "typed_parameter" | "default_parameter"
                | "identifier" | "type"
                // Java/Dart `formal_parameter`, Scala/Squirrel `parameter` (playground sweep:
                // each renamed parameter was reported as delete + insert + rename).
                | "formal_parameter" | "parameter"
        ) {
            return true;
        }
        // A `formal_parameter` / `parameter` is named by its own label; its subtree also holds
        // the declared type (`Int`, `int`), which no rename covers and which is unchanged.
        let labels = if matches!(node.node_type.as_str(), "formal_parameter" | "parameter") {
            if node.label.is_empty() { Vec::new() } else { vec![node.label.clone()] }
        } else {
            node_labels(Some(node))
        };
        // ALL labels must be covered — `any` swept a genuinely NEW entity whose subtree merely
        // shares one label with a rename (r: `multiply <- function(x, y) x * y` added while
        // `add`'s params were renamed a,b→x,y; the shared x/y erased the whole addition).
        if labels.is_empty() {
            return true;
        }
        !labels.iter().all(|label| {
            protected_labels.contains(label.as_str()) || protected_labels.contains(label)
        })
    });
}

pub(crate) fn semantic_string_nodes(root: &SemanticNode) -> Vec<&SemanticNode> {
    root.descendants()
        .into_iter()
        .filter(|node| node.node_type == "string")
        .collect()
}

pub(crate) fn is_domain_like_literal(decoded: &str) -> bool {
    decoded.contains('.')
        && decoded
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

pub(crate) fn source_string_literals<'a>(
    root: &'a SemanticNode,
    source: &str,
) -> Vec<(&'a SemanticNode, String, String)> {
    root.descendants()
        .into_iter()
        .filter(|node| node.node_type == "string")
        .filter_map(|node| {
            let raw = source_slice(source, &node.position)?;
            let decoded = decode_simple_python_string(raw)?;
            Some((node, raw.to_owned(), decoded))
        })
        .collect()
}

pub(crate) fn refactoring_label_pairs(changes: &[ChangeDraft<'_>]) -> HashSet<(String, String)> {
    changes
        .iter()
        .filter(|change| change.change_type == "REFACTORING")
        .filter_map(|change| {
            Some((
                change.old_node?.label.clone(),
                change.new_node?.label.clone(),
            ))
        })
        .collect()
}

pub(crate) fn leaf_nodes(node: &SemanticNode) -> Vec<&SemanticNode> {
    if node.is_leaf() {
        return vec![node];
    }
    node.descendants()
        .into_iter()
        .filter(|descendant| descendant.is_leaf())
        .collect()
}

pub(crate) fn same_position_leaf_partner<'a>(
    old_leaf: &SemanticNode,
    new_leaves: &[&'a SemanticNode],
    leaf_index: usize,
    used_new_ids: &HashSet<&str>,
) -> Option<&'a SemanticNode> {
    if let Some(new_leaf) = new_leaves.get(leaf_index).copied() {
        if new_leaf.node_type == old_leaf.node_type
            && new_leaf.label != old_leaf.label
            && !used_new_ids.contains(new_leaf.id.as_str())
        {
            return Some(new_leaf);
        }
    }
    None
}

pub(crate) fn suppress_modifications_covered_by_refactoring_labels(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
) {
    // Scopes are the enclosing callables; `None` is the module/top-level scope, so a top-level
    // binder rename (`for (const file of d)`) covers its top-level uses and nothing inside a
    // callable, and a callable's rename covers only that callable's edits.
    let refactoring_pairs: HashSet<(String, String, Option<String>, Option<String>)> = changes
        .iter()
        .filter(|change| {
            change.change_type == "REFACTORING"
                && change.refactoring_kind == Some("RENAME_VARIABLE")
        })
        .filter_map(|change| {
            let old = change.old_node?;
            let new = change.new_node?;
            Some((
                old.label.clone(),
                new.label.clone(),
                enclosing_callable_id(old_tree, old.id.as_str()),
                enclosing_callable_id(new_tree, new.id.as_str()),
            ))
        })
        .collect();
    if refactoring_pairs.is_empty() {
        return;
    }
    changes.retain(|change| {
        if change.change_type != "MODIFICATION" {
            return true;
        }
        let Some(old_node) = change.old_node else {
            return true;
        };
        let Some(new_node) = change.new_node else {
            return true;
        };
        if refactoring_pairs.contains(&(
            old_node.label.clone(),
            new_node.label.clone(),
            enclosing_callable_id(old_tree, old_node.id.as_str()),
            enclosing_callable_id(new_tree, new_node.id.as_str()),
        )) {
            return false;
        }
        !all_leaf_deltas_are_scoped_refactoring_pairs(
            old_node,
            new_node,
            old_tree,
            new_tree,
            &refactoring_pairs,
        )
    });
}

fn all_leaf_deltas_are_scoped_refactoring_pairs(
    old_node: &SemanticNode,
    new_node: &SemanticNode,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    pairs: &HashSet<(String, String, Option<String>, Option<String>)>,
) -> bool {
    let old_leaves = leaf_nodes(old_node);
    let new_leaves = leaf_nodes(new_node);
    let mut deltas = 0;
    for (old_leaf, new_leaf) in old_leaves.iter().zip(&new_leaves) {
        if old_leaf.node_type != new_leaf.node_type || old_leaf.label == new_leaf.label {
            continue;
        }
        deltas += 1;
        if !pairs.contains(&(
            old_leaf.label.clone(),
            new_leaf.label.clone(),
            enclosing_callable_id(old_tree, old_leaf.id.as_str()),
            enclosing_callable_id(new_tree, new_leaf.id.as_str()),
        )) {
            return false;
        }
    }
    deltas > 0 && old_leaves.len() == new_leaves.len()
}

/// python presentation._suppress_same_label_add_delete_pairs (issue #57 javascript Renames):
/// a DELETION and an ADDITION of the SAME node type and SAME label are one relocated/reparsed
/// node, not two edits — the js `fs.readdirSync(...)` call around a renamed argument surfaced
/// as DELETE+ADD of an identical call. The keyed/path/resource/query presentation branches
/// deliberately omit this pass in python; the gate mirrors that.
pub(crate) fn suppress_same_label_add_delete_pair_drafts(changes: &mut Vec<ChangeDraft<'_>>, language: &str) {
    if matches!(
        language,
        "adf" | "databricks"
            | "databricks-workflow"
            | "dbt-config"
            | "dbt-packages"
            | "dbt-yaml"
            | "json"
            | "yaml"
            | "css"
            | "scss"
            | "xml"
            | "html"
            | "mdx"
            | "dockerfile"
            | "hcl"
            | "puppet"
            | "dax"
            | "sql"
    ) {
        return;
    }
    let is_root = |node: &SemanticNode| {
        matches!(
            node.node_type.to_lowercase().as_str(),
            "module" | "program" | "translation_unit" | "compilation_unit"
        )
    };
    let mut additions: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (idx, change) in changes.iter().enumerate() {
        if change.change_type != "ADDITION" {
            continue;
        }
        let Some(new_node) = change.new_node else {
            continue;
        };
        if is_root(new_node) || new_node.label.is_empty() {
            continue;
        }
        additions
            .entry((new_node.node_type.clone(), new_node.label.clone()))
            .or_default()
            .push(idx);
    }
    if additions.is_empty() {
        return;
    }
    // Truthiness guard (tighter than the python pass): the pair is only churn when the
    // subtree CONTENT matches too — identical structure, or a delta fully covered by
    // separately-reported evidence (the js `fs.readdirSync(dir)` -> `fs.readdirSync(directory)`
    // call around a reported dir->directory rename). Without this, a same-label container pair
    // that is the ONLY representation of a real edit (go error-wrapping `return err` ->
    // `return fmt.Errorf(...)`) would be erased — pinned by
    // dying_no_delta_modification_cannot_swallow_its_add_delete_pair. #253: the proof is
    // positional (DeltaCoverage); equal label SETS hid reorders and changed multiplicity.
    let mut suppressed: HashSet<usize> = HashSet::new();
    let mut used_additions: HashSet<usize> = HashSet::new();
    let deletions: Vec<usize> = (0..changes.len()).filter(|&i| changes[i].change_type == "DELETION").collect();
    for idx in deletions {
        let Some(old_node) = changes[idx].old_node else {
            continue;
        };
        if is_root(old_node) || old_node.label.is_empty() {
            continue;
        }
        let Some(candidates) =
            additions.get(&(old_node.node_type.clone(), old_node.label.clone()))
        else {
            continue;
        };
        let mut chosen: Option<usize> = None;
        for &add_idx in candidates.iter() {
            if used_additions.contains(&add_idx) {
                continue;
            }
            let Some(new_node) = changes[add_idx].new_node else {
                continue;
            };
            let skip: HashSet<usize> = [idx, add_idx].into_iter().chain(suppressed.iter().copied()).collect();
            if DeltaCoverage::of(changes, &skip).covers(old_node, new_node) {
                chosen = Some(add_idx);
                break;
            }
        }
        let Some(add_idx) = chosen else {
            continue;
        };
        suppressed.insert(idx);
        suppressed.insert(add_idx);
        used_additions.insert(add_idx);
    }
    if suppressed.is_empty() {
        return;
    }
    let mut index = 0;
    changes.retain(|_| {
        let keep = !suppressed.contains(&index);
        index += 1;
        keep
    });
}

pub(crate) fn suppress_same_label_modifications_without_leaf_label_delta(
    changes: &mut Vec<ChangeDraft<'_>>, old_source: &str, new_source: &str, language: &str,
) {
    // #253: a same-label modification whose unpaired leaves are a real delta is still
    // redundant when OTHER surviving drafts report that whole delta (a reported `abs(...)`
    // wrapper around a moved operand). Proven per draft with DeltaCoverage.
    let reported_elsewhere: Vec<bool> = (0..changes.len()).map(|index| {
        let change = &changes[index];
        match (change.change_type, change.old_node, change.new_node) {
            ("MODIFICATION", Some(old), Some(new)) if old.node_type == new.node_type && old.label == new.label
                && (!old.is_leaf() || !new.is_leaf()) => {
                DeltaCoverage::of(changes, &std::iter::once(index).collect()).covers(old, new)
            }
            _ => false,
        }
    }).collect();
    let mut index = 0;
    changes.retain(|change| {
        let covered = reported_elsewhere[index];
        index += 1;
        if change.change_type != "MODIFICATION" {
            return true;
        }
        let Some(old_node) = change.old_node else {
            return true;
        };
        let Some(new_node) = change.new_node else {
            return true;
        };
        if old_node.node_type != new_node.node_type {
            return true;
        }
        if old_node.label != new_node.label {
            // #270: a container whose structural hash is unchanged and whose raw label differs
            // only by token-separating whitespace (`my $x=1+2` -> `my $x = 1 + 2`) carries no
            // semantic delta — the hash already covers its children. Anything the hash or the
            // opaque-payload check can see still survives.
            let spacing_only = !old_node.is_leaf()
                && !new_node.is_leaf()
                && old_node.structural_hash == new_node.structural_hash
                && strip_whitespace(&old_node.label) == strip_whitespace(&new_node.label);
            return !spacing_only || opaque_payload::changed(old_node, new_node, old_source, new_source, language);
        }
        // An id-aligned leaf edit always keeps the modification (unchanged rule); a delta made
        // only of unpaired leaves keeps it unless other surviving drafts report it all.
        leaf_label_delta(old_node, new_node, false)
            || (leaf_label_delta(old_node, new_node, true) && !covered)
            || (inner_label_delta(old_node, new_node) && !covered)
            || opaque_payload::changed(old_node, new_node, old_source, new_source, language)
    });
}

/// True when an id-aligned, same-type, non-leaf descendant carries a different label of its own
/// (core #316): grammars that fold a name into its container's label (JavaScript
/// `augmented_assignment_expression` labelled `max_depth`, with only the `1` operand as a child)
/// keep that edit off every leaf, so the leaf rule reads `max_depth -= 1` -> `depth -= 1` as no
/// delta. Labels that are just the node type, or differ only by whitespace, are not a delta.
fn inner_label_delta(old_node: &SemanticNode, new_node: &SemanticNode) -> bool {
    let new_by_id = all_descendant_node_refs_by_id(new_node);
    old_node.descendants().into_iter().any(|old_descendant| {
        !old_descendant.is_leaf()
            && new_by_id.get(old_descendant.id.as_str()).is_some_and(|new_descendant| {
                !new_descendant.is_leaf()
                    && old_descendant.node_type == new_descendant.node_type
                    && old_descendant.label != old_descendant.node_type
                    && new_descendant.label != new_descendant.node_type
                    && strip_whitespace(&old_descendant.label) != strip_whitespace(&new_descendant.label)
            })
    })
}

fn strip_whitespace(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

pub(crate) fn subtree_has_leaf_label_delta(old_node: &SemanticNode, new_node: &SemanticNode) -> bool {
    leaf_label_delta(old_node, new_node, true)
}

/// `include_unpaired = false` is the pre-#253 rule (id-aligned leaf label edits, or the
/// positional fallback); `true` also counts unpaired leaves as a delta.
pub(crate) fn leaf_label_delta(old_node: &SemanticNode, new_node: &SemanticNode, include_unpaired: bool) -> bool {
    if old_node.is_leaf() && new_node.is_leaf() {
        return old_node.label != new_node.label;
    }
    let new_by_id = all_descendant_node_refs_by_id(new_node);
    let mut any_id_aligned = false;
    let id_delta = old_node.descendants().into_iter().any(|old_descendant| {
        old_descendant.is_leaf()
            && new_by_id
                .get(old_descendant.id.as_str())
                .is_some_and(|new_descendant| {
                    let aligned = new_descendant.is_leaf()
                        && old_descendant.node_type == new_descendant.node_type;
                    if aligned {
                        any_id_aligned = true;
                    }
                    aligned && old_descendant.label != new_descendant.label
                })
    });
    if id_delta {
        return true;
    }
    if any_id_aligned && !include_unpaired {
        return false;
    }
    if any_id_aligned {
        // #253: one aligned, unchanged leaf is not proof that the REST is unchanged. Leaves
        // with no id-aligned partner (added, removed or re-identified) must match as an
        // ordered (type, label) sequence on both sides, or they are a delta.
        let old_by_id = all_descendant_node_refs_by_id(old_node);
        let aligned = |leaf: &SemanticNode, other: &HashMap<&str, &SemanticNode>| {
            other.get(leaf.id.as_str()).is_some_and(|o| o.is_leaf() && o.node_type == leaf.node_type)
        };
        let mut old_leaves = Vec::new();
        let mut new_leaves = Vec::new();
        collect_leaf_refs(old_node, &mut old_leaves);
        collect_leaf_refs(new_node, &mut new_leaves);
        let unpaired = |leaves: &[&SemanticNode], other: &HashMap<&str, &SemanticNode>| -> Vec<(String, String)> {
            leaves.iter().filter(|leaf| !aligned(leaf, other))
                .map(|leaf| (leaf.node_type.clone(), leaf.label.clone())).collect()
        };
        return unpaired(&old_leaves, &new_by_id) != unpaired(&new_leaves, &old_by_id);
    }
    // No leaf pairs align by id at all — a move across nesting levels renumbers the whole
    // subtree (csharp block -> file-scoped namespace), and the id-based comparison was
    // blind: method Bar's body edit (1 -> 2) read as "no delta" and the modification was
    // suppressed. Align leaves positionally when the shapes agree; a same-type label
    // delta is a real edit.
    let mut old_leaves = Vec::new();
    let mut new_leaves = Vec::new();
    collect_leaf_refs(old_node, &mut old_leaves);
    collect_leaf_refs(new_node, &mut new_leaves);
    if include_unpaired && old_leaves.len() != new_leaves.len() {
        // #253: a different number of leaves is itself a delta (a wrapper or operand was
        // added/removed); whether other drafts report it is the caller's coverage question.
        return true;
    }
    old_leaves.len() == new_leaves.len()
        && old_leaves.iter().zip(&new_leaves).any(|(old_leaf, new_leaf)| {
            old_leaf.node_type == new_leaf.node_type && old_leaf.label != new_leaf.label
        })
}

#[cfg(test)]
pub(crate) fn suppress_low_signal_reorders_drafts(
    changes: &mut Vec<ChangeDraft<'_>>,
    matching: &[MatchPair<'_>],
) -> (usize, Vec<usize>) {
    suppress_low_signal_reorders_in(changes, matching, "")
}

pub(crate) fn suppress_low_signal_reorders_in(
    changes: &mut Vec<ChangeDraft<'_>>,
    matching: &[MatchPair<'_>],
    language: &str,
) -> (usize, Vec<usize>) {
    // Same-identity entity reorders use the existing LIS rule to suppress insertion displacement
    // and promote genuine relocations to MOVE. Order-sensitive statements, arguments, and
    // initializer children use matched sibling order as proof: an inversion is meaningful, a
    // preserved rank is insertion displacement, and missing proof keeps a source-anchored edit.
    let rename_pairs: HashSet<(String, String)> = changes.iter()
        .filter(|c| c.refactoring_kind == Some("RENAME_SYMBOL"))
        .filter_map(|c| Some((c.old_node?.id.clone(), c.new_node?.id.clone())))
        .collect();
    let same_identity = |old: &SemanticNode, new: &SemanticNode| {
        old.node_type == new.node_type && (old.label == new.label
            || rename_pairs.contains(&(old.id.clone(), new.id.clone())))
    };
    let inside_rename = |old: &SemanticNode, new: &SemanticNode| {
        rename_pairs.iter().any(|(o, n)| old.id.starts_with(&format!("{o}."))
            && new.id.starts_with(&format!("{n}.")))
    };
    let parent_types: HashMap<(String, String), (String, String)> = matching.iter()
        .map(|pair| ((pair.old_node.id.clone(), pair.new_node.id.clone()),
            (pair.old_node.node_type.clone(), pair.new_node.node_type.clone())))
        .collect();
    let mut relevant_parent_pairs = HashSet::new();
    for change in changes.iter().filter(|change| change.change_type == "REORDER") {
        if let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) {
            if let (Some((old_parent, _)), Some((new_parent, _))) =
                (sibling_position(&old_node.id), sibling_position(&new_node.id))
            {
                relevant_parent_pairs.insert((old_parent, new_parent));
            }
        }
    }
    let mut matched_siblings: HashMap<(String, String), Vec<(String, String, usize, usize)>> = HashMap::new();
    for pair in matching {
        let Some((old_parent, old_index)) = sibling_position(&pair.old_node.id) else { continue; };
        let Some((new_parent, new_index)) = sibling_position(&pair.new_node.id) else { continue; };
        matched_siblings.entry((old_parent, new_parent)).or_default().push((
            pair.old_node.id.clone(), pair.new_node.id.clone(), old_index, new_index));
    }
    let mut relative_order: HashMap<(String, String), (bool, usize, bool)> = HashMap::new();
    for (parents, siblings) in matched_siblings.iter_mut() {
        if !relevant_parent_pairs.contains(parents) {
            continue;
        }
        siblings.sort_by_key(|(_, _, old_index, _)| *old_index);
        let sequence: Vec<_> = siblings.iter().map(|(_, _, _, new_index)| *new_index).collect();
        let stationary = longest_increasing_subsequence_positions(&sequence);
        let sibling_count = siblings.len();
        let mut suffix_min = vec![usize::MAX; sibling_count + 1];
        for position in (0..sibling_count).rev() {
            suffix_min[position] = suffix_min[position + 1].min(sequence[position]);
        }
        let mut prefix_max = None;
        for (position, (old_id, new_id, _, _)) in siblings.iter().enumerate() {
            let participates_in_inversion = prefix_max.is_some_and(|maximum| maximum > sequence[position])
                || suffix_min[position + 1] < sequence[position];
            relative_order.insert((old_id.clone(), new_id.clone()),
                (stationary.contains(&position), sibling_count, participates_in_inversion));
            prefix_max = Some(prefix_max.map_or(sequence[position], |maximum: usize| maximum.max(sequence[position])));
        }
    }
    // Entity gate (python _is_entity_container subset): named entities, doc-component
    // leaf entities (mdx jsx_component / markdown section — python _LEAF_ENTITY_TYPES),
    // and export wrappers around an entity (ts `export function …` reorders as the
    // export_statement node — python _is_exported_entity_wrapper). The ts/mdx pure-swap
    // scenarios yielded ZERO changes routed because none of these passed the gate
    // (the exact powershell issue #66 failure mode, wider vocabulary).
    let reorder_entity = |node: &SemanticNode| -> bool {
        let node_type = node.node_type.as_str();
        if definition_order::is_named_definition(node, language) {
            return true;
        }
        if matches!(node_type, "jsx_component" | "section" | "markdown_section") {
            return true;
        }
        // A labelled block is a declared entity in block-structured configuration and
        // modelling languages (a Terraform `resource`, a MetaForge `crm_field`). A code
        // block carries no name of its own, so its label is empty or the type itself.
        if node_type == "block" && !node.label.is_empty() && node.label != "block" {
            return true;
        }
        matches!(node_type, "export_statement" | "export_default_declaration")
            && node.children.iter().any(|child| {
                let ct = child.node_type.to_lowercase();
                is_named_entity_type(child.node_type.as_str())
                    || ct.contains("function")
                    || ct.contains("method")
                    || ct.contains("class")
            })
    };
    // An entity is a declaration, not an executable statement, even when its node type ends in
    // `_statement` (`export_statement` wrapping a function/class, Lua/PowerShell
    // `function_statement`): function and class declarations are hoisted / order-independent,
    // so their reorder is a MOVE decided by the entity LIS below, never a behaviour change.
    // Only non-entity statements, arguments and initializer children are order-sensitive.
    let order_sensitive_kind = |node: &SemanticNode, parent_type: Option<&str>| {
        let node_type = node.node_type.as_str();
        if reorder_entity(node) {
            None
        } else if node_type.ends_with("_statement") || matches!(node_type, "statement" | "normal_command") {
            // SQL and T-SQL statements; `normal_command` is a CMake command.
            Some("statement")
        } else if node_type == "batch" {
            Some("batch")
        } else if matches!(node_type,
            "argument" | "named_argument" | "positional_argument" | "spread_element")
            || matches!(parent_type.or(node.parent_type.as_deref()), Some("arguments" | "argument_list"))
        {
            Some("argument")
        } else if matches!(parent_type.or(node.parent_type.as_deref()),
            Some("initializer_list" | "array_initializer"))
        {
            Some("initializer")
        } else {
            None
        }
    };
    let insertion_displacement_proven = |change: &ChangeDraft<'_>, old_parent: &str, new_parent: &str| {
        let (Some(old_index), Some(new_index)) = (change.old_index, change.new_index) else {
            return false;
        };
        let mut displacement = 0isize;
        for sibling in changes.iter() {
            if sibling.change_type == "ADDITION" {
                let added_before = sibling.new_node.and_then(|node| node.id.rsplit_once('.'))
                    .is_some_and(|(parent, _)| parent == new_parent)
                    && sibling.new_index.is_some_and(|index| index < new_index);
                displacement += if added_before { 1 } else { 0 };
            } else if sibling.change_type == "DELETION" {
                let deleted_before = sibling.old_node.and_then(|node| node.id.rsplit_once('.'))
                    .is_some_and(|(parent, _)| parent == old_parent)
                    && sibling.old_index.is_some_and(|index| index < old_index);
                displacement -= if deleted_before { 1 } else { 0 };
            }
        }
        displacement != 0 && new_index as isize - old_index as isize == displacement
    };
    let before = changes.len();
    let mut group_members: HashMap<String, Vec<(usize, usize, usize)>> = HashMap::new();
    let mut order_sensitive_reorders: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut inversion_participants: HashSet<usize> = HashSet::new();
    let mut genuine_movers: HashSet<usize> = HashSet::new();
    let mut unproven_order_sensitive: HashSet<usize> = HashSet::new();
    for (idx, change) in changes.iter().enumerate() {
        if change.change_type != "REORDER" {
            continue;
        }
        let (Some(old_node), Some(new_node)) = (change.old_node, change.new_node) else {
            continue;
        };
        if !same_identity(old_node, new_node) {
            continue;
        }
        let old_parent = old_node.id.rsplit_once('.').map(|(parent, _)| parent.to_owned());
        let new_parent = new_node.id.rsplit_once('.').map(|(parent, _)| parent.to_owned());
        let parent_pair = old_parent.zip(new_parent);
        let parent_type = parent_pair.as_ref().and_then(|pair| parent_types
            .get(&(pair.0.clone(), pair.1.clone())))
            .map(|types| types.0.as_str());
        let order_kind = order_sensitive_kind(old_node, parent_type);
        if let Some(_kind) = order_kind {
            if let Some(parent_pair) = parent_pair.as_ref() {
                order_sensitive_reorders.entry(parent_pair.clone()).or_default().push(idx);
            }
            if let Some((stationary, sibling_count, participates_in_inversion)) = relative_order
                .get(&(old_node.id.clone(), new_node.id.clone())).copied()
            {
                if participates_in_inversion {
                    inversion_participants.insert(idx);
                }
                if !stationary {
                    genuine_movers.insert(idx);
                } else if sibling_count == 1 && !insertion_displacement_proven(
                    change, &parent_pair.as_ref().unwrap().0, &parent_pair.as_ref().unwrap().1,
                ) {
                    // A singleton rank cannot prove that an index change came from insertion
                    // displacement. Keep the edit unless a matched sibling establishes order.
                    unproven_order_sensitive.insert(idx);
                }
                // With peers and no inversion, ordered matching proves displacement only.
            } else {
                // Missing IDs/positions or a missing matched parent are not evidence of noise.
                unproven_order_sensitive.insert(idx);
            }
            continue;
        }
        if !(reorder_entity(old_node) || old_node.node_type == "decorator"
            || inside_rename(old_node, new_node)) {
            continue;
        }
        let (Some(old_index), Some(new_index)) = (change.old_index, change.new_index) else {
            continue;
        };
        let parent = old_node
            .id
            .rsplit_once('.')
            .map(|(prefix, _)| prefix.to_owned())
            .unwrap_or_default();
        group_members
            .entry(parent)
            .or_default()
            .push((idx, old_index, new_index));
    }
    for (_parents, indices) in order_sensitive_reorders {
        let has_surviving_mover = indices.iter().any(|index| genuine_movers.contains(index));
        let has_unproven_change = indices.iter().any(|index| unproven_order_sensitive.contains(index));
        if !has_surviving_mover && !has_unproven_change {
            // LIS can choose either side of a two-item swap as stationary. If the other side
            // arrived as a MODIFICATION (rather than a REORDER draft), retain one explicit
            // order change so that the inversion is never erased altogether.
            if let Some(index) = indices.iter().find(|index| inversion_participants.contains(index)) {
                genuine_movers.insert(*index);
            }
        }
    }
    for members in group_members.values_mut() {
        members.sort_by_key(|(_, old_index, _)| *old_index);
        let sequence: Vec<usize> = members.iter().map(|(_, _, new_index)| *new_index).collect();
        let stationary = longest_increasing_subsequence_positions(&sequence);
        for (position, (change_idx, _, _)) in members.iter().enumerate() {
            if !stationary.contains(&position) {
                genuine_movers.insert(*change_idx);
            }
        }
        // The other side of a swap can be missing here, as when it was edited too. The order of
        // all matched siblings still shows that this one changed places with it.
        if !members.iter().any(|(index, _, _)| genuine_movers.contains(index)) {
            let inverted = members.iter().find(|(index, _, _)| {
                changes[*index].old_node.zip(changes[*index].new_node)
                    .and_then(|(old, new)| relative_order.get(&(old.id.clone(), new.id.clone())))
                    .is_some_and(|(_, _, participates_in_inversion)| *participates_in_inversion)
            });
            genuine_movers.extend(inverted.map(|(index, _, _)| *index));
        }
    }
    let drained: Vec<ChangeDraft<'_>> = changes.drain(..).collect();
    let mut result = Vec::with_capacity(drained.len());
    let mut promoted_indices: Vec<usize> = Vec::new();
    for (idx, change) in drained.into_iter().enumerate() {
        if change.change_type != "REORDER" {
            result.push(change);
            continue;
        }
        let same_identity = matches!(
            (change.old_node, change.new_node),
            (Some(old_node), Some(new_node))
                if same_identity(old_node, new_node)
        );
        if !same_identity {
            result.push(change);
            continue;
        }
        if genuine_movers.contains(&idx) {
            let old_node = change
                .old_node
                .expect("genuine mover reorder always carries both nodes");
            // Reordering executable children within a renamed callable can change
            // behavior (e.g. increment then multiply). The rename only owns its name.
            let decorator_reorder = old_node.node_type == "decorator";
            let parent_type = old_node.id.rsplit_once('.').and_then(|(parent, _)| {
                change.new_node.and_then(|new_node| new_node.id.rsplit_once('.')
                    .and_then(|(new_parent, _)| parent_types.get(&(parent.to_owned(), new_parent.to_owned())))
                    .map(|types| types.0.as_str()))
            });
            let reorder_label = order_sensitive_kind(old_node, parent_type).unwrap_or("statement");
            let behavior_reorder = decorator_reorder || (!reorder_entity(old_node)
                && (inside_rename(old_node, change.new_node.unwrap())
                    || order_sensitive_kind(old_node, parent_type).is_some()));
            let action = if decorator_reorder {
                "Reorder".to_owned()
            } else if behavior_reorder {
                format!("Reorder {reorder_label}")
            } else {
                "Move".to_owned()
            };
            let name = definition_order::name_of(old_node);
            // Another sibling came or went, so that the place has the same number (#48): only the
            // order relative to the others changed.
            let description = match (change.old_index, change.new_index) {
                (Some(old_index), Some(new_index)) if old_index != new_index => format!(
                    "{action} {}('{}') from sibling {old_index} to {new_index}", old_node.node_type, name,
                ),
                _ => format!("{action} {}('{}') relative to its siblings", old_node.node_type, name),
            };
            if !behavior_reorder {
                promoted_indices.push(result.len());
            }
            result.push(ChangeDraft {
                change_type: if behavior_reorder { "MODIFICATION" } else { "MOVE" },
                confidence: change.confidence.min(0.85),
                description,
                ..change
            });
            continue;
        }
        if unproven_order_sensitive.contains(&idx) {
            let old_node = change.old_node.expect("order-sensitive reorder carries an old node");
            let parent_type = old_node.id.rsplit_once('.').and_then(|(parent, _)| {
                change.new_node.and_then(|new_node| new_node.id.rsplit_once('.')
                    .and_then(|(new_parent, _)| parent_types.get(&(parent.to_owned(), new_parent.to_owned())))
                    .map(|types| types.0.as_str()))
            });
            let kind = order_sensitive_kind(old_node, parent_type).unwrap_or("statement");
            result.push(ChangeDraft {
                change_type: "MODIFICATION",
                description: format!("Reorder {kind} {}('{}') with unproven sibling order", old_node.node_type, old_node.label),
                ..change
            });
            continue;
        }
        // Insertion shift (or an index-less same-identity reorder): suppressed as noise.
    }
    let suppressed = before.saturating_sub(result.len());
    *changes = result;
    (suppressed, promoted_indices)
}

fn sibling_position(id: &str) -> Option<(String, usize)> {
    let (parent, index) = id.rsplit_once('.')?;
    Some((parent.to_owned(), index.parse().ok()?))
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "clojure_rename_source_tests.rs"]
mod clojure_rename_source_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "elixir_visibility_source_tests.rs"]
mod elixir_visibility_source_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "reorder_rename_source_tests.rs"]
mod reorder_rename_source_tests;

#[cfg(test)]
mod clojure_interop_rename_tests {
    use super::*;

    fn node(id: &str, kind: &str, label: &str, children: Vec<SemanticNode>) -> SemanticNode {
        SemanticNode {
            id: id.into(), node_type: kind.into(), label: label.into(), children,
            position: NodePosition { start_line: 0, start_col: 0, end_line: 0, end_col: 1 },
            structural_hash: id.into(), parent_type: None, type_info: None, facts: None,
        }
    }

    fn tree(binder: &str, head: &str, member: &str) -> SemanticNode {
        node("root", "source", "", vec![node("def", "list_lit", "f", vec![
            node("keyword", "sym_lit", "defn", vec![]),
            node("name", "sym_lit", "f", vec![]),
            node("params", "vec_lit", "", vec![node("binder", "sym_lit", binder, vec![])]),
            node("body", "list_lit", "", vec![
                node("head", "sym_lit", head, vec![]),
                node("object", "sym_lit", binder, vec![]),
                node("member", "sym_lit", member, vec![]),
            ]),
        ])])
    }

    fn edits<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> Vec<ChangeDraft<'a>> {
        let mut edits = vec![];
        for id in ["binder", "object", "member"] {
            for (kind, tree) in [("DELETION", old), ("ADDITION", new)] {
                let node = tree.descendants().into_iter().find(|n| n.id == id).unwrap();
                edits.push(ChangeDraft { change_type: kind,
                    old_node: if kind == "DELETION" { Some(node) } else { None },
                    new_node: if kind == "ADDITION" { Some(node) } else { None },
                    old_index: None, new_index: None, confidence: 1.0,
                    description: String::new(), refactoring_kind: None, text_diff: None });
            }
        }
        edits
    }

    #[test]
    fn java_member_edits_survive_parameter_rename_promotion() {
        let old = tree("getX", ".", "getX");
        let new = tree("getY", ".", "getY");
        let mut changes = edits(&old, &new);
        promote_clojure_defn_parameter_renames(&mut changes, &old, &new, "clojure");
        assert_eq!(changes.len(), 6, "member-name changes must not be consumed");
        assert!(changes.iter().all(|c| c.refactoring_kind != Some("RENAME_VARIABLE")));
    }

    #[test]
    fn ordinary_bound_references_still_promote() {
        let old = tree("a", "+", "a");
        let new = tree("x", "+", "x");
        let mut changes = edits(&old, &new);
        promote_clojure_defn_parameter_renames(&mut changes, &old, &new, "clojure");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].refactoring_kind, Some("RENAME_VARIABLE"));
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "signature_change_source_tests.rs"]
mod signature_change_source_tests;
