//! Human-facing CLI presentation shared by native and C-ABI consumers.
//! Formats an authoritative diff DTO; never parses source or decides equivalence.
use rich::{ColorSystem, Console, Panel, Table, Text};
use rich::console::Overflow;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Request {
    diff: Diff,
    width: usize,
    color: bool,
}
#[derive(Deserialize)]
struct Diff {
    changes: Vec<Change>,
    #[serde(default)] change_groups: Vec<Value>,
    has_semantic_changes: bool,
    is_style_only: bool,
    is_fallback: bool,
    #[serde(default)] old_filename: String,
    #[serde(default)] new_filename: String,
    #[serde(default)] language: String,
    #[serde(default)] staging_status: Option<String>,
    #[serde(default)] parse_errors: Vec<Value>,
    #[serde(default)] guardrail_violations: Vec<Violation>,
    #[serde(default)] completeness: Option<String>,
    #[serde(default)] incomplete: Option<Incomplete>,
}
#[derive(Deserialize)]
struct Incomplete {
    message: String,
    #[serde(default)] reason: String,
}
#[derive(Deserialize)]
struct Change {
    change_type: String,
    #[serde(default)] description: String,
}
#[derive(Deserialize)]
struct Violation {
    severity: String,
    message: String,
    #[serde(default)] file: String,
    #[serde(default)] semantic_path: String,
    #[serde(default)] old_value: Value,
    #[serde(default)] new_value: Value,
}

// Literal Text prevents markup interpretation; make terminal controls visible too.
fn literal(value: &str) -> String {
    value.chars().flat_map(|c| {
        if c.is_control() && c != '\n' && c != '\t' { c.escape_default().collect::<Vec<_>>() }
        else { vec![c] }
    }).collect()
}
fn text(value: &str) -> Text { Text::new(literal(value)).overflow(Overflow::Fold) }
fn styled(value: &str, style: &str) -> Text {
    let mut result = Text::new("").overflow(Overflow::Fold);
    result.append(&literal(value), Some(style.to_owned().into()));
    result
}
fn console(width: usize, color: bool) -> Console {
    Console::builder().width(width).force_terminal(color)
        .color_system(if color { Some(ColorSystem::Standard) } else { None })
        .no_color(!color).markup(false).build()
}
fn append(output: &mut String, console: &Console, item: &dyn rich::Renderable) {
    output.push_str(console.render_to_string(item).trim_end_matches('\n'));
    output.push('\n');
}

/// Render `{diff: SemanticDiff, width: 16..=300, color: bool}` as terminal text.
/// The caller owns terminal detection, stdout/stderr selection and filesystem I/O.
/// Malformed DTOs are errors, never a fabricated "no changes" result.
pub fn render_cli_review_impl(request_json: &str) -> Result<String, String> {
    let request: Request = serde_json::from_str(request_json).map_err(|e| format!("CLI presentation: {e}"))?;
    if !(16..=300).contains(&request.width) { return Err("CLI width must be between 16 and 300".into()); }
    let diff = request.diff;
    let console = console(request.width, request.color);
    let mut output = String::new();
    if !diff.guardrail_violations.is_empty() {
        let mut table = Table::new().title("Protected semantic changes");
        table.add_column("Severity").add_column("Location").add_column("Message / value");
        for item in &diff.guardrail_violations {
            let values = if item.old_value.is_null() && item.new_value.is_null() { String::new() }
                else { format!("\n{} -> {}", item.old_value, item.new_value) };
            if request.width < 60 {
                let details = format!("{}\n{}::{}\n{}{values}", item.severity.to_uppercase(), item.file, item.semantic_path, item.message);
                append(&mut output, &console, &Panel::new(Box::new(text(&details))).title("Guardrail").border_style("red"));
            } else {
                table.add_row_text(vec![styled(&item.severity.to_uppercase(), "bold red"),
                    text(&format!("{}::{}", item.file, item.semantic_path)), text(&format!("{}{values}", item.message))]);
            }
        }
        if request.width >= 60 { append(&mut output, &console, &table); }
    }
    let incomplete_message = diff.incomplete.as_ref().map(|item| item.message.clone())
        .filter(|_| diff.completeness.as_deref() == Some("incomplete"));
    let (title, state, style) = if let Some(message) = incomplete_message.as_deref() {
        // Core-authored report-a-bug text (#252); never a clean "no changes" panel.
        let partial = diff.incomplete.as_ref().is_some_and(|item| item.reason == crate::partial_review::REASON_UNREAD_PARTS);
        (if partial { "Partial review" } else { "Incomplete review" }, message, "yellow")
    } else if diff.is_fallback {
        ("Source fallback", "Semantic equivalence unknown; source changes require review.", "yellow")
    } else if diff.is_style_only && (!diff.changes.is_empty()
        || diff.change_groups.iter().any(|group| group["kind"] == "IGNORED_STYLE")) {
        ("Style-only change", "Formatting changed; no semantic differences were found.", "yellow")
    } else if !diff.has_semantic_changes && diff.changes.is_empty() {
        ("No changes detected", "No semantic differences were found.", "green")
    } else { ("Semantic diff", "", "cyan") };
    let mut summary = text(state);
    if !state.is_empty() { summary.append("\n", None); }
    for (label, value) in [("Old", &diff.old_filename), ("New", &diff.new_filename), ("Language", &diff.language)] {
        summary.append(&format!("{label}: {}\n", literal(value)), None);
    }
    if let Some(scope) = &diff.staging_status {
        summary.append(&format!("Scope: {}\n", literal(&scope.replace('_', " "))), None);
    }
    summary.append(&format!("Changes: {}", diff.changes.len()), None);
    let panel = Panel::new(Box::new(summary)).title_as_text(styled(title, &format!("bold {style}"))).border_style(style);
    append(&mut output, &console, &panel);
    if !diff.parse_errors.is_empty() {
        append(&mut output, &console, &styled(&format!("Parse warnings: {}", diff.parse_errors.len()), "yellow"));
    }
    if !diff.changes.is_empty() {
        let mut table = Table::new();
        table.add_column("Type").add_column("Description");
        for change in &diff.changes {
            let style = match change.change_type.as_str() {
                "ADDITION" => "green", "DELETION" => "red", "MODIFICATION" => "yellow",
                "MOVE" => "cyan", "REFACTORING" => "magenta", _ => "white",
            };
            if request.width < 40 {
                let details = format!("{}\n{}", change.change_type, change.description);
                append(&mut output, &console, &Panel::new(Box::new(text(&details))).title("Change").border_style(style));
            } else {
                table.add_row_text(vec![styled(&change.change_type, style), text(&change.description)]);
            }
        }
        if request.width >= 40 { append(&mut output, &console, &table); }
    }
    Ok(output)
}

#[derive(Deserialize)]
struct ImpactRequest {
    graph: ImpactGraph,
    width: usize,
    color: bool,
    /// List at most this many uses, and this many lines of each. The totals still count all.
    #[serde(default)] limit: Option<usize>,
}
#[derive(Deserialize)]
struct ImpactGraph {
    nodes: Vec<ImpactNode>,
    edges: Vec<ImpactEdge>,
    not_followed: Vec<Skipped>,
    unread_files: Vec<Unread>,
    #[serde(default)] other_languages: Vec<String>,
}
#[derive(Deserialize)]
struct ImpactNode {
    id: String,
    file: String,
    name: String,
    change: Option<String>,
    #[serde(default)] now: Option<Destination>,
}
#[derive(Deserialize)]
struct Destination { file: String, name: String }
#[derive(Deserialize)]
struct ImpactEdge {
    used: String,
    /// How many steps from the change this use is.
    step: usize,
    affected: String,
    reason: String,
    confidence: String,
    lines: Vec<usize>,
}
#[derive(Deserialize)]
struct Skipped { file: String, name: String, reason: String }
#[derive(Deserialize)]
struct Unread { path: String, code: String }

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What a command prints for a review of many files.
#[derive(serde::Serialize)]
pub struct CliOutput {
    pub stdout: String,
    pub stderr: String,
}

#[derive(Deserialize)]
struct CommitReviewRequest {
    review: Value,
    #[serde(default)] file: Option<String>,
    #[serde(default)] json: bool,
}

/// The output of `tree`, `pairs` and `git` for a review `{commit_diff, metadata}`: all of it as
/// JSON, or a line per file. *file* keeps the lines of one file only.
pub fn commit_review_output(review: &Value, file: Option<&str>, json: bool) -> Result<CliOutput, String> {
    if let Some(reason) = review["fallback"].as_str() {
        return Err(format!("the native engine did not produce a review: {reason}"));
    }
    let commit_diff = review.get("commit_diff").unwrap_or(review);
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let stderr = list(&review["metadata"]["binary_files"]).iter()
        .map(|path| format!("not reviewed, not a text file: {}\n", path.as_str().unwrap_or_default()))
        .collect();
    if json {
        let text = serde_json::to_string_pretty(commit_diff).map_err(|e| e.to_string())?;
        return Ok(CliOutput { stdout: text + "\n", stderr });
    }

    let mut stdout = String::new();
    let (mut shown, mut total) = (0, 0);
    for diff in list(&commit_diff["file_diffs"]) {
        let (old, new) = (diff["old_filename"].as_str(), diff["new_filename"].as_str());
        let name = new.or(old).unwrap_or("<unknown>");
        if file.is_some_and(|wanted| name != wanted && old != Some(wanted)) { continue; }
        let changes = list(&diff["changes"]).len();
        shown += 1;
        total += changes;
        let not_reviewed = crate::source_fallback::not_reviewed_reason(&diff)
            .map(|reason| format!(", not reviewed: {reason}")).unwrap_or_default();
        stdout.push_str(&format!("{name}: {changes} change(s){not_reviewed}\n"));
    }
    stdout.push_str(&format!("{shown} file(s), {total} change(s)"));
    for (key, label) in [("cross_file_changes", "cross-file change(s)"), ("guardrail_violations", "guardrail violation(s)")] {
        let count = list(&commit_diff[key]).len();
        if count > 0 { stdout.push_str(&format!(", {count} {label}")); }
    }
    stdout.push('\n');
    Ok(CliOutput { stdout, stderr })
}

/// [`commit_review_output`] for a request `{review, file, json}`, as `{stdout, stderr}`.
pub fn render_cli_commit_review_impl(request_json: &str) -> Result<String, String> {
    let request: CommitReviewRequest =
        serde_json::from_str(request_json).map_err(|e| format!("invalid CLI commit review request: {e}"))?;
    let output = commit_review_output(&request.review, request.file.as_deref(), request.json)?;
    serde_json::to_string(&output).map_err(|e| e.to_string())
}

/// The first few of a list, and how many more there are.
fn listed(items: &[String]) -> String {
    const SHOWN: usize = 5;
    let mut out = items.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > SHOWN { out.push_str(&format!(" and {} more", items.len() - SHOWN)); }
    out
}

/// What was not followed, as sentences.
fn limits(skipped: &[Skipped]) -> Vec<String> {
    let mut out = Vec::new();
    for (reason, what) in [("special_method", "Python calls these itself, so uses may be missing"),
        ("affected_class_or_nested_function", "Users of these were not looked for")] {
        let names: Vec<String> = skipped.iter().filter(|s| s.reason == reason).map(|s| s.name.clone()).collect();
        if !names.is_empty() { out.push(format!("{what}: {}", listed(&names))); }
    }
    let rest: Vec<String> = skipped.iter()
        .filter(|s| !matches!(s.reason.as_str(), "special_method" | "affected_class_or_nested_function"))
        .map(|s| format!("{} in {} ({})", s.name, s.file, s.reason)).collect();
    if !rest.is_empty() { out.push(format!("Not followed: {}", listed(&rest))); }
    out
}

/// The sentences a graph's `not_followed` gives.
pub(crate) fn graph_limits(graph: &Value) -> Vec<String> {
    limits(&serde_json::from_value::<Vec<Skipped>>(graph["not_followed"].clone()).unwrap_or_default())
}

/// The impact graph as text for a terminal. Lines are shown counting from 1, as editors do.
pub fn render_cli_impact_impl(request_json: &str) -> Result<String, String> {
    let request: ImpactRequest = serde_json::from_str(request_json).map_err(|e| format!("invalid CLI impact request: {e}"))?;
    if !(16..=300).contains(&request.width) { return Err("CLI width must be between 16 and 300".to_owned()); }
    let console = console(request.width, request.color);
    let graph = request.graph;
    let mut output = String::new();
    let mut line = |parts: &[(&str, &str)]| {
        let mut row = Text::new("").overflow(Overflow::Fold);
        for (value, style) in parts {
            row.append(&literal(value), (!style.is_empty()).then(|| (*style).to_owned().into()));
        }
        append(&mut output, &console, &row);
    };
    let nodes: std::collections::HashMap<&str, &ImpactNode> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let changed: Vec<&ImpactNode> = graph.nodes.iter().filter(|n| n.change.is_some()).collect();
    // What uses each node, with whatever stops a file loading before the uses inside it.
    let mut users: std::collections::HashMap<&str, Vec<(&ImpactEdge, &ImpactNode)>> = std::collections::HashMap::new();
    for edge in &graph.edges {
        let at = nodes.get(edge.affected.as_str()).copied()
            .ok_or_else(|| format!("impact edge to unknown node {}", edge.affected))?;
        users.entry(edge.used.as_str()).or_default().push((edge, at));
    }
    for uses in users.values_mut() {
        uses.sort_by_key(|(edge, at)| (edge.reason != "import_statement", at.file.clone(), edge.lines.first().copied()));
    }
    let mut files = std::collections::BTreeSet::new();
    let (mut places, mut unused) = (0, Vec::new());
    let limit = request.limit.unwrap_or(usize::MAX);
    let (mut shown, mut hidden, mut hidden_failing) = (0, 0, 0);
    // Each node's own users are listed once, so a circle ends.
    let mut listed_once: std::collections::HashSet<&str> = changed.iter().map(|n| n.id.as_str()).collect();
    let (mut direct, mut reached) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    for node in &changed {
        let change = match node.change.as_deref() {
            Some("deleted") if node.now.is_some() => "moved",
            Some("signature") => "signature changed",
            Some(other) => other,
            None => "",
        };
        let Some(uses) = users.get(node.id.as_str()) else {
            unused.push(format!("{} ({change})", node.name));
            continue;
        };
        let now = node.now.as_ref().map(|now| {
            if now.file == node.file { format!(" to {}", now.name) } else { format!(" to {}", now.file) }
        }).unwrap_or_default();
        let any_shown = shown < limit;
        if any_shown { line(&[(&node.name, "bold"), (" ", ""), (change, "yellow"), (&now, "yellow"), ("  ", ""), (&node.file, "dim")]); }
        let mut open: Vec<(usize, &ImpactEdge, &ImpactNode)> = uses.iter().rev().map(|(e, at)| (1, *e, *at)).collect();
        while let Some((step, edge, at)) = open.pop() {
            if step == 1 {
                files.insert(at.file.clone());
                places += edge.lines.len();
                direct.insert(at.id.as_str());
            } else {
                reached.insert(at.id.as_str());
            }
            let mut lines: Vec<String> = edge.lines.iter().take(limit).map(|l| (l + 1).to_string()).collect();
            if edge.lines.len() > limit { lines.push("...".to_owned()); }
            let (what, style) = match edge.reason.as_str() {
                "import_statement" if at.name.is_empty() => ("import will fail".to_owned(), "red"),
                "import_statement" => (format!("import in {} will fail", at.name), "red"),
                "exported_name" => ("still listed in __all__".to_owned(), "red"),
                _ if at.name.is_empty() => ("used at the top of the file".to_owned(), ""),
                _ => (format!("used in {}", at.name), ""),
            };
            let doubt = if edge.confidence == "resolved" { "" } else { " (likely, through import *)" };
            // A function that imports the name and also uses it is continued from the use.
            let used_too = edge.reason == "import_statement" && users.get(edge.used.as_str()).is_some_and(|uses|
                uses.iter().any(|(other, _)| other.affected == edge.affected && other.reason != "import_statement"));
            let further = users.get(at.id.as_str()).filter(|_| !used_too);
            // Under the use nearest to the change.
            let nearest = further.is_some_and(|uses| uses[0].0.step == step + 1);
            let again = if further.is_some() && !(nearest && listed_once.insert(at.id.as_str())) { "  (users listed elsewhere)" } else {
                open.extend(further.into_iter().flatten().rev().map(|(e, at)| (step + 1, *e, *at)));
                ""
            };
            if shown == limit {
                hidden += 1;
                hidden_failing += usize::from(edge.reason == "import_statement");
                continue;
            }
            shown += 1;
            line(&[(&"  ".repeat(step), ""), (&format!("{}:{}", at.file, lines.join(",")), "cyan"), ("  ", ""), (&what, style), (doubt, "dim"), (again, "dim")]);
        }
        if any_shown { line(&[]); }
    }
    if hidden > 0 {
        let failing = if hidden_failing == 0 { String::new() } else { format!(", {} that will fail", count(hidden_failing, "import", "imports")) };
        line(&[(&format!("Not shown: {}{failing}.", count(hidden, "more use", "more uses")), "yellow")]);
    }
    if changed.is_empty() {
        line(&[("No Python function, method or class was deleted, renamed or had its signature changed.", "")]);
    } else if places == 0 {
        line(&[("Nothing found that uses the changed functions.", "")]);
    } else {
        line(&[(&format!("{} to check in {}.", count(places, "place", "places"), count(files.len(), "file", "files")), "bold")]);
        let further = reached.difference(&direct).count();
        if further > 0 {
            line(&[(&format!("{} further on, through those.", count(further, "more place", "more places")), "")]);
        }
    }
    if !unused.is_empty() { line(&[(&format!("No uses found: {}", listed(&unused)), "dim")]); }
    for limit in limits(&graph.not_followed) { line(&[(&limit, "yellow")]); }
    let unread: Vec<String> = graph.unread_files.iter().map(|f| format!("{} ({})", f.path, f.code)).collect();
    if !unread.is_empty() { line(&[(&format!("Not fully read, so uses may be missing: {}", listed(&unread)), "yellow")]); }
    if !graph.other_languages.is_empty() {
        line(&[(&format!("Changed files in other languages, not followed: {}", listed(&graph.other_languages)), "dim")]);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn request() -> Value { json!({"width":80,"color":false,"diff":{
        "changes":[{"change_type":"MODIFICATION","description":"Update [red]name[/red] to 中文"}],
        "has_semantic_changes":true,"is_style_only":false,"is_fallback":false,
        "old_filename":"before.py","new_filename":"after.py","language":"python"}}) }
    #[test]
    fn unchanged_is_not_reported_as_formatting_changed() {
        let mut input = request();
        input["diff"]["changes"] = json!([]);
        input["diff"]["has_semantic_changes"] = json!(false);
        input["diff"]["is_style_only"] = json!(true);
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(output.contains("No changes detected"), "{output}");
        assert!(!output.contains("Formatting changed"), "{output}");
        input["diff"]["change_groups"] = json!([{"kind":"IGNORED_STYLE"}]);
        let styled = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(styled.contains("Style-only change"), "{styled}");
        assert!(styled.contains("Formatting changed"), "{styled}");
    }

    #[test]
    fn literal_plain_and_colored_content() {
        let mut input = request();
        let plain = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(plain.contains("Semantic diff") && plain.contains("MODIFICATION"));
        assert!(plain.contains("[red]name[/red]") && plain.contains("中文"));
        assert!(!plain.contains('\x1b'));
        input["color"] = json!(true);
        assert!(render_cli_review_impl(&input.to_string()).unwrap().contains('\x1b'));
    }
    #[test]
    fn incomplete_review_shows_core_message_not_no_changes() {
        let mut input = request();
        input["diff"]["changes"] = json!([]);
        input["diff"]["has_semantic_changes"] = json!(false);
        input["diff"]["completeness"] = json!("incomplete");
        input["diff"]["incomplete"] = json!({"reason":"unexplained_source_delta",
            "message":crate::completeness::incomplete_message("python"),
            "report_url":crate::completeness::REPORT_URL});
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(output.contains("Incomplete review"), "{output}");
        assert!(output.contains("could not explain"), "{output}");
        assert!(!output.contains("No changes detected"), "{output}");
        // The state, not a stray payload, selects the panel.
        input["diff"]["completeness"] = json!("complete");
        assert!(render_cli_review_impl(&input.to_string()).unwrap().contains("No changes detected"));
    }

    #[test]
    fn fallback_never_claims_semantic_equivalence() {
        let mut input = request(); input["diff"]["is_fallback"] = json!(true);
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(output.contains("Source fallback") && output.contains("Semantic equivalence unknown"));
        assert!(!output.contains("Semantic diff"));
    }
    #[test]
    fn narrow_guardrails_keep_real_zero_values_and_wrap() {
        let mut input = request(); input["width"] = json!(40);
        input["diff"]["changes"][0]["description"] = json!("A deliberately long description that must wrap within the terminal");
        input["diff"]["guardrail_violations"] = json!([{
            "severity":"immutable", "message":"Protected value changed", "file":"policy.json",
            "semantic_path":"threshold", "old_value":0, "new_value":false
        }]);
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(output.contains("IMMUTABLE") && output.contains("false"));
        assert!(output.contains("0 ->"));
        assert!(output.lines().all(|line| line.chars().count() <= 40), "{output}");
    }

    #[test]
    fn minimum_width_preserves_evidence_without_ellipsis() {
        let mut input = request(); input["width"] = json!(16);
        input["diff"]["changes"][0]["description"] = json!("Update important_protected_setting to false");
        input["diff"]["guardrail_violations"] = json!([{
            "severity":"immutable", "message":"Protected value changed", "file":"policy.json",
            "semantic_path":"important_setting", "old_value":0, "new_value":false
        }]);
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(!output.contains('…'), "{output}");
        let compact: String = output.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        for expected in ["IMMUTABLE", "policyjsonimportantsetting", "Protectedvaluechanged", "0false", "Updateimportantprotectedsettingtofalse"] {
            assert!(compact.contains(expected), "missing {expected}: {output}");
        }
        assert!(output.lines().all(|line| line.chars().count() <= 16), "{output}");
    }

    #[test]
    fn malformed_dto_fails_and_controls_are_visible() {
        assert!(render_cli_review_impl(r#"{"diff":{},"width":80,"color":false}"#).is_err());
        let mut input = request(); input["diff"]["new_filename"] = json!("\u{1b}]0;injected\u{7}");
        let output = render_cli_review_impl(&input.to_string()).unwrap();
        assert!(!output.contains('\x1b') && !output.contains('\x07'));
        input["width"] = json!(0);
        assert!(render_cli_review_impl(&input.to_string()).is_err());
    }

    fn impact(graph: Value) -> String {
        render_cli_impact_impl(&json!({"width":100,"color":false,"graph":graph}).to_string()).unwrap()
    }

    #[test]
    fn impact_lists_what_breaks_before_what_is_used() {
        let out = impact(json!({"nodes":[
            {"id":"p::total","file":"price.py","name":"total","change":"renamed","now":{"file":"price.py","name":"sum_up"}},
            {"id":"p::tax","file":"price.py","name":"tax","change":"deleted","now":null},
            {"id":"a::","file":"app.py","name":"","change":null}, {"id":"a::bill","file":"app.py","name":"bill","change":null}],
            "edges":[{"step":1,"used":"p::total","affected":"a::bill","reason":"import","confidence":"resolved","lines":[4,6]},
                {"step":1,"used":"p::total","affected":"a::","reason":"import_statement","confidence":"resolved","lines":[0]}],
            "not_followed":[{"file":"price.py","name":"Cart.__len__","reason":"special_method"}],
            "unread_files":[{"path":"bad.py","code":"syntax_error"}],"other_languages":["a.go"]}));
        let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
        assert_eq!(lines, ["total renamed to sum_up  price.py", "  app.py:1  import will fail", "  app.py:5,7  used in bill", "",
            "3 places to check in 1 file.", "No uses found: tax (deleted)", "Python calls these itself, so uses may be missing: Cart.__len__",
            "Not fully read, so uses may be missing: bad.py (syntax_error)",
            "Changed files in other languages, not followed: a.go"], "{out}");
    }

    #[test]
    fn impact_nests_the_users_of_users_and_ends_a_circle() {
        let node = |id: &str, change: Value| json!({"id":id,"file":format!("{id}.py"),"name":id,"change":change});
        let edge = |step: usize, used: &str, affected: &str| json!({"step":step,"used":used,"affected":affected,"reason":"import","confidence":"resolved","lines":[0]});
        let out = impact(json!({"nodes":[node("total", json!("signature")), node("a", Value::Null), node("b", Value::Null), node("C.m", Value::Null)],
            "edges":[edge(1,"total","a"),edge(1,"total","b"),edge(2,"a","b"),edge(2,"b","a"),edge(2,"b","C.m")],"unread_files":[],
            "not_followed":[{"file":"C.m.py","name":"C.m","reason":"affected_class_or_nested_function"}]}));
        let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
        assert_eq!(lines, ["total signature changed  total.py", "  a.py:1  used in a", "    b.py:1  used in b  (users listed elsewhere)",
            "  b.py:1  used in b", "    C.m.py:1  used in C.m", "    a.py:1  used in a  (users listed elsewhere)", "", "2 places to check in 2 files.",
            "1 more place further on, through those.", "Users of these were not looked for: C.m"], "{out}");
    }

    #[test]
    fn impact_goes_on_from_a_function_whose_own_import_fails() {
        let node = |id: &str, change: Value| json!({"id":id,"file":format!("{id}.py"),"name":id,"change":change});
        let edge = |step: usize, used: &str, affected: &str, reason: &str, line: usize| json!({"step":step,"used":used,
            "affected":affected,"reason":reason,"confidence":"resolved","lines":[line]});
        let show = |edges: Vec<Value>| -> Vec<String> {
            impact(json!({"nodes":[node("total", json!("deleted")), node("bill", Value::Null), node("send", Value::Null)],
                "edges":edges,"unread_files":[],"not_followed":[]})).lines().map(|l| l.trim_end().to_owned()).collect()
        };
        let import = edge(1, "total", "bill", "import_statement", 1);
        let caller = edge(2, "bill", "send", "import", 0);
        assert_eq!(show(vec![import.clone(), caller.clone()]), ["total deleted  total.py",
            "  bill.py:2  import in bill will fail", "    send.py:1  used in send", "",
            "1 place to check in 1 file.", "1 more place further on, through those."]);
        // With a use as well, the callers go under the use, once.
        assert_eq!(show(vec![import, edge(1, "total", "bill", "import", 2), caller])[1..4],
            ["  bill.py:2  import in bill will fail", "  bill.py:3  used in bill", "    send.py:1  used in send"]);
    }

    #[test]
    fn impact_says_when_there_was_nothing_to_follow() {
        let empty = json!({"nodes":[],"edges":[],"not_followed":[],"unread_files":[]});
        assert!(impact(empty).starts_with("No Python function, method or class was deleted"));
        assert!(render_cli_impact_impl("{}").is_err());
    }

    #[test]
    fn a_commit_review_is_a_line_per_file_or_json() {
        let review = json!({"commit_diff":{"file_diffs":[
                {"old_filename":"a.py","new_filename":"b.py","changes":[{},{}]},{"old_filename":"c.py","new_filename":"c.py","changes":[]}],
            "cross_file_changes":[{}],"guardrail_violations":[]},"metadata":{"binary_files":["logo.png"]}});
        let show = |file: Option<&str>, json| commit_review_output(&review, file, json).unwrap();
        assert_eq!(show(None, false).stdout, "b.py: 2 change(s)\nc.py: 0 change(s)\n2 file(s), 2 change(s), 1 cross-file change(s)\n");
        assert_eq!(show(Some("a.py"), false).stdout, "b.py: 2 change(s)\n1 file(s), 2 change(s), 1 cross-file change(s)\n");
        assert_eq!(show(None, true).stderr, "not reviewed, not a text file: logo.png\n");
        assert_eq!(serde_json::from_str::<Value>(&show(None, true).stdout).unwrap(), review["commit_diff"]);
        assert_eq!(commit_review_output(&json!({"fallback":"no parser"}), None, false).err().unwrap(),
            "the native engine did not produce a review: no parser");
    }
}
