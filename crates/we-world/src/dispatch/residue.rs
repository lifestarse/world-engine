//! Where the results of a staged family act go (spec-acts ACTS-1; requests/we-acts-material.md
//! 1 and 11, requests/we-acts.md 2).
//!
//! A staged material act leaves, beside the pipeline effects, a `Residue`: the family effects
//! `we_acts::ActEffect` cannot carry (nutrition, intoxication, consumed and made things with
//! their mass and food state, numeric patches, social qualifications, deferred processes). The
//! world routes it through `we_acts_material::route::ResidueRouter` into a sink and applies
//! every row to the store that owns it: contract effects through `we_sim::apply_effects`,
//! item masses and removals on the item registry, food states in `ActsExt.food`, the craft mark
//! `sharp` in the open state of the thing (`SHARPENED`). The element port calls (fire, water,
//! earthworks, shelter) are served by `super::elements::WorldPorts` over `ActsExt.elements` and the
//! features of the places (`LinkWorldData.features`); a call that fails is the gap
//! `world.acts.port`. A row whose owner has no store in the world yet (food poisoning,
//! creature records, symbolic body states, the other craft marks, a port nobody serves) is
//! not dropped silently: it is recorded as the gap `world.acts.residue`. So is the work a family engine
//! left undone (a chained trades step, a delegated act); that gap names the class and what is missing.
//! A row on a thing that is no longer there (others may have used it up since the act was staged) is
//! the gap `world.acts.late`, and so is all that act would have got out of it (`Engine::rows_left`).
//! A held food state was planned on the food as it was when the act started, so only what the act
//! changes of it lands on the food of now (`Engine::land_food`). A negative need is what the act took
//! out of a body (the effort of land work), not a meal or a drink: the world has no charge for it yet,
//! so it is the gap `world.acts.residue` (`body:need:kcal:spent`). A staged act its family engine could
//! not resolve is the gap `world.acts.unresolved` with the reason. The mood rows of one act go to the
//! mind as one batch under the name of the act, so each person moved keeps one memory of it (s07 3.3),
//! as in `super::social`. A symbolic mood row of the body-care table ("improve") takes the size
//! `fx_mood` gives its step; one without a decided size ("calm", "improve_if_welcome") stays a gap.
//!
//! The typed-only effects of the pipeline itself (the variants of `AttemptReport.effects`, and of
//! `ProcessReport.effects` of a long act, that the contract `Effect` has no lowering for) are routed
//! here too, by `Engine::route_typed`, which matches on the variants: needs to the body, learning to
//! the knowledge store, a promise to the obligation store. Those of a long act come when it ends,
//! through `Engine::settle_long_act` and `route_late`.
use super::elements::{port_calls, ElementStore, WorldPorts};
use super::social::fx_mood;
use super::typed::SHARPENED;
use crate::engine::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts::outcome::KnowRef;
use we_acts::prim::BodyNeed;
use we_acts::ActEffect;
use we_acts_material::common::{ent_key, MadeThing, MatEffect, NeedKind};
use we_acts_material::elements::{ElementPort, PortCall, PortReply};
use we_acts_material::food::{self, FoodLabel, FoodState, SpoilLevel};
use we_acts_material::family::Residue;
use we_acts_material::route::{Owner, ResidueRouter, ResidueSink};
use we_acts_material::typed::{DELEGATED, REF_STEP};
use we_acts_social::contract::effect_source;
use we_contracts::actions::TargetRef;
use we_contracts::effect::{Effect, FactRef, KnowSource, ThingSpec};
use we_contracts::keys::{ClassId, FactId, SpecKey, StateKey};
use we_contracts::scales::{ItemKind, ItemSize, ItemState, MemorySource, NeedKey};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, ItemId, PersonId, ProcessId};
use we_core::record::EventStore;
use we_core::time::Instant;
use we_mind::EffectSource;

/// The mark `craft.sharpen` leaves on a blade (s12 3.3.2), as the craft engine names it.
const MARK_SHARP: &str = "mark:sharp";

/// \[NEW\] World-side state of the act families that the contract records cannot carry
/// (requests/we-acts-material.md 5: `Item` and `EntityFacts` have no food fields). Part of
/// the snapshot; absent from it while empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActsExt {
    /// Food state of food items (labels, spoil share, doneness) by item.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub food: BTreeMap<ItemId, FoodState>,
    /// Deferred family effects (the passive phase of an act, an act that became a process)
    /// waiting for their due second.
    #[serde(default, skip_serializing_if = "router_idle")]
    pub router: ResidueRouter,
    /// The food states the held `FoodSet` rows of the router were planned from, by the number of the
    /// act (`Residue.seq`) and the food: such a row changes the food by its difference from this one.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub planned_from: BTreeMap<(u64, ItemId), FoodState>,
    /// The going long acts staged on a material family: their residue makes the things, so
    /// the contract of their end must not make them again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub staged_procs: BTreeSet<ProcessId>,
    /// Fires and water in vessels that acts left.
    #[serde(default, skip_serializing_if = "ElementStore::is_empty")]
    pub elements: ElementStore,
}

fn router_idle(r: &ResidueRouter) -> bool {
    r.queue.is_empty()
}

impl ActsExt {
    pub fn is_empty(&self) -> bool {
        self.food.is_empty() && self.router.queue.is_empty() && self.planned_from.is_empty() && self.staged_procs.is_empty() && self.elements.is_empty()
    }

    /// Forgets the planned-from states of the acts that have nothing in the router any more (landed,
    /// or cancelled with their work).
    fn forget_landed(&mut self) {
        let waiting: BTreeSet<u64> = self.router.queue.iter().map(|d| d.seq).collect();
        self.planned_from.retain(|(seq, _), _| waiting.contains(seq));
    }
}

/// Seconds of the world clock at an instant (the time base of the residue router).
pub fn clock_s(at: Instant) -> f64 {
    at.minute().0 as f64 * 60.0 + f64::from(at.ms_in_minute()) / 1000.0
}

/// The first whole minute at or after a router second.
pub fn due_instant(due_s: f64) -> Instant {
    let m = if due_s.is_finite() { (due_s / 60.0).ceil() } else { 0.0 };
    Instant::at_minute(m as i64)
}

/// What the world staged for one attempt.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Staged {
    No,
    /// Typed facts on `FamilyRegistry.material[idx]`.
    Material { idx: usize },
    /// Typed facts on `FamilyRegistry.social[idx]`; `target`: the other party of the act (s07 3.3).
    Social { idx: usize, target: Option<PersonId> },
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
    fn apply(&mut self, owner: Owner, seq: u64, actor: ActorId, class: &ClassId, effect: &MatEffect) {
        self.rows.push(Row { owner, seq, class: class.clone(), actor, held: self.held, effect: effect.clone() });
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

/// The foods whose state the held rows of an act set (the `FoodSet` rows inside its processes).
fn held_foods(effects: &[MatEffect], held: bool, out: &mut BTreeSet<ItemId>) {
    for e in effects {
        match e {
            MatEffect::Process { then, .. } => held_foods(then, true, out),
            MatEffect::FoodSet { thing, .. } if held => out.extend(item_of(thing)),
            _ => {}
        }
    }
}

/// The food state `now` after an act that was planned to turn `from` into `to`: the labels it
/// adds and removes and what it adds to the shares. What others did to the food since it was planned
/// stays: spoilage never goes back, and food cooked in between is neither raw nor underdone.
fn rebased(now: &FoodState, from: &FoodState, to: &FoodState) -> FoodState {
    // Drying and fermenting go up to a whole, so two such acts do not add up.
    let share = |now: f64, from: f64, to: f64| if to > from { now.max(to) } else { now };
    let mut s = now.clone();
    s.labels.retain(|l| to.has(*l) || !from.has(*l));
    s.labels.extend(to.labels.difference(&from.labels));
    s.spoil += (to.spoil - from.spoil).max(0.0);
    s.cook += (to.cook - from.cook).max(0.0);
    s.dry = share(now.dry, from.dry, to.dry);
    s.ferm = share(now.ferm, from.ferm, to.ferm);
    let cooked_since = now.has(FoodLabel::Cooked) && !from.has(FoodLabel::Cooked);
    if cooked_since || (s.has(FoodLabel::Under) && s.cook >= 1.0) {
        s.labels.remove(&FoodLabel::Raw);
        s.labels.remove(&FoodLabel::Under);
        s.labels.insert(FoodLabel::Cooked);
    }
    s
}

/// The mood effect of a family row; None = no mood row, one of a being that is not a person, or
/// a symbolic one whose step has no decided size.
fn mood_of(e: &MatEffect) -> Option<Effect> {
    let (who, axis, delta) = match e {
        MatEffect::Mood { who, axis, delta } => (who, *axis, *delta),
        MatEffect::Symbolic { who: Some(who), what, key, delta, .. } if what == "mood" => {
            let (axis, delta) = fx_mood(key, delta)?;
            (who, axis, i16::try_from(delta).ok()?)
        }
        _ => return None,
    };
    Some(Effect::Mood { who: person_of(who)?, axis, delta })
}

/// The memory source of the rows of one act (s07 3.3): its class, its actor and the person it was
/// done to, whom the rows of the family tables name by role.
fn source_of(act: &[Row]) -> Option<EffectSource> {
    let first = act.first()?;
    let target = act.iter().find_map(|r| match &r.effect {
        MatEffect::Symbolic { who: Some(who), role, .. } if matches!(role.as_str(), "patient" | "recipient") => {
            person_of(who).filter(|p| ActorId::Person(*p) != first.actor).map(|_| who)
        }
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
        MatEffect::Wound { .. } => "wound",
        MatEffect::Mood { .. } => "mood",
        MatEffect::Trace { .. } => "trace",
        MatEffect::Process { .. } => "process",
        MatEffect::Creature { .. } => "creature",
        MatEffect::Event { .. } => "event",
        MatEffect::Qual(_) => "qual",
        MatEffect::Symbolic { .. } => "symbolic",
        MatEffect::FoodSet { .. } => "food_set",
        MatEffect::Perceived { .. } => "perceived",
        MatEffect::Port(_) => "port",
    }
}

/// Whether a row takes from, or comes out of, the material its act uses up, so that it cannot
/// happen without that material: what is eaten or drunk with all it does to the eater (a `Mood`
/// row is the taste of the food), and the products. With a product (`makes`) also the use of the
/// other inputs: a product that is not made uses up nothing. A negative need is the effort of the
/// act, spent in any case.
fn from_material(e: &MatEffect, makes: bool) -> bool {
    match e {
        MatEffect::Need { delta, .. } => *delta > 0.0,
        MatEffect::Intox { .. } | MatEffect::Poison { .. } | MatEffect::Mood { .. } | MatEffect::Made(_) => true,
        MatEffect::Consumed { .. } => makes,
        MatEffect::Num { key, .. } => makes && key == "mass_kg",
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
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' { c } else { '_' }
        })
        .collect();
    FactId::new(format!("acts.{clean}")).ok()
}

impl<S: EventStore> Engine<S> {
    pub(super) fn apply_one(&mut self, e: Effect, at: Instant) -> bool {
        self.apply_all(e.kind(), std::slice::from_ref(&e), None, at)
    }

    /// Applies a batch as one; a refused one is the gap `world.acts.residue.apply` under `what`.
    fn apply_all(&mut self, what: &str, fx: &[Effect], src: Option<&EffectSource>, at: Instant) -> bool {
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

    /// Keeps the item state in step with a food state: spoiled or rotten food is `Broken`, and food
    /// that is not (the bad part was cut off) is `Whole` again; `food_of` reads a broken food as
    /// spoiled. Only an act done at once makes food whole again: a held one lands on the spoilage of
    /// now (`land_food`). False = there is no such item (any more), and nothing was set.
    #[must_use]
    fn set_food_state(&mut self, id: ItemId, state: FoodState) -> bool {
        let Some(it) = self.st.items.get_mut(id) else { return false };
        if food::food_level(&state) >= SpoilLevel::Spoiled {
            it.state = ItemState::Broken;
            self.st.entity_states.remove(&TargetRef::Item(id));
        } else if it.state == ItemState::Broken {
            it.state = ItemState::Whole;
        }
        self.acts_ext.food.insert(id, state);
        true
    }

    /// Routes the residue of an act: its rows go to the sink, at once or when they are due. The food
    /// state each held `FoodSet` row was planned from is kept until it lands: the one an earlier row
    /// of the same act sets at once, else the one the food has now. `port` serves the element port calls
    /// that run at once.
    fn route_act(&mut self, r: &Residue, now_s: f64, port: Option<&mut dyn ElementPort>, sink: &mut WorldSink) {
        let mut foods = BTreeSet::new();
        held_foods(&r.effects, false, &mut foods);
        for id in foods {
            let set_now = r.effects.iter().rev().find_map(|e| match e {
                MatEffect::FoodSet { thing, state } if item_of(thing) == Some(id) => Some(state.clone()),
                _ => None,
            });
            let from = set_now.or_else(|| self.st.items.get(id).and_then(|it| self.food_of(it)));
            if let Some(from) = from {
                self.acts_ext.planned_from.insert((r.seq, id), from);
            }
        }
        self.acts_ext.router.route(r, now_s, port, sink);
    }

    /// The food state a row leaves on a food. One of an act done at once is the state itself. A held
    /// one was planned on the food as it was when the act started, and others may have cooked, cut or
    /// spoiled it since: only what the act changes is applied to the food of now (`rebased`). The next
    /// held row of the same act was planned on the state this one planned.
    fn land_food(&mut self, row: &Row, id: ItemId, state: &FoodState) {
        let Some(it) = self.st.items.get(id) else {
            self.late(row);
            return;
        };
        let landed = if row.held {
            let now = self.food_of(it);
            let from = self.acts_ext.planned_from.insert((row.seq, id), state.clone());
            let (Some(now), Some(from)) = (now, from) else {
                self.gap("world.acts.residue", format!("{}: no food state it was planned from", mat_kind(&row.effect)));
                return;
            };
            rebased(&now, &from, state)
        } else {
            state.clone()
        };
        if !self.set_food_state(id, landed) {
            self.late(row);
        }
    }

    /// The mass left of an item; with less than `MASS_EPS_KG` left it is gone. False = there is
    /// no such item (any more).
    #[must_use]
    pub(super) fn set_mass(&mut self, id: ItemId, left_kg: f64) -> bool {
        let Some(it) = self.st.items.get_mut(id) else { return false };
        if left_kg.is_finite() && left_kg > MASS_EPS_KG {
            it.mass_kg = left_kg;
        } else {
            self.remove_item(id);
        }
        true
    }

    /// A row with nothing left to act on, as the gap `world.acts.late`.
    fn late(&mut self, row: &Row) {
        let on = match &row.effect {
            MatEffect::Consumed { thing, .. }
            | MatEffect::FoodSet { thing, .. }
            | MatEffect::Num { entity: thing, .. }
            | MatEffect::State { entity: thing, .. } => format!(":{}", ent_key(thing)),
            MatEffect::Made(m) => format!(":{}", m.spec),
            _ => String::new(),
        };
        self.gap("world.acts.late", format!("{}:{}{on}", row.class.as_str(), mat_kind(&row.effect)));
    }

    fn remove_item(&mut self, id: ItemId) {
        self.st.remove_item(id);
        self.acts_ext.food.remove(&id);
        self.acts_ext.elements.water.remove(&id);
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
                self.apply_one(Effect::EntityState { entity: TargetRef::Item(id), from: None, to }, at);
            }
            Err(e) => self.gap("world.acts.residue", format!("{MARK_SHARP}: {e}")),
        }
    }

    /// A thing a family act made: `count` items of `kg` each at the place the family names,
    /// else where the maker stands, with the food state the family gave it. An item record has no
    /// field for the numeric notes (`lot`, `grain_kg`) and the marks (`mark:raw`, `quality:fine`) of a
    /// made thing: each is a gap.
    fn make_thing(&mut self, actor: ActorId, m: &MadeThing, at: Instant) {
        let Ok(spec) = SpecKey::new(m.spec.as_str()) else {
            self.gap("world.acts.residue", format!("made: bad spec {}", m.spec));
            return;
        };
        let place = match &m.at {
            Some(TargetRef::Place(p)) => Some(*p),
            _ => self.st.whereabouts.place_of(actor),
        };
        let Some(place) = place else {
            self.gap("world.acts.residue", format!("made: {} has no place", m.spec));
            return;
        };
        let known = we_space::items::mass_of(spec.as_str());
        let mass = if m.kg.is_finite() && m.kg > 0.0 { Some(m.kg) } else { known.map(|k| k.0) };
        let Some(mass_kg) = mass else {
            self.gap("world.acts.residue", format!("made: {} has no mass", m.spec));
            return;
        };
        let kind = if m.food.is_some() {
            ItemKind::Food
        } else {
            we_sim::gear::spec(spec.as_str()).map_or(ItemKind::Misc, we_sim::gear::item_kind)
        };
        for key in m.notes.keys() {
            self.gap("world.acts.residue", format!("made: {} keeps no {key}", m.spec));
        }
        for mark in &m.tags {
            self.gap("world.acts.residue", format!("made: {} keeps no {mark}", m.spec));
        }
        let by = m.owner.unwrap_or(actor);
        for _ in 0..m.count.max(1) {
            let before: std::collections::BTreeSet<ItemId> = self.st.items.iter().map(|i| i.id).collect();
            let ts = ThingSpec { spec: spec.clone(), kind, mass_kg, from: Vec::new(), state: ItemState::Whole };
            if !self.apply_one(Effect::ItemMade { spec: ts, by, at: place }, at) {
                return;
            }
            let new: Vec<ItemId> = self.st.items.iter().map(|i| i.id).filter(|i| !before.contains(i)).collect();
            if let (Some(state), [id]) = (m.food.as_ref(), new.as_slice()) {
                if !self.set_food_state(*id, state.clone()) {
                    self.gap("world.acts.residue", format!("made: {} has no item for its food state", m.spec));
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

    /// Applies routed residue rows in order, each to the store that owns it. The moods of one act
    /// follow its other rows as one batch: s07 3.3 gives one memory per person and act, of the
    /// kind of the act, weighed by the summed deltas.
    pub(crate) fn apply_residue(&mut self, rows: Vec<Row>, at: Instant) {
        for act in rows.chunk_by(|a, b| a.seq == b.seq && a.actor == b.actor) {
            let left = self.rows_left(act);
            self.apply_act_rows(&left, at);
            let moods: Vec<Effect> = left.iter().filter_map(|r| mood_of(&r.effect)).collect();
            if !moods.is_empty() {
                self.apply_all("mood", &moods, source_of(act).as_ref(), at);
            }
        }
    }

    /// The rows of one act that can still happen. An act that waited for its end planned its rows
    /// when it started: when a thing it uses up is gone by now, nobody is fed with it and nothing
    /// is made of it (as `we_sim::effects::settle_late` has it for the contract). Each row left out
    /// is a gap. What the act itself uses up on the way does not count: the things are looked up
    /// before its first row is applied.
    fn rows_left<'a>(&mut self, act: &'a [Row]) -> Vec<&'a Row> {
        let gone = |e: &TargetRef| item_of(e).is_some_and(|id| self.st.items.get(id).is_none());
        let lacking = act.iter().any(|r| match &r.effect {
            MatEffect::Consumed { thing, .. } => gone(thing),
            MatEffect::Made(m) => m.from.iter().any(gone),
            _ => false,
        });
        if !lacking {
            return act.iter().collect();
        }
        let makes = act.iter().any(|r| matches!(r.effect, MatEffect::Made(_)));
        let (out, left): (Vec<&Row>, Vec<&Row>) = act.iter().partition(|r| from_material(&r.effect, makes));
        for row in out {
            self.late(row);
        }
        left
    }

    /// The rows of one act but its moods.
    fn apply_act_rows(&mut self, act: &[&Row], at: Instant) {
        for &row in act.iter().filter(|r| mood_of(&r.effect).is_none()) {
            let unrouted = |e: &MatEffect| format!("{:?}:{}", row.owner, mat_kind(e)).to_lowercase();
            match &row.effect {
                // Charged by the pipeline.
                MatEffect::Time { .. } => {}
                MatEffect::Need { who, need, delta } => match (person_of(who), need) {
                    // Spent, not taken in: a contract need would mark a meal or a drink now. The
                    // effort of acts has no charge in the world yet (`ActEvent::EnergySpent` has no
                    // reader), whatever their family.
                    (Some(_), _) if *delta < 0.0 => {
                        self.gap("world.acts.residue", format!("{}:{need:?}:spent", unrouted(&row.effect)).to_lowercase());
                    }
                    // Nothing taken in and nothing spent (a step that took no time).
                    (Some(_), _) if *delta == 0.0 => {}
                    (Some(p), NeedKind::Kcal) => {
                        self.apply_one(Effect::Need { who: p, need: NeedKey::Hunger, delta: whole_i32(*delta) }, at);
                    }
                    (Some(p), NeedKind::Ml) => {
                        self.apply_one(Effect::Need { who: p, need: NeedKey::Thirst, delta: whole_i32(*delta) }, at);
                    }
                    (Some(p), NeedKind::SeaMl) => {
                        // The contract need has no salt water: the body drinks it directly.
                        let ml = delta.max(0.0);
                        if let Some(b) = self.st.people.get_mut(p).and_then(|x| x.body.as_mut()) {
                            b.drink(ml, true, false, &self.or.body);
                        }
                    }
                    (None, _) => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Intox { who: TargetRef::Actor(a), ethanol_g } => {
                    self.apply_one(Effect::Intox { who: *a, ethanol_g: ethanol_g.max(0.0) }, at);
                }
                // A world item is one thing: a use without a mass (whole, or by count) takes it.
                MatEffect::Consumed { thing, kg, .. } => match item_of(thing) {
                    Some(id) => {
                        let left = self.st.items.get(id).map(|it| kg.map_or(0.0, |k| it.mass_kg - k.max(0.0)));
                        if !left.is_some_and(|kg| self.set_mass(id, kg)) {
                            self.late(row);
                        }
                    }
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Made(m) => self.make_thing(row.actor, m, at),
                MatEffect::FoodSet { thing, state } => match item_of(thing) {
                    Some(id) => self.land_food(row, id, state),
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Num { entity, key, value } => match (item_of(entity), key.as_str()) {
                    (Some(id), "mass_kg") => {
                        if !self.set_mass(id, *value) {
                            self.late(row);
                        }
                    }
                    (Some(id), "spoil" | "cook" | "dry" | "ferm") if self.st.items.get(id).is_none() => self.late(row),
                    (Some(id), k @ ("spoil" | "cook" | "dry" | "ferm")) => {
                        let cur = self.st.items.get(id).and_then(|it| self.food_of(it));
                        match cur {
                            Some(mut s) => {
                                match k {
                                    "spoil" => s.spoil = *value,
                                    "cook" => s.cook = *value,
                                    "dry" => s.dry = *value,
                                    _ => s.ferm = *value,
                                }
                                if !self.set_food_state(id, s) {
                                    self.late(row);
                                }
                            }
                            None => self.gap("world.acts.residue", format!("{}:{k}", unrouted(&row.effect))),
                        }
                    }
                    (_, k) => self.gap("world.acts.residue", format!("{}:{k}", unrouted(&row.effect))),
                },
                MatEffect::State { entity, key, .. } if key == MARK_SHARP => match item_of(entity) {
                    Some(id) => self.whet(row, id, at),
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Qual(q) => {
                    let victim = q.victim.as_ref().and_then(person_of);
                    match (q.offence, q.actor.person()) {
                        (Some(kind), Some(actor)) if victim != Some(actor) => {
                            self.apply_one(Effect::Offence { kind, actor, victim }, at);
                        }
                        // A qualification with no law key is a label, not an offence.
                        _ => {}
                    }
                }
                // Work the family engine left to the world, which has no runner for it yet.
                MatEffect::Symbolic { what, key, delta, .. } if [REF_STEP, DELEGATED].contains(&what.as_str()) => {
                    self.gap("world.acts.residue", format!("{delta}:{what}:{key}"));
                }
                // Owners the world has no store for yet (see the module doc), moods `mood_of` has no
                // effect for, and calls of a port nobody serves.
                MatEffect::Intox { .. }
                | MatEffect::Mood { .. }
                | MatEffect::Poison { .. }
                | MatEffect::PoisonCut { .. }
                | MatEffect::Wound { .. }
                | MatEffect::State { .. }
                | MatEffect::Trace { .. }
                | MatEffect::Creature { .. }
                | MatEffect::Event { .. }
                | MatEffect::Symbolic { .. }
                | MatEffect::Perceived { .. }
                | MatEffect::Port(_)
                | MatEffect::Process { .. } => self.gap("world.acts.residue", unrouted(&row.effect)),
            }
        }
    }

    /// After the attempt: the residue of a staged act goes to its owners, and the typed-only
    /// effects of the pipeline are routed. An act the scene turned into a process keeps its
    /// residue until its work time has passed (attended: leaving the work drops it, but for land work,
    /// DECISIONS 47).
    pub(crate) fn settle_act(
        &mut self,
        reg: &super::FamilyRegistry,
        staged: &Staged,
        actor: ActorId,
        cls: &we_contracts::keys::ClassId,
        report: &we_acts::system::AttemptReport,
        facts: &we_acts::Facts,
        at: Instant,
    ) {
        let mut typed_food = false;
        if let Staged::Social { idx, target } = staged {
            match reg.social.get(*idx) {
                Some(fam) => self.settle_social(fam, actor, *target, cls, report, at),
                None => self.gap("world.acts.stage", format!("{}: no social family {idx}", cls.as_str())),
            }
        }
        if let Staged::Material { idx } = staged {
            let Some(fam) = reg.material.get(*idx) else {
                self.gap("world.acts.stage", format!("{}: no material family {idx}", cls.as_str()));
                return;
            };
            // Refused before the outcome: the staging was not consumed.
            fam.unstage(cls, actor);
            typed_food = report.ledger.ok && we_acts::ActFamily::id(fam).as_str() == we_acts_material::common::FOOD;
            let mut residues = fam.drain_residue();
            if report.process.is_some() {
                for r in &mut residues {
                    let then = std::mem::take(&mut r.effects);
                    r.effects = vec![MatEffect::Process { left_s: report.ledger.seconds, attend: true, then }];
                }
            }
            self.route_residues(&residues, at);
            self.report_unresolved(fam);
        }
        self.route_typed(cls.as_str(), &report.effects, typed_food, facts, at);
    }

    /// Routes the residues of acts that end now: deferred effects wait in the router, port calls run,
    /// and every other row is applied.
    fn route_residues(&mut self, residues: &[Residue], at: Instant) {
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
        self.land(ports, sink, at);
    }

    /// What one routing pass did: the port calls first, as they ran, then the rows.
    fn land(&mut self, ports: Option<WorldPorts>, sink: WorldSink, at: Instant) {
        if let Some(p) = ports {
            self.settle_elements(p, &sink.replies, at);
        }
        self.apply_residue(sink.rows, at);
    }

    /// The staged acts whose family engine could not resolve them had no family effects; each is
    /// the gap `world.acts.unresolved` with the reason of the engine.
    fn report_unresolved(&mut self, fam: &we_acts_material::MaterialFamily) {
        for e in fam.drain_errors() {
            self.gap("world.acts.unresolved", format!("{}: {}", e.class.as_str(), e.why));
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
            for d in self.acts_ext.router.queue.iter().filter(|d| d.due_s <= now_s) {
                // A process inside a due one may be due as well.
                port_calls(&d.effects, true, &mut calls);
            }
            let mut ports = self.element_ports(&calls, now);
            let mut sink = WorldSink { held: true, ..WorldSink::default() };
            let port = ports.as_mut().map(|p| p as &mut dyn ElementPort);
            self.acts_ext.router.due(now_s, port, &mut sink);
            self.with_open_gear(|e| e.land(ports, sink, now));
        }
        self.acts_ext.forget_landed();
    }

    /// Routes the typed-only effects of an attempt (those `we_acts::lower` has no contract
    /// effect for) to their owners. `typed_food`: the act ran a staged food engine, whose
    /// residue already carries the nutrition of what was eaten.
    pub(crate) fn route_typed(&mut self, verb: &str, effects: &[ActEffect], typed_food: bool, facts: &we_acts::Facts, at: Instant) {
        for fx in effects {
            match fx {
                ActEffect::Need { who: ActorId::Person(p), need, seconds, .. } => match need {
                    BodyNeed::Sleep => {
                        let minutes = whole_i32(seconds / 60.0);
                        if minutes > 0 {
                            self.apply_one(Effect::Need { who: *p, need: NeedKey::Sleep, delta: minutes }, at);
                        }
                    }
                    BodyNeed::Food if typed_food => {}
                    // The generic step says how long, not how much: no unit the body takes.
                    other => self.gap("world.acts.effect", format!("need:{}", other.key())),
                },
                ActEffect::Learn { who: ActorId::Person(p), about } => {
                    let key = match about {
                        KnowRef::Topic(t) => fact_key(t),
                        KnowRef::Entity(e) => fact_key(&format!("acts.known.{}", e.fact_word())),
                    };
                    match key {
                        Some(fact) => {
                            let fact = FactRef { fact, value: SimpleValue::flag(true), topic: None };
                            let source = KnowSource { kind: MemorySource::Seen, from: None };
                            self.apply_one(Effect::Learn { who: *p, fact, source }, at);
                        }
                        None => self.gap("world.acts.effect", "learn: no fact key"),
                    }
                }
                ActEffect::Obligation { from: ActorId::Person(d), to: Some(TargetRef::Actor(ActorId::Person(c))), topic } if d != c => {
                    // A promise: one deed owed, with no date (s07 3.12).
                    let now = at.minute().0;
                    let witnesses: Vec<PersonId> = self
                        .st
                        .whereabouts
                        .place_of(ActorId::Person(*d))
                        .map(|pl| self.st.whereabouts.who_at(pl).into_iter().filter_map(|a| a.person()).collect())
                        .unwrap_or_default();
                    let n = we_mind::person::obligations::NewObligation {
                        kind: we_mind::person::obligations::ObligationKind::Promise,
                        debtor: *d,
                        creditor: *c,
                        what: we_mind::person::obligations::Owed::Deed(topic.clone().unwrap_or_else(|| verb.to_string())),
                        amount: 1,
                        due: i64::MAX,
                        made: now,
                        witnesses,
                        terms: Vec::new(),
                    };
                    if let Err(e) = self.st.obligations.add(n) {
                        self.gap("world.acts.effect", format!("obligation:{e}"));
                    }
                }
                // The pipeline charged the time itself.
                ActEffect::Time { .. } | ActEffect::Wait { .. } => {}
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

/// \[NEW\] Mass below which what is left of a consumed thing is gone, kg (one gram).
pub const MASS_EPS_KG: f64 = 0.001;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use we_acts_material::body_care;
    use we_acts_material::common::NoDice;
    use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame, FoodThing, Where};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{PersonSlot, Role};
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;

    fn bare(seed: u64) -> (Engine<MemStore>, PersonId) {
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let e = Engine::genesis(WorldSeed(seed), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        (e, who)
    }

    /// A loaf in the hand of `who`.
    fn loaf(e: &mut Engine<MemStore>, who: PersonId) -> ItemId {
        let me = ActorId::Person(who);
        let at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("bread").unwrap(), 0.8, ItemSize::Small, at, Some(me))
    }

    /// Routes the family effects of one act of `who` and applies the rows, as `settle_act` does.
    fn apply(e: &mut Engine<MemStore>, who: PersonId, class: &str, effects: Vec<MatEffect>) {
        let now = e.st.now;
        let r = Residue { seq: 1, actor: ActorId::Person(who), class: ClassId::new(class).unwrap(), effects };
        e.route_residues(&[r], now);
    }

    /// The rows the body-care table gives a full success of `class`.
    fn care_rows(class: &str, who: PersonId, patient: Option<PersonId>) -> Vec<MatEffect> {
        let roles: BTreeMap<String, TargetRef> = patient.map(|p| ("patient".to_string(), TargetRef::Actor(ActorId::Person(p)))).into_iter().collect();
        let c = &body_care::data().classes[format!("body_care.{class}").as_str()];
        body_care::effects_of(&c.fx["full"], &roles, ActorId::Person(who))
    }

    /// Pleasure and arousal now.
    fn mood(e: &Engine<MemStore>, who: PersonId) -> (i16, i16) {
        let temper = we_mind::mind::mood::temper(e.st.seed, who);
        e.st.people.get(who).unwrap().mind.mood_at(temper, e.st.now.minute().0, &e.or.mind.mood)
    }

    /// Kind and other party of every memory, oldest first.
    fn memories(e: &Engine<MemStore>, who: PersonId) -> Vec<(String, Option<PersonId>)> {
        e.st.people.get(who).unwrap().mind.events.iter().map(|m| (m.kind.as_str().to_string(), m.who)).collect()
    }

    fn gaps(e: &Engine<MemStore>) -> Vec<String> {
        e.st.gaps.seen().filter(|(c, _)| c.as_str().starts_with("world.acts.residue")).map(|(_, s)| s.unwrap_or("").to_string()).collect()
    }

    /// s12 3.1.5: vomiting is mood -10, eating burnt food mood -5. The rows are the food engine's
    /// own; each lowers the pleasure of the person by its delta and is remembered under the name
    /// of the act (s07 3.3).
    #[test]
    fn the_moods_of_the_food_engine_reach_the_mind() {
        let (mut e, who) = bare(94);
        let me = ActorId::Person(who);
        let bread = TargetRef::Item(loaf(&mut e, who));
        let mut facts = FoodFacts::new(FoodActor::human(me));
        facts.things.push(FoodThing::food(bread.clone(), food::new_state("bread", &[FoodLabel::Burnt], 0.0), Where::Hand, 0.8));
        for (frame, want) in [(FoodFrame::new("vomit"), -10_i16), (FoodFrame::new("eat").with(Role::Patient, bread), -5)] {
            let v = food::judge(&frame, &facts).unwrap();
            let moods: Vec<MatEffect> =
                food::outcome(&v, None, &facts, &NoDice).effects.into_iter().filter(|x| matches!(x, MatEffect::Mood { .. })).collect();
            assert_eq!(moods.len(), 1, "{}", frame.class);
            let ((p0, a0), mut known) = (mood(&e, who), memories(&e, who));
            let class = format!("food.{}", frame.class);
            apply(&mut e, who, &class, moods);
            assert!(gaps(&e).is_empty(), "{class}: {:?}", e.st.gaps);
            assert_eq!(mood(&e, who), (p0 + want, a0), "{class}");
            known.push((class, None));
            assert_eq!(memories(&e, who), known);
        }
    }

    /// The mood steps of the body-care table move the mind like those of play/art/faith, also when
    /// they waited for the end of a long act, and both sides remember the act and each other. A
    /// step with no decided size stays a gap.
    #[test]
    fn the_mood_steps_of_body_care_reach_the_mind() {
        let (mut e, who) = bare(97);
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let step = i16::try_from(fx_mood("p", "improve").unwrap().1).unwrap();
        let (mut mine, mut theirs) = (memories(&e, who), memories(&e, other));
        let ((p0, a0), (q0, b0)) = (mood(&e, who), mood(&e, other));

        let then = care_rows("rest", who, None);
        apply(&mut e, who, "body_care.rest", vec![MatEffect::Process { left_s: 0.0, attend: true, then }]);
        assert_eq!((mood(&e, who), memories(&e, who)), ((p0, a0), mine.clone()), "still resting");
        e.residue_due();
        mine.push(("body_care.rest".into(), None));
        assert_eq!((mood(&e, who), memories(&e, who)), ((p0 + step, a0), mine.clone()));

        apply(&mut e, who, "body_care.play_with", care_rows("play_with", who, Some(other)));
        mine.push(("body_care.play_with".into(), Some(other)));
        theirs.push(("body_care.play_with".into(), Some(who)));
        assert_eq!((mood(&e, who), memories(&e, who)), ((p0 + 2 * step, a0), mine.clone()));
        assert_eq!((mood(&e, other), memories(&e, other)), ((q0 + step, b0), theirs.clone()));
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

        // Soothing: the pleasure has a size, the "calm" of the arousal has none.
        apply(&mut e, who, "body_care.soothe", care_rows("soothe", who, Some(other)));
        theirs.push(("body_care.soothe".into(), Some(who)));
        assert_eq!((mood(&e, other), memories(&e, other)), ((q0 + 2 * step, b0), theirs));
        assert_eq!((mood(&e, who), memories(&e, who)), ((p0 + 2 * step, a0), mine));
        assert_eq!(gaps(&e), ["body:symbolic"]);
    }

    fn put(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64) -> ItemId {
        let me = ActorId::Person(who);
        let at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        e.st.items.create(&mut e.st.ids, kind, SpecKey::new(spec).unwrap(), kg, ItemSize::Medium, at, Some(me))
    }

    fn details(e: &Engine<MemStore>, code: &str) -> Vec<String> {
        e.st.gaps.seen().filter(|(c, _)| c.as_str() == code).map(|(_, s)| s.unwrap_or("").to_string()).collect()
    }

    /// The effects the elements engine gives a full kindle of `wood` where `who` stands.
    fn kindle(e: &Engine<MemStore>, who: PersonId, wood: ItemId, flint: ItemId) -> Vec<MatEffect> {
        use we_acts_material::elements::{judge, outcome, ElFacts, ElFrame, ElItem};
        let me = ActorId::Person(who);
        let mut f = ElFacts::human(me);
        f.at = e.st.whereabouts.place_of(me).map(TargetRef::Place);
        f.materials = ElFacts::place_materials("yard", Some("dry"), false);
        f.held = vec![ElItem::of(TargetRef::Item(wood), "firewood", None, 2.0), ElItem::of(TargetRef::Item(flint), "flint_steel", None, 0.1)];
        let fr = ElFrame::new("kindle");
        let ruling = judge(&fr, &f).unwrap();
        outcome(&fr, &ruling, Some(we_core::scale::Degree::Great), &f).unwrap().effects
    }

    /// REQ-ACTS-MAT-ELEM: the port calls of an elements act are served over the store of the world. The
    /// fire a kindle lights uses up the wood, is saved with the world and burns out over the days.
    #[test]
    fn a_kindled_fire_is_kept_and_burns_out_in_the_world() {
        let (mut e, who) = bare(98);
        let place = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let (wood, flint) = (put(&mut e, who, ItemKind::Misc, "firewood", 2.0), put(&mut e, who, ItemKind::Tool, "flint_steel", 0.1));
        let fx = kindle(&e, who, wood, flint);
        apply(&mut e, who, "elements.kindle", fx);
        let fire = &e.acts_ext.elements.fires[&place];
        assert!(fire.source.lit && fire.source.fuel_kg == 2.0, "{fire:?}");
        assert!(e.st.items.get(wood).is_none(), "the wood is on the fire");
        assert!(e.st.items.get(flint).is_some());
        for code in ["world.acts.port", "world.acts.element"] {
            assert!(details(&e, code).is_empty(), "{:?}", e.st.gaps);
        }
        assert!(gaps(&e).iter().all(|g| !g.contains("port")), "{:?}", e.st.gaps);

        let kept = e.acts_ext.elements.clone();
        e.close().unwrap();
        let mut e = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(e.acts_ext.elements, kept, "the fire is in the save");
        let minute = e.now().minute().0 + 3 * we_core::time::STD_DAY_MINUTES;
        let day = minute.div_euclid(we_core::time::STD_DAY_MINUTES);
        e.acts_day(Instant::at_minute(minute), day, day - 1);
        assert!(e.acts_ext.elements.is_empty(), "burnt out: {:?}", e.acts_ext.elements);
        // An idle store leaves no trace in the save.
        assert_eq!(serde_json::to_string(&ActsExt::default()).unwrap(), "{}");
    }

    /// The calls of a long act run when it ends, at the place where the work was done; one that cannot
    /// be done is a gap with its reason and changes nothing.
    #[test]
    fn a_deferred_kindle_lights_its_fire_at_its_end_and_a_failed_call_is_a_gap() {
        let (mut e, who) = bare(99);
        let place = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let (wood, flint) = (put(&mut e, who, ItemKind::Misc, "firewood", 2.0), put(&mut e, who, ItemKind::Tool, "flint_steel", 0.1));
        let then = kindle(&e, who, wood, flint);
        let fan: Vec<MatEffect> = then
            .iter()
            .filter_map(|x| match x {
                MatEffect::Port(c) if c.primitive == "ignite" => {
                    let fan = PortCall { port: "fire.fan".into(), cls: "el.fan".into(), primitive: "exert_force".into(), roles: BTreeMap::new(), ..PortCall::clone(c) };
                    Some(MatEffect::Port(Box::new(fan)))
                }
                _ => None,
            })
            .collect();
        assert_eq!(fan.len(), 1);
        apply(&mut e, who, "elements.fan", fan);
        assert_eq!(details(&e, "world.acts.port"), ["el.fan:fire.fan:no_fire"]);
        assert!(gaps(&e).is_empty(), "a served call that fails is one gap: {:?}", e.st.gaps);
        assert!(e.acts_ext.is_empty());
        assert_eq!(e.st.items.get(wood).map(|it| (it.mass_kg, it.state)), Some((2.0, ItemState::Whole)));

        apply(&mut e, who, "elements.kindle", vec![MatEffect::Process { left_s: 0.0, attend: true, then }]);
        assert!(e.acts_ext.elements.is_empty(), "still at it");
        // He is somewhere else by the time it lands.
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        let away = if place == home { street } else { home };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), away));
        e.residue_due();
        assert_eq!(e.acts_ext.elements.fires.keys().copied().collect::<Vec<_>>(), [place], "{:?}", e.st.gaps);
        assert!(e.acts_ext.elements.fires[&place].source.lit);
        assert!(e.st.items.get(wood).is_none());
    }

    /// A chosen night is slept through: the body sleeps as long as the act takes, not the 10 min of its core step.
    #[test]
    fn a_chosen_sleep_lasts_as_long_as_the_act() {
        let (mut e, who) = bare(105);
        let c = e.attach(who, crate::control::ControlMode::External).unwrap();
        let now = e.st.now.minute().0;
        let sleep = we_contracts::control::Frame { class: ClassId::new("body_care.sleep").unwrap(), roles: Default::default(), amount: None };
        let r = e.dispatch_free_in(c, who, &sleep, None);
        assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
        assert!(r.minutes >= 240, "{r:?}");
        let p = e.st.people.get(who).unwrap();
        assert!(p.body.as_ref().unwrap().asleep());
        // Lying down takes a second or two of the act.
        assert!((r.minutes - (p.ext.woke - now)).abs() <= 1, "{} of {} min, gaps {:?}", p.ext.woke - now, r.minutes, e.st.gaps);
    }

    /// Hours ago he ate and drank; the minutes of both, as the body view reads them.
    fn fasting(e: &mut Engine<MemStore>, who: PersonId) -> (i64, i64) {
        let then = e.st.now.minute().0 - 480;
        let ext = &mut e.st.people.get_mut(who).unwrap().ext;
        (ext.last_meal, ext.last_drink) = (then, then);
        (then, then)
    }

    fn fed(e: &Engine<MemStore>, who: PersonId) -> (i64, i64) {
        let ext = &e.st.people.get(who).unwrap().ext;
        (ext.last_meal, ext.last_drink)
    }

    /// What an act takes out of a body is no meal and no drink; nothing charges it yet, so it is a gap.
    /// What is eaten and drunk still counts.
    #[test]
    fn a_spent_need_is_a_gap_and_no_meal() {
        let (mut e, who) = bare(104);
        let me = TargetRef::Actor(ActorId::Person(who));
        let need = |need: NeedKind, delta: f64| MatEffect::Need { who: me.clone(), need, delta };
        let then = fasting(&mut e, who);
        apply(&mut e, who, "land.weed", vec![need(NeedKind::Kcal, -0.0), need(NeedKind::Ml, 0.0)]);
        assert_eq!(fed(&e, who), then);
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

        apply(&mut e, who, "land.plow", vec![need(NeedKind::Kcal, -350.0), need(NeedKind::Ml, -60.0)]);
        assert_eq!(fed(&e, who), then, "work is no meal");
        let got: BTreeSet<String> = gaps(&e).into_iter().collect();
        assert_eq!(got, BTreeSet::from(["body:need:kcal:spent".to_string(), "body:need:ml:spent".to_string()]));

        let now = e.st.now.minute().0;
        apply(&mut e, who, "food.eat", vec![need(NeedKind::Kcal, 350.0)]);
        assert_eq!(fed(&e, who), (now, then.1));
        apply(&mut e, who, "food.drink", vec![need(NeedKind::Ml, 250.0)]);
        assert_eq!(fed(&e, who), (now, now));
    }

    /// Plowing staged on the land family leaves the plowman as hungry as he was, and says that nobody
    /// charged his effort.
    #[test]
    fn plowing_is_no_meal() {
        use crate::control::ControlMode;
        use we_contracts::control::Frame;
        let (mut e, who) = bare(105);
        let me = ActorId::Person(who);
        let c = e.attach(who, ControlMode::External).unwrap();
        let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.items.create(&mut e.st.ids, ItemKind::Tool, SpecKey::new("spade").unwrap(), 2.0, ItemSize::Small, hand, Some(me));
        let site = e.st.people.get(who).unwrap().core.site;
        let field = e.graphs[&site].keys["field"];
        assert!(crate::engine::put(&mut e.st, me, field));
        let then = fasting(&mut e, who);
        let plow = Frame { class: ClassId::new("land.plow").unwrap(), roles: BTreeMap::new(), amount: None };
        // A bad roll is tried again.
        let done = (0..20).any(|_| e.dispatch_free(c, who, &plow).done);
        assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        assert_eq!(fed(&e, who), then);
        assert!(gaps(&e).contains(&"body:need:kcal:spent".to_string()), "{:?}", e.st.gaps);
    }

    /// A made thing keeps its mass; the numbers its record has no field for are gaps, one each.
    #[test]
    fn the_notes_of_a_made_thing_are_gaps() {
        let (mut e, who) = bare(103);
        let mut m = MadeThing::new("sheaves", 3.0);
        m.notes = BTreeMap::from([("grain_kg".to_string(), 1.2), ("lot".to_string(), 4.0)]);
        apply(&mut e, who, "land.reap", vec![MatEffect::Made(m)]);
        let kg: Vec<f64> = e.st.items.iter().filter(|i| i.spec.as_str() == "sheaves").map(|i| i.mass_kg).collect();
        assert_eq!(kg, [3.0], "{:?}", e.st.gaps);
        let got: BTreeSet<String> = gaps(&e).into_iter().collect();
        assert_eq!(got, BTreeSet::from(["made: sheaves keeps no grain_kg".to_string(), "made: sheaves keeps no lot".to_string()]));
    }

    /// The marks of a made thing (a raw pot, fine work) have no field in its record either: each is a gap,
    /// so nobody takes the plain bowl of the world for the one the potter made.
    #[test]
    fn the_marks_of_a_made_thing_are_gaps() {
        let (mut e, who) = bare(104);
        let mut m = MadeThing::new("raw_bowl", 0.6);
        m.tags = vec!["quality:fine".to_string(), "mark:raw".to_string()];
        apply(&mut e, who, "craft.mould", vec![MatEffect::Made(m)]);
        let kg: Vec<f64> = e.st.items.iter().filter(|i| i.spec.as_str() == "raw_bowl").map(|i| i.mass_kg).collect();
        assert_eq!(kg, [0.6], "{:?}", e.st.gaps);
        let got: BTreeSet<String> = gaps(&e).into_iter().collect();
        assert_eq!(got, BTreeSet::from(["made: raw_bowl keeps no mark:raw".to_string(), "made: raw_bowl keeps no quality:fine".to_string()]));
    }

    /// What the ports change of things and bodies lands on the records of the world.
    #[test]
    fn the_changes_of_the_ports_reach_things_and_bodies() {
        use super::super::elements::ElementChange;
        let (mut e, who) = bare(100);
        let me = ActorId::Person(who);
        let shirt = put(&mut e, who, ItemKind::Clothing, "shirt", 0.3);
        let torch = put(&mut e, who, ItemKind::Light, "torch", 0.8);
        let pot = put(&mut e, who, ItemKind::Container, "pot", 0.8);
        let change = |e: &mut Engine<MemStore>, changes: Vec<ElementChange>| {
            let ports = WorldPorts {
                store: std::mem::take(&mut e.acts_ext.elements),
                features: std::mem::take(&mut e.link.features),
                views: BTreeMap::new(),
                minute: 0,
                changes,
            };
            let now = e.st.now;
            e.settle_elements(ports, &[], now);
        };
        let state = |e: &Engine<MemStore>, id: ItemId| e.st.items.get(id).unwrap().state;
        change(&mut e, vec![ElementChange::Lit { item: torch, on: true }, ElementChange::Wet { item: shirt, soak_kg: 0.2 }]);
        assert_eq!((state(&e, torch), state(&e, shirt)), (ItemState::Lit, ItemState::Wet));
        assert_eq!(e.st.items.get(shirt).unwrap().soak, Some(0.2));
        // Water over a lit torch: wet, and not made whole by going out.
        change(&mut e, vec![ElementChange::Wet { item: torch, soak_kg: 0.1 }, ElementChange::Lit { item: torch, on: false }]);
        assert_eq!(state(&e, torch), ItemState::Wet);
        assert!(details(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
        // Half dry: the rest of the water is on the record.
        change(&mut e, vec![ElementChange::Dried { item: shirt, kg: 0.05 }]);
        assert_eq!(state(&e, shirt), ItemState::Wet);
        assert!((e.st.items.get(shirt).unwrap().soak.unwrap() - 0.15).abs() < 1e-12);
        assert!(details(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
        change(&mut e, vec![ElementChange::Dried { item: shirt, kg: 0.2 }]);
        assert_eq!(state(&e, shirt), ItemState::Whole);
        assert_eq!(e.st.items.get(shirt).unwrap().soak, None);

        let clothes = |e: &Engine<MemStore>| {
            let c = &e.st.people.get(who).unwrap().body.as_ref().unwrap().clothing;
            (c.water_kg, c.hold_kg)
        };
        change(&mut e, vec![ElementChange::WetBody { who: me, kg: 1000.0 }]);
        let (water, hold) = clothes(&e);
        assert_eq!(water, hold, "clothes hold no more");
        change(&mut e, vec![ElementChange::DriedBody { who: me, kg: 1000.0 }]);
        assert_eq!(clothes(&e).0, 0.0);
        change(&mut e, vec![ElementChange::SoakBody { who: me }]);
        assert_eq!(clothes(&e).0, hold);

        // The water of a vessel goes with it.
        e.acts_ext.elements.water.insert(pot, crate::dispatch::HeldWater { kg: 1.0, temp_c: 10.0, boiled: false });
        assert!(e.set_mass(pot, 0.0));
        assert!(e.acts_ext.elements.is_empty());
    }

    /// The details of the `world.acts.late` gaps.
    fn late(e: &Engine<MemStore>) -> BTreeSet<String> {
        e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.acts.late").map(|(_, s)| s.unwrap_or("").to_string()).collect()
    }

    /// The rows of a long act, held until its end.
    fn held(then: Vec<MatEffect>) -> Vec<MatEffect> {
        vec![MatEffect::Process { left_s: 0.0, attend: true, then }]
    }

    /// Two long meals on one (burnt) loaf, both planned while it was there: the first eats it, the
    /// second gets neither its energy nor its taste, and what he missed is reported.
    #[test]
    fn one_loaf_feeds_one_of_two_long_meals() {
        let (mut e, who) = bare(98);
        let first = e.st.people.keys().find(|p| *p != who).unwrap();
        let bread = loaf(&mut e, who);
        let id = TargetRef::Item(bread);
        for p in [first, who] {
            // Room in the stomach for a whole loaf.
            e.st.people.get_mut(p).unwrap().body.as_mut().unwrap().needs.reserves.store_kcal = 0.0;
            let mut facts = FoodFacts::new(FoodActor::human(ActorId::Person(p)));
            facts.things.push(FoodThing::food(id.clone(), food::new_state("bread", &[FoodLabel::Burnt], 0.0), Where::Hand, 0.8));
            let v = food::judge(&FoodFrame::new("eat").with(Role::Patient, id.clone()), &facts).unwrap();
            let meal = food::outcome(&v, None, &facts, &NoDice).effects;
            assert!(meal.iter().any(|x| matches!(x, MatEffect::Consumed { .. })), "{meal:?}");
            apply(&mut e, p, "food.eat", held(meal));
        }
        let ate = |e: &Engine<MemStore>, p: PersonId| e.st.people.get(p).unwrap().body.as_ref().unwrap().needs.reserves.gut_kcal;
        let (ate1, ate2) = (ate(&e, first), ate(&e, who));
        let (mood2, known2) = (mood(&e, who), memories(&e, who));
        e.residue_due();
        assert!(e.st.items.get(bread).is_none());
        assert!(ate(&e, first) > ate1, "{:?}", e.st.gaps);
        assert_eq!(ate(&e, who), ate2, "fed by a loaf that is gone");
        assert_eq!((mood(&e, who), memories(&e, who)), (mood2, known2));
        let late = late(&e);
        for want in [format!("food.eat:consumed:{}", ent_key(&id)), "food.eat:need".into(), "food.eat:mood".into()] {
            assert!(late.contains(&want), "{want}: {late:?}");
        }
    }

    /// Two long acts make a thing of the same flour: there is one product, and the act that finds
    /// no flour does not use up its other input either.
    #[test]
    fn one_input_makes_one_of_two_long_products() {
        let (mut e, who) = bare(99);
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let shared = loaf(&mut e, who);
        let count = |e: &Engine<MemStore>| e.st.items.iter().filter(|i| i.spec.as_str() == "mixture").count();
        let before = count(&e);
        let mut own = Vec::new();
        for p in [other, who] {
            let mine = loaf(&mut e, p);
            own.push(mine);
            let mut m = MadeThing::new("mixture", 1.0);
            m.from = vec![TargetRef::Item(shared), TargetRef::Item(mine)];
            m.at = e.st.whereabouts.place_of(ActorId::Person(who)).map(TargetRef::Place);
            let rows = vec![
                MatEffect::Consumed { thing: TargetRef::Item(shared), kg: None, count: None },
                MatEffect::Consumed { thing: TargetRef::Item(mine), kg: Some(0.2), count: None },
                MatEffect::Made(m),
            ];
            apply(&mut e, p, "craft.mix", held(rows));
        }
        e.residue_due();
        assert_eq!(count(&e), before + 1, "{:?}", e.st.gaps);
        let kg = |id: ItemId| e.st.items.get(id).unwrap().mass_kg;
        assert!((kg(own[0]) - 0.6).abs() < 1e-9, "{}", kg(own[0]));
        assert_eq!(kg(own[1]), 0.8);
        let key = |id: ItemId| ent_key(&TargetRef::Item(id));
        let want = [
            format!("craft.mix:consumed:{}", key(shared)),
            format!("craft.mix:consumed:{}", key(own[1])),
            "craft.mix:made:mixture".to_string(),
        ];
        assert_eq!(late(&e), BTreeSet::from(want));
    }

    /// Every held row on a thing that is gone by its due time is reported, and leaves no food
    /// state of a thing that does not exist.
    #[test]
    fn a_held_row_on_a_thing_that_is_gone_is_a_gap() {
        let (mut e, who) = bare(100);
        let bread = loaf(&mut e, who);
        let id = TargetRef::Item(bread);
        let num = |key: &str| MatEffect::Num { entity: id.clone(), key: key.into(), value: 0.5 };
        let rows = [
            ("food.chill", MatEffect::FoodSet { thing: id.clone(), state: food::new_state("bread", &[FoodLabel::Chilled], 0.0) }),
            ("food.bake", num("mass_kg")),
            ("food.dry", num("dry")),
            ("food.eat", MatEffect::Consumed { thing: id.clone(), kg: Some(0.1), count: None }),
        ];
        for (class, row) in rows {
            apply(&mut e, who, class, held(vec![row]));
        }
        e.remove_item(bread);
        e.residue_due();
        let key = ent_key(&id);
        let want = [("food.chill", "food_set"), ("food.bake", "num"), ("food.dry", "num"), ("food.eat", "consumed")];
        assert_eq!(late(&e), want.iter().map(|(c, k)| format!("{c}:{k}:{key}")).collect::<BTreeSet<_>>());
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
        assert!(!e.acts_ext.food.contains_key(&bread));
    }

    /// Food whose bad part was cut off is good again: its record is whole, and its food state is the
    /// one the act left, not the spoiled one a broken record stands for.
    #[test]
    fn food_that_is_good_again_is_whole() {
        let (mut e, who) = bare(101);
        let bread = loaf(&mut e, who);
        e.st.items.get_mut(bread).unwrap().state = ItemState::Broken;
        let good = food::new_state("bread", &[], 0.5);
        apply(&mut e, who, "food.cut", vec![MatEffect::FoodSet { thing: TargetRef::Item(bread), state: good }]);
        let it = e.st.items.get(bread).unwrap();
        assert_eq!(it.state, ItemState::Whole);
        assert_eq!(e.food_of(it).map(|s| s.spoil), Some(0.5));
    }

    /// A tool in the hand of `who`.
    fn tool(e: &mut Engine<MemStore>, who: PersonId, spec: &str, kg: f64) -> ItemId {
        let me = ActorId::Person(who);
        let at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.items.create(&mut e.st.ids, ItemKind::Tool, SpecKey::new(spec).unwrap(), kg, ItemSize::Small, at, Some(me))
    }

    fn state_change(id: ItemId, key: &str) -> Effect {
        Effect::EntityState { entity: TargetRef::Item(id), from: None, to: StateKey::new(key).unwrap() }
    }

    fn open_state(e: &Engine<MemStore>, id: ItemId) -> Option<&str> {
        e.st.entity_states.get(&TargetRef::Item(id)).map(|k| k.as_str())
    }

    /// REQ-ACTS-MAT-5: a knife whetted with `craft.sharpen` has the edge of a sharp one in the craft
    /// engine (s12 3.3.2: caps x1.15), whether it was plain or whetted before. The core plan of the act
    /// ends with the state "moved", which must not be what is left of it.
    #[test]
    fn craft_sharpen_sharpens_a_plain_and_a_whetted_knife() {
        use crate::control::{ControlMode, HKey};
        use we_acts_material::Typed;
        use we_contracts::acts::{ActFrame, RoleFill};
        use we_contracts::control::{EntityRef, Frame, Handle};
        use we_core::scale::SkillId;
        for (seed, whetted) in [(105, false), (106, true)] {
            let (mut e, who) = bare(seed);
            let me = ActorId::Person(who);
            let c = e.attach(who, ControlMode::External).unwrap();
            let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
            for id in carried {
                e.st.remove_item(id).unwrap();
            }
            // A practised hand; the roll may still fail.
            e.st.people.get_mut(who).unwrap().mind.learned.insert(SkillId::CRAFT, 90);
            let stone = tool(&mut e, who, "whetstone", 0.3);
            // The core step `wet` needs water: at hand, in the bag.
            let bag = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
            e.st.items.create(&mut e.st.ids, ItemKind::Misc, SpecKey::new("water").unwrap(), 1.0, ItemSize::Small, bag, Some(me));
            let edge = |e: &mut Engine<MemStore>, knife: ItemId| {
                let af = ActFrame {
                    cls: ClassId::new("craft.sharpen").unwrap(),
                    lemma: None,
                    roles: [(Role::Patient, knife), (Role::Instrument, stone)].into_iter().map(|(r, id)| (r, RoleFill::Entity(TargetRef::Item(id)))).collect(),
                    unbound: Vec::new(),
                    source: we_contracts::scales::FrameSource::Free,
                };
                let acts = std::sync::Arc::clone(&e.acts);
                let facts = e.act_facts(who, &acts.catalog);
                let Typed::Craft { facts, .. } = e.craft_typed(who, "sharpen", &af, &facts).unwrap() else { panic!("not a craft act") };
                facts.thing(&TargetRef::Item(knife)).unwrap().cap("edge").unwrap()
            };
            let mut tries = 0;
            let knife = loop {
                // A new knife for each try: a botched one breaks it.
                let knife = tool(&mut e, who, "knife", 0.15);
                if whetted {
                    let now = e.st.now;
                    assert!(e.apply_one(state_change(knife, SHARPENED), now), "{:?}", e.st.gaps);
                }
                let before = if whetted { 1.15 } else { 1.0 };
                let cap = edge(&mut e, knife);
                assert!((cap - before).abs() < 1e-9, "whetted {whetted}: cap {cap} before the act");
                let s = e.sessions.get_mut(&c).unwrap();
                let frame = Frame {
                    class: ClassId::new("craft.sharpen").unwrap(),
                    roles: [(Role::Patient, knife), (Role::Instrument, stone)].into_iter().map(|(r, id)| (r, EntityRef::Thing(Handle(s.handle(HKey::Item(id)))))).collect(),
                    amount: None,
                };
                let r = e.dispatch_free_in(c, who, &frame, None);
                let log = e.st.acts.log.last().unwrap();
                assert!(log.ok && log.refusal.is_none(), "{log:?}");
                if r.done {
                    break knife;
                }
                e.st.remove_item(knife).unwrap();
                tries += 1;
                assert!(tries < 20, "no whetting succeeded: {:?}", e.st.acts.log.last());
            };
            let failed: Vec<&str> = e.st.gaps.seen().map(|(k, _)| k.as_str()).filter(|k| ["world.acts.typed", "world.dispatch.effects", "world.acts.residue.apply"].contains(k)).collect();
            assert!(failed.is_empty(), "staged and applied: {:?}", e.st.gaps);
            assert_eq!(open_state(&e, knife), Some(SHARPENED), "whetted {whetted}");
            let cap = edge(&mut e, knife);
            assert!((cap - 1.15).abs() < 1e-9, "whetted {whetted}: cap {cap} after the act");
        }
    }

    /// The mark of a long whetting lands at its end on the state its contract left. A knife that is
    /// gone by then is reported, and a mark the world has no store for changes nothing and is a gap.
    #[test]
    fn the_mark_of_a_long_whetting_lands_at_its_end() {
        let (mut e, who) = bare(107);
        let (knife, lost) = (tool(&mut e, who, "knife", 0.15), tool(&mut e, who, "knife", 0.15));
        let mark = |id: ItemId, key: &str| MatEffect::State { entity: TargetRef::Item(id), key: key.into(), value: "plain".into() };
        for id in [knife, lost] {
            apply(&mut e, who, "craft.sharpen", held(vec![mark(id, MARK_SHARP)]));
        }
        let now = e.st.now;
        assert!(e.apply_one(state_change(knife, "moved"), now), "{:?}", e.st.gaps);
        e.remove_item(lost);
        e.residue_due();
        assert_eq!(open_state(&e, knife), Some(SHARPENED));
        assert_eq!(open_state(&e, lost), None);
        assert_eq!(late(&e), BTreeSet::from([format!("craft.sharpen:state:{}", ent_key(&TargetRef::Item(lost)))]));
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

        apply(&mut e, who, "craft.polish", vec![mark(knife, "mark:polished")]);
        assert_eq!(open_state(&e, knife), Some(SHARPENED));
        assert!(matches!(gaps(&e).as_slice(), [g] if g.ends_with(":state")), "{:?}", e.st.gaps);
    }

    /// Raw meat in the hand of `who`.
    fn meat(e: &mut Engine<MemStore>, who: PersonId) -> ItemId {
        let me = ActorId::Person(who);
        let at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("meat").unwrap(), 0.5, ItemSize::Small, at, Some(me))
    }

    fn food_now(e: &Engine<MemStore>, id: ItemId) -> FoodState {
        e.food_of(e.st.items.get(id).unwrap()).unwrap()
    }

    /// `who` puts the food in the cold: the rows are the food engine's own, and the chilled state
    /// waits for the passive time.
    fn chill(e: &mut Engine<MemStore>, who: PersonId, id: ItemId) {
        let mut facts = FoodFacts::new(FoodActor::human(ActorId::Person(who)));
        facts.place.cold = true;
        facts.things.push(FoodThing::food(TargetRef::Item(id), food_now(e, id), Where::Hand, 0.5));
        let v = food::judge(&FoodFrame::new("chill").with(Role::Patient, TargetRef::Item(id)), &facts).unwrap();
        let before = food_now(e, id);
        apply(e, who, "food.chill", food::outcome(&v, None, &facts, &NoDice).effects);
        assert_eq!((e.acts_ext.router.pending(), food_now(e, id)), (1, before), "the chilling waits");
    }

    /// The passive time of every held row is over.
    fn all_land(e: &mut Engine<MemStore>) {
        while let Some(due) = e.acts_ext.router.next_due() {
            e.st.now = due_instant(due);
            e.residue_due();
        }
        assert!(e.acts_ext.planned_from.is_empty(), "{:?}", e.acts_ext.planned_from);
        assert!(late(e).is_empty() && gaps(e).is_empty(), "{:?}", e.st.gaps);
    }

    /// Meat put in the cold and spoiled before it was chilled stays spoiled: chilling does not
    /// make it fresh again, it is spoiled and chilled.
    #[test]
    fn food_spoiled_while_it_chills_stays_spoiled() {
        let (mut e, who) = bare(103);
        let id = meat(&mut e, who);
        chill(&mut e, who, id);
        let now = e.st.now;
        assert!(e.apply_one(Effect::ItemState { item: id, from: None, to: ItemState::Broken }, now), "{:?}", e.st.gaps);
        let mut want = food_now(&e, id);
        assert!(food::food_level(&want) >= SpoilLevel::Spoiled, "{want:?}");
        all_land(&mut e);
        want.labels.insert(FoodLabel::Chilled);
        assert_eq!(food_now(&e, id), want);
        assert_eq!(e.st.items.get(id).unwrap().state, ItemState::Broken);
    }

    /// Meat put in the cold and cooked before it was chilled is cooked and chilled, not raw again.
    #[test]
    fn food_cooked_while_it_chills_stays_cooked() {
        let (mut e, who) = bare(104);
        let id = meat(&mut e, who);
        chill(&mut e, who, id);
        let now = e.st.now;
        let cooked = Effect::EntityState { entity: TargetRef::Item(id), from: None, to: StateKey::new("cooked").unwrap() };
        e.apply_act_contract(&[cooked], false, now, "t.contract");
        let mut want = food_now(&e, id);
        assert!(want.has(FoodLabel::Cooked) && !want.has(FoodLabel::Raw), "{want:?}");
        all_land(&mut e);
        want.labels.insert(FoodLabel::Chilled);
        assert_eq!(food_now(&e, id), want);
    }

    /// An act that sets a food state at once and another later (fermenting, then fermented) plans the
    /// second on the first: its label goes away again, and the cut made in between stays.
    #[test]
    fn a_later_food_state_of_an_act_follows_its_first() {
        for long in [false, true] {
            let (mut e, who) = bare(105);
            let id = meat(&mut e, who);
            let raw = food_now(&e, id);
            let set = |state: &FoodState| MatEffect::FoodSet { thing: TargetRef::Item(id), state: state.clone() };
            let mut first = raw.clone();
            first.labels.insert(FoodLabel::Fermenting);
            let mut last = raw.clone();
            last.labels.insert(FoodLabel::Fermented);
            last.ferm = 1.0;
            let after = |left_s: f64, then: Vec<MatEffect>| MatEffect::Process { left_s, attend: false, then };
            let mut rows = vec![set(&first), after(600.0, vec![set(&last)])];
            if long {
                // The work itself took time too: both rows are held, one inside the other.
                rows = vec![after(60.0, rows)];
            }
            apply(&mut e, who, "food.ferment", rows);
            if long {
                assert_eq!(food_now(&e, id), raw);
                e.st.now = due_instant(e.acts_ext.router.next_due().unwrap());
                e.residue_due();
            }
            assert_eq!(food_now(&e, id), first, "long {long}");
            let mut cut = first.clone();
            cut.labels.insert(FoodLabel::Sliced);
            assert!(e.set_food_state(id, cut));
            all_land(&mut e);
            last.labels.insert(FoodLabel::Sliced);
            assert_eq!(food_now(&e, id), last, "long {long}");
        }
    }

    /// Two part cookings planned on the same raw food add up to cooked food; spoilage only grows, and
    /// a share an act does not change is the one of now.
    #[test]
    fn a_food_change_is_rebased_on_the_food_of_now() {
        let raw = food::new_state("meat", &[], 0.0);
        let half = food::cook_apply(&raw, food::CookMethod::Roast, 0.6).state;
        let done = rebased(&half, &raw, &half);
        assert!(done.has(FoodLabel::Cooked) && !done.has(FoodLabel::Under) && !done.has(FoodLabel::Raw), "{done:?}");
        assert!((done.cook - 1.2).abs() < 1e-9);
        assert_eq!(rebased(&raw, &raw, &half), half, "nothing happened in between");

        let mut now = raw.clone();
        (now.spoil, now.dry, now.ferm) = (0.7, 0.4, 0.3);
        let mut dried = raw.clone();
        (dried.spoil, dried.dry) = (0.2, 1.0);
        let s = rebased(&now, &raw, &dried);
        assert!((s.spoil - 0.9).abs() < 1e-9);
        assert_eq!((s.dry, s.ferm), (1.0, 0.3));
        assert_eq!(rebased(&now, &dried, &raw), now, "nothing is taken back");
    }

    /// A staged act its family engine cannot resolve is a gap with the reason, once.
    #[test]
    fn an_unresolved_staged_act_is_a_gap() {
        use we_acts::{ActFamily, Plan};
        use we_acts_material::body_care::{BcFacts, BcFrame};
        use we_acts_material::{MaterialFamily, Typed};
        let (mut e, who) = bare(102);
        let me = ActorId::Person(who);
        let fam = MaterialFamily::body_care().unwrap();
        let class = ClassId::new("body_care.wash_hands").unwrap();
        let mut facts = BcFacts::new(me);
        facts.tempo = 0.0;
        fam.stage(&class, Typed::BodyCare { frame: BcFrame::new("wash_hands"), facts }).unwrap();
        let frame = we_contracts::acts::ActFrame {
            cls: class,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        fam.outcome_extra(&Plan { frame, steps: Vec::new() }, we_core::scale::Degree::Success, &we_acts::human_facts(), me, 1, &mut Vec::new());
        e.report_unresolved(&fam);
        let seen = |e: &Engine<MemStore>| -> Vec<String> {
            e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.acts.unresolved").map(|(_, s)| s.unwrap_or("").to_string()).collect()
        };
        assert_eq!(seen(&e), ["body_care.wash_hands: tempo must be > 0"]);
        assert_eq!(fam.errors_len(), 0);
    }

    /// A long meal uses up its food between the moments of a scene, and the links read the scene's
    /// copy of a thing: a loaf eaten up is out of the scene and of the hand there, one eaten in part
    /// weighs what is left. One portion of bread is 0.8 kg.
    #[test]
    fn a_long_meal_in_a_scene_uses_up_the_scenes_loaf() {
        use crate::control::ControlMode;
        use we_contracts::control::{Choice, Frame, Intent};
        use we_contracts::keys::SceneKey;
        use we_contracts::scales::{CastTier, SceneKind};
        use we_contracts::scene::{CastRole, SceneSpec};
        use we_core::time::Span;
        for (kg, left) in [(0.8, None), (3.0, Some(2.2_f64))] {
            let (mut e, who) = bare(63);
            let other = e.st.people.iter().find(|(p, x)| *p != who && x.core.alive && x.body.is_some()).unwrap().0;
            let me = ActorId::Person(who);
            let place = e.st.whereabouts.place_of(me).unwrap();
            crate::engine::put(&mut e.st, ActorId::Person(other), place);
            // Free hands: whatever genesis put in them goes to the bag.
            let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
            for id in carried {
                let it = e.st.items.get_mut(id).unwrap();
                if it.at.in_hand_of(me) {
                    it.at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
                }
            }
            let bread = loaf(&mut e, who);
            e.st.items.get_mut(bread).unwrap().mass_kg = kg;
            let c = e.attach(who, ControlMode::External).unwrap();
            let c_other = e.attach(other, ControlMode::External).unwrap();
            let role = |p: PersonId| CastRole {
                actor: ActorId::Person(p),
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            };
            let spec = SceneSpec {
                key: SceneKey::new("t.long_meal").unwrap(),
                kind: SceneKind::Daily,
                place,
                start: e.st.now,
                step: Span::seconds(20),
                cast: vec![role(who), role(other)],
                ends: vec![],
                max_moments: 20,
                beats: vec![],
            };
            let scene = e.open_scene(spec).unwrap();
            assert_eq!(e.run_until_decision(Span::minutes(5)).unwrap().waiting.len(), 2);
            // No role: the food engine takes what is in his hand.
            let eat = Frame { class: ClassId::new("food.eat").unwrap(), roles: BTreeMap::new(), amount: None };
            e.submit(c_other, Intent::wait()).unwrap();
            e.submit(c, Intent { choice: Choice::Free(eat), ..Intent::wait() }).unwrap();
            assert_eq!(e.acts_ext.router.pending(), 1, "the meal waits for its end: {:?}", e.st.gaps);
            let hand = |e: &Engine<MemStore>| {
                let s = &e.scenes[&scene].scene;
                let a = &s.actors[&me];
                (s.items.get(&bread).map(|x| x.mass_kg), a.holds(bread), a.free_hands())
            };
            assert_eq!(hand(&e), (Some(kg), true, 1), "still eating");

            e.st.now = due_instant(e.acts_ext.router.next_due().unwrap());
            e.residue_due();
            assert_eq!(e.acts_ext.router.pending(), 0);
            let record = e.st.items.get(bread).map(|it| it.mass_kg);
            assert_eq!(record.is_some(), left.is_some(), "gaps {:?}", e.st.gaps);
            if let (Some(is), Some(want)) = (record, left) {
                assert!((is - want).abs() < 1e-9, "left {is}");
            }
            let holds = left.is_some();
            assert_eq!(hand(&e), (record, holds, if holds { 1 } else { 2 }), "loaf of {kg} kg");
        }
    }

    /// One state per thing: food that spoils loses the open state an act left on it ("cut"), so
    /// the act rules see it broken; food eaten whole takes its open state with it.
    #[test]
    fn spoiled_or_eaten_food_leaves_no_open_state() {
        let (mut e, who) = bare(95);
        let bread = loaf(&mut e, who);
        let id = TargetRef::Item(bread);
        let cut = StateKey::new("cut").unwrap();
        let seen = |e: &mut Engine<MemStore>| {
            let acts = std::sync::Arc::clone(&e.acts);
            let facts = e.act_facts(who, &acts.catalog);
            facts.entities.get(&TargetRef::Item(bread)).and_then(|x| x.state.as_ref()).map(|k| k.as_str().to_string())
        };
        let now = e.st.now;
        let cut_it = Effect::EntityState { entity: id.clone(), from: None, to: cut.clone() };
        assert!(e.apply_one(cut_it.clone(), now), "{:?}", e.st.gaps);
        // Food still good keeps it.
        let fresh = food::new_state("bread", &[FoodLabel::Sliced], 0.0);
        apply(&mut e, who, "food.cut", vec![MatEffect::FoodSet { thing: id.clone(), state: fresh }]);
        assert_eq!(seen(&mut e).as_deref(), Some("cut"));
        let rotten = food::new_state("bread", &[], super::super::typed::spoiled_from());
        apply(&mut e, who, "food.cut", vec![MatEffect::FoodSet { thing: id.clone(), state: rotten }]);
        assert_eq!(e.st.entity_states.get(&id), None);
        assert_eq!(seen(&mut e).as_deref(), Some("broken"));

        assert!(e.apply_one(cut_it, now), "{:?}", e.st.gaps);
        assert_eq!(e.st.entity_states.get(&id), Some(&cut));
        apply(&mut e, who, "food.eat", vec![MatEffect::Consumed { thing: id.clone(), kg: None, count: None }]);
        assert!(e.st.items.get(bread).is_none());
        assert_eq!(e.st.entity_states.get(&id), None);
        assert!(!e.acts_ext.food.contains_key(&bread));
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
    }
}
