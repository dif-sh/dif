//! Runs the shared vectors in `tests/vectors`. Each file names the
//! implementation that gave its expected values.

use dif_stats::*;
use serde_json::{json, Map, Value};

fn load(name: &str) -> Value {
    let path = format!("{}/tests/vectors/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn cases(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn num(x: Option<f64>) -> Value {
    match x {
        Some(v) if v.is_finite() => json!(v),
        _ => Value::Null,
    }
}

fn pair(x: Option<(f64, f64)>) -> Value {
    x.map_or(Value::Null, |(lo, hi)| {
        json!([num(Some(lo)), num(Some(hi))])
    })
}

fn same(got: &Value, want: &Value, tol: f64, at: &str) {
    match (got, want) {
        (Value::Number(g), Value::Number(w)) => {
            let (g, w) = (g.as_f64().unwrap(), w.as_f64().unwrap());
            let limit = if w == 0.0 { 1e-12 } else { tol * w.abs() };
            assert!((g - w).abs() <= limit, "{at}: got {g}, want {w}");
        }
        (Value::Array(g), Value::Array(w)) => {
            assert_eq!(g.len(), w.len(), "{at}: got {got}, want {want}");
            for (i, (g, w)) in g.iter().zip(w).enumerate() {
                same(g, w, tol, &format!("{at}[{i}]"));
            }
        }
        (Value::Object(g), Value::Object(w)) => {
            let keys = |m: &Map<String, Value>| m.keys().cloned().collect::<Vec<_>>();
            assert_eq!(keys(g), keys(w), "{at}: got {got}, want {want}");
            for (k, w) in w {
                same(&g[k], w, tol, &format!("{at}.{k}"));
            }
        }
        _ => assert_eq!(got, want, "{at}"),
    }
}

fn moments(arm: &Value) -> Moments {
    let n = arm["n"].as_u64().unwrap();
    match arm.get("y") {
        Some(y) => Moments::from_paired_sums(
            n,
            f(&arm["x"]),
            f(y),
            f(&arm["xx"]),
            f(&arm["yy"]),
            f(&arm["xy"]),
        ),
        None => Moments::from_sums(n, f(&arm["x"]), f(&arm["xx"])),
    }
}

fn arm_moments(arms: &Value) -> Vec<Moments> {
    cases(arms).iter().map(moments).collect()
}

fn comparisons(list: &[Comparison]) -> Value {
    list.iter()
        .map(|c| {
            json!({
                "variant": format!("a{}", c.variant), "control": "a0",
                "diff": num(c.diff), "se": num(c.se), "ci95": pair(c.ci95), "p": num(c.p),
                "rel_diff": num(c.rel_diff), "rel_se": num(c.rel_se),
            })
        })
        .collect()
}

#[test]
fn distributions() {
    let v = load("distributions");
    let tol = f(&v["tolerance"]);
    for c in cases(&v["erfc"]["cases"]) {
        same(
            &json!(erfc(f(&c["x"]))),
            &c["expected"],
            tol,
            &format!("erfc {c}"),
        );
    }
    for c in cases(&v["chi2_sf"]["cases"]) {
        let got = chi2_sf(f(&c["x"]), c["df"].as_i64().unwrap());
        same(&json!(got), &c["expected"], tol, &format!("chi2_sf {c}"));
    }
    for c in cases(&v["normal_inverse_cdf"]["cases"]) {
        let got = normal_inverse_cdf(f(&c["p"]));
        same(
            &json!(got),
            &c["expected"],
            tol,
            &format!("normal_inverse_cdf {c}"),
        );
    }
}

#[test]
fn sample_size() {
    let v = load("sample_size");
    for c in cases(&v["rate"]) {
        let got = required_sample_per_arm(
            f(&c["p0"]),
            f(&c["mde_rel"]),
            f(&c["alpha"]),
            f(&c["power"]),
        );
        assert_eq!(json!(got), c["expected"], "{c}");
    }
    for c in cases(&v["mean"]) {
        let got = required_sample_per_arm_mean(
            f(&c["mean"]),
            f(&c["variance"]),
            f(&c["mde_rel"]),
            f(&c["alpha"]),
            f(&c["power"]),
        );
        assert_eq!(json!(got), c["expected"], "{c}");
    }
}

#[test]
fn sample_ratio() {
    let v = load("srm");
    let tol = f(&v["tolerance"]);
    for c in cases(&v["cases"]) {
        let weights: Vec<f64> = cases(&c["weights"]).iter().map(f).collect();
        let counts: Vec<u64> = cases(&c["counts"])
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        let s = srm(&weights, &counts);
        let got = json!({
            "live": s.live, "expected": s.expected, "chi2": num(s.chi2), "df": s.df, "p": num(s.p),
        });
        same(
            &got,
            &c["expected"],
            tol,
            &format!("srm {} {}", c["weights"], c["counts"]),
        );
    }
}

#[test]
fn metrics() {
    let v = load("metrics");
    let tol = f(&v["tolerance"]);
    for c in cases(&v["cases"]) {
        let accs = arm_moments(&c["arms"]);
        let name = |i: usize| format!("a{i}");
        let got = if c["kind"] == "ratio" {
            let out = ratio_metric(0, &accs, None);
            let variants: Vec<Value> = out
                .arms
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    json!({
                        "variant": name(i), "users": a.users,
                        "numerator_mean": num(a.numerator_mean),
                        "denominator_mean": num(a.denominator_mean),
                        "ratio": num(a.ratio), "estimate_variance": num(a.estimate_variance),
                    })
                })
                .collect();
            json!({"variants": variants, "comparisons": comparisons(&out.comparisons)})
        } else {
            let cuped = c["cuped"].as_bool().unwrap();
            let out = mean_metric(0, &accs, cuped, None);
            let variants: Vec<Value> = out
                .arms
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    json!({
                        "variant": name(i), "users": a.users,
                        "mean": num(a.mean), "variance": num(a.variance),
                    })
                })
                .collect();
            let mut got =
                json!({"variants": variants, "comparisons": comparisons(&out.comparisons)});
            if cuped {
                got["theta"] = json!(out.theta);
            }
            got
        };
        same(&got, &c["expected"], tol, c["name"].as_str().unwrap());
    }
}

fn direction(d: Option<Direction>) -> Value {
    match d {
        Some(Direction::Increase) => json!("increase"),
        Some(Direction::Decrease) => json!("decrease"),
        None => Value::Null,
    }
}

fn role(r: Role) -> &'static str {
    match r {
        Role::Primary => "primary",
        Role::Guardrail => "guardrail",
    }
}

fn analysis_json(arms: &[Arm], a: &Analysis) -> Value {
    let arm_counts: Vec<Value> = arms
        .iter()
        .zip(&a.arms)
        .enumerate()
        .map(|(i, (arm, c))| {
            json!({
                "id": arm.name, "weight": arm.weight, "is_control": i == 0,
                "exposures": c.exposures, "conversions": c.conversions, "rate": c.rate,
            })
        })
        .collect();
    let analyses: Vec<Value> = a
        .metrics
        .iter()
        .map(|m| {
            let counts: Vec<Value> = m
                .counts
                .iter()
                .map(|c| {
                    let mut o = json!({
                        "id": arms[c.arm].name, "exposures": c.exposures, "conversions": c.conversions,
                    });
                    if m.value_kind {
                        o["mean"] = num(c.mean);
                    }
                    o
                })
                .collect();
            let lifts: Vec<Value> = m
                .arms
                .iter()
                .map(|x| {
                    json!({
                        "id": arms[x.arm].name, "lift": x.lift, "ci95": pair(Some(x.ci95)),
                        "ci99": pair(Some(x.ci99)), "p_value": x.p_value,
                        "significant": x.significant, "moved": x.moved, "harm": x.harm,
                        "no_baseline": x.no_baseline,
                    })
                })
                .collect();
            let mut o = json!({
                "metric": m.metric, "role": role(m.role),
                "desired_direction": direction(m.direction),
                "direction_assumed": m.direction_assumed, "counts": counts, "arms": lifts,
            });
            o["status"] = match &m.status {
                Status::Analyzed => json!("analyzed"),
                Status::InsufficientData => json!("insufficient_data"),
                Status::NotAnalyzed(reason) => {
                    o["reason"] = json!(reason);
                    json!("not_analyzed")
                }
            };
            o
        })
        .collect();
    json!({
        "arms": arm_counts, "analyses": analyses,
        "srm": {"p_value": num(a.srm_p), "tripped": a.srm_tripped},
        "required_per_arm": a.required_per_arm,
    })
}

fn assessment_json(arms: &[Arm], a: &Assessment) -> Value {
    let verdict = match a.verdict {
        Verdict::TurnOff => "turn_off",
        Verdict::Investigate => "investigate",
        Verdict::Review => "review",
        Verdict::Ship => "ship",
        Verdict::ConcludeInconclusive => "conclude_inconclusive",
        Verdict::Ramp => "ramp",
        Verdict::KeepRunning => "keep_running",
    };
    let kind = match a.kind {
        Kind::Experiment => "experiment",
        Kind::Rollout => "rollout",
    };
    let mut next = json!({
        "kind": match a.next_action.kind {
            NextActionKind::FixInstrumentation => "fix_instrumentation",
            NextActionKind::SetWeights => "set_weights",
            NextActionKind::SetMetricDirection => "set_metric_direction",
            NextActionKind::Conclude => "conclude",
            NextActionKind::Wait => "wait",
        },
        "summary": a.next_action.summary,
    });
    if let Some(w) = &a.next_action.weights {
        let by_name: Map<String, Value> = arms
            .iter()
            .zip(w)
            .map(|(arm, w)| (arm.name.to_owned(), json!(w)))
            .collect();
        next["weights"] = Value::Object(by_name);
    }
    if let Some(c) = &a.next_action.command {
        next["command"] = json!(c);
    }
    if let Some(file) = &a.next_action.file {
        next["file"] = json!(file);
    }
    let guardrails: Vec<Value> = a
        .guardrails
        .iter()
        .map(|g| {
            let mut o = json!({
                "metric": g.metric,
                "status": match g.status {
                    GuardrailStatus::Clean => "clean",
                    GuardrailStatus::Harmed => "harmed",
                    GuardrailStatus::Improved => "improved",
                    GuardrailStatus::MovedUnknownDirection => "moved_unknown_direction",
                    GuardrailStatus::NotAnalyzed => "not_analyzed",
                    GuardrailStatus::InsufficientData => "insufficient_data",
                },
            });
            if let Some(r) = &g.reason {
                o["reason"] = json!(r);
            }
            o
        })
        .collect();
    json!({
        "verdict": verdict, "kind": kind, "reasons": a.reasons, "next_action": next,
        "decision_draft": a.decision_draft, "caveats": a.caveats,
        "progress": a.progress.map(|p| json!({
            "per_arm_min": p.per_arm_min, "required_per_arm": p.required_per_arm,
            "eta_days": p.eta_days,
        })),
        "guardrails": guardrails,
        "primary": {
            "metric": a.primary.metric, "lift": num(a.primary.lift), "ci": pair(a.primary.ci),
            "p_value": num(a.primary.p_value), "significant": a.primary.significant,
        },
    })
}

#[test]
fn experiments() {
    let v = load("experiments");
    let tol = f(&v["tolerance"]);
    for c in cases(&v["cases"]) {
        let (name, input) = (c["name"].as_str().unwrap(), &c["input"]);
        let arms: Vec<Arm> = cases(&input["arms"])
            .iter()
            .map(|a| Arm {
                name: a["name"].as_str().unwrap(),
                weight: f(&a["weight"]),
                users: a["users"].as_u64().unwrap(),
            })
            .collect();
        let data: Vec<(Vec<Moments>, Vec<u64>)> = cases(&input["metrics"])
            .iter()
            .map(|m| {
                let with_value = cases(&m["arms"])
                    .iter()
                    .filter_map(|a| a.get("with_value").and_then(Value::as_u64))
                    .collect();
                (arm_moments(&m["arms"]), with_value)
            })
            .collect();
        let metrics: Vec<Metric> = cases(&input["metrics"])
            .iter()
            .zip(&data)
            .map(|(m, (moments, with_value))| Metric {
                name: m["name"].as_str().unwrap(),
                role: if m["role"] == "primary" {
                    Role::Primary
                } else {
                    Role::Guardrail
                },
                direction: match m["direction"].as_str() {
                    Some("increase") => Some(Direction::Increase),
                    Some("decrease") => Some(Direction::Decrease),
                    _ => None,
                },
                values: match m["kind"].as_str().unwrap() {
                    "conversion" => Values::Conversion(moments),
                    "mean" => Values::Mean {
                        moments,
                        with_value,
                    },
                    _ => Values::Ratio {
                        moments,
                        with_value,
                    },
                },
                not_analyzed: m["not_analyzed"].as_str(),
            })
            .collect();
        let analysis = analyze(&arms, &metrics);
        same(
            &analysis_json(&arms, &analysis),
            &c["expected"]["analysis"],
            tol,
            &format!("{name}: analysis"),
        );
        let daily_rate: Vec<f64> = cases(&input["daily_rate"]).iter().map(f).collect();
        let windows: Option<Vec<Option<u32>>> = input["metric_window_days"]
            .as_array()
            .map(|w| w.iter().map(|d| d.as_u64().map(|d| d as u32)).collect());
        let assessment = assess(&VerdictInput {
            experiment_id: input["experiment_id"].as_str().unwrap(),
            arms: &arms,
            analysis: &analysis,
            daily_rate: &daily_rate,
            window_days: input["window_days"].as_u64().unwrap() as u32,
            days_without_exposure: input["days_without_exposure"].as_u64().map(|d| d as u32),
            weights_day: input["weights_day"].as_str().unwrap(),
            event_window: windows
                .as_deref()
                .map_or(EventWindow::OneDay, EventWindow::PerMetric),
            concluded: input["concluded"].as_bool().unwrap_or(false),
        })
        .unwrap();
        same(
            &assessment_json(&arms, &assessment),
            &c["expected"]["assessment"],
            tol,
            &format!("{name}: assessment"),
        );
    }
}
