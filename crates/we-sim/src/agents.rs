//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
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
        .filter(|(_, p)| site.is_none_or(|s| s == p.core.site))
        .filter(|(_, p)| st.sites.get(p.core.site).is_some_and(|s| s.lod == Lod::Active))
        .filter(|(id, _)| crate::contacts::goes_about(st, *id))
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

/// spec-world:WSPEC-06 through the real queue. `role_road_minutes` has its own test
/// (`tests_v2::wspec06_roles_pay_their_road`), which passes whether or not the queue asks for the
/// road. These tests fail without the `road_minutes` override of `impl DailyWorld for Daily`: the
/// default of the trait is 0, so every request would run at the decision minute.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::tests::{oracles, world};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, Location};
    use we_core::id::{ActorId, PlaceId};
    use we_mind::agency::queue::AgencyEvent;
    use we_mind::person::work::{Shift, WeekMask};

    const HOME: PlaceId = PlaceId(71);
    const WORK: PlaceId = PlaceId(70);
    /// Every way of the site in minutes, and the whole minutes a walker pays for it.
    const ROAD: f64 = 17.4;
    const PAID: i64 = 18;

    /// Every way of the site takes the same time.
    struct Road(f64);
    impl crate::oracles::RoadOracle for Road {
        fn road_minutes(&self, _: PersonId, _: SiteId, _: PlaceId, _: PlaceId) -> Option<f64> {
            Some(self.0)
        }
    }

    /// A cook who decides now, with no need and nothing owed, standing at `stands`; the shift begins
    /// in `to_shift` minutes, today is a workday, and nobody else has a turn for a day.
    fn worker(road: f64, to_shift: u32, stands: PlaceId) -> (WorldState, WorldOracles, PersonId) {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(Road(road)));
        let (mut st, ids) = world(27, &or);
        let me = ids[0];
        let now = st.now;
        let lt = st.clock_of(me).local(now);
        for id in ids.iter().filter(|id| **id != me) {
            st.people.get_mut(*id).expect("neighbour").plan.busy_until = now.minute().0 + 1440;
        }
        let p = st.people.get_mut(me).expect("me");
        assert_eq!(p.plan.busy_until, now.minute().0, "the turn is due now");
        p.ext.home = Some(HOME);
        let job = p.econ.job.as_mut().expect("a cook has a job");
        job.place = Some(WORK);
        job.shift = Shift::new(lt.minute + to_shift, lt.minute + to_shift + 480, lt.day_minutes);
        job.workdays = WeekMask(0x7f);
        let stand = [Effect::Move { who: ActorId::Person(me), to: Location { place: stands, pos: None } }];
        crate::effects::apply_effects(&mut st, &or, &stand, None, now).expect("move");
        (st, or, me)
    }

    /// What one turn did; all minutes count from the decision.
    #[derive(Debug, PartialEq)]
    struct Turn {
        verb: String,
        start: i64,
        end: i64,
        busy: i64,
        place: Option<PlaceId>,
    }

    fn turn(verb: &str, start: i64, end: i64, busy: i64, place: PlaceId) -> Turn {
        Turn { verb: verb.to_string(), start, end, busy, place: Some(place) }
    }

    /// The one turn of `me` that `run_npcs` takes at the present minute.
    fn take_turn(st: &mut WorldState, or: &WorldOracles, me: PersonId) -> Turn {
        let now = st.now;
        let pm = now.minute().0;
        let (turns, ev) = run_npcs(st, or, &mut NoExecutor, now, 8);
        assert_eq!(turns, 1, "only this person is due");
        let acts: Vec<(String, i64, i64)> = ev
            .iter()
            .filter_map(|e| match e {
                SimEvent::Action { actor, verb, done: true, start, end, .. } if *actor == ActorId::Person(me) => Some((verb.as_str().to_string(), start.minute().0 - pm, end.minute().0 - pm)),
                _ => None,
            })
            .collect();
        assert_eq!(acts.len(), 1, "{ev:?}");
        let (verb, start, end) = acts.into_iter().next().expect("one action");
        let busy = st.people.get(me).expect("me").plan.busy_until - pm;
        Turn { verb, start, end, busy, place: st.whereabouts.place_of(ActorId::Person(me)) }
    }

    /// A worker at home whose shift runs already: the work starts at the decision minute plus the
    /// road, and the slot covers both. With a road of 0 the same world starts the work at once, so the
    /// 18 minutes come from the road alone. Without the override both runs start at 0.
    #[test]
    fn wspec06_the_queue_runs_work_at_pm_plus_road() {
        for (road, paid) in [(ROAD, PAID), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            assert_eq!(take_turn(&mut st, &or, me), turn("work", paid, paid + 240, paid + 240, WORK), "road {road}");
        }
    }

    /// The shift begins in 18 minutes and the road takes 18: the person leaves now and arrives in the
    /// first minute of the shift. Without the override the work is asked for before the shift, is
    /// refused (`place.closed`), and the person does something else.
    #[test]
    fn wspec06_who_leaves_in_time_starts_with_the_shift() {
        let (mut st, or, me) = worker(ROAD, PAID as u32, HOME);
        let today = st.clock_of(me).local(st.now).day;
        assert_eq!(take_turn(&mut st, &or, me), turn("work", PAID, PAID + 240, PAID + 240, WORK));
        let p = st.people.get(me).expect("me");
        let begins = p.econ.job.as_ref().and_then(|j| j.shift).expect("shift").start;
        assert_eq!(p.ext.arrived_work, Some((today, begins)), "the attendance record is the arrival");
    }

    /// The way home is paid like the way to work, and a role done where the person stands starts at
    /// the decision minute although every way takes 18 minutes.
    #[test]
    fn wspec06_only_a_role_done_elsewhere_waits_for_the_road() {
        // at work already
        let (mut st, or, me) = worker(ROAD, 0, WORK);
        assert_eq!(take_turn(&mut st, &or, me), turn("work", 0, 240, 240, WORK));
        // thirst is met on the spot (a slot is at least 30 minutes)
        for stands in [HOME, WORK] {
            let (mut st, or, me) = worker(ROAD, 0, stands);
            let pm = st.now.minute().0;
            st.people.get_mut(me).expect("me").ext.last_drink = pm - 1000;
            assert_eq!(take_turn(&mut st, &or, me), turn("drink", 0, 5, 30, stands));
        }
        // sleep is at home
        for (stands, paid) in [(HOME, 0), (WORK, PAID)] {
            let (mut st, or, me) = worker(ROAD, 0, stands);
            let pm = st.now.minute().0;
            st.people.get_mut(me).expect("me").ext.woke = pm - 2000;
            assert_eq!(take_turn(&mut st, &or, me), turn("sleep", paid, paid + 480, paid + 480, HOME));
        }
    }

    /// The queue's own report over the `Daily` world: `Chosen` keeps the decision minute, and its
    /// minutes are the road plus the work.
    #[test]
    fn wspec06_the_chosen_minutes_include_the_road() {
        for (road, paid) in [(ROAD, 18), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            let pm = st.now.minute().0;
            let ids = actors(&st, None);
            let mut plans = BTreeMap::from([(me, st.people.get(me).expect("me").plan.clone())]);
            let pooled = Daily::pool(&st, &ids);
            let mut w = Daily { st: &mut st, or: &or, exec: &mut NoExecutor, events: Vec::new(), actors: ids, pooled };
            let rep = we_mind::step_people(&mut w, &mut plans, pm, 8, &or.mind);
            let verb = VerbKey::new("work").expect("verb");
            assert_eq!(rep.events, vec![AgencyEvent::Chosen { pid: me, verb, role: Some(Role::Work), target: None, pm, minutes: paid + 240 }], "road {road}");
            assert_eq!(plans[&me].busy_until, pm + i64::from(paid) + 240, "road {road}");
        }
    }
}
