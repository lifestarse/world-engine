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
//! earthworks, shelter) are served by `super::elements::WorldPorts` over the vessels, the fires and the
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
use super::elements::{port_calls, WorldPorts};
use super::row_store::{row_store, RowStore};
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
use we_acts_social::contract::effect_source;
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_contracts::actions::TargetRef;
use we_contracts::control::{EntityRef, FeltItem, Handle, OutcomeView};
use we_contracts::effect::{Effect, FactRef, KnowSource, Taken, ThingSpec};
use we_contracts::items::{Item, ItemAt, Made};
use we_contracts::keys::{ClassId, FactId, SpecKey, StateKey, VerbKey};
use we_contracts::lump::{Rot, Sink};
use we_contracts::makeup;
use we_contracts::scales::{
    Band4, FeltKind, ItemKind, ItemSize, ItemState, MemorySource, NeedKey, PlaceSlot, RefuseReason,
};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, ProcessId};
use we_core::record::EventStore;
use we_core::scale::{Degree, SkillId};
use we_core::time::Instant;
use we_mind::EffectSource;

/// The mark `craft.sharpen` leaves on a blade (s12 3.3.2), as the craft engine names it.
const MARK_SHARP: &str = "mark:sharp";

/// Multiplier of a harm care row (`torn_more`, `widened`) on the wound's bleeding rate [unverified].
pub const CARE_HARM_BLEED_MULT: f64 = 1.5;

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

/// Whether a row is an offence the attempt alone is: it is told when the act begins, also when nothing comes of it.
fn by_attempt(e: &MatEffect) -> bool {
    matches!(e, MatEffect::Qual(q) if q.offence.is_some_and(|k| !we_acts::needs_result(k)))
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
        MatEffect::Put { .. } => "put",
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

    /// The mass left of an item; with less than `MASS_EPS_KG` left it is gone. What is missing is used up. A thing
    /// of known matter does not grow by a number: that is a gap. False = there is no such item (any more).
    #[must_use]
    pub(super) fn set_mass(&mut self, id: ItemId, left_kg: f64) -> bool {
        let Some(it) = self.st.items.get_mut(id) else {
            return false;
        };
        if !(left_kg.is_finite() && left_kg > MASS_EPS_KG) {
            return self.st.use_up(id, None, Sink::Used);
        }
        let used = it.mass_kg - left_kg;
        if used > 0.0 {
            return self.st.use_up(id, Some(used), Sink::Used);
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

    /// Who tamed an animal a little has it at the place where he is.
    fn stays_with(&mut self, id: we_core::id::CreatureId, by: ActorId, at: Instant) {
        let place = we_sim::agents::actor_at(&self.st, by, at);
        let who = by.person().and_then(|p| self.st.people.get(p));
        if let (Some(place), Some(site)) = (place, who.map(|p| p.core.site)) {
            self.takes_to(id, site, place);
        }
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
            _ => we_sim::agents::actor_at(&self.st, row.actor, self.st.now),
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
        let (lies, owner, made) = (it.at.clone(), it.owner, it.made.clone());
        let new = self
            .st
            .items
            .create(&mut self.st.ids, kind, spec, kg, size, lies, owner);
        if let Some(it) = self.st.items.get_mut(new) {
            it.made = made;
            if let Some(part) = part {
                it.set_lump(part);
            }
        }
        Some(new)
    }

    /// A thing a family act made: `count` items of `kg` each at the place the family names,
    /// else where the maker stands. A thing with a make-up has its matter from its birth (`we_sim::effects::fill`);
    /// one of the land that is eaten under another name (rye as grain) gets the make-up of that food here. The
    /// marks (`mark:poisonous`) go on the matter. Made of things of the world it is their matter (`parts_of`) and
    /// weighs no more than they give; what is over of them the rows of the act use up. An item record has no field for the
    /// numeric notes (`lot`, `grain_kg`), for other tags than its stuff and work (`kind:tool`) and for the marks of a thing without a make-up: each is a gap.
    fn make_thing(&mut self, actor: ActorId, m: &MadeThing, stock: &mut Material, at: Instant) {
        let Ok(spec) = SpecKey::new(m.spec.as_str()) else {
            self.gap("world.acts.residue", format!("made: bad spec {}", m.spec));
            return;
        };
        let place = match &m.at {
            Some(TargetRef::Place(p)) => Some(*p),
            _ => we_sim::agents::actor_at(&self.st, actor, at),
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
        let foods = &we_acts_material::food::data().foods;
        let kind = if foods.contains_key(spec.as_str()) {
            ItemKind::Food
        } else {
            we_sim::gear::spec(spec.as_str()).map_or(ItemKind::Misc, we_sim::gear::item_kind)
        };
        let own = makeup::of(spec.as_str()).is_some();
        for key in m.notes.keys() {
            self.gap(
                "world.acts.residue",
                format!("made: {} keeps no {key}", m.spec),
            );
        }
        let mut marks: BTreeSet<String> = BTreeSet::new();
        let (mut mat, mut work) = (None, None);
        for tag in &m.tags {
            match tag.split_once(':') {
                Some(("mark", mark)) if own => {
                    marks.insert(mark.to_string());
                }
                Some(("mat", x)) => mat = Some(x.to_string()),
                Some(("work", x)) if x.parse::<f64>().is_ok_and(|w| w > 0.0) => {
                    work = x.parse().ok();
                }
                _ => self.gap(
                    "world.acts.residue",
                    format!("made: {} keeps no {tag}", m.spec),
                ),
            }
        }
        let hand = match actor {
            ActorId::Person(p) => Some(p),
            _ => None,
        };
        let made = mat.map(|mat| Made {
            mat,
            work: work.unwrap_or(1.0),
            by: hand,
        });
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
                    self.st.use_up(part, None, Sink::Used);
                }
                return;
            }
            let new: Vec<ItemId> = self
                .st
                .items
                .iter()
                .map(|i| i.id)
                .filter(|i| !before.contains(i))
                .collect();
            if let [id] = new.as_slice() {
                self.mark_made(*id, &marks);
                if let Some(it) = self.st.items.get_mut(*id) {
                    it.made.clone_from(&made);
                }
            }
            if let (None, [id]) = (known, new.as_slice()) {
                // No reference size for the spec: sized by the mass class of a hand thing.
                if let Some(it) = self.st.items.get_mut(*id) {
                    it.size = ItemSize::Small;
                }
            }
        }
    }

    /// The marks of its making on a thing just made.
    fn mark_made(&mut self, id: ItemId, marks: &BTreeSet<String>) {
        let Some(it) = self.st.items.get_mut(id) else {
            return;
        };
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
        let Some(day) = we_sim::illness::water_fouled(&self.st, site, at) else {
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

    /// Lays the thing of a row down where the row says, when the actor has it with him there: in a vessel, else at the
    /// place he stands at. False = he did not bring it there.
    fn set_down(&mut self, row: &Row, thing: ItemId, to: &str) -> bool {
        let (Some(by), Some(now_at)) = (
            row.actor.person(),
            row.actor.person().and_then(|p| self.here_now(p)),
        ) else {
            return false;
        };
        let near = self.st.items.holder_of(thing) == Some(ActorId::Person(by))
            || self.st.items.place_of(thing) == Some(now_at);
        if !near {
            return false;
        }
        let to = to.strip_prefix("set:").unwrap_or(to);
        let id = |sign: char| to.strip_prefix(sign).and_then(|n| n.parse::<u64>().ok());
        if let Some(container) = id('t').map(ItemId) {
            let to = ItemAt::In { container };
            return self.apply_one(Effect::ItemMoved { item: thing, to }, self.st.now);
        }
        if id('a').is_some_and(|p| PlaceId(p) != now_at) {
            return false;
        }
        let rows = we_sim::gear::lay_down(&mut self.st, thing, now_at, None);
        let there = rows.is_some();
        self.log_sim(rows.into_iter().collect());
        there
    }

    /// The offer of the post that is open to who asks for work: it waits for his answer.
    fn offer_post(&mut self, who: PersonId, cls: &ClassId, at: Instant) -> bool {
        let Some(post) = we_sim::work::open_post(&self.st, &self.or, who, at) else {
            return false;
        };
        let from = ActorId::Person(post.beside);
        let ask = Some(Ask::Job(post));
        self.make_offer(from, Some(ActorId::Person(who)), cls, ask, at);
        true
    }

    /// A row that says in words what has a store in the world (`row_store`), given to that store. None = nothing keeps
    /// it; false = it did not come about.
    fn symbolic(&mut self, row: &Row, at: Instant) -> Option<bool> {
        let MatEffect::Symbolic {
            who,
            what,
            key,
            delta,
            ..
        } = &row.effect
        else {
            return None;
        };
        let store = row_store(what, key, delta)?;
        let thing = who.as_ref().and_then(item_of);
        match store {
            RowStore::MoveThing => return Some(self.set_down(row, thing?, delta)),
            RowStore::HandOver => {
                let to = delta.strip_prefix('p')?.parse().ok().map(PersonId)?;
                let was = self.st.items.get(thing?)?.owner;
                // What is another's changes hands, not its owner.
                if was.is_none_or(|o| o == row.actor) {
                    let to = Some(ActorId::Person(to));
                    self.apply_one(Effect::ItemOwner { item: thing?, to }, at);
                }
                return Some(true);
            }
            _ => {}
        }
        let who = who.as_ref().and_then(person_of)?;
        match store {
            RowStore::Hygiene => {
                self.apply_one(
                    Effect::Need {
                        who,
                        need: NeedKey::Hygiene,
                        delta: 1,
                    },
                    at,
                );
            }
            RowStore::Tie(scale, by_how_much) => {
                let b = row.actor.person().filter(|b| *b != who)?;
                self.apply_one(
                    Effect::Tie {
                        a: who,
                        b,
                        scale,
                        delta: by_how_much,
                    },
                    at,
                );
            }
            RowStore::Practice => {
                let skill = if key == "athletics" {
                    Some(SkillId::ATHLETICS)
                } else {
                    self.trade_skill(who, row.actor)
                };
                match skill {
                    Some(skill) => {
                        self.apply_one(
                            Effect::Skill {
                                who,
                                skill,
                                mark: true,
                            },
                            at,
                        );
                    }
                    None => self.gap("world.acts.residue", format!("skill:{key}: no occupation")),
                }
            }
            RowStore::Wake => {
                let mut rows = Vec::new();
                let awake = we_sim::care::rouse(&mut self.st, &self.or, who, at, &mut rows);
                self.log_sim(rows);
                return Some(awake);
            }
            RowStore::JobOffer => return Some(self.offer_post(who, &row.class, at)),
            // The care of wounds and medicine come before the rows (`apply_body_care_rows`): this one found no wound.
            RowStore::Aid(_) | RowStore::WoundWorse | RowStore::Dose => return Some(false),
            RowStore::Mood | RowStore::Elsewhere => return None,
            RowStore::MoveThing | RowStore::HandOver => {}
        }
        Some(true)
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
        let mut pressed: Vec<(usize, PersonId, PersonId, we_contracts::keys::WoundId)> = Vec::new();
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
                    .and_then(|b| {
                        b.aid_target(AidKind::Press, part)
                            .or_else(|| b.aid_target(AidKind::Bandage, part))
                    });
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
            let Some(wid) = b.aid_target(kind, part) else {
                continue;
            };
            if kind == AidKind::Press {
                // The hands stay on the wound, as those of anybody else (`we_sim::action::PRESS`).
                pressed.extend(row.actor.person().map(|by| (idx, by, pid, wid)));
                continue;
            }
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
                let near = || we_sim::ports::bandage_item_in_reach(&self.st, row.actor, target, at);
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
            done.insert(idx);
        }
        if !fx.is_empty() {
            self.apply_all("body_care", &fx, None, at);
        }
        let seconds = f64::from(self.or.mind.agency.press_minutes) * 60.0;
        let mut rows = Vec::new();
        for (idx, by, on, wound) in pressed {
            let (st, or) = (&mut self.st, &self.or);
            if we_sim::care::press(st, or, by, on, Some(wound), at, seconds, &mut rows).is_ok() {
                done.insert(idx);
            }
        }
        self.log_sim(rows);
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
                // Its record in the land store has it already; the row and the place in the world follow.
                MatEffect::Creature {
                    id: TargetRef::Actor(ActorId::Creature(id)),
                    key,
                    ..
                } => self.beast_told(*id, key, at),
                MatEffect::Creature { .. } => self.gap("world.acts.residue", unrouted(&row.effect)),
                MatEffect::Num {
                    entity: TargetRef::Actor(ActorId::Creature(id)),
                    key,
                    ..
                } => {
                    if key == "tame" {
                        self.stays_with(*id, row.actor, at);
                    }
                }
                // Lowered with the act; one that lands later goes the same way.
                MatEffect::Put { thing, to } => {
                    let moved = [ActEffect::MoveEntity {
                        entity: thing.clone(),
                        to: we_acts::outcome::MoveTo::At(to.clone()),
                    }];
                    let moved = we_acts::lower(&moved, &we_acts::human_facts());
                    self.apply_act_contract(&moved, at, "world.acts.residue");
                }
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
                MatEffect::Symbolic { .. } => match self.symbolic(row, at) {
                    Some(true) => {}
                    Some(false) => end = worse(end, Some(Degree::Failure)),
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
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
                | MatEffect::Event { .. }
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
        if let Some(who) = end.actor.person() {
            let feel = we_acts::outcome::feel_of(end.degree);
            self.tell_result(who, &end.class, feel, Some(end.degree), None);
        }
    }

    /// Tells who drives a person how an act came out that was begun some time ago.
    pub(super) fn tell_result(
        &mut self,
        who: PersonId,
        cls: &ClassId,
        feel: we_contracts::scales::Feel,
        degree: Option<Degree>,
        refusal: Option<RefuseReason>,
    ) {
        let Ok(verb) = VerbKey::new(cls.as_str()) else {
            return;
        };
        for s in self.sessions.values_mut().filter(|s| s.person == who) {
            s.deliver(Inbox {
                results: vec![OutcomeView {
                    verb: verb.clone(),
                    feel,
                    degree,
                    refusal,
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
    /// effects of the pipeline are routed. An act that became a process keeps its
    /// residue until it is done, however fast he works (attended: leaving the work drops it, but for land work,
    /// DECISIONS 47); only what the attempt alone is an offence of is told at once. Returns how a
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
            let mut residues = fam.drain_residue();
            if report.ledger.ok {
                let mut calls = Vec::new();
                for r in &residues {
                    port_calls(&r.effects, true, &mut calls);
                }
                self.sit_by_fire(&calls, report.ledger.seconds, at);
            }
            if report.process.is_some() {
                for r in &mut residues {
                    let rows = std::mem::take(&mut r.effects);
                    let (now, then) = rows.into_iter().partition(by_attempt);
                    r.effects = now;
                    r.effects.push(MatEffect::Process {
                        left_s: we_acts_material::route::UNTIL_DONE_S,
                        attend: true,
                        then,
                    });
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
        self.route_typed(cls.as_str(), &report.effects, report.owned, facts, at);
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
    /// effect for) to their owners. `owned`: what came of the act is its family's to say, who heard or saw it too.
    pub(crate) fn route_typed(
        &mut self,
        verb: &str,
        effects: &[ActEffect],
        owned: bool,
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
                ActEffect::Found { .. } | ActEffect::ProcessControl { .. }
                    if verb == super::social_way::SEARCH => {}
                // He is seen and heard by the notice of the act; what he said or meant by it is the family's row.
                ActEffect::Signal { .. } if owned => {}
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

/// Mass below which what is left of a consumed thing is gone.
pub use we_sim::fires::MASS_EPS_KG;

#[cfg(test)]
mod tests;
