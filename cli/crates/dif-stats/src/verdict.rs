use crate::analysis::{enough_data, round_half_up};
use crate::{Analysis, Arm, ArmLift, Direction, MetricAnalysis, Role, Status};

pub const NO_EXPOSURE_GRACE_DAYS: u32 = 2;
pub const MIN_DAYS_SHIP: u32 = 7;
pub const MAX_DAYS: u32 = 42;
pub const RAMP_MIN_DAYS: u32 = 7;
pub const RAMP_MIN_TREATMENT_EXPOSURES: u64 = 1000;
pub const RAMP_LADDER: [f64; 5] = [1.0, 5.0, 10.0, 25.0, 50.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Verdict {
    TurnOff,
    Investigate,
    Review,
    Ship,
    ConcludeInconclusive,
    Ramp,
    KeepRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Kind {
    Experiment,
    Rollout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum NextActionKind {
    FixInstrumentation,
    SetWeights,
    SetMetricDirection,
    Conclude,
    Wait,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NextAction {
    pub kind: NextActionKind,
    pub summary: String,
    /// The weight to set for each arm, in arm order.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub weights: Option<Vec<f64>>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub command: Option<String>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum GuardrailStatus {
    Clean,
    Harmed,
    Improved,
    MovedUnknownDirection,
    NotAnalyzed,
    InsufficientData,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GuardrailSummary {
    pub metric: String,
    pub status: GuardrailStatus,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PrimarySummary {
    pub metric: String,
    pub lift: Option<f64>,
    pub ci: Option<(f64, f64)>,
    pub p_value: Option<f64>,
    pub significant: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Progress {
    pub per_arm_min: u64,
    pub required_per_arm: Option<u64>,
    pub eta_days: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Assessment {
    pub verdict: Verdict,
    pub kind: Kind,
    pub reasons: Vec<String>,
    pub next_action: NextAction,
    pub decision_draft: Option<String>,
    pub caveats: Vec<String>,
    pub progress: Option<Progress>,
    pub guardrails: Vec<GuardrailSummary>,
    pub primary: PrimarySummary,
}

/// How long after first exposure a metric counts events.
#[derive(Clone, Copy, Debug)]
pub enum EventWindow<'a> {
    /// 24 hours for each metric.
    OneDay,
    /// Days for each metric of the analysis. None has no limit.
    PerMetric(&'a [Option<u32>]),
}

#[derive(Clone, Copy, Debug)]
pub struct VerdictInput<'a> {
    pub experiment_id: &'a str,
    /// Control first.
    pub arms: &'a [Arm<'a>],
    pub analysis: &'a Analysis,
    /// Each arm's new users a day.
    pub daily_rate: &'a [f64],
    /// Days at the current weights.
    pub window_days: u32,
    /// Days since activation, while no user is exposed.
    pub days_without_exposure: Option<u32>,
    /// Day of the last weight change, or today: YYYY-MM-DD.
    pub weights_day: &'a str,
    pub event_window: EventWindow<'a>,
    pub concluded: bool,
}

// Number.toFixed of the TypeScript this replaces: ties go up.
fn to_fixed(x: f64, places: usize) -> String {
    let scale = 10f64.powi(places as i32);
    let scaled = x * scale;
    if scaled.fract() == 0.5 && x.mul_add(scale, -scaled) == 0.0 {
        return format!("{:.places$}", (scaled.floor() + 1.0) / scale);
    }
    format!("{x:.places$}")
}

fn round(x: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    round_half_up(x * scale) / scale
}

pub fn fmt_pct(x: f64) -> String {
    let s = to_fixed(x.abs(), 1);
    let sign = if x < 0.0 && s != "0.0" { "-" } else { "+" };
    format!("{sign}{s}%")
}

pub fn fmt_p(p: f64) -> String {
    if p < 0.001 {
        "p<0.001".to_owned()
    } else {
        format!("p={}", to_fixed(p, 3))
    }
}

pub fn fmt_int(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// Metric names come from track() calls. Quote everything.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    if !s.is_empty() && s.chars().all(plain) {
        s.to_owned()
    } else {
        shell_quote(s)
    }
}

fn short_reason(reason: Option<&str>) -> &str {
    match reason {
        None | Some("") => "unknown",
        Some("not_in_catalog") => "not in catalog",
        Some(r) => r.strip_prefix("kind_not_supported:").unwrap_or(r),
    }
}

fn status_word(g: &GuardrailSummary) -> String {
    match g.status {
        GuardrailStatus::Clean => "clean".to_owned(),
        GuardrailStatus::Harmed => "harmed".to_owned(),
        GuardrailStatus::Improved => "improved".to_owned(),
        GuardrailStatus::MovedUnknownDirection => "moved (direction not set)".to_owned(),
        GuardrailStatus::InsufficientData => "insufficient data".to_owned(),
        GuardrailStatus::NotAnalyzed => {
            format!("not analyzed ({})", short_reason(g.reason.as_deref()))
        }
    }
}

// Same per-pair floor as the harm check.
fn is_thin(a: &MetricAnalysis) -> bool {
    let Some(control) = a.counts.iter().find(|c| c.arm == 0) else {
        return true;
    };
    let mut others = a.counts.iter().filter(|c| c.arm != 0).peekable();
    others.peek().is_none() || others.any(|c| !enough_data(a.value_kind, control, c))
}

fn summarize_guardrails(analyses: &[MetricAnalysis]) -> Vec<GuardrailSummary> {
    analyses
        .iter()
        .filter(|a| a.role == Role::Guardrail)
        .map(|a| {
            let (status, reason) = match &a.status {
                Status::NotAnalyzed(r) => (GuardrailStatus::NotAnalyzed, Some(r.clone())),
                Status::InsufficientData => (GuardrailStatus::InsufficientData, None),
                Status::Analyzed if a.arms.iter().any(|x| x.harm) => {
                    (GuardrailStatus::Harmed, None)
                }
                Status::Analyzed if a.arms.iter().any(|x| x.moved) => match a.direction {
                    None => (GuardrailStatus::MovedUnknownDirection, None),
                    Some(_) => (GuardrailStatus::Improved, None),
                },
                Status::Analyzed if is_thin(a) => (GuardrailStatus::InsufficientData, None),
                Status::Analyzed => (GuardrailStatus::Clean, None),
            };
            GuardrailSummary {
                metric: a.metric.clone(),
                status,
                reason,
            }
        })
        .collect()
}

fn guardrail_text(g: &[GuardrailSummary]) -> String {
    if g.is_empty() {
        return "none declared".to_owned();
    }
    let parts: Vec<String> = g
        .iter()
        .map(|x| format!("{} {}", x.metric, status_word(x)))
        .collect();
    parts.join("; ")
}

fn good_direction(m: &MetricAnalysis, value: f64) -> bool {
    if m.direction == Some(Direction::Decrease) {
        value < 0.0
    } else {
        value > 0.0
    }
}

fn by_size(arms: impl Iterator<Item = ArmLift>) -> Vec<ArmLift> {
    let mut sorted: Vec<ArmLift> = arms.collect();
    sorted.sort_by(|p, q| q.lift.abs().total_cmp(&p.lift.abs()));
    sorted
}

fn primary_summary(m: &MetricAnalysis) -> PrimarySummary {
    let sorted = by_size(m.arms.iter().copied());
    let best = sorted
        .iter()
        .find(|x| x.significant && good_direction(m, x.lift))
        .or(sorted.first());
    let Some(best) = best else {
        return PrimarySummary {
            metric: m.metric.clone(),
            lift: None,
            ci: None,
            p_value: None,
            significant: false,
        };
    };
    let shown = !best.no_baseline;
    PrimarySummary {
        metric: m.metric.clone(),
        lift: shown.then(|| round(best.lift, 1)),
        ci: shown.then(|| (round(best.ci95.0, 1), round(best.ci95.1, 1))),
        p_value: Some(round(best.p_value, 4)),
        significant: best.significant,
    }
}

fn build_progress(input: &VerdictInput) -> Option<Progress> {
    let a = input.analysis;
    let mut min: Option<usize> = None;
    for (i, arm) in input.arms.iter().enumerate() {
        if arm.weight > 0.0 && min.map_or(true, |m| a.arms[i].exposures < a.arms[m].exposures) {
            min = Some(i);
        }
    }
    let min = min?;
    let exposures = a.arms[min].exposures;
    let rate = input.daily_rate.get(min).copied().unwrap_or(0.0);
    let eta_days = a.required_per_arm.and_then(|required| {
        if exposures >= required {
            Some(0)
        } else if rate > 0.0 {
            Some(((required - exposures) as f64 / rate).ceil() as u64)
        } else {
            None
        }
    });
    Some(Progress {
        per_arm_min: exposures,
        required_per_arm: a.required_per_arm,
        eta_days,
    })
}

fn ci95(x: &ArmLift) -> String {
    format!("95% CI {} to {}", fmt_pct(x.ci95.0), fmt_pct(x.ci95.1))
}

/// The verdict of one experiment. None without a primary metric.
pub fn assess(input: &VerdictInput) -> Option<Assessment> {
    let (arms, a, id) = (input.arms, input.analysis, input.experiment_id);
    let treatments = arms.get(1..)?;
    let kind = if arms.len() == 2 && treatments[0].weight < 50.0 {
        Kind::Rollout
    } else {
        Kind::Experiment
    };
    let file = format!("dif/experiments/active/{id}.md");
    let primary = a.metrics.iter().find(|m| m.role == Role::Primary)?;
    let guardrails = summarize_guardrails(&a.metrics);
    let progress = build_progress(input);
    let days = input.window_days;

    let mut caveats = match input.event_window {
        EventWindow::OneDay => {
            vec!["Conversions count events within 24h of first exposure.".to_owned()]
        }
        EventWindow::PerMetric(days) => a
            .metrics
            .iter()
            .zip(days)
            .filter_map(|(m, d)| {
                let unit = if *d == Some(1) { "day" } else { "days" };
                d.map(|d| {
                    format!(
                        "{} counts events within {d} {unit} of first exposure.",
                        m.metric
                    )
                })
            })
            .collect(),
    };
    if primary.direction_assumed {
        caveats
            .push("Primary metric direction assumed \"increase\". Set it in Metrics.".to_owned());
    }
    for g in &guardrails {
        if g.status == GuardrailStatus::NotAnalyzed {
            let why = short_reason(g.reason.as_deref());
            caveats.push(format!("Guardrail {} not analyzed: {why}.", g.metric));
        }
    }
    if kind == Kind::Rollout && guardrails.is_empty() {
        caveats.push("No guardrails declared. Ramps check time and traffic only.".to_owned());
    }

    let done =
        |verdict: Verdict, reasons: Vec<String>, next_action: NextAction, draft: Option<String>| {
            let mut caveats = caveats.clone();
            if verdict == Verdict::KeepRunning && kind == Kind::Experiment {
                let fixed = "Fixed-horizon test. Calls before the sample target are not made.";
                caveats.push(fixed.to_owned());
            }
            let (next_action, draft) = if input.concluded {
                let next = NextAction {
                    kind: NextActionKind::Conclude,
                    summary: "Already concluded. No action is needed.".to_owned(),
                    weights: None,
                    command: None,
                    file: None,
                };
                (next, None)
            } else {
                (next_action, draft)
            };
            Some(Assessment {
                verdict,
                kind,
                reasons,
                next_action,
                decision_draft: draft,
                caveats,
                progress,
                guardrails: guardrails.clone(),
                primary: primary_summary(primary),
            })
        };
    let action = |kind: NextActionKind, summary: String| NextAction {
        kind,
        summary,
        weights: None,
        command: None,
        file: None,
    };
    let conclude = |draft: &str, summary: &str| NextAction {
        command: Some(format!(
            "dif conclude {} --results --decision {}",
            shell_word(id),
            shell_quote(draft)
        )),
        file: Some(file.clone()),
        ..action(NextActionKind::Conclude, summary.to_owned())
    };
    let set_weights = |summary: String, weights: Vec<f64>| NextAction {
        weights: Some(weights),
        file: Some(file.clone()),
        ..action(NextActionKind::SetWeights, summary)
    };

    // Rule 0: traffic already off.
    if !treatments.is_empty() && treatments.iter().all(|t| t.weight == 0.0) {
        let draft = format!("Killed. Traffic set to control on {}.", input.weights_day);
        let reasons = vec!["Already off. Conclude to clean up.".to_owned()];
        let next = conclude(&draft, "Conclude the experiment.");
        return done(Verdict::TurnOff, reasons, next, Some(draft));
    }

    // Rule 1: broken data.
    let mut problems = Vec::new();
    if let (true, Some(p)) = (a.srm_tripped, a.srm_p) {
        problems.push(format!(
            "Sample ratio mismatch ({}). Check assignment and exposure logging.",
            fmt_p(p)
        ));
    }
    if let Some(idle) = input.days_without_exposure {
        if idle > NO_EXPOSURE_GRACE_DAYS {
            problems.push(format!(
                "No exposures {idle} days after activation. Check the dif() call site and events sink."
            ));
        }
    }
    let max_exposures = a.arms.iter().map(|x| x.exposures).max().unwrap_or(0);
    for (arm, counts) in arms.iter().zip(&a.arms) {
        if arm.weight > 0.0 && counts.exposures == 0 && max_exposures > 100 {
            problems.push(format!(
                "Arm {} has no exposures. Check its branch.",
                arm.name
            ));
        }
    }
    if let Status::NotAnalyzed(reason) = &primary.status {
        problems.push(format!(
            "Primary metric {} not analyzed: {reason}.",
            primary.metric
        ));
    }
    if let Some(first) = problems.first() {
        let next = action(NextActionKind::FixInstrumentation, first.clone());
        return done(Verdict::Investigate, problems, next, None);
    }

    // Rule 2: harm.
    // No baseline has no lift. Print the counts.
    let harm_size = |m: &MetricAnalysis, x: &ArmLift| {
        let size = if x.no_baseline {
            let conv = |arm: usize| {
                m.counts
                    .iter()
                    .find(|c| c.arm == arm)
                    .map_or(0, |c| c.conversions)
            };
            let what = if m.value_kind {
                "users with a value"
            } else {
                "conversions"
            };
            format!(
                "{} {what} vs {} in control",
                fmt_int(conv(x.arm)),
                fmt_int(conv(0))
            )
        } else {
            fmt_pct(x.lift)
        };
        format!("{size} ({})", fmt_p(x.p_value))
    };
    let harms: Vec<(&MetricAnalysis, &ArmLift)> = a
        .metrics
        .iter()
        .flat_map(|m| m.arms.iter().filter(|x| x.harm).map(move |x| (m, x)))
        .collect();
    if let Some(&(m, x)) = harms.first() {
        let reasons = harms
            .iter()
            .map(|(m, x)| {
                format!(
                    "{} harms {}: {}.",
                    arms[x.arm].name,
                    m.metric,
                    harm_size(m, x)
                )
            })
            .collect();
        let weights = (0..arms.len())
            .map(|i| if i == 0 { 100.0 } else { 0.0 })
            .collect();
        let draft = format!(
            "Killed. {} regressed {}{} {} over {days}d.",
            arms[x.arm].name,
            m.metric,
            if x.no_baseline { ":" } else { "" },
            harm_size(m, x)
        );
        let next = set_weights(
            "Set all traffic to control, then conclude.".to_owned(),
            weights,
        );
        return done(Verdict::TurnOff, reasons, next, Some(draft));
    }

    // Rule 3: move with no known direction.
    let unknown: Vec<&GuardrailSummary> = guardrails
        .iter()
        .filter(|g| g.status == GuardrailStatus::MovedUnknownDirection)
        .collect();
    if let Some(first) = unknown.first() {
        let reasons = unknown
            .iter()
            .map(|g| format!("{} moved and has no desired direction.", g.metric))
            .collect();
        let summary = format!("Set the desired direction for {} in Metrics.", first.metric);
        let next = action(NextActionKind::SetMetricDirection, summary);
        return done(Verdict::Review, reasons, next, None);
    }

    // Rule 4: rollouts ramp or wait.
    if kind == Kind::Rollout {
        let t = &treatments[0];
        let exposures = a.arms.get(1).map_or(0, |x| x.exposures);
        let mut wait = Vec::new();
        if days < RAMP_MIN_DAYS {
            wait.push(format!("{days} of {RAMP_MIN_DAYS} days at {}%.", t.weight));
        }
        if exposures < RAMP_MIN_TREATMENT_EXPOSURES {
            wait.push(format!(
                "{} of {} treatment exposures.",
                fmt_int(exposures),
                fmt_int(RAMP_MIN_TREATMENT_EXPOSURES)
            ));
        }
        for g in &guardrails {
            if matches!(
                g.status,
                GuardrailStatus::NotAnalyzed | GuardrailStatus::InsufficientData
            ) {
                wait.push(format!(
                    "Guardrail {} blocks ramp: {}.",
                    g.metric,
                    status_word(g)
                ));
            }
        }
        for m in &a.metrics {
            if m.role == Role::Guardrail && m.status == Status::Analyzed && m.direction.is_none() {
                wait.push(format!(
                    "Guardrail {} blocks ramp: direction not set.",
                    m.metric
                ));
            }
        }
        let Some(first) = wait.first() else {
            let next = RAMP_LADDER
                .into_iter()
                .find(|&s| s > t.weight)
                .unwrap_or(50.0);
            let reasons = vec![
                format!(
                    "{days} days at {}% with {} treatment exposures.",
                    t.weight,
                    fmt_int(exposures)
                ),
                format!("Guardrails: {}.", guardrail_text(&guardrails)),
            ];
            let summary = format!("Ramp {} to {next}%.", t.name);
            let action = set_weights(summary, vec![100.0 - next, next]);
            return done(Verdict::Ramp, reasons, action, None);
        };
        let summary = format!("Keep {} at {}%. {first}", t.name, t.weight);
        let next = action(NextActionKind::Wait, summary);
        return done(Verdict::KeepRunning, wait, next, None);
    }

    // Rules 5, 5b, 6: fixed-horizon experiments.
    let required = a.required_per_arm;
    let per_arm_min = progress.map_or(0, |p| p.per_arm_min);
    let target_met = required.is_some_and(|r| per_arm_min >= r);
    let days_met = days >= MIN_DAYS_SHIP;
    let metric = &primary.metric;
    let good = |x: &ArmLift| x.significant && good_direction(primary, x.lift);
    let winner = by_size(primary.arms.iter().copied().filter(good))
        .into_iter()
        .next();
    let loser = primary
        .arms
        .iter()
        .find(|x| x.significant && !good_direction(primary, x.lift));
    let effect = |x: &ArmLift| {
        format!(
            "{} {metric} ({}), {}",
            fmt_pct(x.lift),
            ci95(x),
            fmt_p(x.p_value)
        )
    };

    if let (true, Some(required), Some(w)) = (days_met && target_met, required, &winner) {
        let name = arms[w.arm].name;
        let rails = format!("Guardrails: {}.", guardrail_text(&guardrails));
        let draft = format!("Shipped {name}. {} over {days}d. {rails}", effect(w));
        let reasons = vec![
            format!("{name} {}.", effect(w)),
            format!(
                "Sample target reached: {} of {} per arm.",
                fmt_int(per_arm_min),
                fmt_int(required)
            ),
            rails,
        ];
        let next = conclude(&draft, &format!("Conclude and ship {name}."));
        return done(Verdict::Ship, reasons, next, Some(draft));
    }

    if let (true, Some(l)) = (days_met && target_met, loser) {
        let call = format!("{} {}", arms[l.arm].name, effect(l));
        let draft = format!("Killed. {call} over {days}d. Kept control.");
        let next = conclude(&draft, "Conclude and keep control.");
        return done(
            Verdict::TurnOff,
            vec![format!("{call}.")],
            next,
            Some(draft),
        );
    }

    // Wait a full week even when the target fills early.
    if (target_met && days_met) || days >= MAX_DAYS {
        let best = by_size(primary.arms.iter().copied().filter(|x| !x.no_baseline))
            .into_iter()
            .next();
        let next = if target_met {
            "abandon or test a bolder change"
        } else {
            "re-run on a higher-traffic surface or abandon"
        };
        let draft = match best {
            Some(b) => format!(
                "Inconclusive after {days}d. {} {} {metric} ({}). No effect larger than ±{}% likely. Next: {next}.",
                arms[b.arm].name,
                fmt_pct(b.lift),
                ci95(&b),
                to_fixed(b.ci95.0.abs().max(b.ci95.1.abs()), 1)
            ),
            None => format!(
                "Inconclusive after {days}d. Not enough data on {metric}. Next: {next}."
            ),
        };
        let reason = if target_met {
            "Sample target reached with no significant effect.".to_owned()
        } else {
            format!(
                "{days} days at current weights, past the {MAX_DAYS}-day cap, sample target not reached."
            )
        };
        let action = conclude(&draft, "Conclude as inconclusive.");
        return done(
            Verdict::ConcludeInconclusive,
            vec![reason],
            action,
            Some(draft),
        );
    }

    // Rule 7: keep running.
    let mut reasons = Vec::new();
    if !days_met {
        reasons.push(format!("{days} of {MIN_DAYS_SHIP} days."));
    }
    match required {
        None => reasons.push("No sample target yet.".to_owned()),
        Some(r) if !target_met => reasons.push(format!(
            "{} of {} per arm ({}%).",
            fmt_int(per_arm_min),
            fmt_int(r),
            (per_arm_min as f64 / r as f64 * 100.0).floor()
        )),
        Some(_) => {}
    }
    let summary = match progress.and_then(|p| p.eta_days) {
        Some(eta) if eta > 0 => format!("Keep running. About {eta} more days."),
        _ => "Keep running.".to_owned(),
    };
    done(
        Verdict::KeepRunning,
        reasons,
        action(NextActionKind::Wait, summary),
        None,
    )
}
