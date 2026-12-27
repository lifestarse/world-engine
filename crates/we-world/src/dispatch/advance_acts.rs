use super::*;

impl<S: EventStore> Engine<S> {
    /// The open state key acts left on an entity: a place's from `Effect::PlaceState`, any other's
    /// from `Effect::EntityState`. None = no act changed it.
    pub(in super::super) fn open_state(&self, id: &TargetRef) -> Option<&StateKey> {
        match id {
            TargetRef::Place(p) => self.st.place_states.get(p),
            _ => self.st.entity_states.get(id),
        }
    }

    /// The facts of an actor or a place a role names (`role_entity`) with its open state, and for a living
    /// person or beast the props the catalogue gives the living (s11 3.8 `person:*`: alive). A dead one has
    /// none of these.
    pub(in super::super) fn role_facts(
        &self,
        cat: &ActsCatalog,
        actor: ActorId,
        kind: EntityKind,
        id: &TargetRef,
        scene: Option<&crate::scene::SceneRun>,
    ) -> EntityFacts {
        let mut e = role_entity(cat, actor, kind, id, self.open_state(id).cloned(), scene);
        if let TargetRef::Actor(a) = id {
            if self.living(*a, scene) {
                for p in cat.living_props(a.person().is_some(), false) {
                    if !e.props.contains(&p) {
                        e.props.push(p);
                    }
                }
            }
        }
        e
    }

    /// Whether an actor lives: by the scene he is in, his record and his body. A beast without any is taken
    /// to live.
    pub(in super::super) fn living(
        &self,
        a: ActorId,
        scene: Option<&crate::scene::SceneRun>,
    ) -> bool {
        scene
            .and_then(|run| run.scene.actors.get(&a))
            .is_none_or(|x| x.alive)
            && a.person().is_none_or(|p| {
                self.st
                    .people
                    .get(p)
                    .is_some_and(|q| q.core.alive && q.body.as_ref().is_none_or(|b| b.vit.alive))
            })
    }

    /// The place an act of the actor starts at: that of his scene, else where he is.
    pub(in super::super) fn act_place(
        &self,
        actor: ActorId,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Option<PlaceId> {
        scene.map_or_else(
            || self.st.whereabouts.place_of(actor),
            |run| Some(run.scene.place),
        )
    }

    /// Where a scene has a thing that its links moved: the place of the scene and who has the thing
    /// there (None: it lies there). The links drop and wrest things in the scene's copy only, so the
    /// record still names the old holder, also after he left (DECISIONS.md 28). What changes a record
    /// brings the copies in step (`with_open_gear`), so a copy with another holder than the record is
    /// the newer of the two. `scene`: the one that is running, out of `self.scenes` meanwhile; it goes
    /// before the other open ones. None = no scene has moved it.
    pub(crate) fn moved_copy(
        &self,
        it: &we_contracts::items::Item,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Option<(PlaceId, Option<ActorId>)> {
        scene
            .into_iter()
            .chain(self.scenes.values())
            .filter_map(|run| Some((run.scene.place, run.scene.items.get(&it.id)?.holder)))
            .find(|(_, holder)| *holder != it.at.holder_actor())
    }

    /// The facts of a person for an act (`act_facts_without`) without the things that were dropped or
    /// wrested from him in an open scene (`moved_copy`): the record still has them on him, but he can
    /// no longer act on them as his own, the hands that held them are free and he does not carry them.
    pub(in super::super) fn own_facts(
        &mut self,
        person: PersonId,
        cat: &ActsCatalog,
        scene: Option<&crate::scene::SceneRun>,
    ) -> we_acts::Facts {
        let on_him = self.st.items.on(ActorId::Person(person));
        let gone: BTreeSet<ItemId> = on_him
            .into_iter()
            .filter(|it| self.moved_copy(it, scene).is_some())
            .map(|it| it.id)
            .collect();
        self.act_facts_without(person, cat, &gone)
    }

    /// Whether a thing is in reach of the actor when he is at `here`: on him; on another within arm's
    /// reach in the scene (one who left it is not), or at the same place outside scenes; or lying at
    /// that place. Who has a thing in a scene is what the scene's copy of it says, for those outside
    /// that scene too (`moved_copy`).
    pub(in super::super) fn item_reach(
        &self,
        actor: ActorId,
        it: &we_contracts::items::Item,
        scene: Option<&crate::scene::SceneRun>,
        here: Option<PlaceId>,
    ) -> bool {
        use we_contracts::items::ItemAt;
        let own =
            scene.and_then(|run| Some((run.scene.place, run.scene.items.get(&it.id)?.holder)));
        let (holder, lies) = match (self.moved_copy(it, scene).or(own), &it.at) {
            (Some((place, holder)), _) => (holder, Some(place)),
            (None, ItemAt::Person { holder, .. }) => (Some(*holder), None),
            (None, ItemAt::Place { holder, .. }) => (None, Some(*holder)),
        };
        match holder {
            Some(h) if h == actor => true,
            Some(h) => match scene.filter(|run| here == Some(run.scene.place)) {
                Some(run) => run
                    .scene
                    .dist(actor, h)
                    .is_some_and(|d| d <= crate::stage::ARM_REACH_M),
                None => here.is_some() && self.st.whereabouts.place_of(h) == here,
            },
            None => here.is_some() && lies == here,
        }
    }

    /// The reach of the things of a plan that moves the actor itself (s11 3.2 `fetch`: move_self, then
    /// grasp). The judge (s11 3.3) reads one `reach` per thing, so it is set here to the reach from
    /// where the actor is at the steps that need it: the place an earlier `move_self` led to, not the
    /// one the act starts at. After a `grasp` the thing goes with him. Only for an act outside scenes:
    /// in a scene no act leads to another place (DECISIONS.md 54).
    pub(in super::super) fn reach_along(
        &self,
        cat: &ActsCatalog,
        actor: ActorId,
        plan: &we_acts::Plan,
        facts: &mut we_acts::Facts,
    ) {
        use we_acts::{Need, Prim};
        use we_contracts::scales::Role;
        let start = self.act_place(actor, None);
        let mut here = start;
        let mut moved = false;
        let mut taken: BTreeSet<&TargetRef> = BTreeSet::new();
        let mut reach: BTreeMap<&TargetRef, bool> = BTreeMap::new();
        for step in &plan.steps {
            for need in &cat.prim(step.prim).needs {
                let (Need::Reach(role) | Need::Held(role)) = need else {
                    continue;
                };
                let Some(id) = step.entity(*role).filter(|id| !taken.contains(id)) else {
                    continue;
                };
                let TargetRef::Item(i) = id else { continue };
                let Some(it) = self.st.items.get(*i) else {
                    continue;
                };
                let near = self.item_reach(actor, it, None, here);
                reach.entry(id).and_modify(|r| *r &= near).or_insert(near);
            }
            match step.prim {
                Prim::Grasp => taken.extend(step.entity(Role::Patient)),
                Prim::MoveSelf => {
                    if let Some(TargetRef::Place(to)) = step.entity(Role::Destination) {
                        here = Some(*to);
                        moved |= here != start;
                    }
                }
                _ => {}
            }
        }
        if !moved {
            return;
        }
        for (id, near) in reach {
            if let Some(e) = facts.entities.get_mut(id) {
                e.reach = near;
            }
        }
    }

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
    pub(in super::super) fn apply_late_contract(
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

    pub(in super::super) fn apply_contract_batch(
        &mut self,
        batch: &[we_contracts::effect::Effect],
        at: Instant,
        code: &'static str,
    ) {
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
    pub(in super::super) fn settle_made(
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

    /// The facts of the actor of a long act for its mid-process re-check (s11 8.6): his facts
    /// now, with the entities the roles of the act name. None for an actor who is not a person
    /// (no re-check). A thing a role names has the facts of its item record (s11 3.8), as in
    /// the free act; a thing no longer in the registry is absent from the facts.
    pub(in super::super) fn process_facts(
        &mut self,
        cat: &ActsCatalog,
        actor: ActorId,
        roles: &BTreeMap<we_contracts::scales::Role, RoleFill>,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Option<we_acts::Facts> {
        let person = actor.person()?;
        let mut facts = self.own_facts(person, cat, scene);
        for fill in roles.values() {
            let RoleFill::Entity(id) = fill else { continue };
            if facts.entities.contains_key(id) {
                continue;
            }
            if let TargetRef::Item(i) = id {
                let Some(it) = self.st.items.get(*i) else {
                    continue;
                };
                match thing_facts(
                    cat,
                    it,
                    self.open_state(id),
                    self.st.attached.contains(i),
                    actor,
                    false,
                    self.item_reach(actor, it, scene, self.act_place(actor, scene)),
                ) {
                    Ok(f) => {
                        facts.entities.insert(id.clone(), f);
                    }
                    Err(e) => self.gap("world.dispatch.thing", e),
                }
                continue;
            }
            let kind = match id {
                TargetRef::Actor(a) if *a == actor => EntityKind::Myself,
                TargetRef::Actor(_) => EntityKind::Person,
                TargetRef::Item(_) => EntityKind::Thing,
                TargetRef::Place(_) => EntityKind::Place,
                _ => continue,
            };
            let seen = self.role_facts(cat, actor, kind, id, scene);
            facts.entities.insert(id.clone(), seen);
        }
        Some(facts)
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
}
