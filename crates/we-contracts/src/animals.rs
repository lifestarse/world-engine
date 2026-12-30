//! The animals of the open country as data: one table for everybody who asks who lives where, what a grown one weighs on
//! the Earth, how long it lives, how fast it goes and what it eats. There are no densities here: how many live on a km2
//! follows from what grows there, by the law in `we_body::animals::per_km2`; and what one weighs elsewhere follows from
//! the gravity, the air and the warmth, by `we_body::animals::fauna`.
//!
//! Sources of `web`: heat of dry plants Peters 1983; three times the resting use for a life in the open Nagy
//! 2005; what goes into growth Humphreys 1979; cold blood against warm at one temperature, and its 0.65 eV, Gillooly et
//! al. 2001; heat of flesh Peters 1983; how far the young go, that of mammals that eat plants, Sutherland et al. 2000
//! \[unverified\]. The parts of the food each kind finds are chosen so that a country of the Earth has about its measured
//! numbers; they, the speeds and the stomachs are estimates \[A\] \[unverified\].

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const ANIMALS_JSON: &str = include_str!("../data/animals.json");

/// The word of a diet for thinking beings, which have no row here.
pub const SAPIENT: &str = "sapient";
/// The word of a diet for what grows: leaves, seeds, algae.
pub const PLANTS: &str = "plants";
/// The word of a diet for what grew and nobody ate alive.
pub const DEAD: &str = "dead";

/// Where a kind lives.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Land,
    /// It flies, over the land.
    Air,
    Water,
}

/// One kind of animal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalRow {
    /// Mean mass of a grown one on the Earth at 15 C.
    pub kg: f64,
    /// It keeps its body warm.
    pub warm: bool,
    pub lifespan_y: f64,
    pub speed_m_min: f64,
    pub medium: Medium,
    /// Mean yearly temperatures it can live in, C.
    pub t_c: (f64, f64),
    /// Least rain of a year it can live with, mm.
    pub rain_mm: f64,
    /// What the stomach holds, kg per kg of the animal \[unverified\].
    pub stomach: f64,
    /// It lives in the salt water of a sea and in no other.
    #[serde(default)]
    pub sea: bool,
    /// What it eats: `PLANTS`, `DEAD`, other rows or `SAPIENT`, each with the part of all that food of a country which this
    /// kind finds. Nobody lives on thinking beings: their part is 0.
    pub eats: BTreeMap<String, f64>,
}

impl AnimalRow {
    /// It lives on animals alone.
    pub fn hunts(&self) -> bool {
        !self.eats.contains_key(PLANTS) && !self.eats.contains_key(DEAD)
    }
}

/// How food becomes animals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Web {
    /// Heat in a kg of dry plants.
    pub plant_kcal_kg: f64,
    /// What a life in the open takes against rest.
    pub active: f64,
    /// Part of the digested food that becomes new flesh; the rest is burnt.
    pub warm_grows: f64,
    pub cold_grows: f64,
    /// Part of the eaten food that is digested.
    pub digests_plants: f64,
    pub digests_dead: f64,
    pub digests_flesh: f64,
    /// What cold blood burns against warm blood at the same temperature, and how that goes with the temperature, eV.
    pub cold_need: f64,
    pub cold_ev: f64,
    /// Colder than this cold blood sleeps instead of living, C.
    pub cold_least_c: f64,
    /// Fewer grown ones than this in their country die out.
    pub least_kind: f64,
    /// Heat in a kg of an animal.
    pub flesh_kcal_kg: f64,
    /// Half of the young settle farther from home than `stray_km` times the mass in kg to the power `stray_exp`.
    pub stray_km: f64,
    pub stray_exp: f64,
}

/// How thick a wild kind stands on a km2 of its country, and how it fills a gap there.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WildStock {
    pub per_km2: f64,
    /// New grown ones of a day for each that lives.
    pub young_a_day: f64,
    /// Half of them settle farther from home than this.
    pub stray_km: f64,
}

/// The whole table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalTable {
    pub web: Web,
    /// Part of what grows in a country of this biome that is no wood and stands low enough to be eaten; others: all.
    pub reach: BTreeMap<String, f64>,
    pub kinds: BTreeMap<String, AnimalRow>,
}

/// Walks down the prey of a kind; true when it comes back to one it is on.
fn eats_itself<'a>(
    kinds: &'a BTreeMap<String, AnimalRow>,
    name: &'a str,
    on: &mut Vec<&'a str>,
) -> bool {
    if on.contains(&name) {
        return true;
    }
    on.push(name);
    let round = kinds
        .get(name)
        .is_some_and(|r| r.eats.keys().any(|f| eats_itself(kinds, f, on)));
    on.pop();
    round
}

fn read(text: &str) -> Result<AnimalTable, String> {
    let table: AnimalTable = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let positive = |of: &str, field: &str, v: f64| {
        (v.is_finite() && v > 0.0)
            .then_some(())
            .ok_or_else(|| format!("{of}.{field}: finite and above 0"))
    };
    let part = |of: &str, field: &str, v: f64| {
        (0.0..=1.0)
            .contains(&v)
            .then_some(())
            .ok_or_else(|| format!("{of}.{field}: from 0 to 1"))
    };
    let w = &table.web;
    for (field, v) in [
        ("plant_kcal_kg", w.plant_kcal_kg),
        ("active", w.active),
        ("cold_need", w.cold_need),
        ("cold_ev", w.cold_ev),
        ("least_kind", w.least_kind),
        ("flesh_kcal_kg", w.flesh_kcal_kg),
        ("stray_km", w.stray_km),
        ("stray_exp", w.stray_exp),
    ] {
        positive("web", field, v)?;
    }
    for (field, v) in [
        ("warm_grows", w.warm_grows),
        ("cold_grows", w.cold_grows),
        ("digests_plants", w.digests_plants),
        ("digests_dead", w.digests_dead),
        ("digests_flesh", w.digests_flesh),
    ] {
        part("web", field, v)?;
    }
    for (biome, v) in &table.reach {
        part("reach", biome, *v)?;
    }
    let mut taken: BTreeMap<(&str, bool), f64> = BTreeMap::new();
    for (name, r) in &table.kinds {
        positive(name, "kg", r.kg)?;
        positive(name, "lifespan_y", r.lifespan_y)?;
        positive(name, "speed_m_min", r.speed_m_min)?;
        positive(name, "stomach", r.stomach)?;
        part(name, "stomach", r.stomach)?;
        if !(r.t_c.0 < r.t_c.1) {
            return Err(format!("{name}.t_c: from the colder to the warmer"));
        }
        let water = r.medium == Medium::Water;
        for (food, v) in &r.eats {
            part(name, food, *v)?;
            let known = [SAPIENT, PLANTS, DEAD].contains(&food.as_str());
            if !known && !table.kinds.contains_key(food) {
                return Err(format!("{name}.eats: no row \"{food}\""));
            }
            // Land and water have plants of their own.
            *taken.entry((food, water)).or_default() += v;
        }
        if eats_itself(&table.kinds, name, &mut Vec::new()) {
            return Err(format!("{name}.eats: it eats its own eaters"));
        }
    }
    if let Some(((food, _), v)) = taken.iter().find(|(_, v)| **v > 1.0) {
        return Err(format!("{food}: {v} of it is eaten"));
    }
    Ok(table)
}

static TABLE: OnceLock<Result<AnimalTable, String>> = OnceLock::new();

/// The embedded table, checked once.
#[allow(clippy::panic)]
pub fn table() -> &'static AnimalTable {
    match TABLE.get_or_init(|| read(ANIMALS_JSON)) {
        Ok(t) => t,
        Err(e) => panic!("the embedded table of animals is invalid: {e}"),
    }
}

/// The kinds of the embedded table by name.
pub fn animals() -> &'static BTreeMap<String, AnimalRow> {
    &table().kinds
}
