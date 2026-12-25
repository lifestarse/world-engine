//! The body in the scene (w2 3.11, link_body): waking, fear from new wounds and from the raw fight
//! facts (struck, aimed at, swept into water), drinking and taking substances.

use crate::config::Substance;
use crate::error::LinkResult;
use crate::fear::{self, Threat};
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::{ActionDecl, Link, LinkWorld};
use crate::scene::{ActionResult, Intent, Moves, Percepts, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::Effect;
use we_contracts::scales::{Feel, HearLevel, PerceptFlag, PerceptLevel, VibrationLevel};
use we_core::id::ActorId;

/// Widmark distribution factor, men (Widmark 1932; Watson 1981 mean 0.68).
pub const WIDMARK_R_MALE: f64 = 0.68;
/// Widmark distribution factor, women (0.55).
pub const WIDMARK_R_FEMALE: f64 = 0.55;
/// Absorbed share of ethanol when drunk with food (fed) vs fasting (Jones 1984) // [unverified] 0.8
pub const FED_SHARE: f64 = 0.8;

/// Body store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct BodyScene {
    /// Wounds already seen per actor (new wounds raise fear once); the ones an actor comes in with
    /// are noted by [`join`].
    #[serde(with = "we_contracts::validate::pairs")]
    pub seen: BTreeMap<ActorId, usize>,
    /// Body clock: world minute at scene start (w2 3.10 scene_start).
    pub clock_min: i64,
    /// Minutes each sleeper had been asleep at scene start (sleep phase for waking), read from the
    /// body by `population::load_sleep`; negative for a person who fell asleep after the start.
    #[serde(with = "we_contracts::validate::pairs")]
    pub asleep_min: BTreeMap<ActorId, f64>,
    /// Counter of wake rolls (key "wake:{actor}:{seconds}:{counter}").
    pub wake_n: u64,
}

/// [NEW] Pain floor from unmet needs: 0.3 x max(hunger, thirst)^2 (hunger pangs and thirst ache,
/// noticeable only when a need is far gone) // [unverified]
pub fn needs_pain(n: &crate::scene::NeedsSnap) -> f64 {
    let x = n.hunger.max(n.thirst).clamp(0.0, 1.0);
    0.3 * x * x
}

/// Sleep level 0..5 of s06 3.2 from the sleep debt: 16 h (a normal waking span) plus the debt, against
/// the thresholds of we-body on a 24 h day (the debt is already in such hours). It holds for a sleeper
/// too, who still owes the debt: s06 3.21 raises his wake threshold by it (DECISIONS.md 33).
pub fn sleep_level(n: Option<&crate::scene::NeedsSnap>) -> u8 {
    use we_body::needs::{sleep_level_of, EARTH_DAY_MIN, NORM_WAKE};
    n.map_or(0, |n| sleep_level_of(n.sleep_debt_h * 60.0 + NORM_WAKE, EARTH_DAY_MIN))
}

fn params() -> &'static we_body::params::BodyParams {
    static P: std::sync::OnceLock<we_body::params::BodyParams> = std::sync::OnceLock::new();
    P.get_or_init(we_body::params::BodyParams::default)
}

/// An actor joins the scene, at its start or later (w2 3.10): his needs are noted into pain, and the
/// wounds he brings are known, so only a wound taken in the scene is feared as a new one
/// ([`fear_step`]). A body without needs is a gap (once per actor), never a default; a beast has none.
/// Scene start does it for the cast; a host that puts an actor into a running scene calls it right
/// after the insertion.
pub fn join(s: &mut Scene, a: ActorId) {
    let Some(x) = s.actor_mut(a) else { return };
    let wounds = x.sheet.wounds.len();
    let floor = x.needs.as_ref().map(needs_pain);
    let beast = x.beast.is_some();
    if let (false, Some(f)) = (beast, floor) {
        x.pain = x.pain.max(f);
    }
    if !beast && floor.is_none() {
        s.gap(LinkId::Body, "body.no_needs", a);
    }
    s.body.seen.insert(a, wounds);
}

/// The wake function for perception (w2 3.10 wake_fn): a sound of 'level_db' at the sleeper against
/// the ambient 'noise_db'; the threshold from the sleep phase, age, sleep debt and blood alcohol
/// (we-body sleep), one keyed roll "wake:{actor}:{seconds}:{counter}". Wakes the actor on success.
pub fn wake_roll(s: &mut Scene, actor: ActorId, level_db: f64, noise_db: Option<f64>, meaningful: bool) -> bool {
    if wake_check(s, actor, level_db, noise_db, meaningful) {
        if let Some(x) = s.actor_mut(actor) {
            x.asleep = false;
        }
        true
    } else {
        false
    }
}

/// The roll of 'wake_roll' without waking anyone: the perception pass uses it to flag a heard
/// sound "woke"; the body link then wakes the sleeper with a Woke event (w2 3.10 perceive).
pub fn wake_check(s: &mut Scene, actor: ActorId, level_db: f64, noise_db: Option<f64>, meaningful: bool) -> bool {
    let Some(x) = s.actor(actor) else { return false };
    if !x.asleep || !x.alive || x.unconscious {
        return false;
    }
    let p = params();
    let slept = s.body.asleep_min.get(&actor).copied().unwrap_or(0.0) + s.seconds / 60.0;
    let stage = we_body::sleep::sleep_stage(slept);
    let th = we_body::sleep::wake_threshold_db(stage, x.sheet.age_years, sleep_level(x.needs.as_ref()), x.bac_g_l, meaningful, p);
    let chance = we_body::sleep::wake_chance(level_db, th, noise_db, p);
    s.body.wake_n += 1;
    let u = s.unit(("wake", actor, s.seconds.floor() as i64, s.body.wake_n));
    u < chance
}

/// Widmark BAC, g/L: A / (r x m), A grams absorbed, m body kg (blood ~ body water x 0.8 // folded into r).
pub fn widmark_g_l(ethanol_g: f64, mass_kg: f64, r: f64) -> f64 {
    if mass_kg <= 0.0 || r <= 0.0 {
        return 0.0;
    }
    ethanol_g.max(0.0) / (r * mass_kg)
}

/// Wake: an asleep actor with a waking percept (vibration, words, a woke flag) wakes up.
pub fn wake(s: &mut Scene, p: &Percepts) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    for (a, list) in p {
        let waking = list.iter().any(|x| x.flags.contains(&PerceptFlag::Woke) || matches!(x.level, PerceptLevel::Vibration(VibrationLevel::Felt) | PerceptLevel::Hearing(HearLevel::Words)));
        if !waking {
            continue;
        }
        if let Some(x) = s.actor_mut(*a) {
            if x.asleep && x.alive && !x.unconscious {
                x.asleep = false;
                out.push(SceneEvent::new(SceneEventKind::Woke, Some(*a), s.moment).private());
            }
        }
    }
    out
}

/// Lethality of a wound of severity 0..5 (config.self_wound_lethality).
pub fn lethality(s: &Scene, severity: u8) -> f64 {
    s.config.self_wound_lethality.get(usize::from(severity.min(5))).copied().unwrap_or(0.0)
}

/// Strike codes of raw fight facts that threaten their target (w2 3.10 d).
pub const STRIKE_CODES: [&str; 5] = ["hit", "free_strike", "miss", "parried", "dodged"];
/// Water codes of raw fight facts.
pub const WATER_CODES: [&str; 2] = ["swept", "into_water"];

/// Fear of the moment (w2 3.10 resolve c-d). (c) New wounds since the last moment: threat = the
/// worst new wound (100 x wound lethality), one check keyed "fear:{actor}:{moment}". (d) Raw fight
/// facts: strike codes on a target not wounded this moment (a miss, parry or dodge only when the
/// target was aware) are a weapon aimed {p_hit, expected lethality}; water codes are water {depth,
/// flow}; the worst per (who, kind) gets one check keyed "fear:{who}:{kind}:{moment}".
pub fn fear_step(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let m = u64::from(s.moment);
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    let mut wounded_now: std::collections::BTreeSet<ActorId> = std::collections::BTreeSet::new();
    for a in ids {
        let Some(x) = s.actor(a) else { continue };
        let n = x.sheet.wounds.len();
        let seen = s.body.seen.get(&a).copied().unwrap_or(0);
        if n > seen && x.alive {
            wounded_now.insert(a);
            let worst = x.sheet.wounds[seen..].iter().map(|w| w.severity).max().unwrap_or(0);
            let l = lethality(s, worst);
            if let Some(e) = fear::check(s, a, &Threat::Strike { lethality: l }, 0.0, ("fear", a, m)) {
                out.push(e);
            }
        }
        s.body.seen.insert(a, n);
    }
    let facts = std::mem::take(&mut s.fight_facts);
    let mut worst: BTreeMap<(ActorId, &'static str), (f64, Threat)> = BTreeMap::new();
    for f in &facts {
        let Some(t) = f.target else { continue };
        let code = f.code.as_str();
        let (kind, threat) = if WATER_CODES.contains(&code) {
            ("water", Threat::Water { depth_m: f.depth_m.unwrap_or(1.0), flow_ms: f.flow_ms.unwrap_or(0.0) })
        } else if STRIKE_CODES.contains(&code) {
            if wounded_now.contains(&t) || (matches!(code, "miss" | "parried" | "dodged") && !f.aware) {
                continue;
            }
            let l = match aimed_lethality(s, f.actor, t, f.weapon.as_ref()) {
                Some(l) => l,
                None => {
                    // the weapon is unknown: a gap, and the middle row of the table (severity 2)
                    s.gap(LinkId::Body, "body.aimed_weapon", f.weapon.as_ref().map_or("none", |w| w.as_str()));
                    lethality(s, 2)
                }
            };
            ("weapon_aimed", Threat::Aimed { p_hit: f.p_hit.unwrap_or(0.5), lethality: l })
        } else {
            continue;
        };
        let h = s.actor(t).map_or(crate::geom::DEFAULT_HEIGHT_M, |x| x.height_m());
        let x = fear::intensity(&threat, h);
        let e = worst.entry((t, kind)).or_insert((x, threat.clone()));
        if x > e.0 {
            *e = (x, threat);
        }
    }
    for ((who, kind), (_, threat)) in worst {
        if let Some(e) = fear::check(s, who, &threat, 0.0, ("fear", who, kind, m)) {
            out.push(e);
        }
    }
    out
}

/// \[NEW\] Expected lethality of a landed strike of the aimed weapon (w2 3.10 d "expected
/// lethality"): the we-checks expected damage of a plain success on the chest at the weapon's own
/// speed (attacker and target masses from the sheets, no armour), folded with the lethality table:
/// sum over severities of P(severity) x lethality(severity). A natural weapon of a beast (key
/// "<part>.<actor>") is sized by the beast's mass. None = no weapon or one the catalogue does not
/// know.
pub fn aimed_lethality(s: &Scene, attacker: Option<ActorId>, target: ActorId, weapon: Option<&we_contracts::keys::WeaponKey>) -> Option<f64> {
    let key = weapon?;
    let cat = we_checks::combat::Catalog::standard();
    let att_mass = attacker.and_then(|a| s.actor(a)).map_or(70.0, |x| x.sheet.mass_kg);
    let natural;
    let w = match cat.weapon(key.as_str()) {
        Ok(w) => w,
        Err(_) => {
            let (part, _) = key.as_str().split_once('.')?;
            natural = crate::creatures::natural_weapon_of(part, att_mass, attacker?)?;
            &natural
        }
    };
    let tgt_mass = s.actor(target).map_or(70.0, |x| x.sheet.mass_kg);
    let inp = we_checks::combat::DamageInput { weapon: w, part: we_core::scale::BodyPart::Chest, impact_speed_m_s: w.speed_m_s, target_mass_kg: tgt_mass, attacker_mass_kg: att_mass, degree: we_core::scale::Degree::Success, armor: &[] };
    let e = we_checks::Judge::standard().expected_damage(&inp);
    Some(e.severity_p.iter().enumerate().map(|(k, p)| p * lethality(s, k as u8)).sum())
}

fn substance_of(s: &Scene, i: we_contracts::keys::ItemId) -> Option<Substance> {
    let it = s.items.get(&i)?;
    s.config.substances.get(it.substance.as_deref()?).cloned()
}

fn offer_kind(s: &Scene, a: ActorId, drink: bool) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    s.held_items(a).into_iter().filter(|i| matches!(substance_of(s, *i), Some(Substance::Drink { .. })) == drink && substance_of(s, *i).is_some()).map(Target::Item).collect()
}

fn offer_drink(s: &Scene, a: ActorId) -> Vec<Target> {
    offer_kind(s, a, true)
}
fn offer_take(s: &Scene, a: ActorId) -> Vec<Target> {
    offer_kind(s, a, false)
}

/// Drink one unit: ethanol into the blood by Widmark, an Intox effect for the body owner.
fn apply_drink(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i.target.item().filter(|x| offer_drink(s, a).contains(&Target::Item(*x))) else { return ActionResult::refused(PortFail::NoItem) };
    let Some(Substance::Drink { ethanol_g, fed }) = substance_of(s, it) else { return ActionResult::refused(PortFail::NoItem) };
    let units = i.amount.unwrap_or(1.0).max(0.0);
    let g = ethanol_g * units;
    let Some(x) = s.actor_mut(a) else { return ActionResult::refused(PortFail::NoBody) };
    let r = match x.sheet.sex {
        Some(we_contracts::scales::Sex::Female) => WIDMARK_R_FEMALE,
        _ => WIDMARK_R_MALE,
    };
    let absorbed = if fed { g * FED_SHARE } else { g };
    x.bac_g_l += widmark_g_l(absorbed, x.sheet.mass_kg, r);
    s.effects.push(Effect::Intox { who: a, ethanol_g: g });
    // the drink is used up (one unit per item, w2 3.10)
    s.consume(it);
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::Drank), target: Target::Item(it), ..Default::default() }
}

/// Take a drug or an antidote: the dose is recorded (the body owner applies it).
fn apply_take(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i.target.item().filter(|x| offer_take(s, a).contains(&Target::Item(*x))) else { return ActionResult::refused(PortFail::NoItem) };
    let sub = substance_of(s, it);
    let units = i.amount.unwrap_or(1.0).max(0.0);
    let Some(x) = s.actor_mut(a) else { return ActionResult::refused(PortFail::NoBody) };
    match sub {
        Some(Substance::Drug { substance, dose_mg }) => {
            if !x.antidotes.contains(&substance) {
                *x.doses.entry(substance).or_insert(0.0) += dose_mg * units;
            }
        }
        Some(Substance::Antidote { substance }) => {
            x.doses.remove(&substance);
            if !x.antidotes.contains(&substance) {
                x.antidotes.push(substance);
            }
        }
        _ => return ActionResult::refused(PortFail::NoItem),
    }
    s.consume(it);
    ActionResult::done(Feel::Done).on(Target::Item(it))
}

/// The body link.
pub struct BodyLink;

impl Link for BodyLink {
    fn id(&self) -> LinkId {
        LinkId::Body
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        let asleep_min = std::mem::take(&mut s.body.asleep_min);
        s.body = BodyScene { asleep_min, ..Default::default() };
        s.body.clock_min = s.minute;
        let ids: Vec<ActorId> = s.actors.keys().copied().collect();
        for a in ids {
            join(s, a);
        }
        Ok(())
    }
    fn perceive(&self, s: &mut Scene, p: &mut Percepts) -> LinkResult<()> {
        let ev = wake(s, p);
        s.events.extend(ev);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _m: &Moves) -> LinkResult<Vec<SceneEvent>> {
        Ok(fear_step(s))
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl { id: ActionId::Drink, offer: Some(offer_drink), apply: apply_drink, hidden: false }, ActionDecl { id: ActionId::TakeSubstance, offer: Some(offer_take), apply: apply_take, hidden: false }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, begin, scene, start, world};
    use we_contracts::body::Wound;
    use we_contracts::keys::WoundId;
    use we_contracts::scales::{FearState, WoundKind};
    use we_core::scale::BodyPart;

    /// Review pass 4: who comes into a running scene with old grave wounds is not frightened by them,
    /// as the cast of the scene start is not; a wound taken after the arrival is feared.
    #[test]
    fn wounds_brought_into_a_running_scene_are_not_new() {
        let hurt = |s: &mut Scene, a: ActorId, id: u64| {
            let w = Wound::new(WoundId(id), Some(BodyPart::Chest), WoundKind::Crush, 4, start());
            s.actor_mut(a).unwrap().sheet.wounds.push(w);
        };
        let (mut st, mut data) = world();
        let mut s = scene("arrivals");
        let cast = add(&mut s, 1, 1.0, 1.0);
        hurt(&mut s, cast, 1);
        begin(&mut s, &mut st, &mut data);
        assert!(fear_step(&mut s).is_empty(), "the cast knows its wounds");

        let came: Vec<ActorId> = (0..30u64).map(|i| add(&mut s, i + 2, 1.0 + (i % 10) as f64, 2.0 + (i / 10) as f64)).collect();
        for a in &came {
            hurt(&mut s, *a, 1);
            join(&mut s, *a);
        }
        assert!(came.iter().all(|a| s.body.seen.get(a) == Some(&1)), "{:?}", s.body.seen);
        assert!(fear_step(&mut s).is_empty(), "no new wound, no fear");
        assert!(s.actors.values().all(|x| x.fear == FearState::Steady));

        for a in &came {
            hurt(&mut s, *a, 2);
        }
        let ev = fear_step(&mut s);
        let afraid = ev.iter().filter(|e| matches!(e.kind, SceneEventKind::FearShaken | SceneEventKind::FearPanic)).count();
        assert!(afraid > 3, "a grave new wound frightens most: {afraid}/30");
    }

    #[test]
    fn widmark() {
        // 14 g ethanol (one standard drink), 70 kg man: 14 / (0.68 x 70) = 0.294 g/L
        assert!((widmark_g_l(14.0, 70.0, WIDMARK_R_MALE) - 0.2941).abs() < 1e-3);
        assert_eq!(widmark_g_l(14.0, 0.0, 0.68), 0.0);
    }
}
