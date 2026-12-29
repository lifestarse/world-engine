//! Where the results of a staged family act go (spec-acts ACTS-1; requests/we-acts-material.md
//! 1 and 11, requests/we-acts.md 2).
//!
//! A staged material act leaves, beside the pipeline effects, a `Residue`: the family effects
//! `we_acts::ActEffect` cannot carry (nutrition, intoxication, consumed and made things with
//! their mass, operations on matter, numeric patches, social qualifications, deferred processes). The
//! world routes it through `we_acts_material::route::ResidueRouter` into a sink and applies
//! every row to the store that owns it: contract effects through `we_sim::apply_effects`, operations on
//! the matter of a thing through `Engine::matter_op`, what is used up through `WorldState::use_up`, animals
//! that fell through `we_sim::remains::lay_animal`, the craft mark
//! `sharp` in the open state of the thing (`SHARPENED`). The element port calls (fire, water,
//! earthworks, shelter) are served by `super::elements::WorldPorts` over `ActsExt.elements` and the
//! features of the places (`LinkWorldData.features`); a call that fails is the gap
//! `world.acts.port`. What the food did to the eater goes to his body: a poisoning with its course, the share
//! of it that vomiting takes away, and foul water, of which the body itself rolls what comes. A row whose
//! owner has no store in the world yet (creature records, most symbolic body states, the other craft marks,
//! a port nobody serves) is not dropped silently: it is recorded as the gap `world.acts.residue`. So is the work a family engine
//! left undone (a chained trades step, a delegated act); that gap names the class and what is missing.
//! A row on a thing that is no longer there (others may have used it up since the act was staged) is
//! the gap `world.acts.late`, and so is all that act would have got out of it (`Engine::rows_left`).
//! An operation on matter works on the thing as it is when the row lands, whatever others did to it since the
//! act started; and when others left it less of a material
//! than it had planned to use, it does and makes as much less. A negative need is what the act took out of a
//! body, not a meal or a drink. For land work the MET of the act is the charge, so nothing more is taken;
//! that of another family is the gap `world.acts.residue` (`body:need:kcal:spent`). A staged act its family engine could
//! not resolve is the gap `world.acts.unresolved` with the reason. The mood rows of one act go to the
//! mind as one batch under the name of the act, so each person moved keeps one memory of it (s07 3.3),
//! as in `super::social`. A symbolic mood row of the body-care table ("improve") takes the size
//! `fx_mood` gives its step; one without a decided size ("calm", "improve_if_welcome") stays a gap.
//!
//! The typed-only effects of the pipeline itself (the variants of `AttemptReport.effects`, and of
//! `ProcessReport.effects` of a long act, that the contract `Effect` has no lowering for) are routed
//! here too, by `Engine::route_typed`, which matches on the variants: needs to the body, learning to
//! the knowledge store, a thrown thing to the body it hit. Those of a long act come when it ends,
//! through `Engine::settle_long_act` and `route_late`.
use super::elements::{port_calls, ElementStore, WorldPorts};
use super::social::{fx_mood, Ask, Offer};
use super::typed::SHARPENED;
use crate::control::HKey;
use crate::engine::Engine;
use crate::events::WorldEvent;
use crate::matter::Heated;
use crate::scene::Inbox;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts::outcome::KnowRef;
use we_acts::prim::BodyNeed;
use we_acts::ActEffect;
use we_acts_material::common::{ent_key, MadeThing, MatEffect, MatterOp, NeedKind};
use we_acts_material::elements::{ElementPort, PortCall, PortReply};
use we_acts_material::family::Residue;
use we_acts_material::route::{Owner, ResidueRouter, ResidueSink};
use we_acts_material::typed::{DELEGATED, REF_STEP};
use we_acts_social::contract::effect_source;
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_contracts::actions::TargetRef;
use we_contracts::control::{EntityRef, FeltItem, Handle, OutcomeView};
use we_contracts::effect::{Effect, FactRef, KnowSource, OffenceKind, Taken, ThingSpec};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::{ClassId, FactId, SpecKey, StateKey, VerbKey};
use we_contracts::lump::{Lump, Rot, Sink};
use we_contracts::makeup;
use we_contracts::scales::{
    Band4, FeltKind, ItemKind, ItemSize, ItemState, MemorySource, NeedKey, PlaceSlot, RefuseReason,
    TieScale,
};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, ItemId, PersonId, ProcessId};
use we_core::record::EventStore;
use we_core::scale::{Degree, SkillId};
use we_core::time::Instant;
use we_mind::EffectSource;

/// The mark `craft.sharpen` leaves on a blade (s12 3.3.2), as the craft engine names it.
const MARK_SHARP: &str = "mark:sharp";

/// Multiplier of a harm care row (`torn_more`, `widened`) on the wound's bleeding rate [unverified].
pub const CARE_HARM_BLEED_MULT: f64 = 1.5;

/// Wound a care row treats on `b`: the body's `aid_target` of the kind restricted to `part` when given.
fn choose_care_wound(
    b: &we_body::body::Body,
    kind: we_contracts::scales::AidKind,
    part: Option<we_core::scale::BodyPart>,
) -> Option<we_contracts::keys::WoundId> {
    use we_contracts::scales::AidKind;
    let in_part = |w: &we_body::types::Wound| part.is_none_or(|p| w.part == p);
    match kind {
        AidKind::ReleaseTourniquet => b
            .wounds
            .iter()
            .filter(|w| in_part(w) && w.tourniquet_s.is_some())
            .max_by(|a, b| {
                a.tourniquet_s
                    .unwrap_or(0.0)
                    .total_cmp(&b.tourniquet_s.unwrap_or(0.0))
            })
            .map(|w| w.id),
        AidKind::Debride => b
            .wounds
            .iter()
            .filter(|w| in_part(w) && w.infected)
            .max_by(|a, b| {
                (a.sepsis, a.severity)
                    .cmp(&(b.sepsis, b.severity))
                    .then(b.id.cmp(&a.id))
            })
            .map(|w| w.id)
            .or_else(|| {
                b.wounds
                    .iter()
                    .filter(|w| {
                        in_part(w)
                            && w.treated < we_contracts::scales::Treatment::Surgical
                            && w.bleed_ml_min > 0.0
                            && w.tourniquet_s.is_none()
                    })
                    .max_by(|a, b| {
                        a.bleed_ml_min
                            .total_cmp(&b.bleed_ml_min)
                            .then(b.id.cmp(&a.id))
                    })
                    .map(|w| w.id)
            }),
        AidKind::Clean => b
            .wounds
            .iter()
            .filter(|w| in_part(w) && (w.infected || w.dirty_water))
            .max_by(|a, b| (a.infected, a.severity).cmp(&(b.infected, b.severity)))
            .map(|w| w.id)
            .or_else(|| {
                b.wounds
                    .iter()
                    .filter(|w| in_part(w) && w.bleed_ml_min > 0.0)
                    .max_by(|a, b| a.bleed_ml_min.total_cmp(&b.bleed_ml_min))
                    .map(|w| w.id)
            }),
        _ => b
            .wounds
            .iter()
            .filter(|w| {
                in_part(w)
                    && (kind != AidKind::Tourniquet || w.on_limb())
                    && w.bleed_ml_min > 0.0
                    && w.tourniquet_s.is_none()
            })
            .max_by(|a, b| {
                a.bleed_ml_min
                    .total_cmp(&b.bleed_ml_min)
                    .then(b.id.cmp(&a.id))
            })
            .map(|w| w.id),
    }
}

/// \[NEW\] World-side state of the act families that the contract records cannot carry. Part of
/// the snapshot; absent from it while empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActsExt {
    /// Deferred family effects (the passive phase of an act, an act that became a process)
    /// waiting for their due second.
    #[serde(default, skip_serializing_if = "router_idle")]
    pub router: ResidueRouter,
    /// The mass, kg, the things had when the held rows of the router that use them up were planned, by the
    /// number of the act and the thing: what is left of it now says how much of the act still happens.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub planned_kg: BTreeMap<(u64, ItemId), f64>,
    /// What of that mass was not water, kg, of the things made of known matter: a thing that only dried since is no
    /// shorter for the act.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub planned_dry_kg: BTreeMap<(u64, ItemId), f64>,
    /// The going long acts staged on a material family: their residue makes the things, so
    /// the contract of their end must not make them again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub staged_procs: BTreeSet<ProcessId>,
    /// Fires and water in vessels that acts left.
    #[serde(default, skip_serializing_if = "ElementStore::is_empty")]
    pub elements: ElementStore,
    /// The outcomes of the going long acts staged on a social family: they land when the act is done, and an
    /// act that is broken off leaves none.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub held_social: BTreeMap<ProcessId, HeldSocial>,
    /// What people driven by a controller were offered and have not answered yet, by number.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub offers: BTreeMap<u64, Offer>,
    /// The number of the next offer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub next_offer: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The outcome of a social act that takes time, held until the act is done.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldSocial {
    pub family: String,
    pub cls: ClassId,
    pub actor: ActorId,
    pub target: Option<PersonId>,
    pub outcome: we_acts_social::common::Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Box<Ask>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_min: Option<i64>,
}

/// How a staged social act ended in the stores of the world.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct SocialEnd {
    pub ok: bool,
    pub refusal: Option<RefuseReason>,
    /// How the act came out, when that is told by its end and not by the roll it began with.
    pub degree: Option<Degree>,
    /// Its end is still to come: what decides it waits in the router (`Engine::tell_end`).
    pub waits: bool,
}

/// How an act came out by the rows that landed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActEnd {
    pub actor: ActorId,
    pub class: ClassId,
    pub degree: Degree,
}

/// The things an act makes something of, while its rows land.
#[derive(Clone, Debug, Default, PartialEq)]
struct Material {
    /// What the act takes of each and has not made anything of yet, kg.
    free: BTreeMap<ItemId, f64>,
    /// What went over into products, kg.
    taken: BTreeMap<ItemId, f64>,
    /// How much of the planned mass each product gets: its material does not reach for more.
    share: f64,
}

/// Whether what decides how an act ended is among these effects: the heat that has to cook something through, or the word
/// of the family.
fn tells_end(effects: &[MatEffect]) -> bool {
    effects.iter().any(|e| match e {
        MatEffect::Process { then, .. } => tells_end(then),
        MatEffect::Ended { .. }
        | MatEffect::Matter {
            op: MatterOp::Heat {
                done_k: Some(_), ..
            },
            ..
        } => true,
        _ => false,
    })
}

/// The worse of two ends.
fn worse(a: Option<Degree>, b: Option<Degree>) -> Option<Degree> {
    a.into_iter().chain(b).min_by_key(|d| d.value())
}

/// The mass a family planned for one piece of what it makes, else that of the catalogue, kg.
fn made_kg(m: &MadeThing) -> Option<f64> {
    if m.kg.is_finite() && m.kg > 0.0 {
        return Some(m.kg);
    }
    we_space::items::mass_of(&m.spec).map(|k| k.0)
}

/// How strong a thing smells or tastes of rot by the word of the family; None = the word is about something else.
fn rot_strength(tag: &str) -> Option<Band4> {
    Some(match Rot::from_key(tag)? {
        Rot::Fresh => Band4::None,
        Rot::Stale => Band4::Mild,
        Rot::Spoiled => Band4::Strong,
        Rot::Rotten => Band4::Severe,
    })
}

impl Default for SocialEnd {
    /// Nothing stood against it.
    fn default() -> Self {
        SocialEnd {
            ok: true,
            refusal: None,
            degree: None,
            waits: false,
        }
    }
}

fn router_idle(r: &ResidueRouter) -> bool {
    r.queue.is_empty()
}

impl ActsExt {
    pub fn is_empty(&self) -> bool {
        self.router.queue.is_empty()
            && self.planned_kg.is_empty()
            && self.planned_dry_kg.is_empty()
            && self.staged_procs.is_empty()
            && self.elements.is_empty()
            && self.held_social.is_empty()
            && self.offers.is_empty()
            && self.next_offer == 0
    }

    /// Forgets the planned masses of the acts that have nothing in the router any more (landed,
    /// or cancelled with their work).
    fn forget_landed(&mut self) {
        let waiting: BTreeSet<u64> = self.router.queue.iter().map(|d| d.seq).collect();
        self.planned_kg.retain(|(seq, _), _| waiting.contains(seq));
        self.planned_dry_kg
            .retain(|(seq, _), _| waiting.contains(seq));
    }
}

/// Seconds of the world clock at an instant (the time base of the residue router).
pub fn clock_s(at: Instant) -> f64 {
    at.minute().0 as f64 * 60.0 + f64::from(at.ms_in_minute()) / 1000.0
}

/// The first whole minute at or after a router second.
pub fn due_instant(due_s: f64) -> Instant {
    let m = if due_s.is_finite() {
        (due_s / 60.0).ceil()
    } else {
        0.0
    };
    Instant::at_minute(m as i64)
}

/// What the world staged for one attempt.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Staged {
    No,
    /// Typed facts on `FamilyRegistry.material[idx]`.
    Material {
        idx: usize,
    },
    /// Typed facts on `FamilyRegistry.social[idx]`; `target`: the other party of the act (s07 3.3); `ask`:
    /// what it asks of him or owes him, for the offer and the promise it can leave; `due_min`: the minute
    /// its term ends.
    Social {
        idx: usize,
        target: Option<PersonId>,
        ask: Option<Box<Ask>>,
        due_min: Option<i64>,
    },
}

/// One routed residue row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub owner: Owner,
    /// The number of the act (`Residue.seq`) and its class.
    pub seq: u64,
    pub class: ClassId,
    pub actor: ActorId,
    /// It waited in the router: planned when its act started, applied now.
    pub held: bool,
    pub effect: MatEffect,
}

/// The sink of the residue router: rows and the replies of the served port calls, in routing order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct WorldSink {
    /// The rows come out of the router's queue (`Row.held`).
    pub held: bool,
    pub rows: Vec<Row>,
    pub replies: Vec<(PortCall, PortReply)>,
}

impl ResidueSink for WorldSink {
    fn apply(
        &mut self,
        owner: Owner,
        seq: u64,
        actor: ActorId,
        class: &ClassId,
        effect: &MatEffect,
    ) {
        self.rows.push(Row {
            owner,
            seq,
            class: class.clone(),
            actor,
            held: self.held,
            effect: effect.clone(),
        });
    }
    fn port_reply(&mut self, _seq: u64, call: &PortCall, reply: &PortReply) {
        self.replies.push((call.clone(), reply.clone()));
    }
}

fn person_of(e: &TargetRef) -> Option<PersonId> {
    match e {
        TargetRef::Actor(ActorId::Person(p)) => Some(*p),
        _ => None,
    }
}

fn item_of(e: &TargetRef) -> Option<ItemId> {
    match e {
        TargetRef::Item(i) => Some(*i),
        _ => None,
    }
}

/// What a row uses up of a thing, kg; None inside = the whole of it.
fn used_of(e: &MatEffect) -> Option<(&TargetRef, Option<f64>)> {
    match e {
        MatEffect::Consumed { thing, kg, .. } => Some((thing, *kg)),
        MatEffect::Matter {
            thing,
            op: MatterOp::Swallow { kg },
        } => Some((thing, Some(*kg))),
        MatEffect::Matter {
            op: MatterOp::Pour {
                from: Some(from),
                kg,
            },
            ..
        } => Some((from, Some(*kg))),
        _ => None,
    }
}

/// The mass of a thing without its water, kg; None = its matter is not known, or it is all water.
fn dry_kg(it: &Item) -> Option<f64> {
    let lump = it.lump.as_ref()?;
    Some(lump.kg() - lump.water_kg()).filter(|kg| *kg > 0.0)
}

/// The things the held rows of an act use up or make something of (inside its processes).
fn held_things(effects: &[MatEffect], held: bool, out: &mut BTreeSet<ItemId>) {
    for e in effects {
        match e {
            MatEffect::Process { then, .. } => held_things(then, true, out),
            MatEffect::Consumed { thing, .. } if held => out.extend(item_of(thing)),
            MatEffect::Matter { thing, op } if held => {
                out.extend(item_of(thing));
                if let MatterOp::Pour { from: Some(f), .. } = op {
                    out.extend(item_of(f));
                }
            }
            MatEffect::Num { entity, key, .. } if held && key == "mass_kg" => {
                out.extend(item_of(entity))
            }
            MatEffect::Made(m) if held => out.extend(m.from.iter().filter_map(item_of)),
            _ => {}
        }
    }
}

/// The people the thefts among family effects were done to.
fn stolen_from(effects: &[MatEffect], out: &mut Vec<TargetRef>) {
    for e in effects {
        match e {
            MatEffect::Process { then, .. } => stolen_from(then, out),
            MatEffect::Qual(q) if q.offence == Some(OffenceKind::Stole) => {
                out.extend(q.victim.clone())
            }
            _ => {}
        }
    }
}

/// Leaves each offence of an act once: `kept` has those the judge of the pipeline told already, by kind and
/// victim. Who stole a thing did not damage it as well: `stolen` are the victims of the thefts of the act. A row
/// with no offence or no victim stays.
fn once(
    effects: &mut Vec<MatEffect>,
    kept: &mut Vec<(OffenceKind, TargetRef)>,
    stolen: &[TargetRef],
) {
    effects.retain_mut(|e| match e {
        MatEffect::Process { then, .. } => {
            once(then, kept, stolen);
            true
        }
        MatEffect::Qual(q) => {
            let (Some(kind), Some(victim)) = (q.offence, q.victim.clone()) else {
                return true;
            };
            if kind == OffenceKind::Damaged && stolen.contains(&victim) {
                return false;
            }
            let row = (kind, victim);
            if kept.contains(&row) {
                return false;
            }
            kept.push(row);
            true
        }
        _ => true,
    });
}

/// The mood effect of a family row; None = no mood row, one of a being that is not a person, or
/// a symbolic one whose step has no decided size.
fn mood_of(e: &MatEffect) -> Option<Effect> {
    let (who, axis, delta) = match e {
        MatEffect::Mood { who, axis, delta } => (who, *axis, *delta),
        MatEffect::Symbolic {
            who: Some(who),
            what,
            key,
            delta,
            ..
        } if what == "mood" => {
            let (axis, delta) = fx_mood(key, delta)?;
            (who, axis, i16::try_from(delta).ok()?)
        }
        _ => return None,
    };
    Some(Effect::Mood {
        who: person_of(who)?,
        axis,
        delta,
    })
}

/// The memory source of the rows of one act (s07 3.3): its class, its actor and the person it was
/// done to, whom the rows of the family tables name by role.
fn source_of(act: &[Row]) -> Option<EffectSource> {
    let first = act.first()?;
    let target = act.iter().find_map(|r| match &r.effect {
        MatEffect::Symbolic {
            who: Some(who),
            role,
            ..
        } if matches!(role.as_str(), "patient" | "recipient") => person_of(who)
            .filter(|p| ActorId::Person(*p) != first.actor)
            .map(|_| who),
        _ => None,
    });
    effect_source(first.class.as_str(), first.actor, target)
}

fn whole_i32(x: f64) -> i32 {
    x.round().clamp(0.0, f64::from(i32::MAX)) as i32
}

/// The variant name of a family effect (the detail of a residue gap).
pub(crate) fn mat_kind(e: &MatEffect) -> &'static str {
    match e {
        MatEffect::Time { .. } => "time",
        MatEffect::Consumed { .. } => "consumed",
        MatEffect::Made(_) => "made",
        MatEffect::State { .. } => "state",
        MatEffect::Num { .. } => "num",
        MatEffect::Need { .. } => "need",
        MatEffect::Intox { .. } => "intox",
        MatEffect::Poison { .. } => "poison",
        MatEffect::PoisonCut { .. } => "poison_cut",
        MatEffect::FoulWater { .. } => "foul_water",
        MatEffect::Wound { .. } => "wound",
        MatEffect::Mood { .. } => "mood",
        MatEffect::Trace { .. } => "trace",
        MatEffect::Process { .. } => "process",
        MatEffect::Creature { .. } => "creature",
        MatEffect::Event { .. } => "event",
        MatEffect::Qual(_) => "qual",
        MatEffect::Symbolic { .. } => "symbolic",
        MatEffect::Matter { .. } => "matter",
        MatEffect::Fallen { .. } => "fallen",
        MatEffect::Perceived { .. } => "perceived",
        MatEffect::Ended { .. } => "ended",
        MatEffect::Port(_) => "port",
    }
}

/// Whether a row takes from, or comes out of, the material its act uses up, so that it cannot
/// happen without that material: what is eaten or drunk with all it does to the eater (a `Mood`
/// row is the taste of the food), what is cut or poured, and the products. With a product (`makes`) also the
/// use of the other inputs: a product that is not made uses up nothing. When the act pours one thing into another
/// (`pours`), the marks and the new name that come of it need what is poured; the heat of a fire does not. A
/// negative need is the effort of the act, spent in any case.
fn from_material(e: &MatEffect, makes: bool, pours: bool) -> bool {
    match e {
        MatEffect::Need { delta, .. } => *delta > 0.0,
        MatEffect::Intox { .. }
        | MatEffect::Poison { .. }
        | MatEffect::FoulWater { .. }
        | MatEffect::Mood { .. }
        | MatEffect::Made(_) => true,
        MatEffect::Consumed { .. } => makes,
        MatEffect::Num { key, .. } => makes && key == "mass_kg",
        MatEffect::Matter { op, .. } => match op {
            MatterOp::Swallow { .. } | MatterOp::Cut { .. } | MatterOp::Pour { .. } => true,
            MatterOp::Mark { .. } | MatterOp::Become { .. } => pours,
            MatterOp::Heat { .. } => false,
        },
        _ => false,
    }
}

/// The variant name of a pipeline effect (the detail of a `world.acts.effect` gap).
pub(crate) fn act_kind(e: &ActEffect) -> &'static str {
    match e {
        ActEffect::StateChange { .. } => "state_change",
        ActEffect::Made { .. } => "made",
        ActEffect::Trace { .. } => "trace",
        ActEffect::Wound { .. } => "wound",
        ActEffect::Hit { .. } => "hit",
        ActEffect::Hold { .. } => "hold",
        ActEffect::Drop { .. } => "drop",
        ActEffect::MoveEntity { .. } => "move_entity",
        ActEffect::MoveSelf { .. } => "move_self",
        ActEffect::Posture { .. } => "posture",
        ActEffect::Need { .. } => "need",
        ActEffect::Signal { .. } => "signal",
        ActEffect::Learn { .. } => "learn",
        ActEffect::Practice { .. } => "practice",
        ActEffect::OwnerChange { .. } => "owner_change",
        ActEffect::Obligation { .. } => "obligation",
        ActEffect::Found { .. } => "found",
        ActEffect::Wait { .. } => "wait",
        ActEffect::ProcessControl { .. } => "process_control",
        ActEffect::SkillUsed { .. } => "skill_used",
        ActEffect::Time { .. } => "time",
    }
}

/// A fact key from an act topic: the topic itself when it is a dotted key, else its characters
/// outside `[a-z0-9_.:-]` replaced by `_`, under "acts.".
pub fn fact_key(topic: &str) -> Option<FactId> {
    if let Ok(f) = FactId::new(topic) {
        return Some(f);
    }
    let clean: String = topic
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    FactId::new(format!("acts.{clean}")).ok()
}

impl<S: EventStore> Engine<S> {
    pub(super) fn apply_one(&mut self, e: Effect, at: Instant) -> bool {
        self.apply_all(e.kind(), std::slice::from_ref(&e), None, at)
    }

    /// Applies a batch as one; a refused one is the gap `world.acts.residue.apply` under `what`.
    fn apply_all(
        &mut self,
        what: &str,
        fx: &[Effect],
        src: Option<&EffectSource>,
        at: Instant,
    ) -> bool {
        match we_sim::apply_effects(&mut self.st, &self.or, fx, src, at) {
            Ok(ev) => {
                self.log_sim(ev);
                true
            }
            Err(err) => {
                self.gap("world.acts.residue.apply", format!("{what}:{err}"));
                false
            }
        }
    }

    /// Routes the residue of an act: its rows go to the sink, at once or when they are due. The mass of each thing
    /// the held rows use up is kept until they land, as the rows that land at once leave it. `port` serves the
    /// element port calls that run at once.
    fn route_act(
        &mut self,
        r: &Residue,
        now_s: f64,
        port: Option<&mut dyn ElementPort>,
        sink: &mut WorldSink,
    ) {
        let mut things = BTreeSet::new();
        held_things(&r.effects, false, &mut things);
        for id in things {
            let Some((had, dry)) = self.st.items.get(id).map(|it| (it.mass_kg, dry_kg(it))) else {
                continue;
            };
            let mut kg = had;
            for e in &r.effects {
                if let Some((_, used)) = used_of(e).filter(|(thing, _)| item_of(thing) == Some(id))
                {
                    kg -= used.unwrap_or(kg).max(0.0);
                }
                if let MatEffect::Num { entity, key, value } = e {
                    if key == "mass_kg" && item_of(entity) == Some(id) {
                        kg = *value;
                    }
                }
            }
            let kg = kg.max(0.0);
            self.acts_ext.planned_kg.insert((r.seq, id), kg);
            if let Some(dry) = dry.filter(|_| had > 0.0) {
                self.acts_ext
                    .planned_dry_kg
                    .insert((r.seq, id), dry * kg / had);
            }
        }
        self.acts_ext.router.route(r, now_s, port, sink);
    }

    /// Uses up `kg` of an item, None = all of it, and books where its matter went; the water a used-up vessel held
    /// goes with it. False = there is no such item (any more).
    pub(super) fn use_up(&mut self, id: ItemId, kg: Option<f64>, to: Sink) -> bool {
        let was = self.st.use_up(id, kg, to);
        self.forget_water(id);
        was
    }

    /// Forgets the water in a vessel that is no more.
    fn forget_water(&mut self, id: ItemId) {
        if self.st.items.get(id).is_none() {
            self.acts_ext.elements.water.remove(&id);
        }
    }

    /// The mass left of an item; with less than `MASS_EPS_KG` left it is gone. What is missing is used up. A thing
    /// of known matter does not grow by a number: that is a gap. False = there is no such item (any more).
    #[must_use]
    pub(super) fn set_mass(&mut self, id: ItemId, left_kg: f64) -> bool {
        let Some(it) = self.st.items.get_mut(id) else {
            return false;
        };
        if !(left_kg.is_finite() && left_kg > MASS_EPS_KG) {
            return self.use_up(id, None, Sink::Used);
        }
        let used = it.mass_kg - left_kg;
        if used > 0.0 {
            return self.use_up(id, Some(used), Sink::Used);
        }
        if it.lump.is_none() {
            it.mass_kg = left_kg;
        } else if used < 0.0 {
            self.gap(
                "world.acts.residue",
                format!("{id:?}: more mass from nowhere"),
            );
        }
        true
    }

    /// One operation on the matter of a thing, as it is now. Returns how it came out of the heat, when it had to be
    /// cooked through.
    fn work_matter(
        &mut self,
        row: &Row,
        thing: &TargetRef,
        op: &MatterOp,
        at: Instant,
    ) -> Option<Degree> {
        let what = mat_kind(&row.effect);
        let Some(id) = item_of(thing) else {
            self.gap(
                "world.acts.residue",
                format!("{what}: {} is no item", ent_key(thing)),
            );
            return None;
        };
        let gone = |x: ItemId| self.st.items.get(x).is_none();
        let poured = match op {
            MatterOp::Pour { from: Some(f), .. } => item_of(f),
            _ => None,
        };
        if gone(id) || poured.is_some_and(gone) {
            self.late(row);
            return None;
        }
        let heated = match self.matter_op(id, op, row.actor, at) {
            Ok(heated) => heated,
            Err(why) => {
                self.gap("world.acts.residue", format!("{what}: {why}"));
                None
            }
        };
        for x in std::iter::once(id).chain(poured) {
            self.forget_water(x);
        }
        // What nobody wanted cooked is neither done nor spoiled.
        let cooked = matches!(
            op,
            MatterOp::Heat {
                done_k: Some(_),
                ..
            }
        );
        heated.filter(|_| cooked).map(|h| match h {
            Heated::Through => Degree::Success,
            Heated::Under => Degree::Failure,
            Heated::Burnt => Degree::BadFailure,
        })
    }

    /// Animals that died by an act lie down as matter at the place the family names, else where the actor stands,
    /// else in the open country of his settlement.
    fn lay_fallen(&mut self, row: &Row) {
        use we_sim::remains::{lay_animal, BeastDead, Spot};
        let MatEffect::Fallen {
            species,
            kg,
            count,
            place,
            owner,
            died_min,
            ..
        } = &row.effect
        else {
            return;
        };
        if !(kg.is_finite() && *kg > 0.0) {
            self.gap(
                "world.acts.residue",
                format!("fallen: {species} has no mass"),
            );
            return;
        }
        let here = match place {
            TargetRef::Place(p) => Some(*p),
            _ => self.st.whereabouts.place_of(row.actor),
        };
        let site = row
            .actor
            .person()
            .and_then(|p| self.st.people.get(p))
            .map(|p| p.core.site);
        let died = Instant::at_minute(*died_min);
        for _ in 0..*count {
            let spot = match (here, site) {
                (Some(holder), _) => Spot::At(ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder,
                    pos: None,
                }),
                (None, Some(site)) => Spot::Site(site),
                (None, None) => {
                    self.gap(
                        "world.acts.residue",
                        format!("fallen: {species} has no place"),
                    );
                    return;
                }
            };
            let dead = BeastDead {
                species: species.clone(),
                kg: *kg,
                fat_kg: None,
                eaten_kg: 0.0,
                kelvin: None,
                owner: *owner,
                died,
            };
            let item = lay_animal(&mut self.st, dead, spot);
            self.log_sim(vec![we_sim::SimEvent::Remains {
                who: None,
                species: Some(species.clone()),
                item,
                at: died,
            }]);
        }
    }

    /// A row with nothing left to act on, as the gap `world.acts.late`.
    fn late(&mut self, row: &Row) {
        let on = match &row.effect {
            MatEffect::Consumed { thing, .. }
            | MatEffect::Matter { thing, .. }
            | MatEffect::Num { entity: thing, .. }
            | MatEffect::State { entity: thing, .. } => format!(":{}", ent_key(thing)),
            MatEffect::Made(m) => format!(":{}", m.spec),
            _ => String::new(),
        };
        self.gap(
            "world.acts.late",
            format!("{}:{}{on}", row.class.as_str(), mat_kind(&row.effect)),
        );
    }

    /// The mark `sharp` of a whetted thing, as the open state the craft engine reads back
    /// (`SHARPENED`). The contract of the act came before its residue and left the state of its last
    /// step there (`exert_force`: "moved"); a thing has one open state, and the whetting is what the
    /// act was for.
    fn whet(&mut self, row: &Row, id: ItemId, at: Instant) {
        if self.st.items.get(id).is_none() {
            self.late(row);
            return;
        }
        match StateKey::new(SHARPENED) {
            Ok(to) => {
                self.apply_one(
                    Effect::EntityState {
                        entity: TargetRef::Item(id),
                        from: None,
                        to,
                    },
                    at,
                );
            }
            Err(e) => self.gap("world.acts.residue", format!("{MARK_SHARP}: {e}")),
        }
    }

    /// What an act that makes things takes of each of its materials: what its rows use up of it, else as much as its
    /// products weigh. Read before the first row lands.
    fn material_of(&self, act: &[Row]) -> Material {
        let made: Vec<(&MadeThing, f64)> = act
            .iter()
            .filter_map(|r| match &r.effect {
                MatEffect::Made(m) if m.from.iter().any(|e| item_of(e).is_some()) => {
                    Some((m, made_kg(m)? * f64::from(m.count.max(1))))
                }
                _ => None,
            })
            .collect();
        let planned: f64 = made.iter().map(|(_, kg)| kg).sum();
        let from: BTreeSet<ItemId> = made
            .iter()
            .flat_map(|(m, _)| m.from.iter().filter_map(item_of))
            .collect();
        let mut free = BTreeMap::new();
        for id in from {
            let Some(has) = self.st.items.get(id).map(|it| it.mass_kg) else {
                continue;
            };
            let mut used: Option<f64> = None;
            for r in act {
                match &r.effect {
                    MatEffect::Num { entity, key, value }
                        if key == "mass_kg" && item_of(entity) == Some(id) =>
                    {
                        used = Some(used.unwrap_or(0.0) + (has - value).max(0.0));
                    }
                    MatEffect::Consumed { thing, kg, .. } if item_of(thing) == Some(id) => {
                        used = Some(used.unwrap_or(0.0) + kg.unwrap_or(has).max(0.0));
                    }
                    _ => {}
                }
            }
            free.insert(id, used.unwrap_or(planned).min(has));
        }
        let have: f64 = free.values().sum();
        Material {
            share: if planned > have { have / planned } else { 1.0 },
            free,
            taken: BTreeMap::new(),
        }
    }

    /// `kg` for one product out of the things it is made of, from each by what the act has left of it: a thing that goes
    /// over whole as itself, of any other a part of its own. Empty = nothing is left of them.
    fn parts_of(
        &mut self,
        from: &[ItemId],
        kg: f64,
        stock: &mut Material,
        at: Instant,
    ) -> Vec<ItemId> {
        let free: Vec<(ItemId, f64)> = from
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|id| Some((*id, *stock.free.get(id)?)))
            .filter(|(_, kg)| *kg > 0.0)
            .collect();
        let have: f64 = free.iter().map(|(_, kg)| kg).sum();
        if !(have > 0.0) {
            return Vec::new();
        }
        let share = (kg / have).min(1.0);
        let mut parts = Vec::new();
        for (id, left) in free {
            let take = left * share;
            stock.free.insert(id, left - take);
            if let Some(part) = self.split_off(id, take, at) {
                *stock.taken.entry(id).or_insert(0.0) += take;
                parts.push(part);
            }
        }
        parts
    }

    /// So many kg of a thing as a thing of its own beside it, of the same matter; the thing itself when that is all of
    /// it. None = there is no such thing.
    fn split_off(&mut self, id: ItemId, kg: f64, at: Instant) -> Option<ItemId> {
        self.bring_item(id, at);
        let it = self.st.items.get_mut(id)?;
        if !(kg < it.mass_kg - MASS_EPS_KG) {
            return Some(id);
        }
        let part = match it.lump.clone() {
            Some(mut rest) => {
                let part = rest.take(kg / it.mass_kg, &BTreeMap::new());
                it.set_lump(rest);
                Some(part)
            }
            None => {
                it.mass_kg -= kg;
                None
            }
        };
        let (kind, spec, size) = (it.kind, it.spec.clone(), it.size);
        let (lies, owner) = (it.at.clone(), it.owner);
        let new = self
            .st
            .items
            .create(&mut self.st.ids, kind, spec, kg, size, lies, owner);
        if let (Some(it), Some(part)) = (self.st.items.get_mut(new), part) {
            it.set_lump(part);
        }
        Some(new)
    }

    /// A thing a family act made: `count` items of `kg` each at the place the family names,
    /// else where the maker stands. A thing with a make-up has its matter from its birth (`we_sim::effects::fill`);
    /// one of the land that is eaten under another name (rye as grain) gets the make-up of that food here. The
    /// marks (`mark:poisonous`) go on the matter. Made of things of the world it is their matter (`parts_of`) and
    /// weighs no more than they give; what is over of them the rows of the act use up. An item record has no field for the
    /// numeric notes (`lot`, `grain_kg`), for other tags (`quality:fine`) and for the marks of a thing without a make-up: each is a gap.
    fn make_thing(&mut self, actor: ActorId, m: &MadeThing, stock: &mut Material, at: Instant) {
        let Ok(spec) = SpecKey::new(m.spec.as_str()) else {
            self.gap("world.acts.residue", format!("made: bad spec {}", m.spec));
            return;
        };
        let place = match &m.at {
            Some(TargetRef::Place(p)) => Some(*p),
            _ => self.st.whereabouts.place_of(actor),
        };
        let Some(place) = place else {
            self.gap(
                "world.acts.residue",
                format!("made: {} has no place", m.spec),
            );
            return;
        };
        let known = we_space::items::mass_of(spec.as_str());
        let Some(planned) = made_kg(m) else {
            self.gap(
                "world.acts.residue",
                format!("made: {} has no mass", m.spec),
            );
            return;
        };
        let eaten_as = we_acts_material::land::food_key(spec.as_str());
        let foods = &we_acts_material::food::data().foods;
        let kind = if eaten_as.is_some() || foods.contains_key(spec.as_str()) {
            ItemKind::Food
        } else {
            we_sim::gear::spec(spec.as_str()).map_or(ItemKind::Misc, we_sim::gear::item_kind)
        };
        let own = makeup::of(spec.as_str()).is_some();
        let made_as = eaten_as.filter(|k| !own && makeup::of(k).is_some());
        for key in m.notes.keys() {
            self.gap(
                "world.acts.residue",
                format!("made: {} keeps no {key}", m.spec),
            );
        }
        let mut marks: BTreeSet<String> = BTreeSet::new();
        for tag in &m.tags {
            match tag.strip_prefix("mark:") {
                Some(mark) if own || made_as.is_some() => {
                    marks.insert(mark.to_string());
                }
                _ => self.gap(
                    "world.acts.residue",
                    format!("made: {} keeps no {tag}", m.spec),
                ),
            }
        }
        let by = m.owner.unwrap_or(actor);
        let materials: Vec<ItemId> = m.from.iter().filter_map(item_of).collect();
        for _ in 0..m.count.max(1) {
            let (mut mass_kg, mut from) = (planned, Vec::new());
            if !materials.is_empty() {
                mass_kg *= stock.share;
                from = self.parts_of(&materials, mass_kg, stock, at);
                if from.is_empty() {
                    self.gap(
                        "world.acts.late",
                        format!("made: nothing is left to make {} of", m.spec),
                    );
                    return;
                }
            }
            let parts = from.clone();
            let before: std::collections::BTreeSet<ItemId> =
                self.st.items.iter().map(|i| i.id).collect();
            let ts = ThingSpec {
                spec: spec.clone(),
                kind,
                mass_kg,
                from,
                state: ItemState::Whole,
            };
            if !self.apply_one(
                Effect::ItemMade {
                    spec: ts,
                    by,
                    at: place,
                },
                at,
            ) {
                // The act used it up all the same.
                for part in parts {
                    self.use_up(part, None, Sink::Used);
                }
                return;
            }
            for part in parts {
                self.forget_water(part);
            }
            let new: Vec<ItemId> = self
                .st
                .items
                .iter()
                .map(|i| i.id)
                .filter(|i| !before.contains(i))
                .collect();
            if let [id] = new.as_slice() {
                self.give_matter(*id, made_as, &marks, at);
            }
            if let (None, [id]) = (known, new.as_slice()) {
                // No reference size for the spec: sized by the mass class of a hand thing.
                if let Some(it) = self.st.items.get_mut(*id) {
                    it.size = ItemSize::Small;
                }
            }
        }
    }

    /// The matter of a thing just made that its birth could not give, when it was made of nothing named or of things
    /// without a matter of their own (`made_as`: the row of the make-up table it is made of), and the marks of its
    /// making.
    fn give_matter(
        &mut self,
        id: ItemId,
        made_as: Option<&str>,
        marks: &BTreeSet<String>,
        at: Instant,
    ) {
        let Some(it) = self.st.items.get_mut(id) else {
            return;
        };
        if let Some(key) = made_as.filter(|_| it.lump.is_none()) {
            if let Some(lump) = Lump::of_spec(key, it.mass_kg, None, at) {
                self.st.matter_out.came(Sink::Made, &lump.stuff);
                it.set_lump(lump);
            }
        }
        if marks.is_empty() {
            return;
        }
        match it.lump.as_mut() {
            Some(lump) => lump.marks.extend(marks.iter().cloned()),
            None => {
                let list: Vec<&str> = marks.iter().map(String::as_str).collect();
                let about = format!("made: {} keeps no {}", it.spec.as_str(), list.join(", "));
                self.gap("world.acts.residue", about);
            }
        }
    }

    /// Applies routed residue rows in order, each to the store that owns it. The moods of one act
    /// follow its other rows as one batch: s07 3.3 gives one memory per person and act, of the
    /// kind of the act, weighed by the summed deltas. Returns how those acts came out whose rows say it.
    pub(crate) fn apply_residue(&mut self, rows: Vec<Row>, at: Instant) -> Vec<ActEnd> {
        let mut ends = Vec::new();
        for act in rows.chunk_by(|a, b| a.seq == b.seq && a.actor == b.actor) {
            let left = self.rows_left(act);
            let degree = self.apply_act_rows(&left, at);
            if let (Some(degree), Some(r)) = (degree, act.first()) {
                ends.push(ActEnd {
                    actor: r.actor,
                    class: r.class.clone(),
                    degree,
                });
            }
            let moods: Vec<Effect> = left.iter().filter_map(|r| mood_of(&r.effect)).collect();
            if !moods.is_empty() {
                self.apply_all("mood", &moods, source_of(act).as_ref(), at);
            }
        }
        ends
    }

    /// The rows of one act that can still happen. An act that waited for its end planned its rows
    /// when it started: when a thing it uses up is gone by now, nobody is fed with it and nothing
    /// is made of it (as `we_sim::effects::settle_late` has it for the contract), and when only a part of what
    /// it needed is left, it does that part: it uses, feeds and makes by the share of the scarcest thing
    /// (`share_left`). Things of a craft are whole pieces: less than one is none, and then nothing is used up.
    /// Each row left out is a gap. What the act itself uses up on the way does not count: the things are
    /// looked up before its first row is applied.
    fn rows_left(&mut self, act: &[Row]) -> Vec<Row> {
        let makes = act.iter().any(|r| matches!(r.effect, MatEffect::Made(_)));
        let pours = act.iter().any(|r| {
            matches!(
                r.effect,
                MatEffect::Matter {
                    op: MatterOp::Pour { .. },
                    ..
                }
            )
        });
        let held = act.iter().any(|r| r.held);
        let gone = |e: &TargetRef| item_of(e).is_some_and(|id| self.st.items.get(id).is_none());
        let lacking = act.iter().any(|r| match &r.effect {
            MatEffect::Consumed { thing, .. } => gone(thing),
            MatEffect::Matter { thing, op } => match op {
                MatterOp::Swallow { .. } | MatterOp::Cut { .. } => gone(thing),
                MatterOp::Pour { from, .. } => gone(thing) || from.as_ref().is_some_and(gone),
                _ => false,
            },
            MatEffect::Made(m) => m.from.iter().any(gone),
            _ => false,
        });
        let mut share = if lacking { 0.0 } else { 1.0 };
        if held && !lacking {
            share = self.share_left(act);
        }
        let pieces = |n: u32| (f64::from(n.max(1)) * share + 1e-9).floor() as u32;
        let by_piece = |r: &Row| r.class.as_str().starts_with("craft.");
        let no_piece = act.iter().any(|r| {
            by_piece(r) && matches!(&r.effect, MatEffect::Made(m) if pieces(m.count) == 0)
        });
        if share <= 0.0 || no_piece {
            let (out, left): (Vec<&Row>, Vec<&Row>) = act
                .iter()
                .partition(|r| from_material(&r.effect, makes, pours));
            for row in out {
                self.late(row);
            }
            return left.into_iter().map(|r| self.shrunk(r)).collect();
        }
        let mut left: Vec<Row> = act.iter().map(|r| self.shrunk(r)).collect();
        if share < 1.0 {
            for row in &mut left {
                let whole = by_piece(row);
                match &mut row.effect {
                    MatEffect::Consumed { kg: Some(kg), .. }
                    | MatEffect::Matter {
                        op: MatterOp::Swallow { kg } | MatterOp::Pour { kg, .. },
                        ..
                    } => *kg *= share,
                    MatEffect::Need { delta, .. } if *delta > 0.0 => *delta *= share,
                    MatEffect::Intox { ethanol_g, .. } => *ethanol_g *= share,
                    MatEffect::Made(m) if whole => m.count = pieces(m.count),
                    MatEffect::Made(m) => m.kg *= share,
                    _ => {}
                }
            }
        }
        left
    }

    /// The share of a held act that what is left of its materials allows, 0..=1: the least over the things it
    /// uses up of their mass now over what it planned to use of them. A thing used whole, or only named by what is
    /// made of it, was to be used as it was when the act started. Water that dried out of it since counts as still
    /// there: nobody took it.
    fn share_left(&mut self, act: &[Row]) -> f64 {
        let seq = act.first().map_or(0, |r| r.seq);
        // None = used whole.
        let mut uses: BTreeMap<ItemId, Option<f64>> = BTreeMap::new();
        for r in act {
            if let Some((thing, kg)) = used_of(&r.effect) {
                if let Some(id) = item_of(thing) {
                    let sum = uses.entry(id).or_insert(Some(0.0));
                    *sum = sum.zip(kg).map(|(a, b)| a + b.max(0.0));
                }
            }
        }
        for r in act {
            if let MatEffect::Made(m) = &r.effect {
                for id in m.from.iter().filter_map(item_of) {
                    uses.entry(id).or_insert(None);
                }
            }
        }
        let mut share = 1.0_f64;
        for (id, kg) in uses {
            let had = self.acts_ext.planned_kg.get(&(seq, id)).copied();
            let had_dry = self.acts_ext.planned_dry_kg.get(&(seq, id)).copied();
            let it = self.st.items.get(id);
            let mut now = it.map_or(0.0, |it| it.mass_kg);
            if let (Some(had), Some(had_dry), Some(dry)) = (had, had_dry, it.and_then(dry_kg)) {
                if had_dry > 0.0 {
                    now = now.max(had * dry / had_dry);
                }
            }
            let Some(planned) = kg.or(had) else {
                self.gap(
                    "world.acts.residue",
                    format!("{id:?}: no mass its use was planned from"),
                );
                continue;
            };
            if planned > MASS_EPS_KG {
                // Less than a gram short is not short.
                share = share.min(if now + MASS_EPS_KG >= planned {
                    1.0
                } else {
                    now / planned
                });
            }
        }
        share.max(0.0)
    }

    /// A row as it applies now: a held new mass of a thing was planned from the mass it had, and others may have
    /// taken of it since, so it is the same share of what is left.
    fn shrunk(&self, row: &Row) -> Row {
        let mut row = row.clone();
        if let (true, MatEffect::Num { entity, key, value }) = (row.held, &mut row.effect) {
            if let Some(id) = item_of(entity).filter(|_| key == "mass_kg") {
                let planned = self
                    .acts_ext
                    .planned_kg
                    .get(&(row.seq, id))
                    .copied()
                    .filter(|kg| *kg > 0.0);
                if let (Some(planned), Some(it)) = (planned, self.st.items.get(id)) {
                    *value *= it.mass_kg / planned;
                }
            }
        }
        row
    }

    /// The body of `who` at `at`, brought there first.
    fn body_at(&mut self, who: PersonId, at: Instant) -> bool {
        let ev = we_sim::daily::catch_up_person(&mut self.st, &self.or, who, at);
        self.log_sim(ev);
        self.st
            .people
            .get(who)
            .is_some_and(|p| p.core.alive && p.body.is_some())
    }

    /// The poisoning a meal gave somebody goes to his body, on the body's own clock.
    fn poison(&mut self, who: PersonId, x: &we_acts_material::common::FoodPoison, at: Instant) {
        use we_acts_material::common::{PoisonAgent, PoisonSeverity};
        if !self.body_at(who, at) {
            return;
        }
        let Some(b) = self.st.people.get_mut(who).and_then(|p| p.body.as_mut()) else {
            return;
        };
        let course = we_body::illness::FoodPoisoning {
            from_min: b.now_min(),
            onset_min: x.onset_min as f64,
            duration_min: x.duration_min as f64,
            fluid_ml: x.fluid_ml,
            severe: x.severity == PoisonSeverity::Severe,
            spoiled: x.agent == PoisonAgent::Spoiled,
            food: x.food.clone(),
            told: false,
        };
        if !b.eat_poison(course) {
            self.gap("world.acts.residue", "poison: bad course");
        }
    }

    /// Foul water was drunk: the body rolls what comes of it, for the local day the water is foul on. None (the day
    /// turned while he drank) = nothing.
    fn foul_water(&mut self, who: PersonId, at: Instant) {
        if !self.body_at(who, at) {
            return;
        }
        let Some(site) = self.st.people.get(who).map(|p| p.core.site) else {
            return;
        };
        let Some(day) = we_sim::illness::water_fouled(&self.st, &self.or, site, at) else {
            return;
        };
        let day_min = self.st.step_ctx(who, at).day_min;
        let ill = self
            .st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .and_then(|b| b.expose_water(day, day_min, &self.or.body));
        if let Some(id) = ill {
            let illness = we_sim::illness::name_of(id, &self.or.body);
            self.log_sim(vec![we_sim::SimEvent::FellIll { who, illness }]);
        }
    }

    /// The occupation somebody learns the trade of: that of his teacher, the actor of the act done to him, else
    /// his own.
    fn trade_skill(&self, who: PersonId, by: ActorId) -> Option<SkillId> {
        let master = by.person().unwrap_or(who);
        let job = self.st.people.get(master)?.core.occupation.as_ref()?;
        we_mind::mind::occupations::occupation(job.as_str())?
            .skills
            .first()
            .copied()
    }

    /// The rows of body-care and trades that say in words what has a store in the world: a cleaned body, a tie
    /// between two people, a skill practised. False = no such row.
    fn symbolic(&mut self, row: &Row, at: Instant) -> bool {
        let MatEffect::Symbolic {
            who,
            what,
            key,
            delta,
            ..
        } = &row.effect
        else {
            return false;
        };
        let Some(who) = who.as_ref().and_then(person_of) else {
            return false;
        };
        match (what.as_str(), key.as_str(), delta.as_str()) {
            ("state", "body.clean", "restore" | "improve") => {
                self.apply_one(
                    Effect::Need {
                        who,
                        need: NeedKey::Hygiene,
                        delta: 1,
                    },
                    at,
                );
            }
            ("tie", "actor", d) => {
                let Some(by) = row.actor.person().filter(|b| *b != who) else {
                    return false;
                };
                // [unverified]
                let (scale, delta) = match d {
                    "warm" => (TieScale::Close, 2),
                    "resent" => (TieScale::Grudge, 4),
                    "respect_down" => (TieScale::Respect, -3),
                    _ => return false,
                };
                self.apply_one(
                    Effect::Tie {
                        a: who,
                        b: by,
                        scale,
                        delta,
                    },
                    at,
                );
            }
            ("skill", k @ ("athletics" | "trade"), d) => {
                let skill = if k == "athletics" {
                    Some(SkillId::ATHLETICS)
                } else {
                    self.trade_skill(who, row.actor)
                };
                match (skill, d) {
                    (Some(skill), "practice") => {
                        self.apply_one(
                            Effect::Skill {
                                who,
                                skill,
                                mark: true,
                            },
                            at,
                        );
                    }
                    (Some(_), _) => self.gap(
                        "world.acts.residue",
                        format!("skill:{k}: too little to mark"),
                    ),
                    (None, _) => {
                        self.gap("world.acts.residue", format!("skill:{k}: no occupation"))
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// Route the wound-care and dosing symbolic rows of one body-care act to the patient's body: one
    /// care path through `Effect::Aid` / `Effect::Dose` / `Effect::Antidote` with the act's rolled degree,
    /// material found and used up, and harm rows worsening the wound directly. Returns the indices of
    /// the rows handled here so `apply_act_rows` does not report them as residue gaps. Rows with no
    /// body owner (and bandages with no cloth at hand) are left unhandled so their gap stays honest.
    fn apply_body_care_rows(&mut self, act: &[Row], at: Instant) -> BTreeSet<usize> {
        let mut done = BTreeSet::new();
        let Some(first) = act.first() else {
            return done;
        };
        let degree = self
            .st
            .acts
            .log
            .iter()
            .rev()
            .find(|l| l.n == first.seq && l.actor == first.actor)
            .and_then(|l| l.degree)
            .unwrap_or(we_core::scale::Degree::Success);
        let mut fx: Vec<Effect> = Vec::new();
        let mut pressed: Vec<(PersonId, PersonId)> = Vec::new();
        for (idx, row) in act.iter().enumerate() {
            let MatEffect::Symbolic {
                who,
                what,
                key,
                delta,
                ..
            } = &row.effect
            else {
                continue;
            };
            if key == "body.dose" {
                let target = match who {
                    Some(TargetRef::Actor(a)) | Some(TargetRef::Part(a, _)) => *a,
                    _ => row.actor,
                };
                let item_id = delta
                    .strip_prefix("add:")
                    .and_then(|s| s.strip_prefix('t'))
                    .and_then(|n| n.parse::<u64>().ok())
                    .map(ItemId)
                    .or_else(|| {
                        act.iter().find_map(|r| match &r.effect {
                            MatEffect::Consumed { thing, .. } => item_of(thing),
                            _ => None,
                        })
                    });
                let Some(iid) = item_id else { continue };
                let Some(spec) = self
                    .st
                    .items
                    .get(iid)
                    .map(|it| it.spec.as_str().to_string())
                else {
                    continue;
                };
                let table = self.or.body.cfg.substances.as_ref();
                let use_row = table.and_then(|t| t.get(&spec)).cloned();
                let Some(use_row) = use_row else { continue };
                match use_row {
                    we_contracts::substances::SubstanceUse::Drug {
                        substance, dose_mg, ..
                    } => {
                        fx.push(Effect::Dose {
                            who: target,
                            substance,
                            mg: dose_mg,
                        });
                    }
                    we_contracts::substances::SubstanceUse::Antidote { substance } => {
                        let block = table
                            .and_then(|t| t.spec_of(&substance))
                            .and_then(|sp| sp.antidote.as_ref())
                            .map(|a| a.block);
                        let Some(block) = block else { continue };
                        fx.push(Effect::Antidote {
                            who: target,
                            substance,
                            block,
                        });
                    }
                    we_contracts::substances::SubstanceUse::Drink { .. } => continue,
                }
                let already_consumed = act.iter().any(|r| matches!(&r.effect, MatEffect::Consumed { thing, .. } if item_of(thing) == Some(iid)));
                if !already_consumed {
                    fx.push(Effect::ConsumeItem {
                        item: iid,
                        kg: None,
                    });
                }
                done.insert(idx);
                continue;
            }
            if what != "wound" {
                continue;
            }
            let part = match who {
                Some(TargetRef::Part(_, p)) => Some(*p),
                _ => None,
            };
            let target = match who {
                Some(TargetRef::Actor(a)) | Some(TargetRef::Part(a, _)) => *a,
                _ => continue,
            };
            let Some(pid) = target.person().filter(|p| self.body_at(*p, at)) else {
                continue;
            };
            use we_contracts::scales::{AidKind, Treatment};
            if matches!(delta.as_str(), "dirtied" | "torn_more" | "widened") {
                let wid = self
                    .st
                    .people
                    .get(pid)
                    .and_then(|p| p.body.as_ref())
                    .and_then(|b| choose_care_wound(b, AidKind::Bandage, part));
                if let (Some(wid), Some(p)) = (wid, self.st.people.get_mut(pid)) {
                    if let Some(b) = p.body.as_mut() {
                        if let Some(w) = b.wounds.iter_mut().find(|w| w.id == wid) {
                            if delta == "dirtied" {
                                w.dirty_water = true;
                                w.cleaned = false;
                            } else {
                                w.treated = Treatment::None;
                                w.bleed_ml_min *= CARE_HARM_BLEED_MULT;
                            }
                            done.insert(idx);
                        }
                    }
                }
                continue;
            }
            let (kind, row_deg, needs_bandage) = match delta.as_str() {
                "bandaged" => (AidKind::Bandage, degree, true),
                "tourniquet" => (AidKind::Tourniquet, we_core::scale::Degree::Success, false),
                "pressed" => (AidKind::Press, we_core::scale::Degree::Success, false),
                "clean" => (AidKind::Clean, degree, false),
                "clean_partly" => (AidKind::Clean, we_core::scale::Degree::Failure, false),
                "closed" => (AidKind::Debride, degree, false),
                "closed_partly" => (AidKind::Bandage, degree, true),
                _ => continue,
            };
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                continue;
            };
            let Some(wid) = choose_care_wound(b, kind, part) else {
                continue;
            };
            if needs_bandage {
                // The cloth the act itself uses up, else one at hand; one cloth serves the whole act.
                let own = act.iter().find_map(|r| match &r.effect {
                    MatEffect::Consumed { thing, .. } => item_of(thing).filter(|id| {
                        self.st.items.get(*id).is_some_and(|it| {
                            we_sim::ports::BANDAGE_SPECS.contains(&it.spec.as_str())
                        })
                    }),
                    _ => None,
                });
                let near = || we_sim::ports::bandage_item_in_reach(&self.st, row.actor, target);
                let Some(bid) = own.or_else(near) else {
                    continue;
                };
                let taken = fx
                    .iter()
                    .any(|e| matches!(e, Effect::ConsumeItem { item, .. } if *item == bid));
                if own.is_none() && !taken {
                    fx.push(Effect::ConsumeItem {
                        item: bid,
                        kg: None,
                    });
                }
            }
            fx.push(Effect::Aid {
                who: target,
                wound: wid,
                kind,
                degree: row_deg,
            });
            if kind == AidKind::Press {
                pressed.extend(row.actor.person().map(|by| (by, pid)));
            }
            done.insert(idx);
        }
        if !fx.is_empty() {
            self.apply_all("body_care", &fx, None, at);
        }
        // The hands stay on the wound, as those of anybody else (`we_sim::action::PRESS`).
        let seconds = f64::from(self.or.mind.agency.press_minutes) * 60.0;
        for (by, on) in pressed {
            let helper = self.st.people.get(by).and_then(|p| p.body.as_ref());
            let hands = helper
                .filter(|b| b.vit.conscious())
                .map_or([false; 2], |b| b.hands_work());
            if let Some(b) = self.st.people.get_mut(on).and_then(|p| p.body.as_mut()) {
                b.hold_pressure(hands, by == on, seconds);
            }
        }
        done
    }

    /// The rows of one act but its moods. The offences come first: the thing is still the victim's then. The care of a
    /// body follows them, before the rows that use its things up. What uses up a thing the act makes something of comes
    /// last: it takes what the products left of it. Returns how the act came out, when a row says it.
    fn apply_act_rows(&mut self, act: &[Row], at: Instant) -> Option<Degree> {
        let mut stock = self.material_of(act);
        let mut end: Option<Degree> = None;
        let is_qual = |r: &Row| matches!(r.effect, MatEffect::Qual(_));
        let of_stock: BTreeSet<ItemId> = stock.free.keys().copied().collect();
        let uses_stock = |r: &Row| {
            let thing = match &r.effect {
                MatEffect::Consumed { thing, .. } => thing,
                MatEffect::Num { entity, key, .. } if key == "mass_kg" => entity,
                _ => return false,
            };
            item_of(thing).is_some_and(|id| of_stock.contains(&id))
        };
        let turn = |r: &Row| {
            if is_qual(r) {
                0
            } else if uses_stock(r) {
                2
            } else {
                1
            }
        };
        let mut ordered: Vec<(usize, &Row)> = act.iter().enumerate().collect();
        ordered.sort_by_key(|(_, r)| turn(r));
        let mut cared: Option<BTreeSet<usize>> = None;
        for (i, row) in ordered {
            if !is_qual(row) {
                if cared.is_none() {
                    cared = Some(self.apply_body_care_rows(act, at));
                }
                if cared.as_ref().is_some_and(|c| c.contains(&i)) {
                    continue;
                }
            }
            if mood_of(&row.effect).is_some() {
                continue;
            }
            let unrouted = |e: &MatEffect| match e {
                MatEffect::Symbolic { what, key, .. } => {
                    format!("{:?}:{}:{what}:{key}", row.owner, mat_kind(e)).to_lowercase()
                }
                _ => format!("{:?}:{}", row.owner, mat_kind(e)).to_lowercase(),
            };
            match &row.effect {
                // Charged by the pipeline.
                MatEffect::Time { .. } => {}
                MatEffect::Need { who, need, delta } => match (person_of(who), need) {
                    // Spent, not taken in: a contract need would mark a meal or a drink now. The effort of
                    // land work is charged by the MET of the act.
                    (Some(_), _) if *delta < 0.0 => {
                        if !row.class.as_str().starts_with("land.") {
                            self.gap(
                                "world.acts.residue",
                                format!("{}:{need:?}:spent", unrouted(&row.effect)).to_lowercase(),
                            );
                        }
                    }
                    // Nothing taken in and nothing spent (a step that took no time).
                    (Some(_), _) if *delta == 0.0 => {}
                    // Everything a mouth takes goes one way; whether water was foul has a row of its own.
                    (Some(p), kind) => {
                        use we_sim::effects::Intake;
                        let x = match kind {
                            NeedKind::Kcal => Intake {
                                kcal: *delta,
                                ..Intake::default()
                            },
                            NeedKind::Ml | NeedKind::ItemMl => Intake {
                                water_ml: *delta,
                                drink: true,
                                ..Intake::default()
                            },
                            NeedKind::FoodMl => Intake {
                                water_ml: *delta,
                                ..Intake::default()
                            },
                            NeedKind::SeaMl => Intake {
                                water_ml: *delta,
                                sea: true,
                                drink: true,
                                ..Intake::default()
                            },
                        };
                        let ev = we_sim::effects::take_in(&mut self.st, &self.or, p, x, at);
                        self.log_sim(ev);
                    }
                    (None, _) => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Intox {
                    who: TargetRef::Actor(a),
                    ethanol_g,
                } => {
                    self.apply_one(
                        Effect::Intox {
                            who: *a,
                            ethanol_g: ethanol_g.max(0.0),
                        },
                        at,
                    );
                }
                MatEffect::Poison { who, poison } if person_of(who).is_some() => {
                    if let Some(p) = person_of(who) {
                        self.poison(p, poison, at);
                    }
                }
                MatEffect::PoisonCut { who, share } if person_of(who).is_some() => {
                    if let Some(p) = person_of(who).filter(|p| self.body_at(*p, at)) {
                        if let Some(b) = self.st.people.get_mut(p).and_then(|x| x.body.as_mut()) {
                            // False: there was nothing to cut.
                            b.cut_poison(*share);
                        }
                    }
                }
                MatEffect::FoulWater { who } if person_of(who).is_some() => {
                    if let Some(p) = person_of(who) {
                        self.foul_water(p, at);
                    }
                }
                // What the senses said of a thing, one fact per sense and thing.
                MatEffect::Perceived {
                    who: ActorId::Person(p),
                    channel,
                    tag,
                    thing: Some(t),
                } => {
                    if let (Some(strength), Some(id)) = (rot_strength(tag), item_of(t)) {
                        self.tell_rot(*p, id, strength);
                    }
                    match fact_key(&format!("acts.{}.{}", channel.key(), t.fact_word())) {
                        Some(fact) => {
                            let fact = FactRef {
                                fact,
                                value: SimpleValue::text(tag.as_str()),
                                topic: None,
                            };
                            let source = KnowSource {
                                kind: MemorySource::Seen,
                                from: None,
                            };
                            self.apply_one(
                                Effect::Learn {
                                    who: *p,
                                    fact,
                                    source,
                                },
                                at,
                            );
                        }
                        None => self.gap("world.acts.residue", unrouted(&row.effect)),
                    }
                }
                // A world item is one thing: a use without a mass (whole, or by count) takes it.
                MatEffect::Consumed { thing, kg, .. } => match item_of(thing) {
                    Some(id) => {
                        // What went over into a product is used already.
                        let made = stock.taken.get_mut(&id);
                        let gone_over = made.is_some();
                        let kg = kg.map(|k| {
                            let done = made.map_or(0.0, |m| {
                                let done = m.min(k.max(0.0));
                                *m -= done;
                                done
                            });
                            k.max(0.0) - done
                        });
                        let left = self
                            .st
                            .items
                            .get(id)
                            .map(|it| kg.map_or(0.0, |k| it.mass_kg - k));
                        let there = left.is_some_and(|kg| self.set_mass(id, kg));
                        if !there && !gone_over {
                            self.late(row);
                        }
                    }
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Made(m) => self.make_thing(row.actor, m, &mut stock, at),
                MatEffect::Matter { thing, op } => {
                    end = worse(end, self.work_matter(row, thing, op, at));
                }
                MatEffect::Ended { degree, .. } => match Degree::from_value(*degree) {
                    Some(d) => end = worse(end, Some(d)),
                    None => self.gap(
                        "world.acts.residue",
                        format!("{}:{degree}", unrouted(&row.effect)),
                    ),
                },
                MatEffect::Fallen { .. } => self.lay_fallen(row),
                MatEffect::Num { entity, key, value } => match (item_of(entity), key.as_str()) {
                    (Some(id), "mass_kg") => {
                        let gone_over = stock.taken.contains_key(&id);
                        // The products may have taken a grain more than was to go.
                        let has = self.st.items.get(id).map_or(0.0, |it| it.mass_kg);
                        let left = if gone_over { value.min(has) } else { *value };
                        if !self.set_mass(id, left) && !gone_over {
                            self.late(row);
                        }
                    }
                    (_, k) => self.gap(
                        "world.acts.residue",
                        format!("{}:{k}", unrouted(&row.effect)),
                    ),
                },
                MatEffect::State { entity, key, .. } if key == MARK_SHARP => {
                    match item_of(entity) {
                        Some(id) => self.whet(row, id, at),
                        None => self.gap("world.acts.residue", unrouted(&row.effect)),
                    }
                }
                MatEffect::Qual(q) => {
                    let victim = q.victim.as_ref().and_then(person_of);
                    match (q.offence, q.actor.person()) {
                        (Some(kind), Some(actor)) if victim != Some(actor) => {
                            let taken = q
                                .thing
                                .as_ref()
                                .and_then(item_of)
                                .map(Taken::Item)
                                .into_iter()
                                .collect();
                            self.apply_one(
                                Effect::Offence {
                                    kind,
                                    actor,
                                    victim,
                                    taken,
                                },
                                at,
                            );
                        }
                        // A qualification with no law key is a label, not an offence.
                        _ => {}
                    }
                }
                // Work the family engine left to the world, which has no runner for it yet.
                MatEffect::Symbolic {
                    what, key, delta, ..
                } if [REF_STEP, DELEGATED].contains(&what.as_str()) => {
                    self.gap("world.acts.residue", format!("{delta}:{what}:{key}"));
                }
                MatEffect::Symbolic { .. } if self.symbolic(row, at) => {}
                // Owners the world has no store for yet (see the module doc), moods `mood_of` has no
                // effect for, and calls of a port nobody serves.
                MatEffect::Intox { .. }
                | MatEffect::Mood { .. }
                | MatEffect::Poison { .. }
                | MatEffect::PoisonCut { .. }
                | MatEffect::FoulWater { .. }
                | MatEffect::Wound { .. }
                | MatEffect::State { .. }
                | MatEffect::Trace { .. }
                | MatEffect::Creature { .. }
                | MatEffect::Event { .. }
                | MatEffect::Symbolic { .. }
                | MatEffect::Perceived { .. }
                | MatEffect::Port(_)
                | MatEffect::Process { .. } => {
                    self.gap("world.acts.residue", unrouted(&row.effect))
                }
            }
        }
        end
    }

    /// Who sniffed at a thing or tasted it finds in his next observation how far it is rotten.
    fn tell_rot(&mut self, who: PersonId, id: ItemId, strength: Band4) {
        for s in self.sessions.values_mut().filter(|s| s.person == who) {
            let from = EntityRef::Thing(Handle(s.handle(HKey::Item(id))));
            s.deliver(Inbox {
                felt: vec![FeltItem {
                    kind: FeltKind::Rot,
                    from: Some(from),
                    part: None,
                    strength: Some(strength),
                    bearing: None,
                }],
                ..Inbox::default()
            });
        }
    }

    /// Tells how an act came out that was begun some time ago: the food is done, raw inside or burnt, the game fled.
    fn tell_end(&mut self, end: ActEnd) {
        let acts = std::sync::Arc::clone(&self.acts);
        let family = acts.registry.route(&acts.catalog, &end.class);
        self.emit(WorldEvent::FamilyAct {
            actor: end.actor,
            family: family.map_or_else(|| "core".to_string(), |f| super::family_key(&f)),
            class: end.class.as_str().to_string(),
            done: end.degree.is_success(),
            seconds: 0.0,
        });
        let Some(who) = end.actor.person() else {
            return;
        };
        let Ok(verb) = VerbKey::new(end.class.as_str()) else {
            return;
        };
        for s in self.sessions.values_mut().filter(|s| s.person == who) {
            s.deliver(Inbox {
                results: vec![OutcomeView {
                    verb: verb.clone(),
                    feel: we_acts::outcome::feel_of(end.degree),
                    degree: Some(end.degree),
                    refusal: None,
                    issues: Vec::new(),
                }],
                ..Inbox::default()
            });
        }
    }

    /// Whether the end of an act of this class that the actor began is still to come.
    pub(super) fn end_waits(&self, actor: ActorId, class: &ClassId) -> bool {
        let queue = &self.acts_ext.router.queue;
        queue
            .iter()
            .any(|d| d.actor == actor && d.class == *class && tells_end(&d.effects))
    }

    /// After the attempt: the residue of a staged act goes to its owners, and the typed-only
    /// effects of the pipeline are routed. An act the scene turned into a process keeps its
    /// residue until its work time has passed (attended: leaving the work drops it, but for land work,
    /// DECISIONS 47). An offence the judge of the pipeline told already is not told again. Returns how a
    /// staged social act ended; any other has nothing against it. Also how the act came out where that is not told by its
    /// roll (heat, game).
    pub(crate) fn settle_act(
        &mut self,
        reg: &super::FamilyRegistry,
        staged: &Staged,
        actor: ActorId,
        cls: &we_contracts::keys::ClassId,
        report: &we_acts::system::AttemptReport,
        facts: &we_acts::Facts,
        at: Instant,
    ) -> SocialEnd {
        let mut end = SocialEnd::default();
        let mut typed_food = false;
        if let Staged::Social {
            idx,
            target,
            ask,
            due_min,
        } = staged
        {
            match reg.social.get(*idx) {
                Some(fam) => {
                    end = self.settle_social(
                        fam,
                        actor,
                        *target,
                        (ask.clone(), *due_min),
                        cls,
                        report,
                        at,
                    )
                }
                None => self.gap(
                    "world.acts.stage",
                    format!("{}: no social family {idx}", cls.as_str()),
                ),
            }
        }
        if let Staged::Material { idx } = staged {
            let Some(fam) = reg.material.get(*idx) else {
                self.gap(
                    "world.acts.stage",
                    format!("{}: no material family {idx}", cls.as_str()),
                );
                return end;
            };
            // Refused before the outcome: the staging was not consumed.
            fam.unstage(cls, actor);
            typed_food = report.ledger.ok
                && we_acts::ActFamily::id(fam).as_str() == we_acts_material::common::FOOD;
            let mut residues = fam.drain_residue();
            let core = report.ledger.quals.iter();
            let mut kept: Vec<(OffenceKind, TargetRef)> =
                core.map(|q| (q.kind, TargetRef::Actor(q.victim))).collect();
            let mut stolen: Vec<TargetRef> = kept
                .iter()
                .filter(|k| k.0 == OffenceKind::Stole)
                .map(|k| k.1.clone())
                .collect();
            for r in &residues {
                stolen_from(&r.effects, &mut stolen);
            }
            for r in &mut residues {
                once(&mut r.effects, &mut kept, &stolen);
            }
            if report.process.is_some() {
                for r in &mut residues {
                    let then = std::mem::take(&mut r.effects);
                    r.effects = vec![MatEffect::Process {
                        left_s: report.ledger.seconds,
                        attend: true,
                        then,
                    }];
                }
            }
            let seqs: BTreeSet<u64> = residues.iter().map(|r| r.seq).collect();
            end.degree = self.route_residues(&residues, at);
            let queue = &self.acts_ext.router.queue;
            end.waits = queue
                .iter()
                .any(|d| seqs.contains(&d.seq) && tells_end(&d.effects));
            self.report_unresolved(fam);
        }
        self.route_typed(cls.as_str(), &report.effects, typed_food, facts, at);
        end
    }

    /// A thing somebody threw hit a person: the wound follows from the mass and the edge of the thing, the
    /// strength of the arm, the degree of the throw and what the other wears. The offence is told by the judge of
    /// the act. A thing that broke or is gone meanwhile hit nobody.
    fn land_throw(
        &mut self,
        v: PersonId,
        by: ActorId,
        item: ItemId,
        n: u64,
        degree: Degree,
        at: Instant,
    ) {
        self.thrown_at.insert(item, ActorId::Person(v));
        let Some(it) = self.st.items.get(item) else {
            return;
        };
        let strength = by.person().and_then(|p| {
            let b = self.st.people.get(p)?.body.as_ref()?;
            Some(b.caps(&self.st.step_ctx(p, at), &self.or.body).strength)
        });
        let hit = self.st.people.get(v).and_then(|p| p.body.as_ref());
        let (Some(strength), Some(body)) = (strength, hit) else {
            self.gap("world.acts.effect", "hit:no_body");
            return;
        };
        let armor = we_sim::gear::worn_armour(&self.st, v);
        let dice = DiceSource::new(self.seed, DiceScope::Act);
        let thing = we_body::injury::Thrown {
            spec: it.spec.as_str(),
            kg: it.mass_kg,
        };
        let wound = we_body::injury::thrown_hit(
            &body.phys,
            &thing,
            strength,
            degree,
            &armor,
            &dice,
            &RollKey::new(("throw", by, n)),
        );
        if let Some(wound) = wound {
            self.apply_one(
                Effect::Wound {
                    who: ActorId::Person(v),
                    wound,
                },
                at,
            );
        }
    }

    /// Routes the residues of acts that end now: deferred effects wait in the router, port calls run,
    /// and every other row is applied. Returns how they came out, when a row says it.
    fn route_residues(&mut self, residues: &[Residue], at: Instant) -> Option<Degree> {
        let mut calls = Vec::new();
        for r in residues {
            port_calls(&r.effects, false, &mut calls);
        }
        let mut ports = self.element_ports(&calls, at);
        let mut sink = WorldSink::default();
        for r in residues {
            let port = ports.as_mut().map(|p| p as &mut dyn ElementPort);
            self.route_act(r, clock_s(at), port, &mut sink);
        }
        let ends = self.land(ports, sink, at);
        ends.into_iter().fold(None, |a, e| worse(a, Some(e.degree)))
    }

    /// What one routing pass did: the port calls first, as they ran, then the rows.
    fn land(&mut self, ports: Option<WorldPorts>, sink: WorldSink, at: Instant) -> Vec<ActEnd> {
        if let Some(p) = ports {
            self.settle_elements(p, &sink.replies, at);
        }
        self.apply_residue(sink.rows, at)
    }

    /// The staged acts whose family engine could not resolve them had no family effects; each is
    /// the gap `world.acts.unresolved` with the reason of the engine.
    fn report_unresolved(&mut self, fam: &we_acts_material::MaterialFamily) {
        for e in fam.drain_errors() {
            self.gap(
                "world.acts.unresolved",
                format!("{}: {}", e.class.as_str(), e.why),
            );
        }
    }

    /// Releases the deferred family effects that are due (`ResidueRouter::due`) and applies them.
    /// They land between the moments of a scene, outside its acts: every open scene takes over what
    /// they changed of its things (`Engine::with_open_gear`).
    pub(crate) fn residue_due(&mut self) {
        let now = self.st.now;
        let now_s = clock_s(now);
        if self.acts_ext.router.next_due().is_some_and(|d| d <= now_s) {
            let mut calls = Vec::new();
            for d in self
                .acts_ext
                .router
                .queue
                .iter()
                .filter(|d| d.due_s <= now_s)
            {
                // A process inside a due one may be due as well.
                port_calls(&d.effects, true, &mut calls);
            }
            let mut ports = self.element_ports(&calls, now);
            let mut sink = WorldSink {
                held: true,
                ..WorldSink::default()
            };
            let port = ports.as_mut().map(|p| p as &mut dyn ElementPort);
            self.acts_ext.router.due(now_s, port, &mut sink);
            let ends = self.with_open_gear(|e| e.land(ports, sink, now));
            for end in ends {
                self.tell_end(end);
            }
        }
        self.acts_ext.forget_landed();
    }

    /// Routes the typed-only effects of an attempt (those `we_acts::lower` has no contract
    /// effect for) to their owners. `typed_food`: the act ran a staged food engine, whose
    /// residue already carries the nutrition of what was eaten.
    pub(crate) fn route_typed(
        &mut self,
        verb: &str,
        effects: &[ActEffect],
        typed_food: bool,
        facts: &we_acts::Facts,
        at: Instant,
    ) {
        for fx in effects {
            match fx {
                ActEffect::Need {
                    who: ActorId::Person(p),
                    need,
                    seconds,
                    ..
                } => match need {
                    BodyNeed::Sleep => {
                        let minutes = whole_i32(seconds / 60.0);
                        if minutes > 0 {
                            self.apply_one(
                                Effect::Need {
                                    who: *p,
                                    need: NeedKey::Sleep,
                                    delta: minutes,
                                },
                                at,
                            );
                        }
                    }
                    BodyNeed::Food if typed_food => {}
                    // The generic step says how long, not how much: no unit the body takes.
                    other => self.gap("world.acts.effect", format!("need:{}", other.key())),
                },
                ActEffect::Learn {
                    who: ActorId::Person(p),
                    about,
                } => {
                    let key = match about {
                        KnowRef::Topic(t) => fact_key(t),
                        KnowRef::Entity(e) => fact_key(&format!("acts.known.{}", e.fact_word())),
                    };
                    match key {
                        Some(fact) => {
                            let fact = FactRef {
                                fact,
                                value: SimpleValue::flag(true),
                                topic: None,
                            };
                            let source = KnowSource {
                                kind: MemorySource::Seen,
                                from: None,
                            };
                            self.apply_one(
                                Effect::Learn {
                                    who: *p,
                                    fact,
                                    source,
                                },
                                at,
                            );
                        }
                        None => self.gap("world.acts.effect", "learn: no fact key"),
                    }
                }
                ActEffect::Hit {
                    who: ActorId::Person(v),
                    by,
                    thing: TargetRef::Item(i),
                    n,
                    degree,
                } => {
                    self.land_throw(*v, *by, *i, *n, *degree, at);
                }
                ActEffect::Hit { .. } => self.gap("world.acts.effect", "hit:creature"),
                // A deed owed needs its day: the promise staged by the talk family has one (`super::social`).
                ActEffect::Obligation { .. } => {
                    self.gap("world.acts.effect", "obligation without a term")
                }
                // The pipeline charged the time itself.
                ActEffect::Time { .. } | ActEffect::Wait { .. } => {}
                // The engine of the family says itself what was found and what goes on.
                ActEffect::Found { .. } | ActEffect::ProcessControl { .. }
                    if FOUND_BY_FAMILY.iter().any(|f| verb.starts_with(f)) => {}
                // The sound of a call are the words said with it, which those around hear or do not.
                ActEffect::Signal { .. } if verb == crate::observe::CALL_CLASS => {}
                // Lowered by we-acts (`AttemptReport.contract`), else of an owner not wired here
                // yet (practice, found things, process control, non-gesture signals, needs and
                // learning of beings that are not persons): recorded, not dropped.
                other => {
                    if we_acts::outcome::lower(std::slice::from_ref(other), facts).is_empty() {
                        self.gap("world.acts.effect", format!("{verb}:{}", act_kind(other)));
                    }
                }
            }
        }
    }
}

/// The families whose own engines tell what an act of search or of standing by came to.
const FOUND_BY_FAMILY: [&str; 4] = ["food.", "land.", "things_exchange.", "elements."];

/// \[NEW\] Mass below which what is left of a consumed thing is gone, kg (one gram).
pub const MASS_EPS_KG: f64 = 0.001;

#[cfg(test)]
mod tests;
