//! Text beside a nested tag in HTML (buchochelliq-labs/intentumdiff-html-parser#4).
//!
//! The HTML component gives text no node. Core added a `text` child only to an element without
//! child elements, so an edit of `Hello` in `<p>Hello <b>world</b></p>` was served as style-only,
//! and so was any text of an element that the grammar nests, such as `<option>a<option>b`.
use crate::*;
use serde_json::Value;

fn diff(old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join("html_parser.wasm");
    assert!(parser.is_file(), "html_parser.wasm missing: {}", parser.display());
    native_wasm_single_diff("html", parser.to_str().unwrap(), old, new, "doc.html", "doc.html", "{}", None)
        .expect("wasm diff")
}

/// The source text a node's position points at.
fn slice<'a>(source: &'a str, node: &Value) -> &'a str {
    let at = |line: &str, col: &str| {
        let position = |key: &str| node["position"][key].as_u64().unwrap() as usize;
        source.split_inclusive('\n').take(position(line)).map(str::len).sum::<usize>() + position(col)
    };
    &source[at("start_line", "start_col")..at("end_line", "end_col")]
}

#[test]
fn an_edit_of_text_beside_a_tag_is_one_update_of_that_text() {
    for (template, old_text, new_text) in [
        ("<p>@ <b>world</b></p>\n", "Hello", "Goodbye"),
        ("<p>Hello <b>world</b> @</p>\n", "today", "tomorrow"),
        ("<p>a <b>x</b> @ <i>y</i> c</p>\n", "b", "B"),
        ("<p>caf\u{e9} <b>\u{e9}</b> @</p>\n", "\u{fc}", "\u{f6}"),
        ("<p>x</p>\r\n<p>a <b>b</b> @</p>\r\n", "c", "d"),
        ("<ul>\n  <li>\n    @\n    <ul><li>x</li></ul>\n  </li>\n</ul>\n", "one", "two"),
        ("<!doctype html>\n<html><body>@<p>x</p></body></html>\n", "top", "top2"),
        // Outside every element.
        ("@ <b>x</b>\n", "Hello", "Bye"),
        // The end tag is implied or missing.
        ("<p>@<b>bar</b><p>x\n", "foo", "foox"),
        ("<select><option>@<option>b</select>\n", "a", "x"),
        ("<table><thead><tr><th>@<tbody><tr><td>b</table>\n", "a", "x"),
        ("<div>@<span>bar\n", "foo", "foox"),
        ("<div>@<div>b</div>\n", "a", "c"),
        ("<div>@<b>k</b><p>b\n", "a", "c"),
        // `<` that opens no tag, and a character reference, are text.
        ("<p>@ <b>x</b></p>\n", "a &amp; b", "a &lt; b"),
    ] {
        let (old, new) = (template.replace('@', old_text), template.replace('@', new_text));
        let d = diff(&old, &new);
        assert_eq!(d["has_semantic_changes"], true, "{old:?}: {d}");
        let changes = d["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{old:?}: {d}");
        assert_eq!(changes[0]["change_type"], "MODIFICATION", "{old:?}: {d}");
        for (source, node, text) in
            [(&old, &changes[0]["old_node"], old_text), (&new, &changes[0]["new_node"], new_text)]
        {
            assert_eq!(node["node_type"], "text", "{old:?}: {d}");
            assert_eq!(node["label"], text, "{old:?}: {d}");
            assert_eq!(slice(source, node), text, "{old:?}: {d}");
        }
    }
}

#[test]
fn text_that_comes_or_goes_beside_a_tag_is_reported() {
    let (with, without) = ("<p>a <b>x</b> b</p>\n", "<p><b>x</b> b</p>\n");
    for (old, new, kind) in [(with, without, "DELETION"), (without, with, "ADDITION")] {
        let d = diff(old, new);
        let changes = d["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{d}");
        assert_eq!(changes[0]["change_type"], kind, "{d}");
    }
}

#[test]
fn layout_and_comments_beside_a_tag_are_not_changes() {
    for (a, b) in [
        ("<div>text <b>x</b></div>\n", "<div>\n  text\n  <b>x</b>\n</div>\n"),
        ("<p>a  long line <b>x</b></p>\n", "<p>a\n  long line <b>x</b></p>\n"),
        ("<p>a <!-- c --> b <b>x</b></p>\n", "<p>a <!-- d --> b <b>x</b></p>\n"),
        ("<div><b>x</b></div>\n", "<div>\n  <b>x</b>\n</div>\n"),
        ("<p>a</p>\n<p>b</p>\n", "<p>a</p>\n\n\n<p>b</p>\n"),
    ] {
        for (old, new) in [(a, b), (b, a), (a, a)] {
            let d = diff(old, new);
            assert_eq!(d["is_fallback"], false, "{old:?} -> {new:?}: {d}");
            assert_eq!(d["has_semantic_changes"], false, "{old:?} -> {new:?}: {d}");
        }
    }
}
