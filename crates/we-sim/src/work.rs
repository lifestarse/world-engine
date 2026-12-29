//! Work attendance bridge (w1 3.25): judges the previous local day from the persisted
//! `arrived_work` field (fixes w1 7.14) exactly once per day (fixes w1 7.5).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::law::held_at;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, ObligationOp, Party};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{DayClock, Instant, LocalDay, Span};
use we_core::units::Money;
use we_mind::person::work::{attendance, Job, JobState, Shift, WorkEvent};

/// The instant the shift of local day `day` begins, or the day itself for who has no shift.
fn shift_begins(clock: DayClock, day: LocalDay, shift: Option<Shift>) -> Instant {
    clock
        .day_start(day)
        .saturating_add(Span::minutes(shift.map_or(0, |s| i64::from(s.start))))
}

/// \[NEW\] What kept a person from the work of a local day.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoWork {
    /// He was held when his shift began.
    Custody,
    /// He served in the war of his country.
    Service,
    /// His body could not do a shift (`unfit`).
    Unfit,
    /// His workplace was too damaged to work in (`wide::closed_on`).
    Closed,
    /// He buried somebody (`burial::settle`).
    Burial,
    /// It was too hot for his body to work (`daily::step_sheltered`).
    Heat,
}

/// \[NEW\] \[unverified\] A leg, or both arms, that bear less than this share of their strength keep a person from work.
const WORK_LIMB_MIN: f64 = 0.5;

/// \[NEW\] Whether the body of a person cannot do a shift now: unconscious, a leg that does not carry him to a workplace,
/// no arm to work with, or gravely ill. False without a body.
pub fn unfit(st: &WorldState, or: &WorldOracles, pid: PersonId) -> bool {
    use we_core::scale::BodyPart;
    let Some(p) = st.people.get(pid) else {
        return false;
    };
    let Some(b) = p.body.as_ref() else {
        return false;
    };
    let away = p.econ.job.as_ref().is_some_and(|j| j.place.is_some());
    let mut f = we_body::injury::part_factors(&b.wounds);
    for lost in &b.lost_parts {
        f[*lost as usize] = 0.0;
    }
    let part = |x: BodyPart| f[x as usize];
    let legs = part(BodyPart::LeftLeg).min(part(BodyPart::RightLeg));
    let arms = part(BodyPart::LeftArm).max(part(BodyPart::RightArm));
    let grave = b.illnesses.iter().any(|i| {
        i.severe
            && or
                .body
                .illnesses
                .get(&i.id)
                .is_some_and(|s| i.stage(s, b.now_min()) == we_body::illness::Stage::Sick)
    });
    !b.vit.conscious() || (away && legs < WORK_LIMB_MIN) || arms < WORK_LIMB_MIN || grave
}

/// \[NEW\] A post somebody can take: the work, what it brings, and who works there already.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Post {
    pub job: Job,
    pub income: Money,
    pub beside: PersonId,
}

/// \[NEW\] How many of the people of a settlement work in each trade.
pub(crate) fn trades_of(st: &WorldState, ids: &[PersonId]) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for job in ids
        .iter()
        .filter_map(|x| st.people.get(*x)?.econ.job.as_ref())
        .filter(|j| j.employed())
    {
        *out.entry(job.occupation.clone()).or_insert(0) += 1;
    }
    out
}

/// \[NEW\] Who of `ids` works in a trade at a place that stands, the first by id; one who works at home only when nobody
/// has a workplace.
pub(crate) fn mate_of(st: &WorldState, ids: &[PersonId], trade: &str) -> Option<PersonId> {
    let works = |id: &PersonId| -> Option<Option<PlaceId>> {
        let p = st.people.get(*id)?;
        let j = p
            .econ
            .job
            .as_ref()
            .filter(|j| j.employed() && j.occupation == trade)?;
        let ruined = j
            .place
            .is_some_and(|w| crate::hazards::place_ruined(st, p.core.site, w));
        (!ruined).then_some(j.place)
    };
    let placed = ids.iter().find(|i| matches!(works(i), Some(Some(_))));
    placed
        .or_else(|| ids.iter().find(|i| works(i).is_some()))
        .copied()
}

/// \[NEW\] The economy a person of this trade starts with, drawn as at his creation, at the workplace and for the hirer of
/// `mate`. None = he lives nowhere; Err = the draw was refused.
pub(crate) fn econ_of_trade(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    occupation: Option<&str>,
    mate: Option<PersonId>,
    at: Instant,
) -> Option<Result<we_mind::Econ, we_mind::MindError>> {
    let s = st.sites.get(st.people.get(pid)?.core.site)?;
    let lt = s.clock(st.epoch).local(at);
    let there = mate.and_then(|m| st.people.get(m)?.econ.job.as_ref());
    let start = we_mind::person::work::StartEcon {
        seed: st.seed,
        pid,
        day: lt.day,
        day_minutes: lt.day_minutes,
        median: s.ref_income,
        occupation,
        workplace: there.and_then(|j| j.place),
        hirer: there.map_or(Party::World, |j| j.hirer),
        landlord: Party::World,
        home: None,
        money: s.tech >= we_contracts::genesis::TechTier::Bronze,
        given: None,
    };
    Some(we_mind::person::work::start_econ(&start, &or.mind.work))
}

/// \[NEW\] The post a person without work finds in his settlement at `at`: in his own trade when somebody works in it there,
/// else in one drawn by how many work in each (`pick_occupation`). None = he has work, is too young for it, or nobody
/// works there. The world counts no free posts: wherever people work, one more finds a place \[unverified\].
pub fn open_post(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<Post> {
    let p = st.people.get(pid).filter(|p| p.core.alive)?;
    if p.econ.job.as_ref().is_some_and(Job::employed) {
        return None;
    }
    let tech = st.sites.get(p.core.site)?.tech;
    let kind = crate::life::kind_or_human(or, p.core.species);
    if p.core.age_years(at) < kind.years(crate::life::work_age_y(tech)) {
        return None;
    }
    let ids: Vec<PersonId> = st
        .residents(p.core.site)
        .into_iter()
        .filter(|o| *o != pid)
        .collect();
    let own = p.core.occupation.as_deref();
    let (trade, beside) = own
        .and_then(|t| Some((t.to_string(), mate_of(st, &ids, t)?)))
        .or_else(|| {
            let demand = trades_of(st, &ids);
            let t = we_mind::person::work::pick_occupation(st.seed, pid, &demand)?;
            Some((t.to_string(), mate_of(st, &ids, t)?))
        })?;
    let econ = econ_of_trade(st, or, pid, Some(&trade), Some(beside), at)?.ok()?;
    Some(Post {
        job: econ.job?,
        income: econ.income,
        beside,
    })
}

/// \[NEW\] He takes the post: from now on it is his work. False = he has work meanwhile, or is no more.
pub fn take_post(st: &mut WorldState, pid: PersonId, post: &Post, at: Instant) -> bool {
    let day = st.clock_of(pid).local(at).day;
    let Some(p) = st
        .people
        .get_mut(pid)
        .filter(|p| p.core.alive && !p.econ.job.as_ref().is_some_and(Job::employed))
    else {
        return false;
    };
    let mut job = post.job.clone();
    // Paid from the day he begins.
    job.paid_to = job.paid_to.max(day);
    p.core.occupation = Some(job.occupation.clone());
    p.econ.job = Some(job);
    p.econ.income = post.income;
    true
}

/// What kept `pid` from the shift that began at `begins`, apart from his body.
fn kept(st: &WorldState, pid: PersonId, day: LocalDay, begins: Instant) -> Option<NoWork> {
    let ends = st.society.release_day(pid);
    if st
        .society
        .captives
        .get(&pid)
        .is_some_and(|c| held_at(c, begins))
        && ends.is_none_or(|e| day < e)
    {
        return Some(NoWork::Custody);
    }
    st.people
        .get(pid)?
        .ext
        .squad
        .as_ref()
        .map(|_| NoWork::Service)
}

/// \[NEW\] No work, no wage: the local day `day` does not count into the pay period of a resident of `site` who was kept
/// from his shift (`NoWork`). The reason is noted in `ext.no_work`, which the background day and the attendance read.
pub(crate) fn withhold(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay) {
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else {
        return;
    };
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let Some(job) = p.econ.job.as_ref() else {
            continue;
        };
        // The walls of his workplace are gone or being mended: asked before that day is repaired.
        let closed = job
            .place
            .is_some_and(|w| crate::wide::closed_on(st, site, w, day));
        // Written before this day was settled: a burial he took on, a heat that let nobody work.
        let noted = p
            .ext
            .no_work
            .filter(|(on, w)| *on == day && matches!(w, NoWork::Burial | NoWork::Heat))
            .map(|(_, w)| w);
        // Who came to work before he was hurt has worked that day.
        let came = p.ext.arrived_work.is_some_and(|(d, _)| d == day);
        let why = kept(st, pid, day, shift_begins(clock, day, job.shift))
            .or(closed.then_some(NoWork::Closed))
            .or(noted)
            .or_else(|| (!came && unfit(st, or, pid)).then_some(NoWork::Unfit));
        if let Some(p) = st.people.get_mut(pid) {
            if let Some(job) = p.econ.job.as_mut() {
                job.paid_to.0 += i64::from(why.is_some());
            }
            // A burial of a later day stays noted.
            let later = p.ext.no_work.filter(|(on, _)| *on > day);
            p.ext.no_work = why.map(|w| (day, w)).or(later);
        }
    }
}

/// \[NEW\] Who stood at his workplace when his shift of `day` began and has no arrival of that day came in time: he had not
/// left (or came before midnight). Runs before the hazard pass drops the trail of the day.
pub(crate) fn note_present(st: &mut WorldState, site: SiteId, day: LocalDay) {
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else {
        return;
    };
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let Some(job) = p
            .econ
            .job
            .as_ref()
            .filter(|j| j.state == JobState::Employed)
        else {
            continue;
        };
        let (Some(place), Some(shift)) = (job.place, job.shift) else {
            continue;
        };
        let begins = shift_begins(clock, day, Some(shift));
        if p.ext.arrived_work.is_some_and(|(d, _)| d >= day) || begins < p.ext.acts_from {
            continue;
        }
        if st.whereabouts.place_at(ActorId::Person(pid), begins) == Some(place) {
            if let Some(p) = st.people.get_mut(pid) {
                p.ext.arrived_work = Some((day, shift.start));
            }
        }
    }
}

/// Judges local day `day` for every employed resident with a shift that began when the person already
/// decided for itself (`PlanExt::acts_from`). Who was in custody when the shift began, served in a war or found his
/// workplace shut (`NoWork`) is not judged; a day of illness is a row without a strike or a fine. The wages of all
/// these days are withheld already (`withhold`).
pub fn judge_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let cal = crate::time::week_calendar(st.seed);
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min()) else {
        out.extend(st.gap(crate::state::UNKNOWN_SITE_GAP, format!("{site:?}")));
        return out;
    };
    let active = st.sites.get(site).is_some_and(|s| {
        s.lod == we_core::sched::Lod::Active || s.lod == we_core::sched::Lod::Scene
    });
    if !active {
        // Off-screen days are lived by the background summary; attendance is not judged (no place events).
        return out;
    }
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else {
        return out;
    };
    for pid in st.residents(site) {
        let captive = st.society.captives.get(&pid);
        let mut fx: Vec<Effect> = Vec::new();
        let mut row = None;
        let mut incidents = Vec::new();
        let mut unpaid: Option<(Party, i64)> = None;
        // Where the person is is known only through place events (w1 3.25, line 1215): a person
        // the world has not placed, or whose job has no workplace to arrive at, is "unknown": the
        // day is not judged (integration v2, spec-world:WSPEC-10).
        let placed = st.whereabouts.where_is(ActorId::Person(pid)).is_some();
        let mut unknown = false;
        let mut sick = false;
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.squad.is_some() || p.scene_held.is_some() {
                continue;
            }
            let Some(job) = p.econ.job.as_ref() else {
                continue;
            };
            let Some(shift) = job.shift.filter(|_| job.state == JobState::Employed) else {
                continue;
            };
            let workday = cal.is_workday(day, job.workdays);
            if !workday {
                continue;
            }
            let reason = p.ext.no_work.filter(|(d, _)| *d == day).map(|(_, why)| why);
            if reason.is_some_and(|why| why != NoWork::Unfit) {
                continue;
            }
            sick = reason.is_some();
            let begins = shift_begins(clock, day, Some(shift));
            // DECISIONS 66: a prisoner cannot come to work. The law step also runs at the end of a scene, so an
            // arrest can fall inside `day`, and a release between its end and this pass: only who was held when the
            // shift began is left out. His wage stops with it (`withhold`).
            if captive.is_some_and(|c| held_at(c, begins)) {
                continue;
            }
            if job.place.is_none() || !placed {
                unknown = true;
            } else if begins < p.ext.acts_from {
                // DECISIONS 66: when the shift began the person did not decide for itself yet (the end of a
                // skip, a site that came into focus, a discharge, a newcomer), so it could not come in time.
                continue;
            }
        }
        if unknown {
            out.extend(st.gap("sim.work.no_place_events", format!("{pid:?}")));
            continue;
        }
        if sick {
            let strikes = st
                .people
                .get(pid)
                .and_then(|p| p.econ.job.as_ref())
                .map_or(0, |j| j.strikes);
            out.push(SimEvent::Attendance {
                who: pid,
                day,
                arrived: None,
                strikes,
                fired: false,
                sick,
            });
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
            let Some(job) = p.econ.job.as_mut() else {
                continue;
            };
            let workday = true;
            let hirer = job.hirer;
            let events = attendance(job, arrived, workday, hirer, day_min, &or.mind.work);
            let mut fired = false;
            for e in events {
                match &e {
                    WorkEvent::Deduction {
                        effect: Effect::Money { from, to, amount },
                        ..
                    } => {
                        let take = amount.0.min(cash);
                        if take > 0 {
                            cash -= take;
                            fx.push(Effect::Money {
                                from: *from,
                                to: *to,
                                amount: we_core::units::Money(take),
                            });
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
                incidents.push(SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(
                    we_mind::events::WorkIncident { event: e },
                )));
            }
            if fired {
                p.econ
                    .dues
                    .retain(|d| d.kind != we_mind::person::money::IncomeKind::Wage);
            }
            row = Some(SimEvent::Attendance {
                who: pid,
                day,
                arrived,
                strikes: job.strikes,
                fired,
                sick,
            });
        }
        if let Some((to, short)) = unpaid {
            // Owed to a boss who is a person: an obligation (s07 obligations); owed to the world
            // (a hirer outside the simulation): a recorded shortfall.
            if let Party::Person(boss) = to {
                if boss != pid {
                    let id = we_contracts::keys::ObligationId(st.obligations.next.max(1));
                    fx.push(Effect::Obligation {
                        op: ObligationOp::Create {
                            id,
                            debtor: Party::Person(pid),
                            creditor: to,
                            amount: we_core::units::Money(short),
                            due: None,
                        },
                    });
                }
            }
            incidents.push(SimEvent::FineUnpaid {
                who: pid,
                to,
                amount: we_core::units::Money(short),
            });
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
    use crate::law::{in_custody, law_custody, step, LawCase, LawStep, LawStepKind, RawCase};
    use crate::state::ControlKind;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::effect::Location;
    use we_contracts::effect::OffenceKind;
    use we_core::id::PlaceId;
    use we_core::sched::Lod;
    use we_core::units::Money;
    use we_mind::person::work::WeekMask;
    use we_society::culture::LawCode;

    /// The days `who` was judged for.
    fn judged(ev: &[SimEvent], who: PersonId) -> Vec<LocalDay> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Attendance { who: w, day, .. } if *w == who => Some(*day),
                _ => None,
            })
            .collect()
    }

    fn run(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<SimEvent> {
        crate::daily::advance(st, or, &mut NoExecutor, until).expect("advance")
    }

    /// A worker of an Active site who stands at home, works the middle third of every day and is to go to prison
    /// for what he does now. `held`: he is in custody for it already; else the guard comes at once.
    fn offender(
        or: &WorldOracles,
        control: ControlKind,
    ) -> (WorldState, PersonId, impl Fn(&mut WorldState, bool)) {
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
        apply_effects(
            &mut st,
            or,
            &[Effect::Move {
                who: ActorId::Person(me),
                to: Location {
                    place: PlaceId(61),
                    pos: None,
                },
            }],
            None,
            now,
        )
        .expect("move");
        let offend = move |st: &mut WorldState, held: bool| {
            let now = st.now;
            let raw = RawCase::new(now, OffenceKind::Tortured, me, Some(victim), site_a());
            let steps = vec![if held {
                LawStep {
                    kind: LawStepKind::Rumor,
                    after: None,
                }
            } else {
                LawStep {
                    kind: LawStepKind::Guard,
                    after: Some(Span::ZERO),
                }
            }];
            let held_day = held.then(|| st.clock_of(me).local(now).day);
            st.society.cases.push(LawCase {
                held,
                held_day,
                ..LawCase::new(1, raw, steps)
            });
            if held {
                st.society.captives.insert(me, law_custody(me, now));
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
        apply_effects(
            &mut st,
            &or,
            &[Effect::Move {
                who: ActorId::Person(me),
                to: Location {
                    place: PlaceId(61),
                    pos: None,
                },
            }],
            None,
            now,
        )
        .expect("move");

        let clock = st.clock_of(me);
        let cal = crate::time::week_calendar(st.seed);
        let today = clock.local(now).day.0;
        let next = |d: LocalDay| LocalDay(d.0 + 1);
        let day = (today + 1..today + 15)
            .map(LocalDay)
            .find(|d| cal.is_workday(*d, workdays) && cal.is_workday(next(*d), workdays))
            .expect("two workdays in a row");
        let begins = clock
            .day_start(day)
            .saturating_add(Span::minutes(i64::from(shift.start)));
        let strikes = |st: &WorldState| {
            st.people
                .get(me)
                .and_then(|p| p.econ.job.as_ref())
                .expect("job")
                .strikes
        };

        st.set_site_lod(site_a(), Lod::Background).expect("lod");
        run(&mut st, &or, begins.saturating_add(Span::hours(1)));
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        let ev = run(&mut st, &or, clock.day_start(next(day)));
        assert_eq!(judged(&ev, me), Vec::<LocalDay>::new());
        assert!(
            !ev.iter().any(|e| matches!(
                e,
                SimEvent::FineUnpaid { .. }
                    | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_))
            )),
            "{ev:?}"
        );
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
        for control in [
            ControlKind::Npc,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        ] {
            let (mut st, me, offend) = offender(&or, control);
            offend(&mut st, true);
            let clock = st.clock_of(me);

            // The court sits at the first midnight; the sentence ends three days later.
            let free_day = LocalDay(clock.local(st.now).day.0 + 4);
            let ev = run(&mut st, &or, clock.day_start(free_day));
            assert!(
                !in_custody(&st, me) && st.society.cases[0].closed,
                "{control:?}: released"
            );
            assert_eq!(judged(&ev, me), Vec::<LocalDay>::new(), "{control:?}");
            assert!(
                !ev.iter().any(|e| matches!(
                    e,
                    SimEvent::FineUnpaid { .. }
                        | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_))
                )),
                "{control:?}: {ev:?}"
            );
            let job = st
                .people
                .get(me)
                .and_then(|p| p.econ.job.as_ref())
                .expect("job");
            assert_eq!(
                (job.strikes, job.state),
                (0, JobState::Employed),
                "{control:?}"
            );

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
            let (mut st, me, offend) = offender(
                &or,
                ControlKind::External(we_contracts::keys::ControllerId(1)),
            );
            let clock = st.clock_of(me);
            let day = LocalDay(clock.local(st.now).day.0 + 1);
            let shift = st
                .people
                .get(me)
                .and_then(|p| p.econ.job.as_ref())
                .and_then(|j| j.shift)
                .expect("a shift");
            let at = clock
                .day_start(day)
                .saturating_add(Span::minutes(i64::from(shift.start) + minutes));
            run(&mut st, &or, at);
            offend(&mut st, false);
            step(&mut st, &or, site_a(), day, at);
            assert!(in_custody(&st, me), "{minutes}: arrested");

            let ev = run(&mut st, &or, clock.day_start(LocalDay(day.0 + 1)));
            assert_eq!(
                judged(&ev, me),
                if absent { vec![day] } else { vec![] },
                "{minutes}"
            );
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
        for control in [
            ControlKind::Npc,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        ] {
            let (mut st, me, offend) = offender(&or, control);
            offend(&mut st, true);
            let clock = st.clock_of(me);
            let free_day = LocalDay(clock.local(st.now).day.0 + 4);
            let midnight = clock.day_start(free_day);
            run(&mut st, &or, midnight.saturating_add(Span::minutes(-1)));
            assert!(in_custody(&st, me), "{control:?}: in prison");
            step(
                &mut st,
                &or,
                site_a(),
                free_day,
                midnight.saturating_add(Span::seconds(5)),
            );
            assert!(!in_custody(&st, me), "{control:?}: released");

            let ev = run(&mut st, &or, midnight);
            assert_eq!(judged(&ev, me), Vec::<LocalDay>::new(), "{control:?}");
            let ev = run(&mut st, &or, clock.day_start(LocalDay(free_day.0 + 1)));
            assert_eq!(judged(&ev, me), [free_day], "{control:?}");
        }
    }

    /// DECISIONS 66: arrested after his shift began and freed by a scene that ends just past the next midnight,
    /// before the attendance of that midnight. He was free when the shift began, so the day is judged.
    #[test]
    fn a_release_past_midnight_leaves_the_day_of_the_arrest_judged() {
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        for control in [
            ControlKind::Npc,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        ] {
            let (mut st, me, offend) = offender(&or, control);
            let clock = st.clock_of(me);
            let day = LocalDay(clock.local(st.now).day.0 + 1);
            let next = LocalDay(day.0 + 1);
            let shift = st
                .people
                .get(me)
                .and_then(|p| p.econ.job.as_ref())
                .and_then(|j| j.shift)
                .expect("a shift");
            let at = shift_begins(clock, day, Some(shift)).saturating_add(Span::minutes(1));
            run(&mut st, &or, at);
            offend(&mut st, false);
            st.society.cases[0].raw.kind = OffenceKind::Stole;
            step(&mut st, &or, site_a(), day, at);
            assert!(in_custody(&st, me), "{control:?}: arrested");

            let midnight = clock.day_start(next);
            run(&mut st, &or, midnight.saturating_add(Span::minutes(-1)));
            step(
                &mut st,
                &or,
                site_a(),
                next,
                midnight.saturating_add(Span::seconds(5)),
            );
            assert!(
                !in_custody(&st, me) && st.society.cases[0].closed,
                "{control:?}: fined and released"
            );

            let ev = run(&mut st, &or, midnight);
            assert_eq!(judged(&ev, me), [day], "{control:?}");
            let ev = run(&mut st, &or, clock.day_start(LocalDay(next.0 + 1)));
            assert_eq!(judged(&ev, me), [next], "{control:?}");
        }
    }

    /// DECISIONS 66: no work, no wage. Three shifts missed in prison put the payday off by three days, in focus and
    /// out of it, and it then pays one wage.
    #[test]
    fn a_prisoner_draws_no_wage_for_the_days_in_custody() {
        const WAGE: Money = Money(9000);
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        for lod in [Lod::Active, Lod::Background] {
            // The wages of twelve days, each with the number of its day.
            let wages = |custody: bool| -> Vec<(i64, i64)> {
                let (mut st, me, offend) = offender(
                    &or,
                    ControlKind::External(we_contracts::keys::ControllerId(1)),
                );
                st.set_site_lod(site_a(), lod).expect("lod");
                let clock = st.clock_of(me);
                let today = clock.local(st.now).day.0;
                let job = st
                    .people
                    .get_mut(me)
                    .and_then(|p| p.econ.job.as_mut())
                    .expect("job");
                (job.hirer, job.wage, job.period_days, job.paid_to) =
                    (Party::World, WAGE, 30, LocalDay(today - 27));
                // One minute after the shift of today began, so today is no day in custody.
                let at = shift_begins(clock, LocalDay(today), job.shift)
                    .saturating_add(Span::minutes(1));
                run(&mut st, &or, at);
                if custody {
                    offend(&mut st, true);
                }
                let mut paid = Vec::new();
                for d in 1..=12 {
                    let ev = run(&mut st, &or, clock.day_start(LocalDay(today + d)));
                    paid.extend(ev.iter().filter_map(|e| match e {
                        SimEvent::Mind(we_mind::events::MindEvent::Transfer(t))
                            if t.from == Party::World
                                && t.to == Party::Person(me)
                                && t.amount == WAGE.0 =>
                        {
                            Some((d, t.amount))
                        }
                        _ => None,
                    }));
                }
                assert!(!in_custody(&st, me));
                paid
            };
            let free = wages(false);
            assert_eq!(free.len(), 1, "{lod:?}: {free:?}");
            assert_eq!(wages(true), [(free[0].0 + 3, WAGE.0)], "{lod:?}");
        }
    }
}
