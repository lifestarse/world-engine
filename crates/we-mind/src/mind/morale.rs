//! Battlefield morale and fear (s07 3.4; Py mind/morale.py). All constants are [OWNER].
//!
//! Each perceived event gives a threat-to-life estimate p in 0..1; events combine as independent
//! probabilities. The output is a fear intensity 0..100 (three decimals) for the fear save and arousal.
//! Traits are passed explicitly (fixes s07 7.9). [NEW] 8.5: fear is stored lazily in the mind (`FearAnchor`).

use crate::config::MoraleConfig;
use crate::error::{MindError, MindResult};
use crate::mind::traits::{Trait, Traits};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::PersonId;
use we_core::math;

/// What was perceived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoraleEventKind {
    /// Lethality 0..1 from body harm.
    SelfWounded { lethality: f64 },
    /// Fallen own (of visible own).
    OwnFellNear { count: u32, of: Option<u32> },
    EnemyOutnumber { enemy: u32, own: u32 },
    EnemyRear,
    EnemyFlank,
    LeaderFell,
    LeaderFled,
    NeighborsFleeing { count: u32, of: Option<u32> },
    Cold,
    Water,
    Dark,
    Unknown,
    /// Shield or comrade cover: a multiplier, not a threat.
    Covered,
}

/// One event as perceived by one person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerceivedMoraleEvent {
    pub perceiver: PersonId,
    pub kind: MoraleEventKind,
}

fn clamp01(x: f64) -> f64 {
    if x.is_nan() {
        0.0
    } else {
        x.clamp(0.0, 1.0)
    }
}

/// round3.
pub fn round3(x: f64) -> f64 {
    math::round_to(x, 3)
}

/// Contagion of fleeing: share fleeing times Phi((conformity - 50) / 10).
pub fn contagion(n_fleeing: u32, conformity_t: u8, total: Option<u32>) -> f64 {
    let total = total.unwrap_or(n_fleeing);
    if total == 0 || n_fleeing == 0 {
        return 0.0;
    }
    clamp01(f64::from(n_fleeing.min(total)) / f64::from(total) * math::norm_cdf((f64::from(conformity_t) - 50.0) / 10.0))
}

/// Threat probability of one event.
pub fn event_p(kind: &MoraleEventKind, traits: &Traits, cfg: &MoraleConfig) -> f64 {
    match kind {
        MoraleEventKind::SelfWounded { lethality } => clamp01(*lethality),
        MoraleEventKind::OwnFellNear { count, of: Some(n) } => {
            if *count == 0 {
                0.0
            } else {
                clamp01(f64::from(*count) / f64::from((*n).max(*count)))
            }
        }
        MoraleEventKind::OwnFellNear { count, of: None } => 1.0 - math::powi(1.0 - cfg.own_fell_p, (*count).min(i32::MAX as u32) as i32),
        MoraleEventKind::EnemyOutnumber { enemy, own } => {
            let s = f64::from(*enemy) + f64::from(*own);
            if s > 0.0 {
                clamp01((f64::from(*enemy) - f64::from(*own)) / s)
            } else {
                0.0
            }
        }
        MoraleEventKind::NeighborsFleeing { count, of } => contagion(*count, traits.get(Trait::Conformity), *of),
        MoraleEventKind::Covered => 0.0,
        MoraleEventKind::EnemyRear => cfg.enemy_rear,
        MoraleEventKind::EnemyFlank => cfg.enemy_flank,
        MoraleEventKind::LeaderFell => cfg.leader_fell,
        MoraleEventKind::LeaderFled => cfg.leader_fled,
        MoraleEventKind::Cold => cfg.cold,
        MoraleEventKind::Water => cfg.water,
        MoraleEventKind::Dark => cfg.dark,
        MoraleEventKind::Unknown => cfg.unknown,
    }
}

/// threat = 1 - prod(1 - p_i).
pub fn threat(events: &[PerceivedMoraleEvent], traits: &Traits, cfg: &MoraleConfig) -> f64 {
    1.0 - events.iter().map(|e| 1.0 - event_p(&e.kind, traits, cfg)).product::<f64>()
}

/// Fear intensity 0..100 of `actor` from what it perceived.
pub fn fear_intensity(actor: PersonId, events: &[PerceivedMoraleEvent], traits: &Traits, stress: i16, cohesion: f64, cfg: &MoraleConfig) -> MindResult<f64> {
    if events.iter().any(|e| e.perceiver != actor) {
        return Err(MindError::PerceiverMismatch);
    }
    let threats: Vec<PerceivedMoraleEvent> = events.iter().filter(|e| e.kind != MoraleEventKind::Covered).cloned().collect();
    let covered = events.iter().any(|e| e.kind == MoraleEventKind::Covered);
    let base = 100.0 * threat(&threats, traits, cfg);
    let mut shifted = base + cfg.panic_shift * traits.z(Trait::Panic) - cfg.bravery_shift * traits.z(Trait::Bravery) + cfg.stress_shift * clamp01(f64::from(stress) / 1000.0);
    if covered {
        shifted *= 1.0 - cfg.cover_share;
    }
    shifted *= 1.0 - cfg.cohesion_damp * clamp01(cohesion);
    Ok(round3(shifted.clamp(0.0, 100.0)))
}

/// calm(intensity, minutes) = intensity * 0.5^(minutes / 10).
pub fn calm(intensity: f64, minutes: i64, cfg: &MoraleConfig) -> f64 {
    if minutes <= 0 {
        return intensity;
    }
    round3(intensity * math::powf(0.5, minutes as f64 / cfg.fear_half_min))
}

/// A hearer of a rally call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hearer {
    pub who: PersonId,
    pub heard: bool,
    pub understood: bool,
    /// Trust of the hearer in the leader, -100..100.
    pub trust: i32,
}

/// Fear change of each hearer from the leader's rally (degree = the leader's check degree).
pub fn rally(leader: PersonId, hearers: &[Hearer], degree: i8, cfg: &MoraleConfig) -> BTreeMap<PersonId, f64> {
    let mut out = BTreeMap::new();
    let k = f64::from(degree.clamp(0, 3)) / 3.0;
    for h in hearers {
        if h.who == leader {
            continue;
        }
        let v = if degree <= 0 || !(h.heard && h.understood) { 0.0 } else { -round3(cfg.rally_max * k * f64::from(h.trust.clamp(-100, 100) + 100) / 200.0) };
        out.insert(h.who, v);
    }
    out
}

/// [NEW] Stored fear: value at minute m, decaying with FEAR_HALF_MIN.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FearAnchor {
    pub m: i64,
    pub v: f64,
}

impl FearAnchor {
    /// Fear at now (pure).
    pub fn at(&self, now: i64, cfg: &MoraleConfig) -> f64 {
        calm(self.v, now - self.m, cfg)
    }
    /// Fear after a new appraisal: the stronger of the decayed fear and the new intensity.
    pub fn raise(&self, now: i64, intensity: f64, cfg: &MoraleConfig) -> FearAnchor {
        FearAnchor { m: now, v: self.at(now, cfg).max(intensity.clamp(0.0, 100.0)) }
    }
    /// Fear after a rally change (negative delta calms).
    pub fn add(&self, now: i64, delta: f64, cfg: &MoraleConfig) -> FearAnchor {
        FearAnchor { m: now, v: round3((self.at(now, cfg) + delta).clamp(0.0, 100.0)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: PersonId = PersonId(1);

    fn ev(k: MoraleEventKind) -> PerceivedMoraleEvent {
        PerceivedMoraleEvent { perceiver: P, kind: k }
    }

    #[test]
    fn spec_values() {
        let c = MoraleConfig::default();
        let t = Traits::default();
        assert_eq!(fear_intensity(P, &[ev(MoraleEventKind::SelfWounded { lethality: 0.1 })], &t, 0, 0.0, &c).unwrap(), 10.0);
        let two = [ev(MoraleEventKind::SelfWounded { lethality: 0.5 }), ev(MoraleEventKind::SelfWounded { lethality: 0.5 })];
        assert_eq!(fear_intensity(P, &two, &t, 0, 0.0, &c).unwrap(), 75.0);
        assert_eq!(event_p(&MoraleEventKind::EnemyOutnumber { enemy: 5, own: 10 }, &t, &c), 0.0);
        assert_eq!(event_p(&MoraleEventKind::EnemyOutnumber { enemy: 30, own: 10 }, &t, &c), 0.5);
        assert_eq!(contagion(5, 50, Some(5)), 0.5);
        assert_eq!(calm(40.0, 10, &c), 20.0);
        let h = |heard, understood| Hearer { who: PersonId(2), heard, understood, trust: 100 };
        assert_eq!(rally(P, &[h(true, true)], 3, &c)[&PersonId(2)], -25.0);
        assert_eq!(rally(P, &[h(true, false)], 3, &c)[&PersonId(2)], 0.0);
        assert_eq!(rally(P, &[h(true, true)], 0, &c)[&PersonId(2)], 0.0);
        let other = PerceivedMoraleEvent { perceiver: PersonId(9), kind: MoraleEventKind::Dark };
        assert!(fear_intensity(P, &[other], &t, 0, 0.0, &c).is_err());
        let one = [ev(MoraleEventKind::SelfWounded { lethality: 0.3 })];
        let base = fear_intensity(P, &one, &t, 0, 0.0, &c).unwrap();
        assert!(fear_intensity(P, &one, &t.with(Trait::Panic, 70), 0, 0.0, &c).unwrap() > base);
        assert!(fear_intensity(P, &one, &t, 0, 1.0, &c).unwrap() < base);
        let cov = [ev(MoraleEventKind::SelfWounded { lethality: 0.3 }), ev(MoraleEventKind::Covered)];
        assert!(fear_intensity(P, &cov, &t, 0, 0.0, &c).unwrap() < base);
    }

    #[test]
    fn fear_anchor() {
        let c = MoraleConfig::default();
        let f = FearAnchor::default().raise(0, 40.0, &c);
        assert_eq!(f.at(10, &c), 20.0);
        let g = f.raise(10, 10.0, &c);
        assert_eq!(g.v, 20.0);
        assert_eq!(g.add(10, -25.0, &c).v, 0.0);
    }
}
