//! \[NEW\] What a settlement lacks sets the day of its people: how many seconds of work each trade is asked for, the hours
//! its hands give it today, and where those go whom their own trade does not need. There is no week and no shift by the
//! clock: a body works as long as it can live by it, in the light it sees by, and no longer than something is lacking.
//! From the industrial tier on trades are drawn by weight and work goes by the clock (`by_the_clock`).
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, SiteState, WorldState};
use crate::wares::{fire_burns, held_g, level_g};
use crate::work::{mate_of, unfit};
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
use we_mind::mind::lore::hand;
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
/// \[A\] A ground that took all the work it got is given so much more the next day; one that did not, a little more than it
/// took, with a look around it, s.
const MORE: f64 = 1.5;
const A_LITTLE: f64 = 1.1;
const LOOK_S: f64 = 1800.0;
/// \[A\] Nobody goes out for food for longer than so many times the usual hours: then he looks for other work.
const LONG_HUNT: f64 = 4.0;
/// \[A\] What a herd gives is known by the mean of so many days.
const HERD_DAYS: f64 = 30.0;
/// The trade that lives by the rites.
const RITES: &str = "priest";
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
            herd_kcal: 0.0,
            room: BTreeMap::new(),
        }
    }
}

/// What is asked of a trade in a settlement on a day.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Asked {
    /// Seconds of the day, and those of them that serve or feed: they wait for no store.
    s: f64,
    serves_s: f64,
    /// Seconds that bring its stores to their level, and those in full stores.
    lack_s: f64,
    level_s: f64,
    /// Those who do it.
    hands: u32,
    /// Seconds more that somebody beside the followed people pays for, here or farther on the road.
    room_s: f64,
    /// What its work brings against as much work in other things (`crate::trade::prices`).
    price: f64,
}

impl Default for Asked {
    fn default() -> Self {
        Asked {
            s: 0.0,
            serves_s: 0.0,
            lack_s: 0.0,
            level_s: 0.0,
            hands: 0,
            room_s: 0.0,
            price: 1.0,
        }
    }
}

impl Asked {
    /// Nobody lights his forge for a needle: so many hands wait until a store is half empty.
    fn waits(&self, hands: u32, day_s: f64) -> bool {
        let each = self.s / f64::from(hands.max(1));
        let little = each < A_START * day_s * (1.0 - 1e-9);
        self.level_s > 0.0 && little && self.lack_s < HALF_EMPTY * self.level_s
    }

    /// Of the seconds that are paid for so many more are done, as far as they go.
    fn sell(&mut self, seconds: f64, serves: bool) {
        let more = seconds.clamp(0.0, self.room_s);
        self.s += more;
        self.room_s -= more;
        if serves {
            self.serves_s += more;
        }
    }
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

/// \[NEW\] Local minutes of work before him at the local minute `minute`: he lays it down at the end of his hours (`shift`,
/// standard minutes) and for the meals in between (`Waking::work_hours`). One rule for the queue and for the days nobody
/// runs.
pub(crate) fn work_left(day: &Waking, shift: (u16, u16), minute: u32, day_minutes: u32) -> u32 {
    let now = i32::from(we_mind::person::work::to_std(minute, day_minutes));
    let to = |t: i32| (t - now).rem_euclid(DAY);
    let meals = day.meals_at().map(to).filter(|m| *m > 0);
    let std = meals.fold(to(i32::from(shift.1)), i32::min);
    (std as u32 * day_minutes).div_ceil(DAY as u32)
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
    // Whoever keeps the rites eats what others have over: without that there is no such work, whatever they know.
    if trade == RITES && crate::trade::keeps_rites(st, s.id).is_some_and(|n| n < 1.0) {
        return Some(false);
    }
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

/// So much of a ware as the stuff for it that lies in a settlement allows, kg; what the same trade makes first counts too.
fn stuff_kg(st: &WorldState, site: SiteId, trade: &str, work: &Work, left: u8) -> f64 {
    if !crate::trade::known(st, site) {
        return f64::INFINITY;
    }
    let metal = crate::trade::metal_in(work);
    let mut most = if metal > 0.0 && crate::trade::smelts(st, site) == Some(false) {
        crate::trade::metal_there(st, site) / metal
    } else {
        f64::INFINITY
    };
    for (input, per_kg) in &work.takes {
        let first = trades::works(trade).iter().find(|w| w.makes == *input);
        let made = first
            .filter(|_| left > 0)
            .map_or(0.0, |w| stuff_kg(st, site, trade, w, left - 1));
        let there =
            held_g(st, site, input) as f64 / G_PER_KG + crate::trade::held_kg(st, site, input);
        most = most.min((there + made) / per_kg);
    }
    most
}

/// What is asked today of every trade that is open or practised in a settlement. The use of a day and a part of what the
/// store lacks fall on those who make a ware, by their number; where nobody makes it, on each trade that could. Beside it
/// stands what the others would buy (`Asked::room_s`): everybody works at least as long as his living takes, as far as
/// somebody pays for it.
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
    let nameless = s.around.places.first().map_or(0.0, |p| p.people);
    let prices = crate::trade::prices(st, s.id);
    let food_price = prices.as_ref().map_or(1.0, |(food, _)| *food);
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
    for (_, a) in out.iter_mut().filter(|(t, _)| !serves(t)) {
        a.price = 0.0;
    }
    for (spec, (work, use_kg)) in uses() {
        let Some(row) = trades::ware(spec.as_str()).filter(|r| fire || !r.fired) else {
            continue;
        };
        let s_g = work.seconds / work.kg / G_PER_KG;
        let level = level_g(row, people);
        let lack = (level - held_g(st, s.id, spec) as f64).max(0.0);
        let today = use_kg * people as f64 * G_PER_KG + lack / MEND_DAYS;
        let makes = |t: &str| trades::makers(spec).iter().any(|m| m == t);
        let buys = crate::trade::buys_kg(st, s.id, spec) * G_PER_KG;
        // Nobody can tan what has no hide.
        let stuffs: BTreeMap<&str, f64> = (trades::makers(spec).iter())
            .filter(|t| out.contains_key(*t))
            .map(|t| (t.as_str(), stuff_kg(st, s.id, t, work, DEEP) * G_PER_KG))
            .collect();
        let price = prices
            .as_ref()
            .map_or(1.0, |(_, d)| d.price_of(spec.as_str()));
        for (trade, stuff) in &stuffs {
            let Some(a) = out.get_mut(*trade) else {
                continue;
            };
            // Of his works he does the one that pays best.
            let more = buys.min((stuff - today).max(0.0));
            if more > 0.0 {
                a.price = a.price.max(price);
                a.room_s += more * s_g;
            }
        }
        for (trade, part) in share(&out, &makes) {
            if let Some(a) = out.get_mut(&trade) {
                let stuff = stuffs.get(trade.as_str()).copied().unwrap_or(0.0);
                a.s += today.min(stuff) * s_g * part;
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
        let wild = on_wild(&trade);
        let more = (wild
            .then(|| crate::wild::kcal_h(st, s.id, &trade))
            .flatten())
        .map_or(1.0, |now| (base_h / now.max(1e-9)).min(LONG_HUNT));
        if let Some(a) = out.get_mut(&trade) {
            // What the barns have need not be sought in the wild, but whoever finds nothing better may.
            let there = wild
                .then(|| crate::trade::fed(st, s.id))
                .flatten()
                .unwrap_or(0.0);
            let seeks = food_s * more * part;
            a.s += seeks * (1.0 - there);
            a.serves_s += seeks * (1.0 - there);
            a.room_s += seeks * there;
            a.price = food_price / more;
            // Nobody buys game while the barns are full.
            if food_price >= 1.0 {
                a.room_s += food_s / people.max(1) as f64 * nameless;
            }
        }
    }
    let tier = s.tech.index() as u8;
    for j in &HouseholdPack::builtin().jobs {
        if j.first_tier <= tier && tier <= j.last_tier {
            if let Some(a) = out.get_mut(&j.occupation) {
                a.s += j.asks_s * people as f64;
                a.serves_s += j.asks_s * people as f64;
                a.room_s += j.asks_s * nameless;
                if j.asks_s > 0.0 {
                    a.price = a.price.max(1.0);
                }
            }
        }
    }
    let stint = stint_s(st, s, ids);
    // Whoever makes what is bought keeps at it; who lives on the wild first looks where his hands bring most (`needed`).
    for (trade, a) in out.iter_mut().filter(|(t, _)| !on_wild(t)) {
        a.sell(stint * f64::from(a.hands) - a.s, serves(trade));
    }
    if let (Some(a), Some(fed)) = (out.get_mut(RITES), crate::trade::keeps_rites(st, s.id)) {
        a.s = a.s.min(fed.floor() * grown_day_s(s));
        a.serves_s = a.s;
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
                price: food_price,
                ..Asked::default()
            };
        }
    }
    out
}

/// Whether a trade takes its food from the wild, which nobody keeps.
fn on_wild(trade: &str) -> bool {
    let food =
        |w: &Work| makeup::is_food(w.makes.as_str()) && trades::ware(w.makes.as_str()).is_none();
    trades::works(trade).iter().any(food)
}

/// Seconds a grown body works in a local day of a site.
fn grown_day_s(s: &SiteState) -> f64 {
    work_share(1.0 / 3.0) * f64::from(s.day_min()) * 60.0
}

/// Whether anybody knows what is asked of a trade: of those of the industrial tiers nobody does, and who has one gives it
/// all the hours he can.
fn told(trade: &str, a: &Asked) -> bool {
    a.s > 0.0 || trade == RITES || !trades::works(trade).is_empty()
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

/// Whether a trade lays no ware into a store: it serves, or feeds.
fn serves(trade: &str) -> bool {
    let makes = |w: &Work| trades::ware(w.makes.as_str()).is_some();
    !trades::works(trade).iter().any(makes)
}

/// Seconds that each of those who do a work gives it: as long as his living takes, but nobody sets out for less than
/// `A_START`.
fn stint_s(st: &WorldState, s: &SiteState, ids: &[PersonId]) -> f64 {
    let day_s = grown_day_s(s);
    let least = crate::trade::asks_s(st, s.id, crate::trade::earners(st, ids));
    least.unwrap_or(day_s).clamp(A_START * day_s, day_s)
}

/// \[NEW\] What one more pair of hands brings in a trade today against a whole `stint` of common work: as much of it as is
/// still asked for or bought, by its price and by what he can do.
fn brings(
    st: &WorldState,
    s: &SiteState,
    pid: PersonId,
    (trade, a): (&str, &Asked),
    stint: f64,
    at: Instant,
) -> f64 {
    let left = a.s + a.room_s - f64::from(a.hands) * stint;
    if left < f64::from(LEAST_WORK) * 60.0 {
        return 0.0;
    }
    let hours = st
        .people
        .get(pid)
        .map_or(0.0, |p| p.mind.trade_hours(trade, at.minute().0));
    let able = s
        .crafts
        .as_ref()
        .map_or(1.0, |_| hand(hours, crafts::trade_h(trade)));
    (left / stint).min(1.0) * able * a.price
}

/// \[NEW\] Where the hands of somebody bring most today, of the works that are open. None = nobody needs them.
fn needed(
    st: &WorldState,
    s: &SiteState,
    pid: PersonId,
    open: &[&'static JobSpec],
    all: &BTreeMap<String, Asked>,
    stint: f64,
    at: Instant,
) -> Option<String> {
    let rows = open.iter().filter_map(|j| {
        let a = all.get(&j.occupation)?;
        let much = brings(st, s, pid, (&j.occupation, a), stint, at);
        // Of two that bring the same the one that waits longer.
        (much > 0.0).then_some((much, a.s - f64::from(a.hands) * stint, &j.occupation))
    });
    rows.max_by(|a, b| {
        let by = a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
        by.then(b.2.cmp(a.2))
    })
    .map(|(_, _, t)| t.clone())
}

/// \[NEW\] The trade of a settlement in which one more pair of hands brings most. None = nothing is lacking.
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
    needed(st, s, pid, &open, &all, stint_s(st, s, ids), at)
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

/// \[NEW\] The beasts of a trade ask for so many seconds a day, whoever came to them.
pub fn beasts_ask(st: &mut WorldState, site: SiteId, trade: &str, asks: f64) {
    let looks = looks_s(st, site, trade);
    if let Some(s) = st.sites.get_mut(site) {
        s.round.ground_s.insert(trade.to_string(), asks + looks);
    }
}

/// \[NEW\] The beasts of a settlement gave so much food in so many days, kcal.
pub fn herd_fed(st: &mut WorldState, site: SiteId, kcal: f64, days: f64) {
    if let Some(s) = st.sites.get_mut(site) {
        let part = (days / HERD_DAYS).min(1.0);
        s.round.herd_kcal += (kcal / days - s.round.herd_kcal) * part;
    }
}

/// \[NEW\] Before anybody looked the ground of a trade took all the hours of so many hands.
pub fn worked_before(st: &mut WorldState, site: SiteId, trade: &str, hands: f64) {
    if let Some(s) = st.sites.get_mut(site) {
        let day_s = grown_day_s(s);
        s.round.ground_s.insert(trade.to_string(), hands * day_s);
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
    if a.level_s > 0.0 && serves + makes < A_START {
        makes = if a.waits(a.hands, day_s) {
            0.0
        } else {
            A_START
        };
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

/// Whether somebody can go to another work of his own will today.
fn free(st: &WorldState, or: &WorldOracles, pid: PersonId) -> bool {
    st.people.get(pid).is_some_and(|p| {
        let job = p.econ.job.as_ref().filter(|j| j.employed());
        p.control == ControlKind::Npc
            && p.scene_held.is_none()
            && p.ext.squad.is_none()
            && !p.on_road()
            && job.is_some_and(|j| !matches!(j.hirer, Party::Person(_)))
            && !crate::law::in_custody(st, pid)
            && !unfit(st, or, pid)
    })
}

/// Of those who live by a trade as many as it asks for stay with it, the best hands first; the others are free for the day.
/// Gives them with their trade, and leaves in `all` the hands that stay.
fn spare(
    st: &WorldState,
    or: &WorldOracles,
    s: &SiteState,
    ids: &[PersonId],
    all: &mut BTreeMap<String, Asked>,
    stint: f64,
    at: Instant,
) -> Vec<(PersonId, String)> {
    let mut of: BTreeMap<String, Vec<(f64, PersonId)>> = BTreeMap::new();
    for pid in ids.iter().filter(|p| free(st, or, **p)) {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        if let Some(job) = p.econ.job.as_ref() {
            let h = p.mind.trade_hours(&job.occupation, at.minute().0);
            of.entry(job.occupation.clone())
                .or_default()
                .push((h, *pid));
        }
    }
    let mut out = Vec::new();
    for (trade, mut who) in of {
        let Some(a) = all.get_mut(&trade).filter(|a| told(&trade, a)) else {
            continue;
        };
        who.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let others = a.hands - (who.len() as u32).min(a.hands);
        let waits = a.waits(1, grown_day_s(s)) && a.serves_s < f64::from(LEAST_WORK) * 60.0;
        let asks = if waits {
            0
        } else {
            (a.s / stint - 1e-6).ceil().max(0.0) as u32
        };
        let stay = asks.saturating_sub(others).min(who.len() as u32);
        a.hands = others + stay;
        let rest = who.into_iter().skip(stay as usize);
        out.extend(rest.map(|(_, pid)| (pid, trade.clone())));
    }
    out
}

/// \[NEW\] In the morning everybody belongs to his own trade; whom it does not need goes where his hands bring most
/// (`needed`), be it more of his own, and who finds nothing has nothing to do today: he is told of beside what is asked.
/// What he did most in a year is his trade (`Job::worked_a_day`).
fn go_where_needed(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    ids: &[PersonId],
    at: Instant,
) -> (BTreeMap<String, Asked>, BTreeSet<PersonId>) {
    let clock = st.sites.get(site).is_some_and(by_the_clock);
    for pid in ids {
        if clock || free(st, or, *pid) {
            let job = st.people.get_mut(*pid).and_then(|p| p.econ.job.as_mut());
            job.into_iter().for_each(Job::come_back);
        }
    }
    let mut idle: BTreeSet<PersonId> = BTreeSet::new();
    let Some(s) = st.sites.get(site) else {
        return (BTreeMap::new(), idle);
    };
    let open = open_works(st, s, ids, at);
    let mut all = asked(st, or, s, ids, &open, at);
    if clock {
        return (all, idle);
    }
    let stint = stint_s(st, s, ids);
    let mut go: Vec<(PersonId, String)> = Vec::new();
    for (pid, own) in spare(st, or, s, ids, &mut all, stint, at) {
        let Some(trade) = needed(st, s, pid, &open, &all, stint, at) else {
            idle.insert(pid);
            continue;
        };
        if let Some(a) = all.get_mut(&trade) {
            a.hands += 1;
            a.sell(f64::from(a.hands) * stint - a.s, serves(&trade));
        }
        if trade != own {
            go.push((pid, trade));
        }
    }
    let place = |trade: &str| {
        let mate = mate_of(st, ids, trade).and_then(|m| st.people.get(m));
        mate.and_then(|m| m.econ.job.as_ref()?.place)
    };
    let places: Vec<_> = go.iter().map(|(_, t)| place(t)).collect();
    for ((pid, trade), place) in go.iter().zip(places) {
        let job = st.people.get_mut(*pid).and_then(|p| p.econ.job.as_mut());
        if let Some(job) = job {
            job.go_to(trade, place);
        }
    }
    (all, idle)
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
    let (all, idle) = go_where_needed(st, or, site, &ids, at);
    let Some(s) = st.sites.get(site) else { return };
    let mut came: BTreeMap<&str, u32> = BTreeMap::new();
    let set: Vec<(PersonId, Option<Shift>)> = ids
        .iter()
        .filter_map(|pid| {
            let job = st.people.get(*pid)?.econ.job.as_ref()?;
            let a = all.get(&job.occupation).copied().unwrap_or_default();
            let nth = came.entry(job.occupation.as_str()).or_default();
            let turn = (std::mem::replace(nth, *nth + 1), day.0);
            let h = (job.employed() && !idle.contains(pid)).then(|| {
                if by_the_clock(s) {
                    clock_shift(st.seed, *pid, day, s.day_min())
                } else {
                    hours(st, or, s, *pid, job, &a, turn, at)
                }
            });
            Some((*pid, h.flatten()))
        })
        .collect();
    let (day_min, clock) = (f64::from(s.day_min()), by_the_clock(s));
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
        if !clock
            && hours.is_some()
            && job.employed()
            && job.worked_a_day(STD_YEAR_MIN as f64 / day_min)
        {
            (job.since, job.years) = (Some(day), Some(0.0));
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
