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
        "fuel"
        | "flame_source"
        | "fire_carrier"
        | "patient_held_or_near"
        | "fireproof_container"
        | "water_in_container"
        | "lit_light_held"
        | "container"
        | "bail_or_dig"
        | "ice_tool"
        | "snow_or_ice_at_hand" => Stage::Things,
        _ => Stage::Place,
    }
}

/// Refusals learned only by trying (the attempt's time is spent).
pub const ATTEMPT: &[&str] = &[
    "not_diggable",
    "no_air",
    "nothing_to_break",
    "too_heavy",
    "no_breath",
];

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
        tags.extend(
            kind.and_then(|k| w.kind_tags.get(k))
                .into_iter()
                .flatten()
                .cloned(),
        );
        if spec.contains("torch") {
            tags.insert("torch".into());
        }
        ElItem {
            id,
            spec: spec.into(),
            kind: kind.map(String::from),
            tags,
            kg,
            lit: false,
            wet: false,
            fill_water_kg: None,
            worn: false,
            in_hand: false,
            cap_kg: None,
            owner: None,
        }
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
        self.cap_kg
            .unwrap_or(if self.kg > 0.0 { self.kg } else { 1.0 })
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
        ElEnv {
            indoors: false,
            air_c: 15.0,
            wind_ms: 0.0,
            rain_mm: 0.0,
            snow_mm: 0.0,
            lux: None,
            surface: None,
            footing: None,
            snow_we_mm: 0.0,
            cover: Vec::new(),
            water: ElWater {
                wade: "dry".into(),
                ..ElWater::default()
            },
        }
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
    pub const HUMAN: Abilities = Abilities {
        hands: 2,
        fire: true,
        dig: true,
        breath: true,
        paws: false,
        hooves: false,
    };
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
    /// The house of the place can be set on fire: it stands, is dry enough and does not burn yet.
    pub house_burns: bool,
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
            house_burns: false,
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
        w.place_materials
            .get(kind)
            .into_iter()
            .flatten()
            .chain(
                surface
                    .and_then(|s| w.surface_materials.get(s))
                    .into_iter()
                    .flatten(),
            )
            .cloned()
            .collect()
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
        fr.roles
            .get("destination")
            .is_some_and(|to| matches!(to, EntityId::Place(_)) && self.at.as_ref() != Some(to))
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
            gives_cover(
                self.env.indoors,
                !self.env.cover.is_empty(),
                &self.materials,
            )
        }
    }
    fn held_tag(&self, t: &str) -> bool {
        self.held.iter().any(|i| i.has(t))
    }
    fn any_tag(&self, t: &str) -> bool {
        self.all().any(|i| i.has(t))
    }
    fn lit_within(&self, m: f64) -> bool {
        self.fires
            .iter()
            .any(|f| f.lit && f.dist_m.is_some_and(|d| d <= m))
    }
    fn deep(&self) -> bool {
        data()
            .world
            .thresholds
            .deep_wades
            .contains(&self.env.water.wade)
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

/// One plan step with its index and port.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElStep {
    pub n: usize,
    pub prim: String,
    pub roles: BTreeMap<String, String>,
    pub manner: Option<String>,
    pub port: Option<String>,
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

#[cfg(test)]
mod trace_tests {
    use super::*;
    use we_core::id::{ActorId, PersonId};

    const GRADES: [ElGrade; 4] = [
        ElGrade::Full,
        ElGrade::Partial,
        ElGrade::Spoil,
        ElGrade::Injury,
    ];

    #[test]
    fn every_trace_of_every_grade_has_a_row_with_a_sense() {
        let d = data();
        let f = ElFacts::human(ActorId::Person(PersonId(1)));
        for (id, c) in &d.classes {
            for g in GRADES {
                let left = traces_left(&d.world.traces, c, g, &f)
                    .unwrap_or_else(|e| panic!("{id} {}: {e}", g.key()));
                assert_eq!(
                    left.len(),
                    c.traces.get(g.key()).map_or(0, Vec::len),
                    "{id} {}",
                    g.key()
                );
            }
        }
    }

    #[test]
    fn a_trace_of_a_lesser_grade_with_a_bad_row_is_an_error_not_a_sight() {
        let d = data();
        let f = ElFacts::human(ActorId::Person(PersonId(1)));
        // burnt_smell is left by no full grade, so the family build never reads its row
        let has = |c: &ElClass, g: ElGrade| {
            c.traces
                .get(g.key())
                .is_some_and(|ts| ts.iter().any(|t| t == "burnt_smell"))
        };
        assert!(!d.classes.values().any(|c| has(c, ElGrade::Full)));
        let (c, g) = d
            .classes
            .values()
            .find_map(|c| GRADES.into_iter().find(|g| has(c, *g)).map(|g| (c, g)))
            .expect("a class that leaves burnt_smell");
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
mod fuel_tests;

#[cfg(test)]
mod society_tests;

mod judge;
pub use judge::*;

mod outcome;
pub use outcome::*;
