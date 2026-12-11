//! `dif site setup` with no login and no terminal, run through the real binary.

use std::net::TcpListener;
use std::process::{Command, Output, Stdio};

fn setup(extra: &[&str]) -> Output {
    let tmp = tempfile::TempDir::new().unwrap();
    // A port that nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    Command::new(env!("CARGO_BIN_EXE_dif"))
        .args(["site", "setup", "--env", "live"])
        .args(["--origin", "https://example.com"])
        .args(extra)
        .current_dir(tmp.path())
        .stdin(Stdio::null())
        .env("XDG_CONFIG_HOME", tmp.path().join("config"))
        .env("DIF_CLOUD_URL", format!("http://127.0.0.1:{port}"))
        .env_remove("DIF_TOKEN")
        .env_remove("DIF_CLAIM_TOKEN")
        .output()
        .expect("run dif")
}

#[test]
fn off_a_terminal_it_asks_nothing_and_is_not_logged_in() {
    let out = setup(&[]);
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(out.stdout.is_empty());
    assert!(stderr.contains("dif site setup --unclaimed"), "{stderr}");
    assert!(!stderr.contains("How do you want to start"), "{stderr}");
}

#[test]
fn in_json_mode_it_names_the_choices() {
    let out = setup(&["--json"]);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {stdout}"));
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json["error"], "not_logged_in");
    let ids: Vec<&str> = json["choices"]
        .as_array()
        .expect("choices")
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(ids, ["unclaimed", "login"]);
}
