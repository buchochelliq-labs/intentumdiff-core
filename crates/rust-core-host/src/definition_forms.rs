//! Definitions written as ordinary forms (playground output sweep, pattern 5): Clojure `(defn
//! multiply ...)` is a `list_lit`, Elixir `def multiply(...)` a `call` and R `multiply <-
//! function(...)` a `binary_operator`, so a new function read `Insert -> list_lit('multiply')`.
//! Describe such a node by its defining keyword instead: `Insert -> defn('multiply')`. The node
//! itself (type, id, hash) is unchanged; only the wording is.
use crate::draft_promotions::elixir_def_head;
use crate::{ChangeDraft, SemanticNode};

/// The keyword that makes `node` a definition in `language`, if it is one.
fn defining_keyword(node: &SemanticNode, language: &str) -> Option<String> {
    match language {
        "clojure" => {
            if node.node_type != "list_lit" || node.label.is_empty() {
                return None;
            }
            let head = node.children.iter().find(|child| child.node_type == "sym_lit")?;
            matches!(
                head.label.as_str(),
                "defn" | "defn-" | "defmacro" | "defmulti" | "defmethod" | "defprotocol" | "defrecord"
                    | "deftype"
            )
            .then(|| head.label.clone())
        }
        "elixir" => {
            elixir_def_head(node)?;
            node.children.first().map(|name| name.label.clone())
        }
        "r" => {
            if node.node_type != "binary_operator" {
                return None;
            }
            let assigns = node.children.iter().any(|child| {
                child.node_type == "operator" && matches!(child.label.as_str(), "<-" | "<<-" | "=" | "->" | "->>")
            });
            let function = node.children.iter().any(|child| child.node_type == "function_definition");
            (assigns && function).then(|| "function".to_string())
        }
        _ => None,
    }
}

pub(crate) fn name_definition_forms(changes: &mut [ChangeDraft<'_>], language: &str) {
    if !matches!(language, "clojure" | "elixir" | "r") {
        return;
    }
    for change in changes.iter_mut() {
        // The old side is the first occurrence in the description and the new side the last.
        for (node, new_side) in [(change.old_node, false), (change.new_node, true)] {
            let Some(node) = node else { continue };
            let Some(keyword) = defining_keyword(node, language) else { continue };
            let label = node.label.replace('\'', "\\'");
            let generic = format!("{}('{label}')", node.node_type);
            let at = if new_side {
                change.description.rfind(&generic)
            } else {
                change.description.find(&generic)
            };
            if let Some(at) = at {
                change
                    .description
                    .replace_range(at..at + generic.len(), &format!("{keyword}('{label}')"));
            }
        }
    }
}

/// Playground sweep (fix plan step 3): `"Hello, " + name` -> `f"Hello, {name}!"` read as a
/// bare node-type update in 15 languages. When the old side concatenates a string literal and
/// the new side is one interpolated string that uses every name the old side joined, say so.
/// The change stays a MODIFICATION: the text inside may differ (`!`), so no refactoring
/// (behaviour-preserving) claim is made.
pub(crate) fn name_interpolation_rewrites(changes: &mut [ChangeDraft<'_>], old_source: &str, new_source: &str) {
    use crate::source_text::{line_starts, node_text_full};
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" || !change.description.starts_with("Update ") {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        let (Some(old_text), Some(new_text)) = (
            node_text_full(old_source, &old_starts, old),
            node_text_full(new_source, &new_starts, new),
        ) else {
            continue;
        };
        if is_concatenation(&old_text) && is_interpolation_of(&new_text, &old_text) && has_interpolation_node(new) {
            change.description = format!(
                "Replace string concatenation with interpolation: {}",
                &change.description["Update ".len()..]
            );
        }
    }
}

/// The parser's own evidence that the string interpolates: marker text alone (`"${name}"` in a
/// Python plain string, escaped `{{name}}`) is not interpolation.
fn has_interpolation_node(node: &SemanticNode) -> bool {
    // A string node that holds an evaluated name (PHP `"{$name}"`: encapsed_string > variable_name).
    let evaluates_name = node.node_type.contains("string")
        && node.children.iter().any(|c| matches!(c.node_type.as_str(), "variable_name" | "identifier" | "simple_identifier"));
    crate::node_facts::is_interpolation_node_type(&node.node_type)
        || evaluates_name
        || node.children.iter().any(has_interpolation_node)
}

/// Split `text` outside string literals: the string literals and the code between them.
fn split_strings(text: &str) -> (Vec<&str>, String) {
    let (mut literals, mut code) = (Vec::new(), String::new());
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '"' | '\'' | '`') {
            let mut end = text.len();
            let mut escaped = false;
            for (j, d) in chars.by_ref() {
                if escaped {
                    escaped = false;
                } else if d == '\\' {
                    escaped = true;
                } else if d == c {
                    end = j + d.len_utf8();
                    break;
                }
            }
            literals.push(&text[i..end]);
            code.push(' ');
        } else {
            code.push(c);
        }
    }
    (literals, code)
}

const CONCAT_OPERATORS: &[&str] = &["++", "<>", "..", "||", "+", "&", "."];

fn identifiers(code: &str) -> Vec<&str> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_'))
        .collect()
}

fn is_concatenation(text: &str) -> bool {
    let (literals, code) = split_strings(text);
    !literals.is_empty()
        && !identifiers(&code).is_empty()
        && CONCAT_OPERATORS.iter().any(|op| code.contains(op))
}

/// One string literal (with an optional prefix such as `f`, `$`, `s`) holding an interpolation
/// marker, and naming every identifier the concatenation joined.
fn is_interpolation_of(new_text: &str, old_text: &str) -> bool {
    let (literals, code) = split_strings(new_text);
    let [literal] = literals.as_slice() else { return false };
    let prefix = code.trim();
    if !(prefix.is_empty() || prefix.len() <= 2 && prefix.chars().all(|c| c.is_ascii_alphabetic() || matches!(c, '$' | '@'))) {
        return false;
    }
    let interpolates = literal.contains("${")
        || literal.contains("#{")
        || literal.contains('{') && !prefix.is_empty()
        || literal.contains('$');
    let (_, old_code) = split_strings(old_text);
    interpolates && identifiers(&old_code).iter().all(|name| literal.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concatenation_to_interpolation_is_recognised_across_languages() {
        for (old, new) in [
            ("\"Hello, \" + name", "f\"Hello, {name}!\""),
            ("\"Hello, \" + name", "$\"Hello, {name}!\""),
            ("\"Hello, \" + name", "s\"Hello, $name!\""),
            ("\"Hello, \" <> name", "\"Hello, #{name}!\""),
            ("'Hello, ' + name", "`Hello, ${name}!`"),
            ("\"Hello, \" . $name", "\"Hello, $name!\""),
        ] {
            assert!(is_concatenation(old) && is_interpolation_of(new, old), "{old} -> {new}");
        }
    }

    #[test]
    fn interpolation_needs_the_parsers_evidence() {
        let leaf = |t: &str, l: &str, children: Vec<SemanticNode>| SemanticNode {
            id: "0".into(), node_type: t.into(), label: l.into(),
            position: crate::NodePosition { start_line: 0, start_col: 0, end_line: 0, end_col: 1 },
            structural_hash: String::new(), children, parent_type: None, type_info: None, facts: None,
        };
        // Python f-string with an interpolation child; PHP encapsed string holding a variable.
        assert!(has_interpolation_node(&leaf("string", "f\"{name}\"", vec![leaf("interpolation", "name", vec![])])));
        assert!(has_interpolation_node(&leaf("encapsed_string", "\"{$name}\"", vec![leaf("variable_name", "name", vec![])])));
        // A plain string whose text merely looks like interpolation (Codex review on #363).
        assert!(!has_interpolation_node(&leaf("string", "\"Hello, ${name}\"", vec![])));
    }

    #[test]
    fn other_rewrites_are_not_called_interpolation() {
        // No string in the old side, a plain literal, a call around the string, a dropped name.
        assert!(!is_concatenation("a + b"));
        assert!(!is_interpolation_of("\"Hello, name\"", "\"Hello, \" + name"));
        assert!(!is_interpolation_of("println(\"Hello, $name\")", "\"Hello, \" + name"));
        assert!(!is_interpolation_of("f\"Hello, {user}\"", "\"Hello, \" + name"));
    }
}

/// Playground sweep, pattern 6: wrapping existing content (`<h1>` moved into a new `<header>`)
/// read `Insert -> element('header')`, hiding that nothing inside is new. When an inserted node's
/// every child already existed (same structural hash, no more copies than before), describe it
/// as `Wrap element('h1') in element('header')`.
pub(crate) fn name_wrapping_insertions(changes: &mut [ChangeDraft<'_>], old_tree: &SemanticNode, new_tree: &SemanticNode) {
    use std::collections::HashMap;
    fn count<'a>(node: &'a SemanticNode, out: &mut HashMap<&'a str, usize>) {
        *out.entry(node.structural_hash.as_str()).or_default() += 1;
        node.children.iter().for_each(|child| count(child, out));
    }
    if !changes.iter().any(|c| c.change_type == "ADDITION") {
        return;
    }
    let (mut old_hashes, mut new_hashes) = (HashMap::new(), HashMap::new());
    count(old_tree, &mut old_hashes);
    count(new_tree, &mut new_hashes);
    let reported: Vec<&str> = changes.iter().filter_map(|c| c.new_node.map(|n| n.id.as_str())).collect();
    // Content whose old container was deleted was re-housed by a replacement (`var` ->
    // `const` keeps its declarator), not wrapped.
    fn hashes<'a>(node: &'a SemanticNode, out: &mut std::collections::HashSet<&'a str>) {
        out.insert(node.structural_hash.as_str());
        node.children.iter().for_each(|child| hashes(child, out));
    }
    let mut deleted_hashes = std::collections::HashSet::new();
    for deleted in changes.iter().filter(|c| c.change_type == "DELETION").filter_map(|c| c.old_node) {
        deleted.children.iter().for_each(|child| hashes(child, &mut deleted_hashes));
    }
    let reported_inside = |id: &str| {
        reported.iter().any(|r| r.len() > id.len() && r.starts_with(id) && r.as_bytes()[id.len()] == b'.' || *r == id)
    };
    for change in changes.iter_mut() {
        if change.change_type != "ADDITION" || !change.description.starts_with("Insert -> ") {
            continue;
        }
        let Some(node) = change.new_node else { continue };
        if node.children.is_empty() || node.label.is_empty() {
            continue;
        }
        let existed = |child: &SemanticNode| {
            !child.structural_hash.is_empty()
                && old_hashes.get(child.structural_hash.as_str()).copied().unwrap_or(0)
                    >= new_hashes.get(child.structural_hash.as_str()).copied().unwrap_or(0)
                && !reported_inside(&child.id)
        };
        // The container's own tags (`<header>`, `</header>`) are part of the wrapper.
        let content: Vec<&SemanticNode> = node
            .children
            .iter()
            .filter(|child| !(child.node_type.ends_with("_tag") && child.label == node.label))
            .collect();
        if content.is_empty()
            || !content.iter().all(|child| existed(child))
            || content.iter().any(|child| deleted_hashes.contains(child.structural_hash.as_str()))
        {
            continue;
        }
        let named = |n: &SemanticNode| format!("{}('{}')", n.node_type, n.label.replace('\'', "\\'"));
        let mut wrapped: Vec<String> = content.iter().take(3).map(|n| named(n)).collect();
        if content.len() > 3 {
            wrapped.push(format!("{} more", content.len() - 3));
        }
        change.description = format!("Wrap {} in {}", wrapped.join(", "), named(node));
    }
}

/// Playground sweep: `var PI = 3.14159;` -> `const PI = 3.14159;` read as `Delete
/// variable_declaration` plus `Insert -> lexical_declaration`. A deleted and an inserted
/// declaration under the same parent whose content (every child's structural hash) is identical
/// differ only in their declaring keyword: report one update.
pub(crate) fn pair_rekeyworded_declarations(changes: &mut Vec<ChangeDraft<'_>>) {
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    let content = |node: &SemanticNode| node.children.iter().map(|c| c.structural_hash.clone()).collect::<Vec<_>>();
    let mut merged = Vec::new();
    let mut used = std::collections::HashSet::new();
    for (i, deletion) in changes.iter().enumerate() {
        let Some(old) = deletion.old_node.filter(|_| deletion.change_type == "DELETION") else { continue };
        if !old.node_type.ends_with("declaration") || old.children.is_empty() {
            continue;
        }
        let candidates: Vec<usize> = changes
            .iter()
            .enumerate()
            .filter(|(j, c)| {
                !used.contains(j)
                    && c.change_type == "ADDITION"
                    && c.new_node.is_some_and(|new| {
                        new.node_type.ends_with("declaration")
                            && new.node_type != old.node_type
                            && parent(&new.id) == parent(&old.id)
                            && content(new) == content(old)
                    })
            })
            .map(|(j, _)| j)
            .collect();
        // Only an unambiguous pair.
        if let [j] = candidates.as_slice() {
            used.insert(i);
            used.insert(*j);
            merged.push((i, *j));
        }
    }
    if merged.is_empty() {
        return;
    }
    let mut additions = Vec::new();
    for (i, j) in &merged {
        let (old, new) = (changes[*i].old_node.unwrap(), changes[*j].new_node.unwrap());
        let named = |n: &SemanticNode| format!("{}('{}')", n.node_type, n.label.replace('\'', "\\'"));
        additions.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old),
            new_node: Some(new),
            old_index: None,
            new_index: None,
            confidence: changes[*i].confidence.min(changes[*j].confidence),
            description: format!("Update {} -> {}", named(old), named(new)),
            refactoring_kind: None,
            text_diff: None,
        });
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !used.contains(&index);
        index += 1;
        keep
    });
    changes.extend(additions);
}

/// Bodies whose braces, `do ... end` or `return` frame one expression. Their content is
/// compared after the frame is stripped and every name is blanked, so the renames reported on
/// their own do not hide that the expression is the same.
const BLOCK_BODY_TYPES: &[&str] =
    &["do_block", "braced_expression", "block", "function_body", "statement_block", "compound_statement"];

fn body_shape(text: &str) -> String {
    let mut body = text.trim();
    loop {
        let before = body;
        for prefix in ["do:", "{", "=", "->", "return", "do"] {
            if let Some(rest) = body.strip_prefix(prefix) {
                let word = prefix.chars().all(|c| c.is_ascii_alphabetic());
                if !word || !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                    body = rest.trim_start();
                }
            }
        }
        for suffix in ["end", "}", ";"] {
            if let Some(rest) = body.strip_suffix(suffix) {
                let word = suffix.chars().all(|c| c.is_ascii_alphabetic());
                if !word || !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    body = rest.trim_end();
                }
            }
        }
        if body == before {
            break;
        }
    }
    let mut shape = String::new();
    let mut in_name = false;
    for c in body.chars() {
        if c.is_alphanumeric() || c == '_' {
            if !in_name {
                shape.push('_');
            }
            in_name = true;
        } else {
            in_name = false;
            if !c.is_whitespace() {
                shape.push(c);
            }
        }
    }
    shape
}

fn node_with_id<'a>(node: &'a SemanticNode, id: &str) -> Option<&'a SemanticNode> {
    if node.id == id {
        return Some(node);
    }
    node.children
        .iter()
        .find(|c| id.starts_with(&format!("{}.", c.id)) || c.id == id)
        .and_then(|c| node_with_id(c, id))
}

/// Playground sweep: `def add(a, b) do a + b end` -> `def add(x, y), do: x + y` read as
/// `Delete do_block` plus `Insert -> keywords`; R's dropped braces as `Delete
/// binary_operator('a')`; Kotlin's `return a + b` -> `= x + y` as a bare statement update.
/// When a block body and the expression that replaces it hold the same expression, say the
/// body changed form.
pub(crate) fn name_body_form_changes<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::{line_starts, node_text_full};
    const PREFIX: &str = "Convert block body to expression body: ";
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let old_text = |n: &SemanticNode| node_text_full(old_source, &old_starts, n).unwrap_or_default();
    let new_text = |n: &SemanticNode| node_text_full(new_source, &new_starts, n).unwrap_or_default();
    let shown = |n: &SemanticNode, text: String| {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = if text.is_empty() || text.chars().count() > 60 { n.label.clone() } else { text };
        format!("{}('{}')", n.node_type, text.replace('\'', "\\'"))
    };
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    let is_block = |n: &SemanticNode| BLOCK_BODY_TYPES.contains(&n.node_type.as_str());

    // `return a + b` -> `x + y` in place.
    for change in changes.iter_mut() {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if change.change_type == "MODIFICATION"
            && old.node_type == "return_statement"
            && new.node_type != "return_statement"
            && !change.description.starts_with(PREFIX)
            // Line-granular parsers (Kotlin) give the statement's text as its label.
            && !body_shape(&old.label).is_empty()
            && (body_shape(&old_text(old)) == body_shape(&new_text(new)) || body_shape(&old.label) == body_shape(&new.label))
        {
            change.description = format!("{PREFIX}{}", change.description.trim_start_matches("Update "));
        }
    }

    let mut used = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for (i, deletion) in changes.iter().enumerate() {
        let Some(deleted) = deletion.old_node.filter(|_| deletion.change_type == "DELETION") else { continue };
        if is_block(deleted) {
            // A deleted block and an inserted expression in the same definition.
            let Some(scope) = parent(&deleted.id) else { continue };
            let shape = body_shape(&old_text(deleted));
            if shape.is_empty() {
                continue;
            }
            let candidates: Vec<usize> = changes
                .iter()
                .enumerate()
                .filter(|(j, c)| {
                    !used.contains(j)
                        && c.change_type == "ADDITION"
                        && c.new_node.is_some_and(|n| {
                            !is_block(n) && n.id.starts_with(&format!("{scope}.")) && body_shape(&new_text(n)) == shape
                        })
                })
                .map(|(j, _)| j)
                .collect();
            if let [j] = candidates.as_slice() {
                used.insert(i);
                used.insert(*j);
                merged.push((deleted, changes[*j].new_node.unwrap(), deletion.confidence.min(changes[*j].confidence)));
            }
        } else if let Some(block) = parent(&deleted.id).and_then(|p| node_with_id(old_tree, &p)).filter(|b| is_block(b)) {
            // The braces went and the expression now stands where the block stood.
            let Some(new) = node_with_id(new_tree, &block.id) else { continue };
            let shape = body_shape(&old_text(block));
            if !is_block(new) && !shape.is_empty() && body_shape(&new_text(new)) == shape {
                used.insert(i);
                merged.push((block, new, deletion.confidence));
            }
        }
    }
    if merged.is_empty() {
        return;
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !used.contains(&index);
        index += 1;
        keep
    });
    for (old, new, confidence) in merged {
        changes.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old),
            new_node: Some(new),
            old_index: None,
            new_index: None,
            confidence,
            description: format!("{PREFIX}{} -> {}", shown(old, old_text(old)), shown(new, new_text(new))),
            refactoring_kind: None,
            text_diff: None,
        });
    }
}

const FUNCTION_BODY_TYPES: &[&str] = &[
    "block", "compound_statement", "statement_block", "function_body", "body", "do_block", "braced_expression",
];

/// A function's header text (everything before its body), whitespace collapsed and the
/// body's opening `:` or `{` dropped.
fn function_header(node: &SemanticNode, source: &str, starts: &[usize]) -> Option<(String, String)> {
    use crate::source_text::node_text_full;
    let body = node.children.iter().rev().find(|c| FUNCTION_BODY_TYPES.contains(&c.node_type.as_str()))?;
    let text = node_text_full(source, starts, node)?;
    let body_text = node_text_full(source, starts, body)?;
    let at = text.rfind(body_text.as_str())?;
    let header = text[..at].split_whitespace().collect::<Vec<_>>().join(" ");
    let header = header.trim_end_matches([':', '{', ' ']).to_owned();
    (!header.is_empty()).then_some((header, body.id.clone()))
}

fn collect_functions<'a>(node: &'a SemanticNode, out: &mut Vec<&'a SemanticNode>) {
    if crate::draft_promotions::is_function_type(&node.node_type) {
        out.push(node);
    }
    for child in &node.children {
        collect_functions(child, out);
    }
}

/// Playground sweep: Python reported `Change signature function_definition('add')` and, beside
/// it, `Update parameters('(a, b)') -> parameters('(x: int, y: int)')`; PHP reported each typed
/// parameter and `Insert -> primitive_type('void')` on its own. Say what the signature became,
/// once: the header edits are folded into the signature change, or (two or more of them, no
/// signature change) into one signature update. Renames stay reported on their own.
pub(crate) fn describe_signature_changes<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::line_starts;
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let (mut old_fns, mut new_fns) = (Vec::new(), Vec::new());
    collect_functions(old_tree, &mut old_fns);
    collect_functions(new_tree, &mut new_fns);
    let quote = |s: &str| s.replace('\'', "\\'");
    let mut drop = std::collections::HashSet::new();
    let mut additions = Vec::new();
    for new_fn in new_fns {
        let signature = changes.iter().position(|c| {
            c.refactoring_kind == Some("CHANGE_SIGNATURE") && c.new_node.is_some_and(|n| n.id == new_fn.id)
        });
        let old_fn = match signature {
            Some(i) => changes[i].old_node,
            None => old_fns
                .iter()
                .copied()
                .find(|o| o.id == new_fn.id && o.node_type == new_fn.node_type && o.label == new_fn.label),
        };
        let Some(old_fn) = old_fn else { continue };
        let (Some((old_header, old_body)), Some((new_header, new_body))) = (
            function_header(old_fn, old_source, &old_starts),
            function_header(new_fn, new_source, &new_starts),
        ) else {
            continue;
        };
        if old_header == new_header {
            continue;
        }
        let in_header = |n: &SemanticNode, function: &SemanticNode, body: &str| {
            n.id.starts_with(&format!("{}.", function.id)) && n.id != body && !n.id.starts_with(&format!("{body}."))
        };
        let header_edits: Vec<usize> = changes
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.change_type, "MODIFICATION" | "ADDITION" | "DELETION") && c.refactoring_kind.is_none())
            .filter(|(_, c)| {
                c.old_node.is_some_and(|n| in_header(n, old_fn, &old_body))
                    || c.new_node.is_some_and(|n| in_header(n, new_fn, &new_body))
            })
            .map(|(i, _)| i)
            .collect();
        let detail = format!("'{}' -> '{}'", quote(&old_header), quote(&new_header));
        match signature {
            Some(i) => {
                if !changes[i].description.contains(" -> ") {
                    changes[i].description = format!("{}: {detail}", changes[i].description);
                }
                drop.extend(header_edits);
            }
            None if header_edits.len() >= 2 => {
                let confidence = header_edits.iter().map(|i| changes[*i].confidence).fold(1.0f64, f64::min);
                drop.extend(header_edits);
                additions.push(ChangeDraft {
                    change_type: "MODIFICATION",
                    old_node: Some(old_fn),
                    new_node: Some(new_fn),
                    old_index: None,
                    new_index: None,
                    confidence,
                    description: format!(
                        "Update signature {}('{}'): {detail}",
                        new_fn.node_type,
                        quote(&new_fn.label)
                    ),
                    refactoring_kind: None,
                    text_diff: None,
                });
            }
            None => {}
        }
    }
    if drop.is_empty() && additions.is_empty() {
        return;
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !drop.contains(&index);
        index += 1;
        keep
    });
    changes.extend(additions);
}
