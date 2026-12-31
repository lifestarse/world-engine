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
    /// Of `kg` so much is standing trunks, which alone make timber, and of `felled_kg` so much was cut out of them.
    #[serde(default)]
    pub stand_kg: f64,
    #[serde(default)]
    pub trunks_kg: f64,
    /// Dry stalks that can be cut there for roofs and walls, and those cut since the ground was last told, kg of straw.
    #[serde(default)]
    pub straw_kg: f64,
    #[serde(default)]
    pub mown_kg: f64,
    /// \[NEW\] Coal that lies near enough to the surface to be dug, and peat by its heat; none grows again in a life.
    #[serde(default)]
    pub coal_kg: f64,
    /// \[NEW\] Clay near the surface that holds together in the fire.
    #[serde(default)]
    pub clay_kg: f64,
}

impl Woods {
    /// A country in which nothing grows.
    pub fn none(at: Instant) -> Woods {
        Woods {
            kg: 0.0,
            full_kg: 0.0,
            grows_kg_day: 0.0,
            at,
            felled_kg: 0.0,
            stand_kg: 0.0,
            trunks_kg: 0.0,
            straw_kg: 0.0,
            mown_kg: 0.0,
            coal_kg: 0.0,
            clay_kg: 0.0,
        }
    }
}

/// What was taken out of a country since its ground was last told, kg: wood that lay or stood, trunks, stalks.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Taken {
    pub wood_kg: f64,
    pub trunks_kg: f64,
    pub straw_kg: f64,
}

/// The ground tells what stands around a site; what was taken since it was last asked (`take_felled`) is not in it yet.
pub fn stands(st: &mut WorldState, site: SiteId, now: Woods) {
    if let Some(s) = st.sites.get_mut(site) {
        // Coal and clay are told once, with the country.
        let (coal_kg, clay_kg) = s
            .woods
            .map_or((now.coal_kg, now.clay_kg), |w| (w.coal_kg, w.clay_kg));
        let was = s.woods.unwrap_or(Woods::none(now.at));
        s.woods = Some(Woods {
            kg: (now.kg - was.felled_kg).max(0.0),
            stand_kg: (now.stand_kg - was.trunks_kg).max(0.0),
            straw_kg: (now.straw_kg - was.mown_kg).max(0.0),
            felled_kg: was.felled_kg,
            trunks_kg: was.trunks_kg,
            mown_kg: was.mown_kg,
            coal_kg,
            clay_kg,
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
pub fn take_felled(st: &mut WorldState, site: SiteId) -> Taken {
    let woods = st.sites.get_mut(site).and_then(|s| s.woods.as_mut());
    woods.map_or(Taken::default(), |w| {
        let trunks_kg = std::mem::take(&mut w.trunks_kg);
        Taken {
            wood_kg: (std::mem::take(&mut w.felled_kg) - trunks_kg).max(0.0),
            trunks_kg,
            straw_kg: std::mem::take(&mut w.mown_kg),
        }
    })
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

/// The standing timber of a country and its stalks, kg. None = nobody knows the country.
pub(crate) fn trunks_kg(st: &WorldState, site: SiteId) -> Option<f64> {
    let w = st.sites.get(site)?.woods?;
    Some(w.stand_kg.min(w.kg).max(0.0))
}
pub(crate) fn straw_kg(st: &WorldState, site: SiteId) -> Option<f64> {
    Some(st.sites.get(site)?.woods?.straw_kg.max(0.0))
}

/// Trees are felled for timber: as `fell`, but only of what stands.
pub(crate) fn fell_trunks(st: &mut WorldState, site: SiteId, kg: f64) -> f64 {
    let most = trunks_kg(st, site).unwrap_or(f64::INFINITY);
    let got = fell(st, site, kg.min(most));
    if let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) {
        w.stand_kg -= got;
        w.trunks_kg += got;
    }
    got
}

/// Stalks are cut: up to so many kg of straw, and gives what there was.
pub(crate) fn mow(st: &mut WorldState, site: SiteId, kg: f64) -> f64 {
    let got = kg.max(0.0).min(straw_kg(st, site).unwrap_or(f64::INFINITY));
    if let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) {
        w.straw_kg -= got;
        w.mown_kg += got;
    }
    got
}

/// The clay of a country, kg. None = nobody knows the country.
pub(crate) fn clay_kg(st: &WorldState, site: SiteId) -> Option<f64> {
    Some(st.sites.get(site)?.woods?.clay_kg.max(0.0))
}

/// Clay is dug, no more than there is.
pub(crate) fn dig_clay(st: &mut WorldState, site: SiteId, kg: f64) {
    if let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) {
        w.clay_kg = (w.clay_kg - kg).max(0.0);
    }
}

/// Coal is dug: up to so many kg, and gives what there was.
pub(crate) fn dig_coal(st: &mut WorldState, site: SiteId, kg: f64) -> f64 {
    let Some(w) = st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) else {
        return 0.0;
    };
    let got = kg.max(0.0).min(w.coal_kg);
    w.coal_kg -= got;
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
            stand_kg: 4.0,
            ..Woods::none(now)
        };
        stands(&mut st, site, woods);
        assert_eq!(fell_trunks(&mut st, site, 7.0), 4.0);
        assert_eq!(fell(&mut st, site, 3.0), 3.0);
        assert_eq!(fell(&mut st, site, 7.0), 3.0);
        assert_eq!(fell(&mut st, site, 7.0), 0.0);
        let taken = take_felled(&mut st, site);
        assert_eq!((taken.wood_kg, taken.trunks_kg), (6.0, 4.0));
        grow(&mut st, site, now.saturating_add(Span::std_days(5)));
        assert_eq!(left_kg(&st, site), Some(5.0));
        grow(&mut st, site, now.saturating_add(Span::std_days(500)));
        assert_eq!(left_kg(&st, site), Some(12.0));
    }
}
