//! Hearths and lights of a place (s09 3.17 fire_hearths): which fires a place has by its era and role, and which
//! of them burn now. The heat of a home with a hearth is in `crate::hearth_house`.

use super::sources::SourceKind;
use crate::stock::hearth_kind;
use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
use we_contracts::scales::HearthKind;

/// Air-dry firewood moisture, % of dry mass (Wood Handbook: 12-20 %) [unverified].
pub const FIREWOOD_MC_PCT: f64 = 20.0;

pub fn hearth_key(k: HearthKind) -> &'static str {
    match k {
        HearthKind::Hearth => "hearth",
        HearthKind::Stove => "stove",
        HearthKind::Range => "range",
    }
}

/// \[NEW\] Share of the fire power that leaves as open flame (radiant + light): an open hearth radiates
/// freely; a closed stove or range only through its walls (radiative fraction kept, light 0).
pub fn open_flame(k: HearthKind) -> bool {
    k == HearthKind::Hearth
}

/// Outdoor air below this is "cold" for the hearth rule: the heating base (CIBSE TM41 degree-days, UK base).
pub const COLD_BELOW_C: f64 = crate::dwelling::HEATING_BASE_C;
/// Sun below civil twilight is "dark" for the light rule, deg.
pub const CIVIL_TWILIGHT_DEG: f64 = -6.0;
/// Hearth position, relative arena coordinates (by the wall facing the door).
pub const HEARTH_AT: (f64, f64) = (0.0, 0.5);
/// Light position, relative arena coordinates (the middle).
pub const LIGHT_AT: (f64, f64) = (0.5, 0.5);
/// Campfire position in a camp, relative arena coordinates.
pub const CAMP_AT: (f64, f64) = (0.5, 0.5);

/// Role of a place for fire (s09 3.17 fire_hearths.room_role).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireRole {
    /// Outdoors on the road: a campfire.
    Camp,
    /// The kitchen of a dwelling: the hearth stands here.
    Kitchen,
    /// A living room of a dwelling with no kitchen: the hearth stands here.
    RoomHearth,
    /// A living room of a dwelling that has a kitchen elsewhere: light only.
    Room,
}

/// Role of a place: outdoors -> Camp if in transit else none; a room -> Kitchen if it is the kitchen,
/// RoomHearth if its dwelling has no kitchen, else Room; other kinds -> none.
pub fn room_role(outdoor: bool, in_transit: bool, is_room: bool, is_kitchen: bool, dwelling_has_kitchen: bool) -> Option<FireRole> {
    if outdoor {
        return in_transit.then_some(FireRole::Camp);
    }
    if !is_room {
        return None;
    }
    Some(if is_kitchen {
        FireRole::Kitchen
    } else if dwelling_has_kitchen {
        FireRole::Room
    } else {
        FireRole::RoomHearth
    })
}

/// Light of an era: oil lamp up to iron, candle up to early modern, kerosene (an oil lamp) industrial, none modern.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    OilLamp,
    Candle,
    Kerosene,
}

impl LightKind {
    /// The fire source kind it burns as.
    pub fn source(self) -> SourceKind {
        match self {
            LightKind::OilLamp | LightKind::Kerosene => SourceKind::OilLamp,
            LightKind::Candle => SourceKind::Candle,
        }
    }
}

pub fn light_kind(tech: TechTier) -> Option<LightKind> {
    if tech <= TechTier::Iron {
        Some(LightKind::OilLamp)
    } else if tech <= TechTier::EarlyModern {
        Some(LightKind::Candle)
    } else if tech == TechTier::Industrial {
        Some(LightKind::Kerosene)
    } else {
        None
    }
}

/// What a place fire is for.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "role", content = "kind")]
pub enum PlaceFireRole {
    Camp,
    Hearth(HearthKind),
    Light(LightKind),
}

/// One fire of a place (s09 3.17 derive): the source kind, its role, whether it burns now and where it stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceFire {
    pub kind: SourceKind,
    pub role: PlaceFireRole,
    pub lit: bool,
    /// Relative arena position (0..1, 0..1).
    pub at: (f64, f64),
}

/// The moment's needs of a place.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FireNeeds {
    /// Meal window of the schedule.
    pub cook: bool,
    /// Outdoor air below COLD_BELOW_C.
    pub cold: bool,
    /// Sun below CIVIL_TWILIGHT_DEG.
    pub dark: bool,
    /// Someone is awake there.
    pub awake: bool,
}

impl FireNeeds {
    /// Needs from the outdoor air and the sun elevation.
    pub fn of(cook: bool, t_out_c: f64, sun_elev_deg: f64, awake: bool) -> FireNeeds {
        FireNeeds { cook, cold: t_out_c < COLD_BELOW_C, dark: sun_elev_deg < CIVIL_TWILIGHT_DEG, awake }
    }
}

/// The fires of a place (s09 3.17 fire_hearths.derive): none without fire (fire_ok false) or a role; a camp has
/// one campfire, lit if dark, cold or cooking; a kitchen or a room hearth has the era's hearth (none modern), lit if
/// cooking or cold; any role gets the era's light when dark and someone is awake.
pub fn derive(role: Option<FireRole>, tech: TechTier, n: FireNeeds, fire_ok: bool) -> Vec<PlaceFire> {
    let Some(role) = role.filter(|_| fire_ok) else { return Vec::new() };
    if role == FireRole::Camp {
        return vec![PlaceFire { kind: SourceKind::Campfire, role: PlaceFireRole::Camp, lit: n.dark || n.cold || n.cook, at: CAMP_AT }];
    }
    let mut out = Vec::new();
    if let (Some(hk), FireRole::Kitchen | FireRole::RoomHearth) = (hearth_kind(tech), role) {
        out.push(PlaceFire { kind: SourceKind::Campfire, role: PlaceFireRole::Hearth(hk), lit: n.cook || n.cold, at: HEARTH_AT });
    }
    if let Some(lk) = light_kind(tech).filter(|_| n.dark && n.awake) {
        out.push(PlaceFire { kind: lk.source(), role: PlaceFireRole::Light(lk), lit: true, at: LIGHT_AT });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_fires() {
        let night = FireNeeds::of(false, 20.0, -10.0, true);
        let camp = derive(Some(FireRole::Camp), TechTier::Modern, night, true);
        assert_eq!(camp.len(), 1);
        assert!(camp[0].lit && camp[0].kind == SourceKind::Campfire && camp[0].at == CAMP_AT);
        let warm_day = FireNeeds::of(false, 20.0, 30.0, true);
        assert!(!derive(Some(FireRole::Camp), TechTier::Iron, warm_day, true)[0].lit);
        assert!(derive(Some(FireRole::Camp), TechTier::Iron, night, false).is_empty(), "no fire in this world");
        assert!(derive(None, TechTier::Iron, night, true).is_empty());
        // medieval kitchen on a cold evening: a lit stove and a candle
        let cold_eve = FireNeeds::of(false, 2.0, -8.0, true);
        let k = derive(Some(FireRole::Kitchen), TechTier::Medieval, cold_eve, true);
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].role, PlaceFireRole::Hearth(HearthKind::Stove));
        assert!(k[0].lit && k[0].at == HEARTH_AT);
        assert_eq!(k[1].role, PlaceFireRole::Light(LightKind::Candle));
        assert!(k[1].kind == SourceKind::Candle && k[1].at == LIGHT_AT);
        // a room of a dwelling with a kitchen gets light only; asleep: nothing
        assert_eq!(derive(Some(FireRole::Room), TechTier::Bronze, cold_eve, true).len(), 1);
        let asleep = FireNeeds { awake: false, ..cold_eve };
        assert!(derive(Some(FireRole::Room), TechTier::Bronze, asleep, true).is_empty());
        // hearth unlit on a warm day with no cooking, lit while cooking
        let h = derive(Some(FireRole::RoomHearth), TechTier::Neolithic, warm_day, true);
        assert_eq!(h.len(), 1);
        assert!(!h[0].lit && h[0].role == PlaceFireRole::Hearth(HearthKind::Hearth));
        assert!(derive(Some(FireRole::RoomHearth), TechTier::Neolithic, FireNeeds { cook: true, ..warm_day }, true)[0].lit);
        // modern: no hearth, no flame light
        assert!(derive(Some(FireRole::Kitchen), TechTier::Modern, cold_eve, true).is_empty());
        let ind = derive(Some(FireRole::Kitchen), TechTier::Industrial, cold_eve, true);
        assert_eq!(ind[0].role, PlaceFireRole::Hearth(HearthKind::Range));
        assert!(ind[1].kind == SourceKind::OilLamp && ind[1].role == PlaceFireRole::Light(LightKind::Kerosene));
        assert_eq!(room_role(true, true, false, false, false), Some(FireRole::Camp));
        assert_eq!(room_role(true, false, false, false, false), None);
        assert_eq!(room_role(false, false, true, true, true), Some(FireRole::Kitchen));
        assert_eq!(room_role(false, false, true, false, true), Some(FireRole::Room));
        assert_eq!(room_role(false, false, true, false, false), Some(FireRole::RoomHearth));
        assert_eq!(room_role(false, false, false, false, false), None);
    }

    #[test]
    fn only_the_open_hearth_shows_its_flame() {
        assert!(open_flame(HearthKind::Hearth) && !open_flame(HearthKind::Stove) && !open_flame(HearthKind::Range));
    }
}
