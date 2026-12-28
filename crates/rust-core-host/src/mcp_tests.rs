use super::*;

fn server() -> Server {
    Server { root: "/no/such/project".to_owned(), wasm_dir: String::new() }
}

fn ask(message: Value) -> Value {
    serde_json::from_str(&server().answer(&message.to_string()).expect("a reply")).unwrap()
}

fn request(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn modern(version: &str) -> Value {
    json!({VERSION_KEY: version, CAPABILITIES_KEY: {}})
}

#[test]
fn older_clients_open_with_a_handshake() {
    for (asked, answered) in [("2025-06-18", "2025-06-18"), ("2024-11-05", "2024-11-05"), ("1999-01-01", "2025-11-25")] {
        let reply = ask(request("initialize", json!({"protocolVersion": asked, "capabilities": {}})));
        assert_eq!((&reply["id"], &reply["result"]["protocolVersion"]), (&json!(7), &json!(answered)));
        assert_eq!(reply["result"]["capabilities"], json!({"tools": {}}));
    }
    assert_eq!(server().answer(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#), None);
    assert_eq!(ask(request("ping", json!({})))["result"], json!({}));
    let listed = ask(request("tools/list", json!({})));
    assert_eq!(listed["result"].as_object().unwrap().keys().collect::<Vec<_>>(), ["tools"]);
}

#[test]
fn newer_clients_name_the_version_in_each_request() {
    let found = ask(request("server/discover", json!({"_meta": modern("2026-07-28")})));
    assert_eq!(found["result"]["supportedVersions"], json!(["2026-07-28"]));
    let listed = ask(request("tools/list", json!({"_meta": modern("2026-07-28")})));
    for result in [&found["result"], &listed["result"]] {
        assert_eq!((&result["resultType"], &result["cacheScope"]), (&json!("complete"), &json!("public")));
        assert_eq!(result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "intentumdiff");
    }

    let other = ask(request("tools/list", json!({"_meta": modern("2030-01-01")})));
    assert_eq!(other["error"]["code"], UNSUPPORTED_VERSION);
    assert_eq!(other["error"]["data"], json!({"supported": ["2026-07-28"], "requested": "2030-01-01"}));
    let bare = ask(request("tools/list", json!({"_meta": {VERSION_KEY: "2026-07-28"}})));
    assert_eq!(bare["error"]["code"], INVALID_PARAMS);
    assert_eq!(ask(request("server/discover", json!({})))["error"]["code"], INVALID_PARAMS);
    // The handshake is gone from this version.
    assert_eq!(ask(request("initialize", json!({"_meta": modern("2026-07-28")})))["error"]["code"], METHOD_NOT_FOUND);
}

#[test]
fn a_message_that_is_not_a_request_gets_an_error_or_nothing() {
    for (message, code) in [("nonsense", PARSE_ERROR), ("[]", INVALID_REQUEST), ("3", INVALID_REQUEST),
        (r#"{"id":null,"method":"ping"}"#, INVALID_REQUEST), (r#"{"id":1}"#, INVALID_REQUEST)] {
        let reply: Value = serde_json::from_str(&server().answer(message).expect(message)).unwrap();
        assert_eq!((&reply["id"], &reply["error"]["code"]), (&Value::Null, &json!(code)), "{message}");
    }
    assert_eq!(server().answer(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#), None);
    let both = ask(json!([request("ping", json!({})), {"jsonrpc": "2.0", "method": "notifications/initialized"}]));
    assert_eq!(both, json!([{"jsonrpc": "2.0", "id": 7, "result": {}}]));
    assert_eq!(ask(request("resources/list", json!({})))["error"]["code"], METHOD_NOT_FOUND);
}

#[test]
fn a_wrong_question_is_explained_to_the_model() {
    let call = |name: &str, arguments: Value| ask(request("tools/call", json!({"name": name, "arguments": arguments})));
    assert_eq!(call("rm", json!({}))["error"]["code"], INVALID_PARAMS);
    assert_eq!(call("find_uses", json!([]))["error"]["code"], INVALID_PARAMS);
    for (arguments, says) in [
        (json!({"file": "a.py"}), "name is missing"),
        (json!({"file": "a.py", "name": 3}), "name must be a string"),
        (json!({"file": "a.py", "name": "f", "depth": 0}), "from 1 to 20"),
        (json!({"file": "a.py", "name": "f", "depth": "2"}), "from 1 to 20"),
        (json!({"file": "a.py", "name": "f", "path": "x"}), "no argument path"),
        (json!({"file": "a.go", "name": "f"}), "not Python"),
    ] {
        let result = &call("find_uses", arguments)["result"];
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(result["isError"] == true && text.contains(says), "{text}");
    }
    // Not a repository: said, never "nothing changed".
    assert_eq!(call("review_changes", json!({}))["result"]["isError"], true);
}

#[test]
fn every_tool_only_reads_and_describes_its_arguments() {
    for tool in tools() {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        let properties = tool["inputSchema"]["properties"].as_object().unwrap();
        assert!(properties.values().all(|p| p["description"].is_string()), "{tool}");
        for name in items(&tool["inputSchema"]["required"]) { assert!(properties.contains_key(name.as_str().unwrap())); }
    }
}

fn file(name: &str, extra: Value) -> Value {
    let mut diff = json!({"old_filename": name, "new_filename": name, "changes": [], "completeness": "complete",
        "metadata": {"file_lifecycle": "modified"}});
    diff.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    diff
}

#[test]
fn a_review_says_what_it_could_not_do() {
    let review = json!({"commit_diff": {"file_diffs": [
        file("a.py", json!({"is_style_only": true})),
        file("b.py", json!({"completeness": "incomplete", "incomplete": {"message": "Something changed"}})),
        file("c.zz", json!({"is_fallback": true, "changes": [{"description": "Change line 1", "old_node": {"position": {"start_line": 0}}}]})),
        file("d.py", json!({"old_filename": "old.py", "metadata": {"file_lifecycle": "renamed"}})),
    ], "guardrail_violations": [{"file": "k.yaml", "severity": "high", "semantic_path": "spec", "message": "Replicas", "old_value": 1, "new_value": 0}]},
        "metadata": {"binary_files": ["logo.png"]}});
    let text = changes_text(&review, None).unwrap();
    assert_eq!(text, "5 files changed.\n\nProtected settings changed:\n- [high] k.yaml spec: Replicas (1 -> 0)\n\
        \na.py\n- Only the formatting changed.\n\
        \nb.py\n- Incomplete review, read this file yourself: Something changed\n\
        \nc.zz\n- Compared as text, without a parser for this language.\n- old line 1: Change line 1\n\
        \nd.py (renamed, was old.py)\n- No change in meaning.\n\nNot reviewed, not text: logo.png\n");
    assert_eq!(changes_text(&review, Some("a.py")).unwrap(), "1 file changed.\n\na.py\n- Only the formatting changed.\n");
    assert_eq!(changes_text(&review, Some("z.py")).unwrap(), "z.py did not change.\n");
    assert!(changes_text(&json!({"fallback": "no repository"}), None).unwrap_err().contains("no repository"));
}

#[test]
fn a_large_review_is_cut_and_says_so() {
    let changes: Vec<Value> = (0..30).map(|n| json!({"description": format!("{n} {}", "x".repeat(900))})).collect();
    let files: Vec<Value> = (0..70).map(|n| file(&format!("f{n}.py"), json!({"changes": changes}))).collect();
    let text = changes_text(&json!({"commit_diff": {"file_diffs": files}}), None).unwrap();
    assert!(text.contains("- and 5 more changes\n") && text.contains("Not shown, ask for them with file: f60.py, f61.py"), "{text}");
    assert!(text.lines().all(|line| line.chars().count() < 400));
}
