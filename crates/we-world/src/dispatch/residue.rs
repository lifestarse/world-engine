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

/// Multiplier of a harm care row (`torn_more`, `widened`) on the wound's bleeding rate [unverified].
pub const CARE_HARM_BLEED_MULT: f64 = 1.5;

/// Wound a care row treats on `b`: the body's `aid_target` of the kind restricted to `part` when given.
fn choose_care_wound(b: &we_body::body::Body, kind: we_contracts::scales::AidKind, part: Option<we_core::scale::BodyPart>) -> Option<we_contracts::keys::WoundId> {
    use we_contracts::scales::AidKind;
    let in_part = |w: &we_body::types::Wound| part.is_none_or(|p| w.part == p);
    match kind {
        AidKind::ReleaseTourniquet => b.wounds.iter().filter(|w| in_part(w) && w.tourniquet_s.is_some()).max_by(|a, b| a.tourniquet_s.unwrap_or(0.0).total_cmp(&b.tourniquet_s.unwrap_or(0.0))).map(|w| w.id),
        AidKind::Debride => b.wounds.iter().filter(|w| in_part(w) && w.infected).max_by(|a, b| (a.sepsis, a.severity).cmp(&(b.sepsis, b.severity)).then(b.id.cmp(&a.id))).map(|w| w.id).or_else(|| {
            b.wounds
                .iter()
                .filter(|w| in_part(w) && w.treated < we_contracts::scales::Treatment::Surgical && w.bleed_ml_min > 0.0 && w.tourniquet_s.is_none())
                .max_by(|a, b| a.bleed_ml_min.total_cmp(&b.bleed_ml_min).then(b.id.cmp(&a.id)))
                .map(|w| w.id)
        }),
        AidKind::Clean => b.wounds.iter().filter(|w| in_part(w) && (w.infected || w.dirty_water)).max_by(|a, b| (a.infected, a.severity).cmp(&(b.infected, b.severity))).map(|w| w.id).or_else(|| b.wounds.iter().filter(|w| in_part(w) && w.bleed_ml_min > 0.0).max_by(|a, b| a.bleed_ml_min.total_cmp(&b.bleed_ml_min)).map(|w| w.id)),
        _ => b.wounds.iter().filter(|w| in_part(w) && (kind != AidKind::Tourniquet || w.on_limb()) && w.bleed_ml_min > 0.0 && w.tourniquet_s.is_none()).max_by(|a, b| a.bleed_ml_min.total_cmp(&b.bleed_ml_min).then(b.id.cmp(&a.id))).map(|w| w.id),
    }
}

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

    /// Route the wound-care and dosing symbolic rows of one body-care act to the patient's body: one
    /// care path through `Effect::Aid` / `Effect::Dose` / `Effect::Antidote` with the act's rolled degree,
    /// material found and used up, and harm rows worsening the wound directly. Returns the indices of
    /// the rows handled here so `apply_act_rows` does not report them as residue gaps. Rows with no
    /// body owner (and bandages with no cloth at hand) are left unhandled so their gap stays honest.
    fn apply_body_care_rows(&mut self, act: &[&Row], at: Instant) -> BTreeSet<usize> {
        let mut done = BTreeSet::new();
        let Some(first) = act.first() else { return done };
        let degree = self.st.acts.log.iter().rev().find(|l| l.n == first.seq && l.actor == first.actor).and_then(|l| l.degree).unwrap_or(we_core::scale::Degree::Success);
        let mut fx: Vec<Effect> = Vec::new();
        for (idx, row) in act.iter().enumerate() {
            let MatEffect::Symbolic { who, what, key, delta, .. } = &row.effect else { continue };
            if key == "body.dose" {
                let target = match who {
                    Some(TargetRef::Actor(a)) | Some(TargetRef::Part(a, _)) => *a,
                    _ => row.actor,
                };
                let item_id = delta.strip_prefix("add:").and_then(|s| s.strip_prefix('t')).and_then(|n| n.parse::<u64>().ok()).map(ItemId).or_else(|| {
                    act.iter().find_map(|r| match &r.effect { MatEffect::Consumed { thing, .. } => item_of(thing), _ => None })
                });
                let Some(iid) = item_id else { continue };
                let Some(spec) = self.st.items.get(iid).map(|it| it.spec.as_str().to_string()) else { continue };
                let table = self.or.body.cfg.substances.as_ref();
                let use_row = table.and_then(|t| t.get(&spec)).cloned();
                let Some(use_row) = use_row else { continue };
                match use_row {
                    we_contracts::substances::SubstanceUse::Drug { substance, dose_mg, .. } => {
                        fx.push(Effect::Dose { who: target, substance, mg: dose_mg });
                    }
                    we_contracts::substances::SubstanceUse::Antidote { substance } => {
                        let block = table.and_then(|t| t.spec_of(&substance)).and_then(|sp| sp.antidote.as_ref()).map(|a| a.block);
                        let Some(block) = block else { continue };
                        fx.push(Effect::Antidote { who: target, substance, block });
                    }
                    we_contracts::substances::SubstanceUse::Drink { .. } => continue,
                }
                let already_consumed = act.iter().any(|r| matches!(&r.effect, MatEffect::Consumed { thing, .. } if item_of(thing) == Some(iid)));
                if !already_consumed {
                    fx.push(Effect::ConsumeItem { item: iid, kg: None });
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
            let Some(pid) = target.person() else { continue };
            use we_contracts::scales::{AidKind, Treatment};
            if matches!(delta.as_str(), "dirtied" | "torn_more" | "widened") {
                let wid = self.st.people.get(pid).and_then(|p| p.body.as_ref()).and_then(|b| choose_care_wound(b, AidKind::Bandage, part));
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
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else { continue };
            let Some(wid) = choose_care_wound(b, kind, part) else { continue };
            if needs_bandage {
                let Some(bid) = we_sim::ports::bandage_item_in_reach(&self.st, row.actor, target) else { continue };
                let already_consumed = act.iter().any(|r| matches!(&r.effect, MatEffect::Consumed { thing, .. } if item_of(thing) == Some(bid)));
                if !already_consumed {
                    fx.push(Effect::ConsumeItem { item: bid, kg: None });
                }
            }
            fx.push(Effect::Aid { who: target, wound: wid, kind, degree: row_deg });
            done.insert(idx);
        }
        if !fx.is_empty() {
            self.apply_all("body_care", &fx, None, at);
        }
        done
    }

    /// The rows of one act but its moods.
    fn apply_act_rows(&mut self, act: &[&Row], at: Instant) {
        let skipped = self.apply_body_care_rows(act, at);
        for (_idx, &row) in act.iter().enumerate().filter(|(i, r)| !skipped.contains(i) && mood_of(&r.effect).is_none()) {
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
mod tests;
