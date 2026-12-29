//! One more space between two words of code is not a change, and one more in a text is.
//!
//! The sweep puts a space at every place of every corpus file where there is one already.
//! Print each place that is reported with
//! `INTENTUMDIFF_TEST_WASM_DIR=... cargo test --lib extra_space_sweep -- --nocapture`;
//! `INTENTUMDIFF_EDIT_MATRIX_LANGUAGES=lua,vbnet` narrows it and `INTENTUMDIFF_TEST_CORPUS_DIR`
//! sweeps other files.
use super::edit_matrix_corpus::*;
use serde_json::Value;

/// (language, places in strings, names, prose and meaningful layout, which must be reported;
/// places that are reported by mistake because its parser misreads the file).
const REPORTED: &[(&str, usize, usize)] = &[
    ("abap", 1, 0),
    ("asciidoc", 22, 0),
    ("asm", 1, 0),
    ("bash", 11, 0),
    ("c", 1, 0),
    ("clojure", 2, 0),
    ("cmake", 3, 0),
    ("cpp", 1, 0),
    ("csharp", 1, 0),
    ("dart", 1, 0),
    // Two of them indent a YAML key, which makes the file invalid.
    ("databricks", 7, 0),
    ("databricks-workflow", 5, 0),
    ("dax", 12, 0),
    ("delphi", 1, 0),
    // The text of `RUN` belongs to a shell.
    ("dockerfile", 4, 0),
    ("elixir", 2, 0),
    ("generic", 15, 0),
    ("gitignore", 2, 0),
    ("groovy", 1, 0),
    ("haskell", 1, 0),
    ("java", 2, 0),
    ("json", 1, 0),
    ("kotlin", 1, 0),
    ("latex", 12, 0),
    // The parser reads `local  function` as a function that is not local.
    ("lua", 1, 3),
    // The text of a recipe belongs to a shell.
    ("make", 1, 0),
    ("ocaml", 1, 0),
    ("odin", 1, 0),
    ("perl", 1, 0),
    ("php", 1, 0),
    ("plsql", 1, 0),
    ("po", 5, 0),
    ("postscript", 2, 0),
    ("powershell", 1, 0),
    ("puppet", 1, 0),
    ("python", 1, 0),
    ("qsharp", 1, 0),
    ("r", 1, 0),
    ("reasonml", 1, 0),
    ("ruby", 1, 0),
    ("rust", 2, 0),
    ("sas", 1, 0),
    ("scala", 1, 0),
    ("squirrel", 1, 0),
    ("swift", 1, 0),
    // The parser does not read `End  Function` as the end of a function.
    ("vbnet", 1, 4),
    ("wast", 4, 0),
    ("zig", 2, 0),
];

/// Swept and printed, but judged with the other rules of these languages.
const WEB: &[&str] = &[
    "astro", "css", "html", "javascript", "markdown", "mdx", "scss", "svelte", "tsx", "typescript", "vue",
];

fn review(language: &str, filename: &str, old: &str, new: &str) -> Result<Value, String> {
    if language == "python" {
        // The certified batch leaves a style-only file to its caller.
        let parser = component_path("python_parser.wasm");
        return crate::native_wasm_single_diff(
            language, &parser.to_string_lossy(), old, new, filename, filename, "{}", None);
    }
    diff_one(language, filename, old, new)
}

/// The number of places, and those that were reported.
fn sweep(case: &CorpusCase) -> (usize, Vec<String>) {
    let source = &case.source;
    let (mut tried, mut reported) = (0, Vec::new());
    for (at, next) in source.char_indices().skip(1) {
        let line = source[..at].rfind('\n').map_or(0, |i| i + 1);
        if !source[..at].ends_with([' ', '\t']) || next.is_whitespace() || source[line..at].trim().is_empty() {
            continue;
        }
        tried += 1;
        let spaced = format!("{} {}", &source[..at], &source[at..]);
        let end = source[at..].find('\n').map_or(source.len(), |i| at + i);
        let place = format!("{}<+space>{}", &source[line..at], &source[at..end]);
        match review(&case.language, &case.filename, source, &spaced) {
            Ok(diff) if diff["is_style_only"] == true => {}
            Ok(diff) => {
                let changes = diff["changes"].as_array().unwrap().iter();
                let changes: Vec<_> = changes.map(|change| change["description"].to_string()).collect();
                reported.push(format!("{place}\n        {}", changes.join("; ")));
            }
            Err(error) => reported.push(format!("{place}\n        {error}")),
        }
    }
    (tried, reported)
}

#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore)]
fn extra_space_sweep() {
    let selected = selected_languages();
    let cases: Vec<_> = corpus_cases().into_iter().filter(|case| selected.contains(&case.language)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let rows = std::sync::Mutex::new(std::collections::BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| while let Some(case) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let row = sweep(case);
                rows.lock().unwrap().insert(case.language.clone(), row);
            });
        }
    });
    let (mut all_tried, mut all_reported, mut wrong) = (0, 0, Vec::new());
    for (language, (tried, reported)) in rows.into_inner().unwrap() {
        println!("## {language} {}/{tried}", reported.len());
        reported.iter().for_each(|place| println!("    {place}"));
        all_tried += tried;
        all_reported += reported.len();
        let known = REPORTED.iter().find(|row| row.0 == language).map_or((0, 0), |row| (row.1, row.2));
        if !WEB.contains(&language.as_str()) && !(known.0..=known.0 + known.1).contains(&reported.len()) {
            wrong.push(format!("{language}: {} reported, expected {known:?}\n    {}", reported.len(), reported.join("\n    ")));
        }
    }
    println!("## total {all_reported}/{all_tried}");
    // Another corpus has its own numbers.
    if std::env::var_os("INTENTUMDIFF_TEST_CORPUS_DIR").is_none() {
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore)]
fn spaces_between_words_of_code_are_layout() {
    for (language, file, old, new) in [
        ("plsql", "a.sql", "BEGIN\n  RETURN p_a * p_b;\nEND;\n", "BEGIN\n  RETURN  p_a *\tp_b;\nEND;\n"),
        ("plsql", "a.sql", "BEGIN\n  a := 'x  y' || b;\nEND;\n", "BEGIN\n  a  := 'x  y'   || b;\nEND;\n"),
        ("kotlin", "a.kt", "fun add(x: Int, y: Int): Int = x + y\n", "fun  add(x:  Int, y: Int): Int  = x +  y\n"),
        ("kotlin", "a.kt", "fun f() {\n    return a + b\n}\n", "fun f() {\n    return  a + b\n}\n"),
        ("vbnet", "a.vb", "Module M\n    Function F()\n        Return a * b\n    End Function\nEnd Module\n",
            "Module M\n    Function F()\n        Return  a *  b\n    End Function\nEnd Module\n"),
        ("dax", "a.dax", "EVALUATE SUMMARIZECOLUMNS(Dates[Year], \"Total\", [Total Sales])\n",
            "EVALUATE SUMMARIZECOLUMNS(Dates[Year],  \"Total\",  [Total Sales])\n"),
        ("delphi", "a.pas", "procedure Greet(const Name: string);\nbegin\nend;\n",
            "procedure Greet(const  Name:  string);\nbegin\nend;\n"),
        ("abap", "a.abap", "FORM f.\n  result = a + b.\n  c = |x { d }|.\nENDFORM.\n",
            "FORM f.\n  result  = a +  b.\n  c =  |x {  d  }|.\nENDFORM.\n"),
        ("proto", "a.proto", "syntax = \"proto3\";\n", "syntax  =  \"proto3\";\n"),
        ("postscript", "a.ps", "%!PS\n72 720 (Hello, World!) greet\n", "%!PS\n72  720  (Hello, World!)  greet\n"),
        ("java", "A.java", "class A {\n  private static int x = 1;\n}\n", "class A {\n  private  static int x = 1;\n}\n"),
    ] {
        for (old, new) in [(old, new), (new, old)] {
            let diff = review(language, file, old, new).unwrap();
            assert_eq!(diff["is_style_only"], true, "{language} {new:?}: {diff:#}");
            assert_eq!(diff["changes"], serde_json::json!([]), "{language} {new:?}");
        }
    }
}

#[test]
#[cfg_attr(not(feature = "tier-c-wasm"), ignore)]
fn real_changes_of_spaces_are_still_reported() {
    for (language, file, old, new) in [
        // In a string, also one that goes on in the next line, and in a quoted name.
        ("plsql", "a.sql", "BEGIN\n  a := 'x y';\nEND;\n", "BEGIN\n  a := 'x  y';\nEND;\n"),
        ("plsql", "a.sql", "BEGIN\n  a := 'x\n  c d';\nEND;\n", "BEGIN\n  a := 'x\n  c  d';\nEND;\n"),
        ("plsql", "a.sql", "BEGIN\n  a := q'[it's b c]';\nEND;\n", "BEGIN\n  a := q'[it's b  c]';\nEND;\n"),
        ("kotlin", "a.kt", "fun f() {\n    g(\"a ${b}\")\n}\n", "fun f() {\n    g(\"a  ${b}\")\n}\n"),
        ("kotlin", "a.kt", "fun f() {\n    g(\"${h(\"a b\")}\")\n}\n", "fun f() {\n    g(\"${h(\"a  b\")}\")\n}\n"),
        ("vbnet", "a.vb", "Module M\n    x = \"a b\"\nEnd Module\n", "Module M\n    x = \"a  b\"\nEnd Module\n"),
        ("vbnet", "a.vb", "Module M\n    x = $\"{d:MM dd}\"\nEnd Module\n", "Module M\n    x = $\"{d:MM  dd}\"\nEnd Module\n"),
        ("vbnet", "a.vb", "Module M\n    x = <a>b c</a>\nEnd Module\n", "Module M\n    x = <a>b  c</a>\nEnd Module\n"),
        ("dax", "a.dax", "EVALUATE ROW(\"a\", [Total Sales])\n", "EVALUATE ROW(\"a\", [Total  Sales])\n"),
        ("delphi", "a.pas", "procedure F(const A: string = 'a b');\nbegin\nend;\n",
            "procedure F(const A: string = 'a  b');\nbegin\nend;\n"),
        ("abap", "a.abap", "FORM f.\n  c = |x { d }|.\nENDFORM.\n", "FORM f.\n  c = |x  { d }|.\nENDFORM.\n"),
        ("lua", "a.lua", "f(\"a b\")\n", "f(\"a  b\")\n"),
        ("lua", "a.lua", "f([[a b]])\n", "f([[a  b]])\n"),
        ("proto", "a.proto", "syntax = \"proto3\";\noption a = \"b c\";\n", "syntax = \"proto3\";\noption a = \"b  c\";\n"),
        ("postscript", "a.ps", "%!PS\n(a b) show\n", "%!PS\n(a  b) show\n"),
        ("java", "A.java", "class A {\n  String x = \"a b\";\n}\n", "class A {\n  String x = \"a  b\";\n}\n"),
        // That splits or joins words.
        ("kotlin", "a.kt", "fun f() {\n    return a - -b\n}\n", "fun f() {\n    return a --b\n}\n"),
        ("vbnet", "a.vb", "Module M\n    Return a b\nEnd Module\n", "Module M\n    Return ab\nEnd Module\n"),
        ("plsql", "a.sql", "BEGIN\n  RETURN a - -b;\nEND;\n", "BEGIN\n  RETURN a --b;\nEND;\n"),
        ("abap", "a.abap", "FORM f.\n  c = a + b.\nENDFORM.\n", "FORM f.\n  c = a+b.\nENDFORM.\n"),
        ("java", "A.java", "class A {\n  int f() { return a - -b; }\n}\n", "class A {\n  int f() { return a --b; }\n}\n"),
        // An edit beside the space.
        ("kotlin", "a.kt", "fun f() {\n    return a + b\n}\n", "fun f() {\n    return  a - b\n}\n"),
        ("delphi", "a.pas", "procedure F(const A: string);\nbegin\nend;\n", "procedure F(var  A: string);\nbegin\nend;\n"),
        // Where the engine cannot know that spaces are layout, or knows that they are not.
        ("dockerfile", "Dockerfile", "FROM a\nRUN echo a b\n", "FROM a\nRUN echo a  b\n"),
        ("generic", "a.txt", "a b\n", "a  b\n"),
        ("python", "a.py", "if a:\n    b()\nc()\n", "if a:\n    b()\n    c()\n"),
        ("yaml", "a.yaml", "a:\n  b: 1\nc: 2\n", "a:\n  b: 1\n  c: 2\n"),
    ] {
        for (old, new) in [(old, new), (new, old)] {
            let diff = review(language, file, old, new).unwrap();
            assert_ne!(diff["is_style_only"], true, "{language} {new:?}: {diff:#}");
            assert_ne!(diff["changes"], serde_json::json!([]), "{language} {new:?}: {diff:#}");
        }
    }
}
