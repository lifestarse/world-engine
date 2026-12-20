//! Points on a planet and on a local tangent plane.

use crate::error::{InvalidInput, InvalidReason};
use crate::math;
use crate::units::Compass;
use serde::{Deserialize, Serialize};

/// A point on a planet. lat in [-90, 90], lon in (-180, 180].
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoPoint {
    pub lat_deg: f64,
    pub lon_deg: f64,
}

impl GeoPoint {
    /// Validates finiteness and latitude; wraps longitude into (-180, 180].
    pub fn new(lat_deg: f64, lon_deg: f64) -> Result<GeoPoint, InvalidInput> {
        let lat = math::finite(lat_deg, "lat_deg")?;
        let lon = math::finite(lon_deg, "lon_deg")?;
        if !(-90.0..=90.0).contains(&lat) {
            return Err(InvalidInput {
                field: "lat_deg",
                reason: InvalidReason::OutOfRange { lo: -90.0, hi: 90.0, got: lat },
            });
        }
        Ok(GeoPoint { lat_deg: lat, lon_deg: math::wrap_pm180(lon) })
    }
    /// Unit vector: x toward (0, 0), y toward (0, 90 E), z toward the north pole.
    pub fn to_xyz(self) -> [f64; 3] {
        let (la, lo) = (math::to_rad(self.lat_deg), math::to_rad(self.lon_deg));
        let c = math::cos(la);
        [c * math::cos(lo), c * math::sin(lo), math::sin(la)]
    }
    /// Inverse of `to_xyz` (any non-zero length); the zero vector gives (0, 0).
    pub fn from_xyz(p: [f64; 3]) -> GeoPoint {
        let h = math::hypot(p[0], p[1]);
        if h == 0.0 && p[2] == 0.0 {
            return GeoPoint { lat_deg: 0.0, lon_deg: 0.0 };
        }
        let lat = math::to_deg(math::atan2(p[2], h));
        let lon = if h == 0.0 { 0.0 } else { math::wrap_pm180(math::to_deg(math::atan2(p[1], p[0]))) };
        GeoPoint { lat_deg: lat.clamp(-90.0, 90.0), lon_deg: lon }
    }
    /// Central angle in radians (haversine).
    pub fn central_angle(self, other: GeoPoint) -> f64 {
        let (p1, p2) = (math::to_rad(self.lat_deg), math::to_rad(other.lat_deg));
        let dp = p2 - p1;
        let dl = math::to_rad(other.lon_deg - self.lon_deg);
        let s1 = math::sin(dp / 2.0);
        let s2 = math::sin(dl / 2.0);
        let h = s1 * s1 + math::cos(p1) * math::cos(p2) * s2 * s2;
        2.0 * math::asin(math::sqrt(h.clamp(0.0, 1.0)))
    }
    pub fn distance_m(self, other: GeoPoint, radius_m: f64) -> f64 {
        self.central_angle(other) * radius_m
    }
    /// Initial great-circle bearing toward `other`.
    pub fn bearing_to(self, other: GeoPoint) -> Compass {
        let (p1, p2) = (math::to_rad(self.lat_deg), math::to_rad(other.lat_deg));
        let dl = math::to_rad(other.lon_deg - self.lon_deg);
        let y = math::sin(dl) * math::cos(p2);
        let x = math::cos(p1) * math::sin(p2) - math::sin(p1) * math::cos(p2) * math::cos(dl);
        Compass::new(math::to_deg(math::atan2(y, x)))
    }
    /// Destination after travelling `distance_m` along the great circle starting at `bearing`.
    pub fn offset(self, bearing: Compass, distance_m: f64, radius_m: f64) -> GeoPoint {
        if !(radius_m > 0.0) || !distance_m.is_finite() {
            return self;
        }
        let d = distance_m / radius_m;
        let th = math::to_rad(bearing.deg());
        let p1 = math::to_rad(self.lat_deg);
        let l1 = math::to_rad(self.lon_deg);
        let sp2 = (math::sin(p1) * math::cos(d) + math::cos(p1) * math::sin(d) * math::cos(th)).clamp(-1.0, 1.0);
        let p2 = math::asin(sp2);
        let l2 = l1
            + math::atan2(
                math::sin(th) * math::sin(d) * math::cos(p1),
                math::cos(d) - math::sin(p1) * sp2,
            );
        GeoPoint { lat_deg: math::to_deg(p2), lon_deg: math::wrap_pm180(math::to_deg(l2)) }
    }
}

/// Metres on a local tangent plane: x east, y north.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

impl Xy {
    pub fn new(x: f64, y: f64) -> Xy {
        Xy { x, y }
    }
    pub fn dist(self, o: Xy) -> f64 {
        math::hypot(o.x - self.x, o.y - self.y)
    }
    /// Compass bearing toward `o`; None if the points coincide.
    pub fn bearing_to(self, o: Xy) -> Option<Compass> {
        Compass::from_vector(o.x - self.x, o.y - self.y)
    }
    /// The point `distance` metres away along `bearing`.
    pub fn step(self, bearing: Compass, distance: f64) -> Xy {
        let r = math::to_rad(bearing.deg());
        Xy { x: self.x + distance * math::sin(r), y: self.y + distance * math::cos(r) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::R_EARTH_M;

    #[test]
    fn construction() {
        assert!(GeoPoint::new(91.0, 0.0).is_err());
        assert!(GeoPoint::new(f64::NAN, 0.0).is_err());
        assert_eq!(GeoPoint::new(0.0, 190.0).unwrap().lon_deg, -170.0);
        assert_eq!(GeoPoint::new(0.0, -180.0).unwrap().lon_deg, 180.0);
    }

    #[test]
    fn xyz_round_trip() {
        for (la, lo) in [(0.0, 0.0), (45.0, 90.0), (-30.0, -120.0), (89.0, 179.0)] {
            let p = GeoPoint::new(la, lo).unwrap();
            let q = GeoPoint::from_xyz(p.to_xyz());
            assert!((p.lat_deg - q.lat_deg).abs() < 1e-9 && (p.lon_deg - q.lon_deg).abs() < 1e-9, "{p:?} {q:?}");
        }
    }

    #[test]
    fn distances_and_bearings() {
        let a = GeoPoint::new(0.0, 0.0).unwrap();
        let b = GeoPoint::new(0.0, 90.0).unwrap();
        assert!((a.central_angle(b) - math::PI / 2.0).abs() < 1e-12);
        assert!((a.bearing_to(b).deg() - 90.0).abs() < 1e-9);
        let n = GeoPoint::new(10.0, 0.0).unwrap();
        assert!(a.bearing_to(n).deg().abs() < 1e-9);
        let d = 1_000_000.0;
        let c = a.offset(Compass::new(45.0), d, R_EARTH_M);
        assert!((a.distance_m(c, R_EARTH_M) - d).abs() < 1e-6);
        assert!((a.bearing_to(c).deg() - 45.0).abs() < 1e-9);
    }

    #[test]
    fn plane() {
        let o = Xy::new(0.0, 0.0);
        let p = o.step(Compass::new(90.0), 10.0);
        assert!((p.x - 10.0).abs() < 1e-12 && p.y.abs() < 1e-12);
        assert_eq!(o.dist(Xy::new(3.0, 4.0)), 5.0);
        assert!((o.bearing_to(p).unwrap().deg() - 90.0).abs() < 1e-12);
        assert!(o.bearing_to(o).is_none());
    }
}
