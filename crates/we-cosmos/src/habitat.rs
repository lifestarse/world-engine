//! Life window of a planet from its far card (s02 3.8; Python sim/cosmos/habitat.py): when the
//! planet was born, when its biosphere and minds start and when life ends. No surface needed.

use serde::{Deserialize, Serialize};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{Domain, Stream};
use we_core::time::TIMELINE_END_YEARS;
use we_planet::{FarCard, Gas, Step};

/// Delay from moving bodies to minds.
pub const MINDS_START_DOMAIN: Domain = Domain("cosmos.habitat.minds_start");

pub const GYR: f64 = 1.0e9;
/// Liquid-water limit in flux_earth units (the same as the planet atmosphere model).
pub const RUNAWAY_FLUX: f64 = 1.107;
/// Minds no earlier than this, Gyr: the youngest star told with minds.
pub const MINDS_MIN_AGE_GYR: f64 = 1.5;
/// \[A\] Delay from the first bodies that move by themselves to minds: 0.5 + 2.5 u Gyr (the Earth: 0.6).
pub const MINDS_DELAY_GYR: (f64, f64) = (0.5, 3.0);
/// Least O2 for minds (the land-plants threshold), bar.
pub const MINDS_MIN_O2_BAR: f64 = 0.03;
/// Minds of a charted world appear this long before its snapshot, Gyr (300 000 years).
pub const FIRST_MINDS_BEFORE_GYR: f64 = 3.0e-4;

/// The life window; all values are timeline years.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeSpan {
    pub born: f64,
    /// The year the physical card corresponds to (born + star age).
    pub snapshot: f64,
    pub biosphere_from: Option<f64>,
    pub minds_from: Option<f64>,
    pub life_until: Option<f64>,
}

/// Age (Gyr) until which the planet keeps liquid water: the star brightens linearly with age
/// until the flux passes the runaway limit; never earlier than now, never later than the main
/// sequence.
pub fn habitable_until_gyr(far: &FarCard) -> f64 {
    let (age, tms, lum) = (
        far.star.age_gyr,
        far.star.main_sequence_gyr,
        far.star.luminosity_sun,
    );
    let (a, e) = (far.body.a_au, far.body.eccentricity);
    let base = lum * (1.0 + 0.4 * (1.0 - age / (0.457 * tms))).max(0.2); // luminosity at the reference age 0.457 tms
    let limit = RUNAWAY_FLUX * a * a * math::sqrt(1.0 - e * e);
    let need = base / limit;
    let reach = if need < 0.2 {
        tms
    } else {
        (1.0 + (1.0 - need) / 0.4) * 0.457 * tms
    };
    age.max(tms.min(reach))
}

/// [NEW] (s02 7.5) The exact inversion of the same brightening model: the luminosity at the
/// reference age is L / (1 + 0.4 (age / t* - 1)) and the flux reaches the runaway limit at
/// t / t* = 1 + (1 / need - 1) / 0.4, t* = 0.457 t_ms. The Python formula above is its first-order
/// form (need 0.5: first order 2.25 t*, exact 3.5 t*). The same clamps: never earlier than now,
/// never later than the main sequence; a brightening factor below 0.2 is held at 0.2.
pub fn habitable_until_gyr_exact(far: &FarCard) -> f64 {
    let (age, tms, lum) = (
        far.star.age_gyr,
        far.star.main_sequence_gyr,
        far.star.luminosity_sun,
    );
    let (a, e) = (far.body.a_au, far.body.eccentricity);
    let t_ref = 0.457 * tms;
    let base = lum / (1.0 + 0.4 * (age / t_ref - 1.0)).max(0.2);
    let limit = RUNAWAY_FLUX * a * a * math::sqrt(1.0 - e * e);
    let need = base / limit;
    let reach = if need < 0.2 {
        tms
    } else {
        (1.0 + (1.0 / need - 1.0) / 0.4) * t_ref
    };
    age.max(tms.min(reach))
}

/// [NEW] Flags of the life window (s02 7.5, 7.6). The default is the Python behaviour.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HabitatOptions {
    /// Use [`habitable_until_gyr_exact`] instead of the first-order formula.
    pub exact_until: bool,
}

/// The life window of a planet with the default (Python) options.
pub fn life_span(
    seed: WorldSeed,
    path: &[u64; 5],
    far: &FarCard,
    born: f64,
    charted: bool,
) -> LifeSpan {
    life_span_with(seed, path, far, born, charted, HabitatOptions::default())
}

/// The life window of a planet. `born` is the birth year of its system. Life begins when the history of the planet
/// ([`we_planet::Dawn`]) says so; minds need bodies that move by themselves, and time after them. `charted` marks a genesis
/// world: its minds are 300 000 years old at the snapshot, if its bodies are old enough for minds at all.
pub fn life_span_with(
    seed: WorldSeed,
    path: &[u64; 5],
    far: &FarCard,
    born: f64,
    charted: bool,
    opts: HabitatOptions,
) -> LifeSpan {
    let age = far.star.age_gyr;
    let snapshot = born + age * GYR;
    let dawn = &far.atmosphere.dawn;
    let Some(bio) = dawn.at(Step::Cells) else {
        return LifeSpan {
            born,
            snapshot,
            biosphere_from: None,
            minds_from: None,
            life_until: None,
        };
    };
    let hab = if opts.exact_until {
        habitable_until_gyr_exact(far)
    } else {
        habitable_until_gyr(far)
    };
    let until = TIMELINE_END_YEARS.min(born + hab * GYR);
    let (lo, hi) = MINDS_DELAY_GYR;
    let minds = dawn.at(Step::Movers).and_then(|movers| {
        if charted {
            let minds = age - FIRST_MINDS_BEFORE_GYR;
            (minds >= movers + lo).then_some(minds)
        } else {
            let u = Stream::root(seed).domain(MINDS_START_DOMAIN).unit(path);
            Some(MINDS_MIN_AGE_GYR.max(movers + lo + (hi - lo) * u))
        }
    });
    let minds = minds
        .filter(|m| far.atmosphere.partial(Gas::O2) >= MINDS_MIN_O2_BAR && born + m * GYR < until);
    LifeSpan {
        born,
        snapshot,
        biosphere_from: Some(born + bio * GYR),
        minds_from: minds.map(|m| born + m * GYR),
        life_until: Some(until),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_planet::{describe, PlanetOverrides};

    #[test]
    fn earth_window() {
        let far = describe(7, 1, &PlanetOverrides::earth()).unwrap();
        let w = life_span(WorldSeed(7), &[1, 2, 3, 4, 0], &far, 13.8e9 - 4.57e9, true);
        assert!((w.born - 9.23e9).abs() < 1.0 && (w.snapshot - 13.8e9).abs() < 1.0);
        assert!((w.biosphere_from.unwrap() - 9.83e9).abs() < 1.0);
        assert!((w.minds_from.unwrap() - 13.7997e9).abs() < 1.0);
        // The Sun's brightening ends Earth's liquid water about 1.1 Gyr from now (s02 3.8 vector 14.90e9).
        let until = w.life_until.unwrap();
        assert!((until - 14.902_873_990e9).abs() < 2.0e7, "{until}");
    }

    #[test]
    fn no_life_gives_two_dates_only() {
        let far = describe(
            7,
            1,
            &PlanetOverrides {
                photosynthesis: Some(false),
                a_au: Some(0.3),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        let w = life_span(WorldSeed(7), &[0; 5], &far, 5.0e9, false);
        assert_eq!(
            (w.biosphere_from, w.minds_from, w.life_until),
            (None, None, None)
        );
    }

    #[test]
    fn both_ways_to_the_end_of_water_agree_near_the_limit() {
        let far = describe(7, 1, &PlanetOverrides::earth()).unwrap();
        let (a, b) = (habitable_until_gyr(&far), habitable_until_gyr_exact(&far));
        assert!((a - b).abs() < 0.2, "{a} vs {b}");
    }
}
