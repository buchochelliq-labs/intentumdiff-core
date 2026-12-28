//! How far the language of a review has been measured (core #385), as `metadata.language_support`.
//!
//! The numbers are written by `scripts/language_support.py` from the published scorecard.
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

fn levels() -> &'static Map<String, Value> {
    static LEVELS: OnceLock<Map<String, Value>> = OnceLock::new();
    LEVELS.get_or_init(|| {
        let data: Value = serde_json::from_str(include_str!("language_support.json"))
            .expect("language_support.json is generated");
        data["languages"].as_object().cloned().expect("an object of languages")
    })
}

/// The level of *language*, with its counts where cases were judged.
pub(crate) fn of(language: &str, is_text_comparison: bool) -> Value {
    if is_text_comparison {
        return json!({"level": "text_comparison"});
    }
    let Some(row) = levels().get(language) else {
        return json!({"level": "unmeasured"});
    };
    let mut support = json!({"level": row["level"]});
    for kind in ["real_changes", "harmless_edits"] {
        let (passed, executed) = (&row[kind][0], &row[kind][1]);
        if executed != 0 {
            support[kind] = json!({"passed": passed, "executed": executed});
        }
    }
    support
}

/// Names the level on a served review.
pub(crate) fn attach(diff: &mut Value) {
    let is_text = diff["is_fallback"] == true;
    let support = of(diff["language"].as_str().unwrap_or(""), is_text);
    // A review made before the metadata exists gets it at a later stage.
    if let Some(metadata) = diff.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata.insert("language_support".into(), support);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_names_how_far_its_language_is_measured() {
        let measured = of("python", false);
        assert_eq!(measured["level"], "measured");
        assert_eq!(measured["real_changes"]["passed"], measured["real_changes"]["executed"]);
        // No review of the language was judged, only how it reads files.
        assert_eq!(of("m", false), json!({"level": "limited"}));
        assert_eq!(of("typescript", false), json!({"level": "unmeasured"}));
        assert_eq!(of("no such language", false), json!({"level": "unmeasured"}));
    }

    #[test]
    fn a_text_comparison_does_not_carry_the_numbers_of_the_language() {
        let mut diff = json!({"language": "python", "is_fallback": true, "metadata": {"a": 1}});
        attach(&mut diff);
        assert_eq!(diff["metadata"], json!({"a": 1, "language_support": {"level": "text_comparison"}}));
    }
}
