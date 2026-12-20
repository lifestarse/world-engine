//! Typed units and body handles at the API boundary (p2 8, "Typed units" and "BodyRef/BodyId").
//!
//! Hot loops keep plain `f64`; these newtypes only wrap values that cross the public API, so a
//! caller cannot pass kilometres where astronomical units are expected. Each is
//! `#[serde(transparent)]`, so a saved value is the bare number.

use serde::{Deserialize, Serialize};

macro_rules! unit {
    ($(#[$doc:meta])* $name:ident, $suffix:literal) => {
        $(#[$doc])*
        #[derive(Copy, Clone, Debug, Default, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub f64);

        impl $name {
            /// The bare number.
            pub const fn get(self) -> f64 {
                self.0
            }
            pub fn is_finite(self) -> bool {
                self.0.is_finite()
            }
            /// Total order (IEEE totalOrder), for sorting.
            pub fn total_cmp(&self, other: &$name) -> core::cmp::Ordering {
                self.0.total_cmp(&other.0)
            }
        }

        impl core::ops::Add for $name {
            type Output = $name;
            fn add(self, o: $name) -> $name {
                $name(self.0 + o.0)
            }
        }
        impl core::ops::Sub for $name {
            type Output = $name;
            fn sub(self, o: $name) -> $name {
                $name(self.0 - o.0)
            }
        }
        impl core::ops::Mul<f64> for $name {
            type Output = $name;
            fn mul(self, k: f64) -> $name {
                $name(self.0 * k)
            }
        }
        impl core::ops::Div<f64> for $name {
            type Output = $name;
            fn div(self, k: f64) -> $name {
                $name(self.0 / k)
            }
        }
        /// Ratio of two values of the same unit.
        impl core::ops::Div for $name {
            type Output = f64;
            fn div(self, o: $name) -> f64 {
                self.0 / o.0
            }
        }
        impl core::ops::Neg for $name {
            type Output = $name;
            fn neg(self) -> $name {
                $name(-self.0)
            }
        }
        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                write!(f, "{} {}", self.0, $suffix)
            }
        }
    };
}

unit!(
    /// Astronomical units (IAU 2012: 149 597 870.7 km).
    Au,
    "AU"
);
unit!(
    /// Julian years (365.25 d). As a time: years from the system epoch (J2000 for the Solar System).
    Yr,
    "yr"
);
unit!(
    /// Kilograms.
    Kg,
    "kg"
);
unit!(
    /// Kilometres.
    Km,
    "km"
);
unit!(
    /// Radians.
    Rad,
    "rad"
);
unit!(
    /// Solar masses.
    Msun,
    "Msun"
);

impl Au {
    pub fn to_km(self) -> Km {
        Km(self.0 * super::consts::AU_KM)
    }
}

impl Km {
    pub fn to_au(self) -> Au {
        Au(self.0 / super::consts::AU_KM)
    }
}

impl Rad {
    pub fn from_deg(deg: f64) -> Rad {
        Rad(deg * super::consts::DEG)
    }
    pub fn to_deg(self) -> f64 {
        self.0 / super::consts::DEG
    }
}

/// A 3-vector in AU (heliocentric ecliptic J2000).
pub type AuVec = [Au; 3];

/// Wrap a raw AU vector.
pub fn au_vec(x: [f64; 3]) -> AuVec {
    [Au(x[0]), Au(x[1]), Au(x[2])]
}

/// Strip an AU vector back to raw numbers (for hot loops).
pub fn raw_vec(x: AuVec) -> [f64; 3] {
    [x[0].0, x[1].0, x[2].0]
}

/// \[NEW\] Stable handle of a body of a [`StarSystem`](super::StarSystem) (p2 8).
///
/// The id is a pure function of the body's place in the system, so it survives collisions and
/// does not depend on the order events were applied:
/// * `0` is the star;
/// * `1 + i` is planet `i` (planets are never added, only killed);
/// * `0x0001_0000 + i` is original moon `i`;
/// * `0x8000_0000 | h` is an impact-born moon, `h` a 31-bit keyed hash of its name.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BodyId(pub u32);

impl BodyId {
    pub const STAR: BodyId = BodyId(0);
    pub const MOON_BASE: u32 = 0x0001_0000;
    pub const BORN_FLAG: u32 = 0x8000_0000;

    pub fn planet(index: usize) -> BodyId {
        BodyId(1 + index as u32)
    }
    pub fn original_moon(index: usize) -> BodyId {
        BodyId(BodyId::MOON_BASE + index as u32)
    }
    pub fn kind(self) -> BodyKind {
        if self.0 == 0 {
            BodyKind::Star
        } else if self.0 & BodyId::BORN_FLAG != 0 || self.0 >= BodyId::MOON_BASE {
            BodyKind::Moon
        } else {
            BodyKind::Planet
        }
    }
}

impl core::fmt::Display for BodyId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "body#{:08x}", self.0)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Star,
    Planet,
    Moon,
}

/// A borrowed view of one body, resolved from a [`BodyId`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum BodyRef<'a> {
    Star(&'a super::system::Star),
    Planet(&'a super::system::Planet),
    Moon(&'a super::system::Moon),
}

impl<'a> BodyRef<'a> {
    pub fn kind(&self) -> BodyKind {
        match self {
            BodyRef::Star(_) => BodyKind::Star,
            BodyRef::Planet(_) => BodyKind::Planet,
            BodyRef::Moon(_) => BodyKind::Moon,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_arithmetic_and_serde() {
        let a = Au(1.5) + Au(0.5) * 2.0;
        assert_eq!(a, Au(2.5));
        assert_eq!(Au(3.0) / Au(1.5), 2.0);
        assert!((Au(1.0).to_km().get() - 149_597_870.7).abs() < 1e-3);
        assert!((Km(149_597_870.7).to_au().get() - 1.0).abs() < 1e-15);
        assert!((Rad::from_deg(180.0).get() - core::f64::consts::PI).abs() < 1e-15);
        assert_eq!(serde_json::to_string(&Kg(5.0)).unwrap(), "5.0");
        assert_eq!(serde_json::from_str::<Yr>("12.5").unwrap(), Yr(12.5));
        assert_eq!(serde_json::to_string(&BodyId(7)).unwrap(), "7");
    }

    #[test]
    fn body_id_kinds() {
        assert_eq!(BodyId::STAR.kind(), BodyKind::Star);
        assert_eq!(BodyId::planet(0).kind(), BodyKind::Planet);
        assert_eq!(BodyId::planet(7), BodyId(8));
        assert_eq!(BodyId::original_moon(3).kind(), BodyKind::Moon);
        assert_eq!(BodyId(BodyId::BORN_FLAG | 5).kind(), BodyKind::Moon);
    }
}
