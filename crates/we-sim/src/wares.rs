//! \[NEW\] The wares of a settlement: what the shifts of the trades bring forth and what the shop sells. A ware has a
//! stock in grams, a source (a shift, or the country around, no more a day than its people use up) and an end (it is
//! sold, or it goes into another ware). It becomes matter, booked, when it comes into a home or a hand.
use crate::events::SimEvent;
use crate::home_goods::FIREWOOD;
use crate::oracles::WorldOracles;
use crate::raw::Inputs;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::Party;
use we_contracts::items::Made;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::air::open_fire_lives;
use we_core::id::{PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay};
use we_mind::mind::lore::hand;
use we_mind::person::trades::{self, Ware};
use we_society::civ::crafts;

const G_PER_KG: f64 = 1000.0;
/// The shop has at least so many pieces of a ware when its people bring it \[unverified\].
const LEAST_PIECES: f64 = 2.0;
/// What the store holds beyond so many times its level is carried off to other settlements \[unverified\].
const SURPLUS: f64 = 2.0;
/// \[A\] What somebody here makes for a living is bought from others only when the store is so empty.
const HALF: f64 = 0.5;

/// What lies in the store of the work of one master, in one stuff.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lot {
    pub made: Made,
    pub g: u64,
}

/// The store of a settlement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wares {
    /// Grams by ware.
    pub stock: BTreeMap<SpecKey, u64>,
    /// What of it was made here, by whom and of what, the oldest first; the rest of the stock is nameless.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub lots: BTreeMap<SpecKey, Vec<Lot>>,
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
    let left = *g;
    if left == 0 {
        s.wares.stock.remove(spec);
    }
    let signed = s.wares.lots.get(spec);
    let signed: u64 = signed.into_iter().flatten().map(|l| l.g).sum();
    s.wares.unsign(spec, signed.saturating_sub(left));
    gone as f64 / G_PER_KG
}

impl Wares {
    /// So many grams that somebody made here lie in the store.
    fn sign(&mut self, spec: &SpecKey, made: Made, g: u64) {
        let lots = self.lots.entry(spec.clone()).or_default();
        let same = |l: &&mut Lot| l.made.by == made.by && l.made.mat == made.mat;
        if let Some(l) = lots.iter_mut().find(same) {
            let all = (l.g + g).max(1) as f64;
            l.made.work = (l.made.work * l.g as f64 + made.work * g as f64) / all;
            l.g += g;
        } else {
            lots.push(Lot { made, g });
        }
    }

    /// So many grams of what was made here are gone, the oldest first: whose the first of them were.
    fn unsign(&mut self, spec: &SpecKey, mut g: u64) -> Option<Made> {
        let lots = self.lots.get_mut(spec)?;
        let first = lots.first().map(|l| l.made.clone());
        while let Some(l) = lots.first_mut().filter(|_| g > 0) {
            let part = l.g.min(g);
            l.g -= part;
            g -= part;
            if l.g == 0 {
                lots.remove(0);
            }
        }
        if lots.is_empty() {
            self.lots.remove(spec);
        }
        first
    }
}

/// Like `take`, and tells of every piece who made it and of what; None = nobody of the settlement.
pub fn take_made(st: &mut WorldState, site: SiteId, spec: &str, count: u32) -> Vec<Option<Made>> {
    if count > on_sale(st, site, spec) {
        return Vec::new();
    }
    let unit = trades::ware(spec).map_or(0.0, |w| w.unit_kg * G_PER_KG);
    let pieces = match (SpecKey::new(spec), st.sites.get_mut(site)) {
        (Ok(key), Some(s)) => (0..count)
            .map(|_| s.wares.unsign(&key, unit.round() as u64))
            .collect(),
        _ => Vec::new(),
    };
    take(st, site, spec, count);
    pieces
}

/// The stuff most of a work goes into; the metal is that which the smiths of the settlement know.
fn stuff_of(w: &trades::Work, metal: Option<&str>) -> String {
    let parts = w.takes.iter().chain(&w.brings);
    let most = parts
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(s, _)| s.as_str());
    match (most, metal) {
        (Some("iron"), Some(metal)) => metal.to_string(),
        (stuff, _) => stuff.unwrap_or(w.makes.as_str()).to_string(),
    }
}

/// Lays so many kg of a ware into the store.
pub fn put_kg(st: &mut WorldState, site: SiteId, spec: &SpecKey, kg: f64) {
    let g = (kg.max(0.0) * G_PER_KG).round() as u64;
    if let Some(s) = st.sites.get_mut(site).filter(|_| g > 0) {
        *s.wares.stock.entry(spec.clone()).or_default() += g;
    }
}

/// His hirer owes him for so many seconds of work. His own master pays himself with what he makes of it.
fn owe(st: &mut WorldState, who: PersonId, seconds: f64) {
    let job = st.people.get_mut(who).and_then(|p| p.econ.job.as_mut());
    if let Some(job) = job.filter(|j| j.hirer != Party::Person(who)) {
        // Nobody works on credit for longer than a month: what the till sells in that time does not pay for the rest of
        // his work, nobody has bought it, and it is nobody's debt.
        job.owed_s = (job.owed_s + seconds).min(market().month_work_s.max(job.owed_s));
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
    let till = crate::prices::till(st, site);
    let job = st.people.get(who).and_then(|p| p.econ.job.as_ref());
    let by_till = job.is_some_and(|j| j.hirer == till);
    if trades::in_fields(&trade) || trades::in_herds(&trade) {
        owe(st, who, seconds);
        if let Some(s) = st.sites.get_mut(site) {
            *s.wares.field_s.entry(trade).or_default() += seconds;
        }
        return out;
    }
    // Who has worked longer at it makes more of it in an hour, and better; and he knows the better ways of the place.
    let held = st.sites.get(site).and_then(|s| s.crafts.as_ref());
    let (ways, metal) = held.map_or((1.0, None), |h| (h.work(&trade), h.metal()));
    let hours = st.people.get(who);
    let hours = hours.map_or(0.0, |p| p.mind.trade_hours(&trade, at.minute().0));
    // Where nobody counts the crafts (industrial, modern) the tables of work hold as they stand.
    let hand = held.map_or(1.0, |_| hand(hours, crafts::trade_h(&trade)) * ways);
    let works = trades::works(&trade);
    if works.is_empty() {
        owe(st, who, seconds);
        if by_till {
            crate::trade::served(st, site, seconds);
        }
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
        // What is found in the open country is as much as lives there now.
        if makeup::is_food(w.makes.as_str()) && trades::ware(w.makes.as_str()).is_none() {
            if let Some(won) = crate::wild::win(st, site, &trade, left * hand) {
                for (spec, kg) in won {
                    if makeup::is_food(spec.as_str()) {
                        crate::larder::bring_in(st, or, site, &spec, kg, at);
                    } else {
                        put_kg(st, site, &spec, kg);
                    }
                }
                let spec = w.makes.to_string();
                out.push(SimEvent::Made {
                    who,
                    spec,
                    count: 1,
                });
                left = 0.0;
                break;
            }
        }
        let mut kg = left * hand * w.kg / w.seconds;
        for (input, per_kg) in &w.takes {
            kg = kg.min(held_g(st, site, input) as f64 / G_PER_KG / per_kg);
        }
        if w.makes.as_str() == FIREWOOD {
            // Nobody fells what the store has no room for.
            let room = trades::ware(FIREWOOD).map_or(0.0, |r| level_g(r, people) * SURPLUS);
            let room = (room - held_g(st, site, &w.makes) as f64) / G_PER_KG;
            kg = kg.min(room);
        }
        // Who has no ore under his feet works the metal that others smelted.
        let metal_kg = crate::trade::metal_in(w);
        let bought = metal_kg > 0.0 && crate::trade::smelts(st, site) == Some(false);
        if bought {
            kg = kg.min(crate::trade::metal_there(st, site) / metal_kg);
        }
        let from = if bought {
            Inputs::Bought
        } else {
            Inputs::Store
        };
        kg = crate::raw::win(st, site, &w.makes, kg, from, at);
        if !(kg * G_PER_KG >= 1.0) {
            continue;
        }
        for (input, per_kg) in &w.takes {
            take_kg(st, site, input, kg * per_kg);
        }
        if bought {
            crate::trade::buy_metal(st, site, kg * metal_kg);
        }
        left -= kg * w.seconds / w.kg / hand;
        let spec = w.makes.as_str();
        let count = if makeup::is_food(spec) && trades::ware(spec).is_none() {
            crate::larder::bring_in(st, or, site, &w.makes, kg, at);
            1
        } else {
            let before = on_sale(st, site, spec);
            put_kg(st, site, &w.makes, kg);
            if let Some(s) = st.sites.get_mut(site) {
                let made = Made {
                    mat: stuff_of(w, metal),
                    work: hand,
                    by: Some(who),
                };
                s.wares.sign(&w.makes, made, (kg * G_PER_KG).round() as u64);
            }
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
    // Where the stuff ran out nothing was made, and nobody pays for it.
    owe(st, who, seconds - left.clamp(0.0, seconds));
    out
}

/// The store on the day `ended`: the till buys what lacks from the nameless and sells them what is over (`crate::trade`).
/// Where nobody keeps their books the country brings what is missing up to the level, a day no more than the people use up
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
    crate::trade::live(st, or, site, at);
    let known = crate::trade::known(st, site);
    for (spec, row) in trades::wares() {
        let (level, held) = (level_g(row, people), held_g(st, site, spec) as f64);
        if known {
            // The till deals with the nameless: what a store began with they gave before.
            if held > level * SURPLUS {
                let sold = crate::trade::sell_ware(st, site, spec, (held - level) / G_PER_KG);
                take_kg(st, site, spec, sold);
            } else if held
                < level
                    * if made.contains(spec) && !new {
                        HALF
                    } else {
                        1.0
                    }
            {
                let got = crate::trade::take_ware(st, site, spec, (level - held) / G_PER_KG, !new);
                put_kg(st, site, spec, got);
            }
            continue;
        }
        if held > level * SURPLUS {
            take_kg(st, site, spec, (held - level * SURPLUS) / G_PER_KG);
        } else if held < level && (fire || !row.fired) && (new || !made.contains(spec)) {
            let used = row.use_kg_day() * people as f64 * days * G_PER_KG;
            let mut more = if new { level } else { used.min(level - held) } / G_PER_KG;
            more = crate::raw::win(st, site, spec, more, Inputs::Country, at);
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
    fn a_piece_knows_its_master_until_the_store_is_empty() {
        let key = SpecKey::new("knife").unwrap();
        let by = |n: u64, work: f64| Made {
            mat: "iron".into(),
            work,
            by: Some(PersonId(n)),
        };
        let mut w = Wares::default();
        w.sign(&key, by(1, 0.8), 300);
        w.sign(&key, by(2, 1.1), 300);
        w.sign(&key, by(1, 1.0), 300);
        assert_eq!(w.lots[&key].len(), 2);
        let first = w.unsign(&key, 300).unwrap();
        assert!(first.by == Some(PersonId(1)) && (first.work - 0.9).abs() < 1e-9);
        assert_eq!(w.unsign(&key, 300).unwrap().by, Some(PersonId(1)));
        assert_eq!(w.unsign(&key, 600).unwrap().by, Some(PersonId(2)));
        assert!(w.lots.is_empty() && w.unsign(&key, 300).is_none());
    }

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
