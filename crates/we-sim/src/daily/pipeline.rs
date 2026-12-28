//! Runs the daily systems of a site and catches up its due days, with the day's economy, own-life facts and population growth.

use super::*;

/// \[NEW\] What a person lives every day he does not forget (s08 3.21 seeds these rows once, and a row
/// nobody rehearses fades within years): his address, his settlement and his occupation. A living
/// resident who holds the present value rehearses it every `OWN_LIFE_REHEARSE_DAYS`; one who holds a
/// former or a blurred value, or has forgotten it, sees it anew. The home rows are only kept up, never
/// begun here: who was never told his address by the seeding has none to forget.
pub(super) fn own_life(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    use we_perception::knowledge::{seed::SEED_CONF, Learn, Value};
    use we_perception::KnowledgeError;
    let mut out = Vec::new();
    let city = st.sites.get(site).and_then(|s| s.name.clone());
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        let who = we_core::id::ActorId::Person(pid);
        let address = p.ext.address.as_ref().map(|a| a.to_string());
        let city = address.as_ref().and(city.clone());
        let rows = [("home.address", address, 0.85, true), ("home.city", city, 0.95, true), ("work.occupation", p.core.occupation.clone(), 0.85, false)];
        for (key, value, imp, seeded) in rows {
            let Some(value) = value.map(Value::text) else { continue };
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
                    let last = b.record.rehearsals.iter().copied().filter(|t| *t <= at).fold(b.record.t, Instant::max);
                    if at.since(last) < we_core::time::Span::std_days(OWN_LIFE_REHEARSE_DAYS) {
                        continue;
                    }
                    st.knowledge.rehearse_held(who, &fact, at).map(|_| ())
                }
                None if seeded && !st.knowledge.ever_learned(who, &fact, at) => continue,
                held => {
                    let mut l = Learn::new(fact, value, at).with_conf(SEED_CONF).with_imp(imp);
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
    pub fn run(self, st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
        let watched = st.sites.get(site).is_some_and(|s| s.lod >= Lod::Active);
        self.run_as(st, or, site, day, at, if watched { DayMode::Watched } else { DayMode::OffScreen })
    }

    /// The systems of a folded day \[NEW\] (`folded_day`). The others catch up by themselves on the first
    /// day after the fold (knowledge, obligations, languages, gear, polity, law), need somebody who acted
    /// (arrivals, attendance), or are counted instead (births, `grow_population`).
    pub(super) fn in_fold(self) -> bool {
        matches!(self, DailySystem::Bodies | DailySystem::TiesDecay | DailySystem::Hazards | DailySystem::Economy | DailySystem::Weather)
    }

    pub(super) fn run_as(self, st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, mode: DayMode) -> Vec<SimEvent> {
        let mut out = Vec::new();
        let now = at.minute().0;
        let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else {
            out.extend(st.gap(crate::state::UNKNOWN_SITE_GAP, format!("{site:?}")));
            return out;
        };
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
                    out.extend(crate::contacts::off_screen_day(st, or, site, LocalDay(day.0 - 1), at));
                }
                let bases = crate::kin::kin_bases(st, site);
                st.ties.decay(now, &bases, day_min, &or.mind.ties)
            }
            DailySystem::Hazards => {
                let start = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)));
                // Who acted on the day is where he went; nobody else left home (DECISIONS 63).
                let lived = mode == DayMode::Watched;
                match crate::wide::fire_p_day(st, or, site, start) {
                    Some(p) => out.extend(crate::wide::house_fires_as(st, or, site, LocalDay(day.0 - 1), at, p, lived)),
                    None => out.extend(st.gap("sim.wide.no_weather_or_sky", format!("{site:?}"))),
                }
                out.extend(crate::hazards::local_day_as(st, or, site, LocalDay(day.0 - 1), at, lived));
                out.extend(crate::hazards::cataclysm_day_as(st, or, site, LocalDay(day.0 - 1), at, lived));
                // The day is judged: of its movements only where each stands now is still asked for. Who is no
                // person belongs to no site, and no pass asks for him.
                let people = &st.people;
                st.whereabouts.prune_before(at, |a| a.person().and_then(|p| people.get(p)).is_none_or(|p| p.core.site == site));
            }
            DailySystem::Obligations => {
                for b in st.obligations.break_overdue(now) {
                    if st.people.get(b.debtor).is_some_and(|p| p.core.site == site) || !st.people.contains(b.debtor) {
                        out.push(SimEvent::ObligationBroken { debtor: format!("{:?}", b.debtor), creditor: format!("{:?}", b.creditor) });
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
                    out.extend(crate::work::judge_day(st, or, site, LocalDay(day.0 - 1), at));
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
            DailySystem::Weather => out.extend(crate::vital::weather_day(st, or, site, LocalDay(day.0 - 1), at)),
        }
        out
    }
}

pub(super) fn is_statistical(st: &WorldState, site: SiteId) -> bool {
    st.sites.get(site).is_some_and(|s| s.lod == Lod::Statistical)
}

/// Runs the daily pipeline of every simulated site for every local-day boundary in
/// `(site.daily_done, until]`, sites in id order per boundary time. Days beyond
/// `max_catchup_days` are folded into one `Rollup` (long skips, ARCHITECTURE.md 7.2). A Statistical site
/// settles the timeline years that ended in the interval instead (`statistical_step`).
pub fn catch_up(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<SimEvent> {
    catch_up_timed(st, or, until).into_iter().map(|(_, e)| e).collect()
}

/// `catch_up` with the instant of every event \[NEW\] (requests/we-world.md item 2): the
/// local-day boundary the system ran at, or the event's own instant where it has one.
pub fn catch_up_timed(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<(Instant, SimEvent)> {
    settle_days(st, or, until, false)
}

/// `catch_up_timed`. `missed`: the clock had passed these days before the sites came into focus, so nobody
/// acted on them whatever tier the sites have now.
pub(super) fn settle_days(st: &mut WorldState, or: &WorldOracles, until: Instant, missed: bool) -> Vec<(Instant, SimEvent)> {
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
    due.extend(unwell_days(st, Instant::MIN, |s| is_statistical(st, s).then_some(until)));
    let mut out = fold_sites(st, or, &fold);
    while let Some((t, site, day)) = due.pop_first() {
        let Some(lod) = st.sites.get(site).map(|s| s.lod) else { continue };
        if lod == Lod::Statistical {
            out.extend(statistical_step(st, or, site, day, t));
            due.extend(unwell_days(st, t, |s| (s == site).then_some(until)));
            continue;
        }
        let mode = if lod >= Lod::Active && !missed { DayMode::Watched } else { DayMode::OffScreen };
        // First, because a muster of the day counts the people of its year.
        out.extend(grow_population(st, or, site, t).map(|e| (t, e)));
        for sys in DAILY_PIPELINE {
            out.extend(sys.run_as(st, or, site, day, t, mode).into_iter().map(|e| (t, e)));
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
pub fn grow_population(st: &mut WorldState, or: &WorldOracles, site: SiteId, t: Instant) -> Option<SimEvent> {
    let (counted, gap) = match or.polity.as_ref().map(|p| p.site_people(site, t.year())) {
        Some(Ok(n)) => (n, None),
        None => (None, None),
        Some(Err(why)) => (None, st.gap("sim.population.unavailable", format!("{site:?}: {why}"))),
    };
    let origin = st.epoch.origin;
    let s = st.sites.get_mut(site)?;
    let anchor = match (counted, s.pop_anchor) {
        (Some(n), _) => crate::state::PopAnchor { base: n, at: Instant::at_minute(t.year().saturating_mul(MINUTES_PER_YEAR)).max(origin), last: n },
        (None, Some(a)) if a.last == s.population => a,
        (None, Some(_)) => crate::state::PopAnchor { base: s.population, at: t, last: s.population },
        (None, None) => crate::state::PopAnchor { base: s.population, at: s.pop_since.unwrap_or(t).min(t), last: s.population },
    };
    let years = t.since(anchor.at).as_minutes_floor().max(0) as f64 / we_core::time::STD_YEAR_MIN as f64;
    let grown = (anchor.base as f64 * we_core::math::exp(POP_GROWTH_PER_YEAR * years)).round();
    let pop = if grown.is_finite() && grown >= 0.0 && grown < u64::MAX as f64 { grown as u64 } else { anchor.base };
    s.population = pop;
    s.pop_anchor = Some(crate::state::PopAnchor { last: pop, ..anchor });
    gap
}

/// On a day nobody acted (any mode but `Watched`) every resident, worker or dependent, lives the
/// closed-form background day.
pub(super) fn economy(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, mode: DayMode, out: &mut Vec<SimEvent>) {
    let Some(s) = st.sites.get(site) else { return };
    let active = mode == DayMode::Watched;
    let ref_income = s.ref_income;
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    // Before the paydays, and also for whom a scene holds.
    crate::work::withhold_in_custody(st, site, LocalDay(day.0 - 1), 1);
    for pid in st.residents(site) {
        let mut fx = Vec::new();
        // The household purse (integration v3, life:WB-12): off screen a member eats from the
        // head's larder and cash as it does on screen (`household`).
        let pooled = crate::household::pooled_econ(st, pid);
        let Some(p) = st.people.get_mut(pid) else { continue };
        if p.scene_held.is_some() {
            continue;
        }
        // The day's bookkeeping (rent paid-to, pay dates, growth) is committed only with its money
        // and goods (integration v2, stubs:S14): a refused batch restores the person's economy and
        // mind as they were.
        let (econ0, mind0) = (p.econ.clone(), p.mind.clone());
        let mut day_events = Vec::new();
        let npc_offscreen = !active || p.ext.squad.is_some();
        // Every resident off screen lives the closed-form day, with or without a job: a dependent
        // too eats, buys and cooks (integration v3, life:WB-12: jobless residents used to keep
        // their cash and larder frozen through every skip and fold).
        if let (true, Some(mut pooled)) = (npc_offscreen, pooled) {
            // A person whose skills cannot be read does not live the day as an unskilled one: the
            // day is refused and reported, as a refused batch is.
            let sheet = match we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), p.econ.job.as_ref().and_then(|j| j.years), &p.mind.learned) {
                Ok(s) => s,
                Err(e) => {
                    out.extend(st.gap("sim.daily.economy", format!("{pid:?}:{e}")));
                    continue;
                }
            };
            let ctx = we_mind::agency::background::BackgroundCtx { seed: st.seed, pid, day: LocalDay(day.0 - 1), end_minute: at.minute().0, cal: &cal, ref_income, shop: Party::World, temper: we_mind::mind::mood::temper(st.seed, pid), sheet, dice: &dice, health_p: 0.0, cfg: &or.mind };
            // The day is planned with the purse; balances move only through the effects, so the
            // person keeps its own wallet and larder and takes the day's bookkeeping.
            let sum = we_mind::agency::background::background_day(&mut pooled, &mut p.mind, &ctx);
            p.econ = we_mind::Econ { wallet: p.econ.wallet, stock: core::mem::take(&mut p.econ.stock), ..pooled };
            day_events.push(SimEvent::Background { who: pid, day: sum.day, worked: sum.worked, meals: sum.meals });
            // Growth on the day's sleep (s07 3.2; integration v2, F2): the gains are reported.
            for (skill, gain) in &sum.skill_gains {
                day_events.push(SimEvent::Mind(we_mind::events::MindEvent::SkillGained(we_mind::events::SkillGained { pid, skill: *skill, gain: *gain })));
            }
            fx = sum.effects;
        } else {
            let (f, ev) = we_mind::effects::econ_day(&mut p.econ, pid, day);
            day_events.extend(ev.into_iter().map(SimEvent::Mind));
            fx.extend(f);
        }
        // Only the double-entry part goes through the router; needs of an off-screen day are the body system's.
        fx.retain(|e| matches!(e, we_contracts::effect::Effect::Money { .. } | we_contracts::effect::Effect::Thing { .. }));
        // What a member lacks itself is paid from the head's purse.
        let fx = crate::household::pay_from_purse(st, pid, fx);
        let applied = if fx.is_empty() { Ok(Vec::new()) } else { apply_effects(st, or, &fx, None, at) };
        match applied {
            Ok(ev) => {
                out.extend(day_events);
                out.extend(ev);
            }
            Err(e) => {
                if let Some(p) = st.people.get_mut(pid) {
                    p.econ = econ0;
                    p.mind = mind0;
                }
                out.extend(st.gap("sim.daily.economy", format!("{pid:?}:{e}")));
            }
        }
    }
}
