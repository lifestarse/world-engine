//! \[NEW\] Who buries the dead, when and how. A dead person who is a thing at a place gets a row
//! (`WorldState::burials`), and people of his settlement take him up: his household, those close to him, at last the
//! neighbours. Custom (`RiteOracle`) gives the order of the ways and the work of each, and nothing else: what becomes of
//! the body in the earth, under stones, on a pyre or in the water is a matter of the laws alone (`remains::shift`).
//!
//! A row is judged at its own instants, so the outcome does not depend on how an advance is split.
use crate::events::SimEvent;
use crate::hazards::place_id;
use crate::oracles::{GroundNow, WorldOracles};
use crate::state::{Burial, BurialPlan, ControlKind, Person, Pyre, Way, WorldState};
use crate::work::NoWork;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use we_contracts::items::ItemAt;
use we_contracts::lump::{Bed, Blaze, Lump, Shape, Sink};
use we_contracts::makeup;
use we_contracts::scales::Surface;
use we_contracts::space::Address;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::sched::Lod;
use we_core::time::{DayClock, Instant, LocalDay, LocalTime, Span};
use we_environ::dwelling::{is_stony, STONE_SLOPE_DEG};
use we_society::geo::Ground;

/// The numbers of the work at a grave: one file for this module and for the acts of the material crate.
const BURIAL_JSON: &str = include_str!("../../we-acts-material/data/burial.json");

/// Of burial.json, what decides when people come. The rest is read by `we_acts_material::grave`.
#[derive(Clone, Debug, Deserialize)]
struct Times {
    /// Work of one day, h.
    day_h: f64,
    /// How long the dead waits for his kin, h, and for the neighbours, days.
    wait_kin_h: f64,
    wait_neighbours_d: f64,
    /// Mass of a bearer, kg, and the most he moves as a share of it.
    bearer_kg: f64,
    most_load_of_bearer: f64,
}

/// Every way there is, in the order in which people without a known custom try them.
pub const WAYS: [Way; 5] = [
    Way::Inhume,
    Way::Cairn,
    Way::Cremate,
    Way::Water,
    Way::Expose,
];

static TIMES: OnceLock<Result<Times, String>> = OnceLock::new();

/// The embedded table, read once.
#[allow(clippy::panic)]
fn times() -> &'static Times {
    let read = || serde_json::from_str::<Times>(BURIAL_JSON).map_err(|e| e.to_string());
    match TIMES.get_or_init(read) {
        Ok(t) => t,
        Err(e) => panic!("the embedded burial table is invalid: {e}"),
    }
}

/// The standard minute of the day at which people begin.
const MORNING_STD_MIN: u16 = 480;
/// The most people who work at one grave, unless the dead is too heavy for them \[unverified\].
const MOST_HANDS: usize = 4;
/// Days until people try again when no way at all can be done \[unverified\].
const NO_WAY_DAYS: i64 = 7;
/// What a pyre leaves of bones.
const BONE_MINERAL: &str = "bone_mineral";
const HOUR_MS: f64 = 3_600_000.0;
const DAY_H: f64 = 24.0;
/// The frost in the ground is that of so many spells of so many days before \[unverified\].
const FROST_SPELLS: i64 = 6;
const FROST_SPELL_DAYS: i64 = 15;

/// Tools of digging, the best first, by the names of the rates of digging, with the things and counters that serve as
/// one. Without any of them people dig with their hands.
const TOOLS: [(&str, &[&str]); 3] = [
    ("dig_shovel", &["shovel", "spade"]),
    ("dig_hoe", &["hoe", "pick", "pickaxe", "crowbar"]),
    ("dig_stick", &["stick", "spear", "club"]),
];
const HANDS: &str = "hands";

/// The most people who bury a body of this mass: as many as it takes to move it, never fewer than `MOST_HANDS`.
pub fn most_hands(kg: f64) -> usize {
    let t = times();
    let bearers = (kg / (t.bearer_kg * t.most_load_of_bearer)).ceil();
    // The cast stops at the ends of the type and makes nothing of no number.
    MOST_HANDS.max(bearers as usize)
}

fn hours(h: f64) -> Span {
    Span::ms((h * HOUR_MS).round() as i64)
}

/// The first morning of a site at `from` or later.
fn morning(clock: &DayClock, from: Instant) -> Instant {
    let of = |day: LocalDay| {
        let minute = LocalTime::from_std(MORNING_STD_MIN, clock.day_minutes());
        clock
            .day_start(day)
            .saturating_add(Span::minutes(i64::from(minute)))
    };
    let day = clock.local(from).day;
    let today = of(day);
    if today >= from {
        today
    } else {
        of(LocalDay(day.0 + 1))
    }
}

/// How long people work in a day of this site.
fn workday(clock: &DayClock) -> Span {
    let share = (times().day_h / DAY_H).clamp(0.0, 1.0);
    let of_day = (clock.solar_day.as_ms() as f64 * share).round() as i64;
    Span::ms(hours(times().day_h).as_ms().min(of_day).max(1))
}

/// A person who has just been laid down as matter waits for his rite. Who lies at no known place waits for none.
pub(crate) fn due(st: &mut WorldState, dead: PersonId, at: Instant) {
    let Some(item) = crate::remains::remains_of(st, dead) else {
        return;
    };
    if st.items.place_of(item).is_none() || st.burials.contains_key(&dead) {
        return;
    }
    let Some(site) = st.people.get(dead).map(|p| p.core.site) else {
        return;
    };
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else {
        return;
    };
    let next = morning(&clock, at.saturating_add(hours(times().wait_kin_h)));
    let row = Burial {
        site,
        next,
        plan: None,
        pyre: Pyre::No,
    };
    st.burials.insert(dead, row);
}

/// Nobody has to bury him any more: somebody did, or his body is gone.
pub fn drop_row(st: &mut WorldState, dead: PersonId) {
    st.burials.remove(&dead);
}

/// Somebody has laid him on a fire by hand: whether that laid him away is seen when it is out.
pub fn on_pyre(st: &mut WorldState, dead: PersonId, by: PersonId, place: PlaceId, at: Instant) {
    let Some(site) = st.people.get(dead).map(|p| p.core.site) else {
        return;
    };
    let plan = BurialPlan {
        way: Way::Cremate,
        to: place,
        hands: vec![by],
        nameless: 0,
        begin: at,
        done: at,
        wood_kg: 0.0,
        stones_kg: 0.0,
        earth_m3: 0.0,
    };
    let row = Burial {
        site,
        next: at.saturating_add(hours(makeup::fire().pyre_h)),
        plan: Some(plan),
        pyre: Pyre::Lit,
    };
    st.burials.insert(dead, row);
}

/// The remains on a pyre that has had its time: the laws are asked what it left.
pub fn burnt_pyres(st: &WorldState) -> Vec<ItemId> {
    let lit = st.burials.iter().filter(|(_, b)| b.pyre == Pyre::Lit);
    let items = lit.filter_map(|(dead, _)| crate::remains::remains_of(st, *dead));
    items
        .filter(|i| pyre_until(st, *i).is_some_and(|t| t <= st.moment()))
        .collect()
}

/// Until when he lies on a pyre by his record; None = on none, or the laws have worked it out.
fn pyre_until(st: &WorldState, item: ItemId) -> Option<Instant> {
    let stays = &st.items.get(item)?.lump.as_ref()?.past;
    let pyres = stays
        .iter()
        .filter(|s| matches!(s.fire, Some(Blaze::Pyre { .. })));
    pyres.map(|s| s.until).max()
}

/// Whether there is more of the dead that rots than bones: a pyre that leaves that has laid nobody away.
fn has_flesh(lump: &Lump) -> bool {
    let burnable = &makeup::fire().burnable;
    let flesh: f64 = burnable.iter().map(|kind| lump.of(kind)).sum();
    flesh + lump.water_kg() > lump.of(BONE_MINERAL)
}

/// The next instant after `after` at which a burial has to be looked at.
pub fn next_due(st: &WorldState, after: Instant) -> Option<Instant> {
    st.burials
        .values()
        .map(|b| b.next)
        .filter(|t| *t > after)
        .min()
}

/// The burials up to `until`, each at its own instants, in time order (then by the dead).
pub(crate) fn settle(
    st: &mut WorldState,
    or: &WorldOracles,
    until: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    loop {
        let first = st.burials.iter().map(|(dead, b)| (b.next, *dead)).min();
        let Some((at, dead)) = first.filter(|(t, _)| *t <= until) else {
            return out;
        };
        let Some(row) = st.burials.remove(&dead) else {
            return out;
        };
        if let Some(mut row) = st.at_moment(at, |st| step(st, or, dead, row, at, &mut out)) {
            // Every look moves on, so this ends.
            row.next = row.next.max(at.saturating_add(Span::minutes(1)));
            st.burials.insert(dead, row);
        }
    }
}

/// One look at a row at its instant. None: there is nothing left to do.
fn step(
    st: &mut WorldState,
    or: &WorldOracles,
    dead: PersonId,
    mut row: Burial,
    at: Instant,
    out: &mut Vec<(Instant, SimEvent)>,
) -> Option<Burial> {
    let item = crate::remains::remains_of(st, dead)?;
    let it = st.items.get(item)?;
    if it.hidden && it.lump.as_ref()?.bed != Bed::Open {
        return None;
    }
    let held = !matches!(st.items.root(&it.at), Some(ItemAt::Place { .. }));
    let clock = st.sites.get(row.site)?.clock(st.epoch);
    let tomorrow = at.saturating_add(clock.solar_day);
    if or.rites.is_none() {
        out.extend(st.gap("sim.burial.no_custom", "world").map(|e| (at, e)));
        return None;
    }
    if row.pyre == Pyre::Lit {
        if crate::fires::burns(st, item) {
            row.next = tomorrow;
            return Some(row);
        }
        if let Some(end) = pyre_until(st, item) {
            // The laws are asked when the clock of the world stands still (`burnt_pyres`).
            if at < end.saturating_add(Span::std_days(NO_WAY_DAYS)) {
                row.next = end.max(tomorrow);
                return Some(row);
            }
            let gap = st.gap("sim.burial.pyre_unknown", format!("{dead:?}"));
            out.extend(gap.map(|e| (at, e)));
        }
        let flesh = st.items.get(item)?.lump.as_ref().is_some_and(has_flesh);
        match row.plan.take().filter(|_| !flesh) {
            Some(plan) => {
                out.push((at, buried(dead, item, row.site, plan, at)));
                return None;
            }
            None => row.pyre = Pyre::Failed,
        }
    }
    let mut plan = match row.plan.take() {
        Some(plan) => plan,
        None => {
            let lump = st.items.get(item).and_then(|it| it.lump.as_ref());
            let most = most_hands(lump.map_or(0.0, Lump::kg));
            // Who carries him has not laid him down yet.
            let hands = if held {
                Vec::new()
            } else {
                hands_for(st, or, dead, row.site, most, at)
            };
            let nameless = if held {
                0
            } else {
                townspeople(st, dead, row.site, most, at).min(most.saturating_sub(hands.len()))
            };
            if hands.is_empty() && nameless == 0 {
                row.next = tomorrow;
                return Some(row);
            }
            let long = st.people.get(dead).is_some_and(|d| waited_long(d, at));
            let mut ways = or
                .rites
                .as_ref()
                .map_or_else(Vec::new, |r| r.ways(st, or, row.site));
            if ways.is_empty() {
                let gap = st.gap("sim.burial.no_custom", format!("{:?}", row.site));
                out.extend(gap.map(|e| (at, e)));
            }
            // Custom only says what they would rather do. Where the land or their hands allow none of it, they do in the
            // end what can be done.
            let burn = row.pyre != Pyre::Failed && crate::fires::makes_fire(st, or, row.site);
            ways.retain(|w| burn || *w != Way::Cremate);
            if long || ways.is_empty() {
                let rest = WAYS.into_iter().filter(|w| burn || *w != Way::Cremate);
                let rest: Vec<Way> = rest.filter(|w| !ways.contains(w)).collect();
                ways.extend(rest);
            }
            match take_on(st, or, item, row.site, ways, (hands, nameless), &clock, at) {
                Ok(plan) => plan,
                Err(why) => {
                    // His own were too few, or custom cannot be kept here; the neighbours come yet.
                    if !long {
                        row.next = tomorrow;
                        return Some(row);
                    }
                    out.extend(st.gap(why, format!("{:?}", row.site)).map(|e| (at, e)));
                    row.next = at.saturating_add(Span::ms(clock.solar_day.as_ms() * NO_WAY_DAYS));
                    return Some(row);
                }
            }
        }
    };
    plan.hands
        .retain(|h| st.people.get(*h).is_some_and(|p| lives(p, at)));
    if plan.hands.is_empty() && plan.nameless == 0 {
        row.next = tomorrow;
        return Some(row);
    }
    if at >= plan.done {
        if held {
            plan.done = tomorrow;
            row.next = tomorrow;
            row.plan = Some(plan);
            return Some(row);
        }
        return lay_away(st, dead, item, row, plan, at, out);
    }
    let day = workday(&clock);
    let left = plan.done.since(at);
    let today = if left <= day { left } else { day };
    spend(st, or, item, row.site, &plan, &clock, at, today);
    row.next = if left <= day { plan.done } else { tomorrow };
    row.plan = Some(plan);
    Some(row)
}

fn lives(p: &Person, at: Instant) -> bool {
    p.core.born <= at && p.core.dies > at
}

/// Whether somebody of the settlement can take part: grown up, alive then, free, and not driven from outside.
fn able(st: &WorldState, or: &WorldOracles, pid: PersonId, site: SiteId, at: Instant) -> bool {
    let Some(p) = st.people.get(pid) else {
        return false;
    };
    let grown = || {
        p.core.age_years(at)
            >= crate::life::kind_or_human(or, p.core.species)
                .timing
                .adult_y
    };
    p.is_at(site)
        && lives(p, at)
        && p.control == ControlKind::Npc
        && p.scene_held.is_none()
        && p.ext.squad.is_none()
        && grown()
        && !crate::law::in_custody(st, pid)
        && !crate::work::unfit(st, or, pid)
}

/// Who comes to bury him: his household, else those close to him, and once he has waited too long the nearest
/// neighbours.
fn hands_for(
    st: &WorldState,
    or: &WorldOracles,
    dead: PersonId,
    site: SiteId,
    most: usize,
    at: Instant,
) -> Vec<PersonId> {
    let Some(d) = st.people.get(dead) else {
        return Vec::new();
    };
    let ready: Vec<PersonId> = st
        .people
        .iter()
        .filter(|(id, p)| *id != dead && p.is_at(site) && lives(p, at))
        .map(|(id, _)| id)
        .filter(|id| able(st, or, *id, site, at))
        .collect();
    if ready.is_empty() {
        return ready;
    }
    // A new head may stand over the household since, so its roof counts too.
    let of_house = |id: &PersonId| {
        crate::household::same_household(st, *id, dead)
            || crate::household::same_dwelling(st, *id, dead)
    };
    let mut hands: Vec<PersonId> = ready.iter().copied().filter(of_house).collect();
    if hands.is_empty() {
        let close = crate::estate::mourners(st, or, dead, at);
        hands = ready
            .iter()
            .copied()
            .filter(|id| close.contains_key(id))
            .collect();
    }
    // One who is left alone with him cannot always carry him: after so long the neighbours help, the nearest first.
    if hands.len() < most && waited_long(d, at) {
        let mut near: Vec<PersonId> = ready.into_iter().filter(|id| !hands.contains(id)).collect();
        near.sort_by_key(|id| {
            let of = st.people.get(*id).and_then(|p| p.ext.address);
            (apart(d.ext.address, of), *id)
        });
        hands.extend(near);
    }
    hands.truncate(most);
    hands
}

/// Whether he has waited so long that the neighbours come.
fn waited_long(dead: &Person, at: Instant) -> bool {
    at >= dead
        .core
        .dies
        .saturating_add(hours(times().wait_neighbours_d * DAY_H))
}

/// How many of the townspeople without a name come when he has waited too long.
fn townspeople(st: &WorldState, dead: PersonId, site: SiteId, most: usize, at: Instant) -> usize {
    if !st.people.get(dead).is_some_and(|d| waited_long(d, at)) {
        return 0;
    }
    let all = st.sites.get(site).map_or(0, |s| s.population);
    let nameless = all.saturating_sub(u64::from(crate::vital::named_living(st, site, at)));
    usize::try_from(nameless).map_or(most, |n| n.min(most))
}

/// How far two addresses lie apart, as an order: by streets, then houses, then flats. Unknown ones come last.
fn apart(a: Option<Address>, b: Option<Address>) -> (u32, u32, u32) {
    let (Some(a), Some(b)) = (a, b) else {
        return (u32::MAX, 0, 0);
    };
    let flat = |x: Address| x.flat.unwrap_or(0);
    (
        a.street.abs_diff(b.street),
        a.house.abs_diff(b.house),
        flat(a).abs_diff(flat(b)),
    )
}

/// The best tool of digging that these people have, by the name of its rate.
fn tool_of(st: &WorldState, hands: &[PersonId]) -> &'static str {
    let mut have: BTreeSet<&str> = BTreeSet::new();
    for pid in hands {
        have.extend(
            st.items
                .carried(ActorId::Person(*pid))
                .iter()
                .map(|it| it.spec.as_str()),
        );
        if let Some(p) = st.people.get(*pid) {
            let counted = p.econ.stock.0.iter().filter(|(_, n)| **n > 0);
            have.extend(counted.map(|(good, _)| good.as_str()));
        }
    }
    TOOLS
        .iter()
        .find(|(_, words)| words.iter().any(|w| have.contains(w)))
        .map_or(HANDS, |(rate, _)| *rate)
}

/// How deep the open ground of a site is frozen, m, by the frost of the days before that no thaw since has taken back.
/// None = the weather is unknown.
pub fn frost_m(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<f64> {
    let s = st.sites.get(site)?;
    let mut frost = 0.0f64;
    for back in (0..FROST_SPELLS).rev() {
        let t = at.saturating_add(Span::std_days(-back * FROST_SPELL_DAYS));
        let air_c = crate::sky::day_air(or, s.lat, s.lon, s.day_min(), t)?;
        frost = (frost - air_c * FROST_SPELL_DAYS as f64).max(0.0);
    }
    Some(we_environ::ground::frost_depth_m(frost))
}

/// The ground of a site as who buries finds it, the people off screen and a character alike. Frost that nobody knows
/// counts as none.
pub fn ground_now(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Option<GroundNow> {
    let mud = crate::sky::outside_ground(st, or, site, at)
        .is_some_and(|g| g.surface == Some(Surface::Mud));
    Some(GroundNow {
        frost_m: frost_m(st, or, site, at).unwrap_or(0.0),
        mud,
        field_m: crate::homes::field_road_m(st, site),
        ..ground_of(st.sites.get(site)?)
    })
}

/// \[NEW\] The same in an ordinary season: neither frost nor mud.
pub fn ground_of(s: &crate::state::SiteState) -> GroundNow {
    GroundNow {
        frost_m: 0.0,
        mud: false,
        stones: s
            .hazard_site
            .as_ref()
            .is_some_and(|h| is_stony(Some(h.biome)) || h.slope_deg > STONE_SLOPE_DEG),
        wood: s.ground.contains(&Ground::Wood),
        water: s.ground.contains(&Ground::Water),
        open: true,
        field_m: crate::homes::FIELD_ROAD_M,
    }
}

/// They choose the first of the ways that can be done here, and begin. Err = the gap: none can be done.
#[allow(clippy::too_many_arguments)]
fn take_on(
    st: &WorldState,
    or: &WorldOracles,
    item: ItemId,
    site: SiteId,
    ways: Vec<Way>,
    (hands, nameless): (Vec<PersonId>, usize),
    clock: &DayClock,
    at: Instant,
) -> Result<BurialPlan, &'static str> {
    const NO_WAY: &str = "sim.burial.no_way";
    let rites = or.rites.as_ref().ok_or("sim.burial.no_custom")?;
    let body = st
        .items
        .get(item)
        .and_then(|it| it.lump.as_ref())
        .ok_or(NO_WAY)?;
    let ground = ground_now(st, or, site, at).ok_or(NO_WAY)?;
    let tool = tool_of(st, &hands);
    let n = u32::try_from(hands.len() + nameless).unwrap_or(1);
    let (way, need) = ways
        .into_iter()
        .find_map(|way| {
            let need = rites.need(way, body, &ground, tool, n).ok()?;
            (need.hours.is_finite() && need.hours >= 0.0).then_some((way, need))
        })
        .ok_or(NO_WAY)?;
    let key = match way {
        Way::Water => "water",
        Way::Inhume | Way::Cairn | Way::Cremate | Way::Expose => "field",
    };
    Ok(BurialPlan {
        way,
        to: place_id(st.seed, site, key),
        hands,
        nameless,
        begin: at,
        done: done_at(clock, at, hours(need.hours / f64::from(n.max(1)))),
        wood_kg: need.wood_kg,
        stones_kg: need.stones_kg,
        earth_m3: need.earth_m3,
    })
}

/// When work of this length is done that begins at `at` and goes on at the same hour of the days after.
fn done_at(clock: &DayClock, at: Instant, work: Span) -> Instant {
    let (day, work) = (workday(clock).as_ms(), work.as_ms().max(1));
    let nights = (work - 1) / day;
    at.saturating_add(Span::ms(clock.solar_day.as_ms().saturating_mul(nights)))
        .saturating_add(Span::ms(work - nights * day))
}

/// A day of the work: the effort of those who do it, their time, and their own work that waits.
#[allow(clippy::too_many_arguments)]
fn spend(
    st: &mut WorldState,
    or: &WorldOracles,
    item: ItemId,
    site: SiteId,
    plan: &BurialPlan,
    clock: &DayClock,
    at: Instant,
    today: Span,
) {
    let Some(lod) = st.sites.get(site).map(|s| s.lod) else {
        return;
    };
    // How hard the work is does not depend on the ground: one on which every way can be done.
    let easy = GroundNow {
        frost_m: 0.0,
        mud: false,
        stones: true,
        wood: true,
        water: true,
        open: true,
        field_m: crate::homes::FIELD_ROAD_M,
    };
    let n = u32::try_from(plan.hands.len() + plan.nameless).unwrap_or(1);
    let met = st
        .items
        .get(item)
        .and_then(|it| it.lump.as_ref())
        .and_then(|body| {
            let rites = or.rites.as_ref()?;
            let tool = tool_of(st, &plan.hands);
            Some(rites.need(plan.way, body, &easy, tool, n).ok()?.met)
        })
        .filter(|m| m.is_finite() && *m >= 1.0);
    let minutes = today.as_minutes_ceil();
    let until = at.saturating_add(today).minute().0;
    let day = clock.local(at).day;
    for pid in &plan.hands {
        let mut old = None;
        if let Some(p) = st.people.get_mut(*pid) {
            // Nobody steps the body of who lives in a Statistical site: his effort would pile up for years.
            if let Some(met) = met.filter(|_| lod != Lod::Statistical && p.body.is_some()) {
                p.ext.met_min += (met * 10.0 * minutes as f64).round() as i64;
                p.ext.met_cover_min += minutes;
            }
            if p.econ.job.is_some() {
                p.ext.no_work = Some((day, NoWork::Burial));
            }
            if matches!(lod, Lod::Active | Lod::Scene) && p.plan.busy_until < until {
                old = Some(p.plan.busy_until);
                p.plan.busy_until = until;
            }
        }
        if old.is_some() {
            st.schedule_wake(*pid, old);
        }
    }
}

/// The work is done: he lies where custom wants him. What the pyre leaves of him, the laws say, so who lies on one
/// keeps his row.
fn lay_away(
    st: &mut WorldState,
    dead: PersonId,
    item: ItemId,
    row: Burial,
    plan: BurialPlan,
    at: Instant,
    out: &mut Vec<(Instant, SimEvent)>,
) -> Option<Burial> {
    let bed = match plan.way {
        Way::Inhume => Bed::Ground,
        Way::Cairn => Bed::Stones,
        Way::Cremate | Way::Water | Way::Expose => Bed::Open,
    };
    // The wood of a pyre stood in the woods around: with less of it he burns less.
    let fuel = (plan.way == Way::Cremate)
        .then(|| pyre(crate::woods::fell(st, row.site, plan.wood_kg), at))
        .flatten();
    if plan.way == Way::Cremate && fuel.is_none() {
        out.extend(
            st.gap("sim.burial.no_fuel", format!("{dead:?}"))
                .map(|e| (at, e)),
        );
        return None;
    }
    let wood = fuel.as_ref().map(|f| f.stuff.clone());
    if let Some(wood) = &wood {
        st.matter_out.came(Sink::Grown, wood);
    }
    let out_at = at.saturating_add(hours(makeup::fire().pyre_h));
    let fire = fuel.map(|fuel| {
        (
            Blaze::Pyre {
                fuel: Box::new(fuel),
            },
            out_at,
        )
    });
    if !crate::remains::shift(st, item, plan.to, bed, fire, at) {
        if let Some(wood) = &wood {
            st.to_ground(Some(plan.to), wood);
        }
        out.extend(
            st.gap("sim.burial.no_place", format!("{dead:?}"))
                .map(|e| (at, e)),
        );
        return None;
    }
    if wood.is_some() {
        return Some(Burial {
            next: out_at,
            plan: Some(plan),
            pyre: Pyre::Lit,
            ..row
        });
    }
    out.push((at, buried(dead, item, row.site, plan, at)));
    None
}

fn buried(dead: PersonId, item: ItemId, site: SiteId, plan: BurialPlan, at: Instant) -> SimEvent {
    SimEvent::Buried {
        who: dead,
        item,
        site,
        way: plan.way,
        place: plan.to.to_string(),
        hands: plan.hands,
        begin: plan.begin,
        at,
    }
}

/// So much wood, stacked and lit on all sides. None for no wood.
fn pyre(kg: f64, at: Instant) -> Option<Lump> {
    let fire = makeup::fire();
    let row = makeup::of(&fire.stack_spec)?;
    let mut fuel = Lump::of_spec(&fire.stack_spec, kg, None, at)?;
    fuel.shape = Shape::stack(fuel.kg(), row.stick_m?, row.inner_k);
    fuel.alight = fire.laid_alight;
    Some(fuel)
}
