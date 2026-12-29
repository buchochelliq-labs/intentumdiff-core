//! An equal parser hash is evidence only for what the parser hashed.
//!
//! Parsers walk the *named* nodes of their grammar, so a token without a name reaches neither the
//! tree nor the hash: the `from` of `yield from a`, the second `:` of `a[1::2]`, the `*` of
//! `except*`, the comma of `y[1,]`. Two programs that differ in one of them had equal trees, and
//! equal trees were taken as proof that only the formatting changed.
//!
//! The text of such a token still lies in the source between the children of its node. Before
//! matching, [`separate`] looks for nodes that share a hash although their own tokens differ and
//! gives them different hashes, so the ordinary edit script reports them. [`same`] is the check
//! that every claim of equivalence has to pass.
use std::collections::{HashMap, HashSet};

use crate::opaque_payload::{configured_language, normalized_tokens, own_gaps, span_at};
use crate::operator_tokens::hash_with_operator;
use crate::{unparsed_text, SemanticNode};

/// Whether the hashes of this language (for SQL, core's own) already cover the text that no node
/// holds, or its nodes hold every value, so that what is left between them is spelling. In markup
/// that is the closing tag, which may be left out (`<li>`), and the quotes of an attribute. In a
/// PO file it is how a message is split into strings: `"a" "b"` is `"ab"`.
fn hash_is_complete(language: &str) -> bool {
    crate::sql_spelling::applies(language)
        || matches!(language, "tsql" | "dbt-sql" | "html" | "xml" | "po")
        || (unparsed_text::covers_own_text(language) && !unparsed_text::hash_leaves_out_text(language))
}

/// The text that a node owns itself, and whether two such texts mean the same.
struct Own(Vec<String>);

impl Own {
    fn of(node: &SemanticNode, source: &str, lines: &[usize], language: &str) -> Option<Self> {
        own_gaps(node, source, lines, language).map(Self)
    }

    fn means(&self, other: &Self, nodes: (&SemanticNode, &SemanticNode), language: &str) -> bool {
        if self.0 == other.0 {
            return true;
        }
        if configured_language(language) {
            if let (Some(a), Some(b)) =
                (normalized_tokens(&self.0, nodes.0, language), normalized_tokens(&other.0, nodes.1, language))
            {
                return a == b;
            }
        }
        // No token rules for this text or language: the words have to be the same.
        unparsed_text::same_gaps(&self.0, &other.0, language)
    }
}

/// Whether two trees also agree in the tokens that their hashes leave out. A node without a usable
/// span has no text to compare; its hash stays the only evidence.
/// *separated*: the hashes come from [`separate`] and cover those tokens already.
pub(crate) fn same(old: &SemanticNode, new: &SemanticNode, sources: (&str, &str, &str), separated: bool) -> bool {
    let (old_source, new_source, language) = sources;
    if old_source == new_source || hash_is_complete(language) {
        return true;
    }
    if language == "python" {
        // The grammar is at hand, so its own token stream decides.
        let tokens = crate::live_server::python_significant_tokens;
        if let (Ok(a), Ok(b)) = (tokens(old_source), tokens(new_source)) {
            return a == b;
        }
    }
    same_below(old, new, sources, &Lines::of(sources, separated))
}

/// The line offsets of both sources, for a caller that asks about many nodes of them. `None` when
/// [`separate`] has read them already.
pub(crate) struct Lines(Option<(Vec<usize>, Vec<usize>)>);

impl Lines {
    pub(crate) fn of((old, new, _): (&str, &str, &str), separated: bool) -> Self {
        Self((!separated).then(|| (crate::rust_line_offsets(old), crate::rust_line_offsets(new))))
    }
}

/// As [`same`], for two nodes inside their files.
pub(crate) fn same_below(
    old: &SemanticNode,
    new: &SemanticNode,
    sources: (&str, &str, &str),
    lines: &Lines,
) -> bool {
    let (old_source, new_source, language) = sources;
    let Some((old_lines, new_lines)) = lines.0.as_ref().filter(|_| !hash_is_complete(language)) else {
        return true;
    };
    fn walk(
        old: &SemanticNode,
        new: &SemanticNode,
        a: (&str, &[usize]),
        b: (&str, &[usize]),
        language: &str,
    ) -> bool {
        // Equal hashes with another shape: the parser declared an order meaningless.
        if old.children.len() != new.children.len() {
            return true;
        }
        let own = Own::of(old, a.0, a.1, language).zip(Own::of(new, b.0, b.1, language));
        own.is_none_or(|(x, y)| x.means(&y, (old, new), language))
            && old.children.iter().zip(&new.children).all(|(x, y)| walk(x, y, a, b, language))
    }
    walk(old, new, (old_source, old_lines), (new_source, new_lines), language)
}

/// Gives nodes that share a hash, but not the meaning of their own tokens, different hashes, and
/// their ancestors with them. All other hashes stay as the parser made them.
pub(crate) fn separate(
    old: &mut SemanticNode,
    new: &mut SemanticNode,
    old_source: &str,
    new_source: &str,
    language: &str,
) {
    if old_source == new_source || hash_is_complete(language) {
        return;
    }
    let (old_lines, new_lines) = (crate::rust_line_offsets(old_source), crate::rust_line_offsets(new_source));
    let sides = [(&*old, old_source, &old_lines[..]), (&*new, new_source, &new_lines[..])];

    // Nodes of one hash whose text is the same to the byte cannot differ in a token. The others
    // are few in an ordinary edit, and only they are read closely.
    let mut first: HashMap<&str, &str> = HashMap::new();
    let mut varied: HashSet<&str> = HashSet::new();
    for (tree, source, lines) in sides {
        for node in std::iter::once(tree).chain(tree.descendants()) {
            let Some((start, end)) = span_at(node, source, lines) else { continue };
            let text = &source[start..end];
            if *first.entry(&node.structural_hash).or_insert(text) != text {
                varied.insert(&node.structural_hash);
            }
        }
    }
    if varied.is_empty() {
        return;
    }
    let mut meanings: HashMap<&str, Vec<(Own, &SemanticNode)>> = HashMap::new();
    let mut chosen: [HashMap<&str, usize>; 2] = Default::default();
    for (side, (tree, source, lines)) in sides.into_iter().enumerate() {
        for node in std::iter::once(tree).chain(tree.descendants()) {
            if !varied.contains(node.structural_hash.as_str()) {
                continue;
            }
            let Some(own) = Own::of(node, source, lines, language) else { continue };
            let known = meanings.entry(&node.structural_hash).or_default();
            let at = known.iter().position(|(other, like)| own.means(other, (node, like), language));
            chosen[side].insert(&node.id, at.unwrap_or(known.len()));
            if at.is_none() {
                known.push((own, node));
            }
        }
    }
    let salts: [HashMap<String, String>; 2] = [0, 1].map(|side: usize| {
        let tree = sides[side].0;
        let nodes = std::iter::once(tree).chain(tree.descendants());
        nodes
            .filter_map(|node| {
                let known = meanings.get(node.structural_hash.as_str()).filter(|known| known.len() > 1)?;
                let at = *chosen[side].get(node.id.as_str())?;
                Some((node.id.clone(), known[at].0 .0.join("\u{1f}")))
            })
            .collect()
    });
    if salts.iter().all(HashMap::is_empty) {
        return;
    }
    let [old_salts, new_salts] = salts;
    rehash(old, &old_salts);
    rehash(new, &new_salts);
}

fn rehash(node: &mut SemanticNode, salts: &HashMap<String, String>) -> bool {
    let below = node.children.iter_mut().fold(false, |any, child| rehash(child, salts) || any);
    let own = salts.get(&node.id);
    if !below && own.is_none() {
        return false;
    }
    let hashes: Vec<&str> = node.children.iter().map(|child| child.structural_hash.as_str()).collect();
    node.structural_hash = hash_with_operator(&node.structural_hash, own.map_or("", String::as_str), &hashes);
    true
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "dropped_token_source_tests.rs"]
mod dropped_token_source_tests;
