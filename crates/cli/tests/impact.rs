use std::path::Path;
use std::process::{Command, Output};

fn git(repo: &Path, args: &[&str]) {
    let done = Command::new("git").arg("-C").arg(repo)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"]).args(args)
        .output().expect("git");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

fn impact(repo: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_intentumdiff")).env("NO_COLOR", "1")
        .arg("impact").arg(repo).args(args).output().expect("spawn actual native CLI")
}

fn edges(done: &Output) -> Vec<String> {
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let graph: serde_json::Value = serde_json::from_slice(&done.stdout).expect("JSON graph");
    graph["edges"].as_array().unwrap().iter().map(|e| e["affected"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_git_change_is_followed_to_a_file_it_did_not_touch() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let repo = std::env::temp_dir().join(format!("intentumdiff-cli-impact-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("price.py"), "def total(rows):\n    return sum(rows)\n").unwrap();
    std::fs::write(repo.join("app.py"), "from price import total\n\ndef bill():\n    return total([1])\n\ndef send():\n    return bill()\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "before"]);
    std::fs::write(repo.join("price.py"), "RATE = 1\n").unwrap();

    let text = impact(&repo, &[]);
    assert!(text.status.success(), "{}", String::from_utf8_lossy(&text.stderr));
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    let lines: Vec<&str> = text.lines().map(str::trim_end).take(3).collect();
    assert_eq!(lines, ["total deleted  price.py", "  app.py:1  import will fail", "  app.py:4  used in bill"]);

    let users = ["app.py::", "app.py::bill"];
    assert!(edges(&impact(&repo, &["--staged", "--json"])).is_empty(), "nothing is staged yet");
    git(&repo, &["add", "."]);
    assert_eq!(edges(&impact(&repo, &["--staged", "--json"])), users);
    git(&repo, &["commit", "-qm", "after"]);
    assert!(edges(&impact(&repo, &["--json"])).is_empty());
    // An explicit commit is compared with the one before it.
    assert_eq!(edges(&impact(&repo, &["--new", "HEAD", "--json"])), users);

    assert_eq!(edges(&impact(&repo, &["--new", "HEAD", "--json", "--depth", "2"])), ["app.py::", "app.py::bill", "app.py::send"]);
    assert!(!impact(&repo, &["--depth", "0"]).status.success());

    let unknown = impact(&repo, &["--old", "nowhere"]);
    assert!(!unknown.status.success());
    assert!(!unknown.stderr.is_empty());
    assert!(!impact(&repo, &["--staged", "--unpushed"]).status.success(), "one scope at a time");
    let _ = std::fs::remove_dir_all(repo);
}
