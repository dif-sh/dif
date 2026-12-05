//! `dif conclude --json` flag errors, run through the real binary.

use std::process::Command;

#[test]
fn results_and_results_file_together_are_a_json_usage_error() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dif"))
        .args(["conclude", "exp", "--results", "--results-file", "x"])
        .args(["--decision", "d", "--json"])
        .current_dir(tmp.path())
        .output()
        .expect("run dif");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {stdout}"));
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"], "usage");
    assert_eq!(out.status.code(), Some(2));
}
