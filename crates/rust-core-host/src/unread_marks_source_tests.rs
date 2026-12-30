//! Edits of text that is in no node, or of spaces inside a string, through the real parsers. Each
//! of these was called equivalent.
use crate::*;
use serde_json::Value;

fn diff(language: &str, file: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let component = if language == "hcl" { "terraform" } else { language };
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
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
        // A parser that says what it could not read makes it a partial review, never an equivalent one.
        let partial = diff["incomplete"]["reason"] == "unread_parts";
        assert!(diff["completeness"] == "complete" || partial, "{file}: {old:?} -> {new:?}: {diff}");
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
        ("<a xmlns:x=\"http://x/1\">\n  <b", "<a>\n  <b xmlns:x=\"http://x/1\"", "xmlns:x"),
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
    // Both are broken in the same way. That is no change, unless the parser says that it could not
    // read the end: nothing is called equivalent then.
    let found = diff("html", "a.html", "<p>a</p><img alt=b src=c", "<p>a</p><img src=c alt=b");
    let partial = found["incomplete"]["reason"] == "unread_parts";
    assert!(partial || found["completeness"] == "equivalent", "{found}");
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

/// `<a/>` and the other kind of quotes say the same in XML, and an edit beside them is still seen.
#[test]
fn two_spellings_of_an_xml_element_are_one() {
    let xml = "<a x='1'>\n  <d/>\n  <e y=\"2\"/>\n  <f>t</f>\n</a>\n";
    for (from, to) in [("<d/>", "<d></d>"), ("'1'", "\"1\""), ("x='1'", "x = \"1\""), ("<e y=\"2\"/>", "<e y='2'></e>")] {
        equivalent("xml", "a.xml", xml, from, to);
    }
    for (from, to) in [("<d/>", "<d> </d>"), ("'1'", "\"2\""), ("'1'", "\"1'\""), ("<d/>", "<d></d><g/>")] {
        reported("xml", "a.xml", xml, from, to, "");
    }
    let both = xml.replace("<d/>", "<d></d>").replace(">t<", ">u<");
    let found = diff("xml", "a.xml", xml, &both);
    assert_eq!(descriptions(&found), ["Change text 't' to 'u' in element 'f'"]);
}

/// Where a line is a statement, a line break or the lack of one is an edit.
#[test]
fn a_line_break_that_ends_a_statement_is_not_layout() {
    let docker = "FROM a\nARG USER\nRUN x y\n";
    reported("dockerfile", "Dockerfile", docker, "ARG USER", "ARGUSER", "");
    reported("dockerfile", "Dockerfile", docker, "RUN x", "RUN\nx", "");
    reported("dockerfile", "Dockerfile", "FROM a AS b\n", "AS b", "ASb", "");
    equivalent("dockerfile", "Dockerfile", docker, "RUN x", "RUN \\\n  x");
    let hcl = "a \"b\" \"c\" {\n  d = 1\n  e = [\n    1,\n    2,\n  ]\n  f = {\n    # one\n    g = 1\n  }\n}\n";
    for (from, to) in [("d = 1\n", "d = 1"), ("d = 1", "d\n= 1"), ("{\n  d", "{ d"), ("  }\n}", "  } }")] {
        reported("hcl", "a.tf", hcl, from, to, "");
    }
    for (from, to) in [("d = 1", "d   = 1"), ("    1,\n    2,\n", " 1, 2,"), ("# one", "# two"), ("d = 1\n", "d = 1\n\n")] {
        equivalent("hcl", "a.tf", hcl, from, to);
    }
    let make = "V = x\n\na:\n\tcc b \\\n\t  c\n";
    reported("make", "Makefile", make, "\tcc", "  \tcc", "");
    reported("make", "Makefile", make, "V = x", "V\n= x", "");
    equivalent("make", "Makefile", make, "\t  c", "\t\tc");
}

/// The indent of these lines says what they are.
#[test]
fn an_indent_that_makes_a_block_of_code_is_not_layout() {
    let adoc = "= T\n\nText a\nb\n\n* c\n\n.D\n----\ne\n----\n";
    reported("asciidoc", "a.adoc", adoc, "Text a", "  Text a", "Text a");
    equivalent("asciidoc", "a.adoc", adoc, "\nb", "\n  b");
    equivalent("asciidoc", "a.adoc", adoc, "* c", "  * c");
    let tex = "\\begin{verbatim}\na  b\n\\end{verbatim}\n\\section{c}\nText\n";
    reported("latex", "a.tex", tex, "a  b", "  a  b", "");
    equivalent("latex", "a.tex", tex, "\nText", "\n  Text");
    let ini = "[a]\nb = c\nd = e\n";
    reported("ini", "a.ini", ini, "\nd", "\n  d", "d");
    equivalent("ini", "a.ini", "[a]\nb = c\n  d = e\n", "d = e", "d=e");
    equivalent("ini", "a.ini", "[a]\n\tb = c\n\td = e\n", "\tb = c\n\td", "  b = c\n  d");
}

#[test]
fn a_sign_too_many_is_not_layout() {
    let sql = "SELECT a, b FROM t WHERE c = 'x,,y';\n";
    reported("tsql", "a.tsql", sql, "a, b", "a,, b", "','");
    reported("xml", "a.xml", "<a>\n  <b/>\n</a>\n", "<b/>", "<<b/>", "");
    reported("po", "a.po", "msgid \"a\"\nmsgstr \"\"\n", "msgstr \"\"", "msgstr '\"", "msgstr");
}

/// The order of keys says nothing, whatever else is in the file.
#[test]
fn swapped_keys_are_equivalent_beside_signs_that_look_like_an_anchor() {
    let yaml = "on:\n  a: 1\n  b: '*'\nrun: |\n  x && y\n  && z\nif: a != b\n";
    equivalent("yaml", "a.yml", yaml, "  a: 1\n  b: '*'\n", "  b: '*'\n  a: 1\n");
    reported("yaml", "a.yml", "a: &q 1\nb: *q\n", "a: &q 1\nb: *q\n", "b: *q\na: &q 1\n", "");
    equivalent("json", "a.json", "{\"a\": \"x\\\\y\", \"b\": 2}\n", "\"a\": \"x\\\\y\", \"b\": 2", "\"b\": 2, \"a\": \"x\\\\y\"");
    reported("json", "a.json", "{\"a\": 1, \"\\u0061\": 2}\n", "\"a\": 1, \"\\u0061\": 2", "\"\\u0061\": 2, \"a\": 1", "");
    let toml = "[a.b]\nx = 1\ny = 2\n\n[a.c]\nx = 3\n\n[[d]]\nn = 1\n\n[[d]]\nn = 2\n";
    equivalent("toml", "a.toml", toml, "x = 1\ny = 2", "y = 2\nx = 1");
    reported("toml", "a.toml", toml, "n = 1\n\n[[d]]\nn = 2", "n = 2\n\n[[d]]\nn = 1", "");
}

/// These gave an "incomplete" review with nothing in it.
#[test]
fn an_edit_that_no_pass_describes_is_told_by_its_words() {
    let puppet = "if ($a == 'b') and (versioncmp($c, '8') >= 0) {\n  include a::b\n}\n";
    // Which pass says it, and whether it quotes the number or the condition, does not matter here.
    let found = diff("puppet", "a.pp", puppet, &puppet.replace(">= 0", ">= 1"));
    let found = descriptions(&found);
    assert!(found.len() == 1 && found[0].starts_with("Change ") && found[0].contains('0') && found[0].contains('1'), "{found:?}");
    reported("puppet", "a.pp", puppet, ">= 0", ">= 1", "");
    reported("puppet", "a.pp", puppet, "a::b", "c::b", "");
    let joined = "if $a == 'b' and versioncmp($c, '8') >= 0 {\n  include a::b\n}\n";
    reported("puppet", "a.pp", joined, "and v", "andv", "'and'");
}

#[test]
fn a_comment_between_two_selectors_is_no_edit() {
    let css = "a,\nb {\n  c: d;\n}\n";
    equivalent("css", "a.css", css, "a,\nb", "a,\n/* n { */\nb");
    reported("css", "a.css", css, "a,\nb", "a,\n/* n */\ne", "");
}
