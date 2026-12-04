//! Reads from the three data sources.

use crate::cloud::{ApiError, Client, Failure};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn experiment_not_synced() -> Failure {
    Failure::new(
        "experiment_not_synced",
        1,
        "dif analytics does not have this experiment yet; push it and wait for the sync",
    )
}

pub fn dif_db(url: &str, token: Option<String>, request: &Value) -> Result<Value, Failure> {
    Client::new(url, token)
        .post("/v1/results", request)
        .map_err(|e| match e {
            ApiError::Unreachable(msg) => Failure::new(
                "source_unreachable",
                1,
                format!("could not reach dif-db: {msg}"),
            ),
            ApiError::Status {
                status: 401 | 403, ..
            } => Failure::new(
                "source_unauthorized",
                2,
                "dif-db refused the token; set DIF_DB_TOKEN to a query token",
            ),
            ApiError::Status { status, body, .. } => {
                let why = body.get("error").and_then(Value::as_str).unwrap_or("");
                Failure::new(
                    "source_error",
                    1,
                    format!("dif-db answered HTTP {status}: {why}"),
                )
            }
            ApiError::BadBody => Failure::new(
                "source_error",
                1,
                "dif-db returned a body the CLI can't read",
            ),
        })
}

pub fn connector(
    root: &Path,
    command: &[String],
    timeout: Duration,
    request: &Value,
) -> Result<Value, Failure> {
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| {
            Failure::new(
                "connector_not_found",
                1,
                format!("could not start the connector {:?}: {e}", command[0]),
            )
        })?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    // A connector can exit before it reads stdin.
    let _ = stdin.write_all(request.to_string().as_bytes());
    drop(stdin);
    let mut stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::new(
                    "connector_timeout",
                    1,
                    format!("the connector ran longer than {}s", timeout.as_secs()),
                ));
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    match status.code() {
        Some(0) => {}
        Some(2) => {
            return Err(Failure::new(
                "connector_unsupported",
                1,
                "the connector cannot serve this request; see its message above",
            ))
        }
        code => {
            return Err(Failure::new(
                "connector_failed",
                1,
                "the connector failed; see its message above",
            )
            .with("exit_code", json!(code)))
        }
    }
    serde_json::from_slice(&out)
        .map_err(|e| bad_output(format!("stdout is not one JSON object: {e}")))
}

pub fn bad_output(why: String) -> Failure {
    Failure::new(
        "connector_bad_output",
        1,
        format!("the connector's response is not valid: {why}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::fake_server::FakeServer;

    fn script(dir: &Path, body: &str) -> Vec<String> {
        let path = dir.join("connector.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        vec!["sh".into(), path.display().to_string()]
    }

    fn run(body: &str, timeout_ms: u64) -> Result<Value, Failure> {
        let tmp = tempfile::tempdir().unwrap();
        let cmd = script(tmp.path(), body);
        connector(
            tmp.path(),
            &cmd,
            Duration::from_millis(timeout_ms),
            &json!({ "a": 1 }),
        )
    }

    #[test]
    fn connector_gets_the_request_on_stdin() {
        let v = run(r#"cat; echo "" >&2"#, 5000).unwrap();
        assert_eq!(v, json!({ "a": 1 }));
    }

    #[test]
    fn connector_exit_codes_map_to_errors() {
        let code = |body: &str| run(body, 5000).unwrap_err().code;
        assert_eq!(code("exit 2"), "connector_unsupported");
        assert_eq!(code("echo '{}'; exit 3"), "connector_failed");
        assert_eq!(code("echo nope"), "connector_bad_output");
        assert_eq!(run("exit 7", 5000).unwrap_err().to_json()["exit_code"], 7);
        assert_eq!(run("sleep 5", 200).unwrap_err().code, "connector_timeout");
        let tmp = tempfile::tempdir().unwrap();
        let missing = connector(
            tmp.path(),
            &["/no/such/dif-connector".into()],
            Duration::from_secs(1),
            &json!({}),
        );
        assert_eq!(missing.unwrap_err().code, "connector_not_found");
    }

    #[test]
    fn dif_db_errors_map_to_source_codes() {
        let code = |status: u16| {
            let server = FakeServer::start(move |_| (status, r#"{"error":"x"}"#.into()));
            let f = dif_db(&server.url, None, &json!({})).unwrap_err();
            (f.code, f.exit)
        };
        assert_eq!(code(401), ("source_unauthorized", 2));
        assert_eq!(code(403), ("source_unauthorized", 2));
        assert_eq!(code(400), ("source_error", 1));
        assert_eq!(code(503), ("source_error", 1));
        let f = dif_db("http://127.0.0.1:1", None, &json!({})).unwrap_err();
        assert_eq!(f.code, "source_unreachable");
    }
}
