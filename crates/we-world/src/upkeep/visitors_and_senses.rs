//! Visitors at the door and their patience, fight sheets rebuilt from the bodies, the senses of a person, and outdoor light.

use super::*;
use we_links::ids::LinkId;
use we_links::population;

impl<S: EventStore> Engine<S> {
    /// Rebuilds the fight sheets from the bodies after the body tick (w3 3.15
    /// `sync_fight_sheets`): blood, wounds and consciousness from the body, the fight's own
    /// conditions kept, the under / drowned / fainted flags by the body. Of the fight's body state
    /// (`ActorSheet.body`) the fight owns only the breath, immersion and choke clocks
    /// (`KernelPorts.water_breath_elsewhere` keeps the breath in water of a fighter with a world body
    /// off its clock); the core and the reserve are the body's (`heat_elsewhere`). A body the sheet
    /// cannot be read from leaves the sheet as it was, with the gap `body.sheet`. A fighter without a world body (a beast) has no other owner of his state: the fight's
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
        let mut unread: Vec<(ActorId, String)> = Vec::new();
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
            let mut new = old.clone();
            if let Err(e) = population::embody(&mut new, b, &ctx, &self.or.body) {
                unread.push((a, e.to_string()));
                continue;
            }
            let fresh = b.actor_sheet(&ctx, &self.or.body);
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
        for (a, e) in unread {
            scene.gap(LinkId::Body, "body.sheet", format!("{a:?}: {e}"));
        }
    }

    /// World arrivals at a scene place (w3 3.14, 8.8): somebody the world now places here who
    /// is not known to the scene comes in through the door, or stands in front of a closed door for
    /// `guest_wait` moments (`AtDoor{waited} -> In | Gone`); the door opened lets him in. Who lives or
    /// works here opens the door himself. Who left the room is forgotten and can come again.
    pub(crate) fn arrivals(&mut self, id: SceneId) {
        if !self.cfg.scene.visitors {
            return;
        }
        let now = self.st.now;
        if let Some(run) = self.scenes.get_mut(&id) {
            let place = run.spec.place;
            let seen = &self.st.whereabouts;
            run.world_seen
                .retain(|a| seen.place_at(*a, now) == Some(place));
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
        let fit = |e: &Self, pid: PersonId| {
            e.st.people.get(pid).is_some_and(|p| {
                p.core.alive && p.body.is_some() && p.scene_held.is_none() && p.is_at(site)
            })
        };
        let here = |e: &Self, pid: PersonId| {
            fit(e, pid) && e.st.whereabouts.place_at(ActorId::Person(pid), now) == Some(place)
        };
        // In front of the door: in a place next to this one.
        let next_door = |e: &Self, p: PlaceId| {
            e.graphs
                .get(&site)
                .is_some_and(|g| g.neighbours(place).iter().any(|(to, _)| *to == p))
        };
        let waits = |e: &Self, pid: PersonId| {
            fit(e, pid)
                && e.st
                    .whereabouts
                    .place_at(ActorId::Person(pid), now)
                    .is_some_and(|p| next_door(e, p))
        };
        // Who lives or works here opens the closed door himself. Not `has_key`: the row of a newcomer
        // already names the room.
        let keeps = |e: &Self, pid: PersonId| {
            let door = we_sim::marks::door_of(place);
            we_sim::ports::holds_key(&e.st, &e.or, ActorId::Person(pid), door)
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
            if !waits(self, pid) {
                gone.push((a, w));
            } else if open || called.contains(&a) || keeps(self, pid) {
                admit.push((a, w));
            } else if w + 1 >= wait_max {
                gone.push((a, w + 1));
            } else {
                kept.push((a, w + 1));
            }
        }
        for pid in new {
            let a = ActorId::Person(pid);
            if open || keeps(self, pid) {
                admit.push((a, 0));
                continue;
            }
            // He stands in front of the door, where he came from.
            let front = self
                .came_from(pid, place)
                .filter(|p| next_door(self, *p))
                .or_else(|| self.graphs.get(&site).and_then(|g| g.way_off(place)));
            if let Some(front) = front {
                crate::engine::put(&mut self.st, a, front);
            }
            kept.push((a, 0));
            events.push((a, "at_door", 0));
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
                    // The engine knows the source; the observation decides what to tell of him.
                    s.inbox.heard.push(crate::scene::HeardRaw {
                        from: Some(*k),
                        at: now,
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
                            ago_min: None,
                            channel: None,
                        },
                    });
                }
                s.bound_inbox();
            }
        }
        if let Some(run) = self.scenes.get_mut(&id) {
            run.at_door.clear();
            run.called.clear();
            for (a, w) in &kept {
                run.at_door.insert(*a, *w);
            }
        }
        for (a, w) in gone {
            events.push((a, "gone", w));
        }
        for (a, w) in admit {
            let Some(pid) = a.person() else { continue };
            // Not `admit`: a run does not commit in its middle.
            match self.admit_inner(id, pid) {
                Ok(()) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.visitors.insert(a);
                        run.world_seen.insert(a);
                        run.greet.insert(a);
                    }
                    events.push((a, "in", w));
                }
                Err(e) => {
                    // He is in the room without the scene; he is dropped from here when he leaves it.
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
    /// blood-loss shock, the head under water and the wounded eyes and ears (s06 3.12) of the body,
    /// with the acuity and hearing he was born with and the senses of his own species; None without a
    /// body or when the senses refuse the view. The daily mode sees and hears by them too.
    pub(crate) fn person_senses(&self, pid: PersonId) -> Option<we_contracts::perception::Senses> {
        let p = self.st.people.get(pid)?;
        let now = self.st.now;
        let ctx = self.st.step_ctx(pid, now);
        population::person_senses(p, self.native_of(pid), now, &ctx, &self.or.body, false).ok()
    }

    /// The profile of a person's native species; None = the human card. A species the biosphere does not
    /// list was told as a gap where the person was made or came into the scene.
    pub(crate) fn native_of(&self, pid: PersonId) -> Option<&we_contracts::world::SpeciesProfile> {
        population::native_profile(&self.st, &self.or, pid)
            .ok()
            .flatten()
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

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`).
#[cfg(test)]
pub(super) use we_links::population::sense_functions;
