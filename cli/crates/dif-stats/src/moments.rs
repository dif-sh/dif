/// One arm's count, means and centred sums of squares.
/// y is the CUPED covariate, or a ratio's denominator.
#[derive(Clone, Copy, Debug)]
pub struct Moments {
    pub n: u64,
    pub mx: f64,
    pub my: f64,
    pub m2x: f64,
    pub m2y: f64,
    pub cxy: f64,
    pub ymin: f64,
    pub ymax: f64,
}

impl Default for Moments {
    fn default() -> Self {
        Moments {
            n: 0,
            mx: 0.0,
            my: 0.0,
            m2x: 0.0,
            m2y: 0.0,
            cxy: 0.0,
            ymin: f64::INFINITY,
            ymax: f64::NEG_INFINITY,
        }
    }
}

impl Moments {
    /// From `n` users' sum and sum of squares.
    pub fn from_sums(n: u64, sum: f64, sum_sq: f64) -> Moments {
        if n == 0 {
            return Moments::default();
        }
        let nf = n as f64;
        Moments {
            n,
            mx: sum / nf,
            m2x: (sum_sq - sum * sum / nf).max(0.0),
            ..Moments::default()
        }
    }

    /// From `n` users' sums of x, y, x^2, y^2, x y.
    pub fn from_paired_sums(n: u64, x: f64, y: f64, xx: f64, yy: f64, xy: f64) -> Moments {
        if n == 0 {
            return Moments::default();
        }
        let nf = n as f64;
        let m2y = (yy - y * y / nf).max(0.0);
        // Sums do not give the range of y.
        let (ymin, ymax) = if m2y == 0.0 {
            (y / nf, y / nf)
        } else {
            (f64::NEG_INFINITY, f64::INFINITY)
        };
        Moments {
            n,
            mx: x / nf,
            my: y / nf,
            m2x: (xx - x * x / nf).max(0.0),
            m2y,
            cxy: xy - x * y / nf,
            ymin,
            ymax,
        }
    }

    /// From each user's values. `y` is optional.
    pub fn from_values(x: &[f64], y: Option<&[f64]>) -> Moments {
        let n = x.len();
        let mut a = Moments::default();
        if n == 0 {
            return a;
        }
        let nf = n as f64;
        a.n = n as u64;
        let mut sx = 0.0;
        for &v in x {
            sx += v;
        }
        a.mx = sx / nf;
        match y {
            None => {
                let mut m2 = 0.0;
                for &v in x {
                    let d = v - a.mx;
                    m2 += d * d;
                }
                a.m2x = m2;
            }
            Some(y) => {
                debug_assert_eq!(y.len(), n);
                let mut sy = 0.0;
                for &v in y {
                    sy += v;
                    a.ymin = a.ymin.min(v);
                    a.ymax = a.ymax.max(v);
                }
                a.my = sy / nf;
                let (mut m2x, mut m2y, mut cxy) = (0.0, 0.0, 0.0);
                for (&u, &v) in x.iter().zip(y) {
                    let (dx, dy) = (u - a.mx, v - a.my);
                    m2x += dx * dx;
                    m2y += dy * dy;
                    cxy += dx * dy;
                }
                a.m2x = m2x;
                a.m2y = m2y;
                a.cxy = cxy;
            }
        }
        a
    }

    /// Chan's parallel update: the moments of two disjoint sets.
    pub fn merge(&mut self, o: &Moments) {
        if o.n == 0 {
            return;
        }
        if self.n == 0 {
            *self = *o;
            return;
        }
        let (na, nb) = (self.n as f64, o.n as f64);
        let n = na + nb;
        let (dx, dy) = (o.mx - self.mx, o.my - self.my);
        let w = na * nb / n;
        self.mx += dx * (nb / n);
        self.my += dy * (nb / n);
        self.m2x += o.m2x + dx * dx * w;
        self.m2y += o.m2y + dy * dy * w;
        self.cxy += o.cxy + dx * dy * w;
        self.n += o.n;
        self.ymin = self.ymin.min(o.ymin);
        self.ymax = self.ymax.max(o.ymax);
    }

    pub(crate) fn nf(&self) -> f64 {
        self.n as f64
    }
}

/// `a * b`: the rounded product and its error.
/// None when the error may not be a float.
fn two_product(a: f64, b: f64) -> Option<(f64, f64)> {
    let p = a * b;
    if a == 0.0 || b == 0.0 {
        return Some((0.0, 0.0));
    }
    (p.is_finite() && p.abs() >= 1e-250).then(|| (p, a.mul_add(b, -p)))
}

/// Whether all (numerator, denominator) points share a line through 0.
/// They are exactly when the delta-method variance is exactly 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Line {
    /// No point but the origin so far.
    #[default]
    Any,
    /// Every point is on the line through this one.
    Through(f64, f64),
    /// Two points are on different lines.
    Off,
}

impl Line {
    fn of(a: f64, b: f64) -> Line {
        if a == 0.0 && b == 0.0 {
            Line::Any
        } else {
            Line::Through(a, b)
        }
    }

    /// Adds one user's point.
    #[inline]
    pub fn add(&mut self, a: f64, b: f64) {
        self.merge(&Line::of(a, b));
    }

    pub fn merge(&mut self, o: &Line) {
        *self = match (*self, *o) {
            (Line::Any, l) | (l, Line::Any) => l,
            // (a, b) and (c, d) are on one line when a d = c b.
            (Line::Through(a, b), Line::Through(c, d)) => {
                match (two_product(a, d), two_product(c, b)) {
                    (Some(x), Some(y)) if x == y => Line::Through(a, b),
                    _ => Line::Off,
                }
            }
            _ => Line::Off,
        };
    }

    /// Whether every point is on one line.
    pub fn holds(&self) -> bool {
        *self != Line::Off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_merge_matches_one_set() {
        let x: Vec<f64> = (0..1000)
            .map(|i| 10_000.0 + ((i * 7919) % 13) as f64 - 6.0)
            .collect();
        let y: Vec<f64> = (0..1000)
            .map(|i| 5_000.0 + ((i * 104_729) % 11) as f64)
            .collect();
        let whole = Moments::from_values(&x, Some(&y));
        let mut parts = Moments::default();
        for c in (0..1000).step_by(137) {
            let e = (c + 137).min(1000);
            parts.merge(&Moments::from_values(&x[c..e], Some(&y[c..e])));
        }
        for (a, b) in [
            (whole.mx, parts.mx),
            (whole.my, parts.my),
            (whole.m2x, parts.m2x),
            (whole.m2y, parts.m2y),
            (whole.cxy, parts.cxy),
        ] {
            assert!((a - b).abs() <= 1e-9 * a.abs().max(1.0), "{a} vs {b}");
        }
        assert_eq!(whole.n, parts.n);
        // Constant integer data keeps an exact zero variance.
        let c = Moments::from_values(&[3.0; 17], None);
        let mut m = c;
        m.merge(&Moments::from_values(&[3.0; 5], None));
        assert_eq!((c.m2x, m.m2x, m.mx), (0.0, 0.0, 3.0));
    }

    #[test]
    fn line_through_the_origin_is_exact() {
        let on = |points: &[(f64, f64)]| {
            // In order, in reverse, and as two halves: the same.
            let add = |ps: &mut dyn Iterator<Item = &(f64, f64)>| {
                let mut l = Line::default();
                ps.for_each(|&(a, b)| l.add(a, b));
                l
            };
            let all = add(&mut points.iter());
            let back = add(&mut points.iter().rev());
            let (left, right) = points.split_at(points.len() / 2);
            let mut halves = add(&mut left.iter());
            halves.merge(&add(&mut right.iter()));
            assert_eq!((all.holds(), all.holds()), (back.holds(), halves.holds()));
            all.holds()
        };
        assert!(on(&[]) && on(&[(0.0, 0.0)]) && on(&[(3.5, 2.0)]));
        assert!(on(&[(0.0, 0.0), (172.25, 133.75), (0.0, 0.0)]));
        assert!(on(&[(1.5, 3.0), (0.5, 1.0), (-4.5, -9.0), (0.0, 0.0)]));
        // On an axis.
        assert!(on(&[(0.0, 2.0), (0.0, 7.0)]) && on(&[(2.0, 0.0), (9.0, 0.0)]));
        assert!(!on(&[(0.0, 2.0), (2.0, 0.0)]));
        assert!(!on(&[(1.5, 3.0), (0.5, 1.0), (1.0, 1.0)]));
        // Off the line by less than the products' rounding.
        let sum = 0.1 + 0.1 + 0.1;
        assert!(sum != 0.3 && 0.1 * 3.0 == sum * 1.0);
        assert!(!on(&[(0.1, 1.0), (sum, 3.0)]));
        assert!(!on(&[(0.1, 1.0), (0.3, 3.0)]));
        assert!(on(&[(0.5, 1.0), (1.5, 3.0), (1e300, 2e300)]));
        // A product that is not exact settles nothing.
        assert!(!on(&[(1e200, 1e200), (1e200, 1e200)]));
        assert!(!on(&[(1e-200, 1e-200), (1e-200, 1e-200)]));
        assert!(!on(&[(f64::NAN, 1.0), (1.0, 1.0)]));
    }
}
