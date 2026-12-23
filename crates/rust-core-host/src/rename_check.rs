//! The verdict behind an editor's "check for leftover uses" of a renamed symbol (live op
//! `rename_check`).
//!
//! After a rename the open question is whether anything still says the old name. A text search
//! finds every place, but counts unrelated symbols that share the name. A language server knows
//! which symbol a name refers to, but only the editor can ask it, and it misses strings and
//! untyped calls. So the editor gathers both and this module decides: a place is left out only
//! when the server's answer ties it to a different symbol. Anything else, including a place
//! nobody asked about, stays unconfirmed. Nothing here reads a file or runs a server.

use crate::*;

/// Places one request may carry. An editor asks its language server about far fewer.
const MAX_PLACES: usize = 10_000;

/// What the editor gathered. Unknown fields are ignored, so the request can grow.
#[derive(Deserialize)]
struct Facts {
    old_name: String,
    new_name: String,
    /// What the server found for the renamed declaration; null when no server answered.
    #[serde(default)]
    references: Option<References>,
    /// Every place the old name appears, in the editor's order.
    places: Vec<Place>,
}

#[derive(Deserialize)]
struct References {
    found: u64,
    /// Whether the declaration itself is among them.
    includes_declaration: bool,
}

#[derive(Deserialize)]
struct Place {
    /// Text of each line the server says defines the name here; null when it could not be read.
    #[serde(default)]
    definitions: Vec<Option<String>>,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(is_word_char)
            && !text[at + word.len()..].chars().next().is_some_and(is_word_char)
    })
}

/// Whether a line only brings names in from elsewhere, or lists them as a line inside a
/// multi-line import does. Servers answer "defined at this import" when the import itself no
/// longer resolves, so such a line does not show that the old name still exists. An object
/// member can look the same; treating it as an import keeps a place listed, the safe way to err.
fn only_imports(line: &str) -> bool {
    static KEYWORD: OnceLock<regex::Regex> = OnceLock::new();
    static COMMENT: OnceLock<regex::Regex> = OnceLock::new();
    static NAME_LIST: OnceLock<regex::Regex> = OnceLock::new();
    let compile = |pattern: &str| regex::Regex::new(pattern).expect("static pattern");
    if KEYWORD
        .get_or_init(|| compile(r"\b(?:import|from|require|include|using|use)\b|\bexport\s*(?:type\s*)?\{"))
        .is_match(line)
    {
        return true;
    }
    let code = COMMENT.get_or_init(|| compile(r"/\*.*?(?:\*/|$)|//.*$|#.*$")).replace_all(line, "");
    NAME_LIST
        .get_or_init(|| {
            let item = r"(?:type\s+)?[\p{L}\p{N}_$]+(?:\s*(?:\bas\b|:)\s*[\p{L}\p{N}_$]+)?";
            compile(&format!(r"^[\s(){{}}]*{item}(?:\s*,\s*{item})*[\s,(){{}}\\]*$"))
        })
        .is_match(&code)
}

/// Whether one definition the server gave shows a symbol other than the renamed one.
fn is_other_symbol(definition: &Option<String>, old_name: &str) -> bool {
    definition
        .as_deref()
        .is_some_and(|line| !contains_word(line, old_name) || !only_imports(line))
}

/// Decide a `rename_check` request. The error is a message for the client.
pub fn rename_check_impl(request_json: &str) -> Result<Value, String> {
    let facts: Facts = serde_json::from_str(request_json).map_err(|e| format!("invalid rename_check request: {e}"))?;
    if facts.old_name.is_empty() || facts.new_name.is_empty() || facts.old_name == facts.new_name {
        return Err("rename_check needs two different names".to_owned());
    }
    if facts.places.len() > MAX_PLACES {
        return Err(format!("rename_check takes at most {MAX_PLACES} places"));
    }
    // A server that cannot find the renamed declaration does not know this code, so what it
    // says about the old name clears nothing.
    let known = facts.references.as_ref().is_some_and(|r| r.found > 0);
    let verdicts: Vec<&str> = facts
        .places
        .iter()
        .map(|place| {
            if known && place.definitions.iter().any(|d| is_other_symbol(d, &facts.old_name)) {
                "other_symbol"
            } else {
                "unconfirmed"
            }
        })
        .collect();
    let other = verdicts.iter().filter(|v| **v == "other_symbol").count();
    Ok(json!({
        "kind": "rename_check",
        "old_name": facts.old_name,
        "new_name": facts.new_name,
        // Uses of the new name, not counting its declaration; null when nothing was established.
        "confirmed_uses": facts.references.filter(|r| r.found > 0)
            .map(|r| r.found - u64::from(r.includes_declaration)),
        "places": verdicts,
        "unconfirmed": facts.places.len() - other,
        "other_symbols": other,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(references: Value, places: Value) -> Value {
        let request = json!({"op": "rename_check", "seq": 1, "old_name": "total", "new_name": "subtotal",
            "references": references, "places": places});
        rename_check_impl(&request.to_string()).unwrap()
    }

    fn verdict(definition: Value) -> String {
        let found = check(json!({"found": 3, "includes_declaration": true}), json!([{"definitions": [definition]}]));
        found["places"][0].as_str().unwrap().to_owned()
    }

    #[test]
    fn a_definition_elsewhere_ties_a_place_to_a_different_symbol() {
        for line in [
            "function total() {", "int total(int x) {", "func total() {", "const total = 3;", "total = 3",
            "class total:", "return total(x)", "export function sum(a) {", "function sum() { // was total",
            "pub fn total(x: u32) -> u32 {",
        ] {
            assert_eq!(verdict(json!(line)), "other_symbol", "{line}");
        }
    }

    #[test]
    fn a_leftover_import_never_clears_a_place() {
        for line in [
            "import { total } from \"./price\";", "from price import total", "use crate::price::total;",
            "const { total } = require('./price');", "#include <total>", "using Price.total;",
            "export { total }", "export type { total }", "  total,", "  total", "  total as sum,",
            "  total, // legacy name", "  total, /* old */", "  total,  # legacy", "  type total,",
            "  total, other,", "  other, total as sum", "  total: sum,", "  total)", "  total, \\",
        ] {
            assert_eq!(verdict(json!(line)), "unconfirmed", "{line}");
        }
    }

    #[test]
    fn what_was_not_established_stays_unconfirmed() {
        // An unreadable definition line, no definition, and a place nobody asked about.
        assert_eq!(verdict(Value::Null), "unconfirmed");
        let known = json!({"found": 1, "includes_declaration": true});
        let result = check(known, json!([{"definitions": []}, {}, {"definitions": [null, "function total() {"]}]));
        assert_eq!(result["places"], json!(["unconfirmed", "unconfirmed", "other_symbol"]));
        assert_eq!((&result["unconfirmed"], &result["other_symbols"]), (&json!(2), &json!(1)));
        assert_eq!(result["confirmed_uses"], 0);
        // No server for the renamed file: its other answers clear nothing either.
        for none in [Value::Null, json!({"found": 0, "includes_declaration": false})] {
            let result = check(none, json!([{"definitions": ["function total() {"]}]));
            assert_eq!(result["places"], json!(["unconfirmed"]));
            assert_eq!(result["confirmed_uses"], Value::Null);
        }
    }

    #[test]
    fn confirmed_uses_leave_out_the_declaration() {
        assert_eq!(check(json!({"found": 3, "includes_declaration": true}), json!([]))["confirmed_uses"], 2);
        assert_eq!(check(json!({"found": 3, "includes_declaration": false}), json!([]))["confirmed_uses"], 3);
    }

    #[test]
    fn a_name_is_matched_as_a_whole_word() {
        assert!(contains_word("a total b", "total") && contains_word("été.total", "total"));
        assert!(!contains_word("subtotal totals total_x $total étotal", "total"));
    }

    #[test]
    fn a_malformed_request_is_refused() {
        for bad in ["{", "{}", r#"{"old_name":"a","new_name":"a","places":[]}"#, r#"{"old_name":"","new_name":"b","places":[]}"#,
            r#"{"old_name":"a","new_name":"b"}"#, r#"{"old_name":"a","new_name":"b","places":[{"definitions":[1]}]}"#] {
            assert!(rename_check_impl(bad).is_err(), "{bad}");
        }
        let many = json!({"old_name": "a", "new_name": "b", "places": vec![json!({}); MAX_PLACES + 1]});
        assert!(rename_check_impl(&many.to_string()).is_err());
    }
}
