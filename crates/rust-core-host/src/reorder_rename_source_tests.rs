//! Source-judged regressions for release/v0.0.3-rc draft-promotion passes, driven through
//! the real registry-pinned JS/TS, Python and Go parser Wasm via the native review path.
//!
//! R1 (#242 follow-up): an exported declaration (`export function a(){}`) is an entity, not an
//! executable statement. Swapping two hoisted declarations is a MOVE, never a behaviour-changing
//! "Reorder statement" MODIFICATION.
//!
//! R3 (#245 follow-up): the same-id rename binder gate must recognise every language's parameter
//! list and the ordinary local binders (Python assignment targets, JS/Python loop binders, Go
//! `:=`/`var` names), while keeping #245's same-callable scoping requirement.
use serde_json::{json, Value};

fn review(file: &str, old: &str, new: &str) -> Value {
    let (language, wasm, extension) = match file.rsplit_once('.').map(|(_, ext)| ext) {
        Some("js") => ("javascript", "js_ts_parser.wasm", ".js"),
        Some("ts") => ("typescript", "js_ts_parser.wasm", ".ts"),
        Some("py") => ("python", "python_parser.wasm", ".py"),
        Some("go") => ("go", "go_parser.wasm", ".go"),
        Some("cpp") => ("cpp", "cpp_parser.wasm", ".cpp"),
        Some("java") => ("java", "java_parser.wasm", ".java"),
        Some("scala") => ("scala", "scala_parser.wasm", ".scala"),
        Some("dart") => ("dart", "dart_parser.wasm", ".dart"),
        Some("nut") => ("squirrel", "squirrel_parser.wasm", ".nut"),
        Some("hs") => ("haskell", "haskell_parser.wasm", ".hs"),
        Some("ex") => ("elixir", "elixir_parser.wasm", ".ex"),
        Some("sql") => ("sql", "sql_parser.wasm", ".sql"),
        Some("rs") => ("rust", "rust_parser.wasm", ".rs"),
        Some("css") => ("css", "css_parser.wasm", ".css"),
        Some("yaml") => ("yaml", "yaml_parser.wasm", ".yaml"),
        Some("xml") => ("xml", "xml_parser.wasm", ".xml"),
        Some("toml") => ("toml", "toml_parser.wasm", ".toml"),
        Some("ml") => ("ocaml", "ocaml_parser.wasm", ".ml"),
        Some("re") => ("reasonml", "reasonml_parser.wasm", ".re"),
        Some("scss") => ("scss", "scss_parser.wasm", ".scss"),
        Some("tf") => ("hcl", "terraform_parser.wasm", ".tf"),
        Some("pp") => ("puppet", "puppet_parser.wasm", ".pp"),
        Some("clj") => ("clojure", "clojure_parser.wasm", ".clj"),
        Some("r") => ("r", "r_parser.wasm", ".r"),
        Some("html") => ("html", "html_parser.wasm", ".html"),
        Some("kt") => ("kotlin", "kotlin_parser.wasm", ".kt"),
        Some("php") => ("php", "php_parser.wasm", ".php"),
        Some("lua") => ("lua", "lua_parser.wasm", ".lua"),
        Some("md") => ("markdown", "markdown_parser.wasm", ".md"),
        Some("c") => ("c", "cpp_parser.wasm", ".c"),
        Some("as") => ("assemblyscript", "assemblyscript_parser.wasm", ".as"),
        Some("groovy") => ("groovy", "groovy_parser.wasm", ".groovy"),
        Some("tsql") => ("tsql", "tsql_parser.wasm", ".tsql"),
        other => panic!("unsupported fixture extension {other:?}"),
    };
    let staged_dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
        .expect("full CI must provision trusted parser Wasm");
    let staged = std::path::Path::new(&staged_dir).join(wasm);
    assert!(staged.is_file(), "registry-pinned component absent: {}", staged.display());
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    std::fs::copy(staged, fixture.path().join(wasm)).expect("copy exact verified parser bytes");
    std::fs::write(
        fixture.path().join("parser_manifest.json"),
        json!({
            "schema_version": 1,
            "parsers": {
                language: {"plugin_id": language, "wasm": wasm, "extensions": [extension]}
            },
            "extension_index": {extension: language}
        }).to_string(),
    ).expect("test-only manifest for already-pinned component");
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), file, old, new, "{}",
        fixture.path().to_str().expect("UTF-8 fixture path"),
    ).expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid native response");
    let diff = response.get("diff").unwrap_or_else(||
        panic!("{language} review unexpectedly declined: {response:#}")
    ).clone();
    assert_eq!(diff["language"], language);
    assert_eq!(diff["is_fallback"], false, "{diff:#}");
    // Broken input: the parser may say what it could not read, and the review is a partial one then.
    let partial = diff["metadata"]["review_status"] == "partially_reviewed";
    assert!(partial || diff["parse_errors"] == json!([]), "{diff:#}");
    diff
}

fn records(diff: &Value) -> Vec<String> {
    diff["changes"].as_array().expect("changes array").iter().map(|change| format!(
        "{} {} {}",
        change["change_type"].as_str().unwrap_or(""),
        change["refactoring_kind"].as_str().unwrap_or("-"),
        change["description"].as_str().unwrap_or(""),
    )).collect()
}

fn assert_no_reorder_modification(records: &[String]) {
    assert!(records.iter().all(|record| !record.contains("Reorder")),
        "hoisted declarations reorder as a MOVE, not a behaviour change: {records:#?}");
}

fn has_move_of(records: &[String], node: &str) -> bool {
    records.iter().any(|record| record.starts_with("MOVE ") && record.contains(node))
}

fn has_rename(records: &[String], old: &str, new: &str) -> bool {
    records.iter().any(|record| record.starts_with("REFACTORING RENAME_VARIABLE ")
        && record.contains(&format!("'{old}' to '{new}'")))
}

// ---------------------------------------------------------------- R1: exported declarations

#[test]
fn js_exported_function_swap_is_a_move_not_a_statement_reorder() {
    let old = "export function a(){return 1;}\nexport function b(){return 2;}\n";
    let new = "export function b(){return 2;}\nexport function a(){return 1;}\n";
    let records = records(&review("code.js", old, new));
    assert_no_reorder_modification(&records);
    assert!(has_move_of(&records, " 'b'") || has_move_of(&records, " 'a'"), "{records:#?}");
}

#[test]
fn ts_exported_function_pure_move_is_a_move() {
    let old = "export function a(): number { return 1; }\nexport function b(): number { return 2; }\n";
    let new = "export function b(): number { return 2; }\nexport function a(): number { return 1; }\n";
    let records = records(&review("code.ts", old, new));
    assert_no_reorder_modification(&records);
    assert!(has_move_of(&records, " 'b'") || has_move_of(&records, " 'a'"), "{records:#?}");
}

#[test]
fn ts_exported_function_move_plus_edit_reports_move_and_edit() {
    let old = "export function a(): number { return 1; }\nexport function b(): number { return 2; }\n";
    let new = "export function b(): number { return 3; }\nexport function a(): number { return 1; }\n";
    let records = records(&review("code.ts", old, new));
    assert_no_reorder_modification(&records);
    assert!(has_move_of(&records, " 'b'") || has_move_of(&records, " 'a'"), "{records:#?}");
    assert!(records.iter().any(|record| !record.starts_with("MOVE ")),
        "the body edit must still surface: {records:#?}");
}

#[test]
fn ts_exported_adjacent_sibling_reorder_is_a_move() {
    let old = "export function a(): number { return 1; }\nexport function b(): number { return 2; }\nexport function c(): number { return 3; }\n";
    let new = "export function a(): number { return 1; }\nexport function c(): number { return 3; }\nexport function b(): number { return 2; }\n";
    let records = records(&review("code.ts", old, new));
    assert_no_reorder_modification(&records);
    assert!(has_move_of(&records, " 'b'") || has_move_of(&records, " 'c'"), "{records:#?}");
}

#[test]
fn js_unexported_function_swap_stays_a_move() {
    let old = "function a(){return 1;}\nfunction b(){return 2;}\n";
    let new = "function b(){return 2;}\nfunction a(){return 1;}\n";
    let records = records(&review("code.js", old, new));
    assert_no_reorder_modification(&records);
    assert!(has_move_of(&records, "function '"), "{records:#?}");
}

#[test]
fn js_executable_statement_swap_still_reports_a_reorder() {
    let old = "let x = 1;\nx += 2;\nx *= 3;\n";
    let new = "let x = 1;\nx *= 3;\nx += 2;\n";
    let records = records(&review("code.js", old, new));
    assert!(records.iter().any(|record| record.starts_with("MODIFICATION ")
        && record.contains("Reorder statement")),
        "executable statement order changes behaviour: {records:#?}");
}

// ---------------------------------------------------------------- R3: rename binder gate

#[test]
fn python_local_assignment_rename_is_a_variable_rename() {
    let old = "def f():\n    start = now()\n    return start\n";
    let new = "def f():\n    start_time = now()\n    return start_time\n";
    let records = records(&review("code.py", old, new));
    assert!(has_rename(&records, "start", "start_time"), "{records:#?}");
    assert!(records.iter().all(|record| !record.contains("Change name") && !record.starts_with("MODIFICATION - Change '")), "{records:#?}");
}

#[test]
fn js_for_of_binder_rename_is_a_variable_rename() {
    let old = "for (const file of d) { use(file) }\n";
    let new = "for (const file_name of d) { use(file_name) }\n";
    let records = records(&review("code.js", old, new));
    assert!(has_rename(&records, "file", "file_name"), "{records:#?}");
    assert!(records.iter().all(|record| record.starts_with("REFACTORING RENAME_VARIABLE ")),
        "the binder and its use are one rename: {records:#?}");
}

#[test]
fn go_parameter_rename_is_a_variable_rename_without_spurious_move() {
    let old = "package main\n\nfunc add(a, b int) int { return a + b }\n";
    let new = "package main\n\nfunc add(a, y int) int { return a + y }\n";
    let records = records(&review("code.go", old, new));
    assert!(has_rename(&records, "b", "y"), "{records:#?}");
    assert!(records.iter().all(|record| !record.starts_with("DELETION ")
        && !record.starts_with("ADDITION ") && !record.starts_with("MOVE ")), "{records:#?}");
}

#[test]
fn python_parameter_rename_does_not_leak_into_an_independent_callable() {
    // #245 scoping: `f(a) -> f(b)` must not drag an unrelated `g`'s `a -> b` read edit along.
    let old = "def f(a):\n    return a\n\ndef g():\n    return a\n";
    let new = "def f(b):\n    return b\n\ndef g():\n    return b\n";
    let records = records(&review("code.py", old, new));
    assert!(has_rename(&records, "a", "b"), "{records:#?}");
    assert!(records.iter().any(|record| !record.starts_with("REFACTORING ")),
        "g's independent read edit must still surface: {records:#?}");
}

#[test]
fn python_for_loop_binder_rename_is_a_variable_rename() {
    let old = "def f(items):\n    for item in items:\n        use(item)\n";
    let new = "def f(items):\n    for entry in items:\n        use(entry)\n";
    let records = records(&review("code.py", old, new));
    assert!(has_rename(&records, "item", "entry"), "{records:#?}");
    assert!(records.iter().all(|record| record.starts_with("REFACTORING RENAME_VARIABLE ")),
        "{records:#?}");
}

#[test]
fn go_short_var_declaration_rename_is_a_variable_rename() {
    // (The Go parser omits an empty `parameter_list`, so a parameterless `func f()` has no
    // callable scope to anchor a local rename; this fixture takes one parameter.)
    let old = "package main\n\nfunc f(n int) int {\n\tx := n\n\treturn x\n}\n";
    let new = "package main\n\nfunc f(n int) int {\n\tcount := n\n\treturn count\n}\n";
    let records = records(&review("code.go", old, new));
    assert!(has_rename(&records, "x", "count"), "{records:#?}");
    assert!(records.iter().all(|record| record.starts_with("REFACTORING RENAME_VARIABLE ")),
        "{records:#?}");
}

#[test]
fn python_read_of_an_outer_name_is_not_a_local_rename() {
    // No binder of `limit` inside `f`: the edited read is a real reference change.
    let old = "def f(x):\n    y = x\n    return limit\n";
    let new = "def f(x):\n    y = x\n    return maximum\n";
    let records = records(&review("code.py", old, new));
    assert!(records.iter().all(|record| !record.contains("RENAME_VARIABLE")), "{records:#?}");
}

// ------------------------------------------------- #317: nested Python binders, C/C++ locals

fn controls_fixture(name: &str) -> String {
    let path = format!(
        "{}/../../tests/fixtures/external/admission/cases/controls/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

fn assert_single_rename(records: &[String], old: &str, new: &str) {
    assert!(has_rename(records, old, new), "{records:#?}");
    assert!(
        records.iter().all(|record| !record.starts_with("ADDITION ")
            && !record.starts_with("DELETION ")
            && !record.contains("Change name") && !record.starts_with("MODIFICATION - Change '")),
        "a local rename is one RENAME_VARIABLE, not add/delete/identifier edits: {records:#?}"
    );
}

#[test]
fn python_assignment_rename_inside_an_if_is_one_variable_rename() {
    // The assignment is labelled by its target, so the matcher deleted and re-added it; the
    // binder pair is recovered from the owner pair and the owner's add/delete goes with it.
    let old = "def f(t):\n    if t:\n        d = t\n        return d\n";
    let new = "def f(t):\n    if t:\n        g = t\n        return g\n";
    assert_single_rename(&records(&review("code.py", old, new)), "d", "g");
}

#[test]
fn humanevalpack_python_local_rename_is_one_variable_rename() {
    let old = controls_fixture("python-local-rename-old.py");
    let new = controls_fixture("python-local-rename-new.py");
    assert_single_rename(&records(&review("fixture.py", &old, &new)), "distance", "gap");
}

#[test]
fn cpp_init_declarator_rename_is_one_variable_rename() {
    let old = "int f(int n){\n    int j = n;\n    return j;\n}\n";
    let new = "int f(int n){\n    int k = n;\n    return k;\n}\n";
    assert_single_rename(&records(&review("code.cpp", old, new)), "j", "k");
}

#[test]
fn humanevalpack_cpp_local_rename_is_one_variable_rename() {
    // `int i,j;`: a bare declarator under a `declaration`; the reads are in the
    // `function_definition` body, whose parameters sit in its `function_declarator`.
    let old = controls_fixture("cpp-local-rename-old.cpp");
    let new = controls_fixture("cpp-local-rename-new.cpp");
    assert_single_rename(&records(&review("fixture.cpp", &old, &new)), "j", "k");
}

#[test]
fn identifier_edits_that_change_behaviour_are_not_renames() {
    let cases = [
        // The binder is renamed but its read is not.
        ("a.py", "def f(t):\n    if t:\n        d = abs(t)\n        return d\n",
                 "def f(t):\n    if t:\n        g = abs(t)\n        return d\n"),
        // The new name is already bound in the scope (a swap, core #316).
        ("b.py", "def f(t):\n    g = 1\n    if t:\n        d = abs(t)\n        return d + g\n",
                 "def f(t):\n    g = 1\n    if t:\n        g = abs(t)\n        return g + g\n"),
        ("c.cpp", "int f(int n){\n    int j = n;\n    return j;\n}\n",
                  "int f(int n){\n    int k = n;\n    return j;\n}\n"),
        // Two existing locals exchange roles.
        ("d.cpp", "int f(int n){\n    int i,j;\n    j = n; i = 2;\n    return j;\n}\n",
                  "int f(int n){\n    int i,j;\n    i = n; j = 2;\n    return i;\n}\n"),
    ];
    for (file, old, new) in cases {
        let records = records(&review(file, old, new));
        assert!(records.iter().all(|record| !record.contains("RENAME_VARIABLE")),
            "{file}: {records:#?}");
        assert!(!records.is_empty(), "{file}: the edit must still surface");
    }
}

#[test]
/// Playground sweep: Java/Dart `formal_parameter` and Scala/Squirrel `parameter` renames were each
/// reported three times (delete + insert + rename), and Dart also repeated the body references as
/// identifier updates because its params sit in a `function_signature` beside the body.
fn parameter_renames_are_reported_once_per_parameter() {
    for (file, old, new) in [
        ("A.java", "class A {\n    public int add(int a, int b) {\n        return a + b;\n    }\n}\n",
                   "class A {\n    public int add(int first, int second) {\n        return first + second;\n    }\n}\n"),
        ("a.scala", "object A {\n  def add(a: Int, b: Int): Int = a + b\n}\n",
                    "object A {\n  def add(x: Int, y: Int): Int = x + y\n}\n"),
        ("a.dart", "int add(int a, int b) {\n  return a + b;\n}\n",
                   "int add(int x, int y) {\n  return x + y;\n}\n"),
        ("a.nut", "function add(a, b) {\n    return a + b;\n}\n",
                  "function add(x, y) {\n    return x + y;\n}\n"),
    ] {
        let diff = review(file, old, new);
        let records = records(&diff);
        assert_eq!(records.len(), 2, "{file}: {records:#?}");
        assert!(records.iter().all(|r| r.starts_with("REFACTORING RENAME_VARIABLE")), "{file}: {records:#?}");
    }
}

/// Playground sweep: renaming Go parameters that share a type (`a, b int` -> `x, y int`) reported
/// the untouched `int` as moved onto itself.
#[test]
fn unchanged_shared_parameter_type_is_not_moved() {
    let diff = review(
        "a.go",
        "package main\n\nfunc add(a, b int) int {\n\treturn a + b\n}\n",
        "package main\n\nfunc add(x, y int) int {\n\treturn x + y\n}\n",
    );
    let records = records(&diff);
    assert!(!records.iter().any(|r| r.starts_with("MOVE")), "{records:?}");
    assert_eq!(records.iter().filter(|r| r.contains("RENAME")).count(), 2, "{records:?}");
}

/// Playground sweep: definitions written as ordinary forms are described by their keyword,
/// not their grammar node (`list_lit('multiply')`, `call('multiply')`, `binary_operator(...)`).
#[test]
fn definition_forms_are_described_by_their_keyword() {
    for (file, old, new, expected) in [
        ("a.clj", "(defn add [a b] (+ a b))\n",
         "(defn add [a b] (+ a b))\n\n(defn multiply [a b] (* a b))\n", "Add defn 'multiply'"),
        ("a.ex", "defmodule M do\n  def add(a, b), do: a + b\nend\n",
         "defmodule M do\n  def add(a, b), do: a + b\n  def multiply(a, b), do: a * b\nend\n",
         "Add def 'multiply'"),
        ("a.r", "add <- function(a, b) a + b\n",
         "add <- function(a, b) a + b\n\nmultiply <- function(a, b) a * b\n", "Add function 'multiply'"),
    ] {
        let records = records(&review(file, old, new));
        assert!(records.iter().any(|r| r.ends_with(expected)), "{file}: {records:?}");
        assert!(!records.iter().any(|r| r.contains("list_lit('multiply')")
            || r.contains("call('multiply')") || r.contains("binary_operator('multiply')")), "{file}: {records:?}");
    }
}

/// Playground sweep: a block body rewritten as an expression body (`do ... end` -> `do:`,
/// dropped braces, `{ return a + b }` -> `= a + b`) read as unrelated deletes and inserts.
#[test]
fn block_body_to_expression_body_is_named() {
    for (file, old, new, expected) in [
        ("a.ex", "defmodule M do\n  def add(a, b) do\n    a + b\n  end\nend\n",
         "defmodule M do\n  def add(x, y), do: x + y\nend\n",
         "Convert block body to expression body: do block 'do a + b end' -> keywords 'do: x + y'"),
        ("a.r", "add <- function(a, b) {\n  a + b\n}\n", "add <- function(x, y) x + y\n",
         "Convert block body to expression body: braced expression '{ a + b }' -> expression 'x + y'"),
        ("a.kt", "fun add(a: Int, b: Int): Int {\n    return a + b\n}\n", "fun add(x: Int, y: Int): Int = x + y\n",
         "Convert block body to expression body: return 'return a + b' -> statement 'x + y'"),
    ] {
        let records = records(&review(file, old, new));
        assert!(records.iter().any(|r| r.ends_with(expected)), "{file}: {records:?}");
        assert!(!records.iter().any(|r| r.starts_with("DELETION") || r.starts_with("ADDITION")), "{file}: {records:?}");
    }
    // A body whose expression changed is not a change of form.
    let changed = records(&review("a.ex", "defmodule M do\n  def add(a, b) do\n    a + b\n  end\nend\n",
        "defmodule M do\n  def add(a, b), do: a * b\nend\n"));
    assert!(!changed.iter().any(|r| r.contains("Convert block body")), "{changed:?}");
}

/// Playground sweep: a signature change was reported twice (Python: `Change signature` plus a
/// `parameters` update) or as loose parts (PHP: each typed parameter and the return type).
#[test]
fn signature_changes_say_what_the_signature_became() {
    let python = records(&review("a.py", "def greet(name):\n    print(name)\n",
        "def greet(name: str) -> None:\n    print(name)\n"));
    assert_eq!(python, vec!["REFACTORING CHANGE_SIGNATURE Change signature of function 'greet' from \
        'def greet(name)' to 'def greet(name: str) -> None'"], "{python:?}");

    // A parameter added outright, and the argument added at its call site.
    let c = records(&review("a.c", "void greet(const char *name) {\n    puts(name);\n}\n\nint main(void) {\n    greet(\"W\");\n    return 0;\n}\n",
        "void greet(const char *name, bool excited) {\n    puts(name);\n}\n\nint main(void) {\n    greet(\"W\", true);\n    return 0;\n}\n"));
    assert!(c.iter().any(|r| r.ends_with("Change signature of function 'greet' from \
        'void greet(const char *name)' to 'void greet(const char *name, bool excited)'")), "{c:?}");
    assert!(c.iter().any(|r| r.ends_with("Add true to call 'greet(\"W\", true)'")), "{c:?}");

    let php = records(&review("a.php", "<?php\nfunction greet($name) {\n    echo $name;\n}\n",
        "<?php\nfunction greet(string $name): void {\n    echo $name;\n}\n"));
    assert_eq!(php, vec!["MODIFICATION - Change signature of function 'greet' from \
        'function greet($name)' to 'function greet(string $name): void'"], "{php:?}");
}

/// Methods of the same name in different classes are different functions. A change to one method
/// used to report every pair of same-named methods whose signatures differ, plus a
/// `Rename variable` for each parameter that differed.
#[test]
fn a_signature_change_does_not_compare_methods_of_other_classes() {
    let source = "class A:\n    def go(self) -> str:\n        return 'a'\n\n    def usage(self, ctx: int) -> list[str]:\n        return []\n\n\n\
        class B(A):\n    def go(self, ctx: int) -> str:\n        return 'b'\n";
    let changed = records(&review("a.py", source,
        &source.replace("ctx: int) -> list", "ctx: int, short: bool) -> list")));
    assert_eq!(changed, vec!["REFACTORING CHANGE_SIGNATURE Change signature of function 'usage' from \
        'def usage(self, ctx: int) -> list[str]' to 'def usage(self, ctx: int, short: bool) -> list[str]'"], "{changed:?}");

    // The method that did change is compared with itself, not with the first of its name.
    let changed = records(&review("a.py", source,
        &source.replace("def go(self, ctx: int) -> str", "def go(self, ctx: int, n: int) -> str")));
    assert_eq!(changed, vec!["REFACTORING CHANGE_SIGNATURE Change signature of function 'go' from \
        'def go(self, ctx: int) -> str' to 'def go(self, ctx: int, n: int) -> str'"], "{changed:?}");

    // Classes of one shape, where the matcher crosses the two `__init__`s.
    let old = "class Egg:\n    def __init__(self, foo: str, /, bar=None, egg: int = 1):\n        self.foo = foo\n        self.bar = bar\n\n\n\
        class Bird:\n    def __init__(self, name, eats, fly=True):\n        self.name = name\n        self.eats = eats\n        self.fly = fly\n";
    let changed = records(&review("a.py", old,
        &old.replace("bar=None", "bar: int | None = None").replace("class Bird", "class Dodo")));
    assert!(!changed.iter().any(|r| r.contains("'eats'") || r.contains("def __init__(self, name, eats, fly=True)'")), "{changed:?}");

    // The body moved up to the signature's line adds no annotation.
    let changed = records(&review("a.py", "def f(a: int) -> int:\n    ...\n\n\ndef g(a):\n    return a\n",
        "def f(a: int) -> int: ...\n\n\ndef g(a): return a\n"));
    assert!(changed.is_empty(), "{changed:?}");
}

/// Playground sweep: Lua repeated a rename as a delete plus insert and left a rewritten call
/// unnamed and in pieces; Java repeated one rename line per method; Go read an inlined
/// variable as two deletes and an insert.
#[test]
fn renames_and_inlinings_are_reported_once() {
    let lua = records(&review("a.lua", "function add(a, b)\n    return a + b\nend\n",
        "function add(x, y)\n    return x + y\nend\n"));
    assert!(!lua.iter().any(|r| r.starts_with("DELETION") || r.starts_with("ADDITION")), "{lua:?}");
    assert!(lua.iter().any(|r| r.ends_with("Rename variable 'a' to 'x' in function 'add'")), "{lua:?}");

    let call = records(&review("a.lua", "function greet(name)\n    print(\"Hello, \" .. name)\nend\n",
        "function greet(name)\n    print(string.format(\"Hello, %s!\", name))\nend\n"));
    assert_eq!(call, vec!["MODIFICATION - Replace string concatenation with a format call: expression '\"Hello, \" .. name' -> \
        call 'string.format(\"Hello, %s!\", name)'"], "{call:?}");

    let java = records(&review("A.java",
        "class C {\n  int add(int a, int b) { return a + b; }\n  int mul(int a, int b) { return a * b; }\n}\n",
        "class C {\n  int add(int p, int q) { return p + q; }\n  int mul(int p, int q) { return p * q; }\n}\n"));
    assert!(java.iter().any(|r| r.ends_with("Rename variable 'a' to 'p' in function 'add'")), "{java:?}");
    assert!(java.iter().any(|r| r.ends_with("Rename variable 'a' to 'p' in function 'mul'")), "{java:?}");

    let go = records(&review("a.go",
        "package main\n\nfunc main() {\n\tresult := add(3, 4)\n\tfmt.Println(result)\n}\n",
        "package main\n\nfunc main() {\n\tfmt.Println(add(3, 4))\n}\n"));
    assert_eq!(go, vec!["MODIFICATION - Inline variable 'result': call 'fmt.Println(result)' -> \
        call 'fmt.Println(add(3, 4))'"], "{go:?}");
    // The same inlining beside an added statement arrives as two deletes and an insert.
    let go = records(&review("a.go",
        "package main\n\nfunc main() {\n\tresult := add(3, 4)\n\tfmt.Println(result)\n}\n",
        "package main\n\nfunc main() {\n\tfmt.Println(add(3, 4))\n\tfmt.Println(sub(10, 3))\n}\n"));
    assert!(go.iter().any(|r| r.contains("Inline variable 'result': ")), "{go:?}");
    assert!(!go.iter().any(|r| r.starts_with("DELETION")), "{go:?}");
}

/// Playground sweep: an edited paragraph and a property written in shorthand read as a delete
/// plus an insert.
#[test]
fn similar_sibling_replacements_are_one_update() {
    let ts = records(&review("a.ts", "function f(id) {\n  return { id: id, name: \"A\" };\n}\n",
        "function f(id) {\n  return { id, name: \"A\" };\n}\n"));
    assert_eq!(ts.len(), 1, "{ts:?}");
    assert!(ts[0].starts_with("MODIFICATION - Use shorthand property: key '"), "{ts:?}");
    // An interface inserted above shifts the function; the pair is still found.
    let ts = records(&review("a.ts", "function f(id) {\n  return { id: id, name: \"A\" };\n}\n",
        "interface U {\n  id: number;\n}\n\nfunction f(id) {\n  return { id, name: \"A\" };\n}\n"));
    assert!(ts.iter().any(|r| r.starts_with("MODIFICATION - Use shorthand property: key '")), "{ts:?}");
    assert!(!ts.iter().any(|r| r.starts_with("DELETION")), "{ts:?}");

    let md = records(&review("a.md", "# T\n\nWelcome to the docs.\n\n## I\n\nRun it.\n",
        "# T\n\nWelcome to the docs. This guide helps you get up and running.\n\nNew here.\n\n## I\n\nRun it.\n"));
    assert!(md.iter().any(|r| r.starts_with("MODIFICATION - Change paragraph 'Welcome to the docs.' to ")), "{md:?}");
    assert!(!md.iter().any(|r| r.starts_with("DELETION")), "{md:?}");
}

/// Playground sweep: a renamed CSS property and PowerShell parameters moved into a `param`
/// block read as a delete plus an insert; an inserted operator expression was named by the
/// first identifier inside it.
#[test]
fn renamed_slots_and_inserted_expressions_are_named() {
    let css = records(&review("a.css", ".b {\n  background: blue;\n  color: white;\n}\n",
        ".b {\n  background-color: #2563eb;\n  color: white;\n}\n"));
    assert!(css.iter().any(|r| r.contains("Change declaration 'background' to 'background-color'")), "{css:?}");
    assert!(!css.iter().any(|r| r.starts_with("DELETION") || r.starts_with("ADDITION")), "{css:?}");

    let hs = records(&review("a.hs", "greet :: String -> String\ngreet name = \"Hello, \" ++ name\n",
        "greet :: String -> String\ngreet name = \"Hello, \" ++ name ++ \"!\"\n"));
    assert!(!hs.iter().any(|r| r.contains("expression 'name'")), "{hs:?}");
    assert!(hs.iter().any(|r| r.contains("expression 'name ++ \"!\"'")), "{hs:?}");
}

/// Playground sweep, pattern 6: wrapping existing content in a new element said only
/// `Insert -> element('header')`; a replacement that re-houses content is not a wrap.
#[test]
fn wrapping_existing_content_is_described_as_a_wrap() {
    let html = records(&review(
        "a.html",
        "<body>\n  <h1>Hello</h1>\n  <p>Welcome.</p>\n</body>\n",
        "<body>\n  <header>\n    <h1>Hello</h1>\n  </header>\n  <p>Welcome.</p>\n</body>\n",
    ));
    assert!(html.iter().any(|r| r.ends_with("Wrap element 'h1' in element 'header'")), "{html:?}");
    assert!(!html.iter().any(|r| r.contains("Add element 'header'")), "{html:?}");

    let js = records(&review("a.js", "var PI = 3.14159;\n", "const PI = 3.14159;\n"));
    assert!(!js.iter().any(|r| r.contains("Wrap ")), "{js:?}");
    // ...it is one declaration whose keyword changed, not a delete plus an insert.
    assert_eq!(
        js,
        vec!["MODIFICATION - Change declaration keyword var -> const: variable 'var PI = 3.14159;' -> variable 'const PI = 3.14159;'"],
        "{js:?}"
    );
}

/// Playground sweep: Haskell (`variable` binders in `patterns`) and Elixir (parameters in the
/// `def` head call's `arguments`) reported every parameter and every use as an identifier update.
#[test]
fn haskell_and_elixir_parameter_renames_are_one_rename_per_parameter() {
    for (file, old, new, place) in [
        ("a.hs", "add a b = a + b\n", "add x y = x + y\n", " in function 'add'"),
        ("a.ex", "defmodule M do\n  def add(a, b) do\n    a + b\n  end\nend\n",
                 "defmodule M do\n  def add(x, y) do\n    x + y\n  end\nend\n", ""),
    ] {
        let records = records(&review(file, old, new));
        assert_eq!(records, vec![
            format!("REFACTORING RENAME_VARIABLE Rename variable 'a' to 'x'{place}"),
            format!("REFACTORING RENAME_VARIABLE Rename variable 'b' to 'y'{place}"),
        ], "{file}");
    }
}

#[test]
fn elixir_rename_does_not_absorb_a_changed_computation() {
    let records = records(&review(
        "a.ex",
        "defmodule M do\n  def add(a, b) do\n    a + b\n  end\nend\n",
        "defmodule M do\n  def add(x, y) do\n    x * y\n  end\nend\n",
    ));
    assert!(records.iter().any(|r| r.contains("operator '+' to '*'")), "{records:#?}");
}

/// Playground sweep: a parent clause / keyed container repeated what its reported children say.
#[test]
fn sql_clause_and_keyed_container_updates_are_not_repeated() {
    let records = records(&review("a.sql",
        "SELECT id, name, email\nFROM users\nWHERE active = 1;\n",
        "SELECT\n    u.id,\n    u.name,\n    u.email,\n    o.total AS order_total\nFROM users u\nLEFT JOIN orders o ON o.user_id = u.id\nWHERE u.active = 1\nORDER BY u.name;\n"));
    assert!(!records.iter().any(|r| r.contains("Change 'FROM ") || r.contains("FROM clause")), "{records:#?}");
    assert!(records.iter().any(|r| r.contains("table 'users' to 'users u'")), "{records:#?}");
    assert!(records.iter().any(|r| r.contains("Add join ")), "{records:#?}");
    assert!(records.iter().any(|r| r.contains("Add ORDER BY clause ")), "{records:#?}");

    let records = records_of("a.tf",
        "resource \"aws_instance\" \"web\" {\n  ami           = \"ami-123\"\n  instance_type = \"t2.micro\"\n}\n",
        "resource \"aws_instance\" \"web\" {\n  ami           = \"ami-123\"\n  instance_type = \"t3.small\"\n}\n");
    assert_eq!(records, vec!["MODIFICATION - Change instance_type from 't2.micro' to 't3.small' in resource 'aws_instance web'".to_string()]);

    let records = records_of("a.pp",
        "class greeting {\n  notify { 'greeting':\n    message => 'Hello, World!',\n  }\n}\n",
        "class greeting (\n  String $message = 'Hello, World!',\n) {\n  notify { 'greeting':\n    message => $message,\n  }\n}\n");
    assert!(!records.iter().any(|r| r.contains("parameter_list")), "{records:#?}");
    assert!(records.iter().any(|r| r.starts_with("MODIFICATION - Change message from 'Hello, World!' to ")), "{records:#?}");
    assert_eq!(records.len(), 2, "{records:#?}");
}

/// Playground sweep (2026-12-22): a column added to a T-SQL select list was carried only by a
/// whole-`select_clause` update that also repeated every per-column update.
#[test]
fn a_tsql_select_list_update_is_not_repeated_by_its_clause() {
    let records = records_of("a.tsql",
        "SELECT id, name, email\nFROM users\nWHERE active = 1;\n",
        "SELECT\n    u.id,\n    u.name,\n    u.email,\n    COUNT(o.id) AS order_count\nFROM users u\nLEFT JOIN orders o ON o.user_id = u.id\nWHERE u.active = 1\nGROUP BY u.id, u.name, u.email\nORDER BY order_count DESC;\n");
    assert!(!records.iter().any(|r| r.contains("select clause")), "{records:#?}");
    assert!(records.iter().any(|r| r.contains("Add select item 'COUNT(o.id) AS order_count'")), "{records:#?}");
    assert!(records.iter().any(|r| r.contains("select item 'id' to 'u.id'")), "{records:#?}");
    assert_eq!(records.iter().filter(|r| r.contains("order_count")).count(), 2, "{records:#?}");

    // A column qualified beside a column added: the addition was dropped as "covered".
    let records = records_of("a.tsql", "SELECT a, b\nFROM t;\n", "SELECT x.a, b, c\nFROM t;\n");
    assert_eq!(records, vec![
        "MODIFICATION - Change select item 'a' to 'x.a'".to_string(),
        "ADDITION - Add select item 'c'".to_string(),
    ]);

    // A removed column is one deletion; the clause does not repeat it.
    let records = records_of("a.tsql", "SELECT a, b\nFROM t;\n", "SELECT a\nFROM t;\n");
    assert_eq!(records, vec!["DELETION - Remove select item 'b'".to_string()]);
}

fn records_of(file: &str, old: &str, new: &str) -> Vec<String> {
    records(&review(file, old, new))
}

/// Playground sweep: a changed value did not say which key it belongs to.
#[test]
fn value_updates_name_their_key() {
    for (file, old, new) in [
        ("a.yaml", "app:\n  version: \"1.0\"\n  host: localhost\n", "app:\n  version: \"2.0\"\n  host: 0.0.0.0\n"),
        ("a.xml", "<config>\n  <version>1.0</version>\n  <host>localhost</host>\n</config>\n", "<config>\n  <version>2.0</version>\n  <host>0.0.0.0</host>\n</config>\n"),
        ("a.toml", "[server]\nport = 8080\n", "[server]\nport = 9090\n"),
        ("a.ml", "let answer = 41\n", "let answer = 42\n"),
        ("a.re", "let greeting = \"old\";\n", "let greeting = \"new\";\n"),
        ("a.scss", "$primary: blue;\n.button {\n  color: white;\n  padding: 10px;\n}\n", "$primary: #2563eb;\n.button {\n  color: $white;\n  padding: 8px 16px;\n}\n"),
    ] {
        let records = records(&review(file, old, new));
        assert!(!records.is_empty(), "{file}");
        for record in &records {
            assert!([" in ", "app.version", "app.host", "server.port", "$primary"].iter().any(|key| record.contains(key)),
                "{file}: value update names no key: {records:#?}");
        }
    }
}

/// Playground sweep: a short expression rewrite was reported whole AND in pieces.
#[test]
fn quoted_expression_rewrite_is_not_repeated_in_pieces() {
    let records = records_of("a.rs",
        "fn square(n: i32) -> i32 {\n    n * n\n}\n",
        "fn square(n: i32) -> i32 {\n    n.pow(2)\n}\n");
    assert!(records.iter().any(|r| r.contains("expression 'n * n' -> call 'n.pow(2)'")), "{records:#?}");
    assert!(!records.iter().any(|r| r.contains("field_expression") || r.contains("arguments(")), "{records:#?}");

    // A description that names a property (not its text) does not absorb the value edit inside.
    let records = records_of("a.css",
        ".b {\n  background: darkblue;\n}\n",
        ".b {\n  background-color: #1d4ed8;\n}\n");
    assert!(records.iter().any(|r| r.contains("#1d4ed8")), "{records:#?}");
}

/// Local playground sweep (not CI): `INTENTUMDIFF_SWEEP_CASES=<cases.json>` runs every example through the
/// native review with the staged manifest and writes one JSON line per case to `INTENTUMDIFF_SWEEP_OUT`.
#[test]
fn local_playground_sweep() {
    let (Ok(cases), Ok(out)) = (std::env::var("INTENTUMDIFF_SWEEP_CASES"), std::env::var("INTENTUMDIFF_SWEEP_OUT")) else { return };
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").unwrap();
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(cases).unwrap()).unwrap();
    let mut lines = Vec::new();
    for case in cases {
        let raw = crate::live_server::live_diff_contents_impl(
            env!("CARGO_MANIFEST_DIR"), case["filename"].as_str().unwrap(),
            case["old"].as_str().unwrap(), case["new"].as_str().unwrap(), "{}", &dir);
        let response: Value = raw.ok().and_then(|r| serde_json::from_str(&r).ok()).unwrap_or(Value::Null);
        lines.push(json!({"language": case["language"], "diff": response.get("diff").cloned().unwrap_or(response)}).to_string());
    }
    std::fs::write(out, lines.join("\n")).unwrap();
}

/// Swapping two named blocks of a block-structured configuration is a move of one of them;
/// it used to be dropped as a low-signal reorder, leaving an unexplained source change.
#[test]
fn swapped_named_blocks_are_a_move() {
    let block = |name: &str| format!("resource \"aws_s3_bucket\" \"{name}\" {{\n  bucket = \"{name}\"\n}}\n\n");
    let old = format!("{}{}{}", block("logs"), block("data"), block("tmp"));
    let new = format!("{}{}{}", block("data"), block("logs"), block("tmp"));
    let diff = review("main.tf", &old, &new);
    assert!(diff.get("incomplete").is_none_or(Value::is_null), "{diff}");
    assert_eq!(
        records(&diff),
        ["MOVE - Move resource 'aws_s3_bucket data' from sibling 1 to 0"],
        "{diff}"
    );
}

/// Playground sweep: `var` -> `const` and a function declaration rewritten as an arrow function
/// were bare node-type updates.
#[test]
fn declaration_form_rewrites_are_named() {
    assert_eq!(
        records_of("a.js", "var PI = 3.14159;\n", "const PI = 3.14159;\n"),
        ["MODIFICATION - Change declaration keyword var -> const: variable 'var PI = 3.14159;' -> variable 'const PI = 3.14159;'"]
    );
    assert_eq!(
        records_of(
            "a.js",
            "function area(r) {\n  return r * r;\n}\n",
            "const area = (r) => r * r;\n",
        ),
        ["MODIFICATION - Convert function to arrow function: function 'area' -> variable 'const area = (r) => r * r;'"]
    );
}

/// Playground sweep: annotating an attribute assignment was a bare update.
#[test]
fn an_added_type_annotation_is_named() {
    assert_eq!(
        records_of(
            "a.py",
            "class C:\n    def f(self):\n        self.count = 0\n",
            "class C:\n    def f(self):\n        self.count: int = 0\n",
        ),
        ["ADDITION - Add type annotation 'int' to assignment 'self.count: int = 0'"]
    );
}

/// A truncated statement (`return 1;` -> `return`) loses its value. The lost value used to be
/// folded into the statement's same-label modification, which was then dropped as redundant,
/// leaving an incomplete review with nothing reported.
#[test]
fn a_value_lost_from_a_same_label_statement_is_reported() {
    let diff = review(
        "probe.as",
        "export function answer(): i32 { return 1; }\n",
        "export function answer(: i32 { return\n",
    );
    assert!(!records(&diff).is_empty(), "{diff}");
    assert_ne!(diff["incomplete"]["reason"], "unexplained_source_delta", "{diff}");
}

/// Local debugging aid (no-op unless env vars are set): write the old/new semantic trees of
/// one source pair. INTENTUMDIFF_TREE_WASM names the component, INTENTUMDIFF_TREE_PAIR a JSON
/// `{filename, language, old, new}` and INTENTUMDIFF_TREE_OUT the output file.
#[test]
fn local_tree_dump() {
    let (Ok(wasm), Ok(pair), Ok(out)) = (
        std::env::var("INTENTUMDIFF_TREE_WASM"),
        std::env::var("INTENTUMDIFF_TREE_PAIR"),
        std::env::var("INTENTUMDIFF_TREE_OUT"),
    ) else {
        return;
    };
    let case: Value = serde_json::from_str(&std::fs::read_to_string(pair).unwrap()).unwrap();
    let name = case["filename"].as_str().unwrap();
    let (old, new) = crate::run_python_wasm_process_pair(
        &wasm, case["old"].as_str().unwrap(), "", name, case["new"].as_str().unwrap(), "", name,
        u64::MAX / 4, 64 << 20, case["language"].as_str().unwrap(),
    )
    .unwrap();
    std::fs::write(out, format!("{old}\n{new}")).unwrap();
}

/// Playground sweep: a square rewritten as a power, and a parameter taken by const reference,
/// were bare updates.
#[test]
fn power_and_const_reference_rewrites_are_named() {
    assert_eq!(
        records_of("a.rs", "fn sq(n: i32) -> i32 {\n    n * n\n}\n", "fn sq(n: i32) -> i32 {\n    n.pow(2)\n}\n"),
        ["MODIFICATION - Replace self-multiplication with a power: expression 'n * n' -> call 'n.pow(2)'"]
    );
    assert_eq!(
        records_of(
            "a.cpp",
            "void greet(std::string name) {\n  print(name);\n}\n",
            "void greet(const std::string& name) {\n  print(name);\n}\n",
        ),
        ["MODIFICATION - Pass 'name' by const reference: parameter 'std::string name' -> parameter 'const std::string& name'"]
    );
}

/// Codex review on #367: a Java return type swapped for one the parser keeps is not added.
#[test]
fn a_swapped_java_return_type_is_not_an_added_one() {
    let records = records_of(
        "a.java",
        "class A {\n  int f() {\n    return 1;\n  }\n}\n",
        "class A {\n  String f() {\n    return 1;\n  }\n}\n",
    );
    assert!(!records.iter().any(|r| r.contains("Add return type")), "{records:#?}");
}

/// Playground sweep: a Groovy parameter's declared type (groovy-parser#10) read as a bare insert.
#[test]
fn groovy_declared_types_are_named() {
    let records = records_of(
        "a.groovy",
        "def greet(name) {\n    println name\n}\n",
        "def greet(String name) {\n    println name\n}\n",
    );
    assert_eq!(records, ["ADDITION - Add type annotation 'String' to parameter 'String name'"], "{records:#?}");
}

/// Backlog after 0.0.3b5: typing a Groovy `def` method read as a deleted `function_definition`
/// plus an inserted `method_declaration`. With groovy-parser projecting both forms as
/// `method_declaration`, it is one signature update.
#[test]
fn typing_a_groovy_def_method_is_one_signature_update() {
    let records = records_of(
        "a.groovy",
        "def greet(name) {\n    return name\n}\n",
        "String greet(String name) {\n    return name\n}\n",
    );
    assert_eq!(
        records,
        ["MODIFICATION - Change signature of function 'greet' from 'def greet(name)' to 'String greet(String name)'"],
        "{records:#?}"
    );
}

/// Backlog after 0.0.3b5: `def count = 1` -> `int count = 1` read as `Insert -> integral_type('int')`.
#[test]
fn a_type_given_to_a_groovy_def_declaration_is_named() {
    let records = records_of(
        "a.groovy",
        "def run() {\n    def count = 1\n    def name = \"x\"\n    return count\n}\n",
        "def run() {\n    int count = 1\n    String name = \"x\"\n    return count\n}\n",
    );
    assert_eq!(
        records,
        [
            "ADDITION - Add type annotation 'int' to local variable 'int count = 1'",
            "ADDITION - Add type annotation 'String' to local variable 'String name = \"x\"'",
        ],
        "{records:#?}"
    );
    let records = records_of(
        "a.groovy",
        "class A {\n    def size = 3\n    def go() { return size }\n}\n",
        "class A {\n    int size = 3\n    int go() { return size }\n}\n",
    );
    assert_eq!(
        records,
        [
            "ADDITION - Add type annotation 'int' to field 'int size = 3'",
            "ADDITION - Add return type 'int' to function 'go'",
        ],
        "{records:#?}"
    );
}

/// A Java field whose type changes keeps a type on both sides: not an added type.
#[test]
fn a_swapped_java_field_type_is_not_an_added_one() {
    let records = records_of("a.java", "class A {\n  int size = 3;\n}\n", "class A {\n  long size = 3;\n}\n");
    assert!(!records.iter().any(|r| r.contains("Add type annotation")), "{records:#?}");
}

/// Codex review on #369: Java drops a primitive type from the tree, so `int count` ->
/// `Integer count` inserts a type into a declaration that already had one.
#[test]
fn a_java_primitive_swapped_for_a_kept_type_is_not_an_added_one() {
    for (old, new) in [
        ("class A {\n  int count = 1;\n}\n", "class A {\n  Integer count = 1;\n}\n"),
        ("class A {\n  void f() {\n    int count = 1;\n  }\n}\n", "class A {\n  void f() {\n    Integer count = 1;\n  }\n}\n"),
    ] {
        let records = records_of("a.java", old, new);
        assert!(!records.iter().any(|r| r.contains("Add type annotation")), "{records:#?}");
        let records = records_of("a.java", new, old);
        assert!(!records.iter().any(|r| r.contains("Remove type annotation")), "{records:#?}");
    }
}

/// A renamed column is one change. The term or comparison around it used to be reported as
/// deleted and inserted too, and an `ORDER BY` column as the same update twice.
#[test]
fn a_renamed_sql_column_is_one_change() {
    for (old, new, expected) in [
        ("SELECT a FROM t;", "SELECT b FROM t;", 1),
        ("SELECT f(a) FROM t;", "SELECT f(b) FROM t;", 1),
        ("SELECT a AS x, c FROM t;", "SELECT a AS y, c FROM t;", 1),
        ("SELECT a FROM t WHERE x = 1;", "SELECT a FROM t WHERE y = 1;", 1),
        ("SELECT a FROM t ORDER BY x;", "SELECT a FROM t ORDER BY y;", 1),
        ("SELECT a FROM t GROUP BY x;", "SELECT a FROM t GROUP BY y;", 1),
        ("SELECT f(a, 1) FROM t;", "SELECT f(b, 2) FROM t;", 2),
    ] {
        let records = records_of("a.sql", old, new);
        assert_eq!(records.len(), expected, "{old} -> {new}: {records:#?}");
        assert!(records.iter().all(|r| r.starts_with("MODIFICATION")), "{records:#?}");
    }
}

/// The delete and the insert stay when the edits inside them do not explain everything.
#[test]
fn a_partly_explained_sql_term_is_still_reported() {
    let records = records_of("a.sql", "SELECT a + x FROM t;", "SELECT b + x + y FROM t;");
    assert!(records.iter().any(|r| r.starts_with("DELETION")), "{records:#?}");
    assert!(records.iter().any(|r| r.starts_with("ADDITION")), "{records:#?}");
}
