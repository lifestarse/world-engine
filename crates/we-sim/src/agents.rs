//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use std::collections::BTreeMap;
use we_contracts::actions::ActionRequest;
use we_contracts::keys::VerbKey;
use we_core::id::{PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::Instant;
use we_mind::agency::queue::{default_verbs, DailyWorld, Plan, PlanInputs};
use we_mind::agency::schedule::Role;
use we_mind::{AgentView, Econ};

/// Default NPC turns per explicit step (w1 3.9 `STEP_LIMIT`).
pub const STEP_LIMIT: usize = 32;
/// Hard maximum of an explicit step (`STEP_MAX`).
pub const STEP_MAX: usize = 64;

/// Who acts (w1 3.14 `actors`, generalised): alive NPC persons of Active sites with a body,
/// not in a squad, not held by a scene, not in custody. Sorted by id.
pub fn actors(st: &WorldState, site: Option<SiteId>) -> Vec<PersonId> {
    st.people
        .iter()
        .filter(|(_, p)| p.core.alive && p.control == ControlKind::Npc && p.body.is_some() && p.ext.squad.is_none() && p.scene_held.is_none())
        .filter(|(_, p)| site.is_none_or(|s| s == p.core.site))
        .filter(|(_, p)| st.sites.get(p.core.site).is_some_and(|s| s.lod == Lod::Active))
        .filter(|(id, _)| !crate::law::in_custody(st, *id))
        .map(|(id, _)| id)
        .collect()
}

/// Commute lead (w1 3.14 `road_lead`): minutes from where the person stands to the workplace;
/// 0 when already at work, without a workplace, nowhere, in transit, or when the road is unknown.
pub fn road_lead(st: &WorldState, or: &WorldOracles, pid: PersonId) -> u32 {
    let Some(p) = st.people.get(pid) else { return 0 };
    let Some(work) = p.econ.job.as_ref().and_then(|j| j.place) else { return 0 };
    let Some(here) = st.whereabouts.place_of(we_core::id::ActorId::Person(pid)) else { return 0 };
    if here == work {
        return 0;
    }
    let Some(roads) = or.roads.as_ref() else { return 0 };
    match roads.road_minutes(pid, p.core.site, here, work) {
        Some(m) if m.is_finite() && m > 0.0 => m.ceil().min(f64::from(u32::MAX)) as u32,
        _ => 0,
    }
}

/// Road minutes between two places of a person's site; 0 when the road is unknown.
pub(crate) fn road_between(st: &WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId) -> u32 {
    let (Some(p), Some(roads)) = (st.people.get(pid), or.roads.as_ref()) else { return 0 };
    if from == to {
        return 0;
    }
    match roads.road_minutes(pid, p.core.site, from, to) {
        Some(m) if m.is_finite() && m > 0.0 => m.ceil().min(f64::from(u32::MAX)) as u32,
        _ => 0,
    }
}

/// Road minutes a role costs before its request runs (w1 3.14, line 813: "run the chosen request
/// at pm + road"), chosen at `at`: the commute to the workplace for work, the way home from wherever
/// the person stands for the roles done at home (`action::way_home`, the place
/// `action::commute_target` moves the person to). Drinking and talking happen where the person
/// stands; fleeing pays its own road (`flee`).
pub fn role_road_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, role: Role, at: Instant) -> u32 {
    match role {
        Role::Work => road_lead(st, or, pid),
        Role::Drink | Role::Talk | Role::Flee => 0,
        _ => match (st.whereabouts.place_of(we_core::id::ActorId::Person(pid)), action::way_home(st, pid, at)) {
            (Some(here), Some(home)) => road_between(st, or, pid, here, home),
            _ => 0,
        },
    }
}

struct Daily<'a> {
    st: &'a mut WorldState,
    or: &'a WorldOracles,
    exec: &'a mut dyn ActExecutor,
    events: Vec<SimEvent>,
    actors: Vec<PersonId>,
    /// The economy each actor plans with: its own plus its household purse (`household`).
    pooled: BTreeMap<PersonId, Econ>,
}

impl Daily<'_> {
    fn pool(st: &WorldState, ids: &[PersonId]) -> BTreeMap<PersonId, Econ> {
        ids.iter().filter_map(|id| crate::household::pooled_econ(st, *id).map(|e| (*id, e))).collect()
    }
    /// After `pid` acted: its purse and the purse of everybody who shares it changed.
    fn repool(&mut self, pid: PersonId) {
        let head = crate::household::purse_head(self.st, pid).unwrap_or(pid);
        let touched: Vec<PersonId> = self.actors.iter().copied().filter(|o| *o == pid || *o == head || crate::household::purse_head(self.st, *o) == Some(head)).collect();
        for o in touched {
            if let Some(e) = crate::household::pooled_econ(self.st, o) {
                self.pooled.insert(o, e);
            }
        }
    }
}

/// \[NEW\] The sleep pressure of a person at `at` as the minutes awake that build it (s06 3.2), read off the
/// body without stepping it. Who still lies in a sleep has not slept it off: it is the pressure he went to
/// bed with. None without a body.
fn sleep_pressure(p: &crate::state::Person, at: Instant) -> Option<u32> {
    let b = p.body.as_ref()?;
    // On the body's own clock, which a fold leaves behind the world's.
    let t = b.now_min() + at.since(p.cursor).as_seconds_f64() / 60.0;
    let s = &b.needs.sleep;
    // Less than a minute is the rounding of the anchor: that sleep is over.
    let abed = s.asleep && s.since <= t && s.until - t >= 1.0;
    Some(we_body::needs::awake_equiv_min(if abed { s.s0 } else { s.s_at(t) }) as u32)
}

/// The NPC's view at personal minute `pm` (w1 3.14, s07 8): needs, shift, mood, personality, fear,
/// talk partners among `actors` and the closeness to each of them.
pub(crate) fn agent_view(st: &WorldState, or: &WorldOracles, actors: &[PersonId], pid: PersonId, pm: i64) -> AgentView {
    let at = Instant::at_minute(pm);
    let lt = st.clock_of(pid).local(at);
    let cal = crate::time::week_calendar(st.seed);
    let p = st.people.get(pid);
    let job = p.and_then(|p| p.econ.job.as_ref()).filter(|j| j.employed());
    let since = |m: i64| Some((pm - m).clamp(0, i64::from(u32::MAX)) as u32);
    let cfg = &or.mind;
    let site = p.map(|p| p.core.site);
    let rent_overdue = p.and_then(|p| p.econ.home.as_ref()).filter(|h| h.rent.0 > 0 && lt.day >= h.paid_to).map(|h| ((lt.day.0 - h.paid_to.0).max(0) as u64 * u64::from(lt.day_minutes)).min(u64::from(u32::MAX)) as u32);
    AgentView {
        id: pid,
        seed: st.seed,
        pm,
        day_minutes: lt.day_minutes,
        workday: job.is_some_and(|j| cal.is_workday(lt.day, j.workdays)),
        shift_std: crate::time::shift_with_road(job.and_then(|j| j.shift.as_ref()).map(|s| s.to_std(lt.day_minutes)), road_lead(st, or, pid), lt.day_minutes),
        awake_min: p.and_then(|p| since(p.ext.woke)),
        food_min: p.and_then(|p| since(p.ext.last_meal)),
        drink_min: p.and_then(|p| since(p.ext.last_drink)),
        mood_p: p.map(|p| p.mind.mood_at(we_mind::mind::mood::temper(st.seed, pid), pm, &cfg.mood).0).unwrap_or(0),
        // Filled by the queue from the live plan (the stored plan is stale inside a step).
        last: None,
        partners: actors.iter().copied().filter(|o| *o != pid && st.people.get(*o).map(|x| x.core.site) == site).collect(),
        refused: Default::default(),
        // Personality (s07 8.4) and the trait-scaled social need (8.3), on by default.
        traits: Some(we_mind::mind::traits::traits_of(st.seed, pid)),
        stress: p.map(|p| p.mind.stress_at(pm, &cfg.mood)).unwrap_or(0),
        sleep_pressure_min: p.and_then(|p| sleep_pressure(p, at)),
        wash_min: p.and_then(|p| since(p.ext.last_wash)),
        talk_min: p.and_then(|p| since(p.ext.last_talk)),
        rent_overdue_min: rent_overdue,
        // The stored anchor decays with FEAR_HALF_MIN (s07 8.5).
        fear: p.map(|p| p.mind.fear.at(pm, &cfg.morale)).unwrap_or(0.0),
        partner_close: partner_close(st, or, actors, pid, pm),
    }
}

/// Closeness to each talk partner (s07 8.4 partner choice), kin read from their kin base.
fn partner_close(st: &WorldState, or: &WorldOracles, actors: &[PersonId], pid: PersonId, pm: i64) -> BTreeMap<PersonId, i8> {
    let Some(p) = st.people.get(pid) else { return BTreeMap::new() };
    let day_min = st.sites.get(p.core.site).map(|s| s.day_min).unwrap_or(1440);
    actors
        .iter()
        .copied()
        .filter(|o| *o != pid && st.people.get(*o).map(|x| x.core.site) == Some(p.core.site))
        .map(|o| {
            let bases = crate::kin::pair_bases(st, pid, o);
            (o, st.ties.value(pid, o, we_mind::person::ties::TieAxis::Close, pm, &bases, day_min, &or.mind.ties))
        })
        .collect()
}

impl DailyWorld for Daily<'_> {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        agent_view(self.st, self.or, &self.actors, pid, pm)
    }
    fn road_minutes(&self, pid: PersonId, role: Role, pm: i64) -> u32 {
        role_road_minutes(self.st, self.or, pid, role, Instant::at_minute(pm))
    }
    fn local_minute(&self, pid: PersonId, pm: i64) -> u32 {
        self.st.clock_of(pid).local(Instant::at_minute(pm)).minute
    }
    fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
        let mut m = default_verbs(self.or.mind.agency.planner);
        // The Flee role's step (we-mind planner: "flee") is a catalogue verb of this crate.
        if let Ok(k) = VerbKey::new(crate::action::FLEE) {
            m.insert(k, Role::Flee);
        }
        m
    }
    fn econ(&self, pid: PersonId) -> Option<&Econ> {
        self.pooled.get(&pid).or_else(|| self.st.people.get(pid).map(|p| &p.econ))
    }
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs {
        let lt = self.st.clock_of(pid).local(Instant::at_minute(pm));
        let ref_income = self.st.people.get(pid).and_then(|p| self.st.sites.get(p.core.site)).map(|s| s.ref_income).unwrap_or_default();
        PlanInputs { ref_income, cal: crate::time::week_calendar(self.st.seed), day: lt.day, minute: lt.minute, day_minutes: lt.day_minutes, to_wake: None, to_shift_end: None }
    }
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let (out, ev) = action::run(self.st, self.or, self.exec, req, Some(Instant::at_minute(at)));
        self.events.extend(ev);
        if out.n > 0 {
            self.repool(pid);
        }
        if out.n > 0 {
            Ok(out.cost.minutes)
        } else {
            Err(out.code().map(|c| c.as_str().to_string()).unwrap_or_else(|| "refused".to_string()))
        }
    }
}

/// Runs NPC turns due at or before `clock`, at most `limit`, in `(busy_until, id)` order. The
/// world clock never moves here. Returns the number of turns taken.
pub fn run_npcs(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, clock: Instant, limit: usize) -> (usize, Vec<SimEvent>) {
    let ids = actors(st, None);
    let mut plans: BTreeMap<PersonId, Plan> = ids.iter().filter_map(|id| st.people.get(*id).map(|p| (*id, p.plan.clone()))).collect();
    let before: BTreeMap<PersonId, i64> = plans.iter().map(|(id, p)| (*id, p.busy_until)).collect();
    let (turns, events) = {
        let pooled = Daily::pool(st, &ids);
        let mut w = Daily { st: &mut *st, or, exec, events: Vec::new(), actors: ids, pooled };
        let rep = we_mind::step_people(&mut w, &mut plans, clock.minute().0, limit, &or.mind);
        (rep.turns, w.events)
    };
    for (id, plan) in plans {
        let old = before.get(&id).copied();
        let Some(p) = st.people.get_mut(id) else { continue };
        if !p.core.alive {
            continue;
        }
        let changed = old != Some(plan.busy_until);
        // A squad or custody assigned during the step wins over the scheduler's label.
        let keep_where = p.ext.squad.is_some();
        let where_ = p.plan.where_;
        p.plan = plan;
        if keep_where {
            p.plan.where_ = where_;
        }
        if changed {
            st.schedule_wake(id, old);
        }
    }
    (turns, events)
}

/// Explicit NPC step (w1 3.9 `step_people`): `limit` outside 1..=64 is an error.
pub fn step_people(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, limit: usize) -> SimResult<(usize, Vec<SimEvent>)> {
    if !(1..=STEP_MAX).contains(&limit) {
        return Err(bad("limit", "1..=64"));
    }
    let now = st.now;
    Ok(run_npcs(st, or, exec, now, limit))
}

#[cfg(test)]
mod sleep_tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::tests::{oracles, req, site_a, world};
    use we_core::id::ActorId;
    use we_core::time::Span;
    use we_mind::agency::choose::{RESTED_MIN, WAKING_DAY};

    /// People who decide for themselves sleep one night a day (s07 3.10), not a second one because
    /// they woke before the night window closed.
    #[test]
    fn people_sleep_about_eight_hours_a_day() {
        const DAYS: i64 = 10;
        let or = oracles(true);
        for seed in [44, 45, 46] {
            let (mut st, _) = world(seed, &or);
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, DAYS * 1440).expect("advance");
            let people: Vec<PersonId> = st.residents(site_a()).into_iter().filter(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive && p.core.born < Instant::at_minute(10_000))).collect();
            assert!(!people.is_empty(), "seed {seed}");
            for me in people {
                let slept: i64 = ev
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action { actor, verb, done: true, cost, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep" => Some(i64::from(cost.minutes)),
                        _ => None,
                    })
                    .sum();
                let hours = slept as f64 / 60.0 / DAYS as f64;
                assert!((6.5..=9.5).contains(&hours), "seed {seed} {me:?}: {hours} h a day");
            }
        }
    }

    /// The view tells a night slept off from one that was broken off, though both have just ended.
    #[test]
    fn the_view_knows_whether_the_night_was_slept_off() {
        let or = oracles(true);
        let (mut st, ids) = world(41, &or);
        let me = ids[3];
        let bed = st.now;
        let pressure = |st: &WorldState, at: Instant| agent_view(st, &or, &ids, me, at.minute().0).sleep_pressure_min.expect("a body");
        let evening = pressure(&st, bed);
        assert!(evening > RESTED_MIN && evening <= WAKING_DAY, "{evening}");
        let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
        assert!(out.done, "{:?}", out.verdict);
        let woken = bed.saturating_add(Span::hours(1));
        assert_eq!(pressure(&st, woken), evening, "he still sleeps");
        assert!(pressure(&st, bed.saturating_add(Span::minutes(i64::from(out.cost.minutes)))) < 60);
        crate::daily::catch_up_person(&mut st, &or, me, woken);
        let ctx = st.step_ctx(me, woken);
        st.people.get_mut(me).and_then(|p| p.body.as_mut()).expect("a body").wake(we_body::types::Cause::Forced, &ctx, &or.body, &mut Vec::new());
        let left = pressure(&st, woken);
        assert!(left >= RESTED_MIN && left < evening, "{left}");
    }
}
