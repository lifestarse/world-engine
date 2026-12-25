//! Fight contract (s01 3.13): moves, fight state, fight end, and the 'FightPorts' trait through which
//! the fight resolver reaches checks, body and space (declared here, used by we-fight, implemented in
//! we-links). A missing port answer is a 'Gap', never a guessed number. All randomness comes in as a
//! 'we_core::rng::Stream' keyed by the caller.

use crate::actions::TargetRef;
use crate::body::{BodyEnv, Wound};
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::{is_false, Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::gap::Known;
use we_core::geo::Xy;
use we_core::rng::Stream;
use we_core::units::Compass;

/// One swim scale for the whole engine (= physics SKILLS).
pub const SWIM_SKILL_MAX: u8 = 100;
/// Move away from a person (target kind Enemy). Distinct from "withdraw" (move TO a place).
pub const RETREAT_MOVE: &str = "retreat";
/// Default round length, s (combat round_s, unsourced in Python) [unverified].
pub const ROUND_S: f64 = 3.0;

/// Retreat step per moment: walk speed times the moment length.
pub fn retreat_step_m(walk_speed_m_s: f64, step_s: f64) -> f64 {
    (walk_speed_m_s * step_s).max(0.0)
}

/// A fight move chosen for one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub actor: ActorId,
    pub key: MoveKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    pub target_kind: TargetKind,
}

impl Move {
    pub fn is_retreat(&self) -> bool {
        self.key.as_str() == RETREAT_MOVE
    }
}

/// An involuntary move.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForcedMove {
    pub actor: ActorId,
    pub verb: MoveKey,
    pub cause: ForcedCause,
    /// None = until recomputed.
    pub until_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
}

/// An event of a fight moment. 'data' holds engine-only numbers and check seals; the public
/// projection drops it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightEvent {
    pub code: crate::actions::CodeKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<BodyPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundKind>,
    pub moment: u32,
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub data: SimpleValue,
}

impl FightEvent {
    /// The projection without engine numbers.
    pub fn public(&self) -> FightEvent {
        FightEvent { data: SimpleValue::NULL, ..self.clone() }
    }
}

/// Gear used in a strike. Field order fixed: weapon, item, defense, defense_item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrikeGear {
    /// "fist" for the bare hand.
    pub weapon: WeaponKey,
    pub item: Option<ItemId>,
    pub defense: Option<Defense>,
    /// None on dodge or no defence.
    pub defense_item: Option<ItemId>,
}

impl Record for StrikeGear {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.defense != Some(Defense::Parry) && self.defense_item.is_some(), "strike_gear.defense_item", "only a parry uses an item");
        e.finish()
    }
}

/// A named place of the fight arena.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightPlace {
    pub pos: Xy,
    pub r_m: f64,
    pub kind: FightPlaceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beyond: Option<Xy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<(Xy, Xy)>,
    /// The side whose line this gap belongs to (s10 5.8 "gap of an enemy line"); None = any able enemy
    /// standing within reach of the segment counts as a line member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_side: Option<SideId>,
    /// Ground surface of the place (falls off an edge land on it); None = dry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
}

/// Geometry of a fight.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FightArena {
    #[serde(with = "crate::validate::pairs")]
    pub pos: BTreeMap<ActorId, Xy>,
    #[serde(with = "crate::validate::pairs")]
    pub facing: BTreeMap<ActorId, Compass>,
    pub places: BTreeMap<ZoneId, FightPlace>,
    /// World place the arena lies in: when set, a changed arena point also emits `Effect::Move`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    /// Body circle radius, m (space.positions.body_radius_m); None = arm reach is the stop distance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_r_m: Option<f64>,
}

/// A physics check sheet of one actor (the we-checks sheet as plain data).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorSheet {
    pub actor: ActorId,
    pub age_years: f64,
    pub mass_kg: f64,
    pub height_m: f64,
    pub sex: Option<Sex>,
    #[serde(default)]
    pub conditions: BTreeMap<ConditionKey, SheetCondition>,
    #[serde(default)]
    pub wounds: Vec<Wound>,
    #[serde(default)]
    pub blood_lost_l: f64,
    /// Skill levels 0..=100.
    #[serde(default)]
    pub skills: BTreeMap<SkillId, u8>,
    /// Body-environment state the body port carries from one step to the next (core temperature,
    /// shivering reserve, immersion and breath clocks). Default = a rested body on dry land.
    #[serde(default, skip_serializing_if = "BodyState::is_default")]
    pub body: BodyState,
}

/// The body-environment state of a fighter between two `env_advance` steps (requests/we-fight.md
/// items 12, 13). The body port is the only writer, and the fight carries it on the sheet unchanged. For a
/// fighter whose world body owns the breath in water the port keeps `breath_held_s` (outside a choke), `aspirated` and
/// `sank_unconscious` at rest (w3 3.15, DECISIONS 38). None = the resting value (core 37 C, a full
/// shivering reserve, out of water, breathing, hands warm).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BodyState {
    /// Core temperature, C.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_c: Option<f64>,
    /// Shivering reserve 0..1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shiver_reserve: Option<f64>,
    /// Seconds in the water so far (Some = immersed, also at 0 s).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub immersed_s: Option<f64>,
    /// Seconds the breath has been held (under water or under a choke). A port that owns the breath of a
    /// body keeps Some whenever the head is under water in the step; None there = a world body owns it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breath_held_s: Option<f64>,
    /// Immersion second (on the clock of `immersed_s`) at which the hands went numb: the moment of the
    /// `HandsNumb` event, not the end of the step that found it. Some = the event was given, so it comes once
    /// per immersion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hands_numb_at_s: Option<f64>,
    /// The body has breathed water in since its head went under (the `Aspirate` event was given, once per
    /// time under water). False again when the head is up.
    #[serde(skip_serializing_if = "is_false")]
    pub aspirated: bool,
    /// Seconds a choked-out body has breathed air since the compression ended (the body comes to after a
    /// while); stays 0 while the neck is compressed or the head is under water.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choke_out_s: Option<f64>,
    /// The head is under water because the body was unconscious there, not by a dive or a shove: once it
    /// is awake in water it can stand in, the head comes up by itself.
    #[serde(skip_serializing_if = "is_false")]
    pub sank_unconscious: bool,
}

impl BodyState {
    pub fn is_default(&self) -> bool {
        *self == BodyState::default()
    }
}

impl Record for BodyState {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        for (k, v) in [("body.immersed_s", self.immersed_s), ("body.breath_held_s", self.breath_held_s), ("body.hands_numb_at_s", self.hands_numb_at_s), ("body.choke_out_s", self.choke_out_s)] {
            if let Some(v) = v {
                e.nonneg(k, v);
            }
        }
        // the same bounds as `BodyView.core_c`
        e.opt_range("body.core_c", self.core_c, 10.0, 46.0);
        e.opt_share("body.shiver_reserve", self.shiver_reserve);
        e.finish()
    }
}

/// A condition on a sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetCondition {
    pub level: u8,
    /// Fight-relative second until which it lasts; None = until removed.
    pub until_s: Option<f64>,
}

impl Record for ActorSheet {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("sheet.age_years", self.age_years);
        e.positive("sheet.mass_kg", self.mass_kg);
        e.positive("sheet.height_m", self.height_m);
        e.nonneg("sheet.blood_lost_l", self.blood_lost_l);
        e.rule(self.skills.values().any(|v| *v > SWIM_SKILL_MAX), "sheet.skills", "0..=100");
        for w in &self.wounds {
            e.nested(w);
        }
        e.nested(&self.body);
        e.finish()
    }
}

/// What kind of combatant an actor is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatantInfo {
    pub kind: CombatantKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species: Option<SpeciesId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub natural_weapons: Vec<WeaponKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buoyancy_n: Option<f64>,
    /// s10 2.8 FighterInfo.hungry: a beast that hunts now (s10 5.11 wants_to_attack). A hungry beast
    /// closes on its prey before it strikes; any other enemy it strikes only in reach.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hungry: bool,
    /// s10 2.8 FighterInfo.eats: what a beast preys on (s10 5.11 "prey kind in diet").
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub eats: BTreeSet<DietItem>,
    /// s10 2.8 FighterInfo.species_card: what the species' body can do in a fight; None = every move is
    /// allowed (s10 5.2 actor gate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species_card: Option<SpeciesCard>,
}

/// What the body of a species can do in a fight (s10 2.8 FighterInfo.species_card): the `species can run`
/// and `can swim` needs of the move catalog (s10 5.2), answered by the capability rules of s03 3.34.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesCard {
    pub run: bool,
    pub swim: bool,
}

/// One entry of a beast's diet (s10 2.8 DietItem).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DietItem {
    /// Persons (the "Sapient" of the diet lists).
    Sapient,
    Species(SpeciesId),
}

/// Gear of a combatant.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Gear {
    /// One entry per hand (None = empty hand).
    pub hands: Vec<Option<ItemId>>,
    /// Physics armour rows worn.
    pub worn: Vec<WeaponKey>,
    pub carried: Vec<ItemId>,
}

impl Gear {
    pub fn free_hands(&self) -> usize {
        self.hands.iter().filter(|h| h.is_none()).count()
    }
}

/// An item in a fight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightItem {
    pub kind: FightItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon: Option<WeaponKey>,
    pub mass_kg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_m: Option<f64>,
    /// On the ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<Xy>,
    /// Soaked mass, kg: what the item weighs while its carrier is in water (None = the dry mass).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet_mass_kg: Option<f64>,
    /// An aid item used up by its use (s10 2.8 Item.consumed): a bandage or tourniquet stays on the patient.
    #[serde(default = "crate::validate::yes", skip_serializing_if = "crate::validate::is_true")]
    pub consumed: bool,
}

/// A hold of one combatant on another or on an item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grab {
    pub target: ActorId,
    pub what: GrabWhat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
}

/// A formation of a side: ranks front to back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Formation {
    pub ranks: Vec<Vec<ActorId>>,
    pub facing: Compass,
}

impl Formation {
    /// The actor directly behind 'actor' (push_chain).
    pub fn behind(&self, actor: ActorId) -> Option<ActorId> {
        for (r, rank) in self.ranks.iter().enumerate() {
            if let Some(i) = rank.iter().position(|a| *a == actor) {
                return self.ranks.get(r + 1).and_then(|next| next.get(i).or(next.last())).copied();
            }
        }
        None
    }
}

/// Who holds a zone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneHold {
    pub holder: Option<SideId>,
    pub places: Vec<ZoneId>,
}

/// Environment of a fight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightEnv {
    pub lux: f64,
    pub footing: Footing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub situation: Option<PropKey>,
    /// Air, water and heat around the fighters, for the body port. A world scene leaves it empty on
    /// purpose: there the world body owns heat and cold (w3 3.15, one owner per fact) and steps in the
    /// scene's own environment. Its water covers the whole ground, except where `FightPorts::water_at`
    /// answers: there the depth and flow of that answer (depth 0 = dry) replace these.
    #[serde(default)]
    pub body: BodyEnv,
    /// Sound level of one melee blow at 1 m, dB (s10 5.5 step 4); None = the
    /// blow gives no sound signal, so an attacker out of sight is not noticed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blow_db: Option<f64>,
    /// Background sound level, dB; None = the checks' quiet default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient_db: Option<f64>,
}

/// What an observer may notice of another fighter (s10 5.5 step 4 passive_attention signal).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightSignal {
    pub distance_m: f64,
    /// Visible size, m (the other's height).
    pub size_m: f64,
    /// Out of sight (behind the observer).
    pub occluded: bool,
    /// Sound level at 1 m, dB; None = silent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_db: Option<f64>,
    /// Background level, dB; None = the port's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient_db: Option<f64>,
}

/// The place of one body-environment step of a fighter (requests/we-fight.md item 5): the body
/// environment at its point, its fight statuses (Under, Fainted, ...), its posture and its airway.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceEnv {
    pub body_env: BodyEnv,
    #[serde(default)]
    pub statuses: BTreeSet<FightStatus>,
    /// Decides how much water covers the head: far less for a lying body than for a standing one. The
    /// port trusts it, so the caller gives a prone, fainted or unconscious body as lying (s10 5.3 step 7).
    #[serde(default)]
    pub posture: Posture,
    #[serde(default)]
    pub airway: Airway,
}

/// Budget of one combatant for one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnBudget {
    pub action: u8,
    pub reaction: u8,
    pub move_m: f64,
}

/// Neighbours of a combatant at a breach.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RearInfo {
    pub of: Vec<ActorId>,
    #[serde(with = "crate::validate::pairs")]
    pub facing: BTreeMap<ActorId, Compass>,
}

/// The typed fight state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightState {
    pub arena: FightArena,
    #[serde(with = "crate::validate::pairs")]
    pub bodies: BTreeMap<ActorId, ActorSheet>,
    #[serde(with = "crate::validate::pairs")]
    pub info: BTreeMap<ActorId, CombatantInfo>,
    #[serde(with = "crate::validate::pairs")]
    pub sides: BTreeMap<ActorId, SideId>,
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub gear: BTreeMap<ActorId, Gear>,
    #[serde(default)]
    pub items: BTreeMap<ItemId, FightItem>,
    /// Holder -> grab.
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub grabbed: BTreeMap<ActorId, Grab>,
    /// Protected -> protector.
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub covers: BTreeMap<ActorId, ActorId>,
    #[serde(default)]
    pub formations: BTreeMap<SideId, Formation>,
    #[serde(default)]
    pub zones: BTreeMap<ZoneId, ZoneHold>,
    pub env: FightEnv,
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub status: BTreeMap<ActorId, BTreeSet<FightStatus>>,
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub forced: BTreeMap<ActorId, ForcedMove>,
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub turns: BTreeMap<ActorId, TurnBudget>,
    #[serde(default)]
    #[serde(with = "crate::validate::pairs")]
    pub rear: BTreeMap<ActorId, RearInfo>,
    /// (carrier, carried).
    #[serde(default)]
    pub carried: Vec<(ActorId, ActorId)>,
    pub moment: u32,
    pub time_s: f64,
}

impl FightState {
    pub fn has_status(&self, a: ActorId, s: FightStatus) -> bool {
        self.status.get(&a).is_some_and(|x| x.contains(&s))
    }
    /// Combatants still fighting (not fled, captive, surrendered, out or drowned).
    pub fn active(&self) -> Vec<ActorId> {
        let gone = [FightStatus::Fled, FightStatus::Captive, FightStatus::Surrendered, FightStatus::Out, FightStatus::Drowned, FightStatus::Dead];
        self.sides.keys().copied().filter(|a| !gone.iter().any(|s| self.has_status(*a, *s))).collect()
    }
    /// Sides with at least one active combatant, sorted.
    pub fn active_sides(&self) -> BTreeSet<SideId> {
        self.active().iter().filter_map(|a| self.sides.get(a)).copied().collect()
    }
}

impl Record for FightState {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("fight.time_s", self.time_s);
        e.nonneg("fight.env.lux", self.env.lux);
        e.opt_finite("fight.env.blow_db", self.env.blow_db);
        e.opt_finite("fight.env.ambient_db", self.env.ambient_db);
        e.nested(&self.env.body);
        e.rule(self.bodies.keys().any(|a| !self.sides.contains_key(a)), "fight.sides", "every body has a side");
        e.rule(self.grabbed.iter().any(|(h, g)| *h == g.target), "fight.grabbed", "grabs oneself");
        e.rule(self.covers.iter().any(|(p, c)| p == c), "fight.covers", "covers oneself");
        for s in self.bodies.values() {
            e.nested(s);
        }
        e.finish()
    }
}

/// Losses of a fight.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Losses {
    pub killed: Vec<ActorId>,
    pub wounded: Vec<ActorId>,
    pub drowned: Vec<ActorId>,
    pub fled: Vec<ActorId>,
    pub captive: Vec<ActorId>,
    pub by_side: BTreeMap<SideId, SideLosses>,
}

/// Losses of one side.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SideLosses {
    pub killed: u32,
    pub wounded: u32,
    pub drowned: u32,
    pub fled: u32,
    pub captive: u32,
}

/// How a fight ended. Parted: alive and standing, stopped without flight or defeat; Fled: a side
/// fled (holder = remaining side); Won: a side removed by force; BothOut: both stopped in the same moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightEnd {
    /// None for Parted and BothOut.
    pub holder: Option<SideId>,
    pub reason: FightEndReason,
    /// Always true; triggers scene end kind SideStopped.
    pub side_stopped: bool,
    pub losses: Losses,
    #[serde(default)]
    pub carried: Vec<(ActorId, ActorId)>,
}

impl Record for FightEnd {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        let needs_holder = matches!(self.reason, FightEndReason::Fled | FightEndReason::Won);
        e.rule(needs_holder != self.holder.is_some(), "fight_end.holder", "holder iff fled or won");
        e.rule(!self.side_stopped, "fight_end.side_stopped", "always true");
        e.finish()
    }
}

/// A zone taken (no side stopped; zone_taken is NOT a fight end reason).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneTaken {
    pub holder: SideId,
    pub zone: ZoneId,
    pub losses: Losses,
    #[serde(default)]
    pub carried: Vec<(ActorId, ActorId)>,
}

/// The outcome of a fight; None while the fight goes on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FightOutcome {
    End(FightEnd),
    ZoneTaken(ZoneTaken),
}

// ---------------------------------------------------------------- port results

/// A sealed check result (replayable: the key stream that drew it is part of it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub target: i32,
    pub roll: u32,
    pub degree: Degree,
    pub key: we_core::rng::Key128,
}

/// Opposed check result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpposedResult {
    pub active_won: bool,
    pub active: CheckResult,
    pub passive: CheckResult,
}

/// Force against force.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForceContest {
    pub a_wins: bool,
    pub force_a_n: f64,
    pub force_b_n: f64,
}

/// Capacities of a sheet (0..1 shares of a reference adult).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capacities {
    pub reaction: f64,
    pub strength: f64,
    pub agility: f64,
    pub endurance: f64,
    pub perception: f64,
}

/// Passive attention result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionResult {
    pub possible: bool,
    pub score: f64,
}

/// Strike result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrikeResult {
    pub hit: bool,
    pub part: Option<BodyPart>,
    pub wound: Option<Wound>,
    pub sheet: ActorSheet,
    pub attack: CheckResult,
    pub defense: Option<CheckResult>,
    /// Hand bruise of the striker.
    pub striker_wound: Option<Wound>,
    pub striker_sheet: ActorSheet,
}

/// Strike request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrikeSpec {
    pub weapon: WeaponKey,
    pub defense: Option<Defense>,
    pub anticipated: bool,
    pub advantage: u32,
    pub disadvantage: u32,
    pub defense_disadvantage: u32,
    pub armor: Vec<WeaponKey>,
    pub distance_m: f64,
}

/// Aid result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AidResult {
    pub done: bool,
    pub sheet: ActorSheet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::actions::CodeKey>,
    /// The rolled degree of the helper's check; None = the aid needed no check or was not possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
}

/// Load to drag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragLoad {
    pub mass_kg: f64,
    pub buoyancy_n: Option<f64>,
    pub medium: Medium,
}

/// Drag result: speed 0 = cannot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragResult {
    pub speed_m_s: f64,
    pub force_n: f64,
    pub need_n: f64,
}

/// What a hold grips.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldWhat {
    pub kind: GrabWhat,
    pub mass_kg: f64,
}

/// Result of one body-environment step of a fighter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvStepResult {
    pub sheet: ActorSheet,
    pub events: Vec<crate::body::BodyEnvEvent>,
}

/// Water at a fight point: depth (0 = dry ground) and flow vector (m/s east, north). A current whose
/// direction is unknown has no vector: its speed is in `undirected_ms`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightWater {
    pub depth_m: f64,
    pub flow_m_s: Xy,
    /// Speed (m/s) of a current whose direction is unknown; `flow_m_s` is zero then. None = still water or a
    /// current with a vector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undirected_ms: Option<f64>,
}

scale!(
    /// Raw relative side as a port gives it.
    RelRaw { Front => "front", FlankL => "flank_l", FlankR => "flank_r", Rear => "rear" });

impl RelRaw {
    pub fn side(self) -> RelSide {
        match self {
            RelRaw::Front => RelSide::Front,
            RelRaw::FlankL | RelRaw::FlankR => RelSide::Flank,
            RelRaw::Rear => RelSide::Rear,
        }
    }
}

/// Morale result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoraleResult {
    pub effect: FearState,
    pub until_s: Option<f64>,
}

/// A weapon record (natural or carried).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponRecord {
    pub key: WeaponKey,
    /// The skill the weapon is used with (s10 2.8 WeaponRec.skill).
    pub skill: SkillId,
    pub mass_kg: f64,
    pub speed_m_s: f64,
    /// Striking surface, cm2 (s10 2.8 WeaponRec.contact_cm2).
    pub contact_cm2: f64,
    /// Longest strike distance, m: the melee reach, or the maximum range of a missile weapon.
    pub reach_m: f64,
    /// Effective range of a missile weapon, m (s10 2.8 WeaponRec.range_m); None = melee (s10 5.5 step 1:
    /// a weapon without range_m is out of reach beyond reach_m). A missile weapon does not engage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_m: Option<f64>,
    pub kind: WoundKind,
}

impl WeaponRecord {
    /// A missile weapon (it has an effective range).
    pub fn is_ranged(&self) -> bool {
        self.range_m.is_some()
    }
}

/// The ports of the fight resolver (s01 3.13 PORT_SIGNATURES). Every method is deterministic in its
/// arguments; random draws use only the given stream.
pub trait FightPorts {
    #[allow(clippy::too_many_arguments)]
    fn check(&self, sheet: &ActorSheet, skill: SkillId, rng: Stream, difficulty: Difficulty, tool: &SimpleValue, env: &FightEnv, advantage: u32, disadvantage: u32, modifier: i32) -> Known<CheckResult>;
    fn opposed(&self, active: &CheckResult, passive: &CheckResult) -> Known<OpposedResult>;
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> Known<ForceContest>;
    fn save_shock(&self, sheet: &ActorSheet, rng: Stream) -> Known<ShockEffect>;
    fn capacities(&self, sheet: &ActorSheet) -> Known<Capacities>;
    fn vital_status(&self, sheet: &ActorSheet) -> Known<VitalStatus>;
    fn passive_attention(&self, observer: &ActorSheet, signal: &FightSignal, env: &FightEnv) -> Known<AttentionResult>;
    fn effective_force_n(&self, sheet: &ActorSheet) -> Known<f64>;
    fn start_turn(&self, sheet: &ActorSheet, round_s: f64) -> Known<TurnBudget>;
    /// Spend from a turn budget; false if not enough.
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool;
    /// Costs half the movement budget.
    fn stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, round_s: f64) -> Known<()>;
    fn add_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey, until_s: Option<f64>, level: u8);
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey);
    /// WEAPONS table ("fist" must exist: it gives arm reach).
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord>;
    fn strike_wound(&self, attacker: &ActorSheet, defender: &ActorSheet, spec: &StrikeSpec, rng: Stream, env: &FightEnv) -> Known<StrikeResult>;
    fn aid(&self, helper: &ActorSheet, patient: &ActorSheet, kind: AidKind, rng: Stream) -> Known<AidResult>;
    fn fall_wound(&self, sheet: &ActorSheet, height_m: f64, surface: Surface, rng: Stream) -> Known<Option<Wound>>;
    /// Fight = physics round_s.
    fn step_seconds(&self, kind: SceneKind) -> f64;
    fn duration_s(&self, key: &DurationKey, sheet: &ActorSheet) -> Known<f64>;
    fn drag_plan(&self, carriers: &[ActorSheet], load: &DragLoad, env: &FightEnv) -> Known<DragResult>;
    fn hold(&self, sheet: &ActorSheet, what: &HoldWhat) -> Known<f64>;
    /// One body-environment step. The body state goes in and comes back on `sheet.body`. A port that owns the
    /// breath of the body returns `breath_held_s` = Some whenever the head is under water in the step
    /// (`Airway::Water`); a port that leaves it to a world body returns None, and then no fight move ends
    /// that fighter's `Under`.
    fn env_advance(&self, sheet: &ActorSheet, place: &PlaceEnv, seconds: f64, rng: Stream, effort_met: f64) -> Known<EnvStepResult>;
    /// The port's own water map at a point. None = the map has no answer there: the depth and flow of
    /// `FightEnv.body` hold, and the point is land only when that gives no depth either. A port that knows
    /// the point is dry answers depth 0, or the water of `FightEnv.body` would cover it.
    fn water_at(&self, env: &FightEnv, pos: Xy) -> Option<FightWater>;
    /// Still water, skill 0..100.
    fn swim_speed_m_s(&self, sheet: &ActorSheet, water: &FightWater) -> Known<f64>;
    fn head_under(&self, sheet: &ActorSheet, water: &FightWater, posture: Posture) -> Known<bool>;
    /// 0 if grabbed or incapable; step = m/s * step_s.
    fn move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> Known<f64>;
    fn rel_angle(&self, arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw>;
    fn distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64>;
    fn push_chain(&self, formation: &Formation, actor: ActorId) -> Option<ActorId> {
        formation.behind(actor)
    }
    /// Fear of 'actor' after a moment: 'events' are the fight events of that moment, 'rng' the stream
    /// of its saves (keyed by the fight).
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent], rng: Stream) -> Known<MoraleResult>;
    fn species_can(&self, info: &CombatantInfo, action: &MoveKey, age_years: f64) -> (bool, Option<crate::actions::CodeKey>);
    /// All the natural weapons of the fighter, or an empty list when one of them has no record; the caller
    /// then asks `weapon` for each key, which gives the gap.
    fn natural_weapons(&self, info: &CombatantInfo, sheet: &ActorSheet) -> Vec<WeaponRecord>;
}

scale!(
    /// What a turn budget spends.
    TurnSpend { Action => "action", Reaction => "reaction", Move => "move" });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};
    use we_core::id::PersonId;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    #[test]
    fn fight_end_rules() {
        let end = FightEnd { holder: Some(SideId(1)), reason: FightEndReason::Fled, side_stopped: true, losses: Losses::default(), carried: vec![] };
        assert!(end.check().is_ok());
        assert!(FightEnd { holder: None, ..end.clone() }.check().is_err());
        assert!(FightEnd { reason: FightEndReason::Parted, ..end.clone() }.check().is_err());
        assert!(FightEnd { holder: None, reason: FightEndReason::BothOut, ..end.clone() }.check().is_ok());
        assert_eq!(EndKind::of_fight(FightEndReason::Won), EndKind::Won);
        let o = FightOutcome::End(end);
        let back: FightOutcome = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn gear_and_events() {
        assert!(StrikeGear { weapon: WeaponKey::new("fist").unwrap(), item: None, defense: Some(Defense::Dodge), defense_item: Some(ItemId(1)) }.check().is_err());
        let ev = FightEvent { code: crate::actions::CodeKey::new("hit").unwrap(), actor: Some(p(1)), target: None, forced: false, part: Some(BodyPart::Head), sound: None, moment: 2, data: SimpleValue::int(5) };
        assert!(ev.public().data.is_null());
        assert_eq!(parse_fight_event(&serde_json::to_string(&ev).unwrap()), ev);
        assert_eq!(RelRaw::FlankL.side(), RelSide::Flank);
        assert!((retreat_step_m(1.4, ROUND_S) - 4.2).abs() < 1e-12);
    }

    #[test]
    fn body_state_rides_on_the_sheet() {
        let mut sh = ActorSheet { actor: p(1), age_years: 30.0, mass_kg: 70.0, height_m: 1.75, sex: None, conditions: BTreeMap::new(), wounds: vec![], blood_lost_l: 0.0, skills: BTreeMap::new(), body: BodyState::default() };
        // a resting body writes no body field (old sheets parse unchanged)
        assert!(!to_json(&sh).unwrap().contains("\"body\""));
        sh.body = BodyState { core_c: Some(34.5), shiver_reserve: Some(0.4), immersed_s: Some(0.0), breath_held_s: Some(12.0), hands_numb_at_s: None, aspirated: true, choke_out_s: None, sank_unconscious: true };
        assert!(sh.check().is_ok());
        let back: ActorSheet = parse(&to_json(&sh).unwrap()).unwrap();
        assert_eq!(back, sh);
        sh.body.shiver_reserve = Some(1.5);
        assert!(sh.check().is_err(), "a reserve is a share");
        sh.body.shiver_reserve = None;
        sh.body.breath_held_s = Some(-1.0);
        assert!(sh.check().is_err());
        sh.body.breath_held_s = None;
        // a core past the death lines never crosses them, so a value no living body has is refused
        for (core, ok) in [(5.0, false), (10.0, true), (46.0, true), (60.0, false), (f64::NAN, false)] {
            sh.body.core_c = Some(core);
            assert_eq!(sh.check().is_ok(), ok, "core {core}");
        }
        let pe = PlaceEnv::default();
        assert_eq!((pe.posture, pe.airway), (Posture::Stand, Airway::Open));
        assert_eq!(BodyEnvEventKind::from_key("surfaced"), Some(BodyEnvEventKind::Surfaced));
    }

    #[test]
    fn combatant_info_carries_hunger_diet_and_species_card() {
        let eats: BTreeSet<DietItem> = [DietItem::Sapient, DietItem::Species(SpeciesId(7))].into_iter().collect();
        let shark = CombatantInfo { kind: CombatantKind::Beast, width_m: None, species: Some(SpeciesId(9)), natural_weapons: vec![], buoyancy_n: None, hungry: true, eats, species_card: Some(SpeciesCard { run: false, swim: true }) };
        let j = serde_json::to_string(&shark).unwrap();
        assert!(j.contains(r#""species_card":{"run":false,"swim":true}"#), "{j}");
        assert_eq!(serde_json::from_str::<CombatantInfo>(&j).unwrap(), shark);
        // a record written before these fields reads as not hungry, no diet, no card, and is written back unchanged
        let old = r#"{"kind":"beast"}"#;
        let info: CombatantInfo = serde_json::from_str(old).unwrap();
        assert!(!info.hungry && info.eats.is_empty());
        assert_eq!(info.species_card, None);
        assert_eq!(serde_json::to_string(&info).unwrap(), old);
        // a card answers both needs and nothing else
        assert!(serde_json::from_str::<SpeciesCard>(r#"{"run":true}"#).is_err());
        assert!(serde_json::from_str::<SpeciesCard>(r#"{"run":true,"swim":true,"fly":true}"#).is_err());
    }

    #[test]
    fn weapon_record_range_makes_it_ranged() {
        let bow = WeaponRecord { key: WeaponKey::new("bow").unwrap(), skill: SkillId::ARCHERY, mass_kg: 0.06, speed_m_s: 55.0, contact_cm2: 0.3, reach_m: 220.0, range_m: Some(60.0), kind: WoundKind::Pierce };
        let j = serde_json::to_string(&bow).unwrap();
        let back: WeaponRecord = serde_json::from_str(&j).unwrap();
        assert_eq!(back, bow);
        assert!(back.is_ranged());
        let club = WeaponRecord { key: WeaponKey::new("club").unwrap(), skill: SkillId::MELEE, reach_m: 1.0, range_m: None, kind: WoundKind::Blunt, ..bow };
        let j = serde_json::to_string(&club).unwrap();
        assert!(!j.contains("range_m"), "{j}");
        let back: WeaponRecord = serde_json::from_str(&j).unwrap();
        assert_eq!(back, club);
        assert!(!back.is_ranged());
    }

    #[test]
    fn aid_result_carries_the_degree_of_the_check() {
        let sheet = ActorSheet { actor: p(1), age_years: 30.0, mass_kg: 70.0, height_m: 1.75, sex: None, conditions: BTreeMap::new(), wounds: vec![], blood_lost_l: 0.0, skills: BTreeMap::new(), body: BodyState::default() };
        let rolled = AidResult { done: true, sheet, reason: None, degree: Some(Degree::Great) };
        let j = serde_json::to_string(&rolled).unwrap();
        assert!(j.contains(r#""degree":"great""#), "{j}");
        assert_eq!(serde_json::from_str::<AidResult>(&j).unwrap(), rolled);
        let unrolled = AidResult { degree: None, ..rolled };
        let j = serde_json::to_string(&unrolled).unwrap();
        assert!(!j.contains("degree"), "{j}");
        assert_eq!(serde_json::from_str::<AidResult>(&j).unwrap(), unrolled);
    }

    fn parse_fight_event(s: &str) -> FightEvent {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn state_queries() {
        let sheet = |a| ActorSheet { actor: a, age_years: 30.0, mass_kg: 70.0, height_m: 1.75, sex: None, conditions: BTreeMap::new(), wounds: vec![], blood_lost_l: 0.0, skills: BTreeMap::new(), body: BodyState::default() };
        let mut st = FightState {
            arena: FightArena::default(),
            bodies: [(p(1), sheet(p(1))), (p(2), sheet(p(2)))].into_iter().collect(),
            info: BTreeMap::new(),
            sides: [(p(1), SideId(1)), (p(2), SideId(2))].into_iter().collect(),
            gear: BTreeMap::new(),
            items: BTreeMap::new(),
            grabbed: BTreeMap::new(),
            covers: BTreeMap::new(),
            formations: BTreeMap::new(),
            zones: BTreeMap::new(),
            env: FightEnv { lux: 100.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None },
            status: BTreeMap::new(),
            forced: BTreeMap::new(),
            turns: BTreeMap::new(),
            rear: BTreeMap::new(),
            carried: vec![],
            moment: 0,
            time_s: 0.0,
        };
        assert!(st.check().is_ok());
        assert_eq!(st.active_sides().len(), 2);
        st.status.entry(p(2)).or_default().insert(FightStatus::Fled);
        assert_eq!(st.active(), vec![p(1)]);
        let back: FightState = parse(&to_json(&st).unwrap()).unwrap();
        assert_eq!(back, st);
        // the sound levels of the fight are numbers when they are given
        for (blow, ambient, ok) in [(Some(80.0), Some(30.0), true), (Some(f64::NAN), None, false), (None, Some(f64::INFINITY), false)] {
            let mut loud = st.clone();
            (loud.env.blow_db, loud.env.ambient_db) = (blow, ambient);
            assert_eq!(loud.check().is_ok(), ok, "blow {blow:?}, ambient {ambient:?}");
        }
        // the body environment of the fight keeps its own contract: rh is a share, depth and flow are not negative
        let water = BodyEnv { air_c: Some(35.0), rh: Some(0.4), depth_m: Some(0.0), flow_ms: Some(0.0), ..BodyEnv::default() };
        for (body, ok) in [
            (water.clone(), true),
            (BodyEnv { rh: Some(40.0), ..water.clone() }, false),
            (BodyEnv { flow_ms: Some(-2.0), ..water.clone() }, false),
            (BodyEnv { depth_m: Some(f64::NAN), ..water.clone() }, false),
        ] {
            let mut around = st.clone();
            around.env.body = body.clone();
            assert_eq!(around.check().is_ok(), ok, "{body:?}");
        }
        let f = Formation { ranks: vec![vec![p(1), p(2)], vec![p(3)]], facing: Compass::new(0.0) };
        assert_eq!(f.behind(p(1)), Some(p(3)));
        assert_eq!(f.behind(p(2)), Some(p(3)));
        assert_eq!(f.behind(p(3)), None);
    }
}
