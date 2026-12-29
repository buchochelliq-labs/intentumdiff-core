//! Tokens that the grammars do not name (`from`, a second `:`, `*`, a trailing comma) must keep two
//! programs apart. `python_ast_pairs.json` holds the verdicts of Python's own `ast` module, which
//! `tests/tooling/test_python_ast_pairs.py` checks against the interpreter.
use crate::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

const PYTHON: (&str, &str, &str) = ("a.py", "python", "python_parser.wasm");

fn component(name: &str) -> PathBuf {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = Path::new(&wasm).join(name);
    assert!(parser.is_file(), "{name} missing: {}", parser.display());
    parser
}

/// The component route: the tree comes from the Wasm parser.
fn component_review((path, language, wasm): (&str, &str, &str), old: &str, new: &str) -> Value {
    native_wasm_single_diff(language, component(wasm).to_str().unwrap(), old, new, path, path, "{}", None)
        .unwrap_or_else(|error| panic!("{path} {old:?} -> {new:?}: {error}"))
}

/// The live route, which serves Python from the certified native batch.
fn live_review(bundle: &Path, old: &str, new: &str) -> Value {
    let served = live_server::live_diff_contents_impl(
        bundle.to_str().unwrap(), "a.py", old, new, "{}", bundle.to_str().unwrap()).expect("live diff");
    let served: Value = serde_json::from_str(&served).unwrap();
    assert!(served["diff"].is_object(), "no review of {old:?} -> {new:?}: {served}");
    served["diff"].clone()
}

fn python_bundle() -> tempfile::TempDir {
    let bundle = tempfile::tempdir().expect("bundle");
    std::fs::copy(component(PYTHON.2), bundle.path().join(PYTHON.2)).expect("copy component");
    std::fs::write(bundle.path().join("parser_manifest.json"), json!({
        "parsers": {"python": {"plugin_id": "python", "wasm": PYTHON.2, "extensions": [".py"]}},
        "extension_index": {".py": "python"}
    }).to_string()).expect("manifest");
    bundle
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|c| c["description"].as_str().unwrap()).collect()
}

#[test]
fn no_route_calls_two_different_python_programs_equivalent() {
    let bundle = python_bundle();
    let pairs: Vec<Value> = serde_json::from_str(include_str!("python_ast_pairs.json")).unwrap();
    let mut wrong = Vec::new();
    for pair in &pairs {
        let (a, b) = (pair["old"].as_str().unwrap(), pair["new"].as_str().unwrap());
        for (old, new) in [(a, b), (b, a)] {
            let routes = [live_review(bundle.path(), old, new), component_review(PYTHON, old, new)];
            let [live, component] = routes.each_ref().map(|diff| diff["completeness"].as_str().unwrap());
            if live != component {
                wrong.push(format!("{old:?} -> {new:?}: live {live}, component {component}"));
            }
            for state in [live, component] {
                // Only an order changed: the review says that it cannot explain the edit.
                let expected = if pair["unexplained"] == true { "incomplete" } else { "complete" };
                if pair["same"] == false && state != expected || pair["layout"] == true && state != "equivalent" {
                    wrong.push(format!("{old:?} -> {new:?}: {state}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong of {}:\n{}", wrong.len(), 2 * pairs.len(), wrong.join("\n"));
}

#[test]
fn the_change_quotes_the_code_and_not_only_the_token() {
    let bundle = python_bundle();
    for (old, new, expected) in [
        ("def f():\n    yield from a\n", "def f():\n    yield a\n", "Change 'yield from a' to 'yield a'"),
        ("x = a[1:2]\n", "x = a[1::2]\n", "Change '1:2' to '1::2'"),
        ("x = y[1]\n", "x = y[1,]\n", "Change 'y[1]' to 'y[1,]'"),
        ("try:\n    a\nexcept* E:\n    b\n", "try:\n    a\nexcept E:\n    b\n", "Change 'except* E:' to 'except E:'"),
    ] {
        for diff in [live_review(bundle.path(), old, new), component_review(PYTHON, old, new)] {
            assert_eq!(descriptions(&diff), [expected], "{diff:#}");
        }
    }
    // Beside another edit it is not lost either.
    let old = "def f():\n    yield from a\n\ndef g():\n    return 1\n";
    let new = "def f():\n    yield a\n\ndef g():\n    return 2\n";
    for diff in [live_review(bundle.path(), old, new), component_review(PYTHON, old, new)] {
        assert_eq!(descriptions(&diff), ["Change 'yield from a' to 'yield a'", "Update integer('1') -> integer('2')"]);
    }
}

#[test]
fn a_token_without_a_name_is_a_change_in_other_languages() {
    const JS: (&str, &str, &str) = ("a.js", "javascript", "js_ts_parser.wasm");
    const TS: (&str, &str, &str) = ("a.ts", "typescript", "js_ts_parser.wasm");
    const GO: (&str, &str, &str) = ("a.go", "go", "go_parser.wasm");
    const JAVA: (&str, &str, &str) = ("A.java", "java", "java_parser.wasm");
    const CSHARP: (&str, &str, &str) = ("a.cs", "csharp", "csharp_parser.wasm");
    const RUST: (&str, &str, &str) = ("a.rs", "rust", "rust_parser.wasm");
    const PHP: (&str, &str, &str) = ("a.php", "php", "php_parser.wasm");
    const RUBY: (&str, &str, &str) = ("a.rb", "ruby", "ruby_parser.wasm");
    for (file, old, new) in [
        (JS, "function* f() { yield* a; }\n", "function* f() { yield a; }\n"),
        (JS, "async function f() { for await (const x of a) g(x); }\n", "async function f() { for (const x of a) g(x); }\n"),
        (JS, "g(a?.b);\n", "g(a.b);\n"),
        (JS, "g([1,,2]);\n", "g([1,2]);\n"),
        (JS, "for (a;;b) {}\n", "for (;a;b) {}\n"),
        (TS, "import type { A } from 'x';\n", "import { A } from 'x';\n"),
        (GO, "package p\n\nvar a chan<- int\n", "package p\n\nvar a <-chan int\n"),
        (GO, "package p\n\nfunc f() { a = b[1:] }\n", "package p\n\nfunc f() { a = b[:1] }\n"),
        (JAVA, "class A { void f() { for (a;b;) {} } }\n", "class A { void f() { for (a;;b) {} } }\n"),
        (JAVA, "class A { void f() { a++; } }\n", "class A { void f() { ++a; } }\n"),
        (CSHARP, "class A { void F() { G(ref a); } }\n", "class A { void F() { G(out a); } }\n"),
        (RUST, "fn f() { let x = 1..2; }\n", "fn f() { let x = 1..=2; }\n"),
        (RUST, "fn f() { g(move || a); }\n", "fn f() { g(|| a); }\n"),
        (PHP, "<?php\nlist(,$a) = $b;\n", "<?php\nlist($a,) = $b;\n"),
        (RUBY, "(1..2)\n", "(1...2)\n"),
    ] {
        for (a, b) in [(old, new), (new, old)] {
            let diff = component_review(file, a, b);
            assert_eq!(diff["completeness"], "complete", "{a}{b}{diff:#}");
            assert!(!descriptions(&diff).is_empty(), "{a}{b}{diff:#}");
        }
    }
    // What a formatter does to the same tokens.
    for (file, old, new) in [
        (JS, "'use strict'\ng(a, 'b\\n')\n", "\"use strict\";\ng(\n  a,\n  \"b\\n\",\n);\n"),
        (JS, "const { a, b } = c;\n", "const {\n  a,\n  b,\n} = c;\n"),
        (JS, "class A { a = 1 }\n", "class A {\n  a = 1;\n}\n"),
        (TS, "interface A { a: B; c: D }\n", "interface A {\n  a: B\n  c: D\n}\n"),
        (TS, "enum A { B, C }\n", "enum A {\n  B,\n  C,\n}\n"),
        (GO, "package p\n\nfunc f() { g(a, b); h() }\n", "package p\n\nfunc f() {\n\tg(\n\t\ta,\n\t\tb,\n\t)\n\th()\n}\n"),
        (RUST, "fn f<T>() where T: A { match a { b => c, d => e } }\n",
            "fn f<T>()\nwhere\n    T: A,\n{\n    match a {\n        b => c,\n        d => e,\n    }\n}\n"),
        (PHP, "<?php\nf($a, $b);\n", "<?php\nf(\n  $a,\n  $b,\n);\n"),
        (("go.mod", "gomod", "gomod_parser.wasm"), "module a\n\nrequire b/c v1.0.0\n", "module a\n\nrequire (\n\tb/c v1.0.0\n)\n"),
        (("a.pp", "puppet", "puppet_parser.wasm"), "notify { 'a': }\n", "notify { 'a':; }\n"),
        (("a.po", "po", "po_parser.wasm"), "msgid \"ab\"\nmsgstr \"cd\"\n", "msgid \"\"\n\"ab\"\nmsgstr \"\"\n\"cd\"\n"),
    ] {
        let diff = component_review(file, old, new);
        assert_eq!(diff["completeness"], "equivalent", "{old}{new}{diff:#}");
    }
}

/// The review of a commit completes a style-only file by itself, so it needs the proof as well.
#[test]
fn a_commit_review_reports_the_dropped_token() {
    let bundle = python_bundle();
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git").args(args).current_dir(repo.path()).output().unwrap();
        assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    };
    git(&["init"]);
    std::fs::write(repo.path().join("a.py"), "x = a[1:2]\n").unwrap();
    std::fs::write(repo.path().join("b.py"), "from a import (b, c)\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-m", "base"]);
    std::fs::write(repo.path().join("a.py"), "x = a[1::2]\n").unwrap();
    std::fs::write(repo.path().join("b.py"), "from a import b, c\n").unwrap();
    let served = live_server::live_handle_review_impl(
        repo.path().to_str().unwrap(), "HEAD", "", "{}", bundle.path().to_str().unwrap()).unwrap();
    let served: Value = serde_json::from_str(&served).unwrap();
    let files = served["commit_diff"]["file_diffs"].as_array().unwrap_or_else(|| panic!("{served:#}"));
    let states: Vec<_> = files.iter().map(|f| (f["new_filename"].as_str().unwrap(), descriptions(f))).collect();
    assert_eq!(states, [("a.py", vec!["Change '1:2' to '1::2'"]), ("b.py", vec![])], "{served:#}");
}

/// A pass over the trees may give a node the spelling and the place of its partner (an extra space
/// in the front matter of an Astro file). Its place then means nothing in its own source, so the
/// final check must not read there again.
#[test]
fn a_place_taken_from_the_other_source_is_not_read() {
    let (old_source, new_source) = ("const a = \"My Site\";", "const  a = \"My Site\";");
    let node = |id: &str, kind: &str, label: &str, (from, to): (usize, usize), children: Value| json!({
        "id": id, "node_type": kind, "label": label, "structural_hash": id, "children": children,
        "position": {"start_line": 0, "start_col": from, "end_line": 0, "end_col": to}
    });
    let tree: SemanticNode = serde_json::from_value(node("0", "declaration", "a", (0, 20), json!([
        node("0.0", "declaration_value", "\"My Site\"", (10, 19), json!([])),
    ]))).unwrap();
    let sources = Some((old_source, new_source, "astro"));
    assert!(opaque_payload::separated_trees_equivalent(&tree, &tree.clone(), sources));
    // The same trees straight from a parser would mean that the places are real.
    assert!(!opaque_payload::trees_equivalent(&tree, &tree.clone(), sources));
}
