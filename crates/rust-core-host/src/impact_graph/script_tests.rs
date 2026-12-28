//! JavaScript and TypeScript in the impact graph.

use super::tests::{edges, git_review};
use super::*;

const TOTAL: &str = "export function total(rows) {}\n";

fn graph(change: Value, files: &[(&str, &str)]) -> Value {
    let files: Vec<Value> = files.iter().map(|(path, source)| json!({"path": path, "source": source})).collect();
    impact_graph_impl(&json!({"changes": [change], "files": files}).to_string()).unwrap()
}

fn signature(file: &str, name: &str, files: &[(&str, &str)]) -> Vec<String> {
    edges(&graph(json!({"file": file, "name": name, "change": "signature"}), files))
}

/// Edges in `app.ts` for a signature change to `total` in `price.ts`.
fn users(app: &str) -> Vec<String> {
    signature("price.ts", "total", &[("price.ts", TOTAL), ("app.ts", app)])
}

/// Edges in `app.ts` for a signature change to `Cart.add`.
fn method_users(app: &str) -> Vec<String> {
    let cart = "export class Cart { add(row) {} next(): Cart { return this; } }\nexport class Till { add() {} }\n\
        export function open(): Promise<Cart> {}\n";
    signature("cart.ts", "Cart.add", &[("cart.ts", cart), ("app.ts", app)])
}

#[test]
fn a_use_is_followed_through_each_way_of_importing() {
    for (app, reason) in [
        ("import { total } from './price';\nfunction bill() { total(1) }\n", "import"),
        ("import { total } from './price.js';\nfunction bill() { total(1) }\n", "import"),
        ("import { total as t } from './price';\nfunction bill() { t(1) }\n", "import"),
        ("import * as price from './price';\nfunction bill() { price.total(1) }\n", "module_attribute"),
        ("const { total } = require('./price');\nfunction bill() { total(1) }\n", "import"),
        ("const price = require('./price');\nfunction bill() { price.total(1) }\n", "module_attribute"),
        ("import price = require('./price');\nfunction bill() { price.total(1) }\n", "module_attribute"),
        ("async function bill() {\n const { total } = await import('./price'); total(1) }\n", "import"),
        ("async function bill() {\n (await import('./price')).total(1) }\n", "module_attribute"),
    ] {
        let found = users(app);
        assert!(found.contains(&format!("app.ts::bill {reason} [1]")), "{app}: {found:?}");
    }
}

#[test]
fn a_use_belongs_to_the_function_it_is_in() {
    let import = "import { total } from './price'; ";
    for (code, owner) in [
        ("const bill = () => total(1)", "bill"),
        ("const bill = function () { total(1) }", "bill"),
        ("const bill = memo(() => total(1))", "bill"),
        ("class Bill { add() { total(1) } }", "Bill.add"),
        ("class Bill { add = () => total(1) }", "Bill.add"),
        ("class Bill { rows = total(1) }", "Bill"),
        ("const api = { bill() { total(1) } }", "api.bill"),
        ("function bill() { function inner() { total(1) } }", "bill.inner"),
        ("function bill() { return rows.map(row => total(row)) }", "bill"),
        ("export default () => total(1)", "default"),
        ("total(1)", ""),
    ] {
        assert_eq!(users(&format!("{import}{code}\n")), [format!("app.ts::{owner} import [0]")], "{code}");
    }
}

#[test]
fn the_same_name_for_something_else_is_not_a_use() {
    let import = "import { total } from './price';\n";
    for app in [
        "function total() {}\nfunction bill() { total() }\n".to_owned(),
        "import { total } from './other';\ntotal();\n".to_owned(),
        "import { total } from 'price';\ntotal();\n".to_owned(),
        format!("{import}function bill(total) {{ total() }}\n"),
        format!("{import}const bill = total => total()\n"),
        format!("{import}function bill() {{ const total = 1; return total }}\n"),
        format!("{import}function bill() {{ if (x) {{ var total = 1 }} return total }}\n"),
        format!("{import}for (const total of rows) total()\n"),
        format!("{import}try {{}} catch (total) {{ total() }}\n"),
        format!("{import}function bill({{ total }}) {{ total() }}\n"),
        format!("{import}f({{ total: 1 }}); cart.total(); type T = {{ total: number }}\n"),
        format!("{import}type F = (total: number) => void\n"),
        format!("{import}const v = <total>x\n").replace("<total>x", "x"),
    ] {
        assert_eq!(users(&app), Vec::<String>::new(), "{app}");
    }
    // `const` ends with its block.
    assert_eq!(users(&format!("{import}function bill() {{ {{ const total = 1 }} total() }}\n")), ["app.ts::bill import [1]"]);
}

#[test]
fn a_use_is_followed_through_other_files() {
    let price = ("price.ts", TOTAL);
    let app = |from: &str| format!("import {{ total }} from '{from}';\nfunction bill() {{ total(1) }}\n");
    for (barrel, source) in [
        ("lib/index.ts", "export * from '../price';\n"),
        ("lib/index.ts", "export { total } from '../price';\n"),
        ("lib/index.ts", "import { total } from '../price';\nexport { total };\n"),
    ] {
        assert_eq!(signature("price.ts", "total", &[price, (barrel, source), ("app.ts", &app("./lib"))]), ["app.ts::bill import [1]"], "{source}");
    }
    let renamed = "import { sum } from './lib';\nfunction bill() { sum(1) }\n";
    assert_eq!(signature("price.ts", "total", &[price, ("lib.ts", "export { total as sum } from './price';\n"), ("app.ts", renamed)]),
        ["app.ts::bill import [1]"]);
}

#[test]
fn configuration_says_where_an_import_leads() {
    let app = |from: &str| format!("import {{ total }} from '{from}';\nfunction bill() {{ total(1) }}\n");
    for (path, config, from) in [
        ("tsconfig.json", r#"{ // mine
            "compilerOptions": { "paths": { "@/*": ["./src/*"], }, /* end */ } }"#, "@/price"),
        ("tsconfig.json", r#"{"compilerOptions": {"baseUrl": "src"}}"#, "price"),
        ("jsconfig.json", r#"{"compilerOptions": {"baseUrl": ".", "paths": {"money": ["src/price"]}}}"#, "money"),
        ("src/package.json", r#"{"name": "@shop/src"}"#, "@shop/src/price"),
        ("src/package.json", r#"{"name": "shop", "main": "./price.js"}"#, "shop"),
    ] {
        let found = signature("src/price.ts", "total", &[("src/price.ts", TOTAL), (path, config), ("web/app.ts", &app(from))]);
        assert_eq!(found, ["web/app.ts::bill import [1]"], "{config}");
    }
}

#[test]
fn a_default_export_is_found_under_any_name() {
    for (price, name) in [
        ("export default function total() {}\n", "total"),
        ("function total() {}\nexport default total;\n", "total"),
        ("const total = () => 1;\nexport { total as default };\n", "total"),
        ("export default () => 1;\n", "default"),
        ("module.exports = function total() {};\n", "total"),
        ("function total() {}\nmodule.exports = total;\n", "total"),
    ] {
        let app = "import sum from './price';\nfunction bill() { sum(1) }\n";
        let found = signature("price.js", name, &[("price.js", price), ("app.js", app)]);
        assert_eq!(found, ["app.js::bill import [1]"], "{price}");
    }
}

#[test]
fn common_js_exports_are_followed() {
    for price in [
        "exports.total = function (a) {};\n",
        "function total() {}\nmodule.exports = { total };\n",
        "module.exports = { total(a) {} };\n",
        "function total() {}\nexports.total = total;\n",
        "function total() {}\nmodule.exports.total = total;\n",
    ] {
        for app in ["const price = require('./price');", "import price from './price';", "import * as price from './price';"] {
            let app = format!("{app}\nfunction bill() {{ price.total(1) }}\n");
            let found = signature("price.js", "total", &[("price.js", price), ("app.js", &app)]);
            assert!(found.contains(&"app.js::bill module_attribute [1]".to_owned()), "{price}{app}: {found:?}");
        }
    }
}

#[test]
fn another_require_loads_something_else() {
    let load = "const price = require('./price'); price.total(1)";
    for app in [format!("function bill(require) {{ {load} }}"), format!("function bill() {{ {load}; function require() {{}} }}"),
        format!("function bill() {{ {load} }}\nfunction require() {{}}")] {
        assert_eq!(users(&app), Vec::<String>::new(), "{app}");
    }
    let own = format!("const require = createRequire(import.meta.url);\nfunction bill() {{ {load} }}\n");
    assert_eq!(users(&own), ["app.ts::bill module_attribute [1]"]);
}

#[test]
fn a_method_is_followed_when_the_source_says_what_it_is_called_on() {
    let import = "import { Cart, Till, open } from './cart';\n";
    for code in [
        "function bill(cart: Cart) { cart.add(1) }",
        "function bill(cart?: Cart | null) { cart?.add(1) }",
        "function bill() { const cart = new Cart(); cart.add(1) }",
        "function bill() { new Cart().next().add(1) }",
        "function bill(carts: Cart[]) { for (const cart of carts) cart.add(1) }",
        "function bill(carts: Cart[]) { carts.forEach(cart => cart.add(1)) }",
        "function bill(carts: Array<Cart>) { carts[0].add(1) }",
        "function bill(carts: Map<string, Cart>) { carts.get('a').add(1) }",
        "function bill(carts: Map<string, Cart>) { for (const cart of carts.values()) cart.add(1) }",
        "async function bill() { const cart = await open(); cart.add(1) }",
        "function bill(props: { a: 1 }, { cart }: Props) { cart.add(1) } interface Props { cart: Cart }",
        "function bill(x: unknown) { (x as Cart).add(1) }",
        "function bill({ cart }: { cart: Cart }) { cart.add(1) }",
        "function bill(props: { cart: Cart }) { props.cart.add(1) }",
        "function bill({ cart }: Props) { cart.add(1) } type Props = { cart: Cart }",
        "function bill({ cart }: Props & { x: 1 }) { cart.add(1) } type Props = { cart: Cart }",
        "function bill({ cart }: Props) { cart.add(1) } type Props = Base & { cart: Cart }; interface Base { x: 1 }",
        "function bill({ rows }: { rows: { cart: Cart }[] }) { rows.map(({ cart }) => cart.add(1)) }",
        "function bill(cart: Basket) { cart.add(1) } type Basket = Cart | null",
        "function bill() { const { add } = new Cart(); add(1) }",
    ] {
        let found = method_users(&format!("{import}{code}\n"));
        assert!(found.contains(&"app.ts::bill method [1]".to_owned()), "{code}: {found:?}");
    }
    for code in [
        "function bill(cart) { cart.add(1) }",
        "function bill(till: Till) { till.add() }",
        "function bill(cart: Cart | Till) { cart.add(1) }",
        "function bill() { let cart = new Cart(); cart = other(); cart.add(1) }",
        "function bill<Cart>(cart: Cart) { cart.add(1) }",
        "function bill({ cart }: { cart: Till }) { cart.add() }",
        "function bill({ add }: { add: Cart }) { add(1) }",
        "function bill({ cart }: Props) { cart.add(1) } type Props = { [cart: string]: Cart }",
        "function bill(cart: Basket) { cart.add(1) } type Basket = Cart[]",
    ] {
        assert_eq!(method_users(&format!("{import}{code}\n")), Vec::<String>::new(), "{code}");
    }
}

#[test]
fn this_and_super_follow_the_class() {
    let import = "import { Cart } from './cart';\n";
    for (code, owner) in [
        ("class Big extends Cart { fill() { this.add(1) } }", "Big.fill"),
        ("class Big extends Cart { fill() { super.add(1) } }", "Big.fill"),
        ("class Big extends Cart { fill = () => this.add(1) }", "Big.fill"),
        ("class Big extends Cart { fill() { rows.map(() => this.add(1)) } }", "Big.fill"),
        ("class Shop { cart = new Cart(); fill() { this.cart.add(1) } }", "Shop.fill"),
        ("class Shop { constructor(private cart: Cart) {} fill() { this.cart.add(1) } }", "Shop.fill"),
        ("class Shop { constructor(cart: Cart) { this.cart = cart } fill() { this.cart.add(1) } }", "Shop.fill"),
        ("class Shop { get cart(): Cart {} fill() { this.cart.add(1) } }", "Shop.fill"),
    ] {
        assert_eq!(method_users(&format!("{import}{code}\n")), [format!("app.ts::{owner} method [1]")], "{code}");
    }
    for code in [
        "class Big extends Cart { add() {} fill() { this.add(1) } }",
        "class Big extends Cart { fill() { rows.map(function () { this.add(1) }) } }",
    ] {
        assert_eq!(method_users(&format!("{import}{code}\n")), Vec::<String>::new(), "{code}");
    }
}

#[test]
fn a_constructor_is_used_wherever_its_class_is_made() {
    let cart = "export class Cart { constructor(rows) {} }\n";
    let app = "import { Cart } from './cart';\nfunction a() { new Cart(1) }\nclass Big extends Cart { constructor() { super(1) } }\n\
        function b() { new Big() }\nclass Small extends Cart {}\nfunction c() { new Small(1) }\nfunction d(cart: Cart) {}\n";
    let found = signature("cart.ts", "Cart.constructor", &[("cart.ts", cart), ("app.ts", app)]);
    assert_eq!(found, ["app.ts::Big.constructor constructor [2]", "app.ts::a constructor [1]", "app.ts::c constructor [5]"]);
}

#[test]
fn elements_are_uses_of_their_component() {
    let app = "import { Total } from './price';\nimport * as ui from './price';\nconst Bill = () => <Total rows={1}><total/></Total>;\n\
        function Other() { return <ui.Total/> }\n";
    let found = signature("price.tsx", "Total", &[("price.tsx", "export const Total = (props) => <b/>;\n"), ("app.tsx", app)]);
    assert_eq!(found, ["app.tsx::Bill import [2]", "app.tsx::Other module_attribute [3]"]);
}

#[test]
fn a_file_that_is_half_read_says_so() {
    let found = graph(json!({"file": "price.ts", "name": "total", "change": "signature"}),
        &[("price.ts", TOTAL), ("app.ts", "import { total } from './price';\ntotal(1);\nfunction ( {\n")]);
    assert_eq!(found["status"], "partial");
    assert_eq!(found["unread_files"], json!([{"path": "app.ts", "code": "syntax_error"}]));
}

/// What a change from `old` to `new` in `price.ts` is, as `change name now`.
fn changes(old: &str, new: &str) -> Vec<String> {
    let found = git_review(&[("price.ts", old)], &[("price.ts", Some(new))]);
    found["nodes"].as_array().unwrap().iter().filter(|n| !n["change"].is_null()).map(|n| {
        format!("{} {} {}", n["change"].as_str().unwrap(), n["name"].as_str().unwrap(), n["now"]["name"].as_str().unwrap_or("")).trim_end().to_owned()
    }).collect()
}

#[test]
fn a_type_is_no_starting_point() {
    let old = "export type Props = { a: 1, go(x): void };\ntype Two = Props & { b: 1 };\nexport const a = 1;\n";
    assert_eq!(changes(old, "export type Props = { go(x, y): void };\nexport const a = 1;\n"), Vec::<String>::new());
}

#[test]
fn a_signature_is_what_a_caller_has_to_match() {
    let old = "export function total(a: number, b?: string, { c, d = 1 }: P = {}, ...e) { return 1 }\n";
    for new in [
        "export function total(first: string, b?: string, { d = 1, c }: P = {}, ...rest) { return 1 }\n",
        "export function total(a: number, b?: string, { c, d = 1 }: P = {}, ...e): number { return 2 }\n",
        "// Why\nexport function total(\n  a: number,\n  b?: string,\n  { c, d = 1 }: P = {},\n  ...e\n) { return 1 }\n",
    ] {
        assert_eq!(changes(old, new), Vec::<String>::new(), "{new}");
    }
    for new in [
        "export function total(a: number, b: string, { c, d = 1 }: P = {}, ...e) { return 1 }\n",
        "export function total(a: number, b?: string, { c, x, d = 1 }: P = {}, ...e) { return 1 }\n",
        "export function total(a: number, b?: string, { c, d = 2 }: P = {}, ...e) { return 1 }\n",
        "export function total(a: number, b?: string) { return 1 }\n",
        "export async function total(a: number, b?: string, { c, d = 1 }: P = {}, ...e) { return 1 }\n",
    ] {
        assert_eq!(changes(old, new), ["signature total"], "{new}");
    }
    // Callers see the overloads.
    let overloads = "export function total(a: string): 1;\nexport function total(a: number): 2;\n";
    assert_eq!(changes(&format!("{overloads}export function total(a) {{}}\n"), &format!("{overloads}export function total(a, b?) {{}}\n")),
        Vec::<String>::new());
}

#[test]
fn a_renamed_function_is_told_from_a_deleted_one() {
    assert_eq!(changes("export function total(a) { return a + 1 }\n", "export const sum = (a) => a;\n"), ["deleted total"]);
    assert_eq!(changes("export function total(a) { return a ? total(1) : 0 }\n", "export function sum(a) { return a ? sum(1) : 0 }\n"), ["renamed total sum"]);
    assert_eq!(changes("class Cart { add(a) { return a + 1 } }\n", "class Cart { put(a) { return a + 1 } }\n"), ["renamed Cart.add Cart.put"]);
    // Two could be the new one.
    assert_eq!(changes("export function total(a) { return a }\n", "export function x(a) { return a }\nexport function y(a) { return a }\n"), ["deleted total"]);
}

#[test]
fn a_declaration_inside_a_block_is_not_one_of_the_file() {
    let old = "declare global { interface Window { a: 1 } }\nit('x', () => { function help() {} });\nexport const a = 1;\n";
    assert_eq!(changes(old, "export const a = 1;\n"), Vec::<String>::new());
    // A local function of a field is no method.
    let field = |x: &str| format!("class Cart {{ all = memo(() => {{ const help = () => {x}; return help() }}) }}\n");
    assert_eq!(changes(&field("1"), "class Cart { all = memo(() => 1) }\n"), Vec::<String>::new());
}

#[test]
fn what_took_the_place_of_a_deleted_function_ends_the_search() {
    let app = ("app.ts", "import { total } from './price';\ntotal(1);\n");
    let index = ("price.ts", "export function total() {}\nexport * from './other';\n");
    // Now found through `export *`, or as TypeScript in place of JavaScript.
    let moved = git_review(&[index, app, ("other.ts", "")], &[("price.ts", Some("export * from './other';\n")), ("other.ts", Some(TOTAL))]);
    assert_eq!(moved["edges"], json!([]));
    let converted = git_review(&[("price.js", TOTAL), app], &[("price.js", None), ("price.ts", Some(TOTAL))]);
    assert_eq!(converted["edges"], json!([]));
    let gone = git_review(&[index, app, ("other.ts", "")], &[("price.ts", Some("export * from './other';\n"))]);
    assert_eq!(edges(&gone), ["app.ts:: import [1]", "app.ts:: import_statement [0]"]);
}

#[test]
fn a_deleted_default_export_is_looked_for_by_file() {
    let app = ("web/app.js", "import sum from '../lib';\nexport const bill = () => sum(1);\n");
    for old in ["export default function total() {}\n", "function total() {}\nmodule.exports = total;\n"] {
        let found = git_review(&[("lib/index.js", old), app], &[("lib/index.js", Some("export const x = 1;\n"))]);
        assert_eq!(edges(&found), ["web/app.js:: import_statement [0]", "web/app.js::bill import [1]"], "{old}");
    }
    // `require` gives the function itself.
    let required = ("app.js", "const sum = require('./price');\nsum(1);\n");
    let whole = ("price.js", "module.exports = function total() {};\n");
    assert_eq!(edges(&git_review(&[whole, required], &[("price.js", None)])), ["app.js:: import [1]"]);
    assert_eq!(edges(&git_review(&[whole, ("app.js", "const price = require('./price');\nprice.x(1);\n")],
        &[("price.js", Some("exports.x = () => 1;\n"))])), Vec::<String>::new());
    let file = git_review(&[("lib/index.js", "export default class Cart {}\n"), app], &[("lib/index.js", None)]);
    assert_eq!(edges(&file), ["web/app.js:: import_statement [0]", "web/app.js::bill import [1]"]);
}

#[test]
fn each_language_is_followed_on_its_own() {
    let files = [("price.ts", TOTAL), ("app.ts", "import { total } from './price';\ntotal(1);\n"),
        ("price.py", "def total(rows): ...\n"), ("app.py", "from price import total\ntotal(1)\n"), ("a.go", "package a\n")];
    let found = git_review(&files, &[("price.ts", Some("export function total(rows, tax) {}\n")),
        ("price.py", Some("def total(rows, tax): ...\n")), ("a.go", Some("package b\n"))]);
    assert_eq!(edges(&found), ["app.py:: import [1]", "app.ts:: import [1]"]);
    assert_eq!(found["other_languages"], json!(["a.go"]));
}
