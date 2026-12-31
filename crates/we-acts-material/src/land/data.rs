//! Land and animals tables (s12 3.6.1): classes (30+), crops, beasts, forage, tools, traces.
//!
//! Crops and forage are read off the plants of the place ([we_contracts::plants]). Cited sources in data: milk (cow 600 kg -> 15-20 L/day, goat 50 kg -> 2-3 L);
//! wool (sheep 60 kg -> 3-5 kg); forage rates (mushrooms 1-3 kg/h, brushwood
//! 10-20); hand tool masses; MET from the Compendium of Physical Activities (Ainsworth et al.);
//! 1 MET = 1 kcal/kg/h.

use super::ground::Matter;
use super::kinds::PlantKind;
use crate::common::Sense;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::animals::{AnimalCard, Medium};
use we_contracts::makeup::water_share;
use we_contracts::plants::{seeded, Gift, PlantCard, PlantStand};

pub const CLASSES_JSON: &str = include_str!("../../data/land_classes.json");
pub const CROPS_JSON: &str = include_str!("../../data/land_crops.json");
pub const GROUND_JSON: &str = include_str!("../../data/land_ground.json");
pub const BEASTS_JSON: &str = include_str!("../../data/land_beasts.json");
pub const FORAGE_JSON: &str = include_str!("../../data/land_forage.json");
pub const TOOLS_JSON: &str = include_str!("../../data/land_tools.json");
pub const TRACES_JSON: &str = include_str!("../../data/land_traces.json");

/// One tool alternative of a class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolAlt {
    pub tag: String,
    #[serde(default)]
    pub rate: f64,
    #[serde(default)]
    pub met: Option<f64>,
    #[serde(default)]
    pub met_key: Option<String>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default, rename = "with")]
    pub with_: Option<String>,
    #[serde(default)]
    pub crop: Vec<String>,
    #[serde(default)]
    pub rate_from: Option<String>,
    #[serde(default)]
    pub job_min: Option<f64>,
    #[serde(default)]
    pub job_mult: Option<f64>,
    #[serde(default)]
    pub quality: Option<f64>,
    #[serde(default)]
    pub trap: Option<String>,
    #[serde(default)]
    pub gear: Option<String>,
    #[serde(default)]
    pub range_m: Option<f64>,
    #[serde(default)]
    pub forage: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub tag: String,
    #[serde(default)]
    pub how: Option<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub bonus: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Body {
    #[serde(default)]
    pub hands: u8,
    #[serde(default)]
    pub grip: f64,
    #[serde(default)]
    pub stand: bool,
    #[serde(default)]
    pub lux: f64,
    #[serde(default)]
    pub fine: bool,
    #[serde(default)]
    pub can: Option<String>,
    #[serde(default)]
    pub diet: Option<String>,
    #[serde(default)]
    pub behave: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaceNeed {
    #[serde(default)]
    pub medium: Vec<String>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    pub near: Option<String>,
    #[serde(default)]
    pub surface_not: Vec<String>,
    #[serde(default)]
    pub air_min_c: Option<f64>,
}

/// tilled_min is a number or the key "soil.need_tilled".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NumOrKey {
    Num(f64),
    Key(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatientNeed {
    #[serde(default)]
    pub tilled_max: Option<f64>,
    #[serde(default)]
    pub tilled_min: Option<NumOrKey>,
    #[serde(default)]
    pub crop: Option<bool>,
    #[serde(default)]
    pub ripe: Option<bool>,
    #[serde(default)]
    pub weeds_min: Option<f64>,
    #[serde(default)]
    pub alive: Option<bool>,
    #[serde(default)]
    pub tame: Option<bool>,
    #[serde(default)]
    pub tamable: Option<bool>,
    #[serde(default)]
    pub wild: Option<bool>,
    #[serde(default)]
    pub lactating: Option<bool>,
    /// \[NEW\] Eggs lie in its nest.
    #[serde(default)]
    pub laying: Option<bool>,
    #[serde(default)]
    pub wool: Option<bool>,
    #[serde(default)]
    pub restrained: Option<bool>,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub harnessed: Option<bool>,
    #[serde(default)]
    pub hurt: Option<bool>,
    #[serde(default)]
    pub standing: Option<bool>,
    #[serde(default)]
    pub leadable: Option<bool>,
    #[serde(default)]
    pub breeding: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Harm {
    pub key: String,
    pub part: String,
    pub sev: u8,
}

/// One class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaClass {
    /// human | animal.
    pub actor: String,
    pub patient: Vec<String>,
    #[serde(default)]
    pub need: PatientNeed,
    #[serde(default)]
    pub tools: Vec<ToolAlt>,
    #[serde(default)]
    pub material: Option<Material>,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub place: PlaceNeed,
    /// m2 | kg | cm2 | job | h.
    pub unit: String,
    #[serde(default)]
    pub job_min: Option<f64>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub difficulty: Option<String>,
    pub op: String,
    #[serde(default)]
    pub met: Option<f64>,
    pub plan: Vec<(String, Vec<String>, String)>,
    #[serde(default)]
    pub traces: Vec<String>,
    #[serde(default)]
    pub sign: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub society: BTreeMap<String, String>,
    #[serde(default)]
    pub harm: Option<Harm>,
}

/// \[NEW\] A plant as those know it who sow and reap it: read off its card ([`Crop::of`]), whoever's planet it grows on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    /// grain | pulse (it binds nitrogen) | root (its fruit lies in the earth).
    pub kind: String,
    /// sow | plant.
    pub how: String,
    pub seed_kg_m2: f64,
    pub base_c: f64,
    pub gdd: f64,
    /// What people look for from a field of it: they choose by it. What it gives comes out of the ground.
    pub yield_kg_m2: f64,
    /// Straw on a kg of its fruit; of a root its leaves.
    pub straw: f64,
    pub frost_c: f64,
    /// The thing that is harvested, a key of the table of make-ups.
    pub good: String,
    /// Height of the full-grown plant, m.
    pub height_m: f64,
    /// How it grows.
    pub grows: PlantKind,
}

/// \[A\] What a full stand of a field crop weighs dry above the ground, kg/m2.
const STAND_KG_M2: f64 = 0.2;
/// \[A\] Who sows the best of each harvest brings a plant to put into its fruit what it put into its leaves: from what the wild one
/// does towards a half, and to seven tenths in a root; after so many harvests all but 1/e of the way is gone. It grows no
/// more for it.
const BREEDS: f64 = 1000.0;
/// \[NEW\] \[A\] Harvests that the people of a tier have behind them since their first field: they were sown out of the wild.
pub fn harvests_of(tier: usize) -> f64 {
    300.0 + 600.0 * tier as f64
}
/// \[A\] One seed of so many comes up; a piece of a store that is planted is this part of a plant.
const COMES_UP: f64 = 0.15;
const PIECE: f64 = 0.1;
/// \[A\] Longer than this nobody waits for the seed of a plant he sowed, years; what lives longer than this and has a store
/// is planted from its pieces.
const SOWN_LIFE_Y: f64 = 6.0;
/// \[A\] Fine seed is sown thicker than it needs, kg/m2.
const SOWN_LEAST_KG_M2: f64 = 0.001;
const PLANTED_LIFE_Y: f64 = 2.0;
/// \[NEW\] \[A\] How busy the guests of the flowers are in a country of the Earth preset (`we_contracts::animals::guests`).
const GUESTS_GIVEN: f64 = 0.05;

impl Crop {
    /// What a field of such a plant is after so many harvests of which the best was sown again, 0 = as it grows wild, in a
    /// country with so many `guests` of flowers; None = a plant that nobody sows.
    pub fn of(card: &PlantCard, harvests: f64, guests: f64) -> Option<Crop> {
        if card.is_tree() {
            return None;
        }
        // Nobody waits for the fruit of a bush, but its root is a food like another.
        let seed = card
            .fruit()
            .filter(|_| card.is_herb() && card.life_y < SOWN_LIFE_Y);
        let food = [seed, card.store()].into_iter().flatten();
        let most = food.max_by(|a, b| a.part.total_cmp(&b.part));
        let gift: Gift = most.or_else(|| card.thread())?;
        // Of what a sower gets hold of when he pulls or cuts it.
        let all = if gift.dug { 1.0 } else { 1.0 - card.root };
        let wild = (gift.part / all).clamp(0.01, 1.0);
        let best = if gift.dug { 0.7 } else { 0.5 };
        let share = wild + (1.0 - we_core::math::exp(-harvests / BREEDS)) * (best - wild).max(0.0);
        // On a field all are of one kind: the wind finds them, and a flower that waits for guests stays empty without them.
        let share = if seed.is_some_and(|s| s == gift) {
            share * card.sets(1.0, guests)
        } else {
            share
        };
        let c = |spec: &str| Matter::in_spec(spec, 1.0).map_or(0.0, |m| m.c);
        // Dry matter is as rich in carbon in all of them: grain has 14 % of water.
        let fresh = |dry: f64| {
            let of = if c(gift.good) > 0.0 {
                gift.good
            } else {
                "grain"
            };
            dry / 0.86 * c("grain") / c(of)
        };
        let planted = gift.dug && card.life_y > PLANTED_LIFE_Y;
        let plants_m2 = STAND_KG_M2 / card.kg;
        let seed_kg_m2 = if planted {
            fresh(plants_m2 * PIECE * card.kg)
        } else {
            // Who grows roots leaves some of them in the ground to flower: the kg of them with the food that is in the seed.
            fresh((plants_m2 * card.seed_g / 1000.0 / COMES_UP).max(SOWN_LEAST_KG_M2))
        };
        // What is in the fruit, and how much of what is reaped is fruit, tell what the field has to give.
        let rich = Matter::in_spec(gift.good, 1.0).or_else(|| Matter::in_spec("grain", 1.0));
        let grows = PlantKind::field(card, gift.dug, rich.unwrap_or(Matter::NONE), share);
        Some(Crop {
            grows,
            kind: match () {
                _ if gift.dug => "root",
                _ if card.binds >= 0.5 => "pulse",
                _ => "grain",
            }
            .into(),
            how: if planted { "plant" } else { "sow" }.into(),
            seed_kg_m2,
            base_c: card.grows_c,
            gdd: card.gdd,
            yield_kg_m2: fresh(STAND_KG_M2 * share),
            straw: (1.0 - share) / share,
            frost_c: card.frost_c,
            good: gift.good.into(),
            height_m: card.height_m,
        })
    }
    /// \[NEW\] A crop of the Earth preset.
    pub fn given(name: &str) -> Option<Crop> {
        Crop::of(
            we_contracts::plants::given().get(name)?,
            harvests_of(1),
            GUESTS_GIVEN,
        )
    }
    /// \[NEW\] Carbon that a square metre of it gives over its seed, g.
    pub fn net_c(&self) -> f64 {
        self.fruit(self.yield_kg_m2 - self.seed_kg_m2).c
    }
    /// \[NEW\] Whether what it gives is eaten.
    pub fn is_food(&self) -> bool {
        crate::food::data().foods.contains_key(&self.good)
    }
}

/// \[NEW\] The plants of a place that are worth a field after so many harvests and give more than their seed, by name.
pub fn crops_of(flora: &BTreeMap<String, PlantStand>, harvests: f64) -> BTreeMap<String, Crop> {
    let rows = flora
        .iter()
        .filter_map(|(n, s)| Some((n, Crop::of(&s.card, harvests, s.guests)?)));
    rows.filter(|(_, c)| c.yield_kg_m2 > c.seed_kg_m2)
        .map(|(n, c)| (n.clone(), c))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaterRules {
    /// Water poured on a square metre, l.
    pub l_per_m2: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Soil {
    pub need_tilled: f64,
    pub revert_per_day: f64,
}

/// What standing water does to a crop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloodRules {
    /// Share of a crop lost in one day wholly under water.
    pub loss_per_day: f64,
    /// Height of the sheaves standing on a field, m.
    pub stook_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CropsFile {
    pub water: WaterRules,
    pub soil: Soil,
    pub flood: FloodRules,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FishRules {
    pub per_h: BTreeMap<String, f64>,
    pub ref_density: f64,
    /// \[A\] The lightest and the heaviest that the gear holds, kg.
    pub kg: (f64, f64),
    pub cold_c: f64,
}

/// \[NEW\] \[A\] What a trap of a kind takes: who crosses the strip of its width, is of such a mass and goes there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrapKind {
    pub width_m: f64,
    pub kg: (f64, f64),
    pub medium: Vec<Medium>,
}

impl TrapKind {
    pub fn holds(&self, c: &AnimalCard) -> bool {
        self.medium.contains(&c.medium) && (self.kg.0..=self.kg.1).contains(&c.kg)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrapRules {
    pub kinds: BTreeMap<String, TrapKind>,
    pub tracks_mult: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeastsFile {
    pub fish: FishRules,
    pub trap: TrapRules,
}

/// \[NEW\] What the ground of a place bears for a hand to gather, whatever plants it is of.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrownOn {
    /// Fallen wood under trees.
    Trees,
    /// Green grass.
    Grass,
    /// Mushrooms of the fungi that plants feed at their roots, when the ground is wet.
    Roots,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForageKind {
    pub on: GrownOn,
    pub t_min: f64,
    pub t_max: f64,
    /// Of what grows `on` roots: where it stands thick.
    pub kg_h: f64,
    pub risk: f64,
}

/// \[NEW\] A kind of thing that can be gathered on a place now.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forage {
    pub kg_h: f64,
    /// Chance that it is one of those that look like it and are poison.
    pub risk: f64,
}

/// \[A\] What a hand picks in an hour where it stands thick, kg; the thickness, g of dry matter grown in a year on a m2, at
/// which it picks half of that; out of the ground it goes half as fast. Seeds of this mass, g, take half of the time to get
/// hold of.
const PICKS_KG_H: f64 = 1.5;
const THICK_G_M2: f64 = 3.0;
const DIGS: f64 = 0.5;
const FINE_G: f64 = 0.002;
/// \[A\] Less than this in an hour nobody gathers, kg.
const LEAST_KG_H: f64 = 0.05;

/// \[NEW\] What can be gathered on a place, by the thing it is: fruit, seeds, leaves and roots of the plants that grow there
/// (`flora`), as far as the air lets them, and what lies and stands on the ground.
pub fn forage_at(
    flora: &BTreeMap<String, PlantStand>,
    t_c: f64,
    trees: bool,
    grass: bool,
    wet: bool,
) -> BTreeMap<String, Forage> {
    let mut stands: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    let sets = seeded(flora);
    for s in flora.values() {
        let c = &s.card;
        let fine = c.seed_g / (c.seed_g + FINE_G);
        // Flesh is picked whole, however fine the seed in it.
        let seeds = if c.flesh >= 0.4 { 1.0 } else { fine };
        for (gift, ease) in [
            (c.fruit(), seeds * sets(s)),
            (c.greens(), 1.0),
            (c.store(), DIGS),
        ] {
            let Some(gift) = gift else { continue };
            // A root lies there until the ground freezes; the rest is green with the plant.
            if t_c < if gift.dug { 0.0 } else { c.grows_c } {
                continue;
            }
            let g = s.g_m2 * gift.part * ease;
            let row = stands.entry(gift.good).or_default();
            (row.0, row.1) = (row.0 + g, row.1 + g * c.risk());
        }
    }
    let mut out: BTreeMap<String, Forage> = (stands.into_iter())
        .map(|(good, (g, risk))| {
            let kg_h = PICKS_KG_H * g / (g + THICK_G_M2);
            let risk = if g > 0.0 { risk / g } else { 0.0 };
            (good.to_string(), Forage { kg_h, risk })
        })
        .filter(|(_, f)| f.kg_h >= LEAST_KG_H)
        .collect();
    let grown: f64 = flora.values().map(|s| s.g_m2 * s.card.mushrooms()).sum();
    for (name, k) in &data().forage.kinds {
        let thick = match k.on {
            GrownOn::Trees => f64::from(u8::from(trees)),
            GrownOn::Grass => f64::from(u8::from(grass)),
            GrownOn::Roots if wet => {
                // Fresh, as they stand.
                let g = grown / (1.0 - water_share(name));
                g / (g + THICK_G_M2)
            }
            GrownOn::Roots => 0.0,
        };
        let (kg_h, risk) = (k.kg_h * thick, k.risk);
        if kg_h >= LEAST_KG_H && (k.t_min..=k.t_max).contains(&t_c) {
            out.insert(name.clone(), Forage { kg_h, risk });
        }
    }
    out
}

/// \[NEW\] How high the trees of a place stand, m: the mean of its woody plants by what grows of each. 0 = none.
pub fn tree_m(flora: &BTreeMap<String, PlantStand>) -> f64 {
    let trees = || flora.values().filter(|s| s.card.is_tree());
    let all: f64 = trees().map(|s| s.g_m2).sum();
    let high: f64 = trees().map(|s| s.g_m2 * s.card.height_m).sum();
    if all > 0.0 {
        high / all
    } else {
        0.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trees {
    pub wood_kg_m3: f64,
    pub height_m_per_d: f64,
    pub branch_share: f64,
    pub cm2_h: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grass {
    pub t_min: f64,
    /// \[NEW\] Hay that a beast bites off in an hour for a kg of itself, kg: a fortieth of it dry in eight hours \[A\].
    pub eaten_kg_kg_h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForageFile {
    pub kinds: BTreeMap<String, ForageKind>,
    pub trees: Trees,
    pub grass: Grass,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub tags: Vec<String>,
    #[serde(default)]
    pub quality: f64,
    #[serde(default)]
    pub kg: f64,
    #[serde(default)]
    pub cap_l: Option<f64>,
    #[serde(default)]
    pub cap_kg: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolsFile {
    pub tools: BTreeMap<String, ToolDef>,
    pub hands: ToolDef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceKind {
    pub hours: f64,
    #[serde(default = "one")]
    pub rain: f64,
    #[serde(default = "one")]
    pub snow: f64,
    #[serde(default = "one")]
    pub mud: f64,
    pub sense: String,
    pub range_m: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    pub rain_mm_h: f64,
    pub snow_mm_h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TracesFile {
    pub kinds: BTreeMap<String, TraceKind>,
    pub weather: Weather,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ClassesFile {
    classes: BTreeMap<String, LaClass>,
}

/// All land tables.
#[derive(Clone, Debug, PartialEq)]
pub struct LaData {
    pub classes: BTreeMap<String, LaClass>,
    pub crops: CropsFile,
    pub ground: super::ground::GroundFile,
    pub beasts: BeastsFile,
    pub forage: ForageFile,
    pub tools: ToolsFile,
    pub traces: TracesFile,
}

/// Operations known to the engine.
pub const OPS: &[&str] = &[
    "till",
    "sow",
    "weed",
    "water",
    "reap",
    "thresh",
    "fell",
    "gather",
    "hunt",
    "trap_set",
    "trap_check",
    "fish",
    "herd",
    "milk",
    "take_eggs",
    "shear",
    "slaughter",
    "butcher",
    "tame",
    "harness",
    "unharness",
    "treat",
    "feed",
    "lead",
    "graze",
    "dig",
    "mark",
    "groom_beast",
    "nest",
    "display",
    "guard",
];
/// Patient kinds.
pub const PATIENTS: &[&str] = &[
    "plot",
    "tree",
    "forage",
    "creature",
    "herd",
    "carcass",
    "trap",
    "water",
    "tracks",
    "place",
    "self",
    "person",
    "item:sheaves",
];

impl LaData {
    /// Parse the class and the trace table with the other embedded tables; an inconsistent set
    /// ('validate') is an error.
    pub fn parse(classes: &str, traces: &str) -> Result<LaData, String> {
        let c: ClassesFile =
            serde_json::from_str(classes).map_err(|e| format!("land classes: {e}"))?;
        let d = LaData {
            classes: c.classes,
            crops: serde_json::from_str(CROPS_JSON).map_err(|e| format!("land crops: {e}"))?,
            ground: serde_json::from_str(GROUND_JSON).map_err(|e| format!("land ground: {e}"))?,
            beasts: serde_json::from_str(BEASTS_JSON).map_err(|e| format!("land beasts: {e}"))?,
            forage: serde_json::from_str(FORAGE_JSON).map_err(|e| format!("land forage: {e}"))?,
            tools: serde_json::from_str(TOOLS_JSON).map_err(|e| format!("land tools: {e}"))?,
            traces: serde_json::from_str(traces).map_err(|e| format!("land traces: {e}"))?,
        };
        let errs = d.validate();
        if errs.is_empty() {
            Ok(d)
        } else {
            Err(errs.join("; "))
        }
    }

    /// The row of a trace kind and its sense; a kind without a row, or a sense that is none, is an error.
    pub fn trace_row(&self, kind: &str) -> Result<(&TraceKind, Sense), String> {
        let row = self
            .traces
            .kinds
            .get(kind)
            .ok_or_else(|| format!("unknown trace {kind}"))?;
        let sense = Sense::of(&row.sense)
            .ok_or_else(|| format!("trace {kind}: unknown sense {:?}", row.sense))?;
        Ok((row, sense))
    }

    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        let tags: std::collections::BTreeSet<&String> = self
            .tools
            .tools
            .values()
            .chain(std::iter::once(&self.tools.hands))
            .flat_map(|t| t.tags.iter())
            .collect();
        for (k, c) in &self.classes {
            if !OPS.contains(&c.op.as_str()) {
                e.push(format!("{k}: unknown op {}", c.op));
            }
            for p in &c.patient {
                if !PATIENTS.contains(&p.as_str()) {
                    e.push(format!("{k}: unknown patient {p}"));
                }
            }
            for (p, _, _) in &c.plan {
                if p != "delegate" && we_acts::Prim::from_key(p).is_none() {
                    e.push(format!("{k}: unknown primitive {p}"));
                }
            }
            for t in &c.traces {
                if !self.traces.kinds.contains_key(t) {
                    e.push(format!("{k}: unknown trace {t}"));
                }
            }
            for a in &c.tools {
                let known = tags.contains(&a.tag)
                    || [
                        "container_liquid",
                        "dig",
                        "mow",
                        "weed_tool",
                        "lead",
                        "harness",
                        "slaughter",
                        "skin",
                        "chop",
                        "saw",
                        "cut",
                    ]
                    .contains(&a.tag.as_str())
                    || a.tag.ends_with("_poor")
                    || a.tag == "feed";
                if !known {
                    e.push(format!("{k}: tool tag {} has no tool", a.tag));
                }
                if let Some(s) = &a.skill {
                    if crate::common::skill_of(s).is_none() {
                        e.push(format!("{k}: unknown skill {s}"));
                    }
                }
            }
            if let Some(s) = &c.skill {
                if crate::common::skill_of(s).is_none() {
                    e.push(format!("{k}: unknown skill {s}"));
                }
            }
            if c.skill.is_some() != c.difficulty.is_some() {
                e.push(format!("{k}: skill and difficulty go together"));
            }
            if c.unit == "job" && c.job_min.is_none() && c.tools.iter().all(|t| t.job_min.is_none())
            {
                e.push(format!("{k}: job without job_min"));
            }
        }
        // Every row, and the trace the engine itself leaves (a wounded animal's blood, 'land::ops').
        e.extend(
            self.traces
                .kinds
                .keys()
                .map(String::as_str)
                .chain(["blood"])
                .filter_map(|t| self.trace_row(t).err()),
        );
        for (k, t) in &self.beasts.trap.kinds {
            if !(t.width_m > 0.0 && t.kg.0 < t.kg.1) {
                e.push(format!("trap {k}: width {} m, {:?} kg", t.width_m, t.kg));
            }
        }
        for k in self.forage.kinds.keys() {
            if we_contracts::makeup::of(k).is_none() {
                e.push(format!("{k}: no make-up"));
            }
        }
        e.extend(self.ground.faults());
        let flood = &self.crops.flood;
        if !(0.0..=1.0).contains(&flood.loss_per_day) {
            e.push(format!("flood: loss_per_day {}", flood.loss_per_day));
        }
        if flood.stook_m <= 0.0 {
            e.push(format!("flood: stook_m {}", flood.stook_m));
        }
        e
    }
}

static DATA: OnceLock<Result<LaData, String>> = OnceLock::new();

/// The embedded tables.
#[allow(clippy::panic)]
pub fn data() -> &'static LaData {
    match DATA.get_or_init(|| LaData::parse(CLASSES_JSON, TRACES_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("embedded land tables are invalid: {e}"),
    }
}
