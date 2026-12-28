//! Wasm-route regressions for issue #275: Markdown/MDX ATX headings. The parsers emit the
//! heading text as the `atx_heading` label without its level, and keep any optional closing
//! `#` sequence in that label. Core derives both facts from the heading's source span.
use crate::*;
use serde_json::Value;

fn diff(parser: &str, language: &str, filename: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(parser);
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, filename, filename, "{}", None)
        .expect("wasm diff")
}

fn md(old: &str, new: &str) -> Value {
    diff("markdown_parser.wasm", "markdown", "doc.md", old, new)
}

fn mdx(old: &str, new: &str) -> Value {
    diff("mdx_parser.wasm", "mdx", "doc.mdx", old, new)
}

fn assert_semantic(d: &Value, what: &str) {
    assert_eq!(d["is_fallback"], false, "{what}: {d}");
    assert_ne!(d["is_style_only"], true, "{what}: served as style-only: {d}");
    assert_eq!(d["has_semantic_changes"], true, "{what}: {d}");
    assert!(!d["changes"].as_array().unwrap().is_empty(), "{what}: no changes: {d}");
}

fn assert_no_semantic(d: &Value, what: &str) {
    assert_eq!(d["is_fallback"], false, "{what}: {d}");
    assert_eq!(d["has_semantic_changes"], false, "{what}: {d}");
    assert!(d["changes"].as_array().unwrap().is_empty(), "{what}: unexpected changes: {d}");
}

#[test]
fn atx_heading_level_change_is_semantic_not_style() {
    for (old, new) in [("# Guide\n", "## Guide\n"), ("#\tFoo\n", "##\tFoo\n")] {
        for (a, b) in [(old, new), (new, old)] {
            assert_semantic(&md(a, b), &format!("markdown {a:?} -> {b:?}"));
        }
    }
}

#[test]
fn mdx_atx_heading_level_change_is_semantic_not_style() {
    for (a, b) in [("# hi!\n", "## hi!\n"), ("## hi!\n", "# hi!\n")] {
        assert_semantic(&mdx(a, b), &format!("mdx {a:?} -> {b:?}"));
    }
}

#[test]
fn atx_heading_optional_closing_sequence_is_not_a_rename() {
    for (a, b) in [
        ("# Guide\n", "# Guide #\n"),
        ("# Guide #\n", "# Guide\n"),
        ("## Guide\n", "## Guide ###   \n"),
        ("# Guide\n", "# Guide\t##\n"),
    ] {
        assert_no_semantic(&md(a, b), &format!("markdown {a:?} -> {b:?}"));
    }
    for (a, b) in [("# hi!", "# hi! #"), ("# hi! #", "# hi!")] {
        assert_no_semantic(&mdx(a, b), &format!("mdx {a:?} -> {b:?}"));
    }
}

#[test]
fn atx_heading_text_changes_stay_semantic() {
    for (a, b) in [
        ("# Guide\n", "# Manual\n"),
        // No space before the hashes: `#` is heading content per CommonMark.
        ("# foo#\n", "# foo\n"),
        // Escaped closing hash is literal heading content.
        ("# foo\n", "# foo \\#\n"),
        // Closing sequence removal combined with a real text edit.
        ("# Guide #\n", "# Manual\n"),
    ] {
        assert_semantic(&md(a, b), &format!("markdown {a:?} -> {b:?}"));
    }
    assert_semantic(&mdx("# hi!", "# bye!"), "mdx text change");
}

/// The binding chains `enrich_node_facts` before `finalize_review`; the native review enriches
/// only after normalising. Both orders must give identical output: the heading-level leaf
/// (#275) and rebuilt code blocks (#274) change `child_count`, and stale facts from the earlier
/// enrichment must not survive normalisation (found by the Python migration-parity gate).
#[test]
fn finalize_output_does_not_depend_on_fact_enrichment_order() {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let staged = tempfile::tempdir().expect("isolated parser staging");
    for name in ["markdown_parser.wasm", "mdx_parser.wasm"] {
        std::fs::copy(std::path::Path::new(&wasm).join(name), staged.path().join(name))
            .expect("copy exact verified parser bytes");
    }
    std::fs::write(
        staged.path().join("parser_manifest.json"),
        serde_json::json!({
            "schema_version": 1,
            "parsers": {
                "markdown": {"plugin_id": "markdown", "wasm": "markdown_parser.wasm", "extensions": [".md"]},
                "mdx": {"plugin_id": "mdx", "wasm": "mdx_parser.wasm", "extensions": [".mdx"]}
            },
            "extension_index": {".md": "markdown", ".mdx": "mdx"}
        })
        .to_string(),
    )
    .expect("test-only manifest for already-pinned components");
    let dir = staged.path().to_str().expect("UTF-8 fixture path");
    let doc = "# Getting Started\n\nWelcome.\n\n## Installation ##\n\n```bash\nnpm install x\n```\n\n    indented\n";
    for (filename, language) in [("doc.md", "markdown"), ("doc.mdx", "mdx")] {
        let tree = |content: &str| -> String {
            let parsed: Value = serde_json::from_str(&parse_to_tree(filename, content, "{}", dir).expect("parse"))
                .expect("parse JSON");
            parsed["tree"].to_string()
        };
        let enriched = |tree_json: &str| -> String {
            let mut node: SemanticNode = serde_json::from_str(tree_json).expect("tree");
            enrich_tree_facts(&mut node);
            serde_json::to_string(&node).expect("tree JSON")
        };
        for (old, new) in [("", doc), (doc, &doc.replace("## Installation", "### Installation")[..])] {
            let (old_tree, new_tree) = (tree(old), tree(new));
            let raw = finalize_review_impl(&old_tree, &new_tree, old, new, language, "{}").expect("finalize");
            let pre = finalize_review_impl(&enriched(&old_tree), &enriched(&new_tree), old, new, language, "{}")
                .expect("finalize pre-enriched");
            let (raw, pre): (Value, Value) = (serde_json::from_str(&raw).unwrap(), serde_json::from_str(&pre).unwrap());
            assert_eq!(raw["changes"], pre["changes"], "{language}: enrichment order changed the output");
            assert_eq!(raw["change_groups"], pre["change_groups"], "{language}");
            assert!(raw["changes"].to_string().contains("heading_level"), "{language}: {raw}");
        }
    }
}

/// markdown-parser#4: a Markdown section is labelled by its heading text, so retitling it is a
/// content change, reported the way LaTeX and AsciiDoc retitles are (core #166): a MODIFICATION
/// of the section title in a meaningful group, never a REFACTORING / RENAME_SYMBOL, which
/// claims the edit preserves content. ATX and setext headings behave the same.
#[test]
fn heading_text_edit_is_a_content_change_not_a_section_rename() {
    for (old, new) in [
        ("# Foo\n", "# Foox\n"),
        ("# Foo\n\nText.\n", "# Foox\n\nText.\n"),
        ("## Foo ##\n\nText.\n", "## Foox ##\n\nText.\n"),
        ("Foo\n---\n\nText.\n", "Foox\n---\n\nText.\n"),
        ("Foo\n===\n\nText.\n", "Foox\n===\n\nText.\n"),
    ] {
        let d = md(old, new);
        assert_semantic(&d, &format!("{old:?} -> {new:?}"));
        let changes = d["changes"].as_array().unwrap();
        assert!(!changes.iter().any(|c| c["change_type"] == "REFACTORING"), "{old:?}: {d}");
        let retitle = changes.iter().find(|c| c["change_type"] == "MODIFICATION"
            && c["old_node"]["label"] == "Foo" && c["new_node"]["label"] == "Foox"
            && c["description"].as_str().unwrap().contains("title"));
        let retitle = retitle.unwrap_or_else(|| panic!("{old:?}: no section-title change: {d}"));
        // The reported change covers the edited heading line.
        assert_eq!(retitle["new_node"]["position"]["start_line"], 0, "{old:?}: {retitle}");
        let groups = d["change_groups"].as_array().unwrap();
        assert!(groups.iter().any(|g| g["kind"] == "MEANINGFUL_CHANGE"), "{old:?}: {d}");
        assert!(!groups.iter().any(|g| g["kind"] == "REFACTORING"), "{old:?}: {d}");
    }
}

/// The setext underline carries the level (`=` 1, `-` 2) exactly as the ATX opening sequence
/// does, so swapping it is a heading-level change; re-drawing it at another length is not.
#[test]
fn setext_heading_level_change_is_semantic_but_underline_length_is_not() {
    for (old, new) in [("Foo\n===\n\nText.\n", "Foo\n---\n\nText.\n"), ("Foo\nbar\n===\n", "Foo\nbar\n---\n")] {
        for (a, b) in [(old, new), (new, old)] {
            let d = md(a, b);
            assert_semantic(&d, &format!("{a:?} -> {b:?}"));
            assert!(d["changes"].to_string().contains("heading_level"), "{a:?} -> {b:?}: {d}");
        }
    }
    for (a, b) in [("Foo\n===\n\nText.\n", "Foo\n=======\n\nText.\n"), ("Foo\n---\n", "Foo\n---   \n")] {
        assert_no_semantic(&md(a, b), &format!("{a:?} -> {b:?}"));
    }
}

/// core #55: a section that was retitled and edited reads as both, not as one deleted and one added.
#[test]
fn a_retitled_section_keeps_the_edits_below_it() {
    let body = "alpha beta gamma delta\n\nThe second paragraph stays the same.\n";
    let edited = body.replace("delta", "omega");
    let edit = "Update paragraph('alpha beta gamma delta') -> paragraph('alpha beta gamma omega')";
    let title = "Change section title 'Old' -> 'New'";
    let descriptions = |d: &Value| -> Vec<String> {
        let mut out: Vec<String> = d["changes"].as_array().unwrap().iter()
            .map(|c| c["description"].as_str().unwrap().to_owned()).collect();
        out.sort();
        out
    };
    for (old, new) in [
        (format!("# Old\n\n{body}"), format!("# New\n\n{edited}")),
        (format!("Old\n===\n\n{body}"), format!("New\n===\n\n{edited}")),
        (format!("# T\n\n## Old\n\n{body}\n## Z\n\nzz\n"), format!("# T\n\n## New\n\n{edited}\n## Z\n\nzz\n")),
        (format!("# Old\n\nSome words of an intro.\n\n## Child\n\n{body}"),
         format!("# New\n\nSome words of an intro.\n\n## Child\n\n{edited}")),
    ] {
        let d = md(&old, &new);
        assert_eq!(descriptions(&d), [title, edit], "{old:?}: {d}");
    }
    // A section moved as well is still the same section.
    let d = md(&format!("# T\n\n## Old\n\n{body}\n## Z\n\nzz yy xx\n"), &format!("# T\n\n## Z\n\nzz yy xx\n\n## New\n\n{edited}"));
    assert!(descriptions(&d).iter().any(|x| x == title) && descriptions(&d).iter().any(|x| x == edit), "{d}");
}

#[test]
fn a_section_with_other_text_is_not_called_retitled() {
    for (old, new) in [
        // Nothing in common.
        ("# T\n\n## Old\n\nabout cats and dogs\n", "# T\n\n## New\n\nquantum physics lecture\n"),
        // Either of two could be it.
        ("# T\n\n## A\n\nsame body here\n\n## B\n\nsame body here\n",
         "# T\n\n## C\n\nsame body here now\n\n## D\n\nsame body here now\n"),
    ] {
        let d = md(old, new);
        let kinds: Vec<_> = d["changes"].as_array().unwrap().iter().map(|c| c["change_type"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"DELETION") && kinds.contains(&"ADDITION") && !kinds.contains(&"MODIFICATION"), "{old:?}: {d}");
    }
}
