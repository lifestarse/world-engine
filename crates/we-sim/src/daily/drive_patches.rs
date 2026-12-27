use super::*;

/// \[NEW\] (goldens:G6, ARCHITECTURE.md 7.2) The Statistical tier of a site: the time from its cursor to
/// `at`, the last local midnight of a timeline year (`year_ends`), in one step. Only the polity and the
/// planetary tier run: natural deaths, the cataclysms of the span (`hazards::cataclysm_span`), the
/// people of the year (`grow_population`) and its country with its wars and their dead
/// (`polity::refresh_year`: the step stands at the end of the year whose days it settles, so nobody falls on
/// days the daily pipeline settles later). Nobody works, buys or talks, so no cash moves, and the paydays and rents of
/// these days lapse (`lapse_dues`). Only the hurt and the ill live their days, until they are well; they
/// have lived them when the year is settled (`statistical_step`). The step writes one `Rollup` and one
/// `RolledUp` row. What is left of the last year of a skip is settled as missed days when the site is
/// simulated again (`settle_missed`).
pub(in super::super) fn statistical_year(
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
    let mut out = settle_off_screen(st, site, at);
    out.extend(crate::hazards::cataclysm_span(st, or, site, from, at));
    out.extend(grow_population(st, or, site, at).map(|e| (at, e)));
    out.extend(
        crate::polity::refresh_year(st, or, site, day, at, days)
            .into_iter()
            .map(|e| (at, e)),
    );
    rest_bodies(st, site, at, |_| true);
    for pid in st.residents(site) {
        if let Some(p) = st.people.get_mut(pid) {
            lapse_dues(&mut p.econ, LocalDay(day.0 - 1));
        }
    }
    out.extend(close_rollup(st, site, (first, day), at, days, before, 0));
    out
}

/// \[NEW\] (DECISIONS 60) The paydays, other incomes and rents due up to the local day `last` lapse: their
/// dates move past it by whole periods and nothing is paid. The payers settle everything that is overdue,
/// so without this the first day after a far skip would pay the income of all its years.
pub(in super::super) fn lapse_dues(econ: &mut we_mind::Econ, last: LocalDay) {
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
/// of them; `first` is the first. Incomes and rents are paid and the living costs sampled
/// (`sampled_economy`), the hurt and the ill live their days until they are well (`settle_unwell`), the bodies
/// age (`age_folded`), and the natural deaths and the cataclysms are settled as in the Statistical tier. Returns the rows and the net
/// cash moved to the residents.
pub(in super::super) fn sampled_days(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    rest: u32,
    at: Instant,
) -> (Vec<(Instant, SimEvent)>, i64) {
    let from = st.sites.get(site).map_or(at, |s| s.daily_done);
    let cash0 = resident_cash(st, site);
    let mut out: Vec<(Instant, SimEvent)> = sampled_economy(st, or, site, first, rest, at)
        .into_iter()
        .map(|e| (at, e))
        .collect();
    let net_cash = resident_cash(st, site).saturating_sub(cash0);
    out.extend(settle_unwell(st, or, site, at));
    out.extend(age_folded(st, site, at));
    out.extend(settle_off_screen(st, site, at));
    out.extend(crate::hazards::cataclysm_span(st, or, site, from, at));
    rest_bodies(st, site, at, |_| true);
    (out, net_cash)
}

/// The end of a rolled-up stretch of a site, whose people are those of `at` (`grow_population`): its cursor and
/// its two rows.
pub(in super::super) fn close_rollup(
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
    vec![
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
    ]
}

/// \[NEW\] (ARCHITECTURE.md 7.2 long skips) Folds the listed sites, each up to its last local midnight by the
/// given instant. A Statistical site settles the timeline years that ended by then and the days its hurt and
/// ill live (`statistical_step`).
/// Any other site lives the first `ROLLUP_EXACT_DAYS` days one by one (`folded_day`) and the rest in one
/// step (`sampled_days`).
/// Days and years run in time order over all sites, and the world clock goes along with them. The people of
/// the Statistical sites among them age with that clock (`statistical_bodies`). The rows come in ascending
/// time order.
pub(in super::super) fn fold_sites(
    st: &mut WorldState,
    or: &WorldOracles,
    sites: &[(SiteId, Instant)],
) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    let mut folds: Vec<Fold> = Vec::new();
    // The steps, each with the index of the fold its day belongs to; None = a step of a Statistical site.
    let mut due: std::collections::BTreeSet<(Instant, SiteId, LocalDay, Option<usize>)> =
        Default::default();
    let ends: std::collections::BTreeMap<SiteId, Instant> = sites
        .iter()
        .copied()
        .filter(|(site, _)| is_statistical(st, *site))
        .collect();
    due.extend(
        unwell_days(st, Instant::MIN, |s| ends.get(&s).copied())
            .map(|(t, site, day)| (t, site, day, None)),
    );
    for &(site, to) in sites {
        let Some(s) = st.sites.get(site) else {
            continue;
        };
        let clock = s.clock(st.epoch);
        if s.lod == Lod::Statistical {
            due.extend(year_ends(clock, s.daily_done, to).map(|(d, t)| (t, site, d, None)));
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
    while let Some((t, site, day, fold)) = due.pop_first() {
        if !ends.is_empty() {
            let now = st.now;
            out.extend(statistical_bodies(st, now, t));
        }
        match fold.and_then(|k| folds.get_mut(k)) {
            None => {
                out.extend(statistical_step(st, or, site, day, t));
                due.extend(
                    unwell_days(st, t, |s| {
                        if s == site {
                            ends.get(&s).copied()
                        } else {
                            None
                        }
                    })
                    .map(|(t, site, day)| (t, site, day, None)),
                );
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
            let first = LocalDay(f.first.0 + i64::from(ROLLUP_EXACT_DAYS));
            let (ev, net) = sampled_days(st, or, f.site, first, rest, f.at);
            out.extend(ev);
            f.net_cash = f.net_cash.saturating_add(net);
            st.now = st.now.max(f.at);
        }
        out.extend(grow_population(st, or, f.site, f.at).map(|e| (f.at, e)));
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
/// hours in it: the scene gives the clock back at the release. A child born in a missed day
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

/// `pass_off_screen` up to `to`, the end of a slice, for everybody whose site the NPC loop does not run
/// (Background, Statistical). It runs before the deaths of the slice are settled. Every death falls on the
/// end of a slice, however the advance is split, so the clock of the dead stops there too (w1 6.1).
pub(in super::super) fn pass_unwatched(st: &mut WorldState, to: Instant) {
    let ids: Vec<PersonId> = st
        .people
        .iter()
        .filter(|(_, p)| {
            st.sites
                .get(p.core.site)
                .is_some_and(|s| s.lod < Lod::Active)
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
pub(in super::super) fn stamp(
    ev: &SimEvent,
    from: Instant,
    to: Instant,
    carry: Instant,
) -> Instant {
    let t = match ev {
        SimEvent::Action { start, .. } => *start,
        SimEvent::PersonDied { at, .. } => *at,
        SimEvent::Arrived { at, .. } => *at,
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
        .map(|s| i64::from(s.day_min))
        .max()
        .unwrap_or(1440);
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
    let now = st.now;
    out.extend(statistical_bodies(st, now, horizon));
    let simulated: Vec<SiteId> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod != Lod::Statistical)
        .map(|(id, _)| id)
        .collect();
    for site in simulated {
        out.extend(age_folded(st, site, horizon));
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
    out.extend(
        settle_deaths(st, horizon)
            .into_iter()
            .map(|e| own_instant(e, horizon)),
    );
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
    for (_, e) in &missed {
        if let SimEvent::PersonBorn { who, .. } = e {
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
    }
    while st.now < until {
        // Fixed boundaries: local-day starts and natural-death instants (so nobody acts after dying,
        // however the interval is split).
        let now = st.now;
        let death = st
            .people
            .values()
            .filter(|p| p.core.alive && p.core.dies > now && p.core.dies <= until)
            .map(|p| p.core.dies)
            .min();
        let t = next_boundary(st, now, until)
            .unwrap_or(until)
            .min(death.unwrap_or(until))
            .min(until);
        let mut carry = now;
        let (_, ev) = crate::agents::run_npcs(st, or, exec, t, or.cfg.step_limit);
        for e in ev {
            carry = stamp(&e, now, t, carry);
            out.push((carry, e));
        }
        // Before the deaths of `t` are settled, as in the folds: the dead leave the body of their last day.
        out.extend(statistical_bodies(st, now, t));
        pass_unwatched(st, t);
        out.extend(catch_up_timed(st, or, t));
        out.extend(settle_deaths(st, t).into_iter().map(|e| (t, e)));
        out.extend(drive_patches(st, or, t).into_iter().map(|e| (t, e)));
        st.now = t;
    }
    // The year of a Statistical site brings rows of instants before the slice it is settled in.
    out.sort_by_key(|(t, _)| *t);
    Ok(out)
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
            {
                let sky = SiteSky { st, or, site: id };
                while run.minute < target {
                    let m = (target - run.minute).min(1440) as u32;
                    match run.step(m, &sky) {
                        Ok(obs) => {
                            seen += obs.len() as u32;
                            rows.extend(obs);
                            out.extend(run.kills.iter().map(|(hunter, victim, minute)| {
                                SimEvent::PatchKill {
                                    hunter: *hunter,
                                    victim: *victim,
                                    minute: *minute,
                                }
                            }));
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
                .map(|p| (p, "predator".to_string()))
                .collect();
            if let (Some(f), Some(focus)) = (run.fatal, run.body.person) {
                let cause = match f.cause {
                    crate::patch::FatalCause::Predator => "predator",
                };
                deaths.push((focus, cause.to_string()));
            }
            if !deaths.is_empty() {
                out.extend(apply_deaths(st, &deaths, t));
            }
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

/// One patch observation into the knowledge ledger of the focus person (seen, importance from the
/// row). A key that is not a fact id or a refused learn is a gap, never an error.
pub(in super::super) fn ingest_observation(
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
/// `planet.refine(lat, lon, street, 41)` converted by `PatchGround::from_refined`, the day length is
/// the site's day, and the ecology inputs come from the planet land means and the refined samples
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
    let (lat, lon, day_h) = (s.lat, s.lon, f64::from(s.day_min) / 60.0);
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
    let ground = PatchGround::from_refined(&r, Some(day_h))?;
    if req.eco.is_none() {
        req.eco = planet_land_means(planet).map(|(p, t)| PatchGround::eco_of(&r, p, t));
    }
    let run = PatchRun::open(&req, ground, None)?;
    if let Some(s) = st.sites.get_mut(site) {
        s.patch = Some(run);
    }
    Ok(out)
}
