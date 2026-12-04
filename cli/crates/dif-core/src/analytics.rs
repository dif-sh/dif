//! Metric files (`dif/metrics/<id>.yaml`), `dif/goals.yaml` and
//! observations (`dif/observations/<date>-<slug>.md`).
//!
//! Loading reports only checks that need one file. Checks across files
//! (E017, E019, E021, W006 to W009) live in [`crate::validate`].

use crate::{diag::Diagnostic, parse, paths, tracking_plan, workspace::relative_path};
use chrono::NaiveDate;
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The id rule for metrics and goals.
pub fn is_valid_id(id: &str) -> bool {
    Regex::new(r"^[a-z][a-z0-9_-]{0,63}$")
        .expect("static regex")
        .is_match(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
/// What a metric measures.
pub enum MetricKind {
    /// Number of matching events.
    Count,
    /// Users with a matching event.
    UniqueUsers,
    /// Sum of an event property.
    Sum,
    /// Users with a matching event within `window_days` of exposure.
    Conversion,
    /// Numerator over denominator.
    Ratio,
}

impl MetricKind {
    /// The name used in the files and in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            MetricKind::Count => "count",
            MetricKind::UniqueUsers => "unique_users",
            MetricKind::Sum => "sum",
            MetricKind::Conversion => "conversion",
            MetricKind::Ratio => "ratio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
/// The change that is good.
pub enum Direction {
    /// Higher is better.
    Increase,
    /// Lower is better.
    Decrease,
}

impl Direction {
    /// The name used in the files and in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Increase => "increase",
            Direction::Decrease => "decrease",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
/// One filter entry: a one-key mapping of event property to value.
pub struct Filter(pub serde_yaml::Mapping);

impl Filter {
    /// The property name and value, when the entry has one string key.
    pub fn entry(&self) -> Option<(&str, &serde_yaml::Value)> {
        match self.0.len() {
            1 => self
                .0
                .iter()
                .next()
                .and_then(|(k, v)| Some((k.as_str()?, v))),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// The numerator or denominator of a ratio metric.
pub struct RatioPart {
    /// Event name.
    pub event: String,
    /// Event filter.
    #[serde(default)]
    pub filter: Option<Vec<Filter>>,
    /// Property to sum. Without it the part counts events.
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// One metric file.
pub struct Metric {
    /// File format version. Always 1 after loading.
    pub version: u32,
    /// Metric id, equal to the file name.
    pub id: String,
    /// Title for people.
    #[serde(default)]
    pub name: Option<String>,
    /// Free text.
    #[serde(default)]
    pub description: Option<String>,
    /// What the metric measures.
    pub kind: MetricKind,
    /// The change that is good.
    pub direction: Direction,
    /// Event name. Absent on `ratio`.
    #[serde(default)]
    pub event: Option<String>,
    /// Event filter. Absent on `ratio`.
    #[serde(default)]
    pub filter: Option<Vec<Filter>>,
    /// Property to sum. Only on `sum`.
    #[serde(default)]
    pub value: Option<String>,
    /// Days after exposure that count.
    #[serde(default)]
    pub window_days: Option<i64>,
    /// Ratio numerator.
    #[serde(default)]
    pub numerator: Option<RatioPart>,
    /// Ratio denominator.
    #[serde(default)]
    pub denominator: Option<RatioPart>,
}

fn filter_json(filter: &Option<Vec<Filter>>) -> Value {
    json!(filter.iter().flatten().map(|f| &f.0).collect::<Vec<_>>())
}

fn part_json(part: &RatioPart) -> Value {
    let mut out = json!({ "event": part.event, "filter": filter_json(&part.filter) });
    if let Some(value) = &part.value {
        out["value"] = json!(value);
    }
    out
}

impl Metric {
    /// The metric as a `dif-connector/1` request entry.
    pub fn connector_definition(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "kind": self.kind.as_str(),
            "window_days": self.window_days,
        });
        if let (Some(num), Some(den)) = (&self.numerator, &self.denominator) {
            out["numerator"] = part_json(num);
            out["denominator"] = part_json(den);
        } else {
            out["event"] = json!(self.event);
            out["filter"] = filter_json(&self.filter);
            if let Some(value) = &self.value {
                out["value"] = json!(value);
            }
        }
        out
    }

    /// Each event the metric reads, with its value and filter.
    pub fn parts(&self) -> Vec<(&str, Option<&str>, &[Filter])> {
        fn part(p: &RatioPart) -> (&str, Option<&str>, &[Filter]) {
            (
                p.event.as_str(),
                p.value.as_deref(),
                p.filter.as_deref().unwrap_or_default(),
            )
        }
        match (&self.event, &self.numerator, &self.denominator) {
            (Some(event), _, _) => vec![(
                event.as_str(),
                self.value.as_deref(),
                self.filter.as_deref().unwrap_or_default(),
            )],
            (None, num, den) => num.iter().chain(den.iter()).map(part).collect(),
        }
    }
}

/// One file under `dif/metrics/`.
#[derive(Debug, Clone)]
pub struct ParsedMetric {
    /// File path.
    pub path: PathBuf,
    /// File name without `.yaml`. Experiment references resolve to it.
    pub id: String,
    /// `None` when the file does not parse (E014).
    pub metric: Option<Metric>,
    /// False when the file has any error (E014, E015 or E016).
    pub valid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
/// The period of a goal target.
pub enum Period {
    /// One UTC day.
    Day,
    /// Monday to Sunday, UTC.
    Week,
    /// One calendar month, UTC.
    Month,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// `dif/goals.yaml`.
pub struct Goals {
    /// File format version.
    pub version: u32,
    /// Goals in file order.
    pub goals: Vec<Goal>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// One goal.
pub struct Goal {
    /// Goal id.
    pub id: String,
    /// Metric id.
    pub metric: String,
    /// The metric's value for one period.
    pub target: f64,
    /// Period of the target.
    pub period: Period,
    /// Date by which the target must be met.
    #[serde(default)]
    pub by: Option<NaiveDate>,
    /// Owner email.
    #[serde(default)]
    pub owner: Option<String>,
    /// Free text.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Inclusive date range of an observation.
pub struct DateRange {
    /// First day.
    pub start: NaiveDate,
    /// Last day.
    pub end: NaiveDate,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Observation front matter.
pub struct Observation {
    /// File format version.
    pub version: u32,
    /// Date of the note, equal to the file name's date.
    pub date: NaiveDate,
    /// One-line title.
    pub title: String,
    /// Email, or agent or tool name.
    #[serde(default)]
    pub author: Option<String>,
    /// Metric ids.
    #[serde(default)]
    pub metrics: Vec<String>,
    /// Surface ids.
    #[serde(default)]
    pub surfaces: Vec<String>,
    /// Experiment ids.
    #[serde(default)]
    pub experiments: Vec<String>,
    /// The days the note is about.
    #[serde(default)]
    pub period: Option<DateRange>,
}

/// One valid file under `dif/observations/`.
#[derive(Debug, Clone)]
pub struct ParsedObservation {
    /// File path.
    pub path: PathBuf,
    /// Front matter.
    pub observation: Observation,
    /// Markdown after the front matter.
    pub body: String,
}

fn diag(code: &str, message: String, file: String, loc: (usize, usize)) -> Diagnostic {
    Diagnostic {
        code: code.to_string(),
        message,
        file,
        line: loc.0,
        column: loc.1,
        help: None,
    }
}

fn yaml_loc(e: &serde_yaml::Error) -> (usize, usize) {
    e.location()
        .map(|l| (l.line(), l.column()))
        .unwrap_or((1, 1))
}

fn list_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some(ext))
        .collect();
    out.sort();
    out
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string()
}

fn event_problem(name: &str) -> Option<&'static str> {
    // Swap a built-in `$` for a letter of the same length.
    let checked = match name.strip_prefix('$') {
        Some(rest) => format!("x{rest}"),
        None => name.to_string(),
    };
    tracking_plan::name_problem(&checked).map(|(problem, _)| problem)
}

fn filter_problems(filter: &Option<Vec<Filter>>, out: &mut Vec<String>) {
    let Some(entries) = filter else { return };
    if entries.is_empty() {
        out.push("`filter` is an empty list; remove it or add an entry".into());
    }
    let scalar = |v: &serde_yaml::Value| v.is_string() || v.is_number() || v.is_bool();
    for entry in entries {
        let Some((key, value)) = entry.entry() else {
            out.push("a `filter` entry must have exactly one property name".into());
            continue;
        };
        let ok = match value.as_sequence() {
            Some(list) => list.iter().all(scalar),
            None => scalar(value),
        };
        if !ok {
            out.push(format!(
                "filter `{key}` must be a string, a number, a boolean, or a list of them"
            ));
        }
    }
}

fn kind_problems(m: &Metric) -> Vec<String> {
    let mut out = Vec::new();
    let kind = m.kind.as_str();
    let mut not_allowed = |present: bool, key: &str| {
        if present {
            out.push(format!("`{key}` is not allowed on kind `{kind}`"));
        }
    };
    let is_ratio = m.kind == MetricKind::Ratio;
    not_allowed(is_ratio && m.event.is_some(), "event");
    not_allowed(is_ratio && m.filter.is_some(), "filter");
    not_allowed(m.kind != MetricKind::Sum && m.value.is_some(), "value");
    not_allowed(
        m.kind == MetricKind::UniqueUsers && m.window_days.is_some(),
        "window_days",
    );
    not_allowed(!is_ratio && m.numerator.is_some(), "numerator");
    not_allowed(!is_ratio && m.denominator.is_some(), "denominator");

    let mut required = |missing: bool, key: &str| {
        if missing {
            out.push(format!("`{key}` is required on kind `{kind}`"));
        }
    };
    required(!is_ratio && m.event.is_none(), "event");
    required(m.kind == MetricKind::Sum && m.value.is_none(), "value");
    required(
        m.kind == MetricKind::Conversion && m.window_days.is_none(),
        "window_days",
    );
    required(is_ratio && m.numerator.is_none(), "numerator");
    required(is_ratio && m.denominator.is_none(), "denominator");

    if let Some(days) = m.window_days {
        if !(1..=90).contains(&days) {
            out.push(format!("`window_days` is {days}; use 1 to 90"));
        }
    }
    filter_problems(&m.filter, &mut out);
    for part in m.numerator.iter().chain(m.denominator.iter()) {
        filter_problems(&part.filter, &mut out);
    }
    for (event, _, _) in m.parts() {
        if let Some(problem) = event_problem(event) {
            out.push(format!("event name \"{event}\" {problem}"));
        }
    }
    out
}

/// Load `dif/metrics/*.yaml`. Diagnostics carry E014, E015 or E016.
pub fn load_metrics(root: &Path) -> (Vec<ParsedMetric>, Vec<Diagnostic>) {
    let mut metrics = Vec::new();
    let mut diags = Vec::new();
    for path in list_files(&root.join(paths::METRICS_DIR), "yaml") {
        let file = relative_path(&path, root);
        let id = file_stem(&path);
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| (e.to_string(), (1, 1)))
            .and_then(|src| {
                serde_yaml::from_str::<Metric>(&src).map_err(|e| (e.to_string(), yaml_loc(&e)))
            })
            .and_then(|m| match m.version {
                1 => Ok(m),
                v => Err((
                    format!("`version` is {v}; this dif reads version 1"),
                    (1, 1),
                )),
            });
        let metric = match parsed {
            Ok(m) => m,
            Err((message, loc)) => {
                diags.push(diag("E014", message, file, loc));
                metrics.push(ParsedMetric {
                    path,
                    id,
                    metric: None,
                    valid: false,
                });
                continue;
            }
        };
        let before = diags.len();
        if !is_valid_id(&metric.id) {
            diags.push(diag(
                "E015",
                format!(
                    "metric id `{}` must match ^[a-z][a-z0-9_-]{{0,63}}$",
                    metric.id
                ),
                file.clone(),
                (1, 1),
            ));
        } else if metric.id != id {
            diags.push(diag(
                "E015",
                format!(
                    "metric id `{}` is not equal to the file name `{id}`",
                    metric.id
                ),
                file.clone(),
                (1, 1),
            ));
        }
        for message in kind_problems(&metric) {
            diags.push(diag("E016", message, file.clone(), (1, 1)));
        }
        metrics.push(ParsedMetric {
            path,
            id,
            valid: diags.len() == before,
            metric: Some(metric),
        });
    }
    (metrics, diags)
}

/// Load `dif/goals.yaml`. `(None, [])` when the file is absent.
/// Diagnostics carry E018.
pub fn load_goals(root: &Path) -> (Option<Goals>, Vec<Diagnostic>) {
    let path = root.join(paths::GOALS_FILE);
    if !path.exists() {
        return (None, Vec::new());
    }
    let parsed = std::fs::read_to_string(&path)
        .map_err(|e| (e.to_string(), (1, 1)))
        .and_then(|src| {
            serde_yaml::from_str::<Goals>(&src).map_err(|e| (e.to_string(), yaml_loc(&e)))
        })
        .and_then(|g| match g.version {
            1 => Ok(g),
            v => Err((
                format!("`version` is {v}; this dif reads version 1"),
                (1, 1),
            )),
        })
        .and_then(
            |g| match g.goals.iter().find(|goal| !goal.target.is_finite()) {
                Some(goal) => Err((format!("goal `{}` target is not finite", goal.id), (1, 1))),
                None => Ok(g),
            },
        );
    match parsed {
        Ok(goals) => (Some(goals), Vec::new()),
        Err((message, loc)) => (
            None,
            vec![diag("E018", message, paths::GOALS_FILE.to_string(), loc)],
        ),
    }
}

fn parse_observation(
    path: &Path,
    source: &str,
) -> Result<ParsedObservation, (String, (usize, usize))> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let pattern =
        Regex::new(r"^(\d{4}-\d{2}-\d{2})-[a-z0-9]+(?:-[a-z0-9]+)*\.md$").expect("static regex");
    let file_date = pattern
        .captures(name)
        .and_then(|c| NaiveDate::parse_from_str(&c[1], "%Y-%m-%d").ok())
        .ok_or_else(|| {
            (
                format!("file name `{name}` must be <YYYY-MM-DD>-<slug>.md"),
                (1, 1),
            )
        })?;
    let (yaml, body_offset) =
        parse::split_frontmatter(source).map_err(|e| (e.to_string(), (1, 1)))?;
    let observation: Observation =
        serde_yaml::from_str(yaml).map_err(|e| (e.to_string(), yaml_loc(&e)))?;
    let problem = if observation.version != 1 {
        Some(format!(
            "`version` is {}; this dif reads version 1",
            observation.version
        ))
    } else if observation.date != file_date {
        Some(format!(
            "`date` is {} but the file name has {file_date}",
            observation.date
        ))
    } else if observation.title.trim().is_empty() {
        Some("`title` is empty".to_string())
    } else if observation.title.contains('\n') {
        Some("`title` must be one line".to_string())
    } else if observation.period.as_ref().is_some_and(|p| p.start > p.end) {
        Some("`period.start` is after `period.end`".to_string())
    } else if source[body_offset..].trim().is_empty() {
        Some("the body is empty".to_string())
    } else {
        None
    };
    match problem {
        Some(message) => Err((message, (1, 1))),
        None => Ok(ParsedObservation {
            path: path.to_path_buf(),
            observation,
            body: source[body_offset..].to_string(),
        }),
    }
}

/// Load `dif/observations/*.md`. Files with E020 are left out.
pub fn load_observations(root: &Path) -> (Vec<ParsedObservation>, Vec<Diagnostic>) {
    let mut observations = Vec::new();
    let mut diags = Vec::new();
    for path in list_files(&root.join(paths::OBSERVATIONS_DIR), "md") {
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| (e.to_string(), (1, 1)))
            .and_then(|src| parse_observation(&path, &src));
        match parsed {
            Ok(o) => observations.push(o),
            Err((message, loc)) => {
                diags.push(diag("E020", message, relative_path(&path, root), loc))
            }
        }
    }
    (observations, diags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        dir
    }

    fn metric_codes(id: &str, yaml: &str) -> Vec<String> {
        let dir = root_with(&[(&format!("dif/metrics/{id}.yaml"), yaml)]);
        let (metrics, diags) = load_metrics(dir.path());
        assert_eq!(metrics[0].valid, diags.is_empty());
        diags.into_iter().map(|d| d.code).collect()
    }

    const REFUND_RATE: &str = "version: 1\nid: refund_rate\ndescription: d\nkind: ratio\nnumerator:\n  event: refund_issued\n  value: amount\ndenominator:\n  event: completed_checkout\n  value: amount\ndirection: decrease\n";

    #[test]
    fn contract_examples_load_clean() {
        let dir = root_with(&[
            ("dif/metrics/completed_checkout.yaml", "version: 1\nid: completed_checkout\nname: Completed checkout\nkind: conversion\nevent: completed_checkout\nwindow_days: 7\ndirection: increase\n"),
            ("dif/metrics/pricing_views.yaml", "version: 1\nid: pricing_views\nkind: count\nevent: $pageview\nfilter:\n  - path: /pricing\ndirection: increase\n"),
            ("dif/metrics/buyers.yaml", "version: 1\nid: buyers\nkind: unique_users\nevent: completed_checkout\nfilter:\n  - currency: [usd, eur]\ndirection: increase\n"),
            ("dif/metrics/revenue.yaml", "version: 1\nid: revenue\nkind: sum\nevent: completed_checkout\nvalue: amount\nwindow_days: 14\ndirection: increase\n"),
            ("dif/metrics/refund_rate.yaml", REFUND_RATE),
        ]);
        let (metrics, diags) = load_metrics(dir.path());
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(metrics.len(), 5);
        assert!(metrics.iter().all(|m| m.valid));
    }

    #[test]
    fn connector_definition_matches_the_request_form() {
        let sum: Metric = serde_yaml::from_str("version: 1\nid: revenue\nkind: sum\nevent: buy\nvalue: amount\nfilter:\n  - currency: [usd, eur]\n  - seats: 3\nwindow_days: 14\ndirection: increase\n").unwrap();
        assert_eq!(
            sum.connector_definition(),
            json!({ "id": "revenue", "kind": "sum", "event": "buy",
                    "filter": [{ "currency": ["usd", "eur"] }, { "seats": 3 }],
                    "value": "amount", "window_days": 14 })
        );
        let ratio: Metric = serde_yaml::from_str(REFUND_RATE).unwrap();
        assert_eq!(
            ratio.connector_definition(),
            json!({ "id": "refund_rate", "kind": "ratio", "window_days": null,
                    "numerator": { "event": "refund_issued", "filter": [], "value": "amount" },
                    "denominator": { "event": "completed_checkout", "filter": [], "value": "amount" } })
        );
        let count: Metric =
            serde_yaml::from_str("version: 1\nid: c\nkind: count\nevent: e\ndirection: increase\n")
                .unwrap();
        assert_eq!(
            count.connector_definition(),
            json!({ "id": "c", "kind": "count", "event": "e", "filter": [], "window_days": null })
        );
    }

    #[test]
    fn parse_failures_are_e014() {
        let base = "id: m\nkind: count\nevent: e\ndirection: increase\n";
        for yaml in [
            format!("version: 2\n{base}"),
            format!("version: 1\n{base}owner: x\n"),
            "version: 1\nid: m\nkind: funnel\nevent: e\ndirection: increase\n".into(),
            "version: 1\nid: m\nkind: count\nevent: e\n".into(),
            format!("version: 1\n{base}window_days: seven\n"),
        ] {
            assert_eq!(metric_codes("m", &yaml), ["E014"], "{yaml}");
        }
    }

    #[test]
    fn bad_or_mismatched_id_is_e015() {
        let body = "kind: count\nevent: e\ndirection: increase\n";
        assert_eq!(
            metric_codes("Revenue", &format!("version: 1\nid: Revenue\n{body}")),
            ["E015"]
        );
        assert_eq!(
            metric_codes("rev", &format!("version: 1\nid: revenue\n{body}")),
            ["E015"]
        );
    }

    #[test]
    fn keys_that_do_not_fit_the_kind_are_e016() {
        let head = "version: 1\nid: m\ndirection: increase\n";
        for body in [
            "kind: sum\nevent: e\n",
            "kind: conversion\nevent: e\n",
            "kind: count\nevent: e\nwindow_days: 0\n",
            "kind: count\nevent: e\nwindow_days: 120\n",
            "kind: unique_users\nevent: e\nwindow_days: 7\n",
            "kind: count\nevent: e\nvalue: amount\n",
            "kind: count\nevent: e\nnumerator: {event: a}\n",
            "kind: ratio\nevent: e\nnumerator: {event: a}\ndenominator: {event: b}\n",
            "kind: ratio\nnumerator: {event: a}\n",
            "kind: count\n",
            "kind: count\nevent: e\nfilter: []\n",
            "kind: count\nevent: e\nfilter:\n  - {a: 1, b: 2}\n",
            "kind: count\nevent: e\nfilter:\n  - a: {b: 1}\n",
            "kind: count\nevent: e\nfilter:\n  - a: [[1]]\n",
            "kind: ratio\nnumerator: {event: a, filter: []}\ndenominator: {event: b}\n",
            "kind: count\nevent: Signup Completed\n",
            "kind: count\nevent: \"$ page\"\n",
        ] {
            assert_eq!(
                metric_codes("m", &format!("{head}{body}")),
                ["E016"],
                "{body}"
            );
        }
    }

    #[test]
    fn goals_parse_and_refuse_bad_files_as_e018() {
        let ok = "version: 1\ngoals:\n  - id: weekly-buyers\n    metric: buyers\n    target: 1200\n    period: week\n    by: 2027-03-31\n    owner: growth@example.com\n    note: Board target for Q1.\n";
        let dir = root_with(&[("dif/goals.yaml", ok)]);
        let (goals, diags) = load_goals(dir.path());
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(goals.unwrap().goals[0].period, Period::Week);

        for bad in [
            "version: 1\ngoals:\n  - {id: g, metric: m, target: 1, period: quarter}\n",
            "version: 2\ngoals: []\n",
            "version: 1\n",
            "version: 1\ngoals: []\nextra: 1\n",
            "version: 1\ngoals:\n  - {id: g, metric: m, target: .inf, period: day}\n",
        ] {
            let dir = root_with(&[("dif/goals.yaml", bad)]);
            let (goals, diags) = load_goals(dir.path());
            assert!(goals.is_none(), "{bad}");
            assert_eq!(diags.len(), 1);
            assert_eq!(diags[0].code, "E018");
        }
    }

    const NOTE: &str = "---\nversion: 1\ndate: 2026-12-04\ntitle: Checkout fell\nauthor: dif-record-observation\nmetrics: [completed_checkout]\nperiod:\n  start: 2026-11-24\n  end: 2026-11-30\n---\n\nText.\n";

    fn observation_codes(name: &str, source: &str) -> Vec<String> {
        let dir = root_with(&[(&format!("dif/observations/{name}"), source)]);
        let (obs, diags) = load_observations(dir.path());
        assert_eq!(obs.len(), usize::from(diags.is_empty()));
        diags.into_iter().map(|d| d.code).collect()
    }

    #[test]
    fn valid_observation_loads() {
        let dir = root_with(&[("dif/observations/2026-12-04-checkout-fell.md", NOTE)]);
        let (obs, diags) = load_observations(dir.path());
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(obs[0].observation.metrics, ["completed_checkout"]);
        assert_eq!(obs[0].body.trim(), "Text.");
    }

    #[test]
    fn invalid_observations_are_e020() {
        for (name, source) in [
            ("2026-12-4-drop.md", NOTE.to_string()),
            ("2026-12-04-Drop.md", NOTE.to_string()),
            ("2026-13-04-drop.md", NOTE.to_string()),
            ("2026-12-05-drop.md", NOTE.to_string()),
            (
                "2026-12-04-drop.md",
                NOTE.replace("version: 1", "version: 2"),
            ),
            ("2026-12-04-drop.md", NOTE.replace("Checkout fell", "\"\"")),
            (
                "2026-12-04-drop.md",
                NOTE.replace("title: Checkout fell", "title: \"a\\nb\""),
            ),
            (
                "2026-12-04-drop.md",
                NOTE.replace("2026-11-24", "2026-12-24"),
            ),
            ("2026-12-04-drop.md", NOTE.replace("\nText.\n", "\n  \n")),
            ("2026-12-04-drop.md", NOTE.replace("author", "owner")),
            (
                "2026-12-04-drop.md",
                NOTE.replace("title: Checkout fell\n", ""),
            ),
            ("2026-12-04-drop.md", "No front matter.\n".to_string()),
        ] {
            assert_eq!(
                observation_codes(name, &source),
                ["E020"],
                "{name}: {source}"
            );
        }
    }
}
