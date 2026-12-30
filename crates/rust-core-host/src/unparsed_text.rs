//! Compares source text without a grammar: layout and comments aside, is it the same?
//!
//! This is for text that a parser hashes but does not export as a node, in languages for which
//! `opaque_payload` has no token rules. A wrong "same" hides an edit, so whatever is not surely
//! layout or a comment counts as text.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::opaque_payload::{gaps_at, span_at};
use crate::{synthetic_structural_hash, SemanticNode};

/// Comment markers: up to the end of the line, and from an opening to a closing one.
type Comments = (&'static [&'static str], &'static [(&'static str, &'static str)]);

fn comments(language: &str) -> Comments {
    const C_BLOCK: (&str, &str) = ("/*", "*/");
    const XML: (&str, &str) = ("<!--", "-->");
    match language {
        "bash" | "perl" | "r" | "elixir" | "gitignore" | "graphql"
        | "dockerfile" | "po" | "python" | "databricks" | "toml" | "make" => (&["#"], &[]),
        "ruby" => (&["#"], &[("=begin", "=end")]),
        "cmake" => (&["#"], &[("#[[", "]]")]),
        "powershell" => (&["#"], &[("<#", "#>")]),
        "puppet" => (&["#"], &[C_BLOCK]),
        "plsql" | "tsql" | "sql" | "dbt-sql" => (&["--"], &[C_BLOCK]),
        "squirrel" => (&["//", "#"], &[C_BLOCK]),
        "terraform" | "hcl" | "mfl" | "php" => (&["#", "//"], &[C_BLOCK]),
        "lua" => (&["--"], &[("--[[", "]]")]),
        "haskell" => (&["--"], &[("{-", "-}")]),
        "ocaml" => (&[], &[("(*", "*)")]),
        "delphi" => (&["//"], &[("(*", "*)"), ("{", "}")]),
        "latex" | "postscript" => (&["%"], &[]),
        "clojure" => (&[";"], &[]),
        "asm" | "ini" => (&[";", "#"], &[]),
        "wat" | "wast" => (&[";;"], &[("(;", ";)")]),
        "vbnet" => (&["'"], &[]),
        "freebasic" => (&["'"], &[("/'", "'/")]),
        "abap" => (&["\"", "*"], &[]),
        "dax" | "m" => (&["//", "--"], &[C_BLOCK]),
        "html" | "xml" => (&[], &[XML]),
        // A closing tag repeats the name of its element, which is a node.
        "vue" | "svelte" | "astro" => (&["//"], &[C_BLOCK, XML, ("</", ">")]),
        "css" => (&[], &[C_BLOCK]),
        "generic" => (&[], &[]),
        "markdown" | "mdx" => (&[], &[XML]),
        _ => (&["//"], &[C_BLOCK]),
    }
}

fn has_tags(language: &str) -> bool {
    matches!(language, "vue" | "svelte" | "astro")
}

/// A closing tag is not text of the node around it when an element has its name. One that closes
/// nothing (`<p>a</q>`) is, and a space after its `<` keeps it from being passed over.
pub(crate) fn with_unpaired_tags(gaps: Vec<String>, node: &SemanticNode, language: &str) -> Vec<String> {
    fn names<'a>(node: &'a SemanticNode, out: &mut HashSet<&'a str>) {
        out.insert(node.label.as_str());
        node.children.iter().for_each(|child| names(child, out));
    }
    if !has_tags(language) || !gaps.iter().any(|gap| gap.contains("</")) {
        return gaps;
    }
    let mut known = HashSet::new();
    names(node, &mut known);
    let mark = |gap: String| {
        let mut parts = gap.split("</");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let name = part.split(|c: char| c == '>' || c.is_whitespace()).next();
            let paired = name.is_some_and(|name| known.contains(name));
            out.push_str(if paired { "</" } else { "< /" });
            out.push_str(part);
        }
        out
    };
    gaps.into_iter().map(mark).collect()
}

/// Documents and data, whose parsers put every value in a node. What is left in their hashes is
/// spelling: the quotes of a scalar, the digits of a number.
fn nodes_hold_every_value(language: &str) -> bool {
    matches!(language, "mdx" | "yaml" | "json" | "adf" | "databricks-workflow")
}

/// Whether the parser leaves text in neither a node nor a hash. The Markdown parser names a table
/// row or an HTML block by its kind alone, and hashes nothing of the block.
pub(crate) fn hash_leaves_out_text(language: &str) -> bool {
    language == "markdown"
}

/// Markdown without what is only its spelling: the marker of a list item, the number of an item,
/// the pipes at the ends of a table row, the width of its columns, the length of a rule, the `#`s
/// that close a heading, comments and where a line breaks. Text that is spelling elsewhere but not here only makes two texts
/// differ.
fn prose(source: &str) -> String {
    let mut text = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((before, comment)) = rest.split_once("<!--") {
        text.push_str(before);
        let Some((_, after)) = comment.split_once("-->") else {
            text.push_str("<!--");
            text.push_str(comment);
            rest = "";
            break;
        };
        rest = after;
    }
    text.push_str(rest);
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut line = line.trim();
        while let Some(quoted) = line.strip_prefix('>') {
            line = quoted.trim_start();
        }
        // A line across the page: `***`, `_ _ _`, `-----`
        let rule: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
        if rule.len() >= 3 && matches!(rule[0], '-' | '*' | '_') && rule.iter().all(|c| *c == rule[0]) {
            out.push("-".to_owned());
            continue;
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let numbered = (1..=9).contains(&digits) && line[digits..].starts_with(['.', ')']);
        let marker = if numbered { digits + 1 } else { usize::from(line.starts_with(['-', '*', '+'])) };
        if marker > 0 && line[marker..].chars().next().is_none_or(char::is_whitespace) {
            out.push(if numbered { "1." } else { "-" }.to_owned());
            line = line[marker..].trim_start();
        }
        // `[X]` is `[x]`.
        if let Some(task) = line.strip_prefix("[X]") {
            out.push("[x]".to_owned());
            line = task;
        }
        // The `#`s that may close a heading: `# A #` is `# A`.
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&level) {
            let open = line.trim_end_matches('#');
            if open.ends_with([' ', '\t']) {
                line = open.trim_end();
            }
        }
        let is_row = line.contains('|');
        let row = line.strip_prefix('|').unwrap_or(line);
        let row = if row.ends_with("\\|") { row } else { row.strip_suffix('|').unwrap_or(row) };
        for (at, cell) in row.split('|').enumerate() {
            if at > 0 {
                out.push("|".to_owned());
            }
            let cell = cell.trim();
            let ruled = cell.trim_matches(':');
            // A rule, or the row below the header of a table: `:---:`
            if !ruled.is_empty() && (ruled.bytes().all(|b| b == b'-') || (!is_row && ruled.bytes().all(|b| b == b'='))) {
                out.push(format!("{}{}{}", &cell[..cell.len() - cell.trim_start_matches(':').len()], &ruled[..1],
                    &cell[cell.trim_end_matches(':').len()..]));
            } else {
                out.extend(cell.split_whitespace().map(str::to_owned));
            }
        }
        if is_row {
            out.push("\n".to_owned());
        }
    }
    out.join(" ")
}

/// Languages whose parsers hash the labels of their nodes and nothing else, so an equal hash does
/// not say that the text is the same.
pub(crate) fn hash_holds_labels_only(language: &str) -> bool {
    matches!(
        language,
        "asm" | "assemblyscript" | "clojure" | "dart" | "delphi" | "dockerfile" | "elixir"
            | "freebasic" | "graphql" | "groovy" | "kotlin" | "lua" | "odin" | "plsql"
            | "powershell" | "r" | "scss" | "squirrel" | "swift" | "vbnet" | "wast" | "wat"
    )
}

/// Whether the hashes of these languages say everything about the text that no node holds: it is
/// only spelling, or [`add_to_hashes`] has added it.
pub(crate) fn covers_own_text(language: &str) -> bool {
    nodes_hold_every_value(language) || hash_holds_labels_only(language) || language == "markdown"
}

/// A DAX expression is one leaf whose label is its text, layout and comments
/// included. A leaf of the new tree that differs from one of the old tree only in those takes its
/// label, so that layout is not a change and a real edit is still quoted as it was typed.
pub(crate) fn ignore_expression_layout(old: &mut SemanticNode, new: &mut SemanticNode, language: &str) {
    type Known = HashMap<(String, String), (String, String)>;
    /// The words, and every `[name]` as it is typed: spaces in a name are part of it.
    fn key(node: &SemanticNode, language: &str) -> (String, String) {
        // A name may hold what is a comment or a string elsewhere: `[Sales // Target]`.
        let unclear = |name: &str| name.contains(['\'', '"']) || ["//", "--", "/*"].iter().any(|mark| name.contains(mark));
        if node.label.contains("]]") || node.label.split('[').skip(1).any(|rest| unclear(rest.split(']').next().unwrap_or(rest))) {
            return (node.node_type.clone(), node.label.clone());
        }
        let names = node.label.split('[').skip(1).map(|rest| rest.split(']').next().unwrap_or(rest));
        let parts: Vec<&str> = words(&node.label, language).into_iter().chain(names).collect();
        (node.node_type.clone(), parts.join("\u{1f}"))
    }
    fn leaves(node: &SemanticNode, language: &str, out: &mut Known) {
        if node.children.is_empty() {
            out.entry(key(node, language))
                .or_insert_with(|| (node.label.clone(), node.structural_hash.clone()));
        }
        node.children.iter().for_each(|child| leaves(child, language, out));
    }
    fn adopt(node: &mut SemanticNode, language: &str, known: &Known) -> bool {
        if node.children.is_empty() {
            let Some((label, hash)) = known.get(&key(node, language)) else { return false };
            let changed = node.label != *label;
            node.label.clone_from(label);
            node.structural_hash.clone_from(hash);
            return changed;
        }
        node.children.iter_mut().fold(false, |any, child| adopt(child, language, known) || any)
    }
    /// The parser hashes only labels, so this loses nothing.
    fn rehash(node: &mut SemanticNode) {
        if !node.children.is_empty() {
            node.children.iter_mut().for_each(rehash);
            node.structural_hash = crate::synthetic_structural_hash(&node.node_type, &node.label, &node.children);
        }
    }
    if language != "dax" {
        return;
    }
    let mut known = Known::new();
    leaves(old, language, &mut known);
    if adopt(new, language, &known) {
        rehash(old);
        rehash(new);
    }
}

/// Adds to each hash the text that its node owns itself, in those languages.
pub(crate) fn add_to_hashes(tree: &mut SemanticNode, source: &str, language: &str) {
    type Span = (usize, usize);
    /// `own` is false when the text of the node belongs to another one. `taken` is the part of
    /// it that does.
    fn add(node: &mut SemanticNode, file: (&str, &[usize], &str), own: bool, taken: &[Span], told: Span) {
        let (source, lines, language) = file;
        let span = span_at(node, source, lines);
        let lies_in = |(start, end): Span, outer: Span| outer.0 <= start && end <= outer.1 && start < end;
        let is_told = span.is_some_and(|span| lies_in(span, told));
        // The part of the source that the label quotes. An edit there changes the label, so a
        // child that lies in it has nothing to add: `python:3.12` and its tag.
        let quoted = span.filter(|_| !is_told).and_then(|(start, end)| {
            let at = start + source.get(start..end)?.find(node.label.as_str())?;
            Some((at, at + node.label.len()))
        });
        let quoted = quoted.unwrap_or(told);
        // Text belongs to the innermost node over it. Some parsers list a nested rule and what is
        // in it side by side, or give several children the span of the whole line.
        let spans: Vec<_> = node.children.iter().map(|child| span_at(child, source, lines)).collect();
        let (mut outer, mut covered) = ((0, 0), 0);
        for (at, child) in node.children.iter_mut().enumerate() {
            let Some(span) = spans[at] else {
                add(child, file, false, &[], quoted);
                continue;
            };
            let later = spans[at + 1..].iter().map_while(|next| next.filter(|next| next.0 < span.1));
            let inside: Vec<Span> = later.filter(|next| *next != span && lies_in(*next, span)).collect();
            let own = span.0 >= covered || (span != outer && lies_in(span, outer));
            add(child, file, own, &inside, quoted);
            if span.1 > covered {
                (outer, covered) = (span, span.1);
            }
        }
        // Without a span of its own, the hash of the parser is the only evidence.
        let own = (own && !is_told).then(|| gaps_at(node, source, lines, taken));
        let own = own.flatten().unwrap_or_default();
        let own = if taken.is_empty() { crate::same_spelling::unify(own, node, language) } else { own };
        let own: Vec<String> = own.iter().map(|gap| text(gap, language)).collect();
        let own = format!("{}{own:?}", node.structural_hash);
        node.structural_hash = synthetic_structural_hash(&node.node_type, &own, &node.children);
    }
    // A parser that gives a file no node at all has not read it, whatever its hash says. Several
    // answer a file that their grammar cannot read, such as an nginx `.conf` in the INI parser,
    // with one empty node that is always the same, so all of the file is text of that node.
    let unread = tree.children.is_empty() && !nodes_hold_every_value(language);
    if hash_holds_labels_only(language) || unread {
        let lines = crate::rust_line_offsets(source);
        let holds_nothing = span_at(tree, source, &lines)
            .is_none_or(|(start, end)| source[start..end].trim().is_empty());
        if unread && holds_nothing && !source.trim().is_empty() {
            let last = lines.len().saturating_sub(1);
            let at = &mut tree.position;
            (at.start_line, at.start_col) = (0, 0);
            (at.end_line, at.end_col) = (last as u32, (source.len() - lines[last]) as u32);
        }
        add(tree, (source, &lines, language), true, &[], (0, 0));
    }
}

/// The words of the text, without its layout and comments. A string that closes on its line is
/// one word, and so is a character that is not part of a name.
pub(crate) fn words<'a>(source: &'a str, language: &str) -> Vec<&'a str> {
    split(source, language, |word| is_optional(word, language))
}

/// The text without its comments, and with one space for each run of white space.
pub(crate) fn without_comments(source: &str, language: &str) -> String {
    split(source, language, |_| false).join(" ")
}

/// The words that differ between two files, with the place of the first one in each. `None` when
/// only their layout, their comments or optional signs do.
pub(crate) fn edited_words(old: &str, new: &str, language: &str) -> Option<(Vec<String>, Vec<String>, usize, usize)> {
    let (a, b) = (words(old, language), words(new, language));
    let (head, tail) = common_ends(&a, &b);
    let (gone, come) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if gone.is_empty() && come.is_empty() {
        return None;
    }
    // Each word is a part of its source.
    let place = |source: &str, words: &[&str]| {
        words.get(head).or(words.last()).map_or(0, |word| word.as_ptr() as usize - source.as_ptr() as usize)
    };
    let owned = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    Some((owned(gone), owned(come), place(old, &a), place(new, &b)))
}

/// Whether two texts agree in their commas, apart from one after a last item. [`words`] passes over
/// all of them, but `list(, $a)` is not `list($a)`, and `|a; b|` is not `|a, b|`.
fn same_commas(old: &[String], new: &[String], language: &str) -> bool {
    // Per comma, the text it is in and whether nothing stands before it.
    let commas = |gaps: &[String]| -> Vec<(usize, bool)> {
        let mut found = Vec::new();
        for (at, gap) in gaps.iter().enumerate() {
            let words = split(gap, language, |word| word == ";");
            for (i, _) in words.iter().enumerate().filter(|(_, word)| **word == ",") {
                let ends = match words.get(i + 1) {
                    Some(next) => matches!(*next, ")" | "]" | "}" | ">"),
                    None => at + 1 == gaps.len(),
                };
                let hole = i.checked_sub(1).is_some_and(|before| matches!(words[before], "," | "(" | "[" | "{"));
                if !ends || hole {
                    found.push((at, hole));
                }
            }
        }
        found
    };
    commas(old) == commas(new)
}

pub(crate) fn split<'a>(source: &'a str, language: &str, is_optional: impl Fn(&str) -> bool) -> Vec<&'a str> {
    let (line, block) = comments(language);
    let mut out = Vec::new();
    let mut rest = source;
    // A marker inside a word is text: `a#b` in a shell, the `//` of a URL.
    let mut after_text = false;
    while let Some(first) = rest.chars().next() {
        let comment = (!after_text)
            .then(|| {
                block
                    .iter()
                    .filter_map(|(open, close)| {
                        let body = rest.strip_prefix(open)?;
                        Some(rest.len() - body.len() + body.find(close)? + close.len())
                    })
                    .chain(line.iter().filter(|open| rest.starts_with(**open)).map(|_| {
                        rest.find('\n').unwrap_or(rest.len())
                    }))
                    .next()
            })
            .flatten();
        // A `\` at the end of a line of a Dockerfile only continues it.
        let continued = (first == '\\' && language == "dockerfile")
            .then(|| rest[1..].find('\n').filter(|end| rest[1..1 + end].trim().is_empty()).map(|end| end + 1))
            .flatten();
        let len = if let Some(len) = comment.or(continued) {
            rest = &rest[len..];
            after_text = after_text && comment.is_some();
            continue;
        } else if matches!(first, '"' | '\'' | '`') {
            string_length(rest, first).unwrap_or(1)
        } else {
            let name = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_');
            name.map(char::len_utf8).sum::<usize>().max(first.len_utf8())
        };
        if first.is_whitespace() || is_optional(&rest[..len]) {
            after_text = false;
        } else {
            out.push(&rest[..len]);
            after_text = !matches!(first, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '>' | '"' | '\'' | '`');
        }
        rest = &rest[len..];
    }
    if language == "ruby" {
        // `:a => 1` is `a: 1`.
        let mut at = 0;
        while at + 4 <= out.len() {
            if let [colon @ ":", name, "=", ">"] = out[at..at + 4] {
                out.splice(at..at + 4, [name, colon]);
            }
            at += 1;
        }
    }
    out
}

/// The text on one line, without its comments, spaced as a formatter would: `[a, b(c)]`.
pub(crate) fn on_one_line(source: &str, language: &str) -> String {
    let words = split(source, language, |_| false);
    let start = |word: &str| word.as_ptr() as usize - source.as_ptr() as usize;
    let mut out = String::new();
    for (at, word) in words.iter().enumerate() {
        let next = words.get(at + 1);
        if *word == "," && next.is_some_and(|next| matches!(*next, ")" | "]" | "}")) {
            continue;
        }
        let touches = at.checked_sub(1).is_none_or(|before| start(words[before]) + words[before].len() == start(word));
        let in_bracket = out.ends_with(['(', '[', '{']) || matches!(*word, ")" | "]" | "}" | "," | ";");
        if !in_bracket && (!touches || out.ends_with(',')) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Words that a program means the same without, when no node changes with them: the comma after
/// a last item, the semicolon after a statement.
fn is_optional(word: &str, language: &str) -> bool {
    match word {
        // Between two arguments: `1, -2` is not `1 -2`. A list separator is `;` in some locales.
        "," | ";" if matches!(language, "dax" | "m") => false,
        // Here they are text, or end a statement: `listen 80;` in an nginx `.conf`, `run;` in SAS.
        "," | ";" if matches!(language, "ini" | "dockerfile" | "sas" | "latex" | "asciidoc" | "po" | "gitignore" | "generic") => false,
        ";" => true,
        // `a[1, ]` is a row in R, and `a[1]` is an element.
        "," => language != "r",
        "=" => language == "dockerfile", // `ENV A b` and `ENV A=b`
        // `f a` and `f(a)`; `require a v1` and `require ( a v1 )`
        "(" | ")" => matches!(language, "elixir" | "gomod"),
        "query" => language == "graphql", // `{ a }` and `query { a }`
        _ => false,
    }
}

fn string_length(rest: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if c == quote => return Some(at + c.len_utf8()),
            _ => {}
        }
    }
    None
}

/// The words, joined: a space between two that touch elsewhere is layout too. Two names cannot
/// touch.
fn text(source: &str, language: &str) -> String {
    let words = words(source, language);
    let spelled = |(at, word): (usize, &&str)| {
        // The name of a command, and nothing else in CMake: `Message(A)` is `message(A)`.
        if language == "cmake" && words.get(at + 1) == Some(&"(") {
            return word.to_lowercase();
        }
        one_spelling(word, language).into_owned()
    };
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    for spelled in words.iter().enumerate().map(spelled) {
        // `ARG A` is not `ARGA`.
        if out.ends_with(is_name) && spelled.starts_with(is_name) {
            out.push(' ');
        }
        out.push_str(&spelled);
    }
    out
}

pub(crate) fn same(old: &str, new: &str, language: &str) -> bool {
    if old == new || nodes_hold_every_value(language) {
        return true;
    }
    if language == "markdown" {
        return prose(old) == prose(new);
    }
    text(old, language) == text(new, language)
}

/// As `same`, for a whole file, in which no closing tag is passed over.
pub(crate) fn same_file(old: &str, new: &str, language: &str) -> bool {
    let mark = |text: &str| if has_tags(language) { text.replace("</", "< /") } else { text.to_owned() };
    same_gaps(&[mark(old)], &[mark(new)], language)
}

pub(crate) fn same_gaps(old: &[String], new: &[String], language: &str) -> bool {
    old == new
        || old.len() == new.len()
            && old.iter().zip(new).all(|(old, new)| same(old, new, language))
            && (covers_own_text(language) || same_commas(old, new, language))
}

/// Gives a word one spelling where the language does not tell two apart: `'a'` and `"a"` in the
/// scripts of a web component, `End Sub` and `END SUB` in Visual Basic, `from` and `FROM`.
fn one_spelling<'a>(word: &'a str, language: &str) -> Cow<'a, str> {
    let quoted = word.starts_with(['"', '\'']) && word.len() > 1;
    match language {
        "vue" | "svelte" | "astro" => {
            let inner = word.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''));
            match inner {
                Some(inner) if !inner.contains(['"', '\\']) => format!("\"{inner}\"").into(),
                _ => word.into(),
            }
        }
        "vbnet" | "freebasic" | "delphi" | "plsql" | "powershell" if !quoted => {
            word.to_lowercase().into()
        }
        "dockerfile" if DOCKER_WORDS.iter().any(|known| known.eq_ignore_ascii_case(word)) => {
            word.to_uppercase().into()
        }
        _ => word.into(),
    }
}

const DOCKER_WORDS: &[&str] = &[
    "ADD", "ARG", "AS", "CMD", "COPY", "ENTRYPOINT", "ENV", "EXPOSE", "FROM", "HEALTHCHECK",
    "LABEL", "MAINTAINER", "NONE", "ONBUILD", "RUN", "SHELL", "STOPSIGNAL", "USER", "VOLUME",
    "WORKDIR",
];

/// Whether a name, a number or a string changed, which says what the edit is by itself, or only
/// punctuation, which does not.
pub(crate) fn names_differ(old: &[String], new: &[String], language: &str) -> bool {
    let names = |gaps: &[String]| {
        let words = gaps.iter().flat_map(|gap| words(gap, language));
        words.filter(|word| word.contains(char::is_alphanumeric)).map(str::to_owned).collect::<Vec<_>>()
    };
    names(old) != names(new)
}

/// What an edit of the text that *node* owns says: "Change 'a' to 'b' in type('c')".
pub(crate) fn describe_gaps(
    old: &[String],
    new: &[String],
    node: &SemanticNode,
    language: &str,
) -> String {
    let words = |gaps: &[String]| {
        let words = gaps.iter().flat_map(|gap| words(gap, language));
        words.map(str::to_owned).collect::<Vec<_>>()
    };
    describe_edit(&words(old), &words(new), node)
}

/// As `describe_gaps`, for text that is already split into words.
pub(crate) fn describe_edit(old: &[String], new: &[String], node: &SemanticNode) -> String {
    let (head, tail) = common_ends(old, new);
    let (gone, added) = (
        old[head..old.len() - tail].join(" "),
        new[head..new.len() - tail].join(" "),
    );
    let (gone, added) = around_difference(&gone, &added);
    let place = if node.label.is_empty() || node.label == node.node_type {
        node.node_type.clone()
    } else {
        format!("{}('{}')", node.node_type, cut(&node.label, 0, LONGEST))
    };
    match (gone.is_empty(), added.is_empty()) {
        (true, true) => format!("Change the white space in {place}"),
        (false, true) => format!("Remove '{gone}' from {place}"),
        (true, false) => format!("Add '{added}' to {place}"),
        _ => format!("Change '{gone}' to '{added}' in {place}"),
    }
}

/// The most characters of the source that a description quotes in one place.
const LONGEST: usize = 60;

/// How many items at the start and at the end are the same.
fn common_ends<T: PartialEq>(old: &[T], new: &[T]) -> (usize, usize) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let rest = old[head..].iter().rev().zip(new[head..].iter().rev());
    (head, rest.take_while(|(a, b)| a == b).count())
}

/// Both texts, cut to the part where they differ when one is too long to quote.
fn around_difference(old: &str, new: &str) -> (String, String) {
    let chars = |text: &str| text.chars().collect::<Vec<_>>();
    let (a, b) = (chars(old), chars(new));
    if a.len().max(b.len()) <= LONGEST {
        return (old.to_owned(), new.to_owned());
    }
    let from = common_ends(&a, &b).0.saturating_sub(LONGEST / 3);
    (cut(old, from, LONGEST), cut(new, from, LONGEST))
}

fn cut(text: &str, from: usize, longest: usize) -> String {
    let count = text.chars().count();
    let part: String = text.chars().skip(from).take(longest).collect();
    let start = if from > 0 && count > 0 { "…" } else { "" };
    let end = if from + longest < count { "…" } else { "" };
    format!("{start}{part}{end}")
}

#[cfg(test)]
mod tests {
    use super::{around_difference, same};

    #[test]
    fn a_long_text_is_cut_to_its_difference() {
        assert_eq!(around_difference("a b", "a c"), ("a b".into(), "a c".into()));
        let long = "x".repeat(200);
        let (old, new) = around_difference(&format!("{long}1{long}"), &format!("{long}2{long}"));
        let x = |n| "x".repeat(n);
        assert_eq!(old, format!("…{}1{}…", x(20), x(39)));
        assert_eq!(new, format!("…{}2{}…", x(20), x(39)));
    }

    #[test]
    fn layout_and_comments_are_not_text() {
        for (language, old, new) in [
            ("ruby", "a = 1 # x\n", "a=1\n"),
            ("cmake", "a(b) #[[ x\n]] c", "a(b)  c"),
            ("cmake", "Message ( A )", "message(A)"),
            ("lua", "--[[ a\nb ]] f()", "f() -- c"),
            ("plsql", "a; -- x", "a;"),
            ("mfl", "a { /* b */ c }", "a {\n  c // d\n}"),
            ("html", "<p><!-- a --></p>", "<p></p>"),
            ("vbnet", "x = 1 ' y", "x = 1"),
            ("vbnet", "End Sub", "END SUB"),
            ("dockerfile", "from a as b", "FROM a AS b"),
            ("kotlin", "a = 1", "a = 1;"),
            ("lua", "{1, 2}", "{1, 2,}"),
            ("ruby", "{ :a => 1, :b => 2 }", "{ a: 1, b: 2 }"),
            ("graphql", "{ a }", "query { a }"),
            ("astro", "a = 'b'", "a = \"b\""),
            ("markdown", "* ", "- "),
            ("markdown", "| a | b |\n|---|:-:|\n| c | |\n", "a|b\n-|:---:\n|  c  ||\n"),
            ("markdown", "1. a\n2. b", "1. a\n1. b"),
            ("markdown", "- [X] a\n  b", "* [x] a b"),
            ("markdown", "<p>a</p><!-- b -->", "<p>a</p>"),
            ("markdown", "A\n===", "A\n="),
            ("markdown", "a\n\n***\n", "a\n\n*****\n"),
            ("markdown", "a\n\n* * *\n", "a\n\n___\n"),
            ("markdown", "## A ##\n#", "## A\n# #"),
        ] {
            assert!(same(old, new, language), "{language}: {old}");
        }
    }

    #[test]
    fn everything_else_is() {
        for (language, old, new) in [
            ("perl", "$a + $b", "$x + $b"),
            ("ruby", "a = \"x # y\"", "a = \"x # z\""),
            ("mfl", "entity \"A\" {", "dimension \"A\" {"),
            ("vbnet", "x = \"A\"", "x = \"a\""),
            ("dockerfile", "COPY --chown=A", "COPY --chown=a"),
            ("r", "a[1, ]", "a[1]"),
            ("ruby", "{ :a => 1 }", "{ b: 1 }"),
            ("ruby", "{ a => 1 }", "{ a: 1 }"),
            ("graphql", "query A", "mutation A"),
            ("bash", "echo a#b", "echo a#c"),
            ("groovy", "u = http://a.b/c", "u = http://a.b/d"),
            ("groovy", "\"a b\"", "\"ab\""),
            ("html", "don't <b>x</b>", "don't <b>y</b>"),
            ("ini", "a // b", "a // c"),
            ("cmake", "message(A)", "message(a)"),
            ("cmake", "if(NOT A)", "if(not A)"),
            ("markdown", "| a | b |", "| a | c |"),
            ("markdown", "| a | b |\n| c | d |", "| c | d |\n| a | b |"),
            ("markdown", "| a \\| b |", "| a | b |"),
            ("markdown", "|---|", "|--:|"),
            ("markdown", "- [ ] a", "- [x] a"),
            ("markdown", "- a", "1. a"),
            ("markdown", "[a]: http://b/c", "[a]: http://b/d"),
            ("markdown", "<img src=\"a\">", "<img src=\"b\">"),
            ("markdown", "-a", "a"),
            ("markdown", "** a", "*** a"),
            ("markdown", "# C#", "# C"),
            ("markdown", "a #", "a"),
        ] {
            assert!(!same(old, new, language), "{language}: {old}");
        }
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "unread_text_source_tests.rs"]
mod unread_text_source_tests;
