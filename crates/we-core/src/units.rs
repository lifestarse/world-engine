//! Boundary newtypes, integer state units and shared physical constants (ARCHITECTURE.md 5.2).
//!
//! SI inside all math. Boundary types use these newtypes where a mix-up is plausible. Integer state
//! units (`Money`, `Kcal`, `Ml`, `Permille`) keep fingerprints independent of float accumulation.

use crate::math;
use serde::{Deserialize, Serialize};

/// `unit!(Metres, "m")` generates a transparent f64 newtype with `new()` (finite check), `get()`,
/// serde as a plain number (non-finite rejected on read), `+ - neg`, `* f64`, `/ f64` and Display.
#[macro_export]
macro_rules! unit {
    ($(#[$m:meta])* $name:ident, $sym:literal) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, PartialOrd, Default)]
        pub struct $name(f64);

        impl $name {
            pub const ZERO: $name = $name(0.0);
            pub const SYMBOL: &'static str = $sym;
            /// Finite check.
            pub fn new(x: f64) -> ::core::result::Result<$name, $crate::error::InvalidInput> {
                $crate::math::finite(x, stringify!($name)).map($name)
            }
            /// For constants known to be finite.
            pub const fn new_unchecked(x: f64) -> $name { $name(x) }
            #[inline]
            pub fn get(self) -> f64 { self.0 }
        }
        impl ::core::ops::Add for $name { type Output = $name; fn add(self, o: $name) -> $name { $name(self.0 + o.0) } }
        impl ::core::ops::Sub for $name { type Output = $name; fn sub(self, o: $name) -> $name { $name(self.0 - o.0) } }
        impl ::core::ops::Neg for $name { type Output = $name; fn neg(self) -> $name { $name(-self.0) } }
        impl ::core::ops::Mul<f64> for $name { type Output = $name; fn mul(self, k: f64) -> $name { $name(self.0 * k) } }
        impl ::core::ops::Div<f64> for $name { type Output = $name; fn div(self, k: f64) -> $name { $name(self.0 / k) } }
        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result { write!(f, "{} {}", self.0, $sym) }
        }
        impl $crate::__serde::Serialize for $name {
            fn serialize<S: $crate::__serde::Serializer>(&self, s: S) -> ::core::result::Result<S::Ok, S::Error> {
                s.serialize_f64(self.0)
            }
        }
        impl<'de> $crate::__serde::Deserialize<'de> for $name {
            fn deserialize<D: $crate::__serde::Deserializer<'de>>(d: D) -> ::core::result::Result<Self, D::Error> {
                let x = <f64 as $crate::__serde::Deserialize>::deserialize(d)?;
                $name::new(x).map_err(<D::Error as $crate::__serde::de::Error>::custom)
            }
        }
    };
}

unit!(Metres, "m");
unit!(Seconds, "s");
unit!(Kilograms, "kg");
unit!(Newtons, "N");
unit!(Pascals, "Pa");
unit!(Watts, "W");
unit!(Joules, "J");
unit!(Lux, "lx");
unit!(Decibels, "dB");
unit!(Kelvin, "K");
unit!(Celsius, "C");

/// 0 degrees Celsius in kelvin.
pub const ZERO_CELSIUS_K: f64 = 273.15;

impl Kelvin {
    pub fn to_celsius(self) -> Celsius {
        Celsius(self.0 - ZERO_CELSIUS_K)
    }
}
impl Celsius {
    pub fn to_kelvin(self) -> Kelvin {
        Kelvin(self.0 + ZERO_CELSIUS_K)
    }
}

/// Compass bearing in degrees: 0 = north (+y), 90 = east (+x), clockwise. Always in [0, 360).
#[derive(Copy, Clone, Debug, PartialEq, PartialOrd, Default)]
pub struct Compass(f64);

impl Compass {
    /// Wraps into [0, 360); a non-finite input gives 0 (north).
    pub fn new(deg: f64) -> Compass {
        if deg.is_finite() {
            Compass(math::wrap_deg(deg))
        } else {
            Compass(0.0)
        }
    }
    pub fn deg(self) -> f64 {
        self.0
    }
    /// From a math angle (0 = +x east, counter-clockwise, radians).
    pub fn from_math_rad(rad: f64) -> Compass {
        Compass::new(90.0 - math::to_deg(rad))
    }
    /// To a math angle in radians, in (-pi, pi].
    pub fn to_math_rad(self) -> f64 {
        math::to_rad(math::wrap_pm180(90.0 - self.0))
    }
    /// Bearing of a displacement (east, north); None for the zero vector or non-finite input.
    pub fn from_vector(dx_east: f64, dy_north: f64) -> Option<Compass> {
        if !(dx_east.is_finite() && dy_north.is_finite()) || (dx_east == 0.0 && dy_north == 0.0) {
            return None;
        }
        Some(Compass::new(math::to_deg(math::atan2(dx_east, dy_north))))
    }
    /// Signed difference `self - other` in (-180, 180]: positive when self is clockwise of other.
    pub fn diff(self, other: Compass) -> f64 {
        math::wrap_pm180(self.0 - other.0)
    }
}

impl Serialize for Compass {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.0)
    }
}
impl<'de> Deserialize<'de> for Compass {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let x = f64::deserialize(d)?;
        math::finite(x, "Compass").map(Compass::new).map_err(serde::de::Error::custom)
    }
}

/// Money in minor units of a currency. Debts are negative balances (critic correction C6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Money(pub i64);

impl Money {
    pub const ZERO: Money = Money(0);
    pub fn checked_add(self, o: Money) -> Option<Money> {
        self.0.checked_add(o.0).map(Money)
    }
    pub fn checked_sub(self, o: Money) -> Option<Money> {
        self.0.checked_sub(o.0).map(Money)
    }
    pub fn is_negative(self) -> bool {
        self.0 < 0
    }
}
impl core::ops::Add for Money {
    type Output = Money;
    fn add(self, o: Money) -> Money {
        Money(self.0.saturating_add(o.0))
    }
}
impl core::ops::Sub for Money {
    type Output = Money;
    fn sub(self, o: Money) -> Money {
        Money(self.0.saturating_sub(o.0))
    }
}
impl core::ops::Neg for Money {
    type Output = Money;
    fn neg(self) -> Money {
        Money(self.0.saturating_neg())
    }
}
impl core::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(it: I) -> Money {
        it.fold(Money::ZERO, |a, b| a + b)
    }
}

macro_rules! int_unit {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub i32);
        impl core::ops::Add for $name { type Output = $name; fn add(self, o: $name) -> $name { $name(self.0.saturating_add(o.0)) } }
        impl core::ops::Sub for $name { type Output = $name; fn sub(self, o: $name) -> $name { $name(self.0.saturating_sub(o.0)) } }
        impl core::ops::Neg for $name { type Output = $name; fn neg(self) -> $name { $name(self.0.saturating_neg()) } }
        impl core::iter::Sum for $name {
            fn sum<I: Iterator<Item = $name>>(it: I) -> $name { it.fold($name(0), |a, b| a + b) }
        }
    };
}
int_unit!(
    /// Kilocalories (energy reserves, food).
    Kcal);
int_unit!(
    /// Millilitres (water, blood).
    Ml);
int_unit!(
    /// Parts per thousand: 0..=1000 for shares; may exceed 1000 for urgencies.
    Permille);

impl Permille {
    pub const ZERO: Permille = Permille(0);
    pub const FULL: Permille = Permille(1000);
    /// `floor(x * p / 1000)` in exact integer arithmetic (saturating).
    pub fn of(self, x: i64) -> i64 {
        let v = i128::from(x) * i128::from(self.0);
        let q = v.div_euclid(1000);
        q.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }
    /// `round_half_even(s * 1000)`; NaN gives 0, saturating at the i32 range.
    pub fn from_share(s: f64) -> Permille {
        if s.is_nan() {
            return Permille(0);
        }
        let v = math::round_half_even(s * 1000.0);
        Permille(v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
    }
    pub fn share(self) -> f64 {
        f64::from(self.0) / 1000.0
    }
    /// Clamp into 0..=1000.
    pub fn clamp_share(self) -> Permille {
        Permille(self.0.clamp(0, 1000))
    }
}

// Physical constants shared by more than one crate (CODATA 2018 / IAU 2015 nominal values).
/// Newtonian constant of gravitation, m^3 kg^-1 s^-2 (CODATA 2018).
pub const G: f64 = 6.674_30e-11;
/// Speed of light, m/s (exact).
pub const C_LIGHT: f64 = 299_792_458.0;
/// Stefan-Boltzmann constant, W m^-2 K^-4 (CODATA 2018).
pub const SIGMA_SB: f64 = 5.670_374_419e-8;
/// Standard gravity, m/s^2 (exact).
pub const G0: f64 = 9.806_65;
/// Astronomical unit, m (IAU 2012, exact).
pub const AU_M: f64 = 1.495_978_707e11;
/// Solar mass, kg (IAU 2015 nominal GM / G).
pub const M_SUN_KG: f64 = 1.988_47e30;
/// Nominal solar luminosity, W (IAU 2015).
pub const L_SUN_W: f64 = 3.828e26;
/// Nominal solar radius, m (IAU 2015).
pub const R_SUN_M: f64 = 6.957e8;
/// Earth mass, kg.
pub const M_EARTH_KG: f64 = 5.972_2e24;
/// Mean Earth radius, m.
pub const R_EARTH_M: f64 = 6.371e6;
/// Light year (Julian), m.
pub const LIGHT_YEAR_M: f64 = 9.460_730_472_580_8e15;
/// Parsec, m.
pub const PARSEC_M: f64 = 3.085_677_581_491_367e16;
/// Boltzmann constant, J/K (exact).
pub const K_BOLTZMANN: f64 = 1.380_649e-23;
/// Universal gas constant, J mol^-1 K^-1 (exact).
pub const R_GAS: f64 = 8.314_462_618;
/// Standard atmosphere, Pa (exact).
pub const ATM_PA: f64 = 101_325.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_newtypes() {
        assert!(Metres::new(f64::NAN).is_err());
        let m = Metres::new(2.0).unwrap() + Metres::new(3.0).unwrap();
        assert_eq!(m.get(), 5.0);
        assert_eq!((m * 2.0).get(), 10.0);
        assert_eq!(serde_json::to_string(&m).unwrap(), "5.0");
        assert_eq!(serde_json::from_str::<Metres>("5").unwrap(), m);
        assert_eq!(m.to_string(), "5 m");
        let k = Kelvin::new(300.0).unwrap();
        assert!((k.to_celsius().get() - 26.85).abs() < 1e-12);
        assert!((k.to_celsius().to_kelvin().get() - 300.0).abs() < 1e-12);
    }

    #[test]
    fn compass_conventions() {
        assert_eq!(Compass::new(-90.0).deg(), 270.0);
        assert_eq!(Compass::from_vector(0.0, 1.0).unwrap().deg(), 0.0);
        assert_eq!(Compass::from_vector(1.0, 0.0).unwrap().deg(), 90.0);
        assert_eq!(Compass::from_vector(0.0, -1.0).unwrap().deg(), 180.0);
        assert_eq!(Compass::from_vector(-1.0, 0.0).unwrap().deg(), 270.0);
        assert!(Compass::from_vector(0.0, 0.0).is_none());
        // math angle 0 (+x) is east
        assert!((Compass::from_math_rad(0.0).deg() - 90.0).abs() < 1e-12);
        assert!((Compass::new(0.0).to_math_rad() - math::PI / 2.0).abs() < 1e-12);
        assert_eq!(Compass::new(10.0).diff(Compass::new(350.0)), 20.0);
        assert_eq!(Compass::new(350.0).diff(Compass::new(10.0)), -20.0);
        for d in [0.0, 45.0, 123.4, 359.0] {
            let c = Compass::new(d);
            assert!((Compass::from_math_rad(c.to_math_rad()).diff(c)).abs() < 1e-9);
        }
    }

    #[test]
    fn integer_units() {
        assert_eq!(Permille(250).of(1000), 250);
        assert_eq!(Permille(333).of(-10), -4, "floor");
        assert_eq!(Permille::from_share(0.0005), Permille(0));
        assert_eq!(Permille::from_share(0.0015), Permille(2));
        assert_eq!(Permille::from_share(f64::NAN), Permille(0));
        assert_eq!(Permille(500).share(), 0.5);
        assert_eq!(Money(5) - Money(7), Money(-2));
        assert_eq!(vec![Money(1), Money(2)].into_iter().sum::<Money>(), Money(3));
        assert_eq!(Money(i64::MAX).checked_add(Money(1)), None);
        assert_eq!(serde_json::to_string(&Kcal(12)).unwrap(), "12");
    }
}
