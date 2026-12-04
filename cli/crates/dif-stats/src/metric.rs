use crate::{erfc, Moments, Z95};

/// One arm's estimate and the variance of that estimate.
/// Each is None when the arm has too few users.
#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub value: Option<f64>,
    pub variance: Option<f64>,
}

/// The relative difference (t - c) / c and its delta-method SE.
/// SE = sqrt(Var(t) + (t / c)^2 Var(c)) / |c|.
pub fn relative(t: Estimate, c: Estimate) -> (Option<f64>, Option<f64>) {
    let (Some(tv), Some(cv)) = (t.value, c.value) else {
        return (None, None);
    };
    if cv == 0.0 {
        return (None, None);
    }
    let rel = (tv - cv) / cv;
    let se = match (t.variance, c.variance) {
        (Some(vt), Some(vc)) => {
            let q = tv / cv;
            Some(q.mul_add(q * vc, vt).max(0.0).sqrt() / cv.abs())
        }
        _ => None,
    };
    (Some(rel), se)
}

/// A treatment against control. Overflow can give non-finite values.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Comparison {
    /// Index of the treatment arm.
    pub variant: usize,
    pub diff: Option<f64>,
    pub se: Option<f64>,
    pub ci95: Option<(f64, f64)>,
    /// Two-sided p of the normal test.
    pub p: Option<f64>,
    pub rel_diff: Option<f64>,
    pub rel_se: Option<f64>,
}

pub fn compare(variant: usize, t: Estimate, c: Estimate) -> Comparison {
    let diff = match (t.value, c.value) {
        (Some(t), Some(c)) => Some(t - c),
        _ => None,
    };
    let se = match (t.variance, c.variance) {
        (Some(t), Some(c)) => Some((t + c).max(0.0).sqrt()),
        _ => None,
    };
    let (ci95, p) = match (diff, se) {
        (Some(d), Some(s)) if s != 0.0 => (
            Some((d - Z95 * s, d + Z95 * s)),
            Some(erfc((d / s).abs() / core::f64::consts::SQRT_2)),
        ),
        _ => (None, None),
    };
    let (rel_diff, rel_se) = relative(t, c);
    Comparison {
        variant,
        diff,
        se,
        ci95,
        p,
        rel_diff,
        rel_se,
    }
}

fn comparisons(control: usize, estimates: &[Estimate]) -> Vec<Comparison> {
    (0..estimates.len())
        .filter(|&i| i != control)
        .map(|i| compare(i, estimates[i], estimates[control]))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MeanArm {
    pub users: u64,
    pub mean: Option<f64>,
    /// Per user.
    pub variance: Option<f64>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MeanOut {
    pub arms: Vec<MeanArm>,
    /// One for each arm but control, in arm order.
    pub comparisons: Vec<Comparison>,
    pub theta: f64,
}

/// CUPED's theta and covariate mean, pooled over every arm.
/// Theta is 0 when every covariate value is equal.
pub fn cuped_pool(accs: &[Moments]) -> (f64, f64) {
    let mut pool = Moments::default();
    for a in accs {
        pool.merge(a);
    }
    if pool.n == 0 {
        return (0.0, 0.0);
    }
    let theta = if pool.ymin != pool.ymax {
        pool.cxy / pool.m2y
    } else {
        0.0
    };
    (theta, pool.my)
}

/// Whether an arm's CUPED variance from moments cancels too far.
/// Then take the moments of the adjusted values (`mean_metric`).
pub fn cuped_cancels(accs: &[Moments], theta: f64) -> bool {
    theta != 0.0
        && accs.iter().any(|a| {
            let t = theta;
            let var = a.m2x - 2.0 * t * a.cxy + t * t * a.m2y;
            let scale = a.m2x + 2.0 * (t * a.cxy).abs() + t * t * a.m2y;
            a.n >= 2 && var < 1e-5 * scale
        })
}

/// Mean metrics, with CUPED on a pooled theta when `cuped`.
/// `adjusted` holds the moments of each arm's adjusted values.
pub fn mean_metric(
    control: usize,
    accs: &[Moments],
    cuped: bool,
    adjusted: Option<&[Moments]>,
) -> MeanOut {
    let (theta, ybar) = if cuped { cuped_pool(accs) } else { (0.0, 0.0) };
    let mut arms = Vec::with_capacity(accs.len());
    for (i, a) in accs.iter().enumerate() {
        if a.n == 0 {
            arms.push(MeanArm {
                users: 0,
                mean: None,
                variance: None,
            });
            continue;
        }
        let nf = a.nf();
        let mut mean = a.mx;
        let mut var = (a.n >= 2).then(|| a.m2x / (nf - 1.0));
        if cuped && theta != 0.0 {
            mean -= theta * (a.my - ybar);
            var = (a.n >= 2).then(|| match adjusted {
                Some(adj) => adj[i].m2x / (nf - 1.0),
                None => (a.m2x - 2.0 * theta * a.cxy + theta * theta * a.m2y) / (nf - 1.0),
            });
        }
        arms.push(MeanArm {
            users: a.n,
            mean: Some(mean),
            variance: var.map(|v| v.max(0.0)),
        });
    }
    let estimates: Vec<Estimate> = arms
        .iter()
        .map(|a| Estimate {
            value: a.mean,
            variance: a.variance.map(|v| v / a.users as f64),
        })
        .collect();
    MeanOut {
        comparisons: comparisons(control, &estimates),
        arms,
        theta,
    }
}

/// The three terms of the delta-method variance, each times n (n - 1).
fn ratio_terms(a: &Moments) -> [f64; 3] {
    let (ma, mb) = (a.mx, a.my);
    [
        a.m2x / mb.powi(2),
        -2.0 * ma * a.cxy / mb.powi(3),
        ma.powi(2) * a.m2y / mb.powi(4),
    ]
}

/// Whether an arm's delta-method variance from moments cancels too far.
/// Then take the moments of the residuals (`ratio_metric`, `Line`).
pub fn ratio_cancels(accs: &[Moments]) -> bool {
    accs.iter().any(|a| {
        if a.n < 2 || a.my == 0.0 {
            return false;
        }
        let terms = ratio_terms(a);
        let var = terms[0] + terms[1] + terms[2];
        let scale = terms[0].abs() + terms[1].abs() + terms[2].abs();
        let ratio = a.mx / a.my;
        var != 0.0 && (var < 1e-5 * scale || var < 1e-20 * (a.nf() - 1.0) * ratio * ratio)
    })
}

/// Each arm's ratio; 0 where it has none.
pub fn ratios(accs: &[Moments]) -> Vec<f64> {
    accs.iter()
        .map(|a| {
            if a.n > 0 && a.my != 0.0 {
                a.mx / a.my
            } else {
                0.0
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RatioArm {
    pub users: u64,
    pub numerator_mean: Option<f64>,
    pub denominator_mean: Option<f64>,
    pub ratio: Option<f64>,
    /// Variance of the ratio, not per user.
    pub estimate_variance: Option<f64>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RatioOut {
    pub arms: Vec<RatioArm>,
    /// One for each arm but control, in arm order.
    pub comparisons: Vec<Comparison>,
}

/// Ratio metrics with the delta method. `residual` holds the moments
/// of each arm's `numerator - ratio * denominator`.
pub fn ratio_metric(control: usize, accs: &[Moments], residual: Option<&[Moments]>) -> RatioOut {
    let mut arms = Vec::with_capacity(accs.len());
    for (i, a) in accs.iter().enumerate() {
        let n = a.n;
        let nf = a.nf();
        let ma = (n > 0).then_some(a.mx);
        let mb = (n > 0).then_some(a.my);
        let ratio = match (ma, mb) {
            (Some(x), Some(y)) if y != 0.0 => Some(x / y),
            _ => None,
        };
        let ev = match (ma, mb, residual) {
            (Some(_), Some(mb), Some(z)) if n >= 2 && mb != 0.0 => {
                Some(z[i].m2x / (nf - 1.0) / mb.powi(2) / nf)
            }
            (Some(ma), Some(mb), None) if n >= 2 && mb != 0.0 => {
                let va = a.m2x / (nf - 1.0);
                let vb = a.m2y / (nf - 1.0);
                let cov = a.cxy / (nf - 1.0);
                Some(
                    (va / mb.powi(2) - 2.0 * ma * cov / mb.powi(3) + ma.powi(2) * vb / mb.powi(4))
                        / nf,
                )
            }
            _ => None,
        };
        arms.push(RatioArm {
            users: n,
            numerator_mean: ma,
            denominator_mean: mb,
            ratio,
            estimate_variance: ev,
        });
    }
    let estimates: Vec<Estimate> = arms
        .iter()
        .map(|a| Estimate {
            value: a.ratio,
            variance: a.estimate_variance,
        })
        .collect();
    RatioOut {
        comparisons: comparisons(control, &estimates),
        arms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Line;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-12 * b.abs()
    }

    #[test]
    fn cuped_cancellation_takes_adjusted_moments() {
        // The pooled line passes through all five users.
        // Every adjusted value is 34.45, so the variance is 0.
        let (xa, ya) = ([0.0, 0.0], [0.0, 0.0]);
        let (xb, yb) = ([0.0, 0.0, 172.25], [0.0, 0.0, 133.75]);
        let accs = [
            Moments::from_values(&xa, Some(&ya)),
            Moments::from_values(&xb, Some(&yb)),
        ];
        let (theta, ybar) = cuped_pool(&accs);
        assert!(
            close(theta, 172.25 / 133.75) && ybar == 26.75,
            "{theta} {ybar}"
        );
        assert!(cuped_cancels(&accs, theta));
        let adjust = |x: &[f64], y: &[f64]| -> Vec<f64> {
            x.iter()
                .zip(y)
                .map(|(x, y)| x - theta * (y - ybar))
                .collect()
        };
        let adjusted = [
            Moments::from_values(&adjust(&xa, &ya), None),
            Moments::from_values(&adjust(&xb, &yb), None),
        ];
        let m = mean_metric(0, &accs, true, Some(&adjusted));
        for v in &m.arms {
            assert!(v.variance.unwrap() < 1e-20, "{v:?}");
        }
        // Ordinary data keeps the variance from moments.
        let x: Vec<f64> = (0..50).map(|i| ((i * 37) % 11) as f64).collect();
        let y: Vec<f64> = (0..50).map(|i| ((i * 13) % 7) as f64).collect();
        let accs = [
            Moments::from_values(&x[..25], Some(&y[..25])),
            Moments::from_values(&x[25..], Some(&y[25..])),
        ];
        let (theta, _) = cuped_pool(&accs);
        assert!(theta != 0.0 && !cuped_cancels(&accs, theta));
    }

    #[test]
    fn ratio_cancellation_takes_residual_moments() {
        // Arm b: one user has all the revenue and sessions.
        // Each user is on the ratio's line: variance 0.
        let xa: Vec<f64> = (0..40).map(|i| ((i * 37) % 11) as f64 * 3.25).collect();
        let ya: Vec<f64> = (0..40).map(|i| 1.0 + ((i * 13) % 7) as f64).collect();
        let (xb, yb) = ([0.0, 3917.75, 0.0], [0.0, 7.0, 0.0]);
        // Moments as buckets of `cut` users give them.
        let moments = |x: &[f64], y: &[f64], cut: usize| {
            let mut a = Moments::default();
            for (x, y) in x.chunks(cut).zip(y.chunks(cut)) {
                a.merge(&Moments::from_values(x, Some(y)));
            }
            a
        };
        let line = |x: &[f64], y: &[f64]| {
            let mut l = Line::default();
            x.iter().zip(y).for_each(|(&a, &b)| l.add(a, b));
            l
        };
        let estimate = |v: &RatioArm| v.estimate_variance.unwrap();
        let mut from_moments = Vec::new();
        for cut in [1, 2, 3] {
            let accs = [moments(&xa, &ya, cut * 7), moments(&xb, &yb, cut)];
            from_moments.push(estimate(&ratio_metric(0, &accs, None).arms[1]));
            assert!(ratio_cancels(&accs), "cut {cut}");
            let r = ratios(&accs);
            let mut residual = Vec::new();
            for (k, (x, y)) in [(&xa[..], &ya[..]), (&xb[..], &yb[..])]
                .into_iter()
                .enumerate()
            {
                let z: Vec<f64> = x
                    .iter()
                    .zip(y)
                    .map(|(&a, &b)| (-r[k]).mul_add(b, a))
                    .collect();
                let mut acc = Moments::from_values(&z, None);
                if line(x, y).holds() {
                    acc.m2x = 0.0;
                }
                residual.push(acc);
            }
            assert!(!line(&xa, &ya).holds() && line(&xb, &yb).holds());
            let out = ratio_metric(0, &accs, Some(&residual));
            // Exactly 0, in any order of the users.
            assert_eq!(estimate(&out.arms[1]), 0.0, "cut {cut}");
            let plain = ratio_metric(0, &accs, None);
            let (got, want) = (estimate(&out.arms[0]), estimate(&plain.arms[0]));
            assert!(
                (got - want).abs() <= 1e-11 * want,
                "cut {cut}: {got} {want}"
            );
            assert!(estimate(&out.arms[0]) > 1e-3);
            assert!(out.comparisons[0].se.unwrap() > 0.0);
        }
        // The moments alone give rounding noise.
        assert!(
            from_moments.iter().any(|&e| e != 0.0),
            "the case no longer cancels: {from_moments:?}"
        );
        assert!(from_moments.iter().all(|e| e.abs() < 1e-9));
        // Ordinary data keeps the variance from moments.
        let accs = [moments(&xa, &ya, 7), moments(&xa[3..], &ya[3..], 5)];
        assert!(!ratio_cancels(&accs));
        // Equal users whose values do not add up exactly.
        let (x, y) = ([0.1; 3], [0.3; 3]);
        let same = [moments(&x, &y, 3), moments(&xa, &ya, 7)];
        assert!(same[0].m2x != 0.0 || same[0].m2y != 0.0);
        assert!(ratio_cancels(&same) && line(&x, &y).holds());
    }

    /// `n` users: `ones` have 1, the others 0.
    fn conversions(n: usize, ones: usize) -> Moments {
        let x: Vec<f64> = (0..n).map(|i| (i < ones) as u8 as f64).collect();
        Moments::from_values(&x, None)
    }

    #[test]
    fn relative_se_matches_a_hand_worked_delta_method_example() {
        // Control 1, 1, 0, 0: mean 1/2, variance of the mean 1/12.
        // Treatment 1, 1, 1, 0, 0: mean 3/5, variance of the mean 0.06.
        let accs = [conversions(4, 2), conversions(5, 3)];
        let c = mean_metric(0, &accs, false, None).comparisons[0];
        let (rel, se) = (c.rel_diff.unwrap(), c.rel_se.unwrap());
        assert!(close(rel, 0.2), "{rel}");
        // sqrt(0.06 + (0.6 / 0.5)^2 / 12) / 0.5 = 0.6 sqrt(2).
        assert!(close(se, 0.6 * core::f64::consts::SQRT_2), "{se}");
        assert!(close(c.se.unwrap(), (0.06f64 + 1.0 / 12.0).sqrt()));

        // Ratios 2 and 2.5 with variances 0.04 and 0.09.
        let est = |value, variance| Estimate {
            value: Some(value),
            variance: Some(variance),
        };
        let (rel, se) = relative(est(2.5, 0.09), est(2.0, 0.04));
        assert!(close(rel.unwrap(), 0.25) && close(se.unwrap(), 0.1525f64.sqrt() / 2.0));
        // No baseline: nothing. No variance: the difference only.
        assert_eq!(relative(est(0.5, 0.1), est(0.0, 0.0)), (None, None));
        let none = Estimate {
            value: Some(2.0),
            variance: None,
        };
        assert_eq!(relative(est(2.5, 0.09), none), (Some(0.25), None));
    }

    #[test]
    fn an_arm_with_no_conversions() {
        let c =
            mean_metric(0, &[conversions(50, 5), conversions(60, 0)], false, None).comparisons[0];
        assert_eq!((c.rel_diff, c.rel_se), (Some(-1.0), Some(0.0)));
        let c =
            mean_metric(0, &[conversions(50, 0), conversions(60, 6)], false, None).comparisons[0];
        assert_eq!((c.rel_diff, c.rel_se), (None, None));
    }
}
