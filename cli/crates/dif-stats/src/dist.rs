pub const Z95: f64 = 1.959963984540054;

pub fn erfc(x: f64) -> f64 {
    libm::erfc(x)
}

/// Chi-square survival function for integer `df`, in closed form.
pub fn chi2_sf(x: f64, df: i64) -> f64 {
    if df <= 0 {
        return f64::NAN;
    }
    if x <= 0.0 {
        return 1.0;
    }
    let h = x / 2.0;
    if df % 2 == 0 {
        // Q(m, h) = e^-h * sum_{i<m} h^i / i!
        let m = df / 2;
        let (mut term, mut total) = (1.0f64, 1.0f64);
        for i in 1..m {
            term *= h / i as f64;
            total += term;
        }
        total * (-h).exp()
    } else {
        // Q(1/2, h) = erfc(sqrt h).
        // Q(a + 1, h) = Q(a, h) + h^a e^-h / Gamma(a + 1).
        let mut q = erfc(h.sqrt());
        let mut a = 0.5f64;
        let mut term = h.sqrt() * (-h).exp() / (core::f64::consts::PI.sqrt() / 2.0);
        for _ in 0..(df - 1) / 2 {
            q += term;
            a += 1.0;
            term *= h / a;
        }
        q
    }
}

/// Inverse standard normal CDF. Acklam's algorithm, about 1e-9 accurate.
pub fn normal_inverse_cdf(p: f64) -> f64 {
    if p <= 0.0 || p >= 1.0 {
        return f64::NAN;
    }
    const A: [f64; 6] = [
        -3.969683028665376e1,
        2.209460984245205e2,
        -2.759285104469687e2,
        1.38357751867269e2,
        -3.066479806614716e1,
        2.506628277459239,
    ];
    const B: [f64; 5] = [
        -5.447609879822406e1,
        1.615858368580409e2,
        -1.556989798598866e2,
        6.680131188771972e1,
        -1.328068155288572e1,
    ];
    const C: [f64; 6] = [
        -7.784894002430293e-3,
        -3.223964580411365e-1,
        -2.400758277161838,
        -2.549732539343734,
        4.374664141464968,
        2.938163982698783,
    ];
    const D: [f64; 4] = [
        7.784695709041462e-3,
        3.224671290700398e-1,
        2.445134137142996,
        3.754408661907416,
    ];
    const P_LOW: f64 = 0.02425;
    let tail = |q: f64| {
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    if p < P_LOW {
        return tail((-2.0 * p.ln()).sqrt());
    }
    if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        return (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0);
    }
    -tail((-2.0 * (1.0 - p).ln()).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-12 * b.abs()
    }

    #[test]
    fn chi2_matches_scipy() {
        let cases = [
            (0.1848, 1, 0.6672802393037935),
            (3.0, 2, 0.22313016014842982),
            (2.0, 3, 0.5724067044708798),
            (5.0, 4, 0.2872974951836458),
            (7.5, 5, 0.18602983360286693),
            (40.0, 1, 2.5396285894708634e-10),
            (0.001, 1, 0.9747728793699604),
            (12.0, 2, 0.002478752176666357),
        ];
        for (x, df, want) in cases {
            let got = chi2_sf(x, df);
            assert!(close(got, want), "chi2_sf({x}, {df}) = {got}, scipy {want}");
        }
    }

    #[test]
    fn erfc_matches_python() {
        assert_eq!(erfc(0.5), 0.4795001221869535);
        assert!(close(erfc(3.3), 3.0577097964381654e-06));
        assert!(close(erfc(7.1), 1.0073402520858438e-23));
    }
}
