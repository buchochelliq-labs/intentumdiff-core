//! Trees that nest deeper than the engine reads.
//!
//! `serde_json` reads 128 levels, and a tree has two for each node. A string put together from
//! seventy parts, or a chain of forty calls, nests deeper than that, and the whole file could not
//! be reviewed. Here the parts below a depth are written as one leaf that holds their source text.
//! An edit there is reported at that leaf, and the rest of the file is read as before.
use crate::{opaque_payload::span_at, unparsed_text, SemanticNode};
use serde::Deserialize;

/// Levels of JSON that a tree may have as it is. The passes that follow add some, and so does the
/// review that a tree is part of.
const PLAIN_LEVELS: usize = 112;
/// The depth, in nodes, at which a deeper tree is cut.
const CUT: usize = 48;
/// A parser that nests deeper than this is not believed.
const MOST_LEVELS: usize = 8_192;
/// Enough for `MOST_LEVELS` in a build without optimization. Only what is used takes memory.
const STACK: usize = 128 * 1024 * 1024;

/// The most objects and lists that are open at once.
fn levels(json: &str) -> usize {
    let (mut depth, mut most, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for byte in json.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'[' | b'{' => {
                depth += 1;
                most = most.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    most
}

pub(crate) fn bounded(tree_json: String, source: &str, language: &str) -> Result<String, String> {
    let levels = levels(&tree_json);
    if levels <= PLAIN_LEVELS {
        return Ok(tree_json);
    }
    if levels > MOST_LEVELS {
        return Err(format!("the syntax tree nests {levels} levels deep (limit {MOST_LEVELS})"));
    }
    // Reading and dropping a tree recurse, and the stack of the caller can be small.
    std::thread::scope(|scope| {
        let cut = || {
            let mut reader = serde_json::Deserializer::from_str(&tree_json);
            reader.disable_recursion_limit();
            let mut tree = SemanticNode::deserialize(&mut reader).map_err(|error| format!("deep tree: {error}"))?;
            cut_below(&mut tree, CUT, source, &crate::rust_line_offsets(source), language);
            serde_json::to_string(&tree).map_err(|error| format!("deep tree: {error}"))
        };
        let thread = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, cut);
        thread.map_err(|error| format!("deep tree: {error}"))?.join().map_err(|_| "deep tree: not read".to_owned())?
    })
}

/// The hash of the parser stays: it still says whether anything below changed.
fn cut_below(node: &mut SemanticNode, room: usize, source: &str, lines: &[usize], language: &str) {
    if room > 0 {
        node.children.iter_mut().for_each(|child| cut_below(child, room - 1, source, lines, language));
    } else if !node.children.is_empty() {
        if let Some((from, to)) = span_at(node, source, lines) {
            node.label = unparsed_text::on_one_line(&source[from..to], language);
            node.children = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `x+x+…`, whose tree nests once for each sign.
    fn sum(parts: usize) -> (String, String) {
        let node = |kind: &str, id: &str, end: usize, children: &str| format!(
            "{{\"id\":\"{id}\",\"node_type\":\"{kind}\",\"label\":\"{kind}\",\"structural_hash\":\"{end}\",\"position\":\
{{\"start_line\":0,\"start_col\":0,\"end_line\":0,\"end_col\":{end}}},\"children\":[{children}]}}");
        let mut tree = node("x", "0", 1, "");
        for part in 1..parts {
            tree = node("sum", &format!("0.{part}"), 2 * part + 1, &tree);
        }
        (vec!["x"; parts].join("+"), tree)
    }

    #[test]
    fn a_deep_tree_keeps_its_text_and_can_be_read() {
        let (source, json) = sum(400);
        assert!(serde_json::from_str::<SemanticNode>(&json).is_err());
        let tree: SemanticNode = serde_json::from_str(&bounded(json, &source, "java").expect("cut")).expect("read");
        let deepest = tree.descendants().into_iter().last().expect("leaf");
        assert_eq!(deepest.label.matches('x').count(), 400 - CUT);
        assert_eq!(deepest.structural_hash, (2 * (400 - CUT) - 1).to_string());
    }

    #[test]
    fn other_trees_are_not_touched_and_absurd_ones_are_refused() {
        let (source, json) = sum(50);
        assert_eq!(bounded(json.clone(), &source, "java"), Ok(json));
        let (source, json) = sum(5_000);
        assert!(bounded(json, &source, "java").is_err());
        assert_eq!(levels(r#"{"a":"[[\"[["}"#), 1);
    }
}
