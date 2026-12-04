use crate::normal_inverse_cdf;

fn users(n: f64) -> Option<u64> {
    n.is_finite().then(|| n.ceil() as u64)
}

/// Users per arm to detect a rate's relative lift.
pub fn required_sample_per_arm(p0: f64, mde_rel: f64, alpha: f64, power: f64) -> Option<u64> {
    let (p1, p2) = (p0, p0 * (1.0 + mde_rel));
    if p1.is_nan() || p1 <= 0.0 || p2 >= 1.0 || p1 == p2 {
        return None;
    }
    let p_bar = (p1 + p2) / 2.0;
    let z_a = normal_inverse_cdf(1.0 - alpha / 2.0);
    let z_b = normal_inverse_cdf(power);
    let n = (z_a * (2.0 * p_bar * (1.0 - p_bar)).sqrt()
        + z_b * (p1 * (1.0 - p1) + p2 * (1.0 - p2)).sqrt())
    .powi(2)
        / (p2 - p1).powi(2);
    users(n)
}

/// Users per arm to detect a mean's relative change.
/// Both arms take the control's per-user variance.
pub fn required_sample_per_arm_mean(
    mean: f64,
    variance: f64,
    mde_rel: f64,
    alpha: f64,
    power: f64,
) -> Option<u64> {
    let delta = mde_rel * mean.abs();
    if delta.is_nan() || delta <= 0.0 || variance.is_nan() || variance <= 0.0 {
        return None;
    }
    let z_a = normal_inverse_cdf(1.0 - alpha / 2.0);
    let z_b = normal_inverse_cdf(power);
    users(2.0 * (z_a + z_b).powi(2) * variance / delta.powi(2))
}
