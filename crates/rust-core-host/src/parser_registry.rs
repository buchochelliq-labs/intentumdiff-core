//! Bundled component host for the shared filename selection policy.
//! The manifest supplies discovery hints; only loaded guest metadata and probes
//! decide capability. No language-specific fallback policy lives in this host.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;
use sha2::Digest;
use serde_json::Value;
use crate::filename_selection::{Action, Event, Request};
use crate::parser_routing::Candidate;
use wasmtime::{component::{HasSelf, Linker}, Store};

#[derive(Deserialize)]
struct ParserEntry {
    plugin_id: String,
    wasm: String,
    #[serde(default)]
    extensions: Vec<String>,
    /// See `Candidate::names_complete`.
    #[serde(default)]
    names_complete: bool,
}

#[derive(Deserialize)]
struct Manifest {
    parsers: HashMap<String, ParserEntry>,
    extension_index: HashMap<String, String>,
}

pub(crate) struct ResolvedParser {
    pub language: String,
    pub plugin_id: String,
    pub wasm_path: String,
}

fn manifest_cache() -> &'static Mutex<HashMap<String, Option<Arc<Manifest>>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Manifest>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_manifest(wasm_dir: &str) -> Result<Option<Arc<Manifest>>, String> {
    let cache = manifest_cache();
    if let Ok(map) = cache.lock() {
        if let Some(entry) = map.get(wasm_dir) { return Ok(entry.clone()); }
    }
    let path = Path::new(wasm_dir).join("parser_manifest.json");
    let data = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read parser manifest {}: {e}", path.display())),
    };
    let parsed = Some(Arc::new(serde_json::from_str::<Manifest>(&data)
        .map_err(|e| format!("invalid parser manifest {}: {e}", path.display()))?));
    if let Ok(mut map) = cache.lock() { map.insert(wasm_dir.to_owned(), parsed.clone()); }
    Ok(parsed)
}

// A component can advertise several language aliases in the manifest. Load and
// probe it once, retaining every alias for explicit selection and discovery.
fn catalog(manifest: &Manifest, wasm_dir: &str) -> Vec<(Candidate, String)> {
    // Native selection must inspect the actual provisioned component bytes.
    // A manifest ref or parser alias is not proof of Windows ARM64 compatibility.
    catalog_for_platform_with_digest(manifest, std::env::consts::OS, std::env::consts::ARCH, |wasm| {
        let bytes = std::fs::read(Path::new(wasm_dir).join(wasm)).ok()?;
        Some(hex::encode(sha2::Sha256::digest(&bytes)))
    })
}

#[cfg(test)]
fn catalog_for_platform(manifest: &Manifest, system: &str, machine: &str) -> Vec<(Candidate, String)> {
    catalog_for_platform_with_digest(manifest, system, machine, |_| None)
}

fn catalog_for_platform_with_digest(
    manifest: &Manifest,
    system: &str,
    machine: &str,
    mut digest_for: impl FnMut(&str) -> Option<String>,
) -> Vec<(Candidate, String)> {
    // Exclude the *component*, including its aliases, unless its exact staged
    // bytes satisfy the Rust-owned platform policy. Missing bytes fail closed.
    let blocked: std::collections::BTreeSet<_> = manifest.parsers.iter()
        .filter(|(language, entry)| {
            let restricted = crate::parser_availability::incompatible_reason(language, system, machine).is_some()
                || crate::parser_availability::incompatible_reason(&entry.plugin_id, system, machine).is_some();
            if !restricted { return false; }
            let digest = digest_for(&entry.wasm).unwrap_or_default();
            crate::parser_availability::incompatible_reason_with_digest("powershell", system, machine, &digest).is_some()
        })
        .map(|(_, entry)| &entry.wasm).collect();
    let mut grouped: BTreeMap<String, Candidate> = BTreeMap::new();
    let mut languages: Vec<_> = manifest.parsers.keys().collect();
    languages.sort();
    for language in languages {
        let entry = &manifest.parsers[language];
        if blocked.contains(&entry.wasm) { continue; }
        let candidate = grouped.entry(entry.wasm.clone()).or_insert_with(|| Candidate {
            id: entry.plugin_id.clone(), names_complete: true, ..Default::default()
        });
        // One component can hold several entries: all of them must vouch for their names.
        candidate.names_complete &= entry.names_complete;
        candidate.languages.push(language.clone());
        candidate.aliases.extend([entry.plugin_id.clone(), language.clone()]);
        candidate.extensions.extend(entry.extensions.clone());
        candidate.extensions.extend(manifest.extension_index.iter()
            .filter(|(_, lang)| *lang == language).map(|(ext, _)| ext.clone()));
    }
    grouped.into_iter().map(|(path, mut candidate)| {
        candidate.aliases.sort(); candidate.aliases.dedup();
        candidate.extensions.sort(); candidate.extensions.dedup();
        (candidate, path)
    }).collect()
}

/// Mark the candidates that the packaged list vouches for. A candidate's id is its component
/// path: only a bundled file itself matches, never a third-party parser for the same language.
pub(crate) fn mark_complete_names(entries: &mut [Candidate], wasm_dir: &str) -> Result<(), String> {
    let Some(manifest) = load_manifest(wasm_dir)? else { return Ok(()); };
    let mut complete: BTreeMap<&str, bool> = BTreeMap::new();
    for entry in manifest.parsers.values() {
        *complete.entry(&entry.wasm).or_insert(true) &= entry.names_complete;
    }
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let vouched: std::collections::BTreeSet<_> = complete.into_iter().filter(|(_, complete)| *complete)
        .filter_map(|(wasm, _)| real(&Path::new(wasm_dir).join(wasm))).collect();
    for candidate in entries {
        candidate.names_complete = real(Path::new(&candidate.id)).is_some_and(|path| vouched.contains(&path));
    }
    Ok(())
}

#[derive(Debug)]
struct HostError { message: String, terminal: bool }
impl From<wasmtime::Error> for HostError {
    fn from(error: wasmtime::Error) -> Self {
        // Runtime traps are terminal: fuel/sandbox failures must not silently
        // switch parser or get converted to a successful fallback result.
        Self { terminal: error.downcast_ref::<wasmtime::Trap>().is_some(), message: format!("{error:#}") }
    }
}

/// What a parser says about itself. It is the same for every file.
#[derive(Clone)]
pub(crate) struct Description { grammar_id: String, languages: Vec<String>, priority: i32 }

struct ComponentProbe {
    store: Store<crate::ParserHostState>,
    bindings: crate::parser_plugin::ParserPlugin,
    fuel: u64,
    #[cfg(test)] _open: open_probes::Open,
}

/// How many instances a selection has open at once.
#[cfg(test)]
mod open_probes {
    use std::cell::Cell;
    thread_local! { static COUNTS: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) }; }
    pub(super) struct Open;
    impl Open {
        pub(super) fn new() -> Self {
            COUNTS.with(|c| { let (open, most, all) = c.get(); c.set((open + 1, most.max(open + 1), all + 1)); });
            Self
        }
    }
    impl Drop for Open {
        fn drop(&mut self) { COUNTS.with(|c| { let (open, most, all) = c.get(); c.set((open - 1, most, all)); }); }
    }
    /// The most that were open at once and how many there were, since the last call.
    pub(super) fn take() -> (usize, usize) {
        COUNTS.with(|c| { let (open, most, all) = c.get(); c.set((open, open, 0)); (most, all) })
    }
}
impl ComponentProbe {
    fn load(path: &str, fuel: u64) -> Result<Self, HostError> {
        let compiled = Self::compiled(path, fuel)?;
        Self::open(&compiled, fuel)
    }
    fn compiled(path: &str, fuel: u64) -> Result<std::sync::Arc<crate::CachedParserComponent>, HostError> {
        Ok(crate::cached_parser_component(path, fuel != u64::MAX)
            .map_err(|message| HostError { message, terminal: false })?.cached)
    }
    /// Asked once and remembered with the compiled component. Another amount of fuel asks again,
    /// so whether a file runs out of it does not depend on the files before.
    fn describe(path: &str, fuel: u64) -> Result<Description, HostError> {
        let compiled = Self::compiled(path, fuel)?;
        if let Some((_, known)) = compiled.description.get().filter(|(given, _)| *given == fuel) {
            return Ok(known.clone());
        }
        let description = Self::open(&compiled, fuel)?.metadata()?;
        let _ = compiled.description.set((fuel, description.clone()));
        Ok(description)
    }
    fn open(cached: &crate::CachedParserComponent, fuel: u64) -> Result<Self, HostError> {
        let mut linker = Linker::new(&cached.engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        crate::parser_plugin::ParserPlugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)?;
        let mut store = Store::new(&cached.engine, crate::ParserHostState::new());
        if fuel != u64::MAX { store.set_fuel(fuel)?; }
        let bindings = crate::parser_plugin::ParserPlugin::instantiate(&mut store, &cached.component, &linker)?;
        Ok(Self { store, bindings, fuel, #[cfg(test)] _open: open_probes::Open::new() })
    }
    fn reset(&mut self) -> Result<(), HostError> {
        if self.fuel != u64::MAX { self.store.set_fuel(self.fuel)?; }
        Ok(())
    }
    fn check_host(&mut self) -> Result<(), HostError> {
        match self.store.data_mut().host_error.take() {
            Some(message) => Err(HostError { message, terminal: true }), None => Ok(())
        }
    }
    fn metadata(&mut self) -> Result<Description, HostError> {
        self.reset()?;
        let grammar_id = self.bindings.intentdiff_plugin_parser().call_grammar_id(&mut self.store)?;
        self.check_host()?;
        self.reset()?;
        let languages = self.bindings.intentdiff_plugin_parser().call_language_ids(&mut self.store)?;
        self.check_host()?;
        self.reset()?;
        let priority = self.bindings.intentdiff_plugin_parser().call_priority(&mut self.store)?;
        self.check_host()?;
        Ok(Description { grammar_id, languages, priority })
    }
    fn detect(&mut self, filename: &str, sample: &str) -> Result<String, HostError> {
        self.reset()?;
        let language = self.bindings.intentdiff_plugin_parser().call_detect_language(&mut self.store, filename, sample)?;
        self.check_host()?;
        Ok(language)
    }
}

/// Resolve using the same action protocol as Python. Terminal component failures
/// propagate as errors; only a genuinely exhausted inventory returns `None`.
pub(crate) fn resolve_parser(path: &str, content: &str, config: &Value, wasm_dir: &str)
    -> Result<Option<ResolvedParser>, String>
{
    resolve_parser_for_sources(path, "", content, config, wasm_dir)
}

pub(crate) fn resolve_parser_for_sources(path: &str, old_content: &str, content: &str, config: &Value, wasm_dir: &str)
    -> Result<Option<ResolvedParser>, String>
{
    parser_by_name(path, old_content, content, config, wasm_dir)?
        .map(|selected| dialect_parser(selected, path, [old_content, content], config, wasm_dir)).transpose()
}

/// The parser that the name of a file and the start of its text choose.
fn parser_by_name(path: &str, old_content: &str, content: &str, config: &Value, wasm_dir: &str)
    -> Result<Option<ResolvedParser>, String>
{
    let fuel = crate::RustCoreConfig::from_json(&config.to_string())?.plugin_fuel;
    let Some(manifest) = load_manifest(wasm_dir)? else { return Ok(None); };
    let catalog = catalog(&manifest, wasm_dir);
    let request = Request {
        entries: catalog.iter().map(|(candidate, _)| candidate.clone()).collect(),
        filename: path.into(), content: content.into(), old_content: old_content.into(),
        language_hint: config.get("language_hint").and_then(Value::as_str).map(str::to_owned),
        plugin_id: config.get("plugin_id").and_then(Value::as_str).map(str::to_owned),
        strict: config.get("strict_plugins").and_then(Value::as_bool).unwrap_or(false),
        allowed_plugins: config.get("allowed_plugins").filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone())).transpose()
            .map_err(|e| format!("invalid allowed_plugins: {e}"))?,
    };
    let mut events = Vec::new();
    let mut errors = HashMap::new();
    // An instance lives for one question. Up to every parser in the bundle is asked about a file
    // that none claims by name, and each instance reserves gigabytes of address space.
    let component = |index: usize| Path::new(wasm_dir).join(&catalog[index].1).to_string_lossy().into_owned();
    loop {
        match crate::filename_selection::next_action(&request, &events)? {
            Action::Load { index } => {
                match ComponentProbe::describe(&component(index), fuel) {
                    Ok(Description { grammar_id, languages, priority }) =>
                        events.push(Event::Loaded { index, grammar_id, languages, priority }),
                    Err(error) => {
                        errors.insert(events.len(), format!("parser {}: {}", catalog[index].0.id, error.message));
                        events.push(Event::LoadFailed { index, terminal: error.terminal });
                    }
                }
            }
            Action::Probe { index, sample } => {
                match ComponentProbe::load(&component(index), fuel).and_then(|mut probe| probe.detect(path, &sample)) {
                    Ok(language) => events.push(Event::Probed { index, language: Some(language) }),
                    Err(error) => {
                        errors.insert(events.len(), format!("parser {}: {}", catalog[index].0.id, error.message));
                        events.push(Event::ProbeFailed { index });
                    }
                }
            }
            Action::Selected { index, language } => {
                let plugin_id = catalog[index].0.id.clone();
                // Only the certified first-party Python route can use its native
                // execution path, after real metadata loading and selection.
                let wasm_path = if language == "python" && crate::is_supported_python_plugin_id(&plugin_id) {
                    String::new()
                } else { Path::new(wasm_dir).join(&catalog[index].1).to_string_lossy().into_owned() };
                return Ok(Some(ResolvedParser { language, plugin_id, wasm_path }));
            }
            Action::NotFound { .. } => return Ok(None),
            Action::Failure { event } => return Err(errors.remove(&event).expect("recorded host error")),
        }
    }
}

/// Languages that share a file name with *language* and differ in their syntax: nothing in the
/// name of a `.sql` file says which database it is for. In the order in which they are asked.
fn dialects(language: &str) -> &'static [&'static str] {
    match language {
        "sql" => &["tsql", "plsql"],
        _ => &[],
    }
}

/// SQL with Jinja in it. The SQL parser reads it as a language of its own.
pub(crate) const TEMPLATE: &str = "dbt-sql";

fn has_dialects(language: &str) -> bool {
    language == TEMPLATE || !dialects(language).is_empty()
}

/// C ABI `dialect_parser`: the second half of a selection, for a host that steps through
/// [`crate::filename_selection::next_action`] itself. *plugin_id* is what the host calls the
/// parser it selected: the id in the packaged list, or the path of the component. A parser that is
/// not in that list is the host's own, and its answer stands.
pub(crate) fn dialect_parser_json_impl(path: &str, old_source: &str, new_source: &str, config_json: &str,
    wasm_dir: &str, language: &str, plugin_id: &str) -> Result<String, String>
{
    let unchanged = || serde_json::json!({"language": language, "plugin_id": plugin_id, "wasm_path": null}).to_string();
    if !has_dialects(language) {
        return Ok(unchanged());
    }
    let config: Value = serde_json::from_str(if config_json.trim().is_empty() { "{}" } else { config_json })
        .map_err(|e| format!("invalid config json: {e}"))?;
    let Some(manifest) = load_manifest(wasm_dir)? else { return Ok(unchanged()) };
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let given = real(Path::new(plugin_id));
    let component = catalog(&manifest, wasm_dir).into_iter().find(|(candidate, wasm)| {
        candidate.languages.iter().any(|known| has_dialects(known))
            && (candidate.id == plugin_id || (given.is_some() && given == real(&Path::new(wasm_dir).join(wasm))))
    });
    let Some((candidate, wasm)) = component else { return Ok(unchanged()) };
    let wasm_path = Path::new(wasm_dir).join(wasm).to_string_lossy().into_owned();
    let selected = ResolvedParser { language: language.to_owned(), plugin_id: candidate.id, wasm_path: wasm_path.clone() };
    let found = dialect_parser(selected, path, [old_source, new_source], &config, wasm_dir)?;
    if found.wasm_path == wasm_path {
        return Ok(serde_json::json!({"language": found.language, "plugin_id": plugin_id, "wasm_path": null}).to_string());
    }
    Ok(serde_json::json!({"language": found.language, "plugin_id": found.plugin_id, "wasm_path": found.wasm_path}).to_string())
}

/// Whether the parser reads both files in full. An error of the sandbox is not an answer.
fn reads(parser: &ResolvedParser, path: &str, sources: [&str; 2], config: &crate::RustCoreConfig) -> Result<bool, String> {
    let fuel = crate::content_fuel_budget(config.plugin_fuel, sources.iter().map(|source| source.len() as u64).sum());
    let [old, new] = if sources[0].is_empty() { [sources[1]; 2] } else if sources[1].is_empty() { [sources[0]; 2] } else { sources };
    let (old_tree, new_tree) = crate::run_python_wasm_process_pair(&parser.wasm_path, old, "", path, new, "", path,
        fuel, config.max_plugin_output_bytes, &parser.language)?;
    for (source, tree) in [(old, &old_tree), (new, &new_tree)] {
        if crate::reject_plugin_error_envelope(tree, "").is_err()
            || crate::source_fallback::parse_errors_present_impl(source, tree, &parser.language)? == "true" {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The parser of the dialect that a file is written in, when *selected* cannot read it. A dialect
/// is taken only if its parser says so of the whole text of both versions and then reads them, so
/// a file that *selected* reads is never given to another parser.
///
/// A dbt model is no SQL until dbt has run, so it is asked for first. The parser was chosen by the
/// start of the new version, and here it sees the whole text of both.
fn dialect_parser(mut selected: ResolvedParser, path: &str, sources: [&str; 2], config: &Value, wasm_dir: &str)
    -> Result<ResolvedParser, String>
{
    if !has_dialects(&selected.language) {
        return Ok(selected);
    }
    let chosen_by_caller = ["language_hint", "plugin_id"].iter().any(|key| config.get(*key).is_some_and(|v| !v.is_null()));
    if chosen_by_caller || sources == [""; 2] {
        return Ok(selected);
    }
    let limits = crate::RustCoreConfig::from_json(&config.to_string())?;
    if sources.iter().any(|source| source.len() > limits.max_cst_bytes) {
        return Ok(selected);
    }
    if selected.language == TEMPLATE {
        selected.language = "sql".to_owned();
    }
    let Some(manifest) = load_manifest(wasm_dir)? else { return Ok(selected) };
    let catalog = catalog(&manifest, wasm_dir);
    let detects = |wasm_path: &str, language: &str, source: &str| {
        let Ok(mut probe) = ComponentProbe::load(wasm_path, limits.plugin_fuel) else { return false };
        // Reading the whole text takes more than the budget for a short sample.
        if limits.plugin_fuel != u64::MAX {
            probe.fuel = crate::content_fuel_budget(limits.plugin_fuel, source.len() as u64);
        }
        probe.detect(path, source).is_ok_and(|answer| answer == language)
    };
    let template = ResolvedParser { language: TEMPLATE.to_owned(), plugin_id: selected.plugin_id.clone(), wasm_path: selected.wasm_path.clone() };
    let has_tags = |source: &str| ["{{", "{%", "{#"].iter().any(|tag| source.contains(tag));
    let has_tags = sources.iter().any(|source| has_tags(source));
    // One version is enough: the edit may be the first tag of the file, or the last.
    if has_tags && sources.iter().any(|source| detects(&selected.wasm_path, TEMPLATE, source)) {
        // What is wrong in a file with tags is for this reader to say.
        return Ok(template);
    }
    if !matches!(reads(&selected, path, sources, &limits), Ok(false)) {
        return Ok(selected);
    }
    let allowed: Option<Vec<String>> = config.get("allowed_plugins").and_then(|v| serde_json::from_value(v.clone()).ok());
    for language in dialects(&selected.language) {
        let Some((candidate, wasm)) = catalog.iter().find(|(candidate, _)| candidate.languages.iter().any(|l| l == language)) else {
            continue;
        };
        let identity = crate::filename_selection::ParserIdentity { plugin_id: candidate.id.clone(), grammar_id: String::new(),
            languages: candidate.languages.clone(), aliases: candidate.aliases.clone() };
        if crate::filename_selection::parser_allowlist_match(allowed.as_deref(), &identity).is_none() {
            continue;
        }
        let wasm_path = Path::new(wasm_dir).join(wasm).to_string_lossy().into_owned();
        // Without this parser the file is unread, as it is now.
        let claims = sources.iter().filter(|source| !source.is_empty()).all(|source| detects(&wasm_path, language, source));
        let parser = ResolvedParser { language: (*language).to_owned(), plugin_id: candidate.id.clone(), wasm_path };
        if claims && matches!(reads(&parser, path, sources, &limits), Ok(true)) {
            return Ok(parser);
        }
    }
    // The only tags are in strings or comments, and something else is not SQL.
    if has_tags && matches!(reads(&template, path, sources, &limits), Ok(true)) {
        return Ok(template);
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_groups_component_aliases_without_inventing_runtime_priority() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "parsers": {"c":{"plugin_id":"c","wasm":"c.wasm","extensions":[".c"]},
                "cpp":{"plugin_id":"cpp","wasm":"c.wasm","extensions":[".cpp"]},
                "dockerfile":{"plugin_id":"dockerfile","wasm":"docker.wasm","extensions":["Dockerfile"]}},
            "extension_index": {".h":"cpp"}
        })).unwrap();
        let entries = catalog_for_platform(&manifest, "linux", "x86_64");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0.languages, ["c", "cpp"]);
        assert!(entries[0].0.aliases.contains(&"cpp".into()));
        assert!(entries[0].0.extensions.contains(&".h".into()));
        assert_eq!(entries[0].0.priority, 0);
        let candidates: Vec<_> = entries.into_iter().map(|(c,_)|c).collect();
        assert_eq!(crate::parser_routing::filename_candidates(&candidates,"Dockerfile").unwrap(), [1]);
    }
    #[test]
    fn a_component_vouches_for_its_names_only_when_all_its_entries_do() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "parsers": {"c":{"plugin_id":"c","wasm":"c.wasm","names_complete":true},
                "cpp":{"plugin_id":"cpp","wasm":"c.wasm"},
                "go":{"plugin_id":"go","wasm":"go.wasm","names_complete":true}},
            "extension_index": {}
        })).unwrap();
        let entries = catalog_for_platform(&manifest, "linux", "x86_64");
        assert_eq!(entries.iter().map(|(c, _)| c.names_complete).collect::<Vec<_>>(), [false, true]);
    }
    #[test]
    fn only_the_bundled_file_itself_is_vouched_for() {
        let (bundled, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for dir in [&bundled, &other] {
            for wasm in ["go.wasm", "bash.wasm", "c.wasm"] { std::fs::write(dir.path().join(wasm), "").unwrap(); }
        }
        std::fs::write(bundled.path().join("parser_manifest.json"), r#"{"extension_index":{},"parsers":{
            "go":{"plugin_id":"go","wasm":"go.wasm","names_complete":true},
            "bash":{"plugin_id":"bash","wasm":"bash.wasm"},
            "c":{"plugin_id":"c","wasm":"c.wasm","names_complete":true},
            "cpp":{"plugin_id":"cpp","wasm":"c.wasm"}}}"#).unwrap();
        let candidate = |dir: &tempfile::TempDir, wasm: &str| Candidate {
            id: dir.path().join(wasm).to_string_lossy().into_owned(), languages: vec!["go".into()],
            names_complete: true, ..Default::default()
        };
        let mut entries = [candidate(&bundled, "go.wasm"), candidate(&bundled, "bash.wasm"),
            candidate(&bundled, "c.wasm"), candidate(&other, "go.wasm"), candidate(&other, "missing.wasm")];
        mark_complete_names(&mut entries, bundled.path().to_str().unwrap()).unwrap();
        assert_eq!(entries.map(|c| c.names_complete), [true, false, false, false, false]);
    }

    #[test]
    fn native_catalog_excludes_windows_arm_powershell_before_loading() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "parsers":{"powershell":{"plugin_id":"powershell","wasm":"powershell_parser.wasm"},
                "generic":{"plugin_id":"generic","wasm":"generic_parser.wasm"},
                "alias":{"plugin_id":"alias","wasm":"powershell_parser.wasm"}}, "extension_index":{}
        })).unwrap();
        let windows = catalog_for_platform(&manifest, "windows", "aarch64");
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].0.id, "generic");
        assert_eq!(catalog_for_platform(&manifest, "macos", "aarch64").len(), 2);
        assert_eq!(catalog_for_platform(&manifest, "windows", "x86_64").len(), 2);
    }

    #[test]
    fn native_catalog_allows_only_vetted_metered_digest_on_windows_arm64() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "parsers": {
                "powershell": {"plugin_id": "powershell", "wasm": "powershell_parser.wasm"},
                "alias": {"plugin_id": "alias", "wasm": "powershell_parser.wasm"},
                "generic": {"plugin_id": "generic", "wasm": "generic_parser.wasm"}
            },
            "extension_index": {}
        })).unwrap();
        let expected = crate::parser_availability::METERED_WASMTIME_48_POWERSHELL_WINDOWS_ARM64_SHA256;
        let accepted = catalog_for_platform_with_digest(&manifest, "windows", "aarch64", |file| {
            (file == "powershell_parser.wasm").then(|| expected.to_owned())
        });
        assert_eq!(accepted.len(), 2, "the exactly vetted metered digest should permit PowerShell and its aliases");
        assert!(accepted.iter().any(|(candidate, _)| candidate.languages.contains(&"powershell".to_owned()) && candidate.languages.contains(&"alias".to_owned())), "the vetted component must retain both the PowerShell entry and its alias");
        assert!(accepted.iter().any(|(candidate, _)| candidate.id == "generic"));
        let blocked = catalog_for_platform_with_digest(&manifest, "windows", "aarch64", |_| Some("bad".into()));
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].0.id, "generic");
        let missing = catalog_for_platform_with_digest(&manifest, "windows", "aarch64", |_| None);
        assert_eq!(missing.len(), 1, "missing staged bytes cannot lift an exclusion");
    }

    #[test]
    fn fuel_traps_are_terminal_but_missing_components_are_not() {
        assert!(HostError::from(wasmtime::Error::new(wasmtime::Trap::OutOfFuel)).terminal);
        assert!(!ComponentProbe::load("/missing/intentumdiff-parser.wasm", 10_000).err().unwrap().terminal);
    }
    #[test]
    fn malformed_manifest_is_an_error_and_missing_manifest_can_be_retried() {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path().to_str().unwrap();
        assert!(load_manifest(dir).unwrap().is_none());
        std::fs::write(directory.path().join("parser_manifest.json"), "{").unwrap();
        assert!(load_manifest(dir).err().unwrap().contains("invalid parser manifest"));
        std::fs::write(directory.path().join("parser_manifest.json"), r#"{"parsers":{},"extension_index":{}}"#).unwrap();
        assert!(load_manifest(dir).unwrap().is_some());
    }

    /// No parser here vouches for its names, so a name that none lists is shown to all of them.
    #[cfg(feature = "tier-c-wasm")]
    #[test]
    fn asking_every_parser_keeps_one_instance_open_at_a_time() {
        let source = std::path::PathBuf::from(std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
            .expect("set INTENTUMDIFF_TEST_WASM_DIR to provisioned components"));
        let dir = tempfile::tempdir().unwrap();
        let mut parsers = serde_json::Map::new();
        for id in ["json", "toml", "python", "bash"] {
            let wasm = format!("{id}_parser.wasm");
            std::fs::copy(source.join(&wasm), dir.path().join(&wasm)).unwrap();
            parsers.insert(id.into(), serde_json::json!({"plugin_id": id, "wasm": wasm, "extensions": [format!(".{id}")]}));
        }
        std::fs::write(dir.path().join("parser_manifest.json"),
            serde_json::json!({"parsers": parsers, "extension_index": {}}).to_string()).unwrap();
        let find = |name: &str, content: &str| {
            open_probes::take();
            let found = resolve_parser(name, content, &serde_json::json!({}), dir.path().to_str().unwrap()).unwrap();
            (found.map(|parser| parser.language), open_probes::take())
        };
        // Every parser says what it is, and in an instance of its own what it makes of the file.
        assert_eq!(find("notes.unclaimed", "hello"), (None, (1, 8)));
        let (language, (most, asked)) = find("deploy", "#!/bin/bash\necho hi\n");
        assert_eq!((language.as_deref(), most), (Some("bash"), 1));
        assert!(asked <= 4, "what a parser says about itself is remembered: {asked}");
        // Too little fuel fails as it does for the first file.
        let bash = dir.path().join("bash_parser.wasm").to_string_lossy().into_owned();
        assert!(ComponentProbe::describe(&bash, crate::RustCoreConfig::from_json("{}").unwrap().plugin_fuel).is_ok());
        assert!(ComponentProbe::describe(&bash, 0).err().unwrap().terminal);
    }

    #[cfg(feature = "tier-c-wasm")]
    fn python_inventory(plugin_id: &str) -> tempfile::TempDir {
        let source = std::path::PathBuf::from(std::env::var("INTENTUMDIFF_TEST_WASM_DIR")
            .expect("set INTENTUMDIFF_TEST_WASM_DIR to provisioned components")).join("python_parser.wasm");
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(source, dir.path().join("python.wasm")).unwrap();
        std::fs::write(dir.path().join("parser_manifest.json"), serde_json::json!({
            "parsers":{"python":{"plugin_id":plugin_id,"wasm":"python.wasm","extensions":[".py"]}},
            "extension_index":{".py":"python"}
        }).to_string()).unwrap();
        dir
    }

    #[cfg(feature = "tier-c-wasm")]
    #[test]
    fn real_component_selection_preserves_custom_python_and_fuel_errors() {
        let custom = python_inventory("custom-python");
        let dir = custom.path().to_str().unwrap();
        let selected = resolve_parser("example.py", "", &serde_json::json!({}), dir).unwrap().unwrap();
        assert_eq!(selected.language, "python");
        assert!(!selected.wasm_path.is_empty(), "custom Python parser must execute its component");
        assert!(resolve_parser("example.py", "", &serde_json::json!({"allowed_plugins":[]}), dir).unwrap().is_none());
        let fuel_error = resolve_parser("example.py", "", &serde_json::json!({"plugin_fuel":0}), dir).err().unwrap();
        assert!(fuel_error.contains("fuel"), "{fuel_error}");
        let error = crate::live_server::live_diff_contents_impl(dir, "example.py", "x=1", "x=2",
            r#"{"plugin_fuel":0}"#, dir).unwrap_err();
        assert!(error.contains("fuel"), "must propagate rather than return fallback: {error}");
        assert!(crate::parse_to_tree("example.py", "x=2", r#"{"plugin_fuel":0}"#, dir).unwrap_err().contains("fuel"));

        let builtin = python_inventory("python");
        let selected = resolve_parser("example.py", "", &serde_json::json!({}), builtin.path().to_str().unwrap()).unwrap().unwrap();
        assert!(selected.wasm_path.is_empty(), "retain certified execution after actual component selection");
    }

    #[cfg(feature = "tier-c-wasm")]
    #[test]
    fn commit_selection_fuel_failure_is_terminal() {
        let inventory = python_inventory("python");
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").arg("-C").arg(repo.path()).args(args)
                .output().expect("git is required for commit integration tests");
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init"]);
        std::fs::write(repo.path().join("example.py"), "value = 1\n").unwrap();
        git(&["add", "example.py"]);
        git(&["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-m", "base"]);
        std::fs::write(repo.path().join("example.py"), "value = 2\n").unwrap();
        let error = crate::live_server::live_handle_review_impl(repo.path().to_str().unwrap(), "HEAD", "",
            r#"{"plugin_fuel":0}"#, inventory.path().to_str().unwrap()).unwrap_err();
        assert!(error.contains("fuel"), "{error}");
    }

    #[cfg(feature = "tier-c-wasm")]
    #[test]
    fn native_selected_python_source_corpus() {
        let inventory = python_inventory("python");
        let dir = inventory.path().to_str().unwrap();
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/native_parser_selection.json")).unwrap();
        for case in cases {
            let output = crate::live_server::live_diff_contents_impl(dir, case["filename"].as_str().unwrap(),
                case["old"].as_str().unwrap(), case["new"].as_str().unwrap(), "{}", dir).unwrap();
            let result: Value = serde_json::from_str(&output).unwrap();
            let diff = &result["diff"];
            assert_eq!(diff["language"], "python", "{result}");
            assert_eq!(diff["has_semantic_changes"], true);
            assert_eq!(diff["is_style_only"], false);
            let changes = diff["changes"].as_array().unwrap();
            if case["new"].as_str().unwrap().is_empty() || case["old"].as_str().unwrap().is_empty() {
                assert!(!changes.is_empty());
                let expected = if case["old"].as_str().unwrap().is_empty() { "ADDITION" } else { "DELETION" };
                assert!(changes.iter().all(|c| c["change_type"] == expected));
            } else {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0]["change_type"], "MODIFICATION");
                assert_eq!(changes[0]["old_node"]["label"], "1");
                assert_eq!(changes[0]["new_node"]["label"], "2");
                assert_eq!(diff["change_groups"].as_array().unwrap().len(), 1);
            }
        }
    }

    #[cfg(feature = "tier-c-wasm")]
    #[test]
    fn custom_python_meaningful_groups_cover_each_edit_once() {
        let inventory = python_inventory("custom-python");
        let dir = inventory.path().to_str().unwrap();
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/meaningful_group_ownership.json")).unwrap();
        for case in cases {
            let old = case["old"].as_str().unwrap();
            let new = case["new"].as_str().unwrap();
            let count = case["groups"].as_u64().unwrap() as usize;
            let result: Value = serde_json::from_str(&crate::live_server::live_diff_contents_impl(
                dir, "example.py", old, new, "{}", dir).unwrap()).unwrap();
            let diff = &result["diff"];
            let groups: Vec<_> = diff["change_groups"].as_array().unwrap().iter()
                .filter(|g| g["kind"] == "MEANINGFUL_CHANGE").collect();
            assert_eq!(groups.len(), count, "{diff}");
            let mut evidence: Vec<_> = groups.iter().flat_map(|g| g["raw_change_indices"].as_array().unwrap().iter()
                .map(|i| i.as_u64().unwrap())).collect();
            evidence.sort();
            assert_eq!(evidence, (0..diff["changes"].as_array().unwrap().len() as u64).collect::<Vec<_>>());
        }
    }

}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "sql_dialect_source_tests.rs"]
mod sql_dialect_source_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "dbt_source_tests.rs"]
mod dbt_source_tests;

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "dialect_operation_source_tests.rs"]
mod dialect_operation_source_tests;
