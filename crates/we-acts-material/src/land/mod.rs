//! Family LAND_ANIMALS (s12 3.6): agriculture, forestry, foraging, hunting, trapping, fishing,
//! husbandry, and beasts' own acts.
//!
//! The only family of this group with its OWN PERSISTENT STATE ('LandStore': plots, trees, herd
//! records, butchering work, traps, sheaves lots, forage counters, traces, processes) and a DAILY TICK
//! (crop growth, weeds, soil moisture, traps, trace decay, forage regrowth). The herd record in the
//! store is the single source of truth for a creature's husbandry state (s12 7). An animal that died is
//! a thing of the world like any other: the acts only say that it fell (`MatEffect::Fallen`) or was cut.

pub mod data;
pub mod earth;
pub mod ground;
pub mod herd;
pub mod keep;
pub mod kinds;
pub mod ops;
#[cfg(test)]
mod tests;
pub mod tick;

pub use data::{data, LaClass, ToolAlt};
pub use ground::{End, Ground, GroundDay, Matter, Standing};
pub use herd::{beast_number, HerdBody, HerdBook, HerdNews};
pub use keep::{
    herd_gives, herd_pays, keep_herd, past_herd, tame_one, too_many, Care, Herders, Kept,
};
pub use kinds::Wild;
pub use ops::{run_step, StepEnv, StepResult};
pub use tick::{
    beast_step, carry_dung, daily, far_days, leave_field, offer, past_field, sheaves_lost,
    widen_field, work_plot, DayWeather, LaOption,
};

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts::SnowPack;
use we_contracts::actions::EntityId;
use we_contracts::animals::{AnimalCard, WildStock};
use we_contracts::env::GroundHarm;
use we_core::id::ActorId;
use we_core::scale::{Degree, Difficulty};

/// Seconds a refused attempt costs (TRY_S = min(20 s, step)).
pub const TRY_S: f64 = 20.0;
/// Default plot area: a quarter hectare.
pub const PLOT_M2: f64 = 2500.0;
/// Ground around a place that its game lives on: radius 1 km, km2 [unverified].
pub const GAME_AREA_KM2: f64 = std::f64::consts::PI;
/// Spec of the remains of an animal.
pub const CARCASS: &str = "carcass";
/// Spec of the remains of a person.
pub const BODY: &str = "body";
/// Ops whose speed follows walking speed.
pub const WALK_OPS: &[&str] = &[
    "till", "sow", "water", "herd", "lead", "hunt", "gather", "graze",
];
/// Ops whose place-kind patient makes the place owner the victim.
pub const PLACE_OPS: &[&str] = &[
    "till", "sow", "weed", "water", "gather", "fell", "hunt", "trap_set", "fish",
];

/// What an act is done to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaRef {
    Plot(EntityId),
    /// tree:<place>:<n>.
    Tree(EntityId, u32),
    Forage(EntityId, String),
    Creature(EntityId),
    Herd(Vec<EntityId>),
    /// Remains at hand (an item of spec `CARCASS`, or `BODY` when named).
    Carcass(EntityId),
    Trap(u64),
    Water(EntityId),
    Tracks(EntityId),
    Place(EntityId),
    Myself,
    Person(EntityId),
    /// A lot of sheaves (item:sheaves).
    Lot(u64),
}

impl LaRef {
    pub fn kind(&self) -> &'static str {
        match self {
            LaRef::Plot(_) => "plot",
            LaRef::Tree(..) => "tree",
            LaRef::Forage(..) => "forage",
            LaRef::Creature(_) => "creature",
            LaRef::Herd(_) => "herd",
            LaRef::Carcass(_) => "carcass",
            LaRef::Trap(_) => "trap",
            LaRef::Water(_) => "water",
            LaRef::Tracks(_) => "tracks",
            LaRef::Place(_) => "place",
            LaRef::Myself => "self",
            LaRef::Person(_) => "person",
            LaRef::Lot(_) => "item:sheaves",
        }
    }
    fn place_kind(&self) -> bool {
        matches!(
            self,
            LaRef::Plot(_)
                | LaRef::Tree(..)
                | LaRef::Forage(..)
                | LaRef::Water(_)
                | LaRef::Tracks(_)
                | LaRef::Place(_)
        )
    }
}

/// The actor's body view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaActor {
    pub id: ActorId,
    pub human: bool,
    pub alive: bool,
    pub conscious: bool,
    pub asleep: bool,
    pub hands: u8,
    pub free_hands: u8,
    /// Species grip 0..1 (human 1).
    pub grip: f64,
    pub grip_kg: f64,
    /// standing | sitting | lying | kneeling.
    pub posture: String,
    pub pain: f64,
    pub effort: f64,
    pub cold: f64,
    pub shivering: bool,
    pub speed_mult: f64,
    /// Skill levels 0..100 by skill name.
    pub skills: BTreeMap<String, f64>,
    pub can: BTreeSet<String>,
    pub diet: Option<String>,
    pub behave: Vec<String>,
    pub hungry: bool,
    pub breeding: bool,
    pub kg: f64,
    /// Species class of a beast actor.
    pub sp: Option<String>,
}

impl LaActor {
    pub fn human(id: ActorId) -> LaActor {
        LaActor {
            id,
            human: true,
            alive: true,
            conscious: true,
            asleep: false,
            hands: 2,
            free_hands: 2,
            grip: 1.0,
            grip_kg: 40.0,
            posture: "standing".into(),
            pain: 0.0,
            effort: 1.0,
            cold: 0.0,
            shivering: false,
            speed_mult: 1.0,
            skills: BTreeMap::new(),
            can: BTreeSet::new(),
            diet: None,
            behave: Vec::new(),
            hungry: false,
            breeding: false,
            kg: 70.0,
            sp: None,
        }
    }
    /// A beast actor of a kind (diet, behaviours, dig ability from its card).
    pub fn beast(id: ActorId, sp: &str, card: &AnimalCard, kg: f64) -> LaActor {
        let diet = Some(card.diet().to_string());
        let behave: Vec<String> = card.behaves().into_iter().map(String::from).collect();
        let mut can = BTreeSet::new();
        if behave.iter().any(|b| b == "dig") {
            can.insert("dig".to_string());
        }
        LaActor {
            human: false,
            hands: 0,
            free_hands: 0,
            grip: 0.0,
            grip_kg: 0.0,
            diet,
            behave,
            can,
            kg,
            sp: Some(sp.into()),
            ..LaActor::human(id)
        }
    }
}

/// An item the actor holds or sees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaItem {
    pub id: EntityId,
    pub spec: String,
    pub kind: Option<String>,
    pub kg: f64,
    /// Crop id of a seed item.
    pub crop: Option<String>,
    pub in_hand: bool,
    #[serde(default)]
    pub owner: Option<ActorId>,
    /// A broken thing is no working tool (DECISIONS 40); as patient or material it stays what it is.
    #[serde(default)]
    pub broken: bool,
}

impl LaItem {
    pub fn new(id: EntityId, spec: &str, kg: f64) -> LaItem {
        LaItem {
            id,
            spec: spec.into(),
            kind: None,
            kg,
            crop: None,
            in_hand: true,
            owner: None,
            broken: false,
        }
    }
    /// Tags: tool row, item kind, seed items, fodder. What the thing is, whole or broken;
    /// what it can do as a tool is in `tool_tags`.
    pub fn tags(&self) -> BTreeSet<String> {
        let d = data();
        let mut t: BTreeSet<String> = d
            .tools
            .tools
            .get(&self.spec)
            .map(|x| x.tags.iter().cloned().collect())
            .unwrap_or_default();
        match self.kind.as_deref() {
            Some("rope") => {
                t.extend(["bind", "lead", "snare_cord", "harness_poor"].map(String::from))
            }
            Some("food") => {
                t.insert("feed".into());
            }
            Some("container") => {
                t.insert("container".into());
            }
            _ => {}
        }
        if self.crop.is_some() {
            t.insert("seed".into());
            t.insert("feed".into());
        }
        if ["hay", "straw", "grain"].contains(&self.spec.as_str()) {
            t.insert("feed".into());
        }
        t
    }
    /// The tags the thing has as a tool: none when it is broken.
    pub fn tool_tags(&self) -> BTreeSet<String> {
        if self.broken {
            return BTreeSet::new();
        }
        self.tags()
    }
    /// Quality as a tool (percent): a broken thing gives no bonus.
    pub fn quality(&self) -> f64 {
        if self.broken {
            return 0.0;
        }
        data()
            .tools
            .tools
            .get(&self.spec)
            .map_or(0.0, |t| t.quality)
    }
    /// Litres it holds as a vessel: None when it is broken or no vessel.
    pub fn cap_l(&self) -> Option<f64> {
        if self.broken {
            return None;
        }
        data().tools.tools.get(&self.spec).and_then(|t| t.cap_l)
    }
}

/// A creature the actor perceives (body facts; husbandry state lives in the store).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaCreature {
    pub id: EntityId,
    pub sp: String,
    /// \[NEW\] Its kind.
    pub card: AnimalCard,
    pub kg: f64,
    pub alive: bool,
    pub dist_m: f64,
    pub breeding: bool,
    pub trapped: bool,
    pub lactating: bool,
    pub owner: Option<ActorId>,
    /// \[NEW\] Met in the wild for this act only: no creature of the world stands behind it.
    #[serde(default)]
    pub game: bool,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaPlace {
    pub id: EntityId,
    pub owner: Option<ActorId>,
    /// land | water.
    pub medium: String,
    pub soil: bool,
    pub trees: u32,
    pub grass: bool,
    pub water: bool,
    pub water_near: bool,
    pub biome: Option<String>,
    /// \[NEW\] What can be gathered here now (`data::forage_at`), and how high its trees stand, m.
    pub forage: BTreeMap<String, data::Forage>,
    pub tree_m: f64,
    pub t_c: f64,
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub surface: Option<String>,
    pub lux: f64,
    pub richness: f64,
    pub wet_days: u32,
    /// \[NEW\] The animals worth a hunt or a trap by kind, as thick as they stand before what was taken here. A kind that is
    /// not listed does not live here.
    pub game: BTreeMap<String, WildStock>,
    /// \[NEW\] Snow lying here now, mm of water.
    pub snow_we_mm: f64,
}

#[cfg(test)]
impl LaPlace {
    pub fn field(id: EntityId) -> LaPlace {
        LaPlace {
            id,
            owner: None,
            medium: "land".into(),
            soil: true,
            trees: 0,
            grass: true,
            water: false,
            water_near: false,
            biome: Some("grassland".into()),
            forage: BTreeMap::new(),
            tree_m: 21.0,
            t_c: 15.0,
            rain_mm: 0.0,
            snow_mm: 0.0,
            surface: None,
            lux: 10_000.0,
            richness: 1.0,
            wet_days: 0,
            game: tests::earth_game(),
            snow_we_mm: 0.0,
        }
    }
}

/// Everything the family reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaFacts {
    pub actor: LaActor,
    pub held: Vec<LaItem>,
    pub near: Vec<LaItem>,
    pub creatures: Vec<LaCreature>,
    /// (person, distance m).
    pub persons: Vec<(EntityId, f64)>,
    pub place: LaPlace,
    pub consent: BTreeSet<ActorId>,
    /// \[NEW\] The plants of the place that are sown (`data::crops_of`), by name.
    pub crops: BTreeMap<String, data::Crop>,
    pub now_min: i64,
    pub day: i64,
    /// \[NEW\] Seconds a hunter searched and met nothing; 0 = he did not search.
    pub searched_s: f64,
}

impl LaFacts {
    pub fn new(actor: LaActor, place: LaPlace) -> LaFacts {
        LaFacts {
            actor,
            held: Vec::new(),
            near: Vec::new(),
            creatures: Vec::new(),
            persons: Vec::new(),
            place,
            consent: BTreeSet::new(),
            crops: BTreeMap::new(),
            now_min: 0,
            day: 0,
            searched_s: 0.0,
        }
    }
    pub fn creature(&self, id: &EntityId) -> Option<&LaCreature> {
        self.creatures.iter().find(|c| &c.id == id)
    }
    fn items(&self) -> impl Iterator<Item = &LaItem> {
        self.held.iter().chain(self.near.iter())
    }
    pub fn item(&self, id: &EntityId) -> Option<&LaItem> {
        self.items().find(|i| &i.id == id)
    }
}

/// A plot (one per place).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plot {
    pub area_m2: f64,
    pub tilled: f64,
    pub crop: Option<String>,
    /// \[NEW\] What that crop is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<data::Crop>,
    pub sown: f64,
    pub density: f64,
    pub gdd: f64,
    pub ripe: bool,
    /// Share of the crop that frost, water or bad hands killed.
    pub loss: f64,
    pub cut: f64,
    /// \[NEW\] The people who work it, and whose households live on it. Nobody = common ground.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owners: BTreeSet<ActorId>,
    pub watered: bool,
    /// [NEW] The day the crop was first sown. A tick of that day or of an earlier one that comes late does not
    /// touch the plot, so the crop never grows for days before it was in the ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sown_day: Option<i64>,
    /// \[NEW\] The snow lying on it at the end of its last day.
    #[serde(default)]
    pub snow: SnowPack,
    /// \[NEW\] Its soil, water and all that grows and rots there, of a mean square metre.
    pub ground: Ground,
    /// \[NEW\] Seed kept back for the next sowing, kg by crop.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seed_kg: BTreeMap<String, f64>,
    /// \[NEW\] How often a day a foot falls on each spot of it.
    #[serde(default)]
    pub trodden: f64,
    /// \[NEW\] How much green stood on it in each part of the last years, g of carbon on a m2 (`Plot::see_green`). Empty =
    /// nobody has looked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub green: Vec<f64>,
}

/// The parts of a year by which the green of a ground is known, and how much of what is known of one the days of a new year
/// put anew \[A\].
const GREEN_PARTS: usize = 24;
const GREEN_NEW: f64 = 0.5;

/// \[NEW\] The years before anybody looked: the weather of the days of one of them from the day `from` on, how many went by,
/// how long one is in days, and what plants live there.
#[derive(Copy, Clone, Debug)]
pub struct Past<'a> {
    pub year: &'a [DayWeather],
    pub from: i64,
    pub years: u32,
    pub year_d: f64,
    pub plants: Wild,
}

impl Plot {
    /// \[NEW\] A plot on which a crop stands since its count begins: sown whole, with this share of the warmth that
    /// ripens it, and as much on it as people look for at that age.
    pub fn standing(id: &str, crop: &data::Crop, grown: f64) -> Plot {
        let grown = grown.clamp(0.0, 1.0);
        let mut p = Plot {
            tilled: 1.0,
            crop: Some(id.to_string()),
            row: Some(crop.clone()),
            sown: 1.0,
            density: 1.0,
            gdd: grown * crop.gdd,
            ripe: grown >= 1.0,
            ..Plot::default()
        };
        p.ground.lay_crop(crop, grown * crop.yield_kg_m2);
        p
    }
    /// \[NEW\] Open country that nobody ever worked: bare earth on which the weather of the days of a year of the place
    /// has gone by so many times, with the plants that live there.
    pub fn wild(area_m2: f64, past: &Past<'_>) -> Plot {
        let mut p = Plot {
            area_m2,
            ground: Ground {
                wild: Some(Box::new(past.plants)),
                ..Ground::bare(data().ground.field.soil_kg)
            },
            ..Plot::default()
        };
        for left in (0..past.years).rev() {
            for (day, w) in (past.from..).zip(past.year) {
                tick::grow_plot(&mut p, w);
                if left < 2 {
                    p.see_green(day, past.year_d);
                }
            }
        }
        p
    }
    fn green_part(day: i64, year_d: f64) -> usize {
        let part = (day as f64 / year_d).rem_euclid(1.0) * GREEN_PARTS as f64;
        (part as usize).min(GREEN_PARTS - 1)
    }
    /// \[NEW\] What is green today goes into what is known of this part of the year.
    pub(super) fn see_green(&mut self, day: i64, year_d: f64) {
        let c = self.ground.grass.leaf.c;
        if self.green.len() != GREEN_PARTS {
            self.green = vec![-1.0; GREEN_PARTS];
        }
        let known = &mut self.green[Plot::green_part(day, year_d)];
        if *known < 0.0 {
            *known = c;
        } else {
            let days = (year_d / GREEN_PARTS as f64).max(1.0);
            *known += (c - *known) * (GREEN_NEW / days).min(1.0);
        }
    }
    /// \[NEW\] The green of the half year from a day on against that of the greenest half of the year, 0..=1. 1 = nobody
    /// has seen a whole year here.
    pub(super) fn half_year_green(&self, day: i64, year_d: f64) -> f64 {
        if self.green.len() != GREEN_PARTS || self.green.iter().any(|c| *c < 0.0) {
            return 1.0;
        }
        let at = Plot::green_part(day, year_d);
        let mut half: f64 = self.green[..GREEN_PARTS / 2].iter().sum();
        let (mut most, mut now) = (half, half);
        for from in 1..GREEN_PARTS {
            half += self.green[(from + GREEN_PARTS / 2 - 1) % GREEN_PARTS] - self.green[from - 1];
            most = most.max(half);
            if from == at {
                now = half;
            }
        }
        if most > 0.0 {
            now / most
        } else {
            1.0
        }
    }
    /// \[NEW\] Whether this day lies in the first of the parts of the year in which less than so much green stands on it; where
    /// there is none, or all of it is lean, in the first of the year.
    pub(super) fn lean_begins(&self, c: f64, day: i64, year_d: f64) -> bool {
        let now = Plot::green_part(day, year_d);
        let was = (now + GREEN_PARTS - 1) % GREEN_PARTS;
        if self.green.len() != GREEN_PARTS {
            return false;
        }
        let lean = |k: usize| self.green[k] < c;
        let turns = (0..GREEN_PARTS).any(|k| lean(k) != lean(0));
        if turns {
            lean(now) && !lean(was)
        } else {
            now == 0
        }
    }
    /// \[NEW\] The part of the year in which less than so much green stands on it.
    pub(super) fn lean_part(&self, c: f64) -> f64 {
        let lean = self.green.iter().filter(|x| **x < c).count();
        lean as f64 / GREEN_PARTS as f64
    }
    /// \[NEW\] What people can burn of a square metre of it, by the kg of firewood on a pile: wood, dry stalks, dung.
    pub fn wood_kg_m2(&self) -> f64 {
        let c = self.ground.burnable_c();
        Matter::in_spec("firewood", 1.0).map_or(0.0, |m| c / m.c)
    }
    /// \[NEW\] Timber that stands on a square metre of it, by the kg of firewood.
    pub fn trunks_kg_m2(&self) -> f64 {
        let c = self.ground.trees.wood.c;
        Matter::in_spec("firewood", 1.0).map_or(0.0, |m| c / m.c)
    }
    /// \[NEW\] Straw that can be cut on a square metre of it, kg: the grass, and the loose part of what lies dry.
    pub fn straw_kg_m2(&self) -> f64 {
        let Some(one) = Matter::in_spec("straw", 1.0) else {
            return 0.0;
        };
        let kg = |m: Matter| (m.c / one.c).min(m.n / one.n).min(m.p / one.p).max(0.0);
        let loose = self.ground.litter.times(data().ground.carry.burns_share);
        kg(self.ground.grass.leaf) + kg(loose)
    }
    /// \[NEW\] What people could carry off every day without end, kg/m2: the wood of a year of the place on ground from
    /// which all that lies was taken.
    pub fn wood_grows_kg_m2(&self, year: &[DayWeather]) -> f64 {
        let mut p = self.clone();
        p.ground.strip();
        let was = p.wood_kg_m2();
        for w in year {
            tick::grow_plot(&mut p, w);
        }
        (p.wood_kg_m2() - was).max(0.0) / year.len().max(1) as f64
    }
    /// \[NEW\] Trees so high that stand on so many square metres of it.
    pub fn trees_on(&self, m2: f64, tree_m: f64) -> u32 {
        let one = Matter::in_spec("log", a_tree(tree_m).1).map_or(0.0, |m| m.c);
        if one > 0.0 {
            (self.ground.trees.wood.c * m2 / one) as u32
        } else {
            0
        }
    }
    /// \[NEW\] Dry fuel that a fire finds on it, kg/m2; 0 = too little for a front.
    pub fn fuel_kg_m2(&self) -> f64 {
        let c = self.ground.fuel_c();
        let wood = Matter::in_things([("dry_wood", 1.0)]).c;
        if c < data().ground.fire.fuel_c || wood <= 0.0 {
            0.0
        } else {
            c / wood
        }
    }
    pub(super) fn crop_row(&self) -> Option<data::Crop> {
        self.row.clone().filter(|_| self.crop.is_some())
    }
    /// How full of water its soil is, 0..=1.
    pub fn moisture(&self) -> f64 {
        self.ground.wet()
    }
    /// Share of it under weeds, 0..=1.
    pub fn weeds(&self) -> f64 {
        self.ground.wild_cover()
    }
    /// Sown ground on which the crop still stands, m2.
    pub(super) fn uncut_m2(&self) -> f64 {
        (self.sown * self.area_m2.max(1.0) - self.cut).max(0.0)
    }
    /// \[NEW\] What a square metre of the standing crop gives, kg, before a bad hand spoils some.
    pub fn yield_kg_m2(&self) -> f64 {
        let left = self.uncut_m2();
        match self.crop_row() {
            Some(crop) if left > 0.0 => self.ground.fruit_kg(&crop) * self.area_m2.max(1.0) / left,
            _ => 0.0,
        }
    }
    /// The crop is cut on so many square metres; its straw stays there unless `straw` is carried off. Gives the fruit, kg.
    /// With the last of it the stubble lies bare.
    pub(super) fn cut_m2(&mut self, m2: f64, straw: bool) -> f64 {
        let left = self.uncut_m2();
        let Some(crop) = self.crop_row().filter(|_| left > 0.0) else {
            return 0.0;
        };
        let kg = self.ground.reap(&crop, m2 / left, straw) * self.area_m2.max(1.0);
        self.cut += m2;
        if self.uncut_m2() <= 1e-9 {
            self.clear_crop();
            self.tilled *= 0.3;
        }
        kg
    }
    /// Hands or a tool clear so many square metres of what grew there by itself; it rots on the spot.
    pub(super) fn weed_m2(&mut self, m2: f64) {
        let under = self.weeds() * self.area_m2.max(1.0);
        if under > 0.0 {
            self.ground.pull(m2 / under);
        }
    }
    /// The ground is broken on so many square metres; what grew there is turned under.
    pub(super) fn till_m2(&mut self, m2: f64) {
        let whole = (1.0 - self.tilled) * self.area_m2.max(1.0);
        if whole > 0.0 {
            // The wild plants stand where it is not broken yet.
            self.ground.pull(m2 / whole);
        }
        self.tilled = (self.tilled + m2 / self.area_m2.max(1.0)).min(1.0);
    }
    /// \[NEW\] So many square metres of it, as they lie. Nothing is sown on them.
    pub(super) fn cut_off(&mut self, m2: f64) -> Plot {
        let m2 = m2.clamp(0.0, self.area_m2);
        self.area_m2 -= m2;
        Plot {
            area_m2: m2,
            tilled: self.tilled,
            snow: self.snow.clone(),
            ground: self.ground.clone(),
            trodden: self.trodden,
            green: self.green.clone(),
            ..Plot::default()
        }
    }
    /// \[NEW\] Ground that nothing is sown on joins it.
    pub(super) fn join(&mut self, o: &Plot) {
        let all = self.area_m2 + o.area_m2;
        if !(o.area_m2 > 0.0) {
            return;
        }
        let share = o.area_m2 / all;
        self.ground.mix(&o.ground, share);
        for (a, b) in [
            (&mut self.tilled, o.tilled),
            (&mut self.trodden, o.trodden),
            (&mut self.snow.swe_mm, o.snow.swe_mm),
        ] {
            *a += (b - *a) * share;
        }
        self.snow.melted |= o.snow.melted;
        for (a, b) in self.green.iter_mut().zip(&o.green) {
            *a += (b - *a) * share;
        }
        self.area_m2 = all;
    }
    /// A share of the crop dies and rots there.
    pub(super) fn lose_crop(&mut self, share: f64) {
        self.loss = 1.0 - (1.0 - self.loss) * (1.0 - share);
        self.ground.crop_dies(share);
    }
    /// Nothing stands on it any more; what is left of the crop rots there.
    pub(super) fn clear_crop(&mut self) {
        self.ground.crop_dies(1.0);
        (self.crop, self.row) = (None, None);
        self.sown = 0.0;
        self.ripe = false;
        self.gdd = 0.0;
        self.cut = 0.0;
        self.loss = 0.0;
        self.sown_day = None;
    }
}

impl Default for Plot {
    fn default() -> Plot {
        Plot {
            area_m2: PLOT_M2,
            tilled: 0.0,
            crop: None,
            row: None,
            sown: 0.0,
            density: 0.0,
            gdd: 0.0,
            ripe: false,
            loss: 0.0,
            cut: 0.0,
            owners: BTreeSet::new(),
            watered: false,
            sown_day: None,
            snow: SnowPack::default(),
            ground: Ground::field(),
            seed_kg: BTreeMap::new(),
            trodden: 0.0,
            green: Vec::new(),
        }
    }
}

/// Trees of a place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeStand {
    pub felled: u32,
    /// cm2 done per tree.
    pub cuts: BTreeMap<u32, f64>,
}

/// The husbandry record of a creature (single source of truth).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HerdRec {
    pub tame: f64,
    pub tamed: bool,
    pub owner: Option<ActorId>,
    pub harnessed: bool,
    pub restrained: bool,
    pub last_milk_min: Option<i64>,
    pub wool_day: Option<i64>,
    pub hurt: bool,
    pub healing: bool,
    pub follow: Option<EntityId>,
    pub dead: bool,
    pub fled: bool,
    pub aware: bool,
    pub full_min: Option<i64>,
    pub stalked_by: Option<ActorId>,
    /// \[NEW\] The body of one that people keep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<HerdBody>,
}

/// What a trap caught: it lies there from the minute of its death.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caught {
    pub species: String,
    pub died_min: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trap {
    /// snare | trap_jaw | pit | net.
    pub kind: String,
    pub place: EntityId,
    pub owner: Option<ActorId>,
    pub quality: f64,
    pub day: i64,
    pub caught: Option<Caught>,
    pub item: Option<EntityId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lot {
    pub crop: String,
    /// \[NEW\] The thing that is threshed out of the sheaves, and the straw on a kg of it.
    pub good: String,
    pub straw: f64,
    pub grain_kg: f64,
    pub place: EntityId,
    pub owner: Option<ActorId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaTrace {
    pub kind: String,
    pub t_h: f64,
    pub by: String,
    pub strength: f64,
    pub life_h: f64,
}

/// \[NEW\] Ground struck by a hazard on a standard day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaStrike {
    pub day: i64,
    pub place: EntityId,
    pub harm: GroundHarm,
    /// The part of the ground it struck.
    pub share: f64,
}

/// \[NEW\] A grown tree so high: its thickness, m, and its wood, kg.
pub fn a_tree(tree_m: f64) -> (f64, f64) {
    let t = &data().forage.trees;
    let h = tree_m.max(0.0);
    let dm = h / t.height_m_per_d;
    let r = dm / 2.0;
    (dm, t.wood_kg_m3 * std::f64::consts::PI * r * r * h * 0.5)
}

/// \[NEW\] What was taken: wood as it lies there, standing trees, stalks.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaCut {
    #[default]
    Wood,
    Trunks,
    Straw,
}

/// \[NEW\] Firewood, timber or straw that was carried off the ground of a place through the days `from`..=`to`, as much
/// each day; what the store has not ticked yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaFelled {
    #[serde(default)]
    pub what: LaCut,
    pub place: EntityId,
    pub from: i64,
    pub to: i64,
    pub kg: f64,
}

/// The part of the days `from`..=`to` that is over at the end of `day`; None = none of it.
fn part_due(from: i64, to: i64, day: i64) -> Option<f64> {
    // As much on each day that is left, so that the days add up to the whole whatever way they go by.
    let left = (to - from).max(0) as f64 + 1.0;
    (from <= day).then(|| ((day - from) as f64 + 1.0).min(left) / left)
}

/// \[NEW\] Matter laid on the ground of a place through the days `from`..=`to`, as much each day; what the store has not
/// ticked yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaLaid {
    pub place: EntityId,
    pub from: i64,
    pub to: i64,
    /// Substances of the book of laws, kg in all.
    pub kg: BTreeMap<String, f64>,
}

/// A multi-step continuation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaProc {
    pub cls: String,
    pub patient: LaRef,
    pub degree: Option<i8>,
    pub progress: f64,
    pub kill: Option<i8>,
}

/// The land subsystem state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LandStore {
    #[serde(with = "crate::common::pairs")]
    pub plots: BTreeMap<EntityId, Plot>,
    #[serde(with = "crate::common::pairs")]
    pub trees: BTreeMap<EntityId, TreeStand>,
    #[serde(with = "crate::common::pairs")]
    pub herd: BTreeMap<EntityId, HerdRec>,
    /// Butchering work done on a thing that is not cut up yet, kg.
    #[serde(with = "crate::common::pairs", default)]
    pub cut_kg: BTreeMap<EntityId, f64>,
    pub traps: BTreeMap<u64, Trap>,
    pub lots: BTreeMap<u64, Lot>,
    /// (place, kind) -> (day, kg taken).
    #[serde(with = "crate::common::pairs")]
    pub forage: BTreeMap<(EntityId, String), (i64, f64)>,
    #[serde(with = "crate::common::pairs")]
    pub traces: BTreeMap<EntityId, Vec<LaTrace>>,
    #[serde(with = "crate::common::pairs")]
    pub procs: BTreeMap<ActorId, LaProc>,
    /// [NEW] Things hidden at a place (caches, buried stores, concealed snares): place -> things.
    /// Hidden things are not offered to passers-by; 'search' reveals them (s12 3.6.1 'hidden').
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub hidden: BTreeMap<EntityId, BTreeSet<EntityId>>,
    /// [NEW] Land claims kept by the store: place -> owner. Used as the place owner when the facts
    /// carry none, so a claimed field stays someone's between scenes (s12 3.6.1 'owned').
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub owned: BTreeMap<EntityId, ActorId>,
    /// [NEW] Last world day an actor worked or watched a place (s12 3.6.1 'seen'); the world uses it
    /// as the actor's knowledge of the place's land state (plots, traps, traces).
    #[serde(default)]
    #[serde(with = "crate::common::pairs")]
    pub seen: BTreeMap<(ActorId, EntityId), i64>,
    /// \[NEW\] Animals taken around a place, by species, since the world last heard of it (`LandStore::take_taken`): there they
    /// are missing, and there others are born.
    #[serde(with = "crate::common::pairs", default)]
    pub taken: BTreeMap<(EntityId, String), f64>,
    /// \[NEW\] Strikes of days the store has not ticked yet, in the order they came.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strikes: Vec<LaStrike>,
    /// \[NEW\] Matter that waits for the days it is laid down on ('LandStore::lay').
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub laid: Vec<LaLaid>,
    /// \[NEW\] Wood that waits for the days it was taken on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub felled: Vec<LaFelled>,
    /// \[NEW\] Places that are a part of a wider ground, with the place that holds it: a clearing in the woods.
    #[serde(with = "crate::common::pairs", default)]
    pub part_of: BTreeMap<EntityId, EntityId>,
    /// \[NEW\] Earth and stone that people built up (`earth`).
    #[serde(default, skip_serializing_if = "earth::Built::is_none")]
    pub built: earth::Built,
    /// \[NEW\] Where the matter of the herds came from and went, and what the world has not heard of them (`herd`).
    #[serde(default)]
    pub herd_book: HerdBook,
    /// \[NEW\] Hay that people stacked for their beasts, by the ground these stand on, g (`keep`).
    #[serde(with = "crate::common::pairs", default)]
    pub hay: BTreeMap<EntityId, Matter>,
    /// \[NEW\] What the keepers of the beasts of a yard have in mind.
    #[serde(with = "crate::common::pairs", default)]
    pub care: BTreeMap<EntityId, keep::Care>,
    /// \[NEW\] The year of the world in standard days; 0 = that of the Earth.
    #[serde(default)]
    pub year_d: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub herd_news: Vec<HerdNews>,
    /// Places whose daily tick ran last on this day.
    pub last_day: Option<i64>,
    pub n: u64,
}

/// \[NEW\] Ground on which a taken animal is missing, km2: that around the place, or as much as one of a thin kind needs.
fn game_ground_km2(per_km2: f64) -> f64 {
    if per_km2 > 0.0 {
        GAME_AREA_KM2.max(1.0 / per_km2)
    } else {
        GAME_AREA_KM2
    }
}

impl LandStore {
    pub fn next_id(&mut self) -> u64 {
        self.n += 1;
        self.n
    }
    pub fn plot(&mut self, place: &EntityId) -> &mut Plot {
        self.plots.entry(place.clone()).or_default()
    }
    /// \[NEW\] The place that holds the ground of a place: itself, or the wider ground it is a part of.
    pub fn ground_of<'a>(&'a self, place: &'a EntityId) -> &'a EntityId {
        self.part_of.get(place).unwrap_or(place)
    }
    /// \[NEW\] Matter comes to lie on the ground of a place (dung, ash, waste, what the dead become). It goes into it with
    /// the days it fell on, in the next ticks: ground that nobody looked at before is there from now on.
    pub fn lay(&mut self, row: LaLaid) {
        let place = self.ground_of(&row.place).clone();
        self.plot(&place);
        self.laid.push(LaLaid { place, ..row });
    }
    /// The part of the laid matter that falls on the days up to 'day' goes into the ground, and the wood that was taken
    /// on them comes out of it.
    pub(super) fn lay_due(&mut self, day: i64) {
        for mut row in std::mem::take(&mut self.felled) {
            let Some(now) = part_due(row.from, row.to, day) else {
                self.felled.push(row);
                continue;
            };
            let kg = row.kg * now;
            match (row.what, Matter::in_spec("firewood", kg)) {
                (LaCut::Straw, _) => {
                    self.mow(&row.place, kg);
                }
                (what, Some(want)) => {
                    let trunks = what == LaCut::Trunks;
                    self.draw(&row.place, want, |g, m| g.take_wood(m, trunks));
                }
                (_, None) => {}
            }
            if row.to > day {
                row.kg *= 1.0 - now;
                row.from = day + 1;
                self.felled.push(row);
            }
        }
        for mut row in std::mem::take(&mut self.laid) {
            let Some(now) = part_due(row.from, row.to, day) else {
                self.laid.push(row);
                continue;
            };
            // Earth and stone make ground of their own.
            let of = |kind: &str| row.kg.get(kind).copied().unwrap_or(0.0) * now;
            self.crumble(&row.place, of("soil"), of("rock"));
            let p = self.plot(&row.place);
            let area = p.area_m2.max(1.0);
            let kg = row.kg.iter().map(|(k, x)| (k.as_str(), x * now / area));
            p.ground.lay(kg);
            if row.to > day {
                row.kg.values_mut().for_each(|x| *x *= 1.0 - now);
                row.from = day + 1;
                self.laid.push(row);
            }
        }
    }
    /// \[NEW\] Somebody takes a thing out of the ground of a place in which there is `want`, g in all, by the way `how` of
    /// taking it. Gives the share of it that was there; where nobody knows the ground, all of it.
    pub fn draw(
        &mut self,
        place: &EntityId,
        want: Matter,
        how: impl FnOnce(&mut Ground, Matter) -> f64,
    ) -> f64 {
        let place = self.ground_of(place).clone();
        let Some(p) = self.plots.get_mut(&place) else {
            return 1.0;
        };
        how(&mut p.ground, want.times(1.0 / p.area_m2.max(1.0)))
    }
    pub fn rec(&self, id: &EntityId) -> HerdRec {
        self.herd.get(id).cloned().unwrap_or_default()
    }
    /// [NEW] The claimant of a place, if any.
    pub fn claim_of(&self, place: &EntityId) -> Option<ActorId> {
        self.owned.get(place).copied()
    }
    /// [NEW] Claim a place. An existing claim by someone else is kept and returned as Err (the
    /// dispute belongs to society, not to the land store); re-claiming one's own place is Ok.
    pub fn claim(&mut self, place: &EntityId, by: ActorId) -> Result<(), ActorId> {
        match self.owned.get(place) {
            Some(o) if *o != by => Err(*o),
            _ => {
                self.owned.insert(place.clone(), by);
                Ok(())
            }
        }
    }
    /// [NEW] Give up or transfer a claim (None = unclaimed).
    pub fn set_claim(&mut self, place: &EntityId, to: Option<ActorId>) {
        match to {
            Some(a) => {
                self.owned.insert(place.clone(), a);
            }
            None => {
                self.owned.remove(place);
            }
        }
    }
    /// [NEW] Hide a thing at a place.
    pub fn hide(&mut self, place: &EntityId, thing: EntityId) {
        self.hidden.entry(place.clone()).or_default().insert(thing);
    }
    /// \[NEW\] Animals per km2 left around a place of the 'base' that the world knew there.
    pub fn density_now(&self, place: &EntityId, sp: &str, base: f64) -> f64 {
        let taken = self
            .taken
            .get(&(place.clone(), sp.to_string()))
            .copied()
            .unwrap_or(0.0);
        (base - taken / game_ground_km2(base)).max(0.0)
    }
    /// \[NEW\] What was taken around the places since the last call.
    pub fn take_taken(&mut self) -> BTreeMap<(EntityId, String), f64> {
        std::mem::take(&mut self.taken)
    }
    /// \[NEW\] Whether one can still be met around a place. Of a kind that is at home there: while a whole one is left. Of a
    /// kind that needs a wider country and only passes: while half of what passes is left \[unverified\].
    pub fn some_left(&self, place: &EntityId, sp: &str, of: &WildStock) -> bool {
        let (now, at_home) = (
            self.density_now(place, sp, of.per_km2) * GAME_AREA_KM2,
            of.full_km2 * GAME_AREA_KM2,
        );
        now > 0.0 && now >= if at_home >= 1.0 { 1.0 } else { 0.5 * at_home }
    }
    /// \[NEW\] What bites here: the commonest kind of the water that is of a size to catch, with those that are left of it.
    pub fn fish_here(&self, pl: &LaPlace) -> Option<(String, WildStock)> {
        let kg = data().beasts.fish.kg;
        pl.game
            .iter()
            .filter(|(sp, s)| {
                s.card.in_water()
                    && (kg.0..=kg.1).contains(&s.card.kg)
                    && self.some_left(&pl.id, sp, s)
            })
            .map(|(sp, s)| {
                let per_km2 = self.density_now(&pl.id, sp, s.per_km2);
                (sp.clone(), WildStock { per_km2, ..*s })
            })
            .max_by(|a, b| a.1.per_km2.total_cmp(&b.1.per_km2))
    }
    /// \[NEW\] So many animals of a species were caught or killed at a place.
    pub fn take_game(&mut self, place: &EntityId, sp: &str, n: f64) {
        if n > 0.0 {
            *self
                .taken
                .entry((place.clone(), sp.to_string()))
                .or_insert(0.0) += n;
        }
    }
    /// \[NEW\] Ground struck by a hazard. It acts once the store has ticked its day: now, or in the catch-up
    /// ('tick::settle_strikes'). A place without a plot has nothing to lose.
    pub fn strike(&mut self, s: LaStrike) {
        // A part of a wider ground is struck with its share of the whole.
        if !self.plots.contains_key(&s.place) || self.part_of.contains_key(&s.place) {
            return;
        }
        self.strikes.push(s);
        if let Some(d) = self.last_day {
            tick::settle_strikes(self, d);
        }
    }
    /// \[NEW\] A share of a lot is lost with its sheaves; a lot with nothing left is gone.
    pub fn lose_from_lot(&mut self, lot: u64, share: f64) {
        if share >= 1.0 {
            self.lots.remove(&lot);
        } else if let Some(l) = self.lots.get_mut(&lot) {
            l.grain_kg *= 1.0 - share.max(0.0);
        }
    }
}

/// A typed land intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaFrame {
    pub class: String,
    pub patient: Option<LaRef>,
    pub instrument: Option<EntityId>,
    pub material: Option<EntityId>,
}

/// The chosen tool: item (None = hands / body) and the alternative.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickedTool {
    pub item: Option<EntityId>,
    pub alt: ToolAlt,
}

/// An allowed land act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaRuling {
    pub class: String,
    pub op: String,
    pub patient: LaRef,
    pub owner: Option<ActorId>,
    pub tool: Option<PickedTool>,
    pub material: Option<EntityId>,
    pub check: Option<CheckSpec>,
    pub quality: f64,
    pub offence: Option<SocialQual>,
}

/// Default difficulty used when a hunt's species is unknown.
pub const HUNT_DEFAULT: Difficulty = Difficulty::Hard;

mod binding;
pub use binding::*;

mod judge;
pub use judge::*;

mod work_rate;
pub use work_rate::*;
