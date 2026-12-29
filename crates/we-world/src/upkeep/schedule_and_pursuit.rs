//! Who leaves a scene for work, the day plan of a person and the scenes opened from it, and the pursuit after a fight.

use super::*;
use we_sim::oracles::RoadTime;

impl<S: EventStore> Engine<S> {
    /// Who leaves a non-fight scene by schedule this moment (w3 3.14): a non-lead, able,
    /// awake member whose shift (with the road to work) is due, unless the scene is at his
    /// workplace. He goes to the street; from the street he goes to his workplace, when there is a way
    /// and its door lets him in. Nobody leaves for a workplace he cannot get to.
    pub(crate) fn schedule_leavers(&self, run: &SceneRun, at: Instant) -> Vec<(ActorId, PlaceId)> {
        let mut out = Vec::new();
        if !self.cfg.scene.leave_by_schedule || run.spec.kind.has_fight_order() {
            return out;
        }
        let Some(g) = self.graphs.get(&run.site) else {
            return out;
        };
        let from_street = g.street == run.spec.place;
        let leads: BTreeSet<ActorId> = run
            .spec
            .cast
            .iter()
            .filter(|c| c.tier == CastTier::Lead)
            .map(|c| c.actor)
            .collect();
        let cal = we_sim::time::week_calendar(self.seed);
        // The outside the roads to work are walked in: the scene's own outside point, built once a
        // minute (`refresh_env`). A scene without one reads the site, once for everybody.
        let outside = OnceCell::new();
        let read_outside = || {
            outside.get_or_init(|| match &run.scene.outside {
                Some(e) => e.body_env(None),
                None => we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at),
            })
        };
        for a in run.scene.present() {
            if leads.contains(&a) {
                continue;
            }
            let Some(x) = run.scene.actors.get(&a) else {
                continue;
            };
            if !x.able() || x.asleep {
                continue;
            }
            let Some(pid) = a.person() else { continue };
            let Some(p) = self.st.people.get(pid) else {
                continue;
            };
            let Some(job) = p.econ.job.as_ref().filter(|j| j.employed()) else {
                continue;
            };
            if job.place == Some(run.spec.place) {
                continue;
            }
            let Some(shift) = job.shift.as_ref() else {
                continue;
            };
            let lt = self.st.clock_of(pid).local(at);
            if !cal.is_workday(lt.day, job.workdays) {
                continue;
            }
            let due = |road: u32| {
                stage::schedule_due(lt.minute, shift.start, shift.end, road, lt.day_minutes)
            };
            // Inside the shift he is due whatever the road, so it is not asked for.
            let is_due = due(0)
                || due(we_sim::agents::road_lead_in(
                    &self.st,
                    &self.or,
                    pid,
                    at,
                    read_outside,
                ));
            // Who cannot walk goes nowhere, as in the daily commute (DECISIONS.md 54). Asked last:
            // it reads the whole body, and in most moments nobody is due.
            if !is_due || self.cannot_walk(a, at) {
                continue;
            }
            // A closed road has the lead 0 and would send him at the start of the shift.
            let closed = || {
                we_sim::flood::any(&self.st, run.site, at)
                    && job.place.is_some_and(|w| {
                        self.or.road_time(&self.st, pid, run.spec.place, w, at)
                            == RoadTime::CannotWalk
                    })
            };
            if !from_street {
                if !closed() {
                    out.push((a, g.street));
                }
                continue;
            }
            let Some(work) = job.place.filter(|w| g.place(*w).is_some()) else {
                continue;
            };
            let there = matches!(self.go_road(pid, work, at), RoadTime::Minutes(_));
            if there && !self.or.barred(&self.st, pid, run.spec.place, work) {
                out.push((a, work));
            }
        }
        out
    }

    /// The day of a person cut into scenes (w3 3.17 `plan_day`): the blocks of the job's day,
    /// a meal or a rest inserted when hungry or tired.
    pub fn day_plan(&self, pid: PersonId) -> Vec<PlannedScene> {
        let Some(p) = self.st.people.get(pid) else {
            return Vec::new();
        };
        let now = self.st.now;
        let lt = self.st.clock_of(pid).local(now);
        let cal = we_sim::time::week_calendar(self.seed);
        let job = p.econ.job.as_ref().filter(|j| j.employed());
        let workday = job.is_some_and(|j| cal.is_workday(lt.day, j.workdays));
        let shift = job.and_then(|j| j.shift.as_ref()).map(|s| (s.start, s.end));
        let road = we_sim::agents::road_lead(&self.st, &self.or, pid, now);
        // The blocks from the life agent's schedule (we-mind schedule_window over the day, in
        // standard minutes), with the road around work; the job rule is the fallback.
        let dm = lt.day_minutes.max(1);
        let to_std = |m: u32| (u64::from(m) * 1440 / u64::from(dm)).min(1439) as u16;
        let shift_std = shift.map(|(s, e)| (to_std(s), to_std(e)));
        let rows: Vec<stage::BlockKind> = (0..dm.div_ceil(stage::SCHEDULE_STEP_MIN))
            .map(|i| {
                let m = i * stage::SCHEDULE_STEP_MIN;
                stage::role_block(&we_mind::schedule_window(to_std(m), shift_std, workday))
            })
            .collect();
        let blocks = if rows.is_empty() {
            stage::day_blocks(shift, workday, road, lt.day_minutes)
        } else {
            stage::schedule_blocks(&rows, stage::SCHEDULE_STEP_MIN, road, dm)
        };
        let (hunger, tired) = p
            .body
            .as_ref()
            .map(|b| {
                let ctx = self.st.step_ctx(pid, now);
                let nv = b.needs_view(&ctx, &self.or.body);
                (
                    (nv.hunger_pm / 1000.0).clamp(0.0, 1.0),
                    (nv.sleepy_pm / 1000.0).clamp(0.0, 1.0),
                )
            })
            .unwrap_or((0.0, 0.0));
        stage::plan_day(lt.day.0, &blocks, hunger, tired, &self.cfg.scene)
    }

    /// Opens the planned scene of the block a free person is in now (w3 3.17): the rest of the
    /// block at the person's place, the lead with up to `max_second` seconds (first those the
    /// lead has a tie with, then by id) and the others there as crowd. Ok(None) when the person
    /// is held, dead or nowhere.
    ///
    /// This is an input: it is logged as [`WorldEvent::PlannedRequested`] so that replay
    /// re-opens the same scene.
    pub fn open_planned(&mut self, pid: PersonId) -> Result<Option<SceneId>, SceneError> {
        self.refuse_if_degraded().map_err(SceneError::Commit)?;
        self.emit(WorldEvent::PlannedRequested { person: pid });
        let got = self.open_planned_inner(pid);
        // The request is an input also when the opening was refused.
        self.commit_input().map_err(SceneError::Commit)?;
        got
    }

    /// [`Engine::open_planned`] without the input row (the hour-grid hook and replay).
    pub(crate) fn open_planned_inner(
        &mut self,
        pid: PersonId,
    ) -> Result<Option<SceneId>, SceneError> {
        let Some(p) = self.st.people.get(pid) else {
            return Err(SceneError::Spec(format!("unknown person {pid:?}")));
        };
        if !p.core.alive || p.body.is_none() || p.scene_held.is_some() {
            return Ok(None);
        }
        let site = p.core.site;
        // Who is still on his way is in no place yet.
        let stands = |st: &we_sim::state::WorldState, p: PersonId| {
            st.whereabouts.place_at(ActorId::Person(p), st.now)
        };
        let Some(place) = stands(&self.st, pid) else {
            return Ok(None);
        };
        if self
            .graphs
            .get(&site)
            .and_then(|g| g.place(place))
            .is_none()
        {
            return Ok(None);
        }
        let now = self.st.now;
        let lt = self.st.clock_of(pid).local(now);
        let plan = self.day_plan(pid);
        let day = lt.day.0;
        self.emit(WorldEvent::DayPlanned {
            person: pid,
            day,
            scenes: plan.len() as u32,
        });
        let minute = lt.minute;
        let Some(ps) = plan
            .iter()
            .find(|s| s.start_min <= minute && minute < s.start_min + s.minutes)
            .cloned()
        else {
            return Ok(None);
        };
        let left = ps.start_min + ps.minutes - minute;
        let step = ps.step_min.max(1);
        let cap = match ps.kind {
            stage::BlockKind::Road => self.cfg.scene.max_road,
            stage::BlockKind::Sleep => self.cfg.scene.max_sleep,
            _ => self.cfg.scene.default_max,
        };
        let ps = PlannedScene {
            minutes: left,
            max_moments: cap.min(left.div_ceil(step)).max(1),
            ..ps
        };
        // Cast tiers: lead, seconds, crowd.
        let mut others: Vec<(bool, PersonId)> = self
            .st
            .people
            .iter()
            .filter(|(o, x)| {
                *o != pid
                    && x.core.alive
                    && x.body.is_some()
                    && x.scene_held.is_none()
                    && x.is_at(site)
                    && stands(&self.st, *o) == Some(place)
            })
            .map(|(o, _)| (self.st.ties.get(pid, o).is_none(), o))
            .collect();
        others.sort();
        let role = |p: PersonId, tier: CastTier| CastRole {
            actor: ActorId::Person(p),
            tier,
            side: None::<SideId>,
            group: None,
            at_m: None,
            face_deg: None,
        };
        let mut cast = vec![role(pid, CastTier::Lead)];
        for (i, (_, o)) in others.iter().take(AUTO_CAST_MAX - 1).enumerate() {
            let tier = if i < self.cfg.scene.max_second as usize {
                CastTier::Second
            } else {
                CastTier::Crowd
            };
            cast.push(role(*o, tier));
        }
        // The key seeds the rolls of the scene: a second scene in the same block has its own.
        let key = SceneKey::new(format!(
            "plan.{}.m{}.p{}",
            ps.key.replace(':', "."),
            now.minute().0,
            pid.0
        ))
        .map_err(|e| SceneError::Spec(e.to_string()))?;
        let who: Vec<ActorId> = cast.iter().map(|c| c.actor).collect();
        for (c, at) in cast.iter_mut().zip(self.stand_in(place, &key, &who)) {
            c.at_m = at;
        }
        let spec = SceneSpec {
            key,
            kind: SceneKind::Daily,
            place,
            start: now,
            step: Span::minutes(i64::from(step)),
            cast,
            ends: stage::planned_ends(&ps, &self.cfg.scene),
            max_moments: ps.max_moments.max(self.cfg.scene.min_moments),
            beats: Vec::new(),
        };
        self.open_scene_inner(spec, Some(format!("plan.{}", ps.kind.key())))
            .map(Some)
    }

    /// The hour-grid hook of day-plan scenes: every controlled, free person gets the scene of
    /// the block he is in.
    pub(crate) fn day_scenes(&mut self) {
        if !self.cfg.scene.day_scenes {
            return;
        }
        let who: Vec<PersonId> = self
            .sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .map(|s| s.person)
            .collect();
        for pid in who {
            if let Err(e) = self.open_planned_inner(pid) {
                self.gap("world.scene.plan", e.to_string());
            }
        }
    }

    /// Where each living member of the cast is who is off the arena and still in the scene: behind the exit he took,
    /// else next door.
    pub(crate) fn escaped(&self, run: &SceneRun) -> BTreeMap<ActorId, PlaceId> {
        let Some(g) = self.graphs.get(&run.site) else {
            return BTreeMap::new();
        };
        run.scene
            .actors
            .iter()
            .filter(|(_, x)| x.alive && x.pos.is_none())
            .filter_map(|(a, _)| {
                let behind = run.scene.space.exited_to.get(a).and_then(|(_, to)| *to);
                behind
                    .or(run.scene.space.door_to)
                    .or_else(|| g.way_off(run.spec.place))
                    .map(|p| (*a, p))
            })
            .collect()
    }

    /// \[NEW\] The pursuit after a fight that ended in flight (w3 8.10): the same fight behind the exit. `at`: now, the end of
    /// the scene. A foe who is played runs only when he chose to; the others when they went for the fugitive unprovoked,
    /// and only after one they can catch: who defended himself, or stepped in, lets him go.
    pub(crate) fn pursuit_of(&self, run: &SceneRun, at: Instant) -> Option<Pursuit> {
        if !self.cfg.auto_scenes || run.spec.kind != SceneKind::Fight {
            return None;
        }
        let places: BTreeSet<PlaceId> = run.away.values().map(|w| w.place).collect();
        places
            .into_iter()
            .find_map(|place| self.pursuit_to(run, place, at))
    }

    fn pursuit_to(&self, run: &SceneRun, place: PlaceId, at: Instant) -> Option<Pursuit> {
        let f = run.scene.fight.as_ref()?;
        let g = self.graphs.get(&run.site)?;
        let side_m = stage::arena_side(g.place(place)?.area_m2)?;
        let wrongs = we_links::fight::bonds_of(&run.scene).wrongs;
        // In the moment he was asked in, he ran already.
        let ran_s = if run.after.is_some() {
            run.spec.step_seconds()
        } else {
            0.0
        };
        let mut found: BTreeMap<PersonId, (SideId, f64)> = BTreeMap::new();
        let mut after: Vec<(PersonId, PersonId)> = Vec::new();
        for (q, w) in run.away.iter().filter(|(_, w)| w.place == place) {
            let Some(quarry) = q.person() else { continue };
            let lead = w.run_ms * at.since(w.since).as_seconds_f64().max(0.0);
            for a in run.scene.present() {
                let (Some(pid), Some(x)) = (a.person(), run.scene.actors.get(&a)) else {
                    continue;
                };
                let Some(side) = f.sides.get(&a).copied().filter(|s| *s != w.side) else {
                    continue;
                };
                let (Some(p), Some(run_ms)) = (x.pos, x.run_ms.filter(|v| *v > 0.0)) else {
                    continue;
                };
                let on = (run_ms * ran_s - p.dist(w.exit)).min(lead);
                let gap = lead - on;
                let gains = run_ms > w.run_ms || gap <= stage::ARM_REACH_M + 2.0 * x.r_body();
                let goes = if self.driven(pid) {
                    run.follows.contains(&a)
                } else {
                    wrongs.contains(&(a, *q)) && gains
                };
                // Who is farther off than the place is wide is out of it.
                if x.able() && goes && gap < side_m {
                    found.insert(quarry, (w.side, lead));
                    found.insert(pid, (side, on));
                    after.push((pid, quarry));
                }
            }
        }
        let at: Vec<(PersonId, SideId, f64)> = found
            .into_iter()
            .take(AUTO_CAST_MAX)
            .map(|(p, (side, x))| (p, side, x))
            .collect();
        (!after.is_empty()).then_some(Pursuit {
            site: run.site,
            place,
            at,
            after,
        })
    }

    /// Opens the pursuit (`fight.fled`) once the scene of the fight has released its cast: a fight whose people stand as
    /// far from each other as they are, on a line through the exit.
    pub(crate) fn open_pursuit(&mut self, p: Pursuit) {
        let Pursuit {
            site,
            place,
            at,
            after,
        } = p;
        let now = self.st.now;
        let free = |e: &Self, pid: PersonId| {
            e.st.people.get(pid).is_some_and(|x| {
                x.core.alive && x.body.is_some() && x.scene_held.is_none() && x.is_at(site)
            })
        };
        // Who got out has been free since then: he may be elsewhere by now.
        let hunts: Vec<(PersonId, PersonId)> = after
            .into_iter()
            .filter(|(a, q)| [a, q].iter().all(|p| at.iter().any(|r| r.0 == **p)))
            .filter(|(a, q)| free(self, *a) && free(self, *q) && self.here_now(*q) == Some(place))
            .collect();
        let row: Vec<(PersonId, SideId, f64)> = at
            .into_iter()
            .filter(|(p, _, _)| hunts.iter().any(|(a, q)| a == p || q == p))
            .collect();
        let area = self.graphs.get(&site).and_then(|g| g.place(place)?.area_m2);
        let (Some(first), Some(side_m)) = (row.first(), stage::arena_side(area)) else {
            return;
        };
        let Ok(key) = SceneKey::new(format!("auto.pursuit.m{}.p{}", now.minute().0, first.0 .0))
        else {
            return;
        };
        // The line runs through the middle of the place, and the middle of those on it is there.
        let xs = || row.iter().map(|r| r.2);
        let mid =
            (xs().fold(f64::INFINITY, f64::min) + xs().fold(f64::NEG_INFINITY, f64::max)) / 2.0;
        let abreast = stage::SEAT_MIN_M;
        let cast: Vec<CastRole> = row
            .iter()
            .enumerate()
            .map(|(i, (p, side, x))| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: Some(*side),
                group: None,
                at_m: Some(Xy {
                    x: (side_m / 2.0 + x - mid).clamp(0.0, side_m),
                    // Beside each other, not on one another's feet.
                    y: side_m / 2.0 + abreast * (i as f64 - (row.len() as f64 - 1.0) / 2.0),
                }),
                face_deg: None,
            })
            .collect();
        for (a, _) in &hunts {
            crate::engine::place_now(&mut self.st, ActorId::Person(*a), place);
        }
        let spec = SceneSpec {
            key,
            kind: SceneKind::Fight,
            place,
            start: now,
            step: SceneSpec::default_step(SceneKind::Fight),
            cast,
            ends: Vec::new(),
            max_moments: self.cfg.scene.auto_max_moments,
            beats: Vec::new(),
        };
        match self.open_scene_inner(spec, Some("fight.fled".into())) {
            Ok(id) => {
                for (a, q) in hunts {
                    self.note_opening(id, ActorId::Person(a), ActorId::Person(q));
                }
            }
            Err(e) => self.gap("world.scene.auto", e.to_string()),
        }
    }
}
