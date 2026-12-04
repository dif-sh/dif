use crate::{
    mean_metric, normal_inverse_cdf, ratio_metric, required_sample_per_arm,
    required_sample_per_arm_mean, srm, Comparison, Moments,
};

pub const ALPHA: f64 = 0.05;
pub const HARM_ALPHA: f64 = 0.001;
pub const POWER: f64 = 0.8;
pub const MDE_REL: f64 = 0.1;
pub const SRM_P: f64 = 0.001;
pub const MIN_CONVERSIONS_FOR_HARM: u64 = 10;
/// Value metrics: in each arm of the pair.
pub const MIN_USERS_WITH_VALUE: u64 = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arm<'a> {
    pub name: &'a str,
    /// Percent of traffic.
    pub weight: f64,
    /// Exposed users, for the sample ratio check.
    pub users: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Role {
    Primary,
    Guardrail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Direction {
    Increase,
    Decrease,
}

/// One metric's moments for each arm, in arm order.
#[derive(Clone, Copy, Debug)]
pub enum Values<'a> {
    /// Each user's value is 0 or 1.
    Conversion(&'a [Moments]),
    /// `with_value` counts each arm's users that have a value.
    Mean {
        moments: &'a [Moments],
        with_value: &'a [u64],
    },
    Ratio {
        moments: &'a [Moments],
        with_value: &'a [u64],
    },
    /// The arms and comparisons that a store computed.
    Answer {
        /// Whether the metric is a mean or a ratio.
        value_kind: bool,
        arms: &'a [ArmAnswer],
        comparisons: &'a [Comparison],
    },
}

/// One arm of a metric that a store computed.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmAnswer {
    pub users: u64,
    /// A ratio metric gives its ratio here.
    pub mean: Option<f64>,
    /// Per user.
    pub variance: Option<f64>,
    /// For a value metric only.
    pub with_value: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Metric<'a> {
    pub name: &'a str,
    pub role: Role,
    pub direction: Option<Direction>,
    pub values: Values<'a>,
    /// A reason not to judge the metric.
    pub not_analyzed: Option<&'a str>,
}

/// One treatment against control, in percent of control.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Lift {
    pub lift: f64,
    pub ci95: (f64, f64),
    pub ci99: (f64, f64),
    pub p_value: f64,
    /// Treatment less control, not relative.
    pub diff: f64,
}

/// None when the comparison has too little data.
pub fn lift(c: &Comparison) -> Option<Lift> {
    let finite = |x: Option<f64>| x.filter(|v| v.is_finite());
    let (diff, se) = (finite(c.diff)?, finite(c.se)?);
    // Equal arms of only 0 or 1 have no spread.
    let p_value = match finite(c.p) {
        Some(p) => p,
        None if se == 0.0 => (diff == 0.0) as u8 as f64,
        None => return None,
    };
    let rel = finite(c.rel_diff);
    let rel_se = finite(c.rel_se);
    if rel.is_some() && rel_se.is_none() {
        return None;
    }
    let lift = rel.unwrap_or(0.0) * 100.0;
    let se = rel_se.unwrap_or(0.0) * 100.0;
    let interval = |z: f64| (lift - z * se, lift + z * se);
    Some(Lift {
        lift,
        ci95: interval(normal_inverse_cdf(0.975)),
        ci99: interval(normal_inverse_cdf(0.995)),
        p_value,
        diff,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmTotals {
    pub arm: usize,
    pub exposures: u64,
    /// For a value metric: the users with a value.
    pub conversions: u64,
    /// For a value metric only.
    pub mean: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmLift {
    pub arm: usize,
    pub lift: f64,
    pub ci95: (f64, f64),
    pub ci99: (f64, f64),
    pub p_value: f64,
    pub significant: bool,
    pub moved: bool,
    pub harm: bool,
    /// Control has no conversions. Lift and intervals are 0.
    pub no_baseline: bool,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Status {
    Analyzed,
    NotAnalyzed(String),
    InsufficientData,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MetricAnalysis {
    pub metric: String,
    pub role: Role,
    pub status: Status,
    pub direction: Option<Direction>,
    pub direction_assumed: bool,
    /// Whether the metric is a mean or a ratio.
    pub value_kind: bool,
    /// The arms with weight above 0.
    pub counts: Vec<ArmTotals>,
    pub arms: Vec<ArmLift>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmCounts {
    pub exposures: u64,
    /// Of the primary metric.
    pub conversions: u64,
    /// Percent.
    pub rate: f64,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Analysis {
    /// One for each arm, in arm order.
    pub arms: Vec<ArmCounts>,
    pub metrics: Vec<MetricAnalysis>,
    pub srm_p: Option<f64>,
    pub srm_tripped: bool,
    pub required_per_arm: Option<u64>,
}

// A broken variant has zero conversions, so a proportion
// counts both arms together. A mean needs each arm.
pub(crate) fn enough_data(value_kind: bool, control: &ArmTotals, variant: &ArmTotals) -> bool {
    if value_kind {
        control.conversions >= MIN_USERS_WITH_VALUE && variant.conversions >= MIN_USERS_WITH_VALUE
    } else {
        control.conversions + variant.conversions >= 2 * MIN_CONVERSIONS_FOR_HARM
    }
}

// Math.round of the TypeScript this replaces: ties go up.
pub(crate) fn round_half_up(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

struct Computed {
    value_kind: bool,
    /// Mean or ratio, then per-user variance, for each arm.
    stats: Vec<(Option<f64>, Option<f64>)>,
    totals: Vec<ArmTotals>,
    comparisons: Vec<Comparison>,
}

fn compute(values: &Values) -> Computed {
    let totals =
        |users: Vec<u64>, conversions: Vec<u64>, means: Option<&[(Option<f64>, Option<f64>)]>| {
            (0..users.len())
                .map(|arm| ArmTotals {
                    arm,
                    exposures: users[arm],
                    conversions: conversions.get(arm).copied().unwrap_or(0),
                    mean: means.and_then(|m| m[arm].0),
                })
                .collect()
        };
    match *values {
        Values::Conversion(moments) => {
            let out = mean_metric(0, moments, false, None);
            let stats: Vec<_> = out.arms.iter().map(|a| (a.mean, a.variance)).collect();
            let users = out.arms.iter().map(|a| a.users).collect();
            let conversions = out
                .arms
                .iter()
                .map(|a| {
                    a.mean
                        .map_or(0, |m| round_half_up(m * a.users as f64) as u64)
                })
                .collect();
            Computed {
                value_kind: false,
                totals: totals(users, conversions, None),
                stats,
                comparisons: out.comparisons,
            }
        }
        Values::Mean {
            moments,
            with_value,
        } => {
            let out = mean_metric(0, moments, false, None);
            let stats: Vec<_> = out.arms.iter().map(|a| (a.mean, a.variance)).collect();
            let users = out.arms.iter().map(|a| a.users).collect();
            Computed {
                value_kind: true,
                totals: totals(users, with_value.to_vec(), Some(&stats)),
                stats,
                comparisons: out.comparisons,
            }
        }
        Values::Answer {
            value_kind,
            arms,
            comparisons,
        } => {
            let stats: Vec<_> = arms.iter().map(|a| (a.mean, a.variance)).collect();
            let users = arms.iter().map(|a| a.users).collect();
            let conversions = arms
                .iter()
                .map(|a| match a.mean {
                    _ if value_kind => a.with_value,
                    Some(m) => round_half_up(m * a.users as f64) as u64,
                    None => 0,
                })
                .collect();
            Computed {
                value_kind,
                totals: totals(users, conversions, value_kind.then_some(&stats)),
                stats,
                comparisons: comparisons.to_vec(),
            }
        }
        Values::Ratio {
            moments,
            with_value,
        } => {
            let out = ratio_metric(0, moments, None);
            let stats: Vec<_> = out
                .arms
                .iter()
                .map(|a| (a.ratio, a.estimate_variance.map(|v| v * a.users as f64)))
                .collect();
            let users = out.arms.iter().map(|a| a.users).collect();
            Computed {
                value_kind: true,
                totals: totals(users, with_value.to_vec(), Some(&stats)),
                stats,
                comparisons: out.comparisons,
            }
        }
    }
}

fn judge(m: &Metric, c: &Computed, live: &[usize], treatments: &[usize]) -> MetricAnalysis {
    let assumed = m.role == Role::Primary && m.direction.is_none();
    let direction = if assumed {
        Some(Direction::Increase)
    } else {
        m.direction
    };
    let mut out = MetricAnalysis {
        metric: m.name.to_owned(),
        role: m.role,
        status: Status::InsufficientData,
        direction,
        direction_assumed: assumed,
        value_kind: c.value_kind,
        counts: Vec::new(),
        arms: Vec::new(),
    };
    if let Some(reason) = m.not_analyzed {
        out.status = Status::NotAnalyzed(reason.to_owned());
        return out;
    }
    out.counts = live
        .iter()
        .filter_map(|&i| c.totals.get(i).copied())
        .collect();
    let Some(control) = out.counts.iter().find(|t| t.arm == 0).copied() else {
        return out;
    };
    if control.exposures == 0 {
        return out;
    }
    let no_baseline = if c.value_kind {
        control.mean == Some(0.0)
    } else {
        control.conversions == 0
    };
    let alpha = ALPHA / treatments.len().max(1) as f64;
    for &t in treatments {
        let Some(v) = out.counts.iter().find(|x| x.arm == t) else {
            continue;
        };
        if v.exposures == 0 {
            continue;
        }
        let Some(s) = c.comparisons.iter().find(|x| x.variant == t).and_then(lift) else {
            continue;
        };
        let moved = enough_data(c.value_kind, &control, v) && s.p_value < HARM_ALPHA;
        let bad = match direction {
            Some(Direction::Increase) => s.diff < 0.0,
            Some(Direction::Decrease) => s.diff > 0.0,
            None => false,
        };
        // No baseline gives an infinite interval. Store zeros.
        let zero = |x: (f64, f64)| if no_baseline { (0.0, 0.0) } else { x };
        out.arms.push(ArmLift {
            arm: t,
            lift: if no_baseline { 0.0 } else { s.lift },
            ci95: zero(s.ci95),
            ci99: zero(s.ci99),
            p_value: s.p_value,
            significant: !no_baseline && s.p_value <= alpha,
            moved,
            harm: moved && bad,
            no_baseline,
        });
    }
    if !out.arms.is_empty() {
        out.status = Status::Analyzed;
    }
    out
}

/// Lift, interval, sample size and sample ratio check.
/// Arm 0 is control. The first metric is primary.
pub fn analyze(arms: &[Arm], metrics: &[Metric]) -> Analysis {
    let live: Vec<usize> = (0..arms.len()).filter(|&i| arms[i].weight > 0.0).collect();
    let treatments: Vec<usize> = live.iter().copied().filter(|&i| i != 0).collect();
    let k = treatments.len().max(1) as f64;

    let computed: Vec<Computed> = metrics.iter().map(|m| compute(&m.values)).collect();
    let analyses = metrics
        .iter()
        .zip(&computed)
        .map(|(m, c)| judge(m, c, &live, &treatments))
        .collect();

    let primary = computed.first();
    let arm_counts: Vec<ArmCounts> = (0..arms.len())
        .map(|i| {
            let t = primary.and_then(|c| c.totals.get(i));
            let exposures = t.map_or(arms[i].users, |t| t.exposures);
            let conversions = t.map_or(0, |t| t.conversions);
            let rate = if exposures > 0 {
                conversions as f64 / exposures as f64 * 100.0
            } else {
                0.0
            };
            ArmCounts {
                exposures,
                conversions,
                rate,
            }
        })
        .collect();

    let weights: Vec<f64> = arms.iter().map(|a| a.weight).collect();
    let users: Vec<u64> = arms.iter().map(|a| a.users).collect();
    let srm_p = if live.len() >= 2 {
        srm(&weights, &users).p.filter(|p| p.is_finite())
    } else {
        None
    };

    let required_per_arm = match primary {
        Some(c) if c.value_kind => match c.stats.first() {
            Some(&(Some(mean), Some(variance))) => {
                required_sample_per_arm_mean(mean, variance, MDE_REL, ALPHA / k, POWER)
            }
            _ => None,
        },
        _ => arm_counts.first().and_then(|c| {
            let rate = if c.exposures > 0 {
                c.conversions as f64 / c.exposures as f64
            } else {
                0.0
            };
            required_sample_per_arm(rate, MDE_REL, ALPHA / k, POWER)
        }),
    };

    Analysis {
        arms: arm_counts,
        metrics: analyses,
        srm_p,
        srm_tripped: srm_p.is_some_and(|p| p < SRM_P),
        required_per_arm,
    }
}
