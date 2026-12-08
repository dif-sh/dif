//! `dif results <experiment>`: statistics from the data source.

mod git;
mod source;
mod stats;

pub(crate) use git::in_repo;

use super::connect::report_no_workspace;
use super::project::project_session;
use super::CmdError;
use crate::cloud::{print_json, rejected, ApiError, CloudEnv, Failure};
use chrono::{Days, NaiveDate, Utc};
use clap::Args as ClapArgs;
use console::style;
use dif_core::analytics::Metric;
use dif_core::config::DataSource;
use dif_core::paths::METRICS_DIR;
use dif_core::workspace::WorkspaceError;
use dif_core::{ParsedExperiment, Workspace};
use serde_json::{json, Value};
use stats::Range;
use std::process::ExitCode;
use std::time::Duration;

#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Experiment id, active or concluded.
    pub experiment: String,
    /// First day to read (YYYY-MM-DD). Default: the created date.
    #[arg(long)]
    pub from: Option<String>,
    /// Last day to read, included (YYYY-MM-DD). Default: now.
    #[arg(long)]
    pub to: Option<String>,
    /// Project slug, hosted source only. Default: from the git remote.
    #[arg(long)]
    pub project: Option<String>,
}

pub fn run(args: Args, json: bool) -> Result<ExitCode, CmdError> {
    let cwd = std::env::current_dir()?;
    let workspace = match Workspace::load(&cwd) {
        Ok(ws) => ws,
        Err(WorkspaceError::NotFound(_)) => {
            report_no_workspace(json);
            return Ok(ExitCode::from(2));
        }
        Err(e) => return Err(e.into()),
    };
    let query = Query {
        experiment: &args.experiment,
        from: args.from.as_deref(),
        to: args.to.as_deref(),
        project: args.project.as_deref(),
    };
    let value = match fetch(&workspace, &query, &CloudEnv::from_process(), db_token()) {
        Ok(v) => v,
        Err(f) => return Ok(f.report(json)),
    };
    if !print_json(json, &value) {
        print_human(&value);
    }
    Ok(ExitCode::from(0))
}

pub(crate) fn db_token() -> Option<String> {
    std::env::var("DIF_DB_TOKEN")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

pub(crate) struct Query<'a> {
    pub experiment: &'a str,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub project: Option<&'a str>,
}

fn usage(msg: String) -> Failure {
    Failure::new("usage", 2, msg)
}

fn parse_day(flag: &str, s: Option<&str>) -> Result<Option<NaiveDate>, Failure> {
    s.map(|s| {
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map_err(|_| usage(format!("--{flag} {s:?} is not a date (YYYY-MM-DD)")))
    })
    .transpose()
}

fn midnight(d: NaiveDate) -> chrono::DateTime<Utc> {
    d.and_hms_opt(0, 0, 0).expect("midnight").and_utc()
}

fn next_day(d: NaiveDate) -> NaiveDate {
    d.checked_add_days(Days::new(1)).unwrap_or(d)
}

fn range(
    exp: &ParsedExperiment,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    now: chrono::DateTime<Utc>,
) -> Range {
    let start = midnight(from.unwrap_or(exp.spec.created));
    let end = match (to, exp.spec.concluded) {
        (Some(to), _) => midnight(next_day(to)),
        (None, Some(c)) if exp.spec.status != dif_core::Status::Active => midnight(next_day(c)),
        _ => now,
    };
    Range { start, end }
}

/// The `dif results --json` object, or the contract error.
pub(crate) fn fetch(
    ws: &Workspace,
    q: &Query,
    env: &CloudEnv,
    db_token: Option<String>,
) -> Result<Value, Failure> {
    let source = ws
        .config
        .data_source()
        .map_err(|e| Failure::new("data_source_invalid", 2, format!("{e}; run dif validate")))?;
    let from = parse_day("from", q.from)?;
    let to = parse_day("to", q.to)?;
    if let (Some(f), Some(t)) = (from, to) {
        if f > t {
            return Err(usage("--from is after --to".into()));
        }
    }
    let exp = ws
        .active
        .iter()
        .chain(&ws.concluded)
        .find(|p| p.spec.id == q.experiment)
        .ok_or_else(|| {
            Failure::new(
                "experiment_not_found",
                2,
                format!("no experiment {:?} in active/ or concluded/", q.experiment),
            )
        })?;
    let metrics = exp
        .spec
        .metrics
        .ids()
        .into_iter()
        .map(|id| match ws.metric(id) {
            None => Err(Failure::new(
                "metric_not_found",
                2,
                format!("no file {METRICS_DIR}/{id}.yaml"),
            )
            .with("metric", json!(id))),
            Some(m) => m.metric.as_ref().filter(|_| m.valid).ok_or_else(|| {
                Failure::new(
                    "metric_invalid",
                    2,
                    format!("{METRICS_DIR}/{id}.yaml is not valid; run dif validate"),
                )
                .with("metric", json!(id))
            }),
        })
        .collect::<Result<Vec<&Metric>, _>>()?;

    let mut out = match &source {
        DataSource::Hosted => hosted(ws, q, env)?,
        _ => local(
            ws,
            exp,
            &metrics,
            &source,
            range(exp, from, to, Utc::now()),
            db_token,
        )?,
    };
    let synced = out["source"]["synced_commit"].as_str().map(String::from);
    let mut caveats = Vec::new();
    for m in out["metrics"].as_array_mut().into_iter().flatten() {
        let Some(id) = m["id"].as_str().map(String::from) else {
            continue;
        };
        let rel = format!("{METRICS_DIR}/{id}.yaml");
        let (commit, dirty) = match source {
            DataSource::Hosted => git::hosted(&ws.root, &rel, synced.as_deref()),
            _ => git::local(&ws.root, &rel),
        };
        m["definition_commit"] = json!(commit);
        m["definition_dirty"] = json!(dirty);
        if dirty && source == DataSource::Hosted {
            caveats.push(json!(format!(
                "Metric {id}: dif analytics has not synced the local definition."
            )));
        }
    }
    if let Some(list) = out["caveats"].as_array_mut() {
        list.extend(caveats);
    }
    out["ok"] = json!(true);
    Ok(out)
}

fn hosted(ws: &Workspace, q: &Query, env: &CloudEnv) -> Result<Value, Failure> {
    let (client, session, slug) = project_session(Some(&ws.root), q.project, env)?;
    let params: Vec<String> = [("from", q.from), ("to", q.to)]
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| format!("{k}={v}")))
        .collect();
    let mut path = format!(
        "/v1/cli/projects/{slug}/experiments/{}/results",
        q.experiment
    );
    if !params.is_empty() {
        path = format!("{path}?{}", params.join("&"));
    }
    client.get(&path).map_err(|e| match e {
        ApiError::Status { status: 404, .. } if e.code() == Some("experiment_not_found") => {
            source::experiment_not_synced()
        }
        e => rejected(env, &session, e),
    })
}

fn local(
    ws: &Workspace,
    exp: &ParsedExperiment,
    metrics: &[&Metric],
    source: &DataSource,
    mut range: Range,
    db_token: Option<String>,
) -> Result<Value, Failure> {
    let spec = &exp.spec;
    let mut request = stats::request(&spec.id, &spec.variants, &range, metrics);
    let (raw, url) = match source {
        DataSource::DifDb { url } => {
            request["tenant"] = json!(format!("{}.live", ws.config.project));
            (source::dif_db(url, db_token, &request)?, Some(url.as_str()))
        }
        DataSource::Connector {
            command,
            timeout_seconds,
        } => (
            source::connector(
                &ws.root,
                command,
                Duration::from_secs(*timeout_seconds),
                &request,
            )?,
            None,
        ),
        DataSource::Hosted => unreachable!("hosted has its own route"),
    };
    let variants: Vec<&str> = spec.variants.iter().map(|v| v.id.as_str()).collect();
    let answer = stats::parse_response(&raw, &variants, metrics).map_err(|why| match url {
        Some(_) => Failure::new(
            "source_error",
            1,
            format!("dif-db returned a response the CLI can't read: {why}"),
        ),
        None => source::bad_output(why),
    })?;
    // dif-db has no events after `as_of`.
    let as_of = raw["as_of"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis);
    if let (Some(as_of), Some(_)) = (as_of, url) {
        range.end = range.end.min(as_of).max(range.start);
    }
    let now = Utc::now();
    let mut out = stats::body(
        &spec.id,
        &spec.variants,
        metrics,
        &answer,
        range.days(),
        &now.format("%Y-%m-%d").to_string(),
        spec.concluded.is_some(),
    );
    let late = raw["late_events"].as_u64().unwrap_or(0);
    if let (Some(list), Some(_), true) = (out["caveats"].as_array_mut(), url, late > 0) {
        list.push(json!(format!(
            "dif-db left out {late} late events: they are older than the project's horizon. \
             The count is for the whole project in about the last 28 days."
        )));
    }
    out["experiment"] = json!(spec.id);
    out["source"] = json!({
        "type": if url.is_some() { "dif-db" } else { "connector" },
        "url": url,
        "synced_commit": null,
    });
    out["generated_at"] = json!(stats::rfc3339(now));
    out["range"] = range.json();
    out["days"] = json!(range.days());
    out["dashboard_url"] = Value::Null;
    Ok(out)
}

fn fmt_num(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if x.fract() == 0.0 && x.abs() < 1e15 => format!("{x:.0}"),
        Some(x) => format!("{x:.4}"),
        None => "–".into(),
    }
}

fn fmt_lift(v: &Value) -> String {
    v.as_f64().map_or("–".into(), |x| format!("{x:+.1}%"))
}

fn print_human(v: &Value) {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    println!(
        "{} {} · {} days · {} to {}",
        style(text(&v["experiment"])).bold(),
        text(&v["kind"]),
        v["days"],
        text(&v["range"]["start"]),
        text(&v["range"]["end"]),
    );
    println!();
    println!("verdict: {}", style(text(&v["verdict"])).bold());
    for r in v["reasons"].as_array().into_iter().flatten() {
        println!("  {}", text(r));
    }
    println!();
    for a in v["arms"].as_array().into_iter().flatten() {
        println!(
            "  {:<20} weight {:>3}  users {}",
            text(&a["id"]),
            a["weight"],
            a["users"]
        );
    }
    let srm = &v["srm"];
    print!("  SRM p={}", fmt_num(&srm["p_value"]));
    if srm["tripped"] == true {
        print!(
            "  {}",
            style("sample ratio mismatch: do not trust these numbers").red()
        );
    }
    println!();
    for m in v["metrics"].as_array().into_iter().flatten() {
        println!();
        println!(
            "{} ({}, {})",
            style(text(&m["id"])).bold(),
            text(&m["role"]),
            text(&m["kind"])
        );
        if m["status"] == "not_analyzed" {
            println!("  not analyzed: {}", text(&m["reason"]));
            continue;
        }
        for a in m["arms"].as_array().into_iter().flatten() {
            let mut line = format!("  {:<20} {:>10}", text(&a["id"]), fmt_num(&a["value"]));
            if a.get("lift").is_some() {
                let ci = match a["ci95"].as_array().map(Vec::as_slice) {
                    Some([lo, hi]) => format!("[{}, {}]", fmt_lift(lo), fmt_lift(hi)),
                    _ => "–".into(),
                };
                line.push_str(&format!(
                    "  lift {:>7}  95% CI {}  p={}",
                    fmt_lift(&a["lift"]),
                    ci,
                    fmt_num(&a["p_value"])
                ));
            }
            println!("{line}");
        }
    }
    println!();
    let next = &v["next_action"];
    println!("next: {}", text(&next["summary"]));
    if let Some(cmd) = next["command"].as_str() {
        println!("  {cmd}");
    }
    for c in v["caveats"].as_array().into_iter().flatten() {
        println!("{} {}", style("!").yellow(), text(c));
    }
    println!();
    match v["dashboard_url"].as_str() {
        Some(url) => println!("{url}"),
        None => println!("The same experiment can be opened in dif analytics."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::fake_server::FakeServer;

    const EXP: &str = "---\nid: exp\nstatus: active\nowner: a@example.com\nsurface: home\nhypothesis: h\nvariants:\n  - id: control\n    weight: 50\n  - id: variant_a\n    weight: 50\nmetrics:\n  primary: checkout\ncreated: 2026-11-01\n---\n\n## Decision\n";
    const METRIC: &str = "version: 1\nid: checkout\nkind: conversion\nevent: checkout\nwindow_days: 7\ndirection: increase\n";
    const RESPONSE: &str = r#"{"protocol":"dif-connector/1","variants":[{"id":"control","users":100},{"id":"variant_a","users":100}],"contaminated_users":0,"metrics":[{"id":"checkout","variants":[{"id":"control","users_with_value":10,"sum":10,"sum_squares":10},{"id":"variant_a","users_with_value":12,"sum":12,"sum_squares":12}]}],"as_of":1795132800000}"#;

    fn workspace(source: &str) -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in ["dif/experiments/active", "dif/surfaces", "dif/metrics"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(
            root.join("dif/config.yaml"),
            format!("project: shop\ndefault_surface: home\n{source}"),
        )
        .unwrap();
        std::fs::write(root.join("dif/experiments/active/exp.md"), EXP).unwrap();
        std::fs::write(root.join("dif/surfaces/home.md"), "# Surface: home\n").unwrap();
        std::fs::write(root.join("dif/metrics/checkout.yaml"), METRIC).unwrap();
        let ws = Workspace::load(root).unwrap();
        (tmp, ws)
    }

    fn query(experiment: &str) -> Query<'_> {
        Query {
            experiment,
            from: Some("2026-11-01"),
            to: Some("2026-11-30"),
            project: Some("shop"),
        }
    }

    fn env(url: &str) -> CloudEnv {
        CloudEnv {
            config_dir: None,
            token: Some("dif_cli_x".into()),
            cloud_url: Some(url.into()),
        }
    }

    #[test]
    fn dif_db_posts_the_request_with_tenant_and_token() {
        let server = FakeServer::start(|_| (200, RESPONSE.into()));
        let (_tmp, ws) = workspace(&format!(
            "data_source:\n  type: dif-db\n  url: {}\n",
            server.url
        ));
        let out = fetch(&ws, &query("exp"), &env("http://unused"), Some("t".into())).unwrap();
        let reqs = server.requests.lock().unwrap();
        assert_eq!(
            (reqs[0].method.as_str(), reqs[0].path.as_str()),
            ("POST", "/v1/results")
        );
        let sent: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(sent["tenant"], "shop.live");
        assert_eq!(sent["protocol"], "dif-connector/1");
        assert_eq!(
            sent["range"],
            json!({ "start": "2026-11-01T00:00:00Z", "end": "2026-12-01T00:00:00Z" })
        );
        assert_eq!(sent["metrics"][0]["window_days"], 7);
        assert_eq!(out["ok"], true);
        assert_eq!(
            out["source"],
            json!({ "type": "dif-db", "url": server.url, "synced_commit": null })
        );
        assert_eq!(out["range"]["end"], "2026-11-20T00:00:00Z");
        assert_eq!(out["days"], 19);
        assert_eq!(out["metrics"][0]["definition_commit"], Value::Null);
        assert_eq!(out["metrics"][0]["definition_dirty"], false);
    }

    #[test]
    fn dif_db_late_events_add_a_caveat() {
        let late_caveats = |late: &str| {
            let body = RESPONSE.replace(r#""as_of""#, &format!(r#"{late}"as_of""#));
            let server = FakeServer::start(move |_| (200, body.clone()));
            let (_tmp, ws) = workspace(&format!(
                "data_source:\n  type: dif-db\n  url: {}\n",
                server.url
            ));
            let out = fetch(&ws, &query("exp"), &env("http://unused"), None).unwrap();
            out["caveats"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .filter(|c| c.contains("late"))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let lines = late_caveats(r#""late_events":3,"#);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("3 "), "{}", lines[0]);
        assert!(late_caveats(r#""late_events":0,"#).is_empty());
        assert!(late_caveats("").is_empty());
    }

    #[test]
    fn connector_answer_gives_the_same_object() {
        let (_tmp, ws) = workspace("data_source:\n  type: connector\n  command: [sh, c.sh]\n");
        std::fs::write(
            ws.root.join("c.sh"),
            format!("cat >/dev/null\necho '{RESPONSE}'\n"),
        )
        .unwrap();
        let out = fetch(&ws, &query("exp"), &env("http://unused"), None).unwrap();
        assert_eq!(out["source"]["type"], "connector");
        assert!(out["source"]["url"].is_null());
        assert_eq!(out["range"]["end"], "2026-12-01T00:00:00Z");
        assert_eq!(out["metrics"][0]["arms"][1]["value"], 0.12);
        assert!(out["dashboard_url"].is_null());
    }

    #[test]
    fn hosted_adds_definitions_and_maps_not_found() {
        let server = FakeServer::start(|req| {
            if req.path.contains("/missing/") {
                return (404, r#"{"error":"experiment_not_found"}"#.into());
            }
            (200, r#"{"experiment":"exp","source":{"type":"hosted","synced_commit":null},"metrics":[{"id":"checkout"}],"caveats":[],"dashboard_url":"https://x/exp"}"#.into())
        });
        let (_tmp, ws) = workspace("");
        let out = fetch(&ws, &query("exp"), &env(&server.url), None).unwrap();
        assert_eq!(
            server.paths()[0],
            "/v1/cli/projects/shop/experiments/exp/results?from=2026-11-01&to=2026-11-30"
        );
        assert_eq!(out["ok"], true);
        assert_eq!(out["metrics"][0]["definition_dirty"], true);
        assert!(out["caveats"][0].as_str().unwrap().contains("checkout"));

        let mut ws = ws;
        ws.active[0].spec.id = "missing".into();
        let f = fetch(&ws, &query("missing"), &env(&server.url), None).unwrap_err();
        assert_eq!((f.code, f.exit), ("experiment_not_synced", 1));
    }

    #[test]
    fn local_checks_come_before_any_request() {
        let (_tmp, ws) = workspace("data_source:\n  type: warehouse\n");
        let f = fetch(&ws, &query("exp"), &env("http://unused"), None).unwrap_err();
        assert_eq!((f.code, f.exit), ("data_source_invalid", 2));

        let (_tmp, ws) = workspace("");
        let bad = Query {
            from: Some("2026-12-02"),
            ..query("exp")
        };
        assert_eq!(
            fetch(&ws, &bad, &env("http://unused"), None)
                .unwrap_err()
                .code,
            "usage"
        );
        let bad = Query {
            to: Some("30/11/2026"),
            ..query("exp")
        };
        assert_eq!(
            fetch(&ws, &bad, &env("http://unused"), None)
                .unwrap_err()
                .code,
            "usage"
        );
        let f = fetch(&ws, &query("nope"), &env("http://unused"), None).unwrap_err();
        assert_eq!((f.code, f.exit), ("experiment_not_found", 2));

        std::fs::remove_file(ws.root.join("dif/metrics/checkout.yaml")).unwrap();
        let ws = Workspace::load(&ws.root).unwrap();
        let f = fetch(&ws, &query("exp"), &env("http://unused"), None).unwrap_err();
        assert_eq!(
            (f.code, f.to_json()["metric"].as_str()),
            ("metric_not_found", Some("checkout"))
        );
    }

    #[test]
    fn range_follows_the_experiment_dates() {
        let (_tmp, ws) = workspace("");
        let now = midnight(NaiveDate::from_ymd_opt(2026, 12, 4).unwrap());
        let r = range(&ws.active[0], None, None, now);
        assert_eq!(
            r.json(),
            json!({ "start": "2026-11-01T00:00:00Z", "end": "2026-12-04T00:00:00Z" })
        );
        let mut exp = ws.active[0].clone();
        exp.spec.status = dif_core::Status::Concluded;
        exp.spec.concluded = NaiveDate::from_ymd_opt(2026, 11, 20);
        assert_eq!(
            range(&exp, None, None, now).json()["end"],
            "2026-11-21T00:00:00Z"
        );
    }
}
