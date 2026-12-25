//! Family ELEMENTS (s12 3.5): fire, water, ice and snow, shelter from weather.
//!
//! The family NEVER mutates the world: it judges, plans and prices; execution goes to PORTS
//! (fire.*, water.*, hazard.*) implemented by the fire / water / hazard subsystems, which receive a
//! 'PortCall' and return a 'PortReply'. Duration of energy-type work is decided by the port via
//! physics (heat needed / fire power).

pub mod bind;
pub mod data;
pub mod ports;
#[cfg(test)]
mod tests;

pub use bind::bind;
pub use data::{data, ElClass, Physics};

use crate::common::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::effect::OffenceKind;
use we_core::id::ActorId;
use we_core::scale::{Degree, Difficulty};

/// Elements grades, in capping order.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElGrade {
    Full,
    Partial,
    Spoil,
    Injury,
}

impl ElGrade {
    pub fn key(self) -> &'static str {
        match self {
            ElGrade::Full => "full",
            ElGrade::Partial => "partial",
            ElGrade::Spoil => "spoil",
            ElGrade::Injury => "injury",
        }
    }
    pub fn grade(self) -> Grade {
        match self {
            ElGrade::Full => Grade::Good,
            ElGrade::Partial => Grade::Poor,
            ElGrade::Spoil => Grade::Spoil,
            ElGrade::Injury => Grade::Harm,
        }
    }
}

/// Judge stages.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Body,
    Things,
    Place,
}

/// Stage of a need key.
pub fn stage_of(need: &str) -> Stage {
    match need {
        "able" | "hands" | "ability" | "breath" | "load_ok" => Stage::Body,
        "fuel" | "flame_source" | "fire_carrier" | "patient_held_or_near" | "fireproof_container" | "water_in_container" | "lit_light_held" | "container" | "bail_or_dig" | "ice_tool" | "snow_or_ice_at_hand" => Stage::Things,
        _ => Stage::Place,
    }
}

/// Refusals learned only by trying (the attempt's time is spent).
pub const ATTEMPT: &[&str] = &["not_diggable", "no_air", "nothing_to_break", "too_heavy", "no_breath"];

/// A perceived item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElItem {
    pub id: EntityId,
    pub spec: String,
    pub kind: Option<String>,
    pub tags: BTreeSet<String>,
    pub kg: f64,
    pub lit: bool,
    pub wet: bool,
    /// kg of water inside.
    pub fill_water_kg: Option<f64>,
    pub worn: bool,
    pub in_hand: bool,
    pub cap_kg: Option<f64>,
    /// Whose it is; None = nobody's.
    pub owner: Option<ActorId>,
}

impl ElItem {
    /// Tags by spec and kind (world.json); wet adds "wet"; "torch" in the spec adds "torch".
    pub fn of(id: EntityId, spec: &str, kind: Option<&str>, kg: f64) -> ElItem {
        let w = &data().world;
        let mut tags: BTreeSet<String> = w.tags.get(spec).into_iter().flatten().cloned().collect();
        tags.extend(kind.and_then(|k| w.kind_tags.get(k)).into_iter().flatten().cloned());
        if spec.contains("torch") {
            tags.insert("torch".into());
        }
        ElItem { id, spec: spec.into(), kind: kind.map(String::from), tags, kg, lit: false, wet: false, fill_water_kg: None, worn: false, in_hand: false, cap_kg: None, owner: None }
    }
    pub fn has(&self, t: &str) -> bool {
        self.tags.contains(t) || (t == "wet" && self.wet)
    }
    fn water(&self) -> bool {
        self.tags.contains("water") || self.fill_water_kg.is_some_and(|k| k > 0.0)
    }
    /// Something to lay on a fire; what is worn is not burnt.
    fn burns(&self) -> bool {
        self.has("fuel") && !self.worn
    }
    /// A torch, candle or lamp: lit as a thing, without a fire of the place.
    fn is_light(&self) -> bool {
        self.has("light") || self.has("torch")
    }
    /// kg of water one dip of the vessel takes.
    fn dip_kg(&self) -> f64 {
        self.cap_kg.unwrap_or(if self.kg > 0.0 { self.kg } else { 1.0 })
    }
}

/// A fire the actor perceives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElFire {
    pub id: EntityId,
    pub lit: bool,
    pub smoulder: bool,
    pub dist_m: Option<f64>,
}

/// Water at the place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElWater {
    pub depth_m: f64,
    pub flow_ms: f64,
    /// dry | ankle | knee | chest | swim.
    pub wade: String,
    pub kind: Option<String>,
    pub temp_c: Option<f64>,
}

/// Weather and ground.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElEnv {
    pub indoors: bool,
    pub air_c: f64,
    pub wind_ms: f64,
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub lux: Option<f64>,
    /// dry | mud | snow | ice | shallow_water.
    pub surface: Option<String>,
    /// good | poor | ice.
    pub footing: Option<String>,
    pub snow_we_mm: f64,
    pub cover: Vec<String>,
    pub water: ElWater,
}

impl Default for ElEnv {
    fn default() -> ElEnv {
        ElEnv { indoors: false, air_c: 15.0, wind_ms: 0.0, rain_mm: 0.0, snow_mm: 0.0, lux: None, surface: None, footing: None, snow_we_mm: 0.0, cover: Vec::new(), water: ElWater { wade: "dry".into(), ..ElWater::default() } }
    }
}

/// Body abilities (HUMAN = 2 hands, fire, dig, breath).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Abilities {
    pub hands: u8,
    pub fire: bool,
    pub dig: bool,
    pub breath: bool,
    pub paws: bool,
    pub hooves: bool,
}

impl Abilities {
    pub const HUMAN: Abilities = Abilities { hands: 2, fire: true, dig: true, breath: true, paws: false, hooves: false };
}

/// Everything the family reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElFacts {
    pub actor: we_core::id::ActorId,
    pub able: bool,
    pub abilities: Abilities,
    pub hands_free: u8,
    pub hands_bound: bool,
    pub held: Vec<ElItem>,
    pub near: Vec<ElItem>,
    pub fires: Vec<ElFire>,
    pub env: ElEnv,
    pub materials: BTreeSet<String>,
    /// well | spring | stream | ditch | open.
    pub water_near: Option<String>,
    pub standing_water: bool,
    pub ice: bool,
    pub ice_cm: Option<f64>,
    pub frozen_ground: Option<bool>,
    pub o2_ok: bool,
    pub load_ok: bool,
    pub hand_factor: f64,
    pub fuel_wet: bool,
    /// An unlit stack that can burn lies at the place: a kindle lights it without new fuel (DECISIONS 45).
    pub laid_fuel: bool,
    pub winded: bool,
    pub step_s: f64,
    pub at: Option<EntityId>,
    /// Whose the place is: the actor when he has a right to it, else one of those who do; None = nobody's.
    pub place_owner: Option<ActorId>,
    /// Whose the place is that the act goes to, by the same rule; None = nobody's, or it goes nowhere else.
    pub dest_owner: Option<ActorId>,
    /// Whether the place the act goes to gives cover ('gives_cover'); None = it goes nowhere else, or nobody has said.
    pub dest_cover: Option<bool>,
    pub pinned: bool,
    /// Seconds the port needs to heat what the act heats (work of the kind "energy"); None = the port has
    /// not said, and the act has no length of its own.
    pub heat_s: Option<f64>,
    /// Seconds of the walk to the place the act goes to; None = it goes nowhere else, or nobody has said.
    pub move_s: Option<f64>,
}

impl ElFacts {
    pub fn human(actor: we_core::id::ActorId) -> ElFacts {
        ElFacts {
            actor,
            able: true,
            abilities: Abilities::HUMAN,
            hands_free: 2,
            hands_bound: false,
            held: Vec::new(),
            near: Vec::new(),
            fires: Vec::new(),
            env: ElEnv::default(),
            materials: BTreeSet::new(),
            water_near: None,
            standing_water: false,
            ice: false,
            ice_cm: None,
            frozen_ground: None,
            o2_ok: true,
            load_ok: true,
            hand_factor: 1.0,
            fuel_wet: false,
            laid_fuel: false,
            winded: false,
            step_s: 60.0,
            at: None,
            place_owner: None,
            dest_owner: None,
            dest_cover: None,
            pinned: false,
            heat_s: None,
            move_s: None,
        }
    }
    /// Place materials by place kind plus the surface.
    pub fn place_materials(kind: &str, surface: Option<&str>, indoors: bool) -> BTreeSet<String> {
        let w = &data().world;
        if indoors {
            return BTreeSet::new();
        }
        w.place_materials.get(kind).into_iter().flatten().chain(surface.and_then(|s| w.surface_materials.get(s)).into_iter().flatten()).cloned().collect()
    }
    fn all(&self) -> impl Iterator<Item = &ElItem> {
        self.held.iter().chain(self.near.iter())
    }
    /// Whose a thing or the place of the act is; a person is his own.
    fn owner_of(&self, id: &EntityId) -> Option<ActorId> {
        match id {
            EntityId::Actor(a) => a.person().map(ActorId::Person),
            EntityId::Item(_) => self.all().find(|i| i.id == *id).and_then(|i| i.owner),
            EntityId::Place(_) if self.at.as_ref() == Some(id) => self.place_owner,
            _ => None,
        }
    }
    /// Whether the act takes the actor to another place than the one it starts at.
    fn goes_elsewhere(&self, fr: &ElFrame) -> bool {
        fr.roles.get("destination").is_some_and(|to| matches!(to, EntityId::Place(_)) && self.at.as_ref() != Some(to))
    }
    /// Whose the place is where the actor ends up: the destination when it is another place, else the place of the act.
    fn entered_owner(&self, fr: &ElFrame) -> Option<ActorId> {
        if self.goes_elsewhere(fr) {
            self.dest_owner
        } else {
            self.place_owner
        }
    }
    /// Whether the place where the actor ends up is known to give cover.
    fn entered_cover(&self, fr: &ElFrame) -> bool {
        if self.goes_elsewhere(fr) {
            self.dest_cover == Some(true)
        } else {
            gives_cover(self.env.indoors, !self.env.cover.is_empty(), &self.materials)
        }
    }
    fn held_tag(&self, t: &str) -> bool {
        self.held.iter().any(|i| i.has(t))
    }
    fn any_tag(&self, t: &str) -> bool {
        self.all().any(|i| i.has(t))
    }
    fn lit_within(&self, m: f64) -> bool {
        self.fires.iter().any(|f| f.lit && f.dist_m.is_some_and(|d| d <= m))
    }
    fn deep(&self) -> bool {
        data().world.thresholds.deep_wades.contains(&self.env.water.wade)
    }
    fn can_move_to_fire(&self) -> bool {
        !self.pinned && !self.deep()
    }
    fn water_held(&self) -> bool {
        self.held.iter().any(ElItem::water)
    }
    fn lit_light_held(&self) -> bool {
        self.held.iter().any(|i| i.lit && i.has("light"))
    }
}

/// Whether a place gives cover from the weather (s12 3.5.2, the cap of el.shelter): a roof, cover stated for the
/// place, or branches or stones to get behind.
pub fn gives_cover(indoors: bool, cover: bool, materials: &BTreeSet<String>) -> bool {
    indoors || cover || materials.contains("branches") || materials.contains("stones")
}

/// Active conditions (s12 3.5.2).
pub fn conditions(f: &ElFacts) -> BTreeSet<&'static str> {
    let t = &data().world.thresholds;
    let e = &f.env;
    let mut c = BTreeSet::new();
    let open = !e.indoors;
    if open && e.rain_mm >= t.rain_mm_h {
        c.insert("rain_open");
    }
    if open && e.rain_mm >= t.heavy_rain_mm_h {
        c.insert("heavy_rain_open");
    }
    if open && e.wind_ms >= t.wind_ms {
        c.insert("wind_open");
    }
    if open && e.wind_ms >= t.strong_wind_ms {
        c.insert("strong_wind_open");
    }
    if e.lux.is_some_and(|l| l < t.dark_lux) && !f.lit_light_held() && !f.lit_within(t.warm_reach_m) {
        c.insert("dark");
    }
    if f.fuel_wet {
        c.insert("wet_fuel");
    }
    if f.lit_within(t.fire_reach_m) || f.lit_light_held() {
        c.insert("flame_at_hand");
    }
    if f.water_held() {
        c.insert("water_in_hand");
    }
    if e.water.flow_ms >= t.fast_water_ms {
        c.insert("fast_water");
    }
    if f.deep() {
        c.insert("deep_edge");
    }
    if e.water.temp_c.is_some_and(|x| x < t.cold_water_c) {
        c.insert("cold_water");
    }
    if matches!(e.footing.as_deref(), Some("poor" | "ice")) {
        c.insert("bad_footing");
    }
    if f.frozen_ground.unwrap_or(e.surface.as_deref() == Some("ice")) {
        c.insert("frozen_ground");
    }
    if e.surface.as_deref() == Some("mud") {
        c.insert("mud");
    }
    if f.hand_factor < t.hand_factor_cold {
        c.insert("cold_hands");
    }
    if f.any_tag("dig_shovel") || f.any_tag("dig_hoe") {
        c.insert("dig_tool");
    }
    if f.any_tag("blade") {
        c.insert("blade");
    }
    c
}

/// flame_method(): flame_at_hand | igniter | friction | None.
pub fn flame_method(f: &ElFacts) -> Option<&'static str> {
    let c = conditions(f);
    if c.contains("flame_at_hand") {
        Some("flame_at_hand")
    } else if f.any_tag("igniter") {
        Some("igniter")
    } else if f.materials.contains("branches") && f.abilities.hands >= 2 && !c.contains("rain_open") {
        Some("friction")
    } else {
        None
    }
}

/// dig_tool(): best of shovel, hoe, stick, poor; else hands; else paws.
pub fn dig_tool(f: &ElFacts) -> Option<&'static str> {
    for t in ["dig_shovel", "dig_hoe", "dig_stick", "dig_poor"] {
        if f.any_tag(t) {
            return Some(t);
        }
    }
    if f.abilities.hands >= 1 {
        Some("hands")
    } else if f.abilities.paws || f.abilities.dig {
        Some("paws")
    } else {
        None
    }
}

/// ice_tool(): ice_pick, ice_tool, heavy_strike, ice_tool_poor; else a stone; else hooves.
pub fn ice_tool(f: &ElFacts) -> Option<&'static str> {
    for t in ["ice_pick", "ice_tool", "heavy_strike", "ice_tool_poor"] {
        if f.any_tag(t) {
            return Some(t);
        }
    }
    if f.materials.contains("stones") && f.abilities.hands >= 1 {
        Some("heavy_strike")
    } else if f.abilities.hooves {
        Some("hooves")
    } else {
        None
    }
}

/// Shelter kinds feasible here, in order.
pub fn shelter_kinds(f: &ElFacts) -> Vec<&'static str> {
    let w = &data().world;
    data::SHELTER_ORDER
        .into_iter()
        .filter(|k| {
            let s = &w.shelter_kinds[*k];
            s.needs.iter().all(|m| f.materials.contains(m)) && s.needs_tag.as_ref().is_none_or(|t| f.any_tag(t))
        })
        .collect()
}

/// The shelter an act builds: the kind its manner names when it is feasible here, else the first feasible.
fn shelter_method(fr: &ElFrame, f: &ElFacts) -> Option<String> {
    let kinds = shelter_kinds(f);
    fr.manner.clone().filter(|m| kinds.contains(&m.as_str())).or_else(|| kinds.first().map(|s| s.to_string()))
}

/// Whether a drain bails (a vessel is at hand) or digs a channel.
fn has_bail(f: &ElFacts) -> bool {
    f.any_tag("bail") || f.any_tag("container")
}

/// A typed intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElFrame {
    pub class: String,
    pub roles: BTreeMap<String, EntityId>,
    pub manner: Option<String>,
    pub amount: Option<f64>,
    pub topic: Option<String>,
    /// The destination is a person (pour on someone).
    pub destination_person: bool,
}

impl ElFrame {
    pub fn new(class: &str) -> ElFrame {
        let class = if class.starts_with("el.") { class.to_string() } else { format!("el.{class}") };
        ElFrame { class, roles: BTreeMap::new(), manner: None, amount: None, topic: None, destination_person: false }
    }
}

/// An allowed act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElRuling {
    pub class: String,
    pub check: Option<CheckSpec>,
    pub shift: i32,
    pub conditions: Vec<String>,
    pub cap: Option<ElGrade>,
    pub port: Option<String>,
    /// Labels of the act (s12 3.5.2), whoever owns what it works on; 'outcome' says which are offences.
    pub society: Vec<String>,
}

fn refuse(code: &str) -> FamRefusal {
    let r = FamRefusal::new(ELEMENTS, code);
    if ATTEMPT.contains(&code) {
        r.tried(10.0)
    } else {
        r
    }
}

/// Whether el.kindle or el.feed has fuel of its own: a thing at hand that burns, the stack that lies ready (it is
/// lit as it is), or the torch or candle to be lit. Without it the need "fuel" can still pass by the branches,
/// grass or leaves of the place (s12 3.5.2), which are no thing of the facts: 'bind' leaves the fuel open, and a
/// port that cannot gather it there has nothing to burn. `fr` is bound.
pub fn fuel_at_hand(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> bool {
    let kindled = c.key == "el.kindle" && (f.laid_fuel || taken(fr, f, "material").is_some_and(ElItem::is_light));
    kindled || f.all().any(ElItem::burns)
}

/// One need predicate; Err(reason) on failure.
pub fn need(n: &str, c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Result<(), &'static str> {
    let t = &data().world.thresholds;
    let cond = conditions(f);
    let ok = |b: bool, r: &'static str| if b { Ok(()) } else { Err(r) };
    match n {
        "able" => ok(f.able, "unable"),
        "hands" => {
            if f.abilities.hands < c.species.hands && !c.species.beast_ok {
                Err("species_cannot")
            } else if f.hands_bound && c.species.hands > 0 {
                Err("no_hands")
            } else {
                Ok(())
            }
        }
        "ability" => match c.species.ability.as_deref() {
            Some("fire") => ok(f.abilities.fire, "species_cannot"),
            Some("dig") => ok(f.abilities.dig || f.abilities.paws, "species_cannot"),
            _ => Ok(()),
        },
        "breath" => {
            if !f.abilities.breath {
                Err("species_cannot")
            } else {
                ok(!f.winded, "no_breath")
            }
        }
        "load_ok" => ok(f.load_ok, "too_heavy"),
        "fuel" => ok(fuel_at_hand(c, fr, f) || ["branches", "grass", "leaves"].iter().any(|m| f.materials.contains(*m)), "no_fuel"),
        "flame_source" => ok(flame_method(f).is_some(), "no_flame"),
        "not_underwater" => ok(!f.deep(), "underwater"),
        "air_for_fire" => ok(f.o2_ok, "no_air"),
        "fire_lit_reach" => ok(f.lit_within(t.fire_reach_m) || (f.fires.iter().any(|x| x.lit) && f.can_move_to_fire()), "no_fire_lit"),
        "fire_reach" | "fire_reach_any" => ok(f.fires.iter().any(|x| x.lit || x.smoulder), "no_fire"),
        "fire_lit_near" => ok(f.lit_within(t.warm_reach_m) || (f.fires.iter().any(|x| x.lit) && f.can_move_to_fire()), "no_fire_lit"),
        "fire_carrier" => ok(f.any_tag("coal_carrier") || f.any_tag("fireproof") || f.any_tag("torch"), "no_fire_carrier"),
        "patient_held_or_near" => ok(fr.roles.contains_key("patient") || ["heatable", "food", "water", "container"].iter().any(|x| f.any_tag(x)), "no_patient"),
        // A lit fire or the open air always dries (fire.dry / water.dry); the open-rain refusal
        // belongs to not_raining_open, so rain without fire refuses "raining" (s12 6 elements; Python
        // _n_dry_source is a no-op).
        "dry_source" => Ok(()),
        "not_raining_open" => ok(!(cond.contains("rain_open") && !f.lit_within(t.warm_reach_m) && f.env.cover.is_empty()), "raining"),
        "fireproof_container" => ok(f.any_tag("fireproof"), "no_fireproof"),
        "water_in_container" => {
            let boil_ok = c.key == "el.boil" && f.any_tag("fireproof") && need("water_source", c, fr, f).is_ok();
            ok(f.water_held() || boil_ok, "no_water_in_hand")
        }
        "lit_light_held" => ok(f.lit_light_held(), "no_light"),
        "container" => ok(f.any_tag("container") || f.any_tag("sheet"), "no_container"),
        "water_source" => ok(f.env.water.depth_m > 0.0 || f.water_near.is_some() || cond.contains("rain_open"), "no_water_source"),
        "outdoors" => ok(!f.env.indoors, "indoors"),
        "flowing_shallow" => ok(
            (f.env.water.flow_ms > 0.0 && t.shallow_wades.contains(&f.env.water.wade)) || matches!(f.water_near.as_deref(), Some("stream" | "brook" | "ditch")),
            "no_flow",
        ),
        "dam_material" => ok(["stones", "earth", "branches", "mud", "sand"].iter().any(|m| f.materials.contains(*m)), "no_material"),
        "diggable" => {
            if f.env.surface.as_deref() == Some("shallow_water") || !["earth", "sand", "mud", "snow"].iter().any(|m| f.materials.contains(*m)) {
                return Err("not_diggable");
            }
            let tool = dig_tool(f);
            ok(!(cond.contains("frozen_ground") && !matches!(tool, Some("dig_shovel" | "dig_hoe")) && ice_tool(f).is_none()), "not_diggable")
        }
        "standing_water" => ok(
            matches!(f.env.surface.as_deref(), Some("shallow_water" | "mud")) || f.standing_water || matches!(f.env.water.kind.as_deref(), Some("pond" | "puddle" | "pool" | "marsh")),
            "no_standing_water",
        ),
        "bail_or_dig" => ok(f.any_tag("bail") || f.any_tag("container") || dig_tool(f).is_some(), "nothing_to_bail"),
        "ice_here" => ok(f.ice || f.env.surface.as_deref() == Some("ice") || (f.env.water.temp_c.is_some_and(|x| x <= 0.0) && f.env.air_c < 0.0), "no_ice"),
        "ice_tool" => ok(ice_tool(f).is_some(), "nothing_to_break"),
        "snow_or_ice_at_hand" => ok(
            f.env.snow_we_mm >= t.snow_we_mm_min || matches!(f.env.surface.as_deref(), Some("snow" | "ice")) || f.ice || f.held.iter().any(|i| i.spec == "snow" || i.spec == "ice"),
            "no_snow",
        ),
        "cover_or_lee" => Ok(()),
        "shelter_material" => ok(!shelter_kinds(f).is_empty(), "no_material"),
        "wallow_medium" => ok(matches!(f.env.surface.as_deref(), Some("mud" | "shallow_water" | "snow")) || f.env.water.depth_m > 0.0, "no_medium"),
        _ => Ok(()),
    }
}

/// The thing at hand that has a role.
fn taken<'a>(fr: &ElFrame, f: &'a ElFacts, role: &str) -> Option<&'a ElItem> {
    let id = fr.roles.get(role)?;
    f.all().find(|i| i.id == *id)
}

/// Whether the things of the bound frame will do for the act; Err(reason) for one the port could not use. A
/// named thing is never replaced by another ('bind'), so the act is refused (DECISIONS 45). The needs ask only
/// whether there is such a thing at all.
fn fit(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Result<(), &'static str> {
    let ok = |b: bool, r: &'static str| if b { Ok(()) } else { Err(r) };
    let has = |role: &str, tags: &[&str]| taken(fr, f, role).is_some_and(|i| tags.iter().any(|t| i.has(t)));
    match c.key.as_str() {
        "el.kindle" | "el.feed" => match fr.roles.get("material") {
            // The branches and the stack of the place and the wood of a store are no things of the facts.
            None | Some(EntityId::Place(_) | EntityId::Good(_)) => Ok(()),
            Some(_) => ok(taken(fr, f, "material").is_some_and(|i| i.burns() || (c.key == "el.kindle" && i.is_light())), "not_fuel"),
        },
        "el.set_fire" => match fr.roles.get("patient") {
            None => Err("no_patient"),
            // Of a place only the stack laid there can be set on fire.
            Some(p @ EntityId::Place(_)) => ok(f.laid_fuel && f.at.as_ref() == Some(p), "not_fuel"),
            Some(_) => ok(taken(fr, f, "patient").is_some_and(|i| i.burns() || i.is_light()), "not_fuel"),
        },
        "el.pour" | "el.carry_water" => ok(taken(fr, f, "instrument").is_some_and(ElItem::water), "empty_vessel"),
        "el.extinguish" if fr.roles.contains_key("instrument") => {
            let covers = |i: &ElItem| !i.worn && (i.has("smother") || i.has("smother_tool"));
            ok(taken(fr, f, "instrument").is_some_and(|i| i.water() || covers(i)), "empty_vessel")
        }
        "el.draw_water" => ok(has("destination", &["water_holder", "container", "sheet"]), "no_container"),
        "el.boil" => {
            ok(has("instrument", &["fireproof"]), "no_fireproof")?;
            // Another thing than the vessel is the water that is poured over into it.
            let poured = fr.roles.get("patient").filter(|p| matches!(p, EntityId::Item(_)) && Some(*p) != fr.roles.get("instrument"));
            ok(poured.is_none() || taken(fr, f, "patient").is_some_and(ElItem::water), "empty_vessel")
        }
        "el.melt_snow" => {
            ok(has("instrument", &["fireproof"]), "no_fireproof")?;
            let snow = fr.roles.get("patient").filter(|p| matches!(p, EntityId::Item(_)));
            ok(snow.is_none() || taken(fr, f, "patient").is_some_and(|i| i.spec == "snow" || i.spec == "ice"), "no_snow")
        }
        "el.carry_fire" => ok(has("instrument", &["coal_carrier", "fireproof", "torch", "light"]), "no_fire_carrier"),
        _ => Ok(()),
    }
}

/// judge(frame, facts) (s12 3.5.2): needs by stage Body -> Things -> Place; first failure wins. The
/// open roles are bound first ('bind'), and with the needs of the stage Things the things bound must fit.
pub fn judge(fr: &ElFrame, f: &ElFacts) -> Result<ElRuling, FamRefusal> {
    let fr = &bind(fr, f);
    let c = data().classes.get(&fr.class).ok_or_else(|| refuse("unclear"))?;
    for stage in [Stage::Body, Stage::Things, Stage::Place] {
        for n in c.needs.iter().filter(|n| stage_of(n) == stage) {
            need(n, c, fr, f).map_err(refuse)?;
        }
        if stage == Stage::Things {
            fit(c, fr, f).map_err(refuse)?;
        }
    }
    let cond = conditions(f);
    let shift: i32 = c.shifts.iter().filter(|(k, _)| cond.contains(k.as_str())).map(|(_, s)| *s).sum();
    let check = c.skill.as_deref().and_then(skill_of).map(|s| CheckSpec::new(s, shift_difficulty(difficulty_of(&c.difficulty).unwrap_or(Difficulty::Easy), shift)));
    let cap = (c.key == "el.shelter" && !f.entered_cover(fr)).then_some(ElGrade::Partial);
    let port = if !f.lit_within(data().world.thresholds.warm_reach_m) { c.port_alt.get("no_fire").cloned().or_else(|| c.port.clone()) } else { c.port.clone() };
    let society = c
        .society
        .iter()
        .filter_map(|s| match s.as_str() {
            "insult_if_person" => fr.destination_person.then(|| "insult".to_string()),
            "trespass_if_owned" => wronged("trespass", fr, f).map(|_| "trespass".to_string()),
            o => Some(o.to_string()),
        })
        .collect();
    Ok(ElRuling { class: c.key.clone(), check, shift, conditions: cond.iter().map(|s| s.to_string()).collect(), cap, port, society })
}

/// One plan step with its index and port.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElStep {
    pub n: usize,
    pub prim: String,
    pub roles: BTreeMap<String, String>,
    pub manner: Option<String>,
    pub port: Option<String>,
}

/// plan_of(frame, facts): manner filters, release and scoop steps. The open roles are bound first.
pub fn plan_of(fr: &ElFrame, f: &ElFacts, port: Option<&str>) -> Vec<ElStep> {
    plan_bound(&bind(fr, f), f, port)
}

fn plan_bound(fr: &ElFrame, f: &ElFacts, port: Option<&str>) -> Vec<ElStep> {
    let Some(c) = data().classes.get(&fr.class) else { return Vec::new() };
    let mut steps: Vec<(String, BTreeMap<String, String>, Option<String>)> = Vec::new();
    if c.species.hands > 0 && f.hands_free < c.species.hands && !f.held.is_empty() {
        steps.push(("release".into(), [("patient".to_string(), "held".to_string())].into_iter().collect(), Some("put_down".into())));
    }
    if c.key == "el.boil" && !f.water_held() {
        steps.push(("place".into(), [("patient".to_string(), "water".to_string()), ("destination".to_string(), "instrument".to_string())].into_iter().collect(), Some("scoop".into())));
    }
    let has_bail = has_bail(f);
    let worn = fr.roles.get("patient").is_some_and(|p| f.all().any(|i| i.worn && i.id == *p));
    for s in &c.plan {
        let keep = match s.manner.as_deref() {
            Some("if_worn_and_hands") | Some("if_doffed") => worn && f.abilities.hands >= 1,
            Some("if_blade") => f.any_tag("blade"),
            Some("water") if c.key == "el.extinguish" => f.water_held(),
            Some("smother") if c.key == "el.extinguish" => !f.water_held(),
            Some("bail") | Some("away") if c.key == "el.drain" => has_bail,
            Some("channel") if c.key == "el.drain" => !has_bail,
            Some("if_closable") => f.any_tag("closable"),
            _ => true,
        };
        if keep {
            steps.push((s.p.clone(), s.roles.clone(), s.manner.clone()));
        }
    }
    steps.into_iter().enumerate().map(|(n, (prim, roles, manner))| ElStep { n, prim, roles, manner, port: port.map(String::from) }).collect()
}

/// Cost of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElCost {
    pub seconds: Option<f64>,
    pub open: bool,
    pub port_decides: bool,
    pub method: Option<String>,
    pub tool: Option<String>,
    pub met: String,
    pub met_detail: Option<f64>,
    pub process: bool,
}

fn mult(w: &data::WorkDef, cond: &BTreeSet<&str>) -> f64 {
    w.mult.iter().filter(|(k, _)| cond.contains(k.as_str())).map(|(_, m)| *m).product()
}

/// cost(frame, facts) (s12 3.5.2). The open roles are bound first.
pub fn cost(fr: &ElFrame, f: &ElFacts) -> ElCost {
    cost_bound(&bind(fr, f), f)
}

fn cost_bound(fr: &ElFrame, f: &ElFacts) -> ElCost {
    let d = data();
    let Some(c) = d.classes.get(&fr.class) else { return ElCost { seconds: None, open: false, port_decides: false, method: None, tool: None, met: "stand".into(), met_detail: None, process: false } };
    let w = &d.world.work[&c.work];
    let cond = conditions(f);
    let hand = f.hand_factor.max(0.05);
    let held_water: f64 = f.held.iter().map(|i| i.fill_water_kg.unwrap_or(if i.tags.contains("water") { i.kg } else { 0.0 })).sum();
    let (mut seconds, mut open, mut port_decides, mut method, mut tool) = (None, false, w.port_decides, None, None);
    match w.kind.as_str() {
        "seconds" => {
            let m: Option<String> = match c.work.as_str() {
                "kindle" => flame_method(f).map(String::from),
                "draw_water" => Some(
                    if f.env.water.depth_m > 0.0 {
                        "open"
                    } else {
                        match f.water_near.as_deref() {
                            Some("well") => "well",
                            Some("spring") => "spring",
                            Some(_) => "open",
                            None if cond.contains("rain_open") => "rain",
                            None => "open",
                        }
                    }
                    .to_string(),
                ),
                "build_shelter" => shelter_method(fr, f),
                _ => None,
            };
            let m = m.or_else(|| w.default.clone());
            let base = match m.as_ref().and_then(|k| w.by.get(k)) {
                Some(data::ByVal::Secs(s)) => Some(*s),
                Some(data::ByVal::Word(_)) => None,
                None => w.base,
            };
            method = m;
            match base {
                None => open = true,
                Some(b) => {
                    let per = w.per_kg.map_or(0.0, |p| p * fr.amount.or_else(|| f.held.iter().filter_map(|i| i.cap_kg).reduce(f64::max)).unwrap_or(held_water));
                    seconds = Some(r1((b + per) * mult(w, &cond) / hand));
                }
            }
            if w.plus.is_some() {
                match f.move_s {
                    Some(walk) => seconds = seconds.map(|s| s + walk),
                    None => port_decides = true,
                }
            }
        }
        "step" => open = true,
        "energy" => {
            seconds = f.heat_s;
            port_decides = seconds.is_none();
            method = w.target.clone();
        }
        "move" => {
            seconds = f.move_s;
            port_decides = seconds.is_none();
            method = w.target.clone();
        }
        "volume" => {
            let t = dig_tool(f).unwrap_or("hands");
            let m3 = match w.amount_m3_per_m {
                Some(per) => per * fr.amount.or(w.default_m).unwrap_or(1.0),
                None => fr.amount.or(w.amount_m3).unwrap_or(0.1),
            };
            let rate = w.rate_m3_h.get(t).copied().unwrap_or(0.05);
            let mut s = m3 / rate * 3600.0 * mult(w, &cond);
            if t == "hands" {
                s /= hand;
            }
            seconds = Some(r1(s));
            tool = Some(t.to_string());
        }
        "bail" => {
            let cap = f.held.iter().filter(|i| i.has("bail") || i.has("container") || i.has("water_holder")).map(ElItem::dip_kg).fold(0.0, f64::max);
            if cap > 0.0 {
                let kg = fr.amount.or(w.default_kg).unwrap_or(50.0);
                seconds = Some(r1(kg / cap * w.dip_s.unwrap_or(6.0) / hand));
                method = Some("bail".into());
            } else {
                let ch = w.channel.as_deref().and_then(|k| d.world.work.get(k));
                let t = dig_tool(f).unwrap_or("hands");
                if let Some(ch) = ch {
                    let m3 = ch.amount_m3_per_m.unwrap_or(0.09) * ch.default_m.unwrap_or(2.0);
                    seconds = Some(r1(m3 / ch.rate_m3_h.get(t).copied().unwrap_or(0.05) * 3600.0 * mult(ch, &cond)));
                }
                method = Some("channel".into());
                tool = Some(t.to_string());
            }
        }
        "thickness" => {
            let t = ice_tool(f).unwrap_or("ice_tool_poor");
            let cm = f.ice_cm.unwrap_or(w.default_cm.unwrap_or(10.0));
            seconds = Some(r1(cm / w.rate_cm_min.get(t).copied().unwrap_or(0.3) * 60.0 / hand));
            tool = Some(t.to_string());
        }
        _ => open = true,
    }
    let met_detail = (c.met.1.as_deref() == Some("load_kg")).then_some(held_water);
    let process = c.process && (open || port_decides || seconds.is_some_and(|s| s > f.step_s));
    ElCost { seconds, open, port_decides, method, tool, met: c.met.0.clone(), met_detail, process }
}

/// grade_of(degree, cap): 3/2/1 Full, -1 Partial, -2 Spoil, -3 Injury; -4 is a refusal (error).
pub fn grade_of(degree: Degree, cap: Option<ElGrade>) -> Result<ElGrade, String> {
    let g = match degree.value() {
        v if v >= 1 => ElGrade::Full,
        0 | -1 => ElGrade::Partial,
        -2 => ElGrade::Spoil,
        -3 => ElGrade::Injury,
        _ => return Err("degree -4 is a refusal, not an outcome".into()),
    };
    Ok(cap.map_or(g, |c| g.max(c)))
}

/// trace_fade_h(kind, env), the kind given as its table row: rain, wind and snow shorten traces;
/// rain_mult 0 = rain never removes it.
pub fn trace_fade_h(tr: &data::TraceDef, env: &ElEnv) -> f64 {
    let t = &data().world.thresholds;
    let mut h = tr.fade_h;
    if !env.indoors && env.rain_mm >= t.rain_mm_h {
        if tr.rain_mult == 0.0 {
            h = f64::INFINITY;
        } else {
            h /= tr.rain_mult;
        }
    }
    if !env.indoors && env.wind_ms >= t.wind_ms {
        h /= tr.wind_mult.max(1e-6);
    }
    if !env.indoors && env.snow_mm > 0.0 && tr.snow_covers {
        h = h.min(6.0);
    }
    h
}

/// The contract to the fire / water / hazard subsystems.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PortCall {
    pub family: String,
    pub port: String,
    pub cls: String,
    /// Who acts: one pass over deferred effects runs the calls of several actors.
    pub actor: we_core::id::ActorId,
    /// Where the act was done; a long act lands there even when the actor has left (None = unknown).
    pub place: Option<EntityId>,
    pub n: usize,
    pub primitive: String,
    pub roles: BTreeMap<String, EntityId>,
    pub manner: Option<String>,
    pub amount: Option<f64>,
    pub topic: Option<String>,
    pub check: Option<CheckSpec>,
    pub degree: Option<i8>,
    pub grade: Option<ElGrade>,
    pub seconds: Option<f64>,
    pub open: bool,
    pub method: Option<String>,
    pub tool: Option<String>,
    pub met: String,
    pub met_detail: Option<f64>,
    pub physics: Physics,
}

/// The reply of a port.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PortReply {
    pub ok: bool,
    pub reason: Option<String>,
    /// (who, what, key, delta).
    pub effects: Vec<(String, String, String, String)>,
    pub seconds: Option<f64>,
    pub made: Option<String>,
    pub state: Option<String>,
}

/// [NEW] A subsystem that executes element port calls (fire.*, water.*, hazard.*).
pub trait ElementPort {
    /// Port prefixes served ("fire", "water", "hazard").
    fn serves(&self, port: &str) -> bool;
    fn call(&mut self, call: &PortCall) -> PortReply;
}

/// [NEW] Route port calls to the first port that serves them; an unserved call fails "no_port".
pub fn dispatch(ports: &mut [&mut dyn ElementPort], calls: &[PortCall]) -> Vec<PortReply> {
    calls
        .iter()
        .map(|c| match ports.iter_mut().find(|p| p.serves(&c.port)) {
            Some(p) => p.call(c),
            None => PortReply { ok: false, reason: Some("no_port".into()), ..PortReply::default() },
        })
        .collect()
}

/// The outcome of one roll.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElOutcome {
    pub grade: ElGrade,
    pub effects: Vec<MatEffect>,
    pub signature: Sign,
    pub spoil: Option<String>,
    pub injury: Option<String>,
    pub society: Vec<String>,
    pub port_calls: Vec<PortCall>,
}

/// The traces a class leaves at a grade; a key without a row in 'table', or a row whose sense is
/// none, is an error: the sense is the channel the trace is perceived by.
fn traces_left(table: &BTreeMap<String, data::TraceDef>, c: &ElClass, grade: ElGrade, f: &ElFacts) -> Result<Vec<MatEffect>, String> {
    c.traces
        .get(grade.key())
        .into_iter()
        .flatten()
        .map(|t| {
            let tr = table.get(t).ok_or_else(|| format!("{}: unknown trace {t}", c.key))?;
            Ok(MatEffect::Trace {
                place: f.at.clone(),
                kind: t.clone(),
                sense: Sense::of(&tr.sense).ok_or_else(|| format!("trace {t}: unknown sense {:?}", tr.sense))?,
                fade_h: trace_fade_h(tr, &f.env),
                by: f.actor,
            })
        })
        .collect()
}

/// Whom an act with a society label wrongs: the owner of the thing burnt, of the water, of the place or of the
/// place entered, the person poured on. None: the thing or place is the actor's own or nobody's, as rain is.
fn wronged(label: &str, fr: &ElFrame, f: &ElFacts) -> Option<ActorId> {
    let owner = |role: &str| fr.roles.get(role).and_then(|id| f.owner_of(id));
    let who = match label {
        "arson" | "property_damage" => owner("patient"),
        "insult" => owner("destination"),
        "water_take" => match fr.roles.get("source") {
            Some(EntityId::Item(_)) => owner("source"),
            _ if f.env.water.depth_m > 0.0 || f.water_near.is_some() => f.place_owner,
            _ => None,
        },
        "trespass" => f.entered_owner(fr),
        "land_use" | "water_rights" | "wood_take" => f.place_owner,
        _ => None,
    };
    who.filter(|o| *o != f.actor)
}

/// The offences the core judge tags by itself for the steps of the class ('we_acts::judge::quals', s11 3.5):
/// another's thing taken is stolen, another's thing ignited is arson.
fn core_offences(c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Vec<(OffenceKind, ActorId)> {
    c.plan
        .iter()
        .filter_map(|s| {
            let kind = match s.p.as_str() {
                "grasp" | "carry" | "harvest" | "cut" | "break" => OffenceKind::Stole,
                "ignite" => OffenceKind::Arson,
                _ => return None,
            };
            let id = fr.roles.get(s.roles.get("patient")?).filter(|id| matches!(id, EntityId::Item(_)))?;
            f.owner_of(id).filter(|o| *o != f.actor).map(|o| (kind, o))
        })
        .collect()
}

/// The society labels of an act as rows. A label is an offence only against somebody ('wronged'), and once
/// per kind and victim, those the core has tagged included; else the row is a label without an offence.
fn society_rows(labels: &[String], c: &ElClass, fr: &ElFrame, f: &ElFacts) -> Vec<SocialQual> {
    let mut tagged = core_offences(c, fr, f);
    labels
        .iter()
        .map(|s| {
            let victim = wronged(s, fr, f);
            let mut q = SocialQual::new(QualKind::Law, s, f.actor).victim(victim.map(EntityId::Actor)).thing(fr.roles.get("patient").cloned());
            let offence = q.offence.zip(victim).filter(|o| !tagged.contains(o));
            tagged.extend(offence);
            q.offence = offence.map(|(kind, _)| kind);
            q
        })
        .collect()
}

/// outcome(frame, ruling, degree, facts): traces, signature, tags and the port calls. The open roles
/// are bound first, so the calls name the things the act was judged with.
pub fn outcome(fr: &ElFrame, r: &ElRuling, degree: Option<Degree>, f: &ElFacts) -> Result<ElOutcome, String> {
    let d = data();
    let fr = &bind(fr, f);
    let c = d.classes.get(&fr.class).ok_or("unknown class")?;
    let grade = match degree {
        None => r.cap.unwrap_or(ElGrade::Full),
        Some(dg) => grade_of(dg, r.cap)?,
    };
    let cst = cost_bound(fr, f);
    let mut effects = Vec::new();
    if let Some(s) = cst.seconds {
        effects.push(MatEffect::Time { who: f.actor, seconds: s });
    }
    effects.extend(traces_left(&d.world.traces, c, grade, f)?);
    let injury = (grade == ElGrade::Injury).then(|| c.injury.clone()).flatten();
    if let Some(i) = &injury {
        effects.push(MatEffect::Wound { who: EntityId::Actor(f.actor), kind: i.clone(), part: if i.contains("hand") { "hand".into() } else { "body".into() }, sev: 1, cause: c.key.clone() });
    }
    effects.extend(society_rows(&r.society, c, fr, f).into_iter().map(MatEffect::Qual));
    let mut port_calls = Vec::new();
    if let Some(port) = &r.port {
        for st in plan_bound(fr, f, Some(port)) {
            let roles = st.roles.iter().filter_map(|(pr, frole)| fr.roles.get(frole).map(|id| (pr.clone(), id.clone()))).collect();
            port_calls.push(PortCall {
                family: ELEMENTS.into(),
                port: port.clone(),
                cls: c.key.clone(),
                actor: f.actor,
                place: f.at.clone(),
                n: st.n,
                primitive: st.prim,
                roles,
                manner: st.manner,
                amount: fr.amount,
                topic: fr.topic.clone(),
                check: r.check.clone(),
                degree: deg(degree),
                grade: Some(grade),
                seconds: cst.seconds,
                open: cst.open,
                method: cst.method.clone(),
                tool: cst.tool.clone(),
                met: cst.met.clone(),
                met_detail: cst.met_detail,
                physics: d.world.physics.clone(),
            });
        }
        for p in &port_calls {
            effects.push(MatEffect::Port(Box::new(p.clone())));
        }
    }
    let sig = &c.signature;
    Ok(ElOutcome {
        grade,
        effects,
        signature: Sign { sight: sig.sight.clone(), sound: sig.sound.clone(), smell: sig.smell.clone(), loud: u8::from(sig.sound.is_some()) },
        spoil: (grade == ElGrade::Spoil).then(|| c.spoil.clone()).flatten(),
        injury,
        society: r.society.clone(),
        port_calls,
    })
}

/// [NEW] Offer: classes whose offer cue is present and which the judge allows, sorted by id.
pub fn offer(f: &ElFacts) -> Vec<String> {
    let mut out = Vec::new();
    for (k, c) in &data().classes {
        let Some(cue) = &c.offer else { continue };
        let present = match cue.as_str() {
            "fires_to_fan" => f.fires.iter().any(|x| x.lit || x.smoulder),
            "fire_carry" => f.fires.iter().any(|x| x.lit) && f.any_tag("coal_carrier"),
            "fires_lit_near" => f.fires.iter().any(|x| x.lit) && f.env.air_c < data().world.thresholds.cold_air_c,
            "held_heatable" => f.held_tag("heatable"),
            "wet_things" => f.all().any(|i| i.wet),
            "boilable" => f.any_tag("fireproof"),
            "lit_lights" => f.lit_light_held(),
            "containers_to_fill" => f.any_tag("water_holder") && !f.water_held(),
            "filled_containers" => f.water_held(),
            "pour_targets" => f.water_held(),
            "flowing_here" => f.env.water.flow_ms > 0.0,
            "dig_here" => ["earth", "sand", "mud"].iter().any(|m| f.materials.contains(*m)),
            "standing_here" => f.standing_water,
            "ice_here" => f.ice,
            "snow_here" => f.env.snow_we_mm > 0.0,
            "shelter_topics" => conditions(f).contains("rain_open") || conditions(f).contains("strong_wind_open"),
            "shelter_kinds" => !shelter_kinds(f).is_empty() && f.env.air_c < data().world.thresholds.cold_air_c,
            "wallow_here" => f.env.surface.as_deref() == Some("mud"),
            _ => false,
        };
        if present && judge(&ElFrame::new(k), f).is_ok() {
            out.push(k.clone());
        }
    }
    out
}

#[cfg(test)]
mod trace_tests {
    use super::*;
    use we_core::id::{ActorId, PersonId};

    const GRADES: [ElGrade; 4] = [ElGrade::Full, ElGrade::Partial, ElGrade::Spoil, ElGrade::Injury];

    #[test]
    fn every_trace_of_every_grade_has_a_row_with_a_sense() {
        let d = data();
        let f = ElFacts::human(ActorId::Person(PersonId(1)));
        for (id, c) in &d.classes {
            for g in GRADES {
                let left = traces_left(&d.world.traces, c, g, &f).unwrap_or_else(|e| panic!("{id} {}: {e}", g.key()));
                assert_eq!(left.len(), c.traces.get(g.key()).map_or(0, Vec::len), "{id} {}", g.key());
            }
        }
    }

    #[test]
    fn a_trace_of_a_lesser_grade_with_a_bad_row_is_an_error_not_a_sight() {
        let d = data();
        let f = ElFacts::human(ActorId::Person(PersonId(1)));
        // burnt_smell is left by no full grade, so the family build never reads its row
        let has = |c: &ElClass, g: ElGrade| c.traces.get(g.key()).is_some_and(|ts| ts.iter().any(|t| t == "burnt_smell"));
        assert!(!d.classes.values().any(|c| has(c, ElGrade::Full)));
        let (c, g) = d.classes.values().find_map(|c| GRADES.into_iter().find(|g| has(c, *g)).map(|g| (c, g))).expect("a class that leaves burnt_smell");
        let good = traces_left(&d.world.traces, c, g, &f).unwrap();
        assert!(good.iter().any(|e| matches!(e, MatEffect::Trace { kind, sense: Sense::Smell, .. } if kind == "burnt_smell")), "{good:?}");

        let mut table = d.world.traces.clone();
        table.get_mut("burnt_smell").unwrap().sense = "smel".into();
        let e = traces_left(&table, c, g, &f).unwrap_err();
        assert_eq!(e, "trace burnt_smell: unknown sense \"smel\"");
        table.remove("burnt_smell");
        let e = traces_left(&table, c, g, &f).unwrap_err();
        assert!(e.contains("unknown trace burnt_smell"), "{e}");
    }
}

#[cfg(test)]
mod fuel_tests {
    use super::*;
    use we_core::id::{ItemId, PersonId, PlaceId};

    fn item(n: u64, spec: &str) -> ElItem {
        ElItem::of(EntityId::Item(ItemId(n)), spec, None, 1.0)
    }

    /// At a place of this kind, by a lit fire, with a flint and these things in the hands.
    fn at(kind: &str, held: Vec<ElItem>) -> ElFacts {
        let mut f = ElFacts::human(ActorId::Person(PersonId(1)));
        let here = EntityId::Place(PlaceId(4));
        f.at = Some(here.clone());
        f.materials = ElFacts::place_materials(kind, None, false);
        f.fires.push(ElFire { id: here, lit: true, smoulder: false, dist_m: Some(0.0) });
        f.held = held;
        f.held.push(item(9, "flint_steel"));
        f
    }

    /// Whether the act has fuel at hand, and the code of its refusal.
    fn fuel(fr: &ElFrame, f: &ElFacts) -> (bool, Option<String>) {
        (fuel_at_hand(&data().classes[&fr.class], &bind(fr, f), f), judge(fr, f).err().map(|r| r.code))
    }

    /// The grass of a field and the branches of a forest allow the act (s12 3.5.2) but are not at hand, so a
    /// world whose places give no fuel can tell the two apart.
    #[test]
    fn the_fuel_of_the_place_is_not_fuel_at_hand() {
        let (kindle, feed) = (ElFrame::new("kindle"), ElFrame::new("feed"));
        for kind in ["field", "forest"] {
            for fr in [&kindle, &feed] {
                assert_eq!(fuel(fr, &at(kind, vec![])), (false, None), "{} {kind}", fr.class);
                assert_eq!(fuel(fr, &at(kind, vec![item(1, "firewood")])), (true, None), "{} {kind}", fr.class);
            }
        }
        // The stack that lies ready is lit, and is not fed to the fire.
        let mut laid = at("field", vec![]);
        laid.laid_fuel = true;
        assert_eq!((fuel(&kindle, &laid).0, fuel(&feed, &laid).0), (true, false));
        // A torch is its own fuel only when it is the thing named.
        let torch = at("field", vec![item(2, "torch")]);
        let mut named = kindle.clone();
        named.roles.insert("patient".into(), EntityId::Item(ItemId(2)));
        assert_eq!((fuel(&named, &torch).0, fuel(&kindle, &torch).0), (true, false));
    }

    /// What is worn is not burnt: neither 'bind' nor a port takes it, so it does not meet the need.
    #[test]
    fn what_is_worn_is_no_fuel() {
        let worn = || vec![ElItem { worn: true, ..item(1, "paper") }];
        for class in ["kindle", "feed"] {
            let fr = ElFrame::new(class);
            assert_eq!(fuel(&fr, &at("yard", worn())), (false, Some("no_fuel".into())), "{class}");
            assert_eq!(fuel(&fr, &at("yard", vec![item(1, "paper")])), (true, None), "{class}");
        }
    }
}

#[cfg(test)]
mod society_tests {
    use super::*;
    use we_core::id::{CreatureId, ItemId, PersonId, PlaceId};

    const ME: ActorId = ActorId::Person(PersonId(1));
    const OTHER: ActorId = ActorId::Person(PersonId(2));
    const THIRD: ActorId = ActorId::Person(PersonId(3));

    /// No offence at all.
    const NONE: [(OffenceKind, Option<EntityId>); 0] = [];

    fn thing(n: u64) -> EntityId {
        EntityId::Item(ItemId(n))
    }

    fn item(n: u64, spec: &str, owner: Option<ActorId>) -> ElItem {
        ElItem { owner, ..ElItem::of(thing(n), spec, None, 1.0) }
    }

    /// At a place of 'place_owner' with these things in the hands.
    fn at_place(place_owner: Option<ActorId>, held: Vec<ElItem>) -> ElFacts {
        let mut f = ElFacts::human(ME);
        f.at = Some(EntityId::Place(PlaceId(4)));
        f.place_owner = place_owner;
        f.held = held;
        f
    }

    fn named(class: &str, role: &str, id: EntityId) -> ElFrame {
        let mut fr = ElFrame::new(class);
        fr.destination_person = role == "destination" && matches!(id, EntityId::Actor(_));
        fr.roles.insert(role.into(), id);
        fr
    }

    /// The offences the act leaves to the law, beside those the core tags; every label of the ruling keeps its row.
    fn offences(fr: &ElFrame, f: &ElFacts) -> Vec<(OffenceKind, Option<EntityId>)> {
        let r = judge(fr, f).unwrap();
        let o = outcome(fr, &r, Some(Degree::Success), f).unwrap();
        let rows: Vec<&SocialQual> = o.effects.iter().filter_map(|e| if let MatEffect::Qual(q) = e { Some(q) } else { None }).collect();
        assert_eq!(rows.iter().map(|q| q.key.clone()).collect::<Vec<_>>(), r.society);
        rows.into_iter().filter_map(|q| q.offence.map(|k| (k, q.victim.clone()))).collect()
    }

    fn against(kind: OffenceKind, who: ActorId) -> (OffenceKind, Option<EntityId>) {
        (kind, Some(EntityId::Actor(who)))
    }

    #[test]
    fn fire_wrongs_the_owner_of_what_burns() {
        let light = |spec: &str, owner: Option<ActorId>| {
            let f = at_place(None, vec![item(1, "flint_steel", Some(ME)), item(2, spec, owner)]);
            let fr = named("set_fire", "patient", thing(2));
            let c = &data().classes["el.set_fire"];
            (core_offences(c, &bind(&fr, &f), &f), offences(&fr, &f))
        };
        for owner in [Some(ME), None] {
            assert_eq!(light("torch", owner), (vec![], vec![]), "{owner:?}");
        }
        // The core has the arson of another's thing: here is only the damage.
        assert_eq!(light("firewood", Some(OTHER)), (vec![(OffenceKind::Arson, OTHER)], vec![against(OffenceKind::Damaged, OTHER)]));

        // The core knows no owner of a place, so both are said here.
        let burn = |owner: Option<ActorId>| {
            let mut f = at_place(owner, vec![item(1, "flint_steel", Some(ME))]);
            // The stack that lies there.
            f.laid_fuel = true;
            offences(&named("set_fire", "patient", EntityId::Place(PlaceId(4))), &f)
        };
        assert_eq!(burn(Some(OTHER)), [against(OffenceKind::Arson, OTHER), against(OffenceKind::Damaged, OTHER)]);
        assert_eq!(burn(Some(ME)), NONE);
        assert_eq!(burn(None), NONE);
    }

    #[test]
    fn water_is_stolen_only_from_its_owner() {
        let draw = |place: Option<ActorId>, mug: ActorId, well: bool| {
            let mut f = at_place(place, vec![item(1, "mug", Some(mug))]);
            if well {
                f.water_near = Some("well".into());
            } else {
                f.env.rain_mm = 40.0;
            }
            offences(&ElFrame::new("draw_water"), &f)
        };
        // Rain is nobody's, at whose place it may fall.
        for place in [None, Some(ME), Some(OTHER)] {
            assert_eq!(draw(place, ME, false), NONE, "{place:?}");
        }
        assert_eq!(draw(None, ME, true), NONE);
        assert_eq!(draw(Some(ME), ME, true), NONE);
        assert_eq!(draw(Some(OTHER), ME, true), [against(OffenceKind::Stole, OTHER)]);
        // His mug was taken too: the core has that theft, and one act robs him once.
        assert_eq!(draw(Some(OTHER), OTHER, true), NONE);
        assert_eq!(draw(Some(OTHER), THIRD, true), [against(OffenceKind::Stole, OTHER)]);

        // Out of another's barrel, at a place of nobody.
        let mut f = at_place(None, vec![item(1, "mug", Some(ME))]);
        f.near.push(item(2, "barrel", Some(OTHER)));
        f.water_near = Some("well".into());
        assert_eq!(offences(&named("draw_water", "source", thing(2)), &f), [against(OffenceKind::Stole, OTHER)]);
    }

    #[test]
    fn land_is_trespassed_on_only_when_it_is_anothers() {
        let build = |owner: Option<ActorId>| {
            let mut f = at_place(owner, Vec::new());
            f.materials = ElFacts::place_materials("forest", None, false);
            offences(&ElFrame::new("build_shelter"), &f)
        };
        assert_eq!(build(None), NONE);
        assert_eq!(build(Some(ME)), NONE);
        assert_eq!(build(Some(OTHER)), [against(OffenceKind::Trespassed, OTHER), against(OffenceKind::Stole, OTHER)]);

        let shelter = |owner: Option<ActorId>| offences(&ElFrame::new("shelter"), &at_place(owner, Vec::new()));
        assert_eq!(shelter(Some(ME)), NONE);
        assert_eq!(shelter(Some(OTHER)), [against(OffenceKind::Trespassed, OTHER)]);

        // Two labels of one kind (water rights and land use) are one offence.
        let mut f = at_place(Some(OTHER), Vec::new());
        f.materials.insert("stones".into());
        f.water_near = Some("stream".into());
        assert_eq!(offences(&ElFrame::new("dam"), &f), [against(OffenceKind::Trespassed, OTHER)]);
    }

    /// The trespass is against the owner of the place he shelters in, not of the one he leaves.
    #[test]
    fn shelter_elsewhere_trespasses_on_the_place_it_goes_to() {
        let go = |to: u64, from: Option<ActorId>, dest: Option<ActorId>| {
            let mut f = at_place(from, Vec::new());
            f.dest_owner = dest;
            let fr = named("shelter", "destination", EntityId::Place(PlaceId(to)));
            (judge(&fr, &f).unwrap().society, offences(&fr, &f))
        };
        let trespass = |who: ActorId| (vec!["trespass".to_string()], vec![against(OffenceKind::Trespassed, who)]);
        // Out of another's home to his own, or to the street.
        assert_eq!(go(5, Some(OTHER), Some(ME)), (vec![], vec![]));
        assert_eq!(go(5, Some(OTHER), None), (vec![], vec![]));
        // From the street, or from his own home, into another's.
        assert_eq!(go(5, None, Some(OTHER)), trespass(OTHER));
        assert_eq!(go(5, Some(ME), Some(OTHER)), trespass(OTHER));
        // From the home of one into that of another.
        assert_eq!(go(5, Some(OTHER), Some(THIRD)), trespass(THIRD));
        // The place where he already is, named as the destination.
        assert_eq!(go(4, Some(OTHER), None), trespass(OTHER));
        assert_eq!(go(4, Some(ME), None), (vec![], vec![]));
    }

    /// The cap is that of the place he shelters in: a roof he leaves does not help, and one he goes to does.
    #[test]
    fn shelter_elsewhere_is_capped_by_the_cover_of_the_place_it_goes_to() {
        let cap = |to: u64, indoors: bool, dest_cover: Option<bool>| {
            let mut f = at_place(None, Vec::new());
            f.env.indoors = indoors;
            f.dest_cover = dest_cover;
            judge(&named("shelter", "destination", EntityId::Place(PlaceId(to))), &f).unwrap().cap
        };
        assert_eq!(cap(5, false, Some(true)), None);
        assert_eq!(cap(5, true, Some(false)), Some(ElGrade::Partial));
        assert_eq!(cap(5, true, None), Some(ElGrade::Partial), "cover nobody has stated is not granted");
        // The place where he already is, named as the destination.
        assert_eq!(cap(4, true, None), None);
        assert_eq!(cap(4, false, None), Some(ElGrade::Partial));
    }

    #[test]
    fn only_another_person_is_insulted_by_the_water() {
        let pour = |on: ActorId| {
            let mut mug = item(1, "mug", Some(ME));
            mug.fill_water_kg = Some(0.3);
            offences(&named("pour", "destination", EntityId::Actor(on)), &at_place(None, vec![mug]))
        };
        assert_eq!(pour(OTHER), [against(OffenceKind::Insulted, OTHER)]);
        assert_eq!(pour(ME), NONE);
        assert_eq!(pour(ActorId::Creature(CreatureId(5))), NONE);
    }

    /// A label of the table that is an offence has a rule in 'wronged': none is dropped unsaid.
    #[test]
    fn every_offence_label_of_the_table_has_somebody_it_can_wrong() {
        let mut f = at_place(Some(OTHER), vec![item(1, "firewood", Some(OTHER))]);
        f.water_near = Some("well".into());
        let mut fr = named("pour", "destination", EntityId::Actor(OTHER));
        fr.roles.insert("patient".into(), thing(1));
        for (id, c) in &data().classes {
            for s in &c.society {
                let label = match s.as_str() {
                    "insult_if_person" => "insult",
                    "trespass_if_owned" => "trespass",
                    o => o,
                };
                assert_eq!(wronged(label, &fr, &f).is_some(), offence_of(label).is_some(), "{id}: {label}");
            }
        }
    }
}
