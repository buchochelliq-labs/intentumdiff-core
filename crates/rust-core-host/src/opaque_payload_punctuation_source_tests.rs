//! Insignificant punctuation in a parent's own source gaps is not parser payload.
//! #284 retains source evidence when a node's hash moves while its exported
//! projection does not; a child edit moves the parent's hash too, and the gap
//! tokens must not then differ by a JS statement-final `;` or a trailing `,`
//! the grammar's own hash already treats as non-semantic. Real parsers via the
//! native live review path.
use serde_json::{json, Value};

/// Stage only the registry-pinned component this review needs, with a test-only manifest,
/// as the other source-judged regressions do: the provisioned directory carries the
/// verified bytes but no `parser_manifest.json`.
fn staged_parsers(path: &str) -> tempfile::TempDir {
    let staged_dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
        .expect("mandatory release CI provisions verified parser components");
    let (language, wasm, extension) = match std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
    {
        Some("js") => ("javascript", "js_ts_parser.wasm", ".js"),
        Some("py") => ("python", "python_parser.wasm", ".py"),
        Some("ts") => ("typescript", "js_ts_parser.wasm", ".ts"),
        Some("go") => ("go", "go_parser.wasm", ".go"),
        Some("c") => ("c", "cpp_parser.wasm", ".c"),
        Some("yaml") => ("yaml", "yaml_parser.wasm", ".yaml"),
        Some("rb") => ("ruby", "ruby_parser.wasm", ".rb"),
        Some("pl") => ("perl", "perl_parser.wasm", ".pl"),
        Some("odin") => ("odin", "odin_parser.wasm", ".odin"),
        Some("kt") => ("kotlin", "kotlin_parser.wasm", ".kt"),
        Some("as") => ("assemblyscript", "assemblyscript_parser.wasm", ".as"),
        Some("dockerfile") => ("dockerfile", "dockerfile_parser.wasm", ".dockerfile"),
        Some("graphql") => ("graphql", "graphql_parser.wasm", ".graphql"),
        Some("scss") => ("scss", "scss_parser.wasm", ".scss"),
        Some("dax") => ("dax", "dax_parser.wasm", ".dax"),
        Some("astro") => ("astro", "astro_parser.wasm", ".astro"),
        Some("pks") => ("plsql", "plsql_parser.wasm", ".pks"),
        Some("svelte") => ("svelte", "svelte_parser.wasm", ".svelte"),
        other => panic!("no staged component for extension {other:?}"),
    };
    let staged = std::path::Path::new(&staged_dir).join(wasm);
    assert!(staged.is_file(), "registry-pinned component absent: {}", staged.display());
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    std::fs::copy(&staged, fixture.path().join(wasm)).expect("copy exact verified parser bytes");
    std::fs::write(
        fixture.path().join("parser_manifest.json"),
        json!({
            "schema_version": 1,
            "parsers": {
                language: {"plugin_id": language, "wasm": wasm, "extensions": [extension]}
            },
            "extension_index": {extension: language}
        })
        .to_string(),
    )
    .expect("test-only manifest for already-pinned component");
    fixture
}

fn review(path: &str, old: &str, new: &str) -> Value {
    let parsers = staged_parsers(path);
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), path, old, new, "{}",
        parsers.path().to_str().expect("UTF-8 fixture path"),
    )
    .expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid native response");
    let diff = response
        .get("diff")
        .unwrap_or_else(|| panic!("review unexpectedly declined: {response:#}"))
        .clone();
    assert_eq!(diff["is_fallback"], false, "{diff:#}");
    assert_eq!(diff["parse_errors"], json!([]), "{diff:#}");
    diff
}

fn payload_changes(diff: &Value) -> Vec<Value> {
    diff["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| {
            c["description"]
                .as_str()
                .is_some_and(|d| ["Change '", "Add '", "Remove '"].iter().any(|w| d.starts_with(w)))
        })
        .cloned()
        .collect()
}

#[test]
fn js_statement_semicolon_beside_a_value_edit_is_not_payload() {
    for (old, new) in [
        ("function f() {\n  return 1\n}\n", "function f() {\n  return 2;\n}\n"),
        ("function f() {\n  return 1;\n}\n", "function f() {\n  return 2\n}\n"),
        ("let x = 1\n", "let x = 2;\n"),
    ] {
        let diff = review("code.js", old, new);
        assert_eq!(diff["has_semantic_changes"], true, "{old:?} -> {new:?}: {diff:#}");
        assert!(
            payload_changes(&diff).is_empty(),
            "{old:?} -> {new:?}: `;` reported as parser payload: {diff:#}"
        );
        let changes = diff["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{old:?} -> {new:?}: {diff:#}");
        assert_eq!(changes[0]["change_type"], "MODIFICATION", "{diff:#}");
    }
}

#[test]
fn js_statement_semicolon_alone_stays_style_only() {
    let diff = review("code.js", "function f() {\n  return 1\n}\n", "function f() {\n  return 1;\n}\n");
    assert_eq!(diff["is_style_only"], true, "{diff:#}");
    assert_eq!(diff["has_semantic_changes"], false, "{diff:#}");
}

#[test]
fn python_trailing_comma_beside_an_argument_edit_is_not_payload() {
    for (old, new) in [
        ("g(r\"a\", p)\n", "g(\n    r'a',\n    p,\n)\n"),
        ("g(\"a\", p)\n", "g(\n    'a',\n    p,\n)\n"),
        ("g(\"a\", p)\n", "g(\"b\", p,)\n"),
        ("xs = [1, 2]\n", "xs = [1, 3,]\n"),
    ] {
        for (a, b) in [(old, new), (new, old)] {
            let diff = review("code.py", a, b);
            assert!(
                payload_changes(&diff).is_empty(),
                "{a:?} -> {b:?}: trailing `,` reported as parser payload: {diff:#}"
            );
        }
    }
}

#[test]
fn python_one_element_tuple_comma_remains_semantic() {
    // `(x,)` is a tuple and `(x)` a parenthesised expression: never style.
    let diff = review("code.py", "v = (x,)\n", "v = (x)\n");
    assert_eq!(diff["has_semantic_changes"], true, "{diff:#}");
    assert_ne!(diff["is_style_only"], true, "{diff:#}");
}

#[test]
fn operator_change_beside_an_equivalent_operand_keeps_semantic_evidence() {
    // #284's purpose: an operator edit next to a literal-equivalent operand
    // must not be discharged, with or without the punctuation edits above.
    for (path, old, new) in [
        ("code.js", "function f(a) {\n  return a + 1\n}\n", "function f(a) {\n  return a - 0x1;\n}\n"),
        ("code.js", "function f(a) {\n  return a + 1;\n}\n", "function f(a) {\n  return a - 0x1\n}\n"),
        ("code.py", "v = g(a + 1, b)\n", "v = g(\n    a - 0x1,\n    b,\n)\n"),
    ] {
        let diff = review(path, old, new);
        assert_eq!(diff["has_semantic_changes"], true, "{old:?} -> {new:?}: {diff:#}");
        assert_ne!(diff["is_style_only"], true, "{old:?} -> {new:?}: {diff:#}");
        assert!(!diff["changes"].as_array().unwrap().is_empty(), "{old:?} -> {new:?}: {diff:#}");
    }
}

#[test]
fn punctuation_normalisation_keeps_semantic_commas() {
    use crate::SemanticNode;
    let node = |node_type: &str, children: usize| -> SemanticNode {
        let child = json!({
            "id": "0.0", "node_type": "identifier", "label": "x",
            "position": {"start_line":0,"start_col":0,"end_line":0,"end_col":0},
            "structural_hash": "h"
        });
        serde_json::from_value(json!({
            "id": "0", "node_type": node_type, "label": node_type,
            "children": vec![child; children],
            "position": {"start_line":0,"start_col":0,"end_line":0,"end_col":0},
            "structural_hash": "h"
        }))
        .unwrap()
    };
    let last = |gap: &str, node: &SemanticNode, language: &str| {
        let mut tokens = super::tokens(gap, language).unwrap();
        super::drop_insignificant_punctuation(std::slice::from_mut(&mut tokens), node, language);
        tokens.join(" ")
    };
    // Trailing separators after the elements are layout.
    assert_eq!(last(",\n)", &node("argument_list", 2), "python"), "token:)");
    assert_eq!(last(",]", &node("list", 1), "python"), "token:]");
    assert_eq!(last(",}", &node("object", 1), "javascript"), "token:}");
    // `(x,)` is a one-element tuple; `x[1,]` subscripts by a tuple.
    assert_eq!(last(",)", &node("tuple", 1), "python"), "token:, token:)");
    assert_eq!(last(",]", &node("subscript", 2), "python"), "token:, token:]");
    // An elision hole and a bare tuple comma are elements, not separators.
    assert_eq!(last(",,]", &node("array", 1), "javascript"), "token:, token:, token:]");
    assert_eq!(last(",", &node("expression_list", 1), "python"), "token:,");
    // No element precedes: nothing to separate.
    assert_eq!(last(",]", &node("list", 0), "python"), "token:, token:]");
    // Only a JS/TS statement-final `;` is dropped; other languages keep theirs.
    assert_eq!(last(";", &node("return_statement", 1), "javascript"), "");
    assert_eq!(last(";", &node("return_statement", 1), "tsx"), "");
    assert_eq!(last(";", &node("return_statement", 1), "java"), "token:;");
}

/// Parser hashes cover comments, so one between the statements of a loop changed the loop's hash
/// and was reported as an update of the loop (#401).
#[test]
fn a_comment_inside_a_statement_is_not_a_change() {
    let go = |body: &str| format!("package m\nfunc f() {{\n\tfor {{\n{body}\t}}\n}}\n");
    let base = go("\t\ta()\n\t\tb()\n\t\tc()\n");
    let c = |condition: &str| format!("void f() {{ x = {condition} ? 1 : 2; }}\n");
    let ts = |comment: &str| format!("e({{\n  a: v.a,{comment}\n  b: v.b,\n  c: [],\n  d: [],\n}});\n");
    for (path, old, new) in [
        ("a.go", base.clone(), go("\t\ta()\n\t\t// note\n\t\tb()\n\t\tc()\n")),
        ("a.go", base.clone(), go("\t\ta() // note\n\t\tb()\n\t\tc()\n")),
        ("a.c", c("e"), c("e /* note */")),
        ("a.ts", ts(""), ts(" // note")),
    ] {
        let diff = review(path, &old, &new);
        assert_eq!(diff["changes"], json!([]), "{new}{diff:#}");
        assert_eq!(diff["is_style_only"], true, "{new}{diff:#}");
    }
    // An edit beside the comment is still reported, and only that edit.
    let diff = review("a.go", &base, &go("\t\ta()\n\t\t// note\n\t\tb()\n\t\td()\n"));
    let changes = diff["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{diff:#}");
    assert!(changes[0]["description"].as_str().unwrap().contains("'d'"), "{diff:#}");
}

/// core#401: the parsers left these words and marks out of the tree, so each was called style-only.
#[test]
fn a_word_or_mark_the_grammar_does_not_name_is_a_change() {
    for (path, old, from, to) in [
        ("a.ts", "class A { readonly a = 1; static b = 2; }\n", "readonly ", ""),
        ("a.ts", "class A { readonly a = 1; static b = 2; }\n", "static ", ""),
        ("a.ts", "interface A { key?: string }\n", "key?", "key"),
        ("a.ts", "let a = 1;\n", "let", "const"),
        ("a.c", "unsigned int a = 1;\n", "unsigned", "signed"),
        ("a.c", "int f(struct s *a) { return (*a).b; }\n", "(*a).b", "(*a)->b"),
        ("a.yaml", "run: | # note\n  make\n", "make", "make all"),
        ("a.yaml", "a: |2\n    b\n", "|2", "|3"),
    ] {
        let diff = review(path, old, &old.replace(from, to));
        assert_eq!(diff["has_semantic_changes"], true, "{old}{from} -> {to}");
    }
}

/// core#401: comments and layout that the C++ and YAML parsers took as part of a value.
#[test]
fn a_comment_or_layout_beside_a_value_is_not_a_change() {
    for (path, old, new) in [
        ("a.c", "#define A 1 // one\n", "#define A 1 // two\n"),
        ("a.yaml", "run: | # one\n  make\n", "run: | # two\n  make\n"),
        ("a.yaml", "a: b\n  c\n", "a: b  \n    c\n"),
        ("a.yaml", "a: 1\n---\nb: 2\n", "a: 1\n\n---\nb: 2\n"),
    ] {
        let diff = review(path, old, new);
        assert_eq!(diff["has_semantic_changes"], false, "{old}{:#}", diff["changes"]);
    }
}

/// These parsers hash the text but give it no node, and the engine called each edit "equivalent".
#[test]
fn text_that_only_the_hash_covers_is_a_change() {
    let long = "x".repeat(200);
    for (path, old, new, expected) in [
        (
            "code.pl",
            "sub f { return $a + $b; }\n",
            "sub f { return $x + $b; }\n",
            "Change 'a' to 'x' in binary_expression",
        ),
        (
            "code.odin",
            "package m\nf :: proc(a: int) -> int { return a }\n",
            "package m\nf :: proc(a: f32) -> int { return a }\n",
            "Change 'int' to 'f32' in function('f')",
        ),
        (
            "code.rb",
            &format!("a = \"{long}1\"\n"),
            &format!("a = \"{long}2\"\n"),
            &format!(
                "Change '…{x}1\"' to '…{x}2\"' in string('\"{y}…')",
                x = "x".repeat(20),
                y = "x".repeat(59)
            ),
        ),
        // The label of this node is the text of the expression.
        ("a.dax", "M = SUM(T[a]) + 1\n", "M = SUM( T[a] ) + 2\n",
            "Update measure_expression('SUM(T[a]) + 1') -> measure_expression('SUM( T[a] ) + 2')"),
        ("a.dax", "M = IF(TRUE(), 1, -2)\n", "M = IF(TRUE(), 1 -2)\n",
            "Update measure_expression('IF(TRUE(), 1, -2)') -> measure_expression('IF(TRUE(), 1 -2)')"),
        ("a.dax", "M = IF(TRUE(); 1; -2)\n", "M = IF(TRUE(); 1 -2)\n",
            "Update measure_expression('IF(TRUE(); 1; -2)') -> measure_expression('IF(TRUE(); 1 -2)')"),
        ("a.dax", "M = [a // b] + 1\n", "M = [a // b] + 2\n",
            "Update measure_expression('[a // b] + 1') -> measure_expression('[a // b] + 2')"),
        ("a.dax", "M = SUM(T[a  b])\n", "M = SUM(T[a b])\n",
            "Update measure_expression('SUM(T[a  b])') -> measure_expression('SUM(T[a b])')"),
        // The hashes of these parsers do not cover the text either.
        ("a.kt", "val a = 1\n", "val a = 2\n", "Change '1' to '2' in property_declaration('a')"),
        (
            "a.kt",
            "fun f(): Int = 1\n",
            "fun f() = 1\n",
            "Update signature('fun f(): Int = 1') -> signature('fun f() = 1')",
        ),
        (
            "a.as",
            "export function f(a: i32): i32 { return a; }\n",
            "export function f(a: f32): i32 { return a; }\n",
            "Change 'i32' to 'f32' in function('f')",
        ),
        (
            "a.dockerfile",
            "FROM a\nEXPOSE 3000\n",
            "FROM a\nEXPOSE 7000\n",
            "Change '3000' to '7000' in expose_instruction('EXPOSE')",
        ),
        (
            "a.dockerfile",
            "FROM python:3.11\n",
            "FROM python:3.12\n",
            "Update from_instruction('python:3.11') -> from_instruction('python:3.12')",
        ),
        // These parsers place a declaration at its name, so its members lie outside it.
        (
            "a.graphql",
            "type A { b: Int }\n",
            "type A { b: ID }\n",
            "Update field_type('Int') -> field_type('ID')",
        ),
        (
            "a.scss",
            ".b { &:focus { outline: 2px; } }\n",
            ".b { &:focus { outline: 3px; } }\n",
            "Update property_value('2px') -> property_value('3px') in declaration('outline')",
        ),
        // This parser lists the elements first, and then the text between them.
        (
            "C.svelte",
            "<h1>Hello, {name}!</h1>\n<p>x</p>\n",
            "<h1>Bye, {name}!</h1>\n<p>x</p>\n",
            "Update text('Hello,') -> text('Bye,')",
        ),
        (
            "C.svelte",
            "<h1>a</h1>\n",
            "<h1>a</h2>\n",
            "Add '< / h2 >' to template_body('template')",
        ),
        (
            "C.svelte",
            "<h1>a</h1>\n",
            "<h2>a</h2>\n",
            "Update element('h1') -> element('h2')",
        ),
    ] {
        let diff = review(path, old, new);
        let changes = diff["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{path}: {diff:#}");
        assert_eq!(changes[0]["description"], *expected, "{path}");
    }
}

#[test]
fn layout_and_comments_that_the_hash_covers_are_not() {
    for (path, old, new) in [
        ("a.kt", "val a = 1\n", "val a  =  1; // c\n"),
        ("a.rb", "c = { :a => 1 }\n", "c = { a: 1 }\n"),
        ("a.astro", "<button>a</button>\n", "<button >a</button >\n"),
        ("a.pks", "BEGIN\n  f(1);\nEND;\n/\n", "-- c\nBEGIN\n  f(1); -- d\nEND;\n/\n"),
        ("a.dax", "M = SUM(T[a])\n", "M =\n  SUM( T[a] ) // c\n"),
        ("a.as", "let a: i32[] = [1, 2];\n", "let a: i32[] = [1, 2,]\n"),
        ("a.dockerfile", "from a as b\nENV A=b\n", "FROM a AS b\n# c\nENV A b\n"),
        ("code.pl", "sub f { return $a + $b; }\n", "sub f {\n  return $a  +  $b; # c\n}\n"),
        ("code.odin", "package m\nf :: proc(a: int) { g(a) }\n", "package m\nf :: proc(a:int) {\n  g(a) // c\n}\n"),
    ] {
        let diff = review(path, old, new);
        assert_eq!(diff["has_semantic_changes"], false, "{path}: {diff:#}");
    }
}

/// The parser places a field at its name and its type after it, so the `:` is in neither node.
#[test]
fn an_added_field_is_not_also_text_of_the_document() {
    let old = "type User {\n  id: ID\n}\n";
    for (new, expected) in [
        ("type User {\n  id: ID\n  name: String\n}\n", "Insert -> field('name')"),
        ("type User {\n  id: [ID]\n}\n", ""),
    ] {
        let diff = review("a.graphql", old, new);
        let found: Vec<_> = diff["changes"].as_array().unwrap().iter()
            .map(|change| change["description"].as_str().unwrap()).collect();
        assert!(!found.is_empty(), "{new}");
        if !expected.is_empty() {
            assert_eq!(found, [expected], "{new}");
        }
    }
}
