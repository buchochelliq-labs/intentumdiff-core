//! A declaration whose type and value change together shows both edits. Several parsers keep the
//! type in no node of its own, so the declaration's change speaks of the type alone.
use crate::*;
use serde_json::Value;

fn descriptions(language: &str, file: &str, old: &str, new: &str) -> Vec<String> {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let component = format!("{wasm}/{}_parser.wasm", if language == "c" { "cpp" } else { language });
    let diff = native_wasm_single_diff(language, &component, old, new, file, file, "{}", None).unwrap();
    diff["changes"].as_array().unwrap().iter()
        .map(|change| change["description"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn new_type_does_not_hide_the_new_value() {
    for (language, file, old, new, value) in [
        ("java", "S.java", "class S {\n  private int size = 0;\n}\n", "class S {\n  private long size = 71;\n}\n", "71"),
        ("java", "S.java", "class S {\n  int f() {\n    int x = 0;\n    return x;\n  }\n}\n",
            "class S {\n  int f() {\n    long x = 71;\n    return x;\n  }\n}\n", "71"),
        ("c", "s.c", "static int y = 1;\n", "static long y = 71;\n", "71"),
        ("scala", "s.scala", "object A {\n  val x: Int = 3\n}\n", "object A {\n  val x: Long = 71\n}\n", "71"),
        ("zig", "s.zig", "const x: i32 = 3;\n", "const x: i64 = 71;\n", "71"),
    ] {
        let said = descriptions(language, file, old, new);
        assert!(said.iter().any(|text| text.contains(value)), "{language}: the value is lost: {said:?}");
        assert!(said.iter().any(|text| !text.contains(value)), "{language}: the type is lost: {said:?}");
    }
}

/// One edit is still one change.
#[test]
fn type_or_value_alone_is_one_change() {
    let field = |ty: &str, value: &str| format!("class S {{\n  private {ty} size = {value};\n}}\n");
    for (ty, value) in [("long", "0"), ("int", "71")] {
        let said = descriptions("java", "S.java", &field("int", "0"), &field(ty, value));
        assert_eq!(said.len(), 1, "{said:?}");
    }
}
