//! The numbers of a home with a wood hearth, for a law world that keeps its room: heat loss, heat capacity, the air
//! and the soil that carry it, the share of the fire's heat that stays inside, and the wood it takes.
//!
//! The whole floor of the home counts here. `stock::heat_loss_ua` counts one living room, the kitchen and the hall
//! and stays as it is.

use crate::dwelling::{shutter_u, window_m2, Build, DwellingClimate};
use crate::error::{fin, nonneg, positive, EnvResult, EnvironError};
use crate::fire::hearths::FIREWOOD_MC_PCT;
use crate::stock::{loss_w_k, CHI_R, RANGE_EFF, STOVE_EFF};
use serde::{Deserialize, Serialize};
use we_contracts::env::PlacePhysics;
use we_contracts::scales::HearthKind;

/// Heat capacity of nitrogen, J/(kg K), as the kind "nitrogen" of laws/book.json has it.
pub const NITROGEN_J_KG_K: f64 = 1040.0;
/// Heat capacity of oxygen, J/(kg K), as the kind "oxygen" of laws/book.json has it.
pub const OXYGEN_J_KG_K: f64 = 918.0;
/// Heat capacity of the soil that stands for walls, floor and furniture, J/(kg K).
pub const SOIL_J_KG_K: f64 = 800.0;
/// Heat that the shipped laws give for 1 kg of the dry part of firewood at 20 % moisture, its water leaving as
/// steam, J/kg: 13.65 MJ for 1 kg as it is laid. `stock::WOOD_MJ_KG` (15) belongs to the old rule.
pub const DRY_WOOD_J_KG: f64 = 16.38e6;

/// The numbers of one home with a hearth.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HearthHouse {
    pub hearth: HearthKind,
    /// Windows of the whole floor, m2.
    pub window_m2: f64,
    /// Heat loss through walls, windows, roof and air change, W/K. The hearth's own opening is not in it.
    pub loss_w_k: f64,
    /// Heat capacity of the room, J/K: the loss times the lag. The three masses below carry it.
    pub heat_j_k: f64,
    /// Everything in the air that is not oxygen, kg.
    pub nitrogen_kg: f64,
    pub oxygen_kg: f64,
    pub soil_kg: f64,
    /// Share of the fire's heat that reaches the room.
    pub share: f64,
}

/// Share of the fire's heat that reaches the room: stove 0.70, range 0.40, open hearth 0.30.
///
/// An open hearth warms the room by its rays only, so it gets the radiant share of a flame (CHI_R). The 0.07 of
/// `stock::HEARTH_EFF_MAX` is a net figure: it also takes off the cold air that the fire draws into the house. The laws
/// have no such draught, so 0.07 would charge the room for a loss that does not happen there.
pub fn room_share(h: HearthKind) -> f64 {
    match h {
        HearthKind::Hearth => CHI_R,
        HearthKind::Stove => STOVE_EFF,
        HearthKind::Range => RANGE_EFF,
    }
}

/// The numbers of a home of 'floor_m2' built as 'b' in 'climate' (the one 'b' was built with). None without a hearth
/// (`stock::hearth_kind` gives none for a modern home).
///
/// 'air' is the air of the place and 'room_c' the temperature at which the room's air is weighed; 'lag_s' is the time
/// in which the unheated room follows the outside air (we-sim: `DWELLING_TAU_H`). An error without oxygen, and if the
/// air alone holds more heat than loss x lag.
pub fn hearth_house(
    b: &Build,
    climate: &DwellingClimate,
    floor_m2: f64,
    hearth: Option<HearthKind>,
    air: &PlacePhysics,
    room_c: f64,
    lag_s: f64,
) -> EnvResult<Option<HearthHouse>> {
    let Some(hearth) = hearth else {
        return Ok(None);
    };
    let floor = positive(floor_m2, "floor_m2")?;
    let room_c = fin(room_c, "room_c")?;
    let lag_s = positive(lag_s, "lag_s")?;
    let window = window_m2(
        floor,
        b.tech,
        &climate.nums(),
        b.walls.u_w_m2k,
        shutter_u(crate::materials::table()),
    );
    let loss = positive(loss_w_k(b, floor, window, air, room_c), "loss_w_k")?;
    let heat = loss * lag_s;
    let o2 = air.o2_mass_fraction();
    if !(o2.is_finite() && o2 > 0.0) {
        return Err(EnvironError::Invalid {
            field: "air.o2_bar",
            why: "no oxygen, no fire",
        });
    }
    let air_kg = positive(floor * b.ceiling_m * air.density(room_c), "air_kg")?;
    let oxygen_kg = air_kg * o2;
    let nitrogen_kg = air_kg - oxygen_kg;
    let soil_kg = (heat - nitrogen_kg * NITROGEN_J_KG_K - oxygen_kg * OXYGEN_J_KG_K) / SOIL_J_KG_K;
    if !(soil_kg >= 0.0) {
        return Err(EnvironError::Invalid {
            field: "lag_s",
            why: "the air alone holds more heat than loss x lag",
        });
    }
    Ok(Some(HearthHouse {
        hearth,
        window_m2: window,
        loss_w_k: loss,
        heat_j_k: heat,
        nitrogen_kg,
        oxygen_kg,
        soil_kg,
        share: room_share(hearth),
    }))
}

/// Dry wood and water, kg, in 'kg' of firewood as it is laid (FIREWOOD_MC_PCT of the dry mass is water). The water is
/// what the dry part leaves: that difference is exact in f64, so the two add up to 'kg' to the last bit.
pub fn split_firewood(kg: f64) -> EnvResult<(f64, f64)> {
    let kg = nonneg(kg, "kg")?;
    let dry = kg / (1.0 + FIREWOOD_MC_PCT / 100.0);
    Ok((dry, kg - dry))
}

/// Heat, J, that keeps a room at 'room_c' for 'secs' seconds if it would stand at 'unheated_c' without a fire. 'loss_w_k'
/// is the whole loss, the opening of the hearth included.
pub fn heat_need_j(loss_w_k: f64, room_c: f64, unheated_c: f64, secs: f64) -> EnvResult<f64> {
    let loss = nonneg(loss_w_k, "loss_w_k")?;
    let gap = (fin(room_c, "room_c")? - fin(unheated_c, "unheated_c")?).max(0.0);
    Ok(loss * gap * nonneg(secs, "secs")?)
}

/// Firewood as it is laid, kg, whose fire brings 'heat_j' into the room at the share 'share' (not rounded).
pub fn firewood_for_heat_kg(heat_j: f64, share: f64) -> EnvResult<f64> {
    let dry = nonneg(heat_j, "heat_j")? / (positive(share, "share")? * DRY_WOOD_J_KG);
    Ok(dry * (1.0 + FIREWOOD_MC_PCT / 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwelling::{build_dwelling, HousingClass, RoofMat, WallMat};
    use crate::stock::hearth_kind;
    use we_contracts::genesis::TechTier;
    use we_core::units::{G0, ZERO_CELSIUS_K};
    use we_planet::Biome;

    const ROOM_C: f64 = 14.0;
    const LAG_S: f64 = 24.0 * 3600.0;
    /// The Earth preset of the tests.
    const EARTH: PlacePhysics = PlacePhysics {
        gravity_ms2: G0,
        pressure_bar: 1.01325,
        o2_bar: 0.2095 * 1.01325,
        r_dry: 287.05,
        cp_j_kg_k: 1005.0,
    };

    /// The air the examples are worked with: 1.2 kg/m3 at 14 C, 0.33 Wh/(m3 K), 23.3 % of the mass oxygen.
    fn example_air() -> PlacePhysics {
        let pressure_bar = 1.2 * EARTH.r_dry * (ROOM_C + ZERO_CELSIUS_K) / 1e5;
        let whole = PlacePhysics {
            pressure_bar,
            o2_bar: 0.1 * pressure_bar,
            cp_j_kg_k: 0.33 * 3600.0 / 1.2,
            ..EARTH
        };
        PlacePhysics {
            o2_bar: 0.1 * pressure_bar * 0.233 / whole.o2_mass_fraction(),
            ..whole
        }
    }

    fn climate(biome: Option<Biome>) -> DwellingClimate {
        DwellingClimate {
            t_mean_c: Some(5.0),
            t_cold_c: Some(-8.0),
            precip_mm: Some(600.0),
            biome,
            slope_deg: None,
        }
    }

    fn house(tech: TechTier, c: &DwellingClimate) -> Build {
        build_dwelling(HousingClass::House, tech, c, 5, Some(500), 1.71)
    }

    fn numbers(c: &DwellingClimate, floor: f64, air: &PlacePhysics) -> HearthHouse {
        hearth_house(
            &house(TechTier::Medieval, c),
            c,
            floor,
            Some(HearthKind::Stove),
            air,
            ROOM_C,
            LAG_S,
        )
        .unwrap()
        .unwrap()
    }

    fn near(got: f64, want: f64, tol: f64) {
        assert!((got - want).abs() <= tol, "{got}, by hand {want}");
    }

    #[test]
    fn log_house_worked_example() {
        let c = climate(Some(Biome::TemperateForest));
        let b = house(TechTier::Medieval, &c);
        assert_eq!(
            (b.walls.material, b.roof.pitch_deg, b.ceiling_m, b.glazed),
            (WallMat::Log, 30.0, 2.14, false)
        );
        near(b.walls.u_w_m2k, 0.582, 1e-9);
        let n = numbers(&c, 40.0, &example_air());
        near(n.window_m2, 0.644, 0.005); // window_m2 rounds to 0.01
        near(n.loss_w_k, 116.37, 0.05);
        near(n.heat_j_k, 10.055e6, 10.055e3);
        near(n.nitrogen_kg, 78.8, 0.0788);
        near(n.oxygen_kg, 23.93, 0.0239);
        near(n.soil_kg, 12_438.0, 12.4);
        near(
            n.nitrogen_kg * 1040.0 + n.oxygen_kg * 918.0 + n.soil_kg * 800.0,
            n.heat_j_k,
            1e-6,
        );
    }

    #[test]
    fn wattle_and_thatch_worked_example() {
        let c = climate(None);
        let b = house(TechTier::Medieval, &c);
        assert_eq!(
            (b.walls.material, b.roof.material, b.roof.pitch_deg),
            (WallMat::Wattle, RoofMat::Thatch, 45.0)
        );
        near(b.walls.u_w_m2k, 1.721, 0.001);
        near(numbers(&c, 40.0, &example_air()).loss_w_k, 249.2, 0.2);
    }

    #[test]
    fn floor_and_air_are_those_of_the_place() {
        let c = climate(Some(Biome::TemperateForest));
        let (small, large) = (numbers(&c, 40.0, &EARTH), numbers(&c, 80.0, &EARTH));
        assert!(large.loss_w_k > small.loss_w_k && large.window_m2 > small.window_m2);
        near(
            (large.nitrogen_kg + large.oxygen_kg) / (small.nitrogen_kg + small.oxygen_kg),
            2.0,
            1e-9,
        );
        // half the pressure: half the air, half the oxygen, less heat carried out by the air change
        let thin = numbers(&c, 40.0, &EARTH.at_pressure(0.5 * EARTH.pressure_bar));
        near(thin.oxygen_kg / small.oxygen_kg, 0.5, 1e-9);
        assert!(thin.loss_w_k < small.loss_w_k);
    }

    #[test]
    fn firewood_splits_without_a_rest() {
        let (dry, water) = split_firewood(5.0).unwrap();
        near(dry, 4.1667, 5e-5);
        near(water, 0.8333, 5e-5);
        // both parts are whole multiples of the kernel's 2^-100 kg, so an exact sum here is an exact sum there
        for kg in [5.0, 0.1, 15.6, 1.0 / 3.0, 936.0, 0.0] {
            let (dry, water) = split_firewood(kg).unwrap();
            assert_eq!((dry + water).to_bits(), kg.to_bits(), "{kg}");
            near(water, kg / 6.0, 1e-12);
        }
        assert!(split_firewood(-1.0).is_err() && split_firewood(f64::NAN).is_err());
    }

    #[test]
    fn wood_of_a_day_worked_example() {
        let heat = heat_need_j(123.27, ROOM_C, 0.0, LAG_S).unwrap();
        near(heat, 149.1e6, 0.05e6);
        near(
            firewood_for_heat_kg(heat, room_share(HearthKind::Stove)).unwrap(),
            15.6,
            0.1,
        );
        // 1 kg as it is laid gives 13.65 MJ
        near(firewood_for_heat_kg(13.65e6, 1.0).unwrap(), 1.0, 1e-12);
        assert_eq!(
            heat_need_j(123.27, ROOM_C, 20.0, LAG_S).unwrap(),
            0.0,
            "a warm day needs no heat"
        );
        assert!(firewood_for_heat_kg(heat, 0.0).is_err());
    }

    #[test]
    fn hearth_kinds() {
        assert_eq!(
            [HearthKind::Stove, HearthKind::Range, HearthKind::Hearth].map(room_share),
            [0.70, 0.40, 0.30]
        );
        let c = climate(None);
        let b = house(TechTier::Modern, &c);
        assert_eq!(
            hearth_house(&b, &c, 200.0, hearth_kind(b.tech), &EARTH, ROOM_C, LAG_S).unwrap(),
            None
        );
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let c = climate(None);
        let b = house(TechTier::Iron, &c);
        let ask = |floor: f64, air: &PlacePhysics, room_c: f64, lag_s: f64| {
            hearth_house(&b, &c, floor, Some(HearthKind::Hearth), air, room_c, lag_s)
        };
        assert!(ask(40.0, &EARTH, ROOM_C, LAG_S).is_ok());
        assert!(ask(0.0, &EARTH, ROOM_C, LAG_S).is_err());
        assert!(ask(40.0, &EARTH, f64::NAN, LAG_S).is_err());
        assert!(ask(40.0, &EARTH, ROOM_C, 0.0).is_err());
        assert!(
            ask(40.0, &EARTH, ROOM_C, 60.0).is_err(),
            "less heat than the air alone holds"
        );
        assert!(
            ask(
                40.0,
                &PlacePhysics {
                    o2_bar: 0.0,
                    ..EARTH
                },
                ROOM_C,
                LAG_S
            )
            .is_err(),
            "no oxygen, no fire"
        );
    }
}
