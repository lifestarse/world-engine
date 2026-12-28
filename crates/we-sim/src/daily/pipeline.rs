//! Runs the daily systems of a site and catches up its due days, with the day's economy, own-life facts and population growth.

use super::*;
use std::collections::BTreeMap;
use we_contracts::effect::Effect;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::lump::Sink;
use we_contracts::makeup;
use we_core::units::Money;
use we_mind::agency::background::{
    background_day, feel_day, meal_minutes, meals_missed, BackgroundCtx,
};
use we_mind::person::money::{meal_price, rent_owed};

/// \[NEW\] \[unverified\] The age from which a child born in the world knows its address and its settlement.
pub(crate) const HOME_FACTS_FROM_Y: f64 = 5.0;

/// \[NEW\] What a person lives every day he does not forget (s08 3.21 seeds these rows once, and a row
/// nobody rehearses fades within years): his address, his settlement and his occupation. A living
/// resident who holds the present value rehearses it every `OWN_LIFE_REHEARSE_DAYS`; one who holds a
/// former or a blurred value, or has forgotten it, sees it anew. The seeding begins the home rows of the people of
/// genesis, and here they are only kept up; a child born in the world learns them at home from its fifth birthday on.
pub(super) fn own_life(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let people = st.residents(site);
    own_life_of(st, &people, at)
}

/// \[NEW\] `own_life` for a settlement that comes back from a far skip: who was born or moved in it knows his home and trade
/// at the return, not from the next midnight on.
pub fn own_life_on_return(st: &mut WorldState, site: SiteId) -> Vec<SimEvent> {
    let at = st.now;
    own_life(st, site, at)
}

/// \[NEW\] `own_life` for some people, each at the settlement he is in: also for who has just moved.
pub(crate) fn own_life_of(st: &mut WorldState, people: &[PersonId], at: Instant) -> Vec<SimEvent> {
    use we_perception::knowledge::{seed::SEED_CONF, Learn, Value};
    use we_perception::KnowledgeError;
    let mut out = Vec::new();
    for pid in people.iter().copied() {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let who = we_core::id::ActorId::Person(pid);
        let city = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let born_here =
            p.core.natural.starts_with("born.") && p.core.age_years(at) >= HOME_FACTS_FROM_Y;
        let address = p.ext.address.as_ref().map(|a| a.to_string());
        let city = address.as_ref().and(city);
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
                None if seeded && !born_here && !st.knowledge.ever_learned(who, &fact, at) => {
                    continue
                }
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
    /// ended, and draws the hazards of the day that begins). The present tier of the site says whether anybody acted on that day.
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

    /// \[NEW\] The rows of the system with their instants: what happened in a body and a death in it have their own, the rest
    /// stands at the midnight `at`.
    pub(super) fn rows_at(self, rows: Vec<SimEvent>, at: Instant) -> Vec<(Instant, SimEvent)> {
        match self {
            DailySystem::Bodies => own_instants(rows, at),
            _ => rows.into_iter().map(|e| (at, e)).collect(),
        }
    }

    /// The systems of a folded day \[NEW\] (`folded_day`). Knowledge, languages and gear catch up by themselves on the
    /// first day after the fold; arrivals and attendance need somebody who acted.
    pub(super) fn in_fold(self) -> bool {
        matches!(
            self,
            DailySystem::Table
                | DailySystem::Bodies
                | DailySystem::Economy
                | DailySystem::TiesDecay
                | DailySystem::Hazards
                | DailySystem::Obligations
                | DailySystem::PolityRefresh
                | DailySystem::Enlistment
                | DailySystem::Law
                | DailySystem::Vital
                | DailySystem::Weather
        )
    }

    pub(super) fn run_as(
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
        let Some(day_min) = st.sites.get(site).map(|s| s.day_min()) else {
            out.extend(st.gap(crate::state::UNKNOWN_SITE_GAP, format!("{site:?}")));
            return out;
        };
        // The day this step settles.
        let ended = LocalDay(day.0 - 1);
        match self {
            DailySystem::Arrivals => {
                for (t, who, place) in st.whereabouts.arrive_due(at) {
                    if let Some(pid) = who.person() {
                        if st.people.get(pid).is_some_and(|p| p.is_at(site)) {
                            crate::effects::note_arrival(st, pid, place, t);
                            out.push(SimEvent::Arrived { who, place, at: t });
                        }
                    }
                }
                st.whereabouts.settle(at);
                // Before the hazards drop the trail of the day.
                crate::work::note_present(st, site, ended);
                st.end_hiding();
                st.marks.sweep(at);
            }
            DailySystem::Table => table(st, or, site, ended, at, mode, &mut out),
            DailySystem::Bodies => bodies(st, or, site, at, mode, &mut out),
            DailySystem::Knowledge => {
                out.extend(own_life(st, site, at));
                let n = st.knowledge.forget_tick(at, None).len() as u32;
                if n > 0 {
                    out.push(SimEvent::Forgot { count: n });
                }
            }
            DailySystem::TiesDecay => {
                // life:WB-12: on screen the talks of the day were acts; the hours off screen, also those of a day
                // that was watched in part, are lived here.
                out.extend(crate::contacts::off_screen_day(
                    st,
                    or,
                    site,
                    ended,
                    at,
                    mode == DayMode::Watched,
                ));
                let bases = crate::kin::kin_bases(st, site);
                st.ties.decay(now, &bases, day_min, &or.mind.ties)
            }
            DailySystem::Hazards => {
                // Who acted on the day is where he went; nobody else left home (DECISIONS 63).
                let lived = mode == DayMode::Watched;
                // Nothing is left of the ended day when the clock went through it; this is for who runs the system alone.
                out.extend(crate::hazards::draw_day(st, or, site, ended, at));
                out.extend(
                    crate::hazards::strike_due(st, or, site, at, lived)
                        .into_iter()
                        .map(|(_, e)| e),
                );
                out.extend(crate::hazards::place_gaps(st, or, site, at, lived));
                out.extend(crate::hazards::cataclysm_day_as(
                    st, or, site, ended, at, lived,
                ));
                out.extend(crate::wide::repair(st, or, site, ended, at));
                out.extend(crate::hazards::draw_day(st, or, site, day, at));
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
                out.extend(crate::estate::break_overdue(st, or, at));
                out.extend(crate::estate::news_due(st, or, site, at));
            }
            DailySystem::Economy => economy(st, or, site, day, at, mode, &mut out),
            DailySystem::Languages => crate::langs::refresh(st, or, site, at),
            DailySystem::GearSync => out.extend(crate::gear::sync(st)),
            DailySystem::PolityRefresh => {
                // First, because a muster of the day counts the people of its year, less the toll of the day.
                out.extend(grow_population(st, or, site, at));
                out.extend(crate::polity::refresh(st, or, site, day, at));
                let lost = crate::polity::casualties(st, or, site, day);
                out.extend(apply_deaths(st, or, &lost, at));
            }
            DailySystem::Enlistment => out.extend(crate::polity::enlist(st, or, site, at)),
            DailySystem::Attendance => {
                // On a day nobody acted there are no arrivals to judge by; the economy lives its work.
                if mode == DayMode::Watched {
                    out.extend(crate::work::judge_day(st, or, site, ended, at));
                }
            }
            DailySystem::Law => {
                out.extend(crate::law::take_new(st));
                out.extend(crate::law::step(st, or, site, day, at));
                // After the step: whom the guard takes at this midnight stays held without a gap.
                out.extend(crate::law::end_captivities(st, site, at));
            }
            DailySystem::Vital => out.extend(crate::vital::vital_day(st, or, site, ended, at)),
            DailySystem::Weather => out.extend(crate::vital::weather_day(st, or, site, ended, at)),
        }
        out
    }
}

pub(super) fn is_statistical(st: &WorldState, site: SiteId) -> bool {
    st.sites
        .get(site)
        .is_some_and(|s| s.lod == Lod::Statistical)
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
pub(super) fn settle_days(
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
    due.extend(unwell_days(st, or, Instant::MIN, |s| {
        is_statistical(st, s).then_some(until)
    }));
    // The body cursors say what is lived; the other work has none and is looked for from the clock on.
    due.extend(
        st.sites
            .keys()
            .filter(|id| is_statistical(st, *id))
            .filter_map(|id| next_work(st, id, st.now, until)),
    );
    let mut out = fold_sites(st, or, &fold);
    while let Some((t, site, day)) = due.pop_first() {
        let Some(lod) = st.sites.get(site).map(|s| s.lod) else {
            continue;
        };
        if lod == Lod::Statistical {
            out.extend(statistical_step(st, or, site, day, t));
            due.extend(unwell_days(st, or, t, |s| (s == site).then_some(until)));
            due.extend(next_work(st, site, t, until));
            continue;
        }
        let mode = if lod >= Lod::Active && !missed {
            DayMode::Watched
        } else {
            DayMode::OffScreen
        };
        let lived = mode == DayMode::Watched;
        // What is left of the ended day: nothing when the clock went through it, all of it on a missed one.
        out.extend(
            crate::hazards::draw_day(st, or, site, LocalDay(day.0 - 1), t)
                .into_iter()
                .map(|e| (t, e)),
        );
        out.extend(crate::hazards::strike_due(st, or, site, t, lived));
        for sys in DAILY_PIPELINE {
            let ev = sys.run_as(st, or, site, day, t, mode);
            out.extend(sys.rows_at(ev, t));
        }
        if let Some(s) = st.sites.get_mut(site) {
            s.daily_done = t;
        }
        // The hazards of minute 0 of the new day.
        out.extend(crate::hazards::strike_due(st, or, site, t, lived));
        settle_hours(st, site, t);
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

/// \[NEW\] The local day that ends at `at` is settled: its off-screen hours are forgotten.
pub(super) fn settle_hours(st: &mut WorldState, site: SiteId, at: Instant) {
    for (_, p) in st.people.iter_mut().filter(|(_, p)| p.core.site == site) {
        p.ext.off.settle(at.minute().0);
    }
}

/// \[NEW\] Where the growth of a site up to `t` starts: the count of its year when one is known (`counted`), else the
/// last anchor, or a new one when somebody set the count from outside. Such a count is that of the living, so the
/// base is the one without the losses to cataclysms (`kept`, `SiteState::kept_share`) and without the struck
/// (`SiteState::struck`); a first count is from before any loss.
fn anchor_at(
    s: &crate::state::SiteState,
    counted: Option<u64>,
    t: Instant,
    origin: Instant,
    kept: f64,
) -> crate::state::PopAnchor {
    use crate::state::PopAnchor;
    match (counted, s.pop_anchor) {
        (Some(n), _) => PopAnchor {
            base: n,
            at: Instant::at_minute(t.year().saturating_mul(MINUTES_PER_YEAR)).max(origin),
            last: n,
        },
        (None, Some(a)) if a.last == s.population => a,
        (None, Some(_)) => {
            let whole = s.population.saturating_add(s.struck);
            let whole = if kept > 0.0 {
                (whole as f64 / kept).round() as u64
            } else {
                whole
            };
            PopAnchor {
                base: whole,
                at: t,
                last: s.population,
            }
        }
        (None, None) => PopAnchor {
            base: s.population,
            at: s.pop_since.unwrap_or(t).min(t),
            last: s.population,
        },
    }
}

/// \[NEW\] The people an anchor has grown to at `t`, less those the cataclysms took.
fn grown(a: &crate::state::PopAnchor, t: Instant, kept: f64) -> u64 {
    let years = t.since(a.at).as_minutes_floor().max(0) as f64 / we_core::time::STD_YEAR_MIN as f64;
    let n = (a.base as f64 * we_core::math::exp(POP_GROWTH_PER_YEAR * years) * kept).round();
    if n.is_finite() && n >= 0.0 && n < u64::MAX as f64 {
        n as u64
    } else {
        a.base
    }
}

/// \[NEW\] What an anchor has `grown` to less those who died of what no life table holds (`SiteState::struck`), and never
/// fewer than the living who are followed by name.
fn living_count(
    st: &WorldState,
    site: SiteId,
    a: &crate::state::PopAnchor,
    t: Instant,
    kept: f64,
) -> u64 {
    let struck = st.sites.get(site).map_or(0, |s| s.struck);
    let named = st
        .people
        .values()
        .filter(|p| p.core.alive && p.is_at(site))
        .count() as u64;
    grown(a, t, kept).saturating_sub(struck).max(named)
}

/// \[NEW\] The people of a site at any instant, without writing them into the site (`grow_population`). None for an
/// unknown site and for a year whose count is refused: that gap is reported by `grow_population`.
pub(crate) fn people_at(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    t: Instant,
) -> Option<u64> {
    let counted = match &or.polity {
        Some(p) => {
            p.hear(&st.society.outside);
            p.site_people(site, t.year()).ok()?
        }
        None => None,
    };
    let s = st.sites.get(site)?;
    let kept = s.kept_share(we_hazards::cataclysm::years_of(&st.epoch, t));
    let anchor = anchor_at(s, counted, t, st.epoch.origin, kept);
    Some(living_count(st, site, &anchor, t, kept))
}

/// Sets the population of a site to its closed-form value at `t` \[NEW\] (see `PopAnchor`):
/// `round(base * exp(POP_GROWTH_PER_YEAR * std_years(t - at)))`. In a year whose people the polity oracle
/// knows (`PolityOracle::site_people`) the base is that count at the start of the year, or at the start of the
/// world in its first year, so a settlement goes the way of its country (DECISIONS 66), with its refugees and the
/// famines of the weather, and with what the world did to the country (`PolityOracle::hear`). What the cataclysms took
/// of its people is missing until they have grown again (`SiteState::kept_share`), and so is who died of hunger, heat, a
/// fire or a wound (`SiteState::struck`). Applied at every
/// daily boundary and every yearly step before the polity reads it, it depends
/// only on `t`, never on how an advance was split. Returns the gap when the count of the year is refused.
pub fn grow_population(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    t: Instant,
) -> Option<SimEvent> {
    if let Some(p) = &or.polity {
        p.hear(&st.society.outside);
    }
    let (counted, gap) = match or.polity.as_ref().map(|p| p.site_people(site, t.year())) {
        Some(Ok(n)) => (n, None),
        None => (None, None),
        Some(Err(why)) => (
            None,
            st.gap("sim.population.unavailable", format!("{site:?}: {why}")),
        ),
    };
    let epoch = st.epoch;
    let s = st.sites.get(site)?;
    let kept = s.kept_share(we_hazards::cataclysm::years_of(&epoch, t));
    let anchor = anchor_at(s, counted, t, epoch.origin, kept);
    let pop = living_count(st, site, &anchor, t, kept);
    let s = st.sites.get_mut(site)?;
    s.population = pop;
    s.pop_anchor = Some(crate::state::PopAnchor {
        last: pop,
        ..anchor
    });
    gap
}

/// \[NEW\] Whether minute `m` of the local day that starts at `start` went by off screen for a person. On a watched day
/// also the whole day of who did not act on it.
fn off_screen(p: &Person, m: i64, start: i64, watched: bool) -> bool {
    p.ext.off.holds(m)
        || p.ext.onscreen.is_none_or(|t| {
            if watched {
                t.minute().0 < start
            } else {
                t.minute().0 <= m
            }
        })
}

/// \[NEW\] Who feeds a person at a minute.
enum Host {
    Purse(PersonId),
    Country,
}

/// \[NEW\] The country feeds the prisoners of the law and the soldiers, a captor his captive, everybody else himself (with
/// the purse of his household). A captive whose captor is dead or no person is the country's.
fn host(st: &WorldState, p: &Person, pid: PersonId, m: i64) -> Host {
    use crate::law::Captor;
    let rec = st
        .society
        .captives
        .get(&pid)
        .filter(|c| crate::law::held_at(c, Instant::at_minute(m)));
    match rec.map(|c| &c.captor) {
        Some(Captor::Law) => Host::Country,
        Some(Captor::Actor(by)) => by
            .person()
            .filter(|h| st.people.get(*h).is_some_and(|x| x.core.alive))
            .map_or(Host::Country, Host::Purse),
        None if p.ext.squad.is_some() => Host::Country,
        None => Host::Purse(pid),
    }
}

/// \[NEW\] The energy one of `meals` meals of the hours from his body cursor to `to` should bring a person, at most that of
/// a meal of the table (`MarketData::meal_kcal`). `rested`: his body jumps over these hours as it is (`rest_one`), so he
/// eats what it spends, no more and no less.
pub(super) fn meal_kcal(
    p: &Person,
    cfg: &crate::oracles::SimConfig,
    to: Instant,
    meals: u32,
    rested: bool,
) -> f64 {
    let most = market().meal_kcal;
    // Whose body could not be built (its gap is on record) eats whole meals.
    let Some(b) = p.body.as_ref() else {
        return most;
    };
    let minutes = (to.since(p.cursor).as_seconds_f64() / 60.0).max(0.0);
    let want = if rested {
        b.needs.reserves.spend_kcal(minutes, 1.0, b.extra_kcal_day)
    } else {
        let met = mean_met(p.ext.met_min, p.ext.met_cover_min, minutes);
        want_kcal(b, cfg, minutes, met)
    };
    (want / f64::from(meals.max(1))).min(most)
}

/// \[NEW\] So many kcal of cooked food (`MarketData::cookshop`): the energy and its water, ml.
pub(super) fn cooked_food(kcal: f64) -> (f64, f64) {
    let spec = market().cookshop.as_str();
    let per_kg = makeup::kcal_per_kg(spec);
    if !(kcal > 0.0 && per_kg > 0.0) {
        return (0.0, 0.0);
    }
    (kcal, kcal / per_kg * makeup::water_share(spec) * ML_PER_KG)
}

/// \[NEW\] So many kcal eaten out of the fields and stores of the country, by whom no household feeds: the energy and the
/// water, ml, as far as the book of matter has it.
pub(super) fn off_the_fields(
    st: &mut WorldState,
    or: &WorldOracles,
    kcal: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> (f64, f64) {
    let spec = &market().cookshop;
    let per_kg = makeup::kcal_per_kg(spec.as_str());
    if !(kcal > 0.0 && per_kg > 0.0) {
        return (0.0, 0.0);
    }
    let grams = (kcal / per_kg * 1000.0).round() as u32;
    if grams == 0 {
        return (0.0, 0.0);
    }
    let e = Effect::Food {
        from: FoodAt::Out(Sink::Grown),
        to: FoodAt::Out(Sink::Eaten),
        spec: spec.clone(),
        grams,
    };
    match crate::larder::move_food(st, or, &e, at) {
        Ok(()) => cooked_food(f64::from(grams) / 1000.0 * per_kg),
        Err(e) => {
            out.extend(st.gap("sim.daily.fields", format!("{e:?}")));
            (0.0, 0.0)
        }
    }
}

/// \[NEW\] The board of the country: from the stall of the settlement what there is, cooked food first. The energy and the
/// water, ml; what lacks is missed.
fn board_food(
    st: &mut WorldState,
    or: &WorldOracles,
    shop: SiteId,
    kcal: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> (f64, f64) {
    let (mut got, mut water) = (0.0, 0.0);
    let cooked = &market().cookshop;
    let mut specs: Vec<SpecKey> = vec![cooked.clone()];
    if let Some(s) = st.sites.get(shop) {
        for lot in &s.market.larder.0 {
            if !specs.contains(&lot.spec) {
                specs.push(lot.spec.clone());
            }
        }
    }
    for spec in specs {
        let left = kcal - got;
        if left < 1.0 {
            break;
        }
        let Some(stall) = st.sites.get(shop).map(|s| &s.market.larder) else {
            break;
        };
        let (mut kg, mut energy) = (0.0, 0.0);
        for lot in stall.0.iter().filter(|l| l.spec == spec) {
            kg += lot.lump.kg();
            energy += lot.lump.kcal();
        }
        if !(energy > 0.0) {
            continue;
        }
        let grams = (kg * 1000.0 * (left / energy).min(1.0)).floor() as u32;
        if grams == 0 {
            continue;
        }
        // The oldest go first: what they hold is what is eaten.
        let taken = stall.clone().take(&spec, f64::from(grams) / 1000.0);
        let e = Effect::Food {
            from: FoodAt::Market(shop),
            to: FoodAt::Out(Sink::Eaten),
            spec,
            grams,
        };
        match crate::larder::move_food(st, or, &e, at) {
            Ok(()) => {
                got += taken.iter().map(|l| l.lump.kcal()).sum::<f64>();
                water += taken.iter().map(|l| l.lump.water_kg()).sum::<f64>() * ML_PER_KG;
            }
            Err(e) => out.extend(st.gap("sim.daily.board", format!("{shop:?}:{e:?}"))),
        }
    }
    (got, water)
}

/// \[NEW\] So many kcal for `eater` from the table of `payer`; where that is bare, from those of the settlement who have
/// more than they need (`larder::helpers`), unless he is on the road. The energy, the water, ml, and whether something
/// is missing.
fn set_table(
    st: &mut WorldState,
    or: &WorldOracles,
    (payer, eater): (PersonId, PersonId),
    kcal: f64,
    shop: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> (f64, f64, bool) {
    let stall = FoodAt::Market(shop);
    let (first, ev) = crate::larder::serve(st, or, payer, eater, kcal, stall, at);
    out.extend(ev);
    let (mut got, mut water) = (f64::from(first.kcal), f64::from(first.water_ml));
    let mut short = first.short;
    if short && st.people.get(eater).is_some_and(|p| !p.on_road()) {
        for helper in crate::larder::helpers(st, or, shop, payer) {
            let left = kcal - got;
            if left < 1.0 {
                short = false;
                break;
            }
            let (more, ev) = crate::larder::serve(st, or, helper, eater, left, stall, at);
            out.extend(ev);
            got += f64::from(more.kcal);
            water += f64::from(more.water_ml);
            short = more.short;
            if !short {
                break;
            }
        }
    }
    (got, water, short)
}

/// \[NEW\] The stall of the settlement is filled, then every resident sits down to the meals of the ended day whose hours
/// nobody acted out.
fn table(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    ended: LocalDay,
    at: Instant,
    mode: DayMode,
    out: &mut Vec<SimEvent>,
) {
    let Some(s) = st.sites.get(site) else { return };
    // The prices are those of the day that is lived, not of the midnight that settles it.
    let begin = s.clock(st.epoch).day_start(ended);
    out.extend(crate::prices::market_gap(st, or, site, begin));
    out.extend(crate::larder::fill(st, or, site, ended, at));
    for pid in st.residents(site) {
        out.extend(sit_down(st, or, pid, site, ended, at, mode));
    }
}

/// \[NEW\] The off-screen meals of the local day `day` of a person, from his body cursor to `to`, each at its own minute
/// (`meal_minutes`): taken from a larder, cooked or bought by who feeds him (`host`), at the stall of `shop_site`, which is
/// another settlement than his own only on the road. The body eats at its next step what left the larder
/// (`ext.off.kcal`). The cursor
/// is the mark of what is settled: `live_to` and `bodies` move it to `to` right after, so no meal is taken twice, and
/// nobody eats for hours before he came into the world or while a scene stepped his body. A meal whose minute he
/// lived on screen is his own act. In the Statistical tier no household keeps a larder up: its food comes straight out
/// of the fields.
pub(super) fn sit_down(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    shop_site: SiteId,
    day: LocalDay,
    to: Instant,
    mode: DayMode,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let watched = mode == DayMode::Watched;
    let Some(p) = st
        .people
        .get(pid)
        .filter(|p| p.core.alive && p.scene_held.is_none())
    else {
        return out;
    };
    let site = p.core.site;
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let (clock, country) = (s.clock(st.epoch), s.polity);
    let free = s.lod == Lod::Statistical && !p.on_road();
    let begins = clock.day_start(day);
    let start = begins.minute().0;
    let day_min = clock.day_start(LocalDay(day.0 + 1)).minute().0 - start;
    let (from, end) = (start.max(p.cursor.minute().0), to.minute().0);
    let mut purses: BTreeMap<PersonId, Vec<i64>> = BTreeMap::new();
    let mut board = 0u32;
    for m in meal_minutes(meals_due(p, day_min), day_min)
        .into_iter()
        .map(|m| start + m)
        .filter(|m| (from..end).contains(m))
    {
        let t = Instant::at_minute(m);
        if t < p.core.born || t >= p.core.dies {
            continue;
        }
        match host(st, p, pid, m) {
            Host::Country => board += 1,
            Host::Purse(h) if h != pid || off_screen(p, m, start, watched) => {
                purses.entry(h).or_default().push(m)
            }
            Host::Purse(_) => {}
        }
    }
    let meals = board + purses.values().map(|at| at.len() as u32).sum::<u32>();
    if meals == 0 {
        return out;
    }
    let gone = p.ext.off.within(from, end);
    let rested = mode == DayMode::Folded && !lives_day(p, or);
    let each = meal_kcal(p, &or.cfg, to, meals, rested);
    let (mut kcal, mut water) = (0.0, 0.0);
    let (mut had, mut missed, mut last) = (0u32, 0u32, None);
    if free {
        (kcal, water) = off_the_fields(st, or, each * f64::from(meals), to, &mut out);
        if let Some(p) = st.people.get_mut(pid) {
            add_food(p, kcal, water);
        }
        return out;
    }
    if board > 0 {
        let need = each * f64::from(board);
        (kcal, water) = board_food(st, or, shop_site, need, to, &mut out);
        let served = if need < 1.0 {
            board
        } else {
            meals_of(kcal, each, board)
        };
        had += served;
        missed += board - served;
        // A site without a country has nobody to charge.
        if let Some(c) = country {
            match board_price(st, or, shop_site, begins) {
                Ok(meal) => {
                    let fx = [Effect::Money {
                        from: Party::Polity(c),
                        to: Party::World,
                        amount: Money(meal.0 * i64::from(had)),
                    }];
                    match apply_effects(st, or, &fx, None, to) {
                        Ok(ev) => out.extend(ev),
                        Err(e) => out.extend(st.gap("sim.daily.board", format!("{pid:?}:{e}"))),
                    }
                }
                Err(e) => out.extend(st.gap("sim.daily.economy", format!("{pid:?}:{e}"))),
            }
        }
    }
    for (h, at) in purses {
        let n = at.len() as u32;
        let need = each * f64::from(n);
        // Who is full asks for nothing, and misses nothing.
        let eaten = if need < 1.0 {
            n
        } else {
            let (got, ml, short) = set_table(st, or, (h, pid), need, shop_site, to, &mut out);
            kcal += got;
            water += ml;
            if short {
                meals_of(got, each, n)
            } else {
                n
            }
        };
        had += eaten;
        missed += n - eaten;
        if eaten > 0 {
            last = last.max(Some(at[eaten as usize - 1]));
        }
    }
    if let Some(p) = st.people.get_mut(pid) {
        add_food(p, kcal, water);
        p.ext.off.had += had;
        p.ext.off.missed += missed;
        if missed > 0 {
            // `pass_off_screen` took him as fed over these hours. He was not: his last meal is the last he had.
            p.ext.last_meal = match last {
                Some(m) => m + (p.plan.busy_until - end).max(0),
                None => p.ext.last_meal - gone,
            };
        }
    }
    out
}

/// \[NEW\] So much of a meal may be missing and it still counts as one \[unverified\].
const MEAL_ROUNDING: f64 = 0.05;

/// How many of `n` meals of `each` kcal somebody had who got so many kcal.
pub(super) fn meals_of(got: f64, each: f64, n: u32) -> u32 {
    ((got / each + MEAL_ROUNDING).floor() as u32).min(n)
}

/// What left the larders for a person waits for the next step of his body.
fn add_food(p: &mut Person, kcal: f64, water_ml: f64) {
    let off = &mut p.ext.off;
    off.kcal = off.kcal.saturating_add(kcal.round() as u32);
    off.water_ml = off.water_ml.saturating_add(water_ml.round() as u32);
}

/// \[NEW\] What the country pays at a site for a meal of those it feeds.
fn board_price(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Result<Money, String> {
    let x = crate::prices::site_prices(st, or, site, at)
        .ok_or_else(|| format!("{site:?}:no prices"))?;
    meal_price(x).map_err(|e| e.to_string())
}

/// \[NEW\] Every resident who is alive at the end of the day is paid and settled for it: what falls due on the day that
/// opens, at every level of detail. Who lived hours of the ended day off screen lives the shift that began in them here;
/// their meals were on the `table` before. No work, no wage (`work::withhold`).
pub(super) fn economy(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    mode: DayMode,
    out: &mut Vec<SimEvent>,
) {
    let Some(s) = st.sites.get(site) else { return };
    let active = mode == DayMode::Watched;
    let clock = s.clock(st.epoch);
    let ended = LocalDay(day.0 - 1);
    let begin = clock.day_start(ended);
    let (start, end) = (begin.minute().0, at.minute().0);
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    // Before the paydays, and also for whom a scene holds.
    crate::work::withhold(st, or, site, ended, 1, None);
    for pid in st.residents(site) {
        if st.people.get(pid).is_none_or(|p| p.scene_held.is_some()) {
            continue;
        }
        // Settled as off screen on every day: a prisoner and a soldier pay their rent and work no shift.
        let serves = crate::law::in_custody(st, pid)
            || st.people.get(pid).is_some_and(|p| p.ext.squad.is_some());
        // The household purse (integration v3, life:WB-12): a member's rent and wage go by the head's
        // cash as on screen (`household`).
        let pooled = crate::household::pooled_econ(st, pid);
        // The meals of the day whose minute he lived on screen, after he and the world began.
        let seen: Vec<i64> = st
            .people
            .get(pid)
            .map(|p| {
                let since = p.core.born.max(st.epoch.origin).minute().0;
                let own = |m: &i64| {
                    *m >= since
                        && !off_screen(p, *m, start, active)
                        && matches!(host(st, p, pid, *m), Host::Purse(h) if h == pid)
                };
                meal_minutes(meals_due(p, end - start), end - start)
                    .into_iter()
                    .map(|m| start + m)
                    .filter(own)
                    .collect()
            })
            .unwrap_or_default();
        let temper = we_mind::mind::mood::temper(st.seed, pid);
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        // The day's bookkeeping (rent paid-to, pay dates, growth) is committed only with its money
        // and goods (integration v2, stubs:S14): a refused batch restores the person's economy and
        // mind as they were. Its meals are paid by themselves.
        let (econ0, mind0) = (p.econ.clone(), p.mind.clone());
        let mut day_events = Vec::new();
        let shown = p.ext.onscreen.map_or(start, |t| t.minute().0);
        // His last meal without the off-screen hours added to it since.
        let fed_at = p.ext.last_meal - p.ext.off.within(shown, end);
        let missed = p.ext.off.missed + meals_missed(&seen, fed_at, end - start);
        let off = !active
            || serves
            || p.ext.onscreen.is_none_or(|t| t.minute().0 < start)
            || p.ext.off.within(start, end) > 0;
        let fx;
        // Every resident with hours off screen lives the closed-form day, with or without a job (integration v3,
        // life:WB-12: jobless residents used to keep their cash and larder frozen through every skip and fold).
        if let (true, Some(mut pooled)) = (off, pooled) {
            // A person whose skills cannot be read does not live the day as an unskilled one: the
            // day is refused and reported, as a refused batch is.
            let sheet = match we_mind::mind::skills::skill_sheet(
                st.seed,
                pid,
                p.core.occupation.as_deref(),
                p.econ.job.as_ref().and_then(|j| j.years),
                &p.mind.learned,
            ) {
                Ok(s) => s,
                Err(e) => {
                    out.extend(st.gap("sim.daily.economy", format!("{pid:?}:{e}")));
                    continue;
                }
            };
            let begins = p
                .econ
                .job
                .as_ref()
                .and_then(|j| j.shift)
                .map_or(start, |s| start + i64::from(s.start));
            let begun = p.ext.off.holds(begins) || (!active && off_screen(p, begins, start, false));
            let works = begun && p.ext.no_work.is_none_or(|(d, _)| d != ended);
            let ctx = BackgroundCtx {
                seed: st.seed,
                pid,
                day: ended,
                pay_day: day,
                end_minute: end,
                cal: &cal,
                temper,
                sheet,
                dice: &dice,
                works,
                pays_rent: !active || serves,
                shop: FoodAt::Market(site),
                eaten: p.ext.off.had,
                missed,
                cfg: &or.mind,
            };
            // The day is planned with the purse; balances move only through the effects, so the
            // person keeps its own wallet and larder and takes the day's bookkeeping.
            let sum = background_day(&mut pooled, &mut p.mind, &ctx);
            p.econ = we_mind::Econ {
                wallet: p.econ.wallet,
                stock: core::mem::take(&mut p.econ.stock),
                larder: core::mem::take(&mut p.econ.larder),
                ..pooled
            };
            day_events.push(SimEvent::Background {
                who: pid,
                day: sum.day,
                worked: sum.worked,
                meals: sum.meals,
            });
            // Growth on the day's sleep (s07 3.2; integration v2, F2): the gains are reported.
            for (skill, gain) in &sum.skill_gains {
                day_events.push(SimEvent::Mind(we_mind::events::MindEvent::SkillGained(
                    we_mind::events::SkillGained {
                        pid,
                        skill: *skill,
                        gain: *gain,
                    },
                )));
            }
            fx = sum.effects;
        } else {
            let (f, ev) = we_mind::effects::econ_day(&mut p.econ, pid, day, FoodAt::Market(site));
            day_events.extend(ev.into_iter().map(SimEvent::Mind));
            fx = f;
            // Want is felt on a watched day too.
            let rent = p
                .econ
                .home
                .as_ref()
                .is_some_and(|h| rent_owed(h, ended).0 > 0);
            feel_day(&mut p.mind, temper, end, 0, missed, rent, &or.mind.mood);
        }
        // What a member lacks itself is paid from the head's purse.
        let fx = crate::household::pay_from_purse(st, pid, fx);
        let applied = if fx.is_empty() {
            Ok(Vec::new())
        } else {
            apply_effects(st, or, &fx, None, at)
        };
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
