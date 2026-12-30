//! Say what changed in the words a reviewer would use.
//!
//! The passes before this one describe a change by its syntax nodes:
//! `Update integer_scalar('3') -> integer_scalar('5') in block_mapping_pair('retries')`. That is
//! exact, but it is the parser's language. This last step says the same thing as
//! `Change server.retries from 3 to 5`, and names the place: the full key in a configuration
//! file, or the enclosing function or class in code.
//!
//! It runs once, where every review route meets, and only touches the wording. A description it
//! cannot take apart with certainty is left exactly as it was, and quoted source is never altered.
use crate::uast::{is_ident_byte, label_ends, place_kind};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Longest name shown as a place. Longer labels are source text and not names.
const MAX_NAME: usize = 80;
/// Longest value repeated when a whole key is added or removed.
const MAX_VALUE: usize = 60;
/// Longest text shown whole. A longer one is cut to what differs.
const MAX_TEXT: usize = 120;
/// Characters kept on each side of the difference in a longer text.
const CONTEXT: usize = 30;

#[derive(Debug, PartialEq)]
enum Part<'a> {
    /// The engine's own wording.
    Text(&'a str),
    /// `word('label')`. The word is empty in `Rename f('a') -> ('b')`.
    Node(&'a str, &'a str),
    /// A quoted label on its own.
    Quote(&'a str),
}

/// Take a description apart. `None` when a label is not closed, so nothing is guessed.
fn parts(description: &str) -> Option<Vec<Part<'_>>> {
    let bytes = description.as_bytes();
    let mut out = Vec::new();
    let (mut text_start, mut i) = (0, 0);
    while i < bytes.len() {
        let quote = bytes[i];
        if quote != b'\'' && quote != b'"' {
            i += 1;
            continue;
        }
        let in_paren = i > text_start && bytes[i - 1] == b'(';
        let close = (i + 1..bytes.len())
            .find(|&j| bytes[j] == quote && label_ends(&description[j + 1..], in_paren))?;
        let label = &description[i + 1..close];
        let word_end = if in_paren { i - 1 } else { i };
        let word_start = if in_paren {
            (text_start..word_end).rev().take_while(|&j| is_ident_byte(bytes[j])).last().unwrap_or(word_end)
        } else {
            word_end
        };
        if word_start > text_start {
            out.push(Part::Text(&description[text_start..word_start]));
        }
        out.push(if in_paren { Part::Node(&description[word_start..word_end], label) } else { Part::Quote(label) });
        i = close + 1 + usize::from(in_paren);
        text_start = i;
    }
    if text_start < bytes.len() {
        out.push(Part::Text(&description[text_start..]));
    }
    Some(out)
}

/// The everyday word for a node type.
fn noun(word: &str) -> String {
    let plain = match word {
        "block_mapping_pair" | "flow_pair" | "pair" | "setting" => "key",
        "block_sequence_item" => "list item",
        "block_mapping" | "flow_mapping" => "entry",
        "table_array_element" => "table",
        "expression_statement" | "ps_statement" => "statement",
        "identifier" | "property_identifier" | "type_identifier" | "field_identifier" => "name",
        "binary_operation" | "unary_operation" | "logical_operation" | "parenthesized_expression" => "expression",
        "conditional" => "condition",
        "primitive_type" | "predefined_type" => "type",
        "rule_set" => "rule",
        "variable_declaration" | "lexical_declaration" | "variable_declarator" => "variable",
        "assignment_statement" => "assignment",
        "array" | "sequence" | "flow_sequence" | "block_sequence" => "list",
        "where" => "WHERE clause",
        "from" => "FROM clause",
        "from_instruction" => "base image",
        "msgstr" => "translation",
        _ if is_text(word) => "text",
        _ if is_number(word) => "number",
        "relation" => "table",
        "jsx_text" => "text",
        "order_target" => "sort order",
        "order_by" => "ORDER BY clause",
        "from_clause" => "FROM clause",
        "where_clause" => "WHERE clause",
        // dbt
        "jinja_call" => "call",
        "jinja_name" => "name",
        "jinja_argument" => "argument",
        "jinja_parameter" => "parameter",
        "jinja_macro" => "macro",
        "jinja_operation" | "jinja_choice" => "expression",
        "jinja_list" | "jinja_tuple" => "list",
        "jinja_if" | "jinja_elif" => "{% if %} block",
        "jinja_else" => "{% else %} branch",
        "jinja_for" => "{% for %} loop",
        "jinja_set" => "{% set %}",
        "jinja_condition" => "condition",
        "templated_name" => "name",
        "templated_string" => "text",
        "cte" => "CTE",
        // `interface_declaration` is an interface.
        _ => return word.strip_suffix("_declaration").or_else(|| word.strip_suffix("_definition"))
            .unwrap_or(word).replace('_', " "),
    };
    plain.to_owned()
}

fn is_text(word: &str) -> bool {
    matches!(word, "string" | "string_literal" | "string_lit" | "string_fragment" | "string_content"
        | "template_literal" | "plain_scalar" | "block_scalar" | "double_quote_scalar"
        | "single_quote_scalar" | "interpreted_string_literal" | "raw_string_literal"
        | "jinja_string" | "string_text")
}

fn is_number(word: &str) -> bool {
    matches!(word, "number" | "integer" | "float" | "integer_scalar" | "float_scalar" | "int_literal"
        | "integer_literal" | "float_literal" | "decimal_integer_literal" | "number_literal" | "numeric_lit"
        | "jinja_number")
}

/// A value, whose own text says everything: "from 3 to 5" needs no "number".
fn is_value(word: &str) -> bool {
    is_text(word) || is_number(word)
        || matches!(word, "literal" | "literal_value" | "property_value" | "setting_value" | "declaration_value"
            | "assignment_value" | "variable_value" | "value_body" | "true" | "false" | "null" | "boolean" | "bool_lit"
            | "boolean_scalar" | "null_scalar" | "char_literal" | "identifier" | "property_identifier"
            | "type_identifier" | "field_identifier")
}

/// Code that is quoted whole, so its text already shows what it is.
fn is_code(word: &str) -> bool {
    matches!(word, "expression_statement" | "return" | "call" | "command" | "conditional" | "loop"
        | "comparison" | "binary_operation" | "unary_operation" | "logical_operation" | "statement"
        | "parenthesized_expression" | "where" | "from") || word.ends_with("_expression")
}

/// The source text behind a label. The passes before this one write `'` as `\'` so that it cannot
/// end the label; a label with a bare `'` was not escaped and is left alone.
fn unescaped(label: &str) -> String {
    let b = label.as_bytes();
    let all = b.iter().enumerate().filter(|(_, c)| **c == b'\'').all(|(i, _)| i > 0 && b[i - 1] == b'\\');
    if all { label.replace("\\'", "'") } else { label.to_owned() }
}

/// Quote source text. Its own quotes serve when it has them, a plain number, `true`, `false` or
/// `null` needs none, and text that holds a `'` is put in `"` when it can be.
fn quoted(label: &str) -> String {
    let label = &unescaped(label);
    let b = label.as_bytes();
    let own_quotes = b.len() >= 2 && matches!(b[0], b'"' | b'\'' | b'`') && b[b.len() - 1] == b[0]
        && !label[1..label.len() - 1].contains(b[0] as char);
    let number = b.first().is_some_and(|c| c.is_ascii_digit() || *c == b'-')
        && b.iter().any(u8::is_ascii_digit)
        && b.iter().all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_'))
        && label.matches('.').count() < 2;
    if own_quotes || number || matches!(label.as_str(), "true" | "false" | "null") {
        label.to_owned()
    } else if label.contains('\'') && !label.contains('"') {
        format!("\"{label}\"")
    } else {
        format!("'{label}'")
    }
}

/// Quote the label of a node. Text keeps its quotes even when it looks like a number: the string
/// `1.0` and the number `1.0` are different values.
fn quoted_as(word: &str, label: &str) -> String {
    let text = quoted(label);
    // YAML's unquoted `2` is a plain scalar, and not text.
    if ((is_text(word) && word != "plain_scalar") || matches!(word, "text" | "jsx_text" | "paragraph")) && !text.starts_with(['"', '\'', '`']) {
        format!("'{text}'")
    } else {
        text
    }
}

/// The part of two long texts that differs, with some words around it, and on one line. Short
/// texts are kept whole. Every space is kept: in a string (`exact`) a line break and a tab show as
/// `\n` and `\t`, and in code only the indentation of the next line is left out.
fn excerpts(old: &str, new: &str, exact: bool) -> (String, String) {
    let visible = |s: &str| s.replace("\r\n", "\n").replace('\n', "\\n").replace('\t', "\\t");
    let one_line = |s: &str| if exact { visible(s) } else {
        visible(&s.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" "))
    };
    let (a, b) = (one_line(old), one_line(new));
    // Only the lines differ: joining them would hide the whole change.
    let (a, b) = if a == b { (visible(old), visible(new)) } else { (a, b) };
    let (a, b) = if a == b { (old.to_owned(), new.to_owned()) } else { (a, b) };
    if a.chars().count().max(b.chars().count()) <= MAX_TEXT {
        return (a, b);
    }
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
    let end = x[start..].iter().rev().zip(y[start..].iter().rev()).take_while(|(p, q)| p == q).count();
    let cut = |t: &[char]| {
        let mut from = start.saturating_sub(CONTEXT);
        while from > 0 && !t[from - 1].is_whitespace() && start - from < 2 * CONTEXT {
            from -= 1;
        }
        let mut to = (t.len() - end + CONTEXT).min(t.len());
        while to < t.len() && !t[to].is_whitespace() && to < t.len() - end + 2 * CONTEXT {
            to += 1;
        }
        let mut text: String = t[from..to].iter().collect();
        if text.chars().count() > 2 * MAX_TEXT {
            text = text.chars().take(2 * MAX_TEXT).collect();
            to = 0;
        }
        format!("{}{}{}", if from > 0 { "…" } else { "" }, text.trim(), if to < t.len() { "…" } else { "" })
    };
    (cut(&x), cut(&y))
}

/// `if_statement('if_statement')`: the label repeats the type because the node has no name.
fn unnamed(word: &str, label: &str, types: &[&str]) -> bool {
    label.is_empty() || label == word || (label.contains('_') && types.contains(&label))
}

/// A node with its noun: `function 'total'`, or `if statement` when it has no name.
fn named(word: &str, label: &str, types: &[&str]) -> String {
    if unnamed(word, label, types) {
        return noun(if label.is_empty() { word } else { label });
    }
    // HCL labels a block with all its words: `resource aws_s3_bucket logs`.
    if let Some((first, name)) = label.split_once(' ').filter(|(first, _)| {
        word == "block" && first.bytes().all(is_ident_byte) && !label.contains(['(', '{', '=', ';', '\n'])
    }) {
        return format!("{first} {}", quoted(name));
    }
    let noun = noun(word);
    if let "[]" | "{}" = label {
        return format!("empty {noun}");
    }
    if word.is_empty() || is_value(word) {
        quoted_as(word, label)
    } else if noun.strip_prefix(&label.to_lowercase()).is_some_and(|rest| rest.starts_with(' ')) {
        // `expose_instruction('EXPOSE')`: the label only repeats the noun.
        noun
    } else {
        format!("{noun} {}", quoted_as(word, label))
    }
}

/// A node as the place of a change. Text needs its noun here: "in text 'x'", not "in 'x'".
fn within(word: &str, label: &str, types: &[&str]) -> String {
    if is_value(word) && !unnamed(word, label, types) {
        format!("{} {}", noun(word), quoted_as(word, label))
    } else {
        named(word, label, types)
    }
}

/// `'a' to 'b'` with the noun once, or on each side when the reader needs it to tell them apart.
/// `None` when the two read the same, so there is nothing to put in a "from ... to ...".
fn both(old: (&str, &str), new: (&str, &str), types: &[&str], from: bool) -> Option<String> {
    let lead = if from { "from " } else { "" };
    let same_noun = noun(old.0) == noun(new.0);
    let (no_old, no_new) = (unnamed(old.0, old.1, types), unnamed(new.0, new.1, types));
    if same_noun && old.1 == new.1 {
        return None;
    }
    if no_old || no_new || matches!(old.1, "[]" | "{}") || matches!(new.1, "[]" | "{}") {
        // A list or an object without a label of its own is one with something in it.
        let side = |(word, label): (&str, &str), unnamed: bool| {
            let text = named(word, label, types);
            if unnamed && same_noun { format!("non-empty {text}") } else { text }
        };
        return Some(format!("{lead}{} to {}", side(old, no_old && !old.1.is_empty()), side(new, no_new)));
    }
    let (a, b) = excerpts(&unescaped(old.1), &unescaped(new.1), is_text(old.0) || is_text(new.0));
    let (qa, qb) = (quoted_as(old.0, &a), quoted_as(new.0, &b));
    let shown = |word: &str| is_value(word) || is_code(word);
    let look_alike = a.trim_matches(['"', '\'']) == b.trim_matches(['"', '\'']);
    if same_noun || (shown(old.0) && shown(new.0) && !look_alike) {
        let noun = if from || shown(old.0) { String::new() } else { format!("{} ", noun(old.0)) };
        return Some(format!("{lead}{noun}{qa} to {qb}"));
    }
    Some(format!("{lead}{} {qa} to {} {qb}", noun(old.0), noun(new.0)))
}

/// Where a changed node is.
#[derive(Default, Clone, Debug)]
struct Place {
    /// The full key, `server.ports[0].name`, of the nearest key around the node.
    key: Option<String>,
    /// The node is that key's whole value, so "from ... to ..." is true of the key.
    whole_value: bool,
    /// The label of the nearest key on its own, to recognise it in the description.
    nearest_key: String,
    /// `function 'Cart.total'` or `resource 'aws_s3_bucket logs'`.
    container: Option<String>,
    /// The node is the key's own name, and this is the path of the key around it.
    renamed_in: Option<String>,
    /// The node is part of an import.
    import: bool,
}

fn field<'a>(node: &'a Value, name: &str) -> &'a str {
    node[name].as_str().unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

fn is_name(label: &str, node_type: &str) -> bool {
    !label.is_empty() && label != node_type && label.len() <= MAX_NAME && !label.contains(['\n', '=', '(', '{', '\''])
}

fn is_key(node: &Value, ancestors: &[&Value]) -> bool {
    let (kind, label) = (field(node, "node_type"), field(node, "label"));
    if !is_name(label, kind) {
        return false;
    }
    match kind {
        kind if is_key_type(kind) => true,
        // An INI section, not a chapter of a document.
        "section" => children(node).iter().any(|c| matches!(field(c, "node_type"), "setting" | "section_name")),
        // CSS `color: red`, not a declaration in code.
        "declaration" => children(node).iter().any(|c| field(c, "node_type").contains("property")
            || field(c, "node_type") == "declaration_value"),
        // HCL, not markup.
        "attribute" => !ancestors.iter().any(|a| {
            let t = field(a, "node_type");
            t.contains("element") || t.contains("tag")
        }),
        _ => false,
    }
}

fn is_key_type(word: &str) -> bool {
    matches!(word, "block_mapping_pair" | "flow_pair" | "pair" | "setting" | "table" | "table_array_element" | "jinja_argument")
}

fn is_index(label: &str) -> bool {
    label.strip_prefix('[').and_then(|l| l.strip_suffix(']'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Append one key to a dotted path, quoting it when it holds a dot or a space of its own.
fn push_key(path: &mut String, key: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    if key.contains(['.', ' ']) && !key.starts_with('"') {
        path.push_str(&format!("\"{key}\""));
    } else {
        path.push_str(key);
    }
}

/// The noun of a declaration that is a place although it is no class and no function: an object, an
/// enum and its entries, a property. *node* is what changed: its own name does not place it.
///
/// Only for the languages whose parsers give the declaration a name and `declaration_words` does
/// not name them.
fn declared(at: &Value, above: &[&Value], node: &Value, in_function: bool, language: &str) -> Option<String> {
    let (kind, label) = (field(at, "node_type"), field(at, "label"));
    if !matches!(language, "kotlin" | "swift" | "groovy") || !is_name(label, kind) || label.contains(' ') {
        return None;
    }
    let is_own_name = field(node, "label") == label && matches!(field(node, "node_type"), "identifier" | "type_identifier")
        && children(at).iter().any(|c| c["id"] == node["id"] || children(c).first().is_some_and(|c| c["id"] == node["id"]));
    if is_own_name {
        return None;
    }
    match kind {
        "object_declaration" | "enum_declaration" | "interface_declaration" | "struct_declaration" | "protocol_declaration"
        | "extension_declaration" | "actor_declaration" | "trait_declaration" => Some(noun(kind)),
        "type_alias" | "typealias_declaration" => Some("type alias".to_owned()),
        "enum_constant" => Some("enum constant".to_owned()),
        "property_declaration" | "field_declaration" | "variable_declaration" | "local_variable_declaration" => {
            // Not one in a function or a block: there the function is the better place.
            let is_member = above.last().is_some_and(|parent| above.len() == 1 || field(parent, "node_type").ends_with("_body"));
            (is_member && !in_function).then(|| match kind {
                "local_variable_declaration" => "variable".to_owned(),
                // Swift: `var a` in a type.
                "variable_declaration" if above.len() > 1 => "property".to_owned(),
                _ => noun(kind),
            })
        }
        _ => None,
    }
}

/// Describe the place of the node at the end of `chain` (the root first, the node last).
fn place(chain: &[&Value], language: &str) -> Place {
    let mut out = Place::default();
    let Some((node, ancestors)) = chain.split_last() else { return out };
    let (mut path, mut above) = (String::new(), String::new());
    let mut names: Vec<&str> = Vec::new();
    let mut kind_word = String::new();
    // Where the last name was found, for a member to know that it stands directly in it.
    let mut in_function = false;
    let mut last_key = None;
    for (i, a) in ancestors.iter().enumerate() {
        let (node_type, label) = (field(a, "node_type"), field(a, "label"));
        if is_key(a, &ancestors[..i]) {
            above = path.clone();
            push_key(&mut path, label);
            last_key = Some(i);
            out.nearest_key = label.to_owned();
        } else if is_index(label) && last_key.is_some() {
            path.push_str(label);
        } else if node_type == "block" && is_name(label, node_type) {
            // A labelled block is HCL's: `resource aws_s3_bucket logs`.
            out.container = Some(match label.split_once(' ') {
                Some((word, name)) => format!("{word} {}", quoted(name)),
                None => label.to_owned(),
            });
        } else if node_type == "jinja_call" && is_name(label, node_type) {
            out.container = Some(format!("{label}()"));
        } else if (node_type == "jinja_macro" || (node_type == "cte" && language == crate::parser_registry::TEMPLATE)) && is_name(label, node_type) {
            out.container = Some(format!("{} {}", noun(node_type), quoted(label)));
        } else if node_type == "rule_set" && is_name(label, node_type) && label.contains(['.', '#', ':', '*', ' ']) {
            // A selector. Without a mark of its own it may be the parser's word for one.
            out.container = Some(format!("rule {}", quoted(label)));
        } else if let Some(word) = declared(a, &ancestors[..i], node, in_function, language) {
            path.clear();
            last_key = None;
            names.push(label);
            kind_word = word;
        } else {
            let word = match place_kind(node_type, language) {
                Some("function") => "function",
                Some("class") if node_type.contains("class") => "class",
                Some("import") => {
                    out.import = true;
                    continue;
                }
                _ => continue,
            };
            // `const f = () => ...` names the function through the variable that holds it.
            let holder = i.checked_sub(1).map(|p| ancestors[p])
                .filter(|p| field(p, "node_type") == "variable_declarator");
            let name = std::iter::once(*a).chain(holder)
                .find(|n| is_name(field(n, "label"), field(n, "node_type"))).map(|n| field(n, "label"));
            let Some(name) = name.filter(|n| !n.contains(' ')) else { continue };
            // Keys outside a function do not locate anything inside it.
            path.clear();
            last_key = None;
            names.push(name);
            kind_word = word.to_owned();
            in_function |= word == "function";
        }
    }
    if !names.is_empty() {
        out.container = Some(format!("{kind_word} {}", quoted(&names.join("."))));
    }
    if let Some(k) = last_key {
        // Every step from the key down to the node must have a single way to go. The first of
        // several children of the pair itself is the key's own name, not its value.
        let below = &chain[k..];
        let value_side = match children(below[0]) {
            [_] => true,
            [_, .., last] => std::ptr::eq(last, below[1]) && children(below[0]).len() == 2,
            [] => false,
        };
        if let [name, _] = children(below[0]) {
            out.renamed_in = std::ptr::eq(name, below[1]).then_some(above);
        }
        out.whole_value = !matches!(field(below[0], "node_type"), "table" | "table_array_element" | "section")
            && value_side
            && below[1..below.len() - 1].iter().all(|n| {
                children(n).len() == 1 && !["array", "sequence", "list", "object", "call"].iter()
                    .any(|w| field(n, "node_type").contains(w))
            });
    }
    // The changed node may itself be a key, or an entry of a list under one.
    let label = field(node, "label");
    let key = is_key(node, ancestors);
    if key || (is_index(label) && last_key.is_some()) {
        if key { push_key(&mut path, label) } else { path.push_str(label) }
        out.nearest_key = label.to_owned();
        out.whole_value = false;
        out.renamed_in = None;
    }
    if !path.is_empty() {
        out.key = Some(path);
    }
    out
}

/// The places of the wanted nodes, found in one walk of the tree.
fn places(tree: &Value, wanted: &HashSet<&str>, language: &str) -> HashMap<String, Place> {
    let mut found = HashMap::new();
    if wanted.is_empty() || !tree.is_object() {
        return found;
    }
    // An explicit stack: generated files nest deeper than the thread's stack allows.
    let mut chain: Vec<&Value> = Vec::new();
    let mut stack: Vec<(&Value, usize)> = vec![(tree, 0)];
    while let Some((node, depth)) = stack.pop() {
        chain.truncate(depth);
        chain.push(node);
        let id = field(node, "id");
        if wanted.contains(id) && !found.contains_key(id) {
            found.insert(id.to_owned(), place(&chain, language));
            if found.len() == wanted.len() {
                break;
            }
        }
        stack.extend(children(node).iter().rev().map(|c| (c, depth + 1)));
    }
    found
}

/// The one short value of a key: `true` in `ssl: true`. `None` for a map or a list.
fn sole_value(node: &Value) -> Option<String> {
    let mut at = match children(node) {
        // YAML's `ssl:` has only its key.
        [_] if matches!(field(node, "node_type"), "block_mapping_pair" | "flow_pair") => return None,
        [value] => value,
        [_, value] => value,
        _ => return None,
    };
    loop {
        match children(at) {
            [] => break,
            // `"x"` in HCL is a literal around a string around its text: the outer one is enough.
            [_] if is_value(field(at, "node_type")) && !unnamed(field(at, "node_type"), field(at, "label"), &[]) => break,
            // Only a wrapper that says nothing itself: the `5` in `[5]`, `{q = 5}` or `f(5)` is not the value.
            [only] if is_value(field(at, "node_type")) || matches!(field(at, "node_type"), "flow_node" | "block_node" | "expression") => at = only,
            _ => return None,
        }
    }
    let (word, label) = (field(at, "node_type"), field(at, "label"));
    (is_value(word) && !label.is_empty() && label.len() <= MAX_VALUE && !label.contains('\n')
        && (label != word || matches!(label, "true" | "false" | "null")))
        .then(|| quoted_as(word, label))
}

fn reworded(description: &str, change: &Value, at: &Place) -> Option<String> {
    use Part::{Node, Quote, Text};
    let parts = parts(description)?;
    let types: Vec<&str> = ["old_node", "new_node"].iter().map(|s| field(&change[*s], "node_type"))
        .filter(|t| !t.is_empty()).collect();
    let types = types.as_slice();
    let container = at.container.as_ref().map(|c| format!(" in {c}")).unwrap_or_default();
    // The parent the engine named is the nearest key: the full key says it better.
    let own_key = |label: &str| at.key.as_deref().filter(|_| label == at.nearest_key);
    let node = |word: &str, label: &str| named(word, label, types);
    let change_in = |old: (&str, &str), new: (&str, &str), parent: Option<(&str, &str)>| {
        let key = match parent {
            Some((_, label)) => own_key(label),
            None => at.key.as_deref(),
        };
        if let Some(around) = at.renamed_in.as_ref().filter(|_| key.is_some() && is_value(old.0) && is_value(new.0) && old.1 != new.1) {
            let around = if around.is_empty() { String::new() } else { format!(" in {around}") };
            return format!("Rename key {} to {}{around}{container}", quoted(old.1), quoted(new.1));
        }
        let Some(what) = both(old, new, types, key.is_some() && at.whole_value) else {
            // The same words on both sides: say where to look instead of repeating them.
            return match (key, parent) {
                (Some(key), _) => format!("Change {key}{container}"),
                (None, Some((word, label))) => format!("Change {} in {}", node(new.0, new.1), within(word, label, types)),
                (None, None) => format!("Change {}{container}", node(new.0, new.1)),
            };
        };
        match (key, parent) {
            (Some(key), _) if at.whole_value => format!("Change {key} {what}{container}"),
            (Some(key), _) => format!("Change {what} in {key}{container}"),
            (None, Some((word, label))) => format!("Change {what} in {}", within(word, label, types)),
            (None, None) if at.import && is_value(old.0) => format!("Change import {what}{container}"),
            (None, None) => format!("Change {what}{container}"),
        }
    };
    let whole = |verb: &str, word: &str, label: &str, side: &str, value: &str| {
        // A whole key was added or removed.
        if let Some(key) = own_key(label).filter(|_| field(&change[side], "label") == label) {
            let value = sole_value(&change[side]).map(|v| format!("{value} {v}")).unwrap_or_default();
            let value = if value.starts_with(" (") { format!("{value})") } else { value };
            return format!("{verb} {key}{value}{container}");
        }
        let place = at.key.as_ref().map(|k| format!(" in {k}")).unwrap_or_default();
        format!("{verb} {}{place}{container}", node(word, label))
    };
    Some(match parts.as_slice() {
        [Text("Update "), Node(aw, a), Text(" -> "), Node(bw, b)] => change_in((aw, a), (bw, b), None),
        [Text("Update "), Node(aw, a), Text(" -> "), Node(bw, b), Text(" in "), Node(pw, p)] =>
            change_in((aw, a), (bw, b), Some((pw, p))),
        [Text("Update "), Node(w, k), Text(": "), Quote(a), Text(" -> "), Quote(b)] => {
            let key = own_key(k).map_or_else(|| node(w, k), str::to_owned);
            if a == b {
                return Some(format!("Change {key}{container}"));
            }
            format!("Change {key} from {} to {}{container}", quoted(a), quoted(b))
        }
        [Text("Update signature " | "Change signature "), Node(w, k), Text(": "), Quote(a), Text(" -> "), Quote(b)] =>
            format!("Change signature of {} from {} to {}", node(w, k), quoted(a), quoted(b)),
        [Text("Insert -> "), Node(w, l)] => whole("Add", w, l, "new_node", " with value"),
        [Text("Delete "), Node(w, l)] => whole("Remove", w, l, "old_node", " (was"),
        [Text("Insert -> "), Node(w, l), Text(" in "), Node(pw, p)] =>
            format!("Add {} to {}", node(w, l), own_key(p).map_or_else(|| within(pw, p, types), str::to_owned)),
        [Text("Delete "), Node(w, l), Text(" in "), Node(pw, p)] =>
            format!("Remove {} from {}", node(w, l), own_key(p).map_or_else(|| within(pw, p, types), str::to_owned)),
        [Text("Move "), Node(aw, a), Text(" -> "), Node(bw, b)] if a == b && noun(aw) == noun(bw) =>
            format!("Move {}{container}", node(aw, a)),
        [Text("Rename "), Node(aw, a), Text(" -> "), Node("", b)] => {
            // `Rename output 'a' to 'b'`: a block's first word is its kind, and is said once.
            let kind = a.split_once(' ').filter(|_| *aw == "block").map(|(kind, _)| format!("{kind} "));
            let new = kind.and_then(|kind| b.strip_prefix(kind.as_str())).unwrap_or(b);
            format!("Rename {} to {}", node(aw, a), quoted(new))
        }
        [Text(verb), Quote(a), Text(" -> "), Quote(b)] if verb.starts_with("Rename ") || verb.starts_with("Change ") =>
            format!("{verb}{} to {}{container}", quoted(a), quoted(b)),
        [Text(verb), Quote(a), Text(" -> "), Quote(b), Text(" in "), Node(w, p)] if verb.starts_with("Rename ") =>
            format!("{verb}{} to {} in {}", quoted(a), quoted(b), within(w, p, types)),
        [Text("Change "), Quote(a), Text(" to "), Quote(b), Text(" in "), Node(w, p)] =>
            format!("Change {} to {} in {}", quoted(a), quoted(b),
                own_key(p).map_or_else(|| within(w, p, types), str::to_owned)),
        [Text("Move "), Node(w, l), Text(rest)] if rest.starts_with(" from position ") => {
            // The list is the place: `servers`, not the entry's own `servers[1]`.
            let list = at.key.as_deref().map(|key| match key.rsplit_once('[') {
                Some((list, _)) if key.ends_with(']') => list,
                _ => key,
            });
            let list = list.filter(|_| !is_key_type(w)).map(|key| format!(" in {key}")).unwrap_or_default();
            format!("Move {}{rest}{list}{container}", node(w, l))
        }
        [Text(verb @ ("Add " | "Remove " | "Change ")), Quote(a), Text(rest)] =>
            format!("{verb}{}{}", quoted(a), plain_place(rest)),
        [Text("Change "), Quote(a), Text(" to "), Quote(b), Text(rest)] =>
            format!("Change {} to {}{}", quoted(a), quoted(b), plain_place(rest)),
        // Any other sentence keeps its shape, with plain nouns.
        parts => parts.iter().enumerate().map(|(i, part)| match part {
            Text(text) if i == 0 && text.starts_with("Insert ") => format!("Add {}", &text["Insert ".len()..]),
            Text(text) if i == 0 && text.starts_with("Delete ") => format!("Remove {}", &text["Delete ".len()..]),
            Text(text) => (*text).to_owned(),
            Node("", label) => format!("('{label}')"),
            Node(word, label) => node(word, label),
            Quote(label) => quoted(label),
        }).collect(),
    })
}

/// ` in field_expression`: a parent the engine named by its type only.
fn plain_place(rest: &str) -> String {
    match rest.strip_prefix(" in ").or_else(|| rest.strip_prefix(" to ")).or_else(|| rest.strip_prefix(" from ")) {
        Some(word) if word.bytes().all(is_ident_byte) =>
            format!("{}{}", &rest[..rest.len() - word.len()], noun(word)),
        _ => rest.to_owned(),
    }
}

/// An operator is given an ID under its expression's (`0.3.1.op0`) and is not in the tree itself.
fn in_tree(id: &str) -> &str {
    match id.rsplit_once('.') {
        Some((parent, last)) if last.starts_with("op") => parent,
        _ => id,
    }
}

/// Reword every description. See the module documentation.
pub(crate) fn reword(changes: &mut [Value], old_tree: &Value, new_tree: &Value, language: &str) {
    let ids = |side: &str| changes.iter().filter_map(|c| c[side]["id"].as_str().map(in_tree)).collect::<HashSet<_>>();
    let new_places = places(new_tree, &ids("new_node"), language);
    let old_places = places(old_tree, &ids("old_node"), language);
    for change in changes {
        let Some(description) = change["description"].as_str() else { continue };
        let at = |side: &str, places: &HashMap<String, Place>|
            change[side]["id"].as_str().and_then(|id| places.get(in_tree(id))).cloned();
        let place = at("new_node", &new_places).or_else(|| at("old_node", &old_places)).unwrap_or_default();
        if let Some(text) = reworded(description, change, &place).filter(|text| text != description) {
            change["description"] = json!(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, node_type: &str, label: &str, children: Vec<Value>) -> Value {
        json!({"id": id, "node_type": node_type, "label": label, "children": children})
    }

    fn say(description: &str, old: Option<&Value>, new: Option<&Value>, tree: &Value, language: &str) -> String {
        let mut changes = vec![json!({"description": description, "old_node": old, "new_node": new})];
        reword(&mut changes, tree, tree, language);
        changes[0]["description"].as_str().unwrap().to_owned()
    }

    #[test]
    fn a_configuration_value_is_named_by_its_full_key() {
        let port = n("0.0.0.1", "integer_scalar", "5433", vec![]);
        let item = n("0.0.1.1.0", "plain_scalar", "c", vec![]);
        let tree = n("0", "document", "document", vec![n("0.0", "block_mapping_pair", "database", vec![
            n("0.0.0", "block_mapping_pair", "port", vec![n("0.0.0.0", "plain_scalar", "port", vec![]), port.clone()]),
            n("0.0.1", "block_mapping_pair", "replicas", vec![
                n("0.0.1.0", "plain_scalar", "replicas", vec![]),
                n("0.0.1.1", "flow_sequence", "flow_sequence", vec![item.clone()])]),
        ])]);
        assert_eq!(say("Update integer_scalar('5432') -> integer_scalar('5433') in block_mapping_pair('port')",
            Some(&port), Some(&port), &tree, "yaml"), "Change database.port from 5432 to 5433");
        // One entry of a list is not the key's whole value.
        assert_eq!(say("Update plain_scalar('b') -> plain_scalar('c') in block_mapping_pair('replicas')",
            Some(&item), Some(&item), &tree, "yaml"), "Change 'b' to 'c' in database.replicas");
        let pair = &tree["children"][0]["children"][0];
        assert_eq!(say("Insert -> block_mapping_pair('port')", None, Some(pair), &tree, "yaml"),
            "Add database.port with value 5433");
        assert_eq!(say("Delete block_mapping_pair('port')", Some(pair), None, &tree, "yaml"),
            "Remove database.port (was 5433)");
    }

    #[test]
    fn a_change_to_the_name_of_a_key_is_not_called_a_change_of_its_value() {
        let key = n("0.0.0", "plain_scalar", "retries", vec![]);
        let tree = n("0", "document", "document", vec![n("0.0", "block_mapping_pair", "retries", vec![
            key.clone(), n("0.0.1", "integer_scalar", "3", vec![])])]);
        assert_eq!(say("Update plain_scalar('retry') -> plain_scalar('retries')", Some(&key), Some(&key), &tree, "yaml"),
            "Rename key 'retry' to 'retries'");
    }

    #[test]
    fn code_is_placed_in_its_function_and_class() {
        let op = n("0.0.0.0", "operator", ">=", vec![]);
        let tree = n("0", "module", "module", vec![n("0.0", "class_definition", "Cart", vec![
            n("0.0.0", "function_definition", "total", vec![op.clone()])])]);
        assert_eq!(say("Update operator('>') -> operator('>=')", Some(&op), Some(&op), &tree, "python"),
            "Change operator '>' to '>=' in function 'Cart.total'");
        assert_eq!(say("Insert -> function('total')", None, Some(&tree["children"][0]["children"][0]), &tree, "python"),
            "Add function 'total' in class 'Cart'");
        assert_eq!(say("Delete conditional('if_statement')", Some(&op), None, &tree, "python"),
            "Remove condition 'if_statement' in function 'Cart.total'");
        let synthetic = n("0.0.0.0.op0", "operator", "==", vec![]);
        assert_eq!(say("Update operator('<') -> operator('==')", Some(&synthetic), Some(&synthetic), &tree, "java"),
            "Change operator '<' to '==' in function 'Cart.total'");
    }

    /// Kotlin, Swift and Groovy: `object A { val b = 1 }`, `enum A { B(1) }`, `fun f() { val b = 1 }`.
    #[test]
    fn code_is_placed_in_its_property_object_and_enum() {
        let one = |id: &str| n(id, "integer_literal", "2", vec![]);
        let says = |tree: &Value, node: &Value, language: &str| {
            let word = node["node_type"].as_str().unwrap();
            say(&format!("Update {word}('1') -> {word}('2')"), Some(node), Some(node), tree, language)
        };
        let member = |kind: &str, body: &str, language: &str, inner: &str| {
            let value = one("0.0.0.0.0");
            let tree = n("0", "source_file", "source_file", vec![n("0.0", kind, "A", vec![n("0.0.0", body, body, vec![
                n("0.0.0.0", inner, "b", vec![value.clone()])])])]);
            says(&tree, &value, language)
        };
        assert_eq!(member("object_declaration", "class_body", "kotlin", "property_declaration"), "Change 1 to 2 in property 'A.b'");
        assert_eq!(member("struct_declaration", "class_body", "swift", "variable_declaration"), "Change 1 to 2 in property 'A.b'");
        assert_eq!(member("trait_declaration", "class_body", "groovy", "field_declaration"), "Change 1 to 2 in field 'A.b'");
        assert_eq!(member("enum_declaration", "enum_body", "swift", "enum_constant"), "Change 1 to 2 in enum constant 'A.b'");
        assert_eq!(member("enum_declaration", "class_body", "kotlin", "call"), "Change 1 to 2 in enum 'A'");
        // A variable of a function or of a block is no place.
        assert_eq!(member("function_declaration", "function_body", "kotlin", "property_declaration"), "Change 1 to 2 in function 'A'");
        assert_eq!(member("object_declaration", "block", "kotlin", "property_declaration"), "Change 1 to 2 in object 'A'");

        // What holds a name is not where the name is.
        let name = n("0.0.0", "identifier", "b", vec![]);
        let tree = n("0", "source_file", "source_file", vec![n("0.0", "property_declaration", "b", vec![name.clone()])]);
        assert_eq!(say("Update identifier('a') -> identifier('b')", Some(&name), Some(&name), &tree, "kotlin"), "Change 'a' to 'b'");
    }

    #[test]
    fn a_parent_named_by_the_engine_is_kept() {
        let x = n("0.0", "identifier", "n", vec![]);
        let tree = n("0", "module", "module", vec![x.clone()]);
        assert_eq!(say("Insert -> identifier('n') in call('max(a, n)')", None, Some(&x), &tree, "python"),
            "Add 'n' to call 'max(a, n)'");
    }

    #[test]
    fn a_kind_that_changed_is_said() {
        let x = n("0.0", "string", "1", vec![]);
        let tree = n("0", "document", "document", vec![n("0.0", "string", "1", vec![])]);
        assert_eq!(say("Update number('1') -> string('1')", Some(&x), Some(&x), &tree, "json"),
            "Change number 1 to text '1'");
    }

    #[test]
    fn quoted_source_is_never_altered() {
        let x = n("0.0", "call", "f", vec![]);
        let tree = n("0", "module", "module", vec![x.clone()]);
        for (before, after) in [
            ("Update call('say(\"a -> b\")') -> call('g()')", "Change 'say(\"a -> b\")' to 'g()'"),
            ("Update call('f(string('x'))') -> call('g()')", "Change \"f(string('x'))\" to 'g()'"),
            // The engine's own escaping is undone.
            ("Update char_literal('\\'a\\'') -> char_literal('\\'b\\'')", "Change 'a' to 'b'"),
            ("Update return('return \\'a\\'') -> return('return \\'b\\'')", "Change \"return 'a'\" to \"return 'b'\""),
            ("Update call('Insert -> x') -> call('é')", "Change 'Insert -> x' to 'é'"),
            // Not closed, so not understood: left as it was.
            ("Update call('f() -> call", "Update call('f() -> call"),
            ("Change line 2: \"a\" -> \"b\" [1 -> 1]", "Change line 2: \"a\" -> \"b\" [1 -> 1]"),
            ("Move block('block') -> block('block')", "Move block"),
            ("Rename function('a') -> ('b')", "Rename function 'a' to 'b'"),
        ] {
            assert_eq!(say(before, Some(&x), Some(&x), &tree, "python"), after);
        }
    }

    #[test]
    fn a_long_text_is_cut_to_what_differs() {
        let filler = "The quick brown fox jumps over the lazy dog again. ".repeat(6);
        let x = n("0.0", "paragraph", "p", vec![]);
        let tree = n("0", "document", "document", vec![x.clone()]);
        let said = say(&format!("Update paragraph('{filler}It is red. {filler}') -> paragraph('{filler}It is blue. {filler}')"),
            Some(&x), Some(&x), &tree, "markdown");
        assert!(said.contains("It is red.") && said.contains("It is blue."), "{said}");
        assert!(said.chars().count() < 300 && said.matches('…').count() == 4, "{said}");
        // A change of the spacing alone is not joined away.
        assert_eq!(say("Update paragraph('a\nb') -> paragraph('a b')", Some(&x), Some(&x), &tree, "markdown"),
            "Change paragraph 'a\\nb' to 'a b'");
        // Beside another edit, the spacing is still quoted as it is.
        let y = n("0.0", "string", "s", vec![]);
        let tree = n("0", "module", "module", vec![y.clone()]);
        assert_eq!(say("Update string('a  b') -> string('c\td\n e')", Some(&y), Some(&y), &tree, "python"),
            "Change 'a  b' to 'c\\td\\n e'");
        // Code is shown on one line without its indentation.
        assert_eq!(say("Update return('return f(\n        a)') -> return('return f(\n        b)')", Some(&y), Some(&y), &tree, "python"),
            "Change 'return f( a)' to 'return f( b)'");
    }

    #[test]
    fn the_value_of_a_new_key_is_not_taken_from_inside_a_list_a_map_or_a_call() {
        let five = || n("0.1.0", "integer", "5", vec![]);
        for (wrapper, value) in [("flow_node", Some("5")), ("expression", Some("5")), ("array", None), ("tuple", None),
            ("flow_sequence", None), ("block_sequence", None), ("inline_table", None), ("function_call", None)] {
            let pair = n("0", "pair", "p", vec![n("0.0", "string", "p", vec![]), n("0.1", wrapper, wrapper, vec![five()])]);
            assert_eq!(sole_value(&pair).as_deref(), value, "{wrapper}");
        }
        let key = |kind| n("0", kind, "p", vec![n("0.0", "plain_scalar", "p", vec![])]);
        assert_eq!(sole_value(&key("block_mapping_pair")), None);
        assert_eq!(sole_value(&key("setting")).as_deref(), Some("'p'"));
    }

    #[test]
    fn a_list_entry_and_an_empty_list_are_named() {
        let entry = n("0.0.1.0", "object", "[0]", vec![]);
        let list = n("0.0.1", "array", "array", vec![entry.clone()]);
        let tree = n("0", "document", "document", vec![
            n("0.0", "pair", "servers", vec![n("0.0.0", "string", "string", vec![]), list.clone()])]);
        assert_eq!(say("Delete object(\"[0]\")", Some(&entry), None, &tree, "json"), "Remove servers[0]");
        assert_eq!(say("Update array('[]') -> array('array')", Some(&list), Some(&list), &tree, "json"),
            "Change servers from empty list to non-empty list");
    }
}
