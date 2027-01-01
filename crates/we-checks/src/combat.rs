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
    add_condition, can_act, capacities, is_limb, part_factors_of, remove_condition, Actor,
    Condition, DamageKind, Wound, EXHAUSTED_MAX,
};
use crate::body_ref::{
    blood_volume_l, hit_shares, Body, REF_MASS_KG, REF_REACTION_MS, REF_SPRINT_M_S,
};
use crate::dice::{DiceSource, RollKey};
use crate::error::{finite, non_negative, CheckError};
use crate::ids::{AttackId, WoundId, WoundIds};
use crate::judge::{Judge, Rules};
use crate::resolve::{opposed, CheckCtx, CheckResult, Env, Tool};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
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
pub const CLOT_TAU_S: [Option<f64>; 6] = [
    Some(1.0),
    Some(120.0),
    Some(300.0),
    Some(900.0),
    Some(1200.0),
    None,
];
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

/// \[NEW\] Core temperature taken as death by heat at once, C (survival above about 43 C is rare). [unverified]
pub const HEAT_DEATH_C: f64 = 43.0;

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
        for v in [self.reach_m, self.range_m, self.max_range_m]
            .into_iter()
            .flatten()
        {
            non_negative(v, "weapon.range")?;
        }
        if self.range_m == Some(0.0) {
            return Err(
                InvalidInput::new("weapon.range_m", InvalidReason::Other("must be > 0")).into(),
            );
        }
        Ok(())
    }
    /// \[NEW\] The same weapon with an edge or a point whetted by 'gain' (> 1): the smaller contact area cuts as a tool of
    /// that gain does (penetration goes with the fourth root of the energy density). Blunt and ranged: unchanged.
    #[must_use]
    pub fn sharpened(&self, gain: f64) -> Weapon {
        let mut w = self.clone();
        if w.kind != DamageKind::Blunt && !w.is_ranged() {
            w.contact_cm2 /= math::powf(gain, 4.0);
        }
        w
    }
    /// Fingerprint of every stat (frozen in an attack record: same name, other stats is another weapon).
    pub fn print(&self) -> Hash128 {
        self.fingerprint()
    }
    #[allow(clippy::too_many_arguments)]
    fn melee(
        name: &str,
        kind: DamageKind,
        mass: f64,
        speed: f64,
        contact: f64,
        reach: f64,
    ) -> Weapon {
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
    fn missile(
        name: &str,
        skill: SkillId,
        mass: f64,
        speed: f64,
        contact: f64,
        range: f64,
        max: f64,
        drag: f64,
    ) -> Weapon {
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
    fn new(
        name: &str,
        parts: &[BodyPart],
        cut: f64,
        pierce: f64,
        blunt: f64,
        rigid: bool,
    ) -> ArmorLayer {
        ArmorLayer {
            name: name.into(),
            parts: parts.iter().copied().collect(),
            absorb_j: [blunt, cut, pierce],
            rigid,
        }
    }
}

/// \[NEW\] The catalogue row a thing of this spec strikes with: a shooting weapon strikes with its missile, any other
/// thing with the row of its own name.
pub fn weapon_row(spec: &str) -> &str {
    match spec {
        "bow" => "longbow_arrow",
        "crossbow" => "crossbow_bolt",
        "pistol" => "pistol_9mm",
        _ => spec,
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
    /// Weapons fist, knife, club, sword, spear, axe, mace, shield_bash, longbow_arrow, crossbow_bolt, pistol_9mm; armour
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
            Weapon::missile(
                "longbow_arrow",
                SkillId::ARCHERY,
                0.06,
                55.0,
                0.5,
                60.0,
                220.0,
                0.0012,
            ),
            // a bolt of 80 g at 50 m/s, 100 J // [unverified]
            Weapon::missile(
                "crossbow_bolt",
                SkillId::ARCHERY,
                0.08,
                50.0,
                0.6,
                50.0,
                190.0,
                0.0015,
            ),
            Weapon::missile(
                "pistol_9mm",
                SkillId::FIREARMS,
                0.008,
                360.0,
                0.64,
                25.0,
                200.0,
                0.0024,
            ),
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
    /// \[NEW\] `standard`, built once: for who only asks.
    pub fn shared() -> &'static Catalog {
        static CATALOG: OnceLock<Catalog> = OnceLock::new();
        CATALOG.get_or_init(Catalog::standard)
    }
    pub fn weapon(&self, name: &str) -> Result<&Weapon, CheckError> {
        self.weapons
            .get(name)
            .ok_or_else(|| CheckError::UnknownEntry(name.to_string()))
    }
}

// ------------------------------------------------------------------------------------------ attack

/// Defence chosen by the defender (the reaction is spent by the caller's turn bookkeeping).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Defense {
    #[default]
    None,
    Dodge,
    Parry,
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

/// \[NEW\] Expected damage of a hit.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedDamage {
    pub mean_energy_j: f64,
    pub mean_net_j: f64,
    /// Probability of each severity 0..=5.
    pub severity_p: [f64; 6],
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

#[cfg(test)]
mod tests;

mod attack;
pub use attack::*;

mod damage_and_turns;
pub use damage_and_turns::*;

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn a_shooting_weapon_has_the_row_of_its_missile() {
        let c = Catalog::standard();
        for (spec, row) in [
            ("bow", "longbow_arrow"),
            ("crossbow", "crossbow_bolt"),
            ("pistol", "pistol_9mm"),
        ] {
            assert_eq!(weapon_row(spec), row);
            let w = c.weapon(row).unwrap();
            assert!(w.is_ranged() && w.validate().is_ok(), "{row}");
        }
        assert_eq!(
            (weapon_row("sword"), weapon_row("spoon")),
            ("sword", "spoon")
        );
        let bolt = c.weapon("crossbow_bolt").unwrap();
        assert!((0.5 * bolt.mass_kg * bolt.speed_m_s * bolt.speed_m_s - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_whetted_edge_cuts_deeper_and_a_club_has_none() {
        let c = Catalog::standard();
        let sword = c.weapon("sword").unwrap();
        let sharp = sword.sharpened(1.15);
        // the fourth root of the energy density grows by the gain
        assert!((math::powf(sword.contact_cm2 / sharp.contact_cm2, 0.25) - 1.15).abs() < 1e-12);
        assert_eq!(
            Weapon {
                contact_cm2: sword.contact_cm2,
                ..sharp
            },
            *sword
        );
        for name in ["club", "longbow_arrow", "fist"] {
            let w = c.weapon(name).unwrap();
            assert_eq!(w.sharpened(1.15), *w, "{name}");
        }
    }
}
