//! Steps, breaks off and settles long acts, applies act contracts to the world, tells the witnesses and runs the day
//! upkeep of acts.

use super::*;
use we_acts::NoticeRec;
use we_acts_material::land;
use we_contracts::effect::{Effect, FactRef, KnowSource};
use we_contracts::keys::VerbKey;
use we_contracts::lump::Sink;
use we_contracts::scales::MemorySource;
use we_mind::mind::mood::MemoryEvent;

impl<S: EventStore> Engine<S> {
    /// Applies the contract effects of an act done at once to the world state.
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
        at: Instant,
        code: &'static str,
    ) {
        self.apply_contract_batch(&contract_batch(contract), at, code);
    }

    /// As `apply_act_contract`, for a long act that finished or was broken off: its effects were
    /// planned when it started, and others may have changed or used up its things since. They are
    /// first resolved against the world as it is now (`we_sim::effects::settle_late`), so one
    /// vanished thing does not lose the time, the skill use and the products of the act. Each
    /// effect with nothing left to act on, or on a thing that is not where the act could take it, is
    /// the gap `world.acts.late`.
    pub(super) fn apply_late_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        at: Instant,
        code: &'static str,
    ) {
        let batch = contract_batch(contract);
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
        // Who cooks at a fire that is out has nothing to go on with.
        let mut cold = BTreeSet::new();
        for a in &actors {
            let its = self.st.acts.procs_of(None, Some(*a), true);
            if its.iter().any(|p| !self.has_its_heat(p)) {
                cold.insert(*a);
            }
        }
        for a in &cold {
            self.interrupt_acts_of(*a, Some(run), at);
        }
        let actors = &actors - &cold;
        self.advance_long_acts(&actors, Some(run), run.spec.step_seconds(), at, at)
    }

    /// The going long acts of `actors` advance by `dt_s` seconds, in a scene and outside of one alike. `from`: when these
    /// seconds began, by which their time is booked; `at`: when what they came to lands.
    fn advance_long_acts(
        &mut self,
        actors: &BTreeSet<ActorId>,
        run: Option<&crate::scene::SceneRun>,
        dt_s: f64,
        from: Instant,
        at: Instant,
    ) -> Vec<ProcessReport> {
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
        for a in actors {
            // One actor runs one long act at a time; the roles of all of them are
            // merged so that the re-check of each sees the entities it names. Each is at its place
            // to its end: none leads elsewhere (DECISIONS.md 54).
            let mut merged = BTreeMap::new();
            for p in self.st.acts.procs_of(None, Some(*a), true) {
                merged.extend(p.plan.frame.roles.clone());
            }
            let facts = self.process_facts(cat, *a, &merged, run);
            let seen_by = match run {
                Some(run) => observers_of(run, *a),
                None => self.observers_daily(*a, at),
            };
            rows.insert(*a, (facts, seen_by));
        }
        let world = ProcWorld { rows };
        let mut reports =
            self.st
                .acts
                .advance_processes_of(cat, Some(&fams), &world, actors, at, dt_s);
        for rep in &mut reports {
            let facts = world.rows.get(&rep.actor).and_then(|r| r.0.as_ref());
            if run.is_none() {
                self.charge_effort(rep);
            }
            let end = self.settle_long_act(rep, facts, from, at, "world.acts.process");
            if let Some(why) = end.filter(|e| !e.ok) {
                // The other did not agree at the end, or the world could not carry it out.
                rep.feel = Feel::Partial;
                rep.refused = why.refusal.map(|reason| we_contracts::acts::Refusal {
                    reason,
                    role: None,
                    detail: None,
                });
            }
            self.look_through(rep, run, at);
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
                self.settle_long_act(&rep, facts.as_ref(), at, at, "world.acts.interrupt");
                n += 1;
            }
        }
        if n > 0 {
            self.st.acts.sweep_processes();
        }
        n
    }

    /// Applies the report of a long act to the world: its contract (`apply_late_contract`; a refused batch is the gap `code`), then the typed effects the contract has no variant for
    /// (`route_late`), then its end as an event. An act that stopped unfinished leaves its attended
    /// work with it, whoever stopped it: the residue held for its end (products, work on matter, needs,
    /// moods) is dropped, and so is the held outcome of a social act: a song broken off pleases nobody. Not so the residue of an act that is done, whatever he does next, and that
    /// of land work, whose step was done on the plot when it started (DECISIONS 47). Called before
    /// the processes are swept.
    /// `facts`: those of the re-check; None = an actor who is not a person. `from`: when the reported tick began.
    /// Returns how a social act came out at its end.
    pub(super) fn settle_long_act(
        &mut self,
        rep: &ProcessReport,
        facts: Option<&we_acts::Facts>,
        from: Instant,
        at: Instant,
        code: &'static str,
    ) -> Option<SocialEnd> {
        let mut came_out = None;
        let (n, owned, land) =
            self.st
                .acts
                .processes
                .get(&rep.id)
                .map_or((None, false, false), |p| {
                    (
                        Some(p.n),
                        p.owned,
                        p.family.as_str() == we_acts_material::common::LAND,
                    )
                });
        let kept = rep.state == ProcState::Done || (rep.state == ProcState::Stopped && land);
        if let Some(n) = n.filter(|_| owned && kept) {
            self.acts_ext.router.release(rep.actor, n, clock_s(at));
        }
        if rep.state == ProcState::Stopped {
            self.acts_ext.router.cancel(rep.actor);
            if let Some(p) = rep.actor.person() {
                we_sim::air::leave_fire(&mut self.st, p, at);
            }
        }
        // The contract lands at the end of the reported tick (`act_end`), as that of an act at once.
        let end = act_end(&rep.contract, rep.actor, from);
        self.apply_late_contract(&rep.contract, end, code);
        self.route_late(rep, facts, at);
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
                came_out = Some(self.settle_outcome(&h, at));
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
        came_out
    }

    /// \[NEW\] The effort of a tick outside a scene stands in one batch with its Time effect, as that of an act done at
    /// once; in a scene the scene charges the moment.
    fn charge_effort(&mut self, rep: &mut ProcessReport) {
        let met = self.st.acts.processes.get(&rep.id).and_then(|p| p.met);
        let spent = rep.contract.iter().find_map(|e| match e {
            Effect::Time { who, spent } if *who == rep.actor => Some(*spent),
            _ => None,
        });
        let (Some(met), Some(spent), Some(who)) = (met, spent, rep.actor.person()) else {
            return;
        };
        let delta = effort_of(met, spent);
        if delta != 0 {
            let need = we_contracts::scales::NeedKey::Fatigue;
            rep.contract.push(Effect::Need { who, need, delta });
        }
    }

    /// \[NEW\] A search that is over: what it found by the one search of the world. Nothing found is told as such.
    fn look_through(
        &mut self,
        rep: &mut ProcessReport,
        run: Option<&crate::scene::SceneRun>,
        at: Instant,
    ) {
        let cls = self.st.acts.processes.get(&rep.id);
        let searched = cls.is_some_and(|p| p.plan.frame.cls.as_str() == social_way::SEARCH);
        let ok = matches!(rep.feel, Feel::Done | Feel::DoneSlow);
        if rep.state != ProcState::Done || !searched || !ok {
            return;
        }
        if !self.finds(rep.actor, run, at) {
            rep.feel = Feel::Partial;
            rep.refused = Some(we_contracts::acts::Refusal {
                reason: we_contracts::scales::RefuseReason::ThingNone,
                role: None,
                detail: None,
            });
        }
    }

    /// Whether somebody who has searched the place where he is found anything (`we_sim::search`).
    pub(super) fn finds(
        &mut self,
        actor: ActorId,
        run: Option<&crate::scene::SceneRun>,
        at: Instant,
    ) -> bool {
        let lux = actor.person().and_then(|p| self.act_lux(p));
        let (Some(place), Some(lux)) = (self.act_place(actor, run), lux) else {
            return false;
        };
        let found = we_sim::search::search_place(&mut self.st, &self.or, actor, place, lux, at);
        !found.items.is_empty()
    }

    /// \[NEW\] Whether what cooks something still has the heat it began with: the fire of its place, flame or embers, or a lit
    /// thing there or on him that serves this way of cooking. An act with nothing in the heat needs none.
    fn has_its_heat(&self, p: &we_acts::Process) -> bool {
        use we_contracts::scales::ItemState;
        let cls = &p.plan.frame.cls;
        let d = we_acts_material::food::data();
        let class = cls.as_str().strip_prefix("food.");
        let Some(c) = class.and_then(|k| d.classes.get(k)) else {
            return true;
        };
        if !self.end_waits(p.actor, cls) {
            return true;
        }
        let Some(here) = p.place.or_else(|| self.here_now(p.actor.person()?)) else {
            return true;
        };
        // A class that leaves the way open ("cook") takes any heat.
        let serves = |kind: &str| {
            let modes = d.tools.heat_modes.get(kind);
            modes.is_some_and(|all| {
                c.need.heat.is_empty() || all.iter().any(|m| c.need.heat.contains(m))
            })
        };
        let lit = |it: &&we_contracts::items::Item| {
            it.state == ItemState::Lit && serves(it.spec.as_str())
        };
        we_sim::fires::fire_at(&self.st, here).is_some_and(|f| f.burning())
            || self.st.items.at_place(here).iter().any(lit)
            || self.st.items.on(p.actor).iter().any(lit)
    }

    /// \[NEW\] Whether somebody outside a scene can go on with the long act `p`: he lives, is awake to it, where he began
    /// it, and nobody holds him. What it needs besides the judge of the act asks at every tick.
    fn goes_on(&self, p: &we_acts::Process) -> bool {
        let Some(who) = p.actor.person() else {
            return true;
        };
        let Some(x) = self.st.people.get(who).filter(|x| x.core.alive) else {
            return false;
        };
        x.body.as_ref().is_none_or(|b| b.vit.conscious())
            && we_sim::marks::held_fast(&self.st, who, self.st.now).is_none()
            && self.has_its_heat(p)
            && (p.place.is_none() || self.here_now(who) == p.place)
    }

    /// \[NEW\] The long acts of people outside scenes go on with the clock of the world, by the pipeline of the scenes: they
    /// are judged again at every step of the clock, their time and effort are charged as they pass, and the actor is told
    /// once, when it is over.
    pub(crate) fn daily_acts(&mut self) {
        let now = self.st.now;
        let held = |a: ActorId| {
            let p = a.person().and_then(|p| self.st.people.get(p));
            p.is_some_and(|p| p.scene_held.is_some())
        };
        let going: Vec<(ActorId, Instant, bool)> = self
            .st
            .acts
            .procs_of(None, None, true)
            .into_iter()
            .filter(|p| !held(p.actor))
            .map(|p| {
                let lived = Span::from_seconds_f64(p.wall_s).unwrap_or(Span::ZERO);
                (p.actor, p.started_at.saturating_add(lived), self.goes_on(p))
            })
            .collect();
        for (actor, from, on) in going {
            let mut reports = Vec::new();
            if on {
                let dt = now.since(from).as_seconds_f64();
                if dt > 0.0 {
                    reports = self.advance_long_acts(&BTreeSet::from([actor]), None, dt, from, now);
                }
            } else {
                let stopped = self.going_acts(actor);
                self.interrupt_acts_of(actor, None, now);
                for id in stopped {
                    self.tell_long_act(actor, id, Feel::Stopped, None);
                }
            }
            for rep in reports {
                if rep.state != ProcState::Going {
                    let why = rep.refused.as_ref().map(|r| r.reason);
                    self.tell_long_act(actor, rep.id, rep.feel, why);
                }
            }
        }
    }

    /// Tells how a long act outside a scene ended, and its actor is free again. One whose end is still to come (the food
    /// is in the heat) is told by `tell_end`.
    fn tell_long_act(
        &mut self,
        actor: ActorId,
        id: ProcessId,
        feel: Feel,
        refusal: Option<we_contracts::scales::RefuseReason>,
    ) {
        let Some(who) = actor.person() else { return };
        let mut rows = self.st.acts.log.iter().rev();
        let row = rows.find(|r| r.process == Some(id));
        let told = row.map(|r| (r.class.clone(), r.degree));
        if let Some((cls, degree)) = told.filter(|_| feel != Feel::Going) {
            let degree = degree.filter(|_| feel != Feel::Stopped);
            self.tell_result(who, &cls, feel, degree, refusal);
        }
        self.free_now(who);
    }

    /// \[NEW\] The class of the long act somebody is at.
    pub(crate) fn at_work(&self, actor: ActorId) -> Option<String> {
        let going = self.st.acts.procs_of(None, Some(actor), true);
        going.first().map(|p| p.plan.frame.cls.as_str().to_string())
    }

    /// \[NEW\] The minutes somebody still needs for the long act he is at; None = he is at none.
    pub(crate) fn act_left_min(&mut self, person: PersonId) -> Option<i64> {
        let me = ActorId::Person(person);
        let going = self.st.acts.procs_of(None, Some(me), true);
        let left = going.iter().map(|p| p.left_s()).reduce(f64::max)?;
        let acts = Arc::clone(&self.acts);
        let tempo = self
            .facts_now(person, &acts.catalog, None, &[], &mut Gaps::new())
            .tempo()
            .max(we_acts::process::TEMPO_FLOOR);
        Some(((left / tempo / 60.0).ceil() as i64).max(1))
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
            let Some(mind) = self
                .st
                .people
                .get_mut(who)
                .filter(|p| p.core.alive)
                .map(|p| &mut p.mind)
            else {
                continue;
            };
            let from = since.minute().0;
            if (mind.events.iter()).any(|e| e.kind == kind && e.who == Some(by) && e.m >= from) {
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
            mind.note(seen, m, &self.or.mind.mood);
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
            let share = s.share * land::sheaves_lost(&s.harm);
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
                let kg = kg.filter(|_| share < 1.0);
                if s.harm == we_contracts::env::GroundHarm::Burnt {
                    self.st.burn_up(item, kg);
                } else {
                    self.st.use_up(item, kg, Sink::Ground);
                }
            }
            let day = s.at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
            fam.with_land(|x| {
                x.strike(land::LaStrike {
                    day,
                    place: TargetRef::Place(s.place),
                    harm: s.harm,
                    share: s.share,
                })
            });
        }
        self.st.acts.keep_family(fam);
        self.settle_adapters(&acts, "ground struck by a hazard");
    }

    /// The typed-only effects of a long act (`Engine::route_typed`). They were deferred when it
    /// started, so its `AttemptReport` had none, and the report of its end carries them.
    ///
    /// Sleep is the exception: he slept it from its start on (`begin_sleep`), so nothing is left of it at the end.
    pub(super) fn route_late(
        &mut self,
        rep: &ProcessReport,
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
        let (verb, owned) = (p.plan.frame.cls.as_str().to_string(), p.owned);
        let rest: Vec<we_acts::ActEffect> = rep
            .effects
            .iter()
            .filter(|e| !is_sleep(e))
            .cloned()
            .collect();
        // The acts store lowers the effects of an actor without facts against the same ones.
        let human = we_acts::human_facts();
        self.route_typed(&verb, &rest, owned, facts.unwrap_or(&human), at);
    }

    /// \[NEW\] Who begins a long act of sleep sleeps from `at` on, for as long as it takes. From there the body has the
    /// sleep: it ends by itself, or by what wakes him.
    pub(super) fn begin_sleep(
        &mut self,
        id: we_core::id::ProcessId,
        person: PersonId,
        at: Instant,
    ) {
        let minutes = self
            .st
            .acts
            .processes
            .get(&id)
            .filter(|p| p.effects.iter().any(is_sleep))
            .map(|p| p.need_s / 60.0);
        let Some(minutes) = minutes.filter(|m| *m > 0.0) else {
            return;
        };
        let ctx = self.st.step_ctx(person, at);
        let Some(p) = self.st.people.get_mut(person) else {
            return;
        };
        if let Some(b) = p.body.as_mut() {
            b.fall_asleep(Some(minutes), None, &ctx, &mut Vec::new());
            if b.asleep() {
                p.ext.woke = at.minute().0.saturating_add(minutes.ceil() as i64);
            }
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
    /// for nobody acts during a skip. The butchering begun on things that are gone
    /// goes too: the sync of a person's gear with the item registry removes items without an act. Offers nobody can
    /// answer any more are gone. No matter is aged here: a thing is brought to now before somebody deals with it.
    pub(crate) fn acts_day(&mut self, at: Instant, day: i64, closes: i64) {
        // What fell on the ground, then what struck it: also a strike of a path that did not go through the clock.
        self.fall_to_ground(at, day);
        self.ground_struck();
        self.burn_fires(at);
        self.prune_offers(at);
        let acts = Arc::clone(&self.acts);
        self.forget_cuts(&acts);
        self.work_fields(at, day);
        self.tend_herds();
        self.tell_plants();
        self.keep_herds(at, day);
        self.far_ground(day);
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
        self.wild_lives(at);
        self.herd_news(at);
        self.tell_ground(at);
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

#[cfg(test)]
impl<S: EventStore> Engine<S> {
    /// A free act outside a scene lived through to its end in one go: the clock of the world stands still for the tests.
    pub(crate) fn act_through(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> FreeRun {
        let mut run = self.dispatch_free(c, person, frame, None);
        if !run.going {
            return run;
        }
        let (me, now) = (BTreeSet::from([ActorId::Person(person)]), self.st.now);
        let reports = self.advance_long_acts(&me, None, run.seconds, now, now);
        let last = |e: &Self| e.sessions[&c].inbox.results.len();
        let before = last(self);
        self.residue_due();
        if let Some(rep) = reports.last() {
            run.going = rep.state == ProcState::Going;
            run.feel = rep.feel;
            run.refusal = rep.refused.as_ref().map(|r| r.reason);
            let row = self.st.acts.log.iter().rev();
            run.degree = row
                .clone()
                .find_map(|r| r.degree.filter(|_| r.process == Some(rep.id)));
        }
        if last(self) > before {
            if let Some(told) = self.sessions[&c].inbox.results.last() {
                (run.feel, run.degree) = (told.feel, told.degree);
            }
        }
        run.done = matches!(run.feel, Feel::Done | Feel::DoneSlow);
        run
    }
}

fn is_sleep(e: &we_acts::ActEffect) -> bool {
    let sleep = we_acts::BodyNeed::Sleep;
    matches!(e, we_acts::ActEffect::Need { need, .. } if *need == sleep)
}

/// The effects of an act contract that `we_sim::apply_effects` is to apply (see
/// `Engine::apply_act_contract` for what is left out).
pub(super) fn contract_batch(
    contract: &[we_contracts::effect::Effect],
) -> Vec<we_contracts::effect::Effect> {
    contract
        .iter()
        .filter(|e| !matches!(e, we_contracts::effect::Effect::Trace { .. }))
        .cloned()
        .collect()
}
