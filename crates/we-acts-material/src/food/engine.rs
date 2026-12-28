//! Food binding, judgement, cost, outcome and offer (s12 3.1.3 - 3.1.5).

use super::data::{data, FoodClass, TraceDef};
use super::*;
use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::scales::{MoodAxis, Role};
use we_core::id::ActorId;
use we_core::scale::Degree;

/// Where a perceived thing is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Where {
    Hand,
    Near,
    Far,
}

impl Where {
    pub fn reach(self) -> bool {
        matches!(self, Where::Hand | Where::Near)
    }
}

/// A perceived thing (food, tool or both).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodThing {
    pub id: EntityId,
    /// Its key in the food table and its matter; None for what is no food.
    #[serde(default)]
    pub food: Option<Foodstuff>,
    /// Key into the food tools table ("knife", "small_pot"...).
    #[serde(default)]
    pub tool: Option<String>,
    pub at: Where,
    #[serde(default)]
    pub mass_kg: Option<f64>,
    #[serde(default = "one_u32")]
    pub count: u32,
    #[serde(default)]
    pub owner: Option<ActorId>,
    /// Hands of the actor that hold it while it is in hand (a two-handed thing: 2).
    #[serde(default = "one_u8")]
    pub grips: u8,
}

fn one_u32() -> u32 {
    1
}
fn one_u8() -> u8 {
    1
}

impl FoodThing {
    pub fn food(id: EntityId, fs: Foodstuff, at: Where, mass_kg: f64) -> FoodThing {
        FoodThing {
            id,
            food: Some(fs),
            tool: None,
            at,
            mass_kg: Some(mass_kg),
            count: 1,
            owner: None,
            grips: 1,
        }
    }
    pub fn tool(id: EntityId, tool: &str, at: Where) -> FoodThing {
        FoodThing {
            id,
            food: None,
            tool: Some(tool.to_string()),
            at,
            mass_kg: None,
            count: 1,
            owner: None,
            grips: 1,
        }
    }
    /// mass(thing) = mass_kg, else that of its matter.
    pub fn mass(&self) -> f64 {
        self.mass_kg
            .unwrap_or_else(|| self.food.as_ref().map_or(0.0, |f| f.lump.kg()))
    }
    pub fn caps(&self) -> Vec<String> {
        self.tool
            .as_ref()
            .and_then(|t| data().tools.tools.get(t))
            .map(|t| t.caps.clone())
            .unwrap_or_default()
    }
    fn tool_def(&self) -> Option<&'static super::data::ToolDef> {
        self.tool.as_ref().and_then(|t| data().tools.tools.get(t))
    }
    fn is_water(&self) -> bool {
        self.food.as_ref().is_some_and(|f| f.food == "water")
    }
}

/// A perceived living being (milk source, recipient).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodBeing {
    pub id: EntityId,
    pub person: bool,
    pub alive: bool,
    pub conscious: bool,
    #[serde(default)]
    pub lactating: bool,
    #[serde(default)]
    pub infant: bool,
    #[serde(default)]
    pub tame: bool,
    #[serde(default)]
    pub tied: bool,
    /// Milk-table key ("cow") or world species class ("ungulate").
    #[serde(default)]
    pub species: Option<String>,
    /// Diet of a beast (herbivore, carnivore, omnivore); None for persons.
    #[serde(default)]
    pub diet: Option<String>,
    /// The being agreed to be fed (None = unknown).
    #[serde(default)]
    pub consent: Option<bool>,
    #[serde(default)]
    pub owner: Option<ActorId>,
    pub at: Where,
}

/// The actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodActor {
    pub id: ActorId,
    pub alive: bool,
    pub awake: bool,
    pub hands: u8,
    pub hands_free: u8,
    pub mouth: bool,
    #[serde(default)]
    pub lactating: bool,
    /// Diet of a beast actor (None = human).
    #[serde(default)]
    pub diet: Option<String>,
    #[serde(default = "one_f")]
    pub pace: f64,
    /// Craft skill level 0..100.
    #[serde(default)]
    pub craft: f64,
    #[serde(default)]
    pub cold_hands: bool,
    #[serde(default)]
    pub mouth_has: Option<EntityId>,
    /// Hunger and thirst on the 0..9 scale of the menu.
    #[serde(default)]
    pub hunger: f64,
    #[serde(default)]
    pub thirst: f64,
    #[serde(default)]
    pub poison: Option<FoodPoison>,
    /// \[NEW\] What the stomach still takes, kcal. None = not known, no limit.
    #[serde(default)]
    pub room_kcal: Option<f64>,
}

fn one_f() -> f64 {
    1.0
}

impl FoodActor {
    pub fn human(id: ActorId) -> FoodActor {
        FoodActor {
            id,
            alive: true,
            awake: true,
            hands: 2,
            hands_free: 2,
            mouth: true,
            lactating: false,
            diet: None,
            pace: 1.0,
            craft: 50.0,
            cold_hands: false,
            mouth_has: None,
            hunger: 0.0,
            thirst: 0.0,
            poison: None,
            room_kcal: None,
        }
    }
    pub fn beast(id: ActorId, diet: &str) -> FoodActor {
        FoodActor {
            hands: 0,
            hands_free: 0,
            diet: Some(diet.to_string()),
            craft: 0.0,
            ..FoodActor::human(id)
        }
    }
}

/// A heat source of the place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeatSrc {
    pub kind: String,
    pub lit: bool,
}

/// The place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodPlace {
    pub id: Option<EntityId>,
    pub water: bool,
    #[serde(default = "yes")]
    pub water_clean: bool,
    #[serde(default)]
    pub salt_water: bool,
    pub surface: bool,
    pub cold: bool,
    pub frost: bool,
    pub air_c: f64,
    #[serde(default = "rh")]
    pub rh_pct: f64,
    #[serde(default)]
    pub sun: bool,
    #[serde(default = "lux")]
    pub lux: f64,
    #[serde(default)]
    pub heat: Vec<HeatSrc>,
}

fn yes() -> bool {
    true
}
fn rh() -> f64 {
    60.0
}
fn lux() -> f64 {
    300.0
}

impl Default for FoodPlace {
    fn default() -> FoodPlace {
        FoodPlace {
            id: None,
            water: false,
            water_clean: true,
            salt_water: false,
            surface: false,
            cold: false,
            frost: false,
            air_c: 20.0,
            rh_pct: 60.0,
            sun: false,
            lux: 300.0,
            heat: Vec::new(),
        }
    }
}

/// Everything the family reads (a perception-filtered snapshot).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodFacts {
    pub actor: FoodActor,
    #[serde(default)]
    pub things: Vec<FoodThing>,
    #[serde(default)]
    pub beings: Vec<FoodBeing>,
    pub place: FoodPlace,
    pub now_min: i64,
    #[serde(default)]
    pub step_s: Option<f64>,
    /// \[NEW\] Seconds until the core of a food is done by a method ('CookMethod::key'), by the laws of matter. A pair that
    /// is missing: it never gets there with the heat of that method here.
    #[serde(default, with = "crate::common::pairs")]
    pub heat_s: BTreeMap<(EntityId, String), f64>,
}

impl FoodFacts {
    pub fn new(actor: FoodActor) -> FoodFacts {
        FoodFacts {
            actor,
            things: Vec::new(),
            beings: Vec::new(),
            place: FoodPlace::default(),
            now_min: 0,
            step_s: None,
            heat_s: BTreeMap::new(),
        }
    }
    pub fn thing(&self, id: &EntityId) -> Option<&FoodThing> {
        self.things.iter().find(|t| &t.id == id)
    }
    /// Seconds until this food is done by the method; None when it never is.
    pub fn done_in_s(&self, id: &EntityId, m: CookMethod) -> Option<f64> {
        self.heat_s
            .get(&(id.clone(), m.key().to_string()))
            .copied()
            .filter(|s| s.is_finite() && *s >= 0.0)
    }
    pub fn being(&self, id: &EntityId) -> Option<&FoodBeing> {
        self.beings.iter().find(|b| &b.id == id)
    }
    /// Things in deterministic order: in-hand first, then near, then far, then by id.
    pub fn sorted_things(&self) -> Vec<&FoodThing> {
        let mut v: Vec<&FoodThing> = self.things.iter().collect();
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }
    fn sorted_beings(&self) -> Vec<&FoodBeing> {
        let mut v: Vec<&FoodBeing> = self.beings.iter().collect();
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }
    /// Heat modes available at the place, with the kind that gives each (first lit source wins).
    pub fn heat_modes(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for h in self.place.heat.iter().filter(|h| h.lit) {
            let kind = if data().tools.heat_modes.contains_key(&h.kind) {
                h.kind.clone()
            } else {
                "fire".to_string()
            };
            for m in data().tools.heat_modes.get(&kind).into_iter().flatten() {
                if !out.iter().any(|(mm, _)| mm == m) {
                    out.push((m.clone(), kind.clone()));
                }
            }
        }
        if self.place.sun {
            for m in data().tools.heat_modes.get("sun").into_iter().flatten() {
                if !out.iter().any(|(mm, _)| mm == m) {
                    out.push((m.clone(), "sun".to_string()));
                }
            }
        }
        out
    }
}

/// Amount of an act: the words of the old text frames as an enum (s12 3.1.4), a share, or kg.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    All,
    Half,
    Piece,
    Morsel,
    Little,
    Sip,
    Bit,
    Share(f64),
    /// \[NEW\] Exact mass, kg.
    Kg(f64),
}

impl Amount {
    /// \[NEW\] Kg of this amount out of a thing of 'mass_kg', never more than there is.
    pub fn of(self, mass_kg: f64) -> f64 {
        match self {
            Amount::Kg(k) => k.max(0.0).min(mass_kg),
            Amount::All => mass_kg,
            Amount::Half => 0.5 * mass_kg,
            Amount::Piece => 0.25 * mass_kg,
            Amount::Morsel | Amount::Little => 0.1 * mass_kg,
            Amount::Sip | Amount::Bit => 0.05 * mass_kg,
            Amount::Share(f) => f.clamp(0.0, 1.0) * mass_kg,
        }
    }
}

/// What a role is bound to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bind {
    Entity(EntityId),
    /// The place itself (drink from the river).
    Place,
}

impl Bind {
    pub fn entity(&self) -> Option<&EntityId> {
        match self {
            Bind::Entity(e) => Some(e),
            Bind::Place => None,
        }
    }
}

/// A typed food intent (s12 8: no text frames).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodFrame {
    pub class: String,
    #[serde(default)]
    pub roles: BTreeMap<Role, Bind>,
    #[serde(default)]
    pub amount: Option<Amount>,
}

impl FoodFrame {
    pub fn new(class: &str) -> FoodFrame {
        FoodFrame {
            class: class.to_string(),
            roles: BTreeMap::new(),
            amount: None,
        }
    }
    #[must_use]
    pub fn with(mut self, role: Role, id: EntityId) -> FoodFrame {
        self.roles.insert(role, Bind::Entity(id));
        self
    }
    fn get(&self, r: Role) -> Option<&EntityId> {
        self.roles.get(&r).and_then(Bind::entity)
    }
}

/// Cost of a ruling (s12 3.1.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodCost {
    pub active_s: f64,
    pub passive_s: f64,
    pub attend: bool,
    pub met: String,
    pub process: bool,
}

/// An allowed food act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodVerdict {
    /// The class after resolution (fry may become roast).
    pub class: String,
    pub frame: FoodFrame,
    #[serde(default)]
    pub check: Option<CheckSpec>,
    pub quals: Vec<SocialQual>,
    pub cost: FoodCost,
}

const NOHANDS_OK: &[&str] = &[
    "eat",
    "drink",
    "sniff",
    "taste",
    "spit",
    "vomit",
    "feed",
    "breastfeed",
    "give_drink",
];
const CONSUMING: &[&str] = &[
    "eat",
    "drink",
    "taste",
    "feed",
    "give_drink",
    "cut",
    "boil",
    "fry",
    "roast",
    "bake",
    "smoke",
    "salt",
    "grind",
    "butcher",
    "mix",
    "knead",
    "ferment",
    "churn",
    "gut",
    "pluck",
    "peel",
    "crack",
];
/// \[NEW\] Classes that leave the food as it was: another's thing smelt, served, put away or covered is no harm to him.
const UNCHANGED: &[&str] = &["sniff", "set_table", "store", "cover"];

fn alt_of(c: &str) -> &'static [&'static str] {
    match c {
        "fry" => &["roast"],
        "bake" => &["roast"],
        "knead" => &["mix"],
        _ => &[],
    }
}

fn class(c: &str) -> Option<&'static FoodClass> {
    data().classes.get(c)
}

fn refuse(code: &str) -> FamRefusal {
    FamRefusal::new(FOOD, code)
}

fn keys_of(t: &FoodThing) -> Vec<String> {
    t.food.as_ref().map(Foodstuff::keys).unwrap_or_default()
}

/// \[NEW\] Kg of water the act needs: mix, boil and ferment by 'needs_water' of the food, steep the vessel, else 0 (also
/// for a mix that makes nothing new).
pub(super) fn water_needed(cls: &str, f: &FoodFrame, facts: &FoodFacts) -> f64 {
    let Some(t) = f.get(Role::Patient).and_then(|id| facts.thing(id)) else {
        return 0.0;
    };
    let Some(d) = t.food.as_ref().and_then(Foodstuff::def) else {
        return 0.0;
    };
    let row = |k: &str| d.needs_water.get(k).copied();
    match cls {
        "mix" | "knead" if d.into.contains_key("mix") => t.mass() * row("mix").unwrap_or(0.6),
        "boil" => t.mass() * row("boil").unwrap_or(0.0),
        "ferment" => t.mass() * row("ferment").unwrap_or(0.0),
        "steep" => f
            .get(Role::Instrument)
            .or_else(|| f.get(Role::Destination))
            .and_then(|id| facts.thing(id))
            .and_then(FoodThing::tool_def)
            .and_then(|d| d.vessel_l)
            .unwrap_or(0.5),
        _ => 0.0,
    }
}

/// \[NEW\] The first water thing in reach, not the patient, that holds 'need' kg. None = no such thing.
pub(super) fn water_thing(f: &FoodFrame, facts: &FoodFacts, need: f64) -> Option<EntityId> {
    let patient = f.get(Role::Patient);
    facts
        .sorted_things()
        .into_iter()
        .find(|t| t.at.reach() && t.is_water() && Some(&t.id) != patient && t.mass() + 1e-9 >= need)
        .map(|t| t.id.clone())
}

/// What dries a thing at the place.
pub(super) fn dry_env(facts: &FoodFacts) -> DryEnv {
    DryEnv {
        sun: facts.place.sun,
        fire: facts
            .heat_modes()
            .iter()
            .any(|(m, k)| m == "dry" && k != "sun"),
        rh_pct: facts.place.rh_pct,
        air_c: facts.place.air_c,
    }
}

fn intersects(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.contains(x))
}

/// Fill unset roles (s12 3.1.3 bind): in-hand before near, then by id.
pub fn bind(cls: &str, frame: &FoodFrame, facts: &FoodFacts) -> FoodFrame {
    let Some(c) = class(cls) else {
        return frame.clone();
    };
    let mut f = frame.clone();
    f.class = cls.to_string();
    let things = facts.sorted_things();
    if c.roles.contains_key("patient") && !f.roles.contains_key(&Role::Patient) {
        if let Some(t) = things
            .iter()
            .find(|t| t.at.reach() && intersects(&keys_of(t), &c.need.prop))
        {
            f.roles.insert(Role::Patient, Bind::Entity(t.id.clone()));
        } else if cls == "drink" && facts.place.water {
            f.roles.insert(Role::Source, Bind::Place);
        }
    }
    let patient = f.get(Role::Patient).cloned();
    for (role_key, role) in [
        ("instrument", Role::Instrument),
        ("destination", Role::Destination),
    ] {
        if c.roles.get(role_key).map(String::as_str) == Some("tool")
            && !f.roles.contains_key(&role)
            && !c.need.tool.is_empty()
        {
            let best = things
                .iter()
                .filter(|t| {
                    t.at.reach()
                        && Some(&t.id) != patient.as_ref()
                        && intersects(&t.caps(), &c.need.tool)
                })
                .min_by_key(|t| {
                    (
                        t.tool_def().is_some_and(|d| d.improvised),
                        t.at != Where::Hand,
                    )
                });
            if let Some(t) = best {
                f.roles.insert(role, Bind::Entity(t.id.clone()));
            }
        }
    }
    if !c.need.material.is_empty() && !f.roles.contains_key(&Role::Material) {
        if let Some(t) = things.iter().find(|t| {
            t.at.reach()
                && Some(&t.id) != patient.as_ref()
                && intersects(&keys_of(t), &c.need.material)
        }) {
            f.roles.insert(Role::Material, Bind::Entity(t.id.clone()));
        }
    }
    if cls == "fry" && !f.roles.contains_key(&Role::Material) {
        if let Some(t) = things.iter().find(|t| {
            t.at.reach() && Some(&t.id) != patient.as_ref() && keys_of(t).iter().any(|k| k == "fat")
        }) {
            f.roles.insert(Role::Material, Bind::Entity(t.id.clone()));
        }
    }
    if c.need.beast_milk && !f.roles.contains_key(&Role::Source) {
        if let Some(b) = facts
            .sorted_beings()
            .into_iter()
            .find(|b| !b.person && milk_species(b).is_some())
        {
            f.roles.insert(Role::Source, Bind::Entity(b.id.clone()));
        }
    }
    if c.need.infant && !f.roles.contains_key(&Role::Recipient) {
        if let Some(b) = facts.sorted_beings().into_iter().find(|b| b.infant) {
            f.roles.insert(Role::Recipient, Bind::Entity(b.id.clone()));
        }
    }
    f
}

/// Milk-table key of a being (direct species or the world-class bridge).
pub fn milk_species(b: &FoodBeing) -> Option<String> {
    let sp = b.species.as_ref()?;
    if data().tools.milk.contains_key(sp) {
        return Some(sp.clone());
    }
    data().tools.beast_milk.get(sp).cloned()
}

fn not_prop(prop: &str) -> String {
    match prop {
        "edible" | "herbivore_food" | "carnivore_food" => "not_edible".into(),
        "drinkable" => "not_drinkable".into(),
        "liquid" | "pourable" => "not_liquid".into(),
        "boilable" => "not_cookable".into(),
        "raw_meat" => "not_washable".into(),
        p => format!("not_{p}"),
    }
}

/// One food outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodOutcome {
    pub kind: String,
    pub grade: Grade,
    pub effects: Vec<MatEffect>,
    pub sign: Sign,
}

struct Out<'a> {
    facts: &'a FoodFacts,
    dice: &'a dyn Dice,
    now: Vec<MatEffect>,
    later: Vec<MatEffect>,
}

/// One menu row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionOption {
    pub family: String,
    pub class: String,
    pub bindings: BTreeMap<Role, Bind>,
    /// Lower = more urgent.
    pub rank: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::food::data::{FoodData, CLASSES_JSON, FOODS_JSON, SPOIL_JSON, TOOLS_JSON};

    #[test]
    fn a_trace_without_a_valid_row_is_an_error_not_a_sight_of_a_day() {
        let row = |sense: &str| TraceDef {
            sense: sense.into(),
            fade_h: 48.0,
        };
        let table: BTreeMap<String, TraceDef> = [
            ("vomit".to_string(), row("smell")),
            ("odd".to_string(), row("taste")),
        ]
        .into();
        assert_eq!(trace_row(&table, "vomit"), Ok((Sense::Smell, 48.0)));
        assert!(trace_row(&table, "vomitt").unwrap_err().contains("vomitt"));
        assert!(trace_row(&table, "odd").unwrap_err().contains("taste"));
    }

    #[test]
    fn every_class_trace_has_a_row_and_a_misspelled_one_is_refused_at_load() {
        for (id, c) in &data().classes {
            for t in &c.traces {
                assert!(trace_row(&data().traces, t).is_ok(), "{id}: {t}");
            }
        }
        let mut classes: serde_json::Value = serde_json::from_str(CLASSES_JSON).unwrap();
        classes["classes"]["vomit"]["traces"] = serde_json::json!(["vomitt"]);
        let err =
            FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).unwrap_err();
        assert!(err.contains("class vomit: unknown trace vomitt"), "{err}");
    }

    #[test]
    fn an_outcome_lays_the_table_sense_and_lifetime() {
        let facts = FoodFacts::new(FoodActor::human(ActorId::Person(we_core::id::PersonId(1))));
        let v = judge(&FoodFrame::new("vomit"), &facts).unwrap();
        let out = outcome(&v, None, &facts, &NoDice);
        let laid: Vec<_> = out
            .effects
            .iter()
            .filter_map(|e| {
                if let MatEffect::Trace {
                    kind,
                    sense,
                    fade_h,
                    ..
                } = e
                {
                    Some((kind.as_str(), *sense, *fade_h))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(laid, [("vomit", Sense::Smell, 48.0)]);
    }
}

mod judge;
pub use judge::*;

mod outcome;
pub use outcome::*;
