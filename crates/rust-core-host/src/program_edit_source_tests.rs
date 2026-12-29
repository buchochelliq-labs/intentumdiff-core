//! Edits of real programs that a review lost, misread or called a change without one. Each case is
//! cut down from a file of an open-source project.
use crate::*;
use serde_json::Value;

fn review(language: &str, parser: &str, path: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(parser);
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, path, path, "{}", None)
        .unwrap_or_else(|error| panic!("{language} {old:?} -> {new:?}: {error}"))
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|c| c["description"].as_str().unwrap()).collect()
}

fn dart(old: &str, new: &str) -> Value {
    review("dart", "dart_parser.wasm", "a.dart", old, new)
}

fn typescript(old: &str, new: &str) -> Value {
    review("typescript", "js_ts_parser.wasm", "a.ts", old, new)
}

/// The parser hashes labels only, and `final` and `?` are in none. The pass that folds an edit into
/// the `if` around it dropped them, and the proof read the hashes as the parser had made them.
#[test]
fn a_word_without_a_node_is_not_lost_inside_an_if() {
    for (old, new) in [
        ("final int x = g();", "int x = g();"),
        ("final x = g();", "var x = g();"),
        ("A? x = g();", "A x = g();"),
        ("late int x;", "int x;"),
    ] {
        let file = |body: &str| format!("f() {{\n  if (a) {{\n    {body}\n  }}\n}}\n");
        let diff = dart(&file(old), &file(new));
        assert_eq!(diff["is_style_only"], false, "{old} -> {new}: {diff}");
        assert_eq!(diff["changes"].as_array().unwrap().len(), 1, "{old} -> {new}: {diff}");
        assert_eq!(diff["changes"][0]["new_node"]["node_type"], "initialized_variable_definition");
    }
}

/// An unexplained edit stays "incomplete": raw hashes that leave the word out are no proof.
#[test]
fn hashes_of_labels_do_not_prove_equivalence() {
    let (old, new) = ("f() {\n  final int x = 1;\n}\n", "f() {\n  int x = 1;\n}\n");
    let tree = |source: &str| -> SemanticNode {
        let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
        let parser = std::path::Path::new(&wasm).join("dart_parser.wasm");
        let (json, _) = run_python_wasm_process_pair(parser.to_str().unwrap(), source, "", "a.dart", source, "",
            "a.dart", u64::MAX, usize::MAX, "dart").expect("tree");
        serde_json::from_str(&json).expect("tree")
    };
    let (a, b) = (tree(old), tree(new));
    assert_eq!(a.structural_hash, b.structural_hash);
    assert!(!opaque_payload::trees_equivalent(&a, &b, Some((old, new, "dart"))));
    assert!(opaque_payload::trees_equivalent(&a, &a, Some((old, old, "dart"))));
}

#[test]
fn a_shell_condition_that_joins_its_tests_another_way_is_reported() {
    let diff = review("bash", "bash_parser.wasm", "a.sh",
        "if [ -n \"$a\" ] && [ -n \"$b\" ]; then\n  echo x\nfi\n", "if [ -n \"$a\" ] || [ -n \"$b\" ]; then\n  echo x\nfi\n");
    assert_eq!(descriptions(&diff), ["Change '[ -n \"$a\" ] && [ -n \"$b\" ]' to '[ -n \"$a\" ] || [ -n \"$b\" ]'"]);
}

/// A parser hash covers the comments, and without token rules for the language the statement around
/// a new comment was reported as changed.
#[test]
fn a_comment_or_a_blank_line_in_a_list_is_no_change() {
    for (language, parser, path, old, new) in [
        ("lua", "lua_parser.wasm", "a.lua", "return {\n  a = 1,\n  b = c.d,\n}\n", "return {\n  -- note\n  a = 1,\n\n  b = c.d,\n}\n"),
        ("php", "php_parser.wasm", "a.php", "<?php\nreturn array(\n  1 => 2,\n  3 => 4,\n);\n", "<?php\nreturn array(\n  // note\n  1 => 2,\n  3 => 4,\n);\n"),
        ("ruby", "ruby_parser.wasm", "a.rb", "x = f(\n  a: 1,\n  b: 2,\n  c: 3)\n", "x = f(\n  a: 1,\n  # note\n  b: 2,\n  c: 3)\n"),
        ("elixir", "elixir_parser.wasm", "a.exs",
            "test \"a\", meta do\n  assert_receive {:DOWN, ^ref, :process, ^pid, :normal}\n  assert f(1) == 8\nend\n",
            "test \"a\", meta do\n  # note\n  assert_receive {:DOWN, ^ref, :process, ^pid, :normal}\n  assert f(1) == 8\nend\n"),
        ("dart", "dart_parser.wasm", "a.dart", "f() {\n  g([\n    '-i',\n    'x',\n  ]);\n}\n", "f() {\n  g([\n    '-i',\n\n    // note\n    'x',\n  ]);\n}\n"),
        ("haskell", "haskell_parser.wasm", "a.hs", "x = [\n    ]\n\ny = 1\n", "x = [\n\n    ]\n\ny = 1\n"),
    ] {
        let diff = review(language, parser, path, old, new);
        assert_eq!(diff["has_semantic_changes"], false, "{language}: {diff}");
        assert_eq!(diff["is_style_only"], true, "{language}: {diff}");
    }
}

/// The controls: an edit in the same places, with a comment beside it, is still reported.
#[test]
fn a_comment_does_not_hide_an_edit_beside_it() {
    for (language, parser, path, old, new) in [
        ("lua", "lua_parser.wasm", "a.lua", "return {\n  a = 1,\n  b = 2,\n}\n", "return {\n  -- note\n  a = 1,\n  b = 3,\n}\n"),
        ("lua", "lua_parser.wasm", "a.lua", "local x = { a and b }\nreturn x\n", "local x = { a or b } -- note\nreturn x\n"),
        ("php", "php_parser.wasm", "a.php", "<?php\nreturn array(\n  1 => 2,\n  3 => 4,\n);\n", "<?php\nreturn array(\n  // note\n  1 => 2,\n  3 => &$a,\n);\n"),
        ("dart", "dart_parser.wasm", "a.dart", "f() {\n  g([\n    'a  b',\n  ]);\n}\n", "f() {\n  g([\n    'a b', // note\n  ]);\n}\n"),
        ("dart", "dart_parser.wasm", "a.dart", "f() {\n  g([\n    const A(1),\n  ]);\n}\n", "f() {\n  g([\n\n    A(1),\n  ]);\n}\n"),
    ] {
        let diff = review(language, parser, path, old, new);
        assert_eq!(diff["has_semantic_changes"], true, "{language} {new:?}: {diff}");
        assert_eq!(diff["is_style_only"], false, "{language} {new:?}: {diff}");
    }
}

/// `async` gives the function another node type, and it was reported as deleted and added.
#[test]
fn a_function_that_becomes_async_is_the_same_function() {
    let body = "  const r = get(id);\n  return r.value;\n}\n";
    for export in ["", "export "] {
        let diff = typescript(
            &format!("{export}function load(id: string): number {{\n{body}"),
            &format!("{export}async function load(id: number): number {{\n{body}"));
        assert_eq!(descriptions(&diff),
            ["Add 'async' to function('load')", "Update predefined_type('string') -> predefined_type('number')"], "{diff}");
    }
    let diff = typescript(&format!("async function load(id: string) {{\n{body}"), &format!("function load(id: string) {{\n{body}"));
    assert_eq!(descriptions(&diff), ["Remove 'async' from function('load')"], "{diff}");
}

#[test]
fn a_local_rename_in_dart_is_one_change_beside_another_edit() {
    let file = |name: &str, factor: u8| format!(
        "int f(int a) {{\n  final int {name} = a + 1;\n  print({name});\n  return {name} * {factor};\n}}\n");
    let diff = dart(&file("total", 2), &file("sum", 3));
    let kinds: Vec<_> = diff["changes"].as_array().unwrap().iter().map(|c| c["refactoring_kind"].as_str()).collect();
    assert_eq!(kinds, [Some("RENAME_VARIABLE"), None], "{diff}");
    // The two names changed places: no rename explains that.
    let diff = dart("int f() {\n  var x = 1, y = 2;\n  return x - y;\n}\n", "int f() {\n  var y = 1, x = 2;\n  return x - y;\n}\n");
    assert_eq!(diff["has_semantic_changes"], true, "{diff}");
}

/// The equal `(int a)` and `int` of the removed function were paired with those of the next one. The
/// review said that the function that stayed had lost its parameters and its return type.
#[test]
fn removing_one_function_says_nothing_about_the_next() {
    let member = |form: &str, name: &str, sum: &str| form.replace("NAME", name).replace("SUM", sum);
    for (language, parser, path, frame, form) in [
        ("java", "java_parser.wasm", "A.java", "class A {\nBODY}\n", "  int NAME(int a) {\n    return SUM;\n  }\n\n"),
        ("csharp", "csharp_parser.wasm", "A.cs", "class A {\nBODY}\n", "  int NAME(int a) {\n    return SUM;\n  }\n\n"),
        ("typescript", "js_ts_parser.wasm", "a.ts", "class A {\nBODY}\n", "  NAME(a: number): number {\n    return SUM;\n  }\n\n"),
        ("go", "go_parser.wasm", "a.go", "package a\n\nBODY", "func NAME(a int) int {\n\treturn SUM\n}\n\n"),
        ("rust", "rust_parser.wasm", "a.rs", "impl A {\nBODY}\n", "  fn NAME(a: i32) -> i32 {\n    SUM\n  }\n\n"),
        ("scala", "scala_parser.wasm", "a.scala", "class A {\nBODY}\n", "  def NAME(a: Int): Int = {\n    SUM\n  }\n\n"),
        ("php", "php_parser.wasm", "a.php", "<?php\nclass A {\nBODY}\n", "  function NAME($a) {\n    return SUM;\n  }\n\n"),
        ("ruby", "ruby_parser.wasm", "a.rb", "class A\nBODYend\n", "  def NAME(a)\n    SUM\n  end\n\n"),
        ("elixir", "elixir_parser.wasm", "a.ex", "defmodule A do\nBODYend\n", "  def NAME(a) do\n    SUM\n  end\n\n"),
        ("haskell", "haskell_parser.wasm", "a.hs", "module A where\n\nBODY", "NAME a = SUM\n\n"),
        ("perl", "perl_parser.wasm", "a.pl", "BODY", "sub NAME {\n  my ($a) = @_;\n  return SUM;\n}\n\n"),
        ("zig", "zig_parser.wasm", "a.zig", "BODY", "fn NAME(a: i32) i32 {\n    return SUM;\n}\n\n"),
        ("r", "r_parser.wasm", "a.R", "BODY", "NAME <- function(a) {\n  SUM\n}\n\n"),
    ] {
        let file = |members: &[(&str, &str)]| {
            let body: String = members.iter().map(|(name, sum)| member(form, name, sum)).collect();
            frame.replace("BODY", &body)
        };
        let a = if matches!(language, "php" | "perl") { "$a" } else { "a" };
        let sum = |tail: &str| format!("{a}{tail}");
        let old = file(&[("first", &sum("")), ("second", &sum(" + 1")), ("third", &sum(" * 3"))]);
        let new = file(&[("second", &sum(" + 2")), ("third", &sum(" * 3"))]);
        let diff = review(language, parser, path, &old, &new);
        let said = descriptions(&diff);
        assert_eq!(said.len(), 2, "{language}: {said:#?}");
        assert!(said[0].starts_with("Delete ") && said[0].contains("'first'"), "{language}: {said:#?}");
        assert!(said[1].starts_with("Update ") && said[1].contains("('1')") && said[1].contains("('2')"), "{language}: {said:#?}");
    }
}

/// Two functions that exchange their bodies: every change was dropped as noise, and the review could
/// not explain the edit.
#[test]
fn bodies_that_changed_places_are_moves() {
    let function = |name: &str, body: &str| format!("func {name}(a int) int {{\n{body}}}\n\n");
    let (long, short) = ("\tb := a * 7\n\tlog(b)\n\tsend(b, a)\n\treturn b - 1\n", "\treturn 0\n");
    let file = |one: &str, two: &str| format!("package a\n\n{}{}", function("one", one), function("two", two));
    let diff = review("go", "go_parser.wasm", "a.go", &file(long, short), &file(short, long));
    let mut said = descriptions(&diff);
    said.sort();
    assert_eq!(said, ["Move block from function('one') to function('two')", "Move block from function('two') to function('one')"]);
    assert_eq!(diff["completeness"], "complete");
}

/// The function and its signature carry the same name.
#[test]
fn a_renamed_dart_function_is_one_change() {
    let diff = dart("int f(int a) {\n  return a;\n}\n", "int g(int a) {\n  return a;\n}\n");
    assert_eq!(descriptions(&diff), ["Rename function('f') -> ('g')"], "{diff}");
}

/// Seventy operands nest the tree deeper than its JSON is read, and the file could not be reviewed.
#[test]
fn a_long_expression_does_not_make_the_file_unreadable() {
    let file = |last: &str, other: u8| {
        let parts: Vec<String> = (0..90).map(|n| format!("\"part {n}\"")).collect();
        format!("class A {{\n  String s = {} + {last};\n  int n = {other};\n}}\n", parts.join("\n    + "))
    };
    let java = |old: &str, new: &str| review("java", "java_parser.wasm", "A.java", old, new);
    let text = java(&file("x", 1), &file("x", 2))["changes"].to_string();
    assert!(text.contains("Update") && !text.contains("part 1"), "{text}");
    let early = java(&file("x", 1), &file("x", 1).replace("part 3\"", "part three\""));
    assert_eq!(early["has_semantic_changes"], true, "{early}");
    assert_eq!(java(&file("x", 1), &file("x", 1).replace("\n    + ", " + "))["has_semantic_changes"], false);
}

/// Python 3.13: `class A[T = int]`. The grammar has no rule for it, so no such file could be read.
#[test]
fn a_default_of_a_type_parameter_is_read_and_its_edit_is_reported() {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let bundle = tempfile::tempdir().expect("bundle");
    let (dir, name) = (bundle.path().to_str().unwrap(), "python_parser.wasm");
    std::fs::copy(std::path::Path::new(&wasm).join(name), bundle.path().join(name)).expect("copy component");
    std::fs::write(bundle.path().join("parser_manifest.json"), json!({
        "parsers": {"python": {"plugin_id": "python", "wasm": name, "extensions": [".py"]}},
        "extension_index": {".py": "python"}
    }).to_string()).expect("manifest");
    let review = |old: &str, new: &str| -> Value {
        let class = |list: &str| format!("class A[{list}]:\n    x = 1\n");
        let served = live_server::live_diff_contents_impl(dir, "a.py", &class(old), &class(new), "{}", dir).expect("review");
        let served: Value = serde_json::from_str(&served).unwrap();
        assert!(served["diff"].is_object(), "{old} -> {new}: {served}");
        served["diff"].clone()
    };
    for (old, new) in [("T", "T = int"), ("T = int", "T = str"), ("T: int = str", "T: int | str"), ("T = int", "T: int"),
        ("**P = [int]", "**P = [str]")]
    {
        assert_eq!(review(old, new)["has_semantic_changes"], true, "{old} -> {new}");
    }
    assert_eq!(review("T = int", "T  =  int")["is_style_only"], true);
}
