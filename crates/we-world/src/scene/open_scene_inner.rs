use super::*;

impl<S: EventStore> Engine<S> {
    pub(crate) fn open_scene_inner(
        &mut self,
        spec: SceneSpec,
        auto: Option<String>,
    ) -> Result<SceneId, SceneError> {
        let now = self.st.now;
        if spec.start < now {
            return Err(SceneError::StartBeforeClock);
        }
        if spec.cast.is_empty() {
            return Err(SceneError::Spec("empty cast".into()));
        }
        if !(spec.step_seconds() > 0.0) {
            return Err(SceneError::Spec("step must be positive".into()));
        }
        let mut site: Option<SiteId> = None;
        for c in &spec.cast {
            let pid = c
                .actor
                .person()
                .ok_or_else(|| SceneError::Spec("only persons can be cast".into()))?;
            let p = self
                .st
                .people
                .get(pid)
                .ok_or_else(|| SceneError::Spec(format!("unknown person {pid:?}")))?;
            if !p.core.alive || p.body.is_none() {
                return Err(SceneError::Spec(format!("{pid:?} cannot act")));
            }
            if p.scene_held.is_some() {
                return Err(SceneError::Held(c.actor));
            }
            match site {
                None => site = Some(p.core.site),
                Some(s) if s != p.core.site => {
                    return Err(SceneError::Spec("cast is at different sites".into()))
                }
                _ => {}
            }
        }
        let site = site.ok_or_else(|| SceneError::Spec("empty cast".into()))?;
        let spec = self.with_world_sides(spec);
        let (place_kind, light, medium, indoors, area, tags) = {
            let g = self
                .graphs
                .get(&site)
                .ok_or(SceneError::NoPlace(spec.place))?;
            let p = g.place(spec.place).ok_or(SceneError::NoPlace(spec.place))?;
            (p.kind, p.light, p.medium, p.is_indoors(), p.area_m2, p.tags.clone())
        };
        let side_m = match stage::arena_side(area) {
            Some(s) => s,
            None => {
                // w3 3.2 step 5: no area, no arena; a fight is impossible.
                self.gap("arena", format!("place has no area: {:?}", spec.place));
                if matches!(spec.kind, SceneKind::Fight) {
                    self.gap("fight", "no arena");
                    return Err(SceneError::Spec("fight: no arena".into()));
                }
                stage::frame_side(spec.cast.len())
            }
        };
        // Whoever cannot be read is refused before any body is stepped.
        let persons: Vec<PersonId> = spec.cast.iter().filter_map(|c| c.actor.person()).collect();
        for pid in &persons {
            self.load_actor(*pid, we_core::geo::Xy { x: 0.0, y: 0.0 }, spec.start)?;
        }
        for pid in &persons {
            self.catch_up(*pid, now);
        }
        // A body can die on the way to this minute. That death stands (it is logged, and replay
        // steps the same bodies), so the next open is planned without him; the dead are not cast.
        if let Some(pid) = persons.iter().find(|p| !self.person_lives(**p)) {
            return Err(SceneError::Spec(format!("{pid:?} died before the scene")));
        }
        // The scene gives a prisoner back the clock of its end, so the custody before it goes by now.
        for pid in &persons {
            we_sim::law::pass_custody(&mut self.st, *pid, now);
        }
        let id: SceneId = self.st.ids.alloc();
        let mut s = Scene::new(
            self.seed,
            spec.key.as_str(),
            spec.kind,
            spec.place,
            spec.start,
            spec.step_seconds(),
            side_m,
        );
        // The weight, the air and the sunlight of this planet. A bare world has no planet model and
        // keeps the values of `Scene::new`.
        if let Some(m) = self.or.model.as_ref() {
            s.gravity = m.conditions.gravity_g * we_core::units::G0;
            s.o2_bar = Some(m.conditions.o2_bar);
            s.air_bar = Some(m.conditions.pressure_bar);
            s.sun_w_m2 = m.sky.mean_flux_w_m2();
        }
        s.config.rules = self.or.judge.rules;
        s.place_kind = Some(place_kind);
        s.light = light;
        s.indoors = indoors;
        s.site = Some(site);
        s.tech = self
            .st
            .sites
            .get(site)
            .map(|x| x.tech)
            .unwrap_or(self.spec.tech);
        s.place_tags = tags.iter().map(|t| t.as_str().to_string()).collect();
        if let Some(lt) = spec
            .cast
            .first()
            .and_then(|c| c.actor.person())
            .map(|pid| self.st.clock_of(pid).local(now))
        {
            s.local_min = Some(f64::from(lt.to_std()));
        }
        // The environment of the place (w3 3.6.1, 3.16), then seating by sight in it (w3 3.3).
        let mut envc = crate::upkeep::EnvCache::default();
        let water = medium == PlaceMedium::Water;
        self.refresh_env(&mut s, site, water, &mut envc, now);
        let placed = self.seat_cast(&spec, s.env.as_ref(), side_m);
        let mut species_gaps: Vec<Gap> = Vec::new();
        for c in &spec.cast {
            let Some(pid) = c.actor.person() else {
                continue;
            };
            let (pos, face) = placed.get(&c.actor).copied().unwrap_or((
                we_core::geo::Xy {
                    x: side_m / 2.0,
                    y: side_m / 2.0,
                },
                0.0,
            ));
            let (mut a, gap) = self.load_actor(pid, pos, spec.start)?;
            species_gaps.extend(gap);
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        self.report_gaps(species_gaps);
        self.load_speeds(&mut s, site, now);
        self.load_ties(&mut s, now);
        we_links::population::load_sleep(&mut s, &self.st);
        let started = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_start(&mut s, &mut w)
        };
        let mut diag_logged = 0;
        self.log_link_gaps(&s, &mut diag_logged);
        started.map_err(|e| SceneError::Link(format!("{e:?}")))?;
        let fight_opened = spec.kind == SceneKind::Fight && we_links::fight::open_fight(&mut s);
        let cast: Vec<ActorId> = spec.cast.iter().map(|c| c.actor).collect();
        // Who is already at the place and not cast is known to the scene (not a visitor).
        let world_seen: BTreeSet<ActorId> = self
            .st
            .people
            .iter()
            .map(|(pid, _)| ActorId::Person(pid))
            .filter(|a| !cast.contains(a))
            .filter(|a| self.st.whereabouts.place_of(*a) == Some(spec.place))
            .collect();
        self.st.scenes.insert(
            id,
            SceneSlot {
                site,
                cast: cast.clone(),
                data: serde_json::Value::Null,
            },
        );
        for a in &cast {
            if let Some(p) = a.person().and_then(|pid| self.st.people.get_mut(pid)) {
                p.scene_held = Some(id);
            }
        }
        self.emit(WorldEvent::SceneOpened {
            scene: id,
            key: spec.key.as_str().to_string(),
            kind: spec.kind,
            site,
            place: spec.place,
            cast: cast.clone(),
            auto: auto.clone(),
        });
        for a in &cast {
            if let Some(x) = s.actors.get(a) {
                if let Some(p) = x.pos {
                    let facing_deg = x.facing.deg();
                    self.emit(WorldEvent::ActorSeated {
                        scene: id,
                        actor: *a,
                        x: p.x,
                        y: p.y,
                        facing_deg,
                    });
                }
            }
        }
        self.scenes.insert(
            id,
            SceneRun {
                id,
                spec,
                site,
                auto,
                scene: s,
                percepts: BTreeMap::new(),
                ready: false,
                idle: 0,
                codes: Vec::new(),
                fight_opened,
                spoke_last: Vec::new(),
                said_now: Vec::new(),
                said_moment: 0,
                water,
                still_run: 0,
                beat: None,
                log: Vec::new(),
                envc,
                visitors: BTreeSet::new(),
                world_seen,
                at_door: BTreeMap::new(),
                busy: BTreeMap::new(),
                asked: BTreeMap::new(),
                greet: BTreeSet::new(),
                called: BTreeSet::new(),
                fight_hits: 0,
                quarry_unseen: 0,
                diag_logged,
                amb: Ambient::default(),
            },
        );
        Ok(id)
    }

    /// Admits a person to an open scene (w3 8.8): through the door when the place has one, else
    /// at the arena edge. The newcomer acts from the next moment. A refused admission changes
    /// nothing: only an admission is logged, so replay could not repeat anything else.
    pub fn admit(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        let actor = ActorId::Person(who);
        let p = self
            .st
            .people
            .get(who)
            .ok_or_else(|| SceneError::Spec(format!("unknown person {who:?}")))?;
        if !p.core.alive || p.body.is_none() {
            return Err(SceneError::Spec(format!("{who:?} cannot act")));
        }
        if p.scene_held.is_some() {
            return Err(SceneError::Held(actor));
        }
        let run = self.scenes.get(&id).ok_or(SceneError::Unknown)?;
        if p.core.site != run.site {
            return Err(SceneError::Spec("the person is at another site".into()));
        }
        let door = run.scene.door_xy.is_some();
        let side = run.scene.side_m;
        let door_at = run.scene.door_xy.unwrap_or(we_core::geo::Xy {
            x: side / 2.0,
            y: 0.0,
        });
        // w3 8.4 (3): an arrival takes the door point, or the next free point along its wall.
        let taken: Vec<we_core::geo::Xy> =
            run.scene.actors.values().filter_map(|x| x.pos).collect();
        let pos = stage::wall_spot(door_at, &taken, side);
        let now = self.st.now;
        let next = run.next_time();
        let first = next.max(now);
        // Refused before his body is stepped: a refused call is not logged.
        self.load_actor(who, pos, first)?;
        // He comes in with the body of now, but never past the start of the next moment.
        self.catch_up_newcomer(who, now.min(next))?;
        let (mut a, gap) = self.load_actor(who, pos, first)?;
        self.report_gaps(gap);
        a.facing = we_core::units::Compass::new(stage::facing(
            pos,
            we_core::geo::Xy {
                x: side / 2.0,
                y: side / 2.0,
            },
        ));
        let Some(run) = self.scenes.get_mut(&id) else {
            return Err(SceneError::Unknown);
        };
        run.scene.actors.insert(actor, a);
        let site = run.site;
        let mut sc = std::mem::replace(
            &mut run.scene,
            Scene::new(self.seed, "", SceneKind::Daily, PlaceId(0), now, 1.0, 1.0),
        );
        self.load_gear(&mut sc, actor);
        self.load_speeds(&mut sc, site, now);
        self.load_ties(&mut sc, now);
        we_links::society::load_kin(&mut sc, &self.st);
        we_links::population::load_sleep(&mut sc, &self.st);
        // What the scene start notes of each cast member, by the same functions of the links: needs
        // into pain, the wounds he brings, the bonds of a captive.
        we_links::body::join(&mut sc, actor);
        we_links::society::join(&mut sc, &self.link, actor);
        let Some(run) = self.scenes.get_mut(&id) else {
            return Err(SceneError::Unknown);
        };
        run.scene = sc;
        let place = run.spec.place;
        if let Some(slot) = self.st.scenes.get_mut(id) {
            slot.cast.push(actor);
        }
        we_sim::law::pass_custody(&mut self.st, who, now);
        if let Some(p) = self.st.people.get_mut(who) {
            p.scene_held = Some(id);
        }
        crate::engine::put(&mut self.st, actor, place);
        self.emit(WorldEvent::ActorAdmitted {
            scene: id,
            actor,
            door,
        });
        Ok(())
    }

    /// The cast at the start of a due moment: bodies still behind it (the scene starts later than it
    /// was opened, or somebody came in between two moments) live up to it before the moment touches
    /// them, and the scene copies follow. They live the time as the daily tick would have them live it
    /// (`we_sim::daily::live_to`); only a body that is in the water of a water scene already spends it
    /// there. A death on the way is recorded by the moment itself, with the cause of the body.
    pub(super) fn cast_to_moment(&mut self, run: &mut SceneRun, at: Instant) {
        let late: Vec<PersonId> = run
            .scene
            .present()
            .into_iter()
            .filter_map(|a| a.person())
            .filter(|p| {
                let x = self.st.people.get(*p);
                x.is_some_and(|x| x.core.alive && x.body.is_some() && x.cursor < at)
            })
            .collect();
        if late.is_empty() {
            return;
        }
        let outside = self.outside_of_bodies(run, at);
        for pid in late {
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            if let Some(b) = body.filter(|b| run.water && b.water.in_water) {
                let ctx = self.st.step_ctx(pid, at);
                let env = body_env_in(&run.scene, b, || outside.clone());
                if let Some(p) = self.st.people.get_mut(pid) {
                    // The body's own events of this time are not told, as those of the daily tick
                    // are not.
                    catch_up_body(p, at, &env, &ctx, &self.or.body, &mut Vec::new());
                }
            } else {
                let (evs, _) = we_sim::daily::live_to(&mut self.st, &self.or, pid, at);
                self.log_sim(evs);
            }
            let a = ActorId::Person(pid);
            let fights = run.scene.fight.as_ref().is_some_and(|f| f.sides.contains_key(&a));
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            if let (Some(b), Some(x)) = (body, run.scene.actors.get_mut(&a)) {
                follow_body(x, b, !fights || run.water);
            }
        }
        we_links::population::load_sleep(&mut run.scene, &self.st);
        self.sync_fight_sheets(run, at);
    }

    /// A person the fight killed (`FightStatus::Dead`: a choke, a shock death) dies in his world body
    /// too, by the cause the fight told; a body that is dead already keeps its own cause. A cause the
    /// fight cannot give a body (`body_death`) is a gap.
    pub(super) fn fight_deaths(&mut self, run: &SceneRun, told: &BTreeMap<ActorId, String>) {
        let Some(f) = run.scene.fight.as_ref() else {
            return;
        };
        for (a, cause) in told {
            if !f.has_status(*a, we_contracts::scales::FightStatus::Dead) {
                continue;
            }
            let Some(b) = a
                .person()
                .and_then(|p| self.st.people.get_mut(p))
                .and_then(|p| p.body.as_mut())
                .filter(|b| b.vit.alive)
            else {
                continue;
            };
            match body_death(cause, !b.wounds.is_empty()) {
                Some(c) => {
                    b.die_from_fight(c, &mut Vec::new());
                }
                None => self.gap("world.scene.body_death", format!("{a} {cause}")),
            }
        }
    }

    /// Steps the body of a person of the cast of a scene that opens to `now`, where it otherwise stands
    /// at its last daily step, with the sleep, needs and drink of that minute.
    pub(crate) fn catch_up(&mut self, pid: PersonId, now: Instant) {
        let evs = we_sim::daily::catch_up_person(&mut self.st, &self.or, pid, now);
        self.log_sim(evs);
    }

    /// `catch_up` for a person to be admitted. One whose body does not live to `now` is refused and
    /// left as he was, at his last daily step, with nothing logged (see `admit`): the world layer
    /// goes on with him as with anybody outside a scene.
    pub(super) fn catch_up_newcomer(&mut self, pid: PersonId, now: Instant) -> Result<(), SceneError> {
        let before = self
            .st
            .people
            .get(pid)
            .cloned()
            .ok_or_else(|| SceneError::Spec(format!("unknown person {pid:?}")))?;
        let gaps = self.st.gaps.clone();
        let evs = we_sim::daily::catch_up_person(&mut self.st, &self.or, pid, now);
        if self.person_lives(pid) {
            self.log_sim(evs);
            return Ok(());
        }
        self.st.people.insert(pid, before);
        self.st.gaps = gaps;
        Err(SceneError::Spec(format!("{pid:?} does not live to this minute")))
    }

    pub(super) fn person_lives(&self, pid: PersonId) -> bool {
        self.st.people.get(pid).is_some_and(|p| p.core.alive)
    }

    /// A scene actor at `pos` read from the world person (w3 3.2, `population::actor_of`), for the cast
    /// at the open and for a newcomer alike: the body as it stands now, the fear at `first`, his first
    /// moment in the scene. Facing, side and group are the caller's.
    /// A person without a body, or whose skills cannot be read, is refused. A species the biosphere does
    /// not list comes back as the gap `world.dispatch.species`: the caller reports it once nothing refuses
    /// the person any more.
    pub(super) fn load_actor(
        &self,
        pid: PersonId,
        pos: we_core::geo::Xy,
        first: Instant,
    ) -> Result<(SceneActor, Option<Gap>), SceneError> {
        we_links::population::actor_of(&self.st, &self.or, pid, pos, first)
            .map_err(SceneError::Actor)
    }

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his hands in order. Items already in the scene keep their scene state. One used up in an
    /// open scene, this one or another, stays gone: the world hears of it only at the close. A thing
    /// dropped by him or wrested from him in an open scene, this one or another, is not his to bring,
    /// though the record still names him (`moved_copy`, DECISIONS.md 28).
    pub(crate) fn load_gear(&self, s: &mut Scene, actor: ActorId) {
        for it in self.st.items.on(actor) {
            let ItemAt::Person { slot, .. } = it.at else {
                continue;
            };
            // `s` is out of `self.scenes` while it loads, so it is asked first.
            if s.consumed.contains(&it.id)
                || self.scenes.values().any(|run| run.scene.consumed.contains(&it.id))
                || s.items.get(&it.id).is_some_and(|x| x.holder != Some(actor))
                || self.moved_copy(it, None).is_some()
            {
                continue;
            }
            s.items
                .entry(it.id)
                .or_insert_with(|| scene_item(it, actor, slot));
            if slot == PersonSlot::Hand {
                if let Some(a) = s.actors.get_mut(&actor) {
                    if a.hands.contains(&Some(it.id)) {
                        continue;
                    }
                    if let Some(h) = a.hands.iter_mut().find(|h| h.is_none()) {
                        *h = Some(it.id);
                    }
                }
            }
        }
    }

    /// Is it the body that keeps `a` where he is (DECISIONS.md 54): legs that carry nobody, a speed
    /// capacity of 0 (a leg wound of severity 5, a tourniquet on a leg)? The place has no say in it: the
    /// speed of a sound non-swimmer in deep water is 0 too (`SceneActor.walk_ms`), and he may leave.
    /// Without a body nothing is known to hold him.
    pub(crate) fn cannot_walk(&self, a: ActorId, at: Instant) -> bool {
        a.person().is_some_and(|pid| {
            let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
            body.is_some_and(|b| b.caps(&self.st.step_ctx(pid, at), &self.or.body).speed <= 0.0)
        })
    }
}
