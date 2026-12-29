//! Exertion (s06 3.4, exertion.py): W' balance (Skiba 2012), VO2 kinetics, talk-test breath; the MET
//! table (Compendium 2011); static hold endurance (s06 3.5, Rohmert 1960).

use crate::params::BodyParams;
use crate::types::{caps_one, Breath, Sex};
use crate::util::{clamp, interp};
use serde::{Deserialize, Serialize};
use we_checks::actor::Capacities;
use we_checks::body_ref::{make_body, BodyOverrides, G, REF_GRIP_KG, REF_MASS_KG};
use we_contracts::body::{EffortState, GripState};
use we_core::math;

/// ml O2/kg/min per MET (Jette, Sidney, Blumchen 1990; Compendium 2011).
pub const VO2_PER_MET: f64 = 3.5;
/// kJ per litre O2 (Weir 1949).
pub const O2_KJ_PER_L: f64 = 20.9;
/// Gross mechanical efficiency (Gaesser & Brooks 1975).
pub const GROSS_EFF: f64 = 0.22;
/// O2 uptake time constant, s (Whipp & Wasserman 1972; Poole & Jones 2012).
pub const VO2_TAU_S: f64 = 30.0;
/// Combat round, s (number of the checks kernel).
pub const ROUND_S: f64 = we_checks::combat::DEFAULT_ROUND_S;

/// VO2max reference by sex, ml/kg/min (ACSM GETP 10th ed.). // [unverified]
pub fn vo2max_ref(sex: Option<Sex>) -> f64 {
    crate::types::by_sex(sex, 37.0, 44.0, 40.5)
}
/// \[NEW\] \[unverified\] Least VO2max of a body that lives, METs: the infant and the very old still have some work in
/// them, so that a shiver or a cry does not leave them breathless.
pub const VO2MAX_FLOOR_MET: f64 = 6.0;

/// vo2max(age, sex, fitness) = ref * make_body(age, fitness).endurance, at least `VO2MAX_FLOOR_MET`.
pub fn vo2max(age: f64, sex: Option<Sex>, fitness: f64) -> f64 {
    let e = make_body(
        clamp(age, 0.0, 120.0),
        clamp(fitness, -1.0, 1.0),
        &[],
        &BodyOverrides::new(),
    )
    .map_or(1.0, |b| b.endurance);
    (vo2max_ref(sex) * e).max(VO2MAX_FLOOR_MET * VO2_PER_MET)
}
/// vt_frac(f) = 0.58 + (0.22 f if f >= 0 else 0.08 f) (Wasserman et al. 2012; Brooks).
pub fn vt_frac(fitness: f64) -> f64 {
    0.58 + if fitness >= 0.0 {
        0.22 * fitness
    } else {
        0.08 * fitness
    }
}
/// Respiratory compensation point: vt + rcp_share (1 - vt) (owner body.rcp_share).
pub fn rcp_frac(vt: f64, p: &BodyParams) -> f64 {
    vt + p.cfg.rcp_share * (1.0 - vt)
}
/// W'0 = 20 kJ (mass/70)(1 + 0.25 fitness) (Jones et al. 2010, MSSE 42:1876; Poole 2016).
pub fn w0_j(mass: f64, fitness: f64) -> f64 {
    20_000.0 * (mass / REF_MASS_KG) * (1.0 + 0.25 * fitness)
}
/// Mechanical power of an O2 uptake, W.
pub fn mech_w(vo2: f64, kg: f64) -> f64 {
    vo2 * kg / 1000.0 * O2_KJ_PER_L * 1000.0 / 60.0 * GROSS_EFF
}
/// Critical power at the ventilatory threshold.
pub fn critical_power(s: &EffortState) -> f64 {
    mech_w(s.vt_frac * s.vo2max, s.mass_kg)
}
/// Power above CP at a MET.
pub fn p_over(s: &EffortState, met: f64) -> f64 {
    mech_w(met * VO2_PER_MET, s.mass_kg) - critical_power(s)
}
/// Recovery time constant (Skiba et al. 2012, MSSE 44:1526): 546 exp(-0.01 D) + 316.
pub fn recovery_tau(p_below: f64) -> f64 {
    546.0 * math::exp(-0.01 * p_below) + 316.0
}

/// A fresh effort state of a body.
pub fn fresh_effort(age: f64, sex: Option<Sex>, fitness: f64, mass: f64) -> EffortState {
    EffortState::new(
        w0_j(mass, fitness),
        vo2max(age, sex, fitness),
        vt_frac(fitness),
        mass,
    )
}

/// step_effort(state, met, dt): closed form per constant MET.
pub fn step_effort(s: &mut EffortState, met: f64, dt: f64) {
    if dt <= 0.0 {
        return;
    }
    let p = p_over(s, met);
    let w = if p > 0.0 {
        (s.w_bal_j - p * dt).max(0.0)
    } else {
        let tau = recovery_tau(-p);
        s.w0_j - (s.w0_j - s.w_bal_j) * math::exp(-dt / tau)
    };
    let demand = (met * VO2_PER_MET).min(s.vo2max);
    s.vo2 = demand + (s.vo2 - demand) * math::exp(-dt / VO2_TAU_S);
    s.w_bal_j = s.w0_j.min(w);
    s.met = met;
}

/// Time until W' is empty at a MET (None when not draining).
pub fn time_to_empty(s: &EffortState, met: f64) -> Option<f64> {
    let p = p_over(s, met);
    (p > 0.0).then(|| s.w_bal_j / p)
}

/// Seconds of rest at a MET to recover to 'target' share of W' (None when not recovering).
pub fn recovery_s(s: &EffortState, met: f64, target: f64) -> Option<f64> {
    let p = p_over(s, met);
    if p >= 0.0 || s.w0_j <= 0.0 {
        return None;
    }
    if s.frac() >= target {
        return Some(0.0);
    }
    let tau = recovery_tau(-p);
    Some(-tau * math::ln((1.0 - target) * s.w0_j / (s.w0_j - s.w_bal_j)))
}

/// Breath ladder index of a contract Breath.
fn breath_of(level: u8) -> Breath {
    match level {
        0 => Breath::Even,
        1 => Breath::Quickened,
        2 => Breath::Heavy,
        _ => Breath::Gasping,
    }
}

/// Talk-test breath (Persinger 2004; Foster 2008). 'apnea' -> None. A never-stepped state given a
/// MET above 1 is evaluated after one ROUND_S step.
pub fn breath(s: &EffortState, met: Option<f64>, apnea: bool, p: &BodyParams) -> Breath {
    if apnea {
        return Breath::None;
    }
    let mut st = s.clone();
    if let Some(m) = met {
        if st.met == 1.0 && st.vo2 <= VO2_PER_MET && m > 1.0 {
            step_effort(&mut st, m, ROUND_S);
        }
    }
    let rel = if st.vo2max > 0.0 {
        st.vo2 / st.vo2max
    } else {
        1.0
    };
    let vt = st.vt_frac;
    let mut level = if rel < p.cfg.breath_easy_of_vt * vt {
        0
    } else if rel < vt {
        1
    } else if rel < rcp_frac(vt, p) {
        2
    } else {
        3
    };
    let frac = st.frac();
    let (heavy_below, gasp_below) = p.cfg.breath_w_fracs;
    if frac <= gasp_below && st.met * VO2_PER_MET >= vt * st.vo2max {
        level = level.max(3);
    } else if frac < heavy_below {
        level = level.max(2);
    } else if frac < p.cfg.recovery_breath_frac {
        level = level.max(1);
    }
    breath_of(level)
}

/// effort_mods: f = floor + (1 - floor) min(1, frac/knee) on strength and speed (owner w_mods).
pub fn effort_mods(frac: f64, p: &BodyParams) -> Capacities {
    let f = p.cfg.w_mods_floor + (1.0 - p.cfg.w_mods_floor) * (frac / p.cfg.w_mods_knee).min(1.0);
    let mut m = caps_one();
    m.strength = f;
    m.speed = f;
    m
}

/// Exhaustion level from W': thresholds with frac < s, capped at 4 (5 only from needs).
pub fn exhausted_level(frac: f64, p: &BodyParams) -> u8 {
    (p.cfg.exhaust_w_steps.iter().filter(|&&s| frac < s).count() as u8).min(4)
}

/// Saved effort across idle time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffortSave {
    pub frac: f64,
    pub met: f64,
    pub vo2: f64,
}

/// Restore an effort state after an idle gap: rebuild from the profile, w_bal = w0 frac, then rest at
/// 1 MET for the elapsed seconds.
pub fn restore_effort(save: &EffortSave, fresh: &EffortState, elapsed_s: f64) -> EffortState {
    let mut s = fresh.clone();
    s.w_bal_j = s.w0_j * save.frac;
    s.met = save.met;
    s.vo2 = save.vo2;
    step_effort(&mut s, 1.0, elapsed_s);
    s
}

// ------------------------------------------------------------------------- MET table

/// An activity of the MET table (Compendium of Physical Activities, Ainsworth et al. 2011, MSSE 43:1575).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Sleep,
    Rest,
    SedentaryWork,
    Cooking,
    Stand,
    HandWork,
    Wrestling,
    Boxing,
    Sparring,
    Fight,
    FightSlow,
    Fencing,
    ChopWood,
    ChopWoodHard,
    SwimCrawlFast,
    SwimCrawl,
    SwimBreast,
    SwimBreastFast,
    SwimBack,
    SwimBackFast,
    SwimButterfly,
    SwimSide,
    SwimLeisure,
    SwimOpenWater,
    Tread,
    TreadHard,
    Carry7Level,
    Backpack,
    Drag,
    Lift,
    LiftLight,
    RowLight,
    Row,
    RowHard,
    WadeLight,
    Wade,
    WadeFast,
    Walk,
    Dash,
    Sit,
    Lie,
}

impl Activity {
    /// MET of the activity. // [unverified] for chop wood, carry stairs, drag, lift, row, wade
    pub fn met(self) -> f64 {
        use Activity::*;
        match self {
            Sleep | Rest | Lie => 1.0,
            SedentaryWork | Sit => 1.5,
            Cooking => 2.0,
            Stand => 1.3,
            HandWork => 2.3,
            Wrestling | Fencing => 6.0,
            Boxing => 12.8,
            Sparring => 7.8,
            Fight => 10.3,
            FightSlow => 5.3,
            ChopWood => 4.5,
            ChopWoodHard => 6.3,
            SwimCrawlFast => 9.8,
            SwimCrawl => 5.8,
            SwimBreast => 5.3,
            SwimBreastFast => 10.3,
            SwimBack => 4.8,
            SwimBackFast => 9.5,
            SwimButterfly => 13.8,
            SwimSide => 7.0,
            SwimLeisure | SwimOpenWater => 6.0,
            Tread => 3.5,
            TreadHard => 9.8,
            Carry7Level => 5.0,
            Backpack => 7.0,
            Drag => 7.8,
            Lift => 6.5,
            LiftLight => 5.0,
            RowLight => 2.8,
            Row => 5.8,
            RowHard => 12.0,
            WadeLight => 2.5,
            Wade => 4.5,
            WadeFast => 6.8,
            Walk => 3.5,
            Dash => 23.0,
        }
    }
}

/// Walk MET by km/h (codes 17150-17231).
pub const WALK_MET: [(f64, f64); 6] = [
    (3.2, 2.8),
    (4.0, 3.0),
    (4.8, 3.5),
    (5.6, 4.3),
    (6.4, 5.0),
    (7.2, 7.0),
];
/// Run MET by km/h (12020-12140).
pub const RUN_MET: [(f64, f64); 11] = [
    (6.4, 6.0),
    (8.0, 8.3),
    (9.7, 9.8),
    (11.3, 11.0),
    (12.9, 11.8),
    (14.5, 12.8),
    (16.1, 14.5),
    (17.7, 16.0),
    (19.3, 19.0),
    (20.9, 19.8),
    (22.5, 23.0),
];
/// Upstairs MET by load kg (17070-17110). // [unverified]
pub const UPSTAIRS_MET: [(f64, f64); 5] = [
    (7.0, 5.0),
    (11.0, 6.0),
    (22.0, 8.0),
    (34.0, 10.0),
    (f64::INFINITY, 12.0),
];

/// met_of_speed(v): walking table up to 7.2 km/h (below 3.2: max(1.3, 2.8 kmh/3.2)), else running.
pub fn met_of_speed(v_ms: f64) -> f64 {
    let kmh = 3.6 * v_ms.max(0.0);
    if kmh <= 7.2 {
        if kmh < 3.2 {
            (2.8 * kmh / 3.2).max(1.3)
        } else {
            interp(&WALK_MET, kmh)
        }
    } else {
        interp(&RUN_MET, kmh)
    }
}
/// carry(kg): <= 11 -> 5.0; <= 22 -> 7.0; else 8.0.
pub fn carry_met(kg: f64) -> f64 {
    if kg <= 11.0 {
        5.0
    } else if kg <= 22.0 {
        7.0
    } else {
        8.0
    }
}
/// Stair climbing MET with a load.
pub fn upstairs_met(load_kg: f64) -> f64 {
    UPSTAIRS_MET
        .iter()
        .find(|(k, _)| load_kg <= *k)
        .map_or(12.0, |(_, m)| *m)
}

// ------------------------------------------------------------------------- static hold

/// Below this share of MVC a hold lasts indefinitely (Rohmert 1960).
pub const P_FREE: f64 = 0.15;

/// Rohmert endurance of a static effort at share p of MVC, s.
pub fn hold_time_s(p: f64) -> f64 {
    if p <= P_FREE {
        return f64::INFINITY;
    }
    if p > 1.0 {
        return 0.0;
    }
    ((-1.5 + 2.1 / p - 0.6 / (p * p) + 0.1 / (p * p * p)) * 60.0).max(0.0)
}

/// Result of a hold step.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HoldOutcome {
    Holding,
    Released,
}

/// step_hold(grip, frac, dt, mods).
pub fn step_hold(
    g: &mut GripState,
    frac: f64,
    dt: f64,
    mods: &[f64],
    p: &BodyParams,
) -> HoldOutcome {
    let pp = frac * mods.iter().product::<f64>();
    if pp <= P_FREE {
        g.left = 1.0 - (1.0 - g.left) * math::exp(-dt / p.cfg.grip_recover_tau_s);
        g.held_s = if pp <= 0.0 { 0.0 } else { g.held_s + dt };
        return HoldOutcome::Holding;
    }
    let t = hold_time_s(pp);
    if t <= 0.0 {
        g.left = 0.0;
        return HoldOutcome::Released;
    }
    let old = g.left;
    g.left -= dt / t;
    if g.left <= 0.0 {
        g.left = 0.0;
        g.held_s += (old * t).max(0.0);
        return HoldOutcome::Released;
    }
    g.held_s += dt;
    HoldOutcome::Holding
}

/// cold_hand_factor(hand_c): owner table (orientation Heus 1995, Ergonomics 38:1209). // [unverified]
pub fn cold_hand_factor(hand_c: f64, p: &BodyParams) -> f64 {
    crate::util::interp_desc(&p.cfg.cold_hand_grip, hand_c)
}

/// The kernel's effective_force_n: strength 41 kgf G (mass/70)^(1/3), times effort and hand factors. G turns the
/// measured kgf into newtons: muscles are as strong on any planet.
pub fn max_force_n(strength: f64, mass_kg: f64, effort_strength: f64, hand: Option<f64>) -> f64 {
    strength
        * REF_GRIP_KG
        * G
        * math::cbrt(mass_kg / REF_MASS_KG)
        * effort_strength
        * hand.unwrap_or(1.0)
}

/// Share of maximum force a force needs.
pub fn frac_needed(force_n: f64, max_n: f64) -> f64 {
    force_n / max_n.max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_values() {
        assert!((vt_frac(-1.0) - 0.50).abs() < 1e-12);
        assert!((vt_frac(0.0) - 0.58).abs() < 1e-12);
        assert!((vt_frac(1.0) - 0.80).abs() < 1e-12);
        let w = w0_j(70.0, 0.0);
        assert!((15_000.0..=25_000.0).contains(&w));
        let v = vo2max(30.0, Some(Sex::Male), 0.0);
        assert!((35.0..=50.0).contains(&v), "{v}");
        assert!(vo2max(25.0, None, 0.0) > vo2max(70.0, None, 0.0));
    }

    #[test]
    fn effort_composes() {
        let mut a = fresh_effort(30.0, Some(Sex::Male), 0.0, 70.0);
        step_effort(&mut a, 15.0, 30.0);
        let mut b = a.clone();
        step_effort(&mut a, 1.0, 200.0);
        step_effort(&mut b, 1.0, 100.0);
        step_effort(&mut b, 1.0, 100.0);
        assert!((a.w_bal_j - b.w_bal_j).abs() < 1e-6);
        assert!((a.vo2 - b.vo2).abs() < 1e-9);
        let t = recovery_s(&a, 1.0, 0.9).unwrap();
        assert!(t >= 0.0);
    }

    #[test]
    fn breath_ladder() {
        let p = BodyParams::default();
        let s = fresh_effort(30.0, None, 0.0, 70.0);
        assert_eq!(breath(&s, None, false, &p), Breath::Even);
        assert_eq!(breath(&s, None, true, &p), Breath::None);
        let mut hard = s.clone();
        step_effort(&mut hard, 14.0, 120.0);
        assert!(matches!(
            breath(&hard, None, false, &p),
            Breath::Heavy | Breath::Gasping
        ));
    }

    #[test]
    fn rohmert() {
        assert!(hold_time_s(0.15).is_infinite());
        assert_eq!(hold_time_s(1.1), 0.0);
        let mut last = f64::INFINITY;
        for i in 16..=100 {
            let t = hold_time_s(f64::from(i) / 100.0);
            assert!(t <= last);
            last = t;
        }
        let p = BodyParams::default();
        let mut g = GripState {
            left: 0.5,
            held_s: 0.0,
        };
        step_hold(&mut g, 0.1, 120.0, &[], &p);
        assert!(g.left > 0.5);
        let mut g = GripState::default();
        let mut released = false;
        for _ in 0..1000 {
            if step_hold(&mut g, 0.8, 1.0, &[], &p) == HoldOutcome::Released {
                released = true;
                break;
            }
        }
        assert!(released);
    }

    #[test]
    fn met_table() {
        assert!((met_of_speed(4.8 / 3.6) - 3.5).abs() < 1e-9);
        assert!((met_of_speed(0.2) - 1.3).abs() < 1e-9);
        assert!((met_of_speed(0.5) - 2.8 * 1.8 / 3.2).abs() < 1e-9);
        assert!((met_of_speed(16.1 / 3.6) - 14.5).abs() < 1e-9);
        assert_eq!(carry_met(15.0), 7.0);
        assert_eq!(upstairs_met(40.0), 12.0);
        assert_eq!(Activity::Fight.met(), 10.3);
        let p = BodyParams::default();
        assert_eq!(cold_hand_factor(30.0, &p), 1.0);
        assert!((cold_hand_factor(12.5, &p) - 0.775).abs() < 1e-12);
        assert_eq!(exhausted_level(0.0, &p), 4);
        assert_eq!(exhausted_level(1.0, &p), 0);
    }
}
