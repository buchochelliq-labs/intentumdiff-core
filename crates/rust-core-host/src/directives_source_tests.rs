//! Directive comments judged from source through the real registry-pinned components (core#397).
use serde_json::{json, Value};

fn review(path: &str, plugin: &str, wasm: &str, old: &str, new: &str) -> Value {
    let dir = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("full CI must provision parser Wasm");
    let fixture = tempfile::tempdir().expect("isolated parser staging");
    std::fs::copy(std::path::Path::new(&dir).join(wasm), fixture.path().join(wasm)).expect("copy exact verified parser bytes");
    let (key, index, entry) = match path.rfind('.') {
        Some(dot) => (path[dot..].to_owned(), "extension_index", "extensions"),
        None => (path.to_owned(), "filename_index", "filenames"),
    };
    let mut manifest = json!({
        "schema_version": 1,
        "parsers": {plugin: {"plugin_id": plugin, "wasm": wasm, entry: [&key]}},
        "extension_index": {}
    });
    manifest[index][&key] = json!(plugin);
    std::fs::write(fixture.path().join("parser_manifest.json"), manifest.to_string()).expect("test-only manifest");
    let raw = crate::live_server::live_diff_contents_impl(
        env!("CARGO_MANIFEST_DIR"), path, old, new, "{}", fixture.path().to_str().expect("UTF-8 path"),
    ).expect("native review");
    let response: Value = serde_json::from_str(&raw).expect("valid response");
    assert!(response["diff"].is_object(), "{path} was declined: {response}");
    response["diff"].clone()
}

fn descriptions(diff: &Value) -> Vec<String> {
    diff["changes"].as_array().expect("changes").iter()
        .map(|c| c["description"].as_str().unwrap_or("").to_owned()).collect()
}

const GO: (&str, &str, &str) = ("a.go", "go", "go_parser.wasm");
const PY: (&str, &str, &str) = ("a.py", "python", "python_parser.wasm");
const TS: (&str, &str, &str) = ("a.ts", "typescript", "js_ts_parser.wasm");
const JS: (&str, &str, &str) = ("a.js", "javascript", "js_ts_parser.wasm");
const SH: (&str, &str, &str) = ("a.sh", "bash", "bash_parser.wasm");
const SQL: (&str, &str, &str) = ("a.sql", "sql", "sql_parser.wasm");
const PS: (&str, &str, &str) = ("a.ps1", "powershell", "powershell_parser.wasm");
const DOCKER: (&str, &str, &str) = ("Dockerfile", "dockerfile", "dockerfile_parser.wasm");

#[test]
fn a_changed_directive_is_one_reported_change() {
    for ((path, plugin, wasm), old, new, expected) in [
        (GO, "//go:build linux\n\npackage a\n", "//go:build windows\n\npackage a\n",
         "Update directive('//go:build linux') -> directive('//go:build windows')"),
        (GO, "//go:build linux\n\npackage a\n", "package a\n", "Delete directive('//go:build linux')"),
        (GO, "package a\n\nfunc F() int { return 1 }\n", "package a\n\n//go:noinline\nfunc F() int { return 1 }\n",
         "Insert -> directive('//go:noinline')"),
        (SH, "#!/bin/bash\necho hi\n", "#!/bin/sh\necho hi\n", "Update directive('#!/bin/bash') -> directive('#!/bin/sh')"),
        (PY, "#!/usr/bin/python2\nx = 1\n", "#!/usr/bin/python3\nx = 1\n",
         "Update directive('#!/usr/bin/python2') -> directive('#!/usr/bin/python3')"),
        (PY, "# coding: latin-1\nx = 1\n", "# coding: utf-8\nx = 1\n",
         "Update directive('# coding: latin-1') -> directive('# coding: utf-8')"),
        (PY, "x = f()  # type: ignore\n", "x = f()\n", "Delete check_directive('# type: ignore')"),
        (TS, "// @ts-ignore\nf();\n", "f();\n", "Delete check_directive('// @ts-ignore')"),
        (SQL, "SELECT /*+ INDEX(t a) */ x FROM t;\n", "SELECT /*+ INDEX(t b) */ x FROM t;\n",
         "Update directive('/*+ INDEX(t a) */') -> directive('/*+ INDEX(t b) */')"),
        (SQL, "SELECT /*! 'a  b' */ 1;\n", "SELECT /*! 'a b' */ 1;\n",
         r"Update directive('/*! \'a  b\' */') -> directive('/*! \'a b\' */')"),
        (JS, "/**\n * @jsx h\n */\nf();\n", "/**\n * @jsx g\n */\nf();\n", "Update directive('@jsx h') -> directive('@jsx g')"),
        (PS, "#Requires -Version 5\nGet-Item a\n", "#Requires -Version 7\nGet-Item a\n",
         "Update directive('#Requires -Version 5') -> directive('#Requires -Version 7')"),
        (DOCKER, "# syntax=a:1\nFROM b\n", "# syntax=a:2\nFROM b\n",
         "Update directive('# syntax=a:1') -> directive('# syntax=a:2')"),
    ] {
        let diff = review(path, plugin, wasm, old, new);
        assert_eq!(descriptions(&diff), [expected], "{old}{new}");
        assert_eq!(diff["is_style_only"], false, "{old}{new}");
        assert_eq!(diff["has_semantic_changes"], true, "{old}{new}");
    }
}

#[test]
fn ordinary_comments_stay_style_only() {
    for ((path, plugin, wasm), old, new) in [
        (GO, "// one\npackage a\n", "// two\npackage a\n"),
        (GO, "//go:build linux\n\n// one\npackage a\n", "//go:build linux\n\n// two\npackage a\n"),
        (PY, "# type: ignore is odd\nx = 1  # a\n", "# type: ignore is odd\nx = 1  # b\n"),
        (PY, "x = f()  # type: ignore  # a\n", "x = f()  # type: ignore  # b\n"),
        (GO, "package a\n\n/*\n//go:build linux\n*/\n", "package a\n\n/*\n//go:build windows\n*/\n"),
        (PS, "<#\n#Requires -Version 5\n#>\nGet-Item a\n", "<#\n#Requires -Version 7\n#>\nGet-Item a\n"),
        (TS, "// use @ts-ignore\nf();\n", "// avoid @ts-ignore\nf();\n"),
        (SQL, "SELECT 1 /* a */ FROM t;\n", "SELECT 1 /* b */ FROM t;\n"),
        (DOCKER, "FROM a\n# syntax=x\nRUN b\n", "FROM a\n# syntax=y\nRUN b\n"),
    ] {
        let diff = review(path, plugin, wasm, old, new);
        assert_eq!(descriptions(&diff), Vec::<String>::new(), "{old}{new}");
        assert_eq!(diff["is_style_only"], true, "{old}{new}");
    }
}

#[test]
fn a_directive_is_not_reported_twice_or_hidden_by_other_edits() {
    let (path, plugin, wasm) = TS;
    let diff = review(path, plugin, wasm, "const a = `\n// @ts-ignore\n`;\n", "const a = `\n// @ts-nocheck\n`;\n");
    assert_eq!(descriptions(&diff).len(), 1, "text in a string: {diff:#}");
    let (path, plugin, wasm) = PY;
    let diff = review(path, plugin, wasm, "y = 1\nx = f()  # type: ignore\n", "y = 1\n");
    assert_eq!(descriptions(&diff), ["Delete expression_statement('x = f()')"]);
    let (path, plugin, wasm) = GO;
    let diff = review(path, plugin, wasm,
        "//go:build linux\n\npackage a\n\nfunc F() int { return 1 }\n",
        "//go:build windows\n\npackage a\n\nfunc F() int { return 2 }\n");
    assert_eq!(descriptions(&diff), [
        "Update directive('//go:build linux') -> directive('//go:build windows')",
        "Update int_literal('1') -> int_literal('2')",
    ]);
}

/// core#396: the C and C++ parser keeps the directive word, which only the word itself changes here.
#[test]
fn an_inverted_c_preprocessor_condition_is_reported() {
    for path in ["a.cpp", "a.hpp"] {
        let guarded = |word: &str| format!("#{word} X\nint a;\n#endif\n");
        let diff = review(path, "cpp", "cpp_parser.wasm", &guarded("ifdef"), &guarded("ifndef"));
        assert_eq!(descriptions(&diff), ["Update preproc_directive('#ifdef') -> preproc_directive('#ifndef')"], "{path}");
        let diff = review(path, "cpp", "cpp_parser.wasm", &guarded("ifdef"), &guarded("ifdef  "));
        assert_eq!(diff["is_style_only"], true, "{path}: {diff:#}");
    }
}

const SCALA: (&str, &str, &str) = ("a.scala", "scala", "scala_parser.wasm");
const R: (&str, &str, &str) = ("a.r", "r", "r_parser.wasm");

#[test]
fn a_cell_of_a_databricks_notebook_is_not_a_comment() {
    for ((path, plugin, wasm), mark, code) in
        [(PY, "#", "x = 1"), (SQL, "--", "SELECT 1;"), (SCALA, "//", "val x = 1"), (R, "#", "x <- 1")]
    {
        let notebook = format!(
            "{mark} Databricks notebook source\n{code}\n\n{mark} COMMAND ----------\n\n{mark} MAGIC %sql\n{mark} MAGIC SELECT id FROM orders\n\n\
             {mark} COMMAND ----------\n\n{mark} MAGIC %md\n{mark} MAGIC Monthly totals\n\n{mark} COMMAND ----------\n\n{mark} MAGIC %run ./setup\n");
        for (old, new, kind) in [("SELECT id FROM orders", "SELECT name FROM orders", "notebook_line"),
            ("%run ./setup", "%run ./other", "notebook_line"), ("Monthly totals", "Weekly totals", "notebook_text")]
        {
            let diff = review(path, plugin, wasm, &notebook, &notebook.replace(old, new));
            assert_eq!(descriptions(&diff),
                [format!("Update {kind}('{mark} MAGIC {old}') -> {kind}('{mark} MAGIC {new}')")], "{path}");
        }
        // The same lines in an ordinary file are comments, and so is a comment in a notebook.
        let plain = notebook.replace("Databricks notebook source", "Notes");
        assert!(descriptions(&review(path, plugin, wasm, &plain, &plain.replace("./setup", "./other"))).is_empty(), "{path}");
    }
}
