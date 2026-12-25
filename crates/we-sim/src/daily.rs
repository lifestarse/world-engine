//! The daily pipeline (w1 3.15, 8.6; ARCHITECTURE.md 7.2): a const-ordered list of systems run
//! per site at every local-day boundary, with a persisted cursor (fixes w1 7.5), over every
//! crossed day (7.6), between fixed boundaries (7.3). `advance` is the scene-less clock advance
//! used by tests and by we-world between scenes.
use crate::action::ActExecutor;
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::{apply_deaths, settle_deaths, settle_deaths_at};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use crate::error::{bad, SimResult};
use we_body::body::{Body, BodyAction, StepCtx};
use we_checks::{DiceScope, DiceSource};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{Party, WoundSpec};
use we_contracts::scales::WoundKind;
use we_core::id::{PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::{DayClock, Instant, LocalDay, Span, MINUTES_PER_YEAR};

/// One system of the daily pipeline.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DailySystem {
    Arrivals,
    Bodies,
    Knowledge,
    TiesDecay,
    Hazards,
    Obligations,
    /// \[NEW\] payroll, rent and off-screen days as a scheduled system (w1 8.9, fixes 7.22).
    Economy,
    Languages,
    GearSync,
    PolityRefresh,
    Enlistment,
    Attendance,
    Law,
    /// \[NEW\] births and birthdays of the day (`vital`).
    Vital,
    /// \[NEW\] the day's weather class, reported when it changes (`vital::weather_day`).
    Weather,
}

/// \[NEW\] How the residents of a site lived a local day the pipeline settles.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DayMode {
    /// The NPC loop ran the day: people acted, met and bought for themselves.
    Watched,
    /// Nobody acted (the site is out of focus, or was when the day passed): the closed forms of the day.
    OffScreen,
    /// Part of a fold: `OffScreen`, and only the systems of `DailySystem::in_fold` run.
    Folded,
}

/// The fixed order (w1 8.6): arrivals, bodies, knowledge upkeep, ties decay, hazards, obligations,
/// economy, languages and literacy, gear sync, polity refresh, enlistment, attendance, law.
pub const DAILY_PIPELINE: [DailySystem; 15] = [
    DailySystem::Arrivals,
    DailySystem::Bodies,
    DailySystem::Knowledge,
    DailySystem::TiesDecay,
    DailySystem::Hazards,
    DailySystem::Obligations,
    DailySystem::Economy,
    DailySystem::Languages,
    DailySystem::GearSync,
    DailySystem::PolityRefresh,
    DailySystem::Enlistment,
    DailySystem::Attendance,
    DailySystem::Law,
    DailySystem::Vital,
    DailySystem::Weather,
];

/// Id of the next wound an effect gives a body, derived from its natural key (s06 2): the body, the
/// instant, and the first index no open wound has, for several wounds at one instant. It never
/// repeats the id of an open wound (`Body::add_wound` replaces a row with the same id) nor that of a
/// healed one, whose row is gone but whose infection, clearing and sepsis dice are keyed by the id
/// and the wound's own day: a wound heals only as the body's clock moves on.
fn next_wound_id(body: &Body) -> we_checks::WoundId {
    use we_checks::WoundIds;
    let at = body.now().total_ms();
    let mut k = 0u64;
    loop {
        let id = we_checks::WoundId::derived(("effect", body.id, at, k));
        if body.wounds.iter().all(|w| w.id != id) {
            return id;
        }
        k += 1;
    }
}

/// Adds a wound from an effect to a body. Kinds without a mechanical wound row (burn, frost)
/// are not converted here: the caller routes them to the scene layer.
pub fn wound_body(body: &mut Body, w: &WoundSpec) -> bool {
    let kind = match w.kind {
        WoundKind::Blunt | WoundKind::Crush => we_checks::DamageKind::Blunt,
        WoundKind::Cut => we_checks::DamageKind::Cut,
        WoundKind::Pierce => we_checks::DamageKind::Pierce,
        WoundKind::Burn | WoundKind::Frost => {
            // [NEW] A burn or frost effect carries its grade as severity (1-3 = degree, 4-5 =
            // deep or shock-grade); it is added as a body wound of that kind directly, the same
            // row Body::burn / Body::frostbite would add for an exposure of that grade.
            if w.severity == 0 {
                return true;
            }
            let id = next_wound_id(body);
            let part = w.part.unwrap_or(we_core::scale::BodyPart::Chest);
            let mut bw = we_body::types::Wound::new(id, part, w.kind, w.severity.min(5), 0.0, body.now());
            bw.dirty_water = w.dirty_water;
            let mut sink = Vec::new();
            body.add_wound(bw, &mut sink);
            return true;
        }
    };
    if w.severity == 0 {
        return true;
    }
    let id = next_wound_id(body);
    let cw = we_checks::Wound { id, part: w.part.unwrap_or(we_core::scale::BodyPart::Chest), kind, severity: w.severity.min(5), bleed_ml_min: w.bleed_ml_min.max(0.0), age_s: 0.0 };
    let mut sink = Vec::new();
    body.add_check_wound(&cw, &mut sink);
    true
}

/// Contacts per person and illness for the daily exposure (w1 3.15 d): for every living resident
/// with a place, the illnesses of the *other* living residents in that place, counted by carrier.
pub fn illness_contacts(st: &WorldState, site: SiteId) -> std::collections::BTreeMap<PersonId, Vec<(we_body::types::IllnessId, u32)>> {
    use std::collections::BTreeMap;
    let mut at: BTreeMap<we_core::id::PlaceId, Vec<(PersonId, Vec<we_body::types::IllnessId>)>> = BTreeMap::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let Some(place) = st.whereabouts.place_of(we_core::id::ActorId::Person(pid)) else { continue };
        let ills: Vec<we_body::types::IllnessId> = p.body.as_ref().map(|b| b.illnesses.iter().map(|i| i.id).collect()).unwrap_or_default();
        at.entry(place).or_default().push((pid, ills));
    }
    let mut out: BTreeMap<PersonId, Vec<(we_body::types::IllnessId, u32)>> = BTreeMap::new();
    for rows in at.values() {
        for (me, _) in rows {
            let mut n: BTreeMap<we_body::types::IllnessId, u32> = BTreeMap::new();
            for (other, ills) in rows {
                if other == me {
                    continue;
                }
                let mut ills = ills.clone();
                ills.sort();
                ills.dedup();
                for i in ills {
                    *n.entry(i).or_default() += 1;
                }
            }
            if !n.is_empty() {
                out.insert(*me, n.into_iter().collect());
            }
        }
    }
    out
}

/// Mean absolute MET over a body step of `span_min` minutes (w1 3.10, 3.15): `met_min` is the sum of
/// met10 x minutes of the acted verbs (met10 = MET x 10, absolute: sleep = 10), `cover_min` the
/// minutes those verbs took; the rest of the span is rest at 1 MET. None when nothing reported
/// effort (the body's own resting default applies). Clamped to 0.8..=6 MET.
pub fn mean_met(met_min: i64, cover_min: i64, span_min: f64) -> Option<f64> {
    if met_min <= 0 || !(span_min.is_finite() && span_min > 0.0) {
        return None;
    }
    let cover = (cover_min.max(0) as f64).min(span_min);
    let mean = (met_min as f64 / 10.0 + (span_min - cover)) / span_min;
    Some(mean.clamp(0.8, 6.0))
}

/// Physical activity level of an off-screen day, as a multiple of BMR \[NEW\] \[unverified\]
/// (FAO/WHO/UNU 2004: 1.40-1.69 is a sedentary or light lifestyle).
pub const OFFSCREEN_PAL: f64 = 1.4;

/// The food and water of an off-screen span of `minutes` world minutes (w1 3.15 e). Food brings
/// the body's short-term store up to what the body spends over the span (we-body `spend_kcal`:
/// BMR per *standard* day plus the effort of the mean MET `met`), never more than the reference
/// ration per kg (or `OFFSCREEN_PAL` x BMR for small bodies) per standard day; what is already in
/// the store or in the gut (the day's tracked meals) counts against it, and a debt in the store is
/// paid back. The estimate does not know when the body will sleep (MET 1), so it is an upper bound;
/// counting the store closes the loop, and an overestimate is eaten the next day instead of being
/// laid down as fat. Water is the reference per kg (never less than the body's own norm) per
/// standard day, less what is in the gut, plus the deficit.
/// (Integration v2, life:WB-01: the ration used to be a fixed norm per *local* day on top of the
/// store, so on a 1130-minute day everybody was fed about 850 kcal a day too much and gained fat
/// without limit.)
pub(crate) fn ration(b: &mut Body, cfg: &crate::oracles::SimConfig, params: &we_body::params::BodyParams, minutes: f64, met: Option<f64>) {
    let r = &b.needs.reserves;
    let minutes = if minutes.is_finite() { minutes.max(0.0) } else { 0.0 };
    let std_days = minutes / we_body::needs::EARTH_DAY_MIN;
    // The per-kg adult figure starves infants and children (their need per kg is 2-3 times
    // higher), so the cap is never below a light activity level of the body's own BMR.
    let cap_kcal = (cfg.offscreen_kcal_per_kg * r.kg).max(r.bmr() * OFFSCREEN_PAL) * std_days;
    let spent = r.spend_kcal(minutes, met.unwrap_or(1.0), 0.0);
    let kcal = spent.min(cap_kcal) - r.store_kcal - r.gut_kcal;
    let ml = (cfg.offscreen_ml_per_kg * r.kg).max(r.water_norm_ml_day) * std_days + r.water_def_ml - r.gut_ml;
    if kcal > 0.0 {
        b.eat(kcal, 0.0);
    }
    if ml > 0.0 {
        b.drink(ml, false, false, params);
    }
}

/// \[NEW\] Steps a body from `from` to `to` in its dwelling (w1 7.3: weather in slices of at most
/// an hour): through the room slices of the day (`sky::shelter_slices`), dressed for the air of each
/// slice; a span before the first slice (a cursor left behind) is lived in the day's mean room
/// `day_env`, and so is the whole span when the day has no slices.
/// What is in the gut at `from` is the span's intake (the day's meals and drinks, which the body
/// takes to arrive evenly over a step): it is released to the gut slice by slice in proportion to
/// the time, so slicing the day does not move the whole day's food into the first hour (where it
/// would overflow the short-term store into fat).
#[allow(clippy::too_many_arguments)]
pub(crate) fn step_sheltered(b: &mut Body, slices: &[crate::sky::RoomSlice], day_env: &BodyEnv, from: Instant, to: Instant, met: Option<f64>, ctx: &StepCtx, params: &we_body::params::BodyParams, sink: &mut Vec<we_body::types::BodyEvent>) {
    let span = to.since(from).as_seconds_f64();
    if span <= 0.0 {
        return;
    }
    let r = &mut b.needs.reserves;
    let (gut_kcal0, gut_ml0) = (r.gut_kcal.max(0.0), r.gut_ml.max(0.0));
    r.gut_kcal -= gut_kcal0;
    r.gut_ml -= gut_ml0;
    // Intake not yet released to the gut.
    let mut held = (gut_kcal0, gut_ml0);
    let mut live = |b: &mut Body, a: Instant, z: Instant, env: &BodyEnv, held: &mut (f64, f64)| {
        let dt = z.since(a).as_seconds_f64();
        if dt <= 0.0 {
            return;
        }
        let left = (to.since(z).as_seconds_f64() / span).clamp(0.0, 1.0);
        let (k, ml) = (gut_kcal0 * left, gut_ml0 * left);
        b.needs.reserves.gut_kcal += held.0 - k;
        b.needs.reserves.gut_ml += held.1 - ml;
        *held = (k, ml);
        if let Some(air) = env.air_c {
            b.clothing.clo = crate::sky::dress_clo(air, met.unwrap_or(1.0), env.wind_m_s.unwrap_or(0.0));
            b.clothing.worn = b.clothing.clo > 0.0;
        }
        let act = BodyAction { met, ..BodyAction::default() };
        b.step(dt, env, &act, ctx, params, sink);
    };
    let first = slices.first().map_or(to, |s| s.from.max(from).min(to));
    live(b, from, first, day_env, &mut held);
    let mut reached = first;
    for s in slices {
        if !b.vit.alive {
            break;
        }
        let (a, z) = (s.from.max(from), s.to.min(to));
        live(b, a, z, &s.env, &mut held);
        reached = reached.max(z);
    }
    // A span past the last slice is lived in the day's mean room.
    if b.vit.alive && reached < to {
        live(b, reached, to, day_env, &mut held);
    }
    // Whatever was not released (a death on the way) stays in the gut.
    b.needs.reserves.gut_kcal += held.0;
    b.needs.reserves.gut_ml += held.1;
}

/// Ages of the reference bodies of `livable`, years \[NEW\]: an adult and a small child.
pub const LIVABLE_AGES_Y: [f64; 2] = [30.0, 2.0];

/// \[NEW\] Whether people can live at a point: reference bodies (an adult and a small child),
/// housed, dressed, fed and watered exactly as the daily body tick does it, live through `days`
/// local days of the point's weather from `from`. None when the weather is unknown or a body
/// cannot be made. Genesis uses it so that the first home is not a place where the body model
/// kills everybody in the first hot or cold season.
pub fn livable(or: &WorldOracles, lat: f64, lon: f64, day_min: u32, from: Instant, days: u32) -> Option<bool> {
    let wx = or.weather.as_ref()?;
    let day_min = day_min.max(1);
    let ctx = StepCtx { day_min: f64::from(day_min), local_min: 0.0 };
    let seed = we_core::id::WorldSeed(0);
    let mut people = Vec::new();
    for (i, age) in LIVABLE_AGES_Y.into_iter().enumerate() {
        let pid = PersonId(i as u64);
        let sex = if i % 2 == 0 { we_contracts::scales::Sex::Male } else { we_contracts::scales::Sex::Female };
        let prof = we_body::profile::make_profile(seed, pid, age, Some(sex), None, false, &we_body::profile::PopulationParams::default(), &[], &or.body).ok()?;
        people.push(Body::new(we_core::id::ActorId::Person(pid), seed, prof, from, &ctx, &or.body).ok()?);
    }
    let dt = f64::from(day_min) * 60.0;
    for d in 1..=i64::from(days) {
        let at = from.saturating_add(we_core::time::Span::minutes(d * i64::from(day_min)));
        let env = crate::sky::shelter_at(wx.as_ref(), lat, lon, day_min, at)?;
        let slices = crate::sky::shelter_slices(wx.as_ref(), lat, lon, day_min, at)?;
        let start = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)));
        for b in &mut people {
            let mut sink = Vec::new();
            ration(b, &or.cfg, &or.body, dt / 60.0, None);
            b.fall_asleep(None, None, &ctx, &mut sink);
            step_sheltered(b, &slices, &env, start, at, None, &ctx, &or.body, &mut sink);
            if !b.vit.alive {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Whether a person has a wound that has not healed yet, or an illness that is not over.
fn is_unwell(p: &crate::state::Person) -> bool {
    p.body.as_ref().is_some_and(|b| !b.wounds.is_empty() || !b.illnesses.is_empty())
}

/// The body clocks of the residents of a site who are `skipped` jump to `at`: they were fed, watered and
/// slept, and their bodies are as they were.
fn rest_bodies(st: &mut WorldState, site: SiteId, at: Instant, skipped: impl Fn(&crate::state::Person) -> bool) {
    for (_, p) in st.people.iter_mut() {
        if p.core.alive && p.core.site == site && p.scene_held.is_none() && skipped(p) {
            p.cursor = p.cursor.max(at);
        }
    }
}

/// \[NEW\] The local midnights at which the hurt and the ill of a site settled in longer steps have a day to
/// live in their bodies (`unwell_day`): for each of them the first one after its body cursor and `after`, up
/// to what `until` gives for the site (None = not this site). Who dies of age by that midnight has no day to
/// live. The body cursors say what is lived, so nothing is lived twice and a split of the skip changes nothing.
fn unwell_days<'a>(st: &'a WorldState, after: Instant, until: impl Fn(SiteId) -> Option<Instant> + 'a) -> impl Iterator<Item = (Instant, SiteId, LocalDay)> + 'a {
    st.people.values().filter(|p| p.core.alive && p.scene_held.is_none() && is_unwell(p)).filter_map(move |p| {
        let site = p.core.site;
        let end = until(site)?;
        let s = st.sites.get(site)?;
        let (day, t) = s.clock(st.epoch).days_between(after.max(s.daily_done).max(p.cursor), end).next()?;
        (p.core.dies > t).then_some((t, site, day))
    })
}

/// \[NEW\] The hurt and the ill of a site live the day that ends at the local midnight `at` in their bodies,
/// like on a folded day (`bodies`); nothing happens when nobody has a day to live there. The natural deaths
/// up to `at` go first, so nobody dies of a wound after the end of the life span. The cursor of the site stays.
fn unwell_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Vec<(Instant, SimEvent)> {
    if !st.people.values().any(|p| p.core.alive && p.core.site == site && p.scene_held.is_none() && is_unwell(p) && p.cursor < at && p.core.dies > at) {
        return Vec::new();
    }
    let mut out = settle_off_screen(st, site, at);
    let mut ev = Vec::new();
    bodies(st, or, site, at, DayMode::Folded, &mut ev);
    out.extend(ev.into_iter().map(|e| (at, e)));
    out
}

/// \[NEW\] The hurt and the ill of a site live the days from its cursor to `at` one by one (`unwell_day`), until
/// nobody is unwell any more or the stretch ends. For a stretch settled in one step (`sampled_days`): it must
/// not carry a wound or an illness over its years as fresh as on its first day. The days of a Statistical
/// site are steps of their own instead (`statistical_step`).
fn settle_unwell(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let mut done = Instant::MIN;
    while let Some(t) = unwell_days(st, done, |s| (s == site).then_some(at)).map(|(t, ..)| t).min() {
        out.extend(unwell_day(st, or, site, t));
        done = t;
    }
    out
}

/// The bodies of a site up to `at`. On a folded day only the hurt and the ill live the day in their bodies:
/// a hazard of the fold wounds people, and without the days between them the wounds of years would all be
/// fresh at its end, as an illness from before it would still be at the same day of its course. The healthy
/// skip the day (`rest_bodies`), nobody infects anybody, and the creatures wait.
fn bodies(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant, mode: DayMode, out: &mut Vec<SimEvent>) {
    let folded = mode == DayMode::Folded;
    if folded {
        rest_bodies(st, site, at, |p| !is_unwell(p));
        if !st.people.iter().any(|(_, p)| p.core.alive && p.core.site == site && is_unwell(p)) {
            return;
        }
    }
    let Some(s) = st.sites.get(site) else { return };
    let day_min = s.day_min;
    let (lat, lon) = (s.lat, s.lon);
    let active = mode == DayMode::Watched;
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
    let slices = or.weather.as_ref().and_then(|wx| crate::sky::shelter_slices(wx.as_ref(), lat, lon, day_min, at)).unwrap_or_default();
    let ctx = StepCtx { day_min: f64::from(day_min), local_min: 0.0 };
    let day_start = at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)));
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    // Daily illness exposure (w1 3.15 d): the illnesses carried by the other living persons who
    // stand in the same place, one disease save per illness with the number of carriers as contacts.
    let exposure = if folded { Default::default() } else { illness_contacts(st, site) };
    for pid in st.residents(site) {
        let Some(p) = st.people.get_mut(pid) else { continue };
        if p.scene_held.is_some() || (folded && !is_unwell(p)) {
            continue;
        }
        if let (Some(b), Some(rows)) = (p.body.as_mut(), exposure.get(&pid)) {
            for (ill, n) in rows {
                if b.expose(*ill, *n, 1.0, &or.body) {
                    out.push(SimEvent::FellIll { who: pid, illness: format!("{ill:?}") });
                }
            }
        }
        let onscreen = active && p.ext.onscreen.is_some_and(|t| t >= day_start);
        let met_min = core::mem::take(&mut p.ext.met_min);
        let met_cover = core::mem::take(&mut p.ext.met_cover_min);
        // The day's tracked meals and drinks are in the gut; the counters restart with the day.
        let _ = (core::mem::take(&mut p.ext.ate_kcal), core::mem::take(&mut p.ext.drank_ml));
        let cursor = p.cursor;
        let Some(b) = p.body.as_mut() else { continue };
        let dt = at.since(cursor).as_seconds_f64();
        if dt <= 0.0 {
            continue;
        }
        let mean_met = mean_met(met_min, met_cover, dt / 60.0);
        let mut sink = Vec::new();
        if or.cfg.offscreen_fed && !onscreen {
            // A day without a single action counts as lived off screen: fed, watered, slept (w1
            // 3.15 e, 887-895). Whoever acted on screen that day (NPC or driven) lives by its
            // actions: it eats and drinks what it bought, cooked and drank, through the household
            // purse when it has one (`household`), and goes hungry when nobody can pay
            // (integration v2, life:WB-02: every NPC used to be fed for free even on screen).
            // Meals and drinks of the day are in the gut and count against the ration.
            ration(b, &or.cfg, &or.body, dt / 60.0, mean_met);
            b.fall_asleep(None, None, &ctx, &mut sink);
        }
        step_sheltered(b, &slices, &env, cursor, at, mean_met, &ctx, &or.body, &mut sink);
        let dead = !b.vit.alive;
        let cause = b.vit.death_cause.map(|c| format!("{c:?}").to_lowercase()).unwrap_or_else(|| "body".to_string());
        p.cursor = at;
        if dead {
            deaths.push((pid, cause));
        }
    }
    out.extend(apply_deaths(st, &deaths, at));
    if folded {
        return;
    }
    out.extend(settle_deaths(st, at));
    // Wild creatures live in the open: the outside sample, not the dwelling's.
    let wild = crate::sky::outside_env(st, or, site, at).map(|(_, e)| e).unwrap_or_default();
    creatures(st, or, site, at, &wild, &ctx, out);
}

/// [NEW] Creature bodies of a site are stepped at the daily tick like persons: from their cursor
/// to the boundary, resting, in the outside environment (no rations: wild animals are not fed).
fn creatures(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant, env: &BodyEnv, ctx: &StepCtx, out: &mut Vec<SimEvent>) {
    let ids: Vec<we_core::id::CreatureId> = st.creatures.iter().filter(|(_, c)| c.site == site && c.alive).map(|(id, _)| id).collect();
    for id in ids {
        let Some(c) = st.creatures.get_mut(id) else { continue };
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
        b.step(dt, env, &BodyAction::default(), ctx, &or.body, &mut sink);
        if !b.vit.alive {
            let cause = b.vit.death_cause.map(|c| format!("{c:?}").to_lowercase()).unwrap_or_else(|| "body".to_string());
            c.alive = false;
            out.push(SimEvent::CreatureDied { id, cause });
        }
    }
}

/// On a day nobody acted (any mode but `Watched`) every resident, worker or dependent, lives the
/// closed-form background day.
fn economy(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, mode: DayMode, out: &mut Vec<SimEvent>) {
    let Some(s) = st.sites.get(site) else { return };
    let active = mode == DayMode::Watched;
    let ref_income = s.ref_income;
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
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
            let Ok(sheet) = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), p.econ.job.as_ref().and_then(|j| j.years), &p.mind.learned) else { continue };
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
    fn in_fold(self) -> bool {
        matches!(self, DailySystem::Bodies | DailySystem::TiesDecay | DailySystem::Hazards | DailySystem::Economy | DailySystem::Weather)
    }

    fn run_as(self, st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, mode: DayMode) -> Vec<SimEvent> {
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
                match crate::wide::fire_p_day(st, or, site, start) {
                    Some(p) => out.extend(crate::wide::house_fires(st, or, site, LocalDay(day.0 - 1), at, p)),
                    None => out.extend(st.gap("sim.wide.no_weather_or_sky", format!("{site:?}"))),
                }
                out.extend(crate::hazards::local_day(st, or, site, LocalDay(day.0 - 1), at));
                out.extend(crate::hazards::cataclysm_day(st, or, site, LocalDay(day.0 - 1), at));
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

/// \[NEW\] The local midnights in `(after, until]` at which a Statistical site settles a timeline year: the
/// last one of each year, ascending. They do not depend on how a skip is split. A year without a local
/// midnight (a day longer than a year) is settled with the next one.
fn year_ends(clock: DayClock, after: Instant, until: Instant) -> impl Iterator<Item = (LocalDay, Instant)> {
    (after.year()..until.year().saturating_add(1)).filter_map(move |year| {
        let end = Instant::at_minute(year.saturating_add(1).saturating_mul(MINUTES_PER_YEAR)).saturating_add(Span::ms(-1));
        let day = clock.local(end).day;
        let at = clock.day_start(day);
        (at.year() == year && at > after && at <= until).then_some((day, at))
    })
}

fn is_statistical(st: &WorldState, site: SiteId) -> bool {
    st.sites.get(site).is_some_and(|s| s.lod == Lod::Statistical)
}

/// Earliest boundary of any site in `(after, until]`: a local midnight, of a Statistical site only the
/// last one of a timeline year (`year_ends`) and those its hurt and ill live to (`unwell_days`).
pub fn next_boundary(st: &WorldState, after: Instant, until: Instant) -> Option<Instant> {
    let next = |s: &crate::state::SiteState| {
        let clock = s.clock(st.epoch);
        if s.lod == Lod::Statistical { year_ends(clock, after, until).next() } else { clock.days_between(after, until).next() }
    };
    let unwell = unwell_days(st, after, |s| is_statistical(st, s).then_some(until)).map(|(t, ..)| t);
    st.sites.values().filter_map(|s| next(s).map(|(_, t)| t)).chain(unwell).min()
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
fn settle_days(st: &mut WorldState, or: &WorldOracles, until: Instant, missed: bool) -> Vec<(Instant, SimEvent)> {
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
        for sys in DAILY_PIPELINE {
            out.extend(sys.run_as(st, or, site, day, t, mode).into_iter().map(|e| (t, e)));
        }
        grow_population(st, site, t);
        if let Some(s) = st.sites.get_mut(site) {
            s.daily_done = t;
        }
    }
    out
}

/// Days of living costs sampled per resident for the part of a fold beyond `ROLLUP_EXACT_DAYS` \[NEW\]:
/// one week. What falls due by the month is not sampled (`sampled_economy`).
pub const ROLLUP_SAMPLE_DAYS: u32 = 7;
/// Folded days that run day by day (`folded_day`) \[NEW\]: ten years. Within this span a rollup moves the
/// same money as the full pipeline and has its talks, weather and hazards, so none of them depends on
/// where an advance is split; only in folds longer than this the living costs are sampled and scaled.
pub const ROLLUP_EXACT_DAYS: u32 = 3660;
/// Yearly population growth of a settlement \[NEW\] \[unverified\]: 0.1 % (pre-modern long-run
/// growth was about 0.04-0.1 % a year).
pub const POP_GROWTH_PER_YEAR: f64 = 0.001;

/// Sets the population of a site to its closed-form value at `t` \[NEW\] (see `PopAnchor`):
/// `round(base * exp(POP_GROWTH_PER_YEAR * std_years(t - at)))`. Applied at every daily boundary
/// and at the end of every fold, it depends only on `t`, never on how an advance was split.
pub fn grow_population(st: &mut WorldState, site: SiteId, t: Instant) {
    let Some(s) = st.sites.get_mut(site) else { return };
    let anchor = match s.pop_anchor {
        Some(a) if a.last == s.population => a,
        Some(_) => crate::state::PopAnchor { base: s.population, at: t, last: s.population },
        None => crate::state::PopAnchor { base: s.population, at: s.pop_since.unwrap_or(t).min(t), last: s.population },
    };
    let years = t.since(anchor.at).as_minutes_floor().max(0) as f64 / we_core::time::STD_YEAR_MIN as f64;
    let grown = (anchor.base as f64 * we_core::math::exp(POP_GROWTH_PER_YEAR * years)).round();
    let pop = if grown.is_finite() && grown >= 0.0 && grown < u64::MAX as f64 { grown as u64 } else { anchor.base };
    s.population = pop;
    s.pop_anchor = Some(crate::state::PopAnchor { last: pop, ..anchor });
}

fn resident_cash(st: &WorldState, site: SiteId) -> i64 {
    st.residents(site).into_iter().filter_map(|p| st.people.get(p)).map(|p| p.econ.wallet.cash.0).fold(0i64, i64::saturating_add)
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
pub(crate) fn sampled_economy(st: &mut WorldState, or: &WorldOracles, site: SiteId, first: LocalDay, rest: u32, to: Instant) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site) else { return Vec::new() };
    let (clock, ref_income) = (s.clock(st.epoch), s.ref_income);
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    let n = ROLLUP_SAMPLE_DAYS.min(rest);
    if n == 0 {
        return Vec::new();
    }
    // The day that starts at `to` is lived after the fold.
    let last = LocalDay(clock.local(to).day.0 - 1);
    // The payments of a folded day are no rows of the log (`folded_day`), so these are none either.
    let mut out = settle_periodic(st, or, site, to, |econ, pid, _| we_mind::effects::econ_day(econ, pid, last).0);
    // Every share is sampled on the economies with their incomes, then applied in id order.
    let mut shares: Vec<(PersonId, i64)> = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let Some(pooled) = crate::household::pooled_econ(st, pid) else { continue };
        let mut econ = we_mind::Econ { job: None, dues: Vec::new(), home: None, ..pooled };
        let Ok(sheet) = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), p.econ.job.as_ref().and_then(|j| j.years), &p.mind.learned) else { continue };
        let mut mind = p.mind.clone();
        let mut spent = 0i64;
        for k in 0..n {
            let d = LocalDay(first.0 + i64::from(k));
            let end = clock.day_start(LocalDay(d.0 + 1)).minute().0;
            let ctx = we_mind::agency::background::BackgroundCtx { seed: st.seed, pid, day: d, end_minute: end, cal: &cal, ref_income, shop: Party::World, temper: we_mind::mind::mood::temper(st.seed, pid), sheet, dice: &dice, health_p: 0.0, cfg: &or.mind };
            let sum = we_mind::agency::background::background_day(&mut econ, &mut mind, &ctx);
            spent += sum.effects.iter().filter_map(|e| match e {
                we_contracts::effect::Effect::Money { from, amount, .. } if *from == Party::Person(pid) => Some(amount.0),
                _ => None,
            }).sum::<i64>();
        }
        let scaled = (i128::from(spent) * i128::from(rest) / i128::from(n)).min(i128::from(i64::MAX / 2)) as i64;
        if scaled > 0 {
            shares.push((pid, scaled));
        }
    }
    for (pid, scaled) in shares {
        let Some(purse) = crate::household::pooled_econ(st, pid) else { continue };
        let cost = scaled.min(purse.wallet.cash.0.max(0));
        if cost == 0 {
            continue;
        }
        let mv = we_contracts::effect::Effect::Money { from: Party::Person(pid), to: Party::World, amount: we_core::units::Money(cost) };
        let fx = crate::household::pay_from_purse(st, pid, vec![mv]);
        match apply_effects(st, or, &fx, None, to) {
            Ok(ev) => out.extend(ev),
            Err(e) => out.extend(st.gap("sim.rollup.economy", format!("{site:?}:{pid:?}:{e}"))),
        }
    }
    out.extend(settle_periodic(st, or, site, to, |econ, pid, cash| rents_due(econ, pid, cash, last)));
    out
}

/// \[NEW\] (DECISIONS 26) One batch of payments per resident of `site`, in id order: `due` gets the economy of
/// the person and the cash of its purse, moves the dates of what it settles and returns the transfers.
/// A refused batch puts the dates back, so everything in it stays owed, as on any other day (`economy`).
/// Whom a scene holds is left alone.
fn settle_periodic(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant, due: impl Fn(&mut we_mind::Econ, PersonId, i64) -> Vec<we_contracts::effect::Effect>) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for pid in st.residents(site) {
        let Some(purse) = crate::household::pooled_econ(st, pid) else { continue };
        let Some(p) = st.people.get_mut(pid).filter(|p| p.scene_held.is_none()) else { continue };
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
fn rents_due(econ: &mut we_mind::Econ, pid: PersonId, mut cash: i64, last: LocalDay) -> Vec<we_contracts::effect::Effect> {
    use we_mind::person::money::{rent_owed, MONTH_DAYS};
    let mut fx = Vec::new();
    let Some(h) = econ.home.as_mut() else { return fx };
    while rent_owed(h, last).0 > 0 && cash >= h.rent.0 {
        cash -= h.rent.0;
        h.paid_to = LocalDay(h.paid_to.0 + MONTH_DAYS);
        fx.push(we_contracts::effect::Effect::Money { from: Party::Person(pid), to: h.landlord, amount: h.rent });
    }
    fx
}

/// A row of a stretch that ends at `at`: a death keeps its own instant.
fn own_instant(e: SimEvent, at: Instant) -> (Instant, SimEvent) {
    let t = if let SimEvent::PersonDied { at: died, .. } = &e { *died } else { at };
    (t, e)
}

/// The residents of a site pass the hours up to `at` off screen, and the natural deaths among them are
/// settled. The clocks go first, for who dies on the way up to the death: like in the slices of an advance.
fn settle_off_screen(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<(Instant, SimEvent)> {
    let last: Vec<(PersonId, Instant)> = st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site).map(|(id, p)| (id, p.core.dies.min(at))).collect();
    for (pid, t) in last {
        pass_off_screen(st, pid, t);
    }
    settle_deaths_at(st, site, at).into_iter().map(|e| own_instant(e, at)).collect()
}

/// \[NEW\] (life:WB-12) One folded day of a site: the systems of `DailySystem::in_fold` in the order of the
/// pipeline, after the natural deaths of the day. Returns its rows and the net cash its economy moved to
/// the residents. The daily reports of the economy (background days, skill gains) and of the talks (tie
/// changes) are not rows of the log: the state has their results, `RolledUp` the sum. Weather, hazards
/// and what they did to people are reported as on any other day.
fn folded_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> (Vec<(Instant, SimEvent)>, i64) {
    let mut out = settle_off_screen(st, site, at);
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
fn statistical_step(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out = unwell_day(st, or, site, at);
    let ends_year = st.sites.get(site).is_some_and(|s| year_ends(s.clock(st.epoch), at.saturating_add(Span::ms(-1)), at).next().is_some());
    if ends_year {
        out.extend(statistical_year(st, or, site, day, at));
    }
    out
}

/// \[NEW\] (goldens:G6, ARCHITECTURE.md 7.2) The Statistical tier of a site: the time from its cursor to
/// `at`, the last local midnight of a timeline year (`year_ends`), in one step. Only the polity and the
/// planetary tier run: natural deaths, the cataclysms of the span (`hazards::cataclysm_span`), the
/// country of the year with its wars and their dead (`polity::refresh_year`: the step stands at the end
/// of the year whose days it settles, so nobody falls on days the daily pipeline settles later), and the
/// growth of the population. Nobody works, buys or talks, so no cash moves, and the paydays and rents of
/// these days lapse (`lapse_dues`). Only the hurt and the ill live their days, until they are well; they
/// have lived them when the year is settled (`statistical_step`). The step writes one `Rollup` and one
/// `RolledUp` row. What is left of the last year of a skip is settled as missed days when the site is
/// simulated again (`settle_missed`).
fn statistical_year(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<(Instant, SimEvent)> {
    let Some(s) = st.sites.get(site) else { return Vec::new() };
    let (from, before) = (s.daily_done, s.population);
    let first = LocalDay(s.clock(st.epoch).local(from).day.0 + 1);
    let days = u32::try_from(day.0 - first.0 + 1).unwrap_or(u32::MAX);
    let mut out = settle_off_screen(st, site, at);
    out.extend(crate::hazards::cataclysm_span(st, or, site, from, at));
    out.extend(crate::polity::refresh_year(st, or, site, day, at, days).into_iter().map(|e| (at, e)));
    rest_bodies(st, site, at, |_| true);
    for pid in st.residents(site) {
        if let Some(p) = st.people.get_mut(pid) {
            lapse_dues(&mut p.econ, LocalDay(day.0 - 1));
        }
    }
    out.extend(close_rollup(st, site, (first, day), at, days, before, 0));
    out
}

/// \[NEW\] (DECISIONS 26) The paydays, other incomes and rents due up to the local day `last` lapse: their
/// dates move past it by whole periods and nothing is paid. The payers settle everything that is overdue,
/// so without this the first day after a far skip would pay the income of all its years.
fn lapse_dues(econ: &mut we_mind::Econ, last: LocalDay) {
    use we_mind::person::money::MONTH_DAYS;
    let next = |due: LocalDay| LocalDay(due.0 + ((last.0 - due.0).div_euclid(MONTH_DAYS) + 1).max(0) * MONTH_DAYS);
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
/// (`sampled_economy`), the hurt and the ill live their days until they are well (`settle_unwell`), and the
/// natural deaths and the cataclysms are settled as in the Statistical tier. Returns the rows and the net
/// cash moved to the residents.
fn sampled_days(st: &mut WorldState, or: &WorldOracles, site: SiteId, first: LocalDay, rest: u32, at: Instant) -> (Vec<(Instant, SimEvent)>, i64) {
    let from = st.sites.get(site).map_or(at, |s| s.daily_done);
    let cash0 = resident_cash(st, site);
    let mut out: Vec<(Instant, SimEvent)> = sampled_economy(st, or, site, first, rest, at).into_iter().map(|e| (at, e)).collect();
    let net_cash = resident_cash(st, site).saturating_sub(cash0);
    out.extend(settle_unwell(st, or, site, at));
    out.extend(settle_off_screen(st, site, at));
    out.extend(crate::hazards::cataclysm_span(st, or, site, from, at));
    rest_bodies(st, site, at, |_| true);
    (out, net_cash)
}

/// The end of a rolled-up stretch of a site: its population at `at`, its cursor and its two rows.
fn close_rollup(st: &mut WorldState, site: SiteId, (from, to): (LocalDay, LocalDay), at: Instant, days: u32, before: u64, net_cash: i64) -> Vec<(Instant, SimEvent)> {
    grow_population(st, site, at);
    let Some(s) = st.sites.get_mut(site) else { return Vec::new() };
    s.daily_done = at;
    vec![(at, SimEvent::Rollup { site, from, to }), (at, SimEvent::RolledUp { site, days, population: (before, s.population), net_cash })]
}

/// The fold of one simulated site.
struct Fold {
    site: SiteId,
    first: LocalDay,
    last: LocalDay,
    /// The start of `last`, where the fold ends.
    at: Instant,
    days: u32,
    /// Population before the fold.
    population: u64,
    net_cash: i64,
}

/// \[NEW\] (ARCHITECTURE.md 7.2 long skips) Folds the listed sites, each up to its last local midnight by the
/// given instant. A Statistical site settles the timeline years that ended by then and the days its hurt and
/// ill live (`statistical_step`).
/// Any other site lives the first `ROLLUP_EXACT_DAYS` days one by one (`folded_day`) and the rest in one
/// step (`sampled_days`).
/// Days and years run in time order over all sites, and the world clock goes along with them. The rows
/// come in ascending time order.
fn fold_sites(st: &mut WorldState, or: &WorldOracles, sites: &[(SiteId, Instant)]) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    let mut folds: Vec<Fold> = Vec::new();
    // The steps, each with the index of the fold its day belongs to; None = a step of a Statistical site.
    let mut due: std::collections::BTreeSet<(Instant, SiteId, LocalDay, Option<usize>)> = Default::default();
    let ends: std::collections::BTreeMap<SiteId, Instant> = sites.iter().copied().filter(|(site, _)| is_statistical(st, *site)).collect();
    due.extend(unwell_days(st, Instant::MIN, |s| ends.get(&s).copied()).map(|(t, site, day)| (t, site, day, None)));
    for &(site, to) in sites {
        let Some(s) = st.sites.get(site) else { continue };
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
        due.extend((first..first + i64::from(days.min(ROLLUP_EXACT_DAYS))).map(|d| (clock.day_start(LocalDay(d)), site, LocalDay(d), Some(k))));
        folds.push(Fold { site, first: LocalDay(first), last: LocalDay(last), at: clock.day_start(LocalDay(last)), days, population: s.population, net_cash: 0 });
    }
    while let Some((t, site, day, fold)) = due.pop_first() {
        match fold.and_then(|k| folds.get_mut(k)) {
            None => {
                out.extend(statistical_step(st, or, site, day, t));
                due.extend(unwell_days(st, t, |s| if s == site { ends.get(&s).copied() } else { None }).map(|(t, site, day)| (t, site, day, None)));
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
        out.extend(close_rollup(st, f.site, (f.first, f.last), f.at, f.days, f.population, f.net_cash));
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
    let Some(p) = st.people.get_mut(pid) else { return };
    let old = p.plan.busy_until;
    if !p.core.alive || p.scene_held.is_some() || old >= to {
        return;
    }
    p.plan.busy_until = to;
    let x = &mut p.ext;
    for anchor in [&mut x.last_meal, &mut x.last_drink, &mut x.woke, &mut x.last_wash, &mut x.last_talk] {
        *anchor += to - old;
    }
    st.schedule_wake(pid, Some(old));
}

/// `pass_off_screen` up to `to`, the end of a slice, for everybody whose site the NPC loop does not run
/// (Background, Statistical). It runs before the deaths of the slice are settled. Every death falls on the
/// end of a slice, however the advance is split, so the clock of the dead stops there too (w1 6.1).
fn pass_unwatched(st: &mut WorldState, to: Instant) {
    let ids: Vec<PersonId> = st.people.iter().filter(|(_, p)| st.sites.get(p.core.site).is_some_and(|s| s.lod < Lod::Active)).map(|(id, _)| id).collect();
    for pid in ids {
        pass_off_screen(st, pid, to);
    }
}

/// Advances the world clock to `until` without scenes (ARCHITECTURE.md 7.2 steps 1-2): NPC turns
/// and daily pipelines interleave at fixed local-day boundaries, so the result does not depend
/// on how the interval is split (w1 6.1).
pub fn advance(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, until: Instant) -> SimResult<Vec<SimEvent>> {
    Ok(advance_timed(st, or, exec, until)?.into_iter().map(|(_, e)| e).collect())
}

/// The instant an event of one advance slice `(from, to]` happened at \[NEW\]: a death at its own
/// time, an action at its start (NPC turns run in time order, so the stamps never go back),
/// anything else at `carry` (the instant of the event before it).
fn stamp(ev: &SimEvent, from: Instant, to: Instant, carry: Instant) -> Instant {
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
/// computed so that they do not depend on the split either.
pub fn fold_timed(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<(Instant, SimEvent)> {
    let longest = st.sites.values().map(|s| i64::from(s.day_min)).max().unwrap_or(1440);
    let block = longest.saturating_mul(i64::from(or.cfg.max_catchup_days));
    let horizon = if block > 0 {
        let origin = st.epoch.origin.minute().0;
        let raw = until.minute().0.saturating_sub(block);
        Instant::at_minute(origin.saturating_add(raw.saturating_sub(origin).div_euclid(block).saturating_mul(block)))
    } else {
        until
    };
    if horizon <= st.now {
        return Vec::new();
    }
    let sites: Vec<(SiteId, Instant)> = st.sites.keys().map(|id| (id, horizon)).collect();
    let mut out = fold_sites(st, or, &sites);
    // The last hours of the fold, from the midnights of the sites to the horizon.
    let last: Vec<(PersonId, Instant)> = st.people.iter().filter(|(_, p)| p.core.alive).map(|(id, p)| (id, p.core.dies.min(horizon))).collect();
    for (pid, t) in last {
        pass_off_screen(st, pid, t);
    }
    out.extend(settle_deaths(st, horizon).into_iter().map(|e| own_instant(e, horizon)));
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
pub fn advance_timed(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, until: Instant) -> SimResult<Vec<(Instant, SimEvent)>> {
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
        let death = st.people.values().filter(|p| p.core.alive && p.core.dies > now && p.core.dies <= until).map(|p| p.core.dies).min();
        let t = next_boundary(st, now, until).unwrap_or(until).min(death.unwrap_or(until)).min(until);
        let mut carry = now;
        let (_, ev) = crate::agents::run_npcs(st, or, exec, t, or.cfg.step_limit);
        for e in ev {
            carry = stamp(&e, now, t, carry);
            out.push((carry, e));
        }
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

/// The world's sky as seen from a site, for a wild patch (s10 4.7): sun and outdoor light from
/// the planet model and the weather oracle; None where either is missing.
pub struct SiteSky<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    pub site: SiteId,
}

impl crate::patch::PatchSky for SiteSky<'_> {
    fn sun_elev_deg(&self, world_minute: i64) -> Option<f64> {
        let s = self.st.sites.get(self.site)?;
        crate::sky::sun_elevation(self.st, self.or, s.lat, s.lon, Instant::from_minute(we_core::time::Minute(world_minute)))
    }
    fn lux(&self, world_minute: i64) -> Option<f64> {
        crate::sky::lux_at(self.st, self.or, self.site, Instant::from_minute(we_core::time::Minute(world_minute)))
    }
}

/// [NEW] Steps every open wild patch to the world instant `t` in chunks of at most a day
/// (s10 4.8 driven by the world clock). A patch whose focus body is dead is kept for the scene
/// layer to read but no longer stepped.
pub fn drive_patches(st: &mut WorldState, or: &WorldOracles, t: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let ids: Vec<SiteId> = st.sites.iter().filter(|(_, s)| s.patch.is_some()).map(|(id, _)| id).collect();
    for id in ids {
        let Some(mut run) = st.sites.get_mut(id).and_then(|s| s.patch.take()) else { continue };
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
                            out.extend(run.kills.iter().map(|(hunter, victim, minute)| SimEvent::PatchKill { hunter: *hunter, victim: *victim, minute: *minute }));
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
                    out.push(SimEvent::PatchObserved { site: id, count: core::mem::take(&mut s.patch_pending) });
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
            let mut deaths: Vec<(PersonId, String)> = run.fallen().into_iter().filter(|p| st.people.get(*p).is_some_and(|x| x.core.alive)).map(|p| (p, "predator".to_string())).collect();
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
fn ingest_observation(st: &mut WorldState, who: PersonId, o: &crate::patch::Observation) -> Vec<SimEvent> {
    let Ok(fact) = we_contracts::keys::FactId::new(o.key.as_str()) else {
        return st.gap("sim.patch.fact_key", o.key.clone()).into_iter().collect();
    };
    let mut l = we_perception::knowledge::Learn::new(fact, we_perception::knowledge::Value::Str(o.value.clone()), Instant::at_minute(o.minute));
    if o.importance.is_finite() {
        l.imp = o.importance.clamp(0.0, 1.0);
    }
    match st.knowledge.learn(we_core::id::ActorId::Person(who), l) {
        Ok(_) => Vec::new(),
        Err(e) => st.gap("sim.patch.ingest", format!("{who:?}:{e}")).into_iter().collect(),
    }
}

/// `advance` by whole minutes (w1 3.3 input rule: non-negative).
pub fn advance_minutes(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, minutes: i64) -> SimResult<Vec<SimEvent>> {
    if minutes < 0 {
        return Err(bad("minutes", "negative"));
    }
    let until = st.now.saturating_add(we_core::time::Span::minutes(minutes));
    advance(st, or, exec, until)
}

/// `advance` by years (w1 3.1): finite and non-negative, rounded up to whole minutes.
pub fn advance_years(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, years: f64) -> SimResult<Vec<SimEvent>> {
    if !years.is_finite() || years < 0.0 {
        return Err(bad("years", "finite and non-negative"));
    }
    advance_minutes(st, or, exec, crate::life::years_to_minutes(years))
}

/// Opens a wild patch at a site from the planet (s10 4.2, 6.2 `open`) \[NEW\]: the ground is
/// `planet.refine(lat, lon, street, 41)` converted by `PatchGround::from_refined`, the day length is
/// the site's day, and the ecology inputs come from the planet land means and the refined samples
/// unless the request carries its own. Without a planet model this is a gap and nothing opens.
pub fn open_patch(st: &mut WorldState, or: &WorldOracles, site: SiteId, mut req: crate::patch::PatchRequest) -> SimResult<Vec<SimEvent>> {
    use crate::patch::{planet_land_means, PatchGround, PatchRun};
    let mut out = Vec::new();
    let s = st.site(site)?;
    let (lat, lon, day_h) = (s.lat, s.lon, f64::from(s.day_min) / 60.0);
    let Some(model) = or.model.as_ref() else {
        out.extend(st.gap("sim.patch.no_planet", format!("{site:?}")));
        return Ok(out);
    };
    let planet = &model.planet;
    let r = planet.refine(lat, lon, we_planet::records::RefineLevel::Street, crate::patch::GRID as u32).map_err(|e| bad("ground.refine", e.to_string()))?;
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

#[cfg(test)]
mod wound_id_tests {
    use super::*;

    /// Review pass 1: a wound from an effect takes neither the id of a wound still open (it would
    /// replace that row) nor the id of a healed one (it would replay its healing dice), whichever
    /// branch of `wound_body` adds it.
    #[test]
    fn a_new_wound_repeats_no_id_of_an_open_or_healed_one() {
        let or = WorldOracles::bare();
        let ctx = StepCtx { day_min: 1440.0, local_min: 0.0 };
        let (seed, pid) = (we_core::id::WorldSeed(5), PersonId(1));
        let sex = Some(we_contracts::scales::Sex::Male);
        let prof = we_body::profile::make_profile(seed, pid, 30.0, sex, None, false, &we_body::profile::PopulationParams::default(), &[], &or.body).expect("profile");
        let fresh = Body::new(we_core::id::ActorId::Person(pid), seed, prof, Instant::at_minute(0), &ctx, &or.body).expect("body");
        for kind in [WoundKind::Burn, WoundKind::Frost, WoundKind::Crush, WoundKind::Cut] {
            let spec = WoundSpec { part: Some(we_core::scale::BodyPart::LeftArm), kind, severity: 2, bleed_ml_min: 0.0, dirty_water: false };
            for healed in [&[0usize][..], &[1], &[0, 1]] {
                let mut b = fresh.clone();
                // two wounds at one instant
                assert!(wound_body(&mut b, &spec) && wound_body(&mut b, &spec));
                let old: Vec<_> = b.wounds.iter().map(|w| w.id).collect();
                assert!(old.len() == 2 && old[0] != old[1], "{kind:?}: {old:?}");
                // some of them heal, and the healing step drops their rows
                for i in healed {
                    b.wounds[*i].healed = 1.0;
                }
                b.step(3600.0, &BodyEnv::default(), &BodyAction::default(), &ctx, &or.body, &mut Vec::new());
                let open: Vec<_> = b.wounds.iter().map(|w| w.id).collect();
                let left: Vec<_> = old.iter().enumerate().filter(|(i, _)| !healed.contains(i)).map(|(_, id)| *id).collect();
                assert_eq!(open, left, "{kind:?}, healed {healed:?}");
                assert!(wound_body(&mut b, &spec));
                let now: Vec<_> = b.wounds.iter().map(|w| w.id).collect();
                assert_eq!(now.len(), open.len() + 1, "{kind:?}, healed {healed:?}: an open wound was replaced");
                assert_eq!(now[..open.len()], open[..], "{kind:?}, healed {healed:?}");
                assert!(!old.contains(&now[open.len()]), "{kind:?}, healed {healed:?}: {now:?} repeats one of {old:?}");
            }
        }
    }
}

#[cfg(test)]
mod off_screen_clock_tests {
    use super::*;
    use crate::action::{NoExecutor, FLEE};
    use crate::tests::{oracles, site_a, site_b, world};
    use std::collections::BTreeMap;
    use we_core::time::Span;

    /// Minutes from the last meal, drink, sleep, wash and talk of the living to their personal clock.
    fn needs(st: &WorldState) -> BTreeMap<PersonId, [i64; 5]> {
        let age = |p: &crate::state::Person| [p.ext.last_meal, p.ext.last_drink, p.ext.woke, p.ext.last_wash, p.ext.last_talk].map(|m| p.plan.busy_until - m);
        st.people.iter().filter(|(_, p)| p.core.alive).map(|(id, p)| (id, age(p))).collect()
    }

    /// A day in focus, then a skip in the given steps with every site at `lod`. With `dies` the lifespan
    /// of that person ends so many minutes into the skip.
    fn skipped(or: &WorldOracles, lod: Lod, steps: &[i64], dies: Option<(PersonId, i64)>) -> (WorldState, BTreeMap<PersonId, [i64; 5]>) {
        let (mut st, _) = world(44, or);
        advance_minutes(&mut st, or, &mut NoExecutor, 1440).expect("a day in focus");
        let before = needs(&st);
        if let Some((pid, m)) = dies {
            let at = st.now.saturating_add(Span::minutes(m));
            st.people.get_mut(pid).expect("p").core.dies = at;
        }
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, lod).expect("lod");
        }
        for m in steps {
            advance_minutes(&mut st, or, &mut NoExecutor, *m).expect("skip");
        }
        (st, before)
    }

    /// The personal clocks go along with a skip, with and without a fold in it. A panic of
    /// its last night is then no reason to flee in the hours before it, none of which is lived again.
    #[test]
    fn who_returns_to_focus_acts_from_the_present_on() {
        for lod in [Lod::Background, Lod::Statistical] {
            for max_catchup_days in [5, 400] {
                let case = format!("{lod:?}, fold beyond {max_catchup_days} days");
                let mut or = oracles(true);
                or.cfg.max_catchup_days = max_catchup_days;
                let (mut st, before) = skipped(&or, lod, &[1440 * 40], None);
                let back = st.now;
                let after = needs(&st);
                assert!(after.keys().any(|pid| before.contains_key(pid)), "{case}: somebody lives through the skip");
                for (pid, ages) in &after {
                    let p = st.people.get(*pid).expect("p");
                    assert_eq!(p.plan.busy_until, back.minute().0, "{case}: {pid:?}");
                    // a child born in the skip has no needs from before it
                    if let Some(old) = before.get(pid) {
                        assert_eq!(ages, old, "{case}: {pid:?} was fed and slept off screen");
                    }
                    assert!(st.agenda.iter().any(|w| (w.0, w.1, w.2) == (back, crate::state::PHASE_WAKE, pid.0)), "{case}: {pid:?} wakes at the clock");
                }

                st.set_site_lod(site_a(), Lod::Active).expect("lod");
                let residents = st.residents(site_a());
                // a day ago: long gone by now, at its full strength on any older personal clock
                let night = back.saturating_add(Span::minutes(-1440));
                crate::hazards::frighten(&mut st, &or, night, "test", residents.iter().map(|p| (*p, 100.0)));
                for pid in &residents {
                    let fear = st.people.get(*pid).expect("p").mind.fear.at(night.minute().0, &or.mind.morale);
                    assert!(fear >= or.mind.morale.flee_threshold, "{case}: {pid:?} {fear}");
                }
                let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1440).expect("advance");
                let mut acted = 0;
                for e in &ev {
                    let SimEvent::Action { actor, verb, start, .. } = e else { continue };
                    assert!(*start >= back, "{case}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
                    assert_ne!(verb.as_str(), FLEE, "{case}: {actor:?} flees from a danger of yesterday");
                    acted += 1;
                }
                assert!(acted > 0, "{case}: life goes on");
            }
        }
    }

    /// Who is held by a scene of a site out of focus is not fed off screen meanwhile (`bodies`), so
    /// neither the clock nor the needs move.
    #[test]
    fn a_person_held_by_a_scene_does_not_pass_the_hours_off_screen() {
        let or = oracles(true);
        let (mut st, ids) = world(44, &or);
        let (held, free) = (ids[0], ids[1]);
        st.set_site_lod(site_a(), Lod::Background).expect("lod");
        st.people.get_mut(held).expect("p").scene_held = Some(we_core::id::SceneId(1));
        let clock = |st: &WorldState, pid: PersonId| {
            let p = st.people.get(pid).expect("p");
            (p.plan.busy_until, p.ext.last_meal, p.ext.woke)
        };
        let before = clock(&st, held);
        advance_minutes(&mut st, &or, &mut NoExecutor, 120).expect("advance");
        assert_eq!(clock(&st, held), before);
        assert_eq!(clock(&st, free).0, st.now.minute().0);
    }

    /// A child born in a missed day of a Statistical site, which the next advance settles, does not act
    /// out the days between its birth and the clock.
    #[test]
    fn a_child_born_in_a_missed_day_acts_from_the_present_on() {
        use crate::det::{stream, D_VITAL};
        use crate::state::Relation;
        use we_contracts::scales::Sex;
        let or = oracles(true);
        // the same world without NPC turns shows the clock a child starts from
        let mut still = oracles(true);
        still.cfg.step_limit = 0;
        let mut tried = 0;
        for seed in 1..400 {
            let (mut st, ids) = world(seed, &or);
            let (father, mother) = (ids[0], ids[1]);
            for (pid, sex, relation, head) in [(father, Sex::Male, Relation::Head, None), (mother, Sex::Female, Relation::Wife, Some(father))] {
                let core = &mut st.people.get_mut(pid).expect("parent").core;
                (core.sex, core.relation, core.head) = (Some(sex), Some(relation), head);
            }
            // a birth on one of the next 60 days, by the dice of `vital::births`
            let s = st.sites.get(site_a()).expect("a");
            let clock = s.clock(st.epoch);
            let p_day = crate::vital::BIRTHS_PER_WOMAN_YEAR * f64::from(s.day_min) / we_core::time::MINUTES_PER_YEAR as f64;
            let today = clock.local(st.now).day.0;
            let dice = stream(st.seed, D_VITAL).sub(mother);
            let Some(day) = (today..today + 60).find(|d| dice.sub(*d).unit("birth") < p_day) else { continue };
            tried += 1;

            for site in [site_a(), site_b()] {
                st.set_site_lod(site, Lod::Statistical).expect("lod");
            }
            // the skip ends in the middle of the fourth day after the birth
            let back = clock.day_start(LocalDay(day + 4)).saturating_add(Span::minutes(600));
            advance(&mut st, &or, &mut NoExecutor, back).expect("skip");
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            let born = |ev: &[SimEvent]| ev.iter().find_map(|e| match e { SimEvent::PersonBorn { who, mother: m, .. } if *m == mother => Some(*who), _ => None }).expect("a birth in the missed days");

            let mut quiet = st.clone();
            let ev = advance_minutes(&mut quiet, &still, &mut NoExecutor, 60).expect("advance");
            let child = born(&ev);
            let p = quiet.people.get(child).expect("child");
            assert!(p.core.alive && p.core.born < back, "seed {seed}");
            assert_eq!(p.plan.busy_until, back.minute().0, "seed {seed}: the clock of the child");
            assert_eq!(needs(&quiet)[&child], [0; 5], "seed {seed}: fed and slept off screen since the birth");
            assert!(quiet.agenda.iter().any(|w| (w.0, w.1, w.2) == (back, crate::state::PHASE_WAKE, child.0)), "seed {seed}: it wakes at the clock");

            let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
            assert_eq!(born(&ev), child, "seed {seed}");
            for e in &ev {
                let SimEvent::Action { actor, verb, start, .. } = e else { continue };
                assert!(*start >= back, "seed {seed}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
            }
            if tried == 3 {
                break;
            }
        }
        assert!(tried > 0, "a birth in the missed days");
    }

    /// The clocks of the people off screen do not depend on how the skip is split (w1 6.1).
    #[test]
    fn a_split_skip_brings_the_same_people_back() {
        let or = oracles(true);
        for lod in [Lod::Background, Lod::Statistical] {
            let run = |steps: &[i64]| {
                let (mut st, _) = skipped(&or, lod, steps, None);
                st.set_site_lod(site_a(), Lod::Active).expect("lod");
                advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
                st.fingerprint().expect("fp")
            };
            assert_eq!(run(&[1440 * 20]), run(&[1440 * 5 + 77, 1440 * 15 - 77]), "{lod:?}");
        }
    }

    /// Nor do those of a person who dies in the skip, here ten minutes after the split point: the
    /// clock, the needs and the wake-up stop at the death, in a slice as in a fold.
    #[test]
    fn a_split_skip_leaves_the_same_dead_behind() {
        let who = world(44, &oracles(true)).1[2];
        let (split, dies) = (1440 * 5 + 77, 1440 * 5 + 87);
        for lod in [Lod::Background, Lod::Statistical] {
            for max_catchup_days in [5, 400] {
                let case = format!("{lod:?}, fold beyond {max_catchup_days} days");
                let mut or = oracles(true);
                or.cfg.max_catchup_days = max_catchup_days;
                let run = |steps: &[i64]| {
                    let (st, _) = skipped(&or, lod, steps, Some((who, dies)));
                    let p = st.people.get(who).expect("p");
                    let death = p.core.dies;
                    assert!(!p.core.alive, "{case}");
                    assert_eq!(st.now.since(death).as_minutes_floor(), 1440 * 20 - dies, "{case}: dead of the lifespan");
                    // no daily boundary moves the clock between the split point and the death
                    let cut = death.saturating_add(Span::minutes(split - dies));
                    assert!(st.sites.values().all(|s| s.clock(st.epoch).days_between(cut, death).next().is_none()), "{case}");
                    assert_eq!(p.plan.busy_until, death.minute().0, "{case}");
                    let x = &p.ext;
                    let wakes: Vec<Instant> = st.agenda.iter().filter(|w| (w.1, w.2) == (crate::state::PHASE_WAKE, who.0)).map(|w| w.0).collect();
                    assert_eq!(wakes, [death], "{case}");
                    ([x.last_meal, x.last_drink, x.woke, x.last_wash, x.last_talk], st.fingerprint().expect("fp"))
                };
                let (whole, parts) = (run(&[1440 * 20]), run(&[split, 1440 * 20 - split]));
                assert_eq!(whole.0, parts.0, "{case}");
                // How many days are folded depends on the split (a fold steps no bodies), so the whole
                // state is compared without one.
                if max_catchup_days == 400 {
                    assert_eq!(whole.1, parts.1, "{case}");
                }
            }
        }
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::oracles::{PolityFacts, WeatherOracle, WeatherSample};
    use crate::tests::{oracles, site_a, site_b, stormy_world, world, Stormy};
    use std::sync::Arc;
    use we_contracts::keys::PolityId;

    /// The storms of `Stormy` with rain on every third day.
    struct Rainy;
    impl WeatherOracle for Rainy {
        fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
            let wet = at.minute().0.div_euclid(1440) % 3 == 0;
            Stormy.at(lat, lon, at).map(|w| WeatherSample { precip_mm_h: if wet { 1.0 } else { 0.0 }, ..w })
        }
        fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<we_hazards::local::HazardHour>> {
            Stormy.hazard_hours(lat, lon, start, hours)
        }
        fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<we_hazards::local::MonthClimate> {
            Stormy.month_climate(lat, lon, at)
        }
    }

    /// A year of a country at war with `enemy`, or at peace.
    fn facts(polity: PolityId, enemy: Option<PolityId>) -> PolityFacts {
        PolityFacts { polity, population: 10_000, army: 400, wars: enemy.into_iter().collect(), allies: Default::default(), conscription: we_contracts::world_acts::LevyWay::Levy, guard: 0, law: None, food_months: None }
    }

    /// Oracles in whose years 0 to 5 country 1 is at war with country 2 in year 1 only; nobody falls.
    fn one_war(max_catchup_days: u32) -> WorldOracles {
        let mut history = crate::society::PolityTimeline::new();
        for year in 0..=5 {
            history.insert(year, facts(PolityId(1), (year == 1).then_some(PolityId(2))));
        }
        let mut or = oracles(true);
        or.cfg.max_catchup_days = max_catchup_days;
        or.cfg.war_loss_per_day = 0.0;
        or.polity = Some(Arc::new(history));
        or
    }

    /// A world of Statistical sites, site a in country 1, after an advance in the given steps.
    fn far(or: &WorldOracles, steps: &[i64]) -> (WorldState, Vec<(Instant, SimEvent)>) {
        let (mut st, _) = world(44, or);
        st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Statistical).expect("lod");
        }
        let mut ev = Vec::new();
        for m in steps {
            let until = st.now.saturating_add(Span::minutes(*m));
            ev.extend(advance_timed(&mut st, or, &mut NoExecutor, until).expect("advance"));
        }
        (st, ev)
    }

    /// goldens:G6 (ARCHITECTURE.md 7.2): a Statistical site is rolled up year by year. The rows follow each
    /// other without a hole, the population grows, the war of its country begins and ends in its years,
    /// and nobody acts.
    #[test]
    fn a_statistical_site_is_rolled_up_by_the_year() {
        let or = one_war(400);
        let (st, ev) = far(&or, &[3 * MINUTES_PER_YEAR + 100 * 1440]);
        for site in [site_a(), site_b()] {
            let rows: Vec<(Instant, LocalDay, LocalDay)> = ev.iter().filter_map(|(t, e)| match e { SimEvent::Rollup { site: s, from, to } if *s == site => Some((*t, *from, *to)), _ => None }).collect();
            assert_eq!(rows.iter().map(|(t, ..)| t.year()).collect::<Vec<_>>(), [0, 1, 2], "{site:?}");
            assert!(rows.windows(2).all(|w| w[1].1 .0 == w[0].2 .0 + 1), "{site:?}: {rows:?}");
            let s = st.sites.get(site).expect("site");
            assert_eq!(s.daily_done, rows[2].0, "{site:?}");
            // the last midnight of the year
            assert_eq!(s.clock(st.epoch).day_start(LocalDay(rows[2].2 .0 + 1)).year(), 3, "{site:?}");
            let pops: Vec<(u64, u64)> = ev.iter().filter_map(|(_, e)| match e { SimEvent::RolledUp { site: s, population, net_cash: 0, .. } if *s == site => Some(*population), _ => None }).collect();
            assert_eq!(pops.len(), 3, "{site:?}");
            assert!(pops.windows(2).all(|w| w[0].1 == w[1].0) && pops[2].1 > pops[0].0, "{site:?}: {pops:?}");
            assert_eq!(s.population, pops[2].1, "{site:?}");
        }
        let wars: Vec<(i64, bool)> = ev.iter().filter_map(|(t, e)| match e { SimEvent::WarDeclared { .. } => Some((t.year(), true)), SimEvent::WarEnded { .. } => Some((t.year(), false)), _ => None }).collect();
        assert_eq!(wars, [(1, true), (2, false)]);
        assert!(!ev.iter().any(|(_, e)| matches!(e, SimEvent::Action { .. } | SimEvent::Background { .. })), "nobody lives a day");
        assert!(ev.windows(2).all(|w| w[0].0 <= w[1].0), "the rows never go back in time");
    }

    /// Before the first year of a Statistical site ends nothing is settled: its days stay missed.
    #[test]
    fn a_statistical_site_waits_for_the_end_of_the_year() {
        let or = one_war(5);
        let start = world(44, &or).0;
        let (st, ev) = far(&or, &[100 * 1440]);
        assert!(!ev.iter().any(|(_, e)| matches!(e, SimEvent::Rollup { .. } | SimEvent::RolledUp { .. })));
        for site in [site_a(), site_b()] {
            let (was, is) = (start.sites.get(site).expect("site"), st.sites.get(site).expect("site"));
            assert_eq!((is.daily_done, is.population), (was.daily_done, was.population), "{site:?}");
        }
        assert_eq!(st.now, start.now.saturating_add(Span::minutes(100 * 1440)), "the clock moved");
    }

    /// The years of a Statistical site do not depend on how a skip is split, with and without a fold in
    /// it (w1 6.1), and neither does the first day back in focus.
    #[test]
    fn a_split_far_skip_has_the_same_years() {
        for max_catchup_days in [5, 400] {
            let or = one_war(max_catchup_days);
            let whole = 3 * MINUTES_PER_YEAR + 100 * 1440;
            let run = |steps: &[i64]| {
                let (mut st, ev) = far(&or, steps);
                let skipped = st.fingerprint().expect("fp");
                st.set_site_lod(site_a(), Lod::Active).expect("lod");
                advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
                (ev, skipped, st.fingerprint().expect("fp"))
            };
            assert_eq!(run(&[whole]), run(&[500 * 1440 + 77, whole - 500 * 1440 - 77]), "fold beyond {max_catchup_days} days");
        }
    }

    /// life:WB-12: the days a site missed while it was Statistical were lived off screen, although it is
    /// Active when they are settled: everybody has its background days, and nobody is judged, fined or
    /// given a strike for not arriving at work on them.
    #[test]
    fn missed_days_are_lived_off_screen() {
        use we_core::id::{ActorId, PlaceId};
        let or = oracles(true);
        // A worker who is somewhere, back in focus after ten missed days.
        let back = |workplace: Option<PlaceId>| {
            let (mut st, _) = far(&or, &[10 * 1440]);
            let job = |st: &WorldState, pid: PersonId| st.people.get(pid).and_then(|p| p.econ.job.clone());
            let me = st.residents(site_a()).into_iter().find(|p| job(&st, *p).is_some_and(|j| j.employed() && j.shift.is_some())).expect("a worker with a shift");
            st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("job").place = workplace;
            let (now, home) = (st.now, we_contracts::effect::Location { place: PlaceId(61), pos: None });
            apply_effects(&mut st, &or, &[we_contracts::effect::Effect::Move { who: ActorId::Person(me), to: home }], None, now).expect("move");
            assert!(st.whereabouts.where_is(ActorId::Person(me)).is_some());
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            (st, me)
        };
        let (mut st, me) = back(Some(PlaceId(60)));
        let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Background { who, worked: true, .. } if *who == me)), "a workday was missed");
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Attendance { .. } | SimEvent::FineUnpaid { .. } | SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(_)))), "{ev:?}");
        assert_eq!(st.people.get(me).and_then(|p| p.econ.job.as_ref()).expect("job").strikes, 0);
        // Its cash is that of a worker who has no workplace to arrive at, whom nobody judges.
        let cash = |workplace: Option<PlaceId>| {
            let (mut st, me) = back(workplace);
            assert!(!settle_missed(&mut st, &or).is_empty());
            st.people.get(me).expect("me").econ.wallet.cash
        };
        assert_eq!(cash(Some(PlaceId(60))), cash(None));
        let residents = st.residents(site_a());
        assert!(!residents.is_empty());
        for pid in residents {
            let days = ev.iter().filter(|e| matches!(e, SimEvent::Background { who, .. } if *who == pid)).count();
            assert!((9..=11).contains(&days), "{pid:?}: {days} background days");
        }
    }

    /// DECISIONS 26: a Statistical year moves no cash, and its wages, pensions and rents are not made up for
    /// at the return: the missed days bring only their own.
    #[test]
    fn nobody_is_paid_for_the_years_of_a_far_skip() {
        use we_core::units::Money;
        use we_mind::person::money::{Due, Home, Housing, IncomeKind, MONTH_DAYS};
        // Every payment has this size, far above the price of the food of the missed days.
        const EACH: i64 = 10_000_000;
        let or = oracles(true);
        let (mut st, ids) = world(44, &or);
        let me = ids[2];
        let until = st.now.saturating_add(Span::minutes(3 * MINUTES_PER_YEAR + 100 * 1440));
        let today = st.clock_of(me).local(st.now).day.0;
        {
            let p = st.people.get_mut(me).expect("me");
            p.core.dies = until.saturating_add(Span::minutes(MINUTES_PER_YEAR));
            p.econ.wallet.cash = Money(100 * EACH);
            let job = p.econ.job.as_mut().expect("job");
            job.wage = Money(EACH);
            job.period_days = 30;
            job.paid_to = LocalDay(today - 10);
            p.econ.dues = vec![Due { kind: IncomeKind::Pension, day: LocalDay(today + 5), amount: Money(EACH), payer: Party::World }];
            p.econ.home = Some(Home { place: None, housing: Housing::Rented, rent: Money(EACH), paid_to: LocalDay(today + 12), landlord: Party::World });
        }
        // The days of the next wage, pension and rent.
        let next = |st: &WorldState| {
            let e = &st.people.get(me).expect("me").econ;
            [e.job.as_ref().expect("job").paid_to.0 + 30, e.dues[0].day.0, e.home.as_ref().expect("home").paid_to.0]
        };
        let cash = |st: &WorldState| st.people.get(me).expect("me").econ.wallet.cash.0;
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Statistical).expect("lod");
        }
        let start = next(&st);
        advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance");
        assert_eq!(cash(&st), 100 * EACH, "a Statistical year moves no cash");
        let s = st.sites.get(site_a()).expect("a");
        let first = s.clock(st.epoch).local(s.daily_done).day.0;
        let before = next(&st);
        assert!(before.iter().all(|d| (first..first + 30).contains(d)), "{before:?}: the first missed day is {first}");
        assert!(before.iter().zip(start).all(|(d, s)| (d - s) % 30 == 0), "everybody keeps the day of the month");

        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        settle_missed(&mut st, &or);
        let after = next(&st);
        let paid: Vec<i64> = after.iter().zip(before).map(|(a, b)| (a - b) / MONTH_DAYS).collect();
        assert!(paid.iter().all(|n| (3..=4).contains(n)), "{paid:?} payments in about 107 missed days");
        let due = (paid[0] + paid[1] - paid[2]) * EACH;
        let gain = cash(&st) - 100 * EACH;
        assert!((due - EACH / 10..=due).contains(&gain), "gained {gain}, due {due} less the food");
    }

    /// life:WB-12: a folded day has the talks, the weather and the hazards of the same day run by the full
    /// pipeline.
    #[test]
    fn folded_days_have_the_ties_weather_and_hazards_of_simulated_ones() {
        let run = |max_catchup_days: u32| {
            let (mut st, mut or) = stormy_world(44);
            or.weather = Some(Arc::new(Rainy));
            or.cfg.max_catchup_days = max_catchup_days;
            for site in [site_a(), site_b()] {
                st.set_site_lod(site, Lod::Background).expect("lod");
            }
            let until = st.now.saturating_add(Span::std_days(60));
            let folded = fold_timed(&mut st, &or, until);
            let ties = st.ties.clone();
            let mut ev = folded.clone();
            ev.extend(advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
            (st, folded, ties, ev)
        };
        let rows = |ev: &[(Instant, SimEvent)]| ev.iter().filter(|(_, e)| matches!(e, SimEvent::Weather { .. } | SimEvent::Hazard { .. })).cloned().collect::<Vec<_>>();
        let (short, folded, ties, ev) = run(5);
        let (long, none, no_ties, ev_long) = run(400);
        assert!(none.is_empty() && no_ties != ties, "only one run folds, and people talk in its fold");
        for (kind, n) in [("sim.rolled_up", 2), ("sim.weather", 10), ("sim.hazard", 10)] {
            let found = folded.iter().filter(|(_, e)| e.kind() == kind).count();
            assert!(found >= n, "{found} rows of {kind} in the fold");
        }
        assert!(!folded.iter().any(|(_, e)| matches!(e, SimEvent::Background { .. } | SimEvent::Mind(we_mind::events::MindEvent::TieChanged(_)))), "the daily reports are folded away");
        assert_eq!(rows(&ev), rows(&ev_long));
        assert_eq!(short.ties, long.ties);
    }

    /// Who is hurt lives the folded days in the body and heals; the healthy skip them.
    #[test]
    fn a_wound_heals_in_a_fold() {
        let mut or = oracles(true);
        or.cfg.max_catchup_days = 5;
        let (mut st, ids) = world(44, &or);
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Background).expect("lod");
        }
        let (hurt, well) = (ids[2], ids[1]);
        let cut = WoundSpec { part: Some(we_core::scale::BodyPart::LeftArm), kind: WoundKind::Cut, severity: 1, bleed_ml_min: 0.0, dirty_water: false };
        assert!(wound_body(st.people.get_mut(hurt).and_then(|p| p.body.as_mut()).expect("body"), &cut));
        let clock = |st: &WorldState, pid: PersonId| st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").now();
        let (hurt0, well0) = (clock(&st, hurt), clock(&st, well));
        let until = st.now.saturating_add(Span::std_days(60));
        assert!(!fold_timed(&mut st, &or, until).is_empty());
        assert!(st.people.get(hurt).and_then(|p| p.body.as_ref()).expect("body").wounds.iter().all(|w| w.healed > 0.0));
        assert!(clock(&st, hurt).since(hurt0) >= Span::std_days(1), "the hurt body lived the days");
        assert_eq!(clock(&st, well), well0, "the healthy body did not");
        assert_eq!(st.people.get(well).expect("p").cursor, st.sites.get(site_a()).expect("a").daily_done);
    }

    /// An illness runs its course in a fold: who fell ill before a long skip is not still ill after it.
    #[test]
    fn an_illness_passes_in_a_fold() {
        let mut or = oracles(true);
        or.cfg.max_catchup_days = 5;
        let (mut st, ids) = world(44, &or);
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Background).expect("lod");
        }
        let sick = ids[2];
        let cold = we_body::types::IllnessId::named("common_cold");
        assert!(or.body.illnesses.contains_key(&cold));
        let b = st.people.get_mut(sick).and_then(|p| p.body.as_mut()).expect("body");
        let since = b.now_min();
        b.illnesses.push(we_body::illness::Illness { id: cold, since, days: 7, severe: false });
        let until = st.now.saturating_add(Span::std_days(60));
        assert!(!fold_timed(&mut st, &or, until).is_empty());
        let p = st.people.get(sick).expect("p");
        let b = p.body.as_ref().expect("body");
        assert!(p.core.alive && b.illnesses.is_empty(), "{:?}", b.illnesses);
        assert!(b.immune.contains_key(&cold), "it recovered");
    }

    /// The test world with both sites at `lod`, and at site a (one with a dressed cut, one with a cold, one
    /// well). Nobody dies of age.
    fn unwell(or: &WorldOracles, lod: Lod) -> (WorldState, [PersonId; 3]) {
        let (mut st, ids) = world(44, or);
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, lod).expect("lod");
        }
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        let (hurt, sick, well) = (ids[1], ids[2], ids[0]);
        let cut = WoundSpec { part: Some(we_core::scale::BodyPart::LeftArm), kind: WoundKind::Cut, severity: 1, bleed_ml_min: 0.0, dirty_water: false };
        let b = st.people.get_mut(hurt).and_then(|p| p.body.as_mut()).expect("body");
        assert!(wound_body(b, &cut));
        for w in &mut b.wounds {
            // no sepsis: the test is about the days, not about its dice
            w.treated = we_contracts::scales::Treatment::Surgical;
        }
        let b = st.people.get_mut(sick).and_then(|p| p.body.as_mut()).expect("body");
        let since = b.now_min();
        b.illnesses.push(we_body::illness::Illness { id: we_body::types::IllnessId::named("common_cold"), since, days: 7, severe: false });
        (st, [hurt, sick, well])
    }

    /// The wound of `unwell` healed and the cold passed since `before`, in the days they took and no more; the
    /// healthy body lived none of them. The cursors of all three stand at `at`.
    fn assert_well_again(before: &WorldState, st: &WorldState, [hurt, sick, well]: [PersonId; 3], at: Instant) {
        for pid in [hurt, sick, well] {
            let p = st.people.get(pid).expect("p");
            let b = p.body.as_ref().expect("body");
            assert!(p.core.alive && b.wounds.is_empty() && b.illnesses.is_empty(), "{pid:?}: {:?} {:?}", b.wounds, b.illnesses);
            assert_eq!(p.cursor, at, "{pid:?}");
            let lived = b.now().since(before.people.get(pid).and_then(|p| p.body.as_ref()).expect("body").now());
            if pid == well {
                assert_eq!(lived, Span::ms(0), "the healthy body rested");
            } else {
                assert!(lived >= Span::std_days(1) && lived < Span::std_days(50), "{pid:?} lived {lived:?}");
            }
        }
    }

    /// Wounds and illnesses from before a far skip are over when it ends, also right after the end of a year,
    /// when next to no missed days are left to live them in.
    #[test]
    fn wounds_and_illnesses_pass_in_a_statistical_year() {
        let or = oracles(true);
        let (mut st, who) = unwell(&or, Lod::Statistical);
        let before = st.clone();
        advance(&mut st, &or, &mut NoExecutor, Instant::at_minute(MINUTES_PER_YEAR + 2 * 1440)).expect("skip");
        let done = st.sites.get(site_a()).expect("a").daily_done;
        assert_eq!(done.year(), 0, "one yearly step and nothing after it");
        assert_well_again(&before, &st, who, done);
    }

    /// The hurt and the ill of a Statistical site live their days between the deaths of its other people, in a
    /// fold as in slices: who dies of a wound does so before a natural death that would come later, the
    /// clocks of the dead stop at their deaths, and no body cursor depends on where the skip is split.
    #[test]
    fn a_split_far_skip_has_the_same_wounds_and_illnesses() {
        const DAY: i64 = 1440;
        let whole = 3 * MINUTES_PER_YEAR + 100 * DAY;
        for max_catchup_days in [5, 400] {
            let mut or = one_war(max_catchup_days);
            // an infection never clears, and sepsis kills on its first day
            or.body.infection_clear_p.values_mut().for_each(|p| *p = 0.0);
            or.body.cfg.sepsis_death_day = 1.0;
            let run = |steps: &[i64]| {
                let (mut st, ids) = world(44, &or);
                let start = st.now;
                for site in [site_a(), site_b()] {
                    st.set_site_lod(site, Lod::Statistical).expect("lod");
                }
                for (_, p) in st.people.iter_mut() {
                    p.core.dies = start.saturating_add(Span::minutes(50 * MINUTES_PER_YEAR));
                }
                // At site a a healthy person (0) and an ill one (3) die of age while others are unwell, and the
                // hurt one (1) would later. At site b the only ill person (5) does, then a healthy one (7).
                for (k, minutes) in [(0, 5 * DAY + 222), (1, 200 * DAY + 333), (3, 3 * DAY + 333), (5, 3 * DAY + 444), (7, 20 * DAY + 111)] {
                    st.people.get_mut(ids[k]).expect("p").core.dies = start.saturating_add(Span::minutes(minutes));
                }
                let cut = WoundSpec { part: Some(we_core::scale::BodyPart::LeftArm), kind: WoundKind::Cut, severity: 3, bleed_ml_min: 0.0, dirty_water: false };
                let b = st.people.get_mut(ids[1]).and_then(|p| p.body.as_mut()).expect("body");
                assert!(wound_body(b, &cut));
                for w in &mut b.wounds {
                    (w.infected, w.infected_day) = (true, Some(4));
                }
                for k in [2, 3, 5] {
                    let b = st.people.get_mut(ids[k]).and_then(|p| p.body.as_mut()).expect("body");
                    let since = b.now_min();
                    b.illnesses.push(we_body::illness::Illness { id: we_body::types::IllnessId::named("common_cold"), since, days: 7, severe: false });
                }
                let mut ev = Vec::new();
                for m in steps {
                    let until = st.now.saturating_add(Span::minutes(*m));
                    ev.extend(advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
                }
                let skipped = st.clone();
                st.set_site_lod(site_a(), Lod::Active).expect("lod");
                advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
                (start, ids, skipped, ev, st.fingerprint().expect("fp"))
            };
            let (start, ids, st, ev, back) = run(&[whole]);
            let case = format!("fold beyond {max_catchup_days} days");
            let person = |k: usize| st.people.get(ids[k]).expect("p");
            let cause = |k: usize| ev.iter().find_map(|(_, e)| match e { SimEvent::PersonDied { who, cause, .. } if *who == ids[k] => Some(cause.as_str()), _ => None });
            assert_eq!([0, 3, 5, 7].map(cause), [Some("lifespan"); 4], "{case}");
            assert!(cause(1).is_some_and(|c| c != "lifespan"), "{case}: {:?}", cause(1));
            assert!(person(1).core.dies < start.saturating_add(Span::minutes(20 * DAY)), "{case}: the wound kills in its days");
            for k in [0, 1, 3, 5, 7] {
                assert_eq!(person(k).plan.busy_until, person(k).core.dies.minute().0, "{case}: the clock of {k} stops at the death");
            }
            // the healthy rest day by day as long as somebody at the site is unwell, and no longer
            for (healthy, last) in [(0, 0), (7, 5)] {
                let clock = st.sites.get(person(healthy).core.site).expect("site").clock(st.epoch);
                assert_eq!(person(healthy).cursor, clock.day_start(clock.local(person(last).core.dies).day), "{case}: {healthy}");
            }
            assert!(person(2).core.alive && person(2).body.as_ref().expect("body").illnesses.is_empty(), "{case}: the cold passed");
            // split among these days, and long after them
            for split in [4 * DAY + 77, 500 * DAY + 77] {
                let (_, _, st2, ev2, back2) = run(&[split, whole - split]);
                assert_eq!(ev, ev2, "{case}, split at {split}");
                assert_eq!(st.fingerprint().expect("fp"), st2.fingerprint().expect("fp"), "{case}, split at {split}");
                assert_eq!(back, back2, "{case}, split at {split}: the first day back in focus");
            }
        }
    }

    /// So they are in the sampled days of a very long fold.
    #[test]
    fn wounds_and_illnesses_pass_in_the_sampled_days_of_a_fold() {
        let or = oracles(true);
        let (mut st, who) = unwell(&or, Lod::Background);
        let before = st.clone();
        let s = st.sites.get(site_a()).expect("a");
        let clock = s.clock(st.epoch);
        let first = LocalDay(clock.local(s.daily_done).day.0 + 1);
        let at = clock.day_start(LocalDay(first.0 + 59));
        sampled_days(&mut st, &or, site_a(), first, 60, at);
        assert_well_again(&before, &st, who, at);
    }

    /// The sampled days pay each wage, pension and rent that falls due in them once, whether or not its day is
    /// in the sampled week, and only the food is scaled. The next of each falls due after these days.
    #[test]
    fn the_sampled_part_of_a_fold_pays_its_paydays_once() {
        use we_core::units::Money;
        use we_mind::person::money::{Due, Home, Housing, IncomeKind};
        const CASH: i64 = 1_000_000;
        let or = oracles(true);
        // Cash after 70 sampled days with (or without) a job, a pension and a rent, and the days of their next.
        let run = |periodic: bool| -> (i64, Option<[i64; 3]>) {
            let (mut st, ids) = world(44, &or);
            let s = st.sites.get(site_a()).expect("a");
            let clock = s.clock(st.epoch);
            let today = clock.local(s.daily_done).day.0;
            let p = st.people.get_mut(ids[2]).expect("p");
            p.core.dies = Instant::MAX;
            let econ = &mut p.econ;
            econ.wallet.cash = Money(CASH);
            econ.stock = Default::default();
            if periodic {
                let job = econ.job.as_mut().expect("job");
                (job.wage, job.period_days, job.paid_to) = (Money(9000), 30, LocalDay(today - 10));
                econ.dues = vec![Due { kind: IncomeKind::Pension, day: LocalDay(today + 5), amount: Money(700), payer: Party::World }];
                econ.home = Some(Home { place: None, housing: Housing::Rented, rent: Money(300), paid_to: LocalDay(today + 12), landlord: Party::World });
            } else {
                (econ.job, econ.dues, econ.home) = (None, Vec::new(), None);
            }
            sampled_days(&mut st, &or, site_a(), LocalDay(today + 1), 70, clock.day_start(LocalDay(today + 70)));
            let econ = &st.people.get(ids[2]).expect("p").econ;
            let next = econ.job.as_ref().zip(econ.home.as_ref()).map(|(j, h)| [j.paid_to.0 + 30 - today, econ.dues[0].day.0 - today, h.paid_to.0 - today]);
            (econ.wallet.cash.0, next)
        };
        let (fed, _) = run(false);
        let (paid, next) = run(true);
        assert!(fed < CASH, "the food of the days is paid");
        // wages of the days 20 and 50, pensions of 5, 35 and 65, rents of 12 and 42
        assert_eq!(paid - fed, 2 * 9000 + 3 * 700 - 2 * 300, "the payments, besides the same food");
        // the day today + 70 itself is lived after the fold
        assert_eq!(next, Some([80, 95, 72]));
    }

    /// What cannot be paid in the sampled days stays owed, as on any other day: a rent above the purse, and an
    /// income whose payer the books refuse, which is reported.
    #[test]
    fn the_sampled_part_of_a_fold_leaves_unpaid_dues_owed() {
        use we_core::units::Money;
        use we_mind::person::money::{Due, Home, Housing, IncomeKind};
        let or = oracles(true);
        let (mut st, ids) = world(44, &or);
        let s = st.sites.get(site_a()).expect("a");
        let clock = s.clock(st.epoch);
        let today = clock.local(s.daily_done).day.0;
        let nobody = Party::Person(PersonId(987_654_321));
        let p = st.people.get_mut(ids[3]).expect("p");
        p.core.dies = Instant::MAX;
        p.econ.wallet.cash = Money(0);
        p.econ.job = None;
        p.econ.dues = vec![Due { kind: IncomeKind::Pension, day: LocalDay(today + 5), amount: Money(700), payer: nobody }];
        p.econ.home = Some(Home { place: None, housing: Housing::Rented, rent: Money(300), paid_to: LocalDay(today + 12), landlord: Party::World });
        let (ev, _) = sampled_days(&mut st, &or, site_a(), LocalDay(today + 1), 70, clock.day_start(LocalDay(today + 70)));
        let econ = &st.people.get(ids[3]).expect("p").econ;
        assert_eq!(econ.wallet.cash, Money(0));
        assert_eq!(econ.dues[0].day, LocalDay(today + 5), "the pension is still due");
        assert_eq!(econ.home.as_ref().expect("home").paid_to, LocalDay(today + 12), "the rent is still owed");
        assert!(ev.iter().any(|(_, e)| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.rollup.economy:"))), "{ev:?}");
    }

    /// s07 3.11: a fold runs the daily decay of ties on each of its days, and a grudge or a respect fades in it
    /// by its half-life all the same.
    #[test]
    fn ties_fade_in_a_fold_by_their_half_lives() {
        use we_contracts::scales::TieScale;
        use we_mind::person::ties::{Tie, TieAxis};
        let mut or = oracles(true);
        or.cfg.max_catchup_days = 5;
        let (mut st, ids) = world(44, &or);
        for site in [site_a(), site_b()] {
            st.set_site_lod(site, Lod::Background).expect("lod");
        }
        let m = st.now.minute().0;
        let mut tie = Tie::new(0, 0, m);
        tie.sparse.insert(TieScale::Grudge, (60, m));
        tie.sparse.insert(TieScale::Respect, (60, m));
        st.ties.insert(ids[0], ids[2], tie);
        let before = st.ties.clone();
        let bases = crate::kin::kin_bases(&st, site_a());
        let until = st.now.saturating_add(Span::std_days(330));
        assert!(!fold_timed(&mut st, &or, until).is_empty());
        let now = st.now.minute().0;
        assert!(now - m > 300 * 1440, "the fold is long");
        let value = |book: &we_mind::TieBook, axis: TieAxis| book.value(ids[0], ids[2], axis, now, &bases, 1440, &or.mind.ties);
        for axis in [TieAxis::Grudge, TieAxis::Respect] {
            assert_eq!(value(&st.ties, axis), value(&before, axis), "{axis:?}");
        }
        assert_eq!(value(&st.ties, TieAxis::Grudge), 0, "more than ten half-lives");
        assert!(value(&st.ties, TieAxis::Respect) < 10, "more than three half-lives");
    }

    /// Country 1 owns the sites in year 0; from year 1 on it is gone and country 3 owns them.
    struct Heir(crate::society::PolityTimeline);
    impl crate::oracles::PolityOracle for Heir {
        fn facts(&self, polity: PolityId, year: i64) -> Option<PolityFacts> {
            crate::oracles::PolityOracle::facts(&self.0, polity, year)
        }
        fn site_polity(&self, _site: SiteId, year: i64) -> Option<PolityId> {
            Some(if year == 0 { PolityId(1) } else { PolityId(3) })
        }
    }

    /// w1 8.10: the days a site missed in a far skip, and those of a site out of focus, take the owner of their
    /// year too: the war of the country that died in the new year ends and its soldiers come home.
    #[test]
    fn simulated_days_follow_the_owner_of_their_year() {
        let mut history = crate::society::PolityTimeline::new();
        history.insert(0, facts(PolityId(1), Some(PolityId(2))));
        history.insert(1, facts(PolityId(3), None));
        let mut or = oracles(true);
        or.cfg.war_loss_per_day = 0.0;
        or.polity = Some(Arc::new(Heir(history)));
        for lod in [Lod::Statistical, Lod::Background] {
            let (mut st, ids) = world(44, &or);
            st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
            for (_, p) in st.people.iter_mut() {
                p.core.dies = Instant::MAX;
            }
            let men = [ids[0], ids[2]];
            for pid in men {
                st.people.get_mut(pid).expect("p").core.sex = Some(we_contracts::scales::Sex::Male);
            }
            for site in [site_a(), site_b()] {
                st.set_site_lod(site, lod).expect("lod");
            }
            let mut ev = advance_timed(&mut st, &or, &mut NoExecutor, Instant::at_minute(MINUTES_PER_YEAR + 3 * 1440)).expect("skip");
            if lod == Lod::Statistical {
                assert!(men.iter().all(|p| st.society.drafted.contains_key(p)), "soldiers of the last yearly step");
                st.set_site_lod(site_a(), Lod::Active).expect("lod");
                ev.extend(settle_missed(&mut st, &or));
            }
            let wars: Vec<(i64, bool)> = ev
                .iter()
                .filter_map(|(t, e)| match e {
                    SimEvent::WarDeclared { site, enemy } if *site == site_a() && *enemy == PolityId(2) => Some((t.year(), true)),
                    SimEvent::WarEnded { site, enemy } if *site == site_a() && *enemy == PolityId(2) => Some((t.year(), false)),
                    _ => None,
                })
                .collect();
            assert_eq!(wars, [(0, true), (1, false)], "{lod:?}");
            let s = st.sites.get(site_a()).expect("a");
            assert_eq!(s.polity, Some(PolityId(3)), "{lod:?}");
            assert_eq!(s.polity_now.as_ref().map(|n| (n.year, n.polity)), Some((1, PolityId(3))), "{lod:?}");
            for pid in men {
                assert!(!st.society.drafted.contains_key(&pid), "{lod:?}: {pid:?} is released");
                assert!(st.people.get(pid).expect("p").ext.squad.is_none(), "{lod:?}: {pid:?} left the old army");
            }
        }
    }
}

#[cfg(test)]
mod livable_tests {
    use super::*;
    use crate::oracles::{WeatherOracle, WeatherSample};
    use std::sync::Arc;

    struct Const(WeatherSample);
    impl WeatherOracle for Const {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(self.0)
        }
    }

    fn world(air_c: f64, rh: f64) -> WorldOracles {
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(Const(WeatherSample { air_c, rh, wind_m_s: 3.0, cloud: 0.5, precip_mm_h: 0.0, snow_mm_h: 0.0 })));
        or
    }

    #[test]
    fn housed_and_fed_people_live_in_mild_and_cold_weather_but_not_in_wet_heat() {
        let from = Instant::at_minute(5_000_000);
        // The adult and the child of the reference household live through two months: the
        // ration covers a small child's need too (the per-kg adult figure alone starved children).
        assert_eq!(livable(&world(16.0, 0.6), 45.0, 10.0, 1440, from, 60), Some(true));
        // A hearth and winter clothes carry people through hard frost.
        assert_eq!(livable(&world(-25.0, 0.7), 60.0, 10.0, 1440, from, 60), Some(true));
        // Dry heat is survivable in the shade with water.
        assert_eq!(livable(&world(34.0, 0.2), 20.0, 10.0, 1440, from, 30), Some(true));
        // A wet-bulb temperature above the skin's is not (Sherwood & Huber 2010, PNAS 107:9552).
        assert_eq!(livable(&world(40.0, 0.9), 10.0, 10.0, 1440, from, 30), Some(false));
        // Unknown weather is unknown, not livable by default.
        assert_eq!(livable(&WorldOracles::bare(), 0.0, 0.0, 1440, from, 5), None);
    }
}
