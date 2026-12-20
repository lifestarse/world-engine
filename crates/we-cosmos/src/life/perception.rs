//! The perception filter between bodies (s03 3.35): which senses notice a target, what they
//! tell, and whether two species can signal each other.

use super::species::Species;
use super::tables::{Medium, Sense, Signal};
use std::collections::{BTreeMap, BTreeSet};

/// Senses by reach, metres.
pub type SenseMap = BTreeMap<Sense, f64>;
/// A set of senses.
pub type SenseSet = BTreeSet<Sense>;

/// Lighting factor of sight and light sense in the dark.
pub const DARK_FACTOR: f64 = 0.35;
/// Familiar individuals are known by smell, hearing or vibration only this close, m.
pub const FAMILIAR_RANGE_M: f64 = 4.0;

/// Reach factor of a sense in a medium (default 1).
pub fn medium_factor(m: Medium, s: Sense) -> f64 {
    match (m, s) {
        (Medium::Water, Sense::Sight) => 0.6,
        (Medium::Water, Sense::Hearing) => 1.5,
        (Medium::Water, Sense::Smell) => 1.2,
        (Medium::Water, Sense::Heat) => 0.3,
        (Medium::Water, Sense::Echolocation) => 1.3,
        (Medium::Air, Sense::Electroreception) => 0.0,
        _ => 1.0,
    }
}

/// Factor of a sense reaching across the water surface (default 0).
pub fn cross_medium_factor(s: Sense) -> f64 {
    match s {
        Sense::Sight | Sense::Light => 0.7,
        Sense::Hearing => 0.2,
        Sense::Vibration => 0.5,
        _ => 0.0,
    }
}

/// Effective reach of one sense, metres.
pub fn reach(sense: Sense, base: f64, medium: Medium, lit: bool, target_medium: Option<Medium>) -> f64 {
    let mut r = base * medium_factor(medium, sense);
    if target_medium.is_some_and(|t| t != medium) {
        r *= cross_medium_factor(sense);
    }
    if matches!(sense, Sense::Sight | Sense::Light) && !lit {
        r *= DARK_FACTOR;
    }
    r
}

/// Senses that notice a target at distance `d_m`.
pub fn detect(senses: &SenseMap, d_m: f64, medium: Medium, lit: bool, target_medium: Option<Medium>) -> SenseSet {
    senses
        .iter()
        .filter(|(s, base)| {
            let r = reach(**s, **base, medium, lit, target_medium);
            r > 0.0 && d_m <= r
        })
        .map(|(s, _)| *s)
        .collect()
}

/// (by_appearance, by_familiarity): sight, echo and electric senses tell what the target looks
/// like; smell, hearing and vibration know kin and acquaintances only up close.
pub fn recognizes(via: &SenseSet, d_m: f64) -> (bool, bool) {
    let by_appearance = via.iter().any(|s| matches!(s, Sense::Sight | Sense::Echolocation | Sense::Electroreception));
    let by_familiarity = d_m <= FAMILIAR_RANGE_M && via.iter().any(|s| matches!(s, Sense::Smell | Sense::Hearing | Sense::Vibration));
    (by_appearance, by_familiarity)
}

fn receives(rx: &Species, signals: &[Signal], d_m: f64, medium: Medium, lit: bool, tx_medium: Medium) -> bool {
    let noticed = detect(&rx.senses, d_m, medium, lit, Some(tx_medium));
    signals.iter().any(|s| noticed.contains(&s.sense()))
}

/// Each side must detect, through the sense that receives it, at least one signal of the other.
pub fn can_signal(a: &Species, b: &Species, d_m: f64, medium_a: Medium, medium_b: Medium, lit_a: bool, lit_b: bool) -> bool {
    receives(b, &a.comm, d_m, medium_b, lit_b, medium_a) && receives(a, &b.comm, d_m, medium_a, lit_a, medium_b)
}

/// Some signal of a is received by a sense b has, and vice versa (distance-free).
pub fn shared_channel(a: &Species, b: &Species) -> bool {
    a.comm.iter().any(|s| b.has(s.sense())) && b.comm.iter().any(|s| a.has(s.sense()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::life::species::{biocard, human, make_species, tests::earthlike};
    use crate::life::tables::{plan_row, BodyPlan};
    use we_core::id::WorldSeed;

    #[test]
    fn detection() {
        let h = human();
        let day = detect(&h.senses, 10.0, Medium::Air, true, None);
        assert_eq!(day.into_iter().collect::<Vec<_>>(), vec![Sense::Sight]);
        assert!(detect(&h.senses, 10.0, Medium::Air, false, None).is_empty(), "12 m * 0.35 in the dark");
        let near = detect(&h.senses, 1.5, Medium::Air, false, None);
        assert_eq!(near.len(), 3);
        // Under water sight shrinks and hearing grows.
        let wet = detect(&h.senses, 10.0, Medium::Water, true, None);
        assert_eq!(wet.into_iter().collect::<Vec<_>>(), vec![Sense::Hearing]);
        // Across the surface smell is lost.
        let across = detect(&h.senses, 1.5, Medium::Air, true, Some(Medium::Water));
        assert!(across.contains(&Sense::Sight) && across.contains(&Sense::Hearing) && !across.contains(&Sense::Smell));
        let mut m = SenseMap::new();
        m.insert(Sense::Electroreception, 9.0);
        assert!(detect(&m, 1.0, Medium::Air, true, None).is_empty());
        assert_eq!(detect(&m, 1.0, Medium::Water, true, None).len(), 1);
    }

    #[test]
    fn recognition_and_signals() {
        let h = human();
        let see: SenseSet = [Sense::Sight].into();
        let smell: SenseSet = [Sense::Smell].into();
        assert_eq!(recognizes(&see, 10.0), (true, false));
        assert_eq!(recognizes(&smell, 3.0), (false, true));
        assert_eq!(recognizes(&smell, 5.0), (false, false));
        assert!(shared_channel(&h, &h));
        assert!(can_signal(&h, &h, 6.0, Medium::Air, Medium::Air, false, false), "speech in the dark");
        assert!(!can_signal(&h, &h, 20.0, Medium::Air, Medium::Air, true, true));
        let card = biocard(&earthlike(1, 1));
        let plant = make_species(WorldSeed(1), 4, 0, 0, plan_row(BodyPlan::Plantlike), &card, false);
        // A plant speaks by scent and vibration; a human hears neither as a signal sense... but
        // smells: scent -> smell works one way; speech needs hearing the plant lacks.
        assert!(!shared_channel(&h, &plant));
        assert!(!can_signal(&h, &plant, 1.0, Medium::Air, Medium::Air, true, true));
    }
}
