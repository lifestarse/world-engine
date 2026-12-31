//! The life of the open country around a site (s10 4.2), read from the planet: its commonest biome, what grows there, and
//! the animals which that keeps: what a grown one weighs and how many live on a km2. How many there are now is a stock of
//! its own: hunters, fishers and gatherers take out of it, germs do, and it grows back by its own young
//! (`we_body::animals::live_on`).
use crate::det::{stream, D_WILD};
use crate::error::{bad, SimResult};
use crate::oracles::WorldOracles;
use crate::state::{SiteState, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::animals::{in_beasts, left_under, live_on, Country, Pasture, BEASTS_ILL};
use we_body::contagion::{self as law, Abroad, Crowd, Held};
use we_body::types::IllnessId;
use we_contracts::animals::{
    guests, lands_of, table, AnimalCard, Web, WildStock, ALL_LANDS, GREEN, INLAND_WATER, LANDS,
    PLACES, RICH, WATER,
};
use we_contracts::keys::SpecKey;
use we_contracts::plants::{lies, seeded, stands, wetness, PlantStand};
use we_core::id::SiteId;
use we_core::time::Instant;

/// Standard days of a standard year.
pub(crate) const YEAR_DAYS: f64 =
    (we_core::time::STD_YEAR_MIN / we_core::time::STD_DAY_MINUTES) as f64;
/// Samples along each side of the square of country looked at (street level, s10 4.2).
const SAMPLES: u32 = 41;
/// \[A\] The country that people reach on their feet in a day, there and back, km from the settlement.
const REACH_KM: f64 = 10.0;
/// \[A\] Ground that each head takes out of the wild: field, rested field, yard and way, km2.
const TAKES_KM2: f64 = 0.01;
/// \[A\] Seconds of the day of one who lives by the hunt, and the years for which the hunters of a settlement went out before
/// anybody looked.
const DAY_S: f64 = 8.0 * 3600.0;
const HUNTED_YEARS: f64 = 30.0;
/// \[NEW\] \[A\] Hours a year that the hands of a people have for its food, for each head, beside house, fire and cloth.
pub const FOOD_HOURS: f64 = 900.0;
/// \[A\] The part of the fruit of a year that people come by before it rots, falls or is eaten by others.
pub const FINDS: f64 = 0.01;
/// \[A\] What one picks in an hour where it hangs thick, kg, and how thick it stands where he finds half of that, g/m2.
const PICKS_KG_H: f64 = 1.5;
const THICK_G_M2: f64 = 3.0;
/// \[A\] Beasts of so much ground meet like the people of one place, km2, and young of a year for each beast of a herd.
const GROUP_KM2: f64 = 5.0;
const HERD_BEARS: f64 = 0.4;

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
    /// \[NEW\] The land the people of the site live on, km2: the one they are counted for (`NearSite::land_km2`), else that of
    /// its cell of the planet, as far as the country around is no water. 0 = not known.
    pub land_km2: f64,
    /// \[NEW\] How many of a kind there are now around the settlement against `fauna`; one that is not named is whole.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub now: BTreeMap<String, f64>,
    /// \[NEW\] Part of the fruit within reach that was picked and has not grown again.
    #[serde(default)]
    pub picked: f64,
    /// \[NEW\] Harvests since its people first sowed a plant of this country, the best of each kept for seed. 0 = not told yet.
    #[serde(default)]
    pub harvests: f64,
    /// \[NEW\] Up to when the country has lived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lived: Option<Instant>,
    /// \[NEW\] The germs of the warm beasts of the country and of the herds of the settlement.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sick: BTreeMap<IllnessId, Held>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub herd_sick: BTreeMap<IllnessId, Held>,
}

impl WildSite {
    /// \[NEW\] The country within the reach of a settlement, km2.
    fn reach_km2(&self) -> f64 {
        (std::f64::consts::PI * REACH_KM * REACH_KM).min(self.land_km2)
    }
    /// \[NEW\] The part of it that the `people` who live there (`people_near`) left to the wild.
    fn wild_part(&self, people: f64) -> f64 {
        let km2 = self.reach_km2();
        if km2 > 0.0 {
            (1.0 - people * TAKES_KM2 / km2).max(0.0)
        } else {
            1.0
        }
    }
    /// \[NEW\] How far it is from its middle to other country of the same kind; None = there is none.
    fn across_km(&self) -> Option<f64> {
        let km2 = self.reach_km2();
        (self.land_km2 > km2).then(|| (km2 / std::f64::consts::PI).sqrt())
    }
    /// \[NEW\] The fruit that a gatherer of so many hours finds, kg an hour, with the good most of it is, and what is there of
    /// it in a year for people on a km2, kg.
    fn fruit(&self) -> Option<(&'static str, f64, f64)> {
        let mut by: BTreeMap<&'static str, f64> = BTreeMap::new();
        let sets = seeded(&self.flora);
        for s in self.flora.values() {
            if let Some(g) = s.card.fruit() {
                *by.entry(g.good).or_default() += s.g_m2 * g.part * sets(s);
            }
        }
        let g: f64 = by.values().sum();
        let (good, _) = by.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((good, PICKS_KG_H * g / (g + THICK_G_M2), g * 1000.0 * FINDS))
    }
    /// \[NEW\] What grows on that land in a standard day, kg of dry matter. None = not known.
    pub fn grows_kg_day(&self) -> Option<f64> {
        let g_m2_year = self.eco?.land_g_m2_y;
        let kg = g_m2_year * 1.0e3 * self.land_km2 / YEAR_DAYS;
        (kg.is_finite() && self.land_km2 > 0.0).then_some(kg.max(0.0))
    }
}

/// \[NEW\] Which of the lands that its tree of life keeps count of a landmass of a planet is (`Landmass::id`; < 0 = the sea,
/// which washes all). The great ones are lands of their own, the largest first; an island has the life of the great land
/// that lies nearest.
pub fn lands_at(planet: &we_planet::Planet, land: i32) -> u8 {
    let all = planet.continents();
    let Some(mine) = usize::try_from(land).ok().and_then(|i| all.get(i)) else {
        return ALL_LANDS;
    };
    let great =
        |l: &&we_planet::surface::Landmass| l.kind == we_planet::records::LandKind::Continent;
    let mut lands: Vec<_> = all.iter().filter(great).collect();
    if lands.is_empty() {
        lands = all.iter().collect();
    }
    lands.sort_by(|a, b| b.area_km2.total_cmp(&a.area_km2).then(a.id.cmp(&b.id)));
    lands.truncate(LANDS);
    let at = lands.iter().position(|l| l.id == mine.id).or_else(|| {
        let xyz = &planet.grid().xyz;
        let from = xyz[*mine.cells.first()? as usize];
        let near = |c: &u32| (0..3).map(|k| xyz[*c as usize][k] * from[k]).sum::<f64>();
        let nearest =
            |l: &we_planet::surface::Landmass| l.cells.iter().map(near).fold(-1.0, f64::max);
        let far = lands.iter().map(|l| nearest(l)).enumerate();
        far.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    });
    at.map_or(ALL_LANDS, |i| lands_of(i, lands.len()))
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

/// \[NEW\] How many live within the reach of a settlement: its town, and of those who live on the land, each on his
/// own of it all over `land_km2`, as many as that reach holds.
pub fn people_near(s: &SiteState) -> f64 {
    let town = s.urban_people() as f64;
    let part =
        (s.wild.as_ref().filter(|w| w.land_km2 > 0.0)).map_or(1.0, |w| w.reach_km2() / w.land_km2);
    town + (s.population as f64 - town).max(0.0) * part
}

/// \[NEW\] The animals of the open country (or of its waters) around a settlement with `people` near it
/// (`people_near`) that somebody hunts, traps or meets, by name, as many as are there now: worms and flies are food
/// of others and no game. Empty where no life is known. What flies is over the land. Nobody lives wild where the
/// fields and yards of the people lie.
pub fn game(wild: &WildSite, people: f64, water: bool) -> BTreeMap<String, WildStock> {
    let part = if water { 1.0 } else { wild.wild_part(people) };
    let here = |c: &AnimalCard| c.is_game() && c.in_water() == water;
    wild.fauna
        .iter()
        .filter(|(_, s)| here(&s.card))
        .map(|(name, s)| {
            let full_km2 = s.per_km2 * part;
            let per_km2 = full_km2 * wild.now.get(name).copied().unwrap_or(1.0);
            let now = WildStock {
                per_km2,
                full_km2,
                ..*s
            };
            (name.clone(), now)
        })
        .collect()
}

/// The country around a site that falls to its followed people, km2: their share of what all who live near reach.
fn share_km2(st: &WorldState, site: SiteId) -> Option<f64> {
    let s = st.sites.get(site)?;
    let wild = s.wild.as_ref()?;
    let heads = st.residents(site).len().max(1) as f64;
    let near = people_near(s);
    let part = (heads / near.max(1.0)).min(1.0);
    let km2 = wild.reach_km2() * wild.wild_part(near) * part;
    (km2 > 0.0).then_some(km2)
}

/// \[NEW\] So many of a kind were taken out of the country of a site, killed or tamed.
pub fn taken(st: &mut WorldState, site: SiteId, kind: &str, n: f64) {
    let Some(km2) = share_km2(st, site).filter(|_| n > 0.0) else {
        return;
    };
    let Some(wild) = st.sites.get_mut(site).and_then(|s| s.wild.as_mut()) else {
        return;
    };
    if let Some(of) = wild.fauna.get(kind).filter(|of| of.per_km2 > 0.0) {
        let x = wild.now.entry(kind.to_string()).or_insert(1.0);
        *x = (*x - n / (of.per_km2 * km2)).max(0.0);
    }
}

/// What the trades that live on the wild go out for: beasts of the land, those of the water, fruit.
#[derive(Copy, Clone, PartialEq)]
enum Goes {
    Game { water: bool },
    Fruit,
}

fn goes(trade: &str) -> Goes {
    match trade {
        "fisher" => Goes::Game { water: true },
        "hunter" => Goes::Game { water: false },
        _ => Goes::Fruit,
    }
}

/// Beasts of each kind, or kg of fruit, that so many seconds of a trade win in the country as it is now.
fn wins(st: &WorldState, site: SiteId, goes: Goes, seconds: f64) -> Option<BTreeMap<String, f64>> {
    let s = st.sites.get(site)?;
    let (wild, km2) = (s.wild.as_ref()?, share_km2(st, site).unwrap_or(0.0));
    let hours = seconds.max(0.0) / 3600.0;
    let near = people_near(s);
    Some(match goes {
        Goes::Game { water } => (game(wild, near, water).into_iter())
            .map(|(name, of)| {
                let there = of.per_km2 * km2;
                // One hour after the other finds less.
                let swept = of.card.swept_km2_h() * hours / km2.max(1e-9) * wild.wild_part(near);
                (name, there * (1.0 - we_core::math::exp(-swept)))
            })
            .filter(|(_, n)| *n > 0.0)
            .collect(),
        Goes::Fruit => (wild.fruit().into_iter())
            .map(|(good, kg_h, kg_km2)| {
                let left = 1.0 - wild.picked;
                (
                    good.to_string(),
                    (kg_h * left * hours).min(kg_km2 * km2 * left),
                )
            })
            .collect(),
    })
}

/// \[NEW\] What a trade that lives on the wild brings home for so many seconds, kg by thing, and the country has it no more.
/// The fewer beasts are left the less it is. None = nobody knows the country.
pub(crate) fn win(
    st: &mut WorldState,
    site: SiteId,
    trade: &str,
    seconds: f64,
) -> Option<Vec<(SpecKey, f64)>> {
    let goes = goes(trade);
    let won = wins(st, site, goes, seconds)?;
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    if goes == Goes::Fruit {
        let km2 = share_km2(st, site).unwrap_or(0.0);
        let wild = st.sites.get_mut(site).and_then(|s| s.wild.as_mut())?;
        let all = wild.fruit().map_or(0.0, |f| f.2 * km2);
        wild.picked = (wild.picked + won.values().sum::<f64>() / all.max(1e-9)).min(1.0);
        out = won;
    } else {
        for (kind, n) in &won {
            let kg = st.site(site).ok()?.wild.as_ref()?.fauna.get(kind)?.card.kg * n;
            if goes == (Goes::Game { water: true }) {
                *out.entry("fish".into()).or_default() += kg;
            } else {
                // Blood and bones stay in the woods.
                let make = we_contracts::makeup::data();
                let of = |part: &str| make.parts.get(part).map_or(0.0, |p| p.share);
                let flesh = 1.0 - make.parts.values().map(|p| p.share).sum::<f64>();
                for (spec, part) in [
                    (make.flesh.as_str(), flesh),
                    ("offal", of("offal")),
                    ("hide", of("hide")),
                ] {
                    *out.entry(spec.into()).or_default() += part * kg;
                }
            }
            taken(st, site, kind, *n);
        }
    }
    let rows = out.into_iter().filter(|(_, kg)| *kg > 0.0);
    Some(
        rows.filter_map(|(k, kg)| Some((SpecKey::new(k).ok()?, kg)))
            .collect(),
    )
}

/// \[NEW\] What the flesh of a kg of game (or of fish) feeds, kcal.
pub fn feeds_kcal_kg(water: bool) -> f64 {
    let kcal = we_contracts::makeup::kcal_per_kg;
    if water {
        return kcal("fish");
    }
    let make = we_contracts::makeup::data();
    let flesh = 1.0 - make.parts.values().map(|p| p.share).sum::<f64>();
    flesh * kcal(&make.flesh)
}

/// \[NEW\] Food that an hour of such a trade brings home now, kcal. None = nobody knows the country.
pub(crate) fn kcal_h(st: &WorldState, site: SiteId, trade: &str) -> Option<f64> {
    let goes = goes(trade);
    let won = wins(st, site, goes, 3600.0)?;
    let Goes::Game { water } = goes else {
        let kcal = we_contracts::makeup::kcal_per_kg;
        return Some(won.iter().map(|(good, kg)| kg * kcal(good)).sum());
    };
    let fauna = &st.sites.get(site)?.wild.as_ref()?.fauna;
    let kg: f64 = (won.iter())
        .filter_map(|(kind, n)| Some(fauna.get(kind)?.card.kg * n))
        .sum();
    Some(kg * feeds_kcal_kg(water))
}

/// \[NEW\] What an hour that a head of a site spends on food must bring, kcal: they are `FOOD_HOURS` a year. None =
/// nobody lives there.
pub fn need_kcal_h(st: &WorldState, site: SiteId) -> Option<f64> {
    let day_min = st.sites.get(site)?.day_min();
    let ids = st.residents(site);
    let rows = ids.iter().filter_map(|p| st.people.get(*p));
    let day: f64 = rows.map(|p| crate::larder::need_day(p, day_min)).sum();
    let std = f64::from(day_min) / we_core::time::STD_DAY_MINUTES as f64;
    (!ids.is_empty()).then(|| day / std / ids.len() as f64 * YEAR_DAYS / FOOD_HOURS)
}

/// \[NEW\] Seconds a day in which a work that wins `kcal_h` in an hour feeds all the followed people of a site.
pub fn feeds_all_s(st: &WorldState, site: SiteId, kcal_h: f64) -> f64 {
    let heads = st.residents(site).len() as f64;
    let day = need_kcal_h(st, site).unwrap_or(0.0) * FOOD_HOURS / YEAR_DAYS * heads;
    day / kcal_h.max(1e-9) * 3600.0
}

/// Hours a day on a km2 that a people goes on to hunt such beasts of the land (or of the water), of the `hours` its
/// hunters have: one more would bring less than `need_kcal_h`. `part`: that of the country that is wild.
fn worth_hours(wild: &WildSite, water: bool, part: f64, hours: f64, need_kcal_h: f64) -> f64 {
    let kcal_h = |hours: f64| {
        let rows = wild.fauna.values().filter(|s| s.card.in_water() == water);
        let kg_h =
            rows.map(|s| s.per_km2 * s.card.swept_km2_h() * s.card.kg * left_under(s, hours));
        kg_h.sum::<f64>() * part * feeds_kcal_kg(water)
    };
    if kcal_h(hours) >= need_kcal_h {
        return hours;
    }
    let (mut lo, mut hi) = (0.0, hours);
    for _ in 0..30 {
        let mid = 0.5 * (lo + hi);
        if kcal_h(mid) >= need_kcal_h {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// \[NEW\] Before anybody looked the hunters and fishers of a site went out as they do now, for a generation, but no
/// more of them than it fed: the country is what they left of it.
pub fn hunted_before(st: &mut WorldState, site: SiteId) {
    let mut hands: BTreeMap<String, f64> = BTreeMap::new();
    for p in st
        .people
        .living()
        .map(|(_, p)| p)
        .filter(|p| p.core.alive && p.is_at(site))
    {
        if let Some(j) = p.econ.job.as_ref() {
            *hands.entry(j.occupation.clone()).or_default() += 1.0;
        }
    }
    let (Some(km2), Some(need)) = (share_km2(st, site), need_kcal_h(st, site)) else {
        return;
    };
    let near = st.sites.get(site).map_or(0.0, people_near);
    let Some(wild) = st.sites.get_mut(site).and_then(|s| s.wild.as_mut()) else {
        return;
    };
    let hours = |trade: &str, water: bool| {
        let has = hands.get(trade).copied().unwrap_or(0.0) * DAY_S / 3600.0 / km2;
        let part = if water { 1.0 } else { wild.wild_part(near) };
        worth_hours(wild, water, part, has, need)
    };
    let (land, water) = (hours("hunter", false), hours("fisher", true));
    for (name, of) in &wild.fauna {
        let left = left_under(of, if of.card.in_water() { water } else { land });
        if left < 1.0 && of.card.is_game() {
            wild.now.insert(name.clone(), left);
        }
    }
    // Their hunters and their prey had the time to follow.
    let across = wild.across_km();
    for _ in 0..HUNTED_YEARS as u32 {
        let was: Vec<String> = wild.now.keys().cloned().collect();
        live_on(&wild.fauna, &mut wild.now, YEAR_DAYS, across);
        for name in was {
            let Some(of) = wild.fauna.get(&name) else {
                continue;
            };
            let effort = if of.card.in_water() { water } else { land };
            let kept = left_under(of, effort);
            if kept < 1.0 {
                let now = wild.now.entry(name).or_insert(1.0);
                *now = now.min(kept);
            }
        }
    }
}

/// The dice of a germ among the beasts of a site on a day.
fn dice(root: we_core::rng::Stream) -> impl FnMut() -> f64 {
    let mut k = 0u64;
    move || {
        k += 1;
        root.unit_at(k)
    }
}

/// \[NEW\] The open country of every site that is known lives on to `at`: its beasts eat, bear and are eaten, its fruit grows
/// again, and the germs of the beasts go round among them and in the herds by the law of all crowds (`we_body::contagion`). Gives
/// the beasts of the herds that died of them, by site.
pub fn live(st: &mut WorldState, or: &WorldOracles, at: Instant) -> Vec<(SiteId, u32)> {
    let mut out = Vec::new();
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for site in sites {
        let share = share_km2(st, site).unwrap_or(0.0);
        let root = stream(st.seed, D_WILD).sub(site).sub(at.minute().0);
        let Some(s) = st.sites.get_mut(site) else {
            continue;
        };
        let (people, beasts) = (people_near(s), s.sick.beasts);
        let Some(wild) = s.wild.as_mut() else {
            continue;
        };
        let from = *wild.lived.get_or_insert(at);
        let days = at.since(from).as_seconds_f64() / 86_400.0;
        if days < 0.5 {
            continue;
        }
        wild.lived = Some(at);
        let across = wild.across_km();
        live_on(&wild.fauna, &mut wild.now, days, across);
        wild.picked *= we_core::math::exp(-days / YEAR_DAYS);
        // The warm game of the land: how many there are on the share of the people, how thick, and how fast they come and go.
        let part = wild.wild_part(people);
        let (mut n, mut born) = (0.0, 0.0);
        for (name, of) in &wild.fauna {
            if of.card.warm >= 0.5 && of.card.is_game() && !of.card.in_water() {
                let x = of.per_km2 * part * wild.now.get(name).copied().unwrap_or(1.0);
                (n, born) = (n + x, born + x * of.young_a_day * YEAR_DAYS);
            }
        }
        let crowd = |people: f64, place: f64, births: f64| Crowd {
            people,
            place,
            births,
            visits: law::VISITS_YEAR,
            beasts: 0.0,
            wild: 0.0,
            air_c: None,
            strength: 1.0,
            clean_water: true,
        };
        let many = (n * share).floor();
        let of_wild = crowd(many, GROUP_KM2 * n, if n > 0.0 { born / n } else { 0.0 });
        let of_herd = crowd(beasts, beasts, HERD_BEARS);
        let (mut wild_dead, mut herd_dead) = (0.0, 0.0);
        for (id, spec) in &or.body.illnesses {
            let Some(germ) = in_beasts(spec) else {
                continue;
            };
            // Beyond the reach of the people there are others of them, and they hold it if such a crowd can.
            let there = Abroad {
                ill: BEASTS_ILL,
                held: across.is_some() && law::r0(&germ, &of_wild) > 1.0,
            };
            let roll = root.sub(*id);
            if spec.wild_leap > 0.0 {
                let begins = || Held::settled(&germ, &of_wild, there);
                let held = wild.sick.entry(*id).or_insert_with(begins);
                let away = if there.held { there } else { Abroad::default() };
                let mut u = dice(roll.sub("wild"));
                let toll = law::day(&germ, &of_wild, many, 0.0, away, false, held, days, &mut u);
                wild_dead += toll.over().max(0.0);
                let ill = if many > 0.0 { held.ill / many } else { 0.0 };
                s.sick.wilds.insert(*id, ill / BEASTS_ILL);
            }
            if spec.herd_leap > 0.0 && beasts >= 1.0 {
                let held = wild.herd_sick.entry(*id).or_default();
                let mut u = dice(roll.sub("herd"));
                let toll = law::day(
                    &germ, &of_herd, beasts, 0.0, there, false, held, days, &mut u,
                );
                herd_dead += toll.deaths;
                s.sick.herds.insert(*id, held.ill / beasts / BEASTS_ILL);
            }
        }
        if wild_dead > 0.0 && many > 0.0 {
            let left = 1.0 - (wild_dead / many).min(1.0);
            for (name, of) in &wild.fauna {
                if of.card.warm >= 0.5 && of.card.is_game() && !of.card.in_water() {
                    *wild.now.entry(name.clone()).or_insert(1.0) *= left;
                }
            }
        }
        if herd_dead >= 1.0 {
            out.push((site, herd_dead as u32));
        }
    }
    out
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
    // Its people live on the land they are counted for; where nobody counts them, on that of the cell.
    let theirs = (or.polity.as_ref())
        .and_then(|p| p.near(site, st.moment().year(), 0.0).ok())
        .and_then(|rows| rows.into_iter().find(|n| n.site == site))
        .map(|n| n.land_km2 * n.people.max(1) as f64);
    let mut out = WildSite {
        eco: None,
        biome,
        country,
        fauna: BTreeMap::new(),
        flora: BTreeMap::new(),
        land_km2: theirs.filter(|x| *x > 0.0).unwrap_or(land_km2),
        now: BTreeMap::new(),
        picked: 0.0,
        harvests: 0.0,
        lived: None,
        sick: BTreeMap::new(),
        herd_sick: BTreeMap::new(),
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
    let lands = lands_at(
        planet,
        planet
            .cell(planet.nearest(s.lat, s.lon))
            .map_or(-1, |c| c.land_id),
    );
    out.flora = stands(&model.plants, lands, t_c, damp, grows, false);
    (out.flora).extend(stands(&model.plants, lands, t_c, damp, water_grows, true));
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
    // Each water has its own: what is eaten there is shared by those who can live in it.
    kinds.retain(|_, c| c.lands & lands != 0 && !if salt { c.fresh } else { c.sea });
    for (food, wet) in [(&land, false), (&water, true)] {
        let live = we_body::animals::per_km2(&web, &kinds, &country, food, wet);
        out.fauna.extend(live.into_iter().filter_map(|(name, n)| {
            let stock = we_body::animals::wild_stock(&web, kinds.get(&name)?, t_c, n);
            Some((name, stock))
        }));
    }
    let guests = guests(out.fauna.values().map(|s| &s.card));
    for s in out.flora.values_mut() {
        s.guests = guests;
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
    fn who_is_hunted_is_missing_and_a_town_lies_where_beasts_lived() {
        let t = table();
        let per_km2 = [
            ("rodent", 300.0),
            ("predator", 0.3),
            ("fish", 800.0),
            ("ant", 1.0e8),
        ];
        let stock = |n: &str, x: f64| we_body::animals::wild_stock(&t.web, &t.given[n], 10.0, x);
        let mut wild = WildSite {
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
            land_km2: 100.0,
            now: BTreeMap::new(),
            picked: 0.0,
            harvests: 0.0,
            lived: None,
            sick: BTreeMap::new(),
            herd_sick: BTreeMap::new(),
        };
        let land = game(&wild, 0.0, false);
        assert_eq!(land.len(), 2, "no fish and no ants");
        assert_eq!(
            (land["rodent"].per_km2, land["predator"].per_km2),
            (300.0, 0.3)
        );
        let water = game(&wild, 0.0, true);
        assert_eq!((water.len(), water["fish"].per_km2), (1, 800.0));
        // Half of the country within reach is fields and yards.
        let town = game(&wild, 5000.0, false);
        assert!((town["rodent"].per_km2 - 150.0).abs() < 1e-9);
        wild.now.insert("rodent".into(), 0.5);
        let after = game(&wild, 0.0, false)["rodent"];
        assert_eq!((after.per_km2, after.full_km2), (150.0, 300.0));
        // They grow back by their own young, and nobody comes from nothing.
        live_on(&wild.fauna, &mut wild.now, 3650.0, None);
        assert!(wild
            .now
            .get("rodent")
            .is_none_or(|x| (0.8..1.2).contains(x)));
        wild.now.insert("rodent".into(), 0.0);
        live_on(&wild.fauna, &mut wild.now, 3650.0, None);
        assert_eq!(wild.now["rodent"], 0.0);
    }
}
