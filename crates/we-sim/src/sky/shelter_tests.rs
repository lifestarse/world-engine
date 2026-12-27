use super::*;
use crate::oracles::WeatherOracle;

pub(super) struct Const(pub(super) WeatherSample);
impl WeatherOracle for Const {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
        Some(self.0)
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
        let clo = dress_clo(t, 1.0, INDOOR_WIND_M_S);
        assert!((0.0..=CLO_MAX).contains(&clo), "{t}: {clo}");
        assert!(
            clo <= last,
            "warmer air never needs more clothing: {t}: {clo} > {last}"
        );
        last = clo;
    }
    assert_eq!(dress_clo(40.0, 1.0, 0.1), 0.0);
    assert_eq!(dress_clo(-60.0, 1.0, 0.1), CLO_MAX);
    // DECISIONS.md 21: clothing is the body model's own thermoneutral clothing (s06 3.9 cold
    // kernel), not ISO 7730 comfort clothing (about 1.4 clo at 21 C and 2.6-3.0 clo at 14 C at
    // rest, which makes the s06 body sweat 1.3-5.9 l a day: `sheltered_day_tests`). In that
    // balance a resting body needs nothing at 21 C still air, and
    // ((37 - 14) / (58.2 * 1.3) - 0.09 - 1 / (3.1 + 4.7)) / 0.155 = 0.5535 clo by the hearth.
    assert_eq!(dress_clo(21.0, 1.0, INDOOR_WIND_M_S), 0.0);
    let room = dress_clo(HEARTH_C, 1.0, INDOOR_WIND_M_S);
    assert!(
        (room - 0.553_462).abs() < 1e-5,
        "by the hearth at rest: {room}"
    );
    assert!(
        dress_clo(5.0, 4.0, 0.1) < dress_clo(5.0, 1.0, 0.1),
        "hard work needs less clothing"
    );
    assert!(
        dress_clo(5.0, 1.0, 8.0) > dress_clo(5.0, 1.0, 0.1),
        "wind needs more clothing"
    );
    assert_eq!(dress_clo(f64::NAN, 1.0, 0.0), 0.0);
}

#[test]
fn a_dwelling_keeps_the_frost_and_the_wind_out_and_opens_in_the_heat() {
    let at = Instant::at_minute(1_000_000);
    let frost = Const(WeatherSample {
        air_c: -20.0,
        rh: 0.8,
        wind_m_s: 10.0,
        cloud: 0.5,
        precip_mm_h: 0.0,
        snow_mm_h: 0.0,
        fog: false,
    });
    let e = shelter_at(&frost, 50.0, 10.0, 1440, at).expect("env");
    assert_eq!(e.air_c, Some(HEARTH_C));
    assert_eq!(e.wind_m_s, Some(INDOOR_WIND_M_S));
    assert!(
        e.rh.is_some_and(|rh| rh < 0.2),
        "heated winter air is dry: {:?}",
        e.rh
    );
    let heat = Const(WeatherSample {
        air_c: 32.0,
        rh: 0.5,
        wind_m_s: 6.0,
        cloud: 0.1,
        precip_mm_h: 0.0,
        snow_mm_h: 0.0,
        fog: false,
    });
    let e = shelter_at(&heat, 20.0, 10.0, 1440, at).expect("env");
    assert_eq!(e.air_c, Some(32.0));
    assert_eq!(e.wind_m_s, Some(VENT_WIND_M_S));
    assert!(e.rh.is_some_and(|rh| (rh - 0.5).abs() < 1e-9), "{:?}", e.rh);
    assert_eq!(e.heat_w_m2, BodyEnv::default().heat_w_m2, "no sun indoors");
    assert!(
        shelter_at(&Unknown, 0.0, 0.0, 1440, at).is_none(),
        "unknown weather is a gap, not a guess"
    );
}
