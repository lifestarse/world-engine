//! [NEW] (p3 8 performance): Brent's method for one-dimensional minimisation, used instead of plain
//! golden-section search by the tide extrema search and the eclipse refinement.
//!
//! Brent's method mixes successive parabolic interpolation with golden-section steps: on smooth
//! functions near an extremum (tide heights are sums of cosines) it converges superlinearly, and it
//! falls back to golden-section steps where the parabola is not trusted, so it never does worse than
//! golden section by more than a constant factor. Pure arithmetic, no randomness, so results are
//! deterministic for a given function and bracket.

/// Golden-section ratio (3 - sqrt 5) / 2, the fraction of the larger segment a golden step takes.
const CGOLD: f64 = 0.381_966_011_250_105_1;

/// Result of a Brent minimisation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrentResult {
    /// Abscissa of the minimum.
    pub x: f64,
    /// Function value at `x`.
    pub fx: f64,
    /// Number of function evaluations used.
    pub evals: u32,
}

/// Minimise `f` on the bracket [lo, hi] (order of the ends does not matter).
///
/// Stops when the bracket is narrower than about `2 * (abs_tol + rel * |x|)` with `rel = 1e-12`
/// [unverified tolerance choice], or after `max_iter` iterations. A NaN value of `f` is treated as
/// +infinity, so the search moves away from it.
pub fn brent_min(mut f: impl FnMut(f64) -> f64, lo: f64, hi: f64, abs_tol: f64, max_iter: u32) -> BrentResult {
    let mut eval = |x: f64| {
        let v = f(x);
        if v.is_nan() {
            f64::INFINITY
        } else {
            v
        }
    };
    let (mut a, mut b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let abs_tol = abs_tol.abs().max(f64::MIN_POSITIVE);
    const REL: f64 = 1e-12;
    // x: best so far; w: second best; v: previous value of w.
    let mut x = a + CGOLD * (b - a);
    let mut w = x;
    let mut v = x;
    let mut fx = eval(x);
    let mut fw = fx;
    let mut fv = fx;
    let mut evals = 1u32;
    // d: last step; e: the step before it.
    let mut d = 0.0f64;
    let mut e = 0.0f64;
    for _ in 0..max_iter {
        let xm = 0.5 * (a + b);
        let tol1 = REL * x.abs() + abs_tol;
        let tol2 = 2.0 * tol1;
        if (x - xm).abs() <= tol2 - 0.5 * (b - a) {
            break;
        }
        let mut golden = true;
        if e.abs() > tol1 {
            // Fit a parabola through x, w, v.
            let r = (x - w) * (fx - fv);
            let mut q = (x - v) * (fx - fw);
            let mut p = (x - v) * q - (x - w) * r;
            q = 2.0 * (q - r);
            if q > 0.0 {
                p = -p;
            }
            q = q.abs();
            let etemp = e;
            // Accept the parabolic step only if it falls inside the bracket and moves less than
            // half the step before last.
            if p.abs() < (0.5 * q * etemp).abs() && p > q * (a - x) && p < q * (b - x) {
                e = d;
                d = p / q;
                let u = x + d;
                if u - a < tol2 || b - u < tol2 {
                    d = if xm >= x { tol1 } else { -tol1 };
                }
                golden = false;
            }
        }
        if golden {
            e = if x >= xm { a - x } else { b - x };
            d = CGOLD * e;
        }
        let u = if d.abs() >= tol1 { x + d } else { x + if d >= 0.0 { tol1 } else { -tol1 } };
        let fu = eval(u);
        evals += 1;
        if fu <= fx {
            if u >= x {
                a = x;
            } else {
                b = x;
            }
            v = w;
            fv = fw;
            w = x;
            fw = fx;
            x = u;
            fx = fu;
        } else {
            if u < x {
                a = u;
            } else {
                b = u;
            }
            if fu <= fw || w == x {
                v = w;
                fv = fw;
                w = u;
                fw = fu;
            } else if fu <= fv || v == x || v == w {
                v = u;
                fv = fu;
            }
        }
    }
    BrentResult { x, fx, evals }
}

/// Maximise `f` on [lo, hi]; same rules as [`brent_min`], `fx` is the maximum value.
pub fn brent_max(mut f: impl FnMut(f64) -> f64, lo: f64, hi: f64, abs_tol: f64, max_iter: u32) -> BrentResult {
    let r = brent_min(|x| -f(x), lo, hi, abs_tol, max_iter);
    BrentResult { fx: -r.fx, ..r }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::math;

    #[test]
    fn finds_parabola_minimum_quickly() {
        let r = brent_min(|x| (x - 1.234) * (x - 1.234) + 5.0, -10.0, 10.0, 1e-9, 100);
        assert!((r.x - 1.234).abs() < 1e-6, "{r:?}");
        assert!((r.fx - 5.0).abs() < 1e-12);
        // Golden section needs about ln(20 / 2e-9) / ln(phi) = 48 evaluations for this bracket.
        assert!(r.evals < 40, "{r:?}");
    }

    #[test]
    fn matches_golden_section_on_a_cosine() {
        let f = |x: f64| -math::cos(x - 0.7) - 0.3 * math::cos(2.0 * x + 0.1);
        let g = math::golden_min(f, -1.0, 2.0, 80);
        let b = brent_min(f, -1.0, 2.0, 1e-10, 100);
        assert!((g.0 - b.x).abs() < 1e-6, "golden {g:?} brent {b:?}");
        assert!(b.evals < 40);
    }

    #[test]
    fn max_reverses_sign_and_order_of_ends_is_free() {
        let f = |x: f64| math::sin(x);
        let r = brent_max(f, 3.0, 0.0, 1e-10, 100);
        assert!((r.x - math::PI / 2.0).abs() < 1e-6);
        assert!((r.fx - 1.0).abs() < 1e-12);
    }

    #[test]
    fn handles_kinks_nans_and_monotone_functions() {
        let r = brent_min(|x: f64| (x - 0.3).abs(), -1.0, 1.0, 1e-9, 200);
        assert!((r.x - 0.3).abs() < 1e-6);
        let r = brent_min(|x: f64| if x < 0.0 { f64::NAN } else { (x - 0.5) * (x - 0.5) }, -1.0, 1.0, 1e-9, 200);
        assert!((r.x - 0.5).abs() < 1e-6);
        // Monotone: ends up at the lower-valued end of the bracket.
        let r = brent_min(|x| x, 2.0, 5.0, 1e-9, 200);
        assert!((r.x - 2.0).abs() < 1e-6);
    }

    #[test]
    fn deterministic() {
        let f = |x: f64| math::cos(3.0 * x) + 0.1 * x;
        assert_eq!(brent_min(f, 0.0, 2.0, 1e-8, 100), brent_min(f, 0.0, 2.0, 1e-8, 100));
    }
}
