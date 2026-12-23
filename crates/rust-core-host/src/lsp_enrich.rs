//! LSP hover-target collection (#100 S2 slice 3) — the tree-aware half of
//! `TypeEnricher` (`src/intentumdiff/lsp/enricher.py`), ported walk-for-walk. The generic
//! transport half (batch hover under a concurrency cap) lives in `crates/lsp-client`;
//! this module only decides WHERE to hover and WHICH node id receives each result.
//!
//! Semantics mirrored exactly:
//! - name-type leaves (`_NAME_TYPES`) hover at their own position, result under their id;
//! - declaration/parameter nodes (`_DECL_NODE_TYPES` / `_PARAM_NODE_TYPES`) hover at their
//!   first name-leaf descendant's position but store under the DECLARATION node's id — the
//!   node refactoring rules read `type_info` from;
//! - function and type declarations (any grammar, by the canonical vocabulary) hover at
//!   their directly-held name and store under the declaration's id;
//! - pre-order walk, result ids deduplicated (first occurrence wins).
//!
//! Works over the tree JSON (`serde_json::Value`) rather than the core's `SemanticNode`
//! struct so it accepts any tree the Python side holds (enriched or bare).

use serde_json::{json, Value};

const NAME_TYPES: [&str; 4] = ["function_name", "class_name", "variable_name", "method_name"];

const DECL_OR_PARAM_TYPES: [&str; 11] = [
    // _DECL_NODE_TYPES
    "assignment",
    "variable_declaration",
    "let_declaration",
    "const_declaration",
    "local_variable_declaration",
    "variable_declarator",
    // _PARAM_NODE_TYPES
    "parameter",
    "typed_parameter",
    "typed_identifier",
    "required_parameter",
    "optional_parameter",
];

/// Leaf name types accepted by the first-name-leaf walk (`_first_name_leaf`): the
/// name types plus the generic identifier spellings.
const LEAF_NAME_TYPES: [&str; 7] = [
    "function_name",
    "class_name",
    "variable_name",
    "method_name",
    "identifier",
    "name",
    "symbol",
];

fn node_type(node: &Value) -> &str {
    node.get("node_type").and_then(Value::as_str).unwrap_or("")
}

fn node_id(node: &Value) -> &str {
    node.get("id").and_then(Value::as_str).unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node.get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn is_leaf(node: &Value) -> bool {
    children(node).is_empty()
}

fn start_position(node: &Value) -> (u32, u32) {
    let position = node.get("position");
    let line = position
        .and_then(|p| p.get("start_line"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let col = position
        .and_then(|p| p.get("start_col"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    (line, col)
}

/// Leaf types that spell the declared name of a function or a type as a DIRECT child.
const DECLARED_NAME_TYPES: [&str; 6] = [
    "identifier",
    "name",
    "field_identifier",
    "property_identifier",
    "constant",
    "simple_identifier",
];

/// Whether `ty` declares a function or a type, in any grammar.
///
/// Asked of the canonical vocabulary's global table, so `function_definition` (Python),
/// `function_declaration` (Go), `function_item` (Rust) and `method_declaration` (Java) are one
/// answer. Real trees name these nodes this way; the `function_name` / `class_name` leaves in
/// [`NAME_TYPES`] are not emitted by any current parser, which left functions and classes
/// with no hover target at all (measured 2026-12-23: Go 0 targets, Python and Rust parameters
/// only).
fn declares_function_or_type(ty: &str) -> bool {
    matches!(
        intentumdiff_ast::categorize(ty, ""),
        intentumdiff_ast::Category::FunctionDeclaration | intentumdiff_ast::Category::ClassDeclaration
    )
}

/// Whether `ty` declares a parameter in a grammar [`DECL_OR_PARAM_TYPES`] does not list
/// (`parameter_declaration` in Go and C, `formal_parameter` in Java).
fn declares_parameter(ty: &str) -> bool {
    intentumdiff_ast::categorize(ty, "") == intentumdiff_ast::Category::ParameterDeclaration
}

/// The declared name of a function or type: a DIRECT child leaf that names it.
///
/// Direct children only. A Go method `func (s *Server) Run()` holds its receiver `s` deeper,
/// inside a parameter list, and a depth-first search would reach it before the method name -
/// the hover would then describe the receiver and be stored as the method's type.
///
/// A `type_identifier` is the name only of a TYPE declaration (a Rust struct, a TypeScript
/// class), and only when no plain name is present. On a function it is the return type:
/// Java `String message()` holds `type_identifier('String')` before `identifier('message')`,
/// and hovering it would describe `String` as the method. An `impl` block names the type it
/// extends, not itself, so it has no declared name here.
fn direct_name_leaf(node: &Value) -> Option<&Value> {
    let direct_leaf = |types: &[&str]| {
        children(node)
            .iter()
            .find(|child| is_leaf(child) && types.contains(&node_type(child)))
    };
    let ty = node_type(node);
    direct_leaf(&DECLARED_NAME_TYPES).or_else(|| {
        let names_a_type = intentumdiff_ast::categorize(ty, "") == intentumdiff_ast::Category::ClassDeclaration
            && !ty.contains("impl");
        names_a_type.then(|| direct_leaf(&["type_identifier"])).flatten()
    })
}

/// `_first_name_leaf`: the first LEAF descendant (children order, depth-first) whose
/// node_type is a name type. NB the walk inspects children only, never the node itself.
fn first_name_leaf<'a>(node: &'a Value) -> Option<&'a Value> {
    for child in children(node) {
        if is_leaf(child) && LEAF_NAME_TYPES.contains(&node_type(child)) {
            return Some(child);
        }
        if let Some(found) = first_name_leaf(child) {
            return Some(found);
        }
    }
    None
}

/// Collect `(result_id, line, UTF-8 byte column)` triples in pre-order.
/// Hosts must convert byte columns to their negotiated LSP position encoding.
pub fn collect_hover_targets(root: &Value) -> Vec<(String, u32, u32)> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut targets: Vec<(String, u32, u32)> = Vec::new();
    let mut stack: Vec<&Value> = vec![root];
    // Pre-order walk matching Python's `[root, *root.descendants()]`.
    while let Some(node) = stack.pop() {
        let id = node_id(node);
        if !seen.contains(id) {
            let ty = node_type(node);
            if NAME_TYPES.contains(&ty) && is_leaf(node) {
                seen.insert(id.to_owned());
                let (line, col) = start_position(node);
                targets.push((id.to_owned(), line, col));
            } else if declares_function_or_type(ty) {
                if let Some(leaf) = direct_name_leaf(node) {
                    seen.insert(id.to_owned());
                    let (line, col) = start_position(leaf);
                    targets.push((id.to_owned(), line, col));
                }
            } else if DECL_OR_PARAM_TYPES.contains(&ty) || declares_parameter(ty) {
                if let Some(leaf) = first_name_leaf(node) {
                    seen.insert(id.to_owned());
                    let (line, col) = start_position(leaf);
                    targets.push((id.to_owned(), line, col));
                }
            }
        }
        for child in children(node).iter().rev() {
            stack.push(child);
        }
    }
    targets
}

/// Prepare LSP hover positions for UTF-16 (the protocol default).
/// Invalid byte offsets fail explicitly instead of querying a different symbol.
pub fn collect_utf16_hover_targets(root: &Value, source: &str) -> Result<Vec<(String, u32, u32)>, String> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        for field in ["start_line", "start_col"] {
            let value = node.get("position").and_then(|p| p.get(field)).and_then(Value::as_u64)
                .ok_or_else(|| format!("hover tree requires unsigned {field}"))?;
            u32::try_from(value).map_err(|_| format!("hover {field} exceeds supported range"))?;
        }
        stack.extend(children(node));
    }
    let lines: Vec<&str> = source.split('\n').collect();
    collect_hover_targets(root).into_iter().map(|(id, line, byte_col)| {
        let source_line = lines.get(line as usize).ok_or_else(|| format!("hover line {line} is outside source"))?;
        let prefix = source_line.get(..byte_col as usize).ok_or_else(|| format!("hover byte column {byte_col} is not a source character boundary on line {line}"))?;
        let col = u32::try_from(prefix.encode_utf16().count()).map_err(|_| "hover UTF-16 column overflow".to_owned())?;
        Ok((id, line, col))
    }).collect()
}

pub(crate) fn collect_utf16_hover_targets_json_impl(tree_json: &str, source: &str) -> Result<String, String> {
    let root: Value = serde_json::from_str(tree_json).map_err(|e| e.to_string())?;
    let targets: Vec<Value> = collect_utf16_hover_targets(&root, source)?.into_iter()
        .map(|(id,line,col)| json!({"id":id,"line":line,"col":col})).collect();
    Ok(json!(targets).to_string())
}

pub(crate) fn collect_hover_targets_json_impl(tree_json: &str) -> Result<String, String> {
    let root: Value = serde_json::from_str(tree_json)
        .map_err(|e| format!("invalid semantic tree json: {e}"))?;
    let triples: Vec<Value> = collect_hover_targets(&root)
        .into_iter()
        .map(|(id, line, col)| json!({"id": id, "line": line, "col": col}))
        .collect();
    Ok(Value::Array(triples).to_string())
}

/// Attach host-observed LSP type metadata to a parsed tree, retaining all other
/// node fields. This structural operation is owned by Rust; the Python host
/// only fetches hover results and marshals the id-to-type DTO.
fn attach_type_map_node(
    node: &mut Value,
    types: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let object = node.as_object_mut().ok_or("semantic tree node must be an object")?;
    let id = object.get("id").and_then(Value::as_str)
        .ok_or("semantic tree node must have a string id")?.to_owned();
    if let Some(type_info) = types.get(&id) {
        object.insert("type_info".to_owned(), Value::String(type_info.clone()));
    }
    let children = object.get_mut("children").and_then(Value::as_array_mut)
        .ok_or("semantic tree node must contain a children array")?;
    for child in children {
        attach_type_map_node(child, types)?;
    }
    Ok(())
}

/// Pure-Rust C ABI contract for applying external LSP type-map DTOs.
/// Missing/invalid tree or type-map data errors instead of silent enrichment loss.
pub(crate) fn attach_type_map_json_impl(
    tree_json: &str,
    type_map_json: &str,
) -> Result<String, String> {
    let mut tree: Value = serde_json::from_str(tree_json)
        .map_err(|e| format!("invalid semantic tree JSON: {e}"))?;
    let types: std::collections::BTreeMap<String, String> = serde_json::from_str(type_map_json)
        .map_err(|e| format!("invalid LSP type map JSON: {e}"))?;
    attach_type_map_node(&mut tree, &types)?;
    serde_json::to_string(&tree).map_err(|e| format!("cannot serialize enriched tree: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str, node_type: &str, line: u32, col: u32) -> Value {
        json!({
            "id": id, "node_type": node_type, "label": id,
            "position": {"start_line": line, "start_col": col, "end_line": line, "end_col": col},
            "structural_hash": "h", "children": [],
        })
    }

    fn parent(id: &str, node_type: &str, children: Vec<Value>) -> Value {
        json!({
            "id": id, "node_type": node_type, "label": id,
            "position": {"start_line": 0, "start_col": 0, "end_line": 9, "end_col": 0},
            "structural_hash": "h", "children": children,
        })
    }

    #[test]
    fn a_function_or_type_declaration_is_hovered_at_its_own_name() {
        // Go `func (s *Server) Run(port int)`: the receiver `s` comes first in the source but
        // sits inside a parameter list, so the method's own name is what is hovered.
        let tree = parent("root", "source_file", vec![
            parent("fn", "function_declaration", vec![leaf("fn.name", "identifier", 0, 5)]),
            parent("method", "method_declaration", vec![
                parent("recv", "parameter_list", vec![
                    parent("recv.p", "parameter_declaration", vec![leaf("recv.s", "identifier", 2, 6)]),
                ]),
                leaf("method.name", "field_identifier", 2, 17),
            ]),
            parent("st", "struct_item", vec![leaf("st.name", "type_identifier", 4, 7)]),
            parent("py", "function_definition", vec![leaf("py.name", "identifier", 6, 4)]),
        ]);
        let targets = collect_hover_targets(&tree);
        assert_eq!(
            targets,
            vec![
                ("fn".to_owned(), 0, 5),
                ("method".to_owned(), 2, 17),
                // The receiver is a parameter in its own right, hovered at its own name.
                ("recv.p".to_owned(), 2, 6),
                ("st".to_owned(), 4, 7),
                ("py".to_owned(), 6, 4),
            ]
        );
    }

    #[test]
    fn a_return_type_is_not_taken_for_the_function_name() {
        // Java `String message()`: the return type is a direct child and comes first.
        let java = parent("root", "program", vec![parent("m", "method_declaration", vec![
            leaf("m.ret", "type_identifier", 0, 11),
            leaf("m.name", "identifier", 0, 18),
        ])]);
        assert_eq!(collect_hover_targets(&java), vec![("m".to_owned(), 0, 18)]);
        // C++ `Foo bar()`: the name is inside a declarator, so only the return type is a
        // direct leaf. No target, rather than describing `Foo` as the function.
        let cpp = parent("root", "translation_unit", vec![parent("f", "function_definition", vec![
            leaf("f.ret", "type_identifier", 0, 0),
            parent("f.decl", "function_declarator", vec![leaf("f.name", "identifier", 0, 4)]),
        ])]);
        assert!(collect_hover_targets(&cpp).is_empty());
        // A type declaration is named by its type identifier; an impl block is not.
        let rust = parent("root", "source_file", vec![
            parent("s", "struct_item", vec![leaf("s.name", "type_identifier", 0, 7)]),
            parent("i", "impl_item", vec![leaf("i.trait", "type_identifier", 2, 5)]),
        ]);
        assert_eq!(collect_hover_targets(&rust), vec![("s".to_owned(), 0, 7)]);
    }

    #[test]
    fn a_declaration_with_no_directly_held_name_is_not_guessed() {
        // An anonymous function has no name child; a name deeper inside it belongs to
        // something else and must not be reported as the function's.
        let tree = parent("root", "source_file", vec![parent("anon", "function_declaration", vec![
            parent("body", "block", vec![leaf("inner", "identifier", 1, 4)]),
        ])]);
        assert!(collect_hover_targets(&tree).is_empty());
    }

    #[test]
    fn type_map_attachment_preserves_tree_and_nested_duplicate_ids() {
        let tree = parent("root", "module", vec![
            leaf("dup", "identifier", 0, 0),
            parent("nested", "block", vec![
                leaf("dup", "identifier", 1, 0),
                leaf("untouched", "identifier", 1, 4),
            ]),
        ]);
        let payload = attach_type_map_json_impl(
            &tree.to_string(),
            r#"{"dup":"str | None","missing":"never used","root":"module"}"#,
        ).unwrap();
        let updated: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(updated["type_info"], "module");
        assert_eq!(updated["children"][0]["type_info"], "str | None");
        assert_eq!(updated["children"][1]["children"][0]["type_info"], "str | None");
        assert_eq!(updated["children"][1]["children"][1].get("type_info"), None);
        assert_eq!(updated["children"][0]["position"], tree["children"][0]["position"]);
        assert_eq!(updated["children"][1]["children"][1], tree["children"][1]["children"][1]);
    }

    #[test]
    fn type_map_attachment_accepts_empty_map_without_mutation() {
        let tree = parent("root", "module", vec![leaf("v", "identifier", 0, 0)]);
        let payload = attach_type_map_json_impl(&tree.to_string(), "{}").unwrap();
        assert_eq!(serde_json::from_str::<Value>(&payload).unwrap(), tree);
    }

    #[test]
    fn type_map_attachment_rejects_invalid_payloads() {
        let tree = parent("root", "module", vec![]);
        assert!(attach_type_map_json_impl(&tree.to_string(), r#"{"root":null}"#).is_err());
        assert!(attach_type_map_json_impl(&tree.to_string(), "[]").is_err());
        assert!(attach_type_map_json_impl("not-json", "{}").is_err());
        assert!(attach_type_map_json_impl(r#"{"id":"root","children":[123]}"#, "{}").is_err());
        assert!(attach_type_map_json_impl(r#"{"id":"root"}"#, "{}").is_err());
    }

    #[test]
    fn name_leaves_hover_at_their_own_position() {
        let root = parent("m", "module", vec![leaf("f", "function_name", 3, 4)]);
        assert_eq!(collect_hover_targets(&root), vec![("f".to_owned(), 3, 4)]);
    }

    #[test]
    fn generic_identifiers_and_non_name_leaves_are_not_targets() {
        let root = parent(
            "m",
            "module",
            vec![leaf("i", "identifier", 1, 0), leaf("s", "string", 2, 0)],
        );
        assert!(collect_hover_targets(&root).is_empty());
    }

    #[test]
    fn declaration_hovers_at_name_leaf_but_stores_under_the_declaration_id() {
        let root = parent(
            "m",
            "module",
            vec![parent(
                "a1",
                "assignment",
                vec![leaf("v", "identifier", 5, 2), leaf("lit", "integer", 5, 6)],
            )],
        );
        assert_eq!(collect_hover_targets(&root), vec![("a1".to_owned(), 5, 2)]);
    }

    #[test]
    fn declaration_without_a_name_leaf_is_skipped() {
        let root = parent(
            "m",
            "module",
            vec![parent("a1", "assignment", vec![leaf("lit", "integer", 5, 6)])],
        );
        assert!(collect_hover_targets(&root).is_empty());
    }

    #[test]
    fn non_leaf_name_types_are_not_own_position_targets() {
        // A function_name with children is not a leaf → not hovered directly.
        let root = parent(
            "m",
            "module",
            vec![parent("fn", "function_name", vec![leaf("x", "noise", 0, 0)])],
        );
        assert!(collect_hover_targets(&root).is_empty());
    }

    #[test]
    fn duplicate_result_ids_are_collected_once_in_preorder() {
        let root = parent(
            "m",
            "module",
            vec![
                leaf("dup", "function_name", 1, 0),
                leaf("dup", "function_name", 2, 0),
                parent(
                    "p1",
                    "typed_parameter",
                    vec![leaf("pn", "name", 4, 8)],
                ),
            ],
        );
        assert_eq!(
            collect_hover_targets(&root),
            vec![("dup".to_owned(), 1, 0), ("p1".to_owned(), 4, 8)]
        );
    }
}
