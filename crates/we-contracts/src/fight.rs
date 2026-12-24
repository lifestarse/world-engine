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
    /// closes on its prey before it strikes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hungry: bool,
    /// s10 2.8 FighterInfo.eats: what a beast preys on (s10 5.11 "prey kind in diet").
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub eats: BTreeSet<DietItem>,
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
    #[serde(default)]
    pub body: BodyEnv,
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

/// Water at a fight point: depth and flow vector (m/s east, north). None = land.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FightWater {
    pub depth_m: f64,
    pub flow_m_s: Xy,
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
    fn passive_attention(&self, observer: &ActorSheet, signal: f64, env: &FightEnv) -> Known<AttentionResult>;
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
    fn env_advance(&self, sheet: &ActorSheet, env: &BodyEnv, seconds: f64, rng: Stream, effort_met: f64) -> Known<EnvStepResult>;
    /// None = land.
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
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent]) -> Known<MoraleResult>;
    fn species_can(&self, info: &CombatantInfo, action: &MoveKey, age_years: f64) -> (bool, Option<crate::actions::CodeKey>);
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

    fn parse_fight_event(s: &str) -> FightEvent {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn state_queries() {
        let sheet = |a| ActorSheet { actor: a, age_years: 30.0, mass_kg: 70.0, height_m: 1.75, sex: None, conditions: BTreeMap::new(), wounds: vec![], blood_lost_l: 0.0, skills: BTreeMap::new() };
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
            env: FightEnv { lux: 100.0, footing: Footing::Good, situation: None, body: BodyEnv::default() },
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
        let f = Formation { ranks: vec![vec![p(1), p(2)], vec![p(3)]], facing: Compass::new(0.0) };
        assert_eq!(f.behind(p(1)), Some(p(3)));
        assert_eq!(f.behind(p(2)), Some(p(3)));
        assert_eq!(f.behind(p(3)), None);
    }
}
