//! Runs dif-stats' experiment vectors through the JSON interface.

use dif_stats_wasm::{analyze, assess, metric};
use serde_json::{json, Value};

fn load() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../dif-stats/tests/vectors/experiments.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn call(f: fn(&str) -> Result<String, String>, input: &Value) -> Value {
    serde_json::from_str(&f(&input.to_string()).unwrap()).unwrap()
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
            let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            assert_eq!(keys(got), keys(want), "{at}: got {got}, want {want}");
            for (k, w) in w {
                same(&g[k], w, tol, &format!("{at}.{k}"));
            }
        }
        _ => assert_eq!(got, want, "{at}"),
    }
}

#[test]
fn experiments() {
    let v = load();
    let tol = v["tolerance"].as_f64().unwrap();
    for c in v["cases"].as_array().unwrap() {
        let (name, input, want) = (c["name"].as_str().unwrap(), &c["input"], &c["expected"]);
        let analysis = call(analyze, input);
        same(
            &analysis,
            &want["analysis"],
            tol,
            &format!("{name}: analysis"),
        );
        let mut verdict_input = input.clone();
        verdict_input["analysis"] = analysis;
        let assessment = call(assess, &verdict_input);
        same(
            &assessment,
            &want["assessment"],
            tol,
            &format!("{name}: assessment"),
        );
    }
}

// A store's answer: each arm's estimate and each comparison.
fn answer(arms: &Value, m: &Value) -> Value {
    let ratio = m["kind"] == "ratio";
    let kind = if ratio { "ratio" } else { "mean" };
    let out = call(metric, &json!({"kind": kind, "arms": m["arms"]}));
    let answer_arms: Vec<Value> = out["arms"]
        .as_array()
        .unwrap()
        .iter()
        .zip(m["arms"].as_array().unwrap())
        .map(|(a, sums)| {
            let users = a["users"].as_f64().unwrap();
            let (mean, variance) = if ratio {
                let per_user = a["estimate_variance"].as_f64().map(|v| v * users);
                (a["ratio"].clone(), json!(per_user))
            } else {
                (a["mean"].clone(), a["variance"].clone())
            };
            json!({
                "users": a["users"], "mean": mean, "variance": variance,
                "with_value": sums.get("with_value").cloned().unwrap_or(json!(0)),
            })
        })
        .collect();
    let comparisons: Vec<Value> = out["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c["variant"] = arms[c["variant"].as_u64().unwrap() as usize]["name"].clone();
            c
        })
        .collect();
    json!({"arms": answer_arms, "comparisons": comparisons})
}

#[test]
fn an_answer_gives_the_analysis_of_its_sums() {
    let v = load();
    let tol = v["tolerance"].as_f64().unwrap();
    for c in v["cases"].as_array().unwrap() {
        let mut input = c["input"].clone();
        let arms = input["arms"].clone();
        for m in input["metrics"].as_array_mut().unwrap() {
            m["answer"] = answer(&arms, m);
            m["arms"] = json!([]);
        }
        same(
            &call(analyze, &input),
            &c["expected"]["analysis"],
            tol,
            c["name"].as_str().unwrap(),
        );
    }
}
