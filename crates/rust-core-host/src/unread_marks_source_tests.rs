//! Edits of text that is in no node, or of spaces inside a string, through the real parsers. Each
//! of these was called equivalent.
use crate::*;
use serde_json::Value;

fn diff(language: &str, file: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(format!("{language}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None)
        .unwrap_or_else(|error| panic!("{file}: {error}"))
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|change| change["description"].as_str().unwrap()).collect()
}

/// One edit of *source*: reported in both directions, and as *what* in the first.
fn reported(language: &str, file: &str, source: &str, from: &str, to: &str, what: &str) {
    assert_eq!(source.matches(from).count(), 1, "{from}");
    let edited = source.replace(from, to);
    for (old, new, what) in [(source, edited.as_str(), what), (edited.as_str(), source, "")] {
        let diff = diff(language, file, old, new);
        let found = descriptions(&diff);
        assert_eq!(diff["has_semantic_changes"], true, "{file}: {old:?} -> {new:?}: {diff}");
        assert_eq!(diff["completeness"], "complete", "{file}: {old:?} -> {new:?}");
        assert_eq!(diff["is_style_only"], false, "{file}: {old:?} -> {new:?}");
        assert!(found.iter().any(|text| text.contains(what)), "{what:?} in {found:?}");
    }
}

fn equivalent(language: &str, file: &str, source: &str, from: &str, to: &str) {
    assert_eq!(source.matches(from).count(), 1, "{from}");
    let edited = source.replace(from, to);
    for (old, new) in [(source, edited.as_str()), (edited.as_str(), source)] {
        let diff = diff(language, file, old, new);
        assert_eq!(diff["completeness"], "equivalent", "{file}: {old:?} -> {new:?}: {:?}", descriptions(&diff));
    }
}

#[test]
fn a_broken_xml_document_is_not_the_whole_one() {
    let xml = "<?xml version=\"1.0\"?>\n<a xmlns:x=\"http://x/1\">\n  <b c=\"1\">\n    <d/>\n  </b>\n</a>\n";
    for (from, to, what) in [
        ("  </b>\n", "  </b>\n  </b>\n", "to element 'a'"),
        ("</a>", "</a", "Change '</a>' to '</a'"),
        ("version=", "version", "<?xml"),
        ("http://x/1", "http://x/2", "http://x/2"),
        ("?>\n", "?>\n<?xml version=\"1.0\"?>\n", "xml"),
    ] {
        reported("xml", "a.xml", xml, from, to, what);
    }
    equivalent("xml", "a.xml", xml, "    <d/>", "  <d />");
    equivalent("xml", "a.xml", xml, "xmlns:x=\"http://x/1\"", "xmlns:x = 'http://x/1'");
}

#[test]
fn an_end_tag_counts_unless_html_makes_it_optional() {
    let html = "<html>\n<body>\n<div>\n<ul>\n<li>a</li>\n</ul>\n</div>\n<script src=\"a.js\"></script>\n<script>\n  f('a b', x[0]);\n</script>\n<style>\n  p { color: red }\n</style>\n<br/>\nWe're here, isn't it?\n</body>\n</html>\n";
    for (from, to, what) in [
        ("</ul>\n", "", "</ul>"),
        ("\"a.js\">", "\"a.js\"", "<script"),
        ("'a b'", "'a  b'", "a  b"),
        ("<style>", "<style>\n<style>", "<style"),
    ] {
        reported("html", "a.html", html, from, to, what);
    }
    for (from, to) in [("</li>", ""), ("</body>\n", ""), ("here, isn't", "here,  isn't")] {
        equivalent("html", "a.html", html, from, to);
    }
    // Both are broken in the same way.
    equivalent("html", "a.html", "<p>a</p><img alt=b src=c", "alt=b src=c", "src=c alt=b");
}

#[test]
fn a_semicolon_between_two_declarations_is_not_layout() {
    let css = "a {\n  color: var(--a, red);\n  margin: 0;\n}\n@scope (.t) to (.t [c] *) {\n  &:where(a) {\n    outline: 2px solid var(--a, red);\n    outline-offset: 2px;\n  }\n}\nb {\n  content: \"a b\";\n}\n";
    reported("css", "a.css", css, "solid var(--a, red);", "solid var(--a, red)", "Remove the semicolon after 'outline: 2px solid var(--a, red)'");
    reported("css", "a.css", css, "\"a b\"", "\"a  b\"", "a  b");
    equivalent("css", "a.css", css, "margin: 0;", "margin: 0");
    equivalent("css", "a.css", css, "\"a b\"", "'a b'");
    let scss = "$f: fantasy;\n\n@mixin m($s) {\n  @if $s {\n    a: url(http://b;c);\n    size: #{$s};\n  }\n}\n";
    reported("scss", "a.scss", scss, "fantasy;", "fantasy", "Remove the semicolon after '$f: fantasy'");
    reported("scss", "a.scss", scss, "    size: #{$s};\n  }\n", "  }\n    size: #{$s};\n", "Move 'size: #{$s}' to another block");
    equivalent("scss", "a.scss", scss, "#{$s};", "#{$s}");
    equivalent("scss", "a.scss", scss, "  }\n}", "}\n  }");
}

#[test]
fn spaces_inside_a_string_are_text() {
    let make = "V = \"#x  y\"\na:\n\t@echo \"a b\" # don't\n\t@echo c  # it's \"x y\"\n";
    reported("make", "Makefile", make, "\"a b\"", "\"a  b\"", "a  b");
    equivalent("make", "Makefile", make, "\"x y\"", "\"x  y\"");
    equivalent("make", "Makefile", make, "#x  y", "#z");
    let docker = "FROM a\nENV B c\nRUN --mount=type=cache,source=b echo \"a b\"; node -e 'const {x, y} = z'\n";
    for (from, to, what) in [
        ("\"a b\"", "\"a  b\"", "a  b"),
        ("source=", "source", ""),
        ("x, y", "x y", ""),
        ("\";", "\"", ""),
    ] {
        reported("dockerfile", "Dockerfile", docker, from, to, what);
    }
    equivalent("dockerfile", "Dockerfile", docker, "ENV B c", "ENV B=c");
    let sql = "begin\n  -- don't\n  execute immediate q'[\n    a 'b' c\n  ]';\nend;\n/\n";
    reported("plsql", "a.pkb", sql, "    a 'b'", "     a 'b'", "a 'b'");
    equivalent("plsql", "a.pkb", sql, "  execute", "    execute");
}

#[test]
fn a_component_ends_where_its_content_does() {
    let mdx = "import A from './a.js';\n\n# T\n\n<A b=\"c\">\n\tText in it\n</A>\n\nMore\n";
    reported("mdx", "a.mdx", mdx, "'./a.js'", "'./a.js", "import A from");
    reported("mdx", "a.mdx", mdx, "\tText in it\n</A>\n", "</A>\n\tText in it\n", "'A'");
    let astro = "---\n---\n<p>\n  <a href=\"b\">\n    Text\n    {c}\n  </a>\n</p>\n";
    reported("astro", "a.astro", astro, "    {c}\n  </a>\n", "  </a>\n    {c}\n", "'a'");
    equivalent("astro", "a.astro", astro, "  </a>\n</p>", "</a>\n  </p>");
}

/// `;` opens a comment in an INI file only after a space, and SAS needs each one.
#[test]
fn a_semicolon_that_ends_a_statement_is_text() {
    let conf = "server {\n  listen 80; root /a;\n  if ($a) { return 1; }\n}\n";
    reported("ini", "a.conf", conf, "80;", "80", "");
    reported("ini", "a.conf", conf, "/a;", "/b;", "to 'b'");
    reported("sas", "a.sas", "data a;\n  set b;\nrun;\n", "run;", "run", "run;");
}
