//! Arousal and fear (s06 3.17, arousal.py) and threat intensity from facts (s06 3.18, threat.py) with
//! \[NEW\] 8.7 defaults for social threat kinds.

use crate::bleeding::wound_lethality;
use crate::injury::expected_strike_wounds;
use crate::params::BodyParams;
use crate::types::{FearState, HeadPos, Wound};
use crate::util::{clamp01, ramp};
use serde::{Deserialize, Serialize};
use we_checks::body_ref::Body;
use we_checks::combat::{ArmorLayer, Weapon};
use we_core::math;

/// Fear state with expiry (body-clock seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fear {
    pub state: FearState,
    pub until_s: f64,
}

impl Default for Fear {
    fn default() -> Self {
        Fear { state: FearState::Steady, until_s: 0.0 }
    }
}

/// Arousal state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Arousal {
    /// 0..1.
    pub level: f64,
    pub fear: Fear,
}

fn fear_rank(f: FearState) -> u8 {
    match f {
        FearState::Steady => 0,
        FearState::Shaken => 1,
        FearState::Panic => 2,
    }
}

impl Arousal {
    /// Lower bound of the level by fear state.
    pub fn floor(&self, p: &BodyParams) -> f64 {
        p.cfg.arousal_fear_level.get(&self.fear.state).copied().unwrap_or(0.0)
    }
    /// step_arousal(intensity 0..100, dt) at body time now_s (end of the step).
    pub fn step(&mut self, intensity: f64, dt: f64, now_s: f64, p: &BodyParams) {
        if dt <= 0.0 {
            return;
        }
        let target = (intensity / 100.0).clamp(0.0, 1.0);
        let tau = if target > self.level { p.cfg.arousal_rise_tau_s } else { 180.0 / core::f64::consts::LN_2 };
        self.level = target + (self.level - target) * math::exp(-dt / tau);
        if self.fear.state != FearState::Steady && now_s >= self.fear.until_s {
            self.fear = Fear::default();
        }
        self.level = self.level.max(self.floor(p)).clamp(0.0, 1.0);
    }
    /// apply_fear: a heavier unexpired fear is not replaced by a lighter one; level raised to the floor.
    pub fn apply_fear(&mut self, state: FearState, now_s: f64, p: &BodyParams) {
        let active = self.fear.state != FearState::Steady && now_s < self.fear.until_s;
        if active && fear_rank(self.fear.state) > fear_rank(state) {
            return;
        }
        if state == FearState::Steady {
            if !active {
                self.fear = Fear::default();
            }
            return;
        }
        let secs = p.cfg.arousal_fear_seconds.get(&state).copied().unwrap_or(0.0);
        self.fear = Fear { state, until_s: now_s + secs };
        self.level = self.level.max(self.floor(p)).clamp(0.0, 1.0);
    }
    pub fn hr_bpm(&self, p: &BodyParams) -> f64 {
        p.cfg.arousal_hr_rest + self.level * (p.cfg.arousal_hr_peak - p.cfg.arousal_hr_rest)
    }
    /// fine_motor: hr <= 145 ramp(115..145 -> 1..0.6); else ramp(145..175 -> 0.6..0.3).
    pub fn fine_motor(&self, p: &BodyParams) -> f64 {
        let hr = self.hr_bpm(p);
        let (a, b) = p.cfg.arousal_fine_at;
        if hr <= 145.0 {
            ramp(hr, 115.0, 145.0, 1.0, a)
        } else {
            ramp(hr, 145.0, 175.0, a, b)
        }
    }
    /// vision cone = hearing = ramp(hr, 145..175 -> 1..0.3).
    pub fn vision_cone(&self, p: &BodyParams) -> f64 {
        ramp(self.hr_bpm(p), 145.0, 175.0, 1.0, p.cfg.arousal_sense_at_tunnel)
    }
    pub fn hearing(&self, p: &BodyParams) -> f64 {
        self.vision_cone(p)
    }
    /// cognition = 1 if level <= 0.4 else max(0, 1 - (level - 0.4)^2) (Yerkes-Dodson shape).
    pub fn cognition(&self, p: &BodyParams) -> f64 {
        let opt = p.cfg.arousal_yd_opt;
        if self.level <= opt {
            1.0
        } else {
            (1.0 - p.cfg.arousal_yd_k * (self.level - opt) * (self.level - opt)).max(0.0)
        }
    }
    /// speech = 1 - 0.5 max(0, (level - 0.5)/0.5).
    pub fn speech(&self, p: &BodyParams) -> f64 {
        let from = p.cfg.arousal_speech_from;
        1.0 - p.cfg.arousal_speech_drop * ((self.level - from) / (1.0 - from)).max(0.0)
    }
    /// tremor = max(0, (level - 0.6)/0.4).
    pub fn tremor(&self, p: &BodyParams) -> f64 {
        let from = p.cfg.arousal_tremor_from;
        ((self.level - from) / (1.0 - from)).max(0.0)
    }
    /// Ventilation added, L/min.
    pub fn vent_add(&self, p: &BodyParams) -> f64 {
        p.cfg.arousal_vent_add_max * self.level
    }
}

/// A threat as facts (s06 3.18) or a social kind (8.7).
#[derive(Clone, Debug, PartialEq)]
pub enum ThreatKind<'a> {
    /// A received wound.
    Strike(&'a Wound),
    /// A weapon aimed (p_hit, weapon, speed, armour of the target).
    WeaponAimed { p_hit: f64, weapon: &'a Weapon, speed_m_s: f64, armor: &'a [ArmorLayer] },
    /// Fire: %TBSA exposed (baux index age + tbsa).
    Fire { tbsa_pct: f64 },
    /// Water: own head position.
    Water { head: HeadPos },
    AttackNear,
    AllyDown,
    AlliesFlee,
    Cornered,
    ShoutAt,
}

/// Threat intensity 0..100 = 100 x probability of death / grave outcome.
pub fn threat_level(kind: &ThreatKind<'_>, body: &Body, blood_volume_l: f64, p: &BodyParams) -> f64 {
    let t = &p.threats;
    let v = match kind {
        ThreatKind::Strike(w) => 100.0 * wound_lethality(w, blood_volume_l),
        ThreatKind::WeaponAimed { p_hit, weapon, speed_m_s, armor } => {
            let leth: f64 = expected_strike_wounds(weapon, *speed_m_s, body, armor).iter().map(|(pp, ws)| pp * wound_lethality(&ws.to_wound(), blood_volume_l)).sum();
            100.0 * clamp01(*p_hit) * leth
        }
        ThreatKind::Fire { tbsa_pct } => (body.age_years + tbsa_pct).min(100.0),
        ThreatKind::Water { head } => {
            if *head == HeadPos::Above {
                0.0
            } else {
                10.0
            }
        }
        ThreatKind::AttackNear => t.attack_near,
        ThreatKind::AllyDown => t.ally_down,
        ThreatKind::AlliesFlee => t.allies_flee,
        ThreatKind::Cornered => t.cornered,
        ThreatKind::ShoutAt => t.shout_at,
    };
    v.clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arousal_dynamics() {
        let p = BodyParams::default();
        let mut a = Arousal::default();
        a.step(100.0, 5.0, 5.0, &p);
        assert!((a.level - (1.0 - math::exp(-1.0))).abs() < 1e-12);
        // decay composes
        let mut x = Arousal { level: 0.9, ..Arousal::default() };
        let mut y = x.clone();
        x.step(0.0, 60.0, 60.0, &p);
        y.step(0.0, 30.0, 30.0, &p);
        y.step(0.0, 30.0, 60.0, &p);
        assert!((x.level - y.level).abs() < 1e-12);
        assert!((Arousal { level: 0.0, ..Arousal::default() }.hr_bpm(&p) - 70.0).abs() < 1e-12);
        let hi = Arousal { level: 1.0, ..Arousal::default() };
        assert!((hi.fine_motor(&p) - 0.3).abs() < 1e-12);
        assert!((hi.vision_cone(&p) - 0.3).abs() < 1e-12);
        assert!((hi.cognition(&p) - 0.64).abs() < 1e-12);
        assert!((hi.speech(&p) - 0.5).abs() < 1e-12);
        assert!((hi.tremor(&p) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn fear_rules() {
        let p = BodyParams::default();
        let mut a = Arousal::default();
        a.apply_fear(FearState::Panic, 0.0, &p);
        assert!(a.level >= 0.9);
        a.apply_fear(FearState::Shaken, 10.0, &p);
        assert_eq!(a.fear.state, FearState::Panic, "lighter fear does not replace a heavier one");
        a.step(0.0, 200.0, 200.0, &p);
        assert_eq!(a.fear.state, FearState::Steady);
    }

    #[test]
    fn threats() {
        let p = BodyParams::default();
        let b = Body::reference(30.0).unwrap();
        assert_eq!(threat_level(&ThreatKind::Water { head: HeadPos::Under }, &b, 5.0, &p), 10.0);
        assert_eq!(threat_level(&ThreatKind::Fire { tbsa_pct: 90.0 }, &b, 5.0, &p), 100.0);
        assert_eq!(threat_level(&ThreatKind::Cornered, &b, 5.0, &p), 35.0);
        let cat = we_checks::combat::Catalog::standard();
        let sword = cat.weapon("sword").unwrap();
        let t = threat_level(&ThreatKind::WeaponAimed { p_hit: 0.5, weapon: sword, speed_m_s: sword.speed_m_s, armor: &[] }, &b, 5.0, &p);
        assert!(t > 0.0 && t <= 50.0);
    }
}
