//! The stable C ABI (`intentumdiff_call`) — Phase B, the split-readiness gate.
//!
//! A single `extern "C"` dispatch entrypoint that lets ANY language binding (Python via
//! ctypes/cffi, Go via cgo, Node via N-API, …) drive the pure-Rust engine WITHOUT libpython or
//! pyo3 — the north star's "thin bindings do zero functional work" made concrete. This is now the
//! sole language boundary: the crate ships only as the `cdylib`, and the pyo3 `#[pymodule]` skin
//! was retired once the ctypes binding reached parity over this ABI (#B.6).
//!
//! Contract (JSON in, JSON out — the wire is UTF-8 C strings):
//! - `intentumdiff_call(name, args_json)`: *name* is the function; *args_json* is a JSON array of
//!   positional arguments (or empty/`"[]"` for none). Returns a heap-allocated JSON envelope
//!   `{"ok": true, "result": <value>}` or `{"ok": false, "error": "<message>"}`, which the caller
//!   MUST free with [`intentumdiff_free`]. A NULL return means only an allocation/encoding failure.
//! - The boundary catches panics (unwinding across `extern "C"` is UB) and reports them as errors.
//!
//! Every handler delegates to the crate's plain-Rust `*_impl` functions — the same code the
//! retired pyo3 `#[pyfunction]`s wrapped — so the engine compute has a single implementation.

use std::ffi::{c_char, CStr, CString};

use serde_json::{json, Value};

// ── FFI boundary ────────────────────────────────────────────────────────────────────────

/// Dispatch a named engine call. See the module docs for the contract. `name`/`args_json` are
/// borrowed for the duration of the call; the returned pointer is owned by the caller.
///
/// # Safety
/// `name` and `args_json` must be valid, NUL-terminated UTF-8 C strings (or NULL, which is
/// reported as an error). The returned pointer must be freed with [`intentumdiff_free`] and not
/// used afterwards.
#[no_mangle]
pub unsafe extern "C" fn intentumdiff_call(
    name: *const c_char,
    args_json: *const c_char,
) -> *mut c_char {
    let payload = std::panic::catch_unwind(|| dispatch_raw(name, args_json))
        .unwrap_or_else(|_| error_envelope("internal panic in engine call", "internal"));
    match CString::new(payload) {
        Ok(cstring) => cstring.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Free a string returned by [`intentumdiff_call`].
///
/// # Safety
/// `ptr` must be a pointer previously returned by [`intentumdiff_call`] and not already freed.
#[no_mangle]
pub unsafe extern "C" fn intentumdiff_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

unsafe fn dispatch_raw(name: *const c_char, args_json: *const c_char) -> String {
    let name = match cstr(name) {
        Ok(s) => s,
        Err(e) => return error_envelope(&e, "bad_request"),
    };
    let args_raw = match cstr(args_json) {
        Ok(s) => s,
        Err(e) => return error_envelope(&e, "bad_request"),
    };
    let trimmed = args_raw.trim();
    let args: Vec<Value> = if trimmed.is_empty() {
        Vec::new()
    } else {
        match serde_json::from_str(trimmed) {
            Ok(a) => a,
            Err(e) => {
                return error_envelope(&format!("args_json must be a JSON array: {e}"), "bad_request")
            }
        }
    };
    dispatch(name, &args)
}

unsafe fn cstr<'a>(ptr: *const c_char) -> Result<&'a str, String> {
    if ptr.is_null() {
        return Err("null C string argument".to_owned());
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map_err(|_| "C string argument is not valid UTF-8".to_owned())
}

// ── Envelope + argument helpers (pure, testable) ─────────────────────────────────────────

fn success_envelope(output: &str) -> String {
    // Embed the handler's output as structured JSON when it parses (the common case — impls
    // return JSON strings), else as a plain string.
    let result: Value = serde_json::from_str(output).unwrap_or_else(|_| Value::String(output.to_owned()));
    json!({"ok": true, "result": result}).to_string()
}

/// The classified failure kinds the envelope reports in `error_type`. The ctypes binding maps
/// `not_found` → `FileNotFoundError`, `internal` → a host/`RuntimeError`, and everything else
/// (`value_error`, `bad_request`) → `ValueError`, matching the pyo3 wrappers' exception types.
fn error_envelope(message: &str, kind: &str) -> String {
    json!({"ok": false, "error": message, "error_type": kind}).to_string()
}

fn arg_str<'a>(args: &'a [Value], index: usize, field: &str) -> Result<&'a str, String> {
    match args.get(index) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err(format!("argument {index} ({field}) must be a string")),
        None => Err(format!("missing argument {index} ({field})")),
    }
}

/// An optional string arg: `None` when the slot is missing or JSON `null`; an error only when
/// present-but-not-a-string. Used for the `Option<&str>` pyfunction signatures.
fn arg_opt_str<'a>(args: &'a [Value], index: usize, field: &str) -> Result<Option<&'a str>, String> {
    match args.get(index) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("argument {index} ({field}) must be a string or null")),
    }
}

/// Shared shape for the many `*_json` handlers that parse a single `request_json` arg into a
/// `Value`, run an ungated `fn(&Value) -> Result<Value, String>` engine helper, and stringify —
/// the exact body of the pyo3 wrappers, so the ABI and the extension stay in lockstep.
fn value_request(
    args: &[Value],
    f: impl Fn(&Value) -> Result<Value, String>,
) -> Result<String, String> {
    let request: Value = serde_json::from_str(arg_str(args, 0, "request_json")?)
        .map_err(|e| format!("request JSON: {e}"))?;
    f(&request).map(|v| v.to_string())
}

/// Envelope for the certified-commit fast path, which returns `(control JSON, Option<commit-diff
/// bytes>)`. The bytes are serialized `CommitDiff` JSON (valid UTF-8 by construction), so the ABI
/// carries them as a string field rather than re-parsing — preserving the fast path's intent of
/// not running pydantic on the hot path. `commit_diff_json` is null when there is no payload.
fn commit_tuple_envelope((control, payload): (Value, Option<Vec<u8>>)) -> String {
    json!({
        "control": control,
        "commit_diff_json": payload.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
    })
    .to_string()
}

fn arg_i64(args: &[Value], index: usize, field: &str) -> Result<i64, String> {
    match args.get(index) {
        Some(v) => v
            .as_i64()
            .ok_or_else(|| format!("argument {index} ({field}) must be an integer")),
        None => Err(format!("missing argument {index} ({field})")),
    }
}

/// An optional boolean arg defaulting to `false` when the slot is missing or JSON `null` — the
/// shape of the pyfunctions with a `bool=false` signature default.
fn arg_opt_bool(args: &[Value], index: usize, field: &str) -> Result<bool, String> {
    match args.get(index) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("argument {index} ({field}) must be a boolean")),
    }
}

/// Deserialize a structured JSON arg into `T` — for the handlers whose pyfunctions take typed
/// collections (e.g. `Vec<(String, String)>` dep-hash pairs) rather than scalars.
fn arg_json<T: serde::de::DeserializeOwned>(
    args: &[Value],
    index: usize,
    field: &str,
) -> Result<T, String> {
    match args.get(index) {
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| format!("argument {index} ({field}): {e}")),
        None => Err(format!("missing argument {index} ({field})")),
    }
}

/// Like [`arg_json`] but `None` when the slot is missing or JSON `null` — the shape of the
/// pyfunctions with an `Option<Vec<..>>=None` signature default.
fn arg_opt_json<T: serde::de::DeserializeOwned>(
    args: &[Value],
    index: usize,
    field: &str,
) -> Result<Option<T>, String> {
    match args.get(index) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| format!("argument {index} ({field}): {e}")),
    }
}

// ── Stateless disk-cache helpers (#B.5, Rust-internal caching) ───────────────────────────
// The `cache_*` handlers drive the process-global `cache_registry` (a warm `SqliteStore` per
// path); these adapt its `Result<_, StoreError>` returns to the dispatch's `Result<String,
// String>`. `StoreError` collapses to its message (→ `value_error` on the envelope), matching
// the ValueError the pyo3 store wrappers raised for bad input; DB/IO failures are rare and
// carry their message too.
fn store_msg(e: crate::cache_store::StoreError) -> String {
    match e {
        crate::cache_store::StoreError::Db(m) | crate::cache_store::StoreError::Value(m) => m,
    }
}

/// A nullable string result (`get_*`): JSON `null` on miss, a JSON-encoded string on hit, so the
/// value survives `success_envelope`'s parse as a string (not a re-parsed object).
fn store_opt(r: Result<Option<String>, crate::cache_store::StoreError>) -> Result<String, String> {
    r.map(|opt| json!(opt).to_string()).map_err(store_msg)
}

/// A `(symbols, refs)` tuple result: JSON `null` on miss, `[symbols, refs]` on hit.
fn store_opt_pair(
    r: Result<Option<(String, String)>, crate::cache_store::StoreError>,
) -> Result<String, String> {
    r.map(|opt| json!(opt).to_string()).map_err(store_msg)
}

/// A unit result (`put_*` / `clear` / `close`): JSON `null`.
fn store_unit(r: Result<(), crate::cache_store::StoreError>) -> Result<String, String> {
    r.map(|_| "null".to_owned()).map_err(store_msg)
}

/// An already-JSON result (`stats` / `metrics` / `list_entries` / `export_entries` / …).
fn store_json(r: Result<String, crate::cache_store::StoreError>) -> Result<String, String> {
    r.map_err(store_msg)
}

/// A bare (non-JSON) scalar string result — JSON-string-encoded so it survives
/// `success_envelope` as a string regardless of content (e.g. the analytics backend name or a
/// numeric-looking run id).
fn store_scalar(r: Result<String, crate::cache_store::StoreError>) -> Result<String, String> {
    r.map(|s| json!(s).to_string()).map_err(store_msg)
}

// ── The dispatch table (grows as pyfunctions migrate onto the ABI) ───────────────────────

/// Map a function *name* + positional *args* to the engine's plain-Rust impl, returning the
/// JSON envelope. Pure and panic-free for known inputs — the FFI wrapper adds the C-string and
/// panic-safety layers. Public so a Rust consumer (and the tests) can exercise the ABI without
/// the FFI dance.
pub fn dispatch(name: &str, args: &[Value]) -> String {
    // The git content readers carry a NotFound/Invalid distinction the string-error path below
    // can't express; route them through a dedicated path so `not_found` survives to the envelope.
    if name == "git_source_content" || name == "working_tree_source_content" {
        return dispatch_git_reader(name, args);
    }
    // Every other handler surfaces a plain-string error → `value_error` (which the ctypes binding
    // maps to ValueError, matching the pyo3 wrappers, whose only other exception type is the
    // FileNotFoundError the git readers raise).
    let outcome: Result<String, String> = (|| match name {
        "version" => Ok(crate::VERSION.to_owned()),
        "render_cli_review" => crate::cli_presentation::render_cli_review_impl(arg_str(args,0,"request_json")?),
        "render_cli_impact" => crate::cli_presentation::render_cli_impact_impl(arg_str(args, 0, "request_json")?),
        "render_cli_commit_review" => {
            crate::cli_presentation::render_cli_commit_review_impl(arg_str(args, 0, "request_json")?)
        }
        "review_text" => crate::review_text(arg_str(args,0,"old_source")?,arg_str(args,1,"new_source")?,
            arg_str(args,2,"old_filename")?,arg_str(args,3,"new_filename")?).map(|v|v.to_string()),
        "reconcile_markdown" => serde_json::to_string(&crate::markdown_review::reconcile(
            arg_json(args,0,"presentation")?,arg_str(args,1,"old_source")?,arg_str(args,2,"new_source")?,
            arg_str(args,3,"old_filename")?,arg_str(args,4,"new_filename")?,arg_json(args,5,"phase")?
        )?).map_err(|e|e.to_string()),
        "compile_context" => value_request(args, crate::compile_context::request),
        "schema_profiles" => crate::schema_profiles::schema_profiles_impl(arg_str(args,0,"request_json")?),
        "infer_file_lifecycle" => Ok(json!(crate::lifecycle::infer(
            arg_str(args,0,"old_source")?,arg_str(args,1,"new_source")?,arg_opt_str(args,2,"status")?
        )).to_string()),
        "finalize_file_lifecycle" => crate::lifecycle::finalize(
            arg_json(args,0,"diff")?,arg_json(args,1,"lifecycle")?
        ).map(|v|v.to_string()),
        "host_strip_trivia" => crate::host_utils::strip_trivia(
            arg_str(args,0,"tree")?, &arg_json::<Vec<String>>(args,1,"trivia_types")?,
            &args.get(2).filter(|v|!v.is_null()).map(|v|serde_json::from_value(v.clone())).transpose()
                .map_err(|e|format!("host limits: {e}"))?.unwrap_or_default()
        ).map(|v|v.to_string()),
        "host_structural_hash" => crate::host_utils::structural_hash(
            arg_str(args,0,"tree")?,
            &args.get(1).filter(|v|!v.is_null()).map(|v|serde_json::from_value(v.clone())).transpose()
                .map_err(|e|format!("host limits: {e}"))?.unwrap_or_default()
        ).map(|v|json!(v).to_string()),

        "live_capabilities" => Ok(crate::live_server::live_capabilities_impl()),
        "live_negotiate_protocol" => {
            let hello: Value = serde_json::from_str(arg_str(args, 0, "hello_json")?)
                .map_err(|e| format!("hello_json is not valid JSON: {e}"))?;
            Ok(crate::live_server::live_negotiate_protocol_impl(&hello).to_string())
        }
        "live_limits" => Ok(crate::live_server::live_limits_impl()),
        "live_normalise_request_path" => Ok(crate::live_server::live_normalise_request_path_impl(
            arg_str(args, 0, "path")?,
        )),
        "live_error_response" => Ok(crate::live_server::live_error_response_impl(
            arg_i64(args, 0, "seq")?,
            arg_str(args, 1, "code")?,
            arg_str(args, 2, "message")?,
            arg_str(args, 3, "op")?,
        )),
        "live_request_seq" => {
            crate::live_server::live_request_seq_impl(arg_str(args, 0, "request_json")?)
        }
        "live_parse_diff_request" => crate::live_server::live_parse_diff_request_impl(
            arg_str(args, 0, "request_json")?,
            arg_str(args, 1, "default_ref")?,
        ),
        "live_parse_review_request" => crate::live_server::live_parse_review_request_impl(
            arg_str(args, 0, "request_json")?,
            arg_str(args, 1, "default_ref")?,
            arg_i64(args, 2, "seq")?,
        ),
        "live_load_project_config" => {
            crate::live_server::live_load_project_config_impl(arg_str(args, 0, "repo_path")?)
        }
        "live_handle_diff" => crate::live_server::live_handle_diff_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "path")?,
            arg_str(args, 2, "git_ref")?,
            arg_str(args, 3, "content")?,
            arg_str(args, 4, "config_json")?,
            arg_str(args, 5, "wasm_dir")?,
        ),
        "live_diff_contents" => crate::live_server::live_diff_contents_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "path")?,
            arg_str(args, 2, "old_content")?,
            arg_str(args, 3, "new_content")?,
            arg_str(args, 4, "config_json")?,
            arg_str(args, 5, "wasm_dir")?,
        ),
        // Perceptual image op. Returns a whole protocol response (success OR error envelope) —
        // a bad request is a response, not a failed call, so this handler never errors.
        "live_handle_asset_diff" => Ok(crate::live_server::live_handle_asset_diff_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "default_ref")?,
            arg_str(args, 2, "request_json")?,
            arg_i64(args, 3, "seq")?,
        )),
        // Every live operation with one answer. Also a whole protocol response, never an error.
        "live_handle_request" => Ok(crate::live_server::live_handle_request_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "default_ref")?,
            arg_str(args, 2, "request_json")?,
            arg_i64(args, 3, "seq")?,
        )),
        "live_handle_review" => crate::live_server::live_handle_review_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "old_ref")?,
            arg_str(args, 2, "new_ref")?,
            arg_str(args, 3, "config_json")?,
            arg_str(args, 4, "wasm_dir")?,
        ),
        "review_file_pairs" => crate::tree_review::review_file_pairs_impl(
            arg_str(args, 0, "pairs_json")?,
            arg_str(args, 1, "policy_root")?,
            arg_str(args, 2, "config_json")?,
            arg_str(args, 3, "wasm_dir")?,
        ),
        "review_trees" => crate::tree_review::review_trees_impl(
            arg_str(args, 0, "old_dir")?,
            arg_str(args, 1, "new_dir")?,
            arg_str(args, 2, "config_json")?,
            arg_str(args, 3, "wasm_dir")?,
        ),
        "diff_batch" => {
            crate::diff_batch_impl(arg_str(args, 0, "request_json")?).map(|v| v.to_string())
        }
        "lsp_collect_utf16_hover_targets" => crate::lsp_enrich::collect_utf16_hover_targets_json_impl(
            arg_str(args, 0, "tree_json")?, arg_str(args, 1, "source")?),
        "lsp_collect_hover_targets" => {
            crate::lsp_enrich::collect_hover_targets_json_impl(arg_str(args, 0, "tree_json")?)
        }
        "lsp_attach_type_map" => crate::lsp_enrich::attach_type_map_json_impl(
            arg_str(args, 0, "tree_json")?, arg_str(args, 1, "type_map_json")?),
        "lsp_utf16_range" => crate::lsp_server_shapes::utf16_lsp_range_json_impl(
            arg_str(args, 0, "node_json")?, arg_str(args, 1, "source")?),
        "lsp_server_codelens_utf16" => crate::lsp_server_shapes::codelens_utf16_json_impl(
            arg_str(args, 0, "diff_json")?,
            arg_str(args, 1, "old_source")?,
            arg_str(args, 2, "new_source")?,
        ),
        "lsp_server_diagnostics_utf16" => crate::lsp_server_shapes::diagnostics_utf16_json_impl(
            arg_str(args, 0, "diff_json")?, arg_str(args, 1, "new_source")?,
        ),
        "lsp_server_codelens" => {
            crate::lsp_server_shapes::codelens_json_impl(arg_str(args, 0, "diff_json")?)
        }
        "lsp_server_diagnostics" => {
            crate::lsp_server_shapes::diagnostics_json_impl(arg_str(args, 0, "diff_json")?)
        }
        "load_project_diff_config" => crate::config::load_config_section(
            arg_opt_str(args, 0, "start_path")?,
            arg_opt_str(args, 1, "explicit_path")?,
        ),
        "find_intentumdiff_config_path" => {
            let path = crate::config::find_config_path(
                arg_opt_str(args, 0, "start_path")?,
                arg_opt_str(args, 1, "explicit_path")?,
            )?;
            Ok(json!(path.map(|p| p.display().to_string())).to_string())
        },
        "git_repo_toplevel" => {
            crate::git_source::repo_toplevel(arg_str(args, 0, "repo_path")?)
        }
        "changed_sources" => crate::git_source::changed_sources(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "old_ref")?,
            arg_str(args, 2, "new_ref")?,
        )
        .map(|rows| Value::Array(rows).to_string()),
        "changed_commit_sources" => crate::git_source::changed_commit_sources(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "old_ref")?,
            arg_str(args, 2, "new_ref")?,
        )
        .map(|rows| Value::Array(rows).to_string()),
        // (git content readers — `git_source_content` / `working_tree_source_content` — are
        // handled by `dispatch_git_reader` above so their NotFound kind survives.)
        // Predicate + index-engine tables + invariance/scope value-helpers — each delegates to
        // the crate's ungated engine core (the same code the pyo3 wrappers call).
        "supports_language" => {
            Ok(json!(crate::supports_language_impl(arg_str(args, 0, "language")?)).to_string())
        }
        "build_symbol_table" => {
            Ok(index_engine_lib::build_symbol_table_impl(arg_str(args, 0, "files_json")?))
        }
        "reconstruct_patch" => crate::patch_source::reconstruct_json_impl(arg_str(args, 0, "request_json")?),
        "resolve_references" => {
            let definitions: Vec<index_engine_lib::SymbolDefinition> = serde_json::from_str(arg_str(args, 0, "definitions_json")?).map_err(|e| e.to_string())?;
            let references: Vec<index_engine_lib::ReferenceUsage> = serde_json::from_str(arg_str(args, 1, "references_json")?).map_err(|e| e.to_string())?;
            serde_json::to_string(&index_engine_lib::resolve_references(&definitions, &references)).map_err(|e| e.to_string())
        }
        "build_reference_table" => {
            Ok(index_engine_lib::build_reference_table_impl(arg_str(args, 0, "files_json")?))
        }
        "diff_symbol_tables" => Ok(index_engine_lib::diff_symbol_tables_impl(
            arg_str(args, 0, "old_json")?,
            arg_str(args, 1, "new_json")?,
        )),
        // Commit-wide cross-file analysis with the partial-index policy (#298).
        "impact_graph" => {
            crate::impact_graph::impact_graph_impl(arg_str(args, 0, "request_json")?).map(|v| v.to_string())
        }
        "mcp_answer" => Ok(crate::mcp::mcp_answer_impl(
            arg_str(args, 0, "message")?,
            arg_str(args, 1, "root")?,
            arg_str(args, 2, "wasm_dir")?,
        ).to_string()),
        "impact_review" => crate::impact_graph::impact_review_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "old_ref")?,
            arg_str(args, 2, "new_ref")?,
            arg_opt_json(args, 3, "depth")?.unwrap_or(1),
        )
        .map(|v| v.to_string()),
        "commit_cross_file_index" => {
            crate::commit_cross_file_index_impl(arg_str(args, 0, "files_json")?)
        }
        "apply_invariances" => {
            value_request(args, crate::invariance_groups::rust_apply_invariances_value)
        }
        "scope_trails" => value_request(args, crate::rust_scope_trails_value),
        "finalize_stage11" => value_request(args, crate::rust_finalize_stage11_value),
        // The semantic-tree diff family — all delegate to the crate's ungated `*_impl` cores.
        "diff_semantic_tree" => crate::diff_semantic_tree_impl(
            arg_str(args, 0, "old_tree_json")?,
            arg_str(args, 1, "new_tree_json")?,
            arg_str(args, 2, "old_filename")?,
            arg_str(args, 3, "new_filename")?,
            arg_str(args, 4, "language")?,
            arg_str(args, 5, "config_json")?,
            "rust_core_semantic_tree_v3",
        ),
        "diff_python_semantic_tree" => {
            crate::RustCoreConfig::from_json(arg_str(args, 5, "config_json")?)?;
            let language = arg_str(args, 4, "language")?;
            if !language.eq_ignore_ascii_case("python") {
                Ok(json!({
                    "status": crate::SCAFFOLD,
                    "engine": "rust_core_semantic_tree_v2_stage11",
                    "reason": "unsupported language",
                })
                .to_string())
            } else {
                crate::diff_semantic_tree_impl(
                    arg_str(args, 0, "old_tree_json")?,
                    arg_str(args, 1, "new_tree_json")?,
                    arg_str(args, 2, "old_filename")?,
                    arg_str(args, 3, "new_filename")?,
                    language,
                    arg_str(args, 5, "config_json")?,
                    "rust_core_semantic_tree_v2_stage11",
                )
            }
        }
        "diff_python_sources_stage11" => {
            crate::RustCoreConfig::from_json(arg_str(args, 5, "config_json")?)?;
            Ok(match crate::diff_python_sources_stage11_impl(
            arg_str(args, 0, "old_source")?,
            arg_str(args, 1, "new_source")?,
            arg_str(args, 2, "old_filename")?,
            arg_str(args, 3, "new_filename")?,
            arg_str(args, 4, "parser_wasm_path")?,
            arg_str(args, 5, "config_json")?,
        ) {
            Ok(payload) => payload.to_string(),
            Err(exc) => {
                json!({"status": crate::SCAFFOLD, "engine": crate::V3_ENGINE, "reason": exc})
                    .to_string()
            }
        })
        },
        "empty_semantic_tree" => Ok(crate::lifecycle::empty_tree(arg_str(args, 0, "language")?).to_string()),
        "complete_routed_review" => value_request(args, crate::routed_review::complete),
        "apply_guardrail_policy" => {
            let request: Value = serde_json::from_str(arg_str(args, 0, "request_json")?)
                .map_err(|e| format!("request: {e}"))?;
            serde_json::to_string(&crate::guardrail_policy::apply_policy(&request)?)
                .map_err(|e| format!("serialize: {e}"))
        }
        "guardrail_check_result" => {
            let request: Value = serde_json::from_str(arg_str(args, 0, "request_json")?)
                .map_err(|e| format!("request_json is not valid JSON: {e}"))?;
            serde_json::to_string(&crate::guardrail_policy::check_result(&request)?).map_err(|e| e.to_string())
        }
        "parse_guardrail_policy" => {
            serde_json::to_string(&crate::guardrail_policy::parse_policy(arg_str(args, 0, "source")?)?)
                .map_err(|e| format!("serialize: {e}"))
        }
        "evaluate_guardrail_rules" => {
            let request: crate::GuardrailEvalRequest =
                serde_json::from_str(arg_str(args, 0, "request_json")?)
                    .map_err(|e| format!("request: {e}"))?;
            serde_json::to_string(&crate::evaluate_guardrail_rules_checked(&request)?)
                .map_err(|e| format!("serialize: {e}"))
        }
        "enrich_node_facts" => {
            let mut tree: crate::SemanticNode =
                serde_json::from_str(arg_str(args, 0, "tree_json")?)
                    .map_err(|e| format!("tree JSON: {e}"))?;
            crate::enrich_tree_facts(&mut tree);
            serde_json::to_string(&tree).map_err(|e| format!("serialize tree: {e}"))
        }
        // VCS backend read ops (git/hg/svn/p4) — delegate to the newly-factored ungated impls.
        "p4_policy_path" => crate::vcs_backend::p4_policy_path_impl(
            arg_str(args, 0, "client_root")?, arg_str(args, 1, "depot_path")?,
        ).map(|path| json!({ "path": path }).to_string()),
        "vcs_backend_resolve_root" => crate::vcs_backend::vcs_backend_resolve_root_impl(
            arg_str(args, 0, "vcs")?,
            arg_str(args, 1, "repo_path")?,
        ),
        // get_blob returns arbitrary file bytes-as-text; wrap it in a JSON object (as the git
        // content readers do) so content that is itself valid JSON is not re-parsed by the envelope.
        "vcs_backend_get_blob" => crate::vcs_backend::vcs_backend_get_blob_impl(
            arg_str(args, 0, "vcs")?,
            arg_str(args, 1, "repo_path")?,
            arg_str(args, 2, "path")?,
            arg_str(args, 3, "git_ref")?,
            arg_opt_str(args, 4, "svn_repo_url")?,
        )
        .map(|content| json!({ "content": content }).to_string()),
        "vcs_backend_changed_files" => crate::vcs_backend::vcs_backend_changed_files_impl(
            arg_str(args, 0, "vcs")?,
            arg_str(args, 1, "repo_path")?,
            arg_str(args, 2, "ref_a")?,
            arg_str(args, 3, "ref_b")?,
            arg_opt_str(args, 4, "svn_repo_url")?,
        ),
        "vcs_backend_working_tree_changes" => {
            crate::vcs_backend::vcs_backend_working_tree_changes_impl(
                arg_str(args, 0, "vcs")?,
                arg_str(args, 1, "repo_path")?,
                arg_str(args, 2, "git_ref")?,
            )
        }
        "vcs_backend_merge_base" => crate::vcs_backend::vcs_backend_merge_base_impl(
            arg_str(args, 0, "vcs")?,
            arg_str(args, 1, "repo_path")?,
            arg_str(args, 2, "ref_a")?,
            arg_str(args, 3, "ref_b")?,
        ),
        // The content-scaled parser fuel policy (python #308): `{"fuel": u64}` or `{"fuel": null}`
        // (unlimited — a negative `plugin_fuel`). Bindings forward this budget unchanged.
        "fuel_budget" => {
            let content_len = arg_i64(args, 1, "content_len")?;
            let content_len = u64::try_from(content_len)
                .map_err(|_| "argument 1 (content_len) must be a non-negative integer".to_owned())?;
            crate::fuel_budget_for_content(arg_str(args, 0, "config_json")?, content_len)
                .map(|fuel| json!({"fuel": fuel}).to_string())
        }
        // Registry-client #88 security validators. validate_registry_ref returns null on a
        // clean ref (the guard passed); validate_dep_hashes returns the JSON list of errors.
        "validate_registry_ref" => crate::registry::validate_registry_ref_impl(
            arg_str(args, 0, "git_ref")?,
            arg_opt_bool(args, 1, "strict")?,
        )
        .map(|()| "null".to_owned()),
        "validate_dep_hashes" => serde_json::to_string(&crate::registry::validate_dep_hashes_impl(
            arg_json(args, 0, "dep_hashes")?,
            arg_json(args, 1, "allowed_dependencies")?,
            arg_str(args, 2, "package_name")?,
            arg_opt_str(args, 3, "install_target")?,
        ))
        .map_err(|e| format!("serialize dep-hash errors: {e}")),
        // Registry-manifest validator (python #329): `{"ok": bool, "errors": [{"path","message"}]}`.
        "validate_registry_manifest" => crate::registry::validate_registry_manifest_json_impl(
            arg_str(args, 0, "manifest_json")?,
        ),
        // Deterministic cache-key derivation — the shared, binding-agnostic key module. A key is a
        // SHA-256 hex string (never valid JSON), so the envelope carries it verbatim.
        "cache_make_key" => Ok(crate::cache_keys::cache_make_key(arg_json(args, 0, "parts")?)),
        "cache_parse_key" => Ok(crate::cache_keys::cache_parse_key(
            arg_str(args, 0, "filtered_cst_or_content")?,
            arg_str(args, 1, "grammar_id")?,
            arg_str(args, 2, "wasm_hash")?,
        )),
        "cache_diff_key" => Ok(crate::cache_keys::cache_diff_key(
            arg_str(args, 0, "old_preprocessed")?,
            arg_str(args, 1, "new_preprocessed")?,
            arg_str(args, 2, "grammar_id")?,
            arg_str(args, 3, "wasm_hash")?,
        )),
        "cache_hover_map_key" => Ok(crate::cache_keys::cache_hover_map_key(
            arg_str(args, 0, "content")?,
            arg_str(args, 1, "language")?,
        )),
        // Stateless disk cache (#B.5): every op takes (path, ttl_days, max_mb) as its first three
        // args — the registry keys a warm SqliteStore on that tuple. The differ's `_cache` shim and
        // the CLI cache-admin commands drive these instead of a stateful pyclass store.
        "cache_open" => store_unit(crate::cache_registry::open(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
        )),
        "cache_get_parse" => store_opt(crate::cache_registry::get_parse(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
        )),
        "cache_put_parse" => store_unit(crate::cache_registry::put_parse(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
            arg_str(args, 4, "value")?,
            arg_str(args, 5, "grammar_id")?,
        )),
        "cache_get_diff" => store_opt(crate::cache_registry::get_diff(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
        )),
        "cache_put_diff" => store_unit(crate::cache_registry::put_diff(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
            arg_str(args, 4, "value")?,
            arg_str(args, 5, "language")?,
            arg_str(args, 6, "old_filename")?,
            arg_str(args, 7, "new_filename")?,
        )),
        "cache_get_hover_map" => store_opt(crate::cache_registry::get_hover_map(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
        )),
        "cache_put_hover_map" => store_unit(crate::cache_registry::put_hover_map(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
            arg_str(args, 4, "value_json")?,
        )),
        "cache_get_symbol_index" => store_opt_pair(crate::cache_registry::get_symbol_index(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "cache_key")?,
        )),
        "cache_put_symbol_index" => store_unit(crate::cache_registry::put_symbol_index(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "cache_key")?,
            arg_str(args, 4, "symbols_json")?,
            arg_str(args, 5, "refs_json")?,
            arg_i64(args, 6, "file_count")?,
        )),
        "cache_stats" => store_json(crate::cache_registry::stats(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
        )),
        "cache_metrics" => store_json(crate::cache_registry::metrics(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
        )),
        "cache_list_entries" => store_json(crate::cache_registry::list_entries(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "table")?,
            arg_opt_str(args, 4, "language")?,
            arg_opt_json(args, 5, "since")?,
            arg_opt_json(args, 6, "before")?,
            arg_opt_json(args, 7, "min_size")?,
            arg_opt_json(args, 8, "max_size")?,
            arg_i64(args, 9, "limit")?,
            arg_opt_bool(args, 10, "with_glob")?,
        )),
        "cache_list_entries_filtered" => store_json(crate::cache_registry::list_entries_filtered(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "table")?,
            arg_opt_str(args, 4, "language")?,
            arg_opt_json(args, 5, "since")?,
            arg_opt_json(args, 6, "before")?,
            arg_opt_json(args, 7, "min_size")?,
            arg_opt_json(args, 8, "max_size")?,
            arg_i64(args, 9, "limit")?,
            arg_opt_str(args, 10, "file_glob")?,
        )),
        "cache_get_entry_metadata" => store_opt(crate::cache_registry::get_entry_metadata(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
            arg_str(args, 4, "table")?,
        )),
        "cache_get_entry_payload" => store_opt(crate::cache_registry::get_entry_payload(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "key")?,
            arg_str(args, 4, "table")?,
        )),
        "cache_export_entries" => store_json(crate::cache_registry::export_entries(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_str(args, 3, "table")?,
        )),
        "cache_clear" => store_unit(crate::cache_registry::clear(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
            arg_opt_bool(args, 3, "parse")?,
            arg_opt_bool(args, 4, "diff")?,
            arg_opt_bool(args, 5, "index")?,
            arg_opt_bool(args, 6, "hover")?,
        )),
        "cache_close" => store_unit(crate::cache_registry::close(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "ttl_days")?,
            arg_i64(args, 2, "max_mb")?,
        )),
        // Stateless analytics store (#B.5): the append-only diff-history / fuel-diagnostics store.
        // Every op takes `path` first (the engine — provided-DuckDB vs bundled-SQLite — is
        // auto-selected at open); the registry keeps one warm store per path.
        "analytics_open" => store_unit(crate::analytics_registry::open(
            arg_str(args, 0, "path")?,
        )),
        "analytics_backend" => store_scalar(crate::analytics_registry::backend(
            arg_str(args, 0, "path")?,
        )),
        "analytics_record_diff" => store_unit(crate::analytics_registry::record_diff(
            arg_str(args, 0, "path")?,
            arg_str(args, 1, "diff_json")?,
        )),
        "analytics_record_diagnostics_run" => {
            store_scalar(crate::analytics_registry::record_diagnostics_run(
                arg_str(args, 0, "path")?,
                arg_json(args, 1, "diffs_json")?,
                arg_str(args, 2, "command")?,
                arg_str(args, 3, "repo")?,
                arg_str(args, 4, "argv_json")?,
                arg_opt_str(args, 5, "run_id")?.map(str::to_owned),
            ))
        }
        "analytics_query" => store_json(crate::analytics_registry::query(
            arg_str(args, 0, "path")?,
            arg_str(args, 1, "sql")?,
        )),
        "analytics_query_readonly" => store_json(crate::analytics_registry::query_readonly(
            arg_str(args, 0, "path")?,
            arg_str(args, 1, "sql")?,
        )),
        "analytics_most_changed_files" => store_json(crate::analytics_registry::most_changed_files(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "limit")?,
        )),
        "analytics_changes_by_language" => store_json(
            crate::analytics_registry::changes_by_language(arg_str(args, 0, "path")?),
        ),
        "analytics_recent_diagnostic_runs" => {
            store_json(crate::analytics_registry::recent_diagnostic_runs(
                arg_str(args, 0, "path")?,
                arg_i64(args, 1, "limit")?,
            ))
        }
        "analytics_fuel_by_language" => store_json(crate::analytics_registry::fuel_by_language(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "limit")?,
        )),
        "analytics_top_fuel_hotspots" => store_json(crate::analytics_registry::top_fuel_hotspots(
            arg_str(args, 0, "path")?,
            arg_i64(args, 1, "limit")?,
        )),
        "analytics_close" => store_unit(crate::analytics_registry::close(
            arg_str(args, 0, "path")?,
        )),
        // Perceptual asset (image) diff — parse options + run in the engine, JSON artifacts out.
        "diff_asset_image" => crate::asset_diff::diff_asset_image_impl(
            arg_str(args, 0, "before_path")?,
            arg_str(args, 1, "after_path")?,
            arg_str(args, 2, "output_dir")?,
            arg_str(args, 3, "options_json")?,
        ),
        "diff_git_assets" => crate::asset_diff::diff_git_assets_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "base")?,
            arg_str(args, 2, "head")?,
            arg_str(args, 3, "output_dir")?,
            arg_str(args, 4, "options_json")?,
        ),
        // One tracked image against a ref — what an editor reviewing a single file needs. The
        // engine materialises the base blob, so no binding has to shell out to git for it.
        "diff_git_asset_path" => crate::asset_diff::diff_git_asset_path_impl(
            arg_str(args, 0, "repo_path")?,
            arg_str(args, 1, "base")?,
            arg_str(args, 2, "head")?,
            arg_str(args, 3, "rel_path")?,
            arg_str(args, 4, "output_dir")?,
            arg_str(args, 5, "options_json")?,
        ),
        // Review finalization + profile/guardrail enrichment — the remaining lib.rs engine seams.
        "finalize_review" => crate::finalize_review_impl(
            arg_str(args, 0, "old_tree_json")?,
            arg_str(args, 1, "new_tree_json")?,
            arg_str(args, 2, "old_source")?,
            arg_str(args, 3, "new_source")?,
            arg_str(args, 4, "language")?,
            arg_str(args, 5, "config_json")?,
        ),
        "source_fallback_diff" => crate::source_fallback::source_fallback_diff_impl(
            arg_str(args, 0, "old_source")?, arg_str(args, 1, "new_source")?,
            arg_str(args, 2, "old_filename")?, arg_str(args, 3, "new_filename")?,
            arg_str(args, 4, "language")?, arg_str(args, 5, "reason")?,
        ).map(|v| v.to_string()),
        "plugin_parse_error_review" => crate::source_fallback::plugin_parse_error_review_impl(
            arg_str(args, 0, "old_source")?, arg_str(args, 1, "new_source")?,
            arg_str(args, 2, "old_filename")?, arg_str(args, 3, "new_filename")?,
            arg_str(args, 4, "language")?, arg_str(args, 5, "side")?,
            arg_str(args, 6, "message")?, arg_str(args, 7, "config_json")?,
        ).map(|v| v.to_string()),
        "parse_errors_present" => crate::source_fallback::parse_errors_present_impl(
            arg_str(args, 0, "source")?, arg_str(args, 1, "tree_json")?, arg_str(args, 2, "language")?,
        ),
        "enrich_literal_labels" => crate::enrich_literal_labels_json_str(
            arg_str(args, 0, "tree_json")?,
            arg_str(args, 1, "source")?,
        ),
        "review_trees_equivalent" => crate::review_trees_equivalent_impl(
            arg_str(args, 0, "old_tree_json")?,
            arg_str(args, 1, "new_tree_json")?,
        ),
        "enrich_profile_labels" => crate::enrich_profile_labels_impl(
            arg_str(args, 0, "tree_json")?,
            arg_str(args, 1, "source")?,
            arg_str(args, 2, "language")?,
            arg_opt_json(args, 3, "identity_fields")?,
        ),
        "guardrail_semantic_paths" => {
            let tree: crate::SemanticNode =
                serde_json::from_str(arg_str(args, 0, "tree_json")?)
                    .map_err(|e| format!("tree: {e}"))?;
            serde_json::to_string(&crate::guardrail_semantic_paths(
                &tree,
                &arg_str(args, 1, "language")?.to_lowercase(),
            ))
            .map_err(|e| format!("serialize: {e}"))
        }
        "register_user_xml_dialects" => {
            let dialects: Vec<crate::UserXmlDialect> = arg_json(args, 0, "dialects")?;
            Ok(json!(crate::set_user_xml_dialects(dialects)).to_string())
        }
        // Text-presentation review + raw-source stub + content sniffing.
        "diff_python" => Ok(crate::diff_python_impl(
            arg_str(args, 0, "old_content")?,
            arg_str(args, 1, "new_content")?,
            arg_str(args, 2, "old_filename")?,
            arg_str(args, 3, "new_filename")?,
        )),
        "generic_text_review" => Ok(crate::text_review_generic::generic_text_review_impl(
            arg_str(args, 0, "old_source")?,
            arg_str(args, 1, "new_source")?,
            arg_json(args, 2, "raw_change_count")?,
        )),
        // detect_content_type sniffs leading bytes; over the ABI the head slice arrives as a JSON
        // array of byte values (dependency-free, and a head slice is small). Never errors.
        "filename_selection_next" => crate::filename_selection::next_action_json_impl(arg_str(args, 0, "request")?),
        "dialect_parser" => crate::parser_registry::dialect_parser_json_impl(
            arg_str(args, 0, "path")?, arg_str(args, 1, "old_source")?, arg_str(args, 2, "new_source")?,
            arg_str(args, 3, "config_json")?, arg_str(args, 4, "wasm_dir")?,
            arg_str(args, 5, "language")?, arg_str(args, 6, "plugin_id")?),
        "parser_allowlist_matches" => crate::filename_selection::parser_allowlist_matches_json_impl(
            arg_opt_json(args, 0, "allowed_plugins")?, arg_str(args, 1, "identity_json")?),
        "content_detection_plan" => crate::content_detection::plan_json_impl(arg_str(args, 0, "request")?),
        "content_detection_finish" => crate::content_detection::finish_json_impl(arg_str(args, 0, "request")?),
        "parser_availability" => Ok(crate::parser_availability::availability_json_impl(arg_str(args, 0, "name")?, arg_str(args, 1, "filename")?, arg_str(args, 2, "system")?, arg_str(args, 3, "machine")?)),
        "parser_availability_with_digest" => Ok(crate::parser_availability::availability_json_with_digest_impl(arg_str(args, 0, "name")?, arg_str(args, 1, "filename")?, arg_str(args, 2, "system")?, arg_str(args, 3, "machine")?, arg_str(args, 4, "component_sha256")?)),
        "parser_component_availability" => Ok(crate::parser_availability::component_availability_json_impl(arg_str(args, 0, "wasm_filename")?, arg_str(args, 1, "system")?, arg_str(args, 2, "machine")?, arg_str(args, 3, "component_sha256")?)),
        "parser_candidate_shortlist" => crate::parser_routing::shortlist_json_impl(arg_str(args, 0, "request")?),
        "match_ignore_rules" => crate::ignore_rules::match_json_impl(arg_str(args, 0, "request")?),
        "detect_content_type" => {
            let data: Vec<u8> = arg_json(args, 0, "data")?;
            serde_json::to_string(&crate::content_type::detect_content_type(&data))
                .map_err(|e| format!("serialize content type: {e}"))
        }
        // Filtered-CST v1 diff + markdown section review (moves/renames).
        "diff_python_cst" => crate::diff_python_cst_impl(
            arg_str(args, 0, "old_filtered_cst_json")?,
            arg_str(args, 1, "new_filtered_cst_json")?,
            arg_str(args, 2, "old_filename")?,
            arg_str(args, 3, "new_filename")?,
            arg_str(args, 4, "config_json")?,
        ),
        "markdown_section_review" => Ok(crate::markdown_section_review_impl(
            arg_str(args, 0, "old_source")?,
            arg_str(args, 1, "new_source")?,
        )),
        "parse_to_tree" => crate::parse_to_tree(
            arg_str(args, 0, "path")?,
            arg_str(args, 1, "content")?,
            arg_str(args, 2, "config_json")?,
            arg_str(args, 3, "wasm_dir")?,
        ),
        // The certified-commit fast path — a (control, commit-diff-bytes) tuple, marshalled into a
        // single {control, commit_diff_json} envelope (the bytes are certified CommitDiff JSON).
        "diff_batch_commit_json" => {
            crate::diff_batch_commit_json_impl(arg_str(args, 0, "request_json")?)
                .map(commit_tuple_envelope)
        }
        "diff_working_tree_python_commit_json" => {
            crate::diff_working_tree_python_commit_json_impl(arg_str(args, 0, "request_json")?)
                .map(commit_tuple_envelope)
        }
        other => Err(format!("unknown function: {other}")),
    })();
    match outcome {
        Ok(output) => success_envelope(&output),
        // Size limits (#301) are their own kind so callers can say why a file was not reviewed.
        Err(message) if crate::is_size_limit_error(&message) => error_envelope(&message, "size_limit"),
        Err(message) => error_envelope(&message, "value_error"),
    }
}

/// The git content readers, kept out of the string-error match so their `NotFound` vs `Invalid`
/// distinction reaches the envelope as `not_found` / `value_error` (the ctypes binding re-raises
/// FileNotFoundError vs ValueError from it, matching the pyo3 wrappers). A malformed *call* (a
/// missing/non-string arg) is a `value_error`, not a not-found.
fn dispatch_git_reader(name: &str, args: &[Value]) -> String {
    let parsed: Result<Result<String, crate::git_source::GitReadError>, String> = (|| {
        Ok(match name {
            "git_source_content" => crate::git_source::git_source_content_impl(
                arg_str(args, 0, "repo_path")?,
                arg_str(args, 1, "file_path")?,
                arg_str(args, 2, "old_ref")?,
                arg_str(args, 3, "new_ref")?,
            ),
            _ => crate::git_source::working_tree_source_content_impl(
                arg_str(args, 0, "repo_path")?,
                arg_str(args, 1, "file_path")?,
                arg_str(args, 2, "git_ref")?,
            ),
        })
    })();
    match parsed {
        Err(arg_error) => error_envelope(&arg_error, "value_error"),
        Ok(Ok(json)) => success_envelope(&json),
        Ok(Err(crate::git_source::GitReadError::NotFound(m))) => error_envelope(&m, "not_found"),
        Ok(Err(crate::git_source::GitReadError::Invalid(m))) => error_envelope(&m, "value_error"),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn cli_presentation_envelopes() {
        let mut request = json!({"width": 80, "color": false, "diff": {
            "changes": [], "has_semantic_changes": false,
            "is_style_only": true, "is_fallback": false
        }});
        let result = call("render_cli_review", json!([request.to_string()]));
        assert_eq!(result["ok"], true);
        let unchanged = result["result"].as_str().unwrap();
        assert!(unchanged.contains("No changes detected"));
        assert!(!unchanged.contains("Formatting changed"));

        request["diff"]["change_groups"] = json!([{"kind": "IGNORED_STYLE"}]);
        let result = call("render_cli_review", json!([request.to_string()]));
        assert_eq!(result["ok"], true);
        let style_only = result["result"].as_str().unwrap();
        assert!(style_only.contains("Style-only change"));
        assert!(style_only.contains("Formatting changed"));
        assert_eq!(call("render_cli_review", json!(["{}"]))["ok"], false);
        assert_eq!(call("render_cli_impact", json!(["{}"]))["ok"], false);
        let request = json!({"review": {"commit_diff": {"file_diffs": []}}}).to_string();
        assert_eq!(call("render_cli_commit_review", json!([request]))["ok"], true);
        assert_eq!(call("render_cli_commit_review", json!(["{}"]))["ok"], false);
        let graph = json!({"nodes": [], "edges": [], "not_followed": [], "unread_files": []});
        assert_eq!(call("render_cli_impact", json!([json!({"graph": graph, "width": 80, "color": false}).to_string()]))["ok"], true);
        assert_eq!(call("render_cli_review", json!([]))["ok"], false);
    }

    #[test]
    fn fuel_budget_envelopes() {
        assert_eq!(call("fuel_budget", json!(["{}", 0])), json!({"ok":true,"result":{"fuel":20_000_000}}));
        assert_eq!(call("fuel_budget", json!(["", 1000]))["result"], json!({"fuel":40_000_000}));
        assert_eq!(call("fuel_budget", json!([r#"{"plugin_fuel":500000000}"#, 1000]))["result"], json!({"fuel":500_000_000}));
        assert_eq!(call("fuel_budget", json!([r#"{"plugin_fuel":999}"#, 1000]))["result"], json!({"fuel":999}));
        assert_eq!(call("fuel_budget", json!([r#"{"plugin_fuel":-1}"#, 1000]))["result"], json!({"fuel":null}));
        assert_eq!(call("fuel_budget", json!([r#"{"pluginFuel":-1}"#, 0]))["result"], json!({"fuel":null}));
        for bad in [json!(["{}", -1]), json!(["{}", "1"]), json!(["{}"]), json!([r#"{"plugin_fuel":"x"}"#, 1]), json!(["[]", 1])] {
            let out = call("fuel_budget", bad.clone());
            assert_eq!(out["ok"], false, "{bad}");
            assert_eq!(out["error_type"], "value_error", "{bad}");
        }
    }

    #[test]
    fn parser_allowlist_envelopes() {
        let identity = json!({"plugin_id":"acme/py","grammar_id":"python","languages":["python","py3"],"aliases":["py"]}).to_string();
        assert_eq!(call("parser_allowlist_matches", json!([null, identity])), json!({"ok":true,"result":{"matches":true,"matched_by":"unrestricted"}}));
        assert_eq!(call("parser_allowlist_matches", json!([[], identity]))["result"], json!({"matches":false,"matched_by":null}));
        assert_eq!(call("parser_allowlist_matches", json!([["py3"], identity]))["result"], json!({"matches":true,"matched_by":"language"}));
        assert_eq!(call("parser_allowlist_matches", json!([["acme/py"], identity]))["result"]["matched_by"], "plugin_id");
        assert_eq!(call("parser_allowlist_matches", json!([["x", 1], identity]))["ok"], false);
        assert_eq!(call("parser_allowlist_matches", json!([null, "[]"]))["ok"], false);
    }

    #[test]
    fn filename_selection_envelopes() {
        let request = json!({"entries":[{"id":"py","languages":["python"],"extensions":[".py"]}],"filename":"x.py"});
        let first = json!({"request":request,"events":[]});
        let good = call("filename_selection_next", json!([first.to_string()]));
        assert_eq!(good["ok"], true);
        assert_eq!(good["result"], json!({"kind":"load","index":0}));
        let invalid = json!({"request":request,"events":[{"kind":"probed","index":0,"language":"python"}]});
        assert_eq!(call("filename_selection_next", json!([invalid.to_string()]))["ok"], false);
    }

    #[test]
    fn content_detection_envelopes() {
        let request = json!({"entries":[{"plugin_id":"py","grammar_id":"py","languages":["python"],"priority":1}],"content":"def f(): pass"});
        let plan = call("content_detection_plan", json!([request.to_string()]));
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["result"]["indices"], json!([0]));
        let good = json!({"request":request,"observations":[{"index":0,"language":"python"}]});
        assert_eq!(call("content_detection_finish", json!([good.to_string()]))["result"]["results"][0]["language"], "python");
        let bad = json!({"request":request,"observations":[{"index":0,"language":"ruby"}]});
        assert_eq!(call("content_detection_finish", json!([bad.to_string()]))["ok"], false);
    }

    #[test]
    fn patch_reconstruction_envelopes() {
        let request = json!({"patch_text":"--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n", "original_content":"old\n"});
        let out = call("reconstruct_patch",json!([request.to_string()]));
        assert_eq!(out["ok"],true,"{out}");
        assert_eq!(out["result"]["new_content"],"new\n");
        assert_eq!(call("reconstruct_patch",json!(["{}"]))["ok"],false);
    }

    #[test]
    fn hover_utf16_envelopes() {
        let tree = json!({"id":"value","node_type":"variable_name","position":{"start_line":0,"start_col":6},"children":[]}).to_string();
        assert_eq!(call("lsp_collect_utf16_hover_targets",json!([tree, "\"é\"; value = 1"])), json!({"ok":true,"result":[{"id":"value","line":0,"col":5}]}));
        assert_eq!(call("lsp_collect_utf16_hover_targets",json!([tree, ""]))["ok"],false);
    }

    #[test]
    fn reference_resolution_envelopes() {
        assert_eq!(call("resolve_references", json!(["[]", "[]"])), json!({"ok":true,"result":[]}));
        assert_eq!(call("resolve_references", json!(["{}", "[]"]))["ok"], false);
        assert_eq!(call("resolve_references", json!(["[]", "[{}]"]))["ok"], false);
    }

    #[test]
    fn routed_review_envelopes() {
        let empty = call("empty_semantic_tree", json!(["sql"]));
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["result"]["children"], json!([]));
        assert_eq!(empty["result"], crate::lifecycle::empty_tree("sql"));
        let request = json!({"language":"generic","old_source":"old","new_source":"new",
            "old_filename":"a.txt","new_filename":"a.txt","finalized":{"changes":[],"change_groups":[]}});
        let result = call("complete_routed_review", json!([request.to_string()]));
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["result"]["has_semantic_changes"], true);
        assert_eq!(call("complete_routed_review", json!(["{}"]))["ok"], false);
    }

    #[test]
    fn guardrail_policy_envelopes_preserve_errors_and_results() {
        let rules = call("parse_guardrail_policy", json!(["protected: [{language: json, path: secret}] "]));
        assert_eq!(rules["ok"], true);
        assert_eq!(rules["result"][0]["severity"], "important");
        for severity in ["42", "null", "[]"] {
            let source = format!("protected: [{{language: json, path: secret, severity: {severity}}}]");
            assert_eq!(call("parse_guardrail_policy", json!([source]))["ok"], false);
        }
        let request = json!({"diff":{"language":"yaml", "old_filename":"intentumdiff.yaml", "new_filename":"intentumdiff.yaml", "changes":[]}, "old_source":"old", "new_source":"new", "rules":[]});
        let applied = call("apply_guardrail_policy", json!([request.to_string()]));
        assert_eq!(applied["ok"], true, "{applied}");
        assert_eq!(applied["result"]["metadata"]["guardrails"]["immutable_count"], 1);
        assert_eq!(call("apply_guardrail_policy", json!(["{}"]))["ok"], false);
    }

    #[test]
    fn live_protocol_negotiation_round_trips_the_abi() {
        let env = call("live_negotiate_protocol", json!([json!({"op":"hello","seq":1,"protocol_version":999}).to_string()]));
        assert_eq!(env["ok"], true, "{env}");
        assert_eq!(env["result"]["ok"], false);
        assert_eq!(env["result"]["error"]["code"], "unsupported_protocol_version");
        let env = call("live_negotiate_protocol", json!([json!({"op":"hello","seq":1}).to_string()]));
        assert_eq!(env["result"]["protocol_version"], 2);
        assert_eq!(call("live_negotiate_protocol", json!(["{"]))["ok"], false);
    }

    #[test]
    fn guardrail_check_result_round_trips_the_abi() {
        let violation = json!({"rule_id":"r","severity":"important","file":"a.json","language":"json",
            "semantic_path":"secret","node_type":"pair","old_node_id":null,"new_node_id":null,
            "old_value":"1","new_value":"2","message":"m"});
        let request = json!({"diffs":[{"guardrail_violations":[violation]},{}],"strict":true});
        let env = call("guardrail_check_result", json!([request.to_string()]));
        assert_eq!(env["ok"], true, "{env}");
        assert_eq!(env["result"], crate::api::guardrail_check_result(&request).unwrap());
        assert_eq!(env["result"]["passed"], false);
        assert_eq!(env["result"]["checked_files"], 2);
        assert_eq!(env["result"]["important_count"], 1);
        let advisory = call("guardrail_check_result",
            json!([json!({"violations":[violation],"strict":false}).to_string()]));
        assert_eq!(advisory["result"]["passed"], true);
        for bad in [json!(["{\"violations\":[]}"]), json!(["not json"]), json!([])] {
            let env = call("guardrail_check_result", bad);
            assert_eq!(env["ok"], false, "{env}");
            assert_eq!(env["error_type"], "value_error");
        }
    }

    #[test]
    fn migration_lifecycle_preserves_meaningful_evidence() {
        let diff = json!({"changes":[{"description":"new source"}],
            "change_groups":[{"kind":"IGNORED_STYLE"},{"kind":"MEANINGFUL_CHANGE"}],
            "is_style_only":true,"has_semantic_changes":false,"metadata":{"other":1}});
        let added = call("finalize_file_lifecycle", json!([diff, "added"]));
        assert_eq!(added["ok"], true, "{added}");
        assert_eq!(added["result"]["change_groups"],json!([{"kind":"MEANINGFUL_CHANGE"}]));
        assert_eq!(added["result"]["has_semantic_changes"],true);
        assert_eq!(added["result"]["is_style_only"],false);
        assert_eq!(added["result"]["metadata"]["other"],1);
        let modified = call("finalize_file_lifecycle", json!([diff, "modified"]));
        assert_eq!(modified["result"]["change_groups"],diff["change_groups"]);
        assert_eq!(call("infer_file_lifecycle", json!(["", "", "added"]))["result"], "added");
        assert_eq!(call("infer_file_lifecycle", json!(["", "", null]))["result"], "modified");
        assert_eq!(call("finalize_file_lifecycle", json!([diff, "nonsense"]))["ok"],false);
    }

    #[test]
    fn migration_host_utils_have_one_tree_contract() {
        let root = json!({"type":"comment","text":"comment","children":[]}).to_string();
        assert_eq!(call("host_strip_trivia", json!([root,["comment"]])),json!({"ok":true,"result":null}));
        let cst=json!({"type":"identifier","text":"café","children":[]}).to_string();
        let semantic=json!({"node_type":"identifier","label":"café","children":[]}).to_string();
        let a=call("host_structural_hash",json!([cst]));
        let b=call("host_structural_hash",json!([semantic]));
        assert_eq!(a["ok"],true,"{a}");
        assert_eq!(a,b);
        assert_eq!(call("host_structural_hash",json!(["{"]))["ok"],false);
        assert_eq!(call("host_strip_trivia",json!(["{",[]]))["ok"],false);
    }
    use super::*;
    use std::ffi::CString;

    fn call(name: &str, args: Value) -> Value {
        serde_json::from_str(&dispatch(name, args.as_array().unwrap())).unwrap()
    }

    #[test]
    fn incomplete_parse_detection_and_bounds_use_the_abi() {
        for (source, tree, language, expected) in [
            ("def broken(", "{}", "python", true),
            ("x = 1", "{}", "python", false),
            ("", r#"{"children":[{"is_missing":true}]}"#, "javascript", true),
            ("", r#"{"children":[{"node_type":"ERROR"}]}"#, "", true),
        ] {
            let env = call("parse_errors_present", json!([source, tree, language]));
            assert_eq!(env["ok"], true);
            assert_eq!(env["result"], expected);
        }
        assert_eq!(call("parse_errors_present", json!(["", "invalid", "js"]))["ok"], false);
        assert_eq!(call("source_fallback_diff", json!([]))["ok"], false);
        let too_big = "x".repeat(4 * 1024 * 1024 + 1);
        assert_eq!(call("source_fallback_diff", json!([too_big, "", "a", "a", "js", "parse_errors"]))["ok"], false);
    }

    #[test]
    fn incomplete_source_preserves_exact_bytes() {
        for (old, new) in [
            ("def broken(:\n x = \"hello  world\"\n", "def broken(:\n x = \"hello world\"\n"),
            ("def broken(:\n    x = 1\n", "def broken(:\n  x = 1\n"),
            ("é\r\n\"unterminated  ", "é\r\n\"unterminated "),
            ("", "def broken("), ("def broken(", ""),
        ] {
            let env = call("source_fallback_diff", json!([old, new, "a.py", "a.py", "python", "parse_errors"]));
            assert_eq!(env["ok"], true, "{env}");
            let diff = &env["result"];
            assert_eq!(diff["is_fallback"], true);
            assert_eq!(diff["is_style_only"], false);
            assert_eq!(diff["changes"].as_array().unwrap().len(), 1);
            let range = &diff["metadata"]["source_ranges"];
            let a = range["old_start_byte"].as_u64().unwrap() as usize;
            let b = range["old_end_byte"].as_u64().unwrap() as usize;
            let c = range["new_start_byte"].as_u64().unwrap() as usize;
            let d = range["new_end_byte"].as_u64().unwrap() as usize;
            assert_eq!(format!("{}{}{}", &old[..a], &new[c..d], &old[b..]), new);
            assert_eq!(diff["change_groups"][0]["kind"], "MEANINGFUL_CHANGE");
            assert_eq!(diff["metadata"]["engine_owner"], "rust");
        }
        let env = call("source_fallback_diff", json!(["x(", "x(", "a", "a", "python", "parse_errors"]));
        assert_eq!(env["result"]["has_semantic_changes"], false);
        assert_eq!(env["result"]["changes"], json!([]));
    }

    #[test]
    fn version_dispatches_with_no_args() {
        let env = call("version", json!([]));
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"], crate::VERSION);
    }

    #[test]
    fn no_arg_json_impls_return_structured_results() {
        for name in ["live_capabilities", "live_limits"] {
            let env = call(name, json!([]));
            assert_eq!(env["ok"], true, "{name}");
            assert!(env["result"].is_object(), "{name} result should be a JSON object");
        }
    }

    #[test]
    fn multi_arg_impl_marshals_positional_args() {
        let env = call("live_error_response", json!([7, "bad_thing", "it broke", "diff"]));
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"]["seq"], 7);
        assert_eq!(env["result"]["error"]["code"], "bad_thing");
    }

    #[test]
    fn fallible_impl_success_and_error() {
        // A valid request seq parses.
        let ok = call("live_request_seq", json!([r#"{"seq": 3}"#]));
        assert_eq!(ok["ok"], true);
        // A malformed one surfaces the impl's error through the envelope.
        let bad = call("live_request_seq", json!(["not json"]));
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].as_str().is_some());
    }

    #[test]
    fn unknown_function_and_bad_args_are_errors() {
        let env = call("nope", json!([]));
        assert_eq!(env["ok"], false);
        assert_eq!(env["error_type"], "value_error");
        // Wrong arg type — a malformed call classified as value_error (→ ValueError in the binding).
        let env = call("live_error_response", json!(["not-an-int", "c", "m", "o"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("seq"));
        assert_eq!(env["error_type"], "value_error");
    }

    #[test]
    fn ffi_round_trip_through_intentumdiff_call() {
        let name = CString::new("version").unwrap();
        let args = CString::new("[]").unwrap();
        let ptr = unsafe { intentumdiff_call(name.as_ptr(), args.as_ptr()) };
        assert!(!ptr.is_null());
        let out = unsafe { CStr::from_ptr(ptr).to_str().unwrap().to_owned() };
        unsafe { intentumdiff_free(ptr) };
        let env: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"], crate::VERSION);
    }

    #[test]
    fn lsp_shape_handlers_dispatch_over_the_abi() {
        // codelens/diagnostics take a diff JSON and return arrays — pure, no wasm needed.
        let empty_diff = r#"{"changes": [], "parse_errors": []}"#;
        for name in ["lsp_server_codelens", "lsp_server_diagnostics"] {
            let env = call(name, json!([empty_diff]));
            assert_eq!(env["ok"], true, "{name}");
            assert!(env["result"].is_array(), "{name} should return an array");
            assert_eq!(env["result"].as_array().unwrap().len(), 0, "{name} empty");
        }
        // hover-target collection over a bare tree.
        let tree = r#"{"id":"m","node_type":"module","label":"m",
            "position":{"start_line":0,"start_col":0,"end_line":9,"end_col":0},
            "structural_hash":"h","children":[]}"#;
        let env = call("lsp_collect_hover_targets", json!([tree]));
        assert_eq!(env["ok"], true);
        assert!(env["result"].is_array());
    }


    #[test]
    fn lsp_source_aware_shapes_dispatch_and_check_required_sources() {
        let n = json!({"position":{"start_line":0,"start_col":0,
            "end_line":0,"end_col":5}});
        let diagnostics = json!({"changes":[{"change_type":"STYLE_ONLY","new_node":n}],
            "parse_errors":[]}).to_string();
        let good = call("lsp_server_diagnostics_utf16", json!([diagnostics, "été\n"]));
        assert_eq!(good["ok"], true);
        assert_eq!(good["result"][0]["range"]["end"]["character"], 3);
        let missing = call("lsp_server_diagnostics_utf16", json!([diagnostics]));
        assert_eq!(missing["ok"], false);

        let before = json!({"position":{"start_line":0,"start_col":0,
            "end_line":0,"end_col":4}});
        let move_diff = json!({"changes":[{"change_type":"MOVE",
            "new_node":null,"old_node":before}]}).to_string();
        let lens = call("lsp_server_codelens_utf16", json!([move_diff,"🦣\n","été\n"]));
        assert_eq!(lens["ok"], true);
        assert_eq!(lens["result"][0]["range"]["end"]["character"], 2);
        let bad = call("lsp_server_codelens_utf16", json!([move_diff,"a\n","été\n"]));
        assert_eq!(bad["ok"], false);
    }

    #[test]
    fn lsp_type_map_attachment_dispatches_over_c_abi_and_fails_closed() {
        let tree = r#"{"id":"root","node_type":"module","children":[
            {"id":"a","node_type":"identifier","children":[]},
            {"id":"b","node_type":"identifier","children":[]}]}"#;
        let good = call("lsp_attach_type_map", json!([tree, r#"{"a":"int"}"#]));
        assert_eq!(good["ok"], true);
        assert_eq!(good["result"]["children"][0]["type_info"], "int");
        assert!(good["result"]["children"][1].get("type_info").is_none());

        let missing = call("lsp_attach_type_map", json!([tree]));
        assert_eq!(missing["ok"], false);
        let malformed = call("lsp_attach_type_map", json!([tree, r#"{"a":null}"#]));
        assert_eq!(malformed["ok"], false);
        let bad_tree = call("lsp_attach_type_map", json!(["{}", "{}"]));
        assert_eq!(bad_tree["ok"], false);
    }


    #[test]
    fn lsp_utf16_range_dispatch_is_source_aware_and_fail_closed() {
        let node = json!({"position": {
            "start_line": 0, "start_col": 0, "end_line": 0, "end_col": 5,
        }}).to_string();
        let accepted = call("lsp_utf16_range", json!([node, "été\n"]));
        assert_eq!(accepted["ok"], true);
        assert_eq!(accepted["result"]["end"]["character"], 3);

        let missing_source = call("lsp_utf16_range", json!([node]));
        assert_eq!(missing_source["ok"], false);
        let inside_codepoint = json!({"position": {
            "start_line": 0, "start_col": 1, "end_line": 0, "end_col": 5,
        }}).to_string();
        let invalid = call("lsp_utf16_range", json!([inside_codepoint, "été\n"]));
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["error_type"], "value_error");
    }

    #[test]
    fn config_handlers_take_optional_args() {
        // No args (both None) -> engine defaults, valid JSON config.
        let env = call("load_project_diff_config", json!([]));
        assert_eq!(env["ok"], true);
        assert!(env["result"].is_object());
        // find_config_path returns a path string or null (the walk-up may find a repo config
        // from the cwd fallback) — either is a valid, non-error result.
        let env = call("find_intentumdiff_config_path", json!([null, null]));
        assert_eq!(env["ok"], true);
        assert!(env["result"].is_string() || env["result"].is_null());
        // A non-string, non-null arg is a clear error.
        let env = call("load_project_diff_config", json!([42]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("start_path"));
    }

    #[test]
    fn config_handlers_reject_unresolvable_physical_origin() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let source = std::env::temp_dir()
            .join(format!("idf_cfg_absent_{}_{}", std::process::id(), nonce))
            .join("missing-parent")
            .join("file.py");
        for handler in ["load_project_diff_config", "find_intentumdiff_config_path"] {
            let env = call(handler, json!([source.to_str().unwrap(), null]));
            assert_eq!(env["ok"], false, "{handler}: {env}");
            assert_eq!(env["error_type"], "value_error");
            assert!(
                env["error"].as_str().unwrap().contains("cannot resolve project configuration search root"),
                "{handler}: {env}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn config_abi_dangling_policy_link_never_becomes_empty_success() {
        use std::os::unix::fs::symlink;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "idf_cabi_dangling_cfg_{}_{}", std::process::id(), nonce
        ));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("sample.py");
        std::fs::write(&source, "value = 1\n").unwrap();
        let policy = root.join("intentumdiff.yaml");
        symlink(root.join("missing-target.yaml"), &policy).unwrap();
        assert!(!policy.exists());
        assert!(policy.symlink_metadata().is_ok());

        // Discovery reports a present entry, even though the target cannot
        // be opened; the load handler must then propagate a typed error.
        let discovered = call(
            "find_intentumdiff_config_path",
            json!([source.to_str().unwrap(), null]),
        );
        assert_eq!(discovered["ok"], true, "{discovered}");
        assert_eq!(
            discovered["result"].as_str().unwrap(),
            root.canonicalize().unwrap().join("intentumdiff.yaml").to_str().unwrap()
        );
        for args in [
            json!([source.to_str().unwrap(), null]),
            json!([null, policy.to_str().unwrap()]),
        ] {
            let env = call("load_project_diff_config", args);
            assert_eq!(env["ok"], false, "{env}");
            assert_eq!(env["error_type"], "value_error", "{env}");
            assert!(
                env["error"].as_str().unwrap().contains("intentumdiff.yaml"),
                "{env}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stateless_disk_cache_dispatches_over_the_abi() {
        let dir = std::env::temp_dir().join(format!("idf_cabi_cache_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("c.db");
        let path = db.to_str().unwrap();

        // Miss -> result is JSON null (not an error).
        let miss = call("cache_get_diff", json!([path, 30, 500, "k"]));
        assert_eq!(miss["ok"], true);
        assert!(miss["result"].is_null());

        // Put, then hit -> the cached string comes back as a STRING (not a re-parsed object),
        // even though its content is itself valid JSON.
        let put = call(
            "cache_put_diff",
            json!([path, 30, 500, "k", "{\"changes\":[]}", "python", "a.py", "b.py"]),
        );
        assert_eq!(put["ok"], true);
        let hit = call("cache_get_diff", json!([path, 30, 500, "k"]));
        assert_eq!(hit["ok"], true);
        assert_eq!(hit["result"], "{\"changes\":[]}");

        // Admin surface reaches the same warm store.
        let stats = call("cache_stats", json!([path, 30, 500]));
        assert_eq!(stats["result"]["diff_cache"]["count"], 1);

        let filtered = call("cache_list_entries_filtered", json!([path, 30, 500, "diff_cache", null, null, null, null, null, 1, "b.py"]));
        assert_eq!(filtered["ok"], true);
        assert_eq!(filtered["result"][0]["key"], "k");
        let missing = call("cache_list_entries_filtered", json!([path, 30, 500, "diff_cache", null, null, null, null, null, 1, "*.rs"]));
        assert_eq!(missing["result"], json!([]));
        let invalid = call("cache_list_entries_filtered", json!([path, 30, 500, "diff_cache", null, null, null, null, null, 0, "*"]));
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["error_type"], "value_error");

        // A bad-limit list is a value_error (the store's ValueError parity).
        let bad = call("cache_list_entries", json!([path, 30, 500, "diff_cache", null, null, null, null, null, 0, false]));
        assert_eq!(bad["ok"], false);
        assert_eq!(bad["error_type"], "value_error");

        assert_eq!(call("cache_clear", json!([path, 30, 500, true, true, true, true]))["ok"], true);
        assert!(call("cache_get_diff", json!([path, 30, 500, "k"]))["result"].is_null());
        let _ = call("cache_close", json!([path, 30, 500]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stateless_analytics_dispatches_over_the_abi() {
        let dir = std::env::temp_dir().join(format!("idf_cabi_an_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("a.db");
        let path = db.to_str().unwrap();

        // Backend name comes back as a plain string (bundled SQLite fallback in tests).
        assert_eq!(call("analytics_backend", json!([path]))["result"], "sqlite");

        // Record a diagnostics run (diffs arrive as a JSON array of diff-JSON strings) and get a
        // non-empty run id string back.
        let diff = r#"{"old_filename":"a.py","new_filename":"a.py","language":"python",
            "has_semantic_changes":true,"is_style_only":false,"is_fallback":false,
            "changes":[{"change_type":"ADDITION"}],"parse_errors":[],
            "metadata":{"engine_telemetry":{"calls":[{"plugin":"p","function":"process",
            "language":"python","trusted":true,"call_count":1,"fuel_consumed":5000000,
            "total_fuel_consumed":5000000,"input_bytes":100,"input_lines":5}],"fuel_hotspots":[]},
            "diagnostics":{"events":[]}}}"#;
        let run = call("analytics_record_diagnostics_run", json!([path, [diff], "c", ".", "[]", null]));
        assert_eq!(run["ok"], true);
        assert!(run["result"].as_str().is_some_and(|s| !s.is_empty()));

        // A query result is a JSON array; the read-only guard rejects mutations as value_error.
        let langs = call("analytics_fuel_by_language", json!([path, 20]));
        assert_eq!(langs["result"][0]["language"], "python");
        let blocked = call("analytics_query_readonly", json!([path, "DELETE FROM diff_history"]));
        assert_eq!(blocked["ok"], false);
        assert_eq!(blocked["error_type"], "value_error");

        let _ = call("analytics_close", json!([path]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #298: a host-side parse failure (e.g. fuel) on one file is reported structurally and
    /// marks the index partial, while a real move between the other two files is still found.
    #[test]
    fn commit_cross_file_index_reports_unindexed_file_and_keeps_other_moves() {
        let func = |name: &str, line: u64| json!({
            "id": format!("0.{line}"), "node_type": "function_definition", "label": name,
            "position": {"start_line": line, "start_col": 0, "end_line": line + 1, "end_col": 0},
            "children": []
        });
        let module = |children: Vec<Value>| json!({
            "id": "0", "node_type": "module", "label": "",
            "position": {"start_line": 0, "start_col": 0, "end_line": 9, "end_col": 0},
            "children": children
        });
        let files = json!([
            {"old_filename": "pkg/big.py", "new_filename": "pkg/big.py", "language": "python",
             "old_tree": null, "new_tree": null,
             "old_error": "FUEL_EXCEEDED: 100.0M fuel budget exhausted", "new_error": null},
            {"old_filename": "pkg/a.py", "new_filename": "pkg/a.py", "language": "python",
             "old_tree": module(vec![func("moved", 0), func("keep", 3)]),
             "new_tree": module(vec![func("keep", 0)])},
            {"old_filename": "pkg/b.py", "new_filename": "pkg/b.py", "language": "python",
             "old_tree": module(vec![func("other", 0)]),
             "new_tree": module(vec![func("other", 0), func("moved", 3)])},
        ]);
        let env = call("commit_cross_file_index", json!([files.to_string()]));
        assert_eq!(env["ok"], true, "{env}");
        let result = &env["result"];
        assert_eq!(result["cross_file_index_status"], "partial", "{result:#}");
        assert_eq!(result["cross_file_index_complete"], false);
        assert_eq!(result["indexed_file_count"], 2);
        let errors = result["index_errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{result:#}");
        assert_eq!(errors[0]["path"], "pkg/big.py");
        assert_eq!(errors[0]["side"], "old");
        assert_eq!(errors[0]["code"], "fuel_exceeded");
        let moves: Vec<&Value> = result["cross_file_changes"].as_array().unwrap().iter()
            .filter(|c| c["change_type"] == "MOVE_TO_MODULE").collect();
        assert_eq!(moves.len(), 1, "{result:#}");
        assert!(moves[0].to_string().contains("moved"), "{result:#}");

        // Same input with every file indexed: complete, no errors.
        let mut clean = files.clone();
        clean[0] = json!({"old_filename": "pkg/big.py", "new_filename": "pkg/big.py",
            "language": "python", "old_tree": module(vec![func("f0", 0)]),
            "new_tree": module(vec![func("f0", 0)])});
        let env = call("commit_cross_file_index", json!([clean.to_string()]));
        assert_eq!(env["result"]["cross_file_index_status"], "complete", "{env}");
        assert_eq!(env["result"]["cross_file_index_complete"], true);
        assert_eq!(env["result"]["index_errors"], json!([]));
        assert_eq!(env["result"]["indexed_file_count"], 3);

        // An error-envelope tree is a malformed_tree index error, never a silent omission.
        let mut malformed = clean.clone();
        malformed[0]["new_tree"] = json!({"error": "boom"});
        let env = call("commit_cross_file_index", json!([malformed.to_string()]));
        assert_eq!(env["result"]["cross_file_index_status"], "partial", "{env}");
        assert_eq!(env["result"]["index_errors"][0]["code"], "malformed_tree");
        assert_eq!(env["result"]["index_errors"][0]["side"], "new");
        // Malformed request shapes stay error envelopes.
        assert_eq!(call("commit_cross_file_index", json!(["{}"]))["ok"], false);
        assert_eq!(call("commit_cross_file_index", json!([r#"[{"language":"python"}]"#]))["ok"], false);
    }

    #[test]
    fn index_and_value_helpers_dispatch() {
        // Certified-language predicate marshals a bool result.
        assert_eq!(call("supports_language", json!(["python"]))["result"], true);
        assert_eq!(call("supports_language", json!(["go"]))["result"], false);
        // Index-engine tables over an empty file set: a valid, non-error result.
        let env = call("build_symbol_table", json!(["[]"]));
        assert_eq!(env["ok"], true);
        let env = call("diff_symbol_tables", json!(["{}", "{}"]));
        assert_eq!(env["ok"], true);
        // The value-helper shape: a non-JSON request_json is a clean error envelope, not a panic.
        let env = call("apply_invariances", json!(["not json"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("request JSON"));
        // A well-formed (if minimal) request dispatches to the engine and returns an envelope.
        assert!(call("scope_trails", json!(["{}"]))["ok"].is_boolean());
    }

    #[test]
    fn apply_invariances_abi_preserves_parent_with_unrelated_identifier_delta() {
        let leaf = |id: &str, node_type: &str, label: &str, start: u32, end: u32| {
            json!({"id":id,"node_type":node_type,"label":label,"structural_hash":label,
                "position":{"start_line":0,"start_col":start,"end_line":0,"end_col":end},"children":[]})
        };
        let parent = |literal: Value, name: Value, end_col: u32| {
            json!({"id":"root","node_type":"function_definition","label":"function",
                "structural_hash":"parent","position":{"start_line":0,"start_col":0,"end_line":0,"end_col":end_col},
                "children":[literal,name]})
        };
        let result = |request: Value| {
            let env = call("apply_invariances", json!([request.to_string()]));
            assert_eq!(env["ok"], true, "{env}");
            match &env["result"] {
                Value::String(encoded) => serde_json::from_str(encoded).unwrap(),
                value => value.clone(),
            }
        };
        for language in ["python", "javascript", "typescript", "tsx", "csharp"] {
            let old_parent = parent(
                leaf("number", "integer", "10", 0, 2),
                leaf("name", "identifier", "safe", 3, 7),
                7,
            );
            let new_parent = parent(
                leaf("number", "integer", "0xa", 0, 3),
                leaf("name", "identifier", "danger", 4, 10),
                10,
            );
            let change = json!({"change_type":"MODIFICATION","old_node":old_parent,"new_node":new_parent});
            let request = json!({"language":language,"old_source":"10 safe","new_source":"0xa danger",
                "old_tree":old_parent,"new_tree":new_parent,"changes":[change]});
            let output = result(request);
            assert_eq!(output["changes"].as_array().unwrap().len(), 1, "{language}");
            assert_eq!(output["change_groups"], json!([]), "{language}");
        }
        for language in ["python", "javascript", "typescript", "tsx"] {
            let old_parent = parent(
                leaf("string", "string", "'x'", 0, 3),
                leaf("name", "identifier", "safe", 4, 8),
                8,
            );
            let new_parent = parent(
                leaf("string", "string", "\"x\"", 0, 3),
                leaf("name", "identifier", "danger", 4, 10),
                10,
            );
            let change = json!({"change_type":"MODIFICATION","old_node":old_parent,"new_node":new_parent});
            let request = json!({"language":language,"old_source":"'x' safe","new_source":"\"x\" danger",
                "old_tree":old_parent,"new_tree":new_parent,"changes":[change]});
            let output = result(request);
            assert_eq!(output["changes"].as_array().unwrap().len(), 1, "{language}");
            assert_eq!(output["change_groups"], json!([]), "{language}");
        }
    }

    #[test]
    fn diff_family_dispatches_over_the_abi() {
        let tree = r#"{"id":"m","node_type":"module","label":"m",
            "position":{"start_line":0,"start_col":0,"end_line":9,"end_col":0},
            "structural_hash":"h","children":[]}"#;
        // A well-formed tree pair diffs to a complete result.
        let env = call(
            "diff_semantic_tree",
            json!([tree, tree, "a.py", "a.py", "python", "{}"]),
        );
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"]["status"], "complete");
        // The python-gated variant scaffolds on a non-python language rather than diffing.
        let env = call(
            "diff_python_semantic_tree",
            json!([tree, tree, "a.go", "a.go", "go", "{}"]),
        );
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"]["reason"], "unsupported language");
        // enrich_node_facts round-trips a tree; a malformed guardrail request is a clean error.
        assert_eq!(call("enrich_node_facts", json!([tree]))["ok"], true);
        let env = call("evaluate_guardrail_rules", json!(["not json"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("request"));
    }

    #[test]
    fn cache_keys_dispatch_and_match_the_reference() {
        // Same length-prefixed SHA-256 the python `_make_key` produces (cache/store.py parity).
        assert_eq!(
            call("cache_parse_key", json!(["cst", "python", "abc123"]))["result"],
            "16a26c3a8bfb24c6f9ee9175b206419c4daf70aed70a974fc4b9c77aa32ec400"
        );
        // Variadic form takes a JSON array of parts; deterministic + order-sensitive.
        let a = call("cache_make_key", json!([["a", "b"]]));
        assert_eq!(a["ok"], true);
        assert_ne!(
            a["result"],
            call("cache_make_key", json!([["b", "a"]]))["result"]
        );
    }

    #[test]
    fn parse_to_tree_dispatches_and_surfaces_errors() {
        // An unresolvable extension (empty wasm_dir -> no manifest) is a clean error envelope,
        // not a panic. (A successful parse is covered end-to-end by the CLI's index command.)
        let env = call("parse_to_tree", json!(["x.unknownext", "content", "{}", ""]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("no bundled parser"));
    }

    #[test]
    fn cst_diff_and_markdown_review_dispatch() {
        // diff_python_cst surfaces a clean error envelope on malformed CST JSON (no valid tree).
        let env = call(
            "diff_python_cst",
            json!(["not a cst", "not a cst", "a.py", "a.py", "{}"]),
        );
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("CST JSON"));
        // markdown_section_review is infallible and reports `used` over the ABI.
        let env = call(
            "markdown_section_review",
            json!(["# A\n\nbody\n", "# A\n\nbody\n"]),
        );
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"]["used"], true);
    }

    #[test]
    fn text_review_and_content_sniffing_dispatch() {
        // Raw-source stub: identical content is a complete no-change result.
        let env = call("diff_python", json!(["x=1", "x=1", "a.py", "a.py"]));
        assert_eq!(env["ok"], true);
        // Generic text review over a simple line change (raw_change_count as the 3rd arg).
        let env = call("generic_text_review", json!(["a\nb\n", "a\nc\n", 2]));
        assert_eq!(env["ok"], true);
        assert!(env["result"]["used"].is_boolean());
        // Content sniffing: PNG magic bytes as a JSON byte array -> an image content type.
        let env = call(
            "detect_content_type",
            json!([[137, 80, 78, 71, 13, 10, 26, 10]]),
        );
        assert_eq!(env["ok"], true);
        assert!(env["result"].is_object());
    }

    #[test]
    fn parser_availability_envelope() {
        let result = call("parser_availability", json!(["powershell", "deploy.ps1", "Windows", "ARM64"]));
        assert_eq!(result["ok"], true);
        assert!(result["result"]["reason"].as_str().unwrap().contains("aborts the process"));
        assert_eq!(result["result"]["unavailable"][0], "powershell");
        assert!(call("parser_availability", json!(["powershell", "deploy.ps1", "Darwin", "arm64"]))["result"]["reason"].is_null());
        // Exact vetted PowerShell bytes are accepted only by the digest-aware
        // API under pinned metered Wasmtime 48.0.7. Unknown bytes still fail closed.
        let vetted = crate::parser_availability::METERED_WASMTIME_48_POWERSHELL_WINDOWS_ARM64_SHA256;
        let candidate = call("parser_availability_with_digest", json!(["powershell", "deploy.ps1", "Windows", "arm64", vetted]));
        assert_eq!(candidate["ok"], true);
        assert!(candidate["result"]["reason"].is_null());
        assert!(candidate["result"]["unavailable"].is_null());
        let deny = call("parser_availability_with_digest", json!(["powershell", "deploy.ps1", "Windows", "arm64", ""]));
        assert_eq!(deny["ok"], true);
        assert_eq!(deny["result"]["unavailable"][0], "powershell");
        let legacy_sha = "db4db1515d13b3f452057d0a6c3c659ae9b3b484ef3cb572c7a19d670981c30a";
        let old = call("parser_availability_with_digest", json!(["powershell", "deploy.ps1", "Windows", "arm64", legacy_sha]));
        assert_eq!(old["result"]["unavailable"][0], "powershell");
        // Original four-argument API retains a strict refusal for unknown bytes.
        assert!(call("parser_availability", json!(["powershell", "deploy.ps1", "Windows", "arm64"]))["result"]["reason"].is_string());
        // Partial arguments never manufacture an 'allowed' result.
        assert_eq!(call("parser_availability_with_digest", json!(["powershell", "deploy.ps1", "Windows", "arm64"]))["ok"], false);
        let protected = call("parser_component_availability", json!(["powershell_parser.wasm", "Windows", "arm64", ""]));
        assert_eq!(protected["result"]["reason"].is_string(), true);
        let vetted_component = call("parser_component_availability", json!(["powershell_parser.wasm", "Windows", "arm64", vetted]));
        assert!(vetted_component["result"]["reason"].is_null());
        let non_powershell = call("parser_component_availability", json!(["python_parser.wasm", "Windows", "arm64", ""]));
        assert!(non_powershell["result"]["reason"].is_null());
        assert_eq!(call("parser_component_availability", json!(["powershell_parser.wasm", "Windows", "arm64"]))["ok"], false);
    }

    #[test]
    fn parser_shortlist_envelope() {
        let request = json!({"entries":[{"id":"python","languages":["python"],"extensions":[".py"]}],"query":{"filename":"x.py"}}).to_string();
        let env = call("parser_candidate_shortlist", json!([request]));
        assert_eq!(env["ok"], true); assert_eq!(env["result"], json!([0]));
        let invalid = json!({"entries":[{"id":""}],"query":{}}).to_string();
        assert_eq!(call("parser_candidate_shortlist", json!([invalid]))["ok"], false);
    }

    #[test]
    fn ignore_rules_envelope() {
        let request = json!({"files":[{"directory":"","content":"*.log\n"}],"paths":[{"path":"a.log"},{"path":"a.py"}]}).to_string();
        let env = call("match_ignore_rules", json!([request]));
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"], json!([true, false]));
        let invalid = json!({"files":[],"paths":[{"path":"../escape"}]}).to_string();
        assert_eq!(call("match_ignore_rules", json!([invalid]))["ok"], false);
    }


    #[test]
    fn unsupported_diff_options_fail_instead_of_being_ignored() {
        let tree = r#"{"id":"m","node_type":"module","label":"m",
            "position":{"start_line":0,"start_col":0,"end_line":0,"end_col":1},
            "structural_hash":"h","children":[]}"#;
        for (key, value) in [
            ("ignore_style", json!(false)), ("ignoreStyle", json!(false)),
            ("detect_refactorings", json!(false)), ("detectRefactorings", json!(false)),
            ("leaf_text_diff", json!(false)), ("leafTextDiff", json!(false)),
            ("approx_move_threshold", json!(0.8)), ("approxMoveThreshold", json!(0.8)),
            ("extra_trivia_types", json!(["identifier"])), ("extraTriviaTypes", json!(["identifier"])),
            ("ignore_style", json!("true")), ("approx_move_threshold", json!(null)),
            ("extra_trivia_types", json!("")),
        ] {
            let config = json!({key: value});
            let result = call("finalize_review", json!([tree, tree, "a", "b", "python", config.to_string()]));
            assert_eq!(result["ok"], false, "{key}: {result}");
            assert_eq!(result["error_type"], "value_error", "{result}");
            assert!(result["error"].as_str().unwrap().contains(key), "{result}");
            let declined = call("diff_python_semantic_tree",
                json!([tree, tree, "a.go", "a.go", "go", config.to_string()]));
            assert_eq!(declined["ok"], false, "{declined}");
            let legacy = call("diff_python_sources_stage11",
                json!(["a", "b", "a.py", "a.py", "", config.to_string()]));
            assert_eq!(legacy["ok"], false, "{legacy}");
            assert!(legacy["error"].as_str().unwrap().contains(key), "{legacy}");
            // Empty work and unsupported-language early exits must enforce the same contract.
            for handler in ["diff_batch", "diff_batch_commit_json"] {
                let request = json!({"files": [], "config": config}).to_string();
                let result = call(handler, json!([request]));
                assert_eq!(result["ok"], false, "{handler}: {result}");
                assert!(result["error"].as_str().unwrap().contains(key), "{result}");
            }
            let request = json!({"language": "js", "config": config}).to_string();
            assert_eq!(call("finalize_stage11", json!([request]))["ok"], false);
        }
        for config in [
            json!({}),
            json!({"ignore_style":true,"detect_refactorings":true,"leaf_text_diff":true,
                "approx_move_threshold":0.4,"extra_trivia_types":[]}),
            json!({"ignoreStyle":true,"detectRefactorings":true,"leafTextDiff":true,
                "approxMoveThreshold":0.4,"extraTriviaTypes":[]}),
        ] {
            let result = call("finalize_review", json!([tree, tree, "a", "b", "python", config.to_string()]));
            assert_eq!(result["ok"], true, "{result}");
        }
        // A default snake-case value must not hide an unsupported alias.
        let config = r#"{"ignore_style":true,"ignoreStyle":false}"#;
        assert_eq!(call("finalize_review", json!([tree,tree,"a","b","python",config]))["ok"], false);
    }

    #[test]
    fn invalid_diff_configuration_never_becomes_default_success() {
        let tree = r#"{"id":"m","node_type":"module","label":"m",
            "position":{"start_line":0,"start_col":0,"end_line":0,"end_col":1},
            "structural_hash":"h","children":[]}"#;
        for config in ["{broken", "[]", "null", "true", r#"{"min_height":"2"}"#,
            r#"{"max_nodes":-1}"#, r#"{"min_similarity":2}"#,
            r#"{"collect_trace":"false"}"#, r#"{"pluginFuel":null}"#] {
            let result = call("finalize_review", json!([tree, tree, "a", "b", "python", config]));
            assert_eq!(result["ok"], false, "invalid config {config}: {result}");
            assert!(result["error"].as_str().unwrap().contains("config"));
        }
        for config in ["{}", "", "  ", r#"{"minHeight":2,"minSimilarity":0.5,"collect_trace":false}"#] {
            let result = call("finalize_review", json!([tree, tree, "a", "b", "python", config]));
            assert_eq!(result["ok"], true, "valid config {config}: {result}");
        }
        // Unsupported-language declines still reject malformed configuration.
        let request = json!({"language":"js", "config":[]}).to_string();
        assert_eq!(call("finalize_stage11", json!([request]))["ok"], false);
        // Missing parser manifests must not hide malformed live-review settings.
        let result = call("live_diff_contents", json!([".", "x.py", "a=1", "a=2", "[]", ""]));
        assert_eq!(result["ok"], false, "{result}");
        assert!(result["error"].as_str().unwrap().contains("config"));
        // Reusing the validated fallback flag must preserve valid unchanged batches.
        for parallel in [false, true] {
            let file = json!({"old_filename":"x.py","new_filename":"x.py", "language":"python",
                "old_source":"x=1", "new_source":"x=1"});
            let request = json!({"files":[file.clone(),file], "python_parser_backend":"native",
                "parallel":parallel, "config":{"fallback_to_token_diff":false}}).to_string();
            let result = call("diff_batch", json!([request]));
            assert_eq!(result["ok"], true, "{result}");
            assert_eq!(result["result"]["status"], "complete", "{result}");
        }
        // An empty batch cannot bypass validation and manufacture empty success.
        for config in [json!([]), Value::Null, json!({"maxNodes":"bad"})] {
            let request = json!({"files":[],"config":config}).to_string();
            for handler in ["diff_batch", "diff_batch_commit_json"] {
                let result = call(handler, json!([request]));
                assert_eq!(result["ok"], false, "{handler}: {result}");
            }
        }
    }

    #[test]
    fn review_and_enrichment_seams_dispatch() {
        let tree = r#"{"id":"m","node_type":"module","label":"m",
            "position":{"start_line":0,"start_col":0,"end_line":9,"end_col":0},
            "structural_hash":"h","children":[]}"#;
        // finalize_review over a well-formed tree pair.
        let env = call(
            "finalize_review",
            json!([tree, tree, "", "", "python", "{}"]),
        );
        assert_eq!(env["ok"], true);
        assert_eq!(call("enrich_literal_labels", json!([tree, ""]))["ok"], true);
        let equivalent = call("review_trees_equivalent", json!([tree, tree]));
        assert_eq!(equivalent["ok"], true);
        assert_eq!(equivalent["result"], true);
        // profile-label enrichment (optional identity_fields defaulting to null) round-trips.
        assert_eq!(
            call("enrich_profile_labels", json!([tree, "", "json", null]))["ok"],
            true
        );
        // guardrail semantic-path index for a non-guardrail language is an empty object.
        let env = call("guardrail_semantic_paths", json!([tree, "python"]));
        assert_eq!(env["ok"], true);
        assert!(env["result"].is_object());
        // registering an empty XML-dialect set replaces with zero dialects.
        assert_eq!(call("register_user_xml_dialects", json!([[]]))["result"], 0);
    }

    #[test]
    fn literal_enrichment_preserves_physical_lines_and_value_whitespace() {
        let source = "a=\"\u{2028}\"; b=\" target \"\r\n";
        let tree = json!({"id":"s", "node_type":"string", "label":"string",
            "position":{"start_line":0,"start_col":11,"end_line":0,"end_col":21},
            "structural_hash":"h","children":[]});
        let result = call("enrich_literal_labels", json!([tree.to_string(), source]));
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["result"]["label"], " target ");
        let mut changed = tree.clone();
        changed["label"] = json!("a  b");
        let mut original = tree;
        original["label"] = json!("a b");
        let eq = call("review_trees_equivalent", json!([original.to_string(), changed.to_string()]));
        assert_eq!(eq["result"], false, "{eq}");
    }

    #[test]
    fn asset_diff_dispatches_and_surfaces_errors() {
        // Malformed options JSON is a clean error envelope from the shared impl (no image I/O).
        let env = call(
            "diff_asset_image",
            json!(["a.png", "b.png", "/out", "not json"]),
        );
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("options JSON"));
        // The single-path git variant is reachable by name and rejects a non-image path before
        // it touches git — the editor's per-file asset request lands here.
        let env = call(
            "diff_git_asset_path",
            json!(["/repo", "HEAD", "", "src/main.rs", "/out", "{}"]),
        );
        assert_eq!(env["ok"], false);
        assert!(env["error"]
            .as_str()
            .unwrap()
            .contains("not a perceptually comparable image path"));
    }

    #[test]
    fn rename_check_dispatches_as_a_protocol_response() {
        let request = json!({"op": "rename_check", "old_name": "total", "new_name": "subtotal",
            "references": {"found": 2, "includes_declaration": true},
            "places": [{"definitions": ["function total() {"]}, {}]});
        let env = call("live_handle_request", json!(["", "HEAD", request.to_string(), 5]));
        assert_eq!(env["ok"], true, "{env}");
        let response = match &env["result"] {
            Value::String(text) => serde_json::from_str(text).unwrap(),
            other => other.clone(),
        };
        assert_eq!((&response["seq"], &response["ok"]), (&json!(5), &json!(true)));
        assert_eq!(response["result"]["places"], json!(["other_symbol", "unconfirmed"]));
        let env = call("live_handle_request", json!(["", "HEAD", "{\"op\": \"rename_check\"}", 6]));
        assert!(env.to_string().contains("invalid_request"), "{env}");
    }

    #[test]
    fn mcp_answer_dispatches() {
        let env = call("mcp_answer", json!([r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, ".", ""]));
        assert_eq!(env["result"], json!({"jsonrpc": "2.0", "id": 1, "result": {}}).to_string(), "{env}");
        let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert_eq!(call("mcp_answer", json!([note, ".", ""])), json!({"ok": true, "result": null}));
        assert_eq!(call("mcp_answer", json!([]))["ok"], false);
    }

    #[test]
    fn impact_graph_dispatches() {
        let request = json!({"changes": [{"file": "a.py", "name": "f", "change": "deleted"}],
            "files": [{"path": "a.py", "source": ""}, {"path": "b.py", "source": "from a import f\n"}]});
        let env = call("impact_graph", json!([request.to_string()]));
        assert_eq!(env["ok"], true, "{env}");
        assert!(env.to_string().contains("import_statement"), "{env}");
        assert_eq!(call("impact_graph", json!(["{}"]))["ok"], false);
        assert_eq!(call("impact_review", json!(["/no/such/repo", "HEAD", ""]))["ok"], false);
    }

    #[test]
    fn registry_validators_dispatch_over_the_abi() {
        // A clean ref passes -> null result; a traversal ref is a #88 guard error.
        assert!(call("validate_registry_ref", json!(["main", false]))["result"].is_null());
        let env = call("validate_registry_ref", json!(["../etc/passwd", false]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("Unsafe registry ref"));
        // strict mode (default false when the slot is null) requires a full commit SHA.
        let env = call("validate_registry_ref", json!(["main", true]));
        assert_eq!(env["ok"], false);
        // dep-hashes: a well-formed, self-covered pinning yields an empty error list.
        let env = call(
            "validate_dep_hashes",
            json!([[["intentumdiff-foo==1.0.0", format!("sha256:{}", "a".repeat(64))]], [], "intentumdiff-foo", null]),
        );
        assert_eq!(env["ok"], true);
        assert_eq!(env["result"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn vcs_backend_ops_dispatch_over_the_abi() {
        let env = call("p4_policy_path", json!(["/repo", "//depot/... "]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("exact depot file"));
        // An unknown VCS is a clean error envelope from the ported impl (no git/hg/svn/p4 needed).
        let env = call("vcs_backend_resolve_root", json!(["mercurialish", "/repo"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("resolve_root not yet ported"));
        // get_blob's argument-injection guard rejects a ref starting with '-' before any
        // subprocess runs (an absent-but-valid ref would instead yield empty content, not an error).
        let env = call("vcs_backend_get_blob", json!(["git", "/repo", "f", "--upload-pack=x", null]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("argument-injection"));
        // merge_base for an unsupported VCS surfaces its ported message.
        let env = call("vcs_backend_merge_base", json!(["svn", "/repo", "a", "b"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("merge_base not supported"));
    }

    #[test]
    fn git_read_ops_dispatch_and_surface_errors() {
        // Missing positional args are rejected with a message naming the slot — deterministic,
        // no git binary or repo required.
        let env = call("changed_sources", json!(["/some/repo"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().unwrap().contains("old_ref"));
        // A path that is not a git work tree surfaces an error envelope, never a panic (whether
        // git is absent or the path is simply not a repo, the outcome is a clean ok:false).
        let env = call("git_repo_toplevel", json!(["/no/such/repo/anywhere"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().is_some());
        // A not-a-repo error is `value_error` (matches the pyo3 wrapper's ValueError), NOT a
        // not-found — the ref itself is unresolvable.
        let env = call(
            "git_source_content",
            json!(["/no/such/repo", "f.py", "HEAD~1", "HEAD"]),
        );
        assert_eq!(env["ok"], false);
        assert_eq!(env["error_type"], "value_error");
        // A missing arg on a content reader is also value_error, never a crash.
        let env = call("git_source_content", json!(["/repo"]));
        assert_eq!(env["ok"], false);
        assert_eq!(env["error_type"], "value_error");
    }

    /// Create a throwaway git repo with one committed file; None if git is unavailable (skip).
    fn temp_git_repo(file: &str, content: &str) -> Option<std::path::PathBuf> {
        use std::process::Command;
        let dir = std::env::temp_dir().join(format!("idf_cabi_gs_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).ok()?;
        let run = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        run(&["init"])?;
        run(&["config", "user.email", "t@example.com"])?;
        run(&["config", "user.name", "T"])?;
        std::fs::write(dir.join(file), content).ok()?;
        run(&["add", file])?;
        run(&["commit", "-m", "init"])?;
        Some(dir)
    }

    #[test]
    fn git_content_reader_absent_path_is_not_found() {
        let Some(dir) = temp_git_repo("present.py", "x = 1\n") else {
            return; // git unavailable — skip
        };
        let path = dir.to_str().unwrap();
        // A file absent at HEAD -> the reader returns NotFound -> the envelope carries not_found
        // (the ctypes binding re-raises FileNotFoundError from it).
        let env = call(
            "working_tree_source_content",
            json!([path, "absent.py", "HEAD"]),
        );
        assert_eq!(env["ok"], false, "{env}");
        assert_eq!(env["error_type"], "not_found", "{env}");
        assert!(env["error"].as_str().unwrap().contains("not found"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_batch_dispatches_and_surfaces_errors() {
        // A malformed batch request is an error envelope, not a panic.
        let env = call("diff_batch", json!(["not a valid request"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().is_some());
    }

    #[test]
    fn certified_commit_fast_path_marshals_the_tuple() {
        // The commit fast path returns (control, commit-diff bytes); a malformed request still
        // surfaces a clean error envelope rather than panicking across the boundary.
        let env = call("diff_batch_commit_json", json!(["not a valid request"]));
        assert_eq!(env["ok"], false);
        assert!(env["error"].as_str().is_some());
        let env = call("diff_working_tree_python_commit_json", json!(["{}"]));
        // An empty request is either a structured {control, commit_diff_json} result or a clean
        // error — never a panic; in both cases the envelope is well-formed.
        assert!(env["ok"].is_boolean());
        if env["ok"] == true {
            assert!(env["result"].get("control").is_some());
        }
    }

    #[test]
    fn null_args_are_rejected_without_crashing() {
        let name = CString::new("version").unwrap();
        let ptr = unsafe { intentumdiff_call(name.as_ptr(), std::ptr::null()) };
        let out = unsafe { CStr::from_ptr(ptr).to_str().unwrap().to_owned() };
        unsafe { intentumdiff_free(ptr) };
        let env: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(env["ok"], false);
        // A NULL/malformed call at the FFI boundary is classified bad_request.
        assert_eq!(env["error_type"], "bad_request");
    }
}

#[cfg(test)]
mod markdown_migration_tests {
    use super::*;
    #[test]
    fn native_generic_markdown_reconciles_heading_rename() {
        let diff=crate::native_generic_text_diff("generic","# Old\nsame\n","# New\nsame\n","a.md","a.md").unwrap();
        assert!(diff["changes"].as_array().unwrap().iter().any(|c|c["description"].as_str().unwrap_or("").starts_with("Rename Markdown section")),"{diff}");
    }
    #[test]
    fn fenced_examples_are_not_document_sections() {
        assert!(crate::markdown_sections("```\n# Not a section\nvalue\n```\n","old").is_empty());
    }
}

#[cfg(test)]
mod migration_corpus {
    use super::*;
    #[test]
    fn shared_markdown_output_validity_corpus() {
        let cases:Value=serde_json::from_str(include_str!("../../../tests/fixtures/migration/markdown.json")).unwrap();
        for case in cases.as_array().unwrap(){
            let args=json!([case["old"],case["new"],"doc.md","doc.md"]);
            let env:Value=serde_json::from_str(&dispatch("review_text",args.as_array().unwrap())).unwrap();
            assert_eq!(env["ok"],true,"{}: {env}",case["id"]);
            let diff=&env["result"];let changes=diff["changes"].as_array().unwrap();
            let labels:Vec<&str>=changes.iter().flat_map(|c|[c["old_node"]["label"].as_str(),c["new_node"]["label"].as_str()]).flatten().collect();
            for required in case["required_labels"].as_array().unwrap(){assert!(labels.contains(&required.as_str().unwrap()),"{} missing {required}: {diff}",case["id"]);}
            if let Some(count)=case["exact_changes"].as_u64(){assert_eq!(changes.len() as u64,count,"{}",case["id"]);}
            if let Some(count)=case["moves"].as_u64(){assert_eq!(changes.iter().filter(|c|c["change_type"]=="MOVE").count() as u64,count,"{}",case["id"]);}
            assert_eq!(diff["has_semantic_changes"],true);assert_eq!(diff["is_style_only"],false);
            if let Some(columns) = case["end_columns"].as_array() {
                assert_eq!(changes[0]["old_node"]["position"]["end_col"], columns[0]);
                assert_eq!(changes[0]["new_node"]["position"]["end_col"], columns[1]);
            }
            if case["forbid_ignored_style"] == true { assert!(diff["metadata"].get("ignored_style_changes").is_none(), "{diff}"); }
            if let Some(forbidden) = case["forbidden_group_kinds"].as_array() {
                for group in diff["change_groups"].as_array().unwrap() { assert!(!forbidden.contains(&group["kind"]), "{diff}"); }
            }

            for group in diff["change_groups"].as_array().unwrap(){for index in group["raw_change_indices"].as_array().unwrap(){assert!(index.as_u64().unwrap()<(changes.len() as u64));}}
        }
    }
}
