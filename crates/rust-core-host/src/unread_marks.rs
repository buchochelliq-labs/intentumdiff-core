//! The last check before a review says that two files mean the same.
//!
//! A tree can be equal although the files are not. Some text is in no node: a closing tag, the `;`
//! between two declarations. Some is in a label, where a run of spaces counts as one space, also
//! inside a string. This reads those marks from both sources, without a parser, and reports the
//! first one that differs. It only ever takes a claim of equivalence back.
//!
//! A mark that is optional, such as `</li>` or the `;` before a `}`, is no mark here.
use std::collections::HashMap;

use crate::opaque_payload::span_at;
use crate::unparsed_text::describe_edit;
use crate::{ChangeDraft, SemanticNode};

/// One thing that a file has to share with the other: what it says, and where it stands.
struct Mark {
    says: String,
    at: usize,
}

/// How a language writes its strings and comments.
#[derive(Clone, Copy, PartialEq)]
enum Text {
    Script,
    Style,
    /// Makefiles and Dockerfiles, whose strings are those of a shell.
    Shell,
    Oracle,
}

/// The length of the string that *rest* starts with. One without an end is no string.
fn string_length(rest: &str, text: Text) -> Option<usize> {
    if text == Text::Oracle {
        let prefix = rest.find('\'').filter(|at| *at <= 2)?;
        let is_quoted = prefix > 0 && matches!(rest[..prefix].to_ascii_lowercase().as_str(), "q" | "nq");
        if is_quoted {
            let open = rest[prefix + 1..].chars().next()?;
            let close = match open {
                '[' => ']',
                '{' => '}',
                '(' => ')',
                '<' => '>',
                other => other,
            };
            let body = prefix + 1 + open.len_utf8();
            return Some(body + rest[body..].find(&format!("{close}'"))? + close.len_utf8() + 1);
        }
        // `''` in a string is two strings here, which says the same.
        return (prefix == 0).then(|| rest[1..].find('\'').map(|end| end + 2)).flatten();
    }
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\'') || (*c == '`' && text == Text::Script))?;
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' if text != Text::Shell || quote != '\'' || rest[at..].starts_with("\\\n") => escaped = true,
            '\n' if quote != '`' => return None,
            _ if c == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// The length of the comment that *rest* starts with. *before* is the text of the file up to it.
fn comment_length(rest: &str, before: &str, text: Text, in_parentheses: bool) -> Option<usize> {
    let line = || Some(rest.find('\n').unwrap_or(rest.len()));
    let starts_line = || before.rsplit('\n').next().is_some_and(|line| line.trim().is_empty());
    match text {
        Text::Shell => (rest.starts_with('#') && (starts_line() || before.ends_with([' ', '\t']))).then(line)?,
        Text::Oracle if rest.starts_with("--") => line(),
        // The `//` of a URL is no comment: `url(http://a)`.
        Text::Script | Text::Style if rest.starts_with("//") && !in_parentheses && !before.ends_with(':') => line(),
        Text::Script | Text::Style | Text::Oracle if rest.starts_with("/*") => {
            Some(rest[2..].find("*/").map_or(rest.len(), |end| end + 4))
        }
        _ => None,
    }
}

/// Every string, as it is typed, and the signs that *signs* picks out of the rest.
fn strings(source: &str, base: usize, text: Text, signs: impl Fn(char, usize) -> bool, out: &mut Vec<Mark>) {
    let mut at = 0;
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        if let Some(length) = comment_length(rest, &source[..at], text, false) {
            at += length.max(1);
        } else if let Some(length) = string_length(rest, text) {
            let string = &rest[..length];
            // `'a b'` is `"a b"` in a script and a style sheet.
            let inner = string.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''));
            let says = match inner {
                Some(inner) if matches!(text, Text::Script | Text::Style) && !inner.contains(['"', '\\']) => format!("\"{inner}\""),
                _ => string.to_owned(),
            };
            // Without a space, an edit of a string is an edit of a label, which the review reports
            // by itself. The parser of a page can leave a string of a script out.
            if text == Text::Script || string.contains(char::is_whitespace) {
                out.push(Mark { says, at: base + at });
            }
            at += length;
        } else {
            // A name can end in a letter that opens a string elsewhere: `seq'a'`.
            let word = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            if signs(first, at) {
                out.push(Mark { says: first.to_string(), at: base + at });
            }
            let is_prefix = text == Text::Oracle && word <= 2 && string_length(rest, text).is_some();
            at += if is_prefix { 0 } else { word.max(first.len_utf8()) };
        }
    }
}

/// The strings of a Makefile. A recipe is read by a shell. On other lines a `#` starts a comment
/// even between quotes.
fn makefile_strings(source: &str, out: &mut Vec<Mark>) {
    let mut start = 0;
    while start < source.len() {
        // A `\` at its end continues a line.
        let mut end = start;
        loop {
            let line = source[end..].find('\n').map_or(source.len(), |at| end + at + 1);
            let goes_on = source[end..line].ends_with("\\\n");
            end = line;
            if !goes_on || end == source.len() {
                break;
            }
        }
        let line = &source[start..end];
        let comment = if line.starts_with('\t') { None } else { line.find('#') };
        strings(&line[..comment.unwrap_or(line.len())], start, Text::Shell, |_, _| false, out);
        start = end;
    }
}

/// The blocks and declarations of a style sheet, in order: `a { b: c; d: e }` is `s{ss}`. An `s`
/// comes with its text, without spaces.
fn outline(source: &str) -> Vec<(char, String, usize)> {
    let mut out: Vec<(char, String, usize)> = Vec::new();
    // Where the text since the last sign starts, and that text.
    let mut open: Option<usize> = None;
    let mut says = String::new();
    let (mut parentheses, mut inserted) = (0usize, 0usize);
    let mut at = 0;
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        if let Some(length) = comment_length(rest, &source[..at], Text::Style, parentheses > 0) {
            at += length.max(1);
            continue;
        }
        let length = string_length(rest, Text::Style).unwrap_or(first.len_utf8());
        if rest.starts_with("#{") {
            // `#{$name}` is a value.
            inserted += 1;
            open.get_or_insert(at);
            says.push_str("#{");
            at += 2;
            continue;
        }
        match first {
            '(' => parentheses += 1,
            ')' => parentheses = parentheses.saturating_sub(1),
            _ => {}
        }
        if first == '}' && inserted > 0 {
            inserted -= 1;
            says.push(first);
        } else if matches!(first, '{' | '}' | ';') && parentheses == 0 && inserted == 0 {
            if let Some(start) = open.take() {
                out.push(('s', std::mem::take(&mut says), start));
            }
            if first != ';' {
                out.push((first, String::new(), at));
            }
        } else if !first.is_whitespace() {
            open.get_or_insert(at);
            says.push_str(&rest[..length]);
        }
        at += length;
    }
    out.extend(open.map(|start| ('s', says, start)));
    out
}

/// Elements that have no end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

/// Elements whose end tag may be left out.
const IMPLIED_END: &[&str] = &[
    "body", "caption", "colgroup", "dd", "dt", "head", "html", "li", "optgroup", "option", "p", "rp", "rt", "tbody",
    "td", "tfoot", "th", "thead", "tr",
];

/// The length of a tag, up to its `>`, and whether it is whole: closed, with a value for each name
/// that needs one, and with no name twice.
fn tag_length(rest: &str, is_xml: bool) -> (usize, bool) {
    let mut quote = None;
    let mut bare = String::new();
    let mut end = None;
    for (at, c) in rest.char_indices().skip(1) {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                bare.push('"');
            }
            None if c == '>' => {
                end = Some(at + 1);
                break;
            }
            // The next tag starts, so this one has no end.
            None if c == '<' => return (at, false),
            None => bare.push(c),
        }
    }
    let Some(end) = end else { return (rest.len(), false) };
    if !is_xml || rest.starts_with("</") {
        return (end, true);
    }
    // `<a b="" c="">` without its strings is `a b=" c="`.
    let mut names: Vec<&str> = bare.split('"').map(str::trim).collect();
    names.pop();
    let is_whole = names.iter().all(|name| name.ends_with('='));
    let mut names: Vec<&str> = names.iter().filter_map(|name| name.trim_end_matches('=').split_whitespace().last()).collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    (end, is_whole && names.len() == count)
}

/// The end tags of a page or an XML document, the tags that are broken, and the names of XML.
fn tags(source: &str, is_xml: bool, out: &mut Vec<Mark>) {
    let mut at = 0;
    while let Some(found) = source[at..].find('<') {
        at += found;
        let rest = &source[at..];
        let hidden = [("<!--", "-->"), ("<![CDATA[", "]]>")].into_iter().find(|(open, _)| rest.starts_with(open));
        if let Some((open, close)) = hidden {
            at += rest[open.len()..].find(close).map_or(rest.len(), |end| open.len() + end + close.len());
            continue;
        }
        let after = rest[1..].trim_start_matches(['/', '?']);
        if after.len() + 2 < rest.len() || !after.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            at += 1; // `a < b`, `<!DOCTYPE html>`
            continue;
        }
        if rest.starts_with("<?xml ") && !source[..at].trim_start_matches('\u{feff}').trim().is_empty() {
            // Only the first one declares something. Another one is an error.
            out.push(Mark { says: "<?xml ...?>".to_owned(), at });
        }
        let name = &after[..after.find(|c: char| c.is_whitespace() || "/><?\"'=".contains(c)).unwrap_or(after.len())];
        let name = if is_xml { name.to_owned() } else { name.to_ascii_lowercase() };
        let (length, is_whole) = tag_length(rest, is_xml);
        let tag = &rest[..length];
        let is_end = rest.starts_with("</");
        if !is_whole {
            // Its attributes are left to the review, with their order: `<img b a`.
            let open = &rest[..rest.len() - after.len()];
            out.push(Mark { says: format!("{open}{name}"), at });
        }
        let ends = is_end || tag.ends_with("/>");
        if is_whole && ends && (is_xml || !VOID.contains(&name.as_str()) && !IMPLIED_END.contains(&name.as_str())) {
            out.push(Mark { says: format!("</{name}>"), at });
        }
        if is_xml && !is_end {
            // The name of a namespace is a value that no node shows.
            for (start, _) in tag.match_indices("xmlns") {
                let namespace = tag[start..].split_once('=').and_then(|(name, value)| {
                    let value = value.trim_start();
                    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                    Some(format!("{}=\"{}\"", name.trim_end(), value[1..].split(quote).next()?))
                });
                out.extend(namespace.map(|says| Mark { says, at: at + start }));
            }
        }
        at += length;
        if !is_xml && !ends && is_whole && matches!(name.as_str(), "script" | "style") {
            let body = &source[at..];
            let end = body.to_ascii_lowercase().find(&format!("</{name}")).unwrap_or(body.len());
            // Another start tag in here is text, and breaks the script or the style.
            out.extend(body[..end].match_indices(&format!("<{name}")).map(|(start, open)| Mark { says: open.to_owned(), at: at + start }));
            let is_code = !tag.contains("type=") || ["javascript", "module", "text/css"].iter().any(|kind| tag.contains(kind));
            if is_code {
                let is_script = name == "script";
                let text = if is_script { Text::Script } else { Text::Style };
                strings(&body[..end], at, text, |sign, _| is_script && "()[]{}".contains(sign), out);
            }
            at += end;
        }
    }
}

/// The quotes that an import leaves open. Its node shows the name of the module without them.
fn open_quotes(source: &str, out: &mut Vec<Mark>) {
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        if line.trim_start().starts_with("import ") {
            let mut at = 0;
            while let Some(found) = line[at..].find(['"', '\'']) {
                at += found;
                let length = string_length(&line[at..], Text::Script);
                if length.is_none() {
                    out.push(Mark { says: line.trim().to_owned(), at: start + at });
                }
                at += length.unwrap_or(1);
            }
        }
        start += line.len();
    }
}

fn marks(source: &str, language: &str) -> Vec<Mark> {
    let mut out = Vec::new();
    match language {
        "html" | "xml" => tags(source, language == "xml", &mut out),
        "css" | "scss" => strings(source, 0, Text::Style, |_, _| false, &mut out),
        "make" | "makefile" => makefile_strings(source, &mut out),
        "dockerfile" => {
            // `ENV A b` is `ENV A=b`, and nowhere else is a sign without a meaning.
            let sets_name = |at: usize| {
                let word = source[..at].rsplit('\n').next().and_then(|line| line.split_whitespace().next());
                word.is_some_and(|word| ["ENV", "LABEL"].iter().any(|known| known.eq_ignore_ascii_case(word)))
            };
            strings(source, 0, Text::Shell, |sign, at| sign == '=' && !sets_name(at), &mut out);
        }
        "plsql" => strings(source, 0, Text::Oracle, |_, _| false, &mut out),
        "mdx" | "vue" | "svelte" | "astro" => open_quotes(source, &mut out),
        _ => {}
    }
    out
}

/// The marks of each side that the other one does not have.
fn unmatched(old: Vec<Mark>, new: Vec<Mark>) -> (Vec<Mark>, Vec<Mark>) {
    let mut count: HashMap<String, i64> = HashMap::new();
    new.iter().for_each(|mark| *count.entry(mark.says.clone()).or_default() += 1);
    old.iter().for_each(|mark| *count.entry(mark.says.clone()).or_default() -= 1);
    // Of several equal ones the last is the one too many.
    let mut pick = |marks: Vec<Mark>, sign: i64| {
        let mut left: Vec<Mark> = marks.into_iter().rev().filter(|mark| match count.get_mut(&mark.says) {
            Some(n) if *n * sign > 0 => {
                *n -= sign;
                true
            }
            _ => false,
        }).collect();
        left.reverse();
        left
    };
    (pick(old, -1), pick(new, 1))
}

/// The smallest node around a place in the source.
fn node_at<'a>(tree: &'a SemanticNode, source: &str, at: usize) -> &'a SemanticNode {
    let lines = crate::rust_line_offsets(source);
    let mut node = tree;
    while let Some(child) = node.children.iter().find(|child| {
        span_at(child, source, &lines).is_some_and(|(start, end)| start <= at && at < end)
    }) {
        node = child;
    }
    node
}

/// Adds a change when the files differ in a mark. True when they do.
pub(crate) fn report<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    (old_tree, new_tree): (&'a SemanticNode, &'a SemanticNode),
    (old_source, new_source, language): (&str, &str, &str),
) -> bool {
    // A line ending is layout.
    let (old_text, new_text) = (old_source.replace("\r\n", "\n"), new_source.replace("\r\n", "\n"));
    let (gone, come) = unmatched(marks(&old_text, language), marks(&new_text, language));
    let (places, description) = if let Some(first) = gone.first().or(come.first()) {
        let place = first.at;
        let nodes = if gone.is_empty() { (old_tree, node_at(new_tree, &new_text, place)) } else { (node_at(old_tree, &old_text, place), new_tree) };
        let named = if gone.is_empty() { nodes.1 } else { nodes.0 };
        let says = |marks: &[Mark]| marks.iter().map(|mark| mark.says.clone()).collect::<Vec<_>>();
        (nodes, describe_edit(&says(&gone), &says(&come), named))
    } else if matches!(language, "css" | "scss") {
        let (old, new) = (outline(&old_text), outline(&new_text));
        if old.iter().map(|(kind, ..)| kind).eq(new.iter().map(|(kind, ..)| kind)) {
            return false;
        }
        let same = old.iter().zip(&new).take_while(|(a, b)| (a.0, &a.1) == (b.0, &b.1)).count();
        let empty = (' ', String::new(), 0);
        let (a, b) = (old.get(same).unwrap_or(&empty), new.get(same).unwrap_or(&empty));
        let line = |text: &str, at: usize| text[at..].lines().next().unwrap_or_default().trim().trim_end_matches(';').to_owned();
        let description = if (a.0, b.0) == ('s', 's') {
            // One of the two goes on into the next declaration.
            if b.1.starts_with(&a.1) {
                format!("Remove the semicolon after '{}'", line(&old_text, a.2))
            } else if a.1.starts_with(&b.1) {
                format!("Add a semicolon after '{}'", line(&new_text, b.2))
            } else {
                format!("Change '{}' to '{}'", line(&old_text, a.2), line(&new_text, b.2))
            }
        } else if a.0 == 's' {
            format!("Move '{}' to another block", line(&old_text, a.2))
        } else if b.0 == 's' {
            format!("Move '{}' to another block", line(&new_text, b.2))
        } else {
            "Change where a block ends".to_owned()
        };
        ((node_at(old_tree, &old_text, a.2), node_at(new_tree, &new_text, b.2)), description)
    } else if matches!(language, "mdx" | "vue" | "svelte" | "astro") {
        let Some(description) = crate::tag_nesting::moved_end((&old_text, &new_text, language)) else { return false };
        ((old_tree, new_tree), description)
    } else {
        return false;
    };
    changes.push(ChangeDraft {
        change_type: "MODIFICATION",
        old_node: Some(places.0),
        new_node: Some(places.1),
        description,
        old_index: None,
        new_index: None,
        confidence: 0.85,
        refactoring_kind: None,
        text_diff: None,
    });
    true
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "unread_marks_source_tests.rs"]
mod unread_marks_source_tests;
