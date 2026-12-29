//! Review many files as one change without git (#345).
//!
//! The files come from two folders ([`review_trees_impl`]) or from a list the caller made from
//! its own version control ([`review_file_pairs_impl`]). The review is the one a git change gets,
//! moves between files included.

use crate::git_source::decode_changed_source;
use crate::unreviewed_files::decode_sides;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One changed file. `old` and `new` say where its two versions are on disk; null is a file that
/// is not there on that side. The paths are the names to report.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePair {
    #[serde(default)]
    old_path: Option<String>,
    #[serde(default)]
    new_path: Option<String>,
    old: Option<String>,
    new: Option<String>,
}

/// Version control's own folders. They are not part of the project a snapshot holds.
const VERSION_CONTROL_FOLDERS: &[&str] = &[".git", ".hg", ".svn", ".jj"];

/// Review the files listed in *pairs_json*, in that order:
/// `[{"old_path", "new_path", "old": <file on disk or null>, "new": <file on disk or null>}]`.
/// One path may be left out when the file kept its name. The answer is the one
/// `live_handle_review` gives, with a listed file that is not text in `metadata.binary_files`.
pub fn review_file_pairs_impl(
    pairs_json: &str,
    policy_root: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    let pairs: Vec<FilePair> =
        serde_json::from_str(pairs_json).map_err(|e| format!("invalid list of file pairs: {e}"))?;
    let mut sides = Vec::with_capacity(pairs.len());
    for (index, pair) in pairs.into_iter().enumerate() {
        let named = |path: Option<String>| path.filter(|p| !p.is_empty());
        let (old_path, new_path) = match (named(pair.old_path), named(pair.new_path)) {
            (Some(old), Some(new)) => (old, new),
            (Some(path), None) | (None, Some(path)) => (path.clone(), path),
            (None, None) => return Err(format!("file pair {index} has neither old_path nor new_path")),
        };
        if pair.old.is_none() && pair.new.is_none() {
            return Err(format!("file pair {index} ({new_path}) has neither an old nor a new version"));
        }
        let read = |file: Option<String>| -> Result<Vec<u8>, String> {
            file.map_or(Ok(Vec::new()), |file| std::fs::read(&file).map_err(|e| format!("read {file}: {e}")))
        };
        sides.push((read(pair.old)?, read(pair.new)?, old_path, new_path));
    }
    review(sides, policy_root, "old", "new", config_json, wasm_dir)
}

/// Review every file that differs between two folders. A file that only changed its name is
/// reported as renamed. Links are not followed, and version control's own folders are left out;
/// nothing else is, because a folder does not say what its project ignores.
pub fn review_trees_impl(
    old_dir: &str,
    new_dir: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    let (old_files, new_files) = (files_in(Path::new(old_dir))?, files_in(Path::new(new_dir))?);
    let read = |root: &str, path: &str| {
        let file = Path::new(root).join(path);
        std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))
    };
    let mut sides = Vec::new();
    let mut gone: BTreeMap<Vec<u8>, Vec<String>> = BTreeMap::new();
    let mut come: BTreeMap<Vec<u8>, Vec<String>> = BTreeMap::new();
    for path in old_files.union(&new_files) {
        match (old_files.contains(path), new_files.contains(path)) {
            (true, true) => {
                let (old, new) = (read(old_dir, path)?, read(new_dir, path)?);
                if old != new {
                    sides.push((old, new, path.clone(), path.clone()));
                }
            }
            (true, false) => gone.entry(read(old_dir, path)?).or_default().push(path.clone()),
            _ => come.entry(read(new_dir, path)?).or_default().push(path.clone()),
        }
    }
    for (content, old_paths) in gone {
        // With several files of the same content, or none, there is no telling which became which.
        let renamed = come.get(&content).filter(|new| new.len() == 1 && old_paths.len() == 1 && !content.is_empty());
        if let Some(new_paths) = renamed.cloned() {
            come.remove(&content);
            sides.push((content.clone(), content, old_paths[0].clone(), new_paths[0].clone()));
        } else {
            sides.extend(old_paths.into_iter().map(|path| (content.clone(), Vec::new(), path.clone(), path)));
        }
    }
    for (content, paths) in come {
        sides.extend(paths.into_iter().map(|path| (Vec::new(), content.clone(), path.clone(), path)));
    }
    sides.sort_by(|a, b| (&a.3, &a.2).cmp(&(&b.3, &b.2)));
    review(sides, new_dir, old_dir, new_dir, config_json, wasm_dir)
}

/// (old content, new content, old path, new path)
type Sides = (Vec<u8>, Vec<u8>, String, String);

fn review(
    sides: Vec<Sides>,
    policy_root: &str,
    old_name: &str,
    new_name: &str,
    config_json: &str,
    wasm_dir: &str,
) -> Result<String, String> {
    let mut rows = Vec::with_capacity(sides.len());
    let mut binary = Vec::new();
    for (old, new, old_path, new_path) in sides {
        match decode_sides((&old, &old_path), (&new, &new_path), decode_changed_source) {
            Some((old, new, undecoded)) => rows.push(json!([old, new, old_path, new_path, null, undecoded])),
            None => binary.push(new_path),
        }
    }
    let raw = crate::live_server::review_changed_sources(
        &rows, policy_root, old_name, new_name, config_json, wasm_dir)?;
    let mut answer: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if answer["metadata"].is_object() {
        answer["metadata"]["binary_files"] = json!(binary);
    }
    Ok(answer.to_string())
}

/// The files under *root*, as `/`-separated paths from it.
fn files_in(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut files = BTreeSet::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let failed = |e: std::io::Error| format!("read folder {}: {e}", folder.display());
        for entry in std::fs::read_dir(&folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let name = entry.file_name().into_string()
                .map_err(|name| format!("file name is not UTF-8 in {}: {name:?}", folder.display()))?;
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(failed)?;
            if kind.is_dir() {
                if !VERSION_CONTROL_FOLDERS.contains(&name.as_str()) {
                    folders.push((entry.path(), format!("{path}/")));
                }
            } else if kind.is_file() {
                files.insert(path);
            }
        }
    }
    Ok(files)
}
