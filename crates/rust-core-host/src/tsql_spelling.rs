//! What a T-SQL node says, apart from how it is spelled (core#382).
//!
//! The T-SQL component labels every clause with its text, spelled one way, and hashes that label.
//! Two things are left for the engine: words a clause means the same without (`INNER JOIN`,
//! `ORDER BY a ASC`), and a table alias that got another name throughout its statement, which
//! changed every clause that mentions it.
use crate::sql_spelling::renamed_aliases;
use crate::*;

/// Words that can follow a table and are not its alias.
const AFTER_TABLE: &[&str] = &[
    "ON", "WITH", "WHERE", "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "OUTER", "GROUP", "ORDER",
    "HAVING", "UNION", "EXCEPT", "INTERSECT", "FOR", "OPTION", "SET", "WHEN", "USING", "PIVOT", "UNPIVOT",
    "TABLESAMPLE", "OUTPUT", "VALUES", "SELECT", "DEFAULT", "AND", "OR", "WINDOW", "HASH", "MERGE", "LOOP", "REMOTE",
];

/// The tokens of a label. Letter case is kept, because names compare by it on some servers; the
/// component has already put keywords in upper case. `None` when a quote does not close.
fn tokens(label: &str) -> Option<Vec<&str>> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '$');
    let mut result = Vec::new();
    let mut rest = label.trim_start();
    while let Some(ch) = rest.chars().next() {
        let len = if matches!(ch, '\'' | '"' | '[') {
            // A doubled quote inside is read as two pieces side by side, which compares equal
            // exactly when the text does.
            1 + rest[1..].find(if ch == '[' { ']' } else { ch })? + 1
        } else if word(ch) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else if ["<>", "!=", "<=", ">="].iter().any(|op| rest.starts_with(op)) {
            2
        } else {
            ch.len_utf8()
        };
        result.push(&rest[..len]);
        rest = rest[len..].trim_start();
    }
    Some(result)
}

fn is_name(token: &str) -> bool {
    token.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '#' | '@' | '[' | '"'))
}

/// The clause without the words it means the same without, and with one spelling of "not equal".
fn without_optional_words<'a>(node_type: &str, tokens: Vec<&'a str>) -> Vec<&'a str> {
    let mut depth = 0usize;
    let mut kept: Vec<&str> = Vec::with_capacity(tokens.len());
    for (i, &token) in tokens.iter().enumerate() {
        match token {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        let (previous, next) = (i.checked_sub(1).map(|p| tokens[p]), tokens.get(i + 1).copied());
        let optional = match token {
            // `INNER HASH JOIN` needs its `INNER`.
            "INNER" => next == Some("JOIN"),
            "OUTER" => matches!(previous, Some("LEFT" | "RIGHT" | "FULL")),
            // Ascending is the default order.
            "ASC" => node_type == "order_by_clause" && depth == 0
                && matches!(next, None | Some("," | "OFFSET" | "FOR" | "OPTION")),
            // `a AS b` is `a b`, but `CAST(a AS int)` needs its `AS`.
            "AS" => node_type == "select_item" && depth == 0 && i > 0 && i + 2 == tokens.len()
                && next.is_some_and(|name| is_name(name) || name.starts_with('\'')),
            _ => false,
        };
        if !optional {
            kept.push(if token == "<>" { "!=" } else { token });
        }
    }
    kept
}

/// Whether the token at *i* names a table alias that something is taken from: `x` in `x.a`, or
/// the target of `UPDATE x SET … FROM t x`.
fn is_alias_use(tokens: &[&str], i: usize) -> bool {
    let qualifies = tokens.get(i + 1) == Some(&".") && (i == 0 || tokens[i - 1] != ".");
    let target = i == 1 && matches!(tokens[0], "UPDATE" | "DELETE") && tokens.len() == 2;
    is_name(tokens[i]) && (qualifies || target)
}

/// The aliases a clause declares: the table, and where its alias is.
fn declarations(node_type: &str, tokens: &[&str]) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    for i in 0..tokens.len() {
        match tokens[i] {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        let start = match tokens[i] {
            "FROM" | "JOIN" | "APPLY" | "USING" => i + 1,
            "MERGE" if i == 0 => 1,
            "," if node_type == "from_clause" && depth == 0 => i + 1,
            _ if node_type == "from_clause" && i == 0 => 0,
            _ => continue,
        };
        let mut end = start;
        while tokens.get(end).is_some_and(|t| is_name(t)) {
            end += 1;
            if tokens.get(end) != Some(&".") {
                break;
            }
            // `db..t` leaves the schema out.
            while tokens.get(end) == Some(&".") {
                end += 1;
            }
        }
        if end == start || tokens[end - 1] == "." {
            continue;
        }
        let alias = end + usize::from(tokens.get(end) == Some(&"AS"));
        if tokens.get(alias).is_some_and(|t| is_name(t) && !AFTER_TABLE.contains(t)) {
            found.push((tokens[start..end].concat(), alias));
        }
    }
    found
}

/// The nodes that make up one statement, apart from the statements inside it.
fn clauses(statement: &SemanticNode) -> Vec<&SemanticNode> {
    let mut found = vec![statement];
    for child in statement.children.iter().filter(|child| !is_statement(child)) {
        found.push(child);
        found.extend(&child.children);
    }
    found
}

fn is_statement(node: &SemanticNode) -> bool {
    matches!(node.node_type.as_str(), "select_statement" | "statement") || !node.children.is_empty()
        && node.node_type != "select_clause"
}

fn statements(tree: &SemanticNode) -> Vec<&SemanticNode> {
    let mut found = Vec::new();
    let mut pending = vec![tree];
    while let Some(node) = pending.pop() {
        if is_statement(node) {
            found.push(node);
            pending.extend(node.children.iter().rev());
        }
    }
    found
}

pub(crate) struct AliasRename<'a> {
    /// Id of the old statement.
    statement: &'a str,
    pub(crate) from: String,
    pub(crate) to: String,
    /// The clauses that declare the alias.
    pub(crate) old: &'a SemanticNode,
    pub(crate) new: &'a SemanticNode,
}

/// Table aliases that have another name throughout a statement.
pub(crate) fn alias_renames<'a>(old: &'a SemanticNode, new: &'a SemanticNode) -> Vec<AliasRename<'a>> {
    /// (table, alias, clause)
    type Declared<'a> = Vec<(String, &'a str, &'a SemanticNode)>;
    fn scope(statement: &SemanticNode) -> (Declared<'_>, HashSet<&str>) {
        let (mut declared, mut names) = (Vec::new(), HashSet::new());
        for clause in clauses(statement) {
            // The clause repeats the labels of its items.
            let Some(tokens) = tokens(&clause.label).filter(|_| clause.node_type != "select_clause") else { continue };
            names.extend((0..tokens.len()).filter(|&i| is_alias_use(&tokens, i)).map(|i| tokens[i]));
            for (table, alias) in declarations(&clause.node_type, &tokens) {
                names.insert(tokens[alias]);
                declared.push((table, tokens[alias], clause));
            }
        }
        (declared, names)
    }
    let (old, new) = (statements(old), statements(new));
    if old.len() != new.len() {
        return Vec::new(); // Statements were added or removed, so position does not pair them.
    }
    let mut result = Vec::new();
    for (old, new) in old.into_iter().zip(new) {
        let ((old_declared, old_names), (new_declared, new_names)) = (scope(old), scope(new));
        for (from, to) in renamed_aliases(&old_declared, &old_names, &new_declared, &new_names) {
            result.push(AliasRename {
                statement: &old.id,
                from: from.1.to_owned(),
                to: to.1.to_owned(),
                old: from.2,
                new: to.2,
            });
        }
    }
    result
}

/// Replaces the hashes of both trees with spelling-free ones. A renamed alias hashes as its new
/// name, so only [`alias_renames`] reports it.
pub(crate) fn normalize_hashes(old: &mut SemanticNode, new: &mut SemanticNode) {
    let mut renames: HashMap<String, HashMap<String, String>> = HashMap::new();
    for rename in alias_renames(old, new) {
        renames.entry(rename.statement.to_owned()).or_default().insert(rename.from, rename.to);
    }
    let none = HashMap::new();
    normalize(old, &renames, &none);
    normalize(new, &HashMap::new(), &none);
}

fn normalize(
    node: &mut SemanticNode,
    renames: &HashMap<String, HashMap<String, String>>,
    outer: &HashMap<String, String>,
) {
    let none = HashMap::new();
    let aliases = if is_statement(node) { renames.get(&node.id).unwrap_or(&none) } else { outer };
    for child in &mut node.children {
        normalize(child, renames, aliases);
    }
    let own = match tokens(&node.label) {
        Some(tokens) => {
            let declared: Vec<usize> =
                declarations(&node.node_type, &tokens).into_iter().map(|(_, alias)| alias).collect();
            let renamed = (0..tokens.len()).map(|i| {
                let alias = is_alias_use(&tokens, i) || declared.contains(&i);
                aliases.get(tokens[i]).filter(|_| alias).map_or(tokens[i], String::as_str)
            }).collect();
            // A select clause repeats its items, which say what kind of text they are.
            let kept = without_optional_words(&node.node_type, renamed);
            let repeats = node.node_type == "select_clause" && !node.children.is_empty();
            format!("{:?}", if repeats { Vec::new() } else { kept })
        }
        None => node.label.clone(),
    };
    node.structural_hash = synthetic_structural_hash(&node.node_type, &own, &node.children);
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "tsql_spelling_source_tests.rs"]
mod tsql_spelling_source_tests;
