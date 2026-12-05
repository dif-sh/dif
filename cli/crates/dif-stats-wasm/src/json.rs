use dif_stats::{
    ArmAnswer, ArmCounts, ArmLift, ArmTotals, Comparison, Direction, EventWindow, Metric,
    MetricAnalysis, Moments, Role, Status, Values, VerdictInput,
};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};

#[derive(Deserialize)]
struct Arm {
    name: String,
    weight: f64,
    #[serde(default)]
    users: u64,
}

#[derive(Deserialize)]
struct Sums {
    n: u64,
    x: f64,
    xx: f64,
    y: Option<f64>,
    yy: Option<f64>,
    xy: Option<f64>,
    #[serde(default)]
    with_value: u64,
}

impl Sums {
    fn moments(&self) -> Moments {
        match (self.y, self.yy, self.xy) {
            (Some(y), Some(yy), Some(xy)) => {
                Moments::from_paired_sums(self.n, self.x, y, self.xx, yy, xy)
            }
            _ => Moments::from_sums(self.n, self.x, self.xx),
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum MetricKind {
    Conversion,
    Mean,
    Ratio,
}

#[derive(Deserialize)]
struct AnswerArm {
    users: u64,
    mean: Option<f64>,
    variance: Option<f64>,
    #[serde(default)]
    with_value: u64,
}

#[derive(Deserialize)]
struct AnswerComparison {
    /// An arm's name.
    variant: String,
    diff: Option<f64>,
    se: Option<f64>,
    p: Option<f64>,
    rel_diff: Option<f64>,
    rel_se: Option<f64>,
}

#[derive(Deserialize)]
struct Answer {
    arms: Vec<AnswerArm>,
    comparisons: Vec<AnswerComparison>,
}

#[derive(Deserialize)]
struct MetricIn {
    name: String,
    role: Role,
    direction: Option<Direction>,
    kind: MetricKind,
    not_analyzed: Option<String>,
    /// Each arm's sums, in arm order.
    #[serde(default)]
    arms: Vec<Sums>,
    /// Replaces `arms` when a store computed the metric.
    answer: Option<Answer>,
}

#[derive(Deserialize)]
struct AnalyzeIn {
    arms: Vec<Arm>,
    metrics: Vec<MetricIn>,
}

fn parse<'a, T: Deserialize<'a>>(input: &'a str) -> Result<T, String> {
    serde_json::from_str(input).map_err(|e| e.to_string())
}

fn index(arms: &[Arm], name: &str) -> Result<usize, String> {
    arms.iter()
        .position(|a| a.name == name)
        .ok_or_else(|| format!("unknown arm: {name}"))
}

fn stats_arms(arms: &[Arm]) -> Vec<dif_stats::Arm<'_>> {
    arms.iter()
        .map(|a| dif_stats::Arm {
            name: &a.name,
            weight: a.weight,
            users: a.users,
        })
        .collect()
}

struct MetricData {
    moments: Vec<Moments>,
    with_value: Vec<u64>,
    answer_arms: Vec<ArmAnswer>,
    comparisons: Vec<Comparison>,
}

fn metric_data(arms: &[Arm], m: &MetricIn) -> Result<MetricData, String> {
    let answer = m.answer.as_ref();
    let comparisons = answer.map_or(Ok(Vec::new()), |a| {
        a.comparisons
            .iter()
            .map(|c| {
                Ok(Comparison {
                    variant: index(arms, &c.variant)?,
                    diff: c.diff,
                    se: c.se,
                    ci95: None,
                    p: c.p,
                    rel_diff: c.rel_diff,
                    rel_se: c.rel_se,
                })
            })
            .collect::<Result<Vec<_>, String>>()
    })?;
    Ok(MetricData {
        moments: m.arms.iter().map(Sums::moments).collect(),
        with_value: m.arms.iter().map(|a| a.with_value).collect(),
        answer_arms: answer.map_or(Vec::new(), |a| {
            a.arms
                .iter()
                .map(|x| ArmAnswer {
                    users: x.users,
                    mean: x.mean,
                    variance: x.variance,
                    with_value: x.with_value,
                })
                .collect()
        }),
        comparisons,
    })
}

fn values<'a>(m: &MetricIn, d: &'a MetricData) -> Values<'a> {
    let (moments, with_value) = (&d.moments[..], &d.with_value[..]);
    if m.answer.is_some() {
        return Values::Answer {
            value_kind: m.kind != MetricKind::Conversion,
            arms: &d.answer_arms,
            comparisons: &d.comparisons,
        };
    }
    match m.kind {
        MetricKind::Conversion => Values::Conversion(moments),
        MetricKind::Mean => Values::Mean {
            moments,
            with_value,
        },
        MetricKind::Ratio => Values::Ratio {
            moments,
            with_value,
        },
    }
}

fn analysis_json(arms: &[Arm], a: &dif_stats::Analysis) -> Value {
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
                        "id": arms[c.arm].name, "exposures": c.exposures,
                        "conversions": c.conversions,
                    });
                    if m.value_kind {
                        o["mean"] = json!(c.mean);
                    }
                    o
                })
                .collect();
            let lifts: Vec<Value> = m
                .arms
                .iter()
                .map(|x| {
                    json!({
                        "id": arms[x.arm].name, "lift": x.lift, "ci95": x.ci95, "ci99": x.ci99,
                        "p_value": x.p_value, "significant": x.significant, "moved": x.moved,
                        "harm": x.harm, "no_baseline": x.no_baseline,
                    })
                })
                .collect();
            let mut o = json!({
                "metric": m.metric, "role": m.role, "desired_direction": m.direction,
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
        "srm": {"p_value": a.srm_p, "tripped": a.srm_tripped},
        "required_per_arm": a.required_per_arm,
    })
}

/// Input: `arms` and `metrics`, as a case of `experiments.json`.
/// Output: that case's expected `analysis`.
pub fn analyze(input: &str) -> Result<String, String> {
    let input: AnalyzeIn = parse(input)?;
    let data = input
        .metrics
        .iter()
        .map(|m| metric_data(&input.arms, m))
        .collect::<Result<Vec<_>, _>>()?;
    let metrics: Vec<Metric> = input
        .metrics
        .iter()
        .zip(&data)
        .map(|(m, d)| Metric {
            name: &m.name,
            role: m.role,
            direction: m.direction,
            values: values(m, d),
            not_analyzed: m.not_analyzed.as_deref(),
        })
        .collect();
    let analysis = dif_stats::analyze(&stats_arms(&input.arms), &metrics);
    Ok(analysis_json(&input.arms, &analysis).to_string())
}

// A key with a null value is not a missing key.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<f64>>, D::Error> {
    Option::<f64>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct CountsIn {
    id: String,
    exposures: u64,
    conversions: u64,
    #[serde(default, deserialize_with = "present")]
    mean: Option<Option<f64>>,
}

#[derive(Deserialize)]
struct LiftIn {
    id: String,
    lift: f64,
    ci95: (f64, f64),
    ci99: (f64, f64),
    p_value: f64,
    significant: bool,
    moved: bool,
    harm: bool,
    no_baseline: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusIn {
    Analyzed,
    NotAnalyzed,
    InsufficientData,
}

#[derive(Deserialize)]
struct MetricAnalysisIn {
    metric: String,
    role: Role,
    status: StatusIn,
    reason: Option<String>,
    desired_direction: Option<Direction>,
    direction_assumed: bool,
    counts: Vec<CountsIn>,
    arms: Vec<LiftIn>,
}

#[derive(Deserialize)]
struct ArmCountsIn {
    id: String,
    exposures: u64,
    conversions: u64,
    rate: f64,
}

#[derive(Deserialize)]
struct SrmIn {
    p_value: Option<f64>,
    tripped: bool,
}

#[derive(Deserialize)]
struct AnalysisIn {
    arms: Vec<ArmCountsIn>,
    analyses: Vec<MetricAnalysisIn>,
    srm: SrmIn,
    required_per_arm: Option<u64>,
}

fn metric_analysis(arms: &[Arm], m: MetricAnalysisIn) -> Result<MetricAnalysis, String> {
    Ok(MetricAnalysis {
        role: m.role,
        status: match m.status {
            StatusIn::Analyzed => Status::Analyzed,
            StatusIn::InsufficientData => Status::InsufficientData,
            StatusIn::NotAnalyzed => Status::NotAnalyzed(m.reason.unwrap_or_default()),
        },
        direction: m.desired_direction,
        direction_assumed: m.direction_assumed,
        // Only a value metric's counts have a mean.
        value_kind: m.counts.iter().any(|c| c.mean.is_some()),
        counts: m
            .counts
            .iter()
            .map(|c| {
                Ok(ArmTotals {
                    arm: index(arms, &c.id)?,
                    exposures: c.exposures,
                    conversions: c.conversions,
                    mean: c.mean.flatten(),
                })
            })
            .collect::<Result<_, String>>()?,
        arms: m
            .arms
            .iter()
            .map(|x| {
                Ok(ArmLift {
                    arm: index(arms, &x.id)?,
                    lift: x.lift,
                    ci95: x.ci95,
                    ci99: x.ci99,
                    p_value: x.p_value,
                    significant: x.significant,
                    moved: x.moved,
                    harm: x.harm,
                    no_baseline: x.no_baseline,
                })
            })
            .collect::<Result<_, String>>()?,
        metric: m.metric,
    })
}

fn analysis(arms: &[Arm], a: AnalysisIn) -> Result<dif_stats::Analysis, String> {
    let counts = arms
        .iter()
        .map(|arm| {
            let c = a
                .arms
                .iter()
                .find(|c| c.id == arm.name)
                .ok_or_else(|| format!("analysis has no arm {}", arm.name))?;
            Ok(ArmCounts {
                exposures: c.exposures,
                conversions: c.conversions,
                rate: c.rate,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(dif_stats::Analysis {
        arms: counts,
        metrics: a
            .analyses
            .into_iter()
            .map(|m| metric_analysis(arms, m))
            .collect::<Result<_, _>>()?,
        srm_p: a.srm.p_value,
        srm_tripped: a.srm.tripped,
        required_per_arm: a.required_per_arm,
    })
}

#[derive(Deserialize)]
struct AssessIn {
    experiment_id: String,
    arms: Vec<Arm>,
    /// The output of `analyze`.
    analysis: AnalysisIn,
    daily_rate: Vec<f64>,
    window_days: u32,
    days_without_exposure: Option<u32>,
    weights_day: String,
    /// In `analysis.analyses` order. Null has no limit.
    metric_window_days: Option<Vec<Option<u32>>>,
    #[serde(default)]
    concluded: bool,
}

/// Input: a case's `input`, with `analysis` in place of `metrics`.
/// Output: that case's expected `assessment`, or null.
pub fn assess(input: &str) -> Result<String, String> {
    let input: AssessIn = parse(input)?;
    let analysis = analysis(&input.arms, input.analysis)?;
    let assessment = dif_stats::assess(&VerdictInput {
        experiment_id: &input.experiment_id,
        arms: &stats_arms(&input.arms),
        analysis: &analysis,
        daily_rate: &input.daily_rate,
        window_days: input.window_days,
        days_without_exposure: input.days_without_exposure,
        weights_day: &input.weights_day,
        event_window: input
            .metric_window_days
            .as_deref()
            .map_or(EventWindow::OneDay, EventWindow::PerMetric),
        concluded: input.concluded,
    });
    let Some(assessment) = assessment else {
        return Ok("null".to_owned());
    };
    let mut out = serde_json::to_value(&assessment).map_err(|e| e.to_string())?;
    if let Some(weights) = &assessment.next_action.weights {
        let by_name: Map<String, Value> = input
            .arms
            .iter()
            .zip(weights)
            .map(|(arm, w)| (arm.name.clone(), json!(w)))
            .collect();
        out["next_action"]["weights"] = Value::Object(by_name);
    }
    Ok(out.to_string())
}

#[derive(Deserialize)]
struct MetricOnlyIn {
    kind: MetricKind,
    #[serde(default)]
    cuped: bool,
    arms: Vec<Sums>,
}

/// Each arm's estimate and each comparison with arm 0.
/// Input: a case of `metrics.json`.
pub fn metric(input: &str) -> Result<String, String> {
    let input: MetricOnlyIn = parse(input)?;
    let moments: Vec<Moments> = input.arms.iter().map(Sums::moments).collect();
    let out = if input.kind == MetricKind::Ratio {
        serde_json::to_string(&dif_stats::ratio_metric(0, &moments, None))
    } else {
        serde_json::to_string(&dif_stats::mean_metric(0, &moments, input.cuped, None))
    };
    out.map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct SrmOnlyIn {
    weights: Vec<f64>,
    counts: Vec<u64>,
}

/// Input: a case of `srm.json`. Output: its `expected`.
pub fn srm(input: &str) -> Result<String, String> {
    let input: SrmOnlyIn = parse(input)?;
    if input.weights.len() != input.counts.len() {
        return Err("weights and counts differ in length".to_owned());
    }
    serde_json::to_string(&dif_stats::srm(&input.weights, &input.counts)).map_err(|e| e.to_string())
}
