//! Compares source text without a grammar: layout and comments aside, is it the same?
//!
//! This is for text that a parser hashes but does not export as a node, in languages for which
//! `opaque_payload` has no token rules. A wrong "same" hides an edit, so whatever is not surely
//! layout or a comment counts as text.

use std::borrow::Cow;

use crate::SemanticNode;

/// Comment markers: up to the end of the line, and from an opening to a closing one.
type Comments = (&'static [&'static str], &'static [(&'static str, &'static str)]);

fn comments(language: &str) -> Comments {
    const C_BLOCK: (&str, &str) = ("/*", "*/");
    const XML: (&str, &str) = ("<!--", "-->");
    match language {
        "bash" | "perl" | "r" | "elixir" | "gitignore" | "graphql"
        | "dockerfile" | "po" => (&["#"], &[]),
        "ruby" => (&["#"], &[("=begin", "=end")]),
        "cmake" => (&["#"], &[("#[[", "]]")]),
        "powershell" => (&["#"], &[("<#", "#>")]),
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
        "html" | "xml" | "asciidoc" => (&[], &[XML]),
        // A closing tag repeats the name of its element, which is a node.
        "vue" | "svelte" | "astro" => (&["//"], &[C_BLOCK, XML, ("</", ">")]),
        "css" => (&[], &[C_BLOCK]),
        "generic" => (&[], &[]),
        _ => (&["//"], &[C_BLOCK]),
    }
}

/// Documents and data, whose parsers put every value in a node. What is left in their hashes is
/// spelling: the marker of a list item, the quotes of a scalar, the digits of a number.
fn nodes_hold_every_value(language: &str) -> bool {
    matches!(
        language,
        "markdown" | "mdx" | "yaml" | "json" | "adf" | "databricks-workflow"
    )
}

/// The words of the text, without its layout and comments. A string that closes on its line is
/// one word, and so is a character that is not part of a name.
fn words<'a>(source: &'a str, language: &str) -> Vec<&'a str> {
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
        let len = if let Some(len) = comment {
            rest = &rest[len..];
            continue;
        } else if matches!(first, '"' | '\'' | '`') {
            string_length(rest, first).unwrap_or(1)
        } else {
            let name = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_');
            name.map(char::len_utf8).sum::<usize>().max(first.len_utf8())
        };
        if first.is_whitespace() {
            after_text = false;
        } else {
            out.push(&rest[..len]);
            after_text = !matches!(first, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '>' | '"' | '\'' | '`');
        }
        rest = &rest[len..];
    }
    out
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

pub(crate) fn same(old: &str, new: &str, language: &str) -> bool {
    // Joined, because a space between two words that touch elsewhere is layout too.
    let text = |source| {
        let words = words(source, language).into_iter();
        words.map(|word| plain_string(word, language)).collect::<String>()
    };
    old == new || nodes_hold_every_value(language) || text(old) == text(new)
}

pub(crate) fn same_gaps(old: &[String], new: &[String], language: &str) -> bool {
    old.len() == new.len() && old.iter().zip(new).all(|(old, new)| same(old, new, language))
}

/// `'a'` as `"a"` in the scripts of a web component, where they are the same string.
fn plain_string<'a>(word: &'a str, language: &str) -> Cow<'a, str> {
    let inner = word.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''));
    match inner {
        Some(inner)
            if matches!(language, "vue" | "svelte" | "astro") && !inner.contains(['"', '\\']) =>
        {
            format!("\"{inner}\"").into()
        }
        _ => word.into(),
    }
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
            ("lua", "--[[ a\nb ]] f()", "f() -- c"),
            ("mfl", "a { /* b */ c }", "a {\n  c // d\n}"),
            ("html", "<p><!-- a --></p>", "<p></p>"),
            ("vbnet", "x = 1 ' y", "x = 1"),
            ("astro", "a = 'b'", "a = \"b\""),
            ("markdown", "* ", "- "),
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
            ("bash", "echo a#b", "echo a#c"),
            ("groovy", "u = http://a.b/c", "u = http://a.b/d"),
            ("groovy", "\"a b\"", "\"ab\""),
            ("html", "don't <b>x</b>", "don't <b>y</b>"),
            ("ini", "a // b", "a // c"),
        ] {
            assert!(!same(old, new, language), "{language}: {old}");
        }
    }
}
