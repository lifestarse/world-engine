//! Household stock (s09 3.3, `layout_stock.stock`): fire-making kit, hearth, firewood for a day, water vessels.

use crate::dwelling::{AreaKey, Build, HousingClass, HEATING_BASE_C, ROOM_MIN_M2};
use crate::error::{EnvResult, EnvironError};
use serde::{Deserialize, Serialize};
use we_contracts::env::PlacePhysics;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{PersonId, SpecKey};
use we_contracts::scales::{HearthKind, ItemKind, ItemSize};
use we_core::math;

/// Seconds of 24 h, the unit of the human daily needs below (reference, not the planet's day).
pub const NEEDS_DAY_S: f64 = 86_400.0;
/// Heat of dry firewood at 20 % MC, MJ/kg (USDA Wood Handbook) [unverified].
pub const WOOD_MJ_KG: f64 = 15.0;
/// Upper bound of open-hearth heating efficiency (AP-42 1.9 draft: fireplace without door ~7 %).
pub const HEARTH_EFF_MAX: f64 = 0.07;
/// Radiative fraction of a flame.
pub const CHI_R: f64 = 0.3;
/// Heat released per kg of O2 consumed, J/kg (Huggett 1980) [unverified].
pub const HUGGETT_J_KG_O2: f64 = 13.1e6;
/// Air drawn by an open hearth over the air its fuel needs: 1 + excess air, the middle of 1..4 for open fires
/// (laws/library.json furnace.available_heat) [unverified].
pub const OPEN_HEARTH_AIR_RATIO: f64 = 3.5;
/// Stove and range heating efficiency [unverified].
pub const STOVE_EFF: f64 = 0.70;
pub const RANGE_EFF: f64 = 0.40;
/// Cooking efficiency low end of a three-stone fire (Jetter et al. 2012, ES&T: 14-15 %).
pub const HEARTH_COOK_EFF: f64 = 0.14;
/// Single glass U, W/m2K (CIBSE).
pub const U_GLASS: f64 = 5.8;
/// Cooking heat per person and 24 h (human need, NEEDS_DAY_S), J: 2 x 3 L water heated by 80 K.
pub const COOK_J_PERSON_DAY: f64 = 2.0 * 3.0 * 4186.0 * 80.0;
/// Water store per person and day, L (Sphere Handbook 2018, water standard 1).
pub const WATER_L_PERSON_DAY: f64 = 15.0;
pub const BUCKET_L: f64 = 10.0;
pub const JAR_L: f64 = 20.0;
pub const KETTLE_L: f64 = 1.7;
pub const MATCHBOX_KG: f64 = 0.012;
pub const FLINT_KG: f64 = 0.1;
pub const BUCKET_KG: f64 = 1.5;
pub const JAR_KG: f64 = 6.0;
pub const TUB_KG_L: f64 = 0.08;
/// \[NEW\] A wash tub, L, and a cooking pot, L and kg \[unverified\].
pub const TUB_L: f64 = 40.0;
pub const POT_L: f64 = 3.0;
pub const POT_KG: f64 = 1.3;
/// \[NEW\] A blanket and a piece of spare cloth, kg \[unverified\].
pub const BLANKET_KG: f64 = 1.5;
pub const CLOTH_KG: f64 = 0.3;
pub const KETTLE_KG: f64 = 1.0;
pub const GAS_STOVE_KG: f64 = 40.0;
/// Gas burner, kW (EN 30-1-1 "medium" burner) [unverified].
pub const GAS_BURNER_KW: f64 = 1.75;

/// Hearth kind of an era (fire_hearths.hearth_kind): <= iron open hearth; <= early modern stove; industrial
/// range; modern none (gas cooker).
pub fn hearth_kind(tech: TechTier) -> Option<HearthKind> {
    if tech <= TechTier::Iron {
        Some(HearthKind::Hearth)
    } else if tech <= TechTier::EarlyModern {
        Some(HearthKind::Stove)
    } else if tech == TechTier::Industrial {
        Some(HearthKind::Range)
    } else {
        None
    }
}

/// Air change rate, 1/h: 0.5 glazed, 2.0 unglazed (CIBSE Guide A) [unverified].
pub fn ach(glazed: bool) -> f64 {
    if glazed {
        0.5
    } else {
        2.0
    }
}

/// Heat-loss coefficient UA of a dwelling, W/K (s09 3.3): walls, windows, roof and the air change, whose heat
/// is that of the place's air at the indoor temperature 'air_c'.
pub fn heat_loss_ua(b: &Build, air: &PlacePhysics, air_c: f64) -> f64 {
    let floor = if b.class == HousingClass::Dorm {
        b.area(AreaKey::DormRoom).unwrap_or(0.0)
    } else {
        [AreaKey::Room, AreaKey::Kitchen, AreaKey::Hall]
            .iter()
            .map(|k| b.area(*k).unwrap_or(0.0))
            .sum()
    }
    .max(ROOM_MIN_M2);
    let win: f64 = b.windows.values().map(|w| w.area_m2).sum();
    loss_w_k(b, floor, win, air, air_c)
}

/// The heat-loss coefficient, W/K, of 'floor' m2 of the dwelling with 'win' m2 of windows (heat_loss_ua and
/// hearth_house::hearth_house).
pub(crate) fn loss_w_k(b: &Build, floor: f64, win: f64, air: &PlacePhysics, air_c: f64) -> f64 {
    let h = b.ceiling_m;
    let mut walls = 4.0 * math::sqrt(floor) * h;
    if b.class.in_building() {
        walls *= 0.5; // half the walls face warm neighbours
    }
    let u_win = if b.glazed {
        U_GLASS
    } else {
        crate::dwelling::shutter_u(crate::materials::table())
    };
    let roof = if b.class.in_building() {
        0.0
    } else {
        floor / math::cos(math::to_rad(b.roof.pitch_deg))
    };
    let u = b.walls.u_w_m2k;
    u * (walls - win).max(0.0)
        + u_win * win
        + u * roof
        + air.rho_cp(air_c) / 3600.0 * ach(b.glazed) * floor * h
}

/// Open-hearth heating efficiency: min(0.07, 0.3 - a cp max(0, t_in - t_out) / (13.1e6 w_O2)) with the heat
/// capacity and the oxygen mass fraction of the place's air; a >= 1 finite. May be <= 0 (the hearth does not heat).
/// An error without oxygen: nothing burns.
pub fn hearth_heat_eff(
    t_in_c: f64,
    t_out_c: f64,
    air_ratio: f64,
    air: &PlacePhysics,
) -> EnvResult<f64> {
    if !(air_ratio.is_finite() && air_ratio >= 1.0) {
        return Err(EnvironError::Invalid {
            field: "air_ratio",
            why: "must be finite and >= 1",
        });
    }
    let o2 = air.o2_mass_fraction();
    if !(o2.is_finite() && o2 > 0.0) {
        return Err(EnvironError::Invalid {
            field: "air.o2_bar",
            why: "no oxygen, no fire",
        });
    }
    let loss = air_ratio * air.cp_j_kg_k * (t_in_c - t_out_c).max(0.0) / (HUGGETT_J_KG_O2 * o2);
    Ok(HEARTH_EFF_MAX.min(CHI_R - loss))
}

/// Heating efficiency of a hearth kind (the open hearth through hearth_heat_eff).
pub fn heat_eff(h: HearthKind, t_out_c: f64, air_ratio: f64, air: &PlacePhysics) -> EnvResult<f64> {
    match h {
        HearthKind::Hearth => hearth_heat_eff(HEATING_BASE_C, t_out_c, air_ratio, air),
        HearthKind::Stove => Ok(STOVE_EFF),
        HearthKind::Range => Ok(RANGE_EFF),
    }
}

/// Cooking efficiency (low end): hearth 0.14, stove 0.70, range 0.40.
pub fn cook_eff(h: HearthKind) -> f64 {
    match h {
        HearthKind::Hearth => HEARTH_COOK_EFF,
        HearthKind::Stove => STOVE_EFF,
        HearthKind::Range => RANGE_EFF,
    }
}

/// Firewood per local day of 'day_s' seconds, kg, rounded to 0.1: (heat/eff_heat + cook/eff_cook) / 15 MJ. The
/// cooking need is per 24 h, so a longer day takes more of it. No hearth (gas) -> 0.
pub fn firewood_kg_day(
    b: &Build,
    t_out_c: f64,
    residents: u32,
    hearth: Option<HearthKind>,
    air_ratio: f64,
    air: &PlacePhysics,
    day_s: f64,
) -> EnvResult<f64> {
    let Some(h) = hearth else { return Ok(0.0) };
    let t = crate::error::fin(t_out_c, "t_out_c")?;
    let day_s = crate::error::positive(day_s, "day_s")?;
    let eff = heat_eff(h, t, air_ratio, air)?;
    let heat = heat_loss_ua(b, air, HEATING_BASE_C) * (HEATING_BASE_C - t).max(0.0) * day_s;
    let heat_fuel = if eff > 0.0 { heat / eff } else { 0.0 };
    let cook_fuel =
        COOK_J_PERSON_DAY * (day_s / NEEDS_DAY_S) * f64::from(residents.max(1)) / cook_eff(h);
    Ok(math::round_to(
        (heat_fuel + cook_fuel) / (WOOD_MJ_KG * 1e6),
        1,
    ))
}

/// One stock item of a household (an item spec to materialise in the kitchen).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StockItem {
    pub spec: SpecKey,
    pub kind: ItemKind,
    /// Empty mass, kg (3 dp).
    pub mass_kg: f64,
    pub size: ItemSize,
    /// Where it lives (kitchen; dorm: dorm room).
    pub room: AreaKey,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_l: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_l: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_kw: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<PersonId>,
}

fn item(
    spec: &str,
    kind: ItemKind,
    mass: f64,
    size: ItemSize,
    room: AreaKey,
    owner: Option<PersonId>,
) -> EnvResult<StockItem> {
    Ok(StockItem {
        spec: SpecKey::new(spec).map_err(|_| EnvironError::Invalid {
            field: "spec",
            why: "bad key",
        })?,
        kind,
        mass_kg: math::round_to(mass, 3),
        size,
        room,
        count: 1,
        volume_l: None,
        water_l: None,
        fuel_kg: None,
        power_kw: None,
        owner,
    })
}

/// Whether the dwelling has piped water: modern, or industrial in a multi-unit building.
pub fn piped(b: &Build) -> bool {
    b.tech >= TechTier::Modern || (b.tech == TechTier::Industrial && b.class.in_building())
}

/// The household stock (s09 3.3): what a household of so many people has at home. The water store is what it keeps, per
/// person (Sphere). The firewood is no part of it: its pile goes by the season (we-sim: `home_goods`).
pub fn household_stock(
    b: &Build,
    residents: u32,
    owner: Option<PersonId>,
) -> EnvResult<Vec<StockItem>> {
    let n = residents.max(1);
    let room = if b.class == HousingClass::Dorm {
        AreaKey::DormRoom
    } else {
        AreaKey::Kitchen
    };
    let mut out = Vec::new();
    if b.tech >= TechTier::Industrial {
        out.push(item(
            "matches",
            ItemKind::Tool,
            MATCHBOX_KG,
            ItemSize::Tiny,
            room,
            owner,
        )?); // Walker 1826
    } else {
        out.push(item(
            "flint_steel",
            ItemKind::Tool,
            FLINT_KG,
            ItemSize::Small,
            room,
            owner,
        )?);
    }
    if hearth_kind(b.tech).is_none() {
        let mut s = item(
            "gas_cooker",
            ItemKind::Tool,
            GAS_STOVE_KG,
            ItemSize::Large,
            room,
            owner,
        )?;
        s.power_kw = Some(GAS_BURNER_KW);
        out.push(s);
    }
    let mut pot = item(
        "clay_pot",
        ItemKind::Container,
        POT_KG,
        ItemSize::Medium,
        room,
        owner,
    )?;
    pot.volume_l = Some(POT_L);
    out.push(pot);
    let bed = if b.class == HousingClass::Dorm {
        AreaKey::DormRoom
    } else {
        AreaKey::Room
    };
    for (spec, kg) in [("blanket", BLANKET_KG), ("cloth", CLOTH_KG)] {
        let mut each = item(spec, ItemKind::Misc, kg, ItemSize::Medium, bed, owner)?;
        each.count = n;
        out.push(each);
    }
    if piped(b) {
        let mut k = item(
            "kettle",
            ItemKind::Container,
            KETTLE_KG,
            ItemSize::Small,
            room,
            owner,
        )?;
        k.volume_l = Some(KETTLE_L);
        k.water_l = Some(0.0);
        out.push(k);
        return Ok(out);
    }
    let day_l = WATER_L_PERSON_DAY * f64::from(n);
    let mut bucket = item(
        "bucket",
        ItemKind::Container,
        BUCKET_KG,
        ItemSize::Medium,
        room,
        owner,
    )?;
    bucket.volume_l = Some(BUCKET_L);
    bucket.water_l = Some(0.0);
    out.push(bucket);
    if b.tech < TechTier::Medieval {
        let mut j = item(
            "jar",
            ItemKind::Container,
            JAR_KG,
            ItemSize::Medium,
            room,
            owner,
        )?;
        j.count = ((day_l / JAR_L).ceil() as u32).max(1);
        j.volume_l = Some(JAR_L);
        j.water_l = Some(JAR_L);
        out.push(j);
    } else {
        let mut t = item(
            "tub",
            ItemKind::Container,
            TUB_KG_L * TUB_L,
            ItemSize::Large,
            room,
            owner,
        )?;
        t.count = ((day_l / TUB_L).ceil() as u32).max(1);
        t.volume_l = Some(TUB_L);
        t.water_l = Some(TUB_L);
        out.push(t);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwelling::{build_dwelling, DwellingClimate};
    use we_planet::Biome;

    fn medieval() -> Build {
        let c = DwellingClimate {
            t_mean_c: Some(5.0),
            t_cold_c: Some(-8.0),
            precip_mm: Some(600.0),
            biome: Some(Biome::TemperateForest),
            slope_deg: None,
        };
        build_dwelling(
            HousingClass::House,
            TechTier::Medieval,
            &c,
            5,
            Some(500),
            1.71,
        )
    }

    /// The Earth preset of the tests.
    const AIR: PlacePhysics = PlacePhysics {
        gravity_ms2: we_core::units::G0,
        pressure_bar: 1.01325,
        o2_bar: 0.2095 * 1.01325,
        r_dry: 287.05,
        cp_j_kg_k: 1005.0,
    };

    #[test]
    fn another_planet_burns_another_amount() {
        let b = medieval();
        let kg = |air: &PlacePhysics, day_s: f64, t: f64| {
            firewood_kg_day(&b, t, 5, Some(HearthKind::Stove), 1.0, air, day_s).unwrap()
        };
        // the air change carries less heat in thin air
        let thin = AIR.at_pressure(0.3);
        assert!(heat_loss_ua(&b, &thin, 15.0) < heat_loss_ua(&b, &AIR, 15.0));
        assert!(kg(&thin, NEEDS_DAY_S, -20.0) < kg(&AIR, NEEDS_DAY_S, -20.0));
        // a day twice as long takes twice the wood, for heat and for cooking
        for t in [-20.0, 30.0] {
            assert!(
                (kg(&AIR, 2.0 * NEEDS_DAY_S, t) - 2.0 * kg(&AIR, NEEDS_DAY_S, t)).abs() < 0.151
            );
        }
        assert!(firewood_kg_day(&b, 0.0, 5, Some(HearthKind::Stove), 1.0, &AIR, 0.0).is_err());
        // less oxygen: more air has to be warmed for the same heat
        let poor = PlacePhysics { o2_bar: 0.1, ..AIR };
        let eff = |air: &PlacePhysics| hearth_heat_eff(15.5, -40.0, 15.0, air).unwrap();
        assert!(eff(&poor) < eff(&AIR));
        assert!(
            hearth_heat_eff(15.5, 0.0, 1.0, &PlacePhysics { o2_bar: 0.0, ..AIR }).is_err(),
            "no oxygen, no fire"
        );
    }

    #[test]
    fn firewood_worked_example() {
        // the example is worked with air of 0.33 Wh/(m3 K)
        let example =
            AIR.at_pressure(AIR.pressure_bar * 0.33 * 3600.0 / AIR.rho_cp(HEATING_BASE_C));
        let b = medieval();
        let kg = firewood_kg_day(
            &b,
            0.0,
            5,
            Some(HearthKind::Stove),
            1.0,
            &example,
            NEEDS_DAY_S,
        )
        .unwrap();
        assert!((kg - 10.3).abs() < 0.051, "{kg}");
        assert_eq!(
            firewood_kg_day(&b, 0.0, 5, None, 1.0, &AIR, NEEDS_DAY_S).unwrap(),
            0.0
        );
        assert!(
            firewood_kg_day(&b, 0.0, 5, Some(HearthKind::Hearth), 0.5, &AIR, NEEDS_DAY_S).is_err()
        );
        // warm day: only cooking
        let warm =
            firewood_kg_day(&b, 30.0, 5, Some(HearthKind::Stove), 1.0, &AIR, NEEDS_DAY_S).unwrap();
        assert!((warm - math::round_to(COOK_J_PERSON_DAY * 5.0 / 0.7 / 15e6, 1)).abs() < 1e-12);
    }

    #[test]
    fn heat_loss_ua_keeps_its_bits() {
        // the formula as it stood in one piece, before loss_w_k was taken out of it
        let whole = |b: &Build, floor: f64| {
            let h = b.ceiling_m;
            let mut walls = 4.0 * math::sqrt(floor) * h;
            if b.class.in_building() {
                walls *= 0.5;
            }
            let win: f64 = b.windows.values().map(|w| w.area_m2).sum();
            let u_win = if b.glazed {
                U_GLASS
            } else {
                crate::dwelling::shutter_u(crate::materials::table())
            };
            let roof = if b.class.in_building() {
                0.0
            } else {
                floor / math::cos(math::to_rad(b.roof.pitch_deg))
            };
            let u = b.walls.u_w_m2k;
            u * (walls - win).max(0.0)
                + u_win * win
                + u * roof
                + AIR.rho_cp(HEATING_BASE_C) / 3600.0 * ach(b.glazed) * floor * h
        };
        let three = |b: &Build| {
            [AreaKey::Room, AreaKey::Kitchen, AreaKey::Hall]
                .iter()
                .map(|k| b.area(*k).unwrap())
                .sum::<f64>()
        };
        let house = medieval();
        assert_eq!(
            heat_loss_ua(&house, &AIR, HEATING_BASE_C).to_bits(),
            whole(&house, three(&house)).to_bits()
        );
        let flat = build_dwelling(
            HousingClass::Flat,
            TechTier::Industrial,
            &DwellingClimate::default(),
            2,
            Some(50_000),
            1.71,
        );
        assert_eq!(
            heat_loss_ua(&flat, &AIR, HEATING_BASE_C).to_bits(),
            whole(&flat, three(&flat)).to_bits()
        );
        let dorm = build_dwelling(
            HousingClass::Dorm,
            TechTier::Medieval,
            &DwellingClimate::default(),
            3,
            Some(5000),
            1.71,
        );
        assert_eq!(
            heat_loss_ua(&dorm, &AIR, HEATING_BASE_C).to_bits(),
            whole(&dorm, dorm.area(AreaKey::DormRoom).unwrap()).to_bits()
        );
    }

    #[test]
    fn hearth_efficiency() {
        assert!((hearth_heat_eff(15.5, 15.5, 1.0, &AIR).unwrap() - 0.07).abs() < 1e-12);
        // a strongly over-ventilated hearth in deep cold heats nothing
        let cold = hearth_heat_eff(15.5, -40.0, 20.0, &AIR).unwrap();
        assert!(cold < 0.0, "{cold}");
        assert!(hearth_heat_eff(15.5, 0.0, f64::NAN, &AIR).is_err());
        assert_eq!(hearth_kind(TechTier::Iron), Some(HearthKind::Hearth));
        assert_eq!(hearth_kind(TechTier::EarlyModern), Some(HearthKind::Stove));
        assert_eq!(hearth_kind(TechTier::Industrial), Some(HearthKind::Range));
        assert_eq!(hearth_kind(TechTier::Modern), None);
    }

    #[test]
    fn stock_rules() {
        let s = household_stock(&medieval(), 5, None).unwrap();
        assert!(s.iter().any(|i| i.spec.as_str() == "flint_steel"));
        let tub = s.iter().find(|i| i.spec.as_str() == "tub").unwrap();
        assert_eq!((tub.count, tub.volume_l), (2, Some(TUB_L)));
        assert!(s
            .iter()
            .any(|i| i.spec.as_str() == "blanket" && i.count == 5));
        let ind = build_dwelling(
            HousingClass::Flat,
            TechTier::Industrial,
            &DwellingClimate::default(),
            2,
            Some(50_000),
            1.71,
        );
        let s = household_stock(&ind, 2, None).unwrap();
        assert!(s.iter().any(|i| i.spec.as_str() == "matches"));
        assert!(
            s.iter().any(|i| i.spec.as_str() == "kettle"),
            "piped water in an industrial flat"
        );
        let neo = build_dwelling(
            HousingClass::House,
            TechTier::Bronze,
            &DwellingClimate::default(),
            3,
            Some(80),
            1.71,
        );
        let s = household_stock(&neo, 3, None).unwrap();
        let jar = s.iter().find(|i| i.spec.as_str() == "jar").unwrap();
        assert_eq!(jar.count, (15.0f64 * 3.0 / 20.0).ceil() as u32);
        let modern = build_dwelling(
            HousingClass::Flat,
            TechTier::Modern,
            &DwellingClimate::default(),
            1,
            Some(20_000),
            1.71,
        );
        let s = household_stock(&modern, 1, None).unwrap();
        assert!(s
            .iter()
            .any(|i| i.spec.as_str() == "gas_cooker" && i.power_kw == Some(1.75)));
        assert!(!s.iter().any(|i| i.spec.as_str() == "firewood"));
    }
}
