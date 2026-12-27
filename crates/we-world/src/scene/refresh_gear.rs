use super::*;

impl<S: EventStore> Engine<S> {
    /// Walk, run and swim speeds of the persons of a scene (w2 3.12 `walk_speed(view)`): the body's own
    /// (age, wounds, effort, carried gear) on the ground and in the light of the scene, in the
    /// posture he has in the scene; swimming is by his own skill in still water. Read when he enters
    /// and before the inputs of every moment, after the body tick of the last one. The fight moves
    /// him by the same mover (`SceneActor.mover`). A person without a body has no known speed.
    pub(in super::super) fn load_speeds(&self, s: &mut Scene, site: SiteId, at: Instant) {
        use we_body::locomotion::{speed_ms, swim_speed, Gait};
        let pb = &self.or.body;
        let scene: &Scene = s;
        // One reading for the whole cast, and none for a scene with a point of its own.
        let outside = LazyCell::new(|| we_sim::sky::outside_body_env(&self.st, &self.or, site, at));
        type Row = (
            ActorId,
            [Option<f64>; 3],
            Option<we_body::locomotion::MoverView>,
        );
        let rows: Vec<Row> = scene
            .actors
            .iter()
            .filter_map(|(a, x)| {
                let pid = a.person()?;
                let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                    return Some((*a, [None; 3], None));
                };
                let ground = ground_in(scene, b, || (*outside).clone());
                let load_kg = we_sim::gear::gear_kg(&self.st, pid);
                let mut mover = b.mover_view(load_kg, &self.st.step_ctx(pid, at), pb);
                mover.lying = x.lying();
                let speeds = [
                    speed_ms(&mover, Gait::Walk, &ground, pb),
                    speed_ms(&mover, Gait::Run, &ground, pb),
                    swim_speed(&mover, pb),
                ];
                let speeds = speeds.map(|v| Some(v).filter(|v| v.is_finite()));
                Some((*a, speeds, Some(mover)))
            })
            .collect();
        for (a, [walk, run, swim], mover) in rows {
            if let Some(x) = s.actors.get_mut(&a) {
                x.walk_ms = walk;
                x.run_ms = run;
                x.swim_ms = swim;
                x.mover = mover;
            }
        }
    }

    /// Runs something that acts on the world records from inside a scene (a free act, a step or the
    /// break-off of a long act) and brings the scene's own copy of the things it changed in step.
    /// The links read that copy (`Scene.items`, `SceneActor.hands`), not the records. The other open
    /// scenes are brought in step too (`with_open_gear`): one who left them with a thing can use it,
    /// lay it down or hand it on here, and they still have a copy of it.
    pub(in super::super) fn with_gear<R>(
        &mut self,
        run: &mut SceneRun,
        act: impl FnOnce(&mut Self, &SceneRun) -> R,
    ) -> R {
        let before = self.gear_records(&run.scene);
        let (r, moved) = self.moves_of(|e| e.with_open_gear(|e| act(e, run)));
        self.refresh_gear(&mut run.scene, &before, &moved);
        r
    }

    /// Runs something that acts on the world records and brings every open scene in step: the held
    /// residue of a long act that lands between two moments, a free act outside the scenes, and the
    /// acts and link effects of a scene that is out of `self.scenes` while it runs, for the others.
    pub(crate) fn with_open_gear<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> R {
        let before: Vec<(SceneId, BTreeMap<ItemId, Item>)> = self
            .scenes
            .iter()
            .map(|(id, run)| (*id, self.gear_records(&run.scene)))
            .collect();
        let (r, moved) = self.moves_of(act);
        for (id, before) in before {
            if let Some(mut run) = self.scenes.remove(&id) {
                self.refresh_gear(&mut run.scene, &before, &moved);
                self.scenes.insert(id, run);
            }
        }
        r
    }

    /// Runs `act` and returns the things it moved (`note_moves`) with its result. An outer call
    /// learns of them too.
    pub(in super::super) fn moves_of<R>(
        &mut self,
        act: impl FnOnce(&mut Self) -> R,
    ) -> (R, BTreeSet<ItemId>) {
        let outer = self.moves_seen.replace(BTreeSet::new());
        let r = act(self);
        let moved = std::mem::replace(&mut self.moves_seen, outer).unwrap_or_default();
        if let Some(outer) = self.moves_seen.as_mut() {
            outer.extend(&moved);
        }
        (r, moved)
    }

    /// Notes the things that applied effects moved, for the `moves_of` that is running. The records
    /// alone do not tell: a thing dropped or wrested by the links and taken back by the one its record
    /// still names moves to where the record already has it. `log_sim` calls this for all applied
    /// effects, in a replay too.
    pub(crate) fn note_moves(&mut self, evs: &[we_sim::events::SimEvent]) {
        let Some(seen) = self.moves_seen.as_mut() else {
            return;
        };
        for ev in evs {
            if let we_sim::events::SimEvent::Applied { effect, .. } = ev {
                if let we_contracts::effect::Effect::ItemMoved { item, .. } = effect.as_ref() {
                    seen.insert(*item);
                }
            }
        }
    }

    /// Applies the effects the links of a scene left (`Scene.effects`) to the world state. That scene
    /// has them already; the other open ones take over what became of their things.
    pub(in super::super) fn apply_link_effects(
        &mut self,
        fx: &[we_contracts::effect::Effect],
        at: Instant,
    ) {
        if fx.is_empty() {
            return;
        }
        self.with_open_gear(
            |e| match we_sim::apply_effects(&mut e.st, &e.or, fx, None, at) {
                Ok(ev) => e.log_sim(ev),
                Err(err) => e.gap("world.scene.effects", err.to_string()),
            },
        );
    }

    /// `interrupt_acts_of` for an actor of an open scene.
    pub(in super::super) fn interrupt_in_scene(
        &mut self,
        a: ActorId,
        run: &mut SceneRun,
        at: Instant,
    ) {
        if self.going_acts(a).is_empty() {
            return;
        }
        self.with_gear(run, |e, run| e.interrupt_acts_of(a, Some(run), at));
    }

    /// The world records of the things of a scene: those it has a copy of and those its cast has
    /// on them.
    pub(in super::super) fn gear_records(&self, s: &Scene) -> BTreeMap<ItemId, Item> {
        self.st
            .items
            .iter()
            .filter(|it| {
                s.items.contains_key(&it.id)
                    || it
                        .at
                        .holder_actor()
                        .is_some_and(|a| s.actors.contains_key(&a))
            })
            .map(|it| (it.id, it.clone()))
            .collect()
    }

    /// Carries what changed in the records since `before` into the scene: where a thing is (holder,
    /// slot, worn, hands), its state, the water in it and its mass. Only a changed field is written (the
    /// state and the water go together): the links keep changes of their own in the scene copy (a thing
    /// drawn, lit or stowed there) that the record does not know. Such a change of where a thing is ends
    /// when an act moves the thing (`moved`), also to where its record had it all along. A thing whose
    /// record is gone, or that went to somebody or somewhere outside the scene, leaves it; one that came
    /// to the cast enters it, unless it was used up in the scene.
    pub(in super::super) fn refresh_gear(
        &self,
        s: &mut Scene,
        before: &BTreeMap<ItemId, Item>,
        moved: &BTreeSet<ItemId>,
    ) {
        let after = self.gear_records(s);
        let ids: BTreeSet<ItemId> = before.keys().chain(after.keys()).copied().collect();
        let mut to_hand: Vec<(ActorId, ItemId)> = Vec::new();
        for i in ids {
            // Used up in the scene, though its record stands until the close: it does not come back.
            if s.consumed.contains(&i) {
                continue;
            }
            let was = before.get(&i);
            let now = after.get(&i);
            let taken_back = moved.contains(&i) && now.is_some_and(|it| !copy_in_step(s, it));
            if taken_back || was.map(|it| &it.at) != now.map(|it| &it.at) {
                // Out of whatever hand had it; a draw or stow under way is void.
                for a in s.actors.values_mut() {
                    for h in a.hands.iter_mut().filter(|h| **h == Some(i)) {
                        *h = None;
                    }
                }
                s.touch.hand.remove(&i);
                s.touch.origin.remove(&i);
                match now.map(|it| (it, &it.at)) {
                    Some((it, ItemAt::Person { slot, holder }))
                        if s.actors.contains_key(holder) =>
                    {
                        let x = s
                            .items
                            .entry(i)
                            .or_insert_with(|| scene_item(it, *holder, *slot));
                        x.holder = Some(*holder);
                        x.slot = Some(*slot);
                        x.worn = *slot == PersonSlot::Worn;
                        x.at = None;
                        if *slot == PersonSlot::Hand {
                            to_hand.push((*holder, i));
                        }
                    }
                    Some((_, ItemAt::Place { holder, pos, .. })) if *holder == s.place => {
                        // An act names the place, not the point: the thing lies where the one who
                        // had it stands.
                        let feet = s
                            .items
                            .get(&i)
                            .and_then(|x| x.holder)
                            .and_then(|h| s.pos(h));
                        if let Some(x) = s.items.get_mut(&i) {
                            x.holder = None;
                            x.slot = None;
                            x.worn = false;
                            x.at = pos.or(feet).or(x.at);
                        }
                    }
                    _ => {
                        s.items.remove(&i);
                    }
                }
            }
            let (Some(was), Some(now), Some(x)) = (was, now, s.items.get_mut(&i)) else {
                continue;
            };
            if was.state != now.state || was.soak != now.soak {
                x.state = now.state;
                x.wet = now.state == ItemState::Wet;
                x.soak_kg = if x.wet { now.soak } else { None };
            }
            if was.mass_kg != now.mass_kg {
                x.mass_kg = now.mass_kg;
            }
        }
        // After every hand is emptied of what left it: a swap finds the hands free.
        for (a, i) in to_hand {
            let grips = s.items.get(&i).map_or(1, |x| usize::from(x.grips.max(1)));
            if let Some(x) = s.actors.get_mut(&a) {
                for h in x.hands.iter_mut().filter(|h| h.is_none()).take(grips) {
                    *h = Some(i);
                }
            }
        }
    }

    /// Ties between the persons of a scene from the world tie book: (closeness, trust).
    pub(in super::super) fn load_ties(&self, s: &mut Scene, now: Instant) {
        let ids: Vec<PersonId> = s.actors.keys().filter_map(|a| a.person()).collect();
        let cfg = &self.or.mind.ties;
        for a in &ids {
            let day_min = self.st.clock_of(*a).local(now).day_minutes;
            let mut row = BTreeMap::new();
            for b in &ids {
                if a == b || self.st.ties.get(*a, *b).is_none() {
                    continue;
                }
                let m = now.minute().0;
                let nb = we_mind::person::ties::NoBases;
                let close = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Close,
                    m,
                    &nb,
                    day_min,
                    cfg,
                );
                let trust = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Trust,
                    m,
                    &nb,
                    day_min,
                    cfg,
                );
                row.insert(ActorId::Person(*b), (close, trust));
            }
            if let Some(x) = s.actors.get_mut(&ActorId::Person(*a)) {
                for (k, v) in row {
                    x.ties.insert(k, v);
                }
            }
        }
    }

    /// Runs every scene moment that is due and decided. Returns whether anything happened.
    pub(crate) fn run_scenes(&mut self) -> Result<bool, EngineError> {
        let mut progress = false;
        let ids: Vec<SceneId> = self.scenes.keys().copied().collect();
        for id in ids {
            // Bounded: a scene cannot resolve more moments than its cap in one pass.
            for _ in 0..=u32::from(u16::MAX) {
                let now = self.st.now;
                // Before the inputs of a due moment: the environment of its minute, the speeds of
                // the cast in it and the world arrivals at the door (w3 3.6.1, 3.14).
                if let Some(mut r) = self.scenes.remove(&id) {
                    let due = !r.ready && r.next_time() <= now;
                    if due {
                        let (site, water, at) = (r.site, r.water, r.next_time());
                        let mut c = std::mem::take(&mut r.envc);
                        self.refresh_env(&mut r.scene, site, water, &mut c, at);
                        r.envc = c;
                        self.cast_to_moment(&mut r, at);
                        self.load_speeds(&mut r.scene, site, at);
                    }
                    self.scenes.insert(id, r);
                    if due {
                        self.arrivals(id);
                    }
                }
                let Some(run) = self.scenes.get_mut(&id) else {
                    break;
                };
                if run.next_time() > now {
                    break;
                }
                let mut made_ready = None;
                if !run.ready {
                    let reg = self.links;
                    let at = run.next_time();
                    let logged = run.scene.events.len();
                    let mut percepts = BTreeMap::new();
                    // The perceive point runs only after a clean before_inputs (w2 3.1).
                    let r = reg
                        .before_inputs(&mut run.scene)
                        .and_then(|()| reg.perceive(&mut run.scene, &mut percepts));
                    run.percepts = percepts;
                    run.ready = true;
                    made_ready = Some(run.scene.moment);
                    progress = true;
                    let new_events = run.scene.events.get(logged..).unwrap_or_default();
                    let woken = woken(new_events, |a| waking_cause(run.percepts.get(&a)));
                    if let Err(e) = r {
                        // The moment never reaches its inputs: the scene fails (w2 3.1).
                        self.fail_scene(id, &e)?;
                        break;
                    }
                    // Who woke decides in this moment, so his body is awake before he does.
                    self.wake_before_inputs(id, &woken, at);
                }
                if !self.scene_decided(id) {
                    // The moment waits: its ready pass has no other row, and replay must run it
                    // before the inputs that follow.
                    if let Some(i) = made_ready {
                        self.emit(WorldEvent::MomentReady { scene: id, i });
                    }
                    break;
                }
                self.resolve_moment(id)?;
                progress = true;
            }
        }
        Ok(progress)
    }

    /// External controllers of the cast that still owe a decision for the current moment.
    pub(crate) fn scene_decided(&self, id: SceneId) -> bool {
        let Some(run) = self.scenes.get(&id) else {
            return true;
        };
        self.sessions.values().all(|s| {
            let in_scene = self
                .st
                .people
                .get(s.person)
                .is_some_and(|p| p.scene_held == Some(id));
            let able = run
                .scene
                .actors
                .get(&ActorId::Person(s.person))
                .is_some_and(|a| a.able());
            !in_scene || !able || s.autopilot || s.died || s.pending.is_some()
        })
    }
}
