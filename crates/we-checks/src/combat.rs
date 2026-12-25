//! The combat kernel (p6 3.14): hit and damage are separate; hit location by body-surface share;
//! kinetic energy, armour layers by damage kind, blunt transfer through rigid armour, severity grades
//! 0..5, vessel hits, bleeding with exponential clotting, the striker's hand, initiative by reaction
//! time, per-round action economy, standing up.
//!
//! Provenance (p6 8.1): an `AttackRecord` is made only by `Judge::attack`; it freezes the weapon
//! fingerprint, the armour worn, the impact speed and both body masses. The guarantee is in the types:
//! `AttackRecord` and `DamageRecord` have private fields and **no** `Deserialize`, so a controller holding
//! JSON cannot turn it into a record. The engine keeps records in its own `AttackLedger` and resolves
//! damage by `AttackId` (`Judge::resolve_damage_by_id`); the ledger is engine state, loaded only from the
//! engine's own store. The digest each record carries is a replay-audit / corruption check (p6 8.1
//! `ResultDigest`), not a MAC: it detects a damaged store, not a forger who can write the store.
//! `resolve_damage` accepts only a record for the same exchange, and its dice are keyed by the exchange,
//! not by any caller key, so damage cannot be re-chosen or fished for.
//!
//! The engine's ledger loads from its own store; a record cannot be built from JSON:
//!
//! ```
//! let ledger: we_checks::combat::AttackLedger = serde_json::from_str("[]").unwrap();
//! assert!(ledger.is_empty());
//! ```
//!
//! ```compile_fail
//! let _r: we_checks::combat::AttackRecord = serde_json::from_str("{}").unwrap();
//! ```
//!
//! ```compile_fail
//! let _d: we_checks::combat::DamageRecord = serde_json::from_str("{}").unwrap();
//! ```

use crate::actor::{
    add_condition, can_act, capacities, is_limb, part_factors_of, remove_condition, Actor, Condition, DamageKind, Wound,
    EXHAUSTED_MAX,
};
use crate::body_ref::{blood_volume_l, hit_shares, Body, REF_MASS_KG, REF_REACTION_MS, REF_SPRINT_M_S};
use crate::dice::{DiceSource, RollKey};
use crate::error::{finite, non_negative, CheckError};
use crate::ids::{AttackId, WoundId, WoundIds};
use crate::judge::{Judge, Rules};
use crate::resolve::{opposed, CheckCtx, CheckResult, Env, Tool};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::{Fingerprint, Hash128};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::{BodyPart, Degree, SkillId};

// ------------------------------------------------------------------------------------------ tables
// Values are engineering guesses of the Python ("[not verified]" there); kept as data provenance.

/// Aim penalty by part (BodyPart::ALL order).
pub const AIM_PENALTY: [f64; 8] = [-30.0, -40.0, -5.0, -10.0, -20.0, -20.0, -15.0, -15.0];
/// Penetrating tolerance, J. // [unverified]
pub const TOLERANCE_J: [f64; 8] = [50.0, 20.0, 100.0, 60.0, 60.0, 60.0, 120.0, 120.0];
/// Blunt tolerance, J. // [unverified]
pub const BLUNT_TOLERANCE_J: [f64; 8] = [120.0, 60.0, 250.0, 150.0, 200.0, 200.0, 300.0, 300.0];
/// Lowest blunt severity that splits the skin and bleeds outward (scalp over the skull splits at 3,
/// elsewhere at 4). // [unverified]
pub const BLUNT_SPLIT_SEVERITY: [u8; 8] = [3, 4, 4, 4, 4, 4, 4, 4];
/// Chance that a deep wound reaches a major vessel or vital organ.
pub const VESSEL_CHANCE: [f64; 8] = [0.35, 0.30, 0.20, 0.12, 0.04, 0.04, 0.06, 0.06];
/// Fix p6 7.1: highest blunt severity per part; on the head, 5 (skull fracture / brain) needs ratio >= 4
/// and a vital roll at VESSEL_CHANCE.
pub const BLUNT_MAX_SEVERITY: [u8; 8] = [5, 4, 4, 4, 4, 4, 4, 4];
/// Tolerance factor by damage kind (Blunt, Cut, Pierce).
pub const KIND_FACTOR: [f64; 3] = [1.0, 0.5, 0.35];
/// Ratio thresholds of severities 1..5.
pub const SEVERITY_LIMITS: [f64; 5] = [0.15, 0.4, 1.0, 2.0, 4.0];
/// Outward bleeding by severity, ml/min.
pub const BLEED_ML_MIN: [f64; 6] = [0.0, 0.0, 3.0, 15.0, 60.0, 800.0];
/// Bleeding factor by kind (Blunt, Cut, Pierce).
pub const BLEED_KIND: [f64; 3] = [0.15, 1.0, 0.7];
/// Clotting time constant by severity, s; None = never clots.
pub const CLOT_TAU_S: [Option<f64>; 6] = [Some(1.0), Some(120.0), Some(300.0), Some(900.0), Some(1200.0), None];
/// Pressing a wound multiplies its bleeding (owner).
pub const PRESS_FACTOR: f64 = 0.2;
/// Bandage floor for severity 5 (owner).
const BANDAGE_FLOOR_SEV5: f64 = 0.5;
/// Share of blow energy passed through armour that was not penetrated. // [unverified]
pub const BLUNT_TRANSFER: f64 = 0.25;
/// A missile faster than this cannot be dodged without anticipation.
pub const FAST_MISSILE_M_S: f64 = 150.0;
/// The striking hand of a bare-fist blow. // [unverified] handedness
pub const STRIKER_PART: BodyPart = BodyPart::RightArm;
/// Default length of a combat round, s (p6 7.9: a named constant; C5: callers pass the scene step).
pub const DEFAULT_ROUND_S: f64 = 3.0;
/// Speed share while prone.
pub const PRONE_SPEED_SHARE: f64 = 0.15;
/// Initiative milliseconds per point of the d100 (centred on 50.5).
pub const INITIATIVE_MS_PER_POINT: f64 = 4.0;
/// Damage bonus by attack degree: Success 1.0, Great 1.15, Critical 1.3.
pub fn degree_bonus(d: Degree) -> f64 {
    match d {
        Degree::Critical => 1.3,
        Degree::Great => 1.15,
        _ => 1.0,
    }
}

/// Bandage factor by surgery check degree (owner).
fn bandage_factor(d: Degree) -> f64 {
    match d.value() {
        3 => 0.1,
        2 => 0.2,
        1 => 0.35,
        -1 => 0.7,
        -2 => 0.9,
        _ => 1.0,
    }
}

/// What a bandage multiplies the bleeding of a wound of `severity` by: `bandage_factor` of the surgery
/// check degree, for severity 5 not below `BANDAGE_FLOOR_SEV5` (s06 3.13 aid). The one rule for every
/// bandage, on a body and on a sheet.
pub fn bandage_bleed_factor(severity: u8, degree: Degree) -> f64 {
    let f = bandage_factor(degree);
    if severity >= 5 {
        f.max(BANDAGE_FLOOR_SEV5)
    } else {
        f
    }
}

/// Kinetic energy, J (9 mm: 518.4 J; arrow: 90.75 J).
pub fn kinetic_energy_j(mass_kg: f64, speed_m_s: f64) -> f64 {
    0.5 * mass_kg * speed_m_s * speed_m_s
}

/// Severity grade of a ratio: count of SEVERITY_LIMITS <= r (0..5).
pub fn grade(ratio: f64) -> u8 {
    SEVERITY_LIMITS.iter().filter(|&&l| ratio >= l).count() as u8
}

/// Outward bleeding of a wound, ml/min: 0 for a closed bruise (blunt below the split severity), else
/// BLEED_ML_MIN[sev] * BLEED_KIND[kind] * (2 on the neck), rounded to 3 decimals.
pub fn wound_bleed_ml_min(severity: u8, kind: DamageKind, part: BodyPart) -> f64 {
    let sev = usize::from(severity.min(5));
    if kind == DamageKind::Blunt && severity < BLUNT_SPLIT_SEVERITY[part as usize] {
        return 0.0;
    }
    let neck = if part == BodyPart::Neck { 2.0 } else { 1.0 };
    math::round_to(BLEED_ML_MIN[sev] * BLEED_KIND[kind.index()] * neck, 3)
}

// --------------------------------------------------------------------------------- weapons, armour

/// Muscle-driven or stored energy.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Power {
    Body,
    Stored,
}

/// A weapon (p6 2.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weapon {
    pub name: String,
    pub skill: SkillId,
    pub kind: DamageKind,
    pub mass_kg: f64,
    pub speed_m_s: f64,
    pub contact_cm2: f64,
    pub powered: Power,
    /// Melee reach, m (default 1.0 when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_m: Option<f64>,
    /// Missile effective range, m. Its presence makes the weapon ranged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_range_m: Option<f64>,
    #[serde(default)]
    pub drag_per_m: f64,
    /// Used as tool quality, -25..25.
    #[serde(default)]
    pub quality: f64,
    /// The striking surface is the striker's own body (fist): rigid armour hurts the hand.
    #[serde(default)]
    pub bare_hand: bool,
}

impl Weapon {
    pub fn is_ranged(&self) -> bool {
        self.range_m.is_some()
    }
    pub fn reach(&self) -> f64 {
        self.reach_m.unwrap_or(1.0)
    }
    /// Max range: given, else 8 x range.
    pub fn max_range(&self) -> Option<f64> {
        self.range_m.map(|r| self.max_range_m.unwrap_or(8.0 * r))
    }
    pub fn validate(&self) -> Result<(), CheckError> {
        if self.name.is_empty() {
            return Err(InvalidInput::new("weapon.name", InvalidReason::Empty).into());
        }
        non_negative(self.mass_kg, "weapon.mass_kg")?;
        non_negative(self.speed_m_s, "weapon.speed_m_s")?;
        non_negative(self.contact_cm2, "weapon.contact_cm2")?;
        non_negative(self.drag_per_m, "weapon.drag_per_m")?;
        finite(self.quality, "weapon.quality")?;
        for v in [self.reach_m, self.range_m, self.max_range_m].into_iter().flatten() {
            non_negative(v, "weapon.range")?;
        }
        if self.range_m == Some(0.0) {
            return Err(InvalidInput::new("weapon.range_m", InvalidReason::Other("must be > 0")).into());
        }
        Ok(())
    }
    /// Fingerprint of every stat (frozen in an attack record: same name, other stats is another weapon).
    pub fn print(&self) -> Hash128 {
        self.fingerprint()
    }
    #[allow(clippy::too_many_arguments)]
    fn melee(name: &str, kind: DamageKind, mass: f64, speed: f64, contact: f64, reach: f64) -> Weapon {
        Weapon {
            name: name.into(),
            skill: SkillId::MELEE,
            kind,
            mass_kg: mass,
            speed_m_s: speed,
            contact_cm2: contact,
            powered: Power::Body,
            reach_m: Some(reach),
            range_m: None,
            max_range_m: None,
            drag_per_m: 0.0,
            quality: 0.0,
            bare_hand: false,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn missile(name: &str, skill: SkillId, mass: f64, speed: f64, contact: f64, range: f64, max: f64, drag: f64) -> Weapon {
        Weapon {
            name: name.into(),
            skill,
            kind: DamageKind::Pierce,
            mass_kg: mass,
            speed_m_s: speed,
            contact_cm2: contact,
            powered: Power::Stored,
            reach_m: None,
            range_m: Some(range),
            max_range_m: Some(max),
            drag_per_m: drag,
            quality: 0.0,
            bare_hand: false,
        }
    }
}

/// One armour layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmorLayer {
    pub name: String,
    pub parts: BTreeSet<BodyPart>,
    /// Energy stopped per kind (Blunt, Cut, Pierce), J. // [unverified]
    pub absorb_j: [f64; 3],
    /// Metal rings or plate: never penetrated by a blunt blow.
    pub rigid: bool,
}

impl ArmorLayer {
    pub fn covers(&self, p: BodyPart) -> bool {
        self.parts.contains(&p)
    }
    pub fn validate(&self) -> Result<(), CheckError> {
        if self.name.is_empty() {
            return Err(InvalidInput::new("armor.name", InvalidReason::Empty).into());
        }
        for a in self.absorb_j {
            non_negative(a, "armor.absorb_j")?;
        }
        Ok(())
    }
    fn new(name: &str, parts: &[BodyPart], cut: f64, pierce: f64, blunt: f64, rigid: bool) -> ArmorLayer {
        ArmorLayer { name: name.into(), parts: parts.iter().copied().collect(), absorb_j: [blunt, cut, pierce], rigid }
    }
}

/// The default catalogs (p6 3.14 tables) plus anything loaded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub weapons: BTreeMap<String, Weapon>,
    pub armor: BTreeMap<String, ArmorLayer>,
}

impl Default for Catalog {
    fn default() -> Self {
        Catalog::standard()
    }
}

impl Catalog {
    /// Weapons fist, knife, club, sword, spear, axe, mace, shield_bash, longbow_arrow, pistol_9mm; armour
    /// leather, gambeson, mail, plate_2mm, helmet. Derived rows: axe/mace speed = mean of club and sword;
    /// shield_bash v = 8 sqrt(2.5/7.5), mass = fist + shield 5 kg, reach = fist.
    pub fn standard() -> Catalog {
        use BodyPart::*;
        use DamageKind::*;
        let mut fist = Weapon::melee("fist", Blunt, 2.5, 8.0, 40.0, 0.7);
        fist.bare_hand = true;
        let ws = vec![
            fist,
            Weapon::melee("knife", Pierce, 1.2, 7.0, 0.5, 0.7),
            Weapon::melee("club", Blunt, 1.5, 12.0, 12.0, 1.1),
            Weapon::melee("sword", Cut, 2.0, 12.0, 2.0, 1.4),
            Weapon::melee("spear", Pierce, 2.5, 7.0, 1.0, 2.5),
            Weapon::melee("axe", Cut, 1.2, 12.0, 2.4, 1.5),
            Weapon::melee("mace", Blunt, 1.5, 12.0, 4.0, 1.3),
            Weapon::melee("shield_bash", Blunt, 7.5, 4.62, 15.0, 0.7),
            Weapon::missile("longbow_arrow", SkillId::ARCHERY, 0.06, 55.0, 0.5, 60.0, 220.0, 0.0012),
            Weapon::missile("pistol_9mm", SkillId::FIREARMS, 0.008, 360.0, 0.64, 25.0, 200.0, 0.0024),
        ];
        let torso = [Chest, Abdomen];
        let arms_torso = [Chest, Abdomen, LeftArm, RightArm];
        let all_but_head = [Chest, Abdomen, LeftArm, RightArm, LeftLeg, RightLeg];
        let ar = vec![
            ArmorLayer::new("leather", &torso, 30.0, 15.0, 10.0, false),
            ArmorLayer::new("gambeson", &all_but_head, 60.0, 35.0, 25.0, false),
            ArmorLayer::new("mail", &arms_torso, 250.0, 60.0, 10.0, true),
            ArmorLayer::new("plate_2mm", &torso, 1000.0, 140.0, 40.0, true),
            ArmorLayer::new("helmet", &[Head], 500.0, 110.0, 35.0, true),
        ];
        Catalog {
            weapons: ws.into_iter().map(|w| (w.name.clone(), w)).collect(),
            armor: ar.into_iter().map(|a| (a.name.clone(), a)).collect(),
        }
    }
    pub fn weapon(&self, name: &str) -> Result<&Weapon, CheckError> {
        self.weapons.get(name).ok_or_else(|| CheckError::UnknownEntry(name.to_string()))
    }
    pub fn armor_layer(&self, name: &str) -> Result<&ArmorLayer, CheckError> {
        self.armor.get(name).ok_or_else(|| CheckError::UnknownEntry(name.to_string()))
    }
    pub fn add_weapon(&mut self, w: Weapon) -> Result<(), CheckError> {
        w.validate()?;
        self.weapons.insert(w.name.clone(), w);
        Ok(())
    }
    pub fn add_armor(&mut self, a: ArmorLayer) -> Result<(), CheckError> {
        a.validate()?;
        self.armor.insert(a.name.clone(), a);
        Ok(())
    }
    /// Load extra rows: `{"weapons": [...], "armor": [...]}`, validated, added (same name replaces).
    pub fn load_json(&mut self, text: &str) -> Result<(), CheckError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Extra {
            #[serde(default)]
            weapons: Vec<Weapon>,
            #[serde(default)]
            armor: Vec<ArmorLayer>,
        }
        let e: Extra = serde_json::from_str(text).map_err(|e| CheckError::Catalog(e.to_string()))?;
        for w in e.weapons {
            self.add_weapon(w)?;
        }
        for a in e.armor {
            self.add_armor(a)?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------------------------------ attack

/// Defence chosen by the defender (the reaction is spent by the caller's turn bookkeeping).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Defense {
    #[default]
    None,
    Dodge,
    Parry,
}

impl Defense {
    pub fn skill(self) -> Option<SkillId> {
        match self {
            Defense::None => None,
            Defense::Dodge => Some(SkillId::DODGE),
            Defense::Parry => Some(SkillId::PARRY),
        }
    }
}

/// Why an attack missed or why a defence could not be tried.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttackReason {
    OutOfReach,
    OutOfRange,
    CannotParryMissile,
    CannotSeeMissile,
    TooFastToReact,
}

/// Options of an attack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AttackOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<BodyPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<Env>,
    /// None = contact for melee (min(.5, reach)), 1 m for missiles (p6 7.13: the world should pass it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<f64>,
    #[serde(default)]
    pub defense: Defense,
    #[serde(default)]
    pub advantage: u32,
    #[serde(default)]
    pub disadvantage: u32,
    /// What the defender wears now; frozen in the record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub armor: Vec<ArmorLayer>,
    /// The defender started moving before the shot (the only way to evade a bullet).
    #[serde(default)]
    pub anticipated: bool,
    /// Disadvantage levels of the defender's dodge or parry roll (s10 5.5.6 flank, s06 3.29 d).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub defense_disadvantage: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Content of an attack record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttackCore {
    id: AttackId,
    key: RollKey,
    attacker: ActorId,
    defender: ActorId,
    weapon: String,
    weapon_print: Hash128,
    armor: Vec<ArmorLayer>,
    aim: Option<BodyPart>,
    hit: bool,
    part: Option<BodyPart>,
    attack: Option<CheckResult>,
    defense: Option<CheckResult>,
    reason: Option<AttackReason>,
    impact_speed_m_s: f64,
    target_mass_kg: f64,
    attacker_mass_kg: f64,
    distance_m: f64,
}

/// A resolved attack. Made only by `Judge::attack` (p6 8.1): serializable for the log, but not
/// deserializable; the engine reloads records only through its `AttackLedger`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AttackRecord {
    core: AttackCore,
    digest: Hash128,
}

impl AttackRecord {
    fn seal(core: AttackCore) -> AttackRecord {
        let digest = core.fingerprint();
        AttackRecord { core, digest }
    }
    /// Content still matches its digest (corruption / replay-audit check, not an anti-forgery MAC).
    pub fn verify(&self) -> bool {
        self.core.fingerprint() == self.digest
    }
    /// The content digest (p6 8.1 `ResultDigest`).
    pub fn digest(&self) -> Hash128 {
        self.digest
    }
    pub fn id(&self) -> AttackId {
        self.core.id
    }
    pub fn key(&self) -> RollKey {
        self.core.key
    }
    pub fn attacker(&self) -> ActorId {
        self.core.attacker
    }
    pub fn defender(&self) -> ActorId {
        self.core.defender
    }
    pub fn weapon(&self) -> &str {
        &self.core.weapon
    }
    pub fn weapon_print(&self) -> Hash128 {
        self.core.weapon_print
    }
    pub fn armor(&self) -> &[ArmorLayer] {
        &self.core.armor
    }
    pub fn aim(&self) -> Option<BodyPart> {
        self.core.aim
    }
    pub fn hit(&self) -> bool {
        self.core.hit
    }
    pub fn part(&self) -> Option<BodyPart> {
        self.core.part
    }
    pub fn attack_check(&self) -> Option<&CheckResult> {
        self.core.attack.as_ref()
    }
    pub fn defense_check(&self) -> Option<&CheckResult> {
        self.core.defense.as_ref()
    }
    pub fn reason(&self) -> Option<AttackReason> {
        self.core.reason
    }
    pub fn impact_speed_m_s(&self) -> f64 {
        self.core.impact_speed_m_s
    }
    pub fn target_mass_kg(&self) -> f64 {
        self.core.target_mass_kg
    }
    pub fn distance_m(&self) -> f64 {
        self.core.distance_m
    }
    /// Degree of the attack check (Impossible if none was rolled).
    pub fn degree(&self) -> Degree {
        self.core.attack.as_ref().map_or(Degree::Impossible, |c| c.degree())
    }
}

/// Order-independent armour list: sorted by fingerprint.
fn armor_list(armor: &[ArmorLayer]) -> Vec<ArmorLayer> {
    let mut v: Vec<(String, ArmorLayer)> = armor.iter().map(|a| (a.fingerprint().hex(), a.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().map(|(_, a)| a).collect()
}

/// Strike speed: nominal for stored energy, else nominal * sqrt(clamp(strength, 0, 1.3)) (work = force x stroke).
pub fn strike_speed(attacker: &Actor, weapon: &Weapon) -> f64 {
    match weapon.powered {
        Power::Stored => weapon.speed_m_s,
        Power::Body => weapon.speed_m_s * math::sqrt(math::clamp(capacities(attacker).strength, 0.0, 1.3)),
    }
}

/// Hit location from a d100 face: walk the parts in order accumulating hit shares.
pub fn pick_part(body: &Body, roll: u8) -> BodyPart {
    let shares = hit_shares(body);
    let mut edge = 0.0;
    for p in BodyPart::ALL {
        edge += shares[p as usize];
        if f64::from(roll) <= edge {
            return p;
        }
    }
    BodyPart::RightLeg
}

fn reaction_s(caps_reaction: f64) -> f64 {
    REF_REACTION_MS / caps_reaction.max(0.01) / 1000.0
}

/// Why this defence cannot even be tried against a missile, or None.
#[allow(clippy::too_many_arguments)]
fn defense_block(
    rules: &Rules,
    defender: &Actor,
    weapon: &Weapon,
    distance: f64,
    defense: Defense,
    anticipated: bool,
    v0: f64,
    v_impact: f64,
) -> Option<AttackReason> {
    if defense == Defense::Parry {
        return Some(AttackReason::CannotParryMissile);
    }
    if anticipated {
        return None;
    }
    let caps = capacities(defender);
    if caps.vision <= 0.0 {
        return Some(AttackReason::CannotSeeMissile);
    }
    let (v_check, flight_s) = if rules.missile_impact_timing {
        let mean = (v0 + v_impact) / 2.0;
        (v_impact, if mean > 0.0 { distance / mean } else { f64::INFINITY })
    } else {
        (weapon.speed_m_s, if weapon.speed_m_s > 0.0 { distance / weapon.speed_m_s } else { f64::INFINITY })
    };
    if v_check > FAST_MISSILE_M_S || flight_s < reaction_s(caps.reaction) {
        return Some(AttackReason::TooFastToReact);
    }
    None
}

impl Judge {
    /// Resolve whether and where a blow lands (p6 3.14 `attack`). Damage is a separate step.
    pub fn attack(
        &self,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        key: &RollKey,
        opts: &AttackOpts,
    ) -> Result<AttackRecord, CheckError> {
        weapon.validate()?;
        for a in &opts.armor {
            a.validate()?;
        }
        let ranged = weapon.is_ranged();
        let distance = match opts.distance_m {
            Some(d) => non_negative(d, "distance_m")?,
            None if ranged => 1.0,
            None => weapon.reach().min(0.5),
        };
        let v0 = strike_speed(attacker, weapon);
        let impact = v0 * math::exp(-weapon.drag_per_m * distance);
        let mut core = AttackCore {
            id: AttackId::derive((*key, attacker.id, defender.id)),
            key: *key,
            attacker: attacker.id,
            defender: defender.id,
            weapon: weapon.name.clone(),
            weapon_print: weapon.print(),
            armor: armor_list(&opts.armor),
            aim: opts.aim,
            hit: false,
            part: None,
            attack: None,
            defense: None,
            reason: None,
            impact_speed_m_s: impact,
            target_mass_kg: defender.body.mass_kg,
            attacker_mass_kg: attacker.body.mass_kg,
            distance_m: distance,
        };
        if !ranged && distance > weapon.reach() {
            core.reason = Some(AttackReason::OutOfReach);
            return Ok(AttackRecord::seal(core));
        }
        if let (true, Some(max)) = (ranged, weapon.max_range()) {
            if distance > max {
                core.reason = Some(AttackReason::OutOfRange);
                return Ok(AttackRecord::seal(core));
            }
        }
        let (mut adv, mut dis) = (opts.advantage, opts.disadvantage);
        if defender.has(Condition::Prone) {
            if ranged {
                dis = dis.saturating_add(1);
            } else {
                adv = adv.saturating_add(1);
            }
        }
        if defender.has(Condition::Blinded) || defender.has(Condition::Grabbed) || !can_act(defender) {
            adv = adv.saturating_add(1);
        }
        let mut modifier = opts.aim.map_or(0.0, |p| AIM_PENALTY[p as usize]);
        if let Some(range) = weapon.range_m {
            if distance > range {
                modifier -= 10.0 * math::log2(distance / range);
            }
        }
        let ctx = CheckCtx {
            tool: Some(Tool::new(weapon.quality, &[weapon.skill])),
            env: opts.env.clone(),
            advantage: adv,
            disadvantage: dis,
            modifier,
            ..CheckCtx::default()
        };
        let a = self.check(attacker, weapon.skill, src, &key.sub("atk"), &ctx)?;
        let mut hit = a.success();
        if let (true, Some(dskill)) = (hit, opts.defense.skill()) {
            if can_act(defender) {
                let blocked = if ranged {
                    defense_block(&self.rules, defender, weapon, distance, opts.defense, opts.anticipated, v0, impact)
                } else {
                    None
                };
                if let Some(b) = blocked {
                    core.reason = Some(b);
                } else {
                    let speed_for_mod = if self.rules.missile_impact_timing { impact } else { weapon.speed_m_s };
                    let dmod = match (ranged, speed_for_mod > FAST_MISSILE_M_S) {
                        (false, _) => 0.0,
                        (true, true) => -60.0,
                        (true, false) => -25.0,
                    };
                    let dctx = CheckCtx { env: opts.env.clone(), modifier: dmod, disadvantage: opts.defense_disadvantage, ..CheckCtx::default() };
                    let d = self.check(defender, dskill, src, &key.sub("def"), &dctx)?;
                    hit = opposed(&a, &d, true).active_won;
                    core.defense = Some(d);
                }
            }
        }
        core.attack = Some(a);
        core.hit = hit;
        if hit {
            core.part = Some(match opts.aim {
                Some(p) => p,
                None => pick_part(&defender.body, src.d100(&key.sub(("loc", attacker.id, defender.id)))),
            });
        }
        Ok(AttackRecord::seal(core))
    }
}

// ------------------------------------------------------------------------------------------ damage

/// Contact-area density of a blunt blow: clamp((40/contact)^.25, .8, 1.5) for a true blunt weapon, else 1
/// (armour spreads a stopped missile; only a blunt face concentrates force).
fn blunt_density(weapon: &Weapon) -> f64 {
    if weapon.kind == DamageKind::Blunt {
        math::clamp(math::powf(40.0 / weapon.contact_cm2.max(0.01), 0.25), 0.8, 1.5)
    } else {
        1.0
    }
}

/// Edge density of a cut or thrust: clamp((4/contact)^.25, .7, 1.6).
fn edge_density(weapon: &Weapon) -> f64 {
    math::clamp(math::powf(4.0 / weapon.contact_cm2.max(0.01), 0.25), 0.7, 1.6)
}

/// Body-size factor: clamp((mass/70)^(2/3), .1, 1.2).
pub fn size_factor(mass_kg: f64) -> f64 {
    math::clamp(math::powf(mass_kg / REF_MASS_KG, 2.0 / 3.0), 0.1, 1.2)
}

/// \[NEW\] Injury ratio of a net energy on a part for any source (falls, crushes, hazards): blunt against
/// BLUNT_TOLERANCE_J, cut/pierce against TOLERANCE_J * KIND_FACTOR, scaled by `density` and body size.
pub fn injury_ratio(net_j: f64, part: BodyPart, kind: DamageKind, density: f64, target_mass_kg: f64) -> f64 {
    let size = size_factor(target_mass_kg);
    match kind {
        DamageKind::Blunt => net_j * density / (BLUNT_TOLERANCE_J[part as usize] * size),
        k => net_j * density / (TOLERANCE_J[part as usize] * KIND_FACTOR[k.index()] * size),
    }
}

/// Energy reaching the body as a bruise when nothing penetrates.
fn blunt_net(energy: f64, kind: DamageKind, layers: &[&ArmorLayer]) -> f64 {
    if kind != DamageKind::Blunt || layers.iter().any(|a| a.rigid) {
        return energy * BLUNT_TRANSFER;
    }
    let soft: f64 = layers.iter().map(|a| a.absorb_j[DamageKind::Blunt.index()]).sum();
    (energy - soft).max(energy * BLUNT_TRANSFER)
}

/// Outcome of the damage formula for given dice faces.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageCalc {
    pub energy_j: f64,
    pub net_j: f64,
    pub absorbed_j: f64,
    pub kind: DamageKind,
    pub severity: u8,
    pub striker_severity: u8,
}

/// Inputs of the damage formula besides the dice.
#[derive(Clone, Debug, PartialEq)]
pub struct DamageInput<'a> {
    pub weapon: &'a Weapon,
    pub part: BodyPart,
    pub impact_speed_m_s: f64,
    pub target_mass_kg: f64,
    pub attacker_mass_kg: f64,
    pub degree: Degree,
    pub armor: &'a [ArmorLayer],
}

/// The damage formula of p6 3.14 `resolve_damage` for given faces of the spread, vessel and vital dice.
pub fn damage_calc(rules: &Rules, inp: &DamageInput<'_>, spread_roll: u8, vessel_roll: u8, vital_roll: u8) -> DamageCalc {
    let w = inp.weapon;
    let part = inp.part;
    let pi = part as usize;
    let spread = 0.85 + 0.3 * f64::from(spread_roll.clamp(1, 100) - 1) / 99.0;
    let energy = kinetic_energy_j(w.mass_kg, inp.impact_speed_m_s) * spread * degree_bonus(inp.degree);
    let layers: Vec<&ArmorLayer> = inp.armor.iter().filter(|a| a.covers(part)).collect();
    let absorbed: f64 = layers.iter().map(|a| a.absorb_j[w.kind.index()]).sum();
    let bnet = blunt_net(energy, w.kind, &layers);
    let br = injury_ratio(bnet, part, DamageKind::Blunt, blunt_density(w), inp.target_mass_kg);
    let mut sev = grade(br);
    if rules.blunt_cap && sev > BLUNT_MAX_SEVERITY[pi].min(4) {
        let vital = sev >= 5
            && BLUNT_MAX_SEVERITY[pi] >= 5
            && f64::from(vital_roll) <= 100.0 * VESSEL_CHANCE[pi] * (br / 4.0).min(1.0);
        sev = if vital { 5 } else { 4 };
    }
    let (mut net, mut kind) = (bnet, DamageKind::Blunt);
    if w.kind != DamageKind::Blunt && energy > absorbed {
        let pen_net = energy - absorbed;
        let r = injury_ratio(pen_net, part, w.kind, edge_density(w), inp.target_mass_kg);
        let mut pen = grade(r).min(4);
        if r >= 1.0 && f64::from(vessel_roll) <= 100.0 * VESSEL_CHANCE[pi] * (r / 4.0).min(1.0) {
            pen = 5;
        }
        if pen >= sev {
            net = pen_net;
            kind = w.kind;
            sev = pen;
        }
    }
    let mut striker = 0;
    if w.bare_hand && layers.iter().any(|a| a.rigid) {
        let e = energy * (1.0 - BLUNT_TRANSFER);
        striker = grade(injury_ratio(e, STRIKER_PART, DamageKind::Blunt, blunt_density(w), inp.attacker_mass_kg));
        if rules.blunt_cap {
            striker = striker.min(BLUNT_MAX_SEVERITY[STRIKER_PART as usize].min(4));
        }
    }
    DamageCalc { energy_j: energy, net_j: net, absorbed_j: energy.min(absorbed), kind, severity: sev, striker_severity: striker }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DamageCore {
    attack: AttackId,
    attacker: ActorId,
    defender: ActorId,
    wound: Option<Wound>,
    energy_j: f64,
    net_j: f64,
    absorbed_j: f64,
    striker_wound: Option<Wound>,
}

/// A resolved damage. Made only by `Judge::resolve_damage`; serializable for the log, not deserializable.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DamageRecord {
    core: DamageCore,
    digest: Hash128,
}

impl DamageRecord {
    /// Content still matches its digest (corruption check).
    pub fn verify(&self) -> bool {
        self.core.fingerprint() == self.digest
    }
    pub fn digest(&self) -> Hash128 {
        self.digest
    }
    pub fn attack(&self) -> AttackId {
        self.core.attack
    }
    pub fn attacker(&self) -> ActorId {
        self.core.attacker
    }
    pub fn defender(&self) -> ActorId {
        self.core.defender
    }
    pub fn wound(&self) -> Option<&Wound> {
        self.core.wound.as_ref()
    }
    pub fn striker_wound(&self) -> Option<&Wound> {
        self.core.striker_wound.as_ref()
    }
    pub fn energy_j(&self) -> f64 {
        self.core.energy_j
    }
    pub fn net_j(&self) -> f64 {
        self.core.net_j
    }
    pub fn absorbed_j(&self) -> f64 {
        self.core.absorbed_j
    }
}

/// Wire form of a record inside an `AttackLedger` (private: only the ledger loader reads it).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttackWire {
    core: AttackCore,
    digest: Hash128,
}

/// The engine-owned store of resolved attacks (p6 8.1): `Judge::attack_logged` writes it, damage is
/// resolved by `AttackId` from it. It (de)serializes as part of the engine's own state; loading checks
/// every digest and every id (a damaged store is refused). Never load a ledger handed over by a
/// controller: whoever can write the store is the engine.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct AttackLedger {
    records: BTreeMap<AttackId, AttackRecord>,
}

impl AttackLedger {
    pub fn new() -> AttackLedger {
        AttackLedger::default()
    }
    /// Keep a record. A repeat of the same record is a no-op (false); a different record under the same
    /// id is refused.
    pub fn insert(&mut self, rec: AttackRecord) -> Result<bool, CheckError> {
        match self.records.get(&rec.core.id) {
            Some(old) if *old == rec => Ok(false),
            Some(_) => Err(CheckError::Mismatch("attack id")),
            None => {
                self.records.insert(rec.core.id, rec);
                Ok(true)
            }
        }
    }
    pub fn get(&self, id: AttackId) -> Option<&AttackRecord> {
        self.records.get(&id)
    }
    pub fn contains(&self, id: AttackId) -> bool {
        self.records.contains_key(&id)
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    /// Records in id order.
    pub fn iter(&self) -> impl Iterator<Item = &AttackRecord> {
        self.records.values()
    }
    /// Drop a record (e.g. once its damage is resolved and logged).
    pub fn remove(&mut self, id: AttackId) -> Option<AttackRecord> {
        self.records.remove(&id)
    }
}

impl Serialize for AttackLedger {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.records.values())
    }
}

impl<'de> Deserialize<'de> for AttackLedger {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let wires: Vec<AttackWire> = Vec::deserialize(d)?;
        let mut out = AttackLedger::new();
        for w in wires {
            let rec = AttackRecord { core: w.core, digest: w.digest };
            if !rec.verify() {
                return Err(D::Error::custom("attack ledger: record digest does not match its content"));
            }
            if rec.core.id != AttackId::derive((rec.core.key, rec.core.attacker, rec.core.defender)) {
                return Err(D::Error::custom("attack ledger: record id does not match its exchange"));
            }
            if out.records.insert(rec.core.id, rec).is_some() {
                return Err(D::Error::custom("attack ledger: duplicate attack id"));
            }
        }
        Ok(out)
    }
}

fn exchange_key(rec: &AttackRecord) -> RollKey {
    RollKey::new(("damage", rec.core.attacker, rec.core.defender)).sub(rec.core.key)
}

impl Judge {
    /// `attack` that also keeps the record in the engine's ledger; returns its id (p6 8.1).
    #[allow(clippy::too_many_arguments)]
    pub fn attack_logged(
        &self,
        ledger: &mut AttackLedger,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        key: &RollKey,
        opts: &AttackOpts,
    ) -> Result<AttackId, CheckError> {
        let rec = self.attack(attacker, defender, weapon, src, key, opts)?;
        let id = rec.id();
        ledger.insert(rec)?;
        Ok(id)
    }

    /// Damage of the attack `id` kept in the engine's ledger (p6 8.1: damage takes an `AttackId`).
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_damage_by_id(
        &self,
        ledger: &AttackLedger,
        id: AttackId,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        armor: Option<&[ArmorLayer]>,
    ) -> Result<DamageRecord, CheckError> {
        let rec = ledger.get(id).ok_or(CheckError::Mismatch("attack id"))?;
        self.resolve_damage(rec, attacker, defender, weapon, src, armor)
    }

    /// Damage of a hit (p6 3.14). The record can only come from `attack` (no `Deserialize`), so it is
    /// genuine; it must still be intact and of this exact attacker, defender, weapon (fingerprint) and,
    /// if given, armour. The dice are keyed by the exchange.
    pub fn resolve_damage(
        &self,
        rec: &AttackRecord,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        armor: Option<&[ArmorLayer]>,
    ) -> Result<DamageRecord, CheckError> {
        if !rec.verify() {
            return Err(CheckError::Tampered);
        }
        if rec.core.attacker != attacker.id {
            return Err(CheckError::Mismatch("attacker"));
        }
        if rec.core.defender != defender.id {
            return Err(CheckError::Mismatch("defender"));
        }
        if rec.core.weapon != weapon.name || rec.core.weapon_print != weapon.print() {
            return Err(CheckError::Mismatch("weapon"));
        }
        if let Some(a) = armor {
            if armor_list(a) != rec.core.armor {
                return Err(CheckError::Mismatch("armor"));
            }
        }
        let mut core = DamageCore {
            attack: rec.core.id,
            attacker: rec.core.attacker,
            defender: rec.core.defender,
            wound: None,
            energy_j: 0.0,
            net_j: 0.0,
            absorbed_j: 0.0,
            striker_wound: None,
        };
        if let (true, Some(part)) = (rec.core.hit, rec.core.part) {
            let k = exchange_key(rec);
            let inp = DamageInput {
                weapon,
                part,
                impact_speed_m_s: rec.core.impact_speed_m_s,
                target_mass_kg: rec.core.target_mass_kg,
                attacker_mass_kg: rec.core.attacker_mass_kg,
                degree: rec.degree(),
                armor: &rec.core.armor,
            };
            let c = damage_calc(&self.rules, &inp, src.d100(&k.sub("dmg")), src.d100(&k.sub("vessel")), src.d100(&k.sub("vital")));
            core.energy_j = c.energy_j;
            core.net_j = c.net_j;
            core.absorbed_j = c.absorbed_j;
            if c.severity > 0 {
                core.wound = Some(Wound {
                    id: WoundId::of_attack(rec.core.id),
                    part,
                    kind: c.kind,
                    severity: c.severity,
                    bleed_ml_min: wound_bleed_ml_min(c.severity, c.kind, part),
                    age_s: 0.0,
                });
            }
            if c.striker_severity > 0 {
                core.striker_wound = Some(Wound {
                    id: WoundId::striker_of_attack(rec.core.id),
                    part: STRIKER_PART,
                    kind: DamageKind::Blunt,
                    severity: c.striker_severity,
                    bleed_ml_min: wound_bleed_ml_min(c.striker_severity, DamageKind::Blunt, STRIKER_PART),
                    age_s: 0.0,
                });
            }
        }
        let digest = core.fingerprint();
        Ok(DamageRecord { core, digest })
    }

    /// \[NEW\] p6 8.9: expected outcome of a hit on a part, exact over the three independent dice
    /// (spread x vessel x vital, 100^3 faces) without enumerating them all. In `damage_calc` each of the
    /// vessel and vital dice enters only through a pass test `face <= threshold` whose threshold does not
    /// depend on the other die, so at each spread face the result takes at most four values (pass/fail
    /// of each), weighted by the product of the two pass shares.
    pub fn expected_damage(&self, inp: &DamageInput<'_>) -> ExpectedDamage {
        let mut out = ExpectedDamage { mean_energy_j: 0.0, mean_net_j: 0.0, severity_p: [0.0; 6] };
        for s in 1..=100u8 {
            for (c, p) in self.spread_outcomes(inp, s) {
                out.mean_energy_j += p * c.energy_j / 100.0;
                out.mean_net_j += p * c.net_j / 100.0;
                out.severity_p[usize::from(c.severity.min(5))] += p / 100.0;
            }
        }
        out
    }

    /// The (at most four) outcomes at one spread face with their probabilities over the vessel and vital
    /// faces. Face 1 is the "pass" representative and face 100 the "fail" one; the pass count of a die is
    /// read where its outcome matters (where it does not matter anywhere, its weights cannot change the
    /// result).
    fn spread_outcomes(&self, inp: &DamageInput<'_>, s: u8) -> [(DamageCalc, f64); 4] {
        let calc = |e: u8, v: u8| damage_calc(&self.rules, inp, s, e, v);
        let count = |f: &dyn Fn(u8) -> DamageCalc| -> Option<usize> {
            let (pass, fail) = (f(1), f(100));
            (pass != fail).then(|| (1..=100u8).filter(|&x| f(x) == pass).count())
        };
        let ke = count(&|x| calc(x, 1)).or_else(|| count(&|x| calc(x, 100))).unwrap_or(0);
        let kv = count(&|x| calc(1, x)).or_else(|| count(&|x| calc(100, x))).unwrap_or(0);
        let (pe, pv) = (ke as f64 / 100.0, kv as f64 / 100.0);
        [
            (calc(1, 1), pe * pv),
            (calc(1, 100), pe * (1.0 - pv)),
            (calc(100, 1), (1.0 - pe) * pv),
            (calc(100, 100), (1.0 - pe) * (1.0 - pv)),
        ]
    }
}

/// \[NEW\] Expected damage of a hit.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedDamage {
    pub mean_energy_j: f64,
    pub mean_net_j: f64,
    /// Probability of each severity 0..=5.
    pub severity_p: [f64; 6],
}

/// Apply a damage to its defender (idempotent by wound id). Severity >= 3 on a leg or the head knocks prone.
pub fn apply_damage(defender: &Actor, dmg: &DamageRecord) -> Result<Actor, CheckError> {
    if !dmg.verify() {
        return Err(CheckError::Tampered);
    }
    if dmg.core.defender != defender.id {
        return Err(CheckError::Mismatch("defender"));
    }
    let Some(w) = &dmg.core.wound else { return Ok(defender.clone()) };
    if defender.wounds.iter().any(|x| x.id == w.id) {
        return Ok(defender.clone());
    }
    let mut out = defender.clone();
    out.wounds.push(w.clone());
    if w.severity >= 3 && matches!(w.part, BodyPart::LeftLeg | BodyPart::RightLeg | BodyPart::Head) {
        out = add_condition(&out, Condition::Prone, None, 1)?;
    }
    Ok(out)
}

/// Apply the striker's hand wound to the attacker (idempotent).
pub fn apply_striker_wound(attacker: &Actor, dmg: &DamageRecord) -> Result<Actor, CheckError> {
    if !dmg.verify() {
        return Err(CheckError::Tampered);
    }
    if dmg.core.attacker != attacker.id {
        return Err(CheckError::Mismatch("attacker"));
    }
    let mut out = attacker.clone();
    if let Some(w) = &dmg.core.striker_wound {
        if !out.wounds.iter().any(|x| x.id == w.id) {
            out.wounds.push(w.clone());
        }
    }
    Ok(out)
}

/// Blood lost by one wound over `dt` seconds from its current age, ml (closed form with clotting).
pub fn wound_loss_ml(w: &Wound, dt_s: f64) -> f64 {
    let rate = w.bleed_ml_min / 60.0;
    if !(rate > 0.0) {
        return 0.0;
    }
    match CLOT_TAU_S[usize::from(w.severity.min(5))] {
        None => rate * dt_s,
        Some(tau) => rate * tau * (math::exp(-w.age_s / tau) - math::exp(-(w.age_s + dt_s) / tau)),
    }
}

/// Bleeding over `dt_s` seconds (closed form, so two steps equal one step of their sum); wounds age.
/// A limb wound under a tourniquet (`Actor::wound_care`, we-body request 4) loses no blood.
pub fn advance_bleeding(actor: &Actor, dt_s: f64) -> Result<Actor, CheckError> {
    let dt = non_negative(dt_s, "seconds")?;
    let mut out = actor.clone();
    let mut lost = 0.0;
    for w in &mut out.wounds {
        let stopped = is_limb(w.part) && actor.wound_care.get(&w.id).is_some_and(|c| c.tourniquet);
        if !stopped {
            lost += wound_loss_ml(w, dt);
        }
        w.age_s += dt;
    }
    out.blood_lost_l = blood_volume_l(&out.body).min(out.blood_lost_l + lost / 1000.0);
    Ok(out)
}

/// Movement speed, m/s: 0 if grabbed or down; caps.speed * 7.5; x .15 prone.
pub fn effective_speed(actor: &Actor) -> f64 {
    if actor.has(Condition::Grabbed) || !can_act(actor) {
        return 0.0;
    }
    let v = capacities(actor).speed * REF_SPRINT_M_S;
    if actor.has(Condition::Prone) {
        v * PRONE_SPEED_SHARE
    } else {
        v
    }
}

/// One initiative row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitiativeRow {
    pub id: ActorId,
    pub time_ms: f64,
    pub die: u8,
    pub can_act: bool,
}

/// Initiative (p6 3.14): `time_ms = 240/max(caps.reaction, .01) + (d - 50.5) * 4`, d keyed
/// `key.sub(("init", id))`; sorted by (cannot act, time, id) — independent of input order; lower first.
pub fn roll_initiative(actors: &[&Actor], src: &DiceSource, key: &RollKey) -> Vec<InitiativeRow> {
    let mut rows: Vec<InitiativeRow> = actors
        .iter()
        .map(|a| {
            let d = src.d100(&key.sub(("init", a.id)));
            let time_ms = REF_REACTION_MS / capacities(a).reaction.max(0.01) + (f64::from(d) - 50.5) * INITIATIVE_MS_PER_POINT;
            InitiativeRow { id: a.id, time_ms, die: d, can_act: can_act(a) }
        })
        .collect();
    rows.sort_by(|a, b| (!a.can_act).cmp(&!b.can_act).then(a.time_ms.total_cmp(&b.time_ms)).then(a.id.cmp(&b.id)));
    rows
}

/// What an actor may still do this round.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub actor: ActorId,
    pub action: u8,
    pub reaction: u8,
    pub move_m: f64,
}

/// Parts of a turn budget.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Budget {
    Action,
    Reaction,
    Move,
}

/// A new turn: nothing if down or collapsed; else one action, one reaction and
/// `round3(effective_speed * round_s)` metres (adult 30: 21.9 m).
pub fn start_turn(actor: &Actor, round_s: f64) -> Result<Turn, CheckError> {
    let r = non_negative(round_s, "round_s")?;
    if !can_act(actor) || actor.exhausted_level() >= EXHAUSTED_MAX {
        return Ok(Turn { actor: actor.id, action: 0, reaction: 0, move_m: 0.0 });
    }
    Ok(Turn { actor: actor.id, action: 1, reaction: 1, move_m: math::round_to(effective_speed(actor) * r, 3) })
}

/// Spend from a turn; error when the budget is short. Actions and reactions spend whole units.
pub fn spend(turn: &Turn, what: Budget, amount: f64) -> Result<Turn, CheckError> {
    let amount = non_negative(amount, "amount")?;
    let mut out = turn.clone();
    match what {
        Budget::Move => {
            if turn.move_m < amount {
                return Err(CheckError::NotEnough(what));
            }
            out.move_m = math::round_to(turn.move_m - amount, 3);
        }
        Budget::Action | Budget::Reaction => {
            if amount.fract() != 0.0 {
                return Err(InvalidInput::new("amount", InvalidReason::Other("whole units")).into());
            }
            let have = if what == Budget::Action { &mut out.action } else { &mut out.reaction };
            if f64::from(*have) < amount {
                return Err(CheckError::NotEnough(what));
            }
            *have -= amount as u8;
        }
    }
    Ok(out)
}

fn has_working_leg(actor: &Actor) -> bool {
    let f = part_factors_of(actor);
    f[BodyPart::LeftLeg as usize].max(f[BodyPart::RightLeg as usize]) > 0.0
}

/// Stand up: costs half the round's upright movement; movement already spent stays spent. The dead,
/// held, collapsed and those with no working leg stay down (adult 30 at the start of a turn: 10.95 m left).
pub fn stand_up(actor: &Actor, turn: &Turn, round_s: f64) -> Result<(Actor, Turn), CheckError> {
    let r = non_negative(round_s, "round_s")?;
    if !actor.has(Condition::Prone)
        || !can_act(actor)
        || actor.has(Condition::Grabbed)
        || actor.exhausted_level() >= EXHAUSTED_MAX
        || !has_working_leg(actor)
    {
        return Ok((actor.clone(), turn.clone()));
    }
    let upright = remove_condition(actor, Condition::Prone);
    let full = effective_speed(&upright) * r;
    let prone_full = effective_speed(actor) * r;
    let left = if prone_full > 0.0 { math::clamp(turn.move_m / prone_full, 0.0, 1.0) } else { 0.0 };
    let mut t = turn.clone();
    t.move_m = math::round_to((left * full - full / 2.0).max(0.0), 3);
    Ok((upright, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{tests::*, vital_status, VitalStatus};
    use crate::dice::DiceScope;
    use we_core::id::WorldSeed;

    fn src(n: u64) -> DiceSource {
        DiceSource::new(WorldSeed(n), DiceScope::Fight)
    }
    fn cat() -> Catalog {
        Catalog::standard()
    }
    fn fighter(n: u64, skill: SkillId, level: u8) -> Actor {
        adult(n).with_skill(skill, level).unwrap()
    }
    /// Attack until a hit (aimed), return the record.
    fn hit_on(j: &Judge, att: &Actor, def: &Actor, w: &Weapon, aim: BodyPart, armor: &[ArmorLayer], seed: u64) -> AttackRecord {
        for i in 0..1000u64 {
            let opts = AttackOpts { aim: Some(aim), armor: armor.to_vec(), distance_m: Some(if w.is_ranged() { 5.0 } else { 0.5 }), ..AttackOpts::default() };
            let r = j.attack(att, def, w, &src(seed), &RollKey::new(("h", i)), &opts).unwrap();
            if r.hit() {
                return r;
            }
        }
        panic!("no hit");
    }

    #[test]
    fn energies() {
        let c = cat();
        let p = c.weapon("pistol_9mm").unwrap();
        assert!((kinetic_energy_j(p.mass_kg, p.speed_m_s) - 518.4).abs() < 1e-9);
        let a = c.weapon("longbow_arrow").unwrap();
        assert!((kinetic_energy_j(a.mass_kg, a.speed_m_s) - 90.75).abs() < 1e-9);
        assert!((c.weapon("shield_bash").unwrap().speed_m_s - 8.0 * (2.5f64 / 7.5).sqrt()).abs() < 0.005);
    }

    #[test]
    fn bandage_bleed_factor_has_the_severity_five_floor() {
        assert_eq!(bandage_bleed_factor(4, Degree::Critical), 0.1);
        assert_eq!(bandage_bleed_factor(5, Degree::Critical), 0.5);
        assert_eq!(bandage_bleed_factor(5, Degree::Failure), 0.7);
        for severity in [4, 5] {
            assert_eq!(bandage_bleed_factor(severity, Degree::Impossible), 1.0);
        }
    }

    #[test]
    fn hit_and_damage_are_separate_and_frozen() {
        // p6 6.29
        let j = Judge::standard();
        let c = cat();
        let sword = c.weapon("sword").unwrap();
        let att = fighter(1, SkillId::MELEE, 100);
        let def = adult(2);
        let rec = hit_on(&j, &att, &def, sword, BodyPart::Chest, &[], 1);
        assert_eq!(rec.part(), Some(BodyPart::Chest));
        let d1 = j.resolve_damage(&rec, &att, &def, sword, &src(1), Some(&[])).unwrap();
        if let Some(w) = d1.wound() {
            assert_eq!(w.part, BodyPart::Chest);
        }
        // stronger attacker body or a tiny defender body afterwards changes nothing
        let strong = Actor { body: crate::body_ref::make_body(25.0, 1.0, &[], &Default::default()).unwrap(), ..att.clone() };
        let tiny = Actor { body: crate::body_ref::Body::reference(2.0).unwrap(), ..def.clone() };
        let d2 = j.resolve_damage(&rec, &strong, &tiny, sword, &src(1), None).unwrap();
        assert_eq!(d1, d2);
        // A record cannot be deserialized at all (compile_fail doc test in the module docs); a damaged
        // engine store is refused on load (corruption check, not a MAC).
        let mut ledger = AttackLedger::new();
        assert!(ledger.insert(rec.clone()).unwrap());
        assert!(!ledger.insert(rec.clone()).unwrap());
        let mut v = serde_json::to_value(&ledger).unwrap();
        v[0]["core"]["impact_speed_m_s"] = serde_json::json!(500.0);
        assert!(serde_json::from_value::<AttackLedger>(v).is_err());
        // weapon swap, even same name with other stats
        let mut fake = sword.clone();
        fake.mass_kg = 5.0;
        assert_eq!(j.resolve_damage(&rec, &att, &def, &fake, &src(1), None), Err(CheckError::Mismatch("weapon")));
        assert_eq!(j.resolve_damage(&rec, &att, &def, c.weapon("axe").unwrap(), &src(1), None), Err(CheckError::Mismatch("weapon")));
        // armour mismatch, other exchange
        let mail = c.armor_layer("mail").unwrap().clone();
        assert_eq!(j.resolve_damage(&rec, &att, &def, sword, &src(1), Some(&[mail])), Err(CheckError::Mismatch("armor")));
        assert_eq!(j.resolve_damage(&rec, &def, &att, sword, &src(1), None), Err(CheckError::Mismatch("attacker")));
        // round trip of the engine's ledger keeps the record; damage by id equals damage by record
        let back: AttackLedger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(back, ledger);
        assert_eq!(j.resolve_damage_by_id(&back, rec.id(), &att, &def, sword, &src(1), None).unwrap(), d1);
        assert_eq!(
            j.resolve_damage_by_id(&AttackLedger::new(), rec.id(), &att, &def, sword, &src(1), None),
            Err(CheckError::Mismatch("attack id"))
        );
    }

    #[test]
    fn ledger_refuses_forged_miss_turned_hit() {
        // The reviewer's probe: a genuine OutOfReach miss edited into a neck hit at 60 m/s with its digest
        // recomputed. Records have no Deserialize; the ledger loader refuses an edited core.
        let j = Judge::standard();
        let c = cat();
        let sword = c.weapon("sword").unwrap();
        let (att, def) = (fighter(1, SkillId::MELEE, 50), adult(2));
        let mut ledger = AttackLedger::new();
        let opts = AttackOpts { distance_m: Some(5.0), ..AttackOpts::default() };
        let id = j.attack_logged(&mut ledger, &att, &def, sword, &src(1), &RollKey::new("far"), &opts).unwrap();
        assert_eq!(ledger.get(id).unwrap().reason(), Some(AttackReason::OutOfReach));
        let mut v = serde_json::to_value(&ledger).unwrap();
        v[0]["core"]["hit"] = serde_json::json!(true);
        v[0]["core"]["part"] = serde_json::json!("neck");
        v[0]["core"]["impact_speed_m_s"] = serde_json::json!(60.0);
        assert!(serde_json::from_value::<AttackLedger>(v.clone()).is_err());
        // a duplicate id is refused too
        let dup = serde_json::json!([v[0].clone(), v[0].clone()]);
        assert!(serde_json::from_value::<AttackLedger>(dup).is_err());
        // the genuine miss resolves to no wound
        let d = j.resolve_damage_by_id(&ledger, id, &att, &def, sword, &src(1), None).unwrap();
        assert!(d.wound().is_none());
    }

    /// Exhaustive reference of `expected_damage`: every spread x vessel x vital face.
    fn brute_expected(j: &Judge, inp: &DamageInput<'_>) -> [f64; 6] {
        let mut p = [0.0; 6];
        for s in 1..=100u8 {
            for e in 1..=100u8 {
                for v in 1..=100u8 {
                    p[usize::from(damage_calc(&j.rules, inp, s, e, v).severity)] += 1e-6;
                }
            }
        }
        p
    }

    #[test]
    fn expected_damage_matches_exhaustive_enumeration() {
        let j = Judge::standard();
        let c = cat();
        // The reviewer's loaded pierce weapon (~3 kJ) to the head: both dice matter.
        let mut slug = c.weapon("pistol_9mm").unwrap().clone();
        slug.kind = DamageKind::Pierce;
        slug.mass_kg = 0.03;
        slug.speed_m_s = 450.0;
        let sword = c.weapon("sword").unwrap();
        let mace = c.weapon("mace").unwrap();
        for (w, part, speed) in [(&slug, BodyPart::Head, 450.0), (sword, BodyPart::Neck, sword.speed_m_s), (mace, BodyPart::Head, mace.speed_m_s * 2.0)] {
            let inp = DamageInput {
                weapon: w,
                part,
                impact_speed_m_s: speed,
                target_mass_kg: 66.7,
                attacker_mass_kg: 66.7,
                degree: Degree::Success,
                armor: &[],
            };
            let fast = j.expected_damage(&inp);
            let slow = brute_expected(&j, &inp);
            let sum: f64 = fast.severity_p.iter().sum();
            assert!((sum - 1.0).abs() < 1e-9);
            for k in 0..6 {
                assert!((fast.severity_p[k] - slow[k]).abs() < 1e-9, "{} {part:?} sev {k}: {} vs {}", w.name, fast.severity_p[k], slow[k]);
            }
        }
    }

    #[test]
    fn armour_cases() {
        // p6 6.30-6.32
        let j = Judge::standard();
        let c = cat();
        let plate = c.armor_layer("plate_2mm").unwrap().clone();
        let mail = c.armor_layer("mail").unwrap().clone();
        let gambeson = c.armor_layer("gambeson").unwrap().clone();
        let def = adult(2);
        let calc = |w: &Weapon, part, armor: &[ArmorLayer], speed: f64, s: u8| {
            damage_calc(&j.rules, &DamageInput { weapon: w, part, impact_speed_m_s: speed, target_mass_kg: def.body.mass_kg, attacker_mass_kg: 66.6667, degree: Degree::Success, armor }, s, 50, 50)
        };
        let arrow = c.weapon("longbow_arrow").unwrap();
        let pistol = c.weapon("pistol_9mm").unwrap();
        for s in [1u8, 50, 100] {
            let a = calc(arrow, BodyPart::Chest, std::slice::from_ref(&plate), 55.0, s);
            assert!(a.severity == 0 || a.kind == DamageKind::Blunt);
            let p = calc(pistol, BodyPart::Chest, std::slice::from_ref(&plate), 359.0, s);
            assert_eq!(p.kind, DamageKind::Pierce);
            // plate on the chest does not protect a leg
            let leg_with = calc(pistol, BodyPart::LeftLeg, std::slice::from_ref(&plate), 359.0, s);
            let leg_without = calc(pistol, BodyPart::LeftLeg, &[], 359.0, s);
            assert_eq!(leg_with.net_j, leg_without.net_j);
        }
        let fist = c.weapon("fist").unwrap();
        let sword = c.weapon("sword").unwrap();
        let f = calc(fist, BodyPart::Chest, std::slice::from_ref(&mail), 8.0, 50);
        let s = calc(sword, BodyPart::Chest, std::slice::from_ref(&mail), 12.0, 50);
        assert!((f.net_j - f.energy_j * 0.25).abs() < 1e-9);
        assert!((s.net_j - s.energy_j * 0.25).abs() < 1e-9);
        assert!(f.net_j < s.net_j);
        let g = calc(fist, BodyPart::Chest, std::slice::from_ref(&gambeson), 8.0, 50);
        assert!((g.net_j - (g.energy_j - 25.0).max(0.25 * g.energy_j)).abs() < 1e-9);
    }

    #[test]
    fn striker_wound() {
        // p6 6.33
        let j = Judge::standard();
        let c = cat();
        let mail = c.armor_layer("mail").unwrap().clone();
        let att = fighter(1, SkillId::MELEE, 100);
        let def = adult(2);
        let fist = c.weapon("fist").unwrap();
        let rec = hit_on(&j, &att, &def, fist, BodyPart::Chest, std::slice::from_ref(&mail), 2);
        let d = j.resolve_damage(&rec, &att, &def, fist, &src(2), None).unwrap();
        let sw = d.striker_wound().expect("hand bruise");
        assert_eq!((sw.part, sw.kind), (BodyPart::RightArm, DamageKind::Blunt));
        let e = d.energy_j() * 0.75;
        assert_eq!(sw.severity, grade(injury_ratio(e, BodyPart::RightArm, DamageKind::Blunt, 1.0, att.body.mass_kg)));
        let a1 = apply_striker_wound(&att, &d).unwrap();
        assert_eq!(apply_striker_wound(&a1, &d).unwrap(), a1);
        assert!(apply_striker_wound(&def, &d).is_err());
        // none bare-handed against no armour, none with a mace, none on a miss
        let bare = hit_on(&j, &att, &def, fist, BodyPart::Chest, &[], 3);
        assert!(j.resolve_damage(&bare, &att, &def, fist, &src(3), None).unwrap().striker_wound().is_none());
        let mace = c.weapon("mace").unwrap();
        let m = hit_on(&j, &att, &def, mace, BodyPart::Chest, std::slice::from_ref(&mail), 4);
        assert!(j.resolve_damage(&m, &att, &def, mace, &src(4), None).unwrap().striker_wound().is_none());
        let miss = j.attack(&att, &def, fist, &src(5), &RollKey::new("far"), &AttackOpts { distance_m: Some(3.0), armor: vec![mail], ..AttackOpts::default() }).unwrap();
        assert_eq!(miss.reason(), Some(AttackReason::OutOfReach));
        let dm = j.resolve_damage(&miss, &att, &def, fist, &src(5), None).unwrap();
        assert!(dm.striker_wound().is_none() && dm.wound().is_none());
    }

    #[test]
    fn bleeding_rules() {
        // p6 6.34 (rule parts) and 6.20
        assert_eq!(wound_bleed_ml_min(2, DamageKind::Blunt, BodyPart::Chest), 0.0);
        assert_eq!(wound_bleed_ml_min(4, DamageKind::Blunt, BodyPart::Chest), 60.0 * 0.15);
        assert_eq!(wound_bleed_ml_min(3, DamageKind::Blunt, BodyPart::Head), 15.0 * 0.15);
        assert_eq!(wound_bleed_ml_min(2, DamageKind::Cut, BodyPart::Chest), 3.0);
        assert_eq!(wound_bleed_ml_min(3, DamageKind::Pierce, BodyPart::Neck), 21.0);
        let mut a = adult(1);
        a.wounds.push(Wound { id: <WoundId as crate::ids::WoundIds>::derived(1u64), part: BodyPart::Chest, kind: DamageKind::Cut, severity: 3, bleed_ml_min: 40.0, age_s: 0.0 });
        let one = advance_bleeding(&a, 600.0).unwrap();
        let expect = 40.0 / 60.0 * 900.0 * (1.0 - math::exp(-600.0 / 900.0)) / 1000.0;
        assert!((one.blood_lost_l - expect).abs() < 1e-9);
        let two = advance_bleeding(&advance_bleeding(&a, 250.0).unwrap(), 350.0).unwrap();
        assert!((one.blood_lost_l - two.blood_lost_l).abs() < 1e-9);
        assert!(advance_bleeding(&a, f64::NAN).is_err());
        assert!(advance_bleeding(&a, -1.0).is_err());
        // a never-clotting wound bleeds linearly and blood loss is capped
        a.wounds[0].severity = 5;
        a.wounds[0].bleed_ml_min = 800.0;
        let long = advance_bleeding(&a, 36_000.0).unwrap();
        assert_eq!(long.blood_lost_l, blood_volume_l(&a.body));
        assert_eq!(vital_status(&long), VitalStatus::Dead);
    }

    /// we-body request 4: a tourniquet on a limb stops that wound's bleeding (the wound still ages);
    /// on the trunk the flag changes nothing.
    #[test]
    fn tourniquet_stops_limb_bleeding() {
        let care = crate::actor::WoundCare { healed: 0.0, tourniquet: true };
        let mut a = adult(1);
        let leg = <WoundId as crate::ids::WoundIds>::derived(1u64);
        let chest = <WoundId as crate::ids::WoundIds>::derived(2u64);
        a.wounds.push(Wound { id: leg, part: BodyPart::LeftLeg, kind: DamageKind::Cut, severity: 4, bleed_ml_min: 60.0, age_s: 0.0 });
        a.wounds.push(Wound { id: chest, part: BodyPart::Chest, kind: DamageKind::Cut, severity: 3, bleed_ml_min: 40.0, age_s: 0.0 });
        let free = advance_bleeding(&a, 300.0).unwrap();
        let both = wound_loss_ml(&a.wounds[0], 300.0) + wound_loss_ml(&a.wounds[1], 300.0);
        assert!((free.blood_lost_l - both / 1000.0).abs() < 1e-12);
        a.wound_care.insert(leg, care);
        let tq = advance_bleeding(&a, 300.0).unwrap();
        assert!((tq.blood_lost_l - wound_loss_ml(&a.wounds[1], 300.0) / 1000.0).abs() < 1e-12);
        assert!(tq.blood_lost_l < free.blood_lost_l);
        assert_eq!(tq.wounds[0].age_s, 300.0);
        a.wound_care.clear();
        a.wound_care.insert(chest, care);
        assert_eq!(advance_bleeding(&a, 300.0).unwrap().blood_lost_l, free.blood_lost_l);
    }

    #[test]
    fn closed_bruise_and_split_skin() {
        // p6 6.34
        let j = Judge::standard();
        let c = cat();
        let club = c.weapon("club").unwrap();
        for deg in [Degree::Success, Degree::Critical] {
            for s in [1u8, 50, 100] {
                let inp = DamageInput { weapon: club, part: BodyPart::Chest, impact_speed_m_s: 12.0, target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: deg, armor: &[] };
                let d = damage_calc(&j.rules, &inp, s, 50, 50);
                assert_eq!(d.kind, DamageKind::Blunt);
                if d.severity < 4 {
                    assert_eq!(wound_bleed_ml_min(d.severity, d.kind, BodyPart::Chest), 0.0);
                }
                let fast = DamageInput { impact_speed_m_s: 25.0, ..inp.clone() };
                let d = damage_calc(&j.rules, &fast, s, 50, 50);
                assert!(d.severity >= 4);
                assert_eq!(wound_bleed_ml_min(d.severity, d.kind, BodyPart::Chest), math::round_to(BLEED_ML_MIN[usize::from(d.severity)] * 0.15, 3));
            }
        }
    }

    #[test]
    fn child_strikes_slower() {
        // p6 6.35
        let club = cat().weapon("club").unwrap().clone();
        let kid = Actor::new(pid(1), crate::body_ref::Body::reference(6.0).unwrap());
        assert!(strike_speed(&kid, &club) < 0.6 * strike_speed(&adult(2), &club));
    }

    #[test]
    fn hit_location() {
        // p6 6.36
        let j = Judge::standard();
        let c = cat();
        let fist = c.weapon("fist").unwrap();
        let def = adult(9);
        let a1 = fighter(1, SkillId::MELEE, 100);
        let a2 = fighter(2, SkillId::MELEE, 100);
        let (mut hits, mut heads, mut same, mut both) = (0, 0, 0, 0);
        for i in 0..6000u64 {
            let k = RollKey::new(("loc", i));
            let r1 = j.attack(&a1, &def, fist, &src(7), &k, &AttackOpts::default()).unwrap();
            let r2 = j.attack(&a2, &def, fist, &src(7), &k, &AttackOpts::default()).unwrap();
            if r1.hit() {
                hits += 1;
                if r1.part() == Some(BodyPart::Head) {
                    heads += 1;
                }
            }
            if r1.hit() && r2.hit() {
                both += 1;
                if r1.part() == r2.part() {
                    same += 1;
                }
            }
        }
        assert!(hits > 3000);
        let share = f64::from(heads) / f64::from(hits);
        assert!((share - 0.09).abs() < 0.02, "{share}");
        assert!(f64::from(same) / f64::from(both) < 0.5);
    }

    #[test]
    fn reach_and_range() {
        // p6 6.37
        let j = Judge::standard();
        let c = cat();
        let att = fighter(1, SkillId::FIREARMS, 100).with_skill(SkillId::ARCHERY, 100).unwrap().with_skill(SkillId::MELEE, 50).unwrap();
        let def = adult(2);
        let at = |w: &str, d: Option<f64>| {
            j.attack(&att, &def, c.weapon(w).unwrap(), &src(8), &RollKey::new(w), &AttackOpts { distance_m: d, ..AttackOpts::default() }).unwrap()
        };
        assert_eq!(at("fist", Some(3.0)).reason(), Some(AttackReason::OutOfReach));
        assert_eq!(at("pistol_9mm", Some(1000.0)).reason(), Some(AttackReason::OutOfRange));
        assert_eq!(at("pistol_9mm", Some(1e6)).reason(), Some(AttackReason::OutOfRange));
        assert_eq!(at("longbow_arrow", Some(1e5)).reason(), Some(AttackReason::OutOfRange));
        for w in c.weapons.keys() {
            let r = at(w, None);
            assert!(!matches!(r.reason(), Some(AttackReason::OutOfReach | AttackReason::OutOfRange)), "{w}");
        }
        assert!(at("pistol_9mm", Some(150.0)).impact_speed_m_s() < 0.8 * at("pistol_9mm", Some(5.0)).impact_speed_m_s());
        assert!(j.attack(&att, &def, c.weapon("fist").unwrap(), &src(8), &RollKey::new(1u64), &AttackOpts { distance_m: Some(f64::NAN), ..AttackOpts::default() }).is_err());
    }

    #[test]
    fn one_hit_then_an_hour() {
        // p6 6.38
        let j = Judge::standard();
        let c = cat();
        let att = fighter(1, SkillId::MELEE, 100).with_skill(SkillId::FIREARMS, 100).unwrap().with_skill(SkillId::ARCHERY, 100).unwrap();
        let def = adult(2);
        let mut pistol_kills = 0;
        for name in ["pistol_9mm", "longbow_arrow", "sword", "spear", "knife"] {
            let w = c.weapon(name).unwrap();
            let (mut n, mut dead) = (0, 0);
            for i in 0..400u64 {
                let rec = j.attack(&att, &def, w, &src(9), &RollKey::new((name, i)), &AttackOpts { distance_m: Some(if w.is_ranged() { 5.0 } else { 0.5 }), ..AttackOpts::default() }).unwrap();
                if !rec.hit() {
                    continue;
                }
                n += 1;
                let d = j.resolve_damage(&rec, &att, &def, w, &src(9), None).unwrap();
                let after = advance_bleeding(&apply_damage(&def, &d).unwrap(), 3600.0).unwrap();
                if vital_status(&after) == VitalStatus::Dead {
                    dead += 1;
                }
            }
            assert!(n > 100);
            let share = f64::from(dead) / f64::from(n);
            assert!(share < 0.35, "{name} {share}");
            if name == "pistol_9mm" {
                pistol_kills = dead;
                assert!(share > 0.05, "{share}");
            }
        }
        assert!(pistol_kills > 0);
        // fist to neck never > 4, to arm never > 2; arrow vs helmet monotone in speed
        let fist = c.weapon("fist").unwrap();
        let helmet = c.armor_layer("helmet").unwrap().clone();
        let arrow = c.weapon("longbow_arrow").unwrap();
        for s in 1..=100u8 {
            for deg in [Degree::Success, Degree::Great, Degree::Critical] {
                let neck = damage_calc(&j.rules, &DamageInput { weapon: fist, part: BodyPart::Neck, impact_speed_m_s: 8.1, target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: deg, armor: &[] }, s, s, s);
                assert!(neck.severity <= 4);
                let arm = damage_calc(&j.rules, &DamageInput { weapon: fist, part: BodyPart::LeftArm, impact_speed_m_s: 8.1, target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: deg, armor: &[] }, s, s, s);
                assert!(arm.severity <= 2);
            }
            let mut last = 0;
            for v in 40..90 {
                let d = damage_calc(&j.rules, &DamageInput { weapon: arrow, part: BodyPart::Head, impact_speed_m_s: f64::from(v), target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: Degree::Success, armor: std::slice::from_ref(&helmet) }, s, 100, 100);
                assert!(d.severity >= last);
                last = d.severity;
            }
        }
    }

    #[test]
    fn blunt_cap_fix() {
        // fix p6 7.1: a mace to the neck never gives severity 5 under the improved rules
        let j = Judge::standard();
        let p = Judge::python_parity();
        let mace = cat().weapon("mace").unwrap().clone();
        let inp = DamageInput { weapon: &mace, part: BodyPart::Neck, impact_speed_m_s: 15.6, target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: Degree::Critical, armor: &[] };
        let (mut new5, mut old5) = (0, 0);
        for s in 1..=100u8 {
            if damage_calc(&j.rules, &inp, s, 1, 1).severity == 5 {
                new5 += 1;
            }
            if damage_calc(&p.rules, &inp, s, 1, 1).severity == 5 {
                old5 += 1;
            }
        }
        assert_eq!(new5, 0);
        assert!(old5 > 0);
    }

    #[test]
    fn defence_disadvantage_weakens_the_defenders_roll() {
        let j = Judge::standard();
        let c = cat();
        let att = fighter(1, SkillId::MELEE, 60);
        let def = fighter(2, SkillId::PARRY, 70);
        let sword = c.weapon("sword").unwrap();
        let (mut plain, mut flank) = (0, 0);
        for i in 0..400u64 {
            let k = RollKey::new(("flank", i));
            let base = AttackOpts { defense: Defense::Parry, ..AttackOpts::default() };
            let a = j.attack(&att, &def, sword, &src(3), &k, &base).unwrap();
            let b = j.attack(&att, &def, sword, &src(3), &k, &AttackOpts { defense_disadvantage: 2, ..base.clone() }).unwrap();
            // The attacker's own roll is untouched; only the defence gets worse.
            assert_eq!(a.attack_check().map(|x| x.degree()), b.attack_check().map(|x| x.degree()));
            if a.attack_check().is_some_and(|x| x.success()) {
                assert!(b.defense_check().is_some(), "the record keeps the defence");
            }
            plain += u32::from(a.hit());
            flank += u32::from(b.hit());
        }
        assert!(flank > plain, "hits {plain} -> {flank}");
    }

    #[test]
    fn missile_defence() {
        // p6 6.39
        let j = Judge::standard();
        let c = cat();
        let shooter = fighter(1, SkillId::FIREARMS, 100).with_skill(SkillId::ARCHERY, 100).unwrap();
        let def = fighter(2, SkillId::DODGE, 60);
        let pistol = c.weapon("pistol_9mm").unwrap();
        let arrow = c.weapon("longbow_arrow").unwrap();
        let mut saw_block = false;
        for i in 0..200u64 {
            let k = RollKey::new(("m", i));
            let r = j.attack(&shooter, &def, pistol, &src(10), &k, &AttackOpts { distance_m: Some(1.0), defense: Defense::Dodge, ..AttackOpts::default() }).unwrap();
            if r.attack_check().is_some_and(|a| a.success()) {
                assert_eq!(r.reason(), Some(AttackReason::TooFastToReact));
                assert!(r.hit() && r.defense_check().is_none());
                saw_block = true;
                let ant = j.attack(&shooter, &def, pistol, &src(10), &k, &AttackOpts { distance_m: Some(1.0), defense: Defense::Dodge, anticipated: true, ..AttackOpts::default() }).unwrap();
                assert!(ant.defense_check().is_some());
                let ar = j.attack(&shooter, &def, arrow, &src(10), &k, &AttackOpts { distance_m: Some(50.0), defense: Defense::Dodge, ..AttackOpts::default() }).unwrap();
                if ar.attack_check().is_some_and(|a| a.success()) {
                    assert!(ar.defense_check().is_some());
                }
                let parry = j.attack(&shooter, &def, arrow, &src(10), &k, &AttackOpts { distance_m: Some(50.0), defense: Defense::Parry, ..AttackOpts::default() }).unwrap();
                if parry.attack_check().is_some_and(|a| a.success()) {
                    assert_eq!(parry.reason(), Some(AttackReason::CannotParryMissile));
                }
            }
        }
        assert!(saw_block);
    }

    #[test]
    fn movement_and_turns() {
        // p6 6.40, 6.42
        let a = adult(1);
        let t = start_turn(&a, DEFAULT_ROUND_S).unwrap();
        assert_eq!((t.action, t.reaction, t.move_m), (1, 1, 21.9));
        let t2 = spend(&t, Budget::Move, 5.0).unwrap();
        assert_eq!(t2.move_m, 16.9);
        let t3 = spend(&t, Budget::Action, 1.0).unwrap();
        assert_eq!(spend(&t3, Budget::Action, 1.0), Err(CheckError::NotEnough(Budget::Action)));
        assert!(spend(&t, Budget::Move, f64::NAN).is_err());
        let grabbed = add_condition(&a, Condition::Grabbed, None, 1).unwrap();
        assert_eq!(effective_speed(&grabbed), 0.0);
        let prone = add_condition(&a, Condition::Prone, None, 1).unwrap();
        assert!(effective_speed(&prone) < effective_speed(&a));
        let ex = add_condition(&a, Condition::Exhausted, None, 5).unwrap();
        assert_eq!(start_turn(&ex, 3.0).unwrap().action, 0);
        // stand up
        let pt = start_turn(&prone, 3.0).unwrap();
        let (up, ut) = stand_up(&prone, &pt, 3.0).unwrap();
        assert!(!up.has(Condition::Prone));
        assert_eq!(ut.move_m, 10.95);
        let spent = spend(&pt, Budget::Move, pt.move_m).unwrap();
        assert_eq!(stand_up(&prone, &spent, 3.0).unwrap().1.move_m, 0.0);
        let held = add_condition(&prone, Condition::Grabbed, None, 1).unwrap();
        assert!(stand_up(&held, &pt, 3.0).unwrap().0.has(Condition::Prone));
        let mut legless = prone.clone();
        for part in [BodyPart::LeftLeg, BodyPart::RightLeg] {
            legless.wounds.push(Wound { id: <WoundId as crate::ids::WoundIds>::derived(part), part, kind: DamageKind::Cut, severity: 5, bleed_ml_min: 0.0, age_s: 0.0 });
        }
        assert!(stand_up(&legless, &pt, 3.0).unwrap().0.has(Condition::Prone));
        legless.wounds.pop();
        assert!(!stand_up(&legless, &pt, 3.0).unwrap().0.has(Condition::Prone));
        // we-body request 4: tourniquets on both legs (minor cuts) leave no working leg either.
        let mut tq = prone.clone();
        for part in [BodyPart::LeftLeg, BodyPart::RightLeg] {
            let id = <WoundId as crate::ids::WoundIds>::derived((part, 9u8));
            tq.wounds.push(Wound { id, part, kind: DamageKind::Cut, severity: 1, bleed_ml_min: 0.0, age_s: 0.0 });
            tq.wound_care.insert(id, crate::actor::WoundCare { healed: 0.0, tourniquet: true });
        }
        assert!(stand_up(&tq, &pt, 3.0).unwrap().0.has(Condition::Prone));
        tq.wound_care.clear();
        assert!(!stand_up(&tq, &pt, 3.0).unwrap().0.has(Condition::Prone));
    }

    #[test]
    fn initiative_order_free() {
        let s = src(11);
        let (a, b, c) = (adult(0), adult(1), adult(2));
        let k = RollKey::new("round");
        let r1 = roll_initiative(&[&a, &b, &c], &s, &k);
        let r2 = roll_initiative(&[&c, &a, &b], &s, &k);
        assert_eq!(r1, r2);
        assert!(r1.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
        let mut dead = adult(3);
        dead.blood_lost_l = blood_volume_l(&dead.body);
        let r3 = roll_initiative(&[&dead, &a], &s, &k);
        assert!(!r3[1].can_act && r3[1].id == dead.id);
    }

    #[test]
    fn apply_damage_idempotent_and_prone() {
        let j = Judge::standard();
        let c = cat();
        let att = fighter(1, SkillId::MELEE, 100);
        let def = adult(2);
        let axe = c.weapon("axe").unwrap();
        for seed in 0..40u64 {
            let rec = hit_on(&j, &att, &def, axe, BodyPart::LeftLeg, &[], 20 + seed);
            let d = j.resolve_damage(&rec, &att, &def, axe, &src(20 + seed), None).unwrap();
            let once = apply_damage(&def, &d).unwrap();
            assert_eq!(apply_damage(&once, &d).unwrap(), once);
            if let Some(w) = d.wound() {
                assert_eq!(once.has(Condition::Prone), w.severity >= 3);
            }
            assert!(apply_damage(&att, &d).is_err());
        }
    }

    #[test]
    fn expected_damage_is_a_distribution() {
        let j = Judge::standard();
        let c = cat();
        let sword = c.weapon("sword").unwrap();
        let e = j.expected_damage(&DamageInput { weapon: sword, part: BodyPart::Chest, impact_speed_m_s: 12.0, target_mass_kg: 66.6667, attacker_mass_kg: 66.6667, degree: Degree::Success, armor: &[] });
        let total: f64 = e.severity_p.iter().sum();
        assert!((total - 1.0).abs() < 1e-9);
        assert!((e.mean_energy_j - kinetic_energy_j(2.0, 12.0)).abs() < 0.01 * kinetic_energy_j(2.0, 12.0));
    }

    #[test]
    fn catalog_load() {
        let mut c = Catalog::standard();
        c.load_json(r#"{"weapons":[{"name":"sling_stone","skill":1,"kind":"blunt","mass_kg":0.05,"speed_m_s":30,"contact_cm2":5,"powered":"body","range_m":30,"drag_per_m":0.002}]}"#).unwrap();
        assert!(c.weapon("sling_stone").unwrap().is_ranged());
        assert!(c.load_json(r#"{"weapons":[{"name":"","skill":1,"kind":"blunt","mass_kg":1,"speed_m_s":1,"contact_cm2":1,"powered":"body"}]}"#).is_err());
        assert!(c.load_json("{").is_err());
        assert!(c.weapon("nope").is_err());
    }
}
