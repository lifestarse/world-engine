//! The daily pipeline (w1 3.15, 8.6; ARCHITECTURE.md 7.2): a const-ordered list of systems run
//! per site at every local-day boundary, with a persisted cursor (fixes w1 7.5), over every
//! crossed day (7.6), between fixed boundaries (7.3). `advance` is the scene-less clock advance
//! used by tests and by we-world between scenes.
use crate::action::ActExecutor;
use crate::effects::apply_effects;
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::life::{apply_deaths, settle_deaths, settle_deaths_at};
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, Person, WorldState};
use we_body::body::{Body, BodyAction, StepCtx};
use we_checks::{DiceScope, DiceSource};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{Party, WoundSpec};
use we_contracts::scales::WoundKind;
use we_core::id::{ActorId, PersonId, SiteId};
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

/// Adds a wound from an effect to a body, under the id of its source (`WoundSpec.id`) if it has one, else under
/// `next_wound_id`. Kinds without a mechanical wound row (burn, frost)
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
            let id = w.id.unwrap_or_else(|| next_wound_id(body));
            let part = w.part.unwrap_or(we_core::scale::BodyPart::Chest);
            let mut bw =
                we_body::types::Wound::new(id, part, w.kind, w.severity.min(5), 0.0, body.now());
            bw.dirty_water = w.dirty_water;
            let mut sink = Vec::new();
            body.add_wound(bw, &mut sink);
            return true;
        }
    };
    if w.severity == 0 {
        return true;
    }
    let id = w.id.unwrap_or_else(|| next_wound_id(body));
    let cw = we_checks::Wound {
        id,
        part: w.part.unwrap_or(we_core::scale::BodyPart::Chest),
        kind,
        severity: w.severity.min(5),
        bleed_ml_min: w.bleed_ml_min.max(0.0),
        age_s: 0.0,
    };
    let mut sink = Vec::new();
    body.add_check_wound(&cw, &mut sink);
    true
}

/// Contacts per person and illness for the daily exposure (w1 3.15 d): for every living resident
/// with a place, the illnesses of the *other* living residents in that place, counted by carrier.
pub fn illness_contacts(
    st: &WorldState,
    site: SiteId,
) -> std::collections::BTreeMap<PersonId, Vec<(we_body::types::IllnessId, u32)>> {
    use std::collections::BTreeMap;
    let mut at: BTreeMap<we_core::id::PlaceId, Vec<(PersonId, Vec<we_body::types::IllnessId>)>> =
        BTreeMap::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let Some(place) = st.whereabouts.place_of(we_core::id::ActorId::Person(pid)) else {
            continue;
        };
        let ills: Vec<we_body::types::IllnessId> = p
            .body
            .as_ref()
            .map(|b| b.illnesses.iter().map(|i| i.id).collect())
            .unwrap_or_default();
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
/// minutes those verbs took; the rest of the span is rest at 1 MET. Verbs that took longer than the
/// span (a sleep over the boundary) fill it at their own mean. None when nothing reported effort (the
/// body's own resting default applies). Clamped to 0.8..=6 MET.
pub fn mean_met(met_min: i64, cover_min: i64, span_min: f64) -> Option<f64> {
    if met_min <= 0 || !(span_min.is_finite() && span_min > 0.0) {
        return None;
    }
    let (met, cover) = (met_min as f64 / 10.0, cover_min.max(0) as f64);
    let mean = if cover > span_min {
        met / cover
    } else {
        (met + (span_min - cover)) / span_min
    };
    Some(mean.clamp(0.8, 6.0))
}

/// \[NEW\] The mean MET of the next `span_min` minutes of a body, taken out of the effort logged since
/// its last step. The minutes of a verb that runs past the span stay logged for the next step: the
/// body is stepped to the start of a sleep and to every midnight, so a night is lived in parts.
pub fn take_met(ext: &mut crate::state::PlanExt, span_min: f64) -> Option<f64> {
    let (met, cover) = (ext.met_min, ext.met_cover_min);
    let mean = mean_met(met, cover, span_min);
    let lived = if cover as f64 > span_min {
        span_min.max(0.0).round() as i64
    } else {
        cover
    };
    if lived < cover {
        ext.met_min = met - (met as f64 * lived as f64 / cover as f64).round() as i64;
        ext.met_cover_min = cover - lived;
    } else {
        (ext.met_min, ext.met_cover_min) = (0, 0);
    }
    mean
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
pub(crate) fn ration(
    b: &mut Body,
    cfg: &crate::oracles::SimConfig,
    params: &we_body::params::BodyParams,
    minutes: f64,
    met: Option<f64>,
) {
    let r = &b.needs.reserves;
    let minutes = if minutes.is_finite() {
        minutes.max(0.0)
    } else {
        0.0
    };
    let std_days = minutes / we_body::needs::EARTH_DAY_MIN;
    // The per-kg adult figure starves infants and children (their need per kg is 2-3 times
    // higher), so the cap is never below a light activity level of the body's own BMR.
    let cap_kcal = (cfg.offscreen_kcal_per_kg * r.kg).max(r.bmr() * OFFSCREEN_PAL) * std_days;
    let spent = r.spend_kcal(minutes, met.unwrap_or(1.0), 0.0);
    let kcal = spent.min(cap_kcal) - r.store_kcal - r.gut_kcal;
    let ml = (cfg.offscreen_ml_per_kg * r.kg).max(r.water_norm_ml_day) * std_days + r.water_def_ml
        - r.gut_ml;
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
pub(crate) fn step_sheltered(
    b: &mut Body,
    slices: &[crate::sky::RoomSlice],
    day_env: &BodyEnv,
    from: Instant,
    to: Instant,
    met: Option<f64>,
    ctx: &StepCtx,
    params: &we_body::params::BodyParams,
    sink: &mut Vec<we_body::types::BodyEvent>,
) {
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
            b.clothing.clo =
                crate::sky::dress_clo(air, met.unwrap_or(1.0), env.wind_m_s.unwrap_or(0.0));
            b.clothing.worn = b.clothing.clo > 0.0;
        }
        let act = BodyAction {
            met,
            ..BodyAction::default()
        };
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
pub fn livable(
    or: &WorldOracles,
    lat: f64,
    lon: f64,
    day_min: u32,
    from: Instant,
    days: u32,
) -> Option<bool> {
    let wx = or.weather.as_ref()?;
    let day_min = day_min.max(1);
    let ctx = StepCtx {
        day_min: f64::from(day_min),
        local_min: 0.0,
    };
    let seed = we_core::id::WorldSeed(0);
    let mut people = Vec::new();
    for (i, age) in LIVABLE_AGES_Y.into_iter().enumerate() {
        let pid = PersonId(i as u64);
        let sex = if i % 2 == 0 {
            we_contracts::scales::Sex::Male
        } else {
            we_contracts::scales::Sex::Female
        };
        let prof = we_body::profile::make_profile(
            seed,
            pid,
            age,
            Some(sex),
            None,
            false,
            &we_body::profile::PopulationParams::default(),
            &[],
            &or.body,
        )
        .ok()?;
        people.push(
            Body::new(
                we_core::id::ActorId::Person(pid),
                seed,
                prof,
                from,
                &ctx,
                &or.body,
            )
            .ok()?,
        );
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
    p.body
        .as_ref()
        .is_some_and(|b| !b.wounds.is_empty() || !b.illnesses.is_empty())
}

/// The body clocks of the residents of a site who are `skipped` jump to `at`: they were fed, watered and
/// slept, and their bodies are as they were.
fn rest_bodies(
    st: &mut WorldState,
    site: SiteId,
    at: Instant,
    skipped: impl Fn(&crate::state::Person) -> bool,
) {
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
fn unwell_days<'a>(
    st: &'a WorldState,
    after: Instant,
    until: impl Fn(SiteId) -> Option<Instant> + 'a,
) -> impl Iterator<Item = (Instant, SiteId, LocalDay)> + 'a {
    st.people
        .values()
        .filter(|p| p.core.alive && p.scene_held.is_none() && is_unwell(p))
        .filter_map(move |p| {
            let site = p.core.site;
            let end = until(site)?;
            let s = st.sites.get(site)?;
            let (day, t) = s
                .clock(st.epoch)
                .days_between(after.max(s.daily_done).max(p.cursor), end)
                .next()?;
            (p.core.dies > t).then_some((t, site, day))
        })
}

/// \[NEW\] The hurt and the ill of a site live the day that ends at the local midnight `at` in their bodies,
/// like on a folded day (`bodies`); nothing happens when nobody has a day to live there. The natural deaths
/// up to `at` go first, so nobody dies of a wound after the end of the life span. The cursor of the site stays.
fn unwell_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    if !st.people.values().any(|p| {
        p.core.alive
            && p.core.site == site
            && p.scene_held.is_none()
            && is_unwell(p)
            && p.cursor < at
            && p.core.dies > at
    }) {
        return Vec::new();
    }
    let mut out = settle_off_screen(st, site, at);
    let mut ev = Vec::new();
    bodies(st, or, site, at, DayMode::Folded, &mut ev);
    out.extend(ev.into_iter().map(|e| (at, e)));
    out
}

/// Gap code of a body that carries a wound outside the wound schema \[NEW\] (w1 3.15 c,
/// requests:REQ-SIM-29): the wound neither bleeds nor heals, and the world says so.
pub const WOUND_ROW_GAP: &str = "sim.body.wound_row";
/// Gap code of a body that could not be aged to the identity age \[NEW\] (life:WB-07).
const BODY_AGE_GAP: &str = "sim.body.age";

/// The air a site's people live in over the day (`day_min` minutes) that ends at an instant.
struct Dwelling {
    /// The day's mean room.
    env: BodyEnv,
    slices: Vec<crate::sky::RoomSlice>,
    ctx: StepCtx,
    /// The day is simulated act by act (the site is Active or Scene).
    active: bool,
    /// One day before the instant.
    since: Instant,
    /// Midnight before the instant: the start of its local day. For a midnight it is that of the day
    /// that ends there (`since`).
    midnight: Instant,
}

/// \[NEW\] Minutes. What is left of a sleep below this is the rounding of the body's clock: the sleep is over.
const SLEEP_ROUNDING_MIN: f64 = 1e-3;

/// \[NEW\] Days between two rehearsals of the facts of one's own daily life.
pub const OWN_LIFE_REHEARSE_DAYS: i64 = 30;

/// Days of living costs sampled per resident for the part of a fold beyond `ROLLUP_EXACT_DAYS` \[NEW\]:
/// one week. What falls due by the month is not sampled (`sampled_economy`).
pub const ROLLUP_SAMPLE_DAYS: u32 = 7;
/// Folded days that run day by day (`folded_day`) \[NEW\]: ten years. Within this span a rollup moves the
/// same money as the full pipeline and has its talks, weather and hazards, so none of them depends on
/// where an advance is split; only in folds longer than this the living costs are sampled and scaled.
pub const ROLLUP_EXACT_DAYS: u32 = 3660;
/// Yearly population growth of a settlement \[NEW\] \[unverified\]: 0.1 % (pre-modern long-run
/// growth was about 0.04-0.1 % a year). It holds within a year, and over years nobody has counted.
pub const POP_GROWTH_PER_YEAR: f64 = 0.001;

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

/// The world's sky as seen from a site, for a wild patch (s10 4.7): sun and outdoor light from
/// the planet model and the weather oracle; None where either is missing.
pub struct SiteSky<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    pub site: SiteId,
}

#[cfg(test)]
mod unreadable_skills_tests;

#[cfg(test)]
mod wound_id_tests {
    use super::*;

    /// Review pass 1: a wound from an effect takes neither the id of a wound still open (it would
    /// replace that row) nor the id of a healed one (it would replay its healing dice), whichever
    /// branch of `wound_body` adds it.
    #[test]
    fn a_new_wound_repeats_no_id_of_an_open_or_healed_one() {
        let or = WorldOracles::bare();
        let ctx = StepCtx {
            day_min: 1440.0,
            local_min: 0.0,
        };
        let (seed, pid) = (we_core::id::WorldSeed(5), PersonId(1));
        let sex = Some(we_contracts::scales::Sex::Male);
        let prof = we_body::profile::make_profile(
            seed,
            pid,
            30.0,
            sex,
            None,
            false,
            &we_body::profile::PopulationParams::default(),
            &[],
            &or.body,
        )
        .expect("profile");
        let fresh = Body::new(
            we_core::id::ActorId::Person(pid),
            seed,
            prof,
            Instant::at_minute(0),
            &ctx,
            &or.body,
        )
        .expect("body");
        for kind in [
            WoundKind::Burn,
            WoundKind::Frost,
            WoundKind::Crush,
            WoundKind::Cut,
        ] {
            let spec = WoundSpec {
                id: None,
                part: Some(we_core::scale::BodyPart::LeftArm),
                kind,
                severity: 2,
                bleed_ml_min: 0.0,
                dirty_water: false,
            };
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
                b.step(
                    3600.0,
                    &BodyEnv::default(),
                    &BodyAction::default(),
                    &ctx,
                    &or.body,
                    &mut Vec::new(),
                );
                let open: Vec<_> = b.wounds.iter().map(|w| w.id).collect();
                let left: Vec<_> = old
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !healed.contains(i))
                    .map(|(_, id)| *id)
                    .collect();
                assert_eq!(open, left, "{kind:?}, healed {healed:?}");
                assert!(wound_body(&mut b, &spec));
                let now: Vec<_> = b.wounds.iter().map(|w| w.id).collect();
                assert_eq!(
                    now.len(),
                    open.len() + 1,
                    "{kind:?}, healed {healed:?}: an open wound was replaced"
                );
                assert_eq!(now[..open.len()], open[..], "{kind:?}, healed {healed:?}");
                assert!(
                    !old.contains(&now[open.len()]),
                    "{kind:?}, healed {healed:?}: {now:?} repeats one of {old:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod off_screen_clock_tests;

#[cfg(test)]
mod fold_tests;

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
        or.weather = Some(Arc::new(Const(WeatherSample {
            air_c,
            rh,
            wind_m_s: 3.0,
            cloud: 0.5,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        })));
        or
    }

    #[test]
    fn housed_and_fed_people_live_in_mild_and_cold_weather_but_not_in_wet_heat() {
        let from = Instant::at_minute(5_000_000);
        // The adult and the child of the reference household live through two months: the
        // ration covers a small child's need too (the per-kg adult figure alone starved children).
        assert_eq!(
            livable(&world(16.0, 0.6), 45.0, 10.0, 1440, from, 60),
            Some(true)
        );
        // A hearth and winter clothes carry people through hard frost.
        assert_eq!(
            livable(&world(-25.0, 0.7), 60.0, 10.0, 1440, from, 60),
            Some(true)
        );
        // Dry heat is survivable in the shade with water.
        assert_eq!(
            livable(&world(34.0, 0.2), 20.0, 10.0, 1440, from, 30),
            Some(true)
        );
        // A wet-bulb temperature above the skin's is not (Sherwood & Huber 2010, PNAS 107:9552).
        assert_eq!(
            livable(&world(40.0, 0.9), 10.0, 10.0, 1440, from, 30),
            Some(false)
        );
        // Unknown weather is unknown, not livable by default.
        assert_eq!(
            livable(&WorldOracles::bare(), 0.0, 0.0, 1440, from, 5),
            None
        );
    }
}

/// The ageing of bodies in time nobody lives day by day (life:WB-07): the skipped days of `catch_up`, the fold
/// of an advance, and the sites of the Statistical tier.
#[cfg(test)]
mod body_age_tests;

/// The daily tick of creatures lives by one outside weather sample.
#[cfg(test)]
mod creature_env_tests;

#[cfg(test)]
mod body_clock_tests;

#[cfg(test)]
mod hazard_stand_tests;

mod economy;
pub use economy::*;

mod run_as;
pub use run_as::*;

mod drive_patches;
pub use drive_patches::*;
