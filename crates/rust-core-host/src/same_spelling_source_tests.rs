//! Two spellings of one thing are no change, and the edits that look like them are.
use crate::*;
use serde_json::Value;

fn review(language: &str, old: &str, new: &str) -> Value {
    let (parser, path) = match language {
        "hcl" => ("terraform_parser.wasm".to_owned(), "a.tf".to_owned()),
        "php" | "xml" | "lua" | "graphql" | "css" | "scss" => (format!("{language}_parser.wasm"), format!("a.{language}")),
        "ruby" => ("ruby_parser.wasm".to_owned(), "a.rb".to_owned()),
        "perl" => ("perl_parser.wasm".to_owned(), "a.pl".to_owned()),
        "r" => ("r_parser.wasm".to_owned(), "a.R".to_owned()),
        "kotlin" => ("kotlin_parser.wasm".to_owned(), "a.kt".to_owned()),
        "dart" | "bash" | "groovy" => (format!("{language}_parser.wasm"), format!("a.{language}")),
        other => panic!("no parser for {other}"),
    };
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(parser);
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, &path, &path, "{}", None)
        .unwrap_or_else(|error| panic!("{language} {old:?} -> {new:?}: {error}"))
}

/// Every pair that fails, in both directions, so that one run names them all.
fn check(cases: &[(&str, &str, &str)], is_right: impl Fn(&Value) -> bool) {
    let mut wrong = Vec::new();
    for (language, a, b) in cases {
        for (old, new) in [(a, b), (b, a)] {
            let diff = review(language, old, new);
            if !is_right(&diff) {
                wrong.push(format!("{language} {old:?} -> {new:?}: {} {}", diff["completeness"], diff["changes"]));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn another_spelling_of_the_same_is_no_change() {
    check(&[
        ("php", "<?php\n$x = array(1, 2);\n", "<?php\n$x = [1, 2];\n"),
        ("php", "<?php\n$x = array('a' => 1);\n", "<?php\n$x = ['a' => 1];\n"),
        ("php", "<?php\n$x = array();\n", "<?php\n$x = [];\n"),
        ("php", "<?php\nlist($a, $b) = $c;\n", "<?php\n[$a, $b] = $c;\n"),
        ("php", "<?php\nforeach ($x as list($a)) { f(); }\n", "<?php\nforeach ($x as [$a]) { f(); }\n"),
        ("php", "<?php\nIF ($a) { f(); }\n", "<?php\nif ($a) { f(); }\n"),
        ("php", "<?php\nswitch ($a) { case 1; f(); }\n", "<?php\nswitch ($a) { case 1: f(); }\n"),
        ("php", "<?php\n$x = $a <> $b;\n", "<?php\n$x = $a != $b;\n"),
        ("xml", "<a:item xmlns:a=\"http://x\">v</a:item>", "<item xmlns=\"http://x\">v</item>"),
        ("xml", "<a:item xmlns:a=\"http://x\">v</a:item>", "<c:item xmlns:c=\"http://x\">v</c:item>"),
        ("xml", "<r xmlns:a=\"u\"><a:i/></r>", "<r><a:i xmlns:a=\"u\"/></r>"),
        ("ruby", "f(1)\n", "f 1\n"),
        ("ruby", "f(\n  1,\n  2\n)\n", "f(\n  1, # a\n  2\n  # note)\n)\n"),
        ("php", "<?php\n$x = array(\n  1,\n  2\n);\n", "<?php\n$x = [ // a\n  1,\n  2 # array(\n];\n"),
        ("hcl", "a = {\n  b = 1,\n  c = 2\n}\n", "a = {\n  b = 1 # note, x\n  c = 2\n}\n"),
        ("ruby", "return(a)\n", "return a\n"),
        ("ruby", "if a then b end\n", "if a\n  b\nend\n"),
        ("ruby", "case a when 1 then b end\n", "case a\nwhen 1\n  b\nend\n"),
        ("perl", "foreach my $x (@a) { f(); }\n", "for my $x (@a) { f(); }\n"),
        ("lua", "f(\"a\")\n", "f\"a\"\n"),
        ("lua", "f({1})\n", "f{1}\n"),
        ("r", "x <- 'a'\n", "x <- \"a\"\n"),
        ("r", "f <- function(a) a\n", "f <- \\(a) a\n"),
        ("hcl", "a = { b = 1, c = 2 }\n", "a = {\n  b = 1\n  c = 2\n}\n"),
        ("hcl", "a = { b: 1 }\n", "a = { b = 1 }\n"),
        ("graphql", "type A implements B & C { a: X }\n", "type A implements & B & C { a: X }\n"),
        ("css", "a>b { color: red; }", "a > b { color: red; }"),
        ("css", "a>b+c, d ~e { color: red; }", "a > b + c, d~e { color: red; }"),
        ("scss", "a { >b { color: red; } }", "a { > b { color: red; } }"),
        ("kotlin", "val x = \"${a}\"\n", "val x = \"$a\"\n"),
        ("kotlin", "val x = \"${a}}\"\n", "val x = \"$a}\"\n"),
        ("kotlin", "val x = \"${a}.b ${c.d}\"\n", "val x = \"$a.b ${c.d}\"\n"),
        ("xml", "<a:r xmlns:a=\"u\" xmlns:b=\"v\"><b:i/></a:r>", "<r xmlns=\"u\" xmlns:q=\"v\"><q:i/></r>"),
        ("xml", "<a:r xmlns:a=\"u\"><b/></a:r>", "<c:r xmlns:c=\"u\"><b/></c:r>"),
        ("xml", "<r xmlns=\"u\"><i/></r>", "<r xmlns=\"u\"><i xmlns=\"u\"/></r>"),
        ("xml", "<r xmlns:x=\"u\" xmlns:y=\"v\"><x:a/><y:b/></r>", "<r xmlns:y=\"v\" xmlns:x=\"u\"><x:a/><y:b/></r>"),
        ("xml", "<a:r xmlns:a=\"u\">see http://z.org at 12:30</a:r>", "<c:r xmlns:c=\"u\">see http://z.org at 12:30</c:r>"),
        ("graphql", "union A = B | C\n", "union A = | B | C\n"),
        ("php", "<?php\n$x = f(array(), 1);\n", "<?php\n$x = f([], 1);\n"),
        ("php", "<?php\nclass A { const B = array(1); }\n", "<?php\nclass A { const B = [1]; }\n"),
        ("php", "<?php\nfunction f($a = array()) { RETURN $a; }\n", "<?php\nfunction f($a = []) { return $a; }\n"),
        ("php", "<?php\nfunction f(array $a = array(1, array(\")\")), $b = array()) { }\n", "<?php\nfunction f(array $a = [1, [\")\"]], $b = []) { }\n"),
        ("php", "<?php\n$x = [1, array(2, 3)];\n", "<?php\n$x = array(1, [2, 3]);\n"),
        ("ruby", "a.b(1, 2)\n", "a.b 1, 2\n"),
        ("lua", "x = a.f({ b = 1 })\n", "x = a.f{ b = 1 }\n"),
        ("php", "<?php\nswitch ($a) { default; f(); }\n", "<?php\nswitch ($a) { default: f(); }\n"),
    ], |diff| diff["completeness"] == "equivalent" && diff["changes"].as_array().unwrap().is_empty());
}

#[test]
fn an_edit_that_looks_like_another_spelling_is_reported() {
    check(&[
        ("xml", "<r xmlns:a=\"u\" xmlns:b=\"v\"><i a:k=\"1\"/><j b:k=\"1\"/></r>", "<r xmlns:a=\"v\" xmlns:b=\"u\"><i a:k=\"1\"/><j b:k=\"1\"/></r>"),
        ("xml", "<r xmlns:a=\"u\" xmlns:b=\"v\"><i a:k=\"1\" b:k=\"2\"/></r>", "<r xmlns:a=\"v\" xmlns:b=\"u\"><i a:k=\"1\" b:k=\"2\"/></r>"),
        ("xml", "<r><i xmlns:a=\"u\" x=\"a:T\"/><j xmlns:a=\"v\" x=\"a:T\"/></r>", "<r><i xmlns:a=\"v\" x=\"a:T\"/><j xmlns:a=\"u\" x=\"a:T\"/></r>"),
        ("xml", "<r><i xmlns:a=\"u\">a:T</i><j xmlns:a=\"v\">a:T</j></r>", "<r><i xmlns:a=\"v\">a:T</i><j xmlns:a=\"u\">a:T</j></r>"),
        ("xml", "<a:item xmlns:a=\"http://x\">v</a:item>", "<a:item xmlns:a=\"http://y\">v</a:item>"),
        ("xml", "<a:item xmlns:a=\"http://x\">v</a:item>", "<item>v</item>"),
        ("xml", "<a:r xmlns:a=\"u\" xmlns:b=\"v\"><a:i/></a:r>", "<a:r xmlns:a=\"u\" xmlns:b=\"v\"><b:i/></a:r>"),
        ("xml", "<a:r xmlns:a=\"u\" xmlns:b=\"v\"><a:i/><b:i/></a:r>", "<a:r xmlns:a=\"v\" xmlns:b=\"u\"><a:i/><b:i/></a:r>"),
        ("xml", "<r xmlns:xsi=\"i\" xmlns:a=\"u\"><a:b xsi:type=\"a:T\"/></r>", "<r xmlns:xsi=\"i\" xmlns:c=\"u\"><c:b xsi:type=\"a:T\"/></r>"),
        ("xml", "<r xmlns:xsi=\"i\" xmlns:a=\"u\"><b xsi:type=\"a:T\"/></r>", "<r xmlns:xsi=\"i\" xmlns:a=\"v\"><b xsi:type=\"a:T\"/></r>"),
        ("xml", "<r xmlns:xsi=\"i\" xmlns:a=\"u\"><b xsi:type=\"a:T\"/></r>", "<r xmlns:xsi=\"i\" xmlns:c=\"u\"><b xsi:type=\"c:T\"/></r>"),
        ("xml", "<r xmlns:xsi=\"i\" xmlns=\"u\"><b xsi:type=\"T\"/></r>", "<a:r xmlns:xsi=\"i\" xmlns:a=\"u\"><a:b xsi:type=\"T\"/></a:r>"),
        ("xml", "<x:stylesheet xmlns:x=\"http://www.w3.org/1999/XSL/Transform\" xmlns:a=\"http://u\"><x:value-of select=\"a:b\"/></x:stylesheet>", "<x:stylesheet xmlns:x=\"http://www.w3.org/1999/XSL/Transform\" xmlns:a=\"http://v\"><x:value-of select=\"a:b\"/></x:stylesheet>"),
        ("xml", "<x:stylesheet xmlns:x=\"http://www.w3.org/1999/XSL/Transform\" xmlns:a=\"http://u\"><x:value-of select=\"a:b\"/></x:stylesheet>", "<x:stylesheet xmlns:x=\"http://www.w3.org/1999/XSL/Transform\" xmlns:c=\"http://u\"><x:value-of select=\"a:b\"/></x:stylesheet>"),
        ("xml", "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns=\"u\"><xs:element name=\"a\" type=\"T\"/></xs:schema>", "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns=\"v\"><xs:element name=\"a\" type=\"T\"/></xs:schema>"),
        ("xml", "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"u\"><xs:element name=\"a\" type=\"t:T\"/></xs:schema>", "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"v\"><xs:element name=\"a\" type=\"t:T\"/></xs:schema>"),
        ("xml", "<a:r xmlns:a=\"u\">a:b</a:r>", "<c:r xmlns:c=\"u\">a:b</c:r>"),
        ("xml", "<a:r xmlns:a=\"u\"><![CDATA[a:b]]></a:r>", "<c:r xmlns:c=\"u\"><![CDATA[a:b]]></c:r>"),
        ("xml", "<r xmlns:a=\"u\"><i a:k=\"1\"/></r>", "<r xmlns:a=\"v\"><i a:k=\"1\"/></r>"),
        ("xml", "<r xmlns:a=\"u\"><i a:k=\"1\"/></r>", "<r xmlns:a=\"u\"><i k=\"1\"/></r>"),
        ("xml", "<r xmlns:a=\"u\"><i/></r>", "<r xmlns:a=\"v\"><i/></r>"),
        ("xml", "<r xmlns:a=\"u\"><i/></r>", "<r><i/></r>"),
        ("xml", "<!DOCTYPE a:r><a:r xmlns:a=\"u\"/>", "<!DOCTYPE a:r><c:r xmlns:c=\"u\"/>"),
        ("xml", "<r xmlns=\"u\"><i/></r>", "<r xmlns=\"u\"><i xmlns=\"\"/></r>"),
        ("xml", "<a:r xmlns:a=\"u\" exclude-result-prefixes=\"a\"/>", "<c:r xmlns:c=\"u\" exclude-result-prefixes=\"a\"/>"),
        ("xml", "<r xmlns:a=\"u\" xmlns:b=\"v\" exclude-result-prefixes=\"a\"><a:i/><b:i/></r>", "<r xmlns:a=\"u\" xmlns:b=\"v\" exclude-result-prefixes=\"b\"><a:i/><b:i/></r>"),
        ("xml", "<a:r xmlns:a=\"u\"><s:S xmlns:s=\"http://www.w3.org/2000/09/xmldsig#\"/></a:r>", "<c:r xmlns:c=\"u\"><s:S xmlns:s=\"http://www.w3.org/2000/09/xmldsig#\"/></c:r>"),
        ("php", "<?php\n$x = array(1);\n", "<?php\n$x = [1, 2];\n"),
        ("php", "<?php\n$x = array(1, 2);\n", "<?php\n$x = [2, 1];\n"),
        ("php", "<?php\n$x = array();\n", "<?php\n$x = [1];\n"),
        ("php", "<?php\n$x = array(1);\n", "<?php\n$x = f(1);\n"),
        ("php", "<?php\n$x = array(1);\n", "<?php\n$x = array(array(1));\n"),
        ("php", "<?php\n$x = $a <> $b;\n", "<?php\n$x = $a == $b;\n"),
        ("php", "<?php\n$x = 'array()';\n", "<?php\n$x = '[]';\n"),
        ("php", "<?php\n$x = $a->List;\n", "<?php\n$x = $a->list;\n"),
        ("php", "<?php\n$x = 'IF';\n", "<?php\n$x = 'if';\n"),
        ("php", "<?php\n$x = \"array(1)\";\n", "<?php\n$x = \"[1]\";\n"),
        ("php", "<?php\n$x = $a !== $b;\n", "<?php\n$x = $a <> $b;\n"),
        ("php", "<?php\nswitch ($a) { case 1: f(); }\n", "<?php\nswitch ($a) { case 2; f(); }\n"),
        ("php", "<?php\nfunction f($a = array(1)) { }\n", "<?php\nfunction f($a = [2]) { }\n"),
        ("php", "<?php\nfunction f($a = array(1)) { }\n", "<?php\nfunction f(&$a = [1]) { }\n"),
        ("php", "<?php\nfunction f(int $a = 1) { }\n", "<?php\nfunction f(?int $a = 1) { }\n"),
        ("php", "<?php\n$x = &$a;\n", "<?php\n$x = $a;\n"),
        ("php", "<?php\nclass A { public $x; }\n", "<?php\nclass A { private $x; }\n"),
        ("ruby", "x = f()\n", "x = f\n"),
        ("ruby", "super()\n", "super\n"),
        ("ruby", "f(1)\n", "f 1, 2\n"),
        ("ruby", "f((1))\n", "f [1]\n"),
        ("ruby", "f(1) { }\n", "f 1\n"),
        ("ruby", "f(a).b\n", "f a.b\n"),
        ("ruby", "f(*a)\n", "f(a)\n"),
        ("perl", "for my $x (@a) { f(); }\n", "for my $y (@a) { f(); }\n"),
        ("perl", "foreach my $x (@a) { f(); }\n", "while (@a) { f(); }\n"),
        ("lua", "f(\"a\")\n", "f(\"a\", \"b\")\n"),
        ("lua", "f({1})\n", "f({1}, 2)\n"),
        ("lua", "f(\"a\")\n", "f'b'\n"),
        ("lua", "f((g()))\n", "f(g())\n"),
        ("r", "x <- 'a'\n", "x <- \"b\"\n"),
        ("r", "x <- 'a'\n", "x <- a\n"),
        ("r", "x <- 1\n", "x <<- 1\n"),
        ("r", "f <- \\(a) a\n", "f <- \\(b) b\n"),
        ("r", "x <- r'(a\\b)'\n", "x <- 'a\\b'\n"),
        ("hcl", "a = { b = 1, c = 2 }\n", "a = { b = 1 }\n"),
        ("hcl", "a = [1, 2]\n", "a = [1]\n"),
        ("hcl", "a = { b = 1 }\n", "a = { b = 2 }\n"),
        ("graphql", "type A implements B & C { a: X }\n", "type A implements B { a: X }\n"),
        ("graphql", "type A { a: X! }\n", "type A { a: X }\n"),
        ("css", "a > b { color: red; }", "a ~ b { color: red; }"),
        ("css", "a:nth-child(2n+1) { color: red; }", "a:nth-child(2n-1) { color: red; }"),
        ("css", "a[b=\"c>d\"] { color: red; }", "a[b=\"c > d\"] { color: red; }"),
        ("kotlin", "val x = \"${a}b\"\n", "val x = \"$ab\"\n"),
        ("kotlin", "val x = \"${a.b}\"\n", "val x = \"$a.b\"\n"),
        ("kotlin", "val x = \"${a}\"\n", "val x = \"$a}\"\n"),
        ("groovy", "def x = \"${a}.b\"\n", "def x = \"$a.b\"\n"),
        ("kotlin", "val x = \"\\${a}\"\n", "val x = \"\\$a\"\n"),
        ("kotlin", "val x = $$\"${a}\"\n", "val x = $$\"$a\"\n"),
        ("kotlin", "val x = \"${a}.b\"\n", "val x = \"${a.b}\"\n"),
        ("dart", "f() { g(r'${a} c'); }\n", "f() { g(r'$a c'); }\n"),
        ("bash", "echo `a`\n", "echo $(b)\n"),
        ("bash", "echo `a '\\\\\\\\'`\n", "echo $(a '\\\\\\\\')\n"),
    ], |diff| diff["is_style_only"] == false && !diff["changes"].as_array().unwrap().is_empty());
}

/// An edit beside another spelling is reported alone.
#[test]
fn the_edit_beside_another_spelling_is_the_only_change() {
    for (language, old, new, says) in [
        ("php", "<?php\n$x = array(1);\n$y = 1;\n", "<?php\n$x = [1];\n$y = 2;\n", "2"),
        ("xml", "<a:r xmlns:a=\"u\"><a:i k=\"1\"/></a:r>", "<c:r xmlns:c=\"u\"><c:i k=\"2\"/></c:r>", "k"),
        ("xml", "<a:r xmlns:a=\"u\"><a:i k=\"1\"/></a:r>", "<r xmlns=\"u\"><i k=\"2\"/></r>", "k"),
        ("css", "a>b { color: red; }", "a > b { color: blue; }", "'blue'"),
    ] {
        let diff = review(language, old, new);
        let changes = diff["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{language}: {changes:?}");
        assert!(changes[0]["description"].as_str().unwrap().contains(says), "{language}: {changes:?}");
    }
}

/// Another edit does not hide that a prefix, which a value uses, now means another namespace.
#[test]
fn a_new_namespace_is_reported_beside_another_edit() {
    for (old, new) in [
        (r#"<r xmlns:i="i" xmlns:a="u"><b i:type="a:T"/><c k="1"/></r>"#, r#"<r xmlns:i="i" xmlns:a="v"><b i:type="a:T"/><c k="2"/></r>"#),
        (r#"<q:r xmlns:q="q" xmlns:a="u"><b x="a:T"/><c k="1"/></q:r>"#, r#"<q:r xmlns:q="q" xmlns:a="v"><b x="a:T"/><c k="2"/></q:r>"#),
    ] {
        let diff = review("xml", old, new);
        assert!(diff["changes"].to_string().contains("xmlns"), "{diff}");
        assert_eq!(diff["changes"].as_array().unwrap().len(), 2, "{diff}");
    }
}
