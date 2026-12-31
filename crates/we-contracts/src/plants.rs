//! \[NEW\] The plants of a planet: one card for a kind of plant, whoever gave it. On a planet with a life of its own the cards are
//! read off the green kinds of its tree of life (`we_cosmos::life::flora`); the Earth preset has given plants (`given`), as it has
//! given beasts. Nothing here goes by a name: what a plant gives, whether it can be eaten, burnt, woven or sown and what the
//! animals find on it follows from the numbers of its card, and how much of it grows on a place is its part of what grows
//! there at all: the parts of all kinds make that growth and no more (`stands`).
//!
//! The numbers of the given plants and the rules marked so are estimates \[A\] \[unverified\].

use crate::animals::{all_lands, DEAD, DRIFT, FOODS, GREEN, PLACES, RICH, WATER};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_core::math;

pub const PLANTS_JSON: &str = include_str!("../data/plants.json");

/// \[NEW\] One kind of plant as the world knows it. Traits without a unit go from 0 (none) to 1.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantCard {
    /// Dry mass of a grown one, kg, and its height, m.
    pub kg: f64,
    pub height_m: f64,
    /// Where its growth goes; the four make 1.
    pub leaf: f64,
    pub root: f64,
    pub wood: f64,
    pub seed: f64,
    pub life_y: f64,
    /// The part of its root that is a store for the next season.
    #[serde(default)]
    pub keeps: f64,
    /// Dry mass of one seed, g.
    pub seed_g: f64,
    /// The part of its seed that is flesh for those who carry it off.
    #[serde(default)]
    pub flesh: f64,
    /// How dense the seed or the store is: from watery, 0, over starch to fat, 1.
    pub rich: f64,
    /// Poison and thorns against those who eat it.
    #[serde(default)]
    pub bitter: f64,
    /// Long fibres in a stalk that is no wood.
    #[serde(default)]
    pub fibre: f64,
    /// It feeds guests in its roots that bind nitrogen of the air.
    #[serde(default)]
    pub binds: f64,
    /// \[NEW\] The part of what goes into its seed that is flower: its show, and the nectar for those who carry its pollen.
    #[serde(default)]
    pub nectar: f64,
    /// \[NEW\] The part of what goes into its roots that it hands on to the fungi that live in them and drink for it.
    #[serde(default)]
    pub fungi: f64,
    /// Yearly means it lives in, C, and how wet a land it wants (`wetness`).
    pub t_c: (f64, f64),
    pub wet: (f64, f64),
    /// It grows above this, and dies of a frost below that while it is green, C.
    pub grows_c: f64,
    pub frost_c: f64,
    /// Warmth over `grows_c` from the sprout to the ripe seed, degree-days.
    pub gdd: f64,
    #[serde(default)]
    pub in_water: bool,
    /// Its part of all that grows on the land (or in the water) of the planet.
    pub takes: f64,
    /// \[NEW\] The lands it grows on, a bit for each ([`crate::animals::lands_of`]).
    #[serde(default = "all_lands")]
    pub lands: u8,
}

/// The plants of a planet by name.
pub type Flora = BTreeMap<String, PlantCard>;

/// A kind of plant on a place: what grows of it in a year, g of dry matter per m2.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlantStand {
    pub g_m2: f64,
    /// \[NEW\] How busy the carriers of pollen are there ([`guests`]).
    #[serde(default)]
    pub guests: f64,
    pub card: PlantCard,
}

/// What people get from a part of a plant.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Gift {
    /// The key of the thing in the table of make-ups; flax is no food.
    pub good: &'static str,
    /// The part of the growth of the plant that it is.
    pub part: f64,
    /// It lies in the ground.
    pub dug: bool,
}

/// \[A\] What is more bitter than this nobody eats.
const TOO_BITTER: f64 = 0.4;
/// \[A\] From this height on a plant is a tree for those who stand under it, m.
const TREE_M: f64 = 4.0;
/// \[A\] The part of the leaves that a mouth finds before they fall, and what poison and thorns keep of that; the part of the
/// seeds and of the stores that is found.
const LEAF_FOUND: f64 = 0.9;
const BITTER_SAVES: f64 = 0.8;
const SEED_FOUND: f64 = 0.4;
const STORE_FOUND: f64 = 0.35;
/// \[A\] What drifts: a body lighter than this, dry, kg. What of it is eaten alive, and its spores.
const DRIFT_KG: f64 = 1.0e-6;
const DRIFT_EATEN: f64 = 0.54;
const DRIFT_SPORES: f64 = 0.03;
/// \[NEW\] \[A\] The part of the nectar that somebody finds before it dries, and of what the root fungi get that comes up as
/// mushrooms.
const NECTAR_FOUND: f64 = 0.6;
const MUSHROOMS: f64 = 0.015;
/// \[A\] A plant that is this part of what grows round it loses half of its pollen to the wind; what it does with its own; the
/// height above which no drop of water bears it over, m; the flower that keeps half of its pollen for its guests; and how
/// far the guests of a land come round.
const WIND_PART: f64 = 0.03;
const OWN_POLLEN: f64 = 0.25;
const SWIMS_M: f64 = 0.03;
const STICKY: f64 = 0.05;
const ROUNDS: f64 = 25.0;

/// \[NEW\] The part of the flowers of a plant that come to seed. Its pollen goes with the wind, which finds the common plant and
/// not the rare one; or with `guests` ([`crate::animals::visits`]), who go from one flower to the next like it however far
/// it stands, and are paid in `nectar`: what sticks to them does not fly. Where it is wet the lowest have water to swim in.
pub fn comes_to_seed(nectar: f64, height_m: f64, wet: f64, part: f64, guests: f64) -> f64 {
    let kept = nectar / (nectar + STICKY);
    let wind = part / (part + WIND_PART) * (1.0 - kept);
    let carried = kept * (1.0 - math::exp(-ROUNDS * guests));
    let swims = wet * SWIMS_M / (SWIMS_M + height_m);
    1.0 - (1.0 - OWN_POLLEN) * (1.0 - wind) * (1.0 - carried) * (1.0 - swims)
}

impl PlantCard {
    pub fn is_tree(&self) -> bool {
        !self.in_water && self.height_m >= TREE_M && self.wood > 0.1
    }
    /// It stands on soft stalks, low enough for a hand and a sickle.
    pub fn is_herb(&self) -> bool {
        !self.in_water && self.height_m < TREE_M && self.wood < 0.1
    }
    /// The part of its leaves and fruit that hangs above those who stand on the ground.
    pub fn above(&self) -> f64 {
        let h = self.height_m;
        h * h / (h * h + 4.0)
    }
    /// \[NEW\] The parts of its growth that are nectar and show, and the most that ripens of it as seed and fruit.
    pub fn blooms(&self) -> f64 {
        self.seed * self.nectar
    }
    pub fn ripens(&self) -> f64 {
        self.seed - self.blooms()
    }
    /// \[NEW\] The part of its growth that comes up at its roots as mushrooms.
    pub fn mushrooms(&self) -> f64 {
        self.root * self.fungi * MUSHROOMS
    }
    /// \[NEW\] The part of its flowers that come to seed where it is this `part` of what grows ([`comes_to_seed`]).
    pub fn sets(&self, part: f64, guests: f64) -> f64 {
        let wet = 0.5 * (self.wet.0 + self.wet.1);
        comes_to_seed(self.nectar, self.height_m, wet, part, guests)
    }
    /// Its seed as a food: soft flesh, else a fat, a fat-free or a protein-rich kernel.
    pub fn fruit(&self) -> Option<Gift> {
        let good = match () {
            _ if self.in_water || self.bitter > TOO_BITTER || self.seed <= 0.0 => return None,
            _ if self.flesh >= 0.4 && self.height_m < TREE_M => "berries",
            _ if self.flesh >= 0.4 => "fruit",
            _ if self.rich >= 0.7 => "nuts",
            // Too fine to be gathered: dust.
            _ if self.seed_g < 1.0e-4 => return None,
            _ if self.binds >= 0.5 => "peas",
            _ => "grain",
        };
        Some(Gift {
            good,
            part: self.ripens(),
            dug: false,
        })
    }
    /// The store in its root as a food.
    pub fn store(&self) -> Option<Gift> {
        let part = self.root * self.keeps;
        let eaten = !self.in_water && self.bitter <= TOO_BITTER && self.keeps >= 0.3;
        eaten.then_some(Gift {
            good: if self.rich >= 0.3 { "potato" } else { "turnip" },
            part,
            dug: true,
        })
    }
    /// Its stalk as a thread.
    pub fn thread(&self) -> Option<Gift> {
        (self.is_herb() && self.fibre >= 0.5).then_some(Gift {
            good: "flax",
            part: self.leaf * self.fibre,
            dug: false,
        })
    }
    /// Young leaves for the pot.
    pub fn greens(&self) -> Option<Gift> {
        (self.is_herb() && self.bitter < 0.2 && self.fibre < 0.25 && self.height_m >= 0.05)
            .then_some(Gift {
                good: "herbs",
                part: self.leaf * 0.1,
                dug: false,
            })
    }
    /// What the one who is no judge of plants risks with it: bitter kinds look like this one \[A\].
    pub fn risk(&self) -> f64 {
        0.02 + 0.3 * self.bitter
    }
    /// What it is of the food of the animals, by food and place; the parts make 1. What nobody eats of the living plant dies and
    /// is eaten by those who live on the dead.
    pub fn feeds(&self) -> [[f64; PLACES]; FOODS - 1] {
        let mut out = [[0.0; PLACES]; FOODS - 1];
        if self.in_water {
            if self.kg < DRIFT_KG {
                (out[DRIFT][WATER], out[RICH][WATER]) = (DRIFT_EATEN, DRIFT_SPORES);
            } else {
                out[GREEN][WATER] = LEAF_FOUND * (1.0 - BITTER_SAVES * self.bitter);
            }
            out[DEAD][WATER] = 1.0 - out[DRIFT][WATER] - out[RICH][WATER] - out[GREEN][WATER];
            return out;
        }
        let [ground, under, high] = [WATER + 1, WATER + 2, WATER + 3];
        let up = self.above();
        let green = self.leaf * LEAF_FOUND * (1.0 - BITTER_SAVES * self.bitter);
        let fruit = self.ripens() * SEED_FOUND + self.blooms() * NECTAR_FOUND;
        let store = self.root * self.keeps * STORE_FOUND;
        (out[GREEN][ground], out[GREEN][high]) = (green * (1.0 - up), green * up);
        (out[RICH][ground], out[RICH][high]) = (fruit * (1.0 - up), fruit * up);
        out[RICH][under] = store;
        let dead_root = self.root - store;
        let dead = 1.0 - green - fruit - store - dead_root;
        // Dead wood and leaves hang in the crowns a while, a third of them long enough to be eaten there \[A\].
        out[DEAD] = [0.0, dead * (1.0 - 0.3 * up), dead_root, dead * 0.3 * up];
        out
    }
}

/// How wet a land is, 0 (none) to 1: its rain against rain and thirst of the air, which goes with the warmth (Holdridge 1947:
/// 58.93 mm a year for each degree).
pub fn wetness(rain_mm_y: f64, t_c: f64) -> f64 {
    let rain = rain_mm_y.max(0.0);
    let thirst = 58.93 * t_c.max(1.0);
    rain / (rain + thirst)
}

/// How well a place in the range suits, 1 in its middle to 0 at its ends.
fn suits(x: f64, (low, high): (f64, f64)) -> f64 {
    let half = 0.5 * (high - low);
    (1.0 - (x - low - half).abs() / half.max(1.0e-9)).max(0.0)
}

/// The kinds of the `lands` the place lies on that grow on its land (or in its water), where `g_m2` grows in a year, with what grows of each: its part
/// of the planet, as far as the warmth and the water suit it. Together they are what grows there. Where none is at home the
/// nearest ones hold out: something does grow there.
pub fn stands(
    plants: &Flora,
    lands: u8,
    t_c: f64,
    wet: f64,
    g_m2: f64,
    water: bool,
) -> BTreeMap<String, PlantStand> {
    let of = || {
        let here = |c: &PlantCard| c.in_water == water && c.lands & lands != 0;
        plants.iter().filter(move |(_, c)| here(c))
    };
    let part =
        |c: &PlantCard| c.takes * suits(t_c, c.t_c) * if water { 1.0 } else { suits(wet, c.wet) };
    let far = |c: &PlantCard| {
        let off = |x: f64, r: (f64, f64)| (x - 0.5 * (r.0 + r.1)).abs();
        off(t_c, c.t_c) / 10.0 + if water { 0.0 } else { off(wet, c.wet) / 0.3 }
    };
    let mut parts: Vec<(&String, &PlantCard, f64)> = of().map(|(n, c)| (n, c, part(c))).collect();
    let mut all = math::sum_neumaier(parts.iter().map(|p| p.2));
    if !(all > 0.0) {
        for (_, c, x) in &mut parts {
            *x = c.takes * math::exp(-far(c) * far(c));
        }
        all = math::sum_neumaier(parts.iter().map(|p| p.2));
    }
    if !(all > 0.0 && g_m2 > 0.0) {
        return BTreeMap::new();
    }
    parts
        .into_iter()
        .filter(|(_, _, x)| *x > 0.0)
        .map(|(n, c, x)| {
            let stand = PlantStand {
                g_m2: g_m2 * x / all,
                guests: 0.0,
                card: *c,
            };
            (n.clone(), stand)
        })
        .collect()
}

/// \[NEW\] The part of the flowers of each plant of a place that come to seed there.
pub fn seeded(flora: &BTreeMap<String, PlantStand>) -> impl Fn(&PlantStand) -> f64 {
    let on_land = flora.values().filter(|s| !s.card.in_water);
    let all = math::sum_neumaier(on_land.map(|s| s.g_m2));
    move |s| {
        let part = if all > 0.0 { s.g_m2 / all } else { 0.0 };
        s.card.sets(part.min(1.0), s.guests)
    }
}

/// The parts of what grows on the land and in the water of a planet that each food of the animals is, by place. Nothing is
/// eaten that did not grow: the parts of the land make 1, and so do those of the water. Each plant comes with how much of it
/// grows, against the others of its side.
pub fn lies<'a>(
    plants: impl IntoIterator<Item = (&'a PlantCard, f64)>,
) -> [[f64; PLACES]; FOODS - 1] {
    let mut out = [[0.0; PLACES]; FOODS - 1];
    let mut all = [0.0; 2];
    for (c, grows) in plants {
        all[usize::from(c.in_water)] += grows;
        for (row, of) in out.iter_mut().zip(c.feeds()) {
            for (x, part) in row.iter_mut().zip(of) {
                *x += grows * part;
            }
        }
    }
    for row in &mut out {
        for (p, x) in row.iter_mut().enumerate() {
            let all = all[usize::from(p == WATER)];
            *x = if all > 0.0 { *x / all } else { 0.0 };
        }
    }
    out
}

fn read(text: &str) -> Result<Flora, String> {
    let given: Flora = serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (name, c) in &given {
        let parts = [c.leaf, c.root, c.wood, c.seed];
        if !((parts.iter().sum::<f64>() - 1.0).abs() < 1.0e-6) || parts.iter().any(|x| *x < 0.0) {
            return Err(format!("{name}: leaf, root, wood and seed make 1"));
        }
        let above_0 = [c.kg, c.height_m, c.life_y, c.seed_g, c.gdd];
        if !above_0.iter().all(|x| x.is_finite() && *x > 0.0) {
            return Err(format!(
                "{name}: a mass, a height, a life or a warmth is not above 0"
            ));
        }
        if !(c.t_c.0 < c.t_c.1 && c.wet.0 < c.wet.1) {
            return Err(format!("{name}: a range goes from the lower to the higher"));
        }
        let of_1 = [
            c.keeps, c.flesh, c.rich, c.bitter, c.fibre, c.binds, c.nectar, c.fungi, c.takes,
        ];
        if !of_1.iter().all(|x| (0.0..=1.0).contains(x)) {
            return Err(format!("{name}: a trait is not from 0 to 1"));
        }
    }
    for water in [false, true] {
        let all: f64 = (given.values().filter(|c| c.in_water == water))
            .map(|c| c.takes)
            .sum();
        if !((all - 1.0).abs() < 1.0e-6) {
            return Err(format!(
                "the plants (water {water}) are {all} of what grows"
            ));
        }
    }
    Ok(given)
}

static GIVEN: OnceLock<Result<Flora, String>> = OnceLock::new();

/// The plants the Earth preset is given, checked once.
#[allow(clippy::panic)]
pub fn given() -> &'static Flora {
    match GIVEN.get_or_init(|| read(PLANTS_JSON)) {
        Ok(t) => t,
        Err(e) => panic!("the embedded table of plants is invalid: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animals::ALL_LANDS;

    /// The wind serves the common plant, guests the rare one that pays them, and a field of such flowers without them stays
    /// half empty.
    #[test]
    fn a_flower_pays_where_its_kind_is_rare() {
        let sets =
            |nectar: f64, part: f64, guests: f64| comes_to_seed(nectar, 1.0, 0.5, part, guests);
        assert!(sets(0.0, 0.3, 0.1) > sets(0.0, 0.01, 0.1));
        assert!(sets(0.2, 0.01, 0.1) > 1.5 * sets(0.0, 0.01, 0.1));
        assert!(sets(0.2, 1.0, 0.0) < 0.6 && sets(0.0, 1.0, 0.0) > 0.9);
    }

    /// What a plant gives follows from its body.
    #[test]
    fn a_card_says_what_a_plant_gives() {
        let p = given();
        let fruit = |n: &str| p[n].fruit().map(|g| g.good);
        assert_eq!(fruit("wheat"), Some("grain"));
        assert_eq!(fruit("peas"), Some("peas"));
        assert_eq!(fruit("hazel"), Some("nuts"));
        assert_eq!(fruit("bilberry"), Some("berries"));
        assert_eq!(p["potato"].store().map(|g| g.good), Some("potato"));
        assert_eq!(p["turnip"].store().map(|g| g.good), Some("turnip"));
        assert_eq!(p["flax"].thread().map(|g| g.good), Some("flax"));
        assert!(p["oak"].is_tree() && p["wheat"].is_herb());
    }

    /// The kinds of a place are together what grows there, wherever it is.
    #[test]
    fn the_parts_make_the_growth() {
        for (t, wet, g) in [
            (10.0, 0.6, 1200.0),
            (25.0, 0.1, 90.0),
            (-15.0, 0.9, 40.0),
            (45.0, 0.0, 5.0),
        ] {
            let all: f64 = stands(given(), ALL_LANDS, t, wet, g, false)
                .values()
                .map(|s| s.g_m2)
                .sum();
            assert!((all - g).abs() < 1.0e-9 * g, "{t}: {all}");
        }
        let l = lies(given().values().map(|c| (c, c.takes)));
        for water in [false, true] {
            let at = |p: usize| (p == WATER) == water;
            let all: f64 = l
                .iter()
                .flat_map(|r| r.iter().enumerate())
                .filter(|(p, _)| at(*p))
                .map(|(_, x)| x)
                .sum();
            assert!((all - 1.0).abs() < 1.0e-9);
        }
    }
}
