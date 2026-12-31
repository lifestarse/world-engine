//! \[NEW\] The wares of a settlement: what the shifts of the trades bring forth and what the shop sells. A ware has a
//! stock in grams, a source (a shift, or the country around, no more a day than its people use up) and an end (it is
//! sold, or it goes into another ware). It becomes matter, booked, when it comes into a home or a hand.
use crate::events::SimEvent;
use crate::home_goods::FIREWOOD;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::Party;
use we_contracts::keys::SpecKey;
use we_contracts::makeup;
use we_core::air::open_fire_lives;
use we_core::id::{PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay};
use we_mind::person::trades::{self, Ware};

const G_PER_KG: f64 = 1000.0;
/// The shop has at least so many pieces of a ware when its people bring it \[unverified\].
const LEAST_PIECES: f64 = 2.0;
/// What the store holds beyond so many times its level is carried off to other settlements \[unverified\].
const SURPLUS: f64 = 2.0;

/// The store of a settlement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wares {
    /// Grams by ware.
    pub stock: BTreeMap<SpecKey, u64>,
    /// Seconds worked in the fields and with the beasts and not yet spent on them, by trade.
    pub field_s: BTreeMap<String, f64>,
    /// The last local day whose use the country made good (`fill`).
    pub filled: Option<LocalDay>,
    /// The last local day whose housekeeping is done (`home_goods::keep_up`).
    pub kept: Option<LocalDay>,
}

/// Level of a ware the store is kept at for so many people, g.
pub(crate) fn level_g(row: &Ware, people: usize) -> f64 {
    let use_kg = row.use_kg_day() * people as f64 * trades::store_days();
    use_kg.max(LEAST_PIECES * row.unit_kg) * G_PER_KG
}

/// Whether a fire burns at a site: without one nothing is fired, forged or charred.
pub(crate) fn fire_burns(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> bool {
    st.sites
        .get(site)
        .and_then(|s| or.place(st, s.lat, s.lon, at))
        .is_some_and(|p| open_fire_lives(p.o2_bar, p.pressure_bar))
}

pub(crate) fn held_g(st: &WorldState, site: SiteId, spec: &SpecKey) -> u64 {
    st.sites
        .get(site)
        .and_then(|s| s.wares.stock.get(spec).copied())
        .unwrap_or(0)
}

/// What the store holds of a ware, kg.
pub(crate) fn in_store_kg(st: &WorldState, site: SiteId, spec: &str) -> f64 {
    SpecKey::new(spec).map_or(0.0, |k| held_g(st, site, &k) as f64 / G_PER_KG)
}

/// Pieces of a ware the shop has.
pub fn on_sale(st: &WorldState, site: SiteId, spec: &str) -> u32 {
    let (Some(row), Ok(key)) = (trades::ware(spec), SpecKey::new(spec)) else {
        return 0;
    };
    let pieces = held_g(st, site, &key) as f64 / G_PER_KG / row.unit_kg;
    // A gram may be missing.
    (pieces + 1.0 / G_PER_KG / row.unit_kg).min(f64::from(u32::MAX)) as u32
}

/// Takes so many pieces out of the store. False = there are not so many and nothing is taken.
pub fn take(st: &mut WorldState, site: SiteId, spec: &str, count: u32) -> bool {
    if count > on_sale(st, site, spec) {
        return false;
    }
    let kg = trades::ware(spec).map_or(0.0, |w| w.unit_kg) * f64::from(count);
    let Ok(key) = SpecKey::new(spec) else {
        return false;
    };
    take_kg(st, site, &key, kg);
    true
}

/// Takes up to so many kg out of the store and gives what was there.
pub(crate) fn take_kg(st: &mut WorldState, site: SiteId, spec: &SpecKey, kg: f64) -> f64 {
    let Some(s) = st.sites.get_mut(site) else {
        return 0.0;
    };
    let Some(g) = s.wares.stock.get_mut(spec) else {
        return 0.0;
    };
    let gone = ((kg.max(0.0) * G_PER_KG).round() as u64).min(*g);
    *g -= gone;
    if *g == 0 {
        s.wares.stock.remove(spec);
    }
    gone as f64 / G_PER_KG
}

/// Lays so many kg of a ware into the store.
pub fn put_kg(st: &mut WorldState, site: SiteId, spec: &SpecKey, kg: f64) {
    let g = (kg.max(0.0) * G_PER_KG).round() as u64;
    if let Some(s) = st.sites.get_mut(site).filter(|_| g > 0) {
        *s.wares.stock.entry(spec.clone()).or_default() += g;
    }
}

/// What a shift of so many seconds brings forth, and what its hirer owes for it (`Job::owed_s`): of the works of his trade the one whose ware is shortest first, as far as
/// what it takes is in store. Work in the fields and with the beasts waits for them (`field_seconds`). Food comes on the stall.
pub fn shift_done(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    seconds: f64,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(p) = st.people.get(who).filter(|p| !p.on_road()) else {
        return out;
    };
    let (site, trade) = (
        p.core.site,
        p.econ
            .job
            .as_ref()
            .map(|j| j.occupation.clone())
            .or_else(|| p.core.occupation.clone()),
    );
    let Some(trade) = trade.filter(|_| seconds > 0.0) else {
        return out;
    };
    // His own master pays himself with what he makes of it.
    let job = st.people.get_mut(who).and_then(|p| p.econ.job.as_mut());
    if let Some(job) = job.filter(|j| j.hirer != Party::Person(who)) {
        job.owed_s += seconds;
    }
    if trades::in_fields(&trade) || trades::in_herds(&trade) {
        if let Some(s) = st.sites.get_mut(site) {
            *s.wares.field_s.entry(trade).or_default() += seconds;
        }
        return out;
    }
    let works = trades::works(&trade);
    if works.is_empty() {
        return out;
    }
    let people = st.residents(site).len();
    let fire = fire_burns(st, or, site, at);
    let mut order: Vec<(f64, usize)> = works
        .iter()
        .enumerate()
        .filter(|(_, w)| fire || trades::ware(w.makes.as_str()).is_none_or(|r| !r.fired))
        .map(|(i, w)| {
            let full = trades::ware(w.makes.as_str()).map_or(f64::INFINITY, |r| level_g(r, people));
            (held_g(st, site, &w.makes) as f64 / full, i)
        })
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut left = seconds;
    for (_, i) in order {
        let Some(w) = works.get(i).filter(|_| left >= 1.0) else {
            break;
        };
        let mut kg = left * w.kg / w.seconds;
        for (input, per_kg) in &w.takes {
            kg = kg.min(held_g(st, site, input) as f64 / G_PER_KG / per_kg);
        }
        if w.makes.as_str() == FIREWOOD {
            // Nobody fells what the store has no room for.
            let room = trades::ware(FIREWOOD).map_or(0.0, |r| level_g(r, people) * SURPLUS);
            let room = (room - held_g(st, site, &w.makes) as f64) / G_PER_KG;
            kg = kg.min(room);
        }
        kg = crate::raw::win(st, site, &w.makes, kg, false, at);
        if !(kg * G_PER_KG >= 1.0) {
            continue;
        }
        for (input, per_kg) in &w.takes {
            take_kg(st, site, input, kg * per_kg);
        }
        left -= kg * w.seconds / w.kg;
        let spec = w.makes.as_str();
        let count = if makeup::is_food(spec) && trades::ware(spec).is_none() {
            crate::larder::bring_in(st, or, site, &w.makes, kg, at);
            1
        } else {
            let before = on_sale(st, site, spec);
            put_kg(st, site, &w.makes, kg);
            on_sale(st, site, spec) - before
        };
        // A piece that is not ready yet is no news.
        if count > 0 {
            out.push(SimEvent::Made {
                who,
                spec: w.makes.to_string(),
                count,
            });
        }
    }
    out
}

/// The store on the day `ended`: the country brings what is missing up to the level, a day no more than the people use up
/// in it, and nothing that somebody here makes for a living; a new store is full. Wood comes out of the woods around (`woods`). What lies far beyond the level is carried off. Once a day, whatever way the days go by:
/// the days since the last call count, those of a Statistical stretch too.
pub(crate) fn fill(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    ended: LocalDay,
    at: Instant,
) {
    let Some(s) = st.sites.get(site).filter(|s| s.lod != Lod::Statistical) else {
        return;
    };
    let days = match s.wares.filled {
        Some(d) if d >= ended => return,
        Some(d) => (ended.0 - d.0) as f64,
        None => trades::store_days(),
    };
    let new = s.wares.filled.is_none();
    crate::woods::grow(st, site, at);
    let people = st.residents(site).len();
    let fire = fire_burns(st, or, site, at);
    let trades_here = crate::work::trades_of(st, &st.residents(site));
    let made: BTreeSet<&SpecKey> = trades_here
        .keys()
        .flat_map(|t| trades::works(t))
        .map(|w| &w.makes)
        .collect();
    for (spec, row) in trades::wares() {
        let (level, held) = (level_g(row, people), held_g(st, site, spec) as f64);
        if held > level * SURPLUS {
            take_kg(st, site, spec, (held - level * SURPLUS) / G_PER_KG);
        } else if held < level && (fire || !row.fired) && (new || !made.contains(spec)) {
            let used = row.use_kg_day() * people as f64 * days * G_PER_KG;
            let mut more = if new { level } else { used.min(level - held) } / G_PER_KG;
            more = crate::raw::win(st, site, spec, more, true, at);
            put_kg(st, site, spec, more);
        }
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.wares.filled = Some(ended);
    }
}

/// Takes the seconds a trade worked in the fields of a site since the last call.
pub fn field_seconds(st: &mut WorldState, site: SiteId, trade: &str) -> f64 {
    st.sites
        .get_mut(site)
        .and_then(|s| s.wares.field_s.remove(trade))
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SiteState;
    use crate::tests::site_a;
    use we_core::id::WorldSeed;

    #[test]
    fn a_store_gives_what_it_holds_and_no_more() {
        let site = site_a();
        let now = Instant::at_minute(0);
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, 0.0, 0.0, now, 1440));
        let or = WorldOracles::bare();
        fill(&mut st, &or, site, LocalDay(1), now);
        let n = on_sale(&st, site, "cloth");
        assert!(n >= 1);
        assert!(!take(&mut st, site, "cloth", n + 1));
        assert!(take(&mut st, site, "cloth", n) && on_sale(&st, site, "cloth") == 0);
        // The same day brings nothing twice.
        fill(&mut st, &or, site, LocalDay(1), now);
        assert_eq!(on_sale(&st, site, "cloth"), 0);
    }
}
