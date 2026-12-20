//! Ground hazards (s10 3.8): rain-triggered landslides and snow avalanches, plus the small
//! one-uniform helpers of the daily stepper.

use we_core::math::{exp, powf, tan, to_rad};

/// Rain durations of the intensity-duration threshold, h.
pub const ID_DURATIONS_H: [usize; 7] = [1, 3, 6, 12, 24, 48, 72];
/// Share of people buried by a slide who die (about 30 % survive after 35 min unrescued, Brugger et al.
/// 2001) [unverified].
pub const BURIAL_DEATH: f64 = 0.7;

/// Exceedance of the Caine (1980, Geogr. Ann. 62A) threshold I = 14.82 D^-0.39 mm/h over the hourly
/// history (newest last): max over durations of mean(last d) / threshold(d).
pub fn rain_exceedance(hourly: &[f64]) -> f64 {
    let mut best: f64 = 0.0;
    for d in ID_DURATIONS_H {
        if d > hourly.len() {
            break;
        }
        let tail = &hourly[hourly.len() - d..];
        let mean = tail.iter().sum::<f64>() / d as f64;
        let thr = 14.82 * powf(d as f64, -0.39);
        best = best.max(mean / thr);
    }
    best
}
/// Shallow-landslide probability (Selby 1993: slides above 15 deg, friction ~35 deg):
/// 0 if ex <= 1 or up < 15; (1 - e^-(ex-1)) min(1, tan up / tan 35).
pub fn landslide_p(ex: f64, up_deg: f64) -> f64 {
    if ex <= 1.0 || up_deg < 15.0 {
        return 0.0;
    }
    let steep = (tan(to_rad(up_deg)) / tan(to_rad(35.0))).min(1.0);
    (1.0 - exp(-(ex - 1.0))) * steep
}
/// Avalanche probability (McClung & Schaerer 2006; Schweizer et al. 2003): needs 28 <= up <= 55 and
/// snow; dry = 1 - e^(-max(0, hn3 - 30)/30), wet = 1 - e^(-ros/max(swe,1)) when swe >= 10.
pub fn avalanche_p(hn3_cm: f64, swe_mm: f64, rain_on_snow_mm: f64, up_deg: f64) -> f64 {
    if !(28.0..=55.0).contains(&up_deg) || !(swe_mm > 0.0) {
        return 0.0;
    }
    let dry = 1.0 - exp(-(hn3_cm - 30.0).max(0.0) / 30.0);
    let wet = if swe_mm >= 10.0 { 1.0 - exp(-rain_on_snow_mm.max(0.0) / swe_mm.max(1.0)) } else { 0.0 };
    1.0 - (1.0 - dry) * (1.0 - wet)
}
/// Poisson deviate by inverse CDF from one uniform (s10 3.3), capped at k = 1000.
pub fn poisson_from_u(u: f64, mean: f64) -> u32 {
    if !(mean > 0.0) {
        return 0;
    }
    let mut k = 0u32;
    let mut p = exp(-mean);
    let mut acc = p;
    while u > acc && k < 1000 {
        k += 1;
        p *= mean / f64::from(k);
        acc += p;
    }
    k
}
/// Weighted pick from one uniform: first index with u total <= running sum; else the last.
pub fn pick_by_weight(weights: &[f64], u: f64) -> Option<usize> {
    if weights.is_empty() {
        return None;
    }
    let total: f64 = weights.iter().sum();
    let mut acc = 0.0;
    for (i, w) in weights.iter().enumerate() {
        acc += w;
        if u * total <= acc {
            return Some(i);
        }
    }
    Some(weights.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides() {
        assert_eq!(landslide_p(3.0, 5.0), 0.0);
        assert!(landslide_p(3.0, 30.0) > 0.0);
        assert_eq!(avalanche_p(80.0, 100.0, 0.0, 10.0), 0.0);
        assert!(avalanche_p(80.0, 100.0, 0.0, 38.0) > 0.0);
        assert_eq!(avalanche_p(10.0, 100.0, 0.0, 38.0), 0.0);
    }

    #[test]
    fn exceedance() {
        assert_eq!(rain_exceedance(&[]), 0.0);
        let h = vec![30.0; 3];
        assert!(rain_exceedance(&h) > 1.0);
    }

    #[test]
    fn poisson_and_pick() {
        assert_eq!(poisson_from_u(0.5, 0.0), 0);
        assert_eq!(poisson_from_u(0.0, 3.0), 0);
        assert!(poisson_from_u(0.999, 3.0) >= 5);
        assert_eq!(pick_by_weight(&[1.0, 1.0], 0.2), Some(0));
        assert_eq!(pick_by_weight(&[1.0, 1.0], 0.9), Some(1));
        assert_eq!(pick_by_weight(&[], 0.9), None);
    }
}
