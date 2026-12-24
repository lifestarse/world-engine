//! Where the results of a staged family act go (spec-acts ACTS-1; requests/we-acts-material.md
//! 1 and 11, requests/we-acts.md 2).
//!
//! A staged material act leaves, beside the pipeline effects, a `Residue`: the family effects
//! `we_acts::ActEffect` cannot carry (nutrition, intoxication, consumed and made things with
//! their mass and food state, numeric patches, social qualifications, deferred processes). The
//! world routes it through `we_acts_material::route::ResidueRouter` into a sink and applies
//! every row to the store that owns it: contract effects through `we_sim::apply_effects`,
//! item masses and removals on the item registry, food states in `ActsExt.food`. A row whose
//! owner has no store in the world yet (food poisoning, creature records, element ports,
//! symbolic body-care deltas) is not dropped silently: it is recorded as the gap
//! `world.acts.residue`.
//!
//! The typed-only effects of the pipeline itself (`AttemptReport.effects` variants the
//! contract `Effect` has no lowering for) are routed here too, by `Engine::route_typed`, which
//! matches on the variants: needs to the body, learning to the knowledge store, a promise to the obligation store.
use crate::engine::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_acts::outcome::KnowRef;
use we_acts::prim::BodyNeed;
use we_acts::ActEffect;
use we_acts_material::common::{MadeThing, MatEffect, NeedKind};
use we_acts_material::food::{self, FoodState, SpoilLevel};
use we_acts_material::family::Residue;
use we_acts_material::route::{Owner, ResidueRouter, ResidueSink};
use we_contracts::actions::TargetRef;
use we_contracts::effect::{Effect, FactRef, KnowSource, ThingSpec};
use we_contracts::keys::{FactId, SpecKey};
use we_contracts::scales::{ItemKind, ItemSize, ItemState, MemorySource, NeedKey};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, ItemId, PersonId, ProcessId};
use we_core::record::EventStore;
use we_core::time::Instant;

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
    /// The going long acts staged on a material family: their residue makes the things, so
    /// the contract of their end must not make them again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub staged_procs: BTreeSet<ProcessId>,
}

fn router_idle(r: &ResidueRouter) -> bool {
    r.queue.is_empty()
}

impl ActsExt {
    pub fn is_empty(&self) -> bool {
        self.food.is_empty() && self.router.queue.is_empty() && self.staged_procs.is_empty()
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
    pub actor: ActorId,
    pub effect: MatEffect,
}

/// The sink of the residue router: rows in routing order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct WorldSink {
    pub rows: Vec<Row>,
}

impl ResidueSink for WorldSink {
    fn apply(&mut self, owner: Owner, _seq: u64, actor: ActorId, effect: &MatEffect) {
        self.rows.push(Row { owner, actor, effect: effect.clone() });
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
    fn apply_one(&mut self, e: Effect, at: Instant) -> bool {
        match we_sim::apply_effects(&mut self.st, &self.or, std::slice::from_ref(&e), None, at) {
            Ok(ev) => {
                self.log_sim(ev);
                true
            }
            Err(err) => {
                self.gap("world.acts.residue.apply", format!("{}:{err}", e.kind()));
                false
            }
        }
    }

    /// Keeps the item state in step with a food state: spoiled or rotten food is `Broken`.
    fn set_food_state(&mut self, id: ItemId, state: FoodState) {
        let Some(it) = self.st.items.get_mut(id) else { return };
        if food::food_level(&state) >= SpoilLevel::Spoiled {
            it.state = ItemState::Broken;
            self.st.entity_states.remove(&TargetRef::Item(id));
        }
        self.acts_ext.food.insert(id, state);
    }

    fn remove_item(&mut self, id: ItemId) {
        self.st.remove_item(id);
        self.acts_ext.food.remove(&id);
    }

    /// A thing a family act made: `count` items of `kg` each at the place the family names,
    /// else where the maker stands, with the food state the family gave it.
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
        let by = m.owner.unwrap_or(actor);
        for _ in 0..m.count.max(1) {
            let before: std::collections::BTreeSet<ItemId> = self.st.items.iter().map(|i| i.id).collect();
            let ts = ThingSpec { spec: spec.clone(), kind, mass_kg, from: Vec::new(), state: ItemState::Whole };
            if !self.apply_one(Effect::ItemMade { spec: ts, by, at: place }, at) {
                return;
            }
            let new: Vec<ItemId> = self.st.items.iter().map(|i| i.id).filter(|i| !before.contains(i)).collect();
            if let (Some(state), [id]) = (m.food.as_ref(), new.as_slice()) {
                self.set_food_state(*id, state.clone());
            }
            if let (None, [id]) = (known, new.as_slice()) {
                // No reference size for the spec: sized by the mass class of a hand thing.
                if let Some(it) = self.st.items.get_mut(*id) {
                    it.size = ItemSize::Small;
                }
            }
        }
    }

    /// Applies routed residue rows in order, each to the store that owns it.
    pub(crate) fn apply_residue(&mut self, rows: Vec<Row>, at: Instant) {
        for row in rows {
            let unrouted = |e: &MatEffect| format!("{:?}:{}", row.owner, mat_kind(e)).to_lowercase();
            match &row.effect {
                // Charged by the pipeline.
                MatEffect::Time { .. } => {}
                MatEffect::Need { who, need, delta } => match (person_of(who), need) {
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
                MatEffect::Mood { who, axis, delta } => match person_of(who) {
                    Some(p) => {
                        self.apply_one(Effect::Mood { who: p, axis: *axis, delta: *delta }, at);
                    }
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                // A world item is one thing: a use without a mass (whole, or by count) takes it.
                MatEffect::Consumed { thing, kg, .. } => match item_of(thing) {
                    Some(id) => {
                        let left = match (kg, self.st.items.get(id)) {
                            (Some(k), Some(it)) => it.mass_kg - k.max(0.0),
                            _ => 0.0,
                        };
                        if left > MASS_EPS_KG {
                            if let Some(it) = self.st.items.get_mut(id) {
                                it.mass_kg = left;
                            }
                        } else {
                            self.remove_item(id);
                        }
                    }
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Made(m) => self.make_thing(row.actor, m, at),
                MatEffect::FoodSet { thing, state } => match item_of(thing) {
                    Some(id) => self.set_food_state(id, state.clone()),
                    None => self.gap("world.acts.residue", unrouted(&row.effect)),
                },
                MatEffect::Num { entity, key, value } => match (item_of(entity), key.as_str()) {
                    (Some(id), "mass_kg") => {
                        if value.is_finite() && *value > MASS_EPS_KG {
                            if let Some(it) = self.st.items.get_mut(id) {
                                it.mass_kg = *value;
                            }
                        } else {
                            self.remove_item(id);
                        }
                    }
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
                                self.set_food_state(id, s);
                            }
                            None => self.gap("world.acts.residue", format!("{}:{k}", unrouted(&row.effect))),
                        }
                    }
                    (_, k) => self.gap("world.acts.residue", format!("{}:{k}", unrouted(&row.effect))),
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
                // Owners the world has no store for yet (see the module doc).
                MatEffect::Intox { .. }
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
    /// residue until its work time has passed (attended: leaving the work drops it).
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
            let now_s = clock_s(at);
            let mut sink = WorldSink::default();
            for r in fam.drain_residue() {
                if report.process.is_some() {
                    let held = Residue {
                        seq: r.seq,
                        actor: r.actor,
                        class: r.class.clone(),
                        effects: vec![MatEffect::Process { left_s: report.ledger.seconds, attend: true, then: r.effects }],
                    };
                    self.acts_ext.router.route(&held, now_s, None, &mut sink);
                } else {
                    self.acts_ext.router.route(&r, now_s, None, &mut sink);
                }
            }
            self.apply_residue(sink.rows, at);
        }
        self.route_typed(cls.as_str(), &report.effects, typed_food, facts, at);
    }

    /// Releases the deferred family effects that are due (`ResidueRouter::due`) and applies them.
    pub(crate) fn residue_due(&mut self) {
        let now = self.st.now;
        if self.acts_ext.router.next_due().is_none_or(|d| d > clock_s(now)) {
            return;
        }
        let mut sink = WorldSink::default();
        self.acts_ext.router.due(clock_s(now), None, &mut sink);
        self.apply_residue(sink.rows, now);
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
                        KnowRef::Entity(e) => fact_key(&format!("acts.known.{}", we_acts_material::common::ent_key(e))),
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
    use we_acts_material::common::NoDice;
    use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame, FoodLabel, FoodThing, Where};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::items::ItemAt;
    use we_contracts::keys::StateKey;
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

    /// Applies one family effect as its routed row.
    fn apply(e: &mut Engine<MemStore>, owner: Owner, who: PersonId, effect: MatEffect) {
        let now = e.st.now;
        e.apply_residue(vec![Row { owner, actor: ActorId::Person(who), effect }], now);
    }

    fn gaps(e: &Engine<MemStore>) -> Vec<String> {
        e.st.gaps.seen().filter(|(c, _)| c.as_str().starts_with("world.acts.residue")).map(|(_, s)| s.unwrap_or("").to_string()).collect()
    }

    /// s12 3.1.5: vomiting is mood -10, eating burnt food mood -5. The rows are the food engine's
    /// own; each lowers the pleasure of the person by its delta and is remembered.
    #[test]
    fn the_moods_of_the_food_engine_reach_the_mind() {
        let (mut e, who) = bare(94);
        let me = ActorId::Person(who);
        let bread = TargetRef::Item(loaf(&mut e, who));
        let mut facts = FoodFacts::new(FoodActor::human(me));
        facts.things.push(FoodThing::food(bread.clone(), food::new_state("bread", &[FoodLabel::Burnt], 0.0), Where::Hand, 0.8));
        for (frame, want) in [(FoodFrame::new("vomit"), -10_i16), (FoodFrame::new("eat").with(Role::Patient, bread), -5)] {
            let v = food::judge(&frame, &facts).unwrap();
            let mut moods: Vec<MatEffect> =
                food::outcome(&v, None, &facts, &NoDice).effects.into_iter().filter(|x| matches!(x, MatEffect::Mood { .. })).collect();
            assert_eq!(moods.len(), 1, "{}", frame.class);
            let temper = we_mind::mind::mood::temper(e.st.seed, who);
            let mind = |e: &Engine<MemStore>| {
                let m = &e.st.people.get(who).unwrap().mind;
                (m.mood_at(temper, e.st.now.minute().0, &e.or.mind.mood), m.events.len())
            };
            let ((p0, a0), n0) = mind(&e);
            apply(&mut e, Owner::Body, who, moods.remove(0));
            assert!(gaps(&e).is_empty(), "{}: {:?}", frame.class, e.st.gaps);
            assert_eq!(mind(&e), ((p0 + want, a0), n0 + 1), "{}", frame.class);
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
            facts.act.entities.get(&TargetRef::Item(bread)).and_then(|x| x.state.as_ref()).map(|k| k.as_str().to_string())
        };
        let now = e.st.now;
        let cut_it = Effect::EntityState { entity: id.clone(), from: None, to: cut.clone() };
        assert!(e.apply_one(cut_it.clone(), now), "{:?}", e.st.gaps);
        // Food still good keeps it.
        let fresh = food::new_state("bread", &[FoodLabel::Sliced], 0.0);
        apply(&mut e, Owner::Things, who, MatEffect::FoodSet { thing: id.clone(), state: fresh });
        assert_eq!(seen(&mut e).as_deref(), Some("cut"));
        let rotten = food::new_state("bread", &[], super::super::typed::spoiled_from());
        apply(&mut e, Owner::Things, who, MatEffect::FoodSet { thing: id.clone(), state: rotten });
        assert_eq!(e.st.entity_states.get(&id), None);
        assert_eq!(seen(&mut e).as_deref(), Some("broken"));

        assert!(e.apply_one(cut_it, now), "{:?}", e.st.gaps);
        assert_eq!(e.st.entity_states.get(&id), Some(&cut));
        apply(&mut e, Owner::Things, who, MatEffect::Consumed { thing: id.clone(), kg: None, count: None });
        assert!(e.st.items.get(bread).is_none());
        assert_eq!(e.st.entity_states.get(&id), None);
        assert!(!e.acts_ext.food.contains_key(&bread));
        assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
    }
}
