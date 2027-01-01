//! Wide hazards (w1 3.28): the damage of the homes and buildings of a site and its repair, who lost a home, and
//! the news of a hazard: who saw it and who only heard of it. The hazards themselves, the fires of homes among
//! them, are drawn into the ledger of the site and strike there at their own minute (`hazards`, DECISIONS 63, 65);
//! what they do to homes and what is told of them lands here.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::hazards::{site_places, stand_of, Stand};
use crate::homes;
use crate::oracles::WorldOracles;
use crate::state::{Person, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, Party};
use we_contracts::larder::market;
use we_contracts::scales::MemorySource;
use we_contracts::space::Address;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{DayClock, Instant, LocalDay, Span};
use we_core::units::Money;
use we_hazards::local::{self as hz, Strength};
use we_mind::person::money::Housing;
use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};

/// Remembered news keys (w1 3.28: last 512).
pub const KEEP_TOLD: usize = 512;
/// \[NEW\] Work of the repair by damage level 0..4, hundredths of a person-day: the HAZUS damage ratios 2, 10, 50 and
/// 100 % of 300 person-days for a dwelling \[unverified\]. Hundredths, so that every sum is a whole number and no split
/// of a skip can round differently.
pub const REPAIR_WORK: [i64; 5] = [0, 600, 3_000, 15_000, 30_000];
/// \[NEW\] What one crew does in a day: six people at one building, hundredths of a person-day \[unverified\].
pub const CREW_DAY: i64 = 600;
/// \[NEW\] 2 % of the people of a town build: hundredths of a person-day per head and day \[unverified\].
pub const BUILDERS_PER_HEAD: i64 = 2;

/// A person whose home was lost (w1 3.18.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Displaced {
    pub day: LocalDay,
    pub cause: String,
    pub from: Address,
    /// \[NEW\] The home place that was lost (`ext.home` at that moment). `ext.home` keeps naming it
    /// until the place graph is rebuilt or the next home is lost too (`hazards::home_on`). None = the
    /// person had no home place.
    pub home: Option<PlaceId>,
    /// \[NEW\] The instant of the loss: from it on the home is not his any more.
    pub at: Instant,
}

/// Damage of one address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Damage {
    pub level: u8,
    pub day: LocalDay,
    pub cause: String,
    /// \[NEW\] The instant of the damage.
    pub at: Instant,
}

/// \[NEW\] News told at the site: the fact key and the weight of what was told (`rank`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub key: String,
    pub rank: u8,
}

/// \[NEW\] The repair of one damaged building.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    /// Day of the last damage; work starts on the day after.
    pub day: LocalDay,
    /// Work left, hundredths of a person-day.
    pub left: i64,
    /// Damaged places of the building.
    pub places: BTreeSet<PlaceId>,
    /// Its address (`Address` Display form), the key of its row in `WideState.damage`.
    pub address: Option<String>,
    /// The day on which it became usable again.
    pub opened: Option<LocalDay>,
}

/// Wide-hazard state of a site.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WideState {
    /// Damage by address (`Address` Display form) of the homes a hazard brought down or burnt. Rows at
    /// `DISPLACE_LEVEL` or above are ruins nobody is housed in (`homes::plan`).
    pub damage: BTreeMap<String, Damage>,
    pub told: Vec<Told>,
    /// \[NEW\] Open repairs by building: a home by its home place, any other building by its outermost place.
    pub repair: BTreeMap<PlaceId, Repair>,
    /// \[NEW\] The last local day whose repair work is done.
    pub repaired_to: Option<LocalDay>,
}

/// \[NEW\] How far the sight of an event reaches.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// One building: its people see it, and who is awake in a place next to it.
    Place(PlaceId),
    /// The whole site at once; `wakes`: it wakes who sleeps.
    Site { wakes: bool },
    /// The whole site over days: everybody there sees it.
    Slow,
    /// Nobody sees it, it is only talked about.
    Hearsay,
}

/// \[NEW\] One piece of news of a hazard.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct News<'a> {
    pub kind: &'a str,
    /// The local day of the event, part of the fact key.
    pub day: LocalDay,
    pub happened: Instant,
    pub strength: Option<Strength>,
    /// The address it happened at, when it happened at one.
    pub address: Option<Address>,
    pub reach: Reach,
}

/// Weight of a strength: 1 light, 2 middling or unknown, 3 great.
fn rank(s: Option<Strength>) -> u8 {
    match s {
        Some(Strength::Weak | Strength::Small) => 1,
        None | Some(Strength::Strong) => 2,
        Some(Strength::Terrible | Strength::Large) => 3,
    }
}

/// Importance of news by its weight \[unverified\].
fn importance(rank: u8) -> f64 {
    match rank {
        0 | 1 => 0.4,
        2 => 0.7,
        _ => 0.9,
    }
}

fn strength_name(s: Strength) -> &'static str {
    match s {
        Strength::Weak => "weak",
        Strength::Strong => "strong",
        Strength::Terrible => "terrible",
        Strength::Small => "small",
        Strength::Large => "large",
    }
}

/// Whether somebody slept at `t`, on a day he was stepped through (`lived`) or on one nobody stepped him.
fn asleep_then(p: &Person, clock: &DayClock, t: Instant, lived: bool) -> bool {
    match p.body.as_ref().filter(|_| lived) {
        // The last sleep stays on record after it ends, so this also answers for the night just past.
        Some(b) => b
            .needs
            .sleep
            .asleep_at(b.now_min() - p.cursor.since(t).as_seconds_f64() / 60.0),
        // Nobody stepped him: the night is the first third of the local day (`daily::live_until`).
        None => {
            let l = clock.local(t);
            3 * i64::from(l.minute) < i64::from(l.day_minutes)
        }
    }
}

/// \[NEW\] Tells the people of a site of a hazard (w1 3.28): who saw it knows it at once (`Seen`, 0.9, dated when it
/// happened), the others hear of it (`Heard` from somebody, 0.6 \[unverified\], dated `at`), who is away learns
/// nothing here. The fact is `hazard.{kind}.c{cell}n{nth}.d{day}` and ends with the address or the place of an event
/// that has one, so the events of two towns, two days or two houses are different facts. Each is told once; a
/// stronger event under the same key (the second quake of a day) is told again and takes the place of the first in
/// the minds of all. `lived`: the people of the site were stepped through the hour of the event. A fact key the
/// ledger cannot hold, an unknown site and a resident who could not learn the fact are `sim.wide.rumor` gaps; a
/// refused key is not remembered as told.
pub fn tell(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    news: &News<'_>,
    at: Instant,
    lived: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let kind = news.kind;
    let mut key = format!(
        "hazard.{kind}.c{}n{}.d{}",
        site.cell.0, site.nth, news.day.0
    );
    match (news.address, news.reach) {
        (Some(a), _) => key.push_str(&format!(".{a}")),
        (None, Reach::Place(p)) => key.push_str(&format!(".{p}")),
        _ => {}
    }
    let fact = match we_contracts::keys::FactId::new(key.clone()) {
        Ok(f) => f,
        Err(e) => {
            out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:{e}")));
            return out;
        }
    };
    let weight = rank(news.strength);
    let Some(s) = st.sites.get_mut(site) else {
        out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:unknown site")));
        return out;
    };
    let clock = s.clock(st.epoch);
    let raised = match s.wide.told.iter().position(|t| t.key == key) {
        Some(i) if s.wide.told[i].rank >= weight => return out,
        Some(i) => {
            s.wide.told[i].rank = weight;
            true
        }
        None => {
            s.wide.told.push(Told { key, rank: weight });
            let extra = s.wide.told.len().saturating_sub(KEEP_TOLD);
            s.wide.told.drain(0..extra);
            false
        }
    };
    let mut value: BTreeMap<String, Value> = BTreeMap::new();
    value.insert("kind".to_string(), Value::text(kind));
    value.insert("cell".to_string(), Value::Int(i64::from(site.cell.0)));
    value.insert("nth".to_string(), Value::Int(i64::from(site.nth)));
    let known = [
        ("site", s.name.clone()),
        ("address", news.address.map(|a| a.to_string())),
        (
            "strength",
            news.strength.map(|x| strength_name(x).to_string()),
        ),
    ];
    value.extend(
        known
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k.to_string(), Value::text(v)))),
    );
    let value = Value::Map(value);
    let graph = or.place_graph(site);
    // The homes as they were when it happened: who lost his by this very event was still in it.
    let before = news.happened.saturating_add(Span::ms(-1));
    let places = site_places(st, graph, site, before);
    let building = |id: PlaceId| {
        places
            .binary_search_by_key(&id, |p| p.id)
            .ok()
            .and_then(|i| places[i].home)
            .unwrap_or(id)
    };
    let mut told: Vec<(PersonId, bool)> = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let stepped = lived && p.ext.acts_from <= news.happened;
        let stand = stand_of(
            st,
            graph,
            &places,
            pid,
            before,
            stepped.then_some(news.happened),
        );
        if matches!(stand, Stand::Away) {
            continue;
        }
        let awake = || !asleep_then(p, &clock, news.happened, stepped);
        let seen = match news.reach {
            Reach::Slow => true,
            Reach::Hearsay => false,
            Reach::Site { wakes } => wakes || awake(),
            Reach::Place(at_place) => match stand {
                Stand::In(spot) => {
                    let burning = building(at_place);
                    let beside = || {
                        graph.is_some_and(|g| {
                            g.neighbors(spot.id)
                                .iter()
                                .any(|(n, _)| building(*n) == burning)
                        })
                    };
                    building(spot.id) == burning || (beside() && awake())
                }
                _ => false,
            },
        };
        told.push((pid, seen));
    }
    for (pid, seen) in told {
        let who = ActorId::Person(pid);
        let t = if seen { news.happened } else { at };
        let mut l = Learn::new(fact.clone(), value.clone(), t).with_imp(importance(weight));
        l = if seen {
            l.with_conf(0.9)
        } else {
            l.with_conf(0.6)
                .with_source(MemorySource::Heard)
                .with_from(Provenance::One(TellerRef::known(PersonRef::Someone)))
        };
        if raised {
            l.supersedes = st.knowledge.belief(who, &fact, t).map(|b| b.record.id);
        }
        if let Err(e) = st.knowledge.learn(who, l) {
            out.extend(st.gap("sim.wide.rumor", format!("{pid:?}:{kind}:{e}")));
        }
    }
    out.push(SimEvent::HazardTold { site, fact });
    out
}

/// The fires of the homes of a site on one local day with a given chance per home, for scenarios and tests; the
/// daily step draws them from the weather of the day instead. The day ends at `at`; each fire is drawn by the dice of
/// the site, enters its ledger and strikes at its own minute by the one path of all hazards
/// (`hazards::strike_one`).
pub fn house_fires(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    p_day: f64,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some((len, day_min)) = st
        .sites
        .get(site)
        .map(|s| (s.local_day.len, i64::from(s.day_min())))
        .filter(|_| p_day > 0.0)
    else {
        return out;
    };
    let lived = crate::hazards::was_lived(st, site, at);
    if let Err(gap) = crate::hazards::site_facts(st, or, site) {
        return gap.into_iter().collect();
    }
    let start = at.saturating_add(-len);
    let hearths = crate::hazards::hearths_of(st, or, site, start);
    let mut fires = hz::house_fires(
        day.0,
        &hearths,
        p_day,
        day_min,
        &crate::hazards::site_dice(st.seed, site),
    );
    fires.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));
    for ev in fires {
        let Some(ledger) = st.sites.get_mut(site).map(|s| &mut s.hazards) else {
            break;
        };
        if ledger.done.contains(&ev.id) || ledger.events.iter().any(|e| e.id == ev.id) {
            continue;
        }
        ledger.events.push(ev.clone());
        out.extend(crate::hazards::strike_one(
            st,
            or,
            site,
            &ev,
            start.saturating_add(Span::minutes(ev.minute)),
            lived,
            true,
        ));
    }
    out
}

/// The damage level a building with `left` work to do still has.
fn level_of(left: i64) -> u8 {
    REPAIR_WORK
        .iter()
        .position(|w| left <= *w)
        .unwrap_or(REPAIR_WORK.len() - 1) as u8
}

/// One day of work: oldest damage first, one crew per building, as far as the builders of the town reach.
/// `cap`: the most that is done at a building for want of money. Returns the work done by building.
fn work_day(
    jobs: &mut BTreeMap<PlaceId, Repair>,
    day: LocalDay,
    mut labour: i64,
    cap: &BTreeMap<PlaceId, i64>,
) -> Vec<(PlaceId, i64)> {
    let mut order: Vec<(LocalDay, PlaceId)> = jobs
        .iter()
        .filter(|(_, r)| r.day < day && r.left > 0)
        .map(|(b, r)| (r.day, *b))
        .collect();
    order.sort_unstable();
    let mut done = Vec::new();
    for (_, b) in order {
        let Some(r) = jobs.get_mut(&b) else { continue };
        let w = r
            .left
            .min(CREW_DAY)
            .min(labour)
            .min(cap.get(&b).copied().unwrap_or(i64::MAX))
            .max(0);
        if w == 0 {
            continue;
        }
        let closed = level_of(r.left) >= hz::DISPLACE_LEVEL;
        r.left -= w;
        labour -= w;
        if closed && level_of(r.left) < hz::DISPLACE_LEVEL {
            r.opened = Some(day);
        }
        done.push((b, w));
    }
    done
}

/// The work the builders of a town do in a day, hundredths of a person-day.
fn labour_of(st: &WorldState, site: SiteId) -> i64 {
    let people = st
        .sites
        .get(site)
        .map_or(0, |s| s.population)
        .max(st.residents(site).len() as u64);
    i64::try_from(people)
        .unwrap_or(i64::MAX / BUILDERS_PER_HEAD)
        .saturating_mul(BUILDERS_PER_HEAD)
}

/// \[NEW\] The repair of the damaged buildings of a site up to the local day `day`, day by day from the last one that is
/// done, so a skip settled in one call leaves what its days one by one would have. The labour of all these days is
/// that of the people the site has now. Nobody moves back by himself: a repaired house is an address that is free
/// again (`homes`).
pub fn repair(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get_mut(site) else {
        return out;
    };
    let first = s
        .wide
        .repaired_to
        .map(|d| d.0 + 1)
        .or_else(|| s.wide.repair.values().map(|r| r.day.0 + 1).min())
        .unwrap_or(day.0);
    s.wide.repaired_to = Some(s.wide.repaired_to.map_or(day, |d| d.max(day)));
    for d in first..=day.0 {
        if st.sites.get(site).is_none_or(|s| s.wide.repair.is_empty()) {
            break;
        }
        out.extend(repair_day(st, or, site, LocalDay(d), at));
    }
    out
}

/// Who pays for the repair of a building that is still lived in: the owner of the home at its address. None: a
/// rented or empty one, a workplace or a ruin, which its landlord or master outside the simulation repairs.
fn payer_of(st: &WorldState, site: SiteId, r: &Repair) -> Option<PersonId> {
    let address = r
        .address
        .as_deref()
        .filter(|_| level_of(r.left) < hz::DISPLACE_LEVEL)
        .and_then(Address::parse)?;
    homes::residents_of(st, site, &address)
        .into_iter()
        .find(|p| {
            crate::household::purse_head(st, *p).is_none()
                && st
                    .people
                    .get(*p)
                    .and_then(|p| p.econ.home.as_ref())
                    .is_some_and(|h| h.housing == Housing::Owned)
        })
}

/// One local day of `repair`. A hundredth of a person-day costs what the work of it brings in a month of work. An owner builds with what he has above a tenth of that income, the purse of who has no trade; with
/// less the work waits.
fn repair_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let labour = labour_of(st, site);
    let Some(s) = st.sites.get_mut(site) else {
        return out;
    };
    let days = market().month_work_s / market().workday_s;
    let (income, per_income) = (s.ref_income.0.max(0), (100.0 * days).round() as i64);
    let mut jobs = std::mem::take(&mut s.wide.repair);
    let payers: BTreeMap<PlaceId, PersonId> = jobs
        .iter()
        .filter(|_| income > 0)
        .filter_map(|(b, r)| payer_of(st, site, r).map(|p| (*b, p)))
        .collect();
    // Who owns two damaged homes has one purse for both.
    let mut free: BTreeMap<PersonId, i64> = payers
        .values()
        .filter_map(|p| {
            st.people
                .get(*p)
                .map(|x| (*p, (x.econ.wallet.cash.0 - income / 10).max(0)))
        })
        .collect();
    let mut cap = BTreeMap::new();
    for (b, p) in &payers {
        let purse = free.entry(*p).or_insert(0);
        let work = i64::try_from(i128::from(*purse) * i128::from(per_income) / i128::from(income))
            .unwrap_or(i64::MAX)
            .min(CREW_DAY);
        *purse -= work * income / per_income;
        cap.insert(*b, work);
    }
    // Nobody builds with nothing: the work goes as far as the matter for it.
    for (b, r) in &jobs {
        let most = cap.get(b).copied().unwrap_or(CREW_DAY);
        cap.insert(
            *b,
            crate::fabric::can_build(st, *b, r.left, most.min(r.left)),
        );
    }
    let done = work_day(&mut jobs, day, labour, &cap);
    let till = crate::prices::till(st, site);
    for (b, w) in done {
        if let Some(r) = jobs.get(&b) {
            crate::fabric::build_in(st, b, r.left, at);
        }
        if let Some(p) = payers.get(&b) {
            let amount = w * income / per_income;
            if amount > 0 {
                match apply_effects(
                    st,
                    or,
                    &[Effect::Money {
                        from: Party::Person(*p),
                        to: till,
                        amount: Money(amount),
                    }],
                    None,
                    at,
                ) {
                    Ok(ev) => out.extend(ev),
                    Err(e) => out.extend(st.gap("sim.wide.repair", format!("{p:?}:{e}"))),
                }
            }
        }
        let (Some(r), Some(s)) = (jobs.get(&b), st.sites.get_mut(site)) else {
            continue;
        };
        let level = level_of(r.left);
        for place in &r.places {
            if let Some(d) = s.hazards.damage.get_mut(place).filter(|d| d.level > level) {
                d.level = level;
            }
            if s.hazards.damage.get(place).is_some_and(|d| d.level == 0) {
                s.hazards.damage.remove(place);
            }
        }
        if let Some(a) = &r.address {
            if let Some(d) = s.wide.damage.get_mut(a).filter(|d| d.level > level) {
                d.level = level;
            }
            if s.wide.damage.get(a).is_some_and(|d| d.level == 0) {
                s.wide.damage.remove(a);
            }
        }
        if r.opened == Some(day) {
            // who lives there next can lose it again
            s.hazards.displaced.retain(|_, d| d.home != Some(b));
            s.hazards.fled.retain(|_, d| d.home != Some(b));
        }
        if r.left <= 0 {
            jobs.remove(&b);
        }
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.wide.repair = jobs;
    }
    out
}

/// \[NEW\] Whether nobody could work in the place on `day`: a ruin, or one that opened only at the end of that day.
pub(crate) fn closed_on(st: &WorldState, site: SiteId, place: PlaceId, day: LocalDay) -> bool {
    let Some(s) = st.sites.get(site) else {
        return false;
    };
    hz::damage_of(&s.hazards, place)
        .is_some_and(|d| d.level >= hz::DISPLACE_LEVEL && d.day <= day.0)
        || s.wide
            .repair
            .values()
            .any(|r| r.opened == Some(day) && r.places.contains(&place))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hazards::{was_lived, NO_PLACE_GAP};
    use crate::oracles::GraphRoads;
    use crate::tests::{housed, oracles, site_a, spot, world};
    use std::sync::Arc;
    use we_checks::RollKey;
    use we_contracts::keys::{FactId, GoodId};
    use we_contracts::scales::{Light, LinkKind, PlaceKind};
    use we_contracts::space::{Link, Place, PlaceGraph};
    use we_core::id::{SceneId, WorldSeed};

    /// News of a wildfire on day 3 that everybody at the site sees.
    fn wildfire(kind: &str, happened: Instant) -> News<'_> {
        News {
            kind,
            day: LocalDay(3),
            happened,
            strength: None,
            address: None,
            reach: Reach::Slow,
        }
    }

    fn rumor_gaps(ev: &[SimEvent]) -> Vec<&str> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:") => {
                    Some(code.as_str())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_resident_who_cannot_learn_the_rumour_is_a_gap_and_the_others_still_learn_it() {
        let or = oracles(false);
        let (mut st, ids) = world(43, &or);
        let at = st.now.saturating_add(Span::minutes(1));
        // The ledger refuses to write into a suspended mind.
        st.knowledge
            .suspend(ActorId::Person(ids[0]), st.now)
            .expect("suspend");
        let ev = tell(&mut st, &or, site_a(), &wildfire("wildfire", at), at, true);
        let gaps = rumor_gaps(&ev);
        assert_eq!(gaps.len(), 1, "{ev:?}");
        assert!(gaps[0].contains(&format!("{:?}", ids[0])), "{gaps:?}");
        let fact = FactId::new("hazard.wildfire.c1n0.d3").expect("fact");
        let here = st.residents(site_a());
        assert!(here.len() > 1);
        for pid in here {
            assert_eq!(
                st.knowledge
                    .belief(ActorId::Person(pid), &fact, at)
                    .is_some(),
                pid != ids[0],
                "{pid:?}"
            );
        }
        // told once: the second telling of the same day is silent
        assert!(tell(&mut st, &or, site_a(), &wildfire("wildfire", at), at, true).is_empty());
    }

    /// A stronger event under the same key takes the place of the first in every mind; a weaker one is not told.
    #[test]
    fn the_stronger_event_of_a_day_is_the_one_remembered() {
        let or = oracles(false);
        let (mut st, ids) = world(43, &or);
        let who = ActorId::Person(ids[0]);
        let fact = FactId::new("hazard.quake.c1n0.d3").expect("fact");
        let quake = |m: i64, s: Strength| News {
            kind: "quake",
            day: LocalDay(3),
            happened: Instant::at_minute(10_000 + m),
            strength: Some(s),
            address: None,
            reach: Reach::Site { wakes: true },
        };
        let held = |st: &WorldState, t: Instant| {
            let b = st.knowledge.belief(who, &fact, t).expect("told");
            let Value::Map(m) = b.value else {
                panic!("a map")
            };
            (m["strength"].clone(), b.record.imp)
        };
        for (i, (s, name, imp)) in [
            (Strength::Weak, "weak", 0.4),
            (Strength::Terrible, "terrible", 0.9),
            (Strength::Strong, "terrible", 0.9),
        ]
        .into_iter()
        .enumerate()
        {
            let news = quake(i as i64 * 60, s);
            tell(&mut st, &or, site_a(), &news, news.happened, false);
            assert_eq!(held(&st, news.happened), (Value::text(name), imp), "{s:?}");
        }
        assert_eq!(
            st.site(site_a()).expect("a").wide.told,
            vec![Told {
                key: "hazard.quake.c1n0.d3".to_string(),
                rank: 3
            }]
        );
        // the same day in another town is another fact
        tell(
            &mut st,
            &or,
            crate::tests::site_b(),
            &quake(0, Strength::Weak),
            Instant::at_minute(10_000),
            false,
        );
        assert_eq!(
            st.site(crate::tests::site_b()).expect("b").wide.told[0].key,
            "hazard.quake.c2n0.d3"
        );
    }

    /// What is only talked about is heard from somebody, and nobody saw it.
    #[test]
    fn hearsay_is_heard() {
        let or = oracles(false);
        let (mut st, ids) = world(43, &or);
        let at = st.now;
        tell(
            &mut st,
            &or,
            site_a(),
            &News {
                reach: Reach::Hearsay,
                ..wildfire("sickness_rumour", at)
            },
            at,
            true,
        );
        let b = st
            .knowledge
            .belief(
                ActorId::Person(ids[0]),
                &FactId::new("hazard.sickness_rumour.c1n0.d3").expect("fact"),
                at,
            )
            .expect("heard");
        assert_eq!((b.record.source, b.record.conf), (MemorySource::Heard, 0.6));
    }

    #[test]
    fn a_rumour_with_a_bad_fact_key_is_a_gap_and_is_not_remembered_as_told() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let at = st.now;
        let ev = tell(&mut st, &or, site_a(), &wildfire("Bad Kind", at), at, true);
        assert_eq!(rumor_gaps(&ev).len(), 1, "{ev:?}");
        assert!(st.site(site_a()).expect("a").wide.told.is_empty());
    }

    /// Review pass 3: household fires on two days without a rebuilt place graph in between. The second
    /// record names the home the people had moved to, not the first ruin that `ext.home` still named.
    #[test]
    fn a_second_household_fire_names_the_second_home_without_a_rebuilt_graph() {
        let or = oracles(false);
        let mut twice = 0;
        for seed in 40..50 {
            let (mut st, _) = world(seed, &or);
            let place_of = |a: &Address| {
                crate::hazards::home_place_id(
                    we_core::id::WorldSeed(seed),
                    site_a(),
                    &a.to_string(),
                )
            };
            housed(&mut st, site_a());
            let at = st.now;
            house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            let second: Vec<(PersonId, Address)> = st
                .residents(site_a())
                .into_iter()
                .map(|p| {
                    (
                        p,
                        st.people
                            .get(p)
                            .and_then(|p| p.ext.address)
                            .expect("address"),
                    )
                })
                .collect();
            house_fires(
                &mut st,
                &or,
                site_a(),
                LocalDay(4),
                at.saturating_add(Span::std_days(1)),
                1.0,
            );
            for (pid, a) in second {
                let p = st.people.get(pid).expect("p");
                if !p.core.alive {
                    continue;
                }
                twice += 1;
                let d = p.ext.displaced.as_ref().expect("displaced");
                assert_eq!(
                    (&d.from, d.home, p.ext.home),
                    (&a, Some(place_of(&a)), Some(place_of(&a))),
                    "seed {seed}: {pid:?}"
                );
            }
        }
        assert!(twice > 0, "somebody lives through both fires");
    }

    #[test]
    fn house_fires_report_the_witnesses_who_could_not_learn_of_the_fire() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        housed(&mut st, site_a());
        let at = st.now.saturating_add(Span::minutes(1));
        for pid in st.residents(site_a()) {
            st.knowledge
                .suspend(
                    ActorId::Person(pid),
                    st.now.saturating_add(Span::std_days(-3)),
                )
                .expect("suspend");
        }
        let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
        let survivors = st.residents(site_a());
        assert!(!survivors.is_empty());
        assert_eq!(rumor_gaps(&ev).len(), survivors.len(), "{ev:?}");
    }

    const HOUSE: PlaceId = PlaceId(301);
    const ROOM: PlaceId = PlaceId(302);
    const YARD: PlaceId = PlaceId(303);
    const NEXT: PlaceId = PlaceId(304);
    const WORKSHOP: PlaceId = PlaceId(305);

    /// Where a resident is when the fire breaks out.
    #[derive(Copy, Clone, Debug, PartialEq)]
    enum At {
        Place(PlaceId),
        /// On the way from the house to the workshop, since days before the fire.
        Road,
        /// In the room, held by a scene.
        Held,
        /// No row in the whereabouts registry.
        NoRow,
    }

    const STANDS: [At; 9] = [
        At::Place(HOUSE),
        At::Place(ROOM),
        At::Place(NEXT),
        At::Place(YARD),
        At::Place(WORKSHOP),
        At::Road,
        At::Held,
        At::NoRow,
        At::Place(PlaceId(999)),
    ];

    /// Two homes (one with a room and a yard) and a workshop. The room opens to the yard.
    fn fire_oracles() -> WorldOracles {
        let places = vec![
            spot(HOUSE, PlaceKind::Hall, Light::Indoor),
            Place {
                parent: Some(HOUSE),
                ..spot(ROOM, PlaceKind::Room, Light::Indoor)
            },
            Place {
                parent: Some(HOUSE),
                ..spot(YARD, PlaceKind::Yard, Light::Outdoor)
            },
            spot(NEXT, PlaceKind::Hall, Light::Indoor),
            spot(WORKSHOP, PlaceKind::Work, Light::Indoor),
        ];
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places,
            links: vec![Link {
                a: ROOM,
                b: YARD,
                kind: LinkKind::Door,
                length_m: None,
                door_id: None,
            }],
            doors: Vec::new(),
            home: None,
            work: None,
        };
        let mut or = WorldOracles::bare();
        or.roads = Some(Arc::new(GraphRoads {
            graphs: [(site_a(), graph)].into_iter().collect(),
            opts: Default::default(),
        }));
        or
    }

    /// The site has ground a hazard can meet, and its people act since days.
    fn ready(st: &mut WorldState) {
        st.sites.get_mut(site_a()).expect("a").hazard_site =
            Some(hz::Site::flat(we_planet::Biome::Grassland));
        let since = st.now.saturating_add(Span::std_days(-3));
        for pid in st.residents(site_a()) {
            st.people.get_mut(pid).expect("p").ext.acts_from = since;
        }
    }

    fn stand(st: &mut WorldState, pid: PersonId, at: At) {
        let (who, now) = (ActorId::Person(pid), st.now);
        let place = match at {
            At::Place(p) => p,
            At::Road => HOUSE,
            At::Held => ROOM,
            At::NoRow => return,
        };
        st.whereabouts
            .place(who, place, None, None)
            .expect("placed");
        if at == At::Road {
            let set_out = now.saturating_add(Span::std_days(-3));
            st.whereabouts
                .start_move(
                    who,
                    WORKSHOP,
                    set_out,
                    Some(10_000.0),
                    we_space::transport::TransportMode::Walk,
                )
                .expect("on the road");
        }
        if at == At::Held {
            st.people.get_mut(pid).expect("held").scene_held = Some(SceneId(1));
        }
    }

    /// stubs:S12: a house fire hurts only who is inside a burning home, a guest as well as who lives there; who is in
    /// the yard, at work, on the road, held by a scene or in no known place loses the home and goods alone, and
    /// is not frightened by it.
    #[test]
    fn s12_a_house_fire_kills_only_who_is_inside_the_home() {
        let or = fire_oracles();
        let soap = GoodId::new("soap").expect("good");
        let (mut died, mut scared) = (0, 0);
        for seed in 0..1200u64 {
            let (mut st, _) = world(seed, &or);
            ready(&mut st);
            let ids = st.residents(site_a());
            assert_eq!(ids.len(), 5);
            let mut inside = Vec::new();
            let mut lost = false;
            // Four live in the house, the last one next door.
            for (i, pid) in ids.iter().enumerate() {
                let (home, house) = if i < 4 { (HOUSE, 1) } else { (NEXT, 2) };
                let p = st.people.get_mut(*pid).expect("p");
                p.ext.home = Some(home);
                p.ext.address = Some(Address {
                    street: 1,
                    house,
                    flat: None,
                });
                p.econ.stock.0.insert(soap.clone(), 2);
                let at = STANDS[(seed as usize + i) % STANDS.len()];
                stand(&mut st, *pid, at);
                if matches!(at, At::Place(HOUSE | ROOM | NEXT)) {
                    inside.push(*pid);
                }
                lost |= matches!(at, At::NoRow | At::Place(PlaceId(999)));
            }
            // The day ends ahead of the clock: its people were stepped through it.
            let at = st.now.saturating_add(Span::minutes(1));
            let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            // A house whose last resident died in the fire next door has nobody to lose it.
            let lost_by = |who: &[PersonId]| {
                ev.iter()
                    .any(|e| matches!(e, SimEvent::Displaced { who: x, .. } if who.contains(x)))
            };
            assert_eq!(
                ev.iter()
                    .filter(|e| matches!(e, SimEvent::HomeDamaged { .. }))
                    .count(),
                usize::from(lost_by(&ids[..4])) + usize::from(lost_by(&ids[4..])),
                "{ev:?}"
            );
            for h in [HOUSE, NEXT] {
                let burnt = |e: &SimEvent| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "place_burning" && detail.ends_with(&format!(":{h:?}")));
                assert!(ev.iter().any(burnt), "seed {seed}: {h:?} burns: {ev:?}");
            }
            for e in &ev {
                if let SimEvent::PersonDied { who, cause, .. } = e {
                    assert_eq!(cause, "fire");
                    assert!(
                        inside.contains(who),
                        "seed {seed}: {who:?} was not in the house: {ev:?}"
                    );
                    died += 1;
                }
                if let SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) = e {
                    assert!(
                        inside.contains(&f.pid),
                        "seed {seed}: {:?} fears a fire he was not in: {ev:?}",
                        f.pid
                    );
                    scared += 1;
                }
            }
            for pid in &ids {
                let p = st.people.get(*pid).expect("p");
                if !p.core.alive {
                    continue;
                }
                assert!(
                    p.ext.displaced.is_some(),
                    "seed {seed}: {pid:?} keeps a burnt home"
                );
                assert_eq!(
                    p.econ.stock.0.get(&soap).copied().unwrap_or(0),
                    0,
                    "seed {seed}: {pid:?} keeps burnt goods"
                );
            }
            let told = ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.split(':').next() == Some(NO_PLACE_GAP)));
            assert_eq!(told, lost, "seed {seed}: {ev:?}");
        }
        assert!(died > 0, "in 1200 worlds nobody died in his burning home");
        assert!(scared > 0, "who gets out of his burning home is frightened");
    }

    /// The heat of a burning house wakes who sleeps in it, and he gets out; whom it does not wake, drunk or full of smoke, lies
    /// there and does nothing.
    #[test]
    fn a_sleeper_wakes_and_leaves_a_burning_house_and_the_senseless_does_not() {
        use we_body::types::LocCause;
        let or = fire_oracles();
        let (mut out_of_it, mut left_in) = (0, 0);
        for seed in 0..60u64 {
            let (mut st, _) = world(seed, &or);
            ready(&mut st);
            let ids = st.residents(site_a());
            let now = st.now;
            for (i, pid) in ids.iter().enumerate() {
                stand(&mut st, *pid, At::Place(ROOM));
                let ctx = st.step_ctx(*pid, now);
                let p = st.people.get_mut(*pid).expect("p");
                p.ext.home = Some(HOUSE);
                let until = now.minute().0 + 600;
                (p.plan.busy_until, p.ext.woke) = (until, until);
                let b = p.body.as_mut().expect("body");
                b.fall_asleep(Some(600.0), None, &ctx, &mut Vec::new());
                b.vit.loc_cause = [
                    None,
                    None,
                    None,
                    Some(LocCause::Alcohol),
                    Some(LocCause::Co),
                ][i];
            }
            let start = st
                .site(site_a())
                .expect("a")
                .clock(st.epoch)
                .ledger_minute(now);
            let day = st
                .site(site_a())
                .expect("a")
                .clock(st.epoch)
                .local(now)
                .day
                .0;
            let fire = hz::HazardEvent {
                id: "house_fire.test".to_string(),
                day,
                minute: 0,
                dur_min: 60,
                near: true,
                start,
                data: hz::HazardKind::HouseFire { place: HOUSE },
            };
            let site = st.sites.get_mut(site_a()).expect("a");
            site.hazards.events.push(fire.clone());
            let mut ev = crate::hazards::strike_one(&mut st, &or, site_a(), &fire, now, true, true);
            // Before he chooses anew, for he may lie down again elsewhere.
            let up: Vec<bool> = ids
                .iter()
                .map(|pid| crate::contacts::awake_at(&st, *pid, now))
                .collect();
            let later = now.saturating_add(Span::minutes(5));
            let exec = &mut crate::action::NoExecutor;
            ev.extend(crate::agents::run_npcs(&mut st, &or, exec, later, 1000).1);
            for (i, pid) in ids.iter().enumerate() {
                let died =
                    |e: &SimEvent| matches!(e, SimEvent::PersonDied { who, .. } if who == pid);
                let left =
                    |e: &SimEvent| matches!(e, SimEvent::OutOfFire { who, .. } if who == pid);
                let acted = |e: &SimEvent| matches!(e, SimEvent::Action { actor, done: true, .. } if *actor == ActorId::Person(*pid));
                if i >= 3 {
                    assert!(
                        !up[i] && !ev.iter().any(|e| left(e) || acted(e)),
                        "seed {seed} {pid:?}: {ev:?}"
                    );
                    let here = crate::agents::where_at(&st, *pid, later);
                    assert!(
                        here.is_none_or(|at| at == ROOM),
                        "seed {seed} {pid:?}: {here:?}"
                    );
                    left_in += 1;
                } else if !ev.iter().any(died) {
                    assert!(ev.iter().any(left), "seed {seed} {pid:?}: {ev:?}");
                    assert!(up[i], "seed {seed} {pid:?}");
                    out_of_it += 1;
                }
            }
        }
        assert!(
            out_of_it > 0 && left_in > 0,
            "{out_of_it} got out, {left_in} lay there"
        );
    }

    /// space-place-graph#0: a house fire finds inside who was in the house at the minute it broke out, not who is
    /// there at midnight: one leaves the house at noon, another comes home then, and the others are at work.
    #[test]
    fn a_house_fire_meets_people_at_its_own_minute() {
        let or = fire_oracles();
        let address = Address {
            street: 1,
            house: 1,
            flat: None,
        };
        let day = LocalDay(3);
        let mut mornings = 0;
        for seed in 0..40u64 {
            let (mut st, _) = world(seed, &or);
            ready(&mut st);
            let ids = st.residents(site_a());
            let at = st.now.saturating_add(Span::minutes(1));
            let day_min = i64::from(st.site(site_a()).expect("a").day_min());
            for pid in &ids {
                let ext = &mut st.people.get_mut(*pid).expect("p").ext;
                (ext.home, ext.address) = (Some(HOUSE), Some(address));
                stand(
                    &mut st,
                    *pid,
                    At::Place(if *pid == ids[0] { HOUSE } else { WORKSHOP }),
                );
            }
            let noon = at.saturating_add(Span::minutes(-day_min / 2));
            st.whereabouts
                .relocate(ActorId::Person(ids[0]), WORKSHOP, None, noon);
            st.whereabouts
                .relocate(ActorId::Person(ids[1]), HOUSE, None, noon);
            let morning = crate::hazards::site_dice(st.seed, site_a()).unit(&RollKey::new((
                "house_fire_m",
                day.0,
                HOUSE,
            ))) < 0.5;
            let ev = house_fires(&mut st, &or, site_a(), day, at, 1.0);
            let inside: BTreeSet<PersonId> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::PersonDied { who, .. } => Some(*who),
                    SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) => Some(f.pid),
                    _ => None,
                })
                .collect();
            assert_eq!(
                inside,
                BTreeSet::from([ids[usize::from(!morning)]]),
                "seed {seed}, morning {morning}: {ev:?}"
            );
            mornings += usize::from(morning);
        }
        assert!(
            (1..40).contains(&mornings),
            "{mornings} of 40 fires before noon"
        );
    }

    /// stubs:S12: a day caught up later (it ends at the clock or before it) was lived by nobody, so its fire
    /// finds at home who stands in the workshop now.
    #[test]
    fn s12_a_house_fire_of_a_day_caught_up_finds_people_at_home() {
        let or = fire_oracles();
        let (mut st, _) = world(1, &or);
        let pid = st.residents(site_a())[0];
        st.people.get_mut(pid).expect("p").ext.home = Some(HOUSE);
        stand(&mut st, pid, At::Place(WORKSHOP));
        let graph = or.place_graph(site_a());
        let ahead = st.now.saturating_add(Span::minutes(1));
        let place = |t: Instant| {
            let places = site_places(&st, graph, site_a(), t);
            match stand_of(
                &st,
                graph,
                &places,
                pid,
                t,
                was_lived(&st, site_a(), t).then_some(t),
            ) {
                Stand::In(spot) => Some(spot.id),
                _ => None,
            }
        };
        assert_eq!((place(ahead), place(st.now)), (Some(WORKSHOP), Some(HOUSE)));
    }

    /// Whose house burnt: its people and who is awake beside it have seen it, the rest of the town has heard of it.
    #[test]
    fn a_fire_is_seen_by_its_house_and_heard_of_by_the_town() {
        let or = fire_oracles();
        let (mut st, _) = world(1, &or);
        ready(&mut st);
        let ids = st.residents(site_a());
        let burnt = Address {
            street: 1,
            house: 1,
            flat: None,
        };
        for (pid, place) in ids.iter().zip([ROOM, HOUSE, YARD, NEXT, WORKSHOP]) {
            st.people.get_mut(*pid).expect("p").ext.home =
                Some(if place == NEXT || place == WORKSHOP {
                    NEXT
                } else {
                    HOUSE
                });
            stand(&mut st, *pid, At::Place(place));
        }
        let at = st.now;
        let news = News {
            kind: "house_fire",
            day: LocalDay(3),
            happened: at,
            strength: None,
            address: Some(burnt),
            reach: Reach::Place(HOUSE),
        };
        assert!(rumor_gaps(&tell(&mut st, &or, site_a(), &news, at, true)).is_empty());
        let fact = FactId::new("hazard.house_fire.c1n0.d3.".to_string() + &burnt.to_string())
            .expect("fact");
        let sources: Vec<MemorySource> = ids
            .iter()
            .map(|p| {
                st.knowledge
                    .belief(ActorId::Person(*p), &fact, at)
                    .expect("told")
                    .record
                    .source
            })
            .collect();
        use MemorySource::{Heard, Seen};
        assert_eq!(sources, vec![Seen, Seen, Seen, Heard, Heard]);
        // the fire of another house on the same day is another fact
        let other = News {
            address: Some(Address { house: 2, ..burnt }),
            reach: Reach::Place(NEXT),
            ..news
        };
        tell(&mut st, &or, site_a(), &other, at, true);
        assert_eq!(st.site(site_a()).expect("a").wide.told.len(), 2);
    }

    /// A ruin of the building `b` since local day `day`, as `hazards` leaves one.
    fn wreck(st: &mut WorldState, b: PlaceId, address: &Address, day: i64, level: u8) {
        let at = st.now;
        let s = st.sites.get_mut(site_a()).expect("a");
        s.hazards.damage.insert(
            b,
            hz::PlaceDamage {
                level,
                cause: hz::HazardCause::HouseFire,
                day,
            },
        );
        s.wide.damage.insert(
            address.to_string(),
            Damage {
                level,
                day: LocalDay(day),
                cause: "house_fire".to_string(),
                at,
            },
        );
        s.wide.repair.insert(
            b,
            Repair {
                day: LocalDay(day),
                left: REPAIR_WORK[usize::from(level)],
                places: BTreeSet::from([b]),
                address: Some(address.to_string()),
                opened: None,
            },
        );
    }

    fn house(n: u32) -> Address {
        Address {
            street: 39,
            house: n,
            flat: None,
        }
    }

    #[test]
    fn a_level_is_the_work_that_is_left() {
        assert_eq!(
            [0, 1, 600, 601, 3_000, 3_001, 15_000, 15_001, 30_000].map(level_of),
            [0, 1, 1, 2, 2, 3, 3, 4, 4]
        );
    }

    /// Four homes burn on day 10. 900 people give three crews: three homes open after 45 days and are whole after 50,
    /// the fourth waits for a crew. One call over all the days leaves the same.
    #[test]
    fn a_town_builds_its_houses_again() {
        let or = oracles(false);
        let start = || {
            let (mut st, _) = world(5, &or);
            for n in 1..=4 {
                wreck(&mut st, PlaceId(700 + n), &house(n as u32), 10, 4);
            }
            st
        };
        let mut st = start();
        let at = st.now;
        let open = |st: &WorldState, day: i64| {
            (1..=4)
                .filter(|n| !closed_on(st, site_a(), PlaceId(700 + n), LocalDay(day)))
                .count()
        };
        for day in 10..=110 {
            assert_eq!(repair(&mut st, &or, site_a(), LocalDay(day), at), vec![]);
            // the day on which a house opens still is a closed one
            let want = if day <= 55 {
                0
            } else if day <= 105 {
                3
            } else {
                4
            };
            assert_eq!(open(&st, day), want, "day {day}");
            let rows = if day < 60 {
                4
            } else if day < 110 {
                1
            } else {
                0
            };
            let s = st.site(site_a()).expect("a");
            assert_eq!(
                (
                    s.wide.repair.len(),
                    s.wide.damage.len(),
                    s.hazards.damage.len()
                ),
                (rows, rows, rows),
                "day {day}"
            );
        }
        let mut once = start();
        repair(&mut once, &or, site_a(), LocalDay(110), at);
        assert_eq!(
            once.site(site_a()).expect("a").wide,
            st.site(site_a()).expect("a").wide
        );
    }

    /// A ruined workplace stays closed up to the day its repair opens it, that day included.
    #[test]
    fn a_closed_workplace_opens_when_it_is_repaired() {
        let or = oracles(false);
        let (mut st, _) = world(5, &or);
        wreck(&mut st, PlaceId(701), &house(1), 10, 4);
        let at = st.now;
        for day in 11..=70 {
            // a day is asked for before its own work
            assert_eq!(
                closed_on(&st, site_a(), PlaceId(701), LocalDay(day)),
                day < 56,
                "day {day}"
            );
            assert!(!closed_on(&st, site_a(), PlaceId(702), LocalDay(day)));
            repair(&mut st, &or, site_a(), LocalDay(day), at);
        }
    }

    /// Light damage of a home is paid by its owner as far as his purse reaches; a tenant pays nothing.
    #[test]
    fn an_owner_pays_for_his_repair() {
        let or = oracles(false);
        for (cash, housing, left, paid) in [
            (20_000, Housing::Owned, 0, 12_270),
            (5_000, Housing::Owned, 1_998, 4_098),
            (5_000, Housing::Rented, 0, 0),
        ] {
            let (mut st, ids) = world(5, &or);
            let who = ids[2];
            st.sites.get_mut(site_a()).expect("a").ref_income = Money(9_000);
            let p = st.people.get_mut(who).expect("p");
            p.ext.address = Some(house(1));
            p.econ.wallet.cash = Money(cash);
            p.econ.home = Some(we_mind::person::money::Home {
                place: None,
                housing,
                rent: Money(0),
                paid_to: LocalDay(0),
                landlord: Party::World,
            });
            wreck(&mut st, PlaceId(701), &house(1), 10, 2);
            let till = crate::prices::till(&st, site_a());
            let till_had = st.accounts.balance(till).0;
            let at = st.now;
            repair(&mut st, &or, site_a(), LocalDay(15), at);
            let s = st.site(site_a()).expect("a");
            assert_eq!(
                s.wide.repair.get(&PlaceId(701)).map_or(0, |r| r.left),
                left,
                "{cash} {housing:?}"
            );
            assert_eq!(
                s.wide
                    .damage
                    .get(&house(1).to_string())
                    .map_or(0, |d| d.level),
                level_of(left)
            );
            assert_eq!(cash - st.person(who).expect("p").econ.wallet.cash.0, paid);
            assert_eq!(
                st.accounts.balance(till).0 - till_had,
                paid,
                "no money is lost"
            );
        }
    }
}
