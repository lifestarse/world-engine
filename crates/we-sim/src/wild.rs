//! The life of the open country around a site (s10 4.2), read from the planet: its commonest biome, how rich it is in
//! animals against the Earth, what a grown one weighs there and how many live on a km2.
use crate::error::{bad, SimResult};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::animals::animals;
use we_core::id::{SiteId, WorldSeed};
use we_core::math;

/// Standard days of a standard year.
pub(crate) const YEAR_DAYS: f64 =
    (we_core::time::STD_YEAR_MIN / we_core::time::STD_DAY_MINUTES) as f64;
/// Samples along each side of the square of country looked at (street level, s10 4.2).
const SAMPLES: u32 = 41;
/// People from which on a settlement is a town: no eaters of others live around it (s10 4.2).
const TOWN: u64 = 2000;

/// Biomes of the open country (s10 4.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchBiome {
    Ocean,
    SeaIce,
    Lake,
    IceSheet,
    Tundra,
    Taiga,
    TemperateForest,
    TemperateRainforest,
    Grassland,
    Shrubland,
    Desert,
    Savanna,
    TropicalSeasonalForest,
    TropicalRainforest,
    Alpine,
    Wetland,
    Barren,
}

impl PatchBiome {
    /// \[NEW\] The name the biome is saved under.
    pub const fn key(self) -> &'static str {
        match self {
            PatchBiome::Ocean => "ocean",
            PatchBiome::SeaIce => "sea_ice",
            PatchBiome::Lake => "lake",
            PatchBiome::IceSheet => "ice_sheet",
            PatchBiome::Tundra => "tundra",
            PatchBiome::Taiga => "taiga",
            PatchBiome::TemperateForest => "temperate_forest",
            PatchBiome::TemperateRainforest => "temperate_rainforest",
            PatchBiome::Grassland => "grassland",
            PatchBiome::Shrubland => "shrubland",
            PatchBiome::Desert => "desert",
            PatchBiome::Savanna => "savanna",
            PatchBiome::TropicalSeasonalForest => "tropical_seasonal_forest",
            PatchBiome::TropicalRainforest => "tropical_rainforest",
            PatchBiome::Alpine => "alpine",
            PatchBiome::Wetland => "wetland",
            PatchBiome::Barren => "barren",
        }
    }
    /// Whether plants grow there (`Eco`): everywhere but on an ice sheet, on sea ice and on barren ground.
    pub const fn vegetated(self) -> bool {
        !matches!(
            self,
            PatchBiome::IceSheet | PatchBiome::SeaIce | PatchBiome::Barren
        )
    }
}

/// Miami model of net primary production, g dry matter / m2 / yr (Lieth 1975): precipitation in mm/yr, temperature in C.
pub fn npp_miami(p_mm: f64, t_c: f64) -> f64 {
    let by_p = 3000.0 * (1.0 - math::exp(-0.000664 * p_mm.max(0.0)));
    let by_t = 3000.0 / (1.0 + math::exp(1.315 - 0.119 * t_c));
    by_p.min(by_t)
}

/// Earth reference NPP: 56.4 Pg C/yr (Field et al. 1998) over 1.33e8 km2 ice-free land, dry = C/0.45.
pub const NPP_EARTH: f64 = 942.3;

/// Aquatic metabolic rate relative to 15 C (Allen, Gillooly & Brown 2005, E = 0.32 eV).
pub fn water_rel(t_c: f64) -> f64 {
    math::exp(0.32 / 8.617e-5 * (1.0 / 288.15 - 1.0 / (t_c.max(0.0) + 273.15)))
}

/// How rich the country is in animals, on land and in its waters (s10 4.2).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Eco {
    pub rich_land: f64,
    pub rich_water: f64,
}

impl Eco {
    /// Planet-relative densities times the local share: `land_rel * NPP(local)/NPP(planet) * vegetated`.
    /// `light` is the use plants make of the light of the star against that of the Sun
    /// (`we_planet::surface::star_light_factor`): the Miami model was measured under the Sun.
    pub fn of(
        planet_p_mm: f64,
        planet_t_c: f64,
        local_p_mm: f64,
        local_t_c: f64,
        vegetated_share: f64,
        light: f64,
    ) -> Eco {
        let np = npp_miami(planet_p_mm, planet_t_c);
        let land_rel = light * np / NPP_EARTH;
        let local = if np > 0.0 {
            npp_miami(local_p_mm, local_t_c) / np
        } else {
            0.0
        };
        let (wp, wl) = (water_rel(planet_t_c), water_rel(local_t_c));
        Eco {
            rich_land: land_rel * local * vegetated_share.clamp(0.0, 1.0),
            rich_water: wp * (wl / wp),
        }
    }
}

/// Mean mass of a grown animal of each kind, kg, by the one law of mass (`we_body::animals::fauna`) in a country of this
/// yearly mean temperature. A hunter without known prey has no mass there and is left out.
pub fn animal_kg(seed: WorldSeed, gravity_ms2: f64, t_mean_c: f64) -> BTreeMap<String, f64> {
    let g = gravity_ms2 / we_core::units::G0;
    we_body::animals::fauna(seed, &we_body::animals::ecology(), g, t_mean_c)
        .into_iter()
        .map(|(name, s)| (name, s.kg))
        .collect()
}

/// \[NEW\] The life of the open country around a site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WildSite {
    /// None = no life is known there.
    pub eco: Option<Eco>,
    /// The commonest biome of the land; None without land.
    pub biome: Option<PatchBiome>,
    /// Mean mass of a grown animal by name (`animal_kg`); empty where no life is known.
    pub kg: BTreeMap<String, f64>,
    /// \[NEW\] Mean yearly temperature that sizes these animals, C.
    #[serde(default)]
    pub t_c: f64,
    /// \[NEW\] The land the people of the site live on, km2: that of its cell of the planet, as far as the country around
    /// is no water. 0 = not known.
    #[serde(default)]
    pub land_km2: f64,
}

impl WildSite {
    /// \[NEW\] What grows on that land in a standard day, kg of dry matter. None = not known.
    pub fn grows_kg_day(&self) -> Option<f64> {
        let g_m2_year = self.eco?.rich_land * NPP_EARTH;
        let kg = g_m2_year * 1.0e3 * self.land_km2 / YEAR_DAYS;
        (kg.is_finite() && self.land_km2 > 0.0).then_some(kg.max(0.0))
    }
}

/// \[NEW\] Reads the life of the country around a site into its row, once. It follows from the planet alone, so when it is
/// read changes nothing. False: there is no planet model.
pub fn read(st: &mut WorldState, or: &WorldOracles, site: SiteId) -> SimResult<bool> {
    if st.site(site)?.wild.is_some() {
        return Ok(true);
    }
    let wild = wild_site(st, or, site)?;
    let known = wild.is_some();
    if let Some(s) = st.sites.get_mut(site) {
        s.wild = wild;
    }
    Ok(known)
}

/// Biome of the country of a planet biome (same code order, s03 records).
pub fn biome_of(b: we_planet::records::Biome) -> PatchBiome {
    use we_planet::records::Biome as B;
    match b {
        B::Ocean => PatchBiome::Ocean,
        B::SeaIce => PatchBiome::SeaIce,
        B::Lake => PatchBiome::Lake,
        B::IceSheet => PatchBiome::IceSheet,
        B::Tundra => PatchBiome::Tundra,
        B::Taiga => PatchBiome::Taiga,
        B::TemperateForest => PatchBiome::TemperateForest,
        B::TemperateRainforest => PatchBiome::TemperateRainforest,
        B::Grassland => PatchBiome::Grassland,
        B::Shrubland => PatchBiome::Shrubland,
        B::Desert => PatchBiome::Desert,
        B::Savanna => PatchBiome::Savanna,
        B::TropicalSeasonalForest => PatchBiome::TropicalSeasonalForest,
        B::TropicalRainforest => PatchBiome::TropicalRainforest,
        B::Alpine => PatchBiome::Alpine,
        B::Wetland => PatchBiome::Wetland,
        B::Barren => PatchBiome::Barren,
    }
}

/// Land-area means of the whole planet (mean annual precipitation mm, mean temperature C) for `Eco`.
pub fn planet_land_means(planet: &we_planet::Planet) -> Option<(f64, f64)> {
    let (mut a, mut p, mut t) = (0.0, 0.0, 0.0);
    for i in 0..planet.n_cells() {
        let Ok(c) = planet.cell(i as u32) else {
            continue;
        };
        if c.land && c.area_km2 > 0.0 && c.precip_mm.is_finite() && c.t_mean_c.is_finite() {
            a += c.area_km2;
            p += c.area_km2 * c.precip_mm;
            t += c.area_km2 * c.t_mean_c;
        }
    }
    (a > 0.0).then(|| (p / a, t / a))
}

/// Ecology inputs of a refined piece of country (s10 4.3): planet land means against the local precipitation and
/// temperature of its samples, with the vegetated share of them, under a star of the light factor `light` (`Eco::of`).
fn eco_of(
    r: &we_planet::refine::RefinedPatch,
    planet_p_mm: f64,
    planet_t_c: f64,
    light: f64,
) -> Eco {
    let all: Vec<&we_planet::refine::Sample> = r.samples.iter().flatten().map(|s| &s.s).collect();
    let n = all.len().max(1) as f64;
    let p = all.iter().map(|s| s.precip_mm).sum::<f64>() / n;
    let t = all.iter().map(|s| s.t_mean_c).sum::<f64>() / n;
    let green = all.iter().filter(|s| biome_of(s.biome).vegetated()).count();
    Eco::of(planet_p_mm, planet_t_c, p, t, green as f64 / n, light)
}

/// How many of the animals of a country stay around a settlement of so many people (s10 4.2) \[unverified\].
fn tameness(people: u64) -> f64 {
    match people {
        0 => 1.0,
        n if n < TOWN => 0.6,
        n if n < 100_000 => 0.25,
        _ => 0.1,
    }
}

/// \[NEW\] The animals of the open country (or of its waters) around a settlement of `people`, per km2 by name.
/// Empty where no life is known. What flies is over the land.
pub fn fauna_density(wild: &WildSite, people: u64, water: bool) -> BTreeMap<String, f64> {
    let Some(eco) = wild.eco else {
        return BTreeMap::new();
    };
    let rich = if water { eco.rich_water } else { eco.rich_land };
    animals()
        .iter()
        .filter(|(_, r)| (r.medium == "water") == water)
        .map(|(name, r)| {
            let n = if people >= TOWN && !r.eats.is_empty() {
                0.0
            } else {
                r.density_km2 * rich * tameness(people)
            };
            (name.clone(), n)
        })
        .collect()
}

/// \[NEW\] The life of the open country at a site, read from the planet. None = no planet model.
pub fn wild_site(st: &WorldState, or: &WorldOracles, site: SiteId) -> SimResult<Option<WildSite>> {
    let s = st.site(site)?;
    let Some(model) = or.model.as_ref() else {
        return Ok(None);
    };
    let planet = &model.planet;
    let r = planet
        .refine(
            s.lat,
            s.lon,
            we_planet::records::RefineLevel::Street,
            SAMPLES,
        )
        .map_err(|e| bad("ground.refine", e.to_string()))?;
    let all = r.samples.iter().flatten().count().max(1);
    let dry = r.samples.iter().flatten().filter(|x| x.s.land).count();
    // The cells of a planet are about as large as each other.
    let cells = planet.n_cells().max(1);
    let area = |i: usize| planet.cell(i as u32).map_or(0.0, |c| c.area_km2);
    let cell_km2 = (0..cells).map(area).sum::<f64>() / cells as f64;
    let mut counts: BTreeMap<PatchBiome, usize> = BTreeMap::new();
    for x in r.samples.iter().flatten().filter(|x| x.s.land) {
        *counts.entry(biome_of(x.s.biome)).or_default() += 1;
    }
    let most = counts.values().max().copied();
    let biome = counts
        .iter()
        .find(|(_, n)| Some(**n) == most)
        .map(|(b, _)| *b);
    // No known life, no animals.
    let eco = if s.population == 0 && model.biosphere.is_none() {
        None
    } else {
        let light = we_planet::surface::star_light_factor(planet.card().star.spectral_class);
        planet_land_means(planet).map(|(p, t)| eco_of(&r, p, t, light))
    };
    let (n, t) = r
        .samples
        .iter()
        .flatten()
        .fold((0usize, 0.0), |(n, t), x| (n + 1, t + x.s.t_mean_c));
    let t_c = t / n.max(1) as f64;
    let kg = if eco.is_some() {
        animal_kg(st.seed, or.gravity_ms2(), t_c)
    } else {
        BTreeMap::new()
    };
    Ok(Some(WildSite {
        eco,
        biome,
        kg,
        t_c,
        land_km2: cell_km2 * dry as f64 / all as f64,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_biome_is_named_as_it_is_saved() {
        for b in [
            PatchBiome::Ocean,
            PatchBiome::SeaIce,
            PatchBiome::Lake,
            PatchBiome::IceSheet,
            PatchBiome::Tundra,
            PatchBiome::Taiga,
            PatchBiome::TemperateForest,
            PatchBiome::TemperateRainforest,
            PatchBiome::Grassland,
            PatchBiome::Shrubland,
            PatchBiome::Desert,
            PatchBiome::Savanna,
            PatchBiome::TropicalSeasonalForest,
            PatchBiome::TropicalRainforest,
            PatchBiome::Alpine,
            PatchBiome::Wetland,
            PatchBiome::Barren,
        ] {
            assert_eq!(
                serde_json::to_value(b).expect("json"),
                serde_json::json!(b.key())
            );
        }
    }

    #[test]
    fn the_country_has_the_animals_of_its_richness_and_a_town_no_hunters() {
        let wild = WildSite {
            eco: Some(Eco {
                rich_land: 0.5,
                rich_water: 2.0,
            }),
            biome: Some(PatchBiome::Grassland),
            kg: BTreeMap::new(),
            t_c: 10.0,
        };
        let land = fauna_density(&wild, 0, false);
        assert_eq!(
            (land["rodent"], land["ungulate"], land["predator"]),
            (150.0, 3.0, 0.3)
        );
        assert!(!land.contains_key("fish"));
        let water = fauna_density(&wild, 0, true);
        assert_eq!((water.len(), water["fish"]), (2, 800.0));
        let town = fauna_density(&wild, 5000, false);
        assert_eq!((town["rodent"], town["predator"]), (37.5, 0.0));
        assert!(
            fauna_density(&WildSite { eco: None, ..wild }, 0, false).is_empty(),
            "no life is known"
        );
    }

    /// Under the dimmer red light of another star the same climate feeds fewer animals on land.
    #[test]
    fn the_life_of_the_land_goes_by_the_light_of_the_star() {
        let under = |light: f64| Eco::of(900.0, 14.0, 1000.0, 15.0, 1.0, light);
        let sun = under(1.0);
        let red = under(we_planet::surface::star_light_factor(
            we_planet::SpectralClass::M,
        ));
        assert!(
            (red.rich_land / sun.rich_land - 0.6).abs() < 1e-12,
            "{red:?} {sun:?}"
        );
        assert_eq!(red.rich_water, sun.rich_water);
    }

    #[test]
    fn the_laws_of_growth_have_their_reference_values() {
        assert!((npp_miami(1000.0, 15.0) - 1457.0).abs() < 5.0);
        assert!((water_rel(15.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn deserts_count_as_vegetated_for_the_eco_share() {
        assert!(PatchBiome::Desert.vegetated());
        assert!(
            !PatchBiome::IceSheet.vegetated()
                && !PatchBiome::SeaIce.vegetated()
                && !PatchBiome::Barren.vegetated()
        );
    }

    #[test]
    fn a_piece_of_a_planet_has_a_finite_richness() {
        let planet =
            we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(3)).expect("planet");
        let land = (0..planet.n_cells() as u32)
            .filter_map(|i| planet.cell(i).ok())
            .find(|c| c.land && !c.ice)
            .expect("a land cell");
        let r = planet
            .refine(
                land.lat,
                land.lon,
                we_planet::records::RefineLevel::Street,
                SAMPLES,
            )
            .expect("refine");
        let (p, t) = planet_land_means(&planet).expect("means");
        let eco = eco_of(&r, p, t, 1.0);
        assert!(eco.rich_land.is_finite() && eco.rich_land >= 0.0);
    }
}
