//! Public places (s09 3.7): opening hours, work days, which verbs need which place.

use crate::graph::tags;
use serde::{Deserialize, Serialize};
use we_contracts::config::SpaceConfig;
use we_contracts::scales::PlaceKind;
use we_contracts::space::{Place, PlaceGraph};

/// Kinds that are always open (Forest added \[NEW\]: wild land has no hours).
pub const ALWAYS_OPEN: [PlaceKind; 9] = [PlaceKind::Room, PlaceKind::Hall, PlaceKind::Stairs, PlaceKind::Yard, PlaceKind::Street, PlaceKind::Field, PlaceKind::Water, PlaceKind::Pier, PlaceKind::Forest];
/// Shop hours, h (verbs.HOURS).
pub const SHOP_HOURS: (u32, u32) = (8, 21);
/// Cafe hours, h.
pub const CAFE_HOURS: (u32, u32) = (8, 22);
/// Earliest shift start, latest shift start and shift length, h: span 7-17.
pub const SHIFT_FIRST_H: u32 = 7;
pub const SHIFT_LAST_H: u32 = 9;
pub const SHIFT_LEN_H: u32 = 8;
/// Work days per 7-day week.
pub const WORK_DAYS: i64 = 5;

/// A moment of the local calendar.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayAt {
    pub day: i64,
    /// Minute of the local day.
    pub minute: u32,
    pub day_min: u32,
    pub week_offset: u8,
}

impl DayAt {
    pub fn weekday(&self) -> i64 {
        (self.day + i64::from(self.week_offset)).rem_euclid(7)
    }
}

fn scale(h: u32, day_min: u32) -> u32 {
    (u64::from(h) * u64::from(day_min) / 24) as u32
}

/// Opening minutes (from, to) of a kind in a day of 'day_min' minutes; None = always open.
pub fn hours_of(kind: PlaceKind, day_min: u32, cfg: &SpaceConfig) -> Option<(u32, u32)> {
    if ALWAYS_OPEN.contains(&kind) {
        return None;
    }
    let (a, b) = match cfg.places.hours.get(&kind) {
        Some(h) => *h,
        None => match kind {
            PlaceKind::Shop => SHOP_HOURS,
            PlaceKind::Cafe => CAFE_HOURS,
            _ => (SHIFT_FIRST_H, SHIFT_LAST_H + SHIFT_LEN_H),
        },
    };
    Some((scale(a, day_min), scale(b, day_min)))
}

/// Kinds governed by shifts keep work days (not shops, cafes or configured kinds).
pub fn keeps_workdays(kind: PlaceKind, cfg: &SpaceConfig) -> bool {
    !ALWAYS_OPEN.contains(&kind) && !matches!(kind, PlaceKind::Shop | PlaceKind::Cafe) && !cfg.places.hours.contains_key(&kind)
}

/// Open at a moment: lo <= m < hi, or wrap-around when lo > hi; shift kinds only on work days.
pub fn open_at(kind: PlaceKind, at: &DayAt, cfg: &SpaceConfig) -> bool {
    let Some((lo, hi)) = hours_of(kind, at.day_min, cfg) else { return true };
    if keeps_workdays(kind, cfg) && at.weekday() >= WORK_DAYS {
        return false;
    }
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
pub fn place_ok(verb: NeedVerb, place: &Place, work_place: Option<we_core::id::PlaceId>, at: Option<&DayAt>, cfg: &SpaceConfig) -> bool {
    let kind_ok = match verb {
        NeedVerb::Buy => place.kind == PlaceKind::Shop,
        NeedVerb::Work => work_place.is_some_and(|w| place.id == w || place.parent == Some(w)),
        NeedVerb::EatOut => place.kind == PlaceKind::Cafe,
        NeedVerb::GetTreatment => place.kind == PlaceKind::Clinic,
        NeedVerb::Ride => place.kind == PlaceKind::Station,
        NeedVerb::Sail => place.kind == PlaceKind::Pier,
        NeedVerb::Sleep | NeedVerb::Cook | NeedVerb::Wash => matches!(place.kind, PlaceKind::Room | PlaceKind::Hall) && has_tag(place, tags::HOME),
        NeedVerb::Trade => place.kind == PlaceKind::Market,
        NeedVerb::Fish => place.kind == PlaceKind::Water,
        NeedVerb::Plough => place.kind == PlaceKind::Field,
        NeedVerb::Other => true,
    };
    kind_ok && at.is_none_or(|t| open_at(place.kind, t, cfg))
}

/// Places of a graph where a verb can be done now, sorted by id.
pub fn places_for(g: &PlaceGraph, verb: NeedVerb, work_place: Option<we_core::id::PlaceId>, at: Option<&DayAt>, cfg: &SpaceConfig) -> Vec<we_core::id::PlaceId> {
    let mut v: Vec<_> = g.places.iter().filter(|p| place_ok(verb, p, work_place, at, cfg)).map(|p| p.id).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::tests_support::plain;

    #[test]
    fn hours() {
        let cfg = SpaceConfig::default();
        assert_eq!(hours_of(PlaceKind::Shop, 1440, &cfg), Some((480, 1260)));
        assert_eq!(hours_of(PlaceKind::Work, 1440, &cfg), Some((420, 1020)));
        assert_eq!(hours_of(PlaceKind::Station, 1440, &cfg), Some((300, 1440)));
        assert_eq!(hours_of(PlaceKind::Room, 1440, &cfg), None);
        let at = |day, minute| DayAt { day, minute, day_min: 1440, week_offset: 0 };
        assert!(open_at(PlaceKind::Work, &at(0, 480), &cfg));
        assert!(!open_at(PlaceKind::Work, &at(5, 480), &cfg));
        assert!(open_at(PlaceKind::Shop, &at(6, 600), &cfg), "shop open on Sunday");
        assert!(!open_at(PlaceKind::Shop, &at(6, 1300), &cfg));
        let mut c2 = cfg.clone();
        c2.places.hours.insert(PlaceKind::Cafe, (20, 4));
        assert!(open_at(PlaceKind::Cafe, &at(0, 60), &c2), "wrap-around");
        let shop = plain(1, PlaceKind::Shop, Some(30.0));
        assert!(place_ok(NeedVerb::Buy, &shop, None, Some(&at(0, 600)), &cfg));
        assert!(!place_ok(NeedVerb::Buy, &shop, None, Some(&at(0, 100)), &cfg));
        assert!(!place_ok(NeedVerb::Work, &shop, None, None, &cfg));
        assert!(place_ok(NeedVerb::Work, &shop, Some(shop.id), None, &cfg));
    }

    /// DECISIONS 22: a kind without its opening hours keeps the shift span, 7-17 h (s09 3.7).
    #[test]
    fn unset_hours_are_the_shift_span() {
        let mut cfg = SpaceConfig::default();
        assert_eq!(hours_of(PlaceKind::Market, 1440, &cfg), Some((360, 840)));
        cfg.places.hours.clear();
        for kind in [PlaceKind::Market, PlaceKind::Station, PlaceKind::Clinic] {
            assert_eq!(hours_of(kind, 1440, &cfg), Some((420, 1020)), "{kind:?}");
        }
    }
}
