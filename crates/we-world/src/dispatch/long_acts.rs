//! Steps, breaks off and settles long acts, applies act contracts to the world and runs the day upkeep of acts.

use super::*;

impl<S: EventStore> Engine<S> {

    /// Applies the contract effects of an act done at once to the world state, then settles what
    /// the act made (`settle_made`).
    /// `residue_makes`: the act was staged on a material family, whose residue makes the things
    /// with their mass and food state; its `ItemMade` effects are not applied a second time.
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

    pub(super) fn apply_contract_batch(&mut self, batch: &[we_contracts::effect::Effect], at: Instant, code: &'static str) {
        if batch.is_empty() {
            return;
        }
        match we_sim::apply_effects(&mut self.st, &self.or, batch, None, at) {
            Ok(ev) => {
                self.log_sim(ev);
                self.keep_cooked(batch);
            }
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
    pub(super) fn settle_made(&mut self, contract: &[we_contracts::effect::Effect], residue_makes: bool, act: Option<u64>) {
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
        let reports = self.st.acts.advance_processes_of(
            cat,
            &we_acts::JudgeRules::default(),
            Some(&fams),
            &world,
            &actors,
            at,
            run.spec.step_seconds(),
        );
        for rep in &reports {
            let facts = world.rows.get(&rep.actor).and_then(|r| r.0.as_ref());
            self.settle_long_act(rep, facts, at, "world.acts.process");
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
    /// `settle_made`; a refused batch is the gap `code`; without the state `cooked` of an act that does not cook,
    /// `typed::food_contract`), then the typed effects the contract has no variant for
    /// (`route_late`), then its end as an event. An act that stopped unfinished leaves its attended
    /// work with it, whoever stopped it: the residue held for its end (products, food states, needs,
    /// moods) is dropped. Not so the residue of an act that is done, whatever he does next, and that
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
            .map_or((None, false), |p| (Some(p.n), p.family.as_str() == we_acts_material::common::LAND));
        let kept = rep.state == ProcState::Done || (rep.state == ProcState::Stopped && land);
        if let Some(n) = n.filter(|_| staged && kept) {
            self.keep_residue(rep.actor, n);
        }
        if rep.state == ProcState::Stopped {
            self.acts_ext.router.cancel(rep.actor);
        }
        let contract = match self.st.acts.processes.get(&rep.id) {
            Some(p) => typed::food_contract(&p.plan.frame.cls, staged, &rep.contract),
            None => rep.contract.clone(),
        };
        // The contract lands at the end of the reported tick (`act_end`), as that of an act at once.
        let end = act_end(&contract, rep.actor, at);
        self.apply_late_contract(&contract, staged, end, code);
        self.settle_made(&contract, staged, n);
        self.route_late(rep, staged, facts, at);
        self.emit_long_act(rep);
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
    pub(super) fn route_late(&mut self, rep: &ProcessReport, staged: bool, facts: Option<&we_acts::Facts>, at: Instant) {
        let Some(p) = self.st.acts.processes.get(&rep.id) else {
            self.gap("world.acts.effect", format!("{:?}: reported, not in the acts store", rep.id));
            return;
        };
        let verb = p.plan.frame.cls.as_str().to_string();
        let typed_food = staged && p.family.as_str() == we_acts_material::common::FOOD;
        let (slept, rest): (Vec<we_acts::ActEffect>, Vec<we_acts::ActEffect>) = rep
            .effects
            .iter()
            .cloned()
            .partition(|e| matches!(e, we_acts::ActEffect::Need { need: we_acts::BodyNeed::Sleep, .. }));
        if !slept.is_empty() {
            self.gap("world.acts.effect", format!("{verb}:need:sleep: the time of the long act is over"));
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
            refused: rep.refused.as_ref().map(|r| crate::scene::kind_code(&r.reason)),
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
            self.gap("world.dispatch.held_state", format!("{what}: {}", held.join("; ")));
        }
        acts.release_states();
    }

    /// The day boundary of the acts store (s11 3.11, 8.9): the day upkeep of the act families
    /// runs for the day that starts (the land store grows its plots and springs its traps,
    /// `ActFamily::daily`, with the day weather of the world), traces past their life are
    /// dropped, the log of the day that ended is closed (only the rows of long acts still going
    /// stay) and its time use is logged as one world event when anything was done. The fires that
    /// acts lit burn down to the new day. `Engine::long_skip` calls it too, once, for the last midnight
    /// the skip passed; the families then catch up the days before it. `closes` is the day the acts logged
    /// since the last call were done on: the day before `day` at a midnight, the day a long skip began on,
    /// for nobody acts during a skip. The food states and the water of things that are gone
    /// go too: the sync of a person's gear with the item registry removes items without an act.
    pub(crate) fn acts_day(&mut self, at: Instant, day: i64, closes: i64) {
        self.burn_elements(at);
        let items = &self.st.items;
        self.acts_ext.food.retain(|id, _| items.get(*id).is_some());
        self.acts_ext.elements.retain_items(|id| items.get(id).is_some());
        let acts = Arc::clone(&self.acts);
        match acts.registry.families() {
            Ok(fams) => {
                // The store is taken out for the upkeep so that the weather adapter can read
                // the rest of the engine.
                let mut store = std::mem::take(&mut self.st.acts);
                let world = DayWorld { eng: self, sites: Default::default(), misses: Default::default() };
                store.daily(&fams, &we_acts::DailyCtx { day, now: at, world: &world });
                let misses = world.misses.into_inner();
                self.st.acts = store;
                if !misses.is_empty() {
                    let list: Vec<String> = misses.into_iter().collect();
                    self.gap("world.acts.daily", format!("day {day}: weather unknown at {}", list.join(", ")));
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
