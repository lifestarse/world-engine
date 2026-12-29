//! 'KernelPorts': fight ports backed by the we-checks judge kernel (p6): d100 checks, opposed checks, force
//! contests, attacks and damage, shock and fear saves, capacities, vital status, attention and turns.
//! Geometry is plain (Euclidean distance, facing sectors); body-environment physics is reduced to blood
//! loss, carried cooling, a one-node heat balance (heatstroke), breath-hold and drowning, choke asphyxia on
//! land, and cold-water hand numbness (\[NEW\]: the values are
//! carried on `ActorSheet.body`; we-body owns the full body state and the full port set lives in we-links).

use crate::ops::cond;
use crate::predicates::{self, has_cond};
use crate::rescue::aid_target;
use std::collections::{BTreeMap, BTreeSet};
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
    events
        .iter()
        .filter(|e| FELL_CODES.contains(&e.code.as_str()))
        .filter_map(|e| e.actor)
        .collect()
}

/// Standard gravity, m/s2: turns a grip measured in kgf into newtons. The weight of a load takes the gravity of the
/// place from `FightEnv.gravity`.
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
/// Lewis relation at the reference pressure (`we_checks::cold::P_REF_HPA`), K/kPa; it goes with 1 / pressure.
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
/// m/s, absorbed radiant heat 'radiant' W/m2, clothing 'clo', skin area 'bsa' m2,
/// air pressure 'p_rel' (share of 1013.25 hPa). In thin air the wind carries less heat (it counts with the density,
/// as in the Reynolds number) and sweat dries faster. None on non-finite input.
#[allow(clippy::too_many_arguments)]
pub fn heat_balance(
    met: f64,
    air_c: f64,
    rh: f64,
    wind: f64,
    radiant: f64,
    clo: f64,
    bsa: f64,
    p_rel: f64,
) -> Option<HeatBalance> {
    if ![met, air_c, rh, wind, radiant, clo, bsa, p_rel]
        .iter()
        .all(|v| v.is_finite())
        || bsa <= 0.0
        || p_rel < 0.0
    {
        return None;
    }
    let metabolic = met.max(0.0) * W_M2_PER_MET;
    let hc = (8.3 * we_core::math::sqrt(wind.max(0.0) * p_rel)).max(3.1);
    // under the vapour pressure of the triple point the relation says nothing: it stops growing there
    let lewis = LEWIS_K_KPA / p_rel.max(6.11 / we_checks::cold::P_REF_HPA);
    let r_cl = CLO_M2K_W * clo.max(0.0);
    let dry = (SKIN_C - air_c) / (r_cl + 1.0 / (hc + H_RAD));
    let respiratory = RESP_SHARE * metabolic;
    let p_air = rh.clamp(0.0, 1.0) * sat_vapour_kpa(air_c);
    let re_cl = r_cl / (lewis * PERMEABILITY_IM);
    let e_max = ((SKIN_VAPOUR_KPA - p_air) / (re_cl + 1.0 / (lewis * hc))).max(0.0);
    let sweat_cap = SWEAT_MAX_L_H * SWEAT_LATENT_KJ_L * 1000.0 / 3600.0 / bsa;
    let need = (metabolic + radiant - dry - respiratory).max(0.0);
    let evap = need.min(e_max).min(sweat_cap);
    let storage = metabolic + radiant - dry - respiratory - evap;
    Some(HeatBalance {
        metabolic,
        radiant,
        dry,
        respiratory,
        evap,
        storage,
    })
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
    let base = if cold {
        BREATH_HOLD_COLD_S
    } else {
        BREATH_HOLD_S
    };
    if effort_met.is_finite() && effort_met > HOLD_EFFORT_MET {
        base / 2.0
    } else {
        base
    }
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
    b.core_c
        .is_some_and(|c| c >= HEAT_FAINT_C || c < FAINT_CORE_C)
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
    /// \[NEW\] Fighters whose heat another body owns: `env_advance` leaves their core and shivering reserve as the sheet
    /// has them and reports no hypothermia, heatstroke or cold and heat death of them.
    pub heat_elsewhere: BTreeSet<ActorId>,
    /// \[NEW\] Light by the eyes of a fighter's own species, with the light he carries himself, lx; absent = the light of
    /// the place.
    pub own_lux: BTreeMap<ActorId, f64>,
    /// \[NEW\] Fighters who lie still and know of nothing (asleep, senseless).
    pub still: BTreeSet<ActorId>,
}

impl KernelPorts {
    pub fn new() -> KernelPorts {
        KernelPorts {
            judge: Judge::standard(),
            catalog: Catalog::standard(),
            round_s: ROUND_S,
            water: Vec::new(),
            water_breath_elsewhere: BTreeSet::new(),
            blood_elsewhere: BTreeSet::new(),
            heat_elsewhere: BTreeSet::new(),
            own_lux: BTreeMap::new(),
            still: BTreeSet::new(),
            attacks: std::cell::RefCell::new(AttackLedger::new()),
        }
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
    /// For the tests of this crate; a host fills the field.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_heat_elsewhere(mut self, a: ActorId) -> KernelPorts {
        self.heat_elsewhere.insert(a);
        self
    }
    /// The surroundings of a check of 'who'.
    fn env_of(&self, who: ActorId, e: &FightEnv) -> CEnv {
        let footing = match e.footing {
            Footing::Good => CFooting::Good,
            Footing::Poor => CFooting::Poor,
            Footing::Ice => CFooting::Ice,
            Footing::Cramped => CFooting::Cramped,
        };
        CEnv {
            lux: Some(self.own_lux.get(&who).copied().unwrap_or(e.lux)),
            footing,
            situation: 0.0,
        }
    }
    /// \[NEW\] The light a blow at a body that does not move is aimed in: the eye need not follow it, only make it out,
    /// so the size it has before him makes up for the dark as in `we_checks::senses::attention_modifier`.
    fn aim_env(&self, e: CEnv, def: &ActorSheet, vision: f64, distance_m: f64) -> CEnv {
        let Some(lux) = e.lux.filter(|l| *l > 0.0 && vision > 0.0) else {
            return e;
        };
        let angle = we_checks::senses::visual_angle_arcmin(def.height_m, distance_m.max(0.1));
        use we_core::math;
        let gain = (10.0 * math::log2(angle * vision / 5.0)).clamp(0.0, 20.0);
        CEnv {
            lux: Some(lux * math::powf(10.0, gain / 15.0)),
            ..e
        }
    }
}

fn gap_of(e: we_checks::CheckError) -> Gap {
    Gap::owned(format!("checks.{}", short(&e.to_string())))
}

fn short(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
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

pub(crate) fn dk(k: WoundKind) -> DamageKind {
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

/// An actor of the kernel from a contract sheet (median body of the age, mass and height overridden; what the state of
/// the world body leaves of it, `ActorSheet.state`, is in the body).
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
            a.conditions.insert(
                cc,
                ca::CondState {
                    level: c.level.max(1),
                    until_s: c.until_s,
                },
            );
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
        let healed = if w.healed.is_finite() {
            w.healed.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let care = ca::WoundCare {
            healed,
            tourniquet: w.tourniquet_s.is_some(),
        };
        if care != ca::WoundCare::default() {
            a.wound_care.insert(w.id, care);
        }
    }
    a.blood_lost_l = s.blood_lost_l.max(0.0);
    if let Some(r) = &s.state {
        let b = &mut a.body;
        b.grip_kg *= r.strength;
        b.sprint_m_s *= r.speed;
        b.reaction_ms = if r.reaction > 1e-9 {
            b.reaction_ms / r.reaction
        } else {
            1e9
        };
        b.agility *= r.agility;
        b.fine_motor *= r.fine;
        b.endurance *= r.endurance;
        b.speech *= r.speech;
        b.cognition *= r.cognition;
        b.vision *= r.vision;
        let h = (1.0 - b.hearing_db / 100.0).clamp(0.0, 1.0);
        b.hearing_db = 100.0 * (1.0 - (h * r.hearing).clamp(0.0, 1.0));
        a.fatigue = r.fatigue.clamp(0.0, 1.0);
    }
    Ok(a)
}

/// \[NEW\] The state of a body as shares of what the bare sheet gives, so that capacities(actor_of(sheet)) == caps once
/// it is on the sheet. The sheet already has its wounds, blood loss and Exhausted condition.
pub fn state_of(
    sheet: &ActorSheet,
    caps: &ca::Capacities,
    fatigue: f64,
) -> Result<SheetState, we_checks::CheckError> {
    let bare = ca::capacities(&actor_of(&ActorSheet {
        state: None,
        ..sheet.clone()
    })?);
    // Where the wounds alone leave nothing the share says nothing: 1.
    let r = |t: f64, c: f64| if c > 1e-12 { (t / c).max(0.0) } else { 1.0 };
    Ok(SheetState {
        strength: r(caps.strength, bare.strength),
        speed: r(caps.speed, bare.speed),
        reaction: r(caps.reaction, bare.reaction),
        agility: r(caps.agility, bare.agility),
        fine: r(caps.fine, bare.fine),
        endurance: r(caps.endurance, bare.endurance),
        speech: r(caps.speech, bare.speech),
        cognition: r(caps.cognition, bare.cognition),
        vision: r(caps.vision, bare.vision),
        hearing: r(caps.hearing, bare.hearing),
        fatigue: fatigue.clamp(0.0, 1.0),
    })
}

fn wound_of(w: &ca::Wound) -> Wound {
    let mut out = Wound::new(
        w.id,
        Some(w.part),
        wk(w.kind),
        w.severity,
        Instant::at_minute(0),
    );
    out.bleed_ml_min = w.bleed_ml_min;
    out.age_s = w.age_s;
    out
}

fn src(rng: Stream) -> (DiceSource, RollKey) {
    (
        DiceSource::from_root(rng, DiceScope::Fight),
        RollKey::from_raw(rng.key()),
    )
}

fn contract_check(r: &we_checks::CheckResult) -> CheckResult {
    let roll = r.d100.as_ref().map_or(100, |d| u32::from(d.roll));
    CheckResult {
        target: i32::from(r.plan.target),
        roll,
        degree: we_checks::resolve::Rolled::degree(r),
        key: r.key.raw(),
    }
}

/// The contract record of a catalogue weapon: skill, contact area and the missile range come from the
/// catalogue row (s10 2.8 WeaponRec); reach_m is the longest strike distance (the max range of a missile).
/// A row whose name is no weapon key has no record.
fn record_of(w: &cb::Weapon) -> Known<WeaponRecord> {
    let Ok(key) = WeaponKey::new(w.name.clone()) else {
        return Known::Gap(Gap::new("fight.weapon_key").about(&w.name));
    };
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
    fn check(
        &self,
        sheet: &ActorSheet,
        skill: SkillId,
        rng: Stream,
        difficulty: Difficulty,
        _tool: &SimpleValue,
        env: &FightEnv,
        advantage: u32,
        disadvantage: u32,
        modifier: i32,
    ) -> Known<CheckResult> {
        let a = tryk!(actor_of(sheet));
        let (s, k) = src(rng);
        let ctx = CheckCtx {
            difficulty,
            tool: None,
            env: Some(self.env_of(sheet.actor, env)),
            advantage,
            disadvantage,
            modifier: f64::from(modifier),
        };
        let r = tryk!(self.judge.check(&a, skill, &s, &k, &ctx));
        Known::Value(contract_check(&r))
    }
    fn opposed(&self, active: &CheckResult, passive: &CheckResult) -> Known<OpposedResult> {
        let key = |c: &CheckResult| {
            (
                c.degree.value(),
                c.target - i32::try_from(c.roll).unwrap_or(i32::MAX),
            )
        };
        let won = active.degree.is_success() && key(active) > key(passive);
        Known::Value(OpposedResult {
            active_won: won,
            active: active.clone(),
            passive: passive.clone(),
        })
    }
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> Known<ForceContest> {
        let (x, y) = (tryk!(actor_of(a)), tryk!(actor_of(b)));
        let (s, k) = src(rng);
        let r = tryk!(self.judge.force_vs_force(&x, &y, &s, &k));
        Known::Value(ForceContest {
            a_wins: r.a_wins,
            force_a_n: r.force_a_n,
            force_b_n: r.force_b_n,
        })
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
        Known::Value(Capacities {
            reaction: c.reaction,
            strength: c.strength,
            agility: c.agility,
            endurance: c.endurance,
            perception: c.vision.max(c.hearing),
        })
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
    fn passive_attention(
        &self,
        observer: &ActorSheet,
        signal: &FightSignal,
        env: &FightEnv,
    ) -> Known<AttentionResult> {
        let a = tryk!(actor_of(observer));
        // Passed as given: the kernel refuses a signal that is not a number or negative, which is a gap.
        let mut sig = we_checks::senses::Signal::seen(signal.distance_m, signal.size_m);
        sig.occluded = signal.occluded;
        sig.source_db = signal.source_db;
        if let Some(db) = signal.ambient_db {
            sig.ambient_db = db;
        }
        let r = tryk!(self.judge.passive_attention(
            &a,
            Some(&sig),
            Some(&self.env_of(observer.actor, env))
        ));
        Known::Value(AttentionResult {
            possible: r.possible && r.detectable,
            score: f64::from(r.score.unwrap_or(-50)),
        })
    }
    fn effective_force_n(&self, sheet: &ActorSheet) -> Known<f64> {
        let a = tryk!(actor_of(sheet));
        Known::Value(we_checks::contests::effective_force_n(&a))
    }
    fn start_turn(&self, sheet: &ActorSheet, round_s: f64) -> Known<TurnBudget> {
        let a = tryk!(actor_of(sheet));
        let t = tryk!(cb::start_turn(&a, round_s));
        Known::Value(TurnBudget {
            action: t.action,
            reaction: t.reaction,
            move_m: t.move_m,
        })
    }
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool {
        let t = cb::Turn {
            actor: ActorId::Person(we_core::id::PersonId(0)),
            action: turn.action,
            reaction: turn.reaction,
            move_m: turn.move_m,
        };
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
        let t = cb::Turn {
            actor: a.id,
            action: turn.action,
            reaction: turn.reaction,
            move_m: turn.move_m,
        };
        let (a2, t2) = tryk!(cb::stand_up(&a, &t, round_s));
        if !a2.has(CCond::Prone) {
            sheet.conditions.retain(|k, _| k.as_str() != cond::PRONE);
        }
        turn.move_m = t2.move_m;
        Known::Value(())
    }
    fn add_condition(
        &self,
        sheet: &mut ActorSheet,
        name: &ConditionKey,
        until_s: Option<f64>,
        level: u8,
    ) {
        sheet.conditions.insert(
            name.clone(),
            SheetCondition {
                level: level.max(1),
                until_s,
            },
        );
    }
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey) {
        sheet.conditions.remove(name);
    }
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord> {
        record_of(tryk!(self.catalog.weapon(key.as_str())))
    }
    fn strike_wound(
        &self,
        attacker: &ActorSheet,
        defender: &ActorSheet,
        spec: &StrikeSpec,
        rng: Stream,
        env: &FightEnv,
    ) -> Known<StrikeResult> {
        let (att, def) = (tryk!(actor_of(attacker)), tryk!(actor_of(defender)));
        let mut weapon = tryk!(self.catalog.weapon(spec.weapon.as_str())).clone();
        if spec.sharp {
            weapon = weapon.sharpened(SHARP_EDGE);
        }
        let mut armor = Vec::new();
        for k in &spec.armor {
            armor.push(tryk!(self.catalog.armor_layer(k.as_str())).clone());
        }
        let defense = match spec.defense {
            Some(Defense::Parry) => cb::Defense::Parry,
            Some(Defense::Dodge) => cb::Defense::Dodge,
            None => cb::Defense::None,
        };
        let mut light = self.env_of(attacker.actor, env);
        let still = self.still.contains(&defender.actor);
        if still {
            let vision = we_checks::actor::capacities(&att).vision;
            light = self.aim_env(light, defender, vision, spec.distance_m);
        }
        let opts = AttackOpts {
            aim: None,
            env: Some(light),
            distance_m: Some(spec.distance_m.max(0.0)),
            defense,
            // Who cannot act is struck at with an advantage; a sleeper's sheet does not say that he cannot.
            advantage: spec
                .advantage
                .saturating_add(u32::from(still && we_checks::actor::can_act(&def))),
            disadvantage: spec.disadvantage,
            armor: armor.clone(),
            anticipated: spec.anticipated,
            // s10 5.5.6: a defence on the flank rolls with one disadvantage.
            defense_disadvantage: spec.defense_disadvantage,
        };
        let (s, k) = src(rng);
        // p6 8.1: the record goes into the engine's ledger and the damage is resolved by its id.
        let id = tryk!(self.judge.attack_logged(
            &mut self.attacks.borrow_mut(),
            &att,
            &def,
            &weapon,
            &s,
            &k,
            &opts
        ));
        let ledger = self.attacks.borrow();
        let Some(rec) = ledger.get(id) else {
            return Known::Gap(Gap::new("checks.attack_not_logged"));
        };
        let attack = rec
            .attack_check()
            .map(contract_check)
            .unwrap_or(CheckResult {
                target: 0,
                roll: 100,
                degree: Degree::Impossible,
                key: k.raw(),
            });
        let defense_r = rec.defense_check().map(contract_check);
        let mut sheet = defender.clone();
        let mut striker_sheet = attacker.clone();
        let (mut wound, mut striker_wound) = (None, None);
        if rec.hit() {
            let dmg = tryk!(self.judge.resolve_damage_by_id(
                &ledger,
                id,
                &att,
                &def,
                &weapon,
                &s,
                Some(&armor)
            ));
            if let Some(w) = dmg.wound() {
                let cw = wound_of(w);
                if !sheet.wounds.iter().any(|x| x.id == cw.id) {
                    sheet.wounds.push(cw.clone());
                    // the rule of `combat::apply_damage`: a leg cut deep, or a heavy blow on the head, brings him down
                    if cb::knocks_down(w.part, w.severity) {
                        sheet
                            .conditions
                            .entry(crate::ops::ck(cond::PRONE))
                            .or_insert(SheetCondition {
                                level: 1,
                                until_s: None,
                            });
                    }
                }
                wound = Some(cw);
            }
            if let Some(w) = dmg.striker_wound() {
                let cw = wound_of(w);
                striker_sheet.wounds.push(cw.clone());
                striker_wound = Some(cw);
            }
        }
        Known::Value(StrikeResult {
            hit: rec.hit(),
            part: rec.part(),
            wound,
            sheet,
            attack,
            defense: defense_r,
            striker_wound,
            striker_sheet,
        })
    }
    /// The aid rule of the world's body (s06 3.13, `we_body::Body::aid_by`) on the sheets the fight holds. The
    /// helper must be able to act and the patient must live; the aid takes the wound of `rescue::aid_target`.
    /// Bandage: a surgery check under the rules of `judge` with an improvised tool (a fight bandage is no surgery
    /// tool), bleeding times `bandage_bleed_factor` of the severity and the degree, on a failed check too, treated
    /// >= dressing. Tourniquet: every wound of that limb stops bleeding. Press: `PRESS_FACTOR`. Legs up: no wound.
    fn aid(
        &self,
        helper: &ActorSheet,
        patient: &ActorSheet,
        kind: AidKind,
        rng: Stream,
    ) -> Known<AidResult> {
        let code = |why: &str| Some(we_contracts::actions::CodeKey::new(why).expect("valid"));
        let refused = |why: &str| {
            Known::Value(AidResult {
                done: false,
                sheet: patient.clone(),
                reason: code(why),
                degree: None,
            })
        };
        let Ok(h) = actor_of(helper) else {
            return Known::Gap(Gap::new("fight.aid.helper_sheet"));
        };
        // The sheet's own out-of-it marks (s10 5.1 'able') count as well as the vital status.
        if !ca::can_act(&h)
            || has_cond(helper, cond::FAINTED)
            || has_cond(helper, cond::UNCONSCIOUS)
        {
            return refused("aid.helper_cannot_act");
        }
        let Ok(p) = actor_of(patient) else {
            return Known::Gap(Gap::new("fight.aid.patient_sheet"));
        };
        if ca::vital_status(&p) == ca::VitalStatus::Dead {
            return refused("aid.patient_dead");
        }
        let mut sheet = patient.clone();
        if kind == AidKind::LegsUp {
            return Known::Value(AidResult {
                done: true,
                sheet,
                reason: None,
                degree: None,
            });
        }
        let Some(w) =
            aid_target(patient, kind).and_then(|id| sheet.wounds.iter_mut().find(|w| w.id == id))
        else {
            return refused("aid.no_wound");
        };
        let mut degree = None;
        match kind {
            AidKind::Bandage => {
                let (s, k) = src(rng);
                let cctx = CheckCtx::default()
                    .with_tool(Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
                let Ok(r) = self.judge.check(&h, SkillId::SURGERY, &s, &k, &cctx) else {
                    return Known::Gap(Gap::new("fight.aid.check"));
                };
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
            AidKind::Clean => {
                w.dirty_water = false;
            }
            AidKind::Debride => {
                let (s, k) = src(rng);
                let cctx = CheckCtx::default()
                    .with_tool(Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
                let Ok(r) = self.judge.check(&h, SkillId::SURGERY, &s, &k, &cctx) else {
                    return Known::Gap(Gap::new("fight.aid.check"));
                };
                degree = Some(r.degree());
                if r.degree().is_success() {
                    w.treated = Treatment::Surgical;
                }
            }
            AidKind::ReleaseTourniquet => {
                let limb = w.part;
                for w in sheet.wounds.iter_mut().filter(|w| w.part == limb) {
                    w.tourniquet_s = None;
                }
            }
        }
        // Only the bandage is a check.
        let done = degree.is_none_or(Degree::is_success);
        Known::Value(AidResult {
            done,
            sheet,
            reason: if done { None } else { code("aid.failed") },
            degree,
        })
    }
    fn fall_wound(
        &self,
        sheet: &ActorSheet,
        height_m: f64,
        gravity_ms2: f64,
        surface: Surface,
        rng: Stream,
    ) -> Known<Option<Wound>> {
        // \[NEW\] severity by drop height, one step softer on snow/mud/water. // [unverified]
        // The steps are heights at standard gravity G: elsewhere the height of the same energy m g h counts.
        let height_m = height_m * (gravity_ms2 / G);
        let soft = matches!(
            surface,
            Surface::Snow | Surface::Mud | Surface::ShallowWater
        );
        let base: u8 = if height_m < 1.0 {
            0
        } else if height_m < 3.0 {
            1
        } else if height_m < 6.0 {
            2
        } else if height_m < 10.0 {
            3
        } else if height_m < 15.0 {
            4
        } else {
            5
        };
        let sev = if soft { base.saturating_sub(1) } else { base };
        if sev == 0 {
            return Known::Value(None);
        }
        let part = if rng.chance("head", 0.15) {
            BodyPart::Head
        } else if rng.chance("leg_side", 0.5) {
            BodyPart::LeftLeg
        } else {
            BodyPart::RightLeg
        };
        let id =
            <we_checks::WoundId as we_checks::WoundIds>::derived(("fall", sheet.actor, rng.key()));
        let mut w = Wound::new(
            WoundId(id.raw()),
            Some(part),
            WoundKind::Blunt,
            sev,
            Instant::at_minute(0),
        );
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
            // Body action_s defaults (body_settings.rs): pressure bandage 60 s, tourniquet 30 s.
            "bandage" => 60.0,
            "tourniquet" => 30.0,
            "signal" => 0.5,
            "stand" => 1.5,
            _ => self.round_s,
        };
        Known::Value(d)
    }
    fn drag_plan(
        &self,
        carriers: &[ActorSheet],
        load: &DragLoad,
        env: &FightEnv,
    ) -> Known<DragResult> {
        let mut have = 0.0;
        for c in carriers {
            have += we_checks::contests::effective_force_n(&tryk!(actor_of(c)));
        }
        let weight = load.mass_kg * env.gravity - load.buoyancy_n.unwrap_or(0.0);
        let need = weight.max(0.0)
            * if load.medium == Medium::Water {
                0.1
            } else {
                DRAG_FRICTION
            };
        // \[NEW\] speed grows with spare force up to a walking 1.4 m/s. // [unverified]
        let speed = if have >= need && have > 0.0 {
            (0.5 + 0.9 * (1.0 - need / have)).min(1.4)
        } else {
            0.0
        };
        Known::Value(DragResult {
            speed_m_s: speed,
            force_n: have,
            need_n: need,
        })
    }
    fn hold(&self, sheet: &ActorSheet, _what: &HoldWhat) -> Known<f64> {
        let a = tryk!(actor_of(sheet));
        // capacity.strength is grip / reference grip (41 kgf) with wounds and conditions applied.
        Known::Value(ca::capacities(&a).strength.max(0.0) * 41.0 * G)
    }
    fn env_advance(
        &self,
        sheet: &ActorSheet,
        place: &PlaceEnv,
        seconds: f64,
        _rng: Stream,
        effort_met: f64,
    ) -> Known<EnvStepResult> {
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
        let dt = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let mut out = sheet.clone();
        if !self.blood_elsewhere.contains(&sheet.actor) {
            out.blood_lost_l = b.blood_lost_l;
        }
        for w in &mut out.wounds {
            w.age_s += seconds;
        }
        let mut events = Vec::new();
        let ev = |kind: BodyEnvEventKind, at_s: f64| BodyEnvEvent {
            kind,
            cause: None,
            at_s,
        };
        // A missing depth is unknown, not dry land: whatever hangs on it (immersion, a head under, the medium that
        // takes the heat) stays as the body brought it, and no event is told of it.
        let unknown = env.depth_m.is_none();
        let wet = env.in_water();
        let on_land = !unknown && !wet;
        let water_c = env.water_c;
        let fainted =
            place.statuses.contains(&FightStatus::Fainted) || has_cond(sheet, cond::FAINTED);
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
        let covered = |posture: Posture| {
            env.depth_m
                .is_some_and(|d| head_under_at(sheet, d, posture))
        };
        let lying_under = own_breath && wet && unconscious && !was_under && covered(place.posture);
        if lying_under {
            events.push(ev(BodyEnvEventKind::Under, 0.0));
        }
        let head_free = if unconscious {
            !covered(place.posture)
        } else {
            body0.sank_unconscious && !covered(Posture::Stand)
        };
        let surfaced = was_under && (on_land || (wet && own_breath && head_free));
        if surfaced {
            events.push(ev(BodyEnvEventKind::Surfaced, 0.0));
        }

        // ---- \[NEW\] breath: held while the head is under, aspiration past the hold, faint, drown.
        // A body whose breath is owned elsewhere breathes no air under water either: only its clock is not ours.
        let submerged = if unknown {
            was_under
        } else {
            wet && !surfaced && (place.airway == Airway::Water || lying_under)
        };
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
                events.push(BodyEnvEvent {
                    kind: BodyEnvEventKind::Faint,
                    cause: cause_key("asphyxia"),
                    at_s: (CHOKE_FAINT_S - held0).clamp(0.0, dt),
                });
            }
            if cross(CHOKE_DEATH_S) {
                events.push(BodyEnvEvent {
                    kind: BodyEnvEventKind::Death,
                    cause: cause_key("asphyxia"),
                    at_s: (CHOKE_DEATH_S - held0).clamp(0.0, dt),
                });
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
            let cold =
                water_c.is_some_and(|c| c < COLD_SHOCK_C) && immersed_s <= COLD_SHOCK_WINDOW_S;
            let cap = breath_hold_s(cold, effort_met, unconscious);
            // Effort, cold and a faint shorten the hold from one step to the next, so its lines can already be behind.
            if held >= cap && !body0.aspirated {
                events.push(ev(BodyEnvEventKind::Aspirate, (cap - held0).clamp(0.0, dt)));
                out.body.aspirated = true;
            }
            if held >= cap + HYPOXIC_FAINT_S && !unconscious {
                events.push(ev(
                    BodyEnvEventKind::Faint,
                    (cap + HYPOXIC_FAINT_S - held0).clamp(0.0, dt),
                ));
            }
            if held >= cap + DROWN_AFTER_S {
                events.push(ev(
                    BodyEnvEventKind::Drowned,
                    (cap + DROWN_AFTER_S - held0).clamp(0.0, dt),
                ));
            }
            out.body.breath_held_s = Some(held);
        }

        // The air pressure of the place; unknown = the reference (`BodyEnv::gaps` names it, "body_env.pressure").
        let p_rel = env
            .pressure_hpa
            .map_or(1.0, |hpa| hpa / we_checks::cold::P_REF_HPA);
        // ---- \[NEW\] heat load on land: needs air temperature and humidity (no rh = no warm-core branch).
        let normal = we_checks::cold::NORMAL_CORE_C;
        let core_in = body0.core_c.unwrap_or(normal);
        // Whose heat another body owns is neither warmed nor cooled here.
        let heat_here = !self.heat_elsewhere.contains(&sheet.actor);
        let mut heat_done = false;
        if let (true, true, Some(t), Some(rh)) = (heat_here, on_land, env.air_c, env.rh) {
            let wind = env.wind_m_s.unwrap_or(0.0);
            let radiant = env.heat_w_m2.unwrap_or(0.0);
            let bsa = we_checks::body_ref::bsa_m2(&a.body);
            if let Some(hb) = heat_balance(effort_met, t, rh, wind, radiant, LAND_CLO, bsa, p_rel) {
                if hb.storage > 0.0 || core_in > normal + 1e-6 {
                    heat_done = true;
                    let mass = a.body.mass_kg.max(1.0);
                    let d_c = hb.storage * bsa * dt / (mass * we_checks::cold::BODY_HEAT_J_KG_K);
                    // An overheated core cools to normal at most; a cold one warms from where it is.
                    let core = (core_in + d_c).max(core_in.min(normal));
                    let at = |line: f64| {
                        if d_c > 0.0 {
                            ((line - core_in) / d_c * dt).clamp(0.0, dt)
                        } else {
                            dt
                        }
                    };
                    let heat = |kind, line| BodyEnvEvent {
                        kind,
                        cause: cause_key("heatstroke"),
                        at_s: at(line),
                    };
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
        let medium_c = if wet {
            water_c
        } else {
            env.air_c.filter(|_| on_land)
        };
        if let (true, false, Some(t)) = (heat_here, heat_done, medium_c) {
            let core0 = out.body.core_c.unwrap_or(normal);
            let reserve0 = out.body.shiver_reserve.unwrap_or(1.0);
            let hours = dt / 3600.0;
            let clo = if wet { 0.0 } else { LAND_CLO };
            let mut e = if wet {
                we_checks::cold::ColdExposure::water(t, clo, hours)
            } else {
                we_checks::cold::ColdExposure::air(t, env.wind_m_s.unwrap_or(0.0), clo, hours)
                    .with_pressure(p_rel)
            };
            e.start_c = core0;
            e.reserve = reserve0;
            e.wet = !wet && was_wet;
            let cs = tryk!(we_checks::cold::cold_state(&a.body, &e, true), sheet.actor);
            let core = cs.core_c;
            let cold = |kind| BodyEnvEvent {
                kind,
                cause: cause_key("hypothermia"),
                at_s: dt,
            };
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
            out.body.shiver_reserve =
                (cs.reserve < 1.0 - 1e-6).then_some(cs.reserve.clamp(0.0, 1.0));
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
            .map(|z| FightWater {
                depth_m: z.depth_m,
                flow_m_s: z.flow_m_s,
                undirected_ms: z.undirected_ms,
            })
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
        let f = arena
            .facing
            .get(&observer)
            .copied()
            .unwrap_or_else(|| we_core::units::Compass::new(0.0));
        let Some(b) = po.bearing_to(*pt) else {
            return Some(RelRaw::Front);
        };
        let d = b.diff(f);
        Some(if d.abs() <= 60.0 {
            RelRaw::Front
        } else if d.abs() <= 120.0 {
            if d > 0.0 {
                RelRaw::FlankR
            } else {
                RelRaw::FlankL
            }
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
    fn morale(
        &self,
        state: &FightState,
        actor: ActorId,
        events: &[FightEvent],
        rng: Stream,
    ) -> Known<MoraleResult> {
        let Some(s) = state.bodies.get(&actor) else {
            return Known::Value(MoraleResult {
                effect: FearState::Steady,
                until_s: None,
            });
        };
        let my = state.sides.get(&actor);
        let mut allies_down = 0.0;
        let (mut friends, mut foes) = (0.0f64, 0.0f64);
        let fell = fallen(events);
        for (b, sh) in &state.bodies {
            let gone = state.has_status(*b, FightStatus::Dead)
                || state.has_status(*b, FightStatus::Drowned);
            // A body out from cold, drowning or drink has the `unconscious` condition alone.
            let out = predicates::fainted(state, *b) || has_cond(sh, cond::UNCONSCIOUS);
            let mut down = gone
                || out
                || fell.contains(b)
                || predicates::prone(state, *b)
                || sh.wounds.iter().any(|w| w.severity >= 4);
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
        let intensity = (12.0 * wounds + 15.0 * allies_down + 10.0 * (foes - friends).max(0.0))
            .clamp(0.0, 100.0);
        if intensity <= 0.0 {
            return Known::Value(MoraleResult {
                effect: FearState::Steady,
                until_s: None,
            });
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
        Known::Value(MoraleResult {
            effect,
            until_s: until,
        })
    }
    /// The `species can run` and `can swim` needs of the move catalogue (s10 5.2) against the fighter's species
    /// card. The card already answers for the body's age. Without a card, or for a key outside the catalogue
    /// (the gate has its own reason for it), nothing is refused.
    fn species_can(
        &self,
        info: &CombatantInfo,
        action: &MoveKey,
        _age_years: f64,
    ) -> (bool, Option<we_contracts::actions::CodeKey>) {
        let (Some(card), Some(k)) = (info.species_card, crate::catalog::MoveKind::of(action))
        else {
            return (true, None);
        };
        let needs = k.entry().needs;
        let why = if needs.run && !card.run {
            "species.cannot_run"
        } else if needs.can_swim && !card.swim {
            "species.cannot_swim"
        } else {
            return (true, None);
        };
        (
            false,
            Some(we_contracts::actions::CodeKey::new(why).expect("valid")),
        )
    }
    /// All the natural weapons, or none: a list cannot say that one of them has no record. For an empty answer
    /// the caller asks `weapon` for each key, and that gives the gap.
    fn natural_weapons(&self, info: &CombatantInfo, _sheet: &ActorSheet) -> Vec<WeaponRecord> {
        info.natural_weapons
            .iter()
            .map(|k| self.weapon(k).value())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tourniquet_tests;
