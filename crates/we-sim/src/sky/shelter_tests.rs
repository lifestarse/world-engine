//! Tests of clothing chosen for the air and effort, and of the indoor air of a dwelling, with constant and unknown weather.

use super::*;
use crate::oracles::WeatherOracle;
use std::sync::Arc;
use we_core::time::Span;

pub(super) struct Const(pub(super) WeatherSample);
impl WeatherOracle for Const {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.0)
    }
}
fn under(wx: impl WeatherOracle + 'static) -> WorldOracles {
    WorldOracles {
        weather: Some(Arc::new(wx)),
        ..WorldOracles::bare()
    }
}
struct Unknown;
impl WeatherOracle for Unknown {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        None
    }
}

#[test]
fn clothing_follows_the_air_and_the_effort() {
    let mut last = f64::INFINITY;
    for t in [-40.0, -10.0, 0.0, 10.0, 14.0, 21.0, 28.0, 33.0, 40.0] {
        let clo = dress_clo(
            &we_checks::cold::Shell::default(),
            t,
            1.0,
            INDOOR_WIND_M_S,
            1.0,
        );
        assert!((0.0..=CLO_MAX).contains(&clo), "{t}: {clo}");
        assert!(
            clo <= last,
            "warmer air never needs more clothing: {t}: {clo} > {last}"
        );
        last = clo;
    }
    assert_eq!(
        dress_clo(&we_checks::cold::Shell::default(), 40.0, 1.0, 0.1, 1.0),
        0.0
    );
    assert_eq!(
        dress_clo(&we_checks::cold::Shell::default(), -60.0, 1.0, 0.1, 1.0),
        CLO_MAX
    );
    // DECISIONS.md 21: clothing is the body model's own thermoneutral clothing (s06 3.9 cold
    // kernel), not ISO 7730 comfort clothing (about 1.4 clo at 21 C and 2.6-3.0 clo at 14 C at
    // rest, which makes the body sweat 0.2-0.4 l a day: `sheltered_day_tests`). In that
    // balance a resting body needs nothing at 21 C still air, and
    // ((37 - 14) / (58.2 * 1.3) - 0.09 - 1 / (3.1 + 4.7)) / 0.155 = 0.5535 clo by the hearth.
    assert_eq!(
        dress_clo(
            &we_checks::cold::Shell::default(),
            21.0,
            1.0,
            INDOOR_WIND_M_S,
            1.0
        ),
        0.0
    );
    let room = dress_clo(
        &we_checks::cold::Shell::default(),
        HEARTH_C,
        1.0,
        INDOOR_WIND_M_S,
        1.0,
    );
    assert!(
        (room - 0.553_462).abs() < 1e-5,
        "by the hearth at rest: {room}"
    );
    assert!(
        dress_clo(&we_checks::cold::Shell::default(), 5.0, 4.0, 0.1, 1.0)
            < dress_clo(&we_checks::cold::Shell::default(), 5.0, 1.0, 0.1, 1.0),
        "hard work needs less clothing"
    );
    assert!(
        dress_clo(&we_checks::cold::Shell::default(), 5.0, 1.0, 8.0, 1.0)
            > dress_clo(&we_checks::cold::Shell::default(), 5.0, 1.0, 0.1, 1.0),
        "wind needs more clothing"
    );
    assert_eq!(
        dress_clo(&we_checks::cold::Shell::default(), f64::NAN, 1.0, 0.0, 1.0),
        0.0
    );
}

/// The air of the place: a thin one carries less heat off, so the same frost needs less clothing.
#[test]
fn clothing_follows_the_pressure_of_the_place() {
    for wind in [INDOOR_WIND_M_S, 5.0] {
        let [thin, sea, dense] = [0.3, 1.0, 3.0]
            .map(|p_rel| dress_clo(&we_checks::cold::Shell::default(), 5.0, 1.0, wind, p_rel));
        // In still air the floor of the convection law holds, which does not follow the pressure.
        let still = wind == INDOOR_WIND_M_S;
        assert!(
            (thin < sea || still && thin == sea) && sea < dense,
            "{wind} m/s: {thin} {sea} {dense}"
        );
    }
    let at = |hpa: Option<f64>| {
        p_rel_of(&BodyEnv {
            pressure_hpa: hpa,
            ..BodyEnv::default()
        })
    };
    assert_eq!(
        [at(Some(1013.25)), at(Some(506.625)), at(None)],
        [1.0, 0.5, 1.0]
    );
}

#[test]
fn a_dwelling_keeps_the_frost_and_the_wind_out_and_opens_in_the_heat() {
    let at = Instant::at_minute(1_000_000);
    let frost = under(Const(WeatherSample {
        air_c: -20.0,
        rh: 0.8,
        wind_m_s: 10.0,
        cloud: 0.5,
        precip_mm_h: 0.0,
        snow_mm_h: 0.0,
        fog: false,
    }));
    let e = shelter_at(&frost, 50.0, 10.0, Span::minutes(1440), at, HEARTH).expect("env");
    assert_eq!(e.air_c, Some(HEARTH_C));
    assert_eq!(e.wind_m_s, Some(INDOOR_WIND_M_S));
    assert!(
        e.rh.is_some_and(|rh| rh < 0.2),
        "heated winter air is dry: {:?}",
        e.rh
    );
    let heat = under(Const(WeatherSample {
        air_c: 32.0,
        rh: 0.5,
        wind_m_s: 6.0,
        cloud: 0.1,
        precip_mm_h: 0.0,
        snow_mm_h: 0.0,
        fog: false,
    }));
    let e = shelter_at(&heat, 20.0, 10.0, Span::minutes(1440), at, HEARTH).expect("env");
    assert_eq!(e.air_c, Some(32.0));
    assert_eq!(e.wind_m_s, Some(VENT_WIND_M_S));
    assert!(e.rh.is_some_and(|rh| (rh - 0.5).abs() < 1e-9), "{:?}", e.rh);
    assert_eq!(e.heat_w_m2, BodyEnv::default().heat_w_m2, "no sun indoors");
    assert!(
        shelter_at(&under(Unknown), 0.0, 0.0, Span::minutes(1440), at, HEARTH).is_none(),
        "unknown weather is a gap, not a guess"
    );
}
