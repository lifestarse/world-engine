//! The life of the open country around a site (s10 4.2), read from the planet: its commonest biome, what grows there, and
//! the animals which that keeps: what a grown one weighs and how many live on a km2.
use crate::error::{bad, SimResult};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::animals::{Country, Pasture};
use we_contracts::animals::{table, AnimalCard, Web, WildStock, GREEN, PLACES, RICH, WATER};
use we_contracts::plants::{lies, stands, wetness, PlantStand};
use we_core::id::SiteId;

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
}

/// What grows in the country, g of dry matter per m2 and year (`Sample::npp_g_m2_y` of the planet).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Eco {
    pub land_g_m2_y: f64,
    pub water_g_m2_y: f64,
}

/// \[NEW\] The life of the open country around a site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WildSite {
    /// None = no life is known there.
    pub eco: Option<Eco>,
    /// The commonest biome of the land; None without land.
    pub biome: Option<PatchBiome>,
    /// \[NEW\] What the animals live in: gravity, warmth and air.
    pub country: Country,
    /// \[NEW\] The kinds that live there by name, each with its card and as many on a km2 of its land or of its water as the
    /// country feeds (`we_body::animals::per_km2`). A kind that is not named does not live there.
    pub fauna: BTreeMap<String, WildStock>,
    /// \[NEW\] The plants that grow there by name, those of the land and of the water, each with its card and what grows of it:
    /// together they are `eco`.
    pub flora: BTreeMap<String, PlantStand>,
    /// \[NEW\] The land the people of the site live on, km2: that of its cell of the planet, as far as the country around
    /// is no water. 0 = not known.
    pub land_km2: f64,
}

impl WildSite {
    /// \[NEW\] What grows on that land in a standard day, kg of dry matter. None = not known.
    pub fn grows_kg_day(&self) -> Option<f64> {
        let g_m2_year = self.eco?.land_g_m2_y;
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

/// \[NEW\] Rivers, ponds and marshes of a dry country against its land \[A\]: 2-3 % on the Earth (Downing et al. 2006).
const INLAND_WATER: f64 = 0.02;

/// How many of the animals of a country stay around a settlement of so many people (s10 4.2) \[unverified\].
fn tameness(people: u64) -> f64 {
    match people {
        0 => 1.0,
        n if n < TOWN => 0.6,
        n if n < 100_000 => 0.25,
        _ => 0.1,
    }
}

/// \[NEW\] The animals of the open country (or of its waters) around a settlement of `people` that somebody hunts, traps or
/// meets, by name: worms and flies are food of others and no game. Empty where no life is known. What flies is over the land.
pub fn game(wild: &WildSite, people: u64, water: bool) -> BTreeMap<String, WildStock> {
    let here = |c: &AnimalCard| c.is_game() && c.in_water() == water;
    wild.fauna
        .iter()
        .filter(|(_, s)| here(&s.card))
        .map(|(name, s)| {
            let part = if people >= TOWN && s.card.hunts() {
                0.0
            } else {
                tameness(people)
            };
            let per_km2 = s.per_km2 * part;
            (name.clone(), WildStock { per_km2, ..*s })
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
    // The cells of a planet are about as large as each other.
    let cells = planet.n_cells().max(1);
    let area = |i: usize| planet.cell(i as u32).map_or(0.0, |c| c.area_km2);
    let cell_km2 = (0..cells).map(area).sum::<f64>() / cells as f64;
    let (dry, wet): (Vec<_>, Vec<_>) = r
        .samples
        .iter()
        .flatten()
        .map(|x| &x.s)
        .partition(|s| s.land && s.water.is_none());
    let all = (dry.len() + wet.len()).max(1) as f64;
    let mut counts: BTreeMap<PatchBiome, usize> = BTreeMap::new();
    for s in &dry {
        *counts.entry(biome_of(s.biome)).or_default() += 1;
    }
    let most = counts.values().max().copied();
    let biome = counts
        .iter()
        .find(|(_, n)| Some(**n) == most)
        .map(|(b, _)| *b);
    let of_all = |f: &dyn Fn(&we_planet::refine::Sample) -> f64| {
        dry.iter().chain(&wet).map(|s| f(s)).sum::<f64>() / all
    };
    let air = &planet.card().atmosphere;
    let t_c = of_all(&|s| s.t_mean_c);
    let country = Country {
        gravity_g: or.gravity_ms2() / we_core::units::G0,
        t_c,
        air_kg_m3: air.pressure_bar * 1.0e5 / (air.gas_constant() * (t_c + 273.15).max(1.0)),
    };
    let land_km2 = cell_km2 * dry.len() as f64 / all;
    let mut out = WildSite {
        eco: None,
        biome,
        country,
        fauna: BTreeMap::new(),
        flora: BTreeMap::new(),
        land_km2,
    };
    // Where nothing moves nobody lives on what grows.
    if model.animals.is_empty() {
        return Ok(Some(out));
    }
    let mean = |of: &[&we_planet::refine::Sample],
                f: &dyn Fn(&we_planet::refine::Sample) -> f64| {
        of.iter().map(|s| f(s)).sum::<f64>() / of.len().max(1) as f64
    };
    let grows = mean(&dry, &|s| s.npp_g_m2_y);
    // The waters of a dry country live on what falls into them and grows at their banks: as much as the land bears \[A\].
    let (water_grows, water_km2) = if wet.is_empty() {
        (grows, land_km2 * INLAND_WATER)
    } else {
        (mean(&wet, &|s| s.npp_g_m2_y), cell_km2 - land_km2)
    };
    let damp = wetness(mean(&dry, &|s| s.precip_mm), t_c);
    out.flora = stands(&model.plants, t_c, damp, grows, false);
    (out.flora).extend(stands(&model.plants, t_c, damp, water_grows, true));
    // The animals find what these plants are.
    let web = Web {
        lies: lies(out.flora.values().map(|s| (&s.card, s.g_m2))),
        ..table().web.clone()
    };
    // Trees grow wood, and their leaves hang high.
    let leaves = |places: std::ops::Range<usize>| -> f64 {
        let of = |f: usize| web.lies[f][places.clone()].iter().sum::<f64>();
        of(GREEN) + of(RICH)
    };
    let all_leaves = leaves(WATER + 1..PLACES);
    let land = Pasture {
        grows_g_m2: grows,
        reach: if all_leaves > 0.0 {
            leaves(WATER + 1..PLACES - 1) / all_leaves
        } else {
            0.0
        },
        km2: land_km2,
    };
    let water = Pasture {
        grows_g_m2: water_grows,
        reach: 1.0,
        km2: water_km2,
    };
    let salt = wet
        .iter()
        .any(|s| s.water == Some(we_planet::records::WaterBody::Sea));
    let mut kinds = model.animals.clone();
    kinds.retain(|_, c| salt || !c.sea);
    for (food, wet) in [(&land, false), (&water, true)] {
        let live = we_body::animals::per_km2(&web, &kinds, &country, food, wet);
        out.fauna.extend(live.into_iter().filter_map(|(name, n)| {
            let stock = we_body::animals::wild_stock(&web, kinds.get(&name)?, t_c, n);
            Some((name, stock))
        }));
    }
    out.eco = Some(Eco {
        land_g_m2_y: grows,
        water_g_m2_y: water_grows,
    });
    Ok(Some(out))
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
    fn a_settlement_drives_animals_away_and_a_town_its_hunters() {
        let t = table();
        let per_km2 = [
            ("rodent", 300.0),
            ("predator", 0.3),
            ("fish", 800.0),
            ("ant", 1.0e8),
        ];
        let stock = |n: &str, x: f64| we_body::animals::wild_stock(&t.web, &t.given[n], 10.0, x);
        let wild = WildSite {
            eco: Some(Eco {
                land_g_m2_y: 500.0,
                water_g_m2_y: 300.0,
            }),
            biome: Some(PatchBiome::Grassland),
            country: Country::on_earth(10.0),
            fauna: per_km2
                .iter()
                .map(|(n, x)| (n.to_string(), stock(n, *x)))
                .collect(),
            flora: BTreeMap::new(),
            land_km2: 1000.0,
        };
        let land = game(&wild, 0, false);
        assert_eq!(land.len(), 2, "no fish and no ants");
        assert_eq!(
            (land["rodent"].per_km2, land["predator"].per_km2),
            (300.0, 0.3)
        );
        let water = game(&wild, 0, true);
        assert_eq!((water.len(), water["fish"].per_km2), (1, 800.0));
        let town = game(&wild, 5000, false);
        assert_eq!(
            (town["rodent"].per_km2, town["predator"].per_km2),
            (75.0, 0.0)
        );
    }
}
