//! \[NEW\] What a thing was before it was a thing: the trunks, the wood, the clay and the ore that go into a kg of a ware, and
//! the fuel that fires, forges and smelts it. All of it comes out of the country around the settlement (`woods`,
//! `WorldState::dug`), also for what its stores are filled with and what a home began with. A country that has too little of
//! one gives fewer things. Metal is smelted with charred wood, for coal spoils it; pots, bricks and lime are fired with
//! coal where it lies near the surface, else with wood. The numbers are `data/raw.json` \[A\].
use crate::state::WorldState;
use crate::woods;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Grain, Sink, Stuff};
use we_core::id::SiteId;
use we_core::time::Instant;
use we_mind::person::trades;

/// Kg of the country in a kg of a thing, and MJ of any fire.
#[derive(Copy, Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    /// Wood that lies or stands, and that of standing trunks alone.
    wood: f64,
    trunks: f64,
    /// Wood that is charred first and burnt in the forge or the furnace.
    charred: f64,
    /// Clay, and rock with ore in it.
    earth: f64,
    rock: f64,
    heat_mj: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    /// Heat of a kg of air-dry wood and of coal.
    wood_mj_kg: f64,
    coal_mj_kg: f64,
    of: BTreeMap<SpecKey, Raw>,
}

#[allow(clippy::panic)]
fn data() -> &'static RawFile {
    static DATA: OnceLock<RawFile> = OnceLock::new();
    DATA.get_or_init(
        || match serde_json::from_str(include_str!("../data/raw.json")) {
            Ok(d) => d,
            Err(e) => panic!("embedded raw.json is invalid: {e}"),
        },
    )
}

/// Works lie at most so deep in one another.
const DEEP: u8 = 8;

/// \[NEW\] Where that comes from of which a thing is made.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Inputs {
    /// All of it out of the country.
    Country,
    /// The wares in it out of a store; its metal is smelted here.
    Store,
    /// Its metal too was bought.
    Bought,
}

impl Raw {
    fn add(&mut self, o: Raw, kg: f64) {
        self.wood += o.wood * kg;
        self.trunks += o.trunks * kg;
        self.charred += o.charred * kg;
        self.earth += o.earth * kg;
        self.rock += o.rock * kg;
        self.heat_mj += o.heat_mj * kg;
    }

    /// Of a kg of a thing, with what it is made of as far as that does not come from elsewhere.
    fn of(spec: &SpecKey, from: Inputs, deep: u8) -> Raw {
        let mut out = data().of.get(spec).copied().unwrap_or_default();
        if let Some(w) = trades::work(spec).filter(|_| deep > 0) {
            let brings = w.brings.iter().filter(|_| from != Inputs::Bought);
            let takes = w.takes.iter().filter(|_| from == Inputs::Country);
            for (input, kg) in brings.chain(takes) {
                out.add(Raw::of(input, Inputs::Country, deep - 1), *kg);
            }
        }
        out
    }
}

/// \[NEW\] Wood in a kg of a ware or a metal with that of its fire, and the trunks in it, without what it is made of, kg.
pub(crate) fn wood_in(spec: &SpecKey) -> (f64, f64) {
    let raw = data().of.get(spec).copied().unwrap_or_default();
    (
        raw.wood + raw.charred + raw.heat_mj / data().wood_mj_kg,
        raw.trunks,
    )
}

/// Earth and rock are dug out of the country. Where nobody knows the ground nobody can take them out of it.
pub(crate) fn dig(st: &mut WorldState, site: SiteId, earth_kg: f64, rock_kg: f64) {
    if woods::left_kg(st, site).is_some() && earth_kg + rock_kg > 0.0 {
        let row = st.dug.entry(site).or_default();
        row.earth_kg += earth_kg;
        row.rock_kg += rock_kg;
    }
}

/// Wood that was felled burns: its ash lies in the yard.
fn burn_wood(st: &mut WorldState, site: SiteId, kg: f64, at: Instant) {
    if let Some(l) = crate::home_goods::grown_wood(st, kg, at) {
        let yard = st.yard(site);
        crate::home_goods::to_ash(st, Some(yard), &l.stuff);
    }
}

/// The share of so much heat for which the country has the fuel.
pub(crate) fn heat_there(st: &WorldState, site: SiteId, mj: f64) -> f64 {
    let Some(w) = st.sites.get(site).and_then(|s| s.woods) else {
        return 1.0;
    };
    let has = w.coal_kg * data().coal_mj_kg + w.kg.max(0.0) * data().wood_mj_kg;
    if mj > has {
        has / mj
    } else {
        1.0
    }
}

/// A kiln burns so much: coal first, then wood. Gives the share it got.
pub(crate) fn fire(st: &mut WorldState, site: SiteId, mj: f64, at: Instant) -> f64 {
    if mj.is_nan() || mj <= 0.0 {
        return 1.0;
    }
    let coal = woods::dig_coal(st, site, mj / data().coal_mj_kg);
    if let Some(g) = Grain::from_kg(coal).filter(|g| *g > Grain::ZERO) {
        let stuff = Stuff::from([("coal".to_string(), g)]);
        st.matter_out.came(Sink::Ground, &stuff);
        st.matter_out.out(Sink::Air, &stuff);
    }
    let by_coal = coal * data().coal_mj_kg;
    let wood = woods::fell(st, site, ((mj - by_coal) / data().wood_mj_kg).max(0.0));
    burn_wood(st, site, wood, at);
    ((by_coal + wood * data().wood_mj_kg) / mj).min(1.0)
}

/// So many kg of a ware are made out of the country: gives how many it had the wood, the clay and the fuel for. What the country does not give (cloth) is not asked for here.
pub(crate) fn win(
    st: &mut WorldState,
    site: SiteId,
    spec: &SpecKey,
    kg: f64,
    from: Inputs,
    at: Instant,
) -> f64 {
    let raw = Raw::of(spec, from, DEEP);
    let mut kg = kg.max(0.0);
    if raw == Raw::default() || kg <= 0.0 {
        return kg;
    }
    let trunks = woods::trunks_kg(st, site).unwrap_or(f64::INFINITY);
    let wood = woods::left_kg(st, site).unwrap_or(f64::INFINITY);
    let clay = woods::clay_kg(st, site).unwrap_or(f64::INFINITY);
    let all_wood = raw.wood + raw.trunks + raw.charred;
    for (need, has) in [(raw.trunks, trunks), (all_wood, wood), (raw.earth, clay)] {
        if need * kg > has {
            kg = has / need;
        }
    }
    kg *= heat_there(st, site, raw.heat_mj * kg);
    let in_it = (raw.wood + raw.trunks) * kg;
    woods::fell_trunks(st, site, raw.trunks * kg);
    woods::fell(st, site, (raw.wood + raw.charred) * kg);
    // Shavings and stumps go into the fire too.
    let burnt = raw.charred * kg + (in_it - kg).max(0.0);
    burn_wood(st, site, burnt, at);
    dig(st, site, raw.earth * kg, raw.rock * kg);
    woods::dig_clay(st, site, raw.earth * kg);
    fire(st, site, raw.heat_mj * kg, at);
    kg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SiteState;
    use crate::tests::site_a;
    use crate::woods::Woods;
    use we_core::id::WorldSeed;

    #[test]
    fn a_country_without_trees_makes_no_iron_and_coal_fires_its_pots() {
        let (site, now) = (site_a(), Instant::at_minute(0));
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, 0.0, 0.0, now, 1440));
        let key = |s: &str| SpecKey::new(s).unwrap();
        let bare = Woods {
            coal_kg: 1000.0,
            clay_kg: 100.0,
            ..Woods::none(now)
        };
        crate::woods::stands(&mut st, site, bare);
        assert_eq!(
            win(&mut st, site, &key("knife"), 1.0, Inputs::Country, now),
            0.0
        );
        assert_eq!(
            win(&mut st, site, &key("jar"), 6.0, Inputs::Country, now),
            6.0
        );
        assert!(st.sites.get(site).unwrap().woods.unwrap().coal_kg < 1000.0);
        assert!(st.dug[&site].earth_kg > 6.0);
        // More pots than there is clay nobody makes.
        let more = win(&mut st, site, &key("jar"), 1000.0, Inputs::Country, now);
        assert!(more > 0.0 && more < 100.0);
        assert_eq!(
            win(&mut st, site, &key("cloth"), 1.0, Inputs::Country, now),
            1.0
        );
    }
}
