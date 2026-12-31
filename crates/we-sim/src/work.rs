//! Work attendance bridge (w1 3.25): judges the previous local day from the persisted
//! `arrived_work` field (fixes w1 7.14) exactly once per day (fixes w1 7.5).
use crate::events::SimEvent;
use crate::law::held_at;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

/// \[NEW\] What a month of work of this trade brings somebody at a site: the pay of the place, whatever he works at; from
/// the industrial level on by the table of the trades.
pub(crate) fn pay_of(
    who: (we_core::id::WorldSeed, PersonId),
    site: &crate::state::SiteState,
    trade: Option<&str>,
    cfg: &we_mind::config::WorkConfig,
) -> Money {
    if trade.is_some() && site.tech >= we_contracts::genesis::TechTier::Industrial {
        we_mind::person::work::trade_pay(who, site.ref_income, trade, cfg)
    } else {
        site.ref_income
    }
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
    let site = st.people.get(pid)?.core.site;
    let s = st.sites.get(site)?;
    let till = crate::prices::till(st, site);
    let lt = s.clock(st.epoch).local(at);
    let there = mate.and_then(|m| st.people.get(m)?.econ.job.as_ref());
    let start = we_mind::person::work::StartEcon {
        seed: st.seed,
        pid,
        day: lt.day,
        day_minutes: lt.day_minutes,
        median: pay_of((st.seed, pid), s, occupation, &or.mind.work),
        occupation,
        workplace: there.and_then(|j| j.place),
        hirer: there.map_or(till, |j| j.hirer),
        landlord: till,
        home: None,
        money: s.tech >= we_contracts::genesis::TechTier::Bronze,
        given: None,
    };
    Some(we_mind::person::work::start_econ(&start, &or.mind.work))
}

/// \[NEW\] The post a person without work finds in his settlement at `at`: in his own trade when somebody works in it there,
/// else in the one that lacks a pair of hands most (`lacks::lacking_trade`). None = he has work, is too young for it, or
/// nobody works there.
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
            let t = crate::lacks::lacking_trade(st, or, pid, &ids, p.core.site, at)?;
            let beside = mate_of(st, &ids, &t)?;
            Some((t, beside))
        })?;
    let econ = econ_of_trade(st, or, pid, Some(&trade), Some(beside), at)?.ok()?;
    Some(Post {
        job: econ.job?,
        income: econ.income,
        beside,
    })
}

/// \[NEW\] He takes the post: from now on it is his work. False = he has work meanwhile, or is no more.
pub fn take_post(st: &mut WorldState, pid: PersonId, post: &Post) -> bool {
    let Some(p) = st
        .people
        .get_mut(pid)
        .filter(|p| p.core.alive && !p.econ.job.as_ref().is_some_and(Job::employed))
    else {
        return false;
    };
    let mut job = post.job.clone();
    // The same hirer still owes him for the work before.
    let before = p.econ.job.as_ref().filter(|j| j.hirer == job.hirer);
    job.owed_s = before.map_or(0.0, |j| j.owed_s);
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

/// \[NEW\] What kept a resident of `site` from his shift of the local day `day` (`NoWork`) is noted in `ext.no_work`, which
/// the background day and the attendance read. No work, no wage: he is paid by the hours he did (`Job::owed_s`).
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
/// workplace shut (`NoWork`) is not judged; a day of illness is a row without a strike. Nobody is paid for hours he did
/// not work.
pub fn judge_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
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
        let mut row = None;
        let mut incidents = Vec::new();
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
            let Some(job) = p.econ.job.as_mut() else {
                continue;
            };
            let hirer = job.hirer;
            let events = attendance(job, arrived, hirer, day_min, &or.mind.work);
            let mut fired = false;
            for e in events {
                fired |= matches!(e, WorkEvent::Fired { .. });
                // Late, absent, displeasure, warning, fired: every incident is in the journal.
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
        out.extend(incidents);
        out.extend(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::effects::apply_effects;
    use crate::law::{in_custody, law_custody, step, LawCase, LawStep, LawStepKind, RawCase};
    use crate::state::ControlKind;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::effect::Location;
    use we_contracts::effect::{Effect, OffenceKind};
    use we_core::id::PlaceId;
    use we_core::sched::Lod;
    use we_core::units::Money;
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
        let shift = job.shift.expect("a shift");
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
        let next = |d: LocalDay| LocalDay(d.0 + 1);
        let day = LocalDay(clock.local(now).day.0 + 1);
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
                SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_))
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
                    SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_))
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
            // The hours of a day are set at its midnight, by what is lacking (DECISIONS 152).
            run(&mut st, &or, clock.day_start(day));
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

    /// DECISIONS 66: no work, no wage. Three shifts missed in prison bring nothing, in focus and out of it.
    #[test]
    fn a_prisoner_draws_no_wage_for_the_days_in_custody() {
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        // The seconds of work that each of ten days added to what he is owed. A day the till pays on adds none.
        let worked = |custody: bool| -> Vec<f64> {
            let external = ControlKind::External(we_contracts::keys::ControllerId(1));
            let (mut st, me, offend) = offender(&or, external);
            st.set_site_lod(site_a(), Lod::Background).expect("lod");
            let clock = st.clock_of(me);
            let today = clock.local(st.now).day.0;
            // One minute after the shift of today began, so today is no day in custody.
            let shift = |st: &WorldState| st.people.get(me)?.econ.job.as_ref()?.shift;
            let at =
                shift_begins(clock, LocalDay(today), shift(&st)).saturating_add(Span::minutes(1));
            run(&mut st, &or, at);
            // Nothing is paid out of an empty till: all he did stays owed.
            let till = crate::prices::till(&st, site_a());
            st.accounts.cash.insert(till, Money::ZERO);
            for (_, p) in st.people.iter_mut() {
                p.econ.wallet.cash = Money::ZERO;
                p.econ.home = None;
            }
            if custody {
                offend(&mut st, true);
            }
            let mut owed = 0.0;
            let days = (1..=10).map(|d| {
                run(&mut st, &or, clock.day_start(LocalDay(today + d)));
                let job = st.people.get(me).and_then(|p| p.econ.job.as_ref());
                let now = job.expect("job").owed_s;
                (now - std::mem::replace(&mut owed, now)).max(0.0)
            });
            let days = days.collect();
            assert!(!in_custody(&st, me));
            days
        };
        let (free, held) = (worked(false), worked(true));
        assert!(free.iter().all(|s| *s > 0.0), "{free:?}");
        // The day he was taken on is worked, the three after it are not, and then he works again.
        let idle: Vec<usize> = (0..10).filter(|d| held[*d] == 0.0).collect();
        assert_eq!(idle, [1, 2, 3], "{held:?}");
        let (free, held) = (free.iter().sum::<f64>(), held.iter().sum::<f64>());
        assert!(
            ((free - held) / (free / 10.0) - 3.0).abs() < 0.5,
            "{free}, {held}"
        );
    }
}
