//! 'KernelPorts': fight ports backed by the we-checks judge kernel (p6): d100 checks, opposed checks, force
//! contests, attacks and damage, shock and fear saves, capacities, vital status, attention and turns.
//! Geometry is plain (Euclidean distance, facing sectors); body-environment physics is reduced to blood
//! loss, carried cooling, a one-node heat balance (heatstroke), breath-hold and drowning, choke asphyxia on
//! land, and cold-water hand numbness (\[NEW\]: the values are
//! carried on sheet memo conditions; we-body owns the full body state and the full port set lives in we-links).

use crate::ops::cond;
use we_checks::actor::{self as ca, Actor, Condition as CCond};
use we_checks::body_ref::{make_body, BodyAttr, BodyOverrides};
use we_checks::combat::{self as cb, AttackOpts, Catalog};
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_checks::resolve::{CheckCtx, Env as CEnv, Footing as CFooting};
use we_checks::saves::SaveEffect;
use we_checks::{DamageKind, Judge};
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::fight::*;
use we_contracts::keys::{ConditionKey, DurationKey, MoveKey, WeaponKey, WoundId};
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::{ActorId, RawId};
use we_core::rng::Stream;
use we_core::time::Instant;

/// Standard gravity, m/s2.
pub const G: f64 = 9.80665;
/// \[NEW\] Stature assumed for an attention signal when the observer's target is a person. // [unverified]
pub const SIGNAL_SIZE_M: f64 = 1.7;
/// \[NEW\] Sliding friction share of a dragged body's weight on ground. // [unverified]
pub const DRAG_FRICTION: f64 = 0.5;

/// \[NEW\] Water below this temperature triggers the cold-shock gasp on immersion, C (Tipton 1989:
/// cold shock is marked below about 15 C). // [unverified]
pub const COLD_SHOCK_C: f64 = 15.0;
/// \[NEW\] Core temperature that counts as hypothermia, C (clinical threshold 35 C).
pub const HYPOTHERMIA_C: f64 = 35.0;
/// \[NEW\] Sheet condition key the kernel ports use to remember that a body is already in the water.
pub const IMMERSED: &str = "immersed";

// \[NEW\] Port memos. The contract sheet has no core temperature, immersion time or breath fields, so the
// kernel ports carry them as sheet conditions whose 'until_s' holds the value (level 1). They are not
// expiries: nothing in the fight expires conditions by 'until_s'. See requests/we-fight.md item 12.
/// \[NEW\] Memo: core temperature, C (absent = 37).
pub const CORE_C: &str = "core_c";
/// \[NEW\] Memo: shivering reserve 0..1 (absent = 1).
pub const SHIVER_RESERVE: &str = "shiver_reserve";
/// \[NEW\] Memo: seconds the breath has been held under water.
pub const BREATH_HELD: &str = "breath_held";
/// \[NEW\] Memo: immersion second at which the hands went numb (the event fires once per immersion).
pub const HANDS_NUMB_MEMO: &str = "hands_numb";
/// \[NEW\] Transient marker the resolver puts on the sheet it passes when the actor is Under; the port
/// removes it from the sheet it returns.
pub const HEAD_UNDER: &str = "head_under";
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

// ---- \[NEW\] asphyxia on land: a choke hold (the resolver marks the captive, like HEAD_UNDER).
/// \[NEW\] Transient marker the resolver puts on the sheet of a captive whose airway or neck a holder
/// is compressing this moment; the port removes it from the sheet it returns.
pub const AIRWAY_SHUT: &str = "airway_shut";
/// \[NEW\] Memo: seconds since a choke-faint ended its compression (the body comes to after CHOKE_WAKE_S).
pub const CHOKE_OUT: &str = "choke_out";
/// \[NEW\] Seconds of neck compression until loss of consciousness (carotid restraint: about 10-20 s). // [unverified]
pub const CHOKE_FAINT_S: f64 = 15.0;
/// \[NEW\] Seconds of compression until death (irreversible hypoxic brain injury after a few minutes). // [unverified]
pub const CHOKE_DEATH_S: f64 = 240.0;
/// \[NEW\] Seconds after release until a choked-out body comes to (typically 10-30 s). // [unverified]
pub const CHOKE_WAKE_S: f64 = 20.0;

// ---- \[NEW\] heat load on land: a one-node heat balance (Gagge-style) carried in CORE_C.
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

fn cause_key(k: &str) -> Option<we_contracts::actions::CodeKey> {
    we_contracts::actions::CodeKey::new(k).ok()
}

fn has_cond(s: &ActorSheet, k: &str) -> bool {
    ConditionKey::new(k).is_ok_and(|k| s.conditions.contains_key(&k))
}

/// The value of a port memo condition.
pub fn memo(s: &ActorSheet, k: &str) -> Option<f64> {
    s.conditions.get(&ConditionKey::new(k).ok()?)?.until_s.filter(|v| v.is_finite())
}

fn set_memo(s: &mut ActorSheet, k: &str, v: f64) {
    if let Ok(k) = ConditionKey::new(k) {
        s.conditions.insert(k, SheetCondition { level: 1, until_s: Some(v) });
    }
}

fn clear_memo(s: &mut ActorSheet, k: &str) {
    if let Ok(k) = ConditionKey::new(k) {
        s.conditions.remove(&k);
    }
}

/// Ports on the we-checks kernel. They know no terrain, so alone they fight on dry land: whoever has a map
/// of the arena wraps them and answers `water_at` and `swim_speed_m_s` itself (a scene:
/// `we_links::fight::ScenePorts`).
#[derive(Clone, Debug)]
pub struct KernelPorts {
    pub judge: Judge,
    pub catalog: Catalog,
    /// Stream for the port draws that get no stream of their own (morale).
    pub stream: Stream,
    pub round_s: f64,
}

impl KernelPorts {
    pub fn new(stream: Stream) -> KernelPorts {
        KernelPorts { judge: Judge::standard(), catalog: Catalog::standard(), stream, round_s: ROUND_S }
    }
    /// Missile weapons of the catalogue as FightCtx.ranged rows (record reach_m is their max range).
    pub fn ranged_specs(&self) -> std::collections::BTreeMap<WeaponKey, crate::ctx::RangedSpec> {
        self.catalog
            .weapons
            .values()
            .filter_map(|w| {
                let (r, mx) = (w.range_m?, w.max_range()?);
                Some((WeaponKey::new(w.name.clone()).ok()?, crate::ctx::RangedSpec { range_m: r, max_range_m: mx }))
            })
            .collect()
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

/// The wound a tourniquet goes on: the limb wound that bleeds most and is not tied yet, the lowest id on
/// a tie (the rule of `we_body::Body::aid_target`). None when no untied limb bleeds.
pub fn tourniquet_target(s: &ActorSheet) -> Option<&Wound> {
    s.wounds
        .iter()
        .filter(|w| w.part.is_some_and(|p| LIMBS.contains(&p)) && w.tourniquet_s.is_none())
        .filter(|w| w.bleed_ml_min.is_finite() && w.bleed_ml_min > 0.0)
        .max_by(|a, b| a.bleed_ml_min.total_cmp(&b.bleed_ml_min).then(b.id.cmp(&a.id)))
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

fn record_of(w: &cb::Weapon) -> WeaponRecord {
    WeaponRecord {
        key: WeaponKey::new(w.name.clone()).unwrap_or_else(|_| crate::predicates::fist_key()),
        mass_kg: w.mass_kg,
        speed_m_s: w.speed_m_s,
        reach_m: w.max_range().unwrap_or_else(|| w.reach()),
        kind: wk(w.kind),
    }
}

macro_rules! tryk {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Known::Gap(gap_of(e)),
        }
    };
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
        let a = tryk!(actor_of(sheet));
        let (s, k) = src(rng);
        let r = tryk!(self.judge.save_shock(&a, &s, &k));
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
        // [NEW] the fight's `dead` sheet condition (a body-port death) is Dead.
        if sheet.conditions.keys().any(|k| k.as_str() == crate::ops::cond::DEAD) {
            return Known::Value(VitalStatus::Dead);
        }
        let a = tryk!(actor_of(sheet));
        Known::Value(match ca::vital_status(&a) {
            ca::VitalStatus::Ok => VitalStatus::Ok,
            ca::VitalStatus::Wounded => VitalStatus::Wounded,
            ca::VitalStatus::Shock => VitalStatus::Shock,
            ca::VitalStatus::Unconscious => VitalStatus::Unconscious,
            ca::VitalStatus::Dead => VitalStatus::Dead,
        })
    }
    fn passive_attention(&self, observer: &ActorSheet, signal: f64, env: &FightEnv) -> Known<AttentionResult> {
        let a = tryk!(actor_of(observer));
        let sig = we_checks::senses::Signal::seen(signal.max(0.0), SIGNAL_SIZE_M);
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
        Known::Value(record_of(tryk!(self.catalog.weapon(key.as_str()))))
    }
    fn strike_wound(&self, attacker: &ActorSheet, defender: &ActorSheet, spec: &StrikeSpec, rng: Stream, env: &FightEnv) -> Known<StrikeResult> {
        let (att, def) = (tryk!(actor_of(attacker)), tryk!(actor_of(defender)));
        let weapon = tryk!(self.catalog.weapon(spec.weapon.as_str())).clone();
        let mut armor = Vec::new();
        for k in &spec.armor {
            if let Ok(a) = self.catalog.armor_layer(k.as_str()) {
                armor.push(a.clone());
            }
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
        let rec = tryk!(self.judge.attack(&att, &def, &weapon, &s, &k, &opts));
        let attack = rec.attack_check().map(contract_check).unwrap_or(CheckResult { target: 0, roll: 100, degree: Degree::Impossible, key: k.raw() });
        let defense_r = rec.defense_check().map(contract_check);
        let mut sheet = defender.clone();
        let mut striker_sheet = attacker.clone();
        let (mut wound, mut striker_wound) = (None, None);
        if rec.hit() {
            let dmg = tryk!(self.judge.resolve_damage(&rec, &att, &def, &weapon, &s, Some(&armor)));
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
    fn aid(&self, helper: &ActorSheet, patient: &ActorSheet, kind: AidKind, rng: Stream) -> Known<AidResult> {
        // \[NEW\] surgery check, Average; success stops the bleeding of one limb (tourniquet) or cuts all
        // bleeding to 30 % (bandage). // [unverified]
        let h = tryk!(actor_of(helper));
        let failed = |why: &str| Known::Value(AidResult { done: false, sheet: patient.clone(), reason: cause_key(why) });
        let target = tourniquet_target(patient);
        if kind == AidKind::Tourniquet && target.is_none() {
            return failed("aid.no_limb");
        }
        let (s, k) = src(rng);
        let r = tryk!(self.judge.check(&h, SkillId::SURGERY, &s, &k, &CheckCtx::default()));
        if !we_checks::resolve::Rolled::success(&r) {
            return failed("aid.failed");
        }
        let mut sheet = patient.clone();
        for w in &mut sheet.wounds {
            match kind {
                // s06 3.13: every wound on the tied limb and no other; a timer already running keeps going.
                AidKind::Tourniquet => {
                    if target.is_some_and(|t| t.part == w.part) {
                        w.bleed_ml_min = 0.0;
                        w.tourniquet_s = w.tourniquet_s.or(Some(0.0));
                    }
                }
                AidKind::Bandage | AidKind::Press => {
                    w.bleed_ml_min *= 0.3;
                    w.treated = Treatment::Dressing;
                }
                AidKind::LegsUp => {}
            }
        }
        Known::Value(AidResult { done: true, sheet, reason: None })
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
    fn env_advance(&self, sheet: &ActorSheet, env: &BodyEnv, seconds: f64, _rng: Stream, effort_met: f64) -> Known<EnvStepResult> {
        use we_contracts::body::BodyEnvEvent;
        let a = tryk!(actor_of(sheet));
        let b = tryk!(cb::advance_bleeding(&a, seconds));
        let dt = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        let mut out = sheet.clone();
        out.blood_lost_l = b.blood_lost_l;
        for w in &mut out.wounds {
            w.age_s += seconds;
        }
        let mut events = Vec::new();
        let ev = |kind: BodyEnvEventKind, at_s: f64| BodyEnvEvent { kind, cause: None, at_s };
        let wet = env.depth_m.is_some_and(|d| d > 0.0);
        let water_c = env.water_c.filter(|t| t.is_finite());
        let unconscious = [cond::FAINTED, cond::UNCONSCIOUS].iter().any(|k| has_cond(sheet, k));

        // ---- immersion: cold shock on entry, out_of_water on leaving, time in the water carried.
        let was_wet = has_cond(&out, IMMERSED);
        let before_s = memo(&out, IMMERSED).unwrap_or(0.0);
        let immersed_s = if wet { before_s + dt } else { 0.0 };
        if wet {
            if !was_wet && water_c.is_some_and(|c| c < COLD_SHOCK_C) {
                events.push(ev(BodyEnvEventKind::ColdShock, 0.0));
            }
            set_memo(&mut out, IMMERSED, immersed_s);
        } else if was_wet {
            clear_memo(&mut out, IMMERSED);
            clear_memo(&mut out, HANDS_NUMB_MEMO);
            events.push(ev(BodyEnvEventKind::OutOfWater, 0.0));
        }

        // ---- \[NEW\] hands numb: grip fails after a cold-water time that shortens with colder water.
        if let (true, Some(t)) = (wet, water_c) {
            if let Some(limit) = hands_numb_after_s(t) {
                if immersed_s >= limit && !has_cond(&out, HANDS_NUMB_MEMO) {
                    set_memo(&mut out, HANDS_NUMB_MEMO, immersed_s);
                    events.push(ev(BodyEnvEventKind::HandsNumb, (limit - before_s).clamp(0.0, dt)));
                }
            }
        }

        // ---- \[NEW\] breath: held while the head is under, aspiration past the hold, faint, drown.
        let head_under = wet && (has_cond(sheet, HEAD_UNDER) || (unconscious && env.depth_m.is_some_and(|d| d > FACE_DOWN_DEPTH_M)));
        let choked = !head_under && has_cond(sheet, AIRWAY_SHUT);
        if choked {
            // \[NEW\] asphyxia on land: no aspiration, a faint after CHOKE_FAINT_S, death after CHOKE_DEATH_S.
            let held0 = memo(&out, BREATH_HELD).unwrap_or(0.0);
            let held = held0 + dt;
            let cross = |at: f64| held0 < at && held >= at;
            if cross(CHOKE_FAINT_S) && !unconscious {
                events.push(BodyEnvEvent { kind: BodyEnvEventKind::Faint, cause: cause_key("asphyxia"), at_s: (CHOKE_FAINT_S - held0).clamp(0.0, dt) });
                set_memo(&mut out, CHOKE_OUT, 0.0);
            }
            if cross(CHOKE_DEATH_S) {
                events.push(BodyEnvEvent { kind: BodyEnvEventKind::Death, cause: cause_key("asphyxia"), at_s: (CHOKE_DEATH_S - held0).clamp(0.0, dt) });
            }
            set_memo(&mut out, BREATH_HELD, held);
            if has_cond(&out, CHOKE_OUT) {
                set_memo(&mut out, CHOKE_OUT, 0.0);
            }
        } else if let Some(since) = memo(&out, CHOKE_OUT) {
            // The neck is free: a choked-out body comes to after CHOKE_WAKE_S (unless it died).
            let since1 = since + dt;
            let dead = memo(&out, BREATH_HELD).is_some_and(|h| h >= CHOKE_DEATH_S);
            if !unconscious || dead {
                clear_memo(&mut out, CHOKE_OUT);
            } else if since1 >= CHOKE_WAKE_S {
                events.push(ev(BodyEnvEventKind::Woke, (CHOKE_WAKE_S - since).clamp(0.0, dt)));
                clear_memo(&mut out, CHOKE_OUT);
            } else {
                set_memo(&mut out, CHOKE_OUT, since1);
            }
        }
        if head_under {
            let held0 = memo(&out, BREATH_HELD).unwrap_or(0.0);
            let held = held0 + dt;
            let cold = water_c.is_some_and(|c| c < COLD_SHOCK_C) && immersed_s <= COLD_SHOCK_WINDOW_S;
            let cap = breath_hold_s(cold, effort_met, unconscious);
            let cross = |at: f64| held0 < at && held >= at;
            if cross(cap) || (held0 == 0.0 && cap <= 0.0) {
                events.push(ev(BodyEnvEventKind::Aspirate, (cap - held0).clamp(0.0, dt)));
            }
            if cross(cap + HYPOXIC_FAINT_S) && !unconscious {
                events.push(ev(BodyEnvEventKind::Faint, (cap + HYPOXIC_FAINT_S - held0).clamp(0.0, dt)));
            }
            if held >= cap + DROWN_AFTER_S {
                events.push(ev(BodyEnvEventKind::Drowned, (cap + DROWN_AFTER_S - held0).clamp(0.0, dt)));
            }
            set_memo(&mut out, BREATH_HELD, held);
        } else if !choked && has_cond(&out, BREATH_HELD) {
            clear_memo(&mut out, BREATH_HELD);
        }
        clear_memo(&mut out, HEAD_UNDER);
        clear_memo(&mut out, AIRWAY_SHUT);

        // ---- \[NEW\] heat load on land: needs air temperature and humidity (no rh = no warm-core branch).
        let core_in = memo(&out, CORE_C).unwrap_or(we_checks::cold::NORMAL_CORE_C);
        let mut heat_done = false;
        if let (false, Some(t), Some(rh)) = (wet, env.air_c.filter(|t| t.is_finite()), env.rh.filter(|h| h.is_finite())) {
            let wind = env.wind_m_s.filter(|w| w.is_finite() && *w >= 0.0).unwrap_or(0.0);
            let radiant = env.heat_w_m2.filter(|h| h.is_finite()).unwrap_or(0.0);
            let bsa = we_checks::body_ref::bsa_m2(&a.body);
            if let Some(hb) = heat_balance(effort_met, t, rh, wind, radiant, LAND_CLO, bsa) {
                if hb.storage > 0.0 || core_in > we_checks::cold::NORMAL_CORE_C + 1e-6 {
                    heat_done = true;
                    let mass = a.body.mass_kg.max(1.0);
                    let d_c = hb.storage * bsa * dt / (mass * we_checks::cold::BODY_HEAT_J_KG_K);
                    let core = (core_in + d_c).max(we_checks::cold::NORMAL_CORE_C);
                    let at = |line: f64| if d_c > 0.0 { ((line - core_in) / d_c * dt).clamp(0.0, dt) } else { dt };
                    let heat = |kind, line| BodyEnvEvent { kind, cause: cause_key("heat"), at_s: at(line) };
                    if core_in < HEATSTROKE_C && core >= HEATSTROKE_C {
                        events.push(heat(BodyEnvEventKind::Heatstroke, HEATSTROKE_C));
                    }
                    if core_in < HEAT_FAINT_C && core >= HEAT_FAINT_C && !unconscious {
                        events.push(heat(BodyEnvEventKind::Faint, HEAT_FAINT_C));
                    }
                    if core_in < HEAT_DEATH_C && core >= HEAT_DEATH_C {
                        events.push(heat(BodyEnvEventKind::Death, HEAT_DEATH_C));
                    }
                    if core > we_checks::cold::NORMAL_CORE_C + 1e-6 {
                        set_memo(&mut out, CORE_C, core);
                    } else {
                        clear_memo(&mut out, CORE_C);
                    }
                }
            }
        }

        // ---- \[NEW\] carried cooling: core and shiver reserve composed step by step (p6 3.15).
        let medium_c = if wet { water_c } else { env.air_c.filter(|t| t.is_finite()) };
        if let (false, Some(t)) = (heat_done, medium_c) {
            let core0 = memo(&out, CORE_C).unwrap_or(we_checks::cold::NORMAL_CORE_C);
            let reserve0 = memo(&out, SHIVER_RESERVE).unwrap_or(1.0).clamp(0.0, 1.0);
            let hours = dt / 3600.0;
            let clo = if wet { 0.0 } else { LAND_CLO };
            let mut e = if wet {
                we_checks::cold::ColdExposure::water(t, clo, hours)
            } else {
                we_checks::cold::ColdExposure::air(t, env.wind_m_s.filter(|w| w.is_finite() && *w >= 0.0).unwrap_or(0.0), clo, hours)
            };
            e.start_c = core0;
            e.reserve = reserve0;
            e.wet = !wet && (was_wet || immersed_s > 0.0);
            if let Ok(cs) = we_checks::cold::cold_state(&a.body, &e, true) {
                let core = cs.core_c;
                if core0 >= HYPOTHERMIA_C && core < HYPOTHERMIA_C {
                    events.push(ev(BodyEnvEventKind::Hypothermia, dt));
                }
                if core0 >= FAINT_CORE_C && core < FAINT_CORE_C && !unconscious {
                    events.push(ev(BodyEnvEventKind::Faint, dt));
                }
                if core0 >= DEATH_CORE_C && core < DEATH_CORE_C {
                    events.push(ev(BodyEnvEventKind::Death, dt));
                }
                if core < we_checks::cold::NORMAL_CORE_C - 1e-6 || cs.reserve < 1.0 - 1e-6 {
                    set_memo(&mut out, CORE_C, core);
                    set_memo(&mut out, SHIVER_RESERVE, cs.reserve.clamp(0.0, 1.0));
                } else {
                    clear_memo(&mut out, CORE_C);
                    clear_memo(&mut out, SHIVER_RESERVE);
                }
            }
        }
        events.sort_by(|x, y| x.at_s.total_cmp(&y.at_s));
        Known::Value(EnvStepResult { sheet: out, events })
    }
    /// All land: the kernel has no map of the arena (see `KernelPorts`).
    fn water_at(&self, _env: &FightEnv, _pos: Xy) -> Option<FightWater> {
        None
    }
    /// A gap: the kernel has no swim model. Whoever brings the water brings the swim speed of the body.
    fn swim_speed_m_s(&self, _sheet: &ActorSheet, _w: &FightWater) -> Known<f64> {
        Known::Gap(Gap::new("fight.swim_speed"))
    }
    fn head_under(&self, sheet: &ActorSheet, w: &FightWater, posture: Posture) -> Known<bool> {
        let lying = matches!(posture, Posture::LieDown | Posture::LieUp);
        Known::Value(if lying { w.depth_m > 0.3 } else { w.depth_m > 0.9 * sheet.height_m })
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
    fn morale(&self, state: &FightState, actor: ActorId, _events: &[FightEvent]) -> Known<MoraleResult> {
        // \[NEW\] fear intensity: own wounds, allies down, and being outnumbered; composure save. // [unverified]
        let Some(s) = state.bodies.get(&actor) else { return Known::Value(MoraleResult { effect: FearState::Steady, until_s: None }) };
        let my = state.sides.get(&actor);
        let mut allies_down = 0.0;
        let (mut friends, mut foes) = (0.0f64, 0.0f64);
        for (b, sh) in &state.bodies {
            let down = sh.conditions.keys().any(|k| k.as_str() == cond::PRONE || k.as_str() == cond::FAINTED) || sh.wounds.iter().any(|w| w.severity >= 4);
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
        let a = tryk!(actor_of(s));
        let (sr, k) = src(self.stream.sub(("morale", state.moment, actor)));
        let r = tryk!(self.judge.save_fear(&a, intensity, &sr, &k));
        let effect = match r.effect {
            SaveEffect::Panic => FearState::Panic,
            SaveEffect::Shaken => FearState::Shaken,
            _ => FearState::Steady,
        };
        let until = (effect == FearState::Panic).then_some(state.time_s + 2.0 * self.round_s);
        Known::Value(MoraleResult { effect, until_s: until })
    }
    fn species_can(&self, _info: &CombatantInfo, _action: &MoveKey, _age_years: f64) -> (bool, Option<we_contracts::actions::CodeKey>) {
        (true, None)
    }
    fn natural_weapons(&self, info: &CombatantInfo, _sheet: &ActorSheet) -> Vec<WeaponRecord> {
        info.natural_weapons.iter().filter_map(|k| self.catalog.weapon(k.as_str()).ok().map(record_of)).collect()
    }
}

#[cfg(test)]
mod tests {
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
        let k = KernelPorts::new(Stream::root(WorldSeed(2)));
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
        let k = KernelPorts::new(Stream::root(WorldSeed(2)));
        let mut patient = sheet(ActorId::Person(PersonId(2)));
        patient.wounds = vec![wound(1, BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0), wound(2, BodyPart::Chest, WoundKind::Cut, 2, 30.0)];
        for r in ties(&k, &patient) {
            assert!(!r.done);
            assert_eq!(r.reason.as_ref().map(|c| c.as_str()), Some("aid.no_limb"));
            assert_eq!(r.sheet, patient);
        }
    }
}
