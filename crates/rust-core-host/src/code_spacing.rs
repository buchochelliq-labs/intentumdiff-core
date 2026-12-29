//! How many spaces stand between two words of code is layout.
//!
//! Some parsers copy source text into a label, so `RETURN  a` and `RETURN a` had different labels.
//! Here each run of blanks inside a line becomes one space in the labels of both trees, but only
//! where the file, read from its start, shows that the run is code. Strings, comments, line
//! breaks, indentation, and whether there is a space at all stay as they are typed. A label that
//! is not a copy of the source, and all text after something this reader does not know, is kept.

use crate::SemanticNode;
use sha2::{Digest, Sha256};
use std::ops::Range;

/// Text between two marks. Two marks that touch (`'it''s'`) read as two texts, which is enough.
#[derive(Clone, Copy)]
struct Quote {
    open: &'static str,
    close: &'static str,
    backslash: bool,
    lines: bool,
    /// The marks around code in the text: `${name}`.
    code: Option<(&'static str, &'static str)>,
}

const fn quote(mark: &'static str, backslash: bool, lines: bool) -> Quote {
    Quote { open: mark, close: mark, backslash, lines, code: None }
}

const fn template(open: &'static str, close: &'static str, backslash: bool, lines: bool, code: &'static str) -> Quote {
    Quote { open, close, backslash, lines, code: Some((code, "}")) }
}

struct Rules {
    /// The first that fits is taken.
    quotes: Vec<Quote>,
    line_comment: &'static str,
    block_comments: &'static [(&'static str, &'static str)],
    /// A line that starts with one of these words is text (`PROMPT Loading  data`).
    text_lines: &'static [&'static str],
    /// A file with one of these holds text without quotes (an XML literal).
    unknown: &'static [&'static str],
}

/// The languages whose parsers copy code into labels, and whose rules are written down here. In
/// all of them the number of blanks between two tokens has no meaning.
fn rules(language: &str) -> Option<Rules> {
    const C_BLOCK: &[(&str, &str)] = &[("/*", "*/")];
    let rules = |quotes: Vec<Quote>, line_comment, block_comments| Rules {
        quotes, line_comment, block_comments, text_lines: &[], unknown: &[],
    };
    Some(match language {
        "abap" => rules(
            vec![quote("'", false, false), quote("`", false, false), template("|", "|", true, false, "{")],
            "\"", &[],
        ),
        "delphi" => rules(vec![quote("'", false, false)], "//", &[("{", "}"), ("(*", "*)")]),
        "java" => rules(
            vec![quote("\"\"\"", true, true), quote("\"", true, false), quote("'", true, false)],
            "//", C_BLOCK,
        ),
        "kotlin" => rules(
            vec![
                template("\"\"\"", "\"\"\"", false, true, "${"),
                template("\"", "\"", true, false, "${"),
                quote("'", true, false),
                quote("`", false, false),
            ],
            "//", C_BLOCK,
        ),
        "lua" => rules(vec![quote("\"", true, false), quote("'", true, false)], "--", &[]),
        "plsql" => Rules {
            text_lines: &["prompt", "rem", "remark", "host", "define", "accept", "ttitle", "btitle"],
            ..rules(vec![quote("'", false, true), quote("\"", false, false)], "--", C_BLOCK)
        },
        "proto" => rules(vec![quote("\"", true, false), quote("'", true, false)], "//", C_BLOCK),
        "vbnet" => Rules {
            text_lines: &["rem"],
            unknown: &["</", "/>"],
            ..rules(vec![template("$\"", "\"", false, true, "{"), quote("\"", false, true)], "'", &[])
        },
        _ => return None,
    })
}

struct Reader<'a> {
    source: &'a str,
    language: &'a str,
    rules: Rules,
    at: usize,
    /// Runs of blanks between two pieces of code on one line, apart from a single space.
    runs: Vec<Range<usize>>,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    /// Whether a line starts here. It looks at one character, so that a long line costs no more.
    fn starts_line(&self) -> bool {
        self.at == 0 || self.source[..self.at].ends_with(['\n', '\r'])
    }

    /// Whether only blanks stand before this place in its line.
    fn starts_statement(&self) -> bool {
        let before = self.source[..self.at].trim_end_matches([' ', '\t']);
        before.is_empty() || before.ends_with(['\n', '\r'])
    }

    fn to_line_end(&mut self) {
        self.at += self.rest().find('\n').unwrap_or(self.rest().len());
    }

    /// Lua: the length of `[[` or `[==[`, and the mark that closes it.
    fn long_bracket(text: &str) -> Option<(usize, String)> {
        let level = text.strip_prefix('[')?.bytes().take_while(|b| *b == b'=').count();
        text[level + 1..].starts_with('[').then(|| (level + 2, format!("]{}]", "=".repeat(level))))
    }

    /// Reads code up to *close* or the end of the file. `None`: the rest cannot be read.
    fn code(&mut self, close: Option<&str>) -> Option<()> {
        let mut depth = 0;
        while let Some(first) = self.rest().chars().next() {
            let rest = self.rest();
            if let Some(close) = close {
                if depth == 0 && rest.starts_with(close) {
                    self.at += close.len();
                    return Some(());
                }
                depth += i32::from(first == '{') - i32::from(first == '}');
            }
            if matches!(first, ' ' | '\t') {
                let len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                let ends_line = rest[len..].is_empty() || rest[len..].starts_with(['\n', '\r']);
                if !self.starts_line() && !ends_line && &rest[..len] != " " {
                    self.runs.push(self.at..self.at + len);
                }
                self.at += len;
                continue;
            }
            if self.comment()? {
                continue;
            }
            if self.language == "lua" {
                if let Some((len, close)) = Self::long_bracket(rest) {
                    self.at += len + rest[len..].find(&close)? + close.len();
                    continue;
                }
            }
            if let Some(at) = self.rules.quotes.iter().position(|quote| rest.starts_with(quote.open)) {
                self.text(at)?;
                continue;
            }
            // Visual Basic and word processors know more quotes than these.
            if matches!(first, '\u{2018}'..='\u{201f}') {
                return None;
            }
            let word = rest.len() - rest.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').len();
            if word == 0 {
                // `$$"..."` in Kotlin.
                if first == '$' && rest[1..].starts_with(['$', '"']) {
                    return None;
                }
                self.at += first.len_utf8();
                continue;
            }
            let is_text_line = self.rules.text_lines.iter().any(|known| known.eq_ignore_ascii_case(&rest[..word]))
                && self.starts_statement();
            if is_text_line {
                self.to_line_end();
                // It could be a name after all, and start a text that goes on in the next line.
                let line = &rest[..rest.len() - self.rest().len()];
                if line.contains(['\'', '"']) || line.contains("/*") {
                    return None;
                }
                continue;
            }
            self.at += word;
            // `q'[...]'`: a letter before the quote can change how the text ends.
            if self.rest().starts_with(['\'', '"']) && !rest[..word].eq_ignore_ascii_case("n") {
                return None;
            }
        }
        close.is_none().then_some(())
    }

    fn comment(&mut self) -> Option<bool> {
        let rest = self.rest();
        for (open, close) in self.rules.block_comments {
            if let Some(body) = rest.strip_prefix(open) {
                let end = body.find(close)?;
                // Kotlin nests comments, and other languages do not.
                if open != close && body[..end].contains(open) {
                    return None;
                }
                self.at += open.len() + end + close.len();
                return Some(true);
            }
        }
        if let Some(body) = rest.strip_prefix(self.rules.line_comment) {
            if let Some((len, close)) = Self::long_bracket(body).filter(|_| self.language == "lua") {
                self.at += rest.len() - body.len() + len + body[len..].find(&close)? + close.len();
            } else {
                self.to_line_end();
            }
            return Some(true);
        }
        let full_line = (self.language == "abap" && rest.starts_with('*') && self.starts_line())
            || (self.at == 0 && rest.starts_with("#!"));
        if full_line {
            self.to_line_end();
        }
        Some(full_line)
    }

    fn text(&mut self, quote: usize) -> Option<()> {
        let Quote { open, close, backslash, lines, code } = self.rules.quotes[quote];
        self.at += open.len();
        loop {
            let rest = self.rest();
            let first = rest.chars().next()?;
            if rest.starts_with(close) {
                self.at += close.len();
                // `""""` ends a raw text whose last character is a quote.
                while close.len() > 1 && self.rest().starts_with(&close[..1]) {
                    self.at += 1;
                }
                return Some(());
            }
            if (first == '\n' && !lines) || (self.language == "vbnet" && matches!(first, '\u{201c}' | '\u{201d}')) {
                return None;
            }
            if backslash && first == '\\' {
                self.at += 1 + rest[1..].chars().next()?.len_utf8();
                continue;
            }
            match code {
                // `{{` is one brace in Visual Basic.
                Some(("{", _)) if self.language == "vbnet" && rest.starts_with("{{") => self.at += 2,
                Some((open, end)) if rest.starts_with(open) => {
                    self.at += open.len();
                    let known = self.runs.len();
                    let read = self.code(Some(end));
                    if self.language != "abap" {
                        // The hashes compare such a string as one word. In Visual Basic there is
                        // text after a colon (`{day:yyyy  MM}`), in which `'` is no comment.
                        self.runs.truncate(known);
                    }
                    read?;
                    let code = &rest[..rest.len() - self.rest().len()];
                    if self.language == "vbnet" && code.contains(['\'', '\n']) {
                        return None;
                    }
                }
                _ => self.at += first.len_utf8(),
            }
        }
    }
}

fn runs(source: &str, language: &str) -> Vec<Range<usize>> {
    let Some(rules) = rules(language) else { return Vec::new() };
    if rules.unknown.iter().any(|mark| source.contains(mark)) {
        return Vec::new();
    }
    let mut reader = Reader { source, language, rules, at: 0, runs: Vec::new() };
    // What was read before something unknown is known.
    let _ = reader.code(None);
    reader.runs
}

struct Spacing<'a> {
    source: &'a str,
    lines: Vec<usize>,
    runs: Vec<Range<usize>>,
}

impl Spacing<'_> {
    /// The label with one space for each run, when it is a copy of the lines of its node.
    fn label(&self, node: &SemanticNode) -> Option<String> {
        if !node.label.contains("  ") && !node.label.contains('\t') {
            return None;
        }
        // Some parsers place a node at its name only, so its label can lie elsewhere in its lines.
        let own = crate::opaque_payload::span_at(node, self.source, &self.lines)
            .filter(|(from, to)| self.source[*from..*to].contains(node.label.as_str()));
        if let Some((from, to)) = own {
            return self.label_in(node, from, to);
        }
        let from = *self.lines.get(node.position.start_line as usize)?;
        let to = self.lines.get(node.position.end_line as usize + 1).copied().unwrap_or(self.source.len());
        self.label_in(node, from, to)
    }

    fn label_in(&self, node: &SemanticNode, from: usize, to: usize) -> Option<String> {
        let mut found = None;
        let mut next = from;
        while let Some(at) = self.source.get(next..to)?.find(node.label.as_str()) {
            let (start, end) = (next + at, next + at + node.label.len());
            let mut label = String::new();
            let mut kept = start;
            let first = self.runs.partition_point(|run| run.start < start);
            for run in self.runs[first..].iter().take_while(|run| run.end <= end) {
                label.push_str(&self.source[kept..run.start]);
                label.push(' ');
                kept = run.end;
            }
            label.push_str(&self.source[kept..end]);
            // The same words can stand in a string and beside it.
            if found.as_ref().is_some_and(|known| *known != label) {
                return None;
            }
            found = Some(label);
            next = start + node.label.chars().next()?.len_utf8();
        }
        found.filter(|label| *label != node.label)
    }

    fn apply(&self, node: &mut SemanticNode) -> bool {
        let label = self.label(node);
        // Only a hash that is made of the label and the children, and of nothing else, can follow.
        let plain = node.structural_hash == label_hash(node);
        let mut changed = false;
        for child in &mut node.children {
            changed |= self.apply(child);
        }
        changed |= label.is_some();
        if let Some(label) = label {
            node.label = label;
        }
        if changed && plain {
            node.structural_hash = label_hash(node);
        }
        changed
    }
}

/// The hash that the plugin SDK gives a node when its parser sets none.
pub(crate) fn label_hash(node: &SemanticNode) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}", node.node_type, node.label));
    for child in &node.children {
        hasher.update("|");
        hasher.update(&child.structural_hash);
    }
    hex::encode(hasher.finalize())
}

pub(crate) fn normalize_labels(tree: &mut SemanticNode, source: &str, language: &str) {
    let runs = runs(source, language);
    if !runs.is_empty() {
        Spacing { source, lines: crate::rust_line_offsets(source), runs }.apply(tree);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source with each known run shown as `~`.
    fn shown(source: &str, language: &str) -> String {
        let mut out = source.to_owned();
        for run in runs(source, language).into_iter().rev() {
            out.replace_range(run, "~");
        }
        out
    }

    #[test]
    fn runs_of_code_are_found_and_text_is_not() {
        for (language, source, expected) in [
            ("proto", "a  =\t\"b  c\";  // d  e\n  f  g  \n", "a~=~\"b  c\";~// d  e\n  f~g  \n"),
            ("proto", "'a\\'  b'  c", "'a\\'  b'~c"),
            ("plsql", "a  'b''  c'  \"d  e\"  /* f  g */  h", "a~'b''  c'~\"d  e\"~/* f  g */~h"),
            ("plsql", "a  := 'b\n  c  d';  e", "a~:= 'b\n  c  d';~e"),
            ("plsql", "PROMPT a  b\nc  d", "PROMPT a  b\nc~d"),
            ("delphi", "a  { b  c }  (* d  e *)  'f  g'", "a~{ b  c }~(* d  e *)~'f  g'"),
            ("lua", "a  [[b  c]]  --[==[ d  ]] e  ]==]  f", "a~[[b  c]]~--[==[ d  ]] e  ]==]~f"),
            ("lua", "t[ [=[a  ]]  ]=] ]  = 1", "t[ [=[a  ]]  ]=] ]~= 1"),
            ("kotlin", "a  \"b  ${c  + \"d  e\"}  f\"  g", "a~\"b  ${c  + \"d  e\"}  f\"~g"),
            ("kotlin", "a  \"\"\"b  \"c\"  ${d  .e { it  }}\"\"\"\"  f", "a~\"\"\"b  \"c\"  ${d  .e { it  }}\"\"\"\"~f"),
            ("kotlin", "'\"'  `a  b`  c", "'\"'~`a  b`~c"),
            ("vbnet", "a  $\"b  {{c  {d  & \"e  f\"}\"  ' g  h", "a~$\"b  {{c  {d  & \"e  f\"}\"~' g  h"),
            ("java", "a  \"\"\"\n b  \"c\"  \\\"\"\"  d\"\"\"  '\"'  e", "a~\"\"\"\n b  \"c\"  \\\"\"\"  d\"\"\"~'\"'~e"),
            ("vbnet", "a  \"b  {c\"  & d", "a~\"b  {c\"~& d"),
            ("abap", "* a  b\nc  * |d  { e  }  \\{ f  |  \" g  h", "* a  b\nc~* |d  { e~}  \\{ f  |~\" g  h"),
        ] {
            assert_eq!(shown(source, language), expected, "{language}");
        }
    }

    /// Each word used to look for the start of its line: 1 MB of one line took 26 seconds.
    #[test]
    fn a_long_line_is_read_in_one_pass() {
        let source = "int a  = b ;".repeat(100_000);
        let start = std::time::Instant::now();
        assert_eq!(runs(&source, "java").len(), 100_000);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn nothing_is_known_after_what_cannot_be_read() {
        for (language, source, expected) in [
            ("plsql", "a  b q'[it's  c]'  d", "a~b q'[it's  c]'  d"),
            ("plsql", "prompt  c := 'a\nb  c'", "prompt  c := 'a\nb  c'"),
            ("kotlin", "a  b /* c /* d */  e */  f", "a~b /* c /* d */  e */  f"),
            ("kotlin", "a  $$\"b ${c  d}\"", "a~$$\"b ${c  d}\""),
            ("proto", "a  \"b\nc  d", "a~\"b\nc  d"),
            ("lua", "a  [[b  c", "a~[[b  c"),
            ("vbnet", "a  = <b>c  d</b>", "a  = <b>c  d</b>"),
            ("vbnet", "a  $\"{b:h'h'}  c\"  & d", "a~$\"{b:h'h'}  c\"  & d"),
            ("vbnet", "a  \"b \u{201d} c  d", "a~\"b \u{201d} c  d"),
            ("vbnet", "a  $\"{d:MM  dd'h'}\"  & b", "a~$\"{d:MM  dd'h'}\"  & b"),
            ("kotlin", "a  \"${b  c", "a~\"${b  c"),
            ("proto", "a  b\r  c  d", "a~b\r  c~d"),
            // Languages without rules here: spaces can be text (a command, a column, a layout).
            ("dockerfile", "RUN a  b", "RUN a  b"),
            ("haskell", "let  a = 1", "let  a = 1"),
            ("generic", "a  b", "a  b"),
        ] {
            assert_eq!(shown(source, language), expected, "{language}");
        }
    }
}
