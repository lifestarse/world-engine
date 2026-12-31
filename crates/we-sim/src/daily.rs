//! The daily pipeline (w1 3.15, 8.6; ARCHITECTURE.md 7.2): a const-ordered list of systems run
//! per site at every local-day boundary, with a persisted cursor (fixes w1 7.5), over every
//! crossed day (7.6), between fixed boundaries (7.3). `advance` is the scene-less clock advance
//! used by tests and by we-world between scenes.
use crate::action::ActExecutor;
use crate::clothes::{dress_from, Skin, Wardrobe};
use crate::effects::apply_effects;
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::life::{apply_deaths, apply_deaths_at, settle_deaths, settle_deaths_at, PersonKind};
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, Person, WorldState};
use std::collections::{BTreeMap, BTreeSet};
use we_body::body::{Body, BodyAction, StepCtx};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{FoodAt, Party, WoundSpec};
use we_contracts::lump::{Grain, Sink, Stuff};
use we_contracts::scales::WoundKind;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::sched::Lod;
use we_core::time::{DayClock, Instant, LocalDay, Span, MINUTES_PER_YEAR};

/// One system of the daily pipeline.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DailySystem {
    Arrivals,
    /// \[NEW\] The stall is filled and the households eat: the meals of the hours nobody acted out.
    Table,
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
    /// \[NEW\] births, marriages, coming of age and birthdays of the day (`vital::vital_day`).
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
    /// Only the courses already open in the bodies go on (the steps of a Statistical site): nobody falls ill anew, and the
    /// healthy skip the day. Only `bodies` ever gets it.
    Course,
}

/// The fixed order (w1 8.6). The table stands before the bodies: the meals of a day are in the body of that day. The
/// economy stands after them: the dead neither work nor shop. Both stand before the hazards: a day is paid at the
/// prices known when it began, as on screen.
pub const DAILY_PIPELINE: [DailySystem; 16] = [
    DailySystem::Arrivals,
    DailySystem::Table,
    DailySystem::Bodies,
    DailySystem::Economy,
    DailySystem::Knowledge,
    DailySystem::TiesDecay,
    DailySystem::Hazards,
    DailySystem::Obligations,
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
    // The checks know a crush only as a blunt blow; the body keeps what it is.
    let mut bw = we_body::types::Wound::from_check(&cw, body.now());
    bw.kind = w.kind;
    let mut sink = Vec::new();
    body.add_wound(bw, &mut sink);
    true
}

/// \[NEW\] So long under one roof with an ill man in a day is one whole contact of the daily exposure, as a share of the
/// day \[unverified\]: the night of who shares a room.
const CONTACT_DAY_SHARE: f64 = 1.0 / 3.0;

/// Contacts per person and illness for the daily exposure (w1 3.15 d) over `from` to `to`: for every living resident,
/// also who is in a scene, the ill residents who were where he was, each by the time they were there together
/// (`CONTACT_DAY_SHARE`), as their trails tell it.
pub fn illness_contacts(
    st: &WorldState,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> BTreeMap<PersonId, Vec<(we_body::types::IllnessId, f64)>> {
    let mut out = BTreeMap::new();
    let here: Vec<PersonId> = st.residents(site);
    let ills = |pid: PersonId| -> BTreeSet<we_body::types::IllnessId> {
        let b = st.people.get(pid).and_then(|p| p.body.as_ref());
        b.into_iter()
            .flat_map(|b| b.illnesses.iter().map(|i| i.id))
            .collect()
    };
    let carriers: Vec<(PersonId, BTreeSet<we_body::types::IllnessId>)> = here
        .iter()
        .map(|p| (*p, ills(*p)))
        .filter(|(_, i)| !i.is_empty())
        .collect();
    let whole = to.since(from).as_seconds_f64() * CONTACT_DAY_SHARE;
    if carriers.is_empty() || whole <= 0.0 {
        return out;
    }
    let stays = |pid: PersonId| -> Vec<(we_core::id::PlaceId, Instant, Instant)> {
        let who = ActorId::Person(pid);
        let mut cuts = vec![from];
        cuts.extend(st.whereabouts.moves_between(who, from, to));
        cuts.push(to);
        cuts.windows(2)
            .filter_map(|w| match st.whereabouts.spot_at(who, w[0]) {
                Some(we_space::whereabouts::Spot::At(place)) => Some((place, w[0], w[1])),
                _ => None,
            })
            .collect()
    };
    let theirs: Vec<_> = carriers.iter().map(|(p, i)| (*p, i, stays(*p))).collect();
    for me in here {
        let mine = stays(me);
        let mut n: BTreeMap<we_body::types::IllnessId, f64> = BTreeMap::new();
        for (_, ills, stays) in theirs.iter().filter(|(p, _, _)| *p != me) {
            let together: f64 = mine
                .iter()
                .flat_map(|a| stays.iter().map(move |b| (a, b)))
                .filter(|(a, b)| a.0 == b.0)
                .map(|(a, b)| a.2.min(b.2).since(a.1.max(b.1)).as_seconds_f64().max(0.0))
                .sum();
            if together > 0.0 {
                for i in ills.iter() {
                    *n.entry(*i).or_default() += (together / whole).min(1.0);
                }
            }
        }
        if !n.is_empty() {
            out.insert(me, n.into_iter().collect());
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

/// Standard days in a span of world minutes; 0 for a span that is no number.
fn std_days(minutes: f64) -> f64 {
    let minutes = if minutes.is_finite() {
        minutes.max(0.0)
    } else {
        0.0
    };
    minutes / we_body::needs::EARTH_DAY_MIN
}

/// \[NEW\] The energy a body wants to eat for an off-screen span of `minutes` world minutes (w1 3.15 e), kcal. It brings
/// the body's short-term store up to what the body spends over the span (we-body `spend_kcal`:
/// BMR per *standard* day plus the effort of the mean MET `met` and what a pregnant or nursing woman needs
/// besides), never more than the reference
/// ration per kg (or `OFFSCREEN_PAL` x BMR for small bodies) per standard day; what is already in
/// the store or in the gut (the day's tracked meals) counts against it, and a debt in the store is
/// paid back. The estimate does not know when the body will sleep (MET 1), so it is an upper bound;
/// counting the store closes the loop, and an overestimate is eaten the next day instead of being
/// laid down as fat.
/// (Integration v2, life:WB-01: the ration used to be a fixed norm per *local* day on top of the
/// store, so on a 1130-minute day everybody was fed about 850 kcal a day too much and gained fat
/// without limit.) What he gets is another matter: that comes out of a larder (`larder::serve`).
pub(crate) fn want_kcal(
    b: &Body,
    cfg: &crate::oracles::SimConfig,
    minutes: f64,
    met: Option<f64>,
) -> f64 {
    let r = &b.needs.reserves;
    // What the cold took of him lately it will take again.
    let extra = b.besides_kcal_day(minutes) + r.cold_kcal_day;
    let days = std_days(minutes);
    // The per-kg adult figure starves infants and children (their need per kg is 2-3 times
    // higher), so the cap is never below a light activity level of the body's own BMR.
    let cap_kcal = ((cfg.offscreen_kcal_per_kg * r.kg).max(r.bmr() * OFFSCREEN_PAL) + extra) * days;
    let spent = r.spend_kcal(
        days * we_body::needs::EARTH_DAY_MIN,
        met.unwrap_or(1.0),
        extra,
    );
    (spent.min(cap_kcal) - r.store_kcal - r.gut_kcal).max(0.0)
}

/// \[NEW\] The water of an off-screen span, free at the place: the reference per kg (never less than the body's
/// own norm) per standard day, less what is in the gut, plus the deficit. `eaten_ml` came with the food just eaten
/// and is part of it. `foul`: the local day on which this water is foul (`illness::water_fouled`).
/// Returns the illness caught by drinking it.
pub(crate) fn drink_ration(
    b: &mut Body,
    cfg: &crate::oracles::SimConfig,
    params: &we_body::params::BodyParams,
    minutes: f64,
    eaten_ml: f64,
    foul: Option<i64>,
    day_min: f64,
) -> Option<we_body::types::IllnessId> {
    let r = &b.needs.reserves;
    // The gut as it was before the food.
    let gut = r.gut_ml - eaten_ml;
    let due = (cfg.offscreen_ml_per_kg * r.kg).max(r.water_norm_ml_day) * std_days(minutes)
        + r.water_def_ml
        - gut;
    let ml = due - eaten_ml;
    if ml > 0.0 {
        b.drink_on(ml, false, foul, day_min, params)
    } else {
        None
    }
}

/// Food without a limit and water of an off-screen span, one after the other (`want_kcal`, `drink_ration`), for a body
/// that stands in no world: `lived_days` asks with it how a kind fares in a climate, so no larder and no book knows the
/// food. Who lives in the world eats through `pipeline::sit_down`.
pub(crate) fn ration(
    b: &mut Body,
    cfg: &crate::oracles::SimConfig,
    params: &we_body::params::BodyParams,
    minutes: f64,
    met: Option<f64>,
    foul: Option<i64>,
    day_min: f64,
) -> Option<we_body::types::IllnessId> {
    let meal = we_body::book::Meal::cooked(want_kcal(b, cfg, minutes, met));
    b.eat_meal(meal);
    drink_ration(b, cfg, params, minutes, meal.water_ml, foul, day_min)
}

/// \[NEW\] \[unverified\] The heaviest effort work put off to a cooler hour is done at, MET.
const CATCH_UP_MET: f64 = 6.0;
/// \[NEW\] The core at which a place is asked whether a body holds out there, C: the vessels of the skin are wide open
/// then (`thermal::tissue_r`), and it is well below the first harm.
const STRAIN_CORE_C: f64 = 37.5;
/// \[NEW\] Halvings of the search for the effort an hour can bear.
const EFFORT_HALVINGS: u32 = 5;

/// \[NEW\] A piece of a day at one place: where he is, where he may go instead, and the effort he lives it at.
struct Lap<'a> {
    from: Instant,
    to: Instant,
    env: &'a BodyEnv,
    /// The shade out of doors, or the camp of who walks a road.
    other: Option<&'a BodyEnv>,
    /// He is under way: only rest takes him to `other`.
    walks: bool,
    asleep: bool,
    met: Option<f64>,
}

/// \[NEW\] What an hour in `env` at `met` asks of a body, by its own heat balance (`thermal::step_thermal`): how far a
/// core of `STRAIN_CORE_C` still rises in one chunk of it, and the sweat, ml. A rise above 0 = more sweat is needed than
/// can evaporate. Dressed as `step_sheltered` dresses him. A fever is left out: it moves the balance by its own degrees.
fn strain(
    b: &Body,
    has: &Wardrobe,
    env: &BodyEnv,
    met: Option<f64>,
    asleep: bool,
    params: &we_body::params::BodyParams,
) -> (f64, f64) {
    use we_body::thermal::{step_thermal, ThermalIn, ThermalState, CHUNK_S};
    let skin = Skin::of(b, env);
    let mut clothes = b.clothing.clone();
    dress_from(&mut clothes, has, env, met, &skin, asleep);
    let mut state = ThermalState {
        core_c: STRAIN_CORE_C,
        ..ThermalState::default()
    };
    let inp = ThermalIn {
        in_water: false,
        water_share: 0.0,
        air_c: env.air_c,
        water_c: None,
        wind: env.wind_m_s.unwrap_or(0.0),
        rh: env.rh,
        heat_w_m2: env.heat_w_m2.unwrap_or(0.0),
        met: met.unwrap_or(1.0),
        own_w_m2: Some(b.heat_w_m2(met.unwrap_or(1.0))),
        extra_heat_w: 0.0,
        t_set: 37.0,
        heat_loss: 1.0,
        endurance: 1.0,
        p_rel: crate::sky::p_rel_of(env),
        shift_c: skin.shift_c,
        shell: skin.shell,
    };
    let out = step_thermal(&mut state, &mut clothes, &b.phys, CHUNK_S, &inp, params);
    ((state.core_c - STRAIN_CORE_C).max(0.0), out.sweat_ml)
}

/// \[NEW\] Shivering makes up for so much missing clothing for hours, clo \[unverified\].
const SHIVER_CLO: f64 = 0.5;

/// \[NEW\] Nobody sits out a deadly hour at work. For each lap: he goes to the cooler of the two places; where the sweat
/// his effort needs is more than can evaporate, he rests there, and the effort taken from it is laid on the coolest
/// waking laps that can bear it, none over `CATCH_UP_MET`. Nobody freezes at it either: where all he `has` on is too thin
/// for the cold he goes to the other place, if it is warmer there. Returns the share of the effort that fits nowhere.
fn plan_laps(
    b: &Body,
    has: &Wardrobe,
    laps: &mut [Lap<'_>],
    met: Option<f64>,
    params: &we_body::params::BodyParams,
) -> f64 {
    let settle = |lap: &mut Lap<'_>, met: Option<f64>, may_go: bool| {
        let feels = |env: &BodyEnv| strain(b, has, env, met, lap.asleep, params);
        let lacks =
            |env: &BodyEnv| crate::clothes::lacks(has, env, met, &Skin::of(b, env), lap.asleep);
        let here = feels(lap.env);
        let Some(o) = lap.other.filter(|_| may_go) else {
            return here;
        };
        let cold = lacks(lap.env);
        let goes = if cold > SHIVER_CLO {
            lacks(o) < cold
        } else {
            // Who does not sweat stays where he is.
            here != (0.0, 0.0) && lacks(o) <= SHIVER_CLO && feels(o) < here
        };
        if !goes {
            return here;
        }
        let there = feels(o);
        lap.env = o;
        there
    };
    let minutes = |lap: &Lap<'_>| lap.to.since(lap.from).as_seconds_f64() / 60.0;
    let above = (met.unwrap_or(1.0) - 1.0).max(0.0);
    let (mut whole, mut owed) = (0.0, 0.0);
    // Laps that could take more, by the sweat they cost already.
    let mut cool: Vec<(f64, usize)> = Vec::new();
    for (i, lap) in laps.iter_mut().enumerate() {
        // A sleeper lies at rest, whatever the day was.
        let works = !lap.asleep && above > 0.0;
        if !works {
            let (rest, may_go) = (lap.met, !lap.walks || lap.asleep);
            settle(lap, rest, may_go);
            continue;
        }
        whole += above * minutes(lap);
        let may_go = !lap.walks;
        let (rise, sweat) = settle(lap, met, may_go);
        if rise > 0.0 {
            lap.met = Some(1.0);
            settle(lap, Some(1.0), true);
            owed += above * minutes(lap);
        } else {
            cool.push((sweat, i));
        }
    }
    if owed <= 0.0 {
        return 0.0;
    }
    cool.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, i) in cool {
        let lap = &mut laps[i];
        let long = minutes(lap);
        if owed <= 0.0 || long <= 0.0 {
            break;
        }
        let least = 1.0 + above;
        let most = (least + owed / long).min(CATCH_UP_MET);
        if most <= least {
            break;
        }
        let bears = |m: f64| strain(b, has, lap.env, Some(m), lap.asleep, params).0 <= 0.0;
        let m = if bears(most) {
            most
        } else {
            let (mut low, mut high) = (least, most);
            for _ in 0..EFFORT_HALVINGS {
                let mid = (low + high) / 2.0;
                if bears(mid) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            low
        };
        lap.met = Some(m);
        owed -= (m - least) * long;
    }
    (owed / whole).clamp(0.0, 1.0)
}

/// \[NEW\] Steps a body from `from` to `to` in and around its dwelling (w1 7.3: weather in slices of at most
/// an hour): through the slices of the day (`sky::shelter_slices`), in the cooler of the room and the shade and at the
/// effort the heat allows (`plan_laps`), dressed out of what he `has` for the air of each
/// slice as he feels it (`PopulationParams::shift_at` of his species); a span before the first slice (a cursor left behind) is lived in the day's mean room
/// `day_env`, and so is the whole span when the day has no slices.
/// What is in the gut at `from` is the span's intake (the day's meals and drinks, which the body
/// takes to arrive evenly over a step): it is released to the gut slice by slice in proportion to
/// the time, so slicing the day does not move the whole day's food into the first hour (where it
/// would overflow the short-term store into fat).
/// `water`: it is free at the place, and he drinks in every slice what he feels missing (`Reserves::drink_over_ml`), in the
/// night too when the thirst wakes him; its germs were met by the drink of the day (`drink_ration`: all drinks of a day are one roll).
/// Returns the share of the effort above rest that the heat did not let him do.
#[allow(clippy::too_many_arguments)]
pub(crate) fn step_sheltered<'e>(
    b: &mut Body,
    has: &Wardrobe,
    slices: &'e [crate::sky::RoomSlice],
    day_env: &'e BodyEnv,
    from: Instant,
    to: Instant,
    met: Option<f64>,
    water: bool,
    ctx: &StepCtx,
    params: &we_body::params::BodyParams,
    sink: &mut Vec<we_body::types::BodyEvent>,
) -> f64 {
    let span = to.since(from).as_seconds_f64();
    if span <= 0.0 {
        return 0.0;
    }
    let (now, up) = (
        b.now_min(),
        if b.asleep() {
            b.needs.sleep.until
        } else {
            f64::NEG_INFINITY
        },
    );
    let mut laps: Vec<Lap<'e>> = Vec::with_capacity(slices.len() + 2);
    let mut lay = |a: Instant, z: Instant, slice: Option<&'e crate::sky::RoomSlice>| {
        if z <= a {
            return;
        }
        let asleep = now + a.since(from).as_seconds_f64() / 60.0 < up - SLEEP_ROUNDING_MIN;
        laps.push(Lap {
            from: a,
            to: z,
            env: slice.map_or(day_env, |s| &s.env),
            other: slice.and_then(|s| s.other.as_ref()),
            walks: slice.is_some_and(|s| s.walks),
            asleep,
            met: if asleep { Some(1.0) } else { met },
        });
    };
    let mut reached = slices.first().map_or(to, |s| s.from.max(from).min(to));
    lay(from, reached, None);
    for s in slices {
        let (a, z) = (s.from.max(from), s.to.min(to));
        lay(a, z, Some(s));
        reached = reached.max(z);
    }
    // A span past the last slice is lived in the day's mean room.
    lay(reached, to, None);
    let undone = plan_laps(b, has, &mut laps, met, params);

    let r = &mut b.needs.reserves;
    let (gut_kcal0, gut_ml0) = (r.gut_kcal.max(0.0), r.gut_ml.max(0.0));
    let gut_dry0 = r.gut_dry_kg.max(0.0);
    r.gut_kcal -= gut_kcal0;
    r.gut_ml -= gut_ml0;
    r.gut_dry_kg -= gut_dry0;
    // Intake not yet released to the gut.
    let mut held = (gut_kcal0, gut_ml0);
    let mut held_dry = gut_dry0;
    for lap in &laps {
        if !b.vit.alive {
            break;
        }
        let left = (to.since(lap.to).as_seconds_f64() / span).clamp(0.0, 1.0);
        let (k, ml) = (gut_kcal0 * left, (gut_ml0 * left).min(held.1));
        let r = &mut b.needs.reserves;
        r.gut_kcal += held.0 - k;
        r.gut_ml += held.1 - ml;
        r.gut_dry_kg += held_dry - gut_dry0 * left;
        held = (k, ml);
        held_dry = gut_dry0 * left;
        let dt = lap.to.since(lap.from).as_seconds_f64();
        if water && b.vit.conscious() {
            // First of the water that is his for the day, then more.
            let r = &b.needs.reserves;
            let missing = r.drink_over_ml(dt / 60.0, b.asleep(), params);
            let own = missing.min(held.1);
            held.1 -= own;
            b.needs.reserves.gut_ml += own;
            if missing > own {
                b.drink(missing - own, false, false, params);
            }
        }
        let skin = Skin::of(b, lap.env);
        dress_from(&mut b.clothing, has, lap.env, lap.met, &skin, lap.asleep);
        let act = BodyAction {
            met: lap.met,
            ..BodyAction::default()
        };
        b.step(dt, lap.env, &act, ctx, params, sink);
    }
    // Whatever was not released (a death on the way) stays in the gut.
    b.needs.reserves.gut_kcal += held.0;
    b.needs.reserves.gut_ml += held.1;
    b.needs.reserves.gut_dry_kg += held_dry;
    undone
}

/// Ages of the reference bodies of `lived_days`, in years of a human body \[NEW\]: an adult and a small child.
pub const LIVABLE_AGES_Y: [f64; 2] = [30.0, 2.0];

/// \[NEW\] How long people of a kind can live at a point: reference bodies (an adult and a small child),
/// housed, dressed, fed and watered as the daily body tick does it, with clothes enough and wood for the part `wood` of the
/// warmth they want (`livable::wood_share`), live through up to `days`
/// local days of length `day` of the point's weather from `from`. Some(days) = both live through all of them, less =
/// the full days lived before the first died. None when the weather is unknown or a body
/// cannot be made. Genesis uses it so that the first home is not a place where the body model
/// kills everybody in the first hot or cold season. It asks for the climate, not for the well: the water is clean.
pub fn lived_days(
    or: &WorldOracles,
    kind: &PersonKind,
    lat: f64,
    lon: f64,
    day: Span,
    from: Instant,
    days: u32,
    wood: f64,
) -> Option<u32> {
    or.weather.as_ref()?;
    let day_min = day.as_seconds_f64() / 60.0;
    let ctx = StepCtx {
        day_min,
        local_min: 0.0,
    };
    let seed = we_core::id::WorldSeed(0);
    let pop = kind.body_of_kind();
    let mut people = Vec::new();
    for (i, age) in LIVABLE_AGES_Y.into_iter().enumerate() {
        let pid = PersonId(i as u64);
        let sex = kind.body_sex(if i % 2 == 0 {
            we_contracts::scales::Sex::Male
        } else {
            we_contracts::scales::Sex::Female
        });
        let prof = we_body::profile::make_profile(
            seed,
            pid,
            age,
            Some(sex),
            None,
            false,
            &pop,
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
    let has = Wardrobe::whole();
    let warm = crate::sky::RoomWarmth {
        wood,
        ..kind.warmth()
    };
    for lived in 0..days {
        let at = from.saturating_add(day * (i64::from(lived) + 1));
        let start = at.saturating_add(-day);
        let env = crate::sky::shelter_at(or, lat, lon, day, at, warm)?;
        let slices = crate::sky::shelter_slices(or, lat, lon, day, start, at, warm)?;
        for b in &mut people {
            let mut sink = Vec::new();
            ration(b, &or.cfg, &or.body, day_min, None, None, day_min);
            b.fall_asleep(None, None, &ctx, &mut sink);
            step_sheltered(
                b, &has, &slices, &env, start, at, None, true, &ctx, &or.body, &mut sink,
            );
            // Who faints, or has a wound of the frost, dies of it when nobody nurses him.
            if !b.vit.alive || b.vit.loc_cause.is_some() || !b.wounds.is_empty() {
                return Some(lived);
            }
        }
    }
    Some(days)
}

/// Whether something runs its course in the body of a person: a wound, an illness, a poisoning, alcohol, a dose or
/// a faint.
pub(crate) fn is_unwell(p: &Person, or: &WorldOracles) -> bool {
    p.body.as_ref().is_some_and(|b| b.course_open(&or.body))
}

/// \[NEW\] Whether a body owes more energy than a standard day at rest spends: it has starved and is not over it.
fn is_famished(p: &Person) -> bool {
    p.body
        .as_ref()
        .is_some_and(|b| b.needs.reserves.store_kcal < -b.needs.reserves.bmr())
}

/// \[NEW\] Who lives a folded or a skipped day in the body: the hurt, the ill and the starved.
pub(crate) fn lives_day(p: &Person, or: &WorldOracles) -> bool {
    is_unwell(p, or) || is_famished(p) || p.ext.off.short > 0
}

/// \[NEW\] The body clock of a person who was fed, watered and slept up to `at` jumps there. The body is as it was, but
/// for what runs on in a rested one (`Body::pass_rested`).
pub(crate) fn rest_one(p: &mut Person, at: Instant) {
    if at <= p.cursor {
        return;
    }
    let minutes = at.since(p.cursor).as_seconds_f64() / 60.0;
    if let Some(b) = p.body.as_mut() {
        b.pass_rested(minutes);
    }
    p.cursor = at;
}

/// \[NEW\] Energy a body at rest spends from its cursor up to `at` and nobody has put on its table yet, kcal.
fn unbooked_kcal(p: &Person, at: Instant) -> f64 {
    let minutes = at.since(p.cursor).as_seconds_f64() / 60.0;
    let spent = p.body.as_ref().map_or(0.0, |b| {
        let besides = b.besides_kcal_day(minutes);
        b.needs.reserves.spend_kcal(minutes, 1.0, besides)
    });
    (spent - f64::from(p.ext.off.kcal)).max(0.0)
}

/// \[NEW\] Who dies of age in a Statistical site ate up to his death at `at`, out of the fields of the country: it is
/// booked wherever the death is settled, at the end of a slice as at a midnight of a fold.
pub(crate) fn eat_to_the_end(st: &mut WorldState, who: PersonId, at: Instant) {
    let Some(p) = st.people.get(who) else { return };
    let site = p.core.site;
    if is_statistical(st, site) {
        let kcal = unbooked_kcal(p, at);
        st.at_moment(at, |st| crate::larder::off_fields(st, site, kcal, at));
    }
}

/// \[NEW\] `rest_one` for a person of the world. The body stays as it was because it ate what it spent: where no household
/// keeps a table (a Statistical site) that food comes out of the fields of the country, and here it is booked.
pub(crate) fn rest_person(st: &mut WorldState, who: PersonId, at: Instant) {
    let Some(site) = st.people.get(who).map(|p| p.core.site) else {
        return;
    };
    let mut ate = Stuff::new();
    rest_fed(st, who, at, &mut ate);
    crate::larder::book_eaten(st, site, &ate);
}

/// `rest_person`; the matter of what it ate is added to `ate`, for the caller to book.
fn rest_fed(st: &mut WorldState, who: PersonId, at: Instant, ate: &mut Stuff) {
    let Some(p) = st.people.get(who) else { return };
    let site = p.core.site;
    if is_statistical(st, site) && !p.on_road() {
        let (kcal, minutes) = (
            unbooked_kcal(p, at),
            at.since(p.cursor).as_seconds_f64().max(0.0) / 60.0,
        );
        // A child at the breast lived on milk as far as it went, and its mother ate for that.
        let (milk, hers) = crate::vital::suckled(st, who, kcal, minutes);
        crate::larder::grow_food(st, site, kcal - milk + hers, at, ate);
    }
    if let Some(p) = st.people.get_mut(who) {
        rest_one(p, at);
        // `pass_rested` has booked it with what the body spent.
        take_food(p);
    }
}

/// \[NEW\] What a body took and gave since it was last asked, in the ledger of the world: its breath and sweat go into the
/// air, what it passes and bleeds onto the ground, the oxygen comes out of the air and its drink out of the water. The
/// other end is `Sink::Body`: together with `Sink::Eaten` it holds what the living are made of.
/// What falls to the ground fell at `place` from `since` on.
pub(crate) fn give_back(
    st: &mut WorldState,
    b: &we_body::book::Book,
    place: Option<PlaceId>,
    since: Instant,
) {
    let stuff = |rows: &[(&str, f64)]| -> Stuff {
        (rows.iter())
            .filter_map(|(kind, kg)| Some((kind.to_string(), Grain::from_kg(*kg)?)))
            .filter(|(_, g)| *g > Grain::ZERO)
            .collect()
    };
    let air = stuff(&[
        ("water", b.vapour_kg + b.sweat_kg),
        ("carbon_dioxide", b.co2_kg),
    ]);
    let ground = stuff(&[
        ("water", b.urine_kg + b.stool_kg + b.sick_kg + b.lost_kg),
        (
            "gut_remains",
            b.urine_dry_kg + b.stool_dry_kg + b.sick_dry_kg,
        ),
        ("protein", b.lost_dry_kg),
    ]);
    let (breath, drink) = (
        stuff(&[("oxygen", b.o2_kg)]),
        stuff(&[("water", b.drunk_kg)]),
    );
    st.to_ground_since(place, &ground, since);
    let book = &mut st.matter_out;
    book.came(Sink::Body, &ground);
    for (sink, out, back) in [
        (Sink::Air, &air, &breath),
        (Sink::Water, &Stuff::new(), &drink),
    ] {
        book.out(sink, out);
        book.came(Sink::Body, out);
        book.came(sink, back);
        book.out(Sink::Body, back);
    }
}

/// \[NEW\] `give_back` of everybody at a site since the instant it was done last: it lies in the yards.
pub(crate) fn give_back_all(st: &mut WorldState, site: SiteId, since: Instant) {
    let mut all = we_body::book::Book::default();
    for pid in st.residents(site) {
        let p = st.people.get_mut(pid).filter(|p| p.scene_held.is_none());
        if let Some(b) = p.and_then(|p| p.body.as_mut()) {
            all.add(&b.needs.reserves.take_book());
        }
    }
    let yard = st.yard(site);
    give_back(st, &all, Some(yard), since);
}

/// The body clocks of the residents of a site who are `skipped` jump to `at` (`rest_person`). What they ate that day
/// they also spent.
pub(crate) fn rest_bodies(
    st: &mut WorldState,
    site: SiteId,
    at: Instant,
    skipped: impl Fn(&Person) -> bool,
) {
    let rest: Vec<PersonId> = st
        .people
        .living()
        .filter(|(_, p)| p.core.alive && p.is_at(site) && p.scene_held.is_none() && skipped(p))
        .map(|(id, _)| id)
        .collect();
    let since = (rest.iter())
        .filter_map(|id| Some(st.people.get(*id)?.cursor))
        .min();
    // What they ate is booked once for all of them.
    let mut ate = Stuff::new();
    for who in rest {
        rest_fed(st, who, at, &mut ate);
    }
    crate::larder::book_eaten(st, site, &ate);
    if let Some(since) = since {
        give_back_all(st, site, since.min(at));
    }
}

/// \[NEW\] The local midnights at which the hurt, the ill and the starved (`lives_day`) of a site settled in longer
/// steps have a day to
/// live in their bodies (`unwell_day`): for each of them the first one after its body cursor and `after`, up
/// to what `until` gives for the site (None = not this site). Who dies of age by that midnight has no day to
/// live, and who is on the road lives his there. The body cursors say what is lived, so nothing is lived twice and a
/// split of the skip changes nothing.
fn unwell_days<'a>(
    st: &'a WorldState,
    or: &'a WorldOracles,
    after: Instant,
    until: impl Fn(SiteId) -> Option<Instant> + 'a,
) -> impl Iterator<Item = (Instant, SiteId, LocalDay)> + 'a {
    st.people
        .living()
        .map(|(_, p)| p)
        .filter(move |p| p.core.alive && !p.on_road() && p.scene_held.is_none() && lives_day(p, or))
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

/// \[NEW\] The hurt, the ill and the starved of a Statistical site live the day that ends at the local midnight `at` in their
/// bodies, like on a folded day (`bodies`); nothing happens when nobody has a day to live there. The natural deaths
/// up to `at` go first, so nobody dies of a wound after the end of the life span. The cursor of the site stays.
/// No household keeps a table on such a day, so each of them sits down to the meals of the day, less those a dear month
/// lacks (`OffHours::short`), and the food comes out of the fields of the country.
fn unwell_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let lives = |p: &Person| {
        p.core.alive
            && p.is_at(site)
            && p.scene_held.is_none()
            && lives_day(p, or)
            && p.cursor < at
            && p.core.dies > at
    };
    if !st.people.living().any(|(_, p)| lives(p)) {
        return Vec::new();
    }
    let mut out = settle_off_screen(st, or, site, at);
    let day_min = st.sites.get(site).map_or(0, |s| i64::from(s.day_min()));
    // What a dear month lacks is missing on all its days alike (`go_short`).
    let days_left = st.sites.get(site).map_or(1, |s| {
        let day = s.clock(st.epoch).local(at).day.0;
        SPAN_HAZARD_DAYS - (day - 1).rem_euclid(SPAN_HAZARD_DAYS)
    }) as u32;
    let mut ev = Vec::new();
    let mut wants: Vec<(PersonId, f64)> = Vec::new();
    for pid in st.residents(site) {
        if let Some(p) = st.people.get_mut(pid).filter(|p| lives(p)) {
            let due = meals_due(p, day_min);
            let miss = ((p.ext.off.short + days_left / 2) / days_left).min(due);
            p.ext.off.short -= miss;
            wants.push((pid, meal_kcal(p, &or.cfg, at, due) * f64::from(due - miss)));
        }
    }
    let milk: Vec<we_body::book::Meal> = wants
        .iter_mut()
        .map(|(pid, want)| {
            let milk = crate::vital::suckle(st, *pid, *want);
            *want -= milk.kcal;
            milk
        })
        .collect();
    let total: f64 = wants.iter().map(|(_, kcal)| kcal).sum();
    let table = off_the_fields(st, site, total, at);
    for ((pid, want), milk) in wants.into_iter().zip(milk) {
        if let Some(p) = st.people.get_mut(pid) {
            let share = if total > 0.0 { want / total } else { 0.0 };
            take_food(p);
            add_food(p, milk.plus(table.part(share)));
        }
    }
    bodies(st, or, site, at, DayMode::Course, &mut ev);
    out.extend(own_instants(ev, at));
    out.sort_by_key(|(t, _)| *t);
    out
}

/// \[NEW\] In a dear time the people of a Statistical site go short up to its next step of hazards, by the share the stall of a
/// simulated one would lack (`larder::fed_at`): their bodies live these days one by one (`lives_day`) and may starve. The
/// time before `at` was lived in plenty. A cataclysm has its own dead among them (`hazards::cataclysm_span`), so
/// its price starves nobody a second time.
fn go_short(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site).filter(|s| s.cataclysm_price <= 1.0) else {
        return out;
    };
    let day_min = i64::from(s.day_min());
    let lacks = 1.0 - crate::larder::fed_at(st, or, site, at, &mut out);
    // Who lacks less than a day's food over the whole step is not famished by it (`is_famished`) and makes it up.
    if !(lacks * SPAN_HAZARD_DAYS as f64 >= 1.0) {
        return out;
    }
    rest_bodies(st, site, at, |p| !lives_day(p, or));
    for pid in st.residents(site) {
        let p = st.people.get_mut(pid);
        if let Some(p) = p.filter(|p| p.scene_held.is_none() && p.body.is_some()) {
            let meals = f64::from(meals_due(p, day_min)) * SPAN_HAZARD_DAYS as f64;
            p.ext.off.short = p.ext.off.short.max((meals * lacks).round() as u32);
        }
    }
    out
}

/// \[NEW\] Every how many local days the local hazards of a site settled in longer steps are brought up to date. Below
/// the `catch_up_days` (366) of the ledger, so no day is lost; each day keeps its own weather and dice.
pub const SPAN_HAZARD_DAYS: i64 = 30;

/// \[NEW\] What a site settled in longer steps has to do at one midnight.
#[derive(Copy, Clone)]
struct DayWork {
    hazards: bool,
    law: bool,
}

/// \[NEW\] Whether anybody known by name lives at a site: without him no day has work.
fn inhabited(st: &WorldState, site: SiteId) -> bool {
    st.people.living().any(|(_, p)| p.is_at(site))
}

/// \[NEW\] The work at the midnight `at`, which starts `day`, of a site that is `inhabited`; None = the day passes
/// without a step.
fn day_work(st: &WorldState, site: SiteId, day: LocalDay, at: Instant) -> Option<DayWork> {
    let w = DayWork {
        hazards: day.0.rem_euclid(SPAN_HAZARD_DAYS) == 0,
        law: crate::law::is_due(st, site, day, at),
    };
    (w.hazards || w.law).then_some(w)
}

/// \[NEW\] The first midnight in `(after, until]` with work. The 30th day bounds the search.
fn next_work(
    st: &WorldState,
    site: SiteId,
    after: Instant,
    until: Instant,
) -> Option<(Instant, SiteId, LocalDay)> {
    // Nobody comes or dies while the days are looked through.
    let s = st.sites.get(site).filter(|_| inhabited(st, site))?;
    s.clock(st.epoch)
        .days_between(after.max(s.daily_done), until)
        .find(|(day, t)| day_work(st, site, *day, *t).is_some())
        .map(|(day, t)| (t, site, day))
}

/// \[NEW\] The day of a site settled in longer steps, at the midnight `at` that starts `day`: what `day_work` finds,
/// then the bodies of the hurt, the ill and the starved, then the burials that are due. A hazard strikes at its own minute, up to 30 days
/// before, so who is hurt by it lives all his days since then here, one by one.
fn lived_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    if let Some(w) = day_work(st, site, day, at).filter(|_| inhabited(st, site)) {
        // Those whose life span ended by now meet nothing any more.
        out.extend(settle_off_screen(st, or, site, at));
        let ended = LocalDay(day.0 - 1);
        if w.hazards {
            out.extend(crate::hazards::local_day_timed(st, or, site, ended, at));
            out.extend(
                crate::wide::repair(st, or, site, ended, at)
                    .into_iter()
                    .map(|e| (at, e)),
            );
        }
        if w.law {
            let mut ev = crate::law::take_new(st);
            ev.extend(crate::law::step(st, or, site, day, at));
            ev.extend(crate::law::end_captivities(st, site, at));
            out.extend(ev.into_iter().map(|e| (at, e)));
        }
    }
    out.extend(settle_unwell(st, or, site, at));
    if is_statistical(st, site) && day.0.rem_euclid(SPAN_HAZARD_DAYS) == 0 {
        out.extend(go_short(st, or, site, at).into_iter().map(|e| (at, e)));
    }
    out.extend(crate::burial::settle(st, or, at));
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
    /// The local day that starts there.
    day: LocalDay,
    /// The local day on which the common water of the place is foul (`illness::water_fouled`).
    foul: Option<i64>,
}

/// \[NEW\] Minutes. What is left of a sleep below this is the rounding of the body's clock: the sleep is over.
const SLEEP_ROUNDING_MIN: f64 = 1e-3;

/// \[NEW\] Days between two rehearsals of the facts of one's own daily life.
pub const OWN_LIFE_REHEARSE_DAYS: i64 = 30;

/// \[NEW\] Most local days a site lives one by one after a far skip: a Statistical site settles a year of more days than
/// this in parts (`year_ends`).
const MOST_LIVED_DAYS: i64 = 800;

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

    fn day() -> Span {
        Span::minutes(1440)
    }

    #[test]
    fn housed_and_fed_people_live_in_mild_and_cold_weather_but_not_in_wet_heat() {
        let from = Instant::at_minute(5_000_000);
        // The adult and the child of the reference household live through two months: the
        // ration covers a small child's need too (the per-kg adult figure alone starved children).
        assert_eq!(
            lived_days(
                &world(16.0, 0.6),
                &PersonKind::human(),
                45.0,
                10.0,
                day(),
                from,
                60,
                1.0
            ),
            Some(60)
        );
        // A hearth and winter clothes carry people through hard frost.
        assert_eq!(
            lived_days(
                &world(-25.0, 0.7),
                &PersonKind::human(),
                60.0,
                10.0,
                day(),
                from,
                60,
                1.0
            ),
            Some(60)
        );
        // Dry heat is survivable in the shade with water.
        assert_eq!(
            lived_days(
                &world(34.0, 0.2),
                &PersonKind::human(),
                20.0,
                10.0,
                day(),
                from,
                30,
                1.0
            ),
            Some(30)
        );
        // A wet-bulb temperature above the skin's is not (Sherwood & Huber 2010, PNAS 107:9552).
        assert!(lived_days(
            &world(40.0, 0.9),
            &PersonKind::human(),
            10.0,
            10.0,
            day(),
            from,
            30,
            1.0
        )
        .is_some_and(|n| n < 30));
        // Unknown weather is unknown, not livable by default.
        assert_eq!(
            lived_days(
                &WorldOracles::bare(),
                &PersonKind::human(),
                0.0,
                0.0,
                day(),
                from,
                5,
                1.0
            ),
            None
        );
    }

    /// Rain that falls through hot dry air cools it as it evaporates: the wet hour is bearable. The same moisture in
    /// air that stayed as hot as before is not, for sweat cannot cool there.
    #[test]
    fn rain_in_hot_dry_air_does_not_kill() {
        use we_sky::weather::physics::{es_hpa, MoistAir};
        let from = Instant::at_minute(5_000_000);
        let air = MoistAir {
            r_dry: 287.05,
            cp_j_kg_k: 1005.0,
        };
        let (tc, e) = air.moisten(38.0, 0.5 * es_hpa(38.0), 1013.25, 0.92, 1.0);
        assert!(
            (tc - 29.7).abs() < 0.3 && (e / es_hpa(tc) - 0.92).abs() < 0.01,
            "{tc} C, {e} hPa"
        );
        let people = PersonKind::human();
        assert_eq!(
            lived_days(
                &world(29.68, 0.92),
                &people,
                20.0,
                10.0,
                day(),
                from,
                30,
                1.0
            ),
            Some(30)
        );
        assert!(lived_days(
            &world(38.0, 0.92),
            &people,
            20.0,
            10.0,
            day(),
            from,
            30,
            1.0
        )
        .is_some_and(|n| n < 30));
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

mod body_upkeep;
pub use body_upkeep::*;

mod pipeline;
pub use pipeline::*;

mod clock_advance;
pub use clock_advance::*;

/// Where people can settle.
pub mod livable;

/// Journeys between settlements.
pub mod road;

#[cfg(test)]
mod road_tests;
