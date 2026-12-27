use super::*;

impl<S: EventStore> Engine<S> {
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
    pub(in super::super) fn settle_long_act(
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
    pub(in super::super) fn keep_residue(&mut self, actor: ActorId, n: u64) {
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
    pub(in super::super) fn route_late(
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
    pub(in super::super) fn staged_end(&mut self, rep: &ProcessReport) -> bool {
        if rep.state == ProcState::Going {
            self.acts_ext.staged_procs.contains(&rep.id)
        } else {
            self.acts_ext.staged_procs.remove(&rep.id)
        }
    }

    /// The end of a long act as a world event (a step of a going one is not logged).
    pub(in super::super) fn emit_long_act(&mut self, rep: &ProcessReport) {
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
        self.acts_ext
            .elements
            .retain_items(|id| items.get(id).is_some());
        let acts = Arc::clone(&self.acts);
        match acts.registry.families() {
            Ok(fams) => {
                // The store is taken out for the upkeep so that the weather adapter can read
                // the rest of the engine.
                let mut store = std::mem::take(&mut self.st.acts);
                let world = DayWorld {
                    eng: self,
                    sites: Default::default(),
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

/// The site an open-air place belongs to; None for a place under a roof or of no site. The answer
/// comes from the saved state alone: `Engine.graphs` has only the sites somebody lives at, so what is
/// stored by place must not be looked up there.
pub(in super::super) fn open_site(st: &we_sim::WorldState, place: PlaceId) -> Option<SiteId> {
    let keys: Vec<String> = crate::places::open_keys().collect();
    st.sites.keys().find(|s| {
        keys.iter()
            .any(|k| crate::places::place_id(st.seed, *s, k) == place)
    })
}

impl<S: EventStore> we_acts::DailyWorld for DayWorld<'_, S> {
    fn weather(&self, place: &TargetRef, day: i64) -> Option<we_acts::DayWeatherView> {
        let w = self.day_weather(place, day);
        if w.is_none() {
            self.misses.borrow_mut().insert(format!("{place:?}"));
        }
        w
    }
}

impl<S: EventStore> DayWorld<'_, S> {
    pub(in super::super) fn day_weather(
        &self,
        place: &TargetRef,
        day: i64,
    ) -> Option<we_acts::DayWeatherView> {
        let TargetRef::Place(p) = place else {
            return None;
        };
        let e = self.eng;
        let site = (*self
            .sites
            .borrow_mut()
            .entry(*p)
            .or_insert_with(|| open_site(&e.st, *p)))?;
        let s = e.st.sites.get(site)?;
        let wx = e.or.weather.as_ref()?;
        let start = day.checked_mul(we_core::time::STD_DAY_MINUTES)?;
        let (mut t, mut rain, mut n) = (0.0, 0.0, 0.0);
        for k in 0..4i64 {
            let at = Instant::at_minute(start + k * we_core::time::STD_DAY_MINUTES / 4);
            let w = wx.at(s.lat, s.lon, at)?;
            t += w.air_c;
            rain += w.precip_mm_h.max(0.0);
            n += 1.0;
        }
        Some(we_acts::DayWeatherView {
            t_c: t / n,
            rain_mm: rain / n * 24.0,
            density: BTreeMap::new(),
        })
    }
}

/// Whether the hand of a grasp slot cannot work (s11 8.4 `Lost`): its arm has no function left
/// (a tourniquet, s06 3.12) or a wound on it has cost the limb (s06 `LimbLost`). The mouth has
/// no arm to lose.
pub(in super::super) fn hand_lost(wounds: &[we_body::types::Wound], hand: SlotKind) -> bool {
    hand.arm().is_some_and(|arm| {
        we_body::injury::part_factors(wounds)[arm as usize] <= 0.0
            || wounds.iter().any(|w| w.part == arm && w.limb_told >= 2)
    })
}

/// The effects of an act contract that `we_sim::apply_effects` is to apply (see
/// `Engine::apply_act_contract` for what is left out).
pub(in super::super) fn contract_batch(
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

/// The facts of an actor or a place a role of an act names (a thing has `thing_facts`): its
/// kind, the state acts left on it (`Engine::open_state`) with the props the catalogue gives that
/// state (a wet person can be dried), and whether it is in reach (`role_reach`). What it has as a living
/// being is added by `Engine::role_facts`.
pub(in super::super) fn role_entity(
    cat: &ActsCatalog,
    actor: ActorId,
    kind: EntityKind,
    id: &TargetRef,
    state: Option<StateKey>,
    scene: Option<&crate::scene::SceneRun>,
) -> EntityFacts {
    let props = state
        .as_ref()
        .map(|k| cat.props_of(&format!("state:{k}")).to_vec())
        .unwrap_or_default();
    EntityFacts {
        kind,
        words: Vec::new(),
        props,
        reach: role_reach(actor, id, scene),
        held: false,
        mass_kg: None,
        owner: None,
        state,
        mine: false,
        item_kind: None,
    }
}

/// The name a controller used for an entity that resolved to nothing (an unbound name of the
/// frame): the kind of reference and its handle.
pub(in super::super) fn ref_name(target: &EntityRef) -> String {
    match target {
        EntityRef::Me => "me".to_string(),
        EntityRef::Known(h) => format!("known#{}", h.0),
        EntityRef::Stranger(h) => format!("stranger#{}", h.0),
        EntityRef::Thing(h) => format!("thing#{}", h.0),
        EntityRef::Place(h) => format!("place#{}", h.0),
    }
}

/// Whether an actor or a place a role names is in the actor's reach (`role_entity`): in a scene
/// another actor is when an arm bridges the gap between the two bodies, as for the touch of the menu
/// (we-links `touch`); everything else is. A thing has `Engine::item_reach`.
pub(in super::super) fn role_reach(
    actor: ActorId,
    id: &TargetRef,
    scene: Option<&crate::scene::SceneRun>,
) -> bool {
    match (id, scene) {
        (TargetRef::Actor(a), Some(run)) if *a != actor => {
            let radius = |x: ActorId| run.scene.actors.get(&x).map_or(0.0, |s| s.r_body());
            let reach = crate::stage::ARM_REACH_M + radius(actor) + radius(*a);
            run.scene.dist(actor, *a).is_none_or(|d| d <= reach)
        }
        _ => true,
    }
}

impl ProcessWorld for ProcWorld {
    fn tempo(&self, actor: ActorId) -> f64 {
        self.rows
            .get(&actor)
            .and_then(|r| r.0.as_ref())
            .map_or(1.0, |f| f.tempo())
    }
    fn facts(&self, actor: ActorId) -> Option<we_acts::Facts> {
        self.rows.get(&actor).and_then(|r| r.0.clone())
    }
    fn observers(&self, actor: ActorId) -> Vec<we_acts::notice::ObserverView> {
        self.rows
            .get(&actor)
            .map(|r| r.1.clone())
            .unwrap_or_default()
    }
}

/// The s11 3.4 species card of a native species, from its profile. The grip is the manipulator grade
/// and the grade decides fine work (`FINE_GRIP`). The profile has no hand count
/// (requests/we-links.md item 8), so the hands follow from the grip too (`population::hands_of`, the
/// rule the scenes share). The rest is the human card: the people of a running world come from the human person model (gap
/// `world.genesis.species_body`).
pub(crate) fn species_caps(p: &SpeciesProfile) -> SpeciesCaps {
    let human = we_acts::human_caps();
    SpeciesCaps {
        hands: we_links::population::hands_of(p),
        grip: p.manipulator,
        fine: p.manipulator >= FINE_GRIP,
        ..human
    }
}

/// Coarse posture of a body for the act pipeline.
pub fn coarse_posture(
    p: we_contracts::scales::Posture,
    in_water: bool,
) -> we_contracts::scales::CoarsePosture {
    use we_contracts::scales::{CoarsePosture, Posture};
    if in_water || p == Posture::Swim {
        return CoarsePosture::InWater;
    }
    match p {
        Posture::Stand => CoarsePosture::Standing,
        Posture::Sit | Posture::Kneel => CoarsePosture::Sitting,
        Posture::LieDown | Posture::LieUp => CoarsePosture::Lying,
        Posture::Swim => CoarsePosture::InWater,
    }
}

/// How the others of a scene perceive the actor this moment (we-acts notice): the best sight
/// and hearing level of each viewer's percepts of him, with the bearing of the best one.
pub(crate) fn observers_of(
    run: &crate::scene::SceneRun,
    actor: ActorId,
) -> Vec<we_acts::notice::ObserverView> {
    use we_contracts::perception::PerceptSource;
    use we_contracts::scales::{BearingKey, HearLevel, PerceptLevel, SightLevel};
    let mut out = Vec::new();
    for (viewer, ps) in &run.percepts {
        if *viewer == actor {
            continue;
        }
        let mut seen = SightLevel::None;
        let mut heard = HearLevel::None;
        let mut bearing = BearingKey::Ahead;
        for p in ps.iter().filter(|p| p.src == PerceptSource::Actor(actor)) {
            match p.level {
                PerceptLevel::Sight(l) if l > seen => {
                    seen = l;
                    bearing = p.bearing;
                }
                PerceptLevel::Hearing(l) if l > heard => {
                    heard = l;
                    if seen == SightLevel::None {
                        bearing = p.bearing;
                    }
                }
                _ => {}
            }
        }
        if seen == SightLevel::None && heard == HearLevel::None {
            continue;
        }
        out.push(we_acts::notice::ObserverView {
            observer: *viewer,
            seen,
            heard,
            smelt: we_contracts::scales::SmellLevel::None,
            bearing,
        });
    }
    out
}
