//! Bleeding, shock, first aid and blood restoration (s06 3.13, bleeding.py), on the kernel's clotting
//! closed form (we-checks combat CLOT_TAU_S) and vital thresholds.

use crate::types::{BodyEventKind, Cause, DeathCause, LocCause, Sink, Vitals, Wound};
use crate::util::is_close;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::combat::CLOT_TAU_S;
use we_checks::ids::WoundId;
use we_core::math;
use we_core::scale::{BodyPart, Degree};

/// Faint and death shares of blood volume (kernel vital_status thresholds).
pub const FAINT_SHARE: f64 = 0.4;
pub const DEATH_SHARE: f64 = 0.5;
/// Pressing a wound multiplies its bleeding (owner).
pub const PRESS_FACTOR: f64 = 0.2;
/// Bandage floor for severity 5 (owner).
const BANDAGE_FLOOR_SEV5: f64 = 0.5;
/// Improvised dressing tool quality.
pub const IMPROVISED_QUALITY: f64 = -15.0;
/// Legs raised add this to the faint threshold, L (Monnet & Teboul 2008, Crit Care 12:108).
pub const LEGS_UP_L: f64 = 0.3;
/// Tourniquet safe and loss times, s (Kragh et al. 2008; Lakstein et al. 2003). // [unverified]
pub const TQ_SAFE_S: f64 = 2.0 * 3600.0;
pub const TQ_LOSS_S: f64 = 6.0 * 3600.0;
/// Plasma restoration, h, dry and with drinking; RBC restoration, days (American Red Cross; Kiss et al. 2015).
pub const PLASMA_H_DRY: f64 = 48.0;
pub const PLASMA_H_WET: f64 = 24.0;
pub const RBC_DAYS: f64 = 56.0;

/// Bandage factor by surgery check degree (owner).
fn bandage_factor(d: Degree) -> f64 {
    match d.value() {
        3 => 0.1,
        2 => 0.2,
        1 => 0.35,
        -1 => 0.7,
        -2 => 0.9,
        _ => 1.0,
    }
}

/// What a bandage multiplies the bleeding of a wound of `severity` by: `bandage_factor` of the surgery
/// check degree, for severity 5 not below `BANDAGE_FLOOR_SEV5` (s06 3.13 aid). The one rule for every
/// bandage, on a body and on a sheet.
pub fn bandage_bleed_factor(severity: u8, degree: Degree) -> f64 {
    let f = bandage_factor(degree);
    if severity >= 5 {
        f.max(BANDAGE_FLOOR_SEV5)
    } else {
        f
    }
}

/// [NEW] A wound bleeds "actively" (keeps the body in acute sub-steps and blocks restoration) only above
/// this rate, ml/min: the clotting closed form never reaches exactly 0. [unverified]
pub const BLEED_ACTIVE_ML_MIN: f64 = 1e-3;

/// The wound still bleeds meaningfully (rate_now >= BLEED_ACTIVE_ML_MIN).
pub fn bleeding_active(w: &Wound) -> bool {
    rate_now(w) >= BLEED_ACTIVE_ML_MIN
}

/// Bleeding rate now (ml/min) of a wound: bleed exp(-age/tau), 0 under tourniquet.
pub fn rate_now(w: &Wound) -> f64 {
    if w.tourniquet_s.is_some() {
        return 0.0;
    }
    match CLOT_TAU_S[usize::from(w.severity.min(5))] {
        None => w.bleed_ml_min,
        Some(tau) => w.bleed_ml_min * math::exp(-w.age_s / tau),
    }
}

/// Loss of one wound over dt from its current age, ml (closed form with clotting), times a factor.
pub fn wound_loss_ml(w: &Wound, dt: f64, factor: f64) -> f64 {
    if w.tourniquet_s.is_some() || dt <= 0.0 {
        return 0.0;
    }
    let rate = w.bleed_ml_min / 60.0 * factor;
    if !(rate > 0.0) {
        return 0.0;
    }
    match CLOT_TAU_S[usize::from(w.severity.min(5))] {
        None => rate * dt,
        Some(tau) => rate * tau * (math::exp(-w.age_s / tau) - math::exp(-(w.age_s + dt) / tau)),
    }
}

/// Total loss over dt, L.
pub fn total_loss_l(wounds: &[Wound], dt: f64, press: &BTreeMap<WoundId, f64>) -> f64 {
    wounds.iter().map(|w| wound_loss_ml(w, dt, press.get(&w.id).copied().unwrap_or(1.0))).sum::<f64>() / 1000.0
}

/// Blood state carried by the body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Blood {
    pub lost_l: f64,
    pub rbc_lost_l: f64,
    pub legs_up: bool,
    /// Water drunk since the loss began, ml (plasma restoration speed).
    pub drank_ml: f64,
    /// Last told shock class.
    pub shock_told: u8,
}

/// Shock class by share (ATLS): < .05 0; < .15 1; < .30 2; < .40 3; else 4.
pub fn shock_class_of(lost_l: f64, volume_l: f64) -> u8 {
    let s = if volume_l > 0.0 { lost_l / volume_l } else { 1.0 };
    if s < 0.05 {
        0
    } else if s < 0.15 {
        1
    } else if s < 0.30 {
        2
    } else if s < 0.40 {
        3
    } else {
        4
    }
}

impl Blood {
    pub fn faint_l(&self, v: f64) -> f64 {
        FAINT_SHARE * v + if self.legs_up { LEGS_UP_L } else { 0.0 }
    }
    pub fn death_l(&self, v: f64) -> f64 {
        DEATH_SHARE * v
    }
    /// The blood loss alone would keep the body unconscious (status Unconscious/Dead by blood).
    pub fn keeps_down(&self, v: f64) -> bool {
        let f = self.faint_l(v);
        (f <= self.death_l(v) && self.lost_l >= f) || self.lost_l >= self.death_l(v)
    }
    /// step_bleeding(dt, press): events at exact crossing times (bisection, 40 iterations).
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, wounds: &mut [Wound], v: f64, dt: f64, press: &BTreeMap<WoundId, f64>, vit: &mut Vitals, at0: f64, sink: &mut Sink<'_>) {
        if dt <= 0.0 {
            return;
        }
        let lost0 = self.lost_l;
        let total = total_loss_l(wounds, dt, press);
        let faint = self.faint_l(v);
        let death = self.death_l(v);
        let cross = |th: f64| -> Option<f64> {
            if lost0 >= th || lost0 + total < th {
                return None;
            }
            let (mut lo, mut hi) = (0.0, dt);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if lost0 + total_loss_l(wounds, mid, press) >= th {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            Some(hi)
        };
        let t_faint = if faint <= death { cross(faint) } else { None };
        let t_death = cross(death);
        if let Some(t) = t_faint {
            vit.faint(LocCause::BloodLoss, sink, at0 + t);
        }
        if let Some(t) = t_death {
            if vit.alive || !vit.death_reported {
                vit.die(DeathCause::BloodLoss, sink, at0 + t);
            }
        }
        self.lost_l = v.min(lost0 + total);
        // s06 3.26 step 5: the vital check is state-based. A body already unconscious for another cause
        // keeps that cause; a conscious body past the threshold faints now.
        if t_faint.is_none() && faint <= death && vit.alive && vit.conscious() && self.lost_l >= faint {
            vit.faint(LocCause::BloodLoss, sink, at0 + dt);
        }
        self.rbc_lost_l = v.min(self.rbc_lost_l + (self.lost_l - lost0).max(0.0));
        for w in wounds.iter_mut() {
            w.age_s += dt;
            if let Some(tq) = w.tourniquet_s.as_mut() {
                let before = *tq;
                *tq += dt;
                if w.limb_told < 1 && before < TQ_SAFE_S && *tq >= TQ_SAFE_S {
                    w.limb_told = 1;
                    sink.push(BodyEventKind::LimbThreat { part: w.part }, Some(Cause::Tourniquet), at0 + (TQ_SAFE_S - before));
                }
                if w.limb_told < 2 && before < TQ_LOSS_S && *tq >= TQ_LOSS_S {
                    w.limb_told = 2;
                    sink.push(BodyEventKind::LimbLost { part: w.part }, Some(Cause::Tourniquet), at0 + (TQ_LOSS_S - before));
                }
            }
        }
        let sc = shock_class_of(self.lost_l, v);
        if sc > self.shock_told {
            sink.push(BodyEventKind::Shock { class: sc }, Some(Cause::BloodLoss), at0 + dt);
        }
        self.shock_told = sc;
    }

    /// restore_blood(minutes): plasma hours = 48 - 24 min(1, drank/lost); lost *= exp(-min/(h 60/3));
    /// RBC *= exp(-min/(56 day_min/3)).
    pub fn restore(&mut self, minutes: f64, day_min: f64, v: f64) {
        if minutes <= 0.0 {
            return;
        }
        if self.lost_l > 0.0 {
            let hours = PLASMA_H_DRY - (PLASMA_H_DRY - PLASMA_H_WET) * (self.drank_ml / (self.lost_l * 1000.0)).min(1.0);
            self.lost_l *= math::exp(-minutes / (hours * 60.0 / 3.0));
            if self.lost_l < 1e-9 {
                self.lost_l = 0.0;
                self.drank_ml = 0.0;
            }
        }
        if self.rbc_lost_l > 0.0 {
            self.rbc_lost_l *= math::exp(-minutes / (RBC_DAYS * day_min / 3.0));
        }
        self.shock_told = self.shock_told.min(shock_class_of(self.lost_l, v));
    }
}

/// anemia_factor(V, lost, rbc): 1 if rbc <= 0; 0 if V - lost <= 0; 1 if rbc ~ lost; else clamp((V-rbc)/(V-lost)).
/// (VO2max ~ haemoglobin: Ekblom, Goldbarg, Gullbring 1972, J Appl Physiol 33:175.)
pub fn anemia_factor(v: f64, lost: f64, rbc: f64) -> f64 {
    if rbc <= 0.0 {
        return 1.0;
    }
    if v - lost <= 0.0 {
        return 0.0;
    }
    if is_close(rbc, lost) {
        return 1.0;
    }
    ((v - rbc) / (v - lost)).clamp(0.0, 1.0)
}

/// wound_lethality: 1.0 if severity 5 on head/neck/chest; else min(1, 6 h loss of this wound / V / 0.5).
pub fn wound_lethality(w: &Wound, v: f64) -> f64 {
    if w.severity >= 5 && matches!(w.part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest) {
        return 1.0;
    }
    if v <= 0.0 {
        return 1.0;
    }
    (wound_loss_ml(w, 6.0 * 3600.0, 1.0) / 1000.0 / v / DEATH_SHARE).min(1.0)
}

/// limb_risk(tq_s): 0 until 2 h, linear to 1 at 6 h.
pub fn limb_risk(tq_s: f64) -> f64 {
    ((tq_s - TQ_SAFE_S) / (TQ_LOSS_S - TQ_SAFE_S)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BodyEvent;
    use we_contracts::scales::WoundKind;
    use we_core::time::Instant;

    fn leg_cut() -> Wound {
        Wound::new(WoundId(1), BodyPart::LeftLeg, WoundKind::Cut, 4, 400.0, Instant::ZERO)
    }

    #[test]
    fn splitting_exact() {
        let v = 5.0;
        let run = |n: usize| {
            let mut b = Blood::default();
            let mut w = vec![leg_cut(), Wound::new(WoundId(2), BodyPart::Neck, WoundKind::Cut, 5, 50.0, Instant::ZERO)];
            let mut vit = Vitals::default();
            let mut out: Vec<BodyEvent> = Vec::new();
            for i in 0..n {
                let mut sink = Sink { epoch: Instant::ZERO, out: &mut out };
                b.step(&mut w, v, 600.0 / n as f64, &BTreeMap::new(), &mut vit, i as f64, &mut sink);
            }
            (b.lost_l, b.rbc_lost_l)
        };
        let (a, ra) = run(1);
        let (c, rc) = run(17);
        assert!((a - c).abs() < 1e-9 && (ra - rc).abs() < 1e-9);
    }

    #[test]
    fn faint_before_death() {
        let mut b = Blood::default();
        let mut w = vec![leg_cut()];
        let mut vit = Vitals::default();
        let mut out = Vec::new();
        let mut sink = Sink { epoch: Instant::ZERO, out: &mut out };
        // severity 4 clots (tau 1200 s): 400 ml/min * 20 min = 8 L in total, enough to cross both
        b.step(&mut w, 4.0, 3600.0, &BTreeMap::new(), &mut vit, 0.0, &mut sink);
        let f = out.iter().find(|e| e.kind == BodyEventKind::Faint).map(|e| e.at_s);
        let d = out.iter().find(|e| e.kind == BodyEventKind::Death).map(|e| e.at_s);
        assert!(f.is_some());
        if let (Some(f), Some(d)) = (f, d) {
            assert!(f <= d);
        }
        assert!(out.iter().any(|e| matches!(e.kind, BodyEventKind::Shock { .. })));
    }

    #[test]
    fn legs_up_delays_faint() {
        let run = |legs: bool| {
            let mut b = Blood { legs_up: legs, ..Blood::default() };
            let mut w = vec![leg_cut()];
            let mut vit = Vitals::default();
            let mut out = Vec::new();
            let mut sink = Sink { epoch: Instant::ZERO, out: &mut out };
            b.step(&mut w, 4.0, 3600.0, &BTreeMap::new(), &mut vit, 0.0, &mut sink);
            out.iter().find(|e| e.kind == BodyEventKind::Faint).map(|e| e.at_s).unwrap_or(f64::INFINITY)
        };
        assert!(run(true) > run(false));
    }

    #[test]
    fn anemia_and_restore() {
        assert_eq!(anemia_factor(5.0, 1.0, 1.0), 1.0);
        assert!((anemia_factor(5.0, 0.0, 1.0) - 0.8).abs() < 1e-12);
        assert!((anemia_factor(5.0, 0.4, 1.0) - 4.0 / 4.6).abs() < 1e-12);
        assert_eq!(anemia_factor(5.0, 5.0, 1.0), 0.0);
        let mut b = Blood { lost_l: 1.0, ..Blood::default() };
        b.restore(48.0 * 60.0, 1440.0, 5.0);
        assert!((b.lost_l - 0.0497870684).abs() < 1e-9);
        let mut r = Blood { rbc_lost_l: 1.0, ..Blood::default() };
        r.restore(56.0 * 1440.0, 1440.0, 5.0);
        assert!((r.rbc_lost_l - math::exp(-3.0)).abs() < 1e-9);
    }

    #[test]
    fn lethality_and_tourniquet() {
        let mut w = Wound::new(WoundId(1), BodyPart::Chest, WoundKind::Pierce, 5, 560.0, Instant::ZERO);
        assert_eq!(wound_lethality(&w, 5.0), 1.0);
        w.part = BodyPart::LeftArm;
        assert!(wound_lethality(&w, 5.0) > 0.9);
        w.tourniquet_s = Some(0.0);
        assert_eq!(rate_now(&w), 0.0);
        assert_eq!(limb_risk(3600.0), 0.0);
        assert_eq!(limb_risk(TQ_LOSS_S), 1.0);
        let mut ws = vec![w];
        let mut b = Blood::default();
        let mut vit = Vitals::default();
        let mut out = Vec::new();
        let mut sink = Sink { epoch: Instant::ZERO, out: &mut out };
        b.step(&mut ws, 5.0, 7.0 * 3600.0, &BTreeMap::new(), &mut vit, 0.0, &mut sink);
        assert!(out.iter().any(|e| matches!(e.kind, BodyEventKind::LimbThreat { .. })));
        assert!(out.iter().any(|e| matches!(e.kind, BodyEventKind::LimbLost { .. })));
        assert_eq!(b.lost_l, 0.0);
        assert_eq!(bandage_factor(Degree::Critical), 0.1);
    }

    #[test]
    fn bandage_bleed_factor_has_the_severity_five_floor() {
        assert_eq!(bandage_bleed_factor(4, Degree::Critical), 0.1);
        assert_eq!(bandage_bleed_factor(5, Degree::Critical), 0.5);
        assert_eq!(bandage_bleed_factor(5, Degree::Failure), 0.7);
        for severity in [4, 5] {
            assert_eq!(bandage_bleed_factor(severity, Degree::Impossible), 1.0);
        }
    }
}
