//! we-environ: a fire gives the heat of the fuel it burned and no more, and snow and melt are the same water.
use std::collections::BTreeMap;
use we_contracts::config::BarePlace;
use we_contracts::env::PlacePhysics;
use we_contracts::scales::{HearthKind, LinkKind};
use we_core::canon::to_canon_string;
use we_environ::fire::compartment::{BuildingFire, RoomPhase, RoomUse};
use we_environ::fire::fuel::Fuel;
use we_environ::fire::sources::{flame_height_m, FireSource, SourceKind, Stack};
use we_environ::fire::wild::{CellFireState, FireCell, FireEnv, WildFire};
use we_environ::fire::{FireCellId, RoomId};
use we_environ::hearth_house::{firewood_for_heat_kg, room_share};
use we_environ::snow::SnowState;
use we_environ::water_temp::WaterTempState;
use we_environ::weather::WeatherHour;
use we_invariants::{grains, none, Dice, Ledger};

/// The most heat a kg of dry wood can give, J: its higher heating value.
const WOOD_J_KG: f64 = 20.5e6;

fn sources() -> Vec<FireSource> {
    let mut torch = FireSource::new(SourceKind::Torch, 0.6);
    torch.mat = Some(BTreeMap::from([
        ("timber".to_string(), 0.5),
        ("resin".to_string(), 0.1),
    ]));
    torch.burn_kg_h = Some(0.6);
    let mut camp = FireSource::new(SourceKind::Campfire, 5.0);
    camp.stack = Some(Stack {
        log_d_m: 0.05,
        gap_m: 0.02,
        stack_h_m: 0.4,
    });
    camp.moisture_pct = 15.0;
    let mut told = FireSource::new(SourceKind::Campfire, 2.0);
    told.power_w = Some(20_000.0);
    vec![
        FireSource::new(SourceKind::Candle, 0.02),
        FireSource::new(SourceKind::OilLamp, 0.05),
        torch,
        camp,
        told,
    ]
}

#[test]
fn a_flame_gives_the_heat_of_the_fuel_it_burned() {
    for src in sources() {
        let kind = src.kind;
        let (kg0, heat) = (src.fuel_kg, src.heat_j_kg().unwrap());
        assert!(heat > 1e7 && heat < 5e7, "{kind:?}: {heat} J/kg");
        let mut f = WildFire::new();
        let id = f.add_source(src);
        f.light_source(id).unwrap();
        let (dt, mut given) = (60.0, 0.0);
        for _ in 0..600 {
            let s = f.sources[&id].clone();
            if !s.lit {
                break;
            }
            let power = s.power_w().unwrap();
            f.step(dt, &FireEnv::calm(10.0)).unwrap();
            let now = &f.sources[&id];
            let burned = s.fuel_kg - now.fuel_kg;
            assert!(
                now.fuel_kg >= 0.0 && burned >= 0.0,
                "{kind:?}: {s:?} -> {now:?}"
            );
            assert!(
                burned > 0.0 || power == 0.0 || !now.lit,
                "{kind:?} gives {power} W and burns nothing"
            );
            // The last step is cut short by the end of the fuel.
            if now.fuel_kg > 0.0 {
                assert!(
                    power * dt <= burned * heat * (1.0 + 1e-6),
                    "{kind:?}: {power} W of {burned} kg in {dt} s"
                );
                given += power * dt;
            }
        }
        assert!(
            given > 0.0 && given <= kg0 * heat,
            "{kind:?}: {given} J of {kg0} kg"
        );
    }
}

#[test]
fn a_wildfire_burns_every_cell_once() {
    let mut f = WildFire::new();
    let ids: Vec<FireCellId> = (0..6).map(FireCellId).collect();
    for (i, id) in ids.iter().enumerate() {
        // The last cell is a street.
        let fuel = (i < 5).then_some(Fuel::Grass);
        f.add_cell(*id, FireCell::new(fuel, 6.0, 100.0)).unwrap();
        if i > 0 {
            f.link(ids[i - 1], *id, 90.0, 10.0).unwrap();
        }
    }
    f.set_burning(ids[0]).unwrap();
    let env = FireEnv {
        wind_ms: 3.0,
        wind_from_deg: 270.0,
        ..FireEnv::calm(20.0)
    };
    let mut given: BTreeMap<FireCellId, f64> = BTreeMap::new();
    let mut burnt: Vec<FireCellId> = Vec::new();
    for _ in 0..4000 {
        for (id, c) in &f.cells {
            if c.state == CellFireState::Burning {
                *given.entry(*id).or_default() += WildFire::cell_power_w(c, env.wind_ms);
            }
        }
        f.step(1.0, &env).unwrap();
        for id in &burnt {
            assert_eq!(
                f.cells[id].state,
                CellFireState::Burnt,
                "{id:?} burns twice"
            );
        }
        burnt = ids
            .iter()
            .copied()
            .filter(|i| f.cells[i].state == CellFireState::Burnt)
            .collect();
    }
    assert_eq!(burnt, ids[..5], "the grass burns, the street does not");
    for (id, j) in given {
        let c = &f.cells[&id];
        let most = c.load() * c.area_m2 * WOOD_J_KG;
        assert!(j > 0.0 && j <= most, "{id:?}: {j} J of {most}");
    }
}

#[test]
fn a_burning_house_gives_what_was_in_it() {
    let mut b = BuildingFire::new();
    for (i, u) in [RoomUse::Dwelling, RoomUse::Library, RoomUse::Shop]
        .into_iter()
        .enumerate()
    {
        b.add_room(RoomId(i as u32), 20.0, 2.6, u).unwrap();
    }
    b.join(RoomId(0), RoomId(1), LinkKind::Door, Some(true))
        .unwrap();
    b.join(RoomId(1), RoomId(2), LinkKind::Door, Some(true))
        .unwrap();
    assert!(b.ignite(RoomId(0)).unwrap());
    let dt = 5.0;
    for _ in 0..20_000 {
        let before = b.rooms.clone();
        b.step(dt).unwrap();
        for (id, r) in &b.rooms {
            let gave = r.e_rel_j - before[id].e_rel_j;
            assert!(
                r.e_rel_j <= r.e_total_j && gave >= 0.0 && r.q_w >= 0.0,
                "{id:?}: {r:?}"
            );
            // In the step in which it goes out a room gives its last heat and then shows no power.
            if r.phase != RoomPhase::Out {
                let power = r.q_w * dt;
                assert!(
                    (gave - power).abs() <= 1e-6 * power + 1.0,
                    "{id:?}: {gave} J at {} W",
                    r.q_w
                );
            }
        }
    }
    assert!(b.rooms[&RoomId(0)].e_rel_j > 0.5 * b.rooms[&RoomId(0)].e_total_j);
}

#[test]
fn a_hearth_gives_no_more_than_its_wood() {
    for kind in [HearthKind::Hearth, HearthKind::Stove, HearthKind::Range] {
        for heat_j in [1e6, 5e7, 9e8] {
            let kg = firewood_for_heat_kg(heat_j, room_share(kind)).unwrap();
            assert!(
                kg > 0.0 && heat_j <= kg * WOOD_J_KG,
                "{kind:?}: {heat_j} J of {kg} kg"
            );
        }
    }
}

/// Snow that falls is on the ground or has melted.
#[test]
fn snow_and_melt_are_one_water() {
    let mut d = Dice(3);
    let mut s = SnowState::default();
    for hour in 0..3000 {
        let mut w = WeatherHour::calm(d.real(-15.0, 12.0), d.real(-30.0, 50.0));
        w.wind_ms = d.real(0.0, 12.0);
        if d.below(4) == 0 && w.temp_c < 1.0 {
            w.snow_mm = d.real(0.0, 3.0);
        }
        let mut before = Ledger::new();
        before.add("water, um", "sky", grains(w.snow_mm, 1e-6));
        before.add("water, um", "ground", grains(s.swe_mm, 1e-6));
        let melt = s.step_hour(&w, 1.0).unwrap();
        assert!(melt >= 0.0 && s.swe_mm >= 0.0, "hour {hour}: {melt} {s:?}");
        let mut after = Ledger::new();
        after.add("water, um", "brook", grains(melt, 1e-6));
        after.add("water, um", "ground", grains(s.swe_mm, 1e-6));
        none(&format!("hour {hour}"), &before.unbalanced(&after, 3));
    }
}

/// Thin air, no air and other suns: a number or a refusal, never NaN.
#[test]
fn water_and_snow_stand_other_skies() {
    for p in [0.0, 6.0, 1013.0, 9e4] {
        for flux in [0.0, 0.1, 1.0, 40.0] {
            for t in [-120.0, -5.0, 30.0, 90.0] {
                let mut w = WeatherHour::calm(t, 40.0);
                w.pressure_hpa = p;
                w.vapor_hpa = 0.0;
                w.wind_ms = 5.0;
                let (mut lake, mut snow) = (
                    WaterTempState::default(),
                    SnowState {
                        swe_mm: 50.0,
                        melted: false,
                    },
                );
                for _ in 0..200 {
                    if lake.step_hour(&w, 2.0, flux).is_err() || snow.step_hour(&w, flux).is_err() {
                        break;
                    }
                }
                let at = format!("{p} hPa, sun x{flux}, {t} C");
                assert!(to_canon_string(&lake).is_ok(), "{at}: {lake:?}");
                assert!(
                    to_canon_string(&snow).is_ok() && snow.swe_mm >= 0.0,
                    "{at}: {snow:?}"
                );
            }
        }
    }
}

#[test]
fn a_flame_stands_where_there_is_no_air() {
    let place = BarePlace::default().physics;
    for (g, p, o2) in [(1.6, 0.0, 0.0), (3.7, 0.006, 0.0), (25.0, 30.0, 0.3)] {
        let air = PlacePhysics {
            gravity_ms2: g,
            pressure_bar: p,
            o2_bar: o2,
            ..place
        };
        for t in [-150.0, 20.0, 300.0] {
            assert!(
                air.density(t) >= 0.0 && air.density(t).is_finite(),
                "{air:?}"
            );
            for s in sources() {
                let m = s.flame_m(&air, t);
                assert!(
                    m >= 0.0 && m.is_finite(),
                    "{:?} at {air:?}, {t} C: a flame of {m} m",
                    s.kind
                );
            }
        }
    }
}

/// The numbers of a fire are those of its place: a flame is higher in thin air and under a small weight, by the law of
/// its height, and the air of a place is as dense as its pressure makes it.
#[test]
fn a_flame_is_of_its_planet() {
    let earth = BarePlace::default().physics;
    let above = |air: &PlacePhysics| flame_height_m(20_000.0, 0.0, air, 20.0);
    let light = PlacePhysics {
        gravity_ms2: earth.gravity_ms2 / 32.0,
        ..earth
    };
    let thin = PlacePhysics {
        pressure_bar: earth.pressure_bar / 32.0,
        ..earth
    };
    assert!((above(&light) / above(&earth) - 2.0).abs() < 1e-6);
    assert!((above(&thin) / above(&earth) - 4.0).abs() < 1e-6);
    assert!((earth.density(20.0) / thin.density(20.0) - 32.0).abs() < 1e-6);
}
