//! Which nodes are definitions, for a change of their order.
//!
//! Two functions that change places are one move. That was reported only for the node types of
//! [`is_named_entity_type`], a list that other passes use too. A Rust `function_item`, a Java
//! class or a Haskell function was not in it: both reorders were dropped as noise, and the review
//! ended up incomplete, with no change named.
use crate::*;

/// What a grammar calls the things that a program defines, as the first word of a node type:
/// `struct_item`, `trait_definition`, `type_alias`.
const DEFINED_THINGS: &[&str] = &[
    "class", "data", "enum", "extension", "function", "impl", "instance", "interface", "method", "mixin",
    "module", "namespace", "newtype", "object", "procedure", "protocol", "record", "struct", "subroutine",
    "test", "trait", "type", "union",
];

/// How such a node type ends. `function_call` and `type_identifier` only use the thing.
const DEFINING_ENDINGS: &[&str] = &[
    "alias", "declaration", "definition", "family", "item", "spec", "specifier", "statement", "synonym", "type",
];

/// Whether `node` defines something under the name that is its label.
pub(crate) fn is_named_definition(node: &SemanticNode, language: &str) -> bool {
    if is_named_entity_type(&node.node_type) || definition_forms::defining_keyword(node, language).is_some() {
        return true;
    }
    // Go's `type First struct { … }` is a declaration around the definition with the name.
    if let ([only], true) = (node.children.as_slice(), node.node_type.ends_with("_declaration")) {
        if is_named_definition(only, language) {
            return true;
        }
    }
    let elixir_module = |node: &SemanticNode| {
        let keyword = node.children.first().map(|first| first.label.as_str());
        node.node_type == "call" && matches!(keyword, Some("defmodule" | "defprotocol" | "defimpl"))
    };
    if language == "elixir" && elixir_module(node) {
        return true;
    }
    names_a_thing(node)
}

/// Whether `node` is a function, a type or a module by its node type, with its name as the label.
pub(crate) fn names_a_thing(node: &SemanticNode) -> bool {
    if node.children.is_empty() || node.label.is_empty() || node.label == node.node_type {
        return false;
    }
    let node_type = node.node_type.to_lowercase();
    let defines = match node_type.split_once('_') {
        // `class`, `method`, `type`, and the `bind` of Haskell.
        None => DEFINED_THINGS.contains(&node_type.as_str()) || node_type == "bind",
        Some((thing, _)) => {
            DEFINED_THINGS.contains(&thing)
                && node_type.rsplit('_').next().is_some_and(|ending| DEFINING_ENDINGS.contains(&ending))
        }
    };
    anchor_is_entity(node) || defines
}

/// The label of a definition, or of the one that it wraps when it has no name of its own.
pub(crate) fn name_of(node: &SemanticNode) -> &str {
    match node.children.as_slice() {
        [only] if node.label == node.node_type && names_a_thing(only) => &only.label,
        _ => &node.label,
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "definition_order_source_tests.rs"]
mod definition_order_source_tests;
