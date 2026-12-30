//! \[NEW\] The wood around a settlement: what stands and lies there to be burnt, what grows and what rots. Whoever
//! gathers, fells or buys wood takes it from here, so a country that burns more than it grows goes bare. It follows from
//! the growth of the plants of the place (`wild::WildSite::grows_kg_day`) and from how many live on that land.
//!
//! The followed people have the share of it that falls to their heads; the others burn their own.
use crate::error::SimResult;
use crate::home_goods::FIREWOOD;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use crate::wild::{self, YEAR_DAYS};
use serde::{Deserialize, Serialize};
use we_core::id::SiteId;
use we_core::time::Instant;
use we_environ::fire::hearths::FIREWOOD_MC_PCT;
use we_mind::person::trades;

/// Of what grows in a year so much can be brought home and burnt: wood in a forest, brush, straw and dung elsewhere
/// \[unverified\].
const BURNS_SHARE: f64 = 0.3;
/// Wood nobody takes rots after so many years on the mean \[unverified\].
const ROTS_YEARS: f64 = 50.0;
/// People have gathered the growth of so many days at least before anybody looks: their season's.
const SEASON_DAYS: f64 = 40.0;

/// The wood of one head, kg as it is laid on a pile.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Woods {
    pub kg: f64,
    /// Growth in 24 h.
    pub grows_kg: f64,
    /// Up to when it has grown and rotted.
    pub at: Instant,
}

/// Lets the wood of a site grow up to `at`. The first time it is what is left where people burn what they usually burn.
/// Where nobody knows what grows there it stays unknown, and nothing sets a bound to it.
pub(crate) fn grow(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> SimResult<()> {
    wild::read(st, or, site)?;
    let Some(s) = st.sites.get_mut(site) else {
        return Ok(());
    };
    let grows = s.wild.as_ref().and_then(wild::WildSite::grows_kg_day);
    let Some(grows) = grows.filter(|_| s.population > 0) else {
        return Ok(());
    };
    let wet = 1.0 + FIREWOOD_MC_PCT / 100.0;
    let grows_kg = grows * BURNS_SHARE * wet / s.population as f64;
    let rots_days = ROTS_YEARS * YEAR_DAYS;
    let kg = match s.woods {
        Some(w) => {
            // As much rots as grows once it stands full.
            let full = grows_kg * rots_days;
            let days = at.since(w.at).as_seconds_f64().max(0.0) / 86_400.0;
            full + (w.kg - full) * we_core::math::exp(-days / rots_days)
        }
        None => {
            let used = trades::ware(FIREWOOD).map_or(0.0, trades::Ware::use_kg_day);
            ((grows_kg - used) * rots_days).max(grows_kg * SEASON_DAYS)
        }
    };
    let at = s.woods.map_or(at, |w| w.at.max(at));
    s.woods = Some(Woods { kg, grows_kg, at });
    Ok(())
}

/// The heads whose share the followed people of a site have.
fn heads(st: &WorldState, site: SiteId) -> f64 {
    st.residents(site).len().max(1) as f64
}

/// The wood the followed people of a site can still take, kg. None = nobody knows it.
pub(crate) fn left_kg(st: &WorldState, site: SiteId) -> Option<f64> {
    let woods = st.sites.get(site)?.woods?;
    Some(woods.kg.max(0.0) * heads(st, site))
}

/// Takes up to so much wood out of the country around a site and gives what there was.
pub(crate) fn fell(st: &mut WorldState, site: SiteId, kg: f64) -> f64 {
    let kg = kg.max(0.0);
    let Some(left) = left_kg(st, site) else {
        return kg;
    };
    let (got, n) = (kg.min(left), heads(st, site));
    if let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) {
        w.kg = (w.kg - got / n).max(0.0);
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SiteState;
    use crate::tests::site_a;
    use we_core::id::WorldSeed;

    #[test]
    fn a_country_gives_the_wood_it_has_and_no_more() {
        let (site, now) = (site_a(), Instant::at_minute(0));
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, 0.0, 0.0, now, 1440));
        // Nobody knows what grows there.
        assert_eq!(fell(&mut st, site, 7.0), 7.0);
        if let Some(s) = st.sites.get_mut(site) {
            s.woods = Some(Woods {
                kg: 10.0,
                grows_kg: 1.0,
                at: now,
            });
        }
        assert_eq!(fell(&mut st, site, 7.0), 7.0);
        assert_eq!(fell(&mut st, site, 7.0), 3.0);
        assert_eq!(fell(&mut st, site, 7.0), 0.0);
    }
}
