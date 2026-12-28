//! Builds the full observation of a session and records the gap when a person decides in an unknown light.

use super::*;

impl<S: EventStore> Engine<S> {
    /// Builds the observation of a session and stores its menu in the session.
    pub(crate) fn build_observation(&self, s: &mut Session) -> Result<Observation, ControlError> {
        let pid = s.person;
        let me = ActorId::Person(pid);
        let p = self
            .st
            .people
            .get(pid)
            .ok_or_else(|| ControlError::Observation("no person".into()))?;
        let (_, here) = self
            .place_of(pid)
            .ok_or_else(|| ControlError::Observation("the person is nowhere".into()))?;
        let lt = self.st.clock_of(pid).local(self.st.now);
        let (date, lat) = self
            .local_date(p.core.site)
            .map_or((None, 0.0), |(d, lat)| (d.ok(), lat));
        let (season, doy, year) =
            stage::calendar_view(date.as_ref(), lat, p.literacy.is_some_and(|l| l > 0));
        let time = PerceivedTime {
            part: stage::day_part(lt.minute, lt.day_minutes),
            season,
            day_of_year: doy,
            year,
        };
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let mut names: BTreeMap<Handle, String> = BTreeMap::new();
        let mut seen: Vec<SeenEntity> = Vec::new();
        let mut drafts: Vec<Draft> = Vec::new();
        let mut numeric: BTreeMap<String, f64> = BTreeMap::new();
        let place = self
            .where_view(s, pid, here)
            .ok_or_else(|| ControlError::Observation("no place".into()))?;
        let (tick_mode, me_view, kind, fight) = match run {
            Some(run) => {
                let sc = &run.scene;
                let actor = sc.actors.get(&me);
                // Seen (w3 3.6.7 `perceived`): the viewer's percepts folded by source in order of
                // first occurrence over Sight, Touch and Hearing; the bearing is that of the
                // first percept of the best channel (Sight > Touch > Hearing), the sight level
                // the highest one.
                let mut order: Vec<PerceptSource> = Vec::new();
                let mut best: BTreeMap<PerceptSource, (u8, SightLevel, BearingKey)> =
                    BTreeMap::new();
                for q in run.percepts.get(&me).map(|v| v.as_slice()).unwrap_or(&[]) {
                    let (via, sight) = match q.level {
                        PerceptLevel::Sight(l) if l != SightLevel::None => (0u8, l),
                        PerceptLevel::Touch(_) => (1, SightLevel::None),
                        PerceptLevel::Hearing(h) if h != HearLevel::None => (2, SightLevel::None),
                        _ => continue,
                    };
                    match best.get_mut(&q.src) {
                        Some(e) => {
                            if via < e.0 {
                                e.0 = via;
                                e.2 = q.bearing;
                            }
                            e.1 = e.1.max(sight);
                        }
                        None => {
                            order.push(q.src);
                            best.insert(q.src, (via, sight, q.bearing));
                        }
                    }
                }
                // In-reach fallback (w3 3.6.7 `noticed`): in a live fight, every living enemy
                // within the viewer's reach that he does not perceive gets a touch (within arm's
                // reach) or hearing line, with no sight and the true relative bearing. Order:
                // perceived first, then fallbacks by id.
                if sc.fight_live() {
                    for (foe, touch) in crate::scene::fallback_targets(sc, me) {
                        let src = PerceptSource::Actor(foe);
                        if best.contains_key(&src) {
                            continue;
                        }
                        let bearing = crate::scene::rel_bearing(sc, me, foe);
                        order.push(src);
                        best.insert(src, (if touch { 1 } else { 2 }, SightLevel::None, bearing));
                    }
                }
                for src in order {
                    let Some(&(_, level, bearing)) = best.get(&src) else {
                        continue;
                    };
                    match src {
                        PerceptSource::Actor(a) if a != me => {
                            let distance = sc.dist(me, a).map(stage::dist_band);
                            let (who, name, kind) = match a.person() {
                                Some(op) => {
                                    let (r, n) = self.person_ref(s, pid, op);
                                    (
                                        r,
                                        if level >= SightLevel::Face { n } else { None },
                                        EntityKind::Person,
                                    )
                                }
                                None => (
                                    EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))),
                                    None,
                                    EntityKind::Beast,
                                ),
                            };
                            if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                                names.insert(*h, n.clone());
                            }
                            if let (Some(d), true) = (
                                sc.dist(me, a),
                                self.cfg.detail == ObservationDetail::Numeric,
                            ) {
                                numeric.insert(format!("dist.{}", seen.len()), d);
                            }
                            // Body signs only by eye (w3 3.6.8): a touched or heard person shows none.
                            let signs = if level > SightLevel::None {
                                self.signs_seen(a, level, sc.actors.get(&a))
                            } else {
                                Vec::new()
                            };
                            seen.push(SeenEntity {
                                who,
                                kind,
                                level,
                                bearing: Some(bearing),
                                distance,
                                signs,
                                name,
                                thing: None,
                                what: None,
                                side_sign: None,
                            });
                        }
                        PerceptSource::Item(it) => {
                            let what = sc.items.get(&it).and_then(|x| {
                                we_contracts::keys::SpecKey::new(x.spec.as_str()).ok()
                            });
                            seen.push(SeenEntity {
                                who: EntityRef::Thing(Handle(s.handle(HKey::Item(it)))),
                                kind: EntityKind::Thing,
                                level,
                                bearing: Some(bearing),
                                distance: None,
                                signs: Vec::new(),
                                name: None,
                                thing: Some(ThingClass::Item),
                                what,
                                side_sign: None,
                            });
                        }
                        _ => {}
                    }
                }
                let fight = sc.fight_live();
                if fight {
                    // Fight rows: the options of the fight itself (we-fight options), the target
                    // turned into a handle of the viewer; the nearest target first per key.
                    let mut opts = crate::scene::fight_options(sc, me);
                    opts.sort_by(|a, b| {
                        let da = a.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        let db = b.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        a.0.cmp(&b.0).then(da.total_cmp(&db)).then(a.1.cmp(&b.1))
                    });
                    let mut seen_keys: Vec<String> = Vec::new();
                    for (key, foe) in opts {
                        // One row per key: the nearest target (a menu of at most 8 rows).
                        if seen_keys.contains(&key) {
                            continue;
                        }
                        seen_keys.push(key.clone());
                        let my_side = actor.and_then(|a| a.side);
                        let (target, target_kind) = match foe {
                            Some(f) if f != me => {
                                let ally = sc
                                    .actors
                                    .get(&f)
                                    .is_some_and(|x| x.side == my_side && my_side.is_some());
                                let r = match f.person() {
                                    Some(op) => self.person_ref(s, pid, op).0,
                                    None => EntityRef::Stranger(Handle(s.handle(HKey::Actor(f)))),
                                };
                                (
                                    Some(r),
                                    if ally {
                                        TargetKind::AllyUp
                                    } else {
                                        TargetKind::Enemy
                                    },
                                )
                            }
                            _ => (None, TargetKind::None),
                        };
                        drafts.push(Draft {
                            verb: key.clone(),
                            class: move_class(false, Some(&key), None),
                            target,
                            target_kind,
                            cost: CostClass::Moments,
                            urgent: false,
                            kind: MenuKind::Fight {
                                key: key.clone(),
                                target: foe.filter(|f| *f != me),
                            },
                        });
                    }
                }
                for o in self.links.offers(sc, me) {
                    let verb = crate::scene::kind_code(&o.action);
                    let (target, target_kind) = match &o.target {
                        Target::Actor(a) if *a != me => match a.person() {
                            Some(op) => (Some(self.person_ref(s, pid, op).0), TargetKind::Person),
                            None => (
                                Some(EntityRef::Stranger(Handle(s.handle(HKey::Actor(*a))))),
                                TargetKind::Person,
                            ),
                        },
                        Target::Item(it) => (
                            Some(EntityRef::Thing(Handle(s.handle(HKey::Item(*it))))),
                            TargetKind::Item,
                        ),
                        Target::Place(pl) => (
                            Some(EntityRef::Place(Handle(s.handle(HKey::Place(*pl))))),
                            TargetKind::Place,
                        ),
                        Target::Myself | Target::Actor(_) => {
                            (Some(EntityRef::Me), TargetKind::None)
                        }
                        _ => (None, TargetKind::None),
                    };
                    let class = move_class(false, None, Some(&verb));
                    drafts.push(Draft {
                        verb,
                        class,
                        target,
                        target_kind,
                        cost: CostClass::Moments,
                        urgent: false,
                        kind: MenuKind::Link {
                            action: o.action,
                            target: o.target.clone(),
                        },
                    });
                }
                if let Some((g, _)) = self.place_of(pid) {
                    for to in self.ways_out(pid, g, run.spec.place) {
                        drafts.push(Draft {
                            verb: "leave".into(),
                            class: MoveClass::Leave,
                            target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                            target_kind: TargetKind::Place,
                            cost: CostClass::Moments,
                            urgent: false,
                            kind: MenuKind::Leave { to },
                        });
                    }
                }
                (
                    TickMode::Scene {
                        step: run.spec.step,
                    },
                    self.self_view(s, pid, actor, run.spec.step_seconds())?,
                    run.spec.kind,
                    fight,
                )
            }
            None => {
                let mut there: Vec<PersonId> = self
                    .st
                    .whereabouts
                    .who_at(here)
                    .into_iter()
                    .filter_map(|a| a.person())
                    .filter(|o| *o != pid && self.st.people.get(*o).is_some_and(|x| x.core.alive))
                    .collect();
                there.sort();
                there.truncate(SEEN_MAX);
                for o in there {
                    let (who, name) = self.person_ref(s, pid, o);
                    if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                        names.insert(*h, n.clone());
                    }
                    let signs = self.signs_seen(ActorId::Person(o), SightLevel::Face, None);
                    seen.push(SeenEntity {
                        who,
                        kind: EntityKind::Person,
                        level: SightLevel::Face,
                        bearing: None,
                        distance: None,
                        signs,
                        name,
                        thing: None,
                        what: None,
                        side_sign: None,
                    });
                }
                let me_a = we_core::id::ActorId::Person(pid);
                for (verb, verdict) in we_sim::action::menu(&self.st, &self.or, pid) {
                    // Moving between places is offered per exit below, with its target. Care and alcohol
                    // verbs need their real thing at hand.
                    if !verdict.ok
                        || move_class(false, None, Some(verb)) == MoveClass::Leave
                        || (verb == "bandage" && !we_sim::ports::has_bandage_in_reach(&self.st, me_a))
                        || (verb == "drink_alcohol" && !we_sim::ports::has_alcoholic_drink(&self.st, &self.or, me_a))
                    {
                        continue;
                    }
                    let minutes = verdict.cost.as_ref().map_or(0.0, |c| f64::from(c.minutes));
                    drafts.push(Draft {
                        verb: verb.to_string(),
                        class: move_class(false, None, Some(verb)),
                        target: None,
                        target_kind: TargetKind::None,
                        cost: stage::cost_class(minutes),
                        urgent: false,
                        kind: MenuKind::World {
                            verb: verb.to_string(),
                            target: None,
                        },
                    });
                }
                if let Some((g, _)) = self.place_of(pid) {
                    for to in self.ways_out(pid, g, here) {
                        drafts.push(Draft {
                            verb: "go".into(),
                            class: MoveClass::Leave,
                            target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                            target_kind: TargetKind::Place,
                            cost: CostClass::Minutes,
                            urgent: false,
                            kind: MenuKind::Go { to },
                        });
                    }
                }
                (
                    TickMode::Daily,
                    self.self_view(s, pid, None, 60.0)?,
                    SceneKind::Daily,
                    false,
                )
            }
        };
        // Heard: the speaker becomes a handle of this listener.
        let raw = s.inbox.heard.clone();
        let mut heard = Vec::with_capacity(raw.len());
        for h in raw {
            let mut item = h.item;
            item.from = h.from.map(|a| match a.person() {
                Some(op) => {
                    let (r, n) = self.person_ref(s, pid, op);
                    if let (EntityRef::Known(hd), Some(n)) = (&r, n) {
                        names.insert(*hd, n);
                    }
                    r
                }
                None => EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))),
            });
            heard.push(item);
        }
        let ways = if tick_mode == TickMode::Daily { WAYS_KEPT } else { 1 };
        let menu = self.finish_menu(s, kind, fight, ways, drafts);
        // Near and far (w3 3.4, s09 3.15 place_view split): within a few steps is near, the rest
        // far; in the daily mode everybody seen shares the room. One entry per entity.
        let mut place = place;
        for e in &seen {
            let near = e
                .distance
                .is_none_or(|d| d <= we_contracts::scales::DistBand::FewSteps);
            let list = if near {
                &mut place.near
            } else {
                &mut place.far
            };
            if !list.contains(&e.who) {
                list.push(e.who);
            }
        }
        // Pending (w3 3.4): speech addressed to the person that awaits an answer, and visitors
        // waiting at the closed door of the scene place.
        let mut pending: Vec<PendingItem> = Vec::new();
        for h in &heard {
            let (Some(from), Some(act), true) = (h.from, h.act, h.to_me) else {
                continue;
            };
            if let Some(kind) = stage::pending_kind(act) {
                pending.push(PendingItem {
                    kind,
                    from,
                    what: None,
                    about: None,
                    text: h.text.clone(),
                });
            }
        }
        if let Some(run) = run {
            for v in run.at_door.keys() {
                pending.push(PendingItem {
                    kind: we_contracts::scales::PendingKind::Request,
                    from: EntityRef::Stranger(Handle(s.handle(HKey::Actor(*v)))),
                    what: VerbKey::new("open_door").ok(),
                    about: None,
                    text: None,
                });
            }
        }
        let knowledge = self.knowledge_view(s, pid, names)?;
        let numeric = (self.cfg.detail == ObservationDetail::Numeric)
            .then_some(NumericDetail { values: numeric });
        Ok(Observation {
            tick: ObsTick {
                n: s.tick,
                mode: tick_mode,
            },
            time,
            me: me_view,
            place,
            seen,
            heard,
            felt: s.inbox.felt.clone(),
            results: s.inbox.results.clone(),
            knowledge,
            pending,
            menu,
            // Free act frames: in the daily mode and in a scene outside a live fight (w3 3.12
            // step 4 "free act").
            classes: if fight {
                Vec::new()
            } else {
                self.acts.classes.clone()
            },
            numeric,
        })
    }

    /// The date of a site by the year of this world, or why the calendar cannot tell it, and the latitude
    /// of the site; None for an unknown site.
    pub(crate) fn local_date(&self, site: we_core::id::SiteId) -> Option<(Result<stage::LocalDate, String>, f64)> {
        let s = self.st.sites.get(site)?;
        let date = match self.or.model.as_ref() {
            Some(m) => stage::LocalDate::of_planet(m, self.st.epoch, s.lon, self.st.now).map_err(|e| e.to_string()),
            None => Ok(stage::LocalDate::of_bare(&self.or.bare, self.st.now)),
        };
        Some((date, s.lat))
    }

    /// Records that the person of a session decides in a light nobody knows (a gap, once per
    /// site), or without a date because the calendar of the planet cannot tell it (`world.calendar`).
    /// It belongs to the applied decision (`apply_intent`, `wait_inner`, `defer_inner`),
    /// which the live run and the replay both execute; looking is not an input of the log, so
    /// `build_observation` must not change the world.
    pub(crate) fn note_unknown_light(&mut self, c: ControllerId) {
        let person = self.sessions.get(&c).map(|s| s.person);
        let site = person.and_then(|p| self.st.people.get(p)).map(|p| p.core.site);
        if let Some(site) = site.filter(|x| self.lux_of(*x, self.st.now).is_none()) {
            self.gap(LUX_GAP, format!("{site:?}: light unknown, shown as dark"));
        }
        if let Some((Err(e), _)) = site.and_then(|x| self.local_date(x)) {
            self.gap("world.calendar", e);
        }
    }
}
