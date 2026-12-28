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
use we_contracts::fight::ActorSheet;
use we_contracts::scales::{FearState, Feel, HearLevel, PerceptFlag, PerceptLevel, VibrationLevel};
use we_core::id::ActorId;
use we_core::rng::KeyPart;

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
    /// are noted by [`join`], the later ones by `fear_step` every moment. Without an entry every wound
    /// is new.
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
    n.map_or(0, |n| {
        sleep_level_of(n.sleep_debt_h * 60.0 + NORM_WAKE, EARTH_DAY_MIN)
    })
}

/// The body constants of the scene links (the defaults: `Scene` does not carry the world's own).
pub(crate) fn params() -> &'static we_body::params::BodyParams {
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
pub fn wake_roll(
    s: &mut Scene,
    actor: ActorId,
    level_db: f64,
    noise_db: Option<f64>,
    meaningful: bool,
) -> bool {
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
pub fn wake_check(
    s: &mut Scene,
    actor: ActorId,
    level_db: f64,
    noise_db: Option<f64>,
    meaningful: bool,
) -> bool {
    let Some(x) = s.actor(actor) else {
        return false;
    };
    if !x.asleep || !x.alive || x.unconscious {
        return false;
    }
    let p = params();
    let slept = s.body.asleep_min.get(&actor).copied().unwrap_or(0.0) + s.seconds / 60.0;
    let stage = we_body::sleep::sleep_stage(slept);
    let th = we_body::sleep::wake_threshold_db(
        stage,
        x.sheet.age_years,
        sleep_level(x.needs.as_ref()),
        x.bac_g_l,
        meaningful,
        p,
    );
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
        let waking = list.iter().any(|x| {
            x.flags.contains(&PerceptFlag::Woke)
                || matches!(
                    x.level,
                    PerceptLevel::Vibration(VibrationLevel::Felt)
                        | PerceptLevel::Hearing(HearLevel::Words)
                )
        });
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

/// Table lethality of a severity 0..5 (config.self_wound_lethality), for an expected wound that is
/// only a severity. A wound on a body is judged by `worst_new_lethality`.
pub fn lethality(s: &Scene, severity: u8) -> f64 {
    s.config
        .self_wound_lethality
        .get(usize::from(severity.min(5)))
        .copied()
        .unwrap_or(0.0)
}

/// Lethality 0..1 of the worst wound past the first `before` ones: the one rule for the fear of new
/// wounds (w2 3.10 c) and for self_wounded of the morale port (w2 3.11). The body physics
/// (`we_body::bleeding::wound_lethality` with the body's own blood volume) judges a wound; the
/// severity `table` only one the physics cannot: a wound without a body part, a bleeding or an age
/// that is no number, or a sheet the kernel refuses. A burn or a frostbite harms by the tissue it
/// destroys and never bleeds, so blood loss alone would call it harmless: the table is its floor
/// (w2 3.1: a burn raises the wound fear check too). None = no new wound.
pub fn worst_new_lethality(sheet: &ActorSheet, before: usize, table: &[f64; 6]) -> Option<f64> {
    use we_contracts::scales::WoundKind;
    let new = sheet.wounds.get(before..).filter(|w| !w.is_empty())?;
    let volume = we_fight::kernel::actor_of(sheet)
        .ok()
        .map(|a| we_checks::body_ref::blood_volume_l(&a.body));
    new.iter()
        .map(|w| {
            let by_severity = table[usize::from(w.severity.min(5))];
            match (w.part, volume) {
                (Some(part), Some(v)) if w.bleed_ml_min.is_finite() && w.age_s.is_finite() => {
                    let mut b = we_body::types::Wound::new(
                        w.id,
                        part,
                        w.kind,
                        w.severity,
                        w.bleed_ml_min,
                        w.since,
                    );
                    b.age_s = w.age_s;
                    b.tourniquet_s = w.tourniquet_s;
                    let by_blood = we_body::bleeding::wound_lethality(&b, v);
                    match w.kind {
                        WoundKind::Burn | WoundKind::Frost => by_blood.max(by_severity),
                        WoundKind::Blunt
                        | WoundKind::Cut
                        | WoundKind::Pierce
                        | WoundKind::Crush => by_blood,
                    }
                }
                _ => by_severity,
            }
        })
        .reduce(f64::max)
}

/// Strike codes of raw fight facts that threaten their target (w2 3.10 d).
pub const STRIKE_CODES: [&str; 5] = ["hit", "free_strike", "miss", "parried", "dodged"];
/// Water codes of raw fight facts.
pub const WATER_CODES: [&str; 2] = ["swept", "into_water"];

/// The fear check of a threat, and the note of it for the mind (`HazardScene.frights`): how strong the
/// threat was counts whether or not the save held, as for a hazard.
fn threaten(s: &mut Scene, who: ActorId, t: &Threat, key: impl KeyPart) -> Option<SceneEvent> {
    let felt = s
        .actor(who)
        .filter(|a| a.alive && !a.unconscious)
        .map(|a| fear::intensity(t, a.height_m()));
    let felt = felt.filter(|x| *x > 0.0 && !crate::fight::senseless(s, who));
    let ev = fear::check(s, who, t, 0.0, key);
    if let Some(x) = felt {
        let panic = s.actor(who).is_some_and(|a| a.fear == FearState::Panic);
        crate::hazards::note_fright(s, who, x, panic);
    }
    ev
}

/// Fear of the moment (w2 3.10 resolve c-d). (c) New wounds since the last moment: threat = the
/// worst new wound (100 x wound lethality, `worst_new_lethality`), one check keyed
/// "fear:{actor}:{moment}"; a wound of lethality 0 (a closed bruise) threatens nothing. (d) Raw fight
/// facts: strike codes on a target not wounded this moment (a miss, parry or dodge only when the
/// target was aware) are a weapon aimed {p_hit, expected lethality}; water codes are water {depth,
/// flow}, no threat when the depth is unknown; the worst per (who, kind) gets one check keyed "fear:{who}:{kind}:{moment}".
/// Each of these threats, and a panic of the fight, is noted for the stored fear of the person
/// (`hazards::note_fright`), which goes home with him.
pub fn fear_step(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let m = u64::from(s.moment);
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    let mut wounded_now: std::collections::BTreeSet<ActorId> = std::collections::BTreeSet::new();
    for a in ids {
        let Some(x) = s.actor(a) else { continue };
        let n = x.sheet.wounds.len();
        let seen = s.body.seen.get(&a).copied().unwrap_or(0);
        let worst = if x.alive {
            worst_new_lethality(&x.sheet, seen, &s.config.self_wound_lethality)
        } else {
            None
        };
        if let Some(l) = worst {
            wounded_now.insert(a);
            if l > 0.0 {
                if let Some(e) = threaten(s, a, &Threat::Strike { lethality: l }, ("fear", a, m)) {
                    out.push(e);
                }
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
            // water of unknown depth: how much it threatens is unknown too (the fight told the gap); a row with
            // a depth has the speed of its water
            let (Some(depth_m), Some(flow_ms)) = (f.depth_m, f.flow_ms) else {
                continue;
            };
            ("water", Threat::Water { depth_m, flow_ms })
        } else if STRIKE_CODES.contains(&code) {
            if wounded_now.contains(&t)
                || (matches!(code, "miss" | "parried" | "dodged") && !f.aware)
            {
                continue;
            }
            let l = match aimed_lethality(s, f.actor, t, f.weapon.as_ref()) {
                Some(l) => l,
                None => {
                    // the weapon is unknown: a gap, and the middle row of the table (severity 2)
                    s.gap(
                        LinkId::Body,
                        "body.aimed_weapon",
                        f.weapon.as_ref().map_or("none", |w| w.as_str()),
                    );
                    lethality(s, 2)
                }
            };
            (
                "weapon_aimed",
                Threat::Aimed {
                    p_hit: f.p_hit.unwrap_or(0.5),
                    lethality: l,
                },
            )
        } else {
            continue;
        };
        let h = s
            .actor(t)
            .map_or(crate::geom::DEFAULT_HEIGHT_M, |x| x.height_m());
        let x = fear::intensity(&threat, h);
        let e = worst.entry((t, kind)).or_insert((x, threat.clone()));
        if x > e.0 {
            *e = (x, threat);
        }
    }
    for ((who, kind), (_, threat)) in worst {
        if let Some(e) = threaten(s, who, &threat, ("fear", who, kind, m)) {
            out.push(e);
        }
    }
    let panicked: Vec<ActorId> = s
        .actors
        .values()
        .filter(|a| a.alive && !a.unconscious && crate::hazards::fight_panic(s, a.id))
        .map(|a| a.id)
        .collect();
    for a in panicked {
        if !crate::fight::senseless(s, a) {
            crate::hazards::note_fright(s, a, 0.0, true);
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
pub fn aimed_lethality(
    s: &Scene,
    attacker: Option<ActorId>,
    target: ActorId,
    weapon: Option<&we_contracts::keys::WeaponKey>,
) -> Option<f64> {
    let key = weapon?;
    let cat = we_checks::combat::Catalog::standard();
    let att_mass = attacker
        .and_then(|a| s.actor(a))
        .map_or(70.0, |x| x.sheet.mass_kg);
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
    let inp = we_checks::combat::DamageInput {
        weapon: w,
        part: we_core::scale::BodyPart::Chest,
        impact_speed_m_s: w.speed_m_s,
        target_mass_kg: tgt_mass,
        attacker_mass_kg: att_mass,
        degree: we_core::scale::Degree::Success,
        armor: &[],
    };
    let e = we_checks::Judge::standard().expected_damage(&inp);
    Some(
        e.severity_p
            .iter()
            .enumerate()
            .map(|(k, p)| p * lethality(s, k as u8))
            .sum(),
    )
}

fn substance_of(s: &Scene, i: we_contracts::keys::ItemId) -> Option<Substance> {
    let it = s.items.get(&i)?;
    let key = it.substance.as_deref().unwrap_or(it.spec.as_str());
    s.config.substances.get(key).cloned()
}

fn offer_kind(s: &Scene, a: ActorId, drink: bool) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    s.held_items(a)
        .into_iter()
        .filter(|i| {
            matches!(substance_of(s, *i), Some(Substance::Drink { .. })) == drink
                && substance_of(s, *i).is_some()
        })
        .map(Target::Item)
        .collect()
}

fn offer_drink(s: &Scene, a: ActorId) -> Vec<Target> {
    offer_kind(s, a, true)
}
fn offer_take(s: &Scene, a: ActorId) -> Vec<Target> {
    offer_kind(s, a, false)
}

/// Portion of a drink item taken in one drink when `amount` names no share, kg (the drink rule of the food acts).
const SCENE_DRINK_KG: f64 = 0.25;

/// Drink by the make-up of the thing and the body's own alcohol rule: energy and water as `Effect::Need`,
/// ethanol as one `Effect::Intox` (the body absorbs it over time and decides `fed` from its gut), and
/// the drunk mass used up. No instant scene BAC and no separate Widmark rule here. A drink without a
/// make-up row, from the substance table, gives its ethanol and uses one item.
fn apply_drink(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    use we_contracts::makeup;
    let Some(it) = i
        .target
        .item()
        .filter(|x| offer_drink(s, a).contains(&Target::Item(*x)))
    else {
        return ActionResult::refused(PortFail::NoItem);
    };
    if !s.actor(a).is_some_and(|x| x.able()) {
        return ActionResult::refused(PortFail::NoBody);
    }
    let spec = s.items.get(&it).map(|x| x.spec.clone()).unwrap_or_default();
    let mass = s.items.get(&it).map_or(0.0, |x| x.mass_kg);
    let pid = a.person();
    if makeup::of(&spec).is_some() {
        let Some(pid) = pid else {
            return ActionResult::refused(PortFail::NoBody);
        };
        let units = i.amount.unwrap_or(1.0).max(0.0);
        let m = (mass.min(SCENE_DRINK_KG) * units.min(1.0))
            .min(mass)
            .max(0.0);
        if m <= 0.0 {
            return ActionResult::refused(PortFail::NoItem);
        }
        let kcal = makeup::kcal_per_kg(&spec) * m;
        let ml = makeup::water_share(&spec) * m * 1000.0;
        let eth = makeup::ethanol_g(&spec, m);
        if kcal.round() as i32 != 0 {
            s.effects.push(Effect::Need {
                who: pid,
                need: we_contracts::scales::NeedKey::Hunger,
                delta: kcal.round() as i32,
            });
        }
        if ml.round() as i32 != 0 {
            s.effects.push(Effect::Need {
                who: pid,
                need: we_contracts::scales::NeedKey::Thirst,
                delta: ml.round() as i32,
            });
        }
        if eth > 0.0 {
            s.effects.push(Effect::Intox {
                who: a,
                ethanol_g: eth,
            });
        }
        if m >= mass - 1e-6 {
            s.consume(it);
        } else {
            if let Some(x) = s.items.get_mut(&it) {
                x.mass_kg -= m;
            }
            s.effects.push(Effect::ConsumeItem {
                item: it,
                kg: Some(m),
            });
        }
    } else {
        let Some(Substance::Drink { ethanol_g, .. }) = substance_of(s, it) else {
            return ActionResult::refused(PortFail::NoItem);
        };
        s.effects.push(Effect::Intox { who: a, ethanol_g });
        s.consume(it);
    }
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::Drank),
        target: Target::Item(it),
        ..Default::default()
    }
}

/// Take a drug or an antidote: one item is used up and the dose reaches the world body through
/// `Effect::Dose` / `Effect::Antidote` (`Body::dose` / `Body::antidote` -> pharma). `amount` does not
/// multiply a single item into several doses.
fn apply_take(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i
        .target
        .item()
        .filter(|x| offer_take(s, a).contains(&Target::Item(*x)))
    else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let sub = substance_of(s, it);
    let mut fx = Vec::new();
    let ant_block = match &sub {
        Some(Substance::Antidote { substance }) => {
            we_contracts::substances::SubstanceTable(s.config.substances.clone())
                .spec_of(substance)
                .and_then(|sp| sp.antidote.as_ref())
                .map(|sp| sp.block)
        }
        _ => None,
    };
    let Some(x) = s.actor_mut(a) else {
        return ActionResult::refused(PortFail::NoBody);
    };
    match sub {
        Some(Substance::Drug {
            substance, dose_mg, ..
        }) => {
            if !x.antidotes.contains(&substance) {
                *x.doses.entry(substance.clone()).or_insert(0.0) += dose_mg;
            }
            fx.push(Effect::Dose {
                who: a,
                substance,
                mg: dose_mg,
            });
        }
        Some(Substance::Antidote { substance }) => {
            if let Some(block) = ant_block {
                fx.push(Effect::Antidote {
                    who: a,
                    substance: substance.clone(),
                    block,
                });
            }
            x.doses.remove(&substance);
            if !x.antidotes.contains(&substance) {
                x.antidotes.push(substance);
            }
        }
        _ => return ActionResult::refused(PortFail::NoItem),
    }
    s.consume(it);
    s.effects.extend(fx);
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
        s.body = BodyScene {
            asleep_min,
            ..Default::default()
        };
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
        vec![
            ActionDecl {
                id: ActionId::Drink,
                offer: Some(offer_drink),
                apply: apply_drink,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::TakeSubstance,
                offer: Some(offer_take),
                apply: apply_take,
                hidden: false,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, begin, scene, start, world};
    use crate::scene::RawFightFact;
    use we_contracts::body::Wound;
    use we_contracts::keys::WoundId;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;

    fn wound(part: Option<BodyPart>, kind: WoundKind, severity: u8, bleed_ml_min: f64) -> Wound {
        let mut w = Wound::new(WoundId(1), part, kind, severity, start());
        w.bleed_ml_min = bleed_ml_min;
        w
    }

    /// How many of 30 people the same new wound frightens. The severity table calls every wound
    /// mortal, so only the body physics can call one harmless.
    fn frightened_by(w: &Wound) -> usize {
        let mut s = scene("new-wound");
        s.config.self_wound_lethality = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        for i in 0..30u64 {
            let a = add(&mut s, i + 1, 1.0 + (i % 10) as f64, 1.0 + (i / 10) as f64);
            s.actors.get_mut(&a).unwrap().sheet.wounds.push(w.clone());
        }
        let ev = fear_step(&mut s);
        let afraid = s
            .actors
            .values()
            .filter(|a| a.fear != FearState::Steady)
            .count();
        assert_eq!(ev.len(), afraid);
        assert!(
            s.body.seen.values().all(|n| *n == 1),
            "every wound is judged once"
        );
        afraid
    }

    #[test]
    fn a_closed_bruise_frightens_nobody_and_a_mortal_wound_does() {
        assert_eq!(
            frightened_by(&wound(Some(BodyPart::Chest), WoundKind::Blunt, 2, 0.0)),
            0
        );
        // an open artery kills, but he is awake yet: the dead and the senseless make no save
        assert!(frightened_by(&wound(Some(BodyPart::LeftLeg), WoundKind::Cut, 5, 800.0)) > 0);
        assert_eq!(
            frightened_by(&wound(Some(BodyPart::Chest), WoundKind::Cut, 5, 0.0)),
            0,
            "dead at once"
        );
        assert!(
            frightened_by(&wound(None, WoundKind::Blunt, 2, 0.0)) > 0,
            "no body part: the table"
        );
    }

    #[test]
    fn a_burn_that_does_not_bleed_frightens() {
        assert!(frightened_by(&wound(Some(BodyPart::Chest), WoundKind::Burn, 4, 0.0)) > 0);
        assert!(frightened_by(&wound(Some(BodyPart::LeftLeg), WoundKind::Frost, 3, 0.0)) > 0);
    }

    #[test]
    fn the_old_wounds_of_a_newcomer_are_not_new() {
        let mut s = scene("newcomer");
        s.config.self_wound_lethality = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let ids: Vec<ActorId> = (0..30u64)
            .map(|i| add(&mut s, i + 1, 1.0 + (i % 10) as f64, 1.0 + (i / 10) as f64))
            .collect();
        for a in &ids {
            s.actors.get_mut(a).unwrap().sheet.wounds.push(wound(
                Some(BodyPart::LeftLeg),
                WoundKind::Cut,
                5,
                800.0,
            ));
            join(&mut s, *a);
        }
        assert!(
            fear_step(&mut s).is_empty(),
            "nothing happened to them here"
        );
        for a in &ids {
            let mut w = wound(Some(BodyPart::RightLeg), WoundKind::Cut, 5, 800.0);
            w.id = WoundId(2);
            s.actors.get_mut(a).unwrap().sheet.wounds.push(w);
        }
        assert!(
            !fear_step(&mut s).is_empty(),
            "a wound taken in the scene is new"
        );
    }

    #[test]
    fn water_of_unknown_depth_frightens_nobody() {
        let afraid = |depth_m: Option<f64>| {
            let mut s = scene("water-depth");
            for i in 0..30u64 {
                let a = add(&mut s, i + 1, 1.0 + (i % 10) as f64, 1.0 + (i / 10) as f64);
                s.fight_facts.push(RawFightFact {
                    code: "into_water".into(),
                    actor: Some(a),
                    target: Some(a),
                    weapon: None,
                    p_hit: None,
                    depth_m,
                    flow_ms: Some(1.0),
                    aware: true,
                });
            }
            fear_step(&mut s).len()
        };
        assert!(afraid(Some(1.5)) > 0);
        assert_eq!(afraid(None), 0);
    }

    #[test]
    fn the_worst_new_wound_is_judged_by_the_body_physics() {
        let mut s = scene("worst-new");
        let a = add(&mut s, 1, 1.0, 1.0);
        let table = s.config.self_wound_lethality;
        let bruise = wound(Some(BodyPart::Chest), WoundKind::Blunt, 3, 0.0);
        let mortal = wound(Some(BodyPart::Chest), WoundKind::Cut, 5, 0.0);
        let judged = |ws: &[Wound], before: usize| {
            let mut sheet = s.actors[&a].sheet.clone();
            sheet.wounds = ws.to_vec();
            worst_new_lethality(&sheet, before, &table)
        };
        assert_eq!(judged(&[], 0), None);
        assert_eq!(
            judged(std::slice::from_ref(&bruise), 0),
            Some(0.0),
            "a closed bruise loses no blood"
        );
        assert_eq!(
            judged(&[mortal.clone(), bruise.clone()], 0),
            Some(1.0),
            "the worst wound counts, not the last"
        );
        assert_eq!(
            judged(&[mortal.clone(), bruise], 1),
            Some(0.0),
            "an old wound is not judged again"
        );
        assert_eq!(judged(std::slice::from_ref(&mortal), 1), None);
        assert_eq!(judged(&[mortal], 2), None, "fewer wounds than before");
        assert_eq!(
            judged(&[wound(None, WoundKind::Blunt, 3, 0.0)], 0),
            Some(table[3]),
            "no body part: the table"
        );
        let burn = |severity: u8| wound(Some(BodyPart::Chest), WoundKind::Burn, severity, 0.0);
        assert_eq!(
            judged(&[burn(4)], 0),
            Some(table[4]),
            "a burn does not bleed: the table"
        );
        assert_eq!(judged(&[burn(1)], 0), Some(table[1]));
        assert_eq!(
            judged(
                &[wound(Some(BodyPart::LeftLeg), WoundKind::Frost, 3, 0.0)],
                0
            ),
            Some(table[3])
        );
        assert_eq!(
            judged(&[burn(5)], 0),
            Some(1.0),
            "a burn the body physics calls mortal stays mortal"
        );
    }

    #[test]
    fn a_new_wound_is_judged_as_it_is_now() {
        let mut s = scene("wound-now");
        let a = add(&mut s, 1, 1.0, 1.0);
        let table = s.config.self_wound_lethality;
        let sheet = s.actors[&a].sheet.clone();
        let judged = |w: &Wound, mass_kg: f64| {
            let mut sheet = sheet.clone();
            sheet.mass_kg = mass_kg;
            sheet.wounds = vec![w.clone()];
            worst_new_lethality(&sheet, 0, &table).expect("one new wound")
        };
        let artery = wound(Some(BodyPart::LeftLeg), WoundKind::Cut, 5, 800.0);
        assert_eq!(judged(&artery, 70.0), 1.0);
        let mut tied = artery;
        tied.tourniquet_s = Some(0.0);
        assert_eq!(judged(&tied, 70.0), 0.0, "a tourniquet stops the loss");

        // 100 ml/min clotting with tau 1200 s: 2 L of the 2.4 L that kill, then 1/e of it one tau later
        let fresh = wound(Some(BodyPart::LeftLeg), WoundKind::Cut, 4, 100.0);
        let mut clotting = fresh.clone();
        clotting.age_s = 1200.0;
        let (l0, l1) = (judged(&fresh, 70.0), judged(&clotting, 70.0));
        assert!(l0 > 0.7 && l0 < 1.0, "{l0}");
        assert!(
            (l1 / l0 - we_core::math::exp(-1.0)).abs() < 1e-6,
            "a clotting wound has less left to lose: {l1} of {l0}"
        );
    }

    #[test]
    fn a_wound_the_physics_cannot_judge_goes_by_the_table() {
        let mut s = scene("wound-table");
        let a = add(&mut s, 1, 1.0, 1.0);
        let table = s.config.self_wound_lethality;
        let sheet = s.actors[&a].sheet.clone();
        let judged = |w: Wound, mass_kg: f64| {
            let mut sheet = sheet.clone();
            sheet.mass_kg = mass_kg;
            sheet.wounds = vec![w];
            worst_new_lethality(&sheet, 0, &table)
        };
        let cut =
            |bleed_ml_min: f64| wound(Some(BodyPart::LeftLeg), WoundKind::Cut, 4, bleed_ml_min);
        assert_eq!(
            judged(cut(0.0), 70.0),
            Some(0.0),
            "the physics judges it: no blood lost"
        );
        assert_eq!(
            judged(cut(f64::NAN), 70.0),
            Some(table[4]),
            "a bleeding that is no number"
        );
        assert_eq!(judged(cut(f64::INFINITY), 70.0), Some(table[4]));
        let mut ageless = cut(100.0);
        ageless.age_s = f64::NAN;
        assert_eq!(
            judged(ageless, 70.0),
            Some(table[4]),
            "an age that is no number"
        );
        assert_eq!(
            judged(cut(0.0), f64::NAN),
            Some(table[4]),
            "a sheet the kernel refuses"
        );
    }

    /// Review pass 4: who comes into a running scene with old grave wounds is not frightened by them,
    /// as the cast of the scene start is not; a wound taken after the arrival is feared.
    #[test]
    fn wounds_brought_into_a_running_scene_are_not_new() {
        let hurt = |s: &mut Scene, a: ActorId, id: u64| {
            // it bleeds: a closed wound threatens nothing
            let mut w = Wound::new(
                WoundId(id),
                Some(BodyPart::Chest),
                WoundKind::Crush,
                4,
                start(),
            );
            w.bleed_ml_min = 300.0;
            s.actor_mut(a).unwrap().sheet.wounds.push(w);
        };
        let (mut st, mut data) = world();
        let mut s = scene("arrivals");
        let cast = add(&mut s, 1, 1.0, 1.0);
        hurt(&mut s, cast, 1);
        begin(&mut s, &mut st, &mut data);
        assert!(fear_step(&mut s).is_empty(), "the cast knows its wounds");

        let came: Vec<ActorId> = (0..30u64)
            .map(|i| add(&mut s, i + 2, 1.0 + (i % 10) as f64, 2.0 + (i / 10) as f64))
            .collect();
        for a in &came {
            hurt(&mut s, *a, 1);
            join(&mut s, *a);
        }
        assert!(
            came.iter().all(|a| s.body.seen.get(a) == Some(&1)),
            "{:?}",
            s.body.seen
        );
        assert!(fear_step(&mut s).is_empty(), "no new wound, no fear");
        assert!(s.actors.values().all(|x| x.fear == FearState::Steady));

        for a in &came {
            hurt(&mut s, *a, 2);
        }
        let ev = fear_step(&mut s);
        let afraid = ev
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    SceneEventKind::FearShaken | SceneEventKind::FearPanic
                )
            })
            .count();
        assert!(afraid > 3, "a grave new wound frightens most: {afraid}/30");
    }

    #[test]
    fn widmark() {
        // 14 g ethanol (one standard drink), 70 kg man: 14 / (0.68 x 70) = 0.294 g/L
        assert!((widmark_g_l(14.0, 70.0, WIDMARK_R_MALE) - 0.2941).abs() < 1e-3);
        assert_eq!(widmark_g_l(14.0, 0.0, 0.68), 0.0);
    }

    /// What frightened a man goes to the mind: the strength of the threat, once per minute, whether or not
    /// he kept his nerve. The dead and the unconscious remember nothing.
    #[test]
    fn a_wound_and_an_aimed_weapon_are_remembered() {
        let mut s = scene("remembered");
        s.config.self_wound_lethality = [0.0, 1.0, 0.7, 1.0, 1.0, 1.0];
        let ids: Vec<ActorId> = (0..3u64)
            .map(|i| add(&mut s, i + 1, 2.0 + 3.0 * i as f64, 2.0))
            .collect();
        for a in &ids {
            s.actors
                .get_mut(a)
                .unwrap()
                .sheet
                .wounds
                .push(wound(None, WoundKind::Blunt, 2, 0.0));
        }
        s.actors.get_mut(&ids[1]).unwrap().alive = false;
        s.actors.get_mut(&ids[2]).unwrap().unconscious = true;
        fear_step(&mut s);
        let me = &s.actors[&ids[0]];
        let rows: Vec<_> = s
            .hazards
            .frights
            .iter()
            .map(|f| (Some(f.person), f.minute, f.panic))
            .collect();
        assert_eq!(
            rows,
            vec![(ids[0].person(), s.minute, me.fear == FearState::Panic)],
            "{:?}",
            s.hazards.frights
        );
        assert!(
            (s.hazards.frights[0].fear - 70.0).abs() < 1e-9,
            "{:?}",
            s.hazards.frights
        );
        let before = s.hazards.frights.clone();
        fear_step(&mut s);
        assert_eq!(
            s.hazards.frights, before,
            "an old wound is not feared again"
        );
    }
}
