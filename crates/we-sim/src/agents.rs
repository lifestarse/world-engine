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

struct Daily<'a> {
    st: &'a mut WorldState,
    or: &'a WorldOracles,
    exec: &'a mut dyn ActExecutor,
    events: Vec<SimEvent>,
    actors: Vec<PersonId>,
}

impl DailyWorld for Daily<'_> {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        let at = Instant::at_minute(pm);
        let lt = self.st.clock_of(pid).local(at);
        let cal = crate::time::week_calendar(self.st.seed);
        let p = self.st.people.get(pid);
        let job = p.and_then(|p| p.econ.job.as_ref()).filter(|j| j.employed());
        let since = |m: i64| Some((pm - m).clamp(0, i64::from(u32::MAX)) as u32);
        let cfg = &self.or.mind;
        let site = p.map(|p| p.core.site);
        let rent_overdue = p.and_then(|p| p.econ.home.as_ref()).filter(|h| h.rent.0 > 0 && lt.day >= h.paid_to).map(|h| ((lt.day.0 - h.paid_to.0).max(0) as u64 * u64::from(lt.day_minutes)).min(u64::from(u32::MAX)) as u32);
        AgentView {
            id: pid,
            seed: self.st.seed,
            pm,
            day_minutes: lt.day_minutes,
            workday: job.is_some_and(|j| cal.is_workday(lt.day, j.workdays)),
            shift_std: crate::time::shift_with_road(job.and_then(|j| j.shift.as_ref()).map(|s| s.to_std(lt.day_minutes)), road_lead(self.st, self.or, pid), lt.day_minutes),
            awake_min: p.and_then(|p| since(p.ext.woke)),
            food_min: p.and_then(|p| since(p.ext.last_meal)),
            drink_min: p.and_then(|p| since(p.ext.last_drink)),
            mood_p: p.map(|p| p.mind.mood_at(we_mind::mind::mood::temper(self.st.seed, pid), pm, &cfg.mood).0).unwrap_or(0),
            // Filled by the queue from the live plan (the stored plan is stale inside a step).
            last: None,
            partners: self.actors.iter().copied().filter(|o| *o != pid && self.st.people.get(*o).map(|x| x.core.site) == site).collect(),
            refused: Default::default(),
            traits: None,
            stress: p.map(|p| p.mind.stress_at(pm, &cfg.mood)).unwrap_or(0),
            wash_min: p.and_then(|p| since(p.ext.last_wash)),
            talk_min: p.and_then(|p| since(p.ext.last_talk)),
            rent_overdue_min: rent_overdue,
            fear: p.map(|p| p.mind.fear.v).unwrap_or(0.0),
            partner_close: BTreeMap::new(),
        }
    }
    fn local_minute(&self, pid: PersonId, pm: i64) -> u32 {
        self.st.clock_of(pid).local(Instant::at_minute(pm)).minute
    }
    fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
        default_verbs(self.or.mind.agency.planner)
    }
    fn econ(&self, pid: PersonId) -> Option<&Econ> {
        self.st.people.get(pid).map(|p| &p.econ)
    }
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs {
        let lt = self.st.clock_of(pid).local(Instant::at_minute(pm));
        let ref_income = self.st.people.get(pid).and_then(|p| self.st.sites.get(p.core.site)).map(|s| s.ref_income).unwrap_or_default();
        PlanInputs { ref_income, cal: crate::time::week_calendar(self.st.seed), day: lt.day, minute: lt.minute, day_minutes: lt.day_minutes, to_wake: None, to_shift_end: None }
    }
    fn run(&mut self, _pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let (out, ev) = action::run(self.st, self.or, self.exec, req, Some(Instant::at_minute(at)));
        self.events.extend(ev);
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
        let mut w = Daily { st: &mut *st, or, exec, events: Vec::new(), actors: ids };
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
