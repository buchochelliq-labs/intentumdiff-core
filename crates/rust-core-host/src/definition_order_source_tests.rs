//! Definitions that change places, and new ones between them, through the real parsers.
use serde_json::{json, Value};

fn review(file: &str, language: &str, wasm: &str, old: &str, new: &str) -> Value {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("tier-c-wasm requires parser Wasm");
    let extension = &file[file.rfind('.').unwrap()..];
    let config = json!({"language_hint": language, "strict_plugins": true, "context_lines": 3, "enabled_parsers": [{
        "plugin_id": language, "grammar_id": language, "language_ids": [language],
        "file_extensions": [extension], "wasm_filename": format!("{wasm}_parser.wasm")}]});
    let raw = crate::live_server::live_diff_contents_impl(".", file, old, new, &config.to_string(), &dir).unwrap();
    let response: Value = serde_json::from_str(&raw).unwrap();
    assert!(response["diff"].is_object(), "{language}: {response}");
    response["diff"].clone()
}

fn changes(review: &Value) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    review["changes"].as_array().unwrap_or_else(|| panic!("no changes in {review}"))
        .iter().map(|change| (text(&change["change_type"]), text(&change["description"]))).collect()
}

/// File, language, parser, the file around the definitions, and two definitions.
const DEFINITIONS: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("a.rs", "rust", "rust", "@", "fn first(a: i32) -> i32 {\n    a\n}\n\n", "fn second(a: i32) -> i32 {\n    a + 1\n}\n\n"),
    ("a.rs", "rust", "rust", "@", "struct First {\n    x: [u8; 1],\n}\n\n", "struct Second {\n    x: [u8; 2],\n}\n\n"),
    ("a.hs", "haskell", "haskell", "module A where\n\n@", "data First = A Int\n\n", "data Second = B Int\n\n"),
    ("a.rb", "ruby", "ruby", "class A\n@end\n", "  def first(a)\n    a\n  end\n\n", "  def second(a)\n    a + 1\n  end\n\n"),
    ("a.ts", "typescript", "js_ts", "class A {\n@}\n", "  first(a: number) {\n    return a;\n  }\n\n", "  second(a: number) {\n    return a + 1;\n  }\n\n"),
    ("A.java", "java", "java", "@", "class First {\n  int x = 1;\n}\n\n", "class Second {\n  int x = 2;\n}\n\n"),
    ("A.cs", "csharp", "csharp", "@", "class First {\n  int x = 1;\n}\n\n", "class Second {\n  int x = 2;\n}\n\n"),
    ("a.cpp", "cpp", "cpp", "@", "struct First {\n  int x = 1;\n};\n\n", "struct Second {\n  int x = 2;\n};\n\n"),
    ("a.go", "go", "go", "package a\n\n@", "type First struct {\n\tx [1]int\n}\n\n", "type Second struct {\n\tx [2]int\n}\n\n"),
    ("a.php", "php", "php", "<?php\n@", "class First {\n  public $x = 1;\n}\n\n", "class Second {\n  public $x = 2;\n}\n\n"),
    ("a.sh", "bash", "bash", "@", "first() {\n  echo 1\n}\n\n", "second() {\n  echo 2\n}\n\n"),
    ("a.R", "r", "r", "@", "first <- function(a) {\n  a\n}\n\n", "second <- function(a) {\n  a + 1\n}\n\n"),
    ("a.clj", "clojure", "clojure", "@", "(defn first [a]\n  a)\n\n", "(defn second [a]\n  (+ a 1))\n\n"),
    ("a.ex", "elixir", "elixir", "@", "defmodule First do\n  @x 1\nend\n\n", "defmodule Second do\n  @x 2\nend\n\n"),
];

fn cases() -> impl Iterator<Item = (&'static str, &'static str, &'static str, &'static str, [String; 3])> {
    DEFINITIONS.iter().map(|(file, language, wasm, around, first, second)| {
        // `@x` is Elixir's own.
        let file_of = |body: String| around.replacen('@', &body, 1);
        let sources = [file_of(second.to_string()), file_of(format!("{first}{second}")), file_of(format!("{second}{first}"))];
        (*file, *language, *wasm, *first, sources)
    })
}

#[test]
fn two_definitions_that_change_places_are_one_move_with_a_name() {
    for (file, language, wasm, first, [_, old, new]) in cases() {
        let review = review(file, language, wasm, &old, &new);
        let found = changes(&review);
        assert_eq!(found.len(), 1, "{language} {first}: {found:?}");
        assert_eq!(found[0].0, "MOVE", "{language}: {found:?}");
        let named = ["first", "second"].iter().any(|name| found[0].1.to_lowercase().contains(&format!("'{name}'")));
        assert!(named, "{language}: {found:?}");
        assert_eq!(review["completeness"], "complete", "{language}");
    }
}

#[test]
fn a_definition_above_a_similar_one_is_the_only_change() {
    for (file, language, wasm, first, [old, new, _]) in cases() {
        let found = changes(&review(file, language, wasm, &old, &new));
        assert_eq!(found.len(), 1, "{language} {first}: {found:?}");
        assert_eq!(found[0].0, "ADDITION", "{language}: {found:?}");
    }
}

#[test]
fn a_definition_that_moved_and_was_edited_has_both_changes() {
    for (file, language, wasm, first, second) in [
        ("a.rs", "rust", "rust", "fn first(a: i32) -> i32 {\n    a - 7\n}\n\n", "fn second(a: i32) -> i32 {\n    a + 1\n}\n\n"),
        ("A.java", "java", "java", "class First {\n  int x = 7;\n}\n\n", "class Second {\n  int y = 1;\n}\n\n"),
    ] {
        let found = changes(&review(file, language, wasm, &format!("{first}{second}"),
            &format!("{second}{}", first.replace('7', "8"))));
        assert!(found.iter().any(|(kind, _)| kind == "MOVE"), "{language}: {found:?}");
        assert!(found.iter().any(|(kind, text)| kind == "MODIFICATION" && text.contains('8')), "{language}: {found:?}");
    }
}
