//! A Model Context Protocol server, so that a coding agent can ask what a change does and what it breaks.
//!
//! [`Server::answer`] takes one JSON-RPC message and gives the reply; a host only moves lines between
//! it and its streams. Everything here reads: no tool writes a file, runs a program or uses a network.
//!
//! Protocol 2026-07-28 names its version in each request. Older clients open with `initialize`
//! instead. Both are served, told apart by that name, so the server keeps no state.

use serde_json::{json, Map, Value};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
/// The tools change only with the program.
const CACHED_MS: u64 = 3_600_000;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// An answer is read by a model with limited room, so a large review is cut and says so.
const MAX_FILES: usize = 60;
const MAX_CHANGES: usize = 25;
const MAX_USES: usize = 100;
const MAX_TEXT: usize = 300;
const MAX_NAMES: usize = 100;
/// Bytes after which a review names the files that are left instead of describing them.
const MAX_ANSWER: usize = 60_000;

const INSTRUCTIONS: &str = "Reviews code changes by meaning instead of by line. Before you rename, delete or give new \
    parameters to a function, method or class, call find_uses. After you edit, call review_changes to see what the edit does, \
    and find_broken_uses for code elsewhere that it breaks.";

pub struct Server {
    /// The project. Tools cannot name another one.
    pub root: String,
    /// Where the parsers are.
    pub wasm_dir: String,
}

struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

fn failure(code: i64, message: impl Into<String>) -> Failure {
    Failure { code, message: message.into(), data: None }
}

fn reply(id: Value, result: Result<Value, Failure>) -> Value {
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(Failure { code, message, data }) => {
            let mut error = json!({"code": code, "message": message});
            if let Some(data) = data { error["data"] = data; }
            json!({"jsonrpc": "2.0", "id": id, "error": error})
        }
    }
}

impl Server {
    /// The reply to one message, on one line, or `None` for a notification.
    pub fn answer(&self, message: &str) -> Option<String> {
        match serde_json::from_str::<Value>(message) {
            Err(error) => Some(reply(Value::Null, Err(failure(PARSE_ERROR, format!("Not valid JSON: {error}"))))),
            // Protocol 2025-03-26 lets a client send several at once.
            Ok(Value::Array(messages)) if !messages.is_empty() => {
                let replies: Vec<Value> = messages.iter().filter_map(|message| self.answer_one(message)).collect();
                (!replies.is_empty()).then(|| Value::Array(replies))
            }
            Ok(message) => self.answer_one(&message),
        }.map(|reply| reply.to_string())
    }

    fn answer_one(&self, message: &Value) -> Option<Value> {
        match (message.get("id"), message["method"].as_str()) {
            // A notification, or a reply to a question this server never asks.
            (None, Some(_)) => None,
            (Some(_), None) if message.get("result").is_some() || message.get("error").is_some() => None,
            (Some(id), Some(method)) if id.is_string() || id.is_i64() || id.is_u64() =>
                Some(reply(id.clone(), self.handle(method, &message["params"]))),
            _ => Some(reply(Value::Null, Err(failure(INVALID_REQUEST, "Not a JSON-RPC request")))),
        }
    }

    fn handle(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let identity = json!({"name": "intentumdiff", "version": env!("CARGO_PKG_VERSION")});
        let meta = &params["_meta"];
        let modern = match meta.get(VERSION_KEY) {
            None => method == "server/discover",
            Some(version) if version == MODERN => true,
            Some(version) => return Err(Failure {
                data: Some(json!({"supported": [MODERN], "requested": version})),
                ..failure(UNSUPPORTED_VERSION, "Unsupported protocol version")
            }),
        };
        if modern && !(meta[VERSION_KEY].is_string() && meta[CAPABILITIES_KEY].is_object()) {
            return Err(failure(INVALID_PARAMS, format!("_meta must have {VERSION_KEY} and {CAPABILITIES_KEY}")));
        }
        let mut result = match method {
            "initialize" if !modern => {
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                let version = LEGACY.iter().find(|version| **version == asked).unwrap_or(&LEGACY[0]);
                return Ok(json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": identity,
                    "instructions": INSTRUCTIONS}));
            }
            "ping" if !modern => return Ok(json!({})),
            "server/discover" => json!({"supportedVersions": [MODERN], "capabilities": {"tools": {}}, "instructions": INSTRUCTIONS}),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => self.call(params)?,
            _ => return Err(failure(METHOD_NOT_FOUND, format!("Unknown method: {method}"))),
        };
        if modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": identity});
            if method != "tools/call" {
                result["ttlMs"] = json!(CACHED_MS);
                result["cacheScope"] = json!("public");
            }
        }
        Ok(result)
    }

    fn call(&self, params: &Value) -> Result<Value, Failure> {
        let name = params["name"].as_str().ok_or_else(|| failure(INVALID_PARAMS, "A tool call needs a name"))?;
        let tools = tools();
        let tool = tools.iter().find(|tool| tool["name"] == name)
            .ok_or_else(|| failure(INVALID_PARAMS, format!("Unknown tool: {name}")))?;
        let none = Map::new();
        let arguments = match &params["arguments"] {
            Value::Null => &none,
            Value::Object(arguments) => arguments,
            _ => return Err(failure(INVALID_PARAMS, "arguments must be an object")),
        };
        // What the model can put right is said to the model, not to the program around it.
        let outcome = check(&tool["inputSchema"], arguments).and_then(|()| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(name, arguments)))
                .unwrap_or_else(|_| Err("The review stopped on an internal error.".to_owned()))
        });
        let failed = outcome.is_err();
        let text = outcome.unwrap_or_else(|error| error);
        Ok(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
    }

    fn run(&self, tool: &str, arguments: &Map<String, Value>) -> Result<String, String> {
        let text = |name: &str| arguments.get(name).and_then(Value::as_str);
        let depth = arguments.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize;
        let new = text("new").unwrap_or("");
        let old = text("old").unwrap_or(if new.is_empty() || new.starts_with(':') { "HEAD" } else { "HEAD~1" });
        match tool {
            "review_changes" => {
                let sources = crate::git_source::changed_sources_for_review(&self.root, old, new)
                    .map_err(|reason| format!("Could not review the change: {reason}"))?;
                let raw = crate::live_server::review_changed_sources(&sources, &self.root, old, new, "{}", &self.wasm_dir)?;
                let mut review: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                let read: std::collections::HashSet<&str> = sources.iter().filter_map(|source| source[3].as_str()).collect();
                let mut left_out = crate::git_source::changed_paths(&self.root, old, new)?;
                left_out.retain(|path| !read.contains(path.as_str()));
                if review["fallback"].is_null() { review["metadata"]["binary_files"] = json!(left_out); }
                changes_text(&review, text("file"))
            }
            "review_edit" => {
                let path = text("path").unwrap_or("");
                let raw = crate::live_server::live_diff_contents_impl(&self.root, path, text("old_text").unwrap_or(""),
                    text("new_text").unwrap_or(""), "{}", &self.wasm_dir)?;
                let result: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                if let Some(reason) = result["fallback"].as_str() { return Err(format!("Could not review {path}: {reason}")); }
                let mut out = String::new();
                let diff = &result["diff"];
                protected_text(&mut out, items(&diff["guardrail_violations"]));
                file_text(&mut out, diff, path);
                Ok(out)
            }
            "find_broken_uses" => {
                let graph = crate::impact_graph::impact_review_impl(&self.root, old, new, depth)?;
                crate::cli_presentation::render_cli_impact_impl(&json!({"graph": graph, "width": 300, "color": false, "limit": MAX_USES}).to_string())
            }
            "find_uses" => {
                let (file, name) = (text("file").unwrap_or(""), text("name").unwrap_or(""));
                crate::impact_graph::symbol_uses_impl(&self.root, file, name, depth).map(|graph| uses_text(&graph))
            }
            _ => Err(format!("Unknown tool: {tool}")),
        }
    }
}

/// The reply to one message, or null when there is none, for hosts that reach the core over the C ABI.
pub fn mcp_answer_impl(message: &str, root: &str, wasm_dir: &str) -> Value {
    Server { root: root.to_owned(), wasm_dir: wasm_dir.to_owned() }.answer(message).map_or(Value::Null, Value::String)
}

fn tools() -> Vec<Value> {
    let tool = |name: &str, title: &str, description: &str, properties: Value, required: &[&str]| json!({
        "name": name, "title": title, "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
    });
    let string = |description: &str| json!({"type": "string", "description": description});
    let old = string("Git ref to compare from. Default: HEAD, or HEAD~1 when new is a commit.");
    let new = string("Git ref to compare to. Default: the working tree, new files included. \":staged\" is the index, \
        \":unpushed\" the commits not pushed yet.");
    let depth = json!({"type": "integer", "minimum": 1, "maximum": 20,
        "description": "1 (the default) is the direct users, 2 adds the users of those, and so on."});
    vec![
        tool("review_changes", "Review changes",
            "Say what a Git change does, file by file: functions renamed, moved or given another signature, values changed, \
             files where only the formatting differs. Changes to protected settings come first.",
            json!({"old": old, "new": new, "file": string("Only this file, relative to the repository.")}), &[]),
        tool("review_edit", "Review an edit",
            "Say what changes between two versions of one file's text, before anything is written.",
            json!({"path": string("The file's path. Its name and extension choose the language."),
                "old_text": string("The whole text before."), "new_text": string("The whole text after.")}),
            &["path", "old_text", "new_text"]),
        tool("find_broken_uses", "Find what a change broke",
            "List the code that uses functions, methods and classes a Git change deleted, renamed, moved or gave other \
             parameters, in files it did not touch too. Python, JavaScript and TypeScript. Uses through values of unknown type or \
             names built at run time are not seen, so an empty list is not proof that nothing broke.",
            json!({"old": old, "new": new, "depth": depth}), &[]),
        tool("find_uses", "Find uses",
            "List the code that uses one function, method or class in the working tree, by the language's own import and scope \
             rules, so other things with the same name are left out. Python, JavaScript and TypeScript. Uses through values of \
             unknown type or names built at run time are not listed.",
            json!({"file": string("The file that defines it, relative to the repository."),
                "name": string("Its name, such as total, or Cart.add for a method."), "depth": depth}),
            &["file", "name"]),
    ]
}

/// Arguments against the few JSON Schema words the tools use.
fn check(schema: &Value, arguments: &Map<String, Value>) -> Result<(), String> {
    for name in items(&schema["required"]).iter().filter_map(Value::as_str) {
        if !arguments.contains_key(name) { return Err(format!("The argument {name} is missing.")); }
    }
    for (name, value) in arguments {
        let Some(property) = schema["properties"].get(name) else {
            let known: Vec<&str> = schema["properties"].as_object().into_iter().flatten().map(|(name, _)| name.as_str()).collect();
            return Err(format!("There is no argument {name}. Known: {}.", known.join(", ")));
        };
        if property["type"] == "string" && !value.is_string() { return Err(format!("{name} must be a string.")); }
        if property["type"] == "integer" {
            let within = |n: u64| (property["minimum"].as_u64().unwrap_or(0)..=property["maximum"].as_u64().unwrap_or(u64::MAX)).contains(&n);
            if !value.as_u64().is_some_and(within) {
                return Err(format!("{name} must be a whole number from {} to {}.", property["minimum"], property["maximum"]));
            }
        }
    }
    Ok(())
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// One line, cut when long.
fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_TEXT { return line; }
    line.chars().take(MAX_TEXT).chain("...".chars()).collect()
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn changes_text(review: &Value, only: Option<&str>) -> Result<String, String> {
    if let Some(reason) = review["fallback"].as_str() { return Err(format!("Could not review the change: {reason}")); }
    let commit = review.get("commit_diff").unwrap_or(review);
    let about = |diff: &&Value| only.is_none_or(|file| diff["new_filename"] == file || diff["old_filename"] == file);
    let diffs: Vec<&Value> = items(&commit["file_diffs"]).iter().filter(about).collect();
    let binary: Vec<&str> = items(&review["metadata"]["binary_files"]).iter().filter_map(Value::as_str)
        .filter(|path| only.is_none_or(|file| file == *path)).collect();
    if diffs.is_empty() && binary.is_empty() {
        return Ok(only.map_or("Nothing changed.\n".to_owned(), |file| format!("{file} did not change.\n")));
    }
    let mut out = format!("{} changed.\n", count(diffs.len() + binary.len(), "file"));
    let guarded: Vec<Value> = items(&commit["guardrail_violations"]).iter()
        .filter(|found| only.is_none_or(|file| found["file"] == file)).cloned().collect();
    protected_text(&mut out, &guarded);
    let across: Vec<&Value> = items(&commit["cross_file_changes"]).iter()
        .filter(|change| only.is_none_or(|file| change["old_file"] == file || change["new_file"] == file)).collect();
    if !across.is_empty() {
        out.push_str("\nBetween files:\n");
        for change in across.iter().take(MAX_CHANGES) {
            out.push_str(&format!("- {}\n", short(change["description"].as_str().unwrap_or(""))));
        }
        more(&mut out, across.len(), MAX_CHANGES, "change");
    }
    let name = |diff: &Value| diff["new_filename"].as_str().or(diff["old_filename"].as_str()).unwrap_or("").to_owned();
    let mut rest = Vec::new();
    for (at, diff) in diffs.iter().enumerate() {
        if at < MAX_FILES && out.len() < MAX_ANSWER { file_text(&mut out, diff, &name(diff)); } else { rest.push(name(diff)); }
    }
    if !rest.is_empty() { out.push_str(&format!("\nNot shown, ask for them with file: {}\n", names(&rest))); }
    if !binary.is_empty() { out.push_str(&format!("\nNot reviewed, not text: {}\n", names(&binary))); }
    Ok(out)
}

fn names<T: AsRef<str>>(all: &[T]) -> String {
    let shown = all.iter().take(MAX_NAMES).map(AsRef::as_ref).collect::<Vec<_>>().join(", ");
    if all.len() > MAX_NAMES { format!("{shown} and {} more", all.len() - MAX_NAMES) } else { shown }
}

fn more(out: &mut String, all: usize, shown: usize, what: &str) {
    if all > shown { out.push_str(&format!("- and {} more {what}{}\n", all - shown, if all - shown == 1 { "" } else { "s" })); }
}

fn protected_text(out: &mut String, violations: &[Value]) {
    if violations.is_empty() { return; }
    out.push_str("\nProtected settings changed:\n");
    for found in violations.iter().take(MAX_USES) {
        let part = |name: &str| found[name].as_str().unwrap_or("");
        let values = if found["old_value"].is_null() && found["new_value"].is_null() { String::new() }
            else { format!("({} -> {})", found["old_value"], found["new_value"]) };
        out.push_str(&format!("- [{}] {} {}: {}{}\n", part("severity"), part("file"), part("semantic_path"),
            short(part("message")), if values.is_empty() { String::new() } else { format!(" {}", short(&values)) }));
    }
    more(out, violations.len(), MAX_USES, "protected setting");
}

/// What happened in one file.
fn file_text(out: &mut String, diff: &Value, name: &str) {
    let changes = items(&diff["changes"]);
    let mut notes: Vec<String> = Vec::new();
    match diff["metadata"]["file_lifecycle"].as_str() {
        Some("modified") | None => {}
        Some(lifecycle) => notes.push(lifecycle.to_owned()),
    }
    let old = diff["old_filename"].as_str().filter(|old| !old.is_empty() && *old != name);
    if let Some(old) = old { notes.push(format!("was {old}")); }
    let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
    out.push_str(&format!("\n{name}{notes}\n"));
    let not_reviewed = crate::source_fallback::not_reviewed_reason(diff);
    if let Some(reason) = not_reviewed {
        out.push_str(&format!("- Not reviewed, read this file yourself: {}\n", short(reason)));
    } else if diff["completeness"] == "incomplete" {
        let message = diff["incomplete"]["message"].as_str().unwrap_or("part of the change could not be explained");
        out.push_str(&format!("- Incomplete review, read this file yourself: {}\n", short(message)));
    }
    if diff["is_fallback"] == true && not_reviewed.is_none() { out.push_str("- Compared as text, without a parser for this language.\n"); }
    let errors = items(&diff["parse_errors"]).len();
    if errors > 0 && not_reviewed.is_none() { out.push_str(&format!("- The parser reported {}.\n", count(errors, "problem"))); }
    if changes.is_empty() && diff["completeness"] != "incomplete" && not_reviewed.is_none() {
        out.push_str(if diff["is_style_only"] == true { "- Only the formatting changed.\n" } else { "- No change in meaning.\n" });
    }
    for change in changes.iter().take(MAX_CHANGES) {
        let line = |side: &str| change[side]["position"]["start_line"].as_u64().map(|line| line + 1);
        let place = line("new_node").map(|line| format!("line {line}: "))
            .or_else(|| line("old_node").map(|line| format!("old line {line}: "))).unwrap_or_default();
        out.push_str(&format!("- {place}{}\n", short(change["description"].as_str().unwrap_or(""))));
    }
    more(out, changes.len(), MAX_CHANGES, "change");
}

fn uses_text(graph: &Value) -> String {
    let nodes = items(&graph["nodes"]);
    let Some(start) = nodes.iter().find(|node| !node["change"].is_null()) else {
        let reason = graph["not_followed"][0]["reason"].as_str().unwrap_or("not_supported").replace('_', " ");
        return format!("Its uses cannot be followed: {reason}.\n");
    };
    let part = |node: &Value, name: &str| node[name].as_str().unwrap_or("").to_owned();
    // By step, then by place, each line once.
    let mut places = std::collections::BTreeMap::new();
    for edge in items(&graph["edges"]) {
        let (file, owner) = edge["affected"].as_str().and_then(|id| id.split_once("::")).unwrap_or_default();
        for line in items(&edge["lines"]).iter().filter_map(Value::as_u64) {
            let how = match edge["reason"].as_str() {
                Some("import_statement") => "imports it".to_owned(),
                _ if owner.is_empty() => "at the top level".to_owned(),
                _ => format!("in {owner}"),
            };
            let used = edge["used"].as_str().and_then(|id| id.split_once("::")).map_or("", |(_, name)| name);
            let doubt = if edge["confidence"] == "likely" { " (likely, through import *)" } else { "" };
            let through = if edge["step"].as_u64() > Some(1) { format!(", uses {used}") } else { String::new() };
            places.entry((edge["step"].as_u64().unwrap_or(1), file, line + 1)).or_insert(format!("{how}{through}{doubt}"));
        }
    }
    let mut out = format!("{} in {}: {} found.\n", part(start, "name"), part(start, "file"), count(places.len(), "use"));
    for ((_, file, line), how) in places.iter().take(MAX_USES) { out.push_str(&format!("- {file}:{line} {how}\n")); }
    more(&mut out, places.len(), MAX_USES, "use");
    let same = start["name_only_matches"].as_u64().unwrap_or(0) as usize;
    if same > 0 {
        out.push_str(&format!("{} of the same name could not be tied to it. Search for the name to check.\n", count(same, "other use")));
    }
    for limit in crate::cli_presentation::graph_limits(graph) { out.push_str(&format!("{limit}\n")); }
    let unread: Vec<String> = items(&graph["unread_files"]).iter().map(|file| part(file, "path")).collect();
    if !unread.is_empty() { out.push_str(&format!("Not read in full, so uses may be missing: {}\n", names(&unread))); }
    out
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
