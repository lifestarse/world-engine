//! Opens scenes, also automatically, and admits newcomers: loads each person with body, gear, speeds and ties.

use super::*;
use we_contracts::keys::ControllerId;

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
        // The world casts whom it finds at the place at this very instant, also who only walks through it.
        let mut spec = spec;
        if auto.is_some() {
            let place = spec.place;
            let there = |c: &CastRole| {
                let p = c.actor.person();
                p.is_none_or(|p| we_sim::agents::where_at(&self.st, p, now) == Some(place))
            };
            let led_by = |c: &&CastRole| c.tier == CastTier::Lead && !there(c);
            if let Some(c) = spec.cast.iter().find(led_by) {
                return Err(SceneError::Spec(format!(
                    "{:?} is not at the place",
                    c.actor
                )));
            }
            spec.cast.retain(there);
        }
        if spec.cast.is_empty() {
            return Err(SceneError::Spec("empty cast".into()));
        }
        if !(spec.step_seconds() > 0.0) {
            return Err(SceneError::Spec("step must be positive".into()));
        }
        let mut site: Option<SiteId> = None;
        for c in &spec.cast {
            // The animals of the cast are looked up once the place is known.
            let Some(pid) = c.actor.person() else {
                continue;
            };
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
            if p.on_road() {
                return Err(SceneError::Spec(format!("{pid:?} is on the road")));
            }
            match site {
                None => site = Some(p.core.site),
                Some(s) if s != p.core.site => {
                    return Err(SceneError::Spec("cast is at different sites".into()))
                }
                _ => {}
            }
        }
        let site = site.ok_or_else(|| SceneError::Spec("no person in the cast".into()))?;
        self.read_wild_at(site, spec.place);
        let mut beasts: Vec<Met> = Vec::new();
        for c in &spec.cast {
            let ActorId::Creature(b) = c.actor else {
                continue;
            };
            if self
                .scenes
                .values()
                .any(|r| r.scene.actors.contains_key(&c.actor))
            {
                return Err(SceneError::Held(c.actor));
            }
            let met = self.beast_here(site, spec.place, b);
            beasts.push(met.ok_or_else(|| SceneError::Spec(format!("{b:?} is not at the place")))?);
        }
        // In a fight the world opens itself, who has no side stands by: he is nobody's enemy until he strikes or is struck.
        let spec = if auto.is_some() && spec.cast.iter().any(|c| c.side.is_some()) {
            spec
        } else {
            self.with_world_sides(spec)
        };
        let (place_kind, light, medium, indoors, area, tags) = {
            let g = self
                .graphs
                .get(&site)
                .ok_or(SceneError::NoPlace(spec.place))?;
            let p = g.place(spec.place).ok_or(SceneError::NoPlace(spec.place))?;
            (
                p.kind,
                p.light,
                p.medium,
                p.is_indoors(),
                p.area_m2,
                p.tags.clone(),
            )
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
            self.dress_for_scene(*pid, now);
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
        // The weight and the air of this place (`WorldOracles::place`). Where the planet is known
        // and the pressure of the hour is not, the air is unknown: the links say so when they need it.
        let bare = self.or.bare;
        let place_air = self
            .st
            .sites
            .get(site)
            .and_then(|x| self.or.place(&self.st, x.lat, x.lon, now));
        let sea = self
            .or
            .model
            .as_ref()
            .map_or(bare.physics, |m| m.conditions.sea_level());
        let mut s = Scene::new(
            self.seed,
            spec.key.as_str(),
            spec.kind,
            spec.place,
            spec.start,
            spec.step_seconds(),
            side_m,
            &place_air.unwrap_or(sea),
        );
        if place_air.is_none() {
            (s.o2_bar, s.air_bar) = (None, None);
        }
        s.told = self.or.told.clone();
        s.config.rules = self.or.judge.rules;
        s.config.rumor = self.or.cfg.rumor.clone();
        s.place_kind = Some(place_kind);
        s.light = light;
        s.indoors = indoors;
        s.site = Some(site);
        s.tech = self
            .st
            .sites
            .get(site)
            .map(|x| x.tech)
            .unwrap_or(self.spec.tier());
        s.place_tags = tags.iter().map(|t| t.as_str().to_string()).collect();
        if let Some(g) = self.graphs.get(&site) {
            s.space.door_to = g.way_off(spec.place);
            s.space.exits = g.exits_from(spec.place, side_m);
        }
        self.room_to_world(&mut s, site);
        s.meal_time = (spec.cast.first().and_then(|c| c.actor.person()))
            .is_some_and(|pid| we_sim::lacks::meal_time(&self.st, &self.or, pid, now));
        // The environment of the place (w3 3.6.1, 3.16), then seating by sight in it (w3 3.3).
        let mut envc = crate::upkeep::EnvCache::default();
        let water = medium == PlaceMedium::Water;
        self.refresh_env(&mut s, site, water, &mut envc, now);
        let placed = self.seat_cast(&spec, s.env.as_ref(), side_m);
        let mut species_gaps: Vec<Gap> = Vec::new();
        for c in &spec.cast {
            let (pos, face) = placed.get(&c.actor).copied().unwrap_or((
                we_core::geo::Xy {
                    x: side_m / 2.0,
                    y: side_m / 2.0,
                },
                0.0,
            ));
            let mut a = match c.actor.person() {
                Some(pid) => {
                    let (a, gap) = self.load_actor(pid, pos, spec.start)?;
                    species_gaps.extend(gap);
                    a
                }
                None => {
                    let Some(m) = beasts.iter().find(|m| m.actor() == c.actor) else {
                        continue;
                    };
                    self.load_beast(&s, site, m, pos)?
                }
            };
            a.facing = c.face_deg.unwrap_or(we_core::units::Compass::new(face));
            a.side = c.side;
            a.group = c.group;
            s.actors.insert(c.actor, a);
            self.load_gear(&mut s, c.actor);
        }
        // The animals about the place are there too, on nobody's side.
        let room = AUTO_CAST_MAX.saturating_sub(s.actors.len());
        let about: Vec<Met> = self
            .beasts_at(site, spec.place)
            .into_iter()
            .filter(|m| !s.actors.contains_key(&m.actor()))
            .take(room)
            .collect();
        for m in about {
            let pos = self.beast_spot(&s, &m, false);
            let a = self.load_beast(&s, site, &m, pos)?;
            s.actors.insert(m.actor(), a);
            beasts.push(m);
        }
        self.report_gaps(species_gaps);
        self.load_speeds(&mut s, site, now);
        self.load_ties(&mut s, now);
        we_links::population::load_known(&mut s, &self.st, now);
        we_links::population::load_sleep(&mut s, &self.st);
        // The links let each of the cast join, and set up the sides after all of them (`social::start`).
        let started = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_start(&mut s, &mut w)
        };
        let mut diag_logged = 0;
        self.log_link_gaps(&s, &mut diag_logged);
        started.map_err(|e| SceneError::Link(format!("{e:?}")))?;
        let fight_opened = spec.kind == SceneKind::Fight && we_links::fight::open_fight(&mut s);
        let mut cast: Vec<ActorId> = spec.cast.iter().map(|c| c.actor).collect();
        // Nothing refuses the scene any more: its cast is at its place. A refused open moves nobody.
        let mut bound: BTreeMap<ActorId, PlaceId> = BTreeMap::new();
        for a in cast.iter().filter(|a| a.person().is_some()) {
            if let Some(to) = self.break_way(*a) {
                bound.insert(*a, to);
            }
            crate::engine::place_now(&mut self.st, *a, spec.place);
        }
        for m in &beasts {
            self.bring_beast(site, spec.place, m);
            if !cast.contains(&m.actor()) {
                cast.push(m.actor());
            }
        }
        // Who is already at the place and not cast is known to the scene (not a visitor).
        let world_seen: BTreeSet<ActorId> = self
            .st
            .people
            .iter()
            .map(|(pid, _)| ActorId::Person(pid))
            .filter(|a| !cast.contains(a))
            .filter(|a| self.st.whereabouts.place_at(*a, now) == Some(spec.place))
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
                p.held_since = Some(now);
            }
        }
        // Who is at a long act goes on with it in the scene.
        let busy = cast.iter().filter_map(|a| Some((*a, self.at_work(*a)?)));
        let busy: BTreeMap<ActorId, String> = busy.collect();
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
                water,
                still_run: 0,
                beat: None,
                log: Vec::new(),
                envc,
                visitors: BTreeSet::new(),
                world_seen,
                passers: Passers::default(),
                at_door: BTreeMap::new(),
                busy,
                asked: BTreeMap::new(),
                unheard: BTreeMap::new(),
                greet: BTreeSet::new(),
                called: BTreeSet::new(),
                fight_hits: 0,
                bound,
                leaving: BTreeMap::new(),
                away: BTreeMap::new(),
                after: None,
                follows: BTreeSet::new(),
                words: BTreeMap::new(),
                felt: BTreeMap::new(),
                died_at: BTreeMap::new(),
                lived: LivedMoment::default(),
                diag_logged,
                amb: Ambient::default(),
            },
        );
        Ok(id)
    }

    /// Admits a person to an open scene (w3 8.8): through the door when the place has one, else
    /// at the arena edge. The newcomer acts from the next moment. A refused admission changes
    /// nothing and is not logged, but for one: whose body does not live to this minute is refused, and his death
    /// stands (`WorldEvent::AdmissionRefused`, for the replay).
    pub fn admit(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        let lived = self.person_lives(who);
        let got = self.admit_inner(id, who);
        if got.is_err() {
            if !lived || self.person_lives(who) {
                return got;
            }
            self.emit(WorldEvent::AdmissionRefused {
                scene: id,
                person: who,
            });
        }
        self.commit_input().map_err(SceneError::Commit)?;
        got
    }

    /// `admit` without the input around it, for the admissions the world decides itself.
    pub(crate) fn admit_inner(&mut self, id: SceneId, who: PersonId) -> Result<(), SceneError> {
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
        if p.on_road() {
            return Err(SceneError::Spec(format!("{who:?} is on the road")));
        }
        let run = self.scenes.get(&id).ok_or(SceneError::Unknown)?;
        if p.core.site != run.site {
            return Err(SceneError::Spec("the person is at another site".into()));
        }
        let place = run.spec.place;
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
        let work = self.at_work(actor);
        let Some(run) = self.scenes.get_mut(&id) else {
            return Err(SceneError::Unknown);
        };
        run.busy.extend(work.map(|w| (actor, w)));
        run.scene.actors.insert(actor, a);
        self.join_scene(id, actor, now);
        we_sim::law::pass_custody(&mut self.st, who, now);
        if let Some(p) = self.st.people.get_mut(who) {
            p.scene_held = Some(id);
            p.held_since = Some(now);
        }
        let bound = self.break_way(actor);
        crate::engine::place_now(&mut self.st, actor, place);
        if let (Some(to), Some(run)) = (bound, self.scenes.get_mut(&id)) {
            run.bound.insert(actor, to);
        }
        self.emit(WorldEvent::ActorAdmitted {
            scene: id,
            actor,
            door,
        });
        Ok(())
    }

    /// \[NEW\] A scene takes in who is on his way through the place: his walk ends here, and he is free of it. Where he was
    /// going; None = he was on no way.
    fn break_way(&mut self, a: ActorId) -> Option<PlaceId> {
        let now = self.st.now;
        let w = &self.st.whereabouts;
        if !matches!(
            w.spot_at(a, now),
            Some(we_space::whereabouts::Spot::OnTheWay)
        ) {
            return None;
        }
        let to = w.bound_for(a)?;
        let pid = a.person()?;
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(pid) {
            p.plan.busy_until = p.plan.busy_until.min(now.minute().0);
        }
        self.st.schedule_wake(pid, old);
        Some(to)
    }

    /// What a newcomer, person or animal, brings into an open scene once its body stands there.
    pub(super) fn join_scene(&mut self, id: SceneId, actor: ActorId, now: Instant) {
        let Some(run) = self.scenes.get_mut(&id) else {
            return;
        };
        let site = run.site;
        let mut sc = std::mem::replace(
            &mut run.scene,
            Scene::new(
                self.seed,
                "",
                SceneKind::Daily,
                PlaceId(0),
                now,
                1.0,
                1.0,
                &self.or.bare.physics,
            ),
        );
        self.load_gear(&mut sc, actor);
        self.load_speeds(&mut sc, site, now);
        self.load_ties(&mut sc, now);
        we_links::population::load_known(&mut sc, &self.st, now);
        we_links::society::load_kin(&mut sc, &self.st);
        we_links::population::load_sleep(&mut sc, &self.st);
        // What the scene start notes of each cast member, by the same functions of the links: needs
        // into pain, the wounds he brings, the bonds of a captive, the hazards he comes from; then the
        // sides, with him among them.
        we_links::body::join(&mut sc, actor);
        we_links::society::join(&mut sc, &self.st, actor);
        we_links::hazards::join(&mut sc, actor, now);
        we_links::social::start(&mut sc, &self.st);
        if let Some(run) = self.scenes.get_mut(&id) {
            run.scene = sc;
        }
        if let Some(slot) = self.st.scenes.get_mut(id) {
            slot.cast.push(actor);
        }
    }

    /// Steps the body of a person of the cast of a scene that opens to `now`, where it otherwise stands
    /// at its last daily step, with the sleep, needs and drink of that minute.
    pub(crate) fn catch_up(&mut self, pid: PersonId, now: Instant) {
        let evs = we_sim::daily::catch_up_person(&mut self.st, &self.or, pid, now);
        self.log_sim(evs);
    }

    /// `catch_up` for a person to be admitted. One whose body does not live to `now` is refused: he died at his own
    /// minute, that death stands and is logged, as at the open of a scene.
    pub(super) fn catch_up_newcomer(
        &mut self,
        pid: PersonId,
        now: Instant,
    ) -> Result<(), SceneError> {
        self.catch_up(pid, now);
        if self.person_lives(pid) {
            self.dress_for_scene(pid, now);
            return Ok(());
        }
        Err(SceneError::Spec(format!(
            "{pid:?} does not live to this minute"
        )))
    }

    /// \[NEW\] What he comes into a scene in: the things his body wears in the air where he is. From here on he dresses by his
    /// own hands.
    fn dress_for_scene(&mut self, pid: PersonId, now: Instant) {
        let site = self.st.people.get(pid).map(|p| p.core.site);
        let here = self.here_now(pid);
        let air = site.and_then(|s| we_sim::air::air_at(&self.st, &self.or, s, here, now));
        we_sim::clothes::settle_worn(&mut self.st, pid, &air.unwrap_or_default());
    }

    pub(crate) fn person_lives(&self, pid: PersonId) -> bool {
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

    /// The doors of the scene room as the world has them: its own (outdoors there is none, the way off is
    /// open) and those of the rooms beside it, for the exits, the visitors and the building fire.
    pub(crate) fn room_to_world(&self, s: &mut Scene, site: SiteId) {
        let Some(g) = self.graphs.get(&site) else {
            return;
        };
        let open = |p: PlaceId| {
            self.st.marks.door_now(we_sim::marks::door_of(p))
                == we_contracts::scales::DoorState::Open
        };
        s.door_open = !g.indoors(s.place) || open(s.place);
        we_links::fire::acts::set_siblings(s, g.siblings_of(s.place, open));
    }

    /// The gear of a cast member from the world item registry (w3 3.13): every item he holds,
    /// wears or carries becomes a scene item with its holder and slot, and what is in his hands
    /// fills his free hands in order; what they cannot hold stays among his things. Items already in the scene keep their scene state. One used up in an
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
                || self
                    .scenes
                    .values()
                    .any(|run| run.scene.consumed.contains(&it.id))
                || s.items.get(&it.id).is_some_and(|x| x.holder != Some(actor))
                || self.moved_copy(it, None).is_some()
            {
                continue;
            }
            s.items
                .entry(it.id)
                .or_insert_with(|| scene_item(it, actor, slot, self.is_sharp(it.id), self.st.now));
            if slot == PersonSlot::Hand {
                s.take_in_hands(actor, it.id);
            }
        }
    }

    /// Automatic scene opening (w3 8.10), checked on the hour grid for Active sites: people of
    /// hostile stances at one place open a fight scene, and so do two who have a grudge that breaks out; a body in a water place opens a water scene.
    pub(crate) fn auto_scenes(&mut self) {
        let now = self.st.now;
        let mut by_place: BTreeMap<(SiteId, PlaceId), Vec<PersonId>> = BTreeMap::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.body.is_none() || p.scene_held.is_some() {
                continue;
            }
            if !self
                .st
                .sites
                .get(p.core.site)
                .is_some_and(|s| s.lod == Lod::Active)
            {
                continue;
            }
            let Some(g) = self.graphs.get(&p.core.site) else {
                continue;
            };
            // Who is only on his way through a place meets nobody there by the hour.
            let here = self.st.whereabouts.place_at(ActorId::Person(pid), now);
            let Some(here) = here.filter(|h| g.place(*h).is_some()) else {
                continue;
            };
            by_place.entry((p.core.site, here)).or_default().push(pid);
        }
        let mut plans: Vec<AutoPlan> = Vec::new();
        for ((site, place), who) in &by_place {
            let water = self
                .graphs
                .get(site)
                .and_then(|g| g.place(*place))
                .is_some_and(|p| p.medium == PlaceMedium::Water);
            if water {
                let cast = who
                    .iter()
                    .take(AUTO_CAST_MAX)
                    .map(|p| (ActorId::Person(*p), None))
                    .collect();
                plans.push((SceneKind::Water, *place, cast, "body.in_water".into()));
                continue;
            }
            // \[NEW\] A hungry beast that takes people goes for one of them.
            let hunter = self
                .beasts_at(*site, *place)
                .into_iter()
                .find(|m| m.attacks());
            if let Some((m, prey)) = hunter.and_then(|m| self.prey_of(&m, who).map(|p| (m, p))) {
                let mut cast = vec![(m.actor(), Some(1)), (ActorId::Person(prey), Some(2))];
                cast.extend(
                    who.iter()
                        .filter(|p| **p != prey)
                        .take(AUTO_CAST_MAX - 2)
                        .map(|p| (ActorId::Person(*p), None)),
                );
                plans.push((SceneKind::Fight, *place, cast, "beast.hungry".into()));
                continue;
            }
            if who.len() < 2 || who.len() > AUTO_PLACE_MAX {
                continue;
            }
            let mut pair: Option<(PersonId, PersonId)> = None;
            'outer: for (i, a) in who.iter().enumerate() {
                for b in who.iter().skip(i + 1) {
                    if we_sim::polity::stance(&self.st, *a, *b) == we_sim::polity::Stance::Enemy {
                        pair = Some((*a, *b));
                        break 'outer;
                    }
                }
            }
            // No enemies here: a grudge between two of them can break out. Nobody else takes a side in it
            // (the stance Own means the same country, and would set the whole village against one man).
            let grudge = pair.is_none();
            if grudge {
                'pairs: for (i, a) in who.iter().enumerate() {
                    for b in who.iter().skip(i + 1) {
                        pair = we_sim::contacts::quarrel(&self.st, &self.or, *a, *b, now);
                        if pair.is_some() {
                            break 'pairs;
                        }
                    }
                }
            }
            let Some((a, b)) = pair else { continue };
            // Sides: 1 = with a, 2 = with b, others unaligned.
            let mut cast = vec![(ActorId::Person(a), Some(1)), (ActorId::Person(b), Some(2))];
            for p in who
                .iter()
                .filter(|p| **p != a && **p != b)
                .take(AUTO_CAST_MAX - 2)
            {
                let side = if grudge {
                    None
                } else if we_sim::polity::stance(&self.st, a, *p) == we_sim::polity::Stance::Own {
                    Some(1)
                } else if we_sim::polity::stance(&self.st, b, *p) == we_sim::polity::Stance::Own {
                    Some(2)
                } else {
                    None
                };
                cast.push((ActorId::Person(*p), side));
            }
            let trigger = if grudge { "tie.grudge" } else { "stance.enemy" };
            plans.push((SceneKind::Fight, *place, cast, trigger.into()));
        }
        for (kind, place, cast, trigger) in plans {
            let first = cast.iter().find_map(|c| c.0.person()).map_or(0, |p| p.0);
            let Ok(key) = SceneKey::new(format!(
                "auto.{}.m{}.p{}",
                kind_code(&kind),
                now.minute().0,
                first
            )) else {
                continue;
            };
            let spec = self.auto_spec(kind, key, place, now, &cast);
            let begins = matches!(trigger.as_str(), "tie.grudge" | "beast.hungry");
            match self.open_scene_inner(spec, Some(trigger)) {
                // The first of the pair is the beast, or the one whose grudge broke out (`contacts::quarrel`).
                Ok(id) => {
                    if let (true, [a, b, ..]) = (begins, cast.as_slice()) {
                        self.note_opening(id, a.0, b.0);
                    }
                }
                Err(e) => self.gap("world.scene.auto", e.to_string()),
            }
        }
    }

    /// \[NEW\] Where the people of a scene the world opens stand in it: the first two as far apart as they saw each other
    /// (`SiteGraph::apart_m`: the mean distance of two people anywhere in the place), each of the others anywhere in it.
    /// None = where he stands is known (the seating reads it), or the area of the place is not.
    pub(crate) fn stand_in(
        &self,
        place: PlaceId,
        key: &SceneKey,
        who: &[ActorId],
    ) -> Vec<Option<we_core::geo::Xy>> {
        use we_core::geo::Xy;
        let none = vec![None; who.len()];
        let Some(g) = self.graphs.values().find(|g| g.place(place).is_some()) else {
            return none;
        };
        let side = g.place(place).and_then(|p| stage::arena_side(p.area_m2));
        let (Some(side), Some(apart)) = (side, g.apart_m(place)) else {
            return none;
        };
        let known = |a: ActorId| {
            let w = &self.st.whereabouts;
            w.place_at(a, self.st.now) == Some(place)
                && w.where_is(a)
                    .is_some_and(|w| w.place == place && w.pos.is_some())
        };
        let pair = who.len() >= 2 && !who[..2].iter().any(|a| known(*a));
        let off = apart.min(side) / 2.0;
        let rng = we_core::rng::Stream::root(self.seed).sub(("scene_stand", key.as_str()));
        let mut out: Vec<Option<Xy>> = Vec::new();
        for (i, a) in who.iter().enumerate() {
            let at = if known(*a) || who.len() < 2 {
                None
            } else if pair && i < 2 {
                Some(Xy {
                    x: side / 2.0 + if i == 0 { -off } else { off },
                    y: side / 2.0,
                })
            } else {
                // Nobody stands on another's feet: the first free point of a few draws.
                let draw = |k: u64| Xy {
                    x: side * rng.unit(("x", *a, k)),
                    y: side * rng.unit(("y", *a, k)),
                };
                let free = |p: &Xy| {
                    out.iter()
                        .flatten()
                        .all(|q: &Xy| q.dist(*p) >= stage::SEAT_MIN_M)
                };
                Some((0..8).map(draw).find(free).unwrap_or_else(|| draw(0)))
            };
            out.push(at);
        }
        out
    }

    /// The spec of a scene the world opens itself: the first of the cast lead it (both opponents of a fight).
    fn auto_spec(
        &self,
        kind: SceneKind,
        key: SceneKey,
        place: PlaceId,
        now: Instant,
        cast: &[(ActorId, Option<u64>)],
    ) -> SceneSpec {
        let leads = if kind == SceneKind::Fight { 2 } else { 1 };
        let who: Vec<ActorId> = cast.iter().map(|c| c.0).collect();
        let stand = self.stand_in(place, &key, &who);
        SceneSpec {
            key,
            kind,
            place,
            start: now,
            step: SceneSpec::default_step(kind),
            cast: cast
                .iter()
                .enumerate()
                .map(|(i, (a, side))| CastRole {
                    actor: *a,
                    tier: if i < leads {
                        CastTier::Lead
                    } else {
                        CastTier::Second
                    },
                    side: side.map(we_contracts::keys::SideId),
                    group: None,
                    at_m: stand.get(i).copied().flatten(),
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: self.cfg.scene.auto_max_moments,
            beats: Vec::new(),
        }
    }

    /// Opens the fight a violent act starts: the actor is side 1, the victim side 2, the others stand by;
    /// the act is his first move.
    pub(crate) fn start_fight(
        &mut self,
        c: ControllerId,
        person: PersonId,
        key: &str,
        victim: ActorId,
    ) -> Result<(), SceneError> {
        let now = self.st.now;
        let place = self
            .here_now(person)
            .ok_or_else(|| SceneError::Spec("nowhere".into()))?;
        let mut cast = vec![(ActorId::Person(person), Some(1)), (victim, Some(2))];
        cast.extend(
            self.st
                .people
                .iter()
                .filter(|(pid, p)| {
                    *pid != person
                        && ActorId::Person(*pid) != victim
                        && p.core.alive
                        && p.body.is_some()
                        && p.scene_held.is_none()
                        && self.st.whereabouts.place_at(ActorId::Person(*pid), now) == Some(place)
                })
                .map(|(pid, _)| (ActorId::Person(pid), None))
                .take(AUTO_CAST_MAX - 2),
        );
        let scene_key = SceneKey::new(format!("act.fight.m{}.p{}", now.minute().0, person.0))
            .map_err(|e| SceneError::Spec(e.to_string()))?;
        let spec = self.auto_spec(SceneKind::Fight, scene_key, place, now, &cast);
        let id = self.open_scene_inner(spec, Some("act.violence".into()))?;
        self.note_opening(id, ActorId::Person(person), victim);
        if let Some(s) = self.sessions.get_mut(&c) {
            s.pending = Some(crate::control::Pending {
                kind: MenuKind::Fight {
                    key: key.to_string(),
                    target: Some(victim),
                },
                say: None,
                to: None,
            });
        }
        Ok(())
    }

    /// `by` opened the fight of the scene against `on`: the law judges from it who began.
    pub(crate) fn note_opening(&mut self, id: SceneId, by: ActorId, on: ActorId) {
        if let Some(run) = self.scenes.get_mut(&id) {
            we_links::society::note_begun(&mut run.scene, by, on);
        }
    }

    /// Walk, run and swim speeds of the persons of a scene (w2 3.12 `walk_speed(view)`): the body's own
    /// (age, wounds, effort, carried gear) on the ground and in the light of the scene, in the
    /// posture he has in the scene; swimming is by his own skill in still water. Read when he enters
    /// and before the inputs of every moment, after the body tick of the last one. The fight moves
    /// him by the same mover (`SceneActor.mover`). A person without a body has no known speed.
    pub(super) fn load_speeds(&self, s: &mut Scene, site: SiteId, at: Instant) {
        use we_body::locomotion::{speed_ms, swim_speed, Gait};
        let pb = &self.or.body;
        let scene: &Scene = s;
        // One reading for the whole cast, and none for a scene with a point of its own.
        let outside = LazyCell::new(|| {
            we_sim::sky::outside_body_env_at(&self.st, &self.or, site, scene.place, at)
        });
        type Row = (
            ActorId,
            [Option<f64>; 3],
            Option<we_body::locomotion::MoverView>,
            f64,
        );
        let rows: Vec<Row> = scene
            .actors
            .iter()
            .filter_map(|(a, x)| {
                let pid = a.person()?;
                // The things the scene has weigh as the scene has them; the rest is what the world counts.
                let load_kg = scene.load_kg(&self.st, *a);
                let listed: f64 = scene
                    .items
                    .values()
                    .filter(|i| i.holder == Some(*a))
                    .map(|i| i.mass_kg + if i.wet { i.soak_kg.unwrap_or(0.0) } else { 0.0 })
                    .sum();
                let unlisted = (load_kg - listed).max(0.0);
                let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                    return Some((*a, [None; 3], None, unlisted));
                };
                let ground = ground_in(scene, *a, b, || (*outside).clone());
                let mut mover = b.mover_view(load_kg, &self.st.step_ctx(pid, at), pb);
                mover.lying = x.lying();
                let speeds = [
                    speed_ms(&mover, Gait::Walk, &ground, pb),
                    speed_ms(&mover, Gait::Run, &ground, pb),
                    swim_speed(&mover, pb),
                ];
                let mut speeds = speeds.map(|v| Some(v).filter(|v| v.is_finite()));
                // What the body of the species cannot do at his age: it walks instead of running, and
                // does not swim.
                if let Some(sp) = &x.species {
                    if !sp.card.run {
                        speeds[1] = speeds[0];
                    }
                    if !sp.card.swim {
                        speeds[2] = Some(0.0);
                    }
                }
                Some((*a, speeds, Some(mover), unlisted))
            })
            .collect();
        for (a, [walk, run, swim], mover, unlisted) in rows {
            if let Some(x) = s.actors.get_mut(&a) {
                x.walk_ms = walk;
                x.run_ms = run;
                x.swim_ms = swim;
                x.mover = mover;
                x.unlisted_kg = unlisted;
            }
        }
        self.load_exits(s, at);
    }

    /// \[NEW\] How long each person of a scene needs to get the shut door of the room open: its bolt from inside, then the
    /// leaf, by his hands (`we_space::doors::door_seconds`). Whom the door does not let out has no time (None).
    fn load_exits(&self, s: &mut Scene, at: Instant) {
        use we_contracts::scales::DoorState;
        use we_space::doors::{door_seconds, DoorVerb};
        s.space.exit_s.clear();
        let door = we_sim::marks::door_of(s.place);
        let state = self.st.marks.door_now(door);
        if !s.indoors || state == DoorState::Open {
            return;
        }
        let may = |a: ActorId, verb: &str| {
            we_sim::ports::door_result(&self.st, &self.or, a, door, verb, at).is_ok()
        };
        let rows: Vec<(ActorId, Option<f64>)> = s
            .actors
            .keys()
            .filter_map(|a| {
                let pid = a.person()?;
                let b = self.st.people.get(pid)?.body.as_ref()?;
                let fine = b.caps(&self.st.step_ctx(pid, at), &self.or.body).fine;
                let takes = |v: DoorVerb| door_seconds(v, Some(fine), false).value();
                let open = takes(DoorVerb::Open);
                let cost = if state == DoorState::Locked {
                    takes(DoorVerb::Unlock)
                        .zip(open)
                        .map(|(x, y)| x + y)
                        .filter(|_| may(*a, "unlock"))
                } else {
                    open.filter(|_| may(*a, "open"))
                };
                Some((*a, cost))
            })
            .collect();
        for (a, cost) in rows {
            s.space
                .exit_s
                .insert((a, we_links::formations::DOOR_EXIT), cost);
        }
    }

    /// Ties between the persons of a scene from the world tie book: (closeness, trust). Kin without a row
    /// have their kin base.
    pub(super) fn load_ties(&self, s: &mut Scene, now: Instant) {
        let ids: Vec<PersonId> = s.actors.keys().filter_map(|a| a.person()).collect();
        let cfg = &self.or.mind.ties;
        for a in &ids {
            let day_min = self.st.clock_of(*a).local(now).day_minutes;
            let mut row = BTreeMap::new();
            for b in &ids {
                if a == b {
                    continue;
                }
                let bases = we_sim::kin::pair_bases(&self.st, *a, *b);
                if self.st.ties.get(*a, *b).is_none() && !bases.contains_key(&(*a, *b)) {
                    continue;
                }
                let m = now.minute().0;
                let close = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Close,
                    m,
                    &bases,
                    day_min,
                    cfg,
                );
                let trust = self.st.ties.value(
                    *a,
                    *b,
                    we_mind::person::ties::TieAxis::Trust,
                    m,
                    &bases,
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
}
