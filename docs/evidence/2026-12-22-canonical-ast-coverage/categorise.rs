use intentumdiff_ast::{category::categorize, role::roles_for_native};
use std::io::Read;
fn main() {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).unwrap();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    let mut out = serde_json::Map::new();
    for (lang, types) in v["hist"].as_object().unwrap() {
        let mut m = serde_json::Map::new();
        for (t, n) in types.as_object().unwrap() {
            let c = format!("{:?}", categorize(t, lang));
            let c0 = format!("{:?}", categorize(t, ""));
            let roles: Vec<String> = roles_for_native(t).iter().map(|r| r.as_str().to_string()).collect();
            m.insert(t.clone(), serde_json::json!({"n": n, "cat": c, "cat_nolang": c0, "roles": roles}));
        }
        out.insert(lang.clone(), m.into());
    }
    println!("{}", serde_json::Value::Object(out));
}
