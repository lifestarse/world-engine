//! Public places (s09 3.7): opening hours, which verbs need which place.

use crate::graph::tags;
use serde::{Deserialize, Serialize};
use we_contracts::config::SpaceConfig;
use we_contracts::scales::PlaceKind;
use we_contracts::space::{Place, PlaceGraph};

/// Kinds that are always open (Forest added \[NEW\]: wild land has no hours).
pub const ALWAYS_OPEN: [PlaceKind; 9] = [
    PlaceKind::Room,
    PlaceKind::Hall,
    PlaceKind::Stairs,
    PlaceKind::Yard,
    PlaceKind::Street,
    PlaceKind::Field,
    PlaceKind::Water,
    PlaceKind::Pier,
    PlaceKind::Forest,
];
/// A moment of the local calendar.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayAt {
    pub day: i64,
    /// Minute of the local day.
    pub minute: u32,
    pub day_min: u32,
    /// \[NEW\] The hours of the stalls and of the cookshops, minutes of this day; whoever works for others keeps those of
    /// the stalls.
    pub stalls: (u32, u32),
    pub cookshops: (u32, u32),
}

fn scale(h: u32, day_min: u32) -> u32 {
    (u64::from(h) * u64::from(day_min) / 24) as u32
}

/// Opening minutes (from, to) of a kind on this day; None = always open.
pub fn hours_of(kind: PlaceKind, at: &DayAt, cfg: &SpaceConfig) -> Option<(u32, u32)> {
    if ALWAYS_OPEN.contains(&kind) {
        return None;
    }
    Some(match cfg.places.hours.get(&kind) {
        Some((a, b)) => (scale(*a, at.day_min), scale(*b, at.day_min)),
        None if kind == PlaceKind::Cafe => at.cookshops,
        None => at.stalls,
    })
}

/// Open at a moment: lo <= m < hi, or wrap-around when lo > hi.
pub fn open_at(kind: PlaceKind, at: &DayAt, cfg: &SpaceConfig) -> bool {
    let Some((lo, hi)) = hours_of(kind, at, cfg) else {
        return true;
    };
    let m = at.minute;
    if lo <= hi {
        lo <= m && m < hi
    } else {
        m >= lo || m < hi
    }
}

/// Verbs that need a kind of place.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedVerb {
    Buy,
    Work,
    EatOut,
    GetTreatment,
    Ride,
    Sail,
    Sleep,
    Cook,
    Wash,
    Trade,
    Fish,
    Plough,
    Other,
}

fn has_tag(p: &Place, t: &str) -> bool {
    p.tags.iter().any(|x| x.as_str() == t)
}

/// Whether a verb can be done at a place (NEED table) and, with a time, whether the place is open.
/// 'work_place' is the person's own workplace (s09 8: per person).
pub fn place_ok(
    verb: NeedVerb,
    place: &Place,
    work_place: Option<we_core::id::PlaceId>,
    at: Option<&DayAt>,
    cfg: &SpaceConfig,
) -> bool {
    let kind_ok = match verb {
        NeedVerb::Buy => place.kind == PlaceKind::Shop,
        NeedVerb::Work => work_place.is_some_and(|w| place.id == w || place.parent == Some(w)),
        NeedVerb::EatOut => place.kind == PlaceKind::Cafe,
        NeedVerb::GetTreatment => place.kind == PlaceKind::Clinic,
        NeedVerb::Ride => place.kind == PlaceKind::Station,
        NeedVerb::Sail => place.kind == PlaceKind::Pier,
        NeedVerb::Sleep | NeedVerb::Cook | NeedVerb::Wash => {
            matches!(place.kind, PlaceKind::Room | PlaceKind::Hall) && has_tag(place, tags::HOME)
        }
        NeedVerb::Trade => place.kind == PlaceKind::Market,
        NeedVerb::Fish => place.kind == PlaceKind::Water,
        NeedVerb::Plough => place.kind == PlaceKind::Field,
        NeedVerb::Other => true,
    };
    kind_ok && at.is_none_or(|t| open_at(place.kind, t, cfg))
}

/// Places of a graph where a verb can be done now, sorted by id.
pub fn places_for(
    g: &PlaceGraph,
    verb: NeedVerb,
    work_place: Option<we_core::id::PlaceId>,
    at: Option<&DayAt>,
    cfg: &SpaceConfig,
) -> Vec<we_core::id::PlaceId> {
    let mut v: Vec<_> = g
        .places
        .iter()
        .filter(|p| place_ok(verb, p, work_place, at, cfg))
        .map(|p| p.id)
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::tests_support::plain;

    fn at(day: i64, minute: u32) -> DayAt {
        DayAt {
            day,
            minute,
            day_min: 1440,
            stalls: (360, 1080),
            cookshops: (360, 1260),
        }
    }

    #[test]
    fn hours() {
        let cfg = SpaceConfig::default();
        assert_eq!(
            hours_of(PlaceKind::Shop, &at(0, 0), &cfg),
            Some((360, 1080))
        );
        assert_eq!(
            hours_of(PlaceKind::Work, &at(0, 0), &cfg),
            Some((360, 1080))
        );
        assert_eq!(
            hours_of(PlaceKind::Station, &at(0, 0), &cfg),
            Some((300, 1440))
        );
        assert_eq!(hours_of(PlaceKind::Room, &at(0, 0), &cfg), None);
        assert!(open_at(PlaceKind::Work, &at(5, 480), &cfg));
        assert!(!open_at(PlaceKind::Shop, &at(6, 1100), &cfg));
        assert!(open_at(PlaceKind::Cafe, &at(6, 1100), &cfg));
        let mut c2 = cfg.clone();
        c2.places.hours.insert(PlaceKind::Cafe, (20, 4));
        assert!(open_at(PlaceKind::Cafe, &at(0, 60), &c2), "wrap-around");
        let shop = plain(1, PlaceKind::Shop, Some(30.0));
        assert!(place_ok(
            NeedVerb::Buy,
            &shop,
            None,
            Some(&at(0, 600)),
            &cfg
        ));
        assert!(!place_ok(
            NeedVerb::Buy,
            &shop,
            None,
            Some(&at(0, 100)),
            &cfg
        ));
        assert!(!place_ok(NeedVerb::Work, &shop, None, None, &cfg));
        assert!(place_ok(NeedVerb::Work, &shop, Some(shop.id), None, &cfg));
    }

    /// DECISIONS 22: a kind without its opening hours keeps those of the stalls.
    #[test]
    fn unset_hours_are_those_of_the_stalls() {
        let mut cfg = SpaceConfig::default();
        assert_eq!(
            hours_of(PlaceKind::Market, &at(0, 0), &cfg),
            Some((360, 840))
        );
        cfg.places.hours.clear();
        for kind in [PlaceKind::Market, PlaceKind::Station, PlaceKind::Clinic] {
            assert_eq!(
                hours_of(kind, &at(0, 0), &cfg),
                Some((360, 1080)),
                "{kind:?}"
            );
        }
    }
}
