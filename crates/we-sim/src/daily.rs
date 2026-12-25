//! The daily pipeline (w1 3.15, 8.6; ARCHITECTURE.md 7.2): a const-ordered list of systems run
//! per site at every local-day boundary, with a persisted cursor (fixes w1 7.5), over every
//! crossed day (7.6), between fixed boundaries (7.3). `advance` is the scene-less clock advance
//! used by tests and by we-world between scenes.
use crate::action::ActExecutor;
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::{apply_deaths, settle_deaths};
use crate::oracles::WorldOracles;
use crate::state::{Person, WorldState};
use crate::error::{bad, SimResult};
use we_body::body::{Body, BodyAction, StepCtx};
use we_checks::{DiceScope, DiceSource};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{Party, WoundSpec};
use we_contracts::scales::WoundKind;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay};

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
            let id = we_checks::WoundId(body.wounds.len() as u64 + 1);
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
    let id = we_checks::WoundId(body.wounds.len() as u64 + 1);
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
        b.step(dt, env, &act, ctx, params, sink);    };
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

/// Gap code of a body that carries a wound outside the wound schema \[NEW\] (w1 3.15 c,
/// requests:REQ-SIM-29): the wound neither bleeds nor heals, and the world says so.
pub const WOUND_ROW_GAP: &str = "sim.body.wound_row";
/// Gap code of a body that could not be aged to the identity age \[NEW\] (life:WB-07).
const BODY_AGE_GAP: &str = "sim.body.age";

/// The subject of a `WOUND_ROW_GAP` for the body of `who` \[NEW\]: the actor and the ids of the wounds
/// that do not fit the schema, in id order. None unless the body's last step reported the gap
/// (`DataGap::WoundRow`). The same wounds give the same subject, so `WorldState::gap` reports them once.
pub fn wound_row_gap(who: ActorId, b: &Body) -> Option<String> {
    if !b.gaps.contains(&we_body::types::DataGap::WoundRow) {
        return None;
    }
    let mut ids: Vec<we_checks::WoundId> = b.wounds.iter().filter(|w| !w.fits_schema()).map(|w| w.id).collect();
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
/// and the refused field, without its value, which would make a new subject every day.
fn age_body(p: &mut Person, at: Instant) -> Result<(), String> {
    if p.scene_held.is_some() {
        return Ok(());
    }
    let (id, age) = (p.core.id, p.core.age_years(at.min(p.core.dies)));
    let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else { return Ok(()) };
    if age < b.profile.age {
        return Ok(());
    }
    b.grow_to(age).map_err(|e| match e {
        we_checks::CheckError::Invalid(i) => format!("{id:?}:{}", i.field),
        other => format!("{id:?}:{other}"),
    })
}

/// Ages the living persons of the Statistical sites whose local day starts at `at` \[NEW\] (life:WB-07).
/// No daily pipeline runs there, so this is their only ageing after a rollup; the age is the one the
/// daily tick gives everybody else, so a site that enters the focus has bodies as old as their persons.
/// The body cursors stay: the days themselves are not lived here.
/// `Body::grow_to` works from the body it finds, so one long step and several short ones differ in the
/// last bits. The steps are therefore the days of the site (`next_boundary` stops at each of them) and
/// never the span the caller asked for (ARCHITECTURE.md 7.2, step-size independence).
fn statistical_bodies(st: &mut WorldState, at: Instant) -> Vec<SimEvent> {
    let starting: std::collections::BTreeSet<SiteId> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod == Lod::Statistical)
        .filter(|(_, s)| {
            let clock = s.clock(st.epoch);
            clock.day_start(clock.local(at).day) == at
        })
        .map(|(id, _)| id)
        .collect();
    if starting.is_empty() {
        return Vec::new();
    }
    let mut unaged: Vec<String> = Vec::new();
    for (_, p) in st.people.iter_mut().filter(|(_, p)| p.core.alive && starting.contains(&p.core.site)) {
        unaged.extend(age_body(p, at).err());
    }
    unaged.into_iter().filter_map(|about| st.gap(BODY_AGE_GAP, about)).collect()
}

fn bodies(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant, out: &mut Vec<SimEvent>) {
    let Some(s) = st.sites.get(site) else { return };
    let day_min = s.day_min;
    let (lat, lon) = (s.lat, s.lon);
    let active = s.lod == Lod::Active || s.lod == Lod::Scene;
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
    let mut gaps: Vec<(&'static str, String)> = Vec::new();
    // Daily illness exposure (w1 3.15 d): the illnesses carried by the other living persons who
    // stand in the same place, one disease save per illness with the number of carriers as contacts.
    let exposure = illness_contacts(st, site);
    for pid in st.residents(site) {
        let Some(p) = st.people.get_mut(pid) else { continue };
        if p.scene_held.is_some() {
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
        gaps.extend(wound_row_gap(ActorId::Person(pid), b).map(|about| (WOUND_ROW_GAP, about)));
        // The body is as old as the person (life:WB-07): children grow day by day.
        gaps.extend(age_body(p, at).err().map(|about| (BODY_AGE_GAP, about)));
        p.cursor = at;
        if dead {
            deaths.push((pid, cause));
        }
    }
    for (code, about) in gaps {
        out.extend(st.gap(code, about));
    }
    out.extend(apply_deaths(st, &deaths, at));
    out.extend(settle_deaths(st, at));
    creatures(st, or, site, at, &ctx, out);
}

/// [NEW] Creature bodies of a site are stepped at the daily tick like persons: from their cursor
/// to the boundary, resting, in the outside environment (no rations: wild animals are not fed). They
/// live in the open: the one outside sample of the boundary, not the dwelling's. The body step reads no
/// light, slope or ground surface, so they are not sampled and stay unknown.
fn creatures(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant, ctx: &StepCtx, out: &mut Vec<SimEvent>) {
    let ids: Vec<we_core::id::CreatureId> = st.creatures.iter().filter(|(_, c)| c.site == site && c.alive).map(|(id, _)| id).collect();
    if ids.is_empty() {
        return;
    }
    let env = crate::sky::outside_weather(st, or, site, at).map(|w| crate::sky::body_env(&w, None, None, None)).unwrap_or_default();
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
        b.step(dt, &env, &BodyAction::default(), ctx, &or.body, &mut sink);
        let unfit = wound_row_gap(ActorId::Creature(id), b);
        if !b.vit.alive {
            let cause = b.vit.death_cause.map(|c| format!("{c:?}").to_lowercase()).unwrap_or_else(|| "body".to_string());
            c.alive = false;
            out.push(SimEvent::CreatureDied { id, cause });
        }
        if let Some(about) = unfit {
            out.extend(st.gap(WOUND_ROW_GAP, about));
        }
    }
}

/// `folded`: the day is part of a rollup, nobody acted, so every resident (worker or dependent)
/// lives the closed-form background day whatever the site's tier.
fn economy(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, folded: bool, out: &mut Vec<SimEvent>) {
    let Some(s) = st.sites.get(site) else { return };
    let active = !folded && (s.lod == Lod::Active || s.lod == Lod::Scene);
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
    /// Runs the system for the local day `day` of `site` that starts at `at` (it settles the day that just ended).
    pub fn run(self, st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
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
            DailySystem::Bodies => bodies(st, or, site, at, &mut out),
            DailySystem::Knowledge => {
                let n = st.knowledge.forget_tick(at, None).len() as u32;
                if n > 0 {
                    out.push(SimEvent::Forgot { count: n });
                }
            }
            DailySystem::TiesDecay => {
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
            DailySystem::Economy => economy(st, or, site, day, at, false, &mut out),
            DailySystem::Languages => crate::langs::refresh(st, site, at),
            DailySystem::GearSync => out.extend(crate::gear::sync(st)),
            DailySystem::PolityRefresh => {
                out.extend(crate::polity::refresh(st, or, site, day, at));
                let lost = crate::polity::casualties(st, or, site, day);
                out.extend(apply_deaths(st, &lost, at));
            }
            DailySystem::Enlistment => out.extend(crate::polity::enlist(st, site, at)),
            DailySystem::Attendance => out.extend(crate::work::judge_day(st, or, site, LocalDay(day.0 - 1), at)),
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

/// Earliest local-day boundary of any site in `(after, until]`. The Statistical sites count too: no
/// daily pipeline runs there, but their people age at these instants (`statistical_bodies`).
pub fn next_boundary(st: &WorldState, after: Instant, until: Instant) -> Option<Instant> {
    st.sites.values().filter_map(|s| s.clock(st.epoch).days_between(after, until).next().map(|(_, t)| t)).min()
}

/// Runs the daily pipeline of every simulated site for every local-day boundary in
/// `(site.daily_done, until]`, sites in id order per boundary time. Days beyond
/// `max_catchup_days` are folded into one `Rollup` (long skips, ARCHITECTURE.md 7.2).
pub fn catch_up(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<SimEvent> {
    catch_up_timed(st, or, until).into_iter().map(|(_, e)| e).collect()
}

/// `catch_up` with the instant of every event \[NEW\] (requests/we-world.md item 2): the
/// local-day boundary the system ran at, or the end of a folded stretch.
pub fn catch_up_timed(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    let mut due: Vec<(Instant, SiteId, LocalDay)> = Vec::new();
    let ids: Vec<SiteId> = st.sites.keys().collect();
    for id in ids {
        let Some(s) = st.sites.get(id) else { continue };
        if s.lod == Lod::Statistical {
            continue;
        }
        let days: Vec<(LocalDay, Instant)> = s.clock(st.epoch).days_between(s.daily_done, until).collect();
        let skip = days.len().saturating_sub(or.cfg.max_catchup_days as usize);
        if skip > 0 {
            let t = days[skip - 1].1;
            out.push((t, SimEvent::Rollup { site: id, from: days[0].0, to: days[skip - 1].0 }));
            grow_population(st, id, t);
            if let Some(s) = st.sites.get_mut(id) {
                s.daily_done = t;
            }
            let ids = st.residents(id);
            let mut unaged: Vec<String> = Vec::new();
            for pid in ids {
                if let Some(p) = st.people.get_mut(pid) {
                    let lived = p.cursor.max(t);
                    p.cursor = lived;
                    unaged.extend(age_body(p, lived).err());
                }
            }
            for about in unaged {
                out.extend(st.gap(BODY_AGE_GAP, about).map(|e| (t, e)));
            }
            out.extend(settle_deaths(st, t).into_iter().map(|e| (t, e)));
        }
        due.extend(days.into_iter().skip(skip).map(|(d, t)| (t, id, d)));
    }
    due.sort();
    for (t, site, day) in due {
        for sys in DAILY_PIPELINE {
            out.extend(sys.run(st, or, site, day, t).into_iter().map(|e| (t, e)));
        }
        grow_population(st, site, t);
        if let Some(s) = st.sites.get_mut(site) {
            s.daily_done = t;
        }
    }
    out
}

/// Days of background economy sampled per resident for the part of a fold beyond
/// `ROLLUP_EXACT_DAYS` \[NEW\]: one week, so the workday/rest-day rhythm of the week calendar is in
/// the sample.
pub const ROLLUP_SAMPLE_DAYS: u32 = 7;
/// Folded days whose economy runs day by day, exactly as the daily Economy system would \[NEW\]:
/// ten years. Within this span a rollup moves the same money as the full pipeline, so cash does
/// not depend on where an advance is split; only folds longer than this are sampled and scaled.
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

/// The sampled economy of `rest` folded days of `site` from `first` \[NEW\] (the part of a fold
/// beyond `ROLLUP_EXACT_DAYS`): every resident, with or without a job, lives `ROLLUP_SAMPLE_DAYS`
/// background days on a copy of its household economy (`household::pooled_econ`, as the exact
/// part does: integration v3, life:WB-12, jobless dependents used to be skipped), and its net cash,
/// scaled to `rest`, is moved once at `to`. A loss is capped at what the person can still pay
/// from its own cash and its purse when its move is applied, and what a member lacks is paid by
/// the head (`household::pay_from_purse`). Moves are applied person by person, so one member's
/// share never overdraws the purse another has already spent.
pub(crate) fn sampled_economy(st: &mut WorldState, or: &WorldOracles, site: SiteId, first: LocalDay, rest: u32, to: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else { return out };
    let (clock, ref_income) = (s.clock(st.epoch), s.ref_income);
    let cal = crate::time::week_calendar(st.seed);
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    let n = ROLLUP_SAMPLE_DAYS.min(rest);
    if n == 0 {
        return out;
    }
    // Every share is sampled on the economies as the fold found them, then applied in id order.
    let mut shares: Vec<(PersonId, i64)> = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let Some(mut econ) = crate::household::pooled_econ(st, pid) else { continue };
        let Ok(sheet) = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), p.econ.job.as_ref().and_then(|j| j.years), &p.mind.learned) else { continue };
        let mut mind = p.mind.clone();
        let mut net = 0i64;
        for k in 0..n {
            let d = LocalDay(first.0 + i64::from(k));
            let end = clock.day_start(LocalDay(d.0 + 1)).minute().0;
            let ctx = we_mind::agency::background::BackgroundCtx { seed: st.seed, pid, day: d, end_minute: end, cal: &cal, ref_income, shop: Party::World, temper: we_mind::mind::mood::temper(st.seed, pid), sheet, dice: &dice, health_p: 0.0, cfg: &or.mind };
            let sum = we_mind::agency::background::background_day(&mut econ, &mut mind, &ctx);
            for e in &sum.effects {
                if let we_contracts::effect::Effect::Money { from, to, amount } = e {
                    if *to == Party::Person(pid) {
                        net += amount.0;
                    }
                    if *from == Party::Person(pid) {
                        net -= amount.0;
                    }
                }
            }
        }
        let scaled = (i128::from(net) * i128::from(rest) / i128::from(n)).clamp(i128::from(i64::MIN / 2), i128::from(i64::MAX / 2)) as i64;
        if scaled != 0 {
            shares.push((pid, scaled));
        }
    }
    for (pid, scaled) in shares {
        let mv = if scaled > 0 {
            we_contracts::effect::Effect::Money { from: Party::World, to: Party::Person(pid), amount: we_core::units::Money(scaled) }
        } else {
            let Some(purse) = crate::household::pooled_econ(st, pid) else { continue };
            let loss = (-scaled).min(purse.wallet.cash.0.max(0));
            if loss == 0 {
                continue;
            }
            we_contracts::effect::Effect::Money { from: Party::Person(pid), to: Party::World, amount: we_core::units::Money(loss) }
        };
        let fx = crate::household::pay_from_purse(st, pid, vec![mv]);
        match apply_effects(st, or, &fx, None, to) {
            Ok(ev) => out.extend(ev),
            Err(e) => out.extend(st.gap("sim.rollup.economy", format!("{site:?}:{pid:?}:{e}"))),
        }
    }
    out
}

/// Rollup with the statistical part \[NEW\] (ARCHITECTURE.md 7.2 long skips): before the days are
/// folded, the daily Economy system runs for each of the first `ROLLUP_EXACT_DAYS` folded days of
/// every rolled site (closed-form background days, keyed dice), so the money moved equals what the
/// full pipeline would move. Days beyond that are sampled (`sampled_economy`). Population follows
/// `grow_population`.
pub fn rollup_with(st: &mut WorldState, or: &WorldOracles, to: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut stats: Vec<(SiteId, u32, u64, i64)> = Vec::new();
    let ids: Vec<SiteId> = st.sites.keys().collect();
    for id in ids {
        let Some(s) = st.sites.get(id) else { continue };
        if s.lod == Lod::Statistical {
            continue;
        }
        let clock = s.clock(st.epoch);
        let (first, last) = (clock.local(s.daily_done).day.0 + 1, clock.local(to).day.0);
        if to <= s.daily_done || last < first {
            continue;
        }
        let days = (last - first + 1) as u32;
        let pop = s.population;
        let cash0 = resident_cash(st, id);
        // 1. Exact part: the Economy system day by day (its per-day reports are folded away).
        let exact = days.min(ROLLUP_EXACT_DAYS);
        for k in 0..exact {
            let d = LocalDay(first + i64::from(k));
            let at = clock.day_start(d);
            let mut ev = Vec::new();
            economy(st, or, id, d, at, true, &mut ev);
            out.extend(ev.into_iter().filter(|e| !matches!(e, SimEvent::Background { .. } | SimEvent::Mind(_))));
        }
        // 2. Sampled part of a very long fold.
        let rest = days - exact;
        if rest > 0 {
            out.extend(sampled_economy(st, or, id, LocalDay(first + i64::from(exact)), rest, to));
        }
        let net_site = resident_cash(st, id).saturating_sub(cash0);
        stats.push((id, days, pop, net_site));
    }
    out.extend(rollup(st, to));
    out.extend(stats.into_iter().map(|(site, days, a, net_cash)| {
        let b = st.sites.get(site).map(|s| s.population).unwrap_or(a);
        SimEvent::RolledUp { site, days, population: (a, b), net_cash }
    }));
    out
}

/// Folds every local day up to `to` into one `Rollup` per site: no per-day systems run, cursors
/// and plans jump, bodies age to the end of the fold or to the death inside it (`age_body`), then
/// natural deaths are settled. Used for skips longer than `max_catchup_days`.
pub fn rollup(st: &mut WorldState, to: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let ids: Vec<SiteId> = st.sites.keys().collect();
    for id in ids {
        let Some(s) = st.sites.get(id) else { continue };
        if s.lod == Lod::Statistical {
            continue;
        }
        let clock = s.clock(st.epoch);
        let (first, last) = (clock.local(s.daily_done).day.0 + 1, clock.local(to).day.0);
        if to <= s.daily_done || last < first {
            continue;
        }
        let t = clock.day_start(LocalDay(last));
        out.push(SimEvent::Rollup { site: id, from: LocalDay(first), to: LocalDay(last) });
        grow_population(st, id, t);
        if let Some(s) = st.sites.get_mut(id) {
            s.daily_done = t;
        }
    }
    // Bodies age before the deaths are settled, as in `catch_up_timed`: whoever dies inside the fold
    // leaves a body of the age of the death, not of the age before the fold.
    let pids: Vec<PersonId> = st.people.iter().filter(|(_, p)| p.core.alive).map(|(id, _)| id).collect();
    let mut unaged: Vec<String> = Vec::new();
    for &pid in &pids {
        let Some(p) = st.people.get_mut(pid) else { continue };
        unaged.extend(age_body(p, p.cursor.max(to)).err());
    }
    for about in unaged {
        out.extend(st.gap(BODY_AGE_GAP, about));
    }
    out.extend(settle_deaths(st, to));
    for pid in pids {
        let Some(p) = st.people.get_mut(pid) else { continue };
        if !p.core.alive {
            continue;
        }
        p.cursor = p.cursor.max(to);
        let old = p.plan.busy_until;
        if old < to.minute().0 {
            p.plan.busy_until = to.minute().0;
            st.schedule_wake(pid, Some(old));
        }
    }
    out
}

/// Advances the world clock to `until` without scenes (ARCHITECTURE.md 7.2 steps 1-2): NPC turns
/// and daily pipelines interleave at fixed local-day boundaries, so the result does not depend
/// on how the interval is split (w1 6.1).
pub fn advance(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, until: Instant) -> SimResult<Vec<SimEvent>> {
    Ok(advance_timed(st, or, exec, until)?.into_iter().map(|(_, e)| e).collect())
}

/// The instant an event of one advance slice `(from, to]` happened at \[NEW\]: a death at its own
/// time, an action at its start (NPC turns run in time order, so the stamps never go back; the
/// events of what it did follow its `Action`, see `action::run`),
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

/// `advance` with the instant of every event \[NEW\] (requests/we-world.md item 2: events used to
/// be stamped with the end of the call, a whole year in a long skip). Stamps never decrease.
pub fn advance_timed(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, until: Instant) -> SimResult<Vec<(Instant, SimEvent)>> {
    if until < st.now {
        return Err(bad("until", "the clock never moves back"));
    }
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    // Long skips (ARCHITECTURE.md 7.2): everything older than the catch-up horizon is rolled up.
    // The fold ends on a fixed grid of blocks of `max_catchup_days` longest days counted from the
    // epoch, so the fold points do not depend on the call; the folded quantities (economy,
    // population, deaths) are computed so that they do not depend on the split either.
    let longest = st.sites.values().map(|s| i64::from(s.day_min)).max().unwrap_or(1440);
    let block = longest.saturating_mul(i64::from(or.cfg.max_catchup_days));
    let horizon = if block > 0 {
        let origin = st.epoch.origin.minute().0;
        let raw = until.minute().0.saturating_sub(block);
        Instant::at_minute(origin.saturating_add(raw.saturating_sub(origin).div_euclid(block).saturating_mul(block)))
    } else {
        until
    };
    if horizon > st.now {
        let from = st.now;
        let mut carry = from;
        for e in rollup_with(st, or, horizon) {
            carry = stamp(&e, from, horizon, carry);
            out.push((carry, e));
        }
        st.now = horizon;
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
        // Before the deaths of `t` are settled, as in the folds: the dead leave the body of their last day.
        out.extend(statistical_bodies(st, t).into_iter().map(|e| (t, e)));
        out.extend(catch_up_timed(st, or, t));
        out.extend(settle_deaths(st, t).into_iter().map(|e| (t, e)));
        out.extend(drive_patches(st, or, t).into_iter().map(|e| (t, e)));
        st.now = t;
    }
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

/// The ageing of bodies in time nobody lives day by day (life:WB-07): the skipped days of `catch_up` and
/// `rollup`, and the sites of the Statistical tier.
#[cfg(test)]
mod body_age_tests {
    use super::*;
    use crate::tests::{oracles, world};
    use we_core::time::{Span, MINUTES_PER_YEAR};

    fn body(st: &WorldState, pid: PersonId) -> &Body {
        st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body")
    }

    fn age_gaps(ev: &[SimEvent]) -> Vec<String> {
        ev.iter().filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with(BODY_AGE_GAP) => Some(code.clone()),
            _ => None,
        }).collect()
    }

    #[test]
    fn a_child_folded_past_the_end_of_growth_does_not_depend_on_the_split() {
        let or = oracles(false);
        let years = |y: i64| Span::minutes(y * MINUTES_PER_YEAR);
        // The 8-year-old of the shared world, sure to live through the fold.
        let start = || {
            let (mut st, ids) = world(71, &or);
            let core = &mut st.people.get_mut(ids[4]).expect("child").core;
            core.dies = core.born.saturating_add(years(90));
            let born = core.born;
            (st, ids[4], born)
        };
        let (mut one, child, born) = start();
        rollup(&mut one, born.saturating_add(years(47)));
        let (mut two, _, _) = start();
        rollup(&mut two, born.saturating_add(years(20)));
        let grown = body(&two, child).clone();
        assert_eq!(grown.profile.age, 20.0);
        rollup(&mut two, born.saturating_add(years(47)));
        let (a, b) = (body(&one, child), body(&two, child));
        assert_eq!((a.profile.age, b.profile.age), (47.0, 47.0));
        let (ra, rb, rg) = (&a.needs.reserves, &b.needs.reserves, &grown.needs.reserves);
        for (what, one, two, at_20) in [
            ("cm", a.profile.cm, b.profile.cm, grown.profile.cm),
            ("reserves cm", ra.cm, rb.cm, rg.cm),
            ("kg", ra.kg, rb.kg, rg.kg),
            ("kg0", ra.kg0, rb.kg0, rg.kg0),
            ("lean0", ra.lean0_kg, rb.lean0_kg, rg.lean0_kg),
            ("fat", ra.fat_kg, rb.fat_kg, rg.fat_kg),
        ] {
            assert!((one - two).abs() < 1e-9, "{what}: {one} in one fold, {two} in two");
            assert!((one - at_20).abs() < 1e-9, "{what}: growth ended at 20 with {at_20}, now {one}");
        }
    }

    #[test]
    fn a_body_a_fold_cannot_age_is_a_gap() {
        let mut or = oracles(false);
        or.cfg.max_catchup_days = 0;
        // Outside the -1..=1 the physical body accepts: `grow_to` refuses it.
        let start = || {
            let (mut st, ids) = world(72, &or);
            st.people.get_mut(ids[2]).and_then(|p| p.body.as_mut()).expect("body").profile.fitness = 2.0;
            let to = st.now.saturating_add(Span::std_days(30));
            (st, vec![format!("{BODY_AGE_GAP}:{:?}:fitness", ids[2])], to)
        };
        let (mut st, want, to) = start();
        assert_eq!(age_gaps(&rollup(&mut st, to)), want, "rollup");
        let (mut st, want, to) = start();
        assert_eq!(age_gaps(&catch_up(&mut st, &or, to)), want, "the skipped days of a catch-up");
    }

    #[test]
    fn nobody_ages_past_the_death_inside_skipped_days() {
        let mut or = oracles(false);
        or.cfg.max_catchup_days = 0;
        for path in ["catch_up", "rollup"] {
            let (mut st, ids) = world(73, &or);
            let who = ids[2];
            let dies = st.now.saturating_add(Span::std_days(3));
            st.people.get_mut(who).expect("person").core.dies = dies;
            let until = st.now.saturating_add(Span::std_days(30));
            let age0 = body(&st, who).profile.age;
            if path == "rollup" {
                rollup(&mut st, until);
            } else {
                catch_up(&mut st, &or, until);
            }
            let core = &st.people.get(who).expect("person").core;
            assert!(!core.alive, "{path}");
            assert_eq!(core.dies, dies, "{path}");
            let age = body(&st, who).profile.age;
            assert!(age > age0, "{path}: aged up to the death: {age0} -> {age}");
            assert!((age - core.age_years(dies)).abs() < 1e-9, "{path}: {age} vs {} at death", core.age_years(dies));
        }
    }

    #[test]
    fn a_child_who_dies_inside_a_rollup_leaves_the_body_of_its_death_whatever_the_split() {
        let or = oracles(false);
        let years = |y: i64| Span::minutes(y * MINUTES_PER_YEAR);
        // The 8-year-old of the shared world dies at 70; the folds end at the given ages.
        let fold = |ends: &[i64]| {
            let (mut st, ids) = world(74, &or);
            let core = &mut st.people.get_mut(ids[4]).expect("child").core;
            let born = core.born;
            core.dies = born.saturating_add(years(70));
            let cm0 = body(&st, ids[4]).profile.cm;
            for &y in ends {
                rollup(&mut st, born.saturating_add(years(y)));
            }
            assert!(!st.people.get(ids[4]).expect("child").core.alive);
            let b = body(&st, ids[4]);
            assert!(b.profile.cm > cm0, "grew up before the death: {cm0} -> {}", b.profile.cm);
            (b.profile.age, b.profile.cm, b.needs.reserves.kg)
        };
        let (one, two) = (fold(&[100]), fold(&[40, 100]));
        assert_eq!((one.0, two.0), (70.0, 70.0));
        assert!((one.1 - two.1).abs() < 1e-9, "cm: {} in one fold, {} in two", one.1, two.1);
        assert!((one.2 - two.2).abs() < 1e-9, "kg: {} in one fold, {} in two", one.2, two.2);
    }

    /// The shared world with every site in the Statistical tier, as in a far skip.
    fn statistical_world(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
        let (mut st, ids) = world(seed, or);
        let sites: Vec<SiteId> = st.sites.keys().collect();
        for s in sites {
            st.set_site_lod(s, Lod::Statistical).expect("lod");
        }
        (st, ids)
    }

    fn day_start_of(st: &WorldState, pid: PersonId, at: Instant) -> Instant {
        let clock = st.clock_of(pid);
        clock.day_start(clock.local(at).day)
    }

    #[test]
    fn a_far_skip_ages_the_statistical_sites_to_its_last_day() {
        let or = oracles(false);
        // Six years and a part of a day: a fold to the grid, then a tail of one to two blocks of
        // `max_catchup_days` in which no daily pipeline runs.
        let total = 6 * MINUTES_PER_YEAR + 300;
        let skip = |parts: &[i64]| {
            let (mut st, ids) = statistical_world(76, &or);
            let child = ids[4];
            let core = &mut st.people.get_mut(child).expect("child").core;
            core.dies = core.born.saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
            let cm0 = body(&st, child).profile.cm;
            for &m in parts {
                advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, m).expect("advance");
            }
            let want = st.people.get(child).expect("child").core.age_years(day_start_of(&st, child, st.now));
            let b = body(&st, child).clone();
            assert!(want > 13.9, "the child is about 14: {want}");
            assert!((b.profile.age - want).abs() < 1e-9, "profile age {} vs identity age {want}", b.profile.age);
            assert!((b.needs.reserves.age - want).abs() < 1e-9, "reserves age {} vs identity age {want}", b.needs.reserves.age);
            assert!(b.profile.cm > cm0 + 10.0, "grew up: {cm0} -> {}", b.profile.cm);
            b
        };
        let (one, two) = (skip(&[total]), skip(&[1000 * 1440 + 77, total - 1000 * 1440 - 77]));
        assert!((one.profile.cm - two.profile.cm).abs() < 1e-9, "cm: {} in one skip, {} in two", one.profile.cm, two.profile.cm);
        assert!((one.needs.reserves.kg - two.needs.reserves.kg).abs() < 1e-9, "kg: {} in one skip, {} in two", one.needs.reserves.kg, two.needs.reserves.kg);
    }

    #[test]
    fn the_statistical_tier_does_not_depend_on_how_an_advance_is_cut() {
        // Shorter than a block: no fold runs. Exact fingerprints, not a tolerance (ARCHITECTURE.md 7.2).
        let or = oracles(false);
        let total = 60 * 1440;
        // Every site Statistical, or the first one Active beside a Statistical one of another longitude.
        let run = |active: bool, parts: &[i64]| {
            let (mut st, ids) = statistical_world(79, &or);
            if active {
                st.set_site_lod(crate::tests::site_a(), Lod::Active).expect("lod");
            }
            let start = st.now;
            let unfit = ids[5];
            let child = &mut st.people.get_mut(ids[4]).expect("child").core;
            child.dies = child.born.saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
            // A death inside the span cuts the advance too, and a body that refuses its age is a gap.
            st.people.get_mut(ids[2]).expect("person").core.dies = start.saturating_add(Span::minutes(3 * 1440 + 100));
            st.people.get_mut(unfit).and_then(|p| p.body.as_mut()).expect("body").profile.fitness = 2.0;
            let (age0, mut gaps) = (body(&st, ids[4]).profile.age, Vec::new());
            for &m in parts {
                let until = st.now.saturating_add(Span::minutes(m));
                let ev = advance_timed(&mut st, &or, &mut crate::action::NoExecutor, until).expect("advance");
                assert!(ev.windows(2).all(|w| w[0].0 <= w[1].0), "stamps never decrease");
                gaps.extend(ev.into_iter().filter(|(_, e)| !age_gaps(core::slice::from_ref(e)).is_empty()));
            }
            // Told once, at the first day start of the site.
            let clock = st.clock_of(unfit);
            let first_day = clock.day_start(LocalDay(clock.local(start).day.0 + 1));
            assert_eq!(gaps, vec![(first_day, SimEvent::Gap { code: format!("{BODY_AGE_GAP}:{unfit:?}:fitness") })]);
            assert_eq!(st.now, start.saturating_add(Span::minutes(total)));
            assert!(body(&st, ids[4]).profile.age > age0, "the child aged");
            assert!(!st.people.get(ids[2]).expect("person").core.alive);
            let bodies: Vec<Option<Body>> = ids.iter().map(|id| st.people.get(*id).and_then(|p| p.body.clone())).collect();
            (bodies, st.fingerprint().expect("fp"))
        };
        let mut small = vec![977; (total / 977) as usize];
        small.push(total % 977);
        for active in [false, true] {
            let one = run(active, &[total]);
            for parts in [vec![30 * 1440, 30 * 1440], vec![1000, 7777, total - 8777], small.clone()] {
                let cut = run(active, &parts);
                assert_eq!(one.0, cut.0, "bodies, {} calls, active={active}", parts.len());
                assert_eq!(one.1, cut.1, "fingerprint, {} calls, active={active}", parts.len());
            }
        }
    }

    #[test]
    fn the_statistical_tier_ages_to_the_last_day_before_a_death_and_reports_a_refusal() {
        // Shorter than a block: no fold runs, so only the Statistical tier ages anybody.
        let or = oracles(false);
        let (mut st, ids) = statistical_world(77, &or);
        let (who, unfit) = (ids[2], ids[0]);
        let dies = st.now.saturating_add(Span::minutes(3 * 1440 + 100));
        st.people.get_mut(who).expect("person").core.dies = dies;
        st.people.get_mut(unfit).and_then(|p| p.body.as_mut()).expect("body").profile.fitness = 2.0;
        let age0 = body(&st, who).profile.age;
        let ev = advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, 30 * 1440).expect("advance");
        assert_eq!(age_gaps(&ev), vec![format!("{BODY_AGE_GAP}:{unfit:?}:fitness")]);
        let core = &st.people.get(who).expect("person").core;
        assert!(!core.alive);
        let (age, want) = (body(&st, who).profile.age, core.age_years(day_start_of(&st, who, dies)));
        assert!(age > age0, "aged up to the death: {age0} -> {age}");
        assert!((age - want).abs() < 1e-9, "{age} vs {want} on the last day");
    }

    #[test]
    fn a_day_caught_up_later_makes_nobody_younger() {
        let or = oracles(false);
        let (mut st, ids) = world(78, &or);
        let p = st.people.get_mut(ids[4]).expect("child");
        p.core.dies = p.core.born.saturating_add(Span::minutes(90 * MINUTES_PER_YEAR));
        let at = |half_years: i64| p.core.born.saturating_add(Span::minutes(half_years * MINUTES_PER_YEAR / 2));
        let (late, early) = (at(41), at(39));
        age_body(p, late).expect("20.5 years");
        let grown = p.body.clone();
        assert_eq!(grown.as_ref().map(|b| b.profile.age), Some(20.5));
        age_body(p, early).expect("19.5 years");
        assert_eq!(p.body, grown);
    }
}

/// The daily tick of creatures lives by one outside weather sample.
#[cfg(test)]
mod creature_env_tests {
    use super::*;
    use crate::oracles::{WeatherOracle, WeatherSample};
    use crate::state::Creature;
    use crate::tests::{oracles, site_a, world};
    use std::sync::{Arc, Mutex};
    use we_core::id::CreatureId;
    use we_core::time::Span;

    /// Cold rain at every hour; keeps the instants it was asked for.
    #[derive(Default)]
    struct Asked(Mutex<Vec<Instant>>);
    impl WeatherOracle for Asked {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            self.0.lock().expect("asked").push(at);
            Some(WeatherSample { air_c: 4.0, rh: 0.9, wind_m_s: 3.0, cloud: 1.0, precip_mm_h: 2.0, snow_mm_h: 0.0 })
        }
    }

    #[test]
    fn creatures_read_one_weather_sample_and_miss_nothing_of_the_ground() {
        let mut or = oracles(false);
        let (mut st, ids) = world(75, &or);
        let wx = Arc::new(Asked::default());
        or.weather = Some(wx.clone());
        or.cfg.mud_rain_mm = Some(5.0);
        let (from, at) = (st.now, st.now.saturating_add(Span::minutes(60)));
        let ctx = StepCtx { day_min: 1440.0, local_min: 0.0 };
        let start = st.people.get(ids[0]).and_then(|p| p.body.clone()).expect("body");
        let stepped = |env: &BodyEnv| {
            let mut b = start.clone();
            b.step(at.since(from).as_seconds_f64(), env, &BodyAction::default(), &ctx, &or.body, &mut Vec::new());
            b
        };
        // The full outside environment: 6 mm of rain in the hours before made mud.
        let full = crate::sky::outside_body_env(&st, &or, site_a(), at);
        assert_eq!(full.surface, Some(we_contracts::scales::Surface::Mud));
        let want = stepped(&full);
        assert_ne!(want, stepped(&BodyEnv::default()), "the weather reaches the body");

        for n in 0..2 {
            let id = CreatureId(77 + n);
            st.creatures.insert(id, Creature { id, species: None, site: site_a(), alive: true, body: Some(start.clone()), cursor: Some(from) });
        }
        wx.0.lock().expect("asked").clear();
        creatures(&mut st, &or, site_a(), at, &ctx, &mut Vec::new());
        assert_eq!(*wx.0.lock().expect("asked"), vec![at], "one sample for all creatures, none of the hours before");
        for n in 0..2 {
            let c = st.creatures.get(CreatureId(77 + n)).expect("creature");
            assert_eq!(c.body.as_ref(), Some(&want), "the ground changes nothing in the body step");
        }
    }
}
