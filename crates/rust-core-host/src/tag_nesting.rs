//! Where the elements of a Vue, Svelte or Astro component, or of an MDX page, end.
//!
//! The parsers of these languages list the elements of a template one after the other, so only the
//! closing tags say what is inside what, and those are in no node. With `</div>` one line higher,
//! a paragraph leaves the `div`, and the review called the two files equivalent.
//!
//! The closing tags are read from the source and compared by the content that stands before them.
//! When the content itself changed, that change is reported and nothing is said here.
use crate::opaque_payload::span_at;
use crate::{ChangeDraft, SemanticNode};

/// Reports of one kind for a file: more say no more to a reader.
const MAX_CHANGES: usize = 5;

/// Elements without an end tag. For these, `<br/>` is `<br>`.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

#[derive(Debug, Default, PartialEq)]
struct Tags {
    /// The start tags and the stretches of text between tags, in order.
    content: Vec<String>,
    /// Each end: its element, how much content stands before it, and where its start tag stands.
    ends: Vec<(String, usize, Option<usize>)>,
}

fn name_length(text: &str) -> usize {
    text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))).unwrap_or(text.len())
}

/// The length of a tag up to its `>`. One in a string or in an expression does not end it.
fn tag_length(text: &str) -> Option<usize> {
    let (mut quote, mut braces) = (None, 0usize);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{') => braces += 1,
            (None, '}') => braces = braces.saturating_sub(1),
            (None, '>') if braces == 0 => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// `None` when a tag has no end: such a file is not read here.
fn tags(source: &str, language: &str) -> Option<Tags> {
    let mut at = 0;
    if language == "astro" && source.trim_start().starts_with("---") {
        let start = source.len() - source.trim_start().len() + 3;
        at = start + source[start..].find("\n---")? + 4;
    }
    let mut out = Tags::default();
    let mut open: Vec<(String, usize)> = Vec::new();
    let mut in_text = false;
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        let comment = [("<!--", "-->"), ("{/*", "*/}")].into_iter().find(|(open, _)| rest.starts_with(open));
        if let Some((_, end)) = comment {
            at += rest.find(end)? + end.len();
            continue;
        }
        let is_end = rest.starts_with("</");
        let after = rest.strip_prefix("</").or_else(|| rest.strip_prefix('<'));
        let is_tag = |after: &&str| {
            after.starts_with(|c: char| c.is_ascii_alphabetic()) || (language == "astro" && after.starts_with('>'))
        };
        if let Some(after) = after.filter(is_tag) {
            in_text = false;
            let length = tag_length(rest)?;
            let name = after[..name_length(after)].to_owned();
            // `<Input>` is a component, whatever `<input>` is.
            let is_void = VOID.contains(&name.as_str());
            if is_end {
                let start = open.iter().rposition(|(open, _)| *open == name).map(|found| {
                    let start = open[found].1;
                    open.truncate(found);
                    start
                });
                out.ends.push((name, out.content.len(), start));
                at += length;
                continue;
            }
            out.content.push(format!("<{name}"));
            let is_whole = rest[..length].ends_with("/>");
            if is_whole && !is_void {
                out.ends.push((name, out.content.len(), Some(at)));
            } else if !is_void && matches!(name.as_str(), "script" | "style") {
                // Its text is not markup.
                let closing = format!("</{name}");
                let body = &rest[length..];
                let end = body.find(&closing)?;
                out.ends.push((name, out.content.len(), Some(at)));
                at += length + end + tag_length(&body[end..])?;
                continue;
            } else if !is_void {
                open.push((name, at));
            }
            at += length;
            continue;
        }
        // `{value}` can leave an element while the text before it stays.
        if !first.is_whitespace() && (!in_text || first == '{') {
            out.content.push(String::new());
            in_text = true;
        }
        at += first.len_utf8();
    }
    Some(out)
}

/// For a review without a change: an element that holds other content than before, also when text
/// joined the text next to it. [`report`] leaves that to the review, as most often it is a change
/// of the content.
pub(crate) fn moved_end((old_source, new_source, language): (&str, &str, &str)) -> Option<String> {
    let (old, new) = (tags(old_source, language)?, tags(new_source, language)?);
    let name = |tags: &Tags, at: usize| tags.ends.get(at).map(|(name, before, _)| (name.clone(), *before));
    let count = old.ends.len().max(new.ends.len());
    let first = (0..count).find(|at| name(&old, *at) != name(&new, *at));
    let (name, _) = match first {
        Some(at) => name(&old, at).or_else(|| name(&new, at))?,
        None if old.content != new.content => return Some("Move content from one element to another".to_owned()),
        None => return None,
    };
    Some(format!("Move the end of '{name}': other content is inside '{name}' now"))
}

pub(crate) fn report<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old_tree: &'a SemanticNode,
    new_tree: &'a SemanticNode,
    (old_source, new_source, language): (&str, &str, &str),
) {
    if !matches!(language, "vue" | "svelte" | "astro" | "mdx") || old_source == new_source {
        return;
    }
    let draft = |old_node, new_node, description| ChangeDraft {
        change_type: "MODIFICATION",
        old_node: Some(old_node),
        new_node: Some(new_node),
        description,
        old_index: None,
        new_index: None,
        confidence: 0.85,
        refactoring_kind: None,
        text_diff: None,
    };
    let (old, new) = match (tags(old_source, language), tags(new_source, language)) {
        (Some(old), Some(new)) => (old, new),
        (None, None) => return,
        (old, _) => {
            // One of the files is broken, and the other is not.
            if changes.is_empty() {
                let text = if old.is_some() { "Leave a tag without an end" } else { "Give an end to a tag that had none" };
                changes.push(draft(old_tree, new_tree, text.to_owned()));
            }
            return;
        }
    };
    let place = |(name, before, _): &(String, usize, Option<usize>)| (name.clone(), *before);
    if old.content != new.content || old.ends.iter().map(place).eq(new.ends.iter().map(place)) {
        return;
    }
    let element = |tree: &'a SemanticNode, source: &str, start: Option<usize>| {
        let lines = crate::rust_line_offsets(source);
        let starts_there = |node: &&SemanticNode| span_at(node, source, &lines).is_some_and(|span| Some(span.0) == start);
        tree.descendants().into_iter().filter(|node| node.node_type == "element").find(starts_there).unwrap_or(tree)
    };
    let mut added: Vec<_> = new.ends.iter().collect();
    let mut gone = Vec::new();
    for end in &old.ends {
        match added.iter().position(|other| place(other) == place(end)) {
            Some(at) => drop(added.remove(at)),
            None => gone.push(end),
        }
    }
    let mut found = Vec::new();
    let mut unpaired = Vec::new();
    for end in gone {
        match added.iter().position(|other| other.0 == end.0).map(|at| added.remove(at)) {
            Some(to) => found.push((end.2, to.2, format!("Move the end of '{0}': other content is inside '{0}' now", end.0))),
            None => unpaired.push((end.2, end.2, format!("Remove closing tag '</{}>'", end.0))),
        }
    }
    unpaired.extend(added.into_iter().map(|end| (end.2, end.2, format!("Add closing tag '</{}>'", end.0))));
    // Such a file is broken, and most often that was reported by the text of the tag.
    if changes.is_empty() && found.is_empty() {
        found = unpaired;
        if found.is_empty() {
            found.push((None, None, "Change the order of closing tags".to_owned()));
        }
    }
    found.truncate(MAX_CHANGES);
    for (from, to, description) in found {
        changes.push(draft(element(old_tree, old_source, from), element(new_tree, new_source, to), description));
    }
}

#[cfg(test)]
mod tests {
    use super::tags;

    fn same(language: &str, old: &str, new: &str) -> bool {
        let read = |source| {
            let tags = tags(source, language).expect("complete tags");
            let ends: Vec<_> = tags.ends.into_iter().map(|(name, before, _)| (name, before)).collect();
            (tags.content, ends)
        };
        read(old) == read(new)
    }

    #[test]
    fn layout_and_the_spelling_of_an_end_are_the_same() {
        for (language, old, new) in [
            ("vue", "<div><br><A></A></div>", "<div>\n  <br />\n  <A />\n</div>"),
            ("svelte", "<p>a</p>", "<p>a<!-- </p> --></p >"),
            ("svelte", "<a b={x > 1} c=\">\">t</a>", "<a\n b={x > 1}\n c=\">\"\n>\nt</a>"),
            ("astro", "---\nconst a = '</p>';\n---\n<p>a</p>", "---\nconst a = 1;\n---\n<p>a</p>"),
            ("astro", "<p>a</p>{/* </b> */}", "<p>a</p>"),
            ("svelte", "<Input /><Link/>", "<Input></Input><Link></Link>"),
            ("astro", "é—<p>’a</p>é", "é—\n<p>’a</p>\né"),
            ("vue", "<script>\nif (a < b) '</div>'\n</script><p>x</p>", "<script>\nb\n</script>\n<p>x</p>"),
        ] {
            assert!(same(language, old, new), "{language}: {old}");
        }
    }

    #[test]
    fn content_on_the_other_side_of_an_end_is_not() {
        for (language, old, new) in [
            ("vue", "<div><p>a</p></div>", "<div></div><p>a</p>"),
            ("svelte", "<p>a</p>", "<p></p>a"),
            ("astro", "<><b>x</b></>", "<><b>x</></b>"),
            ("svelte", "<div><p>a</p></div>", "<div><p>a</p>"),
        ] {
            assert!(!same(language, old, new), "{language}: {old}");
        }
    }
}
