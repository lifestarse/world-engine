//! Pain (s06 3.16, pain.py).

use crate::types::{PainBand, Wound};
use crate::util::clamp;
use serde::{Deserialize, Serialize};
use we_contracts::scales::WoundKind;
use we_core::scale::BodyPart;

/// NRS*10 by severity (owner).
pub const PAIN_BY_SEVERITY: [f64; 6] = [0.0, 20.0, 35.0, 55.0, 75.0, 90.0];
/// Tourniquet pain (Kragh 2008) and infection extra.
pub const TOURNIQUET_PAIN: f64 = 60.0;
pub const INFECTED_PAIN: f64 = 15.0;
/// Weights of state pains: cold hands, hangover, hunger level, thirst level, heat (20 x 1.2).
pub const W_COLD_HANDS: f64 = 30.0;
pub const W_HANGOVER: f64 = 30.0;
pub const W_HUNGER: f64 = 5.0;
pub const W_THIRST: f64 = 5.0;
pub const W_HEAT: f64 = 24.0;
/// Stress analgesia maximum (Butler & Finn 2009).
pub const STRESS_ANALGESIA_MAX: f64 = 0.5;

/// \[NEW\] Pain 0..1 of the body's pain (`Body::pain` is on 0..100; the scene, the senses, the body
/// signs and the observation bands work on 0..1). A number that is not finite is no pain.
pub fn pain01(body_pain: f64) -> f64 {
    if body_pain.is_finite() {
        (body_pain / 100.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Kind factor of wound pain.
pub fn kind_pain(k: WoundKind) -> f64 {
    match k {
        WoundKind::Blunt | WoundKind::Cut | WoundKind::Pierce => 1.0,
        WoundKind::Crush => 1.1,
        WoundKind::Burn => 1.2,
        WoundKind::Frost => 0.8,
    }
}

/// wound_pain = table[sev] kind (1 - progress) (+15 infected; at least 60 under tourniquet), 0..100.
pub fn wound_pain(w: &Wound) -> f64 {
    let mut p = PAIN_BY_SEVERITY[usize::from(w.severity.min(5))] * kind_pain(w.kind) * (1.0 - w.healed.clamp(0.0, 1.0));
    if w.infected {
        p += INFECTED_PAIN;
    }
    if w.tourniquet_s.is_some() {
        p = p.max(TOURNIQUET_PAIN);
    }
    clamp(p, 0.0, 100.0)
}

/// Body states that hurt.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PainStates {
    pub cold_hands: f64,
    pub hangover: f64,
    pub hunger_level: u8,
    /// Felt thirst level 0..5 (`NeedsView::felt_water_level`).
    pub thirst_level: u8,
    pub heat: f64,
}

/// Pain 0..100: 100 (1 - prod(1 - c/100)) * (1 - analgesia) * (1 - 0.5 arousal), rounded.
pub fn pain_level(wounds: &[Wound], s: &PainStates, analgesia: f64, arousal: f64) -> f64 {
    let mut cs: Vec<f64> = wounds.iter().map(wound_pain).collect();
    cs.push(W_COLD_HANDS * s.cold_hands.clamp(0.0, 1.0));
    cs.push(W_HANGOVER * s.hangover.clamp(0.0, 1.0));
    cs.push(W_HUNGER * f64::from(s.hunger_level.min(5)));
    cs.push(W_THIRST * f64::from(s.thirst_level.min(5)));
    cs.push(W_HEAT * s.heat.clamp(0.0, 1.0));
    let raw = 100.0 * (1.0 - cs.iter().fold(1.0, |a, c| a * (1.0 - c / 100.0)));
    clamp(raw * (1.0 - analgesia.clamp(0.0, 1.0)) * (1.0 - STRESS_ANALGESIA_MAX * arousal.clamp(0.0, 1.0)), 0.0, 100.0).round()
}

/// Bands (Serlin et al. 1995, Pain 61:277): nrs < 1 none, < 5 mild, < 7 moderate, else severe.
pub fn band(pain: f64) -> PainBand {
    let nrs = pain / 10.0;
    if nrs < 1.0 {
        PainBand::None
    } else if nrs < 5.0 {
        PainBand::Mild
    } else if nrs < 7.0 {
        PainBand::Moderate
    } else {
        PainBand::Severe
    }
}

/// Cognition multiplier by band. // [unverified]
pub fn cognition_mult(b: PainBand) -> f64 {
    match b {
        PainBand::None => 1.0,
        PainBand::Mild => 0.97,
        PainBand::Moderate => 0.9,
        PainBand::Severe => 0.75,
    }
}

/// pain_places: per part union of wound pains, sorted descending -> (part, band).
pub fn pain_places(wounds: &[Wound]) -> Vec<(BodyPart, PainBand)> {
    let mut rows: Vec<(BodyPart, f64)> = BodyPart::ALL
        .iter()
        .filter_map(|&p| {
            let ws: Vec<f64> = wounds.iter().filter(|w| w.part == p).map(wound_pain).collect();
            if ws.is_empty() {
                return None;
            }
            Some((p, 100.0 * (1.0 - ws.iter().fold(1.0, |a, c| a * (1.0 - c / 100.0)))))
        })
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    rows.into_iter().filter(|r| r.1 > 0.0).map(|(p, v)| (p, band(v))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_checks::ids::WoundId;
    use we_core::time::Instant;

    #[test]
    fn body_pain_on_the_unit_scale() {
        assert_eq!(pain01(50.0), 0.5);
        assert_eq!(pain01(250.0), 1.0);
        assert_eq!(pain01(-5.0), 0.0);
        assert_eq!(pain01(f64::NAN), 0.0);
    }

    #[test]
    fn pain_numbers() {
        let w = Wound::new(WoundId(1), BodyPart::Chest, WoundKind::Burn, 3, 0.0, Instant::ZERO);
        assert!((wound_pain(&w) - 66.0).abs() < 1e-9);
        let p = pain_level(std::slice::from_ref(&w), &PainStates::default(), 0.0, 0.0);
        assert_eq!(p, 66.0);
        assert_eq!(pain_level(std::slice::from_ref(&w), &PainStates::default(), 0.5, 0.0), 33.0);
        assert_eq!(pain_level(std::slice::from_ref(&w), &PainStates::default(), 0.0, 1.0), 33.0);
        assert_eq!(band(66.0), PainBand::Moderate);
        assert_eq!(band(5.0), PainBand::None);
        let mut t = w.clone();
        t.severity = 1;
        t.tourniquet_s = Some(1.0);
        assert_eq!(wound_pain(&t), 60.0);
        let places = pain_places(&[w, Wound::new(WoundId(2), BodyPart::LeftArm, WoundKind::Cut, 1, 0.0, Instant::ZERO)]);
        assert_eq!(places[0].0, BodyPart::Chest);
        assert_eq!(pain_level(&[], &PainStates { hunger_level: 5, ..PainStates::default() }, 0.0, 0.0), 25.0);
    }
}
