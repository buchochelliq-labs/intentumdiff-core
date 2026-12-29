//! Definitions written as ordinary forms (playground output sweep, pattern 5): Clojure `(defn
//! multiply ...)` is a `list_lit`, Elixir `def multiply(...)` a `call` and R `multiply <-
//! function(...)` a `binary_operator`, so a new function read `Insert -> list_lit('multiply')`.
//! Describe such a node by its defining keyword instead: `Insert -> defn('multiply')`. The node
//! itself (type, id, hash) is unchanged; only the wording is.
use crate::draft_promotions::elixir_def_head;
use crate::{ChangeDraft, SemanticNode};

/// The keyword that makes `node` a definition in `language`, if it is one.
pub(crate) fn defining_keyword(node: &SemanticNode, language: &str) -> Option<String> {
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
pub(crate) fn name_interpolation_rewrites(
    changes: &mut [ChangeDraft<'_>],
    old_source: &str,
    new_source: &str,
    language: &str,
) {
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
        // `println("Hi, " + name)` -> `println("Hi, $name!")`: compare the arguments of one call.
        let (old_text, new_text) = match (call_parts(&old_text), call_parts(&new_text)) {
            (Some((old_callee, old_args)), Some((new_callee, new_args))) if old_callee == new_callee => {
                (old_args.to_owned(), new_args.to_owned())
            }
            _ => (old_text, new_text),
        };
        if !is_concatenation(&old_text) {
            continue;
        }
        let rewrite = if is_interpolation_of(&new_text, &old_text)
            && (has_interpolation_node(new) || language_interpolates(language, &new_text))
        {
            "Replace string concatenation with interpolation"
        } else if is_format_call_of(&new_text, &old_text) {
            "Replace string concatenation with a format call"
        } else {
            continue;
        };
        change.description = format!("{rewrite}: {}", &change.description["Update ".len()..]);
    }
}

/// `callee(args)` (an optional trailing `;`): the callee and the argument text. The callee is
/// a plain (dotted) name, so the first `(` precedes any string literal.
fn call_parts(text: &str) -> Option<(&str, &str)> {
    let text = text.trim().trim_end_matches(';').trim_end();
    let open = text.find(['(', '"', '\'', '`']).filter(|&i| text.as_bytes()[i] == b'(')?;
    let callee = text[..open].trim();
    let is_name = !callee.is_empty()
        && callee.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'));
    (is_name && text.ends_with(')')).then(|| (callee, &text[open + 1..text.len() - 1]))
}

/// `string.format("Hello, %s!", name)`: a formatting call (`format`, `sprintf`, ...) whose first
/// argument is a string with a format placeholder and whose other arguments use every name the
/// concatenation joined. `string.gsub("%s", ...)` is not formatting.
fn is_format_call_of(new_text: &str, old_text: &str) -> bool {
    let Some((callee, args)) = call_parts(new_text) else { return false };
    let function = callee.rsplit(['.', ':']).next().unwrap_or(callee).to_ascii_lowercase();
    if !(function.contains("format") || matches!(function.as_str(), "sprintf" | "printf" | "fprintf")) {
        return false;
    }
    let (literals, code) = split_strings(args);
    let Some(template) = literals.first().filter(|t| args.trim_start().starts_with(**t)) else { return false };
    let placeholder = template.contains('%') || template.contains("{}") || template.contains("{0}");
    let (_, old_code) = split_strings(old_text);
    let used = identifiers(&code);
    placeholder && identifiers(&old_code).iter().all(|name| used.contains(name))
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

/// Parsers that keep a statement as one leaf (Kotlin, Swift, VB.NET) give no string node to
/// check. For these languages the literal's own syntax is unambiguous: Kotlin evaluates `$name`
/// and `${...}` in every double-quoted string, Swift `\(...)`, VB.NET and C# a `$"..."` string.
fn language_interpolates(language: &str, text: &str) -> bool {
    let (literals, code) = split_strings(text);
    let [literal] = literals.as_slice() else { return false };
    let bytes = literal.as_bytes();
    match language {
        "kotlin" => literal.starts_with('"') && bytes.windows(2).any(|w| {
            w[0] == b'$' && (w[1] == b'{' || w[1].is_ascii_alphabetic() || w[1] == b'_')
        }),
        "swift" => literal.starts_with('"') && literal.contains("\\("),
        "vbnet" | "csharp" => code.trim() == "$" && literal.contains('{'),
        _ => false,
    }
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
        || literal.contains('$')
        || literal.contains("\\(");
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
    fn leaf_statement_languages_interpolate_by_syntax() {
        assert!(language_interpolates("kotlin", "\"Hello, $name!\""));
        assert!(language_interpolates("kotlin", "\"Hello, ${user.name}!\""));
        assert!(!language_interpolates("kotlin", "\"costs $5\""));
        assert!(language_interpolates("swift", "\"Hello, \\(name)!\""));
        assert!(language_interpolates("vbnet", "$\"Hello, {name}!\""));
        assert!(!language_interpolates("vbnet", "\"Hello, {name}!\""));
        assert!(!language_interpolates("python", "\"Hello, ${name}!\""));
    }

    #[test]
    fn squares_and_const_reference_parameters_are_recognised() {
        assert!(is_square_rewrite("n * n", "n.pow(2)"));
        assert!(is_square_rewrite("x*x", "Math.pow(x, 2)"));
        assert!(is_square_rewrite("self.r * self.r", "self.r ** 2"));
        assert!(!is_square_rewrite("n * m", "n.pow(2)"));
        assert!(!is_square_rewrite("n * n * n", "n.pow(3)"));
        assert!(!is_square_rewrite("n * n", "n.pow(3)"));
        assert_eq!(const_reference_parameter("std::string name", "const std::string& name").as_deref(), Some("name"));
        assert_eq!(const_reference_parameter("Widget w", "const Widget &w").as_deref(), Some("w"));
        assert_eq!(const_reference_parameter("std::string name", "const std::string name"), None);
        assert_eq!(const_reference_parameter("std::string name", "const std::string& other"), None);
        assert_eq!(const_reference_parameter("std::string name", "const std::string&& name"), None);
        assert_eq!(rewrite_name("A, B: Integer", "const A, B: Integer").as_deref(), Some("Make const"));
        assert_eq!(rewrite_name("const A: Integer", "const const A: Integer"), None);
        assert_eq!(rewrite_name("A: Integer", "const B: Integer"), None);
    }

    #[test]
    fn concatenation_to_a_format_call_is_recognised() {
        for (old, new) in [
            ("\"Hello, \" .. name", "string.format(\"Hello, %s!\", name)"),
            ("\"Hello, \" + name + \"\\n\"", "format(\"Hello, %s!\\n\", name)"),
            ("'Hello, ' + Name", "Format('Hello, %s!', [Name])"),
        ] {
            assert!(is_concatenation(old) && is_format_call_of(new, old), "{old} -> {new}");
        }
        for (old, new) in [
            ("\"Hello, \" + name", "format(\"Hello, %s!\", other)"),
            ("\"Hello, \" .. name", "string.gsub(\"Hello, %s\", name, \"\")"),
            ("\"Hello, \" + name", "send(name, \"100% complete\")"),
            ("\"Hello, \" + name", "format(name, \"%s\")"),
        ] {
            assert!(!is_format_call_of(new, old), "{old} -> {new}");
        }
        assert_eq!(call_parts("println(\"Hi, \" + name);"), Some(("println", "\"Hi, \" + name")));
        assert_eq!(call_parts("\"(\" + name"), None);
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

/// `self.count = 0` -> `self.count: int = 0` reported on its own as `Insert -> type('int')`:
/// a type annotation added to (or removed from) a variable binding names the binding.
pub(crate) fn name_annotation_insertions(
    changes: &mut [ChangeDraft<'_>],
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::{line_starts, node_text_full};
    fn find<'a>(node: &'a SemanticNode, id: &str) -> Option<&'a SemanticNode> {
        if node.id == id {
            return Some(node);
        }
        node.children.iter().find(|c| id == c.id || id.starts_with(&format!("{}.", c.id))).and_then(|c| find(c, id))
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    for change in changes.iter_mut() {
        let (verb, node, tree, source, starts) = match (change.change_type, change.old_node, change.new_node) {
            ("ADDITION", None, Some(new)) => ("Add", new, new_tree, new_source, &new_starts),
            ("DELETION", Some(old), None) => ("Remove", old, old_tree, old_source, &old_starts),
            _ => continue,
        };
        let declared_type = matches!(
            node.node_type.as_str(),
            "type_identifier" | "integral_type" | "floating_point_type" | "boolean_type"
        );
        if !declared_type && !matches!(node.node_type.as_str(), "type" | "type_annotation") {
            continue;
        }
        let Some(parent) = node.id.rsplit_once('.').and_then(|(parent, _)| find(tree, parent)) else { continue };
        // Groovy `def add(a)` -> `int add(a)`: a declared return type on an untyped definition.
        if declared_type && matches!(parent.node_type.as_str(), "function_definition" | "method_declaration") {
            // Only when the definition on the other side declared no return type (`def add`), not
            // a type the parser does not keep (`int f()` -> `String f()` in Java).
            let (other_tree, other_source, other_starts) = if verb == "Add" {
                (old_tree, old_source, &old_starts)
            } else {
                (new_tree, new_source, &new_starts)
            };
            fn untyped_definition<'a>(node: &'a SemanticNode, label: &str, source: &str, starts: &[usize]) -> bool {
                const MODIFIERS: &[&str] =
                    &["def", "public", "private", "protected", "static", "final", "abstract", "synchronized"];
                let header_untyped = || {
                    let text = node_text_full(source, starts, node).unwrap_or_default();
                    let head = text.split('(').next().unwrap_or_default();
                    let mut words: Vec<&str> = head.split_whitespace().collect();
                    words.last() == Some(&label) && {
                        words.pop();
                        words.iter().all(|w| MODIFIERS.contains(w))
                    }
                };
                (matches!(node.node_type.as_str(), "function_definition" | "method_declaration")
                    && node.label == label
                    && header_untyped())
                    || node.children.iter().any(|c| untyped_definition(c, label, source, starts))
            }
            if !untyped_definition(other_tree, &parent.label, other_source, other_starts) {
                continue;
            }
            change.description = format!(
                "{verb} return type '{}' {} {}('{}')",
                node.label.replace('\'', "\\'"),
                if verb == "Add" { "to" } else { "from" },
                parent.node_type,
                parent.label.replace('\'', "\\'"),
            );
            continue;
        }
        let annotated = if declared_type {
            // Only when the same parameter on the other side was untyped (`name`), not a
            // type the parser does not keep (`int x` -> `String x` in Java).
            let (other_tree, other_source, other_starts) = if verb == "Add" {
                (old_tree, old_source, &old_starts)
            } else {
                (new_tree, new_source, &new_starts)
            };
            fn untyped<'a>(node: &'a SemanticNode, label: &str, source: &str, starts: &[usize]) -> bool {
                (node.node_type == "formal_parameter"
                    && node.label == label
                    && node_text_full(source, starts, node).is_some_and(|t| t.trim() == label))
                    || node.children.iter().any(|c| untyped(c, label, source, starts))
            }
            // Groovy `def count = 1` -> `int count = 1`: the same declaration on the other side
            // declared no type. Read from its source, not its children: the parser drops `def`,
            // and Java's drops a primitive (`int count` -> `Integer count` is not an added type).
            fn untyped_declaration(
                node: &SemanticNode,
                node_type: &str,
                label: &str,
                source: &str,
                starts: &[usize],
            ) -> bool {
                const MODIFIERS: &[&str] =
                    &["def", "public", "private", "protected", "static", "final", "transient", "volatile"];
                let head_untyped = || {
                    let text = node_text_full(source, starts, node).unwrap_or_default();
                    let head = text.split(['=', ';']).next().unwrap_or_default();
                    let mut words: Vec<&str> = head.split_whitespace().collect();
                    words.last() == Some(&label) && {
                        words.pop();
                        words.iter().all(|w| MODIFIERS.contains(w))
                    }
                };
                (node.node_type == node_type && node.label == label && head_untyped())
                    || node.children.iter().any(|c| untyped_declaration(c, node_type, label, source, starts))
            }
            (parent.node_type == "formal_parameter" && untyped(other_tree, &parent.label, other_source, other_starts))
                || (matches!(parent.node_type.as_str(), "local_variable_declaration" | "field_declaration")
                    && untyped_declaration(other_tree, &parent.node_type, &parent.label, other_source, other_starts))
        } else {
            matches!(parent.node_type.as_str(), "assignment" | "variable_declarator" | "public_field_definition")
        };
        if !annotated {
            continue;
        }
        let Some(text) = node_text_full(source, starts, parent) else { continue };
        let text = text.lines().next().unwrap_or_default().trim().replace('\'', "\\'");
        change.description = format!(
            "{verb} type annotation '{}' {} {}('{text}')",
            node.label.replace('\'', "\\'"),
            if verb == "Add" { "to" } else { "from" },
            parent.node_type,
        );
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

/// A declaration's source text split into its leading keyword (`var`, `let`, `const`, `val`)
/// and the rest.
fn declaring_keyword(text: &str) -> Option<(&str, &str)> {
    let (word, rest) = text.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    (!rest.is_empty() && !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase())).then_some((word, rest))
}

/// `self.count = 0` -> `self.count: int = 0`: the only difference between two nodes of one
/// type is a type annotation child added (or removed); every other child is unchanged.
fn annotation_change(old: &SemanticNode, new: &SemanticNode, rest: &str) -> Option<String> {
    let is_annotation = |n: &SemanticNode| matches!(n.node_type.as_str(), "type" | "type_annotation");
    let others = |n: &SemanticNode| {
        n.children.iter().filter(|c| !is_annotation(c)).map(|c| c.structural_hash.clone()).collect::<Vec<_>>()
    };
    if others(old) != others(new) {
        return None;
    }
    let old_annotations: Vec<&SemanticNode> = old.children.iter().filter(|c| is_annotation(c)).collect();
    let new_annotations: Vec<&SemanticNode> = new.children.iter().filter(|c| is_annotation(c)).collect();
    match (old_annotations.as_slice(), new_annotations.as_slice()) {
        ([], [added]) => Some(format!("Add type annotation '{}': {rest}", added.label.replace('\'', "\\'"))),
        ([removed], []) => Some(format!("Remove type annotation '{}': {rest}", removed.label.replace('\'', "\\'"))),
        _ => None,
    }
}

/// `n * n` -> `n.pow(2)` (or `pow(n, 2)`, `n ** 2`, `n ^ 2`): a self-multiplication
/// rewritten as a power.
fn is_square_rewrite(old_text: &str, new_text: &str) -> bool {
    let compact = |t: &str| t.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let Some((left, right)) = old_text.split_once('*') else { return false };
    let base = compact(left);
    if base.is_empty() || base != compact(right) || !base.chars().all(|c| c.is_alphanumeric() || "_.".contains(c)) {
        return false;
    }
    let new = compact(new_text);
    [format!("{base}.pow(2)"), format!("{base}.powi(2)"), format!("{base}**2"), format!("{base}^2")]
        .iter()
        .any(|form| &new == form)
        || new.ends_with(&format!("pow({base},2)"))
}

/// `std::string name` -> `const std::string& name`: a parameter now taken by const reference.
/// Returns the parameter's name.
fn const_reference_parameter(old_text: &str, new_text: &str) -> Option<String> {
    let new_rest = new_text.trim().strip_prefix("const ")?;
    if !new_rest.contains('&') || new_rest.contains("&&") || old_text.contains('&') || old_text.trim_start().starts_with("const ") {
        return None;
    }
    let compact = |t: &str| t.chars().filter(|c| !c.is_whitespace() && *c != '&').collect::<String>();
    if compact(old_text) != compact(new_rest) {
        return None;
    }
    let name = old_text.trim().rsplit(|c: char| c.is_whitespace() || c == '*').next()?;
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then(|| name.to_string())
}

/// Text-level rewrites named before the structural ones.
fn rewrite_name(old_text: &str, new_text: &str) -> Option<String> {
    if is_square_rewrite(old_text, new_text) {
        return Some("Replace self-multiplication with a power".to_string());
    }
    if let Some(name) = const_reference_parameter(old_text, new_text) {
        return Some(format!("Pass '{name}' by const reference"));
    }
    // Delphi `A, B: Integer` -> `const A, B: Integer`: the same text behind a new `const`.
    let (old_text, new_text) = (old_text.trim(), new_text.trim());
    (!old_text.is_empty() && !old_text.starts_with("const ") && new_text.strip_prefix("const ") == Some(old_text))
        .then(|| "Make const".to_string())
}

/// Playground sweep: declaration rewrites read as bare node-type updates.
/// - `var PI = 3.14;` -> `const PI = 3.14;`: two declarations whose text differs only in the
///   leading keyword change that keyword.
/// - `function greet(name) {...}` -> `const greet = (name) => ...`: a function declaration
///   replaced by a variable declaration binding the same name to an arrow function is that
///   conversion. The body may also change, so both stay MODIFICATIONs.
/// - `self.count = 0` -> `self.count: int = 0` adds a type annotation.
pub(crate) fn name_declaration_form_changes(changes: &mut [ChangeDraft<'_>], old_source: &str, new_source: &str) {
    use crate::source_text::{line_starts, node_text_full};
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    for change in changes.iter_mut() {
        if change.change_type != "MODIFICATION" || !change.description.starts_with("Update ") {
            continue;
        }
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if old.node_type.ends_with("declaration") && new.node_type.ends_with("declaration") {
            let old_text = node_text_full(old_source, &old_starts, old).unwrap_or_default();
            let new_text = node_text_full(new_source, &new_starts, new).unwrap_or_default();
            if let (Some((from, old_rest)), Some((to, new_rest))) =
                (declaring_keyword(&old_text), declaring_keyword(&new_text))
            {
                if from != to && old_rest == new_rest {
                    change.description = format!(
                        "Change declaration keyword {from} -> {to}: {}",
                        &change.description["Update ".len()..]
                    );
                    continue;
                }
            }
        }
        let old_text = node_text_full(old_source, &old_starts, old).unwrap_or_default();
        let new_text = node_text_full(new_source, &new_starts, new).unwrap_or_default();
        if let Some(description) = rewrite_name(&old_text, &new_text) {
            change.description = format!("{description}: {}", &change.description["Update ".len()..]);
            continue;
        }
        if old.node_type == new.node_type {
            if let Some(description) = annotation_change(old, new, &change.description["Update ".len()..]) {
                change.description = description;
            }
            continue;
        }
        if old.node_type != "function_declaration" || !matches!(new.node_type.as_str(), "lexical_declaration" | "variable_declaration") {
            continue;
        }
        let [declarator] = new.children.as_slice() else { continue };
        let binds_arrow = declarator.node_type == "variable_declarator"
            && declarator.label == old.label
            && declarator.children.iter().any(|c| c.node_type == "arrow_function");
        if binds_arrow {
            change.description = format!(
                "Convert function to arrow function: {}",
                &change.description["Update ".len()..]
            );
        }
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

    // `f() = a` and `f() => a`: the definition itself says that this is its value. Python's
    // `compute()` in the place of `return compute()` is no such body, and returns nothing.
    let is_expression_body = |n: &SemanticNode| {
        crate::rust_source_span_offsets(new_source, &n.position).is_some_and(|(start, end)| {
            const SIGNS: [&str; 3] = ["=>", "->", "="];
            // Kotlin's parser until 0.0.3 gives the body the span of the whole line.
            let own = new_source[start..end].trim_end();
            let head = own.strip_suffix(n.label.as_str()).unwrap_or_default();
            let before = if head.is_empty() { &new_source[..start] } else { head }.trim_end();
            SIGNS.iter().any(|sign| before.ends_with(sign) || own.starts_with(sign))
        })
    };

    // The expression moved from `{ return a + b }` to `= x + y`: its frames stand at one place.
    for change in changes.iter_mut().filter(|c| c.change_type == "MOVE") {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        let frame = |tree: &'a SemanticNode, id: &str| parent(id).and_then(|p| node_with_id(tree, &p));
        let (Some(old), Some(new)) = (frame(old_tree, &old.id), frame(new_tree, &new.id)) else { continue };
        let shape = body_shape(&old_text(old));
        if old.id == new.id
            && old.node_type == "return_statement"
            && new.node_type == "expression_statement"
            && is_expression_body(new)
            && !shape.is_empty()
            && shape == body_shape(&new_text(new))
        {
            change.change_type = "MODIFICATION";
            change.old_node = Some(old);
            change.new_node = Some(new);
            change.description = format!("{PREFIX}{} -> {}", shown(old, old_text(old)), shown(new, new_text(new)));
        }
    }

    // `return a + b` -> `x + y` in place.
    for change in changes.iter_mut() {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        if change.change_type == "MODIFICATION"
            && old.node_type == "return_statement"
            && new.node_type != "return_statement"
            && is_expression_body(new)
            && !change.description.starts_with(PREFIX)
            && !body_shape(&old_text(old)).is_empty()
            && (body_shape(&old_text(old)) == body_shape(&new_text(new))
                // A parser that keeps a statement as one leaf (Kotlin until 0.0.3) gives its text as the
                // label. The label of a node with children says nothing about them.
                || (old.children.is_empty() && new.children.is_empty()
                    && body_shape(&old.label) == body_shape(&new.label)))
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
            // The function at the same place, or (it shifted) the only one of that name.
            None => {
                let same = |o: &&SemanticNode| o.node_type == new_fn.node_type && o.label == new_fn.label;
                old_fns.iter().copied().find(|o| o.id == new_fn.id && same(o)).or_else(|| {
                    let mut named = old_fns.iter().copied().filter(same);
                    named.next().filter(|_| named.next().is_none())
                })
            }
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
            // Two or more loose header edits, or a parameter added or removed outright.
            None if header_edits.len() >= 2
                || header_edits.iter().any(|i| {
                    matches!(changes[*i].change_type, "ADDITION" | "DELETION")
                        && changes[*i].old_node.or(changes[*i].new_node).is_some_and(|n| n.node_type.contains("parameter"))
                }) =>
            {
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

fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn enclosing_function<'a>(root: &'a SemanticNode, id: &str) -> &'a SemanticNode {
    let mut scope = root;
    let mut node = root;
    while node.id != id {
        let Some(child) = node.children.iter().find(|c| c.id == id || id.starts_with(&format!("{}.", c.id))) else {
            break;
        };
        node = child;
        if node.id != id && crate::draft_promotions::is_function_type(&node.node_type) {
            scope = node;
        }
    }
    scope
}

/// Playground sweep: after `a` -> `x` and `b` -> `y` were reported as renames, Lua's
/// `return a + b` -> `return x + y` was still reported as `Delete binary_expression('a')` plus
/// `Insert -> binary_expression('x')`. A deleted and an inserted node of one type in one place
/// whose texts differ only by renames reported in the same function say nothing new.
pub(crate) fn drop_rename_only_replacements(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::{line_starts, node_text_full};
    let renames: Vec<(&str, &str, &str)> = changes
        .iter()
        .filter(|c| matches!(c.refactoring_kind, Some("RENAME_VARIABLE" | "RENAME_SYMBOL")))
        .filter_map(|c| Some((c.old_node?.id.as_str(), c.old_node?.label.as_str(), c.new_node?.label.as_str())))
        .collect();
    if renames.is_empty() {
        return;
    }
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let mut drop = std::collections::HashSet::new();
    for (i, deletion) in changes.iter().enumerate() {
        let Some(old) = deletion.old_node.filter(|_| deletion.change_type == "DELETION") else { continue };
        let Some(old_text) = node_text_full(old_source, &old_starts, old) else { continue };
        let scope = enclosing_function(old_tree, &old.id);
        let in_scope = |id: &str| id == scope.id || id.starts_with(&format!("{}.", scope.id));
        let mut renamed = false;
        let expected: Vec<String> = words(&old_text)
            .into_iter()
            .map(|word| match renames.iter().find(|(id, from, _)| *from == word && in_scope(id)) {
                Some((_, _, to)) => {
                    renamed = true;
                    (*to).to_owned()
                }
                None => word,
            })
            .collect();
        if !renamed {
            continue;
        }
        let candidates: Vec<usize> = changes
            .iter()
            .enumerate()
            .filter(|(j, c)| {
                !drop.contains(j)
                    && c.change_type == "ADDITION"
                    && c.new_node.is_some_and(|new| {
                        new.id == old.id
                            && new.node_type == old.node_type
                            && node_text_full(new_source, &new_starts, new).is_some_and(|t| words(&t) == expected)
                    })
            })
            .map(|(j, _)| j)
            .collect();
        if let [j] = candidates.as_slice() {
            drop.insert(i);
            drop.insert(*j);
        }
    }
    let mut index = 0usize;
    changes.retain(|_| {
        let keep = !drop.contains(&index);
        index += 1;
        keep
    });
}

/// Playground sweep: the same parameter renamed in two methods read as the same line twice
/// (`Rename variable 'a' -> 'first'`, twice). Repeated rename descriptions say where.
pub(crate) fn place_repeated_renames(changes: &mut [ChangeDraft<'_>], new_tree: &SemanticNode) {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for change in changes.iter().filter(|c| c.refactoring_kind == Some("RENAME_VARIABLE")) {
        *counts.entry(change.description.clone()).or_default() += 1;
    }
    for change in changes.iter_mut().filter(|c| c.refactoring_kind == Some("RENAME_VARIABLE")) {
        if counts.get(&change.description).copied().unwrap_or(0) < 2 {
            continue;
        }
        let Some(new) = change.new_node else { continue };
        let scope = enclosing_function(new_tree, &new.id);
        if scope.id != new_tree.id && !scope.label.is_empty() {
            change.description = format!("{} in {}('{}')", change.description, scope.node_type, scope.label.replace('\'', "\\'"));
        }
    }
}

/// Playground sweep: `result := add(3, 4)` / `fmt.Println(result)` -> `fmt.Println(add(3, 4))`
/// read as two deletes and an insert. When a deleted single-name binding, a deleted statement
/// using that name and an inserted statement that is the same statement with the bound
/// expression in the name's place line up, report the inlining once.
pub(crate) fn name_inlined_variables<'a>(changes: &mut Vec<ChangeDraft<'a>>, old_source: &str, new_source: &str) {
    use crate::source_text::{line_starts, node_text_full};
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    let binding = |text: &str| -> Option<(String, Vec<String>)> {
        let mut tokens = words(text.trim().trim_end_matches(';'));
        if tokens.first().is_some_and(|t| matches!(t.as_str(), "var" | "let" | "const" | "val" | "local" | "final" | "auto")) {
            tokens.remove(0);
        }
        let name = tokens.first()?.clone();
        if !name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
            return None;
        }
        let value = match tokens.get(1..)? {
            [colon, equals, rest @ ..] if colon == ":" && equals == "=" => rest,
            [equals, rest @ ..] if equals == "=" && rest.first().is_some_and(|t| t != "=") => rest,
            _ => return None,
        };
        (!value.is_empty()).then(|| (name, value.to_vec()))
    };
    let mut drop = std::collections::HashSet::new();
    let mut additions = Vec::new();
    for (i, declaration) in changes.iter().enumerate() {
        let Some(bound) = declaration.old_node.filter(|_| declaration.change_type == "DELETION") else { continue };
        let Some((name, value)) = node_text_full(old_source, &old_starts, bound).and_then(|t| binding(&t)) else {
            continue;
        };
        // The use was matched to its new self (it moved up a line): one draft holds both sides.
        let inlined_in = |tokens: Vec<String>| -> Option<Vec<String>> {
            (tokens.iter().filter(|t| **t == name).count() == 1)
                .then(|| tokens.into_iter().flat_map(|t| if t == name { value.clone() } else { vec![t] }).collect())
        };
        let tokens_of = |source: &str, starts: &[usize], n: &SemanticNode| {
            node_text_full(source, starts, n).map(|t| words(t.trim().trim_end_matches(';')))
        };
        let paired: Vec<usize> = changes
            .iter()
            .enumerate()
            .filter(|(j, c)| {
                *j != i
                    && matches!(c.change_type, "MOVE" | "MODIFICATION")
                    && c.old_node.zip(c.new_node).is_some_and(|(old, new)| {
                        tokens_of(old_source, &old_starts, old).and_then(&inlined_in).is_some_and(|expected| {
                            tokens_of(new_source, &new_starts, new).is_some_and(|actual| actual == expected)
                        })
                    })
            })
            .map(|(j, _)| j)
            .collect();
        if let [j] = paired.as_slice() {
            if !drop.contains(&i) && !drop.contains(j) {
                let (old, new) = (changes[*j].old_node.unwrap(), changes[*j].new_node.unwrap());
                let text = |source: &str, starts: &[usize], n: &SemanticNode| {
                    let t = node_text_full(source, starts, n).unwrap_or_default();
                    format!("{}('{}')", n.node_type, t.split_whitespace().collect::<Vec<_>>().join(" ").replace('\'', "\\'"))
                };
                drop.extend([i, *j]);
                additions.push(ChangeDraft {
                    change_type: "MODIFICATION",
                    old_node: Some(old),
                    new_node: Some(new),
                    old_index: None,
                    new_index: None,
                    confidence: declaration.confidence.min(changes[*j].confidence),
                    description: format!(
                        "Inline variable '{name}': {} -> {}",
                        text(old_source, &old_starts, old),
                        text(new_source, &new_starts, new)
                    ),
                    refactoring_kind: None,
                    text_diff: None,
                });
            }
            continue;
        }
        let mut found = Vec::new();
        for (j, usage) in changes.iter().enumerate() {
            let Some(used) = usage.old_node.filter(|n| usage.change_type == "DELETION" && j != i && parent(&n.id) == parent(&bound.id))
            else {
                continue;
            };
            let Some(tokens) = node_text_full(old_source, &old_starts, used).map(|t| words(t.trim().trim_end_matches(';'))) else {
                continue;
            };
            if tokens.iter().filter(|t| **t == name).count() != 1 {
                continue;
            }
            let inlined: Vec<String> =
                tokens.into_iter().flat_map(|t| if t == name { value.clone() } else { vec![t] }).collect();
            for (k, insertion) in changes.iter().enumerate() {
                let Some(new) = insertion.new_node.filter(|_| insertion.change_type == "ADDITION") else { continue };
                if node_text_full(new_source, &new_starts, new).is_some_and(|t| words(t.trim().trim_end_matches(';')) == inlined) {
                    found.push((j, k, used, new));
                }
            }
        }
        if let [(j, k, used, new)] = found.as_slice() {
            if drop.contains(&i) || drop.contains(j) || drop.contains(k) {
                continue;
            }
            drop.extend([i, *j, *k]);
            let text = |source: &str, starts: &[usize], n: &SemanticNode| {
                let t = node_text_full(source, starts, n).unwrap_or_default();
                format!("{}('{}')", n.node_type, t.split_whitespace().collect::<Vec<_>>().join(" ").replace('\'', "\\'"))
            };
            additions.push(ChangeDraft {
                change_type: "MODIFICATION",
                old_node: Some(*used),
                new_node: Some(*new),
                old_index: None,
                new_index: None,
                confidence: declaration.confidence.min(changes[*j].confidence).min(changes[*k].confidence),
                description: format!(
                    "Inline variable '{name}': {} -> {}",
                    text(old_source, &old_starts, used),
                    text(new_source, &new_starts, new)
                ),
                refactoring_kind: None,
                text_diff: None,
            });
        }
    }
    if drop.is_empty() {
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

fn merge_pairs<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    pairs: Vec<(usize, usize)>,
    describe: impl Fn(&SemanticNode, &SemanticNode) -> String,
) {
    if pairs.is_empty() {
        return;
    }
    let mut additions = Vec::new();
    let mut used = std::collections::HashSet::new();
    for (i, j) in pairs {
        let (old, new) = (changes[i].old_node.unwrap(), changes[j].new_node.unwrap());
        used.extend([i, j]);
        additions.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old),
            new_node: Some(new),
            old_index: None,
            new_index: None,
            confidence: changes[i].confidence.min(changes[j].confidence),
            description: describe(old, new),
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

fn longest_common_subsequence(a: &[String], b: &[String]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { above.max(row[j]) };
            diagonal = above;
        }
    }
    row[b.len()]
}

/// Playground sweep: `{ id: id }` -> `{ id }` read as `Delete pair('id')` plus `Insert ->
/// shorthand_property_identifier('id')`; an edited paragraph or statement the matcher did not
/// pair read as a delete plus an insert (MDX, PostScript, SAS). A deleted and an inserted
/// sibling of one type whose texts mostly agree, each the other's only such candidate, are one
/// update. Definitions (nodes with facts) are left to the matcher and rename detection.
pub(crate) fn pair_similar_sibling_replacements(
    changes: &mut Vec<ChangeDraft<'_>>,
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::{line_starts, node_text_full};
    const MAX_CHARS: usize = 200;
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    // Same parent, or (an insertion above shifted it) parents of one type and label in
    // functions of one name.
    let same_place = |old: &SemanticNode, new: &SemanticNode| {
        let (Some(old_parent), Some(new_parent)) = (parent(&old.id), parent(&new.id)) else { return false };
        if old_parent == new_parent {
            return true;
        }
        let (Some(a), Some(b)) = (node_with_id(old_tree, &old_parent), node_with_id(new_tree, &new_parent)) else {
            return false;
        };
        let (scope_a, scope_b) = (enclosing_function(old_tree, &old.id), enclosing_function(new_tree, &new.id));
        a.node_type == b.node_type
            && a.label == b.label
            && old_parent.matches('.').count() == new_parent.matches('.').count()
            && scope_a.node_type == scope_b.node_type
            && scope_a.label == scope_b.label
    };
    let named = |n: &SemanticNode| format!("{}('{}')", n.node_type, n.label.replace('\'', "\\'"));
    let text = |source: &str, starts: &[usize], n: &SemanticNode| {
        node_text_full(source, starts, n).filter(|t| t.chars().count() <= MAX_CHARS).map(|t| words(&t))
    };
    let deletions: Vec<(usize, &SemanticNode, Vec<String>)> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.change_type == "DELETION")
        .filter_map(|(i, c)| c.old_node.and_then(|n| Some((i, n, text(old_source, &old_starts, n)?))))
        .collect();
    let insertions: Vec<(usize, &SemanticNode, Vec<String>)> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.change_type == "ADDITION")
        .filter_map(|(i, c)| c.new_node.and_then(|n| Some((i, n, text(new_source, &new_starts, n)?))))
        .collect();

    // `key: key` -> `key`.
    let mut shorthand = Vec::new();
    for (i, old, old_words) in &deletions {
        if let [key, colon, value] = old_words.as_slice() {
            if colon == ":" && key == value {
                let found: Vec<usize> = insertions
                    .iter()
                    .filter(|(_, new, new_words)| {
                        new.node_type.starts_with("shorthand_property_identifier")
                            && same_place(old, new)
                            && new_words.as_slice() == [key.clone()]
                    })
                    .map(|(j, _, _)| *j)
                    .collect();
                if let [j] = found.as_slice() {
                    shorthand.push((*i, *j));
                }
            }
        }
    }
    let taken: std::collections::HashSet<usize> = shorthand.iter().flat_map(|(i, j)| [*i, *j]).collect();

    let similar = |a: &[String], b: &[String]| {
        let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
        if short.len() < 3 {
            return false;
        }
        let contained = long.windows(short.len()).any(|w| w == short);
        contained || longest_common_subsequence(a, b) * 10 >= long.len() * 7
    };
    let candidates = |old: &SemanticNode, old_words: &[String]| -> Vec<usize> {
        insertions
            .iter()
            .filter(|(j, new, new_words)| {
                !taken.contains(j)
                    && new.facts.is_none()
                    && new.node_type == old.node_type
                    && same_place(old, new)
                    && similar(old_words, new_words)
            })
            .map(|(j, _, _)| *j)
            .collect()
    };
    let mut pairs = Vec::new();
    for (i, old, old_words) in deletions.iter().filter(|(i, old, _)| !taken.contains(i) && old.facts.is_none()) {
        let found = candidates(old, old_words);
        let [j] = found.as_slice() else { continue };
        // The insertion must not be an equally good update of another deletion.
        let (_, new, new_words) = insertions.iter().find(|(k, _, _)| k == j).unwrap();
        let rivals = deletions
            .iter()
            .filter(|(k, other, other_words)| {
                !taken.contains(k)
                    && other.facts.is_none()
                    && other.node_type == new.node_type
                    && same_place(other, new)
                    && similar(other_words, new_words)
            })
            .count();
        if rivals == 1 {
            pairs.push((*i, *j));
        }
    }
    let shorthand_count = shorthand.len();
    shorthand.extend(pairs);
    let shorthand_ids: std::collections::HashSet<String> =
        shorthand[..shorthand_count].iter().filter_map(|(i, _)| changes[*i].old_node.map(|n| n.id.clone())).collect();
    merge_pairs(changes, shorthand, |old, new| {
        if shorthand_ids.contains(&old.id) && new.node_type.starts_with("shorthand_property_identifier") {
            format!("Use shorthand property: {} -> {}", named(old), named(new))
        } else {
            format!("Update {} -> {}", named(old), named(new))
        }
    });
}

/// Playground sweep: CSS `background: blue` -> `background-color: #2563eb` read as `Delete
/// declaration('background')` plus `Insert -> declaration('background-color')` in one rule and
/// as an update in the next; PowerShell `function Greet($Name)` -> `param(...)` read as a
/// deleted parameter list plus an inserted block. A deleted and an inserted node of one type at
/// one position whose names extend one another are one update, and inline parameters replaced
/// by a `param` block in the same function are one move.
pub(crate) fn pair_renamed_slots(changes: &mut Vec<ChangeDraft<'_>>) {
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    let named = |n: &SemanticNode| format!("{}('{}')", n.node_type, n.label.replace('\'', "\\'"));
    let mut pairs = Vec::new();
    let mut used = std::collections::HashSet::new();
    for (i, deletion) in changes.iter().enumerate() {
        let Some(old) = deletion.old_node.filter(|_| deletion.change_type == "DELETION") else { continue };
        let found: Vec<usize> = changes
            .iter()
            .enumerate()
            .filter(|(j, c)| !used.contains(j) && c.change_type == "ADDITION")
            .filter(|(_, c)| {
                c.new_node.is_some_and(|new| {
                    let extended = old.label.len() >= 3
                        && new.label.len() >= 3
                        && old.label != new.label
                        && (new.label.starts_with(&old.label) || old.label.starts_with(&new.label));
                    let same_slot = new.id == old.id
                        && new.node_type == old.node_type
                        && old.facts.is_none()
                        && new.facts.is_none()
                        && extended;
                    let param_block = old.node_type == "function_parameter_declaration"
                        && new.node_type == "param_block"
                        && parent(&old.id).is_some_and(|p| new.id.starts_with(&format!("{p}.")));
                    same_slot || param_block
                })
            })
            .map(|(j, _)| j)
            .collect();
        if let [j] = found.as_slice() {
            used.extend([i, *j]);
            pairs.push((i, *j));
        }
    }
    merge_pairs(changes, pairs, |old, new| {
        if new.node_type == "param_block" {
            format!("Move parameters into a param block: {} -> {}", named(old), named(new))
        } else {
            format!("Update {} -> {}", named(old), named(new))
        }
    });
}

/// Playground sweep: an argument added at a call site read `Insert -> true('true')`. An
/// inserted or deleted direct argument says which call it belongs to.
pub(crate) fn place_argument_edits(
    changes: &mut [ChangeDraft<'_>],
    old_tree: &SemanticNode,
    new_tree: &SemanticNode,
    old_source: &str,
    new_source: &str,
) {
    use crate::source_text::{line_starts, node_text_full};
    let (old_starts, new_starts) = (line_starts(old_source), line_starts(new_source));
    let parent = |id: &str| id.rsplit_once('.').map(|(p, _)| p.to_owned());
    for change in changes.iter_mut() {
        let (node, tree, source, starts) = match change.change_type {
            "ADDITION" => (change.new_node, new_tree, new_source, &new_starts),
            "DELETION" => (change.old_node, old_tree, old_source, &old_starts),
            _ => continue,
        };
        let Some(node) = node else { continue };
        if change.description.contains(" in ") {
            continue;
        }
        let Some(list) = parent(&node.id).and_then(|p| node_with_id(tree, &p)) else { continue };
        if !matches!(list.node_type.as_str(), "argument_list" | "arguments" | "actual_parameters" | "value_arguments") {
            continue;
        }
        let Some(call) = parent(&list.id).and_then(|p| node_with_id(tree, &p)) else { continue };
        let Some(text) = node_text_full(source, starts, call) else { continue };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() <= 60 {
            change.description =
                format!("{} in {}('{}')", change.description, call.node_type, text.replace('\'', "\\'"));
        }
    }
}

/// MetaForge dogfooding: widening `string(255)` to `string(320)` read `Update moved
/// number('255') -> number('320')`, and renaming a field while editing it added `Move
/// assignment('type') -> assignment('type')` for a setting nobody touched. The edit script
/// called these moved because their unmatched parent was first paired as a move, a pairing
/// later dropped as noise. A node that stayed at one id on one line did not move: an unchanged
/// one under a parent the review reports as continuing is not a change at all, and an update with no reported move above it is a plain update.
/// The column is not compared, because a longer name earlier on the line shifts it.
pub(crate) fn unmove_same_place_updates(changes: &mut Vec<ChangeDraft<'_>>) {
    const MOVED: &str = "Update moved ";
    let same_place = |old: &SemanticNode, new: &SemanticNode| {
        old.id == new.id && old.position.start_line == new.position.start_line
    };
    // Parents the review itself reports as continuing (updated or renamed in place). A move
    // between two parents that were never paired is real even at an unchanged id (core#299).
    let continuing: Vec<(String, String)> = changes
        .iter()
        .filter(|c| c.change_type != "MOVE")
        .filter_map(|c| Some((c.old_node?.id.clone(), c.new_node?.id.clone())))
        .collect();
    changes.retain(|change| {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { return true };
        let parent_continues = old.id.rsplit_once('.').zip(new.id.rsplit_once('.')).is_some_and(
            |((old_parent, _), (new_parent, _))| {
                continuing.iter().any(|(o, n)| o == old_parent && n == new_parent)
            },
        );
        !(change.change_type == "MOVE"
            && parent_continues
            && same_place(old, new)
            && old.node_type == new.node_type
            && old.label == new.label
            && old.structural_hash == new.structural_hash)
    });
    let moved_ids: Vec<String> = changes
        .iter()
        .filter(|c| c.change_type == "MOVE")
        .filter_map(|c| c.old_node.map(|n| n.id.clone()))
        .collect();
    for change in changes.iter_mut().filter(|c| c.change_type == "MODIFICATION" && c.description.starts_with(MOVED)) {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { continue };
        let under_move = moved_ids.iter().any(|id| old.id == *id || old.id.starts_with(&format!("{id}.")));
        if same_place(old, new) && !under_move {
            change.description = format!("Update {}", &change.description[MOVED.len()..]);
        }
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    fn node(id: &str, node_type: &str, label: &str, line: u32) -> SemanticNode {
        SemanticNode {
            id: id.into(), node_type: node_type.into(), label: label.into(),
            position: crate::NodePosition { start_line: line, start_col: 4, end_line: line, end_col: 7 },
            structural_hash: String::new(), children: vec![], parent_type: None, type_info: None, facts: None,
        }
    }

    fn draft<'a>(change_type: &'static str, description: &str, old: &'a SemanticNode, new: &'a SemanticNode) -> ChangeDraft<'a> {
        ChangeDraft {
            change_type, old_node: Some(old), new_node: Some(new), old_index: None, new_index: None,
            confidence: 1.0, description: description.into(), refactoring_kind: None, text_diff: None,
        }
    }

    #[test]
    fn an_update_in_place_is_not_called_moved() {
        let (old, new) = (node("0.1.5.2.1.1.0", "number", "255", 6), node("0.1.5.2.1.1.0", "number", "320", 6));
        let mut changes = vec![draft("MODIFICATION", "Update moved number('255') -> number('320')", &old, &new)];
        unmove_same_place_updates(&mut changes);
        assert_eq!(changes[0].description, "Update number('255') -> number('320')");

        // A node that changed line, or sits under a reported move, keeps the wording.
        let shifted = node("0.1.5.2.1.1.0", "number", "320", 9);
        let mut changes = vec![draft("MODIFICATION", "Update moved number('255') -> number('320')", &old, &shifted)];
        unmove_same_place_updates(&mut changes);
        assert!(changes[0].description.starts_with("Update moved "));

        // An untouched node reported as moved to where it already was is not a change.
        let (kept_old, kept_new) = (node("0.1.5.0", "assignment", "type", 6), node("0.1.5.0", "assignment", "type", 6));
        let (field_old, field_new) = (node("0.1.5", "block", "lead.title", 6), node("0.1.5", "block", "lead.job_title", 6));
        let mut changes = vec![
            draft("MODIFICATION", "Update block('lead.title') -> block('lead.job_title')", &field_old, &field_new),
            draft("MOVE", "Move assignment('type') -> assignment('type')", &kept_old, &kept_new),
        ];
        unmove_same_place_updates(&mut changes);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].change_type, "MODIFICATION");

        // Without a continuing parent the move stands: the parents were never paired.
        let mut changes = vec![draft("MOVE", "Move assignment('type') -> assignment('type')", &kept_old, &kept_new)];
        unmove_same_place_updates(&mut changes);
        assert_eq!(changes.len(), 1);

        let (parent_old, parent_new) = (node("0.1.5", "block", "a", 6), node("0.2.5", "block", "a", 6));
        let mut changes = vec![
            draft("MOVE", "Move block('a') -> block('a')", &parent_old, &parent_new),
            draft("MODIFICATION", "Update moved number('255') -> number('320')", &old, &new),
        ];
        unmove_same_place_updates(&mut changes);
        assert!(changes[1].description.starts_with("Update moved "));
    }
}

#[cfg(test)]
mod body_form_tests {
    use super::*;

    fn node(id: &str, node_type: &str, label: &str, span: (u32, u32, u32), children: Vec<SemanticNode>) -> SemanticNode {
        SemanticNode {
            id: id.into(), node_type: node_type.into(), label: label.into(),
            position: crate::NodePosition { start_line: span.0, start_col: span.1, end_line: span.0, end_col: span.2 },
            structural_hash: String::new(), children, parent_type: None, type_info: None, facts: None,
        }
    }

    /// `fun f() {\n  return a + b\n}` and `fun f() = a + b`, as Kotlin's grammar gives them.
    fn trees(operator: &str) -> (String, SemanticNode, String, SemanticNode) {
        let tree = |statement: &str, body: (u32, u32, u32), sum: (u32, u32, u32), operator: &str| {
            let sum = node("0.0.0.0", "binary_expression", operator, sum, vec![]);
            let statement = node("0.0.0", statement, statement, body, vec![sum]);
            node("0", "function_declaration", "f", (0, 0, 1), vec![node("0.0", "function_body", "function_body", body, vec![statement])])
        };
        (
            "fun f() {\n  return a + b\n}\n".into(),
            tree("return_statement", (1, 2, 14), (1, 9, 14), "+"),
            format!("fun f() = a {operator} b\n"),
            tree("expression_statement", (0, 10, 15), (0, 10, 15), operator),
        )
    }

    fn describe(change_type: &'static str, depth: usize, operator: &str) -> (&'static str, String) {
        let (old_source, old_tree, new_source, new_tree) = trees(operator);
        fn at(tree: &SemanticNode, depth: usize) -> &SemanticNode {
            (0..depth).fold(tree, |node, _| &node.children[0])
        }
        let mut changes = vec![ChangeDraft {
            change_type, old_node: Some(at(&old_tree, depth)), new_node: Some(at(&new_tree, depth)),
            old_index: None, new_index: None, confidence: 1.0, description: "Update x".into(),
            refactoring_kind: None, text_diff: None,
        }];
        name_body_form_changes(&mut changes, &old_tree, &new_tree, &old_source, &new_source);
        (changes[0].change_type, changes[0].description.clone())
    }

    /// Without its `return`, the function gives nothing back.
    #[test]
    fn a_return_that_is_lost_is_not_a_change_of_form() {
        let tree = |statement: &str, start: u32| {
            let call = node("0.0.0.0", "call", "compute", (1, start, start + 9), vec![]);
            let statement = node("0.0.0", statement, statement, (1, 2, start + 9), vec![call]);
            node("0", "function_definition", "f", (0, 0, 1), vec![node("0.0", "block", "block", (1, 2, start + 9), vec![statement])])
        };
        let (old_tree, new_tree) = (tree("return_statement", 9), tree("expression_statement", 2));
        fn call(tree: &SemanticNode) -> Option<&SemanticNode> {
            Some(&tree.children[0].children[0].children[0])
        }
        fn statement(tree: &SemanticNode) -> Option<&SemanticNode> {
            Some(&tree.children[0].children[0])
        }
        for (change_type, old_node, new_node) in [
            ("MOVE", call(&old_tree), call(&new_tree)),
            ("MODIFICATION", statement(&old_tree), statement(&new_tree)),
        ] {
            let mut changes = vec![ChangeDraft {
                change_type, old_node, new_node, old_index: None, new_index: None, confidence: 1.0,
                description: "Update x".into(), refactoring_kind: None, text_diff: None,
            }];
            name_body_form_changes(&mut changes, &old_tree, &new_tree, "def f():\n  return compute()\n", "def f():\n  compute()\n");
            assert_eq!((changes[0].change_type, changes[0].description.as_str()), (change_type, "Update x"));
        }
    }

    #[test]
    fn an_expression_that_moves_out_of_its_return_is_a_change_of_form() {
        let converted = "Convert block body to expression body: return_statement('return a + b') -> expression_statement('a + b')";
        assert_eq!(describe("MOVE", 3, "+"), ("MODIFICATION", converted.into()));
    }

    /// The statements are called `return_statement` and `expression_statement`. That says nothing
    /// about the `+` and the `-` in them.
    #[test]
    fn another_operator_is_not_only_a_change_of_form() {
        assert_eq!(describe("MODIFICATION", 2, "-").1, "Update x");
        assert!(describe("MODIFICATION", 2, "+").1.starts_with("Convert block body"));
        assert_eq!(describe("MOVE", 3, "-"), ("MOVE", "Update x".into()));
    }
}
