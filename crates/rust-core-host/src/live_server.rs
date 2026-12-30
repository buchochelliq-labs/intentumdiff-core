//! Live-server protocol layer (#100, A2.5 slice 1) — the wire contract for the keystroke-level
//! diff server: request validation, the repo-relative path security guard, and response shaping.
//! Moving it into the core defines the protocol ONCE so every binding's server shares it (the
//! north star). Transport (unix sockets / Windows named pipes + #88 DACLs), debounce, dispatch,
//! and the differ/review orchestration remain in the Python shell for now — later A2.5 slices
//! move those, ending in a native server the extension spawns.

use serde_json::{json, Value};

// Wire limits — the source of truth (Python `LiveServer` reads these back via `live_limits`).
pub const MAX_LINE_BYTES: u64 = 1_048_576; // 1 MiB
pub const MAX_CONTENT_BYTES: u64 = 512 * 1024; // 512 KiB
pub const MAX_DELTAS: u64 = 1_000;
pub const MAX_CLIENTS: u64 = 4;

fn error_obj(seq: i64, code: &str, message: &str, op: &str) -> Value {
    json!({
        "op": op,
        "seq": seq,
        "ok": false,
        "error": { "code": code, "message": message },
    })
}

/// python `LiveServer._error_response` (pure Rust — the binding-independent protocol API the
/// native live-server binary and the C ABI's `live_*` handlers call).
pub fn live_error_response_impl(seq: i64, code: &str, message: &str, op: &str) -> String {
    error_obj(seq, code, message, op).to_string()
}

/// The live protocol version this engine speaks, and every version it accepts (#260).
pub const LIVE_PROTOCOL_VERSION: i64 = 2;
pub const LIVE_SUPPORTED_PROTOCOL_VERSIONS: &[i64] = &[2];

/// Negotiate a `hello` request's `protocol_version` (#260). One rule for every transport:
/// - absent or null: the client takes the current version (`protocol_version` 2);
/// - an integer in `LIVE_SUPPORTED_PROTOCOL_VERSIONS`: accepted as requested;
/// - any other integer: rejected with `unsupported_protocol_version` (never silently
///   answered with a different version);
/// - anything else (string, float, bool, negative): rejected as `invalid_protocol_version`.
/// Returns either `{"op":"hello","seq",ok:true,"protocol_version",
/// "supported_protocol_versions"}` or the standard protocol error object, which also carries
/// `supported_protocol_versions` so a client can retry.
pub fn live_negotiate_protocol_impl(hello: &Value) -> Value {
    let seq = hello.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let supported = json!(LIVE_SUPPORTED_PROTOCOL_VERSIONS);
    let reject = |code: &str, message: String| {
        let mut response = error_obj(seq, code, &message, "hello");
        response["error"]["supported_protocol_versions"] = supported.clone();
        response
    };
    let version = match hello.get("protocol_version") {
        None | Some(Value::Null) => LIVE_PROTOCOL_VERSION,
        Some(Value::Number(n)) if n.is_u64() => i64::try_from(n.as_u64().unwrap_or(u64::MAX)).unwrap_or(i64::MAX),
        Some(value) => return reject("invalid_protocol_version",
            format!("protocol_version must be a non-negative integer, got {value}")),
    };
    if !LIVE_SUPPORTED_PROTOCOL_VERSIONS.contains(&version) {
        return reject("unsupported_protocol_version",
            format!("protocol_version {version} is not supported; supported: {LIVE_SUPPORTED_PROTOCOL_VERSIONS:?}"));
    }
    json!({"op": "hello", "seq": seq, "ok": true, "protocol_version": version,
        "supported_protocol_versions": supported})
}

#[cfg(test)]
mod protocol_negotiation_tests {
    use super::*;

    #[test]
    fn hello_versions_have_deterministic_outcomes() {
        let ok = live_negotiate_protocol_impl(&json!({"op": "hello", "seq": 1, "protocol_version": 2}));
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["protocol_version"], 2);
        let missing = live_negotiate_protocol_impl(&json!({"op": "hello", "seq": 2}));
        assert_eq!(missing["ok"], true);
        assert_eq!(missing["protocol_version"], LIVE_PROTOCOL_VERSION);
        let unsupported = live_negotiate_protocol_impl(&json!({"op": "hello", "seq": 3, "protocol_version": 999}));
        assert_eq!(unsupported["ok"], false, "999 must not be answered as accepted: {unsupported}");
        assert_eq!(unsupported["seq"], 3);
        assert_eq!(unsupported["error"]["code"], "unsupported_protocol_version");
        assert_eq!(unsupported["error"]["supported_protocol_versions"], json!([2]));
        assert!(unsupported.get("protocol_version").is_none());
        for bad in [json!("2"), json!(2.5), json!(2.0), json!(-1), json!(true), json!([2])] {
            let r = live_negotiate_protocol_impl(&json!({"op": "hello", "seq": 4, "protocol_version": bad}));
            assert_eq!(r["error"]["code"], "invalid_protocol_version", "{bad}: {r}");
        }
    }
}

/// python `LiveServer._limits` (pure Rust).
pub fn live_limits_impl() -> String {
    json!({
        "max_line_bytes": MAX_LINE_BYTES,
        "max_content_bytes": MAX_CONTENT_BYTES,
        "max_deltas": MAX_DELTAS,
        "max_clients": MAX_CLIENTS,
    })
    .to_string()
}

/// python `LiveServer._capabilities` (pure Rust).
pub fn live_capabilities_impl() -> String {
    json!({
        "operations": ["hello", "diff", "review", "cancel", "asset_diff", "rename_check", "impact"],
        "legacy_diff": true,
        "stream": true,
        "per_request_ref": true,
        "edit_deltas": true,
        "review": true,
        "review_streaming": true,
        "cross_file_changes": true,
    })
    .to_string()
}

/// Capabilities of the synchronous native transport. Python retains its streaming contract.
pub fn live_native_capabilities_impl() -> String {
    let mut capabilities: Value = serde_json::from_str(&live_capabilities_impl())
        .expect("canonical capabilities are valid JSON");
    for feature in ["stream", "review_streaming", "edit_deltas"] {
        capabilities[feature] = json!(false);
    }
    capabilities.to_string()
}

#[cfg(test)]
mod native_capability_tests {
    use super::*;

    #[test]
    fn native_flags_match_transport_without_changing_python_capabilities() {
        let native: Value = serde_json::from_str(&live_native_capabilities_impl()).unwrap();
        let mut expected: Value = serde_json::from_str(&live_capabilities_impl()).unwrap();
        for feature in ["stream", "review_streaming", "edit_deltas"] {
            assert_eq!(expected[feature], true);
            assert_eq!(native[feature], false);
            expected[feature] = json!(false);
        }
        assert_eq!(native, expected);
    }
}

/// The repo-relative path security guard (mirrors python `_normalise_request_path`): reject
/// absolute paths, `..` traversal, and any drive/URI-scheme (`:`), returning the backslash-
/// normalised path. Returns `Ok(normalised)` or `Err((code, message))`.
fn normalise_path(path: &str) -> Result<String, (&'static str, &'static str)> {
    let normalised = path.replace('\\', "/");
    let parts: Vec<&str> = normalised.split('/').collect();
    if normalised.starts_with('/') || parts.iter().any(|p| *p == "..") {
        return Err((
            "invalid_path",
            "path must be repository-relative and must not contain '..'",
        ));
    }
    if parts.iter().any(|p| p.contains(':')) {
        return Err(("invalid_path", "path must not contain a drive or URI scheme"));
    }
    Ok(normalised)
}

/// python `LiveServer._normalise_request_path` (seq-less, pure Rust): the caller wraps an error
/// with seq.
pub fn live_normalise_request_path_impl(path: &str) -> String {
    match normalise_path(path) {
        Ok(p) => json!({ "ok": true, "path": p }).to_string(),
        Err((code, message)) => json!({ "ok": false, "code": code, "message": message }).to_string(),
    }
}

/// python `LiveServer._request_seq` — `int(request.get("seq", 0))` with the try/except guard.
/// Absent seq -> 0; a JSON number (float truncates toward zero) or numeric string parses;
/// null / list / object -> `invalid_seq`.
///
/// Every accepted seq must be the exact i64 the client sent (#258): a value outside
/// [i64::MIN, i64::MAX] is `invalid_seq`, never clamped onto another request's identity.
fn parse_seq(req: &Value) -> Result<i64, ()> {
    match req.get("seq") {
        None => Ok(0),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            if n.is_u64() {
                return Err(()); // an integer above i64::MAX
            }
            float_seq(n.as_f64().ok_or(())?)
        }
        Some(Value::String(s)) => s.trim().parse::<i64>().map_err(|_| ()),
        Some(Value::Bool(b)) => Ok(i64::from(*b)), // Python: int(True)==1, int(False)==0
        _ => Err(()), // null / array / object -> TypeError in Python
    }
}

/// A fractional JSON seq truncates toward zero (Python `int(4.9) == 4`), but only inside the
/// range where every integer is exactly representable as f64 (|n| <= 2^53). serde_json parses
/// an integer literal beyond i64/u64 (e.g. -9223372036854775809) into the nearest f64, so a
/// larger float can no longer be told apart from a neighbouring request id; `as i64` would also
/// saturate 1e30 to i64::MAX. Exact integers of any i64 size arrive through `as_i64` instead.
fn float_seq(f: f64) -> Result<i64, ()> {
    const MAX_EXACT: f64 = 9_007_199_254_740_992.0; // 2^53
    let t = f.trunc();
    if !t.is_finite() || t.abs() > MAX_EXACT {
        return Err(());
    }
    Ok(t as i64)
}

/// python `LiveServer._request_seq` -> `{"seq": N}` or `{"error": <response>}` (pure Rust).
pub fn live_request_seq_impl(request_json: &str) -> Result<String, String> {
    let req: Value = serde_json::from_str(request_json)
        .map_err(|e| format!("invalid request json: {e}"))?;
    Ok(match parse_seq(&req) {
        Ok(seq) => json!({ "seq": seq }).to_string(),
        Err(()) => json!({ "error": error_obj(0, "invalid_seq", "invalid seq field", "error") })
            .to_string(),
    })
}

/// python `LiveServer._parse_diff_request` — full diff-request validation (pure Rust).
/// Returns `{"parsed": {op, seq, path, content, ref, stream, deltas}}` (deltas raw for the
/// caller to build `EditDelta` from) or `{"error": <response>}`.
pub fn live_parse_diff_request_impl(request_json: &str, default_ref: &str) -> Result<String, String> {
    let req: Value = serde_json::from_str(request_json)
        .map_err(|e| format!("invalid request json: {e}"))?;

    let seq = match parse_seq(&req) {
        Ok(s) => s,
        Err(()) => {
            return Ok(json!({
                "error": error_obj(0, "invalid_seq", "invalid seq field", "error")
            })
            .to_string());
        }
    };
    let err = |code: &str, message: &str| -> Result<String, String> {
        Ok(json!({ "error": error_obj(seq, code, message, "diff") }).to_string())
    };

    // path (required, non-empty string) + security guard
    let path = match req.get("path").and_then(Value::as_str) {
        Some(p) if !p.is_empty() => match normalise_path(p) {
            Ok(p) => p,
            Err((code, message)) => return err(code, message),
        },
        _ => return err("invalid_path", "path must be a string"),
    };

    // deltas (optional list; count cap; per-entry validation stays in the Python shell)
    let deltas = match req.get("deltas") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return err("invalid_deltas", "deltas must be a list"),
    };

    // content (required string; UTF-8 byte cap). An omitted buffer is not an empty one (#257):
    // treating it as "" reported the user's edit as deletion of the whole file. Deltas are
    // incremental-parse hints over the full buffer, so a delta-only request is unsupported on
    // every transport rather than a way to describe the new content.
    let content = match req.get("content") {
        Some(Value::String(s)) => s.clone(),
        None if !deltas.is_empty() => {
            return err(
                "unsupported_feature",
                "delta-only diff requests are not supported; send the full buffer as content",
            )
        }
        None => return err("invalid_content", "content is required"),
        Some(_) => return err("invalid_content", "content must be a string"),
    };
    if content.len() as u64 > MAX_CONTENT_BYTES {
        return err(
            "content_too_large",
            &format!("content exceeds {MAX_CONTENT_BYTES} byte limit"),
        );
    }

    // ref (optional; null/empty -> default_ref; must be a string)
    let ref_val = match req.get("ref") {
        None | Some(Value::Null) => default_ref.to_string(),
        Some(Value::String(s)) if s.is_empty() => default_ref.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return err("invalid_ref", "ref must be a string"),
    };

    // stream (optional bool)
    let stream = match req.get("stream") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Bool(b)) => Value::Bool(*b),
        Some(_) => return err("invalid_stream", "stream must be a boolean"),
    };

    if deltas.len() as u64 > MAX_DELTAS {
        return err(
            "too_many_deltas",
            &format!("deltas count exceeds {MAX_DELTAS} limit"),
        );
    }

    Ok(json!({
        "parsed": {
            "op": "diff",
            "seq": seq,
            "path": path,
            "content": content,
            "ref": ref_val,
            "stream": stream,
            "deltas": deltas,
        }
    })
    .to_string())
}

/// python truthiness of an optional JSON value (`bool(request.get(key, False))`).
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// python `LiveServer._process_review_request` input validation — old_ref/new_ref/stream
/// (pure Rust). *seq* is already validated by the caller (`_request_seq`). Returns
/// `{"parsed": {old_ref, new_ref, stream}}` or `{"error": <response>}` (op="review").
pub fn live_parse_review_request_impl(
    request_json: &str,
    default_ref: &str,
    seq: i64,
) -> Result<String, String> {
    let req: Value = serde_json::from_str(request_json)
        .map_err(|e| format!("invalid request json: {e}"))?;
    let err = |code: &str, message: &str| -> Result<String, String> {
        Ok(json!({ "error": error_obj(seq, code, message, "review") }).to_string())
    };

    // old_ref: absent / null / "" -> default_ref; non-string -> error.
    let old_ref = match req.get("old_ref") {
        None | Some(Value::Null) => default_ref.to_string(),
        Some(Value::String(s)) if s.is_empty() => default_ref.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return err("invalid_ref", "old_ref must be a string"),
    };
    // new_ref: absent / null -> ""; non-string -> error (empty string is kept).
    let new_ref = match req.get("new_ref") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return err("invalid_ref", "new_ref must be a string"),
    };
    let stream = truthy(req.get("stream"));

    Ok(json!({
        "parsed": { "old_ref": old_ref, "new_ref": new_ref, "stream": stream }
    })
    .to_string())
}

/// Mirror `guardrails._find_policy_path` / `_is_policy_file` for the live path: a guardrail policy
/// is in effect when the target file IS `intentumdiff.yaml`, a `guardrail_policy_path` is configured,
/// or an `intentumdiff.yaml` is discovered walking from the repo root upward. The native non-Python
/// diff chain doesn't attach guardrail violations, so the caller defers to the full differ when
/// this returns true (the common no-policy case is served natively).
/// Load the repo's `intentumdiff.yaml` `config:` section (the #99 loader) — the SAME config the
/// Python live-server builds its DiffConfig from (`_load_cli_config(config_start_path=repo)`).
/// Returns the validated mapping as JSON ("{}" when no file), Err on a malformed file.
pub fn live_load_project_config_impl(repo_path: &str) -> Result<String, String> {
    crate::config::load_config_section(Some(repo_path), None)
}

fn is_guardrail_policy_filename(p: &str) -> bool {
    std::path::Path::new(p)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("intentumdiff.yaml"))
        .unwrap_or(false)
}

/// The loaded guardrail-policy state for a request (#100 native guardrails):
/// - `NoRules`: no policy anywhere, guardrails disabled, or `guardrails.protected` empty/absent —
///   nothing to evaluate; serving is fully differ-faithful.
/// - `Rules`: strictly-parsed protected rules (python `_parse_rule` mirror) the native chain
///   evaluates via the A1.3 engine.
/// - `Defer`: unreadable/unparseable policy or an off-spec rule — python RAISES for these, so the
///   differ's behaviour must win; fall back.
pub(crate) enum GuardrailPolicyState {
    NoRules,
    Rules(Vec<Value>),
    Defer(String),
}

/// The languages protected rules may target (python `GUARDRAIL_CONFIG_LANGUAGES` =
/// keyed-data | resource-profile) — all served by the native wasm chain, never by the batch.

fn load_guardrail_policy_state(repo_path: &str, config: &Value) -> GuardrailPolicyState {
    // python apply_guardrails_to_diff: `if not config.guardrails_enabled: return diff`.
    if config.get("guardrails_enabled").and_then(Value::as_bool) == Some(false) {
        return GuardrailPolicyState::NoRules;
    }
    let explicit = config
        .get("guardrail_policy_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from);
    let discovered = explicit.or_else(|| {
        let mut dir = std::path::Path::new(repo_path).to_path_buf();
        loop {
            let candidate = dir.join("intentumdiff.yaml");
            if candidate.exists() {
                return Some(candidate);
            }
            match dir.parent() {
                Some(parent) => dir = parent.to_path_buf(),
                None => return None,
            }
        }
    });
    let Some(policy_path) = discovered else {
        return GuardrailPolicyState::NoRules;
    };
    let raw = match std::fs::read_to_string(&policy_path) {
        Ok(raw) => raw,
        Err(e) => return GuardrailPolicyState::Defer(format!("guardrail policy unreadable: {e}")),
    };
    match crate::guardrail_policy::parse_policy(&raw) {
        Ok(rules) if rules.is_empty() => GuardrailPolicyState::NoRules,
        Ok(rules) => GuardrailPolicyState::Rules(rules),
        Err(error) => GuardrailPolicyState::Defer(error),
    }
}

/// python `apply_guardrails_to_diff`'s policy-file check: a change to intentumdiff.yaml itself is
/// an IMMUTABLE violation regardless of rules.
fn policy_file_violation(diff: &Value, old_filename: &str, new_filename: &str) -> Value {
    crate::guardrail_policy::policy_file_violation(diff, old_filename, new_filename)
}

// Core owns the completeness policy for every caller (native stdio, C ABI and
// Python host). A fallback tree or incomplete parse diagnostics are not proof of
// a semantic diff, even when the engine can represent unparsed source (#17).
// Preserve the existing `fallback` envelope so host bindings cannot mistake
// a declined computation for a successfully verified change.
fn live_diff_parse_incomplete_reason(diff: &Value) -> Option<String> {
    let parse_errors = diff.get("parse_errors").and_then(Value::as_array);
    // Core marked the parts that it could not read and never calls the file equivalent.
    if crate::partial_review::is_partial(diff)
        && diff["is_fallback"] == false
        && diff["is_style_only"] == false
        && diff["changes"].is_array()
        && parse_errors.is_some_and(|errors| !errors.is_empty())
        && (diff["incomplete"]["reason"] == crate::partial_review::REASON_UNREAD_PARTS
            || diff["completeness"] == crate::completeness::COMPLETE && diff["has_semantic_changes"] == false)
    {
        return None;
    }
    if diff.get("is_fallback").and_then(Value::as_bool) == Some(false)
        && parse_errors.is_some_and(Vec::is_empty)
        && diff.get("changes").and_then(Value::as_array).is_some()
    {
        return None;
    }
    Some(
        parse_errors
            .and_then(|items| items.first())
            .map(|error| {
                error
                    .as_str()
                    .or_else(|| error.get("message").and_then(Value::as_str))
                    .map(str::to_owned)
                    .unwrap_or_else(|| error.to_string())
            })
            .unwrap_or_else(|| "Rust returned an uncertified or malformed parse result".to_owned()),
    )
}

/// `{"fallback": <reason>}`, typed with `fallback_code: "plugin_parse_error"` when a parser
/// component declined to parse a side and returned its in-band `{"error": ...}` envelope
/// (core #314). Incomplete or invalid input mid-edit is the usual cause: the reason keeps the
/// parser's own message, and the code lets a binding offer the source fallback instead of
/// reporting an engine failure.
pub(crate) fn live_fallback_response(reason: &str) -> String {
    let mut response = json!({ "fallback": reason });
    if reason.contains(PLUGIN_ERROR_PREFIX) {
        response["fallback_code"] = json!("plugin_parse_error");
    }
    response.to_string()
}

/// The prefix `reject_plugin_error_envelope` gives a parser's in-band error.
pub(crate) const PLUGIN_ERROR_PREFIX: &str = "plugin returned error (";

fn live_incomplete_file_response(path: &str, reason: &str) -> String {
    json!({
        "fallback": format!("{path}: {reason}"),
        "fallback_code": "native_parse_incomplete"
    })
    .to_string()
}

pub(crate) fn certify_live_diff_value(mut diff: Value) -> Result<Value, String> {
    if let Some(reason) = live_diff_parse_incomplete_reason(&diff) {
        return Err(reason);
    }
    stamp_rust_owner(&mut diff)?;
    Ok(diff)
}

/// One file of a Git review. A file whose syntax could not be read does not stop the review of
/// the others: it is served as the text comparison core marked `not_reviewed`, and its reason
/// goes in `parse_errors` of the whole review, so the result never claims to be complete (#193).
/// Any other uncertified or malformed result still declines the review.
fn certify_review_file(mut diff: Value, path: &str, parse_errors: &mut Vec<Value>) -> Result<Value, String> {
    let Some(reason) = live_diff_parse_incomplete_reason(&diff) else {
        if let Some(error) = diff["parse_errors"][0].as_str() { parse_errors.push(json!(format!("{path}: {error}"))); }
        return certify_live_diff_value(diff);
    };
    let marked = diff["metadata"]["review_status"] == crate::source_fallback::NOT_REVIEWED
        && diff["is_fallback"] == true
        && diff["changes"].is_array()
        && diff["parse_errors"].as_array().is_some_and(|errors| !errors.is_empty());
    if !marked {
        return Err(reason);
    }
    stamp_rust_owner(&mut diff)?;
    parse_errors.push(json!(format!("{path}: {}", crate::source_fallback::not_reviewed_reason(&diff).unwrap_or(&reason))));
    Ok(diff)
}

/// `(side, message)` of a parser's in-band error, as `reject_plugin_error_envelope` words it.
fn plugin_error_parts(reason: &str) -> Option<(&str, &str)> {
    reason.strip_prefix(PLUGIN_ERROR_PREFIX)?.split_once("): ")
}

pub(crate) fn stamp_rust_owner(diff: &mut Value) -> Result<(), String> {
    // Both direct and commit-wide native paths must publish the same ownership
    // contract, from Rust itself. Never overwrite a contradictory provenance.
    let metadata = &mut diff["metadata"];
    if metadata.is_null() {
        *metadata = json!({});
    }
    if !metadata.is_object() {
        return Err("invalid Rust diff metadata".to_owned());
    }
    if let Some(owner) = metadata.get("engine_owner") {
        if owner.as_str() != Some("rust") {
            return Err("contradictory diff engine ownership".to_owned());
        }
    } else {
        metadata["engine_owner"] = json!("rust");
    }
    Ok(())
}

fn certified_live_diff_response(diff: Value, path: &str) -> String {
    match certify_live_diff_value(diff) {
        Ok(certified) => json!({ "diff": certified }).to_string(),
        Err(reason) => live_incomplete_file_response(path, &reason),
    }
}

#[cfg(test)]
mod live_parse_completeness_tests {
    use super::*;

    #[test]
    fn declines_fallbacks_parse_errors_and_malformed_completeness_fields() {
        for diff in [
            json!({"is_fallback": true, "parse_errors": []}),
            json!({"is_fallback": false, "parse_errors": ["syntax error"]}),
            json!({"is_fallback": false, "parse_errors": [{"message": "bad token"}]}),
            json!({"is_fallback": false, "parse_errors": "not an array"}),
            json!({"is_fallback": false, "parse_errors": [], "changes": {}}),
            json!({"is_fallback": false}),
            json!({"parse_errors": []}),
            json!({"is_fallback": "false", "parse_errors": []}),
        ] {
            let actual: Value = serde_json::from_str(&certified_live_diff_response(diff, "example.py"))
                .expect("valid structured response");
            assert!(actual.get("diff").is_none(), "{actual}");
            assert_eq!(actual["fallback_code"], "native_parse_incomplete", "{actual}");
            assert!(actual["fallback"].as_str().is_some_and(|s| !s.is_empty()), "{actual}");
        }
    }

    #[test]
    fn certifies_complete_and_empty_valid_semantic_diffs_without_inventing_changes() {
        for changes in [json!([]), json!([{"change_type": "MODIFICATION"}])] {
            let diff = json!({
                "is_fallback": false,
                "parse_errors": [],
                "changes": changes
            });
            let actual: Value = serde_json::from_str(&certified_live_diff_response(diff.clone(), "example.py"))
                .expect("valid response");
            let mut expected = diff;
            expected["metadata"] = json!({"engine_owner": "rust"});
            assert_eq!(actual["diff"], expected);
            assert!(actual.get("fallback").is_none(), "{actual}");
        }
    }

    #[test]
    fn commit_file_certification_stamps_owner_without_modifying_changes_or_spans() {
        let diff = json!({
            "old_filename": "app.ts",
            "new_filename": "app.ts",
            "is_fallback": false,
            "parse_errors": [],
            "changes": [{"change_type": "MODIFICATION", "old_position": {"start_byte": 1}}],
            "metadata": {"source": "wasm"}
        });
        let certified = certify_live_diff_value(diff.clone()).expect("certified commit item");
        assert_eq!(certified["metadata"]["engine_owner"], "rust");
        assert_eq!(certified["metadata"]["source"], "wasm");
        assert_eq!(certified["changes"], diff["changes"]);
        assert_eq!(certified["old_filename"], diff["old_filename"]);
        assert_eq!(certified["new_filename"], diff["new_filename"]);
    }

    #[test]
    fn preserves_rust_metadata_but_rejects_false_or_malformed_provenance() {
        let base = json!({"is_fallback": false, "parse_errors": [], "changes": []});
        let mut complete = base.clone();
        complete["metadata"] = json!({"engine_owner": "rust", "source": "native"});
        let accepted: Value = serde_json::from_str(
            &certified_live_diff_response(complete.clone(), "example.py")
        ).unwrap();
        assert_eq!(accepted["diff"], complete);

        for metadata in [
            json!({"engine_owner": "python"}),
            json!({"engine_owner": false}),
            json!("invalid metadata"),
        ] {
            let mut invalid = base.clone();
            invalid["metadata"] = metadata;
            let declined: Value = serde_json::from_str(
                &certified_live_diff_response(invalid, "example.py")
            ).unwrap();
            assert!(declined.get("diff").is_none(), "{declined}");
            assert_eq!(declined["fallback_code"], "native_parse_incomplete");
        }
    }
}

/// python `LiveServer._process_request_with_source` (non-streaming) — the native single-file
/// diff handler (#100, A2.5 Phase A1). Reads the "old" side (blob@ref), takes the live *content*
/// as the "new" side, and runs the certified native batch (`diff_batch_impl`) for Python.
///
/// Two native paths, resolved via the bundled parser manifest: Python (`.py`/`.pyi`, empty
/// wasm_path) runs the certified native batch (`diff_batch_impl`); every other resolved language
/// runs the native non-Python chain (`native_wasm_single_diff`: wasm-parse -> finalize ->
/// invariances -> assemble, mirroring the differ's routed `_diff_single`). Either path returns
/// `{"fallback": <reason>}` for an uncovered case (unresolved extension, uncertified batch item,
/// off-spec guardrail policy, finalize declined). These declines are not
/// certified semantic results and the Python live transport must fail closed.
/// *config_json* is `self._differ._config` marshalled by the caller. Returns
/// `{"diff": <SemanticDiff>}` on a served result, else `{"fallback": <reason>}`.
pub fn live_handle_diff_impl(
    repo_path: &str,
    path: &str,
    git_ref: &str,
    content: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    // A proved absent path at a valid commit is a legitimate addition. Invalid
    // Git refs, read failures and invalid UTF-8 must never become an empty or
    // replacement-character baseline before Rust computes source spans (#207).
    let old_source = match crate::vcs_backend::read_live_git_blob_strict(
        repo_path, path, git_ref,
    )? {
        Some(bytes) => String::from_utf8(bytes)
            .map_err(|e| format!("invalid UTF-8 in live Git baseline {path:?}: {e}"))?,
        None => String::new(),
    };
    diff_resolved_sources(repo_path, path, &old_source, content, config_json, wasm_dir)
}

#[cfg(test)]
mod strict_live_git_baseline_tests {
    use super::*;
    use std::process::Command;

    fn git(root: &std::path::Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .expect("git executable required for Rust Git-source acceptance");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn live_git_baselines_are_byte_exact_and_missing_refs_fail_closed() {
        let repo = tempfile::tempdir().expect("temporary repo");
        let root = repo.path();
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.name", "IntentumDiff CI"]);
        git(root, &["config", "user.email", "ci@example.invalid"]);
        std::fs::write(root.join("good.py"), "value = 'é'\n").unwrap();
        std::fs::write(root.join("bad.py"), b"value = \xff\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "strict source acceptance"]);
        let path = root.to_str().expect("utf8 temporary test path");

        assert_eq!(
            crate::vcs_backend::read_live_git_blob_strict(path, "good.py", "HEAD").unwrap(),
            Some("value = 'é'\n".as_bytes().to_vec())
        );
        assert_eq!(
            crate::vcs_backend::read_live_git_blob_strict(path, "missing.py", "HEAD").unwrap(),
            None
        );
        let raw = crate::vcs_backend::read_live_git_blob_strict(path, "bad.py", "HEAD")
            .unwrap()
            .expect("committed bad source exists");
        assert_eq!(raw, b"value = \xff\n");

        let invalid = live_handle_diff_impl(path, "bad.py", "HEAD", "value = 1\n", "{}", "");
        assert!(invalid.unwrap_err().contains("invalid UTF-8 in live Git baseline"));

        let bad_ref = live_handle_diff_impl(
            path, "good.py", "not-a-real-ref", "value = 2\n", "{}", "",
        );
        assert!(bad_ref.is_err(), "an invalid ref cannot become an empty baseline");
    }
}

/// Content-vs-content diff with the SAME resolution/guardrail/branch behaviour as the live
/// diff handler, minus the git read — the native LSP server's `intentumdiff/semanticDiff`
/// two-file mode (#100 S3; the Python server serves it via `StringSource` + the differ).
pub fn live_diff_contents_impl(
    repo_path: &str,
    path: &str,
    old_content: &str,
    new_content: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    diff_resolved_sources(repo_path, path, old_content, new_content, config_json, wasm_dir)
}

/// Independently require the entire Python token stream to match before serving
/// a style-only result. Named-only CSTs can omit anonymous operators/keywords:
/// even if the CST hashes match, `async for` -> `for` must not be certified.
/// Every leaf token (including anonymous punctuation and keywords) is preserved;
/// only tree-sitter-confirmed comments are trivia. Invalid parses fail closed.
pub(crate) fn python_significant_tokens(source: &str) -> Result<Vec<(String, String)>, String> {
    fn collect(
        node: tree_sitter::Node<'_>,
        bytes: &[u8],
        out: &mut Vec<(String, String)>,
    ) -> Result<(), String> {
        if node.kind() == "comment" {
            return Ok(());
        }
        if node.is_missing() || node.is_error() {
            return Err("Python syntax is not sufficiently parsed for style-only proof".to_owned());
        }
        // String content is one token: its children are only the escapes, not the text between.
        if node.child_count() == 0 || node.kind() == "string_content" {
            let token = node.utf8_text(bytes)
                .map_err(|error| format!("Python token is not UTF-8: {error}"))?;
            out.push((node.kind().to_owned(), token.to_owned()));
            return Ok(());
        }
        // The same rules as `opaque_payload::normalized_tokens`: `[1, 2,]` is `[1, 2]`, but the
        // only comma of a tuple or a subscript counts; `from m import (a)` is `import a`.
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).filter(|child| child.kind() != "comment").collect();
        // `{a=}` prints the expression as it is typed, spaces included.
        if node.kind() == "interpolation" && children.iter().any(|child| child.kind() == "=") {
            out.push(("self-documenting".to_owned(), node.utf8_text(bytes).unwrap_or_default().to_owned()));
        }
        let count = |kind: &str| children.iter().filter(|child| child.kind() == kind).count();
        let (commas, colons) = (count(","), count(":"));
        let bare = crate::opaque_payload::optional_parentheses(node.kind());
        for (index, child) in children.iter().enumerate() {
            let next = children.get(index + 1).map(|child| child.kind());
            let skipped = match child.kind() {
                "," => crate::opaque_payload::trailing_comma_is_layout(node.kind(), commas, next, "python"),
                "(" | ")" => bare,
                ":" => node.kind() == "slice" && colons == 2 && next.is_none(),
                ";" | "line_continuation" => true,
                _ => false,
            };
            if !skipped { collect(*child, bytes, out)?; }
        }
        Ok(())
    }

    let tree = crate::parse_python_tree(source)?;
    if tree.root_node().has_error() {
        return Err("Python syntax contains errors; style-only equivalence unproven".to_owned());
    }
    let mut tokens = Vec::new();
    collect(tree.root_node(), source.as_bytes(), &mut tokens)?;
    Ok(tokens)
}

/// Whether both sources parse and have the same tokens, so an equal hash is a proof.
pub(crate) fn python_same_tokens(old_source: &str, new_source: &str) -> bool {
    matches!((python_significant_tokens(old_source), python_significant_tokens(new_source)), (Ok(a), Ok(b)) if a == b)
}

/// A style-only Python diff assembled by the routed review (`routed_review::complete`), so the
/// native server returns the same DTO and `generic.style_only_shortcut` evidence as the wheel.
/// Only called after the batch proved style equivalence (`STYLE_ONLY_NOT_CERTIFIED`).
fn python_style_only_live_diff(old_source: &str, new_source: &str, path: &str) -> Result<Value, String> {
    python_style_only_live_diff_named(old_source, new_source, path, path)
}

fn python_style_only_live_diff_named(
    old_source: &str,
    new_source: &str,
    old_filename: &str,
    new_filename: &str,
) -> Result<Value, String> {
    if old_source == new_source {
        return Err("style-only decline on identical sources".to_owned());
    }
    if python_significant_tokens(old_source)? != python_significant_tokens(new_source)? {
        return Err("Python syntax tokens differ; style-only equivalence unproven".to_owned());
    }
    crate::routed_review::complete(&json!({
        "language": "python",
        "old_source": old_source,
        "new_source": new_source,
        "old_filename": old_filename,
        "new_filename": new_filename,
        "finalized": {"changes": [], "change_groups": [], "ignored_style_changes": [], "is_style_only": true},
    }))
}

/// Whether the certified batch declined any Python file only because it proved it style-only.
fn batch_has_style_only_decline(batch: &Value) -> bool {
    batch.get("diffs").and_then(Value::as_array).is_some_and(|items| {
        items.iter().any(|item| {
            item.get("status").and_then(Value::as_str) != Some(crate::COMPLETE)
                && item.get("reason").and_then(Value::as_str) == Some(crate::STYLE_ONLY_NOT_CERTIFIED)
        })
    })
}

/// Whether the batch declined a file for a reason that lies in the file (`unreviewed_files`).
fn batch_has_file_fault(batch: &Value) -> bool {
    batch.get("diffs").and_then(Value::as_array).into_iter().flatten()
        .any(|item| item["status"] != crate::COMPLETE
            && item["reason"].as_str().and_then(crate::unreviewed_files::file_fault).is_some())
}

/// The rules that protect a file cannot be checked without its tree. They must not be passed over
/// in silence, so one that applies to the file is an error.
fn attach_treeless_guardrails(diff: &mut Value, rules: Option<&[Value]>, language: &str, old_path: &str, new_path: &str)
    -> Result<(), String>
{
    let Some(rules) = rules else { return Ok(()) };
    let violations = crate::evaluate_guardrail_rules_for_diff(diff, rules, language, old_path, new_path, "null", "null")?;
    crate::attach_guardrail_violations(diff, violations);
    Ok(())
}

/// live-server#24 for commit reviews: the certified batch declines a Python file with
/// `STYLE_ONLY_NOT_CERTIFIED` after PROVING its trivia-filtered CSTs hash equal. The single-file
/// live diff serves that proof as the routed style-only review; a commit review must do the same
/// per file, or one formatting-only file fails the whole workspace review with "Rust batch did
/// not complete every file". Each such item becomes a complete item carrying the style-only diff,
/// which the per-file assembly then certifies like any other. Any other decline, or a style-only
/// file whose token equivalence cannot be re-proven, stays declined, so the review fails closed.
fn complete_style_only_batch_items(batch: &mut Value, files: &[Value]) {
    let Some(items) = batch.get_mut("diffs").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items.iter_mut() {
        if item.get("status").and_then(Value::as_str) == Some(crate::COMPLETE)
            || item.get("reason").and_then(Value::as_str) != Some(crate::STYLE_ONLY_NOT_CERTIFIED)
        {
            continue;
        }
        let Some(index) = item.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()) else {
            continue;
        };
        let Some(file) = files.get(index) else { continue };
        let text = |key: &str| file.get(key).and_then(Value::as_str).unwrap_or("");
        let (old_source, new_source) = (text("old_source"), text("new_source"));
        let old_filename = text("old_filename");
        let new_filename = Some(text("new_filename")).filter(|name| !name.is_empty()).unwrap_or(old_filename);
        let Ok(mut diff) = python_style_only_live_diff_named(old_source, new_source, old_filename, new_filename) else {
            continue;
        };
        crate::apply_file_lifecycle_to_diff(
            &mut diff,
            crate::infer_file_lifecycle_from_file(file),
            Some((old_source, new_source)),
        );
        *item = json!({
            "index": index,
            "old_filename": old_filename,
            "new_filename": new_filename,
            "language": "python",
            "status": crate::COMPLETE,
            "diff": diff,
        });
    }
}

/// The shared compute tail: resolve the parser, load the guardrail policy, and serve via
/// the native wasm chain (non-Python) or the certified batch (Python). Returns the
/// `{"diff"}` / `{"fallback"}` JSON both public entry points emit.
/// Name the parser plugin of an incomplete review in its repro outline (core #252): the
/// manifest id plus the component's SHA-256 (the manifest records no version), or `builtin`
/// for the native parser compiled into the core. Never a path.
fn annotate_incomplete_plugin(diff: &mut Value, resolved: &crate::parser_registry::ResolvedParser) {
    if diff.get("completeness").and_then(Value::as_str) != Some(crate::completeness::INCOMPLETE) {
        return;
    }
    let version = if resolved.wasm_path.is_empty() {
        Some("builtin".to_owned())
    } else {
        use sha2::Digest;
        std::fs::read(&resolved.wasm_path).ok().map(|bytes| format!("sha256:{}", hex::encode(sha2::Sha256::digest(&bytes))))
    };
    crate::completeness::annotate_plugin(diff, &resolved.plugin_id, version.as_deref());
}

fn diff_resolved_sources(
    repo_path: &str,
    path: &str,
    old_source: &str,
    content: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    let fallback = |reason: &str| Ok(live_fallback_response(reason));

    let config: Value = if config_json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(config_json).map_err(|e| format!("invalid config json: {e}"))?
    };
    let resolved = match crate::parser_registry::resolve_parser_for_sources(path, old_source, content, &config, wasm_dir)? {
        Some(r) => r,
        None => return fallback("no bundled parser accepted this file"),
    };
    // Native guardrails (#100): strictly load the discovered policy's protected rules once.
    // Off-spec/unreadable policies defer (python raises for those on EVERY diff, python files
    // included); a rules-bearing policy is evaluated natively in the wasm chain below.
    let guardrail_rules: Option<Vec<Value>> =
        match load_guardrail_policy_state(repo_path, &config) {
            GuardrailPolicyState::Defer(reason) => return fallback(&reason),
            GuardrailPolicyState::Rules(rules) => Some(rules),
            GuardrailPolicyState::NoRules => None,
        };
    let guardrails_enabled =
        config.get("guardrails_enabled").and_then(Value::as_bool) != Some(false);

    // Non-Python (the manifest resolved a Wasm parser): the certified batch is Python-only, so
    // serve the diff from the native chain (parse -> finalize -> invariances -> assemble),
    // mirroring the differ's routed `_diff_single`. Any uncovered case returns Err -> fallback.
    if !resolved.wasm_path.is_empty() {
        return match crate::native_wasm_single_diff(
            &resolved.language,
            &resolved.wasm_path,
            &old_source,
            content,
            path,
            path,
            &crate::schema_context::config_for_repo(config_json, repo_path)?,
            guardrail_rules.as_deref(),
        ) {
            Ok(mut diff) => {
                annotate_incomplete_plugin(&mut diff, &resolved);
                if let Some(context) = crate::compile_context::discover(path, &resolved.language, std::path::Path::new(repo_path))? {
                    diff["metadata"]["compile_commands"] = context;
                }
                // python apply_guardrails_to_diff's policy-file check: editing intentumdiff.yaml
                // itself is an IMMUTABLE violation.
                if guardrails_enabled
                    && is_guardrail_policy_filename(path)
                    && old_source != content
                {
                    let violation = policy_file_violation(&diff, path, path);
                    crate::attach_guardrail_violations(&mut diff, vec![violation]);
                }
                Ok(certified_live_diff_response(diff, path))
            }
            Err(reason) => fallback(&reason),
        };
    }

    let request = json!({
        "schema_version": 1,
        "mode": "commit_batch",
        "python_parser_backend": "native",
        "config": config,
        "parallel": false,
        "max_workers": Value::Null,
        "files": [{
            "old_source": old_source,
            "new_source": content,
            "old_filename": path,
            "new_filename": path,
            "language": resolved.language,
            "parser_plugin_id": resolved.plugin_id,
            "parser_wasm_path": resolved.wasm_path,
            "file_lifecycle": "",
        }],
    });

    // The batch is authoritative; only a per-file item with status "complete" + a "diff" is a
    // certified result (mirrors try_rust_core_batch_diffs). Anything else -> the Python path.
    match crate::diff_batch_impl(&request.to_string()) {
        Ok(result) => match result.get("diffs").and_then(Value::as_array).and_then(|d| d.first()) {
            Some(item) if item.get("status").and_then(Value::as_str) == Some("complete") => {
                match item.get("diff") {
                    Some(diff) => {
                        let mut diff = diff.clone();
                        annotate_incomplete_plugin(&mut diff, &resolved);
                        Ok(certified_live_diff_response(diff, path))
                    }
                    None => fallback("batch item missing diff"),
                }
            }
            // live-server#24: the batch declines style-only files after PROVING the
            // trivia-filtered CSTs hash equal (operator-aware since core#229). Serve that proof
            // as the same style-only review the routed path returns, with Core's style
            // evidence, instead of turning every comment/format edit into an error.
            Some(item)
                if item.get("reason").and_then(Value::as_str)
                    == Some(crate::STYLE_ONLY_NOT_CERTIFIED) =>
            {
                match python_style_only_live_diff(old_source, content, path) {
                    Ok(diff) => Ok(certified_live_diff_response(diff, path)),
                    Err(reason) => fallback(&reason),
                }
            }
            Some(item) => fallback(
                item.get("reason")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("status").and_then(Value::as_str))
                    .unwrap_or("batch item incomplete"),
            ),
            None => fallback(
                result
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("batch produced no diff"),
            ),
        },
        Err(reason) => fallback(&reason),
    }
}

/// python `LiveServer._process_review_request` COMPUTE (#100, A2.5 Phase A2 + d2-review) — the
/// native commit-review handler. Each changed file resolves via the bundled parser manifest: an
/// all-Python commit runs the certified batch commit (`diff_batch_commit_json_impl`, unchanged);
/// a commit with resolvable non-Python files is served per-file (Python via the certified batch
/// item, other languages via `native_wasm_single_diff`) and assembled into a CommitDiff. Returns
/// `{commit_diff}` on a served result, else `{fallback}` so the Python `CommitDiffer` path runs
/// (unresolvable extension, uncertified Python file, off-spec guardrail policy, finalize
/// declined). Cross-file changes are computed for both branches
/// (`compute_commit_cross_file_changes`, mirroring CommitDiffer); commit guardrail_violations stay
/// empty (they are the union of the per-file violations, which are empty whenever the native path
/// serves — it defers on any in-effect policy). *config_json* = `self._differ._config`. *wasm_dir*
/// = the package wasm dir (see `live_handle_diff_json`).
/// #343: a changed file no parser in the bundle claims (an untracked
/// `.metaforge-workspace.yaml` next to the `.mfl` models a bundle was built for) is still part
/// of the review. It gets the engine's line-level text review, marked `is_fallback: true` with
/// `metadata.fallback_reason = "no_parser"`, so it is visibly non-semantic, and the rest of the
/// commit is reviewed as usual. Binary content gets no changes rather than line noise.
fn unparsed_file_diff(old: &str, new: &str, old_path: &str, new_path: &str) -> Result<Value, String> {
    let binary = old.contains('\0') || new.contains('\0');
    let mut diff = if binary {
        crate::review_text("", "", old_path, new_path)?
    } else {
        crate::review_text(old, new, old_path, new_path)?
    };
    diff["is_fallback"] = json!(true);
    diff["metadata"]["fallback_reason"] = json!(if binary { "no_parser_binary" } else { "no_parser" });
    diff["metadata"]["semantic_equivalence"] = json!("unknown");
    diff["metadata"]["review_status"] = json!("text_only");
    if binary {
        diff["is_style_only"] = json!(false);
        diff["has_semantic_changes"] = json!(old != new);
    }
    Ok(diff)
}

fn normalize_review_fuel(config: &mut Value) -> Result<(bool, u64), String> {
    if !config.is_object() { return Err("review config must be a JSON object".to_owned()); }
    // Use the same alias precedence, defaults and negative-value semantics as
    // execution, so metadata and the effective parser configuration agree.
    let effective = crate::RustCoreConfig::from_json(&config.to_string())?.plugin_fuel;
    let capped = effective == u64::MAX;
    let review_fuel = if capped { 100_000_000 } else { effective };
    config["plugin_fuel"] = json!(review_fuel);
    Ok((capped, review_fuel))
}

pub fn live_handle_review_impl(
    repo_path: &str,
    old_ref: &str,
    new_ref: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    // The FULL changed-sources dispatcher: new_ref "" = HEAD-vs-WORKING-TREE (the extension's
    // default review), ":staged" / ":unpushed" sentinels, else commit-to-commit.
    match crate::git_source::changed_sources_for_review(repo_path, old_ref, new_ref) {
        Ok(rows) => review_changed_sources(&rows, repo_path, old_ref, new_ref, config_json, wasm_dir),
        Err(reason) => Ok(live_fallback_response(&reason)),
    }
}

/// Review files as one change, wherever they came from. *rows* are
/// `[old_content, new_content, old_path, new_path, staging|null, undecoded|null]`, the last of them
/// optional (`unreviewed_files::Undecoded`: the file is not text); *policy_root* is the folder
/// whose guardrail policy and schemas apply; the refs only name the two sides in the result.
pub(crate) fn review_changed_sources(
    rows: &[Value],
    policy_root: &str,
    old_ref: &str,
    new_ref: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    let fallback = |reason: &str| Ok(live_fallback_response(reason));
    let mut config_value: Value = if config_json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(config_json).map_err(|e| format!("invalid config json: {e}"))?
    };
    // The live review contract caps unlimited interactive configuration for Git
    // reviews, while direct diffs retain unlimited execution.
    let (review_fuel_capped, review_plugin_fuel) = normalize_review_fuel(&mut config_value)?;
    let review_config_json = config_value.to_string();
    let config_json = review_config_json.as_str();
    let review_metadata = json!({"review_fuel_capped":review_fuel_capped,"review_plugin_fuel":review_plugin_fuel});
    // Native guardrails (#100): load once for the whole commit; off-spec policies defer (python
    // raises for those on every file); rules are evaluated per non-Python file below.
    let guardrail_rules: Option<Vec<Value>> =
        match load_guardrail_policy_state(policy_root, &config_value) {
            GuardrailPolicyState::Defer(reason) => return fallback(&reason),
            GuardrailPolicyState::Rules(rules) => Some(rules),
            GuardrailPolicyState::NoRules => None,
        };
    let guardrails_enabled =
        config_value.get("guardrails_enabled").and_then(Value::as_bool) != Some(false);

    // Rows are tuples [old_content, new_content, old_path, new_path, staging]. Resolve each file's
    // parser via the manifest; an unresolvable extension -> fall back the WHOLE commit (the Python
    // CommitDiffer handles unknown extensions). Python files resolve to an empty wasm_path (native
    // tree-sitter), other languages to their wasm parser path.
    struct ReviewFile {
        old_content: String,
        new_content: String,
        old_path: String,
        new_path: String,
        staging: String,
        path: String,
        /// `None`: no parser in the bundle claims this file. It is reviewed as text
        /// (`unparsed_file_diff`) instead of declining the whole commit (#343).
        resolved: Option<crate::parser_registry::ResolvedParser>,
        undecoded: Option<crate::unreviewed_files::Undecoded>,
    }
    let text_fallback = crate::RustCoreConfig::from_json(config_json)?.fallback_to_token_diff;
    let mut review_files: Vec<ReviewFile> = Vec::with_capacity(rows.len());
    for row in rows {
        let get = |i: usize| row.get(i).and_then(Value::as_str).unwrap_or("").to_owned();
        let (old_content, new_content, old_path, new_path, staging) =
            (get(0), get(1), get(2), get(3), get(4));
        let path = if !new_path.is_empty() { new_path.clone() } else { old_path.clone() };
        let resolved = crate::parser_registry::resolve_parser_for_sources(&path, &old_content, &new_content, &config_value, wasm_dir)?;
        let undecoded: Option<crate::unreviewed_files::Undecoded> = row.get(5).cloned()
            .map(serde_json::from_value).transpose().map_err(|e| format!("invalid changed source: {e}"))?.flatten();
        if let Some(file) = undecoded.as_ref().filter(|_| !text_fallback) {
            return fallback(&format!("{path}: {}", file.reason));
        }
        review_files.push(ReviewFile {
            old_content,
            new_content,
            old_path,
            new_path,
            staging,
            path,
            resolved,
            undecoded,
        });
    }

    // Commit-batch file objects with the RESOLVED language/plugin/wasm_path. Only parsed files
    // take part: `batch_index[i]` is review file i's position here.
    let mut batch_index: Vec<Option<usize>> = Vec::with_capacity(review_files.len());
    let files: Vec<Value> = review_files
        .iter()
        .filter_map(|f| {
            let resolved = f.resolved.as_ref().filter(|_| f.undecoded.is_none());
            batch_index.push(resolved.map(|_| batch_index.iter().flatten().count()));
            let resolved = resolved?;
            Some(json!({
                "old_source": f.old_content,
                "new_source": f.new_content,
                "old_filename": f.old_path,
                "new_filename": f.new_path,
                "language": resolved.language,
                "parser_plugin_id": resolved.plugin_id,
                "parser_wasm_path": resolved.wasm_path,
                "file_lifecycle": "",
                "staging_status": f.staging,
            }))
        })
        .collect();

    // A file with no parser leaves the certified all-Python path too: its contract is one
    // certified diff per source file.
    let any_non_python = review_files
        .iter()
        .any(|f| f.undecoded.is_some() || f.resolved.as_ref().is_none_or(|r| !r.wasm_path.is_empty()));

    // Cross-file changes (MOVE_TO_MODULE / SPLIT_MODULE / CROSS_FILE_RENAME) — mirror
    // CommitDiffer: build a per-side symbol table from the changed files' trees and diff them. The
    // certified commit payload leaves this empty, so compute + inject it for BOTH branches so the
    // native review matches `CommitDiffer.diff_commit`. A file that cannot be indexed (e.g. fuel
    // exhausted) is excluded and reported (#298): the response metadata then carries
    // `cross_file_index_status: "partial"` plus structured `index_errors`, never a silent
    // "complete". Bundle/table faults still fail the review.
    let mut commit_index = crate::compute_commit_cross_file_changes(&files, config_json, wasm_dir)?;
    for f in &review_files {
        if let (Some(file), Some(resolved)) = (&f.undecoded, &f.resolved) {
            commit_index.index_errors.push(crate::commit_index_error(
                &f.old_path, &f.new_path, &resolved.language, &file.side, "invalid_utf8", &file.reason));
        }
    }
    let mut review_metadata = review_metadata;
    if let (Some(target), Value::Object(fields)) =
        (review_metadata.as_object_mut(), commit_index.completeness())
    {
        target.extend(fields);
    }
    let cross_file_changes = commit_index.changes;
    let mut index_telemetry = commit_index.telemetry;

    let mut reusable_batch: Option<Value> = None;
    if !any_non_python {
        // All-Python: the certified commit path (preserves the A2 parity contract).
        let request = json!({
            "schema_version": 1,
            "mode": "commit_json",
            "old_ref": old_ref,
            "new_ref": new_ref,
            "python_parser_backend": "native",
            "config": config_value,
            "parallel": false,
            "max_workers": Value::Null,
            "files": files,
        });
        // A style-only file is declined by the certified batch (STYLE_ONLY_NOT_CERTIFIED) and
        // the certified commit JSON accepts only python_native_v4kb diffs, so a commit holding
        // one is served by the per-file assembly below instead, reusing this batch. So is a commit
        // with a file that cannot be reviewed.
        let certified = crate::diff_batch_commit_json_with(&request.to_string(), |batch| {
            if batch_has_style_only_decline(batch) || (text_fallback && batch_has_file_fault(batch)) {
                reusable_batch = Some(batch.clone());
            }
        });
        if reusable_batch.is_none() {
            return match certified {
                Ok((control, payload)) => {
                    let status = control.get("status").and_then(Value::as_str).unwrap_or("");
                    let cert = control.get("certification").and_then(Value::as_str).unwrap_or("");
                    if status == "complete" && cert == "python_native_v4kb" {
                        match payload {
                            // The commit payload is plain UTF-8 JSON (Python: `bytes(commit_payload)`).
                            Some(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                                Ok(mut commit_diff) => {
                                    // A "complete" batch control is insufficient if any
                                    // serialized per-file DTO is missing or uncertified.
                                    // Check every source before advertising commit success.
                                    if !commit_diff.get("parse_errors")
                                        .and_then(Value::as_array).is_some_and(Vec::is_empty)
                                    {
                                        return Ok(live_incomplete_file_response(
                                            "commit", "commit parse diagnostics are incomplete",
                                        ));
                                    }
                                    let Some(diffs) = commit_diff.get_mut("file_diffs")
                                        .and_then(Value::as_array_mut) else {
                                        return Ok(live_incomplete_file_response(
                                            "commit", "certified commit missing file_diffs array",
                                        ));
                                    };
                                    if diffs.len() != review_files.len() {
                                        return Ok(live_incomplete_file_response(
                                            "commit", "certified commit dropped or added source files",
                                        ));
                                    }
                                    let mut parse_errors = Vec::new();
                                    for (file, diff) in review_files.iter().zip(diffs.iter_mut()) {
                                        match certify_review_file(diff.clone(), &file.path, &mut parse_errors) {
                                            Ok(certified) => *diff = certified,
                                            Err(reason) => return Ok(live_incomplete_file_response(&file.path, &reason)),
                                        }
                                    }
                                    commit_diff["parse_errors"] = json!(parse_errors);
                                    commit_diff["cross_file_changes"] = cross_file_changes.clone();
                                    if let Some(diffs) = commit_diff["file_diffs"].as_array_mut() {
                                        for diff in diffs {
                                            let key = (diff["old_filename"].as_str().unwrap_or("").to_owned(),
                                                diff["new_filename"].as_str().unwrap_or("").to_owned());
                                            if let Some(calls) = index_telemetry.remove(&key) {
                                                crate::attach_native_parser_telemetry(diff, calls);
                                            }
                                        }
                                    }
                                    Ok(json!({ "commit_diff": commit_diff, "metadata": review_metadata }).to_string())
                                }
                                Err(e) => fallback(&format!("commit payload parse: {e}")),
                            },
                            None => fallback("certified commit missing payload"),
                        }
                    } else {
                        let reason = control
                            .get("reason")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(if status.is_empty() { "commit not certified" } else { status });
                        fallback(reason)
                    }
                }
                Err(reason) => fallback(&reason),
            };
        }
    }

    // Mixed / non-Python commit: per-file dispatch. Run the certified batch to get the Python
    // files' diffs (non-Python items come back as fallbacks); compute the non-Python files via the
    // native chain. Assemble the CommitDiff (per-file diffs; cross-file/guardrails empty, matching
    // the certified commit contract).
    let batch_request = json!({
        "schema_version": 1,
        "mode": "commit_batch",
        "python_parser_backend": "native",
        "config": config_value,
        "parallel": false,
        "max_workers": Value::Null,
        "files": files,
    });
    let mut batch = match reusable_batch {
        Some(batch) => batch,
        None => match crate::diff_batch_impl(&batch_request.to_string()) {
            Ok(b) => b,
            Err(reason) => return fallback(&reason),
        },
    };
    complete_style_only_batch_items(&mut batch, &files);
    let empty_items: Vec<Value> = Vec::new();
    let items = batch
        .get("diffs")
        .and_then(Value::as_array)
        .unwrap_or(&empty_items);

    let mut file_diffs: Vec<Value> = Vec::with_capacity(review_files.len());
    let mut parse_errors: Vec<Value> = Vec::new();
    for (index, f) in review_files.iter().enumerate() {
        if let Some(file) = &f.undecoded {
            let language = f.resolved.as_ref().map_or("generic", |r| r.language.as_str());
            let mut diff = crate::unreviewed_files::undecoded(file, &f.old_path, &f.new_path, language)?;
            if let Err(rule) = attach_treeless_guardrails(
                &mut diff, guardrail_rules.as_deref(), language, &f.old_path, &f.new_path)
            {
                return fallback(&format!("{}: {rule}: {}", f.path, file.reason));
            }
            diff = certify_review_file(diff, &f.path, &mut parse_errors)?;
            if guardrails_enabled && is_guardrail_policy_filename(&f.path) && !file.same {
                let violation = policy_file_violation(&diff, &f.old_path, &f.new_path);
                crate::attach_guardrail_violations(&mut diff, vec![violation]);
            }
            if !f.staging.is_empty() {
                diff["staging_status"] = json!(f.staging);
            }
            file_diffs.push(diff);
            continue;
        }
        let Some(resolved) = f.resolved.as_ref() else {
            let mut diff = match unparsed_file_diff(f.old_content.as_str(), f.new_content.as_str(), &f.old_path, &f.new_path) {
                Ok(d) => d,
                Err(reason) => return fallback(&format!("{}: {reason}", f.path)),
            };
            if !f.staging.is_empty() {
                diff["staging_status"] = json!(f.staging);
            }
            file_diffs.push(diff);
            continue;
        };
        let mut diff = if resolved.wasm_path.is_empty() {
            // Python: reuse the certified batch item (identical to the all-Python path's per-file diff).
            let batch_position = batch_index[index].expect("parsed files have a batch position") as u64;
            let item = items
                .iter()
                .find(|it| it.get("index").and_then(Value::as_u64) == Some(batch_position));
            match item {
                Some(it) if it.get("status").and_then(Value::as_str) == Some("complete") => {
                    match it.get("diff") {
                        Some(d) => d.clone(),
                        None => return fallback("certified batch item missing diff"),
                    }
                }
                item => match item.and_then(|it| it["reason"].as_str())
                    .and_then(crate::unreviewed_files::file_fault).filter(|_| text_fallback)
                {
                    Some(reason) => {
                        let mut diff = crate::unreviewed_files::unreviewed(
                            &f.old_content, &f.new_content, &f.old_path, &f.new_path, &resolved.language, &reason)?;
                        if let Err(rule) = attach_treeless_guardrails(
                            &mut diff, guardrail_rules.as_deref(), &resolved.language, &f.old_path, &f.new_path)
                        {
                            return fallback(&format!("{}: {rule}: {reason}", f.path));
                        }
                        diff
                    }
                    None => return fallback(&format!("python file not certified: {}", f.path)),
                },
            }
        } else {
            match crate::native_wasm_single_diff(
                &resolved.language,
                &resolved.wasm_path,
                &f.old_content,
                &f.new_content,
                &f.old_path,
                &f.new_path,
                &crate::schema_context::config_for_repo(config_json, policy_root)?,
                guardrail_rules.as_deref(),
            ) {
                Ok(d) => d,
                Err(reason) => {
                    // The parser refused this file's syntax, or something else about the file
                    // stopped its review: compare it as text, unless the host turned that off. A
                    // rule that protects the file declines the review.
                    let text = if !text_fallback {
                        None
                    } else if let Some((side, message)) = plugin_error_parts(&reason)
                        .filter(|_| f.old_content.len().max(f.new_content.len()) <= crate::source_fallback::MAX_SOURCE)
                    {
                        let mut diff = crate::source_fallback::plugin_parse_error_diff(
                            &f.old_content, &f.new_content, &f.old_path, &f.new_path, &resolved.language, side, message)?;
                        let lifecycle = crate::infer_file_lifecycle(None, &f.old_content, &f.new_content, None);
                        crate::apply_file_lifecycle_to_diff(&mut diff, lifecycle, Some((&f.old_content, &f.new_content)));
                        Some(diff)
                    } else if let Some(fault) = crate::unreviewed_files::file_fault(&reason) {
                        Some(crate::unreviewed_files::unreviewed(
                            &f.old_content, &f.new_content, &f.old_path, &f.new_path, &resolved.language, &fault)?)
                    } else {
                        None
                    };
                    // Name the file: an anonymous per-file error cost a whole debugging round.
                    let Some(mut diff) = text else { return fallback(&format!("{}: {reason}", f.path)) };
                    if let Err(rule) = attach_treeless_guardrails(
                        &mut diff, guardrail_rules.as_deref(), &resolved.language, &f.old_path, &f.new_path)
                    {
                        return fallback(&format!("{}: {rule}: {reason}", f.path));
                    }
                    diff
                }
            }
        };
        annotate_incomplete_plugin(&mut diff, resolved);
        diff = match certify_review_file(diff, &f.path, &mut parse_errors) {
            Ok(certified) => certified,
            Err(reason) => return Ok(live_incomplete_file_response(&f.path, &reason)),
        };
        // python apply_guardrails_to_diff's policy-file check: an edit to intentumdiff.yaml itself.
        if guardrails_enabled
            && is_guardrail_policy_filename(&f.path)
            && f.old_content != f.new_content
        {
            let violation = policy_file_violation(&diff, &f.old_path, &f.new_path);
            crate::attach_guardrail_violations(&mut diff, vec![violation]);
        }
        // Carry the staging status (working-tree reviews); commit-to-commit rows leave it empty.
        if !f.staging.is_empty() {
            diff["staging_status"] = json!(f.staging);
        }
        if let Some(calls) = index_telemetry.remove(&(f.old_path.clone(), f.new_path.clone())) {
            crate::attach_native_parser_telemetry(&mut diff, calls);
        }
        file_diffs.push(diff);
    }

    // Commit-level guardrails = the union of per-file violations (commit_differ.py:365).
    let commit_guardrails: Vec<Value> = file_diffs
        .iter()
        .flat_map(|d| {
            d.get("guardrail_violations")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    let commit_diff = json!({
        "old_ref": old_ref,
        "new_ref": new_ref,
        "file_diffs": file_diffs,
        "cross_file_changes": cross_file_changes,
        "guardrail_violations": commit_guardrails,
        "parse_errors": parse_errors,
    });
    Ok(json!({ "commit_diff": commit_diff, "metadata": review_metadata }).to_string())
}

// ---------------------------------------------------------------------------
// Operations with one answer
// ---------------------------------------------------------------------------

/// The whole protocol response for every advertised operation a server does not have to run
/// itself (all but `hello`, `diff`, `review` and `cancel`), and `invalid_op` for any other. A
/// server passes on what it does not know, so it cannot advertise an operation it then refuses.
/// Never fails: a bad request is a response.
pub fn live_handle_request_impl(repo_path: &str, default_ref: &str, request_json: &str, seq: i64) -> String {
    let request: Value = match serde_json::from_str(request_json) {
        Ok(Value::Object(fields)) => Value::Object(fields),
        _ => return error_obj(seq, "invalid_json", "request is not a JSON object", "error").to_string(),
    };
    let op = request["op"].as_str().unwrap_or("");
    let result = match op {
        ASSET_OP => return live_handle_asset_diff_impl(repo_path, default_ref, request_json, seq),
        "rename_check" => crate::rename_check::rename_check_impl(request_json).map_err(|e| ("invalid_request", e)),
        "impact" => impact(repo_path, default_ref, &request),
        _ => Err(("invalid_op", format!("unknown op: {}", request["op"]))),
    };
    match result {
        Ok(result) => json!({"op": op, "seq": seq, "ok": true, "result": result, "done": true}),
        Err((code, message)) => error_obj(seq, code, &message, if op.is_empty() { "error" } else { op }),
    }
    .to_string()
}

/// `{"old_ref"?, "new_ref"?, "depth"?}`: what else a Git change affects, as `impact_review` gives it.
fn impact(repo_path: &str, default_ref: &str, request: &Value) -> Result<Value, (&'static str, String)> {
    let text = |key: &str, default: &str| match &request[key] {
        Value::Null => Ok(default.to_owned()),
        Value::String(value) => Ok(value.clone()),
        _ => Err(("invalid_request", format!("{key} must be a string"))),
    };
    let depth = match &request["depth"] {
        Value::Null => 1,
        value => value.as_u64().and_then(|n| usize::try_from(n).ok())
            .ok_or(("invalid_request", "depth must be a whole number".to_owned()))?,
    };
    crate::impact_graph::impact_review_impl(repo_path, &text("old_ref", default_ref)?, &text("new_ref", "")?, depth)
        .map_err(|e| ("impact_error", e))
}

// ---------------------------------------------------------------------------
// Perceptual asset diff (op "asset_diff")
// ---------------------------------------------------------------------------

const ASSET_OP: &str = "asset_diff";
/// Where engine-written artifacts land: inside the repo's cache, never the work tree.
const ASSET_CACHE_DIR: &str = ".intentumdiff-cache";

/// python `LiveServer._asset_diff_request` — the perceptual image op, served for BOTH servers
/// from one implementation.
///
/// The engine has produced overlay/heatmap/mask/diff/contact-sheet artifacts all along and
/// nothing ever asked for them; this is the protocol method that does. Only *marshalling*
/// lives here — paths in, the engine's artifact manifest out.
///
/// Two request shapes, both engine-served:
///
/// * `{"path": …, "ref"?: …, "head"?: …}` — one tracked image against a git ref. This is what a
///   reviewing editor has: a repo-relative path and a base. The *before* bytes are in the object
///   store, and materialising them is git work, so the engine does it.
/// * `{"before_path": …, "after_path": …}` — two files that already exist on disk.
///
/// Paths resolve against the served repo and are refused if they escape it: a protocol method
/// that accepts file paths must not become an arbitrary-file reader, and the output directory
/// must not be able to write outside the cache.
///
/// Never fails: every problem comes back as a protocol error response, because one bad request
/// must not take the connection down with it.
pub fn live_handle_asset_diff_impl(
    repo_path: &str,
    default_ref: &str,
    request_json: &str,
    seq: i64,
) -> String {
    asset_diff_response(repo_path, default_ref, request_json, seq).to_string()
}

fn asset_diff_response(repo_path: &str, default_ref: &str, request_json: &str, seq: i64) -> Value {
    let request: Value = match serde_json::from_str(request_json) {
        Ok(value) => value,
        Err(_) => return error_obj(seq, "invalid_json", "request is not valid JSON", ASSET_OP),
    };
    // `options` absent or null is an empty option set; anything else goes to the engine as-is so
    // a malformed one is reported by the parser that owns the shape, not guessed at here.
    let options_json = match request.get("options") {
        Some(value) if !value.is_null() => value.to_string(),
        _ => "{}".to_owned(),
    };
    let root = resolve_for_containment(std::path::Path::new(repo_path));
    // Belt and braces: an empty root would make every containment test below trivially pass,
    // which is the one failure mode a path guard must never have.
    if root.as_os_str().is_empty() {
        return error_obj(
            seq,
            "invalid_request",
            "no repository is being served",
            ASSET_OP,
        );
    }

    let rel_path = request.get("path").and_then(Value::as_str).unwrap_or("");
    if !rel_path.is_empty() {
        // The path is repo-relative by construction and validated in the core, and is checked
        // here too: containment for this op must not depend on a single implementation
        // continuing to care.
        let normalized = rel_path.replace('\\', "/").trim_start_matches('/').to_owned();
        let candidate = resolve_for_containment(&root.join(&normalized));
        if candidate == root || !candidate.starts_with(&root) {
            return error_obj(
                seq,
                "invalid_request",
                "path escapes the served repository",
                ASSET_OP,
            );
        }
        let out_dir = match prepare_asset_output_dir(repo_path) {
            Ok(dir) => dir,
            Err(message) => return error_obj(seq, "internal", &message, ASSET_OP),
        };
        let request_ref = request.get("ref").and_then(Value::as_str).unwrap_or("");
        let base = match (request_ref.is_empty(), default_ref.is_empty()) {
            (false, _) => request_ref,
            (true, false) => default_ref,
            (true, true) => "HEAD",
        };
        let head = request.get("head").and_then(Value::as_str).unwrap_or("");
        return asset_manifest_response(
            crate::asset_diff::diff_git_asset_path_impl(
                repo_path,
                base,
                head,
                &normalized,
                &out_dir.to_string_lossy(),
                &options_json,
            ),
            seq,
        );
    }

    let before = request
        .get("before_path")
        .and_then(Value::as_str)
        .unwrap_or("");
    let after = request
        .get("after_path")
        .and_then(Value::as_str)
        .unwrap_or("");
    if before.is_empty() || after.is_empty() {
        return error_obj(
            seq,
            "invalid_request",
            "asset_diff needs path, or before_path and after_path",
            ASSET_OP,
        );
    }
    let mut resolved = Vec::with_capacity(2);
    for (label, value) in [("before_path", before), ("after_path", after)] {
        let raw = std::path::Path::new(value);
        let joined = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            root.join(raw)
        };
        let candidate = resolve_for_containment(&joined);
        if !candidate.starts_with(&root) {
            return error_obj(
                seq,
                "invalid_request",
                &format!("{label} escapes the served repository"),
                ASSET_OP,
            );
        }
        resolved.push(candidate);
    }
    let out_dir = match prepare_asset_output_dir(repo_path) {
        Ok(dir) => dir,
        Err(message) => return error_obj(seq, "internal", &message, ASSET_OP),
    };
    asset_manifest_response(
        crate::asset_diff::diff_asset_image_impl(
            &resolved[0].to_string_lossy(),
            &resolved[1].to_string_lossy(),
            &out_dir.to_string_lossy(),
            &options_json,
        ),
        seq,
    )
}

/// The engine's manifest, shaped into a protocol response. `done` is always true: this op has
/// no streaming form, so the client is waiting for exactly one answer.
fn asset_manifest_response(engine_result: Result<String, String>, seq: i64) -> Value {
    let raw = match engine_result {
        Ok(raw) => raw,
        Err(exc) => {
            return error_obj(
                seq,
                "internal",
                &format!("asset diff failed: {exc}"),
                ASSET_OP,
            )
        }
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(result) => json!({
            "op": ASSET_OP,
            "seq": seq,
            "ok": true,
            "done": true,
            "result": result,
        }),
        Err(exc) => error_obj(
            seq,
            "internal",
            &format!("asset diff returned unreadable JSON: {exc}"),
            ASSET_OP,
        ),
    }
}

/// Create `<repo>/.intentumdiff-cache/assets`, and make the cache ignore itself on the way.
fn prepare_asset_output_dir(repo_path: &str) -> Result<std::path::PathBuf, String> {
    let cache_dir = std::path::Path::new(repo_path).join(ASSET_CACHE_DIR);
    let out_dir = cache_dir.join("assets");
    std::fs::create_dir_all(&out_dir)
        .map_err(|exc| format!("create artifact directory {}: {exc}", out_dir.display()))?;
    ensure_cache_is_self_ignoring(&cache_dir);
    Ok(out_dir)
}

/// Write `.gitignore` containing `*` inside our own cache directory.
///
/// A tool that writes generated images into someone's repository and then relies on them
/// remembering to ignore it will show up as untracked noise in their next `git status`, and
/// eventually in a commit. Making the directory ignore ITSELF means a user never has to know it
/// exists — the same trick `.pytest_cache` and Cargo's `target/` use.
///
/// Written once and left alone; a user who deliberately edits it keeps their version. A failure
/// is swallowed on purpose: a read-only checkout must not break diffing.
fn ensure_cache_is_self_ignoring(cache_dir: &std::path::Path) {
    let marker = cache_dir.join(".gitignore");
    if marker.exists() {
        return;
    }
    let _ = std::fs::write(
        &marker,
        "# Created by IntentumDiff. Generated artifacts only - safe to delete.\n*\n",
    );
}

/// Fold `.` and `..` away without touching the filesystem.
fn normalize_lexically(path: &std::path::Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve *path* to the spelling `fs::canonicalize` would give, WITHOUT requiring the leaf to
/// exist.
///
/// Containment has to hold for files that are not there — a deleted image is precisely a case
/// this op must still answer — and `canonicalize` refuses a missing path. Canonicalising the
/// nearest ancestor that does exist and re-attaching the remainder keeps both sides of the
/// comparison in one spelling: on Windows the canonical form carries a `\\?\` prefix an
/// ordinary `C:\…` path does not, and comparing across the two would refuse a legitimate
/// in-repo path for a reason that has nothing to do with containment.
fn resolve_for_containment(path: &std::path::Path) -> std::path::PathBuf {
    // The ordinary case, and the only one that also follows symlinks: a path that exists.
    // Doing this FIRST matters for a relative path — the binary's repo argument defaults to
    // "." — which folds to nothing lexically and would leave containment comparing against an
    // empty root, i.e. not comparing at all.
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let lexical = normalize_lexically(path);
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut probe = lexical.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(probe) {
            let mut out = real;
            for part in suffix.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (probe.file_name(), probe.parent()) {
            (Some(name), Some(parent)) => {
                suffix.push(name.to_os_string());
                probe = parent;
            }
            _ => return lexical,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn review_fuel_normalization_matches_execution_aliases_and_negative_values() {
        for mut config in [json!([]), json!(true), json!("x"), json!(null), json!(7)] {
            assert_eq!(normalize_review_fuel(&mut config).unwrap_err(), "review config must be a JSON object");
        }
        for (mut config, capped, expected) in [
            (json!({"plugin_fuel":-1}), true, 100_000_000),
            (json!({"pluginFuel":-1}), true, 100_000_000),
            (json!({"pluginFuel":-2}), true, 100_000_000),
            (json!({"plugin_fuel":-20}), true, 100_000_000),
            (json!({"plugin_fuel":123,"pluginFuel":-1}), false, 123),
            (json!({"plugin_fuel":-1,"pluginFuel":123}), true, 100_000_000),
            (json!({"pluginFuel":200_000_000}), false, 200_000_000),
            (json!({}), false, 10_000_000),
        ] {
            assert_eq!(normalize_review_fuel(&mut config).unwrap(), (capped, expected));
            assert_eq!(crate::RustCoreConfig::from_json(&config.to_string()).unwrap().plugin_fuel, expected);
        }
    }

    use super::*;

    fn parse(req: &str) -> Value {
        serde_json::from_str(&live_parse_diff_request_json(req, "HEAD").unwrap()).unwrap()
    }

    #[test]
    fn parse_valid_request() {
        let v = parse(r#"{"path":"src/a.py","content":"x=1","seq":7}"#);
        let p = &v["parsed"];
        assert_eq!(p["seq"], 7);
        assert_eq!(p["path"], "src/a.py");
        assert_eq!(p["ref"], "HEAD"); // default applied
        assert!(p["stream"].is_null());
    }

    #[test]
    fn parse_rejects_bad_fields() {
        // invalid seq (non-numeric string) -> op "error"
        let v = parse(r#"{"path":"a.py","content":"x","seq":"nope"}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_seq");
        assert_eq!(v["error"]["op"], "error");
        // non-string content
        let v = parse(r#"{"path":"a.py","content":12345,"seq":1}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_content");
        assert_eq!(v["error"]["op"], "diff");
        // non-list deltas
        let v = parse(r#"{"path":"a.py","content":"x","seq":1,"deltas":{"bad":true}}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_deltas");
        // null seq -> invalid_seq
        let v = parse(r#"{"path":"a.py","content":"x","seq":null}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_seq");
        // missing/empty path
        let v = parse(r#"{"content":"x","seq":1}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_path");
    }

    #[test]
    fn path_guard_rejects_traversal_and_drive() {
        assert!(normalise_path("a/b/c.py").is_ok());
        assert_eq!(normalise_path("a\\b.py").unwrap(), "a/b.py");
        assert!(normalise_path("/etc/passwd").is_err());
        assert!(normalise_path("a/../../secret").is_err());
        assert!(normalise_path("C:/Windows").is_err());
    }

    fn parse_review(req: &str) -> Value {
        serde_json::from_str(&live_parse_review_request_json(req, "HEAD", 3).unwrap()).unwrap()
    }

    #[test]
    fn review_ref_defaults_and_validation() {
        // absent old_ref -> default; absent new_ref -> ""; stream truthy of False -> false
        let v = parse_review(r#"{}"#);
        assert_eq!(v["parsed"]["old_ref"], "HEAD");
        assert_eq!(v["parsed"]["new_ref"], "");
        assert_eq!(v["parsed"]["stream"], false);
        // explicit refs + stream true
        let v = parse_review(r#"{"old_ref":"abc","new_ref":"def","stream":true}"#);
        assert_eq!(v["parsed"]["old_ref"], "abc");
        assert_eq!(v["parsed"]["new_ref"], "def");
        assert_eq!(v["parsed"]["stream"], true);
        // empty old_ref -> default; null new_ref -> ""
        let v = parse_review(r#"{"old_ref":"","new_ref":null}"#);
        assert_eq!(v["parsed"]["old_ref"], "HEAD");
        assert_eq!(v["parsed"]["new_ref"], "");
        // non-string refs -> invalid_ref (op review, carries the caller seq)
        let v = parse_review(r#"{"old_ref":5}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_ref");
        assert_eq!(v["error"]["op"], "review");
        assert_eq!(v["error"]["seq"], 3);
        let v = parse_review(r#"{"new_ref":[1,2]}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_ref");
    }

    #[test]
    fn seq_coercion() {
        // float truncates toward zero (Python int(4.9)==4)
        let v = parse(r#"{"path":"a.py","content":"x","seq":4.9}"#);
        assert_eq!(v["parsed"]["seq"], 4);
        // numeric string parses
        let v = parse(r#"{"path":"a.py","content":"x","seq":"42"}"#);
        assert_eq!(v["parsed"]["seq"], 42);
        // absent -> 0
        let v = parse(r#"{"path":"a.py","content":"x"}"#);
        assert_eq!(v["parsed"]["seq"], 0);
    }

    // #258: an accepted seq is exactly the client's value; out-of-range values are rejected
    // instead of being clamped onto i64::MIN/MAX, where distinct requests would collide.
    #[test]
    fn seq_out_of_range_is_rejected_not_saturated() {
        let seq = |raw: &str| parse(&format!(r#"{{"path":"a.py","content":"x","seq":{raw}}}"#));
        for (raw, expected) in [
            ("9223372036854775807", i64::MAX),
            ("9223372036854775806", i64::MAX - 1),
            ("-9223372036854775808", i64::MIN),
            ("-9223372036854775807", i64::MIN + 1),
            ("9007199254740992.5", 9_007_199_254_740_992),
            ("\"9223372036854775807\"", i64::MAX),
            ("-0.5", 0),
        ] {
            assert_eq!(seq(raw)["parsed"]["seq"], expected, "{raw}");
        }
        for raw in [
            "9223372036854775808",
            "18446744073709551615",
            "1000000000000000000000000000000",
            "-9223372036854775809",
            "9.223372036854775808e18",
            "-9.223372036854775808e18",
            "9007199254740994.0",
            "1e300",
            "-1e300",
            "\"9223372036854775808\"",
            "\"-9223372036854775809\"",
        ] {
            assert_eq!(seq(raw)["error"]["error"]["code"], "invalid_seq", "{raw}");
        }
        let distinct = |raw: &str| {
            serde_json::from_str::<Value>(&live_request_seq_impl(&format!(r#"{{"seq":{raw}}}"#)).unwrap())
                .unwrap()
        };
        assert_eq!(distinct("9223372036854775807")["seq"], i64::MAX);
        assert!(distinct("9223372036854775808").get("error").is_some());
    }

    // #257: omitted content is not an empty replacement buffer.
    #[test]
    fn delta_only_and_missing_content_are_explicit_errors() {
        let v = parse(
            r#"{"op":"diff","seq":33,"path":"a.py","deltas":[{"range":{"start":{"line":0,"character":4},"end":{"line":0,"character":5}},"text":"3"}]}"#,
        );
        assert_eq!(v["error"]["error"]["code"], "unsupported_feature");
        assert_eq!(v["error"]["seq"], 33);
        assert_eq!(v["error"]["op"], "diff");
        let v = parse(r#"{"op":"diff","seq":34,"path":"a.py"}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_content");
        let v = parse(r#"{"op":"diff","seq":35,"path":"a.py","deltas":[]}"#);
        assert_eq!(v["error"]["error"]["code"], "invalid_content");
        // An explicit empty buffer is still a valid full-buffer deletion.
        let v = parse(r#"{"op":"diff","seq":36,"path":"a.py","content":""}"#);
        assert_eq!(v["parsed"]["content"], "");
        // Full content with deltas still parses: deltas remain incremental-parse hints.
        let v = parse(
            r#"{"op":"diff","seq":37,"path":"a.py","content":"x = 3\n","deltas":[{"range":{"start":{"line":0,"character":4},"end":{"line":0,"character":5}},"text":"3"}]}"#,
        );
        assert_eq!(v["parsed"]["content"], "x = 3\n");
        assert_eq!(v["parsed"]["deltas"].as_array().unwrap().len(), 1);
    }

    // ── asset_diff (intentumdiff-vscode#25) ────────────────────────────────────────────────
    // The engine's own pins are `single_git_asset_path_*` in asset_diff.rs; these pin the
    // PROTOCOL layer above them — the piece the native live-server was missing entirely, where
    // an unknown op made the review panel report "Perceptual comparison unavailable".

    fn asset_temp_dir(name: &str) -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("intentumdiff-live-asset-{name}-{nonce}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn asset_git(repo: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .status();
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => panic!("git {} failed with {status}", args.join(" ")),
            Err(_) => {}
        }
    }

    fn have_git() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok()
    }

    /// A deterministic image; `shift` moves a block so two calls differ perceptibly.
    fn write_asset_png(path: &std::path::Path, shift: u8) {
        let mut image = image::RgbaImage::new(32, 32);
        for y in 0..32u32 {
            for x in 0..32u32 {
                let base: u8 = if (x / 4 + y / 4) % 2 == 0 { 30 } else { 200 };
                let lit = (8..22).contains(&y) && (6..20).contains(&x);
                let value = if lit { base.max(120).saturating_add(shift) } else { base };
                image.put_pixel(x, y, image::Rgba([value, 60, 140, 255]));
            }
        }
        image.save(path).expect("save test png");
    }

    /// A repo whose committed image differs from its working-tree copy.
    fn asset_repo(name: &str) -> std::path::PathBuf {
        let repo = asset_temp_dir(name);
        asset_git(&repo, &["init"]);
        asset_git(&repo, &["config", "user.email", "intentumdiff@example.test"]);
        asset_git(&repo, &["config", "user.name", "IntentumDiff Test"]);
        std::fs::create_dir_all(repo.join("assets")).expect("assets dir");
        write_asset_png(&repo.join("assets").join("card.png"), 0);
        asset_git(&repo, &["add", "."]);
        asset_git(&repo, &["commit", "-m", "base"]);
        write_asset_png(&repo.join("assets").join("card.png"), 90);
        repo
    }

    fn asset_diff(repo: &std::path::Path, default_ref: &str, request: Value) -> Value {
        serde_json::from_str(&live_handle_asset_diff_impl(
            &repo.to_string_lossy(),
            default_ref,
            &request.to_string(),
            7,
        ))
        .expect("the handler always answers with JSON")
    }

    /// The whole point of the op: a repo-relative path and a ref go in, and the ENGINE's artifact
    /// manifest comes back — not a summary assembled on the protocol side of the boundary.
    #[test]
    fn asset_diff_returns_the_engines_manifest() {
        if !have_git() {
            return;
        }
        let repo = asset_repo("manifest");
        let response = asset_diff(&repo, "HEAD", json!({ "path": "assets/card.png" }));

        assert_eq!(response["op"], "asset_diff");
        assert_eq!(response["seq"], 7);
        assert_eq!(response["ok"], true);
        assert_eq!(response["done"], true);
        let result = &response["result"];
        assert_eq!(result["status"], "compared");
        assert_eq!(result["file_path"], "assets/card.png");
        for layer in [
            "before",
            "after",
            "diff",
            "heatmap",
            "mask",
            "overlay",
            "contact_sheet",
        ] {
            let path = result["artifacts"][layer]
                .as_str()
                .unwrap_or_else(|| panic!("artifact {layer} missing from the manifest"));
            assert!(
                std::path::Path::new(path).is_file(),
                "artifact {layer} was announced at {path} but not written"
            );
        }
        assert!(result["changed_pixel_percentage"].as_f64().unwrap_or(0.0) > 0.0);
    }

    /// Artifacts land in the cache, and the cache ignores ITSELF — a tool that writes generated
    /// images into someone's repository must not leave them staring at untracked noise.
    #[test]
    fn asset_diff_artifacts_land_in_a_self_ignoring_cache() {
        if !have_git() {
            return;
        }
        let repo = asset_repo("cache");
        let response = asset_diff(&repo, "HEAD", json!({ "path": "assets/card.png" }));

        let cache = repo.join(ASSET_CACHE_DIR);
        let artifact = std::path::Path::new(
            response["result"]["artifacts"]["heatmap"]
                .as_str()
                .expect("heatmap artifact"),
        )
        .to_path_buf();
        assert!(
            artifact.starts_with(&cache),
            "artifacts must not land in the work tree: {}",
            artifact.display()
        );
        let ignore = std::fs::read_to_string(cache.join(".gitignore")).expect("cache .gitignore");
        assert!(ignore.contains('*'), "cache must ignore itself: {ignore}");

        // Written once and left alone: a user who edits it keeps their version.
        std::fs::write(cache.join(".gitignore"), "mine\n").expect("rewrite");
        asset_diff(&repo, "HEAD", json!({ "path": "assets/card.png" }));
        assert_eq!(
            std::fs::read_to_string(cache.join(".gitignore")).expect("cache .gitignore"),
            "mine\n"
        );
    }

    /// A protocol method that takes file paths must not become an arbitrary-file reader.
    #[test]
    fn asset_diff_refuses_paths_that_escape_the_served_repo() {
        let repo = asset_temp_dir("escape");
        std::fs::create_dir_all(repo.join("assets")).expect("assets dir");
        // A leading slash is stripped, not treated as an absolute path — "/etc/passwd" addresses
        // `<repo>/etc/passwd`, which is contained. What must never resolve is a path that CLIMBS.
        for path in ["../outside.png", "..\\outside.png", "assets/../../outside.png"] {
            let response = asset_diff(&repo, "HEAD", json!({ "path": path }));
            assert_eq!(response["ok"], false, "{path} should be refused");
            assert_eq!(response["error"]["code"], "invalid_request", "{path}");
            assert_eq!(response["op"], "asset_diff", "{path}");
        }

        let pair = asset_diff(
            &repo,
            "HEAD",
            json!({ "before_path": "../a.png", "after_path": "assets/b.png" }),
        );
        assert_eq!(pair["ok"], false);
        assert!(pair["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("before_path"));

        // An unusable root must refuse, not degrade to a containment test that compares against
        // nothing and therefore lets everything through.
        let rootless: Value = serde_json::from_str(&live_handle_asset_diff_impl(
            "",
            "HEAD",
            &json!({ "path": "../../outside.png" }).to_string(),
            1,
        ))
        .expect("json answer");
        assert_eq!(rootless["ok"], false);
        assert_eq!(rootless["error"]["code"], "invalid_request");
    }

    /// A request naming neither shape is a client mistake, and says so instead of erroring
    /// somewhere deeper with a message about a path nobody sent.
    #[test]
    fn asset_diff_without_a_path_or_pair_is_refused() {
        let repo = asset_temp_dir("empty-request");
        let response = asset_diff(&repo, "HEAD", json!({ "seq": 7 }));
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "invalid_request");
        assert!(response["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("before_path"));
    }

    /// A request without a `ref` uses the ref the server was started with. Pinned through an
    /// unresolvable default, because a silently-wrong base produces a plausible comparison.
    #[test]
    fn asset_diff_falls_back_to_the_servers_default_ref() {
        if !have_git() {
            return;
        }
        let repo = asset_repo("default-ref");
        let response = asset_diff(&repo, "no-such-ref", json!({ "path": "assets/card.png" }));

        assert_eq!(response["ok"], false);
        let message = response["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("git rev not found"),
            "an unresolvable ref must surface as one: {message}"
        );

        // An explicit ref still wins over the server default.
        let explicit = asset_diff(
            &repo,
            "no-such-ref",
            json!({ "path": "assets/card.png", "ref": "HEAD" }),
        );
        assert_eq!(explicit["ok"], true, "{explicit}");
    }

    /// The second request shape: two files already on disk, no git involved.
    #[test]
    fn asset_diff_compares_an_explicit_before_after_pair() {
        let repo = asset_temp_dir("pair");
        std::fs::create_dir_all(repo.join("assets")).expect("assets dir");
        write_asset_png(&repo.join("assets").join("before.png"), 0);
        write_asset_png(&repo.join("assets").join("after.png"), 90);

        let response = asset_diff(
            &repo,
            "HEAD",
            json!({ "before_path": "assets/before.png", "after_path": "assets/after.png" }),
        );

        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["result"]["status"], "compared");
        assert!(response["result"]["artifacts"]["overlay"].is_string());
    }

    /// An engine failure is a protocol error, not a dropped connection or a panic.
    #[test]
    fn asset_diff_reports_engine_failures_as_errors() {
        let repo = asset_temp_dir("engine-error");
        let response = asset_diff(&repo, "HEAD", json!({ "path": "assets/notes.txt" }));
        assert_eq!(response["ok"], false);
        assert!(response["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("asset diff failed"));

        let malformed = serde_json::from_str::<Value>(&live_handle_asset_diff_impl(
            &repo.to_string_lossy(),
            "HEAD",
            "{not json",
            3,
        ))
        .expect("even a malformed request gets a JSON answer");
        assert_eq!(malformed["error"]["code"], "invalid_json");
        assert_eq!(malformed["seq"], 3);
    }

    /// Containment must hold for a file that is not there: a DELETED image is exactly the case
    /// the op still has to answer, so the check cannot depend on the leaf existing.
    #[test]
    fn asset_diff_still_answers_for_a_deleted_image() {
        if !have_git() {
            return;
        }
        let repo = asset_repo("deleted");
        std::fs::remove_file(repo.join("assets").join("card.png")).expect("delete image");

        let response = asset_diff(&repo, "HEAD", json!({ "path": "assets/card.png" }));

        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["result"]["status"], "skipped");
        assert_eq!(response["result"]["change_type"], "D");
    }

    /// Advertised capability and served op have to agree, or a client that trusts the ready
    /// line asks for something that comes back as `invalid_op`.
    #[test]
    fn capabilities_advertise_the_single_answer_ops() {
        let capabilities: Value =
            serde_json::from_str(&live_capabilities_impl()).expect("capabilities json");
        let operations = capabilities["operations"]
            .as_array()
            .expect("operations list");
        for name in ["asset_diff", "rename_check", "impact"] {
            assert!(operations.iter().any(|op| op == name), "{name} must be advertised: {operations:?}");
        }
        for op in operations.iter().filter(|op| !["hello", "diff", "review", "cancel"].iter().any(|own| *op == own)) {
            let response = live_handle_request_impl("/no/such/repo", "HEAD", &json!({"op": op}).to_string(), 3);
            let response: Value = serde_json::from_str(&response).unwrap();
            assert_eq!((&response["op"], &response["seq"]), (op, &json!(3)));
            assert_ne!(response["error"]["code"], "invalid_op", "{op} is advertised but not served");
        }
    }

    #[test]
    fn requests_with_one_answer_are_answered() {
        let ask = |repo: &str, request: Value| -> Value {
            serde_json::from_str(&live_handle_request_impl(repo, "HEAD", &request.to_string(), 7)).unwrap()
        };
        assert_eq!(ask("", json!({"op": "nonsense"}))["error"]["code"], "invalid_op");
        assert_eq!(ask("", json!({}))["error"]["code"], "invalid_op");
        assert_eq!(ask("", json!([1]))["error"]["code"], "invalid_json");
        assert_eq!(ask("", json!({"op": "impact", "depth": "far"}))["error"]["code"], "invalid_request");
        assert_eq!(ask("", json!({"op": "impact", "old_ref": 1}))["error"]["code"], "invalid_request");
        if !have_git() {
            return;
        }
        let repo = asset_repo("one-answer");
        let path = repo.to_str().unwrap();
        // With no refs given: the working tree against the served ref.
        let response = ask(path, json!({"op": "impact"}));
        assert_eq!((&response["ok"], &response["seq"], &response["done"]), (&json!(true), &json!(7), &json!(true)), "{response}");
        assert_eq!(response["result"]["kind"], "impact_graph");
        assert_eq!(ask(path, json!({"op": "impact", "old_ref": "nowhere"}))["error"]["code"], "impact_error");
    }

    #[test]
    fn native_diff_falls_back_without_manifest() {
        if !have_git() {
            return;
        }
        // A missing repository is an I/O failure, not a reason to manufacture
        // a fallback result. The strict Git baseline gate must run first.
        let missing_repo = live_handle_diff_json(
            "/nonexistent", "src/app.ts", "HEAD", "x = 1", "{}", "",
        );
        assert!(missing_repo.is_err(), "a missing Git repository must fail closed");

        // Missing parser assets are a legitimate *post-baseline* fallback.
        // Exercise that path in a real committed repo to keep the two states distinct.
        let repo = asset_repo("fallback-no-manifest");
        let v: Value = serde_json::from_str(
            &live_handle_diff_json(
                &repo.to_string_lossy(),
                "src/app.ts",
                "HEAD",
                "x = 1",
                "{}",
                "",
            )
            .expect("valid Git source permits parser resolution"),
        )
        .expect("fallback response is JSON");
        assert!(v.get("fallback").is_some(), "no manifest must fall back: {v}");
        assert!(v.get("diff").is_none());
    }
}

// Pyo3-free `#[cfg(test)]` stand-ins for the retired live-server `#[pyfunction]` wrappers (#B.6):
// the protocol test module drives these call shapes; production reaches the same `*_impl` functions
// via the native live-server binary and the C ABI's `live_*` handlers.
#[cfg(test)]
pub(crate) fn live_parse_diff_request_json(
    request_json: &str,
    default_ref: &str,
) -> Result<String, String> {
    live_parse_diff_request_impl(request_json, default_ref)
}

#[cfg(test)]
pub(crate) fn live_parse_review_request_json(
    request_json: &str,
    default_ref: &str,
    seq: i64,
) -> Result<String, String> {
    live_parse_review_request_impl(request_json, default_ref, seq)
}

#[cfg(test)]
pub(crate) fn live_handle_diff_json(
    repo_path: &str,
    path: &str,
    git_ref: &str,
    content: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    live_handle_diff_impl(repo_path, path, git_ref, content, config_json, wasm_dir)
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "live_review_completeness_source_tests.rs"]
mod live_review_completeness_source_tests;
#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "live_review_style_only_commit_tests.rs"]
mod live_review_style_only_commit_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "unparsed_file_review_tests.rs"]
mod unparsed_file_review_tests;

#[cfg(test)]
mod style_only_python_live_tests {
    //! live-server#24: a proven style-only Python edit is served as style-only, not declined;
    //! an operator change (core#229) is still a semantic change on the same route.
    use super::*;

    fn live(old: &str, new: &str) -> Value {
        let repo = tempfile::tempdir().expect("temporary repo");
        let staged = std::path::PathBuf::from(
            std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
                .expect("set INTENTUMDIFF_TEST_WASM_DIR to the verified parser components")
        );
        // CI stages verified parser bytes, not a product runtime catalog.
        // Prove discovery against the REAL staged guest by supplying only a
        // local manifest; no synthetic guest, no replacement semantics.
        let dir = tempfile::tempdir().expect("temporary verified parser catalog");
        std::fs::copy(staged.join("python_parser.wasm"), dir.path().join("python_parser.wasm"))
            .expect("verified staged Python parser component");
        std::fs::write(dir.path().join("parser_manifest.json"), serde_json::json!({
            "parsers": {"python": {
                "plugin_id": "python",
                "wasm": "python_parser.wasm",
                "extensions": [".py", ".pyi"]
            }},
            "extension_index": {".py": "python", ".pyi": "python"}
        }).to_string()).expect("test parser catalog");
        let out = live_diff_contents_impl(
            repo.path().to_str().unwrap(), "a.py", old, new, "{}",
            dir.path().to_str().unwrap(),
        )
        .expect("live diff");
        serde_json::from_str(&out).unwrap()
    }

    #[test]
    #[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm (set INTENTUMDIFF_TEST_WASM_DIR or enable tier-c-wasm)")]
    fn python_comment_and_whitespace_edits_are_served_as_style_only() {
        let base = "def f(a, b):\n    return a + b\n";
        for new in ["def f(a, b):\n    # sum\n    return a + b\n", "def f(a, b):\n    return a  +  b\n"] {
            let r = live(base, new);
            let diff = r.get("diff").unwrap_or_else(|| panic!("style-only edit was declined: {r}"));
            assert_eq!(diff["is_style_only"], true, "{r}");
            assert_eq!(diff["has_semantic_changes"], false, "{r}");
            assert!(diff["changes"].as_array().unwrap().is_empty(), "{r}");
            assert!(
                diff["change_groups"].as_array().unwrap().iter().any(|g| g["kind"] == "IGNORED_STYLE"),
                "style-only result must carry IGNORED_STYLE evidence: {r}"
            );
        }
    }

    #[test]
    fn python_trivia_proof_preserves_anonymous_semantic_tokens() {
        let base = "async def f(xs):\n    async for x in xs:\n        print(x)\n";
        let bare = "async def f(xs):\n    for x in xs:\n        print(x)\n";
        let awith = "async def f(cm):\n    async with cm:\n        pass\n";
        let with_ = "async def f(cm):\n    with cm:\n        pass\n";
        let style = "async def f(xs):\n    # iteration\n    async for x in xs:\n        print( x )\n";
        assert_eq!(python_significant_tokens(base).unwrap(), python_significant_tokens(style).unwrap());
        assert_ne!(python_significant_tokens(base).unwrap(), python_significant_tokens(bare).unwrap());
        assert_ne!(python_significant_tokens(awith).unwrap(), python_significant_tokens(with_).unwrap());
        assert_ne!(
            python_significant_tokens("def f(a,b):\n return a + b\n").unwrap(),
            python_significant_tokens("def f(a,b):\n return a - b\n").unwrap()
        );
    }

    /// core#401: the text beside an escape was in no token and no hash.
    #[test]
    fn python_text_beside_an_escape_is_a_token() {
        for (old, new) in [
            ("x = 'a\\nb'\n", "x = 'a\\nc'\n"),
            ("x = b'{}\\n'\n", "x = b'{}\\nx'\n"),
            ("x = f'a\\nz{q}b'\n", "x = f'a\\ny{q}b'\n"),
            ("x = f'a{{b}}'\n", "x = f'c{{b}}'\n"),
        ] {
            assert_ne!(python_significant_tokens(old).unwrap(), python_significant_tokens(new).unwrap(), "{old}{new}");
        }
    }

    #[test]
    #[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
    fn python_text_beside_an_escape_is_reported() {
        for (old, new) in [
            ("x = 'a\\nb'\n", "x = 'a\\nc'\n"),
            ("print(b'{}\\n', 1)\n", "print(b'{}\\nx', 1)\n"),
            ("x = f'a\\nz{q}b'\n", "x = f'a\\ny{q}b'\n"),
            ("def f():\n    '''a\\nb'''\n", "def f():\n    '''a\\nc'''\n"),
        ] {
            let r = live(old, new);
            let changes = r["diff"]["changes"].as_array().unwrap_or_else(|| panic!("declined: {r}"));
            assert_eq!(changes.len(), 1, "{r}");
            assert!(changes[0]["description"].as_str().unwrap().starts_with("Change "), "{r}");
        }
        let r = live("x = 'a\\nb'  # one\n", "x = 'a\\nb'  # two\n");
        assert_eq!(r["diff"]["is_style_only"], true, "{r}");
    }

    #[test]
    #[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm")]
    fn python_async_iteration_change_is_not_served_as_style_only() {
        let old = "async def f(xs):\n    async for x in xs:\n        print(x)\n";
        let new = "async def f(xs):\n    for x in xs:\n        print(x)\n";
        let r = live(old, new);
        assert_ne!(r.get("diff").and_then(|d| d.get("is_style_only")), Some(&json!(true)),
            "async iteration change must never be certified as style-only: {r}");
    }

    #[test]
    #[cfg_attr(not(feature = "tier-c-wasm"), ignore = "needs staged parser wasm (set INTENTUMDIFF_TEST_WASM_DIR or enable tier-c-wasm)")]
    fn python_operator_change_is_not_served_as_style_only() {
        let r = live("def f(a, b):\n    return a + b\n", "def f(a, b):\n    return a - b\n");
        let diff = r.get("diff").unwrap_or_else(|| panic!("operator change declined: {r}"));
        assert_eq!(diff["is_style_only"], false, "{r}");
        assert_eq!(diff["has_semantic_changes"], true, "{r}");
    }
}
