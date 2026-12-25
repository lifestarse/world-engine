//! Wide hazards (w1 3.28): household fires per dwelling and day, damage, displacement, items
//! lost in damaged homes, eyewitness rumour. One keyed roll per (site, day, address), so the
//! result does not depend on how time is split. House fires hurt the residents (fixes w1 7.16) and
//! frighten those who get out (spec-mind-perc:F4).
use crate::det::{stream, D_WIDE};
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::homes::{self, Address};
use crate::life::apply_deaths;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, Party};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalDay};

/// Damage level of a house fire (w1 3.28).
pub const HOUSE_FIRE_LEVEL: u8 = 4;
/// Remembered rumour keys (w1 3.28: last 512).
pub const KEEP_TOLD: usize = 512;
/// Hours of cooking over a flame per day \[unverified\].
pub const COOK_H: f64 = 2.0;
/// Chance that a resident at home dies in a house fire \[NEW\] \[unverified\].
pub const FIRE_DEATH_P: f64 = 0.03;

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
}

/// Damage of one address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Damage {
    pub level: u8,
    pub day: LocalDay,
    pub cause: String,
}

/// Wide-hazard state of a site.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WideState {
    /// Damage by address (`Address` Display form): household fires, and homes a local hazard brought
    /// down. Rows at `DISPLACE_LEVEL` or above are ruins nobody is housed in (`homes::plan`).
    pub damage: BTreeMap<String, Damage>,
    pub told: Vec<String>,
}

/// Daily house-fire probability of one dwelling from the hourly temperatures and darkness of the
/// day (we-hazards `human_fire`); None when weather or sky is unknown (a gap, never a guess).
pub fn fire_p_day(st: &WorldState, or: &WorldOracles, site: SiteId, day_start: Instant) -> Option<f64> {
    let tech = st.sites.get(site)?.tech;
    let (temps, sun) = crate::sky::day_profile(st, or, site, day_start)?;
    let dark = we_hazards::local::human_fire::dark_awake_hours(&sun);
    Some(we_hazards::local::human_fire::house_fire_p_day(tech, &temps, dark, COOK_H))
}

/// Eyewitness knowledge for everybody at the site (w1 3.28 `rumor`): each fact told once. A fact
/// key the ledger cannot hold, an unknown site and a resident who could not learn the fact are
/// `sim.wide.rumor` gaps; a refused key is not remembered as told.
pub fn rumor(st: &mut WorldState, site: SiteId, kind: &str, day: LocalDay, importance: f64, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let key = format!("hazard.{kind}.d{}", day.0);
    let fact = match we_contracts::keys::FactId::new(key.clone()) {
        Ok(f) => f,
        Err(e) => {
            out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:{e}")));
            return out;
        }
    };
    let Some(s) = st.sites.get_mut(site) else {
        out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:unknown site")));
        return out;
    };
    if s.wide.told.contains(&key) {
        return out;
    }
    s.wide.told.push(key);
    let extra = s.wide.told.len().saturating_sub(KEEP_TOLD);
    if extra > 0 {
        s.wide.told.drain(0..extra);
    }
    for pid in st.residents(site) {
        let l = we_perception::knowledge::Learn { conf: 0.9, imp: importance, ..we_perception::knowledge::Learn::new(fact.clone(), we_perception::knowledge::Value::text(kind), at) };
        if let Err(e) = st.knowledge.learn(ActorId::Person(pid), l) {
            out.extend(st.gap("sim.wide.rumor", format!("{pid:?}:{kind}:{e}")));
        }
    }
    out
}

/// House fires of one local day at a site with a known per-dwelling probability (w1 3.28).
pub fn house_fires(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, p_day: f64) -> Vec<SimEvent> {
    let mut out = Vec::new();
    if !(p_day > 0.0) {
        return out;
    }
    let mut addrs: Vec<Address> = st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site).filter_map(|(_, p)| p.ext.address.clone()).collect();
    addrs.sort();
    addrs.dedup();
    let seed = st.seed;
    let s = stream(seed, D_WIDE).sub("house_fire").sub(site).sub(day);
    let mut any = false;
    let mut fear: Vec<(PersonId, f64)> = Vec::new();
    for a in addrs {
        let key = a.to_string();
        if s.unit(key.as_str()) >= p_day {
            continue;
        }
        any = true;
        if let Some(x) = st.sites.get_mut(site) {
            x.wide.damage.insert(key.clone(), Damage { level: HOUSE_FIRE_LEVEL, day, cause: "house_fire".to_string() });
        }
        out.push(SimEvent::HomeDamaged { site, address: key.clone(), level: HOUSE_FIRE_LEVEL, cause: "house_fire".to_string() });
        let residents = homes::residents_of(st, site, &a);
        let mut deaths: Vec<(PersonId, String)> = Vec::new();
        for pid in residents {
            // Items lying in the burnt home are gone: the household stock of consumables (w1 3.28 gear).
            let lost: Vec<(we_contracts::keys::GoodId, u32)> = st.people.get(pid).map(|p| p.econ.stock.0.iter().filter(|(g, n)| **n > 0 && crate::gear::spec(g.as_str()).is_none()).map(|(g, n)| (g.clone(), *n)).collect()).unwrap_or_default();
            if !lost.is_empty() {
                let fx: Vec<Effect> = lost.iter().map(|(g, n)| Effect::Thing { from: Party::Person(pid), to: Party::World, good: g.clone(), count: *n as i32 }).collect();
                match apply_effects(st, or, &fx, None, at) {
                    Ok(_) => out.push(SimEvent::ItemsLost { who: pid, goods: lost.iter().map(|(g, _)| g.as_str().to_string()).collect(), cause: "house_fire".to_string() }),
                    Err(e) => out.extend(st.gap("sim.wide.items", e)),
                }
            }
            if s.sub("death").unit(pid) < FIRE_DEATH_P {
                deaths.push((pid, "house_fire".to_string()));
            } else {
                fear.push((pid, 100.0 * FIRE_DEATH_P));
            }
            if let Some(p) = st.people.get_mut(pid) {
                // the home of this day: `ext.home` can still name one lost before the graph was rebuilt
                let home = crate::hazards::home_on(seed, p, day);
                p.ext.home = home;
                p.ext.displaced = Some(Displaced { day, cause: "house_fire".to_string(), from: a.clone(), home });
            }
            out.push(SimEvent::Displaced { who: pid, cause: "house_fire".to_string() });
        }
        out.extend(apply_deaths(st, &deaths, at));
    }
    if any {
        out.extend(rumor(st, site, "house_fire", day, 0.6, at));
        out.extend(homes::assign(st));
        // after the new addresses: they decide where the frightened can run
        out.extend(crate::hazards::frighten(st, or, at, "house_fire", fear));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::keys::FactId;
    use we_core::time::Span;

    fn rumor_gaps(ev: &[SimEvent]) -> Vec<&str> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:") => Some(code.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_resident_who_cannot_learn_the_rumour_is_a_gap_and_the_others_still_learn_it() {
        let or = oracles(false);
        let (mut st, ids) = world(43, &or);
        let at = st.now.saturating_add(Span::minutes(1));
        let day = LocalDay(3);
        // The ledger refuses to write into a suspended mind.
        st.knowledge.suspend(ActorId::Person(ids[0]), st.now).expect("suspend");
        let ev = rumor(&mut st, site_a(), "wildfire", day, 0.6, at);
        let gaps = rumor_gaps(&ev);
        assert_eq!(gaps.len(), 1, "{ev:?}");
        assert!(gaps[0].contains(&format!("{:?}", ids[0])), "{gaps:?}");
        let fact = FactId::new("hazard.wildfire.d3").expect("fact");
        let here = st.residents(site_a());
        assert!(here.len() > 1);
        for pid in here {
            assert_eq!(st.knowledge.belief(ActorId::Person(pid), &fact, at).is_some(), pid != ids[0], "{pid:?}");
        }
        // told once: the second telling of the same day is silent
        assert!(rumor(&mut st, site_a(), "wildfire", day, 0.6, at).is_empty());
    }

    #[test]
    fn a_rumour_with_a_bad_fact_key_is_a_gap_and_is_not_remembered_as_told() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let at = st.now;
        let ev = rumor(&mut st, site_a(), "Bad Kind", LocalDay(3), 0.6, at);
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
            let place_of = |a: &Address| crate::hazards::home_place_id(we_core::id::WorldSeed(seed), site_a(), &a.to_string());
            for pid in st.residents(site_a()) {
                let ext = &mut st.people.get_mut(pid).expect("p").ext;
                ext.home = ext.address.as_ref().map(place_of);
            }
            let at = st.now;
            house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            let second: Vec<(PersonId, Address)> = st.residents(site_a()).into_iter().map(|p| (p, st.people.get(p).and_then(|p| p.ext.address.clone()).expect("address"))).collect();
            house_fires(&mut st, &or, site_a(), LocalDay(4), at, 1.0);
            for (pid, a) in second {
                let p = st.people.get(pid).expect("p");
                if !p.core.alive {
                    continue;
                }
                twice += 1;
                let d = p.ext.displaced.as_ref().expect("displaced");
                assert_eq!((&d.from, d.home, p.ext.home), (&a, Some(place_of(&a)), Some(place_of(&a))), "seed {seed}: {pid:?}");
            }
        }
        assert!(twice > 0, "somebody lives through both fires");
    }

    #[test]
    fn house_fires_report_the_witnesses_who_could_not_learn_of_the_fire() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let at = st.now.saturating_add(Span::minutes(1));
        for pid in st.residents(site_a()) {
            st.knowledge.suspend(ActorId::Person(pid), st.now).expect("suspend");
        }
        let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
        let survivors = st.residents(site_a());
        assert!(!survivors.is_empty());
        assert_eq!(rumor_gaps(&ev).len(), survivors.len(), "{ev:?}");
    }
}
