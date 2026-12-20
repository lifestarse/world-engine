//! [NEW] (p4 8 "Typed units"): newtypes `Kelvin`, `Celsius`, `Hpa`, `Mm`, `MetersPerSecond`, `Hours`
//! so callers cannot mix kelvin and degrees Celsius (the Python engine did, p4 7).
//!
//! The weather records keep their plain `f64` fields (the layer-1 rule: plain numbers in and out, and
//! the serialized form stays unchanged). Typed accessors on [`HourWeather`] and [`DayWeather`] return
//! these newtypes for callers that want the compiler to check units. Conversions are exact
//! arithmetic; no rounding.

use serde::{Deserialize, Serialize};

use crate::weather::{DayWeather, HourWeather};

/// 0 degrees Celsius in kelvin (SI definition).
pub const ZERO_C_IN_K: f64 = 273.15;

macro_rules! unit {
    ($(#[$m:meta])* $name:ident, $sym:literal) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub f64);

        impl $name {
            /// The plain number.
            pub const fn get(self) -> f64 {
                self.0
            }
            /// Unit symbol, for display.
            pub const SYMBOL: &'static str = $sym;
            /// Total order (NaN sorts last), for deterministic sorting.
            pub fn total_cmp(&self, other: &Self) -> core::cmp::Ordering {
                self.0.total_cmp(&other.0)
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                write!(f, "{} {}", self.0, $sym)
            }
        }

        impl core::ops::Add for $name {
            type Output = Self;
            fn add(self, o: Self) -> Self {
                Self(self.0 + o.0)
            }
        }
        impl core::ops::Sub for $name {
            type Output = Self;
            fn sub(self, o: Self) -> Self {
                Self(self.0 - o.0)
            }
        }
        impl core::ops::Mul<f64> for $name {
            type Output = Self;
            fn mul(self, k: f64) -> Self {
                Self(self.0 * k)
            }
        }
        impl core::ops::Div<f64> for $name {
            type Output = Self;
            fn div(self, k: f64) -> Self {
                Self(self.0 / k)
            }
        }
        impl core::ops::Neg for $name {
            type Output = Self;
            fn neg(self) -> Self {
                Self(-self.0)
            }
        }
    };
}

unit!(
    /// Absolute temperature, or a temperature difference (1 K = 1 degree C as a difference).
    Kelvin, "K"
);
unit!(
    /// Temperature on the Celsius scale.
    Celsius, "°C"
);
unit!(
    /// Pressure in hectopascals (1 hPa = 100 Pa = 1 mbar).
    Hpa, "hPa"
);
unit!(
    /// Depth of water in millimetres (precipitation; snow is water equivalent).
    Mm, "mm"
);
unit!(
    /// Speed in metres per second.
    MetersPerSecond, "m/s"
);
unit!(
    /// Duration in hours (weather time is hourly, p4 8 "Integer time").
    Hours, "h"
);

impl Celsius {
    /// To the absolute scale.
    pub fn to_kelvin(self) -> Kelvin {
        Kelvin(self.0 + ZERO_C_IN_K)
    }
    /// The difference of two Celsius readings is a kelvin interval.
    pub fn diff(self, other: Celsius) -> Kelvin {
        Kelvin(self.0 - other.0)
    }
    /// Shift by a kelvin interval.
    pub fn offset(self, d: Kelvin) -> Celsius {
        Celsius(self.0 + d.0)
    }
}

impl Kelvin {
    /// To the Celsius scale.
    pub fn to_celsius(self) -> Celsius {
        Celsius(self.0 - ZERO_C_IN_K)
    }
}

impl From<Celsius> for Kelvin {
    fn from(c: Celsius) -> Self {
        c.to_kelvin()
    }
}
impl From<Kelvin> for Celsius {
    fn from(k: Kelvin) -> Self {
        k.to_celsius()
    }
}

impl Hpa {
    /// From pascals.
    pub fn from_pa(pa: f64) -> Self {
        Hpa(pa / 100.0)
    }
    /// To pascals.
    pub fn to_pa(self) -> f64 {
        self.0 * 100.0
    }
    /// From bar (1 bar = 1000 hPa).
    pub fn from_bar(bar: f64) -> Self {
        Hpa(bar * 1000.0)
    }
    /// To bar.
    pub fn to_bar(self) -> f64 {
        self.0 / 1000.0
    }
}

impl Mm {
    /// To metres.
    pub fn to_m(self) -> f64 {
        self.0 / 1000.0
    }
    /// Volume in cubic metres over an area in square metres (1 mm over 1 m^2 = 1 litre).
    pub fn volume_m3(self, area_m2: f64) -> f64 {
        self.to_m() * area_m2
    }
}

impl MetersPerSecond {
    /// From km/h.
    pub fn from_kmh(kmh: f64) -> Self {
        MetersPerSecond(kmh / 3.6)
    }
    /// To km/h.
    pub fn to_kmh(self) -> f64 {
        self.0 * 3.6
    }
    /// To knots (1 kn = 1852 m / 3600 s, exact).
    pub fn to_knots(self) -> f64 {
        self.0 * 3600.0 / 1852.0
    }
}

impl Hours {
    /// To seconds.
    pub fn to_seconds(self) -> f64 {
        self.0 * 3600.0
    }
    /// From seconds.
    pub fn from_seconds(s: f64) -> Self {
        Hours(s / 3600.0)
    }
    /// From the integer hour index used by the weather API.
    pub fn from_index(h: i64) -> Self {
        Hours(h as f64)
    }
}

/// Typed views of an hour of weather.
impl HourWeather {
    pub fn temp(&self) -> Celsius {
        Celsius(self.temp_c)
    }
    pub fn dew_point(&self) -> Celsius {
        Celsius(self.dew_point_c)
    }
    pub fn feels_like(&self) -> Celsius {
        Celsius(self.feels_like_c)
    }
    pub fn wet_bulb(&self) -> Celsius {
        Celsius(self.wet_bulb_c)
    }
    pub fn pressure(&self) -> Hpa {
        Hpa(self.pressure_hpa)
    }
    pub fn vapor_pressure(&self) -> Hpa {
        Hpa(self.vapor_hpa)
    }
    pub fn wind(&self) -> MetersPerSecond {
        MetersPerSecond(self.wind_ms)
    }
    pub fn gust(&self) -> MetersPerSecond {
        MetersPerSecond(self.gust_ms)
    }
    pub fn cyclone_wind(&self) -> MetersPerSecond {
        MetersPerSecond(self.cyclone_wind_ms)
    }
    pub fn rain(&self) -> Mm {
        Mm(self.rain_mm)
    }
    pub fn snow(&self) -> Mm {
        Mm(self.snow_mm)
    }
    pub fn precip(&self) -> Mm {
        Mm(self.precip_mm)
    }
    /// Hour index as a typed duration from weather hour 0.
    pub fn time(&self) -> Hours {
        Hours::from_index(self.t_h)
    }
}

/// Typed views of a day of weather.
impl DayWeather {
    pub fn temp(&self) -> Celsius {
        Celsius(self.temp_c)
    }
    pub fn temp_min(&self) -> Celsius {
        Celsius(self.temp_min_c)
    }
    pub fn temp_max(&self) -> Celsius {
        Celsius(self.temp_max_c)
    }
    /// Departure from the climate normal: an interval, so kelvin.
    pub fn temp_anomaly(&self) -> Kelvin {
        Kelvin(self.temp_anomaly_k)
    }
    pub fn pressure(&self) -> Hpa {
        Hpa(self.pressure_hpa)
    }
    pub fn vapor_pressure(&self) -> Hpa {
        Hpa(self.vapor_hpa)
    }
    pub fn wind(&self) -> MetersPerSecond {
        MetersPerSecond(self.wind_ms)
    }
    pub fn gust_max(&self) -> MetersPerSecond {
        MetersPerSecond(self.gust_max_ms)
    }
    pub fn rain(&self) -> Mm {
        Mm(self.rain_mm)
    }
    pub fn snow(&self) -> Mm {
        Mm(self.snow_mm)
    }
    pub fn precip(&self) -> Mm {
        Mm(self.precip_mm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_round_trip_and_intervals() {
        let c = Celsius(21.5);
        assert_eq!(c.to_kelvin(), Kelvin(294.65));
        assert!((Kelvin::from(c).to_celsius().get() - 21.5).abs() < 1e-12);
        assert_eq!(Celsius(30.0).diff(Celsius(10.0)), Kelvin(20.0));
        assert_eq!(Celsius(10.0).offset(Kelvin(-15.0)), Celsius(-5.0));
        assert_eq!(Kelvin(0.0).to_celsius(), Celsius(-273.15));
    }

    #[test]
    fn other_conversions() {
        assert_eq!(Hpa::from_pa(101_325.0), Hpa(1013.25));
        assert_eq!(Hpa::from_bar(1.0).to_pa(), 100_000.0);
        assert!((Hpa(1013.25).to_bar() - 1.01325).abs() < 1e-12);
        assert_eq!(Mm(5.0).volume_m3(2.0), 0.01);
        assert!((MetersPerSecond::from_kmh(36.0).get() - 10.0).abs() < 1e-12);
        assert!((MetersPerSecond(1852.0 / 3600.0).to_knots() - 1.0).abs() < 1e-12);
        assert_eq!(Hours(2.0).to_seconds(), 7200.0);
        assert_eq!(Hours::from_seconds(5400.0), Hours(1.5));
        assert_eq!(Hours::from_index(-3), Hours(-3.0));
        assert_eq!((Mm(1.0) + Mm(2.0)) * 2.0, Mm(6.0));
        assert_eq!(-(MetersPerSecond(3.0) - MetersPerSecond(1.0)) / 2.0, MetersPerSecond(-1.0));
        assert_eq!(format!("{}", Hpa(1000.0)), "1000 hPa");
    }

    #[test]
    fn serde_is_transparent() {
        assert_eq!(serde_json::to_string(&Celsius(1.5)).unwrap(), "1.5");
        let k: Kelvin = serde_json::from_str("300.0").unwrap();
        assert_eq!(k, Kelvin(300.0));
    }

    #[test]
    fn typed_accessors_match_fields() {
        use crate::weather::{fixtures, WeatherEngine, WeatherPoint};
        use we_core::{id::WorldSeed, rng::Stream};
        let (c, p) = fixtures::earth_like(300);
        let eng = WeatherEngine::new(c, p, Stream::root(WorldSeed(3))).unwrap();
        let p = WeatherPoint::new(45.0, 10.0);
        let h = eng.hour(p, 1234.0).unwrap();
        assert_eq!(h.temp().get(), h.temp_c);
        assert_eq!(h.pressure().get(), h.pressure_hpa);
        assert_eq!(h.wind().get(), h.wind_ms);
        assert_eq!(h.precip().get(), h.precip_mm);
        assert_eq!(h.time(), Hours(1234.0));
        assert!(h.dew_point() <= h.temp());
        let d = eng.day(p, 50.0).unwrap();
        assert_eq!(d.temp_max().get(), d.temp_max_c);
        assert!(d.temp_min() <= d.temp_max());
        assert_eq!(d.temp_anomaly().get(), d.temp_anomaly_k);
    }
}
