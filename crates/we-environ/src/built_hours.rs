//! Work hours of building (s09 3.19 step 7): digging and lifting earth (Erasmus 1965, ECAFE via ARF 24-003),
//! hauling in baskets, stone quarrying, hewing and dressing (Pegoretti 1863 via Pakkanen 2023, iron tools only) and
//! felling a thin tree (Putz, Fletcher & Magee 2023 regression) with W'-balance rests. Pure functions; each returns
//! person-hours (lo, hi) for the whole size, or None when the source does not cover the case.
//!
//! Sawing, splitting, hewing timber and chopping firewood have no sourced rate (spec: "unknown"); the \[NEW\]
//! estimates in this module for those works are always reported as estimated by the caller.

use we_core::math;

/// Working day of both Erasmus and ECAFE, h (ARF 24-003).
pub const DAY_H: f64 = 5.0;
/// Loose earth dug with a digging stick, m3 per person-day (Erasmus 1965 via ARF 24-003).
pub const DIG_M3_DAY: f64 = 2.6;
/// Person-hours per m3 dug: 5 h / 2.6 m3.
pub const DIG_H_M3: f64 = DAY_H / DIG_M3_DAY;
/// Person-days per m3 lifted at a mean lift of 18 m (ECAFE via ARF 24-003).
pub const LIFT_DAYS_M3: f64 = 0.342;
/// Person-hours per m3 lifted (upper end; the lower end is 0 since lower lifts take less and no law is given).
pub const LIFT_H_M3: f64 = LIFT_DAYS_M3 * DAY_H;
/// Basket loads, kg; 22 the most likely (ARF 24-003).
pub const BASKET_KG: [f64; 3] = [15.0, 22.0, 40.0];
/// Sandy earth density, kg/m3 (ARF 24-003), the fallback when a material has no rho.
pub const EARTH_RHO: f64 = 1300.0;

/// Quarry crew: a quarryman and two helpers (Pakkanen 2023).
pub const QUARRY_CREW: f64 = 3.0;
/// Limestone quarrying, crew-hours per m3 (Pegoretti 1863 via Pakkanen 2023).
pub const LIMESTONE_QUARRY_CREW_H_M3: (f64, f64) = (17.5, 33.3);
/// Limestone hewing (rough-shaping), person-hours per m3 (Pegoretti 1863 via Pakkanen 2023).
pub const LIMESTONE_HEW_H_M3: (f64, f64) = (56.0, 224.0);
/// Limestone dressing, person-hours per m2 (Pegoretti 1863 via Pakkanen 2023).
pub const LIMESTONE_DRESS_H_M2: (f64, f64) = (2.4, 8.0);
/// Marble quarrying, crew-hours per m3 (Pegoretti 1863 via Pakkanen 2023).
pub const MARBLE_QUARRY_CREW_H_M3: (f64, f64) = (40.0, 40.0);
/// Marble hewing, person-hours per m3 (Pegoretti 1863 via Pakkanen 2023).
pub const MARBLE_HEW_H_M3: (f64, f64) = (248.7, 350.0);
/// Marble dressing, person-hours per m2 (Pegoretti 1863 via Pakkanen 2023).
pub const MARBLE_DRESS_H_M2: (f64, f64) = (9.0, 12.5);

/// Felling regression ln N = sum (estimate, standard error) x term; N blows per tree (Putz, Fletcher & Magee 2023,
/// Forests 14:202, table 1). Terms: base, dbh_cm, stone, tensioned, male, experience, stone x tensioned.
pub const FELL_LN: [(f64, f64); 7] = [(2.77, 0.26), (0.12, 0.04), (2.09, 0.05), (-1.29, 0.10), (0.13, 0.16), (-0.10, 0.05), (-0.06, 0.11)];
/// Breast-height diameters of the sample, m; the regression is not extended beyond them.
pub const FELL_DBH_M: (f64, f64) = (0.035, 0.056);
/// Experience scale ends used (the source's check value 4.5).
pub const FELL_EXPERIENCE: [f64; 2] = [0.0, 4.5];
/// Seconds per blow: "+150 blows, +4.25 min" in the same source = 1.7 s.
pub const FELL_BLOW_S: f64 = 4.25 * 60.0 / 150.0;
/// MET of axe work at 35 blows/min (Compendium 11262); the felling rhythm 150/4.25 = 35.3 blows/min.
pub const FELL_MET: f64 = 8.0;

// W'-balance model, ported from the Python sim.body.exertion module (the subset built_hours uses).
/// Oxygen uptake of one MET, ml/kg/min.
pub const VO2_PER_MET: f64 = 3.5;
/// Energy of one litre of O2, kJ.
pub const O2_KJ_PER_L: f64 = 20.9;
/// Gross mechanical efficiency of muscle work.
pub const GROSS_EFF: f64 = 0.22;
/// VO2max reference with both sexes averaged, ml/kg/min (male 44, female 37).
pub const VO2MAX_REF: f64 = 40.5;
/// W'0 at 70 kg and fitness 0, J: the middle of 15-25 kJ (Jones 2010).
pub const W0_REF_J: f64 = 20000.0;
/// Reference mass for W'0, kg.
pub const W0_REF_KG: f64 = 70.0;
/// Ventilatory threshold as a share of VO2max at fitness 0 (Wasserman 2012). CP is the power at this VO2.
pub const VT_FRAC: f64 = 0.58;
/// Skiba et al. 2012 (MSSE 44:1526): recovery tau = A e^(-k D_CP) + B, s, D_CP in W.
pub const SKIBA_TAU_A: f64 = 546.0;
pub const SKIBA_K: f64 = 0.01;
pub const SKIBA_TAU_B: f64 = 316.0;
/// MET of rest while recovering (the recovery_s default).
pub const REST_MET: f64 = 1.0;
/// Share of W' recovered before the next bout (the Python exertion default target).
pub const REST_TARGET: f64 = 0.9;

/// Fresh effort state for one worker at fitness 0, sex unknown (the exertion new_effort port).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Effort {
    /// W' balance and full W', J.
    pub w_bal_j: f64,
    pub w0_j: f64,
    /// VO2max, ml/kg/min: VO2MAX_REF times the make_body endurance at this age.
    pub vo2max: f64,
    pub mass_kg: f64,
}

impl Effort {
    /// None when the age is outside 0..=120 or the mass is not positive and finite.
    pub fn fresh(w: &Worker) -> Option<Effort> {
        if !(w.kg > 0.0 && w.kg.is_finite()) {
            return None;
        }
        let body = we_checks::body_ref::make_body(w.age_y, 0.0, &[], &Default::default()).ok()?;
        let w0 = W0_REF_J * (w.kg / W0_REF_KG);
        Some(Effort { w_bal_j: w0, w0_j: w0, vo2max: VO2MAX_REF * body.endurance, mass_kg: w.kg })
    }

    fn mech_w(&self, vo2: f64) -> f64 {
        vo2 * self.mass_kg / 1000.0 * O2_KJ_PER_L * 1000.0 / 60.0 * GROSS_EFF
    }

    /// Critical power, mechanical W: the power at the ventilatory-threshold VO2.
    pub fn critical_power_w(&self) -> f64 {
        self.mech_w(VT_FRAC * self.vo2max)
    }

    /// Mechanical power above CP at this MET, W (negative = the margin D_CP below it).
    pub fn over_threshold_w(&self, met: f64) -> f64 {
        self.mech_w(met * VO2_PER_MET) - self.critical_power_w()
    }

    /// Seconds until W' runs out at this MET; None below the threshold.
    pub fn time_to_empty_s(&self, met: f64) -> Option<f64> {
        let p = self.over_threshold_w(met);
        (p > 0.0).then(|| self.w_bal_j / p)
    }

    /// Seconds to recover W' to 'target' of W'0 at this MET; None at or above the threshold.
    pub fn recovery_s(&self, met: f64, target: f64) -> Option<f64> {
        if self.w0_j > 0.0 && self.w_bal_j / self.w0_j >= target {
            return Some(0.0);
        }
        let p = self.over_threshold_w(met);
        if p >= 0.0 {
            return None;
        }
        let tau = SKIBA_TAU_A * math::exp(-SKIBA_K * -p) + SKIBA_TAU_B;
        Some(-tau * math::ln((1.0 - target) * self.w0_j / (self.w0_j - self.w_bal_j)))
    }
}

/// \[NEW\] Haul distance when the facts give none, m (wood or earth from the near surroundings) [unverified].
pub const HAUL_DIST_M: f64 = 300.0;
/// \[NEW\] Unloaded walking speed on the level, m/s [unverified].
pub const WALK_MS: f64 = 1.34;
/// \[NEW\] Speed loss per unit load/body-mass ratio when carrying [unverified].
pub const LOAD_SLOW: f64 = 0.5;

/// \[NEW\] Person-hours per m2 of new surface: split 0.4, hewn 1.5, sawn 1.0 (hand tools) [unverified, estimate].
pub const SPLIT_H_M2: f64 = 0.4;
pub const HEW_H_M2: f64 = 1.5;
pub const SAW_H_M2: f64 = 1.0;
/// \[NEW\] Person-hours to bore and drive one peg or drive one nail [unverified, estimate].
pub const PEG_H: f64 = 0.1;
pub const NAIL_H: f64 = 0.02;

/// An adult who works: age, years, and body mass, kg.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Worker {
    pub age_y: f64,
    pub kg: f64,
}

fn size_ok(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

fn per(size: f64, rate: (f64, f64)) -> Option<(f64, f64)> {
    size_ok(size).then_some((size * rate.0, size * rate.1))
}

/// Digging loose earth, m3: 5 h / 2.6 m3 each (Erasmus 1965); lo = hi.
pub fn dig(size_m3: f64) -> Option<(f64, f64)> {
    per(size_m3, (DIG_H_M3, DIG_H_M3))
}

/// Lifting earth, m3: (0, 0.342 x 5 x V) (ECAFE), valid for lifts up to 18 m.
pub fn lift(size_m3: f64) -> Option<(f64, f64)> {
    per(size_m3, (0.0, LIFT_H_M3))
}

/// Tobler speed factor of a slope (tan), normalised to 1 on the level.
fn slope_factor(s: f64) -> f64 {
    math::exp(-3.5 * (s + 0.05).abs()) / math::exp(-3.5 * 0.05)
}

/// Round trip of one load q over dist, h: out loaded at slope s, back empty at -s.
fn round_trip_h(w: &Worker, q: f64, dist_m: f64, s: f64) -> Option<f64> {
    let loaded = WALK_MS * (1.0 - LOAD_SLOW * q / w.kg).max(0.0) * slope_factor(s);
    let empty = WALK_MS * slope_factor(-s);
    if !(loaded > 0.0 && empty > 0.0) {
        return None;
    }
    Some((dist_m / loaded + dist_m / empty) / 3600.0)
}

/// Hauling 'kg' over 'dist_m' one way in baskets: hours = ceil(m/q) (L/V + L/V') (ARF 24-003), loading not
/// included. lo/hi over the basket sizes, the workers able to carry and both directions of the slope.
/// The speeds are a \[NEW\] Tobler + load model. None: no worker, bad size or slope.
pub fn haul(kg: f64, dist_m: f64, slope_deg: f64, workers: &[Worker]) -> Option<(f64, f64)> {
    if !size_ok(kg) || !(dist_m >= 0.0) || !(0.0..=90.0).contains(&slope_deg) {
        return None;
    }
    let s = math::tan(math::to_rad(slope_deg.min(60.0)));
    let mut lo = f64::INFINITY;
    let mut hi: f64 = 0.0;
    for w in workers {
        for q in BASKET_KG {
            if q > 0.5 * w.kg {
                continue;
            }
            let trips = (kg / q).ceil();
            for dir in [s, -s] {
                if let Some(h) = round_trip_h(w, q, dist_m, dir) {
                    lo = lo.min(trips * h);
                    hi = hi.max(trips * h);
                }
            }
        }
    }
    lo.is_finite().then_some((lo, hi))
}

/// Stones the source covers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Stone {
    Limestone,
    Marble,
}

/// Quarrying stone with iron tools, m3: crew-hours x 3 (Pegoretti 1863 via Pakkanen 2023).
pub fn quarry(stone: Stone, size_m3: f64) -> Option<(f64, f64)> {
    let c = match stone {
        Stone::Limestone => LIMESTONE_QUARRY_CREW_H_M3,
        Stone::Marble => MARBLE_QUARRY_CREW_H_M3,
    };
    per(size_m3, (c.0 * QUARRY_CREW, c.1 * QUARRY_CREW))
}

/// Hewing (rough-shaping) stone with iron tools, m3 (Pegoretti 1863 via Pakkanen 2023).
pub fn hew_stone(stone: Stone, size_m3: f64) -> Option<(f64, f64)> {
    per(size_m3, match stone {
        Stone::Limestone => LIMESTONE_HEW_H_M3,
        Stone::Marble => MARBLE_HEW_H_M3,
    })
}

/// Dressing stone faces with iron tools, m2 (Pegoretti 1863 via Pakkanen 2023).
pub fn dress_stone(stone: Stone, size_m2: f64) -> Option<(f64, f64)> {
    per(size_m2, match stone {
        Stone::Limestone => LIMESTONE_DRESS_H_M2,
        Stone::Marble => MARBLE_DRESS_H_M2,
    })
}

/// (mean, standard error) of ln N for a tree; errors added in quadrature (independence assumed).
pub fn fell_ln(dbh_cm: f64, stone: bool, tensioned: bool, male: bool, experience: f64) -> (f64, f64) {
    let st = f64::from(u8::from(stone));
    let te = f64::from(u8::from(tensioned));
    let x = [1.0, dbh_cm, st, te, f64::from(u8::from(male)), experience, st * te];
    let mean = FELL_LN.iter().zip(x).map(|(c, v)| c.0 * v).sum::<f64>();
    let var = FELL_LN.iter().zip(x).map(|(c, v)| (c.1 * v) * (c.1 * v)).sum::<f64>();
    (mean, math::sqrt(var))
}

/// Seconds with rests for 'work_s' of net work at 'met' by one body (Python _with_rests_s over
/// sim.body.exertion): the first bout from a full W', later bouts from REST_TARGET; total = work + ceil(pauses) x
/// rest, the rest being recovery from W' = 0 to REST_TARGET at 1 MET. Below the threshold there are no rests.
/// None when the body cannot be built, cannot recover, or the number is not finite.
pub fn with_rests_s(work_s: f64, met: f64, w: &Worker) -> Option<f64> {
    if !(work_s >= 0.0 && work_s.is_finite() && met.is_finite()) {
        return None;
    }
    let fresh = Effort::fresh(w)?;
    let first = match fresh.time_to_empty_s(met) {
        None => return Some(work_s),
        Some(t) if work_s <= t => return Some(work_s),
        Some(t) => t,
    };
    let rest = Effort { w_bal_j: 0.0, ..fresh }.recovery_s(REST_MET, REST_TARGET)?;
    let again = Effort { w_bal_j: REST_TARGET * fresh.w0_j, ..fresh }.time_to_empty_s(met)?;
    if !(again > 0.0) {
        return None;
    }
    let pauses = (work_s - first) / again;
    if !pauses.is_finite() {
        return None;
    }
    let t = work_s + pauses.ceil() * rest;
    t.is_finite().then_some(t)
}

/// Felling one tree of breast-height diameter dbh_m, person-hours (lo, hi): exp(ln N) blows x 1.7 s (Putz,
/// Fletcher & Magee 2023) with rests at 8 MET. Range over sex 0/1, experience 0/4.5 and +-1 standard error,
/// then over the adult workers. 'stone' = stone axe (else iron/steel). None outside 3.5-5.6 cm or with no worker.
pub fn fell(dbh_m: f64, stone: bool, tensioned: bool, workers: &[Worker]) -> Option<(f64, f64)> {
    if !(FELL_DBH_M.0..=FELL_DBH_M.1).contains(&dbh_m) {
        return None;
    }
    fell_blows_scaled(dbh_m, 1.0, stone, tensioned, workers)
}

fn fell_blows_scaled(dbh_m: f64, scale: f64, stone: bool, tensioned: bool, workers: &[Worker]) -> Option<(f64, f64)> {
    if workers.is_empty() {
        return None;
    }
    let mut ends = Vec::new();
    for male in [false, true] {
        for e in FELL_EXPERIENCE {
            let (m, err) = fell_ln(dbh_m * 100.0, stone, tensioned, male, e);
            ends.push(m - err);
            ends.push(m + err);
        }
    }
    let lo_s = math::exp(ends.iter().copied().fold(f64::INFINITY, f64::min)) * FELL_BLOW_S * scale;
    let hi_s = math::exp(ends.iter().copied().fold(f64::NEG_INFINITY, f64::max)) * FELL_BLOW_S * scale;
    let mut lo = f64::INFINITY;
    let mut hi: f64 = 0.0;
    for w in workers {
        lo = lo.min(with_rests_s(lo_s, FELL_MET, w)?);
        hi = hi.max(with_rests_s(hi_s, FELL_MET, w)?);
    }
    Some((lo / 3600.0, hi / 3600.0))
}

/// \[NEW\] Felling a tree thicker than the regression's sample: the blows at the 5.6 cm edge scaled by the
/// cut cross-section (D / 0.056)^2 [unverified extrapolation]; thinner than 3.5 cm uses the 3.5 cm value.
/// Callers report it as estimated. Inside the range it equals 'fell'.
pub fn fell_extrapolated(dbh_m: f64, stone: bool, tensioned: bool, workers: &[Worker]) -> Option<(f64, f64)> {
    if !(dbh_m > 0.0 && dbh_m.is_finite()) {
        return None;
    }
    if dbh_m < FELL_DBH_M.0 {
        return fell(FELL_DBH_M.0, stone, tensioned, workers);
    }
    if dbh_m <= FELL_DBH_M.1 {
        return fell(dbh_m, stone, tensioned, workers);
    }
    let r = dbh_m / FELL_DBH_M.1;
    fell_blows_scaled(FELL_DBH_M.1, r * r, stone, tensioned, workers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADULT: Worker = Worker { age_y: 35.0, kg: 75.0 };

    #[test]
    fn earth_rates() {
        assert_eq!(dig(2.6), Some((5.0, 5.0)));
        let (lo, hi) = lift(1.0).unwrap();
        assert_eq!(lo, 0.0);
        assert!((hi - 1.71).abs() < 1e-12);
        assert!(dig(0.0).is_none() && dig(f64::NAN).is_none());
    }

    #[test]
    fn stone_rates() {
        let (lo, hi) = quarry(Stone::Limestone, 1.0).unwrap();
        assert!((lo - 52.5).abs() < 1e-9 && (hi - 99.9).abs() < 1e-9);
        assert_eq!(quarry(Stone::Marble, 2.0), Some((240.0, 240.0)));
        assert_eq!(hew_stone(Stone::Marble, 1.0), Some((248.7, 350.0)));
        assert_eq!(dress_stone(Stone::Limestone, 10.0), Some((24.0, 80.0)));
    }

    #[test]
    fn felling_regression() {
        let (m, e) = fell_ln(5.0, true, false, true, 0.0);
        assert!((m - (2.77 + 0.6 + 2.09 + 0.13)).abs() < 1e-12);
        assert!(e > 0.26);
        assert!(fell(0.03, false, false, &[ADULT]).is_none());
        assert!(fell(0.05, false, false, &[]).is_none());
        let iron = fell(0.05, false, false, &[ADULT]).unwrap();
        let stone = fell(0.05, true, false, &[ADULT]).unwrap();
        assert!(iron.0 <= iron.1 && stone.0 > iron.0, "stone axe needs more blows");
        let big = fell_extrapolated(0.3, false, false, &[ADULT]).unwrap();
        assert!(big.0 > iron.1);
        assert_eq!(fell_extrapolated(0.05, false, false, &[ADULT]), Some(iron));
    }

    #[test]
    fn exertion_port_numbers() {
        // 30 y, 70 kg: endurance 1, VO2max 40.5, CP = 0.58 * 40.5 * 70/1000 * 20.9 * 1000/60 * 0.22 = 126.0 W.
        let e = Effort::fresh(&Worker { age_y: 30.0, kg: 70.0 }).unwrap();
        assert!((e.critical_power_w() - 126.0).abs() < 0.1, "{}", e.critical_power_w());
        assert_eq!(e.w0_j, 20000.0);
        let first = e.time_to_empty_s(FELL_MET).unwrap();
        assert!((first - 20000.0 / (e.over_threshold_w(FELL_MET))).abs() < 1e-9);
        assert!(e.time_to_empty_s(3.0).is_none());
        let rest = Effort { w_bal_j: 0.0, ..e }.recovery_s(REST_MET, REST_TARGET).unwrap();
        let d = -e.over_threshold_w(REST_MET);
        let tau = SKIBA_TAU_A * math::exp(-SKIBA_K * d) + SKIBA_TAU_B;
        assert!((rest - tau * math::ln(10.0)).abs() < 1e-6);
        assert_eq!(e.recovery_s(REST_MET, REST_TARGET), Some(0.0));
        assert!(e.recovery_s(FELL_MET, REST_TARGET).is_none() || e.w_bal_j >= REST_TARGET * e.w0_j);
        // Just past the first bout: one pause.
        let w = Worker { age_y: 30.0, kg: 70.0 };
        let t = with_rests_s(first + 1.0, FELL_MET, &w).unwrap();
        assert!((t - (first + 1.0 + rest)).abs() < 1e-6);
        assert!(with_rests_s(100.0, FELL_MET, &Worker { age_y: 200.0, kg: 70.0 }).is_none());
    }

    #[test]
    fn rests_lengthen_long_work() {
        assert_eq!(with_rests_s(10.0, FELL_MET, &ADULT), Some(10.0));
        assert_eq!(with_rests_s(5000.0, 3.0, &ADULT), Some(5000.0));
        assert!(with_rests_s(5000.0, FELL_MET, &ADULT).unwrap() > 5000.0);
    }

    #[test]
    fn hauling() {
        let (lo, hi) = haul(220.0, 100.0, 0.0, &[ADULT]).unwrap();
        assert!(lo > 0.0 && hi >= lo);
        let (lo2, _) = haul(440.0, 100.0, 0.0, &[ADULT]).unwrap();
        assert!(lo2 > lo);
        assert!(haul(10.0, 100.0, 0.0, &[]).is_none());
        let (_, steep) = haul(220.0, 100.0, 20.0, &[ADULT]).unwrap();
        assert!(steep > hi);
    }
}
