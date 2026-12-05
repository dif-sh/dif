//! `dif-connector/1` responses to the `dif results` object.

use chrono::{DateTime, Utc};
use dif_core::analytics::{Direction, Metric, MetricKind};
use dif_core::Variant;
use dif_stats::{analyze, assess, Arm, EventWindow, Moments, Role, Status, Values, VerdictInput};
use serde_json::{json, Map, Value};

pub const PROTOCOL: &str = "dif-connector/1";

/// The data that `dif results` reads, half-open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Range {
    pub fn json(&self) -> Value {
        json!({ "start": rfc3339(self.start), "end": rfc3339(self.end) })
    }

    pub fn days(&self) -> u32 {
        (self.end - self.start).num_days().max(0) as u32
    }
}

pub fn rfc3339(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn request(id: &str, variants: &[Variant], range: &Range, metrics: &[&Metric]) -> Value {
    json!({
        "protocol": PROTOCOL,
        "request": "experiment_results",
        "experiment": {
            "id": id,
            "control": variants[0].id,
            "variants": variants
                .iter()
                .map(|v| json!({ "id": v.id, "weight": v.weight }))
                .collect::<Vec<_>>(),
        },
        "range": range.json(),
        "metrics": metrics.iter().map(|m| m.connector_definition()).collect::<Vec<_>>(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sums {
    pub users_with_value: u64,
    pub sum: f64,
    pub sum_squares: f64,
    /// Ratio only: sum of y, sum of y², sum of x·y.
    pub denominator: Option<(f64, f64, f64)>,
}

/// A checked response, in request order.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub users: Vec<u64>,
    pub contaminated_users: u64,
    /// One entry for each metric, then each variant.
    pub metrics: Vec<Vec<Sums>>,
}

/// Each row of `rows` once, in the order of `ids`.
fn by_id<'a>(rows: &'a Value, ids: &[&str], what: &str) -> Result<Vec<&'a Value>, String> {
    let rows = rows
        .as_array()
        .ok_or_else(|| format!("`{what}` is not a list"))?;
    let mut out: Vec<Option<&Value>> = vec![None; ids.len()];
    for row in rows {
        let id = row["id"]
            .as_str()
            .ok_or_else(|| format!("a `{what}` entry has no id"))?;
        let i = ids
            .iter()
            .position(|x| *x == id)
            .ok_or_else(|| format!("`{what}` has {id:?}, which the request does not"))?;
        if out[i].replace(row).is_some() {
            return Err(format!("`{what}` lists {id:?} twice"));
        }
    }
    out.into_iter()
        .zip(ids)
        .map(|(row, id)| row.ok_or_else(|| format!("`{what}` has no {id:?}")))
        .collect()
}

fn count(row: &Value, key: &str) -> Result<u64, String> {
    row[key]
        .as_u64()
        .ok_or_else(|| format!("`{key}` is not a count"))
}

fn number(row: &Value, key: &str) -> Result<f64, String> {
    row[key]
        .as_f64()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("`{key}` is not a finite number"))
}

fn square(row: &Value, key: &str) -> Result<f64, String> {
    let x = number(row, key)?;
    if x < 0.0 {
        return Err(format!("`{key}` is negative"));
    }
    Ok(x)
}

/// Check a response against section 5.2 of the contract.
pub fn parse_response(v: &Value, variants: &[&str], metrics: &[&Metric]) -> Result<Answer, String> {
    if !v.is_object() {
        return Err("the response is not a JSON object".into());
    }
    if v["protocol"] != PROTOCOL {
        return Err(format!("`protocol` is not {PROTOCOL}"));
    }
    let users = by_id(&v["variants"], variants, "variants")?
        .into_iter()
        .map(|row| count(row, "users"))
        .collect::<Result<Vec<_>, _>>()?;
    let contaminated_users = count(v, "contaminated_users")?;
    let ids: Vec<&str> = metrics.iter().map(|m| m.id.as_str()).collect();
    let rows = by_id(&v["metrics"], &ids, "metrics")?;
    let mut out = Vec::new();
    for (m, row) in metrics.iter().zip(rows) {
        let mut arms = Vec::new();
        for (i, arm) in by_id(&row["variants"], variants, "variants")?
            .into_iter()
            .enumerate()
        {
            let users_with_value = count(arm, "users_with_value")?;
            if users_with_value > users[i] {
                return Err(format!("{}: `users_with_value` is above `users`", m.id));
            }
            let denominator = match m.kind {
                MetricKind::Ratio => Some((
                    number(arm, "denominator_sum")?,
                    square(arm, "denominator_sum_squares")?,
                    number(arm, "cross_sum")?,
                )),
                _ => None,
            };
            arms.push(Sums {
                users_with_value,
                sum: number(arm, "sum")?,
                sum_squares: square(arm, "sum_squares")?,
                denominator,
            });
        }
        out.push(arms);
    }
    Ok(Answer {
        users,
        contaminated_users,
        metrics: out,
    })
}

fn round(x: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (x * scale).round() / scale
}

fn value(kind: MetricKind, users: u64, s: &Sums) -> Option<f64> {
    match (kind, s.denominator) {
        (MetricKind::Ratio, Some((y, _, _))) => (y != 0.0).then(|| s.sum / y),
        _ => (users > 0).then(|| s.sum / users as f64),
    }
}

/// The statistics fields of the `dif results` object.
/// `metrics[]` has no `definition_commit` or `definition_dirty`.
pub fn body(
    id: &str,
    variants: &[Variant],
    metrics: &[&Metric],
    answer: &Answer,
    days: u32,
    today: &str,
    concluded: bool,
) -> Value {
    let arms: Vec<Arm> = variants
        .iter()
        .zip(&answer.users)
        .map(|(v, &users)| Arm {
            name: &v.id,
            weight: v.weight as f64,
            users,
        })
        .collect();
    let moments: Vec<Vec<Moments>> = answer
        .metrics
        .iter()
        .map(|sums| {
            sums.iter()
                .zip(&answer.users)
                .map(|(s, &n)| match s.denominator {
                    Some((y, yy, xy)) => {
                        Moments::from_paired_sums(n, s.sum, y, s.sum_squares, yy, xy)
                    }
                    None => Moments::from_sums(n, s.sum, s.sum_squares),
                })
                .collect()
        })
        .collect();
    let with_value: Vec<Vec<u64>> = answer
        .metrics
        .iter()
        .map(|sums| sums.iter().map(|s| s.users_with_value).collect())
        .collect();
    let inputs: Vec<dif_stats::Metric> = metrics
        .iter()
        .enumerate()
        .map(|(i, m)| dif_stats::Metric {
            name: &m.id,
            role: if i == 0 {
                Role::Primary
            } else {
                Role::Guardrail
            },
            direction: Some(match m.direction {
                Direction::Increase => dif_stats::Direction::Increase,
                Direction::Decrease => dif_stats::Direction::Decrease,
            }),
            values: match m.kind {
                MetricKind::Conversion | MetricKind::UniqueUsers => Values::Conversion(&moments[i]),
                MetricKind::Count | MetricKind::Sum => Values::Mean {
                    moments: &moments[i],
                    with_value: &with_value[i],
                },
                MetricKind::Ratio => Values::Ratio {
                    moments: &moments[i],
                    with_value: &with_value[i],
                },
            },
            not_analyzed: None,
        })
        .collect();
    let analysis = analyze(&arms, &inputs);
    let daily_rate: Vec<f64> = answer
        .users
        .iter()
        .map(|&u| u as f64 / days.max(1) as f64)
        .collect();
    let windows: Vec<Option<u32>> = metrics
        .iter()
        .map(|m| m.window_days.and_then(|d| u32::try_from(d).ok()))
        .collect();
    let assessment = assess(&VerdictInput {
        experiment_id: id,
        arms: &arms,
        analysis: &analysis,
        daily_rate: &daily_rate,
        window_days: days,
        days_without_exposure: answer.users.iter().all(|&u| u == 0).then_some(days),
        weights_day: today,
        event_window: EventWindow::PerMetric(&windows),
        concluded,
    })
    .expect("an experiment has a primary metric and a control");

    let metrics_json: Vec<Value> = metrics
        .iter()
        .zip(&analysis.metrics)
        .zip(&answer.metrics)
        .map(|((m, a), sums)| {
            let mut out = json!({
                "id": m.id,
                "role": if a.role == Role::Primary { "primary" } else { "guardrail" },
                "kind": m.kind.as_str(),
                "direction": m.direction.as_str(),
            });
            out["status"] = json!(match &a.status {
                Status::Analyzed => "analyzed",
                Status::InsufficientData => "insufficient_data",
                Status::NotAnalyzed(reason) => {
                    out["reason"] = json!(reason);
                    "not_analyzed"
                }
            });
            out["arms"] = match a.status {
                Status::NotAnalyzed(_) => json!([]),
                _ => json!(variants
                    .iter()
                    .enumerate()
                    .map(|(i, v)| metric_arm(i, &v.id, m.kind, answer.users[i], &sums[i], a))
                    .collect::<Vec<_>>()),
            };
            out
        })
        .collect();

    let next = &assessment.next_action;
    let mut next_action = json!({ "kind": next.kind, "summary": next.summary });
    if let Some(w) = &next.weights {
        let weights: Map<String, Value> = variants
            .iter()
            .zip(w)
            .map(|(v, w)| (v.id.clone(), json!(w)))
            .collect();
        next_action["weights"] = Value::Object(weights);
    }
    if let Some(c) = &next.command {
        next_action["command"] = json!(c);
    }
    if let Some(f) = &next.file {
        next_action["file"] = json!(f);
    }
    json!({
        "kind": assessment.kind,
        "control": variants[0].id,
        "arms": variants
            .iter()
            .zip(&answer.users)
            .map(|(v, u)| json!({ "id": v.id, "weight": v.weight, "users": u }))
            .collect::<Vec<_>>(),
        "contaminated_users": answer.contaminated_users,
        "srm": { "p_value": analysis.srm_p.map(|p| round(p, 4)), "tripped": analysis.srm_tripped },
        "metrics": metrics_json,
        "verdict": assessment.verdict,
        "reasons": assessment.reasons,
        "next_action": next_action,
        "decision_draft": assessment.decision_draft,
        "caveats": assessment.caveats,
        "progress": assessment.progress.map(|p| json!({
            "per_arm_min": p.per_arm_min,
            "required_per_arm": p.required_per_arm,
            "eta_days": p.eta_days,
        })),
    })
}

fn metric_arm(
    i: usize,
    id: &str,
    kind: MetricKind,
    users: u64,
    sums: &Sums,
    a: &dif_stats::MetricAnalysis,
) -> Value {
    let mut out = json!({
        "id": id,
        "users": users,
        "users_with_value": sums.users_with_value,
        "value": value(kind, users, sums),
    });
    if i == 0 {
        return out;
    }
    let lift = a.arms.iter().find(|l| l.arm == i);
    let baseline = lift.filter(|l| !l.no_baseline);
    out["lift"] = json!(baseline.map(|l| round(l.lift, 1)));
    out["ci95"] = json!(baseline.map(|l| [round(l.ci95.0, 1), round(l.ci95.1, 1)]));
    out["p_value"] = json!(lift.map(|l| round(l.p_value, 4)));
    out["significant"] = json!(lift.is_some_and(|l| l.significant));
    out["harm"] = json!(lift.is_some_and(|l| l.harm));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric(yaml: &str) -> Metric {
        serde_yaml::from_str(yaml).unwrap()
    }

    fn conversion() -> Metric {
        metric("version: 1\nid: checkout\nkind: conversion\nevent: checkout\nwindow_days: 7\ndirection: increase\n")
    }

    fn refund_rate() -> Metric {
        metric("version: 1\nid: refund_rate\nkind: ratio\nnumerator: {event: refund, value: amount}\ndenominator: {event: checkout, value: amount}\ndirection: decrease\n")
    }

    fn variants() -> Vec<Variant> {
        serde_yaml::from_str("[{id: control, weight: 50}, {id: variant_a, weight: 50}]").unwrap()
    }

    fn response() -> Value {
        json!({
            "protocol": "dif-connector/1",
            "variants": [{ "id": "variant_a", "users": 40000 }, { "id": "control", "users": 40000 }],
            "contaminated_users": 3,
            "metrics": [
                { "id": "checkout", "variants": [
                    { "id": "control", "users_with_value": 2000, "sum": 2000, "sum_squares": 2000 },
                    { "id": "variant_a", "users_with_value": 2300, "sum": 2300, "sum_squares": 2300 }
                ] },
                { "id": "refund_rate", "extra": true, "variants": [
                    { "id": "control", "users_with_value": 2000, "sum": 400.0, "sum_squares": 8000.0,
                      "denominator_sum": 20000.0, "denominator_sum_squares": 400000.0, "cross_sum": 4000.0 },
                    { "id": "variant_a", "users_with_value": 2300, "sum": 460.0, "sum_squares": 9200.0,
                      "denominator_sum": 23000.0, "denominator_sum_squares": 460000.0, "cross_sum": 4600.0 }
                ] }
            ]
        })
    }

    fn parse(v: &Value) -> Result<Answer, String> {
        parse_response(
            v,
            &["control", "variant_a"],
            &[&conversion(), &refund_rate()],
        )
    }

    #[test]
    fn response_is_read_in_request_order() {
        let a = parse(&response()).unwrap();
        assert_eq!(a.users, [40000, 40000]);
        assert_eq!(a.contaminated_users, 3);
        assert_eq!(a.metrics[0][1].sum, 2300.0);
        assert_eq!(
            a.metrics[1][0].denominator,
            Some((20000.0, 400000.0, 4000.0))
        );
    }

    #[test]
    fn bad_responses_are_refused() {
        type Edit = Box<dyn Fn(&mut Value)>;
        let cases: Vec<(&str, Edit)> = vec![
            ("not an object", Box::new(|v| *v = json!([]))),
            (
                "protocol",
                Box::new(|v| v["protocol"] = json!("dif-connector/2")),
            ),
            (
                "missing variant",
                Box::new(|v| v["variants"].as_array_mut().unwrap().truncate(1)),
            ),
            (
                "twice",
                Box::new(|v| v["variants"][0]["id"] = json!("control")),
            ),
            (
                "unknown id",
                Box::new(|v| v["variants"][0]["id"] = json!("b")),
            ),
            (
                "missing metric",
                Box::new(|v| v["metrics"].as_array_mut().unwrap().truncate(1)),
            ),
            (
                "negative users",
                Box::new(|v| v["variants"][0]["users"] = json!(-1)),
            ),
            (
                "contaminated",
                Box::new(|v| {
                    v.as_object_mut()
                        .unwrap()
                        .remove("contaminated_users")
                        .map(drop)
                        .unwrap()
                }),
            ),
            (
                "negative squares",
                Box::new(|v| v["metrics"][0]["variants"][0]["sum_squares"] = json!(-1.0)),
            ),
            (
                "missing sum",
                Box::new(|v| {
                    v["metrics"][0]["variants"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("sum")
                        .map(drop)
                        .unwrap()
                }),
            ),
            (
                "ratio part",
                Box::new(|v| {
                    v["metrics"][1]["variants"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("cross_sum")
                        .map(drop)
                        .unwrap()
                }),
            ),
            (
                "above users",
                Box::new(|v| v["metrics"][0]["variants"][0]["users_with_value"] = json!(40001)),
            ),
        ];
        for (name, edit) in cases {
            let mut v = response();
            edit(&mut v);
            assert!(parse(&v).is_err(), "{name}");
        }
    }

    #[test]
    fn body_has_the_contract_fields() {
        let (c, r) = (conversion(), refund_rate());
        let a = parse(&response()).unwrap();
        let out = body("exp", &variants(), &[&c, &r], &a, 14, "2026-12-04", false);
        assert_eq!(out["control"], "control");
        assert_eq!(
            out["arms"][1],
            json!({ "id": "variant_a", "weight": 50, "users": 40000 })
        );
        assert_eq!(out["contaminated_users"], 3);
        assert_eq!(out["srm"], json!({ "p_value": 1.0, "tripped": false }));
        let primary = &out["metrics"][0];
        assert_eq!(primary["role"], "primary");
        assert_eq!(primary["status"], "analyzed");
        assert_eq!(
            primary["arms"][0],
            json!({ "id": "control", "users": 40000, "users_with_value": 2000, "value": 0.05 })
        );
        let t = &primary["arms"][1];
        assert_eq!(
            (t["value"].as_f64(), t["lift"].as_f64()),
            (Some(0.0575), Some(15.0))
        );
        assert_eq!(t["significant"], true);
        assert_eq!(t["harm"], false);
        let ci = t["ci95"].as_array().unwrap();
        assert!(ci[0].as_f64().unwrap() < 15.0 && ci[1].as_f64().unwrap() > 15.0);
        let guard = &out["metrics"][1];
        assert_eq!(
            (guard["role"].as_str(), guard["kind"].as_str()),
            (Some("guardrail"), Some("ratio"))
        );
        assert_eq!(guard["arms"][1]["value"], 0.02);
        assert!(out["verdict"].is_string());
        assert!(out["next_action"]["summary"].is_string());
        assert_eq!(
            out["caveats"],
            json!(["checkout counts events within 7 days of first exposure."])
        );
    }

    #[test]
    fn zero_users_is_a_verdict_not_an_error() {
        let c = conversion();
        let a = Answer {
            users: vec![0, 0],
            contaminated_users: 0,
            metrics: vec![vec![
                Sums {
                    users_with_value: 0,
                    sum: 0.0,
                    sum_squares: 0.0,
                    denominator: None
                };
                2
            ]],
        };
        let out = body("exp", &variants(), &[&c], &a, 3, "2026-12-04", false);
        assert!(out["srm"]["p_value"].is_null());
        assert_eq!(out["metrics"][0]["status"], "insufficient_data");
        assert!(out["metrics"][0]["arms"][1]["lift"].is_null());
        assert!(out["metrics"][0]["arms"][0]["value"].is_null());
        assert!(out["verdict"].is_string());
    }
}
