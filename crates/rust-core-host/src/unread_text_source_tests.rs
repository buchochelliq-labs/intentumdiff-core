//! Edits of text that a parser gives no node, or no text, through the real parsers: a table cell
//! in Markdown, a file that the grammar cannot read, the place where an element ends.
use crate::*;
use serde_json::Value;

fn diff(language: &str, component: &str, file: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None)
        .unwrap_or_else(|error| panic!("{file}: {error}"))
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|change| change["description"].as_str().unwrap()).collect()
}

/// Reported in both directions, and naming *what* in the first.
fn reported(language: &str, file: &str, old: &str, new: &str, what: &[&str]) {
    for (old, new, what) in [(old, new, what), (new, old, &[])] {
        let diff = diff(language, language, file, old, new);
        let found = descriptions(&diff);
        assert_eq!(diff["completeness"], "complete", "{file}: {old:?} -> {new:?}: {diff}");
        assert_eq!(diff["has_semantic_changes"], true, "{file}: {old:?} -> {new:?}");
        assert!(what.iter().all(|part| found.iter().any(|text| text.contains(part))), "{what:?} in {found:?}");
    }
}

fn equivalent(language: &str, component: &str, file: &str, old: &str, new: &str) {
    for (old, new) in [(old, new), (new, old)] {
        let diff = diff(language, component, file, old, new);
        assert_eq!(diff["completeness"], "equivalent", "{file}: {old:?} -> {new:?}: {:?}", descriptions(&diff));
        assert_eq!(diff["has_semantic_changes"], false, "{file}: {old:?} -> {new:?}");
    }
}

#[test]
fn markdown_text_without_a_label_is_not_only_spelling() {
    let page = "# T\n\n| a | b |\n|---|---|\n| x | 1 |\n| y | 2 |\n\n- [ ] do\n\n<img src=\"a\">\n\n[l]: http://x \"t\"\n";
    for (from, to) in [
        ("| x |", "| z |"),
        ("| a |", "| z |"),
        ("| 2 |", "| 3 |"),
        ("| x | 1 |\n| y | 2 |", "| y | 2 |\n| x | 1 |"),
        ("|---|---|", "|---|--:|"),
        ("[ ]", "[x]"),
        ("src=\"a\"", "src=\"b\""),
        ("http://x", "http://z"),
        ("\"t\"", "\"z\""),
    ] {
        assert!(page.contains(from));
        reported("markdown", "a.md", page, &page.replace(from, to), &[]);
    }
    // Another spelling of the same page is still no change.
    let respelled = "# T #\n\na|b\n-----|-\n  x|1\ny |  2  |\n\n* [ ] do\n\n<img src=\"a\">\n\n[l]: http://x \"t\"\n";
    equivalent("markdown", "markdown", "a.md", page, respelled);
}

/// The INI grammar cannot read these files. Its parser then gives one empty node, the same for
/// any file, and `listen 80` -> `listen 81` was called equivalent.
#[test]
fn a_file_that_the_parser_cannot_read_is_compared_by_its_text() {
    let nginx = "server {\n    listen       80 default_server;\n    server_name  {{ server_hostname }};\n    root /srv/a/ ;\n    \
        client_max_body_size 64M;\n    location ~* /(?:uploads|files)/.*\\.php$ {\n        deny all;\n    }\n    \
        location / {\n        index index.php index.html index.htm;\n    }\n}\n";
    // Without this answer of the parser the test would prove nothing.
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join("ini_parser.wasm");
    let (tree, _) = run_python_wasm_process_pair(parser.to_str().unwrap(), nginx, "", "a.conf", nginx, "", "a.conf",
        100_000_000, 1_000_000, "ini").expect("an answer");
    let tree: Value = serde_json::from_str(&tree).unwrap();
    assert_eq!((&tree["children"], &tree["position"]["end_line"]), (&json!([]), &json!(0)), "{tree}");

    reported("ini", "default.conf", nginx, &nginx.replace("80", "81"), &["Change '80' to '81'"]);
    reported("ini", "default.conf", nginx, &nginx.replace("64M", "65M"), &["Change '64M' to '65M'"]);
    reported("ini", "default.conf", nginx, &nginx.replace("        deny all;\n", ""), &["Remove 'deny all"]);
    equivalent("ini", "ini", "default.conf", nginx, &nginx.replace("    ", "\t"));
}

/// The trees of these languages are flat, so only the closing tag says what is inside an element.
#[test]
fn an_element_that_ends_elsewhere_is_a_change() {
    for (language, file, open, close) in [("vue", "a.vue", "<template>\n", "</template>\n"), ("svelte", "a.svelte", "", ""), ("astro", "a.astro", "", "")] {
        let page = |body: &str| format!("{open}{body}{close}");
        let old = page("<div>\n  <p>a</p>\n  <b>c</b>\n</div>\n");
        reported(language, file, &old, &page("<div>\n  <p>a</p>\n</div>\n  <b>c</b>\n"),
            &["Move the end of 'div': other content is inside 'div' now"]);
        // Beside another edit, too.
        reported(language, file, &old, &page("<div>\n  <p>x</p>\n</div>\n  <b>c</b>\n"), &["Move the end of 'div'", "'x'"]);
        equivalent(language, language, file, &old, &page("<div><p>a</p>\n\n\n  <b>c</b></div>\n"));
    }
}

/// Two neighbours that changed places gave an "incomplete" review with nothing in it.
#[test]
fn neighbours_that_changed_places_are_a_change_of_the_order() {
    let list = |a: &str, b: &str| format!("<div>\n{a}\n{b}\n</div>\n");
    let (p, b) = ("<p>one</p>", "<b>two</b>");
    for (language, file, old, new, what) in [
        ("html", "a.html", list(p, b), list(b, p), "Reorder element('b')"),
        ("svelte", "a.svelte", list(p, b), list(b, p), "Reorder"),
        ("astro", "a.astro", list(p, b), list(b, p), "Reorder"),
        ("mdx", "a.mdx", "- one\n- two\n".into(), "- two\n- one\n".into(), "Reorder paragraph('- two')"),
        ("gitignore", ".gitignore", "a\n!b\nc\n".into(), "!b\na\nc\n".into(), "Reorder negated_pattern('!b')"),
        ("css", "a.css", "a { color: red; top: 1px }\n".into(), "a { top: 1px; color: red }\n".into(), "Reorder declaration('top')"),
        ("dockerfile", "Dockerfile", "FROM a\nRUN x\nRUN y\n".into(), "FROM a\nRUN y\nRUN x\n".into(), "Reorder run_instruction"),
        ("latex", "a.tex", "\\a{x}\n\\b{y}\n".into(), "\\b{y}\n\\a{x}\n".into(), "Reorder text("),
    ] {
        reported(language, file, &old, &new, &[what]);
    }
}

/// A property that is on the other side of a `}` belongs to another block now.
#[test]
fn a_member_that_went_to_another_parent_is_a_move() {
    let old = "domain \"D\" {\n  entity \"A\" {\n    tier = logical\n    x = 1\n  }\n}\n";
    let new = "domain \"D\" {\n  entity \"A\" {\n    tier = logical\n  }\n    x = 1\n}\n";
    for (old, new, what) in [(old, new, "Move assignment('x') to block('D')"), (new, old, "Move assignment('x') to block('D.A')")] {
        let diff = diff("mfl", "metaforge", "a.mfl", old, new);
        assert_eq!(descriptions(&diff), [what], "{diff}");
    }
}

/// HCL and Metaforge look an attribute up by its name, so its place says nothing.
#[test]
fn the_order_of_named_members_is_equivalent() {
    let hcl = |a: &str, b: &str| format!("resource \"a\" \"b\" {{\n  {a}\n  {b}\n}}\n");
    equivalent("hcl", "terraform", "a.tf", &hcl("x = 1", "y = 2"), &hcl("y = 2", "x = 1"));
    let mfl = |a: &str, b: &str| format!("entity \"A\" {{\n  {a}\n  {b}\n}}\n");
    equivalent("mfl", "metaforge", "a.mfl", &mfl("tier = logical", "x = 1"), &mfl("x = 1", "tier = logical"));
    // Of two with one name the last one counts.
    let diff = diff("mfl", "metaforge", "a.mfl", &mfl("x = 1", "x = 2"), &mfl("x = 2", "x = 1"));
    assert_ne!(diff["completeness"], "equivalent", "{diff}");
}

/// Several equal commands on a page: each was compared with the first by its letters.
#[test]
fn the_case_of_a_cmake_command_is_not_a_change() {
    let page = "message(\"a\")\nmessage (\"a\")\n  message  ( \"a\")\n";
    equivalent("cmake", "cmake", "a.cmake", page, &page.replacen("  message", "  MESSAGE", 1));
    reported("cmake", "a.cmake", page, &page.replacen("  message", "  include", 1), &["include"]);
}
