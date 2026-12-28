//! Advances the world clock: slices, folds of long skips, statistical years, hours off screen, and the opening and steps of wild patches.

use super::*;
use std::collections::BTreeMap;
use we_core::units::Money;
use we_mind::person::money::{meal_price, MONTH_DAYS};

/// \[NEW\] (goldens:G6, ARCHITECTURE.md 7.2) The Statistical tier of a site: the time from its cursor to
/// `at`, the last local midnight of a timeline year (`year_ends`) or the last one before somebody arrives
/// (`road::settle`), in one step. Its natural deaths, its births and its hazards have had their own midnights
/// (`statistical_days`, `lived_day`); here run the cataclysms of the span (`hazards::cataclysm_span`), the
/// overdue promises and the news of the dead, the people of the year (`grow_population`) and its country with its
/// wars and their dead (`polity::refresh_year`: the step stands at the end of the year whose days it settles, so
/// nobody falls on days the daily pipeline settles later). Nobody works, buys or talks, so no cash moves, and the
/// paydays and rents of these days lapse, that of the last midnight with them (`lapse_dues`): the next midnight pays
/// what is due on the day after. Whom a cataclysm of the span wounds lives his days since then before the year is closed
/// (`settle_unwell`), and the burials due by its end are done. The step writes one `Rollup` and one
/// `RolledUp` row. What is left of the last year of a skip is settled as missed days when the site is
/// simulated again (`settle_missed`).
pub(super) fn statistical_year(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let (from, before) = (s.daily_done, s.population);
    let first = LocalDay(s.clock(st.epoch).local(from).day.0 + 1);
    let days = u32::try_from(day.0 - first.0 + 1).unwrap_or(u32::MAX);
    let mut out = settle_off_screen(st, or, site, at);
    out.extend(crate::hazards::cataclysm_span(st, or, site, from, at));
    // Nobody works here, so the days without work are not counted.
    out.extend(settle_unwell(st, or, site, at, &mut BTreeMap::new()));
    out.extend(settle_country(st, or, site, (first, day), at));
    out.extend(crate::burial::settle(st, or, at));
    rest_bodies(st, site, at, |_| true);
    for pid in st.residents(site) {
        if let Some(p) = st.people.get_mut(pid) {
            lapse_dues(&mut p.econ, day);
        }
    }
    out.sort_by_key(|(t, _)| *t);
    out.extend(close_rollup(st, site, (first, day), at, days, before, 0));
    out
}

/// \[NEW\] The end of a stretch settled in one step, the days `first..=day` of a site up to the midnight `at`: the
/// promises overdue, the news of the dead, the people of the time and the country with its wars and their dead.
fn settle_country(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    (first, day): (LocalDay, LocalDay),
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut ev = crate::estate::break_overdue(st, or, at);
    ev.extend(crate::estate::news_due(st, or, site, at));
    ev.extend(grow_population(st, or, site, at));
    let mut out: Vec<(Instant, SimEvent)> = ev.into_iter().map(|e| (at, e)).collect();
    out.extend(crate::polity::refresh_year(st, or, site, first, day, at));
    // The fallen of the stretch are heard of too.
    out.extend(
        crate::estate::news_due(st, or, site, at)
            .into_iter()
            .map(|e| (at, e)),
    );
    out
}

/// \[NEW\] (DECISIONS 60) The paydays, other incomes and rents due up to the local day `last` lapse: their
/// dates move past it by whole periods and nothing is paid. The payers settle everything that is overdue,
/// so without this the first day after a far skip would pay the income of all its years.
pub(super) fn lapse_dues(econ: &mut we_mind::Econ, last: LocalDay) {
    use we_mind::person::money::MONTH_DAYS;
    let next = |due: LocalDay| {
        LocalDay(due.0 + ((last.0 - due.0).div_euclid(MONTH_DAYS) + 1).max(0) * MONTH_DAYS)
    };
    if let Some(job) = econ.job.as_mut() {
        we_mind::person::work::advance_pay(job, last);
    }
    for d in &mut econ.dues {
        d.day = next(d.day);
    }
    if let Some(h) = econ.home.as_mut() {
        h.paid_to = next(h.paid_to);
    }
}

/// The `rest` days of a fold beyond `ROLLUP_EXACT_DAYS`, from the site's cursor to `at`, the start of the last
/// of them; `first` is the first. They are settled in windows that end with the timeline years (`year_ends`), the last
/// one at `at`. In a window every midnight has the natural deaths, the hazards and cases due, the days of the hurt and
/// ill (`lived_day`) and the vital day (`vital::vital_day`); at the end of each month of it the incomes, the living costs
/// and the rents are settled (`sampled_economy`), at its own end the cataclysms, the people and the country as in the
/// Statistical tier. Returns the rows and the net cash moved to the residents.
pub(super) fn sampled_days(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    rest: u32,
    at: Instant,
) -> (Vec<(Instant, SimEvent)>, i64) {
    let Some(s) = st.sites.get(site) else {
        return (Vec::new(), 0);
    };
    let (clock, mut from, mut first) = (s.clock(st.epoch), s.daily_done, first);
    let last = LocalDay(first.0 + i64::from(rest) - 1);
    let mut windows: Vec<(LocalDay, Instant)> = year_ends(clock, from, at).collect();
    if windows.last().is_none_or(|(_, t)| *t < at) {
        windows.push((last, at));
    }
    let (mut out, mut net_cash) = (Vec::new(), 0i64);
    for (day, end) in windows {
        let mut unfit: BTreeMap<PersonId, u32> = BTreeMap::new();
        let (mut block, mut opened) = (0u32, first);
        for (d, t) in clock.days_between(from, end) {
            out.extend(age_folded(st, or, site, t));
            out.extend(settle_off_screen(st, or, site, t));
            out.extend(lived_day(st, or, site, d, t, &mut unfit));
            out.extend(
                crate::vital::vital_day(st, or, site, LocalDay(d.0 - 1), t)
                    .into_iter()
                    .map(|e| (t, e)),
            );
            block += 1;
            if i64::from(block) < we_mind::person::money::MONTH_DAYS && t < end {
                continue;
            }
            // A month is settled when it is over: only then the shocks of its prices are open.
            // Who is well and still unfit at its end, for a lost limb say, was so all the time.
            for pid in st.residents(site) {
                if crate::work::unfit(st, or, pid) {
                    unfit.insert(pid, block);
                }
            }
            let cash0 = resident_cash(st, site);
            out.extend(
                sampled_economy(st, or, site, opened, block, t, &unfit)
                    .into_iter()
                    .map(|e| (t, e)),
            );
            net_cash = net_cash.saturating_add(resident_cash(st, site).saturating_sub(cash0));
            unfit.clear();
            (block, opened) = (0, LocalDay(d.0 + 1));
        }
        out.extend(crate::hazards::cataclysm_span(st, or, site, from, end));
        // Whom a cataclysm hurt lives his days since, and who has meals missing goes without them now.
        out.extend(settle_unwell(st, or, site, end, &mut unfit));
        out.extend(settle_country(st, or, site, (first, day), end));
        out.extend(crate::burial::settle(st, or, end));
        rest_bodies(st, site, end, |_| true);
        settle_hours(st, site, end);
        if let Some(s) = st.sites.get_mut(site) {
            s.daily_done = end;
        }
        (first, from) = (LocalDay(day.0 + 1), end);
    }
    out.sort_by_key(|(t, _)| *t);
    (out, net_cash)
}

/// The end of a rolled-up stretch of a site, whose people are those of `at` (`grow_population`): its cursor and
/// its two rows.
pub(super) fn close_rollup(
    st: &mut WorldState,
    site: SiteId,
    (from, to): (LocalDay, LocalDay),
    at: Instant,
    days: u32,
    before: u64,
    net_cash: i64,
) -> Vec<(Instant, SimEvent)> {
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
    s.daily_done = at;
    let rows = vec![
        (at, SimEvent::Rollup { site, from, to }),
        (
            at,
            SimEvent::RolledUp {
                site,
                days,
                population: (before, s.population),
                net_cash,
            },
        ),
    ];
    settle_hours(st, site, at);
    rows
}

/// \[NEW\] The steps of a Statistical site after `after` up to `until`: the next day its hurt and ill live and the next
/// one with other work (`next_work`).
fn next_steps(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    after: Instant,
    until: Instant,
) -> Vec<(Instant, SiteId, LocalDay, Option<usize>)> {
    unwell_days(st, or, after, |s| (s == site).then_some(until))
        .chain(next_work(st, site, after, until))
        .map(|(t, site, day)| (t, site, day, None))
        .collect()
}

/// \[NEW\] `road::settle` in a fold or a slice: who came to a settlement is among its living from now on.
fn settle_roads(
    st: &mut WorldState,
    or: &WorldOracles,
    living: &mut Living,
    until: Instant,
) -> Vec<(Instant, SimEvent)> {
    let rows = road::settle(st, or, until);
    if rows
        .iter()
        .any(|(_, e)| matches!(e, SimEvent::JourneyEnded { .. }))
    {
        *living = Living::of(st);
    }
    rows
}

/// \[NEW\] (ARCHITECTURE.md 7.2 long skips) Folds the listed sites, each up to its last local midnight by the
/// given instant. A Statistical site settles the timeline years that ended by then, the hazards and the cases, and
/// the days its hurt and ill live (`statistical_step`).
/// Any other site lives the first `ROLLUP_EXACT_DAYS` days one by one (`folded_day`) and the rest in
/// longer steps (`sampled_days`).
/// Days and years run in time order over all sites, and the world clock goes along with them. The people of
/// the Statistical sites among them age, are born and die with that clock (`statistical_days`), and travellers live
/// their road and arrive at their own instants (`road::settle`). The rows come in ascending time order.
pub(super) fn fold_sites(
    st: &mut WorldState,
    or: &WorldOracles,
    sites: &[(SiteId, Instant)],
) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    let mut folds: Vec<Fold> = Vec::new();
    // The steps, each with the index of the fold its day belongs to; None = a step of a Statistical site.
    let mut due: std::collections::BTreeSet<(Instant, SiteId, LocalDay, Option<usize>)> =
        Default::default();
    let ends: BTreeMap<SiteId, Instant> = sites
        .iter()
        .copied()
        .filter(|(site, _)| is_statistical(st, *site))
        .collect();
    due.extend(
        unwell_days(st, or, Instant::MIN, |s| ends.get(&s).copied())
            .map(|(t, site, day)| (t, site, day, None)),
    );
    for &(site, to) in sites {
        let Some(s) = st.sites.get(site) else {
            continue;
        };
        let clock = s.clock(st.epoch);
        if s.lod == Lod::Statistical {
            due.extend(year_ends(clock, s.daily_done, to).map(|(d, t)| (t, site, d, None)));
            due.extend(next_work(st, site, st.now, to).map(|(t, site, day)| (t, site, day, None)));
            // The last midnight is a step also when nothing waits for it: the clock goes up to it, as in the slices.
            let day = clock.local(to).day;
            let t = clock.day_start(day);
            if t > st.now {
                due.insert((t, site, day, None));
            }
            continue;
        }
        let (first, last) = (clock.local(s.daily_done).day.0 + 1, clock.local(to).day.0);
        if to <= s.daily_done || last < first {
            continue;
        }
        let days = u32::try_from(last - first + 1).unwrap_or(u32::MAX);
        let k = folds.len();
        due.extend(
            (first..first + i64::from(days.min(ROLLUP_EXACT_DAYS)))
                .map(|d| (clock.day_start(LocalDay(d)), site, LocalDay(d), Some(k))),
        );
        folds.push(Fold {
            site,
            first: LocalDay(first),
            last: LocalDay(last),
            at: clock.day_start(LocalDay(last)),
            days,
            population: s.population,
            net_cash: 0,
        });
    }
    let mut living = Living::of(st);
    while let Some(step) = due.pop_first() {
        let (t, site, day, fold) = step;
        // Somebody arrives before this step: what there is to do at the settlement of his goal is done first.
        // An arrival at the clock itself is one of the last step.
        let arrival =
            road::next_arrival(st, st.now.saturating_add(Span::ms(-1))).filter(|a| *a < t);
        let to = arrival.unwrap_or(t);
        if !ends.is_empty() {
            if let Some(halt) = statistical_days(st, or, &mut living, to, &mut out) {
                // Somebody was born: his days go into the order.
                due.insert(step);
                due.extend(
                    unwell_days(st, or, halt, |s| ends.get(&s).copied())
                        .map(|(t, site, day)| (t, site, day, None)),
                );
                continue;
            }
        }
        if let Some(a) = arrival {
            out.extend(settle_roads(st, or, &mut living, a));
            st.now = st.now.max(a);
            due.insert(step);
            due.extend(
                unwell_days(st, or, a, |s| ends.get(&s).copied())
                    .map(|(t, site, day)| (t, site, day, None)),
            );
            due.extend(
                ends.iter()
                    .filter_map(|(s, end)| next_work(st, *s, a, *end))
                    .map(|(t, site, day)| (t, site, day, None)),
            );
            continue;
        }
        out.extend(settle_roads(
            st,
            or,
            &mut living,
            t.saturating_add(Span::ms(-1)),
        ));
        match fold.and_then(|k| folds.get_mut(k)) {
            None => {
                out.extend(statistical_step(st, or, site, day, t));
                if let Some(end) = ends.get(&site) {
                    due.extend(next_steps(st, or, site, t, *end));
                }
            }
            Some(f) => {
                let (ev, net) = folded_day(st, or, site, day, t);
                out.extend(ev);
                f.net_cash = f.net_cash.saturating_add(net);
            }
        }
        st.now = st.now.max(t);
    }
    for mut f in folds {
        let rest = f.days.saturating_sub(ROLLUP_EXACT_DAYS);
        if rest > 0 {
            out.extend(settle_roads(st, or, &mut living, f.at));
            let first = LocalDay(f.first.0 + i64::from(ROLLUP_EXACT_DAYS));
            let (ev, net) = sampled_days(st, or, f.site, first, rest, f.at);
            out.extend(ev);
            f.net_cash = f.net_cash.saturating_add(net);
            st.now = st.now.max(f.at);
        }
        out.extend(close_rollup(
            st,
            f.site,
            (f.first, f.last),
            f.at,
            f.days,
            f.population,
            f.net_cash,
        ));
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

/// \[NEW\] The hours up to `to` went by for a person without a decision of the NPC loop: a fold, a
/// slice in which the site was not Active, or the service of a soldier up to the discharge
/// (`polity::refresh`), on a site of any level of detail. The personal clock (`plan.busy_until`) moves
/// up to `to`, so these hours are never acted out again when the site returns to focus: their days are
/// settled, and a panic of their last night would be read in every one of them. An action that ends later goes on. The
/// anchors of the needs move by the same minutes: off screen the person was fed, watered and slept
/// (w1 3.15 e), so nobody comes back with the hunger of the whole skip. Whom a scene holds lives these
/// hours in it: the scene gives the clock back at the release. The hours are noted
/// (`ext.off`): their meals and their shift are settled by the economy of the day. A child born in a missed day
/// (`advance_timed`) passes the hours since its birth the same way.
pub(crate) fn pass_off_screen(st: &mut WorldState, pid: PersonId, to: Instant) {
    let to = to.minute().0;
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let old = p.plan.busy_until;
    if !p.core.alive || p.scene_held.is_some() || old >= to {
        return;
    }
    p.plan.busy_until = to;
    p.ext.acts_from = Instant::at_minute(to);
    p.ext.off.add(old, to);
    let x = &mut p.ext;
    for anchor in [
        &mut x.last_meal,
        &mut x.last_drink,
        &mut x.woke,
        &mut x.last_wash,
        &mut x.last_talk,
    ] {
        *anchor += to - old;
    }
    st.schedule_wake(pid, Some(old));
}

/// \[NEW\] The clock and the needs of somebody who dies at `at` in hours nobody acted stop there: hours not passed yet are
/// passed up to it, hours passed beyond it are taken back (w1 6.1).
pub(crate) fn end_clock(st: &mut WorldState, pid: PersonId, at: Instant) {
    pass_off_screen(st, pid, at);
    let to = at.minute().0;
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let passed = p.ext.acts_from.minute().0;
    if passed <= to || p.scene_held.is_some() {
        return;
    }
    let old = p.plan.busy_until;
    if old == passed {
        p.plan.busy_until = to;
    }
    p.ext.acts_from = Instant::at_minute(to);
    let x = &mut p.ext;
    for anchor in [
        &mut x.last_meal,
        &mut x.last_drink,
        &mut x.woke,
        &mut x.last_wash,
        &mut x.last_talk,
    ] {
        *anchor -= passed - to;
    }
    st.schedule_wake(pid, Some(old));
}

/// `pass_off_screen` up to `to`, the end of a slice, for everybody whose site the NPC loop does not run
/// (Background, Statistical), and for the small children of the others, whom their household tends (`life::tended`). It runs before the deaths of the slice are settled. Every death falls on the
/// end of a slice, however the advance is split, so the clock of the dead stops there too (w1 6.1).
pub(super) fn pass_unwatched(st: &mut WorldState, or: &WorldOracles, to: Instant) {
    let ids: Vec<PersonId> = st
        .people
        .iter()
        .filter(|(_, p)| {
            st.sites
                .get(p.core.site)
                .is_some_and(|s| s.lod < Lod::Active)
                || (p.control == crate::state::ControlKind::Npc
                    && crate::life::tended(or, &p.core, st.now))
        })
        .map(|(id, _)| id)
        .collect();
    for pid in ids {
        pass_off_screen(st, pid, to);
    }
}

/// Advances the world clock to `until` without scenes (ARCHITECTURE.md 7.2 steps 1-2): NPC turns
/// and daily pipelines interleave at fixed local-day boundaries, so the result does not depend
/// on how the interval is split (w1 6.1).
pub fn advance(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    until: Instant,
) -> SimResult<Vec<SimEvent>> {
    Ok(advance_timed(st, or, exec, until)?
        .into_iter()
        .map(|(_, e)| e)
        .collect())
}

/// The instant an event of one advance slice `(from, to]` happened at \[NEW\]: a death at its own
/// time, an action at its start (NPC turns run in time order, so the stamps never go back; the
/// events of what it did follow its `Action`, see `action::run`),
/// anything else at `carry` (the instant of the event before it).
pub(super) fn stamp(ev: &SimEvent, from: Instant, to: Instant, carry: Instant) -> Instant {
    let t = match ev {
        SimEvent::Action { start, .. } => *start,
        SimEvent::PersonDied { at, .. } => *at,
        SimEvent::Arrived { at, .. }
        | SimEvent::JourneyEnded { at, .. }
        | SimEvent::Body { at, .. }
        | SimEvent::Remains { at, .. }
        | SimEvent::Buried { at, .. } => *at,
        _ => carry,
    };
    t.max(carry).max(from).min(to)
}

/// \[NEW\] The fold of an advance to `until` (ARCHITECTURE.md 7.2): everything older than its catch-up
/// horizon is rolled up (`fold_sites`) and the clock moves to that horizon; nothing happens when the
/// horizon is not ahead of the clock. `advance_timed` starts with it. A caller that cuts one long skip into slices
/// calls it once with the end of the whole skip, because the horizon of a slice lies behind the clock.
/// The fold ends on a fixed grid of blocks of `max_catchup_days` longest days counted from the
/// epoch, so the fold points do not depend on the call; the folded quantities (economy, talks, weather,
/// hazards, population, deaths, and the years of a Statistical site with the days of its hurt and ill) are
/// computed so that they do not depend on the split either. The bodies of a Statistical site age at the same
/// midnights as in slices, those of a simulated site also at the horizon.
pub fn fold_timed(
    st: &mut WorldState,
    or: &WorldOracles,
    until: Instant,
) -> Vec<(Instant, SimEvent)> {
    let longest = st
        .sites
        .values()
        .map(|s| s.local_day.len.as_minutes_ceil())
        .max()
        .unwrap_or_else(|| i64::from(or.bare.day_min));
    let block = longest.saturating_mul(i64::from(or.cfg.max_catchup_days));
    let horizon = if block > 0 {
        let origin = st.epoch.origin.minute().0;
        let raw = until.minute().0.saturating_sub(block);
        Instant::at_minute(
            origin.saturating_add(
                raw.saturating_sub(origin)
                    .div_euclid(block)
                    .saturating_mul(block),
            ),
        )
    } else {
        until
    };
    if horizon <= st.now {
        return Vec::new();
    }
    let sites: Vec<(SiteId, Instant)> = st.sites.keys().map(|id| (id, horizon)).collect();
    let mut out = fold_sites(st, or, &sites);
    // The last hours of the fold, from the midnights of the sites to the horizon. Bodies age before the
    // deaths are settled: at the midnights of the Statistical sites, to the horizon elsewhere.
    let mut living = Living::of(st);
    // It stops at every birth; nothing is lived between the last midnight of a fold and the horizon.
    while statistical_days(st, or, &mut living, horizon, &mut out).is_some() {}
    out.extend(settle_roads(st, or, &mut living, horizon));
    let simulated: Vec<SiteId> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod != Lod::Statistical)
        .map(|(id, _)| id)
        .collect();
    for site in simulated {
        out.extend(crate::hazards::strike_due(st, or, site, horizon, false));
        out.extend(age_folded(st, or, site, horizon));
    }
    let last: Vec<(PersonId, Instant)> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive)
        .map(|(id, p)| (id, p.core.dies.min(horizon)))
        .collect();
    for (pid, t) in last {
        pass_off_screen(st, pid, t);
    }
    let dead = settle_deaths(st, or, horizon);
    out.extend(own_instants(dead, horizon));
    out.extend(crate::burial::settle(st, or, horizon));
    out.extend(crate::lights::burn_lights(st, horizon));
    out.sort_by_key(|(t, _)| *t);
    st.now = horizon;
    out
}

/// \[NEW\] Settles the local days that sites missed up to the clock while they were Statistical and that are
/// simulated again: nobody acted on them. Nothing is left to settle when it is called again.
/// `advance_timed` calls it before any NPC turn; a caller that adds people to a site it brings back into
/// focus calls it before that, or the newcomers would live the days before they came.
pub fn settle_missed(st: &mut WorldState, or: &WorldOracles) -> Vec<(Instant, SimEvent)> {
    let now = st.now;
    let mut missed = settle_days(st, or, now, true);
    // A child born in a missed day starts its personal clock at that day's midnight, on a site the
    // NPC loop runs again: it passed the days since then off screen, like everybody else.
    // So did one of the townspeople who got a name in it.
    for (_, e) in &missed {
        if let SimEvent::PersonBorn { who, .. } | SimEvent::Materialised { who, .. } = e {
            pass_off_screen(st, *who, now);
        }
    }
    missed.sort_by_key(|(t, _)| *t);
    missed
}

/// `advance` with the instant of every event \[NEW\] (requests/we-world.md item 2: events used to
/// be stamped with the end of the call, a whole year in a long skip). After the fold, and before any
/// NPC turn, it settles the local days a site missed up to the clock; their events keep the instants
/// of their days. The personal clocks of the people nobody simulates in detail go along with the world
/// clock (`pass_unwatched`), so whoever returns to focus acts from the present on; so does a child born in
/// a missed day.
pub fn advance_timed(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    until: Instant,
) -> SimResult<Vec<(Instant, SimEvent)>> {
    if until < st.now {
        return Err(bad("until", "the clock never moves back"));
    }
    let mut out = fold_timed(st, or, until);
    // [NEW] Days a site missed up to the clock (it was Statistical and is simulated again) are settled
    // before anybody acts on from it: their hazards can break off an action, which must never rewind a
    // person over hours the NPC turns of this call have already run (w1 6.1). Nobody acted on them.
    if st.now < until {
        out.extend(settle_missed(st, or));
        out.extend(crate::hazards::draw_open_days(st, or));
    }
    let mut living = Living::of(st);
    while st.now < until {
        // Fixed boundaries: local-day starts, the minutes hazards strike, natural-death instants (so nobody acts
        // after dying, however the interval is split), the ends of fires and candles, arrivals, and burials.
        let now = st.now;
        let death = st
            .people
            .values()
            .filter(|p| p.core.alive && p.core.dies > now && p.core.dies <= until)
            .map(|p| p.core.dies)
            .min();
        let out_at = crate::lights::next_out(st, now, until);
        let arrival = road::next_arrival(st, now);
        let burial = crate::burial::next_due(st, now);
        let t = [
            next_boundary(st, now, until),
            death,
            out_at,
            arrival,
            burial,
        ]
        .into_iter()
        .flatten()
        .fold(until, Instant::min);
        let mut carry = now;
        let (_, ev) = crate::agents::run_npcs(st, or, exec, t, or.cfg.step_limit);
        for e in ev {
            carry = stamp(&e, now, t, carry);
            out.push((carry, e));
        }
        out.extend(crate::lights::burn_lights(st, t));
        pass_unwatched(st, or, t);
        // Before the deaths of `t` are settled, as in the folds: the dead leave the body of their last day. It stops at
        // every birth, so that a fold can put the child's days into its order; here every midnight is a slice anyway.
        while statistical_days(st, or, &mut living, t, &mut out).is_some() {}
        // It takes the clock along; the days due are looked for from the start of the slice.
        st.now = now;
        out.extend(catch_up_timed(st, or, t));
        out.extend(strike_sites(st, or, t));
        out.extend(settle_roads(st, or, &mut living, t));
        out.extend(settle_deaths(st, or, t).into_iter().map(|e| (t, e)));
        out.extend(crate::burial::settle(st, or, t));
        out.extend(drive_patches(st, or, t).into_iter().map(|e| (t, e)));
        st.now = t;
    }
    // The year of a Statistical site and the bodies bring rows of instants before the slice it is settled in.
    out.sort_by_key(|(t, _)| *t);
    Ok(out)
}

/// \[NEW\] The hazards due by `t` at every simulated site, in id order.
fn strike_sites(st: &mut WorldState, or: &WorldOracles, t: Instant) -> Vec<(Instant, SimEvent)> {
    let sites: Vec<(SiteId, bool)> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod != Lod::Statistical)
        .map(|(id, s)| (id, s.lod >= Lod::Active))
        .collect();
    let mut out = Vec::new();
    for (site, lived) in sites {
        out.extend(crate::hazards::strike_due(st, or, site, t, lived));
    }
    out
}

/// \[NEW\] The hazards of a site settled in longer steps, brought up to its cursor before it is seen again or
/// somebody arrives: the days since the last midnight they were settled at (`SPAN_HAZARD_DAYS`).
pub fn hazards_to_cursor(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
) -> Vec<(Instant, SimEvent)> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let at = s.daily_done;
    let day = LocalDay(s.clock(st.epoch).local(at).day.0 - 1);
    if s.hazards.drawn().is_some_and(|last| last <= day.0) {
        crate::hazards::local_day_timed(st, or, site, day, at)
    } else {
        Vec::new()
    }
}

impl crate::patch::PatchSky for SiteSky<'_> {
    fn sun_elev_deg(&self, world_minute: i64) -> Option<f64> {
        let s = self.st.sites.get(self.site)?;
        crate::sky::sun_elevation(
            self.st,
            self.or,
            s.lat,
            s.lon,
            Instant::from_minute(we_core::time::Minute(world_minute)),
        )
    }
    fn horizon_deg(&self) -> Option<f64> {
        crate::sky::horizon_deg(self.or)
    }
    fn lux(&self, world_minute: i64) -> Option<f64> {
        crate::sky::lux_at(
            self.st,
            self.or,
            self.site,
            Instant::from_minute(we_core::time::Minute(world_minute)),
        )
    }
}

/// [NEW] Steps every open wild patch to the world instant `t` in chunks of at most a day
/// (s10 4.8 driven by the world clock). A patch whose focus body is dead is kept for the scene
/// layer to read but no longer stepped.
pub fn drive_patches(st: &mut WorldState, or: &WorldOracles, t: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let ids: Vec<SiteId> = st
        .sites
        .iter()
        .filter(|(_, s)| s.patch.is_some())
        .map(|(id, _)| id)
        .collect();
    for id in ids {
        let Some(mut run) = st.sites.get_mut(id).and_then(|s| s.patch.take()) else {
            continue;
        };
        if run.body_alive() {
            let target = t.minute().0 - run.origin;
            let mut seen = 0u32;
            let mut stop: Option<String> = None;
            let mut rows: Vec<crate::patch::Observation> = Vec::new();
            let mut fell: Vec<crate::patch::PatchDead> = Vec::new();
            {
                let sky = SiteSky { st, or, site: id };
                while run.minute < target {
                    let m = (target - run.minute).min(1440) as u32;
                    match run.step(m, &sky) {
                        Ok(obs) => {
                            seen += obs.len() as u32;
                            rows.extend(obs);
                            out.extend(run.dead.iter().filter_map(|d| {
                                Some(SimEvent::PatchKill {
                                    hunter: d.hunter?,
                                    victim: d.victim,
                                    minute: d.minute,
                                })
                            }));
                            fell.append(&mut run.dead);
                        }
                        Err(e) => {
                            stop = Some(e.to_string());
                            break;
                        }
                    }
                    if !run.body_alive() {
                        stop = Some("focus_dead".to_string());
                        break;
                    }
                }
            }
            let day_edge = st.sites.get(id).is_some_and(|s| {
                let c = s.clock(st.epoch);
                c.day_start(c.local(t).day) == t
            });
            if let Some(s) = st.sites.get_mut(id) {
                s.patch_pending = s.patch_pending.saturating_add(seen);
                if (day_edge || stop.is_some()) && s.patch_pending > 0 {
                    out.push(SimEvent::PatchObserved {
                        site: id,
                        count: core::mem::take(&mut s.patch_pending),
                    });
                }
            }
            // Knowledge ingestion (w1 3.3 `knowledge.ingest(rows)`): the focus person remembers what
            // the patch showed, at the minute it was noted.
            if let Some(focus) = run.body.person {
                for o in &rows {
                    out.extend(ingest_observation(st, focus, o));
                }
            }
            // Patch deaths reach the world (w1 3.3 `scene_deaths`, `die(fatal.cause)`): known contacts
            // the patch killed, and the focus person on a fatal outcome.
            let mut deaths: Vec<(PersonId, String)> = run
                .fallen()
                .into_iter()
                .filter(|p| st.people.get(*p).is_some_and(|x| x.core.alive))
                .map(|p| {
                    let aged = fell
                        .iter()
                        .any(|d| d.person == Some(p) && d.hunter.is_none());
                    let cause = if aged {
                        crate::life::cause_of_span(st, or, p)
                    } else {
                        "predator".to_string()
                    };
                    (p, cause)
                })
                .collect();
            if let (Some(f), Some(focus)) = (run.fatal, run.body.person) {
                let cause = match f.cause {
                    crate::patch::FatalCause::Predator => "predator",
                };
                deaths.push((focus, cause.to_string()));
            }
            if !deaths.is_empty() {
                let mut evs = apply_deaths(st, or, &deaths, t);
                // They died in the open country, not at the place where they are registered.
                for (who, _) in &deaths {
                    crate::remains::into_open(st, *who, id, &mut evs);
                }
                out.extend(evs);
            }
            out.extend(lay_fallen(st, id, run.origin, fell, &deaths));
            if let Some(reason) = stop {
                out.push(SimEvent::PatchStopped { site: id, reason });
            }
        }
        if let Some(s) = st.sites.get_mut(id) {
            s.patch = Some(run);
        }
    }
    out
}

/// \[NEW\] The matter of those who died in a patch at `site` that opened at the world minute `origin`. An animal lies there
/// from its minute on. A person of the world is laid down by his death (`deaths`: those of this step); of him goes what
/// his hunter swallowed.
fn lay_fallen(
    st: &mut WorldState,
    site: SiteId,
    origin: i64,
    fell: Vec<crate::patch::PatchDead>,
    deaths: &[(PersonId, String)],
) -> Vec<SimEvent> {
    use crate::remains::{eaten_of, lay_animal, BeastDead, Spot};
    let mut out = Vec::new();
    for d in fell {
        if let Some(who) = d.person.filter(|p| st.people.contains(*p)) {
            if deaths.iter().any(|(p, _)| *p == who) {
                eaten_of(st, who, d.eaten_kg);
            }
            continue;
        }
        // The mass of a stranger may be unknown: then nothing is made up.
        if !(d.kg.is_finite() && d.kg > 0.0) {
            out.extend(st.gap("sim.remains.no_mass", format!("{site:?}:{}", d.species)));
            continue;
        }
        let at = Instant::at_minute(origin.saturating_add(d.minute));
        let item = lay_animal(
            st,
            BeastDead {
                species: d.species.clone(),
                kg: d.kg,
                fat_kg: None,
                eaten_kg: d.eaten_kg,
                kelvin: None,
                owner: None,
                died: at,
            },
            Spot::Site(site),
        );
        out.push(SimEvent::Remains {
            who: None,
            species: Some(d.species),
            item,
            at,
        });
    }
    out
}

/// One patch observation into the knowledge ledger of the focus person (seen, importance from the
/// row). A key that is not a fact id or a refused learn is a gap, never an error.
pub(super) fn ingest_observation(
    st: &mut WorldState,
    who: PersonId,
    o: &crate::patch::Observation,
) -> Vec<SimEvent> {
    let Ok(fact) = we_contracts::keys::FactId::new(o.key.as_str()) else {
        return st
            .gap("sim.patch.fact_key", o.key.clone())
            .into_iter()
            .collect();
    };
    let mut l = we_perception::knowledge::Learn::new(
        fact,
        we_perception::knowledge::Value::Str(o.value.clone()),
        Instant::at_minute(o.minute),
    );
    if o.importance.is_finite() {
        l.imp = o.importance.clamp(0.0, 1.0);
    }
    match st.knowledge.learn(we_core::id::ActorId::Person(who), l) {
        Ok(_) => Vec::new(),
        Err(e) => st
            .gap("sim.patch.ingest", format!("{who:?}:{e}"))
            .into_iter()
            .collect(),
    }
}

/// `advance` by whole minutes (w1 3.3 input rule: non-negative).
pub fn advance_minutes(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    minutes: i64,
) -> SimResult<Vec<SimEvent>> {
    if minutes < 0 {
        return Err(bad("minutes", "negative"));
    }
    let until = st.now.saturating_add(we_core::time::Span::minutes(minutes));
    advance(st, or, exec, until)
}

/// `advance` by years (w1 3.1): finite and non-negative, rounded up to whole minutes.
pub fn advance_years(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    years: f64,
) -> SimResult<Vec<SimEvent>> {
    if !years.is_finite() || years < 0.0 {
        return Err(bad("years", "finite and non-negative"));
    }
    advance_minutes(st, or, exec, crate::life::years_to_minutes(years))
}

/// Opens a wild patch at a site from the planet (s10 4.2, 6.2 `open`) \[NEW\]: the ground is
/// `planet.refine(lat, lon, street, 41)` converted by `PatchGround::from_refined`, the clock is
/// that of the site, and the ecology inputs come from the planet land means and the refined samples
/// unless the request carries its own. Without a planet model this is a gap and nothing opens.
pub fn open_patch(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    mut req: crate::patch::PatchRequest,
) -> SimResult<Vec<SimEvent>> {
    use crate::patch::{planet_land_means, PatchGround, PatchRun};
    let mut out = Vec::new();
    let s = st.site(site)?;
    let (lat, lon, clock) = (s.lat, s.lon, s.clock(st.epoch));
    let Some(model) = or.model.as_ref() else {
        out.extend(st.gap("sim.patch.no_planet", format!("{site:?}")));
        return Ok(out);
    };
    let planet = &model.planet;
    let r = planet
        .refine(
            lat,
            lon,
            we_planet::records::RefineLevel::Street,
            crate::patch::GRID as u32,
        )
        .map_err(|e| bad("ground.refine", e.to_string()))?;
    let ground = PatchGround::from_refined(&r, Some(clock))?;
    if req.eco.is_none() {
        let light = we_planet::surface::star_light_factor(planet.card().star.spectral_class);
        req.eco = planet_land_means(planet).map(|(p, t)| PatchGround::eco_of(&r, p, t, light));
    }
    // The weight of the animals hangs on it; the caller does not have to know it.
    req.gravity_ms2 = or.gravity_ms2();
    let run = PatchRun::open(&req, ground, None)?;
    if let Some(s) = st.sites.get_mut(site) {
        s.patch = Some(run);
    }
    Ok(out)
}

/// \[NEW\] The local midnights in `(after, until]` at which a Statistical site settles a timeline year: the
/// last one of each year, ascending. They do not depend on how a skip is split. A year without a local
/// midnight (a day longer than a year) is settled with the next one.
pub(super) fn year_ends(
    clock: DayClock,
    after: Instant,
    until: Instant,
) -> impl Iterator<Item = (LocalDay, Instant)> {
    (after.year()..until.year().saturating_add(1)).filter_map(move |year| {
        let end = Instant::at_minute(year.saturating_add(1).saturating_mul(MINUTES_PER_YEAR))
            .saturating_add(Span::ms(-1));
        let day = clock.local(end).day;
        let at = clock.day_start(day);
        (at.year() == year && at > after && at <= until).then_some((day, at))
    })
}

/// Earliest local midnight of any site in `(after, until]`, and the next minute at which a drawn hazard strikes a
/// simulated one. The midnights of a Statistical site count too, although no
/// daily pipeline runs there: its people age and are born at each of them (`statistical_days`). Inside a slice that
/// would come after the NPC turns of the whole slice, so the order in which the world's gap log keeps
/// their gaps would depend on how the advance is cut. The midnights of `year_ends`, `unwell_days` and `next_work` are
/// among them.
pub fn next_boundary(st: &WorldState, after: Instant, until: Instant) -> Option<Instant> {
    let of = |(id, s): (SiteId, &crate::state::SiteState)| {
        let midnight = s
            .clock(st.epoch)
            .days_between(after, until)
            .next()
            .map(|(_, t)| t);
        let strike = if s.lod == Lod::Statistical {
            None
        } else {
            crate::hazards::next_strike(st, id, after).filter(|t| *t <= until)
        };
        midnight.into_iter().chain(strike).min()
    };
    st.sites.iter().filter_map(of).min()
}

pub(super) fn resident_cash(st: &WorldState, site: SiteId) -> i64 {
    st.residents(site)
        .into_iter()
        .filter_map(|p| st.people.get(p))
        .map(|p| p.econ.wallet.cash.0)
        .fold(0i64, i64::saturating_add)
}

/// The economy of `rest` folded days of `site` from `first` \[NEW\] (the part of a fold beyond
/// `ROLLUP_EXACT_DAYS`), moved at `to`, the start of the last of them. It is settled month by month on the households
/// themselves: the days without work withheld (`work::withhold`, with the days each body was `unfit_days`), the
/// incomes, the food, the rents. A household takes what its bodies need out of its larder and the stall
/// (`larder::month_round`); the country feeds its prisoners and soldiers, who are charged the mean price of the time
/// (`prices::mean_prices`). Meals nobody could pay are owed to the body (`OffHours::short`), which goes without them
/// at the end of the stretch (`settle_unwell`). Moves are applied person by person, so one member never
/// overdraws the purse another has already spent; the food goes household by household.
pub(crate) fn sampled_economy(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    rest: u32,
    to: Instant,
    unfit_days: &BTreeMap<PersonId, u32>,
) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let (clock, day_min, country) = (s.clock(st.epoch), i64::from(s.day_min()), s.polity);
    // The days lived in the stretch end at the midnights `first` to the last: the first of them is `first - 1`.
    let begin = LocalDay(first.0 - 1);
    let start = clock.day_start(begin);
    let mut out: Vec<SimEvent> = crate::prices::market_gap(st, or, site, start)
        .into_iter()
        .collect();
    let meal = crate::prices::mean_prices(st, or, site, start, to).and_then(|x| meal_price(x).ok());
    let Some(meal) = meal else {
        out.extend(st.gap("sim.rollup.economy", format!("{site:?}:price")));
        return out;
    };
    let mut unfit = unfit_days.clone();
    let mut done = 0u32;
    while done < rest {
        let n = (rest - done).min(MONTH_DAYS as u32);
        let from = LocalDay(begin.0 + i64::from(done));
        // The payday of the last midnight of the block.
        let last = LocalDay(from.0 + i64::from(n));
        let mut now = BTreeMap::new();
        for (pid, left) in unfit.iter_mut() {
            let k = (*left).min(n);
            *left -= k;
            now.insert(*pid, k);
        }
        crate::work::withhold(st, or, site, from, n, Some(&now));
        // The payments of a folded day are no rows of the log (`folded_day`), so these are none either.
        out.extend(settle_periodic(st, or, site, to, |econ, pid, _| {
            we_mind::effects::econ_day(econ, pid, last, FoodAt::Market(site)).0
        }));
        // What each household owes its members of the block: the energy, and each of them with his meals.
        let mut tables: BTreeMap<PersonId, (f64, Vec<(PersonId, u32)>)> = BTreeMap::new();
        for pid in st.residents(site) {
            let Some(p) = st.people.get(pid).filter(|p| p.scene_held.is_none()) else {
                continue;
            };
            let boarded = crate::work::days_boarded(st, pid, from, n).min(n);
            let each = meals_due(p, day_min);
            // His body goes through the stretch as it is, so he eats what it spends at rest.
            let kcal_day = p.body.as_ref().map_or(
                f64::from(each) * we_contracts::larder::market().meal_kcal,
                |b| {
                    b.needs
                        .reserves
                        .spend_kcal(day_min as f64, 1.0, b.extra_kcal_day)
                },
            );
            if n > boarded {
                let head = crate::household::purse_head(st, pid).unwrap_or(pid);
                let table = tables.entry(head).or_default();
                table.0 += kcal_day * f64::from(n - boarded);
                table.1.push((pid, each * (n - boarded)));
            }
            if boarded == 0 {
                continue;
            }
            // The stall holds the food of a few days, so the board of months comes out of the fields.
            off_the_fields(st, or, kcal_day * f64::from(boarded), to, &mut out);
            // A site without a country has nobody to charge.
            if let Some(c) = country {
                let cost = Money(meal.0.saturating_mul(i64::from(each * boarded)));
                let fx = [we_contracts::effect::Effect::Money {
                    from: Party::Polity(c),
                    to: Party::World,
                    amount: cost,
                }];
                match apply_effects(st, or, &fx, None, to) {
                    Ok(ev) => out.extend(ev),
                    Err(e) => out.extend(st.gap("sim.daily.board", format!("{pid:?}:{e}"))),
                }
            }
        }
        let (t0, t1) = (clock.day_start(from), clock.day_start(last));
        for (head, (kcal, eaters)) in tables {
            if !(kcal > 0.0) {
                continue;
            }
            let (got, ev) = crate::larder::month_round(st, or, site, head, t0, t1, kcal);
            out.extend(ev);
            if !got.short {
                continue;
            }
            // What lacks, all at the table lack alike.
            let lack = (1.0 - f64::from(got.kcal) / kcal).clamp(0.0, 1.0);
            for (pid, meals) in eaters {
                if let Some(p) = st.people.get_mut(pid) {
                    p.ext.off.short += (f64::from(meals) * lack).round() as u32;
                }
            }
        }
        out.extend(settle_periodic(st, or, site, to, |econ, pid, cash| {
            rents_due(econ, pid, cash, last)
        }));
        done += n;
    }
    out
}

/// \[NEW\] (DECISIONS 60) One batch of payments per resident of `site`, in id order: `due` gets the economy of
/// the person and the cash of its purse, moves the dates of what it settles and returns the transfers.
/// A refused batch puts the dates back, so everything in it stays owed, as on any other day (`economy`).
/// Whom a scene holds is left alone.
pub(super) fn settle_periodic(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    due: impl Fn(&mut we_mind::Econ, PersonId, i64) -> Vec<we_contracts::effect::Effect>,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for pid in st.residents(site) {
        let Some(purse) = crate::household::pooled_econ(st, pid) else {
            continue;
        };
        let Some(p) = st.people.get_mut(pid).filter(|p| p.scene_held.is_none()) else {
            continue;
        };
        let econ0 = p.econ.clone();
        let fx = due(&mut p.econ, pid, purse.wallet.cash.0);
        if fx.is_empty() {
            continue;
        }
        let fx = crate::household::pay_from_purse(st, pid, fx);
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => {
                if let Some(p) = st.people.get_mut(pid) {
                    p.econ = econ0;
                }
                out.extend(st.gap("sim.rollup.economy", format!("{site:?}:{pid:?}:{e}")));
            }
        }
    }
    out
}

/// \[NEW\] The rents of `pid` due up to the local day `last`, month by month, as far as `cash` pays for whole
/// ones. The date moves with each rent paid; what is not paid stays owed, as on a background day.
pub(super) fn rents_due(
    econ: &mut we_mind::Econ,
    pid: PersonId,
    mut cash: i64,
    last: LocalDay,
) -> Vec<we_contracts::effect::Effect> {
    use we_mind::person::money::{rent_owed, MONTH_DAYS};
    let mut fx = Vec::new();
    let Some(h) = econ.home.as_mut() else {
        return fx;
    };
    while rent_owed(h, last).0 > 0 && cash >= h.rent.0 {
        cash -= h.rent.0;
        h.paid_to = LocalDay(h.paid_to.0 + MONTH_DAYS);
        fx.push(we_contracts::effect::Effect::Money {
            from: Party::Person(pid),
            to: h.landlord,
            amount: h.rent,
        });
    }
    fx
}

/// \[NEW\] The rows of a stretch that ends at `at`: a death keeps its own instant, and what follows from it (its estate,
/// the news, the mourning) has that of the death; what happened in a body, remains and burials have their own.
pub(super) fn own_instants(rows: Vec<SimEvent>, at: Instant) -> Vec<(Instant, SimEvent)> {
    let mut t = at;
    let mut out = Vec::with_capacity(rows.len());
    for e in rows {
        if let SimEvent::PersonDied { at: died, .. } = &e {
            t = *died;
        }
        let own = match &e {
            SimEvent::Body { at, .. }
            | SimEvent::Remains { at, .. }
            | SimEvent::Buried { at, .. } => *at,
            _ => t,
        };
        out.push((own, e));
    }
    out
}

/// The people present at a site pass the hours up to `at` off screen, and the natural deaths among them are
/// settled. The clocks go first, for who dies on the way up to the death: like in the slices of an advance.
pub(super) fn settle_off_screen(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let last: Vec<(PersonId, Instant)> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
        .map(|(id, p)| (id, p.core.dies.min(at)))
        .collect();
    let fields = is_statistical(st, site);
    for (pid, t) in last {
        pass_off_screen(st, pid, t);
        // Who dies of age ate up to his death.
        let dying = st.people.get(pid).filter(|p| fields && p.core.dies <= at);
        if let Some(kcal) = dying.map(|p| unbooked_kcal(p, t)) {
            crate::larder::off_fields(st, kcal, t);
        }
    }
    own_instants(settle_deaths_at(st, or, site, at), at)
}

/// \[NEW\] (life:WB-12) One folded day of a site: the systems of `DailySystem::in_fold` in the order of the
/// pipeline, after the hazards of the ended day, the ageing of the bodies (`age_folded`) and the natural deaths of the day.
/// Last come the burials that are due. Returns its rows and the net cash its table and its economy moved to
/// the residents. The daily reports of the economy (background days, skill gains) and of the talks (tie
/// changes) are not rows of the log: the state has their results, `RolledUp` the sum. Weather, hazards
/// and what they did to people are reported as on any other day.
pub(super) fn folded_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> (Vec<(Instant, SimEvent)>, i64) {
    let mut out: Vec<(Instant, SimEvent)> =
        crate::hazards::draw_day(st, or, site, LocalDay(day.0 - 1), at)
            .into_iter()
            .map(|e| (at, e))
            .collect();
    // Before the bodies live the day: a wound of its morning is in it.
    out.extend(crate::hazards::strike_due(st, or, site, at, false));
    out.extend(age_folded(st, or, site, at));
    out.extend(settle_off_screen(st, or, site, at));
    let mut net_cash = 0i64;
    for sys in DAILY_PIPELINE.into_iter().filter(|s| s.in_fold()) {
        let cash0 = resident_cash(st, site);
        let mut ev = sys.run_as(st, or, site, day, at, DayMode::Folded);
        match sys {
            DailySystem::Table | DailySystem::Economy => {
                net_cash = net_cash.saturating_add(resident_cash(st, site).saturating_sub(cash0));
                ev.retain(|e| !matches!(e, SimEvent::Background { .. } | SimEvent::Mind(_)));
            }
            DailySystem::TiesDecay => ev.retain(|e| !matches!(e, SimEvent::Mind(_))),
            _ => {}
        }
        out.extend(sys.rows_at(ev, at));
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.daily_done = at;
    }
    // The hazards of minute 0 of the new day.
    out.extend(crate::hazards::strike_due(st, or, site, at, false));
    out.extend(crate::burial::settle(st, or, at));
    settle_hours(st, site, at);
    (out, net_cash)
}

/// \[NEW\] The step of a Statistical site at the local midnight `at`, which starts `day`: its hazards, its cases and the
/// day of its hurt and ill (`lived_day`), then, at the end of a timeline year, the year (`statistical_year`). A fold and the
/// slices of an advance (`next_boundary`) take these steps at the same midnights, in time order with the
/// natural deaths. Lived only at the end of the year, the days would come after the deaths of the whole
/// year in slices and before them in a fold.
pub(super) fn statistical_step(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    // Nobody works here, so the days without work are not counted.
    let mut out = lived_day(st, or, site, day, at, &mut BTreeMap::new());
    let ends_year = st.sites.get(site).is_some_and(|s| {
        year_ends(s.clock(st.epoch), at.saturating_add(Span::ms(-1)), at)
            .next()
            .is_some()
    });
    if ends_year {
        out.extend(statistical_year(st, or, site, day, at));
    }
    out
}
