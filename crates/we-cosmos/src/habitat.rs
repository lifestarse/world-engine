//! Life window of a planet from its far card (s02 3.8; Python sim/cosmos/habitat.py): when the
//! planet was born, when its biosphere and minds start and when life ends. No surface needed.

use crate::address;
use crate::life::{epoch_of, lot_at, star_light, Ground, Tree, BIO_EPOCH_YEARS};
use crate::service::spectral_name;
use serde::{Deserialize, Serialize};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::time::TIMELINE_END_YEARS;
use we_planet::{Body, FarCard, Gas, Interior, Step};

pub const GYR: f64 = 1.0e9;
/// Liquid-water limit in flux_earth units (the same as the planet atmosphere model).
pub const RUNAWAY_FLUX: f64 = 1.107;
/// The humans of the Earth, the one people that is given and not grown, are so old at its snapshot, Gyr (300 000 years).
const HUMANS_GYR: f64 = 3.0e-4;

/// The life window; all values are timeline years.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeSpan {
    pub born: f64,
    /// The year the physical card corresponds to (born + star age).
    pub snapshot: f64,
    pub biosphere_from: Option<f64>,
    /// The first bodies that move by themselves, and the first life that covers the land.
    pub movers_from: Option<f64>,
    pub green_land_from: Option<f64>,
    /// The first kind that thinks, of all up to the snapshot.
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

/// \[NEW\] Where the minds of a planet come from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Minds {
    /// The Earth preset: its history gave the humans.
    Given,
    /// Out of the tree of the life of this try ([`crate::life::lot_at`]).
    Grown { draw: u32 },
}

/// \[A\] Of the five great dyings of the Earth one came with a stone some 10 km wide, the others with floods of lava.
const BY_STONE: f64 = 0.2;
const STONE_KM: f64 = 10.0;

/// \[NEW\] How often great dyings come to a planet, the Earth = 1: stones as they meet it, lava by the heat of its ground.
pub fn dyings(b: &Body, inside: &Interior) -> f64 {
    let stones = we_astro::orbits::impacts::hits_against_earth(STONE_KM, b.radius_km, b.escape_kms);
    BY_STONE * stones + (1.0 - BY_STONE) * inside.heat_flow_w_m2 / 0.087
}

/// \[NEW\] What the planet of a far card gives to moving bodies; None = nothing ever moved there. The conditions of the same
/// planet give the same ([`Ground::of`]).
pub fn ground_of(
    seed: WorldSeed,
    path: &[u64; 5],
    draw: u32,
    far: &FarCard,
    born: f64,
) -> Option<Ground> {
    let a = &far.atmosphere;
    let at = |s: Step| a.dawn.at(s).map(|gyr| epoch_of(born + gyr * GYR));
    Some(Ground {
        seed,
        lot: lot_at(seed, address::path_to_i64(*path), draw),
        gravity_g: far.body.gravity_g,
        t_c: a.t_surface_k - 273.15,
        o2_bar: a.partial(Gas::O2).min(a.pressure_bar),
        air_kg_m3: a.pressure_bar * 1.0e5 / (a.gas_constant() * a.t_surface_k),
        light: star_light(spectral_name(far.star.spectral_class)).light(),
        in_water_kg: a.dawn.growth_kg_yr - a.dawn.land_growth_kg_yr,
        on_land_kg: a.dawn.land_growth_kg_yr,
        movers: at(Step::Movers)?,
        green: at(Step::LandCover),
        dyings: dyings(&far.body, &far.interior),
    })
}

/// The life window of a planet with the default (Python) options.
pub fn life_span(
    seed: WorldSeed,
    path: &[u64; 5],
    far: &FarCard,
    born: f64,
    minds: Minds,
) -> LifeSpan {
    life_span_with(seed, path, far, born, minds, HabitatOptions::default())
}

/// The life window of a planet. `born` is the birth year of its system. Life begins when the history of the planet
/// ([`we_planet::Dawn`]) says so; minds are there from the first epoch in which a kind of its tree thinks, and never where
/// none does. The tree is grown up to the snapshot: what comes later nobody has seen.
pub fn life_span_with(
    seed: WorldSeed,
    path: &[u64; 5],
    far: &FarCard,
    born: f64,
    minds: Minds,
    opts: HabitatOptions,
) -> LifeSpan {
    let snapshot = born + far.star.age_gyr * GYR;
    let first = match minds {
        Minds::Given => Some(snapshot - HUMANS_GYR * GYR),
        Minds::Grown { draw } => ground_of(seed, path, draw, far, born)
            .and_then(|g| first_minds(&Tree::grown(g, epoch_of(snapshot)), snapshot)),
    };
    window(far, born, first, opts)
}

/// The year of the first minds of a tree up to a year.
pub fn first_minds(tree: &Tree, year: f64) -> Option<f64> {
    let first = tree.first_minds(epoch_of(year))?;
    Some(first as f64 * BIO_EPOCH_YEARS)
}

/// The life window of a planet whose first minds are known.
pub fn window(far: &FarCard, born: f64, minds_from: Option<f64>, opts: HabitatOptions) -> LifeSpan {
    let snapshot = born + far.star.age_gyr * GYR;
    let dawn = &far.atmosphere.dawn;
    let at = |s: Step| dawn.at(s).map(|gyr| born + gyr * GYR);
    let Some(bio) = at(Step::Cells) else {
        return LifeSpan {
            born,
            snapshot,
            biosphere_from: None,
            movers_from: None,
            green_land_from: None,
            minds_from: None,
            life_until: None,
        };
    };
    let hab = if opts.exact_until {
        habitable_until_gyr_exact(far)
    } else {
        habitable_until_gyr(far)
    };
    LifeSpan {
        born,
        snapshot,
        biosphere_from: Some(bio),
        movers_from: at(Step::Movers),
        green_land_from: at(Step::LandCover),
        minds_from,
        life_until: Some(TIMELINE_END_YEARS.min(born + hab * GYR)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_planet::{describe, PlanetOverrides};

    #[test]
    fn earth_window() {
        let far = describe(7, 1, &PlanetOverrides::earth()).unwrap();
        let w = life_span(
            WorldSeed(7),
            &[1, 2, 3, 4, 0],
            &far,
            13.8e9 - 4.57e9,
            Minds::Given,
        );
        assert!((w.born - 9.23e9).abs() < 1.0 && (w.snapshot - 13.8e9).abs() < 1.0);
        assert!((w.biosphere_from.unwrap() - 9.83e9).abs() < 1.0);
        assert!((w.minds_from.unwrap() - 13.7997e9).abs() < 1.0);
        // The Sun's brightening ends Earth's liquid water about 1.1 Gyr from now (s02 3.8 vector 14.90e9).
        let until = w.life_until.unwrap();
        assert!((until - 14.902_873_990e9).abs() < 2.0e7, "{until}");
        // Great dyings come to the Earth as they did, and to a heavier, hotter one oftener.
        let of = |ov: &PlanetOverrides| {
            let f = describe(7, 1, ov).unwrap();
            dyings(&f.body, &f.interior)
        };
        assert!((of(&PlanetOverrides::earth()) - 1.0).abs() < 0.05);
        let heavy = PlanetOverrides {
            mass: Some(3.0),
            ..PlanetOverrides::earth()
        };
        assert!(of(&heavy) > 1.2);
    }

    #[test]
    fn no_life_gives_two_dates_only() {
        let far = describe(
            7,
            1,
            &PlanetOverrides {
                photosynthesis: Some(false),
                a_au: Some(0.3),
                // So near its star it could not hold a moon as far off as ours.
                moons: Some(Vec::new()),
                ..PlanetOverrides::earth()
            },
        )
        .unwrap();
        let w = life_span(WorldSeed(7), &[0; 5], &far, 5.0e9, Minds::Grown { draw: 0 });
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
