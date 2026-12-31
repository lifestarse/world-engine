//! The bodies of residents and creatures over the days: ageing, sleep, food, wounds, illness and the dwelling they live in.

use super::*;
use crate::air::SiteAir;
use std::collections::{BTreeMap, BTreeSet};

/// \[NEW\] The hurt, the ill and the starved of a site live the days from their body cursors to `at` one by one
/// (`unwell_day`), until nobody is unwell any more or the stretch ends: a stretch settled in longer steps must
/// not carry a wound or an illness over its years as fresh as on its first day, and what a hazard did days before
/// `at` has its days up to `at`.
pub(crate) fn settle_unwell(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let mut done = Instant::MIN;
    while let Some(t) = unwell_days(st, or, done, |s| (s == site).then_some(at))
        .map(|(t, ..)| t)
        .min()
    {
        out.extend(age_folded(st, or, site, t));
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

/// Ages the body of a person to the identity age at `at` \[NEW\] (life:WB-07, `Body::grow_to`), in the years of a
/// human body (`life::human_age`): a child
/// grows, an adult's age-bound norms follow. The age is absolute, so a person whom a scene holds
/// (the scene owns the body, it is left alone here) catches up at the next daily tick, and nobody
/// ages past the scheduled death. Nobody grows younger either: when a site leaves the Statistical tier
/// its catch-up lives days that lie before the age the bodies already have (`statistical_days`), and
/// growth is not reversible around `GROWTH_END_Y`. Err is the subject of a `BODY_AGE_GAP`: the person
/// and the refused field, without its value, which would make a new subject every day. A body that has the
/// age already is left as it is, to the last bit.
pub(super) fn age_body(p: &mut Person, or: &WorldOracles, at: Instant) -> Result<(), String> {
    if p.scene_held.is_some() {
        return Ok(());
    }
    let (id, age) = (
        p.core.id,
        crate::life::human_age(or, &p.core, at.min(p.core.dies)),
    );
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

/// \[NEW\] The living of the Statistical sites, read once per advance: the dead of a thousand years are not scanned
/// daily. Who arrives from another settlement is not in it, so it is read again after an arrival (`road::settle`).
pub(super) struct Living(BTreeMap<SiteId, BTreeSet<PersonId>>);

impl Living {
    pub(super) fn of(st: &WorldState) -> Living {
        let mut at: BTreeMap<SiteId, BTreeSet<PersonId>> = st
            .sites
            .iter()
            .filter(|(_, s)| s.lod == Lod::Statistical)
            .map(|(id, _)| (id, BTreeSet::new()))
            .collect();
        if !at.is_empty() {
            for (pid, p) in st
                .people
                .living()
                .filter(|(_, p)| p.core.alive && !p.on_road())
            {
                if let Some(here) = at.get_mut(&p.core.site) {
                    here.insert(pid);
                }
            }
        }
        Living(at)
    }
}

/// \[NEW\] The local midnights of the Statistical sites after their `vital_done` up to `until`, in the order (instant,
/// site): the natural deaths up to it, the age of the bodies (life:WB-07), then the vital day
/// (`vital::vital_day_of`). It stops after the first midnight that made somebody unwell, a birth,
/// and returns it: the caller must put the days that body lives into its order. It moves `st.now` along, never to
/// `until` itself.
/// `Body::grow_to` works from the body it finds, so one long step and several short ones differ in the
/// last bits. The steps are therefore the midnights of the site, in a fold as in the slices of an advance, and
/// never the span the caller asked for (ARCHITECTURE.md 7.2, step-size independence).
pub(super) fn statistical_days(
    st: &mut WorldState,
    or: &WorldOracles,
    living: &mut Living,
    until: Instant,
    out: &mut Vec<(Instant, SimEvent)>,
) -> Option<Instant> {
    // Not after `st.now`: two sites can share a midnight, and a halt at the first must not lose the second.
    let midnight = |st: &WorldState, site: SiteId, after: Instant| {
        let clock = st.sites.get(site)?.clock(st.epoch);
        clock
            .days_between(after, until)
            .next()
            .map(|(day, t)| (t, site, day))
    };
    let mut next: BTreeSet<(Instant, SiteId, LocalDay)> = living
        .0
        .keys()
        .filter_map(|site| midnight(st, *site, st.sites.get(*site)?.vital_done))
        .collect();
    while let Some((t, site, day)) = next.pop_first() {
        next.extend(midnight(st, site, t));
        let here = living.0.entry(site).or_default();
        here.retain(|pid| {
            st.people
                .get(*pid)
                .is_some_and(|p| p.core.alive && p.is_at(site))
        });
        if here
            .iter()
            .any(|pid| st.people.get(*pid).is_some_and(|p| p.core.dies <= t))
        {
            out.extend(settle_off_screen(st, or, site, t));
            here.retain(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive));
        }
        let ids: Vec<PersonId> = here.iter().copied().collect();
        // A body that refuses its age does so every day: `gap` tells a subject once.
        let unaged: Vec<String> = ids
            .iter()
            .filter_map(|pid| {
                st.people
                    .get_mut(*pid)
                    .and_then(|p| age_body(p, or, t).err())
            })
            .collect();
        out.extend(
            unaged
                .into_iter()
                .filter_map(|about| st.gap(BODY_AGE_GAP, about))
                .map(|e| (t, e)),
        );
        let rows = crate::vital::vital_day_of(st, or, site, LocalDay(day.0 - 1), t, &ids);
        let mut births = false;
        for e in &rows {
            // A newborn, or one of the townspeople who gets a name.
            if let SimEvent::PersonBorn { who, .. } | SimEvent::Materialised { who, .. } = e {
                births = true;
                here.insert(*who);
            }
        }
        out.extend(own_instants(rows, t));
        st.now = st.now.max(t);
        if births {
            return Some(t);
        }
    }
    None
}

/// Ages the living persons of a Statistical site to `at`, or to the death that comes first \[NEW\]
/// (life:WB-07). It runs before the deaths up to `at` are settled: whoever dies by then leaves a body
/// of the age of the death.
pub(super) fn age_folded(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let unaged: Vec<String> = (st.residents(site).into_iter())
        .filter_map(|pid| age_body(st.people.get_mut(pid)?, or, at).err())
        .collect();
    unaged
        .into_iter()
        .filter_map(|about| st.gap(BODY_AGE_GAP, about).map(|e| (at, e)))
        .collect()
}

/// \[NEW\] Who dies of age at `at` leaves a body of that age, wherever the death is settled. A body that refuses its age is
/// told of at the midnights.
pub(crate) fn age_to_the_end(st: &mut WorldState, or: &WorldOracles, who: PersonId, at: Instant) {
    if let Some(p) = st.people.get_mut(who) {
        let _ = age_body(p, or, at);
    }
}

/// \[NEW\] Meals a person sits down to in a local day of `day_min` minutes: as many as bring, each until he is sated, what
/// his body spends at rest, with what a pregnant or nursing woman needs besides, and what it lacks from the work and the
/// hunger of the days before, as far as the gut takes it.
pub(crate) fn meals_due(p: &Person, day_min: i64) -> u32 {
    let minutes = day_min as f64;
    // A person whose body could not be built (its gap is on record) eats as a grown human.
    let Some(b) = p.body.as_ref() else {
        return we_body::needs::plates_in(minutes) as u32;
    };
    let r = &b.needs.reserves;
    let day = r.spend_kcal(minutes, 1.0, b.besides_kcal_day(minutes));
    r.meals_for((day + r.owed_kcal()).min(day.max(r.gut_kcal_in(minutes))))
}

impl Dwelling {
    /// w1 3.15 e: a day without a single action counts as lived off screen, watered and slept; its food is what the
    /// household put on the table (`sit_down`).
    pub(super) fn feeds(&self, p: &Person) -> bool {
        !(self.active && p.ext.onscreen.is_some_and(|t| t >= self.since))
    }
}

/// The dwelling of `site` over the day that ends at `at`, a home with wood enough, and the air it is read from (None
/// without weather). None for an unknown site.
pub(super) fn dwelling(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Option<(Dwelling, Option<SiteAir>)> {
    let s = st.sites.get(site)?;
    let (lat, lon, day_min, len) = (s.lat, s.lon, s.day_min(), s.local_day.len);
    let active = s.lod == Lod::Active || s.lod == Lod::Scene;
    let clock = s.clock(st.epoch);
    let day = clock.local(at.saturating_add(Span::ms(-1))).day;
    let midnight = clock.day_start(day);
    let since = at.saturating_add(-len);
    // One sample for everybody (w1 3.15 step 2); no weather -> gap and no thermal load.
    // [NEW] The day is lived in and around a dwelling, dressed for its air: the sheltered
    // environment, not a night in the open (which killed a whole settlement in its first winter).
    // [NEW] (w1 7.3) The day is lived in slices of at most an hour, each in the dwelling's air of
    // its own outside sample (`sky::shelter_slices`, the room lagging the outside air).
    // What each person has of it is `SiteAir::day_of`.
    let warm = crate::fires::site_warmth(st, or, site);
    let env = match crate::sky::shelter_at(or, lat, lon, len, at, warm) {
        Some(e) => e,
        None => {
            out.extend(st.gap("sim.daily.no_weather", format!("{site:?}")));
            crate::sky::place_env(or.place_at(lat, lon, at))
        }
    };
    let air = crate::air::site_air(st, or, site, midnight, at);
    let slices = air.as_ref().map(|a| a.rows.clone()).unwrap_or_default();
    let foul = crate::illness::water_fouled(st, site, at.saturating_add(Span::ms(-1)));
    let d = Dwelling {
        env,
        slices,
        ctx: StepCtx {
            day_min: f64::from(day_min),
            local_min: 0.0,
        },
        active,
        since,
        midnight,
        day,
        foul,
    };
    Some((d, air))
}

/// \[NEW\] What the step of a body asks of the oracles: rules alone, so that many bodies can be stepped side by side.
#[derive(Copy, Clone)]
pub(super) struct BodyRules<'a> {
    cfg: &'a crate::oracles::SimConfig,
    body: &'a we_body::params::BodyParams,
}

impl BodyRules<'_> {
    pub(super) fn of(or: &WorldOracles) -> BodyRules<'_> {
        BodyRules {
            cfg: &or.cfg,
            body: &or.body,
        }
    }
}

/// \[NEW\] What a step of a body left: its rows, and the cause and the instant of the death when it died in it.
#[derive(Default)]
pub(super) struct Lived {
    pub events: Vec<SimEvent>,
    pub death: Option<(String, Instant)>,
}

/// \[NEW\] The world instant of a body event of a step that began at `body0` on the body's clock and at `world0` in the
/// world and ends at `at`. The clock of a body may stand behind the world's (it rested in a fold), so the time of
/// an event is taken as a distance from the start of the step.
fn world_at(ev: Instant, body0: Instant, world0: Instant, at: Instant) -> Instant {
    world0
        .saturating_add(ev.since(body0))
        .clamp(world0, at.max(world0))
}

/// \[NEW\] The rows of what happened in a body on a step nobody watched (`SimEvent::Body`): faints, fevers, limbs lost,
/// illnesses that end and the like. A death has its own row, and sleep and waking are routine. `body0`, `world0`: the
/// start of the step on the clock of the body and in the world; `at`: its end.
pub fn body_rows(
    who: ActorId,
    evs: &[we_body::types::BodyEvent],
    body0: Instant,
    world0: Instant,
    at: Instant,
    p: &we_body::params::BodyParams,
) -> Vec<SimEvent> {
    use we_body::types::BodyEventKind as K;
    // Who came to within the step he fainted in: the two rows tell how long he was gone.
    let mut down = false;
    let row = |e: &we_body::types::BodyEvent| {
        let came_to = e.kind == K::Woke && down;
        down = (down || e.kind == K::Faint) && !came_to;
        let detail = match &e.kind {
            K::Woke if came_to => None,
            K::LimbThreat { part } | K::LimbLost { part } | K::Frostbite { part } => {
                Some(format!("{part:?}").to_lowercase())
            }
            K::FellIll { id } | K::Recovered { id } => Some(crate::illness::name_of(*id, p)),
            K::Infected { .. }
            | K::InfectionCleared { .. }
            | K::Fever { .. }
            | K::Sepsis { .. }
            | K::Healed { .. }
            | K::Faint
            | K::Vomit
            | K::Seizure
            | K::Shock { .. }
            | K::BurnShock
            | K::Hypothermia
            | K::Heatstroke
            | K::HeatExhaustion
            | K::Dehydration { .. } => None,
            _ => return None,
        };
        let kind = we_contracts::scales::BodyEventKind::from(&e.kind)
            .key()
            .to_string();
        Some(SimEvent::Body {
            who,
            at: world_at(e.at, body0, world0, at),
            kind,
            detail,
            cause: e.cause.map(|c| format!("{c:?}").to_lowercase()),
        })
    };
    evs.iter().filter_map(row).collect()
}

/// \[NEW\] \[unverified\] A day of whose effort the heat takes so large a share is a day without work.
const HEAT_LOST_DAY: f64 = 0.5;

/// The body of a person lives from its cursor to `at` in the dwelling, at the effort logged since its
/// last step. It eats what left the larders for it over these hours (`ext.off.kcal`, `sit_down`), no more and no less.
/// `fed`: it lives an off-screen span, watered whenever it misses water, and has one night a
/// local day, as long as somebody of its age sleeps (`sleep_need_min`). With `bed` it goes to bed at the cursor for what it has not slept yet of that night; a
/// night broken off is slept on at the next step. Who is driven by a controller is asked at `at`, so
/// each part of his night ends a minute before. He goes to bed only for a night he has begun or missed
/// (he is up since before this local midnight), at the first step that feeds him: who got up within the
/// day stays up until midnight, at the daily tick too (DECISIONS.md 35). The end of the part he is given
/// is kept in `ext.night_until`. When the heat let him do little of the effort of the day, it is a day without work
/// (`NoWork::Heat`).
pub(super) fn live_until(
    p: &mut Person,
    or: BodyRules<'_>,
    d: &Dwelling,
    has: &Wardrobe,
    who: PersonId,
    at: Instant,
    fed: bool,
    bed: bool,
) -> Lived {
    let cursor = p.cursor;
    let dt = at.since(cursor).as_seconds_f64();
    let mut lived = Lived::default();
    let labour = crate::care::in_labour(p);
    let meal = if dt > 0.0 && p.body.is_some() {
        take_food(p)
    } else {
        we_body::book::Meal::default()
    };
    let Some(b) = p.body.as_mut() else {
        return lived;
    };
    if dt <= 0.0 {
        return lived;
    }
    let body0 = b.now();
    let met = take_met(&mut p.ext, dt / 60.0);
    let mut sink = Vec::new();
    let eaten_ml = meal.water_ml;
    if meal.kcal > 0.0 || eaten_ml > 0.0 {
        b.eat_meal(meal);
    }
    if fed {
        if let Some(id) = drink_ration(
            b,
            or.cfg,
            or.body,
            dt / 60.0,
            eaten_ml,
            d.foul,
            d.ctx.day_min,
        ) {
            lived.events.push(SimEvent::FellIll {
                who,
                illness: crate::illness::name_of(id, or.body),
            });
        }
        // On the body's own clock: a fold moves the cursor and leaves the body behind it.
        let midnight = b.now_min() - cursor.since(d.midnight).as_seconds_f64() / 60.0;
        let had = slept_past(b, midnight);
        // Less than the rounding of the anchor is no rest of the night. A part of a minute is: who is asked every half
        // hour loses a minute of it each time, and what is left at last is as long as the times he was asked make it.
        let rest = we_body::sleep::sleep_need_min(b.profile.age, d.ctx.day_min) - had;
        let driven = matches!(p.control, ControlKind::External(_));
        // In a scene he sleeps and wakes by the scene.
        let free = bed || p.scene_held.is_none();
        // Who bleeds or gives birth does not lie down to sleep.
        let goes = free
            && !b.bleeds()
            && !labour
            && (had > 0.0 || if driven { up_since(b) <= midnight } else { bed });
        let minutes = if driven {
            rest.min(dt / 60.0 - 1.0)
        } else {
            rest
        };
        if goes
            && rest >= SLEEP_ROUNDING_MIN
            && minutes > 0.0
            && sleep_on(b, had, minutes, &d.ctx, &mut sink)
        {
            p.ext.night_until = Some(b.needs.sleep.until);
        }
    }
    let undone = step_sheltered(
        b, has, &d.slices, &d.env, cursor, at, met, fed, &d.ctx, or.body, &mut sink,
    );
    // The heat of a fire he sat at is in his body now.
    p.ext.by_fire.retain(|(_, to, _)| *to > at);
    if undone * dt / 60.0 >= HEAT_LOST_DAY * d.ctx.day_min {
        p.ext.no_work = Some((d.day, crate::work::NoWork::Heat));
    }
    p.cursor = at;
    lived.events.extend(body_rows(
        ActorId::Person(who),
        &sink,
        body0,
        cursor,
        at,
        or.body,
    ));
    if !b.vit.alive {
        let cause = b
            .vit
            .death_cause
            .map(|c| format!("{c:?}").to_lowercase())
            .unwrap_or_else(|| "body".to_string());
        // Without a row of the death he was dead before this step.
        let died = sink
            .iter()
            .find(|e| e.kind == we_body::types::BodyEventKind::Death)
            .map_or(at, |e| world_at(e.at, body0, cursor, at));
        lived.death = Some((cause, died));
    }
    lived
}

/// \[NEW\] `live_until` for a span that may begin off screen (a site that came into focus in the middle of a day): the
/// part up to the end of the off-screen hours is watered and slept, the rest is lived by its acts. The rows follow
/// each other, and the first death ends it.
pub(super) fn live_parts(
    p: &mut Person,
    or: BodyRules<'_>,
    d: &Dwelling,
    has: &Wardrobe,
    who: PersonId,
    at: Instant,
    bed: bool,
) -> Lived {
    let mut fed = d.feeds(p);
    let mut first = Lived::default();
    if !fed {
        if let Some(end) = p
            .ext
            .off
            .end_of(p.cursor.minute().0)
            .map(Instant::at_minute)
        {
            if end >= at {
                fed = true;
            } else {
                first = live_until(p, or, d, has, who, end, true, bed);
                if first.death.is_some() {
                    return first;
                }
            }
        }
    }
    // A night broken off by the end of the off-screen hours is not begun again by a span on screen.
    let rest = live_until(p, or, d, has, who, at, fed, bed);
    first.events.extend(rest.events);
    Lived {
        events: first.events,
        death: rest.death,
    }
}

/// Minutes of the last sleep of a body when it reached past the minute `midnight` of its clock: the
/// night it has had in the local day that starts there. 0 when it has not slept in that day.
pub(super) fn slept_past(b: &Body, midnight: f64) -> f64 {
    let s = &b.needs.sleep;
    if s.asleep && s.until > midnight {
        s.until - s.since
    } else {
        0.0
    }
}

/// The minute of its clock an awake body got up at: the end of its last sleep, or the start of its
/// waking span when no sleep is on record.
pub(super) fn up_since(b: &Body) -> f64 {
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
pub(super) fn sleep_on(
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

/// \[NEW\] A sleeper is woken out of the night the day gave him. The night stays on record up to this minute, as one
/// that ended by itself does.
fn rise(b: &mut Body, ctx: &StepCtx, params: &we_body::params::BodyParams) {
    let night = b.needs.sleep.clone();
    b.wake(we_body::types::Cause::Rested, ctx, params, &mut Vec::new());
    b.needs.sleep = we_body::needs::SleepAnchor {
        until: b.now_min(),
        ..night
    };
}

/// \[NEW\] Brings a person to the minute of his act. Who acts is up: the night the day gave him
/// (`ext.night_until`) is broken off here. A sleep of exhaustion or one he chose runs on, and then he cannot do
/// what needs waking senses. In a scene the scene steps his body.
pub fn ready_to_act(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    if st.people.get(pid).is_none_or(|p| p.scene_held.is_some()) {
        return Vec::new();
    }
    let out = catch_up_person(st, or, pid, at);
    let (ctx, now) = (st.step_ctx(pid, at), at.minute().0);
    if let Some(p) = st.people.get_mut(pid).filter(|p| p.core.alive) {
        let given = p.ext.night_until.filter(|_| p.ext.woke <= now);
        if let Some(b) = p.body.as_mut().filter(|b| b.asleep()) {
            if given == Some(b.needs.sleep.until)
                || b.needs.sleep.until - b.now_min() < SLEEP_ROUNDING_MIN
            {
                rise(b, &ctx, &or.body);
            }
        }
    }
    out
}

/// \[NEW\] `catch_up_person` for who is asked at `at`, or is seen there by one who is. A person driven by
/// a controller may still lie in the off-screen night he was given while nobody drove him: it is broken
/// off here, also when his body already stands at `at`, and slept on when he only waits (DECISIONS.md 35).
/// Only that night is (`ext.night_until` is its end): a sleep he fell into from exhaustion, by himself or
/// in a scene, runs on (s06 3.21), and so does a sleep he chose himself (`Effect::Need` of sleep sets
/// `ext.woke` to its end). A sleeper decides nothing: he is busy until that sleep is over, and is asked
/// then. The sleep of who is busy or in a scene is left alone: he is not asked now. Nor is the night of an
/// unconscious man broken off: it is when he is asked.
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
        && p.plan.busy_until <= now
        && p.body.as_ref().is_some_and(|b| b.vit.conscious());
    if !asked {
        return out;
    }
    let given = p.ext.night_until.filter(|_| p.ext.woke <= now);
    let Some(b) = p.body.as_mut().filter(|b| b.asleep()) else {
        return out;
    };
    let left = b.needs.sleep.until - b.now_min();
    if given == Some(b.needs.sleep.until) || left < SLEEP_ROUNDING_MIN {
        rise(b, &ctx, &or.body);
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
/// have done: same room, same logged effort, the meals its household had for the hours off screen, and water and
/// sleep for who has not acted within the
/// day before `at` (w1 3.15 e). The night belongs to the start of the local day, so only a step from
/// midnight or before puts an undriven person to bed: a later one lives waking hours, but for the rest
/// of a night that was broken off (`live_until`). A body is stepped once a day, so
/// whoever reads or changes it at a moment of the day (a scene that opens, an act that puts it to sleep
/// or gives it drink) first brings it there. A body already at `at` or past it is left alone, and so is a
/// traveller: he lives his road by `road::settle`.
pub fn catch_up_person(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let (mut out, died) = live_to(st, or, pid, at);
    if let Some((cause, t)) = died {
        // A small child does not live its hours by its own acts: they are passed for it up to the end of a slice.
        if st
            .people
            .get(pid)
            .is_some_and(|p| crate::life::tended(or, &p.core, t))
        {
            end_clock(st, pid, t);
        }
        out.extend(
            apply_deaths_at(st, or, &[(pid, cause, t)])
                .into_iter()
                .map(|(_, e)| e),
        );
    }
    out
}

/// \[NEW\] The body step of `catch_up_person` alone, with the cause and the instant when the body died of it. The
/// death is in the body only: whoever calls this records it. An open scene does so for a member whose body it
/// brings up to a moment, with the other deaths of that moment.
pub fn live_to(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> (Vec<SimEvent>, Option<(String, Instant)>) {
    st.at_moment(at, |st| live_up_to(st, or, pid, at))
}

/// `live_to` at its moment.
fn live_up_to(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> (Vec<SimEvent>, Option<(String, Instant)>) {
    let mut out = Vec::new();
    // Where people act for themselves the wounded are cared for by their acts.
    let unseen = st
        .people
        .get(pid)
        .and_then(|p| st.sites.get(p.core.site))
        .is_some_and(|s| s.lod < Lod::Active);
    if unseen {
        let died = crate::care::live_cared(st, or, pid, at, &mut out);
        if died.is_some() {
            return (out, died);
        }
    }
    let (ev, died) = live_on(st, or, pid, at);
    out.extend(ev);
    (out, died)
}

/// \[NEW\] `live_to` without the care of others.
pub(crate) fn live_on(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> (Vec<SimEvent>, Option<(String, Instant)>) {
    let mut out = Vec::new();
    let Some(site) = st
        .people
        .get(pid)
        .filter(|p| p.core.alive && !p.on_road() && p.body.is_some() && at > p.cursor)
        .map(|p| p.core.site)
    else {
        return (out, None);
    };
    // The meals of the hours up to `at`; whom a scene holds eats by its acts.
    let mode = if st.sites.get(site).is_some_and(|s| s.lod >= Lod::Active) {
        DayMode::Watched
    } else {
        DayMode::OffScreen
    };
    let day = st.clock_of(pid).local(at.saturating_add(Span::ms(-1))).day;
    out.extend(sit_down(st, or, pid, (site, None), day, at, mode, None));
    let Some((d, air)) = dwelling(st, or, site, at, &mut out) else {
        return (out, None);
    };
    let own = air.and_then(|a| a.day_of(st, or, pid, at, d.active));
    let d = match own {
        Some(slices) => Dwelling { slices, ..d },
        None => d,
    };
    let has = crate::clothes::wardrobe(st, pid);
    let Some(p) = st.people.get_mut(pid) else {
        return (out, None);
    };
    let bed = p.cursor <= d.midnight;
    let hands = p.body.as_ref().map(|b| b.hands_work());
    let ill_off = |p: &Person| (p.body.as_ref()).map(|b| (!b.vit.conscious(), b.bleeds()));
    let before = ill_off(p);
    let lived = live_parts(p, BodyRules::of(or), &d, &has, pid, at, bed);
    out.extend(lived.events);
    let after = ill_off(p);
    if let (Some((down, bled)), Some((falls, bleeds))) = (before, after) {
        if (falls && !down) || (bleeds && !bled) {
            st.fallen.push((pid, at));
        }
    }
    if let (Some(before), None) = (hands, &lived.death) {
        out.extend(crate::gear::let_go_of_lost(st, or, pid, before, at));
    }
    (out, lived.death)
}

/// \[NEW\] So few bodies are not worth a second thread.
const ALONE: usize = 3;

/// \[NEW\] The same work for many people on all cores: each body depends on its own person alone, so the bits are those of
/// one after the other.
fn side_by_side<T: Send>(
    todo: Vec<(PersonId, &mut Person)>,
    work: &(impl Fn(PersonId, &mut Person) -> T + Sync),
) -> BTreeMap<PersonId, T> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let hands = cores.min(todo.len() / ALONE);
    if hands < 2 {
        return todo.into_iter().map(|(id, p)| (id, work(id, p))).collect();
    }
    let next = std::sync::Mutex::new(todo.into_iter());
    let turn = || {
        let mut done = Vec::new();
        loop {
            let job = next.lock().unwrap_or_else(|e| e.into_inner()).next();
            let Some((id, p)) = job else { return done };
            done.push((id, work(id, p)));
        }
    };
    std::thread::scope(|s| {
        let others: Vec<_> = (1..hands).map(|_| s.spawn(turn)).collect();
        let mut all: BTreeMap<PersonId, T> = turn().into_iter().collect();
        for o in others {
            match o.join() {
                Ok(done) => all.extend(done),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        all
    })
}

/// \[NEW\] The wood the homes of a site burn on a day nobody lives in his body, by the mean air of the day.
fn warm_unlived(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) {
    let Some(s) = st.sites.get(site) else { return };
    let (lat, lon, len) = (s.lat, s.lon, s.local_day.len);
    if let Some(row) = crate::sky::mean_slice(or, lat, lon, len, at) {
        crate::fires::keep_hearths(st, or, site, &[row]);
    }
}

/// The bodies of a site up to `at`. First people fall ill, by contact and by the season (`illness::take_ill`), on a
/// folded day as on any other. In a `Course`, the day of a Statistical site, nobody falls ill anew and only the hurt, the ill
/// and the hungry live the day in their bodies: without the days between them the wounds of years would all be fresh at the
/// end, as an illness from before it would still be at the same day of its course. The healthy skip that day
/// (`rest_bodies`), and the creatures wait.
pub(super) fn bodies(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    mode: DayMode,
    out: &mut Vec<SimEvent>,
) {
    let course = mode == DayMode::Course;
    give_back_all(st, site, at);
    if !course {
        crate::illness::take_ill(st, or, site, at, out);
    }
    // Before the bodies live on: her day after the birth is one of its wound. Where the clock went through the day they
    // are lived already.
    if !is_statistical(st, site) {
        let ids = st.residents(site);
        let rows = crate::vital::births_until(st, or, site, at, &ids);
        out.extend(rows.into_iter().map(|(_, e)| e));
    }
    let lives = |p: &Person| lives_day(p, or) || p.ext.off.missed > 0;
    if course {
        rest_bodies(st, site, at, |p| !lives(p));
        if !st
            .people
            .living()
            .any(|(_, p)| p.core.alive && p.is_at(site) && lives(p))
        {
            warm_unlived(st, or, site, at);
            return;
        }
    }
    if mode != DayMode::Watched {
        for pid in st.residents(site) {
            if let Some((cause, t)) = crate::care::live_cared(st, or, pid, at, out) {
                end_clock(st, pid, t);
                let rows = apply_deaths_at(st, or, &[(pid, cause, t)]);
                out.extend(rows.into_iter().map(|(_, e)| e));
            }
        }
    }
    let Some((d, air)) = dwelling(st, or, site, at, out) else {
        return;
    };
    // The wood of the homes burns before their people live in that warmth.
    if let Some(a) = &air {
        crate::fires::keep_hearths(st, or, site, &a.rows);
    }
    // Whether anybody acted is a matter of the day, not of the tier the site has now: a missed day is
    // settled when the site is in focus again.
    let d = Dwelling {
        active: mode == DayMode::Watched,
        ..d
    };
    let mut deaths: Vec<(PersonId, String, Instant)> = Vec::new();
    let mut gaps: Vec<(&'static str, String)> = Vec::new();
    let mut hands: Vec<(PersonId, [bool; 2])> = Vec::new();
    let here = st.residents(site);
    // Whose bodies live this day.
    let residents: BTreeSet<PersonId> = (here.iter().copied())
        .filter(|pid| {
            let p = st.people.get(*pid);
            p.is_some_and(|p| p.scene_held.is_none() && !(course && !lives(p)))
        })
        .collect();
    let lie: BTreeMap<PersonId, Dwelling> = residents
        .iter()
        .filter_map(|pid| {
            let slices = air.as_ref()?.day_of(st, or, *pid, at, d.active)?;
            let own = Dwelling {
                slices,
                env: d.env.clone(),
                ctx: d.ctx.clone(),
                ..d
            };
            Some((*pid, own))
        })
        .collect();
    // A day without a single action counts as lived off screen: watered and slept (w1
    // 3.15 e, 887-895). Whoever acted on screen that day (NPC or driven) lives by its
    // actions: it eats and drinks what it bought, cooked and drank, through the household
    // purse when it has one (`household`), and goes hungry when nobody can pay
    // (integration v2, life:WB-02: every NPC used to be fed for free even on screen).
    // The food of the hours off screen is what was put on the table before
    // (`sit_down`), and nobody is fed for free there either.
    let rules = BodyRules::of(or);
    let has = crate::clothes::wardrobes(st, &residents);
    let naked = Wardrobe::default();
    let live = |pid: PersonId, p: &mut Person| {
        let before = p.body.as_ref().map(|b| b.hands_work());
        let lived = live_parts(
            p,
            rules,
            lie.get(&pid).unwrap_or(&d),
            has.get(&pid).unwrap_or(&naked),
            pid,
            at,
            true,
        );
        let unfit = p
            .body
            .as_ref()
            .and_then(|b| wound_row_gap(ActorId::Person(pid), b));
        (before, lived, unfit)
    };
    let todo: Vec<(PersonId, &mut Person)> = st
        .people
        .iter_mut()
        .filter(|(pid, _)| residents.contains(pid))
        .collect();
    let mut days = side_by_side(todo, &live);
    for pid in here {
        let Some((before, lived, unfit)) = days.remove(&pid) else {
            continue;
        };
        out.extend(lived.events);
        gaps.extend(unfit.map(|about| (WOUND_ROW_GAP, about)));
        // The body is as old as the person (life:WB-07): children grow day by day.
        let unaged = st
            .people
            .get_mut(pid)
            .and_then(|p| age_body(p, or, at).err());
        gaps.extend(unaged.map(|about| (BODY_AGE_GAP, about)));
        match lived.death {
            Some((cause, t)) => deaths.push((pid, cause, t)),
            None => hands.extend(before.map(|b| (pid, b))),
        }
    }
    for (code, about) in gaps {
        out.extend(st.gap(code, about));
    }
    for (pid, before) in hands {
        out.extend(crate::gear::let_go_of_lost(st, or, pid, before, at));
    }
    if !course {
        // Before the deaths: what follows a death in the rows has its instant.
        creatures(st, or, site, at, &d.ctx, out);
    }
    // Whose life span ended earlier in the day dies of age: `settle_deaths` writes that row.
    deaths.retain(|(pid, _, t)| st.people.get(*pid).is_some_and(|p| p.core.dies > *t));
    if mode != DayMode::Watched {
        // Nobody acts after his death: his off-screen clock stops with him.
        for (pid, _, t) in &deaths {
            end_clock(st, *pid, *t);
        }
    }
    out.extend(apply_deaths_at(st, or, &deaths).into_iter().map(|(_, e)| e));
    healers_treat_day(st, or, site, at, out);
    if course {
        return;
    }
    // Of this site alone: in a fold the others are not at `at` yet, and their dead would keep the clock of the day before.
    out.extend(settle_deaths_at(st, or, site, at));
}

/// Most patients one healer treats in one local day [unverified] (bounded work of a shift).
pub const HEALER_MAX_PATIENTS_DAY: usize = 6;

/// Daily rule of surgery: a resident whose occupation carries SURGERY (doctor, nurse, healer, pharmacist, midwife, ...)
/// cleans the infected wounds of his site, live and folded days alike (`DailySystem::Bodies` is in the
/// fold), through `debride_by` with his own SURGERY sheet. Seconds are 0 here because `live_until` has just stepped every
/// patient body to `at`: stepping them again would advance their clock past the day boundary. What bleeds is dressed by
/// `care`. Whom a scene holds is left to the scene.
pub fn healers_treat_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    use we_contracts::scales::AidKind;
    use we_core::scale::Degree;
    let healers: Vec<PersonId> = st
        .residents(site)
        .into_iter()
        .filter(|pid| {
            let p = st.people.get(*pid);
            p.is_some_and(|p| {
                p.scene_held.is_none()
                    && p.body.as_ref().is_some_and(|b| b.vit.conscious())
                    && crate::care::is_healer(p)
            })
        })
        .collect();
    if healers.is_empty() {
        return;
    }
    let patients: Vec<PersonId> = st.residents(site);
    for hpid in healers {
        let Ok(Some(hsheet)) = crate::action::sheet_of(st, or, hpid, at) else {
            continue;
        };
        let env = we_contracts::body::BodyEnv::default();
        let mut treated = 0usize;
        for ppid in &patients {
            if treated >= HEALER_MAX_PATIENTS_DAY {
                break;
            }
            let free = st
                .people
                .get(*ppid)
                .filter(|p| p.core.alive && p.scene_held.is_none());
            let infected = free
                .and_then(|p| p.body.as_ref())
                .is_some_and(|b| b.wounds.iter().any(|w| w.infected));
            if !infected {
                continue;
            }
            let Some(p) = st.people.get_mut(*ppid) else {
                continue;
            };
            let Some(mut pb) = p.body.take() else {
                continue;
            };
            let ctx = st.step_ctx(*ppid, at);
            let mut bevs = Vec::new();
            let r = pb.debride_by(
                None,
                &hsheet,
                None,
                Some(0.0),
                &env,
                &ctx,
                &or.body,
                &mut bevs,
            );
            if let (true, Some(wound)) = (r.possible && r.ok, r.wound) {
                out.push(SimEvent::Care {
                    by: hpid,
                    whom: *ppid,
                    kind: AidKind::Debride,
                    wound,
                    degree: r.degree.unwrap_or(Degree::Success),
                    at,
                });
            }
            if let Some(p) = st.people.get_mut(*ppid) {
                p.body = Some(pb);
            }
            treated += 1;
        }
    }
}

/// [NEW] Creature bodies of a site are stepped at the daily tick like persons: from their cursor
/// to the boundary, resting, in the outside environment (no rations: wild animals are not fed). They
/// live in the open: the one outside sample of the boundary, not the dwelling's. The body step reads no
/// light, slope or ground surface, so they are not sampled and stay unknown. Who dies is matter from the instant of his
/// death on (`remains::lay_animal`), where he is.
pub(super) fn creatures(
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
    let place = st
        .sites
        .get(site)
        .and_then(|s| or.place(st, s.lat, s.lon, at));
    let env = crate::sky::outside_weather(st, or, site, at)
        .map(|w| crate::sky::body_env(&w, place, None, None, None))
        .unwrap_or_else(|| crate::sky::place_env(place));
    let mut passed = Vec::new();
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
        let body0 = b.now();
        b.step(dt, &env, &BodyAction::default(), ctx, &or.body, &mut sink);
        passed.push((id, cursor, b.needs.reserves.take_book()));
        out.extend(body_rows(
            ActorId::Creature(id),
            &sink,
            body0,
            cursor,
            at,
            &or.body,
        ));
        let unfit = wound_row_gap(ActorId::Creature(id), b);
        if !b.vit.alive {
            let cause = b
                .vit
                .death_cause
                .map(|c| format!("{c:?}").to_lowercase())
                .unwrap_or_else(|| "body".to_string());
            // Without a row of the death he was dead before this step.
            let died = sink
                .iter()
                .find(|e| e.kind == we_body::types::BodyEventKind::Death)
                .map_or(at, |e| world_at(e.at, body0, cursor, at));
            c.alive = false;
            // Who is not from the wild has only the id of his species.
            let species = match (c.name.is_empty(), c.species) {
                (false, _) => c.name.clone(),
                (true, Some(id)) => id.to_string(),
                (true, None) => "unknown".to_string(),
            };
            let body = c.body.take();
            out.push(SimEvent::CreatureDied { id, cause });
            if let Some(b) = body {
                out.push(lay_creature(st, site, id, species, &b, died));
            }
        }
        if let Some(about) = unfit {
            out.extend(st.gap(WOUND_ROW_GAP, about));
        }
    }
    // Their dung lies where they are.
    for (id, since, book) in passed {
        let here = st.whereabouts.place_at(ActorId::Creature(id), at);
        let place = here.unwrap_or_else(|| st.wild_place(site));
        give_back(st, &book, Some(place), since);
    }
}

/// \[NEW\] The dead body of a creature lies at the place it was in, else somewhere around the settlement.
fn lay_creature(
    st: &mut WorldState,
    site: SiteId,
    id: we_core::id::CreatureId,
    species: String,
    b: &Body,
    died: Instant,
) -> SimEvent {
    use crate::remains::{lay_animal, BeastDead, Spot, ZERO_C_K};
    use we_contracts::items::ItemAt;
    let me = ActorId::Creature(id);
    let place = st.whereabouts.place_at(me, died);
    st.whereabouts.remove(me);
    let r = &b.needs.reserves;
    let item = lay_animal(
        st,
        BeastDead {
            species: species.clone(),
            kg: r.kg,
            fat_kg: Some(r.fat_kg),
            kelvin: Some(b.thermal.core_c + ZERO_C_K),
            owner: None,
            died,
        },
        place.map_or(Spot::Site(site), |holder| {
            Spot::At(ItemAt::Place {
                slot: we_contracts::scales::PlaceSlot::Place,
                holder,
                pos: None,
            })
        }),
    );
    SimEvent::Remains {
        who: None,
        species: Some(species),
        item,
        at: died,
    }
}
