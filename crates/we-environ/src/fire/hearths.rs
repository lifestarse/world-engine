//! Hearths of a dwelling as heat and light sources (s09 3.3 derive): the household hearth burns the day's
//! firewood (stock::firewood_kg_day) over the burning hours of the day (burn_h_day, \[NEW\]: longer in the cold);
//! its power, radiant heat and flame light follow; a closed stove lets out STOVE_LIGHT_SHARE of the light.

use super::fuel::wood_ncv_dry_j_kg;
use super::sources::SourceKind;
use crate::stock::hearth_kind;
use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
use super::radiant::{source_effect, RADIATIVE_FRACTION};
use crate::dwelling::Build;
use crate::error::{positive, EnvResult};
use crate::stock::firewood_kg_day;
use crate::water::pk;
use we_contracts::env::{HeatSource, PlacePhysics};
use we_contracts::scales::HearthKind;

/// \[NEW\] Hours per 24 h a hearth burns when heating and cooking at the design cold (morning and evening fires
/// plus banked heating) [unverified]; the floor of burn_h_day.
pub const BURN_H_DAY: f64 = 8.0;
/// \[NEW\] Cooking-only fire hours per 24 h when no heating is needed [unverified].
pub const COOK_H_DAY: f64 = 3.0;
/// \[NEW\] Outside temperature at which the hearth burns all day, deg C [unverified].
pub const ALL_DAY_C: f64 = -15.0;
/// \[NEW\] Share of a closed stove's flame light that escapes through its door and draught holes [unverified].
pub const STOVE_LIGHT_SHARE: f64 = 0.05;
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

/// \[NEW\] Burning hours in a local day of 'day_h' hours from the outside temperature: COOK_H_DAY at or above the
/// heating base (no heating), rising linearly to BURN_H_DAY at the base minus a quarter of the span and to the
/// whole day at ALL_DAY_C. The two constants are per 24 h and stand for the same share of any day.
pub fn burn_h_day(t_out_c: f64, day_h: f64) -> f64 {
    use crate::dwelling::HEATING_BASE_C;
    let (cook, burn) = (COOK_H_DAY * (day_h / 24.0), BURN_H_DAY * (day_h / 24.0));
    if !t_out_c.is_finite() {
        return burn;
    }
    let span = HEATING_BASE_C - ALL_DAY_C;
    let x = ((HEATING_BASE_C - t_out_c) / span).clamp(0.0, 1.0);
    // piecewise: 0 -> cook, 0.25 -> burn, 1 -> the whole day
    if x <= 0.25 {
        cook + (burn - cook) * x / 0.25
    } else {
        burn + (day_h - burn) * (x - 0.25) / 0.75
    }
}

/// Mean power of a burning hearth, W: kg/day x NCV_dry(20 %) / (burn hours x 3600).
pub fn hearth_power_w(kg_day: f64, burn_h: f64) -> EnvResult<f64> {
    let h = positive(burn_h, "burn_h")?;
    Ok(kg_day.max(0.0) * wood_ncv_dry_j_kg(FIREWOOD_MC_PCT) / (h * 3600.0))
}

/// The hearth of a house as a heat source for a body at a distance; None without a hearth. 'air' is
/// the air of the place, 'day_s' its local day.
#[allow(clippy::too_many_arguments)]
pub fn hearth_source(b: &Build, t_out_c: f64, residents: u32, kind: Option<HearthKind>, air_ratio: f64, dist_m: f64, bsa_m2: f64, air: &PlacePhysics, day_s: f64) -> EnvResult<Option<HeatSource>> {
    let Some(k) = kind else { return Ok(None) };
    let kg = firewood_kg_day(b, t_out_c, residents, Some(k), air_ratio, air, day_s)?;
    let p = hearth_power_w(kg, burn_h_day(t_out_c, day_s / 3600.0))?;
    let mut s = source_effect(pk(hearth_key(k)), p, dist_m, bsa_m2)?;
    if !open_flame(k) {
        s.lux *= STOVE_LIGHT_SHARE;
    }
    Ok(Some(s))
}

/// Radiant part of a hearth's power, W.
pub fn radiant_w(power_w: f64) -> f64 {
    RADIATIVE_FRACTION * power_w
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
    fn power() {
        let p = hearth_power_w(10.3, 8.0).unwrap();
        assert!(p > 4_000.0 && p < 8_000.0, "{p}");
        assert!(hearth_power_w(1.0, 0.0).is_err());
        assert_eq!(radiant_w(1000.0), 300.0);
        assert!(open_flame(HearthKind::Hearth) && !open_flame(HearthKind::Stove));
    }

    #[test]
    fn burn_hours_follow_the_cold() {
        assert_eq!(burn_h_day(30.0, 24.0), COOK_H_DAY);
        assert_eq!(burn_h_day(ALL_DAY_C - 10.0, 24.0), 24.0);
        // another day length: the same shares of it
        assert_eq!(burn_h_day(ALL_DAY_C - 10.0, 30.0), 30.0);
        assert!((burn_h_day(5.0, 48.0) - 2.0 * burn_h_day(5.0, 24.0)).abs() < 1e-9);
        let base = crate::dwelling::HEATING_BASE_C;
        let q = base - 0.25 * (base - ALL_DAY_C);
        assert!((burn_h_day(q, 24.0) - BURN_H_DAY).abs() < 1e-9);
        let mut last = 0.0;
        for t in (-30..30).rev() {
            let h = burn_h_day(f64::from(t), 24.0);
            assert!(h >= last && (COOK_H_DAY..=24.0).contains(&h));
            last = h;
        }
        assert_eq!(burn_h_day(f64::NAN, 24.0), BURN_H_DAY);
    }
}
