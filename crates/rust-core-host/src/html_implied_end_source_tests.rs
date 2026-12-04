//! Text inside an HTML element whose end tag was omitted (buchochelliq-labs/intentumdiff-html-parser#4).
//!
//! The HTML component ends such an element's span where tree construction implied its end
//! tag (`<p>foo<p>bar`, `<li>a`, `<td>x<td>y`), so the span holds no `</tag>`. Core used to
//! build the synthetic `text` child only from an explicit end tag, so editing that text was
//! served as style-only. The text must be reported exactly as for the explicitly closed form.
use crate::*;
use serde_json::Value;

fn diff(old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join("html_parser.wasm");
    assert!(parser.is_file(), "html_parser.wasm missing: {}", parser.display());
    native_wasm_single_diff("html", parser.to_str().unwrap(), old, new, "doc.html", "doc.html", "{}", None)
        .expect("wasm diff")
}

/// Byte offset of a 0-based (line, col) position.
fn offset(source: &str, position: &Value) -> usize {
    let line = position["start_line"].as_u64().unwrap() as usize;
    let col = position["start_col"].as_u64().unwrap() as usize;
    source.split_inclusive('\n').take(line).map(str::len).sum::<usize>() + col
}

#[test]
fn implied_end_element_text_edit_is_a_text_modification_at_the_edit() {
    // (old, new, old text, new text, byte offset of the text in both sources)
    let cases = [
        ("<p>foo<p>bar\n", "<p>foox<p>bar\n", "foo", "foox", 3),
        ("<p>foo<p>bar\n", "<p>foo<p>baz\n", "bar", "baz", 9),
        ("<li>a\n", "<li>ax\n", "a", "ax", 4),
        ("<ul><li>a<li>b</ul>\n", "<ul><li>a<li>bc</ul>\n", "b", "bc", 13),
        ("<table><tr><td>x<td>y</table>\n", "<table><tr><td>x<td>yy</table>\n", "y", "yy", 20),
        ("<dl><dt>t<dd>d</dl>\n", "<dl><dt>t<dd>e</dl>\n", "d", "e", 13),
        ("<select><option>a<option>b</select>\n", "<select><option>a<option>c</select>\n", "b", "c", 25),
        ("<ul>\n  <li>one\n  <li>two\n</ul>\n", "<ul>\n  <li>one\n  <li>three\n</ul>\n", "two", "three", 21),
    ];
    for (old, new, old_text, new_text, at) in cases {
        let d = diff(old, new);
        assert_eq!(d["is_fallback"], false, "{old:?} -> {new:?}: {d}");
        assert_ne!(d["is_style_only"], true, "{old:?} -> {new:?} served as style-only: {d}");
        assert_eq!(d["has_semantic_changes"], true, "{old:?} -> {new:?}: {d}");
        let changes = d["changes"].as_array().unwrap();
        let text_edit = changes.iter().find(|c| {
            c["change_type"] == "MODIFICATION"
                && c["old_node"]["node_type"] == "text"
                && c["old_node"]["label"] == old_text
                && c["new_node"]["label"] == new_text
        });
        let text_edit = text_edit.unwrap_or_else(|| panic!("{old:?} -> {new:?}: no text MODIFICATION: {d}"));
        // Located at the edited bytes, not at the element start.
        assert_eq!(offset(old, &text_edit["old_node"]["position"]), at, "{old:?}: {text_edit}");
        assert_eq!(offset(new, &text_edit["new_node"]["position"]), at, "{new:?}: {text_edit}");
    }
}

#[test]
fn implied_end_and_explicit_end_report_the_same_text_change() {
    for (implied, explicit) in [
        (("<p>foo<p>bar\n", "<p>foox<p>bar\n"), ("<p>foo</p><p>bar</p>\n", "<p>foox</p><p>bar</p>\n")),
        (("<li>a\n", "<li>ax\n"), ("<li>a</li>\n", "<li>ax</li>\n")),
    ] {
        let summary = |d: &Value| -> Vec<(Value, Value, Value)> {
            d["changes"].as_array().unwrap().iter()
                .map(|c| (c["change_type"].clone(), c["old_node"]["label"].clone(), c["new_node"]["label"].clone()))
                .collect()
        };
        let (a, b) = (diff(implied.0, implied.1), diff(explicit.0, explicit.1));
        assert_eq!(summary(&a), summary(&b), "implied {a}\nexplicit {b}");
    }
}

#[test]
fn implied_end_element_layout_stays_style_only() {
    let cases = [
        // Collapsible whitespace inside an implied-end element is layout, as with `</p>`.
        ("<p>a b<p>c\n", "<p>a  b<p>c\n"),
        ("<ul>\n  <li>a\n  <li>b\n</ul>\n", "<ul>\n    <li>a\n    <li>b\n</ul>\n"),
        // Omitting an optional end tag does not change the document's text.
        ("<p>foo</p><p>bar</p>\n", "<p>foo<p>bar</p>\n"),
    ];
    for (old, new) in cases {
        for (a, b) in [(old, new), (new, old)] {
            let d = diff(a, b);
            assert_eq!(d["is_fallback"], false, "{a:?} -> {b:?}: {d}");
            assert_eq!(d["has_semantic_changes"], false, "{a:?} -> {b:?}: {d}");
        }
    }
}
