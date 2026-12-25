//! Replayable filename selection policy. Bindings execute actions, never choose fallbacks.
use crate::parser_routing::{filename_candidates, shortlist, Candidate, RoutingQuery};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub entries: Vec<Candidate>,
    pub filename: String,
    #[serde(default)] pub content: String,
    /// Previous source for deletion-time capability probing; new content wins when present.
    #[serde(default)] pub old_content: String,
    pub language_hint: Option<String>,
    pub plugin_id: Option<String>,
    #[serde(default)] pub strict: bool,
    pub allowed_plugins: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Loaded { index: usize, grammar_id: String, languages: Vec<String>, priority: i32 },
    LoadFailed { index: usize, terminal: bool },
    Probed { index: usize, language: Option<String> },
    ProbeFailed { index: usize },
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Load { index: usize },
    Probe { index: usize, sample: String },
    Selected { index: usize, language: String },
    NotFound { identity: String },
    /// Re-raise the original host exception associated with this event.
    Failure { event: usize },
}

/// Everything a parser allowlist may name. Bindings fill it from the loaded component
/// metadata (`grammar_id`, `languages`) and the catalogue entry (`plugin_id`, `aliases`).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ParserIdentity {
    #[serde(default)] pub plugin_id: String,
    #[serde(default)] pub grammar_id: String,
    #[serde(default)] pub languages: Vec<String>,
    #[serde(default)] pub aliases: Vec<String>,
}

/// The one parser-allowlist rule (python #311), shared by filename selection, content
/// detection and bindings: `None` allows every parser (`"unrestricted"`); `Some([])` allows
/// none; otherwise an entry selects the parser when it EXACTLY (case-sensitive, non-empty)
/// equals its grammar id, plugin/catalogue id, a catalogue alias, or a declared language id.
/// Returns which identifier kind matched (`grammar_id` > `plugin_id` > `alias` > `language`).
pub fn parser_allowlist_match(allowed: Option<&[String]>, identity: &ParserIdentity) -> Option<&'static str> {
    let Some(allowed) = allowed else { return Some("unrestricted") };
    let named = |id: &str| !id.is_empty() && allowed.iter().any(|a| a == id);
    if named(&identity.grammar_id) { return Some("grammar_id"); }
    if named(&identity.plugin_id) { return Some("plugin_id"); }
    if identity.aliases.iter().any(|a| named(a)) { return Some("alias"); }
    if identity.languages.iter().any(|l| named(l)) { return Some("language"); }
    None
}

/// C ABI `parser_allowlist_matches(allowed_plugins|null, identity_json)` ->
/// `{"matches": bool, "matched_by": "unrestricted"|"grammar_id"|"plugin_id"|"alias"|"language"|null}`.
pub(crate) fn parser_allowlist_matches_json_impl(allowed: Option<Vec<String>>, identity: &str) -> Result<String, String> {
    let identity: serde_json::Value = serde_json::from_str(identity).map_err(|e| format!("parser identity: {e}"))?;
    if !identity.is_object() {
        return Err("parser identity must be a JSON object".into());
    }
    let identity: ParserIdentity = serde_json::from_value(identity).map_err(|e| format!("parser identity: {e}"))?;
    let matched = parser_allowlist_match(allowed.as_deref(), &identity);
    Ok(serde_json::json!({"matches": matched.is_some(), "matched_by": matched}).to_string())
}

fn terminal(action: Action, cursor: usize, events: &[Event]) -> Result<Action, String> {
    if cursor != events.len() { return Err("unsolicited filename selection events after outcome".into()); }
    Ok(action)
}

/// Metadata of every candidate in the current phase is loaded before priority ranking.
/// A fuel/trust failure during this discovery is terminal, even if another candidate
/// might work. Unrelated later phases are never loaded after a successful selection.
/// Non-strict hints fall through to specific filename candidates, other specific
/// candidates, then generic. Explicit plugin requests cannot cross this boundary.
pub fn next_action(request: &Request, events: &[Event]) -> Result<Action, String> {
    if events.len() > request.entries.len().saturating_mul(2) {
        return Err("too many filename selection events".into());
    }
    let base = RoutingQuery { filename: request.filename.clone(), ..Default::default() };
    // Also validates nonempty, unique catalogue identities.
    let all = shortlist(&request.entries, &RoutingQuery::default())?;
    let generic = |i: &usize| request.entries[*i].languages.iter().any(|l| l == "generic");
    let mut phases: Vec<(bool, Vec<usize>)> = Vec::new();
    if let Some(plugin) = &request.plugin_id {
        phases.push((request.language_hint.is_some(), shortlist(&request.entries,
            &RoutingQuery { plugin_id: Some(plugin.clone()), ..base })?));
    } else {
        if let Some(hint) = &request.language_hint {
            phases.push((true, shortlist(&request.entries, &RoutingQuery {
                language_hint: Some(hint.clone()), ..Default::default()
            })?));
        }
        let primary = filename_candidates(&request.entries, &request.filename)?;
        phases.push((false, primary.iter().copied().filter(|i| !generic(i)).collect()));
        // Asking costs a compile, so skip parsers known to answer "not mine" to this name.
        phases.push((false, all.iter().copied().filter(|&i| !primary.contains(&i) && !generic(&i)
            && !request.entries[i].names_complete).collect()));
        phases.push((false, all.iter().copied().filter(generic).collect()));
    }
    let mut cursor = 0;
    let mut loaded: BTreeMap<usize, (&str, &[String], i32)> = BTreeMap::new();
    let mut failed = BTreeSet::new();
    let mut probed = BTreeSet::new();
    let mut deferred_generic = BTreeSet::new();
    let content = if request.content.is_empty() { &request.old_content } else { &request.content };
    let mut end = content.len().min(2048);
    while !content.is_char_boundary(end) { end -= 1; }
    let sample = &content[..end];
    let last_phase = phases.len().saturating_sub(1);
    for (phase, (hint_phase, mut indices)) in phases.into_iter().enumerate() {
        if phase == last_phase && request.plugin_id.is_none() {
            indices.extend(deferred_generic.iter().copied());
            indices.sort_unstable(); indices.dedup();
        }
        for &index in &indices {
            if loaded.contains_key(&index) || failed.contains(&index) { continue; }
            let Some(event) = events.get(cursor) else { return Ok(Action::Load { index }); };
            match event {
                Event::Loaded { index: observed, grammar_id, languages, priority } if *observed == index => {
                    if grammar_id.is_empty() || languages.iter().any(|s| s.is_empty()) {
                        return Err("loaded parser has empty grammar/language identity".into());
                    }
                    loaded.insert(index, (grammar_id, languages, *priority));
                }
                Event::LoadFailed { index: observed, terminal: is_terminal } if *observed == index => {
                    if *is_terminal { return terminal(Action::Failure { event: cursor }, cursor + 1, events); }
                    failed.insert(index);
                }
                _ => return Err("out-of-order filename selection load event".into()),
            }
            cursor += 1;
        }
        indices.retain(|i| loaded.contains_key(i));
        indices.sort_by(|a,b| {
            let (_,al,ap) = loaded[a]; let (_,bl,bp) = loaded[b];
            al.iter().any(|l| l == "generic").cmp(&bl.iter().any(|l| l == "generic"))
                .then(bp.cmp(&ap)).then(request.entries[*a].id.cmp(&request.entries[*b].id))
        });
        for index in indices {
            let (grammar, languages, _) = loaded[&index];
            let identity = ParserIdentity { plugin_id: request.entries[index].id.clone(), grammar_id: grammar.to_owned(),
                languages: languages.to_vec(), aliases: request.entries[index].aliases.clone() };
            if parser_allowlist_match(request.allowed_plugins.as_deref(), &identity).is_none() { continue; }
            if hint_phase {
                let hint = request.language_hint.as_ref().expect("hint phase");
                let declared = languages.contains(hint);
                let catalog_alias = request.plugin_id.is_none() && languages.iter().any(|l| l == "generic")
                    && request.entries[index].languages.contains(hint);
                if declared || catalog_alias {
                    return terminal(Action::Selected { index, language: hint.clone() }, cursor, events);
                }
                continue;
            }
            if request.plugin_id.is_none() && phase != last_phase && languages.iter().any(|l| l == "generic") {
                deferred_generic.insert(index); continue;
            }
            if !probed.insert(index) { continue; }
            let Some(event) = events.get(cursor) else { return Ok(Action::Probe { index, sample: sample.into() }); };
            match event {
                Event::Probed { index: observed, language } if *observed == index => {
                    if let Some(language) = language.as_deref().filter(|s| !s.is_empty()) {
                        if !languages.iter().any(|id| id == language) {
                            return Err(format!("parser {} claimed undeclared language {language}", request.entries[index].id));
                        }
                        return terminal(Action::Selected { index, language: language.into() }, cursor + 1, events);
                    }
                }
                Event::ProbeFailed { index: observed } if *observed == index => {
                    return terminal(Action::Failure { event: cursor }, cursor + 1, events);
                }
                _ => return Err("out-of-order filename selection probe event".into()),
            }
            cursor += 1;
        }
        if hint_phase && request.strict && request.plugin_id.is_none() {
            return terminal(Action::NotFound { identity: request.language_hint.clone().unwrap() }, cursor, events);
        }
    }
    terminal(Action::NotFound { identity: request.plugin_id.clone().unwrap_or_else(|| "unknown".into()) }, cursor, events)
}

pub(crate) fn next_action_json_impl(input: &str) -> Result<String, String> {
    /// `wasm_dir`: the bundled parsers, whose list says which of them name all their files.
    #[derive(Deserialize)]
    struct Input { request: Request, events: Vec<Event>, #[serde(default)] wasm_dir: Option<String> }
    let mut input: Input = serde_json::from_str(input).map_err(|e| e.to_string())?;
    if let Some(wasm_dir) = &input.wasm_dir {
        crate::parser_registry::mark_complete_names(&mut input.request.entries, wasm_dir)?;
    }
    serde_json::to_string(&next_action(&input.request, &input.events)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, extension: &str, names_complete: bool) -> Candidate {
        Candidate { id: id.into(), languages: vec![id.into()], extensions: vec![extension.into()],
            names_complete, ..Default::default() }
    }

    /// Every parser answers "not mine" except `generic`; returns the load order and the choice.
    fn select(entries: Vec<Candidate>, filename: &str) -> (Vec<String>, String) {
        let request = Request { entries, filename: filename.into(), content: "x".into(), old_content: String::new(),
            language_hint: None, plugin_id: None, strict: false, allowed_plugins: None };
        let (mut events, mut loads) = (Vec::new(), Vec::new());
        loop {
            match next_action(&request, &events).unwrap() {
                Action::Load { index } => {
                    let id = request.entries[index].id.clone();
                    events.push(Event::Loaded { index, grammar_id: id.clone(), languages: vec![id.clone()], priority: 0 });
                    loads.push(id);
                }
                Action::Probe { index, .. } => {
                    let id = &request.entries[index].id;
                    let language = (id == "generic").then(|| id.clone());
                    events.push(Event::Probed { index, language });
                }
                Action::Selected { language, .. } => return (loads, language),
                other => panic!("{other:?}"),
            }
        }
    }

    fn entries(names_complete: bool) -> Vec<Candidate> {
        vec![candidate("bash", ".sh", false), candidate("generic", "", false),
            candidate("go", ".go", names_complete), candidate("rust", ".rs", names_complete)]
    }

    #[test]
    fn an_unlisted_name_skips_parsers_that_list_all_their_names() {
        assert_eq!(select(entries(true), "LICENSE"), (vec!["bash".into(), "generic".into()], "generic".into()));
        // A listed name still loads its own parser, even when that parser then declines it.
        assert_eq!(select(entries(true), "main.go").0, ["go", "bash", "generic"]);
    }

    #[test]
    fn a_parser_that_does_not_vouch_for_its_names_is_still_asked() {
        assert_eq!(select(entries(false), "LICENSE").0, ["bash", "go", "rust", "generic"]);
    }
}
