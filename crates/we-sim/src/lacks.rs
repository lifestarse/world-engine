//! \[NEW\] What a settlement lacks sets the day of its people: how many seconds of work each trade is asked for, the hours
//! its hands give it today, and who takes up a work that nobody does enough of. There is no week and no shift by the
//! clock: a body works as long as it can live by it, in the light it sees by, and no longer than something is lacking.
//! From the industrial tier on trades are drawn by weight and work goes by the clock (`by_the_clock`).
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, SiteState, WorldState};
use crate::wares::{fire_burns, held_g, level_g};
use crate::work::{econ_of_trade, mate_of, take_post, unfit, Post};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::effect::Party;
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::makeup;
use we_core::id::{PersonId, SiteId};
use we_core::math;
use we_core::time::{Instant, LocalDay, Span, STD_YEAR_MIN};
use we_mind::agency::schedule::{
    in_window, sleep_cycle, sleep_len, work_share, Light, Waking, DAY, EVEN_LIGHT, LEAST_WORK,
    MEAL_MIN,
};
use we_mind::person::trades::{self, Work};
use we_mind::person::work::{clock_shift, pick_occupation, Job, Shift};
use we_society::civ::crafts;
use we_society::geo::Ground;
use we_society::household::{open_reasons, HouseholdPack, JobSite, JobSpec};
use we_society::tech::tier_of;

const G_PER_KG: f64 = 1000.0;
/// The sun this far below the horizon still gives light to work by, degrees (civil twilight).
const TWILIGHT_DEG: f64 = 6.0;
/// \[A\] What a store lacks is made good over so many days.
const MEND_DAYS: f64 = 10.0;
/// \[A\] A maker sets out for no less than this part of a day, or when a store he fills is half empty.
const A_START: f64 = 0.25;
const HALF_EMPTY: f64 = 0.5;
/// \[A\] Who comes new to a work does so much of what a practised hand does.
const NEWCOMER: f64 = 0.5;
/// \[A\] What somebody has done for so many days is his trade.
const TRADE_DAYS: i64 = 60;
/// \[A\] A ground that took all the work it got is given so much more the next day; one that did not, a little more than it
/// took, with a look around it, s.
const MORE: f64 = 1.5;
const A_LITTLE: f64 = 1.1;
const LOOK_S: f64 = 1800.0;
/// \[A\] The part of the busiest days that is forgotten in a day: a sixth in half a year.
const FORGOT: f64 = 0.001;
/// \[A\] Nobody goes out for food for longer than so many times the usual hours: then he looks for other work.
const LONG_HUNT: f64 = 4.0;
/// \[A\] What a herd gives is known by the mean of so many days.
const HERD_DAYS: f64 = 30.0;
/// Wares lie at most so deep in one another.
const DEEP: u8 = 6;

/// What the people of a settlement live their day by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Round {
    /// The light of the day, shares of it.
    pub light: Light,
    /// Seconds a day the grounds of a trade took (`ground_took`), the fields and the beasts.
    pub ground_s: BTreeMap<String, f64>,
    /// The seconds of its busiest days: who works a ground stays with it through the season in which it asks for little.
    pub peak_s: BTreeMap<String, f64>,
    /// \[NEW\] Food that the beasts of the settlement gave in a day of late, kcal (`herd_fed`).
    pub herd_kcal: f64,
    /// Hands these grounds have room for; no entry = nobody knows a bound.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub room: BTreeMap<String, f64>,
}

impl Default for Round {
    fn default() -> Self {
        Round {
            light: EVEN_LIGHT,
            ground_s: BTreeMap::new(),
            peak_s: BTreeMap::new(),
            herd_kcal: 0.0,
            room: BTreeMap::new(),
        }
    }
}

/// What is asked of a trade in a settlement on a day.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Asked {
    /// Seconds of the day, and those of them that serve or feed: they wait for no store.
    s: f64,
    serves_s: f64,
    /// Seconds that bring its stores to their level, and those in full stores.
    lack_s: f64,
    level_s: f64,
    /// Those who do it.
    hands: u32,
    /// Seconds of the busiest days of its ground.
    peak_s: f64,
}

/// The part of the local day of `at` that gives light at a site, about noon. An even day without a planet.
fn light_of(st: &WorldState, or: &WorldOracles, s: &SiteState, day: LocalDay) -> Light {
    let begins = s.clock(st.epoch).day_start(day);
    let half = Span::ms(s.local_day.len.as_ms() / 2);
    let sine = |at: Instant| {
        crate::sky::sun_elevation(st, or, s.lat, s.lon, at).map(|d| math::sin(d.to_radians()))
    };
    let (Some(night), Some(noon)) = (sine(begins), sine(begins.saturating_add(half))) else {
        return EVEN_LIGHT;
    };
    // The sine of the height goes with the cosine of the hour.
    let (mean, swing) = ((noon + night) / 2.0, (noon - night) / 2.0);
    let low = -math::sin(TWILIGHT_DEG.to_radians());
    let half = if swing.abs() < 1e-9 {
        f64::from(u8::from(mean > low)) / 2.0
    } else {
        math::acos(((low - mean) / swing).clamp(-1.0, 1.0)) / std::f64::consts::TAU
    };
    (0.5 - half, 0.5 + half)
}

/// \[NEW\] The light of the day where a person lives.
pub fn light_at(st: &WorldState, pid: PersonId) -> Light {
    let site = st.people.get(pid).and_then(|p| st.sites.get(p.core.site));
    site.map_or(EVEN_LIGHT, |s| s.round.light)
}

/// Whether the kind of a person has eyes for the night.
fn sees_by_night(st: &WorldState, or: &WorldOracles, pid: PersonId) -> bool {
    matches!(crate::action::native_profile(st, or, pid), Ok(Some(p)) if p.night_eyes)
}

/// The part of the day the body of a person sleeps.
fn sleeps(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> f64 {
    let day_min = st.clock_of(pid).local(at).day_minutes;
    let age = (st.people.get(pid)).map_or(30.0, |p| crate::life::human_age(or, &p.core, at));
    f64::from(sleep_len(day_min, age)) / f64::from(sleep_cycle(day_min))
}

/// The waking of a person: his sleep lies in the dark of his kind, his meals are those his body asks for.
pub fn waking(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Waking {
    let Some(p) = st.people.get(pid) else {
        return Waking::default();
    };
    let s = st.sites.get(p.core.site);
    let day_min = s.map_or(DAY as u32, SiteState::day_min);
    Waking::of(
        s.map_or(EVEN_LIGHT, |s| s.round.light),
        sleeps(st, or, pid, at),
        sees_by_night(st, or, pid),
        crate::daily::meals_due(p, i64::from(day_min)),
    )
}

/// Whether a meal of a person is near: so long before and after it the fire under the pot burns.
pub fn meal_time(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> bool {
    let std = i32::from(st.clock_of(pid).local(at).to_std());
    let mut meals = waking(st, or, pid, at).meals_at();
    meals.any(|m| in_window(std, m - MEAL_MIN, m + MEAL_MIN))
}

/// Every work a trade does, and what one person uses up of its ware in a day, kg, with what goes into other wares.
pub(crate) fn uses() -> &'static BTreeMap<SpecKey, (Work, f64)> {
    static USES: OnceLock<BTreeMap<SpecKey, (Work, f64)>> = OnceLock::new();
    fn ask(out: &mut BTreeMap<SpecKey, (Work, f64)>, spec: &SpecKey, kg: f64, left: u8) {
        let Some(row) = out.get_mut(spec).filter(|_| left > 0) else {
            return;
        };
        row.1 += kg;
        for (input, per_kg) in row.0.takes.clone() {
            ask(out, &input, kg * per_kg, left - 1);
        }
    }
    USES.get_or_init(|| {
        let jobs = HouseholdPack::builtin().jobs.iter();
        let mut out: BTreeMap<SpecKey, (Work, f64)> = jobs
            .flat_map(|j| trades::works(&j.occupation))
            .map(|w| (w.makes.clone(), (w.clone(), 0.0)))
            .collect();
        for (spec, ware) in trades::wares() {
            ask(&mut out, spec, ware.use_kg_day(), DEEP);
        }
        out
    })
}

/// Whether a trade that lives by a craft can be done in a settlement: its people hold the craft, or one of `ids` has it in
/// his hands. None = the trade lives by no craft, or nobody can say.
fn mastered(
    st: &WorldState,
    s: &SiteState,
    ids: &[PersonId],
    trade: &str,
    at: Instant,
) -> Option<bool> {
    let nodes = crafts::of_trade(trade);
    let held = s.crafts.as_ref().filter(|_| nodes != 0)?;
    let whole_h = crafts::trade_h(trade);
    let knows = |pid: &PersonId| {
        let p = st.people.get(*pid);
        p.is_some_and(|p| p.mind.knows_trade(trade, whole_h, at.minute().0))
    };
    Some(held.crafts.0 & nodes != 0 || ids.iter().any(knows))
}

/// \[NEW\] Of every ware that some trade makes, whether the people of a settlement hold the craft of one of these trades.
pub(crate) fn can_make(st: &WorldState, site: SiteId, at: Instant) -> BTreeMap<SpecKey, bool> {
    let mut out: BTreeMap<SpecKey, bool> = BTreeMap::new();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let ids = st.residents(site);
    let mut done = BTreeSet::new();
    for j in &HouseholdPack::builtin().jobs {
        let works = trades::works(&j.occupation);
        if works.is_empty() || !done.insert(&j.occupation) {
            continue;
        }
        let can = mastered(st, s, &ids, &j.occupation, at).unwrap_or(true);
        for w in works {
            *out.entry(w.makes.clone()).or_default() |= can;
        }
    }
    out
}

/// The works that somebody can do in a settlement: somebody knows how, its ground bears them. Of a trade that lives by no
/// craft its tier says whether it is known.
fn open_works(
    st: &WorldState,
    s: &SiteState,
    ids: &[PersonId],
    at: Instant,
) -> Vec<&'static JobSpec> {
    let reasons = open_reasons(&s.reasons, s.ground.contains(&Ground::Water));
    let own = s.tech.index() as u8;
    // By hand everything is open that somebody can do, whatever the age is called.
    let tiers = if s.crafts.is_some() && !by_the_clock(s) {
        0..=TechTier::EarlyModern.index() as u8
    } else {
        own..=own
    };
    let mut known: BTreeMap<&str, Option<bool>> = BTreeMap::new();
    let rows = |tier, in_town| {
        HouseholdPack::builtin().job_rows(&JobSite {
            tier,
            rank: tier_of(s.urban_people()).rank(),
            in_town,
            reasons: &reasons,
            ground: &s.ground,
        })
    };
    let mut out: BTreeMap<&str, &'static JobSpec> = BTreeMap::new();
    for tier in tiers {
        for in_town in [false, true] {
            if in_town && s.urban_share <= 0.0 {
                continue;
            }
            for (j, _) in rows(tier, in_town) {
                let trade = j.occupation.as_str();
                let can = *known
                    .entry(trade)
                    .or_insert_with(|| mastered(st, s, ids, trade, at));
                if tier == own && can.unwrap_or(true) {
                    out.insert(trade, j);
                } else if can == Some(true) {
                    out.entry(trade).or_insert(j);
                }
            }
        }
    }
    out.into_values().collect()
}

/// What is asked today of every trade that is open or practised in a settlement. The use of a day and a part of what the
/// store lacks fall on those who make a ware, by their number; where nobody makes it, on each trade that could.
fn asked(
    st: &WorldState,
    or: &WorldOracles,
    s: &SiteState,
    ids: &[PersonId],
    open: &[&'static JobSpec],
    at: Instant,
) -> BTreeMap<String, Asked> {
    let mut out: BTreeMap<String, Asked> = open
        .iter()
        .map(|j| (j.occupation.clone(), Asked::default()))
        .collect();
    for (trade, hands) in crate::work::trades_of(st, ids) {
        out.entry(trade).or_default().hands = hands;
    }
    let people = ids.len();
    let fire = fire_burns(st, or, s.id, at);
    let share = |out: &BTreeMap<String, Asked>, makes: &dyn Fn(&str) -> bool| {
        let makers = || out.iter().filter(|(t, _)| makes(t.as_str()));
        let hands: u32 = makers().map(|(_, a)| a.hands).sum();
        let n = makers().count();
        makers()
            .map(|(t, a)| {
                let part = if hands > 0 {
                    f64::from(a.hands) / f64::from(hands)
                } else {
                    1.0 / n as f64
                };
                (t.clone(), part)
            })
            .collect::<Vec<_>>()
    };
    for (spec, (work, use_kg)) in uses() {
        let Some(row) = trades::ware(spec.as_str()).filter(|r| fire || !r.fired) else {
            continue;
        };
        let s_g = work.seconds / work.kg / G_PER_KG;
        let level = level_g(row, people);
        let lack = (level - held_g(st, s.id, spec) as f64).max(0.0);
        let today = use_kg * people as f64 * G_PER_KG + lack / MEND_DAYS;
        let makes = |t: &str| trades::works(t).iter().any(|w| w.makes == *spec);
        for (trade, part) in share(&out, &makes) {
            if let Some(a) = out.get_mut(&trade) {
                a.s += today * s_g * part;
                a.lack_s += lack * s_g * part;
                a.level_s += level * s_g * part;
            }
        }
    }
    // The food of the day, by the hours it takes those who look for it outside the fields.
    // What the beasts give is known, once their keepers have told of a day; the rest is looked for by the others.
    let known = |t: &str| trades::in_herds(t) && s.round.ground_s.contains_key(t);
    let feeds = |t: &str| !known(t) && open.iter().any(|j| j.food && j.occupation == t);
    let need = ids.iter().filter_map(|p| st.people.get(*p));
    let need: f64 = need.map(|p| crate::larder::need_day(p, s.day_min())).sum();
    let need = (need - s.round.herd_kcal).max(0.0);
    let found = uses()
        .iter()
        .find(|(spec, _)| makeup::is_food(spec.as_str()) && trades::ware(spec.as_str()).is_none());
    let food_s = found.map_or(0.0, |(spec, (w, _))| {
        need / makeup::kcal_per_kg(spec.as_str()) * w.seconds / w.kg
    });
    let base_h = found.map_or(0.0, |(spec, (w, _))| {
        makeup::kcal_per_kg(spec.as_str()) * w.kg / w.seconds * 3600.0
    });
    for (trade, part) in share(&out, &feeds) {
        // Who lives on the wild is out the longer the less is left there, up to `LONG_HUNT` times as long.
        let wild = trades::works(&trade)
            .iter()
            .any(|w| makeup::is_food(w.makes.as_str()) && trades::ware(w.makes.as_str()).is_none());
        let more = (wild
            .then(|| crate::wild::kcal_h(st, s.id, &trade))
            .flatten())
        .map_or(1.0, |now| (base_h / now.max(1e-9)).min(LONG_HUNT));
        if let Some(a) = out.get_mut(&trade) {
            a.s += food_s * more * part;
            a.serves_s += food_s * more * part;
        }
    }
    let tier = s.tech.index() as u8;
    for j in &HouseholdPack::builtin().jobs {
        if j.first_tier <= tier && tier <= j.last_tier {
            if let Some(a) = out.get_mut(&j.occupation) {
                a.s += j.asks_s * people as f64;
                a.serves_s += j.asks_s * people as f64;
            }
        }
    }
    // The nameless buy what is made here and pay for who serves them: everybody works at least as long as his living takes.
    if let Some(least) = crate::trade::asks_s(st, s.id, crate::trade::earners(st, ids)) {
        for (trade, a) in out.iter_mut().filter(|(_, a)| a.hands > 0) {
            let more = (least * f64::from(a.hands) - a.s).max(0.0);
            a.s += more;
            let makes = |w: &trades::Work| trades::ware(w.makes.as_str()).is_some();
            if !trades::works(trade).iter().any(makes) {
                a.serves_s += more;
            }
        }
    }
    // The grounds have told what they take (`ground_took`).
    for (trade, took) in &s.round.ground_s {
        if let Some(a) = out.get_mut(trade) {
            let room = s.round.room.get(trade).map(|n| n * grown_day_s(s));
            let took = room.map_or(*took, |most| took.min(most));
            *a = Asked {
                s: took,
                serves_s: took,
                hands: a.hands,
                ..Asked::default()
            };
        }
    }
    for (trade, peak) in &s.round.peak_s {
        if let Some(a) = out.get_mut(trade) {
            a.peak_s = *peak;
        }
    }
    out
}

/// Seconds a grown body works in a local day of a site.
fn grown_day_s(s: &SiteState) -> f64 {
    work_share(1.0 / 3.0) * f64::from(s.day_min()) * 60.0
}

/// Whether anybody knows what is asked of a trade: of those of the industrial tiers nobody does, and who has one gives it
/// all the hours he can.
fn told(trade: &str, a: &Asked) -> bool {
    a.s > 0.0 || !trades::works(trade).is_empty()
}

/// Seconds of work a body has in it a day.
fn capacity_s(
    st: &WorldState,
    or: &WorldOracles,
    s: &SiteState,
    pid: PersonId,
    at: Instant,
) -> f64 {
    work_share(sleeps(st, or, pid, at)) * f64::from(s.day_min()) * 60.0
}

/// \[NEW\] The part of a day somebody new would be asked for in a trade, 0..1.
fn unmet(a: &Asked, day_s: f64) -> f64 {
    (a.s / day_s - f64::from(a.hands)).clamp(0.0, 1.0)
}

/// \[NEW\] The trade of a settlement that lacks a pair of hands most, by what a grown body does in a day. None = nothing is
/// lacking.
pub(crate) fn lacking_trade(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    ids: &[PersonId],
    site: SiteId,
    at: Instant,
) -> Option<String> {
    let s = st.sites.get(site)?;
    if s.tech >= TechTier::Industrial {
        // Nobody knows what those trades are asked for: he does what others do.
        let demand = crate::work::trades_of(st, ids);
        return pick_occupation(st.seed, pid, &demand).map(str::to_string);
    }
    let open = open_works(st, s, ids, at);
    let all = asked(st, or, s, ids, &open, at);
    let day_s = grown_day_s(s);
    let here = open.iter().filter_map(|j| {
        let a = all.get(&j.occupation)?;
        Some((unmet(a, day_s), &j.occupation))
    });
    here.filter(|(lack, _)| *lack > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(a.1)))
        .map(|(_, t)| t.clone())
}

/// What a ground of a trade took of the seconds given to it in so many days: tomorrow it is given what it takes in a day, and
/// a little more; if it took all, more with each of these days, up to what the `room` hands it has room for can do.
pub fn ground_took(
    st: &mut WorldState,
    site: SiteId,
    trade: &str,
    (given, left): (f64, f64),
    days: f64,
    room: Option<f64>,
) {
    let (given, left) = (given / days, left / days);
    let took = (given - left).max(0.0);
    let next = if left <= 0.05 * given {
        given * math::powf(MORE, days)
    } else {
        took * A_LITTLE
    };
    let looks = looks_s(st, site, trade);
    if let Some(s) = st.sites.get_mut(site) {
        s.round.ground_s.insert(trade.to_string(), next + looks);
        let peak = s.round.peak_s.entry(trade.to_string()).or_default();
        *peak = (*peak * (1.0 - FORGOT)).max(took);
        match room {
            Some(n) => s.round.room.insert(trade.to_string(), n),
            None => s.round.room.remove(trade),
        };
    }
}

/// Each of them looks around: a ground whose hands nobody sent out would never tell that it is ripe.
fn looks_s(st: &WorldState, site: SiteId, trade: &str) -> f64 {
    LOOK_S * crate::holdings::hands_of(st, site, trade).len().max(1) as f64
}

/// \[NEW\] The beasts of a trade ask for so many seconds a day, whoever came to them; they took so many.
pub fn beasts_ask(st: &mut WorldState, site: SiteId, trade: &str, asks: f64, took: f64) {
    let looks = looks_s(st, site, trade);
    if let Some(s) = st.sites.get_mut(site) {
        s.round.ground_s.insert(trade.to_string(), asks + looks);
        let peak = s.round.peak_s.entry(trade.to_string()).or_default();
        *peak = (*peak * (1.0 - FORGOT)).max(took);
    }
}

/// \[NEW\] The beasts of a settlement gave so much food in so many days, kcal.
pub fn herd_fed(st: &mut WorldState, site: SiteId, kcal: f64, days: f64) {
    if let Some(s) = st.sites.get_mut(site) {
        let part = (days / HERD_DAYS).min(1.0);
        s.round.herd_kcal += (kcal / days - s.round.herd_kcal) * part;
    }
}

/// \[NEW\] The busiest days of the years before anybody looked took all the hours of so many hands: they stay with their ground.
pub fn worked_before(st: &mut WorldState, site: SiteId, trade: &str, hands: f64) {
    if let Some(s) = st.sites.get_mut(site) {
        let day_s = grown_day_s(s);
        let peak = s.round.peak_s.entry(trade.to_string()).or_default();
        *peak = peak.max(hands * day_s);
    }
}

/// \[NEW\] Work here has a week and a shift of so many hours (`we_mind::person::work::clock_shift`).
pub(crate) fn by_the_clock(s: &SiteState) -> bool {
    s.tech >= TechTier::Industrial
}

/// The hours of a person, the `nth` of his trade, on the day `day_no`, by what is asked of it. None = nothing to do.
fn hours(
    st: &WorldState,
    or: &WorldOracles,
    s: &SiteState,
    pid: PersonId,
    job: &Job,
    a: &Asked,
    (nth, day_no): (u32, i64),
    at: Instant,
) -> Option<Shift> {
    let day_s = capacity_s(st, or, s, pid, at);
    let of = |s: f64| s / f64::from(a.hands.max(1)) / day_s;
    let (serves, mut makes) = (of(a.serves_s), of(a.s - a.serves_s));
    if a.level_s > 0.0 && makes < A_START {
        // Nobody lights his forge for a needle.
        let empty = a.lack_s >= HALF_EMPTY * a.level_s;
        makes = if empty { A_START } else { 0.0 };
    }
    let part = if told(&job.occupation, a) {
        serves + makes
    } else {
        1.0
    };
    let all_min = part * day_s / 60.0 * f64::from(DAY) / f64::from(s.day_min());
    let mut std_min = all_min.min(day_s / 60.0 * f64::from(DAY) / f64::from(s.day_min()));
    let least = f64::from(LEAST_WORK);
    if std_min > 0.0 && std_min < least {
        // Too little for all of them to set out for: they go by turns.
        let hands = a.hands.max(1);
        let go = (all_min * f64::from(hands) / least).round() as u32;
        std_min = if (nth + day_no.rem_euclid(i64::from(hands)) as u32) % hands < go {
            least
        } else {
            0.0
        };
    }
    let day = waking(st, or, pid, at);
    let hours = day.work_hours(std_min as i32, s.round.light, sees_by_night(st, or, pid))?;
    Shift::of_std(hours, s.day_min())
}

/// Who leaves his trade for another today, and which: the last who came to the trade that needs its hands least, when the
/// other lacks more than is lost here. One a day in a settlement: the next sees the lack that is left.
fn turns(
    st: &WorldState,
    or: &WorldOracles,
    s: &SiteState,
    ids: &[PersonId],
    open: &[&'static JobSpec],
    all: &BTreeMap<String, Asked>,
) -> Option<(PersonId, String)> {
    if s.tech >= TechTier::Industrial {
        return None;
    }
    let day_s = grown_day_s(s);
    let (gain, to) = open
        .iter()
        .filter_map(|j| Some((unmet(all.get(&j.occupation)?, day_s), &j.occupation)))
        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(a.1)))?;
    let loss = |a: &Asked| (a.s.max(a.peak_s) / day_s - f64::from(a.hands) + 1.0).clamp(0.0, 1.0);
    let free = |pid: &PersonId| -> Option<(f64, LocalDay, PersonId)> {
        let p = st.people.get(*pid)?;
        let job = p.econ.job.as_ref().filter(|j| j.employed())?;
        let a = all
            .get(&job.occupation)
            .filter(|a| told(&job.occupation, a))?;
        (p.control == ControlKind::Npc
            && p.scene_held.is_none()
            && p.ext.squad.is_none()
            && !p.on_road()
            && !matches!(job.hirer, Party::Person(_))
            && job.occupation != *to
            && !crate::law::in_custody(st, *pid)
            && !unfit(st, or, *pid))
        .then(|| (loss(a), job.since.unwrap_or(LocalDay(i64::MIN)), *pid))
    };
    let (lost, _, pid) = ids
        .iter()
        .filter_map(free)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)))?;
    (gain * NEWCOMER > lost).then(|| (pid, to.clone()))
}

/// He takes up another work. His name for himself stays what it was until he has done the new one for `TRADE_DAYS`.
fn turn(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    trade: &str,
    ids: &[PersonId],
    at: Instant,
) {
    let beside = mate_of(st, ids, trade);
    let Some(Ok(econ)) = econ_of_trade(st, or, pid, Some(trade), beside, at) else {
        return;
    };
    let Some(job) = econ.job else { return };
    let day = st.clock_of(pid).local(at).day;
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let (old, was) = (p.econ.job.take(), p.core.occupation.clone());
    let post = Post {
        job: Job {
            since: Some(day),
            years: Some(0.0),
            ..job
        },
        income: econ.income,
        beside: beside.unwrap_or(pid),
    };
    let took = take_post(st, pid, &post);
    if let Some(p) = st.people.get_mut(pid) {
        p.core.occupation = was;
        if !took {
            p.econ.job = old;
        }
    }
}

/// The local day `day` of a settlement opens: its light, who takes up another work, and the hours of everybody.
pub(crate) fn set_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay) {
    let Some(s) = st.sites.get(site) else { return };
    let at = s.clock(st.epoch).day_start(day);
    let light = light_of(st, or, s, day);
    if let Some(s) = st.sites.get_mut(site) {
        s.round.light = light;
    }
    let ids = st.residents(site);
    let Some(s) = st.sites.get(site) else { return };
    let open = open_works(st, s, &ids, at);
    let mut all = asked(st, or, s, &ids, &open, at);
    if let Some((pid, trade)) = turns(st, or, s, &ids, &open, &all) {
        turn(st, or, pid, &trade, &ids, at);
        if let Some(s) = st.sites.get(site) {
            all = asked(st, or, s, &ids, &open, at);
        }
    }
    let Some(s) = st.sites.get(site) else { return };
    let mut came: BTreeMap<&str, u32> = BTreeMap::new();
    let set: Vec<(PersonId, Option<Shift>)> = ids
        .iter()
        .filter_map(|pid| {
            let job = st.people.get(*pid)?.econ.job.as_ref()?;
            let a = all.get(&job.occupation).copied().unwrap_or_default();
            let nth = came.entry(job.occupation.as_str()).or_default();
            let turn = (std::mem::replace(nth, *nth + 1), day.0);
            let h = job.employed().then(|| {
                if by_the_clock(s) {
                    clock_shift(st.seed, *pid, day, s.day_min())
                } else {
                    hours(st, or, s, *pid, job, &a, turn, at)
                }
            });
            Some((*pid, h.flatten()))
        })
        .collect();
    let day_min = f64::from(s.day_min());
    for (pid, hours) in set {
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        let Some(job) = p.econ.job.as_mut() else {
            continue;
        };
        job.shift = hours;
        if let Some(from) = job.since {
            job.years = Some((day.0 - from.0) as f64 * day_min / STD_YEAR_MIN as f64);
        }
        if job.since.is_some_and(|d| day.0 - d.0 >= TRADE_DAYS)
            && p.core.occupation.as_deref() != Some(job.occupation.as_str())
        {
            p.core.occupation = Some(job.occupation.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};

    #[test]
    fn a_full_store_asks_for_the_use_of_the_day_and_an_empty_one_for_more() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let site = site_a();
        let at = st.now;
        let of = |st: &WorldState| {
            let s = st.sites.get(site).unwrap();
            asked(st, &or, s, &ids, &open_works(st, s, &ids, at), at)["weaver"]
        };
        let empty = of(&st);
        assert!(empty.lack_s > 0.0 && empty.s > empty.lack_s / MEND_DAYS);
        crate::wares::fill(&mut st, &or, site, LocalDay(1), at);
        assert!(of(&st).s < empty.s);
    }

    /// The column `wares_s` of the household pack is what the wares of a trade take by their rates.
    #[test]
    fn the_pack_weighs_the_wares_by_their_work() {
        let pack = &HouseholdPack::builtin().jobs;
        for job in pack.iter().filter(|j| j.wares_s > 0.0) {
            let sum: f64 = trades::works(&job.occupation)
                .iter()
                .filter_map(|w| uses().get(&w.makes))
                .map(|(w, kg)| {
                    let makes = |t: &str| trades::works(t).iter().any(|x| x.makes == w.makes);
                    let makers = pack.iter().filter(|j| makes(&j.occupation)).count();
                    kg * w.seconds / w.kg / makers as f64
                })
                .sum();
            let off = (sum - job.wares_s).abs();
            assert!(off <= 2.0 + 0.1 * sum, "{}: {sum}", job.occupation);
        }
    }

    #[test]
    fn the_hours_of_a_day_follow_what_the_ground_takes() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let (site, me) = (site_a(), ids[0]);
        let day = st.clock_of(me).local(st.now).day;
        st.people.get_mut(me).unwrap().control = ControlKind::External(Default::default());
        st.people
            .get_mut(me)
            .unwrap()
            .econ
            .job
            .as_mut()
            .unwrap()
            .occupation = "farmer".into();
        let len = |st: &mut WorldState| {
            set_day(st, &or, site, day);
            let s = st.sites.get(site).unwrap().day_min();
            let job = st.people.get(me).unwrap().econ.job.as_ref().unwrap();
            job.shift.map_or(0, |h| h.len(s))
        };
        ground_took(&mut st, site, "farmer", (40_000.0, 0.0), 1.0, None);
        let harvest = len(&mut st);
        ground_took(&mut st, site, "farmer", (40_000.0, 40_000.0), 1.0, None);
        assert!(len(&mut st) < harvest);
    }

    #[test]
    fn industry_works_by_the_clock() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let (site, me) = (site_a(), ids[0]);
        st.sites.get_mut(site).unwrap().tech = TechTier::Industrial;
        let from = st.clock_of(me).local(st.now).day;
        let mut on = 0;
        for d in 0..7 {
            set_day(&mut st, &or, site, LocalDay(from.0 + d));
            let len = st.sites.get(site).unwrap().day_min();
            let job = st.people.get(me).unwrap().econ.job.as_ref().unwrap();
            if let Some(h) = job.shift {
                assert!(h.len(len).abs_diff(len / 3) <= 1);
                on += 1;
            }
        }
        assert_eq!(on, 5);
    }
}
