//! \[NEW\] Who holds the field and the herd of a settlement. A part of them comes to a house by marriage and by death (the lived
//! generations of a new world tell whose they are, `we_society::village`), or by work: what nobody holds belongs to those who
//! work it. What grows pays first for the work in it, on the stall, as every ware does; what is above that is the
//! holders', by their parts.
use crate::events::SimEvent;
use crate::larder::{bring_in, holder, need_of};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::id::{PersonId, SiteId};
use we_core::time::{Instant, MINUTES_PER_YEAR};
use we_mind::person::trades::{in_fields, in_herds, main_field, work_in_kg};

/// \[A\] Months of the work of its hands a field can owe before a harvest: a crop that failed is not paid for ever.
const OWES_MONTHS: f64 = 12.0;

/// The field or the herd of a trade.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Holding {
    /// What each holds: 1 = the part of a mean house.
    pub parts: BTreeMap<PersonId, f64>,
    /// Parts of those who died without heirs.
    pub free: f64,
    /// Seconds of work in it that nothing which grew has paid for yet.
    pub unpaid_s: f64,
}

/// The holdings of every settlement, by trade.
pub type Holdings = BTreeMap<SiteId, BTreeMap<String, Holding>>;

/// Before the industrial level the ground belongs to houses; from then on what it gives goes to the market.
pub(crate) fn of_houses(st: &WorldState, site: SiteId) -> bool {
    let tech = st.sites.get(site).map(|s| s.tech);
    tech.is_some_and(|t| t < TechTier::Industrial)
}

fn on_ground(trade: &str) -> bool {
    in_fields(trade) || in_herds(trade)
}

/// Somebody who comes into the world with a part of the ground: that of his trade; a craftsman of the country has his in
/// the field, and others work it.
pub fn enter(
    st: &mut WorldState,
    site: SiteId,
    (trade, in_town): (&str, bool),
    who: PersonId,
    part: f64,
) {
    let of = if on_ground(trade) {
        Some(trade)
    } else {
        main_field().filter(|_| !in_town)
    };
    if let Some(trade) = of.filter(|_| part > 0.0) {
        let of_site = st.holdings.entry(site).or_default();
        let h = of_site.entry(trade.to_string()).or_default();
        h.parts.entry(who).or_insert(part);
    }
}

/// Who works in a trade at a settlement.
pub fn hands_of(st: &WorldState, site: SiteId, trade: &str) -> Vec<PersonId> {
    let works = |p: &PersonId| {
        let job = st.people.get(*p).and_then(|p| p.econ.job.as_ref());
        job.is_some_and(|j| j.employed() && j.occupation == trade)
    };
    st.residents(site).into_iter().filter(works).collect()
}

/// Those who work a ground take what of it is nobody's, each alike. Who holds it now.
pub fn take_up(
    st: &mut WorldState,
    site: SiteId,
    trade: &str,
    hands: &[PersonId],
) -> Vec<PersonId> {
    if !of_houses(st, site) {
        return hands.to_vec();
    }
    let h = st
        .holdings
        .entry(site)
        .or_default()
        .entry(trade.to_string())
        .or_default();
    if h.parts.is_empty() && !(h.free > 0.0) {
        h.free = hands.len() as f64;
    }
    if h.free > 0.0 && !hands.is_empty() {
        let part = std::mem::take(&mut h.free) / hands.len() as f64;
        for who in hands {
            *h.parts.entry(*who).or_default() += part;
        }
    }
    h.parts.keys().copied().collect()
}

/// A field has grown by such a share of itself: who cleared the ground takes it (`take_up`), the others keep what they had.
pub fn cleared(st: &mut WorldState, site: SiteId, trade: &str, share: f64) {
    if !of_houses(st, site) {
        return;
    }
    let field = st.holdings.get_mut(&site).and_then(|s| s.get_mut(trade));
    if let Some(h) = field {
        let all = h.free + h.parts.values().sum::<f64>();
        h.free += all * share.max(0.0);
    }
}

/// The parts of the dead go to his heirs alike; without any they are nobody's.
pub(crate) fn pass(st: &mut WorldState, dead: PersonId, heirs: &[PersonId]) {
    for h in st.holdings.values_mut().flat_map(BTreeMap::values_mut) {
        let Some(part) = h.parts.remove(&dead) else {
            continue;
        };
        if heirs.is_empty() {
            h.free += part;
        }
        for x in heirs {
            *h.parts.entry(*x).or_default() += part / heirs.len() as f64;
        }
    }
}

/// Who leaves the house of a parent to marry takes his part of what it holds: an equal one among the `waiting` children there,
/// himself among them, and the old couple.
pub(crate) fn portion(st: &mut WorldState, parent: PersonId, child: PersonId, waiting: usize) {
    for h in st.holdings.values_mut().flat_map(BTreeMap::values_mut) {
        let Some(all) = h.parts.get_mut(&parent) else {
            continue;
        };
        let part = *all / (waiting.max(1) + 1) as f64;
        *all -= part;
        *h.parts.entry(child).or_default() += part;
    }
}

/// What somebody holds in all, in parts of a mean house.
pub fn held(st: &WorldState, who: PersonId) -> f64 {
    let all = st.holdings.values().flat_map(BTreeMap::values);
    all.filter_map(|h| h.parts.get(&who)).sum()
}

/// So many seconds of work went into a ground.
pub fn worked(st: &mut WorldState, site: SiteId, trade: &str, seconds: f64) {
    if !of_houses(st, site) {
        return;
    }
    let hands = hands_of(st, site, trade).len();
    let most = OWES_MONTHS * market().month_work_s * hands.max(1) as f64;
    let of_site = st.holdings.entry(site).or_default();
    let h = of_site.entry(trade.to_string()).or_default();
    h.unpaid_s = (h.unpaid_s + seconds.max(0.0)).min(most.max(h.unpaid_s));
}

/// So many kg of a food that a ground gave: on the stall as much as the work in it is worth, the rest to the holders, to each
/// what his table lacks for a year. What is above that goes on the stall too, and the settlement owes them its work.
pub fn bring(
    st: &mut WorldState,
    or: &WorldOracles,
    (site, trade): (SiteId, &str),
    (spec, kg): (&SpecKey, f64),
    at: Instant,
) -> Vec<SimEvent> {
    if !(kg > 0.0) {
        return Vec::new();
    }
    bring_in(st, or, site, spec, kg, at);
    let per_kg = work_in_kg(spec).unwrap_or(0.0);
    let Some(h) = st.holdings.get_mut(&site).and_then(|s| s.get_mut(trade)) else {
        return Vec::new();
    };
    let for_work = if per_kg > 0.0 {
        (h.unpaid_s / per_kg).min(kg)
    } else {
        kg
    };
    h.unpaid_s = (h.unpaid_s - for_work * per_kg).max(0.0);
    let over = kg - for_work;
    let all: f64 = h.parts.values().sum();
    if !(over > 0.0 && all > 0.0) {
        return Vec::new();
    }
    let parts: Vec<(PersonId, f64)> = h.parts.iter().map(|(p, x)| (*p, x / all)).collect();
    let kcal_kg = makeup::kcal_per_kg(spec.as_str());
    let day_min = st.sites.get(site).map_or(1, |s| s.day_min()).max(1);
    let year = MINUTES_PER_YEAR as f64 / f64::from(day_min);
    let mut out = Vec::new();
    for (who, part) in parts {
        let home = holder(st, who);
        let Some(p) = st
            .people
            .get(home)
            .filter(|p| p.core.alive && p.is_at(site))
        else {
            continue;
        };
        let lacks = (need_of(st, home) * year - p.econ.larder.kcal(false)).max(0.0);
        let mine = over * part;
        let kept = if kcal_kg > 0.0 {
            mine.min(lacks / kcal_kg)
        } else {
            0.0
        };
        let grams = (kept * 1000.0).floor() as u32;
        if grams > 0 {
            let fx = [Effect::Food {
                from: FoodAt::Market(site),
                to: FoodAt::Of(Party::Person(home)),
                spec: spec.clone(),
                grams,
            }];
            match crate::effects::apply_effects(st, or, &fx, None, at) {
                Ok(rows) => out.extend(rows),
                Err(e) => out.extend(st.gap("sim.holdings.share", format!("{site:?}:{e}"))),
            }
        }
        // Nobody has bought more than a month of it (`wares::shift_done`).
        let till = crate::prices::till(st, site);
        let job = st.people.get_mut(who).and_then(|p| p.econ.job.as_mut());
        if let Some(job) = job.filter(|j| j.hirer == till) {
            let more = job.owed_s + (mine - kept) * per_kg;
            job.owed_s = more.min(market().month_work_s.max(job.owed_s));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};

    #[test]
    fn a_harvest_pays_its_work_first_and_the_rest_is_the_holders() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let (site, at) = (site_a(), st.now);
        let spec = we_mind::person::money::main_ware().expect("ware").clone();
        let per_kg = work_in_kg(&spec).expect("work");
        let (rich, poor) = (ids[0], ids[2]);
        for p in [rich, poor] {
            st.people.get_mut(p).expect("p").econ.larder = Default::default();
        }
        enter(&mut st, site, ("farmer", false), rich, 3.0);
        enter(&mut st, site, ("smith", false), poor, 1.0);
        worked(&mut st, site, "farmer", 10.0 * per_kg);
        let stall = |st: &WorldState| crate::larder::grams_in(st, FoodAt::Market(site), &spec);
        let of = |st: &WorldState, p| {
            crate::larder::grams_in(st, FoodAt::Of(Party::Person(holder(st, p))), &spec)
        };
        let before = stall(&st);
        bring(&mut st, &or, (site, "farmer"), (&spec, 14.0), at);
        assert!((stall(&st) - before - 10_000.0).abs() < 3.0);
        assert!((of(&st, rich) - 3000.0).abs() < 2.0 && (of(&st, poor) - 1000.0).abs() < 2.0);
        // His part goes to his heirs, and without them to who works it.
        pass(&mut st, rich, &[ids[1], poor]);
        assert_eq!((held(&st, rich), held(&st, poor)), (0.0, 2.5));
        pass(&mut st, ids[1], &[]);
        take_up(&mut st, site, "farmer", &[poor]);
        assert_eq!(held(&st, poor), 4.0);
        // Half as much ground cleared belongs to who cleared it.
        cleared(&mut st, site, "farmer", 0.5);
        take_up(&mut st, site, "farmer", &[ids[1]]);
        assert_eq!((held(&st, poor), held(&st, ids[1])), (4.0, 2.0));
    }
}
