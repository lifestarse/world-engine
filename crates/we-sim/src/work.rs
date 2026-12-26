//! Work attendance bridge (w1 3.25): judges the previous local day from the persisted
//! `arrived_work` field (fixes w1 7.14) exactly once per day (fixes w1 7.5).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::effect::{Effect, ObligationOp, Party};
use we_core::id::{ActorId, SiteId};
use we_core::time::{Instant, LocalDay, Span};
use we_mind::person::work::{attendance, JobState, WorkEvent};

/// Judges local day `day` for every employed resident with a shift that began when the person already
/// decided for itself (`PlanExt::acts_from`). Who was in custody when the shift began is not judged.
pub fn judge_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let cal = crate::time::week_calendar(st.seed);
    let day_min = st.sites.get(site).map(|s| s.day_min).unwrap_or(1440);
    let active = st.sites.get(site).is_some_and(|s| s.lod == we_core::sched::Lod::Active || s.lod == we_core::sched::Lod::Scene);
    if !active {
        // Off-screen days are lived by the background summary; attendance is not judged (no place events).
        return out;
    }
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else { return out };
    for pid in st.residents(site) {
        let held_since = crate::law::held_since(st, pid);
        let mut fx: Vec<Effect> = Vec::new();
        let mut row = None;
        let mut incidents = Vec::new();
        let mut unpaid: Option<(Party, i64)> = None;
        // Where the person is is known only through place events (w1 3.25, line 1215): a person
        // the world has not placed, or whose job has no workplace to arrive at, is "unknown": the
        // day is not judged (integration v2, spec-world:WSPEC-10).
        let placed = st.whereabouts.where_is(ActorId::Person(pid)).is_some();
        let mut unknown = false;
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.squad.is_some() || p.scene_held.is_some() {
                continue;
            }
            let Some(job) = p.econ.job.as_ref() else { continue };
            let Some(shift) = job.shift.filter(|_| job.state == JobState::Employed) else { continue };
            let workday = cal.is_workday(day, job.workdays);
            if !workday {
                continue;
            }
            let begins = clock.day_start(day).saturating_add(Span::minutes(i64::from(shift.start)));
            // DECISIONS 66: a prisoner cannot come to work. The law step also runs at the end of a scene, so an
            // arrest can fall inside `day`: who was still free when the shift began is judged. The law step of
            // this midnight comes after the attendance, so who is about to be freed is still held here.
            if held_since.is_some_and(|since| since <= begins) {
                continue;
            }
            if job.place.is_none() || !placed {
                unknown = true;
            } else if begins < p.ext.acts_from {
                // DECISIONS 66: when the shift began the person did not decide for itself yet (the end of a
                // skip, a site that came into focus, a discharge, a release, a newcomer), so it could not come
                // in time.
                continue;
            }
        }
        if unknown {
            out.extend(st.gap("sim.work.no_place_events", format!("{pid:?}")));
            continue;
        }
        if let Some(p) = st.people.get_mut(pid) {
            let arrived = match p.ext.arrived_work {
                Some((d, m)) if d == day => Some(m),
                _ => None,
            };
            // Cash on hand: a fine takes at most what the person holds (the engine refuses an
            // overdraft); the rest is owed (below).
            let mut cash = p.econ.wallet.cash.0.max(0);
            let Some(job) = p.econ.job.as_mut() else { continue };
            let workday = true;
            let hirer = job.hirer;
            let events = attendance(job, arrived, workday, hirer, day_min, &or.mind.work);
            let mut fired = false;
            for e in events {
                match &e {
                    WorkEvent::Deduction { effect: Effect::Money { from, to, amount }, .. } => {
                        let take = amount.0.min(cash);
                        if take > 0 {
                            cash -= take;
                            fx.push(Effect::Money { from: *from, to: *to, amount: we_core::units::Money(take) });
                        }
                        // The part of the fine the worker cannot pay is owed, not forgiven
                        // (integration v2, stubs:S8).
                        if amount.0 > take {
                            unpaid = Some((*to, amount.0 - take));
                        }
                    }
                    WorkEvent::Deduction { effect, .. } => fx.push(effect.clone()),
                    WorkEvent::Fired { .. } => fired = true,
                    _ => {}
                }
                // Late, absent, displeasure, deduction, warning, fired: every incident is in the journal.
                incidents.push(SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(we_mind::events::WorkIncident { event: e })));
            }
            if fired {
                p.econ.dues.retain(|d| d.kind != we_mind::person::money::IncomeKind::Wage);
            }
            row = Some(SimEvent::Attendance { who: pid, day, arrived, strikes: job.strikes, fired });
        }
        if let Some((to, short)) = unpaid {
            // Owed to a boss who is a person: an obligation (s07 obligations); owed to the world
            // (a hirer outside the simulation): a recorded shortfall.
            if let Party::Person(boss) = to {
                if boss != pid {
                    let id = we_contracts::keys::ObligationId(st.obligations.next.max(1));
                    fx.push(Effect::Obligation { op: ObligationOp::Create { id, debtor: Party::Person(pid), creditor: to, amount: we_core::units::Money(short), due: None } });
                }
            }
            incidents.push(SimEvent::FineUnpaid { who: pid, to, amount: we_core::units::Money(short) });
        }
        if !fx.is_empty() {
            match apply_effects(st, or, &fx, None, at) {
                Ok(ev) => out.extend(ev),
                Err(e) => out.extend(st.gap("sim.work.deduction_failed", e)),
            }
        }
        out.extend(incidents);
        out.extend(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::effect::Location;
    use we_core::id::{PersonId, PlaceId};
    use we_core::sched::Lod;
    use crate::law::{accept, in_custody, step, surrender, LawCase, LawStep, LawStepKind, RawCase};
    use crate::state::ControlKind;
    use we_contracts::effect::OffenceKind;
    use we_mind::person::work::{Shift, WeekMask};
    use we_society::culture::LawCode;

    /// The days `who` was judged for.
    fn judged(ev: &[SimEvent], who: PersonId) -> Vec<LocalDay> {
        ev.iter().filter_map(|e| match e {
            SimEvent::Attendance { who: w, day, .. } if *w == who => Some(*day),
            _ => None,
        }).collect()
    }

    fn run(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<SimEvent> {
        crate::daily::advance(st, or, &mut NoExecutor, until).expect("advance")
    }

    /// A worker of an Active site who stands at home, works the middle third of every day and is to go to prison
    /// for what he does now. `held`: he is in custody for it already; else the guard comes at once.
    fn offender(or: &WorldOracles, control: ControlKind) -> (WorldState, PersonId, impl Fn(&mut WorldState, bool)) {
        let (mut st, ids) = world(51, or);
        let (me, victim) = (ids[0], ids[1]);
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        st.set_control(me, control).expect("control");
        st.sites.get_mut(site_a()).expect("site").law_code = Some(LawCode::Codified);
        let now = st.now;
        let day_minutes = st.clock_of(me).local(now).day_minutes;
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(PlaceId(61));
        let job = p.econ.job.as_mut().expect("job");
        job.place = Some(PlaceId(60));
        job.workdays = WeekMask(0x7f);
        job.shift = Shift::new(day_minutes / 3, day_minutes * 2 / 3, day_minutes);
        apply_effects(&mut st, or, &[Effect::Move { who: ActorId::Person(me), to: Location { place: PlaceId(61), pos: None } }], None, now).expect("move");
        let offend = move |st: &mut WorldState, held: bool| {
            let now = st.now;
            let raw = RawCase { at: now, kind: OffenceKind::Tortured, actor: me, victim: Some(victim), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
            let steps = vec![if held { LawStep { kind: LawStepKind::Rumor, after: None } } else { LawStep { kind: LawStepKind::Guard, after: Some(Span::ZERO) } }];
            let held_day = held.then(|| st.clock_of(me).local(now).day);
            st.society.cases.push(LawCase { n: 1, raw, site: site_a(), steps, done: Vec::new(), held, held_day, sentence: None, fine: None, release_day: None, death: false, closed: false });
            if held {
                st.society.captives.insert(me, accept("guard", surrender(me, "", now), now).expect("held"));
            }
        };
        (st, me, offend)
    }

    /// far-skip-rollup#40, DECISIONS 66: a site comes into focus an hour after the start of a shift. Nobody
    /// could come in time, so that day has no judgement; the next one has.
    #[test]
    fn a_shift_that_began_before_the_focus_is_not_judged() {
        let or = oracles(true);
        let (mut st, ids) = world(40, &or);
        let me = ids[0];
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(PlaceId(61));
        let job = p.econ.job.as_mut().expect("job");
        job.place = Some(PlaceId(60));
        let (shift, workdays) = (job.shift.expect("a shift"), job.workdays);
        let now = st.now;
        apply_effects(&mut st, &or, &[Effect::Move { who: ActorId::Person(me), to: Location { place: PlaceId(61), pos: None } }], None, now).expect("move");

        let clock = st.clock_of(me);
        let cal = crate::time::week_calendar(st.seed);
        let today = clock.local(now).day.0;
        let next = |d: LocalDay| LocalDay(d.0 + 1);
        let day = (today + 1..today + 15).map(LocalDay).find(|d| cal.is_workday(*d, workdays) && cal.is_workday(next(*d), workdays)).expect("two workdays in a row");
        let begins = clock.day_start(day).saturating_add(Span::minutes(i64::from(shift.start)));
        let strikes = |st: &WorldState| st.people.get(me).and_then(|p| p.econ.job.as_ref()).expect("job").strikes;

        st.set_site_lod(site_a(), Lod::Background).expect("lod");
        run(&mut st, &or, begins.saturating_add(Span::hours(1)));
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        let ev = run(&mut st, &or, clock.day_start(next(day)));
        assert_eq!(judged(&ev, me), Vec::<LocalDay>::new());
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::FineUnpaid { .. } | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_)))), "{ev:?}");
        assert_eq!(strikes(&st), 0);

        let ev = run(&mut st, &or, clock.day_start(LocalDay(day.0 + 2)));
        assert_eq!(judged(&ev, me), [next(day)]);
    }

    /// DECISIONS 66: a worker in prison on an Active site is not absent from work, up to and with the last day
    /// before the release, whoever drives him. The first day in freedom is judged again.
    #[test]
    fn a_prisoner_is_not_absent_from_work() {
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        or.mind.work.fire_after = Some(2);
        for control in [ControlKind::Npc, ControlKind::External(we_contracts::keys::ControllerId(1))] {
            let (mut st, me, offend) = offender(&or, control);
            offend(&mut st, true);
            let clock = st.clock_of(me);

            // The court sits at the first midnight; the sentence ends three days later.
            let free_day = LocalDay(clock.local(st.now).day.0 + 4);
            let ev = run(&mut st, &or, clock.day_start(free_day));
            assert!(!in_custody(&st, me) && st.society.cases[0].closed, "{control:?}: released");
            assert_eq!(judged(&ev, me), Vec::<LocalDay>::new(), "{control:?}");
            assert!(!ev.iter().any(|e| matches!(e, SimEvent::FineUnpaid { .. } | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_)))), "{control:?}: {ev:?}");
            let job = st.people.get(me).and_then(|p| p.econ.job.as_ref()).expect("job");
            assert_eq!((job.strikes, job.state), (0, JobState::Employed), "{control:?}");

            let ev = run(&mut st, &or, clock.day_start(LocalDay(free_day.0 + 1)));
            assert_eq!(judged(&ev, me), [free_day], "{control:?}");
        }
    }

    /// DECISIONS 66: the law step at the end of a scene arrests in the middle of a day. Who was free when his
    /// shift began and did not come is absent on that day, and only on that day.
    #[test]
    fn an_arrest_after_the_start_of_the_shift_leaves_the_day_judged() {
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        for (minutes, absent) in [(-1, false), (0, false), (1, true)] {
            let (mut st, me, offend) = offender(&or, ControlKind::External(we_contracts::keys::ControllerId(1)));
            let clock = st.clock_of(me);
            let day = LocalDay(clock.local(st.now).day.0 + 1);
            let shift = st.people.get(me).and_then(|p| p.econ.job.as_ref()).and_then(|j| j.shift).expect("a shift");
            let at = clock.day_start(day).saturating_add(Span::minutes(i64::from(shift.start) + minutes));
            run(&mut st, &or, at);
            offend(&mut st, false);
            step(&mut st, &or, site_a(), day, at);
            assert!(in_custody(&st, me), "{minutes}: arrested");

            let ev = run(&mut st, &or, clock.day_start(LocalDay(day.0 + 1)));
            assert_eq!(judged(&ev, me), if absent { vec![day] } else { vec![] }, "{minutes}");
            let ev = run(&mut st, &or, clock.day_start(LocalDay(day.0 + 2)));
            assert!(in_custody(&st, me), "{minutes}: in prison");
            assert_eq!(judged(&ev, me), Vec::<LocalDay>::new(), "{minutes}");
        }
    }

    /// DECISIONS 66: a scene that ends just past a midnight runs the law step before the daily pipeline of that
    /// midnight. Who is freed by it was in prison on the day the pipeline then judges.
    #[test]
    fn a_release_before_the_attendance_leaves_the_last_day_of_custody_out() {
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        for control in [ControlKind::Npc, ControlKind::External(we_contracts::keys::ControllerId(1))] {
            let (mut st, me, offend) = offender(&or, control);
            offend(&mut st, true);
            let clock = st.clock_of(me);
            let free_day = LocalDay(clock.local(st.now).day.0 + 4);
            let midnight = clock.day_start(free_day);
            run(&mut st, &or, midnight.saturating_add(Span::minutes(-1)));
            assert!(in_custody(&st, me), "{control:?}: in prison");
            step(&mut st, &or, site_a(), free_day, midnight.saturating_add(Span::seconds(5)));
            assert!(!in_custody(&st, me), "{control:?}: released");

            let ev = run(&mut st, &or, midnight);
            assert_eq!(judged(&ev, me), Vec::<LocalDay>::new(), "{control:?}");
            let ev = run(&mut st, &or, clock.day_start(LocalDay(free_day.0 + 1)));
            assert_eq!(judged(&ev, me), [free_day], "{control:?}");
        }
    }
}
