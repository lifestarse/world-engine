//! Wide hazards (w1 3.28): household fires per dwelling and day, damage, displacement, items
//! lost in damaged homes, eyewitness rumour. One keyed roll per (site, day, address), so the
//! result does not depend on how time is split. House fires hurt the residents (fixes w1 7.16).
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
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay};

/// Damage level of a house fire (w1 3.28).
pub const HOUSE_FIRE_LEVEL: u8 = 4;
/// Damage level from which a home is uninhabitable.
pub const DISPLACE_LEVEL: u8 = 3;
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

/// Eyewitness knowledge for everybody at the site (w1 3.28 `rumor`): each fact told once. A kind
/// that makes no fact key, and a person whose ledger refuses the fact, are gaps
/// (`sim.wide.rumor`); their events are returned.
pub fn rumor(st: &mut WorldState, site: SiteId, kind: &str, day: LocalDay, importance: f64, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let key = format!("hazard.{kind}.d{}", day.0);
    let Some(s) = st.sites.get_mut(site) else { return out };
    if s.wide.told.contains(&key) {
        return out;
    }
    let Ok(fact) = we_contracts::keys::FactId::new(key.as_str()) else {
        out.extend(st.gap("sim.wide.rumor", format!("fact key {key}")));
        return out;
    };
    s.wide.told.push(key);
    let extra = s.wide.told.len().saturating_sub(KEEP_TOLD);
    if extra > 0 {
        s.wide.told.drain(0..extra);
    }
    for pid in st.residents(site) {
        let l = we_perception::knowledge::Learn { conf: 0.9, imp: importance, ..we_perception::knowledge::Learn::new(fact.clone(), we_perception::knowledge::Value::text(kind), at) };
        if let Err(e) = st.knowledge.learn(ActorId::Person(pid), l) {
            out.extend(st.gap("sim.wide.rumor", format!("{pid:?}:{e}")));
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
    let s = stream(st.seed, D_WIDE).sub("house_fire").sub(site).sub(day);
    let mut any = false;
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
            }
            if let Some(p) = st.people.get_mut(pid) {
                p.ext.displaced = Some(Displaced { day, cause: "house_fire".to_string(), from: a.clone() });
            }
            out.push(SimEvent::Displaced { who: pid, cause: "house_fire".to_string() });
        }
        out.extend(apply_deaths(st, &deaths, at));
    }
    if any {
        out.extend(rumor(st, site, "house_fire", day, 0.6, at));
        homes::assign(st);
    }
    out
}
