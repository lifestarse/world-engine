//! 'KernelPorts': fight ports backed by the we-checks judge kernel (p6): d100 checks, opposed checks, force
//! contests, attacks and damage, shock and fear saves, capacities, vital status, attention and turns.
//! Geometry is plain (Euclidean distance, facing sectors); body-environment physics is reduced to blood
//! loss, carried cooling, a one-node heat balance (heatstroke), breath-hold and drowning, choke asphyxia on
//! land, and cold-water hand numbness (\[NEW\]: the values are
//! carried on `ActorSheet.body`; we-body owns the full body state and the full port set lives in we-links).

use crate::ops::cond;
use crate::predicates::{self, has_cond};
use crate::rescue::aid_target;
use std::collections::BTreeSet;
use we_checks::actor::{self as ca, Actor, Condition as CCond};
use we_checks::body_ref::{make_body, BodyAttr, BodyOverrides};
use we_checks::combat::{self as cb, AttackLedger, AttackOpts, Catalog};
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_checks::resolve::{CheckCtx, Env as CEnv, Footing as CFooting, Tool, IMPROVISED_QUALITY};
use we_checks::saves::SaveEffect;
use we_checks::{DamageKind, Judge};
use we_contracts::body::Wound;
use we_contracts::fight::*;
use we_contracts::keys::{ConditionKey, DurationKey, MoveKey, WeaponKey, WoundId};
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_contracts::validate::Record;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::{ActorId, RawId};
use we_core::rng::Stream;
use we_core::time::Instant;

/// Fight event codes that count as "an own one fell" for morale (w2 3.11 own_fell_near).
pub const FELL_CODES: [&str; 5] = ["fell", "died", "fainted", "collapsed", "drowned"];

/// The actors of the falls among the events (down, fainted or dead). The one rule for the morale ports and for
/// the resolver's `fell_late`, so that no fall is feared twice or missed.
pub fn fallen(events: &[FightEvent]) -> BTreeSet<ActorId> {
    events.iter().filter(|e| FELL_CODES.contains(&e.code.as_str())).filter_map(|e| e.actor).collect()
}

/// Standard gravity, m/s2.
pub const G: f64 = 9.80665;
/// \[NEW\] Sliding friction share of a dragged body's weight on ground. // [unverified]
pub const DRAG_FRICTION: f64 = 0.5;

/// \[NEW\] Water below this temperature triggers the cold-shock gasp on immersion, C (Tipton 1989:
/// cold shock is marked below about 15 C). // [unverified]
pub const COLD_SHOCK_C: f64 = 15.0;
/// \[NEW\] Core temperature that counts as hypothermia, C (clinical threshold 35 C).
pub const HYPOTHERMIA_C: f64 = 35.0;
/// \[NEW\] Normal voluntary breath-hold, s (untrained adults hold about 30-90 s). // [unverified]
pub const BREATH_HOLD_S: f64 = 60.0;
/// \[NEW\] Breath-hold in the cold-shock window, s (Tipton 1989: falls to well under 20 s). // [unverified]
pub const BREATH_HOLD_COLD_S: f64 = 15.0;
/// \[NEW\] Effort above this many MET halves the breath-hold. // [unverified]
pub const HOLD_EFFORT_MET: f64 = 4.0;
/// \[NEW\] Seconds of cold shock after entry (the gasp and hyperventilation phase, first 1-3 min). // [unverified]
pub const COLD_SHOCK_WINDOW_S: f64 = 180.0;
/// \[NEW\] Seconds past the breaking point until hypoxic loss of consciousness. // [unverified]
pub const HYPOXIC_FAINT_S: f64 = 30.0;
/// \[NEW\] Seconds past the breaking point until drowning (death without rescue). // [unverified]
pub const DROWN_AFTER_S: f64 = 180.0;
/// \[NEW\] An unconscious body in water deeper than this floats face down. // [unverified]
pub const FACE_DOWN_DEPTH_M: f64 = 0.3;
/// \[NEW\] Core temperature of loss of consciousness, C (severe hypothermia below about 30 C). // [unverified]
pub const FAINT_CORE_C: f64 = 30.0;
/// \[NEW\] Core temperature taken as death by cold, C (survival below about 24 C is rare). // [unverified]
pub const DEATH_CORE_C: f64 = 24.0;
/// \[NEW\] Clothing assumed on land, clo (the fight sheet carries no clothing). // [unverified]
pub const LAND_CLO: f64 = 1.0;

// ---- \[NEW\] asphyxia on land: a choke hold (the resolver passes `Airway::Compressed`).
/// \[NEW\] Seconds of neck compression until loss of consciousness (carotid restraint: about 10-20 s). // [unverified]
pub const CHOKE_FAINT_S: f64 = 15.0;
/// \[NEW\] Seconds of compression until death (irreversible hypoxic brain injury after a few minutes). // [unverified]
pub const CHOKE_DEATH_S: f64 = 240.0;
/// \[NEW\] Seconds after release until a choked-out body comes to (typically 10-30 s). // [unverified]
pub const CHOKE_WAKE_S: f64 = 20.0;

// ---- \[NEW\] heat load on land: a one-node heat balance (Gagge-style) carried in `BodyState.core_c`.
/// Mean skin temperature assumed by the heat balance, C. // [unverified]
pub const SKIN_C: f64 = 35.0;
/// Saturated vapour pressure at the skin (35 C), kPa.
pub const SKIN_VAPOUR_KPA: f64 = 5.62;
/// W/m2 per MET (ISO 8996).
pub const W_M2_PER_MET: f64 = 58.2;
/// Linear radiative heat transfer coefficient, W/m2K (ISO 7933 typical). // [unverified]
pub const H_RAD: f64 = 4.7;
/// Thermal resistance of 1 clo, m2K/W.
pub const CLO_M2K_W: f64 = 0.155;
/// Lewis relation, K/kPa.
pub const LEWIS_K_KPA: f64 = 16.5;
/// Moisture permeability index of ordinary clothing (Woodcock i_m). // [unverified]
pub const PERMEABILITY_IM: f64 = 0.45;
/// Respiratory share of metabolic heat lost by breathing. // [unverified]
pub const RESP_SHARE: f64 = 0.1;
/// Maximum sweat rate, L/h (acclimatised adults 1-1.5 L/h). // [unverified]
pub const SWEAT_MAX_L_H: f64 = 1.0;
/// Latent heat of sweat, kJ/L.
pub const SWEAT_LATENT_KJ_L: f64 = 2430.0;
/// Core temperature of heatstroke, C (clinical threshold above 40 C).
pub const HEATSTROKE_C: f64 = 40.0;
/// \[NEW\] Core temperature of heat collapse, C. // [unverified]
pub const HEAT_FAINT_C: f64 = 41.0;
/// \[NEW\] Core temperature taken as death by heat, C (survival above about 43 C is rare). // [unverified]
pub const HEAT_DEATH_C: f64 = 43.0;

/// \[NEW\] One heat-balance reading, W/m2 of body surface (positive storage warms the core).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeatBalance {
    pub metabolic: f64,
    pub radiant: f64,
    /// Dry (convective plus radiative) loss; negative in air hotter than the skin.
    pub dry: f64,
    pub respiratory: f64,
    /// Evaporation actually achieved (the lesser of need, the air's capacity and the sweat ceiling).
    pub evap: f64,
    pub storage: f64,
}

/// Saturated vapour pressure of water at 't' C, kPa (Magnus-Tetens).
pub fn sat_vapour_kpa(t: f64) -> f64 {
    0.6108 * we_core::math::exp(17.27 * t / (t + 237.3))
}

/// \[NEW\] Heat balance of a body at 'met' MET in air of 'air_c' C, relative humidity 'rh', wind 'wind'
/// m/s, absorbed radiant heat 'radiant' W/m2, clothing 'clo', skin area 'bsa' m2. None on non-finite input.
pub fn heat_balance(met: f64, air_c: f64, rh: f64, wind: f64, radiant: f64, clo: f64, bsa: f64) -> Option<HeatBalance> {
    if ![met, air_c, rh, wind, radiant, clo, bsa].iter().all(|v| v.is_finite()) || bsa <= 0.0 {
        return None;
    }
    let metabolic = met.max(0.0) * W_M2_PER_MET;
    let hc = (8.3 * we_core::math::sqrt(wind.max(0.0))).max(3.1);
    let r_cl = CLO_M2K_W * clo.max(0.0);
    let dry = (SKIN_C - air_c) / (r_cl + 1.0 / (hc + H_RAD));
    let respiratory = RESP_SHARE * metabolic;
    let p_air = rh.clamp(0.0, 1.0) * sat_vapour_kpa(air_c);
    let re_cl = r_cl / (LEWIS_K_KPA * PERMEABILITY_IM);
    let e_max = ((SKIN_VAPOUR_KPA - p_air) / (re_cl + 1.0 / (LEWIS_K_KPA * hc))).max(0.0);
    let sweat_cap = SWEAT_MAX_L_H * SWEAT_LATENT_KJ_L * 1000.0 / 3600.0 / bsa;
    let need = (metabolic + radiant - dry - respiratory).max(0.0);
    let evap = need.min(e_max).min(sweat_cap);
    let storage = metabolic + radiant - dry - respiratory - evap;
    Some(HeatBalance { metabolic, radiant, dry, respiratory, evap, storage })
}

/// \[NEW\] Immersion seconds until the hands go numb in water of 't' C; None at or above COLD_SHOCK_C.
/// 300 s at 0 C plus 60 s per degree (grip and swim failure within about 5-20 min in cold water,
/// Tipton and Golden). // [unverified]
pub fn hands_numb_after_s(t: f64) -> Option<f64> {
    (t.is_finite() && t < COLD_SHOCK_C).then(|| 300.0 + 60.0 * t.max(0.0))
}

/// \[NEW\] Breath-hold capacity, s: cold shock and hard effort shorten it; an unconscious body holds none.
pub fn breath_hold_s(cold: bool, effort_met: f64, unconscious: bool) -> f64 {
    if unconscious {
        return 0.0;
    }
    let base = if cold { BREATH_HOLD_COLD_S } else { BREATH_HOLD_S };
    if effort_met.is_finite() && effort_met > HOLD_EFFORT_MET { base / 2.0 } else { base }
}

/// \[NEW\] Is the head under in water of 'depth_m' at a posture: lying, deeper than FACE_DOWN_DEPTH_M;
/// otherwise deeper than 0.9 of the height. // [unverified]
pub fn head_under_at(sheet: &ActorSheet, depth_m: f64, posture: Posture) -> bool {
    if matches!(posture, Posture::LieDown | Posture::LieUp) {
        depth_m > FACE_DOWN_DEPTH_M
    } else {
        depth_m > 0.9 * sheet.height_m
    }
}

/// \[NEW\] Whether the core temperature alone keeps a body out: past the heat or the cold faint line.
pub fn core_keeps_out(b: &BodyState) -> bool {
    b.core_c.is_some_and(|c| c >= HEAT_FAINT_C || c < FAINT_CORE_C)
}

fn cause_key(k: &str) -> Option<we_contracts::actions::CodeKey> {
    we_contracts::actions::CodeKey::new(k).ok()
}

/// \[NEW\] A disc of water in the arena (KernelPorts.water; the contract's FightEnv carries no water map).
#[derive(Clone, Debug, PartialEq)]
pub struct WaterZone {
    pub center: Xy,
    pub r_m: f64,
    pub depth_m: f64,
    pub flow_m_s: Xy,
    /// Speed (m/s) of a current whose direction is unknown (as in `FightWater`); `flow_m_s` is zero then.
    pub undirected_ms: Option<f64>,
}

/// Ports on the we-checks kernel. They have no swim model, and the only map they know is `water`: a host with
/// a map of its own wraps them and answers `water_at` and `swim_speed_m_s` itself (a scene:
/// `we_links::fight::ScenePorts`).
#[derive(Clone, Debug)]
pub struct KernelPorts {
    pub judge: Judge,
    pub catalog: Catalog,
    pub round_s: f64,
    /// \[NEW\] Water discs; the deepest disc holding a point is the water there. A point outside every disc has
    /// no answer: the water of `FightEnv.body` holds there, and it is land when that gives no depth. A disc of
    /// depth 0 is ignored, so this map cannot mark dry ground inside the water of `FightEnv.body`.
    pub water: Vec<WaterZone>,
    /// The attacks these ports resolved (p6 8.1): every strike is `Judge::attack_logged` into it and its
    /// damage is resolved by id from it. Ports answer through `&self`, so the ledger is a cell; the owner
    /// takes the records out with `take_attacks` and keeps them in its own store.
    pub attacks: std::cell::RefCell<AttackLedger>,
    /// \[NEW\] Fighters whose head and breath in water another body owns (w3 3.15: a person of the world has a
    /// body with its own buoyancy, breath and drowning clocks). In water `env_advance` neither sinks nor drowns
    /// them and runs no breath clock for them; their Under and Drowned come from that body. Under water their
    /// `breath_held_s` must stay None: the resolver reads from it that a move does not bring their head up.
    pub water_breath_elsewhere: BTreeSet<ActorId>,
    /// \[NEW\] Fighters whose blood another body owns (w3 3.15). `env_advance` ages their wounds but leaves their
    /// blood loss as the sheet has it; they bleed, and bleed to death, in the step of that body.
    pub blood_elsewhere: BTreeSet<ActorId>,
}

impl KernelPorts {
    pub fn new() -> KernelPorts {
        KernelPorts { judge: Judge::standard(), catalog: Catalog::standard(), round_s: ROUND_S, water: Vec::new(), water_breath_elsewhere: BTreeSet::new(), blood_elsewhere: BTreeSet::new(), attacks: std::cell::RefCell::new(AttackLedger::new()) }
    }
    /// The attack records resolved since the last call (the ledger is left empty).
    pub fn take_attacks(&self) -> AttackLedger {
        self.attacks.take()
    }
    #[must_use]
    pub fn with_water(mut self, z: WaterZone) -> KernelPorts {
        self.water.push(z);
        self
    }
    /// For the tests of this crate; a host fills the field.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_water_breath_elsewhere(mut self, a: ActorId) -> KernelPorts {
        self.water_breath_elsewhere.insert(a);
        self
    }
    /// For the tests of this crate; a host fills the field.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_blood_elsewhere(mut self, a: ActorId) -> KernelPorts {
        self.blood_elsewhere.insert(a);
        self
    }
}

fn gap_of(e: we_checks::CheckError) -> Gap {
    Gap::owned(format!("checks.{}", short(&e.to_string())))
}

fn short(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).take(40).collect();
    t.trim_matches('_').to_string()
}

fn cond_of(k: &str) -> Option<CCond> {
    match k {
        "prone" => Some(CCond::Prone),
        "grabbed" => Some(CCond::Grabbed),
        "blinded" => Some(CCond::Blinded),
        "poisoned" => Some(CCond::Poisoned),
        "exhausted" => Some(CCond::Exhausted),
        _ => None,
    }
}

fn dk(k: WoundKind) -> DamageKind {
    match k {
        WoundKind::Cut => DamageKind::Cut,
        WoundKind::Pierce => DamageKind::Pierce,
        _ => DamageKind::Blunt,
    }
}

fn wk(k: DamageKind) -> WoundKind {
    match k {
        DamageKind::Blunt => WoundKind::Blunt,
        DamageKind::Cut => WoundKind::Cut,
        DamageKind::Pierce => WoundKind::Pierce,
    }
}

/// An actor of the kernel from a contract sheet (median body of the age, mass and height overridden).
pub fn actor_of(s: &ActorSheet) -> Result<Actor, we_checks::CheckError> {
    let mut ov = BodyOverrides::new();
    ov.insert(BodyAttr::MassKg, s.mass_kg);
    ov.insert(BodyAttr::HeightM, s.height_m);
    let body = make_body(s.age_years.clamp(0.0, 120.0), 0.0, &[], &ov)?;
    let mut a = Actor::new(s.actor, body);
    for (k, v) in &s.skills {
        a = a.with_skill(*k, (*v).min(100))?;
    }
    for (k, c) in &s.conditions {
        if let Some(cc) = cond_of(k.as_str()) {
            a.conditions.insert(cc, ca::CondState { level: c.level.max(1), until_s: c.until_s });
        }
    }
    for w in &s.wounds {
        a.wounds.push(ca::Wound {
            id: w.id,
            part: w.part.unwrap_or(BodyPart::Chest),
            kind: dk(w.kind),
            severity: w.severity.clamp(1, 5),
            bleed_ml_min: w.bleed_ml_min,
            age_s: w.age_s,
        });
        // A tied limb carries nothing and loses no blood; a healed wound no longer hinders.
        let healed = if w.healed.is_finite() { w.healed.clamp(0.0, 1.0) } else { 0.0 };
        let care = ca::WoundCare { healed, tourniquet: w.tourniquet_s.is_some() };
        if care != ca::WoundCare::default() {
            a.wound_care.insert(w.id, care);
        }
    }
    a.blood_lost_l = s.blood_lost_l.max(0.0);
    Ok(a)
}

fn wound_of(w: &ca::Wound) -> Wound {
    let mut out = Wound::new(w.id, Some(w.part), wk(w.kind), w.severity, Instant::at_minute(0));
    out.bleed_ml_min = w.bleed_ml_min;
    out.age_s = w.age_s;
    out
}

fn src(rng: Stream) -> (DiceSource, RollKey) {
    (DiceSource::from_root(rng, DiceScope::Fight), RollKey::from_raw(rng.key()))
}

fn env_of(e: &FightEnv) -> CEnv {
    let footing = match e.footing {
        Footing::Good => CFooting::Good,
        Footing::Poor => CFooting::Poor,
        Footing::Ice => CFooting::Ice,
        Footing::Cramped => CFooting::Cramped,
    };
    CEnv { lux: Some(e.lux), footing, situation: 0.0 }
}

fn contract_check(r: &we_checks::CheckResult) -> CheckResult {
    let roll = r.d100.as_ref().map_or(100, |d| u32::from(d.roll));
    CheckResult { target: i32::from(r.plan.target), roll, degree: we_checks::resolve::Rolled::degree(r), key: r.key.raw() }
}

/// The contract record of a catalogue weapon: skill, contact area and the missile range come from the
/// catalogue row (s10 2.8 WeaponRec); reach_m is the longest strike distance (the max range of a missile).
/// A row whose name is no weapon key has no record.
fn record_of(w: &cb::Weapon) -> Known<WeaponRecord> {
    let Ok(key) = WeaponKey::new(w.name.clone()) else { return Known::Gap(Gap::new("fight.weapon_key").about(&w.name)) };
    Known::Value(WeaponRecord {
        key,
        skill: w.skill,
        mass_kg: w.mass_kg,
        speed_m_s: w.speed_m_s,
        contact_cm2: w.contact_cm2,
        reach_m: w.max_range().unwrap_or_else(|| w.reach()),
        range_m: w.range_m,
        kind: wk(w.kind),
    })
}

/// The value, or a return with the gap of the kernel's refusal; with a second argument the gap names whom it
/// is about.
macro_rules! tryk {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Known::Gap(gap_of(e)),
        }
    };
    ($e:expr, $who:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Known::Gap(gap_of(e).about($who)),
        }
    };
}

impl Default for KernelPorts {
    fn default() -> KernelPorts {
        KernelPorts::new()
    }
}

impl FightPorts for KernelPorts {
    fn check(&self, sheet: &ActorSheet, skill: SkillId, rng: Stream, difficulty: Difficulty, _tool: &SimpleValue, env: &FightEnv, advantage: u32, disadvantage: u32, modifier: i32) -> Known<CheckResult> {
        let a = tryk!(actor_of(sheet));
        let (s, k) = src(rng);
        let ctx = CheckCtx { difficulty, tool: None, env: Some(env_of(env)), advantage, disadvantage, modifier: f64::from(modifier) };
        let r = tryk!(self.judge.check(&a, skill, &s, &k, &ctx));
        Known::Value(contract_check(&r))
    }
    fn opposed(&self, active: &CheckResult, passive: &CheckResult) -> Known<OpposedResult> {
        let key = |c: &CheckResult| (c.degree.value(), c.target - i32::try_from(c.roll).unwrap_or(i32::MAX));
        let won = active.degree.is_success() && key(active) > key(passive);
        Known::Value(OpposedResult { active_won: won, active: active.clone(), passive: passive.clone() })
    }
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> Known<ForceContest> {
        let (x, y) = (tryk!(actor_of(a)), tryk!(actor_of(b)));
        let (s, k) = src(rng);
        let r = tryk!(self.judge.force_vs_force(&x, &y, &s, &k));
        Known::Value(ForceContest { a_wins: r.a_wins, force_a_n: r.force_a_n, force_b_n: r.force_b_n })
    }
    fn save_shock(&self, sheet: &ActorSheet, rng: Stream) -> Known<ShockEffect> {
        let a = tryk!(actor_of(sheet), sheet.actor);
        let (s, k) = src(rng);
        let r = tryk!(self.judge.save_shock(&a, &s, &k), sheet.actor);
        Known::Value(match r.effect {
            SaveEffect::Holds => ShockEffect::Holds,
            SaveEffect::Faint => ShockEffect::Faint,
            SaveEffect::Collapse => ShockEffect::Collapse,
            SaveEffect::Dead => ShockEffect::Dead,
            _ => ShockEffect::None,
        })
    }
    fn capacities(&self, sheet: &ActorSheet) -> Known<Capacities> {
        let a = tryk!(actor_of(sheet));
        let c = ca::capacities(&a);
        Known::Value(Capacities { reaction: c.reaction, strength: c.strength, agility: c.agility, endurance: c.endurance, perception: c.vision.max(c.hearing) })
    }
    fn vital_status(&self, sheet: &ActorSheet) -> Known<VitalStatus> {
        let a = tryk!(actor_of(sheet));
        Known::Value(match ca::vital_status(&a) {
            ca::VitalStatus::Ok => VitalStatus::Ok,
            ca::VitalStatus::Wounded => VitalStatus::Wounded,
            ca::VitalStatus::Shock => VitalStatus::Shock,
            ca::VitalStatus::Unconscious => VitalStatus::Unconscious,
            ca::VitalStatus::Dead => VitalStatus::Dead,
        })
    }
    fn passive_attention(&self, observer: &ActorSheet, signal: &FightSignal, env: &FightEnv) -> Known<AttentionResult> {
        let a = tryk!(actor_of(observer));
        // Passed as given: the kernel refuses a signal that is not a number or negative, which is a gap.
        let mut sig = we_checks::senses::Signal::seen(signal.distance_m, signal.size_m);
        sig.occluded = signal.occluded;
        sig.source_db = signal.source_db;
        if let Some(db) = signal.ambient_db {
            sig.ambient_db = db;
        }
        let r = tryk!(self.judge.passive_attention(&a, Some(&sig), Some(&env_of(env))));
        Known::Value(AttentionResult { possible: r.possible && r.detectable, score: f64::from(r.score.unwrap_or(-50)) })
    }
    fn effective_force_n(&self, sheet: &ActorSheet) -> Known<f64> {
        let a = tryk!(actor_of(sheet));
        Known::Value(we_checks::contests::effective_force_n(&a))
    }
    fn start_turn(&self, sheet: &ActorSheet, round_s: f64) -> Known<TurnBudget> {
        let a = tryk!(actor_of(sheet));
        let t = tryk!(cb::start_turn(&a, round_s));
        Known::Value(TurnBudget { action: t.action, reaction: t.reaction, move_m: t.move_m })
    }
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool {
        let t = cb::Turn { actor: ActorId::Person(we_core::id::PersonId(0)), action: turn.action, reaction: turn.reaction, move_m: turn.move_m };
        let b = match what {
            TurnSpend::Action => cb::Budget::Action,
            TurnSpend::Reaction => cb::Budget::Reaction,
            TurnSpend::Move => cb::Budget::Move,
        };
        match cb::spend(&t, b, amount) {
            Ok(n) => {
                turn.action = n.action;
                turn.reaction = n.reaction;
                turn.move_m = n.move_m;
                true
            }
            Err(_) => false,
        }
    }
    fn stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, round_s: f64) -> Known<()> {
        let a = tryk!(actor_of(sheet));
        let t = cb::Turn { actor: a.id, action: turn.action, reaction: turn.reaction, move_m: turn.move_m };
        let (a2, t2) = tryk!(cb::stand_up(&a, &t, round_s));
        if !a2.has(CCond::Prone) {
            sheet.conditions.retain(|k, _| k.as_str() != cond::PRONE);
        }
        turn.move_m = t2.move_m;
        Known::Value(())
    }
    fn add_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey, until_s: Option<f64>, level: u8) {
        sheet.conditions.insert(name.clone(), SheetCondition { level: level.max(1), until_s });
    }
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey) {
        sheet.conditions.remove(name);
    }
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord> {
        record_of(tryk!(self.catalog.weapon(key.as_str())))
    }
    fn strike_wound(&self, attacker: &ActorSheet, defender: &ActorSheet, spec: &StrikeSpec, rng: Stream, env: &FightEnv) -> Known<StrikeResult> {
        let (att, def) = (tryk!(actor_of(attacker)), tryk!(actor_of(defender)));
        let weapon = tryk!(self.catalog.weapon(spec.weapon.as_str())).clone();
        let mut armor = Vec::new();
        for k in &spec.armor {
            armor.push(tryk!(self.catalog.armor_layer(k.as_str())).clone());
        }
        let defense = match spec.defense {
            Some(Defense::Parry) => cb::Defense::Parry,
            Some(Defense::Dodge) => cb::Defense::Dodge,
            None => cb::Defense::None,
        };
        let opts = AttackOpts {
            aim: None,
            env: Some(env_of(env)),
            distance_m: Some(spec.distance_m.max(0.0)),
            defense,
            advantage: spec.advantage,
            disadvantage: spec.disadvantage,
            armor: armor.clone(),
            anticipated: spec.anticipated,
            // s10 5.5.6: a defence on the flank rolls with one disadvantage.
            defense_disadvantage: spec.defense_disadvantage,
        };
        let (s, k) = src(rng);
        // p6 8.1: the record goes into the engine's ledger and the damage is resolved by its id.
        let id = tryk!(self.judge.attack_logged(&mut self.attacks.borrow_mut(), &att, &def, &weapon, &s, &k, &opts));
        let ledger = self.attacks.borrow();
        let Some(rec) = ledger.get(id) else { return Known::Gap(Gap::new("checks.attack_not_logged")) };
        let attack = rec.attack_check().map(contract_check).unwrap_or(CheckResult { target: 0, roll: 100, degree: Degree::Impossible, key: k.raw() });
        let defense_r = rec.defense_check().map(contract_check);
        let mut sheet = defender.clone();
        let mut striker_sheet = attacker.clone();
        let (mut wound, mut striker_wound) = (None, None);
        if rec.hit() {
            let dmg = tryk!(self.judge.resolve_damage_by_id(&ledger, id, &att, &def, &weapon, &s, Some(&armor)));
            if let Some(w) = dmg.wound() {
                let cw = wound_of(w);
                if !sheet.wounds.iter().any(|x| x.id == cw.id) {
                    sheet.wounds.push(cw.clone());
                }
                wound = Some(cw);
            }
            if let Some(w) = dmg.striker_wound() {
                let cw = wound_of(w);
                striker_sheet.wounds.push(cw.clone());
                striker_wound = Some(cw);
            }
        }
        Known::Value(StrikeResult { hit: rec.hit(), part: rec.part(), wound, sheet, attack, defense: defense_r, striker_wound, striker_sheet })
    }
    /// The aid rule of the world's body (s06 3.13, `we_body::Body::aid_by`) on the sheets the fight holds. The
    /// helper must be able to act and the patient must live; the aid takes the wound of `rescue::aid_target`.
    /// Bandage: a surgery check under the rules of `judge` with an improvised tool (a fight bandage is no surgery
    /// tool), bleeding times `bandage_bleed_factor` of the severity and the degree, on a failed check too, treated
    /// >= dressing. Tourniquet: every wound of that limb stops bleeding. Press: `PRESS_FACTOR`. Legs up: no wound.
    fn aid(&self, helper: &ActorSheet, patient: &ActorSheet, kind: AidKind, rng: Stream) -> Known<AidResult> {
        let code = |why: &str| Some(we_contracts::actions::CodeKey::new(why).expect("valid"));
        let refused = |why: &str| Known::Value(AidResult { done: false, sheet: patient.clone(), reason: code(why), degree: None });
        let Ok(h) = actor_of(helper) else { return Known::Gap(Gap::new("fight.aid.helper_sheet")) };
        // The sheet's own out-of-it marks (s10 5.1 'able') count as well as the vital status.
        if !ca::can_act(&h) || has_cond(helper, cond::FAINTED) || has_cond(helper, cond::UNCONSCIOUS) {
            return refused("aid.helper_cannot_act");
        }
        let Ok(p) = actor_of(patient) else { return Known::Gap(Gap::new("fight.aid.patient_sheet")) };
        if ca::vital_status(&p) == ca::VitalStatus::Dead {
            return refused("aid.patient_dead");
        }
        let mut sheet = patient.clone();
        if kind == AidKind::LegsUp {
            return Known::Value(AidResult { done: true, sheet, reason: None, degree: None });
        }
        let Some(w) = aid_target(patient, kind).and_then(|id| sheet.wounds.iter_mut().find(|w| w.id == id)) else { return refused("aid.no_wound") };
        let mut degree = None;
        match kind {
            AidKind::Bandage => {
                let (s, k) = src(rng);
                let cctx = CheckCtx::default().with_tool(Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
                let Ok(r) = self.judge.check(&h, SkillId::SURGERY, &s, &k, &cctx) else { return Known::Gap(Gap::new("fight.aid.check")) };
                w.bleed_ml_min *= cb::bandage_bleed_factor(w.severity, r.degree());
                w.treated = w.treated.max(Treatment::Dressing);
                degree = Some(r.degree());
            }
            AidKind::Tourniquet => {
                let limb = w.part;
                for w in sheet.wounds.iter_mut().filter(|w| w.part == limb) {
                    w.tourniquet_s = w.tourniquet_s.or(Some(0.0));
                    w.bleed_ml_min = 0.0;
                }
            }
            AidKind::Press | AidKind::LegsUp => w.bleed_ml_min *= cb::PRESS_FACTOR,
        }
        // Only the bandage is a check.
        let done = degree.is_none_or(Degree::is_success);
        Known::Value(AidResult { done, sheet, reason: if done { None } else { code("aid.failed") }, degree })
    }
    fn fall_wound(&self, sheet: &ActorSheet, height_m: f64, surface: Surface, rng: Stream) -> Known<Option<Wound>> {
        // \[NEW\] severity by drop height, one step softer on snow/mud/water. // [unverified]
        let soft = matches!(surface, Surface::Snow | Surface::Mud | Surface::ShallowWater);
        let base: u8 = if height_m < 1.0 { 0 } else if height_m < 3.0 { 1 } else if height_m < 6.0 { 2 } else if height_m < 10.0 { 3 } else if height_m < 15.0 { 4 } else { 5 };
        let sev = if soft { base.saturating_sub(1) } else { base };
        if sev == 0 {
            return Known::Value(None);
        }
        let part = if rng.chance("head", 0.15) { BodyPart::Head } else if rng.chance("leg_side", 0.5) { BodyPart::LeftLeg } else { BodyPart::RightLeg };
        let id = <we_checks::WoundId as we_checks::WoundIds>::derived(("fall", sheet.actor, rng.key()));
        let mut w = Wound::new(WoundId(id.raw()), Some(part), WoundKind::Blunt, sev, Instant::at_minute(0));
        w.bleed_ml_min = cb::wound_bleed_ml_min(sev, DamageKind::Blunt, part);
        Known::Value(Some(w))
    }
    fn step_seconds(&self, _kind: SceneKind) -> f64 {
        self.round_s
    }
    fn duration_s(&self, key: &DurationKey, _sheet: &ActorSheet) -> Known<f64> {
        // \[NEW\] body timing of fight moves, s. // [unverified]
        let d = match key.as_str() {
            "strike" => 0.6,
            "shove" | "grab" => 1.0,
            "drag" | "step" | "run" | "swim" => 1.0,
            "bandage" => 30.0,
            "tourniquet" => 20.0,
            "signal" => 0.5,
            "stand" => 1.5,
            _ => self.round_s,
        };
        Known::Value(d)
    }
    fn drag_plan(&self, carriers: &[ActorSheet], load: &DragLoad, _env: &FightEnv) -> Known<DragResult> {
        let mut have = 0.0;
        for c in carriers {
            have += we_checks::contests::effective_force_n(&tryk!(actor_of(c)));
        }
        let weight = load.mass_kg * G - load.buoyancy_n.unwrap_or(0.0);
        let need = weight.max(0.0) * if load.medium == Medium::Water { 0.1 } else { DRAG_FRICTION };
        // \[NEW\] speed grows with spare force up to a walking 1.4 m/s. // [unverified]
        let speed = if have >= need && have > 0.0 { (0.5 + 0.9 * (1.0 - need / have)).min(1.4) } else { 0.0 };
        Known::Value(DragResult { speed_m_s: speed, force_n: have, need_n: need })
    }
    fn hold(&self, sheet: &ActorSheet, _what: &HoldWhat) -> Known<f64> {
        let a = tryk!(actor_of(sheet));
        // capacity.strength is grip / reference grip (41 kgf) with wounds and conditions applied.
        Known::Value(ca::capacities(&a).strength.max(0.0) * 41.0 * G)
    }
    fn env_advance(&self, sheet: &ActorSheet, place: &PlaceEnv, seconds: f64, _rng: Stream, effort_met: f64) -> Known<EnvStepResult> {
        use we_contracts::body::BodyEnvEvent;
        // A carried state that breaks its contract (not a number, out of its bounds) is not stepped from.
        if sheet.body.check().is_err() {
            return Known::Gap(Gap::new("fight.body_state").about(sheet.actor));
        }
        // Nor is one stepped in an environment that breaks its own.
        if place.body_env.check().is_err() {
            return Known::Gap(Gap::new("fight.body_env").about(sheet.actor));
        }
        let env = &place.body_env;
        let a = tryk!(actor_of(sheet), sheet.actor);
        let b = tryk!(cb::advance_bleeding(&a, seconds), sheet.actor);
        let dt = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        let mut out = sheet.clone();
        if !self.blood_elsewhere.contains(&sheet.actor) {
            out.blood_lost_l = b.blood_lost_l;
        }
        for w in &mut out.wounds {
            w.age_s += seconds;
        }
        let mut events = Vec::new();
        let ev = |kind: BodyEnvEventKind, at_s: f64| BodyEnvEvent { kind, cause: None, at_s };
        // A missing depth is unknown, not dry land: whatever hangs on it (immersion, a head under, the medium that
        // takes the heat) stays as the body brought it, and no event is told of it.
        let unknown = env.depth_m.is_none();
        let wet = env.in_water();
        let on_land = !unknown && !wet;
        let water_c = env.water_c;
        let fainted = place.statuses.contains(&FightStatus::Fainted) || has_cond(sheet, cond::FAINTED);
        // Blood loss puts a body out without a status or a condition: only the vital status tells of it.
        let unconscious = fainted
            || has_cond(sheet, cond::UNCONSCIOUS)
            || ca::vital_status(&a) == ca::VitalStatus::Unconscious;
        let was_under = place.statuses.contains(&FightStatus::Under);
        let body0 = sheet.body.clone();

        // ---- immersion: cold shock on entry, out_of_water on leaving, time in the water carried.
        let was_wet = body0.immersed_s.is_some();
        let before_s = body0.immersed_s.unwrap_or(0.0);
        let immersed_s = if wet { before_s + dt } else { before_s };
        if wet {
            if !was_wet && water_c.is_some_and(|c| c < COLD_SHOCK_C) {
                events.push(ev(BodyEnvEventKind::ColdShock, 0.0));
            }
            out.body.immersed_s = Some(immersed_s);
        } else if was_wet && on_land {
            out.body.immersed_s = None;
            out.body.hands_numb_at_s = None;
            events.push(ev(BodyEnvEventKind::OutOfWater, 0.0));
        }

        // ---- \[NEW\] hands numb: grip fails after a cold-water time that shortens with colder water.
        if let (true, Some(t)) = (wet, water_c) {
            if let Some(limit) = hands_numb_after_s(t) {
                if immersed_s >= limit && out.body.hands_numb_at_s.is_none() {
                    let at_s = (limit - before_s).clamp(0.0, dt);
                    out.body.hands_numb_at_s = Some(before_s + at_s);
                    events.push(ev(BodyEnvEventKind::HandsNumb, at_s));
                }
            }
        }

        // ---- \[NEW\] head under: the fight's Under, or an unconscious body whose head the water covers at
        // the posture of the place (the resolver gives an unconscious body as lying): it sinks face
        // down. The head comes up out of the water, when the water no longer covers an unconscious body, and
        // when a body that was unconscious under water is awake again in water it can stand in. A chosen dive
        // or a shove under is ended by the fight's moves only.
        let own_breath = !self.water_breath_elsewhere.contains(&sheet.actor);
        let covered = |posture: Posture| env.depth_m.is_some_and(|d| head_under_at(sheet, d, posture));
        let lying_under = own_breath && wet && unconscious && !was_under && covered(place.posture);
        if lying_under {
            events.push(ev(BodyEnvEventKind::Under, 0.0));
        }
        let head_free = if unconscious { !covered(place.posture) } else { body0.sank_unconscious && !covered(Posture::Stand) };
        let surfaced = was_under && (on_land || (wet && own_breath && head_free));
        if surfaced {
            events.push(ev(BodyEnvEventKind::Surfaced, 0.0));
        }

        // ---- \[NEW\] breath: held while the head is under, aspiration past the hold, faint, drown.
        // A body whose breath is owned elsewhere breathes no air under water either: only its clock is not ours.
        let submerged = if unknown { was_under } else { wet && !surfaced && (place.airway == Airway::Water || lying_under) };
        let head_under = own_breath && submerged;
        out.body.sank_unconscious = head_under && ((wet && unconscious) || body0.sank_unconscious);
        let choked = !head_under && place.airway == Airway::Compressed;
        // The second of this step at which the wait after a choke is over.
        let mut choke_over_s = None;
        if choked {
            // \[NEW\] asphyxia on land: no aspiration, a faint after CHOKE_FAINT_S, death after CHOKE_DEATH_S.
            // Past CHOKE_FAINT_S a body that is awake (another rule cleared its faint) goes out again at once.
            let held0 = body0.breath_held_s.unwrap_or(0.0);
            let held = held0 + dt;
            let cross = |at: f64| held0 < at && held >= at;
            if held >= CHOKE_FAINT_S && !unconscious {
                events.push(BodyEnvEvent { kind: BodyEnvEventKind::Faint, cause: cause_key("asphyxia"), at_s: (CHOKE_FAINT_S - held0).clamp(0.0, dt) });
            }
            if cross(CHOKE_DEATH_S) {
                events.push(BodyEnvEvent { kind: BodyEnvEventKind::Death, cause: cause_key("asphyxia"), at_s: (CHOKE_DEATH_S - held0).clamp(0.0, dt) });
            }
            out.body.breath_held_s = Some(held);
            // A body that had fainted before the choke (from shock) is choked out too: no shock save wakes it while
            // the neck is shut, and it comes to by the choke's own wait. A body out from blood loss alone has no
            // faint for that wait to end.
            if body0.choke_out_s.is_some() || (held >= CHOKE_FAINT_S && (fainted || !unconscious)) {
                out.body.choke_out_s = Some(0.0);
            }
        } else if let Some(since) = body0.choke_out_s {
            // The neck is free: a choked-out body comes to after CHOKE_WAKE_S of breathing air. Under
            // water it does not breathe, so the wait starts anew when the head is up.
            let since1 = since + dt;
            if !unconscious {
                out.body.choke_out_s = None;
            } else if submerged {
                out.body.choke_out_s = Some(0.0);
            } else if since1 >= CHOKE_WAKE_S {
                choke_over_s = Some((CHOKE_WAKE_S - since).clamp(0.0, dt));
                out.body.choke_out_s = None;
            } else {
                out.body.choke_out_s = Some(since1);
            }
        }
        if !head_under {
            out.body.aspirated = false;
            if !choked {
                out.body.breath_held_s = None;
            }
        } else if wet {
            let held0 = body0.breath_held_s.unwrap_or(0.0);
            let held = held0 + dt;
            let cold = water_c.is_some_and(|c| c < COLD_SHOCK_C) && immersed_s <= COLD_SHOCK_WINDOW_S;
            let cap = breath_hold_s(cold, effort_met, unconscious);
            // Effort, cold and a faint shorten the hold from one step to the next, so its lines can already be behind.
            if held >= cap && !body0.aspirated {
                events.push(ev(BodyEnvEventKind::Aspirate, (cap - held0).clamp(0.0, dt)));
                out.body.aspirated = true;
            }
            if held >= cap + HYPOXIC_FAINT_S && !unconscious {
                events.push(ev(BodyEnvEventKind::Faint, (cap + HYPOXIC_FAINT_S - held0).clamp(0.0, dt)));
            }
            if held >= cap + DROWN_AFTER_S {
                events.push(ev(BodyEnvEventKind::Drowned, (cap + DROWN_AFTER_S - held0).clamp(0.0, dt)));
            }
            out.body.breath_held_s = Some(held);
        }

        // ---- \[NEW\] heat load on land: needs air temperature and humidity (no rh = no warm-core branch).
        let normal = we_checks::cold::NORMAL_CORE_C;
        let core_in = body0.core_c.unwrap_or(normal);
        let mut heat_done = false;
        if let (true, Some(t), Some(rh)) = (on_land, env.air_c, env.rh) {
            let wind = env.wind_m_s.unwrap_or(0.0);
            let radiant = env.heat_w_m2.unwrap_or(0.0);
            let bsa = we_checks::body_ref::bsa_m2(&a.body);
            if let Some(hb) = heat_balance(effort_met, t, rh, wind, radiant, LAND_CLO, bsa) {
                if hb.storage > 0.0 || core_in > normal + 1e-6 {
                    heat_done = true;
                    let mass = a.body.mass_kg.max(1.0);
                    let d_c = hb.storage * bsa * dt / (mass * we_checks::cold::BODY_HEAT_J_KG_K);
                    // An overheated core cools to normal at most; a cold one warms from where it is.
                    let core = (core_in + d_c).max(core_in.min(normal));
                    let at = |line: f64| if d_c > 0.0 { ((line - core_in) / d_c * dt).clamp(0.0, dt) } else { dt };
                    let heat = |kind, line| BodyEnvEvent { kind, cause: cause_key("heatstroke"), at_s: at(line) };
                    if core_in < HEATSTROKE_C && core >= HEATSTROKE_C {
                        events.push(heat(BodyEnvEventKind::Heatstroke, HEATSTROKE_C));
                    }
                    if core_in < HEAT_FAINT_C && core >= HEAT_FAINT_C && !unconscious {
                        events.push(heat(BodyEnvEventKind::Faint, HEAT_FAINT_C));
                    }
                    if core_in < HEAT_DEATH_C && core >= HEAT_DEATH_C {
                        events.push(heat(BodyEnvEventKind::Death, HEAT_DEATH_C));
                    }
                    out.body.core_c = ((core - normal).abs() > 1e-6).then_some(core);
                }
            }
        }

        // ---- \[NEW\] carried cooling: core and shiver reserve composed step by step (p6 3.15).
        let medium_c = if wet { water_c } else { env.air_c.filter(|_| on_land) };
        if let (false, Some(t)) = (heat_done, medium_c) {
            let core0 = out.body.core_c.unwrap_or(normal);
            let reserve0 = out.body.shiver_reserve.unwrap_or(1.0);
            let hours = dt / 3600.0;
            let clo = if wet { 0.0 } else { LAND_CLO };
            let mut e = if wet {
                we_checks::cold::ColdExposure::water(t, clo, hours)
            } else {
                we_checks::cold::ColdExposure::air(t, env.wind_m_s.unwrap_or(0.0), clo, hours)
            };
            e.start_c = core0;
            e.reserve = reserve0;
            e.wet = !wet && was_wet;
            let cs = tryk!(we_checks::cold::cold_state(&a.body, &e, true), sheet.actor);
            let core = cs.core_c;
            let cold = |kind| BodyEnvEvent { kind, cause: cause_key("hypothermia"), at_s: dt };
            if core0 >= HYPOTHERMIA_C && core < HYPOTHERMIA_C {
                events.push(cold(BodyEnvEventKind::Hypothermia));
            }
            if core0 >= FAINT_CORE_C && core < FAINT_CORE_C && !unconscious {
                events.push(cold(BodyEnvEventKind::Faint));
            }
            if core0 >= DEATH_CORE_C && core < DEATH_CORE_C {
                events.push(cold(BodyEnvEventKind::Death));
            }
            // An overheated core is carried like a cold one: a mild medium does not reset it.
            out.body.core_c = ((core - normal).abs() > 1e-6).then_some(core);
            out.body.shiver_reserve = (cs.reserve < 1.0 - 1e-6).then_some(cs.reserve.clamp(0.0, 1.0));
        }

        // ---- \[NEW\] the wait after a choke is over: the body comes to, unless its core or its blood loss at the
        // end of the step keeps it out (or the loss killed it). Then the faint goes on under the core or the
        // blood-loss rule, with no choke clock.
        if let Some(at_s) = choke_over_s {
            if !core_keeps_out(&out.body) && ca::can_act(&tryk!(actor_of(&out), sheet.actor)) {
                events.push(ev(BodyEnvEventKind::Woke, at_s));
            }
        }
        events.sort_by(|x, y| x.at_s.total_cmp(&y.at_s));
        Known::Value(EnvStepResult { sheet: out, events })
    }
    fn water_at(&self, _env: &FightEnv, pos: Xy) -> Option<FightWater> {
        self.water
            .iter()
            .filter(|z| z.center.dist(pos) <= z.r_m + 1e-9 && z.depth_m > 0.0)
            .max_by(|x, y| x.depth_m.total_cmp(&y.depth_m))
            .map(|z| FightWater { depth_m: z.depth_m, flow_m_s: z.flow_m_s, undirected_ms: z.undirected_ms })
    }
    /// A gap: the kernel has no swim model. Whoever brings the water brings the swim speed of the body.
    fn swim_speed_m_s(&self, _sheet: &ActorSheet, _w: &FightWater) -> Known<f64> {
        Known::Gap(Gap::new("fight.swim_speed"))
    }
    fn head_under(&self, sheet: &ActorSheet, w: &FightWater, posture: Posture) -> Known<bool> {
        Known::Value(head_under_at(sheet, w.depth_m, posture))
    }
    fn move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> Known<f64> {
        let a = tryk!(actor_of(sheet));
        let v = cb::effective_speed(&a);
        Known::Value(match mode {
            MoveMode::Walk => v.min(1.4),
            MoveMode::Run => v * 0.6,
            MoveMode::Sprint => v,
        })
    }
    fn rel_angle(&self, arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw> {
        let (po, pt) = (arena.pos.get(&observer)?, arena.pos.get(&other)?);
        let f = arena.facing.get(&observer).copied().unwrap_or_else(|| we_core::units::Compass::new(0.0));
        let Some(b) = po.bearing_to(*pt) else { return Some(RelRaw::Front) };
        let d = b.diff(f);
        Some(if d.abs() <= 60.0 {
            RelRaw::Front
        } else if d.abs() <= 120.0 {
            if d > 0.0 { RelRaw::FlankR } else { RelRaw::FlankL }
        } else {
            RelRaw::Rear
        })
    }
    fn distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64> {
        Some(arena.pos.get(&a)?.dist(*arena.pos.get(&b)?))
    }
    /// \[NEW\] The creature rule (no mind traits at this layer; persons get the w2 3.11 rule from
    /// we-links): own wounds, allies down (prone, dead or unconscious by status, by condition or by the sheet's
    /// vital status, drowned, or fallen in this moment's events), being outnumbered; one composure save on 'rng'. // [unverified]
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent], rng: Stream) -> Known<MoraleResult> {
        let Some(s) = state.bodies.get(&actor) else { return Known::Value(MoraleResult { effect: FearState::Steady, until_s: None }) };
        let my = state.sides.get(&actor);
        let mut allies_down = 0.0;
        let (mut friends, mut foes) = (0.0f64, 0.0f64);
        let fell = fallen(events);
        for (b, sh) in &state.bodies {
            let gone = state.has_status(*b, FightStatus::Dead) || state.has_status(*b, FightStatus::Drowned);
            // A body out from cold, drowning or drink has the `unconscious` condition alone.
            let out = predicates::fainted(state, *b) || has_cond(sh, cond::UNCONSCIOUS);
            let mut down = gone || out || fell.contains(b) || predicates::prone(state, *b) || sh.wounds.iter().any(|w| w.severity >= 4);
            // The vital status builds a whole body, and only wounds and blood loss can lower it: asked last.
            if !down && (!sh.wounds.is_empty() || sh.blood_lost_l > 0.0) {
                down = match self.vital_status(sh) {
                    Known::Value(v) => matches!(v, VitalStatus::Dead | VitalStatus::Unconscious),
                    Known::Gap(g) => return Known::Gap(g.about(b)),
                };
            }
            if state.sides.get(b) == my {
                if *b != actor && down {
                    allies_down += 1.0;
                } else if !down {
                    friends += 1.0;
                }
            } else if !down && !state.has_status(*b, FightStatus::Fled) {
                foes += 1.0;
            }
        }
        let wounds: f64 = s.wounds.iter().map(|w| f64::from(w.severity)).sum();
        let intensity = (12.0 * wounds + 15.0 * allies_down + 10.0 * (foes - friends).max(0.0)).clamp(0.0, 100.0);
        if intensity <= 0.0 {
            return Known::Value(MoraleResult { effect: FearState::Steady, until_s: None });
        }
        let a = tryk!(actor_of(s), actor);
        let (sr, k) = src(rng);
        let r = tryk!(self.judge.save_fear(&a, intensity, &sr, &k), actor);
        let effect = match r.effect {
            SaveEffect::Panic => FearState::Panic,
            SaveEffect::Shaken => FearState::Shaken,
            _ => FearState::Steady,
        };
        let until = (effect == FearState::Panic).then_some(state.time_s + 2.0 * self.round_s);
        Known::Value(MoraleResult { effect, until_s: until })
    }
    /// The `species can run` and `can swim` needs of the move catalogue (s10 5.2) against the fighter's species
    /// card. The card already answers for the body's age. Without a card, or for a key outside the catalogue
    /// (the gate has its own reason for it), nothing is refused.
    fn species_can(&self, info: &CombatantInfo, action: &MoveKey, _age_years: f64) -> (bool, Option<we_contracts::actions::CodeKey>) {
        let (Some(card), Some(k)) = (info.species_card, crate::catalog::MoveKind::of(action)) else { return (true, None) };
        let needs = k.entry().needs;
        let why = if needs.run && !card.run {
            "species.cannot_run"
        } else if needs.can_swim && !card.swim {
            "species.cannot_swim"
        } else {
            return (true, None);
        };
        (false, Some(we_contracts::actions::CodeKey::new(why).expect("valid")))
    }
    /// All the natural weapons, or none: a list cannot say that one of them has no record. For an empty answer
    /// the caller asks `weapon` for each key, and that gives the gap.
    fn natural_weapons(&self, info: &CombatantInfo, _sheet: &ActorSheet) -> Vec<WeaponRecord> {
        info.natural_weapons.iter().map(|k| self.weapon(k).value()).collect::<Option<Vec<_>>>().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::codes::Code;
    use crate::ctx::{Cx, FightCtx};
    use crate::ops::ck;
    use crate::resolve::{resolve_moment, MomentResult};
    use crate::stub::{fight_state, sheet};
    use we_contracts::actions::TargetRef;
    use we_contracts::body::BodyEnv;
    use we_contracts::keys::{SideId, SpeciesId, ZoneId};
    use we_core::id::{PersonId, WorldSeed};

    const HALF_M: f64 = 0.5;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn rng() -> Stream {
        Stream::root(WorldSeed(1))
    }
    fn water(depth_m: f64) -> BodyEnv {
        BodyEnv { water_c: Some(20.0), depth_m: Some(depth_m), ..BodyEnv::default() }
    }
    fn place(env: BodyEnv, statuses: &[FightStatus], posture: Posture, airway: Airway) -> PlaceEnv {
        PlaceEnv { body_env: env, statuses: statuses.iter().copied().collect(), posture, airway }
    }
    fn advance(k: &KernelPorts, s: &ActorSheet, pl: &PlaceEnv) -> EnvStepResult {
        k.env_advance(s, pl, 3.0, rng(), 1.0).value().expect("a value")
    }
    fn saw(r: &EnvStepResult, k: BodyEnvEventKind) -> bool {
        r.events.iter().any(|e| e.kind == k)
    }
    /// Fighters on a line, 20 m apart, each on the side given.
    fn state(sides: &[(u64, u64)]) -> FightState {
        let rows: Vec<_> = sides.iter().enumerate().map(|(i, (n, side))| (p(*n), Xy::new(20.0 * i as f64, 0.0), SideId(*side))).collect();
        let mut st = fight_state(&rows);
        st.env.body.water_c = Some(20.0);
        st
    }
    fn faint(st: &mut FightState, a: ActorId) {
        st.status.entry(a).or_default().insert(FightStatus::Fainted);
        let b = st.bodies.get_mut(&a).unwrap();
        for k in [cond::FAINTED, cond::PRONE] {
            b.conditions.insert(ck(k), SheetCondition { level: 1, until_s: None });
        }
    }
    /// Clears the faint as the shock phase and we-world's sync do; the body stays prone.
    fn wake(st: &mut FightState, a: ActorId) {
        st.status.entry(a).or_default().remove(&FightStatus::Fainted);
        st.bodies.get_mut(&a).unwrap().conditions.remove(&ck(cond::FAINTED));
    }
    /// One moment in which nobody moves but a holder who keeps the hold on a captive, if given.
    fn resolved(st: &FightState, keep: Option<(ActorId, ActorId)>, k: &KernelPorts) -> MomentResult {
        let moves = keep.into_iter().map(|(h, c)| (h, Move { actor: h, key: MoveKind::Keep.move_key(), target: Some(TargetRef::Actor(c)), target_kind: TargetKind::Enemy })).collect();
        resolve_moment(st, &moves, &FightCtx::new(Stream::root(WorldSeed(7)), 3.0), k).expect("resolves")
    }
    fn moment(st: &FightState, k: &KernelPorts) -> FightState {
        resolved(st, None, k).state
    }
    fn has(events: &[FightEvent], code: Code, a: ActorId) -> bool {
        events.iter().any(|e| e.code.as_str() == code.key() && e.actor == Some(a))
    }
    fn cause(events: &[FightEvent], code: Code, a: ActorId) -> Option<serde_json::Value> {
        events.iter().find(|e| e.code.as_str() == code.key() && e.actor == Some(a)).map(|e| e.data.get()["cause"].clone())
    }

    /// REQ-BODY-10: the bare kernel port has the body's aid rule, the only one there is: the factor of severity
    /// and degree on the worst bleeder alone, after a failed check too, and a tourniquet on one limb only.
    #[test]
    fn the_kernel_aid_is_the_aid_rule_of_the_body() {
        let k = KernelPorts::new();
        let wound = |id: u64, part: BodyPart, severity: u8, bleed: f64| {
            let mut w = Wound::new(WoundId(id), Some(part), WoundKind::Cut, severity, Instant::at_minute(0));
            w.bleed_ml_min = bleed;
            w
        };
        let mut helper = sheet(p(1));
        helper.skills.insert(SkillId::SURGERY, 50);
        let mut patient = sheet(p(2));
        patient.wounds = vec![wound(1, BodyPart::Chest, 3, 80.0), wound(2, BodyPart::LeftArm, 3, 40.0), wound(3, BodyPart::LeftArm, 2, 10.0)];
        let (mut held, mut failed) = (0, 0);
        for i in 0..100 {
            let r = k.aid(&helper, &patient, AidKind::Bandage, Stream::root(WorldSeed(i))).value().expect("a value");
            let degree = r.degree.expect("a bandage is a check");
            assert_eq!(r.done, degree.is_success());
            assert_eq!(r.sheet.wounds[0].bleed_ml_min, 80.0 * cb::bandage_bleed_factor(3, degree), "{degree:?}");
            assert_eq!(r.sheet.wounds[0].treated, Treatment::Dressing);
            assert_eq!(r.sheet.wounds[1..], patient.wounds[1..], "only the worst bleeder");
            if r.done { held += 1 } else { failed += 1 }
        }
        assert!(held > 0 && failed > 0, "{held} held, {failed} failed");
        let r = k.aid(&helper, &patient, AidKind::Tourniquet, rng()).value().expect("a value");
        assert_eq!((r.done, r.degree), (true, None), "a tourniquet needs no check");
        assert_eq!(r.sheet.wounds[0], patient.wounds[0], "the chest takes no tourniquet");
        assert!(r.sheet.wounds[1..].iter().all(|w| w.tourniquet_s == Some(0.0) && w.bleed_ml_min == 0.0));
        let r = k.aid(&helper, &patient, AidKind::Press, rng()).value().expect("a value");
        assert_eq!(r.sheet.wounds[0].bleed_ml_min, 80.0 * cb::PRESS_FACTOR);
        assert_eq!(r.sheet.wounds[1..], patient.wounds[1..]);
        // Nothing to treat, and a helper who is out: refused, the sheet as it was.
        patient.wounds.truncate(1);
        let r = k.aid(&helper, &patient, AidKind::Tourniquet, rng()).value().expect("a value");
        assert_eq!((r.done, &r.sheet), (false, &patient));
        helper.conditions.insert(ck(cond::UNCONSCIOUS), SheetCondition { level: 1, until_s: None });
        let r = k.aid(&helper, &patient, AidKind::Bandage, rng()).value().expect("a value");
        assert_eq!((r.done, r.degree, &r.sheet), (false, None, &patient));
    }

    #[test]
    fn a_woken_body_lifts_its_head_out_of_shallow_water() {
        let mapped = KernelPorts::new().with_water(WaterZone { center: Xy::new(0.0, 0.0), r_m: 2.0, depth_m: HALF_M, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
        let mut whole = state(&[(1, 1), (2, 2)]);
        whole.env.body.depth_m = Some(HALF_M);
        for (k, mut st) in [(mapped, state(&[(1, 1), (2, 2)])), (KernelPorts::new(), whole)] {
            faint(&mut st, p(1));
            let mut st = moment(&st, &k);
            assert!(st.has_status(p(1), FightStatus::Under));
            assert_eq!(st.bodies[&p(1)].body.breath_held_s, Some(3.0));
            wake(&mut st, p(1));
            let st = moment(&st, &k);
            assert!(!st.has_status(p(1), FightStatus::Under), "awake in 0.5 m: the head is up");
            assert!(st.bodies[&p(1)].body.breath_held_s.is_none() && !st.bodies[&p(1)].body.sank_unconscious);
        }
    }

    #[test]
    fn only_a_faint_under_water_ends_by_waking() {
        let k = KernelPorts::new();
        // a chosen dive in the same water stays under: only a move ends it
        let under = |d: f64| place(water(d), &[FightStatus::Under], Posture::Stand, Airway::Water);
        let r = advance(&k, &sheet(p(1)), &under(HALF_M));
        assert!(!saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s == Some(3.0));
        // a woken body in water over its head stays under too, until the water lets it stand
        let r = advance(&k, &sheet(p(1)), &place(water(2.5), &[FightStatus::Fainted], Posture::LieDown, Airway::Open));
        assert!(saw(&r, BodyEnvEventKind::Under) && r.sheet.body.sank_unconscious);
        let r = advance(&k, &r.sheet, &under(2.5));
        assert!(!saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s == Some(6.0));
        let r = advance(&k, &r.sheet, &under(HALF_M));
        assert!(saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s.is_none());
    }

    #[test]
    fn a_fainted_body_moved_to_ankle_deep_water_surfaces() {
        let zone = |x: f64, depth_m: f64| WaterZone { center: Xy::new(x, 0.0), r_m: 2.0, depth_m, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None };
        let k = KernelPorts::new().with_water(zone(0.0, HALF_M)).with_water(zone(10.0, 0.1));
        let mut st = state(&[(1, 1), (2, 2)]);
        faint(&mut st, p(1));
        let mut st = moment(&st, &k);
        assert!(st.has_status(p(1), FightStatus::Under));
        st.arena.pos.insert(p(1), Xy::new(10.0, 0.0));
        let st = moment(&st, &k);
        assert!(st.has_status(p(1), FightStatus::Fainted) && !st.has_status(p(1), FightStatus::Under));
        assert!(st.bodies[&p(1)].body.breath_held_s.is_none());
    }

    #[test]
    fn a_body_out_from_blood_loss_sinks_and_holds_no_breath() {
        let k = KernelPorts::new();
        let bled = |share: f64| {
            let mut s = sheet(p(1));
            s.blood_lost_l = share * we_checks::body_ref::blood_volume_l(&actor_of(&s).unwrap().body);
            s
        };
        assert_eq!(k.vital_status(&bled(0.42)).value(), Some(VitalStatus::Unconscious));
        // no Fainted status and no condition: the blood loss alone
        let afloat = place(water(2.0), &[], Posture::LieDown, Airway::Open);
        let r = advance(&k, &bled(0.42), &afloat);
        assert!(saw(&r, BodyEnvEventKind::Under) && saw(&r, BodyEnvEventKind::Aspirate), "{:?}", r.events);
        assert!(r.sheet.body.sank_unconscious && r.sheet.body.breath_held_s == Some(3.0));
        // in shock but awake he keeps his head up
        let r = advance(&k, &bled(0.3), &afloat);
        assert!(!saw(&r, BodyEnvEventKind::Under) && r.sheet.body.breath_held_s.is_none());
        // already under: the hold is 0 s, not the 60 s of a diver
        let under = place(water(2.0), &[FightStatus::Under], Posture::LieDown, Airway::Water);
        assert!(saw(&advance(&k, &bled(0.42), &under), BodyEnvEventKind::Aspirate));
        assert!(!saw(&advance(&k, &bled(0.3), &under), BodyEnvEventKind::Aspirate));
    }

    #[test]
    fn the_posture_of_the_place_decides_whether_the_water_covers_the_face() {
        let k = KernelPorts::new();
        let out = |posture: Posture| advance(&k, &sheet(p(1)), &place(water(0.6), &[FightStatus::Fainted], posture, Airway::Open));
        assert!(saw(&out(Posture::LieDown), BodyEnvEventKind::Under));
        let upright = out(Posture::Stand);
        assert!(!saw(&upright, BodyEnvEventKind::Under) && upright.sheet.body.breath_held_s.is_none());
    }

    #[test]
    fn an_empty_shivering_reserve_cools_faster() {
        let k = KernelPorts::new();
        let icy = place(BodyEnv { water_c: Some(2.0), depth_m: Some(1.0), ..BodyEnv::default() }, &[], Posture::Stand, Airway::Open);
        let core = |reserve: f64| {
            let mut s = sheet(p(1));
            s.body.shiver_reserve = Some(reserve);
            let out = k.env_advance(&s, &icy, 1800.0, rng(), 1.0).value().expect("a value").sheet.body;
            assert!(out.shiver_reserve.is_some_and(|r| r <= reserve && (reserve == 0.0 || r < reserve)), "{out:?}");
            out.core_c.expect("a cooled core")
        };
        let (full, empty) = (core(1.0), core(0.0));
        assert!(empty < full - 0.1, "empty {empty} vs full {full}");
    }

    #[test]
    fn a_body_that_breathes_elsewhere_is_not_drowned_by_the_fight() {
        let water_kinds = [BodyEnvEventKind::Under, BodyEnvEventKind::Aspirate, BodyEnvEventKind::Faint, BodyEnvEventKind::Drowned];
        // (statuses, airway): floating unconscious with the head above, and held under while awake
        for (st, airway) in [(FightStatus::Fainted, Airway::Open), (FightStatus::Under, Airway::Water)] {
            let pl = place(water(2.5), &[st], Posture::LieDown, airway);
            let run = |k: &KernelPorts| {
                let (mut s, mut kinds) = (sheet(p(1)), Vec::new());
                for _ in 0..100 {
                    let r = advance(k, &s, &pl);
                    kinds.extend(r.events.iter().map(|e| e.kind));
                    s = r.sheet;
                }
                (s, kinds)
            };
            let (s, kinds) = run(&KernelPorts::new().with_water_breath_elsewhere(p(1)));
            assert!(!kinds.iter().any(|k| water_kinds.contains(k)), "{kinds:?}");
            assert!(s.body.breath_held_s.is_none() && s.body.immersed_s.is_some());
            // the kernel's own clock still drowns a fighter without another body
            let (_, kinds) = run(&KernelPorts::new().with_water_breath_elsewhere(p(2)));
            assert!(kinds.contains(&BodyEnvEventKind::Drowned));
        }
    }

    fn wkey(name: &str) -> WeaponKey {
        WeaponKey::new(name).unwrap()
    }
    /// A blow of fighter 1 at fighter 2, always from the same stream.
    fn blow(k: &KernelPorts, weapon: &str, armor: Vec<WeaponKey>) -> Known<StrikeResult> {
        let spec = StrikeSpec { weapon: wkey(weapon), defense: None, anticipated: false, advantage: 0, disadvantage: 0, defense_disadvantage: 0, armor, distance_m: 1.0 };
        let env = FightEnv { lux: 500.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None };
        k.strike_wound(&sheet(p(1)), &sheet(p(2)), &spec, rng(), &env)
    }

    #[test]
    fn an_unknown_armour_row_is_a_gap() {
        let k = KernelPorts::new();
        assert!(matches!(blow(&k, "sword", vec![wkey("mail")]), Known::Value(_)));
        assert!(matches!(blow(&KernelPorts::new(), "sword", vec![wkey("no_such_armour")]), Known::Gap(_)));
    }

    #[test]
    fn another_record_under_a_logged_attack_id_is_a_gap() {
        assert!(blow(&KernelPorts::new(), "club", vec![]).is_known(), "alone the club strikes");
        let k = KernelPorts::new();
        let first = blow(&k, "sword", vec![]);
        assert!(first.is_known());
        // the same stream and the same two fighters give the same attack id, but another weapon
        assert_eq!(blow(&k, "club", vec![]), Known::Gap(gap_of(we_checks::CheckError::Mismatch("attack id"))));
        // the refusal leaves the first record in place and the ledger usable
        assert_eq!(blow(&k, "sword", vec![]), first);
        let ledger = k.take_attacks();
        assert_eq!(ledger.iter().map(|r| r.weapon()).collect::<Vec<_>>(), ["sword"]);
    }

    #[test]
    fn a_catalogue_weapon_without_a_valid_key_is_a_gap_and_no_fist() {
        let mut k = KernelPorts::new();
        let mut bad = k.catalog.weapon("club").unwrap().clone();
        bad.name = "Bad Club!".to_string();
        k.catalog.weapons.insert("bad_club".to_string(), bad);
        assert_eq!(k.weapon(&wkey("bad_club")), Known::Gap(Gap::new("fight.weapon_key").about("Bad Club!")));
        // a beast's weapons are given whole or not at all, never one short
        let mut info = state(&[(1, 1)]).info[&p(1)].clone();
        info.natural_weapons = vec![wkey("club"), wkey("knife")];
        let keys = |info: &CombatantInfo| k.natural_weapons(info, &sheet(p(1))).into_iter().map(|w| w.key).collect::<Vec<_>>();
        assert_eq!(keys(&info), info.natural_weapons);
        for unusable in ["bad_club", "no_such_weapon"] {
            info.natural_weapons = vec![wkey("club"), wkey(unusable)];
            assert!(keys(&info).is_empty(), "{unusable}");
        }
    }

    /// REQ-FIGHT-2: the species card takes the moves a body cannot do off its menu, and says why.
    #[test]
    fn the_species_card_shapes_the_option_menu() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx { p: &k, ctx: &ctx, m: 0 };
        let mut st = state(&[(1, 1), (2, 2)]);
        st.env.body.depth_m = Some(1.5);
        // a free place to swim to
        st.arena.places.insert(ZoneId(1), FightPlace { pos: Xy::new(0.0, 30.0), r_m: 1.0, kind: FightPlaceKind::Ground, beyond: None, drop_m: None, line: None, line_side: None, surface: None });
        let moves = [MoveKind::Flee, MoveKind::Swim, MoveKind::Float, MoveKind::Dive, MoveKind::Hold];
        let (run, swim) = (Some("species.cannot_run"), Some("species.cannot_swim"));
        for (card, refusals) in [
            (None, [None; 5]),
            (Some(SpeciesCard { run: true, swim: true }), [None; 5]),
            (Some(SpeciesCard { run: false, swim: true }), [run, None, None, None, None]),
            (Some(SpeciesCard { run: true, swim: false }), [None, swim, swim, swim, None]),
        ] {
            let info = st.info.get_mut(&p(1)).unwrap();
            (info.kind, info.species, info.species_card) = (CombatantKind::Beast, Some(SpeciesId(9)), card);
            let info = info.clone();
            let menu: Vec<MoveKind> = crate::options::options(&cx, &st, p(1)).into_iter().map(|o| o.key).collect();
            for (m, why) in moves.into_iter().zip(refusals) {
                assert_eq!(menu.contains(&m), why.is_none(), "{card:?} {m:?}");
                let (can, code) = k.species_can(&info, &m.move_key(), 5.0);
                assert_eq!((can, code.as_ref().map(|c| c.as_str())), (why.is_none(), why), "{card:?} {m:?}");
            }
        }
    }

    #[test]
    fn a_choke_puts_a_woken_captive_out_again() {
        let k = KernelPorts::new();
        let land = BodyEnv { air_c: Some(20.0), depth_m: Some(0.0), ..BodyEnv::default() };
        let mut s = sheet(p(1));
        let awake = place(land.clone(), &[], Posture::LieDown, Airway::Compressed);
        for _ in 0..5 {
            s = advance(&k, &s, &awake).sheet;
        }
        assert_eq!(s.body.choke_out_s, Some(0.0), "out at 15 s");
        let out = place(land, &[FightStatus::Fainted], Posture::LieDown, Airway::Compressed);
        let r = advance(&k, &s, &out);
        assert!(!saw(&r, BodyEnvEventKind::Faint), "already out");
        // the faint was cleared while the neck stays compressed
        let r = advance(&k, &r.sheet, &awake);
        let e = r.events.iter().find(|e| e.kind == BodyEnvEventKind::Faint).expect("out again");
        assert_eq!((e.cause.as_ref().map(|c| c.as_str()), e.at_s), (Some("asphyxia"), 0.0));
    }

    #[test]
    fn a_choked_out_corpse_is_not_stepped_and_never_wakes() {
        let k = KernelPorts::new();
        let woke = |st: &FightState| {
            let mut st = st.clone();
            let woke = (0..10).any(|_| {
                let r = resolved(&st, None, &k);
                st = r.state;
                has(&r.events, Code::Woke, p(1))
            });
            (woke, st.bodies[&p(1)].clone())
        };
        let mut st = state(&[(1, 1), (2, 2)]);
        faint(&mut st, p(1));
        st.bodies.get_mut(&p(1)).unwrap().body.choke_out_s = Some(0.0);
        assert!(woke(&st).0, "alive it comes to");
        st.status.entry(p(1)).or_default().extend([FightStatus::Dead, FightStatus::Out]);
        assert_eq!(woke(&st), (false, st.bodies[&p(1)].clone()));
    }

    #[test]
    fn a_choke_past_its_faint_time_keeps_a_captive_out_who_fainted_from_shock() {
        let k = KernelPorts::new();
        let mut st = state(&[(1, 1), (2, 2)]);
        st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
        faint(&mut st, p(1));
        st.grabbed.insert(p(2), Grab { target: p(1), what: GrabWhat::Body, item: None });
        // out from shock before the choke: no choke faint was ever reported
        st.bodies.get_mut(&p(1)).unwrap().body.breath_held_s = Some(20.0);
        let mut r = resolved(&st, Some((p(2), p(1))), &k);
        assert!(has(&r.events, Code::Choked, p(2)) && !has(&r.events, Code::Fainted, p(1)), "{:?}", r.events);
        assert_eq!(r.state.bodies[&p(1)].body.choke_out_s, Some(0.0));
        // a trace of blood loss calls for a shock save, which holds
        r.state.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.01;
        let r = resolved(&r.state, Some((p(2), p(1))), &k);
        assert!(has(&r.events, Code::Choked, p(2)) && !has(&r.events, Code::Shock, p(1)), "{:?}", r.events);
        assert!(r.state.has_status(p(1), FightStatus::Fainted));
    }

    #[test]
    fn the_choke_clock_starts_only_for_a_faint() {
        let k = KernelPorts::new();
        let clock = |blood_share: f64, held: f64, statuses: &[FightStatus]| {
            let mut s = sheet(p(1));
            s.blood_lost_l = blood_share * we_checks::body_ref::blood_volume_l(&actor_of(&s).unwrap().body);
            s.body.breath_held_s = Some(held);
            advance(&k, &s, &place(BodyEnv::default(), statuses, Posture::LieDown, Airway::Compressed)).sheet.body.choke_out_s
        };
        assert_eq!(clock(0.0, 20.0, &[FightStatus::Fainted]), Some(0.0));
        assert_eq!(clock(0.0, 9.0, &[FightStatus::Fainted]), None, "12 s are too short");
        // out from blood loss alone: there is no faint that a `woke` could end
        assert_eq!(clock(0.42, 20.0, &[]), None);
    }

    #[test]
    fn a_cold_core_warms_from_where_it_is() {
        let k = KernelPorts::new();
        let mild = BodyEnv { air_c: Some(25.0), rh: Some(0.5), depth_m: Some(0.0), ..BodyEnv::default() };
        let mut s = sheet(p(1));
        let bsa = we_checks::body_ref::bsa_m2(&actor_of(&s).unwrap().body);
        assert!(heat_balance(3.0, 25.0, 0.5, 0.0, 0.0, LAND_CLO, bsa).unwrap().storage > 0.0, "the heat branch runs");
        s.body.core_c = Some(30.0);
        let pl = place(mild, &[], Posture::Stand, Airway::Open);
        let core = k.env_advance(&s, &pl, 3.0, rng(), 3.0).value().expect("a value").sheet.body.core_c.expect("still cold");
        assert!(core > 30.0 && core < 30.01, "{core}");
    }

    /// Air that takes heat fast; no humidity, so only the cold branch runs.
    fn arctic() -> BodyEnv {
        BodyEnv { air_c: Some(-40.0), wind_m_s: Some(10.0), depth_m: Some(0.0), ..BodyEnv::default() }
    }

    #[test]
    fn a_held_shock_save_does_not_wake_a_body_that_fainted_from_cold() {
        let k = KernelPorts::new();
        let mut st = state(&[(1, 1), (2, 2)]);
        st.env.body = arctic();
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.body.core_c = Some(FAINT_CORE_C + 0.001);
        // a trace of blood loss calls for a shock save every moment, which holds
        s.blood_lost_l = 0.01;
        let mut r = resolved(&st, None, &k);
        assert_eq!(cause(&r.events, Code::Fainted, p(1)), Some(serde_json::json!("hypothermia")), "{:?}", r.events);
        for _ in 0..3 {
            r = resolved(&r.state, None, &k);
            assert!(r.state.has_status(p(1), FightStatus::Fainted) && !has(&r.events, Code::Shock, p(1)), "{:?}", r.events);
        }
    }

    #[test]
    fn an_overheated_core_stays_hot_in_a_mild_medium() {
        let k = KernelPorts::new();
        let bath = BodyEnv { water_c: Some(35.0), depth_m: Some(1.0), ..BodyEnv::default() };
        // no humidity: the heat branch does not run on land either
        let land = BodyEnv { air_c: Some(20.0), depth_m: Some(0.0), ..BodyEnv::default() };
        for env in [bath, land] {
            let mut s = sheet(p(1));
            s.body.core_c = Some(41.5);
            let out = advance(&k, &s, &place(env, &[FightStatus::Fainted], Posture::Stand, Airway::Open)).sheet.body;
            assert!(out.core_c.is_some_and(|c| (c - 41.5).abs() < 0.01), "{out:?}");
            assert!(out.shiver_reserve.is_none(), "a full reserve is the resting value: {out:?}");
        }
    }

    #[test]
    fn effort_that_shortens_the_hold_past_the_faint_line_faints_at_once() {
        let k = KernelPorts::new();
        let mut s = sheet(p(1));
        s.body.immersed_s = Some(75.0);
        s.body.breath_held_s = Some(75.0);
        let step = |s: &ActorSheet, statuses: &[FightStatus], met: f64| k.env_advance(s, &place(water(2.5), statuses, Posture::Stand, Airway::Water), 3.0, rng(), met).value().expect("a value");
        // at rest the hold is 60 s and the faint comes at 90 s; hard effort makes that 30 s and 60 s
        assert!(!saw(&step(&s, &[FightStatus::Under], 1.0), BodyEnvEventKind::Faint));
        let r = step(&s, &[FightStatus::Under], 8.0);
        let e = r.events.iter().find(|e| e.kind == BodyEnvEventKind::Faint).expect("faints");
        assert_eq!(e.at_s, 0.0);
        assert!(!saw(&step(&r.sheet, &[FightStatus::Under, FightStatus::Fainted], 8.0), BodyEnvEventKind::Faint), "already out");
    }

    #[test]
    fn a_released_choke_does_not_wake_a_body_whose_core_keeps_it_out() {
        let k = KernelPorts::new();
        for (core, wakes) in [(29.0, false), (41.5, false), (36.0, true)] {
            let mut st = state(&[(1, 1), (2, 2)]);
            st.env.body.air_c = Some(20.0);
            st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
            faint(&mut st, p(1));
            st.grabbed.insert(p(2), Grab { target: p(1), what: GrabWhat::Body, item: None });
            let b = &mut st.bodies.get_mut(&p(1)).unwrap().body;
            b.core_c = Some(core);
            b.breath_held_s = Some(12.0);
            let mut st = resolved(&st, Some((p(2), p(1))), &k).state;
            assert_eq!(st.bodies[&p(1)].body.choke_out_s, Some(0.0), "core {core}: choked for 15 s");
            st.grabbed.clear();
            let mut woke = false;
            for _ in 0..8 {
                let r = resolved(&st, None, &k);
                woke |= has(&r.events, Code::Woke, p(1));
                st = r.state;
            }
            assert_eq!((woke, st.has_status(p(1), FightStatus::Fainted)), (wakes, !wakes), "core {core}");
            assert!(st.bodies[&p(1)].body.choke_out_s.is_none(), "core {core}: the wait is over");
        }
    }

    #[test]
    fn a_released_choke_does_not_wake_a_body_whose_blood_loss_keeps_it_out() {
        let k = KernelPorts::new();
        for (share, wakes) in [(0.42, false), (0.02, true)] {
            let mut st = state(&[(1, 1), (2, 2)]);
            st.env.body.air_c = Some(20.0);
            st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
            faint(&mut st, p(1));
            st.grabbed.insert(p(2), Grab { target: p(1), what: GrabWhat::Body, item: None });
            let s = st.bodies.get_mut(&p(1)).unwrap();
            s.blood_lost_l = share * we_checks::body_ref::blood_volume_l(&actor_of(s).unwrap().body);
            s.body.breath_held_s = Some(12.0);
            let mut st = resolved(&st, Some((p(2), p(1))), &k).state;
            assert_eq!(st.bodies[&p(1)].body.choke_out_s, Some(0.0), "share {share}: choked for 15 s");
            st.grabbed.clear();
            let mut woke = false;
            for _ in 0..8 {
                let r = resolved(&st, None, &k);
                woke |= has(&r.events, Code::Woke, p(1));
                st = r.state;
            }
            assert_eq!((woke, st.has_status(p(1), FightStatus::Fainted)), (wakes, !wakes), "share {share}");
            assert!(st.bodies[&p(1)].body.choke_out_s.is_none(), "share {share}: the wait is over");
        }
    }

    #[test]
    fn a_death_from_cold_tells_its_cause() {
        let mut st = state(&[(1, 1), (2, 2)]);
        st.env.body = arctic();
        faint(&mut st, p(1));
        st.bodies.get_mut(&p(1)).unwrap().body.core_c = Some(DEATH_CORE_C + 0.001);
        let r = resolved(&st, None, &KernelPorts::new());
        assert_eq!(cause(&r.events, Code::Died, p(1)), Some(serde_json::json!("hypothermia")), "{:?}", r.events);
        assert!(r.state.has_status(p(1), FightStatus::Dead));
    }

    #[test]
    fn a_broken_body_state_is_a_gap() {
        let k = KernelPorts::new();
        let icy = BodyEnv { water_c: Some(2.0), depth_m: Some(1.0), ..BodyEnv::default() };
        let warm = BodyEnv { air_c: Some(45.0), rh: Some(0.6), depth_m: Some(0.0), ..BodyEnv::default() };
        for env in [icy, warm] {
            let step = |body: BodyState| k.env_advance(&ActorSheet { body, ..sheet(p(1)) }, &place(env.clone(), &[], Posture::Stand, Airway::Open), 3.0, rng(), 1.0);
            assert!(step(BodyState::default()).is_known());
            for body in [
                BodyState { core_c: Some(f64::NAN), ..BodyState::default() },
                BodyState { shiver_reserve: Some(f64::NAN), ..BodyState::default() },
                BodyState { shiver_reserve: Some(2.0), ..BodyState::default() },
            ] {
                assert_eq!(step(body.clone()), Known::Gap(Gap::new("fight.body_state").about(p(1))), "{body:?}");
            }
        }
    }

    #[test]
    fn a_broken_body_environment_is_a_gap() {
        let k = KernelPorts::new();
        let good = BodyEnv { air_c: Some(35.0), rh: Some(0.4), depth_m: Some(0.0), flow_ms: Some(0.0), wind_m_s: Some(1.0), ..BodyEnv::default() };
        let step = |env: BodyEnv| k.env_advance(&sheet(p(1)), &place(env, &[], Posture::Stand, Airway::Open), 3.0, rng(), 1.0);
        assert!(step(good.clone()).is_known());
        for env in [
            BodyEnv { rh: Some(40.0), ..good.clone() },
            BodyEnv { depth_m: Some(f64::NAN), ..good.clone() },
            BodyEnv { flow_ms: Some(-2.0), ..good.clone() },
            BodyEnv { wind_m_s: Some(-1.0), ..good.clone() },
        ] {
            assert_eq!(step(env.clone()), Known::Gap(Gap::new("fight.body_env").about(p(1))), "{env:?}");
        }
    }

    #[test]
    fn an_unknown_depth_is_not_dry_land() {
        let k = KernelPorts::new();
        let unknown = BodyEnv { air_c: Some(-20.0), water_c: Some(2.0), ..BodyEnv::default() };
        let mut s = sheet(p(1));
        s.body = BodyState { core_c: Some(36.0), immersed_s: Some(500.0), breath_held_s: Some(12.0), hands_numb_at_s: Some(420.0), sank_unconscious: true, ..BodyState::default() };
        // under, awake and fainted, and in the water with the head up: nothing is told and nothing is lost
        for statuses in [&[FightStatus::Under][..], &[FightStatus::Under, FightStatus::Fainted][..]] {
            let r = advance(&k, &s, &place(unknown.clone(), statuses, Posture::LieDown, Airway::Water));
            assert!(r.events.is_empty(), "{:?}", r.events);
            assert_eq!(r.sheet.body, s.body);
        }
        let r = advance(&k, &s, &place(unknown.clone(), &[], Posture::Stand, Airway::Open));
        assert!(r.events.is_empty(), "{:?}", r.events);
        assert_eq!((r.sheet.body.immersed_s, r.sheet.body.hands_numb_at_s), (Some(500.0), Some(420.0)));
        assert!(r.sheet.body.breath_held_s.is_none(), "the head is up: it breathes");
        // a depth of 0 is dry land
        let dry = BodyEnv { depth_m: Some(0.0), ..unknown };
        let r = advance(&k, &s, &place(dry, &[FightStatus::Under], Posture::LieDown, Airway::Open));
        assert!(saw(&r, BodyEnvEventKind::OutOfWater) && saw(&r, BodyEnvEventKind::Surfaced), "{:?}", r.events);
        assert!(r.sheet.body.immersed_s.is_none() && r.sheet.body.breath_held_s.is_none());
    }

    #[test]
    fn a_hold_that_shortens_below_the_breath_already_held_still_ends_in_water_breathed_in() {
        let k = KernelPorts::new();
        let step = |s: &ActorSheet, statuses: &[FightStatus], met: f64| k.env_advance(s, &place(water(2.5), statuses, Posture::Stand, Airway::Water), 3.0, rng(), met).value().expect("a value");
        let mut s = sheet(p(1));
        s.body.immersed_s = Some(40.0);
        s.body.breath_held_s = Some(40.0);
        let r = step(&s, &[FightStatus::Under], 1.0);
        assert!(!saw(&r, BodyEnvEventKind::Aspirate) && !r.sheet.body.aspirated, "43 s of 60 s");
        // hard effort makes the hold 30 s, a faint makes it 0 s: both are behind already
        for (statuses, met) in [(&[FightStatus::Under][..], 8.0), (&[FightStatus::Under, FightStatus::Fainted][..], 1.0)] {
            let r = step(&s, statuses, met);
            let e = r.events.iter().find(|e| e.kind == BodyEnvEventKind::Aspirate).expect("breathes water in");
            assert_eq!(e.at_s, 0.0);
            assert!(r.sheet.body.aspirated);
            let r = step(&r.sheet, statuses, met);
            assert!(!saw(&r, BodyEnvEventKind::Aspirate) && r.sheet.body.aspirated, "told once");
            let up = advance(&k, &r.sheet, &place(water(2.5), &[], Posture::Stand, Airway::Open));
            assert!(!up.sheet.body.aspirated, "the next time under starts anew");
        }
    }

    #[test]
    fn a_broken_signal_is_a_gap() {
        let k = KernelPorts::new();
        let env = state(&[(1, 1)]).env;
        let look = |distance_m: f64, size_m: f64| k.passive_attention(&sheet(p(1)), &FightSignal { distance_m, size_m, occluded: false, source_db: None, ambient_db: None }, &env);
        assert!(look(5.0, 1.7).value().expect("a value").possible);
        for (d, size) in [(5.0, f64::NAN), (f64::NAN, 1.7), (-1.0, 1.7), (5.0, -1.0)] {
            assert!(matches!(look(d, size), Known::Gap(_)), "{d} m, size {size}");
        }
    }

    #[test]
    fn morale_reads_a_sheet_only_when_nothing_else_shows_the_body_down() {
        let k = KernelPorts::new();
        let ask = |st: &FightState, i: u64| k.morale(st, p(1), &[], Stream::root(WorldSeed(i)));
        let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
        let ally = st.bodies.get_mut(&p(2)).unwrap();
        ally.height_m = f64::NAN;
        ally.blood_lost_l = 0.5;
        assert!(matches!(ask(&st, 0), Known::Gap(_)), "whether he is down only his sheet can tell");
        // known dead: he counts as down, and his sheet is not asked
        st.status.entry(p(2)).or_default().insert(FightStatus::Dead);
        assert!((0..200).any(|i| ask(&st, i).value().expect("a value").effect != FearState::Steady));
    }

    #[test]
    fn a_choked_out_body_does_not_wake_under_water() {
        // breath owned by the fight, and by a world body
        for k in [KernelPorts::new(), KernelPorts::new().with_water_breath_elsewhere(p(1))] {
            let steps = |s: &mut ActorSheet, n: u32, pl: &PlaceEnv| -> Vec<BodyEnvEventKind> {
                let mut kinds = Vec::new();
                for _ in 0..n {
                    let r = advance(&k, s, pl);
                    kinds.extend(r.events.iter().map(|e| e.kind));
                    *s = r.sheet;
                }
                kinds
            };
            let mut s = sheet(p(1));
            s.body.choke_out_s = Some(0.0);
            let land = place(BodyEnv { depth_m: Some(0.0), ..BodyEnv::default() }, &[FightStatus::Fainted], Posture::LieDown, Airway::Open);
            // part of the wait passes on land, then 30 s under water
            assert!(!steps(&mut s, 5, &land).contains(&BodyEnvEventKind::Woke));
            assert_eq!(s.body.choke_out_s, Some(15.0));
            let under = place(water(HALF_M), &[FightStatus::Fainted, FightStatus::Under], Posture::LieDown, Airway::Water);
            let kinds = steps(&mut s, 10, &under);
            assert!(!kinds.contains(&BodyEnvEventKind::Woke), "{kinds:?}");
            assert_eq!(s.body.choke_out_s, Some(0.0));
            // out of the water it breathes again and comes to after the whole wait
            assert!(!steps(&mut s, 6, &land).contains(&BodyEnvEventKind::Woke));
            assert!(steps(&mut s, 1, &land).contains(&BodyEnvEventKind::Woke));
        }
    }

    #[test]
    fn a_choked_out_body_that_sinks_drowns() {
        let k = KernelPorts::new().with_water(WaterZone { center: Xy::new(0.0, 0.0), r_m: 2.0, depth_m: HALF_M, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
        let mut st = state(&[(1, 1), (2, 2)]);
        faint(&mut st, p(1));
        st.bodies.get_mut(&p(1)).unwrap().body.choke_out_s = Some(0.0);
        for i in 0..60 {
            st = moment(&st, &k);
            assert!(st.has_status(p(1), FightStatus::Fainted) && st.has_status(p(1), FightStatus::Under), "moment {i}");
        }
        assert!(st.has_status(p(1), FightStatus::Drowned));
    }

    /// In how many of 200 draws fighter 1 is not steady.
    fn afraid(k: &KernelPorts, st: &FightState, events: &[FightEvent]) -> usize {
        (0..200u64).filter(|i| k.morale(st, p(1), events, Stream::root(WorldSeed(*i))).value().unwrap().effect != FearState::Steady).count()
    }

    #[test]
    fn morale_counts_a_body_with_only_the_unconscious_condition_as_down() {
        let k = KernelPorts::new();
        let knock_out = |st: &mut FightState, a: ActorId| {
            st.bodies.get_mut(&a).unwrap().conditions.insert(ck(cond::UNCONSCIOUS), SheetCondition { level: 1, until_s: None });
        };
        // an ally out from cold: he is feared for, not counted as a friend who stands
        let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
        assert_eq!(afraid(&k, &st, &[]), 0);
        knock_out(&mut st, p(2));
        assert!(afraid(&k, &st, &[]) > 0);
        // two senseless foes outnumber nobody
        let mut st = state(&[(1, 1), (2, 2), (3, 2)]);
        assert!(afraid(&k, &st, &[]) > 0);
        knock_out(&mut st, p(2));
        knock_out(&mut st, p(3));
        assert_eq!(afraid(&k, &st, &[]), 0);
    }

    #[test]
    fn morale_fears_the_falls_the_events_tell() {
        let k = KernelPorts::new();
        let st = state(&[(1, 1), (2, 1), (3, 2)]);
        let row = |code: Code| crate::ops::Ev::new(code, 0).actor(p(2)).event;
        let (fell, woke) = (row(Code::Fell), row(Code::Woke));
        assert_eq!(fallen(&[woke.clone(), fell.clone()]), BTreeSet::from([p(2)]));
        assert!(fallen(std::slice::from_ref(&woke)).is_empty());
        assert!(afraid(&k, &st, &[fell]) > 0);
        assert_eq!(afraid(&k, &st, &[woke]), 0);
    }

    #[test]
    fn morale_counts_the_bled_out_by_their_vital_status() {
        let k = KernelPorts::new();
        let bleed = |st: &mut FightState, a: ActorId| {
            st.bodies.get_mut(&a).unwrap().blood_lost_l = 3.0;
            assert_eq!(k.vital_status(&st.bodies[&a]).value(), Some(VitalStatus::Dead));
        };
        // an ally bled out in an earlier moment: no event, status, condition or grave wound shows it
        let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
        assert_eq!(afraid(&k, &st, &[]), 0);
        bleed(&mut st, p(2));
        assert!(afraid(&k, &st, &[]) > 0);
        // a foe bled out no longer outnumbers anyone
        let mut st = state(&[(1, 1), (2, 2), (3, 2)]);
        assert!(afraid(&k, &st, &[]) > 0);
        bleed(&mut st, p(2));
        assert_eq!(afraid(&k, &st, &[]), 0);
    }

    /// Person 'n' with an open artery of the leg, 600 ml/min.
    fn cut_leg(n: u64) -> ActorSheet {
        let mut w = Wound::new(WoundId(5), Some(BodyPart::LeftLeg), WoundKind::Cut, 5, Instant::at_minute(0));
        w.bleed_ml_min = 600.0;
        ActorSheet { wounds: vec![w], ..sheet(p(n)) }
    }

    #[test]
    fn a_limb_under_a_tourniquet_does_not_bleed_in_the_fight() {
        let k = KernelPorts::new();
        let land = place(BodyEnv { depth_m: Some(0.0), ..BodyEnv::default() }, &[], Posture::Stand, Airway::Open);
        let lost = |s: &ActorSheet| advance(&k, s, &land).sheet.blood_lost_l;
        let mut s = cut_leg(1);
        assert!((lost(&s) - 0.03).abs() < 1e-9, "600 ml/min over 3 s: {}", lost(&s));
        s.wounds[0].tourniquet_s = Some(0.0);
        assert_eq!(lost(&s), 0.0);
    }

    #[test]
    fn a_body_that_bleeds_elsewhere_is_not_bled_by_the_fight() {
        let k = KernelPorts::new().with_blood_elsewhere(p(1));
        let land = place(BodyEnv { depth_m: Some(0.0), ..BodyEnv::default() }, &[], Posture::Stand, Airway::Open);
        let step = |n: u64| advance(&k, &cut_leg(n), &land).sheet;
        assert_eq!(step(1).blood_lost_l, 0.0);
        assert!(step(2).blood_lost_l > 0.0);
        for n in [1, 2] {
            assert_eq!(step(n).wounds[0].age_s, 3.0, "the wound ages whoever owns the blood");
        }
    }

    #[test]
    fn the_gap_of_a_refused_sheet_names_its_fighter() {
        let k = KernelPorts::new();
        let mut st = state(&[(1, 1), (2, 1)]);
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.height_m = f64::NAN;
        s.blood_lost_l = 0.5;
        let s = s.clone();
        let him = Some(p(1).to_string());
        let about = |g: Option<&Gap>| g.expect("a gap").subject.clone();
        assert_eq!(about(k.save_shock(&s, rng()).gap()), him);
        assert_eq!(about(k.env_advance(&s, &place(BodyEnv::default(), &[], Posture::Stand, Airway::Open), 3.0, rng(), 1.0).gap()), him);
        // his comrade needs to know whether he is down
        assert_eq!(about(k.morale(&st, p(2), &[], rng()).gap()), him);
        // his own save, for the comrade who died
        st.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.0;
        st.status.entry(p(2)).or_default().insert(FightStatus::Dead);
        assert_eq!(about(k.morale(&st, p(1), &[], rng()).gap()), him);
    }
}

#[cfg(test)]
mod tourniquet_tests {
    use super::*;
    use crate::stub::sheet;
    use we_core::id::{PersonId, WorldSeed};

    fn wound(id: u64, part: BodyPart, kind: WoundKind, severity: u8, bleed_ml_min: f64) -> Wound {
        Wound { bleed_ml_min, ..Wound::new(WoundId(id), Some(part), kind, severity, Instant::at_minute(0)) }
    }

    /// The tourniquet of a skilled helper, over the dice of 50 seeds.
    fn ties(k: &KernelPorts, patient: &ActorSheet) -> Vec<AidResult> {
        let mut helper = sheet(ActorId::Person(PersonId(1)));
        helper.skills.insert(SkillId::SURGERY, 100);
        (0..50).map(|n| k.aid(&helper, patient, AidKind::Tourniquet, Stream::root(WorldSeed(n))).value().expect("a known result")).collect()
    }

    /// s06 3.13: a tourniquet goes on one limb, the one that bleeds most, and leaves the others free.
    #[test]
    fn a_tourniquet_ties_only_the_limb_that_bleeds_most() {
        let k = KernelPorts::new();
        let pace = |s: &ActorSheet| {
            let mut v = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint].map(|m| k.move_speed_m_s(s, m).value().expect("a known speed")).to_vec();
            v.push(k.start_turn(s, 6.0).value().expect("a turn").move_m);
            v
        };
        let tied = |s: &ActorSheet| s.wounds.iter().filter(|w| w.tourniquet_s.is_some()).map(|w| w.id.0).collect::<Vec<_>>();
        let mut patient = sheet(ActorId::Person(PersonId(2)));
        patient.wounds = vec![
            wound(1, BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0),
            wound(2, BodyPart::RightArm, WoundKind::Cut, 2, 8.0),
            wound(3, BodyPart::LeftArm, WoundKind::Cut, 2, 20.0),
            wound(4, BodyPart::LeftArm, WoundKind::Cut, 1, 2.0),
            wound(5, BodyPart::Chest, WoundKind::Cut, 2, 30.0),
        ];
        let before = pace(&patient);
        assert!(before.iter().all(|v| *v > 0.0), "{before:?}");

        let first = ties(&k, &patient).into_iter().find(|r| r.done).expect("a master ties it").sheet;
        assert_eq!(tied(&first), [3, 4], "the whole left arm and nothing else");
        assert_eq!(first.wounds.iter().map(|w| w.bleed_ml_min).collect::<Vec<_>>(), [0.0, 8.0, 0.0, 0.0, 30.0]);
        assert_eq!(pace(&first), before, "a tied arm costs no step");
        assert!(k.effective_force_n(&first).value().expect("a known force") > 0.0, "the other arm still pulls");

        // a fresh cut on the tied arm: tied too, and the timer of the old ones keeps running
        let mut again = first.clone();
        for w in again.wounds.iter_mut().filter(|w| w.tourniquet_s.is_some()) {
            w.tourniquet_s = Some(40.0);
        }
        again.wounds.push(wound(6, BodyPart::LeftArm, WoundKind::Cut, 2, 15.0));
        let second = ties(&k, &again).into_iter().find(|r| r.done).expect("a master ties it").sheet;
        assert_eq!(second.wounds.iter().map(|w| w.tourniquet_s).collect::<Vec<_>>(), [None, None, Some(40.0), Some(40.0), None, Some(0.0)]);
    }

    /// A bruised leg and a bleeding chest give a tourniquet nothing to do, whatever the dice.
    #[test]
    fn a_tourniquet_needs_a_limb_that_bleeds() {
        let k = KernelPorts::new();
        let mut patient = sheet(ActorId::Person(PersonId(2)));
        patient.wounds = vec![wound(1, BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0), wound(2, BodyPart::Chest, WoundKind::Cut, 2, 30.0)];
        for r in ties(&k, &patient) {
            assert!(!r.done);
            assert_eq!(r.reason.as_ref().map(|c| c.as_str()), Some("aid.no_wound"));
            assert_eq!(r.sheet, patient);
        }
    }
}
