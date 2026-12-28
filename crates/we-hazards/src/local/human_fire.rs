//! Household fires (s10 3.9; fix 9.1: lighting hours are counted).

use super::types::{HazardEvent, HazardKind, WorldDay};
use serde::{Deserialize, Serialize};
use we_checks::{DiceSource, RollKey};
use we_contracts::genesis::TechTier;
use we_core::id::PlaceId;
use we_core::math::exp;

/// US home structure fires per year (NFPA 2017-2021) [unverified].
pub const US_HOME_FIRES: f64 = 343_000.0;
/// US households.
pub const US_HOUSEHOLDS: f64 = 128e6;
/// Share started by cooking [unverified].
pub const COOKING_SHARE: f64 = 0.49;
/// Hours of cooking per 24 h (ATUS) [unverified].
pub const COOK_HOURS: f64 = 1.0;
/// Fires per open-flame hour, about 3.595e-6.
pub const FIRE_PER_FLAME_HOUR: f64 =
    US_HOME_FIRES / US_HOUSEHOLDS * COOKING_SHARE / (365.25 * COOK_HOURS);
/// People of a US household: 329 million in 128 million households \[unverified\].
const US_HOUSEHOLD_PEOPLE: f64 = 329e6 / US_HOUSEHOLDS;
/// Share of the day people spend in their residence (Klepeis et al. 2001, NHAPS) \[unverified\].
const AT_HOME_SHARE: f64 = 0.687;
/// Civilian deaths in US home structure fires per year (NFPA 2017-2021) \[unverified\].
pub const US_HOME_FIRE_DEATHS: f64 = 2_620.0;
/// Chance that a person who is inside a home when it catches fire dies in the fire, about 0.0043: deaths per fire over
/// the people who are at home then. The one figure for the death roll and for the fear of every home fire.
pub const HOME_FIRE_DEATH_P: f64 =
    US_HOME_FIRE_DEATHS / US_HOME_FIRES / (US_HOUSEHOLD_PEOPLE * AT_HOME_SHARE);
/// Heating needed below this temperature, C.
pub const HEAT_BELOW_C: f64 = 15.5;
/// Civil twilight: darker than this needs a light.
pub const DARK_SUN_DEG: f64 = -6.0;
/// [NEW] Waking window of a household, hour of a day of 24 hours [start, end); a day of another length keeps
/// the shares.
pub const AWAKE_HOURS: (usize, usize) = (6, 22);

/// Heat source of an era.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heat {
    Hearth,
    Stove,
    Range,
    None,
}

/// Light source of an era.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Light {
    OilLamp,
    Candle,
    Kerosene,
    None,
}

pub fn heat_of(t: TechTier) -> Heat {
    match t {
        TechTier::Neolithic | TechTier::Bronze | TechTier::Iron => Heat::Hearth,
        TechTier::Medieval | TechTier::EarlyModern => Heat::Stove,
        TechTier::Industrial => Heat::Range,
        TechTier::Modern => Heat::None,
    }
}

pub fn light_of(t: TechTier) -> Light {
    match t {
        TechTier::Neolithic | TechTier::Bronze | TechTier::Iron => Light::OilLamp,
        TechTier::Medieval | TechTier::EarlyModern => Light::Candle,
        TechTier::Industrial => Light::Kerosene,
        TechTier::Modern => Light::None,
    }
}

/// Hours of cooking over a flame in a local day of `day_min` minutes: people eat by the clock of their body.
pub fn cook_hours(day_min: i64) -> f64 {
    COOK_HOURS * day_min as f64 / 1440.0
}

/// Hours with an open flame in a household day.
pub fn flame_hours(tech: TechTier, temps_c: &[f64], dark_awake_h: f64, cook_h: f64) -> f64 {
    let mut h = cook_h.max(0.0);
    if heat_of(tech) != Heat::None {
        let cold = temps_c.iter().filter(|t| **t < HEAT_BELOW_C).count() as f64;
        h = h.max(cold);
    }
    if light_of(tech) != Light::None {
        h += dark_awake_h.max(0.0);
    }
    h
}

/// [NEW] (s10 9.1) Awake hours in the dark: hours of day inside AWAKE_HOURS, stretched to the length of
/// the day, with the sun below -6 deg. `sun_deg[h]` is the sun elevation at hour h of the day, one per hour.
pub fn dark_awake_hours(sun_deg: &[f64]) -> f64 {
    let len = sun_deg.len();
    let awake = |h: usize| (AWAKE_HOURS.0 * len..AWAKE_HOURS.1 * len).contains(&(24 * h));
    sun_deg
        .iter()
        .enumerate()
        .filter(|(h, s)| awake(*h) && s.is_finite() && **s < DARK_SUN_DEG)
        .count() as f64
}

/// Probability that a household has a fire today.
pub fn house_fire_p_day(tech: TechTier, temps_c: &[f64], dark_awake_h: f64, cook_h: f64) -> f64 {
    1.0 - exp(-FIRE_PER_FLAME_HOUR * flame_hours(tech, temps_c, dark_awake_h, cook_h))
}

/// A home and the room where its fire burns (kitchen, else the first room).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Hearth {
    pub home: PlaceId,
    pub place: PlaceId,
}

/// One roll per home.
pub fn house_fires(
    day: WorldDay,
    homes: &[Hearth],
    p_day: f64,
    day_min: i64,
    dice: &DiceSource,
) -> Vec<HazardEvent> {
    let mut out = Vec::new();
    let mut sorted = homes.to_vec();
    sorted.sort();
    sorted.dedup_by_key(|h| h.home);
    for h in sorted {
        if dice.unit(&RollKey::new(("house_fire", day, h.home))) < p_day {
            let minute = (dice.unit(&RollKey::new(("house_fire_m", day, h.home))) * day_min as f64)
                .floor() as i64;
            out.push(HazardEvent {
                id: format!("house_fire.d{day}.{}", h.home),
                day,
                minute,
                dur_min: 60,
                near: true,
                start: day * day_min + minute,
                data: HazardKind::HouseFire { place: h.place },
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_and_eras() {
        assert!((FIRE_PER_FLAME_HOUR - 3.595e-6).abs() < 1e-9);
        let cold = [5.0; 24];
        assert_eq!(flame_hours(TechTier::Iron, &cold, 3.0, 1.0), 27.0);
        assert_eq!(flame_hours(TechTier::Modern, &cold, 3.0, 1.0), 1.0);
        assert!(
            house_fire_p_day(TechTier::Iron, &cold, 3.0, 1.0)
                > house_fire_p_day(TechTier::Iron, &cold, 0.0, 1.0)
        );
        let mut sun = vec![-20.0; 24];
        for s in sun.iter_mut().take(18).skip(8) {
            *s = 20.0;
        }
        assert_eq!(dark_awake_hours(&sun), 6.0);
        // a day twice as long with the sun up for the same share of it: twice the dark waking hours
        let long: Vec<f64> = sun.iter().flat_map(|s| [*s, *s]).collect();
        assert_eq!(dark_awake_hours(&long), 12.0);
        // a dark day of 12 hours: awake from hour 3 to hour 11
        assert_eq!(dark_awake_hours(&[-20.0; 12]), 8.0);
    }

    #[test]
    fn cooking_goes_by_the_length_of_the_day() {
        assert_eq!(
            (cook_hours(1440), cook_hours(2880), cook_hours(720)),
            (COOK_HOURS, 2.0 * COOK_HOURS, 0.5 * COOK_HOURS)
        );
        // a home that only cooks: 3.595e-6 in a day of 24 hours, twice that in one of 48
        let p = |day_min: i64| house_fire_p_day(TechTier::Modern, &[], 0.0, cook_hours(day_min));
        assert!((p(1440) - 3.595e-6).abs() < 1e-9 && (p(2880) - 2.0 * p(1440)).abs() < 1e-10);
        assert!(
            (HOME_FIRE_DEATH_P - 0.00433).abs() < 1e-5,
            "{HOME_FIRE_DEATH_P}"
        );
    }

    #[test]
    fn fires_follow_probability() {
        let dice = DiceSource::new(we_core::id::WorldSeed(3), we_checks::DiceScope::Hazard);
        let homes: Vec<Hearth> = (0..2000)
            .map(|i| Hearth {
                home: PlaceId(i),
                place: PlaceId(10_000 + i),
            })
            .collect();
        let ev = house_fires(5, &homes, 0.05, 1440, &dice);
        assert!((ev.len() as f64 - 100.0).abs() < 40.0, "{}", ev.len());
        assert_eq!(ev, house_fires(5, &homes, 0.05, 1440, &dice));
        assert!(house_fires(5, &homes, 0.0, 1440, &dice).is_empty());
    }
}
