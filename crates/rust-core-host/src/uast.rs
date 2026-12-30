//! Bridge from the engine's `CstNode` to the canonical AST (#9).
//!
//! # Why the core normalises, not the plugins
//!
//! The obvious design is for parser plugins to emit UAST directly. It is also the expensive
//! one: what a plugin emits is fixed by the WIT contract, so changing it means rebuilding
//! and re-certifying all 69 components and re-pinning every registry checksum. The
//! 2026-08-04 rebrand did that accidentally and produced 637 failures whose symptom named
//! the wrong layer entirely.
//!
//! Normalising here gets the same canonical tree with none of that blast radius: the plugin
//! ABI is untouched, and a component certified last month still works.
//!
//! # What this buys
//!
//! `derive_node_facts` and friends currently ask "is this node type one of these forty
//! strings?" in a dozen places. Those predicates ARE a canonical vocabulary — just an
//! implicit one, re-derived per question. Going through UAST makes it explicit and shared,
//! and gives roles (`Negated`, `EarlyExit`) that no amount of node-type matching can reach.

use intentumdiff_ast::declarations::Position;
use intentumdiff_ast::{PositionedTree, SourceTree, Span};

use crate::CstNode;

impl SourceTree for CstNode {
    fn node_type(&self) -> &str {
        &self.node_type
    }

    fn span(&self) -> Span {
        // CstNode carries LINE/COLUMN, not byte offsets, so the byte fields stay zero.
        // Populating them with line numbers would be worse than leaving them empty: a
        // consumer slicing source by `start_byte` would silently read the wrong region.
        Span {
            start_byte: 0,
            end_byte: 0,
            start_row: self.start_line,
            end_row: self.end_line,
        }
    }

    fn children(&self) -> Vec<&Self> {
        self.children.iter().collect()
    }

    fn token(&self) -> Option<&str> {
        // Empty text means "this node has no token of its own" (an interior node), which is
        // not the same as an empty-string token. Returning Some("") would make every
        // interior node look like it carried a value.
        if self.text.is_empty() {
            None
        } else {
            Some(self.text.as_str())
        }
    }
}

/// Rows from 0 and columns in UTF-8 bytes from 0, as both of the engine's trees have them.
impl PositionedTree for CstNode {
    fn position(&self) -> Position {
        Position {
            start_line: self.start_line,
            start_col: self.start_col,
            end_line: self.end_line,
            end_col: self.end_col,
        }
    }
}

impl PositionedTree for SemanticNode {
    fn position(&self) -> Position {
        let at = &self.position;
        Position {
            start_line: at.start_line,
            start_col: at.start_col,
            end_line: at.end_line,
            end_col: at.end_col,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use intentumdiff_ast::{normalize, Category, Role};

    fn cst(node_type: &str, text: &str, children: Vec<CstNode>) -> CstNode {
        CstNode {
            node_type: node_type.to_owned(),
            named: true,
            text: text.to_owned(),
            start_line: 1,
            start_col: 0,
            end_line: 1,
            end_col: 1,
            children,
            operator: String::new(),
        }
    }
    fn leaf(node_type: &str) -> CstNode {
        cst(node_type, "", vec![])
    }

    #[test]
    fn a_cst_normalises_into_canonical_categories() {
        let tree = cst(
            "module",
            "",
            vec![cst(
                "function_definition",
                "",
                vec![cst("block", "", vec![leaf("return_statement")])],
            )],
        );
        let u = normalize(&tree, "python");
        assert_eq!(u.category, Category::File);
        let f = u.find(Category::FunctionDeclaration).expect("a function");
        assert!(f.find(Category::Return).is_some());
    }

    #[test]
    fn a_guard_clause_in_a_real_cst_gets_its_roles() {
        // The payoff: roles that node-type matching cannot reach, derived from the tree the
        // engine already has, with no plugin change.
        //
        //     def f(x):
        //         if not x: return None
        //         work(x)
        let tree = cst(
            "module",
            "",
            vec![cst(
                "function_definition",
                "",
                vec![cst(
                    "block",
                    "",
                    vec![
                        cst(
                            "if_statement",
                            "",
                            vec![
                                cst("not_operator", "not", vec![leaf("identifier")]),
                                cst("block", "", vec![leaf("return_statement")]),
                            ],
                        ),
                        leaf("call"),
                    ],
                )],
            )],
        );
        let u = normalize(&tree, "python");
        let cond = u.find(Category::Conditional).expect("a conditional");
        assert!(cond.has_role(Role::Negated), "roles={:?}", cond.roles);
        let ret = cond.find(Category::Return).expect("a return");
        assert!(ret.has_role(Role::EarlyExit), "roles={:?}", ret.roles);
    }

    #[test]
    fn interior_nodes_carry_no_token() {
        // Empty text is "no token", not an empty token — otherwise every interior node
        // would look like it held a value.
        let interior = cst("block", "", vec![]);
        assert_eq!(interior.token(), None);
        let literal = cst("string", "\"hello\"", vec![]);
        assert_eq!(literal.token(), Some("\"hello\""));
    }

    #[test]
    fn line_positions_survive_the_bridge() {
        let mut node = leaf("identifier");
        node.start_line = 42;
        node.end_line = 43;
        let s = node.span();
        assert_eq!(s.start_row, 42);
        assert_eq!(s.end_row, 43);
    }
}

// ============ UAST-derived structural facts (#9) ============
// The existing fact vocabulary answers "what does this function CONTAIN?" — has_loop,
// has_conditional, call_count. It cannot answer "how is it ARRANGED?", and arrangement is
// usually where the intent is:
//
//     if not x: return None      guard clause: reject and leave
//     if x: do_work()            wrapped body: same flags, different meaning
//
// Both are has_conditional + a call. Roles separate them, and roles come from UAST.
//
// Same privacy contract as every other fact: flags and counts, never a name or a value.

use intentumdiff_ast::{normalize, Category, Role, UastNode};
use serde_json::{json, Value};

/// Count nodes of a category that carry a role.
fn count_with_role(root: &UastNode, category: Category, role: Role) -> usize {
    std::iter::once(root)
        .chain(root.descendants())
        .filter(|n| n.category == category && n.has_role(role))
        .count()
}

/// True when a negated conditional contains an early return — the guard-clause shape.
///
/// Both halves are required. A negated condition alone is just a branch; an early return
/// alone is a plain short-circuit. It is the pair that means "reject this input and leave",
/// which is what an explainer wants to say.
fn has_guard_clause(root: &UastNode) -> bool {
    std::iter::once(root)
        .chain(root.descendants())
        .filter(|n| n.category == Category::Conditional && n.has_role(Role::Negated))
        .any(|cond| {
            std::iter::once(cond)
                .chain(cond.descendants())
                .any(|d| d.category == Category::Return && d.has_role(Role::EarlyExit))
        })
}

/// Structural facts a node-type predicate cannot reach, derived via the canonical AST.
///
/// Returns None when nothing structural was found, so a trivial function does not pay for
/// an all-false fact bag.
pub(crate) fn uast_structural_facts(node: &CstNode, language: &str) -> Option<Value> {
    let uast = normalize(node, language);

    let guard = has_guard_clause(&uast);
    let early_exits = count_with_role(&uast, Category::Return, Role::EarlyExit);
    let negated = count_with_role(&uast, Category::Conditional, Role::Negated);

    if !guard && early_exits == 0 && negated == 0 {
        return None;
    }
    let mut facts = serde_json::Map::new();
    if guard {
        facts.insert("has_guard_clause".to_owned(), json!(true));
    }
    if early_exits > 0 {
        facts.insert("early_exit_count".to_owned(), json!(early_exits));
    }
    if negated > 0 {
        facts.insert("negated_condition_count".to_owned(), json!(negated));
    }
    Some(Value::Object(facts))
}

#[cfg(test)]
mod structural_fact_tests {
    use super::*;

    fn cst2(node_type: &str, text: &str, children: Vec<CstNode>) -> CstNode {
        CstNode {
            node_type: node_type.to_owned(),
            named: true,
            text: text.to_owned(),
            start_line: 1,
            start_col: 0,
            end_line: 1,
            end_col: 1,
            children,
            operator: String::new(),
        }
    }
    fn l2(t: &str) -> CstNode {
        cst2(t, "", vec![])
    }

    /// `if not x: return None` followed by real work.
    fn guard_fn() -> CstNode {
        cst2("function_definition", "", vec![cst2("block", "", vec![
            cst2("if_statement", "", vec![
                cst2("not_operator", "not", vec![l2("identifier")]),
                cst2("block", "", vec![l2("return_statement")]),
            ]),
            l2("call"),
        ])])
    }

    /// `if x: do_work()` — same flags under the old vocabulary, different meaning.
    fn wrapped_fn() -> CstNode {
        cst2("function_definition", "", vec![cst2("block", "", vec![
            cst2("if_statement", "", vec![
                l2("identifier"),
                cst2("block", "", vec![l2("call")]),
            ]),
        ])])
    }

    #[test]
    fn a_guard_clause_is_recognised() {
        let f = uast_structural_facts(&guard_fn(), "python").expect("facts");
        assert_eq!(f["has_guard_clause"], true);
        assert_eq!(f["early_exit_count"], 1);
        assert_eq!(f["negated_condition_count"], 1);
    }

    #[test]
    fn a_wrapped_body_is_not_a_guard_clause() {
        // THE distinction the flat fact bag could not make. Both functions are
        // has_conditional + a call; only the arrangement differs.
        assert!(
            uast_structural_facts(&wrapped_fn(), "python").is_none(),
            "a wrapped body has no guard, no early exit and no negation"
        );
    }

    #[test]
    fn both_halves_are_required_for_a_guard() {
        // An early return WITHOUT negation is a short-circuit, not a guard: `if x: return`
        // then more code. It should report the early exit but claim no guard.
        let short_circuit = cst2("function_definition", "", vec![cst2("block", "", vec![
            cst2("if_statement", "", vec![
                l2("identifier"),
                cst2("block", "", vec![l2("return_statement")]),
            ]),
            l2("call"),
        ])]);
        let f = uast_structural_facts(&short_circuit, "python").expect("facts");
        assert_eq!(f["early_exit_count"], 1);
        assert!(f.get("has_guard_clause").is_none(), "no negation, so no guard");
    }

    #[test]
    fn facts_carry_no_names_or_values() {
        // Same privacy contract as every other fact: flags and counts only.
        let mut f = guard_fn();
        f.children[0].children[1].text = "charge_customer_card".to_owned();
        let rendered = uast_structural_facts(&f, "python").expect("facts").to_string();
        assert!(!rendered.contains("charge"), "leaked a token: {rendered}");
    }
}

// ============ Cross-language structural facts (#9) ============
// Non-Python languages parse via Wasm and reach the fact pass as a PRUNED SemanticNode
// tree, never a CST. SEMANTIC_TYPES carries statements and definitions only — no
// `not_operator`, no `unary_expression`, no `comparison_operator` — so negation is gone
// before we ever see the tree.
//
// That splits what is honestly derivable:
//
//   EarlyExit  YES. Tail position is pure structure: does anything follow this return?
//              Pruning removes operators, not statement ORDER.
//   Negated    NO. The operator is gone. Not "false" — UNOBSERVABLE.
//
// The distinction is the whole point of this module. Emitting `has_guard_clause: false`
// for Java would read as "there is no guard clause" when it actually means "this pipeline
// cannot tell". An explainer would then confidently describe a guard as a plain branch.
// Absence of a fact is honest; a false fact is not.

use crate::SemanticNode;

impl SourceTree for SemanticNode {
    fn node_type(&self) -> &str {
        &self.node_type
    }

    fn span(&self) -> Span {
        Span {
            start_byte: 0,
            end_byte: 0,
            start_row: self.position.start_line,
            end_row: self.position.end_line,
        }
    }

    fn children(&self) -> Vec<&Self> {
        self.children.iter().collect()
    }

    // No token(): a SemanticNode's label is a DERIVED display string, not source text.
    // Handing it to negation detection would compare against something the grammar never
    // produced, so the default None is the correct answer rather than a missing feature.
}

/// Structural facts derivable from a pruned semantic tree — every language.
///
/// Deliberately narrower than [`uast_structural_facts`]: only what survives pruning. See
/// the module note above for why `has_guard_clause` is omitted rather than reported false.
pub(crate) fn uast_structural_facts_pruned(node: &SemanticNode, language: &str) -> Option<Value> {
    let uast = normalize(node, language);
    let early_exits = count_with_role(&uast, Category::Return, Role::EarlyExit);
    if early_exits == 0 {
        return None;
    }
    Some(json!({ "early_exit_count": early_exits }))
}

/// The canonical kind of a node, as a stable lower-case name, or None when the vocabulary
/// has no honest answer for it.
///
/// Explicit rather than derived from `Debug`: this string is a wire value that hosts
/// validate, so a renamed enum variant upstream must not silently rename it.
fn construct_kind_name(category: Category) -> Option<&'static str> {
    Some(match category {
        Category::FunctionDeclaration => "function",
        Category::ClassDeclaration => "class",
        Category::Conditional => "conditional",
        Category::Loop => "loop",
        Category::Return => "return",
        Category::TryBlock => "try",
        Category::Call => "call",
        Category::Assignment => "assignment",
        Category::Mapping => "mapping",
        Category::Sequence => "sequence",
        Category::KeyValuePair => "key_value",
        Category::Literal => "literal",
        Category::Element => "element",
        Category::Attribute => "attribute",
        Category::Section => "section",
        Category::Paragraph => "paragraph",
        Category::ListItem => "list_item",
        Category::CodeBlock => "code_block",
        Category::Query => "query",
        Category::Clause => "clause",
        Category::File => "file",
        Category::Identifier => "identifier",
        Category::TypeReference => "type",
        Category::Import => "import",
        Category::ParameterDeclaration => "parameter",
        Category::Switch => "switch",
        Category::Throw => "throw",
        Category::UnaryOperation => "unary_operation",
        Category::BinaryOperation => "binary_operation",
        Category::Comparison => "comparison",
        Category::LogicalOperation => "logical_operation",
        Category::CatchClause => "catch",
        Category::FinallyClause => "finally",
        Category::Break => "break",
        Category::Continue => "continue",
        Category::Yield => "yield",
        Category::Await => "await",
        Category::Assertion => "assertion",
        Category::MemberAccess => "member_access",
        Category::IndexAccess => "index_access",
        Category::Cast => "cast",
        Category::Annotation => "annotation",
        Category::Comment => "comment",
        Category::ResourceBlock => "resource",
        Category::Heading => "heading",
        Category::Text => "text",
        // `Unknown`, and any category a later vocabulary adds before this table names it.
        _ => return None,
    })
}

/// Canonical kind of a grammar node type in `language`: `call`, `assignment`, `parameter`.
pub(crate) fn construct_kind(node_type: &str, language: &str) -> Option<&'static str> {
    construct_kind_name(intentumdiff_ast::categorize(node_type, language))
}

/// [`construct_kind`] of a node that may be the place of a change, named by its label.
///
/// A function without a name is no place: Go labels `func(n int) int` with its return type, so an
/// edit in it read "in function 'Outer.int'".
pub(crate) fn place_kind(node_type: &str, language: &str) -> Option<&'static str> {
    const NAMELESS: &[&str] = &["func_literal", "anonymous_function", "anonymous_method_expression", "anon_fn_lit"];
    construct_kind(node_type, language).filter(|_| !NAMELESS.contains(&node_type))
}

/// Add `construct_kind` to the facts of each change's own old and new node.
///
/// Most reported changes are edits inside a body - a call, an assignment, an operand - and
/// carry no facts at all, because facts are derived for definitions and containers. The
/// canonical vocabulary can at least say WHAT KIND of thing changed, in the same words for
/// every language, where the description can only show the grammar's own node type.
///
/// Only the changed node is annotated, not its subtree: the cost stays proportional to the
/// number of changes, and a host does not pay for a fact bag on every identifier.
///
/// Same privacy contract as every other fact: an enum, never a name or a value. Absent
/// rather than `"unknown"` when the vocabulary has no category - see `SPEC.md` in
/// intentumdiff-ast, "lossy is allowed, lying is not".
pub(crate) fn annotate_construct_kinds(changes: &mut [Value], language: &str) {
    annotate_construct_kinds_traced(changes, language, crate::facts_trace_enabled());
}

/// [`annotate_construct_kinds`] with tracing explicit, so both arms are testable without the
/// process-wide flag.
fn annotate_construct_kinds_traced(changes: &mut [Value], language: &str, trace: bool) {
    for change in changes {
        for side in ["old_node", "new_node"] {
            let Some(node) = change.get_mut(side).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(kind) = node.get("node_type").and_then(Value::as_str).and_then(|node_type| {
                // Some grammars declare with a macro call (Elixir `def add(a, b)` is a
                // `call`), so the word the node starts with decides what it is.
                let head = node
                    .get("children")
                    .and_then(|children| children.get(0))
                    .and_then(|first| first.get("label"))
                    .and_then(Value::as_str);
                match head {
                    Some(head) => construct_kind_name(intentumdiff_ast::categorize_with_head(
                        node_type, language, head,
                    )),
                    None => construct_kind(node_type, language),
                }
            }) else {
                continue;
            };
            match node.get_mut("facts").and_then(Value::as_object_mut) {
                Some(facts) => {
                    // A bag that round-tripped through a host model carries every key, the
                    // unanswered ones as null. A null is "not answered", so it is filled;
                    // only a real value is left alone.
                    if facts.get("construct_kind").is_none_or(Value::is_null) {
                        facts.insert("construct_kind".to_owned(), json!(kind));
                    }
                }
                None => {
                    node.insert("facts".to_owned(), json!({ "construct_kind": kind }));
                }
            }
            // Provenance, under INTENTUMDIFF_TRACE_FACTS only: a fact bag must be able to say
            // which pass wrote it. Appended, so a bag the fact passes also filled reads
            // `cst,enrich(...);kind`, and one this pass alone created reads `kind`.
            if trace {
                if let Some(facts) = node.get_mut("facts").and_then(Value::as_object_mut) {
                    let marker = match facts.get("facts_trace").and_then(Value::as_str) {
                        Some(previous) => format!("{previous};kind"),
                        None => "kind".to_owned(),
                    };
                    facts.insert("facts_trace".to_owned(), json!(marker));
                }
            }
        }
    }
}

/// The kind to show in a description in place of a grammar node type, if it reads at least
/// as well.
///
/// Narrower than [`construct_kind`] on purpose. A description is what a reviewer reads, so a
/// kind replaces the grammar's word only where it loses nothing:
///
/// - `preproc_include` -> `import`, `method_declaration` -> `function`,
///   `formal_parameter` -> `parameter`, `binary_expression` -> `binary_operation`: the kind is
///   the plainer word for the same thing.
/// - `string_literal` -> `literal` would drop "string"; `variable_declaration` ->
///   `assignment` would call a declaration an assignment; `select_item` -> `clause` and
///   `rule_set` -> `mapping` are vaguer than the grammar. Those keep the grammar's word.
fn description_kind(node_type: &str, language: &str) -> Option<&'static str> {
    let category = intentumdiff_ast::categorize(node_type, language);
    let readable = matches!(
        category,
        Category::FunctionDeclaration
            | Category::ClassDeclaration
            | Category::Conditional
            | Category::Loop
            | Category::Return
            | Category::TryBlock
            | Category::Call
            | Category::Import
            | Category::ParameterDeclaration
            | Category::Switch
            | Category::Throw
            | Category::UnaryOperation
            | Category::BinaryOperation
            | Category::Comparison
            | Category::LogicalOperation
            | Category::Heading
    );
    if !readable {
        return None;
    }
    // The vocabulary is allowed to be lossy; a description is not. Keep the grammar's word
    // where the kind would say something the source does not:
    // - an interface, struct, enum or trait is a "class" to the vocabulary, not to a reader;
    // - an include that the vocabulary does not call an import is left to its own kind;
    // - `command`, `method`, `procedure` and `operation` are already plain words, and the
    //   language's own (Q# has both `function` and `operation`).
    let faithful = match category {
        Category::ClassDeclaration => node_type.contains("class"),
        Category::Import => {
            node_type.contains("import") || node_type == "preproc_include" || node_type.starts_with("use_")
        }
        // SCSS has `@function` as well as `@mixin`, so a mixin is not shown as a function.
        // And `async` is more than a function: turning one into the other reads as such.
        Category::FunctionDeclaration if node_type.contains("mixin") || node_type == "async_function_def" => false,
        // A grammar's keyword is as plain as it gets: Ruby's `else` is not "a condition".
        _ => !matches!(
            node_type,
            "command" | "method" | "procedure" | "operation" | "form" | "if" | "unless" | "elsif" | "else"
                | "while" | "until" | "for" | "case" | "begin" | "try"
        ),
    };
    if !faithful {
        return None;
    }
    construct_kind_name(category).filter(|kind| *kind != node_type)
}

/// Rewrite every `node_type('label')` in `description` to `kind('label')` where
/// [`description_kind`] has a plainer word, leaving quoted labels untouched.
///
/// Everything outside a label is the engine's own wording, so an identifier there that is
/// directly followed by `(` and an opening quote is a node type: the changed node, its
/// parent, or a container named further up (`... in method_declaration('add')`). All of them
/// are rewritten, so one description never mixes the two vocabularies.
///
/// A label is source text and may itself contain `call_expression('x')`; rewriting inside it
/// would misquote the user's code. Labels are written `'...'` (or `"..."` by `{:?}`), so the
/// scan tracks whether it is inside one.
fn plain_description(description: &str, language: &str) -> String {
    let bytes = description.as_bytes();
    let mut out = String::with_capacity(description.len());
    let mut quote: Option<u8> = None;
    let mut after_paren = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            // A label holds source text, which may contain quotes of its own, so a quote
            // closes it only where the engine's own wording resumes: see `label_ends`.
            if b == q && label_ends(&description[i + 1..], after_paren) {
                quote = None;
            }
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
            after_paren = i > 0 && bytes[i - 1] == b'(';
        } else if is_ident_byte(b) && (i == 0 || !is_ident_byte(bytes[i - 1])) {
            let end = i + bytes[i..].iter().take_while(|b| is_ident_byte(**b)).count();
            let opens_label = bytes.get(end) == Some(&b'(')
                && matches!(bytes.get(end + 1), Some(b'\'' | b'"'));
            let word = &description[i..end];
            match description_kind(word, language).filter(|_| opens_label) {
                Some(kind) => out.push_str(kind),
                None => out.push_str(word),
            }
            i = end;
            continue;
        }
        // Copy one whole character, not one byte: labels are arbitrary UTF-8.
        let ch_len = description[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&description[i..i + ch_len]);
        i += ch_len;
    }
    if quote.is_some() {
        // The scan ended inside a label, so it misread where one closed. Change nothing.
        return description.to_owned();
    }
    out
}

/// Whether a label's closing quote has just been passed, given the text after the quote.
///
/// A label is the user's source and can contain any quote (`'print("dogs' x')`), so a quote
/// alone does not close it. It closes only where the engine's wording resumes: at the end of
/// the description or before one of the connectors the engine writes between parts. A label
/// written as `type('label')` must also be followed by its `)`. Text this does not recognise
/// stays inside the label, which costs a rewording and never changes quoted source.
pub(crate) fn label_ends(rest: &str, after_paren: bool) -> bool {
    let rest = if after_paren {
        match rest.strip_prefix(')') {
            Some(rest) => rest,
            None => return false,
        }
    } else {
        rest
    };
    rest.is_empty()
        || [" -> ", " in ", " to ", " by ", " from ", " relative to ", ": ", ", ", "; "]
            .iter()
            .any(|connector| rest.starts_with(connector))
}

pub(crate) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Name the kind of thing a description is about, in place of the grammar's node type.
///
/// `Insert -> preproc_include('<stdbool.h>')` becomes `Insert -> import('<stdbool.h>')`.
/// See [`description_kind`] for which kinds are used and [`plain_description`] for why
/// labels are left alone.
pub(crate) fn name_kinds_in_descriptions(changes: &mut [Value], language: &str) {
    for change in changes {
        let Some(original) = change.get("description").and_then(Value::as_str) else {
            continue;
        };
        let description = plain_description(original, language);
        if description != original {
            change["description"] = json!(description);
        }
    }
}

#[cfg(test)]
mod description_kind_tests {
    use super::*;

    fn described(description: &str, old_type: Option<&str>, new_type: Option<&str>, language: &str) -> String {
        let node = |t: &str| json!({"id": "0", "node_type": t, "label": "x", "children": []});
        let mut c = json!({"change_type": "MODIFICATION", "description": description});
        if let Some(t) = old_type {
            c["old_node"] = node(t);
        }
        if let Some(t) = new_type {
            c["new_node"] = node(t);
        }
        let mut changes = vec![c];
        name_kinds_in_descriptions(&mut changes, language);
        changes[0]["description"].as_str().unwrap().to_owned()
    }

    #[test]
    fn a_grammar_term_becomes_the_plain_word() {
        assert_eq!(
            described("Insert -> preproc_include('<stdbool.h>')", None, Some("preproc_include"), "c"),
            "Insert -> import('<stdbool.h>')"
        );
        assert_eq!(
            described("Add return type 'int' to method_declaration('add')", Some("method_declaration"), Some("method_declaration"), "groovy"),
            "Add return type 'int' to function('add')"
        );
        assert_eq!(
            described(
                "Replace string concatenation with a format call: binary_expression('a .. b') -> function_call('fmt(a, b)')",
                Some("binary_expression"), Some("function_call"), "lua"),
            "Replace string concatenation with a format call: binary_operation('a .. b') -> call('fmt(a, b)')"
        );
    }

    #[test]
    fn a_word_that_would_lose_meaning_is_kept() {
        for (description, node_type, language) in [
            ("Update string_literal('\"a\"') -> string_literal('\"b\"')", "string_literal", "c"),
            ("Insert -> variable_declaration('year')", "variable_declaration", "astro"),
            ("Update select_item('id') -> select_item('u.id')", "select_item", "tsql"),
            ("Insert -> rule_set('.button:focus')", "rule_set", "css"),
            ("Insert -> pair('scripts')", "pair", "json"),
            ("Insert -> mystery_node('x')", "mystery_node", "python"),
            // The kind would say something the source does not.
            ("Insert -> interface_declaration('User')", "interface_declaration", "typescript"),
            ("Insert -> mixin_statement('button-base')", "mixin_statement", "scss"),
            ("Insert -> command('set -euo pipefail')", "command", "bash"),
            ("Insert -> operation('FlipBit')", "operation", "qsharp"),
            ("Insert -> method('multiply')", "method", "ruby"),
        ] {
            assert_eq!(described(description, Some(node_type), Some(node_type), language), description);
        }
    }

    #[test]
    fn a_label_is_never_rewritten() {
        // The label quotes the user's code, which happens to contain the node type's name.
        let description = "Update call_expression('call_expression(\"x\")') -> call_expression('g()')";
        assert_eq!(
            described(description, Some("call_expression"), Some("call_expression"), "rust"),
            "Update call('call_expression(\"x\")') -> call('g()')"
        );
        // Nor does a quote inside a label end it, even one followed by a space.
        let description = "Insert -> expression_statement('print(\"dogs' call_expression('x')\")')";
        assert_eq!(described(description, None, Some("expression_statement"), "python"), description);
        let description = "Update 'say(\"dogs' call_expression('x')\")' -> 'g()' in call_expression('f()')";
        assert_eq!(
            described(description, Some("call_expression"), None, "rust"),
            "Update 'say(\"dogs' call_expression('x')\")' -> 'g()' in call('f()')"
        );
        // A description the scan cannot make sense of is left exactly as it was.
        let description = "Update call_expression('f()') then call_expression('unclosed";
        assert_eq!(described(description, Some("call_expression"), None, "rust"), description);
        // An apostrophe inside a label does not end it.
        assert_eq!(
            described("Insert -> call_expression('print(\"don't call_expression('x')\")')", None, Some("call_expression"), "rust"),
            "Insert -> call('print(\"don't call_expression('x')\")')"
        );
    }

    #[test]
    fn only_whole_identifiers_before_a_label_are_rewritten() {
        // `my_call_expression` is another identifier, and a node type's name used as a plain
        // word (no label after it) is prose.
        let description = "Update my_call_expression('a'); call_expression count: 2 (call_expression)";
        assert_eq!(described(description, Some("call_expression"), None, "rust"), description);
    }

    #[test]
    fn a_container_further_up_is_plain_too() {
        assert_eq!(
            described("Rename variable 'a' -> 'p' in method_declaration('add')", Some("identifier"), Some("identifier"), "java"),
            "Rename variable 'a' -> 'p' in function('add')"
        );
    }

    #[test]
    fn the_parent_named_in_a_description_is_plain_too() {
        let mut changes = vec![json!({
            "change_type": "ADDITION",
            "description": "Insert -> true('true') in call_expression('greet(\"x\", true)')",
            "new_node": {"id": "0", "node_type": "true", "label": "true", "parent_type": "call_expression"},
        })];
        name_kinds_in_descriptions(&mut changes, "c");
        assert_eq!(changes[0]["description"], "Insert -> true('true') in call('greet(\"x\", true)')");
    }

    #[test]
    fn a_kind_equal_to_the_node_type_changes_nothing() {
        let description = "Insert -> call('f()') — non-ascii label 'héllo'";
        assert_eq!(described(description, None, Some("call"), "python"), description);
    }
}

#[cfg(test)]
mod construct_kind_tests {
    use super::*;

    fn change(old_type: Option<&str>, new_type: Option<&str>) -> Value {
        let node = |t: &str| json!({"id": "0", "node_type": t, "label": "x", "children": []});
        let mut c = json!({"change_type": "MODIFICATION"});
        if let Some(t) = old_type {
            c["old_node"] = node(t);
        }
        if let Some(t) = new_type {
            c["new_node"] = node(t);
        }
        c
    }

    #[test]
    fn every_kind_has_its_own_name() {
        // A category without a name reaches no reader. Only `Unknown` may have none.
        let mut names: Vec<&str> = Vec::new();
        for category in Category::ALL {
            match construct_kind_name(category) {
                Some(name) => names.push(name),
                None => assert_eq!(category, Category::Unknown),
            }
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Category::ALL.len() - 1);
        for (node_type, language, kind) in [
            ("attribute", "python", "member_access"),
            ("attribute", "rust", "annotation"),
            ("block", "hcl", "resource"),
            ("atx_heading", "markdown", "heading"),
            ("except_clause", "python", "catch"),
        ] {
            assert_eq!(construct_kind(node_type, language), Some(kind), "{language} {node_type}");
        }
    }

    #[test]
    fn a_changed_call_is_named_the_same_in_every_language() {
        let mut changes = vec![
            change(Some("call"), Some("call")),
            change(Some("call_expression"), Some("call_expression")),
            change(Some("method_invocation"), Some("method_invocation")),
        ];
        for (c, language) in changes.iter_mut().zip(["python", "rust", "java"]) {
            annotate_construct_kinds(std::slice::from_mut(c), language);
            assert_eq!(c["old_node"]["facts"]["construct_kind"], "call", "{language}");
            assert_eq!(c["new_node"]["facts"]["construct_kind"], "call", "{language}");
        }
    }

    #[test]
    fn a_short_name_is_named_only_in_its_own_language() {
        let mut bash = vec![change(None, Some("command"))];
        annotate_construct_kinds(&mut bash, "bash");
        assert_eq!(bash[0]["new_node"]["facts"]["construct_kind"], "call");

        let mut docker = vec![change(None, Some("command"))];
        annotate_construct_kinds(&mut docker, "dockerfile");
        assert!(docker[0]["new_node"].get("facts").is_none());
    }

    #[test]
    fn an_unnamed_node_gets_no_fact_rather_than_unknown() {
        let mut changes = vec![change(Some("block"), Some("mystery_node"))];
        annotate_construct_kinds(&mut changes, "python");
        assert!(changes[0]["old_node"].get("facts").is_none(), "wrappers are not named");
        assert!(changes[0]["new_node"].get("facts").is_none());
    }

    #[test]
    fn existing_facts_are_kept_and_only_the_changed_node_is_annotated() {
        let mut changes = vec![json!({
            "change_type": "MODIFICATION",
            "new_node": {
                "id": "0", "node_type": "function_definition", "label": "f",
                "facts": {"param_count": 2},
                "children": [{"id": "0.0", "node_type": "call", "label": "g", "children": []}],
            },
        })];
        annotate_construct_kinds(&mut changes, "python");
        let node = &changes[0]["new_node"];
        assert_eq!(node["facts"]["param_count"], 2);
        assert_eq!(node["facts"]["construct_kind"], "function");
        assert!(node["children"][0].get("facts").is_none(), "the subtree is left alone");
    }

    #[test]
    fn tracing_records_the_pass_and_is_silent_otherwise() {
        let traced = |facts: Value| {
            let mut changes = vec![json!({
                "change_type": "ADDITION",
                "new_node": {"id": "0", "node_type": "call", "label": "f", "facts": facts},
            })];
            annotate_construct_kinds_traced(&mut changes, "python", true);
            changes[0]["new_node"]["facts"]["facts_trace"].clone()
        };
        assert_eq!(traced(Value::Null), "kind");
        assert_eq!(traced(json!({"facts_trace": "cst,enrich(derived=3,added=1)"})),
            "cst,enrich(derived=3,added=1);kind");

        let mut untraced = vec![change(None, Some("call"))];
        annotate_construct_kinds_traced(&mut untraced, "python", false);
        assert!(untraced[0]["new_node"]["facts"].get("facts_trace").is_none());

        // No kind, no bag, so nothing to trace.
        let mut unnamed = vec![change(None, Some("mystery_node"))];
        annotate_construct_kinds_traced(&mut unnamed, "python", true);
        assert!(unnamed[0]["new_node"].get("facts").is_none());
    }

    #[test]
    fn a_do_block_is_not_called_a_try() {
        // Found by the playground sweep: the vocabulary once mapped `do_block` to a try
        // block, which named an Elixir expression body "try". Pins the corrected vocabulary.
        let mut changes = vec![change(Some("do_block"), Some("keywords"))];
        annotate_construct_kinds(&mut changes, "elixir");
        assert!(changes[0]["old_node"].get("facts").is_none());
        assert!(changes[0]["new_node"].get("facts").is_none());
    }

    #[test]
    fn a_macro_definition_is_named_by_its_head_word() {
        // Elixir `def multiply(a, b)` and `multiply(1, 2)` are both `call` nodes; the first
        // child is the word that decides.
        let call = |head: &str| {
            json!({
                "change_type": "ADDITION",
                "new_node": {"id": "0", "node_type": "call", "label": "multiply",
                    "children": [{"id": "0.0", "node_type": "identifier", "label": head, "children": []}]},
            })
        };
        let mut changes = vec![call("def"), call("defmodule"), call("multiply")];
        annotate_construct_kinds(&mut changes, "elixir");
        assert_eq!(changes[0]["new_node"]["facts"]["construct_kind"], "function");
        assert_eq!(changes[1]["new_node"]["facts"]["construct_kind"], "class");
        assert_eq!(changes[2]["new_node"]["facts"]["construct_kind"], "call");
        // The head word means nothing outside Elixir.
        let mut python = vec![call("def")];
        annotate_construct_kinds(&mut python, "python");
        assert_eq!(python[0]["new_node"]["facts"]["construct_kind"], "call");
    }

    #[test]
    fn an_scss_include_is_a_call_not_an_import() {
        let mut changes = vec![change(None, Some("include_statement"))];
        annotate_construct_kinds(&mut changes, "scss");
        assert_eq!(changes[0]["new_node"]["facts"]["construct_kind"], "call");
    }

    #[test]
    fn a_null_key_in_an_existing_bag_is_filled() {
        // What a host hands back: its model serialises every field, unanswered ones as null.
        let mut changes = vec![json!({
            "change_type": "ADDITION",
            "new_node": {"id": "0", "node_type": "pair", "label": "k",
                "facts": {"shape": "pair", "construct_kind": null}},
        })];
        annotate_construct_kinds(&mut changes, "json");
        let facts = &changes[0]["new_node"]["facts"];
        assert_eq!(facts["construct_kind"], "key_value");
        assert_eq!(facts["shape"], "pair");
    }

    #[test]
    fn a_null_facts_field_is_replaced_not_skipped() {
        let mut changes = vec![json!({
            "change_type": "ADDITION",
            "new_node": {"id": "0", "node_type": "return_statement", "label": "", "facts": null},
        })];
        annotate_construct_kinds(&mut changes, "go");
        assert_eq!(changes[0]["new_node"]["facts"]["construct_kind"], "return");
    }
}

#[cfg(test)]
mod cross_language_tests {
    use super::*;
    use crate::NodePosition;

    fn sem(node_type: &str, children: Vec<SemanticNode>) -> SemanticNode {
        SemanticNode {
            id: String::new(),
            node_type: node_type.to_owned(),
            label: String::new(),
            position: NodePosition {
                start_line: 1,
                start_col: 0,
                end_line: 1,
                end_col: 1,
            },
            structural_hash: String::new(),
            children,
            parent_type: None,
            type_info: None,
            facts: None,
        }
    }
    fn sleaf(t: &str) -> SemanticNode {
        sem(t, vec![])
    }

    #[test]
    fn early_exit_is_derivable_from_a_pruned_tree() {
        // Java/Go/Rust reach the fact pass here. Statement ORDER survives pruning, so tail
        // position — and therefore EarlyExit — is still decidable.
        let f = sem(
            "function_definition",
            vec![
                sem("if_statement", vec![sleaf("return_statement")]),
                sleaf("call"),
            ],
        );
        let facts = uast_structural_facts_pruned(&f, "java").expect("facts");
        assert_eq!(facts["early_exit_count"], 1);
    }

    #[test]
    fn a_final_return_is_not_an_early_exit() {
        let f = sem("function_definition", vec![sleaf("return_statement")]);
        assert!(uast_structural_facts_pruned(&f, "go").is_none());
    }

    #[test]
    fn guard_detection_is_omitted_not_reported_false() {
        // THE honesty property. Pruning removed the operator, so negation is UNOBSERVABLE
        // here. Reporting has_guard_clause: false would tell an explainer "no guard exists"
        // when the truth is "this pipeline cannot see it".
        let f = sem(
            "function_definition",
            vec![
                sem("if_statement", vec![sleaf("return_statement")]),
                sleaf("call"),
            ],
        );
        let facts = uast_structural_facts_pruned(&f, "java").expect("facts");
        assert!(
            facts.get("has_guard_clause").is_none(),
            "must not claim to know: {facts}"
        );
        assert!(facts.get("negated_condition_count").is_none());
    }

    #[test]
    fn a_semantic_node_offers_no_token() {
        // Its label is a derived display string, not source text; feeding it to negation
        // detection would test against something the grammar never emitted.
        assert_eq!(SourceTree::token(&sleaf("identifier")), None);
    }
}
