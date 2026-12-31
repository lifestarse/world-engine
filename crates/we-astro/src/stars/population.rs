//! The masses stars are born with (p1 3.4): the Kroupa IMF.

use super::consts::M_MAX;
use we_core::math;

/// Lower IMF mass (brown dwarfs from 0.01 Msun).
pub const M_BD: f64 = 0.01;

/// Kroupa (2001) IMF normalised to 1 Msun formed, brown dwarfs from 0.01 Msun.
pub struct Imf;

/// Segments (lo, hi, alpha, k): xi(m) = k m^-alpha, continuous at 0.08 and 0.5.
pub const IMF_SEGMENTS: [(f64, f64, f64, f64); 3] = [
    (M_BD, 0.08, 0.3, 1.0 / 0.08),
    (0.08, 0.5, 1.3, 1.0),
    (0.5, M_MAX, 2.3, 0.5),
];

fn moment(seg: (f64, f64, f64, f64), p: f64, a: f64, b: f64) -> f64 {
    let (_, _, alpha, k) = seg;
    let e = p + 1.0 - alpha;
    if e.abs() < 1e-12 {
        k * math::ln(b / a)
    } else {
        k * (math::powf(b, e) - math::powf(a, e)) / e
    }
}

impl Imf {
    /// Sum of the mass moments: 2.414248.
    pub fn mass_norm() -> f64 {
        IMF_SEGMENTS.iter().map(|&s| moment(s, 1.0, s.0, s.1)).sum()
    }
    /// Objects per solar mass formed over the whole IMF: 2.605701.
    pub fn objects_per_msun() -> f64 {
        Imf::number(M_BD, M_MAX)
    }
    fn integral(p: f64, a: f64, b: f64) -> f64 {
        let mut out = 0.0;
        for s in IMF_SEGMENTS {
            let lo = a.max(s.0);
            let hi = b.min(s.1);
            if hi > lo {
                out += moment(s, p, lo, hi);
            }
        }
        out / Imf::mass_norm()
    }
    /// Objects per solar mass formed with initial mass in [a, b].
    pub fn number(a: f64, b: f64) -> f64 {
        Imf::integral(0.0, a, b)
    }
    /// Solar masses per solar mass formed in [a, b].
    pub fn mass(a: f64, b: f64) -> f64 {
        Imf::integral(1.0, a, b)
    }
    /// Inverse-CDF mass for u in [0, 1), restricted to masses above lo.
    pub fn sample(u: f64, lo: f64) -> f64 {
        let norm = Imf::mass_norm();
        let base = Imf::number(M_BD, lo);
        let target = (base + u * (Imf::objects_per_msun() - base)) * norm;
        let mut run = 0.0;
        for (i, s) in IMF_SEGMENTS.iter().enumerate() {
            let part = moment(*s, 0.0, s.0, s.1);
            if target <= run + part || i == IMF_SEGMENTS.len() - 1 {
                let (_, _, alpha, k) = *s;
                let e = 1.0 - alpha;
                let val = math::powf(s.0, e) + (target - run) * e / k;
                return math::powf(val.max(1e-30), 1.0 / e).clamp(s.0, s.1);
            }
            run += part;
        }
        M_MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imf_integrals() {
        assert!((Imf::mass_norm() - 2.414248).abs() < 1e-5);
        assert!((Imf::objects_per_msun() - 2.605701).abs() < 1e-5);
        assert!((Imf::number(0.08, 150.0) - 1.637775).abs() < 1e-5);
        assert!((Imf::number(8.0, 150.0) - 0.0104353).abs() < 1e-6);
        let n = Imf::number(8.0, 150.0);
        assert!(n > 0.008 && n < 0.014);
        let mut big = 0usize;
        for i in 0..20000 {
            let u = (i as f64 + 0.5) / 20000.0;
            let m = Imf::sample(u, 0.08);
            assert!((0.08..=150.0).contains(&m));
            if m >= 8.0 {
                big += 1;
            }
        }
        let want = Imf::number(8.0, 150.0) / Imf::number(0.08, 150.0) * 20000.0;
        assert!((big as f64 - want).abs() < 0.45 * want, "{big} vs {want}");
    }
}
