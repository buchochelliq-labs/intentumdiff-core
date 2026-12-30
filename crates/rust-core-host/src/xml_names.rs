//! The names of an XML document, with the namespace that each one is in.
//!
//! A prefix is only a short form: `<a:item xmlns:a="http://x">` and `<item xmlns="http://x">` are
//! one element. The parser reads them so, and leaves the declarations out of the tree. Four things
//! that a prefix can mean are not in the tree, and are marks here:
//!
//! - the namespace of an attribute, `a:k="1"`
//! - a prefix in a value or a text, `xsi:type="a:T"`, `select="a:b/c"`
//! - the default namespace in a value that names a type or an element, `type="T"` in a schema
//! - a namespace that no name uses
//!
//! A document type and a signature are about the text as it is typed, so with one of them every
//! prefix counts.
use std::collections::HashMap;

/// Attributes whose value is often a name: in a schema, a service description or a style sheet a
/// name without a prefix is in the default namespace.
const NAMING: &[&str] = &[
    "arrayType", "base", "binding", "element", "itemType", "memberTypes", "message", "ref", "refer", "substitutionGroup",
    "type",
];

const SIGNATURE: &str = "http://www.w3.org/2000/09/xmldsig#";

/// Whether a prefix can be read for what it stands for.
pub(crate) fn prefixes_are_short_forms(source: &str) -> bool {
    !source.contains("<!DOCTYPE") && !source.contains(SIGNATURE)
}

struct Declared<'a> {
    prefix: &'a str,
    uri: &'a str,
    /// The element that declares it, how that is typed, and where.
    element: String,
    at: usize,
    used: bool,
}

/// The elements that are open, each with the first of its declarations.
#[derive(Default)]
pub(crate) struct Names<'a> {
    declared: Vec<Declared<'a>>,
    open: Vec<usize>,
    /// How many elements have started. What a prefix means belongs to one of them: two elements
    /// that swap their namespaces have the same marks otherwise.
    count: usize,
}

/// A mark: what it means, what the file says, and where.
pub(crate) type Name = (String, String, usize);

impl<'a> Names<'a> {
    fn find(&mut self, prefix: &str) -> Option<&'a str> {
        let found = self.declared.iter_mut().rev().find(|declared| declared.prefix == prefix)?;
        found.used = true;
        Some(found.uri)
    }

    /// `a:item` as `{http://x}item`. A name without a prefix is only in the default namespace
    /// when it is the name of an element.
    fn expand(&mut self, name: &str, is_element: bool) -> String {
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        if prefix.is_empty() && !is_element {
            return name.to_owned();
        }
        match self.find(prefix) {
            Some("") => local.to_owned(),
            Some(uri) => format!("{{{uri}}}{local}"),
            None => name.to_owned(),
        }
    }

    /// Reads a start tag.
    pub(crate) fn start(&mut self, name: &str, tag: &'a str, at: usize, out: &mut Vec<Name>) {
        self.open.push(self.declared.len());
        self.count += 1;
        let attributes = attributes(tag);
        for (key, value, start) in &attributes {
            let prefix = key.strip_prefix("xmlns:").or((*key == "xmlns").then_some(""));
            if let Some(prefix) = prefix {
                let element = name.to_owned();
                self.declared.push(Declared { prefix, uri: value, element, at: at + start, used: false });
            }
        }
        self.expand(name, true);
        for (key, value, start) in &attributes {
            if *key == "xmlns" || key.starts_with("xmlns:") {
                continue;
            }
            let full_key = self.expand(key, false);
            if full_key != *key {
                out.push((format!("{} {key}={full_key}", self.count), format!("{key}="), at + start));
            }
            let local = key.rsplit(':').next().unwrap_or(key);
            // `exclude-result-prefixes="a b"` names the prefixes themselves.
            if local.contains("prefix") {
                for prefix in value.split_whitespace() {
                    let uri = self.find(if prefix == "#default" { "" } else { prefix });
                    out.push((format!("{} {full_key}={prefix}={uri:?}", self.count), format!("{key}=\"{value}\""), at + start));
                }
            }
            self.value(value, at + start, out);
            let is_name = !value.is_empty() && !value.contains([':', '/', '(', '<']);
            if is_name && NAMING.contains(&local) {
                let uri = self.find("").unwrap_or_default();
                if !uri.is_empty() {
                    out.push((format!("{} {local}={{{uri}}}{value}", self.count), format!("{key}=\"{value}\""), at + start));
                }
            }
        }
    }

    /// Reads the prefixes in a value or in a text.
    pub(crate) fn value(&mut self, text: &str, at: usize, out: &mut Vec<Name>) {
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
        for (colon, _) in text.match_indices(':') {
            let start = text[..colon].rfind(|c| !is_name(c)).map_or(0, |before| {
                before + text[before..].chars().next().map_or(1, char::len_utf8)
            });
            let prefix = &text[start..colon];
            if prefix.is_empty() {
                continue;
            }
            // Only a prefix that is declared here, which `http` and `12` are not.
            if let Some(uri) = self.find(prefix) {
                let says = text[start..].split(|c: char| !(is_name(c) || c == ':' || c == '*')).next().unwrap_or(prefix);
                out.push((format!("{} {says}={{{uri}}}", self.count), says.to_owned(), at + start));
            }
        }
    }

    /// The end of the file, where elements can still be open.
    pub(crate) fn finish(&mut self, out: &mut Vec<Name>) {
        while !self.open.is_empty() {
            self.end("", out);
        }
    }

    /// The end of the element that was opened last, whose name is *name*. Gives its full name, and
    /// a mark for each namespace that nothing in it has used.
    pub(crate) fn end(&mut self, name: &str, out: &mut Vec<Name>) -> String {
        let full = self.expand(name, true);
        let first = self.open.pop().unwrap_or(0);
        for unused in self.declared.split_off(first.min(self.declared.len())).into_iter().filter(|declared| !declared.used) {
            let colon = if unused.prefix.is_empty() { "" } else { ":" };
            let says = format!("<{} xmlns{colon}{}=\"{}\"", unused.element, unused.prefix, unused.uri);
            out.push((says.clone(), says, unused.at));
        }
        full
    }
}

/// The text that an element owns, with its full name for the one in its tags, and without the
/// declarations when every use of them is in the name of an element. *label* is the full name.
pub(crate) fn own_text(mut gaps: Vec<String>, label: &str, span: &str, source: &str) -> Vec<String> {
    let name_end = |text: &str| text.find(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).unwrap_or(text.len());
    let Some(name) = gaps[0].strip_prefix('<').map(|rest| rest[..name_end(rest)].to_owned()) else { return gaps };
    if !label.starts_with('{') || label.rsplit('}').next() != name.rsplit(':').next() {
        return gaps;
    }
    if gaps.iter().any(|gap| gap.contains("xmlns")) {
        if !prefixes_are_short_forms(source) || crate::unread_marks::prefixes_have_other_uses(span) {
            return gaps;
        }
        for gap in &mut gaps {
            while let Some((start, end)) = declaration(gap) {
                gap.replace_range(start..end, "");
            }
        }
    }
    gaps[0].replace_range(1..1 + name.len(), label);
    if let Some(last) = gaps.last_mut() {
        let end = last.rfind("</").map(|at| at + 2).filter(|at| last[*at..].starts_with(&name));
        if let Some(at) = end {
            last.replace_range(at..at + name.len(), label);
        }
    }
    gaps
}

/// Where ` xmlns:a="u"` stands, with the space before it.
fn declaration(text: &str) -> Option<(usize, usize)> {
    let start = text.find("xmlns").filter(|at| text[..*at].ends_with(char::is_whitespace))?;
    let value = start + text[start..].find(['"', '\''])?;
    let quote = text[value..].chars().next()?;
    let is_declaration = text[start..value].trim_end().ends_with('=');
    let end = value + 1 + text[value + 1..].find(quote)? + 1;
    is_declaration.then_some((text[..start].trim_end().len(), end))
}

/// The attributes of a tag, each with its value as it is typed and its place in the tag.
fn attributes(tag: &str) -> Vec<(&str, &str, usize)> {
    let mut out = Vec::new();
    let mut at = tag.find(char::is_whitespace).unwrap_or(tag.len());
    while let Some(equals) = tag[at..].find('=').map(|found| at + found) {
        let key = tag[at..equals].trim();
        let start = at + tag[at..equals].find(key).unwrap_or(0);
        let rest = tag[equals + 1..].trim_start();
        let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else { break };
        let open = tag.len() - rest.len() + 1;
        let Some(length) = tag[open..].find(quote) else { break };
        out.push((key, &tag[open..open + length], start));
        at = open + length + 1;
    }
    out
}
