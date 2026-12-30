//! \[NEW\] The wood of the country around a settlement, as far as its followed people have a share in that country. It
//! stands on the ground of the open country (`WorldState::wild_place`), whose growth and rot are those of the ground; the
//! facade tells what stands there (`stands`) and takes out of it what was felled here (`take_felled`). Whoever gathers,
//! fells or buys wood takes it from here, so a country that burns more than it grows goes bare.
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use we_core::id::SiteId;
use we_core::time::Instant;

/// Wood by the kg of firewood on a pile.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Woods {
    /// Stands and lies there.
    pub kg: f64,
    /// As much stood there when nobody had taken any.
    pub full_kg: f64,
    /// So much the ground gives in 24 h where people take what lies there.
    pub grows_kg_day: f64,
    /// Up to when `kg` is told, by the ground or by `grow`.
    pub at: Instant,
    /// Taken since the ground was last told.
    #[serde(default)]
    pub felled_kg: f64,
}

/// The ground tells what stands around a site; what was taken since it was last asked (`take_felled`) is not in it yet.
pub fn stands(st: &mut WorldState, site: SiteId, now: Woods) {
    if let Some(s) = st.sites.get_mut(site) {
        let felled_kg = s.woods.map_or(0.0, |w| w.felled_kg);
        let kg = (now.kg - felled_kg).max(0.0);
        s.woods = Some(Woods {
            kg,
            felled_kg,
            ..now
        });
    }
}

/// Between two looks at the ground, as in a long skip, the wood grows on as the ground was last seen to give it.
pub(crate) fn grow(st: &mut WorldState, site: SiteId, at: Instant) {
    let woods = st.sites.get_mut(site).and_then(|s| s.woods.as_mut());
    if let Some(w) = woods.filter(|w| at > w.at) {
        let days = at.since(w.at).as_seconds_f64() / 86_400.0;
        w.kg = (w.kg + w.grows_kg_day * days).min(w.full_kg.max(w.kg));
        w.at = at;
    }
}

/// What was taken since the last call: the ground has to give it.
pub fn take_felled(st: &mut WorldState, site: SiteId) -> f64 {
    let woods = st.sites.get_mut(site).and_then(|s| s.woods.as_mut());
    woods.map_or(0.0, |w| std::mem::take(&mut w.felled_kg))
}

/// The wood the followed people of a site can still take, kg. None = nobody knows the country.
pub(crate) fn left_kg(st: &WorldState, site: SiteId) -> Option<f64> {
    Some(st.sites.get(site)?.woods?.kg.max(0.0))
}

/// Takes up to so much wood out of the country around a site and gives what there was.
pub(crate) fn fell(st: &mut WorldState, site: SiteId, kg: f64) -> f64 {
    let kg = kg.max(0.0);
    let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) else {
        return kg;
    };
    let got = kg.min(w.kg.max(0.0));
    w.kg -= got;
    w.felled_kg += got;
    got
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SiteState;
    use crate::tests::site_a;
    use we_core::id::WorldSeed;
    use we_core::time::Span;

    #[test]
    fn a_country_gives_the_wood_it_has_and_no_more() {
        let (site, now) = (site_a(), Instant::at_minute(0));
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, 0.0, 0.0, now, 1440));
        // Nobody knows what grows there.
        assert_eq!(fell(&mut st, site, 7.0), 7.0);
        let woods = Woods {
            kg: 10.0,
            full_kg: 12.0,
            grows_kg_day: 1.0,
            at: now,
            felled_kg: 0.0,
        };
        stands(&mut st, site, woods);
        assert_eq!(fell(&mut st, site, 7.0), 7.0);
        assert_eq!(fell(&mut st, site, 7.0), 3.0);
        assert_eq!(fell(&mut st, site, 7.0), 0.0);
        assert_eq!(take_felled(&mut st, site), 10.0);
        grow(&mut st, site, now.saturating_add(Span::std_days(5)));
        assert_eq!(left_kg(&st, site), Some(5.0));
        grow(&mut st, site, now.saturating_add(Span::std_days(500)));
        assert_eq!(left_kg(&st, site), Some(12.0));
    }
}
