use super::*;

/// \[NEW\] What a person lives every day he does not forget (s08 3.21 seeds these rows once, and a row
/// nobody rehearses fades within years): his address, his settlement and his occupation. A living
/// resident who holds the present value rehearses it every `OWN_LIFE_REHEARSE_DAYS`; one who holds a
/// former or a blurred value, or has forgotten it, sees it anew. The home rows are only kept up, never
/// begun here: who was never told his address by the seeding has none to forget.
pub(in super::super) fn own_life(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    use we_perception::knowledge::{seed::SEED_CONF, Learn, Value};
    use we_perception::KnowledgeError;
    let mut out = Vec::new();
    let city = st.sites.get(site).and_then(|s| s.name.clone());
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let who = we_core::id::ActorId::Person(pid);
        let address = p.ext.address.as_ref().map(|a| a.to_string());
        let city = address.as_ref().and(city.clone());
        let rows = [
            ("home.address", address, 0.85, true),
            ("home.city", city, 0.95, true),
            ("work.occupation", p.core.occupation.clone(), 0.85, false),
        ];
        for (key, value, imp, seeded) in rows {
            let Some(value) = value.map(Value::text) else {
                continue;
            };
            let fact = match we_contracts::keys::FactId::new(key) {
                Ok(f) => f,
                Err(e) => {
                    out.extend(st.gap("sim.daily.own_life", format!("{key}:{e}")));
                    continue;
                }
            };
            let held = st.knowledge.belief(who, &fact, at);
            let done = match held {
                Some(b) if b.value.same(&value) => {
                    let last = b
                        .record
                        .rehearsals
                        .iter()
                        .copied()
                        .filter(|t| *t <= at)
                        .fold(b.record.t, Instant::max);
                    if at.since(last) < we_core::time::Span::std_days(OWN_LIFE_REHEARSE_DAYS) {
                        continue;
                    }
                    st.knowledge.rehearse_held(who, &fact, at).map(|_| ())
                }
                None if seeded && !st.knowledge.ever_learned(who, &fact, at) => continue,
                held => {
                    let mut l = Learn::new(fact, value, at)
                        .with_conf(SEED_CONF)
                        .with_imp(imp);
                    if let Some(b) = held {
                        l = l.with_supersedes(b.record.id);
                    }
                    st.knowledge.learn(who, l).map(|_| ())
                }
            };
            match done {
                // A suspended mind lives no day.
                Ok(()) | Err(KnowledgeError::Dead) => {}
                Err(e) => out.extend(st.gap("sim.daily.own_life", format!("{pid:?}:{key}:{e}"))),
            }
        }
    }
    out
}

impl DailySystem {
    /// Runs the system for the local day `day` of `site` that starts at `at` (it settles the day that just
    /// ended). The present tier of the site says whether anybody acted on that day.
    pub fn run(
        self,
        st: &mut WorldState,
        or: &WorldOracles,
        site: SiteId,
        day: LocalDay,
        at: Instant,
    ) -> Vec<SimEvent> {
        let watched = st.sites.get(site).is_some_and(|s| s.lod >= Lod::Active);
        self.run_as(
            st,
            or,
            site,
            day,
            at,
            if watched {
                DayMode::Watched
            } else {
                DayMode::OffScreen
            },
        )
    }

    /// The systems of a folded day \[NEW\] (`folded_day`). The others catch up by themselves on the first
    /// day after the fold (knowledge, obligations, languages, gear, polity, law), need somebody who acted
    /// (arrivals, attendance), or are counted instead (births, `grow_population`).
    pub(in super::super) fn in_fold(self) -> bool {
        matches!(
            self,
            DailySystem::Bodies
                | DailySystem::TiesDecay
                | DailySystem::Hazards
                | DailySystem::Economy
                | DailySystem::Weather
        )
    }

    pub(in super::super) fn run_as(
        self,
        st: &mut WorldState,
        or: &WorldOracles,
        site: SiteId,
        day: LocalDay,
        at: Instant,
        mode: DayMode,
    ) -> Vec<SimEvent> {
        let mut out = Vec::new();
        let now = at.minute().0;
        let day_min = st.sites.get(site).map(|s| s.day_min).unwrap_or(1440);
        match self {
            DailySystem::Arrivals => {
                for (t, who, place) in st.whereabouts.arrive_due(at) {
                    if let Some(pid) = who.person() {
                        if st.people.get(pid).is_some_and(|p| p.core.site == site) {
                            crate::effects::note_arrival(st, pid, place, t);
                            out.push(SimEvent::Arrived { who, place, at: t });
                        }
                    }
                }
                st.whereabouts.settle(at);
                st.marks.sweep(at);
            }
            DailySystem::Bodies => bodies(st, or, site, at, mode, &mut out),
            DailySystem::Knowledge => {
                out.extend(own_life(st, site, at));
                let n = st.knowledge.forget_tick(at, None).len() as u32;
                if n > 0 {
                    out.push(SimEvent::Forgot { count: n });
                }
            }
            DailySystem::TiesDecay => {
                // life:WB-12: on screen the talks of the day were acts; off screen they are lived here.
                if mode != DayMode::Watched {
                    out.extend(crate::contacts::off_screen_day(
                        st,
                        or,
                        site,
                        LocalDay(day.0 - 1),
                        at,
                    ));
                }
                let bases = crate::kin::kin_bases(st, site);
                st.ties.decay(now, &bases, day_min, &or.mind.ties)
            }
            DailySystem::Hazards => {
                let start = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)));
                // Who acted on the day is where he went; nobody else left home (DECISIONS 63).
                let lived = mode == DayMode::Watched;
                match crate::wide::fire_p_day(st, or, site, start) {
                    Some(p) => out.extend(crate::wide::house_fires_as(
                        st,
                        or,
                        site,
                        LocalDay(day.0 - 1),
                        at,
                        p,
                        lived,
                    )),
                    None => out.extend(st.gap("sim.wide.no_weather_or_sky", format!("{site:?}"))),
                }
                out.extend(crate::hazards::local_day_as(
                    st,
                    or,
                    site,
                    LocalDay(day.0 - 1),
                    at,
                    lived,
                ));
                out.extend(crate::hazards::cataclysm_day_as(
                    st,
                    or,
                    site,
                    LocalDay(day.0 - 1),
                    at,
                    lived,
                ));
                // The day is judged: of its movements only where each stands now is still asked for. Who is no
                // person belongs to no site, and no pass asks for him.
                let people = &st.people;
                st.whereabouts.prune_before(at, |a| {
                    a.person()
                        .and_then(|p| people.get(p))
                        .is_none_or(|p| p.core.site == site)
                });
            }
            DailySystem::Obligations => {
                for b in st.obligations.break_overdue(now) {
                    if st.people.get(b.debtor).is_some_and(|p| p.core.site == site)
                        || !st.people.contains(b.debtor)
                    {
                        out.push(SimEvent::ObligationBroken {
                            debtor: format!("{:?}", b.debtor),
                            creditor: format!("{:?}", b.creditor),
                        });
                    }
                }
            }
            DailySystem::Economy => economy(st, or, site, day, at, mode, &mut out),
            DailySystem::Languages => crate::langs::refresh(st, site, at),
            DailySystem::GearSync => out.extend(crate::gear::sync(st)),
            DailySystem::PolityRefresh => {
                out.extend(crate::polity::refresh(st, or, site, day, at));
                let lost = crate::polity::casualties(st, or, site, day);
                out.extend(apply_deaths(st, &lost, at));
            }
            DailySystem::Enlistment => out.extend(crate::polity::enlist(st, site, at)),
            DailySystem::Attendance => {
                // On a day nobody acted there are no arrivals to judge by; the economy lives its work.
                if mode == DayMode::Watched {
                    out.extend(crate::work::judge_day(
                        st,
                        or,
                        site,
                        LocalDay(day.0 - 1),
                        at,
                    ));
                }
            }
            DailySystem::Law => {
                out.extend(crate::law::take_new(st));
                out.extend(crate::law::step(st, or, site, day, at));
            }
            DailySystem::Vital => {
                out.extend(crate::vital::birthdays(st, site, at));
                out.extend(crate::vital::births(st, or, site, LocalDay(day.0 - 1), at));
            }
            DailySystem::Weather => out.extend(crate::vital::weather_day(
                st,
                or,
                site,
                LocalDay(day.0 - 1),
                at,
            )),
        }
        out
    }
}

/// \[NEW\] The local midnights in `(after, until]` at which a Statistical site settles a timeline year: the
/// last one of each year, ascending. They do not depend on how a skip is split. A year without a local
/// midnight (a day longer than a year) is settled with the next one.
pub(in super::super) fn year_ends(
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

pub(in super::super) fn is_statistical(st: &WorldState, site: SiteId) -> bool {
    st.sites
        .get(site)
        .is_some_and(|s| s.lod == Lod::Statistical)
}

/// Earliest local midnight of any site in `(after, until]`. Those of a Statistical site count too, although no
/// daily pipeline runs there: its people age at each of them (`statistical_bodies`). Inside a slice that
/// ageing would come after the NPC turns of the whole slice, so the order in which the world's gap log keeps
/// their gaps would depend on how the advance is cut. The midnights of `year_ends` and `unwell_days` are
/// among them.
pub fn next_boundary(st: &WorldState, after: Instant, until: Instant) -> Option<Instant> {
    st.sites
        .values()
        .filter_map(|s| {
            s.clock(st.epoch)
                .days_between(after, until)
                .next()
                .map(|(_, t)| t)
        })
        .min()
}

/// Runs the daily pipeline of every simulated site for every local-day boundary in
/// `(site.daily_done, until]`, sites in id order per boundary time. Days beyond
/// `max_catchup_days` are folded into one `Rollup` (long skips, ARCHITECTURE.md 7.2). A Statistical site
/// settles the timeline years that ended in the interval instead (`statistical_step`).
pub fn catch_up(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<SimEvent> {
    catch_up_timed(st, or, until)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// `catch_up` with the instant of every event \[NEW\] (requests/we-world.md item 2): the
/// local-day boundary the system ran at, or the event's own instant where it has one.
pub fn catch_up_timed(
    st: &mut WorldState,
    or: &WorldOracles,
    until: Instant,
) -> Vec<(Instant, SimEvent)> {
    settle_days(st, or, until, false)
}

/// `catch_up_timed`. `missed`: the clock had passed these days before the sites came into focus, so nobody
/// acted on them whatever tier the sites have now.
pub(in super::super) fn settle_days(
    st: &mut WorldState,
    or: &WorldOracles,
    until: Instant,
    missed: bool,
) -> Vec<(Instant, SimEvent)> {
    let mut due: std::collections::BTreeSet<(Instant, SiteId, LocalDay)> = Default::default();
    let mut fold: Vec<(SiteId, Instant)> = Vec::new();
    let ids: Vec<SiteId> = st.sites.keys().collect();
    for id in ids {
        let Some(s) = st.sites.get(id) else { continue };
        let clock = s.clock(st.epoch);
        if s.lod == Lod::Statistical {
            due.extend(year_ends(clock, s.daily_done, until).map(|(d, t)| (t, id, d)));
            continue;
        }
        let days: Vec<(LocalDay, Instant)> = clock.days_between(s.daily_done, until).collect();
        let skip = days.len().saturating_sub(or.cfg.max_catchup_days as usize);
        if skip > 0 {
            fold.push((id, days[skip - 1].1));
        }
        due.extend(days.into_iter().skip(skip).map(|(d, t)| (t, id, d)));
    }
    due.extend(unwell_days(st, Instant::MIN, |s| {
        is_statistical(st, s).then_some(until)
    }));
    let mut out = fold_sites(st, or, &fold);
    while let Some((t, site, day)) = due.pop_first() {
        let Some(lod) = st.sites.get(site).map(|s| s.lod) else {
            continue;
        };
        if lod == Lod::Statistical {
            out.extend(statistical_step(st, or, site, day, t));
            due.extend(unwell_days(st, t, |s| (s == site).then_some(until)));
            continue;
        }
        let mode = if lod >= Lod::Active && !missed {
            DayMode::Watched
        } else {
            DayMode::OffScreen
        };
        // First, because a muster of the day counts the people of its year.
        out.extend(grow_population(st, or, site, t).map(|e| (t, e)));
        for sys in DAILY_PIPELINE {
            out.extend(
                sys.run_as(st, or, site, day, t, mode)
                    .into_iter()
                    .map(|e| (t, e)),
            );
        }
        if let Some(s) = st.sites.get_mut(site) {
            s.daily_done = t;
        }
    }
    out
}

/// Sets the population of a site to its closed-form value at `t` \[NEW\] (see `PopAnchor`):
/// `round(base * exp(POP_GROWTH_PER_YEAR * std_years(t - at)))`. In a year whose people the polity oracle
/// knows (`PolityOracle::site_people`) the base is that count at the start of the year, or at the start of the
/// world in its first year, so a settlement goes the way of its country (DECISIONS 66). Applied at every
/// daily boundary and every yearly step before the polity reads it, and at the end of every fold, it depends
/// only on `t`, never on how an advance was split. Returns the gap when the count of the year is refused.
pub fn grow_population(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    t: Instant,
) -> Option<SimEvent> {
    let (counted, gap) = match or.polity.as_ref().map(|p| p.site_people(site, t.year())) {
        Some(Ok(n)) => (n, None),
        None => (None, None),
        Some(Err(why)) => (
            None,
            st.gap("sim.population.unavailable", format!("{site:?}: {why}")),
        ),
    };
    let origin = st.epoch.origin;
    let s = st.sites.get_mut(site)?;
    let anchor = match (counted, s.pop_anchor) {
        (Some(n), _) => crate::state::PopAnchor {
            base: n,
            at: Instant::at_minute(t.year().saturating_mul(MINUTES_PER_YEAR)).max(origin),
            last: n,
        },
        (None, Some(a)) if a.last == s.population => a,
        (None, Some(_)) => crate::state::PopAnchor {
            base: s.population,
            at: t,
            last: s.population,
        },
        (None, None) => crate::state::PopAnchor {
            base: s.population,
            at: s.pop_since.unwrap_or(t).min(t),
            last: s.population,
        },
    };
    let years =
        t.since(anchor.at).as_minutes_floor().max(0) as f64 / we_core::time::STD_YEAR_MIN as f64;
    let grown = (anchor.base as f64 * we_core::math::exp(POP_GROWTH_PER_YEAR * years)).round();
    let pop = if grown.is_finite() && grown >= 0.0 && grown < u64::MAX as f64 {
        grown as u64
    } else {
        anchor.base
    };
    s.population = pop;
    s.pop_anchor = Some(crate::state::PopAnchor {
        last: pop,
        ..anchor
    });
    gap
}

pub(in super::super) fn resident_cash(st: &WorldState, site: SiteId) -> i64 {
    st.residents(site)
        .into_iter()
        .filter_map(|p| st.people.get(p))
        .map(|p| p.econ.wallet.cash.0)
        .fold(0i64, i64::saturating_add)
}

/// The economy of `rest` folded days of `site` from `first` \[NEW\] (the part of a fold beyond
/// `ROLLUP_EXACT_DAYS`), moved at `to`, the start of the last of them. Wages, other incomes and rents have
/// a period of a month, which no sample of a week can stand for, so each that falls due is paid exactly
/// (`settle_periodic`): the incomes first, the rents last, each with its date. Only the daily living costs
/// are sampled: every resident, with or without a job, lives `ROLLUP_SAMPLE_DAYS` background days on a copy
/// of its household economy (`household::pooled_econ`, as the exact part does: integration v3, life:WB-12,
/// jobless dependents used to be skipped) with the job, the incomes and the home set aside, and what it
/// spends, scaled to `rest`, is paid once. A share is capped at what the person can still pay from its
/// own cash and its purse when its move is applied, and what a member lacks is paid by the head
/// (`household::pay_from_purse`). Moves are applied person by person, so one member's share never
/// overdraws the purse another has already spent.
pub(crate) fn sampled_economy(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    rest: u32,
    to: Instant,
) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let (clock, ref_income) = (s.clock(st.epoch), s.ref_income);
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    let n = ROLLUP_SAMPLE_DAYS.min(rest);
    if n == 0 {
        return Vec::new();
    }
    // The day that starts at `to` is lived after the fold.
    let last = LocalDay(clock.local(to).day.0 - 1);
    crate::work::withhold_in_custody(st, site, LocalDay(first.0 - 1), rest);
    // The payments of a folded day are no rows of the log (`folded_day`), so these are none either.
    let mut out = settle_periodic(st, or, site, to, |econ, pid, _| {
        we_mind::effects::econ_day(econ, pid, last).0
    });
    // Every share is sampled on the economies with their incomes, then applied in id order.
    let mut shares: Vec<(PersonId, i64)> = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let Some(pooled) = crate::household::pooled_econ(st, pid) else {
            continue;
        };
        let mut econ = we_mind::Econ {
            job: None,
            dues: Vec::new(),
            home: None,
            ..pooled
        };
        let sheet = match we_mind::mind::skills::skill_sheet(
            st.seed,
            pid,
            p.core.occupation.as_deref(),
            p.econ.job.as_ref().and_then(|j| j.years),
            &p.mind.learned,
        ) {
            Ok(s) => s,
            Err(e) => {
                out.extend(st.gap("sim.rollup.economy", format!("{site:?}:{pid:?}:{e}")));
                continue;
            }
        };
        let mut mind = p.mind.clone();
        let mut spent = 0i64;
        for k in 0..n {
            let d = LocalDay(first.0 + i64::from(k));
            let end = clock.day_start(LocalDay(d.0 + 1)).minute().0;
            let ctx = we_mind::agency::background::BackgroundCtx {
                seed: st.seed,
                pid,
                day: d,
                end_minute: end,
                cal: &cal,
                ref_income,
                shop: Party::World,
                temper: we_mind::mind::mood::temper(st.seed, pid),
                sheet,
                dice: &dice,
                health_p: 0.0,
                cfg: &or.mind,
            };
            let sum = we_mind::agency::background::background_day(&mut econ, &mut mind, &ctx);
            spent += sum
                .effects
                .iter()
                .filter_map(|e| match e {
                    we_contracts::effect::Effect::Money { from, amount, .. }
                        if *from == Party::Person(pid) =>
                    {
                        Some(amount.0)
                    }
                    _ => None,
                })
                .sum::<i64>();
        }
        let scaled = (i128::from(spent) * i128::from(rest) / i128::from(n))
            .min(i128::from(i64::MAX / 2)) as i64;
        if scaled > 0 {
            shares.push((pid, scaled));
        }
    }
    for (pid, scaled) in shares {
        let Some(purse) = crate::household::pooled_econ(st, pid) else {
            continue;
        };
        let cost = scaled.min(purse.wallet.cash.0.max(0));
        if cost == 0 {
            continue;
        }
        let mv = we_contracts::effect::Effect::Money {
            from: Party::Person(pid),
            to: Party::World,
            amount: we_core::units::Money(cost),
        };
        let fx = crate::household::pay_from_purse(st, pid, vec![mv]);
        match apply_effects(st, or, &fx, None, to) {
            Ok(ev) => out.extend(ev),
            Err(e) => out.extend(st.gap("sim.rollup.economy", format!("{site:?}:{pid:?}:{e}"))),
        }
    }
    out.extend(settle_periodic(st, or, site, to, |econ, pid, cash| {
        rents_due(econ, pid, cash, last)
    }));
    out
}

/// \[NEW\] (DECISIONS 60) One batch of payments per resident of `site`, in id order: `due` gets the economy of
/// the person and the cash of its purse, moves the dates of what it settles and returns the transfers.
/// A refused batch puts the dates back, so everything in it stays owed, as on any other day (`economy`).
/// Whom a scene holds is left alone.
pub(in super::super) fn settle_periodic(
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
pub(in super::super) fn rents_due(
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

/// A row of a stretch that ends at `at`: a death keeps its own instant.
pub(in super::super) fn own_instant(e: SimEvent, at: Instant) -> (Instant, SimEvent) {
    let t = if let SimEvent::PersonDied { at: died, .. } = &e {
        *died
    } else {
        at
    };
    (t, e)
}

/// The residents of a site pass the hours up to `at` off screen, and the natural deaths among them are
/// settled. The clocks go first, for who dies on the way up to the death: like in the slices of an advance.
pub(in super::super) fn settle_off_screen(
    st: &mut WorldState,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let last: Vec<(PersonId, Instant)> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.site == site)
        .map(|(id, p)| (id, p.core.dies.min(at)))
        .collect();
    for (pid, t) in last {
        pass_off_screen(st, pid, t);
    }
    settle_deaths_at(st, site, at)
        .into_iter()
        .map(|e| own_instant(e, at))
        .collect()
}

/// \[NEW\] (life:WB-12) One folded day of a site: the systems of `DailySystem::in_fold` in the order of the
/// pipeline, after the ageing of the bodies (`age_folded`) and the natural deaths of the day. Returns its rows and the net cash its economy moved to
/// the residents. The daily reports of the economy (background days, skill gains) and of the talks (tie
/// changes) are not rows of the log: the state has their results, `RolledUp` the sum. Weather, hazards
/// and what they did to people are reported as on any other day.
pub(in super::super) fn folded_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> (Vec<(Instant, SimEvent)>, i64) {
    let mut out = age_folded(st, site, at);
    out.extend(settle_off_screen(st, site, at));
    let mut net_cash = 0;
    for sys in DAILY_PIPELINE.into_iter().filter(|s| s.in_fold()) {
        let cash0 = resident_cash(st, site);
        let mut ev = sys.run_as(st, or, site, day, at, DayMode::Folded);
        match sys {
            DailySystem::Economy => {
                net_cash = resident_cash(st, site).saturating_sub(cash0);
                ev.retain(|e| !matches!(e, SimEvent::Background { .. } | SimEvent::Mind(_)));
            }
            DailySystem::TiesDecay => ev.retain(|e| !matches!(e, SimEvent::Mind(_))),
            _ => {}
        }
        out.extend(ev.into_iter().map(|e| (at, e)));
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.daily_done = at;
    }
    (out, net_cash)
}

/// \[NEW\] The step of a Statistical site at the local midnight `at`, which starts `day`: the day of its hurt and
/// ill (`unwell_day`), then, at the end of a timeline year, the year (`statistical_year`). A fold and the
/// slices of an advance (`next_boundary`) take these steps at the same midnights, in time order with the
/// natural deaths. Lived only at the end of the year, the days would come after the deaths of the whole
/// year in slices and before them in a fold.
pub(in super::super) fn statistical_step(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = unwell_day(st, or, site, at);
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
