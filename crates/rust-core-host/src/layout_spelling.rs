//! Layout that some parsers keep in a label: two spaces between the words of a CSS value, of a
//! Markdown paragraph, of a `<!DOCTYPE>`, or of a statement in the script of a web component.
//!
//! A node of the new tree that is a node of the old tree but for such layout, or for an order of
//! attributes that cannot matter (`attribute_order`), takes the spelling and the hash of the old
//! one. So the matcher sees no change, and an edit beside it is still reported alone.
//!
//! Only a run of spaces that is longer or shorter is layout here. Whether there is a space at all
//! is a difference: `a b` is not `ab`. Text whose spaces count is copied as it is: strings,
//! template literals, regular expressions, comments, code spans, and custom properties, which a
//! script can read. A form that is not clear is copied too, so it is compared exactly.
use crate::attribute_order;
use crate::opaque_payload::gaps_at;
use crate::SemanticNode;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{c}')
}

pub(crate) fn same_text_key(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What one node says, apart from its layout. Two nodes with an equal one mean the same.
pub(crate) struct Fingerprints(HashMap<String, String>);

struct File<'a> {
    source: &'a str,
    lines: Vec<usize>,
    language: &'a str,
    /// The text of the page may be shown as it is typed.
    preformatted: bool,
}

impl Fingerprints {
    pub(crate) fn of(tree: &SemanticNode, source: &str, language: &str) -> Self {
        let lower = source.to_ascii_lowercase();
        let preformatted = matches!(language, "markdown" | "mdx")
            && ["<pre", "<textarea", "<listing", "<xmp", "white-space", "whitespace"].iter().any(|mark| lower.contains(mark));
        let file = File { source, lines: crate::rust_line_offsets(source), language, preformatted };
        let mut all = Self(HashMap::new());
        all.add(tree, None, &file);
        all
    }

    pub(crate) fn get(&self, node: &SemanticNode) -> &str {
        self.0.get(&node.id).map(String::as_str).unwrap_or_default()
    }

    fn add(&mut self, node: &SemanticNode, parent: Option<&SemanticNode>, file: &File) {
        node.children.iter().for_each(|child| self.add(child, Some(node), file));
        let mut hash = Sha256::new();
        let mut part = |text: &str| {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        };
        part(&node.node_type);
        if let Some(own) = xml_spelling(node, file) {
            own.iter().for_each(|text| part(text));
            node.children.iter().for_each(|child| part(self.get(child)));
            self.0.insert(node.id.clone(), format!("{:x}", hash.finalize()));
            return;
        }
        let spelling = spelling(node, parent, file);
        part(&spelling.map(|same| same(&node.label)).unwrap_or_else(|| node.label.clone()));
        let is_attribute = file.language != "hcl" && matches!(node.node_type.as_str(), "attribute" | "jsx_attribute");
        let own = (!is_attribute && (spelling.is_some() || !node.children.is_empty()))
            .then(|| gaps_at(node, file.source, &file.lines, &[]))
            .flatten()
            .map(|gaps| if matches!(file.language, "php" | "hcl" | "kotlin" | "groovy") { crate::same_spelling::unify(gaps, node, file.language) } else { gaps });
        let order = (!node.children.is_empty() && !is_attribute).then(|| {
            let keys: Vec<&str> = node.children.iter().map(|child| self.get(child)).collect();
            attribute_order::canonical_order(node, &keys, file.source, &file.lines, file.language)
        });
        match own {
            None => part(&node.structural_hash),
            Some(gaps) => {
                let one = gaps.iter().filter(|gap| !gap.trim().is_empty()).count() < 2;
                let in_tag = attribute_order::owns_attributes(node, file.language);
                for gap in &gaps {
                    match spelling {
                        Some(same) if one => part(&same(gap)),
                        _ if file.language == "hcl" => part(&crate::unparsed_text::without_comments(gap, "hcl")),
                        _ if in_tag => part(&same_text_key(gap).replace(" />", "/>").replace(" >", ">")),
                        _ => part(gap),
                    }
                }
            }
        }
        for at in order.unwrap_or_default() {
            part(self.get(&node.children[at]));
        }
        self.0.insert(node.id.clone(), format!("{:x}", hash.finalize()));
    }
}

/// What an XML element or attribute owns itself. XML reads `a='1'` and `a = "1"` as one, and
/// `<a/>` and `<a></a>`. Text and values are compared exactly.
fn xml_spelling(node: &SemanticNode, file: &File) -> Option<Vec<String>> {
    if file.language != "xml" {
        return None;
    }
    if node.node_type == "attribute" && node.children.is_empty() {
        let (start, end) = crate::opaque_payload::span_at(node, file.source, &file.lines)?;
        let (name, value) = file.source.get(start..end)?.split_once('=')?;
        let value = value.trim();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value = value[1..].strip_suffix(quote).filter(|value| !value.contains(quote))?;
        return Some(vec![name.trim().to_owned(), value.to_owned()]);
    }
    if node.node_type != "element" {
        return None;
    }
    // Its attributes are nodes, so the first `>` ends the start tag.
    let mut gaps = gaps_at(node, file.source, &file.lines, &[])?;
    let name = gaps[0].strip_prefix('<')?;
    let name = name[..name.find(|c: char| is_space(c) || matches!(c, '/' | '>')).unwrap_or(name.len())].to_owned();
    let tag = gaps.iter().position(|gap| gap.contains('>'))?;
    for (at, gap) in gaps.iter_mut().enumerate().take(tag + 1) {
        let end = if at == tag { gap.find('>')? + 1 } else { gap.len() };
        let (head, rest) = (same_text_key(&gap[..end]), gap[end..].to_owned());
        *gap = match head.strip_suffix("/>") {
            Some(head) if at == tag => format!("{}></{name}>{rest}", head.trim_end()),
            _ => format!("{}{rest}", head.replace(" >", ">")),
        };
    }
    Some(gaps)
}

/// How the text of this node is spelled when its layout is left out. `None`: it has none.
fn spelling(node: &SemanticNode, parent: Option<&SemanticNode>, file: &File) -> Option<fn(&str) -> String> {
    let custom_property = || parent.is_none_or(|parent| parent.label.contains("--"));
    match (file.language, node.node_type.as_str()) {
        ("css" | "scss", "property_value") | ("svelte" | "vue" | "astro", "style_value") if !custom_property() => Some(style_value),
        ("html" | "vue" | "svelte" | "astro", "doctype") => Some(doctype),
        ("markdown" | "mdx", "paragraph" | "section" | "atx_heading" | "setext_heading" | "list_item" | "block_quote")
            if !file.preformatted => Some(prose),
        ("astro", "declaration_value" | "import_statement") => Some(script),
        // Its label is all of its text, also that of its default.
        ("php", "simple_parameter") => Some(crate::same_spelling::short_arrays),
        // A string without children is one that the parser has not read into.
        ("kotlin" | "groovy", "string_literal") if !node.children.is_empty() => Some(crate::same_spelling::short_templates),
        ("kotlin" | "groovy", "string_interpolation") => Some(crate::same_spelling::short_interpolation),
        _ => None,
    }
}

/// Copies *text* with one space for each run of spaces, but for the parts that *literal* measures:
/// it gets the text before and the rest, and says how many bytes to copy as they are.
fn collapse(text: &str, mut literal: impl FnMut(&str, &str) -> usize, keep_lines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let run = rest.len() - rest.trim_start_matches(is_space).len();
        if run > 0 {
            let line_break = keep_lines && rest[..run].contains('\n');
            out.push_str(if line_break { &rest[..run] } else { " " });
            at += run;
            continue;
        }
        let first = rest.chars().next().map_or(1, char::len_utf8);
        let len = literal(&text[..at], rest).max(first).min(rest.len());
        out.push_str(&rest[..len]);
        at += len;
    }
    out
}

/// The length of the string at the start of *rest*. All of it when the string does not end.
fn string_length(rest: &str) -> usize {
    let quote = rest.chars().next();
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if Some(c) == quote => return at + c.len_utf8(),
            _ => {}
        }
    }
    rest.len()
}

/// CSS Values: the parts of a value are separated by white space, and its amount does not count.
fn style_value(text: &str) -> String {
    let text = text.trim();
    collapse(text, |before, rest| match rest.as_bytes()[0] {
        b'"' | b'\'' => string_length(rest),
        b'/' if rest.starts_with("/*") => rest[2..].find("*/").map_or(rest.len(), |end| end + 4),
        // An escape can take the space after it, and a `//` comment in SCSS ends with its line.
        b'\\' => rest.len(),
        b'/' if rest.starts_with("//") => rest.len(),
        b'(' if before.to_ascii_lowercase().ends_with("url") && !rest[1..].trim_start().starts_with(['"', '\'']) => {
            rest.find(')').map_or(rest.len(), |end| end + 1)
        }
        _ => 0,
    }, false)
}

/// HTML: white space separates the parts of a doctype. The quoted ones are compared exactly.
fn doctype(text: &str) -> String {
    let quoted = |_: &str, rest: &str| if rest.starts_with(['"', '\'']) { string_length(rest) } else { 0 };
    collapse(text.trim(), quoted, false).replace(" >", ">")
}

/// CommonMark: spaces at the ends of a line are dropped, and HTML shows a run of them as one. Two
/// at the end of a line, before another, are a line break.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut spaces = String::new();
    let mut at = 0;
    let text = text.trim_matches(is_space);
    while at < text.len() {
        let rest = &text[at..];
        let run = rest.len() - rest.trim_start_matches(is_space).len();
        if run > 0 {
            spaces.push_str(&rest[..run]);
            let hard = spaces.split_once('\n').is_some_and(|(before, _)| before.trim_end_matches('\r').ends_with("  "));
            out.push_str(match spaces.contains('\n') {
                // A blank line cannot stand in one paragraph, so this is some other form.
                true if spaces.matches('\n').count() > 1 => &spaces,
                true if hard => "  \n",
                true => "\n",
                false => " ",
            });
            spaces.clear();
            at += run;
            continue;
        }
        let ticks = rest.len() - rest.trim_start_matches('`').len();
        let len = match rest.as_bytes()[0] {
            b'\\' => 1 + rest[1..].chars().next().filter(|c| !is_space(*c)).map_or(0, char::len_utf8),
            b'`' => code_span(rest, ticks).unwrap_or(ticks),
            // A tag, an autolink or an expression, and the address and title of a link.
            b'<' => up_to(rest, '<', '>').unwrap_or(1),
            b'{' => up_to(rest, '{', '}').unwrap_or(rest.len()),
            b'(' if text[..at].ends_with(']') => up_to(rest, '(', ')').unwrap_or(rest.len()),
            _ => rest.chars().next().map_or(1, char::len_utf8),
        };
        out.push_str(&rest[..len]);
        at += len;
    }
    out
}

pub(crate) fn code_span(rest: &str, ticks: usize) -> Option<usize> {
    let mut at = ticks;
    while let Some(next) = rest[at..].find('`') {
        let run = rest[at + next..].len() - rest[at + next..].trim_start_matches('`').len();
        at += next + run;
        if run == ticks {
            return Some(at);
        }
    }
    None
}

fn up_to(rest: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in rest.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(at + c.len_utf8());
            }
        }
    }
    None
}

/// JavaScript and TypeScript. A line break stays, because it can end a statement.
fn script(text: &str) -> String {
    collapse(text.trim(), script_literal, true)
}

fn script_literal(before: &str, rest: &str) -> usize {
    match rest.as_bytes()[0] {
        b'"' | b'\'' => string_length(rest),
        b'`' => template_length(rest),
        b'/' if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
        b'/' if rest.starts_with("/*") => rest[2..].find("*/").map_or(rest.len(), |end| end + 4),
        // After a value it divides. After a bracket or a keyword it may begin a regular
        // expression, and nothing after that is read.
        b'/' if before.trim_end().ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$')) && !ends_with_keyword(before) => 1,
        b'/' => rest.len(),
        _ => 0,
    }
}

fn ends_with_keyword(text: &str) -> bool {
    let word = text.trim_end().rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).next();
    word.is_some_and(|word| matches!(
        word,
        "return" | "typeof" | "case" | "in" | "of" | "delete" | "void" | "throw" | "new" | "do" | "else" | "await" | "yield" | "instanceof"
    ))
}

/// The length of a template literal, whose `${...}` can hold strings and further templates.
fn template_length(rest: &str) -> usize {
    let mut at = 1;
    while at < rest.len() {
        let tail = &rest[at..];
        if tail.starts_with('`') {
            return at + 1;
        }
        if tail.starts_with("${") {
            at += substitution_length(tail);
            continue;
        }
        let len = tail.chars().next().map_or(1, char::len_utf8);
        at += len;
        if tail.starts_with('\\') {
            at += rest.get(at..).and_then(|tail| tail.chars().next()).map_or(0, char::len_utf8);
        }
    }
    rest.len()
}

/// The length of a `${...}`.
fn substitution_length(rest: &str) -> usize {
    let mut depth = 1usize;
    let mut at = 2;
    while depth > 0 && at < rest.len() {
        let tail = &rest[at..];
        at += match tail.as_bytes()[0] {
            b'{' => { depth += 1; 1 }
            b'}' => { depth -= 1; 1 }
            _ => script_literal(&rest[..at], tail).max(tail.chars().next().map_or(1, char::len_utf8)),
        };
    }
    at.min(rest.len())
}

/// The strings, template literals and regular expressions of a script, with their places. Code
/// inside a template is given without its layout.
pub(crate) fn script_literals(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let first = rest.chars().next().map_or(1, char::len_utf8);
        let len = match rest.as_bytes()[0] {
            b'"' | b'\'' => string_length(rest),
            b'`' => template_length(rest),
            b'/' if rest.starts_with("//") || rest.starts_with("/*") => {
                at += script_literal("", rest).max(1);
                continue;
            }
            b'/' => regex_length(&text[..at], rest).unwrap_or(0),
            _ => 0,
        };
        if len > 0 {
            let literal = &rest[..len.min(rest.len())];
            out.push((at, if rest.starts_with('`') { template_text(literal) } else { literal.to_owned() }));
        }
        at += len.max(first);
    }
    out
}

/// The length of the regular expression at the start of *rest*, if it is one and not a division.
fn regex_length(before: &str, rest: &str) -> Option<usize> {
    let before = before.trim_end();
    let last = before.chars().last();
    let starts = last.is_none_or(|c| "(,=:[!&|?{};+-*%~^<>".contains(c)) || ends_with_keyword(before);
    if !starts {
        return None;
    }
    let (mut escaped, mut in_class) = (false, false);
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// A template literal, with the layout of the code in it left out.
fn template_text(literal: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < literal.len() {
        let rest = &literal[at..];
        let mut len = rest.chars().next().map_or(1, char::len_utf8);
        if rest.starts_with("${") {
            len = substitution_length(rest);
            out.push_str(&script(&rest[..len]).replace("${ ", "${").replace(" }", "}"));
        } else {
            if rest.starts_with('\\') {
                len += rest[len..].chars().next().map_or(0, char::len_utf8);
            }
            out.push_str(&rest[..len]);
        }
        at += len;
    }
    out
}

/// The scripts of a web component, with their places in the file.
pub(crate) fn scripts<'a>(source: &'a str, language: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut at = 0;
    if language == "astro" {
        // The frontmatter: from the first line, up to the next one that is `---`.
        let open = ["---\n", "---\r\n"].iter().find(|open| source.starts_with(**open)).map(|open| open.len());
        if let Some((open, len)) = open.and_then(|open| Some((open, source[open..].find("\n---")?))) {
            out.push((open, &source[open..open + len]));
            at = open + len;
        }
    }
    loop {
        let rest = &source[at..];
        let start = rest.match_indices("<script").map(|(at, _)| at).find(|at| *at == 0 || rest[..*at].ends_with('\n'));
        // A tag inside a template literal is text.
        let Some(start) = start.filter(|at| rest[..*at].matches('`').count() % 2 == 0) else { break };
        let Some(open) = rest[start..].find('>').map(|at| start + at + 1) else { break };
        let Some(close) = rest[open..].find("</script").map(|at| open + at) else { break };
        let tag = &rest[start..open];
        let script = ["text/javascript", "\"module\"", "'module'", "text/typescript"].iter().any(|kind| tag.contains(kind));
        if script || !tag.contains("type=") {
            out.push((at + open, &rest[open..close]));
        }
        at += close;
    }
    out
}

/// The source of a web component with the layout of its scripts left out, and all the rest as it
/// is. The parsers of these files read a script line by line, and look for `const ` with one
/// space, so the tree alone does not show that `const  a` declares the same variable.
fn without_script_layout(source: &str, language: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for (start, body) in scripts(source, language) {
        out.push_str(&source[at..start]);
        out.push_str(&collapse(body, script_literal, true));
        at = start + body.len();
    }
    out.push_str(&source[at..]);
    out
}

/// Gives each node of the new tree that is a node of the old one, but for its layout or for an
/// order of attributes that does not matter, the spelling of the old one.
pub(crate) fn adopt_old_spelling(old: &SemanticNode, new: &mut SemanticNode, old_source: &str, new_source: &str, language: &str) {
    let component = matches!(language, "vue" | "svelte" | "astro");
    let known = component || attribute_order::has_ordered(new, language) || matches!(language, "css" | "scss" | "html" | "xml" | "hcl" | "markdown" | "mdx" | "php" | "kotlin" | "groovy");
    // The hash of a PHP parameter leaves its label out, which is its text.
    let same = old.structural_hash == new.structural_hash && language != "php";
    if !known || old_source == new_source || same {
        return;
    }
    if component && without_script_layout(old_source, language) == without_script_layout(new_source, language) {
        new.clone_from(old);
        return;
    }
    let old_prints = Fingerprints::of(old, old_source, language);
    let new_prints = Fingerprints::of(new, new_source, language);
    let mut by_print: HashMap<&str, &SemanticNode> = HashMap::new();
    for node in std::iter::once(old).chain(old.descendants()) {
        by_print.entry(old_prints.get(node)).or_insert(node);
    }

    fn take(new: &mut SemanticNode, old: &SemanticNode, new_prints: &Fingerprints, old_prints: &Fingerprints) {
        new.label.clone_from(&old.label);
        new.structural_hash.clone_from(&old.structural_hash);
        // Its children are the same ones, perhaps in another order.
        let mut left: Vec<SemanticNode> = std::mem::take(&mut new.children);
        for child in &old.children {
            let Some(at) = left.iter().position(|node| new_prints.get(node) == old_prints.get(child)) else { continue };
            let mut node = left.remove(at);
            take(&mut node, child, new_prints, old_prints);
            new.children.push(node);
        }
        new.children.append(&mut left);
    }
    fn walk(new: &mut SemanticNode, by_print: &HashMap<&str, &SemanticNode>, new_prints: &Fingerprints, old_prints: &Fingerprints) {
        match by_print.get(new_prints.get(new)) {
            Some(old) => take(new, old, new_prints, old_prints),
            None => new.children.iter_mut().for_each(|child| walk(child, by_print, new_prints, old_prints)),
        }
    }
    walk(new, &by_print, &new_prints, &old_prints);
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "web_layout_source_tests.rs"]
mod web_layout_source_tests;

#[cfg(test)]
mod tests {
    use super::{prose, script, script_literals, style_value};

    #[test]
    fn only_the_amount_of_layout_is_left_out() {
        for (text, expected) in [
            ("1px  2px", "1px 2px"),
            ("a  'b  c'  /* d  e */  url(f  g)", "a 'b  c' /* d  e */ url(f  g)"),
            ("a\\31  b", "a\\31  b"),
            ("é  ü", "é ü"),
        ] {
            assert_eq!(style_value(text), expected);
        }
        for (text, expected) in [
            ("a  b `c  d` e", "a b `c  d` e"),
            ("a ``b `  c`` d  e", "a ``b `  c`` d e"),
            ("a \\`b  c", "a \\`b c"),
            ("a  \n  b \n c", "a  \nb\nc"),
            ("é  <b  c> [d](e  f)", "é <b  c> [d](e  f)"),
        ] {
            assert_eq!(prose(text), expected);
        }
        for (text, expected) in [
            ("const  a  =  b  /  c  +  'd  e'", "const a = b / c + 'd  e'"),
            ("a  = `b  ${c  + `d  e`}  f`  + 1", "a = `b  ${c  + `d  e`}  f` + 1"),
            ("return  /a  b/  .test(c)", "return /a  b/  .test(c)"),
            ("a  \n  b", "a  \n  b"),
        ] {
            assert_eq!(script(text), expected);
        }
    }

    #[test]
    fn the_texts_of_a_script() {
        let found = |text: &str| script_literals(text).into_iter().map(|(_, text)| text).collect::<Vec<_>>();
        assert_eq!(found("a / b / 'c' // 'd'\n/* 'e' */ f(/[/']g/, `h ${i  + 'j'}`)"), ["'c'", "/[/']g/", "`h ${i + 'j'}`"]);
        // A text that does not end does not stop the scan from ending.
        for text in ["'a", "`a ${b", "/a", "é / ü", "`\\", "'\\", "${"] {
            found(text);
            script(text);
            prose(text);
            style_value(text);
        }
    }
}
