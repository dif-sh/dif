use crate::chi2_sf;

/// The sample ratio test of arms with weight above 0.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Srm {
    /// Indices of the arms in the test.
    pub live: Vec<usize>,
    /// Expected users of each live arm.
    pub expected: Vec<f64>,
    pub chi2: Option<f64>,
    pub df: i64,
    /// NaN when fewer than two arms are live.
    pub p: Option<f64>,
}

pub fn srm(weights: &[f64], counts: &[u64]) -> Srm {
    let live: Vec<usize> = (0..weights.len()).filter(|&i| weights[i] > 0.0).collect();
    let total: u64 = live.iter().map(|&i| counts[i]).sum();
    let mut wsum = 0.0;
    for &i in &live {
        wsum += weights[i];
    }
    let expected: Vec<f64> = live
        .iter()
        .map(|&i| total as f64 * weights[i] / wsum)
        .collect();
    let chi2 = (total > 0).then(|| {
        let mut s = 0.0;
        for (&i, x) in live.iter().zip(&expected) {
            let d = counts[i] as f64 - x;
            s += d * d / x;
        }
        s
    });
    let df = live.len() as i64 - 1;
    Srm {
        p: chi2.map(|c| chi2_sf(c, df)),
        live,
        expected,
        chi2,
        df,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weight_0_arm_is_left_out() {
        let three = srm(&[0.5, 0.5, 0.0], &[50, 40, 7]);
        let two = srm(&[0.5, 0.5], &[50, 40]);
        // 5^2 / 45 twice, on one degree of freedom.
        let chi2 = three.chi2.unwrap();
        assert!((chi2 - 50.0 / 45.0).abs() <= 1e-12, "{chi2}");
        assert_eq!(three.df, 1);
        assert_eq!(three, two);
        assert!(three.p.unwrap() > 0.0);
    }
}
