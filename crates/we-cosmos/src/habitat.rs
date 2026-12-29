//! Life window of a planet from its far card (s02 3.8; Python sim/cosmos/habitat.py): when the
//! planet was born, when its biosphere and minds start and when life ends. No surface needed.

use serde::{Deserialize, Serialize};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{Domain, Stream};
use we_core::time::TIMELINE_END_YEARS;
use we_planet::{FarCard, Gas};

/// Start of the biosphere inside the star's age.
pub const LIFE_START_DOMAIN: Domain = Domain("cosmos.habitat.life_start");
/// Delay from biosphere to minds.
pub const MINDS_START_DOMAIN: Domain = Domain("cosmos.habitat.minds_start");

pub const GYR: f64 = 1.0e9;
/// Liquid-water limit in flux_earth units (the same as the planet atmosphere model).
pub const RUNAWAY_FLUX: f64 = 1.107;
/// No life earlier than this after formation, Gyr.
pub const LIFE_DELAY_GYR: f64 = 0.4;
/// E-folding time of abiogenesis after the delay, Gyr.
pub const LIFE_SCALE_GYR: f64 = 0.6;
/// Minds no earlier than this (oxygen rises no earlier than about 1 Gyr), Gyr.
pub const MINDS_MIN_AGE_GYR: f64 = 1.5;
/// Delay from biosphere to minds: 0.5 + 2.5 u Gyr.
pub const MINDS_DELAY_GYR: (f64, f64) = (0.5, 3.0);
/// Least O2 for minds (the land-plants threshold), bar.
pub const MINDS_MIN_O2_BAR: f64 = 0.03;
/// Biosphere age of a charted (genesis) world, Gyr.
pub const FIRST_BIO_AGE_GYR: f64 = 0.8;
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
    /// Never start a biosphere before [`LIFE_DELAY_GYR`] (see [`bio_age_gyr_clamped`]).
    pub clamp_life_delay: bool,
}

/// Age of the biosphere start, Gyr: a shifted exponential truncated at the star's age.
/// For a planet younger than the delay that nevertheless has life the start is uniform in its
/// age (the Python rule). s02 7.6 calls this harmless because the atmosphere model would give
/// no life that early; it does give life to a young Earth twin, so the rule is harmless here only
/// because every host star of this crate is older than the delay. The flag
/// `HabitatOptions::clamp_life_delay` selects [`bio_age_gyr_clamped`].
pub fn bio_age_gyr(u: f64, age_gyr: f64) -> f64 {
    if age_gyr <= LIFE_DELAY_GYR {
        return age_gyr * u;
    }
    let tail = 1.0 - math::exp(-(age_gyr - LIFE_DELAY_GYR) / LIFE_SCALE_GYR);
    age_gyr.min(LIFE_DELAY_GYR - LIFE_SCALE_GYR * math::ln(1.0 - u * tail))
}

/// [NEW] (s02 7.6, flag `clamp_life_delay`) The biosphere start with the delay enforced: a
/// planet younger than the delay that has life anyway starts it at the delay (after its
/// snapshot), never earlier. Older planets are unchanged.
pub fn bio_age_gyr_clamped(u: f64, age_gyr: f64) -> f64 {
    if age_gyr <= LIFE_DELAY_GYR {
        return LIFE_DELAY_GYR;
    }
    bio_age_gyr(u, age_gyr)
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

/// The life window of a planet. `born` is the birth year of its system; `charted` marks a
/// genesis world, whose biosphere is 0.8 Gyr old and whose minds are 300 000 years old at the
/// snapshot (the generic first-life rule). s02 3.8 sets bio = 0.8 for the first world; it is
/// clamped to the star's age here so a young host never gets a biosphere older than itself.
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
    if !far.atmosphere.life {
        return LifeSpan {
            born,
            snapshot,
            biosphere_from: None,
            minds_from: None,
            life_until: None,
        };
    }
    let hab = if opts.exact_until {
        habitable_until_gyr_exact(far)
    } else {
        habitable_until_gyr(far)
    };
    let until = TIMELINE_END_YEARS.min(born + hab * GYR);
    let (bio, minds) = if charted {
        let bio = FIRST_BIO_AGE_GYR.min(age);
        (bio, (age - FIRST_MINDS_BEFORE_GYR).max(bio))
    } else {
        let u = Stream::root(seed).domain(LIFE_START_DOMAIN).unit(path);
        let bio = if opts.clamp_life_delay {
            bio_age_gyr_clamped(u, age)
        } else {
            bio_age_gyr(u, age)
        };
        let (lo, hi) = MINDS_DELAY_GYR;
        let u = Stream::root(seed).domain(MINDS_START_DOMAIN).unit(path);
        (bio, MINDS_MIN_AGE_GYR.max(bio + lo + (hi - lo) * u))
    };
    let has_minds =
        far.atmosphere.partial(Gas::O2) >= MINDS_MIN_O2_BAR && born + minds * GYR < until;
    LifeSpan {
        born,
        snapshot,
        biosphere_from: Some(born + bio * GYR),
        minds_from: has_minds.then_some(born + minds * GYR),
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
        assert!((w.biosphere_from.unwrap() - 10.03e9).abs() < 1.0);
        assert!((w.minds_from.unwrap() - 13.7997e9).abs() < 1.0);
        // The Sun's brightening ends Earth's liquid water about 1.1 Gyr from now (s02 3.8 vector 14.90e9).
        let until = w.life_until.unwrap();
        assert!((until - 14.902_873_990e9).abs() < 2.0e7, "{until}");
        assert!(
            w.biosphere_from < w.minds_from
                && w.minds_from.unwrap() < w.snapshot
                && w.snapshot < until
        );
    }

    #[test]
    fn pieces() {
        assert_eq!(bio_age_gyr(0.5, 0.2), 0.1);
        for k in 0..=20 {
            let u = k as f64 / 20.0 * 0.999;
            let b = bio_age_gyr(u, 5.0);
            assert!((LIFE_DELAY_GYR..=5.0).contains(&b));
            assert!(bio_age_gyr(u, 0.9) <= 0.9);
        }
        assert!(bio_age_gyr(0.9, 5.0) > bio_age_gyr(0.1, 5.0));
        // No life: nothing but the two dates.
        let far = describe(
            7,
            1,
            &PlanetOverrides {
                photosynthesis: Some(false),
                a_au: Some(30.0),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        assert!(!far.atmosphere.life);
        let w = life_span(WorldSeed(7), &[0; 5], &far, 5.0e9, false);
        assert_eq!(
            (w.biosphere_from, w.minds_from, w.life_until),
            (None, None, None)
        );
        assert_eq!(w.snapshot, 5.0e9 + 4.57e9);
    }

    #[test]
    fn exact_inversion_and_delay_clamp() {
        let far = describe(7, 1, &PlanetOverrides::earth()).unwrap();
        // Near need = 1 both forms agree closely; the exact one is never earlier for need < 1.
        let (a, b) = (habitable_until_gyr(&far), habitable_until_gyr_exact(&far));
        assert!((a - b).abs() < 0.2, "{a} vs {b}");
        // s02 7.5 example: need 0.5 -> first order 2.25 t*, exact 3.5 t* (before the t_ms clamp).
        let need: f64 = 0.5;
        assert!(((1.0 + (1.0 - need) / 0.4) - 2.25).abs() < 1e-12);
        assert!(((1.0 + (1.0 / need - 1.0) / 0.4) - 3.5).abs() < 1e-12);
        let far_out = describe(
            7,
            1,
            &PlanetOverrides {
                a_au: Some(1.3),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        assert!(habitable_until_gyr_exact(&far_out) >= habitable_until_gyr(&far_out) - 1e-9);
        assert!(habitable_until_gyr_exact(&far_out) <= far_out.star.main_sequence_gyr + 1e-9);
        let w = life_span_with(
            WorldSeed(7),
            &[1, 2, 3, 4, 0],
            &far,
            9.23e9,
            false,
            HabitatOptions {
                exact_until: true,
                clamp_life_delay: false,
            },
        );
        assert_eq!(w.life_until, Some(1.0e13f64.min(9.23e9 + b * GYR)));
        // s02 7.6 clamp.
        assert_eq!(bio_age_gyr_clamped(0.5, 0.2), LIFE_DELAY_GYR);
        assert_eq!(bio_age_gyr_clamped(0.3, 5.0), bio_age_gyr(0.3, 5.0));
        // The charted first world: bio = 0.8 (s02 3.8), clamped to a younger star's age.
        let young = describe(
            7,
            1,
            &PlanetOverrides {
                age_gyr: Some(0.6),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        if young.atmosphere.life {
            let w = life_span(WorldSeed(7), &[0; 5], &young, 1.0e9, true);
            assert_eq!(w.biosphere_from, Some(1.0e9 + 0.6 * GYR));
        }
    }

    #[test]
    fn life_before_the_delay() {
        // s02 7.6 guessed the atmosphere model never gives life that early. It does (an Earth
        // twin aged 0.01 Gyr has life), so the unclamped rule can put a biosphere before the
        // delay; it stays harmless in this crate only because every host is older than the delay
        // (system stars from 0.6 Gyr, charted hosts from 0.8 Gyr, the Earth 4.57 Gyr).
        let young = describe(
            0,
            1,
            &PlanetOverrides {
                age_gyr: Some(0.2),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        if young.atmosphere.life {
            let loose = life_span(WorldSeed(0), &[0; 5], &young, 1.0e9, false);
            assert!(loose.biosphere_from.unwrap() <= 1.0e9 + 0.2 * GYR);
            let strict = life_span_with(
                WorldSeed(0),
                &[0; 5],
                &young,
                1.0e9,
                false,
                HabitatOptions {
                    clamp_life_delay: true,
                    ..HabitatOptions::default()
                },
            );
            assert_eq!(strict.biosphere_from, Some(1.0e9 + LIFE_DELAY_GYR * GYR));
        }
        for i in 0..300u64 {
            let s = crate::chain::system_star(WorldSeed(i), &[i, 1, 2, i * 7]).unwrap();
            assert!(s.age_gyr > LIFE_DELAY_GYR);
        }
    }
}
