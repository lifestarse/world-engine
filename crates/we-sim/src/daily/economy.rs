use super::*;

/// \[NEW\] The hurt and the ill of a site live the days from its cursor to `at` one by one (`unwell_day`), until
/// nobody is unwell any more or the stretch ends. For a stretch settled in one step (`sampled_days`): it must
/// not carry a wound or an illness over its years as fresh as on its first day. The days of a Statistical
/// site are steps of their own instead (`statistical_step`).
pub(in super::super) fn settle_unwell(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let mut done = Instant::MIN;
    while let Some(t) = unwell_days(st, done, |s| (s == site).then_some(at))
        .map(|(t, ..)| t)
        .min()
    {
        out.extend(age_folded(st, site, t));
        out.extend(unwell_day(st, or, site, t));
        done = t;
    }
    out
}

/// The subject of a `WOUND_ROW_GAP` for the body of `who` \[NEW\]: the actor and the ids of the wounds
/// that do not fit the schema, in id order. None unless the body's last step reported the gap
/// (`DataGap::WoundRow`). The same wounds give the same subject, so `WorldState::gap` reports them once.
pub fn wound_row_gap(who: ActorId, b: &Body) -> Option<String> {
    if !b.gaps.contains(&we_body::types::DataGap::WoundRow) {
        return None;
    }
    let mut ids: Vec<we_checks::WoundId> = b
        .wounds
        .iter()
        .filter(|w| !w.fits_schema())
        .map(|w| w.id)
        .collect();
    ids.sort();
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    Some(format!("{who:?}:{}", ids.join(",")))
}

/// Ages the body of a person to the identity age at `at` \[NEW\] (life:WB-07, `Body::grow_to`): a child
/// grows, an adult's age-bound norms follow. The age is absolute, so a person whom a scene holds
/// (the scene owns the body, it is left alone here) catches up at the next daily tick, and nobody
/// ages past the scheduled death. Nobody grows younger either: when a site leaves the Statistical tier
/// its catch-up lives days that lie before the age the bodies already have (`statistical_bodies`), and
/// growth is not reversible around `GROWTH_END_Y`. Err is the subject of a `BODY_AGE_GAP`: the person
/// and the refused field, without its value, which would make a new subject every day. A body that has the
/// age already is left as it is, to the last bit.
pub(in super::super) fn age_body(p: &mut Person, at: Instant) -> Result<(), String> {
    if p.scene_held.is_some() {
        return Ok(());
    }
    let (id, age) = (p.core.id, p.core.age_years(at.min(p.core.dies)));
    let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else {
        return Ok(());
    };
    if age <= b.profile.age {
        return Ok(());
    }
    b.grow_to(age).map_err(|e| match e {
        we_checks::CheckError::Invalid(i) => format!("{id:?}:{}", i.field),
        other => format!("{id:?}:{other}"),
    })
}

/// Ages the living persons of the Statistical sites at every local midnight of their site in `(after, until]`,
/// up to their scheduled death \[NEW\] (life:WB-07), and returns the gaps with the midnights they appeared at.
/// No daily pipeline runs there, so this is their only ageing; the age is the one the daily tick gives
/// everybody else, so a site that enters the focus has bodies as old as their persons.
/// The body cursors stay: the days themselves are not lived here.
/// `Body::grow_to` works from the body it finds, so one long step and several short ones differ in the
/// last bits. The steps are therefore the midnights of the site, in a fold as in the slices of an advance, and
/// never the span the caller asked for (ARCHITECTURE.md 7.2, step-size independence).
pub(in super::super) fn statistical_bodies(
    st: &mut WorldState,
    after: Instant,
    until: Instant,
) -> Vec<(Instant, SimEvent)> {
    use std::collections::BTreeMap;
    let clocks: BTreeMap<SiteId, DayClock> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod == Lod::Statistical)
        .map(|(id, s)| (id, s.clock(st.epoch)))
        .collect();
    if clocks.is_empty() {
        return Vec::new();
    }
    // A body that refuses its age does so every day: only the first midnight is told.
    let mut unaged: BTreeMap<String, Instant> = BTreeMap::new();
    for (_, p) in st.people.iter_mut().filter(|(_, p)| p.core.alive) {
        let Some(clock) = clocks.get(&p.core.site) else {
            continue;
        };
        for (_, t) in clock.days_between(after, until.min(p.core.dies)) {
            if let Err(about) = age_body(p, t) {
                unaged.entry(about).or_insert(t);
            }
        }
    }
    let mut unaged: Vec<(Instant, String)> =
        unaged.into_iter().map(|(about, t)| (t, about)).collect();
    unaged.sort();
    unaged
        .into_iter()
        .filter_map(|(t, about)| st.gap(BODY_AGE_GAP, about).map(|e| (t, e)))
        .collect()
}

/// Ages the living persons of a simulated site in a fold to `at`, or to the death that comes first \[NEW\]
/// (life:WB-07). It runs before the deaths up to `at` are settled: whoever dies inside the fold leaves a body
/// of the age of the death, not of the age before the fold.
pub(in super::super) fn age_folded(
    st: &mut WorldState,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let unaged: Vec<String> = st
        .people
        .iter_mut()
        .filter(|(_, p)| p.core.alive && p.core.site == site)
        .filter_map(|(_, p)| age_body(p, at).err())
        .collect();
    unaged
        .into_iter()
        .filter_map(|about| st.gap(BODY_AGE_GAP, about).map(|e| (at, e)))
        .collect()
}

impl Dwelling {
    /// w1 3.15 e: a day without a single action counts as lived off screen, fed, watered and slept.
    pub(in super::super) fn feeds(
        &self,
        p: &crate::state::Person,
        cfg: &crate::oracles::SimConfig,
    ) -> bool {
        cfg.offscreen_fed && !(self.active && p.ext.onscreen.is_some_and(|t| t >= self.since))
    }
}

/// The dwelling of `site` over the day that ends at `at`. None for an unknown site.
pub(in super::super) fn dwelling(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Option<Dwelling> {
    let s = st.sites.get(site)?;
    let (lat, lon, day_min) = (s.lat, s.lon, s.day_min);
    let active = s.lod == Lod::Active || s.lod == Lod::Scene;
    let clock = s.clock(st.epoch);
    let midnight = clock.day_start(
        clock
            .local(at.saturating_add(we_core::time::Span::ms(-1)))
            .day,
    );
    let since = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)));
    // One sample for everybody (w1 3.15 step 2); no weather -> gap and no thermal load.
    // [NEW] The day is lived in and around a dwelling, dressed for its air: the sheltered
    // environment, not a night in the open (which killed a whole settlement in its first winter).
    // [NEW] (w1 7.3) The day is lived in slices of at most an hour, each in the dwelling's air of
    // its own outside sample (`sky::shelter_slices`, the room lagging the outside air).
    let env = match crate::sky::sheltered_env(st, or, site, at) {
        Some(e) => e,
        None => {
            out.extend(st.gap("sim.daily.no_weather", format!("{site:?}")));
            BodyEnv::default()
        }
    };
    let slices = or
        .weather
        .as_ref()
        .and_then(|wx| crate::sky::shelter_slices(wx.as_ref(), lat, lon, day_min, at))
        .unwrap_or_default();
    Some(Dwelling {
        env,
        slices,
        ctx: StepCtx {
            day_min: f64::from(day_min),
            local_min: 0.0,
        },
        active,
        since,
        midnight,
    })
}

/// The body of a person lives from its cursor to `at` in the dwelling, at the effort logged since its
/// last step; `fed`: it lives an off-screen day, fed and watered, and has one night of eight 24ths a
/// local day. With `bed` it goes to bed at the cursor for what it has not slept yet of that night; a
/// night broken off is slept on at the next step. Who is driven by a controller is asked at `at`, so
/// each part of his night ends a minute before. He goes to bed only for a night he has begun or missed
/// (he is up since before this local midnight), at the first step that feeds him: who got up within the
/// day stays up until midnight, at the daily tick too (DECISIONS.md 35). The end of the part he is given
/// is kept in `ext.night_until`. The cause when it dies of it.
pub(in super::super) fn live_until(
    p: &mut crate::state::Person,
    or: &WorldOracles,
    d: &Dwelling,
    at: Instant,
    fed: bool,
    bed: bool,
) -> Option<String> {
    let cursor = p.cursor;
    let dt = at.since(cursor).as_seconds_f64();
    let b = p.body.as_mut()?;
    if dt <= 0.0 {
        return None;
    }
    let met = take_met(&mut p.ext, dt / 60.0);
    let mut sink = Vec::new();
    if fed {
        ration(b, &or.cfg, &or.body, dt / 60.0, met);
        // On the body's own clock: a fold moves the cursor and leaves the body behind it.
        let midnight = b.now_min() - cursor.since(d.midnight).as_seconds_f64() / 60.0;
        let had = slept_past(b, midnight);
        // Less than a minute is the rounding of the anchor, not a rest of the night.
        let rest = 8.0 * d.ctx.day_min / 24.0 - had;
        let driven = matches!(p.control, ControlKind::External(_));
        // In a scene he sleeps and wakes by the scene.
        let free = bed || p.scene_held.is_none();
        let goes = free && (had > 0.0 || if driven { up_since(b) <= midnight } else { bed });
        let minutes = if driven {
            rest.min(dt / 60.0 - 1.0)
        } else {
            rest
        };
        if goes && rest >= 1.0 && minutes > 0.0 && sleep_on(b, had, minutes, &d.ctx, &mut sink) {
            p.ext.night_until = Some(b.needs.sleep.until);
        }
    }
    step_sheltered(
        b, &d.slices, &d.env, cursor, at, met, &d.ctx, &or.body, &mut sink,
    );
    p.cursor = at;
    (!b.vit.alive).then(|| {
        b.vit
            .death_cause
            .map(|c| format!("{c:?}").to_lowercase())
            .unwrap_or_else(|| "body".to_string())
    })
}

/// Minutes of the last sleep of a body when it reached past the minute `midnight` of its clock: the
/// night it has had in the local day that starts there. 0 when it has not slept in that day.
pub(in super::super) fn slept_past(b: &Body, midnight: f64) -> f64 {
    let s = &b.needs.sleep;
    if s.asleep && s.until > midnight {
        s.until - s.since
    } else {
        0.0
    }
}

/// The minute of its clock an awake body got up at: the end of its last sleep, or the start of its
/// waking span when no sleep is on record.
pub(in super::super) fn up_since(b: &Body) -> f64 {
    let s = &b.needs.sleep;
    if s.asleep {
        s.until
    } else {
        s.since
    }
}

/// An awake body goes to bed for `minutes`, going on with a night it has already slept `had` minutes
/// of. The parts are kept as one sleep of `had + minutes`, without the waking time between them: its
/// start is moved, and with it the pressure there, so that the pressure of this minute stays as it is.
/// False when it did not go to bed: it sleeps already, or is unconscious.
pub(in super::super) fn sleep_on(
    b: &mut Body,
    had: f64,
    minutes: f64,
    ctx: &StepCtx,
    sink: &mut Vec<we_body::types::BodyEvent>,
) -> bool {
    if b.asleep() {
        return false;
    }
    b.fall_asleep(Some(minutes), None, ctx, sink);
    let abed = b.asleep();
    if abed {
        let s = &mut b.needs.sleep;
        s.since -= had;
        s.s0 *= we_core::math::exp(had / we_body::needs::TAU_SLEEP_MIN);
    }
    abed
}

/// \[NEW\] `catch_up_person` for who is asked at `at`, or is seen there by one who is. A person driven by
/// a controller may still lie in the off-screen night he was given while nobody drove him: it is broken
/// off here, also when his body already stands at `at`, and slept on when he only waits (DECISIONS.md 35).
/// Only that night is (`ext.night_until` is its end): a sleep he fell into from exhaustion, by himself or
/// in a scene, runs on (s06 3.21), and so does a sleep he chose himself (`Effect::Need` of sleep sets
/// `ext.woke` to its end). A sleeper decides nothing: he is busy until that sleep is over, and is asked
/// then. The sleep of who is busy or in a scene is left alone: he is not asked now.
pub fn bring_to_decision(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let out = catch_up_person(st, or, pid, at);
    let ctx = st.step_ctx(pid, at);
    let now = at.minute().0;
    let Some(p) = st.people.get_mut(pid) else {
        return out;
    };
    let asked = p.core.alive
        && matches!(p.control, ControlKind::External(_))
        && p.scene_held.is_none()
        && p.plan.busy_until <= now;
    if !asked {
        return out;
    }
    let given = p.ext.night_until.filter(|_| p.ext.woke <= now);
    let Some(b) = p.body.as_mut().filter(|b| b.asleep()) else {
        return out;
    };
    let left = b.needs.sleep.until - b.now_min();
    if given == Some(b.needs.sleep.until) || left < SLEEP_ROUNDING_MIN {
        let night = b.needs.sleep.clone();
        b.wake(
            we_body::types::Cause::Rested,
            &ctx,
            &or.body,
            &mut Vec::new(),
        );
        // The night stays on record up to this minute, as one that ended by itself does.
        b.needs.sleep = we_body::needs::SleepAnchor {
            until: b.now_min(),
            ..night
        };
    } else {
        // `left` is on the body's own clock, which a fold leaves behind the world's.
        let old = std::mem::replace(
            &mut p.plan.busy_until,
            now.saturating_add(left.ceil() as i64),
        );
        st.schedule_wake(pid, Some(old));
    }
    out
}

/// \[NEW\] Brings the body of one person up to `at` between two daily ticks, as the daily tick would
/// have done: same room, same logged effort, and food, water and sleep for who has not acted within the
/// day before `at` (w1 3.15 e). The night belongs to the start of the local day, so only a step from
/// midnight or before puts an undriven person to bed: a later one lives waking hours, but for the rest
/// of a night that was broken off (`live_until`). A body is stepped once a day, so
/// whoever reads or changes it at a moment of the day (a scene that opens, an act that puts it to sleep
/// or gives it drink) first brings it there. A body already at `at` or past it is left alone.
pub fn catch_up_person(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let (mut out, died) = live_to(st, or, pid, at);
    if let Some(cause) = died {
        out.extend(apply_deaths(st, &[(pid, cause)], at));
    }
    out
}

/// \[NEW\] The body step of `catch_up_person` alone, with the cause when the body died of it. The death is
/// in the body only: whoever calls this records it. An open scene does so for a member whose body it
/// brings up to a moment, with the other deaths of that moment.
pub fn live_to(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> (Vec<SimEvent>, Option<String>) {
    let mut out = Vec::new();
    let Some(site) = st
        .people
        .get(pid)
        .filter(|p| p.core.alive && p.body.is_some() && at > p.cursor)
        .map(|p| p.core.site)
    else {
        return (out, None);
    };
    let Some(d) = dwelling(st, or, site, at, &mut out) else {
        return (out, None);
    };
    let Some(p) = st.people.get_mut(pid) else {
        return (out, None);
    };
    let (fed, bed) = (d.feeds(p, &or.cfg), p.cursor <= d.midnight);
    let died = live_until(p, or, &d, at, fed, bed);
    (out, died)
}

/// The bodies of a site up to `at`. On a folded day only the hurt and the ill live the day in their bodies:
/// a hazard of the fold wounds people, and without the days between them the wounds of years would all be
/// fresh at its end, as an illness from before it would still be at the same day of its course. The healthy
/// skip the day (`rest_bodies`), nobody infects anybody, and the creatures wait.
pub(in super::super) fn bodies(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    mode: DayMode,
    out: &mut Vec<SimEvent>,
) {
    let folded = mode == DayMode::Folded;
    if folded {
        rest_bodies(st, site, at, |p| !is_unwell(p));
        if !st
            .people
            .iter()
            .any(|(_, p)| p.core.alive && p.core.site == site && is_unwell(p))
        {
            return;
        }
    }
    let Some(d) = dwelling(st, or, site, at, out) else {
        return;
    };
    // Whether anybody acted is a matter of the day, not of the tier the site has now: a missed day is
    // settled when the site is in focus again.
    let d = Dwelling {
        active: mode == DayMode::Watched,
        ..d
    };
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    let mut gaps: Vec<(&'static str, String)> = Vec::new();
    // Daily illness exposure (w1 3.15 d): the illnesses carried by the other living persons who
    // stand in the same place, one disease save per illness with the number of carriers as contacts.
    let exposure = if folded {
        Default::default()
    } else {
        illness_contacts(st, site)
    };
    for pid in st.residents(site) {
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        if p.scene_held.is_some() || (folded && !is_unwell(p)) {
            continue;
        }
        if let (Some(b), Some(rows)) = (p.body.as_mut(), exposure.get(&pid)) {
            for (ill, n) in rows {
                if b.expose(*ill, *n, 1.0, &or.body) {
                    out.push(SimEvent::FellIll {
                        who: pid,
                        illness: format!("{ill:?}"),
                    });
                }
            }
        }
        // A day without a single action counts as lived off screen: fed, watered, slept (w1
        // 3.15 e, 887-895). Whoever acted on screen that day (NPC or driven) lives by its
        // actions: it eats and drinks what it bought, cooked and drank, through the household
        // purse when it has one (`household`), and goes hungry when nobody can pay
        // (integration v2, life:WB-02: every NPC used to be fed for free even on screen).
        // Meals and drinks of the day are in the gut and count against the ration.
        let fed = d.feeds(p, &or.cfg);
        let died = live_until(p, or, &d, at, fed, true);
        let unfit = p
            .body
            .as_ref()
            .and_then(|b| wound_row_gap(ActorId::Person(pid), b));
        gaps.extend(unfit.map(|about| (WOUND_ROW_GAP, about)));
        // The body is as old as the person (life:WB-07): children grow day by day.
        gaps.extend(age_body(p, at).err().map(|about| (BODY_AGE_GAP, about)));
        if let Some(cause) = died {
            deaths.push((pid, cause));
        }
    }
    for (code, about) in gaps {
        out.extend(st.gap(code, about));
    }
    out.extend(apply_deaths(st, &deaths, at));
    if folded {
        return;
    }
    out.extend(settle_deaths(st, at));
    creatures(st, or, site, at, &d.ctx, out);
}

/// [NEW] Creature bodies of a site are stepped at the daily tick like persons: from their cursor
/// to the boundary, resting, in the outside environment (no rations: wild animals are not fed). They
/// live in the open: the one outside sample of the boundary, not the dwelling's. The body step reads no
/// light, slope or ground surface, so they are not sampled and stay unknown.
pub(in super::super) fn creatures(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    ctx: &StepCtx,
    out: &mut Vec<SimEvent>,
) {
    let ids: Vec<we_core::id::CreatureId> = st
        .creatures
        .iter()
        .filter(|(_, c)| c.site == site && c.alive)
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return;
    }
    let env = crate::sky::outside_weather(st, or, site, at)
        .map(|w| crate::sky::body_env(&w, None, None, None))
        .unwrap_or_default();
    for id in ids {
        let Some(c) = st.creatures.get_mut(id) else {
            continue;
        };
        let Some(cursor) = c.cursor else {
            c.cursor = Some(at);
            continue;
        };
        let dt = at.since(cursor).as_seconds_f64();
        c.cursor = Some(at);
        let Some(b) = c.body.as_mut() else { continue };
        if dt <= 0.0 {
            continue;
        }
        let mut sink = Vec::new();
        b.step(dt, &env, &BodyAction::default(), ctx, &or.body, &mut sink);
        let unfit = wound_row_gap(ActorId::Creature(id), b);
        if !b.vit.alive {
            let cause = b
                .vit
                .death_cause
                .map(|c| format!("{c:?}").to_lowercase())
                .unwrap_or_else(|| "body".to_string());
            c.alive = false;
            out.push(SimEvent::CreatureDied { id, cause });
        }
        if let Some(about) = unfit {
            out.extend(st.gap(WOUND_ROW_GAP, about));
        }
    }
}

/// On a day nobody acted (any mode but `Watched`) every resident, worker or dependent, lives the
/// closed-form background day.
pub(in super::super) fn economy(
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
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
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
            let ctx = we_mind::agency::background::BackgroundCtx {
                seed: st.seed,
                pid,
                day: LocalDay(day.0 - 1),
                end_minute: at.minute().0,
                cal: &cal,
                ref_income,
                shop: Party::World,
                temper: we_mind::mind::mood::temper(st.seed, pid),
                sheet,
                dice: &dice,
                health_p: 0.0,
                cfg: &or.mind,
            };
            // The day is planned with the purse; balances move only through the effects, so the
            // person keeps its own wallet and larder and takes the day's bookkeeping.
            let sum = we_mind::agency::background::background_day(&mut pooled, &mut p.mind, &ctx);
            p.econ = we_mind::Econ {
                wallet: p.econ.wallet,
                stock: core::mem::take(&mut p.econ.stock),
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
            let (f, ev) = we_mind::effects::econ_day(&mut p.econ, pid, day);
            day_events.extend(ev.into_iter().map(SimEvent::Mind));
            fx.extend(f);
        }
        // Only the double-entry part goes through the router; needs of an off-screen day are the body system's.
        fx.retain(|e| {
            matches!(
                e,
                we_contracts::effect::Effect::Money { .. }
                    | we_contracts::effect::Effect::Thing { .. }
            )
        });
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
