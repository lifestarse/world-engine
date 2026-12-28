//! Visitors at the door and their patience, fight sheets rebuilt from the bodies, the senses of a person, and outdoor light.

use super::*;

impl<S: EventStore> Engine<S> {
    /// Rebuilds the fight sheets from the bodies after the body tick (w3 3.15
    /// `sync_fight_sheets`): blood, wounds and consciousness from the body, the fight's own
    /// conditions kept, the under / drowned / fainted flags by the body. The fight's body state
    /// (`ActorSheet.body`) is the fight's port's alone: `KernelPorts.water_breath_elsewhere` keeps
    /// the breath in water of a fighter with a world body off its clock, so nothing is cleared
    /// here. A fighter without a world body (a beast) has no other owner of his state: the fight's
    /// own sheet and statuses stand, Under included, which the port sets and clears. So do those of
    /// a fighter who left the scene: he is `Fled` in the fight as he was when he left, and what
    /// becomes of his body elsewhere is no loss of this fight.
    pub(crate) fn sync_fight_sheets(&self, run: &mut SceneRun, at: Instant) {
        let scene = &mut run.scene;
        let Some(f) = scene.fight.as_mut() else {
            return;
        };
        let ids: Vec<ActorId> = f
            .bodies
            .keys()
            .copied()
            .filter(|a| scene.actors.contains_key(a))
            .collect();
        for a in ids {
            let body = a
                .person()
                .and_then(|p| self.st.people.get(p).map(|x| (p, x)))
                .and_then(|(p, x)| x.body.as_ref().map(|b| (p, b)));
            let Some((pid, b)) = body else {
                continue;
            };
            let Some(old) = f.bodies.get(&a).cloned() else {
                continue;
            };
            let ctx = self.st.step_ctx(pid, at);
            let fresh = b.actor_sheet(&ctx, &self.or.body);
            let mut new = old.clone();
            if b.blood.lost_l.is_finite() {
                new.blood_lost_l = b.blood.lost_l.max(0.0);
            }
            new.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
            new.conditions = faint::merge_conditions(
                faint::body_conditions(&fresh, b.vit.loc_cause.is_some()),
                &old.conditions,
            );
            let dr = faint::drowned(
                b.vit.alive,
                b.vit.death_cause,
                b.vit.death_reported,
                b.water.in_water,
            );
            let fl = faint::flags(
                b.vit.alive,
                b.vit.loc_cause,
                b.water.in_water,
                b.water.head == HeadPos::Under,
                dr,
            );
            let mut status = f.status.remove(&a).unwrap_or_default();
            faint::apply_flags(&mut status, &mut new.conditions, fl);
            if !status.is_empty() {
                f.status.insert(a, status);
            }
            if let Some(x) = scene.actors.get_mut(&a) {
                x.sheet = new.clone();
            }
            f.bodies.insert(a, new);
        }
    }

    /// World arrivals at a scene place (w3 3.14, 8.8): somebody the world now places here who
    /// is not known to the scene comes in through the door, or waits at a closed door for
    /// `guest_wait` moments (`AtDoor{waited} -> In | Gone`); the door opened lets him in.
    pub(crate) fn arrivals(&mut self, id: SceneId) {
        if !self.cfg.scene.visitors {
            return;
        }
        let Some(run) = self.scenes.get(&id) else {
            return;
        };
        let (site, place) = (run.site, run.spec.place);
        let open = run.scene.door_xy.is_none() || run.scene.door_open;
        let mut known: BTreeSet<ActorId> = run.world_seen.clone();
        known.extend(run.scene.actors.keys().copied());
        known.extend(run.at_door.keys().copied());
        let waiting: Vec<(ActorId, u32)> = run.at_door.iter().map(|(a, w)| (*a, *w)).collect();
        let room = AUTO_CAST_MAX.saturating_sub(run.scene.actors.len());
        let here = |e: &Self, pid: PersonId| {
            e.st.people.get(pid).is_some_and(|p| {
                p.core.alive && p.body.is_some() && p.scene_held.is_none() && p.core.site == site
            }) && e.st.whereabouts.place_of(ActorId::Person(pid)) == Some(place)
        };
        let new: Vec<PersonId> = self
            .st
            .people
            .iter()
            .map(|(pid, _)| pid)
            .filter(|pid| !known.contains(&ActorId::Person(*pid)) && here(self, *pid))
            .take(room)
            .collect();
        let called: BTreeSet<ActorId> = run.called.clone();
        let cast: Vec<PersonId> = run.cast_persons();
        let mut events = Vec::new();
        let mut admit = Vec::new();
        let mut gone = Vec::new();
        let mut kept = Vec::new();
        for (a, w) in waiting {
            let Some(pid) = a.person() else { continue };
            let wait_max = self.patience(pid, &cast);
            if !here(self, pid) {
                gone.push((a, w));
            } else if open || called.contains(&a) {
                admit.push((a, w));
            } else if w + 1 >= wait_max {
                gone.push((a, w + 1));
            } else {
                kept.push((a, w + 1));
            }
        }
        for pid in new {
            let a = ActorId::Person(pid);
            if open {
                admit.push((a, 0));
            } else {
                kept.push((a, 0));
                events.push((a, "at_door", 0));
            }
        }
        // A knock (w3 8.8): who waits at the closed door is heard by the people inside as a
        // noise from him; a controller can then speak to him through the door.
        let knocks: Vec<ActorId> = events.iter().map(|e| e.0).collect();
        if !knocks.is_empty() {
            let inside: BTreeSet<PersonId> = self
                .scenes
                .get(&id)
                .map(|r| {
                    r.scene
                        .present()
                        .into_iter()
                        .filter_map(|a| a.person())
                        .collect()
                })
                .unwrap_or_default();
            for s in self.sessions.values_mut() {
                if !inside.contains(&s.person) {
                    continue;
                }
                for k in &knocks {
                    s.inbox.heard.push(crate::scene::HeardRaw {
                        from: Some(*k),
                        item: we_contracts::control::HeardItem {
                            from: None,
                            level: we_contracts::scales::HearLevel::Noise,
                            act: None,
                            text: None,
                            lang: None,
                            sound: Some(we_contracts::scales::SoundKind::Other),
                            bearing: None,
                            volume: None,
                            to_me: false,
                        },
                    });
                }
            }
        }
        if let Some(run) = self.scenes.get_mut(&id) {
            run.at_door.clear();
            run.called.clear();
            for (a, w) in &kept {
                run.at_door.insert(*a, *w);
            }
            for (a, _) in &gone {
                run.world_seen.insert(*a);
            }
        }
        for (a, w) in gone {
            events.push((a, "gone", w));
        }
        for (a, w) in admit {
            let Some(pid) = a.person() else { continue };
            match self.admit(id, pid) {
                Ok(()) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.visitors.insert(a);
                        run.world_seen.insert(a);
                        run.greet.insert(a);
                    }
                    events.push((a, "in", w));
                }
                Err(e) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.world_seen.insert(a);
                    }
                    self.gap("world.scene.visitor", e.to_string());
                }
            }
        }
        for (a, state, waited) in events {
            self.emit(WorldEvent::Visitor {
                scene: id,
                actor: a,
                state: state.to_string(),
                waited,
            });
        }
    }

    /// The acuity of a person for the seating; None when his senses are unknown.
    pub(crate) fn seat_sight(&self, pid: PersonId) -> Option<f64> {
        self.person_senses(pid)
            .map(|s| s.sight)
            .filter(|x| x.is_finite() && *x >= 0.0)
    }

    /// The senses of a person (s08 3.9 senses_of): age, blood alcohol, pain, fatigue, sleep,
    /// blood-loss shock, the head under water and the wounded eyes and ears (s06 3.12) of the body;
    /// None without a body or when the senses refuse the view. The percepts of a running scene
    /// (we-links `perception`) do not use them: they take normal acuity and the hearing loss of the
    /// body profile (w3 3.6.3, OPEN in requests/we-world.md).
    pub(crate) fn person_senses(&self, pid: PersonId) -> Option<we_contracts::perception::Senses> {
        let p = self.st.people.get(pid)?;
        let b = p.body.as_ref()?;
        let ctx = self.st.step_ctx(pid, self.st.now);
        let nv = b.needs_view(&ctx, &self.or.body);
        let view = we_contracts::perception::SensesBodyView {
            bac_g_l: Some(b.intox.bac_g_l).filter(|x| x.is_finite()),
            pain: Some(b.pain).filter(|x| x.is_finite()).map(we_body::pain::pain01),
            arousal: Some(0.0),
            asleep: Some(b.asleep()),
            age_years: Some(p.core.age_years(self.st.now)).filter(|x| x.is_finite()),
            fatigue: Some(f64::from(nv.exhausted.min(3)) / 3.0),
            // A wound has a part, not a side of the head: no eye is reported on its own.
            part_functions: Some(sense_functions(&b.wounds)),
            submerged: Some(
                b.water.in_water && b.water.head == we_body::types::HeadPos::Under,
            ),
            // w3 3.6.3: the shock of the blood-loss share alone (class 2 begins at the 0.15 of
            // the kernel's vital_status), not the cold shock.
            shock: Some(
                we_body::bleeding::shock_class_of(b.blood.lost_l, b.blood_volume_l()) >= 2,
            ),
            ..Default::default()
        };
        we_perception::senses::observer::senses_of(
            &view,
            &we_perception::senses::observer::SenseTraits::default(),
            None,
        )
        .ok()
    }

    /// Outdoor light at a site, lx (w1 3.27 lux_at): sun, moons and stars under the cloud and fog of
    /// the hour, or the constant light of a bare world (`WorldOracles::bare_lux`). The scene
    /// environment, the observation, the acts and the roads all take their light from here
    /// (DECISIONS 25). None = unknown.
    pub(crate) fn lux_of(&self, site: SiteId, at: Instant) -> Option<f64> {
        we_sim::sky::lux_at(&self.st, &self.or, site, at)
    }

    /// How many moments a visitor waits at a closed door (w3 8.8, \[NEW\] derived instead of the
    /// fixed `guest_wait`): the configured wait, one more for somebody with a tie to a person
    /// inside (he knows they are in), one less when his own needs press (hunger, thirst or sleep
    /// at the strong sheet level or worse); at least one moment.
    pub(crate) fn patience(&self, visitor: PersonId, inside: &[PersonId]) -> u32 {
        let base = self.cfg.scene.guest_wait.max(1);
        let Some(p) = self.st.people.get(visitor) else {
            return base;
        };
        let tie = inside.iter().any(|o| {
            p.core.head == Some(*o)
                || self.st.people.get(*o).is_some_and(|x| {
                    x.core.head == Some(visitor)
                        || (x.core.head.is_some() && x.core.head == p.core.head)
                })
                || self.st.ties.get(visitor, *o).is_some()
        });
        let pressed = p.body.as_ref().is_some_and(|b| {
            let ctx = self.st.step_ctx(visitor, self.st.now);
            let nv = b.needs_view(&ctx, &self.or.body);
            nv.food_level.max(nv.water_level).max(nv.sleep_level) >= 2
        });
        let w = base + u32::from(tie);
        if pressed {
            w.saturating_sub(1).max(1)
        } else {
            w
        }
    }
}

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`); wounds
/// that do not fit the schema are skipped.
pub(super) fn sense_functions(
    wounds: &[we_body::types::Wound],
) -> we_contracts::perception::SensesPartFunctions {
    let fit: Vec<we_body::types::Wound> =
        wounds.iter().filter(|w| w.fits_schema()).cloned().collect();
    let f = we_body::injury::part_functions(&fit);
    we_contracts::perception::SensesPartFunctions {
        eyes: Some(f.eyes),
        ears: Some(f.ears),
        head: Some(f.head),
        ..Default::default()
    }
}
