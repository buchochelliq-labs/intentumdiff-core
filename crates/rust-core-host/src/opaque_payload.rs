//! Source-backed updates for parser payload omitted from the exported node projection.
use crate::*;

fn local_hash_delta(old: &SemanticNode, new: &SemanticNode) -> bool {
    old.structural_hash != new.structural_hash
        && old.node_type == new.node_type
        && old.label == new.label
        && old.children.len() == new.children.len()
        && old
            .children
            .iter()
            .zip(&new.children)
            .all(|(a, b)| a.node_type == b.node_type)
}

/// `a++` and `++a`: an operator on the other side of the same operand is an edit of the node.
fn operator_moved(old: &SemanticNode, new: &SemanticNode) -> bool {
    let is_operator = |node: &SemanticNode| node.node_type == operator_tokens::OPERATOR_NODE_TYPE;
    let mut hashes = [old, new].map(|node| node.children.iter().map(|c| c.structural_hash.as_str()).collect::<Vec<_>>());
    let places = [old, new].map(|node| node.children.iter().map(is_operator).collect::<Vec<_>>());
    hashes.iter_mut().for_each(|side| side.sort_unstable());
    old.node_type == new.node_type && places[0] != places[1] && hashes[0] == hashes[1]
}

/// Compare only source owned by this node; projected children cannot
/// supply a false payload delta or mask a missing type/table-header/value token.
pub(crate) fn gaps(node: &SemanticNode, source: &str) -> Option<Vec<String>> {
    gaps_at(node, source, &rust_line_offsets(source), &[])
}

/// As `gaps`, for a caller that asks for many nodes of one source. `taken` are spans in the node
/// that belong to nodes which are not below it.
pub(crate) fn gaps_at(
    node: &SemanticNode,
    source: &str,
    lines: &[usize],
    taken: &[(usize, usize)],
) -> Option<Vec<String>> {
    let (start, end) = reach(node, source, lines)?;
    let mut stray = Vec::new();
    let mut cursor = start;
    let mut free = Vec::new();
    for child in &node.children {
        let (cs, ce) = reach(child, source, lines)?;
        // One that lies in the child before it, or that is listed out of order.
        if cs < cursor {
            stray.push(child);
            free.push((cursor, cursor));
            continue;
        }
        free.push((cursor, cs));
        cursor = ce;
    }
    free.push((cursor, end));
    let stray = stray.into_iter().filter_map(|node| reach(node, source, lines));
    let mut stray: Vec<_> = stray.chain(taken.iter().copied()).collect();
    stray.sort_unstable();
    let mut next = 0;
    free.into_iter()
        .map(|(mut from, to)| {
            let mut own = String::new();
            while stray.get(next).is_some_and(|(_, e)| *e <= from) {
                next += 1;
            }
            for &(s, e) in stray[next..].iter().take_while(|(s, _)| *s < to) {
                if e <= from {
                    continue;
                }
                if s > from {
                    own.push_str(source.get(from..s)?);
                }
                own.push(' ');
                from = from.max(e);
            }
            own.push_str(source.get(from.min(to)..to)?);
            Some(own)
        })
        .collect()
}

pub(crate) fn span_at(node: &SemanticNode, source: &str, lines: &[usize]) -> Option<(usize, usize)> {
    let at = &node.position;
    let start = rust_offset_from_line_col(source, lines, at.start_line, at.start_col)?;
    let end = rust_offset_from_line_col(source, lines, at.end_line, at.end_col)?;
    (start <= end).then_some((start, end))
}

/// The span of the node and of every node below it. Some parsers place a declaration at its name,
/// and its type or its members after it: the `:` between them belongs to the declaration, and not
/// to the node around it.
fn reach(node: &SemanticNode, source: &str, lines: &[usize]) -> Option<(usize, usize)> {
    let own = span_at(node, source, lines)?;
    node.children.iter().try_fold(own, |(start, end), child| {
        let (cs, ce) = reach(child, source, lines)?;
        Some((start.min(cs), end.max(ce)))
    })
}

/// The text that a node owns, as every comparison here reads it.
pub(crate) fn own_gaps(node: &SemanticNode, source: &str, lines: &[usize], language: &str) -> Option<Vec<String>> {
    // `atx_heading` has read all of it: the level and the title, without the `#`s that close it.
    if node.node_type == "atx_heading" && matches!(language, "markdown" | "mdx") {
        return Some(Vec::new());
    }
    let gaps = gaps_at(node, source, lines, &[])?;
    // `f"{a=}"` prints the expression as it is typed, so there its spaces are text as well.
    if language == "python" && self_documenting(node, &gaps) {
        let (start, end) = span_at(node, source, lines)?;
        return Some(vec![source[start..end].to_owned()]);
    }
    let gaps = match span_at(node, source, lines) {
        Some((start, end)) if language == "xml" && node.node_type == "element" => {
            xml_names::own_text(gaps, &node.label, &source[start..end], source)
        }
        _ => gaps,
    };
    let gaps = same_spelling::unify(one_quote(gaps), node, language);
    Some(unparsed_text::with_unpaired_tags(gaps, node, language))
}

/// What stands between the quotes of a string is a node, and a parser gives strings that read their
/// text differently another kind. So which quote delimits this one says nothing.
fn one_quote(mut gaps: Vec<String>) -> Vec<String> {
    let last = gaps.len().saturating_sub(1);
    if last > 0 && gaps[0].starts_with('\'') && gaps[last].ends_with('\'') {
        gaps[0].replace_range(..1, "\"");
        let end = gaps[last].len() - 1;
        gaps[last].replace_range(end.., "\"");
    }
    gaps
}

fn self_documenting(node: &SemanticNode, gaps: &[String]) -> bool {
    node.node_type == "interpolation" && gaps.get(1).is_some_and(|gap| gap.trim_start().starts_with('='))
}

fn gap_tokens(node: &SemanticNode, source: &str, language: &str) -> Option<Vec<Vec<String>>> {
    normalized_tokens(&own_gaps(node, source, &rust_line_offsets(source), language)?, node, language)
}

/// The tokens that a node owns, without those that a formatter adds or removes.
pub(crate) fn normalized_tokens(gaps: &[String], node: &SemanticNode, language: &str) -> Option<Vec<Vec<String>>> {
    // One text for a node with children is the whole of it, as it is typed: see `own_gaps`.
    if gaps.len() == 1 && !node.children.is_empty() {
        return Some(vec![vec![format!("typed:{}", gaps[0])]]);
    }
    let mut result = gaps
        .iter()
        .map(|gap| tokens(gap, language))
        .collect::<Option<Vec<_>>>()?;
    drop_insignificant_punctuation(&mut result, node, language);
    Some(result)
}

/// Punctuation that means nothing where it stands. The grammar's hash leaves it out as well, so
/// without this a node whose hash moved for another reason would report it as parser payload.
fn drop_insignificant_punctuation(gaps: &mut [Vec<String>], node: &SemanticNode, language: &str) {
    let kind = node.node_type.as_str();
    let python = language == "python";
    let script = matches!(language, "javascript" | "typescript" | "tsx");
    // Statement separators, where the language also takes a line break. The parts of a loop head
    // (`for (a;;b)`) and of a Go condition (`if x := f(); x`) are told apart by them.
    let has_head = ["for", "if", "switch"].iter().any(|head| kind.starts_with(head) || kind.contains("_switch"));
    if python || (matches!(language, "javascript" | "typescript" | "tsx" | "go" | "scala") && !has_head) {
        gaps.iter_mut().for_each(|gap| gap.retain(|t| t != "token:;"));
    }
    // Puppet separates the bodies of a resource with `;`, and allows one after the last.
    if language == "puppet" {
        if let Some(last) = gaps.last_mut().filter(|last| last.ends_with(&["token:;".to_owned(), "token:}".to_owned()])) {
            last.remove(last.len() - 2);
        }
    }
    // `interface A { a: X, b: Y }` separates its members by either sign or by a line break.
    if script && matches!(kind, "interface_body" | "object_type") {
        gaps.iter_mut().for_each(|gap| gap.retain(|t| t != "token:,"));
    }
    if python && optional_parentheses(kind) {
        gaps.iter_mut().for_each(|gap| gap.retain(|t| t != "token:(" && t != "token:)"));
    }
    // `type A = | B | C`
    if let Some(first) = gaps.first_mut() {
        let leading = ["token:|", "token:&"].contains(&first.first().map_or("", String::as_str));
        if leading && ["union", "intersection", "or_pattern", "match_pattern"].iter().any(|part| kind.contains(part)) {
            first.remove(0);
        }
    }
    // `a[1:]` and `a[1::]` both leave the step out.
    if python && kind == "slice" && gaps.iter().flatten().filter(|t| *t == "token::").count() == 2 {
        gaps.last_mut().filter(|last| last.last().is_some_and(|t| t == "token::")).map(Vec::pop);
    }
    let commas = gaps.iter().flatten().filter(|t| *t == "token:,").count();
    let Some(last) = gaps.last_mut() else { return };
    for at in (0..last.len()).rev().filter(|at| last[*at] == "token:,").collect::<Vec<_>>() {
        // It follows an item: a child, or one that the parser left in the text. A hole
        // (`[1,,]`) stays.
        let item = match at.checked_sub(1).map(|before| last[before].as_str()) {
            None => !node.children.is_empty(),
            Some(before) => !["token:,", "token:(", "token:[", "token:{", "token:<"].contains(&before),
        };
        let next = last.get(at + 1).map(|t| t.trim_start_matches("token:"));
        if item && trailing_comma_is_layout(kind, commas, next, language) {
            last.remove(at);
        }
    }
}

/// Whether a comma after the last item means nothing: `f(a, b,)` is `f(a, b)`. *commas* is how many
/// the node has, and *next* what follows this one, or `None` when the comma ends the node.
pub(crate) fn trailing_comma_is_layout(kind: &str, commas: usize, next: Option<&str>, language: &str) -> bool {
    let python = language == "python";
    // The only comma of a tuple makes it one: `(x,)`, and in Python also `x[1,]`.
    let makes_tuple = kind.contains("tuple")
        || kind == "token_tree"
        || (python && matches!(kind, "subscript" | "type_parameter" | "generic_type"));
    match next {
        _ if commas == 1 && makes_tuple => false,
        Some(next) => matches!(next, ")" | "]" | "}") || (next == ">" && !python),
        // `x = 1,` is a tuple too, without brackets to tell. Elsewhere the comma belongs to the
        // list around the node, as in the match arm `A => 1,`.
        None => !python || commas > 1 || kind.contains("parameters") || optional_parentheses(kind),
    }
}

/// Python statements whose parentheses only let them span lines: `from m import (a, b)`.
pub(crate) fn optional_parentheses(kind: &str) -> bool {
    matches!(kind, "import_from_statement" | "future_import_statement" | "with_statement" | "with_clause")
}

pub(crate) fn changed(
    old: &SemanticNode,
    new: &SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) -> bool {
    if operator_moved(old, new) {
        return true;
    }
    if !local_hash_delta(old, new) {
        return false;
    }
    if language == crate::parser_registry::TEMPLATE {
        // Every token is a node of its own, and what lies between two nodes is only spelling.
        return false;
    }
    if crate::sql_spelling::applies(language) {
        return crate::sql_spelling::own_token_edit(old, new, old_source, new_source).is_some();
    }
    let own = |node, source: &str| own_gaps(node, source, &rust_line_offsets(source), language);
    let (Some(old_gaps), Some(new_gaps)) = (own(old, old_source), own(new, new_source)) else {
        return false; // Invalid spans cannot supply source-owned evidence.
    };
    if !configured_language(language) {
        return !unparsed_text::same_gaps(&old_gaps, &new_gaps, language);
    }
    match (
        gap_tokens(old, old_source, language),
        gap_tokens(new, new_source, language),
    ) {
        (Some(a), Some(b)) => a != b,
        // Declining interpretation is not proof of equivalence. Retain the
        // validated raw own-source delta instead of silently losing the edit.
        _ => old_gaps != new_gaps,
    }
}

pub(crate) fn annotate(changes: &mut [ChangeDraft<'_>], old: &str, new: &str, language: &str) {
    for change in changes {
        let (Some(a), Some(b)) = (change.old_node, change.new_node) else {
            continue;
        };
        if change.change_type == "MODIFICATION" && a.label == b.label && crate::entity_anchors::async_differs(a, b) {
            let (verb, place) = if b.node_type.starts_with("async_") { ("Add", "to") } else { ("Remove", "from") };
            change.description = format!("{verb} 'async' {place} {}", crate::format_node_ref(b));
            continue;
        }
        if !changed(a, b, old, new, language) {
            continue;
        }
        let source = |node: &SemanticNode, text: &str| {
            rust_source_span_offsets(text, &node.position)
                .and_then(|(s, e)| text.get(s..e))
                .unwrap_or("")
                .to_owned()
        };
        change.text_diff = Some(format!("{} -> {}", source(a, old), source(b, new)));
        if let Some(edit) = crate::sql_spelling::applies(language)
            .then(|| crate::sql_spelling::own_token_edit(a, b, old, new))
            .flatten()
        {
            change.description = edit;
            continue;
        }
        let whole = [(a, old), (b, new)].map(|(node, text)| source(node, text));
        let own = |node, source: &str| own_gaps(node, source, &rust_line_offsets(source), language);
        let gaps = own(a, old).zip(own(b, new));
        let quoted = gaps
            .as_ref()
            .filter(|(old, new)| configured_language(language) || !unparsed_text::names_differ(old, new, language))
            .and_then(|_| own_token_edit(a, b, &whole, language));
        if let Some(edit) = quoted {
            change.description = edit;
        } else if let Some((old, new)) = gaps {
            change.description = crate::unparsed_text::describe_gaps(&old, &new, b, language);
        }
    }
}

/// Names an edit of nothing but the tokens between the children by the code around it, because
/// the token alone says little: "Change 'yield from a' to 'yield a'", and not "Remove 'from'".
fn own_token_edit(old: &SemanticNode, new: &SemanticNode, whole: &[String; 2], language: &str) -> Option<String> {
    const LONGEST: usize = 80;
    let same_children = old.children.iter().zip(&new.children).all(|(a, b)| a.structural_hash == b.structural_hash);
    if unparsed_text::covers_own_text(language) || !(same_children || operator_moved(old, new)) {
        return None;
    }
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut quoted = [one_line(&whole[0]), one_line(&whole[1])];
    if whole.iter().any(|text| text.trim().contains('\n')) || quoted.iter().any(|text| text.chars().count() > LONGEST) {
        // Of a longer node, the line on which they part.
        let (a, b) = whole[0].lines().zip(whole[1].lines()).find(|(a, b)| one_line(a) != one_line(b))?;
        quoted = [one_line(a), one_line(b)];
    }
    let fits = |text: &String| !text.is_empty() && text.chars().count() <= LONGEST;
    let [a, b] = quoted;
    (a != b && fits(&a) && fits(&b)).then(|| format!("Change '{a}' to '{b}'"))
}

/// A normalized projection is insufficient when a node's own hash changed while
/// its exported label and children did not. Sources may discharge that ambiguity
/// only when their own token streams compare equal, with literals kept intact.
pub(crate) fn trees_equivalent(
    old: &SemanticNode,
    new: &SemanticNode,
    sources: Option<(&str, &str, &str)>,
) -> bool {
    // Some parsers hash labels only, and these trees come as the parser made them. An equal hash
    // proves nothing until the text that no node holds is in it: `final int x` had that of `int x`.
    if let Some((a, b, language)) = sources.filter(|(_, _, language)| unparsed_text::hash_holds_labels_only(language)) {
        let (mut old, mut new) = (old.clone(), new.clone());
        unparsed_text::add_to_hashes(&mut old, a, language);
        unparsed_text::add_to_hashes(&mut new, b, language);
        return equivalent(&old, &new, sources, false);
    }
    equivalent(old, new, sources, false)
}

/// As [`trees_equivalent`], for trees that went through [`dropped_tokens::separate`]. Their equal
/// hashes cover the tokens without a name, which are not read again: a later pass may have given a
/// node the spelling and the place of its partner, and that place is not one in its own source.
pub(crate) fn separated_trees_equivalent(
    old: &SemanticNode,
    new: &SemanticNode,
    sources: Option<(&str, &str, &str)>,
) -> bool {
    equivalent(old, new, sources, true)
}

fn equivalent(
    old: &SemanticNode,
    new: &SemanticNode,
    sources: Option<(&str, &str, &str)>,
    separated: bool,
) -> bool {
    // Native routes already trust equal parser hashes (for example unordered
    // mapping representations). Preserve that existing proof independently of
    // exported child order; the source-less API still checks its projection.
    // They cover named nodes only, so the tokens between those must agree as well.
    if let Some(sources) = sources.filter(|_| old.structural_hash == new.structural_hash) {
        return dropped_tokens::same(old, new, sources, separated);
    }
    if whitespace_normalized_tree_hash(old) != whitespace_normalized_tree_hash(new) {
        return false;
    }
    if old.structural_hash == new.structural_hash {
        return true;
    }
    if sources.is_some_and(|(_, _, language)| crate::sql_spelling::applies(language)) {
        return false; // Its hashes already leave out spelling, so a difference is a real one.
    }
    if let Some((a, b, language)) = sources.filter(|(_, _, language)| !configured_language(language)) {
        // No token rules for this language: a hash that moved is explained only by a source
        // that is the same apart from its layout and comments.
        return unparsed_text::same_file(a, b, language)
            || unread_text_is_same(old, new, (a, b, language), separated);
    }
    fn explained(
        old: &SemanticNode,
        new: &SemanticNode,
        sources: Option<(&str, &str, &str)>,
        lines: &Option<dropped_tokens::Lines>,
    ) -> bool {
        if old.structural_hash == new.structural_hash {
            if let Some((sources, lines)) = sources.zip(lines.as_ref()) {
                return dropped_tokens::same_below(old, new, sources, lines);
            }
        } else {
            if let Some((a, b, language)) = sources {
                match (gap_tokens(old, a, language), gap_tokens(new, b, language)) {
                    (Some(a), Some(b)) if a == b => {}
                    _ => return false,
                }
            } else if old.label == new.label {
                return false;
            }
        }
        old.children
            .iter()
            .zip(&new.children)
            .all(|(a, b)| explained(a, b, sources, lines))
    }
    explained(old, new, sources, &sources.map(|sources| dropped_tokens::Lines::of(sources, separated)))
}

/// Whether every node whose hash moved has the same text of its own. Text that a child of an
/// equal hash covers only has to agree in the tokens that the hash leaves out.
fn unread_text_is_same(old: &SemanticNode, new: &SemanticNode, sources: (&str, &str, &str), separated: bool) -> bool {
    let offsets = (rust_line_offsets(sources.0), rust_line_offsets(sources.1));
    let lines = dropped_tokens::Lines::of(sources, separated);
    fn walk(
        old: &SemanticNode,
        new: &SemanticNode,
        sources: (&str, &str, &str),
        offsets: &(Vec<usize>, Vec<usize>),
        lines: &dropped_tokens::Lines,
    ) -> bool {
        let (a, b, language) = sources;
        let own = |node: &SemanticNode, source: &str, offsets: &[usize]| {
            let gaps = gaps_at(node, source, offsets, &[])?;
            Some(unparsed_text::with_unpaired_tags(same_spelling::unify(gaps, node, language), node, language))
        };
        (old.structural_hash == new.structural_hash && dropped_tokens::same_below(old, new, sources, lines))
            || (own(old, a, &offsets.0)
                .zip(own(new, b, &offsets.1))
                .is_some_and(|(a, b)| unparsed_text::same_gaps(&a, &b, language))
                && old.children.len() == new.children.len()
                && old.children.iter().zip(&new.children).all(|(a, b)| walk(a, b, sources, offsets, lines)))
    }
    walk(old, new, sources, &offsets, &lines)
}

/// Proof from the sources that two subtrees with different hashes differ only in layout or
/// comments: parser hashes cover comments, so one inside a loop changes the loop's hash (#401).
/// Without token rules for the language, the text that each node owns itself has to be the same.
pub(crate) fn only_trivia_differs(
    old: &SemanticNode,
    new: &SemanticNode,
    sources: Option<(&str, &str, &str)>,
) -> bool {
    let Some((_, _, language)) = sources else { return false };
    if configured_language(language) {
        return separated_trees_equivalent(old, new, sources);
    }
    !crate::sql_spelling::applies(language)
        && whitespace_normalized_tree_hash(old) == whitespace_normalized_tree_hash(new)
        && sources.is_some_and(|sources| unread_text_is_same(old, new, sources, true))
}

/// A small lexical comparison, not a new language parser. Strings and escaped
/// comment markers stay intact; only the grammar's comments and layout disappear.
/// Unsupported multiline/backtick literals decline proof rather than guess.
pub(crate) fn configured_language(language: &str) -> bool {
    matches!(
        language,
        "make"
            | "makefile"
            | "proto"
            | "puppet"
            | "toml"
            | "python"
            | "javascript"
            | "typescript"
            | "tsx"
            | "csharp"
            | "c"
            | "cpp"
            | "go"
            | "java"
            | "rust"
            | "dart"
            | "kotlin"
            | "scala"
    )
}

pub(crate) fn tokens(source: &str, language: &str) -> Option<Vec<String>> {
    use crate::operator_tokens::{comment_styles, CommentStyle};
    // Equivalence needs a known lexical dialect. Other grammars still retain
    // their hash evidence, but this comparison must not guess at their comments.
    if !configured_language(language) {
        return None;
    }
    let mut result = Vec::new();
    let mut i = 0;
    let make = matches!(language, "make" | "makefile");
    // Make quotes are ordinary value bytes, and # still starts a comment in
    // them. Nested variable/function expansion has separate comment rules.
    if make && (source.contains("$(") || source.contains("${")) {
        return None;
    }
    let mut make_value = false;
    let mut value_started = false;
    while i < source.len() {
        let rest = &source[i..];
        let ch = rest.chars().next()?;
        if rest.starts_with("R\"") || rest.starts_with("r\"") || rest.starts_with("r#") {
            return None;
        }
        if (language == "python"
            && [
                "r'", "R'", "b'", "B'", "f'", "F'", "b\"", "B\"", "f\"", "F\"",
            ]
            .iter()
            .any(|p| rest.starts_with(p)))
            || (language == "csharp"
                && ["@\"", "$\"", "$@\"", "@$\""]
                    .iter()
                    .any(|p| rest.starts_with(p)))
        {
            return None;
        }
        // A line continued with a backslash is one line.
        if language == "python" {
            if let Some(len) = ["\\\n", "\\\r\n"].iter().find(|c| rest.starts_with(**c)).map(|c| c.len()) {
                i += len;
                continue;
            }
        }
        if ch.is_whitespace() {
            let len = rest
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum::<usize>();
            let whitespace = &rest[..len];
            if make && make_value && value_started {
                result.push(format!("layout:{whitespace}"));
            }
            if whitespace.contains('\n') {
                make_value = false;
                value_started = false;
            }
            i += len;
            continue;
        }
        let mut comment = None;
        for style in comment_styles(language) {
            comment = match style {
                CommentStyle::Hash if rest.starts_with('#') => {
                    Some(rest.find('\n').unwrap_or(rest.len()))
                }
                CommentStyle::DashDash if rest.starts_with("--") => {
                    Some(rest.find('\n').unwrap_or(rest.len()))
                }
                CommentStyle::Slash if rest.starts_with("//") => {
                    Some(rest.find('\n').unwrap_or(rest.len()))
                }
                CommentStyle::Slash if rest.starts_with("/*") => {
                    // The `*` of the opening is not the one of the end: `/*/` is still open.
                    let end = rest[2..].find("*/")? + 4;
                    if rest[2..end - 2].contains("/*") {
                        return None;
                    }
                    Some(end)
                }
                _ => None,
            };
            if comment.is_some() {
                break;
            }
        }
        if let Some(len) = comment {
            i += len;
            continue;
        }
        if ch == '/' && matches!(language, "javascript" | "typescript" | "tsx" | "puppet") {
            return None; // Distinguishing a regex literal from division needs the grammar.
        }
        if ch == '`' || rest.starts_with("\"\"\"") || rest.starts_with("'''") {
            return None;
        }
        let start = i;
        if !make && matches!(ch, '\'' | '"') {
            i += 1;
            let mut closed = false;
            while i < source.len() {
                let c = source[i..].chars().next()?;
                i += c.len_utf8();
                if c == '\\' && !(language == "toml" && ch == '\'') {
                    i += source[i..].chars().next()?.len_utf8();
                } else if c == ch {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return None;
            }
        } else if ch == '\\' {
            i += 1;
            i += source[i..].chars().next()?.len_utf8();
        } else if ch.is_alphanumeric() || ch == '_' {
            i += rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .map(char::len_utf8)
                .sum::<usize>();
            if !make && source[i..].starts_with(['\'', '"']) {
                return None; // A prefixed string needs its grammar's complete decoder.
            }
        } else {
            i += ch.len_utf8();
        }
        let raw = &source[start..i];
        let quoted = !make && raw.starts_with(['\'', '"']);
        let token = if quoted {
            literal_token(raw, language)?
        } else {
            rust_literal_invariance_language(language)
                .then(|| canonical_integer_literal_for_invariance(raw))
                .flatten()
                .map(|value| format!("integer:{value}"))
                .unwrap_or_else(|| format!("token:{raw}"))
        };
        result.push(token);
        if make && raw == "=" {
            make_value = true;
            value_started = false;
        } else if make_value {
            value_started = true;
        }
    }
    Some(result)
}

fn literal_token(raw: &str, language: &str) -> Option<String> {
    let quote = raw.chars().next()?;
    let inner = raw.get(1..raw.len().checked_sub(1)?)?;
    // Only escape-free plain literals are a lexical equivalence proof here.
    // Keep other fully lexed strings atomic and exact: declining interpretation
    // must not turn differing opaque payload into "no source delta".
    if inner.contains('\\') || (language == "puppet" && quote == '"' && inner.contains('$')) {
        return Some(format!("raw_literal:{raw}"));
    }
    // These profiles explicitly allow either quote spelling for plain strings.
    // In C-family languages a character and a string remain distinct tokens.
    let kind = if matches!(
        language,
        "proto" | "toml" | "puppet" | "python" | "javascript" | "typescript" | "tsx"
    ) {
        "string".to_owned()
    } else {
        format!("literal:{quote}")
    };
    Some(format!("{kind}:{inner}"))
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "opaque_payload_punctuation_source_tests.rs"]
mod opaque_payload_punctuation_source_tests;
