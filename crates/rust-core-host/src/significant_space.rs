//! Spaces that count, where the nodes of the tree do not show them.
//!
//! Equal trees prove two sources equal only as far as the parser wrote the difference into a
//! node. These parsers join the spaces in some text whose spaces a reader or a program sees:
//! preformatted text, the value of an attribute, a template literal, a code span in a table, the
//! line break that two spaces at the end of a line make, the alignment of a table column. When a
//! review has no change left, this looks at that text once more, and reports what is different.
use crate::layout_spelling::{code_span, same_text_key, script_literals};
use crate::opaque_payload::span_at;
use crate::{ChangeDraft, SemanticNode};

struct Part {
    start: usize,
    /// Its place among the parts. The attributes of one element are in the order of their names,
    /// because they may have changed places too.
    order: (usize, String),
    text: String,
    /// Compared as it is. If not, only its spaces are looked at: the review has seen the words.
    exact: bool,
    line_break: bool,
}

fn part(start: usize, text: &str) -> Part {
    Part { start, order: (start, String::new()), text: text.to_owned(), exact: false, line_break: false }
}

/// What stands between the tags of each `<pre>` and `<textarea>`.
fn preformatted(source: &str, base: usize, out: &mut Vec<Part>) {
    let lower = source.to_ascii_lowercase();
    for tag in ["pre", "textarea", "listing"] {
        let mut at = 0;
        while let Some(open) = lower[at..].find(&format!("<{tag}")).map(|found| at + found) {
            at = open + tag.len() + 1;
            if !lower[at..].starts_with(|c: char| c == '>' || c.is_ascii_whitespace()) {
                continue;
            }
            let Some(start) = lower[at..].find('>').map(|found| at + found + 1) else { break };
            let Some(end) = lower[start..].find(&format!("</{tag}")).map(|found| start + found) else { break };
            out.push(part(base + start, &source[start..end]));
            at = end;
        }
    }
}

fn code_spans(text: &str, base: usize, out: &mut Vec<Part>) {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let ticks = rest.len() - rest.trim_start_matches('`').len();
        let len = match rest.as_bytes()[0] {
            b'\\' => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
            b'`' => match code_span(rest, ticks) {
                Some(len) => {
                    out.push(part(base + at, &rest[..len]));
                    len
                }
                None => ticks,
            },
            _ => rest.chars().next().map_or(1, char::len_utf8),
        };
        at += len.min(rest.len());
    }
}

/// GFM: the row under the head says with its colons how each column is aligned.
fn alignment(text: &str, base: usize) -> Option<Part> {
    let head = text.find('\n')? + 1;
    let row = text[head..].lines().next()?;
    let row_text = row.trim_start_matches(|c: char| c == '>' || c.is_whitespace()).trim();
    let cells = row_text.trim_matches('|').split('|').map(|cell| {
        let cell = cell.trim();
        match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => ":-:",
            (true, false) => ":--",
            (false, true) => "--:",
            _ => "---",
        }
    });
    Some(Part { exact: true, ..part(base + head, &cells.collect::<Vec<_>>().join(" | ")) })
}

/// The place, the name and the quoted value of an attribute whose value is a text. In code, in a
/// list of names and in CSS, the amount of space is layout.
fn attribute_text<'a>(node: &SemanticNode, source: &'a str, lines: &[usize]) -> Option<(usize, &'a str, &'a str)> {
    let (start, end) = span_at(node, source, lines).filter(|_| node.node_type == "attribute")?;
    let (name, value) = source.get(start..end)?.split_once('=')?;
    let is_layout = name.starts_with([':', '@', '#', '.']) || name.starts_with("v-")
        || matches!(name.trim(), "class" | "style") || value.contains('{');
    (!is_layout && value.trim_start().starts_with(['"', '\''])).then_some((end - value.len(), name.trim(), value))
}

fn parts(tree: &SemanticNode, source: &str, language: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let lines = crate::rust_line_offsets(source);
    let component = matches!(language, "vue" | "svelte" | "astro");
    if component {
        preformatted(source, 0, &mut out);
        for (start, body) in crate::layout_spelling::scripts(source, language) {
            out.extend(script_literals(body).into_iter().map(|(at, text)| part(start + at, &text)));
        }
    } else if language != "markdown" && language != "mdx" {
        return out;
    }
    let nodes: Vec<_> = tree.descendants();
    for (at, node) in nodes.iter().enumerate() {
        let Some((start, end)) = span_at(node, source, &lines) else { continue };
        let Some(text) = source.get(start..end) else { continue };
        if component {
            for (at, name, value) in node.children.iter().filter_map(|child| attribute_text(child, source, &lines)) {
                out.push(Part { order: (start, name.to_owned()), ..part(at, value) });
            }
        }
        match node.node_type.as_str() {
            "paragraph" => {
                code_spans(text, start, &mut out);
                // The MDX parser gives each line a paragraph of its own.
                let next = nodes.get(at + 1).filter(|next| {
                    next.node_type == "paragraph" && next.position.start_line == node.position.end_line + 1
                });
                if language == "mdx" && next.is_some() {
                    let tail = source[end..].split('\n').next().unwrap_or("").trim_end_matches('\r');
                    let hard = tail.ends_with("  ") && tail.trim().is_empty();
                    out.push(Part { exact: true, line_break: true, ..part(start, if hard { "  " } else { "" }) });
                }
            }
            "pipe_table" => {
                code_spans(text, start, &mut out);
                out.extend(alignment(text, start));
            }
            "html_block" => preformatted(text, start, &mut out),
            _ => {}
        }
    }
    out.sort_by(|a, b| a.order.cmp(&b.order));
    out
}

fn innermost<'a>(tree: &'a SemanticNode, source: &str, lines: &[usize], at: usize) -> &'a SemanticNode {
    let holds = |node: &&'a SemanticNode| span_at(node, source, lines).is_some_and(|(start, end)| start <= at && at < end);
    let size = |node: &&'a SemanticNode| span_at(node, source, lines).map_or(usize::MAX, |(start, end)| end - start);
    // The last of those with one span is the deepest.
    tree.descendants().into_iter().rev().filter(holds).min_by_key(size).unwrap_or(tree)
}

/// Reports the text whose spaces count and changed, for a review that has no other change.
pub(crate) fn report<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old: &'a SemanticNode,
    new: &'a SemanticNode,
    sources: (&str, &str, &str),
) {
    let (old_source, new_source, language) = sources;
    if !changes.is_empty() || old_source == new_source {
        return;
    }
    let (before, after) = (parts(old, old_source, language), parts(new, new_source, language));
    if before.len() != after.len() {
        return;
    }
    let (old_lines, new_lines) = (crate::rust_line_offsets(old_source), crate::rust_line_offsets(new_source));
    for (a, b) in before.iter().zip(&after) {
        // A line break in the file is spelled in two ways.
        let (x, y) = (a.text.replace("\r\n", "\n"), b.text.replace("\r\n", "\n"));
        if x == y || !(a.exact || same_text_key(&x) == same_text_key(&y)) {
            continue;
        }
        let old_node = innermost(old, old_source, &old_lines, a.start);
        let new_node = innermost(new, new_source, &new_lines, b.start);
        let place = &new_node.label;
        let description = match a.line_break {
            true if y.is_empty() => format!("Remove the line break after paragraph('{place}')"),
            true => format!("Add a line break after paragraph('{place}')"),
            false => crate::unparsed_text::describe_edit(&[x.clone()], &[y.clone()], new_node),
        };
        changes.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(old_node),
            new_node: Some(new_node),
            old_index: None,
            new_index: None,
            confidence: 1.0,
            description,
            refactoring_kind: None,
            text_diff: Some(format!("{x} -> {y}")),
        });
    }
}
