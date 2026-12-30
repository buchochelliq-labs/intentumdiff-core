//! What a reviewer reads when a declaration changes, through the real parsers.
use crate::*;
use serde_json::Value;

const JAVA: &str = "package p;
public class Store extends Base {
  private int size = 0;
  static final String NAME = \"a\";
  int a, b;
  public Store(int size) { this.size = size; }
  public int get(String key) { return size; }
  int put(int key) { return 1; }
  int put(String key) { return 2; }
  interface Shape { double area(); }
}
";
const PYTHON: &str = "LIMIT: int = 3
class Store(Base):
    size: int = 0
    name = \"a\"
    def total(self) -> int:
        return self.size
def helper(a, b=1):
    limit = 5
    return a
async def load():
    return 1
";
const TYPESCRIPT: &str = "export interface Shape { area(): number; name?: string; }
export type Id = string;
export class Store extends Base {
  private size: number = 0;
  readonly name = \"a\";
  static make(): Store { return new Store(); }
}
export const load = (a: string) => a;
const table: Map<string, number> = new Map();
let limit = { most: 3 };
";

fn diff(language: &str, old: &str, new: &str) -> Value {
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let (component, file) = match language {
        "java" => ("java", "Store.java"),
        "python" => ("python", "store.py"),
        "rust" => ("rust", "store.rs"),
        _ => ("js_ts", "store.ts"),
    };
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None)
        .unwrap_or_else(|error| panic!("{language}: {error}"))
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|change| change["description"].as_str().unwrap()).collect()
}

/// The descriptions after each edit, as `(from, to, expected)`.
fn say(language: &str, source: &str, edits: &[(&str, &str, &str)]) {
    let mut wrong = Vec::new();
    for (from, to, expected) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        let diff = diff(language, source, &source.replace(from, to));
        assert_eq!(diff["completeness"], "complete", "{from} -> {to}");
        let found = descriptions(&diff);
        if found != [*expected] {
            wrong.push(format!("{from} -> {to}: {found:?}, want {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_java_declaration_is_named_with_what_changed() {
    say("java", JAVA, &[
        ("private int size", "private long size", "Change type of field 'Store.size' from 'int' to 'long'"),
        ("private int size", "protected int size", "Change visibility of field 'Store.size' from private to protected"),
        ("size = 0", "size = 1", "Change 0 to 1 in field 'Store.size'"),
        ("static final String", "static String", "Remove 'final' from field 'Store.NAME'"),
        ("public int get", "public long get", "Change return type of function 'Store.get' from 'int' to 'long'"),
        ("extends Base", "extends Other", "Change supertype of class 'Store' from 'Base' to 'Other'"),
        ("Store(int size)", "Store(long size)",
            "Change type of parameter 'size' of constructor of class 'Store' from 'int' to 'long'"),
        ("double area", "float area", "Change return type of function 'Store.Shape.area' from 'double' to 'float'"),
    ]);
}

#[test]
fn a_python_declaration_is_named_with_what_changed() {
    say("python", PYTHON, &[
        ("LIMIT: int", "LIMIT: float", "Change type of variable 'LIMIT' from 'int' to 'float'"),
        ("LIMIT: int = 3", "LIMIT: int = 4", "Change 3 to 4 in variable 'LIMIT'"),
        ("size: int = 0", "size: int = 1", "Change 0 to 1 in field 'Store.size'"),
        ("-> int", "-> float", "Change return type of function 'Store.total' from 'int' to 'float'"),
        ("b=1", "b=2", "Change 1 to 2 in parameter 'b' of function 'helper'"),
    ]);
}

#[test]
fn a_typescript_declaration_is_named_with_what_changed() {
    say("typescript", TYPESCRIPT, &[
        ("area(): number", "area(): string", "Change return type of function 'Shape.area' from 'number' to 'string'"),
        ("name?: string", "name: string", "Change field 'Shape.name' from optional to required"),
        ("Id = string", "Id = number", "Change type alias 'Id' from 'string' to 'number'"),
        ("private size", "protected size", "Change visibility of field 'Store.size' from private to protected"),
        ("readonly name", "name", "Remove 'readonly' from field 'Store.name'"),
        ("static make", "make", "Remove 'static' from function 'Store.make'"),
        // The function has the name of its variable, not of its parameter.
        ("(a: string)", "(a: number)", "Change type of parameter 'a' of function 'load' from 'string' to 'number'"),
    ]);
}

const RUST: &str = "pub struct Store { pub(crate) size: u32, name: String }
impl Store {
    pub const LIMIT: u32 = 3;
    pub fn get(&self, key: &str) -> u64 { self.size }
    fn put(&mut self, key: usize) { self.size = 5; }
}
impl Other { fn run(&self, small: u8) -> i8 { 9 } }
impl From<u8> for Pair { fn from(value: u8) -> Self { Pair } }
impl From<u16> for Pair { fn from(value: u16) -> Self { Pair } }
union Bits { whole: f32 }
pub trait Shape: Send { fn area(&self) -> f64; }
type Id = u128;
const MAX: isize = 10;
static COUNT: i16 = 0;
";

#[test]
fn a_rust_declaration_is_named_with_what_changed() {
    for (from, to, expected) in [
        ("size: u32", "size: i32", "Change type of field 'Store.size' from 'u32' to 'i32'"),
        ("name: String", "pub name: String", "Change visibility of field 'Store.name' from private to public"),
        ("pub(crate) size", "pub size", "Change visibility of field 'Store.size' from pub(crate) to public"),
        ("name: String", "pub(super) name: String", "Change visibility of field 'Store.name' from private to pub(super)"),
        ("pub fn get", "fn get", "Change visibility of function 'Store.get' from public to private"),
        ("fn put", "unsafe fn put", "Add 'unsafe' to function 'Store.put'"),
        ("fn put", "const fn put", "Add 'const' to function 'Store.put'"),
        ("key: &str", "key: &[u8]", "Change type of parameter 'key' of function 'Store.get' from '&str' to '&[u8]'"),
        ("LIMIT: u32 = 3", "LIMIT: u32 = 4", "Change 3 to 4 in constant 'Store.LIMIT'"),
        // The type is of another file, so only the `impl` block names it.
        ("-> i8", "-> i16", "Change return type of function 'Other.run' from 'i8' to 'i16'"),
        ("whole: f32", "whole: f64", "Change type of field 'Bits.whole' from 'f32' to 'f64'"),
        ("union Bits", "pub union Bits", "Change visibility of union 'Bits' from private to public"),
        ("Shape: Send", "Shape: Sync", "Change supertype of trait 'Shape' from 'Send' to 'Sync'"),
        ("Id = u128", "Id = i128", "Change type alias 'Id' from 'u128' to 'i128'"),
        ("MAX: isize", "MAX: i64", "Change type of constant 'MAX' from 'isize' to 'i64'"),
        ("COUNT: i16 = 0", "COUNT: i16 = 1", "Change 0 to 1 in static variable 'COUNT'"),
    ] {
        assert_eq!(RUST.matches(from).count(), 1, "{from}");
        assert_eq!(descriptions(&diff("rust", RUST, &RUST.replace(from, to))), [expected], "{from} -> {to}");
    }
    // Two `impl` blocks have a function of one name, so neither is claimed.
    let from = descriptions(&diff("rust", RUST, &RUST.replace("from(value: u16)", "from(value: u32)"))).join("; ");
    assert!(from.contains("u32") && !from.contains("Pair.from"), "{from}");
    // How far `pub(...)` reaches is not a change of the kind of visibility: the words show both.
    let reach = descriptions(&diff("rust", RUST, &RUST.replace("pub(crate)", "pub(super)"))).join("; ");
    assert!(reach.contains("pub(crate)") && reach.contains("pub(super)"), "{reach}");
}

#[test]
fn what_a_declaration_does_not_explain_keeps_its_words() {
    // Two overloads have one name, so neither is claimed.
    let java = |from: &str, to: &str| descriptions(&diff("java", JAVA, &JAVA.replace(from, to))).join("; ");
    let overload = java("put(int key)", "put(long key)");
    assert!(overload.contains("long") && !overload.contains("parameter 'key'"), "{overload}");
    // A type and a value in one statement: naming the type alone would hide the value. A parser that
    // gives the type a node of its own lets both edits be shown.
    let both = java("private int size = 0", "private long size = 1");
    assert!(!both.contains("type of field") || both.contains("Change 0 to 1"), "{both}");
    // A local variable is no declaration of the file, and its function is the place.
    let local = diff("python", PYTHON, &PYTHON.replace("limit = 5", "limit = 6"));
    assert_eq!(descriptions(&local), ["Change 5 to 6 in function 'helper'"]);
    // A value deep inside a variable is still in that variable.
    let deep = diff("typescript", TYPESCRIPT, &TYPESCRIPT.replace("most: 3", "most: 4"));
    assert_eq!(descriptions(&deep), ["Change 3 to 4 in variable 'limit'"]);
    // Two edits in one type would read the same twice.
    let twice = diff("typescript", TYPESCRIPT, &TYPESCRIPT.replace("<string, number>", "<number, string>"));
    let twice = descriptions(&twice);
    assert!(twice.len() < 2 || twice[0] != twice[1], "{twice:?}");
    // Only `async` differs, and the words show it.
    let sync = diff("python", PYTHON, &PYTHON.replace("async def load", "def load"));
    assert!(descriptions(&sync).join(" ").contains("async"), "{:?}", descriptions(&sync));
}

#[test]
fn a_space_beside_the_difference_is_an_edit_of_its_own() {
    let differs = |old: &str, new: &str| crate::declaration_words::difference((old, 0..old.len()), (new, 0..new.len()))
        .map(|(a, b)| (old[a].to_owned(), new[b].to_owned()));
    let found = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
    assert_eq!(differs("String s = \"a b\";", "Object s = \"a b\";"), found("String", "Object"));
    // Naming the type alone would hide the text that changed too.
    assert_eq!(differs("String s = \"a b\";", "Object s = \"a  b\";"), None);
    assert_eq!(differs("static make()", "make()"), found("static", ""));
    assert_eq!(differs("a  b", "a b"), None);
}

#[test]
fn a_function_without_a_name_is_not_called_by_its_return_type() {
    // Go's `func(n int) int { ... }` has the label `int`.
    let go = "package p\n\nfunc Outer() {\n\tf := func(n int) int { return n + 1 }\n\tf(2)\n}\n";
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join("go_parser.wasm");
    let diff = native_wasm_single_diff("go", parser.to_str().unwrap(), go, &go.replace("n + 1", "n + 3"), "a.go", "a.go", "{}", None).unwrap();
    assert_eq!(descriptions(&diff), ["Change 1 to 3 in function 'Outer'"]);
}

#[test]
fn a_tree_with_a_syntax_error_is_not_read_for_declarations() {
    // `x: int = 3`, and then with `float`.
    let tree = |ty: &str, error: bool| {
        let node = |id: &str, kind: &str, from: usize, to: usize, children: Value| json!({
            "id": id, "node_type": kind, "label": "", "structural_hash": "", "children": children,
            "position": {"start_line": 0, "start_col": from, "end_line": 0, "end_col": to}});
        let end = 3 + ty.len();
        let assignment = node("0.0", "assignment", 0, end + 4, json!([
            node("0.0.0", "identifier", 0, 1, json!([])), node("0.0.1", "type", 3, end, json!([])),
            node("0.0.2", "integer", end + 3, end + 4, json!([]))]));
        let mut children = vec![assignment];
        if error {
            children.push(node("0.1", "ERROR", end + 4, end + 5, json!([])));
        }
        node("0", "module", 0, end + 5, json!(children))
    };
    for (error, expected) in [(false, "Change type of variable 'x' from 'int' to 'float'"), (true, "as it was")] {
        let (old, new) = (tree("int", error), tree("float", error));
        let mut changes = vec![json!({"change_type": "MODIFICATION", "description": "as it was",
            "old_node": old["children"][0]["children"][1], "new_node": new["children"][0]["children"][1]})];
        crate::declaration_words::reword(&mut changes, (&old, "x: int = 3 "), (&new, "x: float = 3 "), "python");
        assert_eq!(changes[0]["description"], expected);
    }
}
