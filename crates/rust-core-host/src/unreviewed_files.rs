//! A changed file that cannot be reviewed does not stop the review of the others.
//!
//! The file keeps its place in the review, marked `not_reviewed`, and the review's `parse_errors`
//! say why. Only what comes from the file itself is handled here: a parser that gives up on it, a
//! tree the engine cannot use, a size over the limit, or bytes that are not UTF-8. A parser that
//! is missing or a bad configuration affects every file, and still fails the review.
use crate::source_fallback::{source_fallback_diff_impl, MAX_SOURCE, NOT_REVIEWED};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// `metadata.fallback_reason` of a file served from here.
const REASON: &str = "file_not_reviewable";

/// What the engine says when one file is at fault, by how it starts. Everything else is taken to
/// concern the whole review.
const FILE_FAULTS: &[&str] = &[
    crate::SIZE_LIMIT_MARKER,
    crate::live_server::PLUGIN_ERROR_PREFIX,
    "call parser process for ",
    "deep tree: ",
    "the syntax tree nests ",
    "literal enrich (",
    "profile enrich (",
    "finalize: ",
    "finalize declined: ",
];

/// A changed file whose bytes are not text the engine can read.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Undecoded {
    pub(crate) reason: String,
    /// `old` or `new`: the first side that could not be read.
    pub(crate) side: String,
    pub(crate) lifecycle: String,
    /// Both sides hold the same bytes, as in a rename.
    pub(crate) same: bool,
}

/// Both sides as text, or why one of them is not. `None` when *decode* says a side is binary.
/// The text of an undecoded file has replacement characters: it may only be used to tell which
/// language the file is in, never shown or compared.
pub(crate) fn decode_sides(
    (old, old_path): (&[u8], &str),
    (new, new_path): (&[u8], &str),
    decode: impl Fn(&[u8], &str) -> Result<Option<String>, String>,
) -> Option<(String, String, Option<Undecoded>)> {
    let (side, reason) = match (decode(old, old_path), decode(new, new_path)) {
        (Ok(None), _) | (_, Ok(None)) => return None,
        (Ok(Some(old)), Ok(Some(new))) => return Some((old, new, None)),
        (Err(reason), _) => ("old", reason),
        (_, Err(reason)) => ("new", reason),
    };
    let lifecycle = match (old.is_empty(), new.is_empty()) {
        (true, false) => "added",
        (false, true) => "deleted",
        _ => "modified",
    };
    let undecoded = Undecoded { reason, side: side.into(), lifecycle: lifecycle.into(), same: old == new };
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Some((text(old), text(new), Some(undecoded)))
}

/// The engine's reason in one line, when it is about this file and not about the whole review.
pub(crate) fn file_fault(reason: &str) -> Option<String> {
    if !FILE_FAULTS.iter().any(|start| reason.starts_with(start)) {
        return None;
    }
    // A parser that stopped gives its call stack before the cause.
    let said = match reason.split_once("error while executing at wasm backtrace:") {
        Some((call, stack)) => format!("{call}{}", stack.rsplit_once(">: ").map_or("the parser stopped", |(_, cause)| cause)),
        None => reason.to_owned(),
    };
    Some(said.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The entry of a file that was read but not reviewed: its text comparison, or no comparison when
/// it is too large for one.
pub(crate) fn unreviewed(old: &str, new: &str, old_path: &str, new_path: &str, language: &str, reason: &str)
    -> Result<Value, String>
{
    let lifecycle = crate::infer_file_lifecycle(None, old, new, None);
    if old.len().max(new.len()) > MAX_SOURCE {
        return without_comparison(old_path, new_path, language, reason, lifecycle, old == new);
    }
    let mut diff = source_fallback_diff_impl(old, new, old_path, new_path, language, REASON)?;
    crate::apply_file_lifecycle_to_diff(&mut diff, lifecycle, Some((old, new)));
    mark(&mut diff, reason);
    Ok(diff)
}

/// The entry of a file whose bytes are not text.
pub(crate) fn undecoded(file: &Undecoded, old_path: &str, new_path: &str, language: &str) -> Result<Value, String> {
    without_comparison(old_path, new_path, language, &file.reason, &file.lifecycle, file.same)
}

/// Nothing of the content is in this entry, so it must not read as a file without changes.
fn without_comparison(old_path: &str, new_path: &str, language: &str, reason: &str, lifecycle: &str, same: bool)
    -> Result<Value, String>
{
    let mut diff = source_fallback_diff_impl("", "", old_path, new_path, language, REASON)?;
    crate::apply_file_lifecycle_to_diff(&mut diff, lifecycle, None);
    mark(&mut diff, reason);
    if let Some(metadata) = diff["metadata"].as_object_mut() {
        metadata.remove("source_ranges");
    }
    if !same {
        diff["has_semantic_changes"] = json!(true);
        crate::completeness::attach_unexplained(&mut diff);
    }
    Ok(diff)
}

fn mark(diff: &mut Value, reason: &str) {
    diff["parse_errors"] = json!([reason]);
    diff["metadata"]["review_status"] = json!(NOT_REVIEWED);
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "unreviewed_files_tests.rs"]
mod tests;
