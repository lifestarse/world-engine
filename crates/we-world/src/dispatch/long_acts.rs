//! Steps, breaks off and settles long acts, applies act contracts to the world, tells the witnesses and runs the day
//! upkeep of acts.

use super::*;
use we_acts::NoticeRec;
use we_acts_material::land;
use we_contracts::effect::{Effect, FactRef, KnowSource};
use we_contracts::keys::VerbKey;
use we_contracts::lump::Sink;
use we_contracts::scales::MemorySource;
use we_mind::mind::mood::{remember, MemoryEvent};

impl<S: EventStore> Engine<S> {
    /// Applies the contract effects of an act done at once to the world state, then settles what
    /// the act made (`settle_made`).
    /// `residue_makes`: the act was staged on a material family, whose residue makes the things
    /// with their mass; its `ItemMade` effects are not applied a second time.
    /// `at` is the end of the act or of the reported tick (`act_end`), as
    /// `we_sim::apply_effects` expects of a batch with a Time effect.
    ///
    /// `Effect::Trace` is left out for every caller: the acts store that lowered the contract has
    /// already committed the same traces (`ActsStore`: an act done at once, a finished and an
    /// interrupted process), with their family and the life of their environment. Applying them
    /// here would lay each trace a second time under the core family. Traces that no act of the
    /// store left (scene links) go to `we_sim::apply_effects` directly, not through here.
    pub(crate) fn apply_act_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        at: Instant,
        code: &'static str,
    ) {
        self.apply_contract_batch(&contract_batch(contract, residue_makes), at, code);
        self.settle_made(contract, residue_makes, None);
    }

    /// As `apply_act_contract`, for a long act that finished or was broken off: its effects were
    /// planned when it started, and others may have changed or used up its things since. They are
    /// first resolved against the world as it is now (`we_sim::effects::settle_late`), so one
    /// vanished thing does not lose the time, the skill use and the products of the act. Each
    /// effect with nothing left to act on, or on a thing that is not where the act could take it, is
    /// the gap `world.acts.late`. The made records of the act are the caller's to settle (`settle_made`).
    pub(super) fn apply_late_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        at: Instant,
        code: &'static str,
    ) {
        let batch = contract_batch(contract, residue_makes);
        let (kept, left_out) = we_sim::effects::settle_late(&self.st, &batch);
        for e in left_out {
            self.gap("world.acts.late", format!("{e:?}"));
        }
        self.apply_contract_batch(&kept, at, code);
    }

    pub(super) fn apply_contract_batch(
        &mut self,
        batch: &[we_contracts::effect::Effect],
        at: Instant,
        code: &'static str,
    ) {
        if batch.is_empty() {
            return;
        }
        match we_sim::apply_effects(&mut self.st, &self.or, batch, None, at) {
            Ok(ev) => self.log_sim(ev),
            Err(e) => self.gap(code, e.to_string()),
        }
    }

    /// Takes the made records of an act out of the acts store, so it stays bounded. Each must have
    /// become an item (`Effect::ItemMade` of the contract); one that did not is the gap
    /// `world.acts.made_lost`. `residue_makes`: nothing is asked of the contract. It has an
    /// `ItemMade` only for what is made of things of a known mass, not for the sheaves of a reaped
    /// field, and the residue that makes the things reports those it cannot make (`world.acts.residue`,
    /// `world.acts.late`). `act`: the number of the act; the store commits all long acts that end in one
    /// moment before the first of them is settled, and the records of the others wait for their own
    /// report. None = the store has only the records of this act.
    pub(super) fn settle_made(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        act: Option<u64>,
    ) {
        let (made, others): (Vec<_>, Vec<_>) = self
            .st
            .acts
            .drain_made()
            .into_iter()
            .partition(|rec| act.is_none_or(|n| rec.key.n == n));
        self.st.acts.made = others;
        if residue_makes {
            return;
        }
        let mut items: Vec<(ActorId, &str, PlaceId)> = contract
            .iter()
            .filter_map(|e| match e {
                we_contracts::effect::Effect::ItemMade { spec, by, at } => {
                    Some((*by, spec.spec.as_str(), *at))
                }
                _ => None,
            })
            .collect();
        for rec in made {
            let hit = items.iter().position(|(by, kind, at)| {
                *by == rec.by && *kind == rec.kind.as_str() && rec.at.is_none_or(|p| p == *at)
            });
            match hit {
                Some(i) => {
                    items.remove(i);
                }
                None => self.gap(
                    "world.acts.made_lost",
                    format!(
                        "{:?} made {} at {:?}: no item (no mass known)",
                        rec.by,
                        rec.kind.as_str(),
                        rec.at
                    ),
                ),
            }
        }
    }

    /// The going long acts (processes) of an actor, by id.
    pub(crate) fn going_acts(&self, actor: ActorId) -> Vec<ProcessId> {
        self.st
            .acts
            .procs_of(None, Some(actor), true)
            .iter()
            .map(|p| p.id)
            .collect()
    }

    /// One scene moment of the long acts of its cast (s11 3.10, 8.6; w3 3.12 step 4): every
    /// going process of an actor present in the scene advances by the step at his tempo and is
    /// re-checked against his facts now; each report is applied to the world (a finished act
    /// commits its deferred effects, an interrupted one its half-done states), then finished
    /// and stopped processes are swept. Processes of other scenes are not touched.
    pub(crate) fn advance_acts(
        &mut self,
        run: &crate::scene::SceneRun,
        at: Instant,
    ) -> Vec<ProcessReport> {
        let actors: BTreeSet<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| !self.going_acts(*a).is_empty())
            .collect();
        if actors.is_empty() {
            return Vec::new();
        }
        // The registry of the engine (built once, ACTS-10): the family re-checks of the
        // processes read the same adapters as the free act that started them.
        let acts = Arc::clone(&self.acts);
        let (reg, cat) = (&acts.registry, &acts.catalog);
        let fams = match reg.families() {
            Ok(f) => f,
            Err(e) => {
                self.gap("world.acts.families", e);
                return Vec::new();
            }
        };
        let mut rows = BTreeMap::new();
        for a in &actors {
            // One actor runs one long act at a time in a scene; the roles of all of them are
            // merged so that the re-check of each sees the entities it names. Each is at the place
            // of the scene to its end: none leads elsewhere (DECISIONS.md 54).
            let mut merged = BTreeMap::new();
            for p in self.st.acts.procs_of(None, Some(*a), true) {
                merged.extend(p.plan.frame.roles.clone());
            }
            let facts = self.process_facts(cat, *a, &merged, Some(run));
            rows.insert(*a, (facts, observers_of(run, *a)));
        }
        let world = ProcWorld { rows };
        let mut reports = self.st.acts.advance_processes_of(
            cat,
            &we_acts::JudgeRules::default(),
            Some(&fams),
            &world,
            &actors,
            at,
            run.spec.step_seconds(),
        );
        for rep in &mut reports {
            let facts = world.rows.get(&rep.actor).and_then(|r| r.0.as_ref());
            self.settle_long_act(rep, facts, at, "world.acts.process");
            // What decides how it came out lands after this moment and is told then (`tell_end`), not the roll it began
            // with.
            let cls = self.st.acts.processes.get(&rep.id);
            let cls = cls.map(|p| p.plan.frame.cls.clone());
            if rep.state == ProcState::Done
                && cls.is_some_and(|cls| self.end_waits(rep.actor, &cls))
            {
                rep.feel = Feel::Going;
            }
        }
        self.st.acts.sweep_processes();
        // What the family re-checks leave in the cached adapters a save would lose (ACTS-10).
        self.settle_adapters(&acts, "long acts");
        reports
    }

    /// Breaks off every going long act of an actor (he left the scene, can no longer act, chose
    /// something else, or the scene closed): deferred state changes become half-done if any
    /// work was done (s11 3.10), applied to the world; the processes are swept. Returns how
    /// many were stopped.
    pub(crate) fn interrupt_acts_of(
        &mut self,
        actor: ActorId,
        scene: Option<&crate::scene::SceneRun>,
        at: Instant,
    ) -> usize {
        let ids = self.going_acts(actor);
        if ids.is_empty() {
            return 0;
        }
        let acts = Arc::clone(&self.acts);
        let mut n = 0;
        for id in ids {
            let roles = self
                .st
                .acts
                .processes
                .get(&id)
                .map(|p| p.plan.frame.roles.clone())
                .unwrap_or_default();
            let facts = self.process_facts(&acts.catalog, actor, &roles, scene);
            if let Some(rep) = self.st.acts.interrupt(id, at, facts.as_ref()) {
                self.settle_long_act(&rep, facts.as_ref(), at, "world.acts.interrupt");
                n += 1;
            }
        }
        if n > 0 {
            self.st.acts.sweep_processes();
        }
        n
    }

    /// Applies the report of a long act to the world: its contract (`apply_late_contract`, then
    /// `settle_made`; a refused batch is the gap `code`), then the typed effects the contract has no variant for
    /// (`route_late`), then its end as an event. An act that stopped unfinished leaves its attended
    /// work with it, whoever stopped it: the residue held for its end (products, work on matter, needs,
    /// moods) is dropped, and so is the held outcome of a social act: a song broken off pleases nobody. Not so the residue of an act that is done, whatever he does next, and that
    /// of land work, whose step was done on the plot when it started (DECISIONS 47). Called before
    /// the processes are swept.
    /// `facts`: those of the re-check; None = an actor who is not a person.
    pub(super) fn settle_long_act(
        &mut self,
        rep: &ProcessReport,
        facts: Option<&we_acts::Facts>,
        at: Instant,
        code: &'static str,
    ) {
        let staged = self.staged_end(rep);
        let (n, land) = self
            .st
            .acts
            .processes
            .get(&rep.id)
            .map_or((None, false), |p| {
                (
                    Some(p.n),
                    p.family.as_str() == we_acts_material::common::LAND,
                )
            });
        let kept = rep.state == ProcState::Done || (rep.state == ProcState::Stopped && land);
        if let Some(n) = n.filter(|_| staged && kept) {
            self.keep_residue(rep.actor, n);
        }
        if rep.state == ProcState::Stopped {
            self.acts_ext.router.cancel(rep.actor);
        }
        // The contract lands at the end of the reported tick (`act_end`), as that of an act at once.
        let end = act_end(&rep.contract, rep.actor, at);
        self.apply_late_contract(&rep.contract, staged, end, code);
        self.settle_made(&rep.contract, staged, n);
        self.route_late(rep, staged, facts, at);
        let since = self
            .st
            .acts
            .processes
            .get(&rep.id)
            .map_or(at, |p| p.started_at);
        self.note_deed(&rep.noticed, since, at);
        if rep.state != ProcState::Going {
            let held = self.acts_ext.held_social.remove(&rep.id);
            if let Some(h) = held.filter(|_| rep.state == ProcState::Done) {
                let why = match self.settle_outcome(&h, at) {
                    SocialEnd { ok: true, .. } => None,
                    SocialEnd { refusal: None, .. } => {
                        Some("came to nothing at its end".to_string())
                    }
                    SocialEnd {
                        refusal: Some(r), ..
                    } => Some(format!("refused at its end: {}", r.key())),
                };
                if let Some(why) = why {
                    self.gap("world.acts.social", format!("{}: {why}", h.cls.as_str()));
                }
            }
            let frame = self
                .st
                .acts
                .processes
                .get(&rep.id)
                .map(|p| p.plan.frame.clone());
            if let (ProcState::Done, Some(p), Some(af)) = (rep.state, rep.actor.person(), frame) {
                self.keep_promises(p, &af);
            }
        }
        self.emit_long_act(rep);
    }

    /// Whoever noticed an act remembers it and knows who did it: one memory and one fact for the whole act, though a
    /// long one is noticed at every moment. `since`: when the act began, `at`: now.
    pub(crate) fn note_deed(&mut self, noticed: &[NoticeRec], since: Instant, at: Instant) {
        for n in noticed {
            let (Some(who), Some(by)) = (n.observer.person(), n.actor.person()) else {
                continue;
            };
            let Ok(kind) = VerbKey::new(n.class.as_str()) else {
                self.gap(
                    "world.acts.notice",
                    format!("{}: no name for a memory", n.class.as_str()),
                );
                continue;
            };
            let Some(events) = self
                .st
                .people
                .get_mut(who)
                .filter(|p| p.core.alive)
                .map(|p| &mut p.mind.events)
            else {
                continue;
            };
            let from = since.minute().0;
            if events
                .iter()
                .any(|e| e.kind == kind && e.who == Some(by) && e.m >= from)
            {
                continue;
            }
            let m = at.minute().0;
            let seen = MemoryEvent {
                m,
                kind,
                who: Some(by),
                weight: 1,
                dp: 0,
            };
            remember(events, seen, m, &self.or.mind.mood);
            let deed = format!(
                "saw.{}.{}",
                n.class.as_str(),
                TargetRef::Actor(n.actor).fact_word()
            );
            let Some(fact) = fact_key(&deed) else {
                self.gap("world.acts.notice", format!("{deed}: no fact key"));
                continue;
            };
            let learnt = Effect::Learn {
                who,
                fact: FactRef {
                    fact,
                    value: SimpleValue::flag(true),
                    topic: None,
                },
                source: KnowSource {
                    kind: MemorySource::Seen,
                    from: None,
                },
            };
            match we_sim::apply_effects(&mut self.st, &self.or, &[learnt], None, at) {
                Ok(ev) => self.log_sim(ev),
                Err(e) => self.gap("world.acts.notice", e.to_string()),
            }
        }
    }

    /// Tells the land store what the hazards did to open ground since the last call: the sheaves lying there and their
    /// lots at once, the plot as soon as its day is ticked (`LandStore::strike`). A world that never used the land has
    /// nothing to lose. Sheaves carried away before the strike keep their lot: it follows them, not the field.
    pub(crate) fn ground_struck(&mut self) {
        let strikes = std::mem::take(&mut self.st.ground_struck);
        if strikes.is_empty() {
            return;
        }
        let id = match FamilyId::new(we_acts_material::common::LAND) {
            Ok(id) => id,
            Err(e) => {
                self.gap("world.acts.families", e.to_string());
                return;
            }
        };
        if !self.st.acts.family_state.contains_key(&id) {
            return;
        }
        let acts = Arc::clone(&self.acts);
        let Some(fam) = acts.registry.material_of(&id) else {
            self.gap("world.acts.families", "the land family is not registered");
            return;
        };
        acts.load_states(&self.st.acts);
        for s in strikes {
            let share = land::sheaves_lost(&s.harm);
            let lying: Vec<ItemId> = self
                .st
                .items
                .at_place(s.place)
                .into_iter()
                .filter(|it| it.spec.as_str() == typed::SHEAVES)
                .map(|it| it.id)
                .collect();
            for item in lying.into_iter().filter(|_| share > 0.0) {
                let lots: Vec<(u64, land::Lot)> = fam.with_land(|x| {
                    x.lots
                        .iter()
                        .filter(|(_, l)| l.grain_kg > 0.0)
                        .map(|(k, l)| (*k, l.clone()))
                        .collect()
                });
                // Found by the weight, so before the sheaves lose any.
                let lot = self
                    .st
                    .items
                    .get(item)
                    .and_then(|it| typed::lot_of(it, &lots, s.place));
                if let Some(lot) = lot {
                    fam.with_land(|x| x.lose_from_lot(lot, share));
                }
                // What the hazard took lies in the ground there.
                let kg = self.st.items.get(item).map(|it| it.mass_kg * share);
                self.st
                    .use_up(item, kg.filter(|_| share < 1.0), Sink::Ground);
            }
            let day = s.at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
            fam.with_land(|x| {
                x.strike(land::LaStrike {
                    day,
                    place: TargetRef::Place(s.place),
                    harm: s.harm,
                })
            });
        }
        self.st.acts.keep_family(fam);
        self.settle_adapters(&acts, "ground struck by a hazard");
    }

    /// Unties the residue held for the end of act `n` from its actor: it lands at its time, also when
    /// he leaves or starts something else before. It is the first entry of the act (`settle_act` holds
    /// the whole residue back as one); the attended tails the family itself planned come after it and
    /// stay tied to him.
    pub(super) fn keep_residue(&mut self, actor: ActorId, n: u64) {
        for d in &mut self.acts_ext.router.queue {
            if d.actor == actor && d.seq == n && d.k == 0 {
                d.attend = false;
            }
        }
    }

    /// The typed-only effects of a long act (`Engine::route_typed`). They were deferred when it
    /// started, so its `AttemptReport` had none, and the report of its end carries them.
    /// `staged`: the act was staged on a material family.
    ///
    /// Sleep is the exception: `Effect::Need` puts the person to sleep from now on for the length
    /// of the act, and here that time is already over. Applying it would make him sleep it a
    /// second time, so it is the gap `world.acts.effect` instead.
    pub(super) fn route_late(
        &mut self,
        rep: &ProcessReport,
        staged: bool,
        facts: Option<&we_acts::Facts>,
        at: Instant,
    ) {
        let Some(p) = self.st.acts.processes.get(&rep.id) else {
            self.gap(
                "world.acts.effect",
                format!("{:?}: reported, not in the acts store", rep.id),
            );
            return;
        };
        let verb = p.plan.frame.cls.as_str().to_string();
        let typed_food = staged && p.family.as_str() == we_acts_material::common::FOOD;
        let (slept, rest): (Vec<we_acts::ActEffect>, Vec<we_acts::ActEffect>) =
            rep.effects.iter().cloned().partition(|e| {
                matches!(
                    e,
                    we_acts::ActEffect::Need {
                        need: we_acts::BodyNeed::Sleep,
                        ..
                    }
                )
            });
        if !slept.is_empty() {
            self.gap(
                "world.acts.effect",
                format!("{verb}:need:sleep: the time of the long act is over"),
            );
        }
        // The acts store lowers the effects of an actor without facts against the same ones.
        let human = we_acts::human_facts();
        self.route_typed(&verb, &rest, typed_food, facts.unwrap_or(&human), at);
    }

    /// Whether a long-act report is of an act staged on a material family (its residue makes
    /// the things); an ended one is forgotten, so the set stays bounded.
    pub(super) fn staged_end(&mut self, rep: &ProcessReport) -> bool {
        if rep.state == ProcState::Going {
            self.acts_ext.staged_procs.contains(&rep.id)
        } else {
            self.acts_ext.staged_procs.remove(&rep.id)
        }
    }

    /// The end of a long act as a world event (a step of a going one is not logged).
    pub(super) fn emit_long_act(&mut self, rep: &ProcessReport) {
        let end = match rep.state {
            ProcState::Going => return,
            ProcState::Done => "done",
            ProcState::Stopped => "stopped",
        };
        self.emit(WorldEvent::LongAct {
            actor: rep.actor,
            process: rep.id,
            end: end.to_string(),
            refused: rep
                .refused
                .as_ref()
                .map(|r| crate::scene::kind_code(&r.reason)),
        });
    }

    /// After a call into the act families: what an adapter keeps that the world state does not
    /// hold is the gap `world.dispatch.held_state`, a family state that did not encode or decode
    /// is the gap `world.acts.family_state`; then the adapters' states are emptied, so the
    /// cache holds nothing between calls (spec-acts ACTS-10). The faults are taken last, because
    /// `held_state` encodes the states once more: a fault it sets belongs to this call, not to the next.
    pub(crate) fn settle_adapters(&mut self, acts: &ActsSetup, what: &str) {
        let held = acts.held_state(&self.st.acts);
        for fault in acts.state_faults() {
            self.gap("world.acts.family_state", format!("{what}: {fault}"));
        }
        if !held.is_empty() {
            self.gap(
                "world.dispatch.held_state",
                format!("{what}: {}", held.join("; ")),
            );
        }
        acts.release_states();
    }

    /// Forgets the butchering begun on things that are gone.
    fn forget_cuts(&mut self, acts: &ActsSetup) {
        let id = match FamilyId::new(we_acts_material::common::LAND) {
            Ok(id) => id,
            Err(e) => {
                self.gap("world.acts.families", e.to_string());
                return;
            }
        };
        if !self.st.acts.family_state.contains_key(&id) {
            return;
        }
        let Some(fam) = acts.registry.material_of(&id) else {
            self.gap("world.acts.families", "the land family is not registered");
            return;
        };
        acts.load_states(&self.st.acts);
        let items = &self.st.items;
        fam.with_land(|x| {
            x.cut_kg.retain(|thing, _| match thing {
                TargetRef::Item(i) => items.get(*i).is_some(),
                _ => true,
            });
        });
        self.st.acts.keep_family(fam);
        self.settle_adapters(acts, "work on things that are gone");
    }

    /// The day boundary of the acts store (s11 3.11, 8.9): the day upkeep of the act families
    /// runs for the day that starts (the land store grows its plots and springs its traps,
    /// `ActFamily::daily`, with the day weather of the world), traces past their life are
    /// dropped, the log of the day that ended is closed (only the rows of long acts still going
    /// stay) and its time use is logged as one world event when anything was done. The fires that
    /// acts lit burn down to the new day. `Engine::long_skip` calls it too, once, for the last midnight
    /// the skip passed; the families then catch up the days before it. `closes` is the day the acts logged
    /// since the last call were done on: the day before `day` at a midnight, the day a long skip began on,
    /// for nobody acts during a skip. The water in things that are gone and the butchering begun on them
    /// go too: the sync of a person's gear with the item registry removes items without an act. Offers nobody can
    /// answer any more are gone. No matter is aged here: a thing is brought to now before somebody deals with it.
    pub(crate) fn acts_day(&mut self, at: Instant, day: i64, closes: i64) {
        // A strike of a path that did not go through the clock.
        self.ground_struck();
        self.burn_fires(at);
        let items = &self.st.items;
        self.acts_ext
            .elements
            .retain_items(|id| items.get(id).is_some());
        self.prune_offers(at);
        let acts = Arc::clone(&self.acts);
        self.forget_cuts(&acts);
        match acts.registry.families() {
            Ok(fams) => {
                // The store is taken out for the upkeep so that the weather adapter can read
                // the rest of the engine.
                let mut store = std::mem::take(&mut self.st.acts);
                let world = DayWorld {
                    eng: self,
                    sites: Default::default(),
                    hours: Default::default(),
                    misses: Default::default(),
                };
                store.daily(
                    &fams,
                    &we_acts::DailyCtx {
                        day,
                        now: at,
                        world: &world,
                    },
                );
                let misses = world.misses.into_inner();
                self.st.acts = store;
                if !misses.is_empty() {
                    let list: Vec<String> = misses.into_iter().collect();
                    self.gap(
                        "world.acts.daily",
                        format!("day {day}: weather unknown at {}", list.join(", ")),
                    );
                }
                self.settle_adapters(&acts, "day upkeep");
            }
            Err(e) => self.gap("world.acts.families", e),
        }
        self.st.acts.decay_traces(at);
        let d = self.st.acts.close_day(&acts.catalog, closes);
        if !d.rows.is_empty() {
            self.emit(WorldEvent::ActsDay {
                day: d.day,
                acts: d.time_use.acts,
                seconds: d.time_use.total_s,
                by_major: d.time_use.by_major,
            });
        }
    }
}

/// The effects of an act contract that `we_sim::apply_effects` is to apply (see
/// `Engine::apply_act_contract` for what is left out).
pub(super) fn contract_batch(
    contract: &[we_contracts::effect::Effect],
    residue_makes: bool,
) -> Vec<we_contracts::effect::Effect> {
    contract
        .iter()
        .filter(|e| match e {
            we_contracts::effect::Effect::Trace { .. } => false,
            we_contracts::effect::Effect::ItemMade { .. } => !residue_makes,
            _ => true,
        })
        .cloned()
        .collect()
}
