//! Comments that instruct a compiler, shell, build tool, database or checker (#397).
//!
//! Parser components leave comments out of the tree, so an edit to `//go:build linux` or
//! `#!/bin/bash` gave two identical trees and was certified as style only. This pass reads the
//! directive forms listed below from the source and gives each one a leaf in the tree, so a
//! changed directive is an ordinary leaf update.
//!
//! Two leaf types keep the claim honest:
//!
//! * `directive`: can change what is built, how the file is read, or what it returns
//! * `check_directive`: only changes what a type checker reports
//!
//! | Language | `directive` | `check_directive` |
//! | --- | --- | --- |
//! | Go | `//go:NAME`, `// +build` | |
//! | Any with `#!` on line 1 | the shebang line | |
//! | Dockerfile | leading `# syntax=`, `# escape=`, `# check=` | |
//! | SQL, PL/SQL | `/*! ... */`, `/*+ ... */`, `--+ ...` | |
//! | JavaScript, TypeScript | `/// <reference ... />`, `@jsx`, `@jsxFrag`, `@jsxRuntime`, `@jsxImportSource` | `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `@ts-check` |
//! | Python | `coding:` on line 1 or 2 | `# type: ignore` |
//! | PowerShell | `#Requires` | |
//!
//! A Databricks notebook saved as source is a Python, SQL, Scala or R file whose first line says
//! so. Its cells in other languages, `%run`, `%pip` and Markdown cells are `MAGIC` comments. Each such
//! line is a `notebook_line`, or a `notebook_text` in a Markdown cell and for a cell title.
//!
//! A form is recognised only where its tool would read it, so a comment that mentions one in a
//! sentence is still a comment. Text inside a string is never a directive. SQL Server reads neither
//! SQL form, so T-SQL has none.

use crate::SemanticNode;

const DIRECTIVE: &str = "directive";
const CHECK_DIRECTIVE: &str = "check_directive";
const NOTEBOOK_LINE: &str = "notebook_line";
const NOTEBOOK_TEXT: &str = "notebook_text";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Directive {
    node_type: &'static str,
    label: String,
    /// Byte span in the source.
    start: usize,
    end: usize,
    /// For a check directive, the line of code it applies to.
    code: Option<String>,
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`collapse`], keeping quoted text exactly: MySQL runs `/*! 'a  b' */`, so its spaces are data.
fn collapse_outside_quotes(text: &str) -> String {
    let (mut out, mut quote) = (String::new(), None);
    for c in text.chars() {
        match quote {
            Some(open) => {
                out.push(c);
                if c == open {
                    quote = None;
                }
            }
            None if c.is_whitespace() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            None => {
                if matches!(c, '\'' | '"' | '`') {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out.trim().to_owned()
}

/// Block comments as byte spans. Quotes and line comments are skipped, so `"/*"` opens nothing.
fn block_comments(source: &str, open: &str, close: &str, line: &str, multiline_quote: Option<char>) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(c) = source[at..].chars().next() {
        let rest = &source[at..];
        at += if rest.starts_with(open) {
            let end = rest[open.len()..].find(close).map_or(rest.len(), |found| open.len() + found + close.len());
            spans.push((at, at + end));
            end
        } else if rest.starts_with(line) {
            rest.find('\n').unwrap_or(rest.len())
        } else if Some(c) == multiline_quote {
            rest[1..].find(c).map_or(rest.len(), |found| found + 2)
        } else if matches!(c, '\'' | '"') {
            // Stops at the line end, so a stray quote (a regex, an apostrophe) costs one line.
            let mut escaped = false;
            rest.char_indices().skip(1)
                .find(|(_, next)| {
                    let ends = *next == '\n' || (*next == c && !escaped);
                    escaped = *next == '\\' && !escaped;
                    ends
                })
                .map_or(rest.len(), |(index, last)| index + last.len_utf8())
        } else if c == '\\' {
            1 + rest[1..].chars().next().map_or(0, char::len_utf8)
        } else {
            c.len_utf8()
        };
    }
    spans
}

fn starts_inside(spans: &[(usize, usize)], line_start: usize) -> bool {
    spans.iter().any(|(open, close)| *open < line_start && line_start < *close)
}

/// Every source line with its byte offset, without the line ending.
fn lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = 0;
    source.split_inclusive('\n').map(move |raw| {
        let start = offset;
        offset += raw.len();
        (start, raw.trim_end_matches(['\n', '\r']))
    })
}

fn directive(start: usize, text: &str) -> Directive {
    Directive { node_type: DIRECTIVE, label: collapse(text), start, end: start + text.len(), code: None }
}

/// The first word is `word`, alone or followed by something that cannot continue a name.
fn starts_with_word(text: &str, word: &str) -> bool {
    text.strip_prefix(word)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-'))
}

fn shebang(source: &str, language: &str, out: &mut Vec<Directive>) {
    // `#![...]` opens a Rust file with an attribute, which the parser already keeps.
    if language != "rust" && source.starts_with("#!") {
        if let Some((start, line)) = lines(source).next() {
            out.push(directive(start, line.trim_end()));
        }
    }
}

fn go(source: &str, out: &mut Vec<Directive>) {
    let comments = block_comments(source, "/*", "*/", "//", Some('`'));
    for (start, line) in lines(source).filter(|(start, _)| !starts_inside(&comments, *start)) {
        // Go reads `//go:name` only at column 0 with no space after the slashes.
        let named = line.strip_prefix("//go:").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_lowercase()));
        let legacy = line.strip_prefix("//").is_some_and(|rest| starts_with_word(rest.trim_start(), "+build"));
        if named || legacy {
            out.push(directive(start, line.trim_end()));
        }
    }
}

fn dockerfile(source: &str, out: &mut Vec<Directive>) {
    // Docker stops looking at the first line that is not a parser directive.
    for (start, line) in lines(source) {
        let Some((key, value)) = line.trim_start().strip_prefix('#').and_then(|rest| rest.split_once('=')) else {
            return;
        };
        let key = key.trim().to_ascii_lowercase();
        if !matches!(key.as_str(), "syntax" | "escape" | "check") {
            return;
        }
        let mut found = directive(start, line.trim_end());
        found.label = format!("# {key}={}", value.trim());
        out.push(found);
    }
}

fn powershell(source: &str, out: &mut Vec<Directive>) {
    let comments = block_comments(source, "<#", "#>", "#", None);
    for (start, line) in lines(source).filter(|(start, _)| !starts_inside(&comments, *start)) {
        let text = line.trim();
        if text.get(..9).is_some_and(|head| head.eq_ignore_ascii_case("#requires")) && text[9..].starts_with([' ', '\t']) {
            out.push(directive(start + (line.len() - line.trim_start().len()), text));
        }
    }
}

fn python(source: &str, out: &mut Vec<Directive>) {
    let all: Vec<(usize, &str)> = lines(source).collect();
    // PEP 263: a coding comment counts on line 1, or on line 2 after a comment or blank line.
    for (index, (start, line)) in all.iter().take(2).enumerate() {
        let text = line.trim();
        let first_allows = index == 0 || all[0].1.trim().is_empty() || all[0].1.trim_start().starts_with('#');
        let declared = text.starts_with('#') && !text.starts_with("#!") && first_allows
            && text.match_indices("coding").any(|(at, word)| {
                text[at + word.len()..].strip_prefix([':', '=']).is_some_and(|value| {
                    value.trim_start().starts_with(|c: char| c.is_ascii_alphanumeric() || "-_.".contains(c))
                })
            });
        if declared {
            out.push(directive(start + (line.len() - line.trim_start().len()), text));
            break;
        }
    }
    for (start, line) in &all {
        for (at, _) in line.match_indices('#') {
            let text = &line[at..];
            let Some(rest) = text[1..].trim_start().strip_prefix("type:") else { continue };
            if starts_with_word(rest.trim_start(), "ignore") {
                // `# type: ignore[code]  # reason`: the reason is an ordinary comment.
                let end = text[1..].find('#').map_or(text.len(), |next| next + 1);
                let mut found = directive(start + at, text[..end].trim_end());
                found.node_type = CHECK_DIRECTIVE;
                found.code = Some(collapse(&line[..at]));
                out.push(found);
                break;
            }
        }
    }
}

fn javascript(source: &str, out: &mut Vec<Directive>) {
    let all: Vec<(usize, &str)> = lines(source).collect();
    let comments = block_comments(source, "/*", "*/", "//", Some('`'));
    for (index, (start, line)) in all.iter().enumerate() {
        let text = line.trim();
        if starts_inside(&comments, *start) {
            // A JSX pragma may sit on any line of a block comment. The other forms may not.
            let body = text.trim_start_matches('*').trim_start();
            out.extend(jsx_pragma(start + (line.len() - line.trim_start().len()), text, body));
            continue;
        }
        let start = start + (line.len() - line.trim_start().len());
        if text.strip_prefix("///").is_some_and(|rest| rest.trim_start().starts_with("<reference ")) {
            out.push(directive(start, text));
            continue;
        }
        let Some(body) = text.strip_prefix("//").or_else(|| text.strip_prefix("/*")) else { continue };
        let body = body.trim_start_matches('*').trim_start();
        if let Some(name) = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck", "@ts-check"]
            .into_iter().find(|name| starts_with_word(body, name))
        {
            // Text after the name is a reason for people; the compiler reads only the name.
            let mut found = directive(start, text);
            found.node_type = CHECK_DIRECTIVE;
            found.label = format!("// {name}");
            // `@ts-check` and `@ts-nocheck` apply to the file, the others to the next line.
            if !name.ends_with("check") {
                found.code = Some(all.get(index + 1).map(|(_, next)| collapse(next)).unwrap_or_default());
            }
            out.push(found);
        } else if text.starts_with("/*") {
            out.extend(jsx_pragma(start, text, body));
        }
    }
}

fn jsx_pragma(start: usize, text: &str, body: &str) -> Option<Directive> {
    let name = ["@jsxImportSource", "@jsxRuntime", "@jsxFrag", "@jsx"]
        .into_iter().find(|name| starts_with_word(body, name))?;
    let value = body[name.len()..].split("*/").next()?.split_whitespace().next()?;
    let mut found = directive(start, text);
    found.label = format!("{name} {value}");
    Some(found)
}

fn sql(source: &str, out: &mut Vec<Directive>) {
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let step = if rest.starts_with("/*") {
            let end = rest[2..].find("*/").map_or(rest.len(), |close| close + 4);
            if rest[2..].starts_with(['!', '+']) {
                let mut found = directive(at, &rest[..end]);
                found.label = collapse_outside_quotes(&rest[..end]);
                out.push(found);
            }
            end
        } else if rest.starts_with("--") {
            if rest.starts_with("--+") {
                out.push(directive(at, rest[..line_end].trim_end()));
            }
            line_end
        } else if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) {
            rest[1..].find(quote).map_or(rest.len(), |close| close + 2)
        } else {
            rest.chars().next().map_or(1, char::len_utf8)
        };
        at += step.max(1);
    }
}

/// The lines that Databricks reads from comments. It splits the file by line, so a comment mark in
/// a string counts too. Moving code into another cell of the same language runs the same code, so
/// cell separators are left out.
fn databricks_notebook(source: &str, language: &str, out: &mut Vec<Directive>) {
    let mark = match language {
        "python" | "r" => "#",
        "scala" => "//",
        "sql" => "--",
        _ => return,
    };
    let command = |line: &'_ str| line.strip_prefix(mark).map(|rest| rest.trim_start().to_owned());
    let first = source.trim_start_matches('\u{feff}').lines().next().unwrap_or_default();
    if command(first).is_none_or(|text| text.trim_end() != "Databricks notebook source") {
        return;
    }
    let mut in_text = false;
    for (start, line) in lines(source) {
        let Some(text) = command(line) else { continue };
        if text.starts_with("COMMAND -----") {
            in_text = false;
        }
        let title = starts_with_word(&text, "DBTITLE");
        if !title && !starts_with_word(&text, "MAGIC") {
            continue;
        }
        let content = text["MAGIC".len()..].trim();
        if !title && content.starts_with('%') {
            in_text = starts_with_word(content, "%md") || starts_with_word(content, "%md-sandbox");
        }
        if !title && content.is_empty() {
            continue;
        }
        let mut found = directive(start, line.trim_end());
        found.node_type = if title || in_text { NOTEBOOK_TEXT } else { NOTEBOOK_LINE };
        // Indentation after the mark is part of the code, so only the end is trimmed.
        found.label = format!("{mark} {}", text.trim_end());
        out.push(found);
    }
}

fn find(source: &str, language: &str) -> Vec<Directive> {
    let mut out = Vec::new();
    match language {
        "sql" | "plsql" => sql(source, &mut out),
        "dockerfile" => dockerfile(source, &mut out),
        _ => {
            shebang(source, language, &mut out);
            match language {
                "go" => go(source, &mut out),
                "python" => python(source, &mut out),
                "powershell" => powershell(source, &mut out),
                "javascript" | "typescript" | "tsx" => javascript(source, &mut out),
                _ => {}
            }
        }
    }
    databricks_notebook(source, language, &mut out);
    out.sort_by_key(|found| found.start);
    out
}

/// A check directive that arrives or leaves with its line of code is part of that edit, which is
/// already reported. Keep only those whose line exists on both sides.
fn drop_checks_without_their_code(found: &mut Vec<Directive>, other_source: &str) {
    if found.iter().all(|item| item.code.is_none()) {
        return;
    }
    // Other quotes, spaces or line breaks are not reported as an edit, so such code is the same.
    let key = |line: &str| -> String {
        line.chars().filter(|ch| !ch.is_whitespace()).map(|ch| if ch == '\'' { '"' } else { ch }).collect()
    };
    let closed = |code: &str| code.replace(",]", "]").replace(",)", ")").replace(",}", "}");
    // A directive can share the line with its code, so compare the part before the comment too.
    let other: Vec<[String; 2]> = lines(other_source)
        .map(|(_, line)| [key(line), key(line.split('#').next().unwrap_or_default())])
        .collect();
    let exists = |code: &str| {
        // A line of brackets alone is no code whose edit could be reported.
        let brackets = !code.is_empty() && code.chars().all(|ch| ch.is_ascii_punctuation());
        if brackets || other.iter().flatten().any(|line| line == code) {
            return true;
        }
        let code = closed(code);
        // The formatter may have wrapped the line: do the lines from here on spell it?
        (0..other.len()).filter(|&at| !other[at][1].is_empty() && code.starts_with(&other[at][1])).any(|at| {
            let mut joined = String::new();
            for [_, line] in &other[at..] {
                joined.push_str(line);
                if closed(&joined) == code {
                    return true;
                }
                if joined.len() > code.len() * 2 + 2 {
                    break;
                }
            }
            false
        })
    };
    found.retain(|item| item.code.as_ref().is_none_or(|code| exists(&key(code))));
}

fn both(old_source: &str, new_source: &str, language: &str) -> (Vec<Directive>, Vec<Directive>) {
    let (mut old, mut new) = (find(old_source, language), find(new_source, language));
    drop_checks_without_their_code(&mut old, new_source);
    drop_checks_without_their_code(&mut new, old_source);
    (old, new)
}

fn labels(found: &[Directive]) -> Vec<(&'static str, &str)> {
    found.iter().map(|item| (item.node_type, item.label.as_str())).collect()
}

/// As `unchanged`, but a check directive that left with its line counts too: for a proof, which
/// has no edit of that line to report.
pub(crate) fn all_unchanged(old_source: &str, new_source: &str, language: &str) -> bool {
    labels(&find(old_source, language)) == labels(&find(new_source, language))
}

/// Whether the two sources give their tools the same instructions, in the same order.
pub(crate) fn unchanged(old_source: &str, new_source: &str, language: &str) -> bool {
    let (old, new) = both(old_source, new_source, language);
    labels(&old) == labels(&new)
}

type Point = (u32, u32);

fn point(source: &str, offset: usize) -> Point {
    let before = &source[..offset];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    (before.matches('\n').count() as u32, (offset - line_start) as u32)
}

fn contains(node: &SemanticNode, start: Point, end: Point) -> bool {
    let at = &node.position;
    (at.start_line, at.start_col) <= start && end <= (at.end_line, at.end_col)
}

/// Whether a leaf already carries this text: a string that only looks like a directive, or a
/// parser that keeps the comment itself.
fn inside_leaf(node: &SemanticNode, start: Point, end: Point) -> bool {
    if node.children.is_empty() {
        return !node.label.is_empty() && contains(node, start, end);
    }
    node.children.iter().any(|child| inside_leaf(child, start, end))
}

/// Attach to the innermost node that spans the directive, so that deleting a whole function or
/// statement stays one change.
fn attach(node: &mut SemanticNode, leaf: SemanticNode, start: Point, end: Point) {
    if let Some(child) = node.children.iter_mut()
        .find(|child| !child.children.is_empty() && contains(child, start, end))
    {
        attach(child, leaf, start, end);
    } else {
        let index = node.children.iter()
            .position(|child| (child.position.start_line, child.position.start_col) > start)
            .unwrap_or(node.children.len());
        node.children.insert(index, leaf);
    }
    node.structural_hash = crate::enriched_structural_hash(node, &node.label, &node.children);
    node.facts = None;
}

fn insert(tree: &mut SemanticNode, source: &str, found: Vec<Directive>) {
    for (index, item) in found.into_iter().enumerate() {
        let (start, end) = (point(source, item.start), point(source, item.end));
        if tree.children.iter().any(|child| inside_leaf(child, start, end)) {
            continue;
        }
        let leaf = SemanticNode {
            id: format!("{}.directive.{index}", tree.id),
            node_type: item.node_type.to_owned(),
            structural_hash: crate::synthetic_structural_hash(item.node_type, &item.label, &[]),
            label: item.label,
            position: crate::NodePosition {
                start_line: start.0, start_col: start.1, end_line: end.0, end_col: end.1,
            },
            children: Vec::new(),
            parent_type: None,
            type_info: None,
            facts: None,
        };
        attach(tree, leaf, start, end);
    }
}

/// Give the trees a leaf per directive when the directives differ. Files whose directives are
/// the same keep the parser's trees, hashes and facts untouched.
pub(crate) fn insert_changed(
    old_tree: &mut SemanticNode, new_tree: &mut SemanticNode,
    old_source: &str, new_source: &str, language: &str,
) {
    if old_source.is_empty() || new_source.is_empty() {
        return; // The whole file is the change.
    }
    let (old, new) = both(old_source, new_source, language);
    if labels(&old) != labels(&new) {
        insert(old_tree, old_source, old);
        insert(new_tree, new_source, new);
    }
}

#[cfg(test)]
mod tests {
    use super::{find, unchanged};

    fn labels(source: &str, language: &str) -> Vec<String> {
        find(source, language).into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn a_form_counts_only_where_its_tool_reads_it() {
        let none = Vec::<String>::new();
        assert_eq!(labels("// go:build linux\n //go:build linux\n//go:Build x\n", "go"), none);
        assert_eq!(labels("FROM a\n# syntax=x\n", "dockerfile"), none);
        assert_eq!(labels("echo\n#!/bin/sh\n", "bash"), none);
        assert_eq!(labels("#![allow(dead_code)]\n", "rust"), none);
        assert_eq!(labels("x = 1\n# coding: latin-1\n", "python"), none);
        assert_eq!(labels("# read type: ignore\nx  # type: ignored\n", "python"), none);
        assert_eq!(labels("// use @ts-ignore\n// @ts-ignored\n// @jsx h\n", "typescript"), none);
        assert_eq!(labels("SELECT '/*+ a */', \"--+ b\" /* c */ -- d\n", "sql"), none);
        assert_eq!(labels("SELECT /*+ a */ 1\n", "tsql"), none);
    }

    #[test]
    fn block_comments_are_followed_across_lines() {
        let none = Vec::<String>::new();
        assert_eq!(labels("/*\n//go:build a\n*/\npackage a\n", "go"), none);
        assert_eq!(labels("<#\n#Requires -Version 5\n#>\n", "powershell"), none);
        assert_eq!(labels("/*\n// @ts-ignore\n/// <reference path=\"a\" />\n*/\nf();\n", "typescript"), none);
        assert_eq!(labels("/**\n * use @jsx h\n */\n", "javascript"), none);
        assert_eq!(labels("/**\n * @jsx h\n * @jsxFrag F */\n", "javascript"), ["@jsx h", "@jsxFrag F"]);
        // Text that only looks like the start of a block comment opens nothing.
        for before in ["/* ` \" */", "// /*", "x := \"/*\"", "x := `/*`", "x := \"\\\"/*\"", "y := '\"'"] {
            assert_eq!(labels(&format!("{before}\n//go:build a\n"), "go"), ["//go:build a"], "{before}");
        }
        assert_eq!(labels("a = /\\/*'/;\n// @ts-ignore\nf();\n", "javascript"), ["// @ts-ignore"]);
    }

    #[test]
    fn quoted_text_in_an_executable_comment_keeps_its_spaces() {
        assert!(!unchanged("SELECT /*! 'a  b' */;", "SELECT /*! 'a b' */;", "sql"));
        assert!(unchanged("SELECT /*+ A  B */ 1;", "SELECT /*+ A\n B */ 1;", "sql"));
    }

    #[test]
    fn a_databricks_notebook_is_known_by_its_first_line() {
        let notebook = "# Databricks notebook source\n# MAGIC %md\n# MAGIC Title\n\n# COMMAND ----------\n\n# MAGIC %python\n# MAGIC if a:\n# MAGIC   b()\n# MAGIC\n# plain\n";
        let found: Vec<_> = find(notebook, "python").into_iter().map(|item| (item.node_type, item.label)).collect();
        assert_eq!(found, [
            ("notebook_text", "# MAGIC %md".to_owned()), ("notebook_text", "# MAGIC Title".to_owned()),
            ("notebook_line", "# MAGIC %python".to_owned()), ("notebook_line", "# MAGIC if a:".to_owned()),
            ("notebook_line", "# MAGIC   b()".to_owned()),
        ]);
        assert!(!unchanged(notebook, &notebook.replace("  b()", "    b()"), "python"));
        assert!(unchanged(notebook, &notebook.replace("# plain", "# other"), "python"));
        assert!(labels(&notebook.replace("Databricks notebook source", "Notes"), "python").is_empty());
        assert_eq!(labels("-- Databricks notebook source\r\n-- MAGIC %run ./a\r\nSELECT 1;\r\n", "sql"), ["-- MAGIC %run ./a"]);
        assert_eq!(labels("// Databricks notebook source\n// DBTITLE 1,Load\n", "scala"), ["// DBTITLE 1,Load"]);
    }

    #[test]
    fn unfinished_or_non_ascii_text_is_read_without_a_panic() {
        for source in ["", "#", "#!", "/*", "/*+", "/*+ é", "'é", "--+", "é /*! ü */", "#Requires", "#Requirés x", "# Databricks notebook source\n# MAGIC", "# Databricks notebook source\n# MAGICé", "# type:", "//", "/**", "<#", "'\\", "\\", "`é", "/*\n@jsx"] {
            for language in ["sql", "dockerfile", "go", "python", "powershell", "typescript", "bash"] {
                assert!(unchanged(source, source, language), "{language}: {source}");
            }
        }
        assert_eq!(labels("é /*! ü */", "sql"), ["/*! ü */"]);
    }

    #[test]
    fn layout_reasons_and_line_endings_are_not_part_of_a_directive() {
        for (old, new, language) in [
            ("x()  # type: ignore[a]  # one\n", "x()  #  type:  ignore[a]  # two\n", "python"),
            ("// @ts-ignore one\nf();\n", "/* @ts-ignore two */\nf();\n", "typescript"),
            ("#!/bin/sh\r\necho\r\n", "#!/bin/sh\necho\n", "bash"),
            ("# syntax=a\nFROM b\n", "#  Syntax = a\nFROM b\n", "dockerfile"),
        ] {
            assert!(unchanged(old, new, language), "{old}{new}");
        }
        assert!(!unchanged("x()  # type: ignore[a]\n", "x()  # type: ignore[b]\n", "python"));
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "directives_source_tests.rs"]
mod directives_source_tests;
