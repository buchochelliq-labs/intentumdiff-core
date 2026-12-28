use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn git(repo: &Path, args: &[&str]) {
    let done = Command::new("git").arg("-C").arg(repo)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"]).args(args)
        .output().expect("git");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

/// The text each tool call answers, over one run of the server.
fn talk(repo: &Path, calls: &[(&str, Value)]) -> Vec<String> {
    let mut server = Command::new(env!("CARGO_BIN_EXE_intentumdiff")).arg("mcp").arg(repo)
        .arg("--wasm-dir").arg(repo.join("parsers"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("spawn actual native CLI");
    let mut input = server.stdin.take().unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":"open","method":"initialize","params":{{"protocolVersion":"2025-06-18"}}}}"#).unwrap();
    writeln!(input, "{}\n", r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
    for (id, (name, arguments)) in calls.iter().enumerate() {
        let call = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let done = server.wait_with_output().unwrap();
    assert!(done.status.success());
    let replies: Vec<Value> = String::from_utf8(done.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies.len(), calls.len() + 1, "one line for each request, and nothing else");
    replies[1..].iter().enumerate().map(|(id, reply)| {
        assert_eq!((&reply["id"], &reply["result"]["isError"]), (&json!(id), &json!(false)), "{reply}");
        reply["result"]["content"][0]["text"].as_str().unwrap().to_owned()
    }).collect()
}

#[test]
fn an_agent_can_ask_what_a_change_does_and_breaks() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let repo = std::env::temp_dir().join(format!("intentumdiff-cli-mcp-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("price.py"), "def total(rows):\n    return sum(rows)\n").unwrap();
    std::fs::write(repo.join("app.py"), "from price import total\n\ndef bill():\n    return total([1])\n\ndef send():\n    return bill()\n").unwrap();
    let staged = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("set INTENTUMDIFF_TEST_WASM_DIR to verified parser components");
    std::fs::create_dir_all(repo.join("parsers")).unwrap();
    std::fs::copy(Path::new(&staged).join("python_parser.wasm"), repo.join("parsers/python_parser.wasm")).unwrap();
    std::fs::write(repo.join("parsers/parser_manifest.json"), json!({
        "parsers": {"python": {"plugin_id": "python", "wasm": "python_parser.wasm", "extensions": [".py"]}},
        "extension_index": {".py": "python"},
    }).to_string()).unwrap();
    std::fs::write(repo.join(".gitignore"), "parsers/\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "before"]);

    let uses = |depth: u64| ("find_uses", json!({"file": "price.py", "name": "total", "depth": depth}));
    let answers = talk(&repo, &[("review_changes", json!({})), uses(1), uses(2)]);
    assert_eq!(answers[0], "Nothing changed.\n");
    assert_eq!(answers[1], "total in price.py: 2 uses found.\n- app.py:1 imports it\n- app.py:4 in bill\n");
    assert_eq!(answers[2], "total in price.py: 3 uses found.\n- app.py:1 imports it\n- app.py:4 in bill\n- app.py:7 in send, uses bill\n");

    std::fs::write(repo.join("price.py"), "def total(rows, tax):\n    return sum(rows) * tax\n").unwrap();
    let edit = json!({"path": "x.py", "old_text": "a = 1\n", "new_text": "a = 2\n"});
    let answers = talk(&repo, &[("review_changes", json!({})), ("find_broken_uses", json!({})), ("review_edit", edit)]);
    assert!(answers[0].starts_with("1 file changed.\n") && answers[0].contains("\nprice.py\n- line 1: "), "{}", answers[0]);
    assert!(answers[1].contains("total signature changed") && answers[1].contains("app.py:4  used in bill"), "{}", answers[1]);
    assert!(answers[2].contains("line 1: ") && answers[2].contains("'2'"), "{}", answers[2]);
    let _ = std::fs::remove_dir_all(repo);
}
