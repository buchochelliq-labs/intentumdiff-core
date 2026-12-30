//! Two spellings of one thing.
//!
//! A parser leaves a word or a sign out of its hash for one of two reasons: nobody thought of it,
//! or it says nothing, because the language has another way to write the same. `dropped_tokens`
//! and the passes after it read the first kind back from the source. They cannot tell the second
//! kind apart, so `array(1)` and `[1]`, one tree and one hash, were reported as a change.
//!
//! This is the list of the second kind. A rule may only stand here when the reference of the
//! language says that both forms mean the same *in that node*, whatever else is in the program. The
//! trees decide everything else: `f(a)` and `f a` are only compared here when both are a call of
//! `f` with the argument `a`.
use crate::SemanticNode;

/// The text that a node owns, with each spelling that has a twin written as that twin.
pub(crate) fn unify(mut gaps: Vec<String>, node: &SemanticNode, language: &str) -> Vec<String> {
    let kind = node.node_type.as_str();
    if gaps.is_empty() {
        return gaps;
    }
    if let ("operator", [token]) = (kind, gaps.as_mut_slice()) {
        *token = operator(token, language).to_owned();
        return gaps;
    }
    match language {
        "php" => php(&mut gaps, node),
        "ruby" => {
            // `if a then b end`: a line break does as well.
            if kind == "then" {
                if let Some(rest) = gaps[0].trim_start().strip_prefix("then").filter(|rest| !starts_with_word(rest)) {
                    gaps[0] = rest.to_owned();
                }
            }
            // `f(a)` is `f a`. Without an argument `f` may be a variable, and `super()` is not `super`.
            if kind == "argument_list" {
                without_brackets(&mut gaps, node);
            }
        }
        // perldoc perlsyn: "The foreach keyword is actually a synonym for the for keyword".
        "perl" if kind == "for_statement" => {
            if let Some(rest) = gaps[0].strip_prefix("foreach").filter(|rest| !starts_with_word(rest)) {
                gaps[0] = format!("for{rest}");
            }
        }
        // `f"a"` and `f{1}`: only for one string or one table.
        "lua" if kind == "arguments" => {
            if matches!(node.children.as_slice(), [only] if matches!(only.node_type.as_str(), "string" | "table_constructor")) {
                without_brackets(&mut gaps, node);
            }
        }
        "r" => {
            // `\(x) x` is `function(x) x`.
            if kind == "function_definition" {
                if let Some(rest) = gaps[0].strip_prefix('\\') {
                    gaps[0] = format!("function{rest}");
                }
            }
            // Both quotes read the same escapes. `r'(...)'` starts with another sign.
            if let ("string", [text]) = (kind, gaps.as_mut_slice()) {
                let inner = text.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''));
                if let Some(inner) = inner.filter(|inner| !inner.contains(['"', '\''])) {
                    *text = format!("\"{inner}\"");
                }
            }
        }
        // A line break or a comma ends an element, and `=` or `:` follows its key.
        "hcl" | "terraform" => match kind {
            "object" => gaps.iter_mut().for_each(|gap| *gap = without_comments(gap, language).replace(',', " ")),
            "object_elem" => {
                if let Some(sign) = gaps.get_mut(1).filter(|gap| gap.trim() == ":") {
                    *sign = " = ".to_owned();
                }
            }
            _ => {}
        },
        "graphql" => {
            for gap in &mut gaps {
                // `implements & A & B`, `union A = | B | C`
                if let Some(start) = gap.trim_end().strip_suffix('&').filter(|start| start.trim_end().ends_with("implements")) {
                    *gap = start.to_owned();
                } else if let Some(start) = gap.trim_end().strip_suffix('|').filter(|start| start.trim_end().ends_with('=')) {
                    *gap = start.to_owned();
                }
            }
        }
        "css" | "scss" if kind.ends_with("_selector") || kind == "selectors" => {
            gaps.iter_mut().for_each(|gap| *gap = spaced_combinators(gap));
        }
        // `"${a}"` is `"$a"`. Here the tree says where the name ends.
        "kotlin" | "groovy" if kind == "string_interpolation" => {
            if let ([open, close], Some(_)) = (gaps.as_mut_slice(), only_name(node)) {
                if open == "${" && matches!(close.as_str(), "}" | "") {
                    "$".clone_into(open);
                    close.clear();
                }
            }
        }
        "kotlin" | "groovy" if kind == "string_literal" && !node.children.is_empty() => {
            // A parser may end `${a}` before its `}`, which then is text of the string.
            for (child, gap) in node.children.iter().zip(gaps.iter_mut().skip(1)) {
                let is_cut = only_name(child).is_some_and(|name| {
                    let (outer, inner) = (&child.position, &name.position);
                    inner.start_col == outer.start_col + 2 && (inner.end_line, inner.end_col) == (outer.end_line, outer.end_col)
                });
                if is_cut && child.node_type == "string_interpolation" && gap.starts_with('}') {
                    gap.remove(0);
                }
            }
        }
        "kotlin" => gaps.iter_mut().for_each(|gap| *gap = short_templates(gap)),
        _ => {}
    }
    gaps
}

/// The one spelling of an operator that has two.
pub(crate) fn operator<'a>(token: &'a str, language: &str) -> &'a str {
    match (language, token) {
        ("php", "<>") => "!=",
        _ => token,
    }
}

fn starts_with_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

/// A comment beside a spelling must not hide it.
fn without_comments(gap: &str, language: &str) -> String {
    if ["#", "//", "/*"].iter().any(|sign| gap.contains(sign)) {
        crate::unparsed_text::without_comments(gap, language)
    } else {
        gap.to_owned()
    }
}

/// Takes the brackets away that stand around the children, and around nothing else.
fn without_brackets(gaps: &mut [String], node: &SemanticNode) {
    let last = gaps.len() - 1;
    if node.children.is_empty() || !gaps[0].starts_with('(') || !gaps[last].ends_with(')') {
        return;
    }
    gaps[0].remove(0);
    gaps[last].pop();
}

/// `${a} b` as `$a b`, but not `${a}b`. A `$$"..."` reads one `$` as text.
pub(crate) fn short_templates(gap: &str) -> String {
    if gap.contains("$\"") {
        return gap.to_owned();
    }
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(gap.len());
    let mut rest = gap;
    while let Some(at) = rest.find("${") {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let name = from[2..].split('}').next().unwrap_or_default();
        let next = from.get(2 + name.len() + 1..).and_then(|after| after.chars().next());
        let is_plain = name.chars().all(is_name) && !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit());
        if is_plain && next.is_some_and(|c| !is_name(c)) && !out.ends_with(['\\', '$']) {
            out.push('$');
            out.push_str(name);
            rest = &from[2 + name.len() + 1..];
        } else {
            out.push_str("${");
            rest = &from[2..];
        }
    }
    out.push_str(rest);
    out
}

/// The name that is all of an interpolation.
fn only_name(node: &SemanticNode) -> Option<&SemanticNode> {
    match node.children.as_slice() {
        [only] if only.node_type == "identifier" && only.children.is_empty() => Some(only),
        _ => None,
    }
}

/// `${a}`, the whole of an interpolation, as `$a`.
pub(crate) fn short_interpolation(label: &str) -> String {
    let name = label.strip_prefix("${").and_then(|rest| rest.strip_suffix('}')).filter(|name| {
        name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit())
    });
    name.filter(|name| !name.is_empty()).map_or_else(|| label.to_owned(), |name| format!("${name}"))
}

/// `a>b` as `a > b`. In brackets, as in `:nth-child(2n + 1)` and `[a="b > c"]`, the signs are no
/// combinators, and two of them with a space between them are an error.
pub(crate) fn spaced_combinators(selector: &str) -> String {
    let is_sign = |c: char| matches!(c, '>' | '+' | '~');
    let parts: Vec<&str> = selector.split_whitespace().collect();
    let is_error = parts.windows(2).any(|pair| pair[0].ends_with(is_sign) && pair[1].starts_with(is_sign));
    if selector.contains(['(', '[', '"', '\'', '\\', '/']) || !selector.contains(is_sign) || is_error {
        return selector.to_owned();
    }
    let mut out = String::with_capacity(selector.len() + 2);
    let mut last = ' ';
    for c in selector.chars() {
        if is_sign(c) != is_sign(last) && !c.is_whitespace() && !last.is_whitespace() {
            out.push(' ');
        }
        out.push(c);
        last = c;
    }
    out
}

/// The keywords of PHP, which may be written in any case.
const PHP_KEYWORDS: &[&str] = &[
    "abstract", "and", "array", "as", "break", "callable", "case", "catch", "class", "clone", "const", "continue",
    "declare", "default", "do", "echo", "else", "elseif", "enddeclare", "endfor", "endforeach", "endif", "endswitch",
    "endwhile", "enum", "extends", "final", "finally", "fn", "for", "foreach", "from", "function", "global", "goto", "if",
    "implements", "include", "include_once", "instanceof", "insteadof", "interface", "isset", "list", "match", "namespace",
    "new", "or", "print", "private", "protected", "public", "readonly", "require", "require_once", "return", "static",
    "switch", "throw", "trait", "try", "unset", "use", "var", "while", "xor", "yield",
];

fn php(gaps: &mut [String], node: &SemanticNode) {
    let kind = node.node_type.as_str();
    // The text of these is typed, and a name keeps its case.
    let is_text = ["string", "heredoc", "nowdoc", "text", "shell", "comment"].iter().any(|part| kind.contains(part));
    if is_text || node.children.is_empty() {
        return;
    }
    for gap in gaps.iter_mut() {
        *gap = lower_keywords(&without_comments(gap, "php"));
        if gap.trim() == "<>" {
            *gap = " != ".to_owned();
        }
        // An empty one has no node: `$x = array()`.
        *gap = short_arrays(gap);
    }
    // `array(1)` is `[1]`, and `list($a) = $b` is `[$a] = $b`.
    let word = match kind {
        "array_creation_expression" => "array",
        "list_literal" => "list",
        "case_statement" | "default_statement" => {
            // `case 1;` is `case 1:`.
            let at = usize::from(kind == "case_statement");
            if let Some(rest) = gaps.get(at).and_then(|gap| gap.trim_start().trim_start_matches("default").trim_start().strip_prefix(';')) {
                gaps[at] = format!("{}:{rest}", if at == 0 { "default" } else { "" });
            }
            return;
        }
        _ => return,
    };
    let last = gaps.len() - 1;
    let rest = gaps[0].trim_start().strip_prefix(word).and_then(|rest| rest.trim_start().strip_prefix('('));
    if let (Some(rest), true) = (rest.map(str::to_owned), gaps[last].trim_end().ends_with(')')) {
        gaps[0] = format!("[{rest}");
        gaps[last].truncate(gaps[last].trim_end().len() - 1);
        gaps[last].push(']');
    }
}

/// Writes keywords in small letters, but not the name of a member (`$a->List`, `A::NEW`) or of a
/// variable.
fn lower_keywords(gap: &str) -> String {
    let mut out = String::with_capacity(gap.len());
    let mut rest = gap;
    while let Some(start) = rest.find(|c: char| c.is_alphanumeric() || c == '_') {
        let (before, from) = rest.split_at(start);
        let end = from.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(from.len());
        let (word, after) = from.split_at(end);
        out.push_str(before);
        let lower = word.to_ascii_lowercase();
        let is_name = out.trim_end().ends_with(['>', ':', '$', '\\']) || after.starts_with('\\');
        out.push_str(if !is_name && PHP_KEYWORDS.contains(&lower.as_str()) { &lower } else { word });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `array(1)` as `[1]`, where both ends of it are in *text*. Strings are copied.
pub(crate) fn short_arrays(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // The open parentheses: the place of an array in *out*, or `None`.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    for c in text.chars() {
        if let Some(end) = quote {
            if !escaped && c == end {
                quote = None;
            }
            escaped = !escaped && c == '\\';
        } else if matches!(c, '"' | '\'') {
            quote = Some(c);
        } else if c == '(' {
            let before = out.trim_end().strip_suffix("array");
            let is_name = |before: &str| before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '>' | ':' | '\\'));
            open.push(before.filter(|before| !is_name(before)).map(str::len));
        } else if c == ')' {
            if let Some(start) = open.pop().flatten() {
                let inner = out[start..].split_once('(').map_or("", |(_, inner)| inner).to_owned();
                out.truncate(start);
                out.push('[');
                out.push_str(&inner);
                out.push(']');
                continue;
            }
        }
        out.push(c);
    }
    out
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "same_spelling_source_tests.rs"]
mod same_spelling_source_tests;
