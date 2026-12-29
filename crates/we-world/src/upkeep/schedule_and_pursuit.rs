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
        let Some(place) = self.here_now(pid) else {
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
                    && self.here_now(*o) == Some(place)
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

    /// Where each living member of the cast is who got off the arena (no scene position) or fled the
    /// fight: behind the exit he took, else next door.
    pub(crate) fn escaped(&self, run: &SceneRun) -> BTreeMap<ActorId, PlaceId> {
        let Some(g) = self.graphs.get(&run.site) else {
            return BTreeMap::new();
        };
        let fled = |a: &ActorId| {
            run.scene
                .fight
                .as_ref()
                .is_some_and(|f| f.has_status(*a, FightStatus::Fled))
        };
        run.scene
            .actors
            .iter()
            .filter(|(a, x)| x.alive && (x.pos.is_none() || fled(a)))
            .filter_map(|(a, _)| {
                let behind = run.scene.space.exited_to.get(a).and_then(|(_, to)| *to);
                behind
                    .or(run.scene.space.door_to)
                    .or_else(|| g.way_off(run.spec.place))
                    .map(|p| (*a, p))
            })
            .collect()
    }

    /// The pursuit after a fight that ended in flight (w3 8.10): those who fled to the same place as
    /// the first of them (side 1) and the able fighters of the other sides (side 2), at that place.
    pub(crate) fn pursuit_of(&self, run: &SceneRun) -> Option<Pursuit> {
        if !self.cfg.auto_scenes || run.spec.kind != SceneKind::Fight {
            return None;
        }
        let f = run.scene.fight.as_ref()?;
        let away = self.escaped(run);
        let mut fled: Vec<ActorId> = f
            .bodies
            .keys()
            .copied()
            .filter(|a| f.has_status(*a, FightStatus::Fled))
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.alive))
            .collect();
        let place = *away.get(fled.first()?)?;
        fled.retain(|a| away.get(a) == Some(&place));
        let fled_sides: BTreeSet<_> = fled.iter().filter_map(|a| f.sides.get(a)).collect();
        // Only who went for one of them unprovoked runs after him: who defended himself, or stepped in, lets him go.
        let wrongs = we_links::fight::bonds_of(&run.scene).wrongs;
        let chasers: Vec<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| !fled.contains(a))
            .filter(|a| f.sides.get(a).is_some_and(|s| !fled_sides.contains(s)))
            .filter(|a| fled.iter().any(|x| wrongs.contains(&(*a, *x))))
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.able()))
            .collect();
        if chasers.is_empty() {
            return None;
        }
        let mut cast: Vec<(PersonId, Option<u64>)> = Vec::new();
        for a in fled.iter().chain(chasers.iter()).take(AUTO_CAST_MAX) {
            if let Some(p) = a.person() {
                cast.push((p, Some(if fled.contains(a) { 1 } else { 2 })));
            }
        }
        (cast.len() >= 2).then_some((run.site, place, cast))
    }

    /// Opens the pursuit scene (`fight.fled`) once the fight scene has released its cast.
    pub(crate) fn open_pursuit(&mut self, p: Pursuit) {
        let (site, place, cast) = p;
        let now = self.st.now;
        let cast: Vec<(PersonId, Option<u64>)> = cast
            .into_iter()
            .filter(|(pid, _)| {
                self.st.people.get(*pid).is_some_and(|x| {
                    x.core.alive && x.body.is_some() && x.scene_held.is_none() && x.is_at(site)
                })
            })
            .collect();
        if cast.len() < 2 || cast.iter().all(|c| c.1 == cast[0].1) {
            return;
        }
        let Ok(key) = SceneKey::new(format!("auto.chase.m{}.p{}", now.minute().0, cast[0].0 .0))
        else {
            return;
        };
        let roles: Vec<CastRole> = cast
            .iter()
            .map(|(p, side)| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: side.map(SideId),
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect();
        let spec = SceneSpec {
            key,
            kind: SceneKind::Chase,
            place,
            start: now,
            step: SceneSpec::default_step(SceneKind::Chase),
            cast: roles,
            ends: Vec::new(),
            max_moments: self.cfg.scene.auto_max_moments,
            beats: Vec::new(),
        };
        if let Err(e) = self.open_scene_inner(spec, Some("fight.fled".into())) {
            self.gap("world.scene.auto", e.to_string());
        }
    }
}
