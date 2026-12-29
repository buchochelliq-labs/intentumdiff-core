//! What a SQL node says, apart from how it is spelled (core#382).
//!
//! The SQL component exports the parts of a statement that carry names and values. Keywords are
//! not exported: they only reach the component's hash, in the letter case they were typed in, and
//! together with block comments. So `select` for `SELECT` looked like a change to every clause it
//! touched, while removing `NOT NULL` changed a hash that nothing reported.
//!
//! This pass gives every node a hash of its own source tokens and its children's hashes. Keywords
//! and standard function names compare without letter case, comments and layout do not count, and
//! quoted text and every other name compare exactly. Labels keep the author's spelling.
use crate::operator_tokens::OPERATOR_NODE_TYPE;
use crate::*;

/// Functions whose name no mainstream dialect compares by letter case. Other function names are
/// left exact, because some dialects do compare a user's own functions that way.
const STANDARD_FUNCTIONS: &[&str] = &[
    "ABS", "AVG", "CAST", "CEIL", "CEILING", "COALESCE", "CONCAT", "COUNT", "CURRENT_DATE",
    "CURRENT_TIMESTAMP", "DATE_TRUNC", "DENSE_RANK", "EXTRACT", "FIRST_VALUE", "FLOOR", "GREATEST",
    "LAG", "LAST_VALUE", "LEAD", "LEAST", "LENGTH", "LOWER", "MAX", "MIN", "NOW", "NTILE",
    "NULLIF", "RANK", "REPLACE", "ROUND", "ROW_NUMBER", "SUBSTRING", "SUM", "TRIM", "UPPER",
];

pub(crate) fn applies(language: &str) -> bool {
    language == "sql"
}

/// Splits SQL text into tokens without layout or comments. Unquoted words are upper-cased, so
/// pass only text whose words are keywords. `None` when a comment or quote does not close.
fn tokens(source: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    let mut i = 0;
    while let Some(ch) = source[i..].chars().next() {
        let rest = &source[i..];
        let len = if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        } else if rest.starts_with("--") {
            i += rest.find('\n').unwrap_or(rest.len());
            continue;
        } else if rest.starts_with("/*") {
            i += 2 + rest[2..].find("*/")? + 2;
            continue;
        } else if matches!(ch, '\'' | '"' | '`' | '[') {
            // A doubled quote inside is read as two literals side by side, which compares equal
            // exactly when the text does.
            let close = if ch == '[' { ']' } else { ch };
            match rest[1..].find(close) {
                Some(at) => 1 + at + 1,
                // Not a quoted name but an array or an index: `[` before a child node, and its
                // `]` after it.
                None if ch == '[' => 1,
                None => return None,
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len())
        } else {
            ch.len_utf8()
        };
        let raw = &rest[..len];
        // Whether the last statement ends in `;` is punctuation.
        if raw != ";" {
            let word = ch.is_alphanumeric() || ch == '_';
            result.push(if word { raw.to_uppercase() } else { raw.to_owned() });
        }
        i += len;
    }
    Some(result)
}

struct Text<'a> {
    source: &'a str,
    lines: Vec<usize>,
}

impl<'a> Text<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, lines: rust_line_offsets(source) }
    }

    fn span(&self, position: &NodePosition) -> Option<(usize, usize)> {
        let at = |line, col| rust_offset_from_line_col(self.source, &self.lines, line, col);
        let start = at(position.start_line, position.start_col)?;
        let end = at(position.end_line, position.end_col)?;
        (start <= end).then_some((start, end))
    }

    /// The tokens the node owns itself: one list before, between and after its children.
    fn own_tokens(&self, node: &SemanticNode) -> Option<Vec<Vec<String>>> {
        let (mut cursor, end) = self.span(&node.position)?;
        let mut result = Vec::with_capacity(node.children.len() + 1);
        for child in &node.children {
            let (from, to) = self.span(&child.position)?;
            if from < cursor || to > end {
                return None;
            }
            result.push(tokens(&self.source[cursor..from])?);
            cursor = to;
        }
        result.push(tokens(&self.source[cursor..end])?);
        Some(result)
    }
}

/// A leaf the component labelled with its own text is a name or a value and compares exactly.
/// The rest are keywords: data types, values such as `NULL`, and a statement whose node covers
/// only its verb (`delete('DELETE')`).
fn leaf_is_exact(node: &SemanticNode, text: &str) -> bool {
    node.label == text
        && (node.node_type == "identifier" || !text.eq_ignore_ascii_case(&node.node_type))
        && !matches!(text.to_ascii_uppercase().as_str(), "NULL" | "TRUE" | "FALSE" | "DEFAULT")
        && node.node_type != OPERATOR_NODE_TYPE
}

fn is_standard_function(node: &SemanticNode) -> bool {
    node.children.len() == 1
        && node.children[0].children.is_empty()
        && STANDARD_FUNCTIONS.contains(&node.children[0].label.to_ascii_uppercase().as_str())
}

/// What an identifier leaf stands for, as far as spelling is concerned.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Other,
    StandardFunction,
    /// A table alias: where it is declared (`FROM t x`) or used as a qualifier (`x.a`, `x.*`).
    Alias,
}

fn child_role(parent: &SemanticNode, index: usize, role: Role) -> Role {
    let child = &parent.children[index];
    match (parent.node_type.as_str(), child.node_type.as_str()) {
        ("invocation", "object_reference") if index == 0 && is_standard_function(child) => Role::StandardFunction,
        ("relation", "identifier") => Role::Alias,
        ("field" | "all_fields", "object_reference") if child.children.len() == 1 => Role::Alias,
        ("object_reference", "identifier") => role,
        _ => Role::Other,
    }
}

/// Drops the words a statement means the same without, and gives "not equal" one spelling. Each
/// rule holds only in its own kind of node: `OUTER` alone in `OUTER APPLY` is not optional.
fn drop_optional_words(node: &SemanticNode, mut own: Vec<Vec<String>>) -> Vec<Vec<String>> {
    match node.node_type.as_str() {
        "join" => for run in &mut own {
            let sided = run.iter().any(|word| matches!(word.as_str(), "LEFT" | "RIGHT" | "FULL"));
            if run.iter().any(|word| word == "JOIN") {
                run.retain(|word| word != "INNER" && !(sided && word == "OUTER"));
            }
        },
        // Ascending is the default order.
        "order_target" => for run in &mut own {
            run.retain(|word| word != "ASC");
        },
        // `a AS x` and `a x`, but not the `AS OF` of a table version.
        "term" | "relation" => for run in &mut own {
            if *run == ["AS"] {
                run.clear();
            }
        },
        OPERATOR_NODE_TYPE => for run in &mut own {
            if *run == ["<", ">"] {
                *run = vec!["!".to_owned(), "=".to_owned()];
            }
        },
        _ => {}
    }
    own
}

fn normalize(node: &mut SemanticNode, text: &Text<'_>, role: Role, aliases: &HashMap<String, String>) {
    for index in 0..node.children.len() {
        let role = child_role(node, index, role);
        normalize(&mut node.children[index], text, role, aliases);
    }
    let own = if node.children.is_empty() {
        text.span(&node.position).and_then(|(start, end)| {
            let raw = &text.source[start..end];
            if role == Role::StandardFunction || !leaf_is_exact(node, raw) {
                tokens(raw).map(|own| drop_optional_words(node, vec![own]))
            } else if role == Role::Alias {
                Some(vec![vec![aliases.get(raw).cloned().unwrap_or_else(|| raw.to_owned())]])
            } else {
                Some(vec![vec![raw.to_owned()]])
            }
        })
    } else {
        text.own_tokens(node).map(|own| drop_optional_words(node, own))
    };
    let own = match own {
        Some(own) => format!("{own:?}"),
        // Without a trustworthy span, the component's own hash is the only evidence left.
        None => node.structural_hash.clone(),
    };
    node.structural_hash = synthetic_structural_hash(&node.node_type, &own, &node.children);
}

/// Replaces the hashes of both trees with spelling-free ones. Run after operator recovery.
/// A renamed table alias hashes as its new name, so only [`alias_renames`] reports it.
pub(crate) fn normalize_hashes(
    old: &mut SemanticNode,
    new: &mut SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) {
    if !applies(language) {
        return;
    }
    let mut by_statement: HashMap<usize, HashMap<String, String>> = HashMap::new();
    for rename in alias_renames(old, new) {
        by_statement
            .entry(rename.statement)
            .or_default()
            .insert(rename.old.label.clone(), rename.new.label.clone());
    }
    for (tree, source, renames) in [(old, old_source, &by_statement), (new, new_source, &HashMap::new())] {
        let (text, none) = (Text::new(source), HashMap::new());
        for (index, child) in tree.children.iter_mut().enumerate() {
            normalize(child, &text, Role::Other, renames.get(&index).unwrap_or(&none));
        }
        let own = text.own_tokens(tree).map_or_else(|| tree.structural_hash.clone(), |own| format!("{own:?}"));
        tree.structural_hash = synthetic_structural_hash(&tree.node_type, &own, &tree.children);
    }
}

pub(crate) struct AliasRename<'a> {
    /// Position of the statement in its file.
    statement: usize,
    pub(crate) old: &'a SemanticNode,
    pub(crate) new: &'a SemanticNode,
}

/// `(table, alias, node)` of every declaration, and every name used as an alias, in one statement.
fn alias_scope(statement: &SemanticNode) -> (Vec<(String, &str, &SemanticNode)>, HashSet<&str>) {
    fn walk<'a>(
        node: &'a SemanticNode,
        role: Role,
        declared: &mut Vec<(String, &'a str, &'a SemanticNode)>,
        names: &mut HashSet<&'a str>,
    ) {
        for (index, child) in node.children.iter().enumerate() {
            let role = child_role(node, index, role);
            if child.node_type == "identifier" && role == Role::Alias {
                names.insert(&child.label);
                if node.node_type == "relation" {
                    let table = node.children.first().filter(|t| t.node_type == "object_reference");
                    let table = table.map(|t| t.children.iter().map(|part| part.label.as_str())
                        .collect::<Vec<_>>().join("."));
                    declared.push((table.unwrap_or_default(), child.label.as_str(), child));
                }
            }
            walk(child, role, declared, names);
        }
    }
    let (mut declared, mut names) = (Vec::new(), HashSet::new());
    walk(statement, Role::Other, &mut declared, &mut names);
    (declared, names)
}

/// Pairs the aliases of one statement that were renamed throughout it: the old name is gone, the new name was not used
/// before, and both stand for the same table. Anything less certain stays an ordinary change.
/// *declared* holds `(table, alias, anything the caller needs back)`.
pub(crate) fn renamed_aliases<'d, 'a, T>(
    old_declared: &'d [(String, &'a str, T)],
    old_names: &HashSet<&str>,
    new_declared: &'d [(String, &'a str, T)],
    new_names: &HashSet<&str>,
) -> Vec<(&'d (String, &'a str, T), &'d (String, &'a str, T))> {
    let gone: Vec<_> = old_declared.iter().filter(|(_, a, _)| !new_names.contains(a)).collect();
    let added: Vec<_> = new_declared.iter().filter(|(_, a, _)| !old_names.contains(a)).collect();
    let same = |list: &[&(String, &str, T)], table: &str| list.iter().filter(|(t, ..)| t == table).count();
    let named = |list: &[(String, &str, T)], name: &str| list.iter().filter(|(_, a, _)| *a == name).count();
    gone.iter().filter_map(|&from| {
        // One declaration on each side for the table, and one for the name.
        let to = added.iter().copied().find(|to| to.0 == from.0)?;
        (!from.0.is_empty() && same(&gone, &from.0) == 1 && same(&added, &from.0) == 1
            && named(old_declared, from.1) == 1 && named(new_declared, to.1) == 1)
            .then_some((from, to))
    }).collect()
}

/// Table aliases renamed throughout a statement.
pub(crate) fn alias_renames<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> Vec<AliasRename<'a>> {
    if old.children.len() != new.children.len() {
        return Vec::new(); // Statements were added or removed, so position does not pair them.
    }
    let mut result = Vec::new();
    for (statement, (old, new)) in old.children.iter().zip(&new.children).enumerate() {
        let ((old_declared, old_names), (new_declared, new_names)) = (alias_scope(old), alias_scope(new));
        for ((.., from), (.., to)) in renamed_aliases(&old_declared, &old_names, &new_declared, &new_names) {
            result.push(AliasRename { statement, old: from, new: to });
        }
    }
    result
}

/// Describes an edit to the tokens a node owns itself: `Remove 'NOT NULL' from column_definition`.
/// `None` when those are the same, or the edit is not one run of tokens.
pub(crate) fn own_token_edit(
    old: &SemanticNode,
    new: &SemanticNode,
    old_source: &str,
    new_source: &str,
) -> Option<String> {
    let old_own = Text::new(old_source).own_tokens(old)?;
    let new_own = Text::new(new_source).own_tokens(new)?;
    if old_own.len() != new_own.len() {
        return None;
    }
    let mut edits = old_own.iter().zip(&new_own).filter(|(a, b)| a != b);
    let (a, b) = edits.next()?;
    if edits.next().is_some() {
        return None;
    }
    Some(crate::unparsed_text::describe_edit(a, b, new))
}

#[cfg(test)]
mod tests {
    use super::tokens;

    #[test]
    fn tokens_ignore_case_layout_and_comments_but_not_quotes() {
        let all = |s: &str| tokens(s).expect("closed");
        assert_eq!(all("select /* x */ From\n-- y\n t;"), ["SELECT", "FROM", "T"]);
        assert_eq!(all("'It''s' \"A\" [B c] `D`"), ["'It'", "'s'", "\"A\"", "[B c]", "`D`"]);
        assert_eq!(all("'-- a' \"/* b */\""), ["'-- a'", "\"/* b */\""]);
        assert_eq!(all("é_1 <> ß"), ["É_1", "<", ">", "SS"]);
        assert!(tokens("/* open").is_none());
        assert!(tokens("'open").is_none());
        assert_eq!(all(""), Vec::<String>::new());
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "sql_spelling_source_tests.rs"]
mod sql_spelling_source_tests;
